//! Draws the cache of a torrent with coloured squares. The line of pieces winds like a snake.

use super::texts::{Language, escape, size};
use crate::library::status::CacheState;
use std::ops::Range;

pub const COLUMNS: usize = 20;
pub const ROWS: usize = 3;
pub const MAX_COLUMNS: usize = 50;
pub const MAX_ROWS: usize = 15;

const FILLED: char = '🟩';
const EMPTY: char = '⬜';
const READER: char = '🔵';
/// Will be loaded for a reader
const WANTED: char = '🟦';
const MAX_TITLE: usize = 55;

/// `start` is the first piece of the last picture: it only moves when the readers come near the end,
/// so the picture stands still most of the time.
pub fn draw(language: Language, state: &CacheState, columns: usize, rows: usize, start: &mut u32) -> String {
    let text = |key| language.text(key);
    let short_hash = &state.hash[..state.hash.len().min(8)];
    let title = &state.torrent.title;
    let title = match title.char_indices().nth(MAX_TITLE) {
        Some((end, _)) => format!("{}…", &title[..end]),
        None => title.clone(),
    };
    let mut picture = format!("📊 <b>{}</b>\n{}: {} / {}", escape(&title), text("snake_cache"), size(state.filled), size(state.capacity));
    let count = state.pieces_count;
    if count == 0 {
        return picture + &format!("\n{} <code>{short_hash}</code>", text("snake_no_data"));
    }
    if state.readers.len() > 1 {
        picture += &format!(" · {} {}", state.readers.len(), text("status_streams"));
    }
    let squares = columns * rows;
    let pieces = window(state, squares as u32, start);
    if (pieces.len() as u32) < count {
        picture += &format!(" · {} {}-{}", text("snake_pieces"), pieces.start + 1, pieces.end);
    }
    picture.push('\n');

    let per_square = pieces.len().div_ceil(squares).max(1);
    let square = |number: usize| {
        let first = pieces.start as usize + number * per_square;
        let part = first..(first + per_square).min(pieces.end as usize);
        let covers = |piece: u32| part.contains(&(piece as usize));
        if state.readers.iter().any(|reader| covers(reader.reader)) {
            READER
        } else if state.pieces.values().any(|piece| piece.size > 0 && covers(piece.id)) {
            FILLED
        } else if state.readers.iter().any(|reader| (reader.start as usize) < part.end && part.start < reader.end as usize && !part.is_empty()) {
            WANTED
        } else {
            EMPTY
        }
    };
    for row in 0..rows {
        let numbers = row * columns..(row + 1) * columns;
        if row % 2 == 0 { picture.extend(numbers.map(square)) } else { picture.extend(numbers.rev().map(square)) }
        picture.push('\n');
    }
    picture + &format!("{} <code>{short_hash}</code>", text("snake_legend"))
}

/// The pieces to show: as many as fit into the cache, near the readers or what is loaded.
fn window(state: &CacheState, squares: u32, last_start: &mut u32) -> Range<u32> {
    let count = state.pieces_count;
    let in_cache = state.capacity.checked_div(state.pieces_length).map_or(squares * 2, |pieces| u32::try_from(pieces).unwrap_or(u32::MAX));
    let size = in_cache.max(squares);
    if let Some(first) = state.readers.iter().map(|reader| reader.reader).min() {
        if *last_start == 0 || first < *last_start {
            *last_start = first;
        } else if first - *last_start >= size / 4 * 3 {
            *last_start = first - (size / 5).min(first);
        }
        let end = last_start.saturating_add(size).min(count);
        return if end == count { count.saturating_sub(size)..count } else { *last_start..end };
    }
    let mut loaded = state.pieces.values().filter(|piece| piece.size > 0).map(|piece| piece.id);
    match loaded.next() {
        Some(first) => first..loaded.next_back().map_or(first, |last| last.min(first.saturating_add(size - 1))).saturating_add(1).min(count),
        None => 0..count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::cache::{PieceState, ReaderState};
    use crate::library::status::TorrentStatus;

    fn state(count: u32, pieces: &[u32], readers: &[(u32, u32, u32)]) -> CacheState {
        let piece = |id: &u32| (*id, PieceState { id: *id, length: 100, size: 100, completed: true, priority: 0 });
        CacheState {
            hash: "18b51b5fb4c93a24861820fefc1d6b274fa849b9".to_owned(),
            capacity: 1000,
            filled: pieces.len() as u64 * 100,
            pieces_length: 100,
            pieces_count: count,
            torrent: TorrentStatus { title: "A&B".to_owned(), ..TorrentStatus::default() },
            pieces: pieces.iter().map(piece).collect(),
            readers: readers.iter().map(|&(start, reader, end)| ReaderState { start, end, reader }).collect(),
        }
    }

    #[test]
    fn every_other_row_goes_backwards() {
        let picture = draw(Language::English, &state(6, &[0, 1, 3], &[(1, 1, 5)]), 3, 2, &mut 0);
        let expected = "📊 <b>A&amp;B</b>\nPreload / Cache: 300 B / 1000 B\n🟩🔵🟦\n⬜🟦🟩\n🟩cache 🟦buff 🔵pos ⬜empt <code>18b51b5f</code>";
        assert_eq!(picture, expected);
        assert!(draw(Language::English, &state(0, &[], &[]), 3, 2, &mut 0).ends_with("\nNo cache data <code>18b51b5f</code>"));
    }

    #[test]
    fn the_window_follows_the_readers_in_steps() {
        let mut start = 0;
        let mut at = |reader| window(&state(100, &[], &[(reader, reader, reader + 1)]), 4, &mut start);
        assert_eq!([at(20), at(25), at(26), at(10), at(95), at(99)], [20..30, 20..30, 24..34, 10..20, 90..100, 90..100]);
        assert_eq!(window(&state(100, &[30, 35, 60], &[]), 4, &mut 0), 30..40);
        assert_eq!(window(&state(100, &[], &[]), 4, &mut 0), 0..100);
    }
}
