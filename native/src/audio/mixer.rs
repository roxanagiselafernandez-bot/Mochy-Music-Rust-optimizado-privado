//! The phone's effects mixer (MixerState.kt and MixerStore.kt): channels that
//! take the song, run a chain of effects and send into each other or the master.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::phone::mix;

pub const MASTER: u8 = 16;
const MAX_BUSES: u8 = 16;
pub const MAX_SLOTS: usize = 16;

/// What part of a stereo song a channel works on, as model.h numbers them.
pub const FOCUS: [(&str, u8); 5] = [("Full mix", 0), ("Center (Mid)", 1), ("Sides", 2), ("Left", 3), ("Right", 4)];

/// An effect the engine ships, with its knobs.
#[derive(Deserialize)]
pub struct Kind {
    pub key: String,
    pub name: String,
    pub category: String,
    pub params: Vec<Knob>,
    pub presets: Vec<KindPreset>,
}

#[derive(Deserialize)]
pub struct Knob {
    pub name: String,
    pub unit: String,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    /// 0 linear, 1 log, 2 whole, 3 choice, 4 switch
    pub scale: u8,
    pub choices: String,
}

impl Knob {
    /// 0..1 along the knob's travel, log knobs spread evenly by octave
    pub fn fraction(&self, value: f32) -> f32 {
        let f = if self.scale == 1 && self.min > 0.0 { (value / self.min).ln() / (self.max / self.min).ln() } else { (value - self.min) / (self.max - self.min) };
        f.clamp(0.0, 1.0)
    }

    pub fn value(&self, fraction: f32) -> f32 {
        let f = fraction.clamp(0.0, 1.0);
        let raw = if self.scale == 1 && self.min > 0.0 { self.min * (self.max / self.min).powf(f) } else { self.min + f * (self.max - self.min) };
        if self.scale >= 2 {
            raw.round()
        } else {
            raw
        }
    }
}

#[derive(Deserialize)]
pub struct KindPreset {
    pub name: String,
    pub values: Vec<f32>,
}

pub fn kinds() -> &'static [Kind] {
    static KINDS: OnceLock<Vec<Kind>> = OnceLock::new();
    KINDS.get_or_init(|| serde_json::from_str(mix::builtins()).unwrap_or_default())
}

pub fn kind(key: &str) -> Option<&'static Kind> {
    kinds().iter().find(|k| k.key == key)
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Slot {
    pub uid: u64,
    pub kind: String,
    pub values: Vec<f32>,
    pub bypass: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Script>,
}

/// A liveprog script (JamesDSP's EEL2 format) picked by the user.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Script {
    pub name: String,
    pub source: String,
}

const SCRIPT: &str = "mochy.liveprog";

pub struct ScriptKnob {
    pub variable: String,
    pub name: String,
    pub def: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub choices: Vec<String>,
}

/// `variable: [alias =] default < min, max [, step [{a, b}]] > name`
fn knob_of(line: &str) -> Option<ScriptKnob> {
    let word = |s: &str| !s.is_empty() && !s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    let (key, rest) = line.split_once(':')?;
    let (head, rest) = rest.split_once('<')?;
    let (range, name) = rest.split_once('>')?;
    let (variable, def) = head.split_once('=').unwrap_or((key, head));
    let (variable, name) = (variable.trim(), name.trim().trim_start_matches('-').trim());
    if !word(key.trim()) || !word(variable) {
        return None;
    }
    let (numbers, choices) = range.split_once('{').unwrap_or((range, ""));
    let mut numbers = numbers.split(',').map(|n| n.trim().parse::<f32>().ok());
    let (min, max) = (numbers.next()??, numbers.next()??);
    let step = numbers.next().flatten().unwrap_or(0.0);
    let choices = choices.trim_end().trim_end_matches('}').split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
    (max > min).then(|| ScriptKnob {
        variable: variable.to_string(),
        name: if name.is_empty() { variable } else { name }.to_string(),
        def: def.trim().parse().unwrap_or(min).clamp(min, max),
        min,
        max,
        step,
        choices,
    })
}

