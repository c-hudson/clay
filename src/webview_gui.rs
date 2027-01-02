// WebView GUI client using wry (native WebView window)
//
// Provides two modes:
// --web-gui            Master mode: runs App headlessly + opens WebView window (local WS connection)
// --web-gui=host:port  Remote mode: opens WebView window connected to remote Clay instance
// (`--gui` is the native GUI, src/native_gui; a build without it opens this one for --gui too)

use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use crate::hostlogin::{HostLogin, Pass};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{WindowBuilder, WindowId};
use wry::WebViewBuilder;

/// Temporarily suppress stderr (e.g. WebKit/JSC prints harmless warnings on init).
/// Returns a guard that restores stderr when dropped.
#[cfg(unix)]
struct StderrSuppress {
    saved_fd: i32,
}

#[cfg(unix)]
impl StderrSuppress {
    fn new() -> Self {
        unsafe {
            let saved = libc::dup(2);
            let devnull = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if devnull >= 0 {
                libc::dup2(devnull, 2);
                libc::close(devnull);
            }
            Self { saved_fd: saved }
        }
    }
}

#[cfg(unix)]
impl Drop for StderrSuppress {
    fn drop(&mut self) {
        if self.saved_fd >= 0 {
            unsafe {
                libc::dup2(self.saved_fd, 2);
                libc::close(self.saved_fd);
            }
        }
    }
}

/// Custom events sent from IPC handler to event loop
#[derive(Debug)]
enum WvEvent {
    /// Set window opacity (0.0 = fully transparent, 1.0 = fully opaque)
    SetOpacity(f64),
    /// Close the window and exit
    Quit,
    /// Show an update status message in the WebView
    UpdateStatus(String),
    /// Hot reload: exec a new binary (remote GUI only); `to_console` (`/reload --console`)
    /// starts it as a console attached to the same server instead.
    Reload { to_console: bool },
    /// /server: relaunch attached to a different server, or (addr=None) detach and become
    /// an independent master (remote GUI only — master GUI handles /server server-side)
    RemoteRelaunch { addr: Option<String> },
    /// Open a new window (optionally locked to a world)
    NewWindow { world: Option<String>, auth: Option<InheritedAuth> },
    /// Open a grep results window (half height, no status/input, filtered output)
    GrepWindow { pattern: String, world: Option<String>, use_regex: bool, auth: Option<InheritedAuth> },
    /// Open a note-editor window for a world's notes (own OS window, not a
    /// shell-out or in-page modal — see NOTE_MODE in web/app.js)
    NoteWindow { world_index: usize, world_name: String, auth: Option<InheritedAuth> },
    /// Close one specific spawned window (e.g. the note editor's Cancel
    /// button) without exiting the whole app — unlike Quit. Reuses the same
    /// removal logic as a native close (WindowEvent::CloseRequested).
    CloseWindow(tao::window::WindowId),
    /// Open one of the popups that the GUI shows as its own OS window (POPUP_MODE in
    /// web/app.js): `kind` is one of POPUP_KINDS, `arg` the JSON handed to the page
    /// (a tab, a world filter, a world to edit). One window per kind: a second request
    /// focuses the existing one and hands it the new `arg`.
    PopupWindow { kind: &'static str, arg: String, auth: Option<InheritedAuth> },
    /// Something a popup window needs the main window to do (switch/connect a world):
    /// `payload` is the JSON argument for app.js's `__clayMainAction`.
    MainAction { payload: String },
    /// Relay the Settings window's live font preview to every other window
    /// (payload: the JSON argument for app.js's `__clayFontPreview`).
    FontPreview { payload: String, from: tao::window::WindowId },
    /// Taskbar Alert: the MUD sent text while the page had no focus (src/desktop.rs).
    Alert,
    /// The activity count for the taskbar or Dock, from the page whose it is.
    Badge { count: usize, from: tao::window::WindowId },
    /// `/notify`, from the page that got it (every window's page does).
    Notify { title: String, message: String, from: tao::window::WindowId },
    /// A page's `client-conf:` (this machine's Server page and Preferred Interface, as
    /// JSON): taken only from the Settings window, whose it is.
    ClientConf { payload: String, from: tao::window::WindowId },
}

use crate::theme::ThemeFile;
use crate::websocket::hash_password;

/// A login handed from the window that asked for a spawned window (note
/// editor, /window, /window --grep) to that new window, so a remote GUI doesn't
/// re-prompt for the password the user already typed. It travels only
/// parent -> child inside this process (IPC in, injected JS out); the child
/// still authenticates with the normal ServerHello challenge-response, so the
/// server-side gates are unchanged. Master mode never sends one: every window
/// there already gets AUTO_PASSWORD.
#[derive(Clone, PartialEq)]
struct InheritedAuth {
    password: String,
    username: Option<String>,
}

impl std::fmt::Debug for InheritedAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InheritedAuth")
            .field("password", &"<redacted>")
            .field("username", &self.username)
            .finish()
    }
}

/// Read the optional `auth` object from a spawned-window IPC payload.
fn parse_inherited_auth(v: &serde_json::Value) -> Option<InheritedAuth> {
    let password = v["auth"]["password"].as_str().filter(|p| !p.is_empty())?;
    let username = v["auth"]["username"].as_str().filter(|u| !u.is_empty()).map(|u| u.to_string());
    Some(InheritedAuth { password: password.to_string(), username })
}

/// Parse a `new-window:` payload: JSON `{world, auth}` (a null or empty world = not
/// world-locked).
fn parse_new_window_payload(rest: &str) -> (Option<String>, Option<InheritedAuth>) {
    match serde_json::from_str::<serde_json::Value>(rest.trim()) {
        Ok(v) => {
            let world = v["world"].as_str().filter(|w| !w.is_empty()).map(|w| w.to_string());
            (world, parse_inherited_auth(&v))
        }
        Err(_) => (None, None),
    }
}

/// JS statement that hands `auth` to a new window's app.js (seedInheritedAuth).
/// JSON is a valid JS literal; `<`, U+2028 and U+2029 are escaped as well so
/// a password containing `</script>` can't end the inline script block.
fn inherited_auth_js(auth: &InheritedAuth) -> String {
    format!("window.INHERITED_AUTH = {};", js_json(&serde_json::json!({ "password": auth.password, "username": auth.username })))
}

/// JS statement that hands the login saved for the server (src/clientconf.rs) to the main
/// window's app.js, as `inherited_auth_js` does a parent's - with the auth key too, which
/// the page tries first. Escaped the same way.
fn saved_login_js(login: &crate::clientconf::ServerLogin) -> String {
    format!("window.INHERITED_AUTH = {};", js_json(&serde_json::json!({
        "password": login.password,
        "username": login.username,
        "authKey": login.auth_key,
    })))
}

/// JS statement that hands this machine's start-up choices (src/clientconf.rs) to a page:
/// the interfaces Preferred Interface offers and the one it shows, and the Server page
/// (the default server and its user name). **Never the stored password or auth key**
/// (security review 2026-11-21): every window's page gets this, a window showing another
/// server's text among them, so the page is told only whether each is saved and its
/// fields stay blank ("leave blank to keep", as the Web tab's password). The Settings
/// window saves back with `client-conf:` (`save_client_conf_from_page`); nothing of it is
/// ever sent to the server.
fn client_conf_js() -> String {
    let conf = crate::clientconf::ClientConf::load();
    let page = conf.server_page();
    let interfaces: Vec<serde_json::Value> = crate::clientconf::offered().into_iter()
        .map(|i| serde_json::json!({ "value": i.name(), "label": i.label() }))
        .collect();
    format!("window.CLIENT_CONF = {};", js_json(&serde_json::json!({
        "interfaces": interfaces,
        "preferred": crate::clientconf::shown_preference(&conf).name(),
        "server": {
            "host": page.host,
            "connection": page.connection.name(),
            "port": page.port,
            "username": page.username,
            "hasPassword": !page.password.is_empty(),
            "hasAuthKey": !page.auth_key.is_empty(),
            "sshUser": page.ssh_user,
            "sshPort": page.ssh_port,
            "hasSshKey": !page.ssh_key.is_empty(),
            "hasSshKeyPassphrase": !page.ssh_key_passphrase.is_empty(),
            "hasSshPassword": !page.ssh_password.is_empty(),
        },
    })))
}

/// The Settings window's Save of the Server tab and Preferred Interface (`client-conf:` +
/// JSON `{server, preferred, shown}`): written to this machine's client.dat, the
/// preference only when the page changed it. `server` is `null` when the Server tab was
/// never opened (nothing of it changes - a Save from General must not clear the default
/// server), else `{host, connection, port, username, password, authKey, sshUser, sshPort,
/// sshKey, sshKeyPassphrase, sshPassword, forget}`: a `null` password or key is one the
/// page didn't type and stays as saved for that same server or SSH login
/// (`ClientConf::set_server_page_edit`); `forget` drops what is saved for them.
fn save_client_conf_from_page(json: &str) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let text = |o: &serde_json::Value, k: &str| o[k].as_str().unwrap_or("").to_string();
    let mut conf = crate::clientconf::ClientConf::load();
    if v["server"].is_object() {
        let s = &v["server"];
        conf.set_server_page_edit(&crate::clientconf::ServerPageEdit {
            host: text(s, "host").trim().to_string(),
            connection: crate::clientconf::Connection::from_name(&text(s, "connection")).unwrap_or_default(),
            port: text(s, "port").trim().to_string(),
            username: text(s, "username").trim().to_string(),
            ssh_user: text(s, "sshUser").trim().to_string(),
            ssh_port: text(s, "sshPort").trim().to_string(),
            password: s["password"].as_str().map(str::to_string),
            auth_key: s["authKey"].as_str().map(|k| k.trim().to_string()),
            ssh_key: s["sshKey"].as_str().map(crate::clientconf::normalize_key_text),
            ssh_key_passphrase: s["sshKeyPassphrase"].as_str().map(str::to_string),
            ssh_password: s["sshPassword"].as_str().map(str::to_string),
            forget: s["forget"].as_bool().unwrap_or(false),
        })?;
    }
    let (shown, chosen) = (v["shown"].as_str().and_then(crate::clientconf::Interface::from_name), v["preferred"].as_str().and_then(crate::clientconf::Interface::from_name));
    if let (Some(shown), Some(chosen)) = (shown, chosen) {
        crate::clientconf::save_preference(&mut conf, shown, chosen);
    }
    conf.save()
}

/// JS statement that locks a new window to a world. The name can be a server's
/// (`OpenWindow { world }`), so it is spliced as a `js_json` literal, never between quotes.
fn lock_world_js(world: &str) -> String {
    format!("window.LOCK_WORLD = {};", js_str(world))
}

/// JS statement that makes a window a grep window (`/window --grep`), `js_json` likewise.
fn grep_mode_js(pattern: &str, use_regex: bool) -> String {
    format!("window.GREP_MODE = {};", js_json(&serde_json::json!({ "pattern": pattern, "regex": use_regex })))
}

/// Whether a `client-conf:` from window `from` is taken: only from the Settings window.
fn client_conf_sender_ok<Id: PartialEq>(settings_window: Option<Id>, from: Id) -> bool {
    settings_window.is_some_and(|id| id == from)
}

/// Combine a window's mode JS (GREP_MODE / NOTE_MODE) with an inherited login.
fn spawned_window_js(mode_js: Option<String>, auth: &Option<InheritedAuth>) -> Option<String> {
    let auth_js = auth.as_ref().map(inherited_auth_js);
    match (mode_js, auth_js) {
        (Some(m), Some(a)) => Some(format!("{}\n        {}", m, a)),
        (m, a) => m.or(a),
    }
}

/// Settings tab name from a `settings-window:` payload: only the popup's own tab
/// ids (lowercase letters and '-'), anything else falls back to "general".
fn settings_tab_name(v: &serde_json::Value) -> String {
    match v["tab"].as_str() {
        Some(t) if !t.is_empty() && t.len() <= 32 && t.chars().all(|c| c.is_ascii_lowercase() || c == '-') => t.to_string(),
        _ => "general".to_string(),
    }
}

/// A JSON value as a JS literal safe to splice into evaluate_script / an inline
/// <script>: `<`, U+2028 and U+2029 escaped, so it can't end the script element or a
/// line, and `'` too, so the text `build_html`'s splices look for (`window.WS_PROTOCOL =
/// '...';`) can never occur inside a value and be spliced into. **Every value put into a
/// page goes through this** (security review 2026-11-21: `LOCK_WORLD` was spliced as
/// `'...'` with only `'` escaped, so a server's `OpenWindow` world name of `\';...//` or
/// `</script>` ran as script in the new window).
fn js_json(v: &serde_json::Value) -> String {
    v.to_string().replace('<', "\\u003c").replace('\'', "\\u0027").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// A string as a JS string literal (`js_json`).
fn js_str(s: &str) -> String {
    js_json(&serde_json::Value::String(s.to_string()))
}

/// JS that hands a font-preview payload to a window's app.js. The payload came
/// from our own page, but it is parsed and re-serialized here so only well-formed
/// JSON (a settings object, `null` = revert, `"commit"`) ever reaches evaluate_script.
fn font_preview_js(payload: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    Some(format!("window.__clayFontPreview && window.__clayFontPreview({});", js_json(&v)))
}

/// Popups the GUI opens as their own windows (app.js `openInPopupWindow`).
const POPUP_KINDS: [&str; 5] = ["settings", "help", "actions", "worlds", "info"];

/// The popup kind from a `popup-window:` payload, if it is one we open.
fn popup_kind(v: &serde_json::Value) -> Option<&'static str> {
    let k = v["kind"].as_str()?;
    POPUP_KINDS.iter().copied().find(|p| *p == k)
}

