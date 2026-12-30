// a room where up to six computers hear the same songs at the same moment. whoever makes it leads: the others connect straight to that computer,
// measure how far apart the two clocks are, and are told which song is on and where it was at which instant. nobody needs an account or a server of ours

use crate::friends::{Identity, Proof};
use crate::youtube::models::SongItem;
use iroh::endpoint::{presets, Connection, RecvStream, SendStream};
use iroh::{Endpoint, EndpointId, SecretKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::timeout;

// the leader counts too
pub const MAX_PEOPLE: usize = 6;
// people waiting to be let in at once, so a stranger can't pile up connections
const MAX_KNOCKING: usize = 12;
const ALPN: &[u8] = b"mochy/together/1";
// letters nobody mixes up when a friend reads them aloud
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 10;
const CODE_ROUNDS: u32 = 100_000;
const MAX_NAME: usize = 24;
// a song list is a few hundred kb at most, and what a guest sends is much smaller
const MAX_FROM_HOST: usize = 2 * 1024 * 1024;
const MAX_FROM_GUEST: usize = 256 * 1024;
const MAX_ADDED: usize = 100;
const CONNECT_WAIT: Duration = Duration::from_secs(20);
const HELLO_WAIT: Duration = Duration::from_secs(10);
// the guests ping every second, so this much silence means the other side is gone
const SILENCE: Duration = Duration::from_secs(12);
const PING_EVERY: Duration = Duration::from_secs(1);
const FIRST_PINGS: usize = 6;
const FIRST_PING_EVERY: Duration = Duration::from_millis(120);
const KNOCKS: usize = 3;
const COME_BACK_FOR: Duration = Duration::from_secs(60);
const CLOCK_SAMPLES: usize = 15;

/// Where the leader's song is, as of the instant `at` on the leader's clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Now {
    /// the song in the list sent last, none when it's one only the leader's computer has
    pub index: Option<usize>,
    pub position: f64,
    pub at: i64,
    /// sound is really coming out, so not while paused or loading
    pub running: bool,
    pub tempo: f32,
    pub ratio: f32,
    pub crossfade: f32,
    pub repeat: bool,
}

impl Now {
    /// Where the song has got to at `clock`, also on the leader's clock.
    pub fn position_at(&self, clock: i64) -> f64 {
        // a start still to come hasn't moved the song yet
        let since = if self.running { (clock - self.at).max(0) as f64 / 1e6 } else { 0.0 };
        (self.position + since * (self.tempo * self.ratio) as f64).max(0.0)
    }
}

/// What a guest wants the leader's player to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Ask {
    Play(bool),
    Seek(f64),
    Next,
    Previous,
    Jump(String),
    Add(Vec<SongItem>),
}

/// What happened in the room since it was last looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// the room is up and friends can come in with its code
    Open,
    Joined { host: String },
    /// everyone in the room, the leader first, who each one is when their version says so, and whether guests may use the controls
    People { names: Vec<String>, ids: Vec<Option<String>>, shared: bool },
    Queue(Vec<SongItem>),
    Now(Now),
    Asked { by: String, ask: Ask },
    /// a guest has this song loaded and could start it
    Ready { seat: u64, song: String },
    Reconnecting,
    Over(String),
}

#[derive(Serialize, Deserialize)]
enum ToGuest {
    // gena.9 neither sends nor reads who someone is
    Welcome {
        host: String,
        #[serde(default)]
        friend: Option<Proof>,
    },
    Full,
    People {
        names: Vec<String>,
        #[serde(default)]
        ids: Vec<Option<String>>,
        shared: bool,
    },
    Queue(Vec<SongItem>),
    Now(Now),
    Pong { sent: i64, at: i64 },
    Over,
}

#[derive(Serialize, Deserialize)]
enum ToHost {
    Hello {
        name: String,
        member: u64,
        #[serde(default)]
        friend: Option<Proof>,
    },
    Ping { sent: i64 },
    Ask(Ask),
    Ready(String),
}

enum Order {
    Queue(Vec<SongItem>),
    Now(Now),
    Share(bool),
    Ask(Ask),
    Ready(String),
}

