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
pub const FONT: &str = "font";
pub const INPUT_HEIGHT: &str = "input_height";
pub const ALL: [&str; 8] = [TEXT_REVEAL, TTS, SCREEN_READER, TABS, ICON_BAR, COLOR_OFFSET, FONT, INPUT_HEIGHT];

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

    #[test]
    fn a_label_is_marked_once() {
        assert_eq!(marked("Fast", true), "Fast [All]");
        assert_eq!(marked("Fast [All]", true), "Fast [All]");
        assert_eq!(marked("Fast [All]", false), "Fast");
        assert!(is_marked("Fast [All]") && !is_marked("Fast"));
        assert_eq!(unmarked("Kokoro -- af_heart [All]"), "Kokoro -- af_heart");
    }
}
