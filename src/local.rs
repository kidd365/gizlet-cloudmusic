use crate::ncm::models::{parse_bilingual_lyrics, LyricLine, Track};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use symphonia::core::codecs::{CODEC_TYPE_AAC, CODEC_TYPE_NULL};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{Limit, MetadataOptions, MetadataRevision, StandardTagKey as Key};
use symphonia::core::probe::Hint;
pub mod browse;
mod cue;

const TEXT_LIMIT: usize = 1024 * 1024;
const ART_LIMIT: usize = 6 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileTrack {
    pub volume: String,
    pub path: PathBuf,
    pub cue: Option<u16>,
    pub start_ms: u64,
    pub disc: u16,
    pub number: u16,
    pub album_artist: String,
    pub sample_rate: u32,
    pub bits: u32,
    pub kbps: u64,
    pub track_gain: Option<i16>,
    pub album_gain: Option<i16>,
    pub added: u64,
    pub issue: Option<Issue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Issue {
    Unsupported,
    Damaged,
    Denied,
    Missing,
}

impl Issue {
    pub fn message(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Unsupported, true) => "Unsupported codec. Skip track.",
            (Self::Unsupported, false) => "不支持此编码，请切歌",
            (Self::Damaged, true) => "Damaged file. Retry or skip.",
            (Self::Damaged, false) => "文件损坏，请重试或切歌",
            (Self::Denied, true) => "Folder or file access denied.",
            (Self::Denied, false) => "文件或目录无读取权限",
            (Self::Missing, true) => "Insert original TF2 and retry.",
            (Self::Missing, false) => "找不到歌曲，请插回原卡后重试",
        }
    }
}

impl FileTrack {
    pub fn id(&self) -> u64 {
        let key = format!("{}\0{}\0{:?}", self.volume, self.path.display(), self.cue);
        let hash = key.bytes().fold(14695981039346656037u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
        });
        hash | (1 << 63)
    }

    pub fn format(&self) -> String {
        extension(&self.path).to_ascii_uppercase()
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub online_pins:Vec<(crate::lists::Destination,String)>,
    pub week: crate::personal::Week,
    pub lists: Vec<crate::lists::List>,
    pub pins: Vec<browse::Filter>,
    pub matches: crate::matching::Matches,
    pub last_heard: BTreeMap<u64, u64>,
    pub folders: BTreeSet<PathBuf>,
    pub excluded: BTreeSet<PathBuf>,
    pub hidden: BTreeSet<u64>,
    pub added: BTreeMap<u64, u64>,
    pub positions: BTreeMap<u64, u64>,
    pub favorites: Vec<Track>,
}

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum StartPage {
    #[default]
    Discover,
    Local,
    Recent,
    Queue,
}

impl StartPage {
    pub fn next(self) -> Self {
        match self {
            Self::Discover => Self::Local,
            Self::Local => Self::Recent,
            Self::Recent => Self::Queue,
            Self::Queue => Self::Discover,
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Discover, true) => "Discover",
            (Self::Discover, false) => "发现",
            (Self::Local, true) => "TF2",
            (Self::Local, false) => "本地音乐",
            (Self::Recent, true) => "Recent",
            (Self::Recent, false) => "最近播放",
            (Self::Queue, true) => "Last list",
            (Self::Queue, false) => "上次歌单",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub root: PathBuf,
    pub volume: String,
}

pub fn root() -> PathBuf {
    if let Some(path) = std::env::var_os("CLOUDWAVE_TF2").filter(|value| !value.is_empty()) {
        return path.into();
    }
    for name in ["r36-disks.conf", "r36s-disks.conf"] {
        if let Ok(text) = fs::read_to_string(Path::new("/data/device/settings").join(name)) {
            if let Some(mount) = configured_mount(&text) {
                return mount;
            }
            break;
        }
    }
    "/media/tf2".into()
}

fn configured_mount(config: &str) -> Option<PathBuf> {
    let name = config
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("tf2=/media/"))?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    Some(Path::new("/media").join(name))
}

