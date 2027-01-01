// bringing a playlist in from another service: paste a public spotify or youtube link or pick a csv, then see
// what came in and look up by hand whatever youtube music didn't have

use super::settings::action_pill;
use super::settings_prefs::blur_enabled;
use super::sheet::{panel, scrim};
use super::Shell;
use crate::backend::{ImportFrom, ImportOutcome};
use crate::gfx::{Color, Rect, Scene, TextSystem};
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{col, div, icon, id, id_at, row, text, text_raw, Ui};
use crate::widgets::{hover, text_field, TextFieldOpts};
use mochy_core::import::{is_playlist_link, match_yt::query_for, ImportReport, ImportTrack};

const WIDTH: f32 = 440.0;
const PAD: f32 = 20.0;
const HEAD_H: f32 = 36.0;
const FIELD_H: f32 = 44.0;
const ROW_H: f32 = 48.0;
const LIST_MAX: f32 = 240.0;

#[derive(Default)]
enum Stage {
    #[default]
    Ask,
    Working,
    Failed(String),
    Done(ImportReport),
}

#[derive(Default)]
pub(crate) struct ImportSheet {
    open: bool,
    link: String,
    stage: Stage,
}

impl ImportSheet {
    pub fn is_open(&self) -> bool {
        self.open
    }

    // a running import keeps going in the background, its report just isn't shown
    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn open(&mut self) {
        if !matches!(self.stage, Stage::Working) {
            self.stage = Stage::Ask;
        }
        self.open = true;
    }

    pub fn working(&self) -> bool {
        matches!(self.stage, Stage::Working)
    }

    pub fn accept(&mut self, outcome: ImportOutcome) {
        self.stage = match outcome {
            ImportOutcome::Cancelled => Stage::Ask,
            ImportOutcome::Failed(e) => Stage::Failed(e),
            ImportOutcome::Done(report) => Stage::Done(report),
        };
    }
}

pub(super) fn snapshot(shell: &mut Shell, link: Option<&str>) {
    shell.import_sheet.open();
    if let Some(link) = link {
        shell.import_sheet.link = link.to_string();
        start(shell, ImportFrom::Link(link.to_string()));
    }
}

