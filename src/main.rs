mod audio;
mod cache;
mod companion;
mod ncm;
mod pinyin;
mod qr;
mod state;
mod store;
mod theme;
mod ui;

use audio::{AudioEngine, PlaybackStatus};
use audio::decoder::DecoderHandle;
use cache::{AudioCache, CoverManager};
use companion::{CompanionEvent, CompanionServer};
use ncm::models::{AudioQuality, PlayMode, QrPollState, SearchKind, Track};
use ncm::NcmClient;
use pinyin::{Dictionary, SearchEditor};
use rayui::media::{Action as MediaAction, Command as MediaCommand, Info as MediaInfo, Item as MediaItem, Session as MediaSession, State as MediaState};
use rayui::platform::input::{Controls, Input};
use rayui::prelude::*;
use state::{MainTab, Msg, Overlay, PlayingRightView, SubPage, UiModel, WorkerMsg};
use store::{AppStateFile, LangPref, SessionFile, Store, ThemeKind, VisualizerKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

static EXIT_FLAG: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_exit_signal(_: libc::c_int) {
    EXIT_FLAG.store(true, Ordering::Relaxed);
}

fn install_signal_handlers() {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGTERM, handle_exit_signal as *const () as usize);
        libc::signal(libc::SIGINT, handle_exit_signal as *const () as usize);
    }
}

#[derive(Default)]
struct LocalControls {
    controls: Option<Controls>,
    ready: bool,
    enabled: bool,
}

impl LocalControls {
    fn poll_select(&mut self, now: f64, foreground: bool) -> bool {
        let input = foreground.then(|| {
            self.controls.get_or_insert_with(Controls::default).read(0.0, now, 1.0)
        });
        self.filter(input.as_ref())
    }

    fn filter(&mut self, input: Option<&Input>) -> bool {
        let Some(input) = input else {
            self.ready = false;
            self.enabled = false;
            return false;
        };
        self.enabled = self.ready;
        self.ready |= !input.busy;
        self.enabled && input.actions.contains(&Action::Select)
    }
}

struct PendingQuality {
    decoder: DecoderHandle,
    quality: AudioQuality,
    badge: String,
    since: Instant,
}

struct CloudWaveApp {
    model: UiModel,
    root: Store,
    login_client: Option<NcmClient>,
    login_inflight: bool,
    serial: u64,
    fm_request: u64,
    fm_loading: bool,
    pending_quality: Option<PendingQuality>,
    quality_request: Option<AudioQuality>,
    content_serial: u64,
    last_cache_revision: u64,
    comments_requested: bool,
    last_visual_frame: f64,
    last_availability: Instant,
    store: Store,
    ncm: NcmClient,
    covers: Arc<CoverManager>,
    audio_cache: Arc<AudioCache>,
    audio: AudioEngine,
    dict: Option<Dictionary>,
    media: MediaSession,
    local_controls: LocalControls,

    worker_tx: mpsc::Sender<WorkerMsg>,
    worker_rx: mpsc::Receiver<WorkerMsg>,
    companion: Option<CompanionServer>,
    companion_tx: mpsc::Sender<CompanionEvent>,
    companion_rx: mpsc::Receiver<CompanionEvent>,

    active_cover_path: Option<PathBuf>,
    active_cover_accent: Option<rayui::ffi::Color>,
    last_qr_poll: Instant,
    last_media_sync: Instant,
    last_media_track_id: Option<u64>,
    last_media_art: Option<PathBuf>,
    last_media_queue_len: usize,
    media_offset: usize,
    last_state_save: Instant,
    state_dirty: bool,
    was_hidden: bool,
    last_frame_pos_redraw: f64,
    now: f64,
}

impl CloudWaveApp {
    fn new() -> Self {
        let root = Store::open();
        let session = root.load_session();
        let uid = session.profile.as_ref().map_or(0, |profile| profile.uid);
        root.migrate(uid);
        let store = root.account(uid);
        let mut saved_state = store.load_state();
        saved_state.queue_index = saved_state.queue_index.min(saved_state.queue.len().saturating_sub(1));
        let saved_cookie = (!session.cookie.trim().is_empty()).then_some(session.cookie.as_str());
        let ncm = NcmClient::new(saved_cookie);
        let covers = CoverManager::new(&store.cache_dir);
        let audio_cache = AudioCache::new(&store.cache_dir, saved_state.settings.cache_limit_mb);
        let dict = Dictionary::load().ok();

        let (worker_tx, worker_rx) = mpsc::channel();
        let (companion_tx, companion_rx) = mpsc::channel();

        let offline_tracks = audio_cache.list_offline_tracks();
        let cache_bytes = audio_cache.total_bytes();
        let liked_ids = Store::liked_set(&saved_state);

        let mut media = MediaSession::new();
        media.set_actions(
            MediaAction::PLAY
                | MediaAction::PAUSE
                | MediaAction::NEXT
                | MediaAction::PREVIOUS
                | MediaAction::SEEK
                | MediaAction::SKIP_TO
                | MediaAction::STOP,
        );

        let model = UiModel {
            tab: MainTab::Discover,
            origin: None,
            discover_pending: 0,
            next_search: None,
            search_error: false,
            removed: None,
            playback_error: None,
            fetching_lyrics: false,
            lyrics_failed: false,
            fetching_comments: false,
            comments_failed: false,
            available: audio_cache.available_ids(),
            subpages: Vec::new(),
            loading_msg: None,
            toast_msg: None,
            carousel_idx: 0,
            personalized: Vec::new(),
            daily_playlists: Vec::new(),
            toplists: Vec::new(),
            search_query: String::new(),
            search_kind: SearchKind::Song,
            search_results: Default::default(),
            hot_search: Vec::new(),
            search_history: saved_state.search_history,
            search_editor: None,
            profile: session.profile,
            created_playlists: Vec::new(),
            subscribed_playlists: Vec::new(),
            liked_ids,
            queue: saved_state.queue,
            queue_index: saved_state.queue_index,
            play_mode: saved_state.play_mode,
            is_fm_mode: false,
            recent_tracks: saved_state.recent_tracks,
            lyrics: Vec::new(),
            comments: Vec::new(),
            playing_right: PlayingRightView::Lyrics,
            stream_badge: saved_state.settings.quality.short_badge().to_string(),
            sleep_until: None,
            sleep_minutes_selected: None,
            settings: saved_state.settings,
            overlay: None,
            cache_bytes,
            offline_tracks,
        };

        let mut app = Self {
            root,
            login_client: None,
            login_inflight: false,
            serial: 0,
            fm_request: 0,
            fm_loading: false,
            pending_quality: None,
            quality_request: None,
            content_serial: 0,
            last_cache_revision: 0,
            comments_requested: false,
            last_visual_frame: 0.0,
            last_availability: Instant::now(),
            model,
            store,
            ncm,
            covers,
            audio_cache,
            audio: AudioEngine::new(),
            dict,
            media,
            local_controls: LocalControls::default(),
            worker_tx,
            worker_rx,
            companion: None,
            companion_tx,
            companion_rx,
            active_cover_path: None,
            active_cover_accent: None,
            last_qr_poll: Instant::now(),
            last_media_sync: Instant::now(),
            last_media_track_id: None,
            last_media_art: None,
            last_media_queue_len: 0,
            media_offset: 0,
            last_state_save: Instant::now(),
            state_dirty: false,
            was_hidden: false,
            last_frame_pos_redraw: 0.0,
            now: 0.0,
        };

        app.spawn_discover_fetch();
        if app.ncm.is_logged_in() {
            app.spawn_profile_fetch();
        }
        app
    }

    fn english(&self) -> bool {
        self.model.settings.lang.is_english()
    }

    fn show_toast(&mut self, msg: impl Into<String>, now: f64) {
        self.model.toast_msg = Some((msg.into(), now + 3.2));
    }

