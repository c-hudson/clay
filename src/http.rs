use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::RwLock;

// ============================================================================
// PrefixedStream — replays pre-read bytes before reading from inner stream
// ============================================================================

/// A stream wrapper that replays buffered bytes before reading from the inner stream.
/// Used to pass pre-read HTTP headers to the WebSocket handshake handler.
pub struct PrefixedStream<S> {
    prefix: Vec<u8>,
    prefix_pos: usize,
    inner: S,
}

impl<S> PrefixedStream<S> {
    pub fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self { prefix, prefix_pos: 0, inner }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.prefix_pos < this.prefix.len() {
            let remaining = &this.prefix[this.prefix_pos..];
            let to_copy = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..to_copy]);
            this.prefix_pos += to_copy;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

// ============================================================================
// Remote Connection Logging
// ============================================================================

/// Log a remote connection event to ~/.clay/remote.log
/// `cargo test` was appending real BANNED/KNOCK-*/... lines to the user's live
/// ~/.clay/remote.log — tests exercise the same gate/ban/knock code paths that
/// production does, but must never touch a real user's files, so this is a no-op in
/// test builds (the `#[cfg(not(test))]` real implementation below never compiles in).
#[cfg(test)]
pub fn log_remote_event(_event_type: &str, _ip: &str, _details: &str) {}

#[cfg(not(test))]
pub fn log_remote_event(event_type: &str, ip: &str, details: &str) {
    use std::io::Write;
    let timestamp = crate::util::local_time_now();
    let time_str = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        timestamp.year, timestamp.month, timestamp.day,
        timestamp.hour, timestamp.minute, timestamp.second);

    let log_line = format!("[{}] {}", time_str, remote_log_entry(event_type, ip, details));

    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::clay_root_config_path("remote.log"))
    {
        let _ = file.write_all(log_line.as_bytes());
    }
}

/// The longest detail `remote.log` keeps of one event.
const REMOTE_LOG_DETAIL_MAX: usize = 2000;

/// Text from outside made safe to keep and show: one line, no control characters (a
/// terminal's escape codes included), at most `max` characters.
fn one_plain_line(text: &str, max: usize) -> String {
    text.chars().take(max).map(|c| if c.is_control() { '?' } else { c }).collect()
}

/// One `remote.log` entry after its date, always exactly one line whatever is in it
/// (security review 2026-12-21). Much of a detail is the peer's own text, some of it sent
/// before any login - a message's `type`, serde's quote of it - and a newline in it wrote a
/// line of the peer's choosing: `[date] BANNED <any address>`, which the fail2ban jail in
/// README.fail2ban.md turns into a firewall rule. Every event goes through here, so no
/// call site has to remember to.
#[cfg_attr(test, allow(dead_code))]
fn remote_log_entry(event_type: &str, ip: &str, details: &str) -> String {
    format!("{} {} {}\n", event_type, one_plain_line(ip, 200), one_plain_line(details, REMOTE_LOG_DETAIL_MAX))
}

/// Log an HTTP 404 error
pub fn log_http_404(ip: &str, path: &str) {
    log_remote_event("HTTP-404", ip, path);
}

/// Log a WebSocket authentication attempt
pub fn log_ws_auth(ip: &str, success: bool, username: Option<&str>) {
    let details = match (success, username) {
        (true, Some(user)) => format!("AUTH-SUCCESS user={}", user),
        (true, None) => "AUTH-SUCCESS".to_string(),
        (false, _) => "AUTH-FAILURE".to_string(),
    };
    log_remote_event("WEBSOCKET", ip, &details);
}

/// Log when an IP is banned
pub fn log_ban(ip: &str, ban_type: &str, reason: &str) {
    let details = format!("{} reason={}", ban_type, reason);
    log_remote_event("BANNED", ip, &details);
}

// ============================================================================
// Shared HTTP constants and helpers (used by all server implementations)
// ============================================================================

/// Embedded HTML for the web interface
pub(crate) const WEB_INDEX_HTML: &str = include_str!("web/index.html");

/// Embedded CSS for the web interface
const WEB_STYLE_CSS: &str = include_str!("web/style.css");

/// Embedded JavaScript for the web interface
pub(crate) const WEB_APP_JS: &str = include_str!("web/app.js");

/// Embedded theme editor HTML
const WEB_THEME_EDITOR_HTML: &str = include_str!("web/theme-editor.html");

/// Embedded keybind editor HTML
const WEB_KEYBIND_EDITOR_HTML: &str = include_str!("web/keybind-editor.html");

/// Embedded action editor HTML
const WEB_ACTION_EDITOR_HTML: &str = include_str!("web/action-editor.html");

/// app.js's `INTERNAL_COMMANDS` (names without the `/`), read out of the web client itself
/// so nothing keeps a second copy: the action editor page's name check and the native
/// GUI's completion and name check use it.
pub(crate) fn internal_command_names() -> &'static [String] {
    static LIST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        let Some(start) = WEB_APP_JS.find("const INTERNAL_COMMANDS = [") else { return Vec::new() };
        let body = &WEB_APP_JS[start..];
        let Some(end) = body.find("];") else { return Vec::new() };
        body[..end].split('\'').skip(1).step_by(2).map(str::to_string).collect()
    })
}

/// Bundled fonts (latin subset, variable weight)
/// (also served by the desktop GUI's clay:// handler, webview_gui.rs)
pub(crate) const FONT_JETBRAINS_MONO: &[u8] = include_bytes!("web/fonts/jetbrains-mono-latin-wght.woff2");
pub(crate) const FONT_NUNITO: &[u8] = include_bytes!("web/fonts/nunito-latin-400.woff2");

/// Clay logo image. Same source `webview_gui.rs` embeds for the native desktop GUI's
/// `clay://clay2.png` splash image — served here too so any HTTP-connected client (the
/// Android app's local-mode WebView included) can show the same picture instead of the
/// ASCII-art splash (`App::generate_splash_lines`).
const CLAY_LOGO_PNG: &[u8] = include_bytes!("../clay2.png");

/// Seconds to wait for first bytes of an HTTP request before dropping the connection.
pub(crate) const READ_TIMEOUT_SECS: u64 = 10;
/// Seconds to wait for a TLS handshake to complete before recording a violation and dropping.
const TLS_TIMEOUT_SECS: u64 = 10;
/// Maximum simultaneous HTTP/HTTPS connections allowed per IP address.
const MAX_HTTP_CONNECTIONS_PER_IP: usize = 10;
/// Maximum simultaneous WebSocket connections allowed per IP address.
const MAX_WS_CONNECTIONS_PER_IP: usize = 20;

/// Handle a plain HTTP connection on the HTTPS port. Reuses `decide_route` — the exact
/// same decision `route_connection` makes for every other HTTP request — instead of a
/// hand-rolled reachability check. That duplicate check is exactly what caused the
/// reported bug: it never received `in_allow_list`, so an allow-listed user hitting
/// `http://host:9000/` (instead of `https://`) was treated as unreachable and struck,
/// while the identical request over `https://` correctly got the D2 grace redirect.
/// Since the accept-time gate (D3) already drops every non-listed IP before a
/// connection can reach here at all, the only IPs this function can ever strike are
/// allow-listed ones — so keeping this decision byte-for-byte in sync with
/// `decide_route` (by calling it, not re-deriving it) matters more here than anywhere
/// else in this file.
async fn redirect_http_to_https<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    port: u16,
    is_localhost: bool,
    in_allow_list: bool,
    knocked: bool,
    gate: &SecurityGate,
    client_ip: &str,
) {
    let mut buf = [0u8; 4096];
    let n = match tokio::time::timeout(
        std::time::Duration::from_secs(READ_TIMEOUT_SECS),
        stream.read(&mut buf),
    ).await {
        Ok(Ok(n)) if n > 0 => n,
        _ => return,
    };
    let request = String::from_utf8_lossy(&buf[..n]);
    let (method, full_path) = match parse_http_request(&request) {
        Some(v) => v,
        None => {
            // The caller only reaches this function when the peeked first byte isn't
            // 0x16 (TLS ClientHello), so a parse failure here can't be the
            // HSTS/HTTPS-first false positive route_connection has to account for —
            // it's genuine garbage. Mirror route_connection's HTTP-DROP + strike.
            log_remote_event("HTTP-DROP", client_ip, "unparseable-request");
            gate.strike(client_ip, "unparseable-request").await;
            return;
        }
    };
    let path = full_path.split('?').next().unwrap_or(full_path);

    let host = get_host_from_request(&request);
    let host = if host.is_empty() { "localhost".to_string() } else { host };
    // C3 (security remediation): the Host header is client-controlled and gets
    // interpolated into both the Location header and the redirect HTML body below —
    // sanitize it the same way handle_http_routes does for its WS_HOST substitution
    // (:493) before it's used for anything, closing a reflected-XSS/open-redirect hole
    // (e.g. `Host: "><script>...`). CRLF injection isn't possible here since `host` is
    // always a single line from `.lines()`.
    let host: String = host.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == ':')
        .collect();
    let build_location = |p: &str| if port == 443 {
        format!("https://{}{}", host, p)
    } else {
        format!("https://{}:{}{}", host, port, p)
    };

    match decide_route(method, path, &gate.web_path, is_localhost, in_allow_list, knocked) {
        RouteDecision::SilentDrop { violation } => {
            if let Some(reason) = violation {
                gate.strike(client_ip, &reason).await;
            }
            log_remote_event("HTTP-DROP", client_ip, path);
        }
        // decide_route already resolved the reachable target (e.g. the D2 grace
        // redirect from "/" to "/{web_path}/" for an allow-listed IP) — send the
        // client straight there over HTTPS instead of bouncing through a second,
        // same-protocol redirect.
        RouteDecision::Redirect(location) => {
            let response = build_redirect_response(&build_location(&location), false);
            let _ = stream.write_all(&response).await;
        }
        // Serve / legacy fallthrough: the original requested path is what would be
        // served (or 404'd/405'd) on the HTTPS side, so redirect to it unchanged.
        RouteDecision::Serve(_) | RouteDecision::NotFoundLegacy | RouteDecision::MethodNotAllowedLegacy => {
            let response = build_redirect_response(&build_location(path), false);
            let _ = stream.write_all(&response).await;
        }
    }
}

/// Parse an HTTP request line and return the method and path
fn parse_http_request(request: &str) -> Option<(&str, &str)> {
    let first_line = request.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let path = parts.next()?;
    Some((method, path))
}

/// Extract Host header from HTTP request (without port)
fn get_host_from_request(request: &str) -> String {
    for line in request.lines() {
        if line.to_lowercase().starts_with("host:") {
            let host = line[5..].trim();
            // Remove port if present
            if let Some(colon_pos) = host.rfind(':') {
                return host[..colon_pos].to_string();
            }
            return host.to_string();
        }
    }
    String::new()
}

/// Build an HTTP response with the given status, content type, and body
fn build_binary_http_response(status: u16, status_text: &str, content_type: &str, body: &[u8], is_https: bool) -> Vec<u8> {
    let mut headers = format!(
        "HTTP/1.1 {} {}\r\n\
         Content-Type: {}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: max-age=31536000, immutable\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n",
        status, status_text, content_type, body.len()
    );
    if is_https {
        headers.push_str("Strict-Transport-Security: max-age=31536000\r\n");
    }
    headers.push_str("\r\n");
    let mut response = headers.into_bytes();
    response.extend_from_slice(body);
    response
}

fn build_http_response(status: u16, status_text: &str, content_type: &str, body: &str, is_https: bool) -> Vec<u8> {
    let mut headers = format!(
        "HTTP/1.1 {} {}\r\n\
         Content-Type: {}; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         X-Frame-Options: DENY\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https: http:; connect-src 'self' ws: wss:; frame-ancestors 'none'\r\n\
         Connection: close\r\n",
        status, status_text, content_type, body.len()
    );
    if is_https {
        headers.push_str("Strict-Transport-Security: max-age=31536000\r\n");
    }
    headers.push_str("\r\n");
    headers.push_str(body);
    headers.into_bytes()
}

/// Route result from handle_http_routes - indicates whether a 404 violation occurred
enum RouteResult {
    /// Route matched, response ready
    Ok(Vec<u8>),
    /// 404 - path not found (includes the path for violation tracking)
    NotFound(Vec<u8>, String),
    /// Method not allowed
    MethodNotAllowed(Vec<u8>),
}

/// Check if an HTTP request is a WebSocket upgrade request
fn is_websocket_upgrade(request: &str) -> bool {
    for line in request.lines() {
        let lower = line.to_lowercase();
        if lower.starts_with("upgrade:") && lower.contains("websocket") {
            return true;
        }
    }
    false
}

/// Pure routing decision, decoupled from response-body generation. Implements D2 (see
/// docs/design/SECURITY-ROADMAP.md): stealth `/{web_path}/...` prefix routing, localhost dual
/// roots, the allow-listed grace redirect from `/`, and silent drops (with a
/// favicon/apple-touch-icon strike exemption) for everything else in stealth mode.
/// `knocked` (D4): `route_connection` only reaches `decide_route` for non-WS-upgrade
/// requests (WS upgrades are handled earlier, at any path, for a knocked connection) —
/// so any request that gets here on an already-knocked connection is a static request
/// the knock does not authorize. Silently drop it, no violation (the key was already
/// proven; don't self-ban a buggy client) — `route_connection` logs `KNOCK-HTTP-DENIED`
/// for this case instead of the usual `HTTP-DROP`.
#[derive(Debug, Clone, PartialEq)]
enum RouteDecision {
    Serve(String),
    Redirect(String),
    SilentDrop { violation: Option<String> },
    NotFoundLegacy,
    MethodNotAllowedLegacy,
}

/// Static asset paths served at the legacy root (`/`) or, in stealth mode, under the
/// `/{web_path}/` prefix. A single list so `decide_route`'s allow-check and
/// `handle_http_routes`'s content dispatch can't drift apart.
const KNOWN_ASSET_PATHS: &[&str] = &[
    "/", "/index.html", "/style.css", "/app.js", "/theme-editor",
    "/keybind-editor", "/action-editor",
    "/fonts/jetbrains-mono-latin-wght.woff2", "/fonts/nunito-latin-400.woff2",
    "/favicon.ico", "/clay2.png",
];

fn is_known_asset(path: &str) -> bool {
    KNOWN_ASSET_PATHS.contains(&path)
}

/// Browsers auto-request these regardless of any stealth path prefix — dropped like any
/// other unrecognized path in stealth mode, but never strike a violation for them.
fn is_favicon_exempt(path: &str) -> bool {
    path == "/favicon.ico" || path.starts_with("/apple-touch-icon")
}

/// If `path` starts with the `/{web_path}` segment, return the remainder re-rooted at
/// `/`: `""` for an exact `/{web_path}` match (caller redirects to the trailing-slash
/// form), `"/"` for `/{web_path}/`, `"/rest"` for `/{web_path}/rest`. Returns `None` if
/// `web_path` is empty or `path` doesn't start with the prefix (as a path segment, so
/// `/clayfoo` does not match prefix `/clay`).
fn strip_web_path_prefix(path: &str, web_path: &str) -> Option<String> {
    if web_path.is_empty() {
        return None;
    }
    let prefix = format!("/{}", web_path);
    if path == prefix {
        return Some(String::new());
    }
    let rest = path.strip_prefix(&prefix)?;
    let after_slash = rest.strip_prefix('/')?;
    Some(if after_slash.is_empty() { "/".to_string() } else { format!("/{}", after_slash) })
}

