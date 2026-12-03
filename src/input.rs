use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;
use crossterm::event::{KeyCode, KeyModifiers};

/// The character `literal_next` (`^V`, TF's `/dokey lnext`) should insert for a given
/// keypress — the whole point being to get a *control code* into the input line, which
/// is otherwise unreachable because every such key is bound to an editing action.
///
/// Ctrl-<key> maps by the standard caret rule (`^@`=0x00, `^A`=0x01 … `^_`=0x1F,
/// `^?`=0x7F), which is what a terminal would have sent had the key not been intercepted.
/// The named keys map to the byte the terminal itself uses for them. `None` means the key
/// has no literal form (a function key, a bare modifier), and the keystroke is dropped.
///
/// Shared by the console (`input_handler`) and the SSH remote console (`remote_client`),
/// which previously carried byte-identical copies of this logic — the exact drift this
/// codebase keeps getting bitten by.
pub fn literal_char(code: KeyCode, mods: KeyModifiers) -> Option<char> {
    match code {
        KeyCode::Char(c) if mods.contains(KeyModifiers::CONTROL) => {
            // `^A`..`^Z` and `^@ ^[ ^\ ^] ^^ ^_` are the letter's code minus 0x40;
            // `^?` (0x7F) is the odd one out and is spelled with `?`.
            let u = c.to_ascii_uppercase();
            match u {
                '?' => Some('\u{7f}'),
                '@'..='_' => char::from_u32(u as u32 - 0x40),
                // Ctrl with a key that has no control code (e.g. Ctrl-1): insert the
                // plain character rather than swallowing the keystroke.
                _ => Some(c),
            }
        }
        KeyCode::Char(c) => Some(c),
        KeyCode::Esc => Some('\u{1b}'),
        KeyCode::Tab => Some('\t'),
        KeyCode::Enter => Some('\r'),
        KeyCode::Backspace => Some('\u{7f}'),
        KeyCode::Delete => Some('\u{7f}'),
        KeyCode::Null => Some('\u{0}'),
        _ => None,
    }
}

/// How a character should be *drawn* in the input area.
///
/// A literal control character must never reach the terminal as itself: `0x1B` would open
/// a real escape sequence and eat the rest of the frame, and the rest are invisible or
/// destructive (this is the input-side twin of the C1 rule in CLAUDE.md). The Unicode
/// control-pictures block spells each one as a visible glyph — `0x01` becomes `␁`.
///
/// The substitution is deliberately **1:1**. Caret notation (`^A`) would be two cells and
/// would desynchronise every index that maps display position back to the buffer: the
/// cursor column math in `render_input_area`/`render_output_crossterm`, and the
/// misspelled-word char ranges in `render_input`. One char in, one char out, and all of
/// that keeps working untouched.
pub fn display_control_char(c: char) -> char {
    match c {
        '\n' => c,
        '\u{7f}' => '\u{2421}',
        c if (c as u32) < 0x20 => char::from_u32(0x2400 + c as u32).unwrap_or(c),
        c => c,
    }
}

/// Display width of one *buffer* character as the input area actually draws it.
///
/// This is the single width model shared by everything that maps a byte offset in
/// `InputArea::buffer` onto a screen position: `cursor_line`, `cursor_column`,
/// `line_starts`/`line_start_byte`, and the two cursor-column replicas in
/// `rendering.rs`. It measures the *substituted* glyph (`display_control_char`),
/// because that is what `render_input` builds its lines from - measuring the raw
/// control character instead reports 0 columns for something the renderer draws as
/// one cell, which slides the cursor off the text by one column per control
/// character on the line.
///
/// It also takes the `char` by value rather than formatting it into a `String`
/// first. The `to_string()` that used to be here allocated once per character
/// scanned, which made `cursor_line` roughly 20x slower than the otherwise
/// identical loop in `cursor_column` - about 10ms per keystroke on a 700KB paste.
#[inline]
pub fn input_char_width(c: char) -> usize {
    UnicodeWidthChar::width(display_control_char(c)).unwrap_or(0)
}

/// Calculate display width of a string (handles zero-width characters and wide chars)
pub fn display_width(s: &str) -> usize {
    s.chars().map(|c| UnicodeWidthChar::width(c).unwrap_or(0)).sum()
}

/// Calculate display width of a char slice
pub fn display_width_chars(chars: &[char]) -> usize {
    chars.iter().map(|c| UnicodeWidthChar::width(*c).unwrap_or(0)).sum()
}

/// Find the character index where display width reaches or exceeds the target width.
/// Returns (char_index, actual_display_width_up_to_that_point)
pub fn chars_for_display_width(chars: &[char], target_width: usize) -> (usize, usize) {
    let mut width = 0;
    for (i, c) in chars.iter().enumerate() {
        let char_width = UnicodeWidthChar::width(*c).unwrap_or(0);
        if width + char_width > target_width {
            return (i, width);
        }
        width += char_width;
    }
    (chars.len(), width)
}

/// Jitter width used to reorder a word's interior letters in `scramble_words`.
///
/// A plain shuffle of the interior is the form the "Cambridge" meme uses, but the reading
/// research behind it is narrower than the meme: Rawlinson's 1976 thesis measured a real
/// but modest cost for interior shuffling, and the follow-up work (Davis; Perea & Lupker;
/// Velan & Frost) found the cost scales with *how far* each letter moves, not merely with
/// whether it moved. Neighbouring transpositions are read almost for free; a letter flung
/// to the far end of a long word is not. Keeping each letter near where it started is what
/// makes a whole sentence stay readable rather than just a short word, which is the point
/// of this binding.
const SCRAMBLE_JITTER: usize = 6;

/// Hard cap on how far any letter can end up from where it started.
///
/// Guaranteed by construction, not by luck - see `shuffle_locally`. The first attempt here
/// was a windowed Fisher-Yates, which *looks* local but lets a letter be carried forward
/// again each time the loop index catches up with it; it moved a letter 15 places in a
/// 20-letter word, which is exactly the unreadable case this is meant to avoid.
pub(crate) const SCRAMBLE_MAX_TRAVEL: usize = 4;

/// Words this long or longer keep their first and last letter where they are, and only
/// their interior is reordered - the classic form of the effect.
///
/// Shorter words (two and three letters) are shuffled whole, edges included. Pinning both
/// edges of a three-letter word leaves a single interior letter and therefore no possible
/// rearrangement at all, so they would otherwise pass through untouched.
const SCRAMBLE_PIN_EDGES: usize = 4;

/// Small SplitMix64 generator, used only to scramble text for display.
///
/// Deliberately not `getrandom` per call: this is a typing toy, and a `getrandom` failure
/// must leave it working rather than fail closed the way a key or a nonce has to (see
/// `App::generate_auth_key`). Seeding once from the OS and falling back to the clock is
/// plenty, and `seeded` lets the tests pin an exact arrangement.
pub struct Scrambler {
    state: u64,
}