fn volume_id(root: &Path) -> io::Result<String> {
    let meta = root.metadata()?;
    let device = meta.dev();
    if root
        .parent()
        .is_some_and(|parent| parent.metadata().is_ok_and(|info| info.dev() == device))
    {
        if root.parent() == Some(Path::new("/media")) && std::env::var_os("CLOUDWAVE_TF2").is_none()
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        return Ok(format!("dir-{device}-{}", meta.ino()));
    }
    let block = PathBuf::from(format!(
        "/sys/dev/block/{}:{}",
        libc::major(device),
        libc::minor(device)
    ));
    for cid in ["device/cid", "../device/cid"] {
        if let Ok(value) = fs::read_to_string(block.join(cid)) {
            return Ok(format!("cid-{}-{}", value.trim(), meta.ino()));
        }
    }
    if let Ok(entries) = fs::read_dir("/dev/disk/by-uuid") {
        for entry in entries.flatten() {
            if entry
                .path()
                .metadata()
                .is_ok_and(|info| info.rdev() == device)
            {
                return Ok(format!("uuid-{}", entry.file_name().to_string_lossy()));
            }
        }
    }
    Ok(format!("dir-{device}-{}", meta.ino()))
}

pub fn allowed_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn excluded(path: &Path, prefs: &Preferences) -> bool {
    path.components().any(|part| {
        let name = part.as_os_str().to_string_lossy().to_lowercase();
        name.starts_with('.')
            || matches!(
                name.as_str(),
                "game" | "games" | "rom" | "roms" | "bios" | "游戏" | "system volume information"
            )
    }) || prefs.excluded.iter().any(|item| path.starts_with(item))
}

pub fn included(path: &Path, prefs: &Preferences) -> bool {
    !excluded(path, prefs)
        && (path.starts_with("Music")
            || path.starts_with("音乐")
            || prefs.folders.iter().any(|folder| path.starts_with(folder)))
}

impl Card {
    pub fn detect(path: &Path) -> io::Result<Self> {
        let root = path.canonicalize()?;
        let volume = volume_id(&root)?;
        Ok(Self { root, volume })
    }

    pub fn resolve(&self, file: &FileTrack, prefs: &Preferences) -> Result<PathBuf, Issue> {
        if file.volume != self.volume || volume_id(&self.root).ok().as_ref() != Some(&self.volume) {
            return Err(Issue::Missing);
        }
        if !allowed_relative(&file.path) || !included(&file.path, prefs) {
            return Err(Issue::Denied);
        }
        let path = self.root.join(&file.path);
        match path.canonicalize() {
            Ok(real) if real == path && real.is_file() => Ok(real),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(Issue::Missing),
            _ => Err(Issue::Denied),
        }
    }
}

#[derive(Default, Debug)]
pub struct Catalog {
    pub tracks: Vec<Track>,
    pub folders: Vec<PathBuf>,
    pub lists: Vec<PathBuf>,
}