fn decide_route(
    method: &str,
    path: &str,
    web_path: &str,
    is_localhost: bool,
    in_allow_list: bool,
    knocked: bool,
) -> RouteDecision {
    // D4: a knock is transport gating only — it does not authorize static HTTP
    // content. route_connection dispatches WS upgrades before ever calling
    // decide_route, so reaching here on a knocked connection means a static request;
    // silently drop it (no violation).
    if knocked {
        return RouteDecision::SilentDrop { violation: None };
    }

    let legacy_mode = web_path.is_empty();

    // Localhost: legacy roots AND /{web_path}/... both always work, unconditionally —
    // the GUI WebView (which always connects via 127.0.0.1) must never be gated.
    if is_localhost {
        if method != "GET" {
            return RouteDecision::MethodNotAllowedLegacy;
        }
        if is_known_asset(path) {
            return RouteDecision::Serve(path.to_string());
        }
        if !legacy_mode {
            if let Some(inner) = strip_web_path_prefix(path, web_path) {
                if inner.is_empty() {
                    return RouteDecision::Redirect(format!("/{}/", web_path));
                }
                if is_known_asset(&inner) {
                    return RouteDecision::Serve(inner);
                }
            }
        }
        return RouteDecision::NotFoundLegacy;
    }

    // Non-localhost, legacy mode (web_path == "") — unchanged pre-stealth behavior.
    if legacy_mode {
        if method != "GET" {
            return RouteDecision::MethodNotAllowedLegacy;
        }
        if is_known_asset(path) {
            return RouteDecision::Serve(path.to_string());
        }
        return RouteDecision::NotFoundLegacy;
    }

    // Non-localhost, stealth mode.
    if method != "GET" {
        return RouteDecision::SilentDrop { violation: Some("method-not-allowed".to_string()) };
    }

    // Grace: an IP actually IN the allow list (not merely open mode) gets bounced from
    // the legacy root to /{web_path}/ instead of being dropped.
    if in_allow_list && (path == "/" || path == "/index.html") {
        return RouteDecision::Redirect(format!("/{}/", web_path));
    }

    if let Some(inner) = strip_web_path_prefix(path, web_path) {
        if inner.is_empty() {
            return RouteDecision::Redirect(format!("/{}/", web_path));
        }
        if is_known_asset(&inner) {
            return RouteDecision::Serve(inner);
        }
        return if is_favicon_exempt(&inner) {
            RouteDecision::SilentDrop { violation: None }
        } else {
            RouteDecision::SilentDrop { violation: Some(format!("stealth-404:{}", inner)) }
        };
    }

    // Doesn't start with /{web_path} at all — random probe (or a browser auto-request
    // for /favicon.ico / apple-touch-icon at the true root, which is exempt).
    if is_favicon_exempt(path) {
        RouteDecision::SilentDrop { violation: None }
    } else {
        RouteDecision::SilentDrop { violation: Some(format!("stealth-probe:{}", path)) }
    }
}

/// HTML-escape a string for safe interpolation into an HTML response body (not
/// attribute/URL-safe on its own — callers that also use the value as a URL/attribute,
/// like `build_redirect_response`, sanitize the value separately before it reaches here).
fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Build a 301 redirect response with a `Location` header (e.g. `/{web_path}` →
/// `/{web_path}/`, or the allow-listed grace redirect from `/`).
/// `location` is reflected both in the `Location` header (raw — callers are
/// responsible for it being a well-formed URL, e.g. `redirect_http_to_https` sanitizes
/// the Host component before building it, C3 security remediation) and in the HTML
/// body (HTML-escaped here, since the header value alone is not attribute/HTML-safe).
fn build_redirect_response(location: &str, is_https: bool) -> Vec<u8> {
    let escaped = html_escape(location);
    let body = format!("Redirecting to <a href=\"{loc}\">{loc}</a>", loc = escaped);
    let mut headers = format!(
        "HTTP/1.1 301 Moved Permanently\r\n\
         Location: {}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n",
        location, body.len()
    );
    if is_https {
        headers.push_str("Strict-Transport-Security: max-age=31536000\r\n");
    }
    headers.push_str("\r\n");
    headers.push_str(&body);
    headers.into_bytes()
}

/// Handle HTTP route matching and response generation (shared by all server implementations).
/// `path` is the already-resolved inner path (query string stripped, `/{web_path}` prefix
/// already stripped by the caller via `decide_route`/`strip_web_path_prefix`).
/// WS_PORT is injected as 0 (sentinel) — the JS client uses window.location.port.
fn handle_http_routes(
    method: &str,
    path: &str,
    host: &str,
    ws_use_tls: bool,
    theme_css_vars: &str,
    is_https: bool,
    web_path: &str,
) -> Option<RouteResult> {
    if method != "GET" {
        return Some(RouteResult::MethodNotAllowed(
            build_http_response(405, "Method Not Allowed", "text/plain", "Method Not Allowed", is_https)
        ));
    }

    // Only allow hostname-valid characters (alphanumeric, dots, hyphens, colons for port)
    let sanitized_host: String = host.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == ':')
        .collect();
    let response = match path {
        "/" | "/index.html" => {
            let html = WEB_INDEX_HTML
                .replace("{{WEB_PATH}}", web_path)
                .replace("{{WS_HOST}}", &sanitized_host)
                .replace("{{WS_PORT}}", "0")
                .replace("{{WS_PROTOCOL}}", if ws_use_tls { "wss" } else { "ws" })
                .replace("{{WS_LOCAL_HOST}}", &sanitized_host)
                .replace("{{WS_REMOTE_HOST}}", "")
                .replace("{{CONNECTION_MODE}}", "auto")
                .replace("{{SHOW_CONNECTION_WINDOW}}", "false")
                // The web-front build's page (clay_web): no password, one world, a reduced
                // menu, a Reconnect overlay (app.js WEB_FRONT). A string, so a copy of the
                // page served without the substitution stays valid.
                .replace("{{WEB_FRONT}}", if cfg!(feature = "web-front") { "true" } else { "false" })
                // The two themes a visitor may choose between, on the page itself (app.js
                // applyWebFrontTheme); a visitor's Clay takes no theme message. `null` on
                // every other Clay. A string in the page, like WEB_FRONT.
                .replace("{{WEB_FRONT_THEMES}}", &crate::theme::ThemeColors::web_front_themes_json())
                .replace("{{THEME_CSS_VARS}}", theme_css_vars)
                // A browser fetches this page directly from the server it's about to
                // connect to over WS, so "local" and "remote" are the same binary here
                // by construction - always equal, never a real mismatch. Still must be
                // replaced with a real value (not left as literal "{{CLIENT_VERSION}}"
                // template text), or the version-mismatch check in app.js would see a
                // non-empty string that differs from the server's real version and fire
                // a false positive for every ordinary browser user.
                .replace("{{CLIENT_VERSION}}", crate::VERSION);
            RouteResult::Ok(build_http_response(200, "OK", "text/html", &html, is_https))
        }
        "/style.css" => {
            RouteResult::Ok(build_http_response(200, "OK", "text/css", WEB_STYLE_CSS, is_https))
        }
        "/app.js" => {
            RouteResult::Ok(build_http_response(200, "OK", "application/javascript", WEB_APP_JS, is_https))
        }
        "/theme-editor" => {
            let html = WEB_THEME_EDITOR_HTML
                .replace("{{THEME_CSS_VARS}}", theme_css_vars)
                .replace("{{WEB_PATH}}", web_path)
                .replace("{{WS_HOST}}", &sanitized_host)
                .replace("{{WS_PORT}}", "0")
                .replace("{{WS_PROTOCOL}}", if ws_use_tls { "wss" } else { "ws" });
            RouteResult::Ok(build_http_response(200, "OK", "text/html", &html, is_https))
        }
        "/keybind-editor" => {
            let html = WEB_KEYBIND_EDITOR_HTML
                .replace("{{THEME_CSS_VARS}}", theme_css_vars)
                .replace("{{WEB_PATH}}", web_path)
                .replace("{{WS_HOST}}", &sanitized_host)
                .replace("{{WS_PORT}}", "0")
                .replace("{{WS_PROTOCOL}}", if ws_use_tls { "wss" } else { "ws" });
            RouteResult::Ok(build_http_response(200, "OK", "text/html", &html, is_https))
        }
        "/action-editor" => {
            let html = WEB_ACTION_EDITOR_HTML
                .replace("{{THEME_CSS_VARS}}", theme_css_vars)
                .replace("{{INTERNAL_COMMANDS_JSON}}", &serde_json::to_string(internal_command_names()).unwrap_or_else(|_| "[]".into()))
                .replace("{{WEB_PATH}}", web_path)
                .replace("{{WS_HOST}}", &sanitized_host)
                .replace("{{WS_PORT}}", "0")
                .replace("{{WS_PROTOCOL}}", if ws_use_tls { "wss" } else { "ws" });
            RouteResult::Ok(build_http_response(200, "OK", "text/html", &html, is_https))
        }
        "/fonts/jetbrains-mono-latin-wght.woff2" => {
            RouteResult::Ok(build_binary_http_response(200, "OK", "font/woff2", FONT_JETBRAINS_MONO, is_https))
        }
        "/fonts/nunito-latin-400.woff2" => {
            RouteResult::Ok(build_binary_http_response(200, "OK", "font/woff2", FONT_NUNITO, is_https))
        }
        "/clay2.png" => {
            RouteResult::Ok(build_binary_http_response(200, "OK", "image/png", CLAY_LOGO_PNG, is_https))
        }
        "/favicon.ico" => {
            RouteResult::Ok(build_http_response(204, "No Content", "image/x-icon", "", is_https))
        }
        _ => {
            RouteResult::NotFound(
                build_http_response(404, "Not Found", "text/plain", "Not Found", is_https),
                path.to_string(),
            )
        }
    };
    Some(response)
}

/// Result of `gate_connection`. `knocked` is `true` when the connection presented a
/// valid CLAY-KNOCK v1 preamble (D4, docs/design/SECURITY-ROADMAP.md).
#[derive(Debug, Clone, Copy, PartialEq)]
enum GateResult {
    Proceed { knocked: bool, in_allow_list: bool },
    Drop,
}

// ============================================================================
// CLAY-KNOCK v1 (D4, docs/design/SECURITY-ROADMAP.md) — binary in-band auth-key preamble
// ============================================================================
//
// Wire protocol, all on the same raw TCP socket, before TLS/HTTP:
//   1. C->S HELLO     (6 bytes):  C7 4C 41 59 01 00   (magic + version + reserved)
//   2. S->C CHALLENGE (34 bytes): C7 4B + 32 random bytes
//   3. C->S RESPONSE  (32 bytes): raw SHA256(auth_key_utf8_bytes || challenge_bytes)
//   4. S->C ACK       (2 bytes):  C7 06   (only on success)
// The leading 0xC7 is not `0x16` (TLS ClientHello), not ASCII (no HTTP method
// collision), and an invalid UTF-8 lead byte, so a 1-byte peek disambiguates all three
// protocols cleanly.

/// C->S HELLO magic: `0xC7` + ASCII "LAY".
pub(crate) const KNOCK_MAGIC: [u8; 4] = [0xC7, 0x4C, 0x41, 0x59];
/// C->S HELLO protocol version.
pub(crate) const KNOCK_VERSION: u8 = 0x01;
/// S->C CHALLENGE magic prefix (followed by 32 random bytes).
pub(crate) const KNOCK_CHALLENGE_MAGIC: [u8; 2] = [0xC7, 0x4B];
/// S->C ACK on successful knock.
pub(crate) const KNOCK_ACK: [u8; 2] = [0xC7, 0x06];

/// Validate a 6-byte C->S HELLO: magic + version match, reserved byte is zero.
fn parse_knock_hello(buf: &[u8; 6]) -> bool {
    buf[0..4] == KNOCK_MAGIC && buf[4] == KNOCK_VERSION && buf[5] == 0
}

/// Expected knock response: RAW `SHA256(key_utf8_bytes || challenge_bytes)`.
/// NOTE: this is a raw 32-byte digest, unlike `hash_with_challenge` (src/websocket.rs),
/// which hex-encodes its inputs and output for the WS auth-key challenge-response. The
/// knock protocol is binary throughout (D4) — do not confuse the two conventions.
pub(crate) fn knock_expected_response(key: &str, challenge: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    hasher.update(challenge);
    hasher.finalize().into()
}

/// Whether a knock nonce could be a WebSocket login challenge: 32 ASCII hex digits, which
/// is what `ServerHello.challenge` was until 1.7.40. **A client must never answer one**
/// (security review 2026-11-21): the knock's answer is `SHA256(key || nonce)` and the
/// login's is `hex(SHA256(key || challenge))`, the same hash over the same 32 bytes, and
/// the knock goes out before TLS - so anyone on the network path could read a server's
/// login challenge, hand it to a client as the knock nonce, and log in with the answer,
/// the certificate pin never coming into it. A real nonce is 32 random bytes (all hex
/// about once in 2^128, and the server never sends one that is: `knock_nonce`). The
/// server's half of the fix is the login challenge's length (`websocket::LOGIN_CHALLENGE_BYTES`):
/// 64 characters, which no 32-byte nonce can spell.
pub(crate) fn knock_nonce_could_be_login_challenge(nonce: &[u8; 32]) -> bool {
    nonce.iter().all(u8::is_ascii_hexdigit)
}

/// A knock nonce: 32 random bytes that a client's `knock_nonce_could_be_login_challenge`
/// check never refuses. `None`: the random source failed.
fn knock_nonce() -> Option<[u8; 32]> {
    let mut nonce = [0u8; 32];
    loop {
        getrandom::getrandom(&mut nonce).ok()?;
        if !knock_nonce_could_be_login_challenge(&nonce) {
            return Some(nonce);
        }
    }
}

/// Outcome of `run_knock_handshake`.
enum KnockOutcome {
    Success,
    Fail,
}

/// Run the CLAY-KNOCK v1 handshake (D4) on a connection whose first peeked byte was
/// `0xC7`. Consumes exactly the knock bytes via `read_exact`/`write_all` — on return the
/// stream is positioned exactly at the next protocol byte (TLS ClientHello or HTTP
/// request), whether the knock succeeded or not (failure still only consumes up to the
/// bytes defined by the protocol; there is no further read after a failed digest).
/// Every read/write is bounded by `READ_TIMEOUT_SECS`.
async fn run_knock_handshake(
    stream: &mut tokio::net::TcpStream,
    client_ip: &str,
    gate: &SecurityGate,
) -> KnockOutcome {
    let timeout_dur = std::time::Duration::from_secs(READ_TIMEOUT_SECS);

    let mut hello = [0u8; 6];
    match tokio::time::timeout(timeout_dur, stream.read_exact(&mut hello)).await {
        Ok(Ok(_)) => {}
        _ => {
            log_remote_event("KNOCK-FAIL", client_ip, "hello read timeout/eof");
            gate.strike(client_ip, "knock-hello-timeout").await;
            return KnockOutcome::Fail;
        }
    }
    if !parse_knock_hello(&hello) {
        log_remote_event("KNOCK-BAD-MAGIC", client_ip, "bad hello bytes");
        gate.strike(client_ip, "knock-bad-magic").await;
        return KnockOutcome::Fail;
    }

    let Some(challenge) = knock_nonce() else {
        log_remote_event("KNOCK-FAIL", client_ip, "rng failure");
        gate.strike(client_ip, "knock-rng-failure").await;
        return KnockOutcome::Fail;
    };
    let mut challenge_msg = [0u8; 34];
    challenge_msg[0..2].copy_from_slice(&KNOCK_CHALLENGE_MAGIC);
    challenge_msg[2..34].copy_from_slice(&challenge);
    if tokio::time::timeout(timeout_dur, stream.write_all(&challenge_msg)).await.is_err() {
        log_remote_event("KNOCK-FAIL", client_ip, "challenge write timeout");
        gate.strike(client_ip, "knock-write-timeout").await;
        return KnockOutcome::Fail;
    }

    let mut response = [0u8; 32];
    match tokio::time::timeout(timeout_dur, stream.read_exact(&mut response)).await {
        Ok(Ok(_)) => {}
        _ => {
            log_remote_event("KNOCK-FAIL", client_ip, "response read timeout/eof");
            gate.strike(client_ip, "knock-response-timeout").await;
            return KnockOutcome::Fail;
        }
    }

    // The single Clay's key, or any clay_multi user's (every key compared, in constant
    // time). No key at all => every knock fails.
    let matched = match &gate.auth_key {
        KeySource::Single(slot) => {
            let key = slot.read().unwrap().clone();
            match key {
                Some(k) if !k.is_empty() => {
                    let expected = knock_expected_response(&k, &challenge);
                    crate::util::constant_time_eq(&response, &expected)
                }
                _ => {
                    log_remote_event("KNOCK-FAIL", client_ip, "no auth key configured");
                    gate.strike(client_ip, "knock-no-key").await;
                    return KnockOutcome::Fail;
                }
            }
        }
        KeySource::Index(index) => index.knock_user(&challenge, &response).is_some(),
    };
    if !matched {
        log_remote_event("KNOCK-FAIL", client_ip, "digest mismatch");
        gate.strike(client_ip, "knock-bad-digest").await;
        return KnockOutcome::Fail;
    }

    if tokio::time::timeout(timeout_dur, stream.write_all(&KNOCK_ACK)).await.is_err() {
        log_remote_event("KNOCK-FAIL", client_ip, "ack write timeout");
        gate.strike(client_ip, "knock-ack-write-timeout").await;
        return KnockOutcome::Fail;
    }

    log_remote_event("KNOCK-OK", client_ip, "knock succeeded");
    gate.ban_list.clear_violations(client_ip);
    KnockOutcome::Success
}

/// Pure decision for the accept-time IP gate (D3, docs/design/SECURITY-ROADMAP.md), split out from
/// `gate_connection` purely so the branching logic is unit-testable without async I/O
/// (allow-list lock reads, reverse-DNS). Localhost and an empty allow list both mean
/// "let it through" but do NOT count as `in_allow_list` — `in_allow_list` only reflects
/// actual list/whitelist membership, which matters downstream (e.g. the D2 grace
/// redirect only fires for genuinely allow-listed IPs, not merely open-mode ones).
#[derive(Debug, Clone, Copy, PartialEq)]
enum GateDecision {
    Proceed { in_allow_list: bool },
    Drop,
}

