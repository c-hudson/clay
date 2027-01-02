//! The SSH Pipe (user request 2026-12-03: "a better solution for connections coming in via
//! the sshd port that doesn't require a password to connect with clay but still be
//! secure"; the switch, off by default, beside the web server's in Web Settings).
//!
//! A private way into this Clay that only the account running it can open, so an SSH
//! login as that account needs no Clay password:
//!
//! - **Unix**: a socket, `~/.clay/sock/clay.sock`, in a directory only this account may
//!   enter (checked, never loosened, never followed through a symlink); every connection's
//!   account is asked of the kernel (`peer_cred`) and must be this process's.
//! - **Windows**: a named pipe whose name is random and kept in `~/clay/sock/pipe-name`,
//!   whose access list admits this account's SID alone, which refuses remote clients, and
//!   whose every client's process token must carry this account's SID.
//!
//! The SSH client reaches it by running the launcher written here (`sock/bridge`,
//! `sock\bridge.cmd`), which runs `clay --ssh-bridge` as the logged-in user: the bridge
//! opens the pipe, checks the other end is this account too, says [`BRIDGE_HELLO`] and then
//! carries the bytes both ways. A Clay started on this machine with no host - a bare
//! `clay`, `clay --gui`, `clay --console`, or `--local` - opens it itself ([`open_local`],
//! user request 2026-12-03). A connection is a WebSocket like any other, handed to
//! `websocket::handle_ws_client` with `peer_verified`, so its `ServerHello` says
//! `peer_login` and an `AuthRequest` with no credential logs it in.
//!
//! The same `serve` also takes the windows of a GUI running Clay in this process, through
//! the in-process link ([`open_in_process`], user request 2026-12-15): no socket at all, so
//! a GUI never needs the web server switched on for its own window.
//!
//! Why that is safe: the account that can open the pipe can already read `~/.clay`'s key
//! file and decrypt the Clay password, so nobody gets anything they didn't have. Never for
//! the many Clays of `clay_multi`/`clay_web` (`Policy::ssh_pipe`): they share one account,
//! which says nothing about which of their users connected. Not for the Android app's own
//! server either. Design record: docs/design/SECURITY-ROADMAP.md D9; rules: `.claude/rules/security.md`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// The line `clay --ssh-bridge` writes before the pipe's bytes: what tells the SSH client
/// that the launcher ran and the pipe opened (and where a shell's own chatter ends).
pub const BRIDGE_HELLO: &str = "CLAY-BRIDGE 1";

/// What the launcher sets for the bridge it runs: "the Clay that wrote me reads an origin
/// line". A Clay from before the line existed wrote a launcher without it, and would take
/// the line for a bad WebSocket handshake - and the bridge is whatever binary is on disk,
/// which an update replaces while the old Clay still runs.
pub const ORIGIN_ENV: &str = "CLAY_BRIDGE_ORIGIN";

/// How the bridge's origin line starts: `CLAY-ORIGIN <address>`, written into the pipe
/// before the SSH client's bytes. It is where the SSH login came from, for `/remote` and
/// the logs to show in place of 127.0.0.1 (user report 2026-12-11). **Shown, never
/// trusted**: any process of this account can open the pipe and write any address, so no
/// allow list, ban, whitelist or "is this the GUI's own window" may be decided by it
/// beyond what a remote address already means (it is not this machine).
const ORIGIN_MARK: &str = "CLAY-ORIGIN ";
/// The longest origin line read; an address is far shorter.
const ORIGIN_MAX: usize = 96;
/// How long a pipe connection has to say its first bytes.
const ORIGIN_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// An IP address as text (a zone such as `%eth0` dropped, an IPv4-mapped IPv6 address as
/// its IPv4), or `None` for anything else.
fn origin_address(text: &str) -> Option<String> {
    let bare = text.split('%').next().unwrap_or(text);
    bare.parse::<std::net::IpAddr>().ok().map(|_| crate::util::normalize_client_ip(bare))
}

/// The address an SSH login came from, as sshd leaves it in the session's environment:
/// the first word of `SSH_CONNECTION` ("client port server port"), else of `SSH_CLIENT`.
pub fn ssh_origin(ssh_connection: Option<&str>, ssh_client: Option<&str>) -> Option<String> {
    [ssh_connection, ssh_client].into_iter().flatten().find_map(|v| origin_address(v.split_whitespace().next()?))
}

/// A pipe connection's first bytes: the address in the bridge's origin line when it sent
/// one, and the bytes read past it, which are already the WebSocket's. A connection made
/// without the bridge (a Clay on this machine) starts with its WebSocket handshake, and
/// so does one through an older bridge: both are handed back whole.
async fn read_origin<S>(stream: &mut S) -> (Option<String>, Vec<u8>)
where
    S: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mark = ORIGIN_MARK.as_bytes();
    let mut head = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        let seen = head.len().min(mark.len());
        if head[..seen] != mark[..seen] {
            return (None, head);
        }
        // The mark holds no newline, so a line that got here starts with the whole mark.
        if let Some(end) = head.iter().position(|&b| b == b'\n') {
            let origin = origin_address(String::from_utf8_lossy(&head[mark.len()..end]).trim());
            return (origin, head[end + 1..].to_vec());
        }
        if head.len() >= ORIGIN_MAX {
            return (None, head);
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return (None, head),
            Ok(n) => head.extend_from_slice(&chunk[..n]),
        }
    }
}

/// What an SSH client runs, in the order tried, relative to the home directory an SSH exec
/// starts in (OpenSSH, and OpenSSH for Windows): the launchers [`start`] writes.
pub const LAUNCHERS: [&str; 2] = [".clay/sock/bridge", "clay\\sock\\bridge.cmd"];

