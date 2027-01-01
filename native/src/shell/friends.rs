// friends on screen: the people saved from shared rooms and the button that asks them into yours, the sheet that shares a playlist,
// and the popups when a friend asks you in or wants to share one. what travels between computers is mochy_core::friends

use super::alert::{Alert, AlertAction};
use super::settings::action_pill;
use super::settings_prefs::blur_enabled;
use super::sheet::{panel, scrim};
use super::{together, Shell, WindowRequest};
use crate::backend::CollectionId;
use crate::gfx::{Color, Rect, Scene, TextSystem};
use crate::theme::{bold, font, TEXT, TEXT_SECONDARY, TEXT_TERTIARY};
use crate::ui::{col, div, icon, id, id_at, row, text, text_raw, El, Ui};
use crate::widgets::{hover, text_field, toggle_switch, TextFieldOpts};
use mochy_core::friends::{News, Person, View};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

const WIDTH: f32 = 420.0;
const PAD: f32 = 20.0;
const HEAD_H: f32 = 36.0;
const FIELD_H: f32 = 44.0;
pub(super) const ROW_H: f32 = 42.0;
pub(super) const ROWS_SHOWN: usize = 4;
const HERE: Color = Color::hex(0x34c759);

// a popup's question, answered by its buttons
enum Question {
    Room(String),
    List(String),
}

#[derive(Default)]
pub(crate) struct FriendsUi {
    open: bool,
    // the playlist the sheet is about, one that doesn't exist yet when it's a new one
    playlist: String,
    title: String,
    new: bool,
    chosen: HashSet<String>,
    rooms: VecDeque<(String, String)>,
    question: Option<Question>,
    // offered playlists already asked about since the app opened
    asked: HashSet<String>,
    // friends to ask in once the room is up, and the ones who were
    to_invite: Vec<String>,
    invited: HashSet<String>,
    seen: Option<Arc<View>>,
}

impl FriendsUi {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn was_invited(&self, id: &str) -> bool {
        self.invited.contains(id) || self.to_invite.iter().any(|i| i == id)
    }
}

/// Opens the sheet for a playlist of yours, or for one about to be made when there's none.
pub(super) fn open(shell: &mut Shell, playlist: Option<(String, String)>) {
    let new = playlist.is_none();
    let (playlist, title) = playlist.unwrap_or_else(|| (mochy_core::library::new_playlist_id(), String::new()));
    let f = &mut shell.friends;
    (f.open, f.playlist, f.title, f.new) = (true, playlist, title, new);
    f.chosen.clear();
}

/// Asks a friend into the room, making one first when there isn't any.
pub(super) fn invite(shell: &mut Shell, friend: &str) {
    if !shell.together.in_room() {
        together::make(shell);
    }
    shell.friends.to_invite.push(friend.into());
}

// the friends' news and what's waiting to be asked, next to the room's own tick
pub(super) fn tick(shell: &mut Shell) {
    while let Some(news) = shell.backend.friends.news() {
        take(shell, news);
    }
    if !shell.together.in_room() {
        shell.friends.to_invite.clear();
        shell.friends.invited.clear();
    } else if let Some(code) = shell.together.code().map(str::to_string) {
        for friend in std::mem::take(&mut shell.friends.to_invite) {
            shell.backend.friends.invite(&friend, &code);
            shell.friends.invited.insert(friend);
        }
    }
    let view = shell.backend.friends.view();
    if shell.friends.seen.as_ref().is_none_or(|seen| !Arc::ptr_eq(seen, &view)) {
        shell.friends.seen = Some(view.clone());
        refresh_page(shell, &view);
    }
    if shell.alert.is_none() {
        ask(shell, &view);
    }
}

// an open shared playlist shows what the others just changed
fn refresh_page(shell: &mut Shell, view: &View) {
    let Some(page) = &shell.route else { return };
    let CollectionId::Playlist(open) = &page.opened.id else { return };
    let Some(list) = view.list_of(open) else { return };
    let shown: HashSet<&str> = page.songs().iter().filter(|s| s.source.is_none()).map(|s| s.id.as_str()).collect();
    if page.loaded.is_some() && (shown.len() != list.by.len() || list.by.keys().any(|k| !shown.contains(k.as_str()))) {
        let id = page.opened.id.clone();
        shell.backend.collection(id);
    }
}

