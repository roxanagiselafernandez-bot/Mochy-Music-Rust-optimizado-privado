// csv from exportify, soundiiz or a hand made sheet: find the columns by name, don't trust order

use super::ImportTrack;

/// reads a csv export into tracks. errors only when the file can't be understood at all.
pub fn parse(text: &str) -> Result<Vec<ImportTrack>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rows = parse_rows(text);
    let Some(header) = rows.first() else {
        return Err("The file is empty.".into());
    };

    let header: Vec<String> = header.iter().map(|h| normalize(h)).collect();
    let find = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));

    let title_i = find(&["track name", "song title", "title", "song", "name", "track"])
        .ok_or("There's no column with the song titles.")?;
    let artist_i = find(&["artist name(s)", "artist name", "artists", "artist", "artista", "artistes"])
        .ok_or("There's no column with the artists.")?;
    let album_i = find(&["album name", "album", "álbum", "albume"]);
    let duration_i = find(&["duration (ms)", "duration_ms", "duration", "duración", "duracion"]);
    let isrc_i = find(&["isrc", "isrc code", "isrc_code"]);
    let duration_is_ms = duration_i
        .and_then(|i| header.get(i))
        .map(|h| h.contains("ms"))
        .unwrap_or(false);

    let mut out = Vec::new();
    for row in rows.iter().skip(1) {
        let cell = |i: Option<usize>| i.and_then(|i| row.get(i)).map(|s| s.trim()).unwrap_or("");
        let title = cell(Some(title_i));
        if title.is_empty() {
            continue;
        }
        let artist = cell(Some(artist_i));
        let duration = parse_duration(cell(duration_i), duration_is_ms);
        let isrc = {
            let v = cell(isrc_i).to_ascii_uppercase();
            let clean: String = v.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
            (clean.len() == 12).then_some(clean)
        };
        out.push(ImportTrack {
            title: title.to_string(),
            artist: artist.to_string(),
            album: Some(cell(album_i).to_string()).filter(|s| !s.is_empty()),
            duration_ms: duration,
            isrc,
        });
    }

    if out.is_empty() {
        return Err("The file has no songs in it.".into());
    }
    Ok(out)
}

fn normalize(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('\u{feff}')
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// a duration cell is milliseconds when the column says so, seconds when it's small, else ms
fn parse_duration(raw: &str, is_ms: bool) -> Option<u32> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let n: u32 = digits.parse().ok()?;
    if n == 0 {
        return None;
    }
    if is_ms || n >= 3600 {
        Some(n)
    } else {
        Some(n * 1000)
    }
}

/// rfc4180 enough for exports: quotes, doubled quotes, commas and newlines inside quotes
fn parse_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                push_row(&mut rows, &mut row);
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        push_row(&mut rows, &mut row);
    }
    rows
}

fn push_row(rows: &mut Vec<Vec<String>>, row: &mut Vec<String>) {
    let filled = std::mem::take(row);
    if filled.iter().any(|c| !c.trim().is_empty()) {
        rows.push(filled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPORTIFY: &str = "Track URI,Track Name,Artist Name(s),Album Name,Duration (ms),ISRC\n\
spotify:track:1,Astros,\"Ciro y los Persas\",27,221000,ARF000000001\n\
spotify:track:2,\"Vas a Bailar\",\"Ciro y los Persas, Otro\",27,233000,\n";

    #[test]
    fn reads_exportify_columns_in_any_order() {
        let tracks = parse(EXPORTIFY).expect("parsea");
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "Astros");
        assert_eq!(tracks[0].artist, "Ciro y los Persas");
        assert_eq!(tracks[0].album.as_deref(), Some("27"));
        assert_eq!(tracks[0].duration_ms, Some(221_000));
        assert_eq!(tracks[0].isrc.as_deref(), Some("ARF000000001"));
        assert_eq!(tracks[1].isrc, None);
        assert!(tracks[1].artist.contains(','));
    }

    #[test]
    fn handles_bom_and_quoted_newlines() {
        let text = "\u{feff}Title,Artist\n\"Con\nsalto\",\"Alguien\"\n";
        let tracks = parse(text).expect("parsea");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Con\nsalto");
    }

    #[test]
    fn seconds_column_becomes_milliseconds() {
        let text = "Title,Artist,Duration\nTema,Alguien,215\n";
        let tracks = parse(text).expect("parsea");
        assert_eq!(tracks[0].duration_ms, Some(215_000));
    }

    #[test]
    fn missing_title_column_is_an_error() {
        assert!(parse("Foo,Bar\n1,2\n").is_err());
    }

    #[test]
    fn empty_rows_are_skipped() {
        let text = "Title,Artist\nTema,Uno\n,,\n";
        let tracks = parse(text).expect("parsea");
        assert_eq!(tracks.len(), 1);
    }
}
