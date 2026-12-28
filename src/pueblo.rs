//! Pueblo: the MUSH client protocol (PennMUSH, TinyMUX, TinyMUSH).
//!
//! The game announces it with a line at connect (`This world is Pueblo 1.10 Enhanced.`),
//! Clay answers `PUEBLOCLIENT 2.50 md5="..."`, the game sends `</xch_mudtext>` and from
//! then on its text is escaped (`&lt;`) and carries HTML-like tags: `<a xch_cmd="look">`
//! (a link that sends a command), `<a href>`, `<img src>`, `<b>`, `<font color>`, `<br>`.
//!
//! [`PuebloState`] is one connection's side of that, kept on `World` beside `mcp`:
//! [`PuebloState::note_line`] sees each complete line while nothing is agreed (the banner,
//! and how long ago it was), and [`PuebloState::filter`] turns the game's stream into the
//! text Clay keeps - tags gone, entities decoded, styles as colour codes, links as the
//! marks of `src/linkmark.rs`, a line break wherever the game made one. It runs on each
//! freshly decoded read, before that text is joined to the unfinished line of the read
//! before, so every byte passes through it exactly once; what a read leaves unfinished (a
//! tag, an entity, an escape sequence) waits in `carry` for the next.
//!
//! What is deliberately not HTML here: spaces are kept as sent (a MUSH formats in
//! columns), and a newline is always a line break, in `purehtml` mode too (PennMUSH ends
//! most lines `<BR>\n` and some with a bare `\n`; the pair is one break).
//!
//! Left out: sound, panes, forms, image maps, clearing old links at `xch_page`.
//! `.claude/rules/pueblo.md` has the reasons and the servers' own behaviour.

use crate::linkmark::{self, Kind};
use serde::{Deserialize, Serialize};

/// The version Clay answers with (the last Pueblo's protocol level, as MUSHclient does).
pub const CLIENT_VERSION: &str = "2.50";
/// The banner is answered only this early in a connection: later, a line that looks like
/// one is something a player wrote.
pub const BANNER_WINDOW_LINES: u32 = 500;
/// After Clay's answer the game has this many lines to switch to HTML. The real switch
/// comes at once; a `</xch_mudtext>` an hour later is a player's.
pub const SWITCH_WINDOW_LINES: u32 = 200;
/// A connect-time login waits for the game's banner so the answer can go first (a MOO
/// takes `PUEBLOCLIENT` only at its login screen; every Pueblo client answers before the
/// player logs in). This long when the game says nothing at all (PennMUSH is silent for
/// its first second and takes the answer after login too) ...
pub const LOGIN_HOLD_SILENT: std::time::Duration = std::time::Duration::from_millis(500);
/// ... this long after its last text, once it has said something without a banner ...
pub const LOGIN_HOLD_QUIET: std::time::Duration = std::time::Duration::from_millis(200);
/// ... and never longer than this after the connect.
pub const LOGIN_HOLD_MAX: std::time::Duration = std::time::Duration::from_millis(1500);
/// The longest unfinished tag kept for the next read; past it the `<` was text.
const CARRY_MAX: usize = 2048;
/// The open tags and colour codes remembered at once.
const STACK_MAX: usize = 32;
const SWITCH_TAG: &str = "</xch_mudtext>";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Nothing said yet.
    #[default]
    Idle,
    /// The banner was answered; waiting for the game to switch.
    Offered,
    /// The game sends HTML.
    Html,
    /// Plain text for the rest of this connection.
    Declined,
}

/// One open tag that changes how text is drawn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Style {
    tag: String,
    bold: bool,
    italic: bool,
    underline: bool,
    fg: Option<(u8, u8, u8)>,
    bg: Option<(u8, u8, u8)>,
}

impl Style {
    /// The codes that draw it. One sequence per attribute: every renderer reads those.
    fn codes(&self) -> String {
        let mut out = String::new();
        if self.bold {
            out.push_str("\x1b[1m");
        }
        if self.italic {
            out.push_str("\x1b[3m");
        }
        if self.underline {
            out.push_str("\x1b[4m");
        }
        if let Some((r, g, b)) = self.fg {
            out.push_str(&format!("\x1b[38;2;{};{};{}m", r, g, b));
        }
        if let Some((r, g, b)) = self.bg {
            out.push_str(&format!("\x1b[48;2;{};{};{}m", r, g, b));
        }
        out
    }
}

/// An `<a>` that is open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct OpenLink {
    command: bool,
    target: String,
    hint: String,
    /// Its mark has been written on the line being built.
    on_line: bool,
}

/// What the filter needs from outside for one read.
pub struct Ctx<'a> {
    /// `App::link_key`.
    pub key: u64,
    /// How wide an `<hr>` is drawn, in columns.
    pub rule_width: usize,
    /// Whether a picture may be fetched from this address (`audio::picture_url_allowed`).
    pub picture_allowed: &'a dyn Fn(&str) -> bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PuebloState {
    pub phase: Phase,
    /// The version in the game's banner, for `/info`.
    pub version: String,
    /// Complete lines seen in this phase.
    lines: u32,
    /// The unfinished end of the last read.
    carry: String,
    style: Vec<Style>,
    /// How many of `style` have their codes on the line being built.
    emitted: usize,
    /// The game's own colour codes since its last reset, to put back after a tag's end.
    mud_codes: Vec<String>,
    link: Option<OpenLink>,
    list_depth: u8,
    /// Nothing has been written on the line being built.
    at_line_start: bool,
    /// A tag was read since the last line break: a newline after nothing but tags is not
    /// an empty line.
    tags_on_line: bool,
    /// A `<br>` just broke the line: the newline after it is the same break.
    br_pending: bool,
    /// A picture just took a line: the `<br>` after it is the same break.
    swallow_br: bool,
    /// Inside `<title>`: nothing is shown.
    hidden: bool,
}

/// The version in a Pueblo banner: `This world is Pueblo 1.10 Enhanced.` in any case,
/// with or without the period (TinyMUSH sends `1.0 enhanced`). `line` is the plain text
/// of one complete line.
pub fn banner_version(line: &str) -> Option<&str> {
    const HEAD: &str = "this world is pueblo ";
    let line = line.trim();
    if line.len() < HEAD.len() || !line.is_char_boundary(HEAD.len()) || !line[..HEAD.len()].eq_ignore_ascii_case(HEAD) {
        return None;
    }
    let rest = &line[HEAD.len()..];
    let end = rest.find(' ')?;
    let version = &rest[..end];
    let mut parts = version.split('.');
    let whole = parts.next()?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !parts.clone().all(digits) || parts.count() > 1 {
        return None;
    }
    let tail = rest[end..].trim();
    let tail = tail.strip_suffix('.').unwrap_or(tail);
    tail.eq_ignore_ascii_case("enhanced").then_some(version)
}

