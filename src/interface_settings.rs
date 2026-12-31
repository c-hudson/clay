//! Choices shown the same way in every interface's General settings (user requests
//! 2026-12-03/04): the one Screen Reader dropdown, the one Archiver dropdown, and the
//! " [All]" mark a Ctrl+click puts on a per-interface setting so its Save sets it for every
//! interface.

/// The Screen Reader dropdown: this interface's own Screen Reader mode ("Enable Locally",
/// `Settings::screen_reader` / `screen_reader_profiles`) and the one Clay-wide MTTS flag
/// that tells the games ("Broadcast to MUD", `Settings::announce_screen_reader`), as one
/// choice. Choosing Broadcast in any interface sets the flag for all; every dropdown shows
/// it. Stored and sent as the two values they always were, so an older peer is unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenReaderChoice {
    Local,
    Mud,
    Both,
    #[default]
    Off,
}

impl ScreenReaderChoice {
    /// In the order the user listed them.
    pub const OPTIONS: [(&'static str, &'static str); 4] =
        [("local", "Enable Locally"), ("mud", "Broadcast to MUD"), ("both", "Both"), ("off", "Off")];

    pub fn of(local: bool, mud: bool) -> Self {
        match (local, mud) {
            (true, true) => ScreenReaderChoice::Both,
            (true, false) => ScreenReaderChoice::Local,
            (false, true) => ScreenReaderChoice::Mud,
            (false, false) => ScreenReaderChoice::Off,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ScreenReaderChoice::Local => "local",
            ScreenReaderChoice::Mud => "mud",
            ScreenReaderChoice::Both => "both",
            ScreenReaderChoice::Off => "off",
        }
    }

    pub fn from_name(s: &str) -> Self {
        Self::OPTIONS.iter().position(|(v, _)| s.trim().eq_ignore_ascii_case(v))
            .map_or(ScreenReaderChoice::Off, |i| [ScreenReaderChoice::Local, ScreenReaderChoice::Mud, ScreenReaderChoice::Both, ScreenReaderChoice::Off][i])
    }

    /// This interface's own mode.
    pub fn local(self) -> bool {
        matches!(self, ScreenReaderChoice::Local | ScreenReaderChoice::Both)
    }

    /// The games are told (MTTS).
    pub fn mud(self) -> bool {
        matches!(self, ScreenReaderChoice::Mud | ScreenReaderChoice::Both)
    }
}

/// Partial Magnify, the Android app's (app.js `partialMagnifyWalk`; `.claude/rules/
/// output-grid.md`): a switch at first (user request 2026-12-18), a choice since (user
/// request 2026-12-19: "a pop up menu. The options should be On, Off, Landscape Only,
/// Portrait Only ... only using the option when in Portrait (or landscape)"). Kept and sent
/// by name. An app from before the choice reads and sends the switch
/// (`GlobalSettingsMsg.partial_magnify`, [`PartialMagnify::any`] /
/// [`PartialMagnify::from_switch`]), and settings.dat from before it holds `true`/`false`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PartialMagnify {
    On,
    #[default]
    Off,
    Landscape,
    Portrait,
}

impl PartialMagnify {
    /// In the order the user listed them.
    pub const OPTIONS: [(&'static str, &'static str); 4] =
        [("on", "On"), ("off", "Off"), ("landscape", "Landscape Only"), ("portrait", "Portrait Only")];

    pub fn name(self) -> &'static str {
        match self {
            PartialMagnify::On => "on",
            PartialMagnify::Off => "off",
            PartialMagnify::Landscape => "landscape",
            PartialMagnify::Portrait => "portrait",
        }
    }

    /// A name, or the switch's `true`/`false` (settings.dat and the reload state from
    /// before the choice); anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("true") {
            return Some(PartialMagnify::On);
        }
        if s.eq_ignore_ascii_case("false") {
            return Some(PartialMagnify::Off);
        }
        Self::OPTIONS.iter().position(|(v, _)| s.eq_ignore_ascii_case(v))
            .map(|i| [PartialMagnify::On, PartialMagnify::Off, PartialMagnify::Landscape, PartialMagnify::Portrait][i])
    }

    /// The switch an app from before the choice reads: on in some orientation.
    pub fn any(self) -> bool {
        self != PartialMagnify::Off
    }

    /// An app from before the choice saving its switch: off is Off, and on keeps a choice
    /// that is already on in some orientation (that app sends its switch back with every
    /// Save, so taking `true` as On would undo Landscape Only).
    pub fn from_switch(self, on: bool) -> Self {
        match (on, self) {
            (false, _) => PartialMagnify::Off,
            (true, PartialMagnify::Off) => PartialMagnify::On,
            (true, kept) => kept,
        }
    }
}

