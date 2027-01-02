//! Platform-specific and system-level functions extracted from main.rs
//! Includes: crash recovery, hot reload, TLS proxy, update checker, FD handling.
#![allow(unused_imports, unused_variables)]

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
#[cfg(any(unix, windows))]
use std::sync::Arc;

#[cfg(all(unix, not(target_os = "android")))]
use std::os::unix::io::RawFd;
#[cfg(not(target_os = "android"))]
use std::path::Path;

use tokio::net::TcpStream;
#[allow(unused_imports)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crossterm::{execute, terminal::{disable_raw_mode, LeaveAlternateScreen}};

use crate::{
    App, VERSION,
    debug_log, is_debug_enabled, persistence,
};

#[cfg(not(target_os = "android"))]
use crate::UpdateSuccess;

// Trust-on-first-use (TOFU) certificate verification. MUD servers (and Clay's own
// remote-console/WebView-proxy endpoints) very often present self-signed certs, so
// Clay does not validate against a CA trust root. Instead it pins the SHA-256
// fingerprint of the end-entity certificate on first connect (silently) and
// requires an exact match on every later connect to the same host:port, blocking
// the connection and surfacing old-vs-new fingerprints to the UI on a mismatch.
//
// This replaces the previous `NoCertificateVerification`, which accepted *any*
// certificate on *every* connect and also used `assertion()` for the handshake
// signature checks (i.e. it never verified the server actually held the private
// key matching the certificate it presented). That combination means an
// on-path attacker could simply replay whatever certificate they wanted —
// signature checks are what prove possession of the private key.
pub mod danger {
    use sha2::{Digest, Sha256};
    use std::sync::{Mutex, OnceLock};

    /// Details of a TLS certificate pin mismatch for `host`, stashed so the
    /// connection-failure handling path (console TUI / web / WebView) can read it
    /// and offer an explicit "Trust new certificate" action.
    #[derive(Debug, Clone)]
    pub struct CertMismatch {
        pub host: String,
        pub old_fingerprint: String,
        pub new_fingerprint: String,
    }

    /// One slot per Clay in the process, keyed by `instance::label()`: the verifier runs
    /// on the connect task, which on an instance's own runtime is the instance's thread,
    /// so a clay_multi user's mismatch is never read by another user's App.
    static CERT_MISMATCH: OnceLock<Mutex<std::collections::HashMap<String, CertMismatch>>> = OnceLock::new();

    fn cert_mismatch_slots() -> &'static Mutex<std::collections::HashMap<String, CertMismatch>> {
        CERT_MISMATCH.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
    }

    /// Record a pin mismatch for a later UI read (called by the `TofuVerifier` below).
    pub fn record_cert_mismatch(host: String, old_fingerprint: String, new_fingerprint: String) {
        if let Ok(mut slots) = cert_mismatch_slots().lock() {
            slots.insert(crate::instance::label(), CertMismatch { host, old_fingerprint, new_fingerprint });
        }
    }

    /// Take (and clear) the most recently recorded cert mismatch of this Clay, if any.
    /// Connection-failure handlers call this after a TLS connect fails to learn
    /// whether it was a pin mismatch (vs. an ordinary network error) and, if so,
    /// what the old/new fingerprints were.
    pub fn take_cert_mismatch() -> Option<CertMismatch> {
        cert_mismatch_slots().lock().ok().and_then(|mut g| g.remove(&crate::instance::label()))
    }

    pub fn sha256_hex(data: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(data);
        hasher.finalize().iter().map(|b| format!("{:02x}", b)).collect()
    }

    /// Check a freshly-hashed end-entity certificate fingerprint against the pin
    /// store for `host_port`. Returns `Ok(())` if this is a first connect (and
    /// pins silently) or the fingerprint matches; returns `Err` (and records a
    /// `CertMismatch`) if it differs from the pinned value.
    ///
    /// Called by the `TofuVerifier` below during every handshake.
    pub fn check_pin(host_port: &str, fingerprint: &str) -> Result<(), String> {
        match crate::persistence::get_pin(host_port) {
            None => {
                crate::persistence::add_pin(host_port, fingerprint);
                Ok(())
            }
            Some(pinned) if pinned == fingerprint => Ok(()),
            Some(pinned) => {
                record_cert_mismatch(host_port.to_string(), pinned.clone(), fingerprint.to_string());
                Err(format!(
                    "certificate for {} does not match the pinned fingerprint (was {}, now {})",
                    host_port, pinned, fingerprint
                ))
            }
        }
    }
}

// The TOFU verifier rustls calls during the handshake; the pin logic itself (above)
// is backend-neutral.
pub mod danger_rustls {
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::crypto::CryptoProvider;
    use rustls::{DigitallySignedStruct, Error, SignatureScheme};
    use std::sync::{Arc, OnceLock};
    use super::danger::{check_pin, sha256_hex};

    /// The default rustls crypto provider (ring), cached — used to perform *real*
    /// handshake signature verification (see `TofuVerifier` below) rather than
    /// rustls's `default_provider()` allocating a fresh one on every handshake.
    pub(super) fn crypto_provider() -> &'static Arc<CryptoProvider> {
        static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
        // Deprecated since rustls 0.23.48 only for lacking post-quantum key exchange, which
        // is aws-lc's, and that doesn't cross-compile to Android and armv7 (Cargo.toml).
        #[allow(deprecated)]
        PROVIDER.get_or_init(|| Arc::new(rustls::crypto::ring::default_provider()))
    }

    /// The TLS settings of a connection Clay makes to `host_port`: ring, TLS 1.2 and 1.3,
    /// the certificate pinned (`TofuVerifier`). Every outgoing TLS connection uses it.
    pub fn client_config(host_port: String) -> rustls::ClientConfig {
        rustls::ClientConfig::builder_with_provider(crypto_provider().clone())
            .with_safe_default_protocol_versions()
            .expect("ring has TLS 1.2 and 1.3")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(TofuVerifier::new(host_port)))
            .with_no_client_auth()
    }

    /// The certificate a client saw on its way to log in to a Clay, and whether it was
    /// already pinned. One never seen before is pinned by `trust`, once the server has
    /// proved itself (src/login2.rs), not by the handshake: a second try after a refused
    /// login would otherwise find it known.
    #[derive(Clone, Debug, PartialEq)]
    pub struct LoginCert {
        pub host_port: String,
        pub fingerprint: String,
        pub known: bool,
    }

    impl LoginCert {
        pub fn trust(&self) {
            if !self.known && crate::persistence::get_pin(&self.host_port).is_none() {
                crate::persistence::add_pin(&self.host_port, &self.fingerprint);
            }
        }
    }

    /// Where `login_config`'s handshake leaves the certificate it saw.
    pub type LoginCertSlot = Arc<std::sync::Mutex<Option<LoginCert>>>;

    /// `client_config` for a connection that logs in to another Clay: a changed certificate
    /// is refused the same way, a new one is reported instead of pinned (`LoginCert`).
    pub fn login_config(host_port: String) -> (rustls::ClientConfig, LoginCertSlot) {
        let seen = LoginCertSlot::default();
        let config = rustls::ClientConfig::builder_with_provider(crypto_provider().clone())
            .with_safe_default_protocol_versions()
            .expect("ring has TLS 1.2 and 1.3")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(TofuVerifier { host_port, login: Some(seen.clone()) }))
            .with_no_client_auth();
        (config, seen)
    }

    /// The fingerprint a client pins for a server with this certificate.
    pub fn fingerprint(cert: &CertificateDer<'_>) -> String {
        sha256_hex(cert.as_ref())
    }

    /// The TLS settings of Clay's own web server.
    pub fn server_config(
        certs: Vec<CertificateDer<'static>>, key: rustls::pki_types::PrivateKeyDer<'static>,
    ) -> Result<rustls::ServerConfig, Error> {
        rustls::ServerConfig::builder_with_provider(crypto_provider().clone())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(certs, key)
    }

    /// Trust-on-first-use rustls `ServerCertVerifier`. Pins the SHA-256 fingerprint
    /// of the end-entity certificate presented for `host_port` on first connect;
    /// requires an exact match thereafter.
    #[derive(Debug)]
    pub struct TofuVerifier {
        host_port: String,
        /// A login to another Clay: the certificate is reported here, and a new one is not
        /// pinned yet (`login_config`).
        login: Option<LoginCertSlot>,
    }

    impl TofuVerifier {
        pub fn new(host_port: impl Into<String>) -> Self {
            Self { host_port: host_port.into(), login: None }
        }
    }

    impl ServerCertVerifier for TofuVerifier {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, Error> {
            let fingerprint = sha256_hex(end_entity.as_ref());
            if let Some(slot) = &self.login {
                let known = crate::persistence::get_pin(&self.host_port).is_some();
                let host_port = self.host_port.clone();
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(LoginCert { host_port, fingerprint: fingerprint.clone(), known });
                if !known {
                    return Ok(ServerCertVerified::assertion());
                }
            }
            match check_pin(&self.host_port, &fingerprint) {
                Ok(()) => Ok(ServerCertVerified::assertion()),
                Err(msg) => Err(Error::General(msg)),
            }
        }

        // CRITICAL: unlike the old NoCertificateVerification, these must perform
        // real signature verification. Certificates are sent in the clear during
        // the TLS handshake, so an attacker who has merely observed a pinned
        // certificate (e.g. from a prior legitimate connection) could replay it
        // byte-for-byte without possessing the corresponding private key. Only
        // the handshake signature (computed over the transcript with the
        // server's private key) proves the peer actually holds that key — so
        // skipping this check (as `assertion()` did) would let a replayed cert
        // sail straight through the pin comparison above.
        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            rustls::crypto::verify_tls12_signature(
                message,
                cert,
                dss,
                &crypto_provider().signature_verification_algorithms,
            )
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            rustls::crypto::verify_tls13_signature(
                message,
                cert,
                dss,
                &crypto_provider().signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            crypto_provider().signature_verification_algorithms.supported_schemes()
        }
    }
}

pub fn enable_tcp_keepalive(tcp_stream: &TcpStream) {
    use socket2::SockRef;
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(std::time::Duration::from_secs(60))
        .with_interval(std::time::Duration::from_secs(10));
    #[cfg(all(unix, not(target_os = "android")))]
    let keepalive = keepalive.with_retries(6);
    let sock_ref = SockRef::from(tcp_stream);
    let _ = sock_ref.set_tcp_keepalive(&keepalive);
}

#[cfg(not(target_os = "android"))]
pub(crate) const RELOAD_FDS_ENV: &str = "CLAY_RELOAD_FDS";
/// The web port this process's listener had, told to the reload/crash successor so its
/// bind retries only while this process lets go of that port (`http::port_released_by_predecessor`);
/// `*` when a crash had no App to ask. Removed when there was no listener: a stale value
/// from a grandparent would make a successor wait on a port another program holds.
pub(crate) const RELOAD_WEB_PORT_ENV: &str = "CLAY_RELOAD_WEB_PORT";
pub(crate) const CRASH_COUNT_ENV: &str = "CLAY_CRASH_COUNT";
#[cfg(not(target_os = "android"))]
pub(crate) const MAX_CRASH_RESTARTS: u32 = 2;

/// Set `RELOAD_WEB_PORT_ENV` for the successor from this process's listener, or clear it.
#[cfg(not(target_os = "android"))]
pub(crate) fn pass_web_port_to_successor(port: Option<u16>) {
    match port {
        Some(p) => std::env::set_var(RELOAD_WEB_PORT_ENV, p.to_string()),
        None => std::env::remove_var(RELOAD_WEB_PORT_ENV),
    }
}
// Sentinel env var for the desktop-Linux GUI hardware->software rendering fallback
// (see gui_software_fallback_restart()): set right before the one-shot relaunch, it
// both tells the relaunched process to force software rendering (webview_gui.rs)
// and tells sigabrt_handler the fallback was already tried, so a second abort falls
// through to the normal crash report instead of looping.
#[cfg(target_os = "linux")]
pub(crate) const GUI_SOFTWARE_FALLBACK_ENV: &str = "CLAY_GUI_SOFTWARE_FALLBACK";

// Static pointer to App for crash recovery - set when app is running
pub(crate) static APP_PTR: AtomicPtr<App> = AtomicPtr::new(std::ptr::null_mut());
// Track current crash count to avoid re-reading env var
pub(crate) static CRASH_COUNT: AtomicU32 = AtomicU32::new(0);
// Whether a GUI (not console/TUI) was requested this run. Signal handlers are plain
// extern "C" fn(c_int) with no captured state, so this is how sigabrt_handler learns
// whether a software-render relaunch applies at all (it never does for a TUI abort).
// Only meaningful on desktop Linux (see maybe_gui_software_fallback/webview_gui.rs).
#[cfg(target_os = "linux")]
pub(crate) static IS_GUI_MODE: AtomicBool = AtomicBool::new(false);

/// Console or GUI: what a restart keeps, and what `/reload --console|--gui` switches to.
/// Which GUI is the command line's business: `--gui` is the native one when it is built in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiKind {
    Console,
    Gui,
}

impl UiKind {
    /// The command-line flag that starts it.
    #[cfg(any(not(target_os = "android"), feature = "webview-gui"))]
    pub(crate) fn flag(self) -> &'static str {
        match self {
            UiKind::Console => "--console",
            UiKind::Gui => "--gui",
        }
    }

    /// The kind a command-line flag starts (`--web-gui` is a GUI).
    pub(crate) fn of_flag(flag: &str) -> UiKind {
        if flag == "--console" { UiKind::Console } else { UiKind::Gui }
    }

    /// Its name in a sentence.
    pub(crate) fn name(self) -> &'static str {
        match self {
            UiKind::Console => "the console",
            UiKind::Gui => "the GUI",
        }
    }
}

// The interface this Clay runs (`--console`, `--gui` or `--web-gui`) when it is the main Clay,
// the one holding the worlds - however it was chosen: named, by default, or by a restart's
// fallback. A restart reuses the command line and names this in it, so the successor stays as
// it is; a command line naming none would choose again, and a console reloaded at a desktop
// came back as the GUI. Unset in a Clay attached to another.
static RUNNING_UI: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Record the interface this main Clay runs (see `RUNNING_UI`).
pub(crate) fn note_running_ui(flag: &'static str) {
    let _ = RUNNING_UI.set(flag);
}

/// Windows: set for a console started in a console window of its own (a GUI's reload into the
/// console), whose standard handles were given as none - `take_new_console` takes up the
/// window's instead.
#[cfg(windows)]
pub(crate) const NEW_CONSOLE_ENV: &str = "CLAY_NEW_CONSOLE";

/// Windows: start a console Clay from a GUI (a reload or `/reload --console`). The GUI let its
/// console go at startup, so its standard handles are stale: the console gets a window of its
/// own and none, and takes up the window's (`take_new_console`). Returns its pid.
#[cfg(windows)]
pub(crate) fn spawn_console_from_gui(exe: &std::path::Path, args: &[String]) -> io::Result<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .env(NEW_CONSOLE_ENV, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NEW_CONSOLE);
    let _handed = crate::ssh::hand_to_successor(&mut cmd, args);
    let child = cmd.spawn()?;
    debug_log(true, &format!("RELAUNCH: started pid {} in a console of its own", child.id()));
    Ok(child.id())
}

/// Windows: a console started by a GUI's reload (`NEW_CONSOLE_ENV`) makes its window's input
/// and screen its standard handles; until then its writes went nowhere.
#[cfg(windows)]
pub(crate) fn take_new_console() {
    if std::env::var_os(NEW_CONSOLE_ENV).is_none() {
        return;
    }
    std::env::remove_var(NEW_CONSOLE_ENV);
    extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const std::ffi::c_void,
            disposition: u32, flags: u32, template: isize) -> isize;
        fn SetStdHandle(which: u32, handle: isize) -> i32;
    }
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: isize = -1;
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    let open = |name: &str| {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe {
            CreateFileW(wide.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(), OPEN_EXISTING, 0, 0)
        };
        (handle != INVALID_HANDLE_VALUE).then_some(handle)
    };
    if let Some(input) = open("CONIN$") {
        unsafe { SetStdHandle(STD_INPUT_HANDLE, input) };
    }
    if let Some(output) = open("CONOUT$") {
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, output);
            SetStdHandle(STD_ERROR_HANDLE, output);
        }
    }
}

/// The interface this main Clay runs, `None` in an attached one.
pub(crate) fn running_ui() -> Option<UiKind> {
    RUNNING_UI.get().map(|flag| UiKind::of_flag(flag))
}

/// `args` for the Clay that takes this one's place: the interface named in them is the one
/// `switch` asks for (`/reload --console|--gui`), else the one this Clay runs. An attached
/// Clay's `--console=host` and the like are left as they are.
#[cfg(not(target_os = "android"))]
pub(crate) fn restart_args(args: Vec<String>, switch: Option<UiKind>) -> Vec<String> {
    with_ui(args, successor_ui(RUNNING_UI.get().copied(), switch))
}

/// The interface the Clay that takes this one's place runs (see `restart_args`), `None` when
/// this Clay is attached to another or is a server without one (`-D`). Only Windows asks
/// (its successor is started by what it will be, `take_new_console`).
#[cfg(windows)]
pub(crate) fn successor_kind(switch: Option<UiKind>) -> Option<UiKind> {
    successor_ui(RUNNING_UI.get().copied(), switch).map(UiKind::of_flag)
}

/// The flag the successor runs with: the switch's, unless this Clay already runs that kind
/// (`/reload --gui` in the WebView GUI stays the WebView GUI).
#[cfg(not(target_os = "android"))]
fn successor_ui(running: Option<&'static str>, switch: Option<UiKind>) -> Option<&'static str> {
    match switch {
        Some(kind) if running.map(UiKind::of_flag) != Some(kind) => Some(kind.flag()),
        _ => running,
    }
}

#[cfg(not(target_os = "android"))]
fn with_ui(args: Vec<String>, flag: Option<&str>) -> Vec<String> {
    let Some(flag) = flag else { return args };
    let mut args: Vec<String> = args.into_iter()
        .filter(|a| !matches!(a.as_str(), "--console" | "--gui" | "--web-gui"))
        .collect();
    args.push(flag.to_string());
    args
}

/// The interface a restart comes back in: the one it was in when that can work here, else the
/// other when that can, else the one it was in (which then fails as it would have).
pub(crate) fn restart_ui(wanted: UiKind, gui_works: bool, console_works: bool) -> UiKind {
    match wanted {
        UiKind::Gui if !gui_works && console_works => UiKind::Console,
        UiKind::Console if !console_works && gui_works => UiKind::Gui,
        _ => wanted,
    }
}

/// `/reload`'s options, for every interface that reads them itself: the interface asked for
/// (`--console`, `--gui`; the last one wins) and the first word it doesn't know.
pub(crate) fn reload_options<'a>(args: impl IntoIterator<Item = &'a str>) -> (Option<UiKind>, Option<String>) {
    let (mut ui, mut bad) = (None, None);
    for arg in args {
        match arg {
            "--console" => ui = Some(UiKind::Console),
            "--gui" => ui = Some(UiKind::Gui),
            other => bad = bad.or_else(|| Some(other.to_string())),
        }
    }
    (ui, bad)
}