pub fn scan(card: &Card, prefs: &Preferences) -> io::Result<Catalog> {
    if Card::detect(&card.root)? != *card {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut library = Catalog::default();
    let mut stack = vec![PathBuf::new()];
    while let Some(folder) = stack.pop() {
        let path = card.root.join(&folder);
        let mut files = Vec::new();
        let mut cues = BTreeMap::new();
        for item in fs::read_dir(&path)? {
            let item = item?;
            let relative = folder.join(item.file_name());
            if relative.to_str().is_none() || excluded(&relative, prefs) {
                continue;
            }
            let kind = item.file_type()?;
            if kind.is_dir() {
                library.folders.push(relative.clone());
                if included(&relative, prefs)
                    || prefs.folders.iter().any(|root| root.starts_with(&relative))
                {
                    stack.push(relative);
                }
            } else if kind.is_file() && included(&relative, prefs) {
                match extension(&relative).as_str() {
                    "cue" => cue::parse(&card.root, &relative, &mut cues),
                    "flac" | "wav" | "mp3" | "aac" | "m4a" | "ogg" | "ape" | "wv" => {
                        files.push(relative)
                    }
                    "m3u8" | "m3u" => library.lists.push(relative),
                    _ => {}
                }
            }
        }
        for relative in files {
            let track = inspect(card, relative.clone());
            let songs = cues
                .get(&relative)
                .and_then(|entries| cue::split(&track, entries))
                .unwrap_or_else(|| vec![track]);
            for mut song in songs {
                if let Some(added) = prefs.added.get(&song.id) {
                    song.local.as_mut().unwrap().added = *added;
                }
                library.tracks.push(song);
            }
        }
    }
    if Card::detect(&card.root)? != *card {
        return Err(io::ErrorKind::NotFound.into());
    }
    library.folders.sort();
    library.lists.sort();
    library.tracks.sort_by(|left, right| {
        left.local
            .as_ref()
            .unwrap()
            .path
            .cmp(&right.local.as_ref().unwrap().path)
    });
    Ok(library)
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn options() -> MetadataOptions {
    MetadataOptions {
        limit_metadata_bytes: Limit::Maximum(TEXT_LIMIT),
        limit_visual_bytes: Limit::Maximum(ART_LIMIT),
    }
}

#[derive(Default)]
struct Tags {
    title: String,
    artist: String,
    album: String,
    lyrics: String,
    art: Option<Vec<u8>>,
}

fn number(value: &str) -> u16 {
    value
        .split('/')
        .next()
        .and_then(|part| part.trim().parse().ok())
        .unwrap_or_default()
}

fn gain(value: &str) -> Option<i16> {
    let decibels = value.split_whitespace().next()?.parse::<f32>().ok()?;
    decibels
        .is_finite()
        .then_some((decibels.clamp(-30., 12.) * 100.).round() as i16)
}

impl Tags {
    fn read(&mut self, revision: &MetadataRevision, file: &mut FileTrack, assets: bool) {
        for tag in revision.tags() {
            let value = tag.value.to_string();
            let value = value.trim_matches(['\0', ' ', '\n', '\r']);
            if value.is_empty() || value.len() > TEXT_LIMIT {
                continue;
            }
            match tag.std_key {
                Some(Key::TrackTitle) => self.title = value.into(),
                Some(Key::Artist) => self.artist = value.into(),
                Some(Key::Album) => self.album = value.into(),
                Some(Key::AlbumArtist) => file.album_artist = value.into(),
                Some(Key::DiscNumber) => file.disc = number(value),
                Some(Key::TrackNumber) => file.number = number(value),
                Some(Key::Lyrics) if assets => self.lyrics = value.into(),
                Some(Key::ReplayGainTrackGain) => file.track_gain = gain(value),
                Some(Key::ReplayGainAlbumGain) => file.album_gain = gain(value),
                _ => match tag.key.to_ascii_uppercase().as_str() {
                    "LYRICS" | "UNSYNCEDLYRICS" | "UNSYNCED LYRICS" if assets => {
                        self.lyrics = value.into()
                    }
                    "REPLAYGAIN_TRACK_GAIN" => file.track_gain = gain(value),
                    "REPLAYGAIN_ALBUM_GAIN" => file.album_gain = gain(value),
                    _ => {}
                },
            }
        }
        if assets && self.art.is_none() {
            self.art = revision
                .visuals()
                .iter()
                .find(|art| !art.data.is_empty() && art.data.len() <= ART_LIMIT)
                .map(|art| art.data.to_vec());
        }
    }
}

fn probe(path: &Path, file: &mut FileTrack, tags: &mut Tags, assets: bool) -> Result<u64, Issue> {
    let ext = extension(path);
    if matches!(ext.as_str(), "ape" | "wv") {
        return Err(Issue::Unsupported);
    }
    let source = File::open(path).map_err(|_| Issue::Denied)?;
    let bytes = source.metadata().map_or(0, |meta| meta.len());
    let stream = MediaSourceStream::new(Box::new(source), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(&ext);
    let mut probed = symphonia::default::get_probe()
        .format(
            &hint,
            stream,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &options(),
        )
        .map_err(|_| Issue::Damaged)?;
    if let Some(metadata) = probed.metadata.get() {
        if let Some(revision) = metadata.current() {
            tags.read(revision, file, assets);
        }
    }
    if let Some(revision) = probed.format.metadata().current() {
        tags.read(revision, file, assets);
    }
    let audio = probed
        .format
        .tracks()
        .iter()
        .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or(Issue::Unsupported)?;
    let params = &audio.codec_params;
    if (ext == "m4a" && params.codec != CODEC_TYPE_AAC)
        || symphonia::default::get_codecs()
            .get_codec(params.codec)
            .is_none()
    {
        return Err(Issue::Unsupported);
    }
    file.sample_rate = params.sample_rate.unwrap_or(0);
    file.bits = params.bits_per_sample.unwrap_or(0);
    let duration = params
        .time_base
        .zip(params.n_frames)
        .map_or(0, |(base, frames)| {
            let time = base.calc_time(frames);
            time.seconds
                .saturating_mul(1000)
                .saturating_add((time.frac * 1000.).round() as u64)
        });
    file.kbps = bytes.saturating_mul(8).checked_div(duration).unwrap_or(0);
    Ok(duration)
}

fn inspect(card: &Card, path: PathBuf) -> Track {
    let mut file = FileTrack {
        volume: card.volume.clone(),
        path,
        added: crate::cache::now_secs(),
        ..Default::default()
    };
    let mut tags = Tags::default();
    let absolute = card.root.join(&file.path);
    let duration_ms = probe(&absolute, &mut file, &mut tags, false).unwrap_or_else(|error| {
        file.issue = Some(error);
        0
    });
    let stem = file.path.file_stem().unwrap_or_default().to_string_lossy();
    let (artist, title) = stem.split_once(" - ").unwrap_or(("", &stem));
    if tags.title.is_empty() {
        tags.title = title.trim().into();
    }
    if tags.artist.is_empty() {
        tags.artist = artist.trim().into();
    }
    if tags.album.is_empty() {
        tags.album = file
            .path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
    }
    if file.album_artist.is_empty() {
        file.album_artist = tags.artist.clone();
    }
    Track {
        id: file.id(),
        name: tags.title,
        artists: tags.artist,
        artist_id: 0,
        album: tags.album,
        album_id: 0,
        cover_url: String::new(),
        duration_ms,
        fee: 0,
        is_cloud: false,
        local: Some(Box::new(file)),
    }
}

pub fn read_bytes(path: &Path, limit: usize) -> Option<Vec<u8>> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= limit).then_some(bytes)
}

pub fn text_file(path: &Path) -> Option<String> {
    let bytes = read_bytes(path, TEXT_LIMIT)?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(value) => value.trim_start_matches('\u{feff}').to_owned(),
        Err(_) => encoding_rs::GBK.decode(&bytes).0.into_owned(),
    };
    (!text.trim().is_empty()).then_some(text)
}