/// Archiver (user request 2026-12-04): "Archive Input/Output" (`Settings::
/// scrollback_enabled`, the archive in scrollback.db) and "Log Input" (`Settings::
/// log_input_enabled`, typed lines also written to the per-world log) as one choice. Stored
/// and sent as the two values they always were, so an older peer is unchanged. Off leaves
/// Log Input as it was, as switching the archive off always did (Log Input was then only
/// hidden): `/log -i` sets it on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArchiveChoice {
    #[default]
    Off,
    Output,
    OutputAndInput,
}

impl ArchiveChoice {
    /// In the order the user listed them.
    pub const OPTIONS: [(&'static str, &'static str); 3] =
        [("off", "Off"), ("output", "World Output"), ("output_input", "World Output and Input")];

    pub fn of(archive: bool, log_input: bool) -> Self {
        match (archive, log_input) {
            (false, _) => ArchiveChoice::Off,
            (true, false) => ArchiveChoice::Output,
            (true, true) => ArchiveChoice::OutputAndInput,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ArchiveChoice::Off => "off",
            ArchiveChoice::Output => "output",
            ArchiveChoice::OutputAndInput => "output_input",
        }
    }

    pub fn from_name(s: &str) -> Self {
        Self::OPTIONS.iter().position(|(v, _)| s.trim().eq_ignore_ascii_case(v))
            .map_or(ArchiveChoice::Off, |i| [ArchiveChoice::Off, ArchiveChoice::Output, ArchiveChoice::OutputAndInput][i])
    }

    /// The two settings this choice sets, `(scrollback_enabled, log_input_enabled)`, given
    /// Log Input's value now (which Off keeps).
    pub fn settings(self, log_input_now: bool) -> (bool, bool) {
        match self {
            ArchiveChoice::Off => (false, log_input_now),
            ArchiveChoice::Output => (true, false),
            ArchiveChoice::OutputAndInput => (true, true),
        }
    }
}

/// Show Clock (user request 2026-12-08: "a Show clock pulldown that should default to off
/// in the general settings ... On, Off, and Custom. The Custom will allow the user to enter
/// in the clock format in 'date' format via a pop up text window"): whether the status
/// bar shows a clock, in every interface, and how it reads. One setting for the instance
/// (`Settings::show_clock`), kept and sent by name: `off`, `on` or `custom:<format>`.
/// On is Clay's own 12-hour clock, or TF's %clock_format once a script sets one; Custom
/// is the user's own `date` (strftime) format, checked by [`clock_format_problem`] before
/// any interface's OK takes it, and again by the server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ShowClock {
    #[default]
    Off,
    On,
    Custom(String),
}

impl ShowClock {
    /// In the order the user listed them, Off first as the default. The pickers show the
    /// Custom entry carrying its format (`options`).
    pub const OPTIONS: [(&'static str, &'static str); 3] = [("off", "Off"), ("on", "On"), (Self::CUSTOM, "Custom")];
    /// The pickers' Custom entry, and the prefix of a custom value's name.
    pub const CUSTOM: &'static str = "custom";
    /// The format prompt's title (the console's clock_format popup, the native GUI's
    /// ClockFormat dialog, app.js `showClockFormatDialog`).
    pub const PROMPT_TITLE: &'static str = "Custom Clock Format";
    /// The format the prompt suggests when it opens with none.
    pub const EXAMPLE: &'static str = "%H:%M:%S";

    /// The name the setting is kept and sent under.
    pub fn name(&self) -> String {
        match self {
            ShowClock::Off => "off".to_string(),
            ShowClock::On => "on".to_string(),
            ShowClock::Custom(format) => format!("{}:{format}", Self::CUSTOM),
        }
    }