/// Connections served at once (all of them this account's own).
const MAX_CONNECTIONS: usize = 32;

/// The pipe's directory: `~/.clay/sock` (`~/clay/sock` on Windows). The root's, never an
/// instance's: only the main Clay has a pipe.
pub fn sock_dir() -> PathBuf {
    crate::clay_root_config_path("sock")
}

/// The running pipe, kept by the App. Dropping it stops the accept loop and removes the
/// socket (or the pipe's name) and the launcher; connections already open carry on.
pub struct SshPipe {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    files: Vec<PathBuf>,
    #[cfg(unix)]
    _lock: std::fs::File,
}

impl Drop for SshPipe {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Counts a served connection while it lasts.
struct Live(Arc<AtomicUsize>);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One connection the operating system vouched for, as a WebSocket client of this Clay.
async fn serve<S>(stream: S, state: Arc<crate::http::WsConnectionState>, live: Live)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let _live = live;
    // The bridge's origin line, if this came through one: what `/remote` shows for it.
    let mut stream = stream;
    let Ok((origin, head)) = tokio::time::timeout(ORIGIN_WAIT, read_origin(&mut stream)).await else { return };
    let stream = crate::http::PrefixedStream::new(head, stream);
    let client_id = state.next_client_id();
    let pw_hash = state.password_hash.clone();
    let pw_enabled = *state.password_enabled.read().unwrap();
    // Every rule about addresses sees this machine's own: the origin is only shown.
    let local = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
    let _ = crate::websocket::handle_ws_client_shown(
        stream,
        client_id,
        state.backend.clone(),
        pw_hash,
        pw_enabled,
        state.allow_list.clone(),
        state.whitelisted_host.clone(),
        local,
        state.ban_list.clone(),
        false,
        true,
        origin,
        None,
    ).await;
}

/// Take a connection, or say why not: over the cap. `None` = serve it.
fn over_cap(live: &Arc<AtomicUsize>) -> Option<Live> {
    if live.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
        live.fetch_sub(1, Ordering::SeqCst);
        None
    } else {
        Some(Live(live.clone()))
    }
}

/// The path of the running executable for the launcher. Linux names a replaced file
/// `<path> (deleted)`; the file at `<path>` is then the one to run.
fn exe_for_launcher() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let shown = exe.to_string_lossy();
    if let Some(live) = shown.strip_suffix(" (deleted)") {
        if !exe.exists() {
            return Ok(PathBuf::from(live));
        }
    }
    Ok(exe)
}

// ============================================================================
// Unix: a socket in ~/.clay/sock, the kernel's word on who connected
// ============================================================================

/// Whether a peer the kernel says is `peer` may come in to a Clay run by `own`.
#[cfg(unix)]
pub(crate) fn uid_allowed(peer: u32, own: u32) -> bool {
    peer == own
}

/// What is wrong with the pipe's directory, if anything: it must be a real directory (not
/// a symlink), this account's, and closed to everyone else.
#[cfg(unix)]
pub(crate) fn dir_problem(is_symlink: bool, is_dir: bool, owner: u32, own: u32, mode: u32) -> Option<&'static str> {
    if is_symlink {
        Some("is a symbolic link")
    } else if !is_dir {
        Some("is not a directory")
    } else if owner != own {
        Some("belongs to another account")
    } else if mode & 0o077 != 0 {
        Some("is open to other accounts")
    } else {
        None
    }
}

#[cfg(unix)]
fn own_uid() -> u32 {
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn prepare_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    if let Err(e) = std::fs::symlink_metadata(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("{}: {e}", dir.display()));
        }
        std::fs::DirBuilder::new().mode(0o700).create(dir)
            .map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    match dir_problem(meta.file_type().is_symlink(), meta.is_dir(), meta.uid(), own_uid(), meta.mode()) {
        Some(problem) => Err(format!("{} {problem}", dir.display())),
        None => Ok(()),
    }
}

/// The lock that makes one Clay the pipe's: held for as long as the pipe runs, let go by
/// the kernel when the process ends (or execs: the file is close-on-exec).
#[cfg(unix)]
fn take_lock(path: &Path) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .read(true).write(true).create(true).truncate(false)
        .mode(0o600).custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("another Clay is already serving it".to_string());
    }
    Ok(file)
}

