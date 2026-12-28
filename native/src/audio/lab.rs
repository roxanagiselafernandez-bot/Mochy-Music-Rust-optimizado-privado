//! The phone's audio lab on the PC, in the phone's order: 3d room, reverb, 8d.
//! Reverb and 8d are ReverbAudioProcessor.kt and EightDAudioProcessor.kt,
//! kept in float instead of going back to 16 bit between steps.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::fx_more::{Leveller, Loudness, Spatial, Widener};
use super::mixer::Mixer;
use super::phone::{Engine, Stage};
use super::room::Room;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Reverb {
    pub enabled: bool,
    pub mix: f32,
    pub room_size: f32,
    pub damping: f32,
    pub wet: f32,
    pub dry: f32,
    pub width: f32,
    pub pre_delay_ms: f32,
    pub low_cut_hz: f32,
}

impl Default for Reverb {
    fn default() -> Self {
        REVERB_PRESETS[0].reverb()
    }
}

pub struct ReverbPreset {
    pub name: &'static str,
    /// mix, size, damping, wet, width, pre-delay ms, low cut hz
    v: [f32; 7],
}

impl ReverbPreset {
    pub fn reverb(&self) -> Reverb {
        let [mix, room_size, damping, wet, width, pre_delay_ms, low_cut_hz] = self.v;
        Reverb { enabled: false, mix, room_size, damping, wet, dry: 1.0, width, pre_delay_ms, low_cut_hz }
    }
}

pub const REVERB_PRESETS: &[ReverbPreset] = &[
    ReverbPreset { name: "Room", v: [0.5, 0.55, 0.45, 0.6, 1.0, 12.0, 180.0] },
    ReverbPreset { name: "Studio", v: [0.4, 0.3, 0.65, 0.45, 0.8, 5.0, 250.0] },
    ReverbPreset { name: "Bathroom", v: [0.5, 0.42, 0.05, 0.7, 0.6, 2.0, 120.0] },
    ReverbPreset { name: "Plate", v: [0.45, 0.65, 0.1, 0.55, 1.0, 0.0, 300.0] },
    ReverbPreset { name: "Hall", v: [0.5, 0.78, 0.35, 0.6, 1.0, 25.0, 150.0] },
    ReverbPreset { name: "Cathedral", v: [0.55, 0.95, 0.2, 0.7, 1.0, 40.0, 120.0] },
    ReverbPreset { name: "Stadium", v: [0.6, 0.9, 0.5, 0.65, 1.0, 60.0, 200.0] },
    ReverbPreset { name: "Dreamy", v: [0.7, 0.93, 0.6, 0.85, 1.0, 30.0, 300.0] },
];

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EightD {
    pub enabled: bool,
    /// turns a second, 0.05..0.5
    pub speed_hz: f32,
    pub depth: f32,
}

