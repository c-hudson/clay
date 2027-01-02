
// ============================================================================
// Security helpers: constant-time comparison, owner-only file permissions
// ============================================================================
//
// Shared by main.rs and persistence.rs (and http.rs / websocket.rs for the
// comparison helper) so the same hardening lives in one place instead of being
// re-implemented per call site.

/// A remote Clay as `--console=`, `--grep=`, `--gui=` and `/import` take it:
/// `[ws://|wss://]host[:port][/path]`, port 9000 by default. The path is the server's
/// web path (`web_path`), `clay` unless given: a server reached from another machine takes
/// a WebSocket only at `/{web_path}/ws` (any path in legacy mode, an empty web path), and
/// drops anything else without a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAddr {
    /// `ws` or `wss`, when the address gave one.
    pub scheme: Option<&'static str>,
    /// `host:port`: what the server's certificate pin is kept under, and what's shown.
    pub host_port: String,
    /// The server's web path.
    pub web_path: String,
}

impl RemoteAddr {
    pub fn parse(addr: &str) -> RemoteAddr {
        let addr = addr.trim();
        let (scheme, rest) = if let Some(r) = addr.strip_prefix("wss://") {
            (Some("wss"), r)
        } else if let Some(r) = addr.strip_prefix("ws://") {
            (Some("ws"), r)
        } else {
            (None, addr)
        };
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], rest[i..].trim_matches('/')),
            None => (rest, ""),
        };
        // `host:port/clay/ws` names the same endpoint as `host:port/clay`.
        let path = path.strip_suffix("/ws").unwrap_or(path).trim_matches('/');
        RemoteAddr {
            scheme,
            host_port: if host_port.contains(':') { host_port.to_string() } else { format!("{host_port}:9000") },
            web_path: if path.is_empty() || path == "ws" { "clay".to_string() } else { path.to_string() },
        }
    }

    /// The WebSocket URL over `scheme` (`ws` or `wss`).
    pub fn url(&self, scheme: &str) -> String {
        format!("{scheme}://{}/{}/ws", self.host_port, self.web_path)
    }

    /// What to add to a failed connection's message when the server may have dropped it
    /// for its path: a hint at the web path, or nothing.
    pub fn path_hint(&self, error: &tokio_tungstenite::tungstenite::Error) -> String {
        use tokio_tungstenite::tungstenite::{error::ProtocolError, Error};
        let dropped = match error {
            Error::Io(e) => matches!(e.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset),
            Error::Protocol(ProtocolError::HandshakeIncomplete | ProtocolError::ResetWithoutClosingHandshake) => true,
            Error::ConnectionClosed | Error::AlreadyClosed => true,
            _ => false,
        };
        if dropped {
            format!(" (the server closed the connection without answering: if its web path isn't '{}', give it after the port, as {}/<web path>)",
                self.web_path, self.host_port)
        } else {
            String::new()
        }
    }
}

/// Host part of a Clay address: `ws://host:port/path`, `wss://...`, `host:port`,
/// `host`, `[v6]:port`. Used to decide whether plaintext `ws://` is acceptable.
pub fn host_of_addr(addr: &str) -> &str {
    let rest = addr.trim();
    let rest = rest.strip_prefix("wss://").or_else(|| rest.strip_prefix("ws://")).unwrap_or(rest);
    let rest = rest.split('/').next().unwrap_or(rest);
    if let Some(v6) = rest.strip_prefix('[') {
        return v6.split(']').next().unwrap_or(v6);
    }
    // A bare IPv6 literal has several colons and no port.
    if rest.matches(':').count() > 1 {
        return rest;
    }
    rest.split(':').next().unwrap_or(rest)
}

/// True when `host` can only mean this machine. Plaintext `ws://` is allowed only
/// to such a host: anywhere else the login, the auth key and every settings
/// message would cross the network unencrypted.
pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if h == "localhost" {
        return true;
    }
    h.parse::<std::net::IpAddr>().map(|ip| crate::websocket::is_loopback_ip(&ip)).unwrap_or(false)
}

/// This machine's host name as the system reports it, empty when there is none (TF's
/// `gethostname()`, and `App::server_id`).
#[cfg(unix)]
pub fn system_host_name() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is ours and its length is passed; gethostname writes at most that.
    unsafe {
        if libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            return String::from_utf8_lossy(&buf[..end]).into_owned();
        }
    }
    String::new()
}
#[cfg(not(unix))]
pub fn system_host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// This running program's id, the same all its life and for each of its windows
/// (`AuthRequest.instance_id`): what tells two GUIs on one machine apart, which share
/// their `client_uid`.
pub fn process_instance_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let mut bytes = [0u8; 8];
        let _ = getrandom::getrandom(&mut bytes);
        format!("p-{}-{}", std::process::id(), hex::encode(bytes))
    })
}

/// Whether a Clay password is easy to guess: said where one is set, never refused. The login
/// makes each guess slow (src/login2.rs), which helps a fair password and not one that is
/// among the first million tried.
pub fn weak_password(password: &str) -> bool {
    const COMMON: [&str; 16] = [
        "password", "passwordpassword", "passw0rd", "qwertyuiop", "qwertyuiopasdfghjkl", "qwerty", "letmein", "iloveyou",
        "administrator", "welcome", "changeme", "trustno", "sunshine", "abcdefghijkl", "football", "superman",
    ];
    let lower = password.to_lowercase();
    // "Password2026!" is "password" with the usual tail.
    let word = lower.trim_end_matches(|c: char| !c.is_alphabetic());
    let distinct: std::collections::HashSet<char> = lower.chars().collect();
    password.chars().count() < 12 || distinct.len() < 5 || word.chars().count() < 4 || COMMON.contains(&word)
}

/// What is said of one (`App::warn_weak_password`).
pub const WEAK_PASSWORD: &str = "That password is easy to guess: it is under 12 characters, or a common one. It works, but a longer one, such as four unrelated words, is much safer.";

/// Constant-time byte comparison — avoids leaking a secret's length or
/// prefix-match progress via timing. Unlike a naive `a == b` (or a compare
/// that early-returns on a length mismatch), this always walks the full
/// length of the longer input, folding the length-mismatch itself into the
/// result instead of branching on it up front.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: u8 = (a.len() != b.len()) as u8;
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= x ^ y;
    }
    diff == 0
}

/// Create (or truncate) `path` for writing with owner-only permissions, returning the
/// open file handle so callers that write incrementally (e.g. `writeln!` in a loop) don't
/// have to buffer the whole file in memory first.
///
/// Unix: the file is created with mode `0o600` directly via `O_CREAT` — there is no
/// window where it's briefly world-readable (mirrors the pattern already used for
/// `~/.clay/secure.key` in `persistence.rs`).
/// Windows: created normally, then best-effort restricted to the owner (see
/// `restrict_to_owner_windows` below — currently a documented no-op; matches prior
/// behavior rather than blocking the build on a Windows ACL API).
pub fn secure_create_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        restrict_to_owner_windows(path);
        Ok(f)
    }
}

/// Open `path` for appending, creating it with owner-only permissions if it doesn't
/// already exist yet (used for the debug-mode `settings-audit.log`, which is opened
/// repeatedly across the process lifetime rather than truncated).
pub fn secure_append_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        let existed = path.exists();
        let f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        if !existed {
            restrict_to_owner_windows(path);
        }
        Ok(f)
    }
}

/// Write `bytes` to `path` as a new/truncated file, restricted to owner-only permissions
/// (see `secure_create_file`). For secrets that already exist as a complete in-memory
/// buffer (a generated key, a PEM-encoded cert/key) — the incremental writers
/// (`settings.dat`, `multiuser.dat`) use `secure_create_file` directly instead.
pub fn write_secret_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = secure_create_file(path)?;
    f.write_all(bytes)
}

/// Best-effort owner-only ACL on Windows.
///
/// TODO: not yet implemented. A proper fix would call `SetNamedSecurityInfoW` (or the
/// `windows`/`windows-acl` crate) to install a DACL granting `FILE_ALL_ACCESS` only to
/// the current user SID, replacing the default inherited ACL (which is typically
/// readable by other local accounts/Administrators). Left as a no-op for now — this
/// matches Clay's existing (unhardened) behavior on Windows for these files rather than
/// blocking the build on an ACL API that isn't already a dependency. Unix (the primary
/// deployment target for multiuser/server mode, per CLAUDE.md) gets the real fix above.
#[cfg(not(unix))]
fn restrict_to_owner_windows(_path: &std::path::Path) {}

/// Get the binary name of the current executable
pub fn get_binary_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "client".to_string())
}

/// Strip ANSI escape codes from a string: ESC and the character after it, or ESC `[` up to
/// and including the first alphabetic character or `~` (a run of ESCs is one ESC; the end
/// of the text ends a sequence). Every per-line search goes through `strip_ansi_reuse`
/// instead, which doesn't allocate for a line with no escape code.
pub fn strip_ansi_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    push_ansi_stripped(s, &mut out);
    out
}

/// `strip_ansi_codes` for a loop over many lines: `s` itself when it holds no escape code,
/// else `buf` (cleared first) filled with the stripped text. A search over a million lines
/// then allocates nothing per line.
pub fn strip_ansi_reuse<'a>(s: &'a str, buf: &'a mut String) -> &'a str {
    if !s.contains('\x1b') {
        return s;
    }
    buf.clear();
    push_ansi_stripped(s, buf);
    buf
}

/// Appends `s` without its escape codes, copying the runs between them whole. Recognises a
/// sequence exactly as the char-by-char version did (kept as the test oracle).
fn push_ansi_stripped(s: &str, out: &mut String) {
    let mut rest = s;
    while let Some(at) = rest.find('\x1b') {
        out.push_str(&rest[..at]);
        let mut chars = rest[at + 1..].chars();
        let mut used = at + 1;
        loop {
            match chars.next() {
                // ESC last: nothing follows to keep.
                None => return,
                // A run of ESCs is one: the last of them starts the sequence.
                Some('\x1b') => used += 1,
                Some('[') => {
                    used += 1;
                    for c in chars.by_ref() {
                        used += c.len_utf8();
                        if c.is_alphabetic() || c == '~' {
                            break;
                        }
                    }
                    break;
                }
                Some(c) => {
                    used += c.len_utf8();
                    break;
                }
            }
        }
        rest = &rest[used..];
    }
    out.push_str(rest);
}

/// Whether `text` is matched whole by the glob `pattern` (`*` any run of characters,
/// `?` exactly one), case ignored. No regex: Auto Login's String Match and Custom
/// (src/login_watch.rs) match a few lines per login with it, never compiling anything.
pub fn glob_matches_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let (mut pi, mut ti) = (0, 0);
    // Where the last `*` was, and how much of the text it has taken so far.
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || (p[pi] != '*' && p[pi] == t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// `hay.to_lowercase().contains(needle_lower)`, for a needle already lower-cased once per
/// search, without allocating when both are ASCII (where lower-casing is byte for byte, so
/// the answer is the same).
pub fn contains_ignore_case(hay: &str, needle_lower: &str) -> bool {
    if hay.is_ascii() && needle_lower.is_ascii() {
        let (hay, needle) = (hay.as_bytes(), needle_lower.as_bytes());
        needle.is_empty()
            || hay.windows(needle.len()).any(|w| w.iter().zip(needle).all(|(a, b)| a.to_ascii_lowercase() == *b))
    } else {
        hay.to_lowercase().contains(needle_lower)
    }
}

/// The part of `s` (a line with escape codes) that `strip_ansi_codes(s)[start..end]` is,
/// drawn as it was in `s`: the colour codes in force at `start` first (every SGR code
/// before it, in order), then the raw text with the codes inside the span, then a reset
/// when any code was copied. `start`/`end` are byte offsets into the stripped text, as a
/// regex over it reports them (an action's `$1`); escape codes are recognised exactly as
/// `strip_ansi_codes` recognises them, so the offsets line up. Used by an action's
/// `/substitute`, which builds its rewrite from captures and keeps their colours.
pub fn ansi_span(s: &str, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    let mut out = String::new();
    let mut prefix = String::new();
    let mut plain_pos = 0usize;
    let mut copied_code = false;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\x1b' {
            // The whole sequence, as strip_ansi_codes skips it: ESC [ ... final, or ESC x.
            let mut seq_end = i + c.len_utf8();
            let mut is_sgr = false;
            if let Some(&(j, next)) = chars.peek() {
                chars.next();
                seq_end = j + next.len_utf8();
                if next == '[' {
                    while let Some(&(k, t)) = chars.peek() {
                        chars.next();
                        seq_end = k + t.len_utf8();
                        if t.is_alphabetic() || t == '~' {
                            is_sgr = t == 'm';
                            break;
                        }
                    }
                }
            }
            let code = &s[i..seq_end];
            if plain_pos < start || (plain_pos == start && out.is_empty()) {
                if is_sgr {
                    prefix.push_str(code);
                }
            } else if plain_pos < end {
                out.push_str(code);
                copied_code = true;
            }
            continue;
        }
        if plain_pos >= start && plain_pos < end {
            out.push(c);
        }
        plain_pos += c.len_utf8();
        if plain_pos >= end && plain_pos > start {
            break;
        }
    }
    if prefix.is_empty() && !copied_code {
        return out;
    }
    format!("{prefix}{out}\x1b[0m")
}