/// An attached Clay's command line with its interface switched to `kind` (`/reload
/// --console|--gui` in a GUI or console attached to another Clay): `--console=host` becomes
/// `--gui=host` or the other way round, and a bare flag (`--gui --local`, attached through
/// this machine's pipe) the other bare flag; the address, `--ssh`, `--local` and the rest
/// stay as they are.
#[cfg(any(not(target_os = "android"), feature = "webview-gui"))]
pub(crate) fn attached_switch_args(args: Vec<String>, kind: UiKind) -> Vec<String> {
    args.into_iter().map(|arg| {
        for flag in ["--console", "--gui", "--web-gui"] {
            if UiKind::of_flag(flag) == kind {
                continue;
            }
            if arg == flag {
                return kind.flag().to_string();
            }
            if let Some(addr) = arg.strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')) {
                return format!("{}={addr}", kind.flag());
            }
        }
        arg
    }).collect()
}

// Set when a restart couldn't come back in the interface it was in (`restart_ui`): what the
// reload message adds.
static RESTART_NOTE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// A restart came back in `chosen` because the other couldn't run here.
pub(crate) fn note_restart_fallback(chosen: UiKind) {
    let _ = RESTART_NOTE.set(match chosen {
        UiKind::Console => "The GUI can't open here (no display or desktop), so Clay came back in the console.",
        UiKind::Gui => "There's no terminal here for the console, so Clay came back in the GUI.",
    });
}

/// A restart named the WebView GUI and this build has only the native one
/// (`web_gui_to_native`): said after "Reload successful", like the note above.
pub(crate) fn note_restart_without_web_gui() {
    let _ = RESTART_NOTE.set("This build has no WebView GUI (it is built on Termux only), so Clay came back in the native GUI.");
}

/// What `note_restart_fallback` or `note_restart_without_web_gui` recorded, if anything.
pub(crate) fn restart_fallback_note() -> Option<&'static str> {
    RESTART_NOTE.get().copied()
}

/// Whether this build has a GUI at all.
pub(crate) const GUI_BUILT: bool = cfg!(any(feature = "native-gui", feature = "webview-gui"));

/// What a build with the native GUI and without the WebView one says when started with
/// `--web-gui`, before it opens the native GUI in its place (main.rs).
pub(crate) const WEB_GUI_NOT_BUILT: &str =
    "--web-gui: the WebView GUI is not in this build (it is built on Termux only); opening the GUI (--gui) in its place.";

/// `--web-gui[=host]` becomes `--gui[=host]`: what main.rs does with the two arguments in a
/// build that has the native GUI and not the WebView one (every desktop build, user ruling
/// 2026-11-16), so a launcher from before that, and the restart of a Clay that was in the
/// WebView GUI when it updated, still get a window. Whether it did. Both named together is
/// left as it is, for the caller to refuse.
pub(crate) fn web_gui_to_native(gui: &mut Option<Option<String>>, web_gui: &mut Option<Option<String>>) -> bool {
    if gui.is_some() {
        return false;
    }
    match web_gui.take() {
        Some(target) => {
            *gui = Some(target);
            true
        }
        None => false,
    }
}

/// A window can be shown here: on Linux and Termux the display server answers - a display
/// forwarded over SSH counts, as `--gui` would use it - and on Windows and macOS this isn't a
/// session reached over SSH, which has no desktop at all.
pub(crate) fn display_can_open() -> bool {
    display_reachable(|name: &str| std::env::var_os(name).filter(|v| !v.is_empty()))
}

/// The console can run here: this process has a terminal, and is in its foreground (a GUI
/// started from a desktop has none, and one started with `&` would be stopped the moment the
/// console took the terminal over).
#[cfg(unix)]
pub(crate) fn console_can_run() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
        && unsafe { libc::tcgetpgrp(0) == libc::getpgrp() }
}

/// Windows: always - a GUI's console successor is started in a console window of its own.
#[cfg(windows)]
pub(crate) fn console_can_run() -> bool {
    true
}

/// Why `/reload --console|--gui` can't take this Clay to `kind`, or `None`. Asked before
/// anything is saved or sent: a successor that can't start would lose every connection. A
/// GUI needs no port: its window reaches its Clay in-process (`sshpipe::open_in_process`).
pub(crate) fn ui_switch_problem(kind: UiKind) -> Option<String> {
    let why = match kind {
        UiKind::Gui if !GUI_BUILT => "this build of Clay has no GUI".to_string(),
        UiKind::Gui if !display_can_open() => if cfg!(any(target_os = "linux", target_os = "android")) {
            "no display answers here (DISPLAY or WAYLAND_DISPLAY)".to_string()
        } else {
            "a session reached over SSH has no desktop to open it on".to_string()
        },
        UiKind::Gui => return None,
        UiKind::Console if !console_can_run() => "this GUI has no terminal to run the console in (it wasn't started from one, in the foreground)".to_string(),
        UiKind::Console => return None,
    };
    Some(format!("Can't reload into {}: {why}.", kind.name()))
}

/// Whether a start that names no interface opens the GUI (when the build has one): a window
/// can be shown here, and the user isn't at a terminal reached over SSH - a window would
/// open on the far machine's screen, or crawl through X forwarding. On Linux and Termux the
/// display server is asked whether it's listening (a connect and no more: a millisecond or
/// two), since a DISPLAY outlives its X server inside tmux and GPUI ends the program when
/// it can't connect. Never asked when `--gui`, `--web-gui` or `--console` was given.
pub(crate) fn gui_can_open() -> bool {
    static ANSWER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ANSWER.get_or_init(|| {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        !over_ssh(var) && display_reachable(var)
    })
}

/// sshd sets these (OpenSSH everywhere, Windows' included); a desktop session never does.
fn over_ssh(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"].into_iter().any(|name| var(name).is_some())
}

/// Windows and macOS: a session started without SSH has the desktop, and one reached over
/// SSH has none to show a window on (Windows runs it in a service session, where the GUI
/// can't open its window; macOS keeps it from the window server).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn display_reachable(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    !over_ssh(var)
}

/// The display server the GUI would use is listening. As GPUI chooses (and doesn't fall
/// back): Wayland when WAYLAND_DISPLAY names one, else X11 when DISPLAY does.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn display_reachable(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    use std::os::unix::net::UnixStream;
    if let Some(wayland) = var("WAYLAND_DISPLAY") {
        return wayland_socket(&wayland, var("XDG_RUNTIME_DIR").as_deref())
            .is_some_and(|path| UnixStream::connect(path).is_ok());
    }
    let Some(display) = var("DISPLAY") else { return false };
    x11_addresses(&display.to_string_lossy()).iter().any(|address| match address {
        X11Address::Socket(number) => x11_socket_paths(*number, &var).iter().any(|path| {
            x11_abstract_connect(path) || UnixStream::connect(path).is_ok()
        }),
        X11Address::Path(path) => UnixStream::connect(path).is_ok(),
        X11Address::Tcp(host, port) => {
            use std::net::ToSocketAddrs;
            (host.as_str(), *port).to_socket_addrs().map(|mut addrs| addrs.any(|addr| {
                std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(250)).is_ok()
            })).unwrap_or(false)
        }
    })
}

/// WAYLAND_DISPLAY is a socket name in XDG_RUNTIME_DIR, or a path.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn wayland_socket(display: &std::ffi::OsStr, runtime_dir: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let display = PathBuf::from(display);
    if display.is_absolute() {
        return Some(display);
    }
    runtime_dir.map(|dir| PathBuf::from(dir).join(display))
}

/// Where an X11 client connects for a DISPLAY, in x11rb's order (GPUI's X11 client).
#[cfg(any(target_os = "linux", target_os = "android"))]
#[derive(Debug, PartialEq)]
enum X11Address {
    /// Display N's socket, /tmp/.X11-unix/XN.
    Socket(u16),
    /// A DISPLAY that is a socket's path.
    Path(PathBuf),
    Tcp(String, u16),
}

/// DISPLAY is `[protocol/][host]:number[.screen]`, or a socket's path (`unix:` before it
/// optional).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn x11_addresses(display: &str) -> Vec<X11Address> {
    let path = display.strip_prefix("unix:").unwrap_or(display);
    if path.starts_with('/') {
        let path = PathBuf::from(path);
        // A path with the screen after it: `/path/to/socket.0`.
        let unscreened = path.to_str().and_then(|p| p.rsplit_once('.')).map(|(p, _)| PathBuf::from(p));
        return std::iter::once(path).chain(unscreened).map(X11Address::Path).collect();
    }
    let (protocol, rest) = match display.rsplit_once('/') {
        Some((protocol, rest)) => (Some(protocol), rest),
        None => (None, display),
    };
    let Some((host, number)) = rest.rsplit_once(':') else { return Vec::new() };
    let Some(number) = number.split('.').next().and_then(|n| n.parse::<u16>().ok()) else { return Vec::new() };
    let port = 6000u16.saturating_add(number);
    let mut addresses = Vec::new();
    if protocol != Some("unix") && !host.is_empty() && host != "unix" {
        addresses.push(X11Address::Tcp(host.to_string(), port));
    } else {
        if protocol.is_none() || protocol == Some("unix") {
            addresses.push(X11Address::Socket(number));
        }
        if protocol.is_none() && host.is_empty() {
            addresses.push(X11Address::Tcp("localhost".to_string(), port));
        }
    }
    addresses
}

/// Display N's socket: /tmp/.X11-unix/XN, and on Termux in its own tmp too (termux-x11's).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn x11_socket_paths(number: u16, var: &impl Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let name = format!(".X11-unix/X{number}");
    let mut paths = vec![PathBuf::from("/tmp").join(&name)];
    if cfg!(target_os = "android") {
        if let Some(prefix) = var("PREFIX") {
            paths.push(PathBuf::from(prefix).join("tmp").join(&name));
        }
        if let Some(tmp) = var("TMPDIR") {
            paths.push(PathBuf::from(tmp).join(&name));
        }
    }
    paths
}

/// The same name in the abstract namespace, where X servers on Linux listen too (and a
/// sandbox may see only that one).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn x11_abstract_connect(path: &std::path::Path) -> bool {
    #[cfg(target_os = "android")]
    use std::os::android::net::SocketAddrExt;
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStrExt;
    std::os::unix::net::SocketAddr::from_abstract_name(path.as_os_str().as_bytes())
        .and_then(|addr| std::os::unix::net::UnixStream::connect_addr(&addr))
        .is_ok()
}

/// Get the current crash count from environment variable
pub(crate) fn get_crash_count() -> u32 {
    std::env::var(CRASH_COUNT_ENV)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// The successor of a reload starts from this process's crash counter, which may have been
/// reset since the environment was read (crashlog::session's ten quiet minutes).
#[cfg(not(target_os = "android"))]
pub(crate) fn sync_crash_count_env() {
    match CRASH_COUNT.load(Ordering::SeqCst) {
        0 => std::env::remove_var(CRASH_COUNT_ENV),
        n => std::env::set_var(CRASH_COUNT_ENV, n.to_string()),
    }
}

/// When the first Clay of this run of reloads and crash restarts started, and how many of
/// those there have been since: for `/info`. A restart execs a new process, so a
/// process's own start time says only "since the last reload".
const STARTED_AT_ENV: &str = "CLAY_STARTED_AT";
const RESTARTS_ENV: &str = "CLAY_RESTARTS";
static FIRST_STARTED: AtomicU64 = AtomicU64::new(0);
static RESTARTS: AtomicU32 = AtomicU32::new(0);

/// Read the run's start and restart count at start-up (`crashlog::install`). Only a
/// `--reload`/`--crash` successor believes the environment - a `clay` started from a
/// shell inside Clay inherits it too - and the variables are removed either way.
pub(crate) fn note_process_start() {
    let restarted = std::env::args().skip(1).any(|a| a == "--reload" || a == "--crash");
    let env_u64 = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (started, restarts) = match (restarted, env_u64(STARTED_AT_ENV)) {
        (true, Some(at)) if at <= now => (at, env_u64(RESTARTS_ENV).unwrap_or(0) as u32),
        _ => (now, 0),
    };
    FIRST_STARTED.store(started, Ordering::Relaxed);
    RESTARTS.store(restarts, Ordering::Relaxed);
    std::env::remove_var(STARTED_AT_ENV);
    std::env::remove_var(RESTARTS_ENV);
}

/// Before a reload or crash restart: the successor carries this run's start on.
#[cfg_attr(target_os = "android", allow(dead_code))] // no reload or crash restart there
pub(crate) fn pass_start_to_successor() {
    std::env::set_var(STARTED_AT_ENV, FIRST_STARTED.load(Ordering::Relaxed).to_string());
    std::env::set_var(RESTARTS_ENV, (RESTARTS.load(Ordering::Relaxed) + 1).to_string());
}

/// (Unix seconds the run started, reloads and crash restarts since), for `/info`.
pub(crate) fn run_started() -> (u64, u32) {
    (FIRST_STARTED.load(Ordering::Relaxed), RESTARTS.load(Ordering::Relaxed))
}

/// This process's own resources, for `/info`. A figure the platform doesn't give is `None`.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProcessStats {
    pub pid: u32,
    /// Bytes in RAM now (resident set; the working set on Windows).
    pub resident: Option<u64>,
    /// The most it has been.
    pub peak_resident: Option<u64>,
    /// Address space reserved (Unix), or private bytes committed (Windows).
    pub virtual_size: Option<u64>,
    pub threads: Option<u64>,
    /// Open file descriptors (Unix) or handles (Windows).
    pub open_files: Option<u64>,
    /// CPU time used, user plus system.
    pub cpu_secs: Option<f64>,
}

pub fn process_stats() -> ProcessStats {
    let mut stats = ProcessStats { pid: std::process::id(), ..ProcessStats::default() };
    process_stats_fill(&mut stats);
    stats
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn process_stats_fill(stats: &mut ProcessStats) {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        let number = |line: &str| line.split_whitespace().nth(1).and_then(|v| v.parse::<u64>().ok());
        for line in status.lines() {
            if line.starts_with("VmRSS:") {
                stats.resident = number(line).map(|kb| kb * 1024);
            } else if line.starts_with("VmHWM:") {
                stats.peak_resident = number(line).map(|kb| kb * 1024);
            } else if line.starts_with("VmSize:") {
                stats.virtual_size = number(line).map(|kb| kb * 1024);
            } else if line.starts_with("Threads:") {
                stats.threads = number(line);
            }
        }
    }
    // Less the one the listing itself holds open.
    stats.open_files = std::fs::read_dir("/proc/self/fd").ok().map(|d| (d.count() as u64).saturating_sub(1));
    stats.cpu_secs = Some(crate::tf::expressions::process_cpu_time_secs()).filter(|s| *s >= 0.0);
}

#[cfg(target_os = "macos")]
fn process_stats_fill(stats: &mut ProcessStats) {
    unsafe {
        let pid = libc::getpid();
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        if libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, &mut info as *mut _ as *mut libc::c_void, size) == size {
            stats.resident = Some(info.pti_resident_size);
            stats.virtual_size = Some(info.pti_virtual_size);
            stats.threads = Some(info.pti_threadnum.max(0) as u64);
        }
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            // Bytes on macOS (kilobytes on Linux).
            stats.peak_resident = Some(usage.ru_maxrss.max(0) as u64);
        }
        // With no buffer, the size the list of open descriptors needs.
        let bytes = libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0);
        if bytes > 0 {
            stats.open_files = Some(bytes as u64 / std::mem::size_of::<libc::proc_fdinfo>() as u64);
        }
    }
    stats.cpu_secs = Some(crate::tf::expressions::process_cpu_time_secs()).filter(|s| *s >= 0.0);
}