fn start(shell: &mut Shell, from: ImportFrom) {
    shell.import_sheet.stage = Stage::Working;
    shell.backend.import_playlist(from);
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    let showing = shell.import_sheet.open;
    let open = ui.flag(id("import-sheet"), showing, if showing { 0.32 } else { 0.22 });
    if open < 0.001 {
        return;
    }
    if ui.clicked(id("im-scrim")) || ui.clicked(id("im-close")) || ui.clicked(id("im-done")) {
        shell.import_sheet.close();
    }
    if ui.clicked(id("im-retry")) {
        shell.import_sheet.stage = Stage::Ask;
    }
    if ui.clicked(id("im-csv")) {
        start(shell, ImportFrom::Csv);
    }

    let (field, _, submitted) = text_field(
        ui,
        id("im-link"),
        &mut shell.import_sheet.link,
        TextFieldOpts { placeholder: "https://music.youtube.com/playlist?list=…", max_len: 300, height: FIELD_H, radius: 16.0, clearable: true, ..TextFieldOpts::default() },
    );
    let link = shell.import_sheet.link.trim().to_string();
    let valid = is_playlist_link(&link);
    if valid && matches!(shell.import_sheet.stage, Stage::Ask) && (submitted || ui.clicked(id("im-fetch"))) {
        start(shell, ImportFrom::Link(link.clone()));
    }

    // a song that wasn't found opens the search with its name already typed
    if let Stage::Done(report) = &shell.import_sheet.stage {
        if let Some(track) = (0..report.unmatched.len()).find(|i| ui.clicked(id_at("im-find", *i))).map(|i| report.unmatched[i].clone()) {
            shell.import_sheet.close();
            shell.search_for(&query_for(&track));
        }
    }

    let close = id("im-close");
    let close_lit = hover(ui, close);
    let head = row()
        .h(HEAD_H)
        .align_center()
        .justify_between()
        .child(text("Import a playlist", bold(17.0, TEXT)))
        .child(row().id(close).size(32.0, 32.0).radius(16.0).center().bg(Color::WHITE.with_alpha(0.08 + 0.08 * close_lit)).child(icon("close", 13.0, TEXT)));
    let note = |words: &'static str| text(words, font(13.0, TEXT_SECONDARY)).margin(10.0, 0.0, 14.0, 0.0);

    let (body, height) = match &shell.import_sheet.stage {
        Stage::Ask => {
            let hint = if !link.is_empty() && !valid { "That isn't a public playlist link." } else { "" };
            let fetch = if valid { action_pill(ui, id("im-fetch"), "Fetch", false, true) } else { action_pill(ui, id("im-fetch-off"), "Fetch", false, false).opacity(0.45) };
            let body = col()
                .child(note("Paste the link of a public Spotify or YouTube Music playlist. No login needed."))
                .child(field)
                .child(text(hint, font(12.0, TEXT_TERTIARY)).h(16.0).margin(6.0, 0.0, 10.0, 4.0))
                .child(row().gap(10.0).child(fetch).child(action_pill(ui, id("im-csv"), "Choose a CSV file", false, false)));
            (body, 166.0)
        }
        Stage::Working => (col().child(note("Finding every song on YouTube Music… this takes about half a second per song.")), 90.0),
        Stage::Failed(e) => {
            let body = col().child(text_raw(e.clone(), font(13.0, TEXT_SECONDARY)).margin(10.0, 0.0, 14.0, 0.0)).child(row().child(action_pill(ui, id("im-retry"), "Try again", false, true)));
            (body, 140.0)
        }
        Stage::Done(report) => {
            let summary = crate::i18n::tr(format!("{} of {} songs are now in \"{}\".", report.matched, report.total, report.playlist_name).into()).into_owned();
            let mut body = col().child(text_raw(summary, font(13.5, TEXT)).margin(10.0, 0.0, 12.0, 0.0));
            let list_h = (report.unmatched.len() as f32 * ROW_H).min(LIST_MAX);
            if !report.unmatched.is_empty() {
                let mut list = col().scroll_y(id("im-list")).h(list_h).min_h(0.0);
                for (i, track) in report.unmatched.iter().enumerate() {
                    list = list.child(missing_row(ui, i, track));
                }
                body = body.child(text("Not found, search by hand:", bold(12.5, TEXT_SECONDARY)).margin(0.0, 0.0, 6.0, 0.0)).child(list);
            }
            let extra = if report.unmatched.is_empty() { 0.0 } else { 26.0 + list_h };
            (body.child(row().margin(14.0, 0.0, 0.0, 0.0).child(action_pill(ui, id("im-done"), "Done", false, true))), 96.0 + extra)
        }
    };

    let height = PAD * 2.0 + HEAD_H + height;
    scrim(ui, scene, text_system, id("im-scrim"), open, w, h);
    let rect = super::phone::dialog(shell, Rect::new(((w - WIDTH) * 0.5).max(16.0), ((h - height) * 0.5).max(16.0), WIDTH, height), w);
    ui.render(scene, text_system, panel(id("im-panel"), open, 0.0, rect.w, height, PAD, blur_enabled(&shell.settings)).child(col().w_full().child(head).child(body)), rect);
}

fn missing_row<'a>(ui: &mut Ui, i: usize, track: &ImportTrack) -> crate::ui::El<'a> {
    let mut one_line = font(13.0, TEXT);
    one_line.max_lines = Some(1);
    let mut one_line_dim = font(12.0, TEXT_SECONDARY);
    one_line_dim.max_lines = Some(1);
    row()
        .h(ROW_H)
        .no_shrink()
        .align_center()
        .gap(10.0)
        .child(col().grow(1.0).min_w(0.0).child(text_raw(track.title.clone(), one_line)).child(text_raw(track.artist.clone(), one_line_dim)))
        .child(div().no_shrink().child(action_pill(ui, id_at("im-find", i), "Search", false, false)))
}