/// Normalize a prompt string: strip CR/LF, strip trailing spaces, add exactly one space
pub fn normalize_prompt(text: &str) -> String {
    let clean = text.replace('\r', "").replace('\n', " ");
    format!("{} ", clean.trim())
}

/// Whether prompt text would show anything once drawn: false for an empty string,
/// whitespace only, or colour codes only (`"\x1b[0m"`, `"\x1b[0m \x1b[31m"`).
///
/// A telnet marker (GA/EOR) with nothing visible before it is not a prompt. The
/// telnet layer already emits no `Prompt` event for a bare marker after a newline;
/// a MUD's trailing colour reset + GA after unsolicited output is the same case and
/// must be treated the same, or `normalize_prompt` turns it into a single space and
/// the input area draws an invisible one-column prompt in place of the real one.
pub fn prompt_has_visible_text(text: &str) -> bool {
    !strip_ansi_codes(text).trim().is_empty()
}

/// Convert a color name to ANSI background color code
/// Supports named colors, xterm 256-color codes, and RGB values
/// Empty string returns a default highlight color (dark cyan background)
pub fn color_name_to_ansi_bg(color: &str) -> String {
    let color_lower = color.to_lowercase();
    let color_lower = color_lower.trim();

    // Empty color means use default highlight
    if color_lower.is_empty() {
        return "\x1b[48;5;23m".to_string(); // Dark cyan background
    }

    // Named colors (using darker/muted versions for backgrounds)
    match color_lower {
        "red" => "\x1b[48;5;52m".to_string(),      // Dark red
        "green" => "\x1b[48;5;22m".to_string(),    // Dark green
        "blue" => "\x1b[48;5;17m".to_string(),     // Dark blue
        "yellow" => "\x1b[48;5;58m".to_string(),   // Dark yellow/olive
        "cyan" => "\x1b[48;5;23m".to_string(),     // Dark cyan
        "magenta" | "purple" => "\x1b[48;5;53m".to_string(), // Dark magenta
        "orange" => "\x1b[48;5;94m".to_string(),   // Dark orange
        "pink" => "\x1b[48;5;125m".to_string(),    // Dark pink
        "white" => "\x1b[48;5;250m".to_string(),   // Light gray (for contrast)
        "black" => "\x1b[48;5;234m".to_string(),   // Very dark gray
        "gray" | "grey" => "\x1b[48;5;240m".to_string(), // Medium gray
        _ => {
            // Try parsing as xterm 256 color number
            if let Ok(num) = color_lower.parse::<u8>() {
                return format!("\x1b[48;5;{}m", num);
            }
            // Try parsing as RGB (format: r,g,b or r;g;b with values 0-255)
            let parts: Vec<&str> = if color_lower.contains(',') {
                color_lower.split(',').collect()
            } else if color_lower.contains(';') {
                color_lower.split(';').collect()
            } else {
                vec![]
            };
            if parts.len() == 3 {
                if let (Ok(r), Ok(g), Ok(b)) = (
                    parts[0].trim().parse::<u8>(),
                    parts[1].trim().parse::<u8>(),
                    parts[2].trim().parse::<u8>(),
                ) {
                    return format!("\x1b[48;2;{};{};{}m", r, g, b);
                }
            }
            // Default fallback
            "\x1b[48;5;23m".to_string() // Dark cyan
        }
    }
}

/// Width (in columns) of the new-line-indicator prefix "▶ " (triangle + space).
/// This must stay in sync with the literal string "\x1b[32m▶\x1b[0m " used in
/// rendering.rs — 1 col for ▶ + 1 col for the trailing space = 2 total.
pub const NLI_PREFIX_WIDTH: usize = 2;

/// Width (in columns) of the scrollback-archive prefix "🛢️ " (oil drum emoji + space).
/// Hardcoded because `unicode_width` undercounts the VS16 variation-selector (U+FE0F) emoji:
/// it returns 1 for U+1F6E2, 0 for U+FE0F, and 1 for the space = 2 total, but terminals
/// render the emoji in a 2-cell wide glyph, making the true display width 3 (2 + 1 space).
/// Must stay in sync with the literal string "🛢️ " printed in rendering.rs.
pub const ARCHIVE_PREFIX_WIDTH: usize = 3;

// Note: the wrap-width and row-count helpers that used to live here (`nli_wrap_width`,
// `nli_visual_rows`) are gone. Row measurement now has exactly one home,
// `rendering::display_wrap_width` / `display_rows`, which measures the *processed* line the
// renderer actually wraps - including the F2 timestamp prefix, the "✨ " client-line prefix
// and the 🛢️ archive prefix - rather than the raw text at a partly-reserved width. Two
// measuring functions is how the counts drifted from the screen in the first place.

// ============================================================================
// Cross-Platform Local Time
// ============================================================================

/// Portable local time representation
pub struct LocalTime {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    pub weekday: i32, // 0=Sunday
}

/// Convert epoch seconds to local time (Unix implementation)
#[cfg(unix)]
#[allow(deprecated)]
pub fn local_time_from_epoch(epoch_secs: i64) -> LocalTime {
    let time_t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&time_t, &mut tm);
    }
    LocalTime {
        year: tm.tm_year + 1900,
        month: tm.tm_mon + 1,
        day: tm.tm_mday,
        hour: tm.tm_hour,
        minute: tm.tm_min,
        second: tm.tm_sec,
        weekday: tm.tm_wday,
    }
}

/// Convert epoch seconds to local time (Windows implementation)
#[cfg(windows)]
pub fn local_time_from_epoch(epoch_secs: i64) -> LocalTime {
    // Windows FILETIME epoch is 1601-01-01, Unix epoch is 1970-01-01
    // Difference: 11644473600 seconds
    const UNIX_TO_FILETIME_OFFSET: i64 = 11_644_473_600;
    // FILETIME is in 100-nanosecond intervals
    let filetime_val = (epoch_secs + UNIX_TO_FILETIME_OFFSET) * 10_000_000;

    // Win32's FILETIME and SYSTEMTIME.
    #[repr(C)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    struct SystemTime {
        w_year: u16,
        w_month: u16,
        w_day_of_week: u16,
        w_day: u16,
        w_hour: u16,
        w_minute: u16,
        w_second: u16,
        w_milliseconds: u16,
    }

    extern "system" {
        fn FileTimeToSystemTime(ft: *const FileTime, st: *mut SystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            tz: *const std::ffi::c_void,
            utc: *const SystemTime,
            local: *mut SystemTime,
        ) -> i32;
    }

    let ft = FileTime {
        dw_low_date_time: filetime_val as u32,
        dw_high_date_time: (filetime_val >> 32) as u32,
    };

    let mut utc_st: SystemTime = unsafe { std::mem::zeroed() };
    let mut local_st: SystemTime = unsafe { std::mem::zeroed() };

    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc_st) == 0 {
            return LocalTime { year: 1970, month: 1, day: 1, hour: 0, minute: 0, second: 0, weekday: 4 };
        }
        if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc_st, &mut local_st) == 0 {
            return LocalTime { year: 1970, month: 1, day: 1, hour: 0, minute: 0, second: 0, weekday: 4 };
        }
    }

    LocalTime {
        year: local_st.w_year as i32,
        month: local_st.w_month as i32,
        day: local_st.w_day as i32,
        hour: local_st.w_hour as i32,
        minute: local_st.w_minute as i32,
        second: local_st.w_second as i32,
        weekday: local_st.w_day_of_week as i32,
    }
}

/// The local time zone's abbreviation at `epoch_secs` (`EST`, `CEST`), as `date`'s `%Z`
/// prints it: the C library's own name for it. `None` where there is none to ask (Windows,
/// whose zone names are whole phrases): `%Z` then prints the offset, as `%z` does.
#[cfg(unix)]
#[allow(deprecated)]
pub fn local_zone_name(epoch_secs: i64) -> Option<String> {
    let time_t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&time_t, &mut tm).is_null() };
    let zone = tm.tm_zone as *const libc::c_char;
    if !ok || zone.is_null() {
        return None;
    }
    // SAFETY: localtime_r points tm_zone at a NUL-terminated name the C library keeps.
    let name = unsafe { std::ffi::CStr::from_ptr(zone) }.to_string_lossy().into_owned();
    (!name.is_empty()).then_some(name)
}

#[cfg(not(unix))]
pub fn local_zone_name(_epoch_secs: i64) -> Option<String> {
    None
}

/// Get the current local time
pub fn local_time_now() -> LocalTime {
    let epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    local_time_from_epoch(epoch_secs)
}

/// Inverse of `local_time_from_epoch`: convert broken-down local time
/// fields to epoch seconds. Backs TF's `mktime()` function (`expressions.rs`).
/// Out-of-range fields (month 13, day 32, ...) are normalized the same way
/// a real `mktime(3)` does - e.g. `mktime(2001, 13, 1, ...)` becomes
/// 2002-01-01 - which is also what real tf's own `mktime()` does, since
/// it's a thin wrapper around the same libc call.
#[cfg(unix)]
#[allow(deprecated)]
pub fn epoch_from_local_time(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = (year - 1900) as i32;
    tm.tm_mon = (month - 1) as i32;
    tm.tm_mday = day as i32;
    tm.tm_hour = hour as i32;
    tm.tm_min = minute as i32;
    tm.tm_sec = second as i32;
    tm.tm_isdst = -1;
    unsafe { libc::mktime(&mut tm) as i64 }
}

/// Windows fallback: no `libc::mktime` binding available, so this computes
/// the epoch directly from the civil calendar (Howard Hinnant's
/// `days_from_civil` algorithm), treating the fields as UTC rather than
/// true local time. Out-of-range fields are still normalized correctly
/// (the algorithm is defined for any integer inputs), just without a
/// timezone/DST adjustment - Windows isn't part of this project's tested
/// build matrix for the TF layer, so exact local-time fidelity there is a
/// known gap rather than a verified behavior.
#[cfg(windows)]
pub fn epoch_from_local_time(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = (month + 9) % 12; // [0, 11]
    let doy = (153 * mp + 2) / 5 + day - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    let days = era * 146097 + doe - 719468; // days since 1970-01-01
    days * 86400 + hour * 3600 + minute * 60 + second
}

/// Format a `LocalTime` using a strftime-style format string.
///
/// Supported specifiers (TinyFugue `/recall -t[format]` compatible):
/// - `%Y` — 4-digit year
/// - `%y` — 2-digit year
/// - `%m` — month (01-12)
/// - `%d` — day of month (01-31)
/// - `%H` — hour 24h (00-23)
/// - `%I` — hour 12h (01-12)
/// - `%M` — minute (00-59)
/// - `%S` — second (00-59)
/// - `%p` — AM / PM
/// - `%%` — literal `%`
///
/// Unknown `%X` specifiers are passed through literally (matching TF behavior).
pub fn format_local_time(lt: &LocalTime, fmt: &str) -> String {
    let am_pm = if lt.hour < 12 { "AM" } else { "PM" };
    let hour_12 = match lt.hour % 12 { 0 => 12, h => h };

    let mut result = String::with_capacity(fmt.len() + 8);
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            result.push(c);
            continue;
        }
        match chars.next() {
            Some('Y') => result.push_str(&format!("{:04}", lt.year)),
            Some('y') => result.push_str(&format!("{:02}", lt.year % 100)),
            Some('m') => result.push_str(&format!("{:02}", lt.month)),
            Some('d') => result.push_str(&format!("{:02}", lt.day)),
            Some('H') => result.push_str(&format!("{:02}", lt.hour)),
            Some('I') => result.push_str(&format!("{:02}", hour_12)),
            Some('M') => result.push_str(&format!("{:02}", lt.minute)),
            Some('S') => result.push_str(&format!("{:02}", lt.second)),
            Some('p') => result.push_str(am_pm),
            Some('%') => result.push('%'),
            // Unknown specifier — pass through literally (TF-compatible)
            Some(x)  => { result.push('%'); result.push(x); }
            None     => result.push('%'),
        }
    }
    result
}

/// Get the current time in 12-hour format (H:MM)
/// The time now in a TF/strftime `format` (`ftime()`'s formatting) - TF's %clock_format.
pub fn format_clock(format: &str) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs() as i64;
    let lt = local_time_from_epoch(secs);
    crate::tf::expressions::format_tf_time(&lt, secs, now.subsec_nanos() as f64 / 1e9, format)
}

pub fn get_current_time_12hr() -> String {
    let lt = local_time_now();

    let hours_24 = lt.hour as u32;
    let minutes = lt.minute as u32;

    let hours_12 = if hours_24 == 0 {
        12
    } else if hours_24 <= 12 {
        hours_24
    } else {
        hours_24 - 12
    };

    format!("{}:{:02}", hours_12, minutes)
}