impl Scrambler {
    /// Seed from the OS, falling back to the clock if that is unavailable.
    pub fn from_entropy() -> Self {
        let mut bytes = [0u8; 8];
        let seed = if getrandom::getrandom(&mut bytes).is_ok() {
            u64::from_le_bytes(bytes)
        } else {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E37_79B9_7F4A_7C15)
        };
        Self::seeded(seed)
    }

    pub fn seeded(seed: u64) -> Self {
        Self { state: seed ^ 0x9E37_79B9_7F4A_7C15 }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform-enough value in `0..n`. `n` here is a handful of letters, so the modulo
    /// bias is far below anything a reader could notice.
    fn below(&mut self, n: usize) -> usize {
        if n <= 1 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

/// Is this character part of a scrambleable word?
///
/// Letters only. Digits are deliberately excluded: `150` must not become `105`, and a
/// MUD command carrying an amount, a coordinate or an object id has to survive this
/// intact. Punctuation is excluded for the same reason and, specifically, so a leading
/// `"` (the say command on most MUDs), `'`, `:` or `;` keeps its position and the line
/// can still be sent as typed without repairing it afterwards.
fn is_scramble_letter(c: char) -> bool {
    c.is_alphabetic()
}

/// Reorder `letters` in place so that no letter ends up more than `SCRAMBLE_MAX_TRAVEL`
/// places from where it started.
///
/// Short runs get a straight shuffle - they are too short to travel far anyway. Longer
/// runs are sorted by a jittered key (`position + random jitter`), which bounds travel by
/// construction: a letter can only overtake another when their jitters differ by more than
/// the gap between them, so nothing moves further than the jitter width allows. That is
/// the property a windowed swap loop fails to give, because it can pick the same letter up
/// over and over as the loop advances.
fn shuffle_locally(letters: &mut [char], rng: &mut Scrambler) {
    let n = letters.len();
    if n < 2 {
        return;
    }
    if n <= SCRAMBLE_MAX_TRAVEL {
        // Fisher-Yates; with this few letters no one can travel past the cap.
        for i in (1..n).rev() {
            let j = rng.below(i + 1);
            letters.swap(i, j);
        }
        return;
    }
    let mut keyed: Vec<(usize, char)> = letters
        .iter()
        .enumerate()
        .map(|(i, c)| (i + rng.below(SCRAMBLE_JITTER), *c))
        .collect();
    // Stable, so equal keys keep their original relative order.
    keyed.sort_by_key(|(k, _)| *k);
    for (slot, (_, c)) in keyed.into_iter().enumerate() {
        letters[slot] = c;
    }
}

/// Scramble one word's interior, keeping its first and last letter where they are.
/// Give `c` the upper/lower casing of `like`, leaving it alone when the conversion is not
/// one character to one character (`ß` uppercases to `SS`, which would change the length).
fn recase(c: char, like: char) -> char {
    if like.is_uppercase() && c.is_lowercase() {
        let mut it = c.to_uppercase();
        let first = it.next();
        if it.next().is_none() {
            return first.unwrap_or(c);
        }
    } else if like.is_lowercase() && c.is_uppercase() {
        let mut it = c.to_lowercase();
        let first = it.next();
        if it.next().is_none() {
            return first.unwrap_or(c);
        }
    }
    c
}

fn scramble_one_word(word: &[char], rng: &mut Scrambler) -> Vec<char> {
    // One letter has no second arrangement.
    if word.len() < 2 {
        return word.to_vec();
    }
    // Long enough to keep its silhouette: pin the outer letters, reorder the middle.
    // Too short for that: move the whole thing, first and last letter included.
    let (head, body, tail) = if word.len() >= SCRAMBLE_PIN_EDGES {
        (&word[..1], &word[1..word.len() - 1], &word[word.len() - 1..])
    } else {
        (&word[..0], word, &word[..0])
    };
    // A word like "aaaa" has no other arrangement; don't spin looking for one.
    let can_differ = body.iter().any(|c| *c != body[0]);

    let mut out: Vec<char> = Vec::with_capacity(word.len());
    for attempt in 0..8 {
        let mut shuffled = body.to_vec();
        shuffle_locally(&mut shuffled, rng);
        let changed = shuffled != body;
        if changed || !can_differ || attempt == 7 {
            out.clear();
            out.extend_from_slice(head);
            out.extend(shuffled);
            out.extend_from_slice(tail);
            break;
        }
    }
    // Capitalisation belongs to the *position*, not to the letter that moved into it.
    // Letting the capital travel turns "The" into "hTe" and "Bob" into "obB", which reads
    // as a glitch rather than as scrambled text - and a capital in the middle of a word is
    // a strong visual disruptor, which is the opposite of what this is for. Pinning the
    // pattern keeps sentence-initial capitals and names looking deliberate. The letters are
    // therefore preserved exactly, except for their case.
    for (c, original) in out.iter_mut().zip(word.iter()) {
        *c = recase(*c, *original);
    }
    out
}

/// Tab on `/world` or `/worlds` with an argument: the world named by what is typed, `-e` or
/// `-l` before it kept. Each Tab takes the next world whose name starts with what is now
/// typed, so it moves on only while that is still a prefix of another name, as command
/// completion does. The one rule for the console, the SSH console (`perform_completion`) and
/// the native GUI (`Editor::complete_world`); app.js `completeWorldArg` is its copy.
/// None: not such a line, so a command is completed instead. Some: the line after Tab,
/// unchanged when no world matches (Tab then does nothing else).
pub fn complete_world_arg<'a>(text: &str, names: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let (cmd, args) = text.split_once(' ')?;
    if !cmd.eq_ignore_ascii_case("/worlds") && !cmd.eq_ignore_ascii_case("/world") {
        return None;
    }
    let (flag, partial) = match args.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("-e" | "-l") if args.len() == 2 => return Some(text.to_string()),
        Some(f @ ("-e" | "-l")) if args[2..].starts_with(' ') => (format!("{f} "), args[3..].trim_start()),
        _ => (String::new(), args),
    };
    let lower = partial.to_lowercase();
    let mut matches: Vec<&str> = names.into_iter().filter(|n| n.to_lowercase().starts_with(&lower)).collect();
    if matches.is_empty() {
        return Some(text.to_string());
    }
    matches.sort_by_key(|n| n.to_lowercase());
    let next = matches.iter().position(|n| n.to_lowercase() == lower).map_or(0, |i| (i + 1) % matches.len());
    Some(format!("{cmd} {flag}{}", matches[next]))
}

/// Scramble the interior letters of every word in `text`, leaving the first and last
/// letter of each word, and every non-letter, exactly where they are.
///
/// Non-letters never move, which is what lets a line keep working as a command: a leading
/// `"`/`'`/`:`/`;` say-or-emote prefix stays put, digits keep their value, and punctuation
/// keeps its place. A leading Clay `/command` word is skipped outright, since scrambling
/// the command name itself would just make the line fail.
pub fn scramble_words_with(text: &str, rng: &mut Scrambler) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0usize;

    // Leave a leading `/command` alone - only the command name, not its arguments.
    if chars.first() == Some(&'/') && chars.get(1).is_some_and(|c| is_scramble_letter(*c)) {
        out.push('/');
        i = 1;
        while i < chars.len() && is_scramble_letter(chars[i]) {
            out.push(chars[i]);
            i += 1;
        }
    }

    while i < chars.len() {
        if !is_scramble_letter(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_scramble_letter(chars[i]) {
            i += 1;
        }
        out.extend(scramble_one_word(&chars[start..i], rng));
    }

    out.into_iter().collect()
}

/// What TF's history substitution made of a typed line (see
/// `InputArea::substitute_history`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistorySub {
    /// The line isn't of the form `^old^new`.
    NotSubstitution,
    /// The line to run instead.
    Substituted(String),
    /// No history line contains `old` (TF says "% No match.").
    NoMatch,
}

/// A line sent from the input area, as TinyFugue leaves it on screen when `%cleardone` is
/// off (`Settings::clear_input_on_send`): its text alone. TF leaves the prompt it was typed
/// after on the row too; Clay doesn't (user ruling 2026-10-24) - the prompt belongs to the
/// line being typed, which shows the current world's. A line typed while the world masked
/// echo keeps no text, so it is an empty row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentEntry {
    pub text: String,
}

impl SentEntry {
    /// The most of a sent line's text kept: more rows than the tallest input area (15)
    /// shows at any terminal or window width, so a huge paste, wrapped again on every
    /// frame, costs no more than this.
    pub const MAX_TEXT: usize = 8192;

    /// The line `text`; of a huge one only its end, all that shows.
    pub fn new(text: String) -> Self {
        let text = match text.len().checked_sub(Self::MAX_TEXT) {
            Some(mut cut) if cut > 0 => {
                while !text.is_char_boundary(cut) {
                    cut += 1;
                }
                text[cut..].to_string()
            }
            _ => text,
        };
        SentEntry { text }
    }

    /// The text on each row the entry fills at `width`, wrapped as the input itself wraps
    /// (`InputArea::walk_line_starts`): a line break ends a row, and control characters
    /// are their drawn stand-ins.
    pub fn rows(&self, width: usize) -> Vec<String> {
        let width = width.max(1);
        let mut rows = vec![String::new()];
        let mut col = 0usize;
        for c in self.text.chars() {
            if c == '\n' {
                rows.push(String::new());
                col = 0;
                continue;
            }
            let c = display_control_char(c);
            let cw = input_char_width(c);
            if col + cw > width && col > 0 {
                rows.push(String::new());
                col = 0;
            }
            rows.last_mut().expect("never empty").push(c);
            col += cw;
        }
        rows
    }
}

pub struct InputArea {
    pub buffer: String,
    pub cursor_position: usize,
    pub viewport_start_line: usize,
    pub visible_height: u16,
    pub width: u16,
    pub prompt_len: usize, // Length of prompt (reduces first line capacity)
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    pub temp_input: String,
    pub search_prefix: Option<String>,  // Prefix being searched (set on first ^[p/^[n)
    pub search_index: Option<usize>,    // Position in history during search
    pub kill_ring: Vec<String>,         // Killed text history (for ^Y yank)
    /// TF's numeric prefix (`%kbnum`, TF-parity plan Job 20/P2.4): accumulated by
    /// `Esc-0`..`Esc-9`/`Esc--` (`kbnum_digit`/`kbnum_negative`), consumed by movement,
    /// deletion, history and scroll actions via `take_kbnum`/`take_kbnum_positive`, and
    /// cleared after every keystroke that doesn't itself extend it (`clear_kbnum`) - see
    /// tf-help's `#kbnum` topic: "Whether the keybinding uses the value or not, %kbnum is
    /// cleared after the keybinding has run."
    pub kbnum: Option<i64>,
    /// Sign applied to the *next* digit appended to `kbnum` (set by `kbnum_negative`,
    /// reset to `1` whenever `kbnum` is cleared or consumed) - lets `Esc--` (which, like
    /// real TF's `/set kbnum=-`, has no digits yet) remember that the number being typed
    /// is negative until the first digit actually arrives.
    kbnum_sign: i64,
    /// TF's `%insert` variable: `true` = insert (default), `false` = overwrite. Toggled by
    /// the `toggle_insert` action (TF: `Insert` key / `Esc-v`, `/@test insert := !insert`)
    /// and by `/set insert=...` (mirrored in from the TF engine - see
    /// `App::process_pending_keyboard_ops`). `insert_char` overwrites the character under
    /// the cursor when this is `false` (appending instead, at end of line).
    pub insert: bool,
    /// The lines sent from here that are still on screen above the one being typed (TF's
    /// `%cleardone` off), oldest first, and how many of their rows show: `fit_sent` trims
    /// it as the typed line grows, and rows it scrolls off never come back, as in TF.
    /// Display state of this console only - nothing else sees it.
    pub sent: VecDeque<SentEntry>,
    pub sent_rows: usize,
    /// The line the last Enter put in history (`take_input`, then `substitute_history`):
    /// `None` when it put none. What the console shares with every interface's history
    /// (`App::flush_input_share`).
    pub last_recorded: Option<String>,
}

