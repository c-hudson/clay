//! The input line (index.html `#input-container`): the world's prompt, then the text being
//! typed, drawn and edited here rather than by a widget, so the editing keys, the input
//! method and the prompt all work on the one model (`core::input::Editor`).
//!
//! As the GUI draws it: the container is the output's background with 2px 4px padding;
//! the prompt sits beside the text, centred; the text area is `input_height` rows of
//! 1.2em tall (style.css `#input`: line-height 1.0, 2px padding, a white caret), and
//! scrolls to keep the caret in view. A password prompt (`echo_masked`) shows a dot per
//! character.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Styled, TextRun,
    UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use super::ClayView;
use super::fonts::Fonts;
use super::output::{hsla, text_runs};
use crate::native_gui::core::style::{Rgb, Run, StyledLine, style_line};

/// The caret blinks (on and off this long) for a while after the last edit, then stays
/// on, as GTK's does - a caret blinking forever would redraw the window twice a second.
const BLINK: Duration = Duration::from_millis(500);
const BLINK_FOR: Duration = Duration::from_secs(10);
/// `#input`'s padding.
const PAD: f32 = 2.0;

/// One row of the text as last laid out: where it is, and each character boundary in it
/// (byte offset in the editor's text, window x), the row's end included.
#[derive(Clone, Debug, Default)]
pub struct InputRow {
    pub top: f32,
    pub stops: Vec<(usize, f32)>,
}

/// What the last frame laid out, for the mouse, the input method and the up/down keys.
#[derive(Default)]
pub struct InputLayout {
    /// The first row shown.
    pub scroll: usize,
    /// Every row, the hidden ones with their tops above or below the box.
    pub rows: Vec<InputRow>,
    pub row_h: f32,
    pub bounds: Bounds<Pixels>,
}

pub type InputHandle = Rc<RefCell<InputLayout>>;

impl InputRow {
    /// The offset on this row nearest window x.
    fn nearest(&self, x: f32) -> Option<usize> {
        let k = self.stops.windows(2).position(|w| x < (w[0].1 + w[1].1) / 2.0).unwrap_or(self.stops.len().saturating_sub(1));
        self.stops.get(k).map(|s| s.0)
    }
}

/// A place in the lines sent above the field: a line of them (`sent_lines`, every entry's
/// lines in order) and a byte in its drawn text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct SentPos {
    pub line: usize,
    pub at: usize,
}

/// The moving end of a selection begun on the lines sent: still on them, or carried down
/// into the field, whose own selection (from its start) then shows that part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SentHead {
    Sent(SentPos),
    Field(usize),
}

/// A selection begun on the lines sent above the field (user report 2026-12-15: text shown
/// in the input area but not on the line being typed couldn't be selected, so it couldn't
/// be copied). `anchor` is what the press took: a place, or a word or a whole line on a
/// double or triple click. Copied with Ctrl+C or the input's menu, never cut: the lines
/// sent are only shown. Any edit or caret move in the field ends it (`input_touched`), and
/// so does any change to the lines sent (`InputState::sent_changed`).
#[derive(Clone, Copy, Debug)]
pub struct SentSelection {
    pub anchor: (SentPos, SentPos),
    pub head: SentHead,
    pub dragging: bool,
}

impl SentSelection {
    /// Its part on the lines sent, in order; `end_of_sent` is where they end, for a head
    /// carried into the field.
    fn sent_range(&self, end_of_sent: SentPos) -> (SentPos, SentPos) {
        match self.head {
            SentHead::Field(_) => (self.anchor.0, end_of_sent),
            SentHead::Sent(h) => (self.anchor.0.min(h), self.anchor.1.max(h)),
        }
    }
}

/// The rows of the lines sent as last painted (`paint_sent`): each one's line and stops.
#[derive(Default)]
pub struct SentLayout {
    pub rows: Vec<(usize, InputRow)>,
}

impl SentLayout {
    /// The place nearest window point (x, y) on the rows shown.
    fn hit(&self, x: f32, y: f32) -> Option<SentPos> {
        let first = self.rows.first()?;
        let (line, row) = if y < first.1.top { first } else { self.rows.iter().rev().find(|(_, r)| y >= r.top).unwrap_or(first) };
        row.nearest(x).map(|at| SentPos { line: *line, at })
    }
}

/// The text between two places in the lines sent, a line break between lines.
fn sent_text(lines: &[StyledLine], from: SentPos, to: SentPos) -> String {
    let mut out = String::new();
    let count = (to.line + 1).saturating_sub(from.line);
    for (k, line) in lines.iter().enumerate().skip(from.line).take(count) {
        let text = &line.text;
        let clamp = |mut at: usize| {
            at = at.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        let a = if k == from.line { clamp(from.at) } else { 0 };
        let b = if k == to.line { clamp(to.at) } else { text.len() };
        if k > from.line {
            out.push('\n');
        }
        if a < b {
            out.push_str(&text[a..b]);
        }
    }
    out
}

impl InputLayout {
    /// The row holding text offset `at` (the one it ends, when it ends a row).
    fn row_of(&self, at: usize) -> Option<usize> {
        let fits = |r: &InputRow| r.stops.first().is_some_and(|s| s.0 <= at) && r.stops.last().is_some_and(|s| s.0 >= at);
        let k = self.rows.iter().position(fits)?;
        // At a wrap point the next row starts with it: prefer that row.
        match self.rows.get(k + 1) {
            Some(next) if next.stops.first().is_some_and(|s| s.0 == at) && self.rows[k].stops.last().is_some_and(|s| s.0 == at) => {
                Some(k + 1)
            }
            _ => Some(k),
        }
    }

    pub fn x_of(&self, at: usize) -> Option<f32> {
        let r = &self.rows[self.row_of(at)?];
        r.stops.iter().find(|s| s.0 == at).or(r.stops.last()).map(|s| s.1)
    }

    /// The text offset nearest window point (x, y).
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let first = self.rows.first()?;
        let row = if y < first.top { first } else { self.rows.iter().rev().find(|r| y >= r.top).unwrap_or(first) };
        row.nearest(x)
    }

    /// The offset one row up (or down) at the same x: `None` past the first (last) row.
    pub fn vertical(&self, at: usize, down: bool) -> Option<usize> {
        let k = self.row_of(at)?;
        let x = self.x_of(at)?;
        let target = if down { k.checked_add(1).filter(|&t| t < self.rows.len())? } else { k.checked_sub(1)? };
        let r = &self.rows[target];
        r.stops.iter().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map(|s| s.0)
    }
}

/// What a frame of the text area needs.
struct Field {
    text: String,
    cursor: usize,
    selection: Option<Range<usize>>,
    marked: Option<Range<usize>>,
    misspelled: Vec<Range<usize>>,
    masked: bool,
    font_size: f32,
    /// One row's height: the font size times the "Input Ht" setting.
    row_h: f32,
    fonts: Fonts,
    fg: Rgb,
    selection_bg: Rgb,
    caret: bool,
    rows_shown: usize,
    /// The space above the first row: `PAD`, or none while sent lines sit above the field
    /// (`input_bar`), whose rows then follow theirs with no gap.
    top_pad: f32,
    layout: InputHandle,
    focus: FocusHandle,
    view: gpui::Entity<ClayView>,
}

/// One grapheme as drawn: its bytes in the text and in the drawn string.
struct Unit {
    text: Range<usize>,
    shown: Range<usize>,
}

/// The string drawn for `text`: a dot per character for a password, control characters
/// as their control pictures (`input::display_control_char`), line breaks kept.
fn drawn(text: &str, masked: bool) -> (String, Vec<Unit>) {
    let mut out = String::with_capacity(text.len());
    let mut units = Vec::new();
    for (i, g) in text.grapheme_indices(true) {
        let start = out.len();
        if g == "\n" || g == "\r\n" {
            out.push('\n');
        } else if masked {
            out.push('•');
        } else {
            out.extend(g.chars().map(crate::input::display_control_char));
        }
        units.push(Unit { text: i..i + g.len(), shown: start..out.len() });
    }
    (out, units)
}

fn plain_run(len: usize, fg: Rgb) -> Run {
    Run { len, fg, bg: None, bold: false, italic: false, underline: false, blink: false, link: false, cell: None, emoji: None, target: None }
}

/// Text runs for a row of the drawn string, the composing text underlined, misspelled
/// words with a red wavy line.
fn row_runs(row: &str, at: usize, base: &[TextRun], f: &Field, units: &[Unit]) -> Vec<TextRun> {
    // `base` covers the whole logical line; cut out this row's part.
    let mut runs: Vec<TextRun> = Vec::new();
    let mut pos = 0;
    for r in base {
        let (s, e) = (pos.max(at), (pos + r.len).min(at + row.len()));
        pos += r.len;
        if s < e {
            let mut sub = r.clone();
            sub.len = e - s;
            runs.push(sub);
        }
    }
    // Underlines, split at their edges, in the drawn string's offsets.
    let to_shown = |t: usize| units.iter().find(|u| u.text.start >= t).map_or_else(|| units.last().map_or(0, |u| u.shown.end), |u| u.shown.start);
    let mut marks: Vec<(Range<usize>, UnderlineStyle)> = Vec::new();
    if let Some(m) = &f.marked {
        marks.push((to_shown(m.start)..to_shown(m.end), UnderlineStyle { thickness: px(1.0), color: Some(hsla(f.fg)), wavy: false }));
    }
    if !f.masked {
        for w in &f.misspelled {
            marks.push((to_shown(w.start)..to_shown(w.end), UnderlineStyle { thickness: px(1.0), color: Some(hsla([0xe0, 0x40, 0x40])), wavy: true }));
        }
    }
    for (range, style) in marks {
        let (s, e) = (range.start.max(at), range.end.min(at + row.len()));
        if s >= e {
            continue;
        }
        let mut out = Vec::new();
        let mut p = at;
        for r in runs {
            let (rs, re) = (p, p + r.len);
            p = re;
            for (a, b, on) in [(rs, s.max(rs).min(re), false), (s.max(rs).min(re), e.max(rs).min(re), true), (e.max(rs).min(re), re, false)] {
                if a < b {
                    let mut piece = r.clone();
                    piece.len = b - a;
                    if on {
                        piece.underline = Some(style);
                    }
                    out.push(piece);
                }
            }
        }
        runs = out;
    }
    runs
}

