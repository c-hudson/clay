// Theme system for Clay MUD client
// Loads theme colors from ~/.clay/theme.dat and provides them to all renderers

use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// The built-in GUI themes: `(name, label)`. The name is the `gui_theme` setting's value
/// and the theme's `[theme:name]` section in theme.dat; the label is what the pickers
/// show.
pub const BUILTIN_THEMES: [(&str, &str); 2] = [("dark", "Dark"), ("light", "Light")];

/// The names the built-in themes of 2026-10 had while the originals were still there
/// ("Dark - New", "Light - New"), and the built-in each is now (user request 2026-12-28:
/// the originals went and these took their names).
const RETIRED_THEMES: [(&str, &str); 2] = [("dark-new", "dark"), ("light-new", "light")];

/// The original dark and light colours (their ANSI palettes are the ones still in use):
/// only to know them in a theme.dat written while they were the built-ins.
const ORIGINAL_DARK: &str = "bg=#131926 bg_deep=#131926 bg_surface=#1c1722 bg_elevated=#1f1f1f bg_hover=#2c2535 \
    fg=#e8e4ec fg_secondary=#a89fb4 fg_muted=#6e6479 fg_dim=#4a4255 accent=#2657ba \
    accent_dim=#004080 highlight=#e8c46a success=#7ecf8b error=#dc2626 error_dim=#5f0000 \
    status_bar.bg=#284b63 menu_bar.bg=#152b3a selection.bg=#004080 link=#8cb4e0 prompt=#d4845a \
    border_subtle=#221c2b border_medium=#2e2738 button.selected_bg=#e8e4ec button.selected_fg=#131926 more_indicator.bg=#5f0000 \
    activity.bg=#f5f0d8";
const ORIGINAL_LIGHT: &str = "bg=#e8e8e8 bg_deep=#e8e8e8 bg_surface=#b3b3b3 bg_elevated=#f0f0f0 bg_hover=#d2d2d2 \
    fg=#1d1d1f fg_secondary=#636366 fg_muted=#8e8e93 fg_dim=#aeaeb2 accent=#b86b3f \
    accent_dim=#a05a32 highlight=#e08600 success=#34c759 error=#ff3b30 error_dim=#5f0000 \
    status_bar.bg=#9b9b9b menu_bar.bg=#dcdcdc selection.bg=#b4c8e6 link=#007aff prompt=#b86b3f \
    border_subtle=#c0c0c0 border_medium=#b0b0b0 button.selected_bg=#1d1d1f button.selected_fg=#e8e8e8 more_indicator.bg=#5f0000 \
    activity.bg=#fcba03";

/// A theme.dat line, above the first section, saying that its `dark` and `light` are the
/// ones of today. A file without it is converted as it is read (`ThemeFile::parse`).
const THEME_FORMAT: &str = "format = 2";

/// A `dark` or `light` section with at least this many colours was written by Clay, which
/// writes every one; a shorter one is somebody's own changes.
const WHOLE_SECTION: usize = 20;

/// The label a picker shows for a theme name (a custom theme shows its own name).
pub fn display_name(name: &str) -> String {
    BUILTIN_THEMES.iter().find(|(n, _)| *n == name).map(|(_, l)| l.to_string()).unwrap_or_else(|| name.to_string())
}

/// What a picker lists, `(name, label)`: the built-ins, and the theme in use when it is
/// another, so that saving the settings doesn't change it.
pub fn picker_themes(current: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = BUILTIN_THEMES.iter().map(|(n, l)| (n.to_string(), l.to_string())).collect();
    if !current.is_empty() && !out.iter().any(|(n, _)| n.eq_ignore_ascii_case(current)) {
        out.push((current.to_string(), current.to_string()));
    }
    out
}

/// A `gui_theme` value as stored and compared: trimmed, the built-in names in lower case
/// (the web client once sent "Dark"/"Light"), empty meaning "dark", and a retired built-in's
/// name (`RETIRED_THEMES`) as the one it became. A custom theme's name
/// is kept exactly, since theme.dat sections are case-sensitive.
pub fn normalize_theme_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "dark".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some((_, now)) = RETIRED_THEMES.iter().find(|(was, _)| *was == lower) {
        return now.to_string();
    }
    if BUILTIN_THEMES.iter().any(|(n, _)| *n == lower) { lower } else { trimmed.to_string() }
}

/// A single RGB color value
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl ThemeColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parse a hex color string like "#RRGGBB" or "RRGGBB"
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('#');
        if s.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    /// Convert to #RRGGBB hex string
    pub fn to_css(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Convert to ratatui Color::Rgb
    pub fn to_ratatui(&self) -> ratatui::style::Color {
        ratatui::style::Color::Rgb(self.r, self.g, self.b)
    }

    /// Convert to (r, g, b) tuple
    pub fn to_tuple(&self) -> (u8, u8, u8) {
        (self.r, self.g, self.b)
    }

    /// This colour as a grey of the same lightness: the bar of a split's pane without the
    /// focus (`/split`, user request 2026-10-30), so its text stays as readable as on the
    /// coloured bar in every theme. The one rule for every interface (app.js
    /// `greyOfSameLightness` is a port).
    pub fn grey_of_same_lightness(&self) -> Self {
        let y = (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32).round().clamp(0.0, 255.0) as u8;
        Self { r: y, g: y, b: y }
    }
}

/// All theme color variables for a single theme
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeColors {
    // Background hierarchy
    pub bg: ThemeColor,
    pub bg_deep: ThemeColor,
    pub bg_surface: ThemeColor,
    pub bg_elevated: ThemeColor,
    pub bg_hover: ThemeColor,

    // Foreground hierarchy
    pub fg: ThemeColor,
    pub fg_secondary: ThemeColor,
    pub fg_muted: ThemeColor,
    pub fg_dim: ThemeColor,

    // Semantic colors
    pub accent: ThemeColor,
    pub accent_dim: ThemeColor,
    pub highlight: ThemeColor,
    pub success: ThemeColor,
    pub error: ThemeColor,
    pub error_dim: ThemeColor,

    // UI elements
    pub status_bar_bg: ThemeColor,
    pub menu_bar_bg: ThemeColor,
    pub selection_bg: ThemeColor,
    pub link: ThemeColor,
    pub prompt: ThemeColor,
    pub border_subtle: ThemeColor,
    pub border_medium: ThemeColor,
    pub button_selected_bg: ThemeColor,
    pub button_selected_fg: ThemeColor,
    pub more_indicator_bg: ThemeColor,
    pub activity_bg: ThemeColor,

    // ANSI palette (16 standard colors)
    pub ansi: [ThemeColor; 16],
}