impl Script {
    /// The knobs, declared above the first section.
    pub fn knobs(&self) -> Vec<ScriptKnob> {
        let mut found: Vec<ScriptKnob> = Vec::new();
        for knob in self.source.lines().take_while(|l| !l.trim_start().starts_with('@')).filter_map(knob_of) {
            if found.iter().all(|k| k.variable != knob.variable) {
                found.push(knob);
            }
        }
        found
    }

    fn vars(&self) -> String {
        self.knobs().into_iter().map(|k| k.variable).collect::<Vec<_>>().join("\n")
    }

    /// Scripts without @slider only read their knobs when they start over.
    fn revision(&self, values: &[f32]) -> u32 {
        if self.source.lines().any(|l| l.trim_start().starts_with("@slider")) {
            return 0;
        }
        values.iter().fold(17, |h: u32, v| h.wrapping_mul(31).wrapping_add(v.to_bits()))
    }
}
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Bus {
    pub id: u8,
    pub song_in: bool,
    pub focus: u8,
    pub gain_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    /// destination id to its level
    pub sends: BTreeMap<u8, f32>,
    pub slots: Vec<Slot>,
}

impl Default for Bus {
    fn default() -> Self {
        Self { id: 0, song_in: false, focus: 0, gain_db: 0.0, pan: 0.0, mute: false, solo: false, sends: BTreeMap::from([(MASTER, 1.0)]), slots: Vec::new() }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Mixer {
    pub enabled: bool,
    pub buses: Vec<Bus>,
    pub master: Bus,
    pub next_uid: u64,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            enabled: false,
            buses: vec![Bus { song_in: true, ..Bus::default() }],
            master: Bus { id: MASTER, sends: BTreeMap::new(), ..Bus::default() },
            next_uid: 1,
        }
    }
}

impl Mixer {
    pub fn all(&self) -> impl Iterator<Item = &Bus> {
        self.buses.iter().chain(std::iter::once(&self.master))
    }

    pub fn bus_mut(&mut self, id: u8) -> Option<&mut Bus> {
        if id == MASTER {
            Some(&mut self.master)
        } else {
            self.buses.iter_mut().find(|b| b.id == id)
        }
    }

    pub fn add_bus(&mut self) -> Option<u8> {
        let id = (0..MAX_BUSES).find(|id| self.buses.iter().all(|b| b.id != *id))?;
        self.buses.push(Bus { id, ..Bus::default() });
        Some(id)
    }

    /// The last channel stays: something has to take the song.
    pub fn remove_bus(&mut self, id: u8) {
        if self.buses.len() > 1 {
            self.buses.retain(|b| b.id != id);
            self.buses.iter_mut().for_each(|b| {
                b.sends.remove(&id);
            });
            // without this, losing the only channel fed by the song leaves silence
            if self.buses.iter().all(|b| !b.song_in) {
                self.buses[0].song_in = true;
            }
        }
    }

    /// Whether `from` can send to `to` without closing a loop.
    pub fn can_send(&self, from: u8, to: u8) -> bool {
        if from == to {
            return false;
        }
        let (mut stack, mut seen) = (vec![to], 0u32);
        while let Some(id) = stack.pop() {
            if id == from {
                return false;
            }
            if id == MASTER || seen & (1 << id) != 0 {
                continue;
            }
            seen |= 1 << id;
            if let Some(bus) = self.buses.iter().find(|b| b.id == id) {
                stack.extend(bus.sends.keys().copied());
            }
        }
        true
    }

    pub fn add_slot(&mut self, bus: u8, kind: &Kind) {
        let uid = self.next_uid;
        let slot = Slot { uid, kind: kind.key.clone(), values: kind.params.iter().map(|p| p.def).collect(), bypass: false, script: None };
        self.push_slot(bus, slot);
    }

    /// Adds a script, or says why it does not build.
    pub fn add_script(&mut self, bus: u8, script: Script) -> Result<(), String> {
        if let Some(problem) = mix::check(&script.source) {
            return Err(problem);
        }
        let values = script.knobs().iter().map(|k| k.def).collect();
        self.push_slot(bus, Slot { uid: self.next_uid, kind: SCRIPT.into(), values, bypass: false, script: Some(script) });
        Ok(())
    }