fn decide_gate(is_localhost: bool, allow_list_empty: bool, matched: bool) -> GateDecision {
    if is_localhost || allow_list_empty {
        GateDecision::Proceed { in_allow_list: false }
    } else if matched {
        GateDecision::Proceed { in_allow_list: true }
    } else {
        GateDecision::Drop
    }
}

/// Whether `client_ip` matches the gate's allow list, folding in the runtime
/// `whitelisted_host` (an IP auto-authed from a previous successful WS login).
fn gate_ip_matches(
    client_ip: &str,
    whitelisted_host: Option<&str>,
    allow_list: &[String],
    hostname: Option<&str>,
) -> bool {
    if whitelisted_host == Some(client_ip) {
        return true;
    }
    crate::websocket::is_in_allow_list(client_ip, hostname, allow_list)
}

/// Accept-time security gate (D3 + D4). Peeks the first byte (10s timeout) to detect a
/// CLAY-KNOCK v1 preamble (`0xC7`, D4) BEFORE any allow-list logic; a successful knock
/// admits the connection regardless of allow-list membership (the client can't know its
/// own list status — D4). Otherwise: localhost always proceeds. An empty allow list is
/// open mode: proceed, `in_allow_list=false`. Otherwise proceed only if the IP is listed
/// or matches `whitelisted_host`; non-matching IPs are dropped with zero bytes sent —
/// this MUST run before any TLS peek/handshake or plain-HTTP redirect in every accept
/// loop. Per D3, a plain (non-knock) gate drop logs `GATE-DROP` and records NO ban
/// violation: banning here would also block the IP's one legitimate entry path (a
/// knock). Reverse-DNS is only performed when the allow list contains a hostname
/// pattern.
///
/// Takes a concrete `TcpStream` (not the generic `S: AsyncRead + AsyncWrite` used
/// elsewhere in this module) because the knock preamble detection needs `TcpStream`'s
/// non-consuming `peek()`, which isn't part of the generic `AsyncRead` trait. All three
/// accept loops call this before any TLS layering, so they always hold a raw
/// `TcpStream` at this point — peeking here doesn't disturb the byte the accept loops'
/// own later TLS-vs-plain-HTTP peek (or `route_connection`'s first read) still needs to
/// see, since `peek()` never consumes.
async fn gate_connection(
    stream: &mut tokio::net::TcpStream,
    client_ip: &str,
    gate: &SecurityGate,
) -> GateResult {
    let is_localhost = client_ip
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false);

    // D4: peek 1 byte to detect a knock preamble. Non-consuming, bounded by
    // READ_TIMEOUT_SECS. EOF/timeout => drop with a single GATE-TIMEOUT log line (no
    // violation — plenty of scanners connect-and-hang; not worth a strike).
    let mut peek_buf = [0u8; 1];
    let is_knock_attempt = match tokio::time::timeout(
        std::time::Duration::from_secs(READ_TIMEOUT_SECS),
        stream.peek(&mut peek_buf),
    ).await {
        Ok(Ok(n)) if n > 0 => peek_buf[0] == 0xC7,
        _ => {
            log_remote_event("GATE-TIMEOUT", client_ip, "no bytes before first-byte peek timeout");
            return GateResult::Drop;
        }
    };

    let mut knocked = false;
    if is_knock_attempt {
        match run_knock_handshake(stream, client_ip, gate).await {
            KnockOutcome::Success => knocked = true,
            KnockOutcome::Fail => return GateResult::Drop,
        }
    }

    let allow_list = gate.allow_list.read().unwrap().clone();
    let allow_list_empty = allow_list.is_empty();

    let matched = if is_localhost || allow_list_empty {
        false // unused by decide_gate on this branch
    } else {
        let whitelisted_host = gate.whitelisted_host.read().unwrap().clone();
        let has_hostname_patterns = allow_list.iter().any(|p| crate::websocket::is_hostname_pattern(p));
        let hostname = if has_hostname_patterns {
            crate::websocket::reverse_dns_lookup(client_ip).await
        } else {
            None
        };
        gate_ip_matches(client_ip, whitelisted_host.as_deref(), &allow_list, hostname.as_deref())
    };

    if knocked {
        // A proven knock bypasses the allow-list Drop outcome entirely (D4: "Knocks are
        // accepted from ANY non-banned IP including allow-listed ones") — but
        // `in_allow_list` is still whatever `matched` says, since D2's grace-redirect
        // and WS-path rules key off genuine list membership downstream.
        return GateResult::Proceed { knocked: true, in_allow_list: matched };
    }

    match decide_gate(is_localhost, allow_list_empty, matched) {
        GateDecision::Proceed { in_allow_list } => GateResult::Proceed { knocked: false, in_allow_list },
        GateDecision::Drop => {
            log_remote_event("GATE-DROP", client_ip, "not in allow list");
            GateResult::Drop
        }
    }
}

/// Route an incoming connection: detect WebSocket upgrades vs HTTP requests.
/// If ws_state is provided and the request is a WebSocket upgrade, hands off to the WS handler.
/// Otherwise, serves static HTTP content.
#[allow(clippy::too_many_arguments)]
async fn route_connection<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut stream: S,
    ws_state: Option<Arc<WsConnectionState>>,
    ws_use_tls: bool,
    theme_css_vars: &str,
    client_addr: std::net::SocketAddr,
    is_https: bool,
    http_guard: ConnectionGuard,
    ws_counter: &ConnectionCounter,
    gate: &SecurityGate,
    knocked: bool,
    // Computed by `gate_connection` at accept time (D3) and threaded through here —
    // true only for an IP genuinely in the allow list or matching whitelisted_host
    // (never true merely because the allow list is empty/open-mode).
    in_allow_list: bool,
    // The certificate's (`None`: a server without one), for the login (src/login2.rs).
    fingerprint: Option<&str>,
) {
    let client_ip = client_addr.ip().to_string();
    let is_localhost = client_addr.ip().is_loopback();

    let mut buf = [0u8; 4096];
    let n = match tokio::time::timeout(
        std::time::Duration::from_secs(READ_TIMEOUT_SECS),
        stream.read(&mut buf),
    ).await {
        Ok(Ok(n)) if n > 0 => n,
        _ => return,
    };
    // Buffer completely filled — likely oversized/malicious payload
    if n == buf.len() {
        gate.strike(&client_ip, "oversized-request").await;
        return;
    }

    // TLS ClientHello arriving at a plain-HTTP server (D6/decision 3, docs/design/SECURITY-ROADMAP.md):
    // browsers send these on their own (HSTS cache from an earlier web_secure=true run,
    // HTTPS-First mode) — log it, never strike. Checked on the raw first byte, BEFORE any
    // HTTP-shaped parsing of the bytes below: a real ClientHello's cipher-suite/extension
    // bytes are effectively random and can spuriously contain a space or newline byte,
    // which would make `parse_http_request` "succeed" with garbage method/path instead of
    // returning None — bypassing a check placed only in the parse-failure branch. The
    // first-byte peek is the same disambiguator the TLS accept loops already use (0x16 =
    // TLS, 0xC7 = knock [handled earlier in gate_connection], else = HTTP), so checking it
    // unconditionally here is both correct and reliable regardless of what follows it.
    if buf[0] == 0x16 {
        log_remote_event("TLS-ON-PLAIN", &client_ip, "TLS ClientHello received on a plain HTTP server");
        return;
    }

    let request = String::from_utf8_lossy(&buf[..n]);

    // Check for WebSocket upgrade
    if is_websocket_upgrade(&request) {
        let ws_path = parse_http_request(&request)
            .map(|(_, p)| p.split('?').next().unwrap_or(p))
            .unwrap_or("/");
        // D2: accept at ANY path if knocked, localhost, or allow-listed/whitelisted
        // (keeps old Android APKs working for allow-listed users). Open mode,
        // non-localhost: path must be exactly /{web_path}/ws (any path if web_path
        // empty — legacy mode). Wrong path => silent drop, NO violation (updated
        // Android clients probe /clay/ws then /ws; striking would ban legit devices).
        let path_ok = knocked
            || is_localhost
            || in_allow_list
            || gate.web_path.is_empty()
            || ws_path == format!("/{}/ws", gate.web_path);
        if !path_ok {
            log_remote_event("WS-PATH-DROP", &client_ip, ws_path);
            return;
        }
        if let Some(ws_state) = ws_state {
            // Acquire a WebSocket slot before starting the session
            let ws_guard = match ws_counter.try_acquire(&client_ip, MAX_WS_CONNECTIONS_PER_IP) {
                Some(g) => g,
                None => {
                    log_remote_event("WS-LIMIT", &client_ip, "websocket connection limit reached");
                    let response = build_http_response(503, "Service Unavailable", "text/plain", "Too many connections", is_https);
                    let _ = stream.write_all(&response).await;
                    return;
                }
            };
            // Release the HTTP slot — the WS session is tracked separately
            drop(http_guard);
            let client_id = ws_state.next_client_id();
            let pw_hash = ws_state.password_hash.clone();
            let pw_enabled = *ws_state.password_enabled.read().unwrap();
            let prefixed = PrefixedStream::new(buf[..n].to_vec(), stream);
            let _ws_guard = ws_guard;
            let door = fingerprint.filter(|_| ws_state.takes_logins()).map(|f| crate::login2::Door::new(f, is_https));
            let _ = crate::websocket::handle_ws_client_shown(
                prefixed,
                client_id,
                ws_state.backend.clone(),
                pw_hash,
                pw_enabled,
                ws_state.allow_list.clone(),
                ws_state.whitelisted_host.clone(),
                client_addr,
                ws_state.ban_list.clone(),
                knocked,
                false,
                None,
                door,
            ).await;
        } else {
            // WebSocket not configured (no password set)
            let response = build_http_response(503, "Service Unavailable", "text/plain", "WebSocket not configured", is_https);
            let _ = stream.write_all(&response).await;
        }
        return;
    }

    let (method, full_path) = match parse_http_request(&request) {
        Some(v) => v,
        None => {
            // Closes the unparseable-request hole: a bare `None => return` here was
            // silent and un-logged either way, so genuinely malformed input was free and
            // invisible in remote.log. The TLS-ClientHello-on-plain-server case is
            // already handled above (before parsing), so anything reaching here is
            // neither a knock nor a TLS handshake — genuine garbage.
            log_remote_event("HTTP-DROP", &client_ip, "unparseable-request");
            gate.strike(&client_ip, "unparseable-request").await;
            return;
        }
    };
    let path = full_path.split('?').next().unwrap_or(full_path);
    let host = get_host_from_request(&request);

    let (route_method, route_path) = match decide_route(method, path, &gate.web_path, is_localhost, in_allow_list, knocked) {
        RouteDecision::SilentDrop { violation } => {
            if let Some(reason) = violation {
                gate.strike(&client_ip, &reason).await;
            }
            // D4: a knocked connection hitting a static route (violation is always
            // None for this case — see decide_route) gets its own log event, no
            // violation — the key was already proven at the knock.
            if knocked {
                log_remote_event("KNOCK-HTTP-DENIED", &client_ip, path);
            } else {
                log_remote_event("HTTP-DROP", &client_ip, path);
            }
            return;
        }
        RouteDecision::Redirect(location) => {
            let response = build_redirect_response(&location, is_https);
            let _ = stream.write_all(&response).await;
            return;
        }
        RouteDecision::Serve(inner_path) => (method, inner_path),
        RouteDecision::NotFoundLegacy | RouteDecision::MethodNotAllowedLegacy => (method, path.to_string()),
    };

    // Normal HTTP request
    if let Some(route_result) = handle_http_routes(route_method, &route_path, &host, ws_use_tls, theme_css_vars, is_https, &gate.web_path) {
        let response = match route_result {
            RouteResult::Ok(r) => r,
            RouteResult::MethodNotAllowed(r) => {
                let _ = stream.write_all(&r).await;
                return;
            }
            RouteResult::NotFound(r, path) => {
                log_http_404(&client_ip, &path);
                gate.strike(&client_ip, &path).await;
                r
            }
        };

        if stream.write_all(&response).await.is_ok() {
            let _ = stream.shutdown().await;
        }
    }
}

/// Where an authenticated WebSocket connection's messages go, and whose client table it
/// joins.
#[derive(Clone)]
pub enum Backend {
    /// One Clay (every single-user mode): its client table and event channel, known
    /// before the login.
    Single {
        clients: Arc<std::sync::RwLock<HashMap<u64, crate::websocket::WsClientInfo>>>,
        event_tx: tokio::sync::mpsc::Sender<crate::AppEvent>,
    },
    /// A server of many Clays (`clay_multi`, `clay_web`): the login names the instance,
    /// and `Attacher::attach` hands the connection that instance's table and channel.
    Multi {
        attacher: Arc<dyn Attacher>,
        login: MultiLogin,
    },
}

/// How a `Backend::Multi` logs a connection in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MultiLogin {
    /// `clay_multi`: a username and password from password.dat, or a user's auth key.
    Users,
    /// `clay_web`: no password at all; every connection is a visitor.
    Anonymous,
}

/// Who a `Backend::Multi` login turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    User(String),
    Visitor { ip: String },
}

/// What `Attacher::attach` handed out, to give back to `release` when the connection ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ticket {
    User(String),
    Visitor(u64),
}

/// A connection's place in an instance.
pub struct Attached {
    pub clients: Arc<std::sync::RwLock<HashMap<u64, crate::websocket::WsClientInfo>>>,
    pub event_tx: tokio::sync::mpsc::Sender<crate::AppEvent>,
    /// What `AuthResponse.username` says.
    pub username: Option<String>,
    pub ticket: Ticket,
}

/// Why an instance would not take a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    TooManyFromIp,
    ServerFull,
    InstanceFailed(String),
    UnknownUser,
}

impl Refused {
    /// The `AuthResponse.error` the client is shown.
    pub fn message(&self) -> String {
        match self {
            Refused::TooManyFromIp => "Too many sessions from your address".to_string(),
            Refused::ServerFull => "The server is full".to_string(),
            Refused::InstanceFailed(why) => format!("Your Clay could not be started: {why}"),
            Refused::UnknownUser => "Authentication failed".to_string(),
        }
    }
}

/// The server of many Clays behind a `Backend::Multi` (`instance::InstanceManager`):
/// who a credential names, and the instance a logged-in connection joins. `attach` may
/// start an instance (a thread, an App, its files), so `handle_ws_client` runs it off the
/// async workers.
pub trait Attacher: Send + Sync {
    /// Makes what `check_user_password` needs of every user (`login2::warm`), on a thread of
    /// its own as the server starts.
    fn warm_logins(&self, _salt: &str) {}
    /// The user whose auth key `login` was made with (`KeyIndex`).
    fn key_user(&self, login: &crate::login2::Login) -> Option<String>;
    /// Was `login` made with `username`'s password (password.dat, re-read each time)? May
    /// take a moment (`Login::is_slow`).
    fn check_user_password(&self, username: &str, login: &crate::login2::Login) -> Option<crate::login2::Fits>;
    /// Join `who`'s instance, starting it if need be.
    fn attach(&self, who: Principal, client_id: u64) -> Result<Attached, Refused>;
    /// The connection with `ticket` ended.
    fn release(&self, ticket: &Ticket, client_id: u64);
}

/// Which auth key a CLAY-KNOCK answer is checked against: the single Clay's, or every
/// clay_multi user's (`instance::KeyIndex`).
#[derive(Clone)]
pub enum KeySource {
    Single(Arc<std::sync::RwLock<Option<String>>>),
    Index(Arc<crate::instance::KeyIndex>),
}

/// Shared WebSocket connection state passed from WebSocketServer to the unified HTTP+WS server.
pub struct WsConnectionState {
    /// The Clay (or the many Clays) behind this listener.
    pub backend: Backend,
    pub next_client_id: Arc<std::sync::Mutex<u64>>,
    pub password_hash: Arc<std::sync::RwLock<String>>,
    pub password_enabled: Arc<std::sync::RwLock<bool>>,
    pub allow_list: Arc<std::sync::RwLock<Vec<String>>>,
    pub whitelisted_host: Arc<std::sync::RwLock<Option<String>>>,
    pub ban_list: BanList,
}

impl WsConnectionState {
    /// Whether anything is checked at the login: on all but clay_web.
    fn takes_logins(&self) -> bool {
        !matches!(self.backend, Backend::Multi { login: MultiLogin::Anonymous, .. })
    }

    pub fn next_client_id(&self) -> u64 {
        let mut id = self.next_client_id.lock().unwrap();
        let current = *id;
        *id += 1;
        current
    }
}

