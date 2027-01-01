// listening together, up to six people in one room: the sheet that makes or joins one, and what keeps this player in step with it.
// the way it stays in step comes from Listen 2gather in Mochy Music for Android, by realidkroo (github.com/realidkroo/mochy-music): everyone
// loads the song, waits for the slowest, starts at one agreed instant, and eases the speed a touch when it drifts. what carries it is ours, mochy_core::together

use super::settings::action_pill;
use super::settings_prefs::blur_enabled;
use super::sheet::{panel, scrim};
use super::Shell;
use crate::gfx::{Color, Rect, Scene, TextSystem};
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{col, icon, id, row, text, text_raw, Ui};
use crate::widgets::{hover, text_field, toggle_switch, TextFieldOpts};
use mochy_core::together::{shareable, tidy_code, Ask, News, Now, Room, MAX_PEOPLE};
use mochy_core::youtube::models::SongItem;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

const WIDTH: f32 = 420.0;
const PAD: f32 = 20.0;
const HEAD_H: f32 = 36.0;
const FIELD_H: f32 = 44.0;
const PERSON_H: f32 = 34.0;

// a new song waits this long at most for someone who's slow to load it, like the phone's rooms
const WAIT_FOR_ALL: f32 = 6.0;
// and once everyone has it, it starts this far ahead, time for the word to reach the farthest one
const START_LEAD_US: i64 = 500_000;
// the leader says where the song is this often even when nothing changed
const HEARTBEAT: f32 = 1.0;
// a song this far from where it was expected has jumped
const JUMPED: f64 = 0.12;

// closer than this is as good as together
const SETTLED: f64 = 0.015;
// past this the song jumps, and under it the speed eases it back
const SEEK_PAST: f64 = 0.1;
// a second of drift closes in about this many seconds, at most this much faster or slower, which is hard to hear for the few seconds it lasts
const EASE_SECS: f64 = 3.0;
const MAX_NUDGE: f64 = 0.02;
// a jump gets this long to land before it's judged
const SEEK_SETTLES: f32 = 0.5;
const SEEK_AGAIN: f32 = 1.0;
// near the end of a song one computer moves on a moment before another, and that isn't being out of step
const HANDOVER: f64 = 2.0;

#[derive(Default, PartialEq, Clone, Copy)]
enum Stage {
    #[default]
    Opening,
    In,
    Reconnecting,
}

// a new song everyone is still loading, who has it already and the instant it starts once that's settled
struct Hold {
    song: String,
    since: f32,
    ready: HashSet<u64>,
    start_at: Option<i64>,
}

#[derive(Default)]
pub(crate) struct Together {
    open: bool,
    typed: String,
    problem: Option<String>,
    copied: bool,
    room: Option<Room>,
    stage: Stage,
    host: String,
    people: Vec<String>,
    shared: bool,
    // the leader's: the list sent last and which of it plays, and the word sent last with when
    listed: Option<(u64, usize, Option<usize>)>,
    sent_list: Option<u64>,
    said: Option<(Now, f32)>,
    hold: Option<Hold>,
    // a guest's: what the leader said last, the song this computer said it has, and how the last jump went
    now: Option<Now>,
    has: Option<String>,
    woken_for: i64,
    drift: f64,
    sought: Option<f32>,
    judged: bool,
    lead: f64,
}

/// What a guest's player should do about being `off` seconds behind.
#[derive(Debug, PartialEq)]
enum Fix {
    Jump,
    Speed(f32),
}

fn fix(off: f64, drift: f64) -> Fix {
    if off.abs() > SEEK_PAST {
        Fix::Jump
    } else if drift.abs() < SETTLED {
        Fix::Speed(1.0)
    } else {
        Fix::Speed(1.0 + (drift / EASE_SECS).clamp(-MAX_NUDGE, MAX_NUDGE) as f32)
    }
}

impl Together {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        (self.open, self.copied, self.problem) = (true, false, None);
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn in_room(&self) -> bool {
        self.room.is_some()
    }

    // following someone else's room, so this computer's queue and controls are the room's
    pub fn listens(&self) -> bool {
        self.room.as_ref().is_some_and(|r| !r.leads) && self.stage != Stage::Opening
    }

    fn leads(&self) -> bool {
        self.room.as_ref().is_some_and(|r| r.leads)
    }

