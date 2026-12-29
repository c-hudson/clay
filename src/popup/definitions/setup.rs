//! Setup (global settings) popup definition
//!
//! Allows editing global application settings.

use crate::popup::{
    Button, ButtonId, Field, FieldId, FieldKind, PopupDefinition, PopupId, PopupLayout,
    SelectOption,
};

// Field IDs
pub const SETUP_FIELD_MORE_MODE: FieldId = FieldId(1);
pub const SETUP_FIELD_SPELL_CHECK: FieldId = FieldId(2);
pub const SETUP_FIELD_TEMP_CONVERT: FieldId = FieldId(3);
pub const SETUP_FIELD_WORLD_SWITCHING: FieldId = FieldId(4);
pub const SETUP_FIELD_DEBUG: FieldId = FieldId(5);
// Note: show_tags is now a temporary in-memory setting controlled by F2 or /tag command
pub const SETUP_FIELD_INPUT_HEIGHT: FieldId = FieldId(7);
pub const SETUP_FIELD_GUI_THEME: FieldId = FieldId(8);
// Note: FieldId(9) was tls_proxy ("TLS Proxy"), removed 2026-12-03 - TLS worlds always go
// through the proxy where it can run
// Note: FieldId(10) was dictionary_path, removed - the spell checker uses the system's dictionary
pub const SETUP_FIELD_EDITOR_SIDE: FieldId = FieldId(11);
// Note: FieldId(12) was mouse_enabled ("Console Mouse"), removed - the console always takes
// the mouse in a popup and a live shell world
pub const SETUP_FIELD_ZWJ: FieldId = FieldId(13);
// Note: FieldId(14) was ansi_music ("ANSI Music"), removed 2026-12-03 - a per-world option
// in Edit World now
/// The new-text marker's style (`Settings::new_indicator`, `NewIndicator::OPTIONS`): a
/// select since 2026-10-28 (it was a toggle; the id is kept).
pub const SETUP_FIELD_NEW_LINE_INDICATOR: FieldId = FieldId(17);
pub const SETUP_FIELD_TTS: FieldId = FieldId(18);
pub const SETUP_FIELD_TTS_SPEAK_MODE: FieldId = FieldId(19);
/// Archiver (`interface_settings::ArchiveChoice`, user request 2026-12-04): "Archive
/// Input/Output" (`Settings::scrollback_enabled`) and "Log Input" (`Settings::
/// log_input_enabled`) as one select (it was the archive's toggle; the id is kept).
pub const SETUP_FIELD_SCROLLBACK: FieldId = FieldId(20);
// Note: FieldId(21) was url_shortener, removed - /url now falls back across services automatically
pub const SETUP_FIELD_WRAPSPACE: FieldId = FieldId(22);
pub const SETUP_FIELD_KEYBOARD_VISIBLE: FieldId = FieldId(23);
pub const SETUP_FIELD_TABS: FieldId = FieldId(24);
pub const SETUP_FIELD_ICON_BAR: FieldId = FieldId(25);
// Note: FieldId(26) was "Log Input", folded into Archiver 2026-12-04
// Note: FieldId(27) was the Kokoro Voice text field, removed 2026-12-03 - the voice is part
// of TTS Engine's choice now (`tts::engine`, the voice window `tts_voice.rs`)
/// Import Picture's host (src/picture.rs, `PictureService::OPTIONS`).
pub const SETUP_FIELD_PICTURE_HOST: FieldId = FieldId(28);
/// TF's `%cleardone` (`Settings::clear_input_on_send`).
pub const SETUP_FIELD_CLEAR_INPUT: FieldId = FieldId(29);
/// The console's text-reveal effect (`Settings::text_reveal`, src/reveal.rs).
pub const SETUP_FIELD_TEXT_REVEAL: FieldId = FieldId(30);
/// The console's separator-bar style (`Settings::separator_style`): one global setting,
/// shown in every interface's Settings (user ruling 2026-10-27).
pub const SETUP_FIELD_SEPARATOR_STYLE: FieldId = FieldId(31);
/// Screen Reader (`interface_settings::ScreenReaderChoice`, user request 2026-12-03): this
/// console's own mode (`Settings::screen_reader`; an attached console's is kept by the
/// server under its key) and the one Clay-wide "tell the MUDs" flag
/// (`Settings::announce_screen_reader`, MTTS) as one select.
pub const SETUP_FIELD_SCREEN_READER: FieldId = FieldId(32);
// Note: FieldId(33) was "MUDs: Screen Reader", folded into Screen Reader 2026-12-03
/// Status Line (`Settings::status_panel`, the GUIs' Status Panel): the MUD's status display
/// at all, one setting for the instance.
pub const SETUP_FIELD_STATUS_LINE: FieldId = FieldId(34);
/// Preferred Interface (src/clientconf.rs): what a bare `clay` on this machine starts in.
/// This machine's own choice, saved to its client.dat by the console showing it - never
/// to settings.dat or a server (user request 2026-11-21). See
/// [`add_preferred_interface_field`].
pub const SETUP_FIELD_PREFERRED_INTERFACE: FieldId = FieldId(35);
// Note: FieldId(36) was "/update to newest", removed 2026-12-03 - `/update --newest` asks
/// Color Offset (`Settings::color_offset_percent`, src/contrast.rs): text too close to its
/// background is drawn lighter or darker, 0 (off) to 100. One setting for the instance,
/// the GUIs' and the web page's too; the console has it since 2026-12-02 (user report:
/// a dark blue line unreadable in the GUI and the console alike). See
/// [`add_color_offset_field`].
pub const SETUP_FIELD_COLOR_OFFSET: FieldId = FieldId(37);
/// Show Clock (`Settings::show_clock`, `interface_settings::ShowClock`, user request
/// 2026-12-08): Off, On or Custom, whose format Enter on it (or a Save while it has none)
/// asks for (the clock_format popup). One setting for the instance. See
/// [`add_show_clock_field`].
pub const SETUP_FIELD_SHOW_CLOCK: FieldId = FieldId(38);

// Button IDs
pub const SETUP_BTN_SAVE: ButtonId = ButtonId(1);
pub const SETUP_BTN_CANCEL: ButtonId = ButtonId(2);
/// Import Settings (`/import`): the master console's only, on the left before the "?",
/// as the GUIs' Settings have it (it left their menu). See [`add_import_button`].
pub const SETUP_BTN_IMPORT: ButtonId = ButtonId(3);

/// World switching mode options
pub fn world_switching_options() -> Vec<SelectOption> {
    vec![
        SelectOption::new("unseen_first", "Unseen First"),
        SelectOption::new("alphabetical", "Alphabetical"),
    ]
}

/// Theme options
pub fn theme_options(current: &str) -> Vec<SelectOption> {
    crate::theme::picker_themes(current).into_iter().map(|(name, label)| SelectOption::new(name, label)).collect()
}

/// Editor side options
pub fn editor_side_options() -> Vec<SelectOption> {
    vec![
        SelectOption::new("left", "Left"),
        SelectOption::new("right", "Right"),
    ]
}

