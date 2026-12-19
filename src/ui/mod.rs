pub mod discover;
pub mod library;
mod local;
pub(crate) mod lyrics;
pub mod playing;
pub mod search;
pub mod settings;

use crate::audio::spectrum::SpectrumAnalyzer;
use crate::audio::PlaybackStatus;
use crate::cache::CoverManager;
use crate::ncm::models::{format_duration, AudioQuality, Track};
use crate::pinyin::{Dictionary, CANDIDATE_PAGE_SIZE};
use crate::state::{MainTab, Msg, Overlay, SubPage, UiModel};
use crate::store::ThemeKind;
use rayui::ffi::Color;
use rayui::keyboard::Key;
use rayui::prelude::*;
use std::sync::Arc;

#[allow(clippy::too_many_arguments)]
pub fn view(
    model: &UiModel,
    covers: &Arc<CoverManager>,
    dict: Option<&Dictionary>,
    audio_status: PlaybackStatus,
    pos_secs: f64,
    dur_secs: f64,
    spectrum: &SpectrumAnalyzer,
    cover_accent: Option<Color>,
    now: f64,
) -> Element<Msg> {
    let english = model.settings.lang.is_english();
    if matches!(model.subpages.last(), Some(SubPage::Lyrics)) {
        return crate::matching::fullscreen(model, pos_secs, english);
    }
    let app_title = if let Some(sub) = model.subpages.last() {
        sub.title(english)
    } else if model.private {
        if english {
            "CloudWave · Private"
        } else {
            "云音 · 私密会话"
        }
        .to_string()
    } else if english {
        "CloudWave".to_string()
    } else {
        "云音 · CloudWave".to_string()
    };

    let body = if let Some(sub) = model.subpages.last() {
        view_subpage(model, sub, covers, english)
    } else {
        match model.tab {
            MainTab::Discover => discover::view(model, covers, english),
            MainTab::Search => search::view(model, covers, english),
            MainTab::Library => library::view(model, covers, english),
            MainTab::Playing => playing::view(
                model,
                covers,
                audio_status,
                pos_secs,
                dur_secs,
                spectrum,
                cover_accent,
                english,
            ),
            MainTab::Settings => settings::view(model, english),
        }
    };

    let show_mini = model.subpages.is_empty()
        && model.tab != MainTab::Playing
        && model.queue.get(model.queue_index).is_some();

    let mut page_body = column([body.fill()]).gap(8.0).fill();
    if show_mini {
        page_body = page_body.child(mini_player_bar(
            model,
            covers,
            audio_status,
            pos_secs,
            dur_secs,
            spectrum,
            english,
        ));
    }
    let page_body = page_body.on_menu(
        Msg::OpenMenu,
        if english { "Menu" } else { "快捷菜单" },
    );

    let mut p = page(app_title).brand().body(page_body).key(
        model
            .subpages
            .last()
            .map(|s| s.title(english))
            .unwrap_or_else(|| format!("tab_{:?}", model.tab)),
    );

    if model.subpages.is_empty() {
        let tab_labels: Vec<String> = MainTab::ALL
            .iter()
            .map(|t| t.label(english).to_string())
            .collect();
        p = p.tabs(tab_labels, model.tab as usize, Msg::SelectTab);
        if model.tab == MainTab::Playing {
            p = p.on_back_hint(Msg::BackFromPlaying, if english { "Back" } else { "返回" });
        }
    } else {
        p = p.on_back_hint(
            Msg::PopSubPage,
            if english { "Back" } else { "返回" },
        );
    }

    if let Some(overlay) = build_overlay(model, dict, english) {
        p = p.overlay(Some(overlay));
    }

    if let Some((msg, until)) = &model.toast_msg {
        if *until > now && model.overlay.is_none() {
            p = p.overlay(Some(toast(msg, "main_toast")));
        }
    }

    if let Some(loading) = &model.loading_msg {
        p = p.overlay(Some(
            column([
                spacer().fill_height(),
                row([
                    spacer().fill_width(),
                    surface([row([spinner(), text(loading).style(Type::BodyStrong)])
                        .gap(12.0)
                        .center()])
                    .padding(Insets::xy(20.0, 14.0))
                    .radius(18.0)
                    .elevation(2),
                    spacer().fill_width(),
                ]),
                spacer().height(Size::Fixed(72.0)),
            ])
            .modal()
            .fill(),
        ));
    }

    p.into()
}

