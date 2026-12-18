use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AudioQuality {
    Standard,
    #[default]
    ExHigh,
    Lossless,
    HiRes,
}

impl AudioQuality {
    pub const ALL: [AudioQuality; 4] = [
        AudioQuality::Standard,
        AudioQuality::ExHigh,
        AudioQuality::Lossless,
        AudioQuality::HiRes,
    ];

    pub fn api_level(self) -> &'static str {
        match self {
            AudioQuality::Standard => "standard",
            AudioQuality::ExHigh => "exhigh",
            AudioQuality::Lossless => "lossless",
            AudioQuality::HiRes => "hires",
        }
    }

    pub fn fallback_chain(self) -> &'static [AudioQuality] {
        match self {
            AudioQuality::HiRes => &[
                AudioQuality::HiRes,
                AudioQuality::Lossless,
                AudioQuality::ExHigh,
                AudioQuality::Standard,
            ],
            AudioQuality::Lossless => &[
                AudioQuality::Lossless,
                AudioQuality::ExHigh,
                AudioQuality::Standard,
            ],
            AudioQuality::ExHigh => &[AudioQuality::ExHigh, AudioQuality::Standard],
            AudioQuality::Standard => &[AudioQuality::Standard],
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (AudioQuality::Standard, true) => "Standard 128K",
            (AudioQuality::Standard, false) => "标准 128K",
            (AudioQuality::ExHigh, true) => "HQ 320K",
            (AudioQuality::ExHigh, false) => "极高 320K",
            (AudioQuality::Lossless, true) => "Lossless FLAC",
            (AudioQuality::Lossless, false) => "无损 FLAC",
            (AudioQuality::HiRes, true) => "Hi-Res 24bit",
            (AudioQuality::HiRes, false) => "Hi-Res 臻品",
        }
    }

    pub fn short_badge(self) -> &'static str {
        match self {
            AudioQuality::Standard => "128K",
            AudioQuality::ExHigh => "HQ",
            AudioQuality::Lossless => "SQ",
            AudioQuality::HiRes => "HR",
        }
    }

    pub fn from_api_level(level: &str) -> Self {
        match level {
            "hires" | "jymaster" | "sky" | "jyeffect" => AudioQuality::HiRes,
            "lossless" => AudioQuality::Lossless,
            "exhigh" => AudioQuality::ExHigh,
            _ => AudioQuality::Standard,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PlayMode {
    #[default]
    ListLoop,
    SingleLoop,
    Shuffle,
    Order,
}

impl PlayMode {
    pub fn next(self) -> Self {
        match self {
            PlayMode::ListLoop => PlayMode::SingleLoop,
            PlayMode::SingleLoop => PlayMode::Shuffle,
            PlayMode::Shuffle => PlayMode::Order,
            PlayMode::Order => PlayMode::ListLoop,
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (PlayMode::ListLoop, true) => "Loop All",
            (PlayMode::ListLoop, false) => "列表循环",
            (PlayMode::SingleLoop, true) => "Repeat One",
            (PlayMode::SingleLoop, false) => "单曲循环",
            (PlayMode::Shuffle, true) => "Shuffle",
            (PlayMode::Shuffle, false) => "随机播放",
            (PlayMode::Order, true) => "Sequential",
            (PlayMode::Order, false) => "顺序播放",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<Box<crate::local::FileTrack>>,
    pub id: u64,
    pub name: String,
    pub artists: String,
    pub artist_id: u64,
    pub album: String,
    pub album_id: u64,
    pub cover_url: String,
    pub duration_ms: u64,
    /// NetEase fee: 1 = VIP, 4 = Paid album, 8 = Free low-bitrate / VIP high-bitrate, 0 = Free
    pub fee: i64,
    #[serde(default)]
    pub is_cloud: bool,
}

impl Track {
    pub fn is_vip(&self) -> bool {
        self.fee == 1 || self.fee == 4
    }

    pub fn duration_secs(&self) -> f64 {
        self.duration_ms as f64 / 1000.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: u64,
    pub name: String,
    pub cover_url: String,
    pub track_count: u64,
    pub play_count: u64,
    pub creator: String,
    pub update_freq: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistDetail {
    pub summary: PlaylistSummary,
    pub description: String,
    pub tracks: Vec<Track>,
    pub remaining: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumSummary {
    pub id: u64,
    pub name: String,
    pub artist: String,
    pub cover_url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtistSummary {
    pub id: u64,
    pub name: String,
    pub cover_url: String,
    pub music_size: u64,
    pub album_size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
    pub trans: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentItem {
    pub user: String,
    pub content: String,
    pub liked_count: u64,
    pub time_str: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UserProfile {
    pub uid: u64,
    pub nickname: String,
    pub avatar_url: String,
    pub vip_type: i64,
    pub red_vip_level: i64,
    pub level: u64,
    pub listen_songs: u64,
}

impl UserProfile {
    pub fn is_vip(&self) -> bool {
        self.vip_type > 0 || self.red_vip_level > 0
    }
}

#[derive(Clone, Debug)]
pub struct SongStreamInfo {
    pub url: String,
    pub bitrate: u64,
    pub level: String,
    pub format: String,
    pub is_trial: bool,
    pub valid_until: u64,
    pub offline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QrPollState {
    Expired,
    Waiting,
    Confirming { nickname: String },
    Authorized { cookie: String },
}

#[derive(Clone, Debug)]
pub struct HotSearchItem {
    pub keyword: String,
    pub content: String,
    pub score: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    Song,
    Playlist,
    Artist,
    Album,
}

impl SearchKind {
    pub const ALL: [SearchKind; 4] = [
        SearchKind::Song,
        SearchKind::Playlist,
        SearchKind::Artist,
        SearchKind::Album,
    ];

    pub fn api_type(self) -> u32 {
        match self {
            SearchKind::Song => 1,
            SearchKind::Playlist => 1000,
            SearchKind::Artist => 100,
            SearchKind::Album => 10,
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (SearchKind::Song, true) => "Songs",
            (SearchKind::Song, false) => "单曲",
            (SearchKind::Playlist, true) => "Playlists",
            (SearchKind::Playlist, false) => "歌单",
            (SearchKind::Artist, true) => "Artists",
            (SearchKind::Artist, false) => "歌手",
            (SearchKind::Album, true) => "Albums",
            (SearchKind::Album, false) => "专辑",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SearchResults {
    pub songs: Vec<Track>,
    pub playlists: Vec<PlaylistSummary>,
    pub artists: Vec<ArtistSummary>,
    pub albums: Vec<AlbumSummary>,
}

impl SearchResults {
    pub fn append(&mut self, page: Self) -> usize {
        fn extend_unique<Item>(list: &mut Vec<Item>, page: Vec<Item>, id: impl Fn(&Item) -> u64) -> usize {
            let mut known: std::collections::HashSet<_> = list.iter().map(&id).collect();
            let before = list.len();
            list.extend(page.into_iter().filter(|item| known.insert(id(item))));
            list.len() - before
        }
        extend_unique(&mut self.songs, page.songs, |item| item.id)
            + extend_unique(&mut self.playlists, page.playlists, |item| item.id)
            + extend_unique(&mut self.artists, page.artists, |item| item.id)
            + extend_unique(&mut self.albums, page.albums, |item| item.id)
    }

    pub fn len(&self) -> usize {
        self.songs.len() + self.playlists.len() + self.artists.len() + self.albums.len()
    }
}

pub fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let inner = tag.trim();
    let (min_str, rest) = inner.split_once(':')?;
    let mins: u64 = min_str.trim().parse().ok()?;
    let (sec_str, frac_str) = if let Some((s, f)) = rest.split_once('.') {
        (s, f)
    } else if let Some((s, f)) = rest.split_once(':') {
        (s, f)
    } else {
        (rest, "0")
    };
    let secs: u64 = sec_str.trim().parse().ok()?;
    let frac_trim = frac_str.trim();
    let ms = match frac_trim.len() {
        0 => 0,
        1 => frac_trim.parse::<u64>().ok()? * 100,
        2 => frac_trim.parse::<u64>().ok()? * 10,
        _ => frac_trim.get(..3)?.parse::<u64>().ok()?,
    };
    mins.checked_mul(60_000)?.checked_add(secs.checked_mul(1000)?)?.checked_add(ms)
}

fn parse_raw_lrc(raw: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close];
            if let Some(ms) = parse_lrc_timestamp(tag) {
                stamps.push(ms);
                rest = rest[close + 1..].trim_start();
            } else {
                // Metadata tag like [ar:...] or [ti:...]
                stamps.clear();
                break;
            }
        }
        if stamps.is_empty() {
            continue;
        }
        let text = rest.trim().to_string();
        if text.is_empty() {
            continue;
        }
        for ms in stamps {
            out.push((ms, text.clone()));
        }
    }
    out.sort_by_key(|(ms, _)| *ms);
    out
}

pub fn parse_bilingual_lyrics(lrc: &str, tlyric: Option<&str>) -> Vec<LyricLine> {
    let main_lines = parse_raw_lrc(lrc);
    let trans_lines = tlyric.map(parse_raw_lrc).unwrap_or_default();

    main_lines
        .into_iter()
        .map(|(time_ms, text)| {
            let trans = trans_lines
                .iter()
                .filter(|(tms, _)| tms.abs_diff(time_ms) <= 150)
                .min_by_key(|(tms, _)| tms.abs_diff(time_ms))
                .map(|(_, t)| t.clone());
            LyricLine {
                time_ms,
                text,
                trans,
            }
        })
        .collect()
}

pub fn format_duration(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "00:00".to_string();
    }
    let total = secs.floor() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}

pub fn format_play_count(count: u64, english: bool) -> String {
    if english {
        if count >= 1_000_000 {
            format!("{:.1}M", count as f64 / 1_000_000.0)
        } else if count >= 1_000 {
            format!("{:.1}K", count as f64 / 1_000.0)
        } else {
            count.to_string()
        }
    } else if count >= 100_000_000 {
        format!("{:.1}亿", count as f64 / 100_000_000.0)
    } else if count >= 10_000 {
        format!("{:.1}万", count as f64 / 10_000.0)
    } else {
        count.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_pages_keep_order_and_drop_duplicates() {
        let page = |first, last| SearchResults {
            albums: (first..=last).map(|id| AlbumSummary {
                id, name: id.to_string(), artist: String::new(), size: 0, cover_url: String::new(),
            }).collect(),
            ..Default::default()
        };
        let mut result = page(1, 40);
        assert_eq!(result.append(page(40, 80)), 40);
        assert_eq!(result.albums[40].id, 41);
        assert_eq!(result.append(page(1, 40)), 0);
        assert_eq!(result.len(), 80);
    }

    #[test]
    fn parses_bilingual_synced_lyrics() {
        let lrc = "[00:01.20]First line\n[00:12.345][00:45.00]Chorus line\n[ar:Artist]\n";
        let tr = "[00:01.22]第一行\n[00:12.35]副歌\n";
        let parsed = parse_bilingual_lyrics(lrc, Some(tr));
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].time_ms, 1200);
        assert_eq!(parsed[0].text, "First line");
        assert_eq!(parsed[0].trans.as_deref(), Some("第一行"));
        assert_eq!(parsed[1].time_ms, 12345);
        assert_eq!(parsed[1].trans.as_deref(), Some("副歌"));
        assert_eq!(parsed[2].time_ms, 45000);
    }
}