/// Clear the way for a new socket: an old socket (a Clay that ended without tidying up;
/// the lock says none is running) goes, anything else is left alone and refused.
#[cfg(unix)]
fn clear_old_socket(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
        }
        Ok(_) => Err(format!("{} is not a socket; leaving it alone", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// `'...'` for a POSIX shell.
#[cfg(unix)]
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn write_launcher(path: &Path, exe: &Path) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let text = format!(
        "#!/bin/sh\n# Clay's SSH Pipe: an SSH login as this account runs this to reach Clay.\n{ORIGIN_ENV}=1\nexport {ORIGIN_ENV}\nexec {} --ssh-bridge\n",
        sh_quote(&exe.to_string_lossy()),
    );
    let mut file = std::fs::OpenOptions::new()
        .write(true).create(true).truncate(true)
        .mode(0o700).custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Start the pipe for the Clay whose clients `state` reaches.
#[cfg(unix)]
pub fn start(state: Arc<crate::http::WsConnectionState>) -> Result<SshPipe, String> {
    start_in(&sock_dir(), state)
}

#[cfg(unix)]
pub(crate) fn start_in(dir: &Path, state: Arc<crate::http::WsConnectionState>) -> Result<SshPipe, String> {
    use std::os::unix::fs::PermissionsExt;
    prepare_dir(dir)?;
    let lock = take_lock(&dir.join("lock"))?;
    let sock = dir.join("clay.sock");
    clear_old_socket(&sock)?;
    let listener = std::os::unix::net::UnixListener::bind(&sock)
        .map_err(|e| format!("can't listen on {}: {e}", sock.display()))?;
    let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let listener = tokio::net::UnixListener::from_std(listener).map_err(|e| e.to_string())?;
    let launcher = dir.join("bridge");
    write_launcher(&launcher, &exe_for_launcher()?)?;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(accept_loop(listener, state, stop_rx));
    Ok(SshPipe { stop: Some(stop_tx), files: vec![sock, launcher], _lock: lock })
}

#[cfg(unix)]
async fn accept_loop(
    listener: tokio::net::UnixListener,
    state: Arc<crate::http::WsConnectionState>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    let live = Arc::new(AtomicUsize::new(0));
    let own = own_uid();
    loop {
        let accepted = tokio::select! {
            _ = &mut stop => break,
            accepted = listener.accept() => accepted,
        };
        let stream = match accepted {
            Ok((stream, _)) => stream,
            Err(_) => {
                // Out of descriptors or the like: don't spin.
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        };
        let peer = stream.peer_cred().ok().map(|c| c.uid());
        if !peer.is_some_and(|uid| uid_allowed(uid, own)) {
            crate::http::log_remote_event("PEER-REJECT", "ssh-pipe",
                &format!("uid {} is not this account's ({own})", peer.map_or("?".to_string(), |u| u.to_string())));
            continue;
        }
        let Some(counted) = over_cap(&live) else {
            crate::http::log_remote_event("PEER-LIMIT", "ssh-pipe", "too many connections");
            continue;
        };
        tokio::spawn(serve(stream, state.clone(), counted));
    }
}

/// A client's side: open this account's socket and check the Clay behind it runs as this
/// account too.
#[cfg(unix)]
async fn open_own_pipe() -> Result<tokio::net::UnixStream, LocalPipe> {
    open_own_pipe_in(&sock_dir()).await
}

#[cfg(unix)]
async fn open_own_pipe_in(dir: &Path) -> Result<tokio::net::UnixStream, LocalPipe> {
    use std::io::ErrorKind;
    let sock = dir.join("clay.sock");
    let stream = tokio::net::UnixStream::connect(&sock).await.map_err(|e| match e.kind() {
        // No socket, or one left by a Clay that ended without removing it.
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => LocalPipe::Absent,
        _ => LocalPipe::Problem(format!("can't open {}: {e}", sock.display())),
    })?;
    match stream.peer_cred() {
        Ok(cred) if uid_allowed(cred.uid(), own_uid()) => Ok(stream),
        _ => Err(LocalPipe::Problem(format!("{} is not served by this account's Clay", sock.display()))),
    }
}

// ============================================================================
// Windows: a named pipe for this account's SID alone
// ============================================================================

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

    /// A process token's user SID, as bytes (a SID is self-relative, so the bytes are it).
    fn token_sid(process: HANDLE) -> Option<Vec<u8>> {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut len = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            let mut buf = vec![0u8; len as usize];
            let ok = len > 0 && GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) != 0;
            CloseHandle(token);
            if !ok {
                return None;
            }
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let sid = user.User.Sid as *const u8;
            // A SID's size: 8 bytes, then 4 per sub-authority (the count at byte 1).
            let count = *sid.add(1) as usize;
            Some(std::slice::from_raw_parts(sid, 8 + 4 * count).to_vec())
        }
    }

    /// This process's account.
    pub fn own_sid() -> Option<Vec<u8>> {
        unsafe { token_sid(GetCurrentProcess()) }
    }

    /// The account a process (by id) runs as.
    pub fn process_sid(pid: u32) -> Option<Vec<u8>> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let sid = token_sid(process);
            CloseHandle(process);
            sid
        }
    }

    pub fn same_sid(a: &[u8], b: &[u8]) -> bool {
        a.len() == b.len() && unsafe { EqualSid(a.as_ptr() as *mut _, b.as_ptr() as *mut _) != 0 }
    }

    /// A security descriptor granting `sid` alone full access, and nobody else anything
    /// (`D:P` - protected, no inherited entries).
    pub struct UserOnly(PSECURITY_DESCRIPTOR);

    // The descriptor is only read once made, and freed once.
    unsafe impl Send for UserOnly {}
    unsafe impl Sync for UserOnly {}

    impl UserOnly {
        pub fn new(sid: &[u8]) -> Option<UserOnly> {
            unsafe {
                let mut text: *mut u16 = std::ptr::null_mut();
                if ConvertSidToStringSidW(sid.as_ptr() as *mut _, &mut text) == 0 {
                    return None;
                }
                let mut len = 0;
                while *text.add(len) != 0 {
                    len += 1;
                }
                let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
                LocalFree(text.cast());
                let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid_text})").encode_utf16().chain(std::iter::once(0)).collect();
                let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
                if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
                    return None;
                }
                Some(UserOnly(sd))
            }
        }

        pub fn descriptor(&self) -> PSECURITY_DESCRIPTOR {
            self.0
        }
    }

    impl Drop for UserOnly {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0);
            }
        }
    }

    /// The process at the other end of a pipe: the client's (`server_side`) or the server's.
    pub fn pipe_peer_pid(handle: HANDLE, server_side: bool) -> Option<u32> {
        use windows_sys::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};
        let mut pid = 0u32;
        let ok = unsafe {
            if server_side { GetNamedPipeClientProcessId(handle, &mut pid) } else { GetNamedPipeServerProcessId(handle, &mut pid) }
        };
        (ok != 0).then_some(pid)
    }
}

#[cfg(windows)]
fn random_name() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("no random numbers: {e}"))?;
    Ok(format!(r"\\.\pipe\clay-ssh-{}", hex::encode(bytes)))
}