/// Clay's answer to the banner. `session` is random: the protocol calls it an md5, no
/// server checks it, and only its shape (32 hex digits) matters.
pub fn client_reply(session: u128) -> String {
    format!("PUEBLOCLIENT {} md5=\"{:032x}\"", CLIENT_VERSION, session)
}

impl PuebloState {
    /// One complete line of plain text has arrived. `Some(version)` when it is the banner
    /// and it is to be answered: the caller sends [`client_reply`]. `enabled` is the
    /// world's Pueblo switch, which decides only whether a banner is answered.
    pub fn note_line(&mut self, line: &str, enabled: bool) -> Option<String> {
        match self.phase {
            Phase::Idle => {
                if !enabled {
                    return None;
                }
                self.lines += 1;
                if let Some(version) = banner_version(line) {
                    self.version = version.to_string();
                    self.phase = Phase::Offered;
                    self.lines = 0;
                    return Some(self.version.clone());
                }
                if self.lines >= BANNER_WINDOW_LINES {
                    self.phase = Phase::Declined;
                }
                None
            }
            Phase::Offered => {
                self.lines += 1;
                if self.lines > SWITCH_WINDOW_LINES {
                    self.phase = Phase::Declined;
                    self.carry.clear();
                }
                None
            }
            Phase::Html | Phase::Declined => None,
        }
    }

    /// Whether [`note_line`](Self::note_line) still wants this connection's lines: only
    /// until Pueblo is settled one way or the other, so a settled connection strips no
    /// line for it.
    #[inline]
    pub fn wants_lines(&self, enabled: bool) -> bool {
        match self.phase {
            Phase::Idle => enabled,
            Phase::Offered => true,
            Phase::Html | Phase::Declined => false,
        }
    }