/// One line of the input's drawn text (no line breaks), in `fg`: its text runs, and the
/// rows it fills at `width` (`core::wrap::wrap_rows`) - the field's wrap, which counting
/// the typed line's rows (`field_rows`) must agree with.
fn wrap_input_line(line: &str, fg: Rgb, font_size: f32, width: f32, fonts: &Fonts, window: &Window) -> (Vec<TextRun>, Vec<Range<usize>>) {
    let styled = StyledLine { text: line.to_string(), runs: vec![plain_run(line.len(), fg)], ..Default::default() };
    wrap_styled(&styled, Some(fg), font_size, width, fonts, window)
}

/// A styled line's text runs - all in `fg` when given, else each in its own run's colour
/// (`text_runs` gives the fonts alone) - and the rows it fills at `width`.
fn wrap_styled(line: &StyledLine, fg: Option<Rgb>, font_size: f32, width: f32, fonts: &Fonts, window: &Window) -> (Vec<TextRun>, Vec<Range<usize>>) {
    let base = if line.text.is_empty() { Vec::new() } else { text_runs(line, fonts, window) };
    let base: Vec<TextRun> = match fg {
        Some(fg) => base.into_iter().map(|mut r| {
            r.color = hsla(fg);
            r
        }).collect(),
        None => {
            let mut at = 0;
            let mut out = Vec::new();
            for run in &line.runs {
                for mut piece in cut_runs(&base, at, run.len) {
                    piece.color = hsla(run.fg);
                    out.push(piece);
                }
                at += run.len;
            }
            out
        }
    };
    let layout = window.text_system().layout_line(&line.text, px(font_size), &base, None);
    let x = |i: usize| f32::from(layout.x_for_index(i));
    let rows = crate::native_gui::core::wrap::wrap_rows(&line.text, &[], width.max(1.0), 0.0, &x);
    (base, rows)
}

/// The rows the typed line fills at `width` (its whole text, not just up to the caret),
/// counted to at most `max`: how much of the input it needs, below the lines sent.
#[allow(clippy::too_many_arguments)]
fn field_rows(text: &str, masked: bool, fg: Rgb, font_size: f32, width: f32, fonts: &Fonts, window: &Window, max: usize) -> usize {
    let (shown, _) = drawn(text, masked);
    let mut rows = 0;
    for line in shown.split('\n') {
        rows += wrap_input_line(line, fg, font_size, width, fonts, window).1.len();
        if rows >= max {
            return max;
        }
    }
    rows.max(1)
}

/// The text of `runs` from byte `at`, `len` bytes long.
fn cut_runs(runs: &[TextRun], at: usize, len: usize) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut pos = 0;
    for r in runs {
        let (s, e) = (pos.max(at), (pos + r.len).min(at + len));
        pos += r.len;
        if s < e {
            let mut sub = r.clone();
            sub.len = e - s;
            out.push(sub);
        }
    }
    out
}

/// A sent line as drawn above the field, one styled line per line of it: its text
/// (`palette.fg`, no prompt - that is the typed line's), control characters as their
/// stand-ins.
fn sent_lines(entry: &crate::input::SentEntry, view: &ClayView) -> Vec<StyledLine> {
    let mut out = vec![StyledLine::default()];
    for (k, part) in entry.text.split('\n').enumerate() {
        let text: String = part.chars().filter(|c| *c != '\r').map(crate::input::display_control_char).collect();
        if k > 0 {
            out.push(StyledLine::default());
        }
        if !text.is_empty() {
            let line = out.last_mut().expect("never empty");
            line.runs.push(plain_run(text.len(), view.palette.fg));
            line.text.push_str(&text);
        }
    }
    out
}

/// What `paint_sent` draws: the lines sent, as styled lines, and how many of their last
/// rows show.
struct Sent {
    lines: Vec<StyledLine>,
    rows: usize,
    font_size: f32,
    row_h: f32,
    fonts: Fonts,
    /// The part of a selection on them, in order.
    sel: Option<(SentPos, SentPos)>,
    selection_bg: Rgb,
    layout: Rc<RefCell<SentLayout>>,
}

/// The last `rows` rows of the lines sent (TF's %cleardone off), wrapped at the input's
/// width, one per row from the top of `bounds`, with a selection on them under the text;
/// the rows are left in `s.layout` for the mouse.
fn paint_sent(bounds: Bounds<Pixels>, s: Sent, window: &mut Window, cx: &mut App) {
    let width = f32::from(bounds.size.width);
    let top0 = f32::from(bounds.origin.y) + PAD;
    let left = f32::from(bounds.origin.x);
    // Each row: its line, where it starts in that line, and the row shaped.
    let mut shaped: Vec<(usize, usize, gpui::ShapedLine)> = Vec::new();
    for (k, line) in s.lines.iter().enumerate().rev() {
        if shaped.len() >= s.rows {
            break;
        }
        let (base, rows) = wrap_styled(line, None, s.font_size, width, &s.fonts, window);
        let mut these: Vec<(usize, usize, gpui::ShapedLine)> = rows
            .iter()
            .map(|r| (k, r.start, window.text_system().shape_line(line.text[r.clone()].to_string().into(), px(s.font_size), &cut_runs(&base, r.start, r.len()), None)))
            .collect();
        these.append(&mut shaped);
        shaped = these;
    }
    let skip = shaped.len().saturating_sub(s.rows);
    let shown: Vec<(usize, usize, gpui::ShapedLine)> = shaped.into_iter().skip(skip).collect();
    let laid: Vec<(usize, InputRow)> = shown
        .iter()
        .enumerate()
        .map(|(k, (line, start, row))| {
            let text = row.text.as_ref();
            let mut stops: Vec<(usize, f32)> = text.char_indices().map(|(o, _)| (start + o, left + f32::from(row.x_for_index(o)))).collect();
            stops.push((start + text.len(), left + f32::from(row.x_for_index(text.len()))));
            (*line, InputRow { top: top0 + k as f32 * s.row_h, stops })
        })
        .collect();
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        if let Some((a, b)) = s.sel {
            for (line, r) in &laid {
                if *line < a.line || *line > b.line {
                    continue;
                }
                let (Some(first), Some(last)) = (r.stops.first(), r.stops.last()) else { continue };
                let from = if *line == a.line { a.at.max(first.0) } else { first.0 };
                let to = if *line == b.line { b.at.min(last.0) } else { last.0 };
                // The line's break is selected too: a little more past its last row.
                let past_end = *line < b.line && s.lines.get(*line).is_some_and(|l| last.0 >= l.text.len());
                if from > to || (from == to && !past_end) {
                    continue;
                }
                let x = |at: usize| r.stops.iter().find(|st| st.0 >= at).map_or(last.1, |st| st.1);
                let (x0, x1) = (x(from), x(to) + if past_end { s.font_size * 0.5 } else { 0.0 });
                window.paint_quad(fill(Bounds::new(point(px(x0), px(r.top)), size(px(x1 - x0), px(s.row_h))), hsla(s.selection_bg)));
            }
        }
        for (k, (_, _, row)) in shown.iter().enumerate() {
            let top = top0 + k as f32 * s.row_h;
            let _ = row.paint(point(bounds.origin.x, px(top)), px(s.row_h), gpui::TextAlign::Left, None, window, cx);
        }
    });
    s.layout.borrow_mut().rows = laid;
}