/// Strip MUD tags from a line (tags like [channel:] or [channel(player)])
pub fn strip_mud_tag(text: &str) -> String {
    strip_mud_tag_cow(text).into_owned()
}

/// `strip_mud_tag` borrowing the line whenever it has no tag to take off (nearly always),
/// for the per-line searches. A tag is `[name(content)...]` or `[name:]`, then a space,
/// at the start of the line or after its leading escape codes; an indented line has none.
pub fn strip_mud_tag_cow(text: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    // Don't strip tags from indented lines - real MUD tags are never indented
    if text.starts_with(char::is_whitespace) {
        return Cow::Borrowed(text);
    }
    let mut chars = text.char_indices().peekable();
    let mut in_ansi = false;
    while let Some((i, c)) = chars.next() {
        if c == '\x1b' && chars.peek().map(|&(_, n)| n) == Some('[') {
            in_ansi = true;
        } else if in_ansi {
            if c.is_ascii_alphabetic() {
                in_ansi = false;
            }
        } else if c == '[' {
            // Found the start of a potential tag. Two patterns:
            //   [name(content)optional] - paren group inside brackets
            //   [name:] - colon immediately before closing bracket
            let rest = &text[i + 1..];
            let Some(end) = rest.find(']') else { return Cow::Borrowed(text) };
            let tag = &rest[..end];
            let is_tag = match tag.find('(') {
                // Content before '(', non-empty content inside the parens, and a ')'.
                Some(paren_start) => tag[paren_start..].find(')').is_some_and(|paren_end| paren_start > 0 && paren_end > 1),
                // Ends with ':' and has content before it.
                None => tag.len() > 1 && tag.ends_with(':'),
            };
            // Perl patterns require a space after '] '; the escape codes before the tag stay.
            if is_tag {
                if let Some(after_space) = rest[end + 1..].strip_prefix(' ') {
                    return Cow::Owned(format!("{}{}", &text[..i], after_space));
                }
            }
            return Cow::Borrowed(text);
        } else {
            // Not a tag start
            return Cow::Borrowed(text);
        }
    }
    Cow::Borrowed(text)
}

/// Truncate a string to max_len, adding "..." if truncated
pub fn truncate_str(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else if max_len > 3 {
        let mut end = max_len - 3;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &s[..end])
    } else {
        let mut end = max_len;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        s[..end].to_string()
    }
}

/// Parse Discord timestamps in text and convert them to human-readable format
/// Discord format: <t:TIMESTAMP:FORMAT> where FORMAT is t, T, d, D, f, F, s, S, or R
/// - t: short time (10:17 PM)
/// - T: long time (10:17:46 PM)
/// - d: short date (01/17/2026)
/// - D: long date (January 17, 2026)
/// - f: short date/time (January 17, 2026 10:17 PM)
/// - F: long date/time (Friday, January 17, 2026 10:17 PM)
/// - s: short date + time (01/16/2026, 10:27 PM)
/// - S: short date + time with seconds (01/16/2026, 10:27:33 PM)
/// - R: relative time (in 2 hours, 3 days ago)
pub fn parse_discord_timestamps(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut remaining = text;

    while let Some(start) = remaining.find("<t:") {
        // Add text before the timestamp
        result.push_str(&remaining[..start]);

        // Find the end of the timestamp
        let after_start = &remaining[start + 3..];
        if let Some(end) = after_start.find('>') {
            let inner = &after_start[..end];

            // Parse timestamp and optional format
            let (timestamp_str, format) = if let Some(colon_pos) = inner.rfind(':') {
                (&inner[..colon_pos], &inner[colon_pos + 1..])
            } else {
                (inner, "f") // Default format
            };

            if let Ok(timestamp) = timestamp_str.parse::<i64>() {
                // Convert timestamp to formatted string
                let formatted = format_discord_timestamp(timestamp, format);
                result.push_str(&formatted);
                remaining = &after_start[end + 1..];
                continue;
            }
        }

        // Couldn't parse, keep the original text
        result.push_str("<t:");
        remaining = after_start;
    }

    // Add any remaining text
    result.push_str(remaining);
    result
}

/// Format a Unix timestamp according to Discord format specifier
fn format_discord_timestamp(timestamp: i64, format: &str) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};

    let lt = local_time_from_epoch(timestamp);

    let year = lt.year;
    let month = lt.month;
    let day = lt.day;
    let hour = lt.hour;
    let minute = lt.minute;
    let second = lt.second;
    let weekday = lt.weekday;

    let month_names = ["January", "February", "March", "April", "May", "June",
                       "July", "August", "September", "October", "November", "December"];
    let weekday_names = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

    let month_name = month_names.get((month - 1) as usize).unwrap_or(&"???");
    let weekday_name = weekday_names.get(weekday as usize).unwrap_or(&"???");

    // 12-hour format
    let (hour_12, am_pm) = if hour == 0 {
        (12, "AM")
    } else if hour < 12 {
        (hour, "AM")
    } else if hour == 12 {
        (12, "PM")
    } else {
        (hour - 12, "PM")
    };

    match format {
        "t" => format!("{}:{:02} {}", hour_12, minute, am_pm),
        "T" => format!("{}:{:02}:{:02} {}", hour_12, minute, second, am_pm),
        "d" => format!("{:02}/{:02}/{}", month, day, year),
        "D" => format!("{} {}, {}", month_name, day, year),
        "f" => format!("{} {}, {} {}:{:02} {}", month_name, day, year, hour_12, minute, am_pm),
        "F" => format!("{}, {} {}, {} {}:{:02} {}", weekday_name, month_name, day, year, hour_12, minute, am_pm),
        "s" => format!("{:02}/{:02}/{}, {}:{:02} {}", month, day, year, hour_12, minute, am_pm),
        "S" => format!("{:02}/{:02}/{}, {}:{:02}:{:02} {}", month, day, year, hour_12, minute, second, am_pm),
        "R" => {
            // Relative time
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let diff = timestamp - now;

            if diff.abs() < 60 {
                "just now".to_string()
            } else if diff.abs() < 3600 {
                let mins = diff.abs() / 60;
                if diff > 0 {
                    format!("in {} minute{}", mins, if mins == 1 { "" } else { "s" })
                } else {
                    format!("{} minute{} ago", mins, if mins == 1 { "" } else { "s" })
                }
            } else if diff.abs() < 86400 {
                let hours = diff.abs() / 3600;
                if diff > 0 {
                    format!("in {} hour{}", hours, if hours == 1 { "" } else { "s" })
                } else {
                    format!("{} hour{} ago", hours, if hours == 1 { "" } else { "s" })
                }
            } else {
                let days = diff.abs() / 86400;
                if diff > 0 {
                    format!("in {} day{}", days, if days == 1 { "" } else { "s" })
                } else {
                    format!("{} day{} ago", days, if days == 1 { "" } else { "s" })
                }
            }
        }
        _ => format!("{} {}, {} {}:{:02} {}", month_name, day, year, hour_12, minute, am_pm), // Default to 'f'
    }
}

// ============================================================================
// Shared World Switching Logic
// ============================================================================

use crate::encoding::WorldSwitchMode;

/// Information about a world needed for switching calculations
pub struct WorldSwitchInfo {
    pub name: String,
    pub connected: bool,
    pub unseen_lines: usize,
    pub pending_lines: usize,
    /// Mirrors `World::is_reconnecting()`: disconnected, was connected before, and
    /// auto-reconnect is actively retrying it. Keeps a reconnecting world in the cycle list
    /// even though quiet retry-timer chatter (`App::emit_reconnect_status`) never bumps
    /// `unseen_lines`/`pending_lines` any more - without this a reconnecting world would
    /// otherwise vanish from Next/Prev entirely. See `world_should_cycle` and
    /// `calculate_world_switch`'s tiered fallback sort.
    pub is_reconnecting: bool,
    pub first_unseen_at: Option<std::time::Instant>,
}

/// Determine if a world should be included in the cycle list
/// (connected OR has unseen output OR has pending lines from more-mode OR is reconnecting)
pub fn world_should_cycle(info: &WorldSwitchInfo) -> bool {
    info.connected || info.unseen_lines > 0 || info.pending_lines > 0 || info.is_reconnecting
}

/// Check if a world has pending/unseen output (including more-mode pending lines)
pub fn world_has_pending(info: &WorldSwitchInfo) -> bool {
    info.unseen_lines > 0 || info.pending_lines > 0
}

/// Direction for world switching
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SwitchDirection {
    Next,
    Previous,
}

/// Get the next or previous world index to switch to
/// Returns None if no world to switch to, or Some(index) of the target world.
/// `exclude`: worlds never to land on - the other pane of a split (`/split`) - which are
/// stepped over while the current world still marks the place in the cycle.
pub fn calculate_world_switch(
    worlds: &[WorldSwitchInfo],
    current_index: usize,
    world_switch_mode: WorldSwitchMode,
    direction: SwitchDirection,
    exclude: &[usize],
) -> Option<usize> {
    // Get list of worlds that should be included in cycling
    let cycleable: Vec<usize> = worlds.iter()
        .enumerate()
        .filter(|(_, w)| world_should_cycle(w))
        .map(|(i, _)| i)
        .collect();

    if cycleable.is_empty() {
        return None;
    }

    // If world switching is set to "Unseen First", check for OTHER worlds with unseen output first
    if world_switch_mode == WorldSwitchMode::UnseenFirst {
        let mut unseen_worlds: Vec<usize> = cycleable.iter()
            .filter(|&&i| i != current_index && !exclude.contains(&i) && world_has_pending(&worlds[i]))
            .copied()
            .collect();

        if !unseen_worlds.is_empty() {
            // Sort by first_unseen_at (oldest first), then alphabetically as tiebreaker
            unseen_worlds.sort_by(|&a, &b| {
                match (worlds[a].first_unseen_at, worlds[b].first_unseen_at) {
                    (Some(time_a), Some(time_b)) => time_a.cmp(&time_b),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => worlds[a].name.to_lowercase().cmp(&worlds[b].name.to_lowercase()),
                }
            });
            return Some(unseen_worlds[0]);
        }
    }

    // Fall back to alphabetical cycling, tiered so worlds with genuine activity (connected,
    // unseen output, or a real pending backlog) are visited before reconnecting-only worlds
    // that have none of those - quiet retry-timer chatter (App::emit_reconnect_status) never
    // sets unseen/pending, so a merely-retrying world would otherwise sort in among active
    // worlds with nothing to show. A reconnecting world that ALSO has a real pending backlog
    // still lands in tier 0 (reconnecting_tier is false): it has actual content, not just
    // retry-timer noise, same as any other world with pending output.
    let mut sorted = cycleable.clone();
    sorted.sort_by(|&a, &b| {
        let reconnecting_tier = |i: usize| -> bool {
            let w = &worlds[i];
            !(w.connected || w.unseen_lines > 0 || w.pending_lines > 0)
        };
        reconnecting_tier(a).cmp(&reconnecting_tier(b))
            .then_with(|| worlds[a].name.to_lowercase().cmp(&worlds[b].name.to_lowercase()))
    });

    // Find current position in the sorted cycleable list
    let current_pos = sorted.iter().position(|&i| i == current_index);

    let len = sorted.len();
    let step = |pos: usize| match direction {
        SwitchDirection::Next => (pos + 1) % len,
        SwitchDirection::Previous => if pos > 0 { pos - 1 } else { len - 1 },
    };
    let usable = |i: usize| i != current_index && !exclude.contains(&i);
    match current_pos {
        Some(pos) => {
            // Step on past excluded worlds; back at the current world means nowhere to go.
            let mut at = step(pos);
            while at != pos {
                if usable(sorted[at]) {
                    return Some(sorted[at]);
                }
                at = step(at);
            }
            None
        }
        None => {
            // Current world isn't in cycleable list, go to first or last cycleable world
            match direction {
                SwitchDirection::Next => sorted.iter().copied().find(|&i| usable(i)),
                SwitchDirection::Previous => sorted.iter().rev().copied().find(|&i| usable(i)),
            }
        }
    }
}

/// The Activity world's name (user request 2026-11-05): `/world activity`, or `act`.
pub const ACTIVITY_WORLD_NAME: &str = "Activity";

/// Why `name` can't be a world's name, for a name already trimmed; `None` when it can.
/// A world name is one word (user ruling 2026-11-19): `-w<world>`, TF's hook arguments and
/// `/world <host> <port>` all take it as one token. The leading `(` is TF's temporary
/// worlds' (`(unnamed1)`). Every place that makes or renames a world asks this, the server
/// through `App::world_name_refusal`; app.js `validateWorldName` is its port.
pub fn world_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("A world name can't be empty.")
    } else if name.chars().any(char::is_whitespace) {
        Some("A world name is one word: no spaces.")
    } else if name.starts_with('(') {
        Some("A world name can't start with '('.")
    } else {
        None
    }
}

