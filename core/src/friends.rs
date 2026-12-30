// the people you've shared a room with, and the playlists you keep together with them. every installation has a key of its own, and that's how two of them
// find each other again and call directly: no account, no server of ours. nothing here goes online until there's a friend, and it can be switched off

use crate::library::{new_playlist_id, Library, PlaylistChange};
use crate::together::{endpoint, read, tidy_code, tidy_name, trusted, write, write_raw};
use crate::youtube::innertube::InnerTube;
use crate::youtube::models::{SongItem, WatchEndpoint};
use iroh::endpoint::{Connection, RecvStream};
use iroh::{Endpoint, EndpointId, SecretKey, Signature};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::timeout;

const ALPN: &[u8] = b"mochy/friends/1";
const FILE: &str = "friends.json";
const MAX_WORD: usize = 4 * 1024 * 1024;
const MAX_FRIENDS: usize = 200;
const MAX_MEMBERS: usize = 32;
// removed songs count too, since the list remembers them so nobody's older copy brings them back
const MAX_SONGS: usize = 5000;
const MAX_LISTS: usize = 100;
const MAX_KNOCKING: usize = 12;
const CONNECT_WAIT: Duration = Duration::from_secs(20);
const HELLO_WAIT: Duration = Duration::from_secs(10);
// a friend who opens the app calls everyone, so this is only for calls that went missing
const CALL_AGAIN: Duration = Duration::from_secs(300);
const LOOK_AROUND: Duration = Duration::from_secs(60);
const AFTER_A_DROP: Duration = Duration::from_secs(4);
// songs added one after another are answered with one search for similar ones, youtube turns away whoever asks too often
const PICK_AFTER: Duration = Duration::from_secs(8);
const PICK_SEEDS: usize = 4;
const PICKS: usize = 5;
const DAY_MS: i64 = 86_400_000;

// ---- who is who

/// This installation's own key. Its public half is how friends know it.
#[derive(Clone)]
pub struct Identity(SecretKey);

/// Shows that whoever is on this line of this room holds the key they say.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Proof {
    id: String,
    sig: Vec<u8>,
}

// both ends of the line are in it, so it's worth nothing in another room or to another person
fn statement(leads: bool, room: EndpointId, line: EndpointId) -> Vec<u8> {
    let mut words = if leads { b"mochy room leader 1".to_vec() } else { b"mochy room guest 1 ".to_vec() };
    words.extend_from_slice(room.as_bytes());
    words.extend_from_slice(line.as_bytes());
    words
}

impl Identity {
    pub fn new() -> Result<Self, String> {
        let mut key = [0u8; 32];
        SystemRandom::new().fill(&mut key).map_err(|_| "Couldn't make a key.".to_string())?;
        Ok(Self(SecretKey::from_bytes(&key)))
    }

    pub fn id(&self) -> String {
        self.0.public().to_string()
    }

    pub(crate) fn prove(&self, leads: bool, room: EndpointId, line: EndpointId) -> Proof {
        Proof { id: self.id(), sig: self.0.sign(&statement(leads, room, line)).to_bytes().to_vec() }
    }
}

impl Proof {
    pub(crate) fn check(&self, leads: bool, room: EndpointId, line: EndpointId) -> Option<String> {
        let who: EndpointId = self.id.parse().ok()?;
        let sig: [u8; Signature::LENGTH] = self.sig.as_slice().try_into().ok()?;
        who.verify(&statement(leads, room, line), &Signature::from_bytes(&sig)).ok()?;
        Some(who.to_string())
    }
}

fn tidy_id(id: &str) -> Option<String> {
    id.parse::<EndpointId>().ok().map(|id| id.to_string())
}

// ---- a shared playlist

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Member {
    id: String,
    name: String,
    at: i64,
    gone: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    song: SongItem,
    by: String,
    /// put there by the automatic mode
    auto: bool,
    added: i64,
    at: i64,
    gone: bool,
}

/// Everyone has a copy of this. Of each song, member and setting the newest change wins, so copies that meet in any order end up the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct List {
    id: String,
    name: String,
    named_at: i64,
    auto: bool,
    auto_at: i64,
    members: Vec<Member>,
    songs: Vec<Entry>,
}

// later than what it replaces even when this computer's clock runs behind
fn stamp(before: i64) -> i64 {
    now_ms().max(before.saturating_add(1))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl List {
    fn has(&self, who: &str) -> bool {
        self.members.iter().any(|m| m.id == who && !m.gone)
    }

    fn live(&self) -> impl Iterator<Item = &Entry> {
        self.songs.iter().filter(|e| !e.gone)
    }

    // the list with none of its songs or members, to send only what changed
    fn bare(&self) -> List {
        List { members: Vec::new(), songs: Vec::new(), ..self.clone() }
    }

    fn set_member(&mut self, id: &str, name: &str, gone: bool) -> Option<Member> {
        if let Some(m) = self.members.iter_mut().find(|m| m.id == id) {
            if m.gone == gone {
                return None;
            }
            (m.gone, m.at) = (gone, stamp(m.at));
            return Some(m.clone());
        }
        if gone || self.members.len() >= MAX_MEMBERS {
            return None;
        }
        self.members.push(Member { id: id.into(), name: tidy_name(name), at: now_ms(), gone });
        self.members.last().cloned()
    }

    fn add(&mut self, song: SongItem, by: &str, auto: bool) -> Option<Entry> {
        if let Some(e) = self.songs.iter_mut().find(|e| e.song.id == song.id) {
            if !e.gone {
                return None;
            }
            let at = stamp(e.at);
            *e = Entry { song, by: by.into(), auto, added: at, at, gone: false };
            return Some(e.clone());
        }
        if self.songs.len() >= MAX_SONGS {
            return None;
        }
        // one after another, so an album keeps its order
        let at = stamp(self.songs.iter().map(|e| e.added).max().unwrap_or(0));
        self.songs.push(Entry { song, by: by.into(), auto, added: at, at, gone: false });
        self.songs.last().cloned()
    }

    fn remove(&mut self, song_id: &str) -> Option<Entry> {
        let e = self.songs.iter_mut().find(|e| e.song.id == song_id && !e.gone)?;
        (e.gone, e.at) = (true, stamp(e.at));
        Some(e.clone())
    }

    // what came from someone else, without anything this app wouldn't have made itself
    fn clean(mut self) -> Option<List> {
        if self.id.len() != 36 || !self.id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return None;
        }
        let latest = now_ms() + DAY_MS;
        let on_time = |at: i64| (0..=latest).contains(&at);
        if !on_time(self.named_at) || !on_time(self.auto_at) {
            return None;
        }
        self.name = tidy_list_name(&self.name);
        self.members.truncate(MAX_MEMBERS);
        self.members.retain_mut(|m| match tidy_id(&m.id) {
            Some(id) => {
                (m.id, m.name) = (id, tidy_name(&m.name));
                on_time(m.at)
            }
            None => false,
        });
        self.songs.truncate(MAX_SONGS);
        self.songs = self
            .songs
            .into_iter()
            .filter(|e| on_time(e.at) && on_time(e.added))
            .filter_map(|e| Some(Entry { song: trusted(e.song)?, by: tidy_id(&e.by).unwrap_or_default(), ..e }))
            .collect();
        Some(self)
    }

    /// Takes in another copy, or a part of one, and gives back what was new in it.
    fn merge(&mut self, theirs: List) -> Option<List> {
        let mut changed = false;
        if (theirs.named_at, &theirs.name) > (self.named_at, &self.name) {
            (self.named_at, self.name, changed) = (theirs.named_at, theirs.name, true);
        }
        if (theirs.auto_at, theirs.auto) > (self.auto_at, self.auto) {
            (self.auto_at, self.auto, changed) = (theirs.auto_at, theirs.auto, true);
        }
        let mut news = self.bare();
        for m in theirs.members {
            match self.members.iter().position(|mine| mine.id == m.id) {
                Some(i) if (m.at, m.gone) <= (self.members[i].at, self.members[i].gone) => continue,
                Some(i) => self.members[i] = m.clone(),
                None if self.members.len() < MAX_MEMBERS => self.members.push(m.clone()),
                None => continue,
            }
            news.members.push(m);
        }
        let mut places: HashMap<String, usize> = self.songs.iter().enumerate().map(|(i, e)| (e.song.id.clone(), i)).collect();
        for e in theirs.songs {
            match places.get(&e.song.id).map(|i| (*i, &self.songs[*i])) {
                Some((_, mine)) if (e.at, e.gone, &e.by) <= (mine.at, mine.gone, &mine.by) => continue,
                Some((i, _)) => self.songs[i] = e.clone(),
                None if self.songs.len() < MAX_SONGS => {
                    places.insert(e.song.id.clone(), self.songs.len());
                    self.songs.push(e.clone());
                }
                None => continue,
            }
            news.songs.push(e);
        }
        (changed || !news.members.is_empty() || !news.songs.is_empty()).then_some(news)
    }
}

