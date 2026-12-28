//! The mixer screen: channels with their effect chains, sends into each other
//! and the master, and mixes saved under a name.

use std::sync::mpsc::{channel as mailbox, Receiver, TryRecvError};

use super::audiolab::{section_head, chips, percent};
use super::settings::{card_group, row_divider, section_title, slider_row, toggle_row};
use crate::audio::lab::{Lab, Mix};
use crate::audio::mixer::{kind, kinds, peaks, Mixer, Script, FOCUS, MASTER, MAX_SLOTS};
use crate::gfx::{Color, Rect};
use crate::theme::{font, TEXT_SECONDARY};
use crate::ui::{col, id, id_at, id_pair, paint, text, El, Ui};
use crate::widgets::{text_field, TextFieldOpts};

const CHANNELS: [&str; 16] = [
    "Channel 1", "Channel 2", "Channel 3", "Channel 4", "Channel 5", "Channel 6", "Channel 7", "Channel 8", "Channel 9", "Channel 10", "Channel 11",
    "Channel 12", "Channel 13", "Channel 14", "Channel 15", "Channel 16",
];

fn name_of(bus: u8) -> &'static str {
    CHANNELS.get(bus as usize).copied().unwrap_or("Master")
}

#[derive(Default)]
struct Held {
    /// the channel whose list of effects is open
    adding: Option<u8>,
    name: String,
    /// a script being picked in the system's dialog, for the channel it's for
    picking: Option<(u8, Receiver<Option<Result<Script, String>>>)>,
    /// why the last script was refused
    problem: Option<(u8, String)>,
    /// each channel's level, falling back slowly
    levels: [f32; 17],
}

/// Asks for a script file without holding up the window.
fn pick_script() -> Receiver<Option<Result<Script, String>>> {
    let (send, receive) = mailbox();
    std::thread::spawn(move || {
        let picked = crate::system::pick_file_now("Load a mixer script", "EEL2 scripts", &["eel", "txt"]).map(|path| {
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::metadata(&path).map(|m| m.len()) {
                Ok(size) if size > 1_000_000 => Err("That file is too big for a script.".to_string()),
                _ => std::fs::read_to_string(&path).map(|source| Script { name, source }).map_err(|e| e.to_string()),
            }
        });
        let _ = send.send(picked);
    });
    receive
}

/// A thin bar from -48 dB to full.
fn meter<'a>(level: f32) -> El<'a> {
    let t = (1.0 + 20.0 * level.max(1e-6).log10() / 48.0).clamp(0.0, 1.0);
    paint(move |p, a| {
        p.scene.fill(Rect::new(a.x, a.y, a.w, a.h), 2.0, Color::WHITE.with_alpha(0.08));
        let hot = if level >= 1.0 { Color::rgba(1.0, 0.4, 0.4, 1.0) } else { Color::WHITE.with_alpha(0.85) };
        p.scene.fill(Rect::new(a.x, a.y, a.w * t, a.h), 2.0, hot);
    })
    .w_full()
    .h(4.0)
    .no_shrink()
    .margin(0.0, 0.0, 8.0, 0.0)
}