pub fn track_row(
    track: &Track,
    index: usize,
    is_current: bool,
    is_liked: bool,
    english: bool,
) -> Element<Msg> {
    let prefix = if is_current {
        "▶ ".to_string()
    } else {
        format!("{:02} · ", index + 1)
    };
    let mut tags = Vec::new();
    if track.is_vip() {
        tags.push("VIP");
    }
    if track.is_cloud {
        tags.push(if english { "CLOUD" } else { "云盘" });
    }
    if let Some(file) = track.local.as_deref() {
        tags.push(if file.cue.is_some() { "CUE" } else { "TF2" });
    }
    if is_liked {
        tags.push("♥");
    }
    let detail = if tags.is_empty() {
        format!("{} · {}", track.artists, track.album)
    } else {
        format!("[{}] {} · {}", tags.join(" "), track.artists, track.album)
    };

    let mut row_el = list_row(format!("{prefix}{}", track.name))
        .detail(detail)
        .trailing(Trailing::Value(format_duration(track.duration_secs())));
    if track
        .name
        .chars()
        .map(|letter| if letter.is_ascii() { 1 } else { 2 })
        .sum::<usize>()
        > 24
    {
        let title = format!("{prefix}{}", track.name);
        let subtitle = format!(
            "{} · {} · {}",
            track.artists,
            track.album,
            format_duration(track.duration_secs())
        );
        row_el = custom(move |painter, rect, state| {
            let colors = painter.colors();
            let mut clip = rect;
            clip.x += 12.;
            clip.w = (clip.w - 24.).max(1.);
            if state.focused {
                painter.rect(rect.x, rect.y, rect.w, rect.h, 12., colors.surface_variant);
            }
            painter.push_clip(clip);
            let width = painter.measure(&title, 22., Weight::Bold);
            let limit = (width - clip.w).max(0.);
            let phase = (painter.time as f32 * 42.) % (limit * 2. + 120.);
            let shift = if state.focused {
                (phase.min(limit * 2. + 120. - phase) - 30.).clamp(0., limit)
            } else {
                0.
            };
            painter.text_mid(
                &title,
                clip.x - shift,
                rect.y + rect.h * 0.32,
                22.,
                Weight::Bold,
                if is_current || state.focused {
                    colors.primary_bright
                } else {
                    colors.on_surface
                },
            );
            painter.text_mid(
                &subtitle,
                clip.x,
                rect.y + rect.h * 0.73,
                18.,
                Weight::Regular,
                colors.on_surface_variant,
            );
            painter.pop_clip();
        })
        .fill_width()
        .height(Size::Fixed(82.));
    }
    if is_current {
        row_el = row_el.role(Role::Primary);
    }
    row_el
}