/// The leader's clock, as seen from this computer, in microseconds.
struct Clock {
    start: Instant,
    offset: AtomicI64,
    round_trip: AtomicI64,
}

impl Clock {
    fn new() -> Self {
        Self { start: Instant::now(), offset: AtomicI64::new(0), round_trip: AtomicI64::new(0) }
    }

    fn here(&self) -> i64 {
        self.start.elapsed().as_micros() as i64
    }

    fn now(&self) -> i64 {
        self.here() + self.offset.load(Ordering::Acquire)
    }
}

// one ping there and back: how long it took and how far ahead the leader's clock is, taking the way there to be as long as the way back
fn measure(sent: i64, at: i64, got: i64) -> (i64, i64) {
    (got - sent, at - (sent + got) / 2)
}

// the quickest ping had the least time to go wrong, so it's the one believed
fn best(samples: &VecDeque<(i64, i64)>) -> Option<(i64, i64)> {
    samples.iter().min_by_key(|(trip, _)| *trip).copied()
}

/// A room this computer leads or listens in. Dropping it leaves the room.
pub struct Room {
    orders: UnboundedSender<Order>,
    news: mpsc::Receiver<News>,
    clock: Arc<Clock>,
    wake: Arc<dyn Fn() + Send + Sync>,
    pub code: String,
    pub leads: bool,
}

impl Room {
    pub fn host(name: &str, me: Option<Identity>, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let code = new_code()?;
        let (name, key) = (tidy_name(name), key_of(&code));
        Self::start(code, true, wake, move |orders, out, clock| lead(name, key, me, orders, out, clock))
    }

    pub fn join(code: &str, name: &str, me: Option<Identity>, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let code = tidy_code(code).ok_or("That code isn't complete.")?;
        let (name, key) = (tidy_name(name), key_of(&code));
        Self::start(code, false, wake, move |orders, out, clock| follow(name, key, me, orders, out, clock))
    }

    // a room has its own small runtime, so nothing of it exists while there's no room
    fn start<F, T>(code: String, leads: bool, wake: Arc<dyn Fn() + Send + Sync>, work: F) -> Result<Self, String>
    where
        F: FnOnce(UnboundedReceiver<Order>, Out, Arc<Clock>) -> T + Send + 'static,
        T: std::future::Future<Output = ()>,
    {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().thread_name("mochy-room").build().map_err(|e| format!("Couldn't open the room ({e})."))?;
        let (orders, incoming) = unbounded_channel();
        let (tx, news) = mpsc::channel();
        let clock = Arc::new(Clock::new());
        let theirs = clock.clone();
        let bell = wake.clone();
        std::thread::Builder::new()
            .name("mochy-together".into())
            .spawn(move || {
                runtime.block_on(work(incoming, Out { tx, wake }, theirs));
                runtime.shutdown_timeout(Duration::from_secs(2));
            })
            .map_err(|e| format!("Couldn't open the room ({e})."))?;
        Ok(Self { orders, news, clock, wake: bell, code, leads })
    }

    pub fn news(&self) -> Option<News> {
        self.news.try_recv().ok()
    }

    /// The leader's clock right now, the one `Now::at` is on.
    pub fn clock(&self) -> i64 {
        self.clock.now()
    }

    /// Calls the app's wake at that instant on the leader's clock, since a hidden window only looks around a few times a second.
    /// A millisecond late, since the clock is still being tuned and waking a hair early would miss it.
    pub fn wake_at(&self, at: i64) {
        let (wait, wake) = (Duration::from_micros((at - self.clock()).clamp(0, 5_000_000) as u64 + 1_000), self.wake.clone());
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            wake();
        });
    }

    /// How long a word takes to the leader and back, in milliseconds.
    pub fn round_trip_ms(&self) -> f64 {
        self.clock.round_trip.load(Ordering::Acquire) as f64 / 1000.0
    }

    pub fn send_queue(&self, songs: Vec<SongItem>) {
        let _ = self.orders.send(Order::Queue(songs));
    }

    pub fn send_now(&self, now: Now) {
        let _ = self.orders.send(Order::Now(now));
    }

    pub fn share_controls(&self, on: bool) {
        let _ = self.orders.send(Order::Share(on));
    }

    pub fn ready(&self, song: String) {
        let _ = self.orders.send(Order::Ready(song));
    }

    pub fn ask(&self, ask: Ask) {
        let _ = self.orders.send(Order::Ask(ask));
    }
}