impl ThemeColors {
    /// The dark theme: one hue family built from the separator bar's #284b63 - the window a
    /// darker step of it, menus and cards lighter steps - with one warm accent (the
    /// prompt's orange). Chosen for its text contrast: muted text is 4.2:1 on the bar.
    pub fn dark_default() -> Self {
        Self {
            // Background hierarchy
            bg: ThemeColor::new(0x0f, 0x1b, 0x26), // #0f1b26
            bg_deep: ThemeColor::new(0x0b, 0x15, 0x20), // #0b1520
            bg_surface: ThemeColor::new(0x17, 0x29, 0x3a), // #17293a
            bg_elevated: ThemeColor::new(0x1e, 0x34, 0x48), // #1e3448
            bg_hover: ThemeColor::new(0x2f, 0x55, 0x70), // #2f5570

            // Foreground hierarchy
            fg: ThemeColor::new(0xee, 0xf3, 0xf7), // #eef3f7
            fg_secondary: ThemeColor::new(0xb8, 0xc9, 0xd6), // #b8c9d6
            fg_muted: ThemeColor::new(0x9a, 0xb3, 0xc6), // #9ab3c6
            fg_dim: ThemeColor::new(0x6f, 0x8a, 0xa0), // #6f8aa0

            // Semantic colors
            accent: ThemeColor::new(0xe8, 0x96, 0x5f), // #e8965f
            accent_dim: ThemeColor::new(0xc9, 0x7a, 0x46), // #c97a46
            highlight: ThemeColor::new(0xf0, 0xc6, 0x74), // #f0c674
            success: ThemeColor::new(0x7e, 0xcf, 0x8b), // #7ecf8b
            error: ThemeColor::new(0xff, 0x7b, 0x7b), // #ff7b7b
            error_dim: ThemeColor::new(0x5f, 0x1f, 0x1f), // #5f1f1f

            // UI elements
            status_bar_bg: ThemeColor::new(0x28, 0x4b, 0x63), // #284b63
            menu_bar_bg: ThemeColor::new(0x1b, 0x34, 0x47), // #1b3447
            selection_bg: ThemeColor::new(0x3a, 0x6a, 0x8e), // #3a6a8e
            link: ThemeColor::new(0x9e, 0xc5, 0xea), // #9ec5ea
            prompt: ThemeColor::new(0xe8, 0x96, 0x5f), // #e8965f
            border_subtle: ThemeColor::new(0x1f, 0x3a, 0x4f), // #1f3a4f
            border_medium: ThemeColor::new(0x3b, 0x65, 0x84), // #3b6584
            button_selected_bg: ThemeColor::new(0xee, 0xf3, 0xf7), // #eef3f7
            button_selected_fg: ThemeColor::new(0x0f, 0x1b, 0x26), // #0f1b26
            more_indicator_bg: ThemeColor::new(0x5f, 0x1f, 0x1f), // #5f1f1f
            activity_bg: ThemeColor::new(0xf5, 0xe6, 0xb8), // #f5e6b8

            // ANSI palette - Xubuntu Dark
            ansi: [
                ThemeColor::new(0, 0, 0),         // 0: black
                ThemeColor::new(170, 0, 0),       // 1: red
                ThemeColor::new(68, 170, 68),     // 2: green
                ThemeColor::new(170, 85, 0),      // 3: yellow
                ThemeColor::new(0, 57, 170),      // 4: blue
                ThemeColor::new(170, 34, 170),    // 5: magenta
                ThemeColor::new(26, 146, 170),    // 6: cyan
                ThemeColor::new(232, 228, 236),   // 7: white (matches fg for dark theme)
                ThemeColor::new(119, 119, 119),   // 8: bright black
                ThemeColor::new(255, 135, 135),   // 9: bright red
                ThemeColor::new(76, 230, 76),     // 10: bright green
                ThemeColor::new(222, 216, 44),    // 11: bright yellow
                ThemeColor::new(41, 95, 204),     // 12: bright blue
                ThemeColor::new(204, 88, 204),    // 13: bright magenta
                ThemeColor::new(76, 204, 230),    // 14: bright cyan
                ThemeColor::new(255, 255, 255),   // 15: bright white
            ],
        }
    }

    /// The light theme: a warm off-white ground, charcoal text, a darker beige bar and a
    /// terracotta accent.
    pub fn light_default() -> Self {
        Self {
            // Background hierarchy
            bg: ThemeColor::new(0xf6, 0xf2, 0xea), // #f6f2ea
            bg_deep: ThemeColor::new(0xf6, 0xf2, 0xea), // #f6f2ea
            bg_surface: ThemeColor::new(0xef, 0xe9, 0xde), // #efe9de
            bg_elevated: ThemeColor::new(0xfb, 0xf8, 0xf2), // #fbf8f2
            bg_hover: ThemeColor::new(0xe8, 0xe0, 0xd2), // #e8e0d2

            // Foreground hierarchy
            fg: ThemeColor::new(0x1f, 0x1b, 0x17), // #1f1b17
            fg_secondary: ThemeColor::new(0x4f, 0x46, 0x3d), // #4f463d
            fg_muted: ThemeColor::new(0x6f, 0x65, 0x5a), // #6f655a
            fg_dim: ThemeColor::new(0x9a, 0x90, 0x86), // #9a9086

            // Semantic colors
            accent: ThemeColor::new(0xb5, 0x55, 0x2b), // #b5552b
            accent_dim: ThemeColor::new(0xa0, 0x4a, 0x24), // #a04a24
            highlight: ThemeColor::new(0xe0, 0xa9, 0x3a), // #e0a93a
            success: ThemeColor::new(0x2e, 0x8b, 0x57), // #2e8b57
            error: ThemeColor::new(0xc6, 0x28, 0x28), // #c62828
            error_dim: ThemeColor::new(0x5f, 0x00, 0x00), // #5f0000

            // UI elements
            status_bar_bg: ThemeColor::new(0xe4, 0xdc, 0xcd), // #e4dccd
            menu_bar_bg: ThemeColor::new(0xdd, 0xd4, 0xc4), // #ddd4c4
            selection_bg: ThemeColor::new(0xcf, 0xe0, 0xf5), // #cfe0f5
            link: ThemeColor::new(0x1a, 0x5f, 0xa8), // #1a5fa8
            prompt: ThemeColor::new(0xa8, 0x4a, 0x22), // #a84a22
            border_subtle: ThemeColor::new(0xdd, 0xd4, 0xc4), // #ddd4c4
            border_medium: ThemeColor::new(0xcd, 0xc3, 0xb2), // #cdc3b2
            button_selected_bg: ThemeColor::new(0x1f, 0x1b, 0x17), // #1f1b17
            button_selected_fg: ThemeColor::new(0xf6, 0xf2, 0xea), // #f6f2ea
            more_indicator_bg: ThemeColor::new(0x5f, 0x00, 0x00), // #5f0000
            activity_bg: ThemeColor::new(0xf1, 0xc8, 0x5c), // #f1c85c

            // ANSI palette - Xubuntu with light theme adjustments
            ansi: [
                ThemeColor::new(0, 0, 0),         // 0: black
                ThemeColor::new(170, 0, 0),       // 1: red
                ThemeColor::new(68, 170, 68),     // 2: green
                ThemeColor::new(128, 64, 0),      // 3: yellow (darker for light bg)
                ThemeColor::new(0, 57, 170),      // 4: blue
                ThemeColor::new(170, 34, 170),    // 5: magenta
                ThemeColor::new(26, 146, 170),    // 6: cyan
                ThemeColor::new(29, 29, 31),      // 7: white (matches fg for light theme)
                ThemeColor::new(119, 119, 119),   // 8: bright black
                ThemeColor::new(255, 135, 135),   // 9: bright red
                ThemeColor::new(76, 230, 76),     // 10: bright green
                ThemeColor::new(167, 163, 33),    // 11: bright yellow (darker for light bg)
                ThemeColor::new(41, 95, 204),     // 12: bright blue
                ThemeColor::new(204, 88, 204),    // 13: bright magenta
                ThemeColor::new(76, 204, 230),    // 14: bright cyan
                ThemeColor::new(40, 40, 40),      // 15: bright white (near black for light bg)
            ],
        }
    }

