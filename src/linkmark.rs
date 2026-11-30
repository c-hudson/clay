//! Link marks: how a link the game sent travels inside a line's text.
//!
//! Pueblo (src/pueblo.rs) marks a stretch of output as a link: a web address, a command
//! to send when it is clicked, or a picture. Clay keeps a line as text and nothing else -
//! on the wire, in the archive, in the reload state, in every client's cache - so the
//! link goes into the text too, as a private CSI sequence around the link's words:
//!
//! ```text
//! open    ESC [ kind ; KEY ; t1 ; t2 ... [ ; 0 ; h1 ; h2 ... ] z
//! close   ESC [ 0 z
//! ```
//!
//! `kind` is 1 (web address), 2 (command) or 3 (picture). `t` and `h` are the code points
//! of the target and of the hint, each plus [`OFFSET`]: a bare code point could be 40-48
//! or 100-107, which `encoding::has_background_color` reads as a background colour in any
//! CSI. `KEY` is the running Clay's own number (`App::link_key`).
//!
//! Why a CSI: every place that strips or measures escape codes - triggers, TF, the log's
//! reader, the row counters, older clients - already takes a CSI for nothing at all, so a
//! mark is zero columns wide everywhere without a single site knowing about it.
//!
//! Why a key: a mark nobody but Clay can write. The decoder can be made to let a `z` CSI
//! through (`encoding::strip_non_sgr_sequences`), and both GUIs turn the printable text
//! `\x1b` into a real ESC before they parse a line, so without the key a game or a player
//! could put a link of their own on the screen. A mark with another key is never a link:
//! [`pieces`] drops it and leaves its words as text.
//!
//! The same rules are app.js's `linkMarkPieces`, `stripLinkMarks` and `pictureBox`,
//! pinned to this file by a test.

use std::borrow::Cow;

/// Added to every code point in a mark.
pub const OFFSET: u32 = 1000;
/// The longest target (an address or a command) a mark carries, in characters.
pub const MAX_TARGET: usize = 512;
/// The longest hint, in characters.
pub const MAX_HINT: usize = 128;
/// The most rows a picture takes in an output pane.
pub const PICTURE_MAX_ROWS: usize = 16;
/// Ends the link the last open mark began.
pub const CLOSE: &str = "\x1b[0z";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A web address: opened in the browser.
    Url,
    /// A command: sent to the world the line belongs to.
    Command,
    /// A picture's address: drawn where the interface can, else a link.
    Picture,
}

impl Kind {
    fn code(self) -> u32 {
        match self {
            Kind::Url => 1,
            Kind::Command => 2,
            Kind::Picture => 3,
        }
    }

    fn from_code(code: u64) -> Option<Kind> {
        match code {
            1 => Some(Kind::Url),
            2 => Some(Kind::Command),
            3 => Some(Kind::Picture),
            _ => None,
        }
    }
}

/// What an open mark says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub kind: Kind,
    pub target: String,
    pub hint: String,
}

/// One stretch of a line, as [`pieces`] splits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    /// Text as it was, other escape codes included.
    Text(&'a str),
    /// A link begins. `raw` is the mark as written.
    Open { mark: Mark, raw: &'a str },
    /// The link ends.
    Close,
}

/// A key for a Clay that starts cold: random, at least 2^32 and below 2^52 (a whole number
/// in JavaScript, and never one of the small numbers a colour code is). 0 - no links -
/// when the random source fails.
pub fn new_key() -> u64 {
    let mut bytes = [0u8; 8];
    if getrandom::getrandom(&mut bytes).is_err() {
        return 0;
    }
    (u64::from_le_bytes(bytes) & ((1 << 52) - 1)) | (1 << 32)
}

/// The mark that opens a link, or `None` when there is nothing to link to: no key, an
/// empty target, one over [`MAX_TARGET`], or one holding a control character. The hint is
/// cut to [`MAX_HINT`].
pub fn open(kind: Kind, key: u64, target: &str, hint: &str) -> Option<String> {
    if key == 0 || target.is_empty() || target.chars().any(char::is_control) {
        return None;
    }
    if target.chars().count() > MAX_TARGET {
        return None;
    }
    let mut out = format!("\x1b[{};{}", kind.code(), key);
    for c in target.chars() {
        out.push_str(&format!(";{}", c as u32 + OFFSET));
    }
    let hint: String = hint.chars().filter(|c| !c.is_control()).take(MAX_HINT).collect();
    if !hint.is_empty() {
        out.push_str(";0");
        for c in hint.chars() {
            out.push_str(&format!(";{}", c as u32 + OFFSET));
        }
    }
    out.push('z');
    Some(out)
}

/// Whether `target` is an address a browser is sent to: http or https, nothing else.
pub fn is_web_address(target: &str) -> bool {
    let head = target.as_bytes();
    let starts = |scheme: &[u8]| head.len() > scheme.len() && head[..scheme.len()].eq_ignore_ascii_case(scheme);
    starts(b"http://") || starts(b"https://")
}

/// Every mark in `text`, whoever wrote it, as byte ranges in order.
pub fn mark_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    if !may_have_mark(text) {
        return out;
    }
    let mut at = 0;
    while let Some(range) = next_mark(text, at) {
        at = range.end;
        out.push(range);
    }
    out
}

