//! The 3d room's settings and ready-made rooms, the same numbers as the phone's
//! StageSettings.kt and StagePresets.kt.

use serde::{Deserialize, Serialize};

/// The parameter array's layout, as in cpp/stage/engine.h.
const OBJECTS: usize = 13;
const STRIDE: usize = 5;
const COPIES: usize = 4;
const KINDS: usize = 6;
pub const PARAM_COUNT: usize = OBJECTS + KINDS * COPIES * STRIDE;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Source {
    Vocal,
    Center,
    Left,
    Right,
    Ambience,
    Sub,
}

/// x and z run -1..1 from wall to wall (z ahead), y 0..1 floor to ceiling.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Object {
    pub source: Source,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub level_db: f32,
    pub muted: bool,
    pub solo: bool,
    pub width: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Listener {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// degrees, right is positive
    pub yaw: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Walls {
    Soft,
    Wood,
    Concrete,
}

impl Walls {
    /// (absorption, damping)
    fn values(self) -> (f32, f32) {
        match self {
            Walls::Soft => (0.45, 0.7),
            Walls::Wood => (0.22, 0.45),
            Walls::Concrete => (0.08, 0.15),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Room {
    pub enabled: bool,
    /// keep the two-ears 3d even on speakers, instead of plain stereo placement
    #[serde(default)]
    pub keep_3d: bool,
    pub objects: Vec<Object>,
    pub listener: Listener,
    /// 0 a small studio .. 1 a concert hall
    pub size: f32,
    pub walls: Walls,
    pub amount: f32,
    pub level_db: f32,
}

impl Default for Room {
    fn default() -> Self {
        PRESETS[0].room()
    }
}

impl Room {
    /// (width, depth, height) in metres
    pub fn dimensions(&self) -> (f32, f32, f32) {
        let width = 3.5 * (22.0f32 / 3.5).powf(self.size);
        (width, width * 1.3, 2.6 + 6.4 * self.size.powf(1.5))
    }

    pub fn count(&self, source: Source) -> usize {
        self.objects.iter().filter(|o| o.source == source).count()
    }

    /// Another copy of a sound, a step to the side so it can be grabbed.
    pub fn add(&mut self, source: Source) -> Option<usize> {
        let n = self.count(source);
        if n >= COPIES {
            return None;
        }
        let base = PRESETS[0].room().objects.into_iter().find(|o| o.source == source)?;
        let x = (base.x + 0.25 * (n as f32) * if base.x > 0.0 { -1.0 } else { 1.0 }).clamp(-1.0, 1.0);
        self.objects.push(Object { x, ..base });
        Some(self.objects.len() - 1)
    }

    pub fn params(&self, speaker: bool) -> [f32; PARAM_COUNT] {
        let mut v = [0.0; PARAM_COUNT];
        let (w, d, h) = self.dimensions();
        let (absorption, damping) = self.walls.values();
        let l = self.listener;
        v[..OBJECTS].copy_from_slice(&[
            if self.enabled { 1.0 } else { 0.0 },
            if speaker && !self.keep_3d { 1.0 } else { 0.0 },
            w,
            d,
            h,
            absorption,
            damping,
            self.amount,
            l.x * w / 2.0,
            l.y * h,
            l.z * d / 2.0,
            l.yaw,
            gain(self.level_db),
        ]);
        let soloing = self.objects.iter().any(|o| o.solo && !o.muted);
        for kind in 0..KINDS {
            let copies: Vec<&Object> = self.objects.iter().filter(|o| o.source as usize == kind).take(COPIES).collect();
            for (i, o) in copies.iter().enumerate() {
                // every copy plays the same sound, so together they stay as loud as one
                let level = if o.muted || (soloing && !o.solo) { 0.0 } else { gain(o.level_db) };
                let at = OBJECTS + (kind * COPIES + i) * STRIDE;
                v[at..at + STRIDE].copy_from_slice(&[o.x * w / 2.0, o.y * h, o.z * d / 2.0, level / copies.len() as f32, o.width]);
            }
        }
        v
    }
}

fn gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

type Spot = (f32, f32, f32);

pub struct Preset {
    pub name: &'static str,
    vocal: Spot,
    center: Spot,
    left: Spot,
    right: Spot,
    ambience: Spot,
    width: f32,
    subs: &'static [Spot],
    listener: Spot,
    size: f32,
    walls: Walls,
    amount: f32,
}

impl Preset {
    pub fn room(&self) -> Room {
        let object = |source, (x, y, z): Spot, width| Object { source, x, y, z, level_db: 0.0, muted: false, solo: false, width };
        let mut objects = vec![
            object(Source::Vocal, self.vocal, self.width),
            object(Source::Center, self.center, self.width),
            object(Source::Left, self.left, self.width),
            object(Source::Right, self.right, self.width),
            object(Source::Ambience, self.ambience, self.width),
        ];
        objects.extend(self.subs.iter().map(|s| object(Source::Sub, *s, 0.6)));
        let (x, y, z) = self.listener;
        Room {
            enabled: false,
            keep_3d: false,
            objects,
            listener: Listener { x, y, z, yaw: 0.0 },
            size: self.size,
            walls: self.walls,
            amount: self.amount,
            level_db: 0.0,
        }
    }
}

macro_rules! preset {
    ($name:literal, $v:expr, $c:expr, $l:expr, $r:expr, $a:expr, $width:expr, $subs:expr, $listener:expr, $size:expr, $walls:ident, $amount:expr) => {
        Preset { name: $name, vocal: $v, center: $c, left: $l, right: $r, ambience: $a, width: $width, subs: $subs, listener: $listener, size: $size, walls: Walls::$walls, amount: $amount }
    };
}

pub const PRESETS: &[Preset] = &[
    preset!("Studio", (0.0, 0.42, 0.45), (0.0, 0.4, 0.52), (-0.62, 0.4, 0.42), (0.62, 0.4, 0.42), (0.0, 0.75, -0.7), 0.6, &[(0.0, 0.06, 0.55)], (0.0, 0.39, -0.2), 0.18, Wood, 0.35),
    preset!("Living room", (0.0, 0.38, 0.6), (0.0, 0.3, 0.7), (-0.8, 0.36, 0.6), (0.8, 0.36, 0.6), (0.0, 0.6, -0.85), 0.9, &[(-0.85, 0.05, 0.85)], (0.0, 0.35, -0.15), 0.3, Soft, 0.45),
    preset!("Front row", (0.0, 0.3, 0.55), (0.0, 0.25, 0.75), (-0.45, 0.28, 0.6), (0.45, 0.28, 0.6), (0.0, 0.6, -0.8), 1.0, &[(-0.6, 0.04, 0.7), (0.6, 0.04, 0.7)], (0.0, 0.21, -0.3), 0.6, Wood, 0.55),
    preset!("On stage", (0.0, 0.3, 0.25), (0.0, 0.25, -0.45), (-0.7, 0.28, 0.05), (0.7, 0.28, 0.05), (0.0, 0.5, 0.9), 1.0, &[(0.0, 0.04, -0.5)], (0.0, 0.27, 0.0), 0.45, Wood, 0.4),
    preset!("Around you", (0.0, 0.38, 0.5), (0.0, 0.9, 0.1), (-0.75, 0.38, -0.35), (0.75, 0.38, -0.35), (0.0, 0.85, -0.6), 0.8, &[(0.0, 0.05, 0.6)], (0.0, 0.35, 0.0), 0.3, Soft, 0.4),
    preset!("Concert hall", (0.0, 0.2, 0.55), (0.0, 0.18, 0.7), (-0.4, 0.2, 0.6), (0.4, 0.2, 0.6), (0.0, 0.6, -0.2), 1.0, &[(0.0, 0.02, 0.6)], (0.0, 0.15, -0.35), 0.9, Concrete, 0.7),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::phone::Stage;

    /// half a second of a stereo song: one tone per side
    fn song() -> Vec<i16> {
        (0..24_000)
            .flat_map(|i| {
                let t = i as f32 / 48_000.0;
                let l = (t * 440.0 * std::f32::consts::TAU).sin();
                let r = (t * 660.0 * std::f32::consts::TAU).sin();
                // and a voice in the middle, the same on both sides
                let v = (t * 300.0 * std::f32::consts::TAU).sin();
                [((l + v) * 6000.0) as i16, ((r + v) * 6000.0) as i16]
            })
            .collect()
    }

    fn play(room: &Room) -> Vec<i16> {
        play_on(room, false)
    }

    fn play_on(room: &Room, speaker: bool) -> Vec<i16> {
        let input = song();
        let mut output = vec![0; input.len()];
        let mut stage = Stage::new(48_000);
        stage.set(&room.params(speaker));
        for (i, o) in input.chunks(1024).zip(output.chunks_mut(1024)) {
            stage.process(i, o);
        }
        output
    }

    /// mean difference, over the second half, so the fade in doesn't count
    fn apart(a: &[i16], b: &[i16]) -> f32 {
        let half = a.len() / 2;
        a[half..].iter().zip(&b[half..]).map(|(x, y)| (*x as f32 - *y as f32).abs()).sum::<f32>() / half as f32
    }

    fn on() -> Room {
        Room { enabled: true, ..Room::default() }
    }

    #[test]
    fn off_passes_the_song_untouched() {
        assert_eq!(play(&Room::default()), song());
    }

    #[test]
    fn every_control_changes_the_sound() {
        let base = play(&on());
        assert!(apart(&base, &song()) > 100.0, "the room is audible");
        let mut moved = on();
        moved.objects[0].x = -0.9;
        let changes = [
            ("size", Room { size: 0.9, ..on() }),
            ("walls", Room { walls: Walls::Concrete, ..on() }),
            ("amount", Room { amount: 0.9, ..on() }),
            ("level", Room { level_db: -6.0, ..on() }),
            ("facing", Room { listener: Listener { yaw: 90.0, ..on().listener }, ..on() }),
            ("voice moved", moved),
        ];
        for (name, room) in changes {
            assert!(apart(&base, &play(&room)) > 20.0, "{name} changes nothing");
        }
        assert!(apart(&base, &play_on(&on(), true)) > 20.0, "on speakers it is plain stereo");
        assert_eq!(play_on(&Room { keep_3d: true, ..on() }, true), base);
    }

    #[test]
    fn sounds_can_be_added_up_to_four_of_a_kind() {
        let mut room = on();
        while room.add(Source::Left).is_some() {}
        assert_eq!(room.count(Source::Left), 4);
        let mut extra = on();
        extra.add(Source::Ambience);
        let moved = apart(&play(&on()), &play(&extra));
        assert!(moved > 0.5, "{moved}");
    }

    #[test]
    fn presets_sound_different() {
        let heard: Vec<Vec<i16>> = PRESETS.iter().map(|p| play(&Room { enabled: true, ..p.room() })).collect();
        for i in 1..heard.len() {
            assert!(apart(&heard[0], &heard[i]) > 20.0, "{} sounds like Studio", PRESETS[i].name);
        }
    }
}
