//! The GPUI side of the native GUI.

mod a11y;
mod actions;
mod activity;
mod appmenu;
pub mod assets;
mod bars;
mod chrome;
mod dialogs;
pub mod emoji;
mod find;
mod follow;
pub mod fonts;
mod gamepic;
pub mod ink;
mod input_view;
mod keep;
mod keymap;
mod kit;
mod links;
mod map;
mod native_spell;
mod opacity;
mod more;
pub mod output;
mod picture;
mod select;
mod sepbar;
mod sizepopup;
mod split;
mod surfaces;
mod textdiv;
mod theme_bridge;
mod titlebar;
mod taskbar;
mod viewmode;
mod windows;
#[cfg(target_os = "linux")]
mod wl;
mod zoom;
#[cfg(feature = "native-gui-snapshot")]
pub mod snapshot;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, ScrollWheelEvent, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use gpui::{KeyBinding, Keystroke, SharedString};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};

use crate::native_gui::core::client::{Credentials, Effect, Input as NetInput, Line, Status};
use crate::native_gui::core::keys::{Keys, Resolved};
use crate::native_gui::core::session::Session;
use crate::native_gui::core::decor::{ActionMatcher, DecorOptions, LineFacts, decorate};
use crate::native_gui::core::style::{Palette, StyleOptions, StyledLine};
use crate::theme::ThemeColors;
use chrome::{Chrome, Tokens};
use fonts::Fonts;
use more::MoreMode;
use output::{OutputSnapshot, ScrollHandle, hsla, output_view};

/// A shell world's screen as output rows: each row's id and its styled text.
type ShellRows = Vec<(u64, Arc<StyledLine>)>;

/// `web_font_size_desktop`'s default.
const DEFAULT_FONT_SIZE: f32 = 18.0;

/// When `ui::run` began, for the first frame's startup time in the debug log.
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// When to write the world cache.
#[derive(Default)]
struct CacheSaver {
    /// The cache revision last looked at.
    seen: u64,
    /// The last change, and the first one not yet saved.
    changed: Option<Instant>,
    dirty_since: Option<Instant>,
}

/// The fields of the login screen.
struct LoginForm {
    username: Entity<InputState>,
    password: Entity<InputState>,
    /// The SSH account's password (`Status::NeedSshPassword`).
    ssh_password: Entity<InputState>,
}

/// Lines as the output draws them, decorated once and kept by `Line::id` in
/// `ClayView::styled` (restyled when the line's ▶ comes or goes).
struct Styler<'a> {
    styled: &'a mut HashMap<u64, (bool, Arc<StyledLine>)>,
    palette: &'a Palette,
    style: &'a StyleOptions,
    decor: &'a DecorOptions,
    /// F8: the actions to highlight matches of.
    matcher: Option<&'a ActionMatcher>,
    world: &'a str,
    /// This client's display id (whose ▶ a line carries).
    me: u64,
}

impl Styler<'_> {
    fn line(&mut self, line: &Line) -> Arc<StyledLine> {
        let is_new = self.me != 0 && line.display_id == Some(self.me);
        if let Some((was_new, styled)) = self.styled.get(&line.id) {
            if *was_new == is_new {
                return styled.clone();
            }
        }
        // Under F2 a line a /substitute rewrote is drawn as the MUD sent it.
        let text = line.shown(self.decor.show_tags);
        let facts = LineFacts {
            text,
            ts: line.ts,
            from_server: line.from_server,
            from_archive: line.from_archive,
            archive_sourced: line.archive_sourced,
            is_new,
            highlight: line.highlight.as_deref(),
            action_match: self.matcher.is_some_and(|m| m.matches(text, self.world)),
        };
        let styled = Arc::new(decorate(&facts, self.palette, self.style, self.decor));
        self.styled.insert(line.id, (is_new, styled.clone()));
        styled
    }
}

pub struct ClayView {
    focus: FocusHandle,
    fonts: Fonts,
    session: Session,
    theme: ThemeColors,
    theme_json: String,
    palette: Palette,
    style: StyleOptions,
    show_tags: bool,
    font_size: f32,
    /// This window's zoom (Ctrl+plus/minus/0, ui/zoom.rs): the text is drawn at
    /// `font_size` times its scale (`text_size()`); in memory, this window's alone.
    zoom: crate::zoom::ZoomState,
    /// The size a zoom step wants once the window is back from the maximize the zoom made
    /// (Wayland, `ZoomState::step_unplaced`): taken when the window is seen restored.
    zoom_restore_to: Option<crate::zoom::Rect>,
    /// The main window's record for a restart (keep.rs); `None` in every other window.
    keep: Option<keep::Keep>,
    /// The size shown in the middle of this window while it is resized (sizepopup.rs).
    size_popup: sizepopup::SizePopup,
    wrapspace: usize,
    wrap_columns: usize,
    letter_spacing: f32,
    word_spacing: f32,
    /// Decorated lines by `Line::id` (with whether they carried ▶), valid while the
    /// style inputs are unchanged.
    styled: HashMap<u64, (bool, Arc<StyledLine>)>,
    decor: DecorOptions,
    matcher: ActionMatcher,
    /// The settings and actions revisions `apply_settings` last ran for.
    applied_revs: Option<(u64, u64)>,
    /// The actions revision `matcher` was built from.
    matcher_rev: Option<u64>,
    /// Bumped whenever the same line would style differently (clears `styled`).
    style_epoch: u64,
    /// The worlds on screen in this program when the Activity world last dropped theirs
    /// (`drop_shown_from_activity`), by name.
    activity_shown: Vec<String>,
    scroll: ScrollHandle,
    /// More-mode per world, by world name (more.rs): the console pages every world.
    more: HashMap<String, MoreMode>,
    /// The user just scrolled up: the next frame looks whether that reached the top of
    /// what's held (`ask_history`).
    history_check: bool,
    /// The text-reveal effect (src/reveal.rs) as the settings and theme have it; None = off.
    reveal: Option<crate::reveal::Reveal>,
    /// The setting is New Only: a switch types on only lines this window hadn't shown.
    reveal_new_only: bool,
    /// When each line was shown live (an arrival, or more-mode letting it through), and
    /// when the view last switched to each world (by name): the later one starts the
    /// line's reveal (`reveal_snapshot`; the console's `World::console_reveal_anchor`).
    reveal_at: HashMap<u64, Instant>,
    /// Screen readers (a11y.rs): the live region's text, the output's lines for review.
    a11y: a11y::A11yState,
    reveal_shown: HashMap<String, Instant>,
    keys: Keys,
    /// TF's numeric prefix (`%kbnum`), shown as [N] after the world name.
    kbnum: Option<i64>,
    kbnum_sign: i64,
    /// A shell world (src/shell): a bare Escape was sent to the PTY and we are waiting one
    /// chord window for a possible `Esc-<key>` world switch.
    shell_esc_armed: Option<Instant>,
    /// F8: lines matching an enabled action get a highlight.
    action_highlight: bool,
    /// The world the output last showed (a switch resets more-mode and the scroll).
    shown_world: Option<usize>,
    login: LoginForm,
    /// The login screen has put the cursor in its first empty field.
    login_focused: bool,
    chrome: Chrome,
    select: select::SelectState,
    textdiv: textdiv::Textdiv,
    find: find::FindState,
    /// The map pane (`/map`), the main window's only.
    map: map::MapPane,
    /// The input line's text and editing state.
    editor: crate::native_gui::core::input::Editor,
    input: input_view::InputState,
    /// The input height last taken from the server - `input_height_desktop`, this GUI's,
    /// or `input_height` from a server before the split (input_grow/shrink change the rows
    /// locally until it changes, as app.js does).
    input_height_seen: u16,
    /// The theme gpui-component's widgets were last given.
    bridged_theme: String,
    /// The disk cache (the real window only).
    cache: Option<CacheSaver>,
    /// Dialogs, and what they wait on.
    surf: surfaces::Surfaces,
    /// The other windows.
    windows: windows::Windows,
    /// What this window of output is for (the main window, `/window`, `--grep`).
    mode: viewmode::ViewMode,
    /// The windows sharing this one's connection, or the window whose connection this
    /// one shares.
    link: follow::Link,
    /// The MUD's sounds and the server's speech: the main window's (the others get the
    /// same messages, and mustn't play them again).
    media: Option<crate::native_gui::core::media::Media>,
    /// This GUI has said once that Kokoro is not installed on its machine (`after`).
    kokoro_missing_told: bool,
    /// The voice whose model this GUI asked to have loaded ahead (`warm_kokoro_if_wanted`);
    /// `Some("")` once it found the files missing, so it does not look again until a
    /// local `/tts install` finishes.
    kokoro_warmed: Option<String>,
    /// The current world and whether its media is on, as last seen: turning it off
    /// stops what it started (app.js `GmcpUserToggled`).
    media_gate: Option<(usize, bool)>,
    /// The settings' Transparency, as applied to this window.
    opacity: opacity::Opacity,
    /// The title bar's dark or light, as set for this window (Windows).
    titlebar: titlebar::TitleBar,
    /// The hamburger as the desktop's app menu (a Linux panel applet, the macOS menu bar).
    app_menu: appmenu::AppMenu,
    /// The activity count on the taskbar or the Dock (the window with the connection's).
    badge: taskbar::Badge,
    /// Import Picture: this window's pictures going to the server (ui/picture.rs).
    pictures: crate::picture::ClientUploads,
    /// `/split`: the pane without the focus (split.rs); None while the output is one.
    split: Option<split::OtherPane>,
    /// The panes' size, dragged on the bar between them (split.rs).
    split_size: split::SplitSize,
    /// The other pane is being drawn or handled (`in_other_pane`): the focused pane's Find
    /// filter isn't applied to it.
    drawing_other_pane: bool,
    /// The game's command links: link mode's choice, a click waiting to be sent (links.rs).
    links: links::Links,
    /// Every keystroke in this window resumes a paused session (ui/activity.rs).
    _keys: Option<gpui::Subscription>,
}

