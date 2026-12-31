//! One line of MUD text -> what the output view paints.
//!
//! A port of the web client's per-line pipeline (`app.js`: `insertWordBreaks` ->
//! `parseAnsi` -> `renderBlockElements` -> `linkifyUrls`), so a line looks the same in
//! the native GUI as in the WebView. app.js is the spec, quirks included: SGR 1 turns an
//! already-set 30-37 colour bright, SGR 22 and 2 (dim) are ignored, and only the 38/48
//! forms app.js understands are honoured.

use std::sync::OnceLock;

use regex::Regex;

use super::boxdraw::is_box_drawing;
use crate::linkmark;

pub type Rgb = [u8; 3];

/// The colours a line is styled with: the theme's 16 ANSI colours, its default text and
/// background colours, and the link colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub ansi: [Rgb; 16],
    pub fg: Rgb,
    pub bg: Rgb,
    pub link: Rgb,
}

impl Palette {
    pub fn from_theme(t: &crate::theme::ThemeColors) -> Self {
        let c = |c: &crate::theme::ThemeColor| [c.r, c.g, c.b];
        let mut ansi = [[0u8; 3]; 16];
        for (i, slot) in ansi.iter_mut().enumerate() {
            *slot = c(&t.ansi[i]);
        }
        Palette { ansi, fg: c(&t.fg), bg: c(&t.bg), link: c(&t.link) }
    }
}

/// How a run is drawn when it isn't ordinary text (app.js `renderBlockElements`): as exact
/// cells, one column wide and one row tall each, painted over everything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// Spaces on a coloured background: plain background cells.
    Space,
    /// A block element (U+2580-U+259F), drawn as its exact shape in the run's colour.
    Block(char),
    /// A box-drawing character (U+2500-U+257F), drawn as exact lines that meet the
    /// neighbouring cells' (see `boxdraw`). The WebView draws these from a fallback font,
    /// whose columns and line height don't match the output's.
    Box(char),
}

/// A Discord custom emoji (`<:name:id>`, or `<a:name:id>` when animated), which app.js
/// `convertDiscordEmojis` turns into an image from Discord's CDN.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiscordEmoji {
    /// Digits only.
    pub id: String,
    /// `[A-Za-z0-9_]` only: what the web shows as the image's alt text, `:name:`.
    pub name: String,
    pub animated: bool,
}

/// Stands in for a Discord emoji in [`StyledLine::text`]: one character, which line
/// breaking treats as an inline object (UAX #14 class CB), as browsers treat an image.
pub const EMOJI_PLACEHOLDER: char = '\u{FFFC}';

/// Where a link the game marked goes (src/linkmark.rs): what a run's `target` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A web address: a click opens it in the browser.
    Url(String),
    /// A command: a click sends it to the line's world. `hint` is the game's word on it.
    Command { command: String, hint: String },
    /// A picture's address. Its run's text is what is shown when the picture can't be;
    /// `alt` is the game's own name for it (empty when it gave none).
    Picture { url: String, alt: String },
}

/// One marked link of a line: its bytes in [`StyledLine::text`] and its target's index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    pub range: std::ops::Range<usize>,
    pub target: usize,
}

/// A line that is a picture ([`StyledLine::picture`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureSpan<'a> {
    /// Where the picture's own text starts: what is before it is the line's prefix.
    pub start: usize,
    pub url: &'a str,
}

/// A styled stretch of [`StyledLine::text`].
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// Length in bytes.
    pub len: usize,
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub blink: bool,
    pub link: bool,
    /// Drawn as cells rather than glyphs. The characters stay in `text` for copying.
    pub cell: Option<Cell>,
    /// A Discord emoji: the run is its one [`EMOJI_PLACEHOLDER`].
    pub emoji: Option<std::sync::Arc<DiscordEmoji>>,
    /// Part of a link the game marked: its place in [`StyledLine::targets`].
    pub target: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyledLine {
    /// The text as displayed and copied: escape sequences removed.
    pub text: String,
    /// Contiguous runs covering all of `text`.
    pub runs: Vec<Run>,
    /// Byte offsets where `insertWordBreaks` would have inserted a zero-width space: extra
    /// wrap opportunities inside long words. Kept out of `text`, so copying needs no
    /// clean-up.
    pub breaks: Vec<usize>,
    /// A background behind the whole line, edge to edge (`/highlight`).
    pub line_bg: Option<Rgb>,
    /// New Indicator's background style on a line this client owns: the output paints the
    /// green glow behind the first cells of each of its rows (src/newbg.rs).
    pub new_glow: bool,
    /// Where the line's marked links go, in the order they open (`Run::target`).
    pub targets: Vec<Target>,
    /// The byte the line's own text starts at: what is before it Clay put there (F2's time,
    /// ▶, 🛢️).
    pub body: usize,
}

impl StyledLine {
    /// The marked links in order, each with the bytes its text takes. A link with no text
    /// is not listed.
    pub fn links(&self) -> Vec<LinkSpan> {
        let mut out: Vec<LinkSpan> = Vec::new();
        if self.targets.is_empty() {
            return out;
        }
        let mut at = 0;
        for r in &self.runs {
            if let Some(t) = r.target {
                match out.last_mut() {
                    Some(last) if last.target == t as usize && last.range.end == at => last.range.end = at + r.len,
                    _ => out.push(LinkSpan { range: at..at + r.len, target: t as usize }),
                }
            }
            at += r.len;
        }
        out
    }

    /// The command links in order: bytes, command, hint. A link's number in its line -
    /// what link mode knows it by - is its place here.
    pub fn command_links(&self) -> Vec<(std::ops::Range<usize>, &str, &str)> {
        self.links()
            .into_iter()
            .filter_map(|l| match self.targets.get(l.target) {
                Some(Target::Command { command, hint }) => Some((l.range, command.as_str(), hint.as_str())),
                _ => None,
            })
            .collect()
    }