#[cfg(windows)]
fn create_instance(name: &str, sd: &win::UserOnly, first: bool) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use tokio::net::windows::named_pipe::{PipeMode, ServerOptions};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    let mut attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.descriptor(),
        bInheritHandle: 0,
    };
    let mut opts = ServerOptions::new();
    opts.pipe_mode(PipeMode::Byte).reject_remote_clients(true).first_pipe_instance(first);
    unsafe { opts.create_with_security_attributes_raw(name, (&mut attrs as *mut SECURITY_ATTRIBUTES).cast()) }
}

#[cfg(windows)]
fn write_launcher(path: &Path, exe: &Path) -> Result<(), String> {
    // `%` would be expanded in a .cmd file; a path can't hold `"`.
    let exe = exe.to_string_lossy().replace('%', "%%");
    let text = format!("@rem Clay's SSH Pipe: an SSH login as this account runs this to reach Clay.\r\n@set {ORIGIN_ENV}=1\r\n@\"{exe}\" --ssh-bridge\r\n");
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(windows)]
pub fn start(state: Arc<crate::http::WsConnectionState>) -> Result<SshPipe, String> {
    let dir = sock_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let own = win::own_sid().ok_or("can't read this account's SID")?;
    let sd = win::UserOnly::new(&own).ok_or("can't make the pipe's access list")?;
    let name = random_name()?;
    let first = create_instance(&name, &sd, true).map_err(|e| format!("can't make the pipe: {e}"))?;
    let name_file = dir.join("pipe-name");
    crate::util::write_secret_file(&name_file, name.as_bytes()).map_err(|e| format!("{}: {e}", name_file.display()))?;
    let launcher = dir.join("bridge.cmd");
    write_launcher(&launcher, &exe_for_launcher()?)?;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(accept_loop(first, name, sd, own, state, stop_rx));
    Ok(SshPipe { stop: Some(stop_tx), files: vec![name_file, launcher] })
}

#[cfg(windows)]
async fn accept_loop(
    mut server: tokio::net::windows::named_pipe::NamedPipeServer,
    name: String,
    sd: win::UserOnly,
    own: Vec<u8>,
    state: Arc<crate::http::WsConnectionState>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    use std::os::windows::io::AsRawHandle;
    let live = Arc::new(AtomicUsize::new(0));
    loop {
        let connected = tokio::select! {
            _ = &mut stop => break,
            connected = server.connect() => connected,
        };
        // The next instance first, so the next client finds one.
        let next = match create_instance(&name, &sd, false) {
            Ok(next) => next,
            Err(e) => {
                crate::http::log_remote_event("PEER-SOCKET", "ssh-pipe", &format!("can't make another pipe instance: {e}"));
                break;
            }
        };
        let client = std::mem::replace(&mut server, next);
        if connected.is_err() {
            continue;
        }
        let peer = win::pipe_peer_pid(client.as_raw_handle() as _, true).and_then(win::process_sid);
        if !peer.as_deref().is_some_and(|sid| win::same_sid(sid, &own)) {
            crate::http::log_remote_event("PEER-REJECT", "ssh-pipe", "a client of another account");
            continue;
        }
        let Some(counted) = over_cap(&live) else {
            crate::http::log_remote_event("PEER-LIMIT", "ssh-pipe", "too many connections");
            continue;
        };
        tokio::spawn(serve(client, state.clone(), counted));
    }
}

/// A client's side: the pipe named in this account's `sock\pipe-name`, served by a process
/// of this account.
#[cfg(windows)]
async fn open_own_pipe() -> Result<tokio::net::windows::named_pipe::NamedPipeClient, LocalPipe> {
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::ClientOptions;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_PIPE_BUSY: i32 = 231;
    let name = std::fs::read_to_string(sock_dir().join("pipe-name")).map_err(|_| LocalPipe::Absent)?;
    let name = name.trim();
    if !name.starts_with(r"\\.\pipe\clay-ssh-") {
        return Err(LocalPipe::Absent);
    }
    // Every instance taken this moment: wait a little, never for good.
    let busy_until = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let client = loop {
        match ClientOptions::new().open(name) {
            Ok(client) => break client,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tokio::time::Instant::now() < busy_until => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND) => return Err(LocalPipe::Absent),
            Err(e) => return Err(LocalPipe::Problem(format!("can't open {name}: {e}"))),
        }
    };
    let own = win::own_sid().ok_or_else(|| LocalPipe::Problem("can't read this account's SID".to_string()))?;
    let server = win::pipe_peer_pid(client.as_raw_handle() as _, false).and_then(win::process_sid);
    if !server.as_deref().is_some_and(|sid| win::same_sid(sid, &own)) {
        return Err(LocalPipe::Problem(format!("{name} is not served by this account's Clay")));
    }
    Ok(client)
}

#[cfg(not(any(unix, windows)))]
pub fn start(_state: Arc<crate::http::WsConnectionState>) -> Result<SshPipe, String> {
    Err("not on this system".to_string())
}

// ============================================================================
// Opening it from this machine: clay --ssh-bridge, and a Clay started with no host
// ============================================================================

/// Why this account's pipe couldn't be opened ([`open_local`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalPipe {
    /// None there: the SSH Pipe is off or no Clay is running (a socket a crashed Clay left
    /// behind counts). A start with no host then goes on without a word.
    Absent,
    /// One is there and can't be used (another account's, a file that won't open).
    Problem(String),
}

impl LocalPipe {
    pub fn message(&self) -> String {
        match self {
            LocalPipe::Absent => "no Clay with its SSH Pipe on is running here (Settings > Web > SSH Pipe)".to_string(),
            LocalPipe::Problem(why) => why.clone(),
        }
    }
}

/// A connection to this account's running Clay.
pub trait PipeIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> PipeIo for T {}
pub type PipeStream = Box<dyn PipeIo>;