impl ClayView {
    fn new(fonts: Fonts, session: Session, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let username = cx.new(|cx| InputState::new(window, cx).placeholder("User name"));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Password"));
        for input in [&username, &password] {
            cx.subscribe_in(input, window, |this, _, ev: &InputEvent, _window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.submit_login(cx);
                }
            })
            .detach();
        }
        let ssh_password = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("SSH password"));
        cx.subscribe_in(&ssh_password, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.submit_ssh_password(window, cx);
            }
        })
        .detach();
        // Minimised, fully covered (macOS) or on a sleeping display: not visible, so text
        // arriving meanwhile is unviewed and gets its ▶ when the window comes back (app.js
        // does the same on `visibilitychange`).
        cx.observe_window_visibility(window, |this, vis, _window, cx| {
            let fx = this.session.core.set_visible(vis.is_visible(), Instant::now());
            let rest = this.session.apply(fx);
            this.after(rest, cx);
        })
        .detach();
        // The window's bounds changed (ours, or the user's resize or move): the zoom
        // (ui/zoom.rs) learns which, so a dragged size is what later steps scale, and a
        // resize that isn't the zoom's shows the size in characters (ui/sizepopup.rs).
        cx.observe_window_bounds(window, |this, window, cx| this.bounds_observed(window, cx)).detach();
        // The system's light/dark changed: GPUI has just put the title bar back to the
        // system's choice, so draw again to put the theme's back (titlebar.rs).
        cx.observe_window_appearance(window, |_, _window, cx| cx.notify()).detach();
        // Focus back on Clay: Taskbar Alert's flash stops, and may come again.
        taskbar::watch(window, cx);
        let mut session = session;
        let _ = session.core.set_visible(window.is_visible(), Instant::now());
        let theme = ThemeColors::dark_default();
        let tokens = Tokens::new(&theme, theme.is_light());
        let mut view = ClayView {
            focus: cx.focus_handle(),
            fonts,
            session,
            palette: Palette::from_theme(&theme),
            theme,
            theme_json: String::new(),
            style: StyleOptions::default(),
            show_tags: false,
            font_size: DEFAULT_FONT_SIZE,
            zoom: crate::zoom::ZoomState::default(),
            zoom_restore_to: None,
            keep: None,
            size_popup: sizepopup::SizePopup::new(window),
            wrapspace: 0,
            wrap_columns: 0,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            styled: HashMap::new(),
            decor: DecorOptions { show_tags: false, new_markers: false, new_background: false, temp_convert: false, accent: [0, 0, 0], hover_bg: [0, 0, 0] },
            matcher: ActionMatcher::default(),
            applied_revs: None,
            matcher_rev: None,
            style_epoch: 0,
            activity_shown: Vec::new(),
            scroll: ScrollHandle::default(),
            more: HashMap::new(),
            history_check: false,
            reveal: None,
            reveal_new_only: false,
            reveal_at: HashMap::new(),
            a11y: Default::default(),
            reveal_shown: HashMap::new(),
            keys: Keys::default(),
            kbnum: None,
            shell_esc_armed: None,
            kbnum_sign: 1,
            action_highlight: false,
            shown_world: None,
            login: LoginForm { username, password, ssh_password },
            login_focused: false,
            chrome: Chrome::new(tokens),
            select: select::SelectState::default(),
            textdiv: textdiv::Textdiv::default(),
            find: find::FindState::new(window, cx),
            map: map::MapPane::new(window, cx),
            editor: Default::default(),
            input: Default::default(),
            input_height_seen: 0,
            bridged_theme: String::new(),
            cache: None,
            surf: Default::default(),
            windows: Default::default(),
            mode: Default::default(),
            link: Default::default(),
            media: None,
            kokoro_missing_told: false,
            kokoro_warmed: None,
            media_gate: None,
            opacity: Default::default(),
            titlebar: Default::default(),
            app_menu: Default::default(),
            badge: Default::default(),
            pictures: Default::default(),
            split: None,
            split_size: Default::default(),
            drawing_other_pane: false,
            links: Default::default(),
            _keys: None,
        };
        view._keys = Some(activity::watch_keys(cx.entity().downgrade(), window, cx));
        view.apply_settings();
        theme_bridge::apply(&view.theme, &view.fonts, cx);
        view.bridged_theme = view.theme_json.clone();
        // A relaunch's input area (/reload, /update), as the console keeps its own.
        view.restore_input_after_relaunch();
        view
    }

    /// What the core's effects mean here. The session does its part first - a `Send`
    /// goes out on the connection (or to a follower's leader) - and the window shows the
    /// rest: a redraw, and the GUI's own messages. An effect the session already applied
    /// passes through unchanged, so a caller may hand this either the core's effects or
    /// the session's leftovers. Applying here is what makes a core call safe to use on
    /// its own: a shell world's keys (`shell_key`/`shell_text`/`shell_paste`) came here
    /// unapplied and were silently never sent.
    fn after(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        let effects = self.session.apply(effects);
        let mut changed = false;
        let mut local = Vec::new();
        for e in effects {
            match e {
                Effect::Changed => changed = true,
                Effect::Event(msg) => match *msg {
                    crate::websocket::WsMessage::PendingReleased { world_index, count, through_seq } => {
                        // Released by any interface: that world counts afresh, and lets go of
                        // its own held lines up to where the release ended - or, from an
                        // older server, as many of them.
                        match through_seq {
                            Some(seq) => self.release_shown_through(world_index, seq),
                            None => {
                                let mut released = Vec::new();
                                if let Some(name) = self.session.core.worlds.get(world_index).map(|w| w.name.clone()) {
                                    let m = self.more.entry(name).or_default();
                                    m.caught_up();
                                    m.release(count);
                                    released = m.take_released();
                                }
                                self.reveal_stamp(released);
                            }
                        }
                        changed = true;
                    }
                    // A line entered in another interface or window (the shared input area).
                    crate::websocket::WsMessage::InputEntered { kept, history, .. } => {
                        self.input_entered_elsewhere(kept, history);
                        changed = true;
                    }
                    // Another interface showed a world through a line (more.rs).
                    crate::websocket::WsMessage::ShownThrough { world_index, seq } => {
                        self.release_shown_through(world_index, seq);
                        changed = true;
                    }
                    ref m if self.surface_message(m, cx) => {}
                    ref m if self.map_on_reply(m, cx) => {}
                    crate::websocket::WsMessage::ExecuteLocalCommand { command } => local.push(command),
                    crate::websocket::WsMessage::McmpMedia { world_index, action, data, default_url } => {
                        // The world's own media plays only while it's shown and switched on;
                        // a Default is kept whatever (app.js).
                        let core = &self.session.core;
                        let on = core.worlds.get(world_index).is_some_and(|w| w.gmcp_user_enabled) && world_index == core.current;
                        if let Some(m) = self.media.as_mut().filter(|_| action == "Default" || on) {
                            m.mcmp(&action, &data, &default_url);
                        }
                    }
                    // The server sends music only for a world with ANSI Music on (Edit World;
                    // an older server, only with its global switch on): play what arrives.
                    crate::websocket::WsMessage::AnsiMusic { notes, .. } => {
                        if let Some(m) = self.media.as_mut().filter(|_| !notes.is_empty()) {
                            m.ansi_music(&notes);
                        }
                    }
                    crate::websocket::WsMessage::ServerSpeak { text, .. } => {
                        // With this GUI's own text-to-speech (each interface keeps its own).
                        let tts = self.session.core.settings.as_ref().map(|s| s.tts_for(crate::font_profile::native_key())).unwrap_or_default();
                        let fell_back = self.media.as_mut().is_some_and(|m| m.speak(&text, tts.mode, &tts.voice));
                        // Attached to another Clay, the voice is this machine's: say once
                        // when Kokoro was chosen but its files aren't here. (Running Clay
                        // itself, the server's own notice covers it - same files.)
                        if fell_back && !self.kokoro_missing_told && !crate::native_gui::runs_clay() {
                            self.kokoro_missing_told = true;
                            self.client_line(Self::KOKORO_MISSING_HERE, cx);
                        }
                    }
                    // `/notify`: a desktop notification, once - every `/window` gets a copy.
                    crate::websocket::WsMessage::Notification { title, message } => {
                        if !self.is_follower() {
                            crate::desktop::notify(&title, &message);
                        }
                    }
                    // What a TF command this window ran does to its input line (/input, /grab,
                    // /dokey, kb*), in order.
                    crate::websocket::WsMessage::InputOps { ops } => {
                        for op in &ops {
                            if !self.editor.apply_input_op(op) {
                                match op {
                                    crate::websocket::InputOp::Action { id } => self.later(
                                        {
                                            let id = id.clone();
                                            move |v, window, cx| v.run_action(&id, window, cx)
                                        },
                                        cx,
                                    ),
                                    crate::websocket::InputOp::Submit => self.later(|v, window, cx| v.send_line(window, cx), cx),
                                    _ => {}
                                }
                            }
                        }
                        changed = true;
                    }
                    // Import Picture: the server's progress and answers (this window's own
                    // uploads only).
                    m @ (crate::websocket::WsMessage::PictureUploadAck { .. } | crate::websocket::WsMessage::PictureUploaded { .. }) => {
                        self.picture_message(m, cx);
                    }
                    // TF's /xtitle run here: this window's title.
                    crate::websocket::WsMessage::SetTitle { title } => {
                        self.later(move |_, window, _| window.set_window_title(&title), cx);
                    }
                    // TF's /limit family run here: this window's filter (F4).
                    crate::websocket::WsMessage::LimitOp { action, pattern, .. } => {
                        self.later(move |v, window, cx| v.apply_limit(&action, &pattern, window, cx), cx);
                    }
                    // The server puts text in the input (TF's /input and the like).
                    crate::websocket::WsMessage::SetInputBuffer { text, cursor_start } => {
                        self.editor.clear();
                        self.editor.insert(&text);
                        if cursor_start {
                            self.editor.home();
                        }
                        changed = true;
                    }
                    _ => {}
                },
                Effect::SelfUpdate { want } => self.self_update(want, cx),
                Effect::InputArea { sent, history } => {
                    self.adopt_input_area(sent, history);
                    changed = true;
                }
                _ => {}
            }
        }
        for command in local {
            self.local_command(&command, cx);
        }
        self.watch_status(cx);
        self.keep_to_world(cx);
        self.watch_media();
        if changed {
            // Settings and actions are applied when they change, never per line of
            // output: run on every message, apply_settings re-read the font tables (a
            // `monospace` font spawned fc-match twice a message) and serialized the actions
            // to see whether they had changed - 15 ms a line in a flood.
            let revs = (self.session.core.settings_rev, self.session.core.actions_rev);
            if self.applied_revs != Some(revs) {
                self.applied_revs = Some(revs);
                let perf = crate::native_gui::core::perf::enabled().then(Instant::now);
                self.apply_settings();
                if let Some(t) = perf {
                    crate::native_gui::core::perf::settings_applied(t.elapsed());
                }
                self.warm_kokoro_if_wanted();
            }
            if std::mem::take(&mut self.surf.actions_changed) {
                cx.emit(windows::MainEvent::Actions);
            }
            self.watch_worlds(cx);
            self.watch_settings(cx);
            if self.bridged_theme != self.theme_json {
                theme_bridge::apply(&self.theme, &self.fonts, cx);
                self.bridged_theme = self.theme_json.clone();
                self.restyled(cx);
            }
            let perf = crate::native_gui::core::perf::enabled().then(Instant::now);
            self.follow_world();
            if let Some(t) = perf {
                crate::native_gui::core::perf::world_followed(t.elapsed());
            }
            cx.notify();
        }
        self.relay_outbox(cx);
    }

    /// The settings' Transparency (0.3 to 1), the Settings window's preview first.
    pub(super) fn transparency(&self) -> f32 {
        self.surf.preview.as_ref().or(self.session.core.settings.as_ref()).map_or(1.0, |s| s.gui_transparency)
    }

    /// The current world's media switched off (F9, the MUD's toggle): stop what it started.
    fn watch_media(&mut self) {
        let Some(m) = self.media.as_mut() else { return };
        let core = &self.session.core;
        let now = core.current_world().map(|w| (core.current, w.gmcp_user_enabled));
        if let (Some((was_world, true)), Some((world, false))) = (self.media_gate, now) {
            if was_world == world {
                m.stop_all();
            }
        }
        self.media_gate = now;
    }

    /// A world was renamed: what this window keeps by its name goes with it - the text it
    /// holds back, its divider's mark, the other pane, the world to open on next time.
    fn follow_rename(&mut self, old: &str, new: &str) {
        if let Some(m) = self.more.remove(old) {
            self.more.insert(new.to_string(), m);
        }
        if let Some(at) = self.reveal_shown.remove(old) {
            self.reveal_shown.insert(new.to_string(), at);
        }
        self.textdiv.rename(old, new);
        if let Some(pane) = self.split.as_mut().filter(|p| p.world == old) {
            pane.world = new.to_string();
        }
        let shown = self.shown_world.and_then(|i| self.session.core.worlds.get(i)).is_some_and(|w| w.name == new);
        if shown && !self.is_follower() {
            crate::native_gui::core::store::set_last_world(&self.session.target.key(), new);
        }
    }

    /// After any change: a world switch starts the output over; new lines at the tail go
    /// through more-mode.
    fn follow_world(&mut self) {
        // First of all: a world just added may have the name a renamed one gave up.
        for (old, new) in self.session.core.take_renames() {
            self.follow_rename(&old, &new);
        }
        // A split's other pane: its world switched or went (split.rs).
        self.follow_other_pane();
        let current = self.session.core.current_world().map(|_| self.session.core.current);
        self.textdiv.note_worlds(&self.session.core.worlds);
        // A real switch (not the first draw): the world left - when its view was at the
        // bottom - and the world arrived at were shown down to their newest line drawn,
        // told once the arrivals below are counted (more.rs).
        let mut switched: Option<(Option<usize>, usize)> = None;
        if current != self.shown_world {
            if let (Some(old), Some(new)) = (self.shown_world, current) {
                switched = Some((self.scroll.borrow().at_bottom().then_some(old), new));
            }
            if let Some(old) = self.shown_world.and_then(|i| self.session.core.worlds.get(i)) {
                self.textdiv.leave(old);
            }
            if let Some(new) = self.session.core.current_world() {
                let mode = self.session.core.settings.as_ref().map_or("", |s| s.textdiv.as_str());
                self.textdiv.arrive(new, mode);
                // Remembered, to come back to next time (app.js persistLastActiveWorld).
                let name = new.name.clone();
                if !name.is_empty() && !self.is_follower() {
                    crate::native_gui::core::store::set_last_world(&self.session.target.key(), &name);
                    self.session.core.prefer_world(Some(name));
                }
            }
            // The world being left counts afresh if it holds nothing (the console's
            // switch_world); the one arrived at shows its own held state (visible_lines
            // stops at its first held line), so a backlog pages as on the console.
            if let Some(old) = self.shown_world.and_then(|i| self.session.core.worlds.get(i)) {
                if let Some(m) = self.more.get_mut(&old.name) {
                    m.left();
                }
            }
            // A real switch - not the first draw after a start or a reload - types the
            // screen it shows on again (the console's World::console_shown_at).
            if self.shown_world.is_some() {
                if let Some(new) = self.session.core.current_world() {
                    self.reveal_shown.insert(new.name.clone(), Instant::now());
                }
            }
            self.shown_world = current;
            // A switch stops the MUD's media; the server sends the new world's (app.js).
            if let Some(m) = self.media.as_mut() {
                m.stop_all();
            }
            self.scroll.borrow_mut().follow_bottom();
        }
        // More-mode counts rows, as the output will wrap the lines: they're measured
        // before they're laid out, since a held line never is.
        // Each world counts against the pane that shows it (`/split`), else the focused one.
        let wrap_columns = self.wrap_columns;
        let budget = |(rows, cols, pic): (usize, usize, output::PicView)| {
            let cols = if wrap_columns > 0 { cols.min(wrap_columns) } else { cols };
            (rows.saturating_sub(2), cols, pic)
        };
        let budgets: Vec<(usize, usize, output::PicView)> = self.session.core.worlds.iter().map(|w| budget(self.pane_view_for(&w.name))).collect();
        let (indent, show_tags) = (self.wrapspace, self.show_tags);
        let enabled = self.more_mode_enabled();
        // Every world's arrivals count for its own more-mode, on screen or not, as the
        // console pages every world; only the shown world's pause moves the view.
        let shown = self.session.core.current;
        let other = self.split.as_ref().map(|p| p.world.clone());
        let mut other_paused = false;
        let mut arrived_all: Vec<u64> = Vec::new();
        for (i, world) in self.session.core.worlds.iter().enumerate() {
            let (threshold, cols, pic_view) = budgets[i];
            let mut styler = Styler {
                styled: &mut self.styled,
                palette: &self.palette,
                style: &self.style,
                decor: &self.decor,
                matcher: self.action_highlight.then_some(&self.matcher),
                world: &world.name,
                me: self.session.core.display_id,
            };
            let mut rows = |line: &Line| {
                if line.is_hidden(show_tags) {
                    return 0;
                }
                // (A picture line by its picture's rows: 16 for one not here yet.)
                let styled = styler.line(line);
                output::estimated_rows(&styled, cols, indent, pic_view)
            };
            let m = self.more.entry(world.name.clone()).or_default();
            // A world under `/pause -w` is never held: this window lets go of whatever it
            // holds of it (the server's shown mark covers the lines it numbered).
            if world.activity_paused() && m.paused {
                m.release_all();
                arrived_all.extend(m.take_released());
            }
            // The Activity world never pauses: it is there to watch everything go by.
            let pages = enabled && !world.is_activity && !world.activity_paused();
            let paused_now = m.arrivals(world, pages, threshold, &mut rows);
            arrived_all.extend(m.take_arrived());
            if paused_now && i == shown {
                self.scroll.borrow_mut().follow_bottom();
            } else if paused_now && other.as_deref() == Some(world.name.as_str()) {
                other_paused = true;
            }
        }
        if other_paused {
            if let Some(name) = other {
                self.other_pane_paused(&name);
            }
        }
        // Shown at once: the text-reveal effect types them on from now.
        self.reveal_stamp(arrived_all);
        if let Some((left, arrived)) = switched {
            if let Some(left) = left.filter(|&l| l != arrived) {
                let seq = self.newest_drawn_seq(left);
                self.report_shown(left, seq);
            }
            let seq = self.newest_drawn_seq(arrived);
            self.report_shown(arrived, seq);
        }
        // Back at the bottom with nothing held: output flows again.
        if self.scroll.borrow().at_bottom() && self.pending_total() == 0 {
            self.more_mut().paused = false;
        }
    }

    /// Lines just shown live (arrivals, or lines more-mode let through): the text-reveal
    /// effect types them on from now. Stamps older than any reveal can last are dropped
    /// first, now and then.
    pub(super) fn reveal_stamp(&mut self, ids: Vec<u64>) {
        // Screen Reader mode reads them out as they are shown.
        self.sr_note_shown(&ids);
        if self.reveal.is_none() || ids.is_empty() {
            return;
        }
        let now = Instant::now();
        if self.reveal_at.len() > 512 {
            let stale = std::time::Duration::from_secs_f32(crate::reveal::MAX_SECS + 1.0);
            self.reveal_at.retain(|_, at| now.saturating_duration_since(*at) <= stale);
        }
        for id in ids {
            self.reveal_at.insert(id, now);
        }
    }

    /// The text-reveal effect for this frame: its look, and when each shown line's reveal
    /// started - its live arrival (`reveal_at`) or the switch to its world (`reveal_shown`),
    /// whichever came last; in New Only, the switch only for a line newer than this window
    /// had shown when it last left the world (`Textdiv::seen`, the console's
    /// `World::console_reveal_anchor`). None when it is off, or on a shell world.
    fn reveal_snapshot(&self, lines: &[(u64, Arc<StyledLine>)], shell: bool) -> Option<output::RevealSnapshot> {
        let reveal = self.reveal.filter(|_| !shell)?;
        let now = Instant::now();
        let fresh = |at: &Instant| now.saturating_duration_since(*at).as_secs_f32() <= crate::reveal::MAX_SECS + 1.0;
        let world = self.session.core.current_world();
        let shown = world.and_then(|w| self.reveal_shown.get(&w.name)).filter(|at| fresh(at)).copied();
        // New Only, just after a switch: the lines that arrived since this window last left
        // the world - the newest ones, so the walk stops at the first one it had shown.
        let unseen: Option<std::collections::HashSet<u64>> = world.filter(|_| self.reveal_new_only && shown.is_some()).map(|w| {
            let seen = self.textdiv.seen(&w.name);
            w.lines.iter().rev()
                .filter(|l| !l.from_archive)
                .filter_map(|l| l.seq.map(|seq| (l.id, seq)))
                .take_while(|(_, seq)| seen.is_none_or(|s| *seq > s))
                .map(|(id, _)| id)
                .collect()
        });
        let mut anchors = HashMap::new();
        if shown.is_none() {
            // No recent switch: only the lines that arrived live are revealing, and there
            // are at most a few hundred stamps - no need to walk every line of the world
            // (an anchor for a line not on screen is never read).
            anchors.extend(self.reveal_at.iter().filter(|(_, at)| fresh(at)).map(|(id, at)| (*id, *at)));
        } else {
            for (id, _) in lines {
                let own = self.reveal_at.get(id).filter(|at| fresh(at)).copied();
                let shown = shown.filter(|_| unseen.as_ref().is_none_or(|u| u.contains(id)));
                let at = match (own, shown) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                if let Some(at) = at {
                    anchors.insert(*id, at);
                }
            }
        }
        Some(output::RevealSnapshot { reveal, anchors })
    }

    /// Some interface showed world `index` through `seq`: this window lets go of its own
    /// held lines of it up to there (more.rs).
    fn release_shown_through(&mut self, index: usize, seq: u64) {
        let Some(world) = self.session.core.worlds.get(index) else { return };
        let newest = world.lines.iter().rev().find_map(|l| l.seq);
        let m = self.more.entry(world.name.clone()).or_default();
        m.release_through(seq, newest);
        let released = m.take_released();
        self.reveal_stamp(released);
    }

    /// This window showed world `index` through `seq` (a release here, a switch): the
    /// server tells every other interface, which lets go of its own held lines up to
    /// there - when the mark moves.
    pub(super) fn report_shown(&mut self, index: usize, seq: Option<u64>) {
        let (Some(seq), Some(name)) = (seq, self.session.core.worlds.get(index).map(|w| w.name.clone())) else { return };
        if self.more.entry(name).or_default().note_shown(seq) {
            let fx = self.session.core.shown_through(index, seq);
            // Only the Send matters; the session sends it (or hands it to the leader).
            let _ = self.session.apply(fx);
        }
    }

    /// The newest line this window draws of world `index` (up to its first held line).
    fn newest_drawn_seq(&self, index: usize) -> Option<u64> {
        let world = self.session.core.worlds.get(index)?;
        match self.more.get(&world.name) {
            Some(m) => m.newest_drawn_seq(world),
            None => world.lines.iter().rev().find_map(|l| l.seq),
        }
    }

    /// The shown world's more-mode state, if it has had any arrivals yet.
    fn more(&self) -> Option<&MoreMode> {
        self.session.core.current_world().and_then(|w| self.more.get(&w.name))
    }

    fn more_mut(&mut self) -> &mut MoreMode {
        let name = self.session.core.current_world().map(|w| w.name.clone()).unwrap_or_default();
        self.more.entry(name).or_default()
    }

    /// Whether the shown world's output is paused.
    pub(super) fn more_paused(&self) -> bool {
        self.more().is_some_and(|m| m.paused)
    }

    /// How many lines this window holds back for the shown world.
    pub(super) fn held_here(&self) -> usize {
        self.more().map_or(0, |m| m.held())
    }

    fn more_mode_enabled(&self) -> bool {
        self.session.core.settings.as_ref().is_some_and(|s| s.more_mode_enabled)
    }

    /// How text that is not a world's output is styled (a shell's screen, the prompt): as
    /// output is, but nothing in it is one of the game's links.
    pub(super) fn unlinked_style(&self) -> StyleOptions {
        StyleOptions { link_key: 0, ..self.style.clone() }
    }

    /// Lines will style differently from now on.
    fn restyle(&mut self) {
        self.style_epoch += 1;
        self.styled.clear();
    }

    /// A keystroke, resolved as every Clay client resolves it.
    fn key_down(&mut self, ks: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let handled = self.key_resolved(ks, window, cx);
        // "This key left link mode" was this key's alone (links.rs).
        self.link_mode_key_ends();
        handled
    }

    fn key_resolved(&mut self, ks: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Any key closes the right-click menu (as the GUI's does); Escape closes the
        // Debug Selection dialog.
        if self.select.menu.take().is_some() | self.input.menu.take().is_some() {
            cx.notify();
        }
        if self.select.debug.is_some() && ks.key == "escape" {
            self.select.debug = None;
            cx.notify();
            return true;
        }
        // While the input method is composing, it has the keys (Enter commits, arrows move
        // within the composition).
        if self.editor.marked.is_some() {
            return false;
        }
        // ^V: the next keystroke goes in as itself (TF's literal-next).
        if self.input.literal_next {
            if let Some(c) = keymap::console_key(ks).and_then(|(code, mods)| crate::input::literal_char(code, mods)) {
                self.input.literal_next = false;
                self.editor.insert(&c.to_string());
                self.typed(cx);
                return true;
            }
            return false; // a bare modifier: still waiting
        }
        // The clipboard. Copy takes the selection, in the input or the output; paste is
        // Ctrl+Shift+V, Shift+Insert or Cmd+V (Ctrl+V is literal-next by the key table);
        // Cmd+X and Cmd+A on a Mac (^X and ^A are Clay's).
        let m = &ks.modifiers;
        let key = ks.key.as_str();
        if key == "c" && (m.platform || (m.control && !m.alt && !m.shift)) && (self.copy_input(false, cx) || self.copy_selection(cx)) {
            return true;
        }
        if (key == "v" && (m.platform || (m.control && m.shift))) || (key == "insert" && m.shift && !m.control) {
            self.paste(cx);
            return true;
        }
        if m.platform && key == "x" {
            return self.copy_input(true, cx);
        }
        if m.platform && key == "a" {
            self.editor.select_all();
            self.input_touched(cx);
            return true;
        }
        let Some((code, mods)) = keymap::console_key(ks) else { return false };
        // Link mode (links.rs) has the keys first: Tab and the arrows step, Enter sends,
        // anything else leaves and goes on as itself.
        self.link_mode_key_starts();
        if self.links.mode.is_some() && self.link_mode_key(code, mods, cx) {
            return true;
        }
        // A walk (src/map) stops on a bare Escape, which then goes on to do what it always
        // does (TF's meta key), as in the console.
        if code == crossterm::event::KeyCode::Esc && mods.is_empty() {
            self.map_stop_walk(cx);
        }
        // A live shell world (src/shell) captures the keyboard: only the world-switch
        // actions run; everything else goes to the PTY. Clipboard shortcuts above still win.
        if self.session.core.current_is_live_shell() {
            use crossterm::event::KeyCode;
            // ^A Space (src/shell/cycle.rs): the ^A waits here for its Space.
            let can = self.can_cycle_shells();
            let bindings = self.keys.bindings().clone();
            let window_len = self.keys.window();
            let (held, step) = self.keys.cycle.shell_step(&bindings, code, mods, Instant::now(), window_len, || can);
            if let Some(held) = held {
                self.send_shell_key(held, cx);
            }
            match step {
                crate::shell::cycle::ShellStep::Switch => {
                    self.run_action(crate::shell::cycle::ACTION, window, cx);
                    return true;
                }
                crate::shell::cycle::ShellStep::Hold => {
                    self.release_held_later(window_len, cx);
                    return true;
                }
                crate::shell::cycle::ShellStep::Pass => {}
            }
            if code == KeyCode::Esc && mods.is_empty() {
                let fx = self.session.core.shell_key(crate::websocket::ShellKey { key: "Escape".into(), ..Default::default() });
                self.after(fx, cx);
                self.shell_esc_armed = Some(Instant::now());
                return true;
            }
            let esc_armed = self.shell_esc_armed.map(|t| t.elapsed() < std::time::Duration::from_millis(500)).unwrap_or(false);
            self.shell_esc_armed = None;
            match crate::shell::keys::classify(code, mods, self.keys.bindings(), esc_armed, self.split.is_some()) {
                crate::shell::keys::Decision::Switch(action) => {
                    self.run_action(&action, window, cx);
                    return true;
                }
                crate::shell::keys::Decision::Forward(k) => {
                    let fx = self.session.core.shell_key(k);
                    self.after(fx, cx);
                    return true;
                }
                crate::shell::keys::Decision::Text(c) => {
                    if c != '\0' {
                        let fx = self.session.core.shell_text(c.to_string());
                        self.after(fx, cx);
                    }
                    return true;
                }
            }
        }
        self.keys.can_cycle = self.can_cycle_shells();
        self.keys.input = (self.editor.cursor, self.editor.text.len());
        let resolved = self.keys.resolve(code, mods, Instant::now());
        // ^A went to the start of the line on the way to its Space.
        if let Some((cursor, _)) = self.keys.put_back.take().filter(|&(_, len)| len == self.editor.text.len()) {
            self.editor.set_cursor(cursor, false);
            self.input_touched(cx);
        }
        // A history search ends at any key but its own.
        match &resolved {
            Resolved::Pending => {}
            Resolved::Action { key, .. } | Resolved::Server(key) if key == "Esc-p" || key == "Esc-n" => {}
            _ => self.editor.end_search(),
        }
        match resolved {
            Resolved::Pending => true,
            Resolved::Server(key) => {
                let kbnum = self.kbnum.take();
                self.kbnum_sign = 1;
                let input = Some(self.input_snapshot());
                let fx = self.session.send(crate::websocket::WsMessage::RunKeyBinding { key, kbnum, input });
                self.after(fx, cx);
                true
            }
            Resolved::Action { action, .. } => {
                self.run_action(&action, window, cx);
                true
            }
            Resolved::NotBound => {
                // Enter sends, bound or not (by the raw key, as app.js and the console do).
                if key == "enter" && !m.control && !m.alt {
                    self.send_line(window, cx);
                    return true;
                }
                // Unbound Shift+arrows extend the selection.
                if m.shift && !m.control && !m.alt && matches!(key, "left" | "right" | "home" | "end") {
                    let e = &mut self.editor;
                    let to = match key {
                        "home" => 0,
                        "end" => e.text.len(),
                        "left" => e.text[..e.cursor].char_indices().last().map_or(0, |(i, _)| i),
                        _ => e.text[e.cursor..].chars().next().map_or(e.cursor, |c| e.cursor + c.len_utf8()),
                    };
                    e.set_cursor(to, true);
                    self.input_touched(cx);
                    return true;
                }
                // %insert off: a typed character replaces the one under the cursor.
                if self.editor.overwrite && !m.control && !m.alt && !m.platform {
                    if let Some(ch) = ks.key_char.as_deref().filter(|c| c.chars().count() == 1 && !c.starts_with(char::is_control)) {
                        self.editor.overwrite(ch);
                        self.typed(cx);
                        return true;
                    }
                }
                // Typed text arrives through the input handler.
                false
            }
        }
    }

    fn can_cycle_shells(&self) -> bool {
        self.mode.lock.is_none() && self.session.core.shell_cycle_target().is_some()
    }

    fn send_shell_key(&mut self, key: crate::websocket::ShellKey, cx: &mut Context<Self>) {
        let fx = self.session.core.shell_key(key);
        self.after(fx, cx);
    }

    /// Text going to the shell without a key (a paste, an input method): a ^A held back
    /// goes first.
    pub(super) fn release_held_key(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.keys.cycle.release() {
            self.send_shell_key(key, cx);
        }
    }

    /// The ^A just held back goes to the shell when no Space comes in time - unless the
    /// window has moved on to another world.
    fn release_held_later(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let world = self.session.core.current;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |v, cx| {
                if let Some(key) = v.keys.cycle.release_due(Instant::now(), wait) {
                    if v.session.core.current == world && v.session.core.current_is_live_shell() {
                        v.send_shell_key(key, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fx = self.session.tick();
        self.after(fx, cx);
        // Import Picture: resend after a lost ack; the connection gone, the uploads too.
        if self.pictures.is_busy() && !self.session.core.is_online() {
            self.pictures_connection_lost(cx);
        }
        self.picture_tick(cx);
        self.report_other_views(cx);
        if let Some(m) = self.media.as_mut() {
            m.poll();
        }
        // A chord left waiting fires its own binding.
        match self.keys.tick(Instant::now()) {
            Some(Resolved::Action { action, .. }) => self.run_action(&action, window, cx),
            Some(Resolved::Server(key)) => {
                let input = Some(self.input_snapshot());
                let fx = self.session.send(crate::websocket::WsMessage::RunKeyBinding { key, kbnum: self.kbnum.take(), input });
                self.after(fx, cx);
            }
            _ => {}
        }
        if matches!(self.session.core.status(), Status::Reconnecting { .. }) {
            cx.notify(); // the countdown
        }
        self.drag_scroll(cx);
        self.blink(cx);
        self.size_popup.tick();
        self.keep_tick(window, cx);
        self.save_cache();
        let clock = chrome::clock_text(self.session.core.settings.as_ref());
        if clock != self.chrome.clock {
            self.chrome.clock = clock;
            cx.notify();
        }
        let times = self.bar_times();
        if times != self.chrome.bar_times {
            self.chrome.bar_times = times;
            cx.notify();
        }
        if crate::native_gui::core::perf::enabled() {
            crate::native_gui::core::perf::report();
        }
    }

    /// Write the world cache once output has been quiet for two seconds (app.js's
    /// debounce), or every 30 seconds while it never is.
    fn save_cache(&mut self) {
        let Some(c) = self.cache.as_mut() else { return };
        let now = Instant::now();
        let rev = self.session.core.cache_revision();
        if rev != c.seen {
            c.seen = rev;
            c.changed = Some(now);
            c.dirty_since.get_or_insert(now);
        }
        let (Some(changed), Some(since)) = (c.changed, c.dirty_since) else { return };
        if now - changed < Duration::from_secs(2) && now - since < Duration::from_secs(30) {
            return;
        }
        c.changed = None;
        c.dirty_since = None;
        // Under the name the server gives itself (none before the first InitialState, or on
        // a clay_web page); the file named by what this window connected to goes only once
        // the new one is written.
        let Some(key) = self.session.core.cache_key().cloned() else { return };
        let worlds = self.session.core.cache_snapshot();
        if !worlds.is_empty() {
            let superseded = self.session.core.take_superseded_cache();
            std::thread::spawn(move || {
                if crate::native_gui::core::cache::save(&key, &worlds) {
                    if let Some(old) = superseded {
                        crate::native_gui::core::cache::forget(&old);
                    }
                }
            });
        }
    }

    fn submit_login(&mut self, cx: &mut Context<Self>) {
        let username = self.login.username.read(cx).value().to_string();
        let password = self.login.password.read(cx).value().to_string();
        if password.is_empty() {
            return;
        }
        let creds = Credentials { username: (!username.is_empty()).then_some(username), password: Some(password), auth_key: None };
        let fx = self.session.login(creds);
        self.after(fx, cx);
    }

    /// The SSH password typed at `ssh_password_screen`: to the SSH link, never kept in
    /// the field.
    fn submit_ssh_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = self.login.ssh_password.read(cx).value().to_string();
        if password.is_empty() {
            return;
        }
        self.login.ssh_password.update(cx, |f, cx| f.set_value("", window, cx));
        let fx = self.session.ssh_password(&password);
        self.after(fx, cx);
    }

    /// The server's display settings, whenever they change.
    /// Attached to another Clay with Kokoro as the engine and its files on this machine:
    /// load the model now, once per voice, so the first line spoken does not wait for
    /// it. (Running Clay itself, the server warms its own, the one that speaks.) The
    /// files are looked for once; a local `/tts install` resets that.
    pub(super) fn warm_kokoro_if_wanted(&mut self) {
        if crate::native_gui::runs_clay() {
            return;
        }
        let Some(s) = self.session.core.settings.as_ref() else { return };
        // This GUI's own text-to-speech.
        let tts = s.tts_for(crate::font_profile::native_key());
        if tts.mode != crate::tts::TtsMode::Kokoro {
            // Switched away: let the model and the audio stream go (nothing without an
            // engine), and warm again should the setting come back.
            self.kokoro_warmed = None;
            if let Some(m) = self.media.as_ref() {
                m.release_kokoro();
            }
            return;
        }
        let voice = tts.voice;
        if self.kokoro_warmed.as_deref().is_some_and(|w| w.is_empty() || w == voice) {
            return;
        }
        // No media backend yet (the window attaches it after construction): try again
        // when there is one, so nothing is marked done here.
        let Some(m) = self.media.as_mut() else { return };
        if !crate::kokoro::install().complete() {
            self.kokoro_warmed = Some(String::new());
            return;
        }
        m.warm_kokoro(&voice);
        self.kokoro_warmed = Some(voice);
    }

    fn apply_settings(&mut self) {
        let Some(s) = self.surf.preview.as_ref().or(self.session.core.settings.as_ref()) else { return };
        self.keys.update(s);
        let mut restyle = false;
        if !s.theme_colors_json.is_empty() && s.theme_colors_json != self.theme_json {
            self.theme_json = s.theme_colors_json.clone();
            self.theme = ThemeColors::from_json(&s.theme_colors_json, &ThemeColors::dark_default());
            self.palette = Palette::from_theme(&self.theme);
            restyle = true;
        }
        // The text-reveal effect: the setting's speed (this GUI's own Super Fast), in the
        // theme's colours.
        let mine = crate::TextReveal::from_name(s.text_reveal_profiles.get(crate::font_profile::native_key()).map_or("off", String::as_str));
        let cps = mine.native_chars_per_second();
        // Screen Reader mode: a line being typed on can't be read.
        let reader = s.screen_reader_for(crate::font_profile::native_key());
        self.reveal = (cps > 0.0 && !reader).then(|| crate::reveal::Reveal::for_gui(cps, self.theme.is_light()));
        self.reveal_new_only = mine.new_only();
        // This GUI's fonts on this OS: its own, or the shared ones (src/font_profile.rs).
        let font = s.font_for(crate::font_profile::native_key());
        if font.size_desktop > 0.0 {
            self.font_size = font.size_desktop;
        }
        // Font and wrapping settings change every line's layout.
        let layout = (s.wrapspace as usize, s.wrap_columns, font.letter_spacing, font.word_spacing);
        if layout != (self.wrapspace, self.wrap_columns, self.letter_spacing, self.word_spacing) {
            (self.wrapspace, self.wrap_columns, self.letter_spacing, self.word_spacing) = layout;
            restyle = true;
        }
        restyle |= self.fonts.set_user(&font.name, font.weight);
        let spell_on = s.spell_check_enabled;
        self.input.clear_on_send = s.clear_input_on_send;
        if s.clear_input_on_send {
            self.input.clear_sent();
        }
        let height = input_view::input_height_of(s);
        if height != self.input_height_seen {
            self.input_height_seen = height;
            self.input.rows = (height as usize).clamp(1, 15);
        }
        self.spell_settings(spell_on);
        let Some(s) = self.surf.preview.as_ref().or(self.session.core.settings.as_ref()) else { return };
        let tokens = Tokens::new(&self.theme, self.theme.is_light());
        if tokens != self.chrome.tokens {
            self.chrome.tokens = tokens;
        }
        self.chrome.clock = chrome::clock_text(Some(s));
        // The server's link key (it comes with each InitialState, which brings this here):
        // a new one makes other marks links, so every line is styled again.
        if self.style.link_key != self.session.core.server_link_key {
            self.style.link_key = self.session.core.server_link_key;
            restyle = true;
        }
        // This GUI's own Color Offset, else the shared one (src/contrast.rs).
        let offset = s.color_offset_for(crate::font_profile::native_key()) as u32;
        if offset != self.style.color_offset_percent || s.show_tags != self.show_tags {
            self.style.color_offset_percent = offset;
            self.show_tags = s.show_tags;
            self.style.discord_emoji = !s.show_tags;
            restyle = true;
        }
        let rgb = |c: &crate::theme::ThemeColor| [c.r, c.g, c.b];
        let decor = DecorOptions {
            show_tags: s.show_tags,
            new_markers: crate::NewIndicator::from_wire(&s.new_indicator, s.new_line_indicator) == crate::NewIndicator::Character && s.textdiv.is_empty(),
            new_background: crate::NewIndicator::from_wire(&s.new_indicator, s.new_line_indicator).glow_start().is_some() && s.textdiv.is_empty(),
            temp_convert: s.temp_convert_enabled,
            accent: rgb(&self.theme.accent),
            hover_bg: rgb(&self.theme.bg_hover),
        };
        if decor != self.decor {
            self.decor = decor;
            restyle = true;
        }
        // The actions, by the core's revision (every assignment of them bumps it).
        if self.matcher_rev != Some(self.session.core.actions_rev) {
            self.matcher_rev = Some(self.session.core.actions_rev);
            self.matcher = ActionMatcher::new(&self.session.core.actions);
            self.surf.actions_changed = true;
            restyle |= self.action_highlight;
        }
        if restyle {
            self.restyle();
        }
    }

    /// A shell world's screen as output rows plus its cursor (src/shell). Each row's id
    /// mixes its index with a hash of its text, so a row that changes re-lays-out while the
    /// unchanged rows stay cached. `None` if the current world is not a shell world.
    fn shell_output(&self) -> Option<(ShellRows, Option<output::ShellCursor>)> {
        use std::hash::{Hash, Hasher};
        const SHELL_ID_BASE: u64 = 0xE000_0000_0000_0000;
        let screen = self.session.core.current_world()?.shell.as_ref()?;
        // A terminal's text is a program's, never the game's: no link marks in it.
        let style = self.unlinked_style();
        // A frozen screen taller than the view (Hide Input gave the rows back when its shell
        // exited) shows as far down as its cursor, under the exit note
        // (`ShellScreen::first_shown_row`); a live one is the view's own size.
        let view_rows = self.scroll.borrow().view_rows.max(1);
        let first = screen.first_shown_row(view_rows.min(u16::MAX as usize) as u16) as usize;
        let shown = if screen.live { usize::MAX } else { view_rows };
        let lines = screen
            .lines
            .iter()
            .enumerate()
            .skip(first)
            .take(shown)
            .map(|(row, text)| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                text.hash(&mut h);
                let id = SHELL_ID_BASE | ((row as u64) << 32) | (h.finish() & 0xffff_ffff);
                (id, Arc::new(crate::native_gui::core::style::style_line(text, &self.palette, &style)))
            })
            .collect();
        let c = &screen.cursor;
        let cursor = (c.visible && (c.row as usize) < screen.lines.len() && (c.row as usize) >= first)
            .then_some(output::ShellCursor { col: c.col, row: c.row - first as u16, shape: c.shape, color: self.palette.fg });
        Some((lines, cursor))
    }

    /// The current world's lines as the output shows them, with their ids.
    fn visible_lines(&mut self) -> Vec<(u64, Arc<StyledLine>)> {
        let Some(world) = self.session.core.current_world() else {
            // No world yet (multiuser, before connecting): the ASCII splash.
            let lines: Vec<(u64, Arc<StyledLine>)> = self
                .session
                .core
                .splash_lines
                .iter()
                .enumerate()
                .map(|(k, l)| (textdiv::DIVIDER_ID / 2 + k as u64, Arc::new(crate::native_gui::core::style::style_line(l, &self.palette, &self.style))))
                .collect();
            self.note_visible(lines.iter().map(|(id, _)| *id).collect());
            return lines;
        };
        let mut out = Vec::with_capacity(world.lines.len());
        // Find's filter is the focused pane's (`/split`).
        let filter = self.find.filtering().filter(|_| !self.drawing_other_pane).map(find::Matcher::new);
        // The seqs are only for placing TF's %textdiv divider: built while a visit is on.
        let want_seqs = self.textdiv.visit.is_some() && filter.is_none();
        let mut seqs = Vec::with_capacity(if want_seqs { world.lines.len() } else { 0 });
        let mut styler = Styler {
            styled: &mut self.styled,
            palette: &self.palette,
            style: &self.style,
            decor: &self.decor,
            matcher: self.action_highlight.then_some(&self.matcher),
            world: &world.name,
            me: self.session.core.display_id,
        };
        // Nothing below a line more-mode holds back is drawn (more.rs): released lines
        // come out at the bottom, never in above something already shown.
        let mut holding = false;
        let more = self.more.get(&world.name).filter(|m| m.held() > 0);
        for line in &world.lines {
            holding |= more.is_some_and(|m| m.is_held(line.id));
            if holding || line.is_hidden(self.show_tags) {
                continue;
            }
            // F4: only the lines containing Find's text.
            // Both read the text drawn (F2 shows a rewritten line's original).
            let shown = line.shown(self.show_tags);
            if filter.as_ref().is_some_and(|f| !f.matches(&find::plain(shown))) {
                continue;
            }
            // A grep window: only the lines matching its pattern.
            if self.mode.grep.as_ref().is_some_and(|g| !g.matches(shown)) {
                continue;
            }
            if want_seqs {
                seqs.push(line.seq.filter(|_| !line.from_archive));
            }
            out.push((line.id, styler.line(line)));
        }
        // The styled lines kept are those of the worlds on screen here: this one's and, split,
        // the other pane's. Only the focused pane's drawing prunes, as it knows both: the
        // other pane's, drawn last, used to keep its own world's alone, so whenever it held
        // far fewer lines (the Activity world) every frame ended with the focused pane's
        // gone, and a click on a link there found no line to follow (user report 2026-11-05:
        // links dead in a split until Shift+Tab).
        let other = if self.drawing_other_pane { None } else { self.split_other().and_then(|i| self.session.core.worlds.get(i)) };
        let shown = world.lines.len() + other.map_or(0, |w| w.lines.len());
        if !self.drawing_other_pane && self.styled.len() > 2 * shown + 1024 {
            let live: std::collections::HashSet<u64> = world.lines.iter().chain(other.into_iter().flat_map(|w| w.lines.iter())).map(|l| l.id).collect();
            self.styled.retain(|id, _| live.contains(id));
        }
        // TF's %textdiv divider for this visit (not in a filtered view).
        if let Some(at) = self.textdiv.place(&seqs).filter(|_| want_seqs) {
            let settings = self.session.core.settings.as_ref();
            let rows: Vec<(u64, Arc<StyledLine>)> = match self.textdiv.visit.as_ref().map(|v| v.1.as_str()) {
                Some("clear") => {
                    // One more than the whole rows that fit: following the bottom, the view
                    // also paints the part-row above them, where the last line would show.
                    let n = self.scroll.borrow().view_rows.max(1) as u64 + 1;
                    (0..n).map(|k| (textdiv::DIVIDER_ID + k, Arc::new(StyledLine::default()))).collect()
                }
                _ => {
                    let text = settings.map_or("=====", |s| s.textdiv_str.as_str());
                    vec![(textdiv::DIVIDER_ID, Arc::new(crate::native_gui::core::style::style_line(text, &self.palette, &self.style)))]
                }
            };
            out.splice(at..at, rows);
        }
        self.note_visible(out.iter().map(|(id, _)| *id).collect());
        out
    }

    /// The output area: the one pane, or a split's two with the bar between them (the top
    /// pane's), each drawn by `pane_body` - the other pane with its state swapped in.
    fn panes_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let focused = self.pane_body(false, cx);
        let Some(other_on_top) = self.split.as_ref().map(|p| p.on_top) else { return focused };
        let Some(other) = self.in_other_pane(|this| this.pane_body(true, cx)) else { return focused };
        // The bar between them is the top pane's: grey while the bottom one has the focus.
        let bar = if other_on_top {
            self.in_other_pane(|this| this.pane_bar(false, cx)).unwrap_or_else(|| div().into_any_element())
        } else {
            self.pane_bar(true, cx)
        };
        let _ = window;
        let (top, bottom) = if other_on_top { (other, focused) } else { (focused, other) };
        // The top pane its lines (`/split -n`, a drag of the bar: split.rs), else half; it
        // gives way to the bottom pane's one line when the window is short. Each says how
        // high it was laid out, for a drag to measure from.
        let one_line = px(self.pane_height(1, cx));
        let top_basis = self.split_size.top_lines.map(|n| px(self.pane_height(n, cx)));
        let pane = |el: gpui::AnyElement, h: std::rc::Rc<std::cell::Cell<f32>>| {
            div()
                .relative()
                .flex_shrink(1.0)
                .min_h(one_line)
                .child(gpui::canvas(move |bounds, _, _| h.set(f32::from(bounds.size.height)), |_, _, _, _| {}).absolute().size_full())
                .child(el)
        };
        let top = match top_basis {
            Some(basis) => pane(top, self.split_size.top_h.clone()).flex_grow(0.0).flex_basis(basis),
            None => pane(top, self.split_size.top_h.clone()).flex_grow(1.0).flex_basis(px(0.0)),
        };
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // The two panes and the bar as the one pane they would be, for the size popup.
            .child(output::whole_probe(self.size_popup.whole.clone(), self.text_size(), self.fonts.clone()))
            .child(top)
            .child(bar)
            .child(pane(bottom, self.split_size.bottom_h.clone()).flex_grow(1.0).flex_basis(px(0.0)))
            .into_any_element()
    }

    /// One pane's output: the current world's (the other pane's while `in_other_pane`).
    /// `other`: the pane without the focus, whose mouse is its own (split.rs).
    fn pane_body(&mut self, other: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.session.core.current_world().is_some_and(|w| w.showing_splash) {
            // Nothing lays the output out here, so the pane is measured for it.
            return self.splash().child(output::view_probe(self.scroll.clone(), self.text_size(), self.fonts.clone())).into_any_element();
        }
        // The last layout found the mouse on another link than the one lit (text scrolled
        // under it): that one now.
        if let Some(now) = self.scroll.borrow_mut().take_hover() {
            self.select.hover_link = now;
        }
        // A shell world draws its grid with no wrapping and the real cursor; an
        // ordinary world draws its (wrapped, selectable) lines.
        let shell = self.shell_output();
        let (lines, shell_cursor) = match shell {
            Some((lines, cursor)) => (lines, cursor),
            None => (self.visible_lines(), None),
        };
        let is_shell = shell_cursor.is_some() || self.session.core.current_world().is_some_and(|w| w.shell.is_some());
        let reveal = self.reveal_snapshot(&lines, is_shell);
        let snapshot = OutputSnapshot {
            lines,
            background: self.palette.bg,
            font_size: self.text_size(),
            fonts: self.fonts.clone(),
            wrapspace: if is_shell { 0 } else { self.wrapspace },
            wrap_columns: if is_shell { 0 } else { self.wrap_columns },
            letter_spacing: self.letter_spacing,
            word_spacing: self.word_spacing,
            style_epoch: self.style_epoch,
            // The glow's first colour (New Background, or its Custom scheme).
            new_glow_start: self
                .session
                .core
                .settings
                .as_ref()
                .and_then(|s| crate::NewIndicator::from_wire(&s.new_indicator, s.new_line_indicator).glow_start())
                .unwrap_or(crate::newbg::GREEN)
                .array(),
            scroll: self.scroll.clone(),
            selection: self.selection_ranges(),
            selection_bg: [self.theme.selection_bg.r, self.theme.selection_bg.g, self.theme.selection_bg.b],
            hover_link: self.select.hover_link.clone(),
            chosen_link: self.chosen_link(),
            bar_thumb: self.chrome.tokens.muted,
            bar_thumb_hot: self.chrome.tokens.fg2,
            bar_hot: self.select.bar_hot(),
            shell_cursor,
            reveal,
            auto_size: !is_shell && self.session.core.settings.as_ref().is_some_and(|s| s.auto_size_for(crate::font_profile::native_key())),
        };
        let link = self.select.hover_link.is_some();
        let bar = self.select.bar_hot();
        let review = if other { Vec::new() } else { std::mem::take(&mut self.a11y.review) };
        div()
            .id(if other { "output-other" } else { "output" })
            // A log of lines for a screen reader to review (a11y.rs); never live - new lines
            // are read out by the Screen Reader mode's own region, once.
            .role(gpui::accesskit::Role::Log)
            .aria_label(if other { "Other pane" } else { "Output" })
            .a11y_synthetic_children(move |b| a11y::add_review_lines(b, review))
            .size_full()
            .map(|d| if bar { d.cursor_default() } else if link { d.cursor_pointer() } else { d.cursor_text() })
            // Off the output (the bar is on its edge): the bar is no longer lit, and no
            // link of this pane's is under the mouse (its panel goes with it).
            .on_hover(cx.listener(move |this, hovered: &bool, _w, cx| {
                if *hovered {
                    return;
                }
                if this.select.bar_hover {
                    this.select.bar_hover = false;
                    cx.notify();
                }
                if other {
                    this.in_other_pane(|this| this.output_unhover(cx));
                } else {
                    this.output_unhover(cx);
                }
            }))
            .when(!other, |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _w, cx| this.output_mouse_down(ev, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _w, cx| this.output_mouse_down(ev, cx)))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _w, cx| this.output_mouse_move(ev, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, ev: &MouseUpEvent, _w, cx| {
                        this.output_mouse_up(ev, cx);
                        this.send_clicked_link(cx);
                    }))
            })
            // The other pane of a split: its own selection, links and wheel; a plain click
            // moves the focus there (split.rs).
            .when(other, |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _w, cx| this.other_pane_mouse_down(ev, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _w, cx| this.other_pane_mouse_down(ev, cx)))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _w, cx| this.other_pane_mouse_move(ev, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, ev: &MouseUpEvent, _w, cx| this.other_pane_mouse_up(ev, cx)))
                    .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _w, cx| {
                        this.other_pane_wheel(ev, cx);
                        cx.stop_propagation();
                    }))
            })
            .child(output_view(snapshot))
            // What a command link sends, beside it (links.rs).
            .children(self.link_panel())
            .into_any_element()
    }

    /// The connection's state, while it isn't simply online (the status bar shows it
    /// beside the world).
    fn connection_note(&self) -> Option<String> {
        Some(match self.session.core.status() {
            Status::Online => return None,
            Status::Idle | Status::Connecting { .. } => format!("Connecting to {}…", self.session.target.key()),
            Status::LoggingIn => "Logging in…".into(),
            Status::NeedLogin { .. } => "Log in".into(),
            Status::CertMismatch(_) => "The server's certificate has changed".into(),
            Status::UnknownServer { .. } => "First connection to this server".into(),
            Status::NeedSshPassword(ask) => format!("SSH password for {}", ask.login),
            Status::Reconnecting { at, reason, .. } => {
                let secs = at.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
                format!("Reconnecting in {secs} s ({reason})")
            }
            Status::Stopped(why) => why.clone(),
        })
    }

    /// Tell the server how much the output shows (it sizes more-mode, history and a shell
    /// world's PTY by it).
    /// After a scroll up the user made: within two screens of the top of what this window
    /// holds of the world, ask the server for what is older - its memory, then its archive
    /// (`ClientCore::request_history`). Only ever for the user's scroll: live output, a
    /// world switch and the startup catch-up never ask. A world shorter than the window
    /// asks too, since nothing there can scroll.
    fn ask_history(&mut self) {
        if !std::mem::take(&mut self.history_check) {
            return;
        }
        let near_top = {
            let scroll = self.scroll.borrow();
            scroll.rows_above_after_pending() < scroll.view_rows.max(1) * 2
        };
        if near_top {
            let world = self.session.core.current;
            let fx = self.session.core.request_history(world, Instant::now());
            let _ = self.session.apply(fx);
        }
    }

    /// The worlds this window is scrolled back in - the shown one, a split's other pane -
    /// which the core then leaves untrimmed (`World::trim`), so what the user is reading
    /// (archive lines included) stays put.
    fn report_pinned(&mut self) {
        let mut pinned = Vec::new();
        if !self.scroll.borrow().follow {
            pinned.push(self.session.core.current);
        }
        if let (Some(pane), Some(other)) = (self.split.as_ref(), self.split_other()) {
            if !pane.follows() {
                pinned.push(other);
            }
        }
        self.session.core.set_pinned(&pinned);
    }

    /// Hide Input (main.rs `App::console_hides_chrome`): the world on screen is a live shell
    /// world with it on and the output is not split, so the window draws no status bar and
    /// no input bar, and the output (the terminal) takes their rows. Keys reach the shell
    /// from the root view as before; an input method has `ime_without_input`'s handler.
    pub(super) fn hides_chrome(&self) -> bool {
        self.split.is_none() && self.session.core.current_hides_input()
    }

    fn report_view(&mut self) {
        // The rows and font cells the output held when last laid out - measured there, not
        // estimated from the window: a column count from the window's width and a nominal
        // cell made a shell's PTY wider than the output beside a panel or in a wider font,
        // wrapping its rows.
        let (rows, cols) = {
            let scroll = self.scroll.borrow();
            (scroll.view_rows.max(1), scroll.view_cols.max(1))
        };
        let fx = self.session.core.set_view(rows, cols);
        let _ = self.session.apply(fx);
    }

    /// The GUI's splash (app.js `renderOutput` in WEBVIEW_MODE): the logo and two lines,
    /// centred, in the output's font - and under them what Clay has said in this world
    /// since (`World::splash_notices`: a connection that failed, a reload's notice), which
    /// the console draws under its art. The picture alone hid them.
    fn splash(&self) -> gpui::Div {
        let notices: Vec<String> = self
            .session
            .core
            .current_world()
            .map(|w| w.splash_notices().into_iter().map(crate::util::strip_ansi_codes).collect())
            .unwrap_or_default();
        let mut splash = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .font_family(self.fonts.primary.clone())
            .text_size(px(self.text_size()))
            .line_height(gpui::relative(1.0))
            .child(gpui::img(assets::LOGO).size(px(200.0)))
            .child(div().italic().text_color(hsla([0xff, 0x87, 0xff])).child("A 90dies mud client written today"))
            .child(div().text_color(hsla([0x88, 0x88, 0x88])).child("/help for how to use clay"));
        if !notices.is_empty() {
            // A blank row, then the lines, each centred and free to wrap.
            splash = splash.child(div().h(px(self.text_size())));
            for text in notices {
                splash = splash.child(div().max_w(gpui::relative(0.9)).text_center().text_color(hsla(self.palette.fg)).child(text));
            }
        }
        splash
    }

    fn panel(&self) -> gpui::Div {
        div()
            .p_6()
            .gap_3()
            .flex()
            .flex_col()
            .rounded_lg()
            .bg(hsla([self.theme.status_bar_bg.r, self.theme.status_bar_bg.g, self.theme.status_bar_bg.b]))
            .text_color(hsla(self.palette.fg))
    }

    fn login_screen(&self, multiuser: bool, error: Option<String>, cx: &mut Context<Self>) -> impl IntoElement {
        let mut form = self.panel().w(px(360.0)).child(div().text_size(px(18.0)).child(format!("Log in to {}", self.session.target.key())));
        if multiuser {
            form = form.child(Input::new(&self.login.username));
        }
        form = form.child(Input::new(&self.login.password));
        if let Some(e) = error {
            form = form.child(div().text_size(px(13.0)).text_color(hsla([0xf0, 0xa0, 0x7a])).child(e));
        }
        form = form.child(
            Button::new("login").primary().label("Log in").on_click(cx.listener(|this, _, _window, cx| this.submit_login(cx))),
        );
        div().size_full().flex().items_center().justify_center().child(form)
    }

    /// The SSH login needs a password (user request 2026-12-12): asked here, as `ssh`
    /// asks on a terminal, with the host key's fingerprint when this is the first
    /// connection to it.
    fn ssh_password_screen(&self, ask: &crate::native_gui::core::client::SshPasswordAsk, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = |s: &str| div().font_family(self.fonts.primary.clone()).text_size(px(12.0)).child(s.to_string());
        let mut form = self.panel().w(px(420.0)).child(div().text_size(px(18.0)).child(format!("Password for {}", ask.login)));
        if let Some(fingerprint) = &ask.new_host_key {
            form = form
                .child(div().text_size(px(13.0)).child("First connection to this host. Check its key's fingerprint before sending a password:"))
                .child(mono(fingerprint));
        }
        form = form.child(Input::new(&self.login.ssh_password));
        if ask.refused {
            form = form.child(div().text_size(px(13.0)).text_color(hsla([0xf0, 0xa0, 0x7a])).child("Permission denied, please try again."));
        }
        form = form.child(
            div()
                .flex()
                .gap_2()
                .child(Button::new("ssh-login").primary().label("Connect").on_click(cx.listener(|this, _, window, cx| this.submit_ssh_password(window, cx))))
                .child(Button::new("ssh-quit").label("Don't connect").on_click(cx.listener(|this, _, _w, cx| {
                    this.session.decline_ssh_password();
                    cx.quit();
                }))),
        );
        div().size_full().flex().items_center().justify_center().child(form)
    }

    /// A follower's, in place of the login or certificate screen (the main window's to answer).
    fn leader_screen(&self) -> impl IntoElement {
        div().size_full().flex().items_center().justify_center().child(self.panel().child("Waiting for the main window to connect."))
    }

    fn mismatch_screen(&self, host: &str, old: &str, new: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = |s: &str| div().font_family(self.fonts.primary.clone()).text_size(px(12.0)).child(s.to_string());
        div().size_full().flex().items_center().justify_center().child(
            self.panel()
                .w(px(560.0))
                .child(div().text_size(px(18.0)).child(format!("The certificate of {host} has changed")))
                .child(div().text_size(px(14.0)).child(
                    "This happens when the server was reinstalled or its certificate regenerated, or when someone is intercepting the connection. Connect only if you know why it changed.",
                ))
                .child(div().text_size(px(13.0)).child("Before:"))
                .child(mono(old))
                .child(div().text_size(px(13.0)).child("Now:"))
                .child(mono(new))
                .child(self.trust_buttons("Trust the new certificate", cx)),
        )
    }

    fn trust_buttons(&self, trust: &'static str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .gap_2()
            .child(Button::new("trust").label(trust).on_click(cx.listener(|this, _, _w, cx| {
                let fx = this.session.trust_cert();
                this.after(fx, cx);
            })))
            .child(Button::new("quit").primary().label("Don't connect").on_click(|_, _w, cx| cx.quit()))
    }

    /// `Status::UnknownServer` (app.js `askAboutUnknownServer`).
    fn unknown_server_screen(&self, host: &str, fingerprint: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().items_center().justify_center().child(
            self.panel()
                .w(px(560.0))
                .child(div().text_size(px(18.0)).child(format!("First connection to {host}")))
                .child(div().text_size(px(14.0)).child(crate::login2::ASK))
                .child(div().text_size(px(13.0)).child("Its certificate's fingerprint:"))
                .child(div().font_family(self.fonts.primary.clone()).text_size(px(12.0)).child(fingerprint.to_string()))
                .child(self.trust_buttons("Trust it and log in", cx)),
        )
    }
}

