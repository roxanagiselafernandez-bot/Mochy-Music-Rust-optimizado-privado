//! The audio lab, laid out like the phone's: the 3d room you drag things around
//! in, its presets and walls, reverb and 8d. Used by Settings and the player.

use serde_json::json;

use super::settings::{action_pill, card_group, row_divider, section_title, slider_row, toggle_row, toggle_row_note};
use super::settings_prefs::build_lab;
use super::Shell;
use crate::audio::lab::{Lab, REVERB_PRESETS};
use crate::audio::room::{Source, PRESETS};
use crate::gfx::{Color, Rect};
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY};
use crate::ui::{col, id, paint, row, sub, text, El, Id, Ui};
use crate::widgets::hover;

const ROOM_H: f32 = 340.0;

/// What's picked in the room picture: an object by index, or you.
#[derive(Default, Clone, Copy, PartialEq)]
enum Pick {
    #[default]
    Voice,
    Object(usize),
    Listener,
}

#[derive(Default)]
struct Held {
    pick: Pick,
    grabbed: bool,
}

pub(super) fn render<'a>(shell: &mut Shell, ui: &mut Ui, dirty: &mut bool) -> El<'a> {
    let before = build_lab(&shell.settings);
    let mut lab = before.clone();
    let stats = shell.player.stats();
    let device = stats.as_ref().and_then(|s| s.output_device.clone()).unwrap_or_default();
    let guess = stats.as_ref().is_some_and(|s| s.output_speaker);
    let speaker = lab.outputs.get(&device).copied().unwrap_or(guess);
    let body = col()
        .w_full()
        .child(intro(ui, &mut lab))
        .child(extra::output(ui, &mut lab, &device, guess))
        .child(room_section(ui, &mut lab, speaker))
        .child(extra::speed(ui, &mut lab))
        .child(extra::spatial(ui, &mut lab))
        .child(reverb_section(ui, &mut lab))
        .child(extra::loudness(ui, &mut lab))
        .child(eight_d_section(ui, &mut lab, shell.player.orbit_phase(), !shell.player.paused()))
        .child(extra::volume(ui, &mut lab))
        // last: it grows with every channel
        .child(super::audiolab_mixer::section(ui, &mut lab, !shell.player.paused()));
    if lab != before {
        super::settings_prefs::set_pref(&mut shell.settings, &["audioLab", "lab"], json!(lab));
        *dirty = true;
    }
    body
}

/// The lab inside the big player: scrolls on its own, sounds at once and is
/// written to disk when the pointer lets go.
pub(super) fn pane<'a>(shell: &mut Shell, ui: &mut Ui, h: f32) -> El<'a> {
    let mut dirty = false;
    let body = render(shell, ui, &mut dirty);
    if dirty {
        shell.player.set_lab(build_lab(&shell.settings));
        shell.settings_ui.save_at = Some(ui.time());
    }
    if !ui.input.down && shell.settings_ui.save_at.take().is_some() {
        shell.backend.update_settings(shell.settings.clone());
    }
    col().id(id("fp-lab-scroll")).w_full().h_full().scroll_y(id("fp-lab-scroll")).child(
        col().w_full().no_shrink().pad(h * 0.09, 12.0, 96.0, 12.0).child(text("AudioLab", bold(30.0, TEXT)).margin(0.0, 0.0, 14.0, 4.0)).child(body),
    )
}

pub(super) fn chips<'a>(ui: &mut Ui, base: Id, names: &[&'static str], active: Option<usize>) -> (El<'a>, Option<usize>) {
    let mut line = row().w_full().wrap().gap(7.0).margin(4.0, 0.0, 10.0, 0.0);
    let mut picked = None;
    for (i, name) in names.iter().enumerate() {
        let me = sub(base, i as u64);
        if ui.clicked(me) {
            picked = Some(i);
        }
        let on = active == Some(i);
        let h = hover(ui, me);
        line = line.child(
            row()
                .id(me)
                .px(13.0)
                .py(7.0)
                .radius(999.0)
                .bg(if on { Color::WHITE } else { Color::WHITE.with_alpha(0.09 + 0.07 * h) })
                .child(text(*name, bold(12.5, if on { Color::BLACK } else { TEXT }))),
        );
    }
    (line, picked)
}

