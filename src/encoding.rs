use ratatui::style::Color;
use crate::util::strip_ansi_codes;

/// A C1 control character (U+0080-U+009F) — never safe to write to a terminal.
///
/// A terminal in a UTF-8 locale decodes the two bytes `C2 9F` back into U+009F = APC,
/// which opens an Application Program Command string and swallows everything that follows
/// until a String Terminator arrives. What follows, in Clay's case, is the cursor
/// positioning, scroll-region reset and separator-bar/input-area draw that
/// `render_output_crossterm` queues after the line — so those get eaten and the bottom of
/// the screen is left holding whatever was there before, including another world's output.
/// U+009B (CSI) and U+0084 (IND, which scrolls) are destructive in their own ways, and
/// tmux is stricter about all of them than a bare xterm.
///
/// It is invisible to Clay's own accounting as well: `unicode_width` reports `None` for a
/// C1 char, which the renderer's `visible_width` treats as zero columns.
///
/// This is reachable from ordinary MUD text — a world set to an 8-bit encoding while the
/// MUD actually sends UTF-8 turns every emoji into a run of C1 controls — so it is
/// filtered at decode (below) and again at display time, for text replayed out of the
/// archive that was stored before this guard existed.
pub fn is_c1_control(c: char) -> bool {
    ('\u{80}'..='\u{9f}').contains(&c)
}

/// Drop every C1 control from `s`, returning `s` untouched when there are none.
///
/// The prescan looks for 0xC2, the lead byte every C1 control has when UTF-8 encoded, so
/// the overwhelmingly common all-ASCII line costs one linear scan and no allocation.
pub fn strip_c1_controls(s: String) -> String {
    if !s.bytes().any(|b| b == 0xC2) {
        return s;
    }
    if !s.chars().any(is_c1_control) {
        return s;
    }
    s.chars().filter(|&c| !is_c1_control(c)).collect()
}

/// Job 9 (plan `investigate-differences-between-tinyfugu-fluffy-stallman.md`, T3.2):
/// `Serialize`/`Deserialize` added so `ProtocolState` (which holds `Option<Encoding>` as
/// `negotiated_encoding`) can itself derive them, matching `WorldStats`/`McpState`'s
/// existing serde derives — a plain 3-variant unit enum, so this is a mechanical addition
/// with no custom (de)serialization logic needed.
#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Encoding {
    #[default]
    Utf8,
    Latin1,
    Fansi,
}

/// Byte substituted by `Encoding::encode` for a character with no
/// representation in the target single-byte encoding (plan Job 13, Phase 4 /
/// 4.4). `?` (0x3F): plain ASCII, so it never needs telnet IAC-escaping and
/// can never itself be misread as a different character; it's also the
/// conventional fallback for exactly this situation (Python's
/// `errors='replace'` on single-byte codecs, `iconv//TRANSLIT`'s last
/// resort) — a human reading the MUD's screen sees "a character was lost
/// here," not mangled bytes, a silently dropped character, or a panic.
const ENCODE_SUBSTITUTE: u8 = b'?';

/// FANSI (CP437) below 0x80: CP437 draws its control bytes as symbols (☺☻♥♦♣♠ ... ☼►◄
/// ... ▲▼, and ⌂ for 0x7F), and FANSI MUDs send them as such - passed through as control
/// characters, `decode`'s control filter silently dropped them (a `☼` never showed).
/// The bytes that really are controls on a MUD connection stay controls: BEL (beeps, and
/// the OSC terminator), BS, TAB, LF, CR and ESC - so no `•◘○◙♪←` from those. 0x0E is ♫,
/// as a FANSI MUD's character table shows it (user report 2026-12-02), except where it
/// ends an ANSI music sequence (ansi_music.rs): `decode` keeps that one a control.
fn fansi_low_char(b: u8) -> char {
    match b {
        0x0E => '\u{266B}', // ♫ (the ANSI music terminator is decided in `decode`)
        0x01 => '\u{263A}', // ☺
        0x02 => '\u{263B}', // ☻
        0x03 => '\u{2665}', // ♥
        0x04 => '\u{2666}', // ♦
        0x05 => '\u{2663}', // ♣
        0x06 => '\u{2660}', // ♠
        0x0B => '\u{2642}', // ♂
        0x0C => '\u{2640}', // ♀
        0x0F => '\u{263C}', // ☼
        0x10 => '\u{25BA}', // ►
        0x11 => '\u{25C4}', // ◄
        0x12 => '\u{2195}', // ↕
        0x13 => '\u{203C}', // ‼
        0x14 => '\u{00B6}', // ¶
        0x15 => '\u{00A7}', // §
        0x16 => '\u{25AC}', // ▬
        0x17 => '\u{21A8}', // ↨
        0x18 => '\u{2191}', // ↑
        0x19 => '\u{2193}', // ↓
        0x1A => '\u{2192}', // →
        0x1C => '\u{221F}', // ∟
        0x1D => '\u{2194}', // ↔
        0x1E => '\u{25B2}', // ▲
        0x1F => '\u{25BC}', // ▼
        0x7F => '\u{2302}', // ⌂
        _ => b as char,
    }
}

/// Whether `c`, right after `ESC [ M` or `ESC [ N`, makes it an ANSI music sequence rather
/// than a plain CSI (Delete Lines / ...): a note, octave, tempo, length, digit, space or one
/// of `<>.#+-`. The one rule for `strip_non_sgr_sequences`, which keeps such a sequence
/// whole for ansi_music.rs, and FANSI's `decode`, which keeps its 0x0E a control.
pub(crate) fn is_music_lead(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | ' ' | '<' | '>' | '.' | '#' | '+' | '-')
}

/// Whether `bytes` starts an ANSI music sequence: `ESC [ M|N` and a music lead character.
fn starts_music(bytes: &[u8]) -> bool {
    matches!(bytes, [0x1B, b'[', b'M' | b'N', lead, ..] if is_music_lead(*lead as char))
}