/// Shared accept-time security state: allow-list IP gate (D3) + knock protocol (D4,
/// Phase 3). Exists even when no WebSocketServer is running (ws_state is None) so the
/// gate is always available at accept time. `allow_list`/`whitelisted_host` share the
/// SAME Arc as WebSocketServer when one exists (so runtime allow-list edits and
/// whitelisted-host auth are visible immediately); when no WebSocketServer exists yet,
/// callers construct fresh Arcs seeded from settings. `auth_key` mirrors
/// `App.ws_auth_key_shared`. `web_path` is fixed at server start (server restarts on
/// change) — sourced from `Settings.web_path` (sanitized, default `"clay"`; empty =
/// legacy mode serving the UI at `/`).
#[derive(Clone)]
pub struct SecurityGate {
    pub allow_list: Arc<std::sync::RwLock<Vec<String>>>,
    pub whitelisted_host: Arc<std::sync::RwLock<Option<String>>>,
    pub auth_key: KeySource,
    pub web_path: String,
    pub ban_list: BanList,
}

/// Pure decision for `SecurityGate::is_ban_exempt`, split out for testability without
/// reverse-DNS I/O — mirrors the `decide_gate`/`gate_ip_matches` split above. D6
/// (docs/design/SECURITY-ROADMAP.md): allow-listed IPs are never banned for probes, because once an
/// allow list is configured the accept-time gate (D3) already drops every non-listed IP
/// before it can reach any strike site — a scanner can never trigger one, so the only
/// IPs a probe-strike can possibly ban are legitimate, allow-listed ones. A bare `*`
/// allow-list entry is deliberately excluded: an allow list of `*` means "let everyone
/// reach the UI", not "nobody on the internet can ever be banned". `whitelisted_host` is
/// checked directly (it is not itself an allow-list entry).
fn decide_ban_exempt(
    ip: &str,
    whitelisted_host: Option<&str>,
    allow_list: &[String],
    hostname: Option<&str>,
) -> bool {
    if ip == "127.0.0.1" || ip == "::1" || ip == "localhost" {
        return true;
    }
    if whitelisted_host == Some(ip) {
        return true;
    }
    let specific: Vec<String> = allow_list.iter().filter(|p| p.trim() != "*").cloned().collect();
    if specific.is_empty() {
        return false;
    }
    crate::websocket::is_in_allow_list(ip, hostname, &specific)
}

impl SecurityGate {
    /// Record a probe/connection violation, unless the IP is exempt (D6). This is the
    /// one chokepoint every probe-strike site in this module should call instead of
    /// `ban_list.record_violation` directly. Returns true if the violation caused (or
    /// the IP already was) a ban.
    pub async fn strike(&self, ip: &str, reason: &str) -> bool {
        if self.is_ban_exempt(ip).await {
            return false;
        }
        self.ban_list.record_violation(ip, reason)
    }

    /// Localhost, or an IP matching a *specific* allow-list entry (exact IP, IP
    /// wildcard, or hostname pattern) — see `decide_ban_exempt` for the bare-`*`
    /// exclusion rationale. Reverse-DNS is only performed when the allow list actually
    /// contains a hostname pattern, same as `gate_connection`.
    async fn is_ban_exempt(&self, ip: &str) -> bool {
        let whitelisted_host = self.whitelisted_host.read().unwrap().clone();
        let allow_list = self.allow_list.read().unwrap().clone();
        let has_hostname_patterns = allow_list.iter()
            .filter(|p| p.trim() != "*")
            .any(|p| crate::websocket::is_hostname_pattern(p));
        let hostname = if has_hostname_patterns {
            crate::websocket::reverse_dns_lookup(ip).await
        } else {
            None
        };
        decide_ban_exempt(ip, whitelisted_host.as_deref(), &allow_list, hostname.as_deref())
    }
}

// ============================================================================
// HTTPS Web Interface Server
// ============================================================================

/// HTTPS server state for the web interface
pub struct HttpsServer {
    pub running: Arc<RwLock<bool>>,
    pub shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    pub port: u16,
    /// Keep trying the bind while the port is in use (see `bind_listener`): a reload or
    /// crash successor (`port_released_by_predecessor`), or `restart_http_server` dropping its own
    /// old listener. Off, a cold start's bind answers at once.
    pub bind_retry: bool,
    /// The certificate's, once started: what a client sees of this server, and its login is
    /// tied to (src/login2.rs).
    pub fingerprint: Option<Arc<str>>,
}

impl HttpsServer {
    pub fn new(port: u16) -> Self {
        Self {
            running: Arc::new(RwLock::new(false)),
            shutdown_tx: None,
            port,
            bind_retry: false,
            fingerprint: None,
        }
    }
}

/// Start the web server (unified HTTP+WS). `tls` is the certificate and key files: every
/// Clay has one (its own self-signed one if no other) except clay_web without a `cert_file`
/// in web.dat, which serves plain http to everyone (user ruling 2026-11-11, the one
/// exception to D8). With `None` there is no TLS acceptor: a remote plain request is served,
/// not redirected, and a TLS ClientHello is `TLS-ON-PLAIN` (`route_connection`).
pub async fn start_https_server(
    server: &mut HttpsServer,
    tls: Option<(&str, &str)>,
    ws_state: Option<Arc<WsConnectionState>>,
    ban_list: BanList,
    theme_css_vars: String,
    gate: SecurityGate,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut fingerprint: Option<Arc<str>> = None;
    let tls_acceptor = match tls {
        Some((cert_file, key_file)) => {
            let (certs, key) = crate::websocket::load_pem_cert_and_key(cert_file, key_file)?;
            fingerprint = certs.first().map(|c| crate::platform::danger_rustls::fingerprint(c).into());
            let config = crate::platform::danger_rustls::server_config(certs, key)
                .map_err(|e| format!("Failed to build TLS config: {}", e))?;
            Some(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
        }
        None => None,
    };

    let listener = bind_listener(if tls_acceptor.is_some() { "HTTPS" } else { "HTTP" }, server.port, server.bind_retry).await?;

    if let (Some(fp), Some(Backend::Multi { attacher, .. })) = (&fingerprint, ws_state.as_ref().map(|s| &s.backend)) {
        let (attacher, salt) = (attacher.clone(), crate::login2::Door::new(fp, true).salt);
        tokio::task::spawn_blocking(move || attacher.warm_logins(&salt));
    }

    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    server.shutdown_tx = Some(shutdown_tx);

    server.fingerprint = fingerprint.clone();
    let server_port = server.port;
    let running = Arc::clone(&server.running);
    *running.write().await = true;

    let theme_css_vars = Arc::new(theme_css_vars);
    let conn_counter = ConnectionCounter::new();
    let ws_counter = ConnectionCounter::new();
    let conn_rate = ConnRateLimiter::new(CONN_RATE_MAX, CONN_RATE_WINDOW);
    let mut accept_error_logged: Option<std::time::Instant> = None;
    let mut failed_accepts = 0u64;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                result = listener.accept() => {
                    match result {
                        Ok((mut stream, addr)) => {
                            if failed_accepts > 0 {
                                // With no descriptor left the log couldn't be opened either.
                                log_remote_event("ACCEPT-ERROR", "server", &format!("taking connections again after {failed_accepts} failed tries"));
                                failed_accepts = 0;
                            }
                            let client_ip = addr.ip().to_string();
                            if ban_list.is_banned(&client_ip) {
                                continue;
                            }
                            // A flood of new connections from one address (a DoS, a
                            // broken client in a tight loop) is a probe like any other:
                            // it strikes, and the usual ban follows. `strike` keeps the
                            // D6 exemptions, so an allow-listed address is only logged.
                            if conn_rate.note(&client_ip) == RateVerdict::Flooding {
                                log_remote_event("CONN-FLOOD", &client_ip,
                                    &format!("more than {CONN_RATE_MAX} connections in {} s", CONN_RATE_WINDOW.as_secs()));
                                // In a task of its own: a strike may look the address's
                                // name up (an allow list with hostnames), and whoever owns
                                // the address decides how long that takes.
                                let gate = gate.clone();
                                tokio::spawn(async move {
                                    gate.strike(&client_ip, "connection flood").await;
                                });
                                continue;
                            }
                            let guard = match conn_counter.try_acquire(&client_ip, MAX_HTTP_CONNECTIONS_PER_IP) {
                                Some(g) => g,
                                None => {
                                    log_remote_event("CONN-LIMIT", &client_ip, "connection limit reached");
                                    continue;
                                }
                            };
                            let _ = stream.set_nodelay(true);
                            crate::platform::enable_tcp_keepalive(&stream);
                            crate::platform::not_inherited(&stream);
                            let tls_acceptor = tls_acceptor.clone();
                            let fingerprint = fingerprint.clone();
                            let theme_css_vars = theme_css_vars.clone();
                            let ws_state = ws_state.clone();
                            let ws_counter = ws_counter.clone();
                            let gate = gate.clone();
                            tokio::spawn(async move {
                                match gate_connection(&mut stream, &client_ip, &gate).await {
                                    GateResult::Drop => {},
                                    GateResult::Proceed { knocked, in_allow_list } => {
                                        // Peek first byte to detect plain HTTP vs TLS
                                        let mut peek = [0u8; 1];
                                        match tokio::time::timeout(
                                            std::time::Duration::from_secs(READ_TIMEOUT_SECS),
                                            stream.peek(&mut peek),
                                        ).await {
                                            Ok(Ok(1)) if peek[0] != 0x16 => {
                                                // Not a TLS ClientHello. Localhost is always
                                                // served plain — no TLS handshake, no cert
                                                // prompt (desktop GUI WebView, local browser) -
                                                // and so is everyone on a server with no
                                                // certificate (clay_web, plain http). Remote
                                                // clients of a TLS server get redirected to
                                                // HTTPS (D2/D6: reuses decide_route via
                                                // gate/in_allow_list, see redirect_http_to_https).
                                                if addr.ip().is_loopback() || tls_acceptor.is_none() {
                                                    route_connection(stream, ws_state, false, &theme_css_vars, addr, false, guard, &ws_counter, &gate, knocked, in_allow_list, fingerprint.as_deref()).await;
                                                } else {
                                                    redirect_http_to_https(stream, server_port, false, in_allow_list, knocked, &gate, &client_ip).await;
                                                }
                                                return;
                                            }
                                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return,
                                            _ => {}
                                        }
                                        let Some(tls_acceptor) = tls_acceptor else {
                                            // A ClientHello on a plain server: route_connection
                                            // sees the 0x16, logs TLS-ON-PLAIN and ends it.
                                            route_connection(stream, ws_state, false, &theme_css_vars, addr, false, guard, &ws_counter, &gate, knocked, in_allow_list, fingerprint.as_deref()).await;
                                            return;
                                        };
                                        match tokio::time::timeout(
                                            std::time::Duration::from_secs(TLS_TIMEOUT_SECS),
                                            tls_acceptor.accept(stream),
                                        ).await {
                                            Ok(Ok(tls_stream)) => {
                                                route_connection(tls_stream, ws_state, true, &theme_css_vars, addr, true, guard, &ws_counter, &gate, knocked, in_allow_list, fingerprint.as_deref()).await;
                                            }
                                            Ok(Err(e)) => {
                                                log_remote_event("TLS-ERROR", &client_ip, &format!("{}", e));
                                            }
                                            Err(_) => {
                                                log_remote_event("TLS-TIMEOUT", &client_ip, "handshake timeout");
                                                gate.strike(&client_ip, "tls-timeout").await;
                                            }
                                        }
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            // Out of file descriptors, a connection aborted before it was
                            // taken: it passes. This used to end the loop, and with it the
                            // web server until a restart, with nothing said (security
                            // review 2026-12-21). Wait a little rather than spin.
                            failed_accepts += 1;
                            if accept_error_logged.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60)) {
                                accept_error_logged = Some(std::time::Instant::now());
                                log_remote_event("ACCEPT-ERROR", "server", &format!("couldn't take a connection, still listening: {e}"));
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        }
                    }
                }
                _ = &mut shutdown_rx => {
                    break;
                }
            }
        }
        *running.write().await = false;
    });

    Ok(())
}

// ============================================================================
// Ban List for HTTP/WebSocket security
// ============================================================================

/// Tracks violations and bans for IP addresses.
///
/// **A server's bans are kept in `bans.dat`** (user request 2026-12-09: "Implement 'clay'
/// bans that survive restarts. This includes hot reloads as well as quitting and starting";
/// ruling the same day: a ban never expires, only `/unban` lifts it). A server start makes
/// its list with `BanList::kept(clay_root_config_path(BANS_FILE))` - the console's `run_app`,
/// `apploop::prepare_app` for the main Clay (`-D`, the GUI masters, `--local-server`) and
/// `server::run` (one list per `clay_multi`/`clay_web` process, `bans.dat` beside web.dat for
/// clay_web) - so every way a Clay ends and starts again reads the same file, which no
/// reload state could carry everywhere. A ban is appended when it is made and its lines are
/// dropped when `/unban` removes it; nothing else rewrites the file, so a line deleted by
/// hand stays gone (once the server restarts) and another Clay sharing `~/.clay` keeps its
/// own. Strikes are not kept. `BanList::new()` is memory-only: every other App (a remote
/// console's, an instance's, a test's) uses it.
#[derive(Clone)]
pub struct BanList {
    /// Banned IPs
    banned: Arc<std::sync::RwLock<HashSet<String>>>,
    /// Violation count per IP (reset when banned)
    violations: Arc<std::sync::RwLock<HashMap<String, u32>>>,
    /// Last URL/reason that triggered the ban
    ban_reasons: Arc<std::sync::RwLock<HashMap<String, String>>>,
    /// The `bans.dat` this list is kept in (`kept`), else memory only.
    store: Option<Arc<std::path::PathBuf>>,
}

/// The file a server keeps its bans in, in `clay_root_config_dir()`.
pub const BANS_FILE: &str = "bans.dat";
/// A ban's reason is cut to this many characters in `bans.dat` (it can be a path a scanner
/// asked for).
const BAN_REASON_MAX: usize = 200;
/// One process's writes to its `bans.dat` go one at a time.
static BANS_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl BanList {
    pub fn new() -> Self {
        Self {
            banned: Arc::new(std::sync::RwLock::new(HashSet::new())),
            violations: Arc::new(std::sync::RwLock::new(HashMap::new())),
            ban_reasons: Arc::new(std::sync::RwLock::new(HashMap::new())),
            store: None,
        }
    }

    /// A server's list: the bans in `path` (a missing file is none), and every later ban
    /// and unban written there. See the type's doc.
    pub fn kept(path: std::path::PathBuf) -> Self {
        let mut list = Self::new();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        {
            let mut banned = list.banned.write().unwrap();
            let mut reasons = list.ban_reasons.write().unwrap();
            for (ip, reason) in text.lines().filter_map(parse_ban_line) {
                banned.insert(ip.clone());
                reasons.insert(ip, reason);
            }
        }
        let count = list.banned.read().unwrap().len();
        if count > 0 {
            crate::debug_log(crate::is_debug_enabled(), &format!("BANS: {count} kept in {}", path.display()));
        }
        list.store = Some(Arc::new(path));
        list
    }

    /// Append a new ban to `bans.dat` (a header first when the file is new).
    fn keep_ban(&self, ip: &str, reason: &str) {
        let Some(path) = self.store.as_deref() else { return };
        let _held = BANS_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let result = (|| -> std::io::Result<()> {
            use std::io::Write;
            let new = std::fs::metadata(path).map(|m| m.len() == 0).unwrap_or(true);
            let mut file = crate::util::secure_append_file(path)?;
            let mut text = String::new();
            if new {
                text.push_str(BANS_FILE_HEADER);
            }
            text.push_str(&ban_line(ip, reason));
            file.write_all(text.as_bytes())
        })();
        if let Err(e) = result {
            crate::debug_log(true, &format!("BANS: couldn't keep the ban of {ip} in {}: {e}", path.display()));
        }
    }

    /// Drop every line for `ip` from `bans.dat`, leaving the rest as it is.
    fn forget_ban(&self, ip: &str) {
        let Some(path) = self.store.as_deref() else { return };
        let _held = BANS_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let kept: String = text
            .split_inclusive('\n')
            .filter(|line| parse_ban_line(line).is_none_or(|(banned, _)| banned != ip))
            .collect();
        if kept.len() == text.len() {
            return;
        }
        let tmp = path.with_extension("dat.tmp");
        let result = crate::util::write_secret_file(&tmp, kept.as_bytes())
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            crate::debug_log(true, &format!("BANS: couldn't remove {ip} from {}: {e}", path.display()));
        }
    }

    /// Check if an IP is currently banned
    pub fn is_banned(&self, ip: &str) -> bool {
        self.banned.read().unwrap().contains(ip)
    }

    /// Record a violation for an IP. Bans after 2 violations. Returns true if banned.
    pub fn record_violation(&self, ip: &str, reason: &str) -> bool {
        self.record_with_threshold(ip, reason, 2)
    }

    /// Record a failed WebSocket password-auth attempt. Bans after 5 attempts instead
    /// of 2 (D6, docs/design/SECURITY-ROADMAP.md) — password auth is the one strike on this path
    /// that actually protects something, so it earns room for a typo, and unlike probe
    /// strikes it applies to allow-listed IPs too (no allow-list exemption; a listed
    /// device brute-forcing the password is still a threat). Localhost stays exempt,
    /// same as `record_violation`. Returns true if the attempt caused (or the IP
    /// already was) a ban.
    pub fn record_auth_failure(&self, ip: &str, reason: &str) -> bool {
        self.record_with_threshold(ip, reason, 5)
    }

    /// Shared bookkeeping for `record_violation`/`record_auth_failure`: never ban
    /// localhost, track a per-IP counter, ban once it reaches `threshold`.
    fn record_with_threshold(&self, ip: &str, reason: &str, threshold: u32) -> bool {
        // Never ban localhost
        if ip == "127.0.0.1" || ip == "::1" || ip == "localhost" {
            return false;
        }
        // Already banned — no need to track further
        if self.banned.read().unwrap().contains(ip) {
            return true;
        }

        let count = {
            let mut violations = self.violations.write().unwrap();
            let entry = violations.entry(ip.to_string()).or_insert(0);
            *entry += 1;
            *entry
        };

        if count >= threshold {
            self.violations.write().unwrap().remove(ip);
            // The reason can be a path a scanner asked for, and `/ban` shows it.
            self.ban_reasons.write().unwrap().insert(ip.to_string(), one_plain_line(reason, BAN_REASON_MAX));
            // Only the strike that actually made the ban logs and keeps it: two at once
            // would both reach the threshold.
            if self.banned.write().unwrap().insert(ip.to_string()) {
                log_ban(ip, "BANNED", reason);
                self.keep_ban(ip, reason);
            }
            true
        } else {
            false
        }
    }

    /// Clear violation history for an IP (called on successful auth)
    pub fn clear_violations(&self, ip: &str) {
        self.violations.write().unwrap().remove(ip);
    }

    /// Remove a ban for an IP, from `bans.dat` too. Returns true if a ban was removed.
    pub fn remove_ban(&self, ip: &str) -> bool {
        let removed = self.banned.write().unwrap().remove(ip);
        self.violations.write().unwrap().remove(ip);
        self.ban_reasons.write().unwrap().remove(ip);
        if removed {
            self.forget_ban(ip);
        }
        removed
    }

    /// Get all current bans with reasons. Returns Vec of (ip, ban_type, reason).
    pub fn get_ban_info(&self) -> Vec<(String, String, String)> {
        let reasons = self.ban_reasons.read().unwrap();
        self.banned.read().unwrap().iter().map(|ip| {
            let reason = reasons.get(ip).cloned().unwrap_or_default();
            (ip.clone(), "banned".to_string(), reason)
        }).collect()
    }
}