/// A slider over one number of the lab.
fn knob<'a>(ui: &mut Ui, me: &'static str, title: &'static str, value: &mut f32, min: f32, max: f32, shown: String) -> El<'a> {
    let step = if max - min > 10.0 { 1.0 } else { 0.01 };
    let (el, moved) = slider_row(ui, id(me), title, shown, *value, min, max, step);
    if let Some(v) = moved {
        *value = v;
    }
    let hint = hint(me);
    el.child_if(!hint.is_empty(), || text(hint, font(11.5, TEXT_SECONDARY).lines(2)))
}

/// What a slider does, in words for someone who never touched one.
fn hint(knob: &str) -> &'static str {
    match knob {
        "lab-obj-level" => "How loud this part of the song is.",
        "lab-obj-height" => "Lifts the sound above you or brings it down.",
        "lab-obj-width" => "How wide the sound opens around you.",
        "lab-yaw" => "Which way you're looking in the room.",
        "lab-ear" => "How high your ears are.",
        "lab-size" => "A small room sounds close, a big one far away.",
        "lab-amount" => "How much the walls bounce the sound back. At 0% there's no echo.",
        "lab-level" => "Final volume of the 3D Stage. Lower it if it distorts.",
        "lab-rev-mix" => "How much echo you add. Start here.",
        "lab-rev-size" => "From a bathroom to a stadium.",
        "lab-rev-damp" => "Makes the echo darker and softer, like a room with curtains.",
        "lab-rev-pre" => "How long the echo takes to start. More keeps the voice clear.",
        "lab-rev-low" => "Takes the bass out of the echo so it doesn't get muddy.",
        "lab-rev-width" => "How far the echo opens to the sides.",
        "lab-rev-wet" => "Volume of the echo alone.",
        "lab-rev-dry" => "Volume of the original song.",
        "lab-8d-speed" => "How fast the song goes round your head.",
        "lab-8d-depth" => "How far it moves to each side.",
        "lab-speed" => "How fast the song plays.",
        "lab-pitch" => "Makes it higher or lower without changing the speed. 12 is a whole octave.",
        "lab-feed-hz" => "Up to which frequency both ears share the sound. Higher blends more.",
        "lab-feed-db" => "How soft the shared sound is. A lower number blends more.",
        "lab-spk-angle" => "How far apart the pretend speakers are.",
        "lab-spk-amount" => "How much you notice the effect.",
        "lab-loud-boost" => "Extra volume.",
        "lab-loud-comp" => "Brings quiet and loud parts closer together.",
        "lab-curve-exp" => "With a higher number, low volumes get finer.",
        "lab-curve-limit" => "The loudest the slider can go. Good for looking after your ears.",
        _ => "",
    }
}

/// A section's name with what it's for under it.
pub(super) fn section_head<'a>(title: &'static str, about: &'static str) -> El<'a> {
    col().w_full().child(section_title(title)).child(text(about, font(12.5, TEXT_SECONDARY).line_height(1.35)).margin(0.0, 0.0, 10.0, 4.0))
}

/// What the lab is, and the way back to how it came. It asks twice, and keeps saved mixes and what each output is.
fn intro<'a>(ui: &mut Ui, lab: &mut Lab) -> El<'a> {
    let me = id("lab-reset");
    let now = ui.time();
    let asked = *ui.memory::<Option<f32>>(me);
    let sure = asked.is_some_and(|at| now - at < 4.0);
    if ui.clicked(me) {
        if sure {
            *lab = lab.as_new();
        }
        *ui.memory::<Option<f32>>(me) = (!sure).then_some(now);
    }
    let label = if sure { "Press again to reset" } else { "Reset AudioLab" };
    let about = "Play with how your music sounds. Nothing here changes your songs: if it sounds odd, reset it and it goes back to normal.";
    col()
        .w_full()
        .gap(12.0)
        .margin(0.0, 0.0, 12.0, 4.0)
        .child(text(about, font(13.5, TEXT_SECONDARY).line_height(1.4)))
        .child(row().child(action_pill(ui, me, label, sure, false)))
}

pub(super) fn percent(v: f32) -> String {
    format!("{}%", (v * 100.0).round() as i32)
}

