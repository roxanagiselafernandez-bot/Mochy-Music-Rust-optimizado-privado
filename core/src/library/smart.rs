// playlists made of rules instead of picked songs: every song the library knows is checked against
// the rules each time the playlist is shown, so it fills itself as you like and play things.
// pure on purpose, the library only hands it its songs and the clock.

use super::LibrarySong;
use serde::{Deserialize, Serialize};

/// where the list lives in Library.json, next to the playlists
pub const STORE_KEY: &str = "smartPlaylists";
/// smart playlists share the playlist pages, the prefix tells them apart
pub const ID_PREFIX: &str = "smart:";
/// a rule as wide as "liked" stays a playlist, not the whole library
const MAX_SONGS: usize = 500;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Rule {
    Liked,
    /// any of the song's artists, ignoring case
    Artist { name: String },
    PlayedAtLeast { times: usize },
    /// last played that many days ago or more, or never played at all
    NotPlayedFor { days: i64 },
    LongerThan { seconds: i64 },
    ShorterThan { seconds: i64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartPlaylist {
    pub id: String,
    pub name: String,
    /// a song has to pass every one of them
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub is_pinned: bool,
}

pub fn is_smart(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

impl Rule {
    pub fn matches(&self, song: &LibrarySong, now_ms: i64) -> bool {
        match self {
            Rule::Liked => song.liked_at.is_some(),
            Rule::Artist { name } => {
                let name = name.trim();
                !name.is_empty() && song.item.artists.iter().any(|a| a.name.trim().eq_ignore_ascii_case(name))
            }
            Rule::PlayedAtLeast { times } => song.play_count >= *times,
            Rule::NotPlayedFor { days } => song.last_played_at.is_none_or(|at| now_ms - at >= days * DAY_MS),
            Rule::LongerThan { seconds } => song.item.duration.is_some_and(|d| d > *seconds),
            Rule::ShorterThan { seconds } => song.item.duration.is_some_and(|d| d < *seconds),
        }
    }

    /// the words under the playlist's name
    pub fn describe(&self) -> String {
        match self {
            Rule::Liked => "Liked".into(),
            Rule::Artist { name } => format!("By {}", name.trim()),
            Rule::PlayedAtLeast { times } => format!("Played {times}+ times"),
            Rule::NotPlayedFor { days } => format!("Not played in {days} days"),
            Rule::LongerThan { seconds } => format!("Longer than {}", minutes(*seconds)),
            Rule::ShorterThan { seconds } => format!("Shorter than {}", minutes(*seconds)),
        }
    }
}

fn minutes(seconds: i64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl SmartPlaylist {
    pub fn describe(&self) -> String {
        let rules: Vec<String> = self.rules.iter().map(Rule::describe).collect();
        format!("Smart playlist · {}", rules.join(" · "))
    }

    /// the songs that pass every rule, most played first. no rules means no songs, never the whole library.
    pub fn evaluate<'a>(&self, songs: impl IntoIterator<Item = &'a LibrarySong>, now_ms: i64) -> Vec<&'a LibrarySong> {
        if self.rules.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<&LibrarySong> = songs.into_iter().filter(|s| self.rules.iter().all(|r| r.matches(s, now_ms))).collect();
        found.sort_by(|a, b| b.play_count.cmp(&a.play_count).then(b.last_played_at.cmp(&a.last_played_at)).then(a.id.cmp(&b.id)));
        found.truncate(MAX_SONGS);
        found
    }
}

/// the list as Library.json keeps it; anything unreadable counts as none rather than failing the library
pub fn read(raw: Option<&serde_json::Value>) -> Vec<SmartPlaylist> {
    raw.and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::models::{ArtistRef, SongItem};

    const NOW: i64 = 1_000 * DAY_MS;

    fn song(id: &str, artist: &str, secs: i64, plays: usize, last_day: Option<i64>, liked: bool) -> LibrarySong {
        LibrarySong {
            id: id.into(),
            item: SongItem {
                id: id.into(),
                title: id.into(),
                artists: vec![ArtistRef { name: artist.into(), id: None }],
                album: None,
                duration: Some(secs),
                thumbnail: String::new(),
                explicit: false,
                music_video_type: None,
                source: None,
            },
            liked_at: liked.then_some(1),
            last_played_at: last_day.map(|d| d * DAY_MS),
            play_count: plays,
            listened_ms: 0,
        }
    }

    fn ids(found: Vec<&LibrarySong>) -> Vec<&str> {
        found.into_iter().map(|s| s.id.as_str()).collect()
    }

    fn playlist(rules: Vec<Rule>) -> SmartPlaylist {
        SmartPlaylist { id: "smart:1".into(), name: "x".into(), rules, created_at: 0, is_pinned: false }
    }

    #[test]
    fn every_rule_has_to_pass() {
        let songs = [song("a", "Soda Stereo", 200, 3, Some(999), true), song("b", "Soda Stereo", 200, 3, Some(999), false), song("c", "Charly", 200, 3, Some(999), true)];
        let p = playlist(vec![Rule::Liked, Rule::Artist { name: "soda stereo ".into() }]);
        assert_eq!(ids(p.evaluate(&songs, NOW)), ["a"]);
    }

    #[test]
    fn not_played_for_counts_never_played_and_old_plays_only() {
        let songs = [song("never", "x", 200, 0, None, true), song("old", "x", 200, 1, Some(960), true), song("fresh", "x", 200, 1, Some(990), true)];
        let p = playlist(vec![Rule::NotPlayedFor { days: 30 }]);
        assert_eq!(ids(p.evaluate(&songs, NOW)), ["old", "never"]);
    }

    #[test]
    fn duration_and_play_count_bounds() {
        let songs = [song("short", "x", 100, 9, None, false), song("long", "x", 400, 2, None, false), song("edge", "x", 300, 5, None, false)];
        assert_eq!(ids(playlist(vec![Rule::LongerThan { seconds: 300 }]).evaluate(&songs, NOW)), ["long"]);
        assert_eq!(ids(playlist(vec![Rule::ShorterThan { seconds: 300 }]).evaluate(&songs, NOW)), ["short"]);
        assert_eq!(ids(playlist(vec![Rule::PlayedAtLeast { times: 5 }]).evaluate(&songs, NOW)), ["short", "edge"]);
    }

    #[test]
    fn no_rules_is_empty_not_everything() {
        let songs = [song("a", "x", 200, 1, None, true)];
        assert!(playlist(vec![]).evaluate(&songs, NOW).is_empty());
    }

    #[test]
    fn reads_back_what_it_wrote_and_survives_garbage() {
        let p = playlist(vec![Rule::Artist { name: "Ciro".into() }, Rule::NotPlayedFor { days: 7 }]);
        let raw = serde_json::to_value(vec![p.clone()]).unwrap();
        assert_eq!(read(Some(&raw)), vec![p]);
        assert!(read(Some(&serde_json::json!({"nope": 1}))).is_empty());
        assert!(read(None).is_empty());
    }

    #[test]
    fn describes_the_rules() {
        let p = playlist(vec![Rule::Liked, Rule::LongerThan { seconds: 330 }]);
        assert_eq!(p.describe(), "Smart playlist · Liked · Longer than 5:30");
    }
}