fn tidy_list_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
    let name = name.trim();
    if name.is_empty() { "Playlist".into() } else { name.into() }
}

// ---- the automatic mode

fn lead_artist(song: &SongItem) -> String {
    song.artists.first().map(|a| a.name.to_lowercase()).unwrap_or_default()
}

// the same song under another id, a live take or a video of it
fn same_song_key(song: &SongItem) -> (String, String) {
    let title = song.title.to_lowercase();
    let title = title.split(['(', '[', '|']).next().unwrap_or_default().trim().to_string();
    (title, lead_artist(song))
}

// the newest song and a few more, from as many members and artists as there are, so everybody's taste counts
fn seeds(list: &List) -> Vec<String> {
    let mut pool: Vec<&Entry> = list.live().filter(|e| !e.auto).collect();
    if pool.is_empty() {
        pool = list.live().collect();
    }
    let now = now_ms();
    pool.sort_by_cached_key(|e| {
        let mut hash = DefaultHasher::new();
        (now, &e.song.id).hash(&mut hash);
        hash.finish()
    });
    let Some(newest) = pool.iter().enumerate().max_by_key(|(_, e)| e.added).map(|(i, _)| i) else { return Vec::new() };
    let mut picked = vec![pool.remove(newest)];
    while picked.len() < PICK_SEEDS && !pool.is_empty() {
        let heard = |e: &Entry| (picked.iter().filter(|p| lead_artist(&p.song) == lead_artist(&e.song)).count(), picked.iter().filter(|p| p.by == e.by).count());
        let Some(next) = pool.iter().enumerate().min_by_key(|(_, e)| heard(e)).map(|(i, _)| i) else { break };
        picked.push(pool.remove(next));
    }
    picked.into_iter().map(|e| e.song.id.clone()).collect()
}

// what the songs' radios agree on, leaning to artists the list doesn't have yet, and never something that's there or that someone took out
fn choose(list: &List, radios: Vec<Vec<SongItem>>, count: usize) -> Vec<SongItem> {
    let known: HashSet<&str> = list.songs.iter().map(|e| e.song.id.as_str()).collect();
    let mut keys: HashSet<(String, String)> = list.songs.iter().map(|e| same_song_key(&e.song)).collect();
    let mut artists: HashMap<String, usize> = HashMap::new();
    for e in list.live() {
        *artists.entry(lead_artist(&e.song)).or_default() += 1;
    }
    let mut scores: HashMap<String, (f32, SongItem)> = HashMap::new();
    for radio in radios {
        for (rank, song) in radio.into_iter().filter_map(trusted).enumerate() {
            let odd_length = song.duration.is_some_and(|d| !(45..=900).contains(&d));
            if odd_length || known.contains(song.id.as_str()) {
                continue;
            }
            let heard = artists.get(&lead_artist(&song)).copied().unwrap_or(0) as f32;
            let score = 1.0 / (8.0 + rank as f32) / (1.0 + heard * 0.5);
            scores.entry(song.id.clone()).or_insert((0.0, song)).0 += score;
        }
    }
    let mut best: Vec<(f32, SongItem)> = scores.into_values().collect();
    best.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let mut turn = HashSet::new();
    let mut picked = Vec::new();
    for (_, song) in best {
        if picked.len() == count {
            break;
        }
        if turn.insert(lead_artist(&song)) && keys.insert(same_song_key(&song)) {
            picked.push(song);
        }
    }
    picked
}

// ---- what's kept on disk, and only here

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Friend {
    id: String,
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Stand {
    Offered,
    Joined,
    Left,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Mine {
    list: List,
    /// the playlist in this computer's library that shows it
    local: String,
    stand: Stand,
    /// who offered it
    from: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    key: Vec<u8>,
    off: bool,
    friends: Vec<Friend>,
    lists: Vec<Mine>,
}

impl Book {
    fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read(path) else { return Self::default() };
        serde_json::from_slice(&raw).unwrap_or_else(|e| {
            // the friends in it could still be rescued by hand, so it isn't written over
            eprintln!("the friends file can't be read: {e}");
            let _ = std::fs::rename(path, path.with_extension("json.unreadable"));
            Self::default()
        })
    }

    fn save(&self, path: &Path) {
        let Ok(raw) = serde_json::to_vec(self) else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let fresh = path.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&fresh, &raw).and_then(|_| std::fs::rename(&fresh, path)) {
            eprintln!("couldn't save the friends: {e}");
        }
    }
}