#[cfg(windows)]
fn process_stats_fill(stats: &mut ProcessStats) {
    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut MemoryCounters, cb: u32) -> i32;
        fn GetProcessHandleCount(process: isize, count: *mut u32) -> i32;
        fn GetProcessTimes(process: isize, creation: *mut FileTime, exit: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }
    unsafe {
        let process = GetCurrentProcess();
        let mut counters = MemoryCounters { cb: std::mem::size_of::<MemoryCounters>() as u32, ..MemoryCounters::default() };
        if K32GetProcessMemoryInfo(process, &mut counters, counters.cb) != 0 {
            stats.resident = Some(counters.working_set as u64);
            stats.peak_resident = Some(counters.peak_working_set as u64);
            stats.virtual_size = Some(counters.pagefile as u64);
        }
        let mut handles = 0u32;
        if GetProcessHandleCount(process, &mut handles) != 0 {
            stats.open_files = Some(handles as u64);
        }
        let (mut created, mut exited) = (FileTime::default(), FileTime::default());
        let (mut kernel, mut user) = (FileTime::default(), FileTime::default());
        if GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0 {
            // 100 ns units.
            let secs = |t: &FileTime| (((t.high as u64) << 32) | t.low as u64) as f64 / 10_000_000.0;
            stats.cpu_secs = Some(secs(&kernel) + secs(&user));
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", windows)))]
fn process_stats_fill(stats: &mut ProcessStats) {
    stats.cpu_secs = Some(crate::tf::expressions::process_cpu_time_secs()).filter(|s| *s >= 0.0);
}

/// Clear the crash count (called after successful operation)
pub(crate) fn clear_crash_count() {
    std::env::remove_var(CRASH_COUNT_ENV);
    CRASH_COUNT.store(0, Ordering::SeqCst);
}

/// Set the global app pointer for crash recovery
pub(crate) fn set_app_ptr(app: *mut App) {
    APP_PTR.store(app, Ordering::SeqCst);
}

/// Get the global app pointer
#[cfg(not(target_os = "android"))]
pub(crate) fn get_app_ptr() -> *mut App {
    APP_PTR.load(Ordering::SeqCst)
}

/// Attempt to restart after a crash (Unix version - uses exec)
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn crash_restart() {
    // The counter crashlog::install read from the environment at the start (it starts again
    // after ten minutes without a crash, crashlog::session).
    let crash_count = CRASH_COUNT.load(Ordering::SeqCst);
    if crash_count >= MAX_CRASH_RESTARTS {
        // Already crashed too many times, don't restart
        eprintln!("Maximum crash restarts ({}) reached, not restarting.", MAX_CRASH_RESTARTS);
        return;
    }

    // Try to save state from the app pointer
    let app_ptr = get_app_ptr();
    if !app_ptr.is_null() {
        // SAFETY: We set this pointer in run_app and it remains valid until run_app returns
        let app = unsafe { &*app_ptr };

        // Try to save state
        if let Err(e) = persistence::save_reload_state(app) {
            eprintln!("Failed to save state during crash: {}", e);
        }

        // Clear CLOEXEC on socket fds so they survive exec
        for world in &app.worlds {
            if let Some(fd) = world.socket_fd {
                let _ = clear_cloexec(fd);
            }
        }

        // Pass fd list via environment
        let fds_str: String = app.worlds
            .iter()
            .filter_map(|w| w.socket_fd)
            .map(|fd| fd.to_string())
            .collect::<Vec<_>>()
            .join(",");
        std::env::set_var(RELOAD_FDS_ENV, &fds_str);
        pass_web_port_to_successor(app.web_listener_port());
    } else {
        // No App to ask (a headless crash saves nothing): unknown, so the successor retries.
        std::env::set_var(RELOAD_WEB_PORT_ENV, "*");
    }

    // Increment crash count in env
    let new_count = crash_count + 1;
    std::env::set_var(CRASH_COUNT_ENV, new_count.to_string());
    pass_start_to_successor();
    // The restarted Clay says why it restarted (crashlog::restart_notice).
    if let Some(reason) = crate::crashlog::last_crash() {
        std::env::set_var(crate::crashlog::CRASH_REASON_ENV, reason);
    }
    // Tell new process which reload file to load (PID-specific)
    std::env::set_var("CLAY_RELOAD_PID", std::process::id().to_string());

    // Try to exec the binary
    if let Ok((exe, _)) = get_executable_path() {
        use std::os::unix::process::CommandExt;
        // Without TinyFugue's startup options: the restarted process must not load the
        // rc or connect again (tfstartup::clay_args_only).
        // An attach a start with no host resolved to (the pipe, the default server) comes
        // back attached the same way (clientconf::launch_args), never as a Clay of its own.
        let mut args: Vec<String> = restart_args(crate::tfstartup::clay_args_only(crate::clientconf::launch_args()
            .into_iter()
            .filter(|a| a != "--reload" && a != "--crash")
            .collect()), None);
        args.push("--crash".to_string());

        // This replaces the current process if successful
        crate::crashlog::replacing("crash restart");
        give_back_stderr();
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(&args);
        // An SSH password typed in this run goes with it (src/ssh.rs).
        let _handed = crate::ssh::hand_to_successor(&mut cmd, &args);
        let _ = cmd.exec();
    }
}

/// One-shot relaunch used when the desktop-Linux GUI's hardware-accelerated
/// rendering aborts (see `main.rs`'s `sigabrt_handler` and `webview_gui.rs`'s
/// `set_software_render_env_vars`). Deliberately separate from `crash_restart()`
/// and its `CRASH_COUNT_ENV`/`MAX_CRASH_RESTARTS` budget — that budget is for
/// genuine Rust-panic crash loops, a different concern from "hardware rendering
/// isn't available, try software instead." No app-state saving: an abort this
/// early happens before any `World`/socket state worth preserving exists.
#[cfg(target_os = "linux")]
pub(crate) fn gui_software_fallback_restart() {
    std::env::set_var(GUI_SOFTWARE_FALLBACK_ENV, "1");
    if let Ok((exe, _)) = get_executable_path() {
        use std::os::unix::process::CommandExt;
        let args: Vec<String> = restart_args(std::env::args().skip(1).collect(), None);
        // This replaces the current process if successful.
        let _ = std::process::Command::new(&exe).args(&args).exec();
    }
}

/// Called from `sigabrt_handler` before it falls through to the normal crash
/// report. If a GUI was requested (`IS_GUI_MODE`) and hardware rendering hasn't
/// already been tried and found broken (`GUI_SOFTWARE_FALLBACK_ENV` unset),
/// prints a short fallback notice and relaunches with software rendering
/// forced via `gui_software_fallback_restart()` — an expected, handled
/// condition, not a crash report. No-op for TUI aborts, for the
/// software-rendering relaunch itself (second abort), and on any platform
/// other than desktop Linux (Android already forces software rendering
/// unconditionally and never reaches this path; other platforms don't use
/// WebKit2GTK/GBM/EGL at all). Matches the cfg of the signal-handler block in
/// `main.rs` that's the only caller, so it's never compiled somewhere it'd be
/// dead code.
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn maybe_gui_software_fallback() {
    #[cfg(target_os = "linux")]
    {
        if IS_GUI_MODE.load(Ordering::SeqCst) && std::env::var(GUI_SOFTWARE_FALLBACK_ENV).is_err() {
            eprintln!("clay: hardware-accelerated GUI rendering failed, retrying with software rendering...");
            gui_software_fallback_restart();
        }
    }
}

/// Attempt to restart after a crash (Windows version - uses spawn + exit)
#[cfg(windows)]
pub(crate) fn crash_restart() {
    // As on Unix: the counter crashlog::install read, reset after ten quiet minutes.
    let crash_count = CRASH_COUNT.load(Ordering::SeqCst);
    if crash_count >= MAX_CRASH_RESTARTS {
        eprintln!("Maximum crash restarts ({}) reached, not restarting.", MAX_CRASH_RESTARTS);
        return;
    }

    let app_ptr = get_app_ptr();
    if !app_ptr.is_null() {
        let app = unsafe { &*app_ptr };

        if let Err(e) = persistence::save_reload_state(app) {
            eprintln!("Failed to save state during crash: {}", e);
        }

        // Make socket handles inheritable so they survive into the child process
        for world in &app.worlds {
            if let Some(handle) = world.socket_fd {
                let _ = make_inheritable(handle as u64);
            }
        }

        let fds_str: String = app.worlds
            .iter()
            .filter_map(|w| w.socket_fd)
            .map(|fd| fd.to_string())
            .collect::<Vec<_>>()
            .join(",");
        std::env::set_var(RELOAD_FDS_ENV, &fds_str);
        pass_web_port_to_successor(app.web_listener_port());
    } else {
        // No App to ask (a headless crash saves nothing): unknown, so the successor retries.
        std::env::set_var(RELOAD_WEB_PORT_ENV, "*");
    }

    let new_count = crash_count + 1;
    std::env::set_var(CRASH_COUNT_ENV, new_count.to_string());
    pass_start_to_successor();
    if let Some(reason) = crate::crashlog::last_crash() {
        std::env::set_var(crate::crashlog::CRASH_REASON_ENV, reason);
    }
    std::env::set_var("CLAY_RELOAD_PID", std::process::id().to_string());

    if let Ok((exe, _)) = get_executable_path() {
        // Without TinyFugue's startup options: the restarted process must not load the
        // rc or connect again (tfstartup::clay_args_only).
        // An attach a start with no host resolved to (the pipe, the default server) comes
        // back attached the same way (clientconf::launch_args), never as a Clay of its own.
        let mut args: Vec<String> = restart_args(crate::tfstartup::clay_args_only(crate::clientconf::launch_args()
            .into_iter()
            .filter(|a| a != "--reload" && a != "--crash")
            .collect()), None);
        args.push("--crash".to_string());

        let mut cmd = std::process::Command::new(&exe);
        cmd.args(&args);
        let _handed = crate::ssh::hand_to_successor(&mut cmd, &args);
        if cmd.spawn().is_ok() {
            crate::crashlog::exit_process(1, "crash restart");
        }
    }
}

// Hot reload helper - clear FD_CLOEXEC on Unix so fd survives exec
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn clear_cloexec(fd: RawFd) -> io::Result<()> {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags == -1 {
            return Err(io::Error::last_os_error());
        }
        let new_flags = flags & !libc::FD_CLOEXEC;
        if libc::fcntl(fd, libc::F_SETFD, new_flags) == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

// Hot reload helper - make socket handle inheritable on Windows so it survives into child process
#[cfg(windows)]
pub(crate) fn make_inheritable(socket: u64) -> io::Result<()> {
    const HANDLE_FLAG_INHERIT: u32 = 0x00000001;
    extern "system" {
        fn SetHandleInformation(hObject: isize, dwMask: u32, dwFlags: u32) -> i32;
    }
    let handle = socket as isize;
    if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Keep one of Clay's own server sockets out of every process Clay starts. On Windows a
/// socket is inheritable unless told otherwise, and tokio's are, so a /reload's successor
/// (or a /sh command) got a copy of the web server's listener: the port then stayed taken
/// by a socket nothing used, and the reloaded Clay could never bind it. Unix gets this from
/// close-on-exec; the MUD sockets a reload does hand on are marked by `make_inheritable`.
#[cfg(windows)]
pub(crate) fn not_inherited<S: std::os::windows::io::AsRawSocket>(socket: &S) {
    const HANDLE_FLAG_INHERIT: u32 = 0x00000001;
    extern "system" {
        fn SetHandleInformation(hObject: isize, dwMask: u32, dwFlags: u32) -> i32;
    }
    unsafe { SetHandleInformation(socket.as_raw_socket() as isize, HANDLE_FLAG_INHERIT, 0) };
}

#[cfg(not(windows))]
pub(crate) fn not_inherited<S>(_socket: &S) {}

/// Which program is listening on TCP `port`, as "name.exe (PID n)", when Clay can tell:
/// on Windows from `netstat -ano` and `tasklist`. Asked only after a bind failed with
/// "address in use", so a message can name what holds the port. On Windows a loopback
/// bind succeeds beside another program listening on all interfaces, so the GUIs' "is
/// the port free?" check let a Clay already running through, and the only symptom was a
/// server that never came up ("did not come up on port 9000 within 10 seconds").
pub(crate) fn port_owner(port: u16) -> Option<String> {
    #[cfg(windows)]
    {
        let netstat = run_quietly("netstat", &["-ano", "-p", "TCP"])?;
        let pid = listener_pid(&netstat, port)?;
        let filter = format!("PID eq {pid}");
        let name = run_quietly("tasklist", &["/fi", &filter, "/fo", "csv", "/nh"]).and_then(|t| tasklist_name(&t));
        Some(match name {
            Some(n) => format!("{n} (PID {pid})"),
            None => format!("PID {pid}"),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = port;
        None
    }
}

/// A Windows tool's output, read leniently: it prints in the console's code page, which
/// isn't UTF-8 (German netstat says "ABHÖREN"), and it never opens a console window.
#[cfg(windows)]
fn run_quietly(cmd: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// From `netstat -ano` output, the PID listening on `port`: a TCP row whose local address
/// ends in `:port` and whose foreign address is the unconnected `0.0.0.0:0` / `[::]:0`
/// (the state column is in the system's language, so it isn't read).
#[cfg_attr(not(windows), allow(dead_code))] // Windows' port_owner, and the tests
pub(crate) fn listener_pid(netstat: &str, port: u16) -> Option<u32> {
    let suffix = format!(":{port}");
    netstat.lines().find_map(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let (proto, local, foreign) = (cols.first()?, cols.get(1)?, cols.get(2)?);
        let unconnected = *foreign == "0.0.0.0:0" || *foreign == "[::]:0";
        if proto.eq_ignore_ascii_case("TCP") && local.ends_with(&suffix) && unconnected {
            cols.last()?.parse().ok()
        } else {
            None
        }
    })
}

/// The image name from `tasklist /fo csv /nh` output: `"clay.exe","4808",...`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn tasklist_name(csv: &str) -> Option<String> {
    let line = csv.lines().find(|l| l.starts_with('"'))?;
    let name = line.trim_start_matches('"').split('"').next()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// Check if a process with the given PID is still alive
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn is_process_alive(pid: u32) -> bool {
    // Use waitpid with WNOHANG to check without blocking
    // A return of 0 means the process is still running
    // A return of -1 with ECHILD means the process doesn't exist (not our child)
    // Use kill with signal 0 instead - this works for any process we can signal
    unsafe {
        libc::kill(pid as libc::pid_t, 0) == 0
    }
}

/// Stub for Android — TLS proxy not supported on Android
#[cfg(target_os = "android")]
pub(crate) fn is_process_alive(_pid: u32) -> bool {
    false
}

/// Windows implementation using OpenProcess + GetExitCodeProcess
#[cfg(windows)]
pub(crate) fn is_process_alive(pid: u32) -> bool {
    extern "system" {
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> isize;
        fn GetExitCodeProcess(hProcess: isize, lpExitCode: *mut u32) -> i32;
        fn CloseHandle(hObject: isize) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return false;
        }
        let mut exit_code: u32 = 0;
        let result = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        result != 0 && exit_code == STILL_ACTIVE
    }
}

/// Reap any zombie child processes to prevent defunct processes from accumulating.
/// This should be called periodically from the main event loop.
#[cfg(all(unix, not(target_os = "android")))]
pub fn reap_zombie_children() {
    // Reap only children in OUR process group (pgid 0 = the caller's group), not any
    // child (-1). A shell world's PTY child runs in its own session/group (alacritty's
    // `setsid`), and alacritty's own event loop must be the one to collect its exit
    // status - a generic `waitpid(-1)` here used to steal it, leaving that loop to spin
    // on the dead PTY (Linux EIO) forever. Clay's TLS proxies stay in our group, so they
    // are still reaped. Keep calling until no more zombies are found.
    unsafe {
        loop {
            let mut status: libc::c_int = 0;
            let result = libc::waitpid(0, &mut status, libc::WNOHANG);
            if result <= 0 {
                // No more zombies to reap (0 = no status available, -1 = error/no children)
                break;
            }
            // Successfully reaped a zombie, continue to check for more
        }
    }
}

/// What tells one TLS proxy's socket or pipe from every other's: this process, the world's
/// name (for whoever looks at the files; cut short, as a socket path has about 100 bytes)
/// and a stamp no other proxy has. It was the process and the name alone, and starting a
/// proxy removes the file at its path: a world given the name a renamed one had when it
/// connected took over that one's socket, and the renamed world was lost at the next reload.
/// The time is in it because a reload keeps the process id and starts the count again.
#[cfg(not(target_os = "android"))]
fn proxy_link_name(world_name: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let name: String = world_name
        .chars()
        .take(24)
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("clay-tls-{}-{}-{:x}-{}", std::process::id(), name, millis, n)
}

/// A socket path for a new TLS proxy, never one used before (`proxy_link_name`).
/// Uses $XDG_RUNTIME_DIR (typically /run/user/<uid> with mode 0700) for security,
/// falling back to /tmp if not available.
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn get_proxy_socket_path(world_name: &str) -> PathBuf {
    // Prefer XDG_RUNTIME_DIR for security (typically /run/user/<uid> with mode 0700)
    let base_dir = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("/tmp"));

    base_dir.join(format!("{}.sock", proxy_link_name(world_name)))
}

/// Get the config file path for a TLS proxy (derived from socket path)
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn get_proxy_config_path(socket_path: &Path) -> PathBuf {
    let mut config_path = socket_path.to_path_buf();
    config_path.set_extension("conf");
    config_path
}

/// What a TLS proxy process connects to (`--tls-proxy=<file>`; the file keeps the address out
/// of the process list): one `key=value` per line - `host`, `fallback` (the world's second
/// host, when it has one), `port`, then the `socket` (a named pipe on Windows) it serves -
/// so an IPv6 literal's colons need no care. A file from an older Clay - `host:port`, then
/// the socket - still reads (a proxy started by one during an update).
#[cfg(not(target_os = "android"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TlsProxyConfig {
    pub host: String,
    pub fallback: Option<String>,
    pub port: String,
    pub socket: PathBuf,
}

#[cfg(not(target_os = "android"))]
impl TlsProxyConfig {
    /// A config whose socket is filled in by the spawn.
    pub fn new(host: &str, fallback: Option<&str>, port: &str) -> Self {
        TlsProxyConfig { host: host.to_string(), fallback: fallback.map(str::to_string), port: port.to_string(), socket: PathBuf::new() }
    }

    pub fn to_text(&self) -> String {
        let mut text = format!("host={}\n", self.host);
        if let Some(fallback) = &self.fallback {
            text.push_str(&format!("fallback={fallback}\n"));
        }
        text.push_str(&format!("port={}\nsocket={}\n", self.port, self.socket.display()));
        text
    }

    pub fn parse(text: &str) -> Option<Self> {
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.first().is_some_and(|l| l.starts_with("host=")) {
            let value = |key: &str| lines.iter().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('='))).map(str::to_string);
            let config = TlsProxyConfig {
                host: value("host")?,
                fallback: value("fallback").filter(|f| !f.is_empty()),
                port: value("port")?,
                socket: PathBuf::from(value("socket")?),
            };
            return (!config.host.is_empty() && !config.port.is_empty()).then_some(config);
        }
        // An older Clay's file: `host:port`, then the socket.
        let (host, port) = lines.first()?.rsplit_once(':')?;
        Some(TlsProxyConfig { host: host.to_string(), fallback: None, port: port.to_string(), socket: PathBuf::from(lines.get(1)?) })
    }
}

/// Spawn a TLS proxy process for a world connection.
/// Returns (proxy_pid, socket_path) on success.
/// The proxy process handles the TLS connection to the MUD server and exposes
/// a Unix socket for the main client to connect to.
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn spawn_tls_proxy(
    world_name: &str,
    target: &TlsProxyConfig,
) -> io::Result<(u32, PathBuf)> {
    use std::process::{Command, Stdio};
    use std::io::Write;

    let socket_path = get_proxy_socket_path(world_name);
    let config_path = get_proxy_config_path(&socket_path);

    // Remove any existing socket and config files
    let _ = std::fs::remove_file(&socket_path);
    let _ = std::fs::remove_file(&config_path);

    // Write connection info to config file (keeps host:port out of process list)
    {
        let mut file = std::fs::File::create(&config_path)?;
        file.write_all(TlsProxyConfig { socket: socket_path.clone(), ..target.clone() }.to_text().as_bytes())?;
    }

    // Get the current executable path
    let exe_path = std::env::current_exe()?;

    // Spawn the proxy with just the config file path (no host:port visible in ps)
    let proxy_arg = format!("--tls-proxy={}", config_path.display());

    let child = Command::new(&exe_path)
        .arg(&proxy_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    let child_pid = child.id();

    // Wait up to 10 seconds for the socket to appear
    let start = std::time::Instant::now();
    let timeout = std::time::Duration::from_secs(10);

    while start.elapsed() < timeout {
        if socket_path.exists() {
            // Socket exists, proxy is ready
            return Ok((child_pid, socket_path));
        }

        // Check if child process died
        if !is_process_alive(child_pid) {
            return Err(io::Error::other(
                "TLS proxy process exited unexpectedly",
            ));
        }

        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Timeout - kill the child and return error
    unsafe {
        libc::kill(child_pid as libc::pid_t, libc::SIGTERM);
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "TLS proxy socket not created in time",
    ))
}

/// Async implementation of the TLS proxy main loop (runs in separate process via --tls-proxy)
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) async fn run_tls_proxy_async(config: &TlsProxyConfig) {
    let (port, socket_path) = (config.port.as_str(), &config.socket);
    use tokio::net::UnixListener;

    // Ignore SIGUSR1 - the main clay process uses this for reload, but the proxy
    // should not be affected by reload signals (it stays running across reloads)
    unsafe {
        libc::signal(libc::SIGUSR1, libc::SIG_IGN);
    }

    // Step 1: Connect to the MUD server with TLS: its every address, then the fallback host,
    // as a direct connect would (`daemon::connect_for_tls_proxy`).
    let Some((tcp_stream, connected_host)) = crate::daemon::connect_for_tls_proxy(&config.host, config.fallback.as_deref(), port).await else {
        return;
    };
    let host = connected_host.as_str();

    // Enable TCP keepalive to detect dead connections faster
    enable_tcp_keepalive(&tcp_stream);

    // Establish TLS connection
    let tls_stream = {
        use rustls::RootCertStore;
        use tokio_rustls::TlsConnector;
        use rustls::pki_types::ServerName;

        // Create a config that accepts invalid certs (common for MUD servers)
        let mut root_store = RootCertStore::empty();
        root_store.roots = webpki_roots::TLS_SERVER_ROOTS.to_vec();

        let config = danger_rustls::client_config(format!("{}:{}", host, port));

        let connector = TlsConnector::from(Arc::new(config));
        let server_name = match ServerName::try_from(host.to_string()) {
            Ok(sn) => sn,
            Err(_) => return,
        };

        match connector.connect(server_name, tcp_stream).await {
            Ok(s) => s,
            Err(_) => return,
        }
    };

    // Step 2: Create Unix socket listener with restrictive permissions
    // Set umask to 0o077 before binding so socket is created with 0o600 atomically
    // (prevents race condition where socket exists briefly with permissive mode)
    let old_umask = unsafe { libc::umask(0o077) };
    let listener = match UnixListener::bind(socket_path) {
        Ok(l) => {
            unsafe { libc::umask(old_umask) }; // Restore original umask
            l
        }
        Err(_) => {
            unsafe { libc::umask(old_umask) }; // Restore original umask
            return;
        }
    };

    // Get our UID for peer credential verification
    let our_uid = unsafe { libc::getuid() };

    // Step 3: Main loop - accept clients and relay data
    // Supports reconnection: when client disconnects, wait for new client (for hot reload)
    let (mut tls_read, mut tls_write) = tokio::io::split(tls_stream);

    loop {
        // Wait for client connection with timeout (60 seconds for reconnection)
        let client_stream = match tokio::time::timeout(
            std::time::Duration::from_secs(60),
            listener.accept()
        ).await {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(_)) => break,
            Err(_) => break,
        };

        // Verify peer credentials - only accept connections from the same user
        // This prevents other users from hijacking the connection
        let peer_uid = {
            use std::os::unix::io::AsRawFd;
            let fd = client_stream.as_raw_fd();

            #[cfg(target_os = "linux")]
            {
                let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
                let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
                let ret = unsafe {
                    libc::getsockopt(
                        fd,
                        libc::SOL_SOCKET,
                        libc::SO_PEERCRED,
                        &mut cred as *mut _ as *mut libc::c_void,
                        &mut len,
                    )
                };
                if ret == 0 { Some(cred.uid) } else { None }
            }

            #[cfg(target_os = "macos")]
            {
                let mut euid: libc::uid_t = 0;
                let mut egid: libc::gid_t = 0;
                let ret = unsafe { libc::getpeereid(fd, &mut euid, &mut egid) };
                if ret == 0 { Some(euid) } else { None }
            }

            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                None // Other Unix platforms: skip peer check
            }
        };

        // Reject connections from different users
        if peer_uid != Some(our_uid) {
            // Close connection silently and wait for next
            continue;
        }

        let (mut client_read, mut client_write) = client_stream.into_split();

        // Track why we exited the relay loop
        let mut tls_server_disconnected = false;

        // Relay data between client and TLS server
        let mut client_buf = [0u8; 8192];
        let mut tls_buf = [0u8; 8192];

        loop {
            tokio::select! {
                // Client -> TLS
                result = client_read.read(&mut client_buf) => {
                    match result {
                        Ok(0) => break, // Client disconnected, wait for new client
                        Ok(n) => {
                            if tls_write.write_all(&client_buf[..n]).await.is_err() {
                                tls_server_disconnected = true;
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                // TLS -> Client
                result = tls_read.read(&mut tls_buf) => {
                    match result {
                        Ok(0) => {
                            tls_server_disconnected = true;
                            break;
                        }
                        Ok(n) => {
                            if client_write.write_all(&tls_buf[..n]).await.is_err() {
                                break; // Client write failed, wait for new client
                            }
                        }
                        Err(_) => {
                            tls_server_disconnected = true;
                            break;
                        }
                    }
                }
            }
        }

        // If TLS server disconnected, exit the proxy
        if tls_server_disconnected {
            break;
        }
        // Otherwise, loop back to accept a new client (for hot reload)
    }

    // Clean up socket file
    let _ = std::fs::remove_file(socket_path);
}

/// Windows: generate a Named Pipe path for the TLS proxy.
/// Format: \\.\pipe\clay-tls-<pid>-<worldname>-<time>-<n>
#[cfg(windows)]
pub(crate) fn get_proxy_socket_path(world_name: &str) -> PathBuf {
    PathBuf::from(format!(r"\\.\pipe\{}", proxy_link_name(world_name)))
}

/// Windows: get config file path for a TLS proxy (stored in %TEMP%).
#[cfg(windows)]
pub(crate) fn get_proxy_config_path(pipe_path: &Path) -> PathBuf {
    let pipe_file = pipe_path
        .components()
        .next_back()
        .and_then(|c: std::path::Component| c.as_os_str().to_str())
        .unwrap_or("clay-tls-proxy");
    let temp_dir = std::env::var("TEMP")
        .or_else(|_| std::env::var("TMP"))
        .unwrap_or_else(|_| "C:\\Temp".to_string());
    PathBuf::from(format!("{}\\{}.conf", temp_dir, pipe_file))
}

/// Windows: spawn a TLS proxy process and wait for its Named Pipe to become available.
/// Returns (proxy_pid, pipe_path) on success.
#[cfg(windows)]
pub(crate) fn spawn_tls_proxy(
    world_name: &str,
    target: &TlsProxyConfig,
) -> io::Result<(u32, PathBuf)> {
    use std::process::{Command, Stdio};
    use std::io::Write;

    let pipe_path = get_proxy_socket_path(world_name);
    let config_path = get_proxy_config_path(&pipe_path);

    let _ = std::fs::remove_file(&config_path);

    {
        let mut file = std::fs::File::create(&config_path)?;
        file.write_all(TlsProxyConfig { socket: pipe_path.clone(), ..target.clone() }.to_text().as_bytes())?;
    }

    let exe_path = std::env::current_exe()?;
    let proxy_arg = format!("--tls-proxy={}", config_path.display());

    // Spawn with CREATE_BREAKAWAY_FROM_JOB so the proxy survives when the parent
    // process exits during hot reload (prevents job-object-based termination).
    // Fall back to normal spawn if the job doesn't permit breakaway.
    use std::os::windows::process::CommandExt;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x01000000;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let child = Command::new(&exe_path)
        .arg(&proxy_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_BREAKAWAY_FROM_JOB | CREATE_NO_WINDOW)
        .spawn()
        .or_else(|_| {
            Command::new(&exe_path)
                .arg(&proxy_arg)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
        })?;

    let child_pid = child.id();

    // Wait up to 10 seconds for the named pipe server to start listening.
    // Use WaitNamedPipeA which checks availability WITHOUT connecting — using
    // OpenOptions::open would consume the server's pending connection slot and
    // cause a race where the subsequent real connection attempt fails.
    extern "system" {
        fn WaitNamedPipeA(lpNamedPipeName: *const u8, nTimeOut: u32) -> i32;
    }
    const NMPWAIT_NOWAIT: u32 = 1;

    let pipe_str = pipe_path.to_str().unwrap_or("").to_string();
    let pipe_cstr = format!("{}\0", pipe_str);
    let start = std::time::Instant::now();
    let timeout = std::time::Duration::from_secs(10);

    while start.elapsed() < timeout {
        if unsafe { WaitNamedPipeA(pipe_cstr.as_ptr(), NMPWAIT_NOWAIT) } != 0 {
            return Ok((child_pid, pipe_path));
        }

        if !is_process_alive(child_pid) {
            return Err(io::Error::other("TLS proxy process exited unexpectedly"));
        }

        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Timeout — kill the proxy and report error
    extern "system" {
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> isize;
        fn TerminateProcess(hProcess: isize, uExitCode: u32) -> i32;
        fn CloseHandle(hObject: isize) -> i32;
    }
    const PROCESS_TERMINATE: u32 = 0x0001;
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, child_pid);
        if handle != 0 {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "TLS proxy named pipe not ready in time"))
}

/// Windows: async TLS proxy main loop. Connects to the MUD server with TLS,
/// then accepts Named Pipe clients (one at a time) and relays data.
/// Survives hot reload because it is a separate process.
#[cfg(windows)]
pub(crate) async fn run_tls_proxy_async(config: &TlsProxyConfig) {
    use tokio::net::windows::named_pipe::{ServerOptions, PipeMode};
    let (port, pipe_path) = (config.port.as_str(), config.socket.as_path());

    debug_log(is_debug_enabled(), &format!("TLS-PROXY: starting for {}:{} pipe={}", config.host, port, pipe_path.display()));

    // Step 1: Connect to the MUD server with TLS: its every address, then the fallback host,
    // as a direct connect would (`daemon::connect_for_tls_proxy`).
    let Some((tcp_stream, connected_host)) = crate::daemon::connect_for_tls_proxy(&config.host, config.fallback.as_deref(), port).await else {
        debug_log(is_debug_enabled(), "TLS-PROXY: TCP connect failed");
        return;
    };
    let host = connected_host.as_str();

    enable_tcp_keepalive(&tcp_stream);

    // Establish TLS connection (same backends as Unix version)
    let tls_stream = {
        use rustls::RootCertStore;
        use tokio_rustls::TlsConnector;
        use rustls::pki_types::ServerName;

        let mut root_store = RootCertStore::empty();
        root_store.roots = webpki_roots::TLS_SERVER_ROOTS.to_vec();

        let config = danger_rustls::client_config(format!("{}:{}", host, port));

        let connector = TlsConnector::from(Arc::new(config));
        let server_name = match ServerName::try_from(host.to_string()) {
            Ok(sn) => sn,
            Err(_) => return,
        };

        match connector.connect(server_name, tcp_stream).await {
            Ok(s) => s,
            Err(_) => return,
        }
    };

    debug_log(is_debug_enabled(), "TLS-PROXY: TLS handshake complete");

    let pipe_name = match pipe_path.to_str() {
        Some(s) => s.to_string(),
        None => return,
    };

    // Step 2: Named Pipe server loop — accept one client at a time, relay data
    let (mut tls_read, mut tls_write) = tokio::io::split(tls_stream);
    let mut first_instance = true;

    loop {
        // Create a new server instance for each client connection
        let server = {
            let mut opts = ServerOptions::new();
            opts.pipe_mode(PipeMode::Byte)
                .in_buffer_size(8192)
                .out_buffer_size(8192);
            if first_instance {
                opts.first_pipe_instance(true);
            }
            match opts.create(&pipe_name) {
                Ok(s) => { debug_log(is_debug_enabled(), &format!("TLS-PROXY: pipe server instance created (first={})", first_instance)); s }
                Err(e) => { debug_log(is_debug_enabled(), &format!("TLS-PROXY: pipe create failed: {}", e)); break; }
            }
        };
        first_instance = false;

        // Wait for a client to connect (60s timeout for reconnection after hot reload)
        match tokio::time::timeout(
            std::time::Duration::from_secs(60),
            server.connect(),
        ).await {
            Ok(Ok(())) => {}
            _ => break,
        }

        let (mut client_read, mut client_write) = tokio::io::split(server);
        let mut tls_server_disconnected = false;

        let mut client_buf = [0u8; 8192];
        let mut tls_buf = [0u8; 8192];

        loop {
            tokio::select! {
                result = tokio::io::AsyncReadExt::read(&mut client_read, &mut client_buf) => {
                    match result {
                        Ok(0) => break,
                        Ok(n) => {
                            if tokio::io::AsyncWriteExt::write_all(&mut tls_write, &client_buf[..n]).await.is_err() {
                                tls_server_disconnected = true;
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                result = tokio::io::AsyncReadExt::read(&mut tls_read, &mut tls_buf) => {
                    match result {
                        Ok(0) => { tls_server_disconnected = true; break; }
                        Ok(n) => {
                            if tokio::io::AsyncWriteExt::write_all(&mut client_write, &tls_buf[..n]).await.is_err() {
                                break;
                            }
                        }
                        Err(_) => { tls_server_disconnected = true; break; }
                    }
                }
            }
        }

        if tls_server_disconnected {
            break;
        }
        // Client disconnected (hot reload) — loop to accept new client
    }
}

/// Windows: terminate a proxy process by PID.
#[cfg(windows)]
pub(crate) fn kill_proxy_process(pid: u32) {
    extern "system" {
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> isize;
        fn TerminateProcess(hProcess: isize, uExitCode: u32) -> i32;
        fn CloseHandle(hObject: isize) -> i32;
    }
    const PROCESS_TERMINATE: u32 = 0x0001;
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle != 0 {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
}

/// Windows: async helper that waits up to `timeout_secs` for the proxy's Named Pipe
/// to become available and then connects to it.  Uses WaitNamedPipeA with
/// NMPWAIT_NOWAIT between async sleeps so the tokio thread is never blocked.
#[cfg(windows)]
pub(crate) async fn connect_to_proxy_pipe(
    pipe_path: &std::path::Path,
    timeout_secs: u64,
) -> Option<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    extern "system" {
        fn WaitNamedPipeA(lpNamedPipeName: *const u8, nTimeOut: u32) -> i32;
    }
    const NMPWAIT_NOWAIT: u32 = 1;

    let pipe_name = pipe_path.to_str().unwrap_or("").to_string();
    let pipe_cstr = format!("{}\0", pipe_name);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);

    while std::time::Instant::now() < deadline {
        let pipe_available = unsafe { WaitNamedPipeA(pipe_cstr.as_ptr(), NMPWAIT_NOWAIT) } != 0;
        if pipe_available {
            // An error here means the pipe became busy between wait and open: retry.
            if let Ok(client) = ClientOptions::new().open(&pipe_name) {
                return Some(client);
            }
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    }
    None
}

/// Strip " (deleted)" suffix from a path string if present.
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) fn strip_deleted_suffix(path_str: &str) -> String {
    // Try common variations of the deleted marker
    for suffix in [" (deleted)", "(deleted)"] {
        if let Some(stripped) = path_str.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    path_str.to_string()
}

/// Get the executable path, handling the case where binary was updated.
/// On Linux, if the binary was replaced, /proc/self/exe shows " (deleted)".
/// We strip that suffix to get the path to the new binary.
/// Returns (path, debug_info) for better error messages.
#[cfg(all(unix, not(target_os = "android")))]
pub fn get_executable_path() -> io::Result<(PathBuf, String)> {
    let proc_exe = PathBuf::from("/proc/self/exe");
    let link_target = std::fs::read_link(&proc_exe)?;
    let target_str = link_target.to_string_lossy().to_string();
    let clean_path = strip_deleted_suffix(&target_str);
    let debug_info = format!(
        "raw='{}', cleaned='{}', exists={}",
        target_str,
        clean_path,
        PathBuf::from(&clean_path).exists()
    );
    Ok((PathBuf::from(clean_path), debug_info))
}

/// Get the executable path on Windows.
/// Windows locks running executables, but spawn+exit handles this naturally.
#[cfg(windows)]
pub fn get_executable_path() -> io::Result<(PathBuf, String)> {
    let exe = std::env::current_exe()?;
    let debug_info = format!("path='{}', exists={}", exe.display(), exe.exists());
    Ok((exe, debug_info))
}

/// Fallback for any target that is neither Unix (non-Android) nor Windows.
/// Keeps `install_update`/`cleanup_old_exe`/`update_staging_path` compiling
/// (and erroring cleanly at runtime) instead of requiring every caller to
/// special-case an exotic platform.
#[cfg(not(any(all(unix, not(target_os = "android")), windows, target_os = "android")))]
pub fn get_executable_path() -> io::Result<(PathBuf, String)> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "self-update is not supported on this platform"))
}

/// The GitHub release asset `/update` installs for a build: `os` and `arch` as
/// `std::env::consts` names them, `musl` for a musl build, `gui` for one with a GUI.
/// `None` where no asset would keep what the build has: ARM64 Linux with a GUI (that
/// asset is the console build), or any other CPU - never another CPU's binary.
/// These names must match exactly what the /release skill uploads to GitHub
/// (pinned by `every_update_asset_is_released`).
#[cfg(not(target_os = "android"))]
pub(crate) fn release_asset_for(os: &str, arch: &str, musl: bool, gui: bool) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") if musl => Some("clay-linux-x86_64-musl"),
        ("linux", "x86_64") => Some("clay-linux-x86_64-gui"),
        ("linux", "aarch64") if !gui => Some("clay-linux-aarch64-musl"),
        ("macos", _) => Some("clay-macos-universal"),
        // Windows on ARM runs the x86_64 build.
        ("windows", _) => Some("clay-windows-x86_64.exe"),
        _ => None,
    }
}

/// The release asset for this build (`release_asset_for`).
#[cfg(not(target_os = "android"))]
pub(crate) fn get_platform_asset_name() -> Option<&'static str> {
    release_asset_for(std::env::consts::OS, std::env::consts::ARCH,
        cfg!(target_env = "musl"), cfg!(any(feature = "native-gui", feature = "webview-gui")))
}