    fn push_slot(&mut self, bus: u8, slot: Slot) {
        if let Some(b) = self.bus_mut(bus).filter(|b| b.slots.len() < MAX_SLOTS) {
            b.slots.push(slot);
            self.next_uid += 1;
        }
    }

    /// Everything that changes how the engine is wired, as opposed to a knob.
    fn shape(&self) -> impl PartialEq + '_ {
        let buses: Vec<_> = self.all().map(|b| (b.id, b.song_in, b.focus, mask(b), b.slots.iter().map(|s| (s.uid, s.kind.as_str(), s.script.as_ref().map(|x| x.revision(&s.values)))).collect::<Vec<_>>())).collect();
        (self.enabled, buses)
    }
}

fn mask(bus: &Bus) -> u32 {
    bus.sends.iter().filter(|(_, level)| **level > 0.0).fold(0, |m, (to, _)| m | 1 << to)
}

/// When someone last looked at the meters, in ms; they cost nothing otherwise.
static LOOKED: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub fn peaks() -> [f32; 35] {
    LOOKED.store(now_ms(), Ordering::Relaxed);
    mix::metering(true);
    mix::peaks()
}

/// Called while playing: stops metering a second after the screen is gone.
pub fn rest_meters() {
    if now_ms().saturating_sub(LOOKED.load(Ordering::Relaxed)) > 1000 {
        mix::metering(false);
    }
}