#[derive(Clone)]
struct Out {
    tx: mpsc::Sender<News>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Out {
    fn say(&self, news: News) {
        let _ = self.tx.send(news);
        (self.wake)();
    }
}

fn new_code() -> Result<String, String> {
    let mut bytes = [0u8; CODE_LEN];
    SystemRandom::new().fill(&mut bytes).map_err(|_| "Couldn't make a room code.".to_string())?;
    let letters: String = bytes.iter().map(|b| LETTERS[(b & 31) as usize] as char).collect();
    Ok(format!("{}-{}", &letters[..CODE_LEN / 2], &letters[CODE_LEN / 2..]))
}

/// A typed or pasted code the way rooms write it, none when it isn't a whole one.
pub fn tidy_code(typed: &str) -> Option<String> {
    let letters: String = typed.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    let whole = letters.len() == CODE_LEN && letters.bytes().all(|b| LETTERS.contains(&b));
    whole.then(|| format!("{}-{}", &letters[..CODE_LEN / 2], &letters[CODE_LEN / 2..]))
}

// the code is the room's address and its password at once: the leader's key comes from it, so whoever has it finds the room and nobody else can
fn key_of(code: &str) -> SecretKey {
    let mut key = [0u8; 32];
    let rounds = NonZeroU32::new(CODE_ROUNDS).unwrap_or(NonZeroU32::MIN);
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, b"mochy together room 1", code.as_bytes(), &mut key);
    SecretKey::from_bytes(&key)
}

pub(crate) fn tidy_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    let name = name.trim();
    if name.is_empty() { "Mochy".into() } else { name.into() }
}

/// A song that came from another computer, none when it can't be a youtube one. Whatever says where a file is gets dropped, so nobody can point this computer at one.
pub(crate) fn trusted(mut song: SongItem) -> Option<SongItem> {
    let id_ok = song.id.len() == 11 && song.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !id_ok || song.source.is_some() {
        return None;
    }
    if !song.thumbnail.starts_with("https://") {
        song.thumbnail.clear();
    }
    Some(song)
}

/// The part of a queue worth sending: the youtube songs around the one playing, and which of them it is.
pub fn shareable(queue: &[SongItem], index: usize) -> (Vec<SongItem>, Option<usize>) {
    // it only moves every hundred songs, so the list isn't sent again on each one
    let from = index.saturating_sub(index % 100 + 20);
    let mut songs = Vec::new();
    let mut at = None;
    for (i, song) in queue.iter().enumerate().skip(from).take(320) {
        if let Some(song) = trusted(song.clone()) {
            if i == index {
                at = Some(songs.len());
            }
            songs.push(song);
        }
    }
    (songs, at)
}

pub(crate) async fn write<T: Serialize>(to: &mut SendStream, message: &T) -> Result<(), String> {
    let body = serde_json::to_vec(message).map_err(|e| e.to_string())?;
    write_raw(to, &body).await
}

pub(crate) async fn write_raw(to: &mut SendStream, body: &[u8]) -> Result<(), String> {
    to.write_all(&(body.len() as u32).to_le_bytes()).await.map_err(|e| e.to_string())?;
    to.write_all(body).await.map_err(|e| e.to_string())
}

pub(crate) async fn read<T: DeserializeOwned>(from: &mut RecvStream, most: usize) -> Result<T, String> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len).await.map_err(|e| e.to_string())?;
    let len = u32::from_le_bytes(len) as usize;
    if len > most {
        return Err("message too long".into());
    }
    let mut body = vec![0u8; len];
    from.read_exact(&mut body).await.map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

pub(crate) async fn endpoint(key: Option<SecretKey>, alpn: &[u8]) -> Result<Endpoint, String> {
    let mut builder = Endpoint::builder(presets::N0).alpns(vec![alpn.to_vec()]);
    if let Some(key) = key {
        builder = builder.secret_key(key);
    }
    builder.bind().await.map_err(|e| format!("Couldn't open the room ({e})."))
}