    /// Whether [`filter`](Self::filter) does anything in this phase.
    #[inline]
    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::Offered | Phase::Html)
    }

    /// What the last read left unfinished, as the text it was: for a connection that ends
    /// with it still waiting.
    pub fn flush(&mut self) -> String {
        std::mem::take(&mut self.carry)
    }

    /// A prompt's text, filtered without touching the stream's state: a GA/EOR prompt
    /// reaches the App before the text that was read with it, so it must neither pick up
    /// a tag waiting in `carry` nor leave anything behind.
    pub fn filter_detached(&self, text: &str, ctx: &Ctx) -> String {
        if self.phase != Phase::Html {
            return text.to_string();
        }
        let mut copy = self.clone();
        copy.carry.clear();
        let mut out = copy.filter(text.to_string(), ctx);
        out.push_str(&copy.carry);
        out
    }

    /// One freshly decoded read, as the text Clay keeps.
    pub fn filter(&mut self, chunk: String, ctx: &Ctx) -> String {
        if !self.is_active() {
            return chunk;
        }
        let mut input = std::mem::take(&mut self.carry);
        input.push_str(&chunk);
        let mut out = String::with_capacity(input.len() + 16);
        let mut i = 0;
        while i < input.len() {
            match self.phase {
                Phase::Offered => match find_switch(&input[i..]) {
                    Switch::At(pos) => {
                        out.push_str(&input[i..i + pos]);
                        i += pos + SWITCH_TAG.len();
                        self.begin_html();
                    }
                    Switch::MaybeAt(pos) => {
                        out.push_str(&input[i..i + pos]);
                        self.carry = input[i + pos..].to_string();
                        return out;
                    }
                    Switch::Nowhere => {
                        out.push_str(&input[i..]);
                        return out;
                    }
                },
                Phase::Html => i += self.step(&input[i..], &mut out, ctx),
                Phase::Idle | Phase::Declined => {
                    out.push_str(&input[i..]);
                    return out;
                }
            }
            if !self.carry.is_empty() {
                // `step` found an unfinished end: everything from there waits.
                return out;
            }
        }
        out
    }

    fn begin_html(&mut self) {
        let (version, lines) = (std::mem::take(&mut self.version), self.lines);
        *self = PuebloState { phase: Phase::Html, version, lines, at_line_start: true, ..Default::default() };
    }

    /// Reads one thing off the front of `rest` (a tag, an entity, an escape sequence, a
    /// character) and returns its length. When `rest` ends inside one, it is put in
    /// `carry` and the whole of `rest` is consumed.
    fn step(&mut self, rest: &str, out: &mut String, ctx: &Ctx) -> usize {
        let c = rest.chars().next().unwrap_or('\0');
        match c {
            '<' => match lex_tag(rest) {
                Lexed::Whole(len) => {
                    self.tag(&rest[..len], out, ctx);
                    len
                }
                Lexed::Unfinished if rest.len() <= CARRY_MAX => {
                    self.carry = rest.to_string();
                    rest.len()
                }
                Lexed::Unfinished | Lexed::Not => {
                    self.text('<', out, ctx);
                    1
                }
            },
            '&' => match lex_entity(rest) {
                Entity::Char(len, ch) => {
                    if let Some(ch) = ch {
                        self.text(ch, out, ctx);
                    }
                    len
                }
                Entity::Unfinished => {
                    self.carry = rest.to_string();
                    rest.len()
                }
                Entity::Not => {
                    self.text('&', out, ctx);
                    1
                }
            },
            '\x1b' => match lex_escape(rest) {
                Escape::Sgr(len) => {
                    self.mud_sgr(&rest[..len], out);
                    len
                }
                Escape::Other(len) => {
                    out.push_str(&rest[..len]);
                    len
                }
                Escape::Unfinished => {
                    self.carry = rest.to_string();
                    rest.len()
                }
            },
            '\n' => {
                self.line_feed(out);
                1
            }
            '\r' => 1,
            c => {
                self.text(c, out, ctx);
                c.len_utf8()
            }
        }
    }

    /// One character of the game's text.
    fn text(&mut self, c: char, out: &mut String, ctx: &Ctx) {
        if self.hidden {
            return;
        }
        self.br_pending = false;
        self.swallow_br = false;
        self.at_line_start = false;
        if c != ' ' && c != '\t' {
            // Styles and the link's mark go in front of the first thing that shows, so a
            // line of nothing stays a line of nothing (a line of escape codes alone is
            // hidden, `encoding::is_ansi_only_line`).
            if self.emitted < self.style.len() {
                for style in &self.style[self.emitted..] {
                    out.push_str(&style.codes());
                }
                self.emitted = self.style.len();
            }
            if let Some(link) = &mut self.link {
                if !link.on_line {
                    let kind = if link.command { Kind::Command } else { Kind::Url };
                    if let Some(mark) = linkmark::open(kind, ctx.key, &link.target, &link.hint) {
                        out.push_str(&mark);
                        link.on_line = true;
                    }
                }
            }
        }
        out.push(c);
    }

    /// A newline in the stream.
    fn line_feed(&mut self, out: &mut String) {
        if self.br_pending || (self.at_line_start && self.tags_on_line) {
            self.br_pending = false;
            self.swallow_br = false;
            self.tags_on_line = false;
            return;
        }
        self.break_line(out);
    }

    /// Ends the line being built.
    fn break_line(&mut self, out: &mut String) {
        if let Some(link) = &mut self.link {
            if link.on_line {
                out.push_str(linkmark::CLOSE);
                link.on_line = false;
            }
        }
        out.push('\n');
        self.at_line_start = true;
        self.tags_on_line = false;
        self.br_pending = false;
        self.swallow_br = false;
        // Each line Clay keeps is drawn on its own: nothing carries over but what is
        // written again.
        self.emitted = 0;
        self.mud_codes.clear();
    }

    fn ensure_line_start(&mut self, out: &mut String) {
        if !self.at_line_start {
            self.break_line(out);
        }
    }

    /// A line the filter writes itself (a rule, a picture): `text`, alone.
    fn own_line(&mut self, text: &str, out: &mut String) {
        self.ensure_line_start(out);
        out.push_str(text);
        out.push('\n');
        self.at_line_start = true;
        // A newline straight after the tag is this line's own end.
        self.tags_on_line = true;
        self.emitted = 0;
        self.mud_codes.clear();
    }

    /// A colour code the game sent between its tags: kept where it is, and remembered so
    /// a tag's end can put it back.
    fn mud_sgr(&mut self, seq: &str, out: &mut String) {
        out.push_str(seq);
        let params = &seq[2..seq.len() - 1];
        if sgr_resets(params) {
            self.mud_codes.clear();
            // The reset took the tags' styles with it: they go in again before the next
            // character.
            self.emitted = 0;
            if params.is_empty() || params == "0" {
                return;
            }
        }
        if self.mud_codes.len() >= STACK_MAX {
            self.mud_codes.remove(0);
        }
        self.mud_codes.push(seq.to_string());
    }

    fn push_style(&mut self, style: Style) {
        if self.style.len() < STACK_MAX {
            self.style.push(style);
        }
    }

    /// The end of a style tag: the last one of that name still open. One that was never
    /// opened (PennMUSH games send stray ends) is nothing.
    fn pop_style(&mut self, tag: &str, out: &mut String) {
        let Some(pos) = self.style.iter().rposition(|s| s.tag == tag) else {
            return;
        };
        self.style.remove(pos);
        if pos < self.emitted {
            // No renderer has an "off" for one attribute everywhere, so: everything off,
            // the game's own codes back, and what is still open again before the next
            // character.
            out.push_str("\x1b[0m");
            for code in &self.mud_codes {
                out.push_str(code);
            }
            self.emitted = 0;
        }
    }

    fn close_link(&mut self, out: &mut String) {
        if let Some(link) = self.link.take() {
            if link.on_line {
                out.push_str(linkmark::CLOSE);
            }
        }
    }

    /// One whole tag, `<` to `>`.
    fn tag(&mut self, raw: &str, out: &mut String, ctx: &Ctx) {
        let Some(tag) = Tag::parse(raw) else {
            // `<!-- ... >`
            self.tags_on_line = true;
            return;
        };
        let name = tag.name.as_str();
        if !is_known_tag(name) {
            // `<grin>`: a server that doesn't escape what players type. Shown as typed.
            for c in raw.chars() {
                self.text(c, out, ctx);
            }
            return;
        }
        self.tags_on_line = true;
        if self.hidden && name != "title" {
            return;
        }
        // A tag that ends takes its style off before its line ends; one that begins starts
        // its line first.
        let style = style_of(&tag);
        if tag.closing && style.is_some() {
            self.pop_style(name, out);
        }
        if is_block_tag(name) {
            self.ensure_line_start(out);
        }
        match name {
            "br" => {
                if self.swallow_br {
                    self.swallow_br = false;
                } else {
                    self.break_line(out);
                }
                self.br_pending = true;
            }
            "hr" => {
                let width = ctx.rule_width.clamp(10, 78);
                self.own_line(&"─".repeat(width), out);
            }
            "title" => self.hidden = !tag.closing,
            "ul" | "ol" | "dir" | "menu" => {
                self.list_depth = if tag.closing { self.list_depth.saturating_sub(1) } else { (self.list_depth + 1).min(8) };
            }
            "li" if !tag.closing => {
                out.push_str(&"  ".repeat(self.list_depth.max(1) as usize));
                out.push_str("* ");
                self.at_line_start = false;
            }
            "dd" if !tag.closing => {
                out.push_str("    ");
                self.at_line_start = false;
            }
            "td" | "th" if !tag.closing && !self.at_line_start => out.push(' '),
            "a" => {
                self.close_link(out);
                if !tag.closing {
                    self.link = open_link(&tag);
                }
            }
            "img" => self.image(&tag, out, ctx),
            "xch_mudtext" if !tag.closing => self.decline(out),
            _ => {}
        }
        if let (Some(style), false) = (style, tag.closing) {
            self.push_style(style);
        }
        // Set last: a block's own line break above has just cleared it.
        self.tags_on_line = true;
    }

    fn image(&mut self, tag: &Tag, out: &mut String, ctx: &Ctx) {
        if let Some(mode) = tag.attr("xch_mode") {
            // `html` and `purehtml` are read alike here; `text` ends it.
            if mode.eq_ignore_ascii_case("text") {
                self.decline(out);
            }
            return;
        }
        // Sound, graphs and alerts ride on `<img>` too: nothing to show.
        if ["xch_sound", "xch_graph", "xch_alert", "xch_volume", "xch_speech"].iter().any(|a| tag.has(a)) {
            return;
        }
        let Some(src) = tag.attr("src") else {
            return;
        };
        if !is_web_address(src) || !(ctx.picture_allowed)(src) {
            return;
        }
        let alt = tag.attr("alt").map(str::trim).filter(|a| !a.is_empty());
        let Some(mark) = linkmark::open(Kind::Picture, ctx.key, src, alt.unwrap_or("")) else {
            return;
        };
        // A picture is a line of its own in every interface: an open link pauses around
        // it (`ensure_line_start` closes its mark; the next character opens it again).
        let line = format!("{}{}{}", mark, alt.unwrap_or("[image]"), linkmark::CLOSE);
        self.own_line(&line, out);
        self.swallow_br = true;
    }

    /// The game went back to plain text: nothing more is read as HTML on this connection.
    /// (Coming back would need a `</xch_mudtext>` in text the game no longer escapes,
    /// which any player could then write.)
    fn decline(&mut self, out: &mut String) {
        self.close_link(out);
        if self.emitted > 0 {
            out.push_str("\x1b[0m");
        }
        let version = std::mem::take(&mut self.version);
        *self = PuebloState { phase: Phase::Declined, version, ..Default::default() };
    }
}

