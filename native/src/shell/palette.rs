// the command palette, ctrl+k: type a few letters of anything the app can do or any of your playlists, arrows to
// pick, enter to do it, escape to leave. whatever doesn't match is still one enter away from a search.

use super::settings_prefs::blur_enabled;
use super::sheet::{panel, scrim};
use super::{playlist_form, smart_form, PaneTab, Shell, Tab};
use crate::backend::CollectionId;
use crate::gfx::{Color, Rect, Scene, TextSystem};
use crate::pages::Opened;
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{col, id, id_at, row, text_raw, Ui};
use crate::widgets::{hover, text_field, TextFieldOpts};

const WIDTH: f32 = 560.0;
const PAD: f32 = 14.0;
const FIELD_H: f32 = 46.0;
const ROW_H: f32 = 40.0;
const SHOWN: usize = 8;

#[derive(Clone, Debug, PartialEq)]
enum Command {
    Go(Tab),
    Settings,
    PlayPause,
    Next,
    Previous,
    Like,
    Queue,
    Lyrics,
    NewPlaylist,
    NewSmartPlaylist,
    ImportPlaylist,
    Together,
    NewSharedPlaylist,
    OpenPlaylist { id: String, name: String },
    Search(String),
}

struct Entry {
    label: String,
    hint: &'static str,
    command: Command,
}

#[derive(Default)]
pub(crate) struct Palette {
    open: bool,
    query: String,
    selected: usize,
    focus: bool,
}

impl Palette {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        *self = Palette { open: true, focus: true, ..Palette::default() };
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
    }

    // the arrows, which the text field doesn't use; true when the palette took them
    pub fn step(&mut self, by: isize) -> bool {
        if !self.open {
            return false;
        }
        self.selected = self.selected.saturating_add_signed(by).min(SHOWN - 1);
        true
    }
}

/// every word typed has to be somewhere in the label, in any order and ignoring case
pub(crate) fn matches(label: &str, query: &str) -> bool {
    let label = label.to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| label.contains(word))
}

fn entries(shell: &Shell) -> Vec<Entry> {
    let fixed = [
        ("Go to Home", "Ctrl+1", Command::Go(Tab::Home)),
        ("Go to Library", "Ctrl+3", Command::Go(Tab::Library)),
        ("Go to Local files", "Ctrl+2", Command::Go(Tab::Local)),
        ("Go to Stats", "Ctrl+4", Command::Go(Tab::Stats)),
        ("Search", "Ctrl+F", Command::Go(Tab::Search)),
        ("Open settings", "Ctrl+,", Command::Settings),
        ("Play / pause", "Space", Command::PlayPause),
        ("Next song", "Ctrl+→", Command::Next),
        ("Previous song", "Ctrl+←", Command::Previous),
        ("Like / unlike this song", "Ctrl+D", Command::Like),
        ("Show the queue", "Ctrl+J", Command::Queue),
        ("Show the lyrics", "Ctrl+L", Command::Lyrics),
        ("New playlist", "", Command::NewPlaylist),
        ("New smart playlist", "", Command::NewSmartPlaylist),
        ("Import a playlist (Spotify / YouTube / CSV)", "", Command::ImportPlaylist),
        ("Listen together", "", Command::Together),
        ("New shared playlist", "", Command::NewSharedPlaylist),
    ];
    let mut list: Vec<Entry> = fixed.into_iter().map(|(label, hint, command)| Entry { label: crate::i18n::tr_str(label).to_string(), hint, command }).collect();
    if let Some(snap) = shell.library.snapshot() {
        list.extend(snap.playlists.iter().map(|p| Entry {
            label: crate::i18n::tr(format!("Playlist: {}", p.name).into()).into_owned(),
            hint: "",
            command: Command::OpenPlaylist { id: p.id.clone(), name: p.name.clone() },
        }));
    }
    list
}

// what the box shows for what's typed: the matches, then a search for the words themselves
fn shown(shell: &Shell, query: &str) -> Vec<Entry> {
    let mut found: Vec<Entry> = entries(shell).into_iter().filter(|e| matches(&e.label, query)).take(SHOWN - 1).collect();
    let query = query.trim();
    if !query.is_empty() {
        found.push(Entry { label: crate::i18n::tr(format!("Search YouTube Music for \u{201c}{query}\u{201d}").into()).into_owned(), hint: "", command: Command::Search(query.to_string()) });
    }
    found
}

