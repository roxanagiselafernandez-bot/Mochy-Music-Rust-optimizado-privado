// a playlist as an .m3u file any player can open: youtube songs point at music.youtube.com, local files at their path
use crate::youtube::models::SongItem;

pub fn to_m3u(songs: &[SongItem], local_path: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::from("#EXTM3U\n");
    for song in songs {
        let target = match song.source.as_deref() {
            None => Some(format!("https://music.youtube.com/watch?v={}", song.id)),
            Some("local") => local_path(&song.id),
            Some(_) => None, // lives on a paired device, nothing this computer can point at
        };
        let Some(target) = target else { continue };
        let artist = song.artist_names();
        let name = if artist.is_empty() { song.title.clone() } else { format!("{} - {}", artist, song.title) };
        out.push_str(&format!("#EXTINF:{},{}\n{}\n", song.duration.unwrap_or(-1), one_line(&name), target));
    }
    out
}

// a name that is safe as a file name on every system
pub fn file_name(playlist: &str) -> String {
    let clean: String = playlist
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_end_matches('.').to_string();
    format!("{}.m3u", if clean.is_empty() { "playlist".into() } else { clean })
}

fn one_line(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::models::ArtistRef;

    fn song(id: &str, title: &str, artist: &str, secs: Option<i64>, source: Option<&str>) -> SongItem {
        SongItem {
            id: id.into(),
            title: title.into(),
            artists: if artist.is_empty() { vec![] } else { vec![ArtistRef { name: artist.into(), id: None }] },
            album: None,
            duration: secs,
            thumbnail: String::new(),
            explicit: false,
            music_video_type: None,
            source: source.map(Into::into),
        }
    }

    #[test]
    fn youtube_and_local_songs_become_playable_lines() {
        let songs = vec![
            song("abc123", "Song A", "Band", Some(200), None),
            song("loc1", "Home Demo", "", None, Some("local")),
            song("dev9", "On Phone", "X", Some(10), Some("link:phone")),
            song("loc2", "Gone", "Y", Some(5), Some("local")),
        ];
        let m3u = to_m3u(&songs, |id| (id == "loc1").then(|| r"C:\Music\demo.flac".to_string()));
        assert_eq!(
            m3u,
            "#EXTM3U\n#EXTINF:200,Band - Song A\nhttps://music.youtube.com/watch?v=abc123\n#EXTINF:-1,Home Demo\nC:\\Music\\demo.flac\n"
        );
    }

    #[test]
    fn a_title_with_a_line_break_stays_on_one_line() {
        let m3u = to_m3u(&[song("a", "Two\nLines", "B", Some(1), None)], |_| None);
        assert!(m3u.contains("#EXTINF:1,B - Two Lines\n"));
    }

    #[test]
    fn file_names_drop_characters_windows_refuses() {
        assert_eq!(file_name("Road: Trip / 2024?"), "Road_ Trip _ 2024_.m3u");
        assert_eq!(file_name("  ..  "), "playlist.m3u");
    }
}