impl Default for EightD {
    fn default() -> Self {
        Self { enabled: false, speed_hz: 0.15, depth: 0.85 }
    }
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Lab {
    pub room: Room,
    pub reverb: Reverb,
    pub eight_d: EightD,
    pub spatial: Spatial,
    pub loudness: Loudness,
    pub playback: Playback,
    pub volume: VolumeCurve,
    pub mixer: Mixer,
    /// mixes saved under a name
    pub mixes: Vec<Mix>,
    /// outputs the user said are speakers (true) or headphones; the rest are guessed
    pub outputs: BTreeMap<String, bool>,
}

impl Lab {
    /// everything back to how it came, except the saved mixes and what each output is
    pub fn as_new(&self) -> Self {
        let mixer = Mixer { next_uid: self.mixer.next_uid, ..Mixer::default() };
        Self { mixer, mixes: self.mixes.clone(), outputs: self.outputs.clone(), ..Self::default() }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Mix {
    pub name: String,
    pub mixer: Mixer,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Playback {
    pub speed: f32,
    pub preserve_pitch: bool,
    pub semitones: f32,
}

impl Default for Playback {
    fn default() -> Self {
        Self { speed: 1.0, preserve_pitch: true, semitones: 0.0 }
    }
}

impl Playback {
    /// (how fast the song goes by before resampling, the resampling ratio)
    pub fn rates(&self) -> (f32, f32) {
        let speed = self.speed.clamp(0.25, 3.0);
        let ratio = if self.preserve_pitch { 2f32.powf(self.semitones.clamp(-12.0, 12.0) / 12.0) } else { speed };
        (speed / ratio, ratio)
    }
}

/// The phone's volume curve: spreads the quiet end of the slider out.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeCurve {
    pub enabled: bool,
    pub exponent: f32,
    pub limit: f32,
}

impl Default for VolumeCurve {
    fn default() -> Self {
        Self { enabled: false, exponent: 2.0, limit: 1.0 }
    }
}

impl VolumeCurve {
    pub fn gain(&self, volume: f32) -> f32 {
        let v = volume.clamp(0.0, 1.0);
        if !self.enabled {
            return v;
        }
        self.limit.clamp(0.05, 1.0) * v.powf(self.exponent.clamp(1.0, 5.0))
    }
}

struct Comb {
    line: Vec<f32>,
    at: usize,
    store: f32,
}

impl Comb {
    fn new(len: f32) -> Self {
        Self { line: vec![0.0; (len.round() as usize).max(1)], at: 0, store: 0.0 }
    }

    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.line[self.at];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.line[self.at] = input + self.store * feedback;
        self.at = (self.at + 1) % self.line.len();
        out
    }
}

struct Allpass {
    line: Vec<f32>,
    at: usize,
}

impl Allpass {
    fn new(len: f32) -> Self {
        Self { line: vec![0.0; (len.round() as usize).max(1)], at: 0 }
    }

    fn process(&mut self, input: f32) -> f32 {
        let held = self.line[self.at];
        self.line[self.at] = input + held * 0.5;
        self.at = (self.at + 1) % self.line.len();
        held - input
    }
}

/// jezar's freeverb tunings, in samples at 44.1 khz
const COMBS: [f32; 8] = [1116.0, 1188.0, 1277.0, 1356.0, 1422.0, 1491.0, 1557.0, 1617.0];
const ALLPASSES: [f32; 4] = [556.0, 441.0, 341.0, 225.0];
const SPREAD: f32 = 23.0;
const MAX_PRE_DELAY_MS: f32 = 150.0;

struct Freeverb {
    combs: [Vec<Comb>; 2],
    allpasses: [Vec<Allpass>; 2],
    pre: Vec<f32>,
    at: usize,
    low: f32,
    low_in: f32,
    amount: f32,
    /// wet1, wet2, dry, mix, gliding toward the settings
    gains: [f32; 4],
}

impl Freeverb {
    fn new(rate: f32) -> Self {
        let k = rate / 44_100.0;
        let side = |spread: f32| COMBS.iter().map(|c| Comb::new((c + spread) * k)).collect();
        let pass = |spread: f32| ALLPASSES.iter().map(|c| Allpass::new((c + spread) * k)).collect();
        Self {
            combs: [side(0.0), side(SPREAD)],
            allpasses: [pass(0.0), pass(SPREAD)],
            pre: vec![0.0; (rate * MAX_PRE_DELAY_MS / 1000.0).round() as usize + 2],
            at: 0,
            low: 0.0,
            low_in: 0.0,
            amount: 0.0,
            gains: [0.0, 0.0, 1.0, 0.0],
        }
    }

