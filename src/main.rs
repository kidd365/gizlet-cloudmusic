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
use cache::{AudioCache, CoverManager};
use companion::{CompanionEvent, CompanionServer};
use ncm::models::{AudioQuality, PlayMode, QrPollState, SearchKind, Track};
use ncm::NcmClient;
use pinyin::{Dictionary, SearchEditor};
use rayui::media::{Action as MediaAction, Command as MediaCommand, Info as MediaInfo, Item as MediaItem, Session as MediaSession, State as MediaState};
use rayui::platform::input::{Button, Controls};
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
struct SelectWatcher {
    controls: Option<Controls>,
    was_down: bool,
}

impl SelectWatcher {
    fn poll_pressed(&mut self, now: f64) -> bool {
        let controls = self.controls.get_or_insert_with(Controls::default);
        let raw = controls.read_raw(now);
        let down = raw.pad.down(Button::Select) || raw.keys.down(Button::Select);
        let pressed = down && !self.was_down;
        self.was_down = down;
        pressed
    }
}

struct CloudWaveApp {
    model: UiModel,
    store: Store,
    ncm: NcmClient,
    covers: Arc<CoverManager>,
    audio_cache: Arc<AudioCache>,
    audio: AudioEngine,
    dict: Option<Dictionary>,
    media: MediaSession,
    select_watcher: SelectWatcher,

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
    last_state_save: Instant,
    state_dirty: bool,
    was_hidden: bool,
    last_frame_pos_redraw: f64,
    now: f64,
}

