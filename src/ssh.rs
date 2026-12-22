//! SSH transport for `--console`/`--gui`/`--web-gui=<target> --ssh` and, on Android, the
//! `--ssh-proxy` headless subprocess mode launched by `SshProxyManager.java`.
//!
//! Over SSH a client reaches Clay only through the server's SSH Pipe (src/sshpipe.rs,
//! user ruling 2026-12-03: "When the clay uses the ssh port, it will now only support
//! using the named pipe"): an exec channel runs the launcher the server wrote
//! (`clay --ssh-bridge`) as the SSH user, which opens the server's own-account socket or
//! named pipe, and the WebSocket runs over that channel with the peer login - no Clay
//! password. A server without the pipe (switched off, a `clay_multi`/`clay_web` server,
//! an SSH user other than the one running Clay) is not reachable over SSH; Direct (the
//! Clay port and its password) is the way to it. Callers speak plain `ws://` over the
//! channel, never `wss://`: SSH already provides confidentiality and integrity.

use std::io;

// Everything below that actually needs the `russh` crate (the tunnel type, host-key
// handler, and connect/auth logic) is gated on `ssh-transport` - see the plain-string
// `SshTarget`/`SshCredentials`/`AuthContext`/`SshError` types just below, which have
// no russh dependency and stay available either way so callers (`main.rs`,
// `remote_client.rs`, `webview_gui.rs`) can parse a target and only need to guard the
// actual `establish_tunnel` call site, mirroring how this codebase already gates
// `connect_wss` in `remote_client.rs`.
#[cfg(feature = "ssh-transport")]
use std::path::PathBuf;
#[cfg(feature = "ssh-transport")]
use std::pin::Pin;
#[cfg(feature = "ssh-transport")]
use std::sync::Arc;
#[cfg(feature = "ssh-transport")]
use std::task::{Context, Poll};

#[cfg(feature = "ssh-transport")]
use russh::client::{self, Handle};
#[cfg(feature = "ssh-transport")]
use russh::keys::{self, PrivateKey};
#[cfg(feature = "ssh-transport")]
use russh::ChannelStream;
#[cfg(feature = "ssh-transport")]
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[cfg(feature = "ssh-transport")]
use crate::platform;

/// Parsed `[user@]host[:ssh_port]` target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshTarget {
    pub user: String,
    pub host: String,
    pub ssh_port: u16,
}

impl SshTarget {
    /// `user@host:ssh_port`, the spelling a command line takes back.
    pub fn spec(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.ssh_port)
    }
}

/// SSH-layer credentials to try, in order: an explicit key (if provided), the agent (if
/// `use_agent`), the default key files (if `try_default_key_files`), then a password.
/// A desktop client's come from [`SshCredentials::for_target`]: what the Remote Server
/// page saved for that SSH login, or a password typed in this run. Android's
/// `--ssh-proxy` mode has no `~/.ssh` or agent, so it sets `try_default_key_files =
/// false` and supplies `key_pem`/`password` from what the user entered in Connection
/// Settings (or typed when asked).
#[derive(Clone, Default)]
pub struct SshCredentials {
    pub use_agent: bool,
    pub try_default_key_files: bool,
    /// PEM-encoded private key text (pasted on the Remote Server page or in the app).
    pub key_pem: Option<String>,
    pub key_passphrase: Option<String>,
    pub password: Option<String>,
}

impl std::fmt::Debug for SshCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshCredentials")
            .field("use_agent", &self.use_agent)
            .field("try_default_key_files", &self.try_default_key_files)
            .field("key_pem", &self.key_pem.is_some())
            .field("key_passphrase", &self.key_passphrase.is_some())
            .field("password", &self.password.is_some())
            .finish()
    }
}

impl SshCredentials {
    /// Agent + the standard `~/.ssh/id_*` files, matching normal `ssh` behavior.
    pub fn desktop_default() -> Self {
        Self {
            use_agent: true,
            try_default_key_files: true,
            key_pem: None,
            key_passphrase: None,
            password: None,
        }
    }

    /// A typed password alone: the keys were tried on that server already and failed.
    pub fn typed(password: String) -> Self {
        Self { password: Some(password), ..Self::default() }
    }

    /// What a desktop client logs in to `target` with (user request 2026-12-12): a
    /// password typed for it in this run, or handed over by the Clay this one replaced;
    /// else what the Remote Server page saved for this SSH login - a pasted key (then
    /// ssh-agent and `~/.ssh` are not used), its passphrase, the account's password - with
    /// ssh-agent and `~/.ssh/id_*` when no key is saved.
    pub fn for_target(target: &SshTarget) -> Self {
        if let Some(password) = typed_password_for(target) {
            return Self::typed(password);
        }
        let saved = crate::clientconf::ClientConf::load().ssh_login(target).unwrap_or_default();
        let some = |s: String| Some(s).filter(|s| !s.is_empty());
        let key_pem = some(saved.key).map(|k| format!("{k}\n"));
        let has_key = key_pem.is_some();
        Self {
            use_agent: !has_key,
            try_default_key_files: !has_key,
            key_pem,
            key_passphrase: some(saved.key_passphrase),
            password: some(saved.password),
        }
    }
}

/// The SSH password typed in this run (or handed over by the Clay this one replaced),
/// with the SSH login it is for (`clientconf::ssh_key`): kept in memory until Clay quits,
/// handed to a restarted Clay ([`hand_to_successor`]), never written (user ruling
/// 2026-12-12).
static TYPED_PASSWORD: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// Tests that set [`TYPED_PASSWORD`] hold this (one process, many tests).
#[cfg(test)]
pub(crate) static TYPED_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Keep `password`, typed for `target`, for this run.
pub fn remember_typed_password(target: &SshTarget, password: &str) {
    if let Ok(mut kept) = TYPED_PASSWORD.lock() {
        *kept = Some((crate::clientconf::ssh_key(target), password.to_string()));
    }
}

/// The password typed (or handed over) for `target` in this run.
fn typed_password_for(target: &SshTarget) -> Option<String> {
    let kept = TYPED_PASSWORD.lock().ok()?;
    kept.as_ref().filter(|(login, _)| *login == crate::clientconf::ssh_key(target)).map(|(_, p)| p.clone())
}

/// Where a restarted Clay finds the typed SSH password: `<fd>:<login>` on Unix (the
/// password is in an inherited pipe: a variable removed at start stays readable in
/// `/proc/<pid>/environ`), `<login>\n<password>` on Windows.
pub const HANDED_ENV: &str = "CLAY_SSH_HANDED";

/// Hands the typed SSH password to a successor started with `cmd`, if `args` keep
/// `--ssh` (the same SSH login comes back). Drop the returned value once the successor is
/// started or the start failed: it closes this process's copy of the pipe. Call it at
/// every restart of a client (`/reload`, `/update`, an interface switch, a crash
/// restart), beside `keptwindow::pass_to_successor`.
pub fn hand_to_successor(cmd: &mut std::process::Command, args: &[String]) -> HandedPassword {
    let none = HandedPassword { #[cfg(unix)] fd: None };
    if !args.iter().any(|a| a == "--ssh") {
        return none;
    }
    // try_lock: a crash restart calls this from the panic hook.
    let Some((login, password)) = TYPED_PASSWORD.try_lock().ok().and_then(|k| k.clone()) else { return none };
    if password.len() > 4096 {
        return none;
    }
    #[cfg(unix)]
    {
        let mut fds = [0i32; 2];
        // SAFETY: pipe() fills the two descriptors; neither is close-on-exec, so the
        // read end reaches the successor.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return none;
        }
        let bytes = password.as_bytes();
        // SAFETY: the write end is ours; the password fits the pipe's buffer (4 KiB cap).
        let written = unsafe { libc::write(fds[1], bytes.as_ptr().cast(), bytes.len()) };
        unsafe { libc::close(fds[1]) };
        if written != bytes.len() as isize {
            unsafe { libc::close(fds[0]) };
            return none;
        }
        cmd.env(HANDED_ENV, format!("{}:{login}", fds[0]));
        HandedPassword { fd: Some(fds[0]) }
    }
    #[cfg(not(unix))]
    {
        cmd.env(HANDED_ENV, format!("{login}\n{password}"));
        none
    }
}

/// This process's copy of a handed password's pipe, closed when dropped.
pub struct HandedPassword {
    #[cfg(unix)]
    fd: Option<i32>,
}

impl Drop for HandedPassword {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(fd) = self.fd.take() {
            // SAFETY: the read end hand_to_successor opened and nothing else owns.
            unsafe { libc::close(fd) };
        }
    }
}

/// At start: take a password the Clay this one replaced handed over, and remove the
/// variable so nothing this Clay starts inherits it.
pub fn take_handed_password() {
    let Ok(value) = std::env::var(HANDED_ENV) else { return };
    std::env::remove_var(HANDED_ENV);
    take_handed_from(&value);
}

