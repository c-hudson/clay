//! The Remote Server page (user requests 2026-11-21 and 2026-12-03: the Android app's server
//! settings in every program that starts Clay): this machine's default server, how it is
//! reached (Connection Type: SSH or Direct, each showing its own rows) and its login, which
//! a start with no host attaches to when no Clay runs here (src/clientconf.rs). Settings'
//! Remote Server tab when connected, and a window of its own (`ServerView`, a bare
//! `/server`) when not - so a default server that can't be reached can still be put right
//! from the GUI that failed to reach it.
//!
//! Saved by this GUI to this machine's client.dat, never sent to the Clay it's attached
//! to: the page belongs to the machine that starts Clay, not to the main instance.

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, Styled, WeakEntity, Window, div, prelude::*, px, relative,
};
use gpui_component::input::{InputState, Textarea, TextareaState};

use crate::clientconf::{ClientConf, Connection, ServerPage};
use crate::native_gui::ui::ClayView;
use crate::native_gui::ui::dialogs::{self, DialogEvent, Host};
use crate::native_gui::ui::kit::{Btn, Kit, Pick};

/// The page's fields.
pub struct ServerForm {
    host: Entity<InputState>,
    connection: Pick,
    port: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    auth_key: Entity<InputState>,
    ssh_user: Entity<InputState>,
    ssh_port: Entity<InputState>,
    /// A pasted private key (many lines, so a textarea; shown as pasted, as the Android
    /// app shows it), its passphrase and the SSH account's password.
    ssh_key: Entity<TextareaState>,
    ssh_key_passphrase: Entity<InputState>,
    ssh_password: Entity<InputState>,
}

impl ServerForm {
    /// Filled from client.dat.
    pub fn new<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> ServerForm {
        let page = ClientConf::load().server_page();
        let mut field = |v: String, ph: &'static str, masked: bool, window: &mut Window| {
            cx.new(|cx| InputState::new(window, cx).masked(masked).default_value(v).placeholder(ph))
        };
        let host = field(page.host, "Hostname", false, window);
        let port = field(page.port, "9000", false, window);
        let username = field(page.username, "Optional username", false, window);
        let password = field(page.password, "", true, window);
        let auth_key = field(page.auth_key, "Clay Auth Key", true, window);
        let ssh_user = field(page.ssh_user, "Optional username", false, window);
        let ssh_port = field(page.ssh_port, "22", false, window);
        let ssh_key_passphrase = field(page.ssh_key_passphrase, "Optional", true, window);
        let ssh_password = field(page.ssh_password, "Optional; asked when blank", true, window);
        let ssh_key = cx.new(|cx| TextareaState::new(window, cx).rows(4).default_value(page.ssh_key).placeholder("Optional: paste a private key (PEM)"));
        let options: Vec<(&str, &str)> = Connection::ALL.iter().map(|c| (c.name(), c.label())).collect();
        let connection = Pick::new(&options, page.connection.name(), window, cx);
        ServerForm { host, connection, port, username, password, auth_key, ssh_user, ssh_port, ssh_key, ssh_key_passphrase, ssh_password }
    }

    fn connection(&self, cx: &App) -> Connection {
        Connection::from_name(&self.connection.value(cx)).unwrap_or_default()
    }

    /// What the fields say now.
    pub fn page(&self, cx: &App) -> ServerPage {
        let text = |f: &Entity<InputState>| f.read(cx).value().to_string();
        ServerPage {
            host: text(&self.host).trim().to_string(),
            connection: self.connection(cx),
            port: text(&self.port).trim().to_string(),
            username: text(&self.username).trim().to_string(),
            password: text(&self.password),
            auth_key: text(&self.auth_key).trim().to_string(),
            ssh_user: text(&self.ssh_user).trim().to_string(),
            ssh_port: text(&self.ssh_port).trim().to_string(),
            ssh_key: crate::clientconf::normalize_key_text(&self.ssh_key.read(cx).value()),
            ssh_key_passphrase: text(&self.ssh_key_passphrase),
            ssh_password: text(&self.ssh_password),
        }
    }

    /// Write the page to client.dat, without a word (user request 2026-12-03); `Err` why it
    /// can't be saved (a bad port, an unwritable file).
    pub fn save(&self, cx: &App) -> Result<(), String> {
        let mut conf = ClientConf::load();
        conf.set_server_page(&self.page(cx))?;
        conf.save()
    }

    /// The page's card: each Connection Type's own rows.
    pub fn view(&self, k: &Kit, error: Option<&str>, cx: &App) -> gpui::AnyElement {
        let input = |e: &Entity<InputState>| k.input(e).font_family(k.fonts.ui.clone()).text_size(px(12.0)).into_any_element();
        let narrow = |e: &Entity<InputState>| div().w(px(80.0)).child(input(e)).into_any_element();
        let mut card = k
            .card()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(row(k, "Host", input(&self.host)))
            .child(row(k, "Connection Type", self.connection.view()));
        card = match self.connection(cx) {
            Connection::Direct => card
                .child(row(k, "Port", narrow(&self.port)))
                .child(row(k, "Username", input(&self.username)))
                .child(row(k, "Password", input(&self.password)))
                .child(row(k, "Auth Key", input(&self.auth_key))),
            Connection::Ssh => card
                .child(row(k, "SSH User", input(&self.ssh_user)))
                .child(row(k, "SSH Port", narrow(&self.ssh_port)))
                .child(row(
                    k,
                    "SSH Private Key",
                    Textarea::new(&self.ssh_key).w_full().bg(k.field_bg).text_color(k.t.fg).font_family(k.fonts.primary.clone()).text_size(px(11.0)).into_any_element(),
                ))
                .child(row(k, "Key Passphrase", input(&self.ssh_key_passphrase)))
                .child(row(k, "SSH Password", input(&self.ssh_password))),
        };
        if let Some(e) = error {
            card = card.child(div().pl(px(118.0)).text_size(px(12.0)).text_color(k.t.error).child(e.to_string()));
        }
        card.into_any_element()
    }
}

