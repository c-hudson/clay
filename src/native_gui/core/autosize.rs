//! AutoSize's rules (`.claude/rules/auto-size.md`): what a line is, which lines belong
//! together, and which characters a shortened rule leaves out. The page's app.js
//! (`autoSizeKind`, `autoSizeBlocks`, `autoSizeCut`) has the same rules, and the two must
//! agree: `tests` holds lines both were run on.
//!
//! Games lay tables and pictures out for about 80 columns, and wrapping ruins them in a
//! narrower view. Each line is one of:
//!
//! - a sentence, which wraps at the text size whatever its length;
//! - laid out (a table, a frame, a picture): with the laid-out lines around it a block, whose
//!   lines all take the size its widest needs to fit. A block wider than [`MAX_COLS`] wraps;
//! - a rule (one repeated character, perhaps with a label): shortened to the view, unless
//!   it is part of a block.

use std::ops::Range;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::style::StyledLine;

/// A block wider than this wraps.
pub const MAX_COLS: usize = 100;
/// A sentence or a blank between a block's lines belongs to it while its words take no more
/// than this, and at most so many of them in a row.
const LOOSE_COLS: usize = 40;
const LOOSE_LINES: usize = 3;
/// A repeated character counts as a rule's from here.
const RUN: usize = 6;
/// Of the view's width: a glyph's advance is rounded at some sizes.
const SPARE: f32 = 0.985;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Blank,
    Text,
    Rule,
    Laid,
    Framed,
}

/// What a line is, and the cells it takes: `width` from the line's start (with what Clay
/// puts in front), `ink` without the blanks at both ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub kind: Kind,
    pub width: usize,
    pub ink: usize,
}

/// A run of lines drawn at one size: their places in the list, `to` included, and the
/// widest one's cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub from: usize,
    pub to: usize,
    pub width: usize,
}

/// How one line is drawn. `Default` = as any line without AutoSize.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fit {
    /// The font size that fits its block, 0 for the text size.
    pub size: f32,
    /// The cells of a rule left out.
    pub cut: usize,
}

struct Mark {
    ch: char,
    at: usize,
    w: usize,
}

/// What the text of a line is, without what Clay puts in front of it.
pub fn facts_of(text: &str) -> Facts {
    let mut chars: Vec<Mark> = Vec::new();
    let (mut col, mut tabbed) = (0usize, false);
    for ch in text.chars() {
        if ch == '\t' {
            tabbed |= !chars.is_empty();
            col += 8 - col % 8;
            continue;
        }
        let w = ch.width().unwrap_or(0);
        if w > 0 && !ch.is_whitespace() {
            chars.push(Mark { ch, at: col, w });
        }
        col += w;
    }
    let (Some(first), Some(last)) = (chars.first(), chars.last()) else { return Facts { kind: Kind::Blank, width: 0, ink: 0 } };
    let width = last.at + last.w;
    let is = |kind| Facts { kind, width, ink: width - first.at };

    // The blanks between words, the characters in long runs, and the drawing ones.
    let (mut wide, mut pairs, mut dashed, mut in_runs, mut run) = (0, 0, 0, 0, 1);
    let (mut marks, mut boxes, mut blocks) = (0, 0, 0);
    let is_block = |c: char| ('\u{2580}'..'\u{25a0}').contains(&c);
    for (i, c) in chars.iter().enumerate() {
        if ('\u{2500}'..'\u{2580}').contains(&c.ch) {
            boxes += 1;
        } else if is_block(c.ch) {
            blocks += 1;
        } else if "/\\|_<>()[]{}=+*#^`~-@$%&".contains(c.ch) {
            marks += 1;
        }
        let next = chars.get(i + 1);
        let gap = next.map_or(0, |n| n.at - c.at - c.w);
        if gap >= 3 {
            wide += 1;
        } else if gap == 2 && !".!?:;,\"')".contains(c.ch) {
            // Two blanks end a sentence as often as they part two columns.
            pairs += 1;
        }
        let same = next.is_some_and(|n| n.ch == c.ch);
        // "---- ----- ----": the line under a table's headings.
        if gap > 0 && run > 1 && same && !c.ch.is_alphanumeric() {
            dashed += 1;
        }
        if gap == 0 && same {
            run += 1;
            continue;
        }
        if run >= RUN && !c.ch.is_alphanumeric() && !is_block(c.ch) {
            in_runs += run;
        }
        run = 1;
    }
    let n = chars.len();
    let bar = |c: char| "|¦│┃║".contains(c);
    if n > 1 && bar(first.ch) && bar(last.ch) {
        return is(Kind::Framed);
    }
    if in_runs >= 10 && wide == 0 && dashed < 2 && in_runs * 2 >= n {
        // A frame's top or foot begins and ends with a corner; a rule with its own character.
        let corner = |c: char| "+.,'`/\\:".contains(c) || (('┌'..='╿').contains(&c) && !"═║".contains(c));
        let own = chars[1].ch;
        return is(if corner(first.ch) && corner(last.ch) && first.ch != own { Kind::Framed } else { Kind::Rule });
    }
    if wide > 0 || tabbed || pairs >= 2 || dashed >= 2 || boxes + blocks >= 3 {
        return is(Kind::Laid);
    }
    is(if n >= 3 && marks * 5 >= n * 2 { Kind::Laid } else { Kind::Text })
}

