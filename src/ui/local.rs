use super::track_row;
use crate::local::browse::{Filter, Group, PAGE};
use crate::ncm::models::format_duration;
use crate::state::{Msg, SubPage, UiModel};
use rayui::prelude::*;

pub fn view(model: &UiModel, page: &SubPage, english: bool) -> Element<Msg> {
    let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
    let mut rows = Vec::new();
    match page {
        SubPage::Local => {
            if let Some(track) = model.queue.get(model.queue_index) {
                rows.push(
                    list_row(format!(
                        "{} · {}",
                        label("Continue", "继续播放"),
                        track.name
                    ))
                    .role(Role::Primary)
                    .trailing(Trailing::Value(format_duration(
                        model.resume_ms as f64 / 1000.,
                    )))
                    .on_press(Msg::Continue),
                );
            }
            let ready = model.card.is_some() && !model.scanning && !model.scan_error;
            let status = if model.scan_error {
                label("Cannot read folder", "无法读取目录，请检查权限")
            } else if model.card.is_none() {
                label("No TF2 card", "未插入 TF2 卡")
            } else if model.scanning {
                label("Scanning…", "正在扫描…")
            } else if model.catalog.tracks.is_empty() {
                label("No music in selected folders", "所选目录暂无音乐")
            } else {
                label("All tracks", "全部歌曲")
            };
            rows.push(
                list_row(status)
                    .icon(Icon::Storage)
                    .trailing(Trailing::Value(if ready {
                        model.catalog.tracks.len().to_string()
                    } else {
                        String::new()
                    }))
                    .key("tf2-status")
                    .on_press_hint(
                        if model.scanning || ready && !model.catalog.tracks.is_empty() {
                            Msg::OpenFolder(Default::default())
                        } else {
                            Msg::Rescan
                        },
                        if model.scanning {
                            status
                        } else if ready && !model.catalog.tracks.is_empty() {
                            label("Open", "打开")
                        } else {
                            label("Rescan", "重新扫描")
                        },
                    ),
            );
            rows.push(
                row([
                    button(label("Folders", "选择目录"))
                        .on_press(Msg::OpenFolders)
                        .disabled(model.card.is_none())
                        .fill_width(),
                    button(label("Rescan", "重新扫描"))
                        .on_press(Msg::Rescan)
                        .disabled(model.scanning)
                        .fill_width(),
                    button(label("Favorites", "本机收藏"))
                        .on_press(Msg::OpenFavorites)
                        .fill_width(),
                ])
                .gap(8.)
                .fill_width(),
            );
            rows.push(
                row(
                    [Group::Artists, Group::Albums, Group::Versions].map(|group| {
                        button(group.label(english))
                            .button_style(ButtonStyle::Tonal)
                            .on_press(Msg::Browse(group))
                            .fill_width()
                            .disabled(!ready)
                    }),
                )
                .gap(8.)
                .fill_width(),
            );
            rows.push(
                list_row(label(
                    "Search · initials or name",
                    "搜索 · 歌名、歌手或拼音首字母",
                ))
                .on_press(Msg::LocalSearch)
                .disabled(!ready),
            );
            for filter in [
                Filter::New,
                Filter::Lossless,
                Filter::Forgotten,
                Filter::Hidden,
            ] {
                rows.push(
                    list_row(filter.title(english))
                        .on_press(Msg::Filter(filter))
                        .disabled(!ready),
                );
            }
            if ready {
                for folder in &model.catalog.folders {
                    if crate::local::included(folder, &model.library) {
                        rows.push(
                            list_row(folder.display().to_string())
                                .trailing(Trailing::Chevron)
                                .on_press(Msg::OpenFolder(folder.clone())),
                        );
                    }
                }
            }
        }
        SubPage::Folders => {
            let mut folders = model.catalog.folders.clone();
            folders.extend(model.library.excluded.iter().cloned());
            folders.sort();
            folders.dedup();
            rows.push(
                text(label(
                    "A scans this folder. X allows NetEase to search titles and artists here only.",
                    "A 收录或排除目录。X 授权网易云搜索本目录歌名与歌手，不含子目录。",
                ))
                .wrap()
                .fill_width()
                .role(Role::OnSurfaceVariant),
            );
            for folder in folders {
                let authorized = model.card.as_ref().is_some_and(|card| {
                    model
                        .library
                        .matches
                        .folders
                        .contains(&(card.volume.clone(), folder.clone()))
                });
                rows.push(
                    list_row(folder.display().to_string())
                        .detail(if authorized {
                            label("Matching allowed", "已授权匹配")
                        } else {
                            label("Private", "不联网")
                        })
                        .on_secondary(
                            Msg::FolderPermission(folder.clone()),
                            if authorized {
                                label("Revoke", "撤销授权")
                            } else {
                                label("Allow", "授权")
                            },
                        )
                        .trailing(Trailing::Value(
                            if crate::local::included(&folder, &model.library) {
                                label("Included", "已收录")
                            } else {
                                label("Excluded", "已排除")
                            }
                            .into(),
                        ))
                        .on_press(Msg::ToggleFolder(folder)),
                );
            }
        }
        SubPage::Groups(group, items) => {
            if items.is_empty() {
                rows.push(text(label("Empty", "暂无内容")));
            }
            for (name, count) in items.iter().skip(model.page).take(PAGE) {
                rows.push(
                    list_row(name)
                        .trailing(Trailing::Value(count.to_string()))
                        .on_adjust(Msg::Page)
                        .on_press(Msg::Filter(group.filter(name.clone())))
                        .on_secondary(
                            Msg::List(crate::lists::Command::PinFilter(group.filter(name.clone()))),
                            label("Pin / unpin", "固定 / 取消"),
                        ),
                );
            }
            if items.len() > PAGE {
                rows.push(text(label("← / → Page", "← / → 翻页")));
            }
        }
        SubPage::Collection(_, tracks) => {
            if model.settings.start == crate::local::StartPage::Queue
                && model.subpages.len() == 1
                && !model.queue.is_empty()
            {
                rows.push(
                    button(label("Resume last track", "继续上次播放")).on_press(Msg::Continue),
                );
            }
            if tracks.is_empty() {
                rows.push(text(label("Empty list", "暂无歌曲")));
            }
            if tracks.len() > PAGE {
                rows.push(
                    button(format!(
                        "{}   {} / {}",
                        label("← Page · Locate →", "← 翻页 · 定位当前 →"),
                        model.page / PAGE + 1,
                        tracks.len().div_ceil(PAGE)
                    ))
                    .on_adjust(Msg::Page)
                    .on_press(Msg::Page(0)),
                );
            }
            for (index, track) in tracks.iter().enumerate().skip(model.page).take(PAGE) {
                let current = model
                    .queue
                    .get(model.queue_index)
                    .is_some_and(|item| item.id == track.id);
                let liked = model
                    .library
                    .favorites
                    .iter()
                    .any(|item| item.id == track.id);
                let mut entry = track_row(track, index, current, liked, english)
                    .on_press(Msg::PlayTrackAt(index))
                    .on_secondary(
                        Msg::List(crate::lists::Command::Open(crate::lists::Panel::Actions(
                            index,
                        ))),
                        label("More", "插播 / 歌单"),
                    );
                if tracks.len() > PAGE {
                    entry = entry.on_adjust(Msg::Page);
                }
                if let Some(file) = &track.local {
                    let hidden = model.library.hidden.contains(&track.id);
                    entry = entry
                        .detail(format!(
                            "{} · {} · {}K · {}",
                            track.artists,
                            file.format(),
                            file.kbps,
                            file.path.display()
                        ))
                        .on_tertiary(
                            Msg::Hide(track.id),
                            if hidden {
                                label("Unhide", "恢复")
                            } else {
                                label("Hide", "隐藏")
                            },
                        );
                    if hidden {
                        entry = entry.role(Role::OnSurfaceVariant);
                    }
                }
                rows.push(entry);
            }
        }
        _ => {}
    }
    column(rows).gap(6.).scroll().fill()
}
