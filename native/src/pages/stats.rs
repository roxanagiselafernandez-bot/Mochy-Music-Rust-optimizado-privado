// the stats page: plays, hours, days in a row, hours per month and what you play most.
// counted from this computer's own library, never from the network.

use super::shelves::Frame;
use crate::theme::{bold, font, BORDER_SUBTLE, SURFACE, SURFACE_HOVER, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{col, div, id, icon, id_at, row, text, text_raw, El, Ui};
use crate::gfx::Color;
use crate::widgets::{bounce, hover};
use mochy_core::library::stats::ListeningStats;

const GAP: f32 = 12.0;
const CHART_H: f32 = 120.0;

fn duration(minutes: i64) -> String {
    if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

fn card<'a>() -> El<'a> {
    col().radius(16.0).bg(SURFACE).stroke(1.0, BORDER_SUBTLE).pad(16.0, 18.0, 16.0, 18.0)
}

fn heading<'a>(words: &'static str) -> El<'a> {
    text(words, bold(18.0, TEXT_SECONDARY)).margin(22.0, 0.0, 10.0, 0.0)
}

fn one_line(size: f32, color: crate::gfx::Color, strong: bool) -> crate::gfx::TextStyle {
    let style = if strong { bold(size, color) } else { font(size, color) };
    style.lines(1)
}

/// the page, and which of the top songs was clicked, to play from there
pub fn view<'a>(ui: &mut Ui, stats: Option<&'a ListeningStats>, year: Option<i32>, frame: &Frame) -> (El<'a>, Option<usize>) {
    let width = frame.width - frame.content_x - frame.gutter;
    let mut page = col()
        .scroll_y(id("stats"))
        .w_full()
        .h_full()
        .pad(frame.top, frame.gutter, frame.bottom, frame.content_x)
        .child(text("Stats", bold(26.0, TEXT)))
        .child(text("Counted on this computer from what you play. None of it leaves it.", font(13.0, TEXT_SECONDARY)).margin(4.0, 0.0, 18.0, 0.0));
    let Some(stats) = stats else {
        return (page.child(text("Counting your plays…", font(14.0, TEXT_SECONDARY))), None);
    };
    if stats.plays == 0 {
        let empty = card().w_full().gap(6.0).child(text("Nothing played yet", bold(16.0, TEXT))).child(text("Play a few songs and your stats show up here.", font(13.0, TEXT_SECONDARY)));
        return (page.child(empty), None);
    }

    let picked = (0..stats.top_songs.len()).find(|i| ui.clicked(id_at("stats-song", *i)));

    let number = |value: String, label: &'static str| {
        card().grow(1.0).min_w(140.0).gap(2.0).child(text_raw(value, bold(26.0, TEXT))).child(text(label, font(12.0, TEXT_SECONDARY)))
    };
    let days = |n: usize| if n == 1 { crate::i18n::tr_str("1 day").to_string() } else { crate::i18n::tr(format!("{n} days").into()).into_owned() };
    let numbers = row()
        .w_full()
        .wrap()
        .gap(GAP)
        .child(number(stats.plays.to_string(), "plays"))
        .child(number(duration(stats.minutes), "listened"))
        .child(number(days(stats.streak), "in a row now"))
        .child(number(days(stats.best_streak), "best run"));

    // the way into the year's story
    let story = year.map(|year| {
        let me = id("stats-wrapped");
        let press = bounce(ui, me, 1.01, 0.98);
        let colors = Color::hex(0x7C3AED).lerp(Color::WHITE, 0.08 * hover(ui, me));
        row()
            .id(me)
            .w_full()
            .pad(20.0, 22.0, 20.0, 22.0)
            .margin(0.0, 0.0, GAP, 0.0)
            .radius(16.0)
            .align_center()
            .gap(18.0)
            .scale(press)
            .bg_vertical(colors, Color::hex(0xBE123C))
            .child(text_raw(year.to_string(), bold(34.0, Color::WHITE)))
            .child(col().grow(1.0).min_w(0.0).child(text("Your year in music", bold(17.0, Color::WHITE))).child(text("Your songs, your artist and your hours, told like a story.", font(13.0, Color::WHITE.with_alpha(0.85)))))
            .child(icon("play", 20.0, Color::WHITE))
    });

    // time per month as bars, the tallest month fills the chart
    let most = stats.months.iter().map(|m| m.minutes).max().unwrap_or(0).max(1);
    let mut bars = row().w_full().h(CHART_H + 40.0).align_end().justify_between().gap(6.0);
    for month in &stats.months {
        let tall = (CHART_H * month.minutes as f32 / most as f32).max(3.0);
        let value = if month.minutes == 0 { String::new() } else { duration(month.minutes) };
        bars = bars.child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .align_center()
                .gap(4.0)
                .child(text_raw(value, one_line(10.5, TEXT_TERTIARY, false)))
                .child(div().w_full().h(tall).radius(6.0).bg(if month.minutes == 0 { SURFACE_HOVER } else { TEXT.with_alpha(0.82) }))
                .child(text_raw(crate::i18n::tr(month.label.as_str().into()).into_owned(), one_line(11.0, TEXT_SECONDARY, false))),
        );
    }

    // three short lists side by side, stacking when the window is narrow
    let list_w = ((width - GAP * 2.0) / 3.0).max(240.0);
    let list = |title: &'static str| card().w(list_w).grow(1.0).gap(2.0).child(text(title, bold(15.0, TEXT)).margin(0.0, 0.0, 8.0, 0.0));
    let line = |rank: usize, name: String, under: String, plays: usize| {
        row()
            .h(42.0)
            .align_center()
            .gap(10.0)
            .child(text_raw((rank + 1).to_string(), bold(13.0, TEXT_TERTIARY)).w(18.0))
            .child(col().grow(1.0).min_w(0.0).child(text_raw(name, one_line(13.0, TEXT, true))).child_if(!under.is_empty(), || text_raw(under, one_line(11.5, TEXT_SECONDARY, false))))
            .child(text_raw(format!("{plays}×"), font(12.0, TEXT_SECONDARY)))
    };
    let mut songs = list("Top songs");
    for (i, entry) in stats.top_songs.iter().enumerate() {
        let me = id_at("stats-song", i);
        let lit = hover(ui, me);
        let row = line(i, entry.song.title.clone(), entry.song.artist_names(), entry.plays).id(me).radius(8.0).px(4.0).bg(SURFACE_HOVER.with_alpha(lit));
        songs = songs.child(row);
    }
    let mut artists = list("Top artists");
    for (i, entry) in stats.top_artists.iter().enumerate() {
        artists = artists.child(line(i, entry.name.clone(), String::new(), entry.plays).px(4.0));
    }
    let mut albums = list("Top albums");
    for (i, entry) in stats.top_albums.iter().enumerate() {
        albums = albums.child(line(i, entry.name.clone(), entry.artist.clone(), entry.plays).px(4.0));
    }

    page = page
        .child_opt(story)
        .child(numbers)
        .child(heading("Time per month"))
        .child(card().w_full().child(bars))
        .child(heading("Most played"))
        .child(row().w_full().wrap().align_start().gap(GAP).child(songs).child(artists).child(albums))
        .child(text_raw(crate::i18n::tr(format!("{} days with music so far.", stats.days_listened).into()).into_owned(), font(12.0, TEXT_TERTIARY)).margin(16.0, 0.0, 0.0, 0.0));
    (page, picked)
}