impl InputArea {
    pub fn new(visible_height: u16) -> Self {
        Self {
            buffer: String::new(),
            cursor_position: 0,
            viewport_start_line: 0,
            visible_height,
            width: 80,
            prompt_len: 0,
            history: Vec::new(),
            history_index: None,
            temp_input: String::new(),
            search_prefix: None,
            search_index: None,
            kill_ring: Vec::new(),
            kbnum: None,
            kbnum_sign: 1,
            insert: true,
            sent: VecDeque::new(),
            sent_rows: 0,
            last_recorded: None,
        }
    }

    /// Leave a sent line on screen above the next one (TF's `%cleardone` off): its rows
    /// at the current width join those shown; `fit_sent` keeps them inside the area.
    pub fn push_sent(&mut self, entry: SentEntry) {
        self.sent_rows += entry.rows(self.width as usize).len();
        self.sent.push_back(entry);
    }

    /// Forget every sent line (`/dokey redraw`, the setting turned on).
    pub fn clear_sent(&mut self) {
        self.sent.clear();
        self.sent_rows = 0;
    }

    /// The display lines the typed line fills, counted to at most `max` (and at least
    /// one): its whole length, not just up to the cursor, as TF grows the input window.
    pub fn live_rows(&self, max: usize) -> usize {
        let mut rows = 1usize;
        if max > 1 {
            self.walk_line_starts(|line, _| {
                rows = line + 1;
                rows < max
            });
        }
        rows.min(max.max(1))
    }

    /// Fit the sent lines into an input area `height` rows tall, at the current width and
    /// prompt: as many of their last rows as the typed line leaves room for. Trimming is
    /// for good (TF scrolled them off), and entries wholly above what shows are dropped.
    /// Returns the rows shown.
    pub fn fit_sent(&mut self, height: usize) -> usize {
        if self.sent.is_empty() {
            self.sent_rows = 0;
            return 0;
        }
        // One past the area, to tell "fills it" from "needs scrolling".
        let live = self.live_rows(height + 1);
        let room = height.saturating_sub(live);
        let width = self.width as usize;
        let mut rows = 0usize;
        let mut keep = 0usize;
        for entry in self.sent.iter().rev() {
            if rows >= self.sent_rows.min(room) {
                break;
            }
            rows += entry.rows(width).len();
            keep += 1;
        }
        self.sent_rows = self.sent_rows.min(room).min(rows);
        let drop = self.sent.len() - keep;
        self.sent.drain(..drop);
        // A typed line that fits below them is never scrolled: as it grew, a frame with
        // the old split could scroll its first row away, and adjust_viewport alone only
        // moves the viewport to keep the cursor in it.
        if live <= height - self.sent_rows {
            self.viewport_start_line = 0;
        }
        self.sent_rows
    }

    pub fn set_dimensions(&mut self, width: u16, height: u16) {
        self.width = width.max(1);
        self.visible_height = height;
        self.adjust_viewport();
    }

    /// Display line *and* column of the cursor, in one walk of the text before it.
    ///
    /// `cursor_line` and `cursor_column` run the identical loop, so the callers that
    /// need both (vertical cursor movement) used to walk the same prefix twice. On a
    /// large paste each walk is the dominant cost of the keystroke, so they share one.
    pub fn cursor_line_col(&self) -> (usize, usize) {
        if self.width == 0 {
            return (0, 0);
        }
        let width = self.width as usize;
        let first_line_capacity = width.saturating_sub(self.prompt_len);
        let text_before_cursor = &self.buffer[..self.cursor_position];

        // Walk through lines, splitting at newlines and width-based wraps
        let mut line = 0;
        let mut col_width = 0; // display width consumed on current line
        let mut is_first_line = true;

        for c in text_before_cursor.chars() {
            if c == '\n' {
                line += 1;
                col_width = 0;
                is_first_line = false;
                continue;
            }
            let cw = input_char_width(c);
            let capacity = if is_first_line { first_line_capacity } else { width };
            col_width += cw;
            if capacity > 0 && col_width >= capacity {
                // Line is full — if exactly full, cursor wraps to next line
                // (col_width resets so next char starts fresh)
                if col_width == capacity {
                    line += 1;
                    col_width = 0;
                    is_first_line = false;
                } else {
                    // Overflows — char itself is on next line
                    line += 1;
                    col_width = cw;
                    is_first_line = false;
                }
            }
        }
        (line, col_width)
    }

    pub fn cursor_line(&self) -> usize {
        self.cursor_line_col().0
    }

    pub fn adjust_viewport(&mut self) {
        let cursor_line = self.cursor_line();
        let visible = self.visible_height as usize;

        if cursor_line < self.viewport_start_line {
            self.viewport_start_line = cursor_line;
        } else if cursor_line >= self.viewport_start_line + visible {
            self.viewport_start_line = cursor_line.saturating_sub(visible - 1);
        }
    }

    pub fn move_cursor_left(&mut self) {
        if self.cursor_position > 0 {
            // Find the previous character boundary
            let mut new_pos = self.cursor_position - 1;
            while new_pos > 0 && !self.buffer.is_char_boundary(new_pos) {
                new_pos -= 1;
            }
            self.cursor_position = new_pos;
            self.adjust_viewport();
        }
    }

    pub fn move_cursor_right(&mut self) {
        if self.cursor_position < self.buffer.len() {
            // Find the next character boundary
            let mut new_pos = self.cursor_position + 1;
            while new_pos < self.buffer.len() && !self.buffer.is_char_boundary(new_pos) {
                new_pos += 1;
            }
            self.cursor_position = new_pos;
            self.adjust_viewport();
        }
    }

    pub fn insert_char(&mut self, c: char) {
        // TF-parity plan Job 20 (P2.4): any typed character cancels a pending numeric
        // prefix (tf-help #kbnum: "when any other keybinding is typed, that keybinding may
        // use the value of %kbnum... %kbnum is cleared after the keybinding has run").
        self.clear_kbnum();
        if self.insert {
            self.buffer.insert(self.cursor_position, c);
        } else {
            // Overwrite mode (TF's `%insert` off): replace the character under the cursor;
            // at end of line there's nothing to overwrite, so just append.
            if self.cursor_position < self.buffer.len() {
                let mut end = self.cursor_position + 1;
                while end < self.buffer.len() && !self.buffer.is_char_boundary(end) {
                    end += 1;
                }
                self.buffer.replace_range(self.cursor_position..end, &c.to_string());
            } else {
                self.buffer.push(c);
            }
        }
        self.cursor_position += c.len_utf8();
        self.adjust_viewport();
        self.history_index = None;
    }