/// [`take_handed_password`]'s half that reads the variable's value.
fn take_handed_from(value: &str) {
    #[cfg(unix)]
    {
        let Some((fd, login)) = value.split_once(':') else { return };
        let Ok(fd) = fd.parse::<i32>() else { return };
        if fd <= 2 {
            return;
        }
        // SAFETY: fstat/fcntl/read on a descriptor number; only a pipe is read, without
        // blocking (the password was written before this process started), then closed.
        unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd, &mut st) != 0 {
                return;
            }
            // mode_t is u16 on 32-bit Android (Termux armv7), where st_mode is u32.
            #[allow(clippy::unnecessary_cast)]
            let is_fifo = (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFIFO as u32;
            if !is_fifo {
                return;
            }
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            let mut buf = vec![0u8; 4097];
            let mut got = 0usize;
            while got < buf.len() {
                let n = libc::read(fd, buf[got..].as_mut_ptr().cast(), buf.len() - got);
                if n <= 0 {
                    break;
                }
                got += n as usize;
            }
            libc::close(fd);
            buf.truncate(got);
            if let Ok(password) = String::from_utf8(buf) {
                if !password.is_empty() && password.len() <= 4096 {
                    if let Ok(mut kept) = TYPED_PASSWORD.lock() {
                        *kept = Some((login.to_string(), password));
                    }
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        if let Some((login, password)) = value.split_once('\n') {
            if !password.is_empty() {
                if let Ok(mut kept) = TYPED_PASSWORD.lock() {
                    *kept = Some((login.to_string(), password.to_string()));
                }
            }
        }
    }
}

/// Read a secret on the terminal without showing it (a password, a key's passphrase):
/// Enter takes it; Esc, Ctrl+C and Ctrl+D cancel (`None`), as does a stdin that isn't a
/// terminal. Only before a console's screen is up or where a GUI has no window yet
/// (CLAUDE.md's no-stderr rule).
pub fn read_secret(prompt: &str) -> Option<String> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use std::io::{IsTerminal, Write};
    if !io::stdin().is_terminal() {
        return None;
    }
    struct Raw;
    impl Drop for Raw {
        fn drop(&mut self) {
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }
    eprint!("{prompt}");
    let _ = io::stderr().flush();
    crossterm::terminal::enable_raw_mode().ok()?;
    let raw = Raw;
    let mut secret = String::new();
    let answer = loop {
        match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    KeyCode::Enter => break Some(std::mem::take(&mut secret)),
                    KeyCode::Esc => break None,
                    KeyCode::Char('c' | 'd') if ctrl => break None,
                    KeyCode::Char('u') if ctrl => secret.clear(),
                    KeyCode::Backspace => {
                        secret.pop();
                    }
                    KeyCode::Char(c) if !ctrl => secret.push(c),
                    _ => {}
                }
            }
            Ok(Event::Paste(text)) => secret.push_str(text.trim_end_matches(['\r', '\n'])),
            Ok(_) => {}
            Err(_) => break None,
        }
    };
    drop(raw);
    eprint!("\r\n");
    answer
}

/// Whether the caller can prompt on stdio for a key passphrase. The console
/// client runs this before its TUI is initialized, so a plain-terminal prompt is
/// safe there (see CLAUDE.md's no-`println!`-after-TUI-init rule). The headless
/// Android `--ssh-proxy` subprocess, a re-login while running and a GUI without a
/// terminal have none and must fail closed instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuthContext {
    InteractiveTerminal,
    NonInteractive,
}

#[derive(Debug)]
pub enum SshError {
    /// TCP connect to `ssh_port` failed - wrong host/port/firewall.
    Connect(io::Error),
    /// SSH protocol handshake failed after the TCP connect succeeded.
    Handshake(String),
    /// The remote host's SSH host key doesn't match the pinned fingerprint.
    HostKeyMismatch { host_port: String, old: String, new: String },
    /// No usable credential authenticated, and asking for a password won't help: the
    /// server takes only keys, or asks for more than a password.
    Auth(String),
    /// No key was accepted, no password was given, and the server takes one: ask for it.
    /// `new_host_key` is the host's `SHA256:` fingerprint when this connection pinned it
    /// first (shown with the question: a password is worth stealing on a first connect).
    PasswordNeeded { new_host_key: Option<String> },
    /// The password given was refused: ask again.
    PasswordRefused { new_host_key: Option<String> },
    /// SSH itself is fine, but the server's SSH Pipe can't be opened: it is switched off,
    /// Clay isn't running there, or the SSH user isn't the account running it.
    NoPipe(String),
    Other(String),
}

impl SshError {
    /// Whether asking for the SSH password is the way on.
    pub fn wants_password(&self) -> bool {
        matches!(self, SshError::PasswordNeeded { .. } | SshError::PasswordRefused { .. })
    }

    /// The host's fingerprint when this connection was the first to see it.
    pub fn new_host_key(&self) -> Option<&str> {
        match self {
            SshError::PasswordNeeded { new_host_key } | SshError::PasswordRefused { new_host_key } => new_host_key.as_deref(),
            _ => None,
        }
    }
}

/// The line shown with a password question for a host seen the first time.
pub fn new_host_line(fingerprint: &str) -> String {
    format!("First connection to this host. Its key's fingerprint is {fingerprint}; check it before sending a password.")
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&render_ssh_error(self))
    }
}

impl std::error::Error for SshError {}

#[cfg(feature = "ssh-transport")]
impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        SshError::Handshake(e.to_string())
    }
}

/// Render an [`SshError`] as a user-facing message. Each variant is worded so a
/// user can tell *what layer* failed (SSH transport vs. the Clay daemon on the
/// other end of the tunnel) and what to do about it.
pub fn render_ssh_error(e: &SshError) -> String {
    match e {
        SshError::Connect(io_err) => {
            format!("Could not reach the SSH server: {io_err}")
        }
        SshError::Handshake(msg) => {
            format!("SSH handshake failed: {msg}")
        }
        SshError::HostKeyMismatch { host_port, old, new } => {
            format!(
                "*** SSH HOST KEY FOR {host_port} HAS CHANGED ***\n  old fingerprint: {old}\n  new fingerprint: {new}\n\
                 This could mean the server was reinstalled, or that someone is intercepting your connection."
            )
        }
        SshError::Auth(msg) => {
            format!(
                "SSH authentication failed: {msg}. Clay tries the Remote Server page's SSH Private \
                 Key, or ssh-agent and ~/.ssh/id_ed25519, id_ecdsa, id_rsa when none is saved, then \
                 its SSH Password."
            )
        }
        SshError::PasswordNeeded { .. } => {
            "SSH needs a password: no key was accepted and no SSH Password is saved (Settings > Remote).".to_string()
        }
        SshError::PasswordRefused { .. } => "SSH refused the password.".to_string(),
        SshError::NoPipe(msg) => {
            format!(
                "SSH connected, but there is no SSH Pipe there ({msg}). Turn on Settings > Web > \
                 SSH Pipe in the Clay on that machine and log in as the account that runs it; \
                 to use Clay's port and password instead, connect Direct (without --ssh)."
            )
        }
        SshError::Other(msg) => msg.clone(),
    }
}

/// A live, authenticated SSH session, cheaply cloneable (an `Arc` around the
/// underlying `Handle`) so any number of pipe channels can be opened over the same
/// login - the Android `--ssh-proxy` mode accepts many local connections over one SSH
/// login and every client opens a new channel at each reconnect ([`SshLink`]).
#[cfg(feature = "ssh-transport")]
#[derive(Clone)]
pub struct SshSession {
    handle: Arc<Handle<TofuHandler>>,
}

#[cfg(feature = "ssh-transport")]
impl SshSession {
    /// Open the server's SSH Pipe (src/sshpipe.rs): run its launcher as the logged-in
    /// user - the Unix one, then the Windows one - and read up to the bridge's hello. The
    /// channel is then a connection the server's operating system vouched for, whose
    /// `ServerHello.peer_login` this client honours.
    pub async fn open_pipe(&self) -> Result<SshTunnel, SshError> {
        let mut why = String::new();
        for launcher in crate::sshpipe::LAUNCHERS {
            match self.try_pipe(launcher).await {
                Ok(tunnel) => return Ok(tunnel),
                Err(e) => why = e,
            }
        }
        Err(SshError::NoPipe(why))
    }

    async fn try_pipe(&self, launcher: &str) -> Result<SshTunnel, String> {
        use tokio::io::AsyncReadExt;
        let channel = self.handle.channel_open_session().await.map_err(|e| e.to_string())?;
        channel.exec(true, launcher).await.map_err(|e| e.to_string())?;
        let mut stream = channel.into_stream();
        let deadline = tokio::time::Instant::now() + PIPE_HELLO_TIMEOUT;
        let mut received = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = tokio::time::timeout_at(deadline, stream.read(&mut buf)).await
                .map_err(|_| "no answer from it".to_string())?
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("off, or Clay isn't running there".to_string());
            }
            received.extend_from_slice(&buf[..n]);
            match crate::sshpipe::after_hello(&received) {
                crate::sshpipe::Hello::Found(rest) => {
                    let pending = rest.to_vec();
                    return Ok(SshTunnel { stream, pending, _session: self.clone() });
                }
                crate::sshpipe::Hello::Waiting => {}
                crate::sshpipe::Hello::NotClay => return Err("not Clay's bridge".to_string()),
            }
        }
    }

    /// Whether the SSH connection is gone (the network dropped, the far end closed it).
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

/// The first byte of what an Android app connection to `--ssh-proxy` sends before its own
/// bytes, then the app's 32-byte token: neither CLAY-KNOCK's 0xC7, TLS's 0x16 nor ASCII.
pub const PROXY_PREAMBLE_MARK: u8 = 0xC5;

/// `CLAY_SSH_PROXY_TOKEN`: 64 hex digits, 32 bytes.
pub fn proxy_token_from_hex(hex_text: &str) -> Option<[u8; 32]> {
    hex::decode(hex_text.trim()).ok()?.try_into().ok()
}