/// Title and initial size of each popup window.
fn popup_window_spec(kind: &str) -> (&'static str, f64, f64) {
    match kind {
        "settings" => ("Clay - Settings", 520.0, 680.0),
        "help" => ("Clay - Help", 640.0, 720.0),
        "actions" => ("Clay - Actions", 560.0, 620.0),
        "info" => ("Clay - Info", 760.0, 760.0),
        _ => ("Clay - Worlds", 640.0, 680.0),
    }
}

/// Open a URL in the system's default browser (platform-specific).
fn open_url_in_browser(url: &str) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    { let _ = std::process::Command::new("xdg-open").arg(url).spawn(); }
    #[cfg(target_os = "macos")]
    { let _ = std::process::Command::new("open").arg(url).spawn(); }
    #[cfg(windows)]
    { let _ = std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn(); }
}

const WEB_INDEX_HTML: &str = include_str!("web/index.html");
const WEB_STYLE_CSS: &str = include_str!("web/style.css");
const WEB_APP_JS: &str = include_str!("web/app.js");
const CLAY_LOGO_PNG: &[u8] = include_bytes!("../clay2.png");

/// Parameters for building the WebView HTML content
#[derive(Clone)]
struct WebViewParams {
    ws_host: String,
    ws_port: u16,
    ws_protocol: String,
    auto_password: Option<String>,
    theme_css: String,
    /// Real server address (for /window command — may differ from ws_host when using proxy)
    server_host: Option<String>,
    server_port: Option<u16>,
    server_secure: bool,
    /// Attached: the login this machine saved for the server (src/clientconf.rs, Settings >
    /// Server), handed to the main window's page as an inherited one.
    saved_login: Option<crate::clientconf::ServerLogin>,
    /// Attached through a Clay's pipe (`--ssh`, or the Clay running here): the token the
    /// local proxy asks every connection for (`?t=` on the page's WebSocket URL,
    /// `window.WS_TOKEN`) - any other account or app on this machine can reach a 127.0.0.1
    /// port, and through the pipe the login needs no password. The page is also told it is
    /// on a pipe (`window.CLAY_PIPE`), the only place it honours `peer_login`.
    pipe_token: Option<String>,
    /// The page's connection goes through this program's TLS relay, which makes its login
    /// (`window.HOST_LOGIN`, src/hostlogin.rs).
    host_login: bool,
}

/// Read the gui_theme name from ~/.clay/settings.dat (defaults to "dark").
fn load_gui_theme_name() -> String {
    let settings_path = crate::clay_config_path("settings.dat");
    if !settings_path.exists() {
        return "dark".to_string();
    }
    std::fs::read_to_string(&settings_path)
        .ok()
        .and_then(|content| {
            content.lines()
                .find(|l| l.starts_with("gui_theme="))
                .map(|l| l.trim_start_matches("gui_theme=").to_string())
        })
        .unwrap_or_else(|| "dark".to_string())
}

/// Load the user's GUI theme CSS vars for initial HTML rendering.
/// Reads gui_theme name from ~/.clay/settings.dat and theme colors from ~/.clay/theme.dat.
fn load_user_theme_css() -> String {
    load_user_theme().to_css_vars()
}

/// The user's GUI theme's colours (`gui_theme` in settings.dat, looked up in theme.dat).
fn load_user_theme() -> crate::theme::ThemeColors {
    let gui_theme_name = crate::theme::normalize_theme_name(&load_gui_theme_name());
    let theme_path = crate::clay_config_path("theme.dat");
    ThemeFile::load(&theme_path).get(&gui_theme_name).clone()
}

/// Show a modal error dialog. On Windows this uses MessageBoxW; elsewhere prints to stderr.
fn show_error_dialog(title: &str, message: &str) {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        extern "system" {
            fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, utype: u32) -> i32;
        }
        let title_wide: Vec<u16> = OsStr::new(title).encode_wide().chain(std::iter::once(0)).collect();
        let msg_wide: Vec<u16> = OsStr::new(message).encode_wide().chain(std::iter::once(0)).collect();
        unsafe { MessageBoxW(std::ptr::null_mut(), msg_wide.as_ptr(), title_wide.as_ptr(), 0x10); }
    }
    #[cfg(not(windows))]
    {
        eprintln!("{}: {}", title, message);
    }
}

/// Force WebKit2GTK and Mesa onto pure software rendering, bypassing GPU/EGL/GBM
/// entirely. Called unconditionally on Android (Termux:X11 has no working
/// DRI3/EGL acceleration at all) and conditionally on desktop Linux, only after
/// a first hardware attempt has already aborted — see
/// `platform::gui_software_fallback_restart`.
#[cfg(all(unix, not(target_os = "macos")))]
fn set_software_render_env_vars() {
    std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
    std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
}

/// Read the AT-SPI bus address from the X11 root-window `AT_SPI_BUS`
/// property. This - not the `org.a11y.Bus` session-D-Bus service - is what
/// `dbind` (the library GTK's atk-bridge actually uses) checks first: it
/// needs to find the bus before the session D-Bus is necessarily even up.
/// On a shared X server this property is a single global slot, so whichever
/// `at-spi-bus-launcher` set it last wins for *every* client on that
/// display, regardless of which user's own bus is actually reachable - e.g.
/// a stray root-owned launcher (leftover from a `sudo`'d GUI app sharing the
/// display) can leave every other user pointed at a socket only root can
/// open. Returns `None` for a Wayland-only session, no X connection, or no
/// property (nothing has ever claimed it on that display).
#[cfg(target_os = "linux")]
fn a11y_bus_address_x11() -> Option<String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

    if std::env::var("DISPLAY").map(|v| v.is_empty()).unwrap_or(true) {
        return None;
    }
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    // only_if_exists=true: if no client has ever interned this atom name,
    // the property was certainly never set either.
    let atom = conn.intern_atom(true, b"AT_SPI_BUS").ok()?.reply().ok()?.atom;
    if atom == x11rb::NONE {
        return None;
    }
    let reply = conn
        .get_property(false, root, atom, AtomEnum::ANY, 0, u32::MAX)
        .ok()?
        .reply()
        .ok()?;
    let addr = String::from_utf8(reply.value).ok()?;
    if addr.is_empty() {
        None
    } else {
        Some(addr)
    }
}

/// Resolve the AT-SPI accessibility bus address the same way at-spi2-atk
/// itself does, in the same priority order: an explicit `AT_SPI_BUS_ADDRESS`
/// override, then the X11 root-window property (`a11y_bus_address_x11`),
/// then the session bus's `org.a11y.Bus` service (the Wayland-only /
/// no-property fallback). Returns `None` if all three are unavailable -
/// meaning the bridge couldn't have connected either.
#[cfg(target_os = "linux")]
fn a11y_bus_address() -> Option<String> {
    if let Ok(addr) = std::env::var("AT_SPI_BUS_ADDRESS") {
        if !addr.is_empty() {
            return Some(addr);
        }
    }
    if let Some(addr) = a11y_bus_address_x11() {
        return Some(addr);
    }
    let session = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let reply = session
        .call_sync(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            "org.a11y.Bus",
            "GetAddress",
            None,
            Some(glib::VariantTy::new("(s)").ok()?),
            gio::DBusCallFlags::NONE,
            1000, // ms - an unresponsive session bus must not hang startup
            gio::Cancellable::NONE,
        )
        .ok()?;
    let (addr,): (String,) = reply.get()?;
    if addr.is_empty() {
        None
    } else {
        Some(addr)
    }
}