    /// The pickers' label for it: "Off", "On" or "Custom (<format>)".
    pub fn label(&self) -> String {
        match self {
            ShowClock::Off => "Off".to_string(),
            ShowClock::On => "On".to_string(),
            ShowClock::Custom(format) => format!("Custom ({format})"),
        }
    }

    /// A kept or sent name, strictly: `off`, `on`, or `custom:` with a format
    /// `clock_format_problem` finds nothing wrong with. Anything else is `None`.
    pub fn parse(name: &str) -> Option<Self> {
        if let Some(format) = name.strip_prefix(Self::CUSTOM).and_then(|rest| rest.strip_prefix(':')) {
            return parse_clock_format(format).ok().map(ShowClock::Custom);
        }
        match name.trim() {
            "off" => Some(ShowClock::Off),
            "on" => Some(ShowClock::On),
            _ => None,
        }
    }

    /// `parse`, with anything it refuses (a hand-edited settings.dat, the pickers' bare
    /// Custom entry) Off - the default, never a guess.
    pub fn from_name(name: &str) -> Self {
        Self::parse(name).unwrap_or_default()
    }

    /// A picker value that is the Custom entry: bare, or carrying a format.
    pub fn is_custom_entry(value: &str) -> bool {
        value == Self::CUSTOM || value.starts_with("custom:")
    }

    /// The user's own format, for Custom.
    pub fn format(&self) -> Option<&str> {
        match self {
            ShowClock::Custom(format) => Some(format),
            _ => None,
        }
    }

    /// The pickers' entries as `(value, label)`: Off, On, and the Custom entry - carrying
    /// `current`'s format as "Custom (<format>)" when it has one, else the bare entry that
    /// asks for one when picked.
    pub fn options(current: &str) -> Vec<(String, String)> {
        let current = Self::from_name(current);
        Self::OPTIONS
            .iter()
            .map(|(value, label)| match &current {
                ShowClock::Custom(_) if *value == Self::CUSTOM => (current.name(), current.label()),
                _ => (value.to_string(), label.to_string()),
            })
            .collect()
    }

    /// What the status bar's clock reads now, `None` for no clock. `tf_format` is TF's
    /// %clock_format (`Settings::clock_format`, empty until a script sets one), which only
    /// On follows: Custom is the user's own choice, made in Settings.
    pub fn text(&self, tf_format: &str) -> Option<String> {
        match self {
            ShowClock::Off => None,
            ShowClock::On if tf_format.is_empty() => Some(crate::util::get_current_time_12hr()),
            ShowClock::On => Some(crate::util::format_clock(tf_format)),
            ShowClock::Custom(format) => Some(crate::util::format_clock(format)),
        }
    }

    /// How often the clock's text can change, in seconds, for a timer that redraws it: a
    /// second for a format that shows seconds (`changes_each_second`), else a minute;
    /// `None` with no clock.
    pub fn tick_secs(&self, tf_format: &str) -> Option<u64> {
        let format = match self {
            ShowClock::Off => return None,
            ShowClock::On if tf_format.is_empty() => return Some(60),
            ShowClock::On => tf_format,
            ShowClock::Custom(format) => format,
        };
        Some(if changes_each_second(format) { 1 } else { 60 })
    }
}