fn run(shell: &mut Shell, command: Command) {
    shell.palette.close();
    match command {
        Command::Go(Tab::Stats) => shell.show_stats(),
        Command::Go(Tab::Search) => {
            shell.tab = Tab::Search;
            shell.focus_search = true;
            shell.close_route();
            shell.close_artist();
        }
        Command::Go(tab) => {
            shell.tab = tab;
            shell.close_route();
            shell.close_artist();
        }
        Command::Settings => shell.open_settings(None, None),
        Command::PlayPause => shell.toggle_play(),
        Command::Next => shell.next(),
        Command::Previous => shell.previous(),
        Command::Like => shell.toggle_like(),
        Command::Queue => shell.toggle_pane(PaneTab::Queue),
        Command::Lyrics => shell.toggle_pane(PaneTab::Lyrics),
        Command::NewPlaylist => playlist_form::open_new(shell, Vec::new()),
        Command::NewSmartPlaylist => smart_form::open(shell),
        Command::ImportPlaylist => shell.import_sheet.open(),
        Command::Together => shell.together.open(),
        Command::NewSharedPlaylist => super::friends::open(shell, None),
        Command::OpenPlaylist { id, name } => {
            shell.tab = Tab::Library;
            shell.open(Opened { id: CollectionId::Playlist(id), title: name, cover: None }, None);
        }
        Command::Search(query) => shell.search_for(&query),
    }
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    let showing = shell.palette.open;
    let open = ui.flag(id("palette"), showing, if showing { 0.18 } else { 0.14 });
    if open < 0.001 {
        return;
    }
    if std::mem::take(&mut shell.palette.focus) {
        ui.focus(id("pal-field"));
    }
    if ui.clicked(id("pal-scrim")) || (showing && ui.input.escape) {
        shell.palette.close();
        ui.blur();
    }

    let before = shell.palette.query.clone();
    let (field, _, submitted) = text_field(
        ui,
        id("pal-field"),
        &mut shell.palette.query,
        TextFieldOpts { placeholder: "Type a command, a playlist or something to search", max_len: 120, height: FIELD_H, radius: 14.0, icon: Some("search"), ..TextFieldOpts::default() },
    );
    if shell.palette.query != before {
        shell.palette.selected = 0;
    }
    let mut list = shown(shell, &shell.palette.query);
    shell.palette.selected = shell.palette.selected.min(list.len().saturating_sub(1));
    let clicked = (0..list.len()).find(|i| ui.clicked(id_at("pal-row", *i)));
    if let Some(i) = clicked.or((submitted && !list.is_empty()).then_some(shell.palette.selected)) {
        ui.blur();
        run(shell, list.swap_remove(i).command);
        return;
    }

    let mut rows = col().w_full().margin(8.0, 0.0, 0.0, 0.0);
    for (i, entry) in list.iter().enumerate() {
        let me = id_at("pal-row", i);
        let lit = hover(ui, me);
        let picked = i == shell.palette.selected;
        rows = rows.child(
            row()
                .id(me)
                .h(ROW_H)
                .px(12.0)
                .radius(10.0)
                .align_center()
                .justify_between()
                .bg(Color::WHITE.with_alpha(if picked { 0.12 } else { 0.06 * lit }))
                .child(text_raw(entry.label.clone(), if picked { bold(13.5, TEXT) } else { font(13.5, TEXT_SECONDARY) }.lines(1)))
                .child(text_raw(entry.hint, font(12.0, TEXT_TERTIARY))),
        );
    }

    let height = PAD * 2.0 + FIELD_H + 8.0 + list.len() as f32 * ROW_H;
    scrim(ui, scene, text_system, id("pal-scrim"), open, w, h);
    let rect = super::phone::dialog(shell, Rect::new(((w - WIDTH) * 0.5).max(16.0), (h * 0.16).max(16.0), WIDTH, height), w);
    ui.render(scene, text_system, panel(id("pal-panel"), open, 0.0, rect.w, height, PAD, blur_enabled(&shell.settings)).child(col().w_full().child(field).child(rows)), rect);
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn every_word_counts_in_any_order_and_case() {
        assert!(matches("Go to Library", "lib"));
        assert!(matches("Playlist: Rock Nacional", "nacional ROCK"));
        assert!(!matches("Playlist: Rock Nacional", "rock cumbia"));
        assert!(matches("Anything", "   "));
    }
}