    fn process(&mut self, s: &Reverb, rate: f32, buffer: &mut [f32]) {
        let target = if s.enabled { 1.0 } else { 0.0 };
        if target == 0.0 && self.amount == 0.0 {
            return;
        }
        let feedback = s.room_size.clamp(0.0, 1.0) * 0.28 + 0.7;
        let damp = s.damping.clamp(0.0, 1.0) * 0.4;
        let delay = ((s.pre_delay_ms.clamp(0.0, MAX_PRE_DELAY_MS) / 1000.0 * rate).round() as usize).min(self.pre.len() - 1);
        let low_cut = (-TAU * s.low_cut_hz.clamp(10.0, 2000.0) / rate).exp();
        let width = s.width.clamp(0.0, 1.0);
        let wet = s.wet.clamp(0.0, 1.0) * 3.0;
        let to = [wet * (width / 2.0 + 0.5), wet * ((1.0 - width) / 2.0), s.dry.clamp(0.0, 1.0), s.mix.clamp(0.0, 1.0)];
        let frames = (buffer.len() / 2).max(1) as f32;
        let step: [f32; 4] = std::array::from_fn(|i| (to[i] - self.gains[i]) / frames);
        let toggle = 1.0 / (rate * 0.15);

        for frame in buffer.chunks_exact_mut(2) {
            let (l, r) = (frame[0], frame[1]);
            self.amount = if target > self.amount { (self.amount + toggle).min(target) } else { (self.amount - toggle).max(target) };
            for (g, d) in self.gains.iter_mut().zip(step) {
                *g += d;
            }
            // what goes into the room: mono, pre-delayed, low-cut
            self.pre[self.at] = (l + r) * 0.015;
            let delayed = self.pre[(self.at + self.pre.len() - delay) % self.pre.len()];
            self.at = (self.at + 1) % self.pre.len();
            self.low = low_cut * (self.low + delayed - self.low_in);
            self.low_in = delayed;
            let input = self.low + 1e-18;

            let mut acc = [0.0f32; 2];
            for (side, a) in acc.iter_mut().enumerate() {
                for c in &mut self.combs[side] {
                    *a += c.process(input, feedback, damp);
                }
                for p in &mut self.allpasses[side] {
                    *a = p.process(*a);
                }
            }
            let [wet1, wet2, dry, mix] = self.gains;
            let g = self.amount * mix;
            frame[0] = soft_knee(l + (acc[0] * wet1 + acc[1] * wet2 + l * dry - l) * g);
            frame[1] = soft_knee(r + (acc[1] * wet1 + acc[0] * wet2 + r * dry - r) * g);
        }
        self.gains = to;
        if target == 0.0 && self.amount == 0.0 {
            // the old tail belongs to music that's gone by the time it's on again
            *self = Freeverb::new(rate);
        }
    }
}

/// a soft knee above -1 db instead of a hard clip: a full room adds level
fn soft_knee(x: f32) -> f32 {
    const KNEE: f32 = 0.89;
    if x.abs() <= KNEE {
        x
    } else {
        (KNEE + (1.0 - KNEE) * ((x.abs() - KNEE) / (1.0 - KNEE)).tanh()).copysign(x)
    }
}

/// Pans the song slowly around the head.
#[derive(Default)]
struct Orbit {
    phase: f32,
    on: f32,
    depth: f32,
}

impl Orbit {
    fn process(&mut self, s: &EightD, rate: f32, buffer: &mut [f32]) {
        let target = if s.enabled { 1.0 } else { 0.0 };
        if target == 0.0 && self.on == 0.0 {
            return;
        }
        let depth = s.depth.clamp(0.0, 1.0);
        let step = 1.0 / (rate * 0.01).max(1.0);
        let turn = TAU * s.speed_hz.clamp(0.05, 0.5) / rate;
        let toward = |x: f32, to: f32| if x < to { (x + step).min(to) } else { (x - step).max(to) };
        // the trig once every 16 frames, as on the phone
        for block in buffer.chunks_mut(32) {
            let theta = (self.phase.sin() * self.depth + 1.0) * PI / 4.0;
            let (right, left) = theta.sin_cos();
            for frame in block.chunks_exact_mut(2) {
                self.on = toward(self.on, target);
                self.depth = toward(self.depth, depth);
                frame[0] += (frame[0] * left - frame[0]) * self.on;
                frame[1] += (frame[1] * right - frame[1]) * self.on;
            }
            self.phase = (self.phase + turn * (block.len() / 2) as f32) % TAU;
        }
    }
}

/// The settings, handed from the screen to the output thread.
#[derive(Default)]
pub struct Control {
    version: AtomicU32,
    lab: Mutex<Lab>,
    /// where the 8d is in its turn, f32 bits in radians: the picture follows the sound
    phase: AtomicU32,
}

impl Control {
    pub fn phase(&self) -> f32 {
        f32::from_bits(self.phase.load(Ordering::Relaxed))
    }

