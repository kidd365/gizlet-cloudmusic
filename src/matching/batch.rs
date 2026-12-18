use super::{confident, folder, Corrections, MetadataSource, Request};
use crate::local::{self, Card, Preferences};
use crate::{CloudWaveApp, Track, WorkerMsg};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[derive(Default)]
pub struct Batch {
    key: Option<(String, PathBuf)>,
    request: Option<Request>,
    serial: u64,
    total: usize,
    done: usize,
    updated: usize,
}

impl Batch {
    pub fn pause(&mut self) {
        self.request = None;
    }

    pub(super) fn label(&self, key: &(String, PathBuf), english: bool) -> String {
        let same = self.key.as_ref() == Some(key);
        let label = match (
            self.request.is_some(),
            same && self.done < self.total,
            english,
        ) {
            (true, _, true) => "Pause folder",
            (true, _, false) => "暂停批量匹配",
            (false, true, true) => "Resume folder",
            (false, true, false) => "继续匹配本目录",
            (false, false, true) => "Match folder",
            (false, false, false) => "批量匹配本目录",
        };
        if self.total > 0 && (same || self.request.is_some()) {
            let updated = if english { "updated" } else { "已补全" };
            format!(
                "{label} · {}/{} · {updated} {}",
                self.done, self.total, self.updated
            )
        } else {
            label.into()
        }
    }
}

fn targets<'a>(
    tracks: &'a [Track],
    key: &(String, PathBuf),
    prefs: &Preferences,
) -> Vec<&'a Track> {
    if prefs.matches.paused || !prefs.matches.folders.contains(key) {
        return vec![];
    }
    tracks
        .iter()
        .filter(|track| {
            track.local.as_ref().is_some_and(|file| {
                file.issue.is_none() && folder(file) == *key && local::included(&file.path, prefs)
            })
        })
        .collect()
}

fn missing(
    source: &MetadataSource,
    card: &Card,
    track: &Track,
    prefs: &Preferences,
    art_dir: &Path,
) -> Option<Corrections> {
    let file = track.local.as_deref()?;
    if !source.permitted() {
        return None;
    }
    let path = card.resolve(file, prefs).ok()?;
    let (lines, art) = local::assets(&path, file, art_dir);
    let chosen = prefs
        .matches
        .versions
        .get(&track.id)
        .cloned()
        .unwrap_or_default();
    let want_lyrics = lines.is_empty() && !chosen.lyrics_locked;
    let want_art = art.is_none() && !chosen.art_locked;
    if !want_lyrics && !want_art {
        return None;
    }
    let need_search =
        (want_lyrics && chosen.lyrics.is_none()) || (want_art && chosen.art.is_none());
    let candidate = if need_search {
        let options = source.candidates(track).ok()?;
        confident(track, &options).then(|| options[0].id)
    } else {
        None
    };
    let lyrics_id = chosen.lyrics.or(candidate).filter(|_| want_lyrics);
    let art_id = chosen.art.or(candidate).filter(|_| want_art);
    let (lines, cover) = source.assets(lyrics_id, art_id);
    let lyrics = lyrics_id.filter(|_| lines.is_some_and(|lines| !lines.is_empty()));
    let art = art_id.filter(|_| cover.is_some());
    (lyrics.is_some() || art.is_some()).then_some(Corrections {
        lyrics,
        art,
        ..Default::default()
    })
}

