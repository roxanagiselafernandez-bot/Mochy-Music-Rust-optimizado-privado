// a public youtube or youtube music playlist: its songs already are youtube's, so nothing is searched

use url::Url;

use crate::youtube::innertube::InnerTube;
use crate::youtube::models::SongItem;

/// the playlist id out of a link. private lists and endless radios are refused, they can't be read whole.
pub fn playlist_id(link: &str) -> Option<String> {
    let url = Url::parse(link.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    if !matches!(url.host_str()?, "music.youtube.com" | "www.youtube.com" | "youtube.com" | "m.youtube.com" | "youtu.be") {
        return None;
    }
    let id = match url.query_pairs().find(|(k, _)| k == "list") {
        Some((_, v)) => v.into_owned(),
        None => url.path().strip_prefix("/browse/VL")?.to_string(),
    };
    let readable = id.len() >= 12
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && (!id.starts_with("RD") || id.starts_with("RDCLAK"));
    readable.then_some(id)
}

/// the name and every song, page after page
pub async fn fetch(innertube: &InnerTube, link: &str) -> Result<(String, Vec<SongItem>), String> {
    let id = playlist_id(link).ok_or("That link isn't a public playlist.")?;
    let page = innertube.playlist(&id).await?;
    let mut songs = page.songs;
    let mut next = page.continuation;
    while let Some(token) = next.take() {
        let (more, after) = innertube.playlist_continuation(&token).await?;
        if more.is_empty() {
            break;
        }
        songs.extend(more);
        next = after.filter(|t| *t != token);
    }
    Ok((page.playlist.title, songs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_playlist_links() {
        let id = "PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf";
        for link in [
            format!("https://music.youtube.com/playlist?list={id}"),
            format!("  https://music.youtube.com/playlist?list={id}&si=abc  "),
            format!("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list={id}&index=2"),
            format!("https://youtu.be/dQw4w9WgXcQ?list={id}"),
            format!("https://music.youtube.com/browse/VL{id}"),
        ] {
            assert_eq!(playlist_id(&link).as_deref(), Some(id), "{link}");
        }
    }

    #[test]
    fn refuses_what_cannot_be_read_whole() {
        for link in [
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/playlist?list=LM",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVMdQw4w9WgXcQ",
            "https://example.com/playlist?list=PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf",
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
        ] {
            assert_eq!(playlist_id(link), None, "{link}");
        }
    }
}