    fn save_state_now(&mut self) {
        let state = AppStateFile {
            settings: self.model.settings.clone(),
            play_mode: self.model.play_mode,
            queue: self.model.queue.clone(),
            queue_index: self.model.queue_index,
            recent_tracks: self.model.recent_tracks.clone(),
            search_history: self.model.search_history.clone(),
            liked_ids: self.model.liked_ids.iter().copied().collect(),
        };
        self.store.save_state(&state);
        self.state_dirty = false;
        self.last_state_save = Instant::now();
    }

    fn save_session_now(&self) {
        let sess = SessionFile {
            cookie: self.ncm.export_cookie_string(),
            profile: self.model.profile.clone(),
        };
        self.root.save_session(&sess);
    }

    fn spawn_discover_fetch(&mut self) {
        if self.model.discover_pending != 0 {
            return;
        }
        let count = if self.ncm.is_logged_in() { 4 } else { 3 };
        self.model.discover_pending = count;
        for section in 0..count {
            let ncm = self.ncm.clone();
            let sender = self.worker_tx.clone();
            thread::spawn(move || {
                let mut personalized = Vec::new();
                let mut toplists = Vec::new();
                let mut hot_search = Vec::new();
                let mut daily_playlists = Vec::new();
                match section {
                    0 => personalized = ncm.personalized_playlists(12).unwrap_or_default(),
                    1 => toplists = ncm.toplists().unwrap_or_default(),
                    2 => hot_search = ncm.search_hot_detail().unwrap_or_default(),
                    _ => daily_playlists = ncm.daily_recommend_playlists().unwrap_or_default(),
                }
                let _ = sender.send(WorkerMsg::DiscoverLoaded {
                    personalized, toplists, hot_search, daily_playlists,
                });
            });
        }
    }

    fn switch_account(&mut self, client: NcmClient, profile: Option<ncm::models::UserProfile>, clear: bool) {
        self.stop_playback();
        self.media.end();
        self.close_overlay();
        if clear {
            self.audio_cache.clear_all();
            self.store.save_state(&AppStateFile::default());
        } else {
            self.save_state_now();
        }
        let uid = profile.as_ref().map_or(0, |user| user.uid);
        self.store = self.root.account(uid);
        let saved = self.store.load_state();
        self.ncm = client;
        (self.worker_tx, self.worker_rx) = mpsc::channel();
        self.model.profile = profile;
        self.save_session_now();
        self.model.tab = MainTab::Library;
        self.model.subpages.clear();
        self.model.origin = None;
        self.model.removed = None;
        self.model.loading_msg = None;
        self.model.playback_error = None;
        self.model.search_history = saved.search_history;
        self.model.search_query.clear();
        self.model.search_results = Default::default();
        self.model.next_search = None;
        self.model.search_error = false;
        self.model.queue = saved.queue;
        self.model.queue_index = saved.queue_index.min(self.model.queue.len().saturating_sub(1));
        self.model.play_mode = saved.play_mode;
        self.model.is_fm_mode = false;
        self.model.recent_tracks = saved.recent_tracks;
        self.model.liked_ids = saved.liked_ids.into_iter().collect();
        self.model.created_playlists.clear();
        self.model.subscribed_playlists.clear();
        self.model.personalized.clear();
        self.model.daily_playlists.clear();
        self.model.hot_search.clear();
        self.model.toplists.clear();
        self.model.discover_pending = 0;
        self.model.sleep_until = None;
        self.model.sleep_minutes_selected = None;
        self.model.carousel_idx = 0;
        self.model.lyrics.clear();
        self.model.comments.clear();
        self.model.stream_badge.clear();
        self.model.fetching_lyrics = false;
        self.model.fetching_comments = false;
        self.model.lyrics_failed = false;
        self.model.comments_failed = false;
        self.active_cover_path = None;
        self.active_cover_accent = None;
        self.covers = CoverManager::new(&self.store.cache_dir);
        self.audio_cache = AudioCache::new(&self.store.cache_dir, self.model.settings.cache_limit_mb);
        self.refresh_cache();
        self.spawn_discover_fetch();
        if self.ncm.is_logged_in() {
            self.spawn_profile_fetch();
        }
        self.state_dirty = true;
    }

    fn refresh_cache(&mut self) {
        self.last_cache_revision = self.audio_cache.revision.load(Ordering::Relaxed);
        self.model.offline_tracks = self.audio_cache.list_offline_tracks();
        self.model.available = self.audio_cache.available_ids();
        self.model.cache_bytes = self.audio_cache.total_bytes();
        self.last_availability = Instant::now();
    }