impl Encoding {
    pub fn decode(&self, bytes: &[u8]) -> String {
        let result = match self {
            Encoding::Utf8 => String::from_utf8_lossy(bytes).to_string(),
            Encoding::Latin1 => {
                // ISO-8859-1, except for 0x80-0x9F, which is decoded as Windows-1252.
                //
                // Strict ISO-8859-1 maps 0x80-0x9F to the C1 control characters, and a C1
                // control that reaches the terminal wrecks the screen (see
                // `is_c1_control`). No MUD has ever meant to send SS2 or APC as text, and
                // `from_iana_name` already folds WINDOWS-1252/CP1252 into this variant, so
                // the CP1252 glyphs are both what the sender meant and the only safe
                // reading. This is what browsers do too: the WHATWG Encoding Standard
                // decodes the label "iso-8859-1" with the windows-1252 table.
                //
                // The five bytes CP1252 leaves undefined (0x81, 0x8D, 0x8F, 0x90, 0x9D)
                // stay C1 here and are dropped by the control filter at the end of this
                // function.
                bytes
                    .iter()
                    .map(|&b| match b {
                        0x80 => '\u{20AC}', // €
                        0x82 => '\u{201A}', // ‚
                        0x83 => '\u{0192}', // ƒ
                        0x84 => '\u{201E}', // „
                        0x85 => '\u{2026}', // …
                        0x86 => '\u{2020}', // †
                        0x87 => '\u{2021}', // ‡
                        0x88 => '\u{02C6}', // ˆ
                        0x89 => '\u{2030}', // ‰
                        0x8A => '\u{0160}', // Š
                        0x8B => '\u{2039}', // ‹
                        0x8C => '\u{0152}', // Œ
                        0x8E => '\u{017D}', // Ž
                        0x91 => '\u{2018}', // '
                        0x92 => '\u{2019}', // '
                        0x93 => '\u{201C}', // "
                        0x94 => '\u{201D}', // "
                        0x95 => '\u{2022}', // •
                        0x96 => '\u{2013}', // –
                        0x97 => '\u{2014}', // —
                        0x98 => '\u{02DC}', // ˜
                        0x99 => '\u{2122}', // ™
                        0x9A => '\u{0161}', // š
                        0x9B => '\u{203A}', // ›
                        0x9C => '\u{0153}', // œ
                        0x9E => '\u{017E}', // ž
                        0x9F => '\u{0178}', // Ÿ
                        _ => b as char,
                    })
                    .collect()
            }
            Encoding::Fansi => {
                // FANSI: CP437 encoding used by many MUDs
                // Full CP437 mapping to avoid C1 control character issues
                let to_char = |b: u8| -> char {
                        if b < 128 {
                            fansi_low_char(b)
                        } else {
                            // Complete CP437 high byte mapping (128-255)
                            match b {
                                // 0x80-0x9F: Accented letters and currency symbols
                                // IMPORTANT: These MUST be mapped to avoid C1 control chars
                                128 => '\u{00C7}', // Ç
                                129 => '\u{00FC}', // ü
                                130 => '\u{00E9}', // é
                                131 => '\u{00E2}', // â
                                132 => '\u{00E4}', // ä
                                133 => '\u{00E0}', // à
                                134 => '\u{00E5}', // å
                                135 => '\u{00E7}', // ç
                                136 => '\u{00EA}', // ê
                                137 => '\u{00EB}', // ë
                                138 => '\u{00E8}', // è
                                139 => '\u{00EF}', // ï
                                140 => '\u{00EE}', // î
                                141 => '\u{00EC}', // ì
                                142 => '\u{00C4}', // Ä
                                143 => '\u{00C5}', // Å
                                144 => '\u{00C9}', // É
                                145 => '\u{00E6}', // æ
                                146 => '\u{00C6}', // Æ
                                147 => '\u{00F4}', // ô
                                148 => '\u{00F6}', // ö
                                149 => '\u{00F2}', // ò
                                150 => '\u{00FB}', // û
                                151 => '\u{00F9}', // ù
                                152 => '\u{00FF}', // ÿ
                                153 => '\u{00D6}', // Ö
                                154 => '\u{00DC}', // Ü
                                155 => '\u{00A2}', // ¢ (cent sign - was causing CSI bug!)
                                156 => '\u{00A3}', // £ (pound sign)
                                157 => '\u{00A5}', // ¥ (yen sign)
                                158 => '\u{20A7}', // ₧ (peseta sign)
                                159 => '\u{0192}', // ƒ (florin sign)
                                // 0xA0-0xAF: More accented letters and symbols
                                160 => '\u{00E1}', // á
                                161 => '\u{00ED}', // í
                                162 => '\u{00F3}', // ó
                                163 => '\u{00FA}', // ú
                                164 => '\u{00F1}', // ñ
                                165 => '\u{00D1}', // Ñ
                                166 => '\u{00AA}', // ª
                                167 => '\u{00BA}', // º
                                168 => '\u{00BF}', // ¿
                                169 => '\u{2310}', // ⌐
                                170 => '\u{00AC}', // ¬
                                171 => '\u{00BD}', // ½
                                172 => '\u{00BC}', // ¼
                                173 => '\u{00A1}', // ¡
                                174 => '\u{00AB}', // «
                                175 => '\u{00BB}', // »
                                // 0xB0-0xDF: Box drawing characters
                                176 => '\u{2591}', // ░
                                177 => '\u{2592}', // ▒
                                178 => '\u{2593}', // ▓
                                179 => '\u{2502}', // │
                                180 => '\u{2524}', // ┤
                                181 => '\u{2561}', // ╡
                                182 => '\u{2562}', // ╢
                                183 => '\u{2556}', // ╖
                                184 => '\u{2555}', // ╕
                                185 => '\u{2563}', // ╣
                                186 => '\u{2551}', // ║
                                187 => '\u{2557}', // ╗
                                188 => '\u{255D}', // ╝
                                189 => '\u{255C}', // ╜
                                190 => '\u{255B}', // ╛
                                191 => '\u{2510}', // ┐
                                192 => '\u{2514}', // └
                                193 => '\u{2534}', // ┴
                                194 => '\u{252C}', // ┬
                                195 => '\u{251C}', // ├
                                196 => '\u{2500}', // ─
                                197 => '\u{253C}', // ┼
                                198 => '\u{255E}', // ╞
                                199 => '\u{255F}', // ╟
                                200 => '\u{255A}', // ╚
                                201 => '\u{2554}', // ╔
                                202 => '\u{2569}', // ╩
                                203 => '\u{2566}', // ╦
                                204 => '\u{2560}', // ╠
                                205 => '\u{2550}', // ═
                                206 => '\u{256C}', // ╬
                                207 => '\u{2567}', // ╧
                                208 => '\u{2568}', // ╨
                                209 => '\u{2564}', // ╤
                                210 => '\u{2565}', // ╥
                                211 => '\u{2559}', // ╙
                                212 => '\u{2558}', // ╘
                                213 => '\u{2552}', // ╒
                                214 => '\u{2553}', // ╓
                                215 => '\u{256B}', // ╫
                                216 => '\u{256A}', // ╪
                                217 => '\u{2518}', // ┘
                                218 => '\u{250C}', // ┌
                                219 => '\u{2588}', // █
                                220 => '\u{2584}', // ▄
                                221 => '\u{258C}', // ▌
                                222 => '\u{2590}', // ▐
                                223 => '\u{2580}', // ▀
                                // 0xE0-0xEF: Greek letters and math symbols
                                224 => '\u{03B1}', // α
                                225 => '\u{00DF}', // ß
                                226 => '\u{0393}', // Γ
                                227 => '\u{03C0}', // π
                                228 => '\u{03A3}', // Σ
                                229 => '\u{03C3}', // σ
                                230 => '\u{00B5}', // µ
                                231 => '\u{03C4}', // τ
                                232 => '\u{03A6}', // Φ
                                233 => '\u{0398}', // Θ
                                234 => '\u{03A9}', // Ω
                                235 => '\u{03B4}', // δ
                                236 => '\u{221E}', // ∞
                                237 => '\u{03C6}', // φ
                                238 => '\u{03B5}', // ε
                                239 => '\u{2229}', // ∩
                                // 0xF0-0xFF: Math symbols and special chars
                                240 => '\u{2261}', // ≡
                                241 => '\u{00B1}', // ±
                                242 => '\u{2265}', // ≥
                                243 => '\u{2264}', // ≤
                                244 => '\u{2320}', // ⌠
                                245 => '\u{2321}', // ⌡
                                246 => '\u{00F7}', // ÷
                                247 => '\u{2248}', // ≈
                                248 => '\u{00B0}', // °
                                249 => '\u{2219}', // ∙
                                250 => '\u{00B7}', // ·
                                251 => '\u{221A}', // √
                                252 => '\u{207F}', // ⁿ
                                253 => '\u{00B2}', // ²
                                254 => '\u{25A0}', // ■
                                255 => '\u{00A0}', // NBSP
                                _ => b as char, // Should never reach here
                            }
                        }
                };
                // 0x0E is ♫, except the one that ends an ANSI music sequence (an ESC that
                // starts one, up to its 0x0E or the end of the line): that stays the control
                // ansi_music.rs looks for in the decoded text.
                let mut music_open = false;
                let mut text = String::with_capacity(bytes.len());
                for (i, &b) in bytes.iter().enumerate() {
                    let c = match b {
                        0x1B => {
                            music_open = starts_music(&bytes[i..]);
                            '\x1b'
                        }
                        0x0E if music_open => {
                            music_open = false;
                            '\x0e'
                        }
                        b'\n' | b'\r' => {
                            music_open = false;
                            b as char
                        }
                        _ => to_char(b),
                    };
                    text.push(c);
                }
                text
            }
        };
        // Strip control characters that could cause rendering issues
        // Keep: \t (tab), \n (newline), \x1b (escape for ANSI sequences), \x07 (BEL for OSC termination)
        // Keep: \x0e (Ctrl-N, ANSI music terminator)
        // Also strip DEL (0x7F) and the C1 controls U+0080-U+009F (see `is_c1_control`);
        // `c >= ' '` alone lets every one of those through, which is how a UTF-8 MUD read
        // through an 8-bit encoding came to hand the terminal a raw APC.
        let filtered: String = result
            .chars()
            .filter(|&c| (c >= ' ' && c != '\x7f' && !is_c1_control(c)) || c == '\t' || c == '\n' || c == '\x1b' || c == '\x07' || c == '\x0e')
            .collect();

        // Strip non-color ANSI sequences (cursor movement, erase, etc.)
        // Keep only SGR sequences (those ending with 'm' for colors/styles)
        let result = strip_non_sgr_sequences(&filtered);

        // Strip any remaining control characters (BEL, carriage returns, etc.)
        // Keep Ctrl-N for ANSI music terminator
        result.chars().filter(|&c| (c >= ' ' && c != '\x7f' && !is_c1_control(c)) || c == '\t' || c == '\n' || c == '\x1b' || c == '\x0e').collect()
    }

    /// Encode `text` into this encoding's byte representation for the wire —
    /// the outbound half of `decode` (plan Job 13, Phase 4 / 4.4, finding 7:
    /// "`Encoding` can decode but cannot encode, so every writer emits UTF-8
    /// no matter what was negotiated"). Never panics and never emits a
    /// partial/invalid byte sequence: every `char` in `text` produces exactly
    /// one byte for `Latin1`/`Fansi`, or its UTF-8 bytes for `Utf8`.
    ///
    /// Built as a true inverse of `decode` rather than a hand-transcribed
    /// second copy of its tables, which is exactly the kind of place the
    /// Windows-1252-not-strict-ISO-8859-1 distinction documented on
    /// `decode`'s `Latin1` arm (see CLAUDE.md) could silently be lost: for
    /// each byte `b` in `0x80..=0xFF`, `decode(&[b])` is asked what character
    /// it produces, and that pairing is inverted. A byte `decode` filters
    /// out entirely (a C1 control — see `is_c1_control`) has no inverse and
    /// is simply absent from the table, which is correct: those bytes were
    /// never round-trippable through `decode` to begin with.
    pub fn encode(&self, text: &str) -> Vec<u8> {
        // Every encoding Clay speaks agrees with ASCII below 0x80, and typed
        // MUD commands are overwhelmingly plain ASCII — skip building the
        // reverse table entirely for that common case.
        if text.is_ascii() {
            return text.as_bytes().to_vec();
        }
        match self {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::Latin1 | Encoding::Fansi => {
                let reverse = self.build_encode_reverse_table();
                text.chars()
                    .map(|c| {
                        if (c as u32) < 0x80 {
                            // Already handled by the is_ascii() fast path above for an
                            // all-ASCII string, but a *mixed* string (the common real
                            // case - one accented word in an otherwise plain command)
                            // still reaches here per-char, so ASCII chars need their own
                            // identity mapping too.
                            c as u8
                        } else {
                            *reverse.get(&c).unwrap_or(&ENCODE_SUBSTITUTE)
                        }
                    })
                    .collect()
            }
        }
    }

    /// The `0x80..=0xFF -> char` inverse of this encoding's `decode`, built by
    /// calling `decode` itself (see `encode`'s doc comment for why). Only
    /// meaningful for the two table-based single-byte encodings; `Utf8`
    /// never calls this.
    fn build_encode_reverse_table(&self) -> std::collections::HashMap<char, u8> {
        let mut reverse = std::collections::HashMap::with_capacity(160);
        // Below 0x80 only bytes that decode to a non-ASCII symbol (FANSI's CP437
        // ☺..▼ and ⌂, see fansi_low_char) need an entry; ASCII maps to itself.
        for b in 0x00u16..=0xFF {
            let b = b as u8;
            if let Some(c) = self.decode(&[b]).chars().next() {
                if b >= 0x80 || !c.is_ascii() {
                    reverse.entry(c).or_insert(b);
                }
            }
        }
        reverse
    }

    pub fn name(&self) -> &'static str {
        match self {
            Encoding::Utf8 => "utf8",
            Encoding::Latin1 => "latin1",
            Encoding::Fansi => "fansi",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name.to_lowercase().as_str() {
            "latin1" => Encoding::Latin1,
            "fansi" => Encoding::Fansi,
            _ => Encoding::Utf8,
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Encoding::Utf8 => Encoding::Latin1,
            Encoding::Latin1 => Encoding::Fansi,
            Encoding::Fansi => Encoding::Utf8,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            Encoding::Utf8 => Encoding::Fansi,
            Encoding::Latin1 => Encoding::Utf8,
            Encoding::Fansi => Encoding::Latin1,
        }
    }