/// True if the resolved a11y bus address can actually be connected to.
#[cfg(target_os = "linux")]
fn a11y_bus_reachable() -> bool {
    let Some(addr) = a11y_bus_address() else {
        return false;
    };
    gio::DBusConnection::for_address_sync(
        &addr,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
    .is_ok()
}

/// Pure decision for `disable_a11y_bridge_if_broken()`, split out so it's
/// unit-testable without a session bus.
#[cfg(target_os = "linux")]
fn should_disable_a11y_bridge(user_configured: bool, bus_reachable: bool) -> bool {
    !user_configured && !bus_reachable
}

/// Works around a NULL-deref crash (SIGSEGV in `spi_register_object_to_path`)
/// in at-spi2-atk's GTK accessibility bridge, which some systems hit when the
/// a11y bus it resolves is unreachable (e.g. owned by a different user - the
/// bridge logs a `dbind-WARNING` for the failed connect but then dereferences
/// the NULL bus anyway instead of just disabling itself). That's an upstream
/// bug we can't fix, so we detect the broken case ourselves and pre-empt it
/// with the same escape hatch GTK already documents: `NO_AT_BRIDGE=1` (GTK3,
/// what actually silences the bridge here) and `GTK_A11Y=none` (GTK4-forward,
/// set for the same reason). Must run before GTK initializes - i.e. before
/// `EventLoopBuilder::build()` - or the bridge has already loaded.
///
/// Never overrides a value the user already set for either variable: if
/// they've deliberately forced the bridge on or off, that wins regardless of
/// what the probe finds. Otherwise every failure mode of the probe (no
/// session bus, no `org.a11y.Bus` service, unreachable socket) is a case
/// where the bridge could not have worked anyway, so disabling it is always
/// safe on a healthy system it still leaves accessibility untouched.
#[cfg(target_os = "linux")]
fn disable_a11y_bridge_if_broken() {
    let user_configured =
        std::env::var("NO_AT_BRIDGE").is_ok() || std::env::var("GTK_A11Y").is_ok();
    if should_disable_a11y_bridge(user_configured, a11y_bus_reachable()) {
        std::env::set_var("NO_AT_BRIDGE", "1");
        std::env::set_var("GTK_A11Y", "none");
    }
}

/// Master mode: run App headlessly with a local WebSocket, open WebView window
pub fn run_master_webgui() -> io::Result<()> {

    // Check for display server availability (Linux only)
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let has_display = std::env::var("DISPLAY").map(|v| !v.is_empty()).unwrap_or(false)
            || std::env::var("WAYLAND_DISPLAY").map(|v| !v.is_empty()).unwrap_or(false);
        if !has_display {
            eprintln!("clay: no display server found.");
            eprintln!("clay: start Termux:X11 and run:  DISPLAY=:0 clay --gui");
            std::process::exit(1);
        }
    }

    // Termux:X11 has no DRI3/EGL hardware acceleration at all; force software
    // rendering unconditionally so WebKit2GTK doesn't show a blank window (or
    // abort). Disable the WebKit sandbox so the web process can reach
    // ws://127.0.0.1 from the clay:// custom scheme — a distinct, Termux-specific
    // security tradeoff, not a rendering concern, so it stays Android-only.
    #[cfg(target_os = "android")]
    {
        set_software_render_env_vars();
        std::env::set_var("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1");
    }

    // Desktop Linux: try hardware rendering first (unlike Termux, a real GPU/EGL
    // stack is normally available and worth using). Only force software rendering
    // if this is the one-shot relaunch after a hardware attempt already aborted —
    // see sigabrt_handler in main.rs and platform::gui_software_fallback_restart.
    #[cfg(target_os = "linux")]
    {
        crate::platform::IS_GUI_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
        if std::env::var(crate::platform::GUI_SOFTWARE_FALLBACK_ENV).is_ok() {
            set_software_render_env_vars();
        }
        disable_a11y_bridge_if_broken();
    }

    // Build tokio runtime for the App
    let runtime = tokio::runtime::Runtime::new()?;
    let handle = runtime.handle().clone();

    // Create bidirectional channels (required by run_app_headless API)
    let (app_to_gui_tx, app_to_gui_rx) = tokio::sync::mpsc::unbounded_channel::<crate::WsMessage>();
    // The page attaches over the WebSocket; nothing reads this, so it is dropped and the
    // App skips the clone of every broadcast it used to queue here (`ws_broadcast`).
    drop(app_to_gui_rx);
    let (gui_to_app_tx, gui_to_app_rx) = tokio::sync::mpsc::unbounded_channel::<crate::WsMessage>();

    // Clay itself, in this process. Its web server is only what the user set (user request
    // 2026-12-15): the pages come in through the in-process link, below.
    let failed = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let failure = failed.clone();
    handle.spawn(async move {
        if let Err(e) = crate::run_app_headless(
            app_to_gui_tx,
            gui_to_app_rx,
            crate::HeadlessHost::Gui,
            None, // No GUI repaint callback (webview is event-driven)
        ).await {
            *failure.lock().unwrap_or_else(|p| p.into_inner()) = Some(e.to_string());
        }
    });

    // Wait for Clay to take this window's connections, or to say why it can't.
    let mut ready = false;
    for _ in 0..100 {
        if let Some(why) = failed.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let msg = format!("Clay failed to start: {why}");
            show_error_dialog("Clay", &msg);
            runtime.shutdown_background();
            return Err(io::Error::other(msg));
        }
        if crate::sshpipe::in_process_ready() {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if !ready {
        let msg = "Clay failed to start: it was not ready within 10 seconds.".to_string();
        show_error_dialog("Clay", &msg);
        runtime.shutdown_background();
        return Err(io::Error::other(msg));
    }

    // WebKit reaches only TCP, so the pages come in through the token-locked loopback relay
    // a `--local` attach uses, each connection a new in-process one (the peer login). The
    // page still logs in at once with AUTO_PASSWORD, which also marks it the master
    // (WEBVIEW_MASTER); the link logs any login in without looking at it, so it is a
    // token of this run's, not a password.
    let (relay_port, token) = pipe_relay(&runtime, PipeSource::InProcess)?;
    let params = WebViewParams {
        ws_host: "127.0.0.1".to_string(),
        ws_port: relay_port,
        ws_protocol: "ws".to_string(),
        auto_password: Some(hash_password(&token)),
        theme_css: load_user_theme_css(),
        server_host: None, // Master mode — no separate server URL needed
        server_port: None,
        server_secure: false,
        saved_login: None,
        pipe_token: Some(token),
        host_login: false,
    };

    let result = create_webview_window("Clay", &params, Some(gui_to_app_tx));

    // Shut down the tokio runtime when the window closes
    runtime.shutdown_background();

    result
}

/// Remote mode: open WebView window connected to a remote Clay instance.
///
/// First tries direct ws:// connection (WebKit handles plain WebSocket fine).
/// If the remote server only accepts wss://, falls back to a local WS proxy
/// that handles TLS with self-signed cert support (WebKit rejects self-signed certs).
pub fn run_remote_webgui(addr: &str, ssh: Option<crate::ssh::SshTarget>, local: bool) -> io::Result<()> {
    // The login this machine saved for the server (src/clientconf.rs, Settings > Remote);
    // none through a pipe, which needs none.
    let saved_login = if ssh.is_none() && !local { crate::clientconf::ClientConf::load().login_for(addr) } else { None };
    // Check for display server availability (Linux only)
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let has_display = std::env::var("DISPLAY").map(|v| !v.is_empty()).unwrap_or(false)
            || std::env::var("WAYLAND_DISPLAY").map(|v| !v.is_empty()).unwrap_or(false);
        if !has_display {
            eprintln!("clay: no display server found.");
            eprintln!("clay: start Termux:X11 and run:  DISPLAY=:0 clay --gui");
            std::process::exit(1);
        }
    }

    // Termux:X11 has no DRI3/EGL hardware acceleration at all; force software
    // rendering unconditionally so WebKit2GTK doesn't show a blank window (or
    // abort). Disable the WebKit sandbox so the web process can reach the remote
    // WebSocket from the clay:// custom scheme — a distinct, Termux-specific
    // security tradeoff, not a rendering concern, so it stays Android-only.
    #[cfg(target_os = "android")]
    {
        set_software_render_env_vars();
        std::env::set_var("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1");
    }

    // Desktop Linux: try hardware rendering first. Only force software rendering
    // if this is the one-shot relaunch after a hardware attempt already aborted —
    // see sigabrt_handler in main.rs and platform::gui_software_fallback_restart.
    #[cfg(target_os = "linux")]
    {
        crate::platform::IS_GUI_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
        if std::env::var(crate::platform::GUI_SOFTWARE_FALLBACK_ENV).is_ok() {
            set_software_render_env_vars();
        }
        disable_a11y_bridge_if_broken();
    }

    // Through a Clay's pipe - over SSH, or the one running here: always the local loopback
    // proxy (no ws:// probe), each page connection a new pipe connection. The WebView-facing
    // side is the same as the wss:// proxy's: plain ws://127.0.0.1:<local>, with the token.
    if ssh.is_some() || local {
        let runtime = tokio::runtime::Runtime::new()?;
        let _guard = runtime.enter();

        // One SSH login for the run (made again if it dies), every connection a pipe
        // channel of it; or this machine's pipe.
        let (source, shown_host) = match ssh {
            #[cfg(feature = "ssh-transport")]
            Some(target) => {
                // The window opens only once SSH is up, so a password (or a key's
                // passphrase) is asked for on the terminal it was started from (the
                // reason is printed when there is none, or the login fails).
                let Some(link) = runtime.block_on(crate::ssh::log_in_asking_on_terminal(&target)) else {
                    runtime.shutdown_background();
                    return Err(io::Error::other("no SSH login"));
                };
                let host = target.host.clone();
                (PipeSource::Ssh(link), host)
            }
            #[cfg(not(feature = "ssh-transport"))]
            Some(_) => return Err(io::Error::other("--ssh requires the 'ssh-transport' feature")),
            None => (PipeSource::Local, "localhost".to_string()),
        };
        let (local_port, token) = pipe_relay(&runtime, source)?;

        // No server port: through a pipe there is no Clay port to open an editor page on.
        let params = WebViewParams {
            ws_host: "127.0.0.1".to_string(),
            ws_port: local_port,
            ws_protocol: "ws".to_string(),
            auto_password: None,
            theme_css: load_user_theme_css(),
            server_host: Some(shown_host),
            server_port: None,
            server_secure: true,
            saved_login: None,
            pipe_token: Some(token),
            host_login: false,
        };

        let result = create_webview_window("Clay", &params, None);
        runtime.shutdown_background();
        return result;
    }

    // `[ws://|wss://]host[:port][/web path]` (port 9000, web path "clay" by default)
    let remote = crate::util::RemoteAddr::parse(addr);
    let explicit_protocol = remote.scheme;
    let (host, port) = match remote.host_port.rfind(':') {
        Some(colon_pos) => {
            let p = remote.host_port[colon_pos + 1..].parse::<u16>()
                .map_err(|_| io::Error::other(format!("Invalid port in address: {}", addr)))?;
            (remote.host_port[..colon_pos].to_string(), p)
        }
        None => (remote.host_port.clone(), 9000),
    };

    // Plaintext ws:// only to this machine: to anything else the login, the auth
    // key and every settings message would cross the network unencrypted.
    let plaintext_ok = crate::util::is_loopback_host(&host);
    if explicit_protocol == Some("ws") && !plaintext_ok {
        return Err(io::Error::other(
            "Refusing unencrypted ws:// to a remote host (the login would be sent in the clear). Use wss:// or --ssh."));
    }

    // Determine if we can connect directly via ws:// or need a proxy for wss://
    let use_proxy = if !plaintext_ok {
        // Remote host: always TLS, through the pinning proxy
        true
    } else if explicit_protocol == Some("ws") {
        // User explicitly requested ws://, connect directly
        false
    } else if explicit_protocol == Some("wss") {
        // User explicitly requested wss://, need proxy for self-signed cert support
        true
    } else {
        // Auto-detect: try ws:// first with a quick WebSocket handshake probe
        !probe_ws_connection(&host, port)
    };

    if use_proxy {
        // WSS mode: start local proxy that handles TLS with self-signed cert support
        let runtime = tokio::runtime::Runtime::new()?;
        let _guard = runtime.enter();

        let local_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let local_port = local_listener.local_addr()?.port();
        local_listener.set_nonblocking(true)?;
        let tokio_listener = tokio::net::TcpListener::from_std(local_listener)?;

        let remote_wss = remote.url("wss");
        // Plain ws:// fallback only for a loopback host (see plaintext_ok above)
        let remote_ws = if plaintext_ok { remote.url("ws") } else { String::new() };

        runtime.handle().spawn(async move {
            loop {
                let Ok((local_stream, _)) = tokio_listener.accept().await else { continue };
                let wss = remote_wss.clone();
                let ws = remote_ws.clone();
                tokio::spawn(async move {
                    let ws_fallback = if ws.is_empty() { None } else { Some(ws.as_str()) };
                    let _ = ws_proxy_bridge(local_stream, &wss, ws_fallback, None, None).await;
                });
            }
        });

        let params = WebViewParams {
            ws_host: "127.0.0.1".to_string(),
            ws_port: local_port,
            ws_protocol: "ws".to_string(),
            auto_password: None,
            theme_css: load_user_theme_css(),
            server_host: Some(host.clone()),
            server_port: Some(port),
            server_secure: true,
            saved_login: saved_login.clone(),
            pipe_token: None,
            host_login: true,
        };

        let result = create_webview_window("Clay", &params, None);
        runtime.shutdown_background();
        result
    } else {
        // Direct ws:// connection — no proxy needed
        let params = WebViewParams {
            ws_host: host.clone(),
            ws_port: port,
            ws_protocol: "ws".to_string(),
            auto_password: None,
            theme_css: load_user_theme_css(),
            server_host: Some(host),
            server_port: Some(port),
            server_secure: false,
            saved_login: saved_login.clone(),
            pipe_token: None,
            host_login: false,
        };

        create_webview_window("Clay", &params, None)
    }
}

/// Quick probe to check if a ws:// WebSocket connection can be established.
/// Attempts a TCP connect + HTTP upgrade handshake with a short timeout.
fn probe_ws_connection(host: &str, port: u16) -> bool {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let addr = format!("{}:{}", host, port);
    let stream = match TcpStream::connect_timeout(
        &addr.parse().unwrap_or_else(|_| {
            // Fallback: resolve via ToSocketAddrs
            use std::net::ToSocketAddrs;
            addr.to_socket_addrs()
                .ok()
                .and_then(|mut it| it.next())
                .unwrap_or_else(|| ([127, 0, 0, 1], port).into())
        }),
        Duration::from_secs(3),
    ) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    // Send a minimal WebSocket upgrade request
    let request = format!(
        "GET / HTTP/1.1\r\n\
         Host: {}:{}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        host, port
    );

    let mut stream = stream;
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }

    // Read response — look for "101 Switching Protocols" (ws://) vs TLS alert or error
    let mut buf = [0u8; 256];
    match stream.read(&mut buf) {
        Ok(n) if n > 0 => {
            let response = String::from_utf8_lossy(&buf[..n]);
            response.contains("101")
        }
        _ => false,
    }
}

/// Boxed remote-side halves - the common type the direct (TCP+TLS) and
/// `--ssh`-tunneled remote-dial paths converge to below, since their underlying
/// stream generics differ (`MaybeTlsStream<TcpStream>` vs. `ssh::SshTunnel`).
type BoxedRemoteSink = Box<dyn futures::Sink<tokio_tungstenite::tungstenite::Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin + Send>;
type BoxedRemoteSource = Box<dyn futures::Stream<Item = Result<tokio_tungstenite::tungstenite::Message, tokio_tungstenite::tungstenite::Error>> + Unpin + Send>;

/// What the relay reaches a Clay's pipe through: SSH to the server's SSH Pipe, or the Clay
/// running on this machine (src/sshpipe.rs `open_local`).
#[derive(Clone)]
enum PipeSource {
    #[cfg(feature = "ssh-transport")]
    Ssh(crate::ssh::SshLink),
    Local,
    /// The Clay this process runs (`--gui` alone, the master): `sshpipe::open_in_process`.
    InProcess,
}

impl PipeSource {
    async fn open(&self) -> Result<crate::sshpipe::PipeStream, String> {
        match self {
            #[cfg(feature = "ssh-transport")]
            PipeSource::Ssh(link) => match link.open(true).await {
                Ok(tunnel) => Ok(Box::new(tunnel)),
                Err(e) => Err(crate::ssh::render_ssh_error(&e)),
            },
            PipeSource::Local => crate::sshpipe::open_local().await.map_err(|e| e.message()),
            PipeSource::InProcess => crate::sshpipe::open_in_process(),
        }
    }
}

/// The loopback relay in front of a pipe: a listener on `127.0.0.1:0` whose every
/// connection must name the run's token (`?t=`, `proxy_token_ok`) - any account or app on
/// this machine can reach the port, and through the pipe the login needs no password
/// (`.claude/rules/security.md`, the SSH Pipe's rule 3) - and becomes a new pipe
/// connection. The port and the token, for the page's `WS_PORT` and `WS_TOKEN`.
fn pipe_relay(runtime: &tokio::runtime::Runtime, source: PipeSource) -> io::Result<(u16, String)> {
    let mut token_bytes = [0u8; 16];
    getrandom::getrandom(&mut token_bytes).map_err(|e| io::Error::other(format!("no random numbers: {e}")))?;
    let token = hex::encode(token_bytes);

    let local_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let local_port = local_listener.local_addr()?.port();
    local_listener.set_nonblocking(true)?;
    let tokio_listener = {
        let _guard = runtime.enter();
        tokio::net::TcpListener::from_std(local_listener)?
    };

    let proxy_token = token.clone();
    runtime.handle().spawn(async move {
        loop {
            let Ok((local_stream, _)) = tokio_listener.accept().await else { continue };
            let (source, token) = (source.clone(), proxy_token.clone());
            tokio::spawn(async move {
                let _ = ws_proxy_bridge(local_stream, "", None, Some(source), Some(token)).await;
            });
        }
    });
    Ok((local_port, token))
}

/// Whether the WebView's request names the run's token (`?t=`), compared in constant time.
fn proxy_token_ok(query: Option<&str>, token: &str) -> bool {
    let given = query.unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("t=")).unwrap_or("");
    crate::util::constant_time_eq(given.as_bytes(), token.as_bytes())
}

