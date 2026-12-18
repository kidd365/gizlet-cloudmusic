use crate::lists::List;
use crate::local::{browse::Filter, Preferences};
use crate::matching::Corrections;
use crate::ncm::models::Track;
use crate::state::{Msg, SubPage, UiModel};
use crate::store::{AppSettings, AppStateFile};
use crate::CloudWaveApp;
use rayui::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Week {
    week: u64,
    millis: u64,
    artists: BTreeMap<String, u64>,
    plays: BTreeMap<String, u32>,
}

impl Week {
    fn current() -> u64 {
        (crate::cache::now_secs() / 86400 + 3) / 7
    }

    fn add(&mut self, track: &Track, millis: u64, first: bool) {
        if self.week != Self::current() {
            *self = Self {
                week: Self::current(),
                ..Default::default()
            };
        }
        self.millis += millis;
        if !track.artists.trim().is_empty() {
            *self.artists.entry(track.artists.clone()).or_default() += millis;
        }
        if first {
            *self
                .plays
                .entry(format!("{} · {}", track.name, track.artists))
                .or_default() += 1;
        }
    }

    fn summary(&self, en: bool) -> String {
        if self.week != Self::current() || self.millis == 0 {
            return if en {
                "No plays this week"
            } else {
                "本周还没有收听记录"
            }
            .into();
        }
        let artist = self
            .artists
            .iter()
            .max_by_key(|pair| pair.1)
            .map(|pair| pair.0.as_str())
            .unwrap_or("—");
        let song = self
            .plays
            .iter()
            .max_by_key(|pair| pair.1)
            .map(|(name, count)| format!("{name} × {count}"))
            .unwrap_or_default();
        let duration = crate::ncm::models::format_duration(self.millis as f64 / 1000.);
        if en {
            format!("This week  {duration}\nTop artist  {artist}\nOn repeat  {song}")
        } else {
            format!("本周收听  {duration}\n常听歌手  {artist}\n最多循环  {song}")
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Backup {
    #[serde(default)]
    online_pins: Vec<(crate::lists::Destination, String)>,
    schema: u8,
    lists: Vec<List>,
    favorites: Vec<Track>,
    pins: Vec<Filter>,
    versions: BTreeMap<u64, Corrections>,
    offsets: BTreeMap<String, i32>,
    settings: AppSettings,
}

impl Backup {
    fn assemble(library: &Preferences, preferences: &AppSettings) -> Self {
        let mut settings = preferences.clone();
        settings.wifi.clear();
        let mut lists = library.lists.clone();
        let mut favorites = library.favorites.clone();
        for track in lists
            .iter_mut()
            .flat_map(|list| list.songs.iter_mut())
            .chain(favorites.iter_mut())
        {
            track.cover_url.clear();
            if let Some(file) = track.local.as_mut() {
                file.added = 0;
            }
        }
        Self {
            schema: 1,
            lists,
            favorites,
            pins: library.pins.clone(),
            online_pins: library.online_pins.clone(),
            versions: library.matches.versions.clone(),
            offsets: library.matches.offsets.clone(),
            settings,
        }
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        let data: Self = serde_json::from_slice(bytes).ok()?;
        if data.schema != 1
            || !(64..=16384).contains(&data.settings.cache_limit_mb)
            || data.settings.sound.crossfade > 10
        {
            return None;
        }
        for song in data
            .lists
            .iter()
            .flat_map(|list| &list.songs)
            .chain(&data.favorites)
        {
            if !song.cover_url.is_empty() {
                return None;
            }
            if let Some(file) = &song.local {
                if !crate::local::allowed_relative(&file.path) || file.id() != song.id {
                    return None;
                }
            }
        }
        Some(data)
    }

    fn apply(self, library: &mut Preferences, settings: &mut AppSettings) {
        library.lists = self.lists;
        library.favorites = self.favorites;
        library.pins = self.pins;
        library.online_pins = self.online_pins;
        library.matches.versions = self.versions;
        library.matches.offsets = self.offsets;
        let wifi = std::mem::take(&mut settings.wifi);
        *settings = self.settings;
        settings.wifi = wifi;
    }
}

#[derive(Debug, Clone)]
pub enum Data {
    Open,
    Private,
    Stats,
    Clear,
    Export,
    Preview,
    Restore,
    Large,
    Stage,
    Power,
}

#[derive(Default)]
pub struct Activity {
    pub frozen: Option<(Vec<Track>, usize, u64)>,
    pub counted: bool,
    pub position: f64,
    pub elapsed: f64,
}

impl Activity {
    pub fn freeze(&self, state: &mut AppStateFile) {
        if let Some((queue, index, position)) = &self.frozen {
            state.queue = queue.clone();
            state.queue_index = *index;
            state.resume_ms = *position;
        }
    }
}

impl CloudWaveApp {
    pub(super) fn track_usage(&mut self, now: f64) {
        let elapsed = now - self.activity.elapsed;
        self.activity.elapsed = now;
        let position = self.audio.position();
        let delta = position - self.activity.position;
        self.activity.position = position;
        if self.model.private
            || self.model.settings.no_stats
            || self.audio.status != crate::PlaybackStatus::Playing
            || delta <= 0.
            || delta > elapsed + 0.25
        {
            return;
        }
        if let Some(song) = self.model.queue.get(self.model.queue_index) {
            self.model.library.week.add(
                song,
                (delta * 1000.).round() as u64,
                !self.activity.counted,
            );
            self.activity.counted = true;
        }
    }

    pub(super) fn data_action(&mut self, action: Data) {
        let english = self.english();
        let path = self.store.save_dir.join("cloudwave-backup.json");
        match action {
            Data::Open => self.model.subpages.push(SubPage::Data),
            Data::Private => {
                if !self.model.private {
                    self.remember_position();
                    self.activity.frozen = Some((
                        self.model.queue.clone(),
                        self.model.queue_index,
                        self.model.resume_ms,
                    ));
                } else {
                    self.activity.frozen = None;
                }
                self.model.private = !self.model.private;
                self.activity.counted = false;
            }
            Data::Stats => self.model.settings.no_stats = !self.model.settings.no_stats,
            Data::Clear => {
                self.model.library.week = Default::default();
                self.model.library.last_heard.clear();
                self.model.recent_tracks.clear();
                self.model.search_history.clear();
            }
            Data::Export => {
                let backup = Backup::assemble(&self.model.library, &self.model.settings);
                let ok = serde_json::to_vec(&backup).is_ok_and(|bytes| {
                    crate::store::write_atomic_secure(&path, &bytes, true)
                        && std::fs::read(&path).is_ok_and(|saved| saved == bytes)
                });
                self.show_toast(
                    match (ok, english) {
                        (true, _) => "cloudwave-backup.json",
                        (false, true) => "Backup failed",
                        (false, false) => "备份失败",
                    },
                    self.now,
                );
            }
            Data::Preview => {
                self.model.preview = crate::local::read_bytes(&path, 32 * 1024 * 1024)
                    .and_then(|bytes| Backup::read(&bytes));
                if self.model.preview.is_none() {
                    self.show_toast(
                        if english {
                            "Missing or invalid backup"
                        } else {
                            "找不到有效备份"
                        },
                        self.now,
                    );
                }
            }
            Data::Restore => {
                if let Some(backup) = self.model.preview.take() {
                    backup.apply(&mut self.model.library, &mut self.model.settings);
                    self.audio_cache
                        .set_limit_mb(self.model.settings.cache_limit_mb);
                    crate::audio::decoder::set_quality(self.model.settings.sound.high_quality);
                    self.set_effects();
                    self.load_matches(false);
                    self.save_state_now();
                    self.show_toast(if english { "Restored" } else { "已恢复" }, self.now);
                }
            }
            Data::Large => self.model.settings.large_ui = !self.model.settings.large_ui,
            Data::Stage => self.model.settings.stage = (self.model.settings.stage % 4 + 1) % 4,
            Data::Power => self.model.settings.power = (self.model.settings.power % 3 + 1) % 3,
        }
        self.state_dirty = true;
    }
}

pub fn view(model: &UiModel, en: bool) -> Element<Msg> {
    let label = |en_text: &'static str, zh: &'static str| if en { en_text } else { zh };
    let mut rows = vec![
        text(model.library.week.summary(en))
            .wrap()
            .fill_width()
            .style(Type::BodyStrong),
        list_row(if model.private {
            label("End private session", "结束私密会话")
        } else {
            label("Private session", "开始私密会话")
        })
        .detail(label(
            "Online services may still log activity",
            "暂停本机记录，在线服务仍可能保留记录",
        ))
        .on_press(Msg::Data(Data::Private)),
        list_row(if model.settings.no_stats {
            label("Resume statistics", "恢复统计")
        } else {
            label("Pause statistics", "暂停统计")
        })
        .on_press(Msg::Data(Data::Stats)),
        list_row(label(
            "Clear history and weekly statistics",
            "清空历史记录与周报",
        ))
        .role(Role::Error)
        .on_press(Msg::ClearHistory),
        section(label(
            "Playlists, corrections & preferences",
            "歌单、匹配修正与偏好",
        )),
        list_row(label("Export backup", "导出备份"))
            .detail("cloudwave-backup.json")
            .on_press(Msg::Data(Data::Export)),
        list_row(label("Preview restore", "预览恢复")).on_press(Msg::Data(Data::Preview)),
    ];
    if let Some(data) = &model.preview {
        let before = &model.library;
        rows.push(
            text(format!(
                "{} {} → {} · {} {} → {} · {} {} → {}",
                label("Lists", "歌单"),
                before.lists.len(),
                data.lists.len(),
                label("Favorites", "收藏"),
                before.favorites.len(),
                data.favorites.len(),
                label("Matches", "匹配"),
                before.matches.versions.len(),
                data.versions.len()
            ))
            .wrap()
            .fill_width(),
        );
        rows.push(
            button(label("Replace lists and preferences", "确认覆盖歌单与偏好"))
                .button_style(ButtonStyle::Danger)
                .on_press(Msg::Data(Data::Restore)),
        );
    }
    column(rows).gap(8.).scroll().fill()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_whitelist_private_queue_and_week() {
        let mut settings = AppSettings::default();
        settings
            .wifi
            .insert("secret-network".into(), Default::default());
        let song:Track=serde_json::from_str(r#"{"id":8,"name":"Song","artists":"Artist","album":"Show","artist_id":0,"album_id":0,"cover_url":"https://example.invalid/?token=secret","duration_ms":190000,"fee":0}"#).unwrap();
        let mut library = Preferences::default();
        library.week.add(&song, 14000, true);
        library.week.add(&song, 9000, false);
        assert_eq!(library.week.millis, 23000);
        assert_eq!(library.week.plays.len(), 1);
        library
            .matches
            .folders
            .insert(("private-volume".into(), "secret-folder".into()));
        library.favorites.push(song.clone());
        let backup = Backup::assemble(&library, &settings);
        let raw = serde_json::to_string(&backup).unwrap();
        for key in [
            "secret",
            "token",
            "week",
            "recent_tracks",
            "positions",
            "last_heard",
            "cookie",
            "session",
        ] {
            assert!(!raw.contains(key));
        }
        let mut restored = Preferences::default();
        Backup::read(raw.as_bytes())
            .unwrap()
            .apply(&mut restored, &mut settings);
        assert_eq!(restored.favorites[0].id, 8);
        assert!(restored.matches.folders.is_empty());
        let activity = Activity {
            frozen: Some((vec![song], 0, 1500)),
            ..Default::default()
        };
        let mut state = AppStateFile::default();
        activity.freeze(&mut state);
        assert_eq!(state.resume_ms, 1500);
        assert_eq!(state.queue[0].id, 8);
    }
}