fn view_subpage(
    model: &UiModel,
    sub: &SubPage,
    covers: &Arc<CoverManager>,
    english: bool,
) -> Element<Msg> {
    if matches!(sub, SubPage::Metadata) {
        return crate::matching::view(model, english);
    }
    if matches!(sub, SubPage::Sound) {
        return crate::transport::view(model, english);
    }
    if matches!(sub, SubPage::Data) {
        return crate::personal::view(model, english);
    }
    if let SubPage::Lists(panel) = sub {
        return crate::lists::view(model, panel, english);
    }
    if matches!(
        sub,
        SubPage::Local | SubPage::Folders | SubPage::Collection(..) | SubPage::Groups(..)
    ) {
        return local::view(model, sub, english);
    }
    if let SubPage::OfflineCache = sub {
        let mut col = column::<Msg>([]).gap(8.0).fill();
        col = col.child(
            row([
                button(if english {
                    "Play All Cached"
                } else {
                    "全部播放"
                })
                .icon(Icon::Bolt)
                .autofocus()
                .disabled(model.offline_tracks.is_empty())
                .on_press(Msg::PlayTrackAt(0)),
                button(match (model.by_size, english) {
                    (true, true) => "Size",
                    (true, false) => "按大小",
                    (false, true) => "Recent",
                    (false, false) => "按最近",
                })
                .on_press(Msg::CacheSort),
                button(match (model.only_available, english) {
                    (true, true) => "Valid",
                    (true, false) => "有效",
                    (false, true) => "All",
                    (false, false) => "全部",
                })
                .on_press(Msg::OnlyAvailable),
                button(if english {
                    "Clear Cache"
                } else {
                    "清空缓存"
                })
                .button_style(ButtonStyle::Danger)
                .disabled(model.offline_tracks.is_empty())
                .on_press(Msg::ClearCache),
            ])
            .gap(10.0),
        );
        let cur_id = model.queue.get(model.queue_index).map(|t| t.id);
        let rows: Vec<Element<Msg>> = model
            .offline_tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                track_row(
                    t,
                    i,
                    cur_id == Some(t.id),
                    model.liked_ids.contains(&t.id),
                    english,
                )
                .trailing(Trailing::Value({
                    let (bytes, expiry) =
                        model.cache_summary.get(&t.id).copied().unwrap_or_default();
                    let left = expiry.saturating_sub(crate::cache::now_secs());
                    let status = if left > 0 {
                        format!("{}h {}m", left / 3600, left % 3600 / 60)
                    } else if english {
                        "Verify online".into()
                    } else {
                        "需联网确认".into()
                    };
                    format!("{:.1} MB · {status}", bytes as f64 / 1048576.)
                }))
                .on_secondary(
                    Msg::Clean(t.id, false),
                    if english { "Audio" } else { "清音频" },
                )
                .on_tertiary(
                    Msg::Clean(t.id, true),
                    if english { "Cover" } else { "清封面" },
                )
                .key(("cache", t.id))
                .on_press_hint(Msg::PlayTrackAt(i), if english { "Play" } else { "播放" })
            })
            .collect();
        if rows.is_empty() {
            col = col.child(
                text(if english {
                    "Completed, eligible tracks appear here. Some need a connection."
                } else {
                    "符合条件的歌曲缓存完成后会出现在这里。仅标有「可离线播放」的曲目支持限时离线。"
                })
                .role(Role::OnSurfaceVariant),
            );
        } else {
            col = col.child(column(rows).gap(6.0).scroll().fill().key("offline_scroll"));
        }
        return col;
    }

    let tracks = sub.tracks().unwrap_or(&[]);
    let cover_url = match sub {
        SubPage::Playlist(d) => Some(d.summary.cover_url.as_str()),
        SubPage::Album(a, _) => Some(a.cover_url.as_str()),
        SubPage::Artist(a, _) => Some(a.cover_url.as_str()),
        _ => tracks.first().map(|t| t.cover_url.as_str()),
    };

    let cover_box = if let Some(Some((path, _))) = cover_url.map(|u| covers.get_or_fetch(u)) {
        image(ImageSource::File(path))
            .aspect(1.0)
            .radius(14.0)
            .width(Size::Fixed(84.0))
            .height(Size::Fixed(84.0))
    } else {
        surface([icon(Icon::Grid, 32.0).role(Role::Primary)])
            .center()
            .radius(14.0)
            .width(Size::Fixed(84.0))
            .height(Size::Fixed(84.0))
    };

    let subtitle = match sub {
        SubPage::Playlist(detail) if !detail.remaining.is_empty() => {
            let total = detail.tracks.len() + detail.remaining.len();
            if english {
                format!("Loaded {} of {total}", tracks.len())
            } else {
                format!("已加载 {} / {total} 首", tracks.len())
            }
        }
        SubPage::Playlist(d) if !d.description.is_empty() => {
            d.description.lines().next().unwrap_or_default().to_owned()
        }
        SubPage::Album(a, _) => a.artist.clone(),
        _ => {
            if english {
                format!("{} tracks", tracks.len())
            } else {
                format!("共 {} 首曲目", tracks.len())
            }
        }
    };

    let mut play_all = button(
        if matches!(sub, SubPage::Playlist(detail) if !detail.remaining.is_empty()) {
            if english {
                "Play loaded"
            } else {
                "播放已加载"
            }
        } else if english {
            "Play All"
        } else {
            "播放全部"
        },
    )
    .icon(Icon::Bolt)
    .autofocus()
    .disabled(tracks.is_empty())
    .on_press(Msg::PlayTrackAt(0));
    if let Some(destination) = crate::lists::Destination::of(sub) {
        let pinned = model
            .library
            .online_pins
            .iter()
            .any(|(item, _)| *item == destination);
        play_all = play_all.on_secondary(
            Msg::List(crate::lists::Command::PinOnline(
                destination,
                sub.title(english),
            )),
            match (pinned, english) {
                (true, true) => "Unpin",
                (true, false) => "取消固定",
                (false, true) => "Pin",
                (false, false) => "固定",
            },
        );
    }
    let header = card(
        row([
            cover_box,
            column([
                text(sub.title(english)).style(Type::Title),
                text(subtitle)
                    .style(Type::Caption)
                    .role(Role::OnSurfaceVariant)
                    .fill_width(),
                row([
                    play_all,
                    button(if english { "Back" } else { "返回" })
                        .button_style(ButtonStyle::Tonal)
                        .on_press(Msg::PopSubPage),
                ])
                .gap(8.0),
            ])
            .gap(6.0)
            .fill_width(),
        ])
        .gap(14.0)
        .align(Align::Center)
        .fill_width(),
    )
    .fill_width();

    let cur_id = model.queue.get(model.queue_index).map(|t| t.id);
    let mut rows = Vec::with_capacity(tracks.len());
    if matches!(sub, SubPage::RecentPlays(_)) && !model.queue.is_empty() {
        rows.push(
            button(if english {
                "Continue"
            } else {
                "继续上次播放"
            })
            .on_press(Msg::Continue),
        );
    }
    for (i, t) in tracks.iter().enumerate() {
        rows.push(
            track_row(
                t,
                i,
                cur_id == Some(t.id),
                model.liked_ids.contains(&t.id),
                english,
            )
            .on_press_hint(Msg::PlayTrackAt(i), if english { "Play" } else { "播放" })
            .on_tertiary(
                Msg::List(crate::lists::Command::Open(crate::lists::Panel::Actions(i))),
                if english { "More" } else { "插播 / 歌单" },
            )
            .on_secondary(
                Msg::ToggleLikeTrack(t.id),
                if english { "Like" } else { "红心" },
            ),
        );
    }

    if let SubPage::Playlist(detail) = sub {
        if !detail.remaining.is_empty() {
            rows.push(button(if english {
                format!("Load more · {} left", detail.remaining.len())
            } else {
                format!("加载更多 · 还剩 {} 首", detail.remaining.len())
            }).fill_width().on_press(Msg::MoreTracks));
        }
    }
    column([
        header,
        column(rows).gap(6.0).scroll().fill().key("subpage_scroll"),
    ])
    .gap(10.0)
    .fill()
}