fn take(shell: &mut Shell, news: News) {
    match news {
        News::Invited { name, code } => {
            // asking twice is still one question
            shell.friends.rooms.retain(|(who, _)| *who != name);
            shell.friends.rooms.push_back((name, code));
            flash(shell);
        }
        News::Offered { list, .. } => {
            shell.friends.asked.remove(&list);
            flash(shell);
        }
        News::Added { by, title, count: 1, list } => shell.toast(format!("{by} put {title} in {list}.")),
        News::Added { count, list, .. } => shell.toast(format!("{count} new songs in {list}.")),
        News::Picked { count: 0, .. } => shell.toast("Couldn't find similar songs right now.".into()),
        News::Picked { count, list } => shell.toast(format!("Put {count} similar songs in {list}.")),
        News::Library => shell.backend.library(),
    }
}

// lights up the taskbar button when the window isn't in front
fn flash(shell: &mut Shell) {
    shell.window_request.get_or_insert(WindowRequest::Attention);
}

fn ask(shell: &mut Shell, view: &View) {
    // a popup put away by something else took its question with it
    shell.friends.question = None;
    if let Some((name, code)) = shell.friends.rooms.pop_front() {
        // already in that very room
        if shell.together.code() == Some(code.as_str()) {
            return;
        }
        shell.friends.question = Some(Question::Room(code));
        shell.alert = Some(Alert::friends(format!("{name} asks you in"), "Listen to the same music at the same moment.", vec![AlertAction::NotNow, AlertAction::JoinRoom]));
        return;
    }
    let Some((list, from)) = view.offers.iter().find(|(l, _)| !shell.friends.asked.contains(&l.id)) else { return };
    shell.friends.asked.insert(list.id.clone());
    shell.friends.question = Some(Question::List(list.id.clone()));
    let message = format!("{} has {} songs. It goes in your library, and everyone in it can add and remove songs.", list.name, list.by.len());
    shell.alert = Some(Alert::friends(format!("{from} shares a playlist with you"), message, vec![AlertAction::RefuseList, AlertAction::TakeList]));
}

pub(super) fn answer(shell: &mut Shell, action: AlertAction) {
    match (shell.friends.question.take(), action) {
        (Some(Question::Room(code)), AlertAction::JoinRoom) => {
            together::leave(shell);
            together::join(shell, &code);
        }
        (Some(Question::List(list)), AlertAction::TakeList) => {
            shell.backend.friends.answer(&list, true);
            shell.toast("It's in your library.".into());
        }
        (Some(Question::List(list)), AlertAction::RefuseList) => shell.backend.friends.answer(&list, false),
        _ => {}
    }
}

/// A friend's line: a green dot while they have the app open, their name, and whatever goes at the end.
pub(super) fn person<'a>(who: &Person, end: El<'a>) -> El<'a> {
    row()
        .h(ROW_H)
        .no_shrink()
        .gap(10.0)
        .align_center()
        .child(div().size(8.0, 8.0).no_shrink().radius(4.0).bg(if who.online { HERE } else { Color::WHITE.with_alpha(0.18) }))
        .child(text_raw(who.name.clone(), font(13.5, TEXT).lines(1)).grow(1.0).min_w(0.0))
        .child(end)
}

fn small<'a>(words: &'static str) -> El<'a> {
    text(words, font(12.0, TEXT_TERTIARY)).no_shrink()
}

