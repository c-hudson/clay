//! Custom Clock Format: the format the Setup popup's Show Clock "Custom" entry asks for
//! (user request 2026-12-08: "The Custom will allow the user to enter in the clock format
//! in 'date' format via a pop up text window. The code should validate the format when
//! clicking okay"). Pushed over /setup by Enter on the Custom entry, or by a Save while it
//! has no format yet - stepping past it never asks (`setup::show_clock_needs_format`, Text
//! Reveal's rule). OK takes the format only if `interface_settings::parse_clock_format`
//! finds nothing wrong with it - else the complaint shows and the prompt stays - puts
//! `custom:<format>` on the Setup select (relabelled "Custom (<format>)") and finishes a Save
//! that asked; Cancel and Esc leave the select as it was. The web client (app.js
//! `showClockFormatDialog`) and the native GUI (`dialogs::small::ClockFormat`) ask the same
//! way.

use crate::interface_settings::{parse_clock_format, ShowClock};
use crate::popup::{Button, ButtonId, Field, FieldId, FieldKind, PopupDefinition, PopupId, PopupLayout, PopupManager, PopupState};

pub const CLOCK_FORMAT_POPUP_ID: PopupId = PopupId("clock_format");
pub const CLOCK_FORMAT_FIELD: FieldId = FieldId(1);

// Not 1 and 2: a popup with both of those is taken for a confirm dialog (`is_confirm`).
pub const CLOCK_FORMAT_BTN_OK: ButtonId = ButtonId(10);
pub const CLOCK_FORMAT_BTN_CANCEL: ButtonId = ButtonId(11);

/// custom_data: the Setup select's value before the entry was picked, which Cancel restores.
pub const CLOCK_FORMAT_PREVIOUS: &str = "clock_format_previous";
/// custom_data: Save asked for the format, so OK saves the Setup popup too.
pub const CLOCK_FORMAT_THEN_SAVE: &str = "clock_format_then_save";

/// The prompt, prefilled with `current` (the format the Custom entry carries), else
/// `ShowClock::EXAMPLE`.
pub fn create_clock_format_popup(current: Option<&str>, previous: &str) -> PopupDefinition {
    let mut def = PopupDefinition::new(CLOCK_FORMAT_POPUP_ID, ShowClock::PROMPT_TITLE)
        .with_field(Field::new(
            CLOCK_FORMAT_FIELD,
            "Format",
            FieldKind::text(current.unwrap_or(ShowClock::EXAMPLE).to_string()),
        ))
        .with_button(Button::new(CLOCK_FORMAT_BTN_OK, "OK").primary().with_shortcut('O'))
        .with_button(Button::new(CLOCK_FORMAT_BTN_CANCEL, "Cancel").with_shortcut('C'))
        .with_layout(PopupLayout {
            label_width: 8,
            min_width: 58,
            max_width_percent: 80,
            center_horizontal: true,
            center_vertical: true,
            modal: true,
            buttons_right_align: true,
            blank_line_before_list: false,
            tab_buttons_only: false,
            anchor_bottom_left: false,
            anchor_x: 0,
        })
        .with_help(help_text());
    def.custom_data.insert(CLOCK_FORMAT_PREVIOUS.to_string(), previous.to_string());
    def
}

/// Push the prompt over the Setup popup (the current one), typing straight into its field:
/// prefilled with the format the select's Custom entry carries, remembering `previous` for
/// Cancel, and whether a Save asked (`then_save`).
pub fn open_clock_format_prompt(popups: &mut PopupManager, previous: &str, then_save: bool) {
    let picked = popups.current().and_then(|s| s.get_selected(super::setup::SETUP_FIELD_SHOW_CLOCK)).map(str::to_string);
    let current = picked.as_deref().map(ShowClock::from_name);
    let mut def = create_clock_format_popup(current.as_ref().and_then(ShowClock::format), previous);
    if then_save {
        def.custom_data.insert(CLOCK_FORMAT_THEN_SAVE.to_string(), "1".to_string());
    }
    popups.push(def);
    if let Some(state) = popups.current_mut() {
        state.start_edit();
    }
}

