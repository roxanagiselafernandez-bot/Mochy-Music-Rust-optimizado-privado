// the whole import: read a list of songs, find each one on youtube music, and put the ones that
// matched into a new playlist. everything that needs the network goes through the innertube client
// the app already owns, so there is no second http stack and no extra domain to trust.

use std::collections::HashSet;
use std::path::Path;

use crate::library::{new_playlist_id, Library};
use crate::youtube::innertube::InnerTube;
use crate::youtube::models::SongItem;
use crate::youtube::search::Candidate;

use super::match_yt::{best_song, query_for, DEFAULT_MIN_SCORE, DEFAULT_TOLERANCE_S};
use super::{csv, spotify, youtube, ImportReport, ImportTrack};

const DESCRIPTION: &str = "Imported";
/// second chance threshold: keeps an import from dropping the only version youtube has
const LOOSE_MIN_SCORE: i64 = 30;

/// a csv from exportify, soundiiz or a hand made sheet
pub async fn from_csv(library: &Library, innertube: &InnerTube, path: &Path) -> Result<ImportReport, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("Couldn't read the file: {e}"))?;
    let tracks = csv::parse(&raw)?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported playlist")
        .to_string();
    save(library, innertube, name, tracks).await
}

/// a pasted link, from youtube or spotify
pub async fn from_link(library: &Library, innertube: &InnerTube, url: &str) -> Result<ImportReport, String> {
    if youtube::playlist_id(url).is_none() {
        return from_spotify(library, innertube, url).await;
    }
    let (name, mut songs) = youtube::fetch(innertube, url).await?;
    if songs.is_empty() {
        return Err("That playlist is empty or private.".into());
    }
    let mut seen: HashSet<String> = HashSet::new();
    songs.retain(|s| seen.insert(s.id.clone()));
    let total = songs.len();
    Ok(write(library, name, songs, total, Vec::new()).await)
}

/// a public spotify link, read through its embed page so nobody has to log in
pub async fn from_spotify(library: &Library, innertube: &InnerTube, url: &str) -> Result<ImportReport, String> {
    let playlist = spotify::fetch(&innertube.http, url).await?;
    // the embed's cover lives on i.scdn.co, a domain the app doesn't talk to: the songs' covers stand in
    save(library, innertube, playlist.name, playlist.tracks).await
}

/// find every track, then write the new playlist. a track that already matched isn't searched twice.
async fn save(
    library: &Library,
    innertube: &InnerTube,
    name: String,
    tracks: Vec<ImportTrack>,
) -> Result<ImportReport, String> {
    let total = tracks.len();
    let mut songs = Vec::new();
    let mut unmatched = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for track in tracks {
        match find(innertube, &track).await {
            Some(song) if seen.insert(song.id.clone()) => songs.push(song),
            _ => unmatched.push(track),
        }
    }

    if songs.is_empty() {
        return Err(format!(
            "None of the {total} songs were found on YouTube Music."
        ));
    }

    Ok(write(library, name, songs, total, unmatched).await)
}

async fn write(library: &Library, name: String, songs: Vec<SongItem>, total: usize, unmatched: Vec<ImportTrack>) -> ImportReport {
    let id = new_playlist_id();
    let playlist = library
        .create_playlist(id, name, Some(DESCRIPTION.to_string()), None)
        .await;
    let matched = songs.len();
    library.add_all_to_playlist(songs, &playlist.id).await;

    ImportReport {
        playlist_name: playlist.name,
        playlist_id: playlist.id,
        total,
        matched,
        unmatched,
    }
}

/// one search, one answer. the album version is tried second because the plain one is often a video.
async fn find(innertube: &InnerTube, track: &ImportTrack) -> Option<SongItem> {
    let mut queries = vec![query_for(track)];
    if let Some(album) = track.album.as_deref().filter(|a| !a.is_empty()) {
        let second = format!("{} {} {}", track.title.trim(), track.artist.trim(), album);
        if second != queries[0] {
            queries.push(second);
        }
    }

    for query in queries {
        if query.trim().is_empty() {
            continue;
        }
        let Ok(result) = innertube.search(&query, "songs").await else { continue };
        let candidates: Vec<Candidate> = result
            .items
            .into_iter()
            .enumerate()
            .map(|(order, item)| Candidate { item, order, from_card: false, popularity: 0 })
            .collect();
        if let Some(song) = best_song(&candidates, track, DEFAULT_MIN_SCORE, DEFAULT_TOLERANCE_S) {
            return Some(song);
        }
        // a cover or a live take is better than dropping the song, but only if it's clearly it
        if let Some(song) = best_song(&candidates, track, LOOSE_MIN_SCORE, DEFAULT_TOLERANCE_S) {
            return Some(song);
        }
    }
    None
}



#[cfg(test)]
mod tests {
    use super::*;

    // a real public playlist, with more than one page, into a throwaway library
    #[tokio::test]
    #[ignore]
    async fn live_youtube_import_brings_every_page() {
        let url = std::env::var("MOCHY_YT_IMPORT_URL").expect("MOCHY_YT_IMPORT_URL");
        let dir = std::env::temp_dir().join(format!("mochy-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let library = Library::open(dir.join("Library.json"));
        let report = from_link(&library, &InnerTube::new(), &url).await.expect("import");
        println!("\"{}\": {} of {}", report.playlist_name, report.matched, report.total);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(report.matched > 100, "only {} songs", report.matched);
    }

    // the acceptance check from the spec, against the real services: a public spotify playlist
    // into a throwaway library. MOCHY_IMPORT_URL picks another playlist.
    #[tokio::test]
    #[ignore]
    async fn live_spotify_import_reaches_ninety_percent() {
        let url = std::env::var("MOCHY_IMPORT_URL")
            .unwrap_or_else(|_| "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into());
        let dir = std::env::temp_dir().join(format!("mochy-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let library = Library::open(dir.join("Library.json"));
        let innertube = InnerTube::new();

        let report = from_spotify(&library, &innertube, &url).await.expect("import");
        println!("\"{}\": {} of {} ({:.0}%)", report.playlist_name, report.matched, report.total, report.ratio() * 100.0);
        for t in &report.unmatched {
            println!("  missing: {} - {}", t.title, t.artist);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(report.ratio() >= 0.9, "only {:.0}% matched", report.ratio() * 100.0);
    }
}