/// `world_name_problem`, then the Activity world's name while one exists: why `name`
/// can't be a new or renamed world's. `App::world_name_refusal` (the server's every
/// chokepoint), the consoles' world editor and the native GUI's ask it; app.js
/// `validateWorldName` is its port.
pub fn world_name_refusal(name: &str, activity_world_exists: bool) -> Option<String> {
    if let Some(problem) = world_name_problem(name) {
        return Some(problem.to_string());
    }
    (activity_world_exists && name.trim().eq_ignore_ascii_case(ACTIVITY_WORLD_NAME))
        .then(|| format!("{ACTIVITY_WORLD_NAME} is the Activity world's name; pick another."))
}

/// Why `name` can't be a new or renamed world's because another world has it (any case);
/// `others` leaves out the world being renamed, so `Gom` can become `GOM`. Two worlds of one
/// name would share a `[world:name]` section of settings.dat and come back as one. Asked
/// after `world_name_refusal`, where that is; app.js `validateWorldName` does both.
pub fn world_name_taken<'a>(name: &str, mut others: impl Iterator<Item = &'a str>) -> Option<String> {
    others.find(|other| other.eq_ignore_ascii_case(name.trim())).map(|other| format!("There is already a world named {other}; pick another."))
}

/// `name` made into a world name `world_name_problem` takes: trimmed, each run of
/// whitespace one `_`, a leading `(` dropped, `World` when nothing is left. For names Clay
/// didn't get to refuse: one saved before the rule, a BAMF portal's, the program's own.
pub fn one_word_world_name(name: &str) -> String {
    let joined = name.split_whitespace().collect::<Vec<_>>().join("_");
    let joined = joined.trim_start_matches('(');
    if joined.is_empty() { "World".to_string() } else { joined.to_string() }
}

/// The name an Add button gives a new world: `NewWorld`, else the first free `NewWorld2`,
/// `NewWorld3`, ... (case ignored). app.js `newWorldName` is its port.
pub fn new_world_name<S: AsRef<str>>(existing: &[S]) -> String {
    let taken = |n: &str| existing.iter().any(|e| e.as_ref().eq_ignore_ascii_case(n));
    if !taken("NewWorld") {
        return "NewWorld".to_string();
    }
    (2..).map(|i| format!("NewWorld{i}")).find(|n| !taken(n)).unwrap_or_default()
}

/// The world an Activity world line came from: its first word, since every line there
/// starts with its world's name and a world name never has a space.
pub fn activity_line_world(text: &str) -> Option<String> {
    strip_ansi_codes(text).split_whitespace().next().map(str::to_string)
}

/// `act`, the Activity world's short name in `/world` and `/split`.
pub fn is_activity_alias(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("act")
}

/// A world named in `/world <name>` or `/split <name>`, for the clients that keep their own
/// list (the native GUI): by name (any case), else `act` for the Activity world. `worlds`
/// is each world's (name, is_activity). `App::find_world_typed` is the server's.
pub fn find_world_typed<'a>(worlds: impl IntoIterator<Item = (&'a str, bool)>, name: &str) -> Option<usize> {
    let worlds: Vec<(&str, bool)> = worlds.into_iter().collect();
    let name = name.trim();
    worlds.iter().position(|w| w.0.eq_ignore_ascii_case(name))
        .or_else(|| if is_activity_alias(name) { worlds.iter().position(|w| w.1) } else { None })
}

/// The top pane's size a `/split` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitLines {
    /// `-n <lines>`: that many (user request 2026-11-05).
    Set(usize),
    /// `+<lines>` / `-<lines>`: that many more or fewer than the top pane shows now, only
    /// while split (user request 2026-11-05).
    By(isize),
}

impl SplitLines {
    /// The top pane's lines to keep, given the lines it `shown` now and the `most` it can
    /// have in this window (the bottom pane keeps one). `-n` is kept as given (the layout
    /// clamps it, so a taller window shows it all); a step is clamped to what fits now.
    pub fn resolve(self, shown: usize, most: usize) -> usize {
        match self {
            SplitLines::Set(n) => n,
            SplitLines::By(by) => shown.saturating_add_signed(by).clamp(1, most.max(1)),
        }
    }
}

/// What `/unsplit`, and `/split +<lines>`/`-<lines>`, say with no split.
pub const SPLIT_NOT_SPLIT: &str = "The output isn't split.";

/// What a Clay command says when given an argument it doesn't take (user request
/// 2026-12-10: "/update --newestwerwe" ran a plain /update with no error): its usage line,
/// then the word - `(no option -x)` for a dash word (`/actions`' form), `(unexpected x)` for
/// any other. The one wording for every interface (app.js `badArgument` is its port, pinned
/// by `app_js_reports_a_bad_argument_in_the_servers_words`). TinyFugue's own commands answer
/// in tf's words instead (`tf::builtins::invalid_option`).
pub fn bad_argument(usage: &str, word: &str) -> String {
    if word.len() > 1 && word.starts_with('-') {
        format!("{usage} (no option {word})")
    } else {
        format!("{usage} (unexpected {word})")
    }
}

/// `/window --grep`'s usage line.
pub const GREP_WINDOW_USAGE: &str = "Usage: /window --grep <pattern> [-w <world>] [--regexp]";

/// A word `/window --grep <pattern> [-w <world>] [--regexp]` doesn't take (the text after
/// `/window`; a pattern may be in quotes): its usage line naming it. The extra words used
/// to be ignored. app.js `grepWindowProblem` is its port.
pub fn grep_window_problem(args: &str) -> Option<String> {
    let mut rest = args.trim_start();
    while let Some(word) = rest.split_whitespace().next() {
        rest = rest[word.len()..].trim_start();
        match word {
            "--regexp" => {}
            "-w" | "--grep" => {
                // Its value: the next word, or a quoted run for the pattern.
                if word == "--grep" && (rest.starts_with('"') || rest.starts_with('\'')) {
                    let quote = &rest[..1];
                    match rest[1..].find(quote) {
                        Some(end) => rest = rest[end + 2..].trim_start(),
                        None => rest = "",
                    }
                } else if let Some(value) = rest.split_whitespace().next() {
                    rest = rest[value.len()..].trim_start();
                }
            }
            other => return Some(bad_argument(GREP_WINDOW_USAGE, other)),
        }
    }
    None
}

/// `bad_argument` for the first of `args` when there are any: a command that takes no
/// arguments (`/setup x`).
pub fn no_arguments(usage: &str, args: &[&str]) -> Option<String> {
    args.first().map(|word| bad_argument(usage, word))
}

/// What `/split` was given: `-n <lines>` (`-n10` too) or `+<lines>`/`-<lines>`, then a world
/// name. The one parser for every interface (app.js `parseSplitArgs` is a port of it); `Err`
/// is the line to say. A `+` word that isn't a number is a world's name, as it always was.
pub fn parse_split_args(args: &str) -> Result<(Option<SplitLines>, Option<String>), String> {
    const USAGE: &str = "Usage: /split [-n <lines> | +<lines> | -<lines>] [world]";
    let count = |number: &str| number.bytes().all(|b| b.is_ascii_digit()).then(|| number.parse::<usize>().ok()).flatten()
        .filter(|&n| n >= 1 && n <= isize::MAX as usize);
    let mut words = args.split_whitespace().peekable();
    let mut lines = None;
    if let Some(first) = words.peek().copied() {
        if let Some(rest) = first.strip_prefix("-n") {
            words.next();
            let number = if rest.is_empty() { words.next().unwrap_or("") } else { rest };
            lines = Some(SplitLines::Set(count(number).ok_or(USAGE)?));
        } else if let Some(number) = first.strip_prefix('-') {
            words.next();
            lines = Some(SplitLines::By(-(count(number).ok_or(USAGE)? as isize)));
        } else if let Some(n) = first.strip_prefix('+').filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            words.next();
            lines = Some(SplitLines::By(count(n).ok_or(USAGE)? as isize));
        }
    }
    let world: Vec<&str> = words.collect();
    Ok((lines, (!world.is_empty()).then(|| world.join(" "))))
}

/// The world a bare `/split` opens beside `current` (user ruling 2026-10-30: "the next in
/// order"): the next connected world after it in alphabetical order (case-insensitive,
/// wrapping), else the next of all worlds; None when there is no other world. `worlds` is
/// each world's (name, connected, skip): a skipped world - the Activity world, a hidden
/// shell world - is never picked, only named. The one rule for every interface: the console and the native GUI call this,
/// app.js `splitNextWorld` is a port of it.
pub fn split_next_world(worlds: &[(&str, bool, bool)], current: usize) -> Option<usize> {
    let mut order: Vec<usize> = (0..worlds.len()).filter(|&i| !worlds[i].2 || i == current).collect();
    order.sort_by_key(|&i| (worlds[i].0.to_lowercase(), i));
    let at = order.iter().position(|&i| i == current)?;
    let after = || (1..order.len()).map(|k| order[(at + k) % order.len()]);
    after().find(|&i| worlds[i].1).or_else(|| after().next())
}

/// Get the next world index to switch to (convenience wrapper)
pub fn calculate_next_world(
    worlds: &[WorldSwitchInfo],
    current_index: usize,
    world_switch_mode: WorldSwitchMode,
) -> Option<usize> {
    calculate_world_switch(worlds, current_index, world_switch_mode, SwitchDirection::Next, &[])
}

/// Get the previous world index to switch to (convenience wrapper)
pub fn calculate_prev_world(
    worlds: &[WorldSwitchInfo],
    current_index: usize,
    world_switch_mode: WorldSwitchMode,
) -> Option<usize> {
    calculate_world_switch(worlds, current_index, world_switch_mode, SwitchDirection::Previous, &[])
}

// ============================================================================
// Connected Worlds List Formatting (/l command)
// ============================================================================

/// Format a duration as a human-readable string
/// - Under 60 minutes: Xm (e.g., 12m, 45m)
/// - 1-24 hours: X.Xh (e.g., 2.5h, 12.3h)
/// - Over 24 hours: X.Xd (e.g., 1.2d, 3.5d)
pub fn format_duration_short(secs: u64) -> String {
    let minutes = secs / 60;
    let hours = secs as f64 / 3600.0;
    let days = secs as f64 / 86400.0;

    if secs < 60 {
        format!("{}s", secs)
    } else if minutes < 60 {
        format!("{}m", minutes)
    } else if hours < 24.0 {
        format!("{:.1}h", hours)
    } else {
        format!("{:.1}d", days)
    }
}

/// Information about a world needed for the /l command output
pub struct WorldListInfo {
    pub name: String,
    pub connected: bool,
    pub is_current: bool,
    pub is_ssl: bool,
    pub is_proxy: bool,
    pub unseen_lines: usize,
    pub last_send_secs: Option<u64>,
    pub last_recv_secs: Option<u64>,
    pub last_nop_secs: Option<u64>,
    pub next_nop_secs: Option<u64>,
    pub buffer_size: usize,
    /// A hidden shell world (`World::is_hidden`): never listed.
    pub hidden: bool,
    /// A connect attempt in flight (`World::connecting`): listed, its Unseen column
    /// `WORLDS_LIST_PENDING` (real tf lists a pending socket too, marked `?`).
    pub pending: bool,
}

/// What `/l` shows in the Unseen column of a world whose connect attempt is in flight.
pub const WORLDS_LIST_PENDING: &str = "[ Pending ]";