pub(super) fn section<'a>(ui: &mut Ui, lab: &mut Lab, playing: bool) -> El<'a> {
    let (on_row, flipped) = toggle_row(ui, id("mix-on"), None, "Effects mixer", lab.mixer.enabled);
    lab.mixer.enabled ^= flipped;
    let mut body = col().w_full().child(section_head("Mixer", "For the curious: chains of effects, like in a studio. Each channel has its own effects and can be sent to another one.")).child(card_group().child(on_row));
    if !lab.mixer.enabled {
        return body;
    }
    if playing {
        ui.keep_moving();
    }
    let seen = peaks();
    let levels = &mut ui.memory::<Held>(id("mix-held")).levels;
    for (i, level) in levels.iter_mut().enumerate() {
        *level = seen[i * 2].max(seen[i * 2 + 1]).max(*level * 0.93);
    }
    let levels = *levels;
    let held = ui.memory::<Held>(id("mix-held"));
    let answer = held.picking.as_ref().map(|(bus, from)| (*bus, from.try_recv()));
    match answer {
        Some((bus, Ok(picked))) => {
            held.picking = None;
            let refused = picked.and_then(|found| found.and_then(|script| lab.mixer.add_script(bus, script)).err());
            held.problem = refused.map(|why| (bus, why));
        }
        Some((_, Err(TryRecvError::Disconnected))) => held.picking = None,
        Some((_, Err(TryRecvError::Empty))) => ui.keep_moving(),
        None => {}
    }
    let ids: Vec<u8> = lab.mixer.all().map(|b| b.id).collect();
    for bus in ids {
        body = body.child(channel(ui, &mut lab.mixer, bus, levels[bus as usize]));
    }
    let (add, chosen) = chips(ui, id("mix-new"), &["+ Channel", "Reset mixer"], None);
    match chosen {
        Some(0) => {
            lab.mixer.add_bus();
        }
        Some(_) => lab.mixer = Mixer { enabled: true, next_uid: lab.mixer.next_uid, ..Mixer::default() },
        None => {}
    }
    body.child(add).child(saved(ui, lab))
}

