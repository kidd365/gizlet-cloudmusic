use crate::local::FileTrack;
use crate::ncm::models::{LyricLine, SearchKind, Track};
use crate::state::{Msg, SubPage, UiModel, WorkerMsg};
use crate::CloudWaveApp;
use rayui::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
mod batch;
pub use batch::Batch;

#[derive(Default)]
pub struct Request(Arc<AtomicBool>);

impl Drop for Request {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct MetadataSource {
    client: crate::NcmClient,
    cache: PathBuf,
    authorized: bool,
    cancelled: Arc<AtomicBool>,
}

impl MetadataSource {
    fn permitted(&self) -> bool {
        self.authorized && !self.cancelled.load(Ordering::Acquire)
    }

    fn candidates(&self, track: &Track) -> Result<Vec<Track>, String> {
        if !self.permitted() {
            return Err("Cancelled".into());
        }
        let mut songs = self
            .client
            .cloudsearch(&query(track), SearchKind::Song, 10, 0)?
            .songs;
        songs.sort_by_key(|candidate| std::cmp::Reverse(score(track, candidate)));
        Ok(songs)
    }

    fn assets(
        &self,
        lyrics_id: Option<u64>,
        art_id: Option<u64>,
    ) -> (Option<Vec<LyricLine>>, Option<PathBuf>) {
        let client = &self.client;
        let cache = &self.cache;
        let _ = std::fs::create_dir_all(cache);
        let lines = lyrics_id.and_then(|id| {
            let path = cache.join(format!("lyrics-{id}.json"));
            if let Some(data) = crate::local::read_bytes(&path, 2 * 1024 * 1024)
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            {
                return Some(data);
            }
            if !self.permitted() {
                return None;
            }
            let lines = client.song_lyric(id).ok()?;
            if !lines.is_empty() {
                if let Ok(data) = serde_json::to_vec(&lines) {
                    crate::store::write_atomic_secure(&path, &data, false);
                }
            }
            Some(lines)
        });
        let art = art_id.and_then(|id| {
            let path = cache.join(format!("cover-{id}.png"));
            if path.is_file() {
                return Some(path);
            }
            if !self.permitted() {
                return None;
            }
            let song = client
                .song_details(&[id])
                .ok()?
                .into_iter()
                .find(|item| item.id == id)?;
            let album = cache.join(format!("album-{}.png", song.album_id));
            if !album.is_file() || song.album_id == 0 {
                let mut url = url::Url::parse(&song.cover_url).ok()?;
                if !url.host_str()?.ends_with(".music.126.net") {
                    return None;
                }
                url.set_scheme("https").ok()?;
                url.query_pairs_mut().append_pair("param", "384y384");
                let agent = ureq::Agent::new_with_config(
                    ureq::Agent::config_builder()
                        .timeout_global(Some(std::time::Duration::from_secs(10)))
                        .build(),
                );
                if !self.permitted() {
                    return None;
                }
                let mut response = agent.get(url.as_str()).call().ok()?;
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(4 * 1024 * 1024)
                    .read_to_vec()
                    .ok()?;
                let thumbnail = crate::local::thumbnail(&bytes, cache)?;
                if song.album_id == 0 {
                    std::fs::copy(thumbnail, &path).ok()?;
                    return Some(path);
                }
                std::fs::rename(thumbnail, &album).ok()?;
            }
            std::fs::hard_link(&album, &path)
                .or_else(|_| std::fs::copy(&album, &path).map(|_| ()))
                .ok()?;
            Some(path)
        });
        (lines, art)
    }
}

pub fn view(model: &UiModel, english: bool) -> Element<Msg> {
    let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
    let Some(track) = model.queue.get(model.queue_index) else {
        return text(label("Choose a song first", "请先选歌"));
    };
    let mut rows = vec![
        list_row(label("Full screen · line seek", "纯歌词 · 逐句跳转"))
            .on_press(Msg::Edit(Edit::Full))
            .autofocus(),
        list_row(label(
            "Timing ±100 ms · A reset",
            "左右校时 100 毫秒 · A 复位",
        ))
        .trailing(Trailing::Value(format!("{:+} ms", model.offset_ms())))
        .on_adjust(|delta| Msg::Edit(Edit::Timing(delta)))
        .on_press(Msg::Edit(Edit::Timing(0))),
        list_row(label("Spacing / lines", "行距与上下文"))
            .trailing(Trailing::Value(
                ["3", "5", "7"][usize::from(model.settings.lyric_layout % 3)].into(),
            ))
            .on_press(Msg::Edit(Edit::Layout)),
        list_row(if model.settings.translation_first {
            label("Translation first", "译文在上")
        } else {
            label("Original first", "原文在上")
        })
        .on_press(Msg::Edit(Edit::Translation)),
    ];
    if let Some(file) = track.local.as_deref() {
        let permissions = &model.library.matches;
        let key = folder(file);
        rows.push(section(label(
            "NetEase · this folder only",
            "网易云匹配 · 仅本目录",
        )));
        rows.push(
            text(format!(
                "{} {} · {}",
                label("Sends title + artist", "将发送歌名和歌手"),
                query(track),
                label("Duration & album scored locally", "时长和专辑仅本机比对")
            ))
            .wrap()
            .fill_width(),
        );
        rows.push(
            list_row(key.1.display().to_string())
                .trailing(Trailing::Value(
                    if permissions.folders.contains(&key) {
                        label("Allowed", "已授权")
                    } else {
                        label("Off", "关闭")
                    }
                    .into(),
                ))
                .on_press(Msg::Edit(Edit::Authorize)),
        );
        rows.push(
            list_row(if permissions.paused {
                label("Resume matching", "恢复匹配")
            } else {
                label("Pause all matching", "暂停全部匹配")
            })
            .on_press(Msg::Edit(Edit::Pause)),
        );
        rows.push(
            list_row(model.batch.label(&key, english))
                .detail(label(
                    "Title + artist per song, no subfolders",
                    "逐首发送歌名与歌手，不含子目录",
                ))
                .on_press(Msg::Edit(Edit::Batch))
                .disabled(!model.may_match() || model.scanning || model.scan_error),
        );
        rows.push(
            list_row(if model.results.pending {
                label("Matching…", "匹配中…")
            } else if model.results.error {
                label("Search failed · retry", "匹配失败 · 重试")
            } else {
                label("Choose version", "重选版本")
            })
            .on_press(Msg::Edit(Edit::Search))
            .disabled(!model.may_match() || model.results.pending),
        );
        let chosen = permissions
            .versions
            .get(&track.id)
            .cloned()
            .unwrap_or_default();
        for (lyrics, locked, id) in [
            (true, chosen.lyrics_locked, chosen.lyrics),
            (false, chosen.art_locked, chosen.art),
        ] {
            let name = if lyrics {
                label("Lyrics", "歌词")
            } else {
                label("Art", "封面")
            };
            let mode = if locked {
                label("Locked · A reset", "已锁定 · A 恢复自动")
            } else {
                label("Auto", "自动")
            };
            rows.push(
                list_row(format!("{name} · {mode}"))
                    .trailing(Trailing::Value(
                        id.map(|value| value.to_string()).unwrap_or_default(),
                    ))
                    .on_press(Msg::Edit(Edit::Pick(lyrics, None))),
            );
        }
        for (index, candidate) in model.results.options.iter().enumerate() {
            rows.push(
                list_row(&candidate.name)
                    .detail(format!(
                        "{} · {} · {}s",
                        candidate.artists,
                        candidate.album,
                        candidate.duration_ms / 1000
                    ))
                    .on_press_hint(
                        Msg::Edit(Edit::Pick(true, Some(index))),
                        label("Lock lyrics", "锁定歌词"),
                    )
                    .on_secondary(
                        Msg::Edit(Edit::Pick(false, Some(index))),
                        label("Lock art", "锁定封面"),
                    )
                    .disabled(!model.may_match()),
            );
        }
    }
    column(rows).gap(6.).scroll().fill()
}

pub fn fullscreen(model: &UiModel, position: f64, english: bool) -> Element<Msg> {
    let active = model.active_line(position);
    let selected = model
        .results
        .cursor
        .unwrap_or(active)
        .min(model.lyrics.len().saturating_sub(1));
    let layout = usize::from(model.settings.lyric_layout % 3);
    let count = [3, 5, 7][layout];
    let end = (selected.saturating_sub(count / 2) + count).min(model.lyrics.len());
    let start = end.saturating_sub(count);
    let mut rows = Vec::new();
    if model.lyrics.is_empty() {
        rows.push(text(if english { "No lyrics" } else { "暂无歌词" }));
    }
    for (index, line) in model.lyrics.iter().enumerate().take(end).skip(start) {
        let mut parts = vec![line.text.as_str()];
        if let Some(translation) = line
            .trans
            .as_deref()
            .filter(|_| model.settings.show_translation)
        {
            parts.push(translation);
            if model.settings.translation_first {
                parts.reverse();
            }
        }
        let role = if index == selected {
            Role::Primary
        } else if index == active {
            Role::OnSurface
        } else {
            Role::OnSurfaceVariant
        };
        let style = if index == selected {
            Type::Title
        } else if layout == 2 {
            Type::Caption
        } else {
            Type::Body
        };
        rows.push(
            text(parts.join("\n"))
                .style(style)
                .text_align(Align::Center)
                .role(role)
                .wrap()
                .fill_width(),
        );
    }
    let content = column(rows)
        .gap([22., 10., 4.][layout])
        .center()
        .fill()
        .scroll()
        .autofocus()
        .on_press_hint(
            Msg::Edit(Edit::Jump),
            if english { "Jump" } else { "从这句听" },
        )
        .on_adjust(|delta| Msg::Edit(Edit::Timing(delta)))
        .on_page(|delta| Msg::Edit(Edit::Line(delta)))
        .on_tertiary(
            Msg::Edit(Edit::Layout),
            if english { "Spacing" } else { "行距" },
        );
    let back = if model.results.cursor.is_some() {
        Msg::Edit(Edit::Follow)
    } else {
        Msg::PopSubPage
    };
    page(format!(
        "{}  ↑↓  ·  ← {:+}ms →",
        if english { "Lyrics" } else { "歌词" },
        model.offset_ms()
    ))
    .body(content)
    .on_back_hint(
        back,
        if english {
            "Follow / Back"
        } else {
            "跟随 / 返回"
        },
    )
    .key("full_lyrics")
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn studio_live_cover_ambiguity_and_permissions() {
        let source:Track=serde_json::from_str(r#"{"id":9,"name":"Echo","artists":"Band","album":"Echo","artist_id":0,"album_id":0,"cover_url":"","duration_ms":190000,"fee":0}"#).unwrap();
        let mut alternate = source.clone();
        assert!(!confident(&source, &[source.clone(), alternate.clone()]));
        for variant in ["Echo Live", "Echo 现场版", "Echo Cover", "Echo 翻唱"] {
            alternate.name = variant.into();
            assert!(confident(&source, &[source.clone(), alternate.clone()]));
            assert!(!confident(&source, &[alternate.clone()]));
        }
        let mut file = FileTrack {
            volume: "one".into(),
            path: "Music/song.mp3".into(),
            ..Default::default()
        };
        let mut prefs = Matches::default();
        assert!(prefs.folders.is_empty());
        prefs.folders.insert(folder(&file));
        file.path = "Music/private/recording.wav".into();
        assert!(!prefs.folders.contains(&folder(&file)));
        file.path = "Music/song.mp3".into();
        file.volume = "two".into();
        assert!(!prefs.folders.contains(&folder(&file)));
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Corrections {
    pub lyrics: Option<u64>,
    pub art: Option<u64>,
    pub lyrics_locked: bool,
    pub art_locked: bool,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Matches {
    pub folders: BTreeSet<(String, PathBuf)>,
    pub paused: bool,
    pub versions: BTreeMap<u64, Corrections>,
    pub offsets: BTreeMap<String, i32>,
}

#[derive(Default)]
pub struct Results {
    pub request: Request,
    pub options: Vec<Track>,
    pub pending: bool,
    pub error: bool,
    pub original_lines: Vec<LyricLine>,
    pub original_cover: Option<PathBuf>,
    pub generation: u64,
    pub cursor: Option<usize>,
}

#[derive(Clone, Debug)]
pub enum Edit {
    Batch,
    Authorize,
    Pause,
    Search,
    Pick(bool, Option<usize>),
    Timing(i8),
    Full,
    Line(i8),
    Jump,
    Follow,
    Layout,
    Translation,
}

pub enum Reply {
    Options(Result<Vec<Track>, String>, bool),
    Assets(Option<Vec<LyricLine>>, Option<PathBuf>),
}

fn folder(file: &FileTrack) -> (String, PathBuf) {
    (
        file.volume.clone(),
        file.path
            .parent()
            .unwrap_or(std::path::Path::new(""))
            .to_owned(),
    )
}

fn query(track: &Track) -> String {
    format!("{} {}", track.name, track.artists)
        .trim()
        .chars()
        .take(120)
        .collect()
}

fn score(source: &Track, candidate: &Track) -> i32 {
    let left = source.name.to_lowercase();
    let right = candidate.name.to_lowercase();
    let mut points = if left == right {
        50
    } else if left.contains(&right) || right.contains(&left) {
        25
    } else {
        0
    };
    for marker in [
        "live",
        "现场",
        "翻唱",
        "cover",
        "remix",
        "伴奏",
        "instrumental",
        "acoustic",
        "remaster",
    ] {
        if left.contains(marker) != right.contains(marker) {
            points -= 50;
        }
    }
    if !source.artists.is_empty() && source.artists.eq_ignore_ascii_case(&candidate.artists) {
        points += 25;
    }
    if !source.album.is_empty() && source.album.eq_ignore_ascii_case(&candidate.album) {
        points += 10;
    }
    if source.duration_ms > 0 && candidate.duration_ms > 0 {
        points += match source.duration_ms.abs_diff(candidate.duration_ms) {
            0..=2500 => 20,
            2501..=5000 => 5,
            _ => -40,
        };
    }
    points
}

fn confident(source: &Track, options: &[Track]) -> bool {
    options.first().is_some_and(|first| {
        score(source, first) >= 90
            && options
                .get(1)
                .is_none_or(|second| score(source, first) - score(source, second) > 8)
    })
}

impl UiModel {
    fn timing_key(&self) -> String {
        let id = self.queue.get(self.queue_index).map_or(0, |track| track.id);
        let version = self
            .library
            .matches
            .versions
            .get(&id)
            .and_then(|pair| pair.lyrics)
            .unwrap_or(0);
        format!("{id}/{version}")
    }
    pub fn offset_ms(&self) -> i32 {
        self.library
            .matches
            .offsets
            .get(&self.timing_key())
            .copied()
            .unwrap_or(0)
    }
    pub fn lyric_time(&self, position: f64) -> u64 {
        ((position * 1000.) as u64).saturating_add_signed(-i64::from(self.offset_ms()))
    }
    pub fn active_line(&self, position: f64) -> usize {
        self.lyrics
            .partition_point(|line| line.time_ms <= self.lyric_time(position))
            .saturating_sub(1)
    }
    fn may_match(&self) -> bool {
        self.queue
            .get(self.queue_index)
            .and_then(|track| track.local.as_deref())
            .is_some_and(|file| {
                self.card
                    .as_ref()
                    .is_some_and(|card| card.volume == file.volume)
                    && !self.library.matches.paused
                    && self.library.matches.folders.contains(&folder(file))
                    && crate::local::included(&file.path, &self.library)
            })
    }
}

impl CloudWaveApp {
    pub(super) fn folder_permission(&mut self, directory: PathBuf) {
        let Some(card) = self.model.card.as_ref() else {
            return;
        };
        let key = (card.volume.clone(), directory);
        let active = self.current_file().is_some_and(|file| folder(file) == key);
        let preferences = &mut self.model.library;
        self.model.batch = Default::default();
        if !preferences.matches.folders.remove(&key) {
            if !crate::local::included(&key.1, preferences)
                || self.model.scanning
                || self.model.scan_error
            {
                return;
            }
            preferences.matches.folders.insert(key);
        }
        if active {
            self.load_matches(false);
        }
        self.state_dirty = true;
    }

    pub(super) fn pause_matching(&mut self) {
        self.model.batch.pause();
        self.model.library.matches.paused = !self.model.library.matches.paused;
        self.load_matches(false);
        self.state_dirty = true;
    }

    pub(super) fn edit_metadata(&mut self, edit: Edit) {
        let Some(track) = self.model.queue.get(self.model.queue_index) else {
            return;
        };
        let id = track.id;
        match edit {
            Edit::Batch => self.batch_action(),
            Edit::Authorize => {
                let Some(file) = track.local.as_deref() else {
                    return;
                };
                if self
                    .model
                    .card
                    .as_ref()
                    .is_some_and(|card| card.volume == file.volume)
                {
                    self.folder_permission(folder(file).1);
                }
            }
            Edit::Pause => self.pause_matching(),
            Edit::Search => self.load_matches(true),
            Edit::Pick(is_lyrics, selection) => {
                let picked = selection
                    .and_then(|index| self.model.results.options.get(index))
                    .map(|candidate| candidate.id);
                if picked.is_some() && !self.model.may_match() {
                    return;
                }
                let correction = self.model.library.matches.versions.entry(id).or_default();
                if is_lyrics {
                    correction.lyrics = picked;
                    correction.lyrics_locked = picked.is_some();
                } else {
                    correction.art = picked;
                    correction.art_locked = picked.is_some();
                }
                if picked.is_none() && self.model.may_match() {
                    self.model.results.options.clear();
                }
                self.load_matches(false);
            }
            Edit::Timing(delta) => {
                let key = self.model.timing_key();
                let offset = self.model.library.matches.offsets.entry(key).or_default();
                *offset = if delta == 0 {
                    0
                } else {
                    offset
                        .saturating_add(i32::from(delta) * 100)
                        .clamp(-30000, 30000)
                };
            }
            Edit::Full => {
                self.model.results.cursor = None;
                self.model.subpages.push(SubPage::Lyrics);
            }
            Edit::Line(delta) => {
                let active = self.model.active_line(self.position());
                self.model.results.cursor = Some(
                    self.model
                        .results
                        .cursor
                        .unwrap_or(active)
                        .saturating_add_signed(delta as isize)
                        .min(self.model.lyrics.len().saturating_sub(1)),
                );
            }
            Edit::Jump => {
                let index = self
                    .model
                    .results
                    .cursor
                    .unwrap_or_else(|| self.model.active_line(self.position()));
                if let Some(line) = self
                    .model
                    .lyrics
                    .get(index)
                    .filter(|line| line.time_ms != u64::MAX)
                {
                    let target = line
                        .time_ms
                        .saturating_add_signed(i64::from(self.model.offset_ms()));
                    if self.audio.has_decoder() {
                        self.cancel_transition();
                        self.audio
                            .seek(self.model.transport.constrain(target as f64 / 1000.));
                        self.audio.resume();
                    } else {
                        self.start_at(self.model.queue_index, target);
                    }
                    self.model.results.cursor = None;
                    self.sync_media_session(false);
                }
            }
            Edit::Follow => self.model.results.cursor = None,
            Edit::Layout => {
                self.model.settings.lyric_layout = (self.model.settings.lyric_layout + 1) % 3
            }
            Edit::Translation => {
                self.model.settings.translation_first = !self.model.settings.translation_first
            }
        }
        self.state_dirty = true;
    }

    pub(super) fn load_matches(&mut self, manual: bool) {
        let Some(track) = self
            .model
            .queue
            .get(self.model.queue_index)
            .filter(|track| track.local.is_some())
            .cloned()
        else {
            return;
        };
        let can_search = self.model.may_match();
        let correction = self
            .model
            .library
            .matches
            .versions
            .get(&track.id)
            .cloned()
            .unwrap_or_default();
        let results = &mut self.model.results;
        results.request = Default::default();
        results.generation = results.generation.wrapping_add(1);
        let generation = results.generation;
        let serial = self.content_serial;
        results.error = false;
        results.pending = false;
        self.model.lyrics = results.original_lines.clone();
        self.model.file_cover = results.original_cover.clone();
        self.active_cover_path = self.model.file_cover.clone();
        let lyrics_missing = self.model.lyrics.is_empty();
        let art_missing = self.model.file_cover.is_none();
        let search = can_search
            && (manual
                || (results.options.is_empty()
                    && ((correction.lyrics.is_none() && lyrics_missing)
                        || (correction.art.is_none() && art_missing))));
        let lyrics_id = correction
            .lyrics
            .filter(|_| correction.lyrics_locked || lyrics_missing);
        let art_id = correction
            .art
            .filter(|_| correction.art_locked || art_missing);
        if !search && lyrics_id.is_none() && art_id.is_none() {
            return;
        }
        results.pending = true;
        let source = MetadataSource {
            client: self.ncm.clone(),
            cache: self.store.cache_dir.join("matches"),
            authorized: can_search,
            cancelled: results.request.0.clone(),
        };
        let sender = self.worker_tx.clone();
        std::thread::spawn(move || {
            let send = |reply| {
                sender
                    .send(WorkerMsg::Match(serial, generation, reply))
                    .is_ok()
            };
            if search {
                let options = source.candidates(&track);
                if !send(Reply::Options(options, manual))
                    || (lyrics_id.is_none() && art_id.is_none())
                {
                    return;
                }
            }
            let (lines, art) = source.assets(lyrics_id, art_id);
            let _ = send(Reply::Assets(lines, art));
        });
    }

    pub(super) fn receive_match(&mut self, serial: u64, generation: u64, reply: Reply) -> bool {
        if serial != self.content_serial || generation != self.model.results.generation {
            return false;
        }
        let Some(track) = self.model.queue.get(self.model.queue_index) else {
            return false;
        };
        self.model.results.pending = false;
        match reply {
            Reply::Options(result, manual) => {
                if !self.model.may_match() {
                    return false;
                }
                self.model.results.error = result.is_err();
                self.model.results.options = result.unwrap_or_default();
                self.model.results.pending = self
                    .model
                    .library
                    .matches
                    .versions
                    .get(&track.id)
                    .is_some_and(|pick| {
                        (pick.lyrics.is_some()
                            && (pick.lyrics_locked || self.model.results.original_lines.is_empty()))
                            || (pick.art.is_some()
                                && (pick.art_locked || self.model.results.original_cover.is_none()))
                    });
                if !manual && confident(track, &self.model.results.options) {
                    let candidate = &self.model.results.options[0];
                    let correction = self
                        .model
                        .library
                        .matches
                        .versions
                        .entry(track.id)
                        .or_default();
                    if self.model.results.original_lines.is_empty() {
                        correction.lyrics.get_or_insert(candidate.id);
                    }
                    if self.model.results.original_cover.is_none() {
                        correction.art.get_or_insert(candidate.id);
                    }
                    self.state_dirty = true;
                    self.load_matches(false);
                } else if !manual && !self.model.results.options.is_empty() {
                    self.show_toast(
                        if self.english() {
                            "Select version in Lyrics & artwork"
                        } else {
                            "请在「歌词与封面」选择版本"
                        },
                        self.now,
                    );
                }
            }
            Reply::Assets(lines, cover) => {
                if let Some(lines) = lines.filter(|lines| !lines.is_empty()) {
                    self.model.lyrics = lines;
                }
                if let Some(path) = cover {
                    self.model.file_cover = Some(path.clone());
                    self.active_cover_path = Some(path);
                }
                self.sync_media_session(false);
            }
        }
        true
    }
}