/// Returns true if the given asset name is a plausible match for this platform.
/// Used as a fallback when the exact asset name doesn't match, to give a better
/// error message listing what IS available. On Linux the CPU must match too: the
/// release has an x86_64 and an ARM64 Linux build.
#[cfg(not(target_os = "android"))]
fn is_platform_asset_candidate(name: &str) -> bool {
    #[cfg(target_os = "linux")]
    { name.contains("linux") && name.contains(std::env::consts::ARCH) }
    #[cfg(target_os = "macos")]
    { name.contains("macos") || name.contains("mac") || name.contains("darwin") }
    #[cfg(target_os = "windows")]
    { name.ends_with(".exe") }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    { let _ = name; false }
}

/// Path used to stash the previous executable during an install, one directory
/// entry away from a live rename-aside. Built by appending ".old" to the full
/// path (not `with_extension`, which would clobber a version-like final
/// component such as "clay.1.4.3" down to "clay.1.4.old").
#[cfg(not(target_os = "android"))]
fn old_exe_path(exe_path: &Path) -> PathBuf {
    let mut name = exe_path.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

/// Every name the previous executable may have been moved aside to: `old_exe_path`, then
/// `<exe>.old.1` and on (see `free_old_exe_path`).
#[cfg(not(target_os = "android"))]
fn old_exe_paths(exe_path: &Path) -> impl Iterator<Item = PathBuf> {
    let base = old_exe_path(exe_path);
    std::iter::once(base.clone()).chain((1..=20).map(move |n| {
        let mut name = base.clone().into_os_string();
        name.push(format!(".{n}"));
        PathBuf::from(name)
    }))
}

/// Where `install_update_at` moves the running Windows exe aside: the first of
/// `old_exe_paths` that is free, or can be made free. A Windows console that restarted
/// itself waits on its successor (`exec_reload`, remote_client.rs `relaunch_and_wait`)
/// still running from `.old`, and Windows will neither remove nor replace a running exe,
/// so the next `/update` in that window failed at "rename to .old".
#[cfg(not(target_os = "android"))]
#[cfg_attr(not(windows), allow(dead_code))]
fn free_old_exe_path(exe_path: &Path) -> PathBuf {
    old_exe_paths(exe_path)
        .find(|p| {
            let _ = std::fs::remove_file(p);
            !p.exists()
        })
        .unwrap_or_else(|| old_exe_path(exe_path))
}

/// Clean up any leftover `.old` file from a previous self-replace.
/// Called once at startup; silently ignored if the file doesn't exist. Matters
/// most on Windows (where the old binary can't be removed while still running,
/// so it's left for next startup), but a Unix install that died between the
/// rename-aside and the final rename can leave one too.
#[cfg(not(target_os = "android"))]
pub fn cleanup_old_exe() {
    if let Ok((exe_path, _)) = get_executable_path() {
        for old_path in old_exe_paths(&exe_path) {
            let _ = std::fs::remove_file(&old_path);
        }
    }
}

/// Directory + filename to stage an update download in: always the same
/// directory as the running binary, so the final install step is a
/// same-filesystem rename rather than a cross-device copy. Dot-prefixed
/// (hidden) and pid-suffixed so concurrent or retried runs never collide on a
/// predictable name.
#[cfg(not(target_os = "android"))]
fn update_staging_path(version: &str) -> Result<PathBuf, String> {
    let (exe_path, _debug_info) = get_executable_path()
        .map_err(|e| format!("Cannot find current binary: {}", e))?;
    let dir = exe_path.parent().ok_or_else(|| {
        format!("Executable path '{}' has no parent directory", exe_path.display())
    })?;
    Ok(dir.join(format!(".clay-update-{}-{}", version, std::process::id())))
}

/// Compare two semver-style version strings, returns true if remote is newer than current.
/// Handles: "1.0.0" vs "1.0.1", pre-release suffixes like "-alpha", "-beta", "-rc1"
#[cfg(any(not(target_os = "android"), test))]
pub(crate) fn is_newer_version(remote: &str, current: &str) -> bool {
    // Split off pre-release suffix (e.g. "1.0.0-alpha" → "1.0.0", "alpha")
    fn split_version(v: &str) -> (Vec<u64>, Option<&str>) {
        let (base, pre) = if let Some(idx) = v.find('-') {
            (&v[..idx], Some(&v[idx + 1..]))
        } else {
            (v, None)
        };
        let parts: Vec<u64> = base.split('.').filter_map(|p| p.parse().ok()).collect();
        (parts, pre)
    }

    let (remote_parts, remote_pre) = split_version(remote);
    let (current_parts, current_pre) = split_version(current);

    // Compare numeric parts
    let max_len = remote_parts.len().max(current_parts.len());
    for i in 0..max_len {
        let r = remote_parts.get(i).copied().unwrap_or(0);
        let c = current_parts.get(i).copied().unwrap_or(0);
        if r > c { return true; }
        if r < c { return false; }
    }

    // Same base version: pre-release is older than release
    // remote has no pre-release, current does → remote is newer (release > pre-release)
    if remote_pre.is_none() && current_pre.is_some() {
        return true;
    }

    false
}

/// How `check_and_download_update`'s "nothing newer" answer starts (`clay --upgrade` takes
/// it for a success).
#[cfg(not(target_os = "android"))]
pub(crate) const UP_TO_DATE: &str = "Already up to date";

/// Is `version` (no leading `v`) a stable one? `X.Y.0` is, and nothing else: any other
/// patch number is an alpha, and so is anything with a `-suffix` (user ruling 2026-11-23).
#[cfg(any(not(target_os = "android"), test))]
pub(crate) fn is_stable_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) && parts[2].parse::<u64>() == Ok(0)
}