    pub fn holding(&self) -> bool {
        self.hold.is_some()
    }

    pub fn drop_hold(&mut self) -> bool {
        self.hold.take().is_some()
    }

    // a song loaded in a room waits for the room's word instead of starting by itself
    pub fn starts_silent(&self) -> bool {
        self.holding() || self.listens()
    }

    // the leader's fade between songs, so everyone's songs meet at the same spot
    pub fn crossfade(&self) -> Option<f32> {
        self.now.as_ref().filter(|_| self.listens()).map(|n| n.crossfade)
    }

    #[doc(hidden)]
    pub fn code(&self) -> Option<&str> {
        self.room.as_ref().filter(|_| self.stage == Stage::In).map(|r| r.code.as_str())
    }

}

fn my_name(shell: &Shell) -> String {
    shell.profiles.active().map(|p| p.name.clone()).unwrap_or_default()
}

pub(crate) fn make(shell: &mut Shell) {
    let room = Room::host(&my_name(shell), shell.backend.friends.me(), shell.backend.wake.clone());
    enter(shell, room);
}

pub(crate) fn join(shell: &mut Shell, code: &str) {
    let room = Room::join(code, &my_name(shell), shell.backend.friends.me(), shell.backend.wake.clone());
    enter(shell, room);
}

fn enter(shell: &mut Shell, room: Result<Room, String>) {
    let (open, typed) = (shell.together.open, std::mem::take(&mut shell.together.typed));
    shell.together = Together { open, typed, shared: true, ..Together::default() };
    match room {
        Ok(room) => shell.together.room = Some(room),
        Err(e) => shell.together.problem = Some(e),
    }
}

pub(crate) fn leave(shell: &mut Shell) {
    if !shell.together.in_room() {
        return;
    }
    let (listened, held) = (shell.together.listens(), shell.together.holding());
    shell.together = Together { open: shell.together.open, ..Together::default() };
    shell.player.set_follow(None);
    if listened {
        shell.repeat = false;
    }
    if held {
        shell.player.set_paused(false);
    }
}

impl Shell {
    // sends what was pressed to the room when this computer is a guest in one, true when that's all there is to do
    pub(crate) fn ask_room(&mut self, ask: Ask) -> bool {
        if !self.together.listens() {
            return false;
        }
        let adds = matches!(ask, Ask::Add(_));
        if !adds && !self.together.shared {
            self.toast(format!("Only {} controls this room.", self.together.host));
            return true;
        }
        if let Some(room) = &self.together.room {
            room.ask(ask);
        }
        if adds {
            self.toast("Added to the room, it plays next.".into());
        }
        true
    }

    // for what only the leader's own queue can do
    pub(crate) fn not_my_queue(&mut self) -> bool {
        if self.together.listens() {
            self.toast(format!("Only {} can change that in this room.", self.together.host));
            return true;
        }
        false
    }

    // a song picked in a room with someone else in it waits for everyone to have it
    pub(super) fn hold_for_room(&mut self, song: &SongItem) {
        if self.together.leads() && self.together.people.len() > 1 && song.source.is_none() {
            self.together.hold = Some(Hold { song: song.id.clone(), since: self.clock_at, ready: HashSet::new(), start_at: None });
        } else {
            self.together.hold = None;
        }
    }
}

// the room's news and this player's part in it, once a frame and while the window is hidden too
pub(super) fn tick(shell: &mut Shell, now: f32) {
    while let Some(news) = shell.together.room.as_ref().and_then(Room::news) {
        take(shell, news);
    }
    if shell.together.leads() {
        lead(shell, now);
    } else if shell.together.listens() {
        follow(shell, now);
    }
}

