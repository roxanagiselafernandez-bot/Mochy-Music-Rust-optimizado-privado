// the audio lab's space effects after the equalizer: a reverb (freeverb's eight combs and four allpasses per side)
// and 8d, the song circling slowly from one ear to the other. built like the equalizer: the ui writes settings,
// the speaker's callback picks up the new version without ever waiting, and every change is ramped so it never clicks.

use std::f32::consts::{FRAC_PI_4, SQRT_2, TAU};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FxSettings {
    /// how much reverb is mixed in, 0 off to 1
    pub reverb: f32,
    /// how big the room sounds, 0 to 1
    pub room: f32,
    /// how far the 8d sweep pulls the song to each side, 0 off to 1
    pub spin: f32,
    /// turns around the head per second
    pub spin_hz: f32,
}

impl FxSettings {
    fn idle(&self) -> bool {
        self.reverb <= 0.001 && self.spin <= 0.001
    }
}

#[derive(Default)]
pub struct FxControl {
    version: AtomicU32,
    settings: Mutex<FxSettings>,
}

impl FxControl {
    pub fn set(&self, settings: FxSettings) {
        if let Ok(mut s) = self.settings.lock() {
            *s = settings;
            self.version.fetch_add(1, Ordering::Release);
        }
    }
}

// freeverb's delay lengths at 44.1 khz, the right side a little longer so the room is wide
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const SPREAD: usize = 23;
const INPUT_GAIN: f32 = 0.015;
const WET_GAIN: f32 = 3.0;
const DAMP: f32 = 0.25;

struct Comb {
    buf: Vec<f32>,
    at: usize,
    low: f32,
}

impl Comb {
    fn tick(&mut self, x: f32, feedback: f32) -> f32 {
        let y = self.buf[self.at];
        self.low = y * (1.0 - DAMP) + self.low * DAMP;
        self.buf[self.at] = x + self.low * feedback;
        self.at = (self.at + 1) % self.buf.len();
        y
    }
}

struct Allpass {
    buf: Vec<f32>,
    at: usize,
}

impl Allpass {
    fn tick(&mut self, x: f32) -> f32 {
        let held = self.buf[self.at];
        self.buf[self.at] = x + held * 0.5;
        self.at = (self.at + 1) % self.buf.len();
        held - x
    }
}

struct Side {
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
}

impl Side {
    fn new(rate: f32, extra: usize) -> Self {
        let len = |n: usize| (((n + extra) as f32 * rate / 44_100.0) as usize).max(1);
        Self {
            combs: COMBS.iter().map(|n| Comb { buf: vec![0.0; len(*n)], at: 0, low: 0.0 }).collect(),
            allpasses: ALLPASSES.iter().map(|n| Allpass { buf: vec![0.0; len(*n)], at: 0 }).collect(),
        }
    }

    fn tick(&mut self, x: f32, feedback: f32) -> f32 {
        let mut y: f32 = self.combs.iter_mut().map(|c| c.tick(x, feedback)).sum();
        for a in &mut self.allpasses {
            y = a.tick(y);
        }
        y
    }

    fn clear(&mut self) {
        for c in &mut self.combs {
            c.buf.fill(0.0);
            c.low = 0.0;
        }
        for a in &mut self.allpasses {
            a.buf.fill(0.0);
        }
    }
}

// lives inside the audio callback; every buffer is made up front in new, so nothing is allocated while playing
pub struct Effects {
    rate: f32,
    channels: usize,
    seen: u32,
    target: FxSettings,
    // what's playing right now, eased toward the target a buffer at a time
    reverb_now: f32,
    spin_now: f32,
    phase: f32,
    sides: [Side; 2],
}

impl Effects {
    pub fn new(rate: u32, channels: usize) -> Self {
        let rate = rate.max(1) as f32;
        Self {
            rate,
            channels: channels.max(1),
            seen: u32::MAX,
            target: FxSettings::default(),
            reverb_now: 0.0,
            spin_now: 0.0,
            phase: 0.0,
            sides: [Side::new(rate, 0), Side::new(rate, SPREAD)],
        }
    }

    fn refresh(&mut self, control: &FxControl) {
        let version = control.version.load(Ordering::Acquire);
        if version == self.seen {
            return;
        }
        // never wait on the ui from the audio thread, just try again next callback
        let Ok(settings) = control.settings.try_lock() else { return };
        self.seen = version;
        let was_idle = self.target.idle() && self.reverb_now <= 0.001;
        self.target = FxSettings {
            reverb: settings.reverb.clamp(0.0, 1.0),
            room: settings.room.clamp(0.0, 1.0),
            spin: settings.spin.clamp(0.0, 1.0),
            spin_hz: settings.spin_hz.clamp(0.02, 1.0),
        };
        // a room switched on again starts empty instead of replaying the end of the last one
        if was_idle {
            self.sides.iter_mut().for_each(Side::clear);
        }
    }

