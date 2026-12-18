use super::*;
use crate::local::{Card, StartPage};
use crate::matching::Edit;

#[test]
fn offline_start_pages_smart_lists_and_local_pins() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let mut first = app.model.queue[0].clone();
    let now = cache::now_secs();
    let old = now.saturating_sub(31 * 86400);
    let file = first.local.as_mut().unwrap();
    file.added = old;
    file.issue = None;
    let mut second = first.clone();
    let file = second.local.as_mut().unwrap();
    file.path = "Music/other.mp3".into();
    file.added = now;
    second.id = file.id();
    app.model.catalog.tracks = vec![first.clone(), second.clone()];
    app.model.recent_tracks = vec![second.clone()];
    for page in [StartPage::Local, StartPage::Recent, StartPage::Queue] {
        app.model.subpages.clear();
        app.model.settings.start = page;
        app.open_start_page();
        let displayed = app.model.subpages.last().unwrap();
        match page {
            StartPage::Local => assert!(matches!(displayed, SubPage::Local)),
            StartPage::Recent => assert_eq!(displayed.tracks().unwrap()[0].id, second.id),
            StartPage::Queue => assert_eq!(displayed.tracks().unwrap(), &app.model.queue),
            _ => unreachable!(),
        }
        assert!(!app.discover_started);
    }
    let library = &mut app.model.library;
    let tracks = &app.model.catalog.tracks;
    library.last_heard.insert(first.id, now);
    assert_eq!(Filter::New.select(tracks, library, None), [second.clone()]);
    assert_eq!(
        Filter::Forgotten.select(tracks, library, None),
        [second.clone()]
    );
    assert_eq!(
        Filter::Lossless.select(tracks, library, None),
        [first.clone()]
    );
    library.hidden.insert(second.id);
    assert!(Filter::New.select(tracks, library, None).is_empty());
    assert_eq!(Filter::Hidden.select(tracks, library, None), [second]);
    app.list_action(lists::Command::PinFilter(Filter::Artist("Band".into())));
    app.list_action(lists::Command::PinFilter(Filter::Album("Concert".into())));
    app.save_state_now();
    assert_eq!(app.store.load_state().library.pins.len(), 2);
    app.data_action(personal::Data::Clear);
    assert!(app.model.library.last_heard.is_empty());
    assert!(app.model.recent_tracks.is_empty());
    assert_eq!(app.model.library.pins.len(), 2);
}

#[test]
fn album_stop_honors_order_and_shuffle() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let first = app.model.queue[0].clone();
    app.model.queue.push(first.clone());
    let mut another = first;
    another.album = "Another".into();
    app.model.queue.push(another);
    app.model.transport.album = true;
    app.sound_action(transport::Change::Stop);
    app.sound_action(transport::Change::Stop);
    assert_eq!(app.model.transport.stop, 2);
    assert!(!app.model.transport.stops(&app.model.queue, 0));
    assert!(app.model.transport.stops(&app.model.queue, 1));
    app.model.play_mode = PlayMode::Shuffle;
    app.model.transport.stop = 1;
    app.sound_action(transport::Change::Stop);
    assert_eq!(app.model.transport.stop, 0);
}

#[test]
fn backup_preview_restore_and_online_pins_are_account_scoped() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let pins = [
        lists::Destination::Playlist(1),
        lists::Destination::Artist(1),
        lists::Destination::Album(1),
    ];
    for destination in pins {
        app.list_action(lists::Command::PinOnline(destination, "sample".into()));
    }
    assert_eq!(app.model.library.online_pins.len(), 3);
    app.model.settings.large_ui = true;
    app.model.library.favorites = app.model.queue.clone();
    app.data_action(personal::Data::Export);
    let file = app.store.save_dir.join("cloudwave-backup.json");
    assert!(file.exists());
    let raw = std::fs::read_to_string(&file).unwrap();
    assert!(!raw.contains("session") && !raw.contains("cookie"));
    app.model.settings.large_ui = false;
    app.model.library.online_pins.clear();
    app.model.library.favorites.clear();
    app.data_action(personal::Data::Preview);
    assert!(app.model.preview.is_some());
    assert!(app.model.library.online_pins.is_empty());
    app.data_action(personal::Data::Restore);
    assert!(app.model.settings.large_ui);
    assert_eq!(app.model.library.favorites.len(), 1);
    assert_eq!(app.store.load_state().library.online_pins.len(), 3);
    assert!(!app
        .root
        .account(42)
        .save_dir
        .join("cloudwave-backup.json")
        .exists());
    app.list_action(lists::Command::PinOnline(pins[0], "renamed".into()));
    assert_eq!(app.model.library.online_pins.len(), 2);
    std::fs::write(file, b"bad backup").unwrap();
    app.data_action(personal::Data::Preview);
    assert!(app.model.preview.is_none());
    app.data_action(personal::Data::Restore);
    assert_eq!(app.model.library.online_pins.len(), 2);
}