/// Bridge a local WebSocket connection to a remote WebSocket server.
/// Tries WSS first (with self-signed cert support), falls back to `ws_url` when
/// given (the caller passes one only for a loopback host) - unless `pipe` is set, in
/// which case the Clay is reached through its pipe instead and `wss_url`/`ws_url` are
/// ignored. Forwards messages bidirectionally until either side disconnects.
async fn ws_proxy_bridge(
    local_stream: tokio::net::TcpStream,
    wss_url: &str,
    ws_url: Option<&str>,
    pipe: Option<PipeSource>,
    token: Option<String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

    // Accept local WebSocket from WebView - with the run's token when it has one.
    let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        match &token {
            Some(token) if !proxy_token_ok(req.uri().query(), token) => {
                let mut refused = ErrorResponse::new(None);
                *refused.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN;
                Err(refused)
            }
            _ => Ok(resp),
        }
    };
    let local_ws = tokio_tungstenite::accept_hdr_async(local_stream, check).await?;
    let (mut local_sink, mut local_source) = local_ws.split();

    // The login is made here, where the certificate is seen (src/hostlogin.rs); a pipe's needs
    // none.
    let mut host = None;
    let (mut remote_sink, mut remote_source): (BoxedRemoteSink, BoxedRemoteSource) = if let Some(pipe) = pipe {
        let stream = pipe.open().await.map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
        // Plaintext ws:// through the pipe: it never leaves this account (or SSH's channel).
        let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream).await?;
        let (s, r) = ws.split();
        (Box::new(s), Box::new(r))
    } else {
        // Try WSS first with trust-on-first-use pinned cert support, fall back to WS.
        let remote_ws = {
            {
                // The pin is kept under host:port, without the URL's path.
                let host_port_key = wss_url.trim_start_matches("wss://").trim_start_matches("ws://")
                    .split('/').next().unwrap_or_default().to_string();
                let (tls_config, seen) = crate::platform::danger_rustls::login_config(host_port_key.clone());
                let local = crate::util::is_loopback_host(crate::util::host_of_addr(&host_port_key));
                let connector = tokio_tungstenite::Connector::Rustls(
                    std::sync::Arc::new(tls_config)
                );
                let opened = tokio_tungstenite::connect_async_tls_with_config(
                    wss_url, None, false, Some(connector),
                ).await;
                let cert = seen.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|_| opened.is_ok());
                host = Some(HostLogin::new(crate::login2::Server { cert, local }));
                match opened {
                    Ok((ws, _)) => ws,
                    Err(e) => {
                        // Do NOT silently fall back to plaintext ws:// if the WSS failure was a
                        // pinned-certificate mismatch — that's exactly the MITM scenario pinning
                        // exists to catch, and downgrading to plaintext would defeat it entirely.
                        if let Some(mismatch) = crate::platform::danger::take_cert_mismatch() {
                            return Err(format!(
                                "TLS certificate for {} changed (was {}, now {}); refusing to fall back to an unencrypted connection. \
                                 Delete its entry from ~/.clay/known_hosts.dat if you trust the new certificate.",
                                mismatch.host, mismatch.old_fingerprint, mismatch.new_fingerprint
                            ).into());
                        }
                        // WSS failed for an ordinary reason (no listener, no rustls support, etc.):
                        // plain WS only where the caller allowed it (a loopback host).
                        match ws_url {
                            Some(ws_url) => tokio_tungstenite::connect_async(ws_url).await?.0,
                            None => return Err(e.into()),
                        }
                    }
                }
            }
        };
        let (s, r) = remote_ws.split();
        (Box::new(s), Box::new(r))
    };

    // Forward messages in both directions, each past the login's host (never held across an
    // await).
    use tokio_tungstenite::tungstenite::Message;
    let host = std::sync::Mutex::new(host);
    let past = |msg: Message, step: fn(&mut HostLogin, String) -> Pass| -> Result<Message, Pass> {
        match (host.lock().unwrap_or_else(|e| e.into_inner()).as_mut(), msg) {
            (Some(host), Message::Text(text)) => match step(host, text) {
                Pass::On(text) => Ok(Message::Text(text)),
                other => Err(other),
            },
            (_, msg) => Ok(msg),
        }
    };
    // What the page is told of a login that can't be made, before the connection ends.
    let mut told = None;
    let local_to_remote = async {
        while let Some(Ok(msg)) = local_source.next().await {
            if msg.is_close() { break; }
            let mut pass = past(msg, HostLogin::from_page);
            if let Err(Pass::Make(order, request)) = pass {
                let made = tokio::task::spawn_blocking(move || order.make()).await.ok().flatten();
                pass = match host.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|h| h.made(request, made)) {
                    Some(Pass::On(text)) => Ok(Message::Text(text)),
                    Some(other) => Err(other),
                    None => Err(Pass::Drop),
                };
            }
            match pass {
                Ok(msg) => if remote_sink.send(msg).await.is_err() { break; },
                Err(Pass::Stop(text)) => { told = Some(text); break; }
                Err(_) => {}
            }
        }
    };

    let remote_to_local = async {
        while let Some(Ok(msg)) = remote_source.next().await {
            if msg.is_close() { break; }
            match past(msg, HostLogin::from_server) {
                Ok(msg) => if local_sink.send(msg).await.is_err() { break; },
                Err(Pass::Stop(text)) => { let _ = local_sink.send(Message::Text(text)).await; break; }
                Err(_) => {}
            }
        }
    };

    tokio::select! {
        _ = local_to_remote => {},
        _ = remote_to_local => {},
    }
    if let Some(text) = told {
        let _ = local_sink.send(Message::Text(text)).await;
    }

    Ok(())
}

/// Build HTML content with WS params injected into template placeholders,
/// exactly like the HTTP server does. This ensures the inline <script> block
/// in the HTML has the correct values when it executes.
fn build_html(params: &WebViewParams) -> String {
    let mut html = WEB_INDEX_HTML
        .replace("{{WS_HOST}}", &params.ws_host)
        .replace("{{WS_PORT}}", &params.ws_port.to_string())
        .replace("{{WS_PROTOCOL}}", &params.ws_protocol)
        .replace("{{WS_LOCAL_HOST}}", &params.ws_host)
        .replace("{{WS_REMOTE_HOST}}", "")
        .replace("{{CONNECTION_MODE}}", "auto")
        .replace("{{SHOW_CONNECTION_WINDOW}}", if params.server_host.is_some() { "true" } else { "false" })
        .replace("{{THEME_CSS_VARS}}", &params.theme_css)
        .replace("{{CLIENT_VERSION}}", crate::VERSION);

    // This GUI's own build, for /version's Local line when it is attached to another Clay
    // (app.js attachedLocalVersionDetail; a WebView running Clay itself ignores it).
    html = html.replace(
        &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
        &format!("window.WS_PROTOCOL = '{}';\n        window.CLIENT_VERSION_DETAIL = {};",
            params.ws_protocol, js_str(&crate::version_detail())),
    );
    // An earlier Clay here that crashed (src/crashlog.rs): the page says so once it has a
    // world (app.js showCrashNotices). JSON is valid JavaScript; `<` is escaped so the text
    // can't close the script element.
    let notices = crate::crashlog::take_notices();
    if !notices.is_empty() {
        let json = serde_json::to_value(&notices).map(|v| js_json(&v)).unwrap_or_else(|_| "[]".to_string());
        html = html.replace(
            &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
            &format!("window.WS_PROTOCOL = '{}';\n        window.CLAY_CRASH_NOTICES = {};", params.ws_protocol, json),
        );
    }

    // This machine's start-up choices (src/clientconf.rs): every window's Settings shows
    // them, the Settings window above all.
    html = html.replace(
        &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
        &format!("window.WS_PROTOCOL = '{}';\n        {}", params.ws_protocol, client_conf_js()),
    );

    // Through a pipe: the local proxy's token, and that this page reaches its server through
    // one (app.js honours a hello's `peer_login` only then).
    if let Some(ref token) = params.pipe_token {
        html = html.replace(
            &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
            &format!("window.WS_PROTOCOL = '{}';\n        window.WS_TOKEN = {};\n        window.CLAY_PIPE = true;", params.ws_protocol, js_str(token)),
        );
    }

    if params.host_login {
        html = html.replace(
            &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
            &format!("window.WS_PROTOCOL = '{}';\n        window.HOST_LOGIN = true;", params.ws_protocol),
        );
    }

    // Inject real server address for /window command (when using WS proxy)
    if let (Some(ref real_host), Some(real_port)) = (&params.server_host, params.server_port) {
        let proto = if params.server_secure { "https" } else { "http" };
        html = html.replace(
            &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
            &format!("window.WS_PROTOCOL = '{}';\n        window.SERVER_URL = '{}://{}:{}';",
                params.ws_protocol, proto, real_host, real_port),
        );
    }

    // Inject AUTO_PASSWORD into the template's existing <script> block. WEBVIEW_MASTER
    // tells app.js this page runs Clay in-process (its /update is the server's own,
    // src/selfupdate.rs); a remote WebView leaves it undefined.
    if let Some(ref pw_hash) = params.auto_password {
        html = html.replace(
            &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
            &format!("window.WS_PROTOCOL = '{}';\n        window.AUTO_PASSWORD = '{}';\n        window.WEBVIEW_MASTER = true;", params.ws_protocol, pw_hash),
        );
    }

    // Inject WebView-specific CSS and JS overrides
    let webview_overrides = r#"<style>
/* WebView overrides - native app, not mobile browser */
#output-container, #split-output-container { padding: 2px 4px; -webkit-user-select: text; user-select: text; cursor: text; }
#input-container { padding: 2px 4px; }
#output, #split-output { -webkit-user-select: text; user-select: text; }
#output *, #split-output * { -webkit-user-select: text; user-select: text; }
#nav-bar { display: none !important; }
.wv-sel-overlay { position: absolute; background: rgba(50,120,220,0.35); pointer-events: none; z-index: 999; }
.wv-ctx-menu {
    position: fixed; z-index: 10000; background: #2a2a2a; border: 1px solid #555;
    border-radius: 4px; padding: 2px 0; min-width: 80px; box-shadow: 0 2px 8px rgba(0,0,0,0.5);
    font-family: system-ui, sans-serif; font-size: 13px;
}
.wv-ctx-menu div {
    padding: 4px 16px; color: #ddd; cursor: default;
}
.wv-ctx-menu div:hover { background: #3a5a8a; }
.wv-ctx-menu div.disabled { color: #666; }
.wv-ctx-menu div.disabled:hover { background: transparent; }
</style>
<script>
window.WEBVIEW_MODE = true;
window.WEBVIEW_DEVICE_OVERRIDE = 'desktop';
document.addEventListener('DOMContentLoaded', function() {
    /* The output's scroll bar is style.css's (body.device-desktop #output-container). */

    /* Selection highlight overlays */
    var overlays = [];
    function clearOverlays() {
        for (var i = 0; i < overlays.length; i++) overlays[i].remove();
        overlays = [];
    }
    /* The output pane a node is in: the output, or a split's other pane (/split). */
    function paneOf(node) {
        var el = node && (node.nodeType === 1 ? node : node.parentElement);
        return el ? el.closest('#output-container, #split-output-container') : null;
    }
    function addOverlays() {
        var sel = window.getSelection();
        if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return;
        var oc = paneOf(sel.anchorNode) || document.getElementById('output-container');
        if (!oc) return;
        var range = sel.getRangeAt(0);
        var rects = range.getClientRects();
        var cr = oc.getBoundingClientRect();
        for (var i = 0; i < rects.length; i++) {
            var r = rects[i];
            var d = document.createElement('div');
            d.className = 'wv-sel-overlay';
            d.style.left = (r.left - cr.left + oc.scrollLeft) + 'px';
            d.style.top = (r.top - cr.top + oc.scrollTop) + 'px';
            d.style.width = r.width + 'px';
            d.style.height = r.height + 'px';
            oc.appendChild(d);
            overlays.push(d);
        }
    }

    /* Custom context menu (replaces WebKit default) */
    var ctxMenu = null;
    function closeCtxMenu() {
        if (ctxMenu) { ctxMenu.remove(); ctxMenu = null; }
        clearOverlays();
    }
    /* Find data-line-idx values for spans within a selection range */
    function getSelectedLineIndices() {
        var sel = window.getSelection();
        if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return [];
        var range = sel.getRangeAt(0);
        var pane = paneOf(sel.anchorNode);
        var output = pane ? pane.firstElementChild : document.getElementById('output');
        if (!output) return [];
        var spans = output.querySelectorAll('span[data-line-idx]');
        var indices = [];
        for (var i = 0; i < spans.length; i++) {
            if (range.intersectsNode(spans[i])) {
                /* The lid and seq too: an index goes stale once history is prepended above it. */
                var seq = spans[i].getAttribute('data-seq');
                var lid = spans[i].getAttribute('data-lid');
                indices.push({ idx: parseInt(spans[i].getAttribute('data-line-idx'), 10),
                               seq: seq === null ? null : parseInt(seq, 10),
                               lid: lid === null ? null : parseInt(lid, 10) });
            }
        }
        return indices;
    }

    /* Debug selection popup */
    var debugModal = null;
    function closeDebugModal() {
        if (debugModal) { debugModal.remove(); debugModal = null; }
    }
    function showDebugModal(text) {
        closeDebugModal();
        debugModal = document.createElement('div');
        debugModal.style.cssText = 'position:fixed;top:0;left:0;right:0;bottom:0;background:rgba(0,0,0,0.6);z-index:20000;display:flex;align-items:center;justify-content:center;';
        var box = document.createElement('div');
        box.style.cssText = 'background:#1a1a1a;border:1px solid #555;border-radius:6px;padding:12px;max-width:90%;max-height:80%;display:flex;flex-direction:column;gap:8px;min-width:300px;';
        var title = document.createElement('div');
        title.textContent = 'Debug Selection';
        title.style.cssText = 'color:#ddd;font-family:system-ui,sans-serif;font-size:14px;font-weight:bold;';
        box.appendChild(title);
        var pre = document.createElement('pre');
        pre.textContent = text;
        pre.style.cssText = 'color:#c0c0c0;background:#000;padding:8px;border-radius:4px;overflow:auto;max-height:60vh;margin:0;font-size:13px;white-space:pre-wrap;word-break:break-all;';
        box.appendChild(pre);
        var btnRow = document.createElement('div');
        btnRow.style.cssText = 'display:flex;gap:8px;justify-content:flex-end;';
        var copyBtn = document.createElement('button');
        copyBtn.textContent = 'Copy';
        copyBtn.style.cssText = 'padding:4px 16px;background:#3a5a8a;color:#ddd;border:1px solid #555;border-radius:4px;cursor:pointer;font-size:13px;';
        copyBtn.onclick = function() {
            var ta = document.createElement('textarea');
            ta.value = text; ta.style.position = 'fixed'; ta.style.left = '-9999px';
            document.body.appendChild(ta); ta.select(); document.execCommand('copy');
            ta.remove(); copyBtn.textContent = 'Copied!';
            setTimeout(function() { copyBtn.textContent = 'Copy'; }, 1500);
        };
        btnRow.appendChild(copyBtn);
        var closeBtn = document.createElement('button');
        closeBtn.textContent = 'Close';
        closeBtn.style.cssText = 'padding:4px 16px;background:#333;color:#ddd;border:1px solid #555;border-radius:4px;cursor:pointer;font-size:13px;';
        closeBtn.onclick = closeDebugModal;
        btnRow.appendChild(closeBtn);
        box.appendChild(btnRow);
        debugModal.appendChild(box);
        debugModal.addEventListener('mousedown', function(ev) { if (ev.target === debugModal) closeDebugModal(); });
        document.body.appendChild(debugModal);
    }

    document.addEventListener('contextmenu', function(e) {
        /* Only override context menu in the output area; the input area's is app.js's
           (openInputMenu), the textarea's WebKit's. */
        if (!e.target.closest('#output-container, #split-output-container')) return;
        e.preventDefault();
        closeCtxMenu();
        var sel = window.getSelection();
        var hasSelection = sel && sel.toString().length > 0;
        var lineIndices = hasSelection ? getSelectedLineIndices() : [];
        /* Show selection overlays while menu is open */
        if (hasSelection) addOverlays();
        ctxMenu = document.createElement('div');
        ctxMenu.className = 'wv-ctx-menu';
        /* On a link (app.js linkifyUrls): Open Link, and Copy copies its address unless
           the click was on the selection (as the native GUI's menu, select.rs). */
        var link = e.target.closest('a.output-link[href]');
        if (link && !/^https?:$/i.test(link.protocol)) link = null;
        var copyLink = link && !(hasSelection && sel.containsNode(link, true)) ? link.href : null;
        if (link) {
            var openItem = document.createElement('div');
            openItem.textContent = 'Open Link';
            openItem.addEventListener('mousedown', function(ev) {
                ev.stopPropagation();
                closeCtxMenu();
                /* Where a left-click on it goes: the system's browser. */
                var msg = 'open-url:' + link.href;
                if (window.ipc) { window.ipc.postMessage(msg); }
                else { fetch('clay://localhost/ipc', { method: 'POST', body: msg }).catch(function() {}); }
            });
            ctxMenu.appendChild(openItem);
        }
        var copyItem = document.createElement('div');
        copyItem.textContent = 'Copy';
        if (!hasSelection && !copyLink) copyItem.className = 'disabled';
        copyItem.addEventListener('mousedown', function(ev) {
            ev.stopPropagation();
            if (copyLink) {
                var had = document.activeElement;
                var ta = document.createElement('textarea');
                ta.value = copyLink; ta.style.position = 'fixed'; ta.style.left = '-9999px';
                document.body.appendChild(ta); ta.select(); document.execCommand('copy');
                ta.remove();
                if (had && had.focus) had.focus();
            } else if (hasSelection) {
                document.execCommand('copy');
            }
            closeCtxMenu();
        });
        ctxMenu.appendChild(copyItem);
        /* Translate - the selection into English, in app.js's popup (clayTranslate) */
        if (window.clayCanTranslate && window.clayCanTranslate()) {
            var translateItem = document.createElement('div');
            translateItem.textContent = 'Translate';
            if (!hasSelection) translateItem.className = 'disabled';
            var translateText = hasSelection ? sel.toString() : '';
            translateItem.addEventListener('mousedown', function(ev) {
                ev.stopPropagation();
                ev.preventDefault(); /* keep the focus in the popup */
                closeCtxMenu();
                if (translateText) window.clayTranslate(translateText);
            });
            ctxMenu.appendChild(translateItem);
        }
        /* Full Size / Shrink to Fit - on a table AutoSize made fit (app.js) */
        var sizeLabel = window.clayAutoSizeLabel ? window.clayAutoSizeLabel(e.target) : null;
        if (sizeLabel) {
            var sizeItem = document.createElement('div');
            var sizeTarget = e.target;
            sizeItem.textContent = sizeLabel;
            sizeItem.addEventListener('mousedown', function(ev) {
                ev.stopPropagation();
                closeCtxMenu();
                window.clayAutoSizeToggle(sizeTarget);
            });
            ctxMenu.appendChild(sizeItem);
        }
        /* Paste - into the input, as the input's own Paste (app.js clayPasteIntoInput) */
        var pasteItem = document.createElement('div');
        pasteItem.textContent = 'Paste';
        pasteItem.addEventListener('mousedown', function(ev) {
            ev.stopPropagation();
            ev.preventDefault(); /* keep the focus where the paste puts it */
            closeCtxMenu();
            if (window.clayPasteIntoInput) window.clayPasteIntoInput();
        });
        ctxMenu.appendChild(pasteItem);
        /* Debug Selection - show raw ANSI codes */
        var debugItem = document.createElement('div');
        debugItem.textContent = 'Debug Selection';
        if (!hasSelection || lineIndices.length === 0) debugItem.className = 'disabled';
        debugItem.addEventListener('mousedown', function(ev) {
            ev.stopPropagation();
            closeCtxMenu();
            if (hasSelection && lineIndices.length > 0 && window.getDebugSelectionText) {
                var rawText = window.getDebugSelectionText(lineIndices, !!(paneOf(sel.anchorNode) && paneOf(sel.anchorNode).id === 'split-output-container'));
                showDebugModal(rawText);
            }
        });
        ctxMenu.appendChild(debugItem);
        /* Position near cursor, keep on screen */
        var x = e.clientX, y = e.clientY;
        ctxMenu.style.left = x + 'px';
        ctxMenu.style.top = y + 'px';
        document.body.appendChild(ctxMenu);
        var rect = ctxMenu.getBoundingClientRect();
        if (rect.right > window.innerWidth) ctxMenu.style.left = (window.innerWidth - rect.width - 4) + 'px';
        if (rect.bottom > window.innerHeight) ctxMenu.style.top = (window.innerHeight - rect.height - 4) + 'px';
    });
    document.addEventListener('mousedown', function(e) {
        if (ctxMenu && !ctxMenu.contains(e.target)) closeCtxMenu();
        else if (!ctxMenu) clearOverlays();
    });
    document.addEventListener('keydown', function() { closeCtxMenu(); });
});
</script>"#;
    // The OS for the fonts this GUI keeps on it (src/font_profile.rs): the page can't tell
    // from its user agent (Termux's WebKitGTK says Linux). And this program's id, the same
    // in each of its windows, for `/pause` (`AuthRequest.instance_id`): another WebView
    // GUI on this machine shares the page's localStorage, and so its client_uid.
    let webview_overrides = webview_overrides.replace(
        "window.WEBVIEW_MODE = true;",
        &format!("window.WEBVIEW_MODE = true;\nwindow.CLAY_GUI_OS = '{}';\nwindow.CLAY_INSTANCE_ID = '{}';", crate::font_profile::this_os(), crate::util::process_instance_id()),
    );
    html = html.replace("</head>", &format!("{}\n</head>", webview_overrides));

    html
}

/// Build a WebView for a given window, returning the WebView.
/// Extracts WebView construction so it can be reused for new windows.
/// A remote WebView GUI updating its own binary (src/selfupdate.rs), off the event
/// loop: check, download, install, then restart this GUI attached to the same server
/// (`WvEvent::Reload`, the same argv). Every line names this program. When the
/// server's install already replaced this binary (same machine, same file) there is
/// nothing to download - just the restart.
fn self_update_thread(want: crate::selfupdate::UpdateWant, proxy: EventLoopProxy<WvEvent>) {
    const LABEL: &str = "This GUI";
    let attached = crate::selfupdate::attached_target_from_args().unwrap_or_else(|| "the same server".to_string());
    let say = |text: String| { let _ = proxy.send_event(WvEvent::UpdateStatus(text)); };
    if crate::selfupdate::exe_replaced() {
        say(crate::selfupdate::replaced_on_disk(LABEL, &attached));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let _ = proxy.send_event(WvEvent::Reload { to_console: false });
        return;
    }
    #[cfg(target_os = "android")]
    {
        let _ = want;
        say(crate::selfupdate::unavailable(LABEL));
    }
    #[cfg(not(target_os = "android"))]
    {
        let rt = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                say(format!("{LABEL}: failed to start the update: {e}"));
                return;
            }
        };
        let found = |version: String| {
            say(crate::selfupdate::updating(Some(LABEL), &version));
            std::future::ready(())
        };
        let outcome: Result<String, String> = match rt.block_on(crate::platform::check_and_download_update(want, found)) {
            Ok(success) => crate::platform::install_update(&success.temp_path).map(|()| success.version),
            Err(e) => Err(e),
        };
        if let Some(line) = crate::selfupdate::failed(Some(LABEL), &outcome) {
            say(line);
        }
        if outcome.is_ok() {
            let _ = proxy.send_event(WvEvent::Reload { to_console: false });
        }
    }
}