    pub fn process(&mut self, control: &FxControl, buffer: &mut [f32]) {
        self.refresh(control);
        if self.target.idle() && self.reverb_now <= 0.0 && self.spin_now <= 0.0 {
            return;
        }
        let ch = self.channels;
        let frames = (buffer.len() / ch).max(1) as f32;
        let reverb_step = (self.target.reverb - self.reverb_now) / frames;
        let spin_step = (self.target.spin - self.spin_now) / frames;
        let feedback = 0.7 + 0.28 * self.target.room;
        let turn = self.target.spin_hz / self.rate;
        let [left_room, right_room] = &mut self.sides;
        for frame in buffer.chunks_exact_mut(ch) {
            self.reverb_now = (self.reverb_now + reverb_step).clamp(0.0, 1.0);
            self.spin_now = (self.spin_now + spin_step).clamp(0.0, 1.0);
            let l = frame[0];
            let r = if ch > 1 { frame[1] } else { l };

            // the room: both sides fed the same mono input, read back with slightly different lengths
            let (mut out_l, mut out_r) = (l, r);
            if self.reverb_now > 0.0 {
                let input = (l + r) * INPUT_GAIN;
                let wet = self.reverb_now * WET_GAIN;
                let dry = 1.0 - 0.35 * self.reverb_now;
                out_l = l * dry + left_room.tick(input, feedback) * wet;
                out_r = r * dry + right_room.tick(input, feedback) * wet;
            }

            // 8d: fold toward mono as it deepens, then pan around with equal power so the middle stays as loud
            if self.spin_now > 0.0 && ch > 1 {
                self.phase = (self.phase + turn) % 1.0;
                let mid = (out_l + out_r) * 0.5;
                let (fold_l, fold_r) = (out_l + (mid - out_l) * self.spin_now, out_r + (mid - out_r) * self.spin_now);
                let pan = (self.phase * TAU).sin() * self.spin_now;
                let angle = (pan + 1.0) * FRAC_PI_4;
                out_l = fold_l * angle.cos() * SQRT_2;
                out_r = fold_r * angle.sin() * SQRT_2;
            }

            frame[0] = out_l.clamp(-1.0, 1.0);
            if ch > 1 {
                frame[1] = out_r.clamp(-1.0, 1.0);
            }
        }
        self.reverb_now = self.target.reverb;
        self.spin_now = self.target.spin;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn tone(block: usize, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let t = (block * frames + i) as f32 / RATE as f32;
                let v = 0.3 * (TAU * 440.0 * t).sin();
                [v, v]
            })
            .collect()
    }

    fn energy(buf: &[f32], side: usize) -> f32 {
        buf.chunks_exact(2).map(|f| f[side] * f[side]).sum()
    }

    #[test]
    fn off_leaves_the_sound_exactly_alone() {
        let control = FxControl::default();
        let mut fx = Effects::new(RATE, 2);
        let mut buf = tone(0, 512);
        let before = buf.clone();
        fx.process(&control, &mut buf);
        assert_eq!(buf, before);
        control.set(FxSettings { reverb: 0.0, room: 0.9, spin: 0.0, spin_hz: 0.1 });
        fx.process(&control, &mut buf);
        assert_eq!(buf, before);
    }

    #[test]
    fn reverb_rings_on_after_the_sound_stops() {
        let control = FxControl::default();
        control.set(FxSettings { reverb: 0.6, room: 0.8, spin: 0.0, spin_hz: 0.1 });
        let mut fx = Effects::new(RATE, 2);
        let mut hit = vec![0.0f32; 1024];
        hit[0] = 0.9;
        hit[1] = 0.9;
        fx.process(&control, &mut hit);
        let mut tail = vec![0.0f32; 8192];
        fx.process(&control, &mut tail);
        assert!(energy(&tail, 0) > 1e-4, "no tail");
        assert!(tail.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }

    #[test]
    fn eight_d_moves_the_song_from_ear_to_ear() {
        let control = FxControl::default();
        // one turn every two seconds, so a quarter turn is half a second
        control.set(FxSettings { reverb: 0.0, room: 0.5, spin: 1.0, spin_hz: 0.5 });
        let mut fx = Effects::new(RATE, 2);
        let block = 2400;
        let mut sides = Vec::new();
        for b in 0..40 {
            let mut buf = tone(b, block);
            fx.process(&control, &mut buf);
            sides.push((energy(&buf, 0), energy(&buf, 1)));
        }
        let leans_left = sides.iter().any(|(l, r)| *l > *r * 4.0);
        let leans_right = sides.iter().any(|(l, r)| *r > *l * 4.0);
        assert!(leans_left && leans_right, "{sides:?}");
    }

    #[test]
    fn switching_off_eases_out_without_a_jump() {
        let control = FxControl::default();
        control.set(FxSettings { reverb: 0.8, room: 0.9, spin: 1.0, spin_hz: 0.3 });
        let mut fx = Effects::new(RATE, 2);
        let mut prev = 0.0f32;
        let mut biggest = 0.0f32;
        for b in 0..30 {
            if b == 20 {
                control.set(FxSettings::default());
            }
            let mut buf = tone(b, 1024);
            fx.process(&control, &mut buf);
            for f in buf.chunks_exact(2) {
                biggest = biggest.max((f[0] - prev).abs());
                prev = f[0];
            }
        }
        // a 440 hz tone at 0.3 moves at most ~0.02 a sample; a click would jump far more
        assert!(biggest < 0.12, "jumped {biggest}");
    }
}