#[test]
fn stopping_matching_does_not_require_a_current_track() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    app.model.queue.clear();
    let volume = app.model.card.as_ref().unwrap().volume.clone();
    let directory = PathBuf::from("Music");
    app.folder_permission(directory.clone());
    assert!(app
        .model
        .library
        .matches
        .folders
        .contains(&(volume.clone(), directory.clone())));
    assert!(!app
        .model
        .library
        .matches
        .folders
        .contains(&(volume, "Music/secret".into())));
    app.pause_matching();
    assert!(app.model.library.matches.paused);
    app.folder_permission(directory);
    assert!(app.model.library.matches.folders.is_empty());
    assert!(app.worker_rx.try_recv().is_err());
}

#[test]
fn cache_sort_expiry_filter_shared_cover_and_selective_deletion() {
    use ncm::models::SongStreamInfo;
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let mut song = app.model.queue[0].clone();
    song.local = None;
    song.cover_url = "https://example.invalid/album.jpg".into();
    let cache = app.audio_cache.clone();
    let now = cache::now_secs();
    for (id, size) in [(1, 1200), (2, 3600)] {
        let part = app.store.cache_dir.join("fixture.part");
        std::fs::write(&part, vec![1u8; size]).unwrap();
        let info = SongStreamInfo {
            url: String::new(),
            level: "standard".into(),
            format: "MP3".into(),
            bitrate: 128000,
            is_trial: false,
            offline: true,
            valid_until: now + 60,
        };
        song.id = id;
        cache.record_cached(song.clone(), &info, &part, cache.invalidate_pending());
    }
    app.model.by_size = true;
    app.model.only_available = true;
    app.refresh_cache();
    assert_eq!(app.model.offline_tracks[0].id, 2);
    assert_eq!(app.model.cache_summary[&2], (3600, now + 60));
    assert!(cache.exclusive_cover(1).is_none());
    let art = cache::cover_file_path(&app.store.cache_dir.join("covers"), &song.cover_url);
    std::fs::write(&art, b"thumbnail").unwrap();
    cache.remove(2);
    assert!(art.exists());
    assert_eq!(cache.total_bytes(), 1200);
    app.covers.remove(&cache.exclusive_cover(1).unwrap());
    assert!(!art.exists());
    assert!(cache.lookup(1, AudioQuality::Standard, false).is_some());
    let index = app.store.cache_dir.join("audio/offline_index.json");
    let mut entries: Vec<cache::OfflineTrackEntry> =
        serde_json::from_slice(&std::fs::read(&index).unwrap()).unwrap();
    entries[0].valid_until = now;
    std::fs::write(index, serde_json::to_vec(&entries).unwrap()).unwrap();
    app.audio_cache = AudioCache::new(&app.store.cache_dir, 64);
    app.refresh_cache();
    assert!(app.model.offline_tracks.is_empty());
    assert!(app
        .audio_cache
        .lookup(1, AudioQuality::Standard, false)
        .is_none());
    app.model.only_available = false;
    app.refresh_cache();
    assert_eq!(app.model.offline_tracks.len(), 1);
    assert_eq!(app.model.cache_summary[&1].1, 0);
}

#[test]
fn rejected_url_retries_without_losing_checkpoint_or_overwriting_wifi_settings() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    app.model.queue[0].local = None;
    app.model.queue[0].id = 1;
    app.model.resume_ms = 5600;
    app.model.network = Some("studio".into());
    app.model
        .settings
        .wifi
        .insert("studio".into(), AudioQuality::Lossless);
    app.model.retain_quality(AudioQuality::HiRes);
    assert_eq!(app.model.settings.quality, AudioQuality::ExHigh);
    assert_eq!(app.model.preferred_quality(), AudioQuality::HiRes);
    app.fail_stream("Audio probe error: HTTP error: status code 403", true);
    assert_eq!(app.network.attempts, 1);
    assert!(app.network.retry.is_some());
    assert_eq!(app.model.resume_ms, 5600);
    app.media_command(MediaCommand::Pause, 0.);
    app.process_worker_msg(WorkerMsg::Network(Some("cafe".into())), 0.);
    assert!(app.network.retry.is_none());
    assert_eq!(app.model.preferred_quality(), AudioQuality::ExHigh);
    app.fail_stream("Cache write error: No space left on device", true);
    assert!(app.network.retry.is_none());
    app.fail_stream("Track unavailable (code 403)", true);
    assert!(app.network.retry.is_none());
    assert_eq!(app.model.resume_ms, 5600);
}