fn take(shell: &mut Shell, news: News) {
    match news {
        News::Open => {
            let me = my_name(shell);
            shell.together.stage = Stage::In;
            shell.together.people = vec![me];
        }
        News::Joined { host } => {
            // a steered phone would fight the room for the player
            shell.steer = None;
            if shell.together.stage == Stage::Opening {
                shell.toast(format!("You're in {host}'s room."));
            }
            let t = &mut shell.together;
            (t.stage, t.host) = (Stage::In, host);
        }
        News::People { names, ids, shared } => {
            let met = names.iter().zip(ids).filter_map(|(name, id)| Some((id?, name.clone()))).collect();
            shell.backend.friends.met(met);
            let t = &mut shell.together;
            if t.leads() && names.len() > t.people.len() && !t.people.is_empty() {
                if let Some(new) = names.last().cloned() {
                    shell.toast(format!("{new} joined the room."));
                }
            }
            shell.together.people = names;
            if !shell.together.leads() {
                shell.together.shared = shared;
            }
        }
        News::Queue(songs) => {
            shell.queue = songs;
            (shell.unshuffled, shell.shuffle, shell.play.radio, shell.play.more_pending) = (None, false, None, false);
            // the song that's on keeps its place, and one that's gone is put right by the next word from the leader
            shell.index = shell.current.as_ref().and_then(|c| shell.queue.iter().position(|s| s.id == c.id)).unwrap_or(0);
            shell.together.now = None;
        }
        News::Now(now) => shell.together.now = Some(now),
        News::Ready { seat, song } => {
            if let Some(hold) = shell.together.hold.as_mut().filter(|h| h.song == song) {
                hold.ready.insert(seat);
            }
        }
        News::Asked { by, ask } => asked(shell, by, ask),
        News::Reconnecting => shell.together.stage = Stage::Reconnecting,
        News::Over(why) => {
            leave(shell);
            shell.toast(why.clone());
            shell.together.problem = Some(why);
        }
    }
}

fn asked(shell: &mut Shell, by: String, ask: Ask) {
    match ask {
        Ask::Play(true) => shell.resume_or_retry(),
        Ask::Play(false) => shell.pause_playback(),
        Ask::Seek(to) => shell.seek(to),
        Ask::Next => shell.next(),
        Ask::Previous => shell.previous(),
        Ask::Jump(song) => {
            if let Some(at) = shell.queue.iter().position(|s| s.id == song) {
                shell.play_index(at);
            }
        }
        Ask::Add(songs) => {
            match songs.as_slice() {
                [one] => shell.toast(format!("{by} added to the room: {}", one.title)),
                many => shell.toast(format!("{by} added {} songs to the room.", many.len())),
            }
            if shell.current.is_none() {
                return shell.play_list_local(songs, 0);
            }
            for song in songs.into_iter().rev() {
                shell.play_next(song);
            }
        }
    }
}

fn lead(shell: &mut Shell, now: f32) {
    if shell.together.stage != Stage::In {
        return;
    }
    let mut hash = DefaultHasher::new();
    for song in &shell.queue {
        song.id.hash(&mut hash);
    }
    let (list, index) = (hash.finish(), shell.index);
    if shell.together.listed.is_none_or(|(l, i, _)| (l, i) != (list, index)) {
        let (songs, at) = shareable(&shell.queue, index);
        let mut hash = DefaultHasher::new();
        songs.hash(&mut hash);
        let sent = hash.finish();
        // moving to the next song usually leaves the list as it was
        if shell.together.sent_list != Some(sent) {
            shell.together.sent_list = Some(sent);
            shell.together.said = None;
            if let Some(room) = &shell.together.room {
                room.send_queue(songs);
            }
        }
        shell.together.listed = Some((list, index, at));
    }
    let at = shell.together.listed.and_then(|(_, _, at)| at).filter(|_| shell.current.is_some());
    let started = keep_hold(shell, now);
    let Some(room) = &shell.together.room else { return };
    let clock = room.clock();
    let (tempo, ratio) = shell.player.rates();
    // the same path through the speaker as the guests', so both sit at the same spot
    shell.player.set_follow(Some((tempo, ratio)));
    let running = !shell.together.holding() && shell.playing() && shell.player.has_song() && !shell.player.buffering();
    let mut word = Now { index: at, position: shell.player.position(), at: clock, running, tempo, ratio, crossfade: shell.player.crossfade(), repeat: shell.repeat };
    if let Some(start_at) = started {
        (word.running, word.at) = (true, start_at);
    }
    // the start is already announced, and until it comes there's nothing to add
    else if shell.together.hold.as_ref().is_some_and(|h| h.start_at.is_some()) {
        return;
    }
    let news = shell.together.said.as_ref().is_none_or(|(before, when)| {
        let same = Now { position: 0.0, at: 0, ..before.clone() } == Now { position: 0.0, at: 0, ..word.clone() };
        !same || (before.position_at(clock) - word.position_at(clock)).abs() > JUMPED || now - when >= HEARTBEAT
    });
    if news {
        room.send_now(word.clone());
        shell.together.said = Some((word, now));
    }
}