// ---- the app's side

#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub online: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SharedList {
    pub id: String,
    /// its playlist in the library, empty while it's only offered
    pub local: String,
    pub name: String,
    pub auto: bool,
    /// everyone else in it
    pub members: Vec<Person>,
    /// who put each song there, none for what the automatic mode added
    pub by: HashMap<String, Option<String>>,
}

/// Friends and shared playlists as they are right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub on: bool,
    pub friends: Vec<Person>,
    pub lists: Vec<SharedList>,
    /// playlists friends want to share, with who offers each
    pub offers: Vec<(SharedList, String)>,
}

impl View {
    pub fn list_of(&self, playlist_id: &str) -> Option<&SharedList> {
        self.lists.iter().find(|l| l.local == playlist_id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// a friend asks you into their room
    Invited { name: String, code: String },
    /// a friend wants to share a playlist
    Offered { list: String, name: String, from: String },
    /// someone else's songs landed in a shared playlist
    Added { by: String, title: String, count: usize, list: String },
    /// the automatic mode found songs, none when it came back empty
    Picked { count: usize, list: String },
    /// a playlist in the library isn't what it was
    Library,
}

enum Order {
    Met(Vec<(String, String)>),
    Forget(String),
    Invite { id: String, code: String },
    Receive(bool),
    Share { playlist: String, name: String, with: Vec<String> },
    Answer { list: String, yes: bool },
    Auto { list: String, on: bool },
    Pick(String),
}

/// The app's hold on its friends. The work happens in `Hub::run`.
pub struct Friends {
    orders: UnboundedSender<Order>,
    news: mpsc::Receiver<News>,
    shown: Arc<Mutex<Arc<View>>>,
    me: Option<Identity>,
}

impl Friends {
    /// Opens the friends kept in this folder. Nothing connects until the hub runs.
    pub fn open(dir: &Path, name: &str, wake: Arc<dyn Fn() + Send + Sync>) -> (Self, Hub) {
        let path = dir.join(FILE);
        let mut book = Book::load(&path);
        let me = match <[u8; 32]>::try_from(book.key.as_slice()) {
            Ok(key) => Some(Identity(SecretKey::from_bytes(&key))),
            Err(_) => Identity::new().ok(),
        };
        if let Some(me) = &me {
            book.key = me.0.to_bytes().to_vec();
        }
        let (orders, incoming) = unbounded_channel();
        let (tx, news) = mpsc::channel();
        let shown = Arc::new(Mutex::new(Arc::new(View::default())));
        let (inside, happened) = unbounded_channel();
        let hub = Hub {
            path,
            book,
            me: me.clone(),
            name: tidy_name(name),
            orders: Some(incoming),
            happened: Some(happened),
            inside,
            tx,
            wake,
            shown: shown.clone(),
            lines: Vec::new(),
            known: Arc::default(),
            called: HashMap::new(),
            to_pick: HashMap::new(),
            line_count: Arc::default(),
            endpoint: None,
        };
        hub.show();
        (Self { orders, news, shown, me }, hub)
    }

    pub fn me(&self) -> Option<Identity> {
        self.me.clone()
    }

    pub fn news(&self) -> Option<News> {
        self.news.try_recv().ok()
    }

    pub fn view(&self) -> Arc<View> {
        self.shown.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    /// People from a room, by id and name, kept as friends.
    pub fn met(&self, people: Vec<(String, String)>) {
        self.order(Order::Met(people));
    }

    pub fn forget(&self, id: &str) {
        self.order(Order::Forget(id.into()));
    }

    pub fn invite(&self, id: &str, code: &str) {
        self.order(Order::Invite { id: id.into(), code: code.into() });
    }

    /// Whether friends can reach this computer at all.
    pub fn receive(&self, on: bool) {
        self.order(Order::Receive(on));
    }

    /// Shares a playlist with more friends, making it when the library doesn't have it.
    pub fn share(&self, playlist: &str, name: &str, with: Vec<String>) {
        self.order(Order::Share { playlist: playlist.into(), name: name.into(), with });
    }

    pub fn answer(&self, list: &str, yes: bool) {
        self.order(Order::Answer { list: list.into(), yes });
    }

    pub fn set_auto(&self, list: &str, on: bool) {
        self.order(Order::Auto { list: list.into(), on });
    }

    /// Adds a few songs like the ones in the list.
    pub fn pick(&self, list: &str) {
        self.order(Order::Pick(list.into()));
    }
}

// ---- the side that talks to the others

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Word {
    Hello { name: String },
    Invite { code: String },
    List(List),
}

type Mail = Arc<Vec<u8>>;

struct Line {
    no: u64,
    peer: String,
    mail: UnboundedSender<Mail>,
}

enum Inside {
    Came { no: u64, peer: String, name: String, mail: UnboundedSender<Mail> },
    Heard { peer: String, word: Word },
    Gone { no: u64, peer: String },
    LookAround,
    PickNow { list: String, count: usize },
    Picked { list: String, count: usize, radios: Vec<Vec<SongItem>> },
}

pub struct Hub {
    path: PathBuf,
    book: Book,
    me: Option<Identity>,
    name: String,
    orders: Option<UnboundedReceiver<Order>>,
    happened: Option<UnboundedReceiver<Inside>>,
    inside: UnboundedSender<Inside>,
    tx: mpsc::Sender<News>,
    wake: Arc<dyn Fn() + Send + Sync>,
    shown: Arc<Mutex<Arc<View>>>,
    // both sides may call at once, and then a friend has two lines and the first one is used
    lines: Vec<Line>,
    // who may call, everyone else is hung up on
    known: Arc<RwLock<HashSet<String>>>,
    called: HashMap<String, Instant>,
    // how many similar songs each list is waiting for
    to_pick: HashMap<String, usize>,
    line_count: Arc<AtomicU64>,
    endpoint: Option<Endpoint>,
}

impl Hub {
    pub async fn run(mut self, library: Arc<Library>, innertube: Arc<InnerTube>) {
        let (Some(mut orders), Some(mut happened), Some(me)) = (self.orders.take(), self.happened.take(), self.me.clone()) else { return };
        let (tell, mut changes) = unbounded_channel();
        library.tell_changes(tell);
        // anything that landed right before the app closed and didn't make it into the library
        for mine in self.book.lists.iter().filter(|m| m.stand == Stand::Joined) {
            catch_up(&library, mine).await;
        }
        self.settle(&me).await;
        let mut around = tokio::time::interval(LOOK_AROUND);
        loop {
            tokio::select! {
                order = orders.recv() => match order {
                    Some(order) => self.take_order(order, &me, &library, &innertube).await,
                    None => break,
                },
                Some(change) = changes.recv() => self.take_change(change, &me).await,
                Some(what) = happened.recv() => self.take_inside(what, &me, &library, &innertube).await,
                _ = around.tick() => self.call_everyone(),
            }
        }
        if let Some(endpoint) = self.endpoint.take() {
            let _ = timeout(Duration::from_secs(1), endpoint.close()).await;
        }
    }

    fn say(&self, news: News) {
        let _ = self.tx.send(news);
        (self.wake)();
    }

    fn is_friend(&self, id: &str) -> bool {
        self.book.friends.iter().any(|f| f.id == id)
    }

    fn online(&self, id: &str) -> bool {
        self.lines.iter().any(|l| l.peer == id)
    }

    fn joined(&mut self, list: &str) -> Option<&mut Mine> {
        self.book.lists.iter_mut().find(|m| m.list.id == list && m.stand == Stand::Joined)
    }

    // the name a friend goes by now, or the one the list has for someone who isn't a friend
    fn name_of(&self, id: &str, list: &List) -> String {
        let friend = self.book.friends.iter().find(|f| f.id == id).map(|f| f.name.clone());
        friend.or_else(|| list.members.iter().find(|m| m.id == id).map(|m| m.name.clone())).unwrap_or_default()
    }

    fn show(&self) {
        let me = self.me.as_ref().map(Identity::id).unwrap_or_default();
        let list = |m: &Mine| SharedList {
            id: m.list.id.clone(),
            local: m.local.clone(),
            name: m.list.name.clone(),
            auto: m.list.auto,
            members: m
                .list
                .members
                .iter()
                .filter(|p| !p.gone && p.id != me)
                .map(|p| Person { id: p.id.clone(), name: self.name_of(&p.id, &m.list), online: self.online(&p.id) })
                .collect(),
            by: m.list.live().map(|e| (e.song.id.clone(), (!e.auto).then(|| if e.by == me { self.name.clone() } else { self.name_of(&e.by, &m.list) }))).collect(),
        };
        let view = View {
            on: !self.book.off,
            friends: self.book.friends.iter().map(|f| Person { id: f.id.clone(), name: f.name.clone(), online: self.online(&f.id) }).collect(),
            lists: self.book.lists.iter().filter(|m| m.stand == Stand::Joined).map(list).collect(),
            offers: self.book.lists.iter().filter(|m| m.stand == Stand::Offered).map(|m| (list(m), self.name_of(&m.from, &m.list))).collect(),
        };
        *self.shown.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(view);
        (self.wake)();
    }

    fn peers(&self, me: &Identity) -> HashSet<String> {
        let me = me.id();
        let members = self.book.lists.iter().filter(|m| m.stand == Stand::Joined).flat_map(|m| &m.list.members).filter(|p| !p.gone).map(|p| &p.id);
        self.book.friends.iter().map(|f| &f.id).chain(members).filter(|id| **id != me).cloned().collect()
    }

    // saves, shows, and goes online or offline to match what there is now
    async fn settle(&mut self, me: &Identity) {
        let peers = self.peers(me);
        // someone who never shared anything leaves no file behind
        if self.path.exists() || !peers.is_empty() || self.book.off {
            self.book.save(&self.path);
        }
        self.lines.retain(|l| peers.contains(&l.peer) && !self.book.off);
        let wanted = !self.book.off && !peers.is_empty();
        *self.known.write().unwrap_or_else(|e| e.into_inner()) = peers;
        if !wanted {
            if let Some(endpoint) = self.endpoint.take() {
                self.called.clear();
                tokio::spawn(async move { timeout(Duration::from_secs(2), endpoint.close()).await });
            }
        } else if self.endpoint.is_none() {
            match endpoint(Some(me.0.clone()), ALPN).await {
                Ok(e) => {
                    self.answer_calls(e.clone());
                    self.endpoint = Some(e);
                }
                Err(e) => eprintln!("friends can't connect: {e}"),
            }
        }
        self.call_everyone();
        self.show();
    }

    fn answer_calls(&self, endpoint: Endpoint) {
        let (known, inside, name, count) = (self.known.clone(), self.inside.clone(), self.name.clone(), self.line_count.clone());
        let knocking = Arc::new(tokio::sync::Semaphore::new(MAX_KNOCKING));
        tokio::spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                let Ok(turn) = knocking.clone().try_acquire_owned() else {
                    incoming.refuse();
                    continue;
                };
                let (known, inside, name, no) = (known.clone(), inside.clone(), name.clone(), count.fetch_add(1, Ordering::Relaxed));
                tokio::spawn(async move {
                    let Ok(Ok(connection)) = timeout(HELLO_WAIT, incoming).await else { return };
                    drop(turn);
                    if known.read().unwrap_or_else(|e| e.into_inner()).contains(&connection.remote_id().to_string()) {
                        talk(&connection, false, no, name, inside).await;
                    }
                    connection.close(0u32.into(), b"bye");
                });
            }
        });
    }