#[test]
fn long_queue_checkpoint_cannot_restore_another_song() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let id = app.model.queue[0].id;
    app.save_state_now();
    app.store.checkpoint(id, 0, 30025, &app.model.library.week);
    let state = app.store.load_state();
    assert_eq!(state.resume_ms, 30025);
    assert_eq!(state.library.positions[&id], 30025);
    app.store.checkpoint(5, 0, 30025, &app.model.library.week);
    assert_eq!(app.store.load_state().resume_ms, 0);
    app.store.checkpoint(id, 1, 30025, &app.model.library.week);
    assert_eq!(app.store.load_state().resume_ms, 0);
    app.save_state_now();
    assert!(!app.store.save_dir.join("position.json").exists());
}

#[test]
fn system_queue_navigation_and_transport_invalidation() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let sample = app.model.queue[0].clone();
    app.model.queue = (0..202)
        .map(|index| {
            let mut song = sample.clone();
            song.name = format!("Track {index}");
            song.id = index;
            song
        })
        .collect();
    app.media_command(MediaCommand::SkipTo(199), 0.);
    assert_eq!(app.model.queue_index, 199);
    assert_eq!(app.media_offset, 0);
    app.media_command(MediaCommand::Next, 0.);
    assert_eq!(app.media_offset, 200);
    assert_eq!(app.model.queue_index, 200);
    app.media_command(MediaCommand::SkipTo(1), 0.);
    assert_eq!(app.model.queue_index, 201);
    app.list_action(lists::Command::QueueMove(201, -1));
    assert_eq!(app.last_media_track_id, Some(201));
    assert_eq!(app.model.queue_index, 200);
    assert_eq!(app.last_media_queue_len, 202);
    app.media_command(MediaCommand::Previous, 0.);
    assert_eq!(app.media_offset, 0);
    app.audio.status = PlaybackStatus::Loading;
    app.transition.index = Some(201);
    app.media_command(MediaCommand::Pause, 0.);
    assert!(app.transition.index.is_none());
    assert_eq!(app.audio.status, PlaybackStatus::Paused);
    let serial = app.serial;
    app.media_command(MediaCommand::Stop, 0.);
    assert!(app.serial > serial);
    assert_eq!(app.audio.status, PlaybackStatus::Stopped);
}

#[test]
fn account_switch_keeps_guest_alone_and_rejects_old_channel() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    app.model.library.favorites = app.model.queue.clone();
    let old = app.worker_tx.clone();
    let mut account = AppStateFile::default();
    account.settings.start = StartPage::Local;
    app.root.account(77).save_state(&account);
    let new_user = ncm::models::UserProfile {
        uid: 77,
        ..Default::default()
    };
    app.switch_account(NcmClient::new(None), Some(new_user), false);
    assert!(old
        .send(WorkerMsg::FileAssets(0, local::lyrics("wrong"), None))
        .is_err());
    assert!(app.model.library.favorites.is_empty());
    assert!(app.model.queue.is_empty());
    app.model.search_history = vec!["private account".into()];
    app.switch_account(NcmClient::new(None), None, false);
    assert_eq!(app.model.library.favorites.len(), 1);
    assert!(app.model.search_history.is_empty());
    assert_eq!(
        app.root.account(77).load_state().search_history,
        ["private account"]
    );
    assert_eq!(app.model.queue[0].name, "test");
}

