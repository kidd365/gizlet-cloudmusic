use super::{text_file, Track};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct Entry {
    number: u16,
    title: String,
    artist: String,
    album: String,
    album_artist: String,
    start: Option<u64>,
}

fn value(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(start) = trimmed.strip_prefix('"') {
        start.split('"').next().unwrap_or("")
    } else {
        trimmed
    }
}

fn timestamp(raw: &str) -> Option<u64> {
    let mut parts = raw.split(':');
    let minutes = parts.next()?.parse::<u32>().ok()?;
    let seconds = parts.next()?.parse::<u32>().ok()?;
    let frames = parts.next()?.parse::<u32>().ok()?;
    if seconds >= 60 || frames >= 75 || parts.next().is_some() {
        return None;
    }
    Some(u64::from(minutes) * 60000 + u64::from(seconds * 1000 + (frames * 1000 + 37) / 75))
}

pub fn parse(root: &Path, path: &Path, map: &mut BTreeMap<PathBuf, Vec<Entry>>) {
    let Some(text) = text_file(&root.join(path)) else {
        return;
    };
    let mut album = String::new();
    let mut artist = String::new();
    let mut file = None;
    let mut in_track = false;
    for line in text.lines() {
        let Some((key, raw)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let raw = raw.trim();
        match key.to_ascii_uppercase().as_str() {
            "FILE" => {
                let name = if raw.starts_with('"') {
                    value(raw)
                } else {
                    raw.rsplit_once(char::is_whitespace)
                        .map_or(raw, |pair| pair.0)
                };
                file = Path::new(name)
                    .file_name()
                    .map(|name| path.with_file_name(name));
                in_track = false;
            }
            "TRACK" => {
                let Some(file) = file.as_ref() else { continue };
                let mut parts = raw.split_whitespace();
                let Some(number) = parts.next().and_then(|item| item.parse().ok()) else {
                    continue;
                };
                in_track = parts
                    .next()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("audio"));
                if in_track {
                    map.entry(file.clone()).or_default().push(Entry {
                        number,
                        album: album.clone(),
                        album_artist: artist.clone(),
                        artist: artist.clone(),
                        ..Default::default()
                    });
                }
            }
            "TITLE" if !in_track => album = value(raw).into(),
            "PERFORMER" if !in_track => artist = value(raw).into(),
            key if in_track => {
                let Some(entry) = file
                    .as_ref()
                    .and_then(|name| map.get_mut(name))
                    .and_then(|list| list.last_mut())
                else {
                    continue;
                };
                match key {
                    "TITLE" => entry.title = value(raw).into(),
                    "PERFORMER" => entry.artist = value(raw).into(),
                    "INDEX" => {
                        if let Some(("01", time)) = raw.split_once(char::is_whitespace) {
                            entry.start = timestamp(time.trim());
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

pub fn split(track: &Track, entries: &[Entry]) -> Option<Vec<Track>> {
    if entries.is_empty() || track.local.as_ref()?.issue.is_some() {
        return None;
    }
    let mut songs = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 && entries[index - 1].number >= entry.number {
            return None;
        }
        let start = entry.start?;
        let end = entries
            .get(index + 1)
            .and_then(|next| next.start)
            .unwrap_or(track.duration_ms);
        if end <= start || end > track.duration_ms {
            return None;
        }
        let mut song = track.clone();
        let file = song.local.as_mut()?;
        file.cue = Some(entry.number);
        file.number = entry.number;
        file.start_ms = start;
        song.id = file.id();
        song.duration_ms = end - start;
        if !entry.album.is_empty() {
            song.album = entry.album.clone();
        }
        if !entry.album_artist.is_empty() {
            file.album_artist = entry.album_artist.clone();
        }
        if !entry.artist.is_empty() {
            song.artists = entry.artist.clone();
        }
        song.name = if entry.title.is_empty() {
            format!("{} · {:02}", song.name, entry.number)
        } else {
            entry.title.clone()
        };
        songs.push(song);
    }
    Some(songs)
}