fn mini_player_bar(
    model: &UiModel,
    covers: &Arc<CoverManager>,
    audio_status: PlaybackStatus,
    pos_secs: f64,
    dur_secs: f64,
    spectrum: &SpectrumAnalyzer,
    english: bool,
) -> Element<Msg> {
    let Some(track) = model.queue.get(model.queue_index) else {
        return spacer();
    };
    let dur = if dur_secs > 0.5 {
        dur_secs
    } else {
        track.duration_secs()
    };
    let ratio = if dur > 0.1 {
        (pos_secs / dur).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let thumb = if let Some(path) = model
        .file_cover
        .clone()
        .or_else(|| covers.get_or_fetch(&track.cover_url).map(|pair| pair.0))
    {
        image(ImageSource::File(path))
            .aspect(1.0)
            .radius(10.0)
            .width(Size::Fixed(42.0))
            .height(Size::Fixed(42.0))
    } else {
        surface([icon(Icon::Speaker, 20.0).role(Role::Primary)])
            .center()
            .radius(10.0)
            .width(Size::Fixed(42.0))
            .height(Size::Fixed(42.0))
    };

    let b = [
        spectrum.bands[1],
        spectrum.bands[4],
        spectrum.bands[8],
        spectrum.bands[13],
        spectrum.bands[18],
    ];
    let micro_eq = custom(move |p, rect, _| {
        let pri = p.colors().primary;
        let bw = 4.0;
        let gap = 3.0;
        for (i, &v) in b.iter().enumerate() {
            let h = (v * (rect.h - 6.0)).max(4.0);
            let x = rect.x + i as f32 * (bw + gap);
            p.rect(x, rect.y + rect.h - h - 2.0, bw, h, 2.0, pri);
        }
    })
    .width(Size::Fixed(34.0))
    .height(Size::Fixed(28.0));

    let play_txt = if audio_status == PlaybackStatus::Playing {
        if english { "Pause" } else { "暂停" }
    } else if english {
        "Play"
    } else {
        "播放"
    };

    let bar = surface([
        progress(ratio).height(Size::Fixed(3.0)),
        row([
            thumb,
            column([
                text(&track.name).style(Type::BodyStrong),
                text(format!("{} · {}", track.artists, model.stream_badge))
                    .style(Type::Caption)
                    .role(Role::OnSurfaceVariant),
            ])
            .gap(2.0)
            .fill_width(),
            micro_eq,
            button(play_txt)
                .button_style(ButtonStyle::Tonal)
                .on_press(Msg::TogglePlayPause),
            button(if english { "Stage" } else { "舞台" })
                .button_style(ButtonStyle::Filled)
                .on_press(Msg::JumpToPlaying),
        ])
        .gap(10.0)
        .align(Align::Center)
        .fill_width(),
    ])
    .role(Role::SurfaceVariant)
    .border()
    .gap(6.0)
    .padding(Insets::xy(12.0, 8.0))
    .radius(16.0)
    .fill_width();

    bar
}

fn build_overlay(
    model: &UiModel,
    dict: Option<&Dictionary>,
    english: bool,
) -> Option<Element<Msg>> {
    match model.overlay.as_ref()? {
        Overlay::AirPlay(list) => Some(airplay_picker(list, model, english)),
        Overlay::Connecting(cast) => Some(
            dialog("AirPlay", format!("{} {}…", if english { "Connecting to" } else { "正在连接" }, cast.name))
                .action(if english { "Cancel" } else { "取消" }, Msg::CloseOverlay)
                .on_back(Msg::CloseOverlay)
                .into(),
        ),
        Overlay::History => Some(
            dialog(
                if english {
                    "Clear local listening data?"
                } else {
                    "清空本机记录？"
                },
                if english {
                    "Includes recent plays, searches and statistics."
                } else {
                    "包含最近播放、搜索历史与周报。"
                },
            )
            .action(if english { "Cancel" } else { "取消" }, Msg::CloseOverlay)
            .action(
                if english { "Clear" } else { "清空" },
                Msg::Data(crate::personal::Data::Clear),
            )
            .on_back(Msg::CloseOverlay)
            .into(),
        ),
        Overlay::Clean(_, art, size) => Some(
            dialog(
                match (art, english) {
                    (true, true) => "Remove this cover?",
                    (false, true) => "Remove cached audio?",
                    (true, false) => "移除此曲封面？",
                    (false, false) => "移除本曲缓存音频？",
                },
                format!(
                    "{} {:.1} KiB",
                    if english { "Reclaim" } else { "可释放" },
                    *size as f64 / 1024.
                ),
            )
            .action(if english { "Cancel" } else { "取消" }, Msg::CloseOverlay)
            .action(
                if english { "Remove" } else { "确认清理" },
                Msg::ConfirmClean,
            )
            .on_back(Msg::CloseOverlay)
            .into(),
        ),
        Overlay::ClearCache => {
            let size = model.cache_bytes as f64 / 1048576.0;
            let count = model.offline_tracks.len();
            let description = if english {
                format!("Remove {count} tracks ({size:.1} MB) from this device? Current playback will continue.")
            } else {
                format!("将移除本机缓存的 {count} 首歌曲，共 {size:.1} MB。当前播放不受影响。")
            };
            Some(dialog(if english { "Clear audio cache?" } else { "清空音频缓存？" }, description)
                .action(if english { "Cancel" } else { "取消" }, Msg::CloseOverlay)
                .action(if english { "Clear" } else { "确认清空" }, Msg::ConfirmClear)
                .on_back(Msg::CloseOverlay).into())
        }
        Overlay::Logout => Some(dialog(
            if english { "Sign out?" } else { "退出登录？" },
            if english { "Keep your history and cache for this account, or remove them from this device." }
            else { "可为当前账号保留记录与缓存，或从本机清除。其他账号不能使用这些记录。" })
            .action(if english { "Cancel" } else { "取消" }, Msg::CloseOverlay)
            .action(if english { "Keep" } else { "保留并退出" }, Msg::ConfirmLogout(false))
            .action(if english { "Remove" } else { "清除并退出" }, Msg::ConfirmLogout(true))
            .on_back(Msg::CloseOverlay).into()),
        Overlay::QrLogin {
            png_path,
            status_text,
            ..
        } => {
            let qr_img = image(ImageSource::File(png_path.clone()))
                .aspect(1.0)
                .radius(14.0)
                .width(Size::Fixed(210.0))
                .height(Size::Fixed(210.0));
            let content = column([
                row([spacer().fill_width(), qr_img, spacer().fill_width()]),
                text(status_text)
                    .style(Type::BodyStrong)
                    .role(Role::Primary)
                    .wrap()
                    .text_align(Align::Center)
                    .fill_width(),
            ])
            .gap(12.0)
            .fill_width();

            Some(
                dialog(
                    if english {
                        "NetEase VIP QR Login"
                    } else {
                        "网易云音乐扫码登录"
                    },
                    if english {
                        "Scan with the NetEase Cloud Music mobile app."
                    } else {
                        "打开手机端「网易云音乐」App 扫一扫上方二维码，支持黑胶 VIP 同步。"
                    },
                )
                .content(content)
                .action(
                    if english { "Refresh QR" } else { "刷新二维码" },
                    Msg::RefreshQrLogin,
                )
                .action(
                    if english { "Close" } else { "关闭" },
                    Msg::CloseOverlay,
                )
                .on_back(Msg::CloseOverlay)
                .into(),
            )
        }
        Overlay::Companion {
            url,
            png_path,
            status_text,
        } => {
            let qr_img = image(ImageSource::File(png_path.clone()))
                .aspect(1.0)
                .radius(14.0)
                .width(Size::Fixed(190.0))
                .height(Size::Fixed(190.0));
            let content = column([
                row([spacer().fill_width(), qr_img, spacer().fill_width()]),
                text(url)
                    .style(Type::BodyStrong)
                    .role(Role::Primary)
                    .text_align(Align::Center)
                    .fill_width(),
                text(status_text)
                    .style(Type::Caption)
                    .role(Role::OnSurfaceVariant)
                    .wrap()
                    .text_align(Align::Center)
                    .fill_width(),
            ])
            .gap(10.0)
            .fill_width();

            Some(
                dialog(
                    if english {
                        "Phone Companion"
                    } else {
                        "局域网手机助手"
                    },
                    if english {
                        "Use a trusted Wi-Fi network. Scan to send one search query."
                    } else {
                        "请连接同一可信 Wi-Fi，扫码发送一次搜索词。"
                    },
                )
                .content(content)
                .action(if english { "Close" } else { "关闭" }, Msg::CloseOverlay)
                .on_back(Msg::CloseOverlay)
                .into(),
            )
        }
        Overlay::PlayerMenu => {
            let mut m = menu(if english {
                "CloudWave Menu"
            } else {
                "云音快捷菜单"
            })
            .item(
                Icon::Grid,
                if english {
                    "Lyrics & artwork"
                } else {
                    "歌词与封面"
                },
                Msg::Metadata,
            )
            .item(
                Icon::Speaker,
                if english {
                    "Playback & sound"
                } else {
                    "播放与音效"
                },
                Msg::OpenSound,
            )
            .item(
                Icon::Bolt,
                if english {
                    "Personal FM"
                } else {
                    "开启私人漫游"
                },
                Msg::OpenPersonalFm,
            )
            .item(
                Icon::Star,
                if english {
                    "Daily 30"
                } else {
                    "每日推荐歌曲"
                },
                Msg::OpenDailySongs,
            )
            .item(
                Icon::Speaker,
                if english {
                    "Audio Quality"
                } else {
                    "切换播放音质"
                },
                Msg::OpenQualityPicker,
            )
            .item(
                Icon::Sun,
                if english {
                    "Switch Theme"
                } else {
                    "切换界面主题"
                },
                Msg::OpenThemePicker,
            )
            .item(
                Icon::Clock,
                if english {
                    "Sleep Timer"
                } else {
                    "定时关闭"
                },
                Msg::OpenSleepPicker,
            )
            .item(
                Icon::Person,
                if english {
                    "QR Login"
                } else {
                    "扫码登录账号"
                },
                Msg::OpenQrLogin,
            )
            .item(
                Icon::Network,
                if english {
                    "Phone Companion"
                } else {
                    "局域网手机助手"
                },
                Msg::OpenCompanion,
            )
            .on_back(Msg::CloseOverlay);
            m = m.item(
                Icon::Restart,
                if english {
                    "Refresh Discover"
                } else {
                    "刷新发现页"
                },
                Msg::RefreshDiscover,
            );
            if model.queue.get(model.queue_index).is_some() {
                m = m.item(
                    Icon::ChevronRight,
                    if english {
                        "Go to Now Playing"
                    } else {
                        "进入播放舞台"
                    },
                    Msg::JumpToPlaying,
                );
            }
            Some(m.into())
        }
        Overlay::QualityPicker => {
            let selected = if model.tab == MainTab::Playing {
                model.preferred_quality()
            } else {
                model.settings.quality
            };
            let labels: Vec<String> = AudioQuality::ALL
                .iter()
                .map(|q| q.label(english).to_string())
                .collect();
            let cur = AudioQuality::ALL
                .iter()
                .position(|&q| q == selected)
                .unwrap_or(1);
            Some(
                picker(
                    match (model.tab == MainTab::Playing, english) {
                        (true, true) => "Playback quality",
                        (true, false) => "切换当前音质",
                        (false, true) => "Default for next track",
                        (false, false) => "默认音质 · 下一首生效",
                    },
                    labels,
                    cur,
                    |i| Msg::SetQuality(AudioQuality::ALL[i]),
                )
                .on_back(Msg::CloseOverlay)
                .into(),
            )
        }
        Overlay::ThemePicker => {
            let labels: Vec<String> = ThemeKind::ALL
                .iter()
                .map(|t| t.label(english).to_string())
                .collect();
            let cur = ThemeKind::ALL
                .iter()
                .position(|&t| t == model.settings.theme)
                .unwrap_or(0);
            Some(
                picker(
                    if english { "Select Theme" } else { "选择界面主题" },
                    labels,
                    cur,
                    |i| Msg::SetTheme(ThemeKind::ALL[i]),
                )
                .on_back(Msg::CloseOverlay)
                .into(),
            )
        }
        Overlay::SleepPicker => {
            let options = [None, Some(15), Some(30), Some(60)];
            let mut labels: Vec<String> = options
                .iter()
                .map(|m| match m {
                    None => if english { "Off" } else { "关闭" }.into(),
                    Some(n) => {
                        if english {
                            format!("{n} minutes")
                        } else {
                            format!("{n} 分钟后停止")
                        }
                    }
                })
                .collect();
            labels.push(
                if english {
                    "After this track"
                } else {
                    "播完这首再停"
                }
                .into(),
            );
            if model.transport.album && model.play_mode != crate::ncm::models::PlayMode::Shuffle {
                labels.push(
                    if english {
                        "After this album"
                    } else {
                        "播完这张专辑再停"
                    }
                    .into(),
                );
            }
            let cur = options
                .iter()
                .position(|&m| m == model.sleep_minutes_selected)
                .unwrap_or(0);
            let cur = if model.transport.stop > 0 {
                (3 + model.transport.stop as usize).min(labels.len() - 1)
            } else {
                cur
            };
            Some(
                picker(
                    if english {
                        "Sleep Timer"
                    } else {
                        "定时关闭"
                    },
                    labels,
                    cur,
                    move |index| {
                        if index < options.len() {
                            Msg::SetSleepMinutes(options[index])
                        } else {
                            Msg::StopAfter((index - 3) as u8)
                        }
                    },
                )
                .on_back(Msg::CloseOverlay)
                .into(),
            )
        }
        Overlay::SearchKeyboard => {
            let ed = model.search_editor.as_ref()?;
            Some(build_search_keyboard(ed, dict, english))
        }
    }
}

fn airplay_picker(list: &crate::airplay::Discovery, model: &UiModel, english: bool) -> Element<Msg> {
    let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
    let mut rows = Vec::new();
    if let Some(cast) = &model.airplay {
        rows.push(
            list_row(label("Switch to this device", "切回本机播放"))
                .icon(Icon::Speaker)
                .trailing(Trailing::Value(cast.name.clone()))
                .on_press(Msg::PlayHere)
                .autofocus(),
        );
    }
    for device in list.devices() {
        if model.airplay.as_ref().is_some_and(|cast| cast.address == device.address) {
            continue;
        }
        let detail = if device.supported {
            device.address.ip().to_string()
        } else {
            label("Requires pairing / unsupported", "需配对或不兼容").into()
        };
        let mut item = list_row(&device.name)
            .icon(Icon::Wifi)
            .key(("receiver", device.address))
            .trailing(Trailing::Value(detail))
            .disabled(!device.supported)
            .on_press(Msg::Cast(device.address));
        if rows.is_empty() {
            item = item.autofocus();
        }
        rows.push(item);
    }
    let status = if list.failed {
        label("Cannot start discovery. Check Wi-Fi.", "搜索失败，请检查 Wi-Fi 连接")
    } else if list.searching() {
        label("Searching this network for speakers…", "正在搜索同一局域网内的音频设备…")
    } else if rows.is_empty() {
        label("No devices found. Check AirPlay and Wi-Fi.", "未发现设备，请确认已开启 AirPlay 并连接同一 Wi-Fi")
    } else {
        label("Choose audio output", "选择声音输出设备")
    };
    let empty = rows.is_empty();
    let mut refresh = list_row(label("Search again", "重新搜索"))
        .icon(Icon::Restart)
        .on_press(Msg::OpenAirPlay);
    if empty {
        refresh = refresh.autofocus();
    }
    rows.push(refresh);
    dialog(label("AirPlay", "AirPlay 隔空投送"), status)
        .content(column(rows).fill_width())
        .on_back(Msg::CloseOverlay)
        .into()
}

fn build_search_keyboard(
    ed: &crate::pinyin::SearchEditor,
    dict: Option<&Dictionary>,
    english: bool,
) -> Element<Msg> {
    let candidates = ed.candidates(dict);
    let total_cands = candidates.len();
    let max_page = total_cands.saturating_sub(1) / CANDIDATE_PAGE_SIZE;
    let page = ed.page.min(max_page);
    let page_chars: Vec<char> = candidates
        .iter()
        .skip(page * CANDIDATE_PAGE_SIZE)
        .take(CANDIDATE_PAGE_SIZE)
        .copied()
        .collect();

    let preview_text = if ed.syllable.is_empty() {
        ed.keys.text.clone()
    } else {
        format!("{}[{}]", ed.keys.text, ed.syllable)
    };
    let placeholder = if english {
        "Type song, artist, or playlist..."
    } else {
        "输入歌名、歌手或歌单关键词..."
    };

    let del_hint = if english { "Delete" } else { "退格" };

    let mode_btn = button(if ed.chinese {
        if english { "Pinyin" } else { "拼音" }
    } else {
        "ABC"
    })
    .button_style(if ed.chinese {
        ButtonStyle::Filled
    } else {
        ButtonStyle::Tonal
    })
    .key("kb_mode")
    .on_press(Msg::ToggleChineseIme)
    .on_secondary(Msg::SearchKey(KeyboardMsg::Key(Key::Backspace)), del_hint);

    let clear_btn = button(if english { "Clear" } else { "清空" })
        .button_style(ButtonStyle::Outlined)
        .disabled(ed.keys.text.is_empty() && ed.syllable.is_empty())
        .key("kb_clear")
        .on_press(Msg::ClearSearchInput)
        .on_secondary(Msg::SearchKey(KeyboardMsg::Key(Key::Backspace)), del_hint);

    let phone_btn = button(if english { "Phone" } else { "手机" })
        .icon(Icon::Network)
        .button_style(ButtonStyle::Tonal)
        .key("kb_phone")
        .on_press(Msg::OpenCompanion)
        .on_secondary(Msg::SearchKey(KeyboardMsg::Key(Key::Backspace)), del_hint);

    let top_preview = row([
        field(preview_text, placeholder).fill_width(),
        text(if total_cands > CANDIDATE_PAGE_SIZE {
            format!("{}/{}", page + 1, max_page + 1)
        } else { String::new() }).style(Type::BodyStrong).role(Role::OnSurface),
        mode_btn,
        clear_btn,
        phone_btn,
    ])
    .gap(8.0)
    .align(Align::Center)
    .fill_width();

    let cand_bar: Element<Msg> = if ed.chinese {
        let mut cand_row = row::<Msg>([]).gap(6.0).align(Align::Center).fill_width();
        if ed.syllable.is_empty() {
            cand_row = cand_row.child(
                text(if english {
                    "Type Pinyin letters below, then move Up to pick characters (Y: English)"
                } else {
                    "输入下方字母拼写音节，方向键「上」选字（按 Y 切换英文）"
                })
                .style(Type::Caption)
                .role(Role::OnSurfaceVariant)
                .fill_width(),
            );
        } else {
            cand_row = cand_row.child(
                button(&ed.syllable)
                    .button_style(ButtonStyle::Outlined)
                    .key("kb_raw")
                    .on_press_hint(
                        Msg::CommitRawSyllable,
                        if english { "Insert letters" } else { "输入字母" },
                    )
                    .on_secondary(Msg::SearchKey(KeyboardMsg::Key(Key::Backspace)), del_hint),
            );
            for (idx, ch) in page_chars.into_iter().enumerate() {
                cand_row = cand_row.child(
                    button(ch.to_string())
                        .button_style(ButtonStyle::Tonal)
                        .key(("kb_cand", idx))
                        .on_press_hint(
                            Msg::CommitPinyin(ch),
                            if english { "Pick" } else { "选字" },
                        )
                        .on_secondary(Msg::SearchKey(KeyboardMsg::Key(Key::Backspace)), del_hint),
                );
            }
        }
        surface([cand_row])
            .role(Role::SurfaceVariant)
            .padding(Insets::xy(10.0, 6.0))
            .radius(12.0)
            .fill_width()
    } else {
        surface([row([text(if english {
            "English Mode · Shift: CAPS · #+=: Symbols · Y: Switch to Pinyin"
        } else {
            "英文输入模式 · Shift 切换大小写 · #+= 符号 · 按 Y 切换拼音"
        })
        .style(Type::Caption)
        .role(Role::OnSurfaceVariant)
        .fill_width()])
        .align(Align::Center)
        .fill_width()])
        .role(Role::SurfaceVariant)
        .padding(Insets::xy(12.0, 8.0))
        .radius(12.0)
        .fill_width()
    };

    let has_cands = !candidates.is_empty();
    let key_rows: Vec<Element<Msg>> = ed
        .keys
        .rows()
        .into_iter()
        .enumerate()
        .map(|(r_idx, keys_row)| {
            let cells: Vec<Element<Msg>> = keys_row
                .into_iter()
                .enumerate()
                .map(|(c_idx, k)| {
                    let label = match k {
                        Key::Char(ch) => ch.to_string(),
                        Key::Shift => {
                            if ed.keys.symbols {
                                "ABC".to_string()
                            } else if ed.chinese {
                                if english { "EN" } else { "转英文" }.to_string()
                            } else if ed.keys.shift {
                                if english { "abc" } else { "小写" }.to_string()
                            } else if english {
                                "ABC".to_string()
                            } else {
                                "大写".to_string()
                            }
                        }
                        Key::Symbols => {
                            if ed.keys.symbols {
                                "ABC".to_string()
                            } else {
                                "#+=".to_string()
                            }
                        }
                        Key::Space => {
                            if ed.chinese && !ed.syllable.is_empty() && has_cands {
                                if english { "Pick 1st" } else { "选首字" }.to_string()
                            } else if english {
                                "Space".to_string()
                            } else {
                                "空格".to_string()
                            }
                        }
                        Key::Backspace => {
                            if english { "Del" } else { "退格" }.to_string()
                        }
                        Key::Done => {
                            if english { "Search" } else { "搜索" }.to_string()
                        }
                    };
                    let bstyle = if k == Key::Done || (k == Key::Shift && !ed.chinese && ed.keys.shift)
                    {
                        ButtonStyle::Filled
                    } else {
                        ButtonStyle::Tonal
                    };
                    let mut btn = button(label)
                        .button_style(bstyle)
                        .width(Size::Fill(k.width()))
                        .height(Size::Fixed(46.0))
                        .key(("kb_key", r_idx, c_idx))
                        .on_press(Msg::SearchKey(KeyboardMsg::Key(k)))
                        .on_secondary(Msg::SearchKey(KeyboardMsg::Key(Key::Backspace)), del_hint);
                    if r_idx == 1 && c_idx == 0 {
                        btn = btn.autofocus();
                    }
                    btn
                })
                .collect();
            row(cells).gap(6.0).fill_width()
        })
        .collect();

    let hint_bar = row([
        text(if english {
            "L/R: Page · Y: Pinyin/EN · X: Del · Start: Search · B: Close"
        } else {
            "L/R 候选翻页 · Y 切换中英文 · X 退格 · START 搜索 · B 关闭"
        })
        .style(Type::Caption)
        .role(Role::Faint),
    ])
    .justify(Justify::Center)
    .fill_width();

    let sheet = surface([
        top_preview,
        cand_bar,
        column(key_rows).gap(6.0).fill_width(),
        hint_bar,
    ])
    .role(Role::Surface)
    .radius(24.0)
    .elevation(3)
    .gap(8.0)
    .fill_width()
    .padding(Insets::xy(20.0, 14.0));

    let scrim = Element::new(rayui::element::Widget::Scrim).fill();

    stack([
        scrim,
        column([sheet])
            .fill()
            .justify(Justify::End)
            .padding(Insets::all(12.0)),
    ])
    .fill()
    .modal()
    .appear()
    .key("search_keyboard_modal")
    .on_text(|t| Msg::SearchKey(KeyboardMsg::Text(t)))
    .on_back_hint(
        Msg::SearchKey(KeyboardMsg::Back),
        if english { "Close" } else { "关闭" },
    )
    .on_tertiary(
        Msg::ToggleChineseIme,
        if english { "CN/EN" } else { "中/英" },
    )
    .on_menu(
        Msg::SearchKey(KeyboardMsg::Key(Key::Done)),
        if english { "Search" } else { "搜索" },
    )
    .on_page(Msg::PinyinPage)
}