fn color_of(source: Source) -> Color {
    match source {
        Source::Vocal => Color::rgba(1.0, 1.0, 1.0, 1.0),
        Source::Center => Color::rgba(0.98, 0.76, 0.36, 1.0),
        Source::Left => Color::rgba(0.45, 0.72, 1.0, 1.0),
        Source::Right => Color::rgba(0.45, 0.9, 0.75, 1.0),
        Source::Ambience => Color::rgba(0.76, 0.6, 1.0, 1.0),
        Source::Sub => Color::rgba(1.0, 0.5, 0.5, 1.0),
    }
}

fn name_of(source: Source) -> &'static str {
    match source {
        Source::Vocal => "Voice",
        Source::Center => "Middle",
        Source::Left => "Left",
        Source::Right => "Right",
        Source::Ambience => "Ambience",
        Source::Sub => "Bass",
    }
}

/// The room seen from above, inside the box it's given: you face the top.
fn floor(area: Rect) -> Rect {
    let h = area.h - 28.0;
    let w = (h / 1.3).min(area.w - 28.0);
    Rect::new(area.x + (area.w - w) / 2.0, area.y + 14.0, w, h)
}

fn spot(floor: Rect, x: f32, z: f32) -> (f32, f32) {
    (floor.x + floor.w * (x + 1.0) / 2.0, floor.y + floor.h * (1.0 - z) / 2.0)
}