fn paint_field(bounds: Bounds<Pixels>, f: Field, window: &mut Window, cx: &mut App) {
    window.handle_input(&f.focus, ElementInputHandler::new(bounds, f.view.clone()), cx);
    let fs = px(f.font_size);
    let row_h = f.row_h;
    let inner = Bounds::new(point(bounds.origin.x + px(PAD), bounds.origin.y + px(f.top_pad)), size(bounds.size.width - px(2.0 * PAD), bounds.size.height - px(f.top_pad + PAD)));
    let width = f32::from(inner.size.width).max(1.0);
    let left = f32::from(inner.origin.x);
    let (shown, units) = drawn(&f.text, f.masked);
    let to_text = |s: usize| units.iter().find(|u| u.shown.start >= s).map_or(f.text.len(), |u| u.text.start);

    // Lay out each line, wrap it, and shape each row.
    struct Row {
        line: Arc<gpui::ShapedLine>,
        at: usize,
    }
    let mut rows: Vec<Row> = Vec::new();
    let mut line_start = 0;
    for line in shown.split('\n') {
        let (base, wrapped) = wrap_input_line(line, f.fg, f.font_size, width, &f.fonts, window);
        for r in wrapped {
            let text = &line[r.clone()];
            let runs = row_runs(text, r.start, &base, &f, &units);
            let shaped = window.text_system().shape_line(text.to_string().into(), fs, &runs, None);
            rows.push(Row { line: Arc::new(shaped), at: line_start + r.start });
        }
        line_start += line.len() + 1;
    }

    // Keep the caret's row in view.
    let mut layout = f.layout.borrow_mut();
    let caret_shown = units.iter().find(|u| u.text.start >= f.cursor).map_or(shown.len(), |u| u.shown.start);
    let caret_row = rows.iter().rposition(|r| r.at <= caret_shown && caret_shown <= r.at + r.line.text.len()).unwrap_or(0);
    // Rounded, not floored: the field is whole rows high, but laid out to the device's pixel
    // grid, so two rows can measure 1.99 of them.
    let visible = ((f32::from(inner.size.height) / row_h).round() as usize).max(1).min(f.rows_shown.max(1));
    if caret_row < layout.scroll {
        layout.scroll = caret_row;
    } else if caret_row >= layout.scroll + visible {
        layout.scroll = caret_row + 1 - visible;
    }
    // Never rows hidden above with blank ones below: the field can lose rows to the lines
    // sent above it and get them back (input_bar), and a frame laid out with fewer rows
    // than the next had scrolled the first row away for good.
    layout.scroll = layout.scroll.min(rows.len().saturating_sub(visible));
    let top0 = f32::from(inner.origin.y) - layout.scroll as f32 * row_h;
    layout.row_h = row_h;
    layout.bounds = bounds;
    layout.rows = rows
        .iter()
        .enumerate()
        .map(|(k, r)| {
            let text = r.line.text.as_ref();
            let mut stops: Vec<(usize, f32)> =
                text.char_indices().map(|(o, _)| (to_text(r.at + o), left + f32::from(r.line.x_for_index(o)))).collect();
            stops.push((to_text(r.at + text.len()), left + f32::from(r.line.x_for_index(text.len()))));
            stops.dedup_by_key(|s| s.0);
            InputRow { top: top0 + k as f32 * row_h, stops }
        })
        .collect();
    let rows_laid = layout.rows.clone();
    drop(layout);

    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        // The selection, under the text.
        if let Some(sel) = &f.selection {
            for r in &rows_laid {
                let (Some(first), Some(last)) = (r.stops.first(), r.stops.last()) else { continue };
                let (s, e) = (sel.start.max(first.0), sel.end.min(last.0));
                if s >= e {
                    continue;
                }
                let x = |at: usize| r.stops.iter().find(|st| st.0 >= at).map_or(last.1, |st| st.1);
                window.paint_quad(fill(Bounds::new(point(px(x(s)), px(r.top)), size(px(x(e) - x(s)), px(row_h))), hsla(f.selection_bg)));
            }
        }
        for (k, r) in rows.iter().enumerate() {
            let top = top0 + k as f32 * row_h;
            if top + row_h < f32::from(bounds.origin.y) || top > f32::from(bounds.origin.y + bounds.size.height) {
                continue;
            }
            let _ = r.line.paint(point(px(left), px(top)), px(row_h), gpui::TextAlign::Left, None, window, cx);
        }
        // The caret: 1px, white (`caret-color: #ffffff`).
        if f.caret {
            if let Some(r) = rows_laid.get(caret_row) {
                let x = r.stops.iter().find(|s| s.0 >= f.cursor).or(r.stops.last()).map_or(left, |s| s.1);
                window.paint_quad(fill(Bounds::new(point(px(x), px(r.top)), size(px(1.0), px(row_h))), gpui::white()));
            }
        }
    });
}

impl ClayView {
    /// Whether the caret shows now: on while typing, blinking for a while after, then on.
    fn caret_on(&self) -> bool {
        let idle = self.input.activity.elapsed();
        idle >= BLINK_FOR || (idle.as_millis() / BLINK.as_millis()).is_multiple_of(2)
    }

    /// The tick redraws while the caret blinks.
    pub(super) fn blink(&mut self, cx: &mut Context<Self>) {
        let on = self.caret_on();
        if on != self.input.caret_was {
            self.input.caret_was = on;
            cx.notify();
        }
    }

    /// Something was typed or edited: the caret shows, and blinks again from now, and the
    /// spelling is looked at again.
    pub(super) fn input_touched(&mut self, cx: &mut Context<Self>) {
        // An edit or a caret move in the field ends a selection on the lines sent.
        self.input.sent_sel = None;
        self.input.activity = Instant::now();
        self.input.caret_was = true;
        self.check_spelling();
        cx.notify();
    }