/// Whether a connection's first 33 bytes are [`PROXY_PREAMBLE_MARK`] and the token.
pub fn proxy_preamble_ok(got: &[u8; 33], token: &[u8; 32]) -> bool {
    got[0] == PROXY_PREAMBLE_MARK && crate::util::constant_time_eq(&got[1..], token)
}

/// `--ssh-proxy`'s exit code when the SSH login needs a password nobody gave
/// (SshProxyManager.java asks the user then).
pub const PROXY_EXIT_PASSWORD_NEEDED: i32 = 77;
/// `--ssh-proxy`'s exit code when the SSH password given was refused.
pub const PROXY_EXIT_PASSWORD_REFUSED: i32 = 78;
/// The start of the line `--ssh-proxy` prints with the host's fingerprint when its
/// connection was the first to this host.
pub const PROXY_NEW_HOST_MARK: &str = "clay: new SSH host key ";

/// How long a pipe launcher has to say hello: start `clay --ssh-bridge` and open the pipe.
#[cfg(feature = "ssh-transport")]
const PIPE_HELLO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// A client's way to its Clay over SSH: the SSH login - made again when it has died, with
/// what it was first made with (keys, the saved password, or the password typed in this
/// run; never a new question: there is no terminal by then) - and a new pipe channel for
/// each connection. The one place every SSH client opens a channel: the console, the
/// native GUI, the WebView GUI and the Android app's `--ssh-proxy`.
///
/// A link can wait for a password ([`SshLink::waiting_for_password`]): the native GUI
/// opens its window that way and asks there. While it waits, `open` answers at once,
/// without connecting, until [`SshLink::set_typed_password`].
#[cfg(feature = "ssh-transport")]
#[derive(Clone)]
pub struct SshLink {
    target: SshTarget,
    creds: Arc<std::sync::Mutex<SshCredentials>>,
    session: Arc<tokio::sync::Mutex<Option<SshSession>>>,
    waiting: Arc<std::sync::Mutex<Option<Waiting>>>,
    /// The host key's fingerprint when this link's first connection pinned the host, kept
    /// until a login succeeds: every password question shows it, not only the first.
    first_sight: Arc<std::sync::Mutex<Option<String>>>,
}

/// Why a link waits for a password.
#[cfg(feature = "ssh-transport")]
#[derive(Clone)]
struct Waiting {
    refused: bool,
}