/// Handle an IPC message from the JS side (either via window.webkit.messageHandlers
/// or via the clay://localhost/ipc protocol fallback used on Termux/WebKit2GTK).
fn dispatch_ipc_message(
    body: &str,
    is_master: bool,
    proxy: &EventLoopProxy<WvEvent>,
    reload_tx: &Option<tokio::sync::mpsc::UnboundedSender<crate::WsMessage>>,
    window_id: tao::window::WindowId,
) {
    if let Some(url) = body.strip_prefix("open-url:") {
        open_url_in_browser(url);
    } else if let Some(rest) = body.strip_prefix("new-window:") {
        let (world, auth) = parse_new_window_payload(rest);
        let _ = proxy.send_event(WvEvent::NewWindow { world, auth });
    } else if let Some(json_str) = body.strip_prefix("grep-window:") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
            let pattern = v["pattern"].as_str().unwrap_or("").to_string();
            let world = v["world"].as_str().map(|s| s.to_string());
            let use_regex = v["regex"].as_bool().unwrap_or(false);
            let auth = parse_inherited_auth(&v);
            if !pattern.is_empty() {
                let _ = proxy.send_event(WvEvent::GrepWindow { pattern, world, use_regex, auth });
            }
        }
    } else if let Some(json_str) = body.strip_prefix("note-window:") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
            if let Some(world_index) = v["world_index"].as_u64() {
                let world_name = v["world_name"].as_str().unwrap_or("").to_string();
                let auth = parse_inherited_auth(&v);
                let _ = proxy.send_event(WvEvent::NoteWindow { world_index: world_index as usize, world_name, auth });
            }
        }
    } else if let Some(json_str) = body.strip_prefix("popup-window:") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
            if let Some(kind) = popup_kind(&v) {
                let arg = if kind == "settings" {
                    // Only the popup's own tab ids ever reach the page / URL.
                    js_json(&serde_json::Value::String(settings_tab_name(&serde_json::json!({ "tab": v["arg"] }))))
                } else {
                    js_json(&v["arg"])
                };
                let auth = parse_inherited_auth(&v);
                let _ = proxy.send_event(WvEvent::PopupWindow { kind, arg, auth });
            }
        }
    } else if let Some(json_str) = body.strip_prefix("settings-window:") {
        // Older page: same as popup-window with kind "settings".
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
            let arg = js_json(&serde_json::Value::String(settings_tab_name(&v)));
            let auth = parse_inherited_auth(&v);
            let _ = proxy.send_event(WvEvent::PopupWindow { kind: "settings", arg, auth });
        }
    } else if let Some(payload) = body.strip_prefix("main-action:") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) {
            let _ = proxy.send_event(WvEvent::MainAction { payload: js_json(&v) });
        }
    } else if let Some(payload) = body.strip_prefix("font-preview:") {
        let _ = proxy.send_event(WvEvent::FontPreview { payload: payload.to_string(), from: window_id });
    } else if body == "quit" {
        let _ = proxy.send_event(WvEvent::Quit);
    } else if body == "close-window" {
        // Close only the window that sent this — unlike "quit" (whole app),
        // this is what a spawned window's own Cancel/close button should use.
        let _ = proxy.send_event(WvEvent::CloseWindow(window_id));
    } else if let Some(want) = crate::selfupdate::UpdateWant::from_ipc(body) {
        // This GUI's own half of /update (src/selfupdate.rs): app.js asks for it once
        // the server's half is over, as `update`, `update-force`, `update-newest` or
        // `update-force-newest`. The master runs Clay in-process, so it has no
        // separate binary: its /update is the server's own, whose hot reload starts
        // this window again (app.js sends it there itself; this is for an older page).
        if is_master {
            if let Some(ref tx) = reload_tx {
                let _ = tx.send(crate::WsMessage::SendCommand { world_index: 0, command: want.command() });
            }
        } else {
            let proxy = proxy.clone();
            std::thread::spawn(move || self_update_thread(want, proxy));
        }
    } else if body == "reload:console" {
        // `/reload --console` in an attached WebView (app.js; the master's goes to its server).
        if !is_master {
            let _ = proxy.send_event(WvEvent::Reload { to_console: true });
        }
    } else if body == "reload" {
        if is_master {
            crate::GUI_RELOAD_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
            crate::GUI_RELOAD_NOTIFY.notify_one();
            if let Some(ref tx) = reload_tx {
                let _ = tx.send(crate::WsMessage::SendCommand {
                    world_index: 0,
                    command: "/reload".to_string(),
                });
            }
        } else {
            let _ = proxy.send_event(WvEvent::Reload { to_console: false });
        }
    } else if let Some(json) = body.strip_prefix("client-conf:") {
        // Settings' Server tab and Preferred Interface: this machine's client.dat. The
        // event loop takes it only from the Settings window (it knows which that is).
        let _ = proxy.send_event(WvEvent::ClientConf { payload: json.to_string(), from: window_id });
    } else if body == "connect-close" {
        // /server --close: only meaningful for a remote GUI (detach and become a master).
        // The master webview never sends this — its /server is handled server-side.
        if !is_master {
            let _ = proxy.send_event(WvEvent::RemoteRelaunch { addr: None });
        }
    } else if let Some(addr) = body.strip_prefix("connect:") {
        if !is_master && !addr.is_empty() {
            let _ = proxy.send_event(WvEvent::RemoteRelaunch { addr: Some(addr.to_string()) });
        }
    } else if let Some(rest) = body.strip_prefix("opacity:") {
        if let Ok(opacity) = rest.parse::<f64>() {
            let _ = proxy.send_event(WvEvent::SetOpacity(opacity));
        }
    } else if body == "alert" {
        let _ = proxy.send_event(WvEvent::Alert);
    } else if let Some(rest) = body.strip_prefix("badge:") {
        if let Ok(count) = rest.parse::<usize>() {
            let _ = proxy.send_event(WvEvent::Badge { count, from: window_id });
        }
    } else if let Some(json_str) = body.strip_prefix("notify:") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
            let title = v["title"].as_str().unwrap_or("Clay").to_string();
            let message = v["message"].as_str().unwrap_or("").to_string();
            let _ = proxy.send_event(WvEvent::Notify { title, message, from: window_id });
        }
    }
}