    /// Load the dictionary when spell checking is turned on.
    pub(super) fn spell_settings(&mut self, enabled: bool) {
        if enabled == self.input.speller_on {
            return;
        }
        self.input.speller_on = enabled;
        *self.input.speller.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.input.native = None;
        self.input.misspelled.clear();
        if !enabled {
            return;
        }
        // The system's checker, where there is one.
        self.input.native = super::native_spell::Native::new();
        if self.input.native.is_some() {
            return;
        }
        let slot = self.input.speller.clone();
        std::thread::spawn(move || {
            let checker = crate::spell::SpellChecker::new();
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(checker));
        });
    }

    fn speller(&self) -> Option<Arc<crate::spell::SpellChecker>> {
        self.input.speller.lock().ok().and_then(|s| s.clone())
    }

    fn check_spelling(&mut self) {
        let e = &self.editor;
        let found = if let Some(n) = &self.input.native {
            crate::native_gui::core::spell::misspelled(&e.text, e.cursor, &self.input.misspelled, &|w| n.is_valid(w))
        } else if let Some(sp) = self.speller() {
            crate::native_gui::core::spell::misspelled(&e.text, e.cursor, &self.input.misspelled, &|w| sp.is_valid(w))
        } else {
            return;
        };
        self.input.misspelled = found;
    }

    /// Whether the checker in use knows `word` (with none, every word is fine).
    fn word_is_valid(&self, word: &str) -> bool {
        if let Some(n) = &self.input.native {
            return n.is_valid(word);
        }
        self.speller().is_none_or(|sp| sp.is_valid(word))
    }

    /// What a misspelled word might have been (up to `count`), from whichever checker is
    /// in use.
    fn suggest(&self, word: &str, count: usize) -> Option<Vec<String>> {
        if let Some(n) = &self.input.native {
            return Some(n.suggestions(word, count));
        }
        self.speller().map(|sp| sp.suggestions(word, count))
    }

    /// The input line: the prompt, then the text.
    pub(super) fn input_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let world = self.session.core.current_world();
        let prompt = world.map(|w| w.prompt.clone()).unwrap_or_default();
        let masked = world.is_some_and(|w| w.echo_masked);
        let mono = self.fonts.primary.clone();
        let rows = self.input.rows.clamp(1, 15);
        let row_h = self.input_row_h();
        let height = rows as f32 * row_h + 2.0 * PAD;
        // The lines sent take the top rows, the field the rest: PAD and their rows above,
        // its rows and PAD below, adding up to the same height.
        let sent_rows = self.fit_sent(masked, rows, window);
        let field_h = if sent_rows > 0 { height - PAD - sent_rows as f32 * row_h } else { height };
        // What a screen reader hears the command line hold: never a masked password.
        let input_text = if masked { String::new() } else { self.editor.text.clone() };
        let field = Field {
            text: self.editor.text.clone(),
            cursor: self.editor.cursor,
            selection: self.editor.selection(),
            marked: self.editor.marked.clone(),
            misspelled: self.input.misspelled.clone(),
            masked,
            font_size: self.text_size(),
            row_h,
            fonts: self.fonts.clone(),
            fg: self.palette.fg,
            selection_bg: [self.theme.selection_bg.r, self.theme.selection_bg.g, self.theme.selection_bg.b],
            caret: self.caret_on() && self.focus.is_focused(window),
            rows_shown: rows - sent_rows,
            top_pad: if sent_rows > 0 { 0.0 } else { PAD },
            layout: self.input.layout.clone(),
            focus: self.focus.clone(),
            view: cx.entity(),
        };
        // The input is its own surface, a step up from the output, with a line along its
        // top (the status bar's bottom line is subtle; this one is the medium border).
        let (surface, border) = (self.chrome.tokens.surface, self.chrome.tokens.border);
        let mut bar = div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .px(px(4.0))
            .py(px(2.0))
            .bg(surface)
            .border_t_1()
            .border_color(border)
            .font_family(mono.clone())
            .text_size(px(self.text_size()))
            .line_height(px(row_h))
            .text_color(hsla(self.palette.fg))
            // A right-click anywhere in the input bar opens its menu: the lines sent above
            // the field, the prompt beside it and the edges too, not the field alone.
            .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _w, cx| this.input_menu_at(ev, cx)))
            // The top edge, a few pixels either side of the line: drag it up or down to
            // resize the input (the root's mouse-move and -up carry the drag on, see
            // `input_resize_to`).
            .child(div().id("input-resize").absolute().top(px(-3.0)).left_0().right_0().h(px(7.0)).cursor_ns_resize().on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _w, cx| {
                    this.input.resize_drag = Some((f32::from(ev.position.y), this.input.rows));
                    cx.stop_propagation();
                }),
            ));
        // The lines sent (TF's %cleardone off), the whole width, above the prompt and field.
        // They can be selected and copied, by themselves or on into the field (a press
        // there, a drag on).
        if sent_rows > 0 {
            let lines = self.sent_styled();
            let sel = self.sent_selection_range(&lines);
            let sent = Sent {
                lines,
                rows: sent_rows,
                font_size: self.text_size(),
                row_h,
                fonts: self.fonts.clone(),
                sel,
                selection_bg: [self.theme.selection_bg.r, self.theme.selection_bg.g, self.theme.selection_bg.b],
                layout: self.input.sent_layout.clone(),
            };
            let h = PAD + sent_rows as f32 * row_h;
            bar = bar.child(
                div()
                    .id("input-sent")
                    .w_full()
                    .h(px(h))
                    .flex_shrink_0()
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _w, cx| this.sent_mouse_down(ev, cx)))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _w, cx| this.sent_mouse_move(ev, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _w, _cx| this.input.end_drags()))
                    .child(canvas(|_, _, _| {}, move |bounds, _, window, cx| paint_sent(bounds, sent, window, cx)).size_full()),
            );
        }
        let mut line = div().flex().items_start().w_full();
        // The prompt sits on the field's first row, at its height (the web centres it in
        // the whole input area, so a multi-row input showed it beside the second row).
        if !prompt.is_empty() {
            let styled = style_line(&prompt, &self.palette, &self.unlinked_style());
            let top = if sent_rows > 0 { 0.0 } else { PAD };
            let prompt = div().flex_shrink_0().whitespace_nowrap().mt(px(top)).line_height(px(row_h));
            line = line.child(prompt.child(super::chrome::styled_text(&styled, &mono)));
        }
        bar.child(line.child(
            div()
                .id("input")
                // For a screen reader: the command line, with what is typed as its value; it
                // claims the screen reader's focus while the window's root holds the keys'.
                .role(gpui::accesskit::Role::MultilineTextInput)
                .aria_label("Command")
                .aria_value(input_text)
                .aria_active_descendant()
                .flex_1()
                .min_w_0()
                .h(px(field_h))
                .cursor_text()
                .child(canvas(|_, _, _| {}, move |bounds, _, window, cx| paint_field(bounds, field, window, cx)).size_full())
                .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _w, cx| this.input_mouse_down(ev, cx)))
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _w, cx| this.input_mouse_move(ev, cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _w, _cx| this.input.end_drags())),
        ))
        .into_any_element()
    }

    /// The width the lines sent wrap at: the input bar's, the window's less its padding.
    fn sent_width(&self, window: &Window) -> f32 {
        (f32::from(window.viewport_size().width) - 8.0).max(1.0)
    }

    /// The rows one sent line fills at `width`.
    fn sent_entry_rows(&self, entry: &crate::input::SentEntry, width: f32, window: &Window) -> usize {
        sent_lines(entry, self).iter().map(|l| wrap_styled(l, None, self.text_size(), width, &self.fonts, window).1.len()).sum::<usize>().max(1)
    }

    /// How many rows of the lines sent show above the field this frame, in an input `rows`
    /// high (TF's %cleardone off): as many of their last rows as the typed line leaves room
    /// for. Trimming is for good, as TF scrolls them off, and lines wholly above what shows
    /// are dropped. The console's `InputArea::fit_sent`, app.js `layoutInputArea`.
    fn fit_sent(&mut self, masked: bool, rows: usize, window: &Window) -> usize {
        if self.input.clear_on_send {
            self.input.clear_sent();
        }
        // Lines entered elsewhere join here, where they can be measured.
        if !self.input.arriving_sent.is_empty() {
            let width = self.sent_width(window);
            for entry in std::mem::take(&mut self.input.arriving_sent) {
                self.input.sent_rows += self.sent_entry_rows(&entry, width, window);
                self.input.sent.push_back(entry);
            }
            self.input.sent_changed();
        }
        if self.input.sent.is_empty() {
            self.input.sent_rows = 0;
            return 0;
        }
        let bar_w = self.sent_width(window);
        // The field's width as last painted (the prompt beside it takes the rest).
        let field_w = {
            let layout = self.input.layout.borrow();
            let w = f32::from(layout.bounds.size.width) - 2.0 * PAD;
            if w > 1.0 { w } else { bar_w }
        };
        let live = field_rows(&self.editor.text, masked, self.palette.fg, self.text_size(), field_w, &self.fonts, window, rows + 1);
        let want = self.input.sent_rows.min(rows.saturating_sub(live));
        let (mut got, mut keep) = (0, 0);
        for entry in self.input.sent.iter().rev() {
            if got >= want {
                break;
            }
            got += self.sent_entry_rows(entry, bar_w, window);
            keep += 1;
        }
        self.input.sent_rows = want.min(got);
        let drop = self.input.sent.len() - keep;
        if drop > 0 {
            self.input.sent.drain(..drop);
            self.input.sent_changed();
        }
        self.input.sent_rows
    }

    /// What is typed now, to leave on screen once sent (`keep_sent_line`): the text alone,
    /// never the prompt. A line typed while the world masks echo keeps nothing - an empty
    /// row - and the password is never kept.
    fn sent_entry_now(&self) -> crate::input::SentEntry {
        let masked = self.session.core.current_world().is_some_and(|w| w.echo_masked);
        crate::input::SentEntry::new(if masked { String::new() } else { self.editor.text.clone() })
    }

    /// A line left the input for good: keep it on screen above the next one (TF's
    /// %cleardone off), unless Clear Input on Send.
    fn keep_sent_line(&mut self, entry: crate::input::SentEntry, window: &Window) {
        if self.input.clear_on_send || self.session.core.current_is_live_shell() {
            return;
        }
        self.input.sent_rows += self.sent_entry_rows(&entry, self.sent_width(window), window);
        self.input.sent.push_back(entry);
        self.input.sent_changed();
    }

    /// The input's line height (Settings > Font > Input Ht, web_font_line_height); the
    /// output's rows stay at 1.0.
    pub(super) fn input_row_h(&self) -> f32 {
        let line_height = self.session.core.settings.as_ref().map_or(1.2, |s| s.font_for(crate::font_profile::native_key()).line_height).clamp(0.5, 3.0);
        line_height * self.text_size()
    }

    /// The mouse, dragging the input's top edge, is at window `y` now: a row more for
    /// every row's height it went up.
    pub(super) fn input_resize_to(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some((from_y, from_rows)) = self.input.resize_drag else { return };
        let rows = (from_rows as f32 + (from_y - y) / self.input_row_h()).round().clamp(1.0, 15.0) as usize;
        if rows != self.input.rows {
            self.input.rows = rows;
            cx.notify();
        }
    }

    /// The drag let go: the rows it ended on are saved.
    pub(super) fn input_resize_end(&mut self, cx: &mut Context<Self>) {
        if self.input.resize_drag.take().is_some() {
            self.save_input_rows(cx);
        }
    }

    /// The input `rows` high (1-15), shown and saved (Alt-Up/Down).
    pub(super) fn set_input_rows(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.input.rows = rows.clamp(1, 15);
        self.save_input_rows(cx);
        cx.notify();
    }

    /// Keep the rows shown: they are the `input_height_desktop` setting (this GUI's, the
    /// WebView GUI's and a desktop browser's - the input height is split by interface as
    /// the font sizes are), so they come back at the next start and after `/reload`.
    /// Saved as the font slider saves its size - the settings as the server sent them,
    /// with this one changed.
    fn save_input_rows(&mut self, cx: &mut Context<Self>) {
        let rows = self.input.rows as u16;
        if rows == self.input_height_seen {
            return;
        }
        self.input_height_seen = rows;
        if let Some(s) = self.session.core.settings.as_mut() {
            set_input_height(s, rows);
            let msg = crate::native_gui::core::client::settings_update(s);
            let fx = self.session.send(msg);
            self.after(fx, cx);
        }
    }

    /// The lines sent above the field, one styled line per line of them, as drawn.
    fn sent_styled(&self) -> Vec<StyledLine> {
        self.input.sent.iter().flat_map(|e| sent_lines(e, self)).collect()
    }

    /// The part of a selection on the lines sent, in order, if it holds anything.
    fn sent_selection_range(&self, lines: &[StyledLine]) -> Option<(SentPos, SentPos)> {
        let sel = self.input.sent_sel?;
        let last = lines.len().checked_sub(1)?;
        let (a, b) = sel.sent_range(SentPos { line: last, at: lines[last].text.len() });
        (a < b || matches!(sel.head, SentHead::Field(_))).then_some((a, b))
    }

    /// What a selection begun on the lines sent copies: its text there, then, when it was
    /// carried into the field, a line break and the field's part (never a password's).
    pub(super) fn sent_selection_text(&self) -> Option<String> {
        let sel = self.input.sent_sel?;
        let lines = self.sent_styled();
        let (a, b) = self.sent_selection_range(&lines)?;
        let mut out = sent_text(&lines, a, b);
        if let SentHead::Field(_) = sel.head {
            let masked = self.session.core.current_world().is_some_and(|w| w.echo_masked);
            out.push('\n');
            if !masked {
                out.push_str(self.editor.selected_text().unwrap_or(""));
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// A press on the lines sent: a selection begins there (a word on a double click, the
    /// line on a triple), the output's and the field's go.
    fn sent_mouse_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let hit = self.input.sent_layout.borrow().hit(f32::from(ev.position.x), f32::from(ev.position.y));
        let Some(pos) = hit else { return };
        self.input.menu = None;
        self.select.sel = None;
        let lines = self.sent_styled();
        let text = lines.get(pos.line).map_or("", |l| l.text.as_str());
        let (a, b) = match ev.click_count {
            2 => {
                let w = super::select::word_at(text, pos.at);
                (w.start, w.end)
            }
            n if n >= 3 => (0, text.len()),
            _ => (pos.at, pos.at),
        };
        let cursor = self.editor.cursor;
        self.editor.set_cursor(cursor, false);
        let (from, to) = (SentPos { line: pos.line, at: a }, SentPos { line: pos.line, at: b });
        self.input.sent_sel = Some(SentSelection { anchor: (from, to), head: SentHead::Sent(to), dragging: true });
        cx.notify();
    }

    /// The mouse on the lines sent while a selection begun there is dragged.
    fn sent_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut sel) = self.input.sent_sel.filter(|s| s.dragging) else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.input.end_drags();
            return;
        }
        let hit = self.input.sent_layout.borrow().hit(f32::from(ev.position.x), f32::from(ev.position.y));
        let Some(pos) = hit else { return };
        // Back up out of the field: its part goes.
        if matches!(sel.head, SentHead::Field(_)) {
            let cursor = self.editor.cursor;
            self.editor.set_cursor(cursor, false);
        }
        sel.head = SentHead::Sent(pos);
        self.input.sent_sel = Some(sel);
        cx.notify();
    }

    fn input_mouse_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let at = self.input.layout.borrow().hit(f32::from(ev.position.x), f32::from(ev.position.y));
        let Some(at) = at else { return };
        self.input.menu = None;
        // A click in the input ends a selection in the output (one selection at a time).
        self.select.sel = None;
        match ev.click_count {
            2 => {
                let w = super::select::word_at(&self.editor.text, at);
                self.editor.set_cursor(w.start, false);
                self.editor.set_cursor(w.end, true);
            }
            n if n >= 3 => self.editor.select_all(),
            _ => self.editor.set_cursor(at, ev.modifiers.shift),
        }
        self.input.dragging = true;
        self.input_touched(cx);
    }

    /// ^Q (`spell_check`), as the console's (`App::handle_spell_check`) and app.js's: on
    /// a misspelled word at or before the cursor, the first press lists its suggestions in
    /// the output; each press after that puts the next one in its place, the word as typed
    /// last, and round again. A word spelled right, or with none, does nothing. The
    /// suggestions are this GUI's own checker's, as the underline's and the right-click
    /// menu's are.
    pub(super) fn spell_suggest(&mut self, cx: &mut Context<Self>) {
        use crate::native_gui::core::spell;
        let (text, cursor) = (&self.editor.text, self.editor.cursor);
        if let Some(round) = self.input.spell_round.as_mut().filter(|r| r.applies(text, cursor)) {
            let (range, word) = round.advance();
            self.editor.set_cursor(range.start, false);
            self.editor.set_cursor(range.end, true);
            self.editor.insert(&word);
            self.input_touched(cx);
            return;
        }
        self.input.spell_round = None;
        let Some(range) = spell::word_at(&self.editor.text, self.editor.cursor) else { return };
        let word = self.editor.text[range.clone()].to_string();
        if self.word_is_valid(&word) {
            return;
        }
        let Some(list) = self.suggest(&word, 6).filter(|l| !l.is_empty()) else { return };
        self.client_line(&format!("Suggestions for '{word}': {} (Ctrl+Q again to cycle)", list.join(", ")), cx);
        self.input.spell_round = Some(spell::Round::new(range, word, list));
    }

    /// Right-click in the input bar: Cut, Copy, Paste, Select All, and for a misspelled
    /// word its suggestions first (as a browser's text field menu has). Only a click on
    /// the field itself places the cursor or finds a word: one on a line sent above it or
    /// on the prompt leaves the typed line as it is.
    fn input_menu_at(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let at = {
            let layout = self.input.layout.borrow();
            layout.bounds.contains(&ev.position).then(|| layout.hit(f32::from(ev.position.x), f32::from(ev.position.y))).flatten()
        };
        let word = at.and_then(|at| self.input.misspelled.iter().find(|w| w.start <= at && at <= w.end).cloned());
        let suggest = word.and_then(|w| Some((w.clone(), self.suggest(&self.editor.text[w], 5)?)));
        // A right-click outside the selection moves the cursor there. Its end is on it: a
        // click on the right half of the last letter selected lands there, and moving the
        // cursor dropped the selection Copy was opened for.
        if let Some(at) = at.filter(|_| self.sent_selection_text().is_none()) {
            if !self.editor.selection().is_some_and(|s| s.start <= at && at <= s.end) {
                self.editor.set_cursor(at, false);
            }
        }
        self.input.menu = Some((ev.position, suggest));
        self.select.menu = None;
        cx.notify();
    }

    /// The input's right-click menu.
    pub(super) fn input_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (at, suggest) = self.input.menu.clone()?;
        let t = &self.chrome.tokens;
        let on_sent = self.sent_selection_text().is_some();
        let has_sel = self.editor.selection().is_some() || on_sent;
        let masked = self.session.core.current_world().is_some_and(|w| w.echo_masked);
        let item = |id: gpui::SharedString, label: String, enabled: bool| {
            let (hover, fg) = (t.hover, t.fg);
            let d = div().id(id).px(px(11.0)).py(px(6.0)).rounded(px(4.0)).font_weight(gpui::FontWeight::MEDIUM).child(label);
            if enabled { d.text_color(t.fg2).cursor_pointer().hover(move |s| s.bg(hover).text_color(fg)) } else { d.text_color(t.dim) }
        };
        let mut panel = div()
            .id("input-context-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(150.0))
            .p(px(5.0))
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .rounded(px(8.0))
            .font_family(self.fonts.ui.clone())
            .line_height(relative(super::chrome::SANS_LH))
            .text_size(px(12.5));
        if let Some((range, words)) = suggest {
            if words.is_empty() {
                panel = panel.child(item("spell-none".into(), "No suggestions".into(), false));
            }
            for (k, w) in words.into_iter().enumerate() {
                let r = range.clone();
                panel = panel.child(item(format!("spell-{k}").into(), w.clone(), true).on_click(cx.listener(move |this, _, _w, cx| {
                    this.input.menu = None;
                    this.editor.set_cursor(r.start, false);
                    this.editor.set_cursor(r.end, true);
                    this.editor.insert(&w);
                    this.input_touched(cx);
                })));
            }
            panel = panel.child(div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(t.border));
        }
        panel = panel
            .child(item("in-cut".into(), "Cut".into(), has_sel && !on_sent).on_click(cx.listener(|this, _, _w, cx| {
                this.input.menu = None;
                this.copy_input(true, cx);
            })))
            .child(item("in-copy".into(), "Copy".into(), has_sel).on_click(cx.listener(|this, _, _w, cx| {
                this.input.menu = None;
                this.copy_input(false, cx);
                cx.notify();
            })))
            // Never what is typed at a password prompt: it would leave this machine.
            .when(self.can_translate(), |p| p.child(item("in-translate".into(), "Translate".into(), has_sel && !masked).on_click(cx.listener(|this, _, _w, cx| {
                this.input.menu = None;
                let text = this.sent_selection_text().or_else(|| this.editor.selected_text().map(str::to_string));
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    this.translate(text, cx);
                }
                cx.notify();
            }))))
            .child(item("in-paste".into(), "Paste".into(), true).on_click(cx.listener(|this, _, _w, cx| {
                this.input.menu = None;
                this.paste(cx);
            })))
            .child(item("in-select-all".into(), "Select All".into(), !self.editor.text.is_empty()).on_click(cx.listener(|this, _, _w, cx| {
                this.input.menu = None;
                this.editor.select_all();
                this.input_touched(cx);
            })))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                this.input.menu = None;
                cx.notify();
            }));
        Some(gpui::deferred(gpui::anchored().position(at).anchor(gpui::Anchor::BottomLeft).snap_to_window().child(panel)).with_priority(2).into_any_element())
    }

    fn input_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        // A drag begun on the lines sent, carried down into the field: from the field's
        // start to the mouse.
        if let Some(mut sel) = self.input.sent_sel.filter(|s| s.dragging) {
            if ev.pressed_button != Some(MouseButton::Left) {
                self.input.end_drags();
                return;
            }
            let at = self.input.layout.borrow().hit(f32::from(ev.position.x), f32::from(ev.position.y));
            if let Some(at) = at {
                sel.head = SentHead::Field(at);
                self.input.sent_sel = Some(sel);
                self.editor.set_cursor(0, false);
                self.editor.set_cursor(at, true);
                cx.notify();
            }
            return;
        }
        if !self.input.dragging || ev.pressed_button != Some(MouseButton::Left) {
            self.input.dragging = false;
            return;
        }
        if let Some(at) = self.input.layout.borrow().hit(f32::from(ev.position.x), f32::from(ev.position.y)) {
            self.editor.set_cursor(at, true);
        }
        self.input_touched(cx);
    }

    /// Text arrived for the input (typed, pasted, or committed by the input method): what
    /// app.js's `input` event does after it.
    pub(super) fn typed(&mut self, cx: &mut Context<Self>) {
        self.kbnum = None;
        self.kbnum_sign = 1;
        // The user's own edit ends a ^Q round, as on the console.
        self.input.spell_round = None;
        if self.session.core.settings.as_ref().is_some_and(|s| s.temp_convert_enabled) {
            self.editor.convert_temperature();
        }
        self.input_touched(cx);
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            // A live shell world (src/shell): the paste goes to the PTY, not the input box.
            if self.session.core.current_is_live_shell() {
                self.release_held_key(cx);
                let fx = self.session.core.shell_paste(text);
                self.after(fx, cx);
                return;
            }
            self.editor.insert(&text);
            self.typed(cx);
        }
    }

    pub(super) fn copy_input(&mut self, cut: bool, cx: &mut Context<Self>) -> bool {
        // A selection on the lines sent is copied, never cut: they are only shown.
        if let Some(text) = self.sent_selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return true;
        }
        let Some(text) = self.editor.selected_text().map(str::to_string) else { return false };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if cut {
            self.editor.insert("");
            self.input_touched(cx);
        }
        true
    }
}