#[cfg(feature = "ssh-transport")]
fn locked<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(feature = "ssh-transport")]
impl SshLink {
    pub fn new(target: SshTarget, creds: SshCredentials, session: SshSession) -> SshLink {
        SshLink {
            target,
            creds: Arc::new(std::sync::Mutex::new(creds)),
            session: Arc::new(tokio::sync::Mutex::new(Some(session))),
            waiting: Arc::new(std::sync::Mutex::new(None)),
            first_sight: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// A link with no login yet, made when the first one needs a password
    /// (`why.wants_password()`).
    pub fn waiting_for_password(target: SshTarget, creds: SshCredentials, why: &SshError) -> SshLink {
        SshLink {
            target,
            creds: Arc::new(std::sync::Mutex::new(creds)),
            session: Arc::new(tokio::sync::Mutex::new(None)),
            waiting: Arc::new(std::sync::Mutex::new(Some(Waiting { refused: matches!(why, SshError::PasswordRefused { .. }) }))),
            first_sight: Arc::new(std::sync::Mutex::new(why.new_host_key().map(str::to_string))),
        }
    }

    /// `e` with the first-sight fingerprint this link keeps, when it wants a password.
    fn with_first_sight(&self, e: SshError) -> SshError {
        let mut kept = locked(&self.first_sight);
        if let Some(seen) = e.new_host_key() {
            *kept = Some(seen.to_string());
        }
        let new_host_key = kept.clone();
        match e {
            SshError::PasswordNeeded { .. } => SshError::PasswordNeeded { new_host_key },
            SshError::PasswordRefused { .. } => SshError::PasswordRefused { new_host_key },
            other => other,
        }
    }

    pub fn target(&self) -> &SshTarget {
        &self.target
    }

    /// What the link waits for, as the error its `open` gives, if it waits.
    pub fn waiting(&self) -> Option<SshError> {
        let refused = locked(&self.waiting).as_ref()?.refused;
        let new_host_key = locked(&self.first_sight).clone();
        Some(if refused { SshError::PasswordRefused { new_host_key } } else { SshError::PasswordNeeded { new_host_key } })
    }

    /// Log in with `password` from now on, alone (the keys already failed there); kept
    /// for this run ([`remember_typed_password`]).
    pub fn set_typed_password(&self, password: &str) {
        *locked(&self.creds) = SshCredentials::typed(password.to_string());
        remember_typed_password(&self.target, password);
        // The host key stays pinned: the login with the password is checked against the
        // key whose fingerprint the question showed.
        *locked(&self.waiting) = None;
    }

    /// The password question was declined: a host key this attempt pinned first, never
    /// used for a login, is forgotten.
    pub fn decline_password(&self) {
        if locked(&self.waiting).is_some() && locked(&self.first_sight).is_some() {
            crate::persistence::remove_pin(&host_key_pin_key(&self.target.host, self.target.ssh_port));
        }
    }

    /// Whether the SSH login itself is gone.
    pub async fn session_closed(&self) -> bool {
        self.session.lock().await.as_ref().is_none_or(|s| s.is_closed())
    }

    /// A new pipe channel to the Clay. When it can't be opened and `may_log_in_again`
    /// (or there is no login yet), the SSH login is made first.
    pub async fn open(&self, may_log_in_again: bool) -> Result<SshTunnel, SshError> {
        if let Some(e) = self.waiting() {
            return Err(e);
        }
        let mut session = self.session.lock().await;
        if let Some(s) = session.as_ref() {
            match s.open_pipe().await {
                Ok(tunnel) => return Ok(tunnel),
                Err(e) if !may_log_in_again => return Err(e),
                Err(_) => {}
            }
        }
        let creds = locked(&self.creds).clone();
        match establish_session(&self.target, &creds, AuthContext::NonInteractive).await {
            Ok(s) => {
                *locked(&self.first_sight) = None;
                session.insert(s).open_pipe().await
            }
            Err(e) => {
                let e = self.with_first_sight(e);
                if e.wants_password() {
                    *locked(&self.waiting) = Some(Waiting { refused: matches!(e, SshError::PasswordRefused { .. }) });
                }
                Err(e)
            }
        }
    }
}

/// The SSH login for a client that can still use the terminal - the console before its
/// screen is up, the WebView GUI before its window opens (user request 2026-12-12):
/// keys and the saved password first (`SshCredentials::for_target`); when the server
/// takes a password and none worked, it is asked for on the terminal, unshown, three
/// times at most. `None` when the login failed or was given up (the reason printed).
#[cfg(feature = "ssh-transport")]
pub async fn log_in_asking_on_terminal(target: &SshTarget) -> Option<SshLink> {
    let creds = SshCredentials::for_target(target);
    let mut why = match establish_session(target, &creds, AuthContext::InteractiveTerminal).await {
        Ok(session) => return Some(SshLink::new(target.clone(), creds, session)),
        Err(e) if e.wants_password() => e,
        Err(e) => {
            eprintln!("{}", render_ssh_error(&e));
            return None;
        }
    };
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprintln!("{} (No terminal to ask on.)", render_ssh_error(&why));
        return None;
    }
    let new_host_key = why.new_host_key().map(str::to_string);
    if let Some(fingerprint) = &new_host_key {
        eprintln!("{}", new_host_line(fingerprint));
    }
    for _ in 0..3 {
        if matches!(why, SshError::PasswordRefused { .. }) {
            eprintln!("Permission denied, please try again.");
        }
        let prompt = format!("{}@{}'s password: ", target.user, target.host);
        let Some(password) = read_secret(&prompt) else {
            let link = SshLink::waiting_for_password(target.clone(), creds.clone(), &why);
            link.decline_password();
            eprintln!("Not logging in.");
            return None;
        };
        let typed = SshCredentials::typed(password.clone());
        match establish_session(target, &typed, AuthContext::InteractiveTerminal).await {
            Ok(session) => {
                remember_typed_password(target, &password);
                return Some(SshLink::new(target.clone(), typed, session));
            }
            Err(e) if e.wants_password() => why = SshError::PasswordRefused { new_host_key: new_host_key.clone() },
            Err(e) => {
                eprintln!("{}", render_ssh_error(&e));
                return None;
            }
        }
    }
    eprintln!("{}", render_ssh_error(&why));
    None
}

/// A pipe channel to the server's Clay, ready to hand to
/// `tokio_tungstenite::client_async`. Wraps the SSH channel's stream plus a clone of the
/// owning [`SshSession`] so the whole session (and the background task driving the SSH
/// connection) stays alive for as long as this value does, even if other channels
/// sharing the same session have since been dropped.
#[cfg(feature = "ssh-transport")]
pub struct SshTunnel {
    stream: ChannelStream<client::Msg>,
    /// Bytes read with the SSH Pipe bridge's hello that are already the connection's.
    pending: Vec<u8>,
    // Kept only to hold the session open; never read after construction.
    _session: SshSession,
}

#[cfg(feature = "ssh-transport")]
impl AsyncRead for SshTunnel {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if !self.pending.is_empty() {
            let n = self.pending.len().min(buf.remaining());
            buf.put_slice(&self.pending[..n]);
            self.pending.drain(..n);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

#[cfg(feature = "ssh-transport")]
impl AsyncWrite for SshTunnel {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// Parse `[user@]host[:ssh_port]`: `ssh_port` defaults to 22, `user` to the local OS
/// username. The Clay port is no part of it (since 2026-12-03, when SSH became the pipe
/// only), and the old three-part `host:clayport:sshport` says so.
pub fn parse_ssh_target(spec: &str) -> Result<SshTarget, String> {
    if spec.starts_with("ws://") || spec.starts_with("wss://") {
        return Err("--ssh targets don't take a ws:// or wss:// prefix - the protocol is meaningless inside the SSH tunnel".to_string());
    }

    let (user, rest) = match spec.split_once('@') {
        Some((u, r)) => {
            if u.is_empty() {
                return Err("empty username before '@'".to_string());
            }
            (u.to_string(), r)
        }
        None => (local_os_username(), spec),
    };

    if rest.is_empty() {
        return Err("missing host".to_string());
    }

    let parts: Vec<&str> = rest.split(':').collect();
    let (host, ssh_port) = match parts.as_slice() {
        [host] => (*host, 22u16),
        [host, ssh_port] => {
            let sp = ssh_port.parse::<u16>().map_err(|_| format!("invalid ssh port '{ssh_port}'"))?;
            (*host, sp)
        }
        [_, _, _] => return Err(format!(
            "'{spec}': an SSH target is [user@]host[:sshport] - the Clay port is no longer part of it (Clay is reached through its SSH Pipe)")),
        _ => return Err(format!("too many ':'-separated fields in '{spec}' (expected [user@]host[:sshport])")),
    };

    if host.is_empty() {
        return Err("missing host".to_string());
    }

    Ok(SshTarget { user, host: host.to_string(), ssh_port })
}

/// Heuristic check for `--console=`/`--gui=` addresses passed without `--ssh`: the
/// direct (non-SSH) grammar is always `[ws://|wss://]host[:port]` - never a `user@`
/// prefix, never two ports. Such an argument typed without `--ssh` would otherwise fall
/// through into the direct connect path and fail with a low-level, confusing error (e.g.
/// tungstenite's "HTTP format error: invalid authority" from an `@` in the WS URL)
/// instead of a clear "did you forget --ssh?" message.
pub fn looks_like_ssh_target(addr: &str) -> bool {
    let stripped = addr.strip_prefix("wss://").or_else(|| addr.strip_prefix("ws://")).unwrap_or(addr);
    stripped.contains('@') || stripped.matches(':').count() >= 2
}

/// The local OS username, used as the default SSH user when `[user@]` is
/// omitted - mirrors what a real `ssh`/`scp` client does.
pub fn local_os_username() -> String {
    #[cfg(windows)]
    {
        std::env::var("USERNAME").unwrap_or_else(|_| "root".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_else(|_| "root".to_string())
    }
}

/// SSH host-key TOFU key for the pin store, namespaced against the existing TLS
/// `host:port` keys already stored in the same file (see `persistence::add_pin`).
/// Only used by `TofuHandler` when `ssh-transport` is enabled (and by tests
/// either way), hence the dead-code allowance for a from-scratch build without it.
#[cfg_attr(not(feature = "ssh-transport"), allow(dead_code))]
fn host_key_pin_key(host: &str, ssh_port: u16) -> String {
    format!("ssh:{host}:{ssh_port}")
}

/// `russh::client::Handler` that does host-key TOFU verification against
/// `~/.clay/known_hosts.dat` via the existing `platform::danger::check_pin`
/// (the same silent-first-pin / hard-block-on-mismatch logic the TLS TofuVerifier
/// uses), and records a mismatch for the caller to read back via
/// `platform::danger::take_cert_mismatch()`.
#[cfg(feature = "ssh-transport")]
struct TofuHandler {
    pin_key: String,
    /// Set when this connection pinned the host first: its `SHA256:` fingerprint, shown
    /// with a password question.
    first_sight: Arc<std::sync::Mutex<Option<String>>>,
}

#[cfg(feature = "ssh-transport")]
impl client::Handler for TofuHandler {
    type Error = SshError;

    async fn check_server_key(&mut self, server_public_key: &keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // A host may present the same key wrapped in a certificate rather than
        // bare; pin on the underlying public key either way, so both forms
        // match the same TOFU pin.
        let blob = server_public_key
            .public_key()
            .to_bytes()
            .map_err(|e| SshError::Handshake(format!("could not encode host key: {e}")))?;
        let fingerprint = platform::danger::sha256_hex(&blob);
        let first = crate::persistence::get_pin(&self.pin_key).is_none();
        match platform::danger::check_pin(&self.pin_key, &fingerprint) {
            Ok(()) => {
                if first {
                    *locked(&self.first_sight) = Some(server_public_key.public_key().fingerprint(keys::HashAlg::Sha256).to_string());
                }
                Ok(true)
            }
            Err(_) => {
                // check_pin already stashed the mismatch details via
                // record_cert_mismatch; surface them structured so the caller can
                // decide how to prompt (console) or fail closed (GUI/headless).
                if let Some(mismatch) = platform::danger::take_cert_mismatch() {
                    Err(SshError::HostKeyMismatch {
                        host_port: mismatch.host,
                        old: mismatch.old_fingerprint,
                        new: mismatch.new_fingerprint,
                    })
                } else {
                    Err(SshError::Other("SSH host key mismatch".to_string()))
                }
            }
        }
    }
}

/// Default `~/.ssh/id_*` files tried in the same order OpenSSH's client does.
#[cfg(feature = "ssh-transport")]
fn default_key_paths() -> Vec<PathBuf> {
    let home = crate::get_home_dir();
    let ssh_dir = PathBuf::from(home).join(".ssh");
    ["id_ed25519", "id_ecdsa", "id_ecdsa_sk", "id_ed25519_sk", "id_rsa"]
        .iter()
        .map(|f| ssh_dir.join(f))
        .collect()
}

/// How one key went: accepted, refused, or the server closed the connection (too many
/// keys for its MaxAuthTries).
#[cfg(feature = "ssh-transport")]
enum KeyTry {
    Accepted,
    Refused,
    Gone,
}

/// Why a login on one connection failed.
#[cfg(feature = "ssh-transport")]
enum AuthFail {
    Error(SshError),
    /// The server closed the connection while keys were tried.
    KeysUsedUp { takes_password: bool },
}

#[cfg(feature = "ssh-transport")]
impl From<SshError> for AuthFail {
    fn from(e: SshError) -> Self {
        AuthFail::Error(e)
    }
}

/// Whether a server's method list takes a password, one way or the other.
#[cfg(feature = "ssh-transport")]
fn takes_password(methods: &[russh::MethodKind]) -> bool {
    methods.contains(&russh::MethodKind::Password) || methods.contains(&russh::MethodKind::KeyboardInteractive)
}

/// A refused attempt's answer: a connection gone (an empty method list is what russh
/// gives when the server closed it), or the server's methods for what comes next.
#[cfg(feature = "ssh-transport")]
fn after_refusal(handle: &Handle<TofuHandler>, remaining: &russh::MethodSet, offered: &mut Vec<russh::MethodKind>) -> KeyTry {
    if remaining.is_empty() || handle.is_closed() {
        return KeyTry::Gone;
    }
    *offered = remaining.to_vec();
    KeyTry::Refused
}

/// Try public-key auth via a loaded `PrivateKey`, picking a sensible RSA hash
/// algorithm when needed (see `Handle::best_supported_rsa_hash`'s doc comment in
/// russh - RSA keys need an explicit hash choice; other key types ignore it).
#[cfg(feature = "ssh-transport")]
async fn try_key_auth(
    handle: &mut Handle<TofuHandler>,
    user: &str,
    key: PrivateKey,
    offered: &mut Vec<russh::MethodKind>,
) -> KeyTry {
    let hash_alg = if key.algorithm().is_rsa() {
        match handle.best_supported_rsa_hash().await {
            Ok(h) => h.flatten(),
            Err(_) => return if handle.is_closed() { KeyTry::Gone } else { KeyTry::Refused },
        }
    } else {
        None
    };
    let with_hash = keys::PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg);
    match handle.authenticate_publickey(user, with_hash).await {
        Ok(russh::client::AuthResult::Success) => KeyTry::Accepted,
        Ok(russh::client::AuthResult::Failure { remaining_methods, .. }) => after_refusal(handle, &remaining_methods, offered),
        Err(_) => if handle.is_closed() { KeyTry::Gone } else { KeyTry::Refused },
    }
}

/// Connect to `target.host:target.ssh_port` and authenticate with `creds`, without
/// opening a channel yet. Any number of pipe channels can then be opened over the
/// session ([`SshSession::open_pipe`], through an [`SshLink`]). A login that needs a
/// password nobody gave, or whose password was refused, says so
/// ([`SshError::wants_password`]), with the host's fingerprint when this was the first
/// connection to it.
#[cfg(feature = "ssh-transport")]
pub async fn establish_session(
    target: &SshTarget,
    creds: &SshCredentials,
    ctx: AuthContext,
) -> Result<SshSession, SshError> {
    let first_sight = Arc::new(std::sync::Mutex::new(None));
    let result = match connect_and_log_in(target, creds, ctx, &first_sight).await {
        Err(AuthFail::KeysUsedUp { takes_password }) => match &creds.password {
            // The server closed the connection while keys were tried (more of them than
            // its MaxAuthTries): with a password, connect once more and try it alone.
            Some(password) => connect_and_log_in(target, &SshCredentials::typed(password.clone()), ctx, &first_sight).await,
            None if takes_password => Err(AuthFail::Error(SshError::PasswordNeeded { new_host_key: None })),
            None => Err(AuthFail::Error(SshError::Auth("the server closed the connection while keys were tried".to_string()))),
        },
        other => other,
    };
    let seen = locked(&first_sight).clone();
    match result {
        Ok(handle) => Ok(SshSession { handle: Arc::new(handle) }),
        Err(AuthFail::Error(SshError::PasswordNeeded { new_host_key: None })) => Err(SshError::PasswordNeeded { new_host_key: seen }),
        Err(AuthFail::Error(SshError::PasswordRefused { new_host_key: None })) => Err(SshError::PasswordRefused { new_host_key: seen }),
        Err(AuthFail::Error(e)) => Err(e),
        Err(AuthFail::KeysUsedUp { .. }) => Err(SshError::Auth("the server closed the connection while keys were tried".to_string())),
    }
}

/// One connection and its login.
#[cfg(feature = "ssh-transport")]
async fn connect_and_log_in(
    target: &SshTarget,
    creds: &SshCredentials,
    ctx: AuthContext,
    first_sight: &Arc<std::sync::Mutex<Option<String>>>,
) -> Result<Handle<TofuHandler>, AuthFail> {
    let addr = format!("{}:{}", target.host, target.ssh_port);
    let tcp = tokio::net::TcpStream::connect(&addr).await.map_err(SshError::Connect)?;

    // Default russh Config has no keepalive and no inactivity timeout, so a
    // silently-blackholed connection (e.g. a mobile carrier NAT idle-dropping
    // an SSH session while the app is backgrounded) is never detected - the
    // session just hangs forever, and run_ssh_proxy_mode's liveness check
    // below only fires lazily, on the next channel it opens. An active
    // keepalive makes deadness detectable within a bounded time (~4 missed
    // 30s intervals, russh's own keepalive_max default of 3) instead of never.
    let config = Arc::new(client::Config {
        keepalive_interval: Some(std::time::Duration::from_secs(30)),
        ..Default::default()
    });
    let pin_key = host_key_pin_key(&target.host, target.ssh_port);
    let handler = TofuHandler { pin_key, first_sight: first_sight.clone() };

    let mut handle = client::connect_stream(config, tcp, handler)
        .await
        .map_err(|e| match e {
            SshError::HostKeyMismatch { .. } => e,
            other => SshError::Handshake(render_ssh_error(&other)),
        })?;

    authenticate(&mut handle, target, creds, ctx).await?;
    Ok(handle)
}

/// The login: first `none`, which brings the server's list of methods (and counts
/// against nothing, as OpenSSH's client does too), so a server that takes only keys is
/// never asked a password; then the keys; then the password - `password`, then
/// `keyboard-interactive` answering its one hidden question.
#[cfg(feature = "ssh-transport")]
async fn authenticate(
    handle: &mut Handle<TofuHandler>,
    target: &SshTarget,
    creds: &SshCredentials,
    ctx: AuthContext,
) -> Result<(), AuthFail> {
    use russh::client::AuthResult;
    use russh::MethodKind;
    let user = target.user.as_str();
    let mut offered: Vec<MethodKind> = match handle.authenticate_none(user).await {
        Ok(AuthResult::Success) => return Ok(()),
        Ok(AuthResult::Failure { remaining_methods, .. }) => remaining_methods.to_vec(),
        Err(e) => return Err(SshError::Handshake(e.to_string()).into()),
    };
    if offered.is_empty() || handle.is_closed() {
        return Err(SshError::Handshake("the server closed the connection before any login".to_string()).into());
    }

    if offered.contains(&MethodKind::PublicKey) {
        match try_keys(handle, user, creds, ctx, &mut offered).await {
            KeyTry::Accepted => return Ok(()),
            KeyTry::Gone => return Err(AuthFail::KeysUsedUp { takes_password: takes_password(&offered) }),
            KeyTry::Refused => {}
        }
    }

    if !takes_password(&offered) {
        return Err(SshError::Auth("no key was accepted, and the server takes only keys".to_string()).into());
    }
    let Some(password) = &creds.password else {
        return Err(SshError::PasswordNeeded { new_host_key: None }.into());
    };
    let refused = || AuthFail::Error(SshError::PasswordRefused { new_host_key: None });
    if offered.contains(&MethodKind::Password) {
        match handle.authenticate_password(user, password).await {
            Ok(AuthResult::Success) => return Ok(()),
            Ok(AuthResult::Failure { remaining_methods, .. }) if !remaining_methods.is_empty() && !handle.is_closed() => {
                offered = remaining_methods.to_vec();
            }
            _ => return Err(refused()),
        }
    }
    if offered.contains(&MethodKind::KeyboardInteractive) && !handle.is_closed() {
        return keyboard_interactive(handle, user, password).await.map_err(AuthFail::Error);
    }
    Err(refused())
}

/// The keys, in order: the given key, the agent's, the default files.
#[cfg(feature = "ssh-transport")]
async fn try_keys(
    handle: &mut Handle<TofuHandler>,
    user: &str,
    creds: &SshCredentials,
    ctx: AuthContext,
    offered: &mut Vec<russh::MethodKind>,
) -> KeyTry {
    // 1. An explicit key (pasted on the Remote Server page or in the Android app).
    if let Some(pem) = &creds.key_pem {
        let key = match keys::decode_secret_key(pem, creds.key_passphrase.as_deref()) {
            Ok(key) => Some(key),
            Err(keys::Error::KeyIsEncrypted) if ctx == AuthContext::InteractiveTerminal => {
                read_secret("Passphrase for the saved SSH key: ").and_then(|p| keys::decode_secret_key(pem, Some(&p)).ok())
            }
            Err(_) => None,
        };
        if let Some(key) = key {
            match try_key_auth(handle, user, key, offered).await {
                KeyTry::Refused => {}
                other => return other,
            }
        }
    }

    // 2. SSH agent, if requested and reachable. connect_env() (the SSH_AUTH_SOCK-based
    // Unix agent protocol) is #[cfg(unix)] in russh - there's no equivalent on Windows
    // (that would be Pageant or the OpenSSH-for-Windows named-pipe agent, neither wired
    // up here yet), so this step is a no-op there and falls through to key files.
    #[cfg(unix)]
    if creds.use_agent {
        if let Ok(mut agent) = keys::agent::client::AgentClient::connect_env().await {
            if let Ok(identities) = agent.request_identities().await {
                // Each identity (plain key or certificate) is tried independently.
                for identity in identities {
                    let public_key = identity.public_key().into_owned();
                    let hash_alg = if public_key.algorithm().is_rsa() {
                        handle.best_supported_rsa_hash().await.ok().flatten().flatten()
                    } else {
                        None
                    };
                    match handle.authenticate_publickey_with(user, public_key, hash_alg, &mut agent).await {
                        Ok(russh::client::AuthResult::Success) => return KeyTry::Accepted,
                        Ok(russh::client::AuthResult::Failure { remaining_methods, .. }) => {
                            if let KeyTry::Gone = after_refusal(handle, &remaining_methods, offered) {
                                return KeyTry::Gone;
                            }
                        }
                        Err(_) if handle.is_closed() => return KeyTry::Gone,
                        Err(_) => {}
                    }
                }
            }
        }
    }

    // 3. The default ~/.ssh/id_* files.
    if creds.try_default_key_files {
        for path in default_key_paths() {
            if !path.is_file() {
                continue;
            }
            let key = match keys::load_secret_key(&path, None) {
                Ok(key) => key,
                Err(keys::Error::KeyIsEncrypted) if ctx == AuthContext::InteractiveTerminal => {
                    let prompt = format!("Passphrase for {}: ", path.display());
                    match read_secret(&prompt).and_then(|p| keys::load_secret_key(&path, Some(&p)).ok()) {
                        Some(key) => key,
                        None => continue,
                    }
                }
                Err(_) => continue,
            };
            match try_key_auth(handle, user, key, offered).await {
                KeyTry::Refused => {}
                other => return other,
            }
        }
    }
    KeyTry::Refused
}

/// keyboard-interactive with a password: an empty round is answered empty, one hidden
/// question once with the password. Anything more - a second question (a one-time code),
/// several, a visible one - is more than a password, and the server's words say what.
#[cfg(feature = "ssh-transport")]
async fn keyboard_interactive(handle: &mut Handle<TofuHandler>, user: &str, password: &str) -> Result<(), SshError> {
    use russh::client::KeyboardInteractiveAuthResponse as Kbd;
    let refused = || SshError::PasswordRefused { new_host_key: None };
    let mut reply = handle.authenticate_keyboard_interactive_start(user, None::<String>).await.map_err(|_| refused())?;
    let mut answered = false;
    for _ in 0..10 {
        reply = match reply {
            Kbd::Success => return Ok(()),
            Kbd::Failure { .. } => return Err(refused()),
            Kbd::InfoRequest { prompts, .. } => {
                let responses = if prompts.is_empty() {
                    Vec::new()
                } else if prompts.len() == 1 && !prompts[0].echo && !answered {
                    answered = true;
                    vec![password.to_string()]
                } else if answered && prompts.len() == 1 && prompts[0].prompt.to_lowercase().contains("password") {
                    // The same question again: the password was wrong.
                    return Err(refused());
                } else {
                    let asked: Vec<&str> = prompts.iter().map(|p| p.prompt.trim()).filter(|p| !p.is_empty()).collect();
                    return Err(SshError::Auth(format!("the server asks for more than a password (\"{}\")", asked.join(" / "))));
                };
                handle.authenticate_keyboard_interactive_respond(responses).await.map_err(|_| refused())?
            }
        };
    }
    Err(SshError::Auth("the server's keyboard-interactive login never finished".to_string()))
}

/// Headless mode: `clay --ssh-proxy --target=<[user@]host[:sshport]> --listen-port=<N>`.
///
/// Establishes one persistent SSH session (credentials from the `CLAY_SSH_KEY`/
/// `CLAY_SSH_KEY_PASSPHRASE`/`CLAY_SSH_PASSWORD` environment variables - at least
/// one of key or password must be set), then accepts local TCP connections on
/// `127.0.0.1:<listen_port>` and bridges each one to a new SSH Pipe channel opened over
/// that session ([`SshLink`]) with a plain byte-for-byte copy.
///
/// This is what `SshProxyManager.java` launches on Android (exec'ing the app's own
/// bundled `libclay.so`, exactly how `LocalServerManager.java` launches `--local-server`)
/// so the app's `NativeWebSocket` can point at `127.0.0.1:<listen_port>`. **Every local
/// connection must first show the app's token** (`CLAY_SSH_PROXY_TOKEN`, 32 bytes as 64
/// hex digits, made per start by `SshProxyManager.java`, required): [`PROXY_PREAMBLE_MARK`]
/// and the 32 bytes, then the connection's own bytes - any app on the phone can reach a
/// 127.0.0.1 port, and through the pipe the login needs no password. The pipe is opened
/// once before the proxy says it is ready, so a server without one is a start-up error
/// the app shows, not a stream of dropped connections.
///
/// This function never returns on success (it serves forever); headless/no-TUI
/// context, so plain `println!`/`eprintln!` are fine here per CLAUDE.md.
#[cfg(feature = "ssh-transport")]
pub async fn run_ssh_proxy_mode(target_spec: &str, listen_port: u16) -> io::Result<()> {
    let target = match parse_ssh_target(target_spec) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("clay: invalid --target for --ssh-proxy: {e}");
            std::process::exit(1);
        }
    };
    let Some(token) = std::env::var("CLAY_SSH_PROXY_TOKEN").ok().and_then(|t| proxy_token_from_hex(&t)) else {
        eprintln!("clay: --ssh-proxy requires CLAY_SSH_PROXY_TOKEN (64 hex digits).");
        std::process::exit(1);
    };

