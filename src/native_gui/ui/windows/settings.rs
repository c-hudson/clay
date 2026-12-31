//! The Settings window (app.js `openSettingsPopup`): General, Web, Font and Server tabs and
//! one Save, plus the sidebar's links to the Theme, Keybind and Action editors.
//! - Server (windows/server.rs) and General's Preferred Interface are this machine's
//!   (src/clientconf.rs): Save writes them to its client.dat, never to the server.
//! - It edits a copy of the settings and sends it back with one `UpdateGlobalSettings`
//!   (the password is never in that copy: blank means unchanged, as app.js sends it).
//! - The Font tab previews on the main window as it goes; Cancel puts the saved font
//!   back.
//! - The Web tab's checks are the console's (`validate_web_settings`), so the three
//!   interfaces block the same saves with the same words.

use gpui::{
    AnimationExt, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, SharedString, SpringAnimation, SpringConfig, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div, prelude::*, px, relative,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::select::SelectEvent;
use gpui_component::slider::{Slider, SliderEvent, SliderState};

use super::MainEvent;
use crate::native_gui::ui::ClayView;
use crate::native_gui::ui::assets::icon;
use crate::native_gui::ui::dialogs::{self, DialogEvent, Host};
use crate::native_gui::ui::kit::{Btn, Kit, Pick};
use crate::interface_settings::{Bar, bar_places};
use crate::native_gui::core::client;
use crate::websocket::{GlobalSettingsMsg, WsMessage};

/// A switch of the General tab: its label, its state, and how to flip it.
type Toggle = (&'static str, bool, fn(&mut GlobalSettingsMsg));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    General,
    Web,
    Font,
    /// This machine's default server (windows/server.rs).
    Server,
}

impl Tab {
    /// `/setup`, `/web`, `/font` and the menu's names for them.
    pub fn from_name(name: &str) -> Tab {
        match name {
            "web" => Tab::Web,
            "font" => Tab::Font,
            "server" => Tab::Server,
            _ => Tab::General,
        }
    }

    /// The panel's title.
    fn title(self) -> &'static str {
        match self {
            Tab::General => "General",
            Tab::Web => "Web",
            Tab::Font => "Font",
            Tab::Server => "Remote Server",
        }
    }

    /// The word under the sidebar's icon: "Remote" for the Remote Server panel, which has
    /// the room for its whole name (user request 2026-12-04).
    fn tile(self) -> &'static str {
        match self {
            Tab::Server => "Remote",
            tab => tab.title(),
        }
    }
}

/// app.js `FONT_FAMILIES`: (value, label), read out of the web client.
pub fn font_families() -> Vec<(String, String)> {
    let js = crate::http::WEB_APP_JS;
    let Some(start) = js.find("const FONT_FAMILIES = [") else { return Vec::new() };
    let body = &js[start..];
    let body = &body[..body.find("];").unwrap_or(body.len())];
    body.lines()
        .filter_map(|l| {
            let l = l.trim();
            let l = l.strip_prefix("['")?;
            let (value, rest) = l.split_once("', '")?;
            let label = rest.split_once("']")?.0;
            Some((value.to_string(), label.to_string()))
        })
        .collect()
}

/// A stepper's value: (min, max, step) and how it's shown.
fn step(v: f32, by: f32, (min, max): (f32, f32)) -> f32 {
    ((v + by) * 10.0).round().clamp(min * 10.0, max * 10.0) / 10.0
}

struct Fields {
    custom_port: Entity<InputState>,
    web_path: Entity<InputState>,
    remote_lines: Entity<InputState>,
    allow_list: Entity<InputState>,
    password: Entity<InputState>,
    cert_file: Entity<InputState>,
    key_file: Entity<InputState>,
    auth_key: Entity<InputState>,
}