/// The friends in the room sheet, with how tall they are.
pub(super) fn section<'a>(shell: &mut Shell, ui: &mut Ui) -> (El<'a>, f32) {
    let view = shell.backend.friends.view();
    if view.friends.is_empty() {
        let words = "Whoever you share a room with is saved here, and next time you ask them in by name.";
        return (col().child(text(words, font(12.0, TEXT_TERTIARY)).margin(14.0, 0.0, 0.0, 0.0)), 48.0);
    }
    let mut friends = view.friends.clone();
    friends.sort_by_key(|f| (!f.online, f.name.to_lowercase()));
    let mut list = col().scroll_y(id("fr-list")).h(friends.len().min(ROWS_SHOWN) as f32 * ROW_H).min_h(0.0);
    for f in &friends {
        let (ask, drop) = (id(&format!("fr-ask-{}", f.id)), id(&format!("fr-drop-{}", f.id)));
        if ui.clicked(ask) {
            invite(shell, &f.id);
        }
        if ui.clicked(drop) {
            shell.backend.friends.forget(&f.id);
            shell.toast(format!("{} isn't saved as a friend anymore.", f.name));
        }
        let state = if !f.online {
            small("Not here now")
        } else if shell.friends.was_invited(&f.id) {
            small("Invited")
        } else {
            action_pill(ui, ask, "Invite", false, true)
        };
        let lit = hover(ui, drop);
        let away = row().id(drop).size(26.0, 26.0).no_shrink().radius(13.0).center().bg(Color::WHITE.with_alpha(0.08 * lit)).child(icon("close", 10.0, TEXT_TERTIARY.lerp(TEXT, lit)));
        list = list.child(person(f, row().no_shrink().gap(6.0).align_center().child(state).child(away)));
    }
    if ui.clicked(id("fr-receive")) {
        shell.backend.friends.receive(!view.on);
    }
    if ui.clicked(id("fr-new-list")) {
        shell.together.close();
        open(shell, None);
    }
    let body = col()
        .child(text("Friends", bold(14.0, TEXT)).margin(16.0, 0.0, 4.0, 0.0))
        .child(list)
        .child(row().h(44.0).align_center().justify_between().child(text("Friends can reach me", font(13.5, TEXT))).child(toggle_switch(ui, id("fr-receive"), view.on)))
        .child(row().margin(6.0, 0.0, 0.0, 0.0).child(action_pill(ui, id("fr-new-list"), "New shared playlist", false, false)));
    (body, 40.0 + friends.len().min(ROWS_SHOWN) as f32 * ROW_H + 44.0 + 44.0)
}