    let key_pem = std::env::var("CLAY_SSH_KEY").ok().filter(|s| !s.is_empty());
    let key_passphrase = std::env::var("CLAY_SSH_KEY_PASSPHRASE").ok().filter(|s| !s.is_empty());
    let password = std::env::var("CLAY_SSH_PASSWORD").ok().filter(|s| !s.is_empty());

    // With neither a key nor a password the login is still tried: it tells the app
    // whether the server takes a password (exit 77, the app asks) or only keys.
    let creds = SshCredentials {
        use_agent: false,
        try_default_key_files: false,
        key_pem,
        key_passphrase,
        password,
    };

    println!("clay: connecting to {}@{}:{}...", target.user, target.host, target.ssh_port);
    // NonInteractive: this is a headless subprocess with no terminal to prompt on
    // (see AuthContext's doc comment) - an encrypted key with no passphrase, or a
    // host-key mismatch, both fail closed here rather than hanging on a prompt
    // nobody can answer. A password it needs or that was refused is the app's to ask
    // for: exit codes PROXY_EXIT_PASSWORD_NEEDED / _REFUSED, and the first-sight
    // fingerprint on a `PROXY_NEW_HOST_MARK` line.
    let session = match establish_session(&target, &creds, AuthContext::NonInteractive).await {
        Ok(s) => s,
        Err(e) => {
            if let Some(fingerprint) = e.new_host_key() {
                println!("{PROXY_NEW_HOST_MARK}{fingerprint}");
            }
            eprintln!("clay: {}", render_ssh_error(&e));
            std::process::exit(match e {
                SshError::PasswordNeeded { .. } => PROXY_EXIT_PASSWORD_NEEDED,
                SshError::PasswordRefused { .. } => PROXY_EXIT_PASSWORD_REFUSED,
                _ => 1,
            });
        }
    };
    let link = SshLink::new(target.clone(), creds, session);
    if let Err(e) = link.open(false).await {
        eprintln!("clay: {}", render_ssh_error(&e));
        std::process::exit(1);
    }
    println!("clay: SSH session established; forwarding 127.0.0.1:{} -> {}'s SSH Pipe", listen_port, target.host);

    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", listen_port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("clay: could not bind 127.0.0.1:{listen_port}: {e}");
            std::process::exit(1);
        }
    };