impl Default for BanList {
    fn default() -> Self {
        Self::new()
    }
}

/// The first lines of a new `bans.dat`.
const BANS_FILE_HEADER: &str = "# Clay's banned addresses. A ban lasts until /unban, or until its line is deleted\n\
     # here and Clay restarts. <address> <banned at, local time> <why>\n";

/// One `bans.dat` line: the address, when, and why (control characters replaced, cut to
/// `BAN_REASON_MAX` characters).
fn ban_line(ip: &str, reason: &str) -> String {
    let t = crate::util::local_time_now();
    let why = one_plain_line(reason, BAN_REASON_MAX);
    format!(
        "{ip} {:04}-{:02}-{:02} {:02}:{:02}:{:02} {why}\n",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

/// A `bans.dat` line's address (as the accept loop writes one) and reason, or `None` for a
/// comment, a blank line or one that doesn't start with an IP address. The date may be left
/// out of a line added by hand.
fn parse_ban_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (first, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let ip: std::net::IpAddr = first.parse().ok()?;
    let rest = rest.trim_start();
    // `YYYY-MM-DD HH:MM:SS ` written by `ban_line`.
    let b = rest.as_bytes();
    let dated = b.len() >= 19
        && b[4] == b'-' && b[7] == b'-' && b[10] == b' ' && b[13] == b':' && b[16] == b':'
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18].iter().all(|&i| b[i].is_ascii_digit());
    let reason = if dated { rest[19..].trim_start() } else { rest };
    Some((ip.to_string(), reason.to_string()))
}

// ============================================================================
// Connection Counter — per-IP connection limiter
// ============================================================================

/// Tracks active connections per IP with a per-IP limit.
/// Localhost connections (127.0.0.1, ::1) are never counted or limited.
#[derive(Clone, Default)]
pub struct ConnectionCounter {
    counts: Arc<std::sync::Mutex<HashMap<String, usize>>>,
}

impl ConnectionCounter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Try to acquire a connection slot for the given IP up to `limit`.
    /// Returns `None` if the limit is reached; otherwise returns a guard
    /// that releases the slot when dropped.
    pub fn try_acquire(&self, ip: &str, limit: usize) -> Option<ConnectionGuard> {
        if ip == "127.0.0.1" || ip == "::1" {
            return Some(ConnectionGuard { counter: None, ip: String::new() });
        }
        let mut counts = self.counts.lock().unwrap();
        let count = counts.entry(ip.to_string()).or_insert(0);
        if *count >= limit {
            return None;
        }
        *count += 1;
        Some(ConnectionGuard {
            counter: Some(self.counts.clone()),
            ip: ip.to_string(),
        })
    }
}

/// New connections one address may open within `CONN_RATE_WINDOW` before it is flooding
/// (`ConnRateLimiter`): a browser opening a page, its WebSocket and a few assets is well
/// under it; a connect loop is over it within a second.
pub const CONN_RATE_MAX: usize = 30;
pub const CONN_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateVerdict {
    Ok,
    /// Over `max` connections within the window: the connection is dropped and struck.
    Flooding,
}

/// A sliding window of accepted connections per address, for every server variant's
/// accept loop (clay, `-D`, `clay_multi`, `clay_web` share `start_https_server`).
/// Loopback is never counted: the local GUI and the SSH tunnel's end connect as they like.
#[derive(Clone, Default)]
pub struct ConnRateLimiter {
    hits: Arc<std::sync::Mutex<HashMap<String, std::collections::VecDeque<std::time::Instant>>>>,
    /// When the addresses that have gone quiet were last dropped from `hits`.
    swept: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    max: usize,
    window: std::time::Duration,
}

impl ConnRateLimiter {
    pub fn new(max: usize, window: std::time::Duration) -> Self {
        Self { hits: Default::default(), swept: Default::default(), max, window }
    }

    /// Count a new connection from `ip` now.
    pub fn note(&self, ip: &str) -> RateVerdict {
        self.note_at(ip, std::time::Instant::now())
    }

    /// `note` at a given instant (tests).
    pub fn note_at(&self, ip: &str, now: std::time::Instant) -> RateVerdict {
        if ip == "127.0.0.1" || ip == "::1" || ip == "::ffff:127.0.0.1" {
            return RateVerdict::Ok;
        }
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        // Once a window, forget every address with nothing left in it: the map otherwise
        // keeps one entry for each address that ever connected.
        {
            let mut swept = self.swept.lock().unwrap_or_else(|e| e.into_inner());
            if swept.is_none_or(|t| now.duration_since(t) >= self.window) {
                *swept = Some(now);
                hits.retain(|_, times| times.back().is_some_and(|t| now.duration_since(*t) < self.window));
            }
        }
        let times = hits.entry(ip.to_string()).or_default();
        while times.front().is_some_and(|t| now.duration_since(*t) >= self.window) {
            times.pop_front();
        }
        times.push_back(now);
        let verdict = if times.len() > self.max { RateVerdict::Flooding } else { RateVerdict::Ok };
        // An address that floods is about to be struck and dropped; forget its history so
        // the map doesn't grow with every scanner that comes by, and so a banned address
        // that comes back after a restart is judged afresh.
        if verdict == RateVerdict::Flooding {
            hits.remove(ip);
        }
        verdict
    }
}

/// RAII guard — releases a connection slot on drop.
pub struct ConnectionGuard {
    counter: Option<Arc<std::sync::Mutex<HashMap<String, usize>>>>,
    ip: String,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if let Some(counts) = &self.counter {
            let mut counts = counts.lock().unwrap();
            if let Some(n) = counts.get_mut(&self.ip) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    counts.remove(&self.ip);
                }
            }
        }
    }
}

/// The web server couldn't have its port.
///
/// `Display` is the long form: when another program holds the port, which one, where
/// `platform::port_owner` can tell (Windows lets a loopback bind succeed beside a program
/// listening on all interfaces). The line every interface prints is the short form,
/// [`start_warning`].
#[derive(Debug)]
pub(crate) struct BindError {
    what: &'static str,
    port: u16,
    err: std::io::Error,
}

impl BindError {
    /// Another program - a Clay already running, as a rule - has the port.
    pub(crate) fn in_use(&self) -> bool {
        self.err.kind() == std::io::ErrorKind::AddrInUse
    }
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let BindError { what, port, err } = self;
        if !self.in_use() {
            return write!(f, "Failed to bind {what} to port {port}: {err}");
        }
        match crate::platform::port_owner(*port) {
            Some(owner) => write!(f, "Failed to bind {what} to port {port}: it is in use by {owner}"),
            None => write!(f, "Failed to bind {what} to port {port}: it is in use by another program ({err})"),
        }
    }
}

impl std::error::Error for BindError {}

/// The one warning for a web server that couldn't start, in every interface (the
/// console's output, the GUIs' headless log, `-D`'s stderr): `Warning: Failed to start
/// HTTPS server [port in use]` when another program has the port - a second Clay, as a
/// rule (user wording, 2026-10-28) - and the bare error otherwise.
pub(crate) fn start_warning(what: &str, e: &(dyn std::error::Error + 'static)) -> String {
    let reason = match e.downcast_ref::<BindError>() {
        Some(b) if b.in_use() => "port in use".to_string(),
        Some(b) => b.err.to_string(),
        None => e.to_string(),
    };
    format!("Warning: Failed to start {what} server [{reason}]")
}

/// This process replaced a Clay (a hot reload, a crash restart) whose listener had `port`
/// and may still be letting go of it - the one case a bind is worth retrying. The
/// predecessor says so in `CLAY_RELOAD_WEB_PORT` (`platform::pass_web_port_to_successor`;
/// `*` when a crash had no App to ask); a predecessor that never had the port left nothing,
/// and its successor binds once - it used to wait the full 2.7 s on a port another program
/// holds (user report 2026-10-28). Read once and removed, so neither this process's
/// children nor its own successor see a stale value.
pub(crate) fn port_released_by_predecessor(port: u16) -> bool {
    match predecessor_web_port() {
        PredecessorPort::Any => true,
        PredecessorPort::Port(p) => p == port,
        PredecessorPort::None => false,
    }
}

/// What the predecessor said about its web port (`CLAY_RELOAD_WEB_PORT`, read once as
/// above): nothing, `*` (a crash with no App to ask), or the port its listener had - which
/// a successor keeps whether or not it is the configured one, so the clients attached to
/// it stay attached.
pub(crate) enum PredecessorPort {
    None,
    Any,
    Port(u16),
}

pub(crate) fn predecessor_web_port() -> PredecessorPort {
    let value = std::env::var(crate::platform::RELOAD_WEB_PORT_ENV).ok();
    std::env::remove_var(crate::platform::RELOAD_WEB_PORT_ENV);
    match value.as_deref() {
        Some("*") => PredecessorPort::Any,
        Some(v) => v.parse::<u16>().map(PredecessorPort::Port).unwrap_or(PredecessorPort::None),
        None => PredecessorPort::None,
    }
}

/// How far above the configured port a Clay looks for a free one.
pub(crate) const PORT_SEARCH_SPAN: u16 = 100;

/// Whether `port` can be bound here - on the loopback and on every interface both, as the
/// GUIs' start-up probe did before this: Windows lets a loopback bind succeed beside a
/// program listening on all interfaces.
pub(crate) fn port_is_free(port: u16) -> bool {
    ["127.0.0.1", "0.0.0.0"].iter().all(|host| std::net::TcpListener::bind((*host, port)).is_ok())
}

/// The port a Clay starts its web server on: `wanted` when it is free, else the first free
/// port above it within `PORT_SEARCH_SPAN` (`None` when there is none). A second Clay on
/// the same machine runs beside the first this way instead of refusing to start (user
/// request 2026-11-01); the caller says which port it ended up on.
pub(crate) fn free_web_port(wanted: u16) -> Option<u16> {
    (wanted..=wanted.saturating_add(PORT_SEARCH_SPAN)).find(|p| port_is_free(*p))
}

/// How long a retried bind keeps trying: `BIND_ATTEMPTS` tries, `BIND_RETRY_DELAY` apart.
const BIND_ATTEMPTS: u32 = 10;
const BIND_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

/// Bind the web server's listener. One attempt, answered at once - unless `retry`, when
/// it keeps trying while the port is merely in use (a reload or crash successor waiting
/// for the previous process, `restart_http_server` for its own old listener). Any other
/// error is final the first time. Before the switch every start sat through all
/// `BIND_ATTEMPTS`: a second Clay waited 2.7 s on a blank screen for its first draw.
async fn bind_listener(what: &'static str, port: u16, retry: bool) -> Result<tokio::net::TcpListener, BindError> {
    // Loopback-only for --local-server (the on-device server), all interfaces otherwise.
    let addr = format!("{}:{}", http_bind_host(), port);
    let attempts = if retry { BIND_ATTEMPTS } else { 1 };
    for attempt in 1..=attempts {
        match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => {
                crate::platform::not_inherited(&l);
                return Ok(l);
            }
            Err(err) if attempt < attempts && err.kind() == std::io::ErrorKind::AddrInUse => {
                tokio::time::sleep(BIND_RETRY_DELAY).await;
            }
            Err(err) => return Err(BindError { what, port, err }),
        }
    }
    unreachable!("the last attempt returns")
}

/// Host to bind the HTTP+WS listener to. Loopback-only when running as `--local-server`
/// (`LOCAL_SERVER_LOOPBACK_ONLY`) unless the Android app allowed other devices
/// (`LOCAL_SERVER_LAN`), otherwise all interfaces as before.
fn http_bind_host() -> &'static str {
    use std::sync::atomic::Ordering;
    if crate::LOCAL_SERVER_LOOPBACK_ONLY.load(Ordering::SeqCst) && !crate::LOCAL_SERVER_LAN.load(Ordering::SeqCst) {
        "127.0.0.1"
    } else {
        "0.0.0.0"
    }
}

// ============================================================================
// local-server loopback bind unit test
// ============================================================================

#[cfg(test)]
mod local_server_bind_tests {
    use super::*;
    use std::sync::atomic::Ordering;

    /// `--local-server` must bind the HTTP+WS listener to loopback only, never the LAN.
    #[test]
    fn local_server_mode_binds_loopback_only() {
        let prev = crate::LOCAL_SERVER_LOOPBACK_ONLY.load(Ordering::SeqCst);

        crate::LOCAL_SERVER_LOOPBACK_ONLY.store(true, Ordering::SeqCst);
        assert_eq!(http_bind_host(), "127.0.0.1");

        crate::LOCAL_SERVER_LOOPBACK_ONLY.store(false, Ordering::SeqCst);
        assert_eq!(http_bind_host(), "0.0.0.0");

        // The Android app's "Allow Other Devices" (`CLAY_LOCAL_SERVER_LAN=1`) opens the
        // local server to the network. Checked in this test rather than a second one, which
        // could flip LOCAL_SERVER_LAN between this test's set and its assert.
        crate::LOCAL_SERVER_LOOPBACK_ONLY.store(true, Ordering::SeqCst);
        crate::LOCAL_SERVER_LAN.store(true, Ordering::SeqCst);
        assert_eq!(http_bind_host(), "0.0.0.0");
        crate::LOCAL_SERVER_LAN.store(false, Ordering::SeqCst);
        assert_eq!(http_bind_host(), "127.0.0.1");

        crate::LOCAL_SERVER_LOOPBACK_ONLY.store(prev, Ordering::SeqCst);
    }
}

// ============================================================================
// decide_route unit tests (D2 stealth routing matrix)
// ============================================================================

#[cfg(test)]
mod web_asset_tests {
    use super::{WEB_APP_JS, WEB_STYLE_CSS};