// holds a new song until everyone has it, and gives the instant it starts the moment that's decided
fn keep_hold(shell: &mut Shell, now: f32) -> Option<i64> {
    let others = shell.together.people.len().saturating_sub(1);
    let clock = shell.together.room.as_ref()?.clock();
    let hold = shell.together.hold.as_mut()?;
    if shell.current.as_ref().is_none_or(|s| s.id != hold.song) {
        shell.together.hold = None;
        return None;
    }
    if let Some(at) = hold.start_at {
        if clock >= at {
            shell.together.hold = None;
            shell.player.set_paused(false);
        } else {
            shell.player.set_paused(true);
        }
        return None;
    }
    if !shell.player.has_song() {
        return None;
    }
    shell.player.set_paused(true);
    if hold.ready.len() < others && now - hold.since < WAIT_FOR_ALL {
        return None;
    }
    let at = clock + START_LEAD_US;
    hold.start_at = Some(at);
    if let Some(room) = &shell.together.room {
        room.wake_at(at);
    }
    Some(at)
}

fn follow(shell: &mut Shell, now: f32) {
    let (Some(word), Some(clock)) = (shell.together.now.clone(), shell.together.room.as_ref().map(Room::clock)) else { return };
    shell.repeat = word.repeat;
    let Some(song) = word.index.and_then(|i| shell.queue.get(i)).cloned() else {
        // the leader has on something only their computer has
        if !shell.player.paused() {
            shell.player.set_paused(true);
        }
        return;
    };
    let (at, target) = (word.index.unwrap_or(0), word.position_at(clock));
    if shell.current.as_ref().is_none_or(|c| c.id != song.id) {
        let left = |song: &SongItem, position: f64| song.duration.map_or(f64::MAX, |d| d as f64 - position);
        let near = HANDOVER + word.crossfade as f64;
        let moved_on_first = shell.index == at + 1 && word.running && left(&song, target) < near;
        let about_to = shell.index + 1 == at && word.running && target < near && shell.current.as_ref().is_some_and(|c| left(c, shell.player.position()) < 0.5) && shell.play.queued_id.is_some();
        if !moved_on_first && !about_to {
            (shell.together.sought, shell.together.has, shell.together.drift) = (None, None, 0.0);
            shell.play_index(at);
        }
        return;
    }
    shell.index = at;
    if !shell.player.has_song() {
        return;
    }
    if shell.together.has.as_ref() != Some(&song.id) {
        shell.together.has = Some(song.id.clone());
        if let Some(room) = &shell.together.room {
            room.ready(song.id.clone());
        }
    }
    if word.running && clock < word.at && shell.together.woken_for != word.at {
        shell.together.woken_for = word.at;
        if let Some(room) = &shell.together.room {
            room.wake_at(word.at);
        }
    }
    let sounds = word.running && clock >= word.at;
    let off = target - shell.player.position();
    let mut since_jump = shell.together.sought.map_or(f32::MAX, |t| now - t);
    if shell.player.paused() == sounds {
        // someone who comes in halfway goes to the right spot before making a sound
        if sounds && off.abs() > SEEK_PAST {
            (shell.together.sought, shell.together.judged) = (Some(now), false);
            since_jump = 0.0;
            shell.seek_here(target + shell.together.lead);
        }
        shell.player.set_paused(!sounds);
        shell.push_player_mirror(true);
    }
    if !sounds {
        shell.player.set_follow(Some((word.tempo, word.ratio)));
        if off.abs() > 0.05 && since_jump > SEEK_SETTLES {
            shell.together.sought = Some(now);
            shell.together.judged = true;
            shell.seek_here(target);
        }
        return;
    }
    if shell.player.buffering() || since_jump < SEEK_SETTLES {
        return;
    }
    let t = &mut shell.together;
    if !t.judged {
        // however late the last jump landed, the next one aims that much further ahead
        t.judged = true;
        t.lead = (t.lead + off).clamp(0.0, 0.5);
        t.drift = off;
    }
    t.drift = if off.abs() > SEEK_PAST { off } else { t.drift * 0.7 + off * 0.3 };
    match fix(off, t.drift) {
        Fix::Jump if since_jump > SEEK_AGAIN => {
            (t.sought, t.judged) = (Some(now), false);
            let to = target + t.lead;
            shell.player.set_follow(Some((word.tempo, word.ratio)));
            shell.seek_here(to);
        }
        Fix::Jump => {}
        Fix::Speed(nudge) => shell.player.set_follow(Some((word.tempo, word.ratio * nudge))),
    }
}