impl ClayView {
    /// Enter: send what's typed (app.js `sendCommand`). The line stays on screen above the
    /// next one (TF's %cleardone off) whenever sending took it out of the input - the lines
    /// this GUI answers itself included, as TF leaves any line entered.
    pub(super) fn send_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.spell_round = None;
        let entry = self.sent_entry_now();
        // /reload stashes the input area for the relaunch (surfaces.rs): the line goes
        // above first, so it is there afterwards as it is on the console.
        let lower = self.editor.text.trim().to_ascii_lowercase();
        if lower == "/reload" || lower.starts_with("/reload ") {
            self.keep_sent_line(entry.clone(), window);
            // As send_line_now remembers it (trimmed), never a masked line.
            let history = (!entry.text.is_empty()).then(|| self.editor.text.trim().to_string());
            self.report_input_line(entry, history, cx);
            self.send_line_now(window, cx);
            return;
        }
        self.editor.last_remembered = None;
        self.send_line_now(window, cx);
        if self.editor.text.is_empty() {
            self.keep_sent_line(entry.clone(), window);
            let history = self.editor.last_remembered.take();
            self.report_input_line(entry, history, cx);
            cx.notify();
        }
    }

    /// A line this window entered, to every interface's input area (the server's shared
    /// one, `ClientCore::report_input_line`): what stays above and the history line.
    fn report_input_line(&mut self, entry: crate::input::SentEntry, history: Option<String>, cx: &mut Context<Self>) {
        let fx = self.session.core.report_input_line(entry.text, history);
        self.after(fx, cx);
    }

    /// A line entered in another interface or window (`InputEntered`): above the one being
    /// typed (unless Clear Input on Send or a live shell world, as for this window's own) and
    /// into history. The line being typed is left as it is.
    pub(super) fn input_entered_elsewhere(&mut self, kept: String, history: Option<String>) {
        if let Some(line) = history {
            self.editor.push_history(line);
        }
        if !self.input.clear_on_send && !self.session.core.current_is_live_shell() {
            self.input.arriving_sent.push(crate::input::SentEntry::new(kept));
        }
    }

    /// The shared input area as the server keeps it (at each InitialState): its sent lines
    /// and history replace this window's; the line being typed is left as it is.
    pub(super) fn adopt_input_area(&mut self, sent: Vec<String>, history: Vec<String>) {
        self.editor.replace_history(history);
        self.input.clear_sent();
        if !self.input.clear_on_send && !self.session.core.current_is_live_shell() {
            self.input.arriving_sent = sent.into_iter().map(crate::input::SentEntry::new).collect();
        }
    }

    fn send_line_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // /import collects its password here, never sending it as a command line
        // (app.js sendCommand).
        let trimmed = self.editor.text.trim().to_string();
        if trimmed == "/import" || trimmed.starts_with("/import ") {
            let args: Vec<&str> = trimmed[7..].split_whitespace().collect();
            self.editor.remember(&trimmed, false);
            self.editor.clear();
            // The server's parser: an option or a third word is its usage line.
            match crate::parse_import_command(&args) {
                crate::Command::Import { addr } => self.open_import(&addr, window, cx),
                crate::Command::Usage { text } => self.client_line(&text, cx),
                _ => {}
            }
            return;
        }
        // `/window --grep ...` opens its window here (app.js sendCommand); plain
        // `/window [world]` goes to the server, which answers OpenWindow.
        if trimmed == "/window" || trimmed.starts_with("/window ") {
            // A word the grep form doesn't take: its usage line (it used to be ignored).
            if trimmed.contains("--grep") {
                if let Some(usage) = crate::util::grep_window_problem(&trimmed[7..]) {
                    self.editor.remember(&trimmed, false);
                    self.editor.clear();
                    self.client_line(&usage, cx);
                    return;
                }
            }
            if let Some((pattern, world, regex)) = super::viewmode::parse_grep_window(&trimmed[7..]) {
                self.editor.remember(&trimmed, false);
                self.editor.clear();
                self.open_grep_window(pattern, world, regex, cx);
                return;
            }
        }
        // `/server` and `/reload` are this GUI's own, connected or not (app.js sendCommand
        // in a remote GUI): never the server's.
        let first = trimmed.split_whitespace().next().unwrap_or("");
        // `/split` and `/unsplit`: this window's own output (split.rs).
        if first.eq_ignore_ascii_case("/split") || first.eq_ignore_ascii_case("/unsplit") {
            self.editor.remember(&trimmed, false);
            self.editor.clear();
            self.split_command(&trimmed, cx);
            return;
        }
        // `/links`: this window's own link mode (links.rs).
        if first.eq_ignore_ascii_case("/links") {
            self.editor.remember(&trimmed, false);
            self.editor.clear();
            match crate::util::no_arguments("Usage: /links", &trimmed.split_whitespace().skip(1).collect::<Vec<_>>()) {
                Some(usage) => self.client_line(&usage, cx),
                None => self.links_command(cx),
            }
            self.input_touched(cx);
            return;
        }
        // `/map`'s pane forms are this window's own (map.rs); the rest go to the server.
        if (first.eq_ignore_ascii_case("/map") || first.eq_ignore_ascii_case("/@map")) && self.map_pane_command(&trimmed, cx) {
            self.editor.remember(&trimmed, false);
            self.editor.clear();
            self.input_touched(cx);
            return;
        }
        if first.eq_ignore_ascii_case("/server") || first.eq_ignore_ascii_case("/reload") {
            self.editor.remember(&trimmed, false);
            self.editor.clear();
            if first.eq_ignore_ascii_case("/reload") {
                match crate::platform::reload_options(trimmed.split_whitespace().skip(1)) {
                    (_, Some(bad)) => self.client_line(&crate::util::bad_argument(crate::RELOAD_USAGE, &bad), cx),
                    (ui, None) => self.reload_as(ui, cx),
                }
            } else {
                let args: Vec<&str> = trimmed.split_whitespace().skip(1).collect();
                self.server_command(&args, cx);
            }
            cx.notify();
            return;
        }
        // `/version` attached to another Clay names this GUI's build and the server's;
        // running Clay itself, the server's one line is this GUI's too.
        if first.eq_ignore_ascii_case("/version") && !crate::native_gui::runs_clay() {
            self.editor.remember(&trimmed, false);
            self.editor.clear();
            let fx = self.session.core.version_lines();
            self.after(fx, cx);
            self.input_touched(cx);
            return;
        }
        if !self.session.core.is_online() {
            let command = self.editor.text.clone();
            self.editor.remember(&command, false);
            self.editor.clear();
            self.connection_lost(command, window, cx);
            return;
        }
        // `/info [world]`: the server's report in the Info window, with this GUI's own
        // section. A server that doesn't take RequestInfo gets the line and prints text.
        if first.eq_ignore_ascii_case("/info") && self.session.core.server_info_report {
            self.editor.remember(&trimmed, false);
            self.editor.clear();
            let name = trimmed[first.len()..].trim().to_string();
            self.info_command(&name, cx);
            self.input_touched(cx);
            return;
        }
        // Following the output: held lines come out and more-mode counts afresh. Scrolled
        // back: the place is kept, and the reply queues below.
        if self.scroll.borrow().at_bottom() {
            if self.more_paused() {
                self.release_all(cx);
            }
            self.more_mut().caught_up();
        }
        let core = &self.session.core;
        let world = core.current_world();
        let masked = world.is_some_and(|w| w.echo_masked);
        let world_type = world.and_then(|w| w.settings.as_ref()).map_or("mud", |s| s.world_type.as_str()).to_string();
        let world_index = core.current;
        let mut cmd = self.editor.text.clone();
        // TF's "^old^new", resolved against this client's history; not at a password
        // prompt, and not in a chat world, where it's just text.
        if !masked && matches!(world_type.as_str(), "mud" | "mud_timed_prompt") {
            match crate::native_gui::core::input::history_substitute(&cmd, &self.editor.history) {
                Some(Err(())) => {
                    self.editor.clear();
                    self.editor.remember("", false);
                    let fx = self.session.core.client_line("% No match.");
                    let rest = self.session.apply(fx);
                    self.after(rest, cx);
                    return;
                }
                Some(Ok(line)) => {
                    cmd = line;
                    let fx = self.session.core.client_line(&cmd);
                    let rest = self.session.apply(fx);
                    self.after(rest, cx);
                }
                None => {}
            }
        }
        let trimmed = cmd.trim();
        let first = trimmed.split_whitespace().next().unwrap_or("");
        // /update (src/selfupdate.rs). Attached to another Clay: the server's half
        // first, then this GUI's own (Effect::SelfUpdate). Running Clay itself: the
        // server's update restarts this window with it, so it goes there like any command.
        if first.eq_ignore_ascii_case("/update") && !crate::native_gui::runs_clay() {
            let want = match crate::selfupdate::UpdateWant::parse(trimmed.split_whitespace().skip(1)) {
                Ok(want) => want,
                // A word /update doesn't take: its usage line, and nothing updated (it
                // used to be dropped and a plain /update run).
                Err(usage) => {
                    self.editor.remember(&cmd, masked);
                    self.editor.clear();
                    self.client_line(&usage, cx);
                    self.input_touched(cx);
                    return;
                }
            };
            let fx = self.session.core.start_update(want, Instant::now());
            let rest = self.session.apply(fx);
            self.after(rest, cx);
            self.editor.remember(&cmd, masked);
            self.editor.clear();
            // As for any sent command: the splash goes, or the replies would sit behind it.
            let fx = self.session.core.command_sent(&cmd);
            let rest = self.session.apply(fx);
            self.after(rest, cx);
            self.input_touched(cx);
            return;
        }
        // /tts on a GUI attached to another Clay: the voice plays on this machine, so
        // the files it asks about are this machine's (surfaces.rs tts_command). The
        // shared setting - voices, voice - still goes to the server.
        if first.eq_ignore_ascii_case("/tts") && !crate::native_gui::runs_clay() {
            let args: Vec<&str> = trimmed.split_whitespace().skip(1).collect();
            // More words than the subcommand takes: the server's usage line, here.
            if let Some(usage) = crate::tts_args_problem(&args) {
                self.editor.remember(&cmd, masked);
                self.editor.clear();
                self.client_line(&usage, cx);
                self.input_touched(cx);
                return;
            }
            if self.tts_command(&args, cx) {
                self.editor.remember(&cmd, masked);
                self.editor.clear();
                let fx = self.session.core.command_sent(&cmd);
                let rest = self.session.apply(fx);
                self.after(rest, cx);
                self.input_touched(cx);
                return;
            }
        }
        // What this client does itself rather than send.
        let local = match first {
            // A remote GUI's /reload restarts the GUI, not the server.
            "/reload" => Some(None),
            // A grep window with no pattern (parse_grep_window found none above).
            "/window" if trimmed.contains("--grep") => Some(Some(crate::util::GREP_WINDOW_USAGE)),
            _ => None,
        };
        if let Some(note) = local {
            self.editor.clear();
            let fx = match note {
                None => self.session.core.restart(),
                Some(text) => self.session.core.client_line(text),
            };
            let rest = self.session.apply(fx);
            self.after(rest, cx);
            self.input_touched(cx);
            return;
        }
        let fx = self.session.send(crate::websocket::WsMessage::SendCommand { world_index, command: cmd.clone() });
        self.after(fx, cx);
        self.editor.remember(&cmd, masked);
        self.editor.clear();
        let fx = self.session.core.command_sent(&cmd);
        let rest = self.session.apply(fx);
        self.after(rest, cx);
        self.input_touched(cx);
    }

    /// A command the server parsed that opens something here (app.js
    /// `executeLocalCommand`).
    pub(super) fn local_command(&mut self, command: &str, cx: &mut Context<Self>) {
        let first = command.split_whitespace().next().unwrap_or("").to_lowercase();
        match first.as_str() {
            "/quit" => cx.quit(),
            "/reload" => self.relaunch(None, cx),
            // The console's menu (this window has its menu button). A server from before
            // /menu went console-only still sends it here: answer it, don't return it.
            "/menu" => self.client_line("/menu is the console's menu; here, use the menu button (\u{2630}).", cx),
            // A /split an action or macro ran on the server: this window's own.
            "/split" | "/unsplit" => self.split_command(command, cx),
            // A /links one ran: this window's own link mode.
            "/links" => self.links_command(cx),
            // A /map pane form an action or macro ran on the server.
            "/map" | "/@map" => {
                if !self.map_pane_command(command, cx) {
                    self.client_line(&format!("% {first} isn't available in this GUI."), cx);
                }
            }
            "/help" => self.later(|v, window, cx| v.open_surface("help", window, cx), cx),
            "/note" => match command.split_whitespace().nth(1) {
                None => self.open_notes(cx),
                Some("-l") => self.open_notes_list(cx),
                // `/note <file>` is the server's (the file is on its machine: it answers
                // with FileEditorState). Only a server from before that sends it back here.
                Some(_) => self.client_line("This server is too old to open its files with /note <file>; update it.", cx),
            },
            "/setup" | "/settings" | "/setting" | "/web" | "/font" => self.open_settings(super::windows::settings::Tab::from_name(&first[1..]), cx),
            "/worlds" | "/world" => {
                let args: Vec<&str> = command.split_whitespace().skip(1).collect();
                self.worlds_command(&args, cx);
            }
            // `/actions [-w<world>] [<name>]`: every interface's rule (actions::ActionsQuery).
            "/actions" => {
                let args: Vec<&str> = command.split_whitespace().skip(1).collect();
                match crate::actions::ActionsQuery::parse(&args) {
                    Err(usage) => self.client_line(&usage, cx),
                    Ok(query) => match query.resolve(&self.session.core.actions) {
                        crate::actions::ActionsOpen::Nothing(line) => self.client_line(&line, cx),
                        crate::actions::ActionsOpen::Edit(index) => self.open_actions(query, Some(index), cx),
                        crate::actions::ActionsOpen::List => self.open_actions(query, None, cx),
                    },
                }
            }
            "/connections" | "/l" => {
                let fx = self.session.send(crate::websocket::WsMessage::RequestConnectionsList);
                self.after(fx, cx);
            }
            // A command this GUI has no window for. It used to go back to the server
            // (app.js's default, which is for *typed* commands) - but this is only ever
            // reached for a command the server already sent here, so sending it back
            // made a silent ping-pong (/update, before the server answered it itself).
            _ => self.client_line(&format!("% {first} isn't available in this GUI."), cx),
        }
    }
}

