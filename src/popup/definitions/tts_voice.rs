//! "Kokoro Voice": the window of every Kokoro voice that TTS Engine's Custom entry opens in
//! the Setup popup (user request 2026-12-03: "only provide af_heart and an option for custom
//! in which clay will show a bigger window in which the user can select between all the
//! options"). One row per voice, its language beside it (`kokoro::voice_groups`), on the
//! voice the entry carries. Enter (or OK) puts the voice on the Setup select, Esc and Cancel
//! leave it as it was. The web client (app.js `showTtsVoiceDialog`) and the native GUI
//! (`dialogs::small::TtsVoice`) offer the same list the same way.

use crate::popup::{Button, ButtonId, Field, FieldId, FieldKind, ListItem, PopupDefinition, PopupId, PopupLayout, PopupManager, PopupState};

pub const TTS_VOICE_FIELD_LIST: FieldId = FieldId(1);

// Not 1 and 2: a popup with both of those is taken for a confirm dialog (`is_confirm`).
pub const TTS_VOICE_BTN_OK: ButtonId = ButtonId(10);
pub const TTS_VOICE_BTN_CANCEL: ButtonId = ButtonId(11);

pub const TTS_VOICE_POPUP_ID: PopupId = PopupId("tts_voice");

/// The window's title in every interface.
pub const TITLE: &str = "Kokoro Voice";

/// Rows shown at once; the list scrolls.
const VISIBLE_ROWS: usize = 16;

/// Every voice with its language, in `kokoro::voice_groups` order.
pub fn voice_rows() -> Vec<(&'static str, &'static str)> {
    crate::kokoro::voice_groups().into_iter().flat_map(|(lang, voices)| voices.into_iter().map(move |v| (v, lang))).collect()
}

/// The window, on `current`.
pub fn create_tts_voice_popup(current: &str) -> PopupDefinition {
    let rows = voice_rows();
    let current = crate::kokoro::normalize_voice(current);
    let items: Vec<ListItem> = rows.iter()
        .map(|(voice, lang)| ListItem { id: voice.to_string(), columns: vec![voice.to_string(), lang.to_string()], style: Default::default() })
        .collect();
    let mut list = FieldKind::list(items, VISIBLE_ROWS);
    if let FieldKind::List { selected_index, scroll_offset, .. } = &mut list {
        *selected_index = rows.iter().position(|(v, _)| *v == current).unwrap_or(0);
        *scroll_offset = selected_index.saturating_sub(VISIBLE_ROWS / 2);
    }
    PopupDefinition::new(TTS_VOICE_POPUP_ID, TITLE)
        .with_field(Field::new(TTS_VOICE_FIELD_LIST, "", list))
        .with_button(Button::new(TTS_VOICE_BTN_OK, "OK").primary().with_shortcut('O'))
        .with_button(Button::new(TTS_VOICE_BTN_CANCEL, "Cancel").with_shortcut('C'))
        .with_layout(PopupLayout {
            label_width: 0,
            min_width: 40,
            max_width_percent: 60,
            center_horizontal: true,
            center_vertical: true,
            modal: true,
            buttons_right_align: true,
            blank_line_before_list: false,
            tab_buttons_only: false,
            anchor_bottom_left: false,
            anchor_x: 0,
        })
}

/// Push the window over the Setup popup (the current one), on the voice its TTS Engine
/// select carries.
pub fn open_tts_voice_picker(popups: &mut PopupManager) {
    let shown = popups.current().and_then(|s| s.get_selected(super::setup::SETUP_FIELD_TTS)).unwrap_or("").to_string();
    let voice = crate::tts::engine::parse(&shown).1.unwrap_or_else(|| crate::kokoro::DEFAULT_VOICE.to_string());
    popups.push(create_tts_voice_popup(&voice));
    if let Some(state) = popups.current_mut() {
        state.select_field(TTS_VOICE_FIELD_LIST);
    }
}

/// The highlighted voice.
pub fn picked_voice(state: &PopupState) -> Option<String> {
    state.get_selected_list_item().map(|item| item.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_lists_every_voice_and_opens_on_the_current_one() {
        let state = PopupState::new(create_tts_voice_popup("bm_george"));
        assert_eq!(state.definition.title, TITLE);
        let Some(FieldKind::List { items, .. }) = state.field(TTS_VOICE_FIELD_LIST).map(|f| &f.kind) else { panic!("a list") };
        assert_eq!(items.len(), crate::kokoro::VOICES.len());
        assert_eq!(picked_voice(&state).as_deref(), Some("bm_george"));
        let george = items.iter().find(|i| i.id == "bm_george").unwrap();
        assert_eq!(george.columns, vec!["bm_george".to_string(), "British English".to_string()]);
        let state = PopupState::new(create_tts_voice_popup("nonsense"));
        assert_eq!(picked_voice(&state).as_deref(), Some(crate::kokoro::DEFAULT_VOICE), "an unknown voice opens on the default");
    }
}