// ---- the leader's side

type Mail = Arc<Vec<u8>>;

enum Door {
    Knock { member: u64, name: String, line: EndpointId, friend: Option<String>, mail: UnboundedSender<Mail>, let_in: tokio::sync::oneshot::Sender<Option<u64>> },
    Asked { seat: u64, ask: Ask },
    Ready { seat: u64, song: String },
    Left { seat: u64 },
}

struct Guest {
    seat: u64,
    member: u64,
    name: String,
    friend: Option<String>,
    mail: UnboundedSender<Mail>,
}

fn pack(message: &ToGuest) -> Mail {
    Arc::new(serde_json::to_vec(message).unwrap_or_default())
}

async fn lead(name: String, key: SecretKey, me: Option<Identity>, mut orders: UnboundedReceiver<Order>, out: Out, clock: Arc<Clock>) {
    let room = key.public();
    let endpoint = match endpoint(Some(key), ALPN).await {
        Ok(e) => e,
        Err(e) => return out.say(News::Over(e)),
    };
    if timeout(CONNECT_WAIT, endpoint.online()).await.is_err() {
        endpoint.close().await;
        return out.say(News::Over("Couldn't open the room. Check your connection and try again.".into()));
    }
    out.say(News::Open);
    let (door, mut at_door) = unbounded_channel();
    let knocking = Arc::new(tokio::sync::Semaphore::new(MAX_KNOCKING));
    let mut guests: Vec<Guest> = Vec::new();
    let (mut shared, mut next_seat) = (true, 1u64);
    let (mut queue, mut now): (Option<Mail>, Option<Mail>) = (None, None);
    loop {
        let mut people_changed = false;
        tokio::select! {
            order = orders.recv() => match order {
                // the shell let go of the room
                None => break,
                Some(Order::Queue(songs)) => {
                    let mail = pack(&ToGuest::Queue(songs));
                    tell(&guests, &mail);
                    queue = Some(mail);
                }
                Some(Order::Now(at)) => {
                    let mail = pack(&ToGuest::Now(at));
                    tell(&guests, &mail);
                    now = Some(mail);
                }
                Some(Order::Share(on)) => (shared, people_changed) = (on, true),
                Some(Order::Ask(_) | Order::Ready(_)) => {}
            },
            knock = endpoint.accept() => {
                let Some(incoming) = knock else { break };
                let Ok(room) = knocking.clone().try_acquire_owned() else {
                    incoming.refuse();
                    continue;
                };
                let (door, clock, room_id) = (door.clone(), clock.clone(), endpoint.id());
                tokio::spawn(async move {
                    let _room = room;
                    if let Ok(Ok(connection)) = timeout(HELLO_WAIT, incoming).await {
                        let _ = seat_guest(&connection, room_id, door, clock).await;
                        connection.close(0u32.into(), b"bye");
                    }
                });
            },
            Some(what) = at_door.recv() => match what {
                Door::Knock { member, name: guest, line, friend, mail, let_in } => {
                    // someone whose connection dropped takes their own seat back
                    let before = guests.len();
                    guests.retain(|g| g.member != member);
                    people_changed = guests.len() != before;
                    if guests.len() + 1 >= MAX_PEOPLE {
                        let _ = let_in.send(None);
                    } else {
                        let _ = mail.send(pack(&ToGuest::Welcome { host: name.clone(), friend: me.as_ref().map(|me| me.prove(true, room, line)) }));
                        for known in [&queue, &now].into_iter().flatten() {
                            let _ = mail.send(known.clone());
                        }
                        if let_in.send(Some(next_seat)).is_ok() {
                            guests.push(Guest { seat: next_seat, member, name: guest, friend, mail });
                            next_seat += 1;
                            people_changed = true;
                        }
                    }
                }
                Door::Asked { seat, ask } => {
                    if let Some(guest) = guests.iter().find(|g| g.seat == seat) {
                        if let Some(ask) = allowed(ask, shared) {
                            out.say(News::Asked { by: guest.name.clone(), ask });
                        }
                    }
                }
                Door::Ready { seat, song } => out.say(News::Ready { seat, song }),
                Door::Left { seat } => {
                    let before = guests.len();
                    guests.retain(|g| g.seat != seat);
                    people_changed = guests.len() != before;
                }
            },
        }
        if people_changed {
            let names: Vec<String> = std::iter::once(name.clone()).chain(guests.iter().map(|g| g.name.clone())).collect();
            let ids: Vec<Option<String>> = std::iter::once(me.as_ref().map(Identity::id)).chain(guests.iter().map(|g| g.friend.clone())).collect();
            tell(&guests, &pack(&ToGuest::People { names: names.clone(), ids: ids.clone(), shared }));
            out.say(News::People { names, ids, shared });
        }
    }
    tell(&guests, &pack(&ToGuest::Over));
    drop(guests);
    // a moment for the goodbye to get out before the line is cut
    tokio::time::sleep(Duration::from_millis(400)).await;
    let _ = timeout(Duration::from_secs(1), endpoint.close()).await;
}

