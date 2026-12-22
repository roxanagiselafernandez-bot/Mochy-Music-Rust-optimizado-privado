// turning "song by artist" from another service into the right youtube song.
// the scoring is the same one the search page uses, so a match here behaves like a match there.

use std::collections::HashSet;

use crate::youtube::models::{SongItem, YTItem};
use crate::youtube::search::{score_candidate, search_words, Candidate};

use super::ImportTrack;

/// below this the candidate is a different song that happens to share words
pub const DEFAULT_MIN_SCORE: i64 = 60;
/// seconds of slack before a candidate counts as another version (edit, live, extended)
pub const DEFAULT_TOLERANCE_S: i64 = 8;

/// the text sent to the youtube search
pub fn query_for(track: &ImportTrack) -> String {
    let mut q = format!("{} {}", track.title.trim(), track.artist.trim());
    if let Some(album) = track.album.as_deref().filter(|a| a.len() < 40) {
        if !album.is_empty() && !q.to_lowercase().contains(&album.to_lowercase()) {
            q.push(' ');
            q.push_str(album);
        }
    }
    q.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// the best song among the search candidates, or none when nothing is close enough
pub fn best_song(
    candidates: &[Candidate],
    track: &ImportTrack,
    min_score: i64,
    tolerance_s: i64,
) -> Option<SongItem> {
    let query = query_for(track);
    let q_words = search_words(&query);
    if q_words.is_empty() {
        return None;
    }
    let q_phrase = q_words.join(" ");
    let q_set: HashSet<&str> = q_words.iter().map(String::as_str).collect();
    let wanted = track.duration_ms.map(|ms| (ms / 1000) as i64);

    let mut seen: HashSet<&str> = HashSet::new();
    let mut best: Option<(i64, SongItem)> = None;

    for candidate in candidates {
        let YTItem::Song(song) = &candidate.item else { continue };
        if !seen.insert(song.id.as_str()) {
            continue;
        }
        let score = score_candidate(candidate, &q_words, &q_phrase, &q_set, false, false, false);
        if score < min_score {
            continue;
        }
        if let (Some(want), Some(have)) = (wanted, song.duration) {
            if (want - have).abs() > tolerance_s {
                continue;
            }
        }
        if best.as_ref().is_none_or(|(top, _)| score > *top) {
            best = Some((score, song.clone()));
        }
    }

    best.map(|(_, song)| song)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::models::{ArtistRef, AlbumRef};

    fn song(id: &str, title: &str, duration: i64) -> SongItem {
        SongItem {
            id: id.to_string(),
            title: title.to_string(),
            artists: vec![ArtistRef { name: "Ciro y los Persas".into(), id: Some("a".into()) }],
            album: Some(AlbumRef { name: "27".into(), id: "b".into() }),
            duration: Some(duration),
            thumbnail: String::new(),
            explicit: false,
            music_video_type: Some("MUSIC_VIDEO_TYPE_ATV".into()),
            source: None,
        }
    }

    fn candidate(id: &str, title: &str, duration: i64) -> Candidate {
        Candidate {
            item: YTItem::Song(song(id, title, duration)),
            order: 0,
            from_card: false,
            popularity: 1000,
        }
    }

    #[test]
    fn query_has_title_artist_and_album() {
        let t = ImportTrack {
            title: "Astros".into(),
            artist: "Ciro y los Persas".into(),
            album: Some("27".into()),
            ..Default::default()
        };
        assert_eq!(query_for(&t), "Astros Ciro y los Persas 27");
    }

    #[test]
    fn query_skips_duplicate_album() {
        let t = ImportTrack {
            title: "Astros".into(),
            artist: "Ciro y los Persas".into(),
            album: Some("Ciro y los Persas".into()),
            ..Default::default()
        };
        assert_eq!(query_for(&t), "Astros Ciro y los Persas");
    }

    #[test]
    fn picks_the_candidate_with_the_right_length() {
        let t = ImportTrack {
            title: "Astros".into(),
            artist: "Ciro y los Persas".into(),
            duration_ms: Some(221_000),
            ..Default::default()
        };
        let cands = vec![candidate("wrong", "Astros (en vivo)", 400), candidate("right", "Astros", 221)];
        let got = best_song(&cands, &t, i64::MIN, DEFAULT_TOLERANCE_S).expect("hay match");
        assert_eq!(got.id, "right");
    }

    #[test]
    fn rejects_when_only_a_far_length_exists() {
        let t = ImportTrack {
            title: "Astros".into(),
            artist: "Ciro y los Persas".into(),
            duration_ms: Some(221_000),
            ..Default::default()
        };
        let cands = vec![candidate("live", "Astros", 600)];
        assert!(best_song(&cands, &t, i64::MIN, DEFAULT_TOLERANCE_S).is_none());
    }

    #[test]
    fn never_returns_the_same_id_twice() {
        let t = ImportTrack::new("Astros", "Ciro y los Persas");
        let cands = vec![candidate("same", "Astros", 221), candidate("same", "Astros", 221)];
        let got = best_song(&cands, &t, i64::MIN, DEFAULT_TOLERANCE_S).expect("hay match");
        assert_eq!(got.id, "same");
    }

    #[test]
    fn empty_query_is_no_match() {
        let t = ImportTrack::default();
        let cands = vec![candidate("x", "Astros", 221)];
        assert!(best_song(&cands, &t, i64::MIN, DEFAULT_TOLERANCE_S).is_none());
    }
}