    /// The line as a picture: it holds one picture and nothing after it (the server puts a
    /// picture on a line of its own; a timestamp, a `▶` or a world's name may come before).
    /// Any other line with a picture's mark shows it as a link.
    pub fn picture(&self) -> Option<PictureSpan<'_>> {
        if self.targets.is_empty() {
            return None;
        }
        let mut pictures = self.targets.iter().enumerate().filter_map(|(i, t)| match t {
            Target::Picture { url, .. } => Some((i, url.as_str())),
            _ => None,
        });
        let (index, url) = pictures.next()?;
        if pictures.next().is_some() {
            return None;
        }
        let (mut at, mut start) = (0, None);
        for r in &self.runs {
            let its = r.target.is_some_and(|t| t as usize == index);
            match start {
                None if its => start = Some(at),
                Some(_) if !its => return None,
                _ => {}
            }
            at += r.len;
        }
        start.map(|start| PictureSpan { start, url })
    }
}

/// Settings that change how a line is styled.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleOptions {
    /// `color_offset_percent`: pushes text colours away from a background they nearly
    /// match. 0 is off.
    pub color_offset_percent: u32,
    /// Turn Discord emoji tags into emoji (off while tags are shown, F2).
    pub discord_emoji: bool,
    /// The server's `InitialState.link_key`: only a mark carrying it is a link
    /// (src/linkmark.rs). 0: nothing is.
    pub link_key: u64,
}