enum Switch {
    At(usize),
    /// The text ends with what may be the tag's beginning.
    MaybeAt(usize),
    Nowhere,
}

/// Where the game's switch to HTML is in `text`.
fn find_switch(text: &str) -> Switch {
    let bytes = text.as_bytes();
    let tag = SWITCH_TAG.as_bytes();
    let mut from = 0;
    while let Some(off) = bytes[from..].iter().position(|&b| b == b'<') {
        let at = from + off;
        let have = &bytes[at..bytes.len().min(at + tag.len())];
        if have.eq_ignore_ascii_case(&tag[..have.len()]) {
            return if have.len() == tag.len() { Switch::At(at) } else { Switch::MaybeAt(at) };
        }
        from = at + 1;
    }
    Switch::Nowhere
}

enum Lexed {
    Whole(usize),
    Unfinished,
    Not,
}

/// Whether `rest`, which starts with `<`, starts with a tag, and how long it is. A tag
/// starts `<x`, `</x` or `<!`, ends at the first `>` outside quotes, and holds no newline.
fn lex_tag(rest: &str) -> Lexed {
    let bytes = rest.as_bytes();
    let mut i = 1;
    match bytes.get(i) {
        None => return Lexed::Unfinished,
        Some(b'/') => {
            i += 1;
            match bytes.get(i) {
                None => return Lexed::Unfinished,
                Some(b) if b.is_ascii_alphabetic() => {}
                Some(_) => return Lexed::Not,
            }
        }
        Some(b'!') => {}
        Some(b) if b.is_ascii_alphabetic() => {}
        Some(_) => return Lexed::Not,
    }
    let mut quote = 0u8;
    // The first `>` at all: where the tag ends when a quote in it is never closed
    // (TinyMUSH writes `xch_cmd="say "hi""`, a player an apostrophe).
    let mut first_end = None;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\n' => return first_end.map_or(Lexed::Not, Lexed::Whole),
            b'"' | b'\'' if quote == 0 => quote = b,
            b if quote != 0 && b == quote => quote = 0,
            b'>' if quote == 0 => return Lexed::Whole(i + 1),
            b'>' if first_end.is_none() => first_end = Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    Lexed::Unfinished
}

enum Entity {
    /// Its length, and the character it is (`None`: one that must not be shown).
    Char(usize, Option<char>),
    Unfinished,
    Not,
}

/// The entity `rest` starts with (`rest` starts with `&`).
fn lex_entity(rest: &str) -> Entity {
    const NAME_MAX: usize = 10;
    let bytes = rest.as_bytes();
    let mut end = 1;
    while end < bytes.len() && end <= NAME_MAX && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'#') {
        end += 1;
    }
    if end >= bytes.len() {
        // The read ends inside what may be an entity.
        return if end <= NAME_MAX { Entity::Unfinished } else { Entity::Not };
    }
    if bytes[end] != b';' || end == 1 {
        return Entity::Not;
    }
    match entity_char(&rest[1..end]) {
        Some(c) if c.is_control() => Entity::Char(end + 1, None),
        Some(c) => Entity::Char(end + 1, Some(c)),
        None => Entity::Not,
    }
}

/// `text` with its HTML entities as the characters they are (a web service's answer:
/// src/translate.rs); one that isn't an entity, or is a control character, stays as typed.
pub fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let len = match lex_entity(rest) {
            Entity::Char(len, Some(c)) => {
                out.push(c);
                len
            }
            _ => {
                out.push('&');
                1
            }
        };
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// HTML's names for 160-255, in order.
const LATIN1: [&str; 96] = [
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf", "laquo", "not",
    "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro", "para", "middot", "cedil", "sup1",
    "ordm", "raquo", "frac14", "frac12", "frac34", "iquest", "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring",
    "AElig", "Ccedil", "Egrave", "Eacute", "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde",
    "Ograve", "Oacute", "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute",
    "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil", "egrave", "eacute",
    "ecirc", "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde", "ograve", "oacute", "ocirc", "otilde",
    "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc", "uuml", "yacute", "thorn", "yuml",
];

fn entity_char(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse::<u32>().ok()?,
        };
        return char::from_u32(code);
    }
    match name {
        "lt" | "LT" => Some('<'),
        "gt" | "GT" => Some('>'),
        "amp" | "AMP" => Some('&'),
        "quot" | "QUOT" => Some('"'),
        "apos" => Some('\''),
        "trade" => Some('™'),
        // A space that lines up like any other; a no-break space pastes badly.
        "nbsp" => Some(' '),
        _ => LATIN1.iter().position(|n| *n == name).and_then(|i| char::from_u32(160 + i as u32)),
    }
}

enum Escape {
    Sgr(usize),
    Other(usize),
    Unfinished,
}

/// The escape sequence `rest` starts with (`rest` starts with ESC).
fn lex_escape(rest: &str) -> Escape {
    let bytes = rest.as_bytes();
    match bytes.get(1) {
        None => Escape::Unfinished,
        Some(b'[') => {
            let mut i = 2;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b';' || bytes[i] == b'?') {
                i += 1;
            }
            match bytes.get(i) {
                None if i <= 64 => Escape::Unfinished,
                Some(b'm') => Escape::Sgr(i + 1),
                // Anything else is passed on as it came, as far as it is a sequence.
                Some(b) if b.is_ascii_alphabetic() || *b == b'~' || *b == b'@' || *b == b'`' => Escape::Other(i + 1),
                _ => Escape::Other(2),
            }
        }
        Some(_) => Escape::Other(1),
    }
}

/// Whether an SGR's parameters turn everything off (a `0`, or none at all), reading past
/// the numbers that belong to a 256-colour or true-colour code.
fn sgr_resets(params: &str) -> bool {
    if params.is_empty() {
        return true;
    }
    let mut parts = params.split(';');
    while let Some(p) = parts.next() {
        match p {
            "" | "0" | "00" => return true,
            "38" | "48" => match parts.next() {
                Some("5") => {
                    parts.next();
                }
                Some("2") => {
                    parts.nth(2);
                }
                _ => {}
            },
            _ => {}
        }
    }
    false
}