fn build_webview(
    window: &tao::window::Window,
    params: &WebViewParams,
    proxy: &EventLoopProxy<WvEvent>,
    reload_tx: &Option<tokio::sync::mpsc::UnboundedSender<crate::WsMessage>>,
    world_lock: Option<&str>,
    extra_js: Option<&str>,
    // Query appended to the start URL (e.g. `note=3` for a note window, which
    // index.html's <head> reads to keep the chat UI from ever being painted).
    // The custom protocol serves by path, so it never changes which file loads.
    start_query: Option<&str>,
) -> io::Result<wry::WebView> {
    // Build HTML with WS params baked into template placeholders
    let mut html_content = build_html(params);

    // Inject world lock if provided (for new windows locked to a specific world)
    if let Some(world_name) = world_lock {
        html_content = html_content.replace(
            &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
            &format!("window.WS_PROTOCOL = '{}';\n        {}", params.ws_protocol, lock_world_js(world_name)),
        );
    }

    // Inject extra JavaScript (e.g. GREP_MODE for grep windows)
    if let Some(js) = extra_js {
        html_content = html_content.replace(
            &format!("window.WS_PROTOCOL = '{}';", params.ws_protocol),
            &format!("window.WS_PROTOCOL = '{}';\n        {}", params.ws_protocol, js),
        );
    }

    let css_content = WEB_STYLE_CSS.to_string();
    let js_content = WEB_APP_JS.to_string();

    let is_master = params.auto_password.is_some();
    let win_id = window.id();

    // Clone proxy/reload_tx for the protocol IPC fallback (used when
    // window.webkit.messageHandlers is unavailable, e.g. on Termux WebKit2GTK)
    let proxy_for_protocol = proxy.clone();
    let reload_tx_for_protocol = reload_tx.clone();

    let builder = WebViewBuilder::new()
        .with_custom_protocol("clay".into(), move |_id, request| {
            let path = request.uri().path();

            // IPC fallback: JS posts to clay://localhost/ipc when native
            // window.webkit.messageHandlers is unavailable (e.g. Termux WebKit2GTK).
            if path == "/ipc" {
                let msg = String::from_utf8_lossy(request.body()).to_string();
                dispatch_ipc_message(&msg, is_master, &proxy_for_protocol, &reload_tx_for_protocol, win_id);
                return wry::http::Response::builder()
                    .header("Content-Type", "text/plain")
                    .header("Access-Control-Allow-Origin", "*")
                    .body(Cow::Borrowed(b"ok" as &[u8]))
                    .unwrap();
            }

            let (content_type, body): (&str, Cow<'static, [u8]>) = match path {
                "/" | "/index.html" => ("text/html", Cow::Owned(html_content.as_bytes().to_vec())),
                "/style.css" => ("text/css", Cow::Owned(css_content.as_bytes().to_vec())),
                "/app.js" => ("application/javascript", Cow::Owned(js_content.as_bytes().to_vec())),
                "/clay2.png" => ("image/png", Cow::Borrowed(CLAY_LOGO_PNG)),
                // Bundled fonts that style.css's @font-face rules load. Without these
                // the GUI never had JetBrains Mono (the default) unless the OS did.
                "/fonts/jetbrains-mono-latin-wght.woff2" => ("font/woff2", Cow::Borrowed(crate::http::FONT_JETBRAINS_MONO)),
                "/fonts/nunito-latin-400.woff2" => ("font/woff2", Cow::Borrowed(crate::http::FONT_NUNITO)),
                _ => ("text/plain", Cow::Borrowed(b"Not Found")),
            };
            wry::http::Response::builder()
                .header("Content-Type", content_type)
                .header("Access-Control-Allow-Origin", "*")
                .body(body)
                .unwrap()
        })
        .with_url(match start_query {
            Some(q) => format!("clay://localhost/index.html?{}", q),
            None => "clay://localhost/index.html".to_string(),
        })
        .with_clipboard(true)
        .with_devtools(cfg!(debug_assertions) || cfg!(target_os = "android"))
        .with_ipc_handler({
            let proxy = proxy.clone();
            let reload_tx = reload_tx.clone();
            move |req| {
                dispatch_ipc_message(req.body(), is_master, &proxy, &reload_tx, win_id);
            }
        })
        // Open external links in the system browser instead of navigating the WebView.
        // Links use target="_blank", which triggers new_window_req_handler.
        .with_new_window_req_handler(|url, _features| {
            // On Windows WebView2, custom protocol "clay" is served as http://clay.localhost/
            // (our protocol — not one for the browser). Never a window of the WebView's own.
            if !(url.starts_with("clay://") || url.contains("://clay.localhost")) {
                open_url_in_browser(&url);
            }
            wry::NewWindowResponse::Deny
        })
        // Block navigation away from our app (e.g. if a link doesn't use target="_blank")
        .with_navigation_handler(|url| {
            // On Windows WebView2, custom protocol "clay" is served as http://clay.localhost/
            if url.starts_with("clay://") || url.contains("://clay.localhost") {
                true // allow our custom protocol
            } else {
                open_url_in_browser(&url);
                false // block and open in browser
            }
        });

    // On Windows, disable browser accelerator keys (Ctrl+L, Ctrl+N, etc.)
    // so they reach our JS key handler instead of being swallowed by WebView2.
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_browser_accelerator_keys(false)
    };

    // On Linux/GTK (including Android/Termux with patched tao), must use build_gtk() to
    // properly embed the WebView in tao's GTK container. build(&window) produces an
    // invisible WebView on GTK-backed windows.
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window.default_vbox()
            .ok_or_else(|| io::Error::other("Failed to get GTK vbox from window"))?;
        let wv = builder.build_gtk(vbox)
            .map_err(|e| io::Error::other(format!("Failed to create WebView: {}", e)))?;
        // Register clay:// as a local, CORS-enabled scheme so WebKit2GTK allows
        // WebSocket connections to ws://127.0.0.1 from pages loaded via clay://
        {
            use wry::WebViewExtUnix;
            use webkit2gtk::{WebViewExt, WebContextExt, SecurityManagerExt};
            let wk_view = wv.webview();
            if let Some(ctx) = wk_view.context() {
                if let Some(sm) = ctx.security_manager() {
                    sm.register_uri_scheme_as_local("clay");
                    sm.register_uri_scheme_as_cors_enabled("clay");
                }
            }
        }
        wv
    };

    // macOS and Windows: use regular build()
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    )))]
    let webview = builder.build(window)
        .map_err(|e| io::Error::other(format!("Failed to create WebView: {}", e)))?;

    Ok(webview)
}

/// The Settings window closed: tell every other window to drop its font
/// preview. After a Save the page has already sent "commit", which makes this a
/// no-op there; after Cancel or a native close it puts the saved font back.
fn end_font_preview(webviews: &HashMap<WindowId, wry::WebView>) {
    for wv in webviews.values() {
        let _ = wv.evaluate_script("window.__clayFontPreview && window.__clayFontPreview(null);");
    }
}

/// A window closed: if it was a popup window, forget it; the Settings window also
/// ends any font preview it was showing on the other windows.
fn forget_popup_window(
    popup_windows: &mut HashMap<&'static str, WindowId>,
    closed: WindowId,
    webviews: &HashMap<WindowId, wry::WebView>,
) {
    let kind = popup_windows.iter().find(|(_, id)| **id == closed).map(|(k, _)| *k);
    if let Some(kind) = kind {
        popup_windows.remove(kind);
        if kind == "settings" {
            end_font_preview(webviews);
        }
    }
}