    pub fn set(&self, lab: Lab) {
        if let Ok(mut held) = self.lab.lock() {
            if *held != lab {
                super::mixer::push(&held.mixer, &lab.mixer);
                *held = lab;
                self.version.fetch_add(1, Ordering::Release);
            }
        }
    }
}

/// The lab's running state for one output rate. Stereo float in and out.
pub struct Processor {
    rate: f32,
    /// the output's name, and whether it looks like a speaker
    device: String,
    speaker: bool,
    /// made the first time the mixer is wanted
    mixer: Option<Engine>,
    widener: Widener,
    leveller: Leveller,
    stage: Stage,
    /// whether the 3d room still has to be fed, to fade out after being turned off
    staged: bool,
    set: Option<(Room, bool)>,
    room: Freeverb,
    orbit: Orbit,
    pcm: Vec<i16>,
    out: Vec<i16>,
    lab: Lab,
    seen: u32,
}

impl Processor {
    pub fn new(rate: u32, device: String, speaker: bool) -> Self {
        Self {
            rate: rate as f32,
            device,
            speaker,
            mixer: None,
            widener: Widener::default(),
            leveller: Leveller::default(),
            stage: Stage::new(rate),
            staged: false,
            set: None,
            room: Freeverb::new(rate as f32),
            orbit: Orbit::default(),
            pcm: Vec::new(),
            out: Vec::new(),
            lab: Lab::default(),
            seen: 0,
        }
    }

    /// Takes the newest settings if it can without waiting, then plays.
    pub fn follow(&mut self, control: &Control, buffer: &mut [f32]) {
        let version = control.version.load(Ordering::Acquire);
        if version != self.seen {
            if let Ok(held) = control.lab.try_lock() {
                self.lab.clone_from(&held);
                self.seen = version;
            }
        }
        let lab = std::mem::take(&mut self.lab);
        self.process(&lab, buffer);
        self.lab = lab;
        control.phase.store(self.orbit.phase.to_bits(), Ordering::Relaxed);
    }

    pub fn process(&mut self, lab: &Lab, buffer: &mut [f32]) {
        // the phone's order: mixer, 3d room, spatial, reverb, loudness, 8d
        self.mix(lab.mixer.enabled, buffer);
        let speaker = lab.outputs.get(&self.device).copied().unwrap_or(self.speaker);
        self.place(&lab.room, speaker, buffer);
        self.widener.process(&lab.spatial, lab.room.enabled, self.rate, buffer);
        self.room.process(&lab.reverb, self.rate, buffer);
        self.leveller.process(&lab.loudness, self.rate, buffer);
        self.orbit.process(&lab.eight_d, self.rate, buffer);
    }

    fn mix(&mut self, on: bool, buffer: &mut [f32]) {
        if !on {
            return;
        }
        let rate = self.rate as u32;
        let engine = self.mixer.get_or_insert_with(|| Engine::new(rate));
        to_pcm(buffer, &mut self.pcm);
        self.out.resize(self.pcm.len(), 0);
        engine.process(&self.pcm, &mut self.out);
        super::mixer::rest_meters();
        from_pcm(&self.out, buffer);
    }