    fn spawn_profile_fetch(&self) {
        let ncm = self.ncm.clone();
        let tx = self.worker_tx.clone();
        thread::spawn(move || {
            let profile = ncm.fetch_user_profile().ok();
            let (created, subscribed, liked_ids) = if let Some(ref p) = profile {
                let (c, s) = ncm.user_playlists(p.uid).unwrap_or_default();
                let l = ncm.user_likelist(p.uid).unwrap_or_default();
                (c, s, l)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            let _ = tx.send(WorkerMsg::ProfileLoaded {
                profile,
                created,
                subscribed,
                liked_ids,
            });
        });
    }

    fn cancel_fm(&mut self) {
        self.fm_request = self.fm_request.wrapping_add(1);
        if self.fm_loading {
            self.model.loading_msg = None;
            self.fm_loading = false;
        }
    }

    fn pause_playback(&mut self) {
        self.cancel_fm();
        self.audio.pause();
    }

    fn stop_playback(&mut self) {
        self.cancel_fm();
        self.serial = self.serial.wrapping_add(1);
        self.audio_cache.invalidate_pending();
        self.pending_quality = None;
        self.quality_request = None;
        self.audio.stop();
    }

    fn show_player(&mut self) {
        if self.model.tab != MainTab::Playing || !self.model.subpages.is_empty() {
            self.model.origin = Some((self.model.tab, std::mem::take(&mut self.model.subpages)));
        }
        self.model.tab = MainTab::Playing;
    }

    fn start_playing_index(&mut self, index: usize, _now: f64) {
        if index >= self.model.queue.len() {
            return;
        }
        self.stop_playback();
        self.model.queue_index = index;
        self.state_dirty = true;
        self.model.lyrics.clear();
        self.model.comments.clear();
        self.model.fetching_lyrics = true;
        self.model.lyrics_failed = false;
        self.model.comments_failed = false;
        self.model.fetching_comments = false;
        self.comments_requested = false;
        self.active_cover_path = None;
        self.active_cover_accent = None;
        self.audio.status = PlaybackStatus::Loading;
        self.model.stream_badge.clear();
        self.request_stream(self.model.settings.quality, false);
        self.content_serial = self.serial;
        self.sync_media_session(true);
    }

    fn request_stream(&mut self, quality: AudioQuality, switching: bool) {
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.pending_quality = None;
        self.quality_request = switching.then_some(quality);
        let track_id = self.model.queue[self.model.queue_index].id;
        self.model.playback_error = None;
        let client = self.ncm.clone();
        let sender = self.worker_tx.clone();
        let cache = Arc::clone(&self.audio_cache);
        thread::spawn(move || {
            let res = cache.lookup(track_id, quality, !switching)
                .map(Ok).unwrap_or_else(|| client.song_url_v1(track_id, quality));
            let _ = sender.send(WorkerMsg::StreamResolved { serial, quality, switching, res });
        });
    }

    fn poll_quality(&mut self, now: f64) -> bool {
        let Some(candidate) = &self.pending_quality else { return false };
        let failed = candidate.since.elapsed() > Duration::from_secs(15)
            || candidate.decoder.status.error.lock().unwrap().is_some()
            || self.audio.status == PlaybackStatus::Stopped;
        if !failed && candidate.decoder.ring.len() < 8192 {
            return false;
        }
        let candidate = self.pending_quality.take().unwrap();
        self.quality_request = None;
        if failed {
            self.show_toast(if self.english() { "Switch failed. Kept original audio." } else { "换源失败，已保留原音源" }, now);
            return true;
        }
        let position = self.audio.position();
        let paused = self.audio.status == PlaybackStatus::Paused;
        self.audio.activate(candidate.decoder, paused);
        if position > 0.0 {
            self.audio.seek(position);
        }
        self.model.stream_badge = candidate.badge;
        self.model.settings.quality = candidate.quality;
        self.state_dirty = true;
        self.sync_media_session(true);
        true
    }

    fn request_comments(&mut self) {
        if self.model.playing_right != PlayingRightView::Comments || self.comments_requested
            || self.model.tab != MainTab::Playing || self.model.playback_error.is_some() {
            return;
        }
        let Some(track) = self.model.queue.get(self.model.queue_index) else { return };
        self.comments_requested = true;
        self.model.fetching_comments = true;
        let serial = self.content_serial;
        let track_id = track.id;
        let client = self.ncm.clone();
        let sender = self.worker_tx.clone();
        thread::spawn(move || {
            let comments = client.song_hot_comments(track_id, 20).ok();
            let _ = sender.send(WorkerMsg::CommentsLoaded { serial, comments });
        });
    }

    fn advance_track(&mut self, delta: i32, now: f64) {
        if self.model.queue.is_empty() {
            return;
        }
        let len = self.model.queue.len();
        if self.model.is_fm_mode && delta > 0 && self.model.queue_index + 1 >= len {
            // Fetch more FM tracks seamlessly
            let ncm = self.ncm.clone();
            let tx = self.worker_tx.clone();
            self.fm_request = self.fm_request.wrapping_add(1);
            let serial = self.fm_request;
            thread::spawn(move || {
                let _ = tx.send(WorkerMsg::PersonalFmLoaded(serial, ncm.personal_fm()));
            });
            return;
        }

        let next_idx = match self.model.play_mode {
            PlayMode::SingleLoop if delta == 0 => self.model.queue_index,
            PlayMode::Shuffle if len > 1 => {
                let mut rnd = [0u8; 4];
                let _ = getrandom::fill(&mut rnd);
                let mut cand = (u32::from_le_bytes(rnd) as usize) % len;
                if cand == self.model.queue_index {
                    cand = (cand + 1) % len;
                }
                cand
            }
            PlayMode::Order => {
                let target = self.model.queue_index as i64 + delta as i64;
                if target < 0 || target >= len as i64 {
                    self.stop_playback();
                    self.sync_media_session(true);
                    return;
                }
                target as usize
            }
            _ => {
                let step = if delta == 0 { 1 } else { delta };
                (self.model.queue_index as i64 + step as i64).rem_euclid(len as i64) as usize
            }
        };
        self.start_playing_index(next_idx, now);
    }

    fn media_state(&self) -> MediaState {
        match self.audio.status {
            PlaybackStatus::Playing => MediaState::Playing,
            PlaybackStatus::Paused | PlaybackStatus::Loading => MediaState::Paused,
            PlaybackStatus::Stopped => MediaState::Stopped,
        }
    }

    fn sync_media_session(&mut self, force_all: bool) {
        if !self.model.settings.background_audio {
            if self.last_media_track_id.is_some() || force_all {
                self.media.end();
                self.last_media_track_id = None;
                self.last_media_art = None;
                self.last_media_queue_len = 0;
            }
            return;
        }
        if force_all {
            self.media.set_actions(
                MediaAction::PLAY
                    | MediaAction::PAUSE
                    | MediaAction::NEXT
                    | MediaAction::PREVIOUS
                    | MediaAction::SEEK
                    | MediaAction::SKIP_TO
                    | MediaAction::STOP,
            );
        }
        let Some(track) = self.model.queue.get(self.model.queue_index) else {
            if force_all {
                self.media.set_state(MediaState::Stopped, None);
            }
            return;
        };

        let track_changed = self.last_media_track_id != Some(track.id);
        let art_changed = self.last_media_art != self.active_cover_path;
        let offset = self.model.queue_index / 200 * 200;
        let queue_changed = self.last_media_queue_len != self.model.queue.len() || offset != self.media_offset;

        if force_all || track_changed || art_changed {
            let dur = {
                let d = self.audio.duration();
                if d > 0.5 {
                    d
                } else {
                    track.duration_secs()
                }
            };
            self.media.set_info(&MediaInfo {
                title: &track.name,
                artist: Some(&track.artists),
                album: Some(&track.album),
                art: self.active_cover_path.as_deref(),
                duration: if dur > 0.5 { Some(dur) } else { None },
            });
            self.last_media_track_id = Some(track.id);
            self.last_media_art = self.active_cover_path.clone();
        }

        if force_all || queue_changed {
            let heading = if self.english() { "Queue" } else { "播放队列" };
            let items: Vec<MediaItem<'_>> = self
                .model
                .queue
                .iter()
                .skip(offset)
                .take(200)
                .map(|t| MediaItem::new(&t.name, Some(t.artists.as_str())))
                .collect();
            self.media.set_list(heading, items);
            self.media_offset = offset;
            self.last_media_queue_len = self.model.queue.len();
        }

        self.media.set_current(Some(self.model.queue_index - offset));
        self.media
            .set_state(self.media_state(), Some(self.audio.position()));
        self.last_media_sync = Instant::now();
    }

    fn open_qr_login(&mut self, now: f64) {
        self.model.loading_msg = Some(if self.english() {
            "Generating QR code...".into()
        } else {
            "正在生成网易云登录二维码...".into()
        });
        self.close_overlay();
        let ncm = NcmClient::new(None);
        self.login_client = Some(ncm.clone());
        let tx = self.worker_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(WorkerMsg::QrKeyReady(ncm.login_qr_key()));
        });
        let _ = now;
    }

    fn open_companion(&mut self, now: f64) {
        self.close_overlay();
        (self.companion_tx, self.companion_rx) = mpsc::channel();
        self.companion = CompanionServer::start(self.companion_tx.clone());
        let Some(comp) = &self.companion else {
            self.show_toast(
                if self.english() {
                    "Unable to start companion server"
                } else {
                    "无法启动局域网手机助手"
                },
                now,
            );
            return;
        };
        let url = comp.url.clone();
        if let Some(png) = qr::encode(&url).and_then(|m| m.to_png(220, 3)) {
            let path = self.store.cache_dir.join("companion_qr.png");
            if std::fs::write(&path, png).is_ok() {
                self.model.overlay = Some(Overlay::Companion {
                    url: url.split('#').next().unwrap_or_default().to_owned(),
                    png_path: path,
                    status_text: if self.english() {
                        "Search only. Expires in two minutes.".into()
                    } else {
                        "仅接收搜索词，扫码后两分钟内有效。".into()
                    },
                });
            }
        }
    }

    fn close_overlay(&mut self) {
        self.login_client = None;
        self.login_inflight = false;
        if let Some(Overlay::QrLogin { png_path, .. } | Overlay::Companion { png_path, .. }) = &self.model.overlay {
            let _ = std::fs::remove_file(png_path);
        }
        self.model.overlay = None;
        self.model.search_editor = None;
        if let Some(mut c) = self.companion.take() {
            c.stop();
        }
    }

    fn run_search(&mut self, query: String) {
        let q = query.trim().to_string();
        self.model.search_query = q.clone();
        self.model.subpages.clear();
        self.model.tab = MainTab::Search;
        self.model.search_results = Default::default();
        self.model.next_search = None;
        self.model.search_error = false;
        if q.is_empty() {
            return;
        }
        self.model.search_history.retain(|h| h != &q);
        self.model.search_history.insert(0, q.clone());
        self.model.search_history.truncate(24);
        self.state_dirty = true;
        self.fetch_search_page(0);
    }

    fn fetch_search_page(&mut self, offset: u32) {
        let q = self.model.search_query.clone();
        self.model.search_error = false;
        self.model.loading_msg = Some(if self.english() {
            "Searching...".into()
        } else {
            "正在搜索...".into()
        });

        let ncm = self.ncm.clone();
        let tx = self.worker_tx.clone();
        let kind = self.model.search_kind;
        thread::spawn(move || {
            let res = ncm.cloudsearch(&q, kind, 40, offset);
            let _ = tx.send(WorkerMsg::SearchLoaded {
                query: q,
                offset,
                kind,
                res,
            });
        });
    }

    fn process_worker_msg(&mut self, msg: WorkerMsg, now: f64) -> bool {
        let eng = self.english();
        match msg {
            WorkerMsg::DiscoverLoaded {
                personalized,
                toplists,
                daily_playlists,
                hot_search,
            } => {
                self.model.discover_pending = self.model.discover_pending.saturating_sub(1);
                if !personalized.is_empty() {
                    self.model.personalized = personalized;
                }
                if !toplists.is_empty() {
                    self.model.toplists = toplists;
                }
                if !daily_playlists.is_empty() {
                    self.model.daily_playlists = daily_playlists;
                }
                if !hot_search.is_empty() {
                    self.model.hot_search = hot_search;
                }
                true
            }
            WorkerMsg::ProfileLoaded {
                profile,
                created,
                subscribed,
                liked_ids,
            } => {
                if let Some(p) = profile.filter(|user| self.model.profile.as_ref().is_some_and(|active| user.uid == active.uid)) {
                    self.model.profile = Some(p);
                    self.model.created_playlists = created;
                    self.model.subscribed_playlists = subscribed;
                    if !liked_ids.is_empty() {
                        self.model.liked_ids = liked_ids.into_iter().collect();
                    }
                    self.save_session_now();
                    self.state_dirty = true;
                }
                true
            }
            WorkerMsg::SubPageLoaded(res) => {
                self.model.loading_msg = None;
                match res {
                    Ok(sub) => self.model.subpages.push(sub),
                    Err(_) => self.show_toast(if eng { "Could not load. Check connection and try again." } else { "加载失败，请检查网络后重试" }, now),
                }
                true
            }
            WorkerMsg::MoreTracks(id, count, result) => {
                self.model.loading_msg = None;
                if let Some(SubPage::Playlist(playlist)) = self.model.subpages.last_mut() {
                    if playlist.summary.id == id {
                        if let Ok(tracks) = result {
                            playlist.tracks.extend(tracks);
                            playlist.remaining.drain(..count.min(playlist.remaining.len()));
                        } else {
                            self.show_toast(if eng { "Could not load more. Try again." } else { "加载失败，请重试" }, now);
                        }
                    }
                }
                true
            }
            WorkerMsg::SearchLoaded { query, kind, offset, res } => {
                if query != self.model.search_query || kind != self.model.search_kind {
                    return false;
                }
                self.model.loading_msg = None;
                match res {
                    Ok(data) => {
                        let count = data.len();
                        let added = self.model.search_results.append(data);
                        self.model.next_search = (count == 40 && added > 0).then_some(offset + 40);
                    }
                    Err(_) => {
                        self.model.search_error = true;
                        self.model.next_search = Some(offset);
                    }
                }
                true
            }
            WorkerMsg::PersonalFmLoaded(serial, res) => {
                if self.fm_request != serial {
                    return false;
                }
                let follow = self.fm_loading;
                self.cancel_fm();
                match res {
                    Ok(tracks) if !tracks.is_empty() => {
                        self.model.is_fm_mode = true;
                        self.model.queue = tracks;
                        self.model.removed = None;
                        if follow {
                            self.show_player();
                        }
                        self.start_playing_index(0, now);
                    }
                    _ => self.show_toast(if eng { "FM unavailable. Try again." } else { "私人漫游暂不可用，请重试" }, now),
                }
                true
            }
            WorkerMsg::StreamResolved { serial, quality, switching, res } => {
                if serial != self.serial || self.audio.status == PlaybackStatus::Stopped {
                    return false;
                }
                let Some(track) = self.model.queue.get(self.model.queue_index).cloned() else { return false };
                let paused = self.audio.status == PlaybackStatus::Paused;
                self.quality_request = None;
                match res {
                    Ok(info) => {
                        let actual = AudioQuality::from_api_level(&info.level);
                        let local = info.url.is_empty();
                        if switching && (actual != quality || info.is_trial) {
                            self.show_toast(if eng { "Unavailable. Kept original audio." } else { "该音质不可用，已保留原音源" }, now);
                            return true;
                        }
                        let cache_path = self.audio_cache.path_for(track.id, actual);
                        let rate = if info.bitrate > 0 { format!(" {}K", info.bitrate / 1000) } else { String::new() };
                        let label = match (local, info.is_trial, eng) {
                            (true, _, true) => " · Local",
                            (true, _, false) => " · 本地",
                            (_, true, true) => " · Preview",
                            (_, true, false) => " · 试听",
                            _ => "",
                        };
                        let badge = format!("{}{rate}{label}", info.format);
                        let generation = self.audio_cache.invalidate_pending();
                        let callback: Option<Box<dyn FnOnce(PathBuf) + Send>> = if info.offline && !local && !info.is_trial {
                            let cache = Arc::clone(&self.audio_cache);
                            let saved = info.clone();
                            let copy = track.clone();
                            Some(Box::new(move |path| cache.record_cached(copy, &saved, &path, generation)))
                        } else { None };
                        let decoder = DecoderHandle::spawn(info.url, cache_path, info.format, track.duration_secs(), callback);
                        if switching {
                            self.pending_quality = Some(PendingQuality { decoder, quality, badge, since: Instant::now() });
                            self.quality_request = Some(quality);
                            return true;
                        }
                        self.model.stream_badge = badge;
                        self.audio.activate(decoder, paused);
                        {
                            self.model.recent_tracks.retain(|item| item.id != track.id);
                            self.model.recent_tracks.insert(0, track.clone());
                            self.model.recent_tracks.truncate(100);
                            self.state_dirty = true;
                            let client = self.ncm.clone();
                            let sender = self.worker_tx.clone();
                            let serial = self.content_serial;
                            thread::spawn(move || {
                                let lines = client.song_lyric(track.id).ok();
                                let _ = sender.send(WorkerMsg::LyricsLoaded { serial, lines });
                            });
                        }
                        self.sync_media_session(true);
                    }
                    Err(_) if switching => {
                        self.show_toast(if eng { "Switch failed. Kept original audio." } else { "换源失败，已保留原音源" }, now);
                    }
                    Err(_) => {
                        self.stop_playback();
                        self.model.fetching_lyrics = false;
                        let cached = self.model.offline_tracks.iter().any(|item| item.id == track.id);
                        self.model.playback_error = Some(match (cached, eng) {
                            (true, true) => "Connect to verify or refresh this cached track.",
                            (true, false) => "缓存需联网确认权限或重新下载",
                            (false, true) => "Can't play. Check network and account access.",
                            (false, false) => "暂时无法播放，请检查网络与账号权限",
                        }.into());
                        self.sync_media_session(true);
                    }
                }
                true
            }
            WorkerMsg::LyricsLoaded { serial, lines } if serial == self.content_serial => {
                self.model.fetching_lyrics = false;
                self.model.lyrics_failed = lines.is_none();
                self.model.lyrics = lines.unwrap_or_default();
                true
            }
            WorkerMsg::CommentsLoaded { serial, comments } if serial == self.content_serial => {
                self.model.fetching_comments = false;
                self.model.comments_failed = comments.is_none();
                self.model.comments = comments.unwrap_or_default();
                true
            }
            WorkerMsg::LyricsLoaded { .. } | WorkerMsg::CommentsLoaded { .. } => false,
            WorkerMsg::VerifiedLogin(cookie, result) => {
                if self.login_client.is_none() {
                    return false;
                }
                self.model.loading_msg = None;
                match result {
                    Ok(profile) => {
                        self.switch_account(NcmClient::new(Some(&cookie)), Some(profile), false);
                        self.show_toast(if eng { "Signed in" } else { "登录成功" }, now);
                    }
                    Err(_) => {
                        self.close_overlay();
                        self.show_toast(if eng { "Sign-in failed. Scan again." } else { "账号验证失败，请重新扫码" }, now);
                    }
                }
                true
            }
            WorkerMsg::QrKeyReady(res) => {
                self.model.loading_msg = None;
                match res {
                    Ok((key, qr_url)) => {
                        if let Some(png) = qr::encode(&qr_url).and_then(|m| m.to_png(220, 3)) {
                            let path = self.store.cache_dir.join("login_qr.png");
                            if std::fs::write(&path, png).is_ok() {
                                self.last_qr_poll = Instant::now();
                                self.model.overlay = Some(Overlay::QrLogin {
                                    key,
                                    png_path: path,
                                    status_text: if eng {
                                        "Waiting for scan...".into()
                                    } else {
                                        "请使用手机网易云音乐 App 扫码...".into()
                                    },
                                    expired: false,
                                });
                            }
                        }
                    }
                    Err(e) => self.show_toast(e, now),
                }
                true
            }
            WorkerMsg::QrPolled(key, res) => {
                self.login_inflight = false;
                let mut authorized_cookie = None;
                if let Some(Overlay::QrLogin {
                    key: cur_key,
                    status_text,
                    expired,
                    ..
                }) = &mut self.model.overlay
                {
                    if cur_key != &key {
                        return false;
                    }
                    match res {
                        Ok(QrPollState::Waiting) => {}
                        Ok(QrPollState::Confirming { nickname }) => {
                            *status_text = if eng {
                                format!("Scanned by {nickname} — confirm on your phone")
                            } else {
                                format!("已扫码（{nickname}），请在手机上确认登录")
                            };
                        }
                        Ok(QrPollState::Expired) => {
                            *expired = true;
                            *status_text = if eng {
                                "QR code expired — press Refresh QR".into()
                            } else {
                                "二维码已过期，请点击「刷新二维码」".into()
                            };
                        }
                        Ok(QrPollState::Authorized { cookie }) => {
                            authorized_cookie = Some(cookie);
                        }
                        Err(_) => {}
                    }
                }
                if let Some(cookie) = authorized_cookie {
                    self.login_inflight = true;
                    self.model.loading_msg = Some(if eng { "Verifying account…" } else { "正在验证账号…" }.into());
                    let sender = self.worker_tx.clone();
                    thread::spawn(move || {
                        let client = NcmClient::new(Some(&cookie));
                        let result = if client.is_logged_in() { client.fetch_user_profile() } else { Err("Session expired".into()) };
                        let _ = sender.send(WorkerMsg::VerifiedLogin(cookie, result));
                    });
                }
                true
            }
            WorkerMsg::LikeToggled { track_id, liked, ok } => {
                if !ok {
                    if liked {
                        self.model.liked_ids.remove(&track_id);
                    } else {
                        self.model.liked_ids.insert(track_id);
                    }
                    self.show_toast(
                        if eng { "Failed to sync favorite" } else { "红心同步失败，请检查登录状态" },
                        now,
                    );
                } else {
                    self.state_dirty = true;
                }
                true
            }
        }
    }
}

