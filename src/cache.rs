use crate::ncm::models::{AudioQuality, Track, SongStreamInfo};
use md5::{Digest, Md5};
use std::sync::atomic::{AtomicU64, Ordering};
use image::imageops::FilterType;
use rayui::ffi::Color;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OfflineTrackEntry {
    pub track: Track,
    pub quality: AudioQuality,
    pub file_name: String,
    pub bytes: u64,
    pub last_used: u64,
    #[serde(default)]
    pub valid_until: u64,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub checksum: String,
    #[serde(default)]
    pub bitrate: u64,
    #[serde(default)]
    pub stored: u64,
}

pub struct CoverManager {
    covers_dir: PathBuf,
    tx: mpsc::Sender<String>,
    pending: Arc<Mutex<HashSet<String>>>,
    memory: Mutex<HashMap<String, (PathBuf, Color)>>,
}

impl CoverManager {
    pub fn remove(&self, url: &str) {
        self.memory.lock().unwrap().remove(url);
        let _ = fs::remove_file(cover_file_path(&self.covers_dir, url));
    }
    pub fn new(cache_dir: &Path) -> Arc<Self> {
        let covers_dir = cache_dir.join("covers");
        let _ = fs::create_dir_all(&covers_dir);
        let (tx, rx) = mpsc::channel::<String>();
        let rx = Arc::new(Mutex::new(rx));
        let pending = Arc::new(Mutex::new(HashSet::new()));

        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(10)))
                .build(),
        );

        for idx in 0..2 {
            let rx_c = Arc::clone(&rx);
            let pending_c = Arc::clone(&pending);
            let dir_c = covers_dir.clone();
            let agent_c = agent.clone();
            let _ = thread::Builder::new()
                .name(format!("cover-dl-{idx}"))
                .spawn(move || loop {
                    let url = {
                        let guard = rx_c.lock().unwrap();
                        guard.recv()
                    };
                    let Ok(url) = url else { break };
                    let target = cover_file_path(&dir_c, &url);
                    if !target.is_file() {
                        let fetch_url = if url.contains('?') {
                            url.clone()
                        } else {
                            format!("{url}?param=300y300")
                        };
                        if let Ok(mut resp) = agent_c.get(&fetch_url).call() {
                            let mut bytes = Vec::with_capacity(64 * 1024);
                            if resp.body_mut().as_reader().take(2 * 1024 * 1024).read_to_end(&mut bytes).is_ok() {
                                if let Ok(img) = image::load_from_memory(&bytes) {
                                    let resized = img.resize_exact(256, 256, FilterType::Triangle);
                                    let tmp = target.with_extension("tmp");
                                    if resized.save_with_format(&tmp, image::ImageFormat::Png).is_ok() {
                                        let _ = fs::rename(&tmp, &target);
                                    }
                                }
                            }
                        }
                    }
                    pending_c.lock().unwrap().remove(&url);
                });
        }

        Arc::new(Self {
            covers_dir,
            tx,
            pending,
            memory: Mutex::new(HashMap::new()),
        })
    }

    pub fn get_or_fetch(&self, url: &str) -> Option<(PathBuf, Color)> {
        if url.trim().is_empty() {
            return None;
        }
        {
            let mem = self.memory.lock().unwrap();
            if let Some(hit) = mem.get(url) {
                return Some(hit.clone());
            }
        }
        let path = cover_file_path(&self.covers_dir, url);
        if path.is_file() {
            let color = extract_accent_color(&path).unwrap_or(Color {
                r: 232,
                g: 40,
                b: 74,
                a: 255,
            });
            let entry = (path, color);
            self.memory
                .lock()
                .unwrap()
                .insert(url.to_string(), entry.clone());
            return Some(entry);
        }
        let mut p = self.pending.lock().unwrap();
        if !p.contains(url) {
            p.insert(url.to_string());
            let _ = self.tx.send(url.to_string());
        }
        None
    }
}

