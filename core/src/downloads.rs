// songs kept on this computer to play without a connection: a queue saved to disk, a file that grows a piece at a
// time so a dropped connection carries on from the last byte, and a size check before a song counts as downloaded
use crate::youtube::innertube::InnerTube;
use crate::youtube::models::SongItem;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum State {
    Queued,
    Done { file: String, bytes: u64 },
    Failed { reason: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub song: SongItem,
    #[serde(flatten)]
    pub state: State,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub done: usize,
    pub queued: usize,
    pub failed: usize,
}

pub struct Downloads {
    dir: PathBuf,
    jobs: Vec<Job>,
}

impl Downloads {
    // the saved queue, so songs still waiting when the app closed carry on next time
    pub fn load(data_dir: &Path) -> Self {
        let dir = data_dir.join("Downloads");
        let jobs = fs::read_to_string(dir.join("Downloads.json")).ok().and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
        Self { dir, jobs }
    }

    fn save(&self) {
        if fs::create_dir_all(&self.dir).is_ok() {
            if let Ok(raw) = serde_json::to_string_pretty(&self.jobs) {
                let _ = fs::write(self.dir.join("Downloads.json"), raw);
            }
        }
    }

    // youtube songs join the queue once, a failed one gets another go, local and phone songs are left out
    pub fn enqueue(&mut self, songs: &[SongItem]) -> usize {
        let mut added = 0;
        for song in songs.iter().filter(|s| s.source.is_none()) {
            match self.jobs.iter_mut().find(|j| j.song.id == song.id) {
                Some(job) if matches!(job.state, State::Failed { .. }) => job.state = State::Queued,
                Some(_) => continue,
                None => self.jobs.push(Job { song: song.clone(), state: State::Queued }),
            }
            added += 1;
        }
        if added > 0 {
            self.save();
        }
        added
    }

    pub fn retry_failed(&mut self) -> usize {
        let mut n = 0;
        for job in self.jobs.iter_mut().filter(|j| matches!(j.state, State::Failed { .. })) {
            job.state = State::Queued;
            n += 1;
        }
        if n > 0 {
            self.save();
        }
        n
    }

    pub fn next(&self) -> Option<SongItem> {
        self.jobs.iter().find(|j| j.state == State::Queued).map(|j| j.song.clone())
    }

    // where a song grows while it downloads
    pub fn part_path(&self, song_id: &str) -> PathBuf {
        self.dir.join(format!("{}.part", safe(song_id)))
    }

    // a finished part becomes the song's file, or the song is marked failed and its part kept for a later try
    pub fn finish(&mut self, song_id: &str, result: Result<&str, String>) {
        let state = match result {
            Ok(ext) => {
                let file = self.dir.join(format!("{}.{}", safe(song_id), ext));
                match fs::rename(self.part_path(song_id), &file) {
                    Ok(()) => State::Done { bytes: fs::metadata(&file).map(|m| m.len()).unwrap_or(0), file: file.to_string_lossy().into_owned() },
                    Err(_) => State::Failed { reason: "Couldn't save the file.".into() },
                }
            }
            Err(reason) => State::Failed { reason },
        };
        if let Some(job) = self.jobs.iter_mut().find(|j| j.song.id == song_id) {
            job.state = state;
        }
        self.save();
    }

    // the song's file when it's downloaded and still on disk
    pub fn file_of(&self, song_id: &str) -> Option<PathBuf> {
        self.jobs.iter().find(|j| j.song.id == song_id).and_then(|j| match &j.state {
            State::Done { file, bytes } => Some(PathBuf::from(file)).filter(|p| fs::metadata(p).is_ok_and(|m| m.len() == *bytes)),
            _ => None,
        })
    }

    // the songs saved whole on this computer
    pub fn done_songs(&self) -> Vec<SongItem> {
        self.jobs.iter().filter(|j| self.file_of(&j.song.id).is_some()).map(|j| j.song.clone()).collect()
    }

    pub fn summary(&self) -> Summary {
        let mut s = Summary::default();
        for job in &self.jobs {
            match job.state {
                State::Done { .. } => s.done += 1,
                State::Queued => s.queued += 1,
                State::Failed { .. } => s.failed += 1,
            }
        }
        s
    }
}

fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

// how far one go at the file got
#[derive(Debug, PartialEq)]
pub enum Fetched {
    // every byte is here and the size matches what the server said
    Complete,
    // the connection dropped, what arrived is kept and the next go starts after it
    Cut,
    // the server said no, usually an expired link
    Refused(u16),
    // more bytes than the server promised, so the part was thrown away
    Corrupt,
}

// pulls the file a piece at a time onto the end of the part file, carrying on from whatever is already there
pub async fn fetch_resuming(http: &reqwest::Client, url: &str, headers: &[(String, String)], part: &Path, chunk: u64) -> Fetched {
    loop {
        let at = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        let mut request = http.get(url).header("Range", format!("bytes={}-{}", at, at + chunk - 1)).timeout(Duration::from_secs(20));
        for (k, v) in headers {
            request = request.header(k, v);
        }
        let mut response = match request.send().await {
            Ok(r) => r,
            Err(_) => return Fetched::Cut,
        };
        let status = response.status().as_u16();
        let total = response.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('/').next()).and_then(|t| t.parse::<u64>().ok());
        // nothing past the end: the part was already whole when the last try stopped
        if status == 416 && at > 0 && total == Some(at) {
            return Fetched::Complete;
        }
        if !response.status().is_success() {
            return Fetched::Refused(status);
        }
        let total = total.or(if status == 200 { response.content_length() } else { None });
        // a server that ignored the range sent the file from its start
        let mut skip = if status == 200 { at as usize } else { 0 };
        let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(part) else { return Fetched::Cut };
        loop {
            match response.chunk().await {
                Ok(Some(bytes)) => {
                    let fresh = &bytes[skip.min(bytes.len())..];
                    skip -= skip.min(bytes.len());
                    if file.write_all(fresh).is_err() {
                        return Fetched::Cut;
                    }
                }
                Ok(None) => break,
                Err(_) => return Fetched::Cut,
            }
        }
        drop(file);
        let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        match total {
            Some(t) if have > t => {
                let _ = fs::remove_file(part);
                return Fetched::Corrupt;
            }
            Some(t) if have == t => return Fetched::Complete,
            Some(_) if have == at => return Fetched::Cut,
            Some(_) => continue,
            None if status == 200 => return Fetched::Complete,
            None => return Fetched::Cut,
        }
    }
}