    /// A built-in theme by name (`BUILTIN_THEMES`), or None for a custom one.
    pub fn builtin(name: &str) -> Option<Self> {
        match name {
            "dark" => Some(Self::dark_default()),
            "light" => Some(Self::light_default()),
            _ => None,
        }
    }

    /// clay_web's page carries the two themes a visitor may switch between on the page
    /// itself (index.html `WEB_FRONT_THEMES`, app.js `applyWebFrontTheme`; user ruling
    /// 2026-11-11: Dark and Light, nothing else, chosen on the page, never in
    /// web.dat): `{"dark":{..},"light":{..}}` in `to_json`'s shape, or `null` on any other
    /// Clay's page.
    pub fn web_front_themes_json() -> String {
        if cfg!(feature = "web-front") {
            format!("{{\"dark\":{},\"light\":{}}}", Self::dark_default().to_json(), Self::light_default().to_json())
        } else {
            "null".to_string()
        }
    }

    /// Whether this is a light theme (a light window background): what used to be decided
    /// by the theme's name being "light", so a custom or new theme gets the right
    /// light-theme treatment (tile mix, the WebView's window theme, `body.theme-light`).
    pub fn is_light(&self) -> bool {
        let lin = |c: u8| {
            let v = c as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(self.bg.r) + 0.7152 * lin(self.bg.g) + 0.0722 * lin(self.bg.b) > 0.4
    }

    /// Every colour under its theme.dat name.
    fn all_vars(&self) -> Vec<(String, ThemeColor)> {
        theme_sections(&format!("[theme:x]\n{}", self.to_theme_file_section())).pop().map(|(_, c)| c).unwrap_or_default()
    }

    /// Set a named color variable from a key-value pair
    fn set_var(&mut self, key: &str, color: ThemeColor) -> bool {
        match key {
            "bg" => self.bg = color,
            "bg_deep" => self.bg_deep = color,
            "bg_surface" => self.bg_surface = color,
            "bg_elevated" => self.bg_elevated = color,
            "bg_hover" => self.bg_hover = color,
            "fg" => self.fg = color,
            "fg_secondary" => self.fg_secondary = color,
            "fg_muted" => self.fg_muted = color,
            "fg_dim" => self.fg_dim = color,
            "accent" => self.accent = color,
            "accent_dim" => self.accent_dim = color,
            "highlight" => self.highlight = color,
            "success" => self.success = color,
            "error" => self.error = color,
            "error_dim" => self.error_dim = color,
            "status_bar.bg" => self.status_bar_bg = color,
            "menu_bar.bg" => self.menu_bar_bg = color,
            "selection.bg" => self.selection_bg = color,
            "link" => self.link = color,
            "prompt" => self.prompt = color,
            "border_subtle" => self.border_subtle = color,
            "border_medium" => self.border_medium = color,
            "button.selected_bg" => self.button_selected_bg = color,
            "button.selected_fg" => self.button_selected_fg = color,
            "more_indicator.bg" => self.more_indicator_bg = color,
            "activity.bg" => self.activity_bg = color,
            _ => {
                // Handle ansi.0 through ansi.15
                if let Some(rest) = key.strip_prefix("ansi.") {
                    if let Ok(idx) = rest.parse::<usize>() {
                        if idx < 16 {
                            self.ansi[idx] = color;
                            return true;
                        }
                    }
                }
                return false;
            }
        }
        true
    }

    // Console-compatible convenience methods (same names as encoding::Theme methods)
    // These allow `let theme = app.theme_colors()` to be a drop-in replacement for
    // `let theme = app.settings.theme` in rendering code.

    pub fn bg(&self) -> ratatui::style::Color { self.bg.to_ratatui() }
    pub fn fg(&self) -> ratatui::style::Color { self.fg.to_ratatui() }
    pub fn fg_dim(&self) -> ratatui::style::Color { self.fg_dim.to_ratatui() }
    pub fn fg_accent(&self) -> ratatui::style::Color { self.accent.to_ratatui() }
    pub fn fg_highlight(&self) -> ratatui::style::Color { self.highlight.to_ratatui() }
    pub fn fg_success(&self) -> ratatui::style::Color { self.success.to_ratatui() }
    pub fn fg_error(&self) -> ratatui::style::Color { self.error.to_ratatui() }
    pub fn popup_border(&self) -> ratatui::style::Color { self.accent.to_ratatui() }
    pub fn popup_bg(&self) -> ratatui::style::Color { self.bg_elevated.to_ratatui() }
    pub fn button_selected_fg(&self) -> ratatui::style::Color { self.button_selected_fg.to_ratatui() }
    pub fn button_selected_bg(&self) -> ratatui::style::Color { self.button_selected_bg.to_ratatui() }
    pub fn selection_bg(&self) -> ratatui::style::Color { self.selection_bg.to_ratatui() }

    /// Generate CSS custom properties for all theme variables
    pub fn to_css_vars(&self) -> String {
        let mut css = String::new();
        css.push_str(&format!("--theme-bg: {};\n", self.bg.to_css()));
        css.push_str(&format!("--theme-bg-deep: {};\n", self.bg_deep.to_css()));
        css.push_str(&format!("--theme-bg-surface: {};\n", self.bg_surface.to_css()));
        css.push_str(&format!("--theme-bg-elevated: {};\n", self.bg_elevated.to_css()));
        css.push_str(&format!("--theme-bg-hover: {};\n", self.bg_hover.to_css()));
        css.push_str(&format!("--theme-fg: {};\n", self.fg.to_css()));
        css.push_str(&format!("--theme-fg-secondary: {};\n", self.fg_secondary.to_css()));
        css.push_str(&format!("--theme-fg-muted: {};\n", self.fg_muted.to_css()));
        css.push_str(&format!("--theme-fg-dim: {};\n", self.fg_dim.to_css()));
        css.push_str(&format!("--theme-accent: {};\n", self.accent.to_css()));
        css.push_str(&format!("--theme-accent-dim: {};\n", self.accent_dim.to_css()));
        css.push_str(&format!("--theme-highlight: {};\n", self.highlight.to_css()));
        css.push_str(&format!("--theme-success: {};\n", self.success.to_css()));
        css.push_str(&format!("--theme-error: {};\n", self.error.to_css()));
        css.push_str(&format!("--theme-error-dim: {};\n", self.error_dim.to_css()));
        css.push_str(&format!("--theme-status-bar-bg: {};\n", self.status_bar_bg.to_css()));
        css.push_str(&format!("--theme-menu-bar-bg: {};\n", self.menu_bar_bg.to_css()));
        css.push_str(&format!("--theme-selection-bg: {};\n", self.selection_bg.to_css()));
        css.push_str(&format!("--theme-link: {};\n", self.link.to_css()));
        css.push_str(&format!("--theme-prompt: {};\n", self.prompt.to_css()));
        css.push_str(&format!("--theme-border-subtle: {};\n", self.border_subtle.to_css()));
        css.push_str(&format!("--theme-border-medium: {};\n", self.border_medium.to_css()));
        css.push_str(&format!("--theme-button-selected-bg: {};\n", self.button_selected_bg.to_css()));
        css.push_str(&format!("--theme-button-selected-fg: {};\n", self.button_selected_fg.to_css()));
        css.push_str(&format!("--theme-more-indicator-bg: {};\n", self.more_indicator_bg.to_css()));
        css.push_str(&format!("--theme-activity-bg: {};\n", self.activity_bg.to_css()));
        for i in 0..16 {
            css.push_str(&format!("--theme-ansi-{}: {};\n", i, self.ansi[i].to_css()));
        }
        css
    }

    /// Generate the theme file content for this theme with comments
    pub fn to_theme_file_section(&self) -> String {
        let mut s = String::new();

        s.push_str("# Background hierarchy\n");
        s.push_str(&format!("bg = {}\n", self.bg.to_css()));
        s.push_str(&format!("bg_deep = {}\n", self.bg_deep.to_css()));
        s.push_str(&format!("bg_surface = {}\n", self.bg_surface.to_css()));
        s.push_str(&format!("bg_elevated = {}\n", self.bg_elevated.to_css()));
        s.push_str(&format!("bg_hover = {}\n", self.bg_hover.to_css()));
        s.push_str("\n# Foreground hierarchy\n");
        s.push_str(&format!("fg = {}\n", self.fg.to_css()));
        s.push_str(&format!("fg_secondary = {}\n", self.fg_secondary.to_css()));
        s.push_str(&format!("fg_muted = {}\n", self.fg_muted.to_css()));
        s.push_str(&format!("fg_dim = {}\n", self.fg_dim.to_css()));
        s.push_str("\n# Semantic colors\n");
        s.push_str(&format!("accent = {}\n", self.accent.to_css()));
        s.push_str(&format!("accent_dim = {}\n", self.accent_dim.to_css()));
        s.push_str(&format!("highlight = {}\n", self.highlight.to_css()));
        s.push_str(&format!("success = {}\n", self.success.to_css()));
        s.push_str(&format!("error = {}\n", self.error.to_css()));
        s.push_str(&format!("error_dim = {}\n", self.error_dim.to_css()));
        s.push_str("\n# UI elements\n");
        s.push_str(&format!("status_bar.bg = {}\n", self.status_bar_bg.to_css()));
        s.push_str(&format!("menu_bar.bg = {}\n", self.menu_bar_bg.to_css()));
        s.push_str(&format!("selection.bg = {}\n", self.selection_bg.to_css()));
        s.push_str(&format!("link = {}\n", self.link.to_css()));
        s.push_str(&format!("prompt = {}\n", self.prompt.to_css()));
        s.push_str(&format!("border_subtle = {}\n", self.border_subtle.to_css()));
        s.push_str(&format!("border_medium = {}\n", self.border_medium.to_css()));
        s.push_str(&format!("button.selected_bg = {}\n", self.button_selected_bg.to_css()));
        s.push_str(&format!("button.selected_fg = {}\n", self.button_selected_fg.to_css()));
        s.push_str(&format!("more_indicator.bg = {}\n", self.more_indicator_bg.to_css()));
        s.push_str(&format!("activity.bg = {}\n", self.activity_bg.to_css()));
        s.push_str("\n# ANSI palette (16 standard colors)\n");
        let ansi_names = [
            "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
            "bright black", "bright red", "bright green", "bright yellow",
            "bright blue", "bright magenta", "bright cyan", "bright white",
        ];
        for (i, name) in ansi_names.iter().enumerate() {
            s.push_str(&format!("ansi.{} = {}  # {}\n", i, self.ansi[i].to_css(), name));
        }
        s
    }

    /// Serialize to JSON string (for WebSocket transport)
    pub fn to_json(&self) -> String {
        let mut map = serde_json::Map::new();
        let mut add = |key: &str, c: &ThemeColor| {
            map.insert(key.to_string(), serde_json::Value::String(c.to_css()));
        };
        add("bg", &self.bg);
        add("bg_deep", &self.bg_deep);
        add("bg_surface", &self.bg_surface);
        add("bg_elevated", &self.bg_elevated);
        add("bg_hover", &self.bg_hover);
        add("fg", &self.fg);
        add("fg_secondary", &self.fg_secondary);
        add("fg_muted", &self.fg_muted);
        add("fg_dim", &self.fg_dim);
        add("accent", &self.accent);
        add("accent_dim", &self.accent_dim);
        add("highlight", &self.highlight);
        add("success", &self.success);
        add("error", &self.error);
        add("error_dim", &self.error_dim);
        add("status_bar.bg", &self.status_bar_bg);
        add("menu_bar.bg", &self.menu_bar_bg);
        add("selection.bg", &self.selection_bg);
        add("link", &self.link);
        add("prompt", &self.prompt);
        add("border_subtle", &self.border_subtle);
        add("border_medium", &self.border_medium);
        add("button.selected_bg", &self.button_selected_bg);
        add("button.selected_fg", &self.button_selected_fg);
        add("more_indicator.bg", &self.more_indicator_bg);
        add("activity.bg", &self.activity_bg);
        for i in 0..16 {
            add(&format!("ansi.{}", i), &self.ansi[i]);
        }
        serde_json::Value::Object(map).to_string()
    }

    /// Deserialize from JSON string, starting from defaults
    pub fn from_json(json: &str, base: &ThemeColors) -> Self {
        let mut theme = base.clone();
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(json) {
            for (key, value) in &map {
                if let Some(hex) = value.as_str() {
                    if let Some(color) = ThemeColor::from_hex(hex) {
                        theme.set_var(key, color);
                    }
                }
            }
        }
        theme
    }
}

/// A theme.dat's sections as written, in their order; a name written twice is one section.
type Sections = Vec<(String, Vec<(String, ThemeColor)>)>;

fn theme_sections(content: &str) -> Sections {
    let mut out: Sections = Vec::new();
    let mut current: Option<usize> = None;
    for line in content.lines().map(str::trim) {
        // Skip empty lines and comments
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            // Another grammar's section (clay_web's web.dat holds [global] and [world:]
            // beside its themes): what follows is not a theme's colours.
            current = inner.strip_prefix("theme:").map(|name| {
                let name = name.trim();
                out.iter().position(|(n, _)| n == name).unwrap_or_else(|| {
                    out.push((name.to_string(), Vec::new()));
                    out.len() - 1
                })
            });
            continue;
        }
        let (Some(at), Some((key, value))) = (current, line.split_once('=')) else { continue };
        let value = value.trim();
        // Strip inline comments: find second # (first # is hex prefix)
        let value = match value.strip_prefix('#').and_then(|rest| rest.find('#')) {
            Some(pos) => value[..1 + pos].trim(),
            None => value,
        };
        if let Some(color) = ThemeColor::from_hex(value) {
            out[at].1.push((key.trim().to_string(), color));
        }
    }
    out
}

