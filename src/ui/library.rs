use crate::cache::CoverManager;
use crate::ncm::models::format_play_count;
use crate::state::{Msg, UiModel};
use rayui::prelude::*;
use std::sync::Arc;

pub fn view(model: &UiModel, covers: &Arc<CoverManager>, english: bool) -> Element<Msg> {
    let mut col = column::<Msg>([]).gap(12.0).fill_width();
    let unpin = if english { "Unpin" } else { "取消固定" };
    for (destination, name) in &model.library.online_pins {
        col = col.child(
            list_row(name)
                .icon(Icon::Star)
                .on_press(destination.open())
                .on_secondary(
                    Msg::List(crate::lists::Command::PinOnline(*destination, name.clone())),
                    unpin,
                ),
        );
    }
    for (index, list) in model
        .library
        .lists
        .iter()
        .enumerate()
        .filter(|(_, list)| list.pinned)
    {
        col = col.child(
            list_row(&list.name)
                .icon(Icon::Star)
                .on_press(Msg::List(crate::lists::Command::Play(index)))
                .on_secondary(Msg::List(crate::lists::Command::Pin(index)), unpin),
        );
    }
    for pinned in &model.library.pins {
        col = col.child(
            list_row(pinned.title(english))
                .icon(Icon::Star)
                .on_press(Msg::Filter(pinned.clone()))
                .on_secondary(
                    Msg::List(crate::lists::Command::PinFilter(pinned.clone())),
                    unpin,
                ),
        );
    }

    // 1. Account / VIP Hero Card
    let hero = if let Some(prof) = &model.profile {
        let vip_badge = if prof.is_vip() {
            if prof.red_vip_level > 0 {
                format!("黑胶 VIP · Lv.{}", prof.red_vip_level)
            } else {
                "黑胶 VIP".to_string()
            }
        } else if english {
            "Free Member".to_string()
        } else {
            "普通用户".to_string()
        };

        let avatar = if let Some((path, _)) = covers.get_or_fetch(&prof.avatar_url) {
            image(ImageSource::File(path))
                .aspect(1.0)
                .radius(28.0)
                .width(Size::Fixed(56.0))
                .height(Size::Fixed(56.0))
        } else {
            icon(Icon::Person, 44.0).role(Role::Primary)
        };

        card(
            row([
                avatar,
                column([
                    row([
                        text(&prof.nickname).style(Type::Title),
                        chip(vip_badge, prof.is_vip()),
                    ])
                    .gap(10.0)
                    .align(Align::Center),
                    text(if english {
                        format!("Level {} · {} songs played", prof.level, prof.listen_songs)
                    } else {
                        format!("Lv.{} · 累计听歌 {} 首", prof.level, prof.listen_songs)
                    })
                    .role(Role::OnSurfaceVariant),
                ])
                .gap(4.0)
                .fill_width(),
                button(if english { "Sync" } else { "刷新" })
                    .icon(Icon::Restart)
                    .button_style(ButtonStyle::Tonal)
                    .on_press(Msg::RefreshProfile),
            ])
            .gap(14.0)
            .align(Align::Center)
            .fill_width(),
        )
        .fill_width()
    } else {
        card(
            row([
                icon(Icon::Person, 42.0).role(Role::Primary),
                column([
                    text(if english {
                        "Guest Mode (Anonymous Session)"
                    } else {
                        "游客模式（未登录网易云账号）"
                    })
                    .style(Type::Title),
                    text(if english {
                        "Sign in with NetEase Cloud Music QR code to unlock VIP lossless audio, Daily 30, and your playlists."
                    } else {
                        "用网易云音乐 App 扫码，同步红心歌单和音乐云盘。"
                    })
                    .role(Role::OnSurfaceVariant)
                    .wrap()
                    .fill_width(),
                ])
                .gap(4.0)
                .fill_width(),
                button(if english { "QR Login" } else { "扫码登录" })
                    .button_style(ButtonStyle::Filled)
                    .on_press(Msg::OpenQrLogin),
            ])
            .gap(14.0)
            .align(Align::Center)
            .fill_width(),
        )
        .fill_width()
    };
    col = col
        .child(
            list_row(if english {
                "Local music · TF2"
            } else {
                "本地音乐 · TF2"
            })
            .icon(Icon::Storage)
            .autofocus()
            .trailing(Trailing::Chevron)
            .on_press(Msg::OpenLocal),
        )
        .child(
            list_row(if english {
                "My playlists"
            } else {
                "本机歌单"
            })
            .icon(Icon::Grid)
            .on_press(Msg::List(crate::lists::Command::Open(
                crate::lists::Panel::Lists,
            ))),
        )
        .child(hero);

    // 2. Quick Access Grid
    let cache_mb = model.cache_bytes as f64 / (1024.0 * 1024.0);
    let quick = row([
        button(if english {
            "Liked Songs"
        } else {
            "我喜欢的音乐"
        })
        .icon(Icon::Star)
        .button_style(ButtonStyle::Filled)
        .fill_width()
        .on_press(Msg::OpenLikedPlaylist),
        button(if english {
            "Cloud Drive"
        } else {
            "音乐云盘"
        })
        .icon(Icon::Storage)
        .button_style(ButtonStyle::Tonal)
        .fill_width()
        .on_press(Msg::OpenCloudDrive),
        button(if english { "Recent" } else { "最近播放" })
            .icon(Icon::Clock)
            .button_style(ButtonStyle::Tonal)
            .fill_width()
            .on_press(Msg::OpenRecentPlays),
        button(if english {
            format!("Cache ({:.0}M)", cache_mb)
        } else {
            format!("离线缓存 ({:.0}M)", cache_mb)
        })
        .icon(Icon::Bag)
        .button_style(ButtonStyle::Outlined)
        .fill_width()
        .on_press(Msg::OpenOfflineCache),
    ])
    .gap(10.0)
    .fill_width();
    col = col.child(quick);
    if !model.recent_tracks.is_empty() {
        col = col.child(section(if english { "Recently played" } else { "最近听过" }));
        for track in model.recent_tracks.iter().take(3) {
            col = col.child(list_row(&track.name)
                .detail(&track.artists)
                .on_press_hint(Msg::PlayRecent(track.id), if english { "Play" } else { "播放" }));
        }
    } else {
        col = col.child(text(if english { "Recently played tracks will appear here." } else { "开始听歌后，可在这里快速续听。" }).role(Role::OnSurfaceVariant));
    }

    // 3. Created Playlists
    if !model.created_playlists.is_empty() {
        col = col.child(section(if english {
            "Created Playlists"
        } else {
            "我创建的歌单"
        }));
        for pl in &model.created_playlists {
            col = col.child(
                list_row(&pl.name)
                    .icon(Icon::Grid)
                    .detail(format!(
                        "{} {} · {}",
                        pl.track_count,
                        if english { "tracks" } else { "首" },
                        format_play_count(pl.play_count, english)
                    ))
                    .trailing(Trailing::Chevron)
                    .on_press(Msg::OpenPlaylist(pl.id)),
            );
        }
    }

    // 4. Subscribed Playlists
    if !model.subscribed_playlists.is_empty() {
        col = col.child(section(if english {
            "Subscribed Playlists"
        } else {
            "收藏的歌单"
        }));
        for pl in &model.subscribed_playlists {
            col = col.child(
                list_row(&pl.name)
                    .icon(Icon::Star)
                    .detail(format!(
                        "{} · {} {}",
                        pl.creator,
                        pl.track_count,
                        if english { "tracks" } else { "首" }
                    ))
                    .trailing(Trailing::Chevron)
                    .on_press(Msg::OpenPlaylist(pl.id)),
            );
        }
    }

    col.padding(Insets {
        top: 4.0,
        right: 4.0,
        bottom: 16.0,
        left: 4.0,
    })
    .scroll()
    .fill()
    .key("library_scroll")
}