// a megabyte a piece, since youtube slows down long open ended reads
const CHUNK: u64 = 1 << 20;
// youtube's answer about where the song lives sometimes never comes
const ASK_TIMEOUT: Duration = Duration::from_secs(25);
// tries in a row that bring nothing new before the song is marked failed, about two minutes of waiting in all
const PATIENCE: u32 = 7;

// waits longer after each try that got nothing, so a dropped connection is waited out
fn backoff(quiet: u32) -> Duration {
    Duration::from_secs((2u64 << quiet.min(4)).min(30))
}

// one song onto its part file, asking youtube for a fresh link when the old one stops working, and the file's
// extension once every byte is there
pub async fn download_song(innertube: &InnerTube, song_id: &str, part: &Path) -> Result<&'static str, String> {
    if let Some(dir) = part.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let size = |p: &Path| fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let mut quiet = 0;
    // youtube saying no, as opposed to youtube not being reachable, so the failure names the right cause
    let mut refused = false;
    loop {
        let before = size(part);
        match tokio::time::timeout(ASK_TIMEOUT, innertube.stream(song_id, true)).await {
            Ok(Ok(info)) if info.is_hls || (info.codec != "AAC" && info.codec != "Opus") => {
                return Err("This song comes in a format that can't be saved.".into());
            }
            Ok(Ok(info)) => {
                let ext = if info.codec == "AAC" { "m4a" } else { "webm" };
                let headers: Vec<(String, String)> = info.headers.clone().into_iter().collect();
                match fetch_resuming(&innertube.play_http(), &info.url, &headers, part, CHUNK).await {
                    Fetched::Complete => return Ok(ext),
                    Fetched::Refused(_) => {
                        refused = true;
                        innertube.invalidate_stream(song_id).await;
                    }
                    Fetched::Cut | Fetched::Corrupt => {}
                }
            }
            Ok(Err(reason)) => {
                let lower = reason.to_lowercase();
                refused = !(lower.contains("network error") || lower.contains("dns") || lower.contains("timed out"));
            }
            Err(_) => refused = false,
        }
        quiet = if size(part) > before { 0 } else { quiet + 1 };
        if quiet >= PATIENCE {
            return Err(if refused { "YouTube wouldn't hand over this song. Try again later." } else { "Lost the connection. Try again later." }.into());
        }
        tokio::time::sleep(backoff(quiet)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::models::ArtistRef;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn song(id: &str, source: Option<&str>) -> SongItem {
        SongItem {
            id: id.into(),
            title: id.into(),
            artists: vec![ArtistRef { name: "A".into(), id: None }],
            album: None,
            duration: Some(1),
            thumbnail: String::new(),
            explicit: false,
            music_video_type: None,
            source: source.map(Into::into),
        }
    }

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mochy-dl-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_queue_survives_a_restart_and_skips_what_it_already_has() {
        let data = scratch();
        let mut d = Downloads::load(&data);
        assert_eq!(d.enqueue(&[song("a", None), song("b", None), song("loc", Some("local")), song("a", None)]), 2);
        fs::write(d.part_path("a"), b"abc").unwrap();
        d.finish("a", Ok("m4a"));
        d.finish("b", Err("No connection.".into()));

        let mut again = Downloads::load(&data);
        assert_eq!(again.summary(), Summary { done: 1, queued: 0, failed: 1 });
        assert!(again.file_of("a").is_some_and(|p| p.ends_with("a.m4a")));
        assert_eq!(again.enqueue(&[song("a", None)]), 0);
        assert_eq!(again.retry_failed(), 1);
        assert_eq!(again.next().map(|s| s.id), Some("b".into()));
    }

    #[test]
    fn a_file_that_changed_on_disk_no_longer_counts_as_downloaded() {
        let mut d = Downloads::load(&scratch());
        d.enqueue(&[song("a", None)]);
        fs::write(d.part_path("a"), b"abc").unwrap();
        d.finish("a", Ok("webm"));
        let file = d.file_of("a").unwrap();
        fs::write(&file, b"ab").unwrap();
        assert!(d.file_of("a").is_none());
    }

    // a tiny server that answers ranges of `body`, and hangs up halfway through the answers listed in `cut_on`
    async fn serve(body: Vec<u8>, cut_on: Vec<usize>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut n = 0;
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let mut buf = vec![0u8; 4096];
                let read = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..read]).to_string();
                let range = req.lines().find_map(|l| l.strip_prefix("Range: bytes=").or_else(|| l.strip_prefix("range: bytes="))).unwrap_or("0-").to_string();
                let (a, b) = range.split_once('-').unwrap();
                let a: usize = a.parse().unwrap();
                if a >= body.len() {
                    let head = format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", body.len());
                    let _ = sock.write_all(head.as_bytes()).await;
                    continue;
                }
                let b: usize = b.parse::<usize>().unwrap_or(body.len() - 1).min(body.len() - 1);
                let piece = &body[a..=b];
                let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", a, b, body.len(), piece.len());
                let _ = sock.write_all(head.as_bytes()).await;
                let cut = cut_on.contains(&n);
                let send = if cut { &piece[..piece.len() / 2] } else { piece };
                let _ = sock.write_all(send).await;
                let _ = sock.shutdown().await;
                n += 1;
            }
        });
        format!("http://{addr}/song")
    }

    #[tokio::test]
    async fn a_dropped_connection_carries_on_from_the_last_byte_and_ends_whole() {
        let body: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let url = serve(body.clone(), vec![1, 2]).await;
        let part = scratch().join("s.part");
        let http = reqwest::Client::new();
        let mut cuts = 0;
        loop {
            match fetch_resuming(&http, &url, &[], &part, 3000).await {
                Fetched::Complete => break,
                Fetched::Cut => cuts += 1,
                other => panic!("unexpected {other:?}"),
            }
            assert!(cuts < 10);
        }
        assert!(cuts >= 1);
        assert_eq!(fs::read(&part).unwrap(), body);
    }

    // real youtube: 20 searched songs through the queue, the first one stopped halfway and picked up again like
    // after a dropped connection or a closed app. MOCHY_DL_QUERY searches something else.
    #[tokio::test]
    #[ignore]
    async fn live_twenty_songs_download_whole_even_after_a_stop() {
        let query = std::env::var("MOCHY_DL_QUERY").unwrap_or_else(|_| "lofi hip hop".into());
        let innertube = InnerTube::new();
        let mut songs = Vec::new();
        let mut page = innertube.search(&query, "songs").await.expect("search");
        loop {
            songs.extend(page.items.iter().filter_map(|i| match i {
                crate::youtube::models::YTItem::Song(s) => Some(s.clone()),
                _ => None,
            }));
            match page.continuation.clone() {
                Some(token) if songs.len() < 20 => page = innertube.search_continuation(&token).await.expect("more"),
                _ => break,
            }
        }
        songs.truncate(20);
        assert_eq!(songs.len(), 20);
        let data = scratch();
        let mut queue = Downloads::load(&data);
        assert_eq!(queue.enqueue(&songs), songs.len());

        let first = queue.next().unwrap();
        let part = queue.part_path(&first.id);
        let _ = tokio::time::timeout(Duration::from_millis(1500), download_song(&innertube, &first.id, &part)).await;
        let stopped_at = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        println!("stopped {} at {} bytes", first.title, stopped_at);

        let started = std::time::Instant::now();
        while let Some(song) = queue.next() {
            let part = queue.part_path(&song.id);
            let result = download_song(&innertube, &song.id, &part).await;
            if let Err(e) = &result {
                println!("  failed {}: {e}", song.title);
            }
            queue.finish(&song.id, result);
        }
        let s = queue.summary();
        println!("{} saved, {} failed of {} in {:.0}s", s.done, s.failed, songs.len(), started.elapsed().as_secs_f32());
        let resumed = queue.file_of(&first.id).expect("first song whole");
        println!("first song is {} bytes after carrying on from {}", fs::metadata(&resumed).unwrap().len(), stopped_at);
        assert_eq!(s.queued, 0);
        assert_eq!(s.done + s.failed, songs.len());
        assert!(s.done >= songs.len() * 9 / 10, "too many failed");
        let _ = fs::remove_dir_all(&data);
    }

    #[tokio::test]
    async fn a_part_stopped_right_after_its_last_byte_counts_as_whole() {
        let body = vec![7u8; 500];
        let url = serve(body.clone(), vec![]).await;
        let part = scratch().join("s.part");
        fs::write(&part, &body).unwrap();
        assert_eq!(fetch_resuming(&reqwest::Client::new(), &url, &[], &part, 100).await, Fetched::Complete);
        assert_eq!(fs::read(&part).unwrap(), body);
    }

    #[tokio::test]
    async fn no_server_at_all_is_a_cut_that_keeps_what_was_there() {
        let part = scratch().join("s.part");
        fs::write(&part, b"kept").unwrap();
        let got = fetch_resuming(&reqwest::Client::new(), "http://127.0.0.1:9/song", &[], &part, 1000).await;
        assert_eq!(got, Fetched::Cut);
        assert_eq!(fs::read(&part).unwrap(), b"kept");
    }
}