fn channel<'a>(ui: &mut Ui, mixer: &mut Mixer, me: u8, level: f32) -> El<'a> {
    let n = me as usize;
    let can_remove = mixer.buses.len() > 1;
    let targets: Vec<u8> = mixer.buses.iter().map(|b| b.id).chain([MASTER]).filter(|to| me != MASTER && mixer.can_send(me, *to)).collect();
    let Some(bus) = mixer.bus_mut(me) else { return col() };

    let mut strip = card_group();
    let shown = format!("{:+.1} dB", bus.gain_db);
    let (el, moved) = slider_row(ui, id_at("mix-gain", n), "Level", shown, bus.gain_db, -24.0, 12.0, 0.1);
    bus.gain_db = moved.unwrap_or(bus.gain_db);
    strip = strip.child(el);
    let shown = if bus.pan.abs() < 0.01 { crate::i18n::tr_str("Center").to_string() } else { crate::i18n::tr(format!("{} {}", percent(bus.pan.abs()), if bus.pan < 0.0 { "L" } else { "R" }).into()).into_owned() };
    let (el, moved) = slider_row(ui, id_at("mix-pan", n), "Pan", shown, bus.pan, -1.0, 1.0, 0.01);
    bus.pan = moved.unwrap_or(bus.pan);
    strip = strip.child(row_divider()).child(el);
    let (mute, flip) = toggle_row(ui, id_at("mix-mute", n), None, "Mute", bus.mute);
    bus.mute ^= flip;
    strip = strip.child(row_divider()).child(mute);
    if me != MASTER {
        let (solo, flip) = toggle_row(ui, id_at("mix-solo", n), None, "Solo", bus.solo);
        bus.solo ^= flip;
        let (song, flip_song) = toggle_row(ui, id_at("mix-song", n), None, "Takes the song", bus.song_in);
        bus.song_in ^= flip_song;
        strip = strip.child(solo).child(song);
        // shortcut: at most 32 knobs or sends per channel share an id range, plenty for 16 channels
        for to in &targets {
            let level = bus.sends.get(to).copied().unwrap_or(0.0);
            let label = crate::i18n::tr(format!("Send to {}", name_of(*to)).into()).into_owned();
            let (el, moved) = slider_row(ui, id_at("mix-send", n * 32 + *to as usize), label, percent(level), level, 0.0, 1.0, 0.01);
            match moved {
                Some(v) if v > 0.0 => {
                    bus.sends.insert(*to, v);
                }
                Some(_) => {
                    bus.sends.remove(to);
                }
                None => {}
            }
            strip = strip.child(row_divider()).child(el);
        }
    }

    let mut body = col().w_full().child(section_title(if me == MASTER { "Master" } else { name_of(me) })).child(meter(level)).child(strip);
    if bus.song_in {
        let names: Vec<&'static str> = FOCUS.iter().map(|f| f.0).collect();
        let (el, picked) = chips(ui, id_at("mix-focus", n), &names, FOCUS.iter().position(|f| f.1 == bus.focus));
        if let Some(i) = picked {
            bus.focus = FOCUS[i].1;
        }
        body = body.child(el);
    }

    let (mut gone, mut up, mut down) = (None, None, None);
    for (at, slot) in bus.slots.iter_mut().enumerate() {
        let base = slot.uid as usize * 32;
        if let Some(script) = &slot.script {
            let (on, flip) = toggle_row(ui, id_at("slot-on", base), None, "Script", !slot.bypass);
            slot.bypass ^= flip;
            let mut card = card_group().child(on).child(text(script.name.clone(), font(12.5, TEXT_SECONDARY)).margin(0.0, 0.0, 6.0, 14.0));
            for (j, (k, value)) in script.knobs().into_iter().zip(slot.values.iter_mut()).enumerate() {
                let shown = k.choices.get((*value - k.min).round() as usize).cloned().unwrap_or_else(|| format!("{value:.2}"));
                let step = if k.step > 0.0 { k.step } else { (k.max - k.min) / 200.0 };
                let (el, moved) = slider_row(ui, id_pair("script-knob", slot.uid as usize, j), k.name, shown, *value, k.min, k.max, step);
                *value = moved.unwrap_or(*value);
                card = card.child(row_divider()).child(el);
            }
            body = body.child(card).child(order(ui, base, at, &mut up, &mut down, &mut gone));
            continue;
        }
        let Some(k) = kind(&slot.kind) else { continue };
        let (on, flip) = toggle_row(ui, id_at("slot-on", base), None, k.name.as_str(), !slot.bypass);
        slot.bypass ^= flip;
        let mut card = card_group().child(on);
        if !slot.bypass {
            for (j, (p, value)) in k.params.iter().zip(slot.values.iter_mut()).enumerate() {
                let me = base + j;
                card = card.child(row_divider());
                let choices: Vec<&'static str> = p.choices.split('|').filter(|c| !c.is_empty()).collect();
                if p.scale == 4 {
                    let (el, flip) = toggle_row(ui, id_at("slot-switch", me), None, p.name.as_str(), *value >= 0.5);
                    if flip {
                        *value = if *value >= 0.5 { 0.0 } else { 1.0 };
                    }
                    card = card.child(el);
                } else if !choices.is_empty() {
                    let (el, picked) = chips(ui, id_at("slot-choice", me), &choices, Some(value.round() as usize));
                    if let Some(i) = picked {
                        *value = i as f32;
                    }
                    card = card.child(text(p.name.as_str(), font(12.0, TEXT_SECONDARY)).margin(6.0, 0.0, 0.0, 8.0)).child(el);
                } else {
                    let shown = if p.scale == 2 || p.max - p.min > 50.0 { format!("{value:.0} {}", p.unit) } else { format!("{value:.2} {}", p.unit) };
                    let (el, moved) = slider_row(ui, id_at("slot-knob", me), p.name.as_str(), shown, p.fraction(*value), 0.0, 1.0, 0.005);
                    if let Some(f) = moved {
                        *value = p.value(f);
                    }
                    card = card.child(el);
                }
            }
        }
        body = body.child(card);
        if !slot.bypass && !k.presets.is_empty() {
            let names: Vec<&'static str> = k.presets.iter().map(|p| p.name.as_str()).collect();
            let (el, picked) = chips(ui, id_at("slot-preset", base), &names, k.presets.iter().position(|p| p.values == slot.values));
            if let Some(i) = picked {
                slot.values = k.presets[i].values.clone();
            }
            body = body.child(el);
        }
        body = body.child(order(ui, base, at, &mut up, &mut down, &mut gone));
    }
    if let Some(i) = up.filter(|i| *i > 0) {
        bus.slots.swap(i, i - 1);
    }
    if let Some(i) = down.filter(|i| i + 1 < bus.slots.len()) {
        bus.slots.swap(i, i + 1);
    }
    if let Some(i) = gone {
        bus.slots.remove(i);
    }

    let full = bus.slots.len() >= MAX_SLOTS;
    let open = ui.memory::<Held>(id("mix-held")).adding == Some(me);
    let mut tools = vec![if open { "Close" } else { "+ Effect" }, "+ Script"];
    if me != MASTER && can_remove {
        tools.push("Remove channel");
    }
    let (el, picked) = chips(ui, id_at("mix-tools", n), &tools, None);
    body = body.child(el);
    match picked {
        Some(0) if !full => ui.memory::<Held>(id("mix-held")).adding = (!open).then_some(me),
        Some(1) if !full => {
            let held = ui.memory::<Held>(id("mix-held"));
            held.problem = None;
            if held.picking.is_none() {
                held.picking = Some((me, pick_script()));
            }
        }
        Some(2) => mixer.remove_bus(me),
        _ => {}
    }
    if let Some((_, why)) = ui.memory::<Held>(id("mix-held")).problem.clone().filter(|(bus, _)| *bus == me) {
        body = body.child(text(crate::i18n::tr(format!("That script does not work here: {why}").into()).into_owned(), font(12.0, TEXT_SECONDARY)).margin(0.0, 0.0, 8.0, 8.0));
    }
    if open {
        let mut categories: Vec<&'static str> = Vec::new();
        for k in kinds() {
            if !categories.contains(&k.category.as_str()) {
                categories.push(k.category.as_str());
            }
        }
        for (c, category) in categories.iter().enumerate() {
            let in_it: Vec<_> = kinds().iter().filter(|k| k.category == *category).collect();
            let names: Vec<&'static str> = in_it.iter().map(|k| k.name.as_str()).collect();
            let (el, picked) = chips(ui, id_at("mix-category", c), &names, None);
            body = body.child(text(*category, font(12.0, TEXT_SECONDARY)).margin(4.0, 0.0, 0.0, 8.0)).child(el);
            if let Some(i) = picked {
                mixer.add_slot(me, in_it[i]);
                ui.memory::<Held>(id("mix-held")).adding = None;
            }
        }
    }
    body
}