    fn call_everyone(&mut self) {
        let Some(endpoint) = self.endpoint.clone() else { return };
        let known = self.known.read().unwrap_or_else(|e| e.into_inner()).clone();
        for peer in known {
            let lately = self.called.get(&peer).is_some_and(|at| at.elapsed() < CALL_AGAIN);
            let Ok(id) = peer.parse::<EndpointId>() else { continue };
            if lately || self.online(&peer) {
                continue;
            }
            self.called.insert(peer, Instant::now());
            let (endpoint, inside, name, no) = (endpoint.clone(), self.inside.clone(), self.name.clone(), self.line_count.fetch_add(1, Ordering::Relaxed));
            tokio::spawn(async move {
                let _ = timeout(CONNECT_WAIT, endpoint.online()).await;
                if let Ok(Ok(connection)) = timeout(CONNECT_WAIT, endpoint.connect(id, ALPN)).await {
                    talk(&connection, true, no, name, inside).await;
                    connection.close(0u32.into(), b"bye");
                }
            });
        }
    }

    fn send(&self, peer: &str, word: &Word) -> bool {
        let Some(line) = self.lines.iter().find(|l| l.peer == peer) else { return false };
        match serde_json::to_vec(word) {
            Ok(body) if body.len() <= MAX_WORD => line.mail.send(Arc::new(body)).is_ok(),
            _ => false,
        }
    }

