// importing a playlist from another service: read the list, then find each song on youtube music
//
// nothing here asks for a login: a csv the user exported, or the public embed page of a playlist,
// is enough. the network half lives in apply.rs and reuses the app's own innertube client.
// csv.rs, spotify.rs and match_yt.rs stay pure so they can be tested without a connection.

pub mod apply;
pub mod csv;
pub mod match_yt;
pub mod spotify;
pub mod youtube;

/// whether a pasted link is a playlist the app can bring in
pub fn is_playlist_link(link: &str) -> bool {
    spotify::playlist_id(link).is_some() || youtube::playlist_id(link).is_some()
}

/// one song as the other service describes it, before we look for it on youtube
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ImportTrack {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u32>,
    pub isrc: Option<String>,
}

impl ImportTrack {
    pub fn new(title: impl Into<String>, artist: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            artist: artist.into(),
            ..Self::default()
        }
    }
}

/// what the user sees when the import finishes
#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub playlist_id: String,
    pub playlist_name: String,
    pub total: usize,
    pub matched: usize,
    pub unmatched: Vec<ImportTrack>,
}

impl ImportReport {
    /// 0..1, or 1.0 for an empty playlist so the ui never divides by zero
    pub fn ratio(&self) -> f32 {
        if self.total == 0 {
            1.0
        } else {
            self.matched as f32 / self.total as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(total: usize, matched: usize) -> ImportReport {
        ImportReport { total, matched, ..ImportReport::default() }
    }

    #[test]
    fn ratio_of_empty_is_one() {
        assert_eq!(report(0, 0).ratio(), 1.0);
    }

    #[test]
    fn ratio_counts_matches() {
        assert!((report(4, 3).ratio() - 0.75).abs() < f32::EPSILON);
    }
}