/// One of the original built-ins, from its colours above.
fn original(colors: &str, mut base: ThemeColors) -> ThemeColors {
    for (key, color) in colors.split_whitespace().filter_map(|c| c.split_once('=')) {
        if let Some(color) = ThemeColor::from_hex(color) {
            base.set_var(key, color);
        }
    }
    base
}

/// An old theme.dat's sections as today's: `dark-new` and `light-new`, with whatever the
/// user changed in them, become `dark` and `light`, and the originals go. An original the
/// user had changed isn't thrown away: it stays as a theme of their own, `dark-old` or
/// `light-old`. In a file with no `dark-new` a whole `dark` section is Clay's own writing
/// and goes the same way; a few lines are the user's changes and are kept as changes.
fn convert_sections(sections: &mut Sections) {
    for (retired, name) in RETIRED_THEMES {
        let was = if name == "dark" { original(ORIGINAL_DARK, ThemeColors::dark_default()) } else { original(ORIGINAL_LIGHT, ThemeColors::light_default()) };
        let new = sections.iter().position(|(n, _)| n == retired).map(|i| sections.remove(i).1);
        if let Some(i) = sections.iter().position(|(n, _)| n == name) {
            if new.is_some() || sections[i].1.len() >= WHOLE_SECTION {
                let mut kept = was.clone();
                for (key, color) in sections.remove(i).1 {
                    kept.set_var(&key, color);
                }
                if kept != was {
                    let free = (1..).map(|n| if n == 1 { format!("{name}-old") } else { format!("{name}-old-{n}") });
                    let aside = free.into_iter().find(|n| !sections.iter().any(|(s, _)| s == n)).unwrap_or_default();
                    sections.push((aside, kept.all_vars()));
                }
            }
        }
        if let Some(colors) = new {
            sections.push((name.to_string(), colors));
        }
    }
}