    // passes a change on to every member who's here. someone it brings into the list gets all of it
    fn spread(&self, list: &List, change: &List, except: &str) {
        for m in list.members.iter().filter(|m| m.id != except && (!m.gone || change.members.contains(m))) {
            let whole = change.members.iter().any(|c| c.id == m.id && !c.gone);
            self.send(&m.id, &Word::List(if whole { list.clone() } else { change.clone() }));
        }
    }

    async fn take_order(&mut self, order: Order, me: &Identity, library: &Library, innertube: &Arc<InnerTube>) {
        match order {
            Order::Met(people) => {
                let mine = me.id();
                let mut changed = false;
                for (id, name) in people {
                    let Some(id) = tidy_id(&id).filter(|id| *id != mine) else { continue };
                    let name = tidy_name(&name);
                    match self.book.friends.iter().position(|f| f.id == id) {
                        Some(i) if self.book.friends[i].name == name => continue,
                        Some(i) => self.book.friends[i].name = name,
                        None if self.book.friends.len() < MAX_FRIENDS => {
                            self.called.remove(&id);
                            self.book.friends.push(Friend { id, name });
                        }
                        None => continue,
                    }
                    changed = true;
                }
                if !changed {
                    return;
                }
            }
            Order::Forget(id) => self.book.friends.retain(|f| f.id != id),
            Order::Invite { id, code } => {
                self.send(&id, &Word::Invite { code });
                return;
            }
            Order::Receive(on) => self.book.off = !on,
            Order::Share { playlist, name, with } => self.share(playlist, name, with, me, library).await,
            Order::Answer { list, yes } => self.answer(&list, yes, me, library).await,
            Order::Auto { list, on } => {
                let Some(mine) = self.joined(&list) else { return };
                if mine.list.auto == on {
                    return;
                }
                (mine.list.auto, mine.list.auto_at) = (on, stamp(mine.list.auto_at));
                let (list, change) = (mine.list.clone(), mine.list.bare());
                self.spread(&list, &change, "");
                if on {
                    self.look_for_more(&list, PICKS, innertube);
                }
            }
            Order::Pick(list) => {
                if let Some(list) = self.joined(&list).map(|m| m.list.clone()) {
                    self.look_for_more(&list, PICKS, innertube);
                }
                return;
            }
        }
        self.settle(me).await;
    }

    async fn share(&mut self, playlist: String, name: String, with: Vec<String>, me: &Identity, library: &Library) {
        if !self.book.lists.iter().any(|m| m.local == playlist && m.stand == Stand::Joined) {
            if self.book.lists.len() >= MAX_LISTS {
                return;
            }
            let songs = library.playlist_songs(&playlist).await;
            let name = tidy_list_name(songs.as_ref().map_or(&name, |s| &s.0));
            let mut list = List { id: new_playlist_id(), name, named_at: now_ms(), auto: false, auto_at: 0, members: Vec::new(), songs: Vec::new() };
            let mine = me.id();
            list.set_member(&mine, &self.name, false);
            for song in songs.map(|s| s.3).unwrap_or_default().into_iter().filter_map(trusted) {
                list.add(song, &mine, false);
            }
            library.mirror_shared(&playlist, &list.name, Vec::new(), &[]).await;
            self.book.lists.push(Mine { list, local: playlist.clone(), stand: Stand::Joined, from: String::new() });
            self.say(News::Library);
        }
        let with: Vec<Friend> = self.book.friends.iter().filter(|f| with.contains(&f.id)).cloned().collect();
        let Some(mine) = self.book.lists.iter_mut().find(|m| m.local == playlist && m.stand == Stand::Joined) else { return };
        let mut change = mine.list.bare();
        change.members = with.iter().filter_map(|f| mine.list.set_member(&f.id, &f.name, false)).collect();
        let list = mine.list.clone();
        self.spread(&list, &change, "");
    }

    async fn answer(&mut self, id: &str, yes: bool, me: &Identity, library: &Library) {
        let Some(i) = self.book.lists.iter().position(|m| m.list.id == id && m.stand == Stand::Offered) else { return };
        if !yes {
            return self.leave(i, me);
        }
        let mine = &mut self.book.lists[i];
        (mine.stand, mine.local) = (Stand::Joined, new_playlist_id());
        catch_up(library, mine).await;
        self.say(News::Library);
    }

    // the list stays in the book without its songs, to tell the members who weren't here and not to be offered again
    fn leave(&mut self, i: usize, me: &Identity) {
        let mine = &mut self.book.lists[i];
        mine.stand = Stand::Left;
        let mut change = mine.list.bare();
        change.members = mine.list.set_member(&me.id(), "", true).into_iter().collect();
        mine.list.songs.clear();
        let list = mine.list.clone();
        self.spread(&list, &change, "");
    }

    // a playlist changed on this computer, and if it's a shared one the others hear of it
    async fn take_change(&mut self, change: PlaylistChange, me: &Identity) {
        let id = match &change {
            PlaylistChange::Added { id, .. } | PlaylistChange::Removed { id, .. } | PlaylistChange::Renamed { id, .. } | PlaylistChange::Deleted(id) => id.clone(),
        };
        let Some(i) = self.book.lists.iter().position(|m| m.local == id && m.stand == Stand::Joined) else { return };
        let mine = &mut self.book.lists[i];
        let mut news = mine.list.bare();
        match change {
            PlaylistChange::Added { songs, .. } => {
                news.songs = songs.into_iter().filter_map(trusted).filter_map(|s| mine.list.add(s, &me.id(), false)).collect();
                if news.songs.is_empty() {
                    return;
                }
                if mine.list.auto {
                    let (list, inside) = (mine.list.id.clone(), self.inside.clone());
                    let waiting = self.to_pick.entry(list.clone()).or_insert(0);
                    *waiting += news.songs.len();
                    if *waiting == news.songs.len() {
                        tokio::spawn(async move {
                            tokio::time::sleep(PICK_AFTER).await;
                            let _ = inside.send(Inside::PickNow { list, count: 0 });
                        });
                    }
                }
            }
            PlaylistChange::Removed { song_id, .. } => {
                news.songs = mine.list.remove(&song_id).into_iter().collect();
                if news.songs.is_empty() {
                    return;
                }
            }
            PlaylistChange::Renamed { name, .. } => {
                let name = tidy_list_name(&name);
                if name == mine.list.name {
                    return;
                }
                (mine.list.name, mine.list.named_at) = (name, stamp(mine.list.named_at));
                news = mine.list.bare();
            }
            PlaylistChange::Deleted(_) => {
                self.leave(i, me);
                return self.settle(me).await;
            }
        }
        let list = mine.list.clone();
        self.spread(&list, &news, "");
        self.settle(me).await;
    }

