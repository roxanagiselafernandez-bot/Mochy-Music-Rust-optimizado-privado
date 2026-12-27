//! Playback speed and pitch. Keeping the pitch overlaps short pieces of the song
//! where they line up best (WSOLA); following it, like a record, only resamples.

/// Interleaved frames in, interleaved frames out, at another speed and pitch.
pub struct Stretch {
    ch: usize,
    /// half a window, and how far to look for the best overlap, in frames
    hop: usize,
    seek: usize,
    src: Vec<f32>,
    at: f64,
    /// how the last piece would have carried on, what the next one fades over
    tail: Vec<f32>,
    /// stretched frames waiting to be resampled
    mid: Vec<f32>,
    phase: f64,
}

impl Stretch {
    pub fn new(rate: u32, ch: usize) -> Self {
        let hop = (rate as usize / 80).max(64);
        let ch = ch.max(1);
        Self { ch, hop, seek: hop / 2, src: Vec::new(), at: 0.0, tail: Vec::new(), mid: Vec::new(), phase: 0.0 }
    }

    pub fn clear(&mut self) {
        self.src.clear();
        self.mid.clear();
        self.tail.clear();
        (self.at, self.phase) = (0.0, 0.0);
    }

    /// Fills `out` and says how many frames it wrote. `tempo` is how fast the
    /// song goes by before `ratio` resamples it; `more` appends up to that many
    /// frames of the song.
    // shortcut: the last 40 ms of the queue stay inside when a song ends
    pub fn fill(&mut self, out: &mut [f32], tempo: f64, ratio: f64, mut more: impl FnMut(&mut Vec<f32>, usize)) -> usize {
        let ch = self.ch;
        let frames = out.len() / ch;
        for n in 0..frames {
            while (self.mid.len() / ch) < self.phase as usize + 2 {
                if !self.step(tempo, &mut more) {
                    return n;
                }
            }
            let at = self.phase as usize;
            let frac = (self.phase - at as f64) as f32;
            for c in 0..ch {
                let (a, b) = (self.mid[at * ch + c], self.mid[(at + 1) * ch + c]);
                out[n * ch + c] = a + (b - a) * frac;
            }
            self.phase += ratio;
            let done = self.phase as usize;
            if done >= 2048 {
                self.mid.drain(..done * ch);
                self.phase -= done as f64;
            }
        }
        frames
    }

    /// Adds one hop to `mid`, false when the song ran out for now.
    fn step(&mut self, tempo: f64, more: &mut impl FnMut(&mut Vec<f32>, usize)) -> bool {
        let (ch, hop, seek) = (self.ch, self.hop, self.seek);
        let at = self.at as usize;
        let need = at + seek + hop * 2;
        let have = self.src.len() / ch;
        if have < need {
            more(&mut self.src, need - have);
            if self.src.len() / ch < need {
                return false;
            }
        }
        if (tempo - 1.0).abs() < 1e-3 {
            // only the pitch moves: straight through
            self.mid.extend_from_slice(&self.src[at * ch..(at + hop) * ch]);
            self.tail.clear();
            self.at += hop as f64;
        } else {
            let from = if self.tail.is_empty() { at } else { self.best(at) };
            for f in 0..hop {
                let mix = if self.tail.is_empty() { 1.0 } else { f as f32 / hop as f32 };
                for c in 0..ch {
                    let new = self.src[(from + f) * ch + c];
                    let old = self.tail.get(f * ch + c).copied().unwrap_or(0.0);
                    self.mid.push(old + (new - old) * mix);
                }
            }
            self.tail.clear();
            self.tail.extend_from_slice(&self.src[(from + hop) * ch..(from + hop * 2) * ch]);
            self.at += hop as f64 * tempo;
        }
        let used = (self.at as usize).saturating_sub(seek);
        if used >= 4096 {
            self.src.drain(..used * ch);
            self.at -= used as f64;
        }
        true
    }

    /// The start near `at` that sounds most like the tail.
    fn best(&self, at: usize) -> usize {
        let ch = self.ch;
        let mono = |from: &[f32], f: usize| from[f * ch] + from[f * ch + ch - 1];
        (at.saturating_sub(self.seek)..=at + self.seek)
            .step_by(4)
            .max_by(|&a, &b| {
                let score = |s: usize| {
                    let (mut dot, mut power) = (0.0f32, 1e-9f32);
                    for f in (0..self.hop).step_by(4) {
                        let x = mono(&self.src, s + f);
                        dot += x * mono(&self.tail, f);
                        power += x * x;
                    }
                    dot / power.sqrt()
                };
                score(a).total_cmp(&score(b))
            })
            .unwrap_or(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// one second of 440 hz through, returns (seconds out, pitch out)
    fn run(tempo: f64, ratio: f64) -> (f32, f32) {
        let song: Vec<f32> = (0..48_000).flat_map(|i| [(i as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin(); 2]).collect();
        let (mut read, mut out, mut s) = (0, Vec::new(), Stretch::new(48_000, 2));
        loop {
            let mut block = [0.0; 960];
            let n = s.fill(&mut block, tempo, ratio, |src, want| {
                let end = (read + want * 2).min(song.len());
                src.extend_from_slice(&song[read..end]);
                read = end;
            });
            out.extend(block[..n * 2].iter().step_by(2));
            if n < 480 {
                break;
            }
        }
        let crossings = out.windows(2).filter(|w: &&[f32]| w[0] <= 0.0 && w[1] > 0.0).count();
        let seconds = out.len() as f32 / 48_000.0;
        (seconds, crossings as f32 / seconds)
    }

    #[test]
    fn faster_keeps_the_pitch_and_a_record_does_not() {
        for (tempo, ratio, seconds, hz) in [(1.5, 1.0, 0.67, 440.0), (0.75, 1.0, 1.33, 440.0), (1.0, 1.25, 0.8, 550.0), (0.5, 2.0, 1.0, 880.0)] {
            let (s, h) = run(tempo, ratio);
            assert!((s - seconds).abs() < 0.08, "tempo {tempo} ratio {ratio}: {s} s");
            assert!((h - hz).abs() < hz * 0.03, "tempo {tempo} ratio {ratio}: {h} hz");
        }
    }
}
