// the stats page: what you play most, how many hours a month, and how many days in a row.
// everything comes out of the plays the library already keeps; nothing is sent anywhere.
// pure on purpose: the library hands over its plays, its songs and a way to turn a moment into a day.

use super::{LibrarySong, PlayEvent, TopArtistEntry, TopSongEntry};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};
use std::collections::{HashMap, HashSet};

const TOP: usize = 10;
const MONTHS: usize = 12;
const MONTH_NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopAlbumEntry {
    pub name: String,
    pub artist: String,
    pub plays: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthMinutes {
    pub label: String,
    pub minutes: i64,
}

#[derive(Clone, Debug, Default)]
pub struct ListeningStats {
    pub plays: usize,
    pub minutes: i64,
    pub days_listened: usize,
    /// days in a row up to today, or up to yesterday while today has no plays yet
    pub streak: usize,
    pub best_streak: usize,
    pub top_songs: Vec<TopSongEntry>,
    pub top_artists: Vec<TopArtistEntry>,
    pub top_albums: Vec<TopAlbumEntry>,
    /// the last twelve months, oldest first, this month last
    pub months: Vec<MonthMinutes>,
}

/// what was really heard where some device said, the song's length where nobody did, 200 s when even that's missing
pub fn heard_ms(event: &PlayEvent, songs: &HashMap<String, LibrarySong>) -> i64 {
    if event.play_time > 0 {
        event.play_time
    } else {
        songs.get(&event.song_id).and_then(|s| s.item.duration).unwrap_or(200).max(0) * 1000
    }
}

pub fn compute(events: &[PlayEvent], songs: &HashMap<String, LibrarySong>, today: NaiveDate, day_of: impl Fn(i64) -> NaiveDate) -> ListeningStats {
    let mut per_song: HashMap<&str, usize> = HashMap::new();
    let mut days: HashSet<NaiveDate> = HashSet::new();
    let mut month_ms: HashMap<(i32, u32), i64> = HashMap::new();
    let mut total_ms = 0;
    for event in events {
        let day = day_of(event.played_at);
        let ms = heard_ms(event, songs);
        *per_song.entry(event.song_id.as_str()).or_default() += 1;
        *month_ms.entry((day.year(), day.month())).or_default() += ms;
        days.insert(day);
        total_ms += ms;
    }

    let mut artists: HashMap<String, (Option<String>, usize)> = HashMap::new();
    let mut albums: HashMap<(String, String), usize> = HashMap::new();
    let mut top_songs = Vec::new();
    for (id, &plays) in &per_song {
        let Some(song) = songs.get(*id) else { continue };
        top_songs.push(TopSongEntry { song: song.item.clone(), plays });
        for artist in song.item.artists.iter().take(2) {
            let entry = artists.entry(artist.name.clone()).or_insert((artist.id.clone(), 0));
            entry.0 = entry.0.take().or_else(|| artist.id.clone());
            entry.1 += plays;
        }
        if let Some(album) = song.item.album.as_ref().filter(|a| !a.name.trim().is_empty()) {
            *albums.entry((album.name.clone(), song.item.artist_names())).or_default() += plays;
        }
    }
    top_songs.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.song.title.cmp(&b.song.title)));
    top_songs.truncate(TOP);
    let mut top_artists: Vec<TopArtistEntry> = artists.into_iter().map(|(name, (id, plays))| TopArtistEntry { name, id, plays }).collect();
    top_artists.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.name.cmp(&b.name)));
    top_artists.truncate(TOP);
    let mut top_albums: Vec<TopAlbumEntry> = albums.into_iter().map(|((name, artist), plays)| TopAlbumEntry { name, artist, plays }).collect();
    top_albums.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.name.cmp(&b.name)));
    top_albums.truncate(TOP);

    let (streak, best_streak) = streaks(&days, today);
    ListeningStats {
        plays: events.len(),
        minutes: total_ms / 60_000,
        days_listened: days.len(),
        streak,
        best_streak,
        top_songs,
        top_artists,
        top_albums,
        months: last_months(today, &month_ms),
    }
}