pub fn thumbnail(bytes: &[u8], directory: &Path) -> Option<PathBuf> {
    use md5::{Digest, Md5};
    if bytes.len() > ART_LIMIT {
        return None;
    }
    let path = directory.join(format!("{:x}.png", Md5::digest(bytes)));
    if path.is_file() {
        return Some(path);
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(384, 384);
    fs::create_dir_all(directory).ok()?;
    let temp = path.with_extension(format!("{}.tmp", getrandom::u64().ok()?));
    image
        .save_with_format(&temp, image::ImageFormat::Png)
        .ok()?;
    fs::rename(temp, &path).ok()?;
    Some(path)
}

pub fn lyrics(text: &str) -> Vec<LyricLine> {
    let lines = parse_bilingual_lyrics(text, None);
    if !lines.is_empty() {
        return lines;
    }
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| LyricLine {
            text: line.to_owned(),
            time_ms: u64::MAX,
            trans: None,
        })
        .collect()
}

pub fn assets(path: &Path, file: &FileTrack, cache: &Path) -> (Vec<LyricLine>, Option<PathBuf>) {
    let mut tags = Tags::default();
    let _ = probe(path, &mut file.clone(), &mut tags, true);
    let raw = ["lrc", "LRC"]
        .iter()
        .find_map(|ext| text_file(&path.with_extension(ext)))
        .unwrap_or(tags.lyrics);
    let mut lines = lyrics(&raw);
    if file.cue.is_some() {
        lines.retain(|line| line.time_ms >= file.start_ms);
        for line in &mut lines {
            if line.time_ms != u64::MAX {
                line.time_ms -= file.start_ms;
            }
        }
    }
    let art = tags
        .art
        .and_then(|data| thumbnail(&data, cache))
        .or_else(|| {
            ["jpg", "jpeg", "png", "JPG", "PNG"]
                .into_iter()
                .map(|ext| path.with_extension(ext))
                .chain(
                    ["cover.jpg", "folder.png"]
                        .into_iter()
                        .map(|name| path.with_file_name(name)),
                )
                .find_map(|item| thumbnail(&read_bytes(&item, ART_LIMIT)?, cache))
        });
    (lines, art)
}

#[cfg(test)]
mod tests;