pub(super) fn draw(shell: &mut Shell, ui: &mut Ui, scene: &mut Scene, text_system: &mut TextSystem, w: f32, h: f32) {
    let showing = shell.friends.open;
    let open = ui.flag(id("friends"), showing, if showing { 0.32 } else { 0.22 });
    if open < 0.001 {
        return;
    }
    let view = shell.backend.friends.view();
    let shared = view.list_of(&shell.friends.playlist).cloned();
    if ui.clicked(id("fs-scrim")) || ui.clicked(id("fs-close")) {
        shell.friends.close();
        ui.blur();
    }
    if ui.clicked(id("fs-room")) {
        shell.friends.close();
        shell.together.open();
    }
    let (field, _, _) = text_field(ui, id("fs-name"), &mut shell.friends.title, TextFieldOpts { placeholder: "Playlist name", max_len: 60, height: FIELD_H, radius: 16.0, clearable: true, ..TextFieldOpts::default() });
    if ui.clicked(id("fs-share")) && !shell.friends.chosen.is_empty() {
        ui.blur();
        let f = &mut shell.friends;
        let typed = f.title.trim();
        let name = if typed.is_empty() { crate::i18n::tr_str("With friends").to_string() } else { typed.to_string() };
        let with: Vec<String> = std::mem::take(&mut f.chosen).into_iter().collect();
        f.title = name.clone();
        shell.backend.friends.share(&f.playlist, &name, with);
        shell.toast(format!("{name} is shared. It reaches each friend when they have the app open."));
    }
    if let Some(list) = &shared {
        if ui.clicked(id("fs-auto")) {
            shell.backend.friends.set_auto(&list.id, !list.auto);
            if !list.auto {
                shell.toast("Looking for songs like the ones in it…".into());
            }
        }
        if ui.clicked(id("fs-pick")) {
            shell.backend.friends.pick(&list.id);
            shell.toast("Looking for songs like the ones in it…".into());
        }
    }

    let close = id("fs-close");
    let close_lit = hover(ui, close);
    let title = match &shared {
        Some(list) => text_raw(list.name.clone(), bold(17.0, TEXT).lines(1)),
        None if shell.friends.new => text("New shared playlist", bold(17.0, TEXT)),
        None => text("Share with friends", bold(17.0, TEXT)),
    };
    let head = row()
        .h(HEAD_H)
        .gap(10.0)
        .align_center()
        .justify_between()
        .child(title.min_w(0.0))
        .child(row().id(close).size(32.0, 32.0).no_shrink().radius(16.0).center().bg(Color::WHITE.with_alpha(0.08 + 0.08 * close_lit)).child(icon("close", 13.0, TEXT)));

    let inside: HashSet<&str> = shared.iter().flat_map(|l| &l.members).map(|m| m.id.as_str()).collect();
    let (body, height) = if view.friends.is_empty() && shared.is_none() {
        let body = col()
            .child(text("You don't have friends saved yet. Listen together once with someone and they're saved for next time.", font(13.0, TEXT_SECONDARY)).margin(10.0, 0.0, 14.0, 0.0))
            .child(row().child(action_pill(ui, id("fs-room"), "Listen together", false, true)));
        (body, 100.0)
    } else {
        let mut body = col();
        let mut height = 0.0;
        if shared.is_none() && shell.friends.new {
            body = body.child(col().margin(12.0, 0.0, 0.0, 0.0).child(field));
            height += 12.0 + FIELD_H;
        }
        let words = if shared.is_some() { "Everyone in it can add, remove and rename. Changes travel while two of you have the app open." } else { "Pick who's in. Everyone can add and remove songs, like in a playlist of their own." };
        body = body.child(text(words, font(12.5, TEXT_SECONDARY)).margin(12.0, 0.0, 8.0, 0.0));
        height += 56.0;
        let members = shared.iter().flat_map(|l| &l.members);
        let others: Vec<&Person> = view.friends.iter().filter(|f| !inside.contains(f.id.as_str())).collect();
        let count = inside.len() + others.len();
        let tall = count.clamp(1, 5) as f32 * ROW_H;
        let mut people = col().scroll_y(id("fs-people")).h(tall).min_h(0.0);
        for m in members {
            people = people.child(person(m, small("in the playlist")));
        }
        for (i, f) in others.into_iter().enumerate() {
            let pick = id_at("fs-pick-friend", i);
            if ui.clicked(pick) && !shell.friends.chosen.remove(&f.id) {
                shell.friends.chosen.insert(f.id.clone());
            }
            people = people.child(person(f, toggle_switch(ui, pick, shell.friends.chosen.contains(&f.id))));
        }
        body = body.child(people);
        height += tall;
        if let Some(list) = &shared {
            let words = col().grow(1.0).min_w(0.0).gap(2.0).child(text("Smart automatic mode", font(13.5, TEXT))).child(text("Adds songs that fit everyone's style as the playlist grows.", font(12.0, TEXT_TERTIARY)));
            body = body.child(row().h(64.0).gap(12.0).align_center().child(words).child(toggle_switch(ui, id("fs-auto"), list.auto)));
            height += 64.0;
        }
        let mut buttons = row().gap(8.0).margin(12.0, 0.0, 0.0, 0.0);
        if shell.friends.chosen.is_empty() {
            if shared.is_none() {
                buttons = buttons.child(action_pill(ui, id("fs-share-off"), "Share", false, false).opacity(0.45));
            }
        } else {
            buttons = buttons.child(action_pill(ui, id("fs-share"), if shared.is_some() { "Add to the playlist" } else { "Share" }, false, true));
        }
        if shared.is_some() {
            buttons = buttons.child(action_pill(ui, id("fs-pick"), "Add similar songs", false, false));
        }
        (body.child(buttons), height + 54.0)
    };

    let height = PAD * 2.0 + HEAD_H + height;
    scrim(ui, scene, text_system, id("fs-scrim"), open, w, h);
    let rect = super::phone::dialog(shell, Rect::new(((w - WIDTH) * 0.5).max(16.0), ((h - height) * 0.5).max(16.0), WIDTH, height), w);
    ui.render(scene, text_system, panel(id("fs-panel"), open, 0.0, rect.w, height, PAD, blur_enabled(&shell.settings)).child(col().w_full().child(head).child(body)), rect);
}

// snapshots only, the sheet for a playlist, or the popup when it's named that
pub(super) fn snapshot(shell: &mut Shell, what: &str) {
    match what {
        "invite" => {
            shell.friends.rooms.push_back(("Joa".into(), "ABCDE-FGHJK".into()));
            tick(shell);
        }
        "new" => open(shell, None),
        playlist => open(shell, Some((playlist.into(), playlist.into()))),
    }
}
