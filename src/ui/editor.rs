use crate::{
    core::{
        buffer::Document,
        config::Settings,
        notes::{self, Delim, Kind as NoteKind, Marker},
        prose::{self, BlockIndex, Initial, Presentation, Style},
    },
    render::{self, Rect, Renderer},
};
use cosmic_text::{
    Align, Attrs, Buffer, Cursor, Family, FontSystem, Metrics, Motion, Shaping, Weight, Wrap,
};
use std::collections::VecDeque;

const CHUNK: usize = 1024;
/// Farther than this into a line, its rows are no longer counted from the line's start.
const FAR: usize = 16 * CHUNK;
/// A number that depends only on the six characters ending at `at`.
fn fingerprint(text: &ropey::Rope, at: usize) -> u32 {
    text.slice(at.saturating_sub(5)..=at).chars().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32))
}
pub struct Tile {
    pub start: usize,
    pub y: f32,
    pub height: f32,
    /// How many chars of the text this tile shows; the next tile starts after them.
    pub end: usize,
    pub preview: Presentation,
    pub buffer: Buffer,
    source: String,
    raw: bool,
    caret: Option<usize>,
    initial: Initial,
    hide: bool,
    width: f32,
    size: f32,
    indent: u8,
    justify: bool,
    /// How the chunk's line is set off, and whether the chunk holds the block's `>` and its `<`.
    quote: Option<(prose::QuoteLine, bool, bool)>,
    /// Distance from the left edge of the text to this tile's own left edge.
    inset: f32,
    line_bytes: Vec<usize>,
    /// Distance from `y` to the row the next tile starts on.
    tail: f32,
    /// The chunk of text this tile was made for. `source`, the text it shows, is shorter when
    /// the tile is `cut`.
    chunk: String,
    /// The chunk stops inside a paragraph.
    inside: bool,
    /// The chunk's last, partly filled row was left to the next tile, which starts there: a
    /// paragraph longer than one chunk then breaks its rows as if it had been shaped in one piece.
    cut: bool,
}
impl Tile {
    fn display_cursor(&self, source: usize) -> Cursor {
        let byte = self.preview.byte_at(source.saturating_sub(self.start));
        let line = self
            .line_bytes
            .partition_point(|b| *b <= byte)
            .saturating_sub(1);
        Cursor::new(line, byte - self.line_bytes[line])
    }
    fn source_cursor(&self, cursor: Cursor) -> usize {
        self.start
            + self
                .preview
                .source_at(self.line_bytes.get(cursor.line).copied().unwrap_or(0) + cursor.index)
    }
    pub fn caret(&self, source: usize) -> Option<(f32, f32)> {
        self.buffer
            .cursor_position(&self.display_cursor(source))
            .map(|(x, y)| (x + self.inset, self.y + y))
    }
    /// The caret as drawn: its left edge, top and height. It spans the font's ascent and descent,
    /// centred in the row as the text is, so that it stands on the baseline beside the letters.
    fn caret_bar(&self, source: usize, fallback: f32) -> Option<(f32, f32, f32)> {
        let cursor = self.display_cursor(source);
        let (x, top, row) = self
            .buffer
            .layout_runs()
            .filter(|run| run.line_i == cursor.line)
            .find_map(|run| run.cursor_position(&cursor).map(|x| (x + self.inset, run.line_top, (run.line_height, run.glyphs))))
            .map(|(x, top, (height, glyphs))| (x, top, (height, self.glyph_height(glyphs).unwrap_or(fallback))))
            .or_else(|| self.tail_caret(source).map(|(x, y)| (x, y - self.y, (self.buffer.metrics().line_height, self.glyph_height(&[]).unwrap_or(fallback)))))?;
        let (line_height, glyphs) = row;
        Some((x, self.y + top + (line_height - glyphs) / 2., glyphs))
    }
    /// The height of the font's ascent and descent on the row holding `glyphs`; on a row without
    /// glyphs, that of another row of the tile; none if the tile has no glyphs at all.
    fn glyph_height(&self, glyphs: &[cosmic_text::LayoutGlyph]) -> Option<f32> {
        let lines = self.buffer.lines.iter().filter_map(|line| line.layout_opt()).flatten();
        let height = |l: &cosmic_text::LayoutLine| l.max_ascent + l.max_descent;
        lines
            .clone()
            .find(|l| !glyphs.is_empty() && l.glyphs.as_ptr() == glyphs.as_ptr())
            .map(height)
            .filter(|h| *h > 0.)
            .or_else(|| lines.map(height).find(|h| *h > 0.))
    }
    /// Where the ink of the characters beside the caret ends on its left and begins on its right,
    /// in pixel columns from the tile's left edge; none on a side with no ink (a space, the row's
    /// end).
    fn ink_beside(&self, source: usize, fonts: &mut FontSystem, cache: &mut cosmic_text::SwashCache) -> (Option<f32>, Option<f32>) {
        let cursor = self.display_cursor(source);
        let Some((run, at)) = self
            .buffer
            .layout_runs()
            .filter(|run| run.line_i == cursor.line)
            .find_map(|run| run.cursor_position(&cursor).map(|at| (run, at)))
        else {
            return (None, None);
        };
        let mut ink = |glyph: &cosmic_text::LayoutGlyph| {
            let physical = glyph.physical((0., run.line_y), 1.0);
            let image = cache.get_image(fonts, physical.cache_key).as_ref()?;
            // The columns whose ink shows, leaving out the faint edge of the antialiasing.
            let (width, height) = (image.placement.width as usize, image.placement.height as usize);
            let channels = if matches!(image.content, cosmic_text::SwashContent::Mask) { 1 } else { 4 };
            let alpha = |col: usize, row: usize| image.data.get((row * width + col) * channels + channels - 1).copied().unwrap_or(0);
            let shows = |col: &usize| (0..height).any(|row| alpha(*col, row) > 60);
            let first = (0..width).find(shows)?;
            let last = (0..width).rev().find(shows)?;
            let left = (physical.x + image.placement.left) as f32 + self.inset;
            Some((left + first as f32, left + last as f32 + 1.))
        };
        let before = run.glyphs.iter().rev().find(|g| g.x < at - 0.01).and_then(&mut ink).map(|(_, right)| right);
        let after = run.glyphs.iter().find(|g| g.x >= at - 0.01).and_then(&mut ink).map(|(left, _)| left);
        (before, after)
    }
    /// After a closing newline the caret sits on the next row. Another tile owns that row, except
    /// at the end of the text, where this is the only place to find it.
    fn tail_caret(&self, source: usize) -> Option<(f32, f32)> {
        (self.source.ends_with('\n') && source == self.start + self.preview.end).then_some((0., self.y + self.tail))
    }
    /// Whether the caret at `cursor` is drawn by this tile.
    fn owns(&self, cursor: usize) -> bool {
        cursor >= self.start && if self.cut { cursor < self.start + self.end } else { cursor <= self.start + self.end }
    }
    /// Where the row of a layout run starts, in bytes of the shown text.
    fn run_byte(&self, run: &cosmic_text::LayoutRun) -> usize {
        self.line_bytes[run.line_i] + run.glyphs.iter().map(|g| g.start).min().unwrap_or(0)
    }
    /// The rows this tile shows: where each starts in the text, and its top inside the tile.
    fn rows(&self) -> impl Iterator<Item = (usize, f32)> + '_ {
        self.buffer
            .layout_runs()
            .filter(|_| !self.preview.hidden)
            .map(|run| (if run.line_top == 0. { self.start } else { self.start + self.preview.source_at(self.run_byte(&run)) }, run.line_top))
    }
}