impl CloudWaveApp {
    pub(super) fn batch_action(&mut self) {
        if self.model.batch.request.is_some() {
            self.model.batch.pause();
            return;
        }
        if !self.model.may_match() || self.model.scanning || self.model.scan_error {
            return;
        }
        let Some(file) = self.current_file() else {
            return;
        };
        let key = folder(file);
        let Some(card) = self.model.card.clone() else {
            return;
        };
        let prefs = Preferences {
            matches: self.model.library.matches.clone(),
            folders: self.model.library.folders.clone(),
            excluded: self.model.library.excluded.clone(),
            ..Default::default()
        };
        let songs = targets(&self.model.catalog.tracks, &key, &prefs);
        let batch = &mut self.model.batch;
        if batch.key.as_ref() != Some(&key)
            || batch.done >= batch.total
            || batch.total != songs.len()
        {
            *batch = Batch {
                key: Some(key),
                total: songs.len(),
                ..Default::default()
            };
        }
        let pending = songs
            .into_iter()
            .skip(batch.done)
            .cloned()
            .collect::<Vec<_>>();
        if pending.is_empty() {
            return;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let request = Request::default();
        let source = MetadataSource {
            client: self.ncm.clone(),
            cache: self.store.cache_dir.join("matches"),
            authorized: true,
            cancelled: request.0.clone(),
        };
        let sender = self.worker_tx.clone();
        let art = self.store.cache_dir.join("local-art");
        batch.request = Some(request);
        batch.serial = serial;
        std::thread::spawn(move || {
            for song in pending {
                if !source.permitted() {
                    return;
                }
                let correction = missing(&source, &card, &song, &prefs, &art);
                if !source.permitted()
                    || sender
                        .send(WorkerMsg::Batched(serial, song.id, correction))
                        .is_err()
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(350));
            }
        });
    }

    pub(crate) fn accept_batch(
        &mut self,
        serial: u64,
        id: u64,
        result: Option<Corrections>,
    ) -> bool {
        let batch = &mut self.model.batch;
        if batch.serial != serial || batch.request.is_none() || self.model.library.matches.paused {
            return false;
        }
        let Some(key) = batch.key.as_ref() else {
            return false;
        };
        if !self.model.library.matches.folders.contains(key)
            || self
                .model
                .card
                .as_ref()
                .is_none_or(|card| card.volume != key.0)
        {
            return false;
        }
        batch.done += 1;
        if batch.done == batch.total {
            batch.pause();
        }
        if let Some(found) = result {
            let versions = self.model.library.matches.versions.entry(id).or_default();
            if !versions.lyrics_locked {
                versions.lyrics = versions.lyrics.or(found.lyrics);
            }
            if !versions.art_locked {
                versions.art = versions.art.or(found.art);
            }
            batch.updated += 1;
            self.state_dirty = true;
            if self
                .model
                .queue
                .get(self.model.queue_index)
                .is_some_and(|track| track.id == id)
            {
                self.load_matches(false);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::FileTrack;
    #[test]
    fn targets_only_exact_authorized_folder_and_drop_revokes_request() {
        let mut prefs = Preferences::default();
        let key = ("first".to_owned(), PathBuf::from("Music"));
        let songs = [
            ("first", "Music/allowed.wav"),
            ("first", "Music/private/private.wav"),
            ("second", "Music/allowed.wav"),
        ]
        .map(|(volume, path)| {
            let file = FileTrack {
                volume: volume.into(),
                path: path.into(),
                ..Default::default()
            };
            Track {
                id: file.id(),
                local: Some(Box::new(file)),
                name: "authorized fixture".into(),
                artists: "".into(),
                artist_id: 0,
                album: "".into(),
                album_id: 0,
                cover_url: "".into(),
                duration_ms: 100,
                fee: 0,
                is_cloud: false,
            }
        });
        assert!(targets(&songs, &key, &prefs).is_empty());
        prefs.matches.folders.insert(key.clone());
        assert_eq!(targets(&songs, &key, &prefs), vec![&songs[0]]);
        prefs.matches.paused = true;
        assert!(targets(&songs, &key, &prefs).is_empty());
        let request = Request::default();
        let source = MetadataSource {
            client: crate::NcmClient::new(None),
            cache: PathBuf::new(),
            authorized: true,
            cancelled: request.0.clone(),
        };
        let mut batch = Batch {
            request: Some(request),
            ..Default::default()
        };
        assert!(source.permitted());
        batch.pause();
        assert!(!source.permitted());
        assert_eq!(source.candidates(&songs[0]), Err("Cancelled".into()));
    }
}
