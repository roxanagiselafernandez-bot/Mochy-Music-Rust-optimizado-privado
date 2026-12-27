// the last stop before the speaker: peaks that go past full scale are eased down instead of cut flat.
// it looks a millisecond ahead so the ease starts before the peak, and a song that never goes past comes out untouched.

const CEILING: f32 = 0.98;
const AHEAD: usize = 64;
const RELEASE_SECS: f32 = 0.08;

pub(super) struct Limiter {
    channels: usize,
    // the last AHEAD frames, still on their way out
    late: Vec<f32>,
    // the gain each of those frames asks for, and the eased gain after each
    needs: [f32; AHEAD],
    eased: [f32; AHEAD],
    env: f32,
    at: usize,
    // frames since any gain below one was in the windows, past two windows there's nothing to do
    calm: usize,
    release: f32,
}

impl Limiter {
    pub fn new(rate: u32, channels: usize) -> Self {
        let channels = channels.max(1);
        Self {
            channels,
            late: vec![0.0; AHEAD * channels],
            needs: [1.0; AHEAD],
            eased: [1.0; AHEAD],
            env: 1.0,
            at: 0,
            calm: AHEAD * 2,
            release: 1.0 - (-1.0 / (RELEASE_SECS * rate as f32)).exp(),
        }
    }

    pub fn clear(&mut self) {
        self.late.fill(0.0);
        self.needs = [1.0; AHEAD];
        self.eased = [1.0; AHEAD];
        self.env = 1.0;
        self.calm = AHEAD * 2;
    }

    // whole frames, in place, coming out AHEAD - 1 frames later than they went in
    pub fn process(&mut self, out: &mut [f32]) {
        for frame in out.chunks_exact_mut(self.channels) {
            let peak = frame.iter().fold(0.0f32, |p, s| p.max(s.abs()));
            let need = if peak > CEILING { CEILING / peak } else { 1.0 };
            self.needs[self.at] = need;
            if need < 1.0 {
                self.calm = 0;
            }
            let start = self.at * self.channels;
            self.late[start..start + self.channels].copy_from_slice(frame);
            let next = (self.at + 1) % AHEAD;
            let gain = if self.calm >= AHEAD * 2 {
                1.0
            } else {
                let lowest = self.needs.iter().copied().fold(1.0, f32::min);
                let rising = self.env + (1.0 - self.env) * self.release;
                self.env = if rising > 0.999 { 1.0 } else { rising }.min(lowest);
                self.calm = if self.env < 1.0 { 0 } else { self.calm + 1 };
                self.eased[self.at] = self.env;
                self.eased.iter().sum::<f32>() / AHEAD as f32
            };
            let old = next * self.channels;
            for (to, from) in frame.iter_mut().zip(&self.late[old..old + self.channels]) {
                *to = if gain == 1.0 { *from } else { from * gain };
            }
            self.at = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(level: f32, frames: usize) -> Vec<f32> {
        (0..frames).flat_map(|i| [(i as f32 * 0.09).sin() * level, (i as f32 * 0.13).cos() * level]).collect()
    }

    #[test]
    fn a_song_within_range_comes_out_untouched() {
        let song = tone(0.97, 9_600);
        let mut out = song.clone();
        let mut limiter = Limiter::new(48_000, 2);
        for part in out.chunks_mut(962) {
            limiter.process(part);
        }
        let late = (AHEAD - 1) * 2;
        assert_eq!(out[late..], song[..song.len() - late]);
    }

    #[test]
    fn peaks_never_pass_the_ceiling_and_the_level_comes_back() {
        let mut out = tone(0.5, 4_800);
        out.extend(tone(1.6, 4_800));
        out.extend(tone(0.5, 48_000));
        let loud = out.clone();
        let mut limiter = Limiter::new(48_000, 2);
        limiter.process(&mut out);
        let top = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!(top <= CEILING + 1e-4 && top > 0.9, "{top}");
        let late = (AHEAD - 1) * 2;
        assert_eq!(out[out.len() - 2_000..], loud[loud.len() - 2_000 - late..loud.len() - late], "quiet again, untouched again");
    }
}