/// The longest clock format taken, in characters: the clock shares the bar with the world's
/// name and the activity count, and a console's bar is 80 columns.
pub const CLOCK_FORMAT_MAX: usize = 40;
/// The conversions a clock format may use (`%a` ... `%Z`, the `date` command's): what
/// `tf::expressions::format_tf_time` and app.js `tfFormatTime` both draw. `%n` and `%t`
/// (a new line, a tab) are left out, since the bar is one line; so is `%N`, as the clock
/// is drawn once a second.
pub const CLOCK_CONVERSIONS: &str = "aAbBcCdDeFgGhHIjklmMpPqrRsSTuUVwWxXyYzZ";
/// The flags a conversion may carry, as `date` takes them: `-` no padding, `_` spaces, `0`
/// zeros, `^` upper case, `#` the other case.
pub const CLOCK_FLAGS: &str = "-_0^#";
/// What the format prompt says of what it won't take (app.js says the same, pinned by
/// `app_js_checks_a_clock_format_by_the_same_rule`).
pub const CLOCK_EMPTY: &str = "Type a format, such as %H:%M";
pub const CLOCK_TOO_LONG: &str = "A format can be at most 40 characters long";
pub const CLOCK_CONTROL: &str = "A format can't hold a tab, a new line or another control character";
pub const CLOCK_DANGLING: &str = "A % must be followed by a conversion, such as %H";
pub const CLOCK_NO_CONVERSION: &str = "A format needs at least one conversion, such as %H:%M";
/// After the conversion it names ("%Q is not a date conversion").
pub const CLOCK_UNKNOWN: &str = " is not a date conversion";
/// After the conversion it names ("%n can't be shown in the clock").
pub const CLOCK_NOT_SHOWN: &str = " can't be shown in the clock";
pub const CLOCK_WIDTH: &str = "A field width (such as %10A) isn't supported";

/// What is wrong with a clock format, `None` when nothing is: empty, longer than
/// `CLOCK_FORMAT_MAX`, a control character, a `%` with nothing after it, a conversion that
/// isn't in `CLOCK_CONVERSIONS` (flags from `CLOCK_FLAGS` may come between), or no
/// conversion at all (`HH:MM` is text, not a clock). `%%` is a literal `%`.
pub fn clock_format_problem(format: &str) -> Option<String> {
    if format.is_empty() {
        return Some(CLOCK_EMPTY.to_string());
    }
    if format.chars().count() > CLOCK_FORMAT_MAX {
        return Some(CLOCK_TOO_LONG.to_string());
    }
    if format.chars().any(char::is_control) {
        return Some(CLOCK_CONTROL.to_string());
    }
    let mut conversions = 0;
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        let mut seq = String::from("%");
        while let Some(&flag) = chars.peek().filter(|f| CLOCK_FLAGS.contains(**f)) {
            seq.push(flag);
            chars.next();
        }
        match chars.next() {
            None => return Some(CLOCK_DANGLING.to_string()),
            Some('%') => {}
            Some(d) if d.is_ascii_digit() => return Some(CLOCK_WIDTH.to_string()),
            Some(x @ ('n' | 't' | 'N')) => return Some(format!("{seq}{x}{CLOCK_NOT_SHOWN}")),
            Some(x) if CLOCK_CONVERSIONS.contains(x) => conversions += 1,
            Some(x) => return Some(format!("{seq}{x}{CLOCK_UNKNOWN}")),
        }
    }
    (conversions == 0).then(|| CLOCK_NO_CONVERSION.to_string())
}

/// Whether a strftime format reads differently every second: it has a conversion that
/// shows the seconds (`%S %T %r %s %c %X`, or TF's `%@ %.`).
pub fn changes_each_second(format: &str) -> bool {
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        let spec = chars.by_ref().find(|f| !CLOCK_FLAGS.contains(*f));
        if spec.is_some_and(|s| "STrscX@.".contains(s)) {
            return true;
        }
    }
    false
}

/// A typed clock format as kept, or what is wrong with it: the spaces at its ends and one
/// leading `+` (as `date +FORMAT` is typed) dropped, then `clock_format_problem`.
pub fn parse_clock_format(typed: &str) -> Result<String, String> {
    let trimmed = typed.trim();
    let format = trimmed.strip_prefix('+').unwrap_or(trimmed);
    match clock_format_problem(format) {
        Some(problem) => Err(problem),
        None => Ok(format.to_string()),
    }
}

/// What a row marked for every interface says after its value.
pub const ALL_SUFFIX: &str = " [All]";

/// The per-interface settings a Save can set for every interface (`UpdateGlobalSettings.
/// apply_all`, `App::apply_to_all_interfaces`), by the name the wire carries.
pub const TEXT_REVEAL: &str = "text_reveal";
pub const TTS: &str = "tts";
pub const SCREEN_READER: &str = "screen_reader";
pub const TABS: &str = "tabs";
pub const ICON_BAR: &str = "icon_bar";
pub const COLOR_OFFSET: &str = "color_offset";
pub const AUTO_SIZE: &str = "auto_size";
pub const FONT: &str = "font";
pub const INPUT_HEIGHT: &str = "input_height";
pub const ALL: [&str; 9] = [TEXT_REVEAL, TTS, SCREEN_READER, TABS, ICON_BAR, COLOR_OFFSET, AUTO_SIZE, FONT, INPUT_HEIGHT];

