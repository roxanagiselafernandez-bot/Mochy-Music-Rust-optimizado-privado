// the year in music, told in full screen one page at a time. everything on it is counted on this computer from its own
// plays, and the pages move on by themselves unless animations are off.

use super::settings::action_pill;
use super::settings_prefs::animations_enabled;
use super::Shell;
use crate::gfx::{Backdrop, Color, Rect, Scene, TextSystem, TextStyle};
use crate::i18n::tr;
use crate::theme::{bold, font};
use crate::ui::{col, div, id, id_at, image, row, text, text_raw, El, Ui};
use mochy_core::library::stats::YearRecap;

const PAGES: usize = 7;
const PAGE_SECS: f32 = 8.0;
const SONG_ART: f32 = 260.0;
const ROW_ART: f32 = 52.0;
const ARTIST_ART: f32 = 210.0;

// the two colours of each page's background, top and bottom, and the one its circles are in
const COLORS: [(u32, u32, u32); PAGES] = [
    (0x5B21B6, 0x1E0A3C, 0xF472B6),
    (0xBE123C, 0x3B0714, 0xFB923C),
    (0x0F766E, 0x042F2E, 0xA3E635),
    (0xC2410C, 0x431407, 0xFACC15),
    (0x1D4ED8, 0x0B1437, 0x22D3EE),
    (0x312E81, 0x0A0A23, 0xC084FC),
    (0x111111, 0x000000, 0x8B5CF6),
];

#[derive(Default)]
pub struct Wrapped {
    pub recap: Option<YearRecap>,
    page: Option<usize>,
    // the page on screen while it fades out
    last: usize,
    // when this page came up, set by the first frame that draws it
    since: Option<f32>,
}

impl Wrapped {
    pub fn is_open(&self) -> bool {
        self.page.is_some()
    }

    pub fn open_at(&mut self, page: usize) {
        self.page = Some(page.min(PAGES - 1));
        self.since = None;
    }

    pub fn close(&mut self) {
        self.page = None;
    }

    // one page on or back, and past the last one it stays there
    pub fn step(&mut self, forward: bool) {
        if let Some(page) = self.page {
            self.open_at(if forward { page + 1 } else { page.saturating_sub(1) });
        }
    }
}

// what the hour with the most music says about someone
fn kind_of_listener(peak: usize) -> (&'static str, &'static str) {
    match peak {
        5..=11 => ("Early bird", "Your day starts with music."),
        12..=18 => ("Afternoon soundtrack", "Your afternoons don't know silence."),
        19..=23 => ("Evening listener", "When the day ends, your music begins."),
        _ => ("Night owl", "While everyone sleeps, you press play."),
    }
}

// a playful fan level out of someone's own plays. nobody else's plays are known here, so it is a generous guess and
// not a measured ranking
fn fan_top(plays: usize) -> &'static str {
    match plays {
        400.. => "0.1",
        150.. => "0.5",
        50.. => "1",
        25.. => "2",
        10.. => "3",
        _ => "5",
    }
}

fn fan_level(plays: usize) -> String {
    let top = fan_top(plays);
    let top = if tr("Import".into()) == "Import" { top.to_owned() } else { top.replace('.', ",") };
    said(format!("Fan level: top {top}%"))
}

// 12345 as 12.345 or 12,345
fn grouped(n: i64) -> String {
    let mark = if tr("Import".into()) == "Import" { ',' } else { '.' };
    let digits = n.max(0).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(mark);
        }
        out.push(c);
    }
    out
}

fn said(words: String) -> String {
    tr(words.into()).into_owned()
}

fn soft(alpha: f32) -> Color {
    Color::WHITE.with_alpha(alpha)
}

