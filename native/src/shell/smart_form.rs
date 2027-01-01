// a playlist of rules: tick what the songs have in common and it fills itself from your library

use super::settings::action_pill;
use super::settings_prefs::blur_enabled;
use super::sheet::{panel, scrim};
use super::Shell;
use crate::backend::PlaylistEdit;
use crate::gfx::{Color, Rect, Scene, TextSystem};
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY};
use crate::ui::{col, div, icon, id, id_at, row, text, Ui};
use crate::widgets::{hover, text_field, TextFieldOpts};
use mochy_core::library::smart::Rule;

const WIDTH: f32 = 420.0;
const PAD: f32 = 20.0;
const HEAD_H: f32 = 36.0;
const FIELD_H: f32 = 42.0;
const ROW_H: f32 = 40.0;
const HEIGHT: f32 = PAD * 2.0 + HEAD_H + 12.0 + 22.0 + FIELD_H + 16.0 + 22.0 + ROW_H * 5.0 + 10.0 + FIELD_H + 18.0 + 38.0;

// the rules a song can be picked by: the words around the number, and the number it starts with
const CHOICES: [(&str, &str, &str); 5] = [
    ("Liked", "", ""),
    ("Played at least", "times", "5"),
    ("Not played in", "days", "30"),
    ("Longer than", "min", "5"),
    ("Shorter than", "min", "3"),
];

#[derive(Default)]
pub(crate) struct SmartForm {
    open: bool,
    name: String,
    artist: String,
    on: [bool; 5],
    numbers: [String; 5],
}

impl SmartForm {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    fn rules(&self) -> Vec<Rule> {
        let number = |i: usize| self.numbers[i].trim().parse::<i64>().ok().filter(|n| *n > 0);
        let mut rules: Vec<Rule> = (0..CHOICES.len())
            .filter(|i| self.on[*i])
            .filter_map(|i| match i {
                0 => Some(Rule::Liked),
                1 => number(1).map(|n| Rule::PlayedAtLeast { times: n as usize }),
                2 => number(2).map(|days| Rule::NotPlayedFor { days }),
                3 => number(3).map(|m| Rule::LongerThan { seconds: m * 60 }),
                _ => number(4).map(|m| Rule::ShorterThan { seconds: m * 60 }),
            })
            .collect();
        let artist = self.artist.trim();
        if !artist.is_empty() {
            rules.push(Rule::Artist { name: artist.to_string() });
        }
        rules
    }
}

pub(super) fn open(shell: &mut Shell) {
    shell.sheet.close();
    shell.smart_form = SmartForm { open: true, numbers: CHOICES.map(|c| c.2.to_string()), ..SmartForm::default() };
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    let showing = shell.smart_form.open;
    let open = ui.flag(id("smart-form"), showing, if showing { 0.32 } else { 0.22 });
    if open < 0.001 {
        return;
    }
    if ui.clicked(id("sf-scrim")) || ui.clicked(id("sf-close")) {
        shell.smart_form.close();
    }
    if let Some(i) = (0..CHOICES.len()).find(|i| ui.clicked(id_at("sf-rule", *i))) {
        shell.smart_form.on[i] = !shell.smart_form.on[i];
    }

    let field = |placeholder| TextFieldOpts { placeholder, max_len: 60, height: FIELD_H, radius: 14.0, ..TextFieldOpts::default() };
    let (name_field, _, name_done) = text_field(ui, id("sf-name"), &mut shell.smart_form.name, field("Name it"));
    let (artist_field, _, artist_done) = text_field(ui, id("sf-artist"), &mut shell.smart_form.artist, field("Only by this artist (optional)"));
    let mut numbers = Vec::new();
    for i in 1..CHOICES.len() {
        let opts = TextFieldOpts { max_len: 3, digits_only: true, height: 30.0, radius: 10.0, px: 8.0, ..TextFieldOpts::default() };
        numbers.push(text_field(ui, id_at("sf-num", i), &mut shell.smart_form.numbers[i], opts).0);
    }

    let rules = shell.smart_form.rules();
    let ready = !shell.smart_form.name.trim().is_empty() && !rules.is_empty();
    if ready && (name_done || artist_done || ui.clicked(id("sf-save"))) {
        let name = shell.smart_form.name.trim().to_string();
        shell.smart_form.close();
        shell.backend.playlist(PlaylistEdit::CreateSmart { name, rules });
    }

    let close = id("sf-close");
    let close_lit = hover(ui, close);
    let head = row()
        .h(HEAD_H)
        .align_center()
        .justify_between()
        .child(text("New smart playlist", bold(17.0, TEXT)))
        .child(row().id(close).size(32.0, 32.0).radius(16.0).center().bg(Color::WHITE.with_alpha(0.08 + 0.08 * close_lit)).child(icon("close", 13.0, TEXT)));
    let label = |words: &'static str| text(words, bold(12.5, TEXT_SECONDARY)).h(16.0).margin(0.0, 0.0, 6.0, 4.0);

    let mut list = col();
    let mut numbers = numbers.into_iter();
    for (i, (before, after, _)) in CHOICES.iter().enumerate() {
        let me = id_at("sf-rule", i);
        let on = shell.smart_form.on[i];
        let lit = hover(ui, me);
        let tick = row()
            .size(20.0, 20.0)
            .radius(6.0)
            .center()
            .bg(if on { Color::WHITE } else { Color::WHITE.with_alpha(0.08 + 0.06 * lit) })
            .child_if(on, || icon("check", 12.0, Color::BLACK));
        let mut line = row().h(ROW_H).align_center().gap(10.0).child(row().id(me).align_center().gap(10.0).child(tick).child(text(*before, font(13.5, TEXT))));
        if let Some(number) = (i > 0).then(|| numbers.next()).flatten() {
            line = line.child(div().w(56.0).child(number)).child(text(*after, font(13.5, TEXT_SECONDARY)));
        }
        list = list.child(line);
    }

    let save = if ready { action_pill(ui, id("sf-save"), "Create smart playlist", false, true) } else { action_pill(ui, id("sf-save-off"), "Create smart playlist", false, false).opacity(0.45) };
    let body = col()
        .w_full()
        .child(head)
        .child(div().h(12.0))
        .child(label("Name"))
        .child(name_field)
        .child(div().h(16.0))
        .child(label("Songs that are… (all of them)"))
        .child(list)
        .child(div().h(10.0))
        .child(artist_field)
        .child(div().h(18.0))
        .child(row().child(save));

    scrim(ui, scene, text_system, id("sf-scrim"), open, w, h);
    let rect = super::phone::dialog(shell, Rect::new(((w - WIDTH) * 0.5).max(16.0), ((h - HEIGHT) * 0.5).max(16.0), WIDTH, HEIGHT), w);
    ui.render(scene, text_system, panel(id("sf-panel"), open, 0.0, rect.w, HEIGHT, PAD, blur_enabled(&shell.settings)).child(body), rect);
}