/// A bar the GUIs let the user drag to another edge of the window (user request
/// 2026-12-07): the world tabs or the icon bar. Dropping it saves that interface's own
/// place, as picking it in Settings and saving does. The consoles have neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Tabs,
    IconBar,
}

impl Bar {
    /// The setting's name, as `apply_all` carries it.
    pub fn name(self) -> &'static str {
        match self {
            Bar::Tabs => TABS,
            Bar::IconBar => ICON_BAR,
        }
    }

    /// What the drop band calls it ("Tabs: Left").
    pub fn label(self) -> &'static str {
        match self {
            Bar::Tabs => "Tabs",
            Bar::IconBar => "Icon Bar",
        }
    }
}

/// How far in from an edge (a fraction of the window's width for Left/Right, of its height
/// for Top/Bottom) a dragged bar's pointer still means that edge; the middle of the window
/// means nowhere. app.js `BAR_DROP_EDGE` is pinned to it.
pub const BAR_DROP_EDGE: f32 = 0.3;
/// How far a mouse or pen press on a bar moves before it is a drag (a press that moves
/// less is a click). app.js `BAR_DRAG_SLOP_PX`.
pub const BAR_DRAG_SLOP_PX: f32 = 8.0;
/// How long a finger rests on a bar before it drags it (moving first is a scroll).
/// app.js `BAR_HOLD_MS`.
pub const BAR_HOLD_MS: u32 = 500;

/// The edge a bar dragged to `(x, y)` in a `w` x `h` window lands on: the nearest one,
/// measured as a fraction of the window, if it is within `BAR_DROP_EDGE`; `None` in the
/// middle (a drop there changes nothing).
pub fn bar_drop_place(x: f32, y: f32, w: f32, h: f32) -> Option<&'static str> {
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let (fx, fy) = ((x / w).clamp(0.0, 1.0), (y / h).clamp(0.0, 1.0));
    let edges = [("top", fy), ("bottom", 1.0 - fy), ("left", fx), ("right", 1.0 - fx)];
    let (place, d) = edges.into_iter().fold(("", f32::INFINITY), |best, e| if e.1 < best.1 { e } else { best });
    (d <= BAR_DROP_EDGE).then_some(place)
}

/// The places a bar may have, as the Settings dropdowns offer them: all five once the
/// server keeps each interface's own (`has_profiles`), else what the shared setting can
/// say - Tabs Top/Bottom/None, the icon bar Top/None. A drag lands only on one of these
/// (never None: hiding a bar is a Settings choice).
pub fn bar_places(bar: Bar, has_profiles: bool) -> &'static [(&'static str, &'static str)] {
    match (bar, has_profiles) {
        (_, true) => crate::TabsMode::OPTIONS,
        (Bar::Tabs, false) => &[("top", "Top"), ("bottom", "Bottom"), ("none", "None")],
        (Bar::IconBar, false) => &[("top", "Top"), ("none", "None")],
    }
}

/// Whether a bar may be dropped on `place`: one `bar_places` offers, and not None.
pub fn bar_drop_offered(bar: Bar, has_profiles: bool, place: &str) -> bool {
    place != "none" && bar_places(bar, has_profiles).iter().any(|(v, _)| *v == place)
}

/// Whether `label` carries the " [All]" mark.
pub fn is_marked(label: &str) -> bool {
    label.ends_with(ALL_SUFFIX)
}

/// `label` without the mark.
pub fn unmarked(label: &str) -> &str {
    label.strip_suffix(ALL_SUFFIX).unwrap_or(label)
}