fn one(style: TextStyle) -> TextStyle {
    style.lines(1)
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    let moving = animations_enabled(&shell.settings);
    if let Some(page) = shell.wrapped.page {
        if ui.clicked(id("wrapped-play")) {
            let songs: Vec<_> = shell.wrapped.recap.iter().flat_map(|r| &r.stats.top_songs).map(|e| e.song.clone()).collect();
            shell.wrapped.close();
            shell.play_list(songs, 0);
        } else if ui.clicked(id("wrapped-close")) || ui.input.escape {
            shell.wrapped.close();
        } else if ui.clicked(id("wrapped-back")) {
            shell.wrapped.step(false);
        } else if page + 1 < PAGES && (ui.clicked(id("wrapped-on")) || ui.input.enter || (moving && shell.wrapped.since.is_some_and(|s| ui.time() - s > PAGE_SECS))) {
            shell.wrapped.step(true);
        }
    }
    let showing = shell.wrapped.is_open() && shell.wrapped.recap.is_some();
    let open = ui.flag(id("wrapped"), showing, if showing { 0.3 } else { 0.2 });
    if open < 0.001 {
        return;
    }
    let page = shell.wrapped.page.unwrap_or(shell.wrapped.last);
    shell.wrapped.last = page;
    let since = *shell.wrapped.since.get_or_insert(ui.time());
    let age = if moving { ui.time() - since } else { PAGE_SECS };
    let Some(recap) = shell.wrapped.recap.clone() else { return };
    let scale = scene.scale();
    if moving && showing {
        ui.keep_moving();
    }
    // from 0 to 1 starting a moment after the page does, quick at first and settling
    let come = |after: f32| 1.0 - (1.0 - ((age - after) / 0.6).clamp(0.0, 1.0)).powi(3);
    let shown = |el: El<'static>, after: f32| el.opacity(come(after)).offset(0.0, 26.0 * (1.0 - come(after)));

    let full = Rect::new(0.0, 0.0, w, h);
    let (top, bottom, glow) = COLORS[page];
    ui.render(scene, text_system, div().id(id("wrapped-on")).w_full().h_full().opacity(open).bg_vertical(Color::hex(top), Color::hex(bottom)), full);
    let artist_cover = recap.stats.top_artists.first().and_then(|best| {
        let songs = &recap.stats.top_songs;
        songs.iter().find(|e| e.song.artist_names().contains(&best.name)).map(|e| e.song.thumbnail.clone())
    });
    // the pages about one song or one artist take their colours from the cover, blurred over the whole window
    let washed = match page {
        2 => recap.stats.top_songs.first().map(|e| e.song.thumbnail.clone()),
        4 => artist_cover.clone(),
        _ => None,
    };
    if let Some(picture) = washed.and_then(|url| shell.images.soft(&shell.backend, &url)) {
        let side = w.max(h) * 1.1;
        scene.image(picture, Rect::new((w - side) * 0.5, (h - side) * 0.5, side, side), 0.0, 0.75 * open * come(0.0));
    }
    let drift = age * 0.25;
    for (x, y, size, alpha) in [(0.1 + 0.03 * drift.sin(), 0.88, 0.62, 0.20), (0.92, 0.12 + 0.04 * drift.cos(), 0.46, 0.16), (0.8, 0.95 - 0.03 * drift.sin(), 0.24, 0.28)] {
        let size = size * w.min(h) * (0.9 + 0.1 * come(0.0));
        scene.fill(Rect::new(x * w - size * 0.5, y * h - size * 0.5, size, size), size * 0.5, Color::hex(glow).with_alpha(alpha * open));
    }

    // melts the circles and the cover into one soft light, and darkens it so white words read on any cover
    scene.backdrop(Backdrop::blur(full, 70.0).saturation(1.3).opacity(open));
    scene.fill(full, 0.0, Color::BLACK.with_alpha(0.28 * open));

    let stats = &recap.stats;
    let big = (w * 0.1).clamp(48.0, 120.0);
    let middle = || col().w_full().align_center().gap(10.0);
    let art = |shell: &mut Shell, url: &str, size: f32, radius: f32| match shell.images.get(&shell.backend, url, size, size, scale) {
        Some(picture) => image(picture).size(size, size).radius(radius),
        None => div().size(size, size).radius(radius).bg(soft(0.14)).no_shrink(),
    };
    let body = match page {
        0 => {
            // the covers of the year side by side, the one played most in the middle and the biggest
            let mut covers = row().justify_center().align_center().gap(14.0);
            for (i, (place, size)) in [(3, 84.0), (1, 112.0), (0, 150.0), (2, 112.0), (4, 84.0)].into_iter().enumerate() {
                if let Some(entry) = stats.top_songs.get(place) {
                    let cover = art(shell, &entry.song.thumbnail, size, 14.0).shadow(12.0, 30.0, Color::BLACK.with_alpha(0.4));
                    covers = covers.child(shown(cover, 0.2 + 0.1 * i as f32));
                }
            }
            middle()
            .child(covers.margin(0.0, 0.0, 14.0, 0.0))
            .child(shown(text_raw(recap.year.to_string(), bold(big * 1.5, Color::WHITE)), 0.15))
            .child(shown(text("Your year in music", bold(34.0, Color::WHITE)), 0.45))
            .child(shown(text("Let's see what you listened to.", font(17.0, soft(0.8))), 0.75))
        }
        1 => {
            let counted = (stats.minutes as f32 * come(0.2)).round() as i64;
            let whole_days = stats.minutes / 1440;
            middle()
                .child(shown(text("This year you listened for", font(20.0, soft(0.85))), 0.0))
                .child(text_raw(grouped(if come(0.2) >= 1.0 { stats.minutes } else { counted }), bold(big * 1.3, Color::WHITE)))
                .child(shown(text("minutes", bold(30.0, Color::WHITE)), 0.3))
                .child_if(whole_days > 1, || shown(text_raw(said(format!("That's {whole_days} whole days of music.")), font(17.0, soft(0.8))), 0.9))
                .child(shown(text_raw(said(format!("{} different songs by {} artists.", recap.songs, recap.artists)), font(17.0, soft(0.8))), 1.2))
        }
        2 => match stats.top_songs.first() {
            Some(best) => middle()
                .child(shown(text("Your song of the year", font(20.0, soft(0.85))), 0.0))
                .child(shown(art(shell, &best.song.thumbnail, SONG_ART, 18.0).shadow(18.0, 40.0, Color::BLACK.with_alpha(0.4)), 0.2).margin(10.0, 0.0, 12.0, 0.0))
                .child(shown(text_raw(best.song.title.clone(), one(bold(36.0, Color::WHITE))).max_w(w - 120.0), 0.45))
                .child(shown(text_raw(best.song.artist_names(), one(font(19.0, soft(0.85)))).max_w(w - 120.0), 0.6))
                .child(shown(text_raw(said(format!("{} plays", best.plays)), bold(17.0, Color::hex(glow))), 0.8)),
            None => middle(),
        },
        3 => {
            let mut list = col().w((w - 80.0).min(560.0)).gap(14.0);
            for (i, entry) in stats.top_songs.iter().take(5).enumerate() {
                let words = col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(text_raw(entry.song.title.clone(), one(bold(19.0, Color::WHITE))))
                    .child(text_raw(entry.song.artist_names(), one(font(14.0, soft(0.8)))));
                let line = row()
                    .w_full()
                    .align_center()
                    .gap(16.0)
                    .child(text_raw((i + 1).to_string(), bold(30.0, Color::hex(glow))).w(28.0))
                    .child(art(shell, &entry.song.thumbnail, ROW_ART, 8.0))
                    .child(words)
                    .child(text_raw(format!("{}×", entry.plays), font(14.0, soft(0.8))));
                list = list.child(shown(line, 0.25 + 0.16 * i as f32));
            }
            middle().gap(26.0).child(shown(text("The ones you never got tired of", bold(30.0, Color::WHITE)), 0.0)).child(list)
        }
        4 => match stats.top_artists.first() {
            Some(best) => {
                let mut rest = row().justify_center().wrap().gap(10.0);
                for (i, artist) in stats.top_artists.iter().enumerate().take(5).skip(1) {
                    let pill = row().h(36.0).px(16.0).radius(18.0).align_center().bg(soft(0.14)).child(text_raw(format!("{}. {}", i + 1, artist.name), one(bold(14.0, Color::WHITE))));
                    rest = rest.child(shown(pill, 0.9 + 0.12 * i as f32));
                }
                middle()
                    .child(shown(text("Your artist of the year", font(20.0, soft(0.85))), 0.0))
                    .child_opt(artist_cover.map(|url| {
                        let picture = art(shell, &url, ARTIST_ART, ARTIST_ART * 0.5).shadow(18.0, 44.0, Color::BLACK.with_alpha(0.45));
                        shown(picture, 0.1).margin(8.0, 0.0, 8.0, 0.0)
                    }))
                    .child(shown(text_raw(best.name.clone(), one(bold(big * 0.75, Color::WHITE))).max_w(w - 80.0), 0.25))
                    .child(shown(text_raw(said(format!("{} plays", best.plays)), font(18.0, soft(0.85))), 0.5))
                    .child(
                        shown(
                            row().h(46.0).px(24.0).radius(23.0).align_center().bg(Color::WHITE).child(text_raw(fan_level(best.plays), one(bold(19.0, Color::hex(0x111111))))),
                            0.7,
                        )
                        .margin(8.0, 0.0, 0.0, 0.0),
                    )
                    .child(rest.max_w(w - 120.0).margin(18.0, 0.0, 0.0, 0.0))
            }
            None => middle(),
        },
        5 => {
            let most = recap.hours.iter().copied().max().unwrap_or(0).max(1);
            let peak = recap.hours.iter().position(|m| *m == most).unwrap_or(0);
            let (kind, line) = kind_of_listener(peak);
            let mut clock = row().w((w - 80.0).min(620.0)).h(150.0).align_end().gap(5.0);
            for (hour, minutes) in recap.hours.iter().enumerate() {
                let tall = 130.0 * *minutes as f32 / most as f32 * come(0.3 + 0.02 * hour as f32);
                let color = if hour == peak { Color::hex(glow) } else { soft(0.35) };
                let label = if hour % 6 == 0 { format!("{hour}h") } else { String::new() };
                clock = clock.child(col().grow(1.0).min_w(0.0).align_center().gap(4.0).child(div().w_full().h(tall.max(3.0)).radius(4.0).bg(color)).child(text_raw(label, one(font(11.0, soft(0.7)))).h(14.0)));
            }
            let best_day = recap.best_day.map(|(day, month, minutes)| {
                let month = said(month.to_string());
                text_raw(said(format!("Your biggest day was {month} {day}, with {minutes} minutes.")), font(16.0, soft(0.8)))
            });
            middle()
                .child(shown(text(kind, bold(big * 0.6, Color::WHITE)), 0.1))
                .child(shown(text(line, font(18.0, soft(0.85))), 0.3))
                .child(clock.margin(20.0, 0.0, 14.0, 0.0))
                .child_opt(best_day.map(|el| shown(el, 1.0)))
        }
        _ => {
            let column = |title: &'static str, names: Vec<String>| {
                let mut out = col().grow(1.0).w(0.0).min_w(0.0).gap(5.0).child(text(title, font(12.0, soft(0.65))));
                for (i, name) in names.into_iter().enumerate() {
                    out = out.child(text_raw(format!("{}  {name}", i + 1), one(bold(14.0, Color::WHITE))));
                }
                out
            };
            let songs = stats.top_songs.iter().take(5).map(|e| e.song.title.clone()).collect();
            let artists = stats.top_artists.iter().take(5).map(|a| a.name.clone()).collect();
            let cover = stats.top_songs.first().map(|e| e.song.thumbnail.clone()).unwrap_or_default();
            let number = |value: String, label: &'static str| col().grow(1.0).child(text_raw(value, bold(26.0, Color::WHITE))).child(text(label, font(12.0, soft(0.65))));
            let poster = col()
                .w(400.0_f32.min(w - 32.0))
                .p(24.0)
                .gap(18.0)
                .radius(24.0)
                .bg_vertical(Color::hex(0x7C3AED), Color::hex(0xBE123C))
                .shadow(20.0, 50.0, Color::BLACK.with_alpha(0.5))
                .child(
                    row()
                        .w_full()
                        .gap(16.0)
                        .align_center()
                        .child(art(shell, &cover, 96.0, 12.0))
                        .child(col().child(text_raw(recap.year.to_string(), bold(40.0, Color::WHITE))).child(text("Your year in music", font(14.0, soft(0.85))))),
                )
                .child(row().w_full().align_start().gap(18.0).child(column("Top songs", songs)).child(column("Top artists", artists)))
                .child(row().w_full().gap(18.0).child(number(grouped(stats.minutes), "minutes")).child(number(grouped(stats.best_streak as i64), "days in a row")))
                .child_opt(stats.top_artists.first().map(|best| text_raw(format!("{} · {}", best.name, fan_level(best.plays)), one(bold(14.0, Color::WHITE))).max_w(352.0)))
                .child(text_raw("Mochy Music", bold(12.0, soft(0.7))));
            middle()
                .child(shown(poster, 0.1))
                .child(row().gap(10.0).margin(18.0, 0.0, 0.0, 0.0).child(action_pill(ui, id("wrapped-play"), "Play my top songs", false, true)))
        }
    };

    // how far along the story is, one thin bar per page
    let mut bars = row().w_full().h(4.0).gap(6.0);
    for i in 0..PAGES {
        let done = match i.cmp(&page) {
            std::cmp::Ordering::Less => 1.0,
            std::cmp::Ordering::Equal if page + 1 < PAGES => (age / PAGE_SECS).clamp(0.0, 1.0),
            std::cmp::Ordering::Equal => 1.0,
            std::cmp::Ordering::Greater => 0.0,
        };
        bars = bars.child(div().grow(1.0).h(4.0).radius(2.0).bg(soft(0.25)).child(div().w_pct(done).h(4.0).radius(2.0).bg(Color::WHITE)).id(id_at("wrapped-bar", i)));
    }
    // the left third goes back, the rest of the window goes on
    let back = div().id(id("wrapped-back")).w_full().h_full();
    ui.render(scene, text_system, back, Rect::new(0.0, 0.0, w * 0.3, h));
    ui.render(scene, text_system, col().w_full().h_full().justify_center().opacity(open).child(body), full);
    ui.render(scene, text_system, bars.opacity(open), Rect::new(24.0, 48.0, w - 48.0, 4.0));
    let close = row().w_full().justify_end().opacity(open).child(action_pill(ui, id("wrapped-close"), "Close", false, false));
    ui.render(scene, text_system, close, Rect::new(24.0, 64.0, w - 48.0, 40.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_steps_without_leaving_the_story() {
        let mut story = Wrapped::default();
        story.step(true);
        assert!(!story.is_open());
        story.open_at(0);
        story.step(false);
        assert_eq!(story.page, Some(0));
        (0..20).for_each(|_| story.step(true));
        assert_eq!(story.page, Some(PAGES - 1));
    }

    #[test]
    fn more_plays_never_make_a_worse_fan() {
        let tops: Vec<f32> = [0, 10, 25, 50, 150, 400, 9000].iter().map(|plays| fan_top(*plays).parse().unwrap()).collect();
        assert!(tops.windows(2).all(|pair| pair[1] <= pair[0]), "{tops:?}");
    }

    #[test]
    fn every_hour_has_words_in_spanish() {
        for hour in 0..24 {
            let (kind, line) = kind_of_listener(hour);
            assert!(crate::i18n::translation(kind).is_some() && crate::i18n::translation(line).is_some(), "{kind}");
        }
    }
}
