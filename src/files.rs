use crate::local::{self, Card, FileTrack, Issue, StartPage};
use crate::{CloudWaveApp, DecoderHandle, MainTab, SubPage, Track, WorkerMsg};
use std::time::Instant;

impl CloudWaveApp {
    pub(super) fn open_start_page(&mut self) {
        self.model.tab = MainTab::Library;
        match self.model.settings.start {
            StartPage::Discover => {
                self.model.tab = MainTab::Discover;
                self.spawn_discover_fetch();
            }
            StartPage::Local => self.model.subpages.push(SubPage::Local),
            StartPage::Recent => self
                .model
                .subpages
                .push(SubPage::RecentPlays(self.model.recent_tracks.clone())),
            StartPage::Queue => self.model.subpages.push(SubPage::Collection(
                if self.english() {
                    "Last list"
                } else {
                    "上次歌单"
                }
                .into(),
                self.model.queue.clone(),
            )),
        }
        if self.model.settings.start == StartPage::Discover && self.ncm.is_logged_in() {
            self.spawn_profile_fetch();
        }
    }

    pub(super) fn current_file(&self) -> Option<&FileTrack> {
        self.model
            .queue
            .get(self.model.queue_index)?
            .local
            .as_deref()
    }

    pub(super) fn position(&self) -> f64 {
        if self.audio.has_decoder() {
            self.audio.position()
        } else {
            self.model.resume_ms as f64 / 1000.
        }
    }

    pub(super) fn remember_position(&mut self) {
        if self.audio.has_decoder() {
            self.model.resume_ms = (self.audio.position() * 1000.).round() as u64;
            if self.model.private {
                return;
            }
            if let Some(track) = self
                .model
                .queue
                .get(self.model.queue_index)
                .filter(|track| track.local.is_some())
            {
                self.model
                    .library
                    .positions
                    .insert(track.id, self.model.resume_ms);
            }
        }
    }

    pub(super) fn poll_card(&mut self) -> bool {
        self.card_poll = Instant::now();
        let detected = Card::detect(&local::root());
        let denied = detected
            .as_ref()
            .is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied);
        let card = detected.ok();
        if card == self.model.card {
            if card.is_none() && denied != self.model.scan_error {
                self.model.scan_error = denied;
                return true;
            }
            return false;
        }
        self.cancel_transition();
        if self.current_file().is_some() && self.model.card.is_some() {
            self.remember_position();
            self.stop_playback();
            self.model.file_cover = None;
            self.active_cover_path = None;
            self.model.lyrics.clear();
            self.model.fetching_lyrics = false;
            let warning = Issue::Missing.message(self.english());
            self.model.playback_error = Some(warning.into());
            self.show_toast(warning, self.now);
            self.sync_media_session(true);
            self.state_dirty = true;
        }
        self.model.card = card;
        if self.current_file().is_some_and(|file| {
            self.model
                .card
                .as_ref()
                .is_some_and(|card| card.volume == file.volume)
        }) {
            self.model.playback_error = None;
        }
        self.rescan();
        self.model.scan_error = denied;
        true
    }

    pub(super) fn rescan(&mut self) {
        self.model.batch=Default::default();
        self.scan_id = self.scan_id.wrapping_add(1);
        let serial = self.scan_id;
        self.model.scanning = self.model.card.is_some();
        self.model.scan_error = false;
        if let Some(card) = self.model.card.clone() {
            let sender = self.worker_tx.clone();
            let prefs = self.model.library.clone();
            std::thread::spawn(move || {
                let _ = sender.send(WorkerMsg::Scanned(serial, local::scan(&card, &prefs)));
            });
        }
    }

    pub(super) fn accept_scan(
        &mut self,
        serial: u64,
        result: std::io::Result<local::Catalog>,
    ) -> bool {
        if serial != self.scan_id {
            return false;
        }
        self.model.scanning = false;
        self.model.scan_error = result.is_err();
        if let Ok(catalog) = result {
            for track in &catalog.tracks {
                let file = track.local.as_ref().unwrap();
                self.model
                    .library
                    .added
                    .entry(track.id)
                    .or_insert(file.added);
            }
            self.model.catalog = catalog;
            self.state_dirty = true;
        }
        true
    }

    pub(super) fn record_play(&mut self, track: &Track) {
        self.activity.counted = false;
        if self.model.private {
            return;
        }
        self.model
            .library
            .last_heard
            .insert(track.id, crate::cache::now_secs());
        self.model.recent_tracks.retain(|item| item.id != track.id);
        self.model.recent_tracks.insert(0, track.clone());
        self.model.recent_tracks.truncate(100);
        self.state_dirty = true;
    }

    pub(super) fn play_file(&mut self, track: Track) {
        let file = track.local.as_deref().unwrap();
        let path = self
            .model
            .card
            .as_ref()
            .ok_or(Issue::Missing)
            .and_then(|card| card.resolve(file, &self.model.library))
            .and_then(|path| file.issue.map_or(Ok(path), Err));
        let path = match path {
            Ok(path) => path,
            Err(issue) => {
                self.audio.stop();
                self.model.fetching_lyrics = false;
                self.model.playback_error = Some(issue.message(self.english()).into());
                return;
            }
        };
        self.model.stream_badge = format!("TF2 · {}", file.format());
        let decoder =
            DecoderHandle::file(path.clone(), file, track.duration_secs(), self.position());
        self.audio.activate(decoder, false);
        self.set_effects();
        self.record_play(&track);
        self.load_file_assets(track, path);
    }

    pub(super) fn load_file_assets(&self, track: Track, path: std::path::PathBuf) {
        let sender = self.worker_tx.clone();
        let serial = self.serial;
        let cache = self.store.cache_dir.join("local-art");
        std::thread::spawn(move || {
            let (mut lines, art) = local::assets(&path, track.local.as_ref().unwrap(), &cache);
            if track.local.as_ref().unwrap().cue.is_some() {
                lines.retain(|line| line.time_ms == u64::MAX || line.time_ms < track.duration_ms);
            }
            let _ = sender.send(WorkerMsg::FileAssets(serial, lines, art));
        });
    }
}