    /// Insert a whole string at the cursor (e.g. a paste) in one pass, rather
    /// than looping `insert_char` per character.
    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.clear_kbnum();
        self.buffer.insert_str(self.cursor_position, s);
        self.cursor_position += s.len();
        self.adjust_viewport();
        self.history_index = None;
    }

    /// Import Picture's links go in at the cursor without touching the text around them
    /// (`picture::link_insertion`: a space where a neighbour isn't one), and the cursor is
    /// left at the link's first character.
    pub fn insert_link(&mut self, link: &str) {
        let before = self.buffer[..self.cursor_position].chars().next_back();
        let after = self.buffer[self.cursor_position..].chars().next();
        let (text, at) = crate::picture::link_insertion(before, after, link);
        let start = self.cursor_position + at;
        self.insert_str(&text);
        self.cursor_position = start;
        self.adjust_viewport();
    }

    /// Start a negative numeric-prefix entry (TF `Esc--`: `/set kbnum=-`). Overwrites any
    /// prefix already pending, matching TF's own `/set` semantics - `Esc--` always begins a
    /// fresh entry. No digits have arrived yet, so `kbnum` itself stays `None` until the
    /// first `kbnum_digit` call; the sign is remembered separately (`kbnum_sign`).
    pub fn kbnum_negative(&mut self) {
        self.kbnum = None;
        self.kbnum_sign = -1;
    }

    /// Append one digit (`0..=9`) to the pending numeric prefix (TF `Esc-0`..`Esc-9`).
    /// tf-help #kbnum: "Once it is set, all typed digits are appended to it." Clamped to
    /// TF's own documented default `%max_kbnum` (999) so a long run of accidental digits
    /// can't turn a later repeat-count consumer into a very long loop.
    pub fn kbnum_digit(&mut self, digit: i64) {
        const MAX_KBNUM_MAGNITUDE: i64 = 999;
        let magnitude = match self.kbnum {
            Some(v) => (v.unsigned_abs() as i64 * 10 + digit).min(MAX_KBNUM_MAGNITUDE),
            None => digit,
        };
        self.kbnum = Some(self.kbnum_sign * magnitude);
    }

    /// Clear any pending numeric prefix without using it (TF `^G`/`/beep`: kbbind.tf's own
    /// comment - "^G does NOT honor kbnum, so it can be used to cancel kbnum entry" - and
    /// every other keystroke that isn't itself a kbnum-setting one; see
    /// `input_handler::dispatch_action`'s wrapper and `insert_char` above).
    pub fn clear_kbnum(&mut self) {
        self.kbnum = None;
        self.kbnum_sign = 1;
    }

    /// Consume the pending numeric prefix as a signed repeat/motion count, clearing it.
    /// Mirrors TF's ubiquitous `(kbnum?:1)` idiom (kbfunc.tf: `dokey_left = /@test
    /// kbgoto(kbpoint() - (kbnum?:1))`) - unset *or exactly zero* both default to `1`,
    /// since TF's `?:` tests truthiness, not presence. A negative result is meaningful to
    /// callers with a sense of direction: reverse instead of clamping (tf-help #kbnum: "For
    /// keybindings that have a sense of direction, negative values of kbnum reverse that
    /// direction").
    pub fn take_kbnum(&mut self) -> i64 {
        let n = match self.kbnum {
            Some(v) if v != 0 => v,
            _ => 1,
        };
        self.clear_kbnum();
        n
    }

    /// Like `take_kbnum`, but for actions with no sense of direction (word-case macros:
    /// `kb_capitalize_word`/`kb_downcase_word`/`kb_upcase_word` all use `/repeat -S
    /// $[kbnum>0?+kbnum:1]`) - zero *or negative* both default to `1` instead of reversing.
    pub fn take_kbnum_positive(&mut self) -> i64 {
        let n = match self.kbnum {
            Some(v) if v > 0 => v,
            _ => 1,
        };
        self.clear_kbnum();
        n
    }

    pub fn delete_char(&mut self) {
        if self.cursor_position > 0 {
            // Find the previous character boundary
            let mut new_pos = self.cursor_position - 1;
            while new_pos > 0 && !self.buffer.is_char_boundary(new_pos) {
                new_pos -= 1;
            }
            self.buffer.remove(new_pos);
            self.cursor_position = new_pos;
            self.adjust_viewport();
        }
    }

    pub fn delete_char_forward(&mut self) {
        if self.cursor_position < self.buffer.len() {
            self.buffer.remove(self.cursor_position);
        }
    }

    pub fn delete_word_before_cursor(&mut self) {
        if self.cursor_position == 0 {
            return;
        }

        let old_pos = self.cursor_position;
        // Work with characters, not bytes
        let before_cursor: String = self.buffer[..self.cursor_position].to_string();
        let mut chars: Vec<char> = before_cursor.chars().collect();

        // Skip whitespace immediately before cursor
        while !chars.is_empty() && chars.last().is_some_and(|c| c.is_whitespace()) {
            chars.pop();
        }

        // Delete word characters until we hit whitespace or start
        while !chars.is_empty() && chars.last().is_some_and(|c| !c.is_whitespace()) {
            chars.pop();
        }

        // Reconstruct the string
        let new_before: String = chars.into_iter().collect();
        let after_cursor = &self.buffer[self.cursor_position..];
        self.cursor_position = new_before.len();

        // Push killed text to kill ring
        let killed = self.buffer[self.cursor_position..old_pos].to_string();
        if !killed.is_empty() {
            self.kill_ring.push(killed);
        }

        self.buffer = new_before + after_cursor;
        self.adjust_viewport();
    }

    pub fn clear(&mut self) {
        // Push to kill ring if there's content
        if !self.buffer.is_empty() {
            self.kill_ring.push(self.buffer.clone());
        }
        self.buffer.clear();
        self.cursor_position = 0;
        self.viewport_start_line = 0;
        self.history_index = None;
        // A pending numeric prefix belongs to the line being edited; clearing the line
        // (including via `take_input`'s Enter-key path, which bypasses `dispatch_action`'s
        // own auto-clear - see its doc comment) cancels it too.
        self.clear_kbnum();
    }

    /// Take the current buffer as a submitted command, clearing it. `record_history`
    /// must be `false` while the current world's `echo_masked` is set (plan Phase 3,
    /// step 3.4 / finding 7): a password typed at a masked prompt must never land in
    /// arrow-key recall, where a later `history_prev()` would display it in the clear.
    /// This is independent of (and in addition to) `App::record_user_input`'s own
    /// `echo_masked` gate, which covers the per-world log/scrollback/broadcast side —
    /// this one only ever affects this `InputArea`'s own in-memory `history`.
    pub fn take_input(&mut self, record_history: bool) -> String {
        let input = self.buffer.clone();
        self.last_recorded = None;
        if !input.is_empty() && record_history {
            self.history.push(input.clone());
            self.last_recorded = Some(input.clone());
        }
        self.clear();
        input
    }

    /// TF's history substitution (`/help history`): a typed line `^old^new` finds the most
    /// recent history line containing `old` and replaces the first `old` in it with `new`
    /// (everything after the second `^`, carets included). `old` may be empty: `^^x`
    /// puts `x` in front of the last line. Call it after `take_input`; history ends up as
    /// TF keeps it - the new line in place of the `^old^new` one, nothing for a failure.
    pub fn substitute_history(&mut self, line: &str) -> HistorySub {
        let Some((old, new)) = line.strip_prefix('^').and_then(|rest| rest.split_once('^')) else {
            return HistorySub::NotSubstitution;
        };
        if self.history.last().is_some_and(|last| last == line) {
            self.history.pop();
        }
        match self.history.iter().rev().find(|h| h.contains(old)) {
            Some(found) => {
                let substituted = found.replacen(old, new, 1);
                self.history.push(substituted.clone());
                self.last_recorded = Some(substituted.clone());
                HistorySub::Substituted(substituted)
            }
            None => {
                self.last_recorded = None;
                HistorySub::NoMatch
            }
        }
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }

        match self.history_index {
            None => {
                self.temp_input = self.buffer.clone();
                self.history_index = Some(self.history.len() - 1);
            }
            Some(idx) if idx > 0 => {
                self.history_index = Some(idx - 1);
            }
            _ => return,
        }

        if let Some(idx) = self.history_index {
            self.buffer = self.history[idx].clone();
            self.cursor_position = self.buffer.len();
            self.adjust_viewport();
        }
    }

    pub fn history_next(&mut self) {
        match self.history_index {
            Some(idx) if idx < self.history.len() - 1 => {
                self.history_index = Some(idx + 1);
                self.buffer = self.history[idx + 1].clone();
            }
            Some(_) => {
                self.history_index = None;
                self.buffer = self.temp_input.clone();
            }
            None => return,
        }
        self.cursor_position = self.buffer.len();
        self.adjust_viewport();
    }

    /// Recall the first (oldest) history entry (TF: `/dokey RECALLBEG`, `Esc-<`).
    pub fn history_begin(&mut self) {
        self.history_begin_n(1);
    }

    /// Recall the last (most recent) history entry (TF: `/dokey RECALLEND`, `Esc->`).
    pub fn history_end(&mut self) {
        self.history_end_n(1);
    }

    /// `history_begin` with a numeric prefix (TF-parity plan Job 20/P2.4): recall the
    /// `n`-th oldest entry (1-based) instead of always the very first. Real TF's RECALLBEG
    /// is a C builtin with no kbfunc.tf wrapper to read its kbnum behavior from, so this is
    /// Clay's own extension of the documented general rule (tf-help #kbnum: "negative
    /// values of kbnum reverse that direction") applied to "jump to an end" the same way
    /// it's applied to every other directional consumer.
    pub fn history_begin_n(&mut self, n: i64) {
        if self.history.is_empty() {
            return;
        }
        if n < 0 {
            self.history_end_n(-n);
            return;
        }
        let last = self.history.len() as i64 - 1;
        let idx = n.saturating_sub(1).clamp(0, last) as usize;
        self.history_goto(idx);
    }

    /// `history_end` with a numeric prefix - see `history_begin_n`'s doc comment.
    pub fn history_end_n(&mut self, n: i64) {
        if self.history.is_empty() {
            return;
        }
        if n < 0 {
            self.history_begin_n(-n);
            return;
        }
        let last = self.history.len() as i64 - 1;
        let idx = (last - n.saturating_sub(1)).clamp(0, last) as usize;
        self.history_goto(idx);
    }

    /// Jump directly to a specific history entry, same bookkeeping as `history_prev`/`next`.
    fn history_goto(&mut self, idx: usize) {
        if self.history_index.is_none() {
            self.temp_input = self.buffer.clone();
        }
        self.history_index = Some(idx);
        self.buffer = self.history[idx].clone();
        self.cursor_position = self.buffer.len();
        self.adjust_viewport();
    }

    pub fn home(&mut self) {
        self.cursor_position = 0;
        self.adjust_viewport();
    }

    pub fn end(&mut self) {
        self.cursor_position = self.buffer.len();
        self.adjust_viewport();
    }

    /// Delete from cursor position to end of line (Ctrl+K)
    pub fn kill_to_end(&mut self) {
        let killed = self.buffer[self.cursor_position..].to_string();
        if !killed.is_empty() {
            self.kill_ring.push(killed);
        }
        self.buffer.truncate(self.cursor_position);
    }

    /// Delete from the start of the line to the cursor position (TF's `kb_backward_kill_line`,
    /// real TF's own `^U` - Clay's `^U` has instead always meant "clear the whole line",
    /// still available as the separate `clear_line` action/TF `DLINE`). Symmetric with
    /// `kill_to_end`: pushes the killed text to the kill ring so `^Y`/`yank` can restore it,
    /// unlike `clear`, which also empties the buffer but does not (by design) leave the
    /// cursor position `clear_line` callers expect it to.
    pub fn kill_to_start(&mut self) {
        let killed = self.buffer[..self.cursor_position].to_string();
        if !killed.is_empty() {
            self.kill_ring.push(killed);
        }
        self.buffer = self.buffer[self.cursor_position..].to_string();
        self.cursor_position = 0;
    }

    /// Delete forward to end of next word (Esc+D).
    /// Deletes non-word chars, then word chars, stopping before the first
    /// alphanumeric character of the next word.
    pub fn delete_word_forward(&mut self) {
        if self.cursor_position >= self.buffer.len() {
            return;
        }
        let after: Vec<char> = self.buffer[self.cursor_position..].chars().collect();
        let mut i = 0;
        // Skip non-word characters first
        while i < after.len() && !after[i].is_alphanumeric() {
            i += 1;
        }
        // Then skip word characters
        while i < after.len() && after[i].is_alphanumeric() {
            i += 1;
        }
        // Calculate byte offset to delete
        let byte_offset: usize = after[..i].iter().map(|c| c.len_utf8()).sum();
        let end = self.cursor_position + byte_offset;
        // Push killed text to kill ring
        let killed = self.buffer[self.cursor_position..end].to_string();
        if !killed.is_empty() {
            self.kill_ring.push(killed);
        }
        self.buffer.replace_range(self.cursor_position..end, "");
    }

    /// Move cursor to end of next word, converting characters to lowercase (Esc+L).
    /// Word characters are A-Z, a-z, 0-9. Skips trailing spaces.
    pub fn lowercase_word(&mut self) {
        self.transform_word(|_, c| c.to_lowercase().next().unwrap_or(c))
    }

    /// Move cursor to end of next word, converting characters to uppercase (Esc+U).
    /// Word characters are A-Z, a-z, 0-9. Skips trailing spaces.
    pub fn uppercase_word(&mut self) {
        self.transform_word(|_, c| c.to_uppercase().next().unwrap_or(c))
    }

    /// Move cursor to end of next word, capitalizing first letter of each word (Esc+C).
    /// Word characters are A-Z, a-z, 0-9. Skips trailing spaces.
    pub fn capitalize_word(&mut self) {
        self.transform_word(|is_start, c| {
            if is_start {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c.to_lowercase().next().unwrap_or(c)
            }
        })
    }

    /// Helper: transform characters from cursor to end of next word, then skip trailing spaces.
    /// The closure receives (is_word_start, char) and returns the replacement char.
    fn transform_word<F>(&mut self, transform: F)
    where
        F: Fn(bool, char) -> char,
    {
        if self.cursor_position >= self.buffer.len() {
            return;
        }
        let before = self.buffer[..self.cursor_position].to_string();
        let after: Vec<char> = self.buffer[self.cursor_position..].chars().collect();
        let mut i = 0;
        let mut result = String::new();
        let mut at_word_start = true;

        // Skip leading non-word characters (pass through unchanged)
        while i < after.len() && !after[i].is_alphanumeric() {
            result.push(after[i]);
            i += 1;
        }
        // Transform word characters
        while i < after.len() && after[i].is_alphanumeric() {
            result.push(transform(at_word_start, after[i]));
            at_word_start = false;
            i += 1;
        }
        // Skip trailing spaces (pass through unchanged, but cursor moves past them)
        while i < after.len() && after[i] == ' ' {
            result.push(after[i]);
            i += 1;
        }

        let rest: String = after[i..].iter().collect();
        self.cursor_position = before.len() + result.len();
        self.buffer = before + &result + &rest;
        self.adjust_viewport();
    }


    /// Walk the buffer's display-line boundaries, calling `f(line_index, byte_offset)`
    /// for the start of every line after line 0. Returning `false` from `f` stops the
    /// walk early.
    ///
    /// This is the **one** implementation of the input area's wrapping model, shared by
    /// every caller that maps a display line onto a byte offset. `render_input` used to
    /// carry a second, independent copy of this walk to locate its viewport, and the two
    /// disagreed on consecutive blank lines: the renderer's version stepped over the
    /// newline with a `.max(1)` and then skipped the same newline a second time, losing
    /// one display line per blank-line pair. The error accumulated down the buffer, so a
    /// paste holding thousands of blank lines drew text from a completely different
    /// region than the one the cursor had been placed in - which is what made a large
    /// paste look like it had rendered as nothing but blank space.
    ///
    /// It allocates nothing and stops as soon as the caller has what it needs, so a
    /// lookup near the top of a large buffer does not pay for the whole buffer.
    fn walk_line_starts<F>(&self, mut f: F)
    where
        F: FnMut(usize, usize) -> bool,
    {
        let width = self.width as usize;
        let first_line_capacity = width.saturating_sub(self.prompt_len);
        let mut current_line = 0usize;
        let mut col_width = 0usize;
        let mut is_first_line = true;
        let mut byte_pos = 0usize;

        for c in self.buffer.chars() {
            // Byte offset at which a new line begins, if this character ended one.
            let boundary = if c == '\n' {
                byte_pos += c.len_utf8();
                col_width = 0;
                is_first_line = false;
                Some(byte_pos)
            } else {
                let cw = input_char_width(c);
                let capacity = if is_first_line { first_line_capacity } else { width };
                col_width += cw;
                if capacity > 0 && col_width >= capacity {
                    byte_pos += c.len_utf8();
                    let at = if col_width == capacity {
                        // Exact fill - the next character starts the new line.
                        col_width = 0;
                        byte_pos
                    } else {
                        // Overflow - this character itself starts the new line.
                        col_width = cw;
                        byte_pos - c.len_utf8()
                    };
                    is_first_line = false;
                    Some(at)
                } else {
                    byte_pos += c.len_utf8();
                    None
                }
            };

            if let Some(at) = boundary {
                current_line += 1;
                if !f(current_line, at) {
                    return;
                }
            }
        }
    }

    /// Byte offsets at which display lines `first` and `first + count` begin, clamped
    /// to the end of the buffer. Lets `render_input` materialise only the slice it can
    /// actually draw instead of copying the whole buffer into a `Vec<char>` per frame.
    pub(crate) fn line_window_bytes(&self, first: usize, count: usize) -> (usize, usize) {
        let last = first.saturating_add(count);
        if last == 0 {
            return (0, 0);
        }
        let mut start: Option<usize> = if first == 0 { Some(0) } else { None };
        let mut end: Option<usize> = None;
        self.walk_line_starts(|line, at| {
            if line == first {
                start = Some(at);
            }
            if line == last {
                end = Some(at);
                return false;
            }
            true
        });
        let buf_len = self.buffer.len();
        (start.unwrap_or(buf_len), end.unwrap_or(buf_len))
    }

    /// Byte range `[start, next_start)` of display line `line`, or `None` when the
    /// buffer has no such line. `next_start` is the end of the buffer for the last
    /// line. Vertical cursor movement used to call `line_starts`, which built a
    /// `Vec` entry for every display line in the buffer - 23,666 of them for a 700KB
    /// paste, on each press of Up or Down. This looks up only the line it needs.
    fn line_span(&self, line: usize) -> Option<(usize, usize)> {
        let mut start: Option<usize> = if line == 0 { Some(0) } else { None };
        let mut next: Option<usize> = None;
        self.walk_line_starts(|l, at| {
            if l == line {
                start = Some(at);
            }
            if l == line + 1 {
                next = Some(at);
                return false;
            }
            true
        });
        start.map(|s| (s, next.unwrap_or(self.buffer.len())))
    }

    /// Move cursor up one line, maintaining column position if possible
    /// Move cursor up one line. Returns true if already at the top line
    /// (caller should trigger history_prev).
    pub fn move_cursor_up(&mut self) -> bool {
        let (current_line, current_col) = self.cursor_line_col();
        if current_line == 0 {
            return true; // At top — caller should navigate history
        }

        let target_line = current_line - 1;

        // Target column: maintain screen column, adjusted for prompt on first line
        let target_col = if target_line == 0 {
            // Moving to first line — current_col might include prompt offset visually,
            // but cursor_column returns text column without prompt
            current_col.min(self.prompt_len + current_col).saturating_sub(self.prompt_len)
        } else {
            current_col
        };

        if let Some((line_start, next_start)) = self.line_span(target_line) {
            // Walk from line_start to find the byte position at target_col display width
            let mut col = 0;
            let mut pos = line_start;
            for c in self.buffer[line_start..].chars() {
                if c == '\n' { break; }
                let cw = input_char_width(c);
                if col + cw > target_col { break; }
                col += cw;
                pos += c.len_utf8();
                // Stop at line boundary (start of the following display line)
                if pos >= next_start {
                    pos = next_start;
                    break;
                }
            }
            self.cursor_position = pos.min(self.buffer.len());
        }
        self.adjust_viewport();
        false
    }

    /// Move cursor down one line. Returns true if already at the bottom line
    /// (caller should trigger history_next).
    pub fn move_cursor_down(&mut self) -> bool {
        let (current_line, current_col) = self.cursor_line_col();
        let target_line = current_line + 1;

        // No such display line means the cursor is already on the last one. Asking for
        // the single line we are moving to replaces building a `Vec` of every line
        // start in the buffer just to read its length.
        let Some((line_start, next_start)) = self.line_span(target_line) else {
            return true; // At bottom — caller should navigate history
        };
        // Maintain column position
        let target_col = if current_line == 0 {
            // Moving from first line — screen column includes prompt,
            // but on subsequent lines there's no prompt offset
            let screen_col = self.prompt_len + current_col;
            screen_col.min(self.width as usize - 1)
        } else {
            current_col
        };

        {
            let mut col = 0;
            let mut pos = line_start;
            for c in self.buffer[line_start..].chars() {
                if c == '\n' { break; }
                let cw = input_char_width(c);
                if col + cw > target_col { break; }
                col += cw;
                pos += c.len_utf8();
                // Stop at line boundary
                if pos >= next_start {
                    pos = next_start;
                    break;
                }
            }
            self.cursor_position = pos.min(self.buffer.len());
        }
        self.adjust_viewport();
        false
    }

    /// Check if a character at the given position should be part of a word.
    /// Includes alphabetic characters and apostrophes between alphabetic characters.
    fn is_word_char(chars: &[char], pos: usize) -> bool {
        if pos >= chars.len() {
            return false;
        }
        let c = chars[pos];
        if c.is_alphabetic() {
            return true;
        }
        // Include apostrophe if it's between alphabetic characters (contractions like "didn't")
        if c == '\'' {
            let has_alpha_before = pos > 0 && chars[pos - 1].is_alphabetic();
            let has_alpha_after = pos + 1 < chars.len() && chars[pos + 1].is_alphabetic();
            return has_alpha_before && has_alpha_after;
        }
        false
    }

    pub fn current_word(&self) -> Option<(usize, usize, String)> {
        if self.buffer.is_empty() {
            return None;
        }

        let chars: Vec<char> = self.buffer.chars().collect();
        // Convert byte position to character position
        let char_pos = self.buffer[..self.cursor_position].chars().count();
        let pos = char_pos.min(chars.len());

        let mut start = pos;
        while start > 0 && Self::is_word_char(&chars, start - 1) {
            start -= 1;
        }

        let mut end = pos;
        while end < chars.len() && Self::is_word_char(&chars, end) {
            end += 1;
        }

        if start == end {
            if start > 0 && !chars[start - 1].is_alphabetic() {
                let mut prev_end = start - 1;
                while prev_end > 0 && !chars[prev_end - 1].is_alphabetic() {
                    prev_end -= 1;
                }
                if prev_end == 0 && !chars[0].is_alphabetic() {
                    return None;
                }
                end = prev_end;
                start = prev_end;
                while start > 0 && Self::is_word_char(&chars, start - 1) {
                    start -= 1;
                }
            } else {
                return None;
            }
        }

        let word: String = chars[start..end].iter().collect();
        Some((start, end, word))
    }

    /// Transpose the two characters before the cursor (Ctrl+T).
    /// If at end, swap last two chars. Otherwise swap char before cursor with char at cursor, advance cursor.
    pub fn transpose_chars(&mut self) {
        let chars: Vec<char> = self.buffer.chars().collect();
        if chars.len() < 2 {
            return;
        }
        let char_pos = self.buffer[..self.cursor_position].chars().count();
        if char_pos == 0 {
            return;
        }
        let (a, b) = if char_pos >= chars.len() {
            // At end: swap last two chars
            (chars.len() - 2, chars.len() - 1)
        } else {
            // Swap char before cursor with char at cursor, advance cursor
            (char_pos - 1, char_pos)
        };
        let mut new_chars = chars;
        new_chars.swap(a, b);
        self.buffer = new_chars.into_iter().collect();
        // Position cursor after the swapped pair
        let new_char_pos = b + 1;
        self.cursor_position = self.buffer.chars().take(new_char_pos).map(|c| c.len_utf8()).sum();
        self.adjust_viewport();
    }

    /// Collapse multiple spaces around cursor to a single space (Esc+Space).
    pub fn collapse_spaces(&mut self) {
        let chars: Vec<char> = self.buffer.chars().collect();
        let char_pos = self.buffer[..self.cursor_position].chars().count();
        if chars.is_empty() {
            return;
        }
        // Find extent of space run around cursor
        let mut start = char_pos;
        while start > 0 && chars[start - 1] == ' ' {
            start -= 1;
        }
        let mut end = char_pos;
        while end < chars.len() && chars[end] == ' ' {
            end += 1;
        }
        if end - start <= 1 {
            return; // 0 or 1 space, nothing to collapse
        }
        // Replace run with single space
        let before: String = chars[..start].iter().collect();
        let after: String = chars[end..].iter().collect();
        self.buffer = format!("{} {}", before, after);
        self.cursor_position = before.len() + 1; // After the single space
        self.adjust_viewport();
    }

    /// Scramble the interior letters of every word on the input line (`Esc-M`).
    ///
    /// The whole line, not the word at the cursor: the effect this reproduces is a
    /// sentence-level one, and scrambling a sentence a word at a time would take a
    /// keypress per word. The other word transforms (`Esc-u`/`Esc-l`/`Esc-c`) stay
    /// word-at-cursor; this one is shaped like `collapse_spaces` instead.
    ///
    /// Every non-letter keeps its position, so the line is still sendable as typed - see
    /// `scramble_words_with`.
    pub fn scramble_words(&mut self) {
        self.clear_kbnum();
        let mut rng = Scrambler::from_entropy();
        let scrambled = scramble_words_with(&self.buffer, &mut rng);
        if scrambled == self.buffer {
            return;
        }
        self.buffer = scrambled;
        // Scrambling permutes characters within a word, so the buffer's byte length is
        // unchanged and the cursor stays put - but a multi-byte letter that moved can
        // leave the old offset mid-character.
        self.cursor_position = self.cursor_position.min(self.buffer.len());
        while self.cursor_position < self.buffer.len()
            && !self.buffer.is_char_boundary(self.cursor_position)
        {
            self.cursor_position += 1;
        }
        self.adjust_viewport();
        self.history_index = None;
    }

    /// Insert last word from previous history entry (Esc+. / Esc+_).
    pub fn last_argument(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let prev = &self.history[self.history.len() - 1];
        if let Some(word) = prev.split_whitespace().last() {
            let word = word.to_string();
            self.buffer.insert_str(self.cursor_position, &word);
            self.cursor_position += word.len();
            self.adjust_viewport();
        }
    }

    /// Move cursor to matching bracket (Esc+-).
    pub fn goto_matching_bracket(&mut self) {
        let chars: Vec<char> = self.buffer.chars().collect();
        let char_pos = self.buffer[..self.cursor_position].chars().count();
        if char_pos >= chars.len() {
            return;
        }
        let ch = chars[char_pos];
        let (open, close, forward) = match ch {
            '(' => ('(', ')', true),
            '[' => ('[', ']', true),
            '{' => ('{', '}', true),
            ')' => ('(', ')', false),
            ']' => ('[', ']', false),
            '}' => ('{', '}', false),
            _ => return,
        };
        let mut depth = 0i32;
        if forward {
            for i in char_pos..chars.len() {
                if chars[i] == open { depth += 1; }
                if chars[i] == close { depth -= 1; }
                if depth == 0 {
                    self.cursor_position = chars[..i].iter().map(|c| c.len_utf8()).sum();
                    self.adjust_viewport();
                    return;
                }
            }
        } else {
            for i in (0..=char_pos).rev() {
                if chars[i] == close { depth += 1; }
                if chars[i] == open { depth -= 1; }
                if depth == 0 {
                    self.cursor_position = chars[..i].iter().map(|c| c.len_utf8()).sum();
                    self.adjust_viewport();
                    return;
                }
            }
        }
    }

    /// Delete word backward stopping at punctuation boundaries (Esc+Backspace).
    /// Like delete_word_before_cursor but treats non-alphanumeric as word boundaries.
    pub fn backward_kill_word_punctuation(&mut self) {
        if self.cursor_position == 0 {
            return;
        }
        let old_pos = self.cursor_position;
        let before_cursor: String = self.buffer[..self.cursor_position].to_string();
        let mut chars: Vec<char> = before_cursor.chars().collect();

        // Skip whitespace immediately before cursor
        while !chars.is_empty() && chars.last().is_some_and(|c| c.is_whitespace()) {
            chars.pop();
        }

        // Delete until we hit whitespace or a different character class
        // If starting on punctuation, delete punctuation. If on alnum, delete alnum.
        if let Some(&last) = chars.last() {
            if last.is_alphanumeric() {
                while !chars.is_empty() && chars.last().is_some_and(|c| c.is_alphanumeric()) {
                    chars.pop();
                }
            } else {
                // Punctuation: delete one run of non-alnum non-whitespace
                while !chars.is_empty() && chars.last().is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace()) {
                    chars.pop();
                }
            }
        }

        let new_before: String = chars.into_iter().collect();
        let after_cursor = &self.buffer[self.cursor_position..];
        self.cursor_position = new_before.len();

        // Push killed text to kill ring
        let killed = self.buffer[self.cursor_position..old_pos].to_string();
        if !killed.is_empty() {
            self.kill_ring.push(killed);
        }

        self.buffer = new_before + after_cursor;
        self.adjust_viewport();
    }

    /// Yank (paste) the most recent entry from the kill ring (Ctrl+Y).
    pub fn yank(&mut self) {
        if let Some(text) = self.kill_ring.last().cloned() {
            self.buffer.insert_str(self.cursor_position, &text);
            self.cursor_position += text.len();
            self.adjust_viewport();
        }
    }

    /// Move cursor backward one word (Esc+b / Ctrl+Left).
    pub fn word_left(&mut self) {
        if self.cursor_position == 0 {
            return;
        }
        let before: Vec<char> = self.buffer[..self.cursor_position].chars().collect();
        let mut i = before.len();
        // Skip whitespace/non-word chars
        while i > 0 && !before[i - 1].is_alphanumeric() {
            i -= 1;
        }
        // Skip word chars
        while i > 0 && before[i - 1].is_alphanumeric() {
            i -= 1;
        }
        self.cursor_position = before[..i].iter().map(|c| c.len_utf8()).sum();
        self.adjust_viewport();
    }

    /// Move cursor forward one word (Esc+f / Ctrl+Right).
    pub fn word_right(&mut self) {
        if self.cursor_position >= self.buffer.len() {
            return;
        }
        let after: Vec<char> = self.buffer[self.cursor_position..].chars().collect();
        let mut i = 0;
        // Skip non-word chars
        while i < after.len() && !after[i].is_alphanumeric() {
            i += 1;
        }
        // Skip word chars
        while i < after.len() && after[i].is_alphanumeric() {
            i += 1;
        }
        let byte_offset: usize = after[..i].iter().map(|c| c.len_utf8()).sum();
        self.cursor_position += byte_offset;
        self.adjust_viewport();
    }

    /// Search history backward for entries starting with current prefix (Esc+p).
    pub fn history_search_backward(&mut self) {
        if self.history.is_empty() {
            return;
        }
        // On first call, save current input as search prefix
        if self.search_prefix.is_none() {
            self.search_prefix = Some(self.buffer.clone());
            self.search_index = Some(self.history.len()); // Start past end
        }
        let prefix = self.search_prefix.clone().unwrap_or_default();
        let start = self.search_index.unwrap_or(self.history.len());
        // Scan backward from start-1
        if start == 0 {
            return; // Already at beginning
        }
        for i in (0..start).rev() {
            if self.history[i].starts_with(&prefix) {
                self.search_index = Some(i);
                self.buffer = self.history[i].clone();
                self.cursor_position = self.buffer.len();
                self.adjust_viewport();
                return;
            }
        }
    }

    /// Search history forward for entries starting with current prefix (Esc+n).
    pub fn history_search_forward(&mut self) {
        if self.search_prefix.is_none() {
            return; // No active search
        }
        let prefix = self.search_prefix.clone().unwrap_or_default();
        let start = self.search_index.unwrap_or(0);
        // Scan forward from start+1
        for i in (start + 1)..self.history.len() {
            if self.history[i].starts_with(&prefix) {
                self.search_index = Some(i);
                self.buffer = self.history[i].clone();
                self.cursor_position = self.buffer.len();
                self.adjust_viewport();
                return;
            }
        }
        // Past end: restore original input
        self.buffer = prefix;
        self.cursor_position = self.buffer.len();
        self.search_index = Some(self.history.len());
        self.adjust_viewport();
    }

    pub fn replace_word(&mut self, start: usize, end: usize, new_word: &str) {
        // start and end are character indices
        let before: String = self.buffer.chars().take(start).collect();
        let after: String = self.buffer.chars().skip(end).collect();
        self.buffer = format!("{}{}{}", before, new_word, after);
        // cursor_position needs to be a byte index
        self.cursor_position = before.len() + new_word.len();
        self.adjust_viewport();
    }
}