impl Default for StyleOptions {
    fn default() -> Self {
        StyleOptions { color_offset_percent: 0, discord_emoji: true, link_key: 0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Colour {
    Default,
    /// An entry of the 16-colour palette (app.js's `ansi-*` classes).
    Index(u8),
    /// An explicit colour (app.js's inline `rgb()` styles).
    Rgb(Rgb),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sgr {
    fg: Colour,
    bg: Colour,
    bold: bool,
    italic: bool,
    underline: bool,
    blink: bool,
    reversed: bool,
}

impl Sgr {
    const RESET: Sgr = Sgr {
        fg: Colour::Default,
        bg: Colour::Default,
        bold: false,
        italic: false,
        underline: false,
        blink: false,
        reversed: false,
    };

    fn apply(&mut self, params: &str, palette: &Palette) {
        let codes: Vec<u32> = params.split(';').map(|c| c.parse().unwrap_or(0)).collect();
        let mut i = 0;
        while i < codes.len() {
            match codes[i] {
                0 => *self = Sgr::RESET,
                1 => {
                    self.bold = true;
                    if let Colour::Index(n) = self.fg {
                        if n < 8 {
                            self.fg = Colour::Index(n + 8);
                        }
                    }
                }
                3 => self.italic = true,
                4 => self.underline = true,
                5 | 6 => self.blink = true,
                7 => self.reversed = true,
                27 => self.reversed = false,
                n @ 30..=37 => {
                    let n = (n - 30) as u8;
                    self.fg = Colour::Index(if self.bold { n + 8 } else { n });
                }
                38 => {
                    if let Some(c) = extended_colour(&codes, &mut i, palette) {
                        self.fg = c;
                    }
                }
                39 => self.fg = Colour::Default,
                n @ 40..=47 => self.bg = Colour::Index((n - 40) as u8),
                48 => {
                    if let Some(c) = extended_colour(&codes, &mut i, palette) {
                        self.bg = c;
                    }
                }
                49 => self.bg = Colour::Default,
                n @ 90..=97 => self.fg = Colour::Index((n - 90) as u8 + 8),
                n @ 100..=107 => self.bg = Colour::Index((n - 100) as u8 + 8),
                _ => {}
            }
            i += 1;
        }
    }
}

/// `38;5;N` / `38;2;R;G;B` (and the 48 forms), advancing `i` past what was consumed.
/// Anything else after a 38/48 is left for the main loop, as app.js does.
fn extended_colour(codes: &[u32], i: &mut usize, palette: &Palette) -> Option<Colour> {
    match codes.get(*i + 1) {
        Some(5) if codes.len() > *i + 2 => {
            let rgb = colour_256(codes[*i + 2], palette);
            *i += 2;
            Some(Colour::Rgb(rgb))
        }
        Some(2) if codes.len() > *i + 4 => {
            let c = |v: u32| v.min(255) as u8;
            let rgb = [c(codes[*i + 2]), c(codes[*i + 3]), c(codes[*i + 4])];
            *i += 4;
            Some(Colour::Rgb(rgb))
        }
        _ => None,
    }
}

/// xterm's 256-colour palette: the theme's 16, the 6x6x6 cube on xterm's levels, then
/// 24 greys.
fn colour_256(n: u32, palette: &Palette) -> Rgb {
    const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match n {
        0..=15 => palette.ansi[n as usize],
        16..=231 => {
            let n = (n - 16) as usize;
            [CUBE[n / 36], CUBE[(n % 36) / 6], CUBE[n % 6]]
        }
        _ => {
            let g = ((n.min(255) - 232) * 10 + 8) as u8;
            [g, g, g]
        }
    }
}

/// The colours a chunk of text is actually drawn with, after reverse video.
struct Effective {
    fg: Rgb,
    bg: Option<Rgb>,
}

fn effective(s: &Sgr, palette: &Palette) -> Effective {
    let resolve = |c: Colour| match c {
        Colour::Default => None,
        Colour::Index(n) => Some(palette.ansi[n as usize]),
        Colour::Rgb(rgb) => Some(rgb),
    };
    let fg = resolve(s.fg).unwrap_or(palette.fg);
    let bg = resolve(s.bg);
    if s.reversed {
        // app.js applyReverseVideo: swap, resolving a default background to the theme's.
        Effective { fg: bg.unwrap_or(palette.bg), bg: Some(fg) }
    } else {
        Effective { fg, bg }
    }
}

/// Color Offset: `crate::contrast::adjust` (app.js `adjustFgForContrast` is its port),
/// against the run's own background or, where it sets none, the theme's.
fn adjust_for_contrast(fg: Rgb, bg: Option<Rgb>, palette: &Palette, percent: u32) -> Rgb {
    crate::contrast::adjust(fg, bg.unwrap_or(palette.bg), percent)
}

fn is_block_element(c: char) -> bool {
    ('\u{2580}'..='\u{259F}').contains(&c)
}

/// A character that is drawn in a box one cell wide if its glyph isn't (`glyph_fit`): a
/// symbol, punctuation, an "other number" or a Greek letter above Latin-1, one column
/// wide, outside the ranges drawn as cells (box drawing, block elements) and the
/// right-to-left scripts. app.js's EMOJI_TEXT_OR_FIT is the same rule.
pub fn glyph_fit_candidate(c: char) -> bool {
    use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
    use unicode_width::UnicodeWidthChar;
    let cp = c as u32;
    if cp <= 0xA0 || (0x0590..=0x08FF).contains(&cp) || (0x2500..=0x259F).contains(&cp) || c.width() != Some(1) {
        return false;
    }
    matches!(c.general_category_group(), GeneralCategoryGroup::Symbol | GeneralCategoryGroup::Punctuation)
        || c.general_category() == GeneralCategory::OtherNumber
        || (0x0370..=0x03FF).contains(&cp)
        || (0x1F00..=0x1FFF).contains(&cp)
}

/// How a glyph `advance` wide is drawn in a cell `cell` wide: `None` when it fits (to a
/// thousandth, as app.js's glyphFitStyle: 2% off still puts a row of 80 a column and a
/// half out), else its offset into the cell and the scale of its font size - centred,
/// and drawn smaller when wider. A fallback font's ■ and ☼ in FANSI art made every row
/// holding one end to the right of the rest (user report 2026-10-25).
pub fn glyph_fit(advance: f32, cell: f32) -> Option<GlyphFit> {
    if advance <= 0.0 || cell <= 0.0 || (advance / cell - 1.0).abs() < 0.001 {
        return None;
    }
    let scale = (cell / advance).min(1.0);
    Some(GlyphFit { dx: (cell - advance * scale) / 2.0, scale })
}

/// A glyph drawn in its cell (`glyph_fit`): `dx` from the cell's left edge, its font
/// size times `scale`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphFit {
    pub dx: f32,
    pub scale: f32,
}

/// One element of a line once escape sequences are recognised.
enum Token<'a> {
    Text(&'a str),
    Sgr(&'a str),
}

/// Splits a line into text and SGR sequences, dropping every other CSI sequence, any
/// ESC that doesn't start one, the ␛ control picture, and SGR leftovers whose ESC was
/// lost (`[0m`, `[1;32m`), as app.js's `parseAnsi` does.
fn tokenize(line: &str) -> Vec<Token<'_>> {
    static CSI: OnceLock<Regex> = OnceLock::new();
    let csi = CSI.get_or_init(|| {
        Regex::new(r"\x1b\[([0-9;?]*)([A-Za-z@`~])|\x1b|\x{241b}|\[[0-9;]*m").unwrap()
    });
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut last = 0;
    for m in csi.find_iter(line) {
        let s = m.as_str();
        // A leftover `[..m` only goes when no letter follows, so `[match(` and `[menu]`
        // survive (app.js's negative lookahead).
        if s.starts_with('[') {
            let next = bytes.get(m.end()).copied().unwrap_or(b' ');
            if next.is_ascii_alphabetic() {
                continue;
            }
        }
        if m.start() > last {
            out.push(Token::Text(&line[last..m.start()]));
        }
        last = m.end();
        if let Some(rest) = s.strip_prefix("\x1b[") {
            if let Some(params) = rest.strip_suffix('m') {
                if !params.contains('?') {
                    out.push(Token::Sgr(params));
                }
            }
        }
    }
    if last < line.len() {
        out.push(Token::Text(&line[last..]));
    }
    out
}

/// Where `insertWordBreaks` puts its zero-width spaces: after a break character, once
/// the word it's in has passed 15 characters. Counted over the display text with Discord
/// emoji tags treated as one unit, the same as app.js.
fn word_breaks(text: &str) -> Vec<usize> {
    const BREAK_CHARS: &[char] = &[']', ')', ',', '\\', '/', '-', '_', '&', '=', '?', ';'];
    static DISCORD: OnceLock<Regex> = OnceLock::new();
    let discord = DISCORD.get_or_init(|| Regex::new(r"^<a?:[A-Za-z0-9_]+:\d+>").unwrap());
    let mut breaks = Vec::new();
    let mut word_len = 0usize;
    let mut skip_to = 0usize;
    for (i, c) in text.char_indices() {
        if i < skip_to {
            continue;
        }
        if c == '<' {
            if let Some(m) = discord.find(&text[i..]) {
                skip_to = i + m.end();
                continue;
            }
        }
        if c == EMOJI_PLACEHOLDER {
            // An emoji that replaced its tag: the tag counted nothing either.
            continue;
        }
        if c.is_whitespace() {
            word_len = 0;
        } else {
            word_len += 1;
            if word_len > 15 && BREAK_CHARS.contains(&c) {
                breaks.push(i + c.len_utf8());
            }
        }
    }
    breaks
}

/// URLs app.js `linkifyUrls` would turn into links, as byte ranges of `text`.
fn link_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    static URL: OnceLock<Regex> = OnceLock::new();
    let url = URL.get_or_init(|| {
        Regex::new(
            r#"(?i)(?-u:\b)(?:https?://|www\.)[^\s<>"'\x{201C}\x{201D}\x{2018}\x{2019}]*[^\s<>"'\x{201C}\x{201D}\x{2018}\x{2019}.,;:!?)\]}>]"#,
        )
        .unwrap()
    });
    url.find_iter(text).map(|m| m.range()).collect()
}

/// app.js `stripMudTag`: drop a leading MUD channel tag and its space. Only for an
/// unindented line starting (after any SGR codes) with `[name(content)...] ` or
/// `[name:] `; the SGR codes before the tag are kept. Skipped when tags are shown (F2).
pub fn strip_mud_tag(line: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    if line.starts_with(char::is_whitespace) {
        return Cow::Borrowed(line);
    }
    let bytes = line.as_bytes();
    let mut i = 0;
    // Skip leading escape sequences (to the first letter, as app.js does).
    while i + 1 < bytes.len() && bytes[i] == 0x1b && bytes[i + 1] == b'[' {
        let mut j = i + 2;
        while j < bytes.len() && !bytes[j].is_ascii_alphabetic() {
            j += 1;
        }
        i = (j + 1).min(bytes.len());
    }
    let rest = &line[i..];
    let Some(inner) = rest.strip_prefix('[') else { return Cow::Borrowed(line) };
    let Some(end) = inner.find(']') else { return Cow::Borrowed(line) };
    let tag = &inner[..end];
    let is_tag = match tag.find('(') {
        Some(open) if open > 0 => tag[open..].find(')').is_some_and(|close| close > 1),
        _ => tag.chars().count() > 1 && tag.ends_with(':'),
    };
    match inner[end + 1..].strip_prefix(' ') {
        Some(after) if is_tag => Cow::Owned(format!("{}{}", &line[..i], after)),
        _ => Cow::Borrowed(line),
    }
}

/// Style one line of output, as app.js does for the WebView.
pub fn style_line(line: &str, palette: &Palette, opts: &StyleOptions) -> StyledLine {
    let mut out = StyledLine::default();
    let mut sgr = Sgr::RESET;
    // The game's links come out first, from the line as it arrived (src/linkmark.rs): a
    // mark is found before the printable text `\x1b` is made a real escape below, and only
    // with the server's key, so nothing a game or a player writes can become a link. The
    // colour state runs on across the pieces. A line with no mark takes the old path.
    if opts.link_key != 0 && linkmark::may_have_mark(line) {
        let mut target = None;
        for piece in linkmark::pieces(line, opts.link_key) {
            match piece {
                linkmark::Piece::Text(text) => style_text(&mut out, text, &mut sgr, target, palette, opts),
                linkmark::Piece::Open { mark, .. } => target = add_target(&mut out, mark),
                linkmark::Piece::Close => target = None,
            }
        }
    } else {
        style_text(&mut out, line, &mut sgr, None, palette, opts);
    }
    out.breaks = word_breaks(&out.text);
    out
}

/// Remember where a mark's link goes; its index is what the link's runs carry. An address
/// that is not the web's is no link (the server writes none; this is the second lock).
fn add_target(out: &mut StyledLine, mark: linkmark::Mark) -> Option<u16> {
    let index = u16::try_from(out.targets.len()).ok()?;
    let target = match mark.kind {
        linkmark::Kind::Command => Target::Command { command: mark.target, hint: mark.hint },
        linkmark::Kind::Url if linkmark::is_web_address(&mark.target) => Target::Url(mark.target),
        linkmark::Kind::Picture if linkmark::is_web_address(&mark.target) => Target::Picture { url: mark.target, alt: mark.hint },
        _ => return None,
    };
    out.targets.push(target);
    Some(index)
}

/// One stretch of a line with no link mark in it: its escape sequences read, its text
/// added under `target` (the link it is inside, if any).
fn style_text(out: &mut StyledLine, line: &str, sgr: &mut Sgr, target: Option<u16>, palette: &Palette, opts: &StyleOptions) {
    // Some servers send the escape as literal text.
    let normalized;
    let line = if line.contains("\\x1b") || line.contains("\\u001b") || line.contains("\\X1B") {
        static LITERAL: OnceLock<Regex> = OnceLock::new();
        let re = LITERAL.get_or_init(|| Regex::new(r"(?i)\\x1b|\\u001b").unwrap());
        normalized = re.replace_all(line, "\x1b").into_owned();
        normalized.as_str()
    } else {
        line
    };
    for token in tokenize(line) {
        match token {
            Token::Sgr(params) => sgr.apply(params, palette),
            Token::Text(chunk) => push_chunk(out, chunk, sgr, target, palette, opts),
        }
    }
}

/// One chunk of text under one SGR state: app.js emits each as its own span, which is
/// also why a URL never continues across a colour change. Inside a marked link the text
/// is the link's: drawn as a link, and never searched for an address of its own.
fn push_chunk(out: &mut StyledLine, chunk: &str, sgr: &Sgr, target: Option<u16>, palette: &Palette, opts: &StyleOptions) {
    let eff = effective(sgr, palette);
    let text_fg = adjust_for_contrast(eff.fg, eff.bg, palette, opts.color_offset_percent);
    let base = Run {
        len: 0,
        fg: text_fg,
        bg: eff.bg,
        bold: sgr.bold,
        italic: sgr.italic,
        underline: sgr.underline,
        blink: sgr.blink,
        link: false,
        cell: None,
        emoji: None,
        target,
    };
    // Links are found first, on the text with its tags (app.js links before it converts
    // emoji; a URL can't contain `<` or `>`, so the two never overlap).
    let links = if target.is_some() { Vec::new() } else { link_ranges(chunk) };
    let emoji = if opts.discord_emoji { discord_tags(chunk) } else { Vec::new() };
    let mut next_emoji = emoji.iter().peekable();

    for (i, c) in chunk.char_indices() {
        while next_emoji.peek().is_some_and(|(r, _)| i >= r.end) {
            next_emoji.next();
        }
        if let Some((range, e)) = next_emoji.peek() {
            if i > range.start {
                continue;
            }
            if i == range.start {
                // An image in the span: its background, but no underline (text decoration
                // isn't drawn across an image) and not the link colour.
                let run = Run {
                    len: EMOJI_PLACEHOLDER.len_utf8(),
                    underline: false,
                    emoji: Some(std::sync::Arc::new(e.clone())),
                    ..base.clone()
                };
                out.text.push(EMOJI_PLACEHOLDER);
                out.runs.push(run);
                continue;
            }
        }
        out.text.push(c);
        let mut run = base.clone();
        run.len = c.len_utf8();
        // Color Offset leaves a picture's strokes as the line has them (contrast.rs).
        if crate::contrast::is_picture_char(c) {
            run.fg = eff.fg;
        }
        if target.is_some() || links.iter().any(|r| r.contains(&i)) {
            run.link = true;
            run.fg = palette.link;
            run.underline = true;
        }
        if eff.bg.is_some() {
            match c {
                ' ' => run.cell = Some(Cell::Space),
                c if is_block_element(c) => run.cell = Some(Cell::Block(c)),
                c if is_box_drawing(c) => run.cell = Some(Cell::Box(c)),
                _ => {}
            }
        } else if is_block_element(c) {
            run.cell = Some(Cell::Block(c));
        } else if is_box_drawing(c) {
            run.cell = Some(Cell::Box(c));
        }
        push_run(out, run);
    }
}

/// app.js `convertDiscordEmojis`: every `<:name:id>` / `<a:name:id>`, with its byte range.
fn discord_tags(text: &str) -> Vec<(std::ops::Range<usize>, DiscordEmoji)> {
    static TAG: OnceLock<Regex> = OnceLock::new();
    let tag = TAG.get_or_init(|| Regex::new(r"<(a?):([A-Za-z0-9_]+):(\d+)>").unwrap());
    tag.captures_iter(text)
        .map(|c| {
            let e = DiscordEmoji { id: c[3].to_string(), name: c[2].to_string(), animated: !c[1].is_empty() };
            (c.get(0).unwrap().range(), e)
        })
        .collect()
}

/// Append a one-character run, merging it into the previous run when nothing differs.
fn push_run(out: &mut StyledLine, run: Run) {
    if let Some(last) = out.runs.last_mut().filter(|l| l.emoji.is_none()) {
        let same = last.fg == run.fg
            && last.bg == run.bg
            && last.bold == run.bold
            && last.italic == run.italic
            && last.underline == run.underline
            && last.blink == run.blink
            && last.link == run.link
            && last.cell == run.cell
            && last.target == run.target;
        if same {
            last.len += run.len;
            return;
        }
    }
    out.runs.push(run);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> Palette {
        Palette::from_theme(&crate::theme::ThemeColors::dark_default())
    }

    fn style(s: &str) -> StyledLine {
        style_line(s, &palette(), &StyleOptions::default())
    }

    #[test]
    fn plain_text_is_one_default_run() {
        let l = style("hello world");
        assert_eq!(l.text, "hello world");
        assert_eq!(l.runs.len(), 1);
        assert_eq!(l.runs[0].fg, palette().fg);
        assert_eq!(l.runs[0].bg, None);
    }

    #[test]
    fn sgr_colours_and_bold_upgrade() {
        let p = palette();
        let l = style("\x1b[31mred\x1b[1mbright\x1b[0m plain");
        assert_eq!(l.text, "redbright plain");
        assert_eq!(l.runs[0].fg, p.ansi[1]);
        // SGR 1 after 31 turns the red bright, as app.js does.
        assert_eq!(l.runs[1].fg, p.ansi[9]);
        assert!(l.runs[1].bold);
        assert_eq!(l.runs[2].fg, p.fg);
        // 30-37 after bold is set comes out bright.
        assert_eq!(style("\x1b[1;32mx").runs[0].fg, p.ansi[10]);
    }

    #[test]
    fn extended_colours() {
        assert_eq!(style("\x1b[38;5;196mx").runs[0].fg, [255, 0, 0]);
        assert_eq!(style("\x1b[38;5;244mx").runs[0].fg, [128, 128, 128]);
        assert_eq!(style("\x1b[38;2;1;2;3mx").runs[0].fg, [1, 2, 3]);
        assert_eq!(style("\x1b[48;2;9;8;7mx").runs[0].bg, Some([9, 8, 7]));
    }

    #[test]
    fn reverse_video_swaps_with_the_theme_background() {
        let p = palette();
        let l = style("\x1b[7mx");
        assert_eq!(l.runs[0].fg, p.bg);
        assert_eq!(l.runs[0].bg, Some(p.fg));
    }

    #[test]
    fn other_csi_and_stray_escapes_are_dropped() {
        assert_eq!(style("a\x1b[2Jb\x1b[37gc\x1bd\u{241b}e").text, "abcde");
        // An SGR whose ESC was lost is scrubbed, but `[match(` is not.
        assert_eq!(style("x[0m y [match(").text, "x y [match(");
        // ...nor when a letter follows (app.js's negative lookahead).
        assert_eq!(style("x[0my").text, "x[0my");
    }

    #[test]
    fn coloured_spaces_and_blocks_are_cells() {
        let l = style("\x1b[41m  \x1b[0m▀▀x");
        assert_eq!(l.runs[0].cell, Some(Cell::Space));
        assert_eq!(l.runs[0].len, 2);
        assert_eq!(l.runs[1].cell, Some(Cell::Block('▀')));
        assert_eq!(l.runs[2].cell, None);
    }

    /// The FANSI symbols a fallback font draws at other widths are fitted; letters, ASCII,
    /// the ranges already drawn as cells, wide characters and right-to-left text are not.
    #[test]
    fn symbols_not_one_cell_wide_are_fitted() {
        for c in ['■', '☼', '≡', '↔', '►', '▲', '∟', '⌂', '°', '±', 'α', 'Ω', '½', '‼', '§', '€', '🬀'] {
            assert!(glyph_fit_candidate(c), "{c:?} U+{:04X}", c as u32);
        }
        for c in ['a', '#', '-', ' ', '\u{a0}', 'é', 'Ж', '▄', '█', '│', '═', '中', '。', '،', 'א', '\u{301}', '😀'] {
            assert!(!glyph_fit_candidate(c), "{c:?} U+{:04X}", c as u32);
        }
        // ■ measured on Android: 5.25 against a 4.2 cell.
        let f = glyph_fit(5.25, 4.2).unwrap();
        assert!((f.scale - 0.8).abs() < 1e-6 && f.dx.abs() < 1e-6, "{f:?}");
        let narrow = glyph_fit(3.0, 4.0).unwrap();
        assert_eq!(narrow, GlyphFit { dx: 0.5, scale: 1.0 });
        assert_eq!(glyph_fit(4.2, 4.2), None);
        assert_eq!(glyph_fit(4.202, 4.2), None, "within a thousandth fits");
        assert!(glyph_fit(4.2126, 4.2).is_some(), "0.3% off (Firefox's ■ on Linux) does not");
        assert_eq!(glyph_fit(0.0, 4.2), None);
    }

    /// app.js fits the same characters to the same tolerance (EMOJI_TEXT_OR_FIT,
    /// glyphFitStyle): both clients must put the same symbols on the grid.
    #[test]
    fn app_js_fits_the_same_symbols() {
        let js = include_str!("../../web/app.js");
        for part in [
            r"(?=[^\\x00-\\xA0])(?![\\u0590-\\u08FF\\u2500-\\u259F])[\\p{S}\\p{P}\\p{No}\\u0370-\\u03FF\\u1F00-\\u1FFF]",
            "charCells(c.codePointAt(0)) === 1 ? glyphFitStyle(",
            "if (Math.abs(r - 1) < 0.001) return '';",
        ] {
            assert!(js.contains(part), "app.js no longer has {part:?}: keep it and glyph_fit_candidate/glyph_fit in step");
        }
    }

    /// A shade is a shade cell whatever its background (user choice 2026-12-02: dots of the
    /// text colour over the background, src/shade.rs), never a blended full block.
    #[test]
    fn a_shade_stays_a_shade_cell_on_a_background() {
        let p = palette();
        let l = style("\x1b[37;44m▒");
        assert_eq!(l.runs[0].cell, Some(Cell::Block('▒')));
        assert_eq!((l.runs[0].fg, l.runs[0].bg), (p.ansi[7], Some(p.ansi[4])));
        assert_eq!(style("▒").runs[0].cell, Some(Cell::Block('▒')));
    }

    #[test]
    fn urls_are_links_in_the_link_colour() {
        let p = palette();
        let l = style("see https://example.com/a?b=1. ok");
        let link: String = l
            .runs
            .iter()
            .scan(0, |at, r| {
                let s = *at;
                *at += r.len;
                Some((s, r))
            })
            .filter(|(_, r)| r.link)
            .map(|(s, r)| l.text[s..s + r.len].to_string())
            .collect();
        assert_eq!(link, "https://example.com/a?b=1");
        assert!(l.runs.iter().filter(|r| r.link).all(|r| r.fg == p.link && r.underline));
    }

    #[test]
    fn word_breaks_follow_insert_word_breaks() {
        // "aaaaaaaaaaaaaaaa/" is a 17-character word: a break after the slash.
        let l = style("aaaaaaaaaaaaaaaa/bbb short/x");
        assert_eq!(l.breaks, vec![17]);
        // A Discord emoji tag doesn't count toward the word.
        assert!(style("<:a_very_long_emoji_name:123456>").breaks.is_empty());
    }

    #[test]
    fn mud_tags_are_stripped_like_app_js() {
        assert_eq!(strip_mud_tag("[chat(ooc)] Bob: hi"), "Bob: hi");
        assert_eq!(strip_mud_tag("[Newbie:] hi"), "hi");
        assert_eq!(strip_mud_tag("\x1b[36m[chat(ooc)] hi"), "\x1b[36mhi");
        // Not tags: no paren content, no trailing colon, indented, no space after.
        assert_eq!(strip_mud_tag("[Newbie] Alice"), "[Newbie] Alice");
        assert_eq!(strip_mud_tag("[x()] y"), "[x()] y");
        assert_eq!(strip_mud_tag("  [chat(ooc)] hi"), "  [chat(ooc)] hi");
        assert_eq!(strip_mud_tag("[chat(ooc)]hi"), "[chat(ooc)]hi");
    }

    #[test]
    fn colour_offset_lightens_text_close_to_the_background() {
        let opts = StyleOptions { color_offset_percent: 50, ..StyleOptions::default() };
        let l = style_line("\x1b[30mx", &palette(), &opts);
        assert_ne!(l.runs[0].fg, palette().ansi[0]);
        // The report's line (2026-12-02): a dark 24-bit blue, judged against the theme's
        // own background, comes out readable; the old RGB-distance rule never touched it.
        let l = style_line("\x1b[38;2;0;0;160mKrin says, \"hi\"\x1b[0m", &palette(), &opts);
        assert_ne!(l.runs[0].fg, [0, 0, 160]);
        assert!(crate::contrast::contrast_ratio(l.runs[0].fg, palette().bg) >= crate::contrast::target_ratio(50));
        let off = style_line("\x1b[38;2;0;0;160mx", &palette(), &StyleOptions::default());
        assert_eq!(off.runs[0].fg, [0, 0, 160]);
    }

    #[test]
    fn colour_offset_leaves_a_pictures_strokes_alone() {
        // The report's cells (ANSI City, 2026-12-02): a car's window, 67 on 196, and the
        // spire's `╔` and `▐`, light grey on lighter grey; the letter after each is text.
        let opts = StyleOptions { color_offset_percent: 35, ..StyleOptions::default() };
        for (line, fg) in [
            ("\x1b[38;5;67m\x1b[48;5;196m■x", [95, 135, 175]),
            ("\x1b[38;5;252m\x1b[48;5;7m╔x", [208, 208, 208]),
            ("\x1b[38;5;252m\x1b[48;5;253m▐x", [208, 208, 208]),
        ] {
            let l = style_line(line, &palette(), &opts);
            assert_eq!(l.runs[0].fg, fg, "{line:?}: the picture character keeps its colour");
            let x = l.runs.last().unwrap();
            assert_ne!(x.fg, fg, "{line:?}: the letter is still adjusted");
        }
    }

    fn emoji_of(l: &StyledLine) -> Vec<(String, String, bool)> {
        l.runs.iter().filter_map(|r| r.emoji.as_ref()).map(|e| (e.name.clone(), e.id.clone(), e.animated)).collect()
    }

    #[test]
    fn discord_tags_become_one_placeholder_each() {
        let l = style("hi <:mmLol:216154654256398347> and <a:b1nzy:392938283556143104>!");
        assert_eq!(l.text, "hi \u{FFFC} and \u{FFFC}!");
        assert_eq!(
            emoji_of(&l),
            vec![
                ("mmLol".into(), "216154654256398347".into(), false),
                ("b1nzy".into(), "392938283556143104".into(), true),
            ]
        );
        // Each placeholder is a run of its own, so two emoji never merge.
        let l = style("<:a:1><:b:2>");
        assert_eq!(l.text, "\u{FFFC}\u{FFFC}");
        assert_eq!(l.runs.len(), 2);
        assert_eq!(emoji_of(&l).len(), 2);
    }

    #[test]
    fn discord_emoji_keep_the_span_background_but_no_underline() {
        let l = style("\x1b[4;44mx <:a:1> y");
        let e = l.runs.iter().find(|r| r.emoji.is_some()).unwrap();
        assert!(!e.underline);
        assert!(e.bg.is_some());
        assert!(l.runs.iter().filter(|r| r.emoji.is_none()).all(|r| r.underline));
    }

    #[test]
    fn only_real_discord_tags_convert() {
        // app.js's name pattern is [A-Za-z0-9_]: anything else stays text.
        for raw in ["<:bad-name:1>", "<:name:12a>", "<name:1>", "<::1>"] {
            let l = style(raw);
            assert_eq!(l.text, raw);
            assert!(emoji_of(&l).is_empty(), "{raw}");
        }
    }

    #[test]
    fn shown_tags_stay_as_text() {
        let opts = StyleOptions { discord_emoji: false, ..StyleOptions::default() };
        let l = style_line("<:a:1>", &palette(), &opts);
        assert_eq!(l.text, "<:a:1>");
        assert!(emoji_of(&l).is_empty());
    }

    #[test]
    fn an_emoji_counts_nothing_toward_a_long_word() {
        // insertWordBreaks skips a tag; the placeholder that replaced it does the same,
        // so the break after "/" comes at the same character count either way.
        let plain = style("aaaaaaaaaaaaaaaa/b");
        let with = style("aaaaaaaa<:a:1>aaaaaaaa/b");
        assert_eq!(plain.breaks.len(), 1);
        assert_eq!(with.breaks, vec![with.text.find('/').unwrap() + 1]);
    }

    #[test]
    fn a_link_ends_before_an_emoji() {
        let l = style("see https://example.com/x<:a:1> now");
        let link: String = l
            .text
            .char_indices()
            .filter(|(i, _)| {
                let mut at = 0;
                l.runs.iter().any(|r| {
                    let hit = r.link && (at..at + r.len).contains(i);
                    at += r.len;
                    hit
                })
            })
            .map(|(_, c)| c)
            .collect();
        assert_eq!(link, "https://example.com/x");
        assert_eq!(emoji_of(&l).len(), 1);
    }

    const KEY: u64 = 4_503_599_627_000_123;

    fn linked(s: &str) -> StyledLine {
        style_line(s, &palette(), &StyleOptions { link_key: KEY, ..StyleOptions::default() })
    }

    fn mark(kind: linkmark::Kind, target: &str, hint: &str, words: &str) -> String {
        format!("{}{}{}", linkmark::open(kind, KEY, target, hint).unwrap(), words, linkmark::CLOSE)
    }

    /// The text of each run that carries a target, with the target's index.
    fn targeted(l: &StyledLine) -> Vec<(String, u16)> {
        let mut at = 0;
        let mut out = Vec::new();
        for r in &l.runs {
            if let Some(t) = r.target {
                out.push((l.text[at..at + r.len].to_string(), t));
            }
            at += r.len;
        }
        out
    }

    #[test]
    fn a_mark_with_the_servers_key_is_a_link_and_takes_no_room() {
        let p = palette();
        let raw = format!(
            "Exits: {} and {}.",
            mark(linkmark::Kind::Command, "goto #4", "Go north", "North"),
            mark(linkmark::Kind::Url, "https://example.com/a?b=1", "", "the map"),
        );
        let l = linked(&raw);
        assert_eq!(l.text, "Exits: North and the map.");
        assert_eq!(
            l.targets,
            vec![Target::Command { command: "goto #4".into(), hint: "Go north".into() }, Target::Url("https://example.com/a?b=1".into())]
        );
        assert_eq!(targeted(&l), vec![("North".to_string(), 0), ("the map".to_string(), 1)]);
        // Drawn as a link is; the text around it as it was.
        for r in &l.runs {
            assert_eq!(r.link, r.target.is_some());
            assert_eq!(r.underline, r.target.is_some());
            assert_eq!(r.fg, if r.target.is_some() { p.link } else { p.fg });
        }
        assert_eq!(l.links(), vec![LinkSpan { range: 7..12, target: 0 }, LinkSpan { range: 17..24, target: 1 }]);
        assert_eq!(l.command_links(), vec![(7..12, "goto #4", "Go north")]);
        assert_eq!(l.picture(), None);
    }

    #[test]
    fn a_mark_with_another_key_or_no_key_is_no_link() {
        let raw = format!("see {} now", mark(linkmark::Kind::Command, "@destroy me", "", "free cookies"));
        for opts in [
            StyleOptions { link_key: KEY + 1, ..StyleOptions::default() },
            // A server before links: nothing is one.
            StyleOptions::default(),
        ] {
            let l = style_line(&raw, &palette(), &opts);
            assert_eq!(l.text, "see free cookies now", "its words stay text, the mark is gone");
            assert!(l.targets.is_empty());
            assert!(l.runs.iter().all(|r| r.target.is_none() && !r.link), "{:?}", l.runs);
            assert_eq!(l.runs.len(), 1);
        }
    }

    /// Both GUIs turn the printable text `\x1b` into a real escape before they read a
    /// line's codes. A player who writes a mark that way - the server's key and all - must
    /// get no link: marks are taken from the line as it arrived.
    #[test]
    fn a_mark_written_as_printable_text_is_never_a_link() {
        for (raw, shown) in [
            (r"\x1b[2;123;1108zlook\x1b[0z".to_string(), "look"),
            (format!(r"say \x1b[2;{KEY};1108;1111;1111;1107zclick me\x1b[0z ok"), "say click me ok"),
            (format!(r"say \u001b[1;{KEY};1104;1116;1116;1112zhere\X1B[0z"), "say here"),
        ] {
            let l = linked(&raw);
            assert_eq!(l.text, shown, "{raw}");
            assert!(l.targets.is_empty(), "{raw}");
            assert!(l.runs.iter().all(|r| r.target.is_none() && !r.link), "{raw}: {:?}", l.runs);
        }
        // Beside a real link, the written one is still nothing.
        let raw = format!(r"{} \x1b[2;{KEY};1108zfake\x1b[0z", mark(linkmark::Kind::Command, "look", "", "real"));
        let l = linked(&raw);
        assert_eq!(l.text, "real fake");
        assert_eq!(targeted(&l), vec![("real".to_string(), 0)]);
        assert_eq!(l.targets.len(), 1);
    }

    #[test]
    fn a_link_runs_across_a_colour_change_and_the_colours_run_across_links() {
        let p = palette();
        // Red before the link, bold switched on inside it, and the red still on after it.
        let raw = format!(
            "\x1b[31mred {}Na\x1b[1mme{}(#4R) still red",
            linkmark::open(linkmark::Kind::Command, KEY, "look #4", "").unwrap(),
            linkmark::CLOSE
        );
        let l = linked(&raw);
        assert_eq!(l.text, "red Name(#4R) still red");
        // One link, in two runs (the bold differs), both to the same place.
        assert_eq!(targeted(&l), vec![("Na".to_string(), 0), ("me".to_string(), 0)]);
        assert_eq!(l.links(), vec![LinkSpan { range: 4..8, target: 0 }]);
        assert!(!l.runs[1].bold && l.runs[2].bold);
        assert_eq!(l.runs[0].fg, p.ansi[1], "before the link: the game's red");
        let after = l.runs.last().unwrap();
        // SGR 1 after 31 makes the red bright (app.js); the point is it is still the red.
        assert_eq!(after.fg, p.ansi[9], "after the link: the colour state went on through it");
        assert!(after.bold && after.target.is_none() && !after.link);
    }

    #[test]
    fn two_links_side_by_side_stay_two_and_an_address_in_a_link_is_not_another() {
        let raw = format!(
            "{}{} {}",
            mark(linkmark::Kind::Command, "north", "", "N"),
            mark(linkmark::Kind::Command, "north", "", "N"),
            mark(linkmark::Kind::Command, "read sign", "", "see https://example.com/x"),
        );
        let l = linked(&raw);
        assert_eq!(l.text, "NN see https://example.com/x");
        // The same command twice is still two links: their runs don't merge.
        assert_eq!(targeted(&l), vec![("N".to_string(), 0), ("N".to_string(), 1), ("see https://example.com/x".to_string(), 2)]);
        assert_eq!(l.command_links().len(), 3);
        // An address outside any mark is found as ever.
        let l = linked(&format!("{} or https://example.com/y", mark(linkmark::Kind::Command, "look", "", "look")));
        let auto: Vec<&Run> = l.runs.iter().filter(|r| r.link && r.target.is_none()).collect();
        assert_eq!(auto.len(), 1);
        assert_eq!(auto[0].len, "https://example.com/y".len());
    }

    #[test]
    fn a_link_never_closed_ends_with_the_line_and_a_stray_close_is_nothing() {
        let open = linkmark::open(linkmark::Kind::Command, KEY, "look", "").unwrap();
        let l = linked(&format!("a {open}b c"));
        assert_eq!(l.text, "a b c");
        assert_eq!(targeted(&l), vec![("b c".to_string(), 0)]);
        let l = linked(&format!("a{}b", linkmark::CLOSE));
        assert_eq!(l.text, "ab");
        assert!(l.targets.is_empty() && l.runs.len() == 1);
        // Only the web's addresses are opened: anything else in a web or picture mark is
        // text (the server writes none).
        for kind in [linkmark::Kind::Url, linkmark::Kind::Picture] {
            let l = linked(&mark(kind, "file:///etc/passwd", "", "words"));
            assert_eq!(l.text, "words");
            assert!(l.targets.is_empty() && !l.runs[0].link, "{kind:?}");
        }
    }

    #[test]
    fn a_picture_line_is_one_picture_and_nothing_after_it() {
        let pic = |words: &str| mark(linkmark::Kind::Picture, "https://example.com/map.png", "The map", words);
        let l = linked(&pic("The map"));
        assert_eq!(l.text, "The map");
        assert_eq!(l.targets, vec![Target::Picture { url: "https://example.com/map.png".into(), alt: "The map".into() }]);
        assert_eq!(l.picture(), Some(PictureSpan { start: 0, url: "https://example.com/map.png" }));
        // Text before it is the line's prefix.
        let l = linked(&format!("Hall: {}", pic("[image]")));
        assert_eq!(l.picture(), Some(PictureSpan { start: 6, url: "https://example.com/map.png" }));
        // Its own text in two colours is still the one picture.
        let l = linked(&format!("{}The \x1b[1mmap{}", linkmark::open(linkmark::Kind::Picture, KEY, "https://example.com/map.png", "").unwrap(), linkmark::CLOSE));
        assert_eq!(l.picture().map(|p| p.start), Some(0));
        // Text after it, or a second picture: a line of links, no picture.
        assert_eq!(linked(&format!("{} and more", pic("The map"))).picture(), None);
        assert_eq!(linked(&format!("{}{}", pic("a"), pic("b"))).picture(), None);
        // A line with no link at all.
        assert_eq!(linked("just text").picture(), None);
    }

    /// A line with no mark goes the way it always did, whatever the key.
    #[test]
    fn a_line_without_a_mark_is_styled_as_before() {
        for raw in ["plain", "\x1b[1;32mgreen\x1b[0m https://example.com/z ok", "a\x1b[2Jb zebra", r"lit \x1b[31mred", "<:a:1> ░▒ ┌─┐"] {
            assert_eq!(linked(raw), style(raw), "{raw:?}");
        }
    }

    #[test]
    fn box_drawing_becomes_cells() {
        let l = style("┌─┐ a");
        let cells: Vec<Option<Cell>> = l.runs.iter().map(|r| r.cell).collect();
        assert_eq!(l.runs.len(), 4, "{:?}", l.runs);
        assert_eq!(cells[..3], [Some(Cell::Box('┌')), Some(Cell::Box('─')), Some(Cell::Box('┐'))]);
        assert_eq!(cells[3], None);
    }
}