fn order<'a>(ui: &mut Ui, base: usize, at: usize, up: &mut Option<usize>, down: &mut Option<usize>, gone: &mut Option<usize>) -> El<'a> {
    let (el, picked) = chips(ui, id_at("slot-order", base), &["Move up", "Move down", "Remove effect"], None);
    match picked {
        Some(0) => *up = Some(at),
        Some(1) => *down = Some(at),
        Some(_) => *gone = Some(at),
        None => {}
    }
    el
}

fn saved<'a>(ui: &mut Ui, lab: &mut Lab) -> El<'a> {
    let mut name = std::mem::take(&mut ui.memory::<Held>(id("mix-held")).name);
    let opts = TextFieldOpts { placeholder: "Name this mix", max_len: 30, ..Default::default() };
    let (field, _, submitted) = text_field(ui, id("mix-name"), &mut name, opts);
    let (save, clicked) = chips(ui, id("mix-save"), &["Save mix"], None);
    if (submitted || clicked.is_some()) && !name.trim().is_empty() {
        let mix = Mix { name: name.trim().to_string(), mixer: lab.mixer.clone() };
        lab.mixes.retain(|m| m.name != mix.name);
        lab.mixes.push(mix);
        name.clear();
    }
    ui.memory::<Held>(id("mix-held")).name = name;
    let mut body = col().w_full().child(section_title("Saved mixes")).child(field).child(save);
    let mut gone = None;
    for (i, mix) in lab.mixes.iter().enumerate() {
        let (el, picked) = chips(ui, id_at("mix-load", i), &["Load", "Delete"], None);
        body = body.child(text(mix.name.clone(), font(13.0, TEXT_SECONDARY)).margin(4.0, 0.0, 0.0, 8.0)).child(el);
        match picked {
            // knobs and wiring both change, and new effects must not reuse an old uid
            Some(0) => lab.mixer = Mixer { enabled: true, next_uid: mix.mixer.next_uid.max(lab.mixer.next_uid), ..mix.mixer.clone() },
            Some(_) => gone = Some(i),
            None => {}
        }
    }
    if let Some(i) = gone {
        lab.mixes.remove(i);
    }
    body
}