/// Whether `text` can hold a mark at all: the cheap test in front of every walk.
#[inline]
pub fn may_have_mark(text: &str) -> bool {
    text.contains("\x1b[") && text.contains('z')
}

/// The next `ESC [ digits-and-semicolons z` at or after `from`: its byte range.
fn next_mark(text: &str, from: usize) -> Option<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i + 2 < bytes.len() {
        if bytes[i] == 0x1b && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'z' {
                return Some(i..j + 1);
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    None
}

enum Parsed {
    Open(Mark),
    Close,
    /// A `z` sequence that is neither: someone else's, or one with another key.
    Foreign,
}

/// What the parameters between `ESC [` and `z` say.
fn parse(params: &str, key: u64) -> Parsed {
    if params == "0" {
        return Parsed::Close;
    }
    let mut numbers = params.split(';').map(|p| p.parse::<u64>().ok());
    let (Some(Some(kind)), Some(Some(their_key))) = (numbers.next(), numbers.next()) else {
        return Parsed::Foreign;
    };
    let Some(kind) = Kind::from_code(kind) else {
        return Parsed::Foreign;
    };
    if key == 0 || their_key != key {
        return Parsed::Foreign;
    }
    let mut target = String::new();
    let mut hint = String::new();
    let mut in_hint = false;
    for number in numbers {
        match number {
            Some(0) if !in_hint => in_hint = true,
            Some(n) => {
                let Some(c) = n.checked_sub(OFFSET as u64).and_then(|n| u32::try_from(n).ok()).and_then(char::from_u32)
                else {
                    return Parsed::Foreign;
                };
                if c.is_control() {
                    return Parsed::Foreign;
                }
                if in_hint { hint.push(c) } else { target.push(c) }
            }
            None => return Parsed::Foreign,
        }
    }
    if target.is_empty() || target.chars().count() > MAX_TARGET {
        return Parsed::Foreign;
    }
    Parsed::Open(Mark { kind, target, hint })
}

/// `text` split at its marks. A mark with another key, or one that says nothing, is left
/// out and the words around it stay text. Balance is the reader's: a link that is never
/// closed ends with the line, and a close with nothing open means nothing.
pub fn pieces(text: &str, key: u64) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    if !may_have_mark(text) {
        if !text.is_empty() {
            out.push(Piece::Text(text));
        }
        return out;
    }
    let mut at = 0;
    while let Some(range) = next_mark(text, at) {
        if range.start > at {
            out.push(Piece::Text(&text[at..range.start]));
        }
        match parse(&text[range.start + 2..range.end - 1], key) {
            Parsed::Open(mark) => out.push(Piece::Open { mark, raw: &text[range.clone()] }),
            Parsed::Close => out.push(Piece::Close),
            Parsed::Foreign => {}
        }
        at = range.end;
    }
    if at < text.len() {
        out.push(Piece::Text(&text[at..]));
    }
    out
}