/// `.setting-row`: a right-aligned label and its control (settings.rs's).
fn row(k: &Kit, label: &'static str, value: gpui::AnyElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .py(px(2.0))
        .child(div().w(px(110.0)).flex_shrink_0().pr(px(8.0)).text_right().text_size(px(12.0)).text_color(k.t.fg2).child(label))
        .child(div().flex_1().min_w_0().child(value))
}

/// The Remote Server page as a window of its own: a bare `/server` with no connection,
/// when the Settings window (which edits the server's settings) can't open.
pub struct ServerView {
    main: WeakEntity<ClayView>,
    focus: FocusHandle,
    form: ServerForm,
    error: Option<String>,
    stack: dialogs::Stack,
}

impl ServerView {
    pub fn new(main: WeakEntity<ClayView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = ServerForm::new(window, cx);
        Self { main, focus: cx.focus_handle(), form, error: None, stack: Default::default() }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        match self.form.save(cx) {
            Ok(()) => cx.emit(DialogEvent::Close),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    fn help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main = self.main.clone();
        dialogs::open_help(self, main, "server", window, cx);
    }
}

impl Host for ServerView {
    fn dialogs(&mut self) -> &mut dialogs::Stack {
        &mut self.stack
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }
}

impl EventEmitter<DialogEvent> for ServerView {}
impl Focusable for ServerView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ServerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(k) = self.main.upgrade().map(|m| m.read(cx).kit()) else { return div().into_any_element() };
        let t = k.t.clone();
        div()
            .id("server-window")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .font_family(k.fonts.ui.clone())
            .text_size(px(13.0))
            .line_height(relative(1.4))
            .text_color(t.fg)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _w, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(DialogEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .child(div().px(px(14.0)).pt(px(10.0)).pb(px(4.0)).child(k.header_with(
                "server-close",
                div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child("REMOTE SERVER"),
                cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close)),
            )))
            .child(div().id("server-body").flex_1().min_h_0().overflow_y_scroll().px(px(14.0)).pt(px(8.0)).pb(px(14.0)).child(self.form.view(&k, self.error.as_deref(), cx)))
            .child(
                k.buttons()
                    .px(px(14.0))
                    .pt(px(8.0))
                    .pb(px(10.0))
                    .child(k.help_button("server-help", cx.listener(|this, _, w, cx| this.help(w, cx))))
                    .child(div().flex_1())
                    .child(k.button("server-cancel", "Cancel", Btn::Plain, Some(Box::new(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))))))
                    .child(k.button("server-save", "Save", Btn::Primary, Some(Box::new(cx.listener(|this, _, _, cx| this.save(cx)))))),
            )
            .children(self.stack.render())
            .into_any_element()
    }
}