/// Container for all themes loaded from the theme file
#[derive(Clone, Debug)]
pub struct ThemeFile {
    pub themes: HashMap<String, ThemeColors>,
}

impl ThemeFile {
    /// Create a new ThemeFile with just the built-in themes (`BUILTIN_THEMES`)
    pub fn with_defaults() -> Self {
        let themes = BUILTIN_THEMES.iter().filter_map(|(name, _)| ThemeColors::builtin(name).map(|c| (name.to_string(), c))).collect();
        Self { themes }
    }

    /// Load themes from a file path, merging with defaults.
    /// Missing variables fall back to the built-in defaults.
    /// Returns with_defaults() if the file doesn't exist or can't be parsed.
    pub fn load(path: &Path) -> Self {
        let content = match fs::read_to_string(path) {
            Ok(c) => c,
            Err(_) => return Self::with_defaults(),
        };
        Self::parse(&content)
    }

    /// Whether theme.dat text is from before `dark` and `light` were the themes they are
    /// now, so that `parse` converts it.
    pub fn is_old_format(content: &str) -> bool {
        !content.lines().map(str::trim).take_while(|l| !l.starts_with('[')).any(|l| {
            l.split_once('=').is_some_and(|(k, v)| k.trim() == "format" && v.trim() == "2")
        })
    }

    /// Parse theme file content
    pub fn parse(content: &str) -> Self {
        let old = Self::is_old_format(content);
        let mut sections = theme_sections(content);
        if old {
            convert_sections(&mut sections);
        }
        let mut file = Self::with_defaults();
        for (name, colors) in sections {
            // A section starts from its theme's built-in colours (an unknown name from
            // dark's - in an old file the dark of its time), so one listing only a few
            // keys reads as that theme with those keys changed.
            let theme = file.themes.entry(name).or_insert_with(|| if old { original(ORIGINAL_DARK, ThemeColors::dark_default()) } else { ThemeColors::dark_default() });
            for (key, color) in colors {
                theme.set_var(&key, color);
            }
        }
        file
    }