/// A tag, taken apart.
struct Tag {
    name: String,
    closing: bool,
    /// `name=value` pairs, names in lower case; a bare word is a name with no value.
    attrs: Vec<(String, String)>,
}

impl Tag {
    /// `raw` is `<` to `>`. `None` for `<!...>`.
    fn parse(raw: &str) -> Option<Tag> {
        let inner = raw.strip_prefix('<')?.strip_suffix('>')?;
        if inner.starts_with('!') {
            return None;
        }
        let (closing, inner) = match inner.strip_prefix('/') {
            Some(rest) => (true, rest),
            None => (false, inner),
        };
        let name_end = inner.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(inner.len());
        let name = inner[..name_end].to_ascii_lowercase();
        let mut attrs = Vec::new();
        let mut rest = inner[name_end..].trim_start();
        while !rest.is_empty() {
            let key_end = rest.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(rest.len());
            let key = &rest[..key_end];
            rest = rest[key_end..].trim_start();
            let mut value = String::new();
            if let Some(after) = rest.strip_prefix('=') {
                let after = after.trim_start();
                let (v, tail) = match after.chars().next() {
                    Some(q @ ('"' | '\'')) => match after[1..].find(q) {
                        Some(end) => (&after[1..1 + end], &after[end + 2..]),
                        None => (&after[1..], ""),
                    },
                    _ => {
                        let end = after.find(char::is_whitespace).unwrap_or(after.len());
                        (&after[..end], &after[end..])
                    }
                };
                value = attribute_text(v);
                rest = tail.trim_start();
            }
            // `<br/>`
            if key != "/" && !key.is_empty() {
                attrs.push((key.to_ascii_lowercase(), value));
            } else if key.is_empty() && key_end == 0 {
                // A stray `=`: step over it.
                rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
            }
        }
        Some(Tag { name, closing, attrs })
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn has(&self, name: &str) -> bool {
        self.attrs.iter().any(|(k, _)| k == name)
    }

    /// The bare words, in order (`<COLOR #ff0000 #000000>`).
    fn words(&self) -> impl Iterator<Item = &str> {
        self.attrs.iter().filter(|(_, v)| v.is_empty()).map(|(k, _)| k.as_str())
    }
}

/// An attribute's value as text: entities decoded, and no escape sequence or control
/// character (games do send `xch_cmd="look ESC[0m"`).
fn attribute_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        let rest = &value[i..];
        let c = rest.chars().next().unwrap_or('\0');
        match c {
            '&' => match lex_entity(rest) {
                Entity::Char(len, ch) => {
                    if let Some(ch) = ch {
                        out.push(ch);
                    }
                    i += len;
                }
                _ => {
                    out.push('&');
                    i += 1;
                }
            },
            '\x1b' => {
                i += match lex_escape(rest) {
                    Escape::Sgr(len) | Escape::Other(len) => len,
                    Escape::Unfinished => rest.len(),
                }
            }
            c if c.is_control() => i += c.len_utf8(),
            c => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

fn is_web_address(target: &str) -> bool {
    linkmark::is_web_address(target)
}

/// The link an `<a ...>` opens, if it is one Clay follows. `href` wins over `xch_cmd`, as
/// in Pueblo itself.
fn open_link(tag: &Tag) -> Option<OpenLink> {
    let hint = tag.attr("xch_hint").unwrap_or("").trim().to_string();
    if let Some(href) = tag.attr("href").map(str::trim).filter(|h| !h.is_empty()) {
        return is_web_address(href).then(|| OpenLink { command: false, target: href.to_string(), hint, on_line: false });
    }
    let command = tag.attr("xch_cmd").filter(|c| !c.trim().is_empty())?;
    Some(OpenLink { command: true, target: command.to_string(), hint, on_line: false })
}

/// How a tag changes the look of the text inside it, if it does.
fn style_of(tag: &Tag) -> Option<Style> {
    let mut style = Style { tag: tag.name.clone(), ..Default::default() };
    match tag.name.as_str() {
        "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => style.bold = true,
        "i" | "em" | "cite" | "address" | "dfn" | "var" => style.italic = true,
        "u" | "ins" => style.underline = true,
        "font" => {
            style.fg = ["color", "fgcolor", "text"].iter().find_map(|a| tag.attr(a)).and_then(parse_color);
            style.bg = tag.attr("bgcolor").and_then(parse_color);
        }
        // TinyMUX's colours: `<COLOR #fg [#bg]>`, `<COLOR BACK=#bg>`.
        "color" => {
            let mut words = tag.words();
            style.fg = tag.attr("fore").and_then(parse_color).or_else(|| words.next().and_then(parse_color));
            style.bg = tag.attr("back").and_then(parse_color).or_else(|| words.next().and_then(parse_color));
        }
        _ => return None,
    }
    Some(style)
}

/// `#rrggbb`, `#rgb`, or one of HTML's sixteen names (and orange, grey, cyan, magenta).
fn parse_color(value: &str) -> Option<(u8, u8, u8)> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            6 => Some(((n >> 16) as u8, (n >> 8) as u8, n as u8)),
            3 => Some(((((n >> 8) & 0xf) * 17) as u8, (((n >> 4) & 0xf) * 17) as u8, ((n & 0xf) * 17) as u8)),
            _ => None,
        };
    }
    Some(match value.to_ascii_lowercase().as_str() {
        "black" => (0, 0, 0),
        "silver" => (192, 192, 192),
        "gray" | "grey" => (128, 128, 128),
        "white" => (255, 255, 255),
        "maroon" => (128, 0, 0),
        "red" => (255, 0, 0),
        "purple" => (128, 0, 128),
        "fuchsia" | "magenta" => (255, 0, 255),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "olive" => (128, 128, 0),
        "yellow" => (255, 255, 0),
        "navy" => (0, 0, 128),
        "blue" => (0, 0, 255),
        "teal" => (0, 128, 128),
        "aqua" | "cyan" => (0, 255, 255),
        "orange" => (255, 165, 0),
        _ => return None,
    })
}

/// Tags that begin and end on a line of their own.
fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "p" | "div" | "pre" | "xmp" | "listing" | "blockquote" | "address" | "center" | "table" | "tr" | "caption"
            | "dl" | "dt" | "dd" | "ul" | "ol" | "dir" | "menu" | "li" | "hr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    )
}