impl ClayView {
    /// The input handler while Hide Input leaves no input field painted
    /// (`ClayView::hides_chrome`): a one-pixel canvas that only registers it, so an input
    /// method still works there, its text reaching the shell (`replace_text_in_range`) and
    /// its window put at the shell's cursor (`bounds_for_range`).
    pub(super) fn ime_without_input(&self, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.focus.clone();
        let view = cx.entity();
        div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(1.0))
            .h(px(1.0))
            .child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
                })
                .size_full(),
            )
            .into_any_element()
    }
}

impl EntityInputHandler for ClayView {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<String> {
        let e = &self.editor;
        let r = e.from_utf16(range.start)..e.from_utf16(range.end);
        adjusted.replace(e.to_utf16(r.start)..e.to_utf16(r.end));
        Some(e.text[r].to_string())
    }

    fn selected_text_range(&mut self, _ignore: bool, _w: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        let e = &self.editor;
        let (r, reversed) = match (e.selection(), e.anchor) {
            (Some(r), Some(a)) => (r, a > e.cursor),
            _ => (e.cursor..e.cursor, false),
        };
        Some(UTF16Selection { range: e.to_utf16(r.start)..e.to_utf16(r.end), reversed })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        let e = &self.editor;
        e.marked.as_ref().map(|m| e.to_utf16(m.start)..e.to_utf16(m.end))
    }