/// Tells the engine what changed: knobs live, the wiring only when it did.
pub fn push(before: &Mixer, now: &Mixer) {
    if before == now {
        return;
    }
    for b in now.all() {
        mix::control(b.id, b.gain_db, b.pan, b.mute, b.solo);
        if b.id != MASTER {
            (0..=MASTER).for_each(|to| mix::send(b.id, to, b.sends.get(&to).copied().unwrap_or(0.0)));
        }
    }
    if before.shape() != now.shape() {
        mix::begin();
        for b in now.all() {
            mix::bus(b.id, b.song_in, b.focus, mask(b), b.id == MASTER);
            for s in &b.slots {
                let (source, vars, revision) = s.script.as_ref().map_or(("", String::new(), 0), |x| (x.source.as_str(), x.vars(), x.revision(&s.values)));
                mix::slot(b.id, s.uid, &s.kind, source, &vars, revision, &s.values);
            }
        }
        mix::commit(now.enabled);
    }
    for slot in now.all().flat_map(|b| &b.slots) {
        mix::params(slot.uid, &slot.values);
        mix::bypass(slot.uid, slot.bypass);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::phone::Engine;

    fn script(source: &str) -> Script {
        Script { name: "test".into(), source: source.into() }
    }

    #[test]
    fn a_script_declares_its_knobs() {
        let s = script("desc: quieter\ngain: 0.5 <0, 1, 0.01> Gain\nmode: m=1<0,2,1{A,B,C}>-Mode\nnot a knob\n@init\nx: 1<0,1>late\n@sample\nspl0*=gain;");
        let k = s.knobs();
        assert_eq!(k.iter().map(|k| (k.variable.as_str(), k.name.as_str(), k.def)).collect::<Vec<_>>(), [("gain", "Gain", 0.5), ("m", "Mode", 1.0)]);
        assert_eq!(k[1].choices, ["A", "B", "C"]);
        assert_ne!(s.revision(&[0.5, 1.0]), s.revision(&[0.6, 1.0]), "no @slider: a knob starts it over");
        assert_eq!(script("@slider\n").revision(&[1.0]), 0);
    }

    #[test]
    fn broken_and_nosy_scripts_are_refused() {
        let mut m = Mixer::default();
        assert!(m.add_script(0, script("@sample\nspl0 = (;")).is_err());
        assert!(m.add_script(0, script("not a script")).is_err());
        assert!(m.add_script(0, script("@sample\nfopen(\"a\", \"rb\");")).is_err(), "no files for scripts");
        assert!(m.buses[0].slots.is_empty());
        assert!(m.add_script(0, script("@sample\nspl0 *= 0.5;")).is_ok());
    }

    #[test]
    fn removing_the_channel_with_the_song_hands_it_on() {
        let mut m = Mixer::default();
        m.add_bus();
        m.remove_bus(0);
        assert!(m.buses.len() == 1 && m.buses[0].song_in);
    }

    #[test]
    fn channels_cannot_loop() {
        let mut m = Mixer::default();
        let b = m.add_bus().unwrap();
        assert!(m.can_send(0, b));
        m.buses[0].sends.insert(b, 1.0);
        assert!(!m.can_send(b, 0) && !m.can_send(b, b) && m.can_send(b, MASTER));
    }

    // one test for every effect: the engine's mix is shared by the whole program
    #[test]
    fn every_built_in_effect_is_listed_and_changes_the_sound() {
        assert!(kinds().len() >= 8, "only {} effects", kinds().len());
        let song: Vec<i16> = (0..48_000)
            .flat_map(|i| {
                let t = i as f32 / 48_000.0 * std::f32::consts::TAU;
                let beat = if (i / 4800) % 2 == 0 { 20_000.0 } else { 900.0 };
                [((t * 90.0).sin() * beat) as i16, ((t * 2500.0).sin() * beat * 0.7) as i16]
            })
            .collect();
        // the engine goes away with its levels, so they are read while it is still there
        let seen = std::cell::Cell::new([0.0; 35]);
        let play = |mixer: &Mixer, before: &Mixer| {
            push(before, mixer);
            let mut engine = Engine::new(48_000);
            // the effects are built on the engine's own thread
            std::thread::sleep(std::time::Duration::from_millis(400));
            let mut out = vec![0; song.len()];
            song.chunks(1024).zip(out.chunks_mut(1024)).for_each(|(i, o)| engine.process(i, o));
            seen.set(peaks());
            out
        };
        let off = Mixer::default();
        let mut before = off.clone();
        let mut silent = Vec::new();
        for kind in kinds() {
            // some presets sit close to neutral: one of them, or the knobs at an end, has to be heard
            let defaults: Vec<f32> = kind.params.iter().map(|p| p.def).collect();
            let tries = kind.presets.iter().map(|p| p.values.clone()).chain([
                kind.params.iter().map(|p| p.max).collect(),
                kind.params.iter().map(|p| p.min).collect(),
                defaults,
                // first knob at the top, the rest at the bottom: what makes a gate close
                kind.params.iter().enumerate().map(|(i, p)| if i == 0 { p.max } else { p.min }).collect(),
            ]);
            let heard = tries.enumerate().any(|(n, values)| {
                let mut m = Mixer { enabled: true, ..Mixer::default() };
                m.next_uid = before.next_uid + 1;
                m.add_slot(0, kind);
                m.buses[0].slots[0].values = values;
                let heard = play(&m, &before);
                before = m;
                let changed = heard.iter().zip(&song).filter(|(a, b)| a.abs_diff(**b) > 20).count();
                if changed >= 100 {
                    eprintln!("{}: heard on try {n}", kind.name);
                }
                changed >= 100
            });
            if !heard {
                silent.push(kind.name.clone());
            }
        }
        assert!(silent.is_empty(), "never heard: {silent:?}");
        let mut m = Mixer { enabled: true, next_uid: before.next_uid + 1, ..Mixer::default() };
        m.add_script(0, script("gain: 0.5<0,1>Gain\n@sample\nspl0*=gain; spl1*=gain;")).unwrap();
        let halved = play(&m, &before);
        let loud = |b: &[i16]| b[b.len() / 2..].iter().map(|s| s.unsigned_abs() as f64).sum::<f64>();
        let ratio = loud(&halved) / loud(&song);
        assert!((ratio - 0.5).abs() < 0.05, "a script at half gain plays at {ratio}");
        before = m;
        peaks();
        play(&Mixer { enabled: true, ..Mixer::default() }, &before);
        let seen = seen.get();
        assert!(seen[0] > 0.1 && seen[32] > 0.1, "channel 1 and the master show a level: {seen:?}");
        before = Mixer { enabled: true, ..Mixer::default() };
        assert_eq!(play(&off, &before), song, "off is a wire");
    }
}
