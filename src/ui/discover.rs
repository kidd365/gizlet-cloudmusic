use crate::cache::CoverManager;
use crate::ncm::models::format_play_count;
use crate::state::{Msg, UiModel};
use rayui::prelude::*;
use std::sync::Arc;

pub fn view(model: &UiModel, covers: &Arc<CoverManager>, english: bool) -> Element<Msg> {
    let (vw, _) = viewport();
    let cols = if vw >= 1100.0 { 4 } else { 3 };
    let mut content = column::<Msg>([]).gap(14.0).fill_width();

    // 1. Hero 3D Coverflow Carousel
    let hero_source = if !model.personalized.is_empty() {
        &model.personalized
    } else {
        &model.toplists
    };

    if !hero_source.is_empty() {
        let count = hero_source.len().min(10);
        let selected = model.carousel_idx.min(count.saturating_sub(1));
        let cards: Vec<Element<Msg>> = hero_source
            .iter()
            .take(count)
            .enumerate()
            .map(|(i, pl)| {
                let mut t = tile(&pl.name, palette_for_index(i))
                    .detail(format!(
                        "{} · {}",
                        format_play_count(pl.play_count, english),
                        if english { "Playlist" } else { "精选歌单" }
                    ))
                    .on_press_hint(
                        Msg::OpenPlaylist(pl.id),
                        if english { "Open" } else { "打开歌单" },
                    )
                    .on_secondary(
                        Msg::OpenPlaylist(pl.id),
                        if english { "View" } else { "查看" },
                    );
                if let Some((path, _)) = covers.get_or_fetch(&pl.cover_url) {
                    t = t.image(ImageSource::File(path));
                }
                t
            })
            .collect();

        let (cw, ch) = if vw >= 1100.0 {
            (220.0, 260.0)
        } else {
            (184.0, 218.0)
        };
        let hero = carousel(selected, cards, Msg::CarouselSelect)
            .card_size(cw, ch)
            .key("discover_carousel");
        content = content.child(hero);
    } else {
        content = content.child(
            card(
                row([
                    spinner(),
                    text(if english {
                        "Connecting to NetEase Cloud Music..."
                    } else {
                        "正在连接网易云音乐曲库..."
                    })
                    .style(Type::BodyStrong),
                ])
                .gap(14.0)
                .center(),
            )
            .fill_width(),
        );
    }

    // 2. Bento Quick-Action Strip
    let bento = row([
        bento_btn(
            if english { "Daily 30" } else { "每日推荐" },
            Icon::Star,
            ButtonStyle::Filled,
            Msg::OpenDailySongs,
        ),
        bento_btn(
            if english { "Personal FM" } else { "私人漫游" },
            Icon::Speaker,
            ButtonStyle::Tonal,
            Msg::OpenPersonalFm,
        ),
        bento_btn(
            if english { "Soaring" } else { "飙升榜" },
            Icon::Bolt,
            ButtonStyle::Tonal,
            model
                .toplists
                .first()
                .map(|t| Msg::OpenPlaylist(t.id))
                .unwrap_or(Msg::RefreshDiscover),
        ),
        bento_btn(
            if english { "Cloud Drive" } else { "音乐云盘" },
            Icon::Storage,
            ButtonStyle::Tonal,
            Msg::OpenCloudDrive,
        ),
        bento_btn(
            if english { "Refresh" } else { "刷新" },
            Icon::Restart,
            ButtonStyle::Outlined,
            Msg::RefreshDiscover,
        ),
    ])
    .gap(10.0)
    .fill_width();
    content = content.child(bento);

    // 3. Daily Recommended Playlists (when logged in)
    if !model.daily_playlists.is_empty() {
        content = content.child(section(if english {
            "Tailored For You"
        } else {
            "雷达与专属推荐"
        }));
        let cards: Vec<Element<Msg>> = model
            .daily_playlists
            .iter()
            .take(cols * 2)
            .enumerate()
            .map(|(i, pl)| playlist_card(pl, covers, i, english))
            .collect();
        content = content.child(grid(cols, cards).gap(12.0).fill_width());
    }

    // 4. Personalized Curated Grid
    if model.personalized.len() > 4 {
        content = content.child(section(if english {
            "Curated Playlists"
        } else {
            "宝藏歌单推荐"
        }));
        let cards: Vec<Element<Msg>> = model
            .personalized
            .iter()
            .take(cols * 2)
            .enumerate()
            .map(|(i, pl)| playlist_card(pl, covers, i + 2, english))
            .collect();
        content = content.child(grid(cols, cards).gap(12.0).fill_width());
    }

    // 5. Official Charts
    if !model.toplists.is_empty() {
        content = content.child(section(if english {
            "Official Charts"
        } else {
            "官方风云榜"
        }));
        let cards: Vec<Element<Msg>> = model
            .toplists
            .iter()
            .take(cols * 2)
            .enumerate()
            .map(|(i, pl)| {
                let mut t = tile(&pl.name, palette_for_index(i + 4))
                    .detail(if pl.update_freq.is_empty() {
                        format_play_count(pl.play_count, english)
                    } else {
                        pl.update_freq.clone()
                    })
                    .height(Size::Fixed(185.0))
                    .on_press_hint(
                        Msg::OpenPlaylist(pl.id),
                        if english { "Open Chart" } else { "查看榜单" },
                    );
                if let Some((path, _)) = covers.get_or_fetch(&pl.cover_url) {
                    t = t.image(ImageSource::File(path));
                }
                t
            })
            .collect();
        content = content.child(grid(cols, cards).gap(12.0).fill_width());
    }

    content
        .padding(Insets {
            top: 4.0,
            right: 4.0,
            bottom: 16.0,
            left: 4.0,
        })
        .scroll()
        .fill()
        .key("discover_scroll")
}

fn bento_btn(label: &str, ic: Icon, style: ButtonStyle, msg: Msg) -> Element<Msg> {
    button(label)
        .icon(ic)
        .button_style(style)
        .fill_width()
        .on_press(msg)
}

fn playlist_card(
    pl: &crate::ncm::models::PlaylistSummary,
    covers: &Arc<CoverManager>,
    idx: usize,
    english: bool,
) -> Element<Msg> {
    let mut t = tile(&pl.name, palette_for_index(idx))
        .detail(format!(
            "{} · {} {}",
            format_play_count(pl.play_count, english),
            pl.track_count.max(10),
            if english { "tracks" } else { "首" }
        ))
        .height(Size::Fixed(185.0))
        .on_press_hint(
            Msg::OpenPlaylist(pl.id),
            if english { "Open" } else { "打开歌单" },
        );
    if let Some((path, _)) = covers.get_or_fetch(&pl.cover_url) {
        t = t.image(ImageSource::File(path));
    }
    t
}

pub fn palette_for_index(idx: usize) -> rayui::ffi::Color {
    const PALETTE: [u32; 6] = [
        0xe8284a, 0x3a66ff, 0x16b892, 0xd97a26, 0x8f3dff, 0x2692d9,
    ];
    rayui::theme::rgb(PALETTE[idx % PALETTE.len()])
}
