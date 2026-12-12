pub mod discover;
pub mod library;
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
    let app_title = if let Some(sub) = model.subpages.last() {
        sub.title(english)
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
        if *until > now {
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
    if let SubPage::OfflineCache = sub {
        let mut col = column::<Msg>([]).gap(8.0).fill();
        col = col.child(
            row([
                button(if english { "Play All Cached" } else { "全部播放" })
                    .icon(Icon::Bolt)
                    .autofocus()
                    .disabled(model.offline_tracks.is_empty())
                    .on_press(Msg::PlayTrackAt(model.offline_tracks.clone(), 0)),
                button(if english { "Clear Cache" } else { "清空缓存" })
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
                .on_press(Msg::PlayTrackAt(model.offline_tracks.clone(), i))
            })
            .collect();
        if rows.is_empty() {
            col = col.child(
                text(if english {
                    "Songs you stream are automatically cached here for offline listening."
                } else {
                    "播放过的歌曲会自动缓存于此，离线也能畅听。"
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
        SubPage::Playlist(d) if !d.description.is_empty() => d.description.clone(),
        SubPage::Album(a, _) => a.artist.clone(),
        _ => if english {
            format!("{} tracks", tracks.len())
        } else {
            format!("共 {} 首曲目", tracks.len())
        },
    };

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
                    button(if english { "Play All" } else { "播放全部" })
                        .icon(Icon::Bolt)
                        .autofocus()
                        .disabled(tracks.is_empty())
                        .on_press(Msg::PlaySubPageAll),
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
    for (i, t) in tracks.iter().enumerate() {
        rows.push(
            track_row(
                t,
                i,
                cur_id == Some(t.id),
                model.liked_ids.contains(&t.id),
                english,
            )
            .on_press_hint(
                Msg::PlayTrackAt(tracks.to_vec(), i),
                if english { "Play" } else { "播放" },
            )
            .on_secondary(
                Msg::ToggleLikeTrack(t.id),
                if english { "Like" } else { "红心" },
            ),
        );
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

    let thumb = if let Some((path, _)) = covers.get_or_fetch(&track.cover_url) {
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

fn build_overlay(model: &UiModel, dict: Option<&Dictionary>, english: bool) -> Option<Element<Msg>> {
    match model.overlay.as_ref()? {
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
                    if english { "Phone Cookie" } else { "手机导入" },
                    Msg::OpenCompanion,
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
                        "Scan with your phone on the same Wi-Fi to push Chinese search keywords or MUSIC_U cookie."
                    } else {
                        "同一 Wi-Fi 下手机扫码打开网页，可直接输入中文搜索词或粘贴 MUSIC_U Cookie。"
                    },
                )
                .content(content)
                .action(if english { "Close" } else { "关闭" }, Msg::CloseOverlay)
                .on_back(Msg::CloseOverlay)
                .into(),
            )
        }
        Overlay::PlayerMenu => {
            let mut m = menu(if english { "CloudWave Menu" } else { "云音快捷菜单" })
                .item(
                    Icon::Bolt,
                    if english { "Personal FM" } else { "开启私人漫游" },
                    Msg::OpenPersonalFm,
                )
                .item(
                    Icon::Star,
                    if english { "Daily 30" } else { "每日推荐歌曲" },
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
                    if english { "Switch Theme" } else { "切换界面主题" },
                    Msg::OpenThemePicker,
                )
                .item(
                    Icon::Clock,
                    if english { "Sleep Timer" } else { "定时关闭" },
                    Msg::OpenSleepPicker,
                )
                .item(
                    Icon::Person,
                    if english { "QR Login" } else { "扫码登录账号" },
                    Msg::OpenQrLogin,
                )
                .on_back(Msg::CloseOverlay);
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
            let labels: Vec<String> = AudioQuality::ALL
                .iter()
                .map(|q| q.label(english).to_string())
                .collect();
            let cur = AudioQuality::ALL
                .iter()
                .position(|&q| q == model.settings.quality)
                .unwrap_or(1);
            Some(
                picker(
                    if english { "Audio Quality" } else { "选择默认音质" },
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
            let labels: Vec<String> = options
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
            let cur = options
                .iter()
                .position(|&m| m == model.sleep_minutes_selected)
                .unwrap_or(0);
            Some(
                picker(
                    if english { "Sleep Timer" } else { "定时关闭" },
                    labels,
                    cur,
                    move |i| Msg::SetSleepMinutes(options[i]),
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

fn build_search_keyboard(
    ed: &crate::pinyin::SearchEditor,
    dict: Option<&Dictionary>,
    english: bool,
) -> Element<Msg> {
    let candidates = ed.candidates(dict);
    let page_start = ed.page * CANDIDATE_PAGE_SIZE;
    let page_chars: Vec<char> = candidates
        .iter()
        .skip(page_start)
        .take(CANDIDATE_PAGE_SIZE)
        .copied()
        .collect();

    let mut cand_row = row::<Msg>([
        button(if ed.chinese { "拼音" } else { "EN" })
            .button_style(if ed.chinese {
                ButtonStyle::Filled
            } else {
                ButtonStyle::Outlined
            })
            .on_press(Msg::ToggleChineseIme),
        text(if ed.syllable.is_empty() {
            if ed.chinese {
                if english { "[pinyin]" } else { "[输入拼音]" }
            } else {
                ""
            }
        } else {
            &ed.syllable
        })
        .style(Type::BodyStrong)
        .role(Role::Primary),
    ])
    .gap(8.0)
    .align(Align::Center)
    .fill_width();

    for ch in page_chars {
        cand_row = cand_row.child(
            button(ch.to_string())
                .button_style(ButtonStyle::Tonal)
                .on_press(Msg::CommitPinyin(ch)),
        );
    }
    if candidates.len() > CANDIDATE_PAGE_SIZE {
        cand_row = cand_row
            .child(
                button("<")
                    .button_style(ButtonStyle::Text)
                    .on_press(Msg::PinyinPage(-1)),
            )
            .child(
                button(">")
                    .button_style(ButtonStyle::Text)
                    .on_press(Msg::PinyinPage(1)),
            );
    }

    let kb_el = ed.keys.view(Msg::SearchKey);
    let sheet = column([
        surface([cand_row])
            .padding(Insets::xy(14.0, 8.0))
            .radius(14.0)
            .fill_width(),
        kb_el,
    ])
    .gap(8.0)
    .fill()
    .padding(Insets::all(12.0));

    stack([Element::new(rayui::element::Widget::Scrim).fill(), sheet])
        .fill()
        .modal()
        .on_back(Msg::CloseOverlay)
}
