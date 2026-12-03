//! Color Offset (`Settings::color_offset_percent`, Setup's "Color Offset"): text whose
//! colour is too close to the background it is drawn on is lightened (on a dark
//! background) or darkened (on a light one) until it can be read. One rule for every
//! interface: the native GUI's styler (`native_gui::core::style`), app.js
//! `adjustFgForContrast` (its port, pinned by `app_js_adjusts_contrast_by_the_same_rule`)
//! and the console's pass over a line's escape codes (`adjust_sgr_line`).
//!
//! Closeness is WCAG's contrast ratio of the two colours' luminances, not a distance in
//! RGB: the rule before it (until 2026-12-02) added up the channels' differences, so a
//! dark pure blue such as `38;2;0;0;160` on black (1.4:1, unreadable) counted as far
//! from the background and no setting ever touched it (user report 2026-12-02). It also
//! compared against a fixed near-black, never the theme's own background.

use std::borrow::Cow;

pub type Rgb = [u8; 3];

/// The contrast a setting asks for: none at 0, WCAG's 4.5:1 for body text at 100%.
pub fn target_ratio(percent: u32) -> f64 {
    1.0 + 3.5 * percent.min(100) as f64 / 100.0
}

/// WCAG relative luminance, 0 (black) to 1 (white).
pub fn luminance(c: Rgb) -> f64 {
    let lin = |v: u8| {
        let s = v as f64 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

fn ratio(la: f64, lb: f64) -> f64 {
    if la > lb { (la + 0.05) / (lb + 0.05) } else { (lb + 0.05) / (la + 0.05) }
}

/// WCAG contrast ratio of two colours, 1 (the same) to 21 (black on white).
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    ratio(luminance(a), luminance(b))
}

/// `fg` as it is drawn on `bg` at `percent`: unchanged when it already has the contrast
/// `target_ratio` asks for, else mixed toward white (or black, whichever the background
/// leaves more room for) just far enough to have it - so its hue stays. At 0, unchanged.
pub fn adjust(fg: Rgb, bg: Rgb, percent: u32) -> Rgb {
    if percent == 0 {
        return fg;
    }
    let target = target_ratio(percent);
    let lb = luminance(bg);
    if ratio(luminance(fg), lb) >= target {
        return fg;
    }
    let toward = if ratio(1.0, lb) >= ratio(0.0, lb) { 255.0 } else { 0.0 };
    let mix = |t: f64| -> Rgb { fg.map(|v| (v as f64 + (toward - v as f64) * t).round() as u8) };
    // The least mix that reaches the target (all the way when nothing does).
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..12 {
        let mid = (lo + hi) / 2.0;
        if ratio(luminance(mix(mid)), lb) >= target { hi = mid } else { lo = mid }
    }
    mix(hi)
}

/// A character Color Offset leaves in the colour the line gives it: box drawing, block
/// elements, the shades and the geometric shapes (U+2500-25FF), a picture's strokes rather
/// than text to read (user report 2026-12-02: in an ANSI City picture a car's `■` windows,
/// 67 on 196, went dark, a spire's light-grey `▐▌` on lighter grey turned to stripes and
/// its `╔╗`, 252 on 7, showed where the 8bit client's art hides them). Letters, digits and
/// punctuation are still adjusted, art made of them too. app.js `PICTURE_CHAR` is the same.
pub fn is_picture_char(c: char) -> bool {
    ('\u{2500}'..='\u{25FF}').contains(&c)
}

/// The background the console's text is drawn on where a line sets none: the terminal's
/// own, which Clay can't read, so black for the Dark console theme and white for Light.
pub fn console_default_bg(theme: crate::encoding::Theme) -> Rgb {
    match theme {
        crate::encoding::Theme::Dark => [0, 0, 0],
        crate::encoding::Theme::Light => [255, 255, 255],
    }
}

/// xterm's 256-colour palette above the 16 (the 6x6x6 cube, then 24 greys), as app.js
/// `color256ToRgb` has it; `None` for the 16, which are the terminal's own.
fn xterm_256(n: u32) -> Option<Rgb> {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match n {
        16..=231 => {
            let n = n - 16;
            Some([LEVELS[(n / 36) as usize], LEVELS[(n / 6 % 6) as usize], LEVELS[(n % 6) as usize]])
        }
        232..=255 => {
            let g = (8 + (n - 232) * 10) as u8;
            Some([g, g, g])
        }
        _ => None,
    }
}

/// A 38/48 colour's parameters after the 38/48: the colour (`None` for one of the 16 or
/// a malformed one) and how many parameters it took.
fn extended(rest: &[&str]) -> (Option<Rgb>, usize) {
    let num = |i: usize| rest.get(i).and_then(|p| p.parse::<u32>().ok());
    match rest.first().copied() {
        Some("5") => (num(1).and_then(xterm_256), 2.min(rest.len())),
        Some("2") => {
            let rgb = match (num(1), num(2), num(3)) {
                (Some(r), Some(g), Some(b)) if r < 256 && g < 256 && b < 256 => Some([r as u8, g as u8, b as u8]),
                _ => None,
            };
            (rgb, 4.min(rest.len()))
        }
        _ => (None, 0),
    }
}

/// What a line's escape codes have set so far.
struct SgrState {
    /// A foreground whose colour Clay knows (24-bit, or 256-colour above the 16); `None`
    /// for the default and the 16, which are drawn in the terminal's own palette.
    fg: Option<Rgb>,
    /// The background, `None` when it is one of the terminal's 16.
    bg: Option<Rgb>,
    reversed: bool,
}

impl SgrState {
    /// Applies one SGR's parameters; true when it set the foreground (a reset included).
    fn apply(&mut self, params: &str, default_bg: Rgb) -> bool {
        let parts: Vec<&str> = params.split(';').collect();
        let mut set_fg = false;
        let mut k = 0;
        while k < parts.len() {
            let p = parts[k];
            if p.contains(':') {
                // ITU's colon form (`38:2::r:g:b`): left as it is, and not judged.
                if p.starts_with("38") {
                    self.fg = None;
                    set_fg = true;
                } else if p.starts_with("48") {
                    self.bg = None;
                }
                k += 1;
                continue;
            }
            let n: u32 = if p.is_empty() { 0 } else { p.parse().unwrap_or(u32::MAX) };
            match n {
                0 => {
                    self.fg = None;
                    self.bg = Some(default_bg);
                    self.reversed = false;
                    set_fg = true;
                }
                7 => self.reversed = true,
                27 => self.reversed = false,
                30..=37 | 39 | 90..=97 => {
                    self.fg = None;
                    set_fg = true;
                }
                40..=47 | 100..=107 => self.bg = None,
                49 => self.bg = Some(default_bg),
                38 | 48 => {
                    let (colour, used) = extended(&parts[k + 1..]);
                    if n == 38 {
                        self.fg = colour;
                        set_fg = true;
                    } else {
                        self.bg = colour;
                    }
                    k += used;
                }
                _ => {}
            }
            k += 1;
        }
        set_fg
    }
}

/// Color Offset in the console: each 24-bit or 256-colour foreground of `text` that is too
/// close to its background (the line's own, or `default_bg`) is followed by an escape code
/// drawing it adjusted, and the line's colour is put back when the background changes so
/// it no longer needs it. The 16 colours are left to the terminal's palette, which is the
/// user's to set and which Clay can't read; so is text on one of the 16 backgrounds.
/// Escape codes take no columns, so wrapping and row counts are unchanged. A picture
/// character (`is_picture_char`) is drawn as the line has it. The code goes in front of
/// the first character it applies to, never inside an escape sequence. Borrows the line
/// when nothing changes - always, with the setting off or no `38;` in it.
pub fn adjust_sgr_line(text: &str, percent: u32, default_bg: Rgb) -> Cow<'_, str> {
    if percent == 0 || !text.contains("38;") {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut state = SgrState { fg: None, bg: Some(default_bg), reversed: false };
    // The adjusted colour the line's text wants from here, if any.
    let mut want: Option<Rgb> = None;
    // The adjusted colour Clay last drew in, while it stands.
    let mut drawn: Option<Rgb> = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            match bytes.get(i + 1) {
                Some(b'[') => {
                    let params_at = i + 2;
                    let mut j = params_at;
                    while j < bytes.len() && (0x30..=0x3F).contains(&bytes[j]) {
                        j += 1;
                    }
                    // Intermediate bytes, then the final one.
                    while j < bytes.len() && (0x20..=0x2F).contains(&bytes[j]) {
                        j += 1;
                    }
                    if j >= bytes.len() {
                        break;
                    }
                    if bytes[j] == b'm' && state.apply(&text[params_at..j], default_bg) {
                        drawn = None;
                    }
                    want = match (state.fg, state.bg, state.reversed) {
                        (Some(fg), Some(bg), false) => Some(adjust(fg, bg, percent)).filter(|a| *a != fg),
                        _ => None,
                    };
                    // A final byte that isn't one (a broken sequence) is left as text.
                    i = if (0x40..=0x7E).contains(&bytes[j]) { j + 1 } else { j };
                }
                // An OSC (OSC 8's link), to its BEL or ST.
                Some(b']') => {
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j] != 0x07 && !(bytes[j] == 0x1b && bytes.get(j + 1) == Some(&b'\\')) {
                        j += 1;
                    }
                    i = if j < bytes.len() && bytes[j] == 0x1b { j + 2 } else { j + 1 };
                }
                // Any other escape (`ESC ( B`): its intermediate bytes and its final character.
                _ => {
                    let mut j = i + 1;
                    while j < bytes.len() && (0x20..=0x2F).contains(&bytes[j]) {
                        j += 1;
                    }
                    i = j + text[j..].chars().next().map_or(0, char::len_utf8);
                }
            }
            continue;
        }
        let c = text[i..].chars().next().unwrap_or(' ');
        let wanted = if is_picture_char(c) { None } else { want };
        if wanted != drawn {
            // Drawn adjusted from here, or (a colour Clay drew no longer wanted) as the line has it.
            if let Some(colour) = wanted.or(state.fg) {
                let s = out.get_or_insert_with(|| String::with_capacity(text.len() + 32));
                s.push_str(&text[copied..i]);
                s.push_str(&format!("\x1b[38;2;{};{};{}m", colour[0], colour[1], colour[2]));
                copied = i;
            }
            drawn = wanted;
        }
        i += c.len_utf8();
    }
    match out {
        Some(mut s) => {
            s.push_str(&text[copied..]);
            Cow::Owned(s)
        }
        None => Cow::Borrowed(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line of the report: `38;2;0;0;160` text.
    const KRIN: &str = "\x1b[38;2;0;0;160mKrin says, \"how did he get a non-breaking space in there?\"\x1b[0m";
    /// The Dark - New theme's output background, near the native GUI's in the report.
    const DARK_BG: Rgb = [0x13, 0x19, 0x26];

    #[test]
    fn a_dark_blue_on_a_dark_background_is_lightened_from_ten_percent() {
        let blue = [0, 0, 160];
        assert!(contrast_ratio(blue, DARK_BG) < 1.3, "the reported colour is unreadable");
        assert_eq!(adjust(blue, DARK_BG, 5), blue, "5% asks for 1.175:1, which it has");
        for percent in [10, 25, 50, 100] {
            let got = adjust(blue, DARK_BG, percent);
            assert!(contrast_ratio(got, DARK_BG) >= target_ratio(percent), "{percent}%: {got:?}");
            assert!(got[2] > got[0] && got[0] == got[1], "{percent}%: still a blue, {got:?}");
        }
        // Just far enough: one step less of the mix would fall short.
        let got = adjust(blue, DARK_BG, 100);
        assert!(contrast_ratio(got.map(|v| v.saturating_sub(3)), DARK_BG) < 4.5, "{got:?}");
    }

    #[test]
    fn readable_text_and_the_setting_off_are_left_alone() {
        assert_eq!(adjust([0, 0, 160], DARK_BG, 0), [0, 0, 160]);
        for fg in [[232, 228, 236], [255, 255, 0], [68, 170, 68]] {
            assert_eq!(adjust(fg, DARK_BG, 100), fg, "{fg:?} reads already");
        }
    }

    #[test]
    fn on_a_light_background_text_is_darkened() {
        let white_bg = [255, 255, 255];
        let got = adjust([255, 255, 120], white_bg, 100);
        assert!(got.iter().zip([255, 255, 120]).all(|(a, b)| *a <= b), "{got:?}");
        assert!(contrast_ratio(got, white_bg) >= 4.5);
    }

    #[test]
    fn the_console_draws_the_reported_line_adjusted() {
        let black = [0, 0, 0];
        let got = adjust_sgr_line(KRIN, 50, black);
        let want = adjust([0, 0, 160], black, 50);
        let code = format!("\x1b[38;2;{};{};{}m", want[0], want[1], want[2]);
        assert_eq!(got, format!("\x1b[38;2;0;0;160m{code}Krin says, \"how did he get a non-breaking space in there?\"\x1b[0m"));
        assert_eq!(crate::util::strip_ansi_codes(&got), crate::util::strip_ansi_codes(KRIN), "no text added");
        assert!(matches!(adjust_sgr_line(KRIN, 0, black), Cow::Borrowed(_)), "off");
    }

    #[test]
    fn the_console_leaves_the_terminals_own_colours_and_readable_ones() {
        let black = [0, 0, 0];
        for line in [
            "\x1b[34mbasic blue\x1b[0m",
            "\x1b[38;5;4mthe 16 by number\x1b[0m",
            "\x1b[38;2;250;250;100myellow\x1b[0m",
            "\x1b[44m\x1b[38;2;0;0;160mon one of the 16 backgrounds\x1b[0m",
            "\x1b[7m\x1b[38;2;0;0;160mreversed\x1b[0m",
            "no codes 38; at all",
        ] {
            assert!(matches!(adjust_sgr_line(line, 100, black), Cow::Borrowed(_)), "{line:?}");
        }
        // 256-colour 17 is the cube's dark blue (0,0,95).
        assert!(matches!(adjust_sgr_line("\x1b[38;5;17mx", 50, black), Cow::Owned(_)));
    }

    #[test]
    fn a_pictures_strokes_keep_the_lines_colour() {
        for c in ['─', '╔', '▀', '▒', '■', '▲', '◿'] {
            assert!(is_picture_char(c), "{c}");
        }
        for c in ['a', '@', '~', '☺', '♥', '¥', '\u{24FF}', '\u{2600}'] {
            assert!(!is_picture_char(c), "{c}");
        }
        let black = [0, 0, 0];
        let line = "\x1b[38;2;0;0;160m▀a▄▄b";
        let orig = "\x1b[38;2;0;0;160m";
        let want = adjust([0, 0, 160], black, 50);
        let adj = format!("\x1b[38;2;{};{};{}m", want[0], want[1], want[2]);
        assert_eq!(adjust_sgr_line(line, 50, black), format!("{orig}▀{adj}a{orig}▄▄{adj}b"));
        // A line of nothing but picture characters is left as it is.
        assert!(matches!(adjust_sgr_line("\x1b[38;2;0;0;160m▀▀▄", 50, black), Cow::Borrowed(_)));
        // The report's car: `■` 67 on 196, a 256-colour pair the console judges too.
        assert!(matches!(adjust_sgr_line("\x1b[38;5;67m\x1b[48;5;196m■■■", 35, black), Cow::Borrowed(_)));
    }

    #[test]
    fn the_console_never_writes_inside_an_escape_sequence() {
        let black = [0, 0, 0];
        let want = adjust([0, 0, 160], black, 50);
        let adj = format!("\x1b[38;2;{};{};{}m", want[0], want[1], want[2]);
        // OSC 8 around a link's text: the colour goes in front of its first character.
        let line = "\x1b[38;2;0;0;160m\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\";
        assert_eq!(
            adjust_sgr_line(line, 50, black),
            format!("\x1b[38;2;0;0;160m\x1b]8;;http://x\x1b\\{adj}link\x1b]8;;\x1b\\"),
        );
        // A broken sequence before a character of two bytes doesn't split it, and `ESC ( B`
        // stays whole.
        let got = adjust_sgr_line("\x1b[38;2;0;0;160m\x1b[é \x1b(Bx", 50, black);
        assert!(got.contains('é') && got.ends_with(" \x1b(Bx"), "{got:?}");
    }

    #[test]
    fn the_console_follows_the_background_through_the_line() {
        let black = [0, 0, 0];
        let want = adjust([0, 0, 160], black, 50);
        let adjusted = format!("\x1b[38;2;{};{};{}m", want[0], want[1], want[2]);
        // On a light 24-bit background the line's own blue reads: put back.
        let line = "\x1b[38;2;0;0;160ma\x1b[48;2;255;255;255mb\x1b[49mc";
        assert_eq!(
            adjust_sgr_line(line, 50, black),
            format!("\x1b[38;2;0;0;160m{adjusted}a\x1b[48;2;255;255;255m\x1b[38;2;0;0;160mb\x1b[49m{adjusted}c"),
        );
        // A new colour after an adjusted one is the line's to set.
        let line = "\x1b[38;2;0;0;160ma\x1b[31mb";
        assert_eq!(adjust_sgr_line(line, 50, black), format!("\x1b[38;2;0;0;160m{adjusted}a\x1b[31mb"));
    }
}