/// `label` with the mark (`on`) or without it.
pub fn marked(label: &str, on: bool) -> String {
    let bare = unmarked(label);
    if on { format!("{bare}{ALL_SUFFIX}") } else { bare.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_reader_choice_is_its_two_halves() {
        for (local, mud) in [(false, false), (true, false), (false, true), (true, true)] {
            let c = ScreenReaderChoice::of(local, mud);
            assert_eq!((c.local(), c.mud()), (local, mud));
            assert_eq!(ScreenReaderChoice::from_name(c.name()), c);
        }
        assert_eq!(ScreenReaderChoice::default(), ScreenReaderChoice::Off);
        assert_eq!(ScreenReaderChoice::from_name("nonsense"), ScreenReaderChoice::Off);
        let labels: Vec<&str> = ScreenReaderChoice::OPTIONS.iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, ["Enable Locally", "Broadcast to MUD", "Both", "Off"]);
    }

    #[test]
    fn partial_magnify_is_a_choice_an_older_app_reads_as_a_switch() {
        assert_eq!(PartialMagnify::default(), PartialMagnify::Off);
        let labels: Vec<&str> = PartialMagnify::OPTIONS.iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, ["On", "Off", "Landscape Only", "Portrait Only"], "in the order the user listed them");
        for (name, _) in PartialMagnify::OPTIONS {
            let c = PartialMagnify::parse(name).unwrap();
            assert_eq!(c.name(), name);
            assert_eq!(c.any(), c != PartialMagnify::Off);
        }
        assert_eq!(PartialMagnify::parse("true"), Some(PartialMagnify::On), "settings.dat from before the choice");
        assert_eq!(PartialMagnify::parse("false"), Some(PartialMagnify::Off));
        assert_eq!(PartialMagnify::parse(" Landscape "), Some(PartialMagnify::Landscape));
        assert_eq!(PartialMagnify::parse("sideways"), None);
        // An older app's Save sends its switch back: on keeps the orientation.
        assert_eq!(PartialMagnify::Landscape.from_switch(true), PartialMagnify::Landscape);
        assert_eq!(PartialMagnify::Portrait.from_switch(true), PartialMagnify::Portrait);
        assert_eq!(PartialMagnify::Off.from_switch(true), PartialMagnify::On);
        assert_eq!(PartialMagnify::Portrait.from_switch(false), PartialMagnify::Off);
    }

    #[test]
    fn the_archive_choice_is_its_two_settings() {
        assert_eq!(ArchiveChoice::default(), ArchiveChoice::Off);
        let labels: Vec<&str> = ArchiveChoice::OPTIONS.iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, ["Off", "World Output", "World Output and Input"]);
        for (archive, log_input) in [(false, false), (true, false), (true, true)] {
            let c = ArchiveChoice::of(archive, log_input);
            assert_eq!(c.settings(log_input), (archive, log_input));
            assert_eq!(ArchiveChoice::from_name(c.name()), c);
        }
        // Archive off with Log Input on (`/log -i`): shown as Off, and Off keeps Log Input.
        assert_eq!(ArchiveChoice::of(false, true), ArchiveChoice::Off);
        assert_eq!(ArchiveChoice::Off.settings(true), (false, true));
        // Choosing World Output turns Log Input off.
        assert_eq!(ArchiveChoice::Output.settings(true), (true, false));
        assert_eq!(ArchiveChoice::from_name("nonsense"), ArchiveChoice::Off);
    }

    /// Show Clock: Off by default, kept by name, the Custom entry carrying its format, and
    /// anything that isn't a good name (a bad format included) Off.
    #[test]
    fn show_clock_is_off_on_or_a_checked_format() {
        assert_eq!(ShowClock::default(), ShowClock::Off);
        let labels: Vec<&str> = ShowClock::OPTIONS.iter().map(|(_, l)| *l).collect();
        assert_eq!(labels, ["Off", "On", "Custom"]);
        for c in [ShowClock::Off, ShowClock::On, ShowClock::Custom("%H:%M:%S".to_string())] {
            assert_eq!(ShowClock::parse(&c.name()), Some(c.clone()), "{c:?}");
        }
        assert_eq!(ShowClock::Custom("%a %H:%M".into()).name(), "custom:%a %H:%M");
        assert_eq!(ShowClock::Custom("%a %H:%M".into()).label(), "Custom (%a %H:%M)");
        // A format with ':' in it is still one format.
        assert_eq!(ShowClock::parse("custom:%H:%M"), Some(ShowClock::Custom("%H:%M".into())));
        for bad in ["", "custom", "custom:", "custom:HH:MM", "custom:%Q", "maybe", "ON "] {
            assert_eq!(ShowClock::parse(bad), None, "{bad:?}");
            assert_eq!(ShowClock::from_name(bad), ShowClock::Off, "{bad:?}");
        }
        assert!(ShowClock::is_custom_entry("custom") && ShowClock::is_custom_entry("custom:%H"));
        assert!(!ShowClock::is_custom_entry("on") && !ShowClock::is_custom_entry("customer"));
        // The pickers: the bare Custom entry, or one carrying the current format.
        assert_eq!(ShowClock::options("on")[2], ("custom".to_string(), "Custom".to_string()));
        assert_eq!(ShowClock::options("custom:%T")[2], ("custom:%T".to_string(), "Custom (%T)".to_string()));
        assert_eq!(ShowClock::options("custom:%T").len(), 3);
        // The text: none when Off; Clay's H:MM, or TF's format, when On; the user's own.
        assert_eq!(ShowClock::Off.text(""), None);
        assert_eq!(ShowClock::On.text("").map(|t| t.contains(':')), Some(true));
        assert_eq!(ShowClock::On.text("NOW"), Some("NOW".to_string()));
        assert_eq!(ShowClock::Custom("[%%]%H".into()).text("NOW").map(|t| t.len()), Some(5));
        assert_eq!(ShowClock::Off.tick_secs(""), None);
        assert_eq!(ShowClock::On.tick_secs(""), Some(60));
        assert_eq!(ShowClock::On.tick_secs("%T"), Some(1));
        assert_eq!(ShowClock::On.tick_secs("%H:%M"), Some(60));
        assert_eq!(ShowClock::Custom("%H:%M".into()).tick_secs(""), Some(60));
        assert_eq!(ShowClock::Custom("%I:%M:%S %p".into()).tick_secs(""), Some(1));
        assert_eq!(ShowClock::Custom("%-I %r".into()).tick_secs(""), Some(1));
        assert_eq!(ShowClock::Custom("%%S %H".into()).tick_secs(""), Some(60), "%%S is text");
    }

    /// The format prompt takes what `date` takes and the clock can draw, and says what is
    /// wrong with anything else.
    #[test]
    fn a_clock_format_is_checked_before_it_is_taken() {
        for good in ["%H:%M", "%I:%M %p", "%-I:%M%P", "%a %b %e %T", "%F %R", "%^a %_H", "%#Z", "%c", "%s", "100%% %M", "%G-W%V-%u", "%z", "%q"] {
            assert_eq!(clock_format_problem(good), None, "{good:?}");
        }
        let problem = |f: &str| clock_format_problem(f).unwrap_or_default();
        assert_eq!(problem(""), CLOCK_EMPTY);
        assert_eq!(problem(&"%H".repeat(21)), CLOCK_TOO_LONG);
        assert_eq!(clock_format_problem(&"%H".repeat(20)), None, "40 characters exactly");
        assert_eq!(problem("%H\t%M"), CLOCK_CONTROL);
        assert_eq!(problem("%H:%"), CLOCK_DANGLING);
        assert_eq!(problem("%H:%-"), CLOCK_DANGLING);
        assert_eq!(problem("HH:MM"), CLOCK_NO_CONVERSION);
        assert_eq!(problem("100%%"), CLOCK_NO_CONVERSION);
        assert_eq!(problem("%H:%Q"), "%Q is not a date conversion");
        assert_eq!(problem("%-Ey"), "%-E is not a date conversion");
        assert_eq!(problem("%H%n"), "%n can't be shown in the clock");
        assert_eq!(problem("%T.%N"), "%N can't be shown in the clock");
        assert_eq!(problem("%10A"), CLOCK_WIDTH);
        // Typed as `date` takes it: the leading '+' and the spaces at the ends go.
        assert_eq!(parse_clock_format("  +%H:%M  "), Ok("%H:%M".to_string()));
        assert_eq!(parse_clock_format("+"), Err(CLOCK_EMPTY.to_string()));
        assert_eq!(parse_clock_format(" %Y "), Ok("%Y".to_string()));
        // Every conversion offered is one the formatter draws (none comes back as written).
        let lt = crate::util::LocalTime { year: 2026, month: 12, day: 8, hour: 14, minute: 5, second: 9, weekday: 2 };
        for c in CLOCK_CONVERSIONS.chars() {
            let spec = format!("%{c}");
            let out = crate::tf::expressions::format_tf_time(&lt, 1_796_738_709, 0.0, &spec);
            assert_ne!(out, spec, "%{c} is offered but not drawn");
            for flag in CLOCK_FLAGS.chars() {
                let flagged = format!("%{flag}{c}");
                assert_ne!(crate::tf::expressions::format_tf_time(&lt, 1_796_738_709, 0.0, &flagged), flagged, "{flagged}");
            }
        }
    }

    #[test]
    fn a_dragged_bar_lands_on_the_nearest_edge_or_nowhere() {
        let (w, h) = (1000.0, 600.0);
        assert_eq!(bar_drop_place(500.0, 10.0, w, h), Some("top"));
        assert_eq!(bar_drop_place(500.0, 590.0, w, h), Some("bottom"));
        assert_eq!(bar_drop_place(10.0, 300.0, w, h), Some("left"));
        assert_eq!(bar_drop_place(990.0, 300.0, w, h), Some("right"));
        // The edge counts out to 30% of the window's own size along that axis.
        assert_eq!(bar_drop_place(500.0, 0.29 * h, w, h), Some("top"));
        assert_eq!(bar_drop_place(0.29 * w, 300.0, w, h), Some("left"));
        assert_eq!(bar_drop_place(0.71 * w, 300.0, w, h), Some("right"));
        // The middle is nowhere.
        assert_eq!(bar_drop_place(500.0, 300.0, w, h), None);
        assert_eq!(bar_drop_place(0.31 * w, 0.31 * h, w, h), None);
        // A corner goes to the nearer edge by fraction: 5% in from the left beats 10% down.
        assert_eq!(bar_drop_place(50.0, 60.0, w, h), Some("left"));
        assert_eq!(bar_drop_place(150.0, 30.0, w, h), Some("top"));
        // Outside the window counts as its edge; no window, no place.
        assert_eq!(bar_drop_place(-40.0, 300.0, w, h), Some("left"));
        assert_eq!(bar_drop_place(500.0, 900.0, w, h), Some("bottom"));
        assert_eq!(bar_drop_place(5.0, 5.0, 0.0, h), None);
    }

    #[test]
    fn a_bar_is_dropped_only_where_settings_offers_it() {
        let names = |bar, p| bar_places(bar, p).iter().map(|(v, _)| *v).collect::<Vec<_>>();
        assert_eq!(names(Bar::Tabs, true), ["top", "bottom", "left", "right", "none"]);
        assert_eq!(names(Bar::IconBar, true), ["top", "bottom", "left", "right", "none"]);
        assert_eq!(names(Bar::Tabs, false), ["top", "bottom", "none"]);
        assert_eq!(names(Bar::IconBar, false), ["top", "none"]);
        assert!(bar_drop_offered(Bar::Tabs, true, "left"));
        assert!(!bar_drop_offered(Bar::Tabs, true, "none"));
        assert!(!bar_drop_offered(Bar::Tabs, false, "left"));
        assert!(bar_drop_offered(Bar::Tabs, false, "bottom"));
        assert!(!bar_drop_offered(Bar::IconBar, false, "bottom"));
        assert!(bar_drop_offered(Bar::IconBar, false, "top"));
        assert_eq!((Bar::Tabs.name(), Bar::IconBar.name()), (TABS, ICON_BAR));
        assert_eq!((Bar::Tabs.label(), Bar::IconBar.label()), ("Tabs", "Icon Bar"));
    }

    #[test]
    fn a_label_is_marked_once() {
        assert_eq!(marked("Fast", true), "Fast [All]");
        assert_eq!(marked("Fast [All]", true), "Fast [All]");
        assert_eq!(marked("Fast [All]", false), "Fast");
        assert!(is_marked("Fast [All]") && !is_marked("Fast"));
        assert_eq!(unmarked("Kokoro -- af_heart [All]"), "Kokoro -- af_heart");
    }
}