    fn unmark_text(&mut self, _w: &mut Window, _cx: &mut Context<Self>) {
        self.editor.marked = None;
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _w: &mut Window, cx: &mut Context<Self>) {
        // A live shell world (src/shell): committed/IME text goes to the PTY, not the input
        // box. (This is how CJK/IME input reaches a shell program.) A composition being
        // committed (marked text in the box, what it replaces) goes too, and its marked text
        // comes back out of the box: it used to be left there and the shell sent nothing -
        // and with Hide Input the box isn't even on screen.
        if self.session.core.current_is_live_shell() && range.is_none() {
            if let Some(m) = self.editor.marked.take() {
                self.editor.text.replace_range(m.clone(), "");
                self.editor.cursor = m.start;
                self.editor.anchor = None;
            }
            self.release_held_key(cx);
            let fx = self.session.core.shell_text(text.to_string());
            self.after(fx, cx);
            return;
        }
        let e = &mut self.editor;
        let r = range.map(|r| e.from_utf16(r.start)..e.from_utf16(r.end)).or(e.marked.clone()).or(e.selection()).unwrap_or(e.cursor..e.cursor);
        e.set_cursor(r.start, false);
        e.set_cursor(r.end, true);
        e.marked = None;
        e.insert(text);
        self.typed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = &mut self.editor;
        let r = range.map(|r| e.from_utf16(r.start)..e.from_utf16(r.end)).or(e.marked.clone()).or(e.selection()).unwrap_or(e.cursor..e.cursor);
        e.text.replace_range(r.clone(), text);
        e.marked = (!text.is_empty()).then(|| r.start..r.start + text.len());
        e.anchor = None;
        // Where the input method puts the cursor within what it's composing.
        let within = selected.map(|s| {
            let utf16: Vec<u16> = text.encode_utf16().collect();
            String::from_utf16_lossy(&utf16[..s.end.min(utf16.len())]).len()
        });
        e.cursor = r.start + within.unwrap_or(text.len());
        self.input_touched(cx);
    }