    async fn take_inside(&mut self, what: Inside, me: &Identity, library: &Library, innertube: &Arc<InnerTube>) {
        match what {
            Inside::Came { no, peer, name, mail } => {
                self.lines.push(Line { no, peer: peer.clone(), mail });
                if let Some(f) = self.book.friends.iter_mut().find(|f| f.id == peer) {
                    f.name = name;
                }
                for mine in self.book.lists.iter().filter(|m| m.stand != Stand::Offered && m.list.has(&peer)) {
                    self.send(&peer, &Word::List(mine.list.clone()));
                }
                self.settle(me).await;
            }
            Inside::Gone { no, peer } => {
                self.lines.retain(|l| l.no != no);
                if !self.online(&peer) {
                    // one try soon in case it was only the network, and after that they call when they're back
                    self.called.remove(&peer);
                    let inside = self.inside.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(AFTER_A_DROP).await;
                        let _ = inside.send(Inside::LookAround);
                    });
                }
                self.show();
            }
            Inside::LookAround => self.call_everyone(),
            Inside::Heard { peer, word } => match word {
                Word::Hello { .. } => {}
                Word::Invite { code } => {
                    let from = self.book.friends.iter().find(|f| f.id == peer).map(|f| f.name.clone());
                    if let (Some(name), Some(code)) = (from, tidy_code(&code)) {
                        self.say(News::Invited { name, code });
                    }
                }
                Word::List(list) => {
                    if let Some(list) = list.clean() {
                        self.take_list(peer, list, me, library).await;
                    }
                }
            },
            Inside::PickNow { list, count } => {
                let waited = self.to_pick.remove(&list).unwrap_or(0).div_ceil(2);
                if let Some(list) = self.joined(&list).map(|m| m.list.clone()) {
                    self.look_for_more(&list, count.max(waited).min(PICKS), innertube);
                }
            }
            Inside::Picked { list, count, radios } => {
                let Some(mine) = self.joined(&list) else { return };
                let mut news = mine.list.bare();
                news.songs = choose(&mine.list, radios, count).into_iter().filter_map(|s| mine.list.add(s, &me.id(), true)).collect();
                let (list, local) = (mine.list.clone(), mine.local.clone());
                self.say(News::Picked { count: news.songs.len(), list: list.name.clone() });
                if news.songs.is_empty() {
                    return;
                }
                bring(library, &local, &list.name, &news).await;
                self.say(News::Library);
                self.spread(&list, &news, "");
                self.settle(me).await;
            }
        }
    }

    async fn take_list(&mut self, peer: String, theirs: List, me: &Identity, library: &Library) {
        let (mine_id, friend) = (me.id(), self.is_friend(&peer));
        let Some(i) = self.book.lists.iter().position(|m| m.list.id == theirs.id) else {
            if friend && theirs.has(&mine_id) && theirs.has(&peer) && self.book.lists.len() < MAX_LISTS {
                let (list, name, from) = (theirs.id.clone(), theirs.name.clone(), self.name_of(&peer, &theirs));
                self.book.lists.push(Mine { list: theirs, local: String::new(), stand: Stand::Offered, from: peer });
                self.say(News::Offered { list, name, from });
                self.settle(me).await;
            }
            return;
        };
        let stand = self.book.lists[i].stand;
        // only members have a say, and a friend can ask back in someone who left
        if !self.book.lists[i].list.has(&peer) && !(friend && theirs.has(&peer) && stand != Stand::Joined) {
            return;
        }
        let Some(news) = self.book.lists[i].list.merge(theirs) else { return };
        let list = self.book.lists[i].list.clone();
        match stand {
            Stand::Offered => {}
            Stand::Left if list.has(&mine_id) => {
                self.book.lists[i].stand = Stand::Offered;
                self.book.lists[i].from = peer.clone();
                self.say(News::Offered { list: list.id.clone(), name: list.name.clone(), from: self.name_of(&peer, &list) });
            }
            Stand::Left => self.book.lists[i].list.songs.clear(),
            Stand::Joined => {
                let local = self.book.lists[i].local.clone();
                bring(library, &local, &list.name, &news).await;
                self.say(News::Library);
                let added: Vec<&Entry> = news.live().filter(|e| e.by != mine_id).collect();
                if let Some(first) = added.first() {
                    self.say(News::Added { by: self.name_of(&first.by, &list), title: first.song.title.clone(), count: added.len(), list: list.name.clone() });
                }
                self.spread(&list, &news, &peer);
            }
        }
        self.settle(me).await;
    }

    // asks youtube for the radios of a few of the songs, one at a time
    fn look_for_more(&self, list: &List, count: usize, innertube: &Arc<InnerTube>) {
        let (id, seeds, innertube, inside) = (list.id.clone(), seeds(list), innertube.clone(), self.inside.clone());
        if seeds.is_empty() || count == 0 {
            return;
        }
        tokio::spawn(async move {
            let mut radios = Vec::new();
            for seed in seeds {
                if let Ok(next) = innertube.next(radio_of(&seed), None).await {
                    radios.push(next.items.into_iter().filter(|s| s.id != seed).collect());
                }
            }
            let _ = inside.send(Inside::Picked { list: id, count, radios });
        });
    }
}

fn radio_of(song_id: &str) -> WatchEndpoint {
    WatchEndpoint { video_id: Some(song_id.into()), playlist_id: Some(format!("RDAMVM{song_id}")), params: Some("wAEB".into()), index: None }
}

// the whole shared list into its playlist, oldest first
async fn catch_up(library: &Library, mine: &Mine) {
    bring(library, &mine.local, &mine.list.name, &mine.list).await;
}

async fn bring(library: &Library, local: &str, name: &str, change: &List) {
    let mut live: Vec<&Entry> = change.live().collect();
    live.sort_by_key(|e| e.added);
    let gone: Vec<String> = change.songs.iter().filter(|e| e.gone).map(|e| e.song.id.clone()).collect();
    library.mirror_shared(local, name, live.into_iter().map(|e| e.song.clone()).collect(), &gone).await;
}

// the next thing said that this version understands
async fn hear(from: &mut RecvStream) -> Option<Word> {
    loop {
        let said: serde_json::Value = read(from, MAX_WORD).await.ok()?;
        if let Ok(word) = serde_json::from_value(said) {
            return Some(word);
        }
    }
}