    loop {
        let (mut local_stream, _) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                eprintln!("clay: accept failed: {e}");
                continue;
            }
        };
        let link = link.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut got = [0u8; 33];
            let read = tokio::time::timeout(std::time::Duration::from_secs(10), local_stream.read_exact(&mut got)).await;
            if !matches!(read, Ok(Ok(_))) || !proxy_preamble_ok(&got, &token) {
                eprintln!("clay: a local connection without this app's token: dropped");
                return;
            }
            match link.open(false).await {
                Ok(mut tunnel) => {
                    let _ = tokio::io::copy_bidirectional(&mut local_stream, &mut tunnel).await;
                }
                // The SSH session/transport itself is dead (network change, remote drop):
                // exit rather than keep accepting local connections over a session that
                // can't forward them. This is what makes Process.isAlive() (Android's
                // SshProxyManager.isRunning()) an honest signal, so the client's
                // network-change/resume watchdog can detect this and restart the tunnel
                // instead of silently failing forever. See MainActivity.restartSshTunnel().
                Err(e) if link.session_closed().await => {
                    eprintln!("clay: failed to open SSH tunnel for a local connection: {} - SSH session appears dead, exiting so the client can restart it", render_ssh_error(&e));
                    std::process::exit(1);
                }
                // The session is fine but the server's Clay can't be reached right now (it is
                // restarting): this connection fails, the next one tries again.
                Err(e) => eprintln!("clay: couldn't reach Clay through SSH: {}", render_ssh_error(&e)),
            }
        });
    }
}

/// The SSH login against a real SSH server in the test process (russh's own server side):
/// password, keyboard-interactive, a pasted key, a keys-only server, the first-sight
/// fingerprint and a link waiting for its password (user request 2026-12-12).
#[cfg(all(test, feature = "ssh-transport"))]
mod login_tests {
    use super::*;
    use russh::server::{self, Auth};
    use russh::{MethodKind, MethodSet};
    use std::sync::OnceLock;
    use std::time::Duration;

    /// Throwaway keys made for `every_common_ssh_algorithm_is_built_in`; they open nothing.
    const TEST_ECDSA_KEY: &str = include_str!("../tests/ssh/ecdsa-test-key");
    const TEST_LOCKED_KEY: &str = include_str!("../tests/ssh/ed25519-locked-test-key");