    /// Map an IANA charset name (case-insensitive) to a Clay Encoding.
    /// Returns None if the charset is not supported.
    pub fn from_iana_name(name: &str) -> Option<Encoding> {
        match name.to_uppercase().as_str() {
            "UTF-8" | "UTF8" => Some(Encoding::Utf8),
            "US-ASCII" | "ASCII" => Some(Encoding::Utf8), // ASCII is a subset of UTF-8
            "ISO-8859-1" | "ISO_8859-1" | "ISO_8859-1:1987" | "LATIN1" | "L1"
            | "WINDOWS-1252" | "CP1252" | "ISO-8859-15" | "LATIN-9" => Some(Encoding::Latin1),
            "IBM437" | "CP437" | "437" => Some(Encoding::Fansi),
            _ => None,
        }
    }

    /// Return the canonical IANA charset name for this encoding.
    pub fn iana_name(&self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Latin1 => "ISO-8859-1",
            Encoding::Fansi => "IBM437",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub fn name(&self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "light" => Theme::Light,
            _ => Theme::Dark,
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Theme::Dark => Theme::Light,
            Theme::Light => Theme::Dark,
        }
    }

    // Theme colors for TUI rendering
    pub fn bg(&self) -> Color {
        match self {
            Theme::Dark => Color::Reset,  // Use terminal default (usually black)
            Theme::Light => Color::White,
        }
    }

    pub fn fg(&self) -> Color {
        match self {
            Theme::Dark => Color::White,
            Theme::Light => Color::Black,
        }
    }

    pub fn fg_dim(&self) -> Color {
        match self {
            Theme::Dark => Color::DarkGray,
            Theme::Light => Color::Gray,
        }
    }

    pub fn fg_accent(&self) -> Color {
        match self {
            Theme::Dark => Color::Cyan,
            Theme::Light => Color::Blue,
        }
    }

    pub fn fg_highlight(&self) -> Color {
        match self {
            Theme::Dark => Color::Yellow,
            Theme::Light => Color::Rgb(180, 100, 0),  // Darker orange/gold for light theme
        }
    }

    pub fn fg_success(&self) -> Color {
        match self {
            Theme::Dark => Color::Green,
            Theme::Light => Color::Rgb(0, 128, 0),  // Darker green for light theme
        }
    }

    pub fn fg_error(&self) -> Color {
        match self {
            Theme::Dark => Color::Red,
            Theme::Light => Color::Rgb(180, 0, 0),  // Darker red for light theme
        }
    }

    pub fn popup_border(&self) -> Color {
        match self {
            Theme::Dark => Color::Cyan,
            Theme::Light => Color::Blue,
        }
    }

    pub fn popup_bg(&self) -> Color {
        match self {
            Theme::Dark => Color::Reset,
            Theme::Light => Color::Rgb(245, 245, 245),  // Light gray background
        }
    }

    pub fn button_selected_fg(&self) -> Color {
        match self {
            Theme::Dark => Color::Black,
            Theme::Light => Color::White,
        }
    }

    pub fn button_selected_bg(&self) -> Color {
        match self {
            Theme::Dark => Color::White,
            Theme::Light => Color::Blue,
        }
    }

    pub fn selection_bg(&self) -> Color {
        match self {
            Theme::Dark => Color::Rgb(40, 40, 60),  // Subtle highlight
            Theme::Light => Color::Rgb(200, 220, 255),  // Light blue
        }
    }
}

/// Rendering style for the console (TUI) separator bar.
///
/// `TinyFugue` is the historical look: every gap in the bar is filled with `_`
/// and the bar sits on the terminal background. `Web` drops the underscores
/// (they become plain spaces) and paints the bar with the active console
/// theme's `status_bar.bg` — the same color the web/GUI status bar uses.
///
/// `Web` is the default, so a fresh install matches the web/GUI interfaces out
/// of the box. This only affects a first invocation: once `separator_style` has
/// been written to settings.dat the stored value wins, so anyone already running
/// Clay keeps whatever they have.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum SeparatorStyle {
    TinyFugue,
    #[default]
    Web,
}

impl SeparatorStyle {
    /// (value, label) as every Settings window lists them - the console's `/setup`, the
    /// native GUI's Pick and the web page's select (a test pins index.html to this). One
    /// global setting shown in every interface (user ruling 2026-10-27), though only a
    /// console's bar changes.
    /// Labelled Clay and TinyFugue (user request 2026-10-28: "Web" became "Clay"); the
    /// value stays `web` in settings.dat and on the wire.
    pub const OPTIONS: &'static [(&'static str, &'static str)] = &[("web", "Clay"), ("tinyfugue", "TinyFugue")];

    pub fn name(&self) -> &'static str {
        match self {
            SeparatorStyle::TinyFugue => "tinyfugue",
            SeparatorStyle::Web => "web",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "tinyfugue" => SeparatorStyle::TinyFugue,
            "web" => SeparatorStyle::Web,
            // Unrecognised (a hand-edited settings.dat) falls back to the default
            // rather than to whichever arm happened to be last.
            _ => Self::default(),
        }
    }

    /// The character used to fill the gaps in the bar.
    pub fn fill_char(&self) -> char {
        match self {
            SeparatorStyle::TinyFugue => '_',
            SeparatorStyle::Web => ' ',
        }
    }
}

/// How a line this viewer owns - its ▶ new text, see `OutputLine::display_id` - is marked
/// (`Settings::new_indicator`, Setup's "New Indicator"): a green `▶ ` in front of it, a green
/// glow behind its first cells fading to the theme's background (src/newbg.rs), or not at
/// all. One global setting, shown in every interface's Settings. The rules for *which* lines
/// are marked, and when the marks go (leaving the world, Ctrl+L), are the same for both.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum NewIndicator {
    #[default]
    None,
    Character,
    Background,
    /// "Custom": the glow in one of `newbg::SCHEMES` (its index), picked from a window of
    /// them (user request 2026-10-28). Named `custom:<key>`.
    Custom(u8),
}

impl NewIndicator {
    /// (value, label) as every Settings window lists them - the console's `/setup`, the
    /// native GUI's Pick and the web page's select (a test pins index.html to this). The
    /// last is the Custom entry, bare: each window shows it as the scheme set or the first
    /// one (`setup::new_indicator_options`), and picking it opens the scheme picker. One
    /// word each (user request 2026-10-28: "New Background - Custom (Teal)" was too wide
    /// for a phone's Settings).
    pub const OPTIONS: &'static [(&'static str, &'static str)] =
        &[("none", "None"), ("character", "Character"), ("background", "Background"), (Self::CUSTOM, "Custom")];

    /// The scheme picker's title, in every interface (the console's glow_scheme popup, the
    /// web page's dialog, the native GUI's GlowScheme).
    pub const PICKER_TITLE: &'static str = "Custom Background";

    /// The Custom entry's bare value.
    pub const CUSTOM: &'static str = "custom";

    pub fn name(&self) -> String {
        match self {
            NewIndicator::None => "none".to_string(),
            NewIndicator::Character => "character".to_string(),
            NewIndicator::Background => "background".to_string(),
            NewIndicator::Custom(i) => format!("custom:{}", Self::scheme(*i).key),
        }
    }

    /// The label a Settings window shows for this value.
    pub fn label(&self) -> String {
        match self {
            NewIndicator::Custom(i) => format!("Custom ({})", Self::scheme(*i).label),
            other => Self::OPTIONS.iter().find(|(v, _)| *v == other.name()).map_or(String::new(), |(_, l)| l.to_string()),
        }
    }

    fn scheme(i: u8) -> &'static crate::newbg::Scheme {
        &crate::newbg::SCHEMES[(i as usize).min(crate::newbg::SCHEMES.len() - 1)]
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "character" => NewIndicator::Character,
            "background" => NewIndicator::Background,
            "none" => NewIndicator::None,
            // The Custom entry: its scheme, or the first for the bare entry or one unknown.
            custom if custom == Self::CUSTOM || custom.starts_with("custom:") => {
                let key = custom.strip_prefix("custom:").unwrap_or("");
                NewIndicator::Custom(crate::newbg::scheme_index(key).unwrap_or(0) as u8)
            }
            // Unrecognised (a hand-edited settings.dat) falls back to the default.
            _ => Self::default(),
        }
    }

    /// A value on the Custom entry (any scheme).
    pub fn is_custom_name(name: &str) -> bool {
        name == Self::CUSTOM || name.starts_with("custom:")
    }

    /// The glow's first colour, for the two background styles.
    pub fn glow_start(&self) -> Option<crate::reveal::Rgb> {
        match self {
            NewIndicator::Background => Some(crate::newbg::GREEN),
            NewIndicator::Custom(i) => Some(Self::scheme(*i).start),
            _ => None,
        }
    }

    /// The setting as it was before it had styles: a bool, on = the ▶ character.
    pub fn from_legacy(on: bool) -> Self {
        if on { NewIndicator::Character } else { NewIndicator::None }
    }

    /// From the wire: the style's name when the peer knows styles, else its bool
    /// (`GlobalSettingsMsg.new_indicator` / `.new_line_indicator`).
    pub fn from_wire(name: &str, legacy_on: bool) -> Self {
        if name.is_empty() { Self::from_legacy(legacy_on) } else { Self::from_name(name) }
    }

    /// The bool an older peer reads: any style but None is "on".
    pub fn is_on(&self) -> bool {
        *self != NewIndicator::None
    }
}

/// World switching mode for Up/Down arrow cycling
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum WorldSwitchMode {
    #[default]
    UnseenFirst,
    Alphabetical,
}

impl WorldSwitchMode {
    pub fn name(&self) -> &'static str {
        match self {
            WorldSwitchMode::UnseenFirst => "Unseen First",
            WorldSwitchMode::Alphabetical => "Alphabetical",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name.to_lowercase().as_str() {
            "alphabetical" => WorldSwitchMode::Alphabetical,
            _ => WorldSwitchMode::UnseenFirst,
        }
    }

    pub fn next(&self) -> Self {
        match self {
            WorldSwitchMode::UnseenFirst => WorldSwitchMode::Alphabetical,
            WorldSwitchMode::Alphabetical => WorldSwitchMode::UnseenFirst,
        }
    }
}