    /// Merges another theme file's content into `self`: every theme name it defines is
    /// inserted or overwritten wholesale (including "dark"/"light", if the remote
    /// customized them); theme names only `self` has — a local-only custom theme the
    /// remote export never mentions — are left untouched. Used by `/import`'s
    /// `merge_theme_dat` (persistence.rs; plan `i-d-like-to-make-snuggly-rain.md`).
    pub fn merge_remote(&mut self, remote_theme_dat: &str) {
        let remote = Self::parse(remote_theme_dat);
        for (name, colors) in remote.themes {
            self.themes.insert(name, colors);
        }
    }

    /// Get a theme by name, falling back to dark default
    pub fn get(&self, name: &str) -> &ThemeColors {
        self.themes.get(name).unwrap_or_else(|| {
            self.themes.get("dark").expect("dark theme must exist")
        })
    }

    /// Serialize all themes as JSON: {"dark": {...}, "light": {...}, ...}
    pub fn to_json_all(&self) -> String {
        let mut map = serde_json::Map::new();
        for (name, colors) in &self.themes {
            if let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(&colors.to_json()) {
                map.insert(name.clone(), serde_json::Value::Object(obj));
            }
        }
        serde_json::Value::Object(map).to_string()
    }

    /// Generate complete .ini file content from current state
    pub fn generate_file_content(&self) -> String {
        let mut s = String::new();
        s.push_str("# Clay Theme Configuration\n");
        s.push_str("# Colors are #RRGGBB hex values. Lines starting with # are comments.\n");
        s.push_str("# Edit colors and restart Clay (or /reload) to apply changes.\n");
        s.push_str("# Delete this file to regenerate defaults.\n");
        s.push_str(&format!("{THEME_FORMAT}\n"));

        let mut names: Vec<&String> = self.themes.keys().collect();
        names.sort();
        for name in names {
            s.push_str(&format!("\n[theme:{}]\n", name));
            s.push_str(&self.themes[name].to_theme_file_section());
        }
        s
    }

    /// Add or update a theme
    pub fn set_theme(&mut self, name: &str, colors: ThemeColors) {
        self.themes.insert(name.to_string(), colors);
    }

    /// Remove a theme (refuses if it's the last one). Returns true if removed.
    pub fn remove_theme(&mut self, name: &str) -> bool {
        if self.themes.len() <= 1 {
            return false;
        }
        self.themes.remove(name).is_some()
    }