fn tell(guests: &[Guest], mail: &Mail) {
    for guest in guests {
        let _ = guest.mail.send(mail.clone());
    }
}

// what a guest may do: adding songs always, the controls only while they're shared, and nothing that isn't a plain youtube song
fn allowed(ask: Ask, shared: bool) -> Option<Ask> {
    match ask {
        Ask::Add(songs) => {
            let songs: Vec<SongItem> = songs.into_iter().take(MAX_ADDED).filter_map(trusted).collect();
            (!songs.is_empty()).then_some(Ask::Add(songs))
        }
        Ask::Seek(to) if !to.is_finite() => None,
        other => shared.then_some(other),
    }
}

async fn seat_guest(connection: &Connection, room: EndpointId, door: UnboundedSender<Door>, clock: Arc<Clock>) -> Result<(), String> {
    let (mut send, mut recv) = timeout(HELLO_WAIT, connection.accept_bi()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    let hello = timeout(HELLO_WAIT, read::<ToHost>(&mut recv, MAX_FROM_GUEST)).await.map_err(|e| e.to_string())??;
    let ToHost::Hello { name, member, friend } = hello else { return Err("no hello".into()) };
    let line = connection.remote_id();
    let friend = friend.and_then(|p| p.check(false, room, line));
    let (mail, mut letters) = unbounded_channel::<Mail>();
    let (let_in, answer) = tokio::sync::oneshot::channel();
    door.send(Door::Knock { member, name: tidy_name(&name), line, friend, mail: mail.clone(), let_in }).map_err(|e| e.to_string())?;
    let Some(seat) = answer.await.map_err(|e| e.to_string())? else {
        write(&mut send, &ToGuest::Full).await?;
        // the guest hangs up once it has read that
        let _ = timeout(Duration::from_secs(3), connection.closed()).await;
        return Ok(());
    };
    let reading = async {
        while let Ok(Ok(message)) = timeout(SILENCE, read::<ToHost>(&mut recv, MAX_FROM_GUEST)).await {
            match message {
                ToHost::Ping { sent } => {
                    let _ = mail.send(pack(&ToGuest::Pong { sent, at: clock.here() }));
                }
                ToHost::Ask(ask) => {
                    let _ = door.send(Door::Asked { seat, ask });
                }
                ToHost::Ready(song) => {
                    let _ = door.send(Door::Ready { seat, song });
                }
                ToHost::Hello { .. } => {}
            }
        }
    };
    let writing = async {
        while let Some(letter) = letters.recv().await {
            if write_raw(&mut send, &letter).await.is_err() {
                break;
            }
        }
    };
    tokio::select! { _ = reading => {}, _ = writing => {} }
    let _ = door.send(Door::Left { seat });
    Ok(())
}

// ---- a guest's side

enum Ended {
    // this computer left
    Left,
    // the leader closed the room or it's full
    Over(String),
    // the line dropped, and whether it had been in the room
    Lost { was_in: bool },
}

async fn follow(name: String, key: SecretKey, me: Option<Identity>, mut orders: UnboundedReceiver<Order>, out: Out, clock: Arc<Clock>) {
    let endpoint = match endpoint(None, ALPN).await {
        Ok(e) => e,
        Err(e) => return out.say(News::Over(e)),
    };
    let mut member = [0u8; 8];
    let _ = SystemRandom::new().fill(&mut member);
    let (host, member) = (key.public(), u64::from_le_bytes(member));
    let friend = me.as_ref().map(|me| me.prove(false, host, endpoint.id()));
    let hello = ToHost::Hello { name, member, friend };
    let mut knocks = 0;
    let mut lost_at: Option<Instant> = None;
    let farewell = loop {
        let connected = tokio::select! {
            c = timeout(CONNECT_WAIT, endpoint.connect(host, ALPN)) => c.ok().and_then(Result::ok),
            _ = let_go(&mut orders) => break None,
        };
        let ended = match connected {
            Some(connection) => {
                let ended = listen(&connection, &hello, endpoint.id(), &mut orders, &out, &clock).await;
                connection.close(0u32.into(), b"bye");
                ended
            }
            None => Ended::Lost { was_in: false },
        };
        match ended {
            Ended::Left => break None,
            Ended::Over(why) => break Some(why),
            Ended::Lost { was_in } => {
                if was_in {
                    lost_at = Some(Instant::now());
                    out.say(News::Reconnecting);
                }
                knocks += 1;
                match lost_at {
                    Some(at) if at.elapsed() > COME_BACK_FOR => break Some("The connection to the room was lost.".into()),
                    None if knocks >= KNOCKS => break Some("There's no room with that code, or it already ended.".into()),
                    _ => {}
                }
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = let_go(&mut orders) => break None,
        }
    };
    let _ = timeout(Duration::from_secs(1), endpoint.close()).await;
    if let Some(why) = farewell {
        out.say(News::Over(why));
    }
}

// waits until the shell drops the room, and whatever was asked while there was no line to send it on is forgotten
async fn let_go(orders: &mut UnboundedReceiver<Order>) {
    while orders.recv().await.is_some() {}
}

async fn listen(connection: &Connection, hello: &ToHost, line: EndpointId, orders: &mut UnboundedReceiver<Order>, out: &Out, clock: &Clock) -> Ended {
    let mut was_in = false;
    let Ok((mut send, mut recv)) = connection.open_bi().await else { return Ended::Lost { was_in } };
    if write(&mut send, hello).await.is_err() {
        return Ended::Lost { was_in };
    }
    // reading a message can't be cut halfway, so it has a task of its own
    let (heard, mut messages) = unbounded_channel();
    let reader = tokio::spawn(async move {
        while let Ok(Ok(message)) = timeout(SILENCE, read::<ToGuest>(&mut recv, MAX_FROM_HOST)).await {
            if heard.send(message).is_err() {
                break;
            }
        }
    });
    let mut samples: VecDeque<(i64, i64)> = VecDeque::new();
    let mut pings = 0;
    let mut leader = None;
    let mut next_ping = tokio::time::Instant::now();
    let ended = loop {
        tokio::select! {
            order = orders.recv() => match order {
                None => break Ended::Left,
                Some(order) => {
                    let word = match order {
                        Order::Ask(ask) => ToHost::Ask(ask),
                        Order::Ready(song) => ToHost::Ready(song),
                        _ => continue,
                    };
                    if write(&mut send, &word).await.is_err() {
                        break Ended::Lost { was_in };
                    }
                }
            },
            _ = tokio::time::sleep_until(next_ping) => {
                pings += 1;
                next_ping = tokio::time::Instant::now() + if pings < FIRST_PINGS { FIRST_PING_EVERY } else { PING_EVERY };
                if write(&mut send, &ToHost::Ping { sent: clock.here() }).await.is_err() {
                    break Ended::Lost { was_in };
                }
            }
            message = messages.recv() => match message {
                None => break Ended::Lost { was_in },
                Some(ToGuest::Welcome { host, friend }) => {
                    was_in = true;
                    leader = friend.and_then(|p| p.check(true, connection.remote_id(), line));
                    out.say(News::Joined { host: tidy_name(&host) });
                }
                Some(ToGuest::Full) => break Ended::Over("That room is full. Up to 6 people fit.".into()),
                Some(ToGuest::Over) => break Ended::Over("The room ended.".into()),
                Some(ToGuest::People { names, mut ids, shared }) => {
                    let names: Vec<String> = names.iter().take(MAX_PEOPLE).map(|n| tidy_name(n)).collect();
                    ids.resize(names.len(), None);
                    // the leader proved who they are, and says who the others are after checking them
                    if let Some(first) = ids.first_mut() {
                        *first = leader.clone();
                    }
                    out.say(News::People { names, ids, shared });
                }
                // the leader only sends songs that pass, and one that doesn't would shift every index after it
                Some(ToGuest::Queue(songs)) => match songs.into_iter().map(trusted).collect::<Option<Vec<_>>>() {
                    Some(songs) => out.say(News::Queue(songs)),
                    None => break Ended::Over("The room sent something this version doesn't understand.".into()),
                },
                Some(ToGuest::Now(now)) => {
                    if now.position.is_finite() && now.tempo.is_finite() && now.ratio.is_finite() {
                        out.say(News::Now(now));
                    }
                }
                Some(ToGuest::Pong { sent, at }) => {
                    samples.push_back(measure(sent, at, clock.here()));
                    if samples.len() > CLOCK_SAMPLES {
                        samples.pop_front();
                    }
                    if let Some((trip, offset)) = best(&samples) {
                        clock.round_trip.store(trip, Ordering::Release);
                        clock.offset.store(offset, Ordering::Release);
                    }
                }
            },
        }
    };
    reader.abort();
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> SongItem {
        SongItem { id: id.into(), title: id.into(), artists: vec![], album: None, duration: Some(200), thumbnail: "https://i.ytimg.com/a.jpg".into(), explicit: false, music_video_type: None, source: None }
    }

    #[test]
    fn codes_survive_being_typed_by_hand() {
        let code = new_code().unwrap();
        assert_eq!(tidy_code(&code.to_lowercase().replace('-', " ")).as_deref(), Some(code.as_str()));
        assert_eq!(tidy_code("ABC"), None);
        assert_eq!(tidy_code("ABCDE-FGH1O"), None);
        assert_eq!(key_of(&code).public(), key_of(&code).public());
        assert_ne!(key_of("ABCDE-FGHJK").public(), key_of("ABCDE-FGHJL").public());
    }

    #[test]
    fn the_quickest_ping_sets_the_clock() {
        // the leader is 5 s ahead; the slow ping came back late and would be off by 100 ms
        let samples = VecDeque::from([measure(0, 5_020_000, 240_000), measure(1_000_000, 6_010_000, 1_020_000)]);
        assert_eq!(best(&samples), Some((20_000, 5_000_000)));
    }

    #[test]
    fn a_song_moves_on_only_while_it_sounds() {
        let mut now = Now { index: Some(0), position: 10.0, at: 1_000_000, running: true, tempo: 1.0, ratio: 1.5, crossfade: 0.0, repeat: false };
        assert!((now.position_at(3_000_000) - 13.0).abs() < 1e-6);
        assert_eq!(now.position_at(500_000), 10.0);
        now.running = false;
        assert_eq!(now.position_at(3_000_000), 10.0);
    }

    #[test]
    fn only_youtube_songs_are_shared_and_the_playing_one_keeps_its_place() {
        let file = SongItem { source: Some("local".into()), ..song("C:/a.mp3") };
        let queue = vec![song("aaaaaaaaaaa"), file.clone(), song("bbbbbbbbbbb")];
        let (songs, at) = shareable(&queue, 2);
        assert_eq!((songs.len(), at), (2, Some(1)));
        assert_eq!(shareable(&queue, 1).1, None);
        assert!(trusted(file).is_none());
        let long: Vec<SongItem> = (0..900).map(|i| song(&format!("{i:011}"))).collect();
        let (songs, at) = shareable(&long, 455);
        assert_eq!(songs[at.unwrap()].id, long[455].id);
        assert_eq!(shareable(&long, 401).0, shareable(&long, 499).0);
    }

    #[test]
    fn guests_only_steer_when_the_controls_are_shared() {
        assert_eq!(allowed(Ask::Next, false), None);
        assert_eq!(allowed(Ask::Next, true), Some(Ask::Next));
        assert_eq!(allowed(Ask::Seek(f64::NAN), true), None);
        assert_eq!(allowed(Ask::Add(vec![song("../../x")]), true), None);
        assert!(allowed(Ask::Add(vec![song("aaaaaaaaaaa")]), false).is_some());
    }

    fn wait_for(room: &Room, what: &str, mut is: impl FnMut(&News) -> bool) -> News {
        let until = Instant::now() + Duration::from_secs(45);
        while Instant::now() < until {
            match room.news() {
                Some(news) if is(&news) => return news,
                Some(News::Over(why)) => panic!("{what}: room over: {why}"),
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        panic!("no {what}");
    }

    // goes through the real network, so it's run by hand: cargo test together -- --ignored --nocapture
    #[test]
    #[ignore]
    fn six_people_share_a_room_and_a_seventh_does_not_fit() {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let host = Room::host("Ana", Some(Identity::new().unwrap()), wake.clone()).unwrap();
        wait_for(&host, "open room", |n| *n == News::Open);
        host.send_queue(vec![song("aaaaaaaaaaa"), song("bbbbbbbbbbb")]);
        host.send_now(Now { index: Some(1), position: 5.0, at: host.clock(), running: true, tempo: 1.0, ratio: 1.0, crossfade: 0.0, repeat: false });
        let guests: Vec<Room> = (1..MAX_PEOPLE).map(|i| Room::join(&host.code.to_lowercase(), &format!("Amigo {i}"), (i > 1).then(|| Identity::new().unwrap()), wake.clone()).unwrap()).collect();
        for guest in &guests {
            wait_for(guest, "queue", |n| matches!(n, News::Queue(s) if s.len() == 2));
            wait_for(guest, "song", |n| matches!(n, News::Now(now) if now.index == Some(1)));
        }
        wait_for(&host, "six people", |n| matches!(n, News::People { names, ids, .. } if names.len() == MAX_PEOPLE && ids.iter().flatten().count() == MAX_PEOPLE - 1));
        std::thread::sleep(Duration::from_secs(3));
        for guest in &guests {
            let apart = (guest.clock() - host.clock()).abs() as f64 / 1000.0;
            println!("clock apart {apart:.3} ms, round trip {:.2} ms", guest.round_trip_ms());
            assert!(apart < 5.0, "clocks {apart} ms apart");
        }
        let late = Room::join(&host.code, "Tarde", None, wake.clone()).unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        let why = loop {
            if let Some(News::Over(why)) = late.news() {
                break why;
            }
            assert!(Instant::now() < until, "the seventh was never turned away");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(why.contains("full"), "{why}");
        guests[0].ask(Ask::Next);
        wait_for(&host, "ask", |n| matches!(n, News::Asked { by, ask: Ask::Next } if by.starts_with("Amigo")));
        let started = Instant::now();
        host.send_now(Now { index: Some(0), position: 0.0, at: host.clock(), running: false, tempo: 1.0, ratio: 1.0, crossfade: 0.0, repeat: false });
        for guest in &guests {
            wait_for(guest, "pause", |n| matches!(n, News::Now(now) if !now.running));
        }
        println!("a pause reached all five in {:?}", started.elapsed());
        drop(host);
        let until = Instant::now() + Duration::from_secs(20);
        while !matches!(guests[1].news(), Some(News::Over(_))) {
            assert!(Instant::now() < until, "the guests never heard the room ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    // a leader who comes back finds everyone again is covered by the retry loop; a wrong code has to say so instead of waiting forever
    #[test]
    #[ignore]
    fn a_code_with_no_room_says_so() {
        let room = Room::join(&new_code().unwrap(), "Ana", None, Arc::new(|| {})).unwrap();
        let until = Instant::now() + Duration::from_secs(90);
        loop {
            match room.news() {
                Some(News::Over(why)) => return println!("{why} after {:?}", Instant::now()),
                _ => assert!(Instant::now() < until, "still waiting"),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