/// What a line drawn in the output is; `None` for one AutoSize leaves alone: a picture has
/// its own size, and a Discord emoji isn't a cell wide.
pub fn facts(line: &StyledLine) -> Option<Facts> {
    if line.picture().is_some() || line.runs.iter().any(|r| r.emoji.is_some()) {
        return None;
    }
    let body = line.body.min(line.text.len());
    let mut f = facts_of(&line.text[body..]);
    if f.width > 0 {
        f.width += line.text[..body].width();
    }
    Some(f)
}

/// The blocks in a list of facts, in order. A block opens at a laid-out line, and what is
/// loose after it (blanks, short lines, a rule between its rows) joins when another laid-out
/// line follows. A rule touching a framed row is the frame's. A rule wider than [`MAX_COLS`]
/// is nobody's: it would make a table that fits wrap with it, and is shortened instead.
pub fn blocks(facts: &[Option<Facts>]) -> Vec<Block> {
    let mut found: Vec<Block> = Vec::new();
    let mut open = false; // the last of `found`, `to` its last laid-out line
    let joins = |f: &Facts| f.kind == Kind::Rule && f.width <= MAX_COLS;
    let (mut loose, mut loose_width) = (0, 0);
    for (i, f) in facts.iter().enumerate() {
        if let Some(f) = f.filter(|f| f.kind >= Kind::Laid) {
            if !open {
                open = true;
                let mut b = Block { from: i, to: i, width: 0 };
                if let Some(above) = i.checked_sub(1).and_then(|k| facts[k]).filter(|a| f.kind == Kind::Framed && joins(a)) {
                    b.from = i - 1;
                    b.width = above.width;
                }
                found.push(b);
            }
            let b = found.last_mut().expect("open");
            b.to = i;
            b.width = b.width.max(loose_width).max(f.width);
            (loose, loose_width) = (0, 0);
            continue;
        }
        let Some(b) = found.last_mut().filter(|_| open) else { continue };
        if let Some(f) = f {
            if joins(f) && b.to + 1 == i && facts[i - 1].is_some_and(|p| p.kind == Kind::Framed) {
                b.to = i;
                b.width = b.width.max(f.width);
                continue;
            }
            if joins(f) || (f.kind != Kind::Rule && f.ink <= LOOSE_COLS) {
                loose += 1;
                if loose <= LOOSE_LINES {
                    loose_width = loose_width.max(f.width);
                    continue;
                }
            }
        }
        open = false;
        (loose, loose_width) = (0, 0);
    }
    found
}

/// What the lines are drawn in: the width in pixels, and a cell's at `font_size` with and
/// without the font's letter spacing (a line made to fit has none).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub width: f32,
    pub font_size: f32,
    pub ch: f32,
    pub letter_spacing: f32,
}

