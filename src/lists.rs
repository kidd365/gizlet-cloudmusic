use crate::local::{self, browse::Filter, Card, Catalog, Preferences};
use crate::ncm::models::Track;
use crate::state::{Msg, SubPage, UiModel};
use crate::{CloudWaveApp, Overlay, SearchEditor};
use rayui::prelude::*;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Destination {
    Playlist(u64),
    Album(u64),
    Artist(u64),
}

impl Destination {
    pub fn of(page: &SubPage) -> Option<Self> {
        match page {
            SubPage::Playlist(detail) => Some(Self::Playlist(detail.summary.id)),
            SubPage::Album(album, _) => Some(Self::Album(album.id)),
            SubPage::Artist(artist, _) => Some(Self::Artist(artist.id)),
            _ => None,
        }
    }

    pub fn open(self) -> Msg {
        match self {
            Self::Playlist(id) => Msg::OpenPlaylist(id),
            Self::Album(id) => Msg::OpenAlbum(id),
            Self::Artist(id) => Msg::OpenArtist(id),
        }
    }
}

pub fn view(model: &UiModel, panel: &Panel, english: bool) -> Element<Msg> {
    let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
    let mut rows = Vec::new();
    let lists = &model.library.lists;
    let create =
        || button(label("New playlist", "新建歌单")).on_press(Msg::List(Command::Name(None)));
    match panel {
        Panel::Lists => {
            rows.push(
                row([
                    create(),
                    button(label("Import M3U", "导入 M3U"))
                        .on_press(Msg::List(Command::Open(Panel::Import))),
                ])
                .gap(8.),
            );
            for (index, list) in lists.iter().enumerate() {
                rows.push(
                    list_row(&list.name)
                        .trailing(Trailing::Value(list.songs.len().to_string()))
                        .on_press(Msg::List(Command::Play(index)))
                        .on_secondary(
                            Msg::List(Command::Open(Panel::Edit(index))),
                            label("Edit", "整理"),
                        )
                        .on_tertiary(
                            Msg::List(Command::Pin(index)),
                            if list.pinned {
                                label("Unpin", "取消固定")
                            } else {
                                label("Pin", "固定")
                            },
                        ),
                );
            }
        }
        Panel::Edit(index) => {
            let index = *index;
            if let Some(list) = lists.get(index) {
                rows.push(
                    row([
                        button(label("Rename", "重命名"))
                            .on_press(Msg::List(Command::Name(Some(index)))),
                        button(label("Export M3U8", "导出 M3U8"))
                            .on_press(Msg::List(Command::Open(Panel::Export(index)))),
                    ])
                    .gap(8.),
                );
                rows.push(text(label("← → reorder · X remove", "左右移动 · X 移除")));
                for (from, track) in list.songs.iter().enumerate() {
                    rows.push(
                        list_row(&track.name)
                            .on_adjust(move |delta| Msg::List(Command::Move(index, from, delta)))
                            .on_secondary(
                                Msg::List(Command::Remove(index, from)),
                                label("Remove", "移除"),
                            )
                            .focusable(),
                    );
                }
            }
        }
        Panel::Import => {
            if model.catalog.lists.is_empty() {
                rows.push(text(label(
                    "No playlists in selected folders",
                    "收录目录内未找到歌单",
                )));
            }
            for (index, path) in model.catalog.lists.iter().enumerate() {
                rows.push(
                    list_row(path.display().to_string())
                        .on_press(Msg::List(Command::Import(index))),
                );
            }
        }
        Panel::Export(index) => {
            rows.push(text(label("A saves to account exports. Copy to the chosen TF2 folder. X writes directly if writable.","按 A 保存到本账号 exports，复制到所选卡目录即可使用。可写目录也能按 X 直接导出。")).wrap().fill_width());
            for folder in model
                .catalog
                .folders
                .iter()
                .filter(|folder| local::included(folder, &model.library))
            {
                rows.push(
                    list_row(folder.display().to_string())
                        .on_press_hint(
                            Msg::List(Command::Export(*index, folder.clone(), true)),
                            label("Save", "存档"),
                        )
                        .on_secondary(
                            Msg::List(Command::Export(*index, folder.clone(), false)),
                            label("Write TF2", "写入 TF2"),
                        ),
                );
            }
        }
        Panel::Missing(missing) => {
            for line in missing {
                rows.push(list_row(line).focusable());
            }
        }
        Panel::Actions(index) => {
            if let Some(track) = model.source_tracks().get(*index) {
                rows.push(text(&track.name).style(Type::Title).fill_width());
                rows.push(
                    list_row(label("Play next", "下一首播放"))
                        .on_press(Msg::List(Command::Enqueue(true))),
                );
                rows.push(
                    list_row(label("Add to queue", "加到队尾"))
                        .on_press(Msg::List(Command::Enqueue(false))),
                );
                rows.push(create());
                rows.push(section(label("Add to playlist", "添加到歌单")));
                for (index, list) in lists.iter().enumerate() {
                    rows.push(list_row(&list.name).on_press(Msg::List(Command::Add(index))));
                }
            }
        }
    }
    column(rows).gap(6.).scroll().fill()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_roundtrip_missing_and_traversal() {
        let root = std::env::temp_dir().join(format!("cw-list-{}", getrandom::u64().unwrap()));
        std::fs::create_dir_all(root.join("Music/Sub")).unwrap();
        std::fs::write(root.join("Music/中文.mp3"), "original").unwrap();
        let card = Card::detect(&root).unwrap();
        let prefs = Preferences::default();
        let catalog = local::scan(&card, &prefs).unwrap();
        let list = List {
            name: "A/B".into(),
            songs: catalog.tracks.clone(),
            pinned: false,
        };
        let path = export(&card, &prefs, &list, Path::new("Music/Sub"), None).unwrap();
        let saved_path = export(
            &card,
            &prefs,
            &list,
            Path::new("Music/Sub"),
            Some(&root.join("exports")),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(saved_path).unwrap(),
            std::fs::read(&path).unwrap()
        );
        let exported = path.strip_prefix(&root).unwrap();
        let (saved, missing) = import(&card, &catalog, &prefs, exported).unwrap();
        assert_eq!(saved.songs, list.songs);
        assert!(missing.is_empty());
        assert!(export(&card, &prefs, &list, Path::new("Music/.."), None).is_err());
        std::fs::write(
            &path,
            "../中文.mp3\n../missing.mp3\n../../../etc/passwd\nhttps://example.invalid/audio\n",
        )
        .unwrap();
        let (saved, missing) = import(&card, &catalog, &prefs, exported).unwrap();
        assert_eq!(saved.songs.len(), 1);
        assert_eq!(missing.len(), 3);
        assert_eq!(
            std::fs::read(root.join("Music/中文.mp3")).unwrap(),
            b"original"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct List {
    pub name: String,
    pub songs: Vec<Track>,
    pub pinned: bool,
}

#[derive(Debug, Clone)]
pub enum Panel {
    Lists,
    Actions(usize),
    Edit(usize),
    Import,
    Export(usize),
    Missing(Vec<String>),
}

#[derive(Debug, Clone)]
pub enum Command {
    PinOnline(Destination, String),
    Open(Panel),
    Name(Option<usize>),
    Save(String),
    Play(usize),
    Pin(usize),
    PinFilter(Filter),
    Enqueue(bool),
    Add(usize),
    Remove(usize, usize),
    Move(usize, usize, i8),
    QueueMove(usize, i8),
    Import(usize),
    Export(usize, PathBuf, bool),
}

impl Panel {
    pub fn title(&self, english: bool) -> String {
        match (self, english) {
            (Self::Lists, true) => "My playlists",
            (Self::Lists, false) => "本机歌单",
            (Self::Actions(_), true) => "Track actions",
            (Self::Actions(_), false) => "歌曲操作",
            (Self::Edit(_), true) => "Edit playlist",
            (Self::Edit(_), false) => "整理歌单",
            (Self::Import, true) => "Import M3U",
            (Self::Import, false) => "导入 M3U",
            (Self::Export(_), true) => "Save M3U8 to",
            (Self::Export(_), false) => "导出 M3U8 到",
            (Self::Missing(_), true) => "Missing / inaccessible",
            (Self::Missing(_), false) => "失效或无权访问",
        }
        .into()
    }
}

fn normalize(base: &Path, raw: &str) -> Option<PathBuf> {
    if raw.contains(':') || raw.starts_with(['\\', '/']) {
        return None;
    }
    let mut path = base.to_owned();
    for part in Path::new(&raw.replace('\\', "/")).components() {
        match part {
            Component::ParentDir => {
                if !path.pop() {
                    return None;
                }
            }
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(path)
}

fn import(
    card: &Card,
    catalog: &Catalog,
    prefs: &Preferences,
    relative: &Path,
) -> Option<(List, Vec<String>)> {
    if !local::allowed_relative(relative) || !local::included(relative, prefs) {
        return None;
    }
    let path = card.root.join(relative);
    if path.canonicalize().ok()? != path || Card::detect(&card.root).ok()?.volume != card.volume {
        return None;
    }
    let raw = local::text_file(&path)?;
    let mut missing = Vec::new();
    let mut songs = Vec::new();
    let mut cue = None;
    let by_path = catalog
        .tracks
        .iter()
        .filter_map(|track| {
            let file = track.local.as_ref()?;
            Some(((file.path.clone(), file.cue), track))
        })
        .collect::<std::collections::HashMap<_, _>>();
    for line in raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(50000)
    {
        if let Some(number) = line.strip_prefix("#CLOUDWAVE-CUE:") {
            cue = number.parse().ok();
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let file = normalize(relative.parent()?, line);
        let number = cue.take();
        let track = file
            .filter(|path| local::included(path, prefs))
            .and_then(|path| by_path.get(&(path, number)));
        match track {
            Some(track)
                if track.local.as_ref().is_some_and(|file| {
                    file.volume == card.volume && card.root.join(&file.path).is_file()
                }) =>
            {
                songs.push((*track).clone())
            }
            _ => missing.push(line.to_owned()),
        }
    }
    Some((
        List {
            name: relative.file_stem()?.to_str()?.into(),
            songs,
            pinned: false,
        },
        missing,
    ))
}

fn export(
    card: &Card,
    prefs: &Preferences,
    list: &List,
    folder: &Path,
    save: Option<&Path>,
) -> io::Result<PathBuf> {
    let directory = card.root.join(folder);
    if !local::allowed_relative(folder)
        || !local::included(folder, prefs)
        || directory.canonicalize()? != directory
        || Card::detect(&card.root)? != *card
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut output = String::from("#EXTM3U\n");
    for track in &list.songs {
        let Some(file) = track.local.as_deref() else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        card.resolve(file, prefs)
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
        if file
            .path
            .to_string_lossy()
            .contains(['\n', '\r', ':', '\\'])
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if let Some(number) = file.cue {
            output.push_str(&format!("#CLOUDWAVE-CUE:{number}\n"));
        }
        output.push_str("./");
        output.push_str(&"../".repeat(folder.components().count()));
        output.push_str(&file.path.to_string_lossy());
        output.push('\n');
    }
    let prefix = list
        .name
        .chars()
        .filter(|ch| ch.is_alphanumeric() || *ch == '-')
        .take(36)
        .collect::<String>();
    let target = save.unwrap_or(&directory);
    if save.is_some() {
        std::fs::create_dir_all(target)?;
    }
    let path = target.join(format!("{}-{}.m3u8", prefix, crate::cache::now_secs()));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    file.write_all(output.as_bytes())?;
    file.sync_all()?;
    Ok(path)
}

impl UiModel {
    pub fn source_tracks(&self) -> &[Track] {
        match self
            .subpages
            .iter()
            .rev()
            .find(|page| !matches!(page, SubPage::Lists(Panel::Actions(_))))
        {
            Some(SubPage::OfflineCache) => &self.offline_tracks,
            Some(page) => page.tracks().unwrap_or_default(),
            None => &self.search_results.songs,
        }
    }
}

impl CloudWaveApp {
    pub(super) fn list_action(&mut self, cmd: Command) {
        let english = self.english();
        let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
        let library = &mut self.model.library;
        match cmd {
            Command::PinOnline(destination, name) => {
                if let Some(index) = library
                    .online_pins
                    .iter()
                    .position(|(other, _)| *other == destination)
                {
                    library.online_pins.remove(index);
                } else {
                    library.online_pins.push((destination, name));
                }
            }
            Command::Open(panel) => self.model.subpages.push(SubPage::Lists(panel)),
            Command::Name(index) => {
                let name = index
                    .and_then(|index| library.lists.get(index))
                    .map(|list| list.name.clone())
                    .unwrap_or_default();
                self.naming = Some(index);
                self.model.search_editor = Some(SearchEditor::new(name, !english));
                self.model.overlay = Some(Overlay::SearchKeyboard);
            }
            Command::Save(text) => {
                let name = text.trim().chars().take(64).collect::<String>();
                if name.is_empty() {
                    return;
                }
                match self.naming.take() {
                    Some(Some(index)) => {
                        if let Some(list) = library.lists.get_mut(index) {
                            list.name = name;
                        }
                    }
                    Some(None) => library.lists.push(List {
                        name,
                        songs: vec![],
                        pinned: false,
                    }),
                    None => return,
                }
            }
            Command::Play(index) => {
                self.model.album_page = false;
                if let Some(list) = library.lists.get(index) {
                    self.model.page = 0;
                    self.model
                        .subpages
                        .push(SubPage::Collection(list.name.clone(), list.songs.clone()));
                }
            }
            Command::Pin(index) => {
                if let Some(list) = library.lists.get_mut(index) {
                    list.pinned = !list.pinned;
                }
            }
            Command::PinFilter(filter) => {
                if let Some(index) = library.pins.iter().position(|pin| pin == &filter) {
                    library.pins.remove(index);
                } else {
                    library.pins.push(filter);
                }
            }
            Command::Enqueue(_) | Command::Add(_) => {
                let Some(SubPage::Lists(Panel::Actions(index))) = self.model.subpages.last() else {
                    return;
                };
                let Some(track) = self.model.source_tracks().get(*index).cloned() else {
                    return;
                };
                if let Command::Enqueue(next) = cmd {
                    let len = self.model.queue.len();
                    let at = if next {
                        (self.model.queue_index + 1).min(len)
                    } else {
                        len
                    };
                    self.shuffle.insert(at, self.model.queue_index, len, next);
                    self.model.queue.insert(at, track);
                    self.model.is_fm_mode = false;
                    self.sync_media_session(true);
                } else if let Command::Add(index) = cmd {
                    if let Some(list) = self.model.library.lists.get_mut(index) {
                        list.songs.push(track);
                    }
                }
                self.model.subpages.pop();
                self.show_toast(label("Added", "已添加"), self.now);
            }
            Command::Move(index, from, delta) => {
                if let Some(list) = library.lists.get_mut(index) {
                    let mut cursor = from;
                    crate::queue::move_item(&mut list.songs, &mut cursor, from, delta);
                }
            }
            Command::Remove(index, from) => {
                if let Some(list) = library.lists.get_mut(index) {
                    if from < list.songs.len() {
                        list.songs.remove(from);
                    }
                }
            }
            Command::QueueMove(from, delta) => {
                crate::queue::move_item(
                    &mut self.model.queue,
                    &mut self.model.queue_index,
                    from,
                    delta,
                );
                self.shuffle = Default::default();
                self.sync_media_session(true);
            }
            Command::Import(index) => {
                let result = self.model.card.as_ref().and_then(|card| {
                    import(
                        card,
                        &self.model.catalog,
                        library,
                        self.model.catalog.lists.get(index)?,
                    )
                });
                if let Some((list, missing)) = result {
                    library.lists.push(list);
                    self.model.subpages.pop();
                    if missing.is_empty() {
                        self.show_toast(label("Imported", "导入完成"), self.now);
                    } else {
                        self.model
                            .subpages
                            .push(SubPage::Lists(Panel::Missing(missing)));
                    }
                } else {
                    self.show_toast(label("Cannot read playlist", "无法读取歌单"), self.now);
                }
            }
            Command::Export(index, folder, to_save) => {
                let save = to_save.then(|| self.store.save_dir.join("exports"));
                let result = self.model.card.as_ref().and_then(|card| {
                    export(
                        card,
                        library,
                        library.lists.get(index)?,
                        &folder,
                        save.as_deref(),
                    )
                    .ok()
                });
                if let Some(path) = result {
                    self.show_toast(path.file_name().unwrap().to_string_lossy(), self.now);
                    if !to_save {
                        self.rescan();
                    }
                } else {
                    self.show_toast(
                        label(
                            "Check card, write access and local tracks",
                            "请检查写权限，且歌单须全部来自当前卡",
                        ),
                        self.now,
                    );
                }
            }
        }
        self.state_dirty = true;
    }
}