    fn place(&mut self, room: &Room, speaker: bool, buffer: &mut [f32]) {
        if !room.enabled && !self.staged {
            return;
        }
        if !self.set.as_ref().is_some_and(|(r, s)| r == room && *s == speaker) {
            self.stage.set(&room.params(speaker));
            self.set = Some((room.clone(), speaker));
        }
        to_pcm(buffer, &mut self.pcm);
        self.out.resize(self.pcm.len(), 0);
        self.staged = self.stage.process(&self.pcm, &mut self.out) || room.enabled;
        from_pcm(&self.out, buffer);
    }
}

// the phone's engines work in 16 bit
fn to_pcm(buffer: &[f32], pcm: &mut Vec<i16>) {
    pcm.clear();
    pcm.extend(buffer.iter().map(|s| (s * 32767.0).clamp(-32768.0, 32767.0) as i16));
}

fn from_pcm(pcm: &[i16], buffer: &mut [f32]) {
    for (s, o) in buffer.iter_mut().zip(pcm) {
        *s = *o as f32 / 32767.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_over_keeps_what_was_saved() {
        let mut lab = Lab::default();
        lab.reverb.enabled = true;
        lab.playback.speed = 2.0;
        lab.mixer.enabled = true;
        lab.outputs.insert("Parlantes".into(), true);
        lab.mixes.push(Mix { name: "Mía".into(), mixer: Mixer::default() });
        let back = lab.as_new();
        assert!(!back.reverb.enabled && !back.mixer.enabled && back.playback == Playback::default());
        assert_eq!((back.outputs.len(), back.mixes.len()), (1, 1));
    }

    fn song() -> Vec<f32> {
        (0..48_000).flat_map(|i| {
            let t = i as f32 / 48_000.0;
            [(t * 440.0 * TAU).sin() * 0.4, (t * 660.0 * TAU).sin() * 0.4]
        }).collect()
    }

    fn play(lab: &Lab) -> Vec<f32> {
        let mut audio = song();
        let mut p = Processor::new(48_000, String::new(), false);
        for block in audio.chunks_mut(1024) {
            p.process(lab, block);
        }
        audio
    }

    fn apart(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
    }

    #[test]
    fn everything_off_is_bit_exact() {
        assert_eq!(play(&Lab::default()), song());
    }

    #[test]
    fn every_reverb_control_changes_the_sound() {
        let on = Reverb { enabled: true, ..Reverb::default() };
        let with = |reverb| play(&Lab { reverb, ..Lab::default() });
        let base = with(on);
        assert!(apart(&base, &song()) > 0.01);
        for (name, r) in [
            ("mix", Reverb { mix: 1.0, ..on }),
            ("size", Reverb { room_size: 0.95, ..on }),
            ("damping", Reverb { damping: 1.0, ..on }),
            ("wet", Reverb { wet: 0.1, ..on }),
            ("dry", Reverb { dry: 0.2, ..on }),
            ("width", Reverb { width: 0.0, ..on }),
            ("pre-delay", Reverb { pre_delay_ms: 90.0, ..on }),
            ("low cut", Reverb { low_cut_hz: 1500.0, ..on }),
        ] {
            assert!(apart(&base, &with(r)) > 0.001, "{name} changes nothing");
        }
    }

    #[test]
    fn eight_d_moves_between_the_ears_and_answers_its_controls() {
        let on = EightD { enabled: true, speed_hz: 0.5, depth: 1.0 };
        let with = |eight_d| play(&Lab { eight_d, ..Lab::default() });
        let heard = with(on);
        let loudness = |a: &[f32], side: usize| a.iter().skip(side).step_by(2).map(|x| x * x).sum::<f32>();
        // half a second in, a quarter turn: the song is on the right
        let at = &heard[46_000..50_000];
        assert!(loudness(at, 1) > 20.0 * loudness(at, 0));
        assert!(apart(&heard, &with(EightD { speed_hz: 0.1, ..on })) > 0.01);
        assert!(apart(&heard, &with(EightD { depth: 0.3, ..on })) > 0.01);
    }

    #[test]
    fn the_8d_picture_is_on_the_side_that_sounds() {
        let control = Control::default();
        control.set(Lab { eight_d: EightD { enabled: true, speed_hz: 0.5, depth: 1.0 }, ..Lab::default() });
        let mut p = Processor::new(48_000, String::new(), false);
        let (mut left, mut right) = (0, 0);
        for _ in 0..190 {
            let mut block = vec![0.5; 1024];
            p.follow(&control, &mut block);
            // the dot is drawn at sin(phase): above zero is right
            let side = control.phase().sin();
            let last = &block[1022..];
            if side > 0.2 {
                assert!(last[1] > last[0]);
                right += 1;
            } else if side < -0.2 {
                assert!(last[0] > last[1]);
                left += 1;
            }
        }
        assert!(left > 50 && right > 50, "{left} {right}");
    }

    #[test]
    fn the_3d_room_reaches_the_float_path() {
        let room = Room { enabled: true, ..Room::default() };
        assert!(apart(&play(&Lab { room, ..Lab::default() }), &song()) > 0.01);
    }

    #[test]
    fn volume_curve_and_speed_numbers() {
        assert_eq!(VolumeCurve::default().gain(0.5), 0.5);
        assert_eq!(VolumeCurve { enabled: true, exponent: 2.0, limit: 0.8 }.gain(0.5), 0.2);
        assert_eq!(Playback::default().rates(), (1.0, 1.0));
        assert_eq!(Playback { speed: 1.25, preserve_pitch: false, semitones: 3.0 }.rates(), (1.0, 1.25));
    }

    #[test]
    fn saved_settings_from_the_last_version_still_load() {
        let old: Lab = serde_json::from_str(r#"{"reverb":{"enabled":true}}"#).unwrap();
        assert!(old.reverb.enabled && !old.mixer.enabled);
        let mut room = serde_json::to_value(Room::default()).unwrap();
        room.as_object_mut().unwrap().remove("keep_3d");
        room["speakers"] = true.into();
        assert!(!serde_json::from_value::<Room>(room).unwrap().keep_3d);
    }

    #[test]
    fn everything_on_keeps_well_ahead_of_playback() {
        let mut lab = Lab::default();
        (lab.room.enabled, lab.reverb.enabled, lab.eight_d.enabled) = (true, true, true);
        (lab.spatial.mono, lab.loudness.enabled) = (true, true);
        let mut audio = song();
        let mut p = Processor::new(48_000, String::new(), false);
        let mut blocks: Vec<f32> = audio
            .chunks_mut(1024)
            .map(|block| {
                let start = std::time::Instant::now();
                p.process(&lab, block);
                start.elapsed().as_secs_f32() * 1000.0
            })
            .collect();
        let first = blocks.remove(0);
        let mean = blocks.iter().sum::<f32>() / blocks.len() as f32;
        let worst = blocks.iter().fold(0.0f32, |a, b| a.max(*b));
        eprintln!("a 10.7 ms block took {mean:.2} ms, at worst {worst:.2}, the first {first:.2}");
        // the first one turns the room on in the middle of a song, so it may not be late either
        assert!(mean < 3.0 && first < 10.0, "mean {mean}, first {first}");
    }

    // writes what each effect plays, sample by sample, into the folder MOCHY_AUDIO_RECORD names,
    // so scripts/compare-audio.py can put two builds of the app side by side
    #[test]
    #[ignore]
    fn record_every_effect() {
        let Ok(folder) = std::env::var("MOCHY_AUDIO_RECORD") else { panic!("set MOCHY_AUDIO_RECORD") };
        let base = Lab::default();
        let mut mixer = base.clone();
        mixer.mixer.enabled = true;
        let mut spatial = base.clone();
        spatial.spatial.mono = true;
        let mut loudness = base.clone();
        loudness.loudness.enabled = true;
        let mut all = spatial.clone();
        (all.room.enabled, all.reverb.enabled, all.eight_d.enabled, all.loudness.enabled) = (true, true, true, true);
        let labs = [
            ("nada", base.clone()),
            ("reverberacion", Lab { reverb: Reverb { enabled: true, ..Reverb::default() }, ..base.clone() }),
            ("8d", Lab { eight_d: EightD { enabled: true, ..EightD::default() }, ..base.clone() }),
            ("sala-3d", Lab { room: Room { enabled: true, ..Room::default() }, ..base.clone() }),
            ("mezclador", mixer),
            ("espacial", spatial),
            ("volumen-parejo", loudness),
            ("todo", all),
        ];
        std::fs::create_dir_all(&folder).unwrap();
        for (name, lab) in labs {
            let bytes: Vec<u8> = play(&lab).iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(format!("{folder}/{name}.f32"), bytes).unwrap();
        }
    }
}