/// Format the connected worlds list for /l command output
/// Returns a string with ANSI color codes for terminal display
/// Only shows connected worlds
pub fn format_worlds_list(worlds: &[WorldListInfo]) -> String {
    // ANSI color codes
    const GRAY: &str = "\x1b[90m";
    const YELLOW: &str = "\x1b[33m";
    const CYAN: &str = "\x1b[36m";
    const RED: &str = "\x1b[31m";
    const RESET: &str = "\x1b[0m";

    // Connected worlds and those still connecting, a hidden shell world never
    let connected_worlds: Vec<&WorldListInfo> = worlds.iter()
        .filter(|w| (w.connected || w.pending) && !w.hidden)
        .collect();

    if connected_worlds.is_empty() {
        return "No worlds connected.".to_string();
    }

    // Build formatted data for each world first to calculate column widths
    struct FormattedWorld {
        ssh: String,
        current_marker: String,
        name: String,
        unseen: String,
        unseen_raw: String,  // Without color codes for width calculation
        last: String,        // recv/send combined
        ka: String,          // lastAK/nextAK combined
        buffer: String,
    }

    let formatted: Vec<FormattedWorld> = connected_worlds.iter().map(|world| {
        let ssh = if world.is_ssl {
            if world.is_proxy { "PRX" } else { "SSH" }
        } else {
            "   "
        }.to_string();
        let current_marker = if world.is_current {
            format!("{}*{}", CYAN, RESET)
        } else {
            " ".to_string()
        };
        let unseen_raw = if world.pending && !world.connected {
            WORLDS_LIST_PENDING.to_string()
        } else if world.unseen_lines > 0 {
            world.unseen_lines.to_string()
        } else {
            "—".to_string()
        };
        let unseen = if world.pending && !world.connected {
            format!("{}{}{}", RED, WORLDS_LIST_PENDING, RESET)
        } else if world.unseen_lines > 0 {
            format!("{}{}{}", YELLOW, world.unseen_lines, RESET)
        } else {
            format!("{}—{}", GRAY, RESET)
        };
        let last_send = world.last_send_secs
            .map(format_duration_short)
            .unwrap_or_else(|| "—".to_string());
        let last_recv = world.last_recv_secs
            .map(format_duration_short)
            .unwrap_or_else(|| "—".to_string());
        let last = format!("{}/{}", last_recv, last_send);
        let last_ak = world.last_nop_secs
            .map(format_duration_short)
            .unwrap_or_else(|| "—".to_string());
        let next_ak = match world.next_nop_secs {
            Some(remaining) => format_duration_short(remaining),
            None => "—".to_string(),
        };
        let ka = format!("{}/{}", last_ak, next_ak);
        let buffer = world.buffer_size.to_string();
        FormattedWorld {
            ssh,
            current_marker,
            name: world.name.clone(),
            unseen,
            unseen_raw,
            last,
            ka,
            buffer,
        }
    }).collect();

    // Calculate dynamic column widths (minimum is header width)
    let name_width = formatted.iter().map(|w| w.name.len()).max().unwrap_or(5).max(5);
    let unseen_width = formatted.iter().map(|w| w.unseen_raw.len()).max().unwrap_or(6).max(6);
    let last_width = formatted.iter().map(|w| w.last.len()).max().unwrap_or(4).max(4);
    let ka_width = formatted.iter().map(|w| w.ka.len()).max().unwrap_or(2).max(2);
    let buffer_width = formatted.iter().map(|w| w.buffer.len()).max().unwrap_or(6).max(6);

    let mut lines = Vec::new();

    // Header line with dynamic widths
    lines.push(format!(
        "  SSH  {:name_w$}  {:>unseen_w$}  {:>last_w$}  {:>ka_w$}  {:>buf_w$}",
        "World", "Unseen", "Last", "KA", "Buffer",
        name_w = name_width,
        unseen_w = unseen_width,
        last_w = last_width,
        ka_w = ka_width,
        buf_w = buffer_width
    ));

    for world in &formatted {
        lines.push(format!(
            "{} {}  {:name_w$}  {:>unseen_w$}  {:>last_w$}  {:>ka_w$}  {:>buf_w$}",
            world.current_marker, world.ssh, world.name, world.unseen,
            world.last, world.ka, world.buffer,
            name_w = name_width,
            unseen_w = unseen_width + (world.unseen.len() - world.unseen_raw.len()),  // Account for color codes
            last_w = last_width,
            ka_w = ka_width,
            buf_w = buffer_width
        ));
    }

    lines.join("\n")
}

/// Convert temperatures in text: "32C" -> "32C (90F)", "100F" -> "100F (38C)"
/// Matches numbers followed by C or F (with optional space), followed by delimiter or end.
/// Only the text between escape sequences is looked at: a cursor movement such as `ESC[5C`
/// is not a temperature (the web and native GUIs draw the same rule).
pub fn convert_temperatures(text: &str) -> String {
    if !text.contains('\x1b') {
        return convert_temperatures_plain(text);
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 16);
    let (mut plain_from, mut i) = (0, 0);
    while i < bytes.len() {
        // A CSI sequence: ESC [ parameters final-letter.
        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'[') {
            let mut end = i + 2;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b';' || bytes[end] == b'?') {
                end += 1;
            }
            if end < bytes.len() && bytes[end].is_ascii_alphabetic() {
                out.push_str(&convert_temperatures_plain(&text[plain_from..i]));
                out.push_str(&text[i..=end]);
                i = end + 1;
                plain_from = i;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&convert_temperatures_plain(&text[plain_from..]));
    out
}

/// `convert_temperatures` on text with no escape sequences in it.
/// Uses fast character scanning instead of regex for performance
fn convert_temperatures_plain(text: &str) -> String {
    let bytes = text.as_bytes();

    // Quick scan: does this line have any potential temperature patterns?
    // Look for C or F that could follow a digit
    let mut has_potential = false;
    for i in 1..bytes.len() {
        let c = bytes[i];
        if c == b'C' || c == b'c' || c == b'F' || c == b'f' {
            // Check if preceded by digit or space+digit
            let prev = bytes[i - 1];
            if prev.is_ascii_digit() || (prev == b' ' && i >= 2 && bytes[i - 2].is_ascii_digit()) {
                has_potential = true;
                break;
            }
        }
    }

    if !has_potential {
        return text.to_string();
    }

    // Full parse - we have at least one potential match
    let mut result = String::with_capacity(text.len() + 32);
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        // Look for start of a number (digit or minus followed by digit)
        let num_start = i;
        let mut num_end;

        // Check for optional minus sign
        if chars[i] == '-' {
            if i + 1 < chars.len() && chars[i + 1].is_ascii_digit() {
                num_end = i + 1;
            } else {
                result.push(chars[i]);
                i += 1;
                continue;
            }
        } else if chars[i].is_ascii_digit() {
            num_end = i;
        } else {
            result.push(chars[i]);
            i += 1;
            continue;
        }

        // Consume digits
        while num_end < chars.len() && chars[num_end].is_ascii_digit() {
            num_end += 1;
        }

        // Check for decimal part
        if num_end < chars.len() && chars[num_end] == '.' {
            let dot_pos = num_end;
            num_end += 1;
            if num_end < chars.len() && chars[num_end].is_ascii_digit() {
                while num_end < chars.len() && chars[num_end].is_ascii_digit() {
                    num_end += 1;
                }
            } else {
                // Not a decimal, just a period - backtrack
                num_end = dot_pos;
            }
        }

        // Check for optional space then C/F
        let mut unit_pos = num_end;
        let has_space = unit_pos < chars.len() && chars[unit_pos] == ' ';
        if has_space {
            unit_pos += 1;
        }

        // Check for C or F
        if unit_pos < chars.len() {
            let unit_char = chars[unit_pos];
            if unit_char == 'C' || unit_char == 'c' || unit_char == 'F' || unit_char == 'f' {
                // Check delimiter after unit (space, period, comma, quotes, etc.)
                let after_unit = unit_pos + 1;
                let is_valid_end = after_unit >= chars.len() ||
                    matches!(chars[after_unit], ' ' | '.' | ',' | ';' | ':' | '!' | '?' | ']' | ')' | '\n' | '\r' | '"' | '\'');

                if is_valid_end {
                    // Valid temperature - convert it
                    let num_str: String = chars[num_start..num_end].iter().collect();
                    if let Ok(num) = num_str.parse::<f64>() {
                        let (converted, new_unit) = if unit_char == 'C' || unit_char == 'c' {
                            (((num * 9.0 / 5.0) + 32.0).round() as i64, 'F')
                        } else {
                            (((num - 32.0) * 5.0 / 9.0).round() as i64, 'C')
                        };

                        result.push_str(&num_str);
                        if has_space {
                            result.push(' ');
                        }
                        result.push(unit_char);
                        result.push_str(&format!(" ({}{})", converted, new_unit));
                        i = after_unit;
                        continue;
                    }
                }
            }
        }

        // Not a valid temperature pattern - output the number as-is
        for c in &chars[num_start..num_end] {
            result.push(*c);
        }
        i = num_end;
    }

    result
}

// ============================================================================
// External command helpers
// ============================================================================