    fn bounds_for_range(&mut self, range: Range<usize>, _element: Bounds<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        // Hide Input: no input field to put the input method's window by - the shell's
        // cursor, where the text is going, as the output last painted it.
        if self.hides_chrome() {
            return self.scroll.borrow().shell_cursor_cell;
        }
        let at = self.editor.from_utf16(range.start);
        let end = self.editor.from_utf16(range.end);
        let l = self.input.layout.borrow();
        let row = &l.rows[l.row_of(at)?];
        let (x0, x1) = (l.x_of(at)?, l.x_of(end).unwrap_or(l.x_of(at)?));
        Some(Bounds::new(point(px(x0), px(row.top)), size(px((x1 - x0).max(1.0)), px(l.row_h))))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        if self.hides_chrome() {
            return None;
        }
        let at = self.input.layout.borrow().hit(f32::from(p.x), f32::from(p.y))?;
        Some(self.editor.to_utf16(at))
    }
}

/// This GUI's input height in the server's settings: `input_height_desktop`, or, from a
/// server before the split (it sends 0), `input_height`, the one every interface shared.
pub(super) fn input_height_of(s: &crate::websocket::GlobalSettingsMsg) -> u16 {
    if s.input_height_desktop > 0 { s.input_height_desktop } else { s.input_height }
}

/// Set this GUI's input height in `s`: the desktop clients' setting, or the shared one
/// when the server has only that.
pub(super) fn set_input_height(s: &mut crate::websocket::GlobalSettingsMsg, rows: u16) {
    if s.input_height_desktop > 0 {
        s.input_height_desktop = rows;
    } else {
        s.input_height = rows;
    }
}

/// The input line's own state in the view.
pub struct InputState {
    pub layout: InputHandle,
    /// `input_height`: rows shown (1-15).
    pub rows: usize,
    /// A drag of the input's top edge in progress: the window y it started at, and the
    /// rows then. The rows follow the mouse; let go, they are saved.
    pub resize_drag: Option<(f32, usize)>,
    pub activity: Instant,
    caret_was: bool,
    pub dragging: bool,
    /// ^V: the next keystroke goes in as itself.
    pub literal_next: bool,
    /// Byte ranges of misspelled words.
    pub misspelled: Vec<Range<usize>>,
    /// The dictionary, once loaded (in the background: a system word list takes a moment),
    /// and whether spell checking is on.
    pub speller: Arc<std::sync::Mutex<Option<Arc<crate::spell::SpellChecker>>>>,
    speller_on: bool,
    /// The system's own checker (Windows, macOS), used instead of the dictionary there.
    native: Option<super::native_spell::Native>,
    /// The input's right-click menu: where, and the word it's for (with suggestions).
    pub menu: Option<(Point<Pixels>, Option<Suggestions>)>,
    /// A ^Q round in progress (`spell_suggest`).
    pub spell_round: Option<crate::native_gui::core::spell::Round>,
    /// The lines sent from this window still on screen above the one being typed (TF's
    /// `%cleardone` off, `Settings::clear_input_on_send`), oldest first, and how many of
    /// their rows show; `input_bar` fits them in, and a row the typed line takes is gone
    /// for good, as in TF. Each window keeps its own (app.js `#input-sent`, the console's
    /// `InputArea::sent`).
    pub sent: VecDeque<crate::input::SentEntry>,
    pub sent_rows: usize,
    /// Lines entered in another interface or window (the shared input area, `InputEntered`
    /// and `InitialState`), kept above at the next frame, where they can be measured
    /// (`fit_sent`).
    pub arriving_sent: Vec<crate::input::SentEntry>,
    /// Clear Input on Send, from the settings: then nothing is kept.
    pub clear_on_send: bool,
    /// A selection begun on the lines sent, and their rows as last painted.
    pub sent_sel: Option<SentSelection>,
    pub sent_layout: Rc<RefCell<SentLayout>>,
}

/// A misspelled word in the input and what it might have been.
pub type Suggestions = (Range<usize>, Vec<String>);

impl Default for InputState {
    fn default() -> Self {
        InputState {
            layout: Rc::new(RefCell::new(InputLayout::default())),
            rows: 3,
            resize_drag: None,
            activity: Instant::now(),
            caret_was: true,
            dragging: false,
            literal_next: false,
            misspelled: Vec::new(),
            speller: Arc::new(std::sync::Mutex::new(None)),
            speller_on: false,
            native: None,
            menu: None,
            spell_round: None,
            sent: VecDeque::new(),
            sent_rows: 0,
            arriving_sent: Vec::new(),
            clear_on_send: false,
            sent_sel: None,
            sent_layout: Rc::new(RefCell::new(SentLayout::default())),
        }
    }
}

impl InputState {
    /// Forget the lines sent (the redraw action, Clear Input on Send turned on).
    pub fn clear_sent(&mut self) {
        self.sent.clear();
        self.sent_rows = 0;
        self.arriving_sent.clear();
        self.sent_changed();
    }

    /// The lines sent changed (one kept, some scrolled off, cleared, restored): a selection
    /// on them no longer names the same text.
    pub fn sent_changed(&mut self) {
        self.sent_sel = None;
    }

    /// The left button came up: no drag goes on, in the field or from the lines sent.
    pub fn end_drags(&mut self) {
        self.dragging = false;
        if let Some(sel) = self.sent_sel.as_mut() {
            sel.dragging = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> InputLayout {
        // "hello world" wrapped after "hello ", 10px a character.
        let row = |top: f32, from: usize, to: usize| InputRow { top, stops: (from..=to).map(|i| (i, (i - from) as f32 * 10.0)).collect() };
        InputLayout { scroll: 0, rows: vec![row(0.0, 0, 6), row(20.0, 6, 11)], row_h: 20.0, bounds: Bounds::default() }
    }

    #[test]
    fn the_caret_moves_between_rows_and_the_mouse_finds_offsets() {
        let l = layout();
        assert_eq!(l.row_of(3), Some(0));
        assert_eq!(l.row_of(6), Some(1), "a wrap point belongs to the row it starts");
        assert_eq!(l.vertical(2, true), Some(8), "down at the same x");
        assert_eq!(l.vertical(8, false), Some(2));
        assert_eq!(l.vertical(2, false), None, "nothing above the first row");
        assert_eq!(l.hit(24.0, 25.0), Some(8));
        assert_eq!(l.hit(500.0, 5.0), Some(6));
    }

    /// The lines sent above the field can be selected and copied (user report 2026-12-15:
    /// only the line being typed could be): a press finds the line and the byte, the
    /// selection runs in order whichever way it was dragged, and what it copies keeps the
    /// line breaks between lines.
    #[test]
    fn a_selection_on_the_lines_sent_finds_and_copies_their_text() {
        let line = |text: &str| StyledLine { text: text.to_string(), ..StyledLine::default() };
        let lines = vec![line("look at the fountain"), line("say hello"), line(""), line("north")];
        // Rows 20px apart, 10px a character; the second line's last row is a wrap of it.
        let row = |top: f32, from: usize, to: usize| InputRow { top, stops: (from..=to).map(|i| (i, (i - from) as f32 * 10.0)).collect() };
        let laid = SentLayout { rows: vec![(0, row(0.0, 0, 20)), (1, row(20.0, 0, 4)), (1, row(40.0, 4, 9)), (3, row(60.0, 0, 5))] };
        assert_eq!(laid.hit(54.0, 5.0), Some(SentPos { line: 0, at: 5 }));
        assert_eq!(laid.hit(24.0, 45.0), Some(SentPos { line: 1, at: 6 }), "a wrapped row is still its line's");
        assert_eq!(laid.hit(500.0, 65.0), Some(SentPos { line: 3, at: 5 }));
        assert_eq!(laid.hit(0.0, -10.0), Some(SentPos { line: 0, at: 0 }), "above the rows: the first");

        let p = |line: usize, at: usize| SentPos { line, at };
        assert_eq!(sent_text(&lines, p(0, 8), p(1, 9)), "the fountain\nsay hello");
        assert_eq!(sent_text(&lines, p(1, 4), p(3, 5)), "hello\n\nnorth", "an empty line sent is a line too");
        assert_eq!(sent_text(&lines, p(3, 2), p(3, 99)), "rth", "clamped to the line");

        // Dragged up, the anchor's end is the selection's end.
        let sel = SentSelection { anchor: (p(1, 4), p(1, 9)), head: SentHead::Sent(p(0, 8)), dragging: false };
        assert_eq!(sel.sent_range(p(3, 5)), (p(0, 8), p(1, 9)));
        // Carried into the field: to the end of the lines sent.
        let sel = SentSelection { anchor: (p(1, 4), p(1, 4)), head: SentHead::Field(3), dragging: false };
        assert_eq!(sel.sent_range(p(3, 5)), (p(1, 4), p(3, 5)));
    }

    #[test]
    fn a_password_draws_a_dot_per_character_and_controls_as_pictures() {
        let (s, units) = drawn("pa👨\u{200d}👩ss", true);
        assert_eq!(s, "•••••");
        assert_eq!(units.len(), 5);
        let (s, _) = drawn("a\u{1}b\nc", false);
        assert_eq!(s, "a\u{2401}b\nc");
    }
}