    /// A key made here and now (nothing secret is committed).
    fn fresh_key() -> PrivateKey {
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).unwrap();
        PrivateKey::from(keys::ssh_key::private::Ed25519Keypair::from_seed(&seed))
    }

    /// One host key for every server in this process: a port used again under another key
    /// would be a changed host key to the pin store.
    fn host_key() -> PrivateKey {
        static KEY: OnceLock<PrivateKey> = OnceLock::new();
        KEY.get_or_init(fresh_key).clone()
    }

    #[derive(Clone, Default)]
    struct Fake {
        password: Option<&'static str>,
        /// keyboard-interactive's questions (hidden), the first being the password's.
        questions: Vec<&'static str>,
        client_key: Option<keys::PublicKey>,
    }

    impl server::Handler for Fake {
        type Error = russh::Error;

        async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
            Ok(if Some(password) == self.password { Auth::Accept } else { Auth::reject() })
        }

        async fn auth_publickey(&mut self, _user: &str, key: server::VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
            Ok(if self.client_key.as_ref() == Some(key.public_key) { Auth::Accept } else { Auth::reject() })
        }

        async fn auth_keyboard_interactive<'a>(
            &'a mut self,
            _user: &str,
            _submethods: &str,
            response: Option<server::Response<'a>>,
        ) -> Result<Auth, Self::Error> {
            let Some(response) = response else {
                let prompts: Vec<(std::borrow::Cow<'static, str>, bool)> = self.questions.iter().map(|q| ((*q).into(), false)).collect();
                return Ok(Auth::Partial { name: "".into(), instructions: "".into(), prompts: prompts.into() });
            };
            let answers: Vec<String> = response.map(|b| String::from_utf8_lossy(&b).to_string()).collect();
            Ok(if answers.first().map(String::as_str) == self.password { Auth::Accept } else { Auth::reject() })
        }
    }

    /// An SSH server on a port of its own, taking `methods`.
    async fn serve(methods: &[MethodKind], handler: Fake) -> SshTarget {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = Arc::new(server::Config {
            methods: MethodSet::from(methods),
            auth_rejection_time: Duration::ZERO,
            auth_rejection_time_initial: Some(Duration::ZERO),
            keys: vec![host_key()],
            ..Default::default()
        });
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (config, handler) = (config.clone(), handler.clone());
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        let target = SshTarget { user: "tester".into(), host: "127.0.0.1".into(), ssh_port: port };
        crate::persistence::remove_pin(&host_key_pin_key(&target.host, port));
        target
    }

    fn password(p: &str) -> SshCredentials {
        SshCredentials::typed(p.to_string())
    }

    async fn log_in(target: &SshTarget, creds: &SshCredentials) -> Result<SshSession, SshError> {
        tokio::time::timeout(Duration::from_secs(20), establish_session(target, creds, AuthContext::NonInteractive))
            .await
            .expect("the login finished")
    }

    /// russh's algorithms are features since 0.64, and a missing one is no build error, only a
    /// server that can't be reached: every cipher and key exchange Clay offers, against an
    /// ECDSA host, and a pasted key with a passphrase.
    #[tokio::test(flavor = "multi_thread")]
    async fn every_common_ssh_algorithm_is_built_in() {
        use russh::{cipher, kex, mac, Preferred};
        let offered = Preferred::DEFAULT;
        for want in [cipher::CHACHA20_POLY1305, cipher::AES_256_GCM, cipher::AES_256_CTR, cipher::AES_192_CTR, cipher::AES_128_CTR] {
            assert!(offered.cipher.contains(&want), "{want:?}");
        }
        for want in [kex::MLKEM768X25519_SHA256, kex::CURVE25519, kex::DH_GEX_SHA256, kex::DH_G16_SHA512, kex::DH_G14_SHA256] {
            assert!(offered.kex.contains(&want), "{want:?}");
        }
        for want in ["ssh-ed25519", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521", "rsa-sha2-512", "rsa-sha2-256"] {
            assert!(offered.key.iter().any(|k| k.to_string() == want), "{want} in {:?}", offered.key);
        }
        let ecdsa = keys::decode_secret_key(TEST_ECDSA_KEY, None).expect("an ECDSA key");
        for (cipher, kex) in [
            (cipher::AES_256_GCM, kex::DH_G14_SHA256), (cipher::AES_256_CTR, kex::DH_G16_SHA512), (cipher::AES_128_CTR, kex::CURVE25519),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let config = Arc::new(server::Config {
                methods: MethodSet::from(&[MethodKind::Password][..]),
                auth_rejection_time: Duration::ZERO,
                keys: vec![ecdsa.clone()],
                preferred: Preferred { cipher: vec![cipher].into(), kex: vec![kex].into(), mac: vec![mac::HMAC_SHA256].into(), ..Preferred::DEFAULT },
                ..Default::default()
            });
            tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                if let Ok(session) = server::run_stream(config, socket, Fake { password: Some("right"), ..Default::default() }).await {
                    let _ = session.await;
                }
            });
            let target = SshTarget { user: "tester".into(), host: "127.0.0.1".into(), ssh_port: port };
            crate::persistence::remove_pin(&host_key_pin_key(&target.host, port));
            let answer = log_in(&target, &password("right")).await;
            assert!(answer.is_ok(), "{cipher:?} with {kex:?}: {:?}", answer.err());
        }
        let locked = keys::decode_secret_key(TEST_LOCKED_KEY, Some("open sesame")).expect("a key with a passphrase");
        assert_eq!(locked.algorithm().to_string(), "ssh-ed25519");
        assert!(keys::decode_secret_key(TEST_LOCKED_KEY, Some("wrong")).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_password_logs_in_and_a_wrong_one_is_refused() {
        let target = serve(&[MethodKind::Password], Fake { password: Some("right"), ..Default::default() }).await;
        assert!(log_in(&target, &password("right")).await.is_ok());
        assert!(matches!(log_in(&target, &password("wrong")).await, Err(SshError::PasswordRefused { .. })));
    }

    /// Nothing given and the server takes a password: Clay asks, showing the fingerprint
    /// of a host seen for the first time - once; the pin is kept for the login that
    /// follows, and forgotten when the question is declined.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_password_given_asks_for_one_with_a_new_hosts_fingerprint() {
        let target = serve(&[MethodKind::PublicKey, MethodKind::Password], Fake { password: Some("right"), ..Default::default() }).await;
        let nothing = SshCredentials::default();
        let first = log_in(&target, &nothing).await.err().expect("no login without a password");
        assert!(first.wants_password() && matches!(first, SshError::PasswordNeeded { .. }), "{first:?}");
        let fingerprint = first.new_host_key().expect("a first connection shows the host key").to_string();
        assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
        let again = log_in(&target, &nothing).await.err().unwrap();
        assert_eq!(again.new_host_key(), None, "the host is pinned now");

        let link = SshLink::waiting_for_password(target.clone(), nothing.clone(), &first);
        link.decline_password();
        let after_decline = log_in(&target, &nothing).await.err().unwrap();
        assert!(after_decline.new_host_key().is_some(), "a declined question forgets the pin it made");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_taking_only_keys_is_never_asked_a_password() {
        let target = serve(&[MethodKind::PublicKey], Fake::default()).await;
        match log_in(&target, &password("anything")).await {
            Err(SshError::Auth(why)) => assert!(why.contains("only keys"), "{why}"),
            other => panic!("expected Auth, got {:?}", other.err()),
        }
    }

    /// A pasted key is used, and ssh-agent with it is not (the ruling: the agent and
    /// ~/.ssh only when no key is given).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pasted_key_logs_in() {
        let client = fresh_key();
        let target = serve(&[MethodKind::PublicKey], Fake { client_key: Some(client.public_key().clone()), ..Default::default() }).await;
        let pem = client.to_openssh(keys::ssh_key::LineEnding::LF).unwrap().to_string();
        let creds = SshCredentials { key_pem: Some(pem), ..SshCredentials::default() };
        assert!(log_in(&target, &creds).await.is_ok());
        let other = fresh_key().to_openssh(keys::ssh_key::LineEnding::LF).unwrap().to_string();
        let wrong = SshCredentials { key_pem: Some(other), ..SshCredentials::default() };
        assert!(matches!(log_in(&target, &wrong).await, Err(SshError::Auth(_))), "a keys-only server, the key refused");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn keyboard_interactive_answers_one_hidden_question_only() {
        let one = serve(&[MethodKind::KeyboardInteractive], Fake { password: Some("right"), questions: vec!["Password: "], ..Default::default() }).await;
        assert!(log_in(&one, &password("right")).await.is_ok());
        assert!(matches!(log_in(&one, &password("wrong")).await, Err(SshError::PasswordRefused { .. })));
        assert!(matches!(log_in(&one, &SshCredentials::default()).await, Err(SshError::PasswordNeeded { .. })));

        let two = serve(&[MethodKind::KeyboardInteractive], Fake { password: Some("right"), questions: vec!["Password: ", "Verification code: "], ..Default::default() }).await;
        match log_in(&two, &password("right")).await {
            Err(SshError::Auth(why)) => assert!(why.contains("Verification code:"), "{why}"),
            other => panic!("expected Auth, got {:?}", other.err()),
        }
    }

    /// A link waiting for its password answers at once without connecting; once one is
    /// typed it logs in (and then finds no SSH Pipe on this fake server).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_waiting_link_logs_in_once_a_password_is_typed() {
        let _typed = TYPED_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let closed = SshTarget { user: "tester".into(), host: "127.0.0.1".into(), ssh_port: crate::testserver::free_port() };
        let waiting = SshLink::waiting_for_password(closed, SshCredentials::default(), &SshError::PasswordNeeded { new_host_key: None });
        assert!(matches!(waiting.open(true).await, Err(SshError::PasswordNeeded { .. })), "no connection is tried");

        let target = serve(&[MethodKind::Password], Fake { password: Some("right"), ..Default::default() }).await;
        let link = SshLink::waiting_for_password(target.clone(), SshCredentials::default(), &SshError::PasswordRefused { new_host_key: None });
        assert!(matches!(link.open(true).await, Err(SshError::PasswordRefused { .. })));
        link.set_typed_password("wrong");
        assert!(matches!(link.open(true).await, Err(SshError::PasswordRefused { .. })));
        assert!(link.waiting().is_some(), "a refused password waits again");

        // A link made from a first connection keeps showing that host key until a login.
        let seen = SshLink::waiting_for_password(target.clone(), SshCredentials::default(), &SshError::PasswordNeeded { new_host_key: Some("SHA256:seen".into()) });
        seen.set_typed_password("wrong");
        match seen.open(true).await {
            Err(e @ SshError::PasswordRefused { .. }) => assert_eq!(e.new_host_key(), Some("SHA256:seen")),
            other => panic!("expected PasswordRefused, got {:?}", other.err()),
        }
        link.set_typed_password("right");
        assert!(matches!(link.open(true).await, Err(SshError::NoPipe(_))), "logged in; this server has no pipe");
        assert_eq!(typed_password_for(&target).as_deref(), Some("right"), "kept for this run");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence;
    #[cfg(not(feature = "ssh-transport"))]
    use crate::platform;

    /// The Android proxy's lock: the mark and the app's token, compared whole.
    #[test]
    fn the_proxy_lets_in_only_the_apps_own_connections() {
        let hex_token = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let token = proxy_token_from_hex(hex_token).unwrap();
        assert!(proxy_token_from_hex("0011").is_none(), "not 32 bytes");
        assert!(proxy_token_from_hex("zz").is_none());
        let mut got = [0u8; 33];
        got[0] = PROXY_PREAMBLE_MARK;
        got[1..].copy_from_slice(&token);
        assert!(proxy_preamble_ok(&got, &token));
        let mut wrong = got;
        wrong[32] ^= 1;
        assert!(!proxy_preamble_ok(&wrong, &token));
        let mut no_mark = got;
        no_mark[0] = 0xC7;
        assert!(!proxy_preamble_ok(&no_mark, &token), "a knock is not the app's preamble");
    }

    #[test]
    fn test_parse_bare_host() {
        let t = parse_ssh_target("example.com").unwrap();
        assert_eq!(t.host, "example.com");
        assert_eq!(t.ssh_port, 22);
        assert_eq!(t.user, local_os_username());
    }

    #[test]
    fn test_parse_host_sshport() {
        let t = parse_ssh_target("example.com:2222").unwrap();
        assert_eq!(t.host, "example.com");
        assert_eq!(t.ssh_port, 2222);
    }

    #[test]
    fn test_parse_user_at_host() {
        let t = parse_ssh_target("alice@example.com").unwrap();
        assert_eq!(t.user, "alice");
        assert_eq!(t.host, "example.com");
        assert_eq!(t.ssh_port, 22);
        assert_eq!(t.spec(), "alice@example.com:22");
    }

    #[test]
    fn test_parse_user_at_host_sshport() {
        let t = parse_ssh_target("alice@example.com:2222").unwrap();
        assert_eq!((t.user.as_str(), t.host.as_str(), t.ssh_port), ("alice", "example.com", 2222));
    }

    /// The Clay port went with the port route (2026-12-03): the old form says so.
    #[test]
    fn the_old_three_part_target_names_what_changed() {
        let e = parse_ssh_target("alice@example.com:9000:2222").unwrap_err();
        assert!(e.contains("[user@]host[:sshport]") && e.contains("Clay port"), "{e}");
    }

    #[test]
    fn test_parse_rejects_ws_prefix() {
        assert!(parse_ssh_target("ws://example.com").is_err());
        assert!(parse_ssh_target("wss://example.com").is_err());
    }

    #[test]
    fn test_parse_rejects_bad_ports() {
        assert!(parse_ssh_target("example.com:notaport").is_err());
        assert!(parse_ssh_target("example.com:99999").is_err());
    }

    #[test]
    fn test_parse_rejects_empty_host() {
        assert!(parse_ssh_target("").is_err());
        assert!(parse_ssh_target("alice@").is_err());
    }

    #[test]
    fn test_parse_rejects_empty_user() {
        assert!(parse_ssh_target("@example.com").is_err());
    }

    #[test]
    fn test_parse_rejects_too_many_fields() {
        assert!(parse_ssh_target("example.com:9001:2222:extra").is_err());
    }

    #[test]
    fn test_looks_like_ssh_target() {
        // Valid direct (non-SSH) addresses: never flagged.
        assert!(!looks_like_ssh_target("example.com"));
        assert!(!looks_like_ssh_target("example.com:9000"));
        assert!(!looks_like_ssh_target("ws://example.com:9000"));
        assert!(!looks_like_ssh_target("wss://example.com:9000"));
        assert!(!looks_like_ssh_target("192.168.2.6"));
        assert!(!looks_like_ssh_target("192.168.2.6:9000"));
        // SSH-style addresses (typed without --ssh): flagged.
        assert!(looks_like_ssh_target("adrick@192.168.2.6:9000:22"));
        assert!(looks_like_ssh_target("adrick@192.168.2.6"));
        assert!(looks_like_ssh_target("192.168.2.6:9000:22"));
        assert!(looks_like_ssh_target("wss://adrick@192.168.2.6:9000:22"));
    }

    #[test]
    fn test_render_ssh_error_variants_distinguishable() {
        let variants = [
            SshError::Connect(io::Error::other("boom")),
            SshError::Handshake("boom".to_string()),
            SshError::HostKeyMismatch { host_port: "ssh:h:22".to_string(), old: "aaaa".to_string(), new: "bbbb".to_string() },
            SshError::Auth("boom".to_string()),
            SshError::PasswordNeeded { new_host_key: None },
            SshError::PasswordRefused { new_host_key: None },
            SshError::NoPipe("boom".to_string()),
            SshError::Other("boom".to_string()),
        ];
        let mut messages: Vec<String> = variants.iter().map(render_ssh_error).collect();
        messages.sort();
        messages.dedup();
        assert_eq!(messages.len(), variants.len(), "each SshError variant must render a distinguishable message");
    }

    /// A password typed in this run goes to the restarted Clay with its login, through a
    /// pipe on Unix (only the pipe's number and the login in the environment), and only to
    /// a restart that keeps `--ssh`; a desktop login takes it for that target alone.
    #[test]
    fn a_typed_password_is_handed_to_a_restarted_clay() {
        let _typed = TYPED_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let target = SshTarget { user: "u".into(), host: "Handoff.example".into(), ssh_port: 2222 };
        remember_typed_password(&target, "s3cret pass");
        let mut cmd = std::process::Command::new("true");
        let handed = hand_to_successor(&mut cmd, &["--gui=u@handoff.example:2222".to_string(), "--ssh".to_string()]);
        let value = cmd.get_envs().find(|(k, _)| *k == HANDED_ENV).and_then(|(_, v)| v).expect("handed").to_str().unwrap().to_string();
        #[cfg(unix)]
        assert!(!value.contains("s3cret"), "only the pipe and the login are in the environment: {value}");
        *TYPED_PASSWORD.lock().unwrap() = None;
        take_handed_from(&value);
        // The successor closed its copy of the pipe; in this one process that is the same
        // descriptor, which must not be closed twice.
        std::mem::forget(handed);
        assert_eq!(typed_password_for(&target).as_deref(), Some("s3cret pass"));
        let typed = SshCredentials::for_target(&target);
        assert_eq!(typed.password.as_deref(), Some("s3cret pass"));
        assert!(!typed.use_agent && !typed.try_default_key_files && typed.key_pem.is_none(), "a typed password is tried alone");
        let other = SshTarget { user: "u".into(), host: "elsewhere.example".into(), ssh_port: 2222 };
        assert_eq!(typed_password_for(&other), None, "never sent to another login");

        let mut plain = std::process::Command::new("true");
        let _none = hand_to_successor(&mut plain, &["--gui=host".to_string()]);
        assert!(plain.get_envs().all(|(k, _)| k != HANDED_ENV), "a restart without --ssh gets nothing");
        *TYPED_PASSWORD.lock().unwrap() = None;
    }

    #[test]
    fn test_host_key_tofu_first_connect_pins_silently() {
        let pin_key = host_key_pin_key("clay-test-ssh-tofu.invalid", 22);
        persistence::remove_pin(&pin_key);

        assert_eq!(persistence::get_pin(&pin_key), None);
        assert!(platform::danger::check_pin(&pin_key, "aaaa").is_ok());
        assert_eq!(persistence::get_pin(&pin_key), Some("aaaa".to_string()));

        persistence::remove_pin(&pin_key);
    }

    #[test]
    fn test_host_key_tofu_match_passes_via_check_pin() {
        let pin_key = host_key_pin_key("clay-test-ssh-tofu-2.invalid", 22);
        persistence::remove_pin(&pin_key);

        assert!(platform::danger::check_pin(&pin_key, "aaaa").is_ok());
        // Same fingerprint again: still Ok. (The mismatch branch of check_pin is
        // intentionally NOT exercised here - it writes to platform::danger's
        // process-wide CERT_MISMATCH slot, which platform.rs's own TOFU handshake
        // test also asserts on; racing that from here caused a flaky failure. The
        // mismatch-blocks-and-does-not-replace behavior below is tested directly
        // at the persistence layer instead, which is what actually guarantees it.)
        assert!(platform::danger::check_pin(&pin_key, "aaaa").is_ok());

        persistence::remove_pin(&pin_key);
    }

    #[test]
    fn test_host_key_tofu_mismatch_does_not_replace_pin() {
        // Persistence-layer equivalent of check_pin's mismatch behavior (see note
        // above for why this doesn't call check_pin itself).
        let pin_key = host_key_pin_key("clay-test-ssh-tofu-2b.invalid", 22);
        persistence::remove_pin(&pin_key);

        assert!(persistence::add_pin(&pin_key, "aaaa"));
        // A second add_pin with a different fingerprint is a no-op (first-connect
        // only); an explicit replace_pin is required to change a pinned value.
        assert!(!persistence::add_pin(&pin_key, "bbbb"));
        assert_eq!(persistence::get_pin(&pin_key), Some("aaaa".to_string()));

        persistence::remove_pin(&pin_key);
    }

    #[test]
    fn test_host_key_tofu_key_does_not_collide_with_tls_pins() {
        let ssh_key = host_key_pin_key("clay-test-ssh-tofu-3.invalid", 22);
        let tls_key = "clay-test-ssh-tofu-3.invalid:22".to_string();
        persistence::remove_pin(&ssh_key);
        persistence::remove_pin(&tls_key);

        assert!(platform::danger::check_pin(&ssh_key, "ssh-fp").is_ok());
        assert!(platform::danger::check_pin(&tls_key, "tls-fp").is_ok());
        assert_eq!(persistence::get_pin(&ssh_key), Some("ssh-fp".to_string()));
        assert_eq!(persistence::get_pin(&tls_key), Some("tls-fp".to_string()));

        persistence::remove_pin(&ssh_key);
        persistence::remove_pin(&tls_key);
    }
}