/// Open this account's running Clay through its pipe, checked to be this account's at both
/// ends: what `--ssh-bridge` carries and what a Clay started here with no host attaches
/// through. Logged in with the peer login (`ServerHello.peer_login`).
pub async fn open_local() -> Result<PipeStream, LocalPipe> {
    #[cfg(any(unix, windows))]
    {
        let pipe = open_own_pipe().await?;
        Ok(Box::new(pipe))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(LocalPipe::Absent)
    }
}

// ============================================================================
// The in-process link: a GUI's windows and the Clay in their own process
// ============================================================================
//
// User request 2026-12-15: the GUIs no longer turn the web server on ("This should not be
// done and should only be invoked if the user specifically adds it"). Their windows reached
// the Clay they run through its web port, so the server was forced on, listening on every
// interface. Now a window's connection is a pair of in-memory pipes into the same
// `serve` as the SSH Pipe's: no socket, nothing another program or account can open, and
// the peer login, since the process vouches for both ends. The web server is the user's
// to switch on, and a window never notices it come or go.

/// The Clay this process runs for its GUI (`App::open_in_process_link`): its client table,
/// the runtime it runs on, and its connections' count.
struct InProcess {
    state: Arc<crate::http::WsConnectionState>,
    runtime: tokio::runtime::Handle,
    live: Arc<AtomicUsize>,
}

static IN_PROCESS: std::sync::Mutex<Option<InProcess>> = std::sync::Mutex::new(None);

/// Bytes either half of an in-process connection holds before its writer waits.
const IN_PROCESS_BUFFER: usize = 256 * 1024;

/// Take connections from this process's GUI (called on the Clay's own runtime, once it is
/// ready for clients).
pub(crate) fn serve_in_process(state: Arc<crate::http::WsConnectionState>) {
    let link = InProcess { state, runtime: tokio::runtime::Handle::current(), live: Arc::new(AtomicUsize::new(0)) };
    *IN_PROCESS.lock().unwrap_or_else(|p| p.into_inner()) = Some(link);
}

/// Whether the Clay in this process takes its GUI's connections yet.
pub fn in_process_ready() -> bool {
    IN_PROCESS.lock().unwrap_or_else(|p| p.into_inner()).is_some()
}

/// A new connection to the Clay this process runs, for one of its GUI's windows: a
/// WebSocket like a pipe's, logged in with the peer login (`ServerHello.peer_login`).
pub fn open_in_process() -> Result<PipeStream, String> {
    let guard = IN_PROCESS.lock().unwrap_or_else(|p| p.into_inner());
    let Some(link) = guard.as_ref() else {
        return Err("the Clay in this process isn't running".to_string());
    };
    let Some(live) = over_cap(&link.live) else {
        return Err(format!("the Clay in this process already has {MAX_CONNECTIONS} windows connected"));
    };
    let (window, clay) = tokio::io::duplex(IN_PROCESS_BUFFER);
    link.runtime.spawn(serve(clay, link.state.clone(), live));
    Ok(Box::new(window))
}

/// `clay --ssh-bridge`, as an SSH login runs it through the launcher: open the pipe, say
/// [`BRIDGE_HELLO`], then carry stdin to the pipe and the pipe to stdout until either
/// side ends. Nothing else of a start - no settings, no files, no terminal.
pub async fn run_bridge() -> ! {
    use tokio::io::AsyncWriteExt;
    let mut pipe = match open_local().await {
        Ok(pipe) => pipe,
        Err(e) => {
            eprintln!("clay: {}", e.message());
            crate::crashlog::exit_process(1, "ssh bridge: no pipe");
        }
    };
    // Where this SSH login came from, for the Clay that said it reads the line.
    if std::env::var_os(ORIGIN_ENV).is_some() {
        let var = |name: &str| std::env::var(name).ok();
        if let Some(origin) = ssh_origin(var("SSH_CONNECTION").as_deref(), var("SSH_CLIENT").as_deref()) {
            if pipe.write_all(format!("{ORIGIN_MARK}{origin}\n").as_bytes()).await.is_err() {
                crate::crashlog::exit_process(1, "ssh bridge: the pipe closed");
            }
        }
    }
    let mut stdout = tokio::io::stdout();
    if stdout.write_all(format!("{BRIDGE_HELLO}\n").as_bytes()).await.is_err() || stdout.flush().await.is_err() {
        crate::crashlog::exit_process(1, "ssh bridge: no stdout");
    }
    let (mut from_pipe, mut to_pipe) = tokio::io::split(pipe);
    let up = async move {
        let mut stdin = tokio::io::stdin();
        let _ = tokio::io::copy(&mut stdin, &mut to_pipe).await;
        let _ = to_pipe.shutdown().await;
    };
    let down = async {
        let _ = tokio::io::copy(&mut from_pipe, &mut stdout).await;
        let _ = stdout.flush().await;
    };
    tokio::pin!(down);
    tokio::select! {
        // The SSH client is gone. A Unix socket's half-close ends the server's side and so
        // `down`; a Windows named pipe can't be half-closed, so the server would only notice
        // at its next keepalive: a moment for its last bytes, then this bridge ends.
        _ = up => {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), &mut down).await;
        }
        _ = &mut down => {}
    }
    crate::crashlog::exit_process(0, "ssh bridge closed")
}

/// Where the bridge's hello stands in what an SSH client has read (`after_hello`).
#[derive(Debug, PartialEq, Eq)]
pub enum Hello<'a> {
    /// Found: the bytes after it, already the pipe's.
    Found(&'a [u8]),
    /// Not yet.
    Waiting,
    /// Not coming: too much else came first.
    NotClay,
}

