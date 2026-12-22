// the public embed page of a spotify playlist carries the whole track list as json in the html,
// so a pasted link needs no login and no api key. it stops at about a hundred songs, which the
// report tells the user.

use serde_json::Value;

use super::ImportTrack;

#[derive(Clone, Debug, Default)]
pub struct SpotifyPlaylist {
    pub name: String,
    pub cover: Option<String>,
    pub tracks: Vec<ImportTrack>,
}

/// reads https://open.spotify.com/embed/playlist/{id} into a playlist
pub fn parse_embed(html: &str) -> Result<SpotifyPlaylist, String> {
    let json = extract_next_data(html).ok_or("The page doesn't carry the playlist.")?;
    let root: Value = serde_json::from_str(json).map_err(|e| format!("Unreadable data: {e}"))?;

    let entity = root
        .pointer("/props/pageProps/state/data/entity")
        .or_else(|| root.pointer("/props/pageProps/state/data"))
        .ok_or("The playlist isn't on the page.")?;

    let name = entity
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Spotify playlist")
        .to_string();

    let cover = entity
        .pointer("/coverArt/sources/0/url")
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut tracks = Vec::new();
    if let Some(list) = entity.get("trackList").and_then(Value::as_array) {
        for item in list {
            let title = item.get("title").and_then(Value::as_str).unwrap_or("").trim();
            if title.is_empty() {
                continue;
            }
            let artist = item.get("subtitle").and_then(Value::as_str).unwrap_or("").trim();
            tracks.push(ImportTrack {
                title: title.to_string(),
                artist: artist.to_string(),
                album: None,
                duration_ms: item.get("duration").and_then(Value::as_u64).map(|d| d as u32),
                isrc: None,
            });
        }
    }

    if tracks.is_empty() {
        return Err("The playlist has no visible songs.".into());
    }
    Ok(SpotifyPlaylist { name, cover, tracks })
}

/// the json inside <script id="__NEXT_DATA__">…</script>
fn extract_next_data(html: &str) -> Option<&str> {
    let marker = html.find("__NEXT_DATA__")?;
    let after = &html[marker..];
    let start = after.find('>')? + 1;
    let body = &after[start..];
    let end = body.find("</script>")?;
    Some(body[..end].trim())
}

/// the playlist id out of a link, a share link or a spotify: uri. albums and tracks are refused.
pub fn playlist_id(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("spotify:playlist:") {
        r
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if !(lower.starts_with("https://open.spotify.com/") || lower.starts_with("http://open.spotify.com/")) {
            return None;
        }
        let at = lower.find("/playlist/")?;
        &trimmed[at + "/playlist/".len()..]
    };
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (id.len() >= 16).then_some(id)
}

const EMBED: &str = "https://open.spotify.com/embed/playlist/";
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

/// downloads and reads a public playlist. no login, no token, no api key.
pub async fn fetch(client: &reqwest::Client, url: &str) -> Result<SpotifyPlaylist, String> {
    let id = playlist_id(url).ok_or("That link isn't a Spotify playlist.")?;
    let response = client
        .get(format!("{EMBED}{id}"))
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("Couldn't open the playlist: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Spotify answered {e}"))?;
    let html = response
        .text()
        .await
        .map_err(|e| format!("Couldn't read the playlist: {e}"))?;
    parse_embed(&html)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<html><head></head><body>
<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"Ciro para el recital","coverArt":{"sources":[{"url":"https://i.scdn.co/image/abc"}]},"trackList":[{"title":"Astros","subtitle":"Ciro y los Persas","duration":221000,"uri":"spotify:track:1"},{"title":"Vas a Bailar","subtitle":"Ciro y los Persas","duration":233000,"uri":"spotify:track:2"}]}}}}}}</script>
</body></html>"#;

    #[test]
    fn reads_name_cover_and_tracks() {
        let pl = parse_embed(HTML).expect("parsea");
        assert_eq!(pl.name, "Ciro para el recital");
        assert_eq!(pl.cover.as_deref(), Some("https://i.scdn.co/image/abc"));
        assert_eq!(pl.tracks.len(), 2);
        assert_eq!(pl.tracks[0].title, "Astros");
        assert_eq!(pl.tracks[0].duration_ms, Some(221_000));
    }

    #[test]
    fn page_without_data_is_an_error() {
        assert!(parse_embed("<html><body>nada</body></html>").is_err());
    }

    #[test]
    fn empty_track_list_is_an_error() {
        let html = r#"<script id="__NEXT_DATA__">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"x","trackList":[]}}}}}}</script>"#;
        assert!(parse_embed(html).is_err());
    }

    #[test]
    fn id_comes_out_of_links_and_uris() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        assert_eq!(playlist_id(&format!("https://open.spotify.com/playlist/{id}")), Some(id.into()));
        assert_eq!(playlist_id(&format!("https://open.spotify.com/playlist/{id}?si=abc&pt=1")), Some(id.into()));
        assert_eq!(playlist_id(&format!("spotify:playlist:{id}")), Some(id.into()));
        assert_eq!(playlist_id(&format!("  https://open.spotify.com/intl-es/playlist/{id}  ")), Some(id.into()));
    }

    #[test]
    fn album_and_garbage_links_are_refused() {
        assert_eq!(playlist_id("https://open.spotify.com/album/37i9dQZF1DXcBWIGoYBM5M"), None);
        assert_eq!(playlist_id("https://example.com/playlist/37i9dQZF1DXcBWIGoYBM5M"), None);
        assert_eq!(playlist_id("https://open.spotify.com/playlist/corto"), None);
    }
}