/// Text reveal options (`TextReveal::OPTIONS`): off, the preset speeds, Custom and New
/// Only. When `current` has a typed speed, its entry IS that value (`custom:<n>` labelled
/// "Custom (n)", `new:<n>` labelled "New Only (n)"); otherwise each is the bare entry that
/// asks for a number when Enter is pressed on it, or Save (`text_reveal_needs_number`, the
/// reveal_speed popup). The
/// native GUI's pick is built from this too, so the two lists never differ.
pub fn text_reveal_options(current: &str) -> Vec<SelectOption> {
    let current = crate::TextReveal::from_name(current);
    crate::TextReveal::OPTIONS
        .iter()
        .map(|(name, label)| match current.typed_cps() {
            Some(_) if *name == current.entry() => SelectOption::new(current.name(), current.label()),
            _ => SelectOption::new(*name, *label),
        })
        .collect()
}

/// Which of `text_reveal_options(current)` is `current` (Off when unknown).
pub fn text_reveal_index(current: &str) -> usize {
    let name = crate::TextReveal::from_name(current).name();
    text_reveal_options(current).iter().position(|o| o.value == name).unwrap_or(0)
}

/// The Setup select is on an entry that asks for a number - Custom or New Only, bare or as
/// a value picked again to change it: which one.
pub fn text_reveal_speed_picked(state: &crate::popup::PopupState) -> Option<&'static str> {
    state.get_selected(SETUP_FIELD_TEXT_REVEAL).and_then(crate::TextReveal::speed_entry)
}

/// The Setup select rests on Custom or New Only without its number (the bare entry), which
/// cannot be saved: Save asks for the number first. Cycling never asks - Custom and New Only
/// can be passed, and the field left, on the way to anything else (user rulings 2026-10-26:
/// New Only could not be reached without answering Custom's prompt, and Down must move to
/// the next field); Enter on either entry is what asks.
pub fn text_reveal_needs_number(state: &crate::popup::PopupState) -> bool {
    state.get_selected(SETUP_FIELD_TEXT_REVEAL)
        .is_some_and(|v| crate::TextReveal::speed_entry(v).is_some() && crate::TextReveal::from_name(v).typed_cps().is_none())
}

/// Put `value` (a TextReveal name) on the Setup select: a value with a typed speed takes
/// its entry over, relabelled; a preset selects its own entry. The reveal_speed popup's OK
/// (`custom:<n>`, `new:<n>`) and Cancel (the value before) both come here.
pub fn set_text_reveal_value(state: &mut crate::popup::PopupState, value: &str) {
    let reveal = crate::TextReveal::from_name(value);
    // A bare Custom or New Only (Cancel on a prompt opened from one) stays itself, not Off.
    let name = match crate::TextReveal::speed_entry(value) {
        Some(entry) if reveal.typed_cps().is_none() => entry.to_string(),
        _ => reveal.name(),
    };
    if let Some(FieldKind::Select { options, selected_index }) = state.field_mut(SETUP_FIELD_TEXT_REVEAL).map(|f| &mut f.kind) {
        if reveal.typed_cps().is_some() {
            if let Some(entry) = options.iter_mut().find(|o| crate::TextReveal::speed_entry(&o.value) == Some(reveal.entry())) {
                entry.value = name.clone();
                entry.label = reveal.label();
            }
        }
        if let Some(at) = options.iter().position(|o| o.value == name) {
            *selected_index = at;
        }
    }
}

/// TTS Engine options (`tts::engine::options`): Off, Local, Edge, then Kokoro's default
/// voice and the Custom entry carrying `voice` - less Kokoro in a build that can't load it
/// (the static musl console: `kokoro::build_can_load`), which can't speak with it at all.
pub fn tts_engine_options(voice: &str) -> Vec<SelectOption> {
    crate::tts::engine::options(voice, crate::kokoro::build_can_load())
        .into_iter()
        .map(|(v, l)| SelectOption::new(v, l))
        .collect()
}

/// Which of `tts_engine_options(voice)` is `mode` with `voice`.
pub fn tts_engine_index(mode: &str, voice: &str) -> usize {
    let options: Vec<(String, String)> = tts_engine_options(voice).into_iter().map(|o| (o.value, o.label)).collect();
    crate::tts::engine::index(&options, crate::tts::TtsMode::from_name(mode), voice)
}

/// The Setup select rests on TTS Engine's Custom entry: Enter on it opens the voice window.
pub fn tts_engine_custom_picked(state: &crate::popup::PopupState) -> bool {
    state.get_selected(SETUP_FIELD_TTS).is_some_and(crate::tts::engine::is_custom)
}

/// Put `voice` on the Setup select's Custom entry (relabelled "Kokoro -- <voice>", or back to
/// the bare entry for the default voice) and select it - or "Kokoro -- af_heart" for that one.
/// The voice window's OK comes here.
pub fn set_tts_engine_voice(state: &mut crate::popup::PopupState, voice: &str) {
    let (custom_value, custom_label) = crate::tts::engine::custom_entry(voice);
    let wanted = crate::tts::engine::value(crate::tts::TtsMode::Kokoro, voice);
    if let Some(FieldKind::Select { options, selected_index }) = state.field_mut(SETUP_FIELD_TTS).map(|f| &mut f.kind) {
        if let Some(entry) = options.iter_mut().find(|o| crate::tts::engine::is_custom(&o.value)) {
            entry.value = custom_value;
            entry.label = custom_label;
        }
        if let Some(at) = options.iter().position(|o| o.value == wanted) {
            *selected_index = at;
        }
    }
}

/// What the Setup popup's TTS Engine says: the mode, and the voice - the chosen entry's,
/// else the one the Custom entry carries (so a voice chosen there outlives a switch to
/// another engine), else Kokoro's default.
pub fn tts_engine_choice(state: &crate::popup::PopupState) -> (String, String) {
    let (mode, voice) = crate::tts::engine::parse(state.get_selected(SETUP_FIELD_TTS).unwrap_or("off"));
    let carried = match state.field(SETUP_FIELD_TTS).map(|f| &f.kind) {
        Some(FieldKind::Select { options, .. }) => options.iter()
            .find(|o| crate::tts::engine::is_custom(&o.value))
            .and_then(|o| crate::tts::engine::parse(&o.value).1),
        _ => None,
    };
    (mode.name().to_string(), voice.or(carried).unwrap_or_else(|| crate::kokoro::DEFAULT_VOICE.to_string()))
}

/// The Setup rows kept per interface, each with the setting its " [All]" sets for every
/// interface (`interface_settings`; TTS Engine and Speak Mode are one text-to-speech).
/// Tabs and Icon Bar are hidden in the console.
pub const PER_INTERFACE_FIELDS: [(FieldId, &str); 8] = [
    (SETUP_FIELD_INPUT_HEIGHT, crate::interface_settings::INPUT_HEIGHT),
    (SETUP_FIELD_TTS, crate::interface_settings::TTS),
    (SETUP_FIELD_TTS_SPEAK_MODE, crate::interface_settings::TTS),
    (SETUP_FIELD_TEXT_REVEAL, crate::interface_settings::TEXT_REVEAL),
    (SETUP_FIELD_SCREEN_READER, crate::interface_settings::SCREEN_READER),
    (SETUP_FIELD_COLOR_OFFSET, crate::interface_settings::COLOR_OFFSET),
    (SETUP_FIELD_TABS, crate::interface_settings::TABS),
    (SETUP_FIELD_ICON_BAR, crate::interface_settings::ICON_BAR),
];

/// Whether `field` is a row kept per interface.
pub fn is_per_interface(field: FieldId) -> bool {
    PER_INTERFACE_FIELDS.iter().any(|(f, _)| *f == field)
}