    /// Every tab of Settings has a "?" text in app.js's popupHelpTexts (the Font tab's
    /// was missing, so its "?" did nothing: B27), and the Web tab's no longer describes
    /// the settings D8 removed.
    #[test]
    fn settings_help_texts_exist_and_are_current() {
        let js = WEB_APP_JS;
        let start = js.find("const popupHelpTexts = {").expect("popupHelpTexts");
        let body = &js[start..start + js[start..].find("\n    };").expect("its end")];
        for key in ["setup", "web", "font", "clay-server"] {
            assert!(body.contains(&format!("\n        {key}: [")) || body.contains(&format!("'{key}': [")), "no help text for {key}");
        }
        let web = &body[body.find("\n        web: [").unwrap()..];
        let web = &web[..web.find("\n        ],").unwrap()];
        for gone in ["Protocol:", "HTTP Enabled", "HTTP Port"] {
            assert!(!web.contains(gone), "the Web help still describes {gone}");
        }
    }

    /// A comment in style.css ends only where it means to (B15). "--theme-*/derived" once
    /// closed one early, and the browser threw away the whole `.stats-panel` rule after it.
    #[test]
    fn style_css_comments_end_where_they_mean_to() {
        for (n, line) in WEB_STYLE_CSS.lines().enumerate() {
            let mut rest = line;
            while let Some(at) = rest.find("*/") {
                let after = &rest[at + 2..];
                assert!(after.is_empty() || after.starts_with(char::is_whitespace),
                    "style.css line {}: `*/` followed by {:?} - a comment closing early? {line}", n + 1, after.chars().next());
                rest = after;
            }
        }
    }
}

#[cfg(test)]
mod decide_route_tests {
    use super::*;

    const P: &str = "clay";

    /// Non-localhost, stealth mode, open mode (not in allow list), not knocked —
    /// the common "random internet scanner" case.
    fn stealth_open(method: &str, path: &str) -> RouteDecision {
        decide_route(method, path, P, false, false, false)
    }

    #[test]
    fn prefix_serve() {
        // /clay/style.css -> Serve("/style.css"); the caller re-feeds this into the
        // existing static-asset match.
        assert_eq!(stealth_open("GET", "/clay/style.css"), RouteDecision::Serve("/style.css".to_string()));
        assert_eq!(stealth_open("GET", "/clay/app.js"), RouteDecision::Serve("/app.js".to_string()));
        assert_eq!(stealth_open("GET", "/clay/"), RouteDecision::Serve("/".to_string()));
        assert_eq!(stealth_open("GET", "/clay/index.html"), RouteDecision::Serve("/index.html".to_string()));
        assert_eq!(stealth_open("GET", "/clay/theme-editor"), RouteDecision::Serve("/theme-editor".to_string()));
        assert_eq!(
            stealth_open("GET", "/clay/fonts/nunito-latin-400.woff2"),
            RouteDecision::Serve("/fonts/nunito-latin-400.woff2".to_string())
        );
    }

    #[test]
    fn clay_redirects_to_clay_slash() {
        assert_eq!(stealth_open("GET", "/clay"), RouteDecision::Redirect("/clay/".to_string()));
    }

    #[test]
    fn prefix_lookalike_does_not_match() {
        // "/clayfoo" must NOT be treated as under the "/clay" prefix.
        match stealth_open("GET", "/clayfoo") {
            RouteDecision::SilentDrop { .. } => {}
            other => panic!("expected SilentDrop, got {:?}", other),
        }
    }

    #[test]
    fn root_drop_with_violation() {
        match stealth_open("GET", "/") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_some()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
    }

    #[test]
    fn random_probe_drop_with_violation() {
        match stealth_open("GET", "/admin.php") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_some()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
        match stealth_open("GET", "/robots.txt") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_some()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
        match stealth_open("GET", "/.well-known/foo") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_some()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
    }

    #[test]
    fn favicon_drop_no_violation() {
        match stealth_open("GET", "/favicon.ico") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_none()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
        match stealth_open("GET", "/apple-touch-icon.png") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_none()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
        match stealth_open("GET", "/apple-touch-icon-precomposed.png") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_none()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
        // Under the prefix, favicon.ico is a known asset and serves normally.
        assert_eq!(stealth_open("GET", "/clay/favicon.ico"), RouteDecision::Serve("/favicon.ico".to_string()));
    }

    #[test]
    fn localhost_dual_roots() {
        // Legacy root works...
        assert_eq!(decide_route("GET", "/", P, true, false, false), RouteDecision::Serve("/".to_string()));
        assert_eq!(decide_route("GET", "/style.css", P, true, false, false), RouteDecision::Serve("/style.css".to_string()));
        // ...AND the prefixed root works, unconditionally, no allow-list/knock needed.
        assert_eq!(decide_route("GET", "/clay/", P, true, false, false), RouteDecision::Serve("/".to_string()));
        assert_eq!(decide_route("GET", "/clay/style.css", P, true, false, false), RouteDecision::Serve("/style.css".to_string()));
        assert_eq!(decide_route("GET", "/clay", P, true, false, false), RouteDecision::Redirect("/clay/".to_string()));
        // Unknown path at localhost -> legacy 404, not a silent drop.
        assert_eq!(decide_route("GET", "/nope", P, true, false, false), RouteDecision::NotFoundLegacy);
    }

    #[test]
    fn legacy_mode_unaffected() {
        // web_path == "" restores exactly the pre-stealth behavior, for both localhost
        // and remote clients.
        assert_eq!(decide_route("GET", "/", "", false, false, false), RouteDecision::Serve("/".to_string()));
        assert_eq!(decide_route("GET", "/style.css", "", false, false, false), RouteDecision::Serve("/style.css".to_string()));
        assert_eq!(decide_route("GET", "/admin.php", "", false, false, false), RouteDecision::NotFoundLegacy);
        assert_eq!(decide_route("GET", "/", "", true, false, false), RouteDecision::Serve("/".to_string()));
    }

    #[test]
    fn non_get_drop_in_stealth_non_localhost() {
        match stealth_open("POST", "/clay/") {
            RouteDecision::SilentDrop { violation } => assert!(violation.is_some()),
            other => panic!("expected SilentDrop, got {:?}", other),
        }
    }

    #[test]
    fn non_get_legacy_405() {
        assert_eq!(decide_route("POST", "/", "", false, false, false), RouteDecision::MethodNotAllowedLegacy);
        assert_eq!(decide_route("POST", "/", P, true, false, false), RouteDecision::MethodNotAllowedLegacy);
    }

    #[test]
    fn allow_listed_grace_redirect() {
        // An IP actually in the allow list gets bounced from "/" to "/clay/"...
        assert_eq!(decide_route("GET", "/", P, false, true, false), RouteDecision::Redirect("/clay/".to_string()));
        assert_eq!(decide_route("GET", "/index.html", P, false, true, false), RouteDecision::Redirect("/clay/".to_string()));
        // ...but an open-mode (not allow-listed) client hitting "/" is silently dropped.
        assert_eq!(
            stealth_open("GET", "/"),
            RouteDecision::SilentDrop { violation: Some("stealth-probe:/".to_string()) }
        );
    }

    #[test]
    fn knocked_short_circuits_static_requests() {
        // D4: a knocked connection reaching decide_route (i.e. a non-WS-upgrade,
        // static request) is always silently dropped with NO violation, regardless of
        // path, method, or localhost/allow-list status — route_connection logs
        // KNOCK-HTTP-DENIED instead of the usual HTTP-DROP for this case.
        assert_eq!(
            decide_route("GET", "/clay/", P, false, false, true),
            RouteDecision::SilentDrop { violation: None }
        );
        assert_eq!(
            decide_route("GET", "/", "", false, false, true),
            RouteDecision::SilentDrop { violation: None }
        );
        assert_eq!(
            decide_route("GET", "/anything", P, true, true, true),
            RouteDecision::SilentDrop { violation: None }
        );
        assert_eq!(
            decide_route("POST", "/admin.php", P, false, false, true),
            RouteDecision::SilentDrop { violation: None }
        );
    }

    #[test]
    fn strip_web_path_prefix_boundary() {
        assert_eq!(strip_web_path_prefix("/clay", "clay"), Some(String::new()));
        assert_eq!(strip_web_path_prefix("/clay/", "clay"), Some("/".to_string()));
        assert_eq!(strip_web_path_prefix("/clay/app.js", "clay"), Some("/app.js".to_string()));
        assert_eq!(strip_web_path_prefix("/clayfoo", "clay"), None);
        assert_eq!(strip_web_path_prefix("/clay", ""), None);
        assert_eq!(strip_web_path_prefix("/other", "clay"), None);
    }
}

// ============================================================================
// gate_connection decision tests (D3 accept-time IP gate)
// ============================================================================

#[cfg(test)]
mod gate_tests {
    use super::*;

    #[test]
    fn localhost_always_proceeds_regardless_of_list() {
        // Localhost bypasses the gate whether the list is empty, non-empty-and-matched,
        // or non-empty-and-unmatched — `matched` is irrelevant on this branch.
        assert_eq!(decide_gate(true, true, false), GateDecision::Proceed { in_allow_list: false });
        assert_eq!(decide_gate(true, false, false), GateDecision::Proceed { in_allow_list: false });
        assert_eq!(decide_gate(true, false, true), GateDecision::Proceed { in_allow_list: false });
    }

    #[test]
    fn empty_allow_list_is_open_mode_not_in_list() {
        // Empty list => proceed (today's open-mode behavior), but in_allow_list stays
        // false — an empty list is not "membership", it's "no gate configured".
        assert_eq!(decide_gate(false, true, false), GateDecision::Proceed { in_allow_list: false });
    }

    #[test]
    fn matched_non_localhost_proceeds_in_allow_list() {
        assert_eq!(decide_gate(false, false, true), GateDecision::Proceed { in_allow_list: true });
    }

    #[test]
    fn unmatched_non_localhost_drops() {
        assert_eq!(decide_gate(false, false, false), GateDecision::Drop);
    }

    #[test]
    fn gate_ip_matches_exact_ip() {
        let list = vec!["203.0.113.5".to_string()];
        assert!(gate_ip_matches("203.0.113.5", None, &list, None));
        assert!(!gate_ip_matches("203.0.113.6", None, &list, None));
    }

    #[test]
    fn gate_ip_matches_ip_wildcard() {
        let list = vec!["192.168.1.*".to_string()];
        assert!(gate_ip_matches("192.168.1.50", None, &list, None));
        assert!(!gate_ip_matches("192.168.2.50", None, &list, None));
    }

    #[test]
    fn gate_ip_matches_whitelisted_host_overrides_list() {
        // A runtime-whitelisted IP matches even though it's absent from the static list.
        let list = vec!["203.0.113.5".to_string()];
        assert!(gate_ip_matches("198.51.100.9", Some("198.51.100.9"), &list, None));
        // Whitelisting a different IP doesn't leak to this one.
        assert!(!gate_ip_matches("198.51.100.9", Some("198.51.100.10"), &list, None));
    }

    #[test]
    fn gate_ip_matches_hostname_pattern_needs_resolved_hostname() {
        let list = vec!["*.example.com".to_string()];
        assert!(gate_ip_matches("203.0.113.5", None, &list, Some("host.example.com")));
        assert!(!gate_ip_matches("203.0.113.5", None, &list, None));
        assert!(!gate_ip_matches("203.0.113.5", None, &list, Some("host.other.com")));
    }

    #[test]
    fn gate_ip_matches_non_listed_ip_fails() {
        let list = vec!["203.0.113.5".to_string(), "192.168.1.*".to_string()];
        assert!(!gate_ip_matches("8.8.8.8", None, &list, None));
    }

    /// End-to-end sanity: compose `decide_gate` with `gate_ip_matches` the same way
    /// `gate_connection` does, for the "IP listed" and "IP not listed" cases.
    #[test]
    fn full_decision_ip_listed_vs_not_listed() {
        let list = vec!["203.0.113.5".to_string()];
        let matched = gate_ip_matches("203.0.113.5", None, &list, None);
        assert_eq!(decide_gate(false, list.is_empty(), matched), GateDecision::Proceed { in_allow_list: true });

        let matched = gate_ip_matches("8.8.8.8", None, &list, None);
        assert_eq!(decide_gate(false, list.is_empty(), matched), GateDecision::Drop);
    }
}

// ============================================================================
// D6 tests (docs/design/SECURITY-ROADMAP.md): allow-listed IPs are never banned for probes.
// Covers SecurityGate::strike/is_ban_exempt, BanList::record_auth_failure, and the
// redirect_http_to_https/decide_route parity regression for the reported bug.
// ============================================================================

#[cfg(test)]
mod ban_exempt_tests {
    use super::*;

    fn gate_with(allow_list: Vec<String>, whitelisted: Option<&str>) -> SecurityGate {
        SecurityGate {
            allow_list: Arc::new(std::sync::RwLock::new(allow_list)),
            whitelisted_host: Arc::new(std::sync::RwLock::new(whitelisted.map(|s| s.to_string()))),
            auth_key: KeySource::Single(Arc::new(std::sync::RwLock::new(None))),
            web_path: "clay".to_string(),
            ban_list: BanList::new(),
        }
    }

    #[test]
    fn decide_ban_exempt_localhost_always_exempt() {
        assert!(decide_ban_exempt("127.0.0.1", None, &[], None));
        assert!(decide_ban_exempt("::1", None, &["*".to_string()], None));
    }

    #[test]
    fn decide_ban_exempt_exact_ip_match() {
        let list = vec!["203.0.113.5".to_string()];
        assert!(decide_ban_exempt("203.0.113.5", None, &list, None));
        assert!(!decide_ban_exempt("203.0.113.6", None, &list, None));
    }

    #[test]
    fn decide_ban_exempt_ip_wildcard_match() {
        let list = vec!["192.168.2.*".to_string()];
        assert!(decide_ban_exempt("192.168.2.6", None, &list, None));
        assert!(!decide_ban_exempt("192.168.3.6", None, &list, None));
    }

    #[test]
    fn decide_ban_exempt_hostname_pattern_match() {
        let list = vec!["*.rd.shawcable.net".to_string()];
        assert!(decide_ban_exempt("96.43.12.34", None, &list, Some("abc.rd.shawcable.net")));
        // No resolved hostname available => hostname patterns can't match.
        assert!(!decide_ban_exempt("96.43.12.34", None, &list, None));
        assert!(!decide_ban_exempt("96.43.12.34", None, &list, Some("other.net")));
    }

    /// D6's deliberate carve-out: a bare "*" allow-list entry means "let everyone
    /// reach the UI", not "nobody on the internet can ever be banned" — it must NOT
    /// confer exemption on its own.
    #[test]
    fn decide_ban_exempt_bare_wildcard_not_exempt() {
        let list = vec!["*".to_string()];
        assert!(!decide_ban_exempt("8.8.8.8", None, &list, None));
        assert!(!decide_ban_exempt("1.1.1.1", None, &list, Some("anything")));
    }

    #[test]
    fn decide_ban_exempt_non_matching_ip_not_exempt() {
        let list = vec!["203.0.113.5".to_string(), "192.168.2.*".to_string()];
        assert!(!decide_ban_exempt("8.8.8.8", None, &list, None));
    }

    #[test]
    fn decide_ban_exempt_whitelisted_host_is_exempt() {
        assert!(decide_ban_exempt("198.51.100.9", Some("198.51.100.9"), &[], None));
        assert!(!decide_ban_exempt("198.51.100.9", Some("198.51.100.10"), &[], None));
    }

    /// A mix: bare "*" present alongside a specific entry — the specific entry still
    /// confers exemption for IPs it covers; it's only the bare "*" that never does.
    #[test]
    fn decide_ban_exempt_specific_entry_alongside_bare_wildcard() {
        let list = vec!["*".to_string(), "192.168.2.*".to_string()];
        assert!(decide_ban_exempt("192.168.2.6", None, &list, None));
        assert!(!decide_ban_exempt("8.8.8.8", None, &list, None));
    }

    #[tokio::test]
    async fn strike_never_bans_an_exempt_ip() {
        let gate = gate_with(vec!["192.168.2.*".to_string()], None);
        // Old threshold was 2 — hammer it well past that; an exempt IP must never ban.
        for _ in 0..10 {
            let banned = gate.strike("192.168.2.6", "stealth-probe:/admin.php").await;
            assert!(!banned, "an allow-listed IP must never be banned by strike()");
        }
        assert!(!gate.ban_list.is_banned("192.168.2.6"));
    }

    #[tokio::test]
    async fn strike_still_bans_a_non_exempt_ip() {
        let gate = gate_with(vec!["192.168.2.*".to_string()], None);
        assert!(!gate.strike("8.8.8.8", "stealth-probe:/admin.php").await);
        assert!(gate.strike("8.8.8.8", "stealth-probe:/admin.php").await);
        assert!(gate.ban_list.is_banned("8.8.8.8"));
    }