#[test]
fn guest_playlist_insert_and_offline_fallback() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let mut online = app.model.queue[0].clone();
    online.id = 42;
    online.local = None;
    let mut original = app.model.queue[0].clone();
    original.local.as_mut().unwrap().issue = None;
    original.local.as_mut().unwrap().path = "Music/removed.mp3".into();
    app.model.queue.push(original.clone());
    app.model
        .subpages
        .push(SubPage::Collection("Cloud".into(), vec![online.clone()]));
    app.naming = Some(None);
    app.list_action(lists::Command::Save("First".into()));
    app.naming = Some(Some(0));
    app.list_action(lists::Command::Save("Second".into()));
    for command in [
        lists::Command::Enqueue(true),
        lists::Command::Add(0),
        lists::Command::Enqueue(false),
    ] {
        app.list_action(lists::Command::Open(lists::Panel::Actions(0)));
        app.list_action(command);
    }
    assert_eq!(app.model.queue.len(), 4);
    assert_eq!(app.model.queue[1].id, 42);
    assert_eq!(app.model.queue[3].id, 42);
    app.list_action(lists::Command::Pin(0));
    let list = &app.model.library.lists[0];
    assert_eq!(list.name, "Second");
    assert_eq!(list.songs[0].id, 42);
    assert!(list.pinned);
    app.model.queue_index = 1;
    app.network.attempts = 2;
    app.fail_stream("disconnected", true);
    assert_eq!(app.model.queue_index, 2);
    assert_eq!(app.model.queue[2], original);
    assert_eq!(app.model.queue[1], online);
    assert!(app.model.playback_error.is_some());
}

struct Fixture {
    directory: PathBuf,
    app: Option<CloudWaveApp>,
}

impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("cw-app-{}", getrandom::u64().unwrap()));
        let root = Store {
            save_dir: directory.join("save"),
            cache_dir: directory.join("cache"),
        };
        let mut state = AppStateFile::default();
        state.settings.start = StartPage::Local;
        root.account(0).save_state(&state);
        let card = directory.join("card");
        std::fs::create_dir_all(card.join("Music")).unwrap();
        std::fs::write(card.join("Music/test.wav"), b"original").unwrap();
        let mut app = CloudWaveApp::from_store(root);
        let card = Card::detect(&card).unwrap();
        app.model.catalog = local::scan(&card, &app.model.library).unwrap();
        app.model.card = Some(card);
        app.model.queue = app.model.catalog.tracks.clone();
        assert!(!app.discover_started);
        Self {
            directory,
            app: Some(app),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.app.take();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn offline_profile_and_stale_work_are_isolated() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    app.model.resume_ms = 1150;
    let song = app.model.queue[0].clone();
    app.record_play(&song);
    app.save_state_now();
    app.data_action(personal::Data::Private);
    app.model.queue[0].name = "private".into();
    app.model.resume_ms = 9900;
    app.record_play(&app.model.queue[0].clone());
    app.save_state_now();
    let saved = app.store.load_state();
    assert_eq!(saved.queue[0].name, "test");
    assert_eq!(saved.resume_ms, 1150);
    assert_eq!(saved.recent_tracks[0].name, "test");
    app.model.library.matches.paused = true;
    app.load_matches(true);
    assert!(!app.model.results.pending);
    assert!(app.worker_rx.try_recv().is_err());
    app.stop_playback();
    assert!(!app.process_worker_msg(WorkerMsg::FileAssets(0, local::lyrics("old"), None), 0.));
    assert!(app.model.lyrics.is_empty());
    let before = app.scan_id;
    app.scan_id += 1;
    assert!(!app.accept_scan(before, Ok(Default::default())));
    assert_eq!(app.model.catalog.tracks.len(), 1);
    assert!(app.accept_scan(app.scan_id, Err(std::io::ErrorKind::Interrupted.into())));
    assert_eq!(app.model.catalog.tracks.len(), 1);
    app.audio_cache.clear_all();
    assert_eq!(
        std::fs::read(fixture.directory.join("card/Music/test.wav")).unwrap(),
        b"original"
    );
    app.network.retry = Some(Instant::now());
    app.pause_playback();
    assert!(app.network.retry.is_none());
    app.model.network = Some("first".into());
    app.model
        .settings
        .wifi
        .insert("first".into(), AudioQuality::Standard);
    assert_eq!(app.model.preferred_quality(), AudioQuality::Standard);
    app.process_worker_msg(WorkerMsg::Network(Some("second".into())), 0.);
    assert_eq!(app.model.preferred_quality(), app.model.settings.quality);
    app.process_worker_msg(WorkerMsg::Network(Some("first".into())), 0.);
    assert_eq!(app.model.preferred_quality(), AudioQuality::Standard);
}