/// A release tag's version, for one of the form `vX.Y.Z` or `vX.Y.Z-suffix`; anything
/// else on the releases page is not a Clay version and is never offered.
#[cfg(any(not(target_os = "android"), test))]
fn release_tag_version(tag: &str) -> Option<&str> {
    let version = tag.strip_prefix('v')?;
    let base = version.split('-').next().unwrap_or(version);
    let numbers: Vec<&str> = base.split('.').collect();
    (numbers.len() == 3 && numbers.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then_some(version)
}

/// The release an update installs, from GitHub's list: the highest version there is when
/// `newest`, else the highest stable one (`is_stable_version`). Chosen by version number,
/// never by the list's order or GitHub's pre-release mark; drafts are skipped.
#[cfg(any(not(target_os = "android"), test))]
pub(crate) fn pick_release(releases: &[serde_json::Value], newest: bool) -> Option<&serde_json::Value> {
    let mut best: Option<(&serde_json::Value, &str)> = None;
    for release in releases {
        if release["draft"].as_bool() == Some(true) {
            continue;
        }
        let Some(version) = release["tag_name"].as_str().and_then(release_tag_version) else { continue };
        if !newest && !is_stable_version(version) {
            continue;
        }
        if best.is_none_or(|(_, held)| is_newer_version(version, held)) {
            best = Some((release, version));
        }
    }
    best.map(|(release, _)| release)
}

/// Check GitHub for the release `want` asks for (the newest stable one, or with `newest`
/// the newest of any kind - `selfupdate::UpdateWant`) and download the binary if it is
/// newer than this build, or whatever it is with `force`. `found` is told the release's
/// version before the download starts (`selfupdate::updating`'s line).
#[cfg(not(target_os = "android"))]
pub async fn check_and_download_update<F, Fut>(want: crate::selfupdate::UpdateWant, found: F) -> Result<UpdateSuccess, String>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let client = reqwest::Client::builder()
        .user_agent("clay-mud-client")
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;

    // The whole list, and the choice made here by version number: GitHub's
    // /releases/latest is "the newest release not marked a pre-release", which is the
    // stable one only as long as every alpha was published with that mark.
    let releases: serde_json::Value = client
        .get("https://api.github.com/repos/c-hudson/clay/releases?per_page=100")
        .send()
        .await
        .map_err(|e| format!("Failed to check for updates: {}", e))?
        .json()
        .await
        .map_err(|e| format!("Invalid response: {}", e))?;
    let release = releases
        .as_array()
        .and_then(|list| pick_release(list, want.newest))
        .ok_or(if want.newest { "No releases found on GitHub" } else { "No stable release found on GitHub" })?;

    // Extract version from tag_name (strip leading 'v')
    let tag = release["tag_name"]
        .as_str()
        .ok_or_else(|| format!("No version tag in release (keys: {:?})",
            release.as_object().map(|o| o.keys().take(5).collect::<Vec<_>>())))?;
    let remote_version = tag.trim_start_matches('v');

    // Compare versions
    if !want.force && !is_newer_version(remote_version, VERSION) {
        return Err(format!(
            "{UP_TO_DATE} (current: v{}, {}: v{})",
            VERSION, if want.newest { "newest" } else { "latest stable" }, remote_version
        ));
    }

    // Find correct asset for this platform.
    // First try an exact name match; if that fails, fall back to a platform predicate
    // so a future rename in the release skill doesn't produce a cryptic error.
    let asset_name = get_platform_asset_name().ok_or_else(|| format!(
        "No release build for this platform ({}/{}{}): build it from source with ./build.sh",
        std::env::consts::OS, std::env::consts::ARCH,
        if cfg!(any(feature = "native-gui", feature = "webview-gui")) { " with a GUI" } else { "" }))?;
    let assets = release["assets"]
        .as_array()
        .ok_or("No assets in release")?;
    let asset = assets
        .iter()
        .find(|a| a["name"].as_str() == Some(asset_name))
        .or_else(|| assets.iter().find(|a| {
            a["name"].as_str().is_some_and(is_platform_asset_candidate)
        }))
        .ok_or_else(|| {
            let available: Vec<&str> = assets.iter()
                .filter_map(|a| a["name"].as_str())
                .collect();
            format!("No binary for this platform ({}) in release. Available: [{}]",
                asset_name, available.join(", "))
        })?;

    let download_url = asset["browser_download_url"]
        .as_str()
        .ok_or("No download URL for asset")?;
    let expected_size = asset["size"].as_u64().unwrap_or(0);

    // Stage the download in the same directory as the running executable (not
    // std::env::temp_dir(), which is very often a different filesystem — e.g.
    // tmpfs `/tmp` vs an ext4 root — making the final install rename fail with
    // EXDEV). Probe writability now, before spending time on the download: a
    // create_new() here (O_EXCL, so it can't follow a symlink or reuse an
    // existing file) proves the directory is writable without leaving anything
    // behind, since we remove it immediately.
    let temp_path = update_staging_path(remote_version)?;
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&temp_path) {
        Ok(_) => {
            let _ = std::fs::remove_file(&temp_path);
        }
        Err(e) => {
            let dir = temp_path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            return Err(format!(
                "Cannot write to install directory {} — reinstall manually or re-run with elevated privileges ({})",
                dir, e
            ));
        }
    }

    found(remote_version.to_string()).await;

    let response = client
        .get(download_url)
        .send()
        .await
        .map_err(|e| format!("Download failed: {}", e))?;

    if !response.status().is_success() {
        return Err(format!("Download failed: HTTP {}", response.status()));
    }

    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("Download incomplete: {}", e))?;

    // Validate download size
    if expected_size > 0 && bytes.len() as u64 != expected_size {
        return Err(format!(
            "Download size mismatch (got {} bytes, expected {})",
            bytes.len(),
            expected_size
        ));
    }

    // Minimum size sanity check (Clay binary should be at least 1MB)
    if bytes.len() < 1_000_000 {
        return Err(format!(
            "Downloaded file too small ({} bytes) - likely not a valid binary",
            bytes.len()
        ));
    }

    // Check ELF header (Linux), Mach-O header (macOS), or PE header (Windows)
    #[cfg(target_os = "linux")]
    if bytes.len() >= 4 && &bytes[0..4] != b"\x7fELF" {
        return Err("Downloaded file is not a valid ELF binary".to_string());
    }
    #[cfg(target_os = "macos")]
    if bytes.len() >= 4 {
        let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        // Mach-O magic numbers: MH_MAGIC_64, MH_CIGAM_64, FAT_MAGIC, FAT_CIGAM
        if !matches!(magic, 0xFEEDFACF | 0xCFFAEDFE | 0xBEBAFECA | 0xCAFEBABE) {
            return Err("Downloaded file is not a valid Mach-O binary".to_string());
        }
    }
    #[cfg(target_os = "windows")]
    if bytes.len() >= 2 && &bytes[0..2] != b"MZ" {
        return Err("Downloaded file is not a valid Windows executable".to_string());
    }

    // Write to the staged path. create_new() again (rather than plain
    // fs::write, which would follow a symlink or truncate a pre-existing file)
    // since the pid+version name should be exclusively ours at this point.
    {
        use std::io::Write as _;
        let mut file = {
            #[cfg(all(unix, not(target_os = "android")))]
            {
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o755)
                    .open(&temp_path)
            }
            #[cfg(not(unix))]
            {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temp_path)
            }
        }
        .map_err(|e| format!("Failed to write update: {}", e))?;

        if let Err(e) = file.write_all(&bytes) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(format!("Failed to write update: {}", e));
        }
    }

    Ok(UpdateSuccess {
        version: remote_version.to_string(),
        temp_path,
    })
}

/// Atomically replace the running executable with an already-downloaded,
/// already-validated binary staged in the same directory (see
/// `update_staging_path` / `check_and_download_update`). Shared by every
/// interface (console TUI, WebView GUI, remote console, daemon) so there is
/// exactly one install sequence to get right. Callers already hold the
/// version string (from `UpdateSuccess`) for their own success message, so it
/// isn't threaded through here.
///
/// On any error, the staged file is removed and the original executable is
/// left in place (rolled back if the rename-aside already happened).
#[cfg(not(target_os = "android"))]
pub fn install_update(temp_path: &Path) -> Result<(), String> {
    let (exe_path, _debug_info) = get_executable_path()
        .map_err(|e| format!("Cannot find current binary: {}", e))?;
    let result = install_update_at(temp_path, &exe_path);
    if result.is_err() {
        let _ = std::fs::remove_file(temp_path);
    }
    result
}

/// Core replace logic, taking an explicit target path so tests can exercise
/// it against a scratch file instead of the live binary.
///
/// Deliberately **not** unified across Unix and Windows — an earlier version
/// of this used the same rename-aside-then-replace sequence on both and it
/// broke reload on Linux: `get_executable_path()` resolves `/proc/self/exe`
/// and strips a trailing " (deleted)", which only recovers the right path
/// when the *new* binary lands at the exe's original name. Renaming the
/// running exe to `exe.old` first moves the running process's own dentry to
/// `exe.old`, so `/proc/self/exe` then reports `exe.old (deleted)` once that
/// file is unlinked — `exec_reload` then goes looking for a binary that no
/// longer exists. See the caught-by-live-testing note in the fix's plan.
///
/// - **Unix**: a single direct `rename(temp, exe)`. Same directory as `exe`
///   (see `update_staging_path`), so no EXDEV; renaming onto a running
///   executable is explicitly supported on Linux/macOS (it unlinks the old
///   dirent while the running process keeps its open inode) and keeps
///   `/proc/self/exe` resolving to the *new* binary at the original name —
///   no copy-based fallback needed or wanted (copying would truncate a
///   running executable in place: ETXTBSY on Linux, and not atomic even
///   where it would succeed).
/// - **Windows**: rename the running exe aside to `exe.old` first (Windows
///   won't let a rename land on the currently-open exe path directly), then
///   place the new binary at the original name, rolling back on failure.
///   `get_executable_path()` on Windows is `std::env::current_exe()`, which
///   reflects how the process was launched rather than a live dentry lookup,
///   so it isn't affected by the intermediate rename the way `/proc/self/exe`
///   is.
#[cfg(all(unix, not(target_os = "android")))]
fn install_update_at(temp_path: &Path, exe_path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = std::fs::set_permissions(temp_path, std::fs::Permissions::from_mode(0o755)) {
        return Err(format!("Failed to set permissions: {}", e));
    }
    std::fs::rename(temp_path, exe_path)
        .map_err(|e| format!("Failed to install update: {}", e))
}

#[cfg(windows)]
fn install_update_at(temp_path: &Path, exe_path: &Path) -> Result<(), String> {
    // A stale .old from a previous install is removed first; one an older Clay still
    // runs from is left, and the next name is used.
    let old_path = free_old_exe_path(exe_path);

    std::fs::rename(exe_path, &old_path)
        .map_err(|e| format!("Failed to prepare update (rename to .old): {}", e))?;

    if let Err(e) = std::fs::rename(temp_path, exe_path) {
        // Roll back: restore the original exe so the running process (and the
        // next start) still finds a working binary.
        let _ = std::fs::rename(&old_path, exe_path);
        return Err(format!("Failed to install update: {}", e));
    }

    // Best-effort: fails harmlessly while the old binary is still mapped in;
    // cleanup_old_exe() sweeps it up at next startup.
    let _ = std::fs::remove_file(&old_path);

    Ok(())
}

/// Fallback for any target that is neither Unix (non-Android) nor Windows —
/// mirrors `get_executable_path`'s fallback so `install_update` still
/// compiles there instead of requiring every caller to special-case it.
#[cfg(not(any(all(unix, not(target_os = "android")), windows, target_os = "android")))]
fn install_update_at(_temp_path: &Path, _exe_path: &Path) -> Result<(), String> {
    Err("self-update is not supported on this platform".to_string())
}

/// Hand the terminal back before an `exec`/spawn that replaces this process.
///
/// Order matters. `disable_raw_mode` restores the tty's ECHO flag, so from that point on
/// anything the *terminal* sends is echoed onto the normal screen as literal text. Mouse
/// tracking and bracketed paste therefore have to be switched off first, while echo is
/// still suppressed. crossterm's `EnableMouseCapture` turns on `?1003h` — any-event
/// reporting, where a bare pointer motion is enough to emit a report — so leaving it on
/// paints escape-sequence garbage across the window between leaving the alternate screen
/// and the new process entering it again. Reports already queued before the disable landed
/// are dropped by flushing the input buffer, which is the only way to catch those.
///
/// Console sessions only: a GUI/headless process never touches the terminal.
pub fn restore_terminal_for_exec() {
    let _ = execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
    let _ = execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
    let _ = disable_raw_mode();
    let _ = execute!(std::io::stdout(), LeaveAlternateScreen);
    flush_terminal_input();
}

/// Discard input the terminal already queued (stale mouse reports, query responses) so the
/// next process can't echo it.
#[cfg(unix)]
fn flush_terminal_input() {
    // SAFETY: tcflush on stdin with a valid queue selector. A failure here (stdin not a
    // tty, e.g. piped) is not actionable and is deliberately ignored.
    unsafe {
        libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
    }
}

#[cfg(not(unix))]
fn flush_terminal_input() {}