    /// D6, decision 2: `record_auth_failure` bans at 5, not 2, and applies to
    /// allow-listed IPs too (no allow-list exemption — this is the one strike that
    /// actually protects the password).
    #[test]
    fn record_auth_failure_bans_on_fifth_not_second() {
        let ban_list = BanList::new();
        for _ in 0..4 {
            assert!(!ban_list.record_auth_failure("192.168.2.6", "WebSocket: failed auth"));
        }
        assert!(!ban_list.is_banned("192.168.2.6"));
        assert!(ban_list.record_auth_failure("192.168.2.6", "WebSocket: failed auth"));
        assert!(ban_list.is_banned("192.168.2.6"));
    }

    #[test]
    fn record_auth_failure_exempts_localhost_only() {
        let ban_list = BanList::new();
        for _ in 0..10 {
            assert!(!ban_list.record_auth_failure("127.0.0.1", "WebSocket: failed auth"));
        }
        assert!(!ban_list.is_banned("127.0.0.1"));
    }

    #[test]
    fn record_violation_threshold_unchanged_at_two() {
        let ban_list = BanList::new();
        assert!(!ban_list.record_violation("8.8.8.8", "stealth-probe:/x"));
        assert!(ban_list.record_violation("8.8.8.8", "stealth-probe:/x"));
    }
}

// ============================================================================
// Kept bans (bans.dat): user request 2026-12-09, bans survive reloads, restarts and quits
// and never expire. Each test uses its own file under the per-process test home.
// ============================================================================

#[cfg(test)]
mod kept_ban_tests {
    use super::*;

    fn fresh(name: &str) -> std::path::PathBuf {
        let dir = crate::test_home_dir().join("kept-bans");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_ban_outlives_the_list_that_made_it() {
        let path = fresh("outlives.dat");
        let list = BanList::kept(path.clone());
        assert!(!list.record_violation("203.0.113.5", "/wp-login.php"));
        assert!(list.record_violation("203.0.113.5", "/.env"));
        for _ in 0..5 {
            list.record_auth_failure("198.51.100.7", "password");
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Clay's banned addresses"), "{text}");
        assert_eq!(text.lines().filter(|l| !l.starts_with('#')).count(), 2, "{text}");
        // A restart: a new list from the same file.
        let again = BanList::kept(path.clone());
        assert!(again.is_banned("203.0.113.5"));
        assert!(again.is_banned("198.51.100.7"));
        let info = again.get_ban_info();
        assert!(info.iter().any(|(ip, kind, why)| ip == "203.0.113.5" && kind == "banned" && why == "/.env"), "{info:?}");
        // Strikes are not kept.
        assert!(!again.record_violation("192.0.2.1", "x"));
        assert!(!BanList::kept(path.clone()).is_banned("192.0.2.1"));
    }

    #[test]
    fn unban_drops_its_lines_and_leaves_the_rest() {
        let path = fresh("unban.dat");
        std::fs::write(&path, "# mine\n203.0.113.5 2026-12-09 14:02:11 /a\n198.51.100.7 hand added\n203.0.113.5 2026-12-09 14:03:00 again\nnot an address\n").unwrap();
        let list = BanList::kept(path.clone());
        assert!(list.is_banned("203.0.113.5") && list.is_banned("198.51.100.7"));
        assert!(list.remove_ban("203.0.113.5"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# mine\n198.51.100.7 hand added\nnot an address\n");
        assert!(!BanList::kept(path.clone()).is_banned("203.0.113.5"));
        // Nothing to remove: the file is left alone.
        assert!(!list.remove_ban("192.0.2.1"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# mine\n198.51.100.7 hand added\nnot an address\n");
    }

    #[test]
    fn another_writers_ban_and_a_hand_removal_are_respected() {
        let path = fresh("shared.dat");
        let one = BanList::kept(path.clone());
        let two = BanList::kept(path.clone());
        one.record_violation("203.0.113.5", "a");
        one.record_violation("203.0.113.5", "a");
        two.record_violation("198.51.100.7", "b");
        two.record_violation("198.51.100.7", "b");
        // Each appended its own; a restart sees both.
        let both = BanList::kept(path.clone());
        assert!(both.is_banned("203.0.113.5") && both.is_banned("198.51.100.7"));
        // A line removed by hand stays gone when the other list unbans something.
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.lines().filter(|l| !l.starts_with("203.0.113.5")).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        two.remove_ban("198.51.100.7");
        let after = BanList::kept(path.clone());
        assert!(!after.is_banned("203.0.113.5") && !after.is_banned("198.51.100.7"));
    }

    #[test]
    fn localhost_is_never_kept_and_a_reason_is_tamed() {
        let path = fresh("tame.dat");
        let list = BanList::kept(path.clone());
        for _ in 0..10 {
            list.record_violation("127.0.0.1", "x");
            list.record_auth_failure("::1", "x");
        }
        assert!(!path.exists(), "nothing was banned, so nothing was written");
        let long = format!("/a\r\nb\x1b[2J{}", "z".repeat(500));
        list.record_violation("2001:db8::1", &long);
        list.record_violation("2001:db8::1", &long);
        let text = std::fs::read_to_string(&path).unwrap();
        let line = text.lines().find(|l| l.starts_with("2001:db8::1 ")).unwrap();
        assert!(!line.chars().any(char::is_control), "{line:?}");
        let (_, why) = parse_ban_line(line).unwrap();
        assert_eq!(why.chars().count(), BAN_REASON_MAX);
        assert!(why.starts_with("/a??b?[2J"), "{why}");
        assert!(BanList::kept(path).is_banned("2001:db8::1"));
    }

    #[test]
    fn a_memory_only_list_writes_nothing() {
        let list = BanList::new();
        list.record_violation("203.0.113.9", "x");
        list.record_violation("203.0.113.9", "x");
        assert!(list.is_banned("203.0.113.9"));
        assert!(list.remove_ban("203.0.113.9"));
        assert!(list.store.is_none());
    }

    #[test]
    fn ban_lines_parse_as_written() {
        let line = ban_line("203.0.113.5", "/wp-login.php");
        assert_eq!(parse_ban_line(&line), Some(("203.0.113.5".to_string(), "/wp-login.php".to_string())));
        assert_eq!(parse_ban_line("203.0.113.5"), Some(("203.0.113.5".to_string(), String::new())));
        assert_eq!(parse_ban_line("  # 203.0.113.5"), None);
        assert_eq!(parse_ban_line(""), None);
        assert_eq!(parse_ban_line("example.com 2026-12-09 14:02:11 x"), None);
    }
}

// ============================================================================
// redirect_http_to_https / decide_route parity regression tests — the reported bug:
// an allow-listed IP hitting `http://host:9000/` (instead of `https://`) was struck and
// banned because redirect_http_to_https re-derived reachability with its own
// `path_allowed` check that never saw `in_allow_list`. The fix makes it call
// `decide_route` directly, so these tests drive the real function over an in-memory
// duplex stream rather than re-deriving the expectation by hand.
// ============================================================================

#[cfg(test)]
mod redirect_parity_tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    fn test_gate(allow_list: Vec<String>) -> SecurityGate {
        SecurityGate {
            allow_list: Arc::new(std::sync::RwLock::new(allow_list)),
            whitelisted_host: Arc::new(std::sync::RwLock::new(None)),
            auth_key: KeySource::Single(Arc::new(std::sync::RwLock::new(None))),
            web_path: "clay".to_string(),
            ban_list: BanList::new(),
        }
    }

    /// Drive `redirect_http_to_https` over an in-memory duplex stream and return
    /// whatever bytes it wrote back before returning (empty = silently dropped).
    async fn run_redirect(
        gate: &SecurityGate,
        request_path: &str,
        is_localhost: bool,
        in_allow_list: bool,
        knocked: bool,
    ) -> Vec<u8> {
        let (mut client, server) = tokio::io::duplex(8192);
        let request = format!("GET {} HTTP/1.1\r\nHost: host.example\r\n\r\n", request_path);
        client.write_all(request.as_bytes()).await.unwrap();
        redirect_http_to_https(server, 9000, is_localhost, in_allow_list, knocked, gate, "192.168.2.6").await;
        let mut buf = vec![0u8; 8192];
        match tokio::time::timeout(std::time::Duration::from_millis(300), client.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => buf[..n].to_vec(),
            _ => Vec::new(),
        }
    }

    /// Like `run_redirect` but lets the caller supply an arbitrary `Host` header value
    /// (for the C3 Host-sanitization regression test below).
    async fn run_redirect_with_host(
        gate: &SecurityGate,
        request_path: &str,
        host_header: &str,
        is_localhost: bool,
        in_allow_list: bool,
        knocked: bool,
    ) -> Vec<u8> {
        let (mut client, server) = tokio::io::duplex(8192);
        let request = format!("GET {} HTTP/1.1\r\nHost: {}\r\n\r\n", request_path, host_header);
        client.write_all(request.as_bytes()).await.unwrap();
        redirect_http_to_https(server, 9000, is_localhost, in_allow_list, knocked, gate, "192.168.2.6").await;
        let mut buf = vec![0u8; 8192];
        match tokio::time::timeout(std::time::Duration::from_millis(300), client.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => buf[..n].to_vec(),
            _ => Vec::new(),
        }
    }

    /// C3 (security remediation): a malicious `Host` header must not survive into the
    /// `Location` header or the HTML body of the plain-HTTP-to-HTTPS redirect. Before
    /// the fix, `Host: "><script>alert(1)</script>` was reflected verbatim into both,
    /// giving reflected XSS (via the HTML body) and a corrupted `Location` value.
    #[tokio::test]
    async fn redirect_sanitizes_malicious_host_header() {
        let gate = test_gate(vec!["192.168.2.*".to_string()]);
        let malicious_host = "\"><script>alert(1)</script>";
        let response = run_redirect_with_host(&gate, "/", malicious_host, false, true, false).await;
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 301"), "expected 301, got: {text:?}");
        // The raw payload must not appear anywhere in the response — neither the
        // Location header (host chars filtered to alphanumeric/./-/:) nor the HTML
        // body (also HTML-escaped as defense in depth).
        assert!(
            !text.contains("<script>"),
            "malicious host leaked an executable <script> tag into the response: {text:?}"
        );
        assert!(
            !text.contains("\"><script>"),
            "malicious host broke out of the href attribute: {text:?}"
        );
        // Location header's host component must only contain the sanitized
        // (alphanumeric/./-/:) characters — the raw `"><script>...` payload must be gone.
        let location_line = text.lines().find(|l| l.starts_with("Location:")).unwrap();
        let url = location_line.trim_start_matches("Location:").trim();
        let host_part = url.trim_start_matches("https://").split('/').next().unwrap();
        assert!(
            host_part.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':'),
            "Location header host component contains unsanitized characters: {host_part:?}"
        );
    }

    /// THE REPORTED BUG, reproduced directly: an allow-listed IP hitting the bare "/"
    /// over plain HTTP (web_secure=true, http/https typo) must get a 301 towards
    /// `/{web_path}/` — the same grace `decide_route` gives the `https://` request —
    /// not a silent drop. Before the fix this path was silently dropped AND struck.
    #[tokio::test]
    async fn allow_listed_root_gets_grace_redirect_not_a_drop() {
        let gate = test_gate(vec!["192.168.2.*".to_string()]);
        let response = run_redirect(&gate, "/", false, true, false).await;
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 301"), "expected 301, got: {text:?}");
        assert!(
            text.contains("Location: https://host.example:9000/clay/"),
            "expected grace redirect straight to /clay/, got: {text:?}"
        );
    }

    /// Two consecutive http/https typos from the same allow-listed IP — the exact
    /// scenario from the bug report — must never produce a ban.
    #[tokio::test]
    async fn allow_listed_root_probed_twice_never_bans() {
        let gate = test_gate(vec!["192.168.2.*".to_string()]);
        for _ in 0..5 {
            let response = run_redirect(&gate, "/", false, true, false).await;
            assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 301"));
        }
        assert!(!gate.ban_list.is_banned("192.168.2.6"));
    }

    /// Open-mode (not allow-listed) root probe must still be silently dropped — the
    /// grace redirect is specifically for genuine allow-list membership.
    #[tokio::test]
    async fn open_mode_root_still_silently_drops() {
        let gate = test_gate(vec![]);
        let response = run_redirect(&gate, "/", false, false, false).await;
        assert!(response.is_empty(), "expected silent drop, got: {:?}", String::from_utf8_lossy(&response));
    }

    /// Parity sweep: for every (path, in_allow_list) pair, whether
    /// redirect_http_to_https responds at all must match whether decide_route's
    /// verdict is reachable (Serve/Redirect/legacy) vs SilentDrop. This is the general
    /// regression guard — the bug was exactly these two functions disagreeing.
    #[tokio::test]
    async fn response_reachability_matches_decide_route_for_matrix() {
        let cases: &[(&str, bool)] = &[
            ("/", false),
            ("/", true),
            ("/index.html", true),
            ("/clay/", false),
            ("/clay/style.css", false),
            ("/clay/nonexistent", false),
            ("/admin.php", false),
            ("/admin.php", true),
            ("/favicon.ico", false),
        ];
        for &(path, in_allow_list) in cases {
            let gate = test_gate(if in_allow_list { vec!["192.168.2.*".to_string()] } else { vec![] });
            let decision = decide_route("GET", path, "clay", false, in_allow_list, false);
            let expect_response = !matches!(decision, RouteDecision::SilentDrop { .. });
            let response = run_redirect(&gate, path, false, in_allow_list, false).await;
            assert_eq!(
                !response.is_empty(), expect_response,
                "path={path:?} in_allow_list={in_allow_list}: decide_route={decision:?} but redirect_http_to_https {}",
                if response.is_empty() { "dropped" } else { "responded" }
            );
        }
    }
}

// ============================================================================
// CLAY-KNOCK v1 tests (D4 in docs/design/SECURITY-ROADMAP.md)
// ============================================================================

#[cfg(test)]
mod knock_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Hard-coded vector: raw SHA256("testkey" || [0x01;32]), computed independently
    /// via `python3 -c "import hashlib; print(hashlib.sha256(b'testkey'+bytes([1]*32)).hexdigest())"`
    /// during development.
    const TESTKEY_CHALLENGE_ALL_ONES_DIGEST: [u8; 32] = [
        0x61, 0xb6, 0x78, 0xd6, 0xc0, 0xed, 0x2d, 0xb5, 0x9e, 0xdb, 0x7e, 0x2d, 0xf9, 0xe8, 0x1d, 0xe3,
        0x04, 0x41, 0xd8, 0x88, 0xff, 0x11, 0x2a, 0xa2, 0x49, 0xfd, 0x1b, 0xfe, 0x01, 0x81, 0x1c, 0x3a,
    ];

    #[test]
    fn parse_knock_hello_accepts_valid() {
        assert!(parse_knock_hello(&[0xC7, 0x4C, 0x41, 0x59, 0x01, 0x00]));
    }

    #[test]
    fn parse_knock_hello_rejects_wrong_magic() {
        assert!(!parse_knock_hello(&[0xC6, 0x4C, 0x41, 0x59, 0x01, 0x00]));
        assert!(!parse_knock_hello(&[0xC7, 0x4C, 0x41, 0x58, 0x01, 0x00]));
    }

    #[test]
    fn parse_knock_hello_rejects_wrong_version() {
        assert!(!parse_knock_hello(&[0xC7, 0x4C, 0x41, 0x59, 0x02, 0x00]));
        assert!(!parse_knock_hello(&[0xC7, 0x4C, 0x41, 0x59, 0x00, 0x00]));
    }

    #[test]
    fn parse_knock_hello_rejects_nonzero_reserved() {
        assert!(!parse_knock_hello(&[0xC7, 0x4C, 0x41, 0x59, 0x01, 0x01]));
        assert!(!parse_knock_hello(&[0xC7, 0x4C, 0x41, 0x59, 0x01, 0xFF]));
    }

    #[test]
    fn knock_expected_response_matches_fixed_vector() {
        let challenge = [0x01u8; 32];
        let digest = knock_expected_response("testkey", &challenge);
        assert_eq!(digest, TESTKEY_CHALLENGE_ALL_ONES_DIGEST);
    }

    /// The knock relay (security review 2026-11-21) and its two fixes. The flaw: a knock's
    /// answer over a 32-character login challenge IS that challenge's login answer, and
    /// the knock goes out before TLS. So a client never answers such a nonce, and a
    /// server's login challenge is 64 characters, which no 32-byte nonce can spell.
    #[test]
    fn a_knock_answer_can_no_longer_be_a_login_answer() {
        use crate::websocket::{hash_with_challenge, new_login_challenge};
        // What a server sent as its login challenge until 1.7.40.
        let old_challenge = "0123456789abcdef0123456789abcdef";
        let as_nonce: [u8; 32] = old_challenge.as_bytes().try_into().unwrap();
        assert_eq!(
            hex::encode(knock_expected_response("the-key", &as_nonce)),
            hash_with_challenge("the-key", old_challenge),
            "the flaw: the same hash over the same bytes"
        );
        // The client's half: such a nonce is never answered (native net.rs `knock`,
        // Android KnockSocket.couldBeLoginChallenge).
        assert!(knock_nonce_could_be_login_challenge(&as_nonce));
        let upper: [u8; 32] = old_challenge.to_uppercase().as_bytes().try_into().unwrap();
        assert!(knock_nonce_could_be_login_challenge(&upper));
        assert!(!knock_nonce_could_be_login_challenge(&[7u8; 32]));
        let mut one_off = as_nonce;
        one_off[31] = b'g';
        assert!(!knock_nonce_could_be_login_challenge(&one_off));
        // The server's half: its nonce is never one a client refuses, and its login
        // challenge is twice a nonce's length, so no nonce's answer is its answer.
        for _ in 0..200 {
            assert!(!knock_nonce_could_be_login_challenge(&knock_nonce().unwrap()));
        }
        let challenge = new_login_challenge().unwrap();
        assert_eq!(challenge.len(), 64);
        assert!(challenge.bytes().all(|b| b.is_ascii_hexdigit()));
        let prefix: [u8; 32] = challenge.as_bytes()[..32].try_into().unwrap();
        assert_ne!(hex::encode(knock_expected_response("the-key", &prefix)), hash_with_challenge("the-key", &challenge));
    }

    #[test]
    fn knock_expected_response_differs_for_different_keys() {
        let challenge = [0x01u8; 32];
        let d1 = knock_expected_response("testkey", &challenge);
        let d2 = knock_expected_response("otherkey", &challenge);
        assert_ne!(d1, d2);
    }

    // constant_time_eq now lives in util.rs (see constant_time_eq_sanity there) — it's
    // shared with websocket.rs/main.rs for the WS/API-key credential compares (B3).

    fn test_gate(auth_key: Option<&str>) -> SecurityGate {
        SecurityGate {
            allow_list: Arc::new(std::sync::RwLock::new(Vec::new())),
            whitelisted_host: Arc::new(std::sync::RwLock::new(None)),
            auth_key: KeySource::Single(Arc::new(std::sync::RwLock::new(auth_key.map(|s| s.to_string())))),
            web_path: "clay".to_string(),
            ban_list: BanList::new(),
        }
    }

    /// Spin up a real localhost TcpListener, accept exactly one connection, and run
    /// `gate_connection` on it in a background task (tokio::io::duplex won't work here —
    /// gate_connection is specialized to tokio::net::TcpStream for its peek() call).
    /// Returns the connected client TcpStream and a handle to await the server-side
    /// GateResult.
    async fn spawn_gate_server(gate: SecurityGate) -> (tokio::net::TcpStream, tokio::task::JoinHandle<GateResult>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut stream, peer) = listener.accept().await.unwrap();
            let client_ip = peer.ip().to_string();
            gate_connection(&mut stream, &client_ip, &gate).await
        });
        let client = tokio::net::TcpStream::connect(addr).await.unwrap();
        (client, handle)
    }