fn wait_for_matches(app: &mut CloudWaveApp) {
    let start = Instant::now();
    while app.model.results.pending {
        assert!(start.elapsed() < Duration::from_secs(65));
        let message = app.worker_rx.recv_timeout(Duration::from_secs(45)).unwrap();
        app.process_worker_msg(message, 0.);
    }
}

#[test]
#[ignore = "Checks a public guest stream and cancels the warmup after first PCM"]
fn live_guest_stream_preroll_and_cancel() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    assert!(!app.ncm.is_logged_in());
    let songs = app
        .ncm
        .cloudsearch("轻音乐", SearchKind::Song, 10, 0)
        .unwrap()
        .songs;
    let mut resolved = 0;
    for song in songs.into_iter().filter(|song| !song.is_vip()).take(4) {
        let Ok(info) = app.ncm.song_url_v1(song.id, AudioQuality::Standard) else {
            continue;
        };
        assert!(!info.is_trial || !info.offline);
        if info.is_trial || info.valid_until <= cache::now_secs() + 12 {
            continue;
        }
        resolved += 1;
        let index = app.model.queue.len();
        app.model.queue.push(song);
        app.transition.index = Some(index);
        app.audio.status = PlaybackStatus::Playing;
        let generation = app.transition.generation;
        app.prefetch(generation, index, info.clone());
        let start = Instant::now();
        let decoder = app.transition.decoder.as_ref().unwrap();
        while !decoder.ring.ready()
            && decoder.status.error.lock().unwrap().is_none()
            && start.elapsed() < Duration::from_secs(20)
        {
            thread::sleep(Duration::from_millis(20));
        }
        let ready = decoder.ring.ready();
        let rate = decoder.status.source_rate.load(Ordering::Relaxed);
        println!(
            "Guest preroll {} Hz, {} samples, {:?}",
            rate,
            decoder.ring.len(),
            start.elapsed()
        );
        app.pause_playback();
        assert!(app.transition.decoder.is_none());
        app.prefetch(generation, index, info);
        assert!(app.transition.decoder.is_none());
        assert_eq!(app.audio.status, PlaybackStatus::Paused);
        if ready && rate > 0 {
            return;
        }
    }
    panic!("No guest audio reached PCM preroll. Resolved {resolved} authorized streams");
}

#[test]
#[ignore = "Public NetEase search fixture, no files or fingerprints sent"]
fn authorized_metadata_and_revoked_offline_reuse() {
    let mut fixture = Fixture::new();
    let app = fixture.app.as_mut().unwrap();
    let source = &mut app.model.queue[0];
    source.name = "晴天".into();
    source.artists = "周杰伦".into();
    source.duration_ms = 0;
    let local_id = source.id;
    app.load_matches(true);
    assert!(!app.model.results.pending);
    app.edit_metadata(Edit::Authorize);
    wait_for_matches(app);
    assert!(!app.model.results.options.is_empty(), "No candidates");
    app.edit_metadata(Edit::Pick(true, Some(0)));
    wait_for_matches(app);
    assert!(!app.model.lyrics.is_empty(), "Missing matched lyrics");
    let lyric_id = app.model.library.matches.versions[&local_id].lyrics;
    app.edit_metadata(Edit::Pick(false, Some(1)));
    wait_for_matches(app);
    assert!(
        app.model
            .file_cover
            .as_ref()
            .is_some_and(|path| path.is_file()),
        "Missing cover"
    );
    let selected = &app.model.library.matches.versions[&local_id];
    assert!(selected.art_locked && selected.lyrics_locked);
    assert_ne!(selected.art, lyric_id);
    app.edit_metadata(Edit::Timing(1));
    assert_eq!(app.model.lyric_time(1.0), 900);
    app.edit_metadata(Edit::Authorize);
    wait_for_matches(app);
    assert!(app.model.library.matches.folders.is_empty());
    assert!(app
        .model
        .file_cover
        .as_ref()
        .is_some_and(|path| path.is_file()));
    assert!(!app.model.lyrics.is_empty());
    assert_eq!(app.model.queue[0].id, local_id);
    assert!(app.model.queue[0].local.is_some());
    app.save_state_now();
    let preferences = app.store.load_state().library;
    assert_eq!(preferences.matches.versions[&local_id].lyrics, lyric_id);
    app.edit_metadata(Edit::Pick(true, None));
    assert_eq!(app.model.offset_ms(), 0);
    assert!(app.model.library.matches.versions[&local_id].art_locked);
    wait_for_matches(app);
}