/// Run `cmd args...` with a wall-clock timeout, capturing stdout. Returns
/// `Some((exit_code, stdout))` whenever the process ran to completion — a
/// non-zero exit is still a result, because some tools use it to report a
/// perfectly ordinary answer (`netsh advfirewall firewall show rule` exits 1
/// for "No rules match the specified criteria."). Returns `None` only when the
/// command could not be spawned, timed out (it is killed), or wrote non-UTF-8.
///
/// On Windows the child is started with `CREATE_NO_WINDOW` so a console window
/// never flashes over the GUI while, say, `netsh` or `ipconfig` runs.
pub fn run_command_capture(cmd: &str, args: &[&str], timeout_secs: u64) -> Option<(i32, String)> {
    let mut command = std::process::Command::new(cmd);
    command
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    // Wait in short steps that grow to 50 ms: a tool that answers in a couple of
    // milliseconds (`hostname -I`) used to cost its caller a full 50 ms nap every time,
    // and most callers are on an event loop.
    let mut nap = std::time::Duration::from_millis(1);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                let output = child.wait_with_output().ok()?;
                return String::from_utf8(output.stdout).ok().map(|s| (code, s));
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(nap);
                nap = (nap * 2).min(std::time::Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

/// Run a command with a timeout and return its stdout only when it exited
/// successfully. `None` for a spawn failure, a timeout, or a non-zero exit.
/// Thin wrapper over [`run_command_capture`] for callers that only care about
/// the happy path (`hostname`, `hostname -I`, ...).
pub fn run_command_with_timeout(cmd: &str, args: &[&str], timeout_secs: u64) -> Option<String> {
    match run_command_capture(cmd, args, timeout_secs) {
        Some((0, out)) => Some(out),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn remote_addr_defaults_to_clays_web_path_and_port() {
        let a = RemoteAddr::parse("example.org");
        assert_eq!((a.scheme, a.host_port.as_str(), a.web_path.as_str()), (None, "example.org:9000", "clay"));
        assert_eq!(a.url("wss"), "wss://example.org:9000/clay/ws");
        let a = RemoteAddr::parse("wss://10.0.0.5:9443");
        assert_eq!((a.scheme, a.host_port.as_str()), (Some("wss"), "10.0.0.5:9443"));
        assert_eq!(a.url("wss"), "wss://10.0.0.5:9443/clay/ws");
    }

    #[test]
    fn remote_addr_takes_a_web_path_after_the_port() {
        for given in ["h:1/stealth", "h:1/stealth/", "h:1/stealth/ws", "wss://h:1/stealth"] {
            let a = RemoteAddr::parse(given);
            assert_eq!((a.host_port.as_str(), a.web_path.as_str()), ("h:1", "stealth"), "{given}");
            assert_eq!(a.url("wss"), "wss://h:1/stealth/ws");
        }
        // No port before the path: the default one.
        assert_eq!(RemoteAddr::parse("h/stealth").host_port, "h:9000");
        // The pin key never carries the path.
        assert_eq!(RemoteAddr::parse("[::1]:9000/x").host_port, "[::1]:9000");
    }

    use super::*;

    #[test]
    fn plaintext_ws_only_to_loopback_hosts() {
        for a in ["127.0.0.1:9000", "ws://127.0.0.1:9000/", "localhost", "LOCALHOST:1", "[::1]:9000", "ws://[::1]:9/x", "::1", "127.4.5.6"] {
            assert!(is_loopback_host(host_of_addr(a)), "{a}");
        }
        for a in ["example.com:9000", "ws://192.168.1.5:9000", "10.0.0.1", "wss://evil.localhost.example:9000", "[fe80::1]:9000", "localhost.example.com"] {
            assert!(!is_loopback_host(host_of_addr(a)), "{a}");
        }
    }


    // --- constant_time_eq ---

    #[test]
    fn an_easy_password_is_told_from_a_good_one() {
        for weak in ["", "short", "elevenchars", "password1234", "Passwordpassword!", "QWERTYUIOP12", "aaaaaaaaaaaaaaa", "123456789012345", "abababababab"] {
            assert!(weak_password(weak), "{weak:?}");
        }
        for good in ["correct horse battery", "x7Kq-92mVbTz", "1984-was-a-book", "häuser am see 7"] {
            assert!(!weak_password(good), "{good:?}");
        }
    }

    #[test]
    fn constant_time_eq_sanity() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"short", b"a much longer string"));
    }

    // --- secure_create_file / write_secret_file ---

    #[test]
    fn write_secret_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("clay-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("secret.bin");
        write_secret_file(&path, b"topsecret").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"topsecret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn secure_append_file_creates_with_owner_only_perms() {
        let dir = std::env::temp_dir().join(format!("clay-test-append-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("append.log");
        let _ = std::fs::remove_file(&path);
        {
            use std::io::Write;
            let mut f = secure_append_file(&path).unwrap();
            writeln!(f, "line one").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "line one\n");
        let _ = std::fs::remove_file(&path);
    }

    // --- strip_ansi_codes ---

    #[test]
    fn test_strip_ansi_plain_text() {
        assert_eq!(strip_ansi_codes("hello world"), "hello world");
    }

    #[test]
    fn test_strip_ansi_color_codes() {
        assert_eq!(strip_ansi_codes("\x1b[31mred\x1b[0m"), "red");
    }

    #[test]
    fn test_strip_ansi_multiple_codes() {
        assert_eq!(
            strip_ansi_codes("\x1b[1;31mbold red\x1b[0m normal \x1b[32mgreen\x1b[0m"),
            "bold red normal green"
        );
    }

    #[test]
    fn test_strip_ansi_256_color() {
        assert_eq!(strip_ansi_codes("\x1b[38;5;196mtext\x1b[0m"), "text");
    }

    #[test]
    fn test_strip_ansi_empty() {
        assert_eq!(strip_ansi_codes(""), "");
    }

    // --- normalize_prompt ---

    #[test]
    fn test_prompt_has_visible_text() {
        assert!(prompt_has_visible_text("> "));
        assert!(prompt_has_visible_text("\x1b[31mHP:10>\x1b[0m "));
        assert!(!prompt_has_visible_text(""));
        assert!(!prompt_has_visible_text(" "));
        assert!(!prompt_has_visible_text("\t \r\n"));
        assert!(!prompt_has_visible_text("\x1b[0m"));
        assert!(!prompt_has_visible_text("\x1b[0m \x1b[31m"));
    }

    #[test]
    fn test_normalize_prompt_basic() {
        assert_eq!(normalize_prompt("Enter command>"), "Enter command> ");
    }

    #[test]
    fn test_normalize_prompt_trailing_spaces() {
        assert_eq!(normalize_prompt("prompt>   "), "prompt> ");
    }

    #[test]
    fn test_normalize_prompt_cr_lf() {
        assert_eq!(normalize_prompt("prompt>\r\n"), "prompt> ");
    }

    #[test]
    fn test_normalize_prompt_leading_spaces() {
        assert_eq!(normalize_prompt("  prompt>  "), "prompt> ");
    }

    // --- color_name_to_ansi_bg ---

    #[test]
    fn test_color_named() {
        assert!(color_name_to_ansi_bg("red").contains("48;5;52"));
        assert!(color_name_to_ansi_bg("green").contains("48;5;22"));
        assert!(color_name_to_ansi_bg("blue").contains("48;5;17"));
    }

    #[test]
    fn test_color_empty_default() {
        assert!(color_name_to_ansi_bg("").contains("48;5;23"));
    }

    #[test]
    fn test_color_xterm_number() {
        assert_eq!(color_name_to_ansi_bg("196"), "\x1b[48;5;196m");
    }

    #[test]
    fn test_color_rgb_comma() {
        assert_eq!(color_name_to_ansi_bg("255,0,128"), "\x1b[48;2;255;0;128m");
    }

    #[test]
    fn test_color_rgb_semicolon() {
        assert_eq!(color_name_to_ansi_bg("100;200;50"), "\x1b[48;2;100;200;50m");
    }

    #[test]
    fn test_color_case_insensitive() {
        assert_eq!(color_name_to_ansi_bg("RED"), color_name_to_ansi_bg("red"));
    }

    #[test]
    fn test_color_unknown_fallback() {
        assert!(color_name_to_ansi_bg("notacolor").contains("48;5;23"));
    }

    // --- wrap row counting ---
    // Row counting lives in `rendering::wrap_ansi_line` (via `display_rows`). These cover the
    // cases the old `visual_line_count` div_ceil estimate did; that estimate is gone because
    // it disagreed with the real wrapper on any text with spaces, which is what let Page Up
    // scroll past rows that were on screen. The unbroken digit runs below hard-wrap, so both
    // formulas agree on them and the expected values are unchanged.

    fn rows(text: &str, width: usize, indent: usize) -> usize {
        crate::rendering::wrap_ansi_line(text, width, indent).len().max(1)
    }

    #[test]
    fn test_visual_lines_short() {
        assert_eq!(rows("hello", 80, 0), 1);
    }

    #[test]
    fn test_visual_lines_wrapping() {
        assert_eq!(rows("12345678901234567890", 10, 0), 2);
    }

    #[test]
    fn test_visual_lines_empty() {
        assert_eq!(rows("", 80, 0), 1);
    }

    #[test]
    fn test_visual_lines_zero_width() {
        assert_eq!(rows("hello", 0, 0), 1);
    }

    #[test]
    fn test_visual_lines_with_indent() {
        // 20 columns of content at width 10: first row holds 10, remaining 10 needs
        // ceil(10 / (10-2)) = 2 continuation rows with indent 2 => 3 total.
        assert_eq!(rows("12345678901234567890", 10, 2), 3);
        // indent >= width clamps to width-1 (=9 here), leaving 1 content column per
        // continuation row: first row holds 10, remaining 10 needs ceil(10/1) = 10 rows.
        assert_eq!(rows("12345678901234567890", 10, 15), 11);
    }

    /// Word wrap is not the div_ceil estimate the scroll math used to rely on. Text with
    /// spaces breaks at word boundaries, leaving ragged rows, so the real height exceeds
    /// `ceil(width_in_columns / width)`. This is the divergence the whole row-accounting
    /// rework exists to close, so pin it down rather than leaving it implicit.
    #[test]
    fn test_word_wrap_exceeds_div_ceil_estimate() {
        // Three 6-column words at width 10. div_ceil sees 20 columns and says 2 rows; word
        // wrap fits only one word per row (6 + 1 + 6 = 13 > 10), so it really needs 3.
        let text = "aaaaaa bbbbbb cccccc";
        let div_ceil_estimate = text.chars().count().div_ceil(10);
        let real = rows(text, 10, 0);
        assert_eq!(div_ceil_estimate, 2);
        assert_eq!(real, 3);
        assert!(
            real > div_ceil_estimate,
            "word wrap should need more rows than the div_ceil estimate: {} vs {}",
            real,
            div_ceil_estimate
        );
    }

    // --- truncate_str ---

    #[test]
    fn test_truncate_short_string() {
        assert_eq!(truncate_str("hello", 10), "hello");
    }

    #[test]
    fn test_truncate_exact_length() {
        assert_eq!(truncate_str("hello", 5), "hello");
    }

    #[test]
    fn test_truncate_long_string() {
        assert_eq!(truncate_str("hello world", 8), "hello...");
    }

    #[test]
    fn test_truncate_very_short_max() {
        assert_eq!(truncate_str("hello", 3), "hel");
    }

    // --- strip_ansi_codes / strip_mud_tag against the char-by-char versions they replaced ---

    /// `strip_ansi_codes` as it was until 2026-11-30, char by char: the oracle.
    fn strip_ansi_codes_reference(s: &str) -> String {
        let mut result = String::new();
        let mut in_escape = false;
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                in_escape = true;
                continue;
            }
            if in_escape {
                if c == '[' {
                    while let Some(&next) = chars.peek() {
                        chars.next();
                        if next.is_alphabetic() || next == '~' {
                            break;
                        }
                    }
                }
                in_escape = false;
                continue;
            }
            result.push(c);
        }
        result
    }

    /// `strip_mud_tag` as it was until 2026-11-30: the oracle.
    fn strip_mud_tag_reference(text: &str) -> String {
        let trimmed = text.trim_start();
        let leading_ws_len = text.len() - trimmed.len();
        let leading_ws = &text[..leading_ws_len];
        if leading_ws_len > 0 {
            return text.to_string();
        }
        let mut chars = trimmed.chars().peekable();
        let mut ansi_prefix = String::new();
        let mut in_ansi = false;
        while let Some(c) = chars.next() {
            if c == '\x1b' && chars.peek() == Some(&'[') {
                ansi_prefix.push(c);
                in_ansi = true;
            } else if in_ansi {
                ansi_prefix.push(c);
                if c.is_ascii_alphabetic() {
                    in_ansi = false;
                }
            } else if c == '[' {
                let rest: String = chars.collect();
                if let Some(end) = rest.find(']') {
                    let tag = &rest[..end];
                    let is_tag = if let Some(paren_start) = tag.find('(') {
                        if let Some(paren_end) = tag[paren_start..].find(')') {
                            paren_start > 0 && paren_end > 1
                        } else {
                            false
                        }
                    } else {
                        tag.len() > 1 && tag.ends_with(':')
                    };
                    if is_tag {
                        let after_tag = &rest[end + 1..];
                        if let Some(after_space) = after_tag.strip_prefix(' ') {
                            return format!("{}{}{}", leading_ws, ansi_prefix, after_space);
                        }
                    }
                }
                return text.to_string();
            } else {
                return text.to_string();
            }
        }
        text.to_string()
    }

    /// Strings from an alphabet full of the cases that matter: ESC, `[`, terminators
    /// (ASCII, `~`, a Greek and a CJK letter - `is_alphabetic` is Unicode), non-terminators
    /// (digits, `;`, a combining mark), tags' `(`, `)`, `:`, `]`, spaces and tabs.
    fn tricky_strings() -> Vec<String> {
        const ALPHABET: &[char] = &['a', 'm', 'Z', '[', ']', '\x1b', '~', '1', ';', ' ', '\t', '(', ')', ':', 'Ω', '中', '\u{0301}', 'é', '\u{a0}'];
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        (0..200_000)
            .map(|_| {
                let len = (next() % 14) as usize;
                (0..len).map(|_| ALPHABET[(next() % ALPHABET.len() as u64) as usize]).collect()
            })
            .collect()
    }

    #[test]
    fn strip_ansi_codes_answers_as_the_char_by_char_version_did() {
        let mut buf = String::new();
        for s in tricky_strings() {
            let want = strip_ansi_codes_reference(&s);
            assert_eq!(strip_ansi_codes(&s), want, "for {s:?}");
            assert_eq!(strip_ansi_reuse(&s, &mut buf), want, "reused, for {s:?}");
        }
    }

    #[test]
    fn strip_mud_tag_answers_as_the_char_by_char_version_did() {
        for s in tricky_strings() {
            assert_eq!(strip_mud_tag(&s), strip_mud_tag_reference(&s), "for {s:?}");
        }
        for s in ["[Public:] Hello", "\x1b[31m[Chat(Bob)] Hi", "[a:]b", "[x(y)] z", " [Public:] x"] {
            assert_eq!(strip_mud_tag(s), strip_mud_tag_reference(s), "for {s:?}");
        }
    }

    #[test]
    fn contains_ignore_case_answers_as_lowercasing_does() {
        for s in tricky_strings().iter().step_by(7) {
            for needle in ["", "a", "m;", "ω", "中a", "Z", "\u{a0}"] {
                let lower = needle.to_lowercase();
                assert_eq!(contains_ignore_case(s, &lower), s.to_lowercase().contains(&lower), "{s:?} / {needle:?}");
            }
        }
        assert!(contains_ignore_case("You see a DRAGON here", "dragon"));
        assert!(!contains_ignore_case("You see a drake", "dragon"));
    }

    // --- strip_mud_tag ---

    #[test]
    fn test_strip_tag_colon() {
        assert_eq!(strip_mud_tag("[Public:] Hello world"), "Hello world");
    }

    #[test]
    fn test_strip_tag_paren() {
        assert_eq!(strip_mud_tag("[Chat(Bob)] Hello"), "Hello");
    }

    #[test]
    fn test_strip_tag_no_tag() {
        assert_eq!(strip_mud_tag("Hello world"), "Hello world");
    }

    #[test]
    fn test_strip_tag_no_space_after() {
        assert_eq!(strip_mud_tag("[tag:]text"), "[tag:]text");
    }

    #[test]
    fn test_strip_tag_indented() {
        assert_eq!(strip_mud_tag("  [Public:] Hello"), "  [Public:] Hello");
    }

    #[test]
    fn test_strip_tag_with_ansi() {
        let result = strip_mud_tag("\x1b[31m[Public:] Hello");
        assert!(result.starts_with("\x1b[31m"));
        assert!(result.ends_with("Hello"));
        assert!(!result.contains("[Public:]"));
    }

    #[test]
    fn test_strip_tag_empty_parens() {
        assert_eq!(strip_mud_tag("[time()] Hello"), "[time()] Hello");
    }

    // --- format_duration_short ---

    #[test]
    fn test_duration_seconds() {
        assert_eq!(format_duration_short(30), "30s");
    }

    #[test]
    fn test_duration_minutes() {
        assert_eq!(format_duration_short(300), "5m");
    }

    #[test]
    fn test_duration_hours() {
        assert_eq!(format_duration_short(9000), "2.5h");
    }

    #[test]
    fn test_duration_days() {
        assert_eq!(format_duration_short(172800), "2.0d");
    }

    // --- convert_temperatures ---

    #[test]
    fn test_temp_celsius_to_fahrenheit() {
        assert_eq!(convert_temperatures("0C"), "0C (32F)");
        assert_eq!(convert_temperatures("100C"), "100C (212F)");
    }

    #[test]
    fn test_temp_fahrenheit_to_celsius() {
        assert_eq!(convert_temperatures("32F"), "32F (0C)");
        assert_eq!(convert_temperatures("212F"), "212F (100C)");
    }

    #[test]
    fn test_temp_with_space() {
        assert_eq!(convert_temperatures("100 C"), "100 C (212F)");
    }

    #[test]
    fn test_temp_leaves_escape_sequences_alone() {
        // A cursor movement such as ESC[5C is not "5C", and must not become "5C (41F)".
        assert_eq!(convert_temperatures("go \x1b[5C here"), "go \x1b[5C here");
        assert_eq!(convert_temperatures("\x1b[2C"), "\x1b[2C");
        assert_eq!(convert_temperatures("\x1b[1;31m20C\x1b[0m"), "\x1b[1;31m20C (68F)\x1b[0m");
    }

    #[test]
    fn test_temp_no_match() {
        assert_eq!(convert_temperatures("hello world"), "hello world");
    }

    #[test]
    fn test_temp_negative() {
        assert_eq!(convert_temperatures("-40C"), "-40C (-40F)");
    }

    #[test]
    fn test_temp_in_sentence() {
        assert_eq!(convert_temperatures("It is 20C outside"), "It is 20C (68F) outside");
    }

    #[test]
    fn test_temp_decimal() {
        assert_eq!(convert_temperatures("37.5C"), "37.5C (100F)");
    }

    // --- world switching ---

    #[test]
    fn test_world_should_cycle() {
        let connected = WorldSwitchInfo {
            name: "a".into(), connected: true, unseen_lines: 0,
            pending_lines: 0, is_reconnecting: false, first_unseen_at: None,
        };
        let unseen = WorldSwitchInfo {
            name: "b".into(), connected: false, unseen_lines: 5,
            pending_lines: 0, is_reconnecting: false, first_unseen_at: None,
        };
        let idle = WorldSwitchInfo {
            name: "c".into(), connected: false, unseen_lines: 0,
            pending_lines: 0, is_reconnecting: false, first_unseen_at: None,
        };
        assert!(world_should_cycle(&connected));
        assert!(world_should_cycle(&unseen));
        assert!(!world_should_cycle(&idle));
    }

    #[test]
    fn test_world_switch_alphabetical() {
        let worlds = vec![
            WorldSwitchInfo { name: "Charlie".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
            WorldSwitchInfo { name: "Alpha".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
            WorldSwitchInfo { name: "Bravo".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
        ];
        // Sorted: Alpha(1), Bravo(2), Charlie(0)
        assert_eq!(calculate_next_world(&worlds, 1, WorldSwitchMode::Alphabetical), Some(2)); // Alpha -> Bravo
        assert_eq!(calculate_next_world(&worlds, 2, WorldSwitchMode::Alphabetical), Some(0)); // Bravo -> Charlie
        assert_eq!(calculate_next_world(&worlds, 0, WorldSwitchMode::Alphabetical), Some(1)); // Charlie -> Alpha (wrap)
    }

    #[test]
    fn test_world_switch_previous() {
        let worlds = vec![
            WorldSwitchInfo { name: "Alpha".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
            WorldSwitchInfo { name: "Bravo".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
        ];
        assert_eq!(calculate_prev_world(&worlds, 1, WorldSwitchMode::Alphabetical), Some(0));
        assert_eq!(calculate_prev_world(&worlds, 0, WorldSwitchMode::Alphabetical), Some(1)); // wrap
    }

    #[test]
    fn test_world_switch_unseen_first() {
        let t1 = std::time::Instant::now();
        let t2 = t1 + std::time::Duration::from_secs(1);
        let worlds = vec![
            WorldSwitchInfo { name: "Alpha".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
            WorldSwitchInfo { name: "Bravo".into(), connected: true, unseen_lines: 3, pending_lines: 0, is_reconnecting: false, first_unseen_at: Some(t2) },
            WorldSwitchInfo { name: "Charlie".into(), connected: true, unseen_lines: 1, pending_lines: 0, is_reconnecting: false, first_unseen_at: Some(t1) },
        ];
        // From Alpha, should go to Charlie (oldest unseen)
        assert_eq!(calculate_next_world(&worlds, 0, WorldSwitchMode::UnseenFirst), Some(2));
    }

    #[test]
    fn parse_split_args_takes_n_lines_then_a_world() {
        use SplitLines::{By, Set};
        assert_eq!(parse_split_args(""), Ok((None, None)));
        assert_eq!(parse_split_args("Big World"), Ok((None, Some("Big World".to_string()))));
        assert_eq!(parse_split_args("-n 10"), Ok((Some(Set(10)), None)));
        assert_eq!(parse_split_args("-n10 rome"), Ok((Some(Set(10)), Some("rome".to_string()))));
        assert_eq!(parse_split_args("  -n  3   act "), Ok((Some(Set(3)), Some("act".to_string()))));
        assert_eq!(parse_split_args("+3"), Ok((Some(By(3)), None)));
        assert_eq!(parse_split_args("-2 rome"), Ok((Some(By(-2)), Some("rome".to_string()))));
        assert_eq!(parse_split_args("+x"), Ok((None, Some("+x".to_string()))), "a world's name");
        for bad in ["-n", "-n 0", "-n x", "-n -2", "-x rome", "-n 2.5", "-", "-0", "+0", "-2.5", "-n +2"] {
            assert_eq!(parse_split_args(bad), Err("Usage: /split [-n <lines> | +<lines> | -<lines>] [world]".to_string()), "{bad}");
        }
    }

    #[test]
    fn split_lines_steps_from_what_shows_within_the_window() {
        assert_eq!(SplitLines::By(3).resolve(10, 19), 13);
        assert_eq!(SplitLines::By(-4).resolve(10, 19), 6);
        assert_eq!(SplitLines::By(-40).resolve(10, 19), 1, "each pane keeps a line");
        assert_eq!(SplitLines::By(40).resolve(10, 19), 19);
        assert_eq!(SplitLines::By(1).resolve(1, 0), 1);
        assert_eq!(SplitLines::Set(50).resolve(10, 19), 50, "-n is kept as given");
    }

    #[test]
    fn test_split_next_world() {
        let w = [("Charlie", true, false), ("alpha", true, false), ("Bravo", false, false), ("delta", true, false)];
        // From alpha: Bravo isn't connected, so Charlie; from delta, round to alpha.
        assert_eq!(split_next_world(&w, 1), Some(0));
        assert_eq!(split_next_world(&w, 3), Some(1));
        // Nothing else connected: the next of all worlds.
        let quiet = [("alpha", true, false), ("Bravo", false, false), ("Charlie", false, false)];
        assert_eq!(split_next_world(&quiet, 0), Some(1));
        assert_eq!(split_next_world(&[("only", true, false)], 0), None);
        // The Activity world is only ever named, never the next one.
        let act = [("alpha", true, false), ("Activity", false, true), ("Bravo", false, false)];
        assert_eq!(split_next_world(&act, 0), Some(2));
        assert_eq!(split_next_world(&[("alpha", true, false), ("Activity", false, true)], 0), None);
        // From the Activity world itself, the next connected world in order.
        assert_eq!(split_next_world(&act, 1), Some(0));
    }

    #[test]
    fn activity_line_world_is_the_first_word() {
        let label = crate::newbg::activity_label(&crate::encoding::NewIndicator::None, "8bit");
        assert_eq!(activity_line_world(&format!("{label}\x1b[31mYou hear a bell")).as_deref(), Some("8bit"));
        assert_eq!(activity_line_world("   "), None);
    }

    #[test]
    fn find_world_typed_takes_act_for_the_activity_world() {
        let w = [("alpha", false), ("Activity", true)];
        assert_eq!(find_world_typed(w, "ACT"), Some(1));
        assert_eq!(find_world_typed(w, "activity"), Some(1));
        assert_eq!(find_world_typed(w, "Alpha"), Some(0));
        assert_eq!(find_world_typed(w, "beta"), None);
        // A real world named Act wins.
        assert_eq!(find_world_typed([("Act", false), ("Activity", true)], "act"), Some(0));
        // No Activity world: act is nothing.
        assert_eq!(find_world_typed([("alpha", false)], "act"), None);
    }

    #[test]
    fn test_world_switch_skips_excluded_worlds() {
        let w = |name: &str, unseen: usize| WorldSwitchInfo { name: name.into(), connected: true, unseen_lines: unseen, pending_lines: 0, is_reconnecting: false, first_unseen_at: None };
        let worlds = vec![w("Alpha", 0), w("Bravo", 0), w("Charlie", 0), w("Delta", 0)];
        let next = |cur, ex: &[usize]| calculate_world_switch(&worlds, cur, WorldSwitchMode::Alphabetical, SwitchDirection::Next, ex);
        let prev = |cur, ex: &[usize]| calculate_world_switch(&worlds, cur, WorldSwitchMode::Alphabetical, SwitchDirection::Previous, ex);
        // Alpha with Bravo in the other pane: Next goes to Charlie, Prev to Delta.
        assert_eq!(next(0, &[1]), Some(2));
        assert_eq!(prev(0, &[3]), Some(2));
        assert_eq!(prev(2, &[1]), Some(0));
        // Only the excluded world left: nowhere to go.
        let two = vec![w("Alpha", 0), w("Bravo", 0)];
        assert_eq!(calculate_world_switch(&two, 0, WorldSwitchMode::Alphabetical, SwitchDirection::Next, &[1]), None);
        // Unseen First never picks the excluded world, however much it has.
        let busy = vec![w("Alpha", 0), w("Bravo", 9), w("Charlie", 2)];
        assert_eq!(calculate_world_switch(&busy, 0, WorldSwitchMode::UnseenFirst, SwitchDirection::Next, &[1]), Some(2));
    }

    #[test]
    fn test_world_switch_single_world() {
        let worlds = vec![
            WorldSwitchInfo { name: "Alpha".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
        ];
        assert_eq!(calculate_next_world(&worlds, 0, WorldSwitchMode::Alphabetical), None);
    }

    #[test]
    fn test_world_switch_no_cycleable() {
        let worlds = vec![
            WorldSwitchInfo { name: "Alpha".into(), connected: false, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
        ];
        assert_eq!(calculate_next_world(&worlds, 0, WorldSwitchMode::Alphabetical), None);
    }

    // --- reconnecting worlds: quiet retries, cycle tier, amber marker ---

    #[test]
    fn test_world_should_cycle_reconnecting() {
        // A world actively being retried by auto-reconnect: disconnected, no unseen/pending
        // (retry-timer chatter is silent - App::emit_reconnect_status never bumps either),
        // but still cycleable because it's reconnecting.
        let reconnecting = WorldSwitchInfo {
            name: "a".into(), connected: false, unseen_lines: 0,
            pending_lines: 0, is_reconnecting: true, first_unseen_at: None,
        };
        // A plain disconnected world: no reconnect scheduled, no activity - must NOT cycle,
        // or a normal dead world would clutter Next/Prev forever.
        let plain_disconnected = WorldSwitchInfo {
            name: "b".into(), connected: false, unseen_lines: 0,
            pending_lines: 0, is_reconnecting: false, first_unseen_at: None,
        };
        assert!(world_should_cycle(&reconnecting), "a reconnecting world must stay cycleable");
        assert!(!world_should_cycle(&plain_disconnected), "a plain disconnected world must not cycle");
    }

    #[test]
    fn test_world_switch_tiers_active_before_reconnecting() {
        // Alpha/Bravo are active (connected); Charlie/Delta are reconnecting-only (no
        // connection, no unseen/pending - just retrying). Alphabetical fallback must visit
        // every active world before any reconnecting-only world, in name order within each
        // tier - see calculate_world_switch's reconnecting_tier sort key.
        let worlds = vec![
            WorldSwitchInfo { name: "Delta".into(), connected: false, unseen_lines: 0, pending_lines: 0, is_reconnecting: true, first_unseen_at: None },
            WorldSwitchInfo { name: "Bravo".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
            WorldSwitchInfo { name: "Charlie".into(), connected: false, unseen_lines: 0, pending_lines: 0, is_reconnecting: true, first_unseen_at: None },
            WorldSwitchInfo { name: "Alpha".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
        ];
        // Indices: 0=Delta(reconnecting), 1=Bravo(active), 2=Charlie(reconnecting), 3=Alpha(active)
        // Tiered order should be: Alpha(3), Bravo(1), Charlie(2), Delta(0).
        assert_eq!(calculate_next_world(&worlds, 3, WorldSwitchMode::Alphabetical), Some(1), "Alpha -> Bravo (still tier 0)");
        assert_eq!(calculate_next_world(&worlds, 1, WorldSwitchMode::Alphabetical), Some(2), "from the last active world, Next lands on the first reconnecting world");
        assert_eq!(calculate_next_world(&worlds, 2, WorldSwitchMode::Alphabetical), Some(0), "Charlie -> Delta (both tier 1)");
        assert_eq!(calculate_next_world(&worlds, 0, WorldSwitchMode::Alphabetical), Some(3), "wraps back to Alpha");
        // And Previous from the first active world (Alpha) wraps to the last reconnecting
        // world (Delta), confirming the tiering (not just insertion order) drives the wrap.
        assert_eq!(calculate_prev_world(&worlds, 3, WorldSwitchMode::Alphabetical), Some(0));
    }

    #[test]
    fn test_world_switch_reconnecting_with_pending_counts_as_active_tier() {
        // A reconnecting world that ALSO has a genuine pending backlog (e.g. it was paused
        // with real content when it dropped) is NOT just retry-timer noise - it belongs in
        // tier 0 with the other active worlds, same as any other world with pending output.
        let worlds = vec![
            WorldSwitchInfo { name: "Alpha".into(), connected: true, unseen_lines: 0, pending_lines: 0, is_reconnecting: false, first_unseen_at: None },
            WorldSwitchInfo { name: "Bravo".into(), connected: false, unseen_lines: 0, pending_lines: 5, is_reconnecting: true, first_unseen_at: None },
            WorldSwitchInfo { name: "Charlie".into(), connected: false, unseen_lines: 0, pending_lines: 0, is_reconnecting: true, first_unseen_at: None },
        ];
        // Alphabetical tiered order: Alpha(0, tier 0), Bravo(1, tier 0 via pending), Charlie(2, tier 1).
        assert_eq!(calculate_next_world(&worlds, 0, WorldSwitchMode::Alphabetical), Some(1));
        assert_eq!(calculate_next_world(&worlds, 1, WorldSwitchMode::Alphabetical), Some(2));
    }

    // --- format_worlds_list ---

    #[test]
    fn test_worlds_list_empty() {
        assert_eq!(format_worlds_list(&[]), "No worlds connected.");
    }

    #[test]
    fn test_worlds_list_none_connected() {
        let worlds = vec![WorldListInfo {
            name: "test".into(), connected: false, is_current: false,
            is_ssl: false, is_proxy: false, unseen_lines: 0,
            last_send_secs: None, last_recv_secs: None,
            last_nop_secs: None, next_nop_secs: None, buffer_size: 0, hidden: false, pending: false,
        }];
        assert_eq!(format_worlds_list(&worlds), "No worlds connected.");
    }

    /// A world still connecting is listed, `[ Pending ]` where its unseen count goes
    /// (user request 2026-12-20); the columns stay lined up around it.
    #[test]
    fn test_worlds_list_shows_a_pending_world() {
        let world = |name: &str, connected: bool, pending: bool, unseen: usize| WorldListInfo {
            name: name.into(), connected, is_current: false,
            is_ssl: false, is_proxy: false, unseen_lines: unseen,
            last_send_secs: None, last_recv_secs: None,
            last_nop_secs: None, next_nop_secs: None, buffer_size: 3, hidden: false, pending,
        };
        let list = format_worlds_list(&[world("Up", true, false, 7), world("Down", false, true, 0), world("Off", false, false, 0)]);
        let plain = strip_ansi_codes(&list);
        let rows: Vec<&str> = plain.lines().collect();
        assert_eq!(rows.len(), 3, "the header, the connected world and the pending one: {plain}");
        assert!(rows[1].contains("Up") && rows[1].contains('7'));
        assert!(rows[2].contains("Down") && rows[2].contains(WORLDS_LIST_PENDING), "{plain}");
        assert!(!plain.contains("Off"), "a world neither connected nor connecting isn't listed");
        assert!(list.contains(&format!("\x1b[31m{WORLDS_LIST_PENDING}")), "in red");
        // The Unseen column ends at the same place in every row.
        let end = |row: &str, word: &str| row.find(word).unwrap() + word.len();
        assert_eq!(end(rows[0], "Unseen"), end(rows[2], WORLDS_LIST_PENDING), "{plain}");
        assert_eq!(end(rows[1], "7"), end(rows[2], WORLDS_LIST_PENDING), "{plain}");
        // Only a pending world: still a list, not "No worlds connected."
        assert!(format_worlds_list(&[world("Down", false, true, 0)]).contains("Down"));
    }

    #[test]
    fn test_worlds_list_has_content() {
        let worlds = vec![WorldListInfo {
            name: "TestWorld".into(), connected: true, is_current: true,
            is_ssl: true, is_proxy: false, unseen_lines: 5,
            last_send_secs: Some(60), last_recv_secs: Some(30),
            last_nop_secs: Some(120), next_nop_secs: Some(180),
            buffer_size: 100, hidden: false, pending: false,
        }];
        let result = format_worlds_list(&worlds);
        assert!(result.contains("World"));
        assert!(result.contains("TestWorld"));
    }

    // --- get_current_time_12hr ---

    #[test]
    fn test_time_12hr_format() {
        let time = get_current_time_12hr();
        assert!(time.contains(':'));
        let parts: Vec<&str> = time.split(':').collect();
        assert_eq!(parts.len(), 2);
        let hour: u32 = parts[0].parse().unwrap();
        assert!((1..=12).contains(&hour));
    }

    // --- local_time_from_epoch ---

    #[test]
    fn test_local_time_fields_valid() {
        // Use a recent timestamp to avoid timezone edge cases with epoch 0
        let lt = local_time_from_epoch(1700000000); // 2023-11-14
        assert!(lt.year >= 2023);
        assert!((1..=12).contains(&lt.month));
        assert!((1..=31).contains(&lt.day));
        assert!((0..=23).contains(&lt.hour));
        assert!((0..=59).contains(&lt.minute));
        assert!((0..=60).contains(&lt.second));
        assert!((0..=6).contains(&lt.weekday));
    }

    // --- parse_discord_timestamps ---

    #[test]
    fn test_discord_timestamp_formats() {
        let result = parse_discord_timestamps("<t:1736982420:t>");
        assert!(result.contains(':'));
        assert!(!result.contains("<t:"));
    }

    #[test]
    fn test_discord_timestamp_no_match() {
        assert_eq!(parse_discord_timestamps("no timestamps"), "no timestamps");
    }

    #[test]
    fn test_discord_timestamp_date_format() {
        let result = parse_discord_timestamps("<t:1736982420:d>");
        assert!(result.contains('/'));
    }

    #[test]
    fn test_discord_timestamp_invalid() {
        assert_eq!(parse_discord_timestamps("<t:notanumber:t>"), "<t:notanumber:t>");
    }

    #[test]
    fn test_discord_timestamp_mixed_text() {
        let result = parse_discord_timestamps("Event at <t:1736982420:t> is cool");
        assert!(result.starts_with("Event at "));
        assert!(result.ends_with(" is cool"));
        assert!(!result.contains("<t:"));
    }

    // ---- format_local_time tests ----

    fn make_lt(year: i32, month: i32, day: i32, hour: i32, minute: i32, second: i32) -> super::LocalTime {
        super::LocalTime { year, month, day, hour, minute, second, weekday: 0 }
    }

    #[test]
    fn test_format_local_time_default() {
        let lt = make_lt(2026, 6, 30, 14, 5, 9);
        assert_eq!(super::format_local_time(&lt, "%H:%M:%S"), "14:05:09");
    }

    #[test]
    fn test_format_local_time_date() {
        let lt = make_lt(2026, 6, 30, 14, 5, 9);
        assert_eq!(super::format_local_time(&lt, "%m/%d/%y"), "06/30/26");
        assert_eq!(super::format_local_time(&lt, "%Y-%m-%d"), "2026-06-30");
    }

    #[test]
    fn test_format_local_time_full() {
        let lt = make_lt(2026, 6, 30, 14, 5, 9);
        assert_eq!(super::format_local_time(&lt, "%m/%d/%y %H:%M:%S"), "06/30/26 14:05:09");
    }

    #[test]
    fn test_format_local_time_12h() {
        let lt_pm = make_lt(2026, 6, 30, 14, 5, 9);
        assert_eq!(super::format_local_time(&lt_pm, "%I:%M %p"), "02:05 PM");
        let lt_am = make_lt(2026, 6, 30, 0, 0, 0);
        assert_eq!(super::format_local_time(&lt_am, "%I:%M %p"), "12:00 AM");
    }

    #[test]
    fn test_format_local_time_percent_escape() {
        let lt = make_lt(2026, 6, 30, 14, 5, 9);
        assert_eq!(super::format_local_time(&lt, "%%"), "%");
        assert_eq!(super::format_local_time(&lt, "100%%"), "100%");
    }

    #[test]
    fn test_format_local_time_unknown_specifier_passthrough() {
        // TF-consistent: unknown %X passes through literally.
        // %:%S → unknown %: passes through, then %S is recognized → 09
        let lt = make_lt(2026, 6, 30, 14, 5, 9);
        assert_eq!(super::format_local_time(&lt, "%H:%M%:%S"), "14:05%:09");
        assert_eq!(super::format_local_time(&lt, "%Z"), "%Z");
        // Trailing bare % passes through
        assert_eq!(super::format_local_time(&lt, "%H%"), "14%");
    }
}

/// A client's address as a First Command's `%host%` shows it: an IPv4 address mapped
/// into IPv6 (`::ffff:1.2.3.4`, how a dual-stack listener reports an IPv4 peer) becomes
/// `1.2.3.4`; anything else is kept as given.
pub fn normalize_client_ip(ip: &str) -> String {
    let trimmed = ip.trim();
    match trimmed.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => v6.to_string(),
        },
        Ok(addr) => addr.to_string(),
        Err(_) => trimmed.to_string(),
    }
}

#[cfg(test)]
mod client_ip_tests {
    use super::normalize_client_ip;

    #[test]
    fn mapped_ipv4_is_shown_as_ipv4() {
        assert_eq!(normalize_client_ip("::ffff:192.168.2.6"), "192.168.2.6");
        assert_eq!(normalize_client_ip("::ffff:c0a8:206"), "192.168.2.6");
        assert_eq!(normalize_client_ip("192.168.2.6"), "192.168.2.6");
        assert_eq!(normalize_client_ip("fe80::1"), "fe80::1");
        assert_eq!(normalize_client_ip(" 10.0.0.1 "), "10.0.0.1");
        assert_eq!(normalize_client_ip("not-an-ip"), "not-an-ip");
    }
}

/// Text for the search benches (`cargo test --release -- --ignored --nocapture
/// bench_search`): deterministic MUD-ish lines of 8 to 15 words, about half with one word
/// coloured, one in fifty behind a `[chat:]` MUD tag, "dragon" in about one in a thousand.
#[cfg(test)]
pub(crate) mod bench_text {
    const WORDS: &[&str] = &[
        "the", "a", "you", "see", "north", "south", "goblin", "sword", "shield", "tells",
        "says", "room", "door", "gold", "coins", "in", "of", "and", "to", "with", "is",
        "are", "small", "large", "dark", "bright", "forest", "path", "river", "stone",
        "orc", "troll", "potion", "bag", "hp", "mana", "exits", "east", "west", "up",
        "down", "here", "there", "cloak", "ring", "wizard", "guard", "market", "inn", "ale",
    ];

    fn next(state: &mut u64) -> u64 {
        *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *state >> 33
    }

    pub(crate) fn line(i: u64) -> String {
        let mut s = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let n = 8 + next(&mut s) % 8;
        let mut out = String::with_capacity(100);
        if next(&mut s).is_multiple_of(50) {
            out.push_str("[chat:] ");
        }
        let colour_at = next(&mut s).is_multiple_of(2).then(|| next(&mut s) % n);
        let dragon_at = next(&mut s).is_multiple_of(1000).then(|| next(&mut s) % n);
        for w in 0..n {
            if w > 0 {
                out.push(' ');
            }
            let word = if Some(w) == dragon_at { "dragon" } else { WORDS[(next(&mut s) % WORDS.len() as u64) as usize] };
            if Some(w) == colour_at {
                out.push_str("\x1b[1;33m");
                out.push_str(word);
                out.push_str("\x1b[0m");
            } else {
                out.push_str(word);
            }
        }
        out
    }

    /// The median of three runs of `f`, in milliseconds, and its last result.
    pub(crate) fn median_ms<T>(mut f: impl FnMut() -> T) -> (f64, T) {
        let mut times = Vec::new();
        let mut last = None;
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let out = f();
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            last = Some(out);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        (times[1], last.expect("three runs"))
    }
}

#[cfg(test)]
mod glob_tests {
    use super::glob_matches_ci;

    #[test]
    fn a_glob_matches_the_whole_text_ignoring_case() {
        assert!(glob_matches_ci("*Character*name*", "Enter your character NAME:"));
        assert!(glob_matches_ci("*User*name*", "Username: "));
        assert!(glob_matches_ci("*Password*", "PASSWORD"));
        assert!(!glob_matches_ci("*Password*", "Pass word:"));
        assert!(glob_matches_ci("User*name*", "User name?"));
        assert!(!glob_matches_ci("User*name*", "Your user name?"), "no leading star: the start is fixed");
        assert!(glob_matches_ci("a?c", "ABC"));
        assert!(!glob_matches_ci("a?c", "ac"));
        assert!(glob_matches_ci("*", ""));
        assert!(glob_matches_ci("", ""));
        assert!(!glob_matches_ci("", "x"));
        assert!(glob_matches_ci("**a**b*", "xxaYYbZZ"));
        assert!(glob_matches_ci("*aab", "aaaab"), "a star backtracks");
    }
}