pub(super) fn snapshot(shell: &mut Shell, people: &[&str]) {
    shell.together.open();
    if !people.is_empty() {
        make(shell);
        (shell.together.stage, shell.together.people) = (Stage::In, people.iter().map(|p| p.to_string()).collect());
    }
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    let showing = shell.together.open;
    let open = ui.flag(id("together"), showing, if showing { 0.32 } else { 0.22 });
    if open < 0.001 {
        return;
    }
    if ui.clicked(id("tg-scrim")) || ui.clicked(id("tg-close")) {
        shell.together.close();
        ui.blur();
    }
    if ui.clicked(id("tg-make")) {
        make(shell);
    }
    if ui.clicked(id("tg-leave")) {
        leave(shell);
    }
    if ui.clicked(id("tg-copy")) {
        shell.together.copied = shell.together.code().is_some_and(|c| crate::system::copy_text(c.to_string()));
    }
    if ui.clicked(id("tg-share")) && shell.together.leads() {
        shell.together.shared = !shell.together.shared;
        if let Some(room) = &shell.together.room {
            room.share_controls(shell.together.shared);
        }
    }
    let (field, _, submitted) = text_field(
        ui,
        id("tg-code"),
        &mut shell.together.typed,
        TextFieldOpts { placeholder: "Room code", max_len: 24, height: FIELD_H, radius: 16.0, clearable: true, ..TextFieldOpts::default() },
    );
    let whole = tidy_code(&shell.together.typed);
    if let Some(code) = whole.clone().filter(|_| !shell.together.in_room() && (submitted || ui.clicked(id("tg-join")))) {
        ui.blur();
        join(shell, &code);
    }

    let (friends, friends_h) = super::friends::section(shell, ui);
    let close = id("tg-close");
    let close_lit = hover(ui, close);
    let head = row()
        .h(HEAD_H)
        .align_center()
        .justify_between()
        .child(text("Listen together", bold(17.0, TEXT)))
        .child(row().id(close).size(32.0, 32.0).radius(16.0).center().bg(Color::WHITE.with_alpha(0.08 + 0.08 * close_lit)).child(icon("close", 13.0, TEXT)));
    let note = |words: &'static str| text(words, font(13.0, TEXT_SECONDARY)).margin(10.0, 0.0, 14.0, 0.0);
    let t = &shell.together;

    let (body, height) = if !t.in_room() {
        let problem = crate::i18n::tr(t.problem.clone().unwrap_or_default().into()).into_owned();
        let join = if whole.is_some() { action_pill(ui, id("tg-join"), "Join", false, true) } else { action_pill(ui, id("tg-join-off"), "Join", false, false).opacity(0.45) };
        let body = col()
            .child(note("The same music at the same moment, for up to 6 friends. Make a room and share its code, or type a friend's."))
            .child(row().child(action_pill(ui, id("tg-make"), "Make a room", false, true)))
            .child(col().h(16.0))
            .child(row().gap(10.0).align_center().child(col().grow(1.0).min_w(0.0).child(field)).child(join))
            .child(text_raw(problem, font(12.0, TEXT_SECONDARY).lines(2)).h(32.0).margin(8.0, 0.0, 0.0, 4.0))
            .child(text("Computers connect straight to the one that made the room, so only share the code with friends.", font(12.0, TEXT_TERTIARY)));
        (body, 236.0)
    } else if t.stage == Stage::Opening {
        let words = if t.leads() { "Opening the room…" } else { "Looking for the room…" };
        (col().child(note(words)).child(row().child(action_pill(ui, id("tg-leave"), "Cancel", false, false))), 80.0)
    } else {
        let code = t.room.as_ref().map(|r| r.code.clone()).unwrap_or_default();
        let copy = action_pill(ui, id("tg-copy"), if t.copied { "Copied" } else { "Copy code" }, false, !t.copied);
        let mut people = col();
        for (i, name) in t.people.iter().enumerate() {
            people = people.child(
                row()
                    .h(PERSON_H)
                    .gap(10.0)
                    .align_center()
                    .child(icon("profile", 15.0, TEXT_SECONDARY))
                    .child(text_raw(name.clone(), font(13.5, TEXT).lines(1)).min_w(0.0))
                    .child(text(if i == 0 { "made the room" } else { "" }, font(12.0, TEXT_TERTIARY))),
            );
        }
        let state = if t.stage == Stage::Reconnecting {
            crate::i18n::tr_str("Reconnecting…").to_string()
        } else if t.leads() {
            crate::i18n::tr(format!("{} of {} people", t.people.len(), MAX_PEOPLE).into()).into_owned()
        } else if t.now.as_ref().is_some_and(|n| n.index.is_none()) {
            crate::i18n::tr(format!("Waiting for {} to play something", t.host).into()).into_owned()
        } else {
            let delay = t.room.as_ref().map_or(0.0, Room::round_trip_ms).round() as i64;
            crate::i18n::tr(format!("In step with {}, {} ms away", t.host, delay).into()).into_owned()
        };
        let mut body = col()
            .child(row().margin(12.0, 0.0, 12.0, 0.0).align_center().justify_between().child(text_raw(code, bold(24.0, TEXT))).child(copy))
            .child(text_raw(state, font(12.5, TEXT_SECONDARY).lines(1)).margin(0.0, 0.0, 6.0, 0.0))
            .child(people);
        let mut height = 142.0 + t.people.len() as f32 * PERSON_H;
        if t.leads() {
            let shared = t.shared;
            body = body.child(row().h(44.0).align_center().justify_between().child(text("Everyone can use the controls", font(13.5, TEXT))).child(toggle_switch(ui, id("tg-share"), shared)));
            height += 44.0;
        }
        let leave = if shell.together.leads() { "End the room" } else { "Leave" };
        (body.child(row().margin(12.0, 0.0, 0.0, 0.0).child(action_pill(ui, id("tg-leave"), leave, true, false))), height)
    };

    let (body, height) = if t.in_room() && t.stage == Stage::Opening { (body, height) } else { (body.child(friends), height + friends_h) };
    let height = PAD * 2.0 + HEAD_H + height;
    scrim(ui, scene, text_system, id("tg-scrim"), open, w, h);
    let rect = super::phone::dialog(shell, Rect::new(((w - WIDTH) * 0.5).max(16.0), ((h - height) * 0.5).max(16.0), WIDTH, height), w);
    ui.render(scene, text_system, panel(id("tg-panel"), open, 0.0, rect.w, height, PAD, blur_enabled(&shell.settings)).child(col().w_full().child(head).child(body)), rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_drift_eases_and_big_drift_jumps() {
        assert_eq!(fix(0.01, 0.01), Fix::Speed(1.0));
        assert_eq!(fix(0.9, 0.9), Fix::Jump);
        assert_eq!(fix(-0.9, -0.9), Fix::Jump);
        // behind goes faster, ahead goes slower, and never by more than nobody hears
        assert!(matches!(fix(0.05, 0.05), Fix::Speed(s) if s > 1.0 && s <= 1.02));
        assert_eq!(fix(-0.09, -0.09), Fix::Speed(0.98));
    }

    #[test]
    fn easing_really_brings_two_players_together() {
        // the room at normal speed and a guest 90 ms behind, checked four times a second like a hidden window
        let mut off = 0.09f64;
        for _ in 0..4 * 10 {
            let Fix::Speed(speed) = fix(off, off) else { panic!("jumped at {off}") };
            off -= (speed as f64 - 1.0) * 0.25;
        }
        assert!(off.abs() < 0.02, "{off}");
    }

    // six players in one room, each on its own thread and as hidden as a minimised window, playing real songs in silence.
    // it prints how far each guest's song is from the leader's, against this computer's clock and not the room's
    #[test]
    #[ignore = "needs the internet, a speaker and MOCHY_DATA_DIR pointing at an empty folder"]
    fn six_players_stay_together() {
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};
        type Heard = Vec<(f64, String, f64, bool)>;
        let songs: Vec<SongItem> = [("dQw4w9WgXcQ", 213), ("9bZkp7q19f0", 252), ("kJQP7kiw5Fk", 282)]
            .map(|(id, secs)| SongItem {
                id: id.into(),
                title: id.into(),
                artists: vec![],
                album: None,
                duration: Some(secs),
                thumbnail: String::new(),
                explicit: false,
                music_video_type: None,
                source: None,
            })
            .to_vec();
        let zero = Instant::now();
        let code = Arc::new(Mutex::new(None::<String>));
        let players: Vec<_> = (0..MAX_PEOPLE)
            .map(|seat| {
                let (code, songs) = (code.clone(), songs.clone());
                std::thread::spawn(move || -> Heard {
                    let gpu = crate::gfx::Gpu::open_headless(&crate::gfx::GpuPrefs::from_args(&[])).unwrap();
                    let text = TextSystem::new();
                    let mut renderer = crate::gfx::Renderer::new(&gpu, &text);
                    let me = std::thread::current();
                    let mut shell = Shell::new(&gpu, &mut renderer, Arc::new(move || me.unpark())).unwrap();
                    shell.set_hidden(true);
                    shell.player.set_volume(0.0);
                    let (mut heard, mut step, mut entered) = (Heard::new(), 0, seat == 0);
                    if seat == 0 {
                        make(&mut shell);
                    }
                    loop {
                        let t = zero.elapsed().as_secs_f64();
                        if t > 130.0 {
                            return heard;
                        }
                        shell.background(t as f32);
                        if !entered {
                            // the last one comes in halfway through a song
                            if seat < MAX_PEOPLE - 1 || t > 60.0 {
                                if let Some(code) = code.lock().unwrap().clone() {
                                    join(&mut shell, &code);
                                    entered = true;
                                }
                            }
                        } else if seat == 0 {
                            if let Some(open) = shell.together.code() {
                                *code.lock().unwrap() = Some(open.to_string());
                            }
                            let due = [(30.0, 0), (55.0, 1), (75.0, 2), (80.0, 3), (90.0, 4), (110.0, 5)];
                            if due.get(step).is_some_and(|(at, _)| t > *at) {
                                match step {
                                    0 => shell.play_list_local(songs.clone(), 0),
                                    1 => shell.seek(100.0),
                                    2 => shell.pause_playback(),
                                    3 => shell.resume_or_retry(),
                                    4 => shell.next(),
                                    _ => shell.seek(shell.player.duration() - 8.0),
                                }
                                step += 1;
                            }
                        } else if seat == 1 && t > 100.0 && step == 0 {
                            step = 1;
                            shell.seek(150.0);
                        }
                        if let Some(song) = &shell.current {
                            heard.push((zero.elapsed().as_secs_f64(), song.id.clone(), shell.player.position(), !shell.player.paused() && shell.player.has_song()));
                        }
                        // a hidden window looks around four times a second, and once more whenever it's woken
                        std::thread::park_timeout(Duration::from_millis(250));
                    }
                })
            })
            .collect();
        let heard: Vec<Heard> = players.into_iter().map(|p| p.join().unwrap()).collect();
        let mut settled = vec![];
        for (seat, theirs) in heard.iter().enumerate().skip(1) {
            let mut offs = vec![];
            for (t, id, at, on) in theirs {
                // where the leader was at that instant, from the two looks around it
                let Some(i) = heard[0].iter().position(|h| h.0 > *t).filter(|i| *i > 0) else { continue };
                let (a, b) = (&heard[0][i - 1], &heard[0][i]);
                if !(*on && a.3 && b.3) || a.1 != *id || b.1 != *id || (b.2 - a.2 - (b.0 - a.0)).abs() > 0.05 {
                    continue;
                }
                offs.push((*t, (at - a.2 - (t - a.0)) * 1000.0));
            }
            let every: Vec<String> = offs.iter().step_by(8).map(|(t, off)| format!("{t:.0}s {off:.0}")).collect();
            let mut last: Vec<f64> = offs.iter().map(|o| o.1.abs()).collect();
            last.sort_by(f64::total_cmp);
            println!("guest {seat}: {} looks, middle {:.0} ms, 95 of 100 under {:.0} ms | {}", last.len(), last[last.len() / 2], last[last.len() * 95 / 100], every.join(", "));
            settled.push((last[last.len() / 2], last[last.len() * 95 / 100]));
        }
        assert!(settled.iter().all(|(middle, most)| *middle < 40.0 && *most < 150.0), "{settled:?}");
    }
}