#[cfg(all(unix, not(target_os = "android")))]
pub fn exec_reload(app: &mut App) -> io::Result<()> {
    // Always log reload (not gated by debug flag) so we can trace issues
    debug_log(is_debug_enabled(), "RELOAD: Starting exec_reload");

    // Drain the archive writer first. The reload path ends in `exec`/`exit` with
    // every World (and therefore every archive sender) still alive, so the writer
    // never sees a channel disconnect and would otherwise lose whatever is still
    // batched.
    app.flush_scrollback();
    // And the maps' (src/map).
    app.flush_map_store();

    // Shell worlds (src/shell). On Linux the PTY survives the exec: clear FD_CLOEXEC on
    // each live master so the successor inherits it, and record world:fd:pid for the
    // restore path (persistence::save_reload_state_to reads world.shell_reload_fd/pid).
    // Elsewhere a shell world cannot be carried across, so hang the child up now (the
    // wrapper thread that would do it is wiped by the exec) and it comes back disconnected.
    #[cfg(feature = "shell-worlds")]
    for world in &mut app.worlds {
        #[cfg(target_os = "linux")]
        {
            let carried = world.shell.as_ref().and_then(|shell| {
                let fd = shell.master_fd;
                (fd >= 0 && clear_cloexec(fd).is_ok()).then_some((fd, shell.pid))
            });
            match carried {
                Some((fd, pid)) => {
                    world.shell_reload_fd = Some(fd);
                    world.shell_reload_pid = pid;
                }
                None => {
                    if let Some(shell) = world.shell.as_ref() {
                        shell.hangup();
                    }
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        if let Some(shell) = world.shell.as_ref() {
            shell.hangup();
        }
    }

    // Save the current state
    debug_log(is_debug_enabled(), "RELOAD: Saving state...");
    persistence::save_reload_state(app)?;
    debug_log(is_debug_enabled(), "RELOAD: State saved successfully");

    // Collect socket fds that need to survive exec (plain TCP only)
    // TLS proxy connections reconnect via Unix socket path after reload
    let mut fds_to_keep: Vec<RawFd> = Vec::new();
    for world in &app.worlds {
        // Plain TCP socket - skip if FD is stale (connection closed but fd not cleared)
        if let Some(fd) = world.socket_fd {
            if clear_cloexec(fd).is_ok() {
                fds_to_keep.push(fd);
            }
            // If clear_cloexec fails, the FD is stale - just skip it
        }
        // A shell world's master fd, kept open across the exec (Linux). clear_cloexec
        // already ran above; include it so the fd-list log reflects it too.
        #[cfg(target_os = "linux")]
        if let Some(fd) = world.shell_reload_fd {
            fds_to_keep.push(fd);
        }
    }
    debug_log(is_debug_enabled(), &format!("RELOAD: Keeping {} fds", fds_to_keep.len()));

    // Get the executable path with debug info
    let (exe, debug_info) = get_executable_path()?;
    debug_log(is_debug_enabled(), &format!("RELOAD: Executable path: {} ({})", exe.display(), debug_info));

    // Verify the executable exists
    if !exe.exists() {
        return Err(io::Error::other(format!(
            "Executable not found. Debug: {}",
            debug_info
        )));
    }

    // Pass fd list via environment (fds must survive exec)
    let fds_str: String = fds_to_keep
        .iter()
        .map(|fd| fd.to_string())
        .collect::<Vec<_>>()
        .join(",");
    std::env::set_var(RELOAD_FDS_ENV, &fds_str);
    // Tell new process which reload file to load (PID-specific)
    std::env::set_var("CLAY_RELOAD_PID", std::process::id().to_string());
    // The exec closes our listener (close-on-exec), so the successor's first bind gets the
    // port; it still learns which port was ours, as the Windows successor must.
    pass_web_port_to_successor(app.web_listener_port());

    sync_crash_count_env();
    pass_start_to_successor();
    // The GUI's window, to open where it was (src/keptwindow.rs).
    crate::keptwindow::pass_to_successor();
    // Execute the new binary with --reload argument
    use std::os::unix::process::CommandExt;
    // Without TinyFugue's startup options: a reload must not load the rc or connect again.
    let mut args: Vec<String> = restart_args(crate::tfstartup::clay_args_only(
        std::env::args().skip(1).filter(|a| a != "--reload" && a != "--crash").collect()), app.reload_ui);
    args.push("--reload".to_string());
    debug_log(is_debug_enabled(), &format!("RELOAD: About to exec {} with args={:?} fds={}", exe.display(), args, fds_str));
    crate::crashlog::replacing("reload");
    give_back_stderr();
    let err = std::process::Command::new(&exe)
        .args(&args)
        .exec();

    // If we get here, exec failed
    crate::keptwindow::forget_passed();
    Err(io::Error::other(format!("exec failed: {} (path: {})", err, exe.display())))
}

/// The server builds' reload (clay_multi, clay_web on SIGUSR1): every instance has been
/// flushed and ended, nothing is carried over but the port (`RELOAD_WEB_PORT_ENV`, so the
/// successor's bind retries while this listener closes), and this process becomes a
/// fresh one with the same command line. Returns only if the exec failed.
#[cfg(all(unix, not(target_os = "android")))]
#[cfg_attr(not(any(feature = "multiuser", feature = "web-front")), allow(dead_code))]
pub(crate) fn exec_cold_restart(web_port: Option<u16>) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    pass_web_port_to_successor(web_port);
    sync_crash_count_env();
    pass_start_to_successor();
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--reload" && a != "--crash").collect();
    debug_log(true, &format!("COLD RELOAD: exec {} with args={:?}", exe.display(), args));
    crate::crashlog::replacing("cold reload");
    give_back_stderr();
    let err = std::process::Command::new(&exe).args(&args).exec();
    Err(io::Error::other(format!("exec failed: {} (path: {})", err, exe.display())))
}

/// Windows has no exec: the successor is spawned and this process ends.
#[cfg(windows)]
#[cfg_attr(not(any(feature = "multiuser", feature = "web-front")), allow(dead_code))]
pub(crate) fn exec_cold_restart(web_port: Option<u16>) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    pass_web_port_to_successor(web_port);
    sync_crash_count_env();
    pass_start_to_successor();
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--reload" && a != "--crash").collect();
    std::process::Command::new(&exe).args(&args).spawn()?;
    crate::crashlog::exit_process(0, "cold reload");
}

/// The native GUI sends stderr to debug.log (native_gui/quiet.rs): the process that
/// replaces this one gets the terminal back instead of a pipe nobody reads.
#[cfg(all(unix, not(target_os = "android")))]
fn give_back_stderr() {
    #[cfg(feature = "native-gui")]
    crate::native_gui::quiet::release();
}

/// Hot reload on Windows: spawn new process and exit old one.
/// Uses a named event to synchronize so the old process stays alive until
/// the new one has taken over the console (prevents shell prompt flash).
#[cfg(windows)]
pub fn exec_reload(app: &mut App) -> io::Result<()> {
    extern "system" {
        fn CreateEventA(
            lpEventAttributes: *const std::ffi::c_void,
            bManualReset: i32,
            bInitialState: i32,
            lpName: *const u8,
        ) -> isize;
        fn CloseHandle(hObject: isize) -> i32;
    }

    debug_log(is_debug_enabled(), "RELOAD: Starting exec_reload (Windows)");

    // Which port the successor may have to wait for: ours, released by the shutdown below
    // once the accept task sees it, which may be after the successor's first bind.
    let web_port = app.web_listener_port();

    // Shut down the HTTPS server to release the port before spawning new process
    if let Some(ref mut server) = app.https_server {
        if let Some(tx) = server.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
    debug_log(is_debug_enabled(), "RELOAD: Saving state...");
    persistence::save_reload_state(app)?;
    debug_log(is_debug_enabled(), "RELOAD: State saved successfully");

    // Make socket handles inheritable so they survive into the child process
    let mut handles_to_keep: Vec<i64> = Vec::new();
    for world in &app.worlds {
        if let Some(handle) = world.socket_fd {
            if make_inheritable(handle as u64).is_ok() {
                handles_to_keep.push(handle);
            }
        }
    }
    debug_log(is_debug_enabled(), &format!("RELOAD: Keeping {} handles", handles_to_keep.len()));

    let (exe, debug_info) = get_executable_path()?;
    debug_log(is_debug_enabled(), &format!("RELOAD: Executable path: {} ({})", exe.display(), debug_info));

    if !exe.exists() {
        return Err(io::Error::other(format!(
            "Executable not found. Debug: {}",
            debug_info
        )));
    }

    // Pass handle list via environment
    let fds_str: String = handles_to_keep
        .iter()
        .map(|h| h.to_string())
        .collect::<Vec<_>>()
        .join(",");
    std::env::set_var(RELOAD_FDS_ENV, &fds_str);
    // Tell new process which reload file to load (PID-specific)
    std::env::set_var("CLAY_RELOAD_PID", std::process::id().to_string());
    pass_web_port_to_successor(web_port);

    // How the successor is started follows what it will be, not what this Clay is: a GUI (or
    // -D) is started and left to run; a console from a console is waited for in this window;
    // a console from a GUI, which let its console go at startup, gets a window of its own.
    let successor = successor_kind(app.reload_ui);
    let is_headless = successor == Some(UiKind::Gui)
        || (successor.is_none() && (app.gui_tx.is_some() || std::env::args().any(|a| a == "-D")));
    let console_from_gui = successor == Some(UiKind::Console) && app.gui_tx.is_some();

    // Only create a sync event when this console waits for a console successor.
    let sync_event = if !is_headless && !console_from_gui {
        let event_name = format!("ClayReloadSync-{}\0", std::process::id());
        let handle = unsafe {
            CreateEventA(std::ptr::null(), 1, 0, event_name.as_ptr())
        };
        if handle != 0 {
            std::env::set_var("CLAY_RELOAD_SYNC_EVENT", &event_name[..event_name.len()-1]);
        }
        handle
    } else {
        0
    };

    // Without TinyFugue's startup options: a reload must not load the rc or connect again.
    let mut args: Vec<String> = restart_args(crate::tfstartup::clay_args_only(
        std::env::args().skip(1).filter(|a| a != "--reload" && a != "--crash").collect()), app.reload_ui);
    args.push("--reload".to_string());
    debug_log(is_debug_enabled(), &format!("RELOAD: About to spawn {} with args={:?} handles={}", exe.display(), args, fds_str));
    sync_crash_count_env();
    pass_start_to_successor();
    crate::keptwindow::pass_to_successor();

    // On Windows, disable raw mode and leave alternate screen BEFORE spawning
    let _ = crossterm::terminal::disable_raw_mode();
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::DisableMouseCapture,
        crossterm::event::DisableBracketedPaste,
        crossterm::terminal::LeaveAlternateScreen
    );

    if is_headless {
        let mut command = std::process::Command::new(&exe);
        command.args(&args);
        // A GUI let go of its console at startup (FreeConsole), but its standard handles
        // still hold the console's old values, closed by now or reused for something
        // else: inheriting them can make the spawn fail (as it did for the native GUI,
        // ending Clay with no word) or hand the child some unrelated object. The child
        // is a GUI too: no standard handles, and no console window flashing up before it
        // frees its own (the console's window, from a console, is left to close).
        if app.gui_tx.is_some() || successor == Some(UiKind::Gui) {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
        }
        match command.spawn() {
            Ok(child) => {
                debug_log(true, &format!("RELOAD: started pid {}", child.id()));
                // Use exit(0) for clean shutdown — lets the OS properly close sockets
                // so the new process can bind port 9000. TerminateProcess was leaving
                // the port in a zombie state on Windows.
                crate::crashlog::exit_process(0, &format!("reload: replaced by pid {}", child.id()));
            }
            Err(e) => {
                debug_log(true, &format!("RELOAD: could not start {}: {}", exe.display(), e));
                crate::keptwindow::forget_passed();
                return Err(io::Error::other(format!("Failed to spawn reload process: {}", e)));
            }
        }
    }

    if console_from_gui {
        return match spawn_console_from_gui(&exe, &args) {
            Ok(pid) => crate::crashlog::exit_process(0, &format!("reload: replaced by pid {pid}")),
            Err(e) => Err(io::Error::other(format!("Failed to spawn reload process: {}", e))),
        };
    }

    match std::process::Command::new(&exe).args(&args).spawn() {
        Ok(mut child) => {
            if sync_event != 0 {
                unsafe { CloseHandle(sync_event); }
            }
            // Console mode: wait for the child to exit so the shell prompt
            // doesn't appear between the old and new process.
            let code = child.wait().map(|s| s.code().unwrap_or(0)).unwrap_or(0);
            crate::crashlog::exit_process(code, "reload: the successor ended");
        }
        Err(e) => {
            if sync_event != 0 {
                std::env::remove_var("CLAY_RELOAD_SYNC_EVENT");
                unsafe { CloseHandle(sync_event); }
            }
            crate::keptwindow::forget_passed();
            Err(io::Error::other(format!("Failed to spawn reload process: {} (path: {})", e, exe.display())))
        }
    }
}

/// Relaunch this process attached to a different Clay server, or (when `connect_addr` is
/// `None`) as an independent master — used by `/server host:port` and `/server --close`.
/// Unlike `exec_reload`, no app state is saved/restored: the new process starts fresh and
/// (for a remote client) fetches its state from the target server over WebSocket.
/// Exec-replaces the process on Unix; spawns a new process and exits on Windows.
pub fn exec_relaunch(connect_addr: Option<&str>, use_gui: bool) -> io::Result<()> {
    debug_log(is_debug_enabled(), &format!(
        "RELAUNCH: Starting exec_relaunch (connect_addr={:?}, use_gui={})", connect_addr, use_gui
    ));

    // Keep the existing argv (e.g. --conf=...) but drop any previous mode/reload flags —
    // detaching/switching must not carry over a stale --console=/--web-gui= target. --ssh is
    // dropped for the same reason: it's meaningless without a target (detach case), and
    // would otherwise silently keep applying to whatever new target this relaunch is for
    // (switch case) even though the user didn't ask for an SSH tunnel to it. A `/server`
    // to an SSH-reachable target starts a fresh direct connection unless re-specified;
    // `/reload` (a separate code path using the full original argv) correctly preserves
    // --ssh, since a reload should resume the same SSH-tunneled session. `--local` and
    // `--standalone` go the same way, and a detach names `--standalone`: a bare
    // `--console` would attach to this machine's running Clay or the default server
    // (clientconf::resolve_attach), the very thing it is leaving.
    let mut args: Vec<String> = crate::tfstartup::clay_args_only(std::env::args().skip(1).filter(|a| {
        a != "--reload" && a != "--crash"
            && a != "--console" && a != "--gui" && a != "--web-gui" && a != "--ssh"
            && a != "--local" && a != "--standalone"
            && !a.starts_with("--console=") && !a.starts_with("--gui=") && !a.starts_with("--web-gui=")
    }).collect());
    let mode_flag = match (use_gui, connect_addr) {
        (true, Some(addr)) => format!("--web-gui={}", addr),
        (true, None) => "--web-gui".to_string(),
        (false, Some(addr)) => format!("--console={}", addr),
        (false, None) => "--console".to_string(),
    };
    args.push(mode_flag);
    if connect_addr.is_none() {
        args.push("--standalone".to_string());
    }

    exec_relaunch_with_args(args, use_gui)
}

/// Start this binary again with `args` in this process's place (exec on Unix; on Windows
/// a new process, then this one exits): the native GUI's /reload and /server. Returns
/// only if that failed.
#[cfg(feature = "native-gui")]
pub fn exec_with_args(args: Vec<String>) -> io::Result<()> {
    // Windows: the GUI turning into a console (`/reload --console`) needs a window for it.
    #[cfg(windows)]
    if args.iter().any(|a| a.starts_with("--console=")) {
        let (exe, _) = get_executable_path()?;
        let pid = spawn_console_from_gui(&exe, &args)?;
        crate::crashlog::exit_process(0, &format!("reload: replaced by pid {pid}"));
    }
    exec_relaunch_with_args(args, true)
}

#[cfg(all(unix, not(target_os = "android")))]
fn exec_relaunch_with_args(args: Vec<String>, use_gui: bool) -> io::Result<()> {
    use std::os::unix::process::CommandExt;

    let (exe, debug_info) = get_executable_path()?;
    debug_log(is_debug_enabled(), &format!("RELAUNCH: Executable path: {} ({})", exe.display(), debug_info));
    if !exe.exists() {
        return Err(io::Error::other(format!("Executable not found. Debug: {}", debug_info)));
    }

    // Console sessions own the terminal directly; restore it before handing off so the new
    // process starts from a clean screen (GUI/headless processes don't touch the terminal).
    if !use_gui {
        restore_terminal_for_exec();
    }

    debug_log(is_debug_enabled(), &format!("RELAUNCH: About to exec {} with args={:?}", exe.display(), args));
    // The GUI's window, to open where it was (src/keptwindow.rs).
    crate::keptwindow::pass_to_successor();
    give_back_stderr();
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&args);
    // A typed SSH password goes with an attached client that keeps --ssh (src/ssh.rs).
    let handed = crate::ssh::hand_to_successor(&mut cmd, &args);
    let err = cmd.exec();
    drop(handed);
    crate::keptwindow::forget_passed();

    // If we get here, exec failed — restore the terminal so the caller isn't left broken.
    if !use_gui {
        let _ = crossterm::terminal::enable_raw_mode();
        let _ = execute!(
            std::io::stdout(),
            crossterm::terminal::EnterAlternateScreen,
            crossterm::event::EnableBracketedPaste
        );
    }
    Err(io::Error::other(format!("exec failed: {} (path: {})", err, exe.display())))
}

#[cfg(windows)]
fn exec_relaunch_with_args(args: Vec<String>, _use_gui: bool) -> io::Result<()> {
    let (exe, debug_info) = get_executable_path()?;
    debug_log(is_debug_enabled(), &format!("RELAUNCH: Executable path: {} ({})", exe.display(), debug_info));
    if !exe.exists() {
        return Err(io::Error::other(format!("Executable not found. Debug: {}", debug_info)));
    }
    crate::keptwindow::pass_to_successor();
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&args);
    let _handed = crate::ssh::hand_to_successor(&mut cmd, &args);
    match cmd.spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => {
            crate::keptwindow::forget_passed();
            Err(io::Error::other(format!("Failed to spawn process: {} (path: {})", e, exe.display())))
        }
    }
}

#[cfg(not(any(all(unix, not(target_os = "android")), windows)))]
fn exec_relaunch_with_args(_args: Vec<String>, _use_gui: bool) -> io::Result<()> {
    Err(io::Error::other("Switching servers is not supported on this platform."))
}

/// While a C library call runs, the process's stderr goes to `~/.clay/debug.log`.
/// sherpa-onnx reports with `fprintf(stderr, ...)` (a lexicon's repeated words, a file it
/// could not read) and ALSA prints an error for every device it cannot open while cpal
/// probes them - and in the console anything written to stderr lands in the middle of
/// the screen (CLAUDE.md's no-stderr rule, which a C library cannot be told). Held for
/// the call only; dropping it puts stderr back. Unix only: Windows and macOS builds have
/// no console of their own to corrupt, and the GUI never shows stderr.
pub(crate) struct StderrToLog {
    #[cfg(unix)]
    saved: Option<i32>,
}

impl StderrToLog {
    pub(crate) fn new() -> StderrToLog {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let log = crate::clay_root_config_path("debug.log");
            let file = std::fs::OpenOptions::new().append(true).create(true).open(&log)
                .or_else(|_| std::fs::OpenOptions::new().write(true).open("/dev/null"));
            if let Ok(file) = file {
                // Safety: plain fd calls; `file` stays open until its dup onto 2 is made.
                let saved = unsafe { libc::dup(2) };
                if saved >= 0 {
                    if unsafe { libc::dup2(file.as_raw_fd(), 2) } >= 0 {
                        return StderrToLog { saved: Some(saved) };
                    }
                    unsafe { libc::close(saved) };
                }
            }
            StderrToLog { saved: None }
        }
        #[cfg(not(unix))]
        {
            StderrToLog {}
        }
    }
}