pub fn cover_file_path(dir: &Path, url: &str) -> PathBuf {
    dir.join(format!("{:016x}.png", fnv1a_64(url.as_bytes())))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn extract_accent_color(path: &Path) -> Option<Color> {
    let img = image::open(path).ok()?.to_rgb8();
    let (w, h) = img.dimensions();
    let mut best_score = -1.0f32;
    let mut best_rgb = (232u8, 40u8, 74u8);
    for y in (0..h).step_by(8) {
        for x in (0..w).step_by(8) {
            let p = img.get_pixel(x, y);
            let r = p[0] as f32 / 255.0;
            let g = p[1] as f32 / 255.0;
            let b = p[2] as f32 / 255.0;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let sat = if max > 0.01 { (max - min) / max } else { 0.0 };
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            if luma < 0.22 || luma > 0.90 || sat < 0.22 {
                continue;
            }
            let score = sat * 2.5 + (1.0 - (luma - 0.58).abs());
            if score > best_score {
                best_score = score;
                best_rgb = (p[0], p[1], p[2]);
            }
        }
    }
    // Ensure high luminosity & readability on dark stage surfaces
    let max_c = best_rgb.0.max(best_rgb.1).max(best_rgb.2).max(1) as f32;
    let boost = if max_c < 225.0 { 225.0 / max_c } else { 1.0 };
    let r = ((best_rgb.0 as f32 * boost).round() as u16).min(255) as u8;
    let g = ((best_rgb.1 as f32 * boost).round() as u16).min(255) as u8;
    let b = ((best_rgb.2 as f32 * boost).round() as u16).min(255) as u8;
    Some(Color { r, g, b, a: 255 })
}

pub struct AudioCache {
    audio_dir: PathBuf,
    index_path: PathBuf,
    limit_bytes: Mutex<u64>,
    entries: Mutex<Vec<OfflineTrackEntry>>,
    pub revision: AtomicU64,
    generation: AtomicU64,
}

impl AudioCache {
    pub fn exclusive_cover(&self, id: u64) -> Option<String> {
        let entries = self.entries.lock().unwrap();
        let url = &entries
            .iter()
            .find(|entry| entry.track.id == id)?
            .track
            .cover_url;
        if url.is_empty()
            || entries
                .iter()
                .any(|entry| entry.track.id != id && entry.track.cover_url == *url)
        {
            return None;
        }
        Some(url.clone())
    }

    pub fn remove(&self, id: u64) {
        self.invalidate_pending();
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|entry| {
            if entry.track.id != id {
                return true;
            }
            let path = self.audio_dir.join(&entry.file_name);
            fs::remove_file(&path).is_err() && path.exists()
        });
        self.save_index_locked(&entries);
    }

    pub fn summary(&self) -> HashMap<u64, (u64, u64)> {
        let mut result = HashMap::new();
        let now = now_secs();
        for entry in self.entries.lock().unwrap().iter() {
            let pair = result.entry(entry.track.id).or_insert((0, 0));
            pair.0 += entry.bytes;
            if entry.available(now) {
                pair.1 = pair.1.max(entry.valid_until);
            }
        }
        result
    }
    pub fn new(cache_dir: &Path, limit_mb: u64) -> Arc<Self> {
        let audio_dir = cache_dir.join("audio");
        let _ = fs::create_dir_all(&audio_dir);
        let index_path = audio_dir.join("offline_index.json");
        let mut entries: Vec<OfflineTrackEntry> = fs::read_to_string(&index_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        entries.retain(|entry| {
            entry.track.local.is_none()
                && entry.file_name
                    == format!("{}_{}.bin", entry.track.id, entry.quality.api_level())
                && audio_dir.join(&entry.file_name).is_file()
        });
        Arc::new(Self {
            audio_dir,
            index_path,
            limit_bytes: Mutex::new(limit_mb.clamp(64, 16384) * 1024 * 1024),
            entries: Mutex::new(entries),
            revision: AtomicU64::new(0),
            generation: AtomicU64::new(0),
        })
    }

    pub fn set_limit_mb(&self, limit_mb: u64) {
        *self.limit_bytes.lock().unwrap() = limit_mb.clamp(64, 16384) * 1024 * 1024;
        let mut entries = self.entries.lock().unwrap();
        self.prune_locked(&mut entries);
        self.save_index_locked(&entries);
    }

    pub fn path_for(&self, song_id: u64, quality: AudioQuality) -> PathBuf {
        let name = format!("{}_{}.bin", song_id, quality.api_level());
        self.audio_dir.join(name)
    }

    pub fn invalidate_pending(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn callback(
        self: &Arc<Self>,
        track: &Track,
        info: &SongStreamInfo,
    ) -> Option<Box<dyn FnOnce(PathBuf) + Send>> {
        if !info.offline || info.is_trial || info.url.is_empty() || track.local.is_some() {
            return None;
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let track = track.clone();
        let info = info.clone();
        let cache = Arc::clone(self);
        Some(Box::new(move |path| {
            cache.record_cached(track, &info, &path, generation)
        }))
    }

    fn digest(path: &Path) -> Option<String> {
        let mut file = fs::File::open(path).ok()?;
        let mut digest = Md5::new();
        std::io::copy(&mut file, &mut digest).ok()?;
        Some(hex::encode(digest.finalize()))
    }

    pub fn record_cached(&self, track: Track, info: &SongStreamInfo, path: &Path, generation: u64) {
        let quality = AudioQuality::from_api_level(&info.level);
        let bytes = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        if track.local.is_some()
            || bytes < 1024
            || info.is_trial
            || !info.offline
            || info.valid_until <= now_secs()
        {
            return;
        }
        let Some(checksum) = Self::digest(path) else {
            return;
        };
        let mut list = self.entries.lock().unwrap();
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let target = self.path_for(track.id, quality);
        if fs::rename(path, &target).is_err() {
            return;
        }
        let file_name = target.file_name().unwrap().to_string_lossy().into_owned();
        list.retain(|entry| entry.file_name != file_name);
        let now = now_secs();
        list.push(OfflineTrackEntry {
            track, quality, file_name, bytes, last_used: now,
            valid_until: info.valid_until, format: info.format.clone(),
            checksum, bitrate: info.bitrate, stored: now,
        });
        self.prune_locked(&mut list);
        self.save_index_locked(&list);
    }

    pub fn lookup(&self, id: u64, quality: AudioQuality, fallback: bool) -> Option<SongStreamInfo> {
        let now = now_secs();
        let entry = {
            let list = self.entries.lock().unwrap();
            list.iter().filter(|entry| entry.track.id == id && (entry.quality == quality || fallback)
                && entry.available(now))
                .max_by_key(|entry| (entry.quality == quality, entry.last_used)).cloned()?
        };
        let path = self.audio_dir.join(&entry.file_name);
        let valid = fs::metadata(&path).is_ok_and(|meta| meta.len() == entry.bytes)
            && Self::digest(&path).as_ref() == Some(&entry.checksum);
        let mut list = self.entries.lock().unwrap();
        let index = list.iter().position(|saved| saved.file_name == entry.file_name && saved.checksum == entry.checksum)?;
        if !valid {
            list.remove(index);
            let _ = fs::remove_file(path);
            self.save_index_locked(&list);
            return None;
        }
        list[index].last_used = now;
        self.save_index_locked(&list);
        Some(SongStreamInfo {
            url: String::new(), level: entry.quality.api_level().to_owned(), format: entry.format,
            bitrate: entry.bitrate, is_trial: false, offline: true, valid_until: entry.valid_until,
        })
    }

    pub fn available_ids(&self) -> HashSet<u64> {
        let now = now_secs();
        self.entries
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.available(now))
            .map(|entry| entry.track.id)
            .collect()
    }

    pub fn list_offline_tracks(&self) -> Vec<Track> {
        let mut list = self.entries.lock().unwrap();
        list.sort_by_key(|entry| std::cmp::Reverse(entry.last_used));
        let mut seen = HashSet::new();
        list.iter()
            .filter(|entry| seen.insert(entry.track.id))
            .map(|entry| entry.track.clone())
            .collect()
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries.lock().unwrap().iter().map(|e| e.bytes).sum()
    }

    pub fn clear_all(&self) {
        self.invalidate_pending();
        let mut list = self.entries.lock().unwrap();
        for e in list.drain(..) {
            let _ = fs::remove_file(self.audio_dir.join(&e.file_name));
        }
        self.save_index_locked(&list);
    }

    fn prune_locked(&self, list: &mut Vec<OfflineTrackEntry>) {
        let limit = *self.limit_bytes.lock().unwrap();
        let mut total: u64 = list.iter().map(|e| e.bytes).sum();
        if total <= limit {
            return;
        }
        list.sort_by_key(|e| e.last_used);
        while total > limit && !list.is_empty() {
            let oldest = list.remove(0);
            total = total.saturating_sub(oldest.bytes);
            let _ = fs::remove_file(self.audio_dir.join(&oldest.file_name));
        }
    }

    fn save_index_locked(&self, list: &[OfflineTrackEntry]) {
        if let Ok(json) = serde_json::to_string_pretty(list) {
            let temporary = self.index_path.with_extension("tmp");
            if fs::write(&temporary, json).is_ok() {
                let _ = fs::rename(temporary, &self.index_path);
            }
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl OfflineTrackEntry {
    fn available(&self, now: u64) -> bool {
        self.stored > 0 && now >= self.stored && now < self.valid_until &&
        self.bytes >= 1024 && !self.format.is_empty() && self.checksum.len() == 32
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_respects_integrity_expiry_and_account_boundaries() {
        let root = std::env::temp_dir().join(format!("cw-cache-{}", std::process::id()));
        let owner = root.join("owner");
        let cache = AudioCache::new(&owner, 64);
        let track = Track {
            local: None,
            id: 42, name: "Test".into(), artists: String::new(), artist_id: 0,
            album: String::new(), album_id: 0, cover_url: String::new(),
            duration_ms: 1000, fee: 0, is_cloud: false,
        };
        let mut info = SongStreamInfo {
            url: String::new(), level: "standard".into(), format: "mp3".into(),
            is_trial: true, valid_until: now_secs() + 1200, offline: true, bitrate: 128000,
        };
        let part = owner.join("test.part");
        fs::write(&part, [4; 1500]).unwrap();
        let generation = cache.invalidate_pending();
        cache.record_cached(track.clone(), &info, &part, generation);
        assert!(cache.available_ids().is_empty());
        info.is_trial = false;
        info.valid_until = now_secs().saturating_sub(1);
        cache.record_cached(track.clone(), &info, &part, generation);
        assert!(cache.available_ids().is_empty());
        info.valid_until = now_secs() + 1200;
        cache.clear_all();
        cache.record_cached(track.clone(), &info, &part, generation);
        assert!(cache.available_ids().is_empty());
        cache.record_cached(track.clone(), &info, &part, cache.invalidate_pending());
        let mut other = track.clone();
        other.id = 44;
        fs::write(&part, [9; 2000]).unwrap();
        cache.record_cached(other, &info, &part, cache.invalidate_pending());
        assert_eq!(cache.summary()[&44].0, 2000);
        cache.remove(44);
        assert!(!cache.available_ids().contains(&44));
        assert!(cache.available_ids().contains(&42));
        let quality = AudioQuality::Standard;
        assert!(AudioCache::new(&root.join("other"), 64)
            .lookup(42, quality, true)
            .is_none());
        for _ in 0..10 {
            let restored = AudioCache::new(&owner, 64);
            assert!(restored.lookup(42, quality, false).unwrap().url.is_empty());
        }
        fs::write(cache.path_for(42, quality), [6; 1500]).unwrap();
        assert!(cache.lookup(42, quality, false).is_none());
        assert!(cache.list_offline_tracks().is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