/// a whole year of listening, for the story told from the stats page
#[derive(Clone, Debug)]
pub struct YearRecap {
    pub year: i32,
    pub songs: usize,
    pub artists: usize,
    pub stats: ListeningStats,
    /// minutes heard at each hour of the day
    pub hours: [i64; 24],
    /// day of the month, short month name and minutes of the day with the most music
    pub best_day: Option<(u32, &'static str, i64)>,
}

/// this year, or in january the one that just ended. none while nothing was played in it
pub fn year_recap(events: &[PlayEvent], songs: &HashMap<String, LibrarySong>, now: NaiveDateTime, when: impl Fn(i64) -> NaiveDateTime) -> Option<YearRecap> {
    let of_year = |year: i32| events.iter().filter(|e| when(e.played_at).year() == year).cloned().collect::<Vec<_>>();
    let mut year = now.year();
    let mut played = Vec::new();
    if now.month() == 1 {
        played = of_year(year - 1);
        year -= i32::from(!played.is_empty());
    }
    if played.is_empty() {
        played = of_year(year);
    }
    if played.is_empty() {
        return None;
    }
    let mut hours = [0i64; 24];
    let mut days: HashMap<NaiveDate, i64> = HashMap::new();
    for event in &played {
        let at = when(event.played_at);
        let ms = heard_ms(event, songs);
        hours[at.hour() as usize] += ms;
        *days.entry(at.date()).or_default() += ms;
    }
    let ids: HashSet<&str> = played.iter().map(|e| e.song_id.as_str()).collect();
    let artists: HashSet<&str> = ids.iter().filter_map(|id| songs.get(*id)).filter_map(|s| s.item.artists.first()).map(|a| a.name.as_str()).collect();
    Some(YearRecap {
        year,
        songs: ids.len(),
        artists: artists.len(),
        best_day: days.iter().max_by_key(|(day, ms)| (**ms, **day)).map(|(day, ms)| (day.day(), MONTH_NAMES[day.month0() as usize], ms / 60_000)),
        hours: hours.map(|ms| ms / 60_000),
        stats: compute(&played, songs, now.date(), |ms| when(ms).date()),
    })
}

fn streaks(days: &HashSet<NaiveDate>, today: NaiveDate) -> (usize, usize) {
    let run_ending = |mut day: NaiveDate| {
        let mut n = 0;
        while days.contains(&day) {
            n += 1;
            let Some(before) = day.pred_opt() else { break };
            day = before;
        }
        n
    };
    let current = match today.pred_opt() {
        Some(yesterday) if !days.contains(&today) => run_ending(yesterday),
        _ => run_ending(today),
    };
    // a run is counted once, from the day that ends it
    let best = days.iter().filter(|d| d.succ_opt().is_none_or(|next| !days.contains(&next))).map(|d| run_ending(*d)).max().unwrap_or(0);
    (current, best)
}

fn last_months(today: NaiveDate, month_ms: &HashMap<(i32, u32), i64>) -> Vec<MonthMinutes> {
    let (mut year, mut month) = (today.year(), today.month());
    let mut out = Vec::with_capacity(MONTHS);
    for _ in 0..MONTHS {
        out.push(MonthMinutes {
            label: MONTH_NAMES[month as usize - 1].to_string(),
            minutes: month_ms.get(&(year, month)).copied().unwrap_or(0) / 60_000,
        });
        (year, month) = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::models::{AlbumRef, ArtistRef, SongItem};
    use chrono::{TimeZone, Utc};

    fn song(id: &str, artist: &str, album: &str, secs: i64) -> LibrarySong {
        LibrarySong {
            id: id.into(),
            item: SongItem {
                id: id.into(),
                title: id.into(),
                artists: vec![ArtistRef { name: artist.into(), id: None }],
                album: Some(AlbumRef { name: album.into(), id: String::new() }),
                duration: Some(secs),
                thumbnail: String::new(),
                explicit: false,
                music_video_type: None,
                source: None,
            },
            liked_at: None,
            last_played_at: None,
            play_count: 0,
            listened_ms: 0,
        }
    }

    fn at(y: i32, m: u32, d: u32) -> i64 {
        Utc.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap().timestamp_millis()
    }

    fn play(id: &str, when: i64, heard_ms: i64) -> PlayEvent {
        PlayEvent { song_id: id.into(), played_at: when, play_time: heard_ms }
    }

    fn day(ms: i64) -> NaiveDate {
        Utc.timestamp_millis_opt(ms).unwrap().date_naive()
    }

    fn library() -> HashMap<String, LibrarySong> {
        [song("astros", "Ciro", "27", 240), song("ruido", "Ciro", "27", 180), song("musica", "Soda Stereo", "Canción Animal", 300)]
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect()
    }

    #[test]
    fn the_recap_is_of_one_year_and_january_looks_back() {
        let when = |ms: i64| Utc.timestamp_millis_opt(ms).unwrap().naive_utc();
        let events = [play("astros", at(2025, 5, 1), 600_000), play("ruido", at(2026, 3, 2), 60_000), play("musica", at(2026, 3, 3), 120_000)];
        let recap = |now: i64| year_recap(&events, &library(), when(now), when);
        let this = recap(at(2026, 12, 27)).unwrap();
        assert_eq!((this.year, this.stats.plays, this.stats.minutes, this.songs, this.artists), (2026, 2, 3, 2, 2));
        assert_eq!((this.hours[12], this.best_day), (3, Some((3, "Mar", 2))));
        assert_eq!(recap(at(2027, 1, 10)).unwrap().year, 2026);
        assert_eq!(recap(at(2026, 1, 10)).unwrap().year, 2025);
        assert!(recap(at(2028, 6, 1)).is_none());
    }

    #[test]
    fn nothing_played_is_all_zero_and_twelve_empty_months() {
        let stats = compute(&[], &library(), NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(), day);
        assert_eq!((stats.plays, stats.minutes, stats.streak, stats.best_streak), (0, 0, 0, 0));
        assert!(stats.top_songs.is_empty() && stats.top_albums.is_empty());
        assert_eq!(stats.months.len(), 12);
        assert_eq!((stats.months[0].label.as_str(), stats.months[11].label.as_str()), ("Jan", "Dec"));
    }

    #[test]
    fn tops_count_plays_and_minutes_fall_back_to_the_length() {
        let events = [play("astros", at(2026, 12, 1), 60_000), play("astros", at(2026, 12, 2), 0), play("musica", at(2026, 12, 2), 0), play("ruido", at(2026, 11, 5), 0)];
        let stats = compute(&events, &library(), NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(), day);
        assert_eq!(stats.plays, 4);
        // 1 + 4 + 5 + 3 minutes
        assert_eq!(stats.minutes, 13);
        assert_eq!((stats.top_songs[0].song.id.as_str(), stats.top_songs[0].plays), ("astros", 2));
        assert_eq!((stats.top_artists[0].name.as_str(), stats.top_artists[0].plays), ("Ciro", 3));
        assert_eq!((stats.top_albums[0].name.as_str(), stats.top_albums[0].plays), ("27", 3));
        assert_eq!((stats.months[11].minutes, stats.months[10].minutes), (10, 3));
    }

    #[test]
    fn a_play_from_a_song_the_library_forgot_counts_without_breaking_the_tops() {
        let events = [play("gone", at(2026, 12, 3), 0)];
        let stats = compute(&events, &library(), NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(), day);
        assert_eq!((stats.plays, stats.minutes), (1, 3));
        assert!(stats.top_songs.is_empty());
    }

    #[test]
    fn streaks_count_days_in_a_row() {
        let days = [(12, 1), (12, 2), (12, 3), (12, 10), (12, 12), (12, 13)];
        let events: Vec<PlayEvent> = days.iter().map(|(m, d)| play("astros", at(2026, *m, *d), 60_000)).collect();
        // today (the 14th) has nothing yet, so the run up to yesterday still counts
        let stats = compute(&events, &library(), NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(), day);
        assert_eq!((stats.streak, stats.best_streak, stats.days_listened), (2, 3, 6));
        // a day skipped ends it
        let later = compute(&events, &library(), NaiveDate::from_ymd_opt(2026, 12, 16).unwrap(), day);
        assert_eq!(later.streak, 0);
    }

    #[test]
    fn months_cross_the_new_year() {
        let stats = compute(&[play("astros", at(2025, 12, 20), 120_000)], &library(), NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(), day);
        let labels: Vec<&str> = stats.months.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(&labels[9..], ["Dec", "Jan", "Feb"]);
        assert_eq!(stats.months[9].minutes, 2);
    }
}