impl App for CloudWaveApp {
    type Msg = Msg;

    fn title(&self) -> String {
        if self.english() {
            "CloudWave".into()
        } else {
            "云音 · CloudWave".into()
        }
    }

    fn theme(&self) -> Theme {
        let accent = if self.model.settings.dynamic_cover_accent {
            self.active_cover_accent
        } else {
            None
        };
        theme::build_theme(self.model.settings.theme, accent)
    }

    fn sounds(&self) -> bool {
        // Keep audio device owned by AudioEngine cleanly without SFX conflicts while playing
        self.local_controls.enabled && self.audio.status == PlaybackStatus::Stopped
    }

    fn seed_text(&self) -> Vec<String> {
        vec![
            "云音 CloudWave 发现 搜索 曲库 播放 设置 每日推荐 私人漫游 飙升榜 热歌榜 音乐云盘".into(),
            "我喜欢的音乐 最近播放 离线缓存 扫码登录 黑胶 VIP 歌词 队列 热评 返回 确认 菜单".into(),
            "列表循环 单曲循环 随机播放 顺序播放 上一首 暂停 播放 下一首 标准 极高 无损".into(),
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789:/.·▶♥♡-+%()[]".into(),
        ]
    }

    fn tick(&mut self, cx: &mut Cx) -> bool {
        self.now = cx.now;
        if EXIT_FLAG.load(Ordering::Relaxed) {
            self.save_state_now();
            self.media.end();
            cx.quit();
            return false;
        }

        let is_hidden = unsafe { rayui::ffi::IsWindowHidden() };
        let foreground = !is_hidden && unsafe { rayui::ffi::IsWindowFocused() };
        let select_pressed = self.local_controls.poll_select(cx.now, foreground);
        let mut redraw = self.was_hidden && !is_hidden;
        self.was_hidden = is_hidden;

        // 1. Pump audio engine every tick (background-safe!)
        redraw |= self.poll_quality(cx.now);
        let before = self.audio.status;
        self.audio.tick(!is_hidden && !self.model.settings.large_lyrics);
        if self.audio.status != before {
            self.sync_media_session(false);
            redraw = true;
        }
        if self.audio_cache.revision.load(Ordering::Relaxed) != self.last_cache_revision
            || self.last_availability.elapsed() >= Duration::from_secs(30) {
            self.refresh_cache();
            redraw = true;
        }
        if !is_hidden {
            self.request_comments();
        }
        if self.audio.last_error.take().is_some() {
            self.model.playback_error = Some(if self.english() {
                "Audio failed. Check connection and retry."
            } else {
                "音频读取失败，请检查网络后重试"
            }.into());
            self.sync_media_session(true);
            redraw = true;
        }
        if self.audio.track_finished {
            self.audio.track_finished = false;
            match self.model.play_mode {
                PlayMode::SingleLoop => self.advance_track(0, cx.now),
                _ => self.advance_track(1, cx.now),
            }
            redraw = true;
        }

        // 2. Sleep timer check
        if let Some(deadline) = self.model.sleep_until {
            if Instant::now() >= deadline {
                self.model.sleep_until = None;
                self.model.sleep_minutes_selected = None;
                self.pause_playback();
                self.sync_media_session(true);
                self.show_toast(
                    if self.english() {
                        "Sleep timer finished — playback paused"
                    } else {
                        "定时关闭时间到，已暂停播放"
                    },
                    cx.now,
                );
                redraw = true;
            }
        }

        // 3. Poll Gizlet OS media session commands when background audio is enabled
        if self.model.settings.background_audio {
            while let Some(cmd) = self.media.poll() {
                match cmd {
                    MediaCommand::Play => {
                        if self.audio.status == PlaybackStatus::Paused {
                            self.audio.resume();
                        } else if self.audio.status == PlaybackStatus::Stopped
                            && !self.model.queue.is_empty()
                        {
                            self.start_playing_index(self.model.queue_index, cx.now);
                        }
                    }
                    MediaCommand::Pause => self.pause_playback(),
                    MediaCommand::Next => self.advance_track(1, cx.now),
                    MediaCommand::Previous => self.advance_track(-1, cx.now),
                    MediaCommand::Seek(secs) => self.audio.seek(secs),
                    MediaCommand::SkipTo(idx) => {
                        let idx = self.media_offset.saturating_add(idx);
                        if idx < self.model.queue.len() {
                            self.start_playing_index(idx, cx.now);
                        }
                    }
                    MediaCommand::Stop => self.stop_playback(),
                }
                self.sync_media_session(true);
                redraw = true;
            }

            // Periodic media position sync (~every 4s while playing)
            if self.media_state() == MediaState::Playing
                && self.last_media_sync.elapsed() >= Duration::from_secs(4)
            {
                self.sync_media_session(false);
            }
        }

        // 4. Drain background worker messages
        while let Ok(wmsg) = self.worker_rx.try_recv() {
            if self.process_worker_msg(wmsg, cx.now) {
                redraw = true;
            }
        }

        // 5. Drain LAN phone companion events
        if let Some(companion) = &self.companion {
            let expired = Instant::now() >= companion.expires;
            if let Some(event) = self.companion_rx.try_recv().ok().or(expired.then_some(CompanionEvent::Expired)) {
                self.close_overlay();
                match event {
                    CompanionEvent::SearchQuery(query) => self.run_search(query),
                    CompanionEvent::Expired => self.show_toast(
                        if self.english() { "Pairing expired. Scan again." } else { "传词码已过期，请重新扫码" }, cx.now),
                }
                redraw = true;
            }
        }

        // 6. Poll QR login status every 2 seconds while QR dialog is open
        if let Some(Overlay::QrLogin {
            key,
            expired: false,
            ..
        }) = &self.model.overlay
        {
            if !self.login_inflight && self.last_qr_poll.elapsed() >= Duration::from_secs(2) {
                self.last_qr_poll = Instant::now();
                self.login_inflight = true;
                let Some(ncm) = self.login_client.clone() else { return redraw };
                let tx = self.worker_tx.clone();
                let k = key.clone();
                thread::spawn(move || {
                    let res = ncm.login_qr_check(&k);
                    let _ = tx.send(WorkerMsg::QrPolled(k, res));
                });
            }
        }

        // 7. Refresh cover path & palette for current track
        if let Some(track) = self.model.queue.get(self.model.queue_index) {
            if self.active_cover_path.is_none() && !track.cover_url.is_empty() {
                if let Some((path, color)) = self.covers.get_or_fetch(&track.cover_url) {
                    self.active_cover_path = Some(path);
                    self.active_cover_accent = Some(color);
                    self.sync_media_session(false);
                    redraw = true;
                }
            }
        }

        // 8. Periodic autosave
        if self.state_dirty && self.last_state_save.elapsed() >= Duration::from_secs(12) {
            self.save_state_now();
        }

        if is_hidden {
            return false;
        }

        // 9. SELECT button shortcut -> jump directly to Now Playing stage
        if select_pressed && self.model.overlay.is_none() && self.model.loading_msg.is_none() {
            self.show_player();
            redraw = true;
        }

        // 10. Active toast timeout or live playback visuals/lyrics redraw
        if let Some((_, until)) = self.model.toast_msg {
            if cx.now >= until {
                self.model.toast_msg = None;
                redraw = true;
            }
        }

        if self.audio.status == PlaybackStatus::Playing
            || self.audio.status == PlaybackStatus::Loading
        {
            if self.model.tab == MainTab::Playing && self.model.subpages.is_empty() {
                let interval = if self.model.settings.large_lyrics { 0.1 } else { 1.0 / 30.0 };
                if cx.now - self.last_visual_frame >= interval {
                    self.last_visual_frame = cx.now;
                    redraw = true;
                }
            } else if (cx.now - self.last_frame_pos_redraw) >= 0.4 {
                self.last_frame_pos_redraw = cx.now;
                redraw = true;
            }
        }

        redraw
    }