impl CloudWaveApp {
    fn new() -> Self {
        let store = Store::open();
        let session = store.load_session();
        let saved_state = store.load_state();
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

        let app = Self {
            model,
            store,
            ncm,
            covers,
            audio_cache,
            audio: AudioEngine::new(),
            dict,
            media,
            select_watcher: SelectWatcher::default(),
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
        self.store.save_session(&sess);
    }

    fn spawn_discover_fetch(&self) {
        let ncm = self.ncm.clone();
        let tx = self.worker_tx.clone();
        let logged_in = ncm.is_logged_in();
        thread::spawn(move || {
            ncm.ensure_session();
            let ncm_t = ncm.clone();
            let ncm_h = ncm.clone();
            let ncm_d = ncm.clone();
            let t_top = thread::spawn(move || ncm_t.toplists().unwrap_or_default());
            let t_hot = thread::spawn(move || ncm_h.search_hot_detail().unwrap_or_default());
            let t_daily = thread::spawn(move || {
                if logged_in {
                    ncm_d.daily_recommend_playlists().unwrap_or_default()
                } else {
                    Vec::new()
                }
            });
            let personalized = ncm.personalized_playlists(12).unwrap_or_default();
            let toplists = t_top.join().unwrap_or_default();
            let hot_search = t_hot.join().unwrap_or_default();
            let daily_playlists = t_daily.join().unwrap_or_default();
            let _ = tx.send(WorkerMsg::DiscoverLoaded {
                personalized,
                toplists,
                daily_playlists,
                hot_search,
            });
        });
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

    fn start_playing_index(&mut self, index: usize, now: f64) {
        if index >= self.model.queue.len() {
            return;
        }
        self.model.queue_index = index;
        let track = self.model.queue[index].clone();
        self.state_dirty = true;

        // Update recent plays (keep max 100)
        self.model.recent_tracks.retain(|t| t.id != track.id);
        self.model.recent_tracks.insert(0, track.clone());
        self.model.recent_tracks.truncate(100);

        self.model.lyrics.clear();
        self.model.comments.clear();
        self.active_cover_path = None;
        self.active_cover_accent = None;
        self.audio.stop();
        self.audio.status = PlaybackStatus::Loading;
        self.model.stream_badge = self.model.settings.quality.short_badge().to_string();

        if let Some((path, color)) = self.covers.get_or_fetch(&track.cover_url) {
            self.active_cover_path = Some(path);
            self.active_cover_accent = Some(color);
        }

        let ncm = self.ncm.clone();
        let tx = self.worker_tx.clone();
        let quality = self.model.settings.quality;
        let track_id = track.id;
        thread::spawn(move || {
            let res = ncm.song_url_v1(track_id, quality);
            let _ = tx.send(WorkerMsg::StreamResolved {
                track_id,
                quality,
                res,
            });
            if let Ok(lines) = ncm.song_lyric(track_id) {
                let _ = tx.send(WorkerMsg::LyricsLoaded { track_id, lines });
            }
            if let Ok(comments) = ncm.song_hot_comments(track_id, 20) {
                let _ = tx.send(WorkerMsg::CommentsLoaded { track_id, comments });
            }
        });

        self.sync_media_session(true);
        let _ = now;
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
            thread::spawn(move || {
                let _ = tx.send(WorkerMsg::PersonalFmLoaded(ncm.personal_fm()));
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
                    self.audio.stop();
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
            PlaybackStatus::Playing | PlaybackStatus::Loading => MediaState::Playing,
            PlaybackStatus::Paused => MediaState::Paused,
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
        let queue_changed = self.last_media_queue_len != self.model.queue.len();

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
                .take(200)
                .map(|t| MediaItem::new(&t.name, Some(t.artists.as_str())))
                .collect();
            self.media.set_list(heading, items);
            self.last_media_queue_len = self.model.queue.len();
        }

        self.media.set_current(Some(self.model.queue_index));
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
        let ncm = self.ncm.clone();
        let tx = self.worker_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(WorkerMsg::QrKeyReady(ncm.login_qr_key()));
        });
        let _ = now;
    }

    fn open_companion(&mut self, now: f64) {
        if self.companion.is_none() {
            self.companion = CompanionServer::start(self.companion_tx.clone());
        }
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
                    url,
                    png_path: path,
                    status_text: if self.english() {
                        "Waiting for phone input...".into()
                    } else {
                        "等待手机扫码输入搜索词或 Cookie...".into()
                    },
                });
            }
        }
    }

    fn close_overlay(&mut self) {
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
        if q.is_empty() {
            return;
        }
        self.model.search_history.retain(|h| h != &q);
        self.model.search_history.insert(0, q.clone());
        self.model.search_history.truncate(24);
        self.state_dirty = true;
        self.model.loading_msg = Some(if self.english() {
            "Searching...".into()
        } else {
            "正在搜索...".into()
        });

        let ncm = self.ncm.clone();
        let tx = self.worker_tx.clone();
        let kind = self.model.search_kind;
        thread::spawn(move || {
            let res = ncm.cloudsearch(&q, kind, 40, 0);
            let _ = tx.send(WorkerMsg::SearchLoaded {
                query: q,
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
                if let Some(p) = profile {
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
                    Err(e) => self.show_toast(e, now),
                }
                true
            }
            WorkerMsg::SearchLoaded { query, kind, res } => {
                self.model.loading_msg = None;
                if query == self.model.search_query && kind == self.model.search_kind {
                    match res {
                        Ok(data) => self.model.search_results = data,
                        Err(e) => self.show_toast(e, now),
                    }
                }
                true
            }
            WorkerMsg::PersonalFmLoaded(res) => {
                self.model.loading_msg = None;
                match res {
                    Ok(tracks) if !tracks.is_empty() => {
                        self.model.is_fm_mode = true;
                        self.model.queue = tracks;
                        self.model.subpages.clear();
                        self.model.tab = MainTab::Playing;
                        self.start_playing_index(0, now);
                    }
                    Ok(_) => self.show_toast(
                        if eng { "FM returned no tracks" } else { "私人漫游暂无歌曲" },
                        now,
                    ),
                    Err(e) => self.show_toast(e, now),
                }
                true
            }
            WorkerMsg::StreamResolved {
                track_id,
                quality,
                res,
            } => {
                let is_current = self
                    .model
                    .queue
                    .get(self.model.queue_index)
                    .is_some_and(|t| t.id == track_id);
                if !is_current {
                    return false;
                }
                let track = self.model.queue[self.model.queue_index].clone();
                match res {
                    Ok(info) => {
                        let actual_q = AudioQuality::from_api_level(&info.level);
                        let cache_path = self.audio_cache.path_for(track_id, actual_q);
                        let kbps = info.bitrate / 1000;
                        let trial_tag = if info.is_trial { " TRIAL" } else { "" };
                        self.model.stream_badge =
                            format!("{} {}K{trial_tag}", info.format, kbps.max(128));
                        let cache_ref = Arc::clone(&self.audio_cache);
                        let track_for_cb = track.clone();
                        let on_cached: Option<Box<dyn FnOnce(PathBuf) + Send>> =
                            Some(Box::new(move |p| {
                                cache_ref.record_cached(track_for_cb, actual_q, &p);
                            }));
                        self.audio.start_stream(
                            info.url,
                            cache_path,
                            info.format,
                            self.model.stream_badge.clone(),
                            track.duration_secs(),
                            on_cached,
                        );
                        if info.is_trial {
                            self.show_toast(
                                if eng {
                                    "VIP track: playing 30s preview (sign in VIP for full track)"
                                } else {
                                    "VIP 歌曲试听片段（登录黑胶 VIP 可听完整版）"
                                },
                                now,
                            );
                        }
                        self.sync_media_session(true);
                    }
                    Err(e) => {
                        let _ = quality;
                        self.audio.stop();
                        self.show_toast(e, now);
                        self.sync_media_session(true);
                    }
                }
                true
            }
            WorkerMsg::LyricsLoaded { track_id, lines } => {
                if self
                    .model
                    .queue
                    .get(self.model.queue_index)
                    .is_some_and(|t| t.id == track_id)
                {
                    self.model.lyrics = lines;
                    return true;
                }
                false
            }
            WorkerMsg::CommentsLoaded { track_id, comments } => {
                if self
                    .model
                    .queue
                    .get(self.model.queue_index)
                    .is_some_and(|t| t.id == track_id)
                {
                    self.model.comments = comments;
                    return true;
                }
                false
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
                    self.ncm.set_raw_cookie(&cookie);
                    self.save_session_now();
                    self.close_overlay();
                    self.spawn_profile_fetch();
                    self.spawn_discover_fetch();
                    self.show_toast(
                        if eng {
                            "Signed in to NetEase Cloud Music!"
                        } else {
                            "登录成功！正在同步歌单与黑胶会员信息"
                        },
                        now,
                    );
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
        self.audio.status == PlaybackStatus::Stopped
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
        let mut redraw = self.was_hidden && !is_hidden;
        self.was_hidden = is_hidden;

        // 1. Pump audio engine every tick (background-safe!)
        self.audio.tick(!is_hidden);
        if let Some(err) = self.audio.last_error.take() {
            self.show_toast(err, cx.now);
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
                self.audio.pause();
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
                    MediaCommand::Pause => self.audio.pause(),
                    MediaCommand::Next => self.advance_track(1, cx.now),
                    MediaCommand::Previous => self.advance_track(-1, cx.now),
                    MediaCommand::Seek(secs) => self.audio.seek(secs),
                    MediaCommand::SkipTo(idx) => {
                        if idx < self.model.queue.len() {
                            self.start_playing_index(idx, cx.now);
                        }
                    }
                    MediaCommand::Stop => self.audio.stop(),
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
        while let Ok(ev) = self.companion_rx.try_recv() {
            match ev {
                CompanionEvent::SearchQuery(q) => {
                    self.close_overlay();
                    self.run_search(q);
                    redraw = true;
                }
                CompanionEvent::CookieUpdate(c) => {
                    self.ncm.set_raw_cookie(&c);
                    self.save_session_now();
                    self.close_overlay();
                    self.spawn_profile_fetch();
                    self.spawn_discover_fetch();
                    self.show_toast(
                        if self.english() {
                            "Cookie imported — syncing account"
                        } else {
                            "Cookie 已导入，正在同步账号"
                        },
                        cx.now,
                    );
                    redraw = true;
                }
            }
        }

        // 6. Poll QR login status every 2 seconds while QR dialog is open
        if let Some(Overlay::QrLogin {
            key,
            expired: false,
            ..
        }) = &self.model.overlay
        {
            if self.last_qr_poll.elapsed() >= Duration::from_secs(2) {
                self.last_qr_poll = Instant::now();
                let ncm = self.ncm.clone();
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
        if self.model.overlay.is_none() && self.select_watcher.poll_pressed(cx.now) {
            self.model.subpages.clear();
            self.model.tab = MainTab::Playing;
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
                // Smooth 30-60Hz visualizer & spinning vinyl animation on Now Playing stage
                redraw = true;
            } else if (cx.now - self.last_frame_pos_redraw) >= 0.4 {
                self.last_frame_pos_redraw = cx.now;
                redraw = true;
            }
        }

        redraw
    }

    fn view(&self) -> Element<Msg> {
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
        let eng = self.english();
        match msg {
            Msg::SelectTab(idx) => {
                self.model.tab = MainTab::from_index(idx);
                if self.model.tab == MainTab::Library {
                    self.model.offline_tracks = self.audio_cache.list_offline_tracks();
                    self.model.cache_bytes = self.audio_cache.total_bytes();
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
                self.model.loading_msg = Some(if eng { "Tuning Personal FM..." } else { "正在开启私人漫游..." }.into());
                let ncm = self.ncm.clone();
                let tx = self.worker_tx.clone();
                thread::spawn(move || {
                    let _ = tx.send(WorkerMsg::PersonalFmLoaded(ncm.personal_fm()));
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
                self.model.offline_tracks = self.audio_cache.list_offline_tracks();
                self.model.cache_bytes = self.audio_cache.total_bytes();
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
                self.spawn_discover_fetch();
                self.show_toast(
                    if eng { "Refreshing recommendations..." } else { "正在刷新推荐歌单..." },
                    cx.now,
                );
            }
            Msg::PlayTrackAt(tracks, idx) => {
                if tracks.is_empty() {
                    return;
                }
                self.model.is_fm_mode = false;
                self.model.queue = tracks;
                self.model.subpages.clear();
                self.model.tab = MainTab::Playing;
                self.start_playing_index(idx.min(self.model.queue.len() - 1), cx.now);
            }
            Msg::PlaySubPageAll => {
                if let Some(sub) = self.model.subpages.last() {
                    if let Some(tracks) = sub.tracks() {
                        let list = tracks.to_vec();
                        self.update(Msg::PlayTrackAt(list, 0), cx);
                    }
                }
            }
            Msg::PlayFromQueue(idx) => {
                self.start_playing_index(idx, cx.now);
            }
            Msg::RemoveFromQueue(idx) => {
                if idx < self.model.queue.len() {
                    self.model.queue.remove(idx);
                    if self.model.queue.is_empty() {
                        self.audio.stop();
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
                    PlaybackStatus::Playing => self.audio.pause(),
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
                self.model.subpages.clear();
                self.model.tab = MainTab::Playing;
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
            Msg::SetQuality(q) => {
                self.model.settings.quality = q;
                self.model.overlay = None;
                self.state_dirty = true;
                self.show_toast(q.label(eng), cx.now);
                if !self.model.queue.is_empty() && self.audio.status != PlaybackStatus::Stopped {
                    self.start_playing_index(self.model.queue_index, cx.now);
                }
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
            Msg::Logout => {
                self.ncm.clear_login_cookies();
                self.model.profile = None;
                self.model.created_playlists.clear();
                self.model.subscribed_playlists.clear();
                self.model.liked_ids.clear();
                self.save_session_now();
                self.state_dirty = true;
                self.spawn_discover_fetch();
                self.show_toast(
                    if eng { "Signed out" } else { "已退出账号" },
                    cx.now,
                );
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
        self.save_state_now();
        self.media.end();
    }
}

fn main() {
    install_signal_handlers();
    rayui::run(CloudWaveApp::new());
}