pub struct SettingsView {
    main: WeakEntity<ClayView>,
    focus: FocusHandle,
    tab: Tab,
    /// The settings as edited (the font ones also previewed on the main window). Its
    /// shared font fields hold this GUI's own fonts on this OS while the window is open
    /// (src/font_profile.rs); Save puts them back as its profile.
    edit: GlobalSettingsMsg,
    /// The shared fonts as the server sent them, to send back unchanged.
    shared_font: crate::font_profile::FontProfile,
    /// The fonts the Font tab opened with, and whether they were this GUI's own: an
    /// unchanged Font tab doesn't give it a profile.
    shown_font: crate::font_profile::FontProfile,
    had_own_font: bool,
    world_switch: Pick,
    theme: Pick,
    /// TTS Engine (`tts::engine`): the engine and Kokoro's voice in one pick. Picking its
    /// Custom entry opens the voice window (`dialogs::small::TtsVoice`).
    tts: Pick,
    /// The TTS Engine value before the Custom entry was picked, which the window's Cancel
    /// restores; and the voice the Custom entry carries.
    tts_before: String,
    tts_voice: String,
    speak: Pick,
    /// Screen Reader (`interface_settings::ScreenReaderChoice`): this GUI's own mode and
    /// "tell the MUDs" in one pick; `None` from a server before the mode.
    screen_reader: Option<Pick>,
    /// Settings' " [All]" on what isn't a pick (`interface_settings` names): the Color
    /// Offset and Input height steppers, and the Font tab. A pick keeps its own mark.
    marks: std::collections::BTreeSet<&'static str>,
    tabs: Pick,
    icon_bar: Pick,
    /// What the Tabs and Icon Bar picks showed when this window opened, or last took from
    /// a drag in the main window (`follow_bar_places`).
    tabs_opened: String,
    icon_bar_opened: String,
    picture_host: Pick,
    /// Archiver (`interface_settings::ArchiveChoice`): the archive and Log Input in
    /// one pick (two switches until 2026-12-04).
    archive: Pick,
    /// The console's separator bar: one global setting, shown here too (user ruling
    /// 2026-10-27).
    separator: Pick,
    /// New Indicator's style (`setup::new_indicator_options`); a toggle until 2026-10-28.
    /// Picking its Custom entry opens the scheme picker (`dialogs::small::GlowScheme`).
    new_indicator: Pick,
    /// The New Indicator value before the Custom entry was picked, which the picker's
    /// Cancel restores.
    indicator_before: String,
    text_reveal: Pick,
    /// The Text Reveal value before Custom was picked, which the prompt's Cancel restores.
    reveal_before: String,
    /// Show Clock (`interface_settings::ShowClock`): Off, On or Custom, whose format its
    /// Custom entry asks for (`dialogs::small::ClockFormat`); `None` from a server before it.
    show_clock: Option<Pick>,
    /// The Show Clock value before Custom was picked, which the prompt's Cancel restores.
    clock_before: String,
    port_mode: Pick,
    custom_cert: Pick,
    /// Preferred Interface (src/clientconf.rs): the interfaces this machine can start in,
    /// and what it showed - Save writes client.dat only when that was changed.
    preferred: Pick,
    preferred_shown: crate::clientconf::Interface,
    /// The Server tab (windows/server.rs) and why its Save failed.
    server: super::server::ServerForm,
    server_error: Option<String>,
    transparency: Entity<SliderState>,
    fields: Fields,
    fonts: Vec<(String, String, bool)>,
    advanced: bool,
    error: Option<String>,
    saved: bool,
    stack: dialogs::Stack,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(main: WeakEntity<ClayView>, edit: GlobalSettingsMsg, tab: Tab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut edit = edit;
        let key = crate::font_profile::native_key();
        let shared_font = edit.shared_font();
        let had_own_font = edit.has_own_font(key);
        let shown_font = edit.font_for(key);
        edit.put_shared_font(&shown_font);
        let text = |v: String, ph: &str, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).default_value(v).placeholder(ph))
        };
        let port_mode = if !edit.http_enabled { "disabled" } else if edit.http_port == 9000 { "9000" } else { "custom" };
        // A custom cert the server has but whose paths it didn't send shows "Configured".
        let configured = |path: &str| if edit.tls_configured && path.is_empty() { "Configured" } else { "" };
        // This GUI's own text-to-speech (the server keeps one per interface).
        let tts = edit.tts_for(crate::font_profile::native_key());
        let fields = Fields {
            custom_port: text(edit.http_port.to_string(), "", window, cx),
            web_path: text(edit.web_path.clone(), "clay", window, cx),
            remote_lines: text(edit.remote_initial_lines.to_string(), "", window, cx),
            allow_list: text(edit.ws_allow_list.clone(), "192.168.*, *.example.com", window, cx),
            password: text(String::new(), if edit.ws_password_set { "Set - leave blank to keep" } else { "" }, window, cx),
            cert_file: text(edit.ws_cert_file.clone(), if configured(&edit.ws_cert_file).is_empty() { "/path/to/cert.pem" } else { "Configured" }, window, cx),
            key_file: text(edit.ws_key_file.clone(), if configured(&edit.ws_key_file).is_empty() { "/path/to/key.pem" } else { "Configured" }, window, cx),
            auth_key: text(edit.auth_key.clone(), "", window, cx),
        };
        let mut subs = Vec::new();
        for f in [&fields.custom_port, &fields.remote_lines, &fields.password, &fields.cert_file, &fields.key_file] {
            subs.push(cx.subscribe(f, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.error = this.web_problem(cx).0;
                    cx.notify();
                }
            }));
        }
        let transparency = cx.new(|_| SliderState::new().min(30.0).max(100.0).step(1.0).default_value((edit.gui_transparency * 100.0).round().clamp(30.0, 100.0)));
        subs.push(cx.subscribe(&transparency, |this, _, ev: &SliderEvent, cx| {
            if let SliderEvent::Change(v) = ev {
                this.edit.gui_transparency = v.start() / 100.0;
                // Live, on every window, as the WebView GUI's slider does; closing without
                // Save puts it back.
                this.preview(cx);
                cx.notify();
            }
        }));
        if let Some(m) = main.upgrade() {
            subs.push(cx.subscribe_in(&m, window, |this, m, ev: &MainEvent, window, cx| {
                // A new auth key (Regen, or another client's): the read-only box follows.
                // So do Tabs and Icon Bar after a drag to another edge, if untouched here.
                if let MainEvent::Settings = ev {
                    let now = m.read(cx).session.core.settings.as_ref().map(|s| {
                        (s.auth_key.clone(), client::bar_place(s, Bar::Tabs), client::bar_place(s, Bar::IconBar))
                    });
                    if let Some((key, tabs, icon_bar)) = now {
                        this.edit.auth_key = key;
                        this.follow_bar_places(tabs, icon_bar, window, cx);
                    }
                }
                cx.notify();
            }));
        }
        let installed: std::collections::HashSet<String> = cx.text_system().all_font_names().into_iter().map(|n| n.to_lowercase()).collect();
        let mut fonts: Vec<(String, String, bool)> = font_families()
            .into_iter()
            .map(|(v, l)| {
                let ok = v.is_empty() || v.eq_ignore_ascii_case("monospace") || v == "JetBrains Mono" || installed.contains(&v.to_lowercase());
                (v, l, ok)
            })
            .filter(|(v, _, ok)| *ok || *v == edit.font_name)
            .collect();
        if !edit.font_name.is_empty() && !fonts.iter().any(|(v, _, _)| *v == edit.font_name) {
            let ok = installed.contains(&edit.font_name.to_lowercase());
            fonts.push((edit.font_name.clone(), edit.font_name.clone(), ok));
        }
        // Closed without Save, however it was closed (the OS's close button too): the
        // main window's font goes back.
        subs.push(cx.on_release(|this, cx| {
            if !this.saved {
                let _ = this.main.update(cx, |v, cx| v.preview_settings(None, cx));
            }
        }));
        let advanced = edit.web_font_line_height != 1.2 || edit.web_font_letter_spacing != 0.0 || edit.web_font_word_spacing != 0.0;
        // New Indicator: picking its Custom entry opens the scheme picker.
        let indicator_value = crate::NewIndicator::from_wire(&edit.new_indicator, edit.new_line_indicator).name();
        let new_indicator = Self::indicator_pick(&indicator_value, window, cx);
        subs.push(cx.subscribe_in(&new_indicator.state, window, |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| this.new_indicator_changed(window, cx)));
        // Text Reveal: this GUI's own value; picking its Custom entry asks for the number.
        let reveal_value = edit.text_reveal_profiles.get(key).cloned().unwrap_or_else(|| "off".to_string());
        let text_reveal = Self::reveal_pick(&reveal_value, window, cx);
        let preferred_shown = crate::clientconf::shown_preference(&crate::clientconf::ClientConf::load());
        let offered: Vec<(&str, &str)> = crate::clientconf::offered().into_iter().map(|i| (i.name(), i.label())).collect();
        let preferred = Pick::new(&offered, preferred_shown.name(), window, cx);
        let server = super::server::ServerForm::new(window, cx);
        subs.push(cx.subscribe_in(&text_reveal.state, window, |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| this.text_reveal_changed(window, cx)));
        // TTS Engine: picking its Custom entry opens the voice window.
        let tts_value = crate::tts::engine::value(tts.mode, &tts.voice);
        let tts_pick = Self::tts_pick(tts.mode, &tts.voice, window, cx);
        subs.push(cx.subscribe_in(&tts_pick.state, window, |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| this.tts_engine_changed(window, cx)));
        let screen_reader = edit.screen_reader_profiles.is_some().then(|| {
            let choice = crate::interface_settings::ScreenReaderChoice::of(edit.screen_reader_for(key), edit.announce_screen_reader);
            Pick::new(&crate::interface_settings::ScreenReaderChoice::OPTIONS, choice.name(), window, cx)
        });
        // Show Clock: picking its Custom entry asks for the format.
        let clock_value = edit.show_clock.as_deref().map(|v| crate::interface_settings::ShowClock::from_name(v).name());
        let show_clock = clock_value.as_deref().map(|v| Self::clock_pick(v, window, cx));
        if let Some(pick) = &show_clock {
            subs.push(cx.subscribe_in(&pick.state, window, |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| this.show_clock_changed(window, cx)));
        }
        let v = Self {
            world_switch: Pick::new(&[("Unseen First", "Unseen First"), ("Alphabetical", "Alphabetical")], &edit.world_switch_mode, window, cx),
            theme: {
                let themes = crate::theme::picker_themes(&edit.gui_theme);
                let themes: Vec<(&str, &str)> = themes.iter().map(|(n, l)| (n.as_str(), l.as_str())).collect();
                Pick::new(&themes, &edit.gui_theme, window, cx)
            },
            tts: tts_pick,
            tts_before: tts_value,
            tts_voice: crate::kokoro::normalize_voice(&tts.voice),
            screen_reader,
            marks: Default::default(),
            speak: Pick::new(&[("all", "All"), ("limit", "Limit")], tts.speak_mode.name(), window, cx),
            // This window's own tab location (user ruling 2026-11-01); a server before the
            // per-interface split keeps only None/Top/Bottom, so only those are offered there.
            tabs: Pick::new(bar_places(Bar::Tabs, edit.tabs_profiles.is_some()), &client::bar_place(&edit, Bar::Tabs), window, cx),
            // This window's own icon bar place (user request 2026-11-04); a server before
            // the per-interface split keeps only which interfaces show it, so only Top and
            // None are offered there.
            icon_bar: Pick::new(bar_places(Bar::IconBar, edit.icon_bar_profiles.is_some()), &client::bar_place(&edit, Bar::IconBar), window, cx),
            tabs_opened: client::bar_place(&edit, Bar::Tabs),
            icon_bar_opened: client::bar_place(&edit, Bar::IconBar),
            picture_host: Pick::new(crate::picture::PictureService::OPTIONS, &edit.picture_host, window, cx),
            archive: Pick::new(
                &crate::interface_settings::ArchiveChoice::OPTIONS,
                crate::interface_settings::ArchiveChoice::of(edit.scrollback_enabled, edit.log_input_enabled).name(),
                window,
                cx,
            ),
            separator: Pick::new(crate::SeparatorStyle::OPTIONS, if edit.separator_style.is_empty() { "web" } else { edit.separator_style.as_str() }, window, cx),
            new_indicator,
            indicator_before: indicator_value,
            text_reveal,
            reveal_before: reveal_value,
            show_clock,
            clock_before: clock_value.unwrap_or_default(),
            port_mode: Pick::new(&[("disabled", "Disabled"), ("9000", "9000"), ("custom", "Custom")], port_mode, window, cx),
            custom_cert: Pick::new(&[("no", "No"), ("yes", "Yes")], if edit.tls_configured { "yes" } else { "no" }, window, cx),
            preferred,
            preferred_shown,
            server,
            server_error: None,
            main,
            focus: cx.focus_handle(),
            tab,
            edit,
            shared_font,
            shown_font,
            had_own_font,
            transparency,
            fields,
            fonts,
            advanced,
            error: None,
            saved: false,
            stack: Default::default(),
            _subs: subs,
        };
        // " [All]" (user request 2026-12-03): a choice made with Ctrl (Cmd on a Mac) held on a
        // setting kept per interface marks it, so Save sets it for every interface; a choice
        // made without takes the mark off.
        let picks: [fn(&mut Self) -> Option<&mut Pick>; 6] = [
            |v| Some(&mut v.tts),
            |v| Some(&mut v.speak),
            |v| Some(&mut v.tabs),
            |v| Some(&mut v.icon_bar),
            |v| Some(&mut v.text_reveal),
            |v| v.screen_reader.as_mut(),
        ];
        let mut v = v;
        for which in picks {
            let Some(state) = which(&mut v).map(|p| p.state.clone()) else { continue };
            v._subs.push(cx.subscribe_in(&state, window, move |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                let held = all_held(window.modifiers());
                if let Some(p) = which(this) {
                    p.set_marked(held, window, cx);
                }
                cx.notify();
            }));
        }
        v.preview(cx);
        v
    }

    /// Mark `name` " [All]" when the click that changed it had Ctrl (Cmd) held, else take
    /// the mark off.
    fn note_all(&mut self, name: Option<&'static str>, modifiers: gpui::Modifiers) {
        if let Some(name) = name {
            if all_held(modifiers) {
                self.marks.insert(name);
            } else {
                self.marks.remove(name);
            }
        }
    }

    /// The settings marked " [All]" (`UpdateGlobalSettings.apply_all`).
    fn apply_all(&self) -> Vec<String> {
        use crate::interface_settings as is;
        let mut names: Vec<String> = Vec::new();
        let mut add = |n: &str| {
            if !names.iter().any(|m| m == n) {
                names.push(n.to_string());
            }
        };
        if self.tts.is_marked() || self.speak.is_marked() {
            add(is::TTS);
        }
        if self.tabs.is_marked() {
            add(is::TABS);
        }
        if self.icon_bar.is_marked() {
            add(is::ICON_BAR);
        }
        if self.text_reveal.is_marked() {
            add(is::TEXT_REVEAL);
        }
        if self.screen_reader.as_ref().is_some_and(|p| p.is_marked()) {
            add(is::SCREEN_READER);
        }
        for n in &self.marks {
            add(n);
        }
        names
    }

    /// `/setup`, `/web`, `/font` again while the window is open.
    pub fn show(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    fn text(&self, f: &Entity<InputState>, cx: &App) -> String {
        f.read(cx).value().to_string()
    }

    /// The Text Reveal pick, from the console's list (`setup::text_reveal_options`, so the
    /// two never differ): a custom value sits on its Custom entry as "Custom (n)".
    fn reveal_pick(value: &str, window: &mut Window, cx: &mut Context<Self>) -> Pick {
        let options = crate::popup::definitions::setup::text_reveal_options(value);
        let options: Vec<(&str, &str)> = options.iter().map(|o| (o.value.as_str(), o.label.as_str())).collect();
        Pick::new(&options, &crate::TextReveal::from_name(value).name(), window, cx)
    }

    fn indicator_pick(value: &str, window: &mut Window, cx: &mut Context<Self>) -> Pick {
        let options = crate::popup::definitions::setup::new_indicator_options(value);
        let options: Vec<(&str, &str)> = options.iter().map(|o| (o.value.as_str(), o.label.as_str())).collect();
        Pick::new(&options, &crate::NewIndicator::from_name(value).name(), window, cx)
    }

    /// Put `value` on the New Indicator pick (its Custom entry relabelled), asking nothing.
    fn set_indicator_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = crate::NewIndicator::from_name(value).name();
        let options = crate::popup::definitions::setup::new_indicator_options(&name);
        let options: Vec<(&str, &str)> = options.iter().map(|o| (o.value.as_str(), o.label.as_str())).collect();
        self.new_indicator.replace(&options, &name, window, cx);
        self.indicator_before = name;
        cx.notify();
    }

    /// The user picked a New Indicator entry: the Custom one opens the scheme picker (the
    /// console's glow_scheme popup, app.js `showGlowSchemeDialog`), whose choice goes on the
    /// pick, and whose Cancel puts back the entry before.
    /// A bar dragged to another edge (user request 2026-12-07) while this window is open:
    /// its pick follows while it still shows what this window opened with, so a later Save
    /// doesn't put the old place back. A pick changed (or marked " [All]") here wins.
    fn follow_bar_places(&mut self, tabs: String, icon_bar: String, window: &mut Window, cx: &mut Context<Self>) {
        let has = (self.edit.tabs_profiles.is_some(), self.edit.icon_bar_profiles.is_some());
        for (bar, now, has_profiles) in [(Bar::Tabs, tabs, has.0), (Bar::IconBar, icon_bar, has.1)] {
            let (pick, opened) = match bar {
                Bar::Tabs => (&mut self.tabs, &mut self.tabs_opened),
                Bar::IconBar => (&mut self.icon_bar, &mut self.icon_bar_opened),
            };
            if *opened == now || pick.is_marked() || pick.value(cx) != *opened {
                continue;
            }
            pick.replace(bar_places(bar, has_profiles), &now, window, cx);
            *opened = now;
        }
    }

    fn new_indicator_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.new_indicator.value(cx);
        if !crate::NewIndicator::is_custom_name(&value) {
            self.indicator_before = value;
            return;
        }
        let current = match crate::NewIndicator::from_name(&value) {
            crate::NewIndicator::Custom(i) => i as usize,
            _ => 0,
        };
        let previous = self.indicator_before.clone();
        let me = cx.weak_entity();
        let ok = {
            let me = me.clone();
            move |i: usize, window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |s, cx| s.set_indicator_value(&crate::NewIndicator::Custom(i as u8).name(), window, cx));
            }
        };
        let cancel = move |window: &mut Window, cx: &mut App| {
            let _ = me.update(cx, |s, cx| s.set_indicator_value(&previous, window, cx));
        };
        let main = self.main.clone();
        let d = cx.new(|cx| dialogs::small::GlowScheme::new(main, current, Box::new(ok), Box::new(cancel), cx));
        dialogs::open(self, dialogs::Kind::GlowScheme, d, window, cx);
    }

    /// The TTS Engine pick (`tts::engine::options`), on `mode` with `voice`, its Custom entry
    /// carrying `voice`.
    fn tts_pick(mode: crate::tts::TtsMode, voice: &str, window: &mut Window, cx: &mut Context<Self>) -> Pick {
        let options = crate::tts::engine::options(voice, crate::kokoro::build_can_load());
        let at = crate::tts::engine::index(&options, mode, voice);
        let value = options[at].0.clone();
        let options: Vec<(&str, &str)> = options.iter().map(|(v, l)| (v.as_str(), l.as_str())).collect();
        Pick::new(&options, &value, window, cx)
    }

    /// Put `value` on the TTS Engine pick, its Custom entry carrying `voice`, asking nothing.
    fn set_tts_value(&mut self, value: &str, voice: &str, window: &mut Window, cx: &mut Context<Self>) {
        let options = crate::tts::engine::options(voice, crate::kokoro::build_can_load());
        let options: Vec<(&str, &str)> = options.iter().map(|(v, l)| (v.as_str(), l.as_str())).collect();
        self.tts.replace(&options, value, window, cx);
        self.tts_before = value.to_string();
        self.tts_voice = crate::kokoro::normalize_voice(voice);
        cx.notify();
    }

    /// The user picked a TTS Engine entry: the Custom one opens the voice window (the
    /// console's tts_voice popup, app.js `showTtsVoiceDialog`), whose choice goes on the
    /// pick, and whose Cancel puts back the entry before.
    fn tts_engine_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.tts.value(cx);
        if !crate::tts::engine::is_custom(&value) {
            if let (_, Some(voice)) = crate::tts::engine::parse(&value) {
                self.tts_voice = voice;
            }
            self.tts_before = value;
            return;
        }
        let previous = self.tts_before.clone();
        let carried = self.tts_voice.clone();
        let me = cx.weak_entity();
        let ok = {
            let me = me.clone();
            move |voice: String, window: &mut Window, cx: &mut App| {
                let value = crate::tts::engine::value(crate::tts::TtsMode::Kokoro, &voice);
                let _ = me.update(cx, |s, cx| s.set_tts_value(&value, &voice, window, cx));
            }
        };
        let cancel = {
            let carried = carried.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |s, cx| s.set_tts_value(&previous, &carried, window, cx));
            }
        };
        let main = self.main.clone();
        let d = cx.new(|cx| dialogs::small::TtsVoice::new(main, &carried, Box::new(ok), Box::new(cancel), cx));
        dialogs::open(self, dialogs::Kind::TtsVoice, d, window, cx);
    }

    /// Put `value` on the Text Reveal pick, asking nothing.
    fn set_reveal_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = crate::TextReveal::from_name(value).name();
        let options = crate::popup::definitions::setup::text_reveal_options(&name);
        let options: Vec<(&str, &str)> = options.iter().map(|o| (o.value.as_str(), o.label.as_str())).collect();
        self.text_reveal.replace(&options, &name, window, cx);
        self.reveal_before = name;
        cx.notify();
    }

    /// The user picked a Text Reveal entry. Custom or New Only - bare, or a value picked
    /// again to change it - asks for the number (the console's reveal_speed popup, app.js
    /// `showRevealSpeedDialog`): the prompt's OK puts `custom:<n>` / `new:<n>` on the
    /// pick, its Cancel the entry before.
    fn text_reveal_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.text_reveal.value(cx);
        let Some(entry) = crate::TextReveal::speed_entry(&value) else {
            self.reveal_before = value;
            return;
        };
        let previous = self.reveal_before.clone();
        let current = crate::TextReveal::from_name(&value).typed_cps();
        let me = cx.weak_entity();
        let ok = {
            let me = me.clone();
            move |cps: u32, window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |s, cx| s.set_reveal_value(&crate::TextReveal::with_speed(entry, cps).name(), window, cx));
            }
        };
        let cancel = move |window: &mut Window, cx: &mut App| {
            let _ = me.update(cx, |s, cx| s.set_reveal_value(&previous, window, cx));
        };
        let main = self.main.clone();
        let d = cx.new(|cx| dialogs::small::RevealSpeed::new(main, entry, current, Box::new(ok), Box::new(cancel), window, cx));
        dialogs::open(self, dialogs::Kind::RevealSpeed, d, window, cx);
    }

    /// The Show Clock pick (`setup::show_clock_options`, the console's list): a custom value
    /// sits on its Custom entry as "Custom (<format>)".
    fn clock_pick(value: &str, window: &mut Window, cx: &mut Context<Self>) -> Pick {
        let options = crate::popup::definitions::setup::show_clock_options(value);
        let options: Vec<(&str, &str)> = options.iter().map(|o| (o.value.as_str(), o.label.as_str())).collect();
        Pick::new(&options, &crate::interface_settings::ShowClock::from_name(value).name(), window, cx)
    }

    /// Put `value` on the Show Clock pick, asking nothing.
    fn set_clock_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = crate::interface_settings::ShowClock::from_name(value).name();
        let options = crate::popup::definitions::setup::show_clock_options(&name);
        let options: Vec<(&str, &str)> = options.iter().map(|o| (o.value.as_str(), o.label.as_str())).collect();
        if let Some(pick) = &mut self.show_clock {
            pick.replace(&options, &name, window, cx);
        }
        self.clock_before = name;
        cx.notify();
    }

    /// The user picked a Show Clock entry. Custom - bare, or carrying a format, picked again
    /// to change it - asks for the format (the console's clock_format popup, app.js
    /// `showClockFormatDialog`): the prompt's OK puts `custom:<format>` on the pick, its
    /// Cancel the entry before.
    fn show_clock_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::interface_settings::ShowClock;
        let Some(value) = self.show_clock.as_ref().map(|p| p.value(cx)) else { return };
        if !ShowClock::is_custom_entry(&value) {
            self.clock_before = value;
            return;
        }
        let previous = self.clock_before.clone();
        let current = ShowClock::from_name(&value).format().map(str::to_string);
        let me = cx.weak_entity();
        let ok = {
            let me = me.clone();
            move |format: String, window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |s, cx| s.set_clock_value(&ShowClock::Custom(format.clone()).name(), window, cx));
            }
        };
        let cancel = move |window: &mut Window, cx: &mut App| {
            let _ = me.update(cx, |s, cx| s.set_clock_value(&previous, window, cx));
        };
        let main = self.main.clone();
        let d = cx.new(|cx| dialogs::small::ClockFormat::new(main, current.as_deref(), Box::new(ok), Box::new(cancel), window, cx));
        dialogs::open(self, dialogs::Kind::ClockFormat, d, window, cx);
    }

    /// What the Web tab says, and whether Save is blocked.
    fn web_problem(&self, cx: &App) -> (Option<String>, bool) {
        let f = &self.fields;
        let custom = self.custom_cert.value(cx) == "yes";
        let mut cert = self.text(&f.cert_file, cx);
        let mut key = self.text(&f.key_file, cx);
        // Configured but not sent: present, not missing (app.js updateWebValidationMessage).
        if cert.is_empty() && self.edit.tls_configured && self.edit.ws_cert_file.is_empty() {
            cert = "(configured)".into();
        }
        if key.is_empty() && self.edit.tls_configured && self.edit.ws_key_file.is_empty() {
            key = "(configured)".into();
        }
        let password = self.text(&f.password, cx);
        let password = if password.is_empty() && self.edit.ws_password_set { "(unchanged)".to_string() } else { password };
        let v = crate::popup::definitions::web::validate_web_settings(
            &self.port_mode.value(cx),
            &self.text(&f.custom_port, cx),
            &password,
            custom,
            &cert,
            &key,
            &self.text(&f.allow_list, cx),
            &self.text(&f.remote_lines, cx),
        );
        (v.message.map(|m| m.to_string()), v.blocks_save)
    }

    /// Show the font and Transparency as edited.
    /// Weight's − and +: the previous or next weight the chosen font comes in.
    fn step_weight(&mut self, up: bool) {
        let weights = crate::native_gui::ui::fonts::weights_of(&self.edit.font_name);
        self.edit.web_font_weight = crate::font_profile::step_weight(self.edit.web_font_weight, &weights, up);
    }

    fn preview(&self, cx: &mut Context<Self>) {
        let mut edit = self.edit.clone();
        let font = edit.shared_font();
        edit.set_font_for(crate::font_profile::native_key(), font);
        let _ = self.main.update(cx, |v, cx| v.preview_settings(Some(edit), cx));
    }

    /// This machine's half of Save (src/clientconf.rs): the Server tab and Preferred
    /// Interface to client.dat. `Err` keeps the window open on the Server tab.
    fn save_this_machine(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.server.save(cx)?;
        if let Some(chosen) = crate::clientconf::Interface::from_name(&self.preferred.value(cx)) {
            let mut conf = crate::clientconf::ClientConf::load();
            if crate::clientconf::save_preference(&mut conf, self.preferred_shown, chosen) {
                conf.save()?;
            }
        }
        Ok(())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.save_this_machine(cx) {
            self.server_error = Some(e);
            self.tab = Tab::Server;
            cx.notify();
            return;
        }
        let multiuser = self.main.upgrade().is_some_and(|m| m.read(cx).session.core.is_multiuser());
        let (problem, blocks) = self.web_problem(cx);
        if !multiuser && blocks {
            self.error = problem;
            self.tab = Tab::Web;
            cx.notify();
            return;
        }
        let mut s = self.edit.clone();
        // The Font tab's values are this GUI's own fonts; the shared ones go back as sent.
        let edited = s.shared_font();
        s.put_shared_font(&self.shared_font);
        if self.had_own_font || edited != self.shown_font {
            s.set_font_for(crate::font_profile::native_key(), edited);
        }
        s.world_switch_mode = self.world_switch.value(cx);
        s.gui_theme = self.theme.value(cx);
        // This GUI's own text-to-speech (each interface keeps its own): TTS Engine's mode,
        // and its voice or the one its Custom entry carries.
        let (mode, voice) = crate::tts::engine::parse(&self.tts.value(cx));
        let voice = voice.unwrap_or_else(|| self.tts_voice.clone());
        let tts = crate::tts::TtsProfile::from_names(mode.name(), &self.speak.value(cx), &voice);
        s.set_tts_for(crate::font_profile::native_key(), &tts);
        // Screen Reader: this GUI's own mode (once it has one, or changes it: merely saving
        // doesn't make one, which would stop the screen-reader detection turning it on) and
        // "tell the MUDs".
        if let Some(pick) = &self.screen_reader {
            let choice = crate::interface_settings::ScreenReaderChoice::from_name(&pick.value(cx));
            let key = crate::font_profile::native_key();
            let has_own = s.screen_reader_profiles.as_ref().is_some_and(|m| m.contains_key(key));
            if has_own || choice.local() != s.screen_reader_for(key) {
                s.set_screen_reader_for(key, choice.local());
            }
            s.announce_screen_reader = choice.mud();
        }
        s.set_tabs_for(crate::font_profile::native_key(), &self.tabs.value(cx));
        s.set_icon_bar_for(crate::font_profile::native_key(), &self.icon_bar.value(cx), true);
        s.picture_host = self.picture_host.value(cx);
        // Archiver: the archive and Log Input (Off leaves Log Input as it is).
        (s.scrollback_enabled, s.log_input_enabled) =
            crate::interface_settings::ArchiveChoice::from_name(&self.archive.value(cx)).settings(s.log_input_enabled);
        s.separator_style = self.separator.value(cx);
        // Show Clock, as the pick has it (always a whole value: Custom's Cancel puts the one
        // before back), for a server that keeps it.
        if let Some(clock) = self.show_clock.as_ref().and_then(|p| crate::interface_settings::ShowClock::parse(&p.value(cx))) {
            s.show_clock = Some(clock.name());
        }
        // The style by name, and the bool an older server reads (`settings_update`).
        s.new_indicator = crate::NewIndicator::from_name(&self.new_indicator.value(cx)).name();
        s.new_line_indicator = crate::NewIndicator::from_name(&s.new_indicator).is_on();
        s.text_reveal_profiles.insert(crate::font_profile::native_key().to_string(), self.text_reveal.value(cx));
        let rows = super::super::input_view::input_height_of(&s).clamp(1, 15);
        super::super::input_view::set_input_height(&mut s, rows);
        s.color_offset_percent = s.color_offset_percent.min(100);
        s.wrapspace = s.wrapspace.min(20);
        let mut password = String::new();
        if !multiuser {
            let f = &self.fields;
            let port_mode = self.port_mode.value(cx);
            s.http_enabled = port_mode != "disabled";
            s.http_port = if port_mode == "custom" { self.text(&f.custom_port, cx).trim().parse().unwrap_or(9000) } else { 9000 };
            s.web_path = self.text(&f.web_path, cx).trim_matches('/').chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
            s.ws_allow_list = self.text(&f.allow_list, cx);
            let custom = self.custom_cert.value(cx) == "yes";
            s.ws_cert_file = if custom { self.text(&f.cert_file, cx) } else { String::new() };
            s.ws_key_file = if custom { self.text(&f.key_file, cx) } else { String::new() };
            s.remote_initial_lines = self.text(&f.remote_lines, cx).trim().parse::<i64>().map_or(100, |n| n.clamp(10, 5000) as u16);
            password = self.text(&f.password, cx);
        }
        // " [All]": the marked settings go out for every interface. Input height is sent for
        // every device class (and the console) here; the server spreads the rest.
        let apply_all = self.apply_all();
        if apply_all.iter().any(|n| n == crate::interface_settings::INPUT_HEIGHT) && s.input_height_desktop > 0 {
            let h = super::super::input_view::input_height_of(&s);
            s.input_height = h;
            s.input_height_phone = h;
            s.input_height_tablet = h;
            s.input_height_desktop = h;
        }
        if apply_all.iter().any(|n| n == crate::interface_settings::FONT) && s.font_profiles.is_some() {
            let key = crate::font_profile::native_key();
            let own = s.font_for(key);
            s.set_font_for(key, own);
        }
        let mut msg = crate::native_gui::core::client::settings_update(&s);
        if let WsMessage::UpdateGlobalSettings { ws_password, apply_all: all, .. } = &mut msg {
            // Blank means unchanged (clearing it is console-only).
            *ws_password = password;
            *all = apply_all;
        }
        self.saved = true;
        let _ = self.main.update(cx, |v, cx| {
            // The preview stays until the server's answer replaces it.
            v.keep_preview_until_settings(cx);
            v.send_message(msg, cx);
        });
        let _ = window;
        cx.emit(DialogEvent::Close);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(DialogEvent::Close);
    }

    /// Import Settings (General; the menu used to have it): this window closes first, as
    /// Cancel does - an import replaces these settings, so its values would be stale and
    /// a Save after it would put the old ones back - and the main window shows the Import
    /// dialog (a dialog there is opened with that window, hence `later`).
    fn import(&mut self, cx: &mut Context<Self>) {
        let _ = self.main.update(cx, |v, cx| {
            v.later(
                |v, window, cx| {
                    window.activate_window();
                    v.open_surface("import", window, cx);
                },
                cx,
            )
        });
        cx.emit(DialogEvent::Close);
    }

    fn help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = match self.tab {
            Tab::General => "setup",
            Tab::Web => "web",
            Tab::Font => "font",
            Tab::Server => "server",
        };
        let main = self.main.clone();
        dialogs::open_help(self, main, key, window, cx);
    }

    fn open_dialog(&mut self, which: &str, window: &mut Window, cx: &mut Context<Self>) {
        let main = self.main.clone();
        match which {
            "modify-key" => {
                let d = cx.new(|cx| dialogs::web::ModifyKey::new(main, cx));
                dialogs::open(self, dialogs::Kind::ModifyKey, d, window, cx);
            }
            _ => {
                let d = cx.new(|cx| dialogs::web::RemoteAccess::new(main, cx));
                dialogs::open(self, dialogs::Kind::RemoteAccess, d, window, cx);
            }
        }
    }

    fn stepper(&self, k: &Kit, id: &'static str, value: String, minus: fn(&mut Self), plus: fn(&mut Self), cx: &mut Context<Self>) -> gpui::AnyElement {
        self.stepper_all(k, id, None, value, minus, plus, cx)
    }

    /// A stepper for a setting kept per interface (`all`, an `interface_settings` name): a
    /// step with Ctrl (Cmd) held marks it " [All]", one without takes the mark off.
    #[allow(clippy::too_many_arguments)]
    fn stepper_all(&self, k: &Kit, id: &'static str, all: Option<&'static str>, value: String, minus: fn(&mut Self), plus: fn(&mut Self), cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = &k.t;
        let value = match all {
            Some(name) if self.marks.contains(name) => format!("{value}{}", crate::interface_settings::ALL_SUFFIX),
            _ => value,
        };
        let btn = |id: (&'static str, usize), label: &'static str, f: fn(&mut Self), cx: &mut Context<Self>| {
            let (hover, fg) = (t.hover, t.fg);
            div()
                .id(id)
                .size(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .bg(t.surface)
                .text_color(t.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(fg))
                .child(label)
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _w, cx| {
                    f(this);
                    this.note_all(all, ev.modifiers());
                    this.preview(cx);
                    cx.notify();
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(btn((id, 0), "−", minus, cx))
            // A word (the weight's name) gets room for the longest, so + stays put as the
            // word changes; a number keeps the narrow box.
            .child(div().min_w(px(if value.parse::<f64>().is_ok() { 28.0 } else { 84.0 })).h(px(20.0)).px(px(4.0)).flex().items_center().justify_center().rounded(px(3.0)).bg(k.field_bg).text_size(px(12.0)).child(value))
            .child(btn((id, 1), "+", plus, cx))
            .into_any_element()
    }

    fn general(&mut self, k: &Kit, cx: &mut Context<Self>) -> gpui::AnyElement {
        let e = &self.edit;
        // This GUI's own Color Offset (each interface keeps its own: screens differ).
        let own_offset = e.color_offset_for(crate::font_profile::native_key());
        let offset = if own_offset == 0 { "OFF".to_string() } else { format!("{own_offset}%") };
        let (height, wrap) = (super::super::input_view::input_height_of(e).to_string(), e.wrapspace.to_string());
        let transparency = (e.gui_transparency * 100.0).round() as u32;
        // Only what acts here: Keyboard Visible is the phone/tablet page's, ZWJ Sequence the
        // console's (Save sends their values back unchanged). The switches on the left, only
        // as wide as they need; the choices on the right with the rest of the width, which
        // a choice needs and a switch doesn't (user report 2026-10-26: halves squeezed them).
        let mut switches: Vec<Toggle> = vec![
            ("More mode", e.more_mode_enabled, |s| s.more_mode_enabled = !s.more_mode_enabled),
            ("Clear Input on Send", e.clear_input_on_send, |s| s.clear_input_on_send = !s.clear_input_on_send),
            ("Taskbar Alert", e.taskbar_alert, |s| s.taskbar_alert = !s.taskbar_alert),
            ("Debug Mode", e.debug_enabled, |s| s.debug_enabled = !s.debug_enabled),
        ];
        // The MUD's status display at all, one setting for the instance (each world has its
        // own in Edit World); a server from before it has none.
        if let Some(on) = e.status_panel {
            switches.push(("Status Panel", on, |s| s.status_panel = s.status_panel.map(|on| !on)));
        }
        // This GUI's own AutoSize: Ctrl+click for every interface's, as the other settings each
        // interface has its own of. None from a server before it.
        let auto_size = e.auto_size_profiles.is_some().then(|| {
            use crate::interface_settings::{ALL_SUFFIX, AUTO_SIZE};
            let on = e.auto_size_for(crate::font_profile::native_key());
            let label = if self.marks.contains(AUTO_SIZE) { format!("AutoSize{ALL_SUFFIX}") } else { "AutoSize".to_string() };
            row(k, label, k.toggle("AutoSize", on, cx.listener(move |this, ev: &gpui::ClickEvent, _w, cx| {
                this.note_all(Some(AUTO_SIZE), ev.modifiers());
                this.edit.set_auto_size_for(crate::font_profile::native_key(), !on);
                cx.notify();
            })).into_any_element())
        });
        let left = div().flex_none().flex().flex_col().children(switches.into_iter().map(|(label, on, flip)| {
            row(k, label, k.toggle(label, on, cx.listener(move |this, _, _w, cx| {
                flip(&mut this.edit);
                cx.notify();
            })).into_any_element())
        })).children(auto_size);
        let mut right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(row(k, "TTS Engine", self.tts.view()))
            .child(row(k, "Speak Mode", self.speak.view()))
            .child(row(k, "Archiver", self.archive.view()))
            .child(row(k, "Tabs", self.tabs.view()))
            .child(row(k, "Icon Bar", self.icon_bar.view()))
            .child(row(k, "Picture Host", self.picture_host.view()))
            .child(row(k, "Separator Style", self.separator.view()));
        // Show Clock, beside Separator Style (both are the bar's); none from a server before it.
        if let Some(pick) = &self.show_clock {
            right = right.child(row(k, "Show Clock", pick.view()));
        }
        right = right
            .child(row(k, "Preferred Interface", self.preferred.view()))
            .child(row(k, "New Indicator", self.new_indicator.view()))
            .child(row(k, "Text Reveal", self.text_reveal.view()));
        // Screen Reader, after Text Reveal (which its local mode turns off): this GUI's own
        // mode and "tell the MUDs" (docs/markdown/24-accessibility.md); none from a server
        // before the mode.
        if let Some(pick) = &self.screen_reader {
            right = right.child(row(k, "Screen Reader", pick.view()));
        }
        // Two cards: the values, then the switches and the remaining choices.
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                k.card()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(row(k, "World switching", self.world_switch.view()))
                    .child(row(k, "Theme", self.theme.view()))
                    .child(row(k, "Color Offset", self.stepper_all(k, "color-offset", Some(crate::interface_settings::COLOR_OFFSET), offset, |v| step_color_offset(&mut v.edit, -5), |v| step_color_offset(&mut v.edit, 5), cx)))
                    .child(row(k, "Input height", self.stepper_all(k, "input-height", Some(crate::interface_settings::INPUT_HEIGHT), height, |v| step_input_height(&mut v.edit, -1), |v| step_input_height(&mut v.edit, 1), cx)))
                    .child(row(k, "Wrap Space", self.stepper(k, "wrapspace", wrap, |v| v.edit.wrapspace = v.edit.wrapspace.saturating_sub(1), |v| v.edit.wrapspace = (v.edit.wrapspace + 1).min(20), cx)))
                    .child(row(
                        k,
                        "Transparency",
                        div().flex().items_center().gap(px(8.0)).child(div().flex_1().child(Slider::new(&self.transparency))).child(div().w(px(36.0)).text_size(px(12.0)).child(format!("{transparency}%"))).into_any_element(),
                    )),
            )
            .child(k.card().child(div().flex().gap(px(8.0)).child(left).child(right)))
            .into_any_element()
    }

    fn web(&mut self, k: &Kit, cx: &mut Context<Self>) -> gpui::AnyElement {
        // A clay_multi user's Web tab is their Auth Key alone (and Modify Key): the server's
        // port, path, password, certificate, allow list and reachability are its operator's.
        let multiuser = self.main.upgrade().is_some_and(|m| m.read(cx).session.core.is_multiuser());
        if multiuser {
            let f = &self.fields;
            let card = k.card().flex().flex_col().gap(px(6.0))
                .child(div().text_size(px(12.0)).text_color(k.t.fg2).child("The server's own settings are its operator's. Your auth key logs this device in without the password."))
                .child(row(
                    k,
                    "Auth Key",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().flex_1().min_w_0().child(k.input(&f.auth_key).disabled(true).font_family(k.fonts.primary.clone()).text_size(px(10.5))))
                        .child(k.button("web-modify-key", "Modify Key", Btn::Plain, Some(Box::new(cx.listener(|this, _, w, cx| this.open_dialog("modify-key", w, cx))))).px(px(8.0)).py(px(2.0)))
                        .into_any_element(),
                ));
            return div().flex().flex_col().gap(px(10.0)).child(card).into_any_element();
        }
        let f = &self.fields;
        let input = |e: &Entity<InputState>| k.input(e).font_family(k.fonts.ui.clone()).text_size(px(12.0)).into_any_element();
        let port_mode = self.port_mode.value(cx);
        let custom_port = port_mode == "custom";
        // With Port Disabled only Port, SSH Pipe and Remote Lines show (user request
        // 2026-12-03): the rest is the web server's, kept and saved as it is.
        let server_on = port_mode != "disabled";
        let custom_cert = self.custom_cert.value(cx) == "yes";
        // Two cards: the server (where it listens), then access (who may reach it).
        let mut server = k.card().flex().flex_col().gap(px(6.0)).child(row(k, "Port", self.port_mode.view()));
        if custom_port {
            server = server.child(row(k, "Custom Port", input(&f.custom_port)));
        }
        // The SSH Pipe, an On/Off switch: this account's own logins need no Clay password.
        if let Some(on) = self.edit.ssh_pipe {
            server = server.child(row(k, "SSH Pipe", k.toggle("SSH Pipe", on, cx.listener(|this, _, _w, cx| {
                this.edit.ssh_pipe = this.edit.ssh_pipe.map(|on| !on);
                cx.notify();
            })).into_any_element()));
        }
        if server_on {
            server = server.child(row(k, "Web Path", input(&f.web_path)));
        }
        server = server.child(row(k, "Remote Lines", div().w(px(80.0)).child(input(&f.remote_lines)).into_any_element()));
        if !server_on {
            return div().flex().flex_col().gap(px(10.0)).child(server).into_any_element();
        }
        let mut access = k.card().flex().flex_col().gap(px(6.0))
            .child(row(k, "Allow List", input(&f.allow_list)))
            .child(row(k, "Password", input(&f.password)))
            .child(row(k, "Custom Cert File", self.custom_cert.view()));
        if custom_cert {
            access = access.child(row(k, "Cert File", input(&f.cert_file))).child(row(k, "Key File", input(&f.key_file)));
        }
        if let Some(e) = &self.error {
            access = access.child(div().pl(px(98.0)).text_size(px(12.0)).text_color(k.t.error).child(e.clone()));
        }
        access = access
            .child(row(
                k,
                "Auth Key",
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().flex_1().min_w_0().child(k.input(&f.auth_key).disabled(true).font_family(k.fonts.primary.clone()).text_size(px(10.5))))
                    .child(k.button("web-modify-key", "Modify Key", Btn::Plain, Some(Box::new(cx.listener(|this, _, w, cx| this.open_dialog("modify-key", w, cx))))).px(px(8.0)).py(px(2.0)))
                    .into_any_element(),
            ))
            .child(row(
                k,
                "Remote Access",
                div().flex().child(k.button("web-remote-access", "Open", Btn::Plain, Some(Box::new(cx.listener(|this, _, w, cx| this.open_dialog("remote", w, cx))))).px(px(8.0)).py(px(2.0))).into_any_element(),
            ));
        div().flex().flex_col().gap(px(10.0)).child(server).child(access).into_any_element()
    }

    fn font(&mut self, k: &Kit, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = k.t.clone();
        let e = &self.edit;
        let items = self.fonts.iter().enumerate().map(|(i, (value, label, ok))| {
            let selected = *value == e.font_name;
            let label = if !value.is_empty() && !ok { format!("{label} (not installed)") } else { label.clone() };
            let hover = t.hover;
            let value = value.clone();
            let family: SharedString = if value.is_empty() { k.fonts.primary.clone() } else { value.clone().into() };
            div()
                .id(("font-family", i))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(3.0))
                .text_size(px(12.0))
                .whitespace_nowrap()
                .font_family(family)
                .cursor_pointer()
                .when(selected, |d| d.bg(t.accent).text_color(k.field_bg))
                .when(!selected, |d| d.text_color(t.fg).hover(move |s| s.bg(hover)))
                .child(label)
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _w, cx| {
                    this.edit.font_name = value.clone();
                    this.note_all(Some(crate::interface_settings::FONT), ev.modifiers());
                    this.preview(cx);
                    cx.notify();
                }))
        });
        let num = |v: f32| format!("{v:.1}");
        let advanced = self.advanced;
        // The weight by name, among the weights this font comes in (the stepper walks them).
        let weight_label = crate::font_profile::weight_label(e.web_font_weight, &crate::native_gui::ui::fonts::weights_of(&e.font_name));
        // Sample Text: the font as edited, as the output draws it (Input Ht between the
        // two lines), on the output's colours.
        let mut sample_fonts = k.fonts.clone();
        sample_fonts.set_user(&e.font_name, e.web_font_weight);
        let sample_font = sample_fonts.font(sample_fonts.base(), false, false);
        let (letter, word) = (e.web_font_letter_spacing, e.web_font_word_spacing);
        let sample = div()
            .bg(k.field_bg)
            .text_color(t.fg)
            .border_1()
            .border_color(t.border)
            .rounded(px(6.0))
            .px(px(8.0))
            .py(px(6.0))
            .overflow_hidden()
            .font(sample_font)
            .text_size(px(e.web_font_size_desktop.round().clamp(7.0, 20.0)))
            .line_height(relative(e.web_font_line_height.clamp(0.5, 3.0)))
            .child(sample_line("How now, brown cow.", letter, word))
            .child(sample_line("The quick brown fox jumps over the lazy dog.", letter, word));
        // Four cards: the sample, the family, the sizes, the advanced spacing.
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                k.card()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(12.0)).text_color(t.fg2).child("Sample Text"))
                    .child(sample),
            )
            .child(
                k.card()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(12.0)).text_color(t.fg2).child(if self.marks.contains(crate::interface_settings::FONT) { "Font family [All]" } else { "Font family" }))
                    .child(div().id("font-family-list").max_h(px(200.0)).overflow_y_scroll().bg(k.field_bg).border_1().border_color(t.border).rounded(px(6.0)).p(px(2.0)).children(items)),
            )
            .child(
                k.card()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(row(k, "Weight", self.stepper_all(k, "font-weight", Some(crate::interface_settings::FONT), weight_label, |v| v.step_weight(false), |v| v.step_weight(true), cx)))
                    // This GUI is a desktop: the phone and tablet sizes are the web page's.
                    .child(row(k, "Desktop", self.stepper_all(k, "font-desktop", Some(crate::interface_settings::FONT), (e.web_font_size_desktop.round() as i32).to_string(), |v| v.edit.web_font_size_desktop = (v.edit.web_font_size_desktop.round() - 1.0).max(7.0), |v| v.edit.web_font_size_desktop = (v.edit.web_font_size_desktop.round() + 1.0).min(20.0), cx))),
            )
            .child(
                k.card()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("font-advanced")
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.0))
                            .text_color(t.muted)
                            .cursor_pointer()
                            .child(div().size(px(12.0)).rounded(px(2.0)).border_1().border_color(t.muted).when(advanced, |d| d.bg(t.accent)))
                            .child("Advanced")
                            .on_click(cx.listener(|this, _, _w, cx| {
                                this.advanced = !this.advanced;
                                cx.notify();
                            })),
                    )
                    // The spacing rows unfold while Advanced is ticked: a spring on the
                    // height, so a click part-way turns it back, and a window opened with
                    // Advanced ticked starts unfolded.
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .overflow_hidden()
                            .child(row(k, "Input Ht", self.stepper_all(k, "font-lineheight", Some(crate::interface_settings::FONT), num(e.web_font_line_height), |v| if v.advanced { v.edit.web_font_line_height = step(v.edit.web_font_line_height, -0.1, (0.5, 3.0)) }, |v| if v.advanced { v.edit.web_font_line_height = step(v.edit.web_font_line_height, 0.1, (0.5, 3.0)) }, cx)))
                            .child(row(k, "Letter", self.stepper_all(k, "font-letter", Some(crate::interface_settings::FONT), num(e.web_font_letter_spacing), |v| if v.advanced { v.edit.web_font_letter_spacing = step(v.edit.web_font_letter_spacing, -0.5, (-5.0, 10.0)) }, |v| if v.advanced { v.edit.web_font_letter_spacing = step(v.edit.web_font_letter_spacing, 0.5, (-5.0, 10.0)) }, cx)))
                            .child(row(k, "Word", self.stepper_all(k, "font-word", Some(crate::interface_settings::FONT), num(e.web_font_word_spacing), |v| if v.advanced { v.edit.web_font_word_spacing = step(v.edit.web_font_word_spacing, -0.5, (-5.0, 20.0)) }, |v| if v.advanced { v.edit.web_font_word_spacing = step(v.edit.web_font_word_spacing, 0.5, (-5.0, 20.0)) }, cx)))
                            .with_spring("font-advanced-fold", SpringAnimation::new(ADVANCED_FOLD).to(if advanced { 1.0 } else { 0.0 }), |d, v| {
                                let v = v.clamp(0.0, 1.0);
                                if v < 0.01 { d.hidden() } else { d.max_h(px(v * ADVANCED_ROWS_H)).opacity(v) }
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// How the Font tab's Advanced rows unfold: critically damped (no bounce), settled in
/// about a fifth of a second.
const ADVANCED_FOLD: SpringConfig = SpringConfig::new(600.0, 49.0, 1.0);
/// A height above the three Advanced rows', which the unfolding grows to.
const ADVANCED_ROWS_H: f32 = 110.0;

/// One Sample Text line, cut off where it no longer fits. GPUI's text has no letter or
/// word spacing, so with either set the line is one element per character, spaced as
/// the output spaces its glyphs (output.rs): letter spacing after each cluster, word
/// spacing after each space.
fn sample_line(text: &'static str, letter: f32, word: f32) -> gpui::Div {
    use unicode_segmentation::UnicodeSegmentation;
    if letter == 0.0 && word == 0.0 {
        return div().whitespace_nowrap().overflow_hidden().child(text);
    }
    div().flex().overflow_hidden().children(text.graphemes(true).map(|g| {
        let space = g == " ";
        div().flex_shrink_0().mr(px(letter + if space { word } else { 0.0 })).child(if space { "\u{a0}" } else { g })
    }))
}

/// `.setting-row`: a right-aligned label and its control.
fn row(k: &Kit, label: impl Into<gpui::SharedString>, value: gpui::AnyElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .py(px(2.0))
        .child(div().w(px(90.0)).flex_shrink_0().pr(px(8.0)).text_right().text_size(px(12.0)).text_color(k.t.fg2).child(label.into()))
        .child(div().flex_1().min_w_0().child(value))
}

impl Host for SettingsView {
    fn dialogs(&mut self) -> &mut dialogs::Stack {
        &mut self.stack
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }
}

impl EventEmitter<DialogEvent> for SettingsView {}
impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(k) = self.main.upgrade().map(|m| m.read(cx).kit()) else { return div().into_any_element() };
        let t = k.t.clone();
        // The sidebar: the three tabs, then the editors, each an icon over its word.
        let tab_btn = |tab: Tab, ic: &'static str, cx: &mut Context<Self>| {
            let active = self.tab == tab;
            k.side_tile(tab.title(), icon(ic), tab.tile(), active).on_click(cx.listener(move |this, _, _w, cx| {
                this.tab = tab;
                cx.notify();
            }))
        };
        let link = |id: &'static str, label: &'static str, ic: &'static str, surface: &'static str, cx: &mut Context<Self>| {
            k.side_tile(id, icon(ic), label, false).on_click(cx.listener(move |this, _, w, cx| {
                let _ = this.main.update(cx, |v, cx| v.open_surface(surface, w, cx));
            }))
        };
        let sidebar = k
            .sidebar()
            .child(tab_btn(Tab::General, "set-general", cx))
            .child(tab_btn(Tab::Web, "set-web", cx))
            .child(tab_btn(Tab::Font, "set-font", cx))
            .child(tab_btn(Tab::Server, "set-server", cx))
            .child(k.sidebar_divider())
            .child(link("settings-theme", "Theme", "set-theme", "theme-editor", cx))
            .child(link("settings-keybind", "Keybind", "set-keybind", "keybind-editor", cx))
            .child(link("settings-actions", "Actions", "actions", "action-editor", cx));
        let body = match self.tab {
            Tab::General => self.general(&k, cx),
            Tab::Web => self.web(&k, cx),
            Tab::Font => self.font(&k, cx),
            Tab::Server => self.server.view(&k, self.server_error.as_deref(), cx),
        };
        div()
            .id("settings-window")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .font_family(k.fonts.ui.clone())
            .text_size(px(13.0))
            .line_height(relative(1.4))
            .text_color(t.fg)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _w, cx| {
                if ev.keystroke.key == "escape" {
                    this.cancel(cx);
                    cx.stop_propagation();
                }
            }))
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().px(px(14.0)).pt(px(10.0)).pb(px(4.0)).child(k.header_with(
                        "settings-close",
                        div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(self.tab.title().to_uppercase()),
                        cx.listener(|this, _, _, cx| this.cancel(cx)),
                    )))
                    .child(div().id("settings-body").flex_1().min_h_0().overflow_y_scroll().px(px(14.0)).pt(px(8.0)).pb(px(14.0)).child(body))
                    .child(
                        k.buttons()
                            .px(px(14.0))
                            .pt(px(8.0))
                            .pb(px(10.0))
                            .when(self.tab == Tab::General, |d| {
                                d.child(k.button("settings-import", "Import", Btn::Plain, Some(Box::new(cx.listener(|this, _, _, cx| this.import(cx))))))
                            })
                            .child(k.help_button("settings-help", cx.listener(|this, _, w, cx| this.help(w, cx))))
                            .child(div().flex_1())
                            .child(k.button("settings-cancel", "Cancel", Btn::Plain, Some(Box::new(cx.listener(|this, _, _, cx| this.cancel(cx))))))
                            .child(k.button("settings-save", "Save", Btn::Primary, Some(Box::new(cx.listener(|this, _, w, cx| this.save(w, cx)))))),
                    ),
            )
            .children(self.stack.render())
            .into_any_element()
    }
}