    fn view(&self) -> Element<Msg> {
        if self.was_hidden {
            return spacer().fill();
        }
        let accent = if self.model.settings.dynamic_cover_accent {
            self.active_cover_accent
        } else {
            None
        };
        ui::view(
            &self.model,
            &self.covers,
            self.dict.as_ref(),
            self.audio.status,
            self.audio.position(),
            self.audio.duration(),
            &self.audio.spectrum,
            accent,
            self.now,
        )
    }

    fn update(&mut self, msg: Msg, cx: &mut Cx) {
        if !self.local_controls.enabled {
            return;
        }
        let eng = self.english();
        match msg {
            Msg::SelectTab(idx) => {
                self.model.tab = MainTab::from_index(idx);
                if matches!(self.model.tab, MainTab::Library | MainTab::Settings) {
                    self.refresh_cache();
                }
                self.model.origin = None;
            }
            Msg::BackFromPlaying => {
                if let Some((tab, pages)) = self.model.origin.take() {
                    self.model.tab = tab;
                    self.model.subpages = pages;
                } else {
                    self.model.tab = MainTab::Discover;
                }
            }
            Msg::MoreSearch => {
                if let Some(offset) = self.model.next_search {
                    self.fetch_search_page(offset);
                }
            }
            Msg::MoreTracks => {
                if let Some(SubPage::Playlist(detail)) = self.model.subpages.last() {
                    let id = detail.summary.id;
                    let ids: Vec<_> = detail.remaining.iter().take(100).copied().collect();
                    self.model.loading_msg = Some(if eng { "Loading tracks…" } else { "正在加载更多歌曲…" }.into());
                    let client = self.ncm.clone();
                    let sender = self.worker_tx.clone();
                    thread::spawn(move || {
                        let _ = sender.send(WorkerMsg::MoreTracks(id, ids.len(), client.song_details(&ids)));
                    });
                }
            }
            Msg::PopSubPage => {
                self.model.subpages.pop();
            }
            Msg::CarouselSelect(idx) => {
                self.model.carousel_idx = idx;
            }
            Msg::OpenPlaylist(id) => {
                self.model.loading_msg = Some(if eng { "Loading playlist..." } else { "正在加载歌单..." }.into());
                let ncm = self.ncm.clone();
                let tx = self.worker_tx.clone();
                thread::spawn(move || {
                    let res = ncm.playlist_detail(id).map(SubPage::Playlist);
                    let _ = tx.send(WorkerMsg::SubPageLoaded(res));
                });
            }
            Msg::OpenAlbum(id) => {
                self.model.loading_msg = Some(if eng { "Loading album..." } else { "正在加载专辑..." }.into());
                let ncm = self.ncm.clone();
                let tx = self.worker_tx.clone();
                thread::spawn(move || {
                    let res = ncm.album_detail(id).map(|(a, t)| SubPage::Album(a, t));
                    let _ = tx.send(WorkerMsg::SubPageLoaded(res));
                });
            }
            Msg::OpenArtist(id) => {
                self.model.loading_msg = Some(if eng { "Loading artist..." } else { "正在加载歌手热门曲目..." }.into());
                let ncm = self.ncm.clone();
                let tx = self.worker_tx.clone();
                thread::spawn(move || {
                    let res = ncm.artist_top_songs(id).map(|(a, t)| SubPage::Artist(a, t));
                    let _ = tx.send(WorkerMsg::SubPageLoaded(res));
                });
            }
            Msg::OpenDailySongs => {
                self.close_overlay();
                if !self.ncm.is_logged_in() {
                    self.show_toast(
                        if eng { "Sign in to unlock Daily 30" } else { "请先扫码登录查看每日推荐" },
                        cx.now,
                    );
                    self.open_qr_login(cx.now);
                    return;
                }
                self.model.loading_msg = Some(if eng { "Loading Daily 30..." } else { "正在加载每日推荐..." }.into());
                let ncm = self.ncm.clone();
                let tx = self.worker_tx.clone();
                thread::spawn(move || {
                    let res = ncm.daily_recommend_songs().map(SubPage::DailySongs);
                    let _ = tx.send(WorkerMsg::SubPageLoaded(res));
                });
            }
            Msg::OpenPersonalFm => {
                self.close_overlay();
                self.fm_loading = true;
                self.model.loading_msg = Some(if eng { "Tuning Personal FM..." } else { "正在开启私人漫游..." }.into());
                let ncm = self.ncm.clone();
                let tx = self.worker_tx.clone();
                self.fm_request = self.fm_request.wrapping_add(1);
                let serial = self.fm_request;
                thread::spawn(move || {
                    let _ = tx.send(WorkerMsg::PersonalFmLoaded(serial, ncm.personal_fm()));
                });
            }
            Msg::OpenCloudDrive => {
                if !self.ncm.is_logged_in() {
                    self.show_toast(
                        if eng { "Sign in to access Cloud Drive" } else { "请先扫码登录查看音乐云盘" },
                        cx.now,
                    );
                    self.open_qr_login(cx.now);
                    return;
                }
                self.model.loading_msg = Some(if eng { "Loading Cloud Drive..." } else { "正在加载音乐云盘..." }.into());
                let ncm = self.ncm.clone();
                let tx = self.worker_tx.clone();
                thread::spawn(move || {
                    let res = ncm.user_cloud(100, 0).map(SubPage::CloudDrive);
                    let _ = tx.send(WorkerMsg::SubPageLoaded(res));
                });
            }
            Msg::OpenRecentPlays => {
                let fallback = self.model.recent_tracks.clone();
                if self.ncm.is_logged_in() {
                    self.model.loading_msg = Some(if eng { "Loading history..." } else { "正在加载最近播放..." }.into());
                    let ncm = self.ncm.clone();
                    let tx = self.worker_tx.clone();
                    thread::spawn(move || {
                        let res = ncm
                            .recent_songs(80)
                            .or_else(|_| Ok(fallback))
                            .map(SubPage::RecentPlays);
                        let _ = tx.send(WorkerMsg::SubPageLoaded(res));
                    });
                } else {
                    self.model.subpages.push(SubPage::RecentPlays(fallback));
                }
            }
            Msg::OpenOfflineCache => {
                self.refresh_cache();
                self.model.subpages.push(SubPage::OfflineCache);
            }
            Msg::OpenLikedPlaylist => {
                if let Some(liked_pl) = self.model.created_playlists.first() {
                    self.update(Msg::OpenPlaylist(liked_pl.id), cx);
                } else {
                    self.open_qr_login(cx.now);
                }
            }
            Msg::RefreshDiscover => {
                self.close_overlay();
                self.spawn_discover_fetch();
                self.show_toast(
                    if eng { "Refreshing recommendations..." } else { "正在刷新推荐歌单..." },
                    cx.now,
                );
            }
            Msg::PlayRecent(id) => {
                if let Some(index) = self.model.recent_tracks.iter().position(|track| track.id == id) {
                    self.model.queue = self.model.recent_tracks.clone();
                    self.model.removed = None;
                    self.model.is_fm_mode = false;
                    self.show_player();
                    self.start_playing_index(index, cx.now);
                }
            }
            Msg::PlayTrackAt(index) => {
                let source = match self.model.subpages.last() {
                    Some(SubPage::OfflineCache) => self.model.offline_tracks.as_slice(),
                    Some(page) => page.tracks().unwrap_or_default(),
                    None => self.model.search_results.songs.as_slice(),
                };
                if index >= source.len() {
                    return;
                }
                self.model.queue = source.to_vec();
                self.model.removed = None;
                self.model.is_fm_mode = false;
                self.show_player();
                self.start_playing_index(index, cx.now);
            }
            Msg::UndoRemove => {
                if let Some((index, track)) = self.model.removed.take() {
                    if !self.model.queue.is_empty() && index <= self.model.queue_index {
                        self.model.queue_index += 1;
                    }
                    self.model.queue.insert(index.min(self.model.queue.len()), track);
                    self.state_dirty = true;
                    self.sync_media_session(true);
                }
            }
            Msg::PlayFromQueue(idx) => {
                self.start_playing_index(idx, cx.now);
            }
            Msg::RemoveFromQueue(idx) => {
                if idx < self.model.queue.len() {
                    let removed = self.model.queue.remove(idx);
                    self.model.removed = Some((idx, removed));
                    if self.model.queue.is_empty() {
                        self.stop_playback();
                        self.model.playback_error = None;
                        self.model.queue_index = 0;
                    } else if idx < self.model.queue_index {
                        self.model.queue_index -= 1;
                    } else if idx == self.model.queue_index {
                        let next = self.model.queue_index.min(self.model.queue.len() - 1);
                        self.start_playing_index(next, cx.now);
                    }
                    self.state_dirty = true;
                    self.sync_media_session(true);
                }
            }
            Msg::TogglePlayPause => {
                match self.audio.status {
                    PlaybackStatus::Playing | PlaybackStatus::Loading => self.pause_playback(),
                    PlaybackStatus::Paused => self.audio.resume(),
                    PlaybackStatus::Stopped if !self.model.queue.is_empty() => {
                        self.start_playing_index(self.model.queue_index, cx.now);
                    }
                    _ => {}
                }
                self.sync_media_session(false);
            }
            Msg::NextTrack => self.advance_track(1, cx.now),
            Msg::PrevTrack => self.advance_track(-1, cx.now),
            Msg::SeekRatio(r) => {
                let dur = {
                    let d = self.audio.duration();
                    if d > 0.5 {
                        d
                    } else {
                        self.model
                            .queue
                            .get(self.model.queue_index)
                            .map_or(0.0, Track::duration_secs)
                    }
                };
                if dur > 0.5 {
                    self.audio.seek((r.clamp(0.0, 1.0) as f64) * dur);
                    self.sync_media_session(false);
                }
            }
            Msg::CyclePlayMode => {
                self.model.play_mode = self.model.play_mode.next();
                self.state_dirty = true;
                self.show_toast(self.model.play_mode.label(eng), cx.now);
            }
            Msg::ToggleLikeCurrent => {
                if let Some(id) = self.model.queue.get(self.model.queue_index).map(|t| t.id) {
                    self.update(Msg::ToggleLikeTrack(id), cx);
                }
            }
            Msg::ToggleLikeTrack(track_id) => {
                let now_liked = !self.model.liked_ids.contains(&track_id);
                if now_liked {
                    self.model.liked_ids.insert(track_id);
                } else {
                    self.model.liked_ids.remove(&track_id);
                }
                self.state_dirty = true;
                if self.ncm.is_logged_in() {
                    let ncm = self.ncm.clone();
                    let tx = self.worker_tx.clone();
                    thread::spawn(move || {
                        let ok = ncm.like_song(track_id, now_liked).is_ok();
                        let _ = tx.send(WorkerMsg::LikeToggled {
                            track_id,
                            liked: now_liked,
                            ok,
                        });
                    });
                }
                self.show_toast(
                    if now_liked {
                        if eng { "Added to Liked Songs" } else { "已红心喜欢" }
                    } else if eng {
                        "Removed from Liked Songs"
                    } else {
                        "已取消红心"
                    },
                    cx.now,
                );
            }
            Msg::SetPlayingRightView(v) => {
                self.model.playing_right = v;
            }
            Msg::CyclePlayingRightView => {
                self.model.playing_right = self.model.playing_right.next();
            }
            Msg::JumpToPlaying => {
                self.close_overlay();
                self.show_player();
            }
            Msg::OpenSearchKeyboard => {
                let chinese = !eng;
                self.model.search_editor =
                    Some(SearchEditor::new(self.model.search_query.clone(), chinese));
                self.model.overlay = Some(Overlay::SearchKeyboard);
            }
            Msg::SearchKey(kmsg) => {
                let mut submit = None;
                let mut cancel = false;
                if let Some(ed) = &mut self.model.search_editor {
                    match ed.handle(kmsg, self.dict.as_ref()) {
                        Some(KeyboardEvent::Submit(text)) => submit = Some(text),
                        Some(KeyboardEvent::Cancel) => cancel = true,
                        None => {}
                    }
                }
                if let Some(q) = submit {
                    self.close_overlay();
                    self.run_search(q);
                } else if cancel {
                    self.close_overlay();
                }
            }
            Msg::CommitPinyin(ch) => {
                if let Some(ed) = &mut self.model.search_editor {
                    ed.commit(ch);
                }
            }
            Msg::CommitRawSyllable => {
                if let Some(ed) = &mut self.model.search_editor {
                    ed.commit_raw_syllable();
                }
            }
            Msg::ClearSearchInput => {
                if let Some(ed) = &mut self.model.search_editor {
                    ed.clear_all();
                }
            }
            Msg::PinyinPage(delta) => {
                if let Some(ed) = &mut self.model.search_editor {
                    let total = ed.candidates(self.dict.as_ref()).len();
                    let pages = total.div_ceil(pinyin::CANDIDATE_PAGE_SIZE).max(1);
                    ed.page = (ed.page as i64 + delta as i64).rem_euclid(pages as i64) as usize;
                }
            }
            Msg::ToggleChineseIme => {
                if let Some(ed) = &mut self.model.search_editor {
                    ed.toggle_mode();
                }
            }
            Msg::SelectSearchKind(k) => {
                self.model.search_kind = k;
                if !self.model.search_query.trim().is_empty() {
                    let q = self.model.search_query.clone();
                    self.run_search(q);
                }
            }
            Msg::RunSearch(q) => self.run_search(q),
            Msg::ClearSearchHistory => {
                self.model.search_history.clear();
                self.state_dirty = true;
            }
            Msg::OpenQrLogin | Msg::RefreshQrLogin => self.open_qr_login(cx.now),
            Msg::OpenCompanion => self.open_companion(cx.now),
            Msg::CloseOverlay => self.close_overlay(),
            Msg::OpenMenu => {
                self.model.overlay = Some(Overlay::PlayerMenu);
            }
            Msg::OpenQualityPicker => {
                self.model.overlay = Some(Overlay::QualityPicker);
            }
            Msg::SetQuality(quality) => {
                self.model.overlay = None;
                if self.model.settings.quality == quality {
                    if self.quality_request.take().is_some() {
                        self.serial = self.serial.wrapping_add(1);
                        self.pending_quality = None;
                    }
                    return;
                }
                if self.model.tab == MainTab::Playing && !self.model.queue.is_empty()
                    && self.audio.status != PlaybackStatus::Stopped
                {
                    if self.audio.has_decoder() {
                        self.request_stream(quality, true);
                    } else {
                        self.model.settings.quality = quality;
                        self.request_stream(quality, false);
                    }
                } else {
                    self.model.settings.quality = quality;
                    self.show_toast(quality.label(eng), cx.now);
                }
                self.state_dirty = true;
            }
            Msg::AdjustQuality(delta) => {
                let idx = AudioQuality::ALL
                    .iter()
                    .position(|&q| q == self.model.settings.quality)
                    .unwrap_or(1);
                let next = (idx as i64 + delta as i64).rem_euclid(AudioQuality::ALL.len() as i64) as usize;
                self.model.settings.quality = AudioQuality::ALL[next];
                self.state_dirty = true;
            }
            Msg::OpenSleepPicker => {
                self.model.overlay = Some(Overlay::SleepPicker);
            }
            Msg::SetSleepMinutes(mins) => {
                self.model.sleep_minutes_selected = mins;
                self.model.sleep_until = mins.map(|m| Instant::now() + Duration::from_secs(m * 60));
                self.model.overlay = None;
                self.show_toast(
                    match mins {
                        Some(m) => {
                            if eng {
                                format!("Sleep timer: {m} min")
                            } else {
                                format!("将在 {m} 分钟后暂停播放")
                            }
                        }
                        None => if eng { "Sleep timer off" } else { "已关闭定时停止" }.into(),
                    },
                    cx.now,
                );
            }
            Msg::AdjustSleep(delta) => {
                let options = [None, Some(15), Some(30), Some(60)];
                let idx = options
                    .iter()
                    .position(|&m| m == self.model.sleep_minutes_selected)
                    .unwrap_or(0);
                let next = (idx as i64 + delta as i64).rem_euclid(options.len() as i64) as usize;
                let mins = options[next];
                self.model.sleep_minutes_selected = mins;
                self.model.sleep_until = mins.map(|m| Instant::now() + Duration::from_secs(m * 60));
            }
            Msg::OpenThemePicker => {
                self.model.overlay = Some(Overlay::ThemePicker);
            }
            Msg::SetTheme(t) => {
                self.model.settings.theme = t;
                self.model.overlay = None;
                self.state_dirty = true;
            }
            Msg::AdjustTheme(delta) => {
                let idx = ThemeKind::ALL
                    .iter()
                    .position(|&t| t == self.model.settings.theme)
                    .unwrap_or(0);
                let next = (idx as i64 + delta as i64).rem_euclid(ThemeKind::ALL.len() as i64) as usize;
                self.model.settings.theme = ThemeKind::ALL[next];
                self.state_dirty = true;
            }
            Msg::CycleVisualizer => {
                self.model.settings.visualizer = self.model.settings.visualizer.next();
                self.state_dirty = true;
                self.show_toast(self.model.settings.visualizer.label(eng), cx.now);
            }
            Msg::AdjustVisualizer(delta) => {
                let all = [
                    VisualizerKind::SpectrumBars,
                    VisualizerKind::MirrorWave,
                    VisualizerKind::VinylPulse,
                ];
                let idx = all
                    .iter()
                    .position(|&v| v == self.model.settings.visualizer)
                    .unwrap_or(0);
                let next = (idx as i64 + delta as i64).rem_euclid(all.len() as i64) as usize;
                self.model.settings.visualizer = all[next];
                self.state_dirty = true;
            }
            Msg::ToggleLargeLyrics => {
                self.model.settings.large_lyrics = !self.model.settings.large_lyrics;
                self.state_dirty = true;
            }
            Msg::ToggleTranslation => {
                self.model.settings.show_translation = !self.model.settings.show_translation;
                self.state_dirty = true;
            }
            Msg::ToggleDynamicAccent => {
                self.model.settings.dynamic_cover_accent =
                    !self.model.settings.dynamic_cover_accent;
                self.state_dirty = true;
            }
            Msg::ToggleBackgroundAudio => {
                self.model.settings.background_audio = !self.model.settings.background_audio;
                self.sync_media_session(true);
                self.save_state_now();
                self.show_toast(
                    if self.model.settings.background_audio {
                        if eng {
                            "Background audio enabled"
                        } else {
                            "已开启系统后台播放"
                        }
                    } else if eng {
                        "Background audio disabled"
                    } else {
                        "已关闭系统后台播放"
                    },
                    cx.now,
                );
            }
            Msg::CycleCacheLimit => {
                self.update(Msg::AdjustCacheLimit(1), cx);
            }
            Msg::AdjustCacheLimit(delta) => {
                let opts = [256u64, 512, 1024, 2048];
                let idx = opts
                    .iter()
                    .position(|&v| v == self.model.settings.cache_limit_mb)
                    .unwrap_or(1);
                let next = (idx as i64 + delta as i64).rem_euclid(opts.len() as i64) as usize;
                let next_val = opts[next];
                self.model.settings.cache_limit_mb = next_val;
                self.audio_cache.set_limit_mb(next_val);
                self.state_dirty = true;
            }
            Msg::ClearCache => {
                self.refresh_cache();
                self.model.overlay = Some(Overlay::ClearCache);
            }
            Msg::ConfirmClear => {
                self.close_overlay();
                self.audio_cache.clear_all();
                self.model.offline_tracks.clear();
                self.model.cache_bytes = 0;
                self.show_toast(
                    if eng { "Audio cache cleared" } else { "音频缓存已清空" },
                    cx.now,
                );
            }
            Msg::CycleLanguage => {
                self.model.settings.lang = self.model.settings.lang.next();
                self.state_dirty = true;
            }
            Msg::AdjustLanguage(delta) => {
                let all = [LangPref::Auto, LangPref::ZhCn, LangPref::En];
                let idx = all
                    .iter()
                    .position(|&l| l == self.model.settings.lang)
                    .unwrap_or(0);
                let next = (idx as i64 + delta as i64).rem_euclid(all.len() as i64) as usize;
                self.model.settings.lang = all[next];
                self.state_dirty = true;
            }
            Msg::Logout => self.model.overlay = Some(Overlay::Logout),
            Msg::ConfirmLogout(clear) => {
                self.switch_account(NcmClient::new(None), None, clear);
                self.show_toast(if eng { "Signed out" } else { "已退出账号" }, cx.now);
            }
            Msg::RefreshProfile => {
                self.spawn_profile_fetch();
                self.show_toast(
                    if eng { "Syncing account..." } else { "正在同步账号数据..." },
                    cx.now,
                );
            }
        }
    }
}

impl Drop for CloudWaveApp {
    fn drop(&mut self) {
        self.close_overlay();
        self.save_state_now();
        self.media.end();
    }
}

fn main() {
    install_signal_handlers();
    rayui::run(CloudWaveApp::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_controls_wait_for_release_after_focus_loss() {
        let mut controls = LocalControls::default();
        let idle = Input::default();
        let held = Input {
            busy: true,
            actions: vec![Action::Activate, Action::Select],
            ..Input::default()
        };
        controls.filter(Some(&idle));
        assert!(controls.filter(Some(&held)));
        assert!(controls.enabled);
        assert!(!controls.filter(None));
        assert!(!controls.enabled);
        assert!(!controls.filter(Some(&held)));
        assert!(!controls.enabled);
        assert!(!controls.filter(Some(&idle)));
        assert!(!controls.enabled);
        assert!(controls.filter(Some(&held)));
        assert!(controls.enabled);
    }
}