/// URL shortening service selection.
///
/// Which of these `/url` actually uses, and in what order, is the hidden
/// `url_shorteners=` key in settings.dat's `[global]` section (no UI - edit the file).
/// See `default_order` for what a file without that key gets seeded with.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum UrlShortener {
    #[default]
    IsGd,
    VGd,
    TinyUrl,
    /// No longer in `default_order()`, but still parsed from `url_shorteners=` so a user
    /// who wants it back only has to add `da.gd` to that list.
    DaGd,
    /// Not in `default_order()` either. Added because is.gd and v.gd — which share an
    /// operator and a backend, so they fail together — began returning
    /// "Error, database insert failed" for every request, leaving tinyurl as the only
    /// working default. ulvis.net answers in plain text and its links 301 straight to
    /// the target rather than through an interstitial. It does refuse some domains
    /// outright ("Error: Domain not allowed"); that body is surfaced as an error by
    /// `lookup_tinyurl`'s must-start-with-http check, so the next service in the list
    /// gets its turn.
    Ulvis,
    /// Not in `default_order()`. Added when is.gd/v.gd were still failing every insert
    /// and da.gd's domain had picked up a Google Safe Browsing "some pages unsafe"
    /// verdict, so viewers of a da.gd link got a browser security warning. spoo.me's
    /// domain was clean, its links 302 straight to the target, and its anonymous v1 API
    /// allows 20 links a minute / 200 a day. It is the one service here that is not a
    /// plain-text GET: it takes a JSON POST and answers in JSON (`ShortenRequest::JsonPost`).
    SpooMe,
    /// Not in `default_order()`. Added alongside spoo.me as a backup: plain-text GET like
    /// is.gd, direct 302 to the target. A refused URL comes back as the bare body
    /// "Erreur", which the must-start-with-http check turns into an error.
    UrlzFr,
}

/// How to call a URL shortener and where its answer is: what `lookup_tinyurl` sends, and
/// what `parse_shortener_reply` reads back.
#[derive(Clone, Debug, PartialEq)]
pub enum ShortenRequest {
    /// GET this URL; the response body is the short link as plain text.
    PlainGet(String),
    /// POST `body` as JSON to `url`; the short link is the string at `field` in the JSON
    /// reply.
    JsonPost {
        url: &'static str,
        body: serde_json::Value,
        field: &'static str,
    },
}

impl UrlShortener {
    /// Settings.dat name for this service - what `url_shorteners=` is written with and
    /// parsed from.
    pub fn name(&self) -> &'static str {
        match self {
            UrlShortener::IsGd => "is.gd",
            UrlShortener::VGd => "v.gd",
            UrlShortener::TinyUrl => "tinyurl",
            UrlShortener::DaGd => "da.gd",
            UrlShortener::Ulvis => "ulvis.net",
            UrlShortener::SpooMe => "spoo.me",
            UrlShortener::UrlzFr => "urlz.fr",
        }
    }

    /// Inverse of `name`, tolerant of the obvious spellings. Returns None for anything
    /// unrecognized so `parse_list` can skip it instead of failing the whole line.
    pub fn from_name(s: &str) -> Option<UrlShortener> {
        match s.trim().to_lowercase().as_str() {
            "is.gd" | "isgd" => Some(UrlShortener::IsGd),
            "v.gd" | "vgd" => Some(UrlShortener::VGd),
            "tinyurl" | "tinyurl.com" => Some(UrlShortener::TinyUrl),
            "da.gd" | "dagd" => Some(UrlShortener::DaGd),
            "ulvis.net" | "ulvis" => Some(UrlShortener::Ulvis),
            "spoo.me" | "spoome" | "spoo" => Some(UrlShortener::SpooMe),
            "urlz.fr" | "urlz" | "urlzfr" => Some(UrlShortener::UrlzFr),
            _ => None,
        }
    }

    /// The list seeded into a settings.dat that has no `url_shorteners=` key yet.
    /// The **last** entry is the last-resort fallback: `shorten_url_fallback` tries it
    /// only after every other entry failed, and never promotes it to the front however
    /// well it worked last time. tinyurl sits there deliberately.
    pub fn default_order() -> Vec<UrlShortener> {
        vec![UrlShortener::IsGd, UrlShortener::VGd, UrlShortener::TinyUrl]
    }

    /// Parse the `url_shorteners=` CSV. Unknown names are skipped and duplicates
    /// collapsed (first occurrence wins, since position is the whole point of the
    /// setting); an empty or all-unrecognized value falls back to `default_order()` so
    /// the setting can never be typo'd into leaving `/url` with nothing to call.
    pub fn parse_list(csv: &str) -> Vec<UrlShortener> {
        let mut list: Vec<UrlShortener> = Vec::new();
        for part in csv.split(',') {
            if let Some(s) = UrlShortener::from_name(part) {
                if !list.contains(&s) {
                    list.push(s);
                }
            }
        }
        if list.is_empty() {
            UrlShortener::default_order()
        } else {
            list
        }
    }

    /// Serialize a list back to the `url_shorteners=` CSV form.
    pub fn list_to_string(list: &[UrlShortener]) -> String {
        list.iter().map(|s| s.name()).collect::<Vec<_>>().join(",")
    }

    /// The request that shortens `long_url` with this service.
    pub fn build_request(&self, long_url: &str) -> ShortenRequest {
        // `url=<long_url>`, percent-encoded so a target containing & or = can't truncate
        // the request.
        let url_query = || -> String {
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("url", long_url)
                .finish()
        };
        match self {
            UrlShortener::IsGd | UrlShortener::VGd => {
                let encoded: String = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("format", "simple")
                    .append_pair("url", long_url)
                    .finish();
                let host = if matches!(self, UrlShortener::VGd) { "v.gd" } else { "is.gd" };
                ShortenRequest::PlainGet(format!("https://{}/create.php?{}", host, encoded))
            }
            UrlShortener::TinyUrl => {
                ShortenRequest::PlainGet(format!("https://tinyurl.com/api-create.php?{}", url_query()))
            }
            UrlShortener::DaGd => ShortenRequest::PlainGet(format!("https://da.gd/s?{}", url_query())),
            // Plain-text response by default; `type=json` would only add parsing.
            UrlShortener::Ulvis => ShortenRequest::PlainGet(format!("https://ulvis.net/api.php?{}", url_query())),
            UrlShortener::UrlzFr => ShortenRequest::PlainGet(format!("https://urlz.fr/api_new.php?{}", url_query())),
            UrlShortener::SpooMe => ShortenRequest::JsonPost {
                url: "https://spoo.me/api/v1/shorten",
                body: serde_json::json!({ "long_url": long_url }),
                field: "short_url",
            },
        }
    }
}