// one line with a friend, from hello until either side hangs up. the connection itself proves who they are
async fn talk(connection: &Connection, called: bool, no: u64, name: String, inside: UnboundedSender<Inside>) {
    let opened = async {
        if called { connection.open_bi().await } else { connection.accept_bi().await }
    };
    let Ok(Ok((mut send, mut recv))) = timeout(HELLO_WAIT, opened).await else { return };
    if write(&mut send, &Word::Hello { name }).await.is_err() {
        return;
    }
    let Ok(Some(Word::Hello { name })) = timeout(HELLO_WAIT, hear(&mut recv)).await else { return };
    let peer = connection.remote_id().to_string();
    let (mail, mut letters) = unbounded_channel::<Mail>();
    if inside.send(Inside::Came { no, peer: peer.clone(), name: tidy_name(&name), mail }).is_err() {
        return;
    }
    let reading = async {
        while let Some(word) = hear(&mut recv).await {
            if inside.send(Inside::Heard { peer: peer.clone(), word }).is_err() {
                break;
            }
        }
    };
    let writing = async {
        while let Some(letter) = letters.recv().await {
            if write_raw(&mut send, &letter).await.is_err() {
                break;
            }
        }
        // hung up on from here, and what was written last still has to get there
        let _ = send.finish();
        let _ = timeout(Duration::from_secs(2), send.stopped()).await;
    };
    tokio::select! { _ = reading => {}, _ = writing => {} }
    let _ = inside.send(Inside::Gone { no, peer });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::models::ArtistRef;

    fn song(id: &str, artist: &str) -> SongItem {
        SongItem {
            id: format!("{:_<11}", id.replace(' ', "-")),
            title: id.into(),
            artists: vec![ArtistRef { name: artist.into(), id: None }],
            album: None,
            duration: Some(200),
            thumbnail: "https://i.ytimg.com/a.jpg".into(),
            explicit: false,
            music_video_type: None,
            source: None,
        }
    }

    fn list() -> List {
        List { id: new_playlist_id(), name: "Nuestra".into(), named_at: 1, auto: false, auto_at: 0, members: Vec::new(), songs: Vec::new() }
    }

    fn ids(list: &List) -> Vec<String> {
        let mut ids: Vec<String> = list.live().map(|e| e.song.id.clone()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn a_proof_only_works_for_its_own_line() {
        let key = |n: u8| SecretKey::from_bytes(&[n; 32]).public();
        let me = Identity::new().unwrap();
        let proof = me.prove(false, key(1), key(2));
        assert_eq!(proof.check(false, key(1), key(2)), Some(me.id()));
        assert_eq!(proof.check(false, key(1), key(3)), None);
        assert_eq!(proof.check(false, key(3), key(2)), None);
        assert_eq!(proof.check(true, key(1), key(2)), None);
        let stolen = Proof { id: Identity::new().unwrap().id(), ..proof };
        assert_eq!(stolen.check(false, key(1), key(2)), None);
    }

    #[test]
    fn copies_end_up_the_same_whichever_way_they_meet() {
        let mut ana = list();
        ana.add(song("one", "A"), "ana", false);
        ana.add(song("two", "A"), "ana", false);
        let mut joa = ana.clone();
        let mut leo = ana.clone();
        ana.remove(&song("one", "").id);
        joa.add(song("three", "B"), "joa", false);
        leo.add(song("four", "C"), "leo", false);
        (leo.name, leo.named_at) = ("Otra".into(), stamp(leo.named_at));
        let (mut x, mut y) = (ana.clone(), leo.clone());
        x.merge(joa.clone());
        x.merge(leo.clone());
        y.merge(joa.clone());
        y.merge(ana.clone());
        assert_eq!(ids(&x), ids(&y));
        assert_eq!(ids(&x).len(), 3);
        assert_eq!((x.name.as_str(), y.name.as_str()), ("Otra", "Otra"));
        // nothing new the second time, or two copies would talk forever
        assert_eq!(x.merge(y.clone()), None);
        assert_eq!(y.merge(x), None);
    }

    #[test]
    fn a_removed_song_stays_out_until_someone_adds_it_again() {
        let mut ana = list();
        ana.add(song("one", "A"), "ana", false);
        let old = ana.clone();
        ana.remove(&song("one", "").id);
        assert_eq!(ana.merge(old), None);
        assert!(ids(&ana).is_empty());
        assert!(ana.add(song("one", "A"), "joa", false).is_some());
        assert_eq!(ids(&ana).len(), 1);
    }

    #[test]
    fn what_a_stranger_could_slip_in_is_left_out() {
        let mut theirs = list();
        theirs.add(song("good", "A"), "x", false);
        theirs.songs.push(Entry { song: SongItem { id: "C:/secret.mp3".into(), ..song("x", "A") }, by: "x".into(), auto: false, added: 1, at: 1, gone: false });
        theirs.songs.push(Entry { song: song("future", "A"), by: "x".into(), auto: false, added: 1, at: i64::MAX, gone: false });
        theirs.members.push(Member { id: "nobody".into(), name: "Eve".into(), at: 1, gone: false });
        let clean = theirs.clone().clean().unwrap();
        assert_eq!((clean.songs.len(), clean.members.len()), (1, 0));
        assert!(List { id: "../../x".into(), ..theirs }.clean().is_none());
    }

    #[test]
    fn picks_agree_with_everyone_and_bring_someone_new() {
        let mut mine = list();
        mine.add(song("ghost", "Miku"), "gena", false);
        mine.add(song("teto song", "Teto"), "leo", false);
        mine.add(song("out", "Gumi"), "leo", false);
        mine.remove(&song("out", "").id);
        let radios = vec![
            vec![song("more miku", "Miku"), song("neru", "Neru"), song("out", "Gumi"), song("solo", "Rin")],
            vec![song("more teto", "Teto"), song("neru", "Neru"), song("neru two", "Neru"), song("ghost", "Miku")],
        ];
        let picked: Vec<String> = choose(&mine, radios, 3).into_iter().map(|s| s.title).collect();
        assert_eq!(picked[0], "neru");
        assert!(!picked.contains(&"neru two".to_string()) && !picked.contains(&"out".to_string()) && !picked.contains(&"ghost".to_string()));
        assert_eq!(picked.len(), 3);
        let seeds = seeds(&mine);
        assert_eq!(seeds.len(), 2);
    }

    // asks youtube for real: cargo test friends::tests::live -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn live_picks_fit_the_list() {
        let yt = InnerTube::new();
        let mut mine = list();
        for (q, who) in [("Ghost Train Hatsune Miku", "gena"), ("Kasane Teto Mesmerizer", "leo")] {
            let song = yt.search_songs(q).await.unwrap().items.into_iter().find_map(|i| match i {
                crate::youtube::models::YTItem::Song(s) => Some(s),
                _ => None,
            });
            let song = song.unwrap();
            println!("in the list: {} by {}", song.title, lead_artist(&song));
            mine.add(song, who, false);
        }
        let mut radios = Vec::new();
        for seed in seeds(&mine) {
            radios.push(yt.next(radio_of(&seed), None).await.unwrap().items);
        }
        let picked = choose(&mine, radios, PICKS);
        for s in &picked {
            println!("picked: {} by {}", s.title, s.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "));
        }
        assert_eq!(picked.len(), PICKS);
    }

    struct Home {
        friends: Friends,
        library: Arc<Library>,
        _task: tokio::task::JoinHandle<()>,
    }

    fn home(dir: &Path, name: &str) -> Home {
        let library = Library::open(dir.join("Library.json"));
        let (friends, hub) = Friends::open(dir, name, Arc::new(|| {}));
        let task = tokio::spawn(hub.run(library.clone(), InnerTube::new()));
        Home { friends, library, _task: task }
    }

    impl Home {
        async fn until(&self, what: &str, mut is: impl FnMut(&View) -> bool) {
            let until = Instant::now() + Duration::from_secs(60);
            while !is(&self.friends.view()) {
                assert!(Instant::now() < until, "never: {what}, {:?}", self.friends.view());
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        async fn hears(&self, what: &str, mut is: impl FnMut(&News) -> bool) -> News {
            let until = Instant::now() + Duration::from_secs(60);
            loop {
                match self.friends.news() {
                    Some(news) if is(&news) => return news,
                    Some(_) => {}
                    None => tokio::time::sleep(Duration::from_millis(20)).await,
                }
                assert!(Instant::now() < until, "never heard {what}");
            }
        }

        async fn has(&self, playlist: &str, want: &[&str]) {
            let until = Instant::now() + Duration::from_secs(60);
            loop {
                let got: Vec<String> = self.library.playlist_songs(playlist).await.map(|p| p.3).unwrap_or_default().into_iter().map(|s| s.title).collect();
                if got == want {
                    return;
                }
                assert!(Instant::now() < until, "has {got:?}, wanted {want:?}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    // three installations over the real network, so it's run by hand: cargo test friends -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn three_homes_keep_a_playlist_together() {
        let root = std::env::temp_dir().join(format!("mochy-friends-{}", new_playlist_id()));
        let dir = |n: &str| root.join(n);
        let (gena, joa) = (home(&dir("gena"), "Gena"), home(&dir("joa"), "Joa"));
        let id = |h: &Home| h.friends.me().unwrap().id();
        let (gena_id, joa_id) = (id(&gena), id(&joa));
        gena.friends.met(vec![(joa_id.clone(), "Joa".into())]);
        joa.friends.met(vec![(gena_id.clone(), "Gena".into())]);
        let t = Instant::now();
        gena.until("joa online", |v| v.friends.iter().any(|f| f.online)).await;
        joa.until("gena online", |v| v.friends.iter().any(|f| f.online)).await;
        println!("found each other in {:?}", t.elapsed());

        gena.friends.invite(&joa_id, "ABCDE-FGHJK");
        let news = joa.hears("the invitation", |n| matches!(n, News::Invited { .. })).await;
        assert_eq!(news, News::Invited { name: "Gena".into(), code: "ABCDE-FGHJK".into() });

        // a playlist that already had songs
        gena.library.create_playlist("mine".into(), "Vocaloid".into(), None, None).await;
        gena.library.add_all_to_playlist(vec![song("ghost", "Miku"), song("teto", "Teto")], "mine").await;
        gena.friends.share("mine", "", vec![joa_id.clone()]);
        let News::Offered { list, name, from } = joa.hears("the offer", |n| matches!(n, News::Offered { .. })).await else { panic!() };
        assert_eq!((name.as_str(), from.as_str()), ("Vocaloid", "Gena"));
        joa.friends.answer(&list, true);
        joa.until("joined", |v| v.lists.len() == 1).await;
        let at_joa = joa.friends.view().lists[0].local.clone();
        joa.has(&at_joa, &["ghost", "teto"]).await;

        // both ways, and removing too
        joa.library.add_all_to_playlist(vec![song("neru", "Neru")], &at_joa).await;
        gena.has("mine", &["ghost", "teto", "neru"]).await;
        assert_eq!(gena.friends.view().lists[0].by[&song("neru", "").id].as_deref(), Some("Joa"));
        gena.library.remove_from_playlist(&song("teto", "").id, "mine").await;
        joa.has(&at_joa, &["ghost", "neru"]).await;
        joa.library.edit_playlist(&at_joa, "Voca".into(), None).await;
        gena.until("the new name", |v| v.lists[0].name == "Voca").await;

        // joa closes the app, gena keeps adding, and joa has it all after opening again
        joa._task.abort();
        drop(joa);
        gena.until("joa gone", |v| v.friends.iter().all(|f| !f.online)).await;
        gena.library.add_all_to_playlist(vec![song("rin", "Rin")], "mine").await;
        let joa = home(&dir("joa"), "Joa");
        assert_eq!(id(&joa), joa_id);
        joa.has(&at_joa, &["ghost", "neru", "rin"]).await;
        println!("joa came back and caught up");

        // leo is gena's friend and not joa's, and still gets what joa adds
        let leo = home(&dir("leo"), "Leo");
        let leo_id = id(&leo);
        gena.friends.met(vec![(leo_id.clone(), "Leo".into())]);
        leo.friends.met(vec![(gena_id, "Gena".into())]);
        gena.until("leo online", |v| v.friends.iter().any(|f| f.id == leo_id && f.online)).await;
        gena.friends.share("mine", "", vec![leo_id.clone()]);
        leo.hears("the offer", |n| matches!(n, News::Offered { .. })).await;
        leo.friends.answer(&list, true);
        leo.until("joined", |v| v.lists.len() == 1).await;
        let at_leo = leo.friends.view().lists[0].local.clone();
        leo.has(&at_leo, &["ghost", "neru", "rin"]).await;
        joa.library.add_all_to_playlist(vec![song("luka", "Luka")], &at_joa).await;
        leo.has(&at_leo, &["ghost", "neru", "rin", "luka"]).await;
        joa.until("leo in the list", |v| v.lists[0].members.len() == 2).await;

        // leaving is only for whoever leaves
        joa.library.delete_playlist(&at_joa).await;
        gena.until("joa out", |v| v.lists[0].members.len() == 1).await;
        leo.until("joa out for leo", |v| v.lists[0].members.len() == 1).await;
        gena.has("mine", &["ghost", "neru", "rin", "luka"]).await;
        assert!(joa.friends.view().lists.is_empty());

        // and nobody gets in after being taken off
        gena.friends.receive(false);
        gena.until("off", |v| !v.on && v.friends.iter().all(|f| !f.online)).await;
        leo.until("gena offline", |v| v.friends.iter().all(|f| !f.online)).await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