/// A step of this GUI's own Color Offset (by 5, 0 to 100), as its stepper takes it.
fn step_color_offset(s: &mut crate::websocket::GlobalSettingsMsg, by: i16) {
    let key = crate::font_profile::native_key();
    let percent = (s.color_offset_for(key) as i16 + by).clamp(0, 100) as u8;
    s.set_color_offset_for(key, percent);
}

/// Whether a click or choice made with these keys held asks for " [All]": Ctrl, or Cmd (a
/// Mac's Ctrl+click is a right-click).
fn all_held(m: gpui::Modifiers) -> bool {
    m.control || m.platform
}

/// The Input height stepper: this GUI's height (`input_view::input_height_of`), 1-15.
fn step_input_height(s: &mut crate::websocket::GlobalSettingsMsg, by: i32) {
    let rows = (i32::from(super::super::input_view::input_height_of(s)) + by).clamp(1, 15) as u16;
    super::super::input_view::set_input_height(s, rows);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_font_list_is_app_js_font_families() {
        let fonts = font_families();
        assert_eq!(fonts.first(), Some(&(String::new(), "System Default".to_string())));
        assert!(fonts.iter().any(|(v, l)| v == "ui-monospace" && l == "SF Mono"));
    }

    #[test]
    fn steppers_round_and_clamp() {
        assert_eq!(step(1.2, 0.1, (0.5, 3.0)), 1.3);
        assert_eq!(step(3.0, 0.1, (0.5, 3.0)), 3.0);
        assert_eq!(step(-5.0, -0.5, (-5.0, 10.0)), -5.0);
    }
}