/// What the SSH client reads before the pipe's bytes: anything a login shell printed, then
/// the bridge's hello line.
pub fn after_hello(received: &[u8]) -> Hello<'_> {
    const MAX_CHATTER: usize = 4096;
    let mut start = 0;
    while let Some(end) = received[start..].iter().position(|&b| b == b'\n') {
        let line = &received[start..start + end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line == BRIDGE_HELLO.as_bytes() {
            return Hello::Found(&received[start + end + 1..]);
        }
        start += end + 1;
    }
    if received.len() > MAX_CHATTER {
        Hello::NotClay
    } else {
        Hello::Waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hello_is_found_after_any_chatter() {
        assert_eq!(after_hello(b"CLAY-BRIDGE 1\nGET /"), Hello::Found(b"GET /"));
        assert_eq!(after_hello(b"Welcome!\r\nlast login\nCLAY-BRIDGE 1\r\nxy"), Hello::Found(b"xy"));
        assert_eq!(after_hello(b"CLAY-BRIDGE 1\n"), Hello::Found(b""));
        assert_eq!(after_hello(b"CLAY-BRIDGE"), Hello::Waiting, "not a whole line yet");
        assert_eq!(after_hello(b"motd\nCLAY-BRIDGE 2\n"), Hello::Waiting, "another version is not ours");
        assert_eq!(after_hello(b"sh: .clay/sock/bridge: not found\n"), Hello::Waiting);
        assert_eq!(after_hello(&[b'x'; 5000]), Hello::NotClay, "chatter has a limit");
    }

    #[cfg(unix)]
    /// User report 2026-12-11: `/remote` said 127.0.0.1 for a GUI attached over SSH.
    #[test]
    fn the_ssh_logins_address_is_read_from_sshds_environment() {
        assert_eq!(ssh_origin(Some("203.0.113.9 51234 192.168.1.20 22"), None).as_deref(), Some("203.0.113.9"));
        // SSH_CLIENT ("client port serverport") when SSH_CONNECTION is missing or no address.
        assert_eq!(ssh_origin(None, Some("198.51.100.7 40000 22")).as_deref(), Some("198.51.100.7"));
        assert_eq!(ssh_origin(Some("nonsense 1 2 3"), Some("198.51.100.7 40000 22")).as_deref(), Some("198.51.100.7"));
        // IPv6, a zone dropped, an IPv4-mapped address as its IPv4.
        assert_eq!(ssh_origin(Some("2001:db8::1 51234 2001:db8::2 22"), None).as_deref(), Some("2001:db8::1"));
        assert_eq!(ssh_origin(Some("fe80::1%eth0 51234 fe80::2%eth0 22"), None).as_deref(), Some("fe80::1"));
        assert_eq!(ssh_origin(Some("::ffff:203.0.113.9 51234 ::1 22"), None).as_deref(), Some("203.0.113.9"));
        // Only an address: never a name, and never more than the address itself, so what
        // goes into the pipe is one line whatever the variable held.
        for bad in ["", "   ", "example.org 1 2 3", "$(reboot) 1 2 3", "203.0.113.9;x 1 2 3"] {
            assert_eq!(ssh_origin(Some(bad), None), None, "{bad:?}");
        }
        assert_eq!(ssh_origin(Some("203.0.113.9\nCLAY-ORIGIN 1.2.3.4 1 2 3"), None).as_deref(), Some("203.0.113.9"));
        assert_eq!(ssh_origin(None, None), None, "not an SSH login: a Clay on this machine");
    }

    /// The server's side: an origin line is taken off the front, and a connection without
    /// one (a local attach, or an older bridge) keeps every byte it sent.
    #[tokio::test]
    async fn the_origin_line_is_read_and_anything_else_is_left_alone() {
        async fn read(sent: &[&[u8]]) -> (Option<String>, Vec<u8>) {
            use tokio::io::AsyncWriteExt;
            let (mut near, mut far) = tokio::io::duplex(4096);
            let sent: Vec<Vec<u8>> = sent.iter().map(|p| p.to_vec()).collect();
            // The far end writes its pieces and closes, as a peer that has no more to say.
            tokio::spawn(async move {
                for piece in sent {
                    far.write_all(&piece).await.unwrap();
                    far.flush().await.unwrap();
                    tokio::task::yield_now().await;
                }
            });
            read_origin(&mut near).await
        }
        let handshake = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
        // The bridge's line, then the client's handshake - in one read or several.
        let line = b"CLAY-ORIGIN 203.0.113.9\n";
        assert_eq!(read(&[&[line.as_slice(), handshake.as_slice()].concat()]).await, (Some("203.0.113.9".into()), handshake.to_vec()));
        assert_eq!(read(&[b"CLAY-OR", b"IGIN 203.0", b".113.9\nGET /", b" HTTP/1.1\r\n"]).await, (Some("203.0.113.9".into()), b"GET /".to_vec()));
        // No line: the handshake comes back whole, from its first byte.
        assert_eq!(read(&[handshake]).await, (None, handshake.to_vec()));
        assert_eq!(read(&[b"C"]).await.0, None);
        // A line that isn't an address is taken off and shows nothing.
        assert_eq!(read(&[b"CLAY-ORIGIN not-an-address\nGET /"]).await, (None, b"GET /".to_vec()));
        // Nothing reads without end for a newline that never comes.
        let long = [b"CLAY-ORIGIN ".as_slice(), &[b'1'; 200]].concat();
        let (origin, back) = read(&[&long]).await;
        assert_eq!((origin, back.len()), (None, 200 + ORIGIN_MARK.len()));
    }

    #[test]
    fn only_this_account_and_a_closed_directory_pass() {
        assert!(uid_allowed(1000, 1000));
        assert!(!uid_allowed(0, 1000), "not even root's peer: only this account");
        assert!(!uid_allowed(1001, 1000));
        assert_eq!(dir_problem(false, true, 1000, 1000, 0o40700), None);
        assert!(dir_problem(true, false, 1000, 1000, 0o120777).is_some(), "a symlink");
        assert!(dir_problem(false, false, 1000, 1000, 0o100600).is_some(), "a file");
        assert!(dir_problem(false, true, 1001, 1000, 0o40700).is_some(), "another account's");
        assert!(dir_problem(false, true, 1000, 1000, 0o40750).is_some(), "group may enter");
        assert!(dir_problem(false, true, 1000, 1000, 0o40701).is_some(), "others may enter");
    }

    #[cfg(unix)]
    #[test]
    fn the_launcher_quotes_its_path_for_the_shell() {
        assert_eq!(sh_quote("/opt/clay/clay"), "'/opt/clay/clay'");
        assert_eq!(sh_quote("/home/o'brien/clay"), "'/home/o'\\''brien/clay'");
    }

    #[cfg(unix)]
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clay-sshpipe-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The directory's checks on real files: made 0700 when missing; refused when it is a
    /// symlink or open to others; an old socket replaced, never a plain file.
    #[cfg(unix)]
    #[test]
    fn the_pipe_directory_is_made_closed_and_checked() {
        use std::os::unix::fs::PermissionsExt;
        let base = scratch("dir");
        let sock = base.join("sock");
        prepare_dir(&sock).unwrap();
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o700);

        let open = base.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare_dir(&open).unwrap_err().contains("open to other accounts"));

        let link = base.join("link");
        std::os::unix::fs::symlink(&sock, &link).unwrap();
        assert!(prepare_dir(&link).unwrap_err().contains("symbolic link"));

        let file = sock.join("clay.sock");
        std::fs::write(&file, "not a socket").unwrap();
        assert!(clear_old_socket(&file).is_err());
        assert!(file.exists(), "a file that isn't a socket is never removed");
        std::fs::remove_file(&file).unwrap();
        let old = std::os::unix::net::UnixListener::bind(&file).unwrap();
        drop(old);
        clear_old_socket(&file).unwrap();
        assert!(!file.exists(), "an old socket goes");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// One Clay holds the pipe's lock; a second is refused until the first lets go.
    #[cfg(unix)]
    #[test]
    fn one_clay_holds_the_pipe() {
        let base = scratch("lock");
        let first = take_lock(&base.join("lock")).unwrap();
        assert!(take_lock(&base.join("lock")).is_err());
        drop(first);
        // The lock goes with the last copy of the open file. A test running alongside
        // that starts a program holds a copy from its fork until its exec (the file is
        // close-on-exec), so the lock may outlive the drop by a moment: this failed
        // once in a few dozen runs (2026-12-11).
        let retaken = (0..100).any(|_| {
            take_lock(&base.join("lock")).is_ok() || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        });
        assert!(retaken, "the lock is free once its holder lets go");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// No socket, or one a Clay left behind when it ended, is no pipe at all: a start with
    /// no host goes on without a word (user ruling 2026-12-03).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_missing_or_stale_socket_is_no_pipe() {
        let dir = scratch("stale");
        assert_eq!(open_own_pipe_in(&dir).await.err(), Some(LocalPipe::Absent));
        drop(std::os::unix::net::UnixListener::bind(dir.join("clay.sock")).unwrap());
        assert!(dir.join("clay.sock").exists(), "the socket file stays behind");
        // The listener lives on for a moment in any child a test alongside has just
        // forked (until its exec), and a connect still succeeds until then: this failed
        // twice on a busy machine (2026-12-11). Stale within a second is stale.
        let mut answer = open_own_pipe_in(&dir).await.err();
        for _ in 0..100 {
            if answer.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            answer = open_own_pipe_in(&dir).await.err();
        }
        assert_eq!(answer, Some(LocalPipe::Absent));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole way in: a connection to the socket is this account's, its hello says
    /// `peer_login`, and a login with no credential succeeds - with no password set at all.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_connection_through_the_socket_logs_in_without_a_password() {
        use crate::websocket::{WsClientInfo, WsMessage};
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Raw;
        let base = scratch("socket");
        let dir = base.join("sock");
        let clients: Arc<std::sync::RwLock<std::collections::HashMap<u64, WsClientInfo>>> = Default::default();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(crate::http::WsConnectionState {
            backend: crate::http::Backend::Single { clients: clients.clone(), event_tx },
            next_client_id: Arc::new(std::sync::Mutex::new(1)),
            password_hash: Arc::new(std::sync::RwLock::new(String::new())),
            password_enabled: Arc::new(std::sync::RwLock::new(false)),
            allow_list: Default::default(),
            whitelisted_host: Default::default(),
            ban_list: crate::http::BanList::new(),
        });
        let pipe = start_in(&dir, state).unwrap();
        assert!(dir.join("bridge").exists(), "the launcher is written");

        let stream = open_own_pipe_in(&dir).await.unwrap();
        let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream).await.unwrap();
        let (mut sink, mut source) = ws.split();
        let read = |m: Option<Result<Raw, _>>| match m {
            Some(Ok(Raw::Text(t))) => serde_json::from_str::<WsMessage>(&t).ok(),
            _ => None,
        };
        let hello = read(source.next().await);
        assert!(matches!(hello, Some(WsMessage::ServerHello { peer_login: true, .. })), "{hello:?}");
        let login = WsMessage::AuthRequest {
            username: None, password_hash: String::new(), current_world: None, auth_key: None,
            request_key: false, challenge_response: true, resume: Vec::new(), resume_epochs: Vec::new(),
            client_version: String::new(), client_uid: String::new(), instance_id: String::new(),
            interface_key: String::new(),
            login2: None,
        };
        sink.send(Raw::Text(serde_json::to_string(&login).unwrap())).await.unwrap();
        let answer = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(WsMessage::AuthResponse { success, .. }) = read(source.next().await) {
                    return success;
                }
            }
        }).await.unwrap();
        assert!(answer, "this account's own connection needs no password");
        let forwarded = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(crate::AppEvent::WsClientMessage(_, msg)) = event_rx.recv().await {
                    return matches!(*msg, WsMessage::AuthRequest { .. });
                }
            }
        }).await.unwrap();
        assert!(forwarded, "the login goes on to the App for its InitialState");
        let shown = || -> Vec<String> {
            let mut all: Vec<(u64, String)> = clients.read().unwrap().iter().map(|(id, c)| (*id, c.ip_address.clone())).collect();
            all.sort();
            all.into_iter().map(|(_, ip)| ip).collect()
        };
        assert_eq!(shown(), ["127.0.0.1"], "a Clay on this machine is shown as this machine");

        // Through the bridge of an SSH login: its origin line, then the same WebSocket.
        // `/remote` shows where the login came from (user report 2026-12-11), and the
        // login is still the pipe's own.
        let mut stream = open_own_pipe_in(&dir).await.unwrap();
        tokio::io::AsyncWriteExt::write_all(&mut stream, b"CLAY-ORIGIN 203.0.113.9\n").await.unwrap();
        let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream).await.unwrap();
        let (_sink2, mut source2) = ws.split();
        let hello = read(source2.next().await);
        assert!(matches!(hello, Some(WsMessage::ServerHello { peer_login: true, .. })), "{hello:?}");
        assert_eq!(shown(), ["127.0.0.1", "203.0.113.9"]);

        // The launcher tells the bridge it runs that this Clay reads the line.
        let fake = base.join("fake-clay");
        std::fs::write(&fake, "#!/bin/sh\necho \"origin=$CLAY_BRIDGE_ORIGIN args=$*\"\n").unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let launcher = base.join("launcher");
        write_launcher(&launcher, &fake).unwrap();
        // Read to the end of its output, never `output()`: that also waits for the exit
        // status, which `platform::reap_zombie_children` may have taken first when a test
        // alongside runs an App's loop ("No child processes", twice in thirty busy runs).
        let mut child = std::process::Command::new("/bin/sh")
            .arg(&launcher)
            .env_remove(ORIGIN_ENV)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut printed = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut printed).unwrap();
        let _ = child.wait();
        assert_eq!(printed.trim(), "origin=1 args=--ssh-bridge");

        drop(pipe);
        assert!(!dir.join("clay.sock").exists() && !dir.join("bridge").exists(), "stopping tidies up");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A GUI's window and the Clay in its own process (user request 2026-12-15: the GUIs no
    /// longer switch the web server on for their window): a connection with no socket and
    /// no port, whose hello says `peer_login` and whose login needs no password - with none
    /// set at all - shown as this machine. The only test that opens the process's link.
    #[tokio::test]
    async fn a_window_in_this_process_logs_in_with_no_port_and_no_password() {
        use crate::websocket::{WsClientInfo, WsMessage};
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Raw;
        let clients: Arc<std::sync::RwLock<std::collections::HashMap<u64, WsClientInfo>>> = Default::default();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(crate::http::WsConnectionState {
            backend: crate::http::Backend::Single { clients: clients.clone(), event_tx },
            next_client_id: Arc::new(std::sync::Mutex::new(1)),
            password_hash: Arc::new(std::sync::RwLock::new(String::new())),
            password_enabled: Arc::new(std::sync::RwLock::new(false)),
            allow_list: Default::default(),
            whitelisted_host: Default::default(),
            ban_list: crate::http::BanList::new(),
        });
        serve_in_process(state);
        assert!(in_process_ready());

        let read = |m: Option<Result<Raw, _>>| match m {
            Some(Ok(Raw::Text(t))) => serde_json::from_str::<WsMessage>(&t).ok(),
            _ => None,
        };
        // Two windows at once (the WebView's popups each open their own).
        for window in 1..=2 {
            let stream = open_in_process().unwrap();
            let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream).await.unwrap();
            let (mut sink, mut source) = ws.split();
            let hello = read(source.next().await);
            assert!(matches!(hello, Some(WsMessage::ServerHello { peer_login: true, .. })), "{hello:?}");
            let login = WsMessage::AuthRequest {
                username: None, password_hash: String::new(), current_world: None, auth_key: None,
                request_key: false, challenge_response: true, resume: Vec::new(), resume_epochs: Vec::new(),
                client_version: String::new(), client_uid: String::new(), instance_id: String::new(),
                interface_key: String::new(),
                login2: None,
            };
            sink.send(Raw::Text(serde_json::to_string(&login).unwrap())).await.unwrap();
            let answer = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    if let Some(WsMessage::AuthResponse { success, .. }) = read(source.next().await) {
                        return success;
                    }
                }
            }).await.unwrap();
            assert!(answer, "window {window}: its own process needs no password");
            let forwarded = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    if let Some(crate::AppEvent::WsClientMessage(_, msg)) = event_rx.recv().await {
                        return matches!(*msg, WsMessage::AuthRequest { .. });
                    }
                }
            }).await.unwrap();
            assert!(forwarded, "the login goes on to the App for its InitialState");
            // Kept open, so the next window is a second connection.
            std::mem::forget((sink, source));
        }
        let shown: Vec<String> = clients.read().unwrap().values().map(|c| c.ip_address.clone()).collect();
        assert_eq!(shown, ["127.0.0.1", "127.0.0.1"], "this machine: the GUI's own window (App::own_gui_client)");
    }
}