/// `text` without any mark, whatever its key: what is written wherever a mark has no
/// business - the session log, a line quoted back to the game, a terminal.
pub fn strip(text: &str) -> Cow<'_, str> {
    if !may_have_mark(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(range) = next_mark(text, at) {
        out.push_str(&text[at..range.start]);
        at = range.end;
    }
    if at == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// `text` with its command links made plain text and every other link kept: for a copy of
/// a line shown under another world (the Activity world), where a click could only send
/// the command to the wrong place.
pub fn strip_commands(text: &str, key: u64) -> Cow<'_, str> {
    if !may_have_mark(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    // Whether the link that is open was kept.
    let mut kept = false;
    for piece in pieces(text, key) {
        match piece {
            Piece::Text(t) => out.push_str(t),
            Piece::Open { mark, raw } => {
                kept = mark.kind != Kind::Command;
                if kept {
                    out.push_str(raw);
                }
            }
            Piece::Close => {
                if kept {
                    out.push_str(CLOSE);
                }
                kept = false;
            }
        }
    }
    Cow::Owned(out)
}

/// Where a picture is drawn: its size on screen and the rows it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureBox {
    pub width: f32,
    pub height: f32,
    pub rows: usize,
}

/// The one size rule for a picture, in every interface that draws one: never enlarged,
/// reduced to fit `avail_width` and [`PICTURE_MAX_ROWS`] rows of `row_height`, and given
/// whole rows. `None` for a picture with no size (it is then drawn as its link).
pub fn picture_box(natural: (f32, f32), avail_width: f32, row_height: f32) -> Option<PictureBox> {
    let (w, h) = natural;
    if !(w > 0.0 && h > 0.0 && avail_width > 0.0 && row_height > 0.0) {
        return None;
    }
    let max_height = PICTURE_MAX_ROWS as f32 * row_height;
    let scale = 1.0f32.min(avail_width / w).min(max_height / h);
    let (width, height) = (w * scale, h * scale);
    // A hair under a whole row is that row, not one more.
    let rows = ((height / row_height) - 0.001).ceil().max(1.0) as usize;
    Some(PictureBox { width, height, rows: rows.min(PICTURE_MAX_ROWS) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: u64 = 4_503_599_627_000_123;

    fn link(kind: Kind, target: &str, hint: &str, words: &str) -> String {
        format!("{}{}{}", open(kind, KEY, target, hint).unwrap(), words, CLOSE)
    }

    #[test]
    fn a_mark_reads_back_as_it_was_written() {
        let line = format!(
            "Exits: {} and {}.",
            link(Kind::Command, "goto #4", "Go north", "North"),
            link(Kind::Url, "https://example.com/a?b=1&c=é", "", "the map"),
        );
        let got = pieces(&line, KEY);
        assert_eq!(got.len(), 9, "{:?}", got);
        assert_eq!(got[0], Piece::Text("Exits: "));
        match &got[1] {
            Piece::Open { mark, .. } => {
                assert_eq!(mark, &Mark { kind: Kind::Command, target: "goto #4".into(), hint: "Go north".into() });
            }
            other => panic!("{:?}", other),
        }
        assert_eq!(got[2], Piece::Text("North"));
        assert_eq!(got[3], Piece::Close);
        match &got[5] {
            Piece::Open { mark, .. } => {
                assert_eq!(mark.kind, Kind::Url);
                assert_eq!(mark.target, "https://example.com/a?b=1&c=é");
                assert_eq!(mark.hint, "");
            }
            other => panic!("{:?}", other),
        }
        assert_eq!(got[8], Piece::Text("."));
    }

    #[test]
    fn a_mark_with_another_key_is_no_link() {
        let line = link(Kind::Command, "@destroy me", "", "free cookies");
        let got = pieces(&line, KEY + 1);
        assert!(got.iter().all(|p| !matches!(p, Piece::Open { .. })), "{:?}", got);
        assert!(got.contains(&Piece::Text("free cookies")));
        // No key at all: nothing is a link, and nothing can be written as one.
        assert!(pieces(&line, 0).iter().all(|p| !matches!(p, Piece::Open { .. })));
        assert_eq!(open(Kind::Command, 0, "look", ""), None);
    }

    #[test]
    fn what_cannot_be_a_target_makes_no_mark() {
        assert_eq!(open(Kind::Url, KEY, "", ""), None);
        assert_eq!(open(Kind::Command, KEY, "look\nquit", ""), None);
        assert_eq!(open(Kind::Url, KEY, &"a".repeat(MAX_TARGET + 1), ""), None);
        assert!(open(Kind::Url, KEY, &"a".repeat(MAX_TARGET), "").is_some());
        // A long hint is cut, not refused.
        let mark = open(Kind::Command, KEY, "look", &"h".repeat(MAX_HINT + 50)).unwrap();
        match &pieces(&mark, KEY)[0] {
            Piece::Open { mark, .. } => assert_eq!(mark.hint.chars().count(), MAX_HINT),
            other => panic!("{:?}", other),
        }
        // A sequence that only looks like one.
        for junk in ["\x1b[z", "\x1b[9;1z", "\x1b[2z", "\x1b[2;;1108z", &format!("\x1b[2;{};7z", KEY), &format!("\x1b[2;{}z", KEY)] {
            let line = format!("a{}b", junk);
            assert_eq!(pieces(&line, KEY), vec![Piece::Text("a"), Piece::Text("b")], "{:?}", junk);
        }
    }

    #[test]
    fn a_mark_is_nothing_to_everything_that_strips_escape_codes() {
        let target = "look (here) *now* +, -./0 defghijk";
        let line = format!("\x1b[1mBold {}\x1b[0m end", link(Kind::Command, target, "hint 0-9", "North"));
        assert_eq!(crate::util::strip_ansi_codes(&line), "Bold North end");
        assert_eq!(strip(&line), "\x1b[1mBold North\x1b[0m end");
        // The code points of ( ) * + , - . / 0 and d-k are 40-48 and 100-107: offset, they
        // are no background colour.
        let only = open(Kind::Command, KEY, target, "(0)").unwrap();
        assert!(!crate::encoding::has_background_color(&only));
        assert!(!crate::encoding::has_background_color(CLOSE));
        // A row's width is the words' width, and a mark never ends up half in a row.
        let rows = crate::rendering::wrap_ansi_line(&line, 10, 0);
        assert!(rows.len() > 1);
        for row in &rows {
            assert!(crate::util::strip_ansi_codes(row).chars().count() <= 10, "{:?}", row);
        }
        assert_eq!(
            rows.iter().map(|r| crate::util::strip_ansi_codes(r)).collect::<Vec<_>>().join("").replace(' ', ""),
            "BoldNorthend"
        );
    }

    #[test]
    fn stripping_leaves_ordinary_text_alone() {
        for plain in ["", "plain", "a\x1b[1mz\x1b[0m", "zzz \x1b[31mred\x1b[0m", "\x1b[5", "\x1b[12;"] {
            assert!(matches!(strip(plain), Cow::Borrowed(_)), "{:?}", plain);
            assert_eq!(strip(plain), plain);
            assert_eq!(strip_commands(plain, KEY), plain);
        }
        // Any `z` sequence goes, whoever wrote it.
        assert_eq!(strip("a\x1b[5zb\x1b[0zc"), "abc");
    }

    #[test]
    fn a_copy_under_another_world_keeps_every_link_but_the_commands() {
        let url = link(Kind::Url, "https://example.com/", "", "site");
        let picture = link(Kind::Picture, "https://example.com/a.png", "A map", "[image]");
        let line = format!("{} {} {}", link(Kind::Command, "goto #4", "", "North"), url, picture);
        assert_eq!(strip_commands(&line, KEY), format!("North {} {}", url, picture));
    }

    #[test]
    fn a_picture_is_never_enlarged_and_fits_the_pane() {
        let row = 16.0;
        // Small: its own size, the rows it needs.
        let b = picture_box((64.0, 40.0), 800.0, row).unwrap();
        assert_eq!((b.width, b.height, b.rows), (64.0, 40.0, 3));
        // Exactly whole rows is not one more.
        assert_eq!(picture_box((64.0, 32.0), 800.0, row).unwrap().rows, 2);
        // Tall: down to the row cap, its shape kept.
        let b = picture_box((1000.0, 1000.0), 800.0, row).unwrap();
        assert_eq!(b.rows, PICTURE_MAX_ROWS);
        assert!((b.height - 256.0).abs() < 0.01 && (b.width - 256.0).abs() < 0.01, "{:?}", b);
        // Wide: down to the pane.
        let b = picture_box((1600.0, 100.0), 800.0, row).unwrap();
        assert!((b.width - 800.0).abs() < 0.01 && (b.height - 50.0).abs() < 0.01, "{:?}", b);
        assert_eq!(b.rows, 4);
        // Nothing to draw.
        assert_eq!(picture_box((0.0, 10.0), 800.0, row), None);
        assert_eq!(picture_box((10.0, 10.0), 0.0, row), None);
    }

    #[test]
    fn keys_are_whole_numbers_a_page_can_hold() {
        for _ in 0..50 {
            let key = new_key();
            assert!((1u64 << 32..1u64 << 52).contains(&key), "{}", key);
        }
    }
}