/// Strip non-SGR ANSI escape sequences (cursor movement, erase, etc.)
/// Keep only SGR sequences (CSI ... m) for colors and styles
/// For cursor positioning sequences, insert appropriate separators
pub fn strip_non_sgr_sequences(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    // Check if a character is a CSI final byte (0x40-0x7E: @ through ~)
    fn is_csi_final_byte(c: char) -> bool {
        ('@'..='~').contains(&c)
    }

    // Check if a character is a valid CSI parameter byte
    // Valid: digits, semicolons, and leading private mode indicators (? < = >)
    fn is_csi_param_byte(c: char) -> bool {
        c.is_ascii_digit() || c == ';' || c == '?' || c == '<' || c == '=' || c == '>'
    }

    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Start of escape sequence
            match chars.peek() {
                Some(&'[') => {
                    // CSI sequence: ESC [ <params> <final byte>
                    // Final byte is 0x40-0x7E (@ through ~)
                    chars.next(); // consume '['

                    // Check for ANSI music sequence (ESC [ M or ESC [ N followed by music content)
                    // Preserve these entirely so music parser can process them
                    // Only treat as music if the char after M/N looks like music data
                    // (notes A-G, O octave, T tempo, L length, digits, spaces, MF/MB modifier, < >)
                    // Otherwise treat as normal CSI M (Delete Lines) or CSI N
                    if (chars.peek() == Some(&'M') || chars.peek() == Some(&'N')) && {
                        let mut lookahead = chars.clone();
                        lookahead.next(); // skip M/N
                        // Allow any letter (notes A-G, octave O, tempo T, length L,
                        // rest P, style S, execute X, modifiers F/B, etc.): `is_music_lead`,
                        // the rule FANSI's decode keeps a music sequence's 0x0E by.
                        lookahead.peek().is_some_and(|&c| is_music_lead(c))
                    } {
                        let music_prefix = chars.next().unwrap(); // consume M or N
                        // Preserve the sequence - add ESC [ M/N and continue collecting until terminator
                        result.push('\x1b');
                        result.push('[');
                        result.push(music_prefix);
                        // Collect rest of music sequence (terminated by Ctrl-N, newline, or another ESC)
                        while let Some(&sc) = chars.peek() {
                            if sc == '\x0e' || sc == '\n' || sc == '\r' {
                                // Include terminator
                                result.push(sc);
                                chars.next();
                                break;
                            } else if sc == '\x1b' {
                                // Another escape sequence starts - stop here
                                break;
                            } else {
                                result.push(sc);
                                chars.next();
                            }
                        }
                        continue;
                    }

                    let mut seq = String::new();
                    seq.push('\x1b');
                    seq.push('[');
                    let mut valid_sequence = true;
                    let mut has_private_prefix = false;
                    let mut has_digit = false;
                    // Whether the loop below ended at a real final byte. It can also end
                    // because the chunk ran out mid-sequence, and those two cases need
                    // opposite handling — see the `!reached_final` branch after it.
                    let mut reached_final = false;
                    while let Some(&sc) = chars.peek() {
                        if is_csi_final_byte(sc) {
                            // End of CSI sequence - but validate it first
                            // If we have a private prefix (?) but no digits, and the final byte
                            // could be the start of a URL scheme (h for https://, f for ftp://, etc.),
                            // treat this as malformed to avoid consuming URL text
                            if has_private_prefix && !has_digit && (sc == 'h' || sc == 'f') {
                                // This looks like ESC[?https:// or similar - treat as malformed
                                valid_sequence = false;
                                break;
                            }
                            chars.next();
                            seq.push(sc);
                            reached_final = true;
                            // Only keep SGR sequences (ending with 'm')
                            if sc == 'm' {
                                result.push_str(&seq);
                            } else {
                                // For cursor positioning sequences, add a space or newline
                                // to prevent text from different positions from concatenating
                                match sc {
                                    'H' | 'f' => {
                                        // Cursor position (row;col) - add newline
                                        if !result.ends_with('\n') && !result.is_empty() {
                                            result.push('\n');
                                        }
                                    }
                                    'A' | 'B' | 'E' | 'F' => {
                                        // Cursor up/down/next line/prev line - add newline
                                        if !result.ends_with('\n') && !result.is_empty() {
                                            result.push('\n');
                                        }
                                    }
                                    // Cursor column/forward/back - add space
                                    'G' | 'C' | 'D' | '`'
                                        if !result.ends_with(' ') && !result.ends_with('\n') && !result.is_empty() =>
                                    {
                                        result.push(' ');
                                    }
                                    _ => {
                                        // Other sequences (J, K, @, etc.) - just discard
                                    }
                                }
                            }
                            break;
                        } else if is_csi_param_byte(sc) {
                            // Valid parameter character - continue collecting
                            if sc == '?' || sc == '<' || sc == '=' || sc == '>' {
                                has_private_prefix = true;
                            }
                            if sc.is_ascii_digit() {
                                has_digit = true;
                            }
                            chars.next();
                            seq.push(sc);
                        } else {
                            // Invalid parameter character - this isn't a well-formed CSI sequence
                            // Abort and output what we've collected as literal text
                            valid_sequence = false;
                            break;
                        }
                    }
                    // If sequence was invalid, output the collected characters as literal
                    // text. Same for a sequence truncated by the end of the chunk: the
                    // `while let` above also exits when `peek()` runs out, with
                    // `valid_sequence` still true, so without `reached_final` the whole
                    // `\x1b[4` fragment was silently dropped and the next chunk's `7m`
                    // rendered as literal text. `decode` is called once per TCP read with
                    // no carry-over, so anything dropped here is gone for good.
                    if !valid_sequence || !reached_final {
                        result.push_str(&seq);
                    }
                }
                Some(&']') => {
                    // OSC sequence: ESC ] ... (terminated by BEL \x07 or ST ESC \)
                    chars.next(); // consume ']'
                    while let Some(&sc) = chars.peek() {
                        chars.next();
                        if sc == '\x07' {
                            // BEL terminates OSC
                            break;
                        } else if sc == '\x1b' {
                            // Check for ST (ESC \)
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                }
                Some(&'P') | Some(&'^') | Some(&'_') | Some(&'X') => {
                    // DCS, PM, APC, SOS sequences: terminated by ST (ESC \)
                    chars.next(); // consume the type character
                    while let Some(&sc) = chars.peek() {
                        chars.next();
                        if sc == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(&'N') | Some(&'O') => {
                    // SS2, SS3: followed by one character
                    chars.next(); // consume N or O
                    chars.next(); // consume the following character
                }
                Some(&c2) if c2.is_ascii_alphabetic() => {
                    // Simple escape sequence like ESC M (reverse line feed)
                    chars.next(); // consume the letter
                }
                None => {
                    // The chunk ended on a bare ESC. Dropping it is unrecoverable:
                    // `decode` runs once per TCP read with no carry-over, so the next read
                    // begins `[47m`, which is by then ordinary text, and the caller's
                    // partial-line reassembly concatenates the halves into `\x1b[0m[47m`
                    // — the escape body printed literally in the middle of a line. Emit it
                    // and let that reassembly put the sequence back together.
                    result.push('\x1b');
                }
                _ => {
                    // Unknown but *complete* escape sequence - discarding the ESC is this
                    // function's actual job.
                }
            }
        } else {
            result.push(c);
        }
    }

    result
}

/// Check if a line is visually empty (contains only ANSI codes and/or whitespace)
pub fn is_visually_empty(s: &str) -> bool {
    let mut in_escape = false;
    let mut in_csi = false;
    for c in s.chars() {
        if c == '\x1b' {
            in_escape = true;
            in_csi = false;
        } else if in_escape && !in_csi {
            if c == '[' {
                in_csi = true;
            } else {
                // Non-CSI escape sequence (e.g., ESC c) - ends after one char
                in_escape = false;
            }
        } else if in_csi {
            // CSI sequence: parameters then final byte (0x40-0x7E)
            if ('@'..='~').contains(&c) {
                in_escape = false;
                in_csi = false;
            }
        } else if !c.is_whitespace() {
            // Found visible content
            return false;
        }
    }
    true
}

/// Check if a line contains ANSI codes but no visible content.
/// Returns true for lines that should be filtered (ANSI-only garbage like cursor control).
/// Returns false for legitimate blank lines, lines with content, or lines with background colors.
pub fn is_ansi_only_line(s: &str) -> bool {
    let mut has_ansi = false;
    let mut in_escape = false;
    let mut in_csi = false;
    for c in s.chars() {
        if c == '\x1b' {
            has_ansi = true;
            in_escape = true;
            in_csi = false;
        } else if in_escape && !in_csi {
            if c == '[' {
                in_csi = true;
            } else {
                in_escape = false;
            }
        } else if in_csi {
            // CSI sequence: parameters then final byte (0x40-0x7E)
            if ('@'..='~').contains(&c) {
                in_escape = false;
                in_csi = false;
            }
        } else if !c.is_whitespace() {
            // Found visible content - not ANSI-only
            return false;
        }
    }
    // Only filter if it had ANSI codes but no visible content
    // BUT don't filter lines with background colors - those are visually meaningful
    has_ansi && !has_background_color(s)
}

/// Check if a line has ANSI background color codes.
/// Returns true if the line contains background color sequences like:
/// - [48;5;Nm (256-color background)
/// - [48;2;R;G;Bm (true color background)
/// - [4Xm where X is 0-7 (standard 8-color background)
/// - [10Xm where X is 0-7 (bright background)
pub fn has_background_color(s: &str) -> bool {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b'
            && chars.next() == Some('[') {
                // Collect the CSI parameters until we hit 'm' or non-numeric
                let mut params = String::new();
                while let Some(&ch) = chars.peek() {
                    if ch == 'm' {
                        chars.next();
                        break;
                    } else if ch.is_ascii_digit() || ch == ';' {
                        params.push(ch);
                        chars.next();
                    } else {
                        // Not a color code
                        break;
                    }
                }
                // Check for background color codes in parameters
                for param in params.split(';') {
                    // Standard background colors: 40-47
                    // Bright background colors: 100-107
                    if let Ok(n) = param.parse::<u32>() {
                        if (40..=47).contains(&n) || (100..=107).contains(&n) {
                            return true;
                        }
                    }
                    // 48;5;N or 48;2;R;G;B
                    if param == "48" {
                        return true;
                    }
                }
            }
    }
    false
}

/// Wrap URLs with OSC 8 hyperlink escape sequences for terminal clickability.
/// This makes URLs clickable in terminals that support OSC 8 (xfce4-terminal, gnome-terminal, etc.)
/// and ensures the full URL is accessible even when the visible text wraps across lines.
/// Format: \x1b]8;;URL\x07VISIBLE_TEXT\x1b]8;;\x07 (using BEL terminator for compatibility)
pub fn wrap_urls_with_osc8(s: &str) -> String {
    // Quick check - if no "http" in string, return as-is
    if !s.contains("http") {
        return s.to_string();
    }

    let mut result = String::with_capacity(s.len() * 2);
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    // A URL starts here? Compared in place: collecting the rest of the line into a String
    // at every character made this quadratic in the line's length, and it runs for every
    // line that mentions "http" - the row measurement included (`RowMetrics::rows_as`).
    const HTTP: &[char] = &['h', 't', 't', 'p', ':', '/', '/'];
    const HTTPS: &[char] = &['h', 't', 't', 'p', 's', ':', '/', '/'];
    let url_starts_at = |i: usize| chars[i..].starts_with(HTTP) || chars[i..].starts_with(HTTPS);

    while i < chars.len() {
        // Check for URL start (http:// or https://)
        if url_starts_at(i) {
            // Find the end of the URL (whitespace, quotes, or certain punctuation at end)
            let url_start = i;
            let mut url_end = i;

            // URL can contain most characters, ends at whitespace or certain delimiters.
            // ANSI CSI sequences (ESC [ ... <final>) embedded by color highlighting are
            // skipped so they don't truncate the URL — they stay in the visible text but
            // are stripped from the clean URL used in the OSC 8 parameter.
            while url_end < chars.len() {
                let c = chars[url_end];
                if c == '\x1b' {
                    // CSI sequence: ESC [ <params> <final 0x40-0x7E> — skip it entirely
                    if url_end + 1 < chars.len() && chars[url_end + 1] == '[' {
                        url_end += 2; // skip ESC [
                        while url_end < chars.len() {
                            let sc = chars[url_end];
                            url_end += 1;
                            if ('\x40'..='\x7e').contains(&sc) {
                                break;
                            }
                        }
                        continue;
                    }
                    // Any other ESC sequence terminates the URL
                    break;
                }
                if c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>'
                   || c == '[' || c == ']' || c == '(' || c == ')' || c == '{' || c == '}'
                   || c == '\u{201C}' || c == '\u{201D}' || c == '\u{2018}' || c == '\u{2019}' {
                    break;
                }
                url_end += 1;
            }

            // Strip trailing punctuation that isn't part of the URL. A colored URL often
            // ends with the punctuation *before* a reset sequence (e.g. "...cq7.\x1b[0m"),
            // so we also walk back over trailing CSI sequences and zero-width spaces to
            // reach the real trailing punctuation; otherwise it leaks into the href target.
            loop {
                if url_end <= url_start { break; }
                let c = chars[url_end - 1];
                if c == '\u{200B}' { url_end -= 1; continue; }
                if c == '.' || c == ',' || c == ';' || c == ':' || c == '!' || c == '?' {
                    url_end -= 1;
                    continue;
                }
                // Trailing CSI sequence: ESC '[' <params 0x20-0x3f>* <final 0x40-0x7e>
                if ('\x40'..='\x7e').contains(&c) {
                    let mut k = url_end - 1;
                    while k > url_start && ('\x20'..='\x3f').contains(&chars[k - 1]) { k -= 1; }
                    if k >= url_start + 2 && chars[k - 1] == '[' && chars[k - 2] == '\x1b' {
                        url_end = k - 2;
                        continue;
                    }
                }
                break;
            }

            if url_end > url_start {
                let href_span: String = chars[url_start..url_end].iter().collect();
                // Strip ANSI sequences and zero-width spaces for the OSC 8 parameter so
                // the browser receives a clean URL. The visible text keeps them intact.
                let clean_url = strip_ansi_codes(&href_span).replace('\u{200B}', "");

                // Extend the *visible* link region over trailing punctuation/quotes that
                // the terminal's own URL matcher would grab (xfce4-terminal, VTE, etc. run
                // independently of OSC 8). By covering those cells with our OSC 8 link,
                // Clay's clean href wins the click on every character — including the
                // trailing `.'` that would otherwise open with a 404.
                // We only advance link_end when we actually find an absorbable char; a
                // purely trailing ANSI sequence (e.g. \x1b[0;37m before " rest") is NOT
                // absorbed, preserving the existing behavior for that case.
                let mut link_end = url_end;
                let mut j = url_end;
                while j < chars.len() {
                    let c = chars[j];
                    // Skip CSI sequences (ESC '[' <params>* <final>)
                    if c == '\x1b' && j + 1 < chars.len() && chars[j + 1] == '[' {
                        j += 2;
                        while j < chars.len() {
                            let sc = chars[j];
                            j += 1;
                            if ('\x40'..='\x7e').contains(&sc) { break; }
                        }
                        continue;
                    }
                    // Skip zero-width spaces
                    if c == '\u{200B}' { j += 1; continue; }
                    // Absorb trailing punctuation and quotes the terminal would include
                    let absorbable = matches!(c,
                        '.' | ',' | ';' | ':' | '!' | '?' |
                        '"' | '\'' | '<' | '>' | '[' | ']' | '(' | ')' | '{' | '}' |
                        '\u{201C}' | '\u{201D}' | '\u{2018}' | '\u{2019}');
                    if absorbable { j += 1; link_end = j; continue; }
                    break;
                }

                // OSC 8 format: \x1b]8;;URL\x07VISIBLE_TEXT\x1b]8;;\x07
                // Using BEL (0x07) as terminator for better terminal compatibility.
                // href uses the clean stripped URL; visible text extends to link_end
                // (covers trailing punctuation/quotes the terminal would otherwise grab).
                let visible: String = chars[url_start..link_end].iter().collect();
                result.push_str("\x1b]8;;");
                result.push_str(&clean_url);
                result.push('\x07');
                result.push_str(&visible);
                result.push_str("\x1b]8;;\x07");
                i = link_end;
                continue;
            }
        }

        result.push(chars[i]);
        i += 1;
    }

    result
}

/// Replace colored square emoji with ANSI-colored block characters for console display
/// This ensures emoji like 🟩🟨 display in their proper colors in terminals
/// (Emoji fonts typically ignore ANSI colors, so we use block characters instead)
pub fn colorize_square_emojis(s: &str, zwj_enabled: bool) -> String {
    let mut result = String::with_capacity(s.len() * 2);
    let mut prev_was_zwj = false;
    for c in s.chars() {
        if c == '\u{200D}' {
            // Zero Width Joiner
            prev_was_zwj = true;
            if zwj_enabled {
                // Pass through ZWJ for native rendering
                result.push(c);
            }
            // When disabled, buffer but don't push (will be stripped along with following square)
        } else if let Some((r, g, b)) = colored_square_rgb(c) {
            if prev_was_zwj {
                if zwj_enabled {
                    // Pass through untouched for native ZWJ sequence rendering
                    result.push(c);
                }
                // When disabled, drop both ZWJ and colored square (show just base emoji)
            } else {
                // Standalone square - replace with colored block characters
                result.push_str(&format!("\x1b[38;2;{};{};{}m██\x1b[0m", r, g, b));
            }
            prev_was_zwj = false;
        } else {
            if prev_was_zwj && !zwj_enabled {
                // ZWJ was buffered but not followed by colored square - keep it
                result.push('\u{200D}');
            }
            prev_was_zwj = false;
            result.push(c);
        }
    }
    result
}

/// Get RGB color for a colored square emoji, if it is one
fn colored_square_rgb(c: char) -> Option<(u8, u8, u8)> {
    match c {
        '🟥' => Some((0xDD, 0x2E, 0x44)), // Red
        '🟧' => Some((0xF4, 0x90, 0x0C)), // Orange
        '🟨' => Some((0xFD, 0xCB, 0x58)), // Yellow
        '🟩' => Some((0x78, 0xB1, 0x59)), // Green
        '🟦' => Some((0x55, 0xAC, 0xEE)), // Blue
        '🟪' => Some((0xAA, 0x8E, 0xD6)), // Purple
        '🟫' => Some((0xA0, 0x6A, 0x42)), // Brown
        '⬛' => Some((0x31, 0x37, 0x3D)), // Black
        '⬜' => Some((0xE6, 0xE7, 0xE8)), // White
        _ => None,
    }
}

/// Convert Discord custom emoji tags to Unicode or :name: fallback
/// Format: <:name:id> or <a:name:id> (animated)
pub fn convert_discord_emojis(s: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;

    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"<a?:([^:]+):\d+>").unwrap()
    });

    re.replace_all(s, |caps: &regex::Captures| {
        let name = &caps[1];
        // Try to map to Unicode emoji
        emoji_name_to_unicode(name).unwrap_or_else(|| format!(":{}:", name))
    }).to_string()
}