impl Room {
    fn cols(&self) -> usize {
        (self.width / (self.ch + self.letter_spacing).max(0.1)) as usize
    }

    /// The font size at which `cells` cells take no more than the width.
    fn size_for(&self, cells: usize) -> f32 {
        let per_px = (self.ch / self.font_size).max(0.1);
        self.font_size.min((self.width * SPARE / (cells as f32 * per_px) * 100.0).floor() / 100.0)
    }
}

/// How each line is drawn, and the blocks too wide for the view (shrunk, or at the text
/// size because `opened` says so of one of their lines).
pub fn plan(facts: &[Option<Facts>], room: &Room, opened: &dyn Fn(usize) -> bool) -> (Vec<Fit>, Vec<Block>) {
    let cols = room.cols();
    let mut fits: Vec<Fit> = facts
        .iter()
        .map(|f| match f {
            Some(f) if f.kind == Kind::Rule && f.width > cols => Fit { size: 0.0, cut: f.width - cols },
            _ => Fit::default(),
        })
        .collect();
    let mut wide = Vec::new();
    for b in blocks(facts) {
        if b.width > MAX_COLS {
            continue;
        }
        let size = if b.width <= cols || (b.from..=b.to).any(opened) { 0.0 } else { room.size_for(b.width) };
        fits[b.from..=b.to].fill(Fit { size, cut: 0 });
        if b.width > cols {
            wide.push(b);
        }
    }
    (fits, wide)
}