    /// Generate a complete default theme file with comments
    pub fn generate_default_file() -> String {
        let mut s = String::new();
        s.push_str("# Clay Theme Configuration\n");
        s.push_str("# Colors are #RRGGBB hex values. Lines starting with # are comments.\n");
        s.push_str("# Edit colors and restart Clay (or /reload) to apply changes.\n");
        s.push_str("# Delete this file to regenerate defaults.\n");
        s.push_str(&format!("{THEME_FORMAT}\n"));
        for (name, _) in BUILTIN_THEMES {
            if let Some(colors) = ThemeColors::builtin(name) {
                s.push_str(&format!("\n[theme:{name}]\n"));
                s.push_str(&colors.to_theme_file_section());
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_themes_exist_and_load_by_name() {
        let file = ThemeFile::with_defaults();
        for (name, label) in BUILTIN_THEMES {
            assert_eq!(ThemeColors::builtin(name).as_ref(), file.themes.get(name), "{name}");
            assert_eq!(display_name(name), label);
        }
        assert_eq!(file.themes.len(), 2);
        assert!(ThemeColors::builtin("dark-new").is_none() && ThemeColors::builtin("midnight").is_none());
        assert_eq!(display_name("midnight"), "midnight", "a custom theme shows its own name");
    }

    #[test]
    fn a_picker_keeps_the_theme_in_use() {
        let listed = |current: &str| picker_themes(current).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(listed("Light"), ["dark", "light"]);
        assert_eq!(listed(""), ["dark", "light"]);
        assert_eq!(listed("dark-old"), ["dark", "light", "dark-old"]);
    }

    #[test]
    fn light_is_decided_by_the_background_not_the_name() {
        assert!(!ThemeColors::dark_default().is_light());
        assert!(ThemeColors::light_default().is_light());
    }

    #[test]
    fn theme_names_normalize_as_the_settings_store_them() {
        assert_eq!(normalize_theme_name("Light"), "light", "the web client once sent capitalised names");
        assert_eq!(normalize_theme_name(" Dark-New "), "dark", "the newer looks took the originals' names");
        assert_eq!(normalize_theme_name("light-new"), "light");
        assert_eq!(normalize_theme_name(""), "dark");
        assert_eq!(normalize_theme_name("MyTheme"), "MyTheme", "a custom name keeps its case");
    }

    /// theme.dat as Clay wrote it while there were four built-ins.
    fn old_file(change: impl Fn(&str, &mut ThemeColors)) -> String {
        let (dark, light) = (ThemeColors::dark_default(), ThemeColors::light_default());
        let themes = [("dark", original(ORIGINAL_DARK, dark.clone())), ("dark-new", dark), ("light", original(ORIGINAL_LIGHT, light.clone())), ("light-new", light)];
        themes.into_iter().map(|(name, mut t)| {
            change(name, &mut t);
            format!("[theme:{name}]\n{}\n", t.to_theme_file_section())
        }).collect()
    }

    fn names(f: &ThemeFile) -> Vec<&str> {
        let mut n: Vec<&str> = f.themes.keys().map(|k| k.as_str()).collect();
        n.sort();
        n
    }

    /// User request 2026-12-28: the original Dark and Light go, and the newer two take
    /// their place, in the files that already hold the originals' colours too.
    #[test]
    fn an_old_theme_dat_gets_the_new_dark_and_light() {
        let file = ThemeFile::parse(&old_file(|_, _| {}));
        assert_eq!(names(&file), ["dark", "light"]);
        assert_eq!(file.get("dark"), &ThemeColors::dark_default());
        assert_eq!(file.get("light"), &ThemeColors::light_default());
        assert_eq!(original(ORIGINAL_DARK, ThemeColors::dark_default()).bg, ThemeColor::new(0x13, 0x19, 0x26));
        assert_eq!(original(ORIGINAL_LIGHT, ThemeColors::light_default()).bg, ThemeColor::new(232, 232, 232));

        // From before there were newer ones: the whole sections are Clay's own writing.
        let only_originals: String = old_file(|_, _| {}).split("[theme:").filter(|s| s.starts_with("dark]") || s.starts_with("light]")).map(|s| format!("[theme:{s}")).collect();
        let file = ThemeFile::parse(&only_originals);
        assert_eq!((names(&file), file.get("dark"), file.get("light")), (vec!["dark", "light"], &ThemeColors::dark_default(), &ThemeColors::light_default()));
        // A few lines are the user's own changes, and stay changes.
        let file = ThemeFile::parse("[theme:dark]\nbg = #000000\n");
        assert_eq!((names(&file), file.get("dark").bg, file.get("dark").fg), (vec!["dark", "light"], ThemeColor::new(0, 0, 0), ThemeColors::dark_default().fg));
    }

    #[test]
    fn what_the_user_changed_in_a_theme_survives_the_conversion() {
        let red = ThemeColor::new(255, 0, 0);
        let text = old_file(|name, t| if name == "dark-new" || name == "light" { t.accent = red })
            + "[theme:dark-old]\nbg = #010203\n[theme:mine]\nbg = #040506\n";
        let file = ThemeFile::parse(&text);
        assert_eq!(names(&file), ["dark", "dark-old", "light", "light-old", "mine"]);
        assert_eq!((file.get("dark").accent, file.get("dark").bg), (red, ThemeColors::dark_default().bg), "a changed Dark - New is Dark");
        assert_eq!((file.get("light-old").accent, file.get("light-old").bg), (red, ThemeColor::new(232, 232, 232)), "a changed original is kept aside");
        assert_eq!(file.get("light"), &ThemeColors::light_default());
        assert_eq!((file.get("mine").bg, file.get("mine").fg), (ThemeColor::new(4, 5, 6), ThemeColor::new(0xe8, 0xe4, 0xec)), "a custom theme's missing colours are still the dark's of its time");
        // Both at once, with the name taken.
        let file = ThemeFile::parse(&(old_file(|name, t| if name == "dark" { t.accent = red }) + "[theme:dark-old]\nbg = #010203\n"));
        assert_eq!((file.get("dark-old").bg, file.get("dark-old-2").accent), (ThemeColor::new(1, 2, 3), red));
    }

    /// Converted once: what Clay writes says so, and is then read as it stands, even where
    /// the user picked one of the original colours again.
    #[test]
    fn a_written_theme_dat_is_not_converted_again() {
        let mut file = ThemeFile::parse(&old_file(|_, _| {}));
        file.set_theme("dark", original(ORIGINAL_DARK, ThemeColors::dark_default()));
        file.set_theme("dark-new", ThemeColors::light_default());
        for text in [file.generate_file_content(), ThemeFile::generate_default_file()] {
            assert!(!ThemeFile::is_old_format(&text));
        }
        let again = ThemeFile::parse(&file.generate_file_content());
        assert_eq!(names(&again), ["dark", "dark-new", "light"]);
        assert_eq!(again.get("dark"), file.get("dark"));
        assert!(ThemeFile::is_old_format(&old_file(|_, _| {})) && ThemeFile::is_old_format("[theme:x]\nformat = 2\n"));
    }

    #[test]
    fn test_theme_color_from_hex() {
        assert_eq!(ThemeColor::from_hex("#ff0000"), Some(ThemeColor::new(255, 0, 0)));
        assert_eq!(ThemeColor::from_hex("00ff00"), Some(ThemeColor::new(0, 255, 0)));
        assert_eq!(ThemeColor::from_hex("#131926"), Some(ThemeColor::new(19, 25, 38)));
        assert_eq!(ThemeColor::from_hex("invalid"), None);
        assert_eq!(ThemeColor::from_hex("#fff"), None); // too short
        assert_eq!(ThemeColor::from_hex(""), None);
    }

    #[test]
    fn test_theme_color_to_css() {
        assert_eq!(ThemeColor::new(19, 25, 38).to_css(), "#131926");
        assert_eq!(ThemeColor::new(255, 0, 0).to_css(), "#ff0000");
        assert_eq!(ThemeColor::new(0, 0, 0).to_css(), "#000000");
    }

    #[test]
    fn test_theme_color_to_ratatui() {
        let c = ThemeColor::new(19, 25, 38);
        assert_eq!(c.to_ratatui(), ratatui::style::Color::Rgb(19, 25, 38));
    }

    #[test]
    fn test_dark_defaults_exist() {
        let dark = ThemeColors::dark_default();
        assert_eq!(dark.bg, ThemeColor::new(0x0f, 0x1b, 0x26));
        assert_eq!(dark.fg, ThemeColor::new(0xee, 0xf3, 0xf7));
        assert_eq!(dark.accent, ThemeColor::new(0xe8, 0x96, 0x5f));
        assert_eq!(dark.ansi[0], ThemeColor::new(0, 0, 0));
        assert_eq!(dark.ansi[15], ThemeColor::new(255, 255, 255));
    }

    #[test]
    fn test_light_defaults_exist() {
        let light = ThemeColors::light_default();
        assert_eq!(light.bg, ThemeColor::new(0xf6, 0xf2, 0xea));
        assert_eq!(light.fg, ThemeColor::new(0x1f, 0x1b, 0x17));
        assert_eq!(light.ansi[3], ThemeColor::new(128, 64, 0)); // darker yellow
        assert_eq!(light.ansi[15], ThemeColor::new(40, 40, 40)); // near black
    }

    #[test]
    fn test_parse_theme_file() {
        let content = r#"
# Test theme file
[theme:dark]
bg = #ff0000
fg = #00ff00

[theme:light]
bg = #0000ff

[theme:custom]
bg = #112233
accent = #aabbcc
ansi.0 = #111111
ansi.15 = #eeeeee
"#;
        let file = ThemeFile::parse(content);

        // Dark theme should have overridden bg and fg
        let dark = file.get("dark");
        assert_eq!(dark.bg, ThemeColor::new(255, 0, 0));
        assert_eq!(dark.fg, ThemeColor::new(0, 255, 0));
        // accent should still be default since not overridden
        assert_eq!(dark.accent, ThemeColors::dark_default().accent);

        // Light theme should have overridden bg
        let light = file.get("light");
        assert_eq!(light.bg, ThemeColor::new(0, 0, 255));
        // fg should still be light default
        assert_eq!(light.fg, ThemeColors::light_default().fg);

        // Custom theme should exist, starting from dark defaults
        let custom = file.get("custom");
        assert_eq!(custom.bg, ThemeColor::new(0x11, 0x22, 0x33));
        assert_eq!(custom.accent, ThemeColor::new(0xaa, 0xbb, 0xcc));
        assert_eq!(custom.ansi[0], ThemeColor::new(0x11, 0x11, 0x11));
        assert_eq!(custom.ansi[15], ThemeColor::new(0xee, 0xee, 0xee));
        // Non-overridden ansi colors should be dark defaults
        assert_eq!(custom.ansi[1], ThemeColor::new(170, 0, 0));
    }

    #[test]
    fn test_parse_with_inline_comments() {
        let content = "[theme:dark]\nbg = #aabbcc  # main background\n";
        let file = ThemeFile::parse(content);
        let dark = file.get("dark");
        assert_eq!(dark.bg, ThemeColor::new(0xaa, 0xbb, 0xcc));
    }

    #[test]
    fn test_parse_empty_file() {
        let file = ThemeFile::parse("");
        // Should still have defaults
        let dark = file.get("dark");
        assert_eq!(dark.bg, ThemeColors::dark_default().bg);
    }

    #[test]
    fn test_parse_invalid_colors_ignored() {
        let content = "[theme:dark]\nbg = not_a_color\nfg = #00ff00\n";
        let file = ThemeFile::parse(content);
        let dark = file.get("dark");
        // bg should be default (invalid color ignored)
        assert_eq!(dark.bg, ThemeColors::dark_default().bg);
        // fg should be overridden
        assert_eq!(dark.fg, ThemeColor::new(0, 255, 0));
    }

    #[test]
    fn test_get_nonexistent_theme_falls_back() {
        let file = ThemeFile::with_defaults();
        let theme = file.get("nonexistent");
        // Should fall back to dark
        assert_eq!(theme.bg, ThemeColors::dark_default().bg);
    }

    #[test]
    fn test_set_var_dotted_keys() {
        let mut theme = ThemeColors::dark_default();
        assert!(theme.set_var("status_bar.bg", ThemeColor::new(1, 2, 3)));
        assert_eq!(theme.status_bar_bg, ThemeColor::new(1, 2, 3));
        assert!(theme.set_var("selection.bg", ThemeColor::new(4, 5, 6)));
        assert_eq!(theme.selection_bg, ThemeColor::new(4, 5, 6));
        assert!(theme.set_var("button.selected_bg", ThemeColor::new(7, 8, 9)));
        assert_eq!(theme.button_selected_bg, ThemeColor::new(7, 8, 9));
        assert!(theme.set_var("ansi.5", ThemeColor::new(10, 11, 12)));
        assert_eq!(theme.ansi[5], ThemeColor::new(10, 11, 12));
        // Invalid keys
        assert!(!theme.set_var("ansi.16", ThemeColor::new(0, 0, 0)));
        assert!(!theme.set_var("nonexistent", ThemeColor::new(0, 0, 0)));
    }

    #[test]
    fn test_generate_default_file() {
        let content = ThemeFile::generate_default_file();
        assert!(content.contains("[theme:dark]"));
        assert!(content.contains("[theme:light]"));
        assert!(content.contains("bg = #0f1b26"));
        assert!(content.contains("ansi.0 = #000000"));
        // Should be re-parseable
        let file = ThemeFile::parse(&content);
        let dark = file.get("dark");
        assert_eq!(dark.bg, ThemeColors::dark_default().bg);
    }

    #[test]
    fn test_to_css_vars() {
        let theme = ThemeColors::dark_default();
        let css = theme.to_css_vars();
        assert!(css.contains("--theme-bg: #0f1b26;"));
        assert!(css.contains("--theme-fg: #eef3f7;"));
        assert!(css.contains("--theme-ansi-0: #000000;"));
        assert!(css.contains("--theme-ansi-15: #ffffff;"));
    }

    #[test]
    fn test_roundtrip_theme_file() {
        let original = ThemeColors::dark_default();
        let content = format!("[theme:test]\n{}", original.to_theme_file_section());
        let file = ThemeFile::parse(&content);
        let parsed = file.get("test");

        assert_eq!(parsed.bg, original.bg);
        assert_eq!(parsed.fg, original.fg);
        assert_eq!(parsed.accent, original.accent);
        assert_eq!(parsed.error, original.error);
        assert_eq!(parsed.ansi[0], original.ansi[0]);
        assert_eq!(parsed.ansi[15], original.ansi[15]);
        assert_eq!(parsed.status_bar_bg, original.status_bar_bg);
        assert_eq!(parsed.button_selected_bg, original.button_selected_bg);
    }

    /// clay_web's web.dat holds [global] and [world:] sections beside its themes: a header
    /// of another grammar ends the theme section, so its keys are never read as colours.
    #[test]
    fn another_grammars_section_ends_a_theme_section() {
        let f = ThemeFile::parse("format = 2\n[theme:custom]\nbg=#101418\n[world:Gate]\nbg=#ffffff\naccent=#ff0000\n");
        let custom = f.get("custom");
        assert_eq!(custom.bg, ThemeColor::from_hex("#101418").unwrap());
        assert_eq!(custom.accent, ThemeColors::builtin("dark").unwrap().accent, "keys after [world:] are not colours");
    }

    /// The Theme Editor's page and the Android app's first screen carry these colours too.
    #[test]
    fn the_page_and_the_app_carry_the_same_colours() {
        let page = include_str!("web/theme-editor.html");
        for (function, theme) in [("darkDefaults", ThemeColors::dark_default()), ("lightDefaults", ThemeColors::light_default())] {
            let body = &page[page.find(&format!("function {function}()")).unwrap()..];
            let body = &body[..body.find("\n}").unwrap()];
            for (key, color) in theme.all_vars() {
                let hex = color.to_css();
                assert!(body.contains(&format!(" {key}: '{hex}'")) || body.contains(&format!("'{key}': '{hex}'")), "{function}: {key} {hex}");
            }
            assert_eq!(theme.all_vars().len(), 42);
        }
        let app = include_str!("../android/app/src/main/java/com/clay/mudclient/MainActivity.java");
        for (key, color) in ThemeColors::dark_default().all_vars() {
            let var = format!("--theme-{}: {};", key.replace(['_', '.'], "-"), color.to_css());
            assert!(app.contains(&var), "MainActivity.java: {var}");
        }
    }
}