/// Convert Discord custom emoji tags to clickable OSC 8 hyperlinks
/// Format: <:name:id> or <a:name:id> (animated)
/// Output: OSC 8 link wrapping :name: text that opens the emoji image URL
pub fn convert_discord_emojis_with_links(s: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;

    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"<(a?):([^:]+):(\d+)>").unwrap()
    });

    re.replace_all(s, |caps: &regex::Captures| {
        let animated = &caps[1] == "a";
        let name = &caps[2];
        let id = &caps[3];
        let ext = if animated { "gif" } else { "png" };
        let url = format!("https://cdn.discordapp.com/emojis/{}.{}", id, ext);
        // OSC 8 hyperlink format: \x1b]8;;URL\x07TEXT\x1b]8;;\x07
        format!("\x1b]8;;{}\x07:{}:\x1b]8;;\x07", url, name)
    }).to_string()
}

/// Map common emoji names to Unicode characters.
///
/// This is a lookup over `crate::emoji::EMOJI` (moved there in the emoji
/// picker's Step 1 — see `EMOJI-PICKER-ROADMAP.md`), rather than a hand-written
/// match, so the table has exactly one source of truth.
fn emoji_name_to_unicode(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    crate::emoji::lookup(&lower).map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The new-text indicator's styles by name: every option round-trips, an unknown name is
    /// the default (None), and the old bool maps onto the character.
    #[test]
    fn new_indicator_names_round_trip() {
        for (name, _) in &NewIndicator::OPTIONS[..3] {
            assert_eq!(NewIndicator::from_name(name).name(), *name);
        }
        for (i, s) in crate::newbg::SCHEMES.iter().enumerate() {
            let name = format!("custom:{}", s.key);
            assert_eq!(NewIndicator::from_name(&name), NewIndicator::Custom(i as u8));
            assert_eq!(NewIndicator::from_name(&name).name(), name);
            assert_eq!(NewIndicator::Custom(i as u8).glow_start(), Some(s.start));
        }
        assert_eq!(NewIndicator::from_name("custom"), NewIndicator::Custom(0), "the bare entry: the first scheme");
        assert_eq!(NewIndicator::from_name("custom:plaid"), NewIndicator::Custom(0));
        assert_eq!(NewIndicator::Custom(2).label(), "Custom (Blue)");
        assert_eq!(NewIndicator::Background.label(), "Background");
        assert_eq!(NewIndicator::Background.glow_start(), Some(crate::newbg::GREEN));
        assert_eq!(NewIndicator::Character.glow_start(), None);
        assert!(NewIndicator::is_custom_name("custom") && NewIndicator::is_custom_name("custom:red") && !NewIndicator::is_custom_name("background"));
        assert_eq!(NewIndicator::from_name("plaid"), NewIndicator::None);
        assert_eq!(NewIndicator::default(), NewIndicator::None);
        assert_eq!(NewIndicator::from_legacy(true), NewIndicator::Character);
        assert_eq!(NewIndicator::from_legacy(false), NewIndicator::None);
        assert_eq!(NewIndicator::from_wire("", true), NewIndicator::Character, "no name: the bool");
        assert_eq!(NewIndicator::from_wire("background", false), NewIndicator::Background, "a name wins");
        assert!(NewIndicator::Background.is_on() && NewIndicator::Character.is_on() && !NewIndicator::None.is_on());
    }

    #[test]
    fn fansi_decodes_cp437_low_symbols() {
        // CP437 draws its control bytes as symbols; they used to be dropped as controls.
        assert_eq!(Encoding::Fansi.decode(b"sun \x0f here"), "sun \u{263C} here");
        assert_eq!(Encoding::Fansi.decode(b"\x03\x04\x05\x06\x10\x11\x1e\x1f\x7f"), "♥♦♣♠►◄▲▼⌂");
        // Real controls keep their meaning: TAB/LF survive, ESC colours still parse,
        // BEL/CR/BS are stripped as before, Ctrl-N stays for ANSI music.
        assert_eq!(Encoding::Fansi.decode(b"a\tb\r\n"), "a\tb\n");
        assert_eq!(Encoding::Fansi.decode(b"\x1b[31mred\x1b[0m"), "\x1b[31mred\x1b[0m");
        assert_eq!(Encoding::Fansi.decode(b"x\x07\x08y"), "xy");
        assert_eq!(Encoding::Fansi.decode(b"\x1b[MFcde\x0e"), "\x1b[MFcde\x0e");
        // Other encodings are untouched.
        assert_eq!(Encoding::Utf8.decode(b"a\x0fb"), "ab");
        assert_eq!(Encoding::Latin1.decode(b"a\x0fb"), "ab");
    }

    /// FANSI's 0x0E is ♫, as a MUD's `+c` table shows it (user report 2026-12-02: code 14
    /// was blank), except the 0x0E that ends an ANSI music sequence, which stays the
    /// control ansi_music.rs ends the tune at.
    #[test]
    fn fansi_0x0e_is_a_note_except_as_the_music_terminator() {
        assert_eq!(Encoding::Fansi.decode(b"14:\x0e 15:\x0f"), "14:\u{266B} 15:\u{263C}");
        // A tune, then a ♫ in the text after it: the tune is still found and played.
        let decoded = Encoding::Fansi.decode(b"a\x1b[MT120CDE\x0eb \x0e");
        assert_eq!(decoded, "a\x1b[MT120CDE\x0eb \u{266B}");
        let (text, tunes) = crate::ansi_music::extract_music(&decoded);
        assert_eq!((text.as_str(), tunes.len()), ("ab \u{266B}", 1));
        // `ESC[M` with no note after it is a plain CSI (stripped), not music.
        assert_eq!(Encoding::Fansi.decode(b"\x1b[M\x0e"), "\u{266B}");
        // A tune ended by the line instead: the next line's 0x0E is a note again.
        assert_eq!(Encoding::Fansi.decode(b"\x1b[MCDE\n\x0e"), "\x1b[MCDE\n\u{266B}");
        // Typed back to a FANSI MUD, ♫ is 0x0E; other encodings keep 0x0E the control.
        assert_eq!(Encoding::Fansi.encode("\u{266B}"), vec![0x0E]);
        assert_eq!(Encoding::Utf8.decode(b"a\x0eb"), "a\x0eb");
        assert_eq!(Encoding::Latin1.decode(b"a\x0eb"), "a\x0eb");
    }

    #[test]
    fn test_url_shortener_default_order_excludes_dagd() {
        let order = UrlShortener::default_order();
        assert_eq!(order, vec![UrlShortener::IsGd, UrlShortener::VGd, UrlShortener::TinyUrl]);
        assert!(!order.contains(&UrlShortener::DaGd), "da.gd was dropped from the default list");
        // tinyurl stays the last-resort entry — shorten_url_fallback never promotes it.
        assert_eq!(order.last(), Some(&UrlShortener::TinyUrl));
    }

    #[test]
    fn test_url_shortener_list_roundtrip() {
        let list = vec![UrlShortener::TinyUrl, UrlShortener::DaGd, UrlShortener::VGd];
        let csv = UrlShortener::list_to_string(&list);
        assert_eq!(csv, "tinyurl,da.gd,v.gd");
        assert_eq!(UrlShortener::parse_list(&csv), list);
    }

    #[test]
    fn test_url_shortener_parse_list_order_is_preserved() {
        assert_eq!(
            UrlShortener::parse_list("v.gd, tinyurl ,is.gd"),
            vec![UrlShortener::VGd, UrlShortener::TinyUrl, UrlShortener::IsGd]
        );
    }

    #[test]
    fn test_url_shortener_parse_list_skips_unknown_and_dupes() {
        assert_eq!(
            UrlShortener::parse_list("is.gd,bogus.example,IS.GD,tinyurl.com"),
            vec![UrlShortener::IsGd, UrlShortener::TinyUrl]
        );
    }

    #[test]
    fn test_url_shortener_parse_list_falls_back_when_unusable() {
        // A typo'd or emptied setting must not leave /url with nothing to call.
        assert_eq!(UrlShortener::parse_list(""), UrlShortener::default_order());
        assert_eq!(UrlShortener::parse_list("nope,,also-nope"), UrlShortener::default_order());
    }

    /// The GET URL of a plain-text service, or the test fails.
    fn get_url(s: UrlShortener, long_url: &str) -> String {
        match s.build_request(long_url) {
            ShortenRequest::PlainGet(url) => url,
            other => panic!("{} should be a plain GET, got {:?}", s.name(), other),
        }
    }

    #[test]
    fn test_url_shortener_request_urls() {
        assert!(get_url(UrlShortener::IsGd, "http://x/y").starts_with("https://is.gd/create.php?"));
        assert!(get_url(UrlShortener::VGd, "http://x/y").starts_with("https://v.gd/create.php?"));
        assert!(get_url(UrlShortener::TinyUrl, "http://x/y").starts_with("https://tinyurl.com/api-create.php?"));
        assert!(get_url(UrlShortener::DaGd, "http://x/y").starts_with("https://da.gd/s?"));
        assert!(get_url(UrlShortener::Ulvis, "http://x/y").starts_with("https://ulvis.net/api.php?"));
        assert!(get_url(UrlShortener::UrlzFr, "http://x/y").starts_with("https://urlz.fr/api_new.php?"));
        assert_eq!(
            UrlShortener::SpooMe.build_request("http://x/y"),
            ShortenRequest::JsonPost {
                url: "https://spoo.me/api/v1/shorten",
                body: serde_json::json!({ "long_url": "http://x/y" }),
                field: "short_url",
            }
        );
    }

    #[test]
    fn test_every_shortener_round_trips_through_the_settings_name() {
        // Guards the four places a new service has to be wired: name(), from_name(),
        // build_request() and the CSV round trip. A variant added to only some of
        // them silently drops out of `url_shorteners=` on the next save.
        let target = "https://example.com/a?b=1&c=2";
        for s in [
            UrlShortener::IsGd,
            UrlShortener::VGd,
            UrlShortener::TinyUrl,
            UrlShortener::DaGd,
            UrlShortener::Ulvis,
            UrlShortener::SpooMe,
            UrlShortener::UrlzFr,
        ] {
            let name = s.name();
            assert_eq!(UrlShortener::from_name(name), Some(s), "{name} must parse back to itself");
            assert_eq!(
                UrlShortener::parse_list(name), vec![s],
                "{name} must survive the url_shorteners= CSV"
            );
            match s.build_request(target) {
                ShortenRequest::PlainGet(req) => {
                    assert!(req.starts_with("https://"), "{name} must build an https request, got {req}");
                    // The long URL has to be percent-encoded into the query, or a target
                    // containing & or = truncates the request.
                    assert!(
                        req.contains("https%3A%2F%2Fexample.com%2Fa%3Fb%3D1%26c%3D2"),
                        "{name} must percent-encode the target, got {req}"
                    );
                }
                ShortenRequest::JsonPost { url, body, field } => {
                    assert!(url.starts_with("https://"), "{name} must post over https, got {url}");
                    // In a JSON body the target travels verbatim - no query to truncate.
                    assert!(
                        body.as_object().is_some_and(|o| o.values().any(|v| v.as_str() == Some(target))),
                        "{name} must carry the target in its JSON body, got {body}"
                    );
                    assert!(!field.is_empty(), "{name} must name the reply field holding the link");
                }
            }
        }
    }

    #[test]
    fn test_from_iana_name_utf8() {
        assert_eq!(Encoding::from_iana_name("UTF-8"), Some(Encoding::Utf8));
        assert_eq!(Encoding::from_iana_name("utf-8"), Some(Encoding::Utf8));
        assert_eq!(Encoding::from_iana_name("UTF8"), Some(Encoding::Utf8));
        assert_eq!(Encoding::from_iana_name("US-ASCII"), Some(Encoding::Utf8));
        assert_eq!(Encoding::from_iana_name("ascii"), Some(Encoding::Utf8));
    }

    #[test]
    fn test_latin1_decode_never_emits_c1_controls() {
        // Every byte, straight through the Latin-1 decoder. Not one of the 256 may come
        // out as a C1 control: a single U+009F reaching the terminal opens an APC string
        // that eats Clay's separator-bar and input-area draw for the rest of the frame.
        let all: Vec<u8> = (0u8..=255).collect();
        let decoded = Encoding::Latin1.decode(&all);
        for c in decoded.chars() {
            assert!(
                !is_c1_control(c),
                "byte decode produced C1 control U+{:04X}",
                c as u32
            );
        }
    }

    #[test]
    fn test_latin1_decode_of_utf8_emoji_is_visible_mojibake() {
        // The reported bug: a world set to latin1 while the MUD actually speaks UTF-8.
        // The emoji cannot survive - the encoding is simply wrong - but the result has to
        // be harmless mojibake the user can see and diagnose, not terminal controls.
        // "\u{1F384}\u{1F514}\u{26A1}" is F0 9F 8E 84 F0 9F 94 94 E2 9A A1; under strict
        // ISO-8859-1 that is C1 APC/SS2/IND/CCH/SCI, which is what wedged the TUI.
        let decoded = Encoding::Latin1.decode("\u{1F384}\u{1F514}\u{26A1}".as_bytes());
        assert_eq!(decoded, "\u{F0}\u{178}\u{17D}\u{201E}\u{F0}\u{178}\u{201D}\u{201D}\u{E2}\u{161}\u{A1}");
        assert!(!decoded.chars().any(is_c1_control));
        // Nothing is dropped: 11 bytes in, 11 characters out.
        assert_eq!(decoded.chars().count(), 11);
    }

    #[test]
    fn test_latin1_decode_keeps_real_high_latin1_text() {
        // The CP1252 remap must not disturb 0xA0-0xFF, which ISO-8859-1 and CP1252 agree on.
        let decoded = Encoding::Latin1.decode(&[0xE9, 0xE8, 0xFC, 0xF1, 0xA9, 0xB0]);
        assert_eq!(decoded, "\u{E9}\u{E8}\u{FC}\u{F1}\u{A9}\u{B0}");
    }

    #[test]
    fn test_utf8_decode_strips_literal_c1_controls() {
        // A MUD can also send a well-formed UTF-8 encoding of a C1 control (C2 9F). The
        // Latin-1 remap does not cover that path, so the filter at the end of decode() has
        // to catch it.
        let decoded = Encoding::Utf8.decode("a\u{9f}b\u{9b}c\u{84}d".as_bytes());
        assert_eq!(decoded, "abcd");
    }

    #[test]
    fn test_fansi_decode_never_emits_c1_controls() {
        let all: Vec<u8> = (0u8..=255).collect();
        assert!(!Encoding::Fansi.decode(&all).chars().any(is_c1_control));
    }

    #[test]
    fn test_strip_c1_controls_leaves_clean_text_alone() {
        // The 0xC2 prescan must not corrupt the many non-C1 characters that share that
        // lead byte (NBSP, degree sign, the Latin-1 punctuation block).
        for s in ["plain ascii", "caf\u{e9} \u{b0}C \u{a9}2026", "\u{a0}nbsp\u{a0}", ""] {
            assert_eq!(strip_c1_controls(s.to_string()), s);
        }
        assert_eq!(strip_c1_controls("a\u{9f}b".to_string()), "ab");
        // Every C1, and nothing but C1, is removed.
        let c1: String = (0x80u32..=0x9f).map(|c| char::from_u32(c).unwrap()).collect();
        assert_eq!(strip_c1_controls(format!("x{c1}y")), "xy");
    }

    #[test]
    fn test_from_iana_name_latin1() {
        assert_eq!(Encoding::from_iana_name("ISO-8859-1"), Some(Encoding::Latin1));
        assert_eq!(Encoding::from_iana_name("iso-8859-1"), Some(Encoding::Latin1));
        assert_eq!(Encoding::from_iana_name("LATIN1"), Some(Encoding::Latin1));
        assert_eq!(Encoding::from_iana_name("WINDOWS-1252"), Some(Encoding::Latin1));
        assert_eq!(Encoding::from_iana_name("CP1252"), Some(Encoding::Latin1));
    }

    #[test]
    fn test_from_iana_name_fansi() {
        assert_eq!(Encoding::from_iana_name("IBM437"), Some(Encoding::Fansi));
        assert_eq!(Encoding::from_iana_name("CP437"), Some(Encoding::Fansi));
        assert_eq!(Encoding::from_iana_name("437"), Some(Encoding::Fansi));
    }

    #[test]
    fn test_from_iana_name_unknown() {
        assert_eq!(Encoding::from_iana_name("EBCDIC"), None);
        assert_eq!(Encoding::from_iana_name("SHIFT_JIS"), None);
        assert_eq!(Encoding::from_iana_name(""), None);
    }

    #[test]
    fn test_iana_name() {
        assert_eq!(Encoding::Utf8.iana_name(), "UTF-8");
        assert_eq!(Encoding::Latin1.iana_name(), "ISO-8859-1");
        assert_eq!(Encoding::Fansi.iana_name(), "IBM437");
    }

    // ======================================================================
    // Encoding::encode (plan Job 13, Phase 4 / 4.4, finding 7): CHARSET
    // outbound needs a true inverse of `decode`, including the Windows-1252
    // 0x80-0x9F band, plus a predictable, panic-free substitution for a
    // character with no representation in the target encoding.
    // ======================================================================

    /// Round-trip over the full byte range, for every encoding: whenever
    /// `decode(&[b])` produces exactly one character (i.e. `b` is
    /// round-trippable — see `encode`'s doc comment for why some bytes,
    /// filtered C1 controls, are not), `encode` of that character must
    /// reproduce `b` exactly.
    fn assert_encode_is_decode_inverse(enc: Encoding) {
        let mut round_trippable = 0;
        for b in 0u16..=255 {
            let b = b as u8;
            let decoded = enc.decode(&[b]);
            let mut chars = decoded.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                // decode(&[b]) produced zero or more-than-one char - a
                // filtered control. Not round-trippable; nothing to assert.
                continue;
            };
            // U+FFFD is decode's lossy stand-in for a byte with no valid
            // standalone meaning - only reachable for Utf8, where a lone
            // byte >= 0x80 is never valid UTF-8 by itself (it's either a
            // continuation byte with no lead, or a lead byte with no
            // continuation). Many different invalid bytes all collapse to
            // this same char, so it is the one case where decode produces
            // exactly one char yet is still not invertible - encoding
            // U+FFFD back can reproduce at most one of them, never all.
            if c == '\u{FFFD}' {
                continue;
            }
            round_trippable += 1;
            assert_eq!(
                enc.encode(&c.to_string()),
                vec![b],
                "{enc:?}: byte {b:#04x} decoded to {c:?} but didn't encode back to itself"
            );
        }
        // Sanity: this loop must actually be exercising real round trips, not
        // vacuously passing because every byte got filtered. Utf8 has the
        // fewest (98: the 95 printable ASCII bytes plus tab/newline/0x0E -
        // BEL survives decode's first control filter but not its second, and
        // a lone ESC is dropped entirely by strip_non_sgr_sequences as an
        // incomplete escape sequence); Latin1/Fansi add most of their
        // 0x80-0xFF table on top of that.
        assert!(round_trippable >= 90, "{enc:?}: suspiciously few round-trippable bytes ({round_trippable})");
    }

    #[test]
    fn test_encode_utf8_round_trips_full_byte_range() {
        assert_encode_is_decode_inverse(Encoding::Utf8);
    }

    #[test]
    fn test_encode_latin1_round_trips_full_byte_range() {
        assert_encode_is_decode_inverse(Encoding::Latin1);
    }

    #[test]
    fn test_encode_fansi_round_trips_full_byte_range() {
        assert_encode_is_decode_inverse(Encoding::Fansi);
    }

    /// The Windows-1252 band specifically (CLAUDE.md: Latin1's 0x80-0x9F
    /// decodes as Windows-1252, not strict ISO-8859-1) — spelled out byte by
    /// byte rather than relying only on the generic sweep above, since this
    /// is exactly the table a hand-transcribed reverse mapping could get
    /// subtly wrong (e.g. by using strict ISO-8859-1's C1 controls instead).
    #[test]
    fn test_encode_latin1_windows_1252_band_round_trips() {
        let cases: &[(u8, char)] = &[
            (0x80, '\u{20AC}'), // €
            (0x82, '\u{201A}'), // ‚
            (0x83, '\u{0192}'), // ƒ
            (0x85, '\u{2026}'), // …
            (0x91, '\u{2018}'), // '
            (0x92, '\u{2019}'), // '
            (0x93, '\u{201C}'), // "
            (0x94, '\u{201D}'), // "
            (0x96, '\u{2013}'), // –
            (0x97, '\u{2014}'), // —
            (0x99, '\u{2122}'), // ™
            (0x9F, '\u{0178}'), // Ÿ
        ];
        for &(byte, ch) in cases {
            assert_eq!(
                Encoding::Latin1.decode(&[byte]), ch.to_string(),
                "fixture out of sync with decode's own Windows-1252 table for {byte:#04x}"
            );
            assert_eq!(
                Encoding::Latin1.encode(&ch.to_string()), vec![byte],
                "encode didn't invert the Windows-1252 mapping for {byte:#04x} ({ch:?})"
            );
        }
        // The five codepoints CP1252 leaves undefined in this band stay C1
        // controls (see decode's doc comment) - decode drops them, so they
        // are not round-trippable and encode has no obligation to reproduce
        // them from their own literal char.
        for byte in [0x81u8, 0x8D, 0x8F, 0x90, 0x9D] {
            assert_eq!(Encoding::Latin1.decode(&[byte]), "", "byte {byte:#04x} should be filtered as a C1 control");
        }
    }

    /// A character with no representation in a single-byte encoding
    /// (Latin1/Fansi) must degrade to the chosen substitute, not panic and
    /// not silently vanish.
    #[test]
    fn test_encode_unrepresentable_character_substitutes_and_does_not_panic() {
        // CJK, well outside either single-byte table.
        assert_eq!(Encoding::Latin1.encode("日"), vec![ENCODE_SUBSTITUTE]);
        assert_eq!(Encoding::Fansi.encode("日"), vec![ENCODE_SUBSTITUTE]);
        // An emoji (multi-byte in UTF-8, still just "no representation" for a
        // single-byte encoding - not a panic-inducing edge case, just another
        // unrepresentable char).
        assert_eq!(Encoding::Latin1.encode("🎉"), vec![ENCODE_SUBSTITUTE]);
        // Mixed text: only the unrepresentable character is substituted: the
        // ASCII stays intact around it.
        assert_eq!(Encoding::Latin1.encode("HP:100日MP:50"), b"HP:100?MP:50".to_vec());
        // Utf8 has no "unrepresentable" character - never substitutes.
        assert_eq!(Encoding::Utf8.encode("日"), "日".as_bytes().to_vec());
    }

    /// `encode` is the identity for plain ASCII across every encoding - the
    /// overwhelmingly common case (an ordinary typed MUD command).
    #[test]
    fn test_encode_ascii_is_identity_for_every_encoding() {
        for enc in [Encoding::Utf8, Encoding::Latin1, Encoding::Fansi] {
            assert_eq!(enc.encode("look north"), b"look north".to_vec());
            assert_eq!(enc.encode(""), Vec::<u8>::new());
        }
    }

    /// A read boundary landing on an ESC must not delete it. `decode` runs once per TCP
    /// read with no carry-over, so a dropped byte here is unrecoverable: the next read
    /// begins `[47m`, which is then ordinary text, and the two halves concatenate into
    /// `\x1b[0m[47m` — the escape body printed literally on screen.
    #[test]
    fn decode_preserves_a_truncated_escape_at_end_of_chunk() {
        assert_eq!(Encoding::Utf8.decode(b"x\x1b"), "x\u{1b}",
            "a lone trailing ESC must survive decode");
        assert_eq!(Encoding::Utf8.decode(b"x\x1b["), "x\u{1b}[",
            "a truncated CSI introducer must survive decode");
        assert_eq!(Encoding::Utf8.decode(b"x\x1b[4"), "x\u{1b}[4",
            "a truncated CSI with params must survive decode");
    }

    /// The invariant the bug violates: splitting a chunk anywhere must not change what
    /// decode produces overall.
    #[test]
    fn decode_is_split_invariant() {
        let line: &[u8] = b"   \x1b[43m|\x1b[0m\x1b[47m \x1b[0m\x1b[43m|\x1b[0m";
        let whole = Encoding::Utf8.decode(line);
        for split in 0..line.len() {
            let a = Encoding::Utf8.decode(&line[..split]);
            let b = Encoding::Utf8.decode(&line[split..]);
            assert_eq!(format!("{a}{b}"), whole,
                "split at {split} changed the decoded result");
        }
    }
}