impl Drop for StderrToLog {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(saved) = self.saved.take() {
            // Safety: `saved` is the dup of the original fd 2 made in `new`.
            unsafe {
                libc::dup2(saved, 2);
                libc::close(saved);
            }
        }
    }
}

#[cfg(test)]
mod tests {

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name| pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.into())
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    /// A restart names the interface this Clay runs, however it was chosen, or the one
    /// `/reload --console|--gui` asked for; an attached Clay's command line is its own.
    #[test]
    fn a_restart_names_the_interface_it_runs_or_switches_to() {
        use super::UiKind::{Console, Gui};
        let restart = |list: &[&str], running, switch| super::with_ui(args(list), super::successor_ui(running, switch));
        // Chosen by default (named nowhere): named now, so the successor doesn't choose again.
        assert_eq!(restart(&["--conf=x"], Some("--console"), None), args(&["--conf=x", "--console"]));
        assert_eq!(restart(&["--conf=x", "--console"], Some("--console"), None), args(&["--conf=x", "--console"]));
        // A switch replaces it.
        assert_eq!(restart(&["--console", "--conf=x"], Some("--console"), Some(Gui)), args(&["--conf=x", "--gui"]));
        assert_eq!(restart(&["--gui"], Some("--gui"), Some(Console)), args(&["--console"]));
        // --gui in the WebView GUI stays the WebView GUI.
        assert_eq!(restart(&["--web-gui"], Some("--web-gui"), Some(Gui)), args(&["--web-gui"]));
        // A restart the fallback took to the console names the console, not the --gui it was given.
        assert_eq!(restart(&["--gui"], Some("--console"), None), args(&["--console"]));
        // Attached: untouched. Other flags that start alike: untouched.
        assert_eq!(restart(&["--console=host:9000", "--ssh"], None, None), args(&["--console=host:9000", "--ssh"]));
        assert_eq!(restart(&["--gui-snapshot=a"], Some("--gui"), None), args(&["--gui-snapshot=a", "--gui"]));
    }

    /// A restart comes back as it was where that can run, else as the other where that can.
    #[test]
    fn a_restart_falls_back_to_whatever_works() {
        use super::UiKind::{Console, Gui};
        use super::restart_ui;
        assert_eq!(restart_ui(Console, true, true), Console, "a console stays a console at a desktop");
        assert_eq!(restart_ui(Gui, true, true), Gui);
        assert_eq!(restart_ui(Gui, false, true), Console, "no display: the console");
        assert_eq!(restart_ui(Console, true, false), Gui, "no terminal: the GUI");
        assert_eq!(restart_ui(Gui, false, false), Gui, "neither: as it was");
        assert_eq!(restart_ui(Console, false, false), Console);
    }

    /// User ruling 2026-11-16: the WebView GUI is Termux's, so a desktop build has only the
    /// native one, and `--web-gui` there opens it - with the address it was given.
    #[test]
    fn web_gui_becomes_the_native_gui_where_only_that_is_built() {
        let run = |gui: Option<Option<&str>>, web: Option<Option<&str>>| {
            let own = |a: Option<Option<&str>>| a.map(|t| t.map(str::to_string));
            let (mut gui, mut web) = (own(gui), own(web));
            let did = super::web_gui_to_native(&mut gui, &mut web);
            (did, gui, web)
        };
        assert_eq!(run(None, Some(None)), (true, Some(None), None), "--web-gui");
        assert_eq!(run(None, Some(Some("mini:9000"))), (true, Some(Some("mini:9000".to_string())), None), "--web-gui=host");
        assert_eq!(run(None, None), (false, None, None), "neither named");
        assert_eq!(run(Some(None), None), (false, Some(None), None), "--gui alone");
        assert_eq!(run(Some(None), Some(None)), (false, Some(None), Some(None)), "both: left for main to refuse");
    }

    /// The TLS proxy's config (2026-12-03, when every TLS world began to use the proxy): the
    /// fallback host and an IPv6 literal come through, and an older Clay's file still reads.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn the_tls_proxy_config_reads_back() {
        use super::TlsProxyConfig;
        let mut c = TlsProxyConfig::new("mud.example", Some("backup.example"), "4000");
        c.socket = std::path::PathBuf::from("/run/user/1/clay-tls-1-x.sock");
        assert_eq!(TlsProxyConfig::parse(&c.to_text()), Some(c.clone()));
        let v6 = TlsProxyConfig { host: "2001:db8::1".into(), fallback: None, ..c.clone() };
        assert_eq!(TlsProxyConfig::parse(&v6.to_text()), Some(v6));
        let old = TlsProxyConfig::parse("mud.example:4000\n/tmp/clay-tls-1-x.sock\n").unwrap();
        assert_eq!((old.host.as_str(), old.port.as_str(), old.fallback), ("mud.example", "4000", None));
        assert_eq!(old.socket, std::path::PathBuf::from("/tmp/clay-tls-1-x.sock"));
        assert_eq!(TlsProxyConfig::parse("host=\nport=1\nsocket=/x\n"), None);
        assert_eq!(TlsProxyConfig::parse(""), None);
    }

    #[test]
    fn reload_reads_its_options() {
        use super::UiKind::{Console, Gui};
        assert_eq!(super::reload_options([]), (None, None));
        assert_eq!(super::reload_options(["--gui"]), (Some(Gui), None));
        assert_eq!(super::reload_options(["--console"]), (Some(Console), None));
        assert_eq!(super::reload_options(["--gui", "--console"]), (Some(Console), None), "the last one wins");
        assert_eq!(super::reload_options(["-g", "--gui"]), (Some(Gui), Some("-g".to_string())));
    }

    /// An attached GUI's `/reload --console` keeps its server, its --ssh and the rest.
    #[test]
    fn an_attached_clay_switches_interface_and_keeps_its_server() {
        use super::UiKind::{Console, Gui};
        use super::attached_switch_args as switch;
        assert_eq!(switch(args(&["--gui=mini:9000", "--ssh", "--conf=x"]), Console), args(&["--console=mini:9000", "--ssh", "--conf=x"]));
        assert_eq!(switch(args(&["--console=h"]), Gui), args(&["--gui=h"]));
        assert_eq!(switch(args(&["--web-gui=h/clay"]), Console), args(&["--console=h/clay"]));
        assert_eq!(switch(args(&["--web-gui=h"]), Gui), args(&["--web-gui=h"]), "already a GUI");
        assert_eq!(switch(args(&["--console=h"]), Console), args(&["--console=h"]));
    }

    #[test]
    fn a_terminal_reached_over_ssh_gets_the_console() {
        assert!(super::over_ssh(env(&[("SSH_CONNECTION", "10.0.0.2 5000 10.0.0.1 22")])));
        assert!(super::over_ssh(env(&[("SSH_CLIENT", "10.0.0.2 5000 22")])));
        assert!(super::over_ssh(env(&[("SSH_TTY", "/dev/pts/3")])));
        // The agent's variables are set in desktop sessions too.
        assert!(!super::over_ssh(env(&[("SSH_AUTH_SOCK", "/run/user/1000/keyring/ssh")])));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn display_names_become_the_places_an_x11_client_connects() {
        use super::X11Address::{Path, Socket, Tcp};
        use std::path::PathBuf;
        let tcp = |host: &str, port| Tcp(host.to_string(), port);
        assert_eq!(super::x11_addresses(":0"), vec![Socket(0), tcp("localhost", 6000)]);
        assert_eq!(super::x11_addresses(":1.0"), vec![Socket(1), tcp("localhost", 6001)]);
        assert_eq!(super::x11_addresses("unix:0"), vec![Socket(0)]);
        assert_eq!(super::x11_addresses("unix/:2"), vec![Socket(2)]);
        // X forwarding over SSH, and a display on another machine.
        assert_eq!(super::x11_addresses("localhost:10.0"), vec![tcp("localhost", 6010)]);
        assert_eq!(super::x11_addresses("tcp/xhost:3"), vec![tcp("xhost", 6003)]);
        assert_eq!(super::x11_addresses("/run/x.sock"), vec![Path(PathBuf::from("/run/x.sock")), Path(PathBuf::from("/run/x"))]);
        assert_eq!(super::x11_addresses("nonsense"), vec![]);
        assert_eq!(super::x11_addresses(":x"), vec![]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_display_is_a_name_in_the_runtime_dir_or_a_path() {
        use std::ffi::OsStr;
        use std::path::PathBuf;
        assert_eq!(super::wayland_socket(OsStr::new("wayland-0"), Some(OsStr::new("/run/user/1000"))), Some(PathBuf::from("/run/user/1000/wayland-0")));
        assert_eq!(super::wayland_socket(OsStr::new("/tmp/w.sock"), None), Some(PathBuf::from("/tmp/w.sock")));
        assert_eq!(super::wayland_socket(OsStr::new("wayland-0"), None), None);
    }

    /// A display counts only while something listens on it: a DISPLAY left behind in a
    /// tmux session after its X server ended gets the console.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_gui_opens_only_where_a_display_server_is_listening() {
        let dir = std::env::temp_dir().join(format!("clay-display-probe-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("display");
        let _ = std::fs::remove_file(&sock);
        let path = sock.to_str().unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert!(super::display_reachable(env(&[("WAYLAND_DISPLAY", path)])));
        assert!(super::display_reachable(env(&[("DISPLAY", path)])));
        // Wayland named but gone: no falling back to X11 (GPUI doesn't).
        assert!(!super::display_reachable(env(&[("WAYLAND_DISPLAY", "/nonexistent/wayland-9"), ("DISPLAY", path)])));
        drop(listener);
        let _ = std::fs::remove_file(&sock);
        assert!(!super::display_reachable(env(&[("DISPLAY", path)])));
        assert!(!super::display_reachable(env(&[])), "no display named");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_listener_on_a_port_is_found_in_netstat_whatever_the_language() {
        let netstat = "\r\nActive Connections\r\n\r\n  Proto  Local Address          Foreign Address        State           PID\r\n  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       1032\r\n  TCP    127.0.0.1:59000        127.0.0.1:9000         ESTABLISHED     77\r\n  TCP    0.0.0.0:9000           0.0.0.0:0              LISTENING       4808\r\n";
        assert_eq!(listener_pid(netstat, 9000), Some(4808));
        // Not :19000, not a connection whose far end is 9000.
        assert_eq!(listener_pid("  TCP    0.0.0.0:19000   0.0.0.0:0   LISTENING   5\n  TCP    10.0.0.2:5000   10.0.0.9:9000   ESTABLISHED   6\n", 9000), None);
        // The state column in another language, and IPv6.
        assert_eq!(listener_pid("  TCP    [::]:9000   [::]:0   ABH\u{fffd}REN   812\n", 9000), Some(812));
    }

    #[test]
    fn tasklist_csv_gives_the_image_name() {
        assert_eq!(tasklist_name("\"clay.exe\",\"4808\",\"Console\",\"1\",\"15,452 K\"\r\n").as_deref(), Some("clay.exe"));
        assert_eq!(tasklist_name("INFO: No tasks are running which match the specified criteria.\r\n"), None);
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn test_is_newer_version_basic() {
        assert!(is_newer_version("1.0.1", "1.0.0"));
        assert!(is_newer_version("1.1.0", "1.0.9"));
        assert!(is_newer_version("2.0.0", "1.9.9"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.1"));
    }

    #[test]
    fn test_is_newer_version_prerelease() {
        // Release is newer than a pre-release with the same base version
        assert!(is_newer_version("1.0.0", "1.0.0-beta"));
        assert!(!is_newer_version("1.0.0-alpha", "1.0.0"));
    }

    #[test]
    fn only_x_y_0_is_a_stable_version() {
        for v in ["1.8.0", "1.7.0", "2.0.0", "10.12.0"] {
            assert!(is_stable_version(v), "{v}");
        }
        for v in ["1.8.1", "1.7.39", "1.8.0-beta", "1.8", "1.8.0.0", "1.8.x", "", "v1.8.0", "1..0"] {
            assert!(!is_stable_version(v), "{v}");
        }
    }

    /// The user's rule (2026-11-23): every update takes the newest stable release unless
    /// `--newest`, which takes the highest version of either kind.
    #[test]
    fn an_update_picks_the_newest_stable_release_unless_newest_is_asked() {
        let rel = |tag: &str| serde_json::json!({ "tag_name": tag, "draft": false, "prerelease": false, "assets": [] });
        let tag = |r: Option<&serde_json::Value>| r.and_then(|r| r["tag_name"].as_str()).map(str::to_string);
        // GitHub lists by creation date; the choice must not depend on the order.
        let list = vec![rel("v1.8.3"), rel("v1.8.2"), rel("v1.8.0"), rel("v1.7.39"), rel("v1.7.0"), rel("v1.8.1")];
        assert_eq!(tag(pick_release(&list, false)).as_deref(), Some("v1.8.0"));
        assert_eq!(tag(pick_release(&list, true)).as_deref(), Some("v1.8.3"));
        let mut reversed = list.clone();
        reversed.reverse();
        assert_eq!(tag(pick_release(&reversed, false)).as_deref(), Some("v1.8.0"));
        assert_eq!(tag(pick_release(&reversed, true)).as_deref(), Some("v1.8.3"));

        // A new stable version is the newest of all until its first alpha.
        let list = vec![rel("v1.9.0"), rel("v1.8.7"), rel("v1.8.0")];
        assert_eq!(tag(pick_release(&list, false)).as_deref(), Some("v1.9.0"));
        assert_eq!(tag(pick_release(&list, true)).as_deref(), Some("v1.9.0"));

        // GitHub's own pre-release mark decides nothing: the version number does.
        let mut marked = rel("v1.8.0");
        marked["prerelease"] = serde_json::json!(true);
        assert_eq!(tag(pick_release(&[marked, rel("v1.7.39")], false)).as_deref(), Some("v1.8.0"));

        // Drafts, tags that are not versions, and a suffixed version (never stable).
        let mut draft = rel("v2.0.0");
        draft["draft"] = serde_json::json!(true);
        let list = vec![draft, rel("nightly"), rel("v3"), rel("1.9.0"), rel("v1.9.0-beta"), rel("v1.8.0")];
        assert_eq!(tag(pick_release(&list, false)).as_deref(), Some("v1.8.0"));
        assert_eq!(tag(pick_release(&list, true)).as_deref(), Some("v1.9.0-beta"));

        // Only alphas published: nothing stable to offer.
        let list = vec![rel("v1.8.2"), rel("v1.8.1")];
        assert_eq!(pick_release(&list, false), None);
        assert_eq!(tag(pick_release(&list, true)).as_deref(), Some("v1.8.2"));
        assert_eq!(pick_release(&[], true), None);
    }

    /// The Android app picks its release in Java (ReleasePick.java): the same table through
    /// both. The Java half needs a JDK, and says so where there is none.
    #[test]
    fn the_android_app_picks_the_same_release() {
        let table = include_str!("../tests/android/release-pick.txt");
        let mut cases = 0;
        for line in table.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            cases += 1;
            let w: Vec<&str> = line.split_whitespace().collect();
            if w[0] == "newer" {
                assert_eq!(is_newer_version(w[2], w[3]).to_string(), w[1], "{line}");
                continue;
            }
            let list: Vec<_> = w[2..].iter().map(|t| json!({ "tag_name": t.trim_start_matches('!'), "draft": t.starts_with('!') })).collect();
            let picked = pick_release(&list, w[0] == "newest").and_then(|r| r["tag_name"].as_str()).unwrap_or("-");
            assert_eq!(picked, w[1], "{line}");
        }
        assert!(cases > 15);

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let out = std::env::temp_dir().join(format!("clay-release-pick-{}", std::process::id()));
        let built = std::process::Command::new("javac").arg("-d").arg(&out)
            .arg(root.join("android/app/src/selfupdate/java/com/clay/mudclient/ReleasePick.java"))
            .arg(root.join("tests/android/ReleasePickTest.java"))
            .output();
        let Ok(built) = built else {
            println!("no javac here: ReleasePick.java not run");
            return;
        };
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let ran = std::process::Command::new("java").arg("-cp").arg(&out).arg("com.clay.mudclient.ReleasePickTest")
            .arg(root.join("tests/android/release-pick.txt")).output().expect("java");
        let _ = std::fs::remove_dir_all(&out);
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
        assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), format!("{cases} cases"));
    }

    // Simulate the asset-lookup logic from check_and_download_update to verify
    // the exact-match + fallback behaviour without making real HTTP requests.
    fn find_asset<'a>(assets: &'a serde_json::Value, asset_name: &str) -> Option<&'a serde_json::Value> {
        let arr = assets.as_array()?;
        // Exact match first
        arr.iter()
            .find(|a| a["name"].as_str() == Some(asset_name))
            .or_else(|| {
                // Fallback: platform-predicate match (mirrors is_platform_asset_candidate logic).
                // We test the fallback by checking names that end with .exe (Windows) or
                // contain "musl"/"gui"/"macos" (Linux/macOS).
                arr.iter().find(|a| {
                    a["name"].as_str().map(|n| {
                        n.ends_with(".exe") || n.contains("musl") || n.contains("gui")
                            || n.contains("macos") || n.contains("linux")
                    }).unwrap_or(false)
                })
            })
    }

    #[test]
    fn release_asset_for_each_platform() {
        let cases = [
            (("linux", "x86_64", true, false), Some("clay-linux-x86_64-musl")),
            (("linux", "x86_64", false, true), Some("clay-linux-x86_64-gui")),
            (("linux", "x86_64", false, false), Some("clay-linux-x86_64-gui")),
            (("linux", "aarch64", true, false), Some("clay-linux-aarch64-musl")),
            (("linux", "aarch64", false, false), Some("clay-linux-aarch64-musl")),
            // The ARM64 asset has no GUI: updating into it would lose this build's.
            (("linux", "aarch64", false, true), None),
            (("linux", "arm", true, false), None),
            (("linux", "riscv64", true, false), None),
            (("macos", "x86_64", false, true), Some("clay-macos-universal")),
            (("macos", "aarch64", false, true), Some("clay-macos-universal")),
            (("windows", "x86_64", false, true), Some("clay-windows-x86_64.exe")),
            (("freebsd", "x86_64", false, false), None),
        ];
        for ((os, arch, musl, gui), want) in cases {
            assert_eq!(release_asset_for(os, arch, musl, gui), want, "{os}/{arch} musl={musl} gui={gui}");
        }
    }

    /// Every asset `/update` can ask for is one the release skill uploads (its Step 8
    /// `gh release create`), so a rename on either side fails here, not at a user's update.
    /// An alpha must be published as a GitHub pre-release: every Clay up to 1.7.x asks
    /// GitHub for its "latest release" (the newest one without that mark), and so do the
    /// README's download links. The release skill carries the rule (and so does the local,
    /// untracked `release.sh`, which a test can't read: it isn't in the repository).
    #[test]
    fn the_release_tools_publish_an_alpha_as_a_pre_release() {
        let skill = include_str!("../.claude/skills/release/SKILL.md");
        assert!(skill.contains("KIND_FLAG=--prerelease || KIND_FLAG=--latest"), "Step 8 picks the flag by the version's kind");
        assert!(skill.contains("gh release create vX.Y.Z $KIND_FLAG"), "and creates the release with it");
        assert!(skill.contains("releases/latest --jq .tag_name"), "and checks what GitHub calls the latest");
        // The README's links are the stable release's, by GitHub's own "latest".
        let readme = include_str!("../README.md");
        assert!(readme.contains("releases/latest/download/clay-linux-x86_64-musl"));
    }

    #[test]
    fn every_update_asset_is_released() {
        let skill = include_str!("../.claude/skills/release/SKILL.md");
        for (os, arch, musl, gui) in [
            ("linux", "x86_64", true, false), ("linux", "x86_64", false, true),
            ("linux", "aarch64", true, false), ("macos", "aarch64", false, true),
            ("windows", "x86_64", false, true),
        ] {
            let name = release_asset_for(os, arch, musl, gui).unwrap();
            assert!(skill.contains(&format!("#{name}")), "the release skill uploads no {name}");
        }
    }

    #[test]
    fn test_asset_exact_match_windows() {
        let assets = json!([
            {"name": "clay-linux-x86_64-musl"},
            {"name": "clay-linux-x86_64-gui"},
            {"name": "clay-windows-x86_64.exe"},
            {"name": "clay-macos-universal"},
            {"name": "clay-android.apk"},
        ]);
        let found = find_asset(&assets, "clay-windows-x86_64.exe");
        assert_eq!(found.and_then(|a| a["name"].as_str()), Some("clay-windows-x86_64.exe"));
    }

    #[test]
    fn test_asset_exact_match_linux_musl() {
        let assets = json!([
            {"name": "clay-linux-x86_64-musl"},
            {"name": "clay-linux-x86_64-gui"},
            {"name": "clay-windows-x86_64.exe"},
            {"name": "clay-macos-universal"},
        ]);
        let found = find_asset(&assets, "clay-linux-x86_64-musl");
        assert_eq!(found.and_then(|a| a["name"].as_str()), Some("clay-linux-x86_64-musl"));
    }

    #[test]
    fn test_asset_exact_match_macos() {
        let assets = json!([
            {"name": "clay-linux-x86_64-musl"},
            {"name": "clay-macos-universal"},
            {"name": "clay-windows-x86_64.exe"},
        ]);
        let found = find_asset(&assets, "clay-macos-universal");
        assert_eq!(found.and_then(|a| a["name"].as_str()), Some("clay-macos-universal"));
    }

    #[test]
    fn test_asset_not_found_produces_available_list() {
        // Simulate the error-path: no match at all
        let assets = json!([
            {"name": "clay-linux-x86_64-musl"},
            {"name": "clay-macos-universal"},
        ]);
        let arr = assets.as_array().unwrap();
        let found = arr.iter().find(|a| a["name"].as_str() == Some("clay-unknown-platform"));
        assert!(found.is_none(), "Should not find an asset for unknown platform");
        // Verify the error message would include the available names
        let available: Vec<&str> = arr.iter().filter_map(|a| a["name"].as_str()).collect();
        let err = format!("No binary for this platform (clay-unknown-platform) in release. Available: [{}]",
            available.join(", "));
        assert!(err.contains("clay-linux-x86_64-musl"));
        assert!(err.contains("clay-macos-universal"));
    }

    #[test]
    fn test_asset_fallback_for_old_exe_name() {
        // Simulate a release that still uses the old "clay.exe" name instead of
        // "clay-windows-x86_64.exe". The fallback predicate should still find it.
        let assets = json!([
            {"name": "clay.exe"},   // old name
            {"name": "clay-macos-universal"},
        ]);
        // Exact match for the new name fails, but fallback (.exe predicate) succeeds
        let found = find_asset(&assets, "clay-windows-x86_64.exe");
        assert_eq!(found.and_then(|a| a["name"].as_str()), Some("clay.exe"),
            "Fallback should pick up old clay.exe even when exact name changed");
    }

    // -----------------------------------------------------------------
    // Self-update install (install_update_at / update_staging_path)
    //
    // Regression coverage for the "Text file busy" / "Invalid cross-device
    // link" bug: staging used to go to std::env::temp_dir() (often a
    // different filesystem than the install dir, e.g. tmpfs /tmp vs an ext4
    // root), so the final rename hit EXDEV, and the fs::copy fallback then
    // hit ETXTBSY trying to truncate a running executable in place.
    // -----------------------------------------------------------------

    /// Scratch directory for these tests, isolated per-test-run by pid so
    /// concurrent `cargo test` runs never collide.
    fn install_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clay-test-install-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(not(target_os = "android"))]  // self-update fns are not(android); test must match (pre-existing gap, enables `cargo test` on Termux)
    #[test]
    fn test_update_staging_path_same_dir_as_exe() {
        // The regression guard: staging must share a filesystem with the
        // target executable, which in practice means "same directory".
        let (exe_path, _) = get_executable_path().expect("current test binary must resolve");
        let staged = update_staging_path("9.9.9").expect("staging path should resolve");
        assert_eq!(staged.parent(), exe_path.parent(),
            "staged file must be in the same directory as the running executable, \
             not a separate temp filesystem (this is the EXDEV regression)");
        assert!(staged.file_name().unwrap().to_string_lossy().starts_with('.'),
            "staging name should be dot-hidden");
    }

    #[cfg(not(target_os = "android"))]  // self-update fns are not(android); test must match (pre-existing gap, enables `cargo test` on Termux)
    #[test]
    fn test_install_update_at_replaces_target() {
        let dir = install_test_dir("replace");
        let exe = dir.join("clay");
        let staged = dir.join(".clay-update-staged");
        std::fs::write(&exe, b"old binary contents").unwrap();
        std::fs::write(&staged, b"new binary contents").unwrap();

        install_update_at(&staged, &exe).expect("install should succeed");

        assert_eq!(std::fs::read(&exe).unwrap(), b"new binary contents");
        assert!(!staged.exists(), "staged file must be gone after a successful install");
        assert!(!old_exe_path(&exe).exists(), "no .old file should remain after success");

        #[cfg(all(unix, not(target_os = "android")))]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&exe).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "installed binary should be executable");
        }
    }

    #[cfg(all(unix, not(target_os = "android")))]
    #[test]
    fn test_install_update_at_rolls_back_on_failure() {
        // Force the second rename (temp -> exe) to fail by making the
        // directory read-only after the rename-aside step would normally
        // succeed. Simplest reliable way: make exe's parent dir read-only,
        // which blocks the rename(2) that would remove/replace the `exe`
        // directory entry (rename requires write permission on both parent
        // directories involved).
        let dir = install_test_dir("rollback");
        let exe = dir.join("clay");
        let staged = dir.join(".clay-update-staged");
        std::fs::write(&exe, b"original contents").unwrap();
        std::fs::write(&staged, b"new contents").unwrap();

        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = install_update_at(&staged, &exe);

        // Restore write access so the test harness can clean up regardless of
        // outcome, before asserting (an assert failure must not leave a
        // read-only dir behind for the next run).
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(result.is_err(), "install should fail when the directory is read-only");
        assert_eq!(std::fs::read(&exe).unwrap(), b"original contents",
            "original executable must be restored intact on failure");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_os = "android"))]  // self-update fns are not(android); test must match (pre-existing gap, enables `cargo test` on Termux)
    #[test]
    fn test_old_exe_path_appends_not_replaces_extension() {
        // Regression guard for the with_extension() footgun: with_extension
        // would turn "clay.1.4.3" into "clay.1.4.old", silently losing part
        // of the name. Appending ".old" to the whole path avoids that.
        let versioned = PathBuf::from("/opt/clay/clay.1.4.3");
        assert_eq!(old_exe_path(&versioned), PathBuf::from("/opt/clay/clay.1.4.3.old"));

        let windows_style = PathBuf::from(r"C:\Users\adrick\clay\clay.exe");
        assert_eq!(old_exe_path(&windows_style), PathBuf::from(r"C:\Users\adrick\clay\clay.exe.old"));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn a_running_old_exe_is_stepped_over_not_replaced() {
        // Windows can't remove an exe something still runs from; a directory in its
        // place can't be removed either, which stands in for it here.
        let dir = install_test_dir("old-in-use");
        let exe = dir.join("clay.exe");
        let old = old_exe_path(&exe);
        // A leftover nobody runs from is cleared and reused.
        std::fs::write(&old, b"stale").unwrap();
        assert_eq!(free_old_exe_path(&exe), old);
        assert!(!old.exists());
        // One in use: the next name, clearing a stale one there too.
        std::fs::create_dir(&old).unwrap();
        let first = dir.join("clay.exe.old.1");
        std::fs::write(&first, b"stale").unwrap();
        assert_eq!(free_old_exe_path(&exe), first);
        assert!(!first.exists());
        std::fs::create_dir(&first).unwrap();
        assert_eq!(free_old_exe_path(&exe), dir.join("clay.exe.old.2"));
        // Start-up cleanup sweeps every name it may have used.
        std::fs::write(dir.join("clay.exe.old.3"), b"x").unwrap();
        for p in old_exe_paths(&exe) {
            let _ = std::fs::remove_file(&p);
        }
        assert!(!dir.join("clay.exe.old.3").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_staging_create_new_refuses_existing_path() {
        // Guards the O_EXCL behavior the writability pre-check and final
        // write both rely on: create_new() must refuse a path that already
        // exists rather than silently truncating/following it.
        let dir = install_test_dir("excl");
        let path = dir.join("already-here");
        std::fs::write(&path, b"pre-existing").unwrap();

        let result = std::fs::OpenOptions::new().write(true).create_new(true).open(&path);
        assert!(result.is_err(), "create_new must refuse a pre-existing file");
        assert_eq!(std::fs::read(&path).unwrap(), b"pre-existing",
            "the pre-existing file must be untouched");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------
    // TOFU certificate pinning (danger module)
    // -----------------------------------------------------------------

    #[test]
    fn test_sha256_hex_known_vector() {
        // SHA-256("") = e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
        assert_eq!(
            danger::sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        // SHA-256("abc") is a standard NIST test vector
        assert_eq!(
            danger::sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn test_check_pin_first_connect_then_match_then_mismatch() {
        let host = "clay-test-platform-danger.invalid:1234";
        crate::persistence::remove_pin(host);

        // First connect: silent pin
        assert!(danger::check_pin(host, "fingerprint-a").is_ok());
        assert_eq!(crate::persistence::get_pin(host), Some("fingerprint-a".to_string()));
        // No mismatch should have been recorded for a first connect
        assert!(danger::take_cert_mismatch().is_none());

        // Same fingerprint again: still ok, no mismatch recorded
        assert!(danger::check_pin(host, "fingerprint-a").is_ok());
        assert!(danger::take_cert_mismatch().is_none());

        // Different fingerprint: blocked, and mismatch details recorded
        assert!(danger::check_pin(host, "fingerprint-b").is_err());
        let mismatch = danger::take_cert_mismatch().expect("mismatch should be recorded");
        assert_eq!(mismatch.host, host);
        assert_eq!(mismatch.old_fingerprint, "fingerprint-a");
        assert_eq!(mismatch.new_fingerprint, "fingerprint-b");

        // take_cert_mismatch() clears the slot
        assert!(danger::take_cert_mismatch().is_none());

        // The old pin is still what's stored — a mismatch does NOT auto-replace the pin
        assert_eq!(crate::persistence::get_pin(host), Some("fingerprint-a".to_string()));

        crate::persistence::remove_pin(host);
    }

    #[test]
    fn test_tofu_verifier_supported_schemes_nonempty() {
        use rustls::client::danger::ServerCertVerifier;
        let verifier = danger_rustls::TofuVerifier::new("unused:0".to_string());
        assert!(!verifier.supported_verify_schemes().is_empty());
    }

    /// End-to-end proof that `TofuVerifier` (a) pins silently on first connect,
    /// (b) blocks and records a mismatch when a *different* certificate is
    /// presented later, and — most importantly — (c) still rejects a connection
    /// where the server replays the *exact* pinned certificate bytes but signs
    /// the handshake with a different private key (i.e. doesn't actually possess
    /// the certificate's private key). (c) is what proves
    /// `verify_tls12_signature`/`verify_tls13_signature` perform real
    /// verification instead of the old `assertion()` rubber-stamp — a bare
    /// fingerprint check alone would NOT catch this, since certificates are
    /// public and sent in the clear during the handshake.
    #[tokio::test]
    async fn test_tofu_full_handshake_pin_then_mismatch_then_key_replay_fails() {
        use rcgen::{CertificateParams, KeyPair};
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
        use tokio::net::TcpListener;

        fn make_cert() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
            let key_pair = KeyPair::generate().unwrap();
            let params = CertificateParams::new(vec!["127.0.0.1".to_string(), "localhost".to_string()]).unwrap();
            let cert = params.self_signed(&key_pair).unwrap();
            let cert_der = cert.der().clone();
            let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der()));
            (cert_der, key_der)
        }

        // A `ResolvesServerCert` that always hands back a fixed (cert, key) pair,
        // used instead of `ServerConfig::builder().with_single_cert(...)` below.
        // rustls (since 0.23) has `with_single_cert` call `CertifiedKey::keys_match()`
        // internally and refuse to build a config for a cert/key pair that doesn't
        // match — which is exactly the mismatched pair step 3 of this test needs to
        // construct, to prove the *handshake* (not config construction) is what
        // rejects a replayed certificate signed by the wrong key. Building the
        // `CertifiedKey` directly skips that sanity check, so the mismatched config
        // still builds and the rejection has to come from the TLS signature
        // verification this test is actually exercising.
        #[derive(Debug)]
        struct FixedResolver(std::sync::Arc<rustls::sign::CertifiedKey>);
        impl rustls::server::ResolvesServerCert for FixedResolver {
            fn resolve(&self, _client_hello: rustls::server::ClientHello<'_>) -> Option<std::sync::Arc<rustls::sign::CertifiedKey>> {
                Some(self.0.clone())
            }
        }

        async fn run_one_shot_server(cert: CertificateDer<'static>, key: PrivateKeyDer<'static>, listener: TcpListener) {
            let provider = danger_rustls::crypto_provider().clone();
            let signing_key = provider
                .key_provider
                .load_private_key(key)
                .expect("load private key (test-generated PKCS8 key)");
            let certified_key = std::sync::Arc::new(rustls::sign::CertifiedKey::new(vec![cert], signing_key));
            let config = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_cert_resolver(std::sync::Arc::new(FixedResolver(certified_key)));
            let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
            if let Ok((stream, _)) = listener.accept().await {
                // We only care whether the handshake itself completes; drop the result.
                let _ = acceptor.accept(stream).await;
            }
        }

        async fn try_client_connect(addr: std::net::SocketAddr, host_port_key: &str) -> Result<(), String> {
            let config = danger_rustls::client_config(host_port_key.to_string());
            let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
            let tcp = tokio::net::TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
            let server_name = ServerName::try_from("127.0.0.1").unwrap();
            connector.connect(server_name, tcp).await.map(|_| ()).map_err(|e| e.to_string())
        }

        // Distinct host_port_key from any real pin a developer might have, and
        // deliberately decoupled from the actual (ephemeral, per-listener) TCP
        // port — the pin store keys purely on this string.
        let host_port_key = "clay-tofu-integration-test.invalid:0";
        crate::persistence::remove_pin(host_port_key);

        // --- 1. First connect (correct cert+key pair): silent pin, handshake succeeds ---
        let (cert_a, key_a) = make_cert();
        let fp_a = danger::sha256_hex(cert_a.as_ref());
        let listener_a = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_a = listener_a.local_addr().unwrap();
        let server_a = tokio::spawn(run_one_shot_server(cert_a.clone(), key_a, listener_a));
        let result_a = try_client_connect(addr_a, host_port_key).await;
        let _ = server_a.await;
        assert!(result_a.is_ok(), "first connect with a correctly-signed cert should succeed: {:?}", result_a);
        assert_eq!(crate::persistence::get_pin(host_port_key), Some(fp_a.clone()), "first connect should pin silently");
        assert!(danger::take_cert_mismatch().is_none(), "no mismatch should be recorded on first connect");

        // --- 2. Reconnect with a DIFFERENT (but correctly signed) cert: blocked + mismatch surfaced ---
        let (cert_b, key_b) = make_cert();
        let fp_b = danger::sha256_hex(cert_b.as_ref());
        assert_ne!(fp_a, fp_b);
        let listener_b = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_b = listener_b.local_addr().unwrap();
        let server_b = tokio::spawn(run_one_shot_server(cert_b.clone(), key_b, listener_b));
        let result_b = try_client_connect(addr_b, host_port_key).await;
        let _ = server_b.await;
        assert!(result_b.is_err(), "reconnect with a DIFFERENT certificate must be blocked");
        let mismatch = danger::take_cert_mismatch().expect("mismatch should be recorded for a changed cert");
        assert_eq!(mismatch.host, host_port_key);
        assert_eq!(mismatch.old_fingerprint, fp_a);
        assert_eq!(mismatch.new_fingerprint, fp_b);
        assert_eq!(crate::persistence::get_pin(host_port_key), Some(fp_a.clone()), "a mismatch must NOT auto-replace the pin");

        // --- 3. THE CRITICAL CHECK: replay the pinned cert_a bytes signed with a
        //        DIFFERENT private key (key_c) — simulating an attacker who
        //        captured cert_a's public bytes off the wire (certs are sent
        //        unencrypted during the handshake) but does not possess key_a.
        //        The fingerprint check alone would PASS here (it's the same
        //        cert_a bytes as the pin) — only real signature verification
        //        catches this.
        let (_cert_c_unused, key_c) = make_cert();
        let listener_c = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_c = listener_c.local_addr().unwrap();
        let server_c = tokio::spawn(run_one_shot_server(cert_a.clone(), key_c, listener_c));
        let result_c = try_client_connect(addr_c, host_port_key).await;
        let _ = server_c.await;
        assert!(
            result_c.is_err(),
            "presenting the pinned certificate without its matching private key must still fail the handshake"
        );
        // Crucially, this must fail via signature verification, not the pin
        // comparison — cert_a's fingerprint matches the existing pin exactly, so
        // no CertMismatch should be recorded for this attempt.
        assert!(
            danger::take_cert_mismatch().is_none(),
            "the key-replay rejection must come from signature verification, not a fingerprint mismatch"
        );
        assert_eq!(crate::persistence::get_pin(host_port_key), Some(fp_a), "pin must remain unchanged");

        crate::persistence::remove_pin(host_port_key);
    }
}
