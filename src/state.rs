use crate::ncm::models::{
    AlbumSummary, ArtistSummary, AudioQuality, CommentItem, HotSearchItem, LyricLine, PlayMode,
    PlaylistDetail, PlaylistSummary, QrPollState, SearchKind, SearchResults, SongStreamInfo,
    Track, UserProfile,
};
use crate::pinyin::SearchEditor;
use crate::store::{AppSettings, ThemeKind};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MainTab {
    Discover = 0,
    Search = 1,
    Library = 2,
    Playing = 3,
    Settings = 4,
}

impl MainTab {
    pub const ALL: [MainTab; 5] = [
        MainTab::Discover,
        MainTab::Search,
        MainTab::Library,
        MainTab::Playing,
        MainTab::Settings,
    ];

    pub fn from_index(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or(MainTab::Discover)
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (MainTab::Discover, true) => "Discover",
            (MainTab::Discover, false) => "发现",
            (MainTab::Search, true) => "Search",
            (MainTab::Search, false) => "搜索",
            (MainTab::Library, true) => "Library",
            (MainTab::Library, false) => "曲库",
            (MainTab::Playing, true) => "Playing",
            (MainTab::Playing, false) => "播放",
            (MainTab::Settings, true) => "Settings",
            (MainTab::Settings, false) => "设置",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayingRightView {
    Lyrics,
    Queue,
    Comments,
}

impl PlayingRightView {
    pub fn next(self) -> Self {
        match self {
            PlayingRightView::Lyrics => PlayingRightView::Queue,
            PlayingRightView::Queue => PlayingRightView::Comments,
            PlayingRightView::Comments => PlayingRightView::Lyrics,
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (PlayingRightView::Lyrics, true) => "Lyrics",
            (PlayingRightView::Lyrics, false) => "歌词",
            (PlayingRightView::Queue, true) => "Queue",
            (PlayingRightView::Queue, false) => "队列",
            (PlayingRightView::Comments, true) => "Comments",
            (PlayingRightView::Comments, false) => "热评",
        }
    }
}

#[derive(Clone, Debug)]
pub enum SubPage {
    Data,
    Sound,
    Lists(crate::lists::Panel),
    Metadata,
    Lyrics,
    Groups(crate::local::browse::Group, Vec<(String, usize)>),
    Local,
    Folders,
    Collection(String, Vec<Track>),
    Playlist(PlaylistDetail),
    Album(AlbumSummary, Vec<Track>),
    Artist(ArtistSummary, Vec<Track>),
    DailySongs(Vec<Track>),
    CloudDrive(Vec<Track>),
    RecentPlays(Vec<Track>),
    OfflineCache,
}

impl SubPage {
    pub fn title(&self, english: bool) -> String {
        match self {
            SubPage::Local => if english {
                "Local music · TF2"
            } else {
                "本地音乐 · TF2"
            }
            .into(),
            SubPage::Data => if english {
                "Listening & backup"
            } else {
                "收听与备份"
            }
            .into(),
            SubPage::Sound => if english {
                "Playback & sound"
            } else {
                "播放与音效"
            }
            .into(),
            SubPage::Lists(panel) => panel.title(english),
            SubPage::Metadata => if english {
                "Lyrics & artwork"
            } else {
                "歌词与封面"
            }
            .into(),
            SubPage::Lyrics => if english { "Lyrics" } else { "纯歌词" }.into(),
            SubPage::Groups(group, _) => group.label(english).into(),
            SubPage::Folders => if english {
                "Scan folders"
            } else {
                "扫描文件夹"
            }
            .into(),
            SubPage::Collection(title, _) => title.clone(),
            SubPage::Playlist(d) => d.summary.name.clone(),
            SubPage::Album(a, _) => a.name.clone(),
            SubPage::Artist(a, _) => a.name.clone(),
            SubPage::DailySongs(_) => {
                if english {
                    "Daily 30".into()
                } else {
                    "每日推荐".into()
                }
            }
            SubPage::CloudDrive(_) => {
                if english {
                    "Music Cloud Drive".into()
                } else {
                    "音乐云盘".into()
                }
            }
            SubPage::RecentPlays(_) => {
                if english {
                    "Recently Played".into()
                } else {
                    "最近播放".into()
                }
            }
            SubPage::OfflineCache => {
                if english {
                    "Offline Cache".into()
                } else {
                    "离线缓存".into()
                }
            }
        }
    }

    pub fn tracks(&self) -> Option<&[Track]> {
        match self {
            SubPage::Playlist(d) => Some(&d.tracks),
            SubPage::Album(_, t)
            | SubPage::Artist(_, t)
            | SubPage::DailySongs(t)
            | SubPage::CloudDrive(t)
            | SubPage::RecentPlays(t) => Some(t),
            SubPage::Collection(_, tracks) => Some(tracks),
            _ => None,
        }
    }
}

pub enum Overlay {
    AirPlay(Box<crate::airplay::Discovery>),
    Connecting(crate::airplay::Cast),
    History,
    Clean(u64, bool, u64),
    ClearCache,
    Logout,
    QrLogin {
        key: String,
        png_path: PathBuf,
        status_text: String,
        expired: bool,
    },
    Companion {
        url: String,
        png_path: PathBuf,
        status_text: String,
    },
    PlayerMenu,
    QualityPicker,
    SleepPicker,
    ThemePicker,
    SearchKeyboard,
}

pub enum WorkerMsg {
    Batched(u64,u64,Option<crate::matching::Corrections>),
    Prefetch(u64, usize, SongStreamInfo),
    Network(Option<String>),
    Match(u64, u64, crate::matching::Reply),
    Scanned(u64, std::io::Result<crate::local::Catalog>),
    FileAssets(u64, Vec<LyricLine>, Option<PathBuf>),
    MoreTracks(u64, usize, Result<Vec<Track>, String>),
    VerifiedLogin(String, Result<UserProfile, String>),
    DiscoverLoaded {
        personalized: Vec<PlaylistSummary>,
        toplists: Vec<PlaylistSummary>,
        daily_playlists: Vec<PlaylistSummary>,
        hot_search: Vec<HotSearchItem>,
    },
    ProfileLoaded {
        profile: Option<UserProfile>,
        created: Vec<PlaylistSummary>,
        subscribed: Vec<PlaylistSummary>,
        liked_ids: Vec<u64>,
    },
    SubPageLoaded(Result<SubPage, String>),
    SearchLoaded {
        query: String,
        kind: SearchKind,
        offset: u32,
        res: Result<SearchResults, String>,
    },
    PersonalFmLoaded(u64, Result<Vec<Track>, String>),
    StreamResolved {
        serial: u64,
        quality: AudioQuality,
        switching: bool,
        res: Result<SongStreamInfo, String>,
    },
    LyricsLoaded {
        serial: u64,
        lines: Option<Vec<LyricLine>>,
    },
    CommentsLoaded {
        serial: u64,
        comments: Option<Vec<CommentItem>>,
    },
    QrKeyReady(Result<(String, String), String>),
    QrPolled(String, Result<QrPollState, String>),
    LikeToggled {
        track_id: u64,
        liked: bool,
        ok: bool,
    },
}

#[derive(Clone, Debug)]
pub enum Msg {
    FolderPermission(PathBuf),
    PauseMatching,
    StopAfter(u8),
    Data(crate::personal::Data),
    ClearHistory,
    Sound(crate::transport::Change),
    OpenSound,
    CacheSort,
    OnlyAvailable,
    Clean(u64, bool),
    ConfirmClean,
    NetworkQuality,
    RetryLow,
    List(crate::lists::Command),
    Metadata,
    Edit(crate::matching::Edit),
    Browse(crate::local::browse::Group),
    Filter(crate::local::browse::Filter),
    LocalSearch,
    Hide(u64),
    Page(i8),
    QueuePage(i8),
    OpenLocal,
    OpenFolders,
    OpenFolder(PathBuf),
    ToggleFolder(PathBuf),
    Rescan,
    Continue,
    CycleStart,
    OpenFavorites,
    SelectTab(usize),
    PopSubPage,
    OpenPlaylist(u64),
    OpenAlbum(u64),
    OpenArtist(u64),
    OpenDailySongs,
    OpenPersonalFm,
    OpenCloudDrive,
    OpenRecentPlays,
    OpenOfflineCache,
    OpenLikedPlaylist,
    RefreshDiscover,
    CarouselSelect(usize),

    // Playback & Queue
    PlayTrackAt(usize),
    PlayRecent(u64),
    BackFromPlaying,
    UndoRemove,
    ToggleLargeLyrics,
    MoreTracks,
    MoreSearch,
    ConfirmClear,
    ConfirmLogout(bool),
    PlayFromQueue(usize),
    RemoveFromQueue(usize),
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    SeekRatio(f32),
    CyclePlayMode,
    ToggleLikeCurrent,
    ToggleLikeTrack(u64),
    SetPlayingRightView(PlayingRightView),
    CyclePlayingRightView,
    JumpToPlaying,

    // Search
    OpenSearchKeyboard,
    SearchKey(rayui::keyboard::KeyboardMsg),
    CommitPinyin(char),
    CommitRawSyllable,
    ClearSearchInput,
    PinyinPage(i8),
    ToggleChineseIme,
    SelectSearchKind(SearchKind),
    RunSearch(String),
    ClearSearchHistory,

    // Account & Overlays
    OpenQrLogin,
    RefreshQrLogin,
    OpenCompanion,
    OpenAirPlay,
    Cast(std::net::SocketAddr),
    PlayHere,
    CloseOverlay,
    OpenMenu,
    OpenQualityPicker,
    SetQuality(AudioQuality),
    AdjustQuality(i8),
    OpenSleepPicker,
    SetSleepMinutes(Option<u64>),
    AdjustSleep(i8),
    OpenThemePicker,
    SetTheme(ThemeKind),
    AdjustTheme(i8),
    CycleVisualizer,
    AdjustVisualizer(i8),
    ToggleTranslation,
    ToggleDynamicAccent,
    ToggleBackgroundAudio,
    CycleCacheLimit,
    AdjustCacheLimit(i8),
    ClearCache,
    CycleLanguage,
    AdjustLanguage(i8),
    Logout,
    RefreshProfile,
}

pub struct UiModel {
    pub airplay: Option<crate::airplay::Cast>,
    pub batch:crate::matching::Batch,
    pub source_spec: Option<(u64, u64)>,
    pub device_output: Option<String>,
    pub private: bool,
    pub preview: Option<crate::personal::Backup>,
    pub saving_power: bool,
    pub transport: crate::transport::Controls,
    pub album_page: bool,
    pub cache_summary: std::collections::HashMap<u64, (u64, u64)>,
    pub by_size: bool,
    pub only_available: bool,
    pub network: Option<String>,
    pub results: crate::matching::Results,
    pub page: usize,
    pub queue_page: usize,
    pub card: Option<crate::local::Card>,
    pub catalog: crate::local::Catalog,
    pub library: crate::local::Preferences,
    pub scan_error: bool,
    pub scanning: bool,
    pub file_cover: Option<PathBuf>,
    pub resume_ms: u64,
    pub tab: MainTab,
    pub subpages: Vec<SubPage>,
    pub origin: Option<(MainTab, Vec<SubPage>)>,
    pub discover_pending: usize,
    pub next_search: Option<u32>,
    pub search_error: bool,
    pub playback_error: Option<String>,
    pub fetching_lyrics: bool,
    pub lyrics_failed: bool,
    pub fetching_comments: bool,
    pub comments_failed: bool,
    pub removed: Option<(usize, Track)>,
    pub available: HashSet<u64>,
    pub loading_msg: Option<String>,
    pub toast_msg: Option<(String, f64)>,

    // Discover
    pub carousel_idx: usize,
    pub personalized: Vec<PlaylistSummary>,
    pub daily_playlists: Vec<PlaylistSummary>,
    pub toplists: Vec<PlaylistSummary>,

    // Search
    pub search_query: String,
    pub search_kind: SearchKind,
    pub search_results: SearchResults,
    pub hot_search: Vec<HotSearchItem>,
    pub search_history: Vec<String>,
    pub search_editor: Option<SearchEditor>,

    // Account & Library
    pub profile: Option<UserProfile>,
    pub created_playlists: Vec<PlaylistSummary>,
    pub subscribed_playlists: Vec<PlaylistSummary>,
    pub liked_ids: HashSet<u64>,

    // Playback & Now Playing
    pub queue: Vec<Track>,
    pub queue_index: usize,
    pub play_mode: PlayMode,
    pub is_fm_mode: bool,
    pub recent_tracks: Vec<Track>,
    pub lyrics: Vec<LyricLine>,
    pub comments: Vec<CommentItem>,
    pub playing_right: PlayingRightView,
    pub stream_badge: String,
    pub sleep_until: Option<std::time::Instant>,
    pub sleep_minutes_selected: Option<u64>,

    // Settings & Overlays
    pub settings: AppSettings,
    pub overlay: Option<Overlay>,
    pub cache_bytes: u64,
    pub offline_tracks: Vec<Track>,
}