/// What OK makes of the typed format (`custom:<format>`), or the complaint to show.
pub fn typed_value(state: &PopupState) -> Result<String, String> {
    parse_clock_format(state.get_text(CLOCK_FORMAT_FIELD).unwrap_or("")).map(|format| ShowClock::Custom(format).name())
}

fn help_text() -> Vec<String> {
    [
        "Custom Clock Format",
        "",
        "The clock's format, as the date command takes it",
        "(date +%H:%M:%S; the + may be left out). Some of",
        "what it can show:",
        "  %H:%M:%S  14:05:09     %I:%M %p  02:05 PM",
        "  %-I:%M    2:05         %a %b %e  Tue Dec  8",
        "  %F        2026-12-08   %T %Z     14:05:09 EST",
        "%a %A %b %B %c %C %d %D %e %F %g %G %h %H %I %j %k %l",
        "%m %M %p %P %q %r %R %s %S %T %u %U %V %w %W %x %X %y",
        "%Y %z %Z, and %% for a %. Flags after the %: - (no",
        "padding), _ (spaces), 0 (zeros), ^ (upper case),",
        "# (the other case). At most 40 characters; OK",
        "refuses a format that isn't one and says why.",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interface_settings::{CLOCK_EMPTY, CLOCK_NO_CONVERSION};

    #[test]
    fn the_prompt_is_prefilled_and_checks_what_is_typed() {
        let def = create_clock_format_popup(Some("%T"), "on");
        assert_eq!(def.title, "Custom Clock Format");
        assert_eq!(def.custom_data.get(CLOCK_FORMAT_PREVIOUS).map(String::as_str), Some("on"));
        let mut state = PopupState::new(def);
        assert_eq!(state.get_text(CLOCK_FORMAT_FIELD), Some("%T"));
        assert_eq!(typed_value(&state), Ok("custom:%T".to_string()));
        // With none, the example.
        let fresh = PopupState::new(create_clock_format_popup(None, "off"));
        assert_eq!(fresh.get_text(CLOCK_FORMAT_FIELD), Some(ShowClock::EXAMPLE));
        // What date takes, the + included; never what it doesn't.
        state.set_text(CLOCK_FORMAT_FIELD, " +%I:%M %p ".to_string());
        assert_eq!(typed_value(&state), Ok("custom:%I:%M %p".to_string()));
        state.set_text(CLOCK_FORMAT_FIELD, String::new());
        assert_eq!(typed_value(&state), Err(CLOCK_EMPTY.to_string()));
        state.set_text(CLOCK_FORMAT_FIELD, "HH:MM".to_string());
        assert_eq!(typed_value(&state), Err(CLOCK_NO_CONVERSION.to_string()));
        state.set_text(CLOCK_FORMAT_FIELD, "%H:%Q".to_string());
        assert_eq!(typed_value(&state), Err("%Q is not a date conversion".to_string()));
    }

    /// Picked over /setup: the prompt is on top, typing goes into its field, prefilled
    /// with the format the Custom entry carries.
    #[test]
    fn the_prompt_opens_over_setup_prefilled_from_its_select() {
        let mut popups = PopupManager::new();
        let mut def = super::super::setup::create_setup_popup_for_test("off");
        super::super::setup::add_show_clock_field(&mut def, "custom:%a %R");
        popups.open(def);
        open_clock_format_prompt(&mut popups, "custom:%a %R", false);
        let state = popups.current().unwrap();
        assert_eq!(state.definition.id, CLOCK_FORMAT_POPUP_ID);
        assert!(state.editing);
        assert_eq!(state.get_text(CLOCK_FORMAT_FIELD), Some("%a %R"));
        assert!(!state.definition.custom_data.contains_key(CLOCK_FORMAT_THEN_SAVE));
    }
}
