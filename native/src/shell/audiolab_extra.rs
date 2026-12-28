//! The rest of the phone's Audio FX: output, speed and pitch, spatial, loudness
//! and the volume curve.

use super::{chips, knob, percent, section_head};
use crate::audio::fx_more::SpatialMode;
use crate::audio::lab::{Lab, Playback};
use crate::shell::settings::{card_group, row_divider, toggle_row, toggle_row_note};
use crate::theme::{font, TEXT_SECONDARY};
use crate::ui::{col, id, text, El, Ui};

fn note<'a>(line: &'static str) -> El<'a> {
    text(line, font(12.0, TEXT_SECONDARY)).margin(0.0, 0.0, 4.0, 8.0)
}

pub(super) fn output<'a>(ui: &mut Ui, lab: &mut Lab, device: &str, guess: bool) -> El<'a> {
    if device.is_empty() {
        return col();
    }
    let chosen = lab.outputs.get(device).copied();
    let active = match chosen {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    let (el, picked) = chips(ui, id("lab-output"), &["Let Mochy guess", "Speakers", "Headphones"], Some(active));
    match picked {
        Some(0) => {
            lab.outputs.remove(device);
        }
        Some(i) => {
            lab.outputs.insert(device.to_string(), i == 1);
        }
        None => {}
    }
    let now = if chosen.unwrap_or(guess) { "speakers" } else { "headphones" };
    col().w_full().child(section_head("Listening on", "Tell Mochy if these are speakers or headphones, so each effect suits them.")).child(text(crate::i18n::tr(format!("{device} · {now}").into()).into_owned(), font(12.5, TEXT_SECONDARY)).margin(0.0, 0.0, 4.0, 8.0)).child(el)
}

pub(super) fn speed<'a>(ui: &mut Ui, lab: &mut Lab) -> El<'a> {
    const NAMES: [&str; 8] = ["Normal", "Slowed", "Slowed + reverb", "Nightcore", "0.75×", "1.25×", "1.5×", "2×"];
    const PRESETS: [(f32, bool); 8] = [(1.0, true), (0.85, false), (0.85, false), (1.25, false), (0.75, true), (1.25, true), (1.5, true), (2.0, true)];
    let p = lab.playback;
    let active = if p.semitones != 0.0 { None } else { PRESETS.iter().position(|(s, keep)| *s == p.speed && *keep == p.preserve_pitch) };
    // 1 and 2 share a speed and differ in the reverb
    let active = active.map(|i| if i == 1 && lab.reverb.enabled { 2 } else { i });
    let (presets, picked) = chips(ui, id("lab-speed-preset"), &NAMES, active);
    if let Some(i) = picked {
        let (speed, preserve_pitch) = PRESETS[i];
        lab.playback = Playback { speed, preserve_pitch, semitones: 0.0 };
        if i == 2 {
            if let Some(hall) = crate::audio::lab::REVERB_PRESETS.iter().find(|p| p.name == "Hall") {
                lab.reverb = hall.reverb();
                lab.reverb.enabled = true;
            }
        }
    }
    let p = &mut lab.playback;
    let shown = format!("{:.2}×", p.speed);
    let speed = knob(ui, "lab-speed", "Speed", &mut p.speed, 0.25, 3.0, shown);
    let (keep, flip) = toggle_row_note(ui, id("lab-keep-pitch"), None, "Keep the pitch", ("Without this, faster sounds like a chipmunk and slower sounds deep.", TEXT_SECONDARY), p.preserve_pitch);
    p.preserve_pitch ^= flip;
    let mut group = card_group().child(speed).child(row_divider()).child(keep);
    if p.preserve_pitch {
        let shown = format!("{:+.0} st", p.semitones);
        group = group.child(row_divider()).child(knob(ui, "lab-pitch", "Pitch", &mut p.semitones, -12.0, 12.0, shown));
        p.semitones = p.semitones.round();
    }
    col().w_full().child(section_head("Speed and pitch", "Faster, slower, higher or lower. Slowed + reverb and Nightcore are the ones from TikTok.")).child(presets).child(group)
}

pub(super) fn spatial<'a>(ui: &mut Ui, lab: &mut Lab) -> El<'a> {
    let staged = lab.room.enabled;
    let s = &mut lab.spatial;
    let (on_row, flip) = toggle_row(ui, id("lab-spatial-on"), None, "Spatial audio", s.enabled);
    s.enabled ^= flip;
    let (mono, flip_mono) = toggle_row_note(ui, id("lab-mono"), None, "Mono", ("The same sound in both ears, handy with a single earbud.", TEXT_SECONDARY), s.mono);
    s.mono ^= flip_mono;
    let mut body = col().w_full().child(section_head("Spatial", "Makes headphones feel less inside your head, closer to listening to speakers.")).child(card_group().child(on_row).child(row_divider()).child(mono));
    if !s.enabled {
        return body;
    }
    if staged {
        return body.child(note("The 3D Stage is on and takes its place."));
    }
    const MODES: [SpatialMode; 2] = [SpatialMode::Crossfeed, SpatialMode::Speakers];
    let (modes, mode) = chips(ui, id("lab-spatial-mode"), &["Crossfeed", "Virtual speakers"], MODES.iter().position(|m| *m == s.mode));
    if let Some(i) = mode {
        s.mode = MODES[i];
    }
    body = body.child(modes).child(note(if s.mode == SpatialMode::Crossfeed { "Lets each ear hear a little of the other side, so old stereo songs tire less." } else { "Pretends there are two speakers in front of you." }));
    if s.mode == SpatialMode::Crossfeed {
        const FEEDS: [(f32, f32); 3] = [(700.0, 4.5), (700.0, 6.0), (650.0, 9.5)];
        let active = FEEDS.iter().position(|(c, f)| *c == s.cutoff_hz && *f == s.feed_db);
        let (presets, picked) = chips(ui, id("lab-feed-preset"), &["Light", "Natural", "Strong"], active);
        if let Some(i) = picked {
            (s.cutoff_hz, s.feed_db) = FEEDS[i];
        }
        let shown = format!("{:.0} Hz", s.cutoff_hz);
        let cutoff = knob(ui, "lab-feed-hz", "Cutoff", &mut s.cutoff_hz, 300.0, 2000.0, shown);
        let shown = format!("{:.1} dB", s.feed_db);
        let feed = knob(ui, "lab-feed-db", "Feed", &mut s.feed_db, 1.0, 15.0, shown);
        body.child(presets).child(card_group().child(cutoff).child(row_divider()).child(feed))
    } else {
        let shown = format!("{:.0}°", s.speaker_angle);
        let angle = knob(ui, "lab-spk-angle", "Speaker angle", &mut s.speaker_angle, 10.0, 90.0, shown);
        let shown = percent(s.amount);
        let amount = knob(ui, "lab-spk-amount", "Amount", &mut s.amount, 0.0, 1.0, shown);
        body.child(card_group().child(angle).child(row_divider()).child(amount))
    }
}

pub(super) fn loudness<'a>(ui: &mut Ui, lab: &mut Lab) -> El<'a> {
    let l = &mut lab.loudness;
    let (on_row, flip) = toggle_row(ui, id("lab-loud-on"), None, "Loudness", l.enabled);
    l.enabled ^= flip;
    let body = col().w_full().child(section_head("Loudness", "Makes everything louder and more even. Night is good for listening low without missing anything.")).child(card_group().child(on_row));
    if !l.enabled {
        return body;
    }
    const VALUES: [(f32, f32); 4] = [(2.0, 0.15), (4.0, 0.3), (3.0, 0.85), (9.0, 0.5)];
    let active = VALUES.iter().position(|(b, c)| *b == l.boost_db && *c == l.compression);
    let (presets, picked) = chips(ui, id("lab-loud-preset"), &["Gentle", "Punchy", "Night", "Max"], active);
    if let Some(i) = picked {
        (l.boost_db, l.compression) = VALUES[i];
    }
    let shown = format!("{:+.1} dB", l.boost_db);
    let boost = knob(ui, "lab-loud-boost", "Boost", &mut l.boost_db, 0.0, 12.0, shown);
    let shown = percent(l.compression);
    let compression = knob(ui, "lab-loud-comp", "Compression", &mut l.compression, 0.0, 1.0, shown);
    body.child(presets).child(card_group().child(boost).child(row_divider()).child(compression))
}

pub(super) fn volume<'a>(ui: &mut Ui, lab: &mut Lab) -> El<'a> {
    let v = &mut lab.volume;
    let (on_row, flip) = toggle_row(ui, id("lab-curve-on"), None, "Volume curve", v.enabled);
    v.enabled ^= flip;
    let body = col().w_full().child(section_head("Volume", "Changes how the volume slider climbs, so low volumes are easier to set.")).child(card_group().child(on_row));
    if !v.enabled {
        return body;
    }
    const CURVES: [f32; 3] = [1.6, 2.2, 3.2];
    let (presets, picked) = chips(ui, id("lab-curve-preset"), &["Gentle", "Exponential", "Steep"], CURVES.iter().position(|c| *c == v.exponent));
    if let Some(i) = picked {
        v.exponent = CURVES[i];
    }
    let shown = format!("{:.1}", v.exponent);
    let exponent = knob(ui, "lab-curve-exp", "Curve", &mut v.exponent, 1.0, 5.0, shown);
    let shown = percent(v.limit);
    let limit = knob(ui, "lab-curve-limit", "Loudest", &mut v.limit, 0.05, 1.0, shown);
    body.child(presets).child(card_group().child(exponent).child(row_divider()).child(limit))
}