/// Whether `field` is marked " [All]": a choice's chosen entry, or a number's label.
pub fn is_marked_all(state: &crate::popup::PopupState, field: FieldId) -> bool {
    match state.field(field) {
        Some(f) => match &f.kind {
            FieldKind::Select { options, selected_index } => {
                options.get(*selected_index).is_some_and(|o| crate::interface_settings::is_marked(&o.label))
            }
            _ => crate::interface_settings::is_marked(&f.label),
        },
        None => false,
    }
}

/// Mark `field` " [All]" (`on`) or take the mark off: a choice's chosen entry says it (and
/// no other entry does), a number's label does.
pub fn mark_all(state: &mut crate::popup::PopupState, field: FieldId, on: bool) {
    let Some(f) = state.field_mut(field) else { return };
    match &mut f.kind {
        FieldKind::Select { options, selected_index } => {
            let at = *selected_index;
            for (i, o) in options.iter_mut().enumerate() {
                o.label = crate::interface_settings::marked(&o.label, on && i == at);
            }
        }
        _ => f.label = crate::interface_settings::marked(&f.label, on),
    }
}

/// The settings marked " [All]" (`UpdateGlobalSettings.apply_all`), each once, in the order
/// of `PER_INTERFACE_FIELDS`.
pub fn apply_all_names(state: &crate::popup::PopupState) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (field, name) in PER_INTERFACE_FIELDS {
        if is_marked_all(state, field) && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// A value of `field` as it stands, to tell a key that changed it from one that didn't.
pub fn field_value(state: &crate::popup::PopupState, field: FieldId) -> Option<String> {
    match &state.field(field)?.kind {
        FieldKind::Select { options, selected_index } => options.get(*selected_index).map(|o| o.value.clone()),
        FieldKind::Number { value, .. } => Some(value.to_string()),
        _ => None,
    }
}

/// The Archiver options (`ArchiveChoice::OPTIONS`).
pub fn archive_options() -> Vec<SelectOption> {
    crate::interface_settings::ArchiveChoice::OPTIONS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect()
}

/// The Screen Reader options (`ScreenReaderChoice::OPTIONS`).
pub fn screen_reader_options() -> Vec<SelectOption> {
    crate::interface_settings::ScreenReaderChoice::OPTIONS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect()
}

/// TTS speak mode options (which lines to speak)
pub fn tts_speak_mode_options() -> Vec<SelectOption> {
    vec![
        SelectOption::new("all", "All"),
        SelectOption::new("limit", "Limit"),
    ]
}

/// Where the world tabs go (web/GUI/Android only; hidden in the console, kept so a Save
/// sends the shared value back unchanged): `TabsMode::OPTIONS`, the one list.
pub fn tabs_options() -> Vec<SelectOption> {
    crate::TabsMode::OPTIONS.iter().map(|(value, label)| SelectOption::new(*value, *label)).collect()
}

/// Icon bar visibility options (web/GUI/Android only)
pub fn icon_bar_options() -> Vec<SelectOption> {
    vec![
        SelectOption::new("none", "None"),
        SelectOption::new("app_tablet", "App/Tablet"),
        SelectOption::new("all", "All"),
    ]
}

/// Picture host options (the one list every UI shows, `PictureService::OPTIONS`)
pub fn picture_host_options() -> Vec<SelectOption> {
    crate::picture::PictureService::OPTIONS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect()
}

/// New-text indicator style options (the one list every UI shows, `NewIndicator::OPTIONS`),
/// the Custom entry shown as `current`'s scheme when it is one, else the first scheme
/// ("Custom (Teal)"): picking it, or Enter on it, opens the scheme picker
/// (glow_scheme.rs). The native GUI's pick is built from this too.
pub fn new_indicator_options(current: &str) -> Vec<SelectOption> {
    let custom = match crate::NewIndicator::from_name(current) {
        c @ crate::NewIndicator::Custom(_) => c,
        _ => crate::NewIndicator::Custom(0),
    };
    crate::NewIndicator::OPTIONS
        .iter()
        .map(|(v, l)| if *v == crate::NewIndicator::CUSTOM { SelectOption::new(custom.name(), custom.label()) } else { SelectOption::new(*v, *l) })
        .collect()
}

/// Which of `new_indicator_options(current)` is `current` (None when unknown).
pub fn new_indicator_index(current: &str) -> usize {
    let name = crate::NewIndicator::from_name(current).name();
    new_indicator_options(current).iter().position(|o| o.value == name).unwrap_or(0)
}

/// The Setup select rests on the Custom entry.
pub fn new_indicator_custom_picked(state: &crate::popup::PopupState) -> bool {
    state.get_selected(SETUP_FIELD_NEW_LINE_INDICATOR).is_some_and(crate::NewIndicator::is_custom_name)
}

/// Put `value` (a NewIndicator name) on the Setup select: a scheme takes the Custom entry
/// over, relabelled; any other value selects its own entry.
pub fn set_new_indicator_value(state: &mut crate::popup::PopupState, value: &str) {
    let indicator = crate::NewIndicator::from_name(value);
    let name = indicator.name();
    if let Some(FieldKind::Select { options, selected_index }) = state.field_mut(SETUP_FIELD_NEW_LINE_INDICATOR).map(|f| &mut f.kind) {
        if matches!(indicator, crate::NewIndicator::Custom(_)) {
            if let Some(entry) = options.iter_mut().find(|o| crate::NewIndicator::is_custom_name(&o.value)) {
                entry.value = name.clone();
                entry.label = indicator.label();
            }
        }
        if let Some(at) = options.iter().position(|o| o.value == name) {
            *selected_index = at;
        }
    }
}

/// Show Clock options (`ShowClock::options`): Off, On, and the Custom entry carrying
/// `current`'s format ("Custom (%H:%M:%S)") or bare. The native GUI's pick is built from the
/// same list.
pub fn show_clock_options(current: &str) -> Vec<SelectOption> {
    crate::interface_settings::ShowClock::options(current).into_iter().map(|(v, l)| SelectOption::new(v, l)).collect()
}

/// The Show Clock row, after Separator Style (both are the bar's), showing `current` (a
/// `ShowClock` name). Added to the popup `create_setup_popup` built, by both consoles -
/// not by an SSH console whose server sent no Show Clock (`App::show_clock_known`).
pub fn add_show_clock_field(def: &mut PopupDefinition, current: &str) {
    let options = show_clock_options(current);
    let name = crate::interface_settings::ShowClock::from_name(current).name();
    let idx = options.iter().position(|o| o.value == name).unwrap_or(0);
    let at = def.fields.iter().position(|f| f.id == SETUP_FIELD_SEPARATOR_STYLE).map_or(def.fields.len(), |i| i + 1);
    def.fields.insert(at, Field::new(SETUP_FIELD_SHOW_CLOCK, "Show Clock", FieldKind::select(options, idx)));
}

/// The Setup select rests on Show Clock's Custom entry (bare or with a format): Enter on
/// it asks for the format.
pub fn show_clock_custom_picked(state: &crate::popup::PopupState) -> bool {
    state.get_selected(SETUP_FIELD_SHOW_CLOCK).is_some_and(crate::interface_settings::ShowClock::is_custom_entry)
}

/// The Setup select rests on the bare Custom entry, which can't be saved: Save asks for the
/// format first. Stepping past it never asks (Text Reveal's rule).
pub fn show_clock_needs_format(state: &crate::popup::PopupState) -> bool {
    state.get_selected(SETUP_FIELD_SHOW_CLOCK) == Some(crate::interface_settings::ShowClock::CUSTOM)
}

/// Put `value` (a ShowClock name, or the bare Custom entry) on the Setup select: a format
/// takes the Custom entry over, relabelled; any other value selects its own entry. The
/// clock_format popup's OK (`custom:<format>`) and Cancel (the value before) both come here.
pub fn set_show_clock_value(state: &mut crate::popup::PopupState, value: &str) {
    use crate::interface_settings::ShowClock;
    let clock = ShowClock::parse(value);
    let name = match &clock {
        Some(c) => c.name(),
        None if ShowClock::is_custom_entry(value) => ShowClock::CUSTOM.to_string(),
        None => ShowClock::Off.name(),
    };
    if let Some(FieldKind::Select { options, selected_index }) = state.field_mut(SETUP_FIELD_SHOW_CLOCK).map(|f| &mut f.kind) {
        if let Some(c @ ShowClock::Custom(_)) = &clock {
            if let Some(entry) = options.iter_mut().find(|o| ShowClock::is_custom_entry(&o.value)) {
                entry.value = name.clone();
                entry.label = c.label();
            }
        }
        if let Some(at) = options.iter().position(|o| o.value == name) {
            *selected_index = at;
        }
    }
}

/// Separator-bar style options (the one list every UI shows, `SeparatorStyle::OPTIONS`)
pub fn separator_style_options() -> Vec<SelectOption> {
    crate::SeparatorStyle::OPTIONS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect()
}

/// Create the setup popup definition with current values
#[allow(clippy::too_many_arguments)]
pub fn create_setup_popup(
    more_mode: bool,
    spell_check: bool,
    temp_convert: bool,
    world_switching: &str,
    debug: bool,
    input_height: i64,
    gui_theme: &str,
    editor_side: &str,
    zwj_enabled: bool,
    new_indicator: &str,
    tts_mode: &str,
    tts_speak_mode: &str,
    tts_voice: &str,
    scrollback: bool,
    log_input: bool,
    wrapspace: i64,
    keyboard_always_visible: bool,
    tabs: &str,
    icon_bar: &str,
    picture_host: &str,
    clear_input_on_send: bool,
    text_reveal: &str,
    separator_style: &str,
) -> PopupDefinition {
    let world_switching_idx = if world_switching == "alphabetical" { 1 } else { 0 };
    let gui_theme_idx = theme_options(gui_theme).iter().position(|o| o.value == gui_theme).unwrap_or(0);
    let editor_side_idx = if editor_side == "right" { 1 } else { 0 };
    let text_reveal_idx = text_reveal_index(text_reveal);
    let tts_engine_idx = tts_engine_index(tts_mode, tts_voice);
    let tts_speak_mode_idx = if tts_speak_mode == "limit" { 1 } else { 0 };
    let tabs_idx = tabs_options().iter().position(|o| o.value == tabs).or_else(|| tabs_options().iter().position(|o| o.value == "none")).unwrap_or(0);
    let icon_bar_idx = icon_bar_options().iter().position(|o| o.value == icon_bar).unwrap_or(1);
    let picture_host_idx = picture_host_options().iter().position(|o| o.value == picture_host).unwrap_or(0);
    let separator_style_idx = separator_style_options().iter().position(|o| o.value == separator_style).unwrap_or(0);
    let new_indicator_idx = new_indicator_index(new_indicator);
    let archive = crate::interface_settings::ArchiveChoice::of(scrollback, log_input);
    let archive_idx = crate::interface_settings::ArchiveChoice::OPTIONS.iter().position(|(v, _)| *v == archive.name()).unwrap_or(0);

    let mut def = PopupDefinition::new(PopupId("setup"), "Setup")
        .with_field(Field::new(
            SETUP_FIELD_MORE_MODE,
            "More Mode",
            FieldKind::toggle(more_mode),
        ))
        .with_field(Field::new(
            SETUP_FIELD_SPELL_CHECK,
            "Spell Check",
            FieldKind::toggle(spell_check),
        ))
        .with_field(Field::new(
            SETUP_FIELD_TEMP_CONVERT,
            "Temp Convert",
            FieldKind::toggle(temp_convert),
        ))
        .with_field(Field::new(
            SETUP_FIELD_WORLD_SWITCHING,
            "World Switching",
            FieldKind::select(world_switching_options(), world_switching_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_DEBUG,
            "Debug Mode",
            FieldKind::toggle(debug),
        ))
        .with_field(Field::new(
            SETUP_FIELD_INPUT_HEIGHT,
            "Input Height",
            FieldKind::number(input_height),
        ))
        .with_field(Field::new(
            SETUP_FIELD_CLEAR_INPUT,
            "Clear Input on Send",
            FieldKind::toggle(clear_input_on_send),
        ))
        .with_field(Field::new(
            SETUP_FIELD_GUI_THEME,
            "GUI Theme",
            FieldKind::select(theme_options(gui_theme), gui_theme_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_EDITOR_SIDE,
            "Editor Side",
            FieldKind::select(editor_side_options(), editor_side_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_ZWJ,
            "ZWJ Sequence",
            FieldKind::toggle(zwj_enabled),
        ))
        .with_field(Field::new(
            SETUP_FIELD_NEW_LINE_INDICATOR,
            "New Indicator",
            FieldKind::select(new_indicator_options(new_indicator), new_indicator_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_TEXT_REVEAL,
            "Text Reveal",
            FieldKind::select(text_reveal_options(text_reveal), text_reveal_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_KEYBOARD_VISIBLE,
            "Keyboard Visible",
            FieldKind::toggle(keyboard_always_visible),
        ))
        .with_field(Field::new(
            SETUP_FIELD_TTS,
            "TTS Engine",
            FieldKind::select(tts_engine_options(tts_voice), tts_engine_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_TTS_SPEAK_MODE,
            "Speak Mode",
            FieldKind::select(tts_speak_mode_options(), tts_speak_mode_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_SCROLLBACK,
            "Archiver",
            FieldKind::select(archive_options(), archive_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_WRAPSPACE,
            "Wrap Space",
            FieldKind::number_range(wrapspace, 0, 20),
        ))
        .with_field(Field::new(
            SETUP_FIELD_TABS,
            "Tabs",
            FieldKind::select(tabs_options(), tabs_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_ICON_BAR,
            "Icon Bar",
            FieldKind::select(icon_bar_options(), icon_bar_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_PICTURE_HOST,
            "Picture Host",
            FieldKind::select(picture_host_options(), picture_host_idx),
        ))
        .with_field(Field::new(
            SETUP_FIELD_SEPARATOR_STYLE,
            "Separator Style",
            FieldKind::select(separator_style_options(), separator_style_idx),
        ))
        .with_button(Button::new(SETUP_BTN_CANCEL, "Cancel").with_shortcut('C'))
        .with_button(Button::new(SETUP_BTN_SAVE, "Save").primary().with_shortcut('S'))
        .with_layout(PopupLayout {
            label_width: 19,
            min_width: 40,
            // Wide enough on an 80-column terminal for the longest Picture Host
            // choice; the popup is only as wide as its widest field needs.
            max_width_percent: 80,
            center_horizontal: true,
            // Top-aligned (matches world_selector.rs) so the popup's height budget reserves
            // the separator+input rows at the bottom instead of centering blind to them —
            // this popup has 19 fields and can otherwise size/position itself to overlap
            // the input pane on a short terminal.
            center_vertical: false,
            modal: true,
            buttons_right_align: true,
            blank_line_before_list: false,
            tab_buttons_only: false,
            anchor_bottom_left: false,
            anchor_x: 0,
        })
        .with_help(setup_help_text());

    update_setup_visibility_def(&mut def);

    def
}

/// The Screen Reader row, after Text Reveal (which Screen Reader mode turns off): this
/// console's own mode and "tell the MUDs" (MTTS) as one select. Added to the popup
/// `create_setup_popup` built, by both consoles.
pub fn add_screen_reader_fields(def: &mut PopupDefinition, choice: crate::interface_settings::ScreenReaderChoice) {
    let at = def.fields.iter().position(|f| f.id == SETUP_FIELD_TEXT_REVEAL).map_or(def.fields.len(), |i| i + 1);
    let idx = crate::interface_settings::ScreenReaderChoice::OPTIONS.iter().position(|(v, _)| *v == choice.name()).unwrap_or(0);
    def.fields.insert(at, Field::new(SETUP_FIELD_SCREEN_READER, "Screen Reader", FieldKind::select(screen_reader_options(), idx)));
}

/// The Color Offset row (`Settings::color_offset_percent`), after Wrap Space. Added to the
/// popup `create_setup_popup` built, by both consoles.
pub fn add_color_offset_field(def: &mut PopupDefinition, percent: u8) {
    let at = def.fields.iter().position(|f| f.id == SETUP_FIELD_WRAPSPACE).map_or(def.fields.len(), |i| i + 1);
    def.fields.insert(at, Field::new(SETUP_FIELD_COLOR_OFFSET, "Color Offset", FieldKind::number_range(percent.min(100) as i64, 0, 100)));
}

/// The Status Line row (`Settings::status_panel`), after ZWJ Sequence. Added to the popup
/// `create_setup_popup` built, by both consoles.
pub fn add_status_line_field(def: &mut PopupDefinition, on: bool) {
    let at = def.fields.iter().position(|f| f.id == SETUP_FIELD_ZWJ).map_or(def.fields.len(), |i| i + 1);
    def.fields.insert(at, Field::new(SETUP_FIELD_STATUS_LINE, "Status Line", FieldKind::toggle(on)));
}

/// The Preferred Interface row, after Separator Style: the interfaces this machine can
/// start in (`clientconf::offered`, "only provide which options are available"), showing
/// `shown`. Added to the popup `create_setup_popup` built, by both consoles; its Save
/// writes client.dat only when the choice was changed (`clientconf::save_preference`).
pub fn add_preferred_interface_field(def: &mut PopupDefinition, offered: &[crate::clientconf::Interface], shown: crate::clientconf::Interface) {
    let options: Vec<SelectOption> = offered.iter().map(|i| SelectOption::new(i.name(), i.label())).collect();
    let idx = offered.iter().position(|i| *i == shown).unwrap_or(0);
    let at = def.fields.iter().position(|f| f.id == SETUP_FIELD_SEPARATOR_STYLE).map_or(def.fields.len(), |i| i + 1);
    def.fields.insert(at, Field::new(SETUP_FIELD_PREFERRED_INTERFACE, "Preferred Interface", FieldKind::select(options, idx)));
}

/// The Import button (Import Settings), for the master console (a remote console has no
/// `/import`, as its `/menu` has no Import Settings).
pub fn add_import_button(def: &mut PopupDefinition) {
    // Left-aligned buttons draw in the order they're defined: first is before the "?".
    def.buttons.insert(0, Button::new(SETUP_BTN_IMPORT, "Import").left_align().with_shortcut('I'));
    // Room for both groups with a gap between: at 40 "[ ? ]" touched "[Cancel]".
    def.layout.min_width = def.layout.min_width.max(44);
}

/// The rows Setup hides from the start (used at creation time, before a `PopupState`
/// wraps it).
fn update_setup_visibility_def(def: &mut PopupDefinition) {
    // Only what acts in a console: these are the web page's and the GUI's. Hidden rather
    // than left out, so Save sends their values back unchanged.
    for id in CONSOLE_HIDDEN_FIELDS {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = false;
        }
    }
}

/// Settings the console's `/setup` (and the SSH console's) doesn't show: they have no
/// effect on a console.
pub const CONSOLE_HIDDEN_FIELDS: [FieldId; 4] =
    [SETUP_FIELD_GUI_THEME, SETUP_FIELD_KEYBOARD_VISIBLE, SETUP_FIELD_TABS, SETUP_FIELD_ICON_BAR];

/// Help text for the Setup popup
fn setup_help_text() -> Vec<String> {
    vec![
        "Setup - Global Settings",
        "",
        "Import (button): copy settings, theme and",
        "  keybindings from another Clay (/import). Setup",
        "  closes first; the import replaces what it shows.",
        "",
        "More Mode: Pauses output when a full screen of text",
        "  arrives. Press Tab to release one page, Esc+J to",
        "  release all. Keeps you from missing important text.",
        "",
        "Spell Check: Underlines misspelled words as you type.",
        "  Press Ctrl+Q for spelling suggestions.",
        "",
        "Temp Convert: Automatically converts Fahrenheit temps",
        "  in MUD output to Celsius (shown in parentheses).",
        "",
        "World Switching: Controls Up/Down world switch order.",
        "  'Unseen First' prioritizes worlds with new activity.",
        "  'Alphabetical' cycles worlds in name order.",
        "",
        "Debug Mode: Enables debug logging to ~/.clay/debug.log.",
        "",
        "Input Height: Number of input lines visible (1-10).",
        "",
        "Clear Input on Send: Off (TinyFugue's default), each",
        "  line you send stays in the input area above the",
        "  next one until it scrolls off the top; Ctrl+L",
        "  clears them. On, Enter clears the input area.",
        "  Phones always clear. TF's %cleardone.",
        "",
        "Editor Side: Which side the split-screen editor opens.",
        "",
        "ZWJ Sequence: For terminals that support combined",
        "  emoji (ZWJ). If unsupported, enabling this shows",
        "  two separate emoji instead of one combined one.",
        "",
        "Status Line: Show the stats a game sends (HP, mana...",
        "  over GMCP or MSDP) above the bar, in every interface",
        "  (the GUIs' Status Panel). Off hides them for every",
        "  world; Edit World has a switch for one world.",
        "",
        "New Indicator: How text that arrived while you were",
        "  in another world is marked. Character: a green ▶",
        "  in front of each line. Background: a green glow",
        "  behind its first 4 characters, fading to the",
        "  theme's background. Custom: the same glow in",
        "  another colour; press Enter on it to pick one of",
        "  ten. None: not marked. Leaving the world or Ctrl+L",
        "  clears the marks, in any style.",
        "",
        "Text Reveal: Type newly arrived lines, and the screen a",
        "  world switch shows, onto the screen behind a glitching",
        "  cursor (Slow 30, Normal 60, Fast 120, Super Fast 240",
        "  characters a second, or Custom: press Enter on it to",
        "  type the number; a wrapped line's rows together). New",
        "  Only asks for a number the same way, but types on only",
        "  text not shown yet: a switch draws what you saw before",
        "  whole.",
        "  Only how the console draws them: scrolling and paging",
        "  are unchanged. Each interface keeps its own.",
        "",
        "TTS Engine: This console's text-to-speech for MUD",
        "  output, and its voice. Each interface keeps its own,",
        "  set in its Settings.",
        "  Off: disabled. Local: uses espeak/say subprocess.",
        "  Edge: Microsoft Edge neural TTS (needs internet).",
        "  Kokoro -- af_heart: the Kokoro neural voice, offline;",
        "  needs /tts install once (230 MB in ~/.clay/tts); not",
        "  in the static Linux console build. Kokoro -- Custom:",
        "  press Enter on it to pick any of Kokoro's 54 voices",
        "  (one download holds them all; /tts voices lists them).",
        "  The web page and the Android app speak with the",
        "  device's own voice.",
        "  Use /say <text> to speak manually when TTS is off.",
        "",
        "Screen Reader: Enable Locally: new lines are read out",
        "  once as they appear, Text Reveal is off and this",
        "  console's TTS stays quiet (each interface keeps its",
        "  own). Broadcast to MUD: tell the games you use a",
        "  screen reader (MTTS), so a game can send simpler",
        "  text - one setting for every interface, at the next",
        "  connect. Both, or Off.",
        "",
        "Archiver: World Output saves all world output",
        "  to ~/.clay/scrollback.db for permanent storage.",
        "  Enables /recall -D <pattern> to search the archive",
        "  and pg-up past the top of the scrollback buffer.",
        "  Changes take effect on next restart or /reload.",
        "  World Output and Input also writes your typed",
        "  commands to the per-world log file (if Log is on",
        "  for that world); /recall -i works either way. Off",
        "  by default.",
        "",
        "Wrap Space: Number of spaces to hang-indent wrapped",
        "  continuation lines of long MUD output (0 = off).",
        "  Like TinyFugue's wrapspace, but defaults to 0.",
        "",
        "Picture Host: Where Share Picture uploads a picture",
        "  (dragged onto the terminal or window, or chosen from",
        "  the menu in the web/GUI/Android UI); its link goes",
        "  into the input line. '+ URL Short' runs the link",
        "  through /url's shortening. '(2d)': tmpfiles.org",
        "  deletes it after 2 days. Uploads are public. 'Off'",
        "  turns picture uploads off.",
        "",
        "Separator Style: How the console draws the bar above",
        "  the input. Clay: gaps as spaces on the status bar",
        "  colour, the look of the GUIs and the web page.",
        "  TinyFugue: gaps filled with underscores on the",
        "  terminal background. One setting for every",
        "  interface; only a console's bar changes.",
        "",
        "Show Clock: The clock at the right end of the bar,",
        "  in every interface. Off (the default): none. On:",
        "  Clay's 12-hour clock (or TF's %clock_format, once",
        "  a script sets one). Custom: your own format, as the",
        "  date command takes it (date +%H:%M:%S); press Enter",
        "  on it to type one, such as %H:%M:%S, %I:%M %p or",
        "  %a %b %e %R. A format that isn't one is refused.",
        "  One setting for every interface.",
        "",
        "Preferred Interface: What Clay starts in on this",
        "  machine when the command line names none (a bare",
        "  `clay`): TUI (this console), GUI or Web GUI - only",
        "  those this machine can run are offered. Started",
        "  where it can't run, Clay takes one that can.",
        "  `--console` and `--gui` still choose. Kept on this",
        "  machine (client.dat), never on a server.",
        "",
        "[All]: Input Height, TTS Engine, Speak Mode, Text",
        "  Reveal, Screen Reader and Color Offset are each",
        "  interface's own. Ctrl+Left/Right changes one and",
        "  marks it \" [All]\"; Ctrl+Space marks it (or takes",
        "  the mark off) as it is. Save then sets it for every",
        "  interface: the GUIs, browsers and phones too. A",
        "  change without Ctrl takes the mark off.",
    ].into_iter().map(|s| s.to_string()).collect()
}

/// A Setup popup at the defaults but for its Text Reveal, for the prompt's tests.
#[cfg(test)]
pub fn create_setup_popup_for_test(text_reveal: &str) -> PopupDefinition {
    create_setup_popup(
        true, true, false, "unseen_first",
        false, 3, "dark", "left", false,
        "none", "off", "words", "af_heart", false, false, 0, true, "none", "app_tablet", "catbox", false,
        text_reveal, "web",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::PopupState;

    /// The Text Reveal select: Custom and New Only are the last entries, bare until a
    /// number is chosen, then the value itself, relabelled; Cancel's restore selects a
    /// preset again.
    #[test]
    fn the_text_reveal_select_shows_a_custom_value_on_its_custom_entry() {
        let names: Vec<String> = text_reveal_options("fast").iter().map(|o| o.value.clone()).collect();
        assert_eq!(names, ["off", "slow", "normal", "fast", "superfast", "custom", "new"]);
        assert_eq!(text_reveal_index("fast"), 3);
        assert_eq!(text_reveal_index("nonsense"), 0);
        let custom = text_reveal_options("custom:150");
        assert_eq!((custom[5].value.as_str(), custom[5].label.as_str()), ("custom:150", "Custom (150)"));
        assert_eq!((custom[6].value.as_str(), custom[6].label.as_str()), ("new", "New Only"));
        assert_eq!(text_reveal_index("custom:150"), 5);
        assert_eq!(text_reveal_index("custom:0"), 0, "out of range is Off");
        let new_only = text_reveal_options("new:90");
        assert_eq!((new_only[5].value.as_str(), new_only[5].label.as_str()), ("custom", "Custom"));
        assert_eq!((new_only[6].value.as_str(), new_only[6].label.as_str()), ("new:90", "New Only (90)"));
        assert_eq!(text_reveal_index("new:90"), 6);

        let mut state = PopupState::new(create_setup_popup_for_test("normal"));
        assert_eq!(text_reveal_speed_picked(&state), None);
        set_text_reveal_value(&mut state, "new:40");
        assert_eq!(state.get_selected(SETUP_FIELD_TEXT_REVEAL), Some("new:40"));
        assert_eq!(text_reveal_speed_picked(&state), Some("new"));
        set_text_reveal_value(&mut state, "custom:75");
        assert_eq!(state.get_selected(SETUP_FIELD_TEXT_REVEAL), Some("custom:75"));
        assert_eq!(text_reveal_speed_picked(&state), Some("custom"));
        let label = match &state.field(SETUP_FIELD_TEXT_REVEAL).unwrap().kind {
            FieldKind::Select { options, selected_index } => options[*selected_index].label.clone(),
            _ => unreachable!(),
        };
        assert_eq!(label, "Custom (75)");
        set_text_reveal_value(&mut state, "slow");
        assert_eq!(state.get_selected(SETUP_FIELD_TEXT_REVEAL), Some("slow"));
        // Cycling onto the Custom entry again offers the kept number.
        set_text_reveal_value(&mut state, "custom:75");
        assert_eq!(state.get_selected(SETUP_FIELD_TEXT_REVEAL), Some("custom:75"));
    }

    #[test]
    fn test_setup_popup_creation() {
        let def = create_setup_popup(
            true, true, false, "unseen_first",
            false, 3, "dark", "left", false,
            "none", "off", "words", "af_heart", false, false, 0, true, "none", "app_tablet", "catbox", false,
            "off", "web",
        );
        let state = PopupState::new(def);

        assert_eq!(state.definition.id, PopupId("setup"));
        assert_eq!(state.definition.title, "Setup");
        assert_eq!(state.definition.fields.len(), 21);
        assert_eq!(state.definition.buttons.len(), 3); // ?, Cancel, Save
    }

    /// Archiver is one select over the archive and Log Input (user request
    /// 2026-12-04), and Debug reads "Debug Mode".
    #[test]
    fn archive_output_is_one_select_of_the_two_settings() {
        let open = |scrollback: bool, log_input: bool| PopupState::new(create_setup_popup(
            true, true, false, "unseen_first",
            false, 3, "dark", "left", false,
            "none", "off", "words", "af_heart", scrollback, log_input, 0, true, "none", "app_tablet", "catbox", false,
            "off", "web",
        ));
        let state = open(true, true);
        let labels: Vec<&str> = state.definition.fields.iter().map(|f| f.label.as_str()).collect();
        assert!(labels.contains(&"Archiver") && labels.contains(&"Debug Mode"), "{labels:?}");
        assert!(!labels.iter().any(|l| *l == "Log Input" || *l == "Archive Input/Output" || *l == "Debug"), "{labels:?}");
        for ((scrollback, log_input), want) in [((false, false), "off"), ((false, true), "off"), ((true, false), "output"), ((true, true), "output_input")] {
            assert_eq!(open(scrollback, log_input).get_selected(SETUP_FIELD_SCROLLBACK), Some(want));
        }
        let field = state.definition.fields.iter().find(|f| f.id == SETUP_FIELD_SCROLLBACK).unwrap();
        let FieldKind::Select { options, .. } = &field.kind else { panic!("Archiver is a select") };
        let shown: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(shown, ["Off", "World Output", "World Output and Input"]);
    }

    #[test]
    fn the_master_consoles_import_button_comes_before_the_help_button() {
        let mut def = create_setup_popup(
            true, true, false, "unseen_first",
            false, 3, "dark", "left", false,
            "none", "off", "words", "af_heart", false, false, 0, true, "none", "app_tablet", "catbox", false,
            "off", "web",
        );
        add_import_button(&mut def);
        let left: Vec<&str> = def.buttons.iter().filter(|b| b.left_align).map(|b| b.label.as_str()).collect();
        assert_eq!(left, ["Import", "?"], "left-aligned buttons draw in this order");
        let right: Vec<&str> = def.buttons.iter().filter(|b| !b.left_align).map(|b| b.label.as_str()).collect();
        assert_eq!(right, ["Cancel", "Save"]);
        assert!(def.layout.min_width >= 44, "room for both groups with a gap");
    }

    /// Every Picture Host choice is drawn whole on an 80-column terminal, tall enough to
    /// show every field or so short the fields scroll (a scroll bar takes a column).
    #[test]
    fn every_picture_host_choice_fits_an_80_column_console() {
        use ratatui::{backend::TestBackend, Terminal};
        for height in [45, 20] {
            for (value, label) in crate::picture::PictureService::OPTIONS {
                let mut def = create_setup_popup(
                    true, true, false, "unseen_first",
                    false, 3, "dark", "left", false,
                    "none", "off", "words", "af_heart", false, false, 0, true, "none", "app_tablet", value, false,
                    "off", "web",
                );
                add_import_button(&mut def);
                let mut state = PopupState::new(def);
                state.visible = true;
                state.select_field(SETUP_FIELD_PICTURE_HOST);
                let mut terminal = Terminal::new(TestBackend::new(80, height)).unwrap();
                terminal
                    .draw(|f| crate::popup::console_renderer::render_popup(f, &mut state, &crate::encoding::Theme::Dark))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let rows: Vec<String> = (0..height)
                    .map(|y| (0..80).map(|x| buffer[(x, y)].symbol().to_string()).collect())
                    .collect();
                let row = rows.iter().find(|r| r.contains("Picture Host:")).expect("the Picture Host row");
                assert!(row.contains(&format!("[ {} ]", label)), "{label:?} cut off at height {height}: {row:?}");
            }
        }
    }

    /// The web page's and the GUI's settings are hidden in a console, but still hold the
    /// values Save sends back.
    #[test]
    fn a_console_hides_what_only_the_gui_and_web_use() {
        let def = create_setup_popup(
            true, false, true, "alphabetical",
            true, 5, "light", "left", true,
            "background", "edge", "sentences", "bm_george", true, false, 4, false, "top", "all", "sxcu+short", true,
            "fast", "tinyfugue",
        );
        for id in CONSOLE_HIDDEN_FIELDS {
            assert!(!def.get_field(id).unwrap().visible, "{id:?} shown in the console");
        }
        let state = PopupState::new(def);
        assert_eq!(state.get_selected(SETUP_FIELD_GUI_THEME), Some("light"));
        assert_eq!(state.get_bool(SETUP_FIELD_KEYBOARD_VISIBLE), Some(false));
        assert_eq!(state.get_selected(SETUP_FIELD_TABS), Some("top"));
        assert_eq!(state.get_selected(SETUP_FIELD_ICON_BAR), Some("all"));
        // Separator Style acts on a console only, but is one global setting shown in
        // every interface (user ruling 2026-10-27).
        assert!(state.definition.get_field(SETUP_FIELD_SEPARATOR_STYLE).unwrap().visible, "Separator Style hidden in the console");
        assert_eq!(state.get_selected(SETUP_FIELD_SEPARATOR_STYLE), Some("tinyfugue"));
        let help = setup_help_text().join("\n");
        assert!(help.contains("Separator Style:"), "the console's help lacks Separator Style");
        for gone in ["GUI Theme:", "Keyboard Visible:", "Tabs:", "Icon Bar:", "Console only"] {
            assert!(!help.contains(gone), "the console's help still has {gone:?}");
        }
    }

    #[test]
    fn test_setup_popup_values() {
        let def = create_setup_popup(
            true, false, true, "alphabetical",
            true, 5, "light", "left", true,
            "background", "edge", "sentences", "bm_george", true, false, 4, false, "top", "all", "sxcu+short", true,
            "fast", "tinyfugue",
        );
        let state = PopupState::new(def);

        assert_eq!(state.get_selected(SETUP_FIELD_TTS), Some("edge"));
        // The voice rides on TTS Engine's Custom entry, where Kokoro is offered at all.
        let voice = if crate::kokoro::build_can_load() { "bm_george" } else { crate::kokoro::DEFAULT_VOICE };
        assert_eq!(tts_engine_choice(&state), ("edge".to_string(), voice.to_string()));
        assert_eq!(state.get_bool(SETUP_FIELD_MORE_MODE), Some(true));
        assert_eq!(state.get_bool(SETUP_FIELD_SPELL_CHECK), Some(false));
        assert_eq!(state.get_bool(SETUP_FIELD_TEMP_CONVERT), Some(true));
        assert_eq!(state.get_selected(SETUP_FIELD_WORLD_SWITCHING), Some("alphabetical"));
        assert_eq!(state.get_bool(SETUP_FIELD_DEBUG), Some(true));
        assert_eq!(state.get_number(SETUP_FIELD_INPUT_HEIGHT), Some(5));
        assert_eq!(state.get_selected(SETUP_FIELD_GUI_THEME), Some("light"));
        assert_eq!(state.get_bool(SETUP_FIELD_ZWJ), Some(true));
        assert_eq!(state.get_number(SETUP_FIELD_WRAPSPACE), Some(4));
        assert_eq!(state.get_bool(SETUP_FIELD_KEYBOARD_VISIBLE), Some(false));
        assert_eq!(state.get_selected(SETUP_FIELD_TABS), Some("top"));
        assert_eq!(state.get_selected(SETUP_FIELD_ICON_BAR), Some("all"));
        assert_eq!(state.get_selected(SETUP_FIELD_PICTURE_HOST), Some("sxcu+short"));
        assert_eq!(state.get_bool(SETUP_FIELD_CLEAR_INPUT), Some(true));
        assert_eq!(state.get_selected(SETUP_FIELD_TEXT_REVEAL), Some("fast"));
        assert_eq!(state.get_selected(SETUP_FIELD_SEPARATOR_STYLE), Some("tinyfugue"));
    }

    /// New Indicator is a select of `NewIndicator::OPTIONS`, None first (the default); its
    /// value is read back by name, and an unknown saved value shows as None.
    #[test]
    fn the_new_indicator_choices_are_the_enums_options_none_first() {
        let values: Vec<String> = new_indicator_options("none").iter().map(|o| o.value.clone()).collect();
        assert_eq!(values, ["none", "character", "background", "custom:teal"]);
        let custom = new_indicator_options("custom:red");
        assert_eq!((custom[3].value.as_str(), custom[3].label.as_str()), ("custom:red", "Custom (Red)"));
        let labels: Vec<String> = new_indicator_options("none").iter().map(|o| o.label.clone()).collect();
        assert_eq!(labels, ["None", "Character", "Background", "Custom (Teal)"], "one word each (user request)");
        assert_eq!(new_indicator_index("custom:red"), 3);
        assert_eq!(crate::NewIndicator::default().name(), "none");
        let def = create_setup_popup_for_test("off");
        assert_eq!(PopupState::new(def).get_selected(SETUP_FIELD_NEW_LINE_INDICATOR), Some("none"));
        let def = create_setup_popup(
            true, false, true, "alphabetical",
            true, 5, "light", "left", true,
            "background", "edge", "sentences", "bm_george", true, false, 4, false, "top", "all", "sxcu+short", true,
            "fast", "tinyfugue",
        );
        assert_eq!(PopupState::new(def).get_selected(SETUP_FIELD_NEW_LINE_INDICATOR), Some("background"));
        let def = create_setup_popup(
            true, false, true, "alphabetical",
            true, 5, "light", "left", true,
            "plaid", "edge", "sentences", "bm_george", true, false, 4, false, "top", "all", "sxcu+short", true,
            "fast", "tinyfugue",
        );
        assert_eq!(PopupState::new(def).get_selected(SETUP_FIELD_NEW_LINE_INDICATOR), Some("none"));
        let help = setup_help_text().join("\n");
        assert!(help.contains("Background:") && help.contains("Character:") && help.contains("Custom:"), "the help names every style");
    }

    /// Kokoro's entries are offered only where the build can load it (not the static musl
    /// console); a Kokoro setting there reads as Local, the engine that spoke.
    #[test]
    fn kokoro_is_offered_only_where_it_can_speak() {
        let values: Vec<String> = tts_engine_options("af_heart").iter().map(|o| o.value.clone()).collect();
        assert_eq!(values.iter().any(|v| v.starts_with("kokoro:")), crate::kokoro::build_can_load());
        let local = values.iter().position(|v| v == "local").unwrap();
        let kokoro_at = tts_engine_index("kokoro", "af_heart");
        if crate::kokoro::build_can_load() {
            assert_eq!(values[kokoro_at], "kokoro:af_heart");
        } else {
            assert_eq!(kokoro_at, local);
        }
        assert_eq!(tts_engine_index("edge", "af_heart"), values.iter().position(|v| v == "edge").unwrap());
    }

    /// TTS Engine's voice window puts its choice on the Custom entry, which carries it
    /// through a switch to another engine.
    #[test]
    fn the_voice_window_puts_its_voice_on_the_custom_entry() {
        if !crate::kokoro::build_can_load() {
            return;
        }
        let mut state = PopupState::new(create_setup_popup_for_test("off"));
        set_tts_engine_voice(&mut state, "bm_george");
        assert_eq!(state.get_selected(SETUP_FIELD_TTS), Some("kokoro:bm_george"));
        assert_eq!(tts_engine_choice(&state), ("kokoro".to_string(), "bm_george".to_string()));
        let labels: Vec<String> = match &state.field(SETUP_FIELD_TTS).unwrap().kind {
            FieldKind::Select { options, .. } => options.iter().map(|o| o.label.clone()).collect(),
            _ => unreachable!(),
        };
        assert_eq!(labels, ["Off", "Local", "Edge", "Kokoro -- af_heart", "Kokoro -- bm_george"]);
        // Off, the voice still carried.
        if let Some(FieldKind::Select { selected_index, .. }) = state.field_mut(SETUP_FIELD_TTS).map(|f| &mut f.kind) {
            *selected_index = 0;
        }
        assert_eq!(tts_engine_choice(&state), ("off".to_string(), "bm_george".to_string()));
        set_tts_engine_voice(&mut state, "af_heart");
        assert_eq!(state.get_selected(SETUP_FIELD_TTS), Some("kokoro:af_heart"));
        assert!(tts_engine_custom_picked(&state) == false);
    }

    /// " [All]": a marked choice says it on its chosen entry only, a number on its label,
    /// and the marked rows are named once each (TTS Engine and Speak Mode are one).
    #[test]
    fn the_all_mark_is_on_the_chosen_entry_and_named_once() {
        let mut state = PopupState::new(create_setup_popup_for_test("off"));
        assert!(apply_all_names(&state).is_empty());
        mark_all(&mut state, SETUP_FIELD_TTS, true);
        mark_all(&mut state, SETUP_FIELD_TTS_SPEAK_MODE, true);
        mark_all(&mut state, SETUP_FIELD_INPUT_HEIGHT, true);
        assert_eq!(apply_all_names(&state), ["input_height", "tts"]);
        let tts_labels = |state: &PopupState| match &state.field(SETUP_FIELD_TTS).unwrap().kind {
            FieldKind::Select { options, .. } => options.iter().filter(|o| crate::interface_settings::is_marked(&o.label)).count(),
            _ => unreachable!(),
        };
        assert_eq!(tts_labels(&state), 1);
        assert_eq!(state.field(SETUP_FIELD_INPUT_HEIGHT).unwrap().label, "Input Height [All]");
        // Marked again: still one mark. Off: none, and the value is untouched.
        mark_all(&mut state, SETUP_FIELD_TTS, true);
        assert_eq!(tts_labels(&state), 1);
        mark_all(&mut state, SETUP_FIELD_TTS, false);
        mark_all(&mut state, SETUP_FIELD_TTS_SPEAK_MODE, false);
        assert_eq!(tts_labels(&state), 0);
        assert_eq!(apply_all_names(&state), ["input_height"]);
        assert!(is_per_interface(SETUP_FIELD_COLOR_OFFSET) && !is_per_interface(SETUP_FIELD_MORE_MODE));
    }

    /// The Separator Style choices are `SeparatorStyle::OPTIONS`, Clay first (the default),
    /// and an unknown saved value shows as Web.
    #[test]
    fn the_separator_style_choices_are_the_enums_options_web_first() {
        let values: Vec<String> = separator_style_options().iter().map(|o| o.value.clone()).collect();
        assert_eq!(values, ["web", "tinyfugue"]);
        assert_eq!(crate::SeparatorStyle::default().name(), "web");
        let def = create_setup_popup_for_test("off");
        assert_eq!(PopupState::new(def).get_selected(SETUP_FIELD_SEPARATOR_STYLE), Some("web"));
    }
}
