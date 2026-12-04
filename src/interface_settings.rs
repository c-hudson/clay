//! Choices shown the same way in every interface's General settings (user requests
//! 2026-12-03): the one Screen Reader dropdown, and the " [All]" mark a Ctrl+click puts on a
//! per-interface setting so its Save sets it for every interface.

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
    fn a_label_is_marked_once() {
        assert_eq!(marked("Fast", true), "Fast [All]");
        assert_eq!(marked("Fast [All]", true), "Fast [All]");
        assert_eq!(marked("Fast [All]", false), "Fast");
        assert!(is_marked("Fast [All]") && !is_marked("Fast"));
        assert_eq!(unmarked("Kokoro -- af_heart [All]"), "Kokoro -- af_heart");
    }
}