/// A range of the text drawn with a tint behind it: a review comment, say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub start: usize,
    pub end: usize,
    pub orphaned: bool,
    pub active: bool,
}

#[derive(Default)]
pub struct EditorView {
    pub top: usize,
    pub tiles: Vec<Tile>,
    pub rect: Option<Rect>,
    cache: VecDeque<Tile>,
    /// The column Up and Down aim at, and where the caret was left by the last of them.
    desired_x: Option<(i32, usize)>,
    palette: render::theme::Palette,
    /// Glyph images for measuring the ink beside the caret.
    ink: Option<cosmic_text::SwashCache>,
    history: Vec<usize>,
    /// Sorted char ranges to tint, e.g. every match of the find bar.
    pub highlights: Vec<(usize, usize)>,
    /// Review comments, sorted by start.
    pub marks: Vec<Mark>,
    /// Ranges of misspelled words, sorted.
    pub misspelled: Vec<(usize, usize)>,
    pub marker: Marker,
    /// Shown for scene-break lines.
    pub scene_symbol: String,
    /// Separators and scene names are not edited in the text.
    pub lock_scenes: bool,
    /// Scroll so the caret shows at the next layout.
    pub reveal: bool,
    /// Typewriter scrolling: how far the rows are moved down so the caret sits mid-window.
    shift: f32,
}
fn blend(a: u32, b: u32, t: f32) -> u32 {
    let channel = |s: u32| {
        ((((a >> s) & 255) as f32) * (1. - t) + (((b >> s) & 255) as f32) * t).round() as u32
    };
    channel(16) << 16 | channel(8) << 8 | channel(0)
}
fn attrs<'a>(style: Style, size: f32, settings: &'a Settings) -> Attrs<'a> {
    let palette = render::theme::Palette::new(settings.light(), settings.accent_color());
    let color = render::theme::color(if style.note {
        let base = settings.note_colour().unwrap_or(palette.accent_text());
        if style.dim { blend(base, palette.background, 0.4) } else { base }
    } else if style.dim || style.scene {
        palette.muted
    } else {
        palette.text
    });
    let italic = style.italic || (style.note && settings.note_italic);
    Attrs::new()
        .family(Family::Name(&settings.editor_font))
        .weight(if style.bold { Weight::BOLD } else { Weight::NORMAL })
        .style(if italic { cosmic_text::Style::Italic } else { cosmic_text::Style::Normal })
        .color(color)
        .metadata(usize::from(style.misspelled))
        .metrics(Metrics::new(size, size * settings.line_height))
}
fn shape(preview: &Presentation, wrap: Wrap, width: f32, justify: bool, size: f32, settings: &Settings, fonts: &mut FontSystem) -> Buffer {
    let mut buffer = Buffer::new_empty(Metrics::new(size, size * settings.line_height));
    buffer.set_size(Some(width), None);
    buffer.set_wrap(wrap);
    buffer.set_rich_text(
        preview.spans.iter().map(|span| {
            (
                &preview.text[span.bytes.clone()],
                attrs(span.style, size, settings),
            )
        }),
        &attrs(Style::default(), size, settings),
        Shaping::Advanced,
        None,
    );
    if preview.center || preview.right || justify {
        for line in &mut buffer.lines {
            line.set_align(Some(if preview.center { Align::Center } else if preview.right { Align::Right } else { Align::Justified }));
        }
    }
    buffer.shape_until_scroll(fonts, false);
    buffer
}
impl EditorView {
    pub fn configure(&mut self, settings: &Settings, scene_symbol: &str) {
        let marker = settings.marker();
        let lock = !settings.edit_scene_names;
        if marker != self.marker || scene_symbol != self.scene_symbol || lock != self.lock_scenes {
            self.lock_scenes = lock;
            self.marker = marker;
            self.scene_symbol = scene_symbol.to_owned();
            self.clear_cache();
        }
    }
    pub fn clear_cache(&mut self) {
        self.tiles.clear();
        self.cache.clear();
    }
    pub fn layout(
        &mut self,
        doc: &Document,
        blocks: &BlockIndex,
        settings: &Settings,
        fonts: &mut FontSystem,
        rect: Rect,
    ) {
        self.layout_pass(doc, blocks, settings, fonts, rect);
        if !std::mem::take(&mut self.reveal) {
            return;
        }
        let line_height = settings.font_size * settings.line_height;
        let gap = settings.font_size * settings.paragraph_gap;
        if settings.typewriter {
            // Start the layout about half a window above the caret, then move the rows by what is left.
            (self.top, self.shift) = (self.caret_row(doc, blocks, settings, fonts), 0.);
            self.history.clear();
            let above = ((rect.height as f32 * 0.5) / (line_height + gap * 0.3)).floor() as i32;
            self.scroll_by(doc, blocks, settings, fonts, -above);
            self.layout_pass(doc, blocks, settings, fonts, rect);
            if let Some((_, y)) = self.caret_at(doc.cursor) {
                self.shift = rect.height as f32 * 0.5 - y;
                self.layout_pass(doc, blocks, settings, fonts, rect);
            }
            return;
        }
        let visible = |view: &Self| {
            let found = view.caret_at(doc.cursor);
            match found {
                Some((_, y)) => y >= -1.0 && y + line_height <= rect.height as f32 + 1.0,
                // The empty line after a final newline has no tile of its own.
                None => doc.cursor == doc.text.len_chars() && view.tiles.last().is_some_and(|t| t.start + t.end == doc.cursor && t.y + t.height + line_height <= rect.height as f32 + 1.0),
            }
        };
        if visible(self) {
            return;
        }
        // The caret has just left the window, as when typing past the bottom edge: move by the
        // row or two it takes, not by half a screen.
        let step = if doc.cursor >= self.top { 1 } else { -1 };
        let (top, history) = (self.top, self.history.clone());
        for _ in 0..3 {
            self.scroll_by(doc, blocks, settings, fonts, step);
            self.layout_pass(doc, blocks, settings, fonts, rect);
            if visible(self) {
                return;
            }
        }
        (self.top, self.history) = (top, history);
        // A jump: show the caret's row with some of what comes before it.
        self.top = self.caret_row(doc, blocks, settings, fonts);
        self.history.clear();
        let above = ((rect.height as f32 * 0.45) / (line_height + gap * 0.3)).floor() as i32;
        self.scroll_by(doc, blocks, settings, fonts, -above);
        self.layout_pass(doc, blocks, settings, fonts, rect);
    }
    /// Where the row holding the caret starts.
    fn caret_row(&mut self, doc: &Document, blocks: &BlockIndex, settings: &Settings, fonts: &mut FontSystem) -> usize {
        let line = doc.text.char_to_line(doc.cursor.min(doc.text.len_chars()));
        let line_start = doc.text.line_to_char(line);
        if doc.cursor - line_start > FAR {
            doc.cursor.saturating_sub(160)
        } else {
            self.rows_between(doc, blocks, settings, fonts, line_start, doc.cursor + 1).last().copied().unwrap_or(line_start)
        }
    }
    fn layout_pass(
        &mut self,
        doc: &Document,
        blocks: &BlockIndex,
        settings: &Settings,
        fonts: &mut FontSystem,
        rect: Rect,
    ) {
        self.palette = render::theme::Palette::new(settings.light(), settings.accent_color());
        self.rect = Some(rect);
        self.cache.extend(self.tiles.drain(..));
        let mut start = self.top.min(doc.text.len_chars());
        let mut y = 0.0;
        let line_height = settings.font_size * settings.line_height;
        let gap = settings.font_size * settings.paragraph_gap;
        let shift = if settings.typewriter { self.shift } else { 0. };
        // Rows moved up by typewriter scrolling leave room below for more.
        while y + shift.min(0.) < rect.height as f32 + settings.font_size * 2.0 {
            let mut tile = self.tile_at(doc, blocks, settings, fonts, start, rect.width as f32);
            tile.y = y;
            if tile.cut {
                y += tile.height;
            } else if !tile.preview.hidden {
                // A terminating newline belongs to the next tile, not an extra blank layout row.
                let height = if tile.source.ends_with('\n') && tile.buffer.lines.len() > 1 {
                    tile.height - line_height
                } else {
                    tile.height
                };
                y += height.max(line_height);
                if tile.source.ends_with('\n') {
                    y += gap;
                }
            }
            tile.tail = y - tile.y;
            start = tile.start + tile.end;
            self.tiles.push(tile);
            if start == doc.text.len_chars() {
                break;
            }
        }
        while self.cache.len() > 128 {
            self.cache.pop_front();
        }
        for tile in &mut self.tiles {
            tile.y += shift;
        }
    }
    /// The tile for the chunk of text at `start`, taken from the cache or shaped. Its `y` and
    /// `tail` are for the caller to set.
    fn tile_at(&mut self, doc: &Document, blocks: &BlockIndex, settings: &Settings, fonts: &mut FontSystem, start: usize, width: f32) -> Tile {
        let cursor_line = doc.text.char_to_line(doc.cursor);
        let line_height = settings.font_size * settings.line_height;
        let line = doc.text.char_to_line(start);
        let line_start = doc.text.line_to_char(line);
        let line_end = if line + 1 < doc.text.len_lines() {
            doc.text.line_to_char(line + 1)
        } else {
            doc.text.len_chars()
        };
        let mut end = (start + CHUNK).min(line_end);
        // Long lines are cut after a space, so words are not split between chunks. The cut
        // is chosen from the words around it, not from the distance to the chunk's start, so
        // chunks with the same words are found in the cache again.
        if end < line_end {
            let mut cut = None;
            for (i, c) in doc.text.slice(start..end).chars().enumerate() {
                if i >= CHUNK / 2 && c == ' ' && fingerprint(&doc.text, start + i) % 24 == 0 {
                    cut = Some(start + i + 1);
                    break;
                }
            }
            if let Some(at) = cut {
                end = at;
            } else {
                let floor = end.saturating_sub(80).max(start + 1);
                let mut at = end;
                while at > floor && doc.text.char(at - 1) != ' ' {
                    at -= 1;
                }
                if at > floor {
                    end = at;
                }
            }
        }
        // Don't split a CRLF pair between virtual chunks.
        if end > start
            && end < doc.text.len_chars()
            && doc.text.char(end - 1) == '\r'
            && doc.text.char(end) == '\n'
        {
            end += 1;
        }
        let chunk = doc.text.slice(start..end).to_string();
        // The same words can end a paragraph in one place and not in another.
        let inside = end < line_end;
        // The preview shows the finished text: no markers, even on the line being edited.
        let raw = !settings.preview && (settings.show_markers || line == cursor_line);
        // Off the caret's own emphasis the `*` markers stay hidden, so the caret moves the cache key.
        let caret = (raw && !settings.show_markers).then(|| {
            let at = doc.cursor.wrapping_sub(start);
            if doc.cursor >= start && doc.cursor <= end { at } else { usize::MAX }
        });
        let (indent, justify) = if settings.preview {
            (self.indent_for(doc, line, start == line_start, settings), settings.preview_justify || settings.justify)
        } else {
            // While writing every paragraph is indented, the first of a chapter too.
            (if start == line_start { settings.indent } else { 0 }, settings.justify)
        };
        let initial = Initial {
            in_block: blocks.in_block(line),
            in_line_note: start > line_start && self.line_note_before(doc, line_start, start),
        };
        let quote = if initial.in_block { None } else { self.quote_for(doc, blocks, line) }.map(|(q, open, close)| (q, open && start == line_start, close && !inside));
        let indent = if quote.is_some() { 0 } else { indent };
        // A set-off block is set in from both sides. An epigraph is set like the text, further
        // in and a little smaller.
        let epigraph = quote.is_some_and(|(q, ..)| q.epigraph);
        let side = match quote {
            Some(_) if epigraph => (width * prose::EPIGRAPH_INSET).floor(),
            Some(_) => (settings.font_size * 2.).min(width * 0.1).floor(),
            None => 0.,
        };
        let (inset, measure) = (side, width - side * 2.);
        let size = settings.font_size * if epigraph { prose::EPIGRAPH_SCALE } else { 1. };
        // The preview shows the text as exported, which has no notes, unless the setting keeps them.
        let hide = settings.hide_notes || (settings.preview && !settings.preview_notes);
        let cached = self.cache.iter().position(|tile| {
            tile.chunk == chunk
                && tile.inside == inside
                && tile.raw == raw
                && tile.caret == caret
                && tile.initial == initial
                && tile.hide == hide
                && tile.width == width
                && tile.size == settings.font_size
                && tile.indent == indent
                && tile.justify == justify
                && tile.quote == quote
        });
        let mut tile = if let Some(index) = cached {
            self.cache.remove(index).unwrap()
        } else {
            let options = prose::Options {
                marker: &self.marker,
                show_markers: settings.show_markers && !settings.preview,
                hide_notes: hide,
                scene_symbol: &self.scene_symbol,
                indent,
                caret,
                lock_scenes: self.lock_scenes,
                quote: quote.map(|(q, ..)| q),
                quote_open: quote.is_some_and(|(_, open, _)| open),
                quote_close: quote.is_some_and(|(.., close)| close),
            };
            let build = |source: String, cut: bool, fonts: &mut FontSystem| {
                let preview = prose::present(&source, 0, if raw { Some(0) } else { None }, initial, options);
                let buffer = shape(&preview, Wrap::WordOrGlyph, measure, justify, size, settings, fonts);
                let height = buffer
                    .layout_runs()
                    .map(|run| run.line_top + run.line_height)
                    .last()
                    .unwrap_or(line_height);
                let mut line_bytes = vec![0];
                for (b, c) in preview.text.char_indices() {
                    if c == '\n' {
                        line_bytes.push(b + 1);
                    }
                }
                // A hidden note takes no room.
                let height = if preview.hidden { 0. } else { height };
                Tile { start, y: 0., height, end: preview.end, preview, buffer, source, raw, caret, initial, hide, width, size: settings.font_size, indent, justify, quote, inset, line_bytes, tail: 0., chunk: String::new(), inside, cut }
            };
            let mut tile = build(chunk.clone(), false, fonts);
            // Inside a paragraph the last row is only partly filled: shape the chunk again without
            // it, and let the next chunk start with those words.
            let last_row = tile
                .buffer
                .layout_runs()
                .last()
                .filter(|run| inside && !tile.preview.hidden && run.line_top > 0.)
                .map(|run| tile.preview.source_at(tile.run_byte(&run)))
                .filter(|at| *at > 0);
            if let Some(at) = last_row {
                tile = build(chunk.chars().take(at).collect(), true, fonts);
            }
            tile.chunk = chunk;
            tile
        };
        tile.start = start;
        tile
    }
    /// Where the rows of the text in `from..to` start, in order. `from` begins a paragraph (or a
    /// row) and `to` is at most a few chunks after it.
    fn rows_between(&mut self, doc: &Document, blocks: &BlockIndex, settings: &Settings, fonts: &mut FontSystem, from: usize, to: usize) -> Vec<usize> {
        let width = self.rect.map_or(600., |r| r.width as f32);
        let to = to.min(doc.text.len_chars());
        let mut rows = Vec::new();
        let mut start = from;
        while start < to {
            let tile = self.tile_at(doc, blocks, settings, fonts, start, width);
            rows.extend(tile.rows().map(|(at, _)| at).filter(|at| *at < to));
            start = tile.start + tile.end;
            self.cache.push_back(tile);
        }
        rows.dedup();
        rows
    }
    /// The first-line indent for the chunk of `line` starting at `at_line_start`, as the export
    /// would set it: none inside a paragraph's later chunks, and none at a chapter start or after a
    /// scene break when the preset says so.
    fn indent_for(&self, doc: &Document, line: usize, at_line_start: bool, settings: &Settings) -> u8 {
        if !at_line_start || settings.preview_indent == 0 {
            return 0;
        }
        // A scene break is a short line; only its first characters are read.
        let after_break = || {
            let text = |l: usize| -> String { doc.text.line(l).chars().take(64).collect() };
            // A scene's name is a note line right under the break.
            let named = line >= 2 && prose::scene_name(&text(line - 1)).is_some();
            let above = if named { line - 2 } else { line - 1 };
            prose::is_scene_break(text(above).trim_end())
        };
        let flush = settings.preview_flush && (line == 0 || after_break() || (line == 1 && prose::scene_name(&doc.text.line(0).to_string()).is_some()));
        if flush { 0 } else { settings.preview_indent }
    }
    /// How `line` is set if it is in a closed set-off block (`> … <`), and whether it holds the
    /// block's `>` and its `<`.
    fn quote_for(&self, doc: &Document, blocks: &BlockIndex, line: usize) -> Option<(prose::QuoteLine, bool, bool)> {
        let (open, close) = blocks.quote_span(line)?;
        // A line that is only a note is passed over, as the export does.
        let text = |l: usize| {
            let text: String = doc.text.line(l).chars().take(200).collect();
            let note = blocks.in_block(l) || {
                let scan = notes::scan_line(&text, &self.marker, false);
                scan.has_notes() && !scan.segs.iter().any(|s| s.kind == NoteKind::Prose && !text[s.range.clone()].trim().is_empty())
            };
            if note { String::new() } else { text }
        };
        let has_text = |l: &usize| !prose::quote_text(&text(*l), *l == open, *l == close).is_empty();
        let (first, last) = ((open..=close).find(has_text), (open..=close).rev().find(has_text));
        // Only set-off blocks and blank lines lie between an epigraph and the start of its chapter or scene.
        let (mut above, mut steps) = (open, 0);
        let epigraph = loop {
            if above == 0 {
                break true;
            }
            // ponytail: looks 64 steps up; a head with more before it is an extract in the editor.
            steps += 1;
            if steps > 64 {
                break false;
            }
            above -= 1;
            if let Some((start, _)) = blocks.quote_span(above) {
                above = start;
                continue;
            }
            let t = text(above);
            if !t.trim().is_empty() {
                break prose::scene_name(&t).is_some();
            }
        };
        let attribution = Some(line) == last && first != last && prose::is_attribution(prose::quote_text(&text(line), line == open, line == close));
        Some((prose::QuoteLine { epigraph, attribution, first: Some(line) == first, last: Some(line) == last }, line == open, line == close))
    }
    /// Whether the line starting at `line_start` has already opened a note that runs to its end
    /// by `at`; only the first 512 characters of the line are inspected.
    fn line_note_before(&self, doc: &Document, line_start: usize, at: usize) -> bool {
        let prefix: String = doc.text.slice(line_start..at.min(line_start + 512)).chars().collect();
        notes::scan_line(&prefix, &self.marker, false)
            .segs
            .iter()
            .any(|s| matches!(s.kind, NoteKind::Delim(Delim::Line | Delim::Open)))
    }
    pub fn paint(&mut self, doc: &Document, fonts: &mut FontSystem, renderer: &mut impl Renderer) {
        let Some(rect) = self.rect else {
            return;
        };
        renderer.fill(Rect { x: rect.x - 8, width: rect.width + 8, ..rect }, self.palette.background);
        let selection = doc.selection();
        let comment_tint = blend(self.palette.background, 0xe2b93b, if self.palette.light { 0.40 } else { 0.30 });
        let comment_active = blend(self.palette.background, 0xe2b93b, if self.palette.light { 0.65 } else { 0.55 });
        let orphan_tint = blend(self.palette.background, 0x9a8f86, 0.35);
        for tile in &mut self.tiles {
            if tile.preview.hidden {
                continue;
            }
            // Most tiles carry no selection, match, comment or misspelling: skip the per-glyph pass.
            let span = tile.start..tile.start + tile.end + 1;
            let near = |ranges: &[(usize, usize)]| {
                let hi = ranges.partition_point(|r| r.0 < span.end);
                ranges[hi.saturating_sub(8)..hi].iter().any(|r| r.1 > span.start)
            };
            let decorated = (!selection.is_empty() && selection.start < span.end && selection.end > span.start)
                || near(&self.highlights)
                || near(&self.misspelled)
                || {
                    let hi = self.marks.partition_point(|m| m.start < span.end);
                    self.marks[hi.saturating_sub(8)..hi].iter().any(|m| m.end > span.start)
                };
            for run in tile.buffer.layout_runs().filter(|_| decorated) {
                let y = rect.y + (tile.y + run.line_top) as i32;
                if y >= rect.y + rect.height as i32 {
                    break;
                }
                for glyph in run.glyphs {
                    let byte = tile.line_bytes[run.line_i] + glyph.start;
                    let source = tile.start + tile.preview.source_at(byte);
                    let color = if selection.contains(&source) {
                        Some(self.palette.selection)
                    } else if {
                        let at = self.highlights.partition_point(|(start, _)| *start <= source);
                        at > 0 && source < self.highlights[at - 1].1
                    } {
                        Some(blend(self.palette.background, self.palette.accent, 0.38))
                    } else {
                        let at = self.marks.partition_point(|m| m.start <= source);
                        self.marks[at.saturating_sub(8)..at]
                            .iter()
                            .rev()
                            .find(|m| source < m.end && !m.orphaned)
                            .map(|m| if m.active { comment_active } else { comment_tint })
                    };
                    if let Some(color) = color {
                        renderer.fill(
                            Rect {
                                x: rect.x + (tile.inset + glyph.x) as i32,
                                y,
                                width: glyph.w.ceil() as u32 + 1,
                                height: run.line_height.ceil() as u32,
                            }
                            .intersect(rect),
                            color,
                        );
                    }
                    if {
                        let at = self.misspelled.partition_point(|(start, _)| *start <= source);
                        // The word being typed is left alone until the caret moves on.
                        at > 0 && source < self.misspelled[at - 1].1 && !(doc.cursor >= self.misspelled[at - 1].0 && doc.cursor <= self.misspelled[at - 1].1)
                    } {
                        // A dotted red underline for a possible spelling mistake.
                        let base = y + (run.line_height * 0.9) as i32;
                        let mut dx = 0;
                        while (dx as f32) < glyph.w {
                            renderer.fill(
                                Rect { x: rect.x + (tile.inset + glyph.x) as i32 + dx, y: base + (dx / 2 % 2), width: 1, height: 1 }.intersect(rect),
                                0xd0605e,
                            );
                            dx += 2;
                        }
                    }
                }
            }
            let _ = orphan_tint;
            renderer.text(fonts, &mut tile.buffer, rect.x + tile.inset as i32, rect.y + tile.y as i32, rect);
        }
        if let Some((x, top, height)) = self.caret_bar(doc.cursor) {
            // Two pixels wide, in the gap between the ink of the characters on either side.
            let x = rect.x + self.caret_left(doc.cursor, x, fonts);
            let y = rect.y + top.round() as i32;
            if y < rect.y + rect.height as i32 {
                renderer.fill(Rect { x, y, width: 2, height: height.round().max(1.) as u32 }.intersect(rect), self.palette.accent);
            }
        }
    }
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let rect = self.rect?;
        let local_y = y - rect.y as f32;
        let Some(tile) = self.tiles.iter().find(|tile| local_y < tile.y + tile.height) else {
            // Below the text: the empty row after a closing newline, or the last row.
            let tile = self.tiles.last()?;
            let end = tile.start + tile.preview.end;
            if tile.tail_caret(end).is_some() && local_y >= tile.y + tile.tail {
                return Some(end);
            }
            return tile.buffer.hit(x - rect.x as f32 - tile.inset, local_y - tile.y).map(|cursor| tile.source_cursor(cursor));
        };
        // In the gap above a paragraph, its first row, at the same column.
        tile.buffer
            .hit(x - rect.x as f32 - tile.inset, (local_y - tile.y).max(0.))
            .map(|cursor| tile.source_cursor(cursor))
    }
    pub fn motion(
        &mut self,
        doc: &mut Document,
        blocks: &BlockIndex,
        settings: &Settings,
        fonts: &mut FontSystem,
        motion: Motion,
        extend: bool,
    ) {
        let Some(rect) = self.rect else {
            return;
        };
        let down = matches!(motion, Motion::Down | Motion::PageDown);
        for attempt in 0..2 {
            let position = self.caret_at(doc.cursor);
            if let Some((x, y)) = position {
                let step = settings.font_size * settings.line_height;
                // The column is kept only while Up and Down follow each other.
                let column = match self.desired_x {
                    Some((column, at)) if at == doc.cursor => column,
                    _ => x as i32,
                };
                // Aim at the middle of the row above or below, wherever paragraph gaps put it.
                let rows = self.screen_rows();
                let here = rows.iter().rposition(|row| row.1 <= y + 0.5);
                let next = here.and_then(|i| if down { rows.get(i + 1) } else { i.checked_sub(1).and_then(|i| rows.get(i)) });
                if let Some(&(_, top)) = next.filter(|row| row.1 + step * 0.5 < rect.height as f32) {
                    if let Some(source) = self.hit(rect.x as f32 + column as f32, rect.y as f32 + top + step * 0.5) {
                        doc.select(source, extend);
                    }
                    self.desired_x = Some((column, doc.cursor));
                    return;
                }
            }
            if attempt == 0 {
                self.scroll_by(doc, blocks, settings, fonts, if down { 4 } else { -4 });
                self.layout(doc, blocks, settings, fonts, rect);
            }
        }
        doc.select(if down { doc.text.len_chars() } else { 0 }, extend);
    }
    /// Where each row on screen starts in the text, and its top.
    fn screen_rows(&self) -> Vec<(usize, f32)> {
        let mut rows: Vec<(usize, f32)> = self.tiles.iter().flat_map(|tile| tile.rows().map(move |(at, top)| (at, tile.y + top))).collect();
        rows.dedup_by_key(|row| row.0);
        rows
    }
    /// How many rows a Page Up or Page Down moves: a screenful, less two rows kept for context.
    pub fn page(&self, settings: &Settings) -> i32 {
        let (Some(rect), line_height) = (self.rect, settings.font_size * settings.line_height) else { return 1 };
        let whole = self.screen_rows().iter().filter(|(_, top)| top + line_height <= rect.height as f32).count();
        (whole as i32 - 2).max(1)
    }
    /// Scrolls down by rows of text, or back up through the positions scrolled down from.
    pub fn scroll(&mut self, doc: &Document, rows: i32) {
        self.shift = 0.;
        if rows > 0 {
            for (start, _) in self.screen_rows().into_iter().skip(1).take(rows as usize) {
                self.history.push(self.top);
                self.top = start;
            }
            if self.history.len() > 4096 {
                self.history.drain(..2048);
            }
        } else {
            for _ in 0..-rows {
                if let Some(top) = self.history.pop() {
                    self.top = top.min(doc.text.len_chars());
                }
            }
        }
    }
    /// Scrolls by rows of text in either direction. Going up where no earlier position is
    /// remembered (after a jump), the paragraphs above are laid out to find where their rows start.
    pub fn scroll_by(&mut self, doc: &Document, blocks: &BlockIndex, settings: &Settings, fonts: &mut FontSystem, rows: i32) {
        self.shift = 0.;
        if rows >= 0 || !self.history.is_empty() {
            return self.scroll(doc, rows);
        }
        let mut left = (-rows) as usize;
        while left > 0 && self.top > 0 {
            let top = self.top.min(doc.text.len_chars());
            let line = doc.text.char_to_line(top);
            let line_start = doc.text.line_to_char(line);
            let from = if top > line_start { line_start } else { doc.text.line_to_char(line - 1) };
            if top - from > FAR {
                // An enormous line: its start is too far away to lay out from, so estimate.
                self.top = top.saturating_sub(left * 70).max(from);
                return;
            }
            let above = self.rows_between(doc, blocks, settings, fonts, from, top);
            let take = left.min(above.len());
            // A paragraph with no rows is a hidden note: step over it.
            self.top = if take == 0 { from } else { above[above.len() - take] };
            left -= take;
        }
    }
    /// Shows `position` a quarter of the way down the view, so the text above it stays in sight.
    /// With `glide`, the view starts a few rows short of that place; the returned tops, taken from
    /// the end, bring it there.
    pub fn show_below_top(&mut self, doc: &Document, blocks: &BlockIndex, settings: &Settings, fonts: &mut FontSystem, position: usize, glide: bool) -> Vec<usize> {
        const STEP: usize = 3;
        const STEPS: usize = 4;
        let old = self.top;
        let quarter = (self.page(settings) + 2) / 4;
        self.history.clear();
        self.top = position;
        self.scroll_by(doc, blocks, settings, fonts, -quarter);
        let target = self.top;
        if !glide || target == old {
            return Vec::new();
        }
        let mut frames = vec![target];
        if target > old {
            for _ in 0..STEPS {
                self.scroll_by(doc, blocks, settings, fonts, -(STEP as i32));
                if self.top <= old {
                    break;
                }
                frames.push(self.top);
            }
        } else {
            let last = doc.text.len_lines().min(doc.text.char_to_line(target) + STEP * STEPS + 1);
            let end = if last < doc.text.len_lines() { doc.text.line_to_char(last) } else { doc.text.len_chars() };
            let below = self.rows_between(doc, blocks, settings, fonts, target, end);
            frames.extend(below.into_iter().filter(|row| *row > target && *row < old).step_by(STEP).skip(1).take(STEPS));
        }
        self.top = frames.pop().unwrap_or(target);
        frames
    }
    /// The text of every tile on screen with where it starts and whether it opens inside a block
    /// note: what the spell checker needs.
    pub fn spell_chunks(&self) -> Vec<(usize, String, bool)> {
        self.tiles.iter().filter(|t| !t.preview.hidden).map(|t| (t.start, t.source.clone(), t.initial.in_block)).collect()
    }
    /// Where the caret is on screen, relative to the editor's rectangle.
    pub fn caret_at(&self, cursor: usize) -> Option<(f32, f32)> {
        // A caret on a line boundary belongs to two tiles; either may be the one that shows it.
        let mut owners = self.tiles.iter().filter(|t| t.owns(cursor) && !t.preview.hidden);
        owners.clone().find_map(|t| t.caret(cursor)).or_else(|| owners.find_map(|t| t.tail_caret(cursor)))
    }
    /// The pixel column of the caret's left edge, for a caret at `x`. Fonts kern punctuation
    /// tightly (a period before a closing quote) and leave the ink off-centre in the space between
    /// characters, so the two-pixel bar is centred in the gap between the ink on either side
    /// instead, and kept a pixel clear of the ink on a side whose other neighbour is a space or
    /// the row's end. It never strays more than three pixels from `x`.
    fn caret_left(&mut self, cursor: usize, x: f32, fonts: &mut FontSystem) -> i32 {
        let cache = self.ink.get_or_insert_with(cosmic_text::SwashCache::new);
        let owners = self.tiles.iter().filter(|t| t.owns(cursor) && !t.preview.hidden);
        let tile = owners.clone().find(|t| t.caret(cursor).is_some()).or_else(|| owners.clone().next());
        let (before, after) = tile.map_or((None, None), |t| t.ink_beside(cursor, fonts, cache));
        let centre = match (before, after) {
            (Some(right), Some(left)) => (right + left) / 2.,
            (Some(right), None) => x.max(right + 2.),
            (None, Some(left)) => x.min(left - 2.),
            (None, None) => x,
        };
        // At the start of a row it does not go past the text's edge.
        (centre.clamp(x - 3., x + 3.).max(1.) - 1.).round() as i32
    }
    /// The caret as drawn, from the tile that shows it: its left edge, top and height.
    fn caret_bar(&self, cursor: usize) -> Option<(f32, f32, f32)> {
        // An empty row has no glyphs to measure: it takes the height of the text around it.
        let size = self.tiles.first().map_or(18., |t| t.buffer.metrics().font_size);
        let fallback = self.tiles.iter().find_map(|t| t.glyph_height(&[])).unwrap_or(size * 1.15);
        let mut owners = self.tiles.iter().filter(|t| t.owns(cursor) && !t.preview.hidden);
        owners
            .clone()
            .find_map(|t| t.caret(cursor).and_then(|_| t.caret_bar(cursor, fallback)))
            .or_else(|| owners.find_map(|t| t.caret_bar(cursor, fallback)))
    }
    /// Asks for the caret to be brought into view the next time the text is laid out.
    pub fn ensure_cursor(&mut self, _doc: &Document) {
        self.reveal = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;
    thread_local! {
        // The fonts the app has: the editor's default face is the bundled Libertinus Serif.
        static FONTS: std::cell::RefCell<FontSystem> =
            std::cell::RefCell::new(FontSystem::new_with_locale_and_db("en-US".into(), crate::platform::fallback_fonts()));
    }
    fn view(text: &str, cursor: usize, width: u32, edit: impl FnOnce(&mut Settings)) -> (EditorView, Document) {
        let mut doc = Document::new(Rope::from_str(text));
        doc.select(cursor.min(doc.text.len_chars()), false);
        let mut blocks = BlockIndex::default();
        let marker = Marker::default();
        blocks.update(&doc.text, 0, &marker);
        // The tests measure unindented text unless they ask for an indent.
        let mut settings = Settings { indent: 0, ..Settings::default() };
        edit(&mut settings);
        let mut view = EditorView::default();
        view.configure(&settings, "* * *");
        let rect = Rect { x: 0, y: 0, width, height: 4000 };
        FONTS.with(|fonts| view.layout(&doc, &blocks, &settings, &mut fonts.borrow_mut(), rect));
        (view, doc)
    }
    fn shown(view: &EditorView) -> String {
        view.tiles.iter().map(|t| t.preview.text.clone()).collect()
    }

    #[test]
    fn markers_hide_off_the_cursor_line_and_notes_follow_the_settings() {
        let text = "A *bold* start\nSecond $$ aside $$ line\n#\n$$ whole note\nEnd\n";
        let (v, _) = view(text, 5, 800, |_| {});
        let s = shown(&v);
        assert!(s.contains("A *bold* start"), "emphasis holding the caret shows its markers: {s}");
        assert!(shown(&view(text, 0, 800, |_| {}).0).contains("A bold start"), "other emphasis stays hidden");
        assert!(s.contains("Second aside line") && s.contains("* * *") && s.contains("whole note"), "{s}");
        let (v, _) = view(text, 0, 800, |s| s.hide_notes = true);
        let s = shown(&v);
        assert!(s.contains("Second line") && !s.contains("whole note"), "{s}");
        assert_eq!(v.tiles.iter().filter(|t| t.height == 0.0).count(), 1, "the note-only line takes no room");
        // The preview is the text as exported: no notes unless the setting keeps them.
        let (v, _) = view(text, 0, 800, |s| s.preview = true);
        assert!(!shown(&v).contains("whole note") && !shown(&v).contains("aside"), "{}", shown(&v));
        let (v, _) = view(text, 0, 800, |s| {
            s.preview = true;
            s.preview_notes = true;
        });
        assert!(shown(&v).contains("aside") && shown(&v).contains("whole note"), "{}", shown(&v));
        let (v, _) = view(text, 0, 800, |s| {
            s.show_markers = true;
            s.edit_scene_names = true;
        });
        assert!(shown(&v).contains("$$ whole note") && shown(&v).contains("#"));
        // With scene names locked a hash separator stays a symbol, markers or not.
        let (v, _) = view(text, 0, 800, |s| s.show_markers = true);
        assert!(shown(&v).contains("* * *") && !shown(&v).contains("#"), "{}", shown(&v));
    }

    #[test]
    fn the_caret_stands_on_the_baseline_beside_the_letters() {
        // Tall rows leave room above and below the text; the caret spans the text, not the room.
        for line_height in [1.2, 1.6, 2.5] {
            let (v, _) = view("Ha(b)c\n\n", 3, 800, |s| {
                s.font_size = 36.;
                s.line_height = line_height;
            });
            let run = v.tiles[0].buffer.layout_runs().next().unwrap();
            let (x, top, height) = v.caret_bar(3).unwrap();
            assert_eq!(x, v.caret_at(3).unwrap().0);
            assert!(top < run.line_y - 0.75 * 36. && top > run.line_y - 36., "{line_height}: top {top}, baseline {}", run.line_y);
            let bottom = top + height;
            assert!(bottom > run.line_y + 0.15 * 36. && bottom < run.line_y + 0.35 * 36., "{line_height}: bottom {bottom}, baseline {}", run.line_y);
            // On the empty row at the end, the same height in the same place within the row.
            let end = "Ha(b)c\n\n".len();
            let (_, row) = v.caret_at(end).unwrap();
            let (_, empty_top, empty_height) = v.caret_bar(end).unwrap();
            assert!((empty_height - height).abs() < 0.5 && (empty_top - row - (top - run.line_top)).abs() < 0.5, "{line_height}: {empty_top} {empty_height} on the row at {row}; text {top} {height} line_top {}", run.line_top);
        }
    }
    #[test]
    fn the_caret_keeps_clear_of_the_ink_beside_it() {
        // Libertinus kerns a period and a closing quote tightly: the caret sits in the gaps of the
        // ink, not on the kerned boundaries.
        let text = "s newborn.\u{201d}\n";
        for at in [9, 11, 0, 2] {
            let (mut v, _) = view(text, at, 800, |s| s.font_size = 36.);
            let (x, ..) = v.caret_bar(at).unwrap();
            let (left, ink) = FONTS.with(|f| {
                let fonts = &mut f.borrow_mut();
                let left = v.caret_left(at, x, fonts);
                let mut ink = vec![false; 400];
                let mut cache = cosmic_text::SwashCache::new();
                v.tiles[0].buffer.draw(fonts, &mut cache, cosmic_text::Color::rgb(255, 255, 255), |x, _, w, _, c| {
                    for col in x..x + w as i32 {
                        if c.a() > 60 && (0..400).contains(&col) {
                            ink[col as usize] = true;
                        }
                    }
                });
                (left, ink)
            });
            assert!(left >= 0 && (x - (left as f32 + 1.)).abs() <= 3.5, "at {at}: caret at {left} for {x}");
            let covered: Vec<_> = (left..left + 2).filter(|c| ink[*c as usize]).collect();
            let beside = FONTS.with(|f| v.tiles[0].ink_beside(at, &mut f.borrow_mut(), &mut cosmic_text::SwashCache::new()));
            assert!(covered.is_empty(), "at {at}: the caret at {left}..{} covers ink at {covered:?}; x {x}, ink beside {beside:?}, ink {:?}", left + 2, (left - 6..left + 8).map(|c| (c, ink[c as usize])).collect::<Vec<_>>());
        }
        // At the end of the text a column of background stays between the quote and the caret.
        let (mut v, _) = view(text, 11, 800, |s| s.font_size = 36.);
        let (x, ..) = v.caret_bar(11).unwrap();
        let (before, _) = FONTS.with(|f| v.tiles[0].ink_beside(11, &mut f.borrow_mut(), &mut cosmic_text::SwashCache::new()));
        let left = FONTS.with(|f| v.caret_left(11, x, &mut f.borrow_mut()));
        assert!(left as f32 >= before.unwrap() + 1., "caret at {left}, ink to {before:?}");
    }
    #[test]
    fn justification_does_not_widen_the_indent() {
        // A short first row with room to spare: the justified row stretches its word spaces only.
        let text = "Her internal tribulations were promptly interrupted when the herald announced the arrival of the main guest.\n";
        let first_word = |justify: bool| {
            let (v, _) = view(text, 200, 300, |s| {
                s.indent = 3;
                s.justify = justify;
            });
            let run = v.tiles[0].buffer.layout_runs().next().unwrap();
            let h = run.glyphs.iter().find(|g| &run.text[g.start..g.end] == "H").unwrap();
            let last = run.glyphs.last().unwrap();
            (h.x, last.x + last.w)
        };
        let ((ragged, _), (justified, right)) = (first_word(false), first_word(true));
        assert!((ragged - 27.).abs() < 1.5, "three en spaces at 18 px: {ragged}");
        assert!((justified - ragged).abs() < 0.5, "indent {ragged} ragged, {justified} justified");
        assert!(right > 295., "the justified row still reaches the right edge: {right}");
    }
    #[test]
    fn raw_view_indents_every_paragraph_the_first_too() {
        let text = "First *one*\nSecond\n\n> A letter. <\n";
        let (v, _) = view(text, 14, 800, |s| s.indent = 3);
        let indent = prose::INDENT.repeat(3);
        assert_eq!(v.tiles[0].preview.text, format!("{indent}First one\n"));
        assert_eq!(v.tiles[1].preview.text, format!("{indent}Second\n"));
        assert!(!shown(&v).contains(&format!("{indent}A letter")), "a set-off block is not indented: {}", shown(&v));
        // The caret at a paragraph's start sits after the indent.
        let (unindented, _) = view(text, 14, 800, |_| {});
        assert!(v.caret_at(0).unwrap().0 > unindented.caret_at(0).unwrap().0 + 10.);
        // So does the caret on a new, empty line.
        let text = "First\n\n";
        let (v, _) = view(text, 6, 800, |s| s.indent = 3);
        let (unindented, _) = view(text, 6, 800, |_| {});
        assert!(v.caret_at(6).unwrap().0 > unindented.caret_at(6).unwrap().0 + 10., "{:?} vs {:?}", v.caret_at(6), unindented.caret_at(6));
    }

    #[test]
    fn set_off_blocks_hide_their_marks_and_are_set_in() {
        let text = "> Dreams are made.\n— W. S. <\n\nProse here.\n> A letter. <\nMore.\n";
        let (v, _) = view(text, 30, 800, |_| {});
        assert!(shown(&v).starts_with("Dreams are made.\n— W. S.\n") && shown(&v).contains("\nA letter.\n"), "{}", shown(&v));
        let x = |at: usize| v.caret_at(at).unwrap().0;
        assert!(x(2) == 96. && x(2) > x(44) && x(44) > x(30) && x(30) == 0., "epigraph {}, extract {}, prose {}", x(2), x(44), x(30));
        assert!(x(19) > 600. && x(19) < 704., "the attribution is set to the right of the block: {}", x(19));
        let rows = |v: &EditorView, n: usize| v.tiles[n].buffer.layout_runs().next().unwrap().line_height;
        assert!(rows(&v, 0) < rows(&v, 3), "an epigraph is in smaller type");
        // A click lands on the character under it, and the line being edited shows its mark.
        let (ex, ey) = v.caret_at(4).unwrap();
        assert_eq!(v.hit(ex + 1., ey + 2.), Some(4));
        assert!(shown(&view(text, 3, 800, |_| {}).0).starts_with("> Dreams are made.\n— W. S.\n"));
        assert!(shown(&view(text, 22, 800, |_| {}).0).starts_with("Dreams are made.\n— W. S. <\n"));
        // A block that is not closed is plain text.
        let (open, _) = view("> Not closed.\nMore.\n", 16, 800, |_| {});
        assert!(shown(&open).starts_with("> Not closed.") && open.caret_at(0).unwrap().0 == 0.);
    }

    #[test]
    fn the_editor_and_the_export_set_the_same_lines_off_the_same_way() {
        let pieces = ["> a", "b", "c <", "> d <", "", "###newscene###", "## n ##", ">", "<", "— e", "— f <"];
        let mut seed = 0xd1b54a32d192ed03u64;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let view = EditorView::default();
        for round in 0..400 {
            let lines: Vec<&str> = (0..10).map(|_| pieces[pick(pieces.len())]).collect();
            let doc = Document::new(Rope::from_str(&(lines.join("\n") + "\n")));
            let mut blocks = BlockIndex::default();
            blocks.update(&doc.text, 0, &view.marker);
            let export = prose::quote_lines(&lines);
            for (l, line) in lines.iter().enumerate().filter(|(_, line)| !line.is_empty()) {
                assert_eq!(view.quote_for(&doc, &blocks, l).map(|(quote, ..)| quote), export[l], "round {round}, line {l} {line:?} of {lines:?}");
            }
        }
    }

    #[test]
    fn preview_shows_the_finished_text_and_indents_like_the_export() {
        let text = "First *one*\nSecond\n***\nAfter break\nThird\n";
        let preview = |s: &mut Settings| {
            s.preview = true;
            s.preview_indent = 4;
        };
        let (v, doc) = view(text, 0, 800, preview);
        let shown: Vec<&str> = v.tiles.iter().map(|t| t.preview.text.as_str()).collect();
        let indent = prose::INDENT.repeat(4);
        // The cursor line shows no markers, and a chapter start is flush.
        assert_eq!(shown[0], "First one\n");
        assert_eq!(shown[1], format!("{indent}Second\n"));
        assert!(shown[2].contains("* * *") && !shown[2].starts_with('\u{2002}'));
        assert_eq!(shown[3], "After break\n");
        assert_eq!(shown[4], format!("{indent}Third\n"));
        // Without the "flush" rule every paragraph is indented.
        let (v, _) = view(text, 0, 800, |s| {
            preview(s);
            s.preview_flush = false;
        });
        assert_eq!(v.tiles[0].preview.text, format!("{indent}First one\n"));
        // The caret at the start of an indented paragraph sits after the indent, and it maps back.
        let second = text.find("Second").unwrap();
        let (v, _) = view(text, second, 800, preview);
        let (x, _) = v.caret_at(second).unwrap();
        let (flush, _) = v.caret_at(0).unwrap();
        let (inside, _) = v.caret_at(second + 3).unwrap();
        assert!(x > flush + 10., "caret after the indent: {x} vs {flush}; three letters in: {inside}; {:?}", v.tiles[1].buffer.layout_runs().next().map(|r| r.glyphs.iter().map(|g| (g.start, g.end, g.x, g.w)).collect::<Vec<_>>()));
        assert_eq!(v.hit(x + 1., v.caret_at(second).unwrap().1 + 3.), Some(second));
        // Raw view is untouched by the preview settings.
        let (raw, _) = view(text, 8, 800, |s| s.preview_indent = 4);
        assert_eq!(raw.tiles[1].preview.text, "Second\n");
        assert_eq!(raw.tiles[0].preview.text, "First *one*\n");
        let _ = doc;
    }

    #[test]
    fn caret_shows_on_the_empty_line_after_enter() {
        for text in ["Hello\n", "Hello\n\n", "Hello\nWorld\n", "Hello\r\n"] {
            let end = text.chars().count();
            let (v, doc) = view(text, end, 600, |_| {});
            assert_eq!(doc.cursor, end);
            let (_, y) = v.caret_at(end).unwrap_or_else(|| panic!("no caret at the end of {text:?}"));
            let (_, above) = v.caret_at(0).unwrap();
            assert!(y > above, "caret drops below the first line for {text:?}");
        }
    }

    #[test]
    fn every_cursor_position_lays_out_and_hit_tests() {
        let text = "Ünï *cödé* 日本語 $$ x\n\n$$$\nblock\n$$$\n***\n";
        for cursor in 0..=text.chars().count() {
            let (v, _) = view(text, cursor, 300, |_| {});
            v.hit(10., 10.);
            assert!(!v.tiles.is_empty());
        }
    }

    /// Words of uneven length, so that rows break in different places wherever a chunk starts.
    fn uneven(words: usize) -> String {
        (0..words).map(|i| &"abcdefghijkl"[..1 + (i * 7 + i / 5) % 11]).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_long_paragraph_wraps_as_if_it_were_shaped_in_one_piece() {
        let text = uneven(700);
        let (v, _) = view(&text, 0, 600, |_| {});
        assert!(v.tiles.len() > 3, "the paragraph spans several chunks");
        let settings = Settings::default();
        let marker = Marker::default();
        let options = prose::Options { marker: &marker, show_markers: false, hide_notes: false, scene_symbol: "* * *", indent: 0, caret: None, lock_scenes: false, quote: None, quote_open: false, quote_close: false };
        let whole = prose::present(&text, 0, Some(0), Initial { in_block: false, in_line_note: false }, options);
        let expected: Vec<usize> = FONTS.with(|fonts| {
            shape(&whole, Wrap::WordOrGlyph, 600., false, settings.font_size, &settings, &mut fonts.borrow_mut())
                .layout_runs()
                .map(|run| whole.source_at(run.glyphs.iter().map(|g| g.start).min().unwrap_or(0)))
                .collect()
        });
        let rows = v.screen_rows();
        assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), expected);
        let line_height = settings.font_size * settings.line_height;
        for pair in rows.windows(2) {
            assert!((pair[1].1 - pair[0].1 - line_height).abs() < 0.01, "rows are evenly spaced: {pair:?}");
        }
        // Every position has its caret on the row it belongs to, and a click there finds it again.
        for (n, (at, top)) in rows.iter().enumerate() {
            let (x, y) = v.caret_at(*at).unwrap_or_else(|| panic!("no caret at row {n}"));
            assert!((y - top).abs() < 0.01 && x < 1., "row {n} starts at its left edge: {x}, {y} vs {top}");
            assert_eq!(v.hit(1., top + 3.), Some(*at));
        }
    }

    #[test]
    fn scrolling_up_after_a_jump_moves_by_rows() {
        let text = format!("{}

{}
{}
", uneven(300), uneven(40), uneven(500));
        // With the default indent, so that the rows are those an indented paragraph has.
        let settings = Settings::default();
        let (mut v, doc) = view(&text, 0, 600, |s| s.indent = settings.indent);
        let rows: Vec<usize> = v.screen_rows().into_iter().map(|r| r.0).collect();
        let mut blocks = BlockIndex::default();
        blocks.update(&doc.text, 0, &Marker::default());
        let rect = v.rect.unwrap();
        for from in [rows.len() - 2, rows.len() / 2, 30, 4] {
            for step in [1, 3, 20] {
                // A jump leaves no scroll history behind.
                v.top = rows[from];
                v.history.clear();
                FONTS.with(|fonts| {
                    let fonts = &mut fonts.borrow_mut();
                    v.layout(&doc, &blocks, &settings, fonts, rect);
                    v.scroll_by(&doc, &blocks, &settings, fonts, -(step as i32));
                });
                assert_eq!(v.top, rows[from.saturating_sub(step)], "{step} rows up from row {from}");
            }
        }
    }

    #[test]
    fn long_paragraphs_are_cut_at_spaces_and_still_cover_the_text() {
        let words = "lorem ipsum dolor sit amet ".repeat(400);
        let (v, doc) = view(&words, 0, 600, |_| {});
        assert!(v.tiles.len() > 1);
        for pair in v.tiles.windows(2) {
            assert_eq!(pair[0].start + pair[0].end, pair[1].start);
        }
        for t in &v.tiles[..v.tiles.len() - 1] {
            assert!(t.source.ends_with(' '), "{:?}", &t.source[t.source.len().saturating_sub(10)..]);
        }
        assert!(doc.text.len_chars() > 10_000);
    }
}