/// Create and run the WebView window with custom protocol to serve embedded web content.
/// Uses custom protocol (clay://) instead of with_html() because with_html() loads
/// content with a null origin, which blocks WebSocket connections on WebKit2GTK.
/// Supports multiple windows within a single event loop.
fn create_webview_window(
    title: &str,
    params: &WebViewParams,
    reload_tx: Option<tokio::sync::mpsc::UnboundedSender<crate::WsMessage>>,
) -> io::Result<()> {
    // The windows' class (X11's WM_CLASS, Wayland's app id) is `clay`, whatever the binary
    // is called: docks match a window to clay.desktop by it, for the activity badge.
    #[cfg(target_os = "linux")]
    glib::set_prgname(Some("clay"));
    let event_loop = EventLoopBuilder::<WvEvent>::with_user_event().build();
    let proxy: EventLoopProxy<WvEvent> = event_loop.create_proxy();
    #[cfg(target_os = "linux")]
    {
        gdk::set_program_class("clay");
        crate::desktop::ensure_desktop_file();
    }
    // Every window's own icon, `/window`'s included: a window menu or taskbar that can't match
    // the window to clay.desktop (Termux has none) draws a stock one without it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(icon) = gtk::gdk_pixbuf::Pixbuf::from_read(std::io::Cursor::new(crate::desktop::ICON)) {
        gtk::Window::set_default_icon(&icon);
    }

    let window_theme = if load_user_theme().is_light() {
        Some(tao::window::Theme::Light)
    } else {
        Some(tao::window::Theme::Dark)
    };
    // A restart's window opens where the last one was, at its size and state
    // (src/keptwindow.rs: tao's outer position and inner size, logical).
    let kept = crate::keptwindow::take(crate::keptwindow::WEBVIEW);
    let mut kept_windowed = crate::keptwindow::Windowed::from(kept.as_ref().map(|k| (k.x, k.y, k.w, k.h)));
    let (width, height) = kept.as_ref().map_or((800.0, 600.0), |k| (f64::from(k.w), f64::from(k.h)));
    let mut builder = WindowBuilder::new()
        .with_title(title)
        .with_theme(window_theme)
        .with_inner_size(tao::dpi::LogicalSize::new(width, height));
    if let Some(k) = &kept {
        if k.placed {
            builder = builder.with_position(tao::dpi::LogicalPosition::new(f64::from(k.x), f64::from(k.y)));
        }
        builder = match k.state {
            crate::keptwindow::WindowState::Windowed => builder,
            crate::keptwindow::WindowState::Maximized => builder.with_maximized(true),
            crate::keptwindow::WindowState::Fullscreen => builder.with_fullscreen(Some(tao::window::Fullscreen::Borderless(None))),
        };
        crate::debug_log(true, &format!("KEPT WINDOW: opened from {k:?}"));
    }
    let window = builder
        .build(&event_loop)
        .map_err(|e| io::Error::other(format!("Failed to create window: {}", e)))?;

    // Suppress WebKit/JSC stderr noise while WebKit starts up in this process - from
    // the first WebKit call (the spell-checking WebContext just below) through the
    // first webview. That start-up prints "Overriding existing handler for signal 10.
    // Set JSC_SIGNAL_FOR_GC ..." because Clay owns SIGUSR1 (hot reload) and JSC's GC
    // wants it; it is harmless (JSC_SIGNAL_FOR_GC itself can't be used - this WebKit
    // rejects any unknown JSC_* variable with "ERROR: invalid option"). When the guard
    // started after the WebContext call, the warning came back.
    // Must not wrap EventLoopBuilder or WindowBuilder - GTK/tao panics there would be
    // swallowed (54a3910); both are created above.
    #[cfg(unix)]
    let _stderr_guard = StderrSuppress::new();

    // Enable spell checking on Linux (WebKit2GTK)
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "android",
    ))]
    {
        use webkit2gtk::{WebContextExt, WebContext};
        let ctx = WebContext::default().unwrap();
        ctx.set_spell_checking_enabled(true);
        ctx.set_spell_checking_languages(&["en"]);
    }

    // Build the first webview
    // Attached with a login saved for the server: the page logs in with it as with an
    // inherited one (app.js seedInheritedAuth), its auth key first.
    let saved_js = params.saved_login.as_ref().map(saved_login_js);
    let webview = build_webview(&window, params, &proxy, &reload_tx, None, saved_js.as_deref(), None)?;

    #[cfg(unix)]
    drop(_stderr_guard);

    // Store windows and webviews in HashMaps keyed by WindowId for multi-window support
    let mut windows: HashMap<WindowId, tao::window::Window> = HashMap::new();
    let mut webviews: HashMap<WindowId, wry::WebView> = HashMap::new();
    let window_id = window.id();
    // The first window is the app: closing it quits, even with spawned windows (Settings,
    // notes, /window, grep) still open - those only make sense alongside it.
    let main_window_id = window_id;
    windows.insert(window_id, window);
    webviews.insert(window_id, webview);

    // Clone params for use inside the event loop closure (needed for creating new windows)
    let params = params.clone();

    // The popup windows that are open, by kind (at most one of each).
    let mut popup_windows: HashMap<&'static str, WindowId> = HashMap::new();

    event_loop.run(move |event, event_loop_target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                window_id,
                ..
            } => {
                // Remove the closed window and its webview
                windows.remove(&window_id);
                webviews.remove(&window_id);
                forget_popup_window(&mut popup_windows, window_id, &webviews);
                if window_id == main_window_id {
                    // Same as WvEvent::Quit: /quit's cleanup in the Clay this GUI runs,
                    // then exit, which drops every remaining window with the event loop.
                    crate::quit_in_process_clay();
                    // tao ends the process itself (Windows' ExitProcess runs no atexit).
                    crate::crashlog::exit_reason("window closed");
                    crate::crashlog::finish();
                    *control_flow = ControlFlow::Exit;
                } else if windows.is_empty() {
                    crate::crashlog::exit_reason("last window closed");
                    crate::crashlog::finish();
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(WvEvent::Quit) => {
                // What /quit does, before the process ends: the master GUI's App (on the
                // runtime thread) flushes its archive, ends its TLS proxies and gives the
                // router its port back. Attached to another Clay, only a UPnP mapping
                // (none) is looked at.
                crate::quit_in_process_clay();
                crate::crashlog::exit_reason("quit");
                crate::crashlog::finish();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(WvEvent::SetOpacity(opacity)) => {
                // Broadcast opacity to all windows
                #[cfg(all(
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    ),
                    not(target_os = "android"),
                ))]
                {
                    use tao::platform::unix::WindowExtUnix;
                    use gtk::prelude::WidgetExt;
                    for win in windows.values() {
                        let gtk_win = win.gtk_window();
                        gtk_win.set_opacity(opacity);
                    }
                }
                #[cfg(any(
                    target_os = "android",
                    not(any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )),
                ))]
                { let _ = opacity; }
            }
            Event::UserEvent(WvEvent::UpdateStatus(ref msg)) => {
                // Broadcast update status to all webviews
                let script = format!("window.showUpdateStatus({})", js_str(msg));
                for wv in webviews.values() {
                    let _ = wv.evaluate_script(&script);
                }
            }
            Event::UserEvent(WvEvent::Reload { to_console }) => {
                // Remote GUI reload: restart the binary (no state to save — state lives on server)
                // Show error in first available webview if exec fails
                let _first_wv = webviews.values().next();
                let show = |text: &str| if let Some(wv) = _first_wv {
                    let _ = wv.evaluate_script(&format!(
                        "window.showUpdateStatus({})",
                        serde_json::to_string(text).unwrap_or_default()
                    ));
                };
                // `/reload --console`: a console attached to the same server, only where the
                // console can run (platform::ui_switch_problem).
                if let Some(why) = to_console
                    .then(|| crate::platform::ui_switch_problem(crate::platform::UiKind::Console))
                    .flatten()
                {
                    show(&why);
                    return;
                }
                let args: Vec<String> = crate::clientconf::launch_args();
                #[cfg_attr(not(any(all(unix, not(target_os = "android")), windows)), allow(unused_variables))]
                let args = if to_console {
                    crate::platform::attached_switch_args(args, crate::platform::UiKind::Console)
                } else {
                    args
                };
                #[cfg(all(unix, not(target_os = "android")))]
                {
                    if let Ok((exe_path, _)) = crate::get_executable_path() {
                        let argv0 = std::env::args().next().unwrap_or_default();
                        let c_exe = std::ffi::CString::new(exe_path.to_string_lossy().as_bytes()).unwrap();
                        let c_args: Vec<std::ffi::CString> = std::iter::once(&argv0).chain(args.iter())
                            .map(|a| std::ffi::CString::new(a.as_bytes()).unwrap())
                            .collect();
                        let c_arg_ptrs: Vec<*const libc::c_char> = c_args.iter()
                            .map(|a| a.as_ptr())
                            .chain(std::iter::once(std::ptr::null()))
                            .collect();
                        crate::crashlog::replacing("reload");
                        unsafe { libc::execv(c_exe.as_ptr(), c_arg_ptrs.as_ptr()); }
                        // If exec fails, show error in WebView
                        show("Reload failed: exec error");
                    } else {
                        show("Reload failed: cannot find binary");
                    }
                }
                #[cfg(windows)]
                {
                    if let Ok((exe_path, _)) = crate::get_executable_path() {
                        let started = if to_console {
                            crate::platform::spawn_console_from_gui(&exe_path, &args).map(|_| ())
                        } else {
                            std::process::Command::new(&exe_path).args(&args).spawn().map(|_| ())
                        };
                        match started {
                            Ok(()) => crate::crashlog::exit_process(0, "reload"),
                            Err(_) => show("Reload failed: spawn error"),
                        }
                    } else {
                        show("Reload failed: cannot find binary");
                    }
                }
                #[cfg(not(any(all(unix, not(target_os = "android")), windows)))]
                show("Reload not supported on this platform");
            }
            Event::UserEvent(WvEvent::RemoteRelaunch { ref addr }) => {
                // Remote GUI /server: relaunch attached elsewhere, or (addr=None) detach
                // and become an independent master. No state to save — a remote client's
                // state lives on whichever server it's attached to.
                if let Err(e) = crate::platform::exec_relaunch(addr.as_deref(), true) {
                    if let Some(wv) = webviews.values().next() {
                        let _ = wv.evaluate_script(&format!(
                            "window.showUpdateStatus({})", js_str(&format!("Connect failed: {e}"))
                        ));
                    }
                }
            }
            Event::UserEvent(WvEvent::NewWindow { ref world, ref auth }) => {
                // Create a new window in the same process
                let win_title = match world {
                    Some(ref w) => format!("Clay - {}", w),
                    None => "Clay".to_string(),
                };
                let new_window = match WindowBuilder::new()
                    .with_title(&win_title)
                    .with_theme(window_theme)
                    .with_inner_size(tao::dpi::LogicalSize::new(800.0, 600.0))
                    .build(event_loop_target)
                {
                    Ok(w) => w,
                    Err(_) => return,
                };

                let world_lock = world.as_deref();
                let extra_js = spawned_window_js(None, auth);
                match build_webview(&new_window, &params, &proxy, &reload_tx, world_lock, extra_js.as_deref(), None) {
                    Ok(wv) => {
                        let id = new_window.id();
                        windows.insert(id, new_window);
                        webviews.insert(id, wv);
                    }
                    Err(_) => {
                        // Window will be dropped, which is fine
                    }
                }
            }
            Event::UserEvent(WvEvent::GrepWindow { ref pattern, ref world, use_regex, ref auth }) => {
                // Create a half-height grep results window
                let win_title = format!("Clay - grep: {}", pattern);
                let new_window = match WindowBuilder::new()
                    .with_title(&win_title)
                    .with_theme(window_theme)
                    .with_inner_size(tao::dpi::LogicalSize::new(800.0, 300.0))
                    .build(event_loop_target)
                {
                    Ok(w) => w,
                    Err(_) => return,
                };

                // Build GREP_MODE JS injection
                let grep_js = grep_mode_js(pattern, use_regex);
                let world_lock = world.as_deref();
                let extra_js = spawned_window_js(Some(grep_js), auth);
                if let Ok(wv) = build_webview(&new_window, &params, &proxy, &reload_tx, world_lock, extra_js.as_deref(), None) {
                    let id = new_window.id();
                    windows.insert(id, new_window);
                    webviews.insert(id, wv);
                }
            }
            Event::UserEvent(WvEvent::NoteWindow { world_index, ref world_name, ref auth }) => {
                // Create a note-editor window, sized for text editing rather
                // than a full chat client (this is a small self-contained form,
                // not world-locked — NOTE_MODE alone tells the client which
                // world's notes to fetch/save).
                let win_title = format!("Clay - Notes: {}", world_name);
                let new_window = match WindowBuilder::new()
                    .with_title(&win_title)
                    .with_theme(window_theme)
                    .with_inner_size(tao::dpi::LogicalSize::new(700.0, 500.0))
                    .build(event_loop_target)
                {
                    Ok(w) => w,
                    Err(_) => return,
                };

                let note_js = format!("window.NOTE_MODE = {{ world_index: {} }};", world_index);
                let extra_js = spawned_window_js(Some(note_js), auth);
                let note_query = format!("note={}", world_index);
                if let Ok(wv) = build_webview(&new_window, &params, &proxy, &reload_tx, None, extra_js.as_deref(), Some(&note_query)) {
                    let id = new_window.id();
                    windows.insert(id, new_window);
                    webviews.insert(id, wv);
                }
            }
            Event::UserEvent(WvEvent::CloseWindow(id)) => {
                // Close just this one window (e.g. the note editor's Cancel
                // button) — same removal logic as a native CloseRequested,
                // but triggered from JS via IPC rather than the OS chrome.
                windows.remove(&id);
                webviews.remove(&id);
                forget_popup_window(&mut popup_windows, id, &webviews);
                if windows.is_empty() {
                    crate::crashlog::exit_reason("last window closed");
                    crate::crashlog::finish();
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(WvEvent::ClientConf { ref payload, from }) => {
                // Only the Settings window saves this machine's start-up choices: a
                // window showing a server's text has no business rewriting where the next
                // bare `clay` attaches (security review 2026-11-21).
                if client_conf_sender_ok(popup_windows.get("settings").copied(), from) {
                    if let Err(e) = save_client_conf_from_page(payload) {
                        crate::debug_log(true, &format!("webview: client.dat not saved: {e}"));
                    }
                } else {
                    crate::debug_log(true, "webview: client-conf from a window that isn't Settings, ignored");
                }
            }
            Event::UserEvent(WvEvent::PopupWindow { kind, ref arg, ref auth }) => {
                let kind_json = serde_json::Value::String(kind.to_string()).to_string();
                // /info's window: this process's own figures as of now, for an attached GUI
                // (app.js shows them only when this GUI doesn't run Clay itself).
                let host_info = if kind == "info" {
                    serde_json::to_value(crate::info::own_process_section("This GUI's process"))
                        .map(|v| format!("window.CLAY_HOST_INFO = {};", js_json(&v)))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                // One window per kind: a second request focuses it and hands it the new arg.
                if let Some(id) = popup_windows.get(kind).copied() {
                    if let (Some(w), Some(wv)) = (windows.get(&id), webviews.get(&id)) {
                        w.set_focus();
                        let _ = wv.evaluate_script(&format!(
                            "{host_info}window.__clayPopupArg && window.__clayPopupArg({}, {});", kind_json, arg));
                        return;
                    }
                    popup_windows.remove(kind);
                }
                let (title, width, height) = popup_window_spec(kind);
                let new_window = match WindowBuilder::new()
                    .with_title(title)
                    .with_theme(window_theme)
                    .with_inner_size(tao::dpi::LogicalSize::new(width, height))
                    .build(event_loop_target)
                {
                    Ok(w) => w,
                    Err(_) => return,
                };
                let popup_js = format!("{host_info}window.POPUP_MODE = {{ kind: {}, arg: {} }};", kind_json, arg);
                let extra_js = spawned_window_js(Some(popup_js), auth);
                // `popup=` lets index.html's <head> hide the chat UI before first paint.
                let query = format!("popup={}", kind);
                if let Ok(wv) = build_webview(&new_window, &params, &proxy, &reload_tx, None, extra_js.as_deref(), Some(&query)) {
                    let id = new_window.id();
                    windows.insert(id, new_window);
                    webviews.insert(id, wv);
                    popup_windows.insert(kind, id);
                }
            }
            Event::UserEvent(WvEvent::MainAction { ref payload }) => {
                if let Some(wv) = webviews.get(&main_window_id) {
                    let _ = wv.evaluate_script(&format!(
                        "window.__clayMainAction && window.__clayMainAction({});", payload));
                }
                if let Some(w) = windows.get(&main_window_id) {
                    w.set_focus();
                }
            }
            Event::UserEvent(WvEvent::FontPreview { ref payload, from }) => {
                if let Some(js) = font_preview_js(payload) {
                    for (id, wv) in webviews.iter() {
                        if *id != from {
                            let _ = wv.evaluate_script(&js);
                        }
                    }
                }
            }
            // Taskbar Alert (src/desktop.rs): any window's page may ask; the main window's
            // taskbar button flashes, once until a Clay window has focus again.
            Event::UserEvent(WvEvent::Alert) => {
                if !windows.values().any(|w| w.is_focused()) && crate::desktop::alert_once() {
                    if let Some(w) = windows.get(&main_window_id) {
                        w.request_user_attention(Some(tao::window::UserAttentionType::Informational));
                    }
                }
            }
            // What a restart keeps (src/keptwindow.rs): the main window as it is now.
            Event::WindowEvent { event: WindowEvent::Resized(_) | WindowEvent::Moved(_), window_id, .. } if window_id == main_window_id => {
                if let Some(w) = windows.get(&main_window_id) {
                    note_kept_window(w, &mut kept_windowed);
                }
            }
            Event::WindowEvent { event: WindowEvent::Focused(true), .. } => {
                crate::desktop::alert_reset();
                // GTK's urgency hint stays until it is taken back.
                if let Some(w) = windows.get(&main_window_id) {
                    w.request_user_attention(None);
                }
            }
            // The badge and `/notify` are the main window's: every window's page has its own
            // connection, its own count and its own copy of a notification.
            Event::UserEvent(WvEvent::Badge { count, from }) if from == main_window_id => {
                crate::desktop::set_badge(count, windows.get(&main_window_id).and_then(native_window_handle));
            }
            Event::UserEvent(WvEvent::Notify { ref title, ref message, from }) if from == main_window_id => {
                crate::desktop::notify(title, message);
            }
            _ => {}
        }
    });
}

/// The main window moved, was resized or maximized (tao reports a maximize as a move):
/// that is what a restart keeps. `windowed` is the window when last neither maximized
/// nor fullscreen, the size it comes back to.
fn note_kept_window(w: &tao::window::Window, windowed: &mut crate::keptwindow::Windowed) {
    use crate::keptwindow::{KeptWindow, WindowState};
    let sf = w.scale_factor();
    let state = if w.fullscreen().is_some() {
        WindowState::Fullscreen
    } else if w.is_maximized() {
        WindowState::Maximized
    } else {
        WindowState::Windowed
    };
    let size = w.inner_size().to_logical::<f64>(sf);
    let pos = w.outer_position().ok().map(|p| p.to_logical::<f64>(sf));
    let here = pos.map_or((0.0, 0.0), |p| (p.x as f32, p.y as f32));
    let here = (here.0, here.1, size.width as f32, size.height as f32);
    let (x, y, width, height) = windowed.see(state, here, std::time::Instant::now());
    crate::keptwindow::note(KeptWindow {
        gui: crate::keptwindow::WEBVIEW.into(),
        x,
        y,
        w: width,
        h: height,
        placed: pos.is_some(),
        state,
        display: None,
        zoom: None,
    });
}

