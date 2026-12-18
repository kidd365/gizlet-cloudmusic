use crate::personal::Data;
use crate::state::{Msg, UiModel};
use rayui::prelude::*;

pub fn view(model: &UiModel, english: bool) -> Element<Msg> {
    let mut col = column::<Msg>([]).gap(6.0).fill_width();
    let label = |en: &'static str, zh: &'static str| if english { en } else { zh };
    col = col
        .child(
            list_row(label("Listening & backup", "周报、隐私与备份"))
                .on_press(Msg::Data(Data::Open)),
        )
        .child(
            list_row(if model.library.matches.paused {
                label("Resume metadata matching", "恢复联网匹配")
            } else {
                label("Pause metadata matching", "暂停全部联网匹配")
            })
            .detail(label(
                "Local files play without matching",
                "暂停后保留本地资料",
            ))
            .on_press(Msg::PauseMatching),
        )
        .child(
            list_row(label("Large text", "全局大字"))
                .trailing(Trailing::Value(
                    if model.settings.large_ui {
                        label("On", "开")
                    } else {
                        label("Off", "关")
                    }
                    .into(),
                ))
                .on_press(Msg::Data(Data::Large)),
        )
        .child(
            list_row(label("Player style", "播放页样式"))
                .trailing(Trailing::Value(
                    [
                        label("Vinyl", "黑胶"),
                        label("Cassette", "磁带"),
                        label("Meters", "双表头"),
                        label("Still", "静态封面"),
                    ][usize::from(model.settings.stage % 4)]
                    .into(),
                ))
                .on_press(Msg::Data(Data::Stage)),
        )
        .child(
            list_row(label("Power saver", "前台省电"))
                .trailing(Trailing::Value(
                    [
                        label("Off", "关闭"),
                        label("On", "开启"),
                        label("Auto ≤20%", "低电量自动"),
                    ][usize::from(model.settings.power % 3)]
                    .into(),
                ))
                .on_press(Msg::Data(Data::Power)),
        );
    col = col.child(
        list_row(if english {
            "Playback & sound"
        } else {
            "播放与音效"
        })
        .on_press(Msg::OpenSound),
    );
    if let Some(name) = &model.network {
        col = col.child(
            list_row(format!("Wi-Fi · {name}"))
                .trailing(Trailing::Value(
                    model.preferred_quality().label(english).into(),
                ))
                .on_press(Msg::NetworkQuality),
        );
    }
    col = col.child(
        list_row(if english { "Start page" } else { "启动页" })
            .trailing(Trailing::Value(model.settings.start.label(english).into()))
            .on_press(Msg::CycleStart),
    );

    // Account
    col = col.child(section(if english {
        "Account"
    } else {
        "账号与会员"
    }));
    if let Some(prof) = &model.profile {
        let vip_label = if prof.is_vip() {
            if english {
                "VIP Active"
            } else {
                "黑胶 VIP 生效中"
            }
        } else if english {
            "Standard"
        } else {
            "普通账号"
        };
        col = col.child(
            list_row(&prof.nickname)
                .icon(Icon::Person)
                .detail(vip_label)
                .trailing(Trailing::Value(if english {
                    "Switch / Re-login"
                } else {
                    "切换 / 扫码"
                }
                .into()))
                .on_press(Msg::OpenQrLogin),
        );
        col = col.child(
            list_row(if english {
                "Sign Out"
            } else {
                "退出当前账号"
            })
            .icon(Icon::Power)
            .role(Role::Error)
            .on_press(Msg::Logout),
        );
    } else {
        col = col.child(
            list_row(if english {
                "Sign in with NetEase QR Code"
            } else {
                "网易云 App 扫码登录"
            })
            .icon(Icon::Person)
            .detail(if english {
                "Unlock VIP lossless audio, Daily 30, and synced playlists"
            } else {
                "登录会员账号解锁无损音质、每日推荐与同步歌单"
            })
            .trailing(Trailing::Chevron)
            .autofocus()
            .on_press(Msg::OpenQrLogin),
        );
        col = col.child(
            list_row(if english {
                "Search from phone"
            } else {
                "局域网手机传词"
            })
            .icon(Icon::Network)
            .trailing(Trailing::Chevron)
            .on_press(Msg::OpenCompanion),
        );
    }

    // Playback & Cache
    col = col.child(section(if english {
        "Audio & Cache"
    } else {
        "音质与缓存"
    }));
    col = col.child(
        list_row(if english {
            "Preferred Quality"
        } else {
            "默认播放音质"
        })
        .icon(Icon::Speaker)
        .trailing(Trailing::Choice(
            model.settings.quality.label(english).into(),
        ))
        .detail(if english { "Applies to the next track" } else { "下一首生效" })
        .on_adjust(Msg::AdjustQuality)
        .on_press(Msg::OpenQualityPicker),
    );
    col = col.child(
        list_row(if english {
            "Audio Cache Limit"
        } else {
            "离线缓存上限"
        })
        .icon(Icon::Storage)
        .trailing(Trailing::Choice(format!("{} MB", model.settings.cache_limit_mb)))
        .on_adjust(Msg::AdjustCacheLimit)
        .on_press(Msg::CycleCacheLimit),
    );
    let used_mb = model.cache_bytes as f64 / (1024.0 * 1024.0);
    col = col.child(
        list_row(if english {
            "Clear Audio Cache"
        } else {
            "清理音频缓存"
        })
        .icon(Icon::Close)
        .detail(if english {
            format!("Currently using {used_mb:.1} MB")
        } else {
            format!("当前已缓存 {used_mb:.1} MB")
        })
        .on_press(Msg::ClearCache),
    );

    // Visuals & Lyrics
    col = col.child(section(if english {
        "Stage & Visuals"
    } else {
        "视觉与歌词"
    }));
    col = col.child(
        list_row(if english { "Theme" } else { "界面主题" })
            .icon(Icon::Sun)
            .trailing(Trailing::Choice(
                model.settings.theme.label(english).into(),
            ))
            .on_adjust(Msg::AdjustTheme)
            .on_press(Msg::OpenThemePicker),
    );
    col = col.child(
        list_row(if english {
            "Visualizer Style"
        } else {
            "频谱可视化样式"
        })
        .icon(Icon::Bolt)
        .trailing(Trailing::Choice(
            model.settings.visualizer.label(english).into(),
        ))
        .on_adjust(Msg::AdjustVisualizer)
        .on_press(Msg::CycleVisualizer),
    );
    col = col.child(
        list_row(if english {
            "Bilingual Lyrics Translation"
        } else {
            "双语歌词翻译"
        })
        .icon(Icon::Globe)
        .trailing(Trailing::Switch(model.settings.show_translation))
        .on_press(Msg::ToggleTranslation),
    );
    col = col.child(
        list_row(if english {
            "Dynamic Cover Accent"
        } else {
            "封面流光主题色跟随"
        })
        .icon(Icon::Star)
        .trailing(Trailing::Switch(model.settings.dynamic_cover_accent))
        .on_press(Msg::ToggleDynamicAccent),
    );

    // System & Gizlet Background Audio
    col = col.child(section(if english {
        "System & Background Audio"
    } else {
        "系统与后台播放"
    }));
    let sleep_val = match model.sleep_minutes_selected {
        _ if model.transport.stop == 1 => label("Track end", "曲终停止").into(),
        _ if model.transport.stop == 2 => label("Album end", "专辑结束").into(),
        Some(m) => {
            if english {
                format!("{m} min")
            } else {
                format!("{m} 分钟")
            }
        }
        None => {
            if english {
                "Off".into()
            } else {
                "关闭".into()
            }
        }
    };
    col = col.child(
        list_row(if english { "Sleep Timer" } else { "定时关闭" })
            .icon(Icon::Clock)
            .trailing(Trailing::Choice(sleep_val))
            .on_adjust(Msg::AdjustSleep)
            .on_press(Msg::OpenSleepPicker),
    );
    col = col.child(
        list_row(if english { "Language" } else { "界面语言" })
            .icon(Icon::Globe)
            .trailing(Trailing::Choice(model.settings.lang.label(english).into()))
            .on_adjust(Msg::AdjustLanguage)
            .on_press(Msg::CycleLanguage),
    );
    let bg_ready = rayui::media::available();
    let bg_detail = if !model.settings.background_audio {
        if english {
            "Disabled: audio stops when leaving or returning Home"
        } else {
            "已关闭：切回主页或退出时将停止后台播放"
        }
    } else if bg_ready {
        if english {
            "Active: press FN and choose Keep Playing in Background"
        } else {
            "已开启：播放时按 FN 键可选择「回主页，继续播放」"
        }
    } else if english {
        "Enabled (full background media session active on Gizlet OS)"
    } else {
        "已开启（掌机端 Gizlet OS 上按 FN 键可后台继续播放）"
    };
    col = col.child(
        list_row(if english {
            "Background Audio"
        } else {
            "系统后台播放"
        })
        .icon(Icon::Chip)
        .detail(bg_detail)
        .trailing(Trailing::Switch(model.settings.background_audio))
        .on_press(Msg::ToggleBackgroundAudio),
    );

    col = col.child(
        list_row(if english { "Large lyrics" } else { "大字歌词" })
            .icon(Icon::Sun)
            .detail(if english { "Hide album art and spectrum in Lyrics" } else { "歌词页隐藏唱片和频谱，放大当前行" })
            .trailing(Trailing::Switch(model.settings.large_lyrics))
            .on_press(Msg::ToggleLargeLyrics),
    );
    col.padding(Insets {
        top: 4.0,
        right: 4.0,
        bottom: 16.0,
        left: 4.0,
    })
    .scroll()
    .fill()
    .key("settings_scroll")
}
