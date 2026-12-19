use crate::ncm::models::LyricLine;
use crate::state::{Msg, UiModel};
use rayui::prelude::*;
use std::ops::Range;

fn verse(line: &LyricLine, translate: bool, translation_first: bool) -> String {
    match line
        .trans
        .as_deref()
        .filter(|text| translate && !text.trim().is_empty())
    {
        Some(translation) if translation_first => format!("{translation}\n{}", line.text),
        Some(translation) => format!("{}\n{translation}", line.text),
        None => line.text.clone(),
    }
}

fn visible(heights: &[f32], cursor: usize, room: f32, gap: f32) -> Range<usize> {
    let mut range = cursor..cursor + 1;
    let mut remaining = room - heights[cursor];
    let mut above = 0.;
    let mut below = 0.;
    loop {
        let prev = range.start.checked_sub(1).map(|idx| heights[idx] + gap);
        let next = heights.get(range.end).map(|height| height + gap);
        let fits = |height: &f32| *height <= remaining;
        match (prev.filter(fits), next.filter(fits)) {
            (Some(height), after) if after.is_none() || above <= below => {
                above += height;
                remaining -= height;
                range.start -= 1;
            }
            (_, Some(height)) => {
                below += height;
                remaining -= height;
                range.end += 1;
            }
            _ => return range,
        }
    }
}

fn page_rows(lines: usize, capacity: usize, seconds: f64) -> Range<usize> {
    let pages = lines.div_ceil(capacity).max(1);
    let start = ((seconds / 8.) as usize % pages) * capacity;
    start..(start + capacity).min(lines)
}

pub(crate) fn panel(
    model: &UiModel,
    selected: usize,
    active: usize,
    english: bool,
) -> Element<Msg> {
    if model.lyrics.is_empty() {
        return column([text(if english { "No lyrics" } else { "暂无歌词" })]).center();
    }
    let settings = &model.settings;
    let (size, gap) = [(24., 16.), (21., 8.), (27., 24.)][usize::from(settings.lyric_layout % 3)];
    let radius = (viewport().1 / (size + gap)).ceil() as usize;
    let start = selected.saturating_sub(radius);
    let end = (selected + radius + 1).min(model.lyrics.len());
    let verses: Vec<_> = model.lyrics[start..end]
        .iter()
        .map(|line| verse(line, settings.show_translation, settings.translation_first))
        .collect();
    let cursor = selected - start;
    let page_start = model.results.page_start;
    custom(move |painter, rect, _| {
        let room = (rect.h - 24.).max(1.);
        let width = (rect.w - 36.).max(1.);
        let mut rows = Vec::new();
        let mut heights = Vec::new();
        for (index, text) in verses.iter().enumerate() {
            let focused = index == cursor;
            let weight = if focused {
                Weight::Bold
            } else {
                Weight::Regular
            };
            let mut font = if focused { size + 5. } else { size };
            let mut lines = painter.wrap(text, width, font, weight);
            while focused && lines.len() as f32 * font * 1.25 > room && font > 16. {
                font -= 1.;
                lines = painter.wrap(text, width, font, weight);
            }
            let capacity = (room / (font * 1.25)).floor().max(1.) as usize;
            let page = page_rows(lines.len(), capacity, painter.time - page_start);
            let height = if focused { page.len() } else { lines.len() };
            heights.push(height as f32 * font * 1.25);
            rows.push((lines, page, font, weight));
        }
        let range = visible(&heights, cursor, room, gap);
        let total = heights[range.clone()].iter().sum::<f32>() + gap * (range.len() - 1) as f32;
        let mut top = rect.y + (rect.h - total).max(0.) / 2.;
        painter.push_clip(rect);
        for index in range {
            let colors = painter.colors();
            let color = if index == cursor {
                colors.primary
            } else if start + index == active {
                colors.on_surface
            } else {
                colors.on_surface_variant
            };
            let (lines, page, font, weight) = &rows[index];
            let step = font * 1.25;
            for line in &lines[page.clone()] {
                painter.text_center(line, rect.cx(), top + step / 2., *font, *weight, color);
                top += step;
            }
            top += gap;
        }
        painter.pop_clip();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_verses_fill_the_available_space() {
        let heights = [60.; 24];
        assert_eq!(visible(&heights, 12, 520., 16.), 9..16);
        assert_eq!(visible(&heights, 0, 520., 16.), 0..7);
        assert_eq!(visible(&heights, 23, 520., 16.), 17..24);
        assert_eq!(visible(&[120., 60., 200., 60., 60.], 2, 410., 10.), 1..5);
        assert_eq!(visible(&[210., 300., 80.], 1, 320., 10.), 1..2);
    }

    #[test]
    fn oversized_verse_shows_every_wrapped_line() {
        assert_eq!(page_rows(45, 20, 0.), 0..20);
        assert_eq!(page_rows(45, 20, 8.), 20..40);
        assert_eq!(page_rows(45, 20, 16.), 40..45);
        assert_eq!(page_rows(45, 20, 24.), 0..20);
    }

    #[test]
    fn translation_stays_with_the_original() {
        let line = LyricLine {
            time_ms: 0,
            text: "별".into(),
            trans: Some("星".into()),
        };
        assert_eq!(verse(&line, true, false), "별\n星");
        assert_eq!(verse(&line, true, true), "星\n별");
        assert_eq!(verse(&line, false, true), "별");
    }
}