/// The window's HWND, for its taskbar button's badge (Windows; nothing elsewhere).
fn native_window_handle(window: &tao::window::Window) -> Option<isize> {
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        Some(window.hwnd())
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn test_set_software_render_env_vars_sets_all_three() {
        // Guards the desktop-Linux GL/EGL abort fallback (see
        // platform::maybe_gui_software_fallback / gui_software_fallback_restart):
        // these are the exact vars that stop WebKit2GTK from calling abort() when
        // it can't init a GBM EGL display, and stop it/Mesa from touching the GPU
        // driver at all afterward.
        std::env::remove_var("WEBKIT_DISABLE_COMPOSITING_MODE");
        std::env::remove_var("WEBKIT_DISABLE_DMABUF_RENDERER");
        std::env::remove_var("LIBGL_ALWAYS_SOFTWARE");

        set_software_render_env_vars();

        assert_eq!(std::env::var("WEBKIT_DISABLE_COMPOSITING_MODE").as_deref(), Ok("1"));
        assert_eq!(std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").as_deref(), Ok("1"));
        assert_eq!(std::env::var("LIBGL_ALWAYS_SOFTWARE").as_deref(), Ok("1"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_should_disable_a11y_bridge_truth_table() {
        // Guards the at-spi2-atk NULL-deref workaround (see
        // disable_a11y_bridge_if_broken): only disable the bridge when the user
        // hasn't configured it themselves AND the bus genuinely can't be reached.
        assert!(should_disable_a11y_bridge(false, false)); // broken, no user override -> disable
        assert!(!should_disable_a11y_bridge(false, true)); // healthy -> leave it alone
        assert!(!should_disable_a11y_bridge(true, false)); // user override wins even if broken
        assert!(!should_disable_a11y_bridge(true, true)); // user override wins when healthy too
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_disable_a11y_bridge_if_broken_respects_user_override() {
        // A user who already set either variable must never be overridden,
        // regardless of what the live bus probe would otherwise find.
        let saved_no_at_bridge = std::env::var("NO_AT_BRIDGE").ok();
        let saved_gtk_a11y = std::env::var("GTK_A11Y").ok();

        std::env::set_var("NO_AT_BRIDGE", "user-set-sentinel");
        std::env::remove_var("GTK_A11Y");

        disable_a11y_bridge_if_broken();

        assert_eq!(std::env::var("NO_AT_BRIDGE").as_deref(), Ok("user-set-sentinel"));
        assert!(std::env::var("GTK_A11Y").is_err());

        // Restore whatever was there before this test ran.
        match saved_no_at_bridge {
            Some(v) => std::env::set_var("NO_AT_BRIDGE", v),
            None => std::env::remove_var("NO_AT_BRIDGE"),
        }
        match saved_gtk_a11y {
            Some(v) => std::env::set_var("GTK_A11Y", v),
            None => std::env::remove_var("GTK_A11Y"),
        }
    }
}

#[cfg(test)]
mod inherited_auth_tests {
    use super::*;

    #[test]
    fn inherited_auth_js_cannot_break_out_of_the_script_block() {
        let auth = InheritedAuth {
            password: "a'b\"c\\d</script><b>\u{2028}".to_string(),
            username: Some("bob".to_string()),
        };
        let js = inherited_auth_js(&auth);
        assert!(!js.contains('<'), "raw '<' in {js}");
        assert!(!js.contains('\u{2028}'));
        let json = js.strip_prefix("window.INHERITED_AUTH = ").unwrap().strip_suffix(';').unwrap();
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(v["password"], auth.password.as_str());
        assert_eq!(v["username"], "bob");
    }

    #[test]
    fn new_window_payload_is_json() {
        assert_eq!(parse_new_window_payload(""), (None, None));
        assert_eq!(parse_new_window_payload(r#"{"world":"","auth":null}"#), (None, None));
        let (world, auth) = parse_new_window_payload(
            r#"{"world":"MyWorld","auth":{"password":"pw","username":null}}"#);
        assert_eq!(world.as_deref(), Some("MyWorld"));
        assert_eq!(auth, Some(InheritedAuth { password: "pw".to_string(), username: None }));
        // Master mode sends auth: null; an empty password is not a credential.
        assert_eq!(parse_new_window_payload(r#"{"world":null,"auth":null}"#), (None, None));
        let (_, auth) = parse_new_window_payload(r#"{"world":null,"auth":{"password":""}}"#);
        assert_eq!(auth, None);
    }

    #[test]
    fn spawned_window_js_combines_mode_and_auth() {
        let auth = Some(InheritedAuth { password: "pw".to_string(), username: None });
        assert_eq!(spawned_window_js(None, &None), None);
        assert_eq!(spawned_window_js(Some("M;".into()), &None).as_deref(), Some("M;"));
        let both = spawned_window_js(Some("M;".into()), &auth).unwrap();
        assert!(both.starts_with("M;") && both.contains("window.INHERITED_AUTH"));
        assert!(format!("{:?}", auth).contains("<redacted>") && !format!("{:?}", auth).contains("pw\""));
    }
}

#[cfg(test)]
mod settings_window_tests {
    use super::*;

    /// The page is handed this machine's start-up choices (src/clientconf.rs) without the
    /// stored secrets, and the Settings window saves them back to client.dat: a secret it
    /// didn't type stays, a Save that never opened the Server tab changes nothing of it,
    /// and the preference is written only when changed (security review 2026-11-21).
    #[test]
    fn a_page_reads_and_saves_this_machines_server_page() {
        let _lock = crate::clientconf::FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let file = crate::clay_config_path(crate::clientconf::FILE);
        let _ = std::fs::remove_file(&file);
        let read = || -> serde_json::Value {
            let js = client_conf_js();
            serde_json::from_str(js.strip_prefix("window.CLIENT_CONF = ").unwrap().strip_suffix(';').unwrap()).unwrap()
        };
        let v = read();
        assert_eq!(v["interfaces"][0]["value"], "tui", "{v}");
        assert_eq!((&v["server"]["host"], &v["server"]["hasPassword"]), (&serde_json::json!(""), &serde_json::json!(false)));
        save_client_conf_from_page(r#"{"server":{"host":"mud.example","port":"4000","username":"","password":"pw-secret</script>","authKey":"key-secret"},"shown":"tui","preferred":"tui"}"#).unwrap();
        let conf = crate::clientconf::ClientConf::load();
        assert_eq!(conf.default_server(), Some("mud.example:4000"));
        assert_eq!(conf.preferred, None, "unchanged: not written");
        // What the page is given: that they are saved, never what they are.
        let js = client_conf_js();
        assert!(!js.contains("pw-secret") && !js.contains("key-secret") && !js.contains('<'), "{js}");
        let v = read();
        assert_eq!((&v["server"]["hasPassword"], &v["server"]["hasAuthKey"]), (&serde_json::json!(true), &serde_json::json!(true)));
        assert!(v["server"].get("password").is_none() && v["server"].get("authKey").is_none());
        // A Save from General (the Server tab never opened): the default server stays.
        save_client_conf_from_page(r#"{"server":null,"shown":"tui","preferred":"tui"}"#).unwrap();
        assert_eq!(crate::clientconf::ClientConf::load().default_server(), Some("mud.example:4000"));
        // The Server tab saved with both secrets untyped: both stay.
        save_client_conf_from_page(r#"{"server":{"host":"mud.example","port":"4000","username":"bob","password":null,"authKey":null}}"#).unwrap();
        let login = crate::clientconf::ClientConf::load().login_for("mud.example:4000").unwrap();
        assert_eq!((login.username(), login.password(), login.auth_key()), (Some("bob"), Some("pw-secret</script>"), Some("key-secret")));
        // Forget drops them.
        save_client_conf_from_page(r#"{"server":{"host":"mud.example","port":"4000","username":"","password":null,"authKey":null,"forget":true}}"#).unwrap();
        assert!(crate::clientconf::ClientConf::load().login_for("mud.example:4000").is_none());
        assert!(save_client_conf_from_page(r#"{"server":{"host":"mud.example","port":"x"}}"#).is_err());
        assert!(save_client_conf_from_page(r#"{"server":{"host":"mud.example';x","port":""}}"#).is_err());
        save_client_conf_from_page(r#"{"shown":"tui","preferred":"gui"}"#).unwrap();
        assert_eq!(crate::clientconf::ClientConf::load().preferred, Some(crate::clientconf::Interface::Gui));
        let _ = std::fs::remove_file(&file);
    }

    /// Only the Settings window's `client-conf:` is taken.
    #[test]
    fn only_the_settings_window_saves_client_conf() {
        assert!(client_conf_sender_ok(Some(7), 7));
        assert!(!client_conf_sender_ok(Some(7), 1), "the main window, a /window, a grep window");
        assert!(!client_conf_sender_ok(None, 1), "no Settings window open");
    }

    /// A value spliced into a page's inline script comes out as the string it was and
    /// nothing more, whatever a server put in it (`OpenWindow { world }`): no quote,
    /// backslash, `</script>` or the splice's own marker text ends the literal.
    #[test]
    fn a_spliced_value_cannot_become_script() {
        let hostile = [
            "\\';alert(1);//",
            "</script><script>alert(1)</script>",
            "a\nb\u{2028}c",
            "window.WS_PROTOCOL = 'ws';",
            "\"]});alert(1);//",
        ];
        for world in hostile {
            let js = lock_world_js(world);
            let literal = js.strip_prefix("window.LOCK_WORLD = ").unwrap().strip_suffix(';').unwrap();
            assert_eq!(serde_json::from_str::<String>(literal).unwrap(), world, "{js}");
            assert!(!literal.contains('<') && !literal.contains('\'') && !literal.contains('\n') && !literal.contains('\u{2028}'), "{js}");
            let js = grep_mode_js(world, true);
            let literal = js.strip_prefix("window.GREP_MODE = ").unwrap().strip_suffix(';').unwrap();
            let v: serde_json::Value = serde_json::from_str(literal).unwrap();
            assert_eq!((v["pattern"].as_str(), v["regex"].as_bool()), (Some(world), Some(true)), "{js}");
            assert!(!literal.contains('<') && !literal.contains('\''), "{js}");
        }
        // In the page itself: the marker the later splices look for is still there once,
        // so a world name holding it was not spliced into.
        let params = WebViewParams {
            ws_host: "127.0.0.1".into(), ws_port: 1, ws_protocol: "ws".into(), auto_password: None,
            theme_css: String::new(), server_host: None, server_port: None, server_secure: false, saved_login: None,
            pipe_token: None,
            host_login: false,
        };
        let marker = "window.WS_PROTOCOL = 'ws';";
        let html = build_html(&params).replace(marker, &format!("{marker}\n        {}", lock_world_js(marker)));
        assert_eq!(html.matches(marker).count(), 1, "the marker never occurs inside a spliced value");
    }

    #[test]
    fn settings_tab_name_accepts_only_tab_ids() {
        let tab = |s: &str| settings_tab_name(&serde_json::from_str(s).unwrap());
        assert_eq!(tab(r#"{"tab":"font"}"#), "font");
        assert_eq!(tab(r#"{"tab":"clay-server"}"#), "clay-server");
        // Anything else (it ends up in a URL query and injected JS) is "general".
        assert_eq!(tab(r#"{"tab":"x&y=1"}"#), "general");
        assert_eq!(tab(r#"{"tab":"'); alert(1); ('"}"#), "general");
        assert_eq!(tab(r#"{"tab":""}"#), "general");
        assert_eq!(tab(r#"{}"#), "general");
    }

    #[test]
    fn popup_kind_accepts_only_known_popups() {
        let kind = |s: &str| popup_kind(&serde_json::from_str(s).unwrap());
        assert_eq!(kind(r#"{"kind":"settings"}"#), Some("settings"));
        assert_eq!(kind(r#"{"kind":"help"}"#), Some("help"));
        assert_eq!(kind(r#"{"kind":"actions","arg":"W"}"#), Some("actions"));
        assert_eq!(kind(r#"{"kind":"worlds","arg":{"edit":"X"}}"#), Some("worlds"));
        // Anything else (it ends up in a URL query and injected JS) opens nothing.
        assert_eq!(kind(r#"{"kind":"note"}"#), None);
        assert_eq!(kind(r#"{"kind":"help&x=1"}"#), None);
        assert_eq!(kind(r#"{}"#), None);
        for k in POPUP_KINDS {
            assert!(popup_window_spec(k).0.starts_with("Clay - "));
        }
    }

    /// Through a pipe (`--ssh`, or the Clay running here) the local proxy lets a
    /// connection through only with the run's token.
    #[test]
    fn the_pipe_proxy_wants_its_token() {
        assert!(proxy_token_ok(Some("t=abc123"), "abc123"));
        assert!(proxy_token_ok(Some("x=1&t=abc123"), "abc123"));
        assert!(!proxy_token_ok(Some("t=abc12"), "abc123"));
        assert!(!proxy_token_ok(None, "abc123"));
    }

    #[test]
    fn js_json_cannot_break_out_of_a_script() {
        let v: serde_json::Value = serde_json::from_str(r#"{"edit":"</script><b>\u2028"}"#).unwrap();
        let js = js_json(&v);
        assert!(!js.contains('<') && !js.contains('\u{2028}'), "{js}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&js).unwrap(), v, "still the same JSON");
    }

    #[test]
    fn font_preview_js_passes_only_well_formed_json() {
        assert_eq!(font_preview_js("null").unwrap(),
            "window.__clayFontPreview && window.__clayFontPreview(null);");
        assert_eq!(font_preview_js(r#""commit""#).unwrap(),
            r#"window.__clayFontPreview && window.__clayFontPreview("commit");"#);
        let js = font_preview_js(r#"{"name":"</script><b> ","desktop":18}"#).unwrap();
        assert!(!js.contains('<') && !js.contains('\u{2028}'), "{js}");
        assert!(js.contains(r#""desktop":18"#));
        // Not JSON (e.g. an attempt to smuggle a statement): nothing is evaluated.
        assert!(font_preview_js("null); alert(1); (null").is_none());
        assert!(font_preview_js("").is_none());
    }
}