impl Default for InputArea {
    fn default() -> Self {
        Self::new(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_completes_a_world_name_after_world() {
        let names = ["alpha", "apex", "Beta", "mud", "mud2"];
        let tab = |text: &str| complete_world_arg(text, names.iter().copied());
        assert_eq!(tab("/world a").as_deref(), Some("/world alpha"));
        assert_eq!(tab("/world alpha").as_deref(), Some("/world alpha"), "narrowed to what is now typed");
        assert_eq!(tab("/world mud").as_deref(), Some("/world mud2"), "on to the next while it is a prefix");
        assert_eq!(tab("/world mud2").as_deref(), Some("/world mud2"));
        assert_eq!(tab("/worlds -e b").as_deref(), Some("/worlds -e Beta"), "case-insensitive, the flag kept");
        assert_eq!(tab("/WORLD -L  ap").as_deref(), Some("/WORLD -l apex"));
        assert_eq!(tab("/world ").as_deref(), Some("/world alpha"), "nothing typed: the first");
        assert_eq!(tab("/world -e").as_deref(), Some("/world -e"), "a flag alone: nothing to do");
        assert_eq!(tab("/world zz").as_deref(), Some("/world zz"), "no match: unchanged");
        assert_eq!(tab("/world"), None, "no argument: the command is completed");
        assert_eq!(tab("/wor a"), None);
        assert_eq!(tab("say a"), None);
    }

    /// app.js keeps its own copy (`completeWorldArg`), tried before a command is completed.
    #[test]
    fn the_web_client_completes_world_names_first() {
        let js = crate::http::WEB_APP_JS;
        let perform = &js[js.find("function performCompletion()").expect("performCompletion")..];
        let world = perform.find("completeWorldArg(inputValue)").expect("Tab asks for a world name");
        assert!(world < perform.find("completeCommand(inputValue)").expect("and for a command"), "a world name first");
    }

    /// Type `line` the way Enter does (recorded in history), then substitute.
    fn type_and_substitute(input: &mut InputArea, line: &str) -> HistorySub {
        input.buffer = line.to_string();
        let taken = input.take_input(true);
        input.substitute_history(&taken)
    }

    /// TF's `^old^new`, each case checked against real tf 5.0 beta 8: the first `old` in
    /// the most recent line containing it; `new` runs to the end of the line, carets and
    /// all; an empty `old` prefixes the last line; and history keeps the new line in
    /// place of the `^` one, and nothing for a failed one.
    #[test]
    fn test_substitute_history_matches_tf() {
        let mut input = InputArea::default();
        // The same session as the real-tf probe, line for line.
        assert_eq!(type_and_substitute(&mut input, "/echo hello world hello"), HistorySub::NotSubstitution);
        assert_eq!(type_and_substitute(&mut input, "^hello^bye"),
            HistorySub::Substituted("/echo bye world hello".into()));
        assert_eq!(type_and_substitute(&mut input, "^zzz^q"), HistorySub::NoMatch);
        assert_eq!(type_and_substitute(&mut input, "/echo abc"), HistorySub::NotSubstitution);
        assert_eq!(type_and_substitute(&mut input, "^b^"), HistorySub::Substituted("/echo ac".into()));
        assert_eq!(type_and_substitute(&mut input, "^c^X^"), HistorySub::Substituted("/eX^ho ac".into()));
        assert_eq!(type_and_substitute(&mut input, "/echo one two"), HistorySub::NotSubstitution);
        assert_eq!(type_and_substitute(&mut input, "^^z"), HistorySub::Substituted("z/echo one two".into()));
        assert_eq!(input.history, vec![
            "/echo hello world hello", "/echo bye world hello", "/echo abc", "/echo ac", "/eX^ho ac",
            "/echo one two", "z/echo one two",
        ]);
        // Not the form: no second caret.
        for line in ["^", "^abc", "plain", "a^b^c"] {
            assert_eq!(input.substitute_history(line), HistorySub::NotSubstitution, "{line}");
        }
    }

    #[test]
    fn test_kbnum_digit_accumulates() {
        let mut input = InputArea::default();
        input.kbnum_digit(1);
        input.kbnum_digit(2);
        assert_eq!(input.kbnum, Some(12), "Esc-1 Esc-2 should accumulate to 12, TF-style");
    }

    #[test]
    fn test_kbnum_negative_then_digit_keeps_sign() {
        let mut input = InputArea::default();
        input.kbnum_negative();
        assert_eq!(input.kbnum, None, "Esc-- alone sets no value yet, only the pending sign");
        input.kbnum_digit(2);
        assert_eq!(input.kbnum, Some(-2));
        input.kbnum_digit(3);
        assert_eq!(input.kbnum, Some(-23), "further digits keep accumulating under the same sign");
    }

    #[test]
    fn test_kbnum_negative_overwrites_pending_value() {
        // TF: `/set kbnum=-` always starts a fresh entry (kbbind.tf's `^[-'`), matching
        // ordinary `/set` semantics rather than appending onto whatever was there before.
        let mut input = InputArea::default();
        input.kbnum_digit(5);
        input.kbnum_negative();
        input.kbnum_digit(1);
        assert_eq!(input.kbnum, Some(-1));
    }

    #[test]
    fn test_take_kbnum_defaults_to_one() {
        let mut input = InputArea::default();
        assert_eq!(input.take_kbnum(), 1, "no pending prefix defaults to 1 (TF's kbnum?:1)");
        input.kbnum_digit(0);
        assert_eq!(input.take_kbnum(), 1, "an entered zero is falsy too, same as unset");
    }

    /// Plan Phase 3, step 3.4 (Job 10b, ECHO masking): `record_history: false` (passed by
    /// every caller when the current world's `echo_masked` is set) must not push into
    /// `history`, so a password never becomes reachable via a later Up-arrow.
    #[test]
    fn test_take_input_skips_history_when_record_history_false() {
        let mut input = InputArea::default();
        input.insert_str("hunter2");
        let out = input.take_input(false);
        assert_eq!(out, "hunter2", "the real typed text must still be returned and sent");
        assert!(input.history.is_empty(), "history must stay empty when record_history is false");
        assert!(input.buffer.is_empty(), "the buffer must still be cleared either way");
    }

    #[test]
    fn test_take_input_records_history_when_record_history_true() {
        let mut input = InputArea::default();
        input.insert_str("look");
        let out = input.take_input(true);
        assert_eq!(out, "look");
        assert_eq!(input.history, vec!["look".to_string()]);
    }

    #[test]
    fn test_take_input_never_records_empty_input_regardless_of_flag() {
        let mut input = InputArea::default(); // buffer already empty
        let out = input.take_input(true);
        assert_eq!(out, "");
        assert!(input.history.is_empty(), "empty input was never recorded before this job either");
    }

    #[test]
    fn test_take_kbnum_clears_after_use() {
        let mut input = InputArea::default();
        input.kbnum_digit(4);
        assert_eq!(input.take_kbnum(), 4);
        assert_eq!(input.kbnum, None, "kbnum must be cleared once consumed");
    }

    #[test]
    fn test_take_kbnum_positive_clamps_negative_to_one() {
        let mut input = InputArea::default();
        input.kbnum_negative();
        input.kbnum_digit(3);
        assert_eq!(input.take_kbnum_positive(), 1,
            "word-case actions (kb_capitalize_word's kbnum>0?+kbnum:1) never reverse");
    }

    #[test]
    fn test_clear_kbnum_resets_sign() {
        let mut input = InputArea::default();
        input.kbnum_negative();
        input.clear_kbnum();
        input.kbnum_digit(7);
        assert_eq!(input.kbnum, Some(7), "a cancelled negative entry must not leak its sign");
    }

    #[test]
    fn test_typed_char_clears_pending_kbnum() {
        let mut input = InputArea::default();
        input.kbnum_digit(5);
        input.insert_char('x');
        assert_eq!(input.kbnum, None, "an ordinary typed character cancels a pending prefix");
    }

    #[test]
    fn test_kbnum_digit_clamped_to_max() {
        let mut input = InputArea::default();
        for _ in 0..6 {
            input.kbnum_digit(9);
        }
        assert_eq!(input.kbnum, Some(999), "TF's own default %max_kbnum is 999");
    }

    #[test]
    fn test_insert_mode_default_true() {
        assert!(InputArea::default().insert);
    }

    #[test]
    fn test_insert_char_overwrites_when_insert_off() {
        let mut input = InputArea { buffer: "hello".to_string(), insert: false, ..Default::default() };
        input.insert_char('X');
        assert_eq!(input.buffer, "Xello", "overwrite mode replaces the char under the cursor");
        assert_eq!(input.cursor_position, 1);
    }

    #[test]
    fn test_insert_char_appends_at_end_when_insert_off() {
        let mut input = InputArea {
            buffer: "hi".to_string(),
            cursor_position: 2,
            insert: false,
            ..Default::default()
        };
        input.insert_char('!');
        assert_eq!(input.buffer, "hi!", "at end of line, overwrite mode just appends");
    }

    #[test]
    fn test_insert_char_inserts_when_insert_on() {
        let mut input = InputArea { buffer: "hello".to_string(), ..Default::default() };
        assert!(input.insert);
        input.insert_char('X');
        assert_eq!(input.buffer, "Xhello");
    }

    #[test]
    fn test_history_begin_n_and_end_n() {
        let mut input = InputArea {
            history: vec!["one".into(), "two".into(), "three".into(), "four".into()],
            ..Default::default()
        };
        input.history_begin_n(2);
        assert_eq!(input.buffer, "two", "n=2 from the start is the 2nd-oldest entry");
        input.history_end_n(2);
        assert_eq!(input.buffer, "three", "n=2 from the end is the 2nd-newest entry");
    }

    #[test]
    fn test_history_begin_n_negative_reverses_to_end() {
        let mut input = InputArea {
            history: vec!["one".into(), "two".into(), "three".into()],
            ..Default::default()
        };
        input.history_begin_n(-1);
        assert_eq!(input.buffer, "three", "negative n reverses RECALLBEG to count from the end");
    }

    /// `^V` (TF's `/dokey lnext`) exists so a control code can be typed at all — every
    /// such key is otherwise bound to an editing action. The old consumer matched only
    /// `KeyCode::Char` and dropped the modifier, so `^V ^A` inserted a plain "a".
    #[test]
    fn literal_char_maps_control_keys_to_control_codes() {
        use crossterm::event::{KeyCode, KeyModifiers};
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(literal_char(KeyCode::Char('a'), ctrl), Some('\u{1}'), "^A is 0x01");
        assert_eq!(literal_char(KeyCode::Char('A'), ctrl), Some('\u{1}'), "case-insensitive");
        assert_eq!(literal_char(KeyCode::Char('z'), ctrl), Some('\u{1a}'), "^Z is 0x1A");
        assert_eq!(literal_char(KeyCode::Char('@'), ctrl), Some('\u{0}'), "^@ is NUL");
        assert_eq!(literal_char(KeyCode::Char('['), ctrl), Some('\u{1b}'), "^[ is ESC");
        assert_eq!(literal_char(KeyCode::Char('?'), ctrl), Some('\u{7f}'), "^? is DEL");
    }

    #[test]
    fn literal_char_maps_named_keys_and_plain_chars() {
        use crossterm::event::{KeyCode, KeyModifiers};
        let none = KeyModifiers::NONE;
        assert_eq!(literal_char(KeyCode::Char('a'), none), Some('a'), "plain char unchanged");
        assert_eq!(literal_char(KeyCode::Esc, none), Some('\u{1b}'));
        assert_eq!(literal_char(KeyCode::Tab, none), Some('\t'));
        assert_eq!(literal_char(KeyCode::Enter, none), Some('\r'));
        // No literal form: the keystroke is dropped rather than inserting something wrong.
        assert_eq!(literal_char(KeyCode::F(5), none), None);
        assert_eq!(literal_char(KeyCode::Left, none), None);
    }

    /// A raw control character must never reach the terminal: 0x1B would open a real
    /// escape sequence and eat the rest of the frame.
    #[test]
    fn display_control_char_substitutes_visibly_and_one_for_one() {
        assert_eq!(display_control_char('\u{1}'), '\u{2401}', "0x01 draws as the picture glyph");
        assert_eq!(display_control_char('\u{1b}'), '\u{241b}', "ESC must never be emitted raw");
        assert_eq!(display_control_char('\u{7f}'), '\u{2421}', "DEL has its own glyph");
        assert_eq!(display_control_char('a'), 'a', "ordinary text untouched");
        assert_eq!(display_control_char('\n'), '\n', "newline stays a real line break");
        // The 1:1 property is what keeps cursor columns and misspelling char ranges valid.
        for c in ['\u{1}', '\u{1b}', '\u{7f}', 'a', '\u{4e2d}'] {
            assert_eq!(display_control_char(c).to_string().chars().count(), 1);
        }
    }
}
