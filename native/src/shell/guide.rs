// the quick tour shown on the very first start: a light on real places of the app, one line each,
// and a way out on every step. it can be seen again from settings.

use super::settings::action_pill;
use super::settings_prefs::{blur_enabled, pref_f32, set_pref};
use super::sheet::panel;
use super::Shell;
use crate::gfx::{Color, Rect, Scene, TextSystem};
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{div, id, row, text, text_raw, Ui};
use serde_json::json;

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 172.0;
const PAD: f32 = 18.0;
const GAP: f32 = 16.0;
const MARGIN: f32 = 16.0;

// the element the light falls on, a title and a line about it
const STEPS: [(&str, &str, &str); 8] = [
    ("nav-search", "Find any song", "Search by name, artist or even a piece of the lyrics."),
    ("nav-library", "Your music lives here", "Likes, playlists and downloads, all in one place."),
    ("rail-new", "Bring your playlists", "Press the plus, pick \"Import from Spotify, YouTube or a CSV\" and paste the playlist's public link."),
    ("pill-body", "Open the player", "Click the cover to make it big. AudioLab is in there: 8D, reverb and speed."),
    ("pill-queue", "What plays next", "See the queue and drag songs to change their order. Repeat and shuffle are right beside it."),
    ("nav-stats", "Your numbers", "What you play the most, and your year in music told like a story. Counted only on this computer."),
    ("rail-settings", "Quieter during calls", "On Discord or another call, the music goes down by itself. Choose how much in Settings, Playback."),
    ("rail-settings", "Make it yours", "Language, sound and looks. Ctrl+K also finds anything in the app."),
];

// goes up when the tour has something new to show, so people who saw an older one get it once more
const VERSION: f32 = 2.0;

#[derive(Default)]
pub struct Guide {
    step: Option<usize>,
    // the last step shown, so the card still has its words while it fades out
    last: usize,
    // only the real window asks for this, snapshots stay clean
    pub auto: bool,
}

impl Guide {
    pub fn is_open(&self) -> bool {
        self.step.is_some()
    }

    pub fn start_at(&mut self, step: usize) {
        self.step = Some(step.min(STEPS.len() - 1));
    }
}

// called when the settings arrive, starts the tour once in the app's life
pub(super) fn maybe_start(shell: &mut Shell) {
    if std::mem::take(&mut shell.guide.auto) && pref_f32(&shell.settings, &["guide", "version"], 0.0) < VERSION {
        shell.guide.start_at(0);
    }
}

pub(super) fn finish(shell: &mut Shell) {
    shell.guide.step = None;
    if pref_f32(&shell.settings, &["guide", "version"], 0.0) < VERSION {
        set_pref(&mut shell.settings, &["guide", "version"], json!(VERSION));
        shell.backend.update_settings(shell.settings.clone());
    }
}

// beside the lit element when it hugs the left edge, above it otherwise, and always inside the window
fn place(target: Option<Rect>, w: f32, h: f32) -> Rect {
    let (x, y) = match target {
        Some(t) if t.right() + GAP + WIDTH + MARGIN <= w => (t.right() + GAP, t.y + t.h * 0.5 - HEIGHT * 0.5),
        Some(t) => (t.x + t.w * 0.5 - WIDTH * 0.5, t.y - GAP - HEIGHT),
        None => ((w - WIDTH) * 0.5, (h - HEIGHT) * 0.5),
    };
    let inside = |at: f32, size: f32, room: f32| at.min(room - size - MARGIN).max(MARGIN);
    Rect::new(inside(x, WIDTH, w), inside(y, HEIGHT, h), WIDTH, HEIGHT)
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    // someone still has to pick who's listening, the tour waits behind that
    if shell.profiles.gate {
        return;
    }
    if let Some(step) = shell.guide.step {
        if ui.clicked(id("guide-skip")) || ui.input.escape {
            finish(shell);
        } else if ui.clicked(id("guide-next")) || ui.clicked(id("guide-scrim")) || ui.input.enter {
            if step + 1 < STEPS.len() {
                shell.guide.step = Some(step + 1);
            } else {
                finish(shell);
            }
        }
    }
    let showing = shell.guide.is_open();
    let open = ui.flag(id("guide"), showing, if showing { 0.24 } else { 0.16 });
    if open < 0.001 {
        return;
    }
    let step = shell.guide.step.unwrap_or(shell.guide.last);
    shell.guide.last = step;
    let (target, title, line) = STEPS[step];
    let target = ui.rect(id(target));

    let dim = Color::BLACK.with_alpha(0.62 * open);
    let full = Rect::new(0.0, 0.0, w, h);
    match target {
        // four dark sides around the light, so the real button shows through untouched
        Some(t) => {
            let lit = Rect::new(t.x - 6.0, t.y - 6.0, t.w + 12.0, t.h + 12.0);
            scene.fill(Rect::new(0.0, 0.0, w, lit.y.max(0.0)), 0.0, dim);
            scene.fill(Rect::new(0.0, lit.bottom(), w, (h - lit.bottom()).max(0.0)), 0.0, dim);
            scene.fill(Rect::new(0.0, lit.y, lit.x.max(0.0), lit.h), 0.0, dim);
            scene.fill(Rect::new(lit.right(), lit.y, (w - lit.right()).max(0.0), lit.h), 0.0, dim);
            scene.stroke(lit, 14.0, 2.0, Color::WHITE.with_alpha(0.9 * open));
        }
        None => scene.fill(full, 0.0, dim),
    }
    ui.render(scene, text_system, div().id(id("guide-scrim")).w_full().h_full(), full);

    let last = step + 1 == STEPS.len();
    let foot = row()
        .w_full()
        .align_center()
        .gap(8.0)
        .child(text_raw(format!("{}/{}", step + 1, STEPS.len()), font(12.0, TEXT_TERTIARY)))
        .child(div().grow(1.0))
        .child_if(!last, || action_pill(ui, id("guide-skip"), "Skip", false, false))
        .child(action_pill(ui, id("guide-next"), if last { "Done" } else { "Next" }, false, true));
    let card = panel(id("guide-panel"), open, 0.0, WIDTH, HEIGHT, PAD, blur_enabled(&shell.settings))
        .child(text(title, bold(16.0, TEXT)))
        .child(text(line, font(13.5, TEXT_SECONDARY).lines(3)).w_full())
        .child(div().grow(1.0))
        .child(foot);
    ui.render(scene, text_system, card, place(target, w, h));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_stays_inside_the_window() {
        let spots = [None, Some(Rect::new(8.0, 4.0, 40.0, 40.0)), Some(Rect::new(8.0, 560.0, 40.0, 40.0)), Some(Rect::new(80.0, 520.0, 700.0, 70.0))];
        for target in spots {
            let card = place(target, 860.0, 600.0);
            assert!(card.x >= MARGIN && card.y >= MARGIN && card.right() <= 860.0 - MARGIN && card.bottom() <= 600.0 - MARGIN, "{target:?}");
        }
    }

    #[test]
    fn every_word_of_the_tour_has_its_spanish() {
        for (_, title, line) in STEPS {
            for words in [title, line] {
                assert!(crate::i18n::translations(words).count() >= 1, "{words}");
            }
        }
    }
}