fn room_picture<'a>(ui: &mut Ui, lab: &mut Lab) -> (El<'a>, Pick) {
    let me = id("lab-room");
    let room = &mut lab.room;
    let pointer = ui.input.pointer;
    let pressed = ui.input.pressed;
    let dragging = ui.dragging(me);
    let area = ui.rect(me);
    let held = ui.memory::<Held>(me);
    if matches!(held.pick, Pick::Object(i) if i >= room.objects.len()) {
        held.pick = Pick::Voice;
    }
    if let (Some(area), Some((px, py)), true) = (area, pointer, dragging) {
        let floor = floor(area);
        if pressed {
            let near = |x: f32, z: f32| {
                let (sx, sy) = spot(floor, x, z);
                (sx - px).hypot(sy - py)
            };
            let mut best = (near(room.listener.x, room.listener.z), Pick::Listener);
            for (i, o) in room.objects.iter().enumerate() {
                let d = near(o.x, o.z);
                if d < best.0 {
                    best = (d, Pick::Object(i));
                }
            }
            held.grabbed = best.0 < 22.0;
            if held.grabbed {
                held.pick = best.1;
            }
        } else if held.grabbed {
            let x = ((px - floor.x) / floor.w * 2.0 - 1.0).clamp(-1.0, 1.0);
            let z = (1.0 - (py - floor.y) / floor.h * 2.0).clamp(-1.0, 1.0);
            match held.pick {
                Pick::Listener => (room.listener.x, room.listener.z) = (x, z),
                Pick::Object(i) if i < room.objects.len() => (room.objects[i].x, room.objects[i].z) = (x, z),
                _ => {}
            }
        }
    }
    // the voice is picked until something else is grabbed
    let pick = match held.pick {
        Pick::Voice => Pick::Object(0),
        Pick::Object(i) if i >= room.objects.len() => Pick::Object(0),
        p => p,
    };
    let dots: Vec<(f32, f32, Color, &'static str, bool)> = room
        .objects
        .iter()
        .enumerate()
        .map(|(i, o)| (o.x, o.z, color_of(o.source), name_of(o.source), pick == Pick::Object(i)))
        .collect();
    let you = room.listener;
    let on = room.enabled;
    let picture = paint(move |p, area| {
        let floor = floor(area);
        p.scene.fill(floor, 14.0, Color::WHITE.with_alpha(0.035));
        p.scene.stroke(floor, 14.0, 1.0, Color::WHITE.with_alpha(0.14));
        let fade = if on { 1.0 } else { 0.35 };
        let (cx, cy) = spot(floor, you.x, you.z);
        for r in [34.0, 68.0, 102.0] {
            p.scene.stroke(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, 1.0, Color::WHITE.with_alpha(0.05 * fade));
        }
        for (x, z, color, name, picked) in dots {
            let (sx, sy) = spot(floor, x, z);
            p.scene.soft(Rect::new(sx - 11.0, sy - 11.0, 22.0, 22.0), 11.0, 16.0, color.with_alpha(0.3 * fade));
            p.scene.fill(Rect::new(sx - 9.0, sy - 9.0, 18.0, 18.0), 9.0, color.with_alpha(fade));
            if picked {
                p.scene.stroke(Rect::new(sx - 14.0, sy - 14.0, 28.0, 28.0), 14.0, 2.0, Color::WHITE);
            }
            // voice, middle and bass start in a row ahead, so their names go three ways
            let (tx, ty) = match name {
                "Middle" => (sx - 52.0, sy - 16.0),
                "Bass" => (sx - 14.0, sy - 30.0),
                _ => (sx + 16.0, sy - 7.0),
            };
            p.scene.text(p.text, crate::i18n::tr_str(name), tx, ty, &font(11.0, TEXT_SECONDARY));
        }
        // you: a ring with a nose showing where you face
        p.scene.stroke(Rect::new(cx - 10.0, cy - 10.0, 20.0, 20.0), 10.0, 3.0, Color::WHITE);
        let (nx, ny) = (you.yaw.to_radians().sin() * 16.0, -you.yaw.to_radians().cos() * 16.0);
        p.scene.fill(Rect::new(cx + nx - 3.0, cy + ny - 3.0, 6.0, 6.0), 3.0, Color::WHITE);
        if pick == Pick::Listener {
            p.scene.stroke(Rect::new(cx - 15.0, cy - 15.0, 30.0, 30.0), 15.0, 2.0, Color::WHITE);
        }
    })
    .id(me)
    .w_full()
    .h(ROOM_H)
    .no_shrink();
    (picture, pick)
}

fn room_section<'a>(ui: &mut Ui, lab: &mut Lab, speaker: bool) -> El<'a> {
    let (on_row, flipped) = toggle_row_note(ui, id("lab-room-on"), None, "3D Stage", ("Puts the voice, the bass and the rest around you in a room. Drag the dots to move them.", TEXT_SECONDARY), lab.room.enabled);
    if flipped {
        lab.room.enabled = !lab.room.enabled;
    }
    let (picture, pick) = room_picture(ui, lab);

    let mut picked = card_group();
    let title = match pick {
        Pick::Object(i) if i < lab.room.objects.len() => name_of(lab.room.objects[i].source),
        _ => "You",
    };
    match pick {
        Pick::Object(i) if i < lab.room.objects.len() => {
            let o = &mut lab.room.objects[i];
            let shown = format!("{:+.1} dB", o.level_db);
            picked = picked.child(knob(ui, "lab-obj-level", "Volume", &mut o.level_db, -12.0, 6.0, shown));
            let shown = percent(o.y);
            picked = picked.child(row_divider()).child(knob(ui, "lab-obj-height", "Height", &mut o.y, 0.0, 1.0, shown));
            if o.source == Source::Ambience {
                let shown = percent(o.width);
                picked = picked.child(row_divider()).child(knob(ui, "lab-obj-width", "Spread", &mut o.width, 0.0, 1.0, shown));
            }
            let (mute, flip_mute) = toggle_row_note(ui, id("lab-obj-mute"), None, "Mute", ("This part of the song isn't heard.", TEXT_SECONDARY), o.muted);
            let (solo, flip_solo) = toggle_row_note(ui, id("lab-obj-solo"), None, "Solo", ("Only this part is heard.", TEXT_SECONDARY), o.solo);
            o.muted ^= flip_mute;
            o.solo ^= flip_solo;
            picked = picked.child(row_divider()).child(mute).child(solo);
        }
        _ => {
            let shown = format!("{:.0}°", lab.room.listener.yaw);
            picked = picked.child(knob(ui, "lab-yaw", "Facing", &mut lab.room.listener.yaw, -180.0, 180.0, shown));
            let shown = percent(lab.room.listener.y);
            picked = picked.child(row_divider()).child(knob(ui, "lab-ear", "Ear height", &mut lab.room.listener.y, 0.0, 1.0, shown));
        }
    }

    let names: Vec<&'static str> = PRESETS.iter().map(|p| p.name).collect();
    let current = PRESETS.iter().position(|p| {
        let r = p.room();
        r.objects == lab.room.objects && r.listener == lab.room.listener && r.size == lab.room.size && r.walls == lab.room.walls && r.amount == lab.room.amount
    });
    let (presets, chosen) = chips(ui, id("lab-preset"), &names, current);
    if let Some(i) = chosen {
        let kept = (lab.room.enabled, lab.room.keep_3d, lab.room.level_db);
        lab.room = PRESETS[i].room();
        (lab.room.enabled, lab.room.keep_3d, lab.room.level_db) = kept;
    }

    use crate::audio::room::Walls;
    const WALLS: [Walls; 3] = [Walls::Soft, Walls::Wood, Walls::Concrete];
    let (walls, wall) = chips(ui, id("lab-walls"), &["Soft", "Wood", "Concrete"], WALLS.iter().position(|w| *w == lab.room.walls));
    if let Some(i) = wall {
        lab.room.walls = WALLS[i];
    }
    let (w, d, _) = lab.room.dimensions();
    let shown = format!("{w:.0} × {d:.0} m");
    let size = knob(ui, "lab-size", "Room size", &mut lab.room.size, 0.0, 1.0, shown);
    let shown = percent(lab.room.amount);
    let amount = knob(ui, "lab-amount", "Room amount", &mut lab.room.amount, 0.0, 1.0, shown);
    let shown = format!("{:+.1} dB", lab.room.level_db);
    let level = knob(ui, "lab-level", "Output level", &mut lab.room.level_db, -12.0, 6.0, shown);
    let mut sounds = card_group().child(size).child(row_divider()).child(amount).child(row_divider()).child(level);
    if speaker {
        let (keep, flip) = toggle_row_note(ui, id("lab-keep-3d"), None, "Keep 3D on speakers", ("The effect is made for headphones, on speakers it can sound odd.", TEXT_SECONDARY), lab.room.keep_3d);
        lab.room.keep_3d ^= flip;
        sounds = sounds.child(row_divider()).child(keep);
    }

    const ADD: [&str; 6] = ["+ Voice", "+ Middle", "+ Left", "+ Right", "+ Ambience", "+ Bass"];
    const SOURCES: [Source; 6] = [Source::Vocal, Source::Center, Source::Left, Source::Right, Source::Ambience, Source::Sub];
    let (add, added) = chips(ui, id("lab-add"), &ADD, None);
    if let Some(i) = added {
        lab.room.add(SOURCES[i]);
    }
    // only the extra copies can go: the first of each kind is muted instead
    let mut remove = col();
    if let Pick::Object(i) = pick {
        if lab.room.objects.get(i).is_some_and(|o| lab.room.objects[..i].iter().any(|x| x.source == o.source)) {
            let (el, gone) = chips(ui, id("lab-remove"), &["Remove this sound"], None);
            if gone.is_some() {
                lab.room.objects.remove(i);
            }
            remove = el;
        }
    }

    col()
        .w_full()
        .child(card_group().child(on_row))
        .child(picture)
        .child(text("Drag the dots. The ring is you. Best with headphones.", font(12.0, TEXT_SECONDARY)).margin(0.0, 0.0, 4.0, 8.0))
        .child(section_title(title))
        .child(picked)
        .child(remove)
        .child(add)
        .child(section_title("Presets"))
        .child(presets)
        .child(section_title("Room"))
        .child(walls)
        .child(sounds)
}

fn reverb_section<'a>(ui: &mut Ui, lab: &mut Lab) -> El<'a> {
    let r = &mut lab.reverb;
    let (on_row, flipped) = toggle_row(ui, id("lab-rev-on"), None, "Reverb", r.enabled);
    r.enabled ^= flipped;
    let names: Vec<&'static str> = REVERB_PRESETS.iter().map(|p| p.name).collect();
    let current = REVERB_PRESETS.iter().position(|p| {
        let mut x = p.reverb();
        x.enabled = r.enabled;
        x == *r
    });
    let (presets, chosen) = chips(ui, id("lab-rev-preset"), &names, current);
    if let Some(i) = chosen {
        let enabled = r.enabled;
        *r = REVERB_PRESETS[i].reverb();
        r.enabled = enabled;
    }
    let mut group = card_group();
    let shown = percent(r.mix);
    group = group.child(knob(ui, "lab-rev-mix", "Mix", &mut r.mix, 0.0, 1.0, shown));
    let shown = percent(r.room_size);
    group = group.child(row_divider()).child(knob(ui, "lab-rev-size", "Size", &mut r.room_size, 0.0, 1.0, shown));
    let shown = percent(r.damping);
    group = group.child(row_divider()).child(knob(ui, "lab-rev-damp", "Damping", &mut r.damping, 0.0, 1.0, shown));
    let shown = format!("{:.0} ms", r.pre_delay_ms);
    group = group.child(row_divider()).child(knob(ui, "lab-rev-pre", "Pre-delay", &mut r.pre_delay_ms, 0.0, 150.0, shown));
    let shown = format!("{:.0} Hz", r.low_cut_hz);
    group = group.child(row_divider()).child(knob(ui, "lab-rev-low", "Low cut", &mut r.low_cut_hz, 20.0, 1000.0, shown));
    let shown = percent(r.width);
    group = group.child(row_divider()).child(knob(ui, "lab-rev-width", "Width", &mut r.width, 0.0, 1.0, shown));
    let shown = percent(r.wet);
    group = group.child(row_divider()).child(knob(ui, "lab-rev-wet", "Wet", &mut r.wet, 0.0, 1.0, shown));
    let shown = percent(r.dry);
    group = group.child(row_divider()).child(knob(ui, "lab-rev-dry", "Dry", &mut r.dry, 0.0, 1.0, shown));
    col().w_full().child(section_head("Reverb", "Adds echo, as if the song played in a hall. Pick a place below and set how much with Mix.")).child(card_group().child(on_row)).child(presets).child(group)
}

/// The head with the song going round it.
fn orbit<'a>(ui: &mut Ui, me: Id, turn: f32, depth: f32, on: bool, playing: bool) -> El<'a> {
    if on && playing {
        ui.keep_moving();
    }
    let turn = if on { turn } else { 0.0 };
    paint(move |p, area| {
        let (cx, cy, r) = (area.x + area.w / 2.0, area.y + area.h / 2.0, area.h / 2.0 - 14.0);
        p.scene.stroke(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, 1.0, Color::WHITE.with_alpha(0.12));
        p.scene.stroke(Rect::new(cx - 13.0, cy - 13.0, 26.0, 26.0), 13.0, 3.0, Color::WHITE.with_alpha(0.8));
        let (x, y) = (cx + turn.sin() * depth * r, cy - turn.cos() * r);
        let dot = Color::WHITE.with_alpha(if on { 1.0 } else { 0.3 });
        p.scene.soft(Rect::new(x - 9.0, y - 9.0, 18.0, 18.0), 9.0, 16.0, dot.with_alpha(0.35));
        p.scene.fill(Rect::new(x - 8.0, y - 8.0, 16.0, 16.0), 8.0, dot);
    })
    .id(me)
    .w_full()
    .h(150.0)
    .no_shrink()
}

fn eight_d_section<'a>(ui: &mut Ui, lab: &mut Lab, turn: f32, playing: bool) -> El<'a> {
    let e = &mut lab.eight_d;
    let (on_row, flipped) = toggle_row(ui, id("lab-8d-on"), None, "8D audio", e.enabled);
    e.enabled ^= flipped;
    let picture = orbit(ui, id("lab-orbit"), turn, e.depth, e.enabled, playing);
    let shown = crate::i18n::tr(format!("{:.0} s a turn", 1.0 / e.speed_hz.max(0.05)).into()).into_owned();
    let speed = knob(ui, "lab-8d-speed", "Speed", &mut e.speed_hz, 0.05, 0.5, shown);
    let shown = percent(e.depth);
    let depth = knob(ui, "lab-8d-depth", "Depth", &mut e.depth, 0.0, 1.0, shown);
    col().w_full().child(section_head("8D", "The song goes round your head. It only works with headphones.")).child(card_group().child(on_row)).child(picture).child(card_group().child(speed).child(row_divider()).child(depth))
}

#[path = "audiolab_extra.rs"]
mod extra;