impl Focusable for ClayView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ClayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_find(window, cx);
        // Screen readers (a11y.rs): one noticed for the first time turns Screen Reader mode
        // on for a window that never chose; the output's node lists the newest lines.
        self.sr_detect(window, cx);
        self.a11y.review = self.review_lines(window);
        if let Some(at) = STARTED.get() {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                crate::debug_log(true, &format!("native-gui: first frame {} ms after start", at.elapsed().as_millis()));
                // The graphics stack is up now, and may have put fatal-signal handlers of
                // its own in: ours again, in front of (and passing on to) theirs.
                crate::crashlog::reinstall_fatal_handlers();
            }
        }
        // An earlier Clay here that crashed (src/crashlog.rs): said once, in the first world
        // this window shows once it is online (a line added before InitialState is lost)
        // and off its splash (which draws no output lines, and whose end flushes them).
        if !self.is_follower() && self.session.core.is_online() && self.session.core.current_world().is_some_and(|w| !w.showing_splash) {
            static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !TOLD.swap(true, std::sync::atomic::Ordering::Relaxed) {
                for notice in crate::crashlog::take_notices() {
                    self.client_line(&notice, cx);
                }
            }
        }
        // What a crash should say about this window's state (crashlog's CRASH CONTEXT).
        if let Some(w) = self.session.core.current_world() {
            crate::crashlog::set_context("world", format!("{:?} lines={}", w.name, w.lines.len()));
        }
        if let Some(s) = self.session.core.settings.as_ref() {
            crate::crashlog::set_context("new_indicator", crate::NewIndicator::from_wire(&s.new_indicator, s.new_line_indicator).name().to_string());
        }
        self.run_later(window, cx);
        self.link_mode_follows_world();
        self.report_view();
        self.report_pinned();
        self.ask_history();
        // A `/window` takes its main window's, which a Transparency being previewed is on.
        let alpha = self.link.leader.as_ref().and_then(|l| l.upgrade()).map_or_else(|| self.transparency(), |l| l.read(cx).transparency());
        self.opacity.apply(window, alpha);
        self.titlebar.apply(window, !self.chrome.tokens.light);
        let shown = appmenu::Shown::of(&self.session.core);
        let owns_connection = self.link.leader.is_none();
        self.app_menu.apply(window, shown, owns_connection, cx);
        if owns_connection {
            self.badge.apply(window, self.session.core.activity);
        }
        let need_login = matches!(self.session.core.status(), Status::NeedLogin { .. } | Status::NeedSshPassword(_)) && !self.is_follower();
        if need_login && !self.login_focused {
            // The cursor goes where typing starts: the name in multiuser mode, else the password.
            let multiuser = matches!(self.session.core.status(), Status::NeedLogin { multiuser: true, .. });
            let ssh = matches!(self.session.core.status(), Status::NeedSshPassword(_));
            let field = if ssh {
                &self.login.ssh_password
            } else if multiuser && self.login.username.read(cx).value().is_empty() {
                &self.login.username
            } else {
                &self.login.password
            };
            field.update(cx, |f, cx| f.focus(window, cx));
            self.login_focused = true;
        } else if !need_login && self.login_focused {
            self.login_focused = false;
            window.focus(&self.focus, cx);
        }
        let body = match self.session.core.status().clone() {
            // The main window logs in and answers for the certificate for every window.
            Status::NeedLogin { .. } | Status::CertMismatch(_) | Status::UnknownServer { .. } | Status::NeedSshPassword(_) if self.is_follower() => self.leader_screen().into_any_element(),
            Status::NeedLogin { multiuser, error } => self.login_screen(multiuser, error, cx).into_any_element(),
            Status::NeedSshPassword(ask) => self.ssh_password_screen(&ask, cx).into_any_element(),
            Status::CertMismatch(m) => self.mismatch_screen(&m.host, &m.old_fingerprint, &m.new_fingerprint, cx).into_any_element(),
            Status::UnknownServer { host, fingerprint } => self.unknown_server_screen(&host, &fingerprint, cx).into_any_element(),
            _ => self.panes_body(window, cx),
        };
        // A grep window shows its matches and nothing else (app.js GREP_MODE).
        let grep = self.mode.grep.is_some();
        // The icon bar: a row above or below the output, or a column beside it (Icon Bar,
        // this window's own), always outside the tabs. Whatever isn't taken here is the
        // bottom row.
        let icon_place = self.icon_bar_place();
        let mut icon_bar = if grep { None } else { self.icon_bar(&icon_place, cx) };
        let icon_top = if icon_place == "top" { icon_bar.take() } else { None };
        let icon_left = if icon_place == "left" { icon_bar.take() } else { None };
        let icon_right = if icon_place == "right" { icon_bar.take() } else { None };
        let drop_tint = {
            let mut tint = self.chrome.tokens.accent;
            tint.a = 0.12;
            tint
        };
        // The world tabs: a strip above or below the output, or a column beside it (Tabs,
        // this window's own). Whatever isn't taken here is the bottom strip.
        let tabs_mode = self.tabs_mode();
        let mut tabs = if grep { None } else { self.tabs_ribbon(cx) };
        let tabs_top = if tabs_mode == "top" { tabs.take() } else { None };
        let tabs_left = if tabs_mode == "left" { tabs.take() } else { None };
        let tabs_right = if tabs_mode == "right" { tabs.take() } else { None };
        let stats = if grep { None } else { self.stats_panel(cx) };
        // The map pane (`/map`): beside the output, before a right tab column.
        self.map_watch_if_changed(cx);
        self.map_refresh_pick(cx);
        let map_pane = if grep { None } else { self.map_pane(window, cx) };
        // The status bar is the bottom pane's: the other pane's while a split's top pane has
        // the focus, grey then.
        let hides_chrome = self.hides_chrome();
        let status_bar = (!grep && !hides_chrome).then(|| match self.split.as_ref().map(|p| p.on_top) {
            Some(false) => self.in_other_pane(|this| this.status_bar(false, window, cx)).unwrap_or_else(|| self.status_bar(true, window, cx)),
            _ => self.status_bar(true, window, cx),
        });
        let show_input = !grep && !hides_chrome && !matches!(self.session.core.status(), Status::NeedLogin { .. } | Status::CertMismatch(_) | Status::UnknownServer { .. } | Status::NeedSshPassword(_));
        let input_bar = show_input.then(|| self.input_bar(window, cx));
        // With no input field painted there would be no input handler at all this frame
        // (GPUI keeps the ones registered while painting), so no IME: one more, here.
        let ime = hides_chrome.then(|| self.ime_without_input(cx));
        let context_menu = self.context_menu(cx);
        let find_popups = self.find_popups(window, cx);
        let input_menu = self.input_menu(cx);
        let debug_dialog = self.debug_dialog(window, cx);
        div()
            .track_focus(&self.focus)
            .key_context(MAIN_CONTEXT)
            .on_action(cx.listener(|this, _: &MainTab, window, cx| this.main_key("tab", window, cx)))
            .on_action(cx.listener(|this, _: &MainTabPrev, window, cx| this.main_key("shift-tab", window, cx)))
            .on_action(cx.listener(|this, _: &MainCopyCtrl, window, cx| this.main_key("ctrl-c", window, cx)))
            .on_action(cx.listener(|this, _: &MainCopyCmd, window, cx| this.main_key("cmd-c", window, cx)))
            .map(|root| appmenu::listen(root, cx))
            // In the accessibility tree, so the input below can claim the screen reader's
            // focus while this holds the keyboard's.
            .id("clay-main")
            .role(gpui::accesskit::Role::Group)
            .aria_label("Clay")
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(self.palette.bg))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                // Esc while dragging a bar leaves it where it was.
                if ev.keystroke.key == "escape" && this.bar_move_cancel(cx) {
                    cx.stop_propagation();
                    return;
                }
                // A text field (login, Find, Search) has the keys while it's focused.
                if !this.focus.is_focused(window) {
                    return;
                }
                if this.key_down(&ev.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _window, cx| this.wheel_scroll(ev, cx)))
            // Dragging the font slider, the input's top edge, the scroll bar's thumb or a
            // bar (the tabs, the icon bar) to another edge, and the end of a press.
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                this.bar_move_drag(ev, window, cx);
                this.bar_drag(ev, cx);
                this.split_bar_drag(ev, cx);
                if this.chrome.slider_drag {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.slide_to(ev.position.x, cx);
                    } else {
                        this.chrome.slider_drag = false;
                    }
                }
                if this.input.resize_drag.is_some() {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.input_resize_to(f32::from(ev.position.y), cx);
                    } else {
                        this.input_resize_end(cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                    this.chrome.slider_drag = false;
                    this.chrome.closed_by_press = None;
                    this.input_resize_end(cx);
                    this.bar_release(cx);
                    this.bar_move_release(cx);
                    this.split_bar_up();
                }),
            )
            // Import Picture: pictures dropped onto the window (a tint while they're over it).
            .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.bg(drop_tint))
            .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, _window, cx| {
                // A --grep window has no input line to put the link in.
                if !grep {
                    this.import_pictures(paths.paths().to_vec(), cx);
                }
            }))
            .child(picture::drop_after_typing_fix())
            .child(activity::watch_mouse(cx.entity().downgrade()))
            .children(icon_top)
            .children(tabs_top)
            // The output between the side columns (Tabs, Icon Bar: Left/Right).
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .children(icon_left)
                    .children(tabs_left)
                    .child(div().flex_1().min_w_0().h_full().child(body))
                    .children(map_pane)
                    .children(tabs_right)
                    .children(icon_right),
            )
            .children(stats)
            .children(tabs)
            .children(icon_bar)
            .children(status_bar)
            .children(input_bar)
            .children(ime)
            .children(self.sr_announcer(window))
            .children(find_popups)
            .children(context_menu)
            .children(input_menu)
            .children(debug_dialog)
            .children(self.surf.stack.render())
            .children(self.size_popup_layer())
            .children(self.bar_drop_layer())
    }
}