/// The bytes of a rule to leave out so it is `over` cells shorter: taken from each long run
/// by its length, so a label keeps its place. A run keeps two characters.
pub fn cut(text: &str, over: usize) -> Vec<Range<usize>> {
    // (the character, where the run starts, how many)
    let mut runs: Vec<(char, usize, usize)> = Vec::new();
    for (i, c) in text.char_indices() {
        match runs.last_mut() {
            Some(r) if r.0 == c => r.2 += 1,
            _ => runs.push((c, i, 1)),
        }
    }
    runs.retain(|&(c, _, n)| n >= RUN && !c.is_alphanumeric() && !c.is_whitespace());
    let mut pool: usize = runs.iter().map(|r| r.2 - 2).sum();
    let mut left = over.min(pool);
    let mut out = Vec::new();
    for (c, start, n) in runs {
        let has = n - 2;
        let take = (left as f64 * has as f64 / pool as f64).round() as usize;
        left -= take;
        pool -= has;
        if take > 0 {
            let from = start + c.len_utf8();
            out.push(from..from + take * c.len_utf8());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(s: &str) -> Kind {
        facts_of(s).kind
    }

    /// Lines the page's autoSizeKind was run on too, with the same answers.
    #[test]
    fn what_a_line_is() {
        for (line, want) in [
            ("", Kind::Blank),
            ("   \u{a0} ", Kind::Blank),
            ("You see a long corridor.  It runs north.  A door is here.", Kind::Text),
            ("Hello there, this is an ordinary sentence of some length that just goes on.", Kind::Text),
            ("Name          Idle   Where", Kind::Laid),
            ("a  b  c", Kind::Laid),
            ("Exits:\tnorth\tsouth", Kind::Laid),
            ("| Gom       | 12 | Tavern |", Kind::Framed),
            ("+-----------+----+--------+", Kind::Framed),
            ("┌──────────────────────────┐", Kind::Framed),
            ("----------- ---- ---------", Kind::Laid),
            ("==========================", Kind::Rule),
            ("=====[ Who is on ]==========================", Kind::Rule),
            ("---- hi ----", Kind::Laid),
            ("   /\\_/\\", Kind::Laid),
            ("░▒▓███▓▒░", Kind::Laid),
            ("ok", Kind::Text),
            ("Loading..........", Kind::Rule),
        ] {
            assert_eq!(kind(line), want, "{line:?}");
        }
        assert_eq!(facts_of("  ab 日本 "), Facts { kind: Kind::Text, width: 9, ink: 7 });
    }

    #[test]
    fn blocks_take_in_what_is_between_their_rows() {
        let f = |lines: &[&str]| -> Vec<Option<Facts>> { lines.iter().map(|l| Some(facts_of(l))).collect() };
        let long = "This is a sentence that is well over forty columns long, so it parts blocks.";
        let who = f(&["Hi.", "Name        Idle", "----------------------------------------", "Gom         1m", "", "Bob         2m", long, "x       y"]);
        assert_eq!(blocks(&who), vec![Block { from: 1, to: 5, width: 40 }, Block { from: 7, to: 7, width: 9 }]);
        // A rule touching a frame's row is the frame's, above and below.
        let frame = f(&["====================", "| a |", "====================", "Bye."]);
        assert_eq!(blocks(&frame), vec![Block { from: 0, to: 2, width: 20 }]);
        // Not one too wide for any block: the table still fits, and the rule is cut.
        let wide = "=".repeat(101);
        let frame = f(&[&wide, "| a |", &wide, "| b |", "Bye."]);
        assert_eq!(blocks(&frame), vec![Block { from: 1, to: 1, width: 5 }, Block { from: 3, to: 3, width: 5 }]);
        // Four loose lines in a row end a block; so does a line left alone.
        assert_eq!(blocks(&f(&["a    b", "", "", "", "", "a    b"])).len(), 2);
        let mut with_picture = f(&["a    b", "", "a    b"]);
        with_picture[1] = None;
        assert_eq!(blocks(&with_picture).len(), 2);
    }

    #[test]
    fn a_block_takes_the_size_its_widest_line_needs() {
        let row = |n: usize| Some(Facts { kind: Kind::Laid, width: n, ink: n });
        // 50 cells of 8 px.
        let room = Room { width: 400.0, font_size: 14.0, ch: 8.0, letter_spacing: 0.0 };
        let (fits, wide) = plan(&[row(60), row(80)], &room, &|_| false);
        assert_eq!(fits[0], fits[1]);
        let cell = 8.0 / 14.0 * fits[0].size;
        assert!(80.0 * cell <= 400.0 && 80.0 * cell > 390.0, "{fits:?}");
        assert_eq!(wide.len(), 1);
        // One of its lines opened: at the text size, and still known as a block.
        let (fits, wide) = plan(&[row(60), row(80)], &room, &|i| i == 1);
        assert_eq!((fits[0], wide.len()), (Fit::default(), 1));
        // It fits, or is too wide to be read.
        assert_eq!(plan(&[row(50)], &room, &|_| false), (vec![Fit::default()], vec![]));
        assert_eq!(plan(&[row(101)], &room, &|_| false), (vec![Fit::default()], vec![]));
        assert!(plan(&[row(100)], &room, &|_| false).0[0].size > 0.0);
        // A rule on its own is shortened, and in a block keeps its place in it.
        let rule = Some(Facts { kind: Kind::Rule, width: 78, ink: 78 });
        assert_eq!(plan(&[rule], &room, &|_| false).0, vec![Fit { size: 0.0, cut: 28 }]);
        assert_eq!(plan(&[row(20), rule, row(20)], &room, &|_| false).0[1].cut, 0);
    }

    #[test]
    fn a_rule_is_cut_by_the_length_of_its_runs() {
        let left = |text: &str, over: usize| {
            let mut s = text.to_string();
            for r in cut(text, over).into_iter().rev() {
                s.replace_range(r, "");
            }
            s
        };
        assert_eq!(left("====================", 8), "============");
        assert_eq!(left("==========[ Who ]====================", 12), "======[ Who ]============");
        assert_eq!(left("══════════", 100), "══", "never all of it");
        assert_eq!(left("no runs here", 4), "no runs here");
    }

    #[test]
    fn what_clay_puts_in_front_counts_in_the_width_and_not_in_the_kind() {
        let line = StyledLine { text: "12:30> Hello there you".into(), body: 7, ..Default::default() };
        assert_eq!(facts(&line), Some(Facts { kind: Kind::Text, width: 22, ink: 15 }));
        let blank = StyledLine { text: "12:30> ".into(), body: 7, ..Default::default() };
        assert_eq!(facts(&blank).unwrap().width, 0);
    }
}
