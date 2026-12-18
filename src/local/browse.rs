use super::{Preferences, Track};
use crate::pinyin::Dictionary;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const PAGE: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Filter {
    Artist(String),
    Album(String),
    Versions(String),
    New,
    Lossless,
    Hidden,
    Forgotten,
    Query(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Artists,
    Albums,
    Versions,
}

impl Group {
    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Artists, true) => "Artists",
            (Self::Artists, false) => "歌手",
            (Self::Albums, true) => "Albums",
            (Self::Albums, false) => "专辑",
            (Self::Versions, true) => "Versions",
            (Self::Versions, false) => "重复版本",
        }
    }

    fn key(self, track: &Track) -> String {
        match self {
            Group::Artists => {
                if track.artists.is_empty() {
                    "—".into()
                } else {
                    track.artists.clone()
                }
            }
            Group::Albums => format!(
                "{} · {}",
                track.local.as_ref().unwrap().album_artist,
                track.album
            ),
            Group::Versions => {
                format!("{} · {}", track.name.trim(), track.artists.trim()).to_lowercase()
            }
        }
    }

    pub fn filter(self, key: String) -> Filter {
        match self {
            Group::Artists => Filter::Artist(key),
            Group::Albums => Filter::Album(key),
            Group::Versions => Filter::Versions(key),
        }
    }

    pub fn groups(self, tracks: &[Track], prefs: &Preferences) -> Vec<(String, usize)> {
        let mut groups = BTreeMap::new();
        for track in tracks
            .iter()
            .filter(|track| !prefs.hidden.contains(&track.id))
        {
            *groups.entry(self.key(track)).or_default() += 1;
        }
        groups
            .into_iter()
            .filter(|(_, count)| self != Group::Versions || *count > 1)
            .collect()
    }
}

fn matches_initials(value: &str, query: &str, initial: &HashMap<char, HashSet<char>>) -> bool {
    let lower = value.to_lowercase();
    if lower.contains(query) {
        return true;
    }
    let letters: Vec<_> = lower
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .collect();
    let key: Vec<_> = query.chars().collect();
    !key.is_empty()
        && letters.windows(key.len()).any(|window| {
            window.iter().zip(&key).all(|(letter, expected)| {
                letter == expected
                    || initial
                        .get(letter)
                        .is_some_and(|options| options.contains(expected))
            })
        })
}

impl Filter {
    pub fn title(&self, english: bool) -> String {
        match self {
            Self::Artist(name) | Self::Album(name) | Self::Versions(name) | Self::Query(name) => {
                name.clone()
            }
            Self::New => if english {
                "Recently added"
            } else {
                "最近添加"
            }
            .into(),
            Self::Lossless => if english { "Lossless" } else { "只听无损" }.into(),
            Self::Hidden => if english { "Hidden" } else { "已隐藏" }.into(),
            Self::Forgotten => if english {
                "Rediscover"
            } else {
                "很久没听"
            }
            .into(),
        }
    }

    pub fn select(
        &self,
        tracks: &[Track],
        prefs: &Preferences,
        dict: Option<&Dictionary>,
    ) -> Vec<Track> {
        let initial = if matches!(self, Self::Query(_)) {
            dict.map(Dictionary::initials).unwrap_or_default()
        } else {
            HashMap::new()
        };
        let now = crate::cache::now_secs();
        let month = 30 * 86400;
        let mut result = tracks
            .iter()
            .filter(|track| {
                if prefs.hidden.contains(&track.id) {
                    return *self == Self::Hidden;
                }
                match self {
                    Self::Hidden => false,
                    Self::Artist(key) => Group::Artists.key(track) == *key,
                    Self::Album(key) => Group::Albums.key(track) == *key,
                    Self::Versions(key) => Group::Versions.key(track) == *key,
                    Self::New => track
                        .local
                        .as_ref()
                        .is_some_and(|file| now.saturating_sub(file.added) <= month),
                    Self::Forgotten => prefs
                        .last_heard
                        .get(&track.id)
                        .is_none_or(|time| now.saturating_sub(*time) > month),
                    Self::Lossless => track.local.as_ref().is_some_and(|file| {
                        matches!(file.format().as_str(), "FLAC" | "WAV") && file.issue.is_none()
                    }),
                    Self::Query(query) => [&track.name, &track.artists, &track.album]
                        .iter()
                        .any(|text| matches_initials(text, query, &initial)),
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        match self {
            Self::New => {
                result.sort_by_key(|track| std::cmp::Reverse(track.local.as_ref().unwrap().added))
            }
            Self::Artist(_) | Self::Album(_) => result.sort_by(|left, right| {
                let first = left.local.as_ref().unwrap();
                let second = right.local.as_ref().unwrap();
                (&left.album, first.disc, first.number, &first.path).cmp(&(
                    &right.album,
                    second.disc,
                    second.number,
                    &second.path,
                ))
            }),
            _ => {}
        }
        result
    }
}

pub fn turn(start: usize, delta: i8, len: usize, current: usize) -> usize {
    let pages = len.div_ceil(PAGE).max(1);
    let page = if delta == 0 {
        current.min(len.saturating_sub(1)) / PAGE
    } else {
        (start as i64 / PAGE as i64 + i64::from(delta)).rem_euclid(pages as i64) as usize
    };
    page * PAGE
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn polyphonic_english_and_pages() {
        let dict = Dictionary::from_pairs(&[
            ("zhou", "周"),
            ("jie", "杰"),
            ("lun", "伦"),
            ("zhong", "重"),
            ("chong", "重"),
            ("qing", "庆"),
        ]);
        for (text, query) in [
            ("周杰伦", "zjl"),
            ("重庆", "cq"),
            ("重庆", "zq"),
            ("Untitled LIVE", "live"),
        ] {
            assert!(matches_initials(text, query, &dict.initials()));
        }
        assert_eq!(turn(0, -1, 10000, 0), 9990);
        assert_eq!(turn(9990, 1, 10000, 0), 0);
        assert_eq!(turn(0, 0, 10000, 200), 200);
    }
}