gpui::actions!(clay_main, [MainTab, MainTabPrev, MainCopyCtrl, MainCopyCmd]);

const MAIN_CONTEXT: &str = "ClayMain";

/// gpui-component's root binds Tab, Shift+Tab and Copy for itself (focus order, its own
/// text selection), and GPUI runs bindings before key listeners. In the main view they
/// are Clay's keys: bound here in a deeper context, they go to the root only while a text
/// field or a dialog has the focus.
pub(super) fn bind_main_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", MainTab, Some(MAIN_CONTEXT)),
        KeyBinding::new("shift-tab", MainTabPrev, Some(MAIN_CONTEXT)),
        KeyBinding::new("ctrl-c", MainCopyCtrl, Some(MAIN_CONTEXT)),
        KeyBinding::new("cmd-c", MainCopyCmd, Some(MAIN_CONTEXT)),
    ]);
    windows::emoji::bind_keys(cx);
    windows::bar_editor::bind_keys(cx);
    kit::bind_list_keys(cx);
    windows::keybind_editor::bind_keys(cx);
}

impl ClayView {
    fn main_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            cx.propagate();
            return;
        }
        if let Ok(k) = Keystroke::parse(key) {
            self.key_down(&k, window, cx);
        }
    }
}

/// Open the main window and run the session in it.
pub fn run(session: Session, events: mpsc::UnboundedReceiver<NetInput>) {
    let _ = STARTED.set(Instant::now());
    gpui_platform::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        gpui_component::init(cx);
        bind_main_keys(cx);
        // The web client's output is `-webkit-font-smoothing: antialiased`, which WebKit
        // (Linux, macOS) honours with grayscale text. WebView2 is Chromium, which ignores
        // it on Windows and draws ClearType - so there, keep the system's rendering.
        #[cfg(not(target_os = "windows"))]
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        let fonts = fonts::load(cx);
        // The launcher entry docks attach the activity badge to (Linux).
        crate::desktop::ensure_desktop_file();
        // A restart's window opens where the last one was (keep.rs).
        let kept = crate::keptwindow::take(crate::keptwindow::NATIVE);
        let how = ViewWindow { title: "Clay".into(), size: (800.0, 600.0), is_main: true, leader: None, origin: None, kept };
        let (main, main_window) = match open_view_window(cx, fonts, session, Some(events), viewmode::ViewMode::default(), how) {
            Ok(opened) => opened,
            // Said, not a panic: nothing in Clay is broken, this machine's graphics
            // refused the window (what `native_gui::gpu_plan` could not work around).
            Err(e) => {
                if crate::native_gui::runs_clay() {
                    crate::quit_in_process_clay();
                }
                crate::native_gui::fail(format!("Clay could not open its window ({e}). `clay --console` runs Clay in the terminal instead."));
            }
        };
        // Running Clay itself: what /quit does before the process ends (the archive
        // flushed, the TLS proxies ended, the router's port back), as the WebView GUI does.
        if crate::native_gui::runs_clay() {
            cx.on_app_quit(|_| {
                crate::quit_in_process_clay();
                async {}
            })
            .detach();
        }
        // macOS's menu bar: the hamburger's items (a Linux panel's app menu is per window).
        #[cfg(target_os = "macos")]
        appmenu::mac::install(main.clone(), main_window, cx);
        // The other windows are this one's: closing it closes Clay.
        let main_id = main_window.window_id();
        cx.on_window_closed(move |cx, id| {
            if id == main_id {
                cx.quit();
            }
        })
        .detach();
        // Redraw when a Discord emoji arrives or an animated one moves to its next frame.
        let (repaint_tx, mut repaint) = mpsc::unbounded();
        emoji::set_repaint(repaint_tx);
        let repaint_view = main.clone();
        cx.spawn(async move |cx| {
            while repaint.next().await.is_some() {
                if repaint_view.update(cx, |v, cx| v.repaint_all(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}

/// How a window of output opens.
pub(super) struct ViewWindow {
    pub title: SharedString,
    pub size: (f32, f32),
    /// The main window (it keeps the disk cache).
    pub is_main: bool,
    /// A `/window` or `--grep` window: the window whose connection it shares.
    pub leader: Option<gpui::WeakEntity<ClayView>>,
    /// Where its top left goes (`None`: centred on the screen).
    pub origin: Option<gpui::Point<gpui::Pixels>>,
    /// The main window a restart handed over (keep.rs): its bounds, state and zoom
    /// instead of `size` and `origin`.
    pub kept: Option<crate::keptwindow::KeptWindow>,
}

/// A window of output: the main window, with its connection's reports on `events`, or a
/// `/window` / `--grep` window following it (see `follow`). Its view and window, or
/// `None` if no window could open.
pub(super) fn open_view_window(
    cx: &mut App,
    fonts: Fonts,
    session: Session,
    events: Option<mpsc::UnboundedReceiver<NetInput>>,
    mode: viewmode::ViewMode,
    how: ViewWindow,
) -> Result<(gpui::WeakEntity<ClayView>, gpui::AnyWindowHandle), String> {
    let ViewWindow { title, size: (w, h), is_main, leader, origin, kept } = how;
    // A follower's connection is already up (its leader's): only a window with its own starts one.
    let starts = events.is_some();
    let (window_bounds, display_id) = match &kept {
        Some(kept) => keep::opening(kept, cx),
        None => (
            WindowBounds::Windowed(match origin {
                Some(origin) => Bounds::new(origin, size(px(w), px(h))),
                None => Bounds::centered(None, size(px(w), px(h)), cx),
            }),
            None,
        ),
    };
    let mut view = None;
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
                display_id,
                titlebar: Some(TitlebarOptions { title: Some(title), ..Default::default() }),
                // Wayland's app id; X11 takes `set_app_id` (below). Docks match the window
                // to clay.desktop by it (src/desktop.rs).
                app_id: Some("clay".into()),
                icon: crate::desktop::window_icon(),
                ..Default::default()
            },
            |window, cx| {
                window.set_app_id("clay");
                let v = cx.new(|cx| {
                    let mut v = ClayView::new(fonts, session, window, cx);
                    // Only the main window keeps the disk cache, and is kept for a restart.
                    if is_main {
                        v.cache = Some(CacheSaver::default());
                        v.keep = Some(keep::Keep::opened(kept.as_ref(), window));
                        if let Some(zoom) = kept.as_ref().and_then(keep::resumed_zoom) {
                            v.zoom = zoom;
                        }
                    }
                    v.mode = mode;
                    v.link.leader = leader;
                    // The window with the connection plays the sounds.
                    if starts {
                        v.media = Some(crate::native_gui::core::media::Media::new(emoji::runtime()));
                        v.warm_kokoro_if_wanted();
                    }
                    v
                });
                window.focus(&v.focus_handle(cx), cx);
                view = Some(v.clone());
                // gpui-component's root: its dialogs, notifications and Tab order.
                cx.new(|cx| gpui_component::Root::new(v, window, cx))
            },
        )
        .map_err(|e| format!("{e:#}"))?;
    let main = view.ok_or("its view was never built")?;
    main.update(cx, |v, _| v.link.own_window = Some(window.into()));
    let weak = main.downgrade();
    // The connection's reports (a follower's come from its leader).
    if let Some(mut events) = events {
        let event_view = weak.clone();
        cx.spawn(async move |cx| {
            // Everything already queued is handled in this one wake, before GPUI draws
            // (`next()` on an unbounded channel yields only when it's empty); the trace
            // counts the wake and what it took.
            while let Some(ev) = events.next().await {
                let perf = crate::native_gui::core::perf::enabled().then(Instant::now);
                let mut handled = 1u64;
                if event_view.update(cx, |v, cx| v.handle(ev, cx)).is_err() {
                    break;
                }
                while let Ok(ev) = events.try_recv() {
                    handled += 1;
                    if event_view.update(cx, |v, cx| v.handle(ev, cx)).is_err() {
                        return;
                    }
                }
                if let Some(t) = perf {
                    crate::native_gui::core::perf::handled(handled, t.elapsed());
                }
            }
        })
        .detach();
    }
    // The clock: keepalives, watchdogs, reconnects, chord timeouts.
    let tick_view = weak.clone();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let ticked = window.update(cx, |_, window, cx| tick_view.update(cx, |v, cx| v.tick(window, cx)));
            if !matches!(ticked, Ok(Ok(()))) {
                break;
            }
        }
    })
    .detach();
    if starts {
        main.update(cx, |v, cx| {
            let fx = v.session.start();
            v.after(fx, cx);
        });
    }
    Ok((weak, window.into()))
}
