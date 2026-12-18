use crate::cache::CoverManager;
use crate::ncm::models::{format_play_count, SearchKind};
use crate::state::{Msg, UiModel};
use crate::ui::track_row;
use rayui::prelude::*;
use std::sync::Arc;

pub fn view(model: &UiModel, covers: &Arc<CoverManager>, english: bool) -> Element<Msg> {
    let mut col = column::<Msg>([]).gap(12.0).fill();

    let query_label = if model.search_query.is_empty() {
        if english {
            "Search songs, artists, playlists (A: Keyboard)"
        } else {
            "搜索歌曲、歌手或歌单（A 打开中英文键盘）"
        }
        .to_string()
    } else {
        model.search_query.clone()
    };

    let top_bar = row([
        button(query_label)
            .icon(Icon::Globe)
            .button_style(ButtonStyle::Tonal)
            .fill_width()
            .autofocus()
            .on_press_hint(
                Msg::OpenSearchKeyboard,
                if english { "Type" } else { "输入搜索" },
            ),
        button(if english { "Phone Push" } else { "手机传词" })
            .icon(Icon::Network)
            .button_style(ButtonStyle::Outlined)
            .on_press(Msg::OpenCompanion),
    ])
    .gap(10.0)
    .fill_width();

    let kind_chips = row(SearchKind::ALL.iter().map(|&k| {
        chip(k.label(english), model.search_kind == k).on_press(Msg::SelectSearchKind(k))
    }))
    .gap(8.0)
    .fill_width();

    col = col.child(top_bar).child(kind_chips);

    if model.search_query.trim().is_empty() {
        let mut body = column::<Msg>([]).gap(10.0).fill_width();

        if !model.search_history.is_empty() {
            body = body.child(
                row([
                    section(if english {
                        "Recent Searches"
                    } else {
                        "搜索历史"
                    }),
                    button(if english { "Clear" } else { "清空" })
                        .button_style(ButtonStyle::Text)
                        .on_press(Msg::ClearSearchHistory),
                ])
                .align(Align::Center)
                .fill_width(),
            );
            let hist_chips = row(model
                .search_history
                .iter()
                .take(10)
                .map(|q| chip(q, false).on_press(Msg::RunSearch(q.clone()))))
            .gap(8.0)
            .scroll()
            .fill_width();
            body = body.child(hist_chips);
        }

        if !model.hot_search.is_empty() {
            body = body.child(section(if english {
                "Hot Search"
            } else {
                "热搜榜"
            }));
            for (idx, item) in model.hot_search.iter().take(20).enumerate() {
                let mut r = list_row(&item.keyword)
                    .badge(format!("#{}", idx + 1))
                    .trailing(Trailing::Value(item.score.to_string()))
                    .on_press_hint(
                        Msg::RunSearch(item.keyword.clone()),
                        if english { "Search" } else { "搜索" },
                    );
                if !item.content.is_empty() {
                    r = r.detail(&item.content);
                }
                if idx < 3 {
                    r = r.role(Role::Primary);
                }
                body = body.child(r);
            }
        }

        col = col.child(body.scroll().fill().key("search_hot_scroll"));
        return col;
    }

    let mut list_col = column::<Msg>([]).gap(6.0).fill_width();
    match model.search_kind {
        SearchKind::Song => {
            if model.search_results.songs.is_empty() {
                list_col = list_col.child(empty_hint(english));
            } else {
                let tracks = &model.search_results.songs;
                let cur_id = model.queue.get(model.queue_index).map(|t| t.id);
                for (i, t) in tracks.iter().enumerate() {
                    let is_cur = cur_id == Some(t.id);
                    let is_liked = model.liked_ids.contains(&t.id);
                    list_col = list_col.child(
                        track_row(t, i, is_cur, is_liked, english)
                            .on_tertiary(
                                Msg::List(crate::lists::Command::Open(
                                    crate::lists::Panel::Actions(i),
                                )),
                                if english { "More" } else { "插播 / 歌单" },
                            )
                            .on_press_hint(
                                Msg::PlayTrackAt(i),
                                if english { "Play" } else { "播放" },
                            )
                            .on_secondary(
                                Msg::ToggleLikeTrack(t.id),
                                if english { "Like" } else { "红心" },
                            ),
                    );
                }
            }
        }
        SearchKind::Playlist => {
            if model.search_results.playlists.is_empty() {
                list_col = list_col.child(empty_hint(english));
            } else {
                for pl in &model.search_results.playlists {
                    let detail = format!(
                        "{} · {} {}",
                        pl.creator,
                        pl.track_count,
                        if english { "tracks" } else { "首" }
                    );
                    let mut r = list_row(&pl.name)
                        .detail(detail)
                        .trailing(Trailing::Value(format_play_count(pl.play_count, english)))
                        .on_press(Msg::OpenPlaylist(pl.id));
                    if covers.get_or_fetch(&pl.cover_url).is_some() {
                        r = r.icon(Icon::Grid);
                    }
                    list_col = list_col.child(r);
                }
            }
        }
        SearchKind::Artist => {
            if model.search_results.artists.is_empty() {
                list_col = list_col.child(empty_hint(english));
            } else {
                for ar in &model.search_results.artists {
                    list_col = list_col.child(
                        list_row(&ar.name)
                            .icon(Icon::Person)
                            .detail(if english {
                                format!("{} tracks · {} albums", ar.music_size, ar.album_size)
                            } else {
                                format!("{} 首单曲 · {} 张专辑", ar.music_size, ar.album_size)
                            })
                            .trailing(Trailing::Chevron)
                            .on_press(Msg::OpenArtist(ar.id)),
                    );
                }
            }
        }
        SearchKind::Album => {
            if model.search_results.albums.is_empty() {
                list_col = list_col.child(empty_hint(english));
            } else {
                for al in &model.search_results.albums {
                    list_col = list_col.child(
                        list_row(&al.name)
                            .icon(Icon::Star)
                            .detail(format!("{} · {} {}", al.artist, al.size, if english { "tracks" } else { "首" }))
                            .trailing(Trailing::Chevron)
                            .on_press(Msg::OpenAlbum(al.id)),
                    );
                }
            }
        }
    }

    if model.next_search.is_some() {
        let retry = model.search_error;
        if retry && model.search_results.len() == 0 {
            list_col = column::<Msg>([]).gap(10.0);
        }
        list_col = list_col.child(button(match (retry, english) {
            (true, true) => "Search failed · Retry",
            (true, false) => "搜索失败 · 重试",
            (false, true) => "Load more",
            (false, false) => "加载更多",
        }).on_press(Msg::MoreSearch).fill_width());
    }
    col.child(list_col.scroll().fill().key("search_res_scroll"))
}

fn empty_hint(english: bool) -> Element<Msg> {
    text(if english {
        "No results found"
    } else {
        "未找到相关结果"
    })
    .role(Role::OnSurfaceVariant)
}