    #[tokio::test]
    async fn good_knock_proceeds_and_acks() {
        let gate = test_gate(Some("testkey"));
        let (mut client, handle) = spawn_gate_server(gate).await;

        client.write_all(&[0xC7, 0x4C, 0x41, 0x59, 0x01, 0x00]).await.unwrap();
        let mut challenge_msg = [0u8; 34];
        client.read_exact(&mut challenge_msg).await.unwrap();
        assert_eq!(&challenge_msg[0..2], &KNOCK_CHALLENGE_MAGIC);
        let mut challenge = [0u8; 32];
        challenge.copy_from_slice(&challenge_msg[2..34]);

        let response = knock_expected_response("testkey", &challenge);
        client.write_all(&response).await.unwrap();

        let mut ack = [0u8; 2];
        client.read_exact(&mut ack).await.unwrap();
        assert_eq!(ack, KNOCK_ACK);

        let result = handle.await.unwrap();
        assert_eq!(result, GateResult::Proceed { knocked: true, in_allow_list: false });
    }

    #[tokio::test]
    async fn bad_digest_drops_no_ack() {
        let gate = test_gate(Some("testkey"));
        let (mut client, handle) = spawn_gate_server(gate).await;

        client.write_all(&[0xC7, 0x4C, 0x41, 0x59, 0x01, 0x00]).await.unwrap();
        let mut challenge_msg = [0u8; 34];
        client.read_exact(&mut challenge_msg).await.unwrap();

        // Wrong digest — never matches a real SHA256 output.
        client.write_all(&[0u8; 32]).await.unwrap();

        // Server closes without ever sending an ACK.
        let mut ack = [0u8; 2];
        let read_result = client.read_exact(&mut ack).await;
        assert!(read_result.is_err(), "expected connection close, got bytes: {:?}", ack);

        let result = handle.await.unwrap();
        assert_eq!(result, GateResult::Drop);
    }

    #[tokio::test]
    async fn garbage_after_magic_byte_drops() {
        let gate = test_gate(Some("testkey"));
        let (mut client, handle) = spawn_gate_server(gate).await;

        // First byte 0xC7 triggers the knock path, but the rest of the 6-byte hello
        // is garbage — parse_knock_hello must reject it (KNOCK-BAD-MAGIC).
        client.write_all(&[0xC7, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]).await.unwrap();
        client.flush().await.unwrap();

        let result = handle.await.unwrap();
        assert_eq!(result, GateResult::Drop);
    }

    #[tokio::test]
    async fn no_stored_key_fails_knock() {
        // Multiuser mode: the auth_key Arc holds None.
        let gate = test_gate(None);
        let (mut client, handle) = spawn_gate_server(gate).await;

        client.write_all(&[0xC7, 0x4C, 0x41, 0x59, 0x01, 0x00]).await.unwrap();
        let mut challenge_msg = [0u8; 34];
        client.read_exact(&mut challenge_msg).await.unwrap();
        client.write_all(&[0u8; 32]).await.unwrap();

        let result = handle.await.unwrap();
        assert_eq!(result, GateResult::Drop);
    }

    #[tokio::test]
    async fn non_knock_byte_falls_through_untouched() {
        // First byte is not 0xC7 — gate_connection must fall straight through to the
        // normal allow-list gate without consuming any bytes (empty allow list here =>
        // open mode => Proceed{knocked:false}).
        let gate = test_gate(Some("testkey"));
        let (mut client, handle) = spawn_gate_server(gate).await;

        client.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();

        let result = handle.await.unwrap();
        assert_eq!(result, GateResult::Proceed { knocked: false, in_allow_list: false });
    }
}

/// The web server's bind: one attempt at a cold start, answered at once, the retry only
/// for a successor or a restart; and the one short warning every interface prints.
#[cfg(test)]
mod bind_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn boxed(e: BindError) -> Box<dyn std::error::Error + Send + Sync> {
        Box::new(e)
    }

    #[test]
    fn start_warning_is_short_for_a_port_in_use_and_bare_otherwise() {
        let in_use = boxed(BindError {
            what: "HTTPS",
            port: 9000,
            err: std::io::Error::new(std::io::ErrorKind::AddrInUse, "Address already in use (os error 98)"),
        });
        // The user's wording (2026-10-28), nothing longer.
        assert_eq!(start_warning("HTTPS", in_use.as_ref()), "Warning: Failed to start HTTPS server [port in use]");
        assert_eq!(start_warning("HTTPS+WSS", in_use.as_ref()), "Warning: Failed to start HTTPS+WSS server [port in use]");
        // The long form keeps the detail for the GUIs' dialog.
        if !cfg!(windows) {
            assert_eq!(
                in_use.to_string(),
                "Failed to bind HTTPS to port 9000: it is in use by another program (Address already in use (os error 98))"
            );
        }

        let denied = boxed(BindError {
            what: "HTTPS",
            port: 80,
            err: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Permission denied (os error 13)"),
        });
        assert_eq!(start_warning("HTTPS", denied.as_ref()), "Warning: Failed to start HTTPS server [Permission denied (os error 13)]");
        assert_eq!(denied.to_string(), "Failed to bind HTTPS to port 80: Permission denied (os error 13)");

        let other: Box<dyn std::error::Error + Send + Sync> = "Failed to build TLS config: bad key".into();
        assert_eq!(start_warning("HTTPS", other.as_ref()), "Warning: Failed to start HTTPS server [Failed to build TLS config: bad key]");
    }

    /// The successor retries only for the port its predecessor said it held (or `*`, a
    /// crash with nothing to ask), and reads the word once.
    #[test]
    fn a_successor_retries_only_for_the_port_its_predecessor_held() {
        let var = crate::platform::RELOAD_WEB_PORT_ENV;
        std::env::remove_var(var);
        assert!(!port_released_by_predecessor(9000), "nothing said: a cold start, or a predecessor without the port");
        std::env::set_var(var, "9000");
        assert!(!port_released_by_predecessor(9001), "another port is nobody's to release");
        std::env::set_var(var, "9000");
        assert!(port_released_by_predecessor(9000));
        assert!(std::env::var(var).is_err(), "read once: the successor's own children never see it");
        assert!(!port_released_by_predecessor(9000), "and its own successor starts afresh");
        std::env::set_var(var, "*");
        assert!(port_released_by_predecessor(9000), "unknown: retry as before");
        std::env::set_var(var, "junk");
        assert!(!port_released_by_predecessor(9000));
        // The port is read as said, the configured one or not (a Clay running on the next
        // free port reloads onto that port).
        std::env::set_var(var, "9001");
        assert!(matches!(predecessor_web_port(), PredecessorPort::Port(9001)));
        std::env::set_var(var, "*");
        assert!(matches!(predecessor_web_port(), PredecessorPort::Any));
        assert!(matches!(predecessor_web_port(), PredecessorPort::None), "read once");
    }

    /// A second Clay: the configured port is held, so the next free one above it is taken;
    /// once the port is free again it is the one.
    #[test]
    fn a_second_clay_takes_the_next_free_port() {
        // Not a `testserver::free_port()`: the search probes the ports above `wanted`, and
        // those are the ones that allocator hands the tests running alongside - a probe's
        // momentary bind made one of them fail its own bind ("Address in use", once).
        let wanted = 19000 + (std::process::id() % 500) as u16;
        let held = std::net::TcpListener::bind(("0.0.0.0", wanted)).expect("a free port binds");
        let taken = free_web_port(wanted).expect("a free port within the span");
        assert!(taken > wanted, "{taken} is not above the held {wanted}");
        // A listener lives on for a moment in any child a test alongside has just forked
        // (until its exec), so "free" is asked for up to a second (`testserver::free_port`).
        let free_soon = |port: u16| (0..100).any(|_| port_is_free(port) || { std::thread::sleep(Duration::from_millis(10)); false });
        assert!(free_soon(taken));
        drop(held);
        assert!(free_soon(wanted));
        assert_eq!(free_web_port(wanted), Some(wanted));
    }

    /// A second Clay: the port is held, and without the retry the answer comes at once
    /// instead of after `BIND_ATTEMPTS` x `BIND_RETRY_DELAY` (2.7 s) on a blank screen.
    #[tokio::test]
    async fn bind_without_retry_reports_a_held_port_at_once() {
        let port = crate::testserver::free_port();
        let _holder = std::net::TcpListener::bind(("0.0.0.0", port)).expect("hold the port");
        let started = Instant::now();
        let err = bind_listener("HTTPS", port, false).await.err().expect("the port is held");
        assert!(err.in_use(), "{err}");
        assert!(started.elapsed() < Duration::from_secs(1), "waited {:?}", started.elapsed());
    }

    /// A reload successor: the previous process lets go a moment later, and the retry
    /// gets the port where a single attempt would have failed.
    #[tokio::test]
    async fn bind_with_retry_waits_for_the_port_to_free() {
        let port = crate::testserver::free_port();
        let holder = std::net::TcpListener::bind(("0.0.0.0", port)).expect("hold the port");
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(450));
            drop(holder);
        });
        let listener = bind_listener("HTTPS", port, true).await.expect("the retry outlasts the holder");
        assert_eq!(listener.local_addr().unwrap().port(), port);
        release.join().unwrap();
    }

    /// Only "in use" is worth waiting for: a port Clay may not have is final the first time,
    /// retry or not.
    #[tokio::test]
    async fn bind_with_retry_gives_up_on_any_other_error_at_once() {
        // Port 1 needs privileges on Unix; a process that may bind it (root, Windows)
        // can't make this error and the case is passed over.
        let started = Instant::now();
        match bind_listener("HTTPS", 1, true).await {
            Ok(_) => {}
            Err(err) => {
                assert!(!err.in_use(), "{err}");
                assert!(started.elapsed() < Duration::from_secs(1), "waited {:?}", started.elapsed());
            }
        }
    }
}

#[cfg(test)]
mod conn_rate_tests {
    use super::{ConnRateLimiter, RateVerdict};
    use std::time::{Duration, Instant};

    #[test]
    fn a_burst_over_the_limit_floods_and_the_window_slides() {
        let limiter = ConnRateLimiter::new(3, Duration::from_secs(10));
        let t0 = Instant::now();
        for i in 0..3 {
            assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(i)), RateVerdict::Ok, "connection {i}");
        }
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(3)), RateVerdict::Flooding, "the fourth within 10 s");
        // Struck and forgotten: it starts over, and stays under the limit when spread out.
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(4)), RateVerdict::Ok);
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(5)), RateVerdict::Ok);
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(6)), RateVerdict::Ok);
        // At 15 s the ones at 4 and 5 are 10 s old and fall out; only 6 remains, so two
        // more fit and the third is the fourth within the window.
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(15)), RateVerdict::Ok);
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(15)), RateVerdict::Ok);
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(15)), RateVerdict::Flooding, "6, 15, 15, 15 is four");
        assert_eq!(limiter.note_at("10.0.0.5", t0 + Duration::from_secs(16)), RateVerdict::Ok, "forgotten after the strike");
    }

    /// The map holds the addresses of the last window, not every one there ever was.
    #[test]
    fn addresses_gone_quiet_are_forgotten() {
        let limiter = ConnRateLimiter::new(3, Duration::from_secs(10));
        let t0 = Instant::now();
        for i in 0..500 {
            limiter.note_at(&format!("10.0.{}.{}", i / 250, i % 250), t0);
        }
        limiter.note_at("10.9.9.9", t0 + Duration::from_secs(5));
        limiter.note_at("10.9.9.8", t0 + Duration::from_secs(11));
        let left = limiter.hits.lock().unwrap();
        assert_eq!(left.len(), 2, "the two within the window");
    }

    #[test]
    fn addresses_are_counted_apart_and_loopback_never() {
        let limiter = ConnRateLimiter::new(2, Duration::from_secs(10));
        let t0 = Instant::now();
        assert_eq!(limiter.note_at("10.0.0.1", t0), RateVerdict::Ok);
        assert_eq!(limiter.note_at("10.0.0.1", t0), RateVerdict::Ok);
        assert_eq!(limiter.note_at("10.0.0.2", t0), RateVerdict::Ok, "another address has its own count");
        assert_eq!(limiter.note_at("10.0.0.1", t0), RateVerdict::Flooding);
        for ip in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            for _ in 0..100 {
                assert_eq!(limiter.note_at(ip, t0), RateVerdict::Ok, "{ip} is never limited");
            }
        }
        assert_eq!(limiter.hits.lock().unwrap().len(), 1, "only 10.0.0.2 is remembered: loopback is never recorded, a flooder is forgotten");
    }
}

#[cfg(test)]
mod remote_log_tests {
    use super::*;

    /// Whatever a peer sends, an event is one line of `remote.log`: a newline in a
    /// message's `type` wrote a `BANNED` line for any address, which fail2ban obeys.
    #[test]
    fn an_event_is_one_line_whatever_is_in_it() {
        let entry = remote_log_entry("WS-BAD-MESSAGE", "203.0.113.5", "type=x\n[2026-12-21 10:00:00] BANNED 198.51.100.7 BANNED\r\x1b[2J\u{9b}");
        assert_eq!(entry.matches('\n').count(), 1);
        assert!(entry.ends_with('\n') && entry.starts_with("WS-BAD-MESSAGE 203.0.113.5 type=x?["));
        assert!(!entry.trim_end().chars().any(char::is_control), "{entry:?}");
        assert!(remote_log_entry("X", "ip", &"y".repeat(1 << 20)).len() < 2100);
    }

    /// `/ban` prints the reason, which can be the path a scanner asked for.
    #[test]
    fn a_kept_ban_reason_has_no_control_characters() {
        let bans = BanList::new();
        for _ in 0..2 {
            bans.record_violation("203.0.113.5", "/\x1b]0;hello\x07");
        }
        assert_eq!(bans.get_ban_info()[0].2, "/?]0;hello?");
    }
}
