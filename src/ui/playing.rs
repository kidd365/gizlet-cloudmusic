use crate::audio::spectrum::{BAND_COUNT, SpectrumAnalyzer};
use crate::audio::PlaybackStatus;
use crate::cache::CoverManager;
use crate::ncm::models::{format_duration, LyricLine};
use crate::state::{Msg, PlayingRightView, UiModel};
use crate::store::VisualizerKind;
use crate::ui::track_row;
use rayui::ffi::Color;
use rayui::prelude::*;
use std::f32::consts::TAU;
use std::sync::Arc;

#[allow(clippy::too_many_arguments)]
pub fn view(
    model: &UiModel,
    covers: &Arc<CoverManager>,
    audio_status: PlaybackStatus,
    pos_secs: f64,
    dur_secs: f64,
    spectrum: &SpectrumAnalyzer,
    cover_accent: Option<Color>,
    english: bool,
) -> Element<Msg> {
    let airplay = button("AirPlay")
        .key("stage_airplay")
        .button_style(if model.airplay.is_some() { ButtonStyle::Filled } else { ButtonStyle::Outlined })
        .on_press_hint(Msg::OpenAirPlay, if english { "AirPlay" } else { "隔空投送" });
    let current = model.queue.get(model.queue_index);
    let Some(track) = current else {
        let mut empty = column([
            spacer().fill_height(),
            icon(Icon::Speaker, 64.0).role(Role::Primary),
            text(if english {
                "Nothing Playing Yet"
            } else {
                "当前暂无播放曲目"
            })
            .style(Type::Title),
            text(if english {
                "Pick a playlist from Discover, try Personal FM, or search any song."
            } else {
                "前往「发现」挑选歌单、开启「私人漫游」，或使用「搜索」点播歌曲。"
            })
            .role(Role::OnSurfaceVariant)
            .wrap()
            .text_align(Align::Center),
            row([
                button(if english { "Personal FM" } else { "开启私人漫游" })
                    .icon(Icon::Bolt)
                    .autofocus()
                    .on_press(Msg::OpenPersonalFm),
                button(if english { "Go Discover" } else { "去发现音乐" })
                    .button_style(ButtonStyle::Tonal)
                    .on_press(Msg::SelectTab(0)),
                airplay,
            ])
            .gap(12.0),
            spacer().fill_height(),
        ])
        .gap(14.0)
        .center()
        .fill();
        if model.removed.is_some() {
            empty = empty.child(
                button(if english {
                    "Undo remove"
                } else {
                    "撤销移除"
                })
                .on_press(Msg::UndoRemove),
            );
        }
        return empty;
    };

    let cover_src = model
        .file_cover
        .clone()
        .or_else(|| covers.get_or_fetch(&track.cover_url).map(|pair| pair.0))
        .map(ImageSource::File);
    let is_playing = audio_status == PlaybackStatus::Playing;
    let is_liked = if track.local.is_some() {
        model
            .library
            .favorites
            .iter()
            .any(|item| item.id == track.id)
    } else {
        model.liked_ids.contains(&track.id)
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

    let (vw, vh) = viewport();
    let compact = model.settings.large_ui || vh < 670.;
    let left_w = (vw * 0.365).clamp(240., 460.);
    let art_size = if compact {
        112.
    } else if vw >= 1100.0 {
        188.0
    } else {
        142.0
    };

    // Left Stage: Ambient Glow + Spinning Vinyl + Floating Album Cover + 24-Band Visualizer + Track Info
    let bass = spectrum.bass_energy;
    let style = model.settings.stage % 4;
    let meters = [spectrum.bands[4], spectrum.bands[14]];
    let accent = cover_accent;
    let stage_bg = custom(move |p, rect, _| {
        p.push_clip(rect);
        let scheme = p.colors();
        let pri = accent.unwrap_or(scheme.primary);
        if style == 3 {
            p.pop_clip();
            return;
        }
        if style == 1 || style == 2 {
            let start = rect.x + art_size + 22.;
            let width = (rect.w - art_size - 26.).max(20.);
            let top = rect.y + rect.h * 0.13;
            let height = rect.h * 0.74;
            let middle = top + height / 2.;
            p.rect(start, top, width, height, 12., scheme.surface_variant);
            if style == 1 {
                p.rect(start + 6., top + 7., width - 12., height * 0.66, 8., pri);
                p.rect(
                    start + 10.,
                    top + height * 0.23,
                    width - 20.,
                    height * 0.38,
                    20.,
                    scheme.surface,
                );
                for side in [0.28, 0.72] {
                    let center = start + width * side;
                    let axis = top + height * 0.42;
                    let radius = (width * 0.14).min(height * 0.16);
                    p.ring(
                        center,
                        axis,
                        radius * 0.46,
                        radius,
                        0.,
                        360.,
                        scheme.on_surface,
                    );
                    for index in 0..6 {
                        let angle = (index as f32 / 6.
                            + if is_playing { p.time as f32 / 3. } else { 0. })
                            * TAU;
                        p.circle(
                            center + angle.cos() * radius * 0.72,
                            axis + angle.sin() * radius * 0.72,
                            radius * 0.14,
                            scheme.surface,
                        );
                    }
                }
                p.rect(
                    start + width * 0.23,
                    top + height * 0.81,
                    width * 0.54,
                    8.,
                    4.,
                    scheme.background_top,
                );
            } else {
                for (index, level) in meters.into_iter().enumerate() {
                    let center = start + width * (0.25 + index as f32 * 0.5);
                    let axis = middle + height * 0.18;
                    let radius = (width * 0.23).min(height * 0.52);
                    for tick in 0..=10 {
                        let degrees = (210. + tick as f32 * 12.).to_radians();
                        let shade = if tick > 7 {
                            pri
                        } else {
                            scheme.on_surface_variant
                        };
                        p.line(
                            center + degrees.cos() * radius,
                            axis + degrees.sin() * radius,
                            center + degrees.cos() * radius * 0.86,
                            axis + degrees.sin() * radius * 0.86,
                            2.,
                            shade,
                        );
                    }
                    let angle = (210. + level.min(1.) * 120.).to_radians();
                    p.line(
                        center,
                        axis,
                        center + angle.cos() * radius,
                        axis + angle.sin() * radius,
                        2.5,
                        pri,
                    );
                    p.circle(center, axis, 4., scheme.on_surface);
                }
            }
            p.pop_clip();
            return;
        }
        let cx = rect.x + rect.w * 0.44;
        let cy = rect.y + rect.h * 0.50;

        // Ambient cover aura reactive to bass
        let aura_r = rect.h * (0.58 + bass * 0.14);
        p.circle_gradient(cx, cy, aura_r, alpha(pri, 0.28 + bass * 0.14), alpha(pri, 0.0));

        // Spinning Vinyl Disc peeking out to the right
        let disc_cx = rect.x + rect.w * 0.62;
        let disc_cy = cy;
        let disc_r = art_size * 0.46;
        p.circle(disc_cx + 3.0, disc_cy + 5.0, disc_r + 3.0, alpha(Color { r: 0, g: 0, b: 0, a: 255 }, 0.45));
        p.circle(disc_cx, disc_cy, disc_r, Color { r: 16, g: 16, b: 20, a: 255 });
        for ring_i in 1..6 {
            let r = disc_r * (0.45 + ring_i as f32 * 0.09);
            p.ring(disc_cx, disc_cy, r - 1.0, r, 0.0, 360.0, alpha(Color { r: 255, g: 255, b: 255, a: 255 }, 0.08));
        }
        let spin_deg = if is_playing {
            (p.time * 42.0 % 360.0) as f32
        } else {
            24.0
        };
        p.ring(disc_cx, disc_cy, disc_r * 0.55, disc_r * 0.88, spin_deg, spin_deg + 42.0, alpha(Color { r: 255, g: 255, b: 255, a: 255 }, 0.14));
        p.ring(disc_cx, disc_cy, disc_r * 0.55, disc_r * 0.88, spin_deg + 180.0, spin_deg + 222.0, alpha(Color { r: 255, g: 255, b: 255, a: 255 }, 0.14));
        p.circle(disc_cx, disc_cy, disc_r * 0.30, pri);
        p.circle(disc_cx, disc_cy, disc_r * 0.09, scheme.background_bottom);
        p.pop_clip();
    })
    .fill();

    let cover_widget = match cover_src {
        Some(src) => image(src)
            .aspect(1.0)
            .radius(18.0)
            .width(Size::Fixed(art_size))
            .height(Size::Fixed(art_size)),
        None => surface([text(&track.album)
            .style(Type::BodyStrong)
            .wrap()
            .text_align(Align::Center)
            .role(Role::Primary)])
        .center()
        .radius(18.0)
        .width(Size::Fixed(art_size))
        .height(Size::Fixed(art_size)),
    };

    let stage_box = stack([
        stage_bg,
        row([
            spacer().width(Size::Fixed(12.0)),
            cover_widget,
            spacer().fill_width(),
        ])
        .align(Align::Center)
        .fill(),
    ])
    .fill_width()
    .height(Size::Fixed(art_size + 10.0));

    // Visualizer Canvas
    let bands = spectrum.bands;
    let wave = spectrum.waveform;
    let vis_kind = model.settings.visualizer;
    let vis_canvas = custom(move |p, rect, _| {
        if style == 3 {
            return;
        }
        p.push_clip(rect);
        let scheme = p.colors();
        let pri = accent.unwrap_or(scheme.primary);
        let bright = mix(
            pri,
            Color {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            },
            0.45,
        );
        p.rect(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            14.0,
            alpha(scheme.surface, 0.72),
        );

        match vis_kind {
            VisualizerKind::SpectrumBars => {
                let pad_x = 12.0;
                let inner_w = (rect.w - pad_x * 2.0).max(40.0);
                let step = inner_w / BAND_COUNT as f32;
                let bar_w = (step * 0.64).max(3.0);
                let base_y = rect.y + rect.h - 10.0;
                let max_h = (rect.h - 20.0).max(12.0);
                for (i, &val) in bands.iter().enumerate() {
                    let h = (val * max_h).max(3.5);
                    let x = rect.x + pad_x + i as f32 * step + (step - bar_w) * 0.5;
                    let t = i as f32 / BAND_COUNT as f32;
                    let c = mix(pri, bright, t * 0.7 + val * 0.3);
                    p.rect(x, base_y - h, bar_w, h, bar_w * 0.45, c);
                    p.rect(x, base_y - h - 3.5, bar_w, 2.5, 1.0, alpha(bright, 0.75));
                }
            }
            VisualizerKind::MirrorWave => {
                let pad_x = 12.0;
                let inner_w = (rect.w - pad_x * 2.0).max(40.0);
                let cy = rect.y + rect.h * 0.5;
                let amp = (rect.h * 0.42).max(10.0);
                let step = inner_w / wave.len() as f32;
                for i in 0..wave.len().saturating_sub(1) {
                    let x1 = rect.x + pad_x + i as f32 * step;
                    let x2 = x1 + step;
                    let y1 = cy + wave[i] * amp;
                    let y2 = cy + wave[i + 1] * amp;
                    p.line(x1, y1, x2, y2, 2.5, bright);
                    p.line(x1, cy - wave[i] * amp * 0.65, x2, cy - wave[i + 1] * amp * 0.65, 1.8, alpha(pri, 0.7));
                }
                p.line(rect.x + pad_x, cy, rect.x + rect.w - pad_x, cy, 1.0, alpha(scheme.outline, 0.5));
            }
            VisualizerKind::VinylPulse => {
                let cx = rect.cx();
                let cy = rect.cy();
                let max_r = (rect.h * 0.44).min(rect.w * 0.42);
                for ring_i in 0..4 {
                    let e = bands[ring_i * 5];
                    let r = max_r * (0.28 + ring_i as f32 * 0.22 + e * 0.14);
                    p.ring(cx, cy, r - 2.0, r, 0.0, 360.0, alpha(mix(pri, bright, ring_i as f32 * 0.25), 0.7));
                }
                let dots = 16;
                for d in 0..dots {
                    let a = (d as f32 / dots as f32) * TAU + (p.time as f32 * 0.8);
                    let e = bands[(d * BAND_COUNT / dots) % BAND_COUNT];
                    let r = max_r * (0.55 + e * 0.42);
                    p.circle(cx + a.cos() * r, cy + a.sin() * r, 2.8 + e * 2.5, bright);
                }
            }
        }
        p.pop_clip();
    })
    .fill_width()
    .height(Size::Fixed(if compact { 34. } else { 50. }))
    .on_press_hint(
        Msg::CycleVisualizer,
        if english {
            "Visualizer"
        } else {
            "切换频谱"
        },
    );

    // Track Metadata & Telemetry
    let mut badges_row = row::<Msg>([]).gap(6.0).align(Align::Center);
    if !model.stream_badge.is_empty() {
        badges_row = badges_row.child(chip(&model.stream_badge, true));
    }
    if track.is_vip() {
        badges_row = badges_row.child(chip("VIP", false));
    }
    if model.is_fm_mode {
        badges_row = badges_row.child(chip("FM", true));
    }
    if track.is_cloud {
        badges_row = badges_row.child(chip(if english { "CLOUD" } else { "云盘" }, false));
    }

    let mut left_col = column([stage_box]);
    if style != 3 {
        left_col = left_col.child(vis_canvas);
    }
    let details = [track.artists.as_str(), track.album.as_str()]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let details = if compact {
        format!("{}  ·  {}", model.stream_badge, details)
    } else {
        details
    };
    left_col = left_col
        .child(text(&track.name).style(Type::BodyStrong).fill_width())
        .child(
            text(details)
                .style(Type::Caption)
                .role(Role::OnSurfaceVariant)
                .fill_width(),
        );
    if !compact {
        left_col = left_col.child(badges_row);
    }
    let left_col = left_col.gap(5.0).width(Size::Fixed(left_w)).fill_height();

    // Right Panel: Segmented Selector + Lyrics / Queue / Comments
    let seg_labels = vec![
        PlayingRightView::Lyrics.label(english).to_string(),
        PlayingRightView::Queue.label(english).to_string(),
        if compact && english {
            "Hot".into()
        } else {
            PlayingRightView::Comments.label(english).to_string()
        },
    ];
    let seg_idx = match model.playing_right {
        PlayingRightView::Lyrics => 0,
        PlayingRightView::Queue => 1,
        PlayingRightView::Comments => 2,
    };
    let right_header = row([segmented(seg_labels, seg_idx, |idx| {
        let view = match idx {
            1 => PlayingRightView::Queue,
            2 => PlayingRightView::Comments,
            _ => PlayingRightView::Lyrics,
        };
        Msg::SetPlayingRightView(view)
    })
    .fill_width()])
    .align(Align::Center)
    .fill_width();

    let large = model.settings.large_lyrics && model.playing_right == PlayingRightView::Lyrics;
    let right_body = match model.playing_right {
        PlayingRightView::Lyrics if model.playback_error.is_some() => column([
            text(model.playback_error.as_deref().unwrap_or_default())
                .wrap()
                .fill_width()
                .role(Role::OnSurface),
            row([
                button(if english { "Retry" } else { "重试" }).on_press(Msg::TogglePlayPause),
                button(if english { "128K" } else { "降音质" })
                    .disabled(track.local.is_some())
                    .on_press(Msg::RetryLow),
                button(if english { "Skip" } else { "跳过" }).on_press(Msg::NextTrack),
            ])
            .gap(6.),
        ])
        .gap(12.0)
        .center()
        .fill(),
        PlayingRightView::Lyrics if model.fetching_lyrics || model.lyrics_failed => {
            text(match (model.fetching_lyrics, english) {
                (true, true) => "Loading lyrics…",
                (true, false) => "正在加载歌词…",
                (false, true) => "Lyrics unavailable",
                (false, false) => "暂时无法获取歌词",
            })
            .role(Role::OnSurfaceVariant)
        }
        PlayingRightView::Comments if model.fetching_comments || model.comments_failed => {
            text(match (model.fetching_comments, english) {
                (true, true) => "Loading comments…",
                (true, false) => "正在加载热评…",
                (false, true) => "Comments unavailable",
                (false, false) => "暂时无法获取热评",
            })
            .role(Role::OnSurfaceVariant)
        }
        PlayingRightView::Lyrics => build_lyrics_view(
            &model.lyrics,
            model.lyric_time(pos_secs),
            model.settings.show_translation,
            english,
            large,
        )
        .on_press_hint(
            Msg::Edit(crate::matching::Edit::Full),
            if english { "Full lyrics" } else { "纯歌词" },
        ),
        PlayingRightView::Queue => build_queue_view(model, english),
        PlayingRightView::Comments => build_comments_view(model, english),
    };

    let right_col = surface([right_header, right_body.fill()])
        .gap(12.0)
        .pad(16.0)
        .radius(20.0)
        .fill();

    // Bottom Transport HUD
    let seek_slider = slider(ratio)
        .fill_width()
        .on_change(Msg::SeekRatio, (10.0 / dur.max(10.0)) as f32)
        .key("playing_seek");

    let time_bar = row([
        text(format_duration(pos_secs))
            .style(Type::Caption)
            .role(Role::OnSurfaceVariant),
        seek_slider,
        text(format_duration(dur))
            .style(Type::Caption)
            .role(Role::OnSurfaceVariant),
    ])
    .gap(12.0)
    .align(Align::Center)
    .fill_width();

    let play_label = match audio_status {
        _ if model.playback_error.is_some() => if english { "Retry" } else { "重试" },
        PlaybackStatus::Loading => {
            if english {
                "Loading..."
            } else {
                "缓冲中..."
            }
        }
        PlaybackStatus::Playing => {
            if english {
                "Pause"
            } else {
                "暂停"
            }
        }
        _ => {
            if english {
                "Play"
            } else {
                "播放"
            }
        }
    };

    let skip = |label, icon, message| {
        let control = button(label)
            .button_style(ButtonStyle::Tonal)
            .on_press(message);
        if compact { control } else { control.icon(icon) }
    };
    let transport = row([
        button(model.play_mode.label(english))
            .button_style(ButtonStyle::Tonal)
            .on_press(Msg::CyclePlayMode),
        skip(if english { "Prev" } else { "上一首" }, Icon::ChevronLeft, Msg::PrevTrack),
        button(play_label)
            .button_style(ButtonStyle::Filled)
            .autofocus()
            .on_press_hint(Msg::TogglePlayPause, if audio_status == PlaybackStatus::Loading { if english { "Pause" } else { "暂停" } } else { play_label }),
        skip(if english { "Next" } else { "下一首" }, Icon::ChevronRight, Msg::NextTrack),
        button(if is_liked { "♥" } else { "♡" })
            .button_style(if is_liked {
                ButtonStyle::Filled
            } else {
                ButtonStyle::Tonal
            })
            .on_press(Msg::ToggleLikeCurrent),
        button(if track.local.is_some() {
            "TF2"
        } else {
            model.preferred_quality().short_badge()
        })
        .button_style(ButtonStyle::Outlined)
        .on_press(if track.local.is_some() {
            Msg::OpenSound
        } else {
            Msg::OpenQualityPicker
        }),
        airplay,
    ])
    .gap(if compact { 4.0 } else { 6.0 })
    .justify(Justify::Center)
    .align(Align::Center)
    .fill_width();

    column([
        if large {
            column([
                row([
                    text(format!("{} · {}", track.name, track.artists)).style(Type::BodyStrong).fill_width(),
                    text(&model.stream_badge).role(Role::OnSurfaceVariant).style(Type::Caption),
                ]).align(Align::Center).gap(10.0).fill_width(),
                right_col,
            ]).gap(8.0).fill()
        } else {
            row([left_col, right_col]).gap(16.0).fill()
        },
        surface([time_bar, transport])
            .gap(6.0)
            .padding(Insets::xy(14.0, 10.0))
            .radius(18.0)
            .fill_width(),
    ])
    .gap(10.0)
    .fill()
    .on_tertiary(
        Msg::CyclePlayingRightView,
        model.playing_right.next().label(english),
    )
}

fn build_lyrics_view(
    lyrics: &[LyricLine],
    pos_ms: u64,
    show_trans: bool,
    english: bool,
    large: bool,
) -> Element<Msg> {
    if lyrics.is_empty() {
        return column([
            spacer().fill_height(),
            text(if english {
                "Instrumental / No Synced Lyrics"
            } else {
                "纯音乐或暂无同步歌词"
            })
            .style(Type::Title)
            .role(Role::OnSurfaceVariant),
            spacer().fill_height(),
        ])
        .center()
        .fill();
    }

    let active_idx = lyrics
        .partition_point(|l| l.time_ms <= pos_ms)
        .saturating_sub(1);
    let start = active_idx.saturating_sub(1);
    let count = if large { 3 } else { 5 };
    let end = (start + count).min(lyrics.len());
    let start = end.saturating_sub(count);

    let mut col = column::<Msg>([]).gap(8.0).fill_width();
    for (idx, line) in lyrics[start..end].iter().enumerate() {
        let abs = start + idx;
        let is_active = abs == active_idx;
        if is_active {
            let mut active_box = column([
                text(&line.text)
                    .style(if large { Type::Headline } else { Type::Title })
                    .role(Role::OnSurface)
                    .wrap()
                    .fill_width(),
            ])
            .gap(3.0)
            .fill_width();
            if show_trans {
                if let Some(tr) = &line.trans {
                    active_box = active_box.child(
                        text(tr)
                            .style(Type::Caption)
                            .role(Role::OnSurface)
                            .wrap()
                            .fill_width(),
                    );
                }
            }
            col = col.child(
                surface([active_box])
                    .role(Role::SurfaceVariant)
                    .padding(Insets::xy(12.0, 8.0))
                    .radius(12.0)
                    .fill_width(),
            );
        } else {
            let dist = abs.abs_diff(active_idx);
            let role = if dist <= 1 {
                Role::OnSurfaceVariant
            } else {
                Role::Faint
            };
            let mut item = column([text(&line.text).style(if large { Type::Title } else { Type::Body }).role(role).wrap().fill_width()])
                .gap(2.0)
                .fill_width();
            if show_trans {
                if let Some(tr) = &line.trans {
                    item = item.child(text(tr).style(Type::Caption).role(role).wrap().fill_width());
                }
            }
            col = col.child(item.padding(Insets::xy(12.0, 2.0)));
        }
    }
    col.scroll().fill().key("lyrics_scroll")
}

fn build_queue_view(model: &UiModel, english: bool) -> Element<Msg> {
    if model.queue.is_empty() {
        return text(if english {
            "Queue is empty"
        } else {
            "播放队列为空"
        })
        .role(Role::OnSurfaceVariant);
    }

    let rows: Vec<Element<Msg>> =
        model
            .queue
            .iter()
            .enumerate()
            .skip(model.queue_page.min(
                (model.queue.len() - 1) / crate::local::browse::PAGE * crate::local::browse::PAGE,
            ))
            .take(crate::local::browse::PAGE)
            .map(|(idx, track)| {
                let is_cur = idx == model.queue_index;
                let is_liked = model.liked_ids.contains(&track.id);
                track_row(track, idx, is_cur, is_liked, english)
                    .on_adjust(Msg::QueuePage)
                    .on_tertiary(
                        Msg::List(crate::lists::Command::QueueMove(idx, -1)),
                        if english { "Move up" } else { "上移" },
                    )
                    .on_press_hint(
                        Msg::PlayFromQueue(idx),
                        if english { "Play" } else { "播放" },
                    )
                    .on_secondary(
                        Msg::RemoveFromQueue(idx),
                        if english { "Remove" } else { "移除" },
                    )
            })
            .collect();

    let mut queue = column(rows).gap(6.0).scroll().fill().key("queue_scroll");
    if model.queue.len() > crate::local::browse::PAGE {
        queue = column([
            button(if english {
                "← Page · Current →"
            } else {
                "← 翻页 · 定位当前 →"
            })
            .on_adjust(Msg::QueuePage)
            .on_press(Msg::QueuePage(0)),
            queue,
        ])
        .gap(4.)
        .fill();
    }
    if model.removed.is_some() {
        queue = column([
            button(if english {
                "Undo remove"
            } else {
                "撤销移除"
            })
            .on_press(Msg::UndoRemove),
            queue,
        ])
        .gap(6.0)
        .fill();
    }
    queue
}

fn build_comments_view(model: &UiModel, english: bool) -> Element<Msg> {
    if model.comments.is_empty() {
        return column([
            spacer().fill_height(),
            text(if english {
                "No hot comments loaded yet"
            } else {
                "暂无热门乐评"
            })
            .role(Role::OnSurfaceVariant),
            spacer().fill_height(),
        ])
        .center()
        .fill();
    }

    let cards: Vec<Element<Msg>> = model
        .comments
        .iter()
        .map(|c| {
            surface([
                row([
                    text(&c.user).style(Type::BodyStrong).role(Role::Primary),
                    spacer().fill_width(),
                    text(format!("♥ {}", c.liked_count))
                        .style(Type::Caption)
                        .role(Role::OnSurfaceVariant),
                ])
                .fill_width(),
                text(&c.content).wrap().fill_width(),
            ])
            .role(Role::SurfaceVariant)
            .gap(6.0)
            .padding(Insets::xy(14.0, 10.0))
            .radius(14.0)
            .fill_width()
            .focusable()
        })
        .collect();

    column(cards).gap(8.0).scroll().fill().key("comments_scroll")
}
