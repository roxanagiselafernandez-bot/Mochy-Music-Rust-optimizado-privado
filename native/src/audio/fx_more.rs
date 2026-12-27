//! The rest of the phone's Audio FX: spatial (crossfeed, virtual speakers,
//! mono) and loudness. SpatialAudioProcessor.kt and LoudnessAudioProcessor.kt
//! in float. Speed, pitch and Atmos are not here.

use std::f32::consts::PI;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum SpatialMode {
    Crossfeed,
    Speakers,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Spatial {
    pub enabled: bool,
    pub mode: SpatialMode,
    pub cutoff_hz: f32,
    pub feed_db: f32,
    pub speaker_angle: f32,
    pub amount: f32,
    pub mono: bool,
}

impl Default for Spatial {
    fn default() -> Self {
        Self { enabled: false, mode: SpatialMode::Crossfeed, cutoff_hz: 700.0, feed_db: 4.5, speaker_angle: 30.0, amount: 1.0, mono: false }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Loudness {
    pub enabled: bool,
    pub boost_db: f32,
    pub compression: f32,
}

impl Default for Loudness {
    fn default() -> Self {
        Self { enabled: false, boost_db: 4.0, compression: 0.3 }
    }
}

fn glide(value: f32, to: f32, step: f32) -> f32 {
    if to > value {
        (value + step).min(to)
    } else {
        (value - step).max(to)
    }
}

fn knee(x: f32, at: f32) -> f32 {
    if x.abs() <= at {
        x
    } else {
        (at + (1.0 - at) * ((x.abs() - at) / (1.0 - at)).tanh()).copysign(x)
    }
}

/// bs2b
#[derive(Default)]
struct Crossfeed {
    /// cutoff and feed the numbers below were made for
    made: (f32, f32),
    a0_lo: f32,
    b1_lo: f32,
    a0_hi: f32,
    a1_hi: f32,
    b1_hi: f32,
    gain: f32,
    lo: [f32; 2],
    hi: [f32; 2],
    was: [f32; 2],
}

impl Crossfeed {
    fn set(&mut self, rate: f32, cutoff: f32, feed: f32) {
        if self.made == (cutoff, feed) {
            return;
        }
        self.made = (cutoff, feed);
        let fc = cutoff.clamp(300.0, 2000.0) as f64;
        let fd = feed.clamp(1.0, 15.0) as f64;
        let gb_lo = fd * -5.0 / 6.0 - 3.0;
        let gb_hi = fd / 6.0 - 3.0;
        let g_lo = 10f64.powf(gb_lo / 20.0);
        let g_hi = 1.0 - 10f64.powf(gb_hi / 20.0);
        let fc_hi = fc * 2f64.powf((gb_lo - 20.0 * g_hi.log10()) / 12.0);
        let x_lo = (-std::f64::consts::TAU * fc / rate as f64).exp();
        let x_hi = (-std::f64::consts::TAU * fc_hi / rate as f64).exp();
        self.b1_lo = x_lo as f32;
        self.a0_lo = (g_lo * (1.0 - x_lo)) as f32;
        self.b1_hi = x_hi as f32;
        self.a0_hi = (1.0 - g_hi * (1.0 - x_hi)) as f32;
        self.a1_hi = -x_hi as f32;
        self.gain = (1.0 / (1.0 - g_hi + g_lo)) as f32;
    }

    fn process(&mut self, input: [f32; 2]) -> [f32; 2] {
        for c in 0..2 {
            self.lo[c] = self.a0_lo * input[c] + self.b1_lo * self.lo[c];
            self.hi[c] = self.a0_hi * input[c] + self.a1_hi * self.was[c] + self.b1_hi * self.hi[c];
            self.was[c] = input[c];
        }
        [(self.hi[0] + self.lo[1]) * self.gain, (self.hi[1] + self.lo[0]) * self.gain]
    }
}

const DELAY: usize = 256;

/// Brown and Duda's spherical head, for two speakers at +-angle.
struct Head {
    angle: f32,
    line: [[f32; DELAY]; 2],
    write: usize,
    delay: [f32; 4],
    b0: [f32; 4],
    b1: [f32; 4],
    a1: [f32; 4],
    x1: [f32; 4],
    y1: [f32; 4],
}

impl Default for Head {
    fn default() -> Self {
        Self { angle: f32::NAN, line: [[0.0; DELAY]; 2], write: 0, delay: [0.0; 4], b0: [0.0; 4], b1: [0.0; 4], a1: [0.0; 4], x1: [0.0; 4], y1: [0.0; 4] }
    }
}

impl Head {
    fn set(&mut self, rate: f32, angle: f32) {
        if self.angle == angle {
            return;
        }
        self.angle = angle;
        const RADIUS: f32 = 0.0875;
        const SOUND: f32 = 343.0;
        const ALPHA_MIN: f32 = 0.1;
        let theta_min = 150.0 * PI / 180.0;
        let w0 = SOUND / RADIUS;
        let k = 2.0 * rate;
        let mut raw = [0.0f32; 4];
        for (s, az) in [-angle, angle].into_iter().enumerate() {
            for (ear, ear_az) in [-90.0f32, 90.0].into_iter().enumerate() {
                let i = s * 2 + ear;
                let away = ((az - ear_az + 180.0).rem_euclid(360.0) - 180.0).abs().to_radians();
                let alpha = (1.0 + ALPHA_MIN / 2.0) + (1.0 - ALPHA_MIN / 2.0) * (away / theta_min * PI).cos();
                let norm = 2.0 * w0 + k;
                self.b0[i] = (2.0 * w0 + alpha * k) / norm;
                self.b1[i] = (2.0 * w0 - alpha * k) / norm;
                self.a1[i] = (2.0 * w0 - k) / norm;
                raw[i] = if away < PI / 2.0 { -RADIUS / SOUND * away.cos() } else { RADIUS / SOUND * (away - PI / 2.0) };
            }
        }
        let earliest = raw.iter().copied().fold(f32::MAX, f32::min);
        for (d, r) in self.delay.iter_mut().zip(raw) {
            *d = ((r - earliest) * rate).clamp(0.0, (DELAY - 2) as f32);
        }
    }

    fn render(&mut self, input: [f32; 2]) -> [f32; 2] {
        let mut ears = [0.0f32; 2];
        for s in 0..2 {
            self.line[s][self.write] = input[s];
            for ear in 0..2 {
                let i = s * 2 + ear;
                let whole = self.delay[i] as usize;
                let frac = self.delay[i] - whole as f32;
                let p0 = (self.write + DELAY - whole) % DELAY;
                let p1 = (p0 + DELAY - 1) % DELAY;
                let x = self.line[s][p0] + (self.line[s][p1] - self.line[s][p0]) * frac;
                let y = self.b0[i] * x + self.b1[i] * self.x1[i] - self.a1[i] * self.y1[i];
                self.x1[i] = x;
                self.y1[i] = y;
                ears[ear] += y;
            }
        }
        self.write = (self.write + 1) % DELAY;
        ears
    }
}

#[derive(Default)]
pub struct Widener {
    amount: f32,
    mono: f32,
    cross: Crossfeed,
    head: Box<Head>,
}

impl Widener {
    /// `staged` is the 3d room being on: it already places the song for two ears.
    pub fn process(&mut self, s: &Spatial, staged: bool, rate: f32, buffer: &mut [f32]) {
        let target = if s.enabled && !staged { s.amount.clamp(0.0, 1.0) } else { 0.0 };
        let mono = if s.mono { 1.0 } else { 0.0 };
        if target == 0.0 && self.amount == 0.0 && mono == 0.0 && self.mono == 0.0 {
            return;
        }
        match s.mode {
            SpatialMode::Crossfeed => self.cross.set(rate, s.cutoff_hz, s.feed_db),
            SpatialMode::Speakers => self.head.set(rate, s.speaker_angle.clamp(5.0, 90.0)),
        }
        let step = 1.0 / (rate * 0.15);
        for frame in buffer.chunks_exact_mut(2) {
            self.mono = glide(self.mono, mono, step);
            self.amount = glide(self.amount, target, step);
            let mid = (frame[0] + frame[1]) * 0.5;
            let l = frame[0] + (mid - frame[0]) * self.mono;
            let r = frame[1] + (mid - frame[1]) * self.mono;
            let wide = match s.mode {
                SpatialMode::Crossfeed => self.cross.process([l, r]),
                SpatialMode::Speakers => self.head.render([l, r]).map(|v| v * 0.6),
            };
            frame[0] = knee(l + (wide[0] - l) * self.amount, 0.9);
            frame[1] = knee(r + (wide[1] - r) * self.amount, 0.9);
        }
    }
}

const BLOCK: usize = 32;
const CEILING: f32 = 0.944;

#[derive(Default)]
pub struct Leveller {
    amount: f32,
    envelope: f32,
    gain: f32,
    limit: f32,
}

impl Leveller {
    /// A stereo-linked compressor lifts the quiet parts, then the boost, then a peak limiter.
    pub fn process(&mut self, s: &Loudness, rate: f32, buffer: &mut [f32]) {
        let target = if s.enabled { 1.0 } else { 0.0 };
        let boost = s.boost_db.clamp(0.0, 12.0);
        if self.amount == 0.0 {
            if target == 0.0 {
                return;
            }
            self.gain = 10f32.powf(boost / 20.0);
            self.limit = 1.0;
            self.envelope = 0.0;
        }
        let compression = s.compression.clamp(0.0, 1.0);
        let threshold = -10.0 - 24.0 * compression;
        let slope = 1.0 - 1.0 / (1.0 + 3.0 * compression);
        // gives back half of what a full-scale signal would lose: louder, not flatter
        let makeup = if compression > 0.0 { -threshold * slope * 0.5 } else { 0.0 };
        let attack = 1.0 - (-1.0 / (0.008 * rate)).exp();
        let release = 1.0 - (-1.0 / (0.18 * rate)).exp();
        let limit_release = 1.0 - (-1.0 / (0.08 * rate)).exp();
        let toggle = 1.0 / (rate * 0.15);
        for block in buffer.chunks_mut(BLOCK * 2) {
            let level = 20.0 * self.envelope.max(1e-6).log10();
            let reduction = if compression > 0.0 && level > threshold { (threshold - level) * slope } else { 0.0 };
            let step = (10f32.powf((boost + makeup + reduction) / 20.0) - self.gain) / (block.len() / 2).max(1) as f32;
            for frame in block.chunks_exact_mut(2) {
                let (l, r) = (frame[0], frame[1]);
                let peak = l.abs().max(r.abs());
                self.envelope += (peak - self.envelope) * if peak > self.envelope { attack } else { release };
                self.gain += step;
                self.amount = glide(self.amount, target, toggle);
                let (mut ol, mut or) = (l * self.gain, r * self.gain);
                let out = ol.abs().max(or.abs()) * self.limit;
                if out > CEILING {
                    self.limit *= CEILING / out;
                } else {
                    self.limit += (1.0 - self.limit) * limit_release;
                }
                ol *= self.limit;
                or *= self.limit;
                frame[0] = knee(l + (ol - l) * self.amount, 0.95);
                frame[1] = knee(r + (or - r) * self.amount, 0.95);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(level: f32) -> Vec<f32> {
        (0..48_000)
            .flat_map(|i| {
                let t = i as f32 / 48_000.0 * std::f32::consts::TAU;
                [(t * 220.0).sin() * level, (t * 1760.0).sin() * level]
            })
            .collect()
    }

    fn wide(s: Spatial, staged: bool) -> Vec<f32> {
        let mut audio = song(0.4);
        let mut w = Widener::default();
        audio.chunks_mut(1024).for_each(|b| w.process(&s, staged, 48_000.0, b));
        audio
    }

    fn loud(s: Loudness, level: f32) -> Vec<f32> {
        let mut audio = song(level);
        let mut l = Leveller::default();
        audio.chunks_mut(1024).for_each(|b| l.process(&s, 48_000.0, b));
        audio
    }

    /// loudness of the second half, so the fade in doesn't count
    fn rms(a: &[f32]) -> f32 {
        let tail = &a[a.len() / 2..];
        (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt()
    }

    fn apart(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
    }

    #[test]
    fn off_is_bit_exact() {
        assert_eq!(wide(Spatial::default(), false), song(0.4));
        assert_eq!(loud(Loudness::default(), 0.4), song(0.4));
        // the 3d room takes over from the spatial effect
        assert_eq!(wide(Spatial { enabled: true, ..Spatial::default() }, true), song(0.4));
    }

    #[test]
    fn every_spatial_control_changes_the_sound() {
        let on = Spatial { enabled: true, ..Spatial::default() };
        let speakers = Spatial { mode: SpatialMode::Speakers, ..on };
        let base = wide(on, false);
        assert!(apart(&base, &song(0.4)) > 0.01);
        for (name, from, to) in [
            ("shadow", on, Spatial { cutoff_hz: 1500.0, ..on }),
            ("crossfeed", on, Spatial { feed_db: 14.0, ..on }),
            ("amount", on, Spatial { amount: 0.3, ..on }),
            ("speakers", on, speakers),
            ("angle", speakers, Spatial { speaker_angle: 85.0, ..speakers }),
        ] {
            assert!(apart(&wide(from, false), &wide(to, false)) > 0.002, "{name} changes nothing");
        }
        let mono = wide(Spatial { mono: true, ..Spatial::default() }, false);
        assert!(mono[24_000..].chunks_exact(2).all(|f| (f[0] - f[1]).abs() < 1e-5));
    }

    #[test]
    fn loudness_lifts_without_clipping() {
        let on = Loudness { enabled: true, ..Loudness::default() };
        assert!(rms(&loud(on, 0.05)) > rms(&song(0.05)) * 2.0);
        assert!(loud(Loudness { boost_db: 12.0, ..on }, 0.9).iter().all(|x| x.abs() <= 1.0));
        // compression brings a quiet and a loud song closer together
        let gap = |c: f32| rms(&loud(Loudness { compression: c, ..on }, 0.5)) / rms(&loud(Loudness { compression: c, ..on }, 0.05));
        assert!(gap(1.0) < gap(0.0));
    }
}