/// Every tag name read as a tag (drawn, or dropped without a trace). Any other `<word>`
/// is text.
fn is_known_tag(name: &str) -> bool {
    is_block_tag(name)
        || matches!(
            name,
            "a" | "b" | "i" | "u" | "s" | "strike" | "del" | "ins" | "em" | "strong" | "cite" | "code" | "samp"
                | "tt" | "kbd" | "var" | "dfn" | "abbr" | "acronym" | "big" | "small" | "sub" | "sup" | "span"
                | "font" | "basefont" | "color" | "br" | "nobr" | "img" | "quote" | "plaintext" | "html" | "head"
                | "body" | "title" | "base" | "form" | "input" | "option" | "select" | "textarea" | "embed"
                | "colgroup" | "col" | "thead" | "tfoot" | "tbody" | "td" | "th" | "xch_page" | "xch_pane"
                | "xch_prefetch" | "xch_mudtext"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linkmark::{pieces, Mark, Piece};

    const KEY: u64 = 4_503_599_627_000_321;

    fn allowed(url: &str) -> bool {
        !url.contains("192.168.")
    }

    fn ctx() -> Ctx<'static> {
        Ctx { key: KEY, rule_width: 12, picture_allowed: &allowed }
    }

    /// A connection the game has switched to HTML.
    fn html() -> PuebloState {
        let mut state = PuebloState::default();
        assert_eq!(state.note_line("This world is Pueblo 1.10 Enhanced.", true).as_deref(), Some("1.10"));
        assert_eq!(state.filter("</xch_mudtext><img xch_mode=purehtml>".to_string(), &ctx()), "");
        assert_eq!(state.phase, Phase::Html);
        state
    }

    fn run(input: &str) -> String {
        html().filter(input.to_string(), &ctx())
    }

    /// The links in `text`: kind, target, hint, words.
    fn links(text: &str) -> Vec<(Kind, String, String, String)> {
        let mut out = Vec::new();
        let mut open: Option<Mark> = None;
        let mut words = String::new();
        for piece in pieces(text, KEY) {
            match piece {
                Piece::Open { mark, .. } => {
                    open = Some(mark);
                    words.clear();
                }
                Piece::Text(t) if open.is_some() => words.push_str(&crate::util::strip_ansi_codes(t)),
                Piece::Close => {
                    if let Some(m) = open.take() {
                        out.push((m.kind, m.target, m.hint, words.clone()));
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn plain(text: &str) -> String {
        crate::util::strip_ansi_codes(text)
    }

    #[test]
    fn the_banner_is_known_in_the_forms_the_servers_send() {
        assert_eq!(banner_version("This world is Pueblo 1.10 Enhanced."), Some("1.10"));
        assert_eq!(banner_version("This world is Pueblo 1.0 enhanced"), Some("1.0"));
        assert_eq!(banner_version("  THIS WORLD IS PUEBLO 2.50 ENHANCED.  "), Some("2.50"));
        assert_eq!(banner_version("This world is Pueblo 2 enhanced."), Some("2"));
        for not in [
            "",
            "This world is Pueblo",
            "This world is Pueblo enhanced.",
            "This world is Pueblo 1.10 Enhanced. Really.",
            "This world is Pueblo 1.2.3 Enhanced.",
            "This world is Pueblo x.y Enhanced.",
            "Bob says \"This world is Pueblo 1.10 Enhanced.\"",
            "This wörld is Pueblo 1.10 Enhanced.",
        ] {
            assert_eq!(banner_version(not), None, "{:?}", not);
        }
        assert_eq!(client_reply(0xabc), "PUEBLOCLIENT 2.50 md5=\"00000000000000000000000000000abc\"");
    }

    #[test]
    fn the_banner_is_answered_once_early_and_only_when_switched_on() {
        let banner = "This world is Pueblo 1.10 Enhanced.";
        let mut off = PuebloState::default();
        assert_eq!(off.note_line(banner, false), None);
        assert_eq!(off.phase, Phase::Idle);

        let mut state = PuebloState::default();
        assert_eq!(state.note_line("Welcome.", true), None);
        assert_eq!(state.note_line(banner, true).as_deref(), Some("1.10"));
        // PennMUSH repeats it after a bad login.
        assert_eq!(state.note_line(banner, true), None);
        assert_eq!(state.phase, Phase::Offered);

        let mut late = PuebloState::default();
        for _ in 0..BANNER_WINDOW_LINES {
            assert_eq!(late.note_line("chatter", true), None);
        }
        assert_eq!(late.phase, Phase::Declined);
        assert_eq!(late.note_line(banner, true), None);
    }

    #[test]
    fn the_switch_must_follow_the_answer_closely() {
        let mut state = PuebloState::default();
        state.note_line("This world is Pueblo 1.10 Enhanced.", true);
        for _ in 0..=SWITCH_WINDOW_LINES {
            state.note_line("chatter", true);
        }
        assert_eq!(state.phase, Phase::Declined);
        let text = "</xch_mudtext><a xch_cmd=\"@destroy me\">free cookies</a>";
        assert_eq!(state.filter(text.to_string(), &ctx()), text);
    }

    #[test]
    fn nothing_is_read_as_html_before_the_game_switches() {
        let text = "a &lt; b <b>not bold</b>\n";
        assert_eq!(PuebloState::default().filter(text.to_string(), &ctx()), text);
        let mut offered = PuebloState::default();
        offered.note_line("This world is Pueblo 1.10 Enhanced.", true);
        assert_eq!(offered.filter(text.to_string(), &ctx()), text);
        // The switch, in any case and cut anywhere.
        let stream = "login screen <here>\n</XCH_MudText><IMG XCH_MODE=HTML>a &lt; b\n";
        for cut in 0..=stream.len() {
            let mut state = offered.clone();
            let mut out = state.filter(stream[..cut].to_string(), &ctx());
            out.push_str(&state.filter(stream[cut..].to_string(), &ctx()));
            assert_eq!(out, "login screen <here>\na < b\n", "cut at {}", cut);
            assert_eq!(state.phase, Phase::Html);
        }
    }

    #[test]
    fn entities_become_their_characters() {
        assert_eq!(run("&lt;a&gt; &amp; &quot;x&quot; &eacute;&#233;&#xE9; &copy;&nbsp;&laquo;\n"), "<a> & \"x\" ééé © «\n");
        // What isn't one stays as written, PennMUSH's `&thorn:` included.
        assert_eq!(run("AT&T &thorn: &bogus; & &; &#zz;\n"), "AT&T &thorn: &bogus; & &; &#zz;\n");
        // A control character cannot come in as a number.
        assert_eq!(run("a&#27;[31mb&#7;&#155;c\n"), "a[31mbc\n");
    }

    #[test]
    fn a_br_and_the_newline_after_it_are_one_break() {
        assert_eq!(run("one<BR>\ntwo<br>\r\nthree\nfour<br>five\n"), "one\ntwo\nthree\nfour\nfive\n");
        // Blank lines the game means stay; a line of nothing but tags is not one.
        assert_eq!(run("a\n\nb<br><br>\nc\n"), "a\n\nb\n\nc\n");
        assert_eq!(run("<xch_page clear=text>\n<ul>\n<li>one\n<li>two\n</ul>\nend\n"), "  * one\n  * two\nend\n");
    }

    #[test]
    fn spaces_are_kept_as_sent() {
        assert_eq!(run("Name      Idle   Doing\n  Bob       1m   <b>x</b>   y\n"), "Name      Idle   Doing\n  Bob       1m   \x1b[1mx\x1b[0m   y\n");
    }

    #[test]
    fn style_tags_become_colour_codes() {
        assert_eq!(run("a <b>bold</b> b\n"), "a \x1b[1mbold\x1b[0m b\n");
        assert_eq!(run("<i>it <u>both</u> it</i>\n"), "\x1b[3mit \x1b[4mboth\x1b[0m \x1b[3mit\x1b[0m\n");
        assert_eq!(run("<font color=#ff8000>x</font>\n"), "\x1b[38;2;255;128;0mx\x1b[0m\n");
        assert_eq!(run("<FONT FGCOLOR=\"red\" BGCOLOR=navy>x</FONT>\n"), "\x1b[38;2;255;0;0m\x1b[48;2;0;0;128mx\x1b[0m\n");
        assert_eq!(run("<COLOR #00ff00 #000080>x</COLOR> <COLOR BACK=#fff>y</COLOR>\n"), "\x1b[38;2;0;255;0m\x1b[48;2;0;0;128mx\x1b[0m \x1b[48;2;255;255;255my\x1b[0m\n");
        // Open across a line: written again on the next, and only in front of text.
        assert_eq!(run("<b>one\n\ntwo</b>\n"), "\x1b[1mone\n\n\x1b[1mtwo\x1b[0m\n");
        // An end with no beginning, and a tag never ended.
        assert_eq!(run("a</b></font>b<tt>c\n"), "abc\n");
    }

    #[test]
    fn the_games_own_colours_survive_a_tags_end_and_a_reset_does_not_end_a_tag() {
        // PennMUSH: ANSI between the tags.
        assert_eq!(run("\x1b[31mred <b>bold</b> still red\x1b[0m\n"), "\x1b[31mred \x1b[1mbold\x1b[0m\x1b[31m still red\x1b[0m\n");
        assert_eq!(run("<b>a\x1b[0mb</b>\n"), "\x1b[1ma\x1b[0m\x1b[1mb\x1b[0m\n");
        // A 0 inside a colour's own numbers is no reset.
        assert_eq!(run("<b>a\x1b[38;5;0mb\x1b[38;2;0;0;0mc</b>\n"), "\x1b[1ma\x1b[38;5;0mb\x1b[38;2;0;0;0mc\x1b[0m\x1b[38;5;0m\x1b[38;2;0;0;0m\n");
    }

    #[test]
    fn links_become_marks() {
        let out = run("<a xch_cmd=\"goto #4\" xch_hint=\"Go north\">North</a>, <A HREF=\"https://example.com/?a=1&amp;b=2\">site</A>\n");
        assert_eq!(plain(&out), "North, site\n");
        assert_eq!(
            links(&out),
            vec![
                (Kind::Command, "goto #4".into(), "Go north".into(), "North".into()),
                (Kind::Url, "https://example.com/?a=1&b=2".into(), String::new(), "site".into()),
            ]
        );
        // href wins; other schemes are no link; no words, no link.
        let out = run("<a href=http://x.example/ xch_cmd=look>a</a><a href=\"javascript:alert(1)\">b</a><a href=mailto:x@y>c</a><a xch_cmd=look></a><a xch_cmd=look>  </a>\n");
        assert_eq!(plain(&out), "abc  \n");
        assert_eq!(links(&out), vec![(Kind::Url, "http://x.example/".into(), String::new(), "a".into())]);
        // Escape codes in an attribute are dropped (a real PennMUSH habit).
        assert_eq!(links(&run("<a xch_cmd=\"Tutorial \x1b[0m\">t</a>\n"))[0].1, "Tutorial ");
        // A link over two lines is a link on each; a stray end is nothing.
        let out = run("</a><a xch_cmd=look>one<br>\ntwo</a> three\n");
        assert_eq!(plain(&out), "one\ntwo three\n");
        assert_eq!(links(&out).iter().map(|l| l.3.as_str()).collect::<Vec<_>>(), vec!["one", "two"]);
        // TinyMUX pads the words; the mark starts at the first of them.
        let out = run("<a xch_cmd=\"North\"> North </a>  <a xch_cmd=\"South\"> South </a>\n");
        assert_eq!(plain(&out), " North    South \n");
        assert!(out.starts_with(" \x1b["), "{:?}", out);
    }

    #[test]
    fn a_picture_is_a_line_of_its_own() {
        let out = run("See <img src=\"https://example.com/map.png\" alt=\"The map\"><br>\nbelow\n");
        assert_eq!(plain(&out), "See \nThe map\nbelow\n");
        assert_eq!(links(&out), vec![(Kind::Picture, "https://example.com/map.png".into(), "The map".into(), "The map".into())]);
        assert_eq!(plain(&run("<IMG SRC=http://example.com/a.gif>\nnext\n")), "[image]\nnext\n");
        // Inside a link: the picture's own line, and the link goes on after it.
        let out = run("<a xch_cmd=look>a<img src=https://example.com/a.png>b</a>\n");
        assert_eq!(plain(&out), "a\n[image]\nb\n");
        assert_eq!(links(&out).iter().map(|l| (l.0, l.3.as_str())).collect::<Vec<_>>(), vec![(Kind::Command, "a"), (Kind::Picture, "[image]"), (Kind::Command, "b")]);
        // Not fetched: an address inside the network, another scheme, the other uses of <img>.
        for no in [
            "<img src=http://192.168.1.1/reboot.cgi>",
            "<img src=file:///etc/passwd>",
            "<img src=\"data:image/png;base64,AAAA\">",
            "<img xch_sound=play href=http://example.com/a.wav>",
            "<img xch_graph=hide>",
            "<img xch_alert>",
            "<img>",
        ] {
            assert_eq!(run(&format!("a{}b\n", no)), "ab\n", "{}", no);
        }
    }

    #[test]
    fn blocks_start_a_line_and_add_none() {
        assert_eq!(run("a<p>b</p>c<h3>d</h3>e\n"), "a\nb\nc\n\x1b[1md\x1b[0m\ne\n");
        assert_eq!(run("<hr>Room\n"), "────────────\nRoom\n");
        assert_eq!(run("text<HR>\nmore\n"), "text\n────────────\nmore\n");
        assert_eq!(run("<ul><li>a<ul><li>b</ul><li>c</ul>\n"), "  * a\n    * b\n  * c\n");
        assert_eq!(run("<title>hidden</title>shown\n"), "shown\n");
    }

    #[test]
    fn what_is_not_a_tag_is_text() {
        assert_eq!(run("a < b, c <3 d, <> and <grin> and </wave> <b\n"), "a < b, c <3 d, <> and <grin> and </wave> <b\n");
        assert_eq!(run("x <!-- note --> y\n"), "x  y\n");
        // A tag never reaches over a line's end.
        assert_eq!(run("if a <b then\nc> d\n"), "if a <b then\nc> d\n");
        // A quote that is never closed ends with the tag, not the line.
        assert_eq!(plain(&run("<a xch_cmd=it's>x</a> y\n")), "x y\n");
    }

    #[test]
    fn an_unfinished_tag_waits_only_so_long() {
        let mut state = html();
        assert_eq!(state.filter("a<b".to_string(), &ctx()), "a");
        assert_eq!(state.filter(">bold</b>\n".to_string(), &ctx()), "\x1b[1mbold\x1b[0m\n");
        let long = format!("<a href=\"{}", "x".repeat(CARRY_MAX));
        let out = state.filter(long.clone(), &ctx());
        assert_eq!(out, long);
        assert_eq!(state.flush(), "");
        // At a disconnect, what waits is text.
        assert_eq!(state.filter("end &am".to_string(), &ctx()), "end ");
        assert_eq!(state.flush(), "&am");
    }

    /// A room as PennMUSH sends it (look.c), with its ANSI.
    const PENN: &str = "<XCH_PAGE CLEAR=\"LINKS PLUGINS\"><IMG XCH_GRAPH=HIDE><HR><A XCH_CMD=\"look #0\">\x1b[1mRoom Zero\x1b[0m(#0R)</A><BR>\n\
Desc text &amp; &quot;quotes&quot;<br>\nsecond desc line<BR>\n\
Contents:\n\
<A XCH_CMD=\"look #3\">\x1b[1mWidget\x1b[0m(#3)</A>\n\
Obvious exits:<BR>\n\
<A XCH_CMD=\"goto #4\">North</A>, <A XCH_CMD=\"goto #5\">South</A>, and <A XCH_CMD=\"goto #6\">Out</A><BR>\n";

    /// The same room from TinyMUX (look.cpp): html mode, `\r\n`.
    const MUX: &str = "<img xch_graph=hide><center><h3>Room Zero(#0R)\r\n</h3></center>Desc text &amp; more\r\n\
Contents:\r\n\
<a xch_cmd=\"look Widget\">Widget(#3)</a>\r\n\
Obvious exits:\r\n\
<a xch_cmd=\"North\"> North </a>  <a xch_cmd=\"South\"> South </a>\r\n\
<COLOR #ff0000>red</COLOR> <B>bold</B>\r\n";

    #[test]
    fn a_pennmush_room() {
        let out = run(PENN);
        assert_eq!(
            plain(&out),
            "────────────\nRoom Zero(#0R)\nDesc text & \"quotes\"\nsecond desc line\nContents:\nWidget(#3)\nObvious exits:\nNorth, South, and Out\n"
        );
        assert_eq!(
            links(&out).into_iter().map(|l| (l.1, l.3)).collect::<Vec<_>>(),
            vec![
                ("look #0".to_string(), "Room Zero(#0R)".to_string()),
                ("look #3".into(), "Widget(#3)".into()),
                ("goto #4".into(), "North".into()),
                ("goto #5".into(), "South".into()),
                ("goto #6".into(), "Out".into()),
            ]
        );
        // No line is a mark and nothing else.
        for line in out.lines() {
            assert!(!plain(line).trim().is_empty() || line.is_empty(), "{:?}", line);
        }
    }

    #[test]
    fn a_tinymux_room() {
        let out = run(MUX);
        assert_eq!(
            plain(&out),
            "Room Zero(#0R)\nDesc text & more\nContents:\nWidget(#3)\nObvious exits:\n North    South \nred bold\n"
        );
        assert_eq!(links(&out).len(), 3);
        assert!(out.contains("\x1b[38;2;255;0;0mred\x1b[0m"), "{:?}", out);
    }

    #[test]
    fn a_read_may_end_anywhere() {
        for stream in [PENN, MUX, "a &eacute; <b>b</b> \x1b[1;31mc\x1b[0m <img src=https://example.com/a.png alt=\"x y\"><br>\nd\n"] {
            let whole = run(stream);
            for cut in (0..=stream.len()).filter(|c| stream.is_char_boundary(*c)) {
                let mut state = html();
                let mut out = state.filter(stream[..cut].to_string(), &ctx());
                out.push_str(&state.filter(stream[cut..].to_string(), &ctx()));
                assert_eq!(out, whole, "cut at {} of {:?}", cut, stream);
            }
        }
    }

    #[test]
    fn going_back_to_text_ends_it() {
        let mut state = html();
        let out = state.filter("<b>a<img xch_mode=text>b</b> &lt;\n</xch_mudtext><b>c</b>\n".to_string(), &ctx());
        assert_eq!(out, "\x1b[1ma\x1b[0mb</b> &lt;\n</xch_mudtext><b>c</b>\n");
        assert_eq!(state.phase, Phase::Declined);
        let mut state = html();
        assert_eq!(state.filter("a<xch_mudtext>&lt;\n".to_string(), &ctx()), "a&lt;\n");
    }

    #[test]
    fn a_prompt_is_filtered_without_touching_the_stream() {
        let mut state = html();
        assert_eq!(state.filter("<b>bold <a xch_cmd=\"lo".to_string(), &ctx()), "\x1b[1mbold ");
        let before = state.clone();
        assert_eq!(plain(&state.filter_detached("HP&gt; ", &ctx())), "HP> ");
        assert_eq!(state, before);
        // Before the switch a prompt is as it came.
        assert_eq!(PuebloState::default().filter_detached("a &gt; b", &ctx()), "a &gt; b");
    }

    #[test]
    fn the_state_survives_a_reload() {
        let mut state = html();
        state.filter("<b><font color=red><a xch_cmd=look xch_hint=h>x\x1b[32my<u".to_string(), &ctx());
        let json = serde_json::to_string(&state).unwrap();
        let mut back: PuebloState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
        assert_eq!(back.filter(">z</u></a></font></b>\n".to_string(), &ctx()), state.filter(">z</u></a></font></b>\n".to_string(), &ctx()));
        // A field a later Clay adds must not make an older state unreadable.
        assert_eq!(serde_json::from_str::<PuebloState>("{}").unwrap(), PuebloState::default());
    }
}
