use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio::sync::mpsc;
use serde::{Deserialize, Serialize};
use sha2::{Sha256, Digest};
use tokio_tungstenite::{accept_hdr_async_with_config, tungstenite::Message as WsRawMessage, tungstenite::protocol::WebSocketConfig};

// Import AppEvent and Action from the main crate
use crate::{AppEvent, Action, BanList, debug_log, is_debug_enabled};
use crate::ansi_music::MusicNote;
use crate::http::log_ws_auth;

/// Seconds an unauthenticated WebSocket client has to complete authentication before being dropped.
const WS_AUTH_TIMEOUT_SECS: u64 = 30;
/// Logins one connection may try before it is closed. Wrong passwords ban the address at
/// five; this is for what the ban list never counts (a wrong auth key, anything from
/// loopback).
const WS_MAX_LOGIN_ATTEMPTS: u32 = 10;
/// How long a wrong password from loopback, which is never banned, waits for its answer.
const LOOPBACK_WRONG_PASSWORD_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
/// Seconds of inactivity after which an authenticated client receives a keepalive Ping.
const WS_KEEPALIVE_INTERVAL_SECS: u64 = 60;
/// Seconds to wait for a Pong response before treating the connection as dead and dropping it.
const WS_PONG_TIMEOUT_SECS: u64 = 20;

/// Bounded capacity of each client's outbound `WsMessage` channel (docs/design/PROTOCOL-ROADMAP.md
/// Step 3). Previously `mpsc::unbounded_channel`, which let a stalled/slow client (a
/// suspended mobile WebView, a congested SSH tunnel) accumulate server-side memory without
/// bound and with no way to detect it was falling behind.
///
/// Sized against realistic legitimate bursts without becoming a giant hidden buffer that
/// just moves the "client can't keep up" problem further out instead of surfacing it:
///   - `ServerData`: up to one message per socket read per busy world, fanned out to every
///     connected client (`broadcast_to_all`/`broadcast_to_owner`). A fast-scrolling combat
///     or a `look` in a big room can emit several reads in a single tick; a handful of
///     simultaneously-busy worlds could plausibly emit a few dozen `ServerData` messages in
///     under a second.
///   - `PendingCountUpdate`: one per world roughly every 2 seconds — negligible.
///   - `InitialState`/`ScrollbackLines`: large but singular, sent once per connect/resume,
///     not part of a steady-state burst.
///
/// 1024 gives tens of seconds of headroom at typical MUD output rates before a client is
/// considered stuck, while capping worst-case per-client memory to a few hundred queued
/// `WsMessage` clones (each typically well under 1 KiB for `ServerData`) — far short of the
/// 2 MiB `max_message_size` that already bounds a single outbound frame (see `ws_config`
/// below). A client that can't drain that much backlog is meaningfully behind,
/// not just briefly bursty, and is exactly the case Step 3 wants to detect via
/// `ResyncRequired` rather than let grow forever.
pub(crate) const WS_CLIENT_CHANNEL_CAPACITY: usize = 1024;

/// How many queued messages the writer task sends in one write (`feed`s, then one
/// `flush`): a flush per message was a TLS record and a syscall per line in a flood.
const WS_WRITE_BATCH_MAX: usize = 256;

/// `WS-CHANNEL-FULL` in remote.log, at most once a second per client: a client that has
/// fallen behind drops a message per broadcast, and each line opened and wrote the file
/// from the event loop, slowing the server exactly when it was already behind.
pub(crate) fn log_channel_full(client_id: u64, ip: &str, details: &str) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<HashMap<u64, Instant>>> = Mutex::new(None);
    if let Ok(mut guard) = LAST.lock() {
        let last = guard.get_or_insert_with(HashMap::new);
        let now = Instant::now();
        if last.get(&client_id).is_some_and(|t| now.duration_since(*t) < Duration::from_secs(1)) {
            return;
        }
        last.insert(client_id, now);
        if last.len() > 1024 {
            last.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
        }
    }
    crate::http::log_remote_event("WS-CHANNEL-FULL", ip, details);
}

/// One world's TF status area, in `InitialState`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TfStatusEntry {
    pub world_index: usize,
    pub view: crate::tf::status::StatusView,
}

/// Extract the `world_index` a `WsMessage` pertains to, if any (docs/design/PROTOCOL-ROADMAP.md Step
/// 3). Used to target a dropped-on-overflow message's `ResyncRequired` at the right world;
/// messages with no single world (control/global messages) return `None` and are simply
/// logged as dropped with no resync target — losing e.g. an `ActivityUpdate` doesn't
/// corrupt any world's `seq` stream the way losing a `ServerData` would.
///
/// **`ScrollbackBatch` is deliberately absent and must stay absent** (docs/design/PROTOCOL-ROADMAP.md
/// Phase J). It spans every world in one message, so there is no single index to return —
/// but more importantly, a dropped batch must NOT trigger `ResyncRequired`. The push pump
/// already handles `TrySendError::Full` correctly by leaving its cursors untouched and
/// retrying the identical batch on the next tick; adding a resync on top would turn ordinary
/// backpressure into a resync storm on exactly the slow client that provoked it. This looks
/// like an oversight to anyone scanning the list — it isn't.
pub(crate) fn message_world_index(msg: &WsMessage) -> Option<usize> {
    match msg {
        WsMessage::ServerData { world_index, .. }
        | WsMessage::WorldConnected { world_index, .. }
        | WsMessage::WorldDisconnected { world_index, .. }
        | WsMessage::WorldCreated { world_index, .. }
        | WsMessage::WorldRemoved { world_index, .. }
        | WsMessage::PromptUpdate { world_index, .. }
        | WsMessage::PendingLinesUpdate { world_index, .. }
        | WsMessage::PendingReleased { world_index, .. }
        | WsMessage::ShownThrough { world_index, .. }
        | WsMessage::UnseenCleared { world_index, .. }
        | WsMessage::UnseenUpdate { world_index, .. }
        | WsMessage::ClaimedNew { world_index, .. }
        | WsMessage::ReleasedNew { world_index, .. }
        | WsMessage::WorldFlushed { world_index, .. }
        | WsMessage::ServerSpeak { world_index, .. }
        | WsMessage::AnsiMusic { world_index, .. }
        | WsMessage::StatsUpdate { world_index, .. }
        | WsMessage::MapState { world_index, .. }
        | WsMessage::MapArea { world_index, .. }
        | WsMessage::GmcpData { world_index, .. }
        | WsMessage::MsdpData { world_index, .. }
        | WsMessage::McmpMedia { world_index, .. }
        | WsMessage::GmcpUserToggled { world_index, .. }
        | WsMessage::EchoMaskChanged { world_index, .. }
        | WsMessage::CertMismatch { world_index, .. }
        | WsMessage::WorldSettingsUpdated { world_index, .. }
        | WsMessage::PendingCountUpdate { world_index, .. }
        | WsMessage::ScrollbackLines { world_index, .. }
        | WsMessage::WorldSwitchResult { world_index, .. }
        | WsMessage::OutputLines { world_index, .. }
        | WsMessage::NoteEditorState { world_index, .. }
        | WsMessage::NotesChanged { world_index, .. }
        | WsMessage::ShellScreen { world_index, .. }
        | WsMessage::ResyncRequired { world_index, .. } => Some(*world_index),
        _ => None,
    }
}

/// Item type for a client's outbound channel (docs/design/PROTOCOL-ROADMAP.md Step 8). Before this
/// step, every broadcast fan-out (`broadcast_to_owner`/`broadcast_to_all`/
/// `broadcast_to_world_viewers`) sent a `WsMessage` clone into every recipient's channel,
/// and each client's own `handle_ws_client` receive loop independently ran
/// `serde_json::to_string` on its clone — so one broadcast to N clients did N identical
/// JSON serializations of the same data. `Outbound` lets a broadcast call site serialize
/// once and hand every recipient a cheap `Arc<str>` clone of the result instead.
///
/// - `Shared`: pre-serialized JSON for a message whose content is identical for every
///   recipient (the broadcast case). The receive loop sends it straight through with no
///   further serialization.
/// - `Message`: a `WsMessage` serialized individually by the receiving client's own task,
///   unchanged from before this step. Used for anything genuinely per-client — content
///   that differs per recipient (e.g. `ActivityUpdate`'s per-client-excluded count,
///   `ResyncRequired`'s per-client `from_seq`) or that only ever has one recipient
///   (`InitialState`, auth replies, `ScrollbackLines` replay, `ServerHello`).
///
/// Both variants flow through the same bounded `mpsc::Sender`/`Receiver<Outbound>`, so
/// FIFO ordering between a `Shared` broadcast and a `Message` per-client send to the same
/// client is preserved exactly as it was when the channel only ever carried `WsMessage`.
#[derive(Clone, Debug)]
pub(crate) enum Outbound {
    /// Pre-serialized JSON, shared via `Arc<str>` across every recipient of one broadcast.
    Shared(std::sync::Arc<str>),
    /// A message to be serialized individually in the receiving client's own task.
    Message(Box<WsMessage>),
}

/// Serialize a `WsMessage` once for a broadcast (docs/design/PROTOCOL-ROADMAP.md Step 8), returning the
/// shared JSON as an `Outbound::Shared`. On a serialization failure, logs
/// `WS-SERIALIZE-FAIL` exactly once (not once per recipient — before this step, every
/// client's receive loop ran the same failing `serde_json::to_string` independently and
/// logged its own copy; broadcasting now serializes once up front, so a failure here means
/// nobody gets the message, which is the same net effect with one log line instead of N)
/// and returns `None` so the caller sends to nobody, matching the old per-client "drop
/// silently past the log" behavior.
pub(crate) fn serialize_for_broadcast(msg: &WsMessage) -> Option<std::sync::Arc<str>> {
    match serde_json::to_string(msg) {
        Ok(json) => Some(std::sync::Arc::from(json.as_str())),
        Err(e) => {
            let debug_str = format!("{:?}", msg);
            let variant = debug_str.split(['{', '(']).next().unwrap_or(&debug_str).trim();
            crate::http::log_remote_event("WS-SERIALIZE-FAIL", "broadcast",
                &format!("variant={}: {}", variant, e));
            debug_log(true, &format!("WS-SERIALIZE-FAIL: broadcast variant={}: {}", variant, e));
            None
        }
    }
}

/// Shared docs/design/PROTOCOL-ROADMAP.md Step 3 bookkeeping for every send site (the `WebSocketServer`
/// fan-out methods below, and `handle_ws_client`'s own local sends and drain-triggered
/// retry). `full` are client ids whose channel just rejected a `world_index`-bearing message
/// with `TrySendError::Full`; `flush_candidates` are client ids that just had a *successful*
/// send go through while still flagged `needs_resync` for this world, i.e. evidence the
/// channel now has room to retry the `ResyncRequired` that couldn't be delivered earlier.
/// For each id, attempts exactly one `try_send(ResyncRequired)`: on success clears the flag,
/// on failure (re)sets it so a later call (the next overflow, or the next successful send to
/// that client) gets another chance. No-op when `world_index` is `None` — a message with no
/// single world can't be tied to a resync target. `pub(crate)` — also called directly from
/// `main.rs`'s single-user-path App methods (`ws_broadcast`/`ws_send_to_client`/
/// `ws_send_initial_state_and_mark`/`broadcast_activity`), which touch `WsClientInfo.tx`
/// directly rather than going through the `WebSocketServer` fan-out methods below.
pub(crate) fn reconcile_resync(
    clients: &std::sync::RwLock<HashMap<u64, WsClientInfo>>,
    world_index: Option<usize>,
    full: &[u64],
    flush_candidates: &[u64],
) {
    let Some(wi) = world_index else { return };
    if full.is_empty() && flush_candidates.is_empty() {
        return;
    }
    let mut guard = clients.write().unwrap();
    for &id in full.iter().chain(flush_candidates.iter()) {
        if let Some(client) = guard.get_mut(&id) {
            let from_seq = client.acked_seq.get(&wi).copied().unwrap_or(0);
            // ResyncRequired's `from_seq` is per-client (keyed off that client's own
            // acked_seq), so it's always a `Message`, never `Shared` (docs/design/PROTOCOL-ROADMAP.md
            // Step 8) - there is nothing to share across recipients here.
            match client.tx.try_send(Outbound::Message(Box::new(WsMessage::ResyncRequired { world_index: wi, from_seq }))) {
                Ok(()) => {
                    client.needs_resync.remove(&wi);
                }
                Err(_) => {
                    client.needs_resync.insert(wi);
                }
            }
        }
    }
}

/// Non-blocking send for `handle_ws_client`'s own local response sends (ServerHello,
/// AuthResponse, Pong) — mirrors the `WebSocketServer` fan-out methods' Step 3 handling: a
/// full channel is logged via `WS-CHANNEL-FULL` and, in the unlikely case the message does
/// carry a `world_index`, reconciled through `reconcile_resync` the same way. These
/// particular messages never carry one today, but the helper stays generic rather than
/// silently dropping a future world-scoped message added here without this handling.
fn try_send_local(
    clients: &std::sync::RwLock<HashMap<u64, WsClientInfo>>,
    client_id: u64,
    tx: &mpsc::Sender<Outbound>,
    ip: &str,
    msg: WsMessage,
) {
    let world_index = message_world_index(&msg);
    // These are all genuinely per-client (or one-shot pre-auth) sends - Message, not
    // Shared (docs/design/PROTOCOL-ROADMAP.md Step 8).
    match tx.try_send(Outbound::Message(Box::new(msg))) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Closed(_)) => {}
        Err(mpsc::error::TrySendError::Full(_)) => {
            log_channel_full(client_id, ip,
                &format!("client={} world={:?} outbound channel full (capacity {}) - message dropped",
                    client_id, world_index, WS_CLIENT_CHANNEL_CAPACITY));
            reconcile_resync(clients, world_index, &[client_id], &[]);
        }
    }
}

// ============================================================================
// WebSocket Protocol Types
// ============================================================================

/// Default function for serde to return true (for from_server field backwards compatibility)
fn default_true() -> bool { true }
fn is_false(v: &bool) -> bool { !v }
fn is_true(v: &bool) -> bool { *v }

/// WebSocket protocol messages for client-server communication
// InitialState (it carries the whole GlobalSettingsMsg) is the largest by far. A message
// is built, serialized and dropped one at a time, so its size costs nothing worth boxing
// the settings at every construction site for.
#[allow(clippy::large_enum_variant)]
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type")]
pub enum WsMessage {
    // Server hello (sent immediately on connection, before auth)
    ServerHello {
        multiuser_mode: bool,  // True if server requires username + password
        #[serde(default)]
        challenge: String,     // Random challenge for challenge-response auth
        /// This connection came through the SSH Pipe (`src/sshpipe.rs`), so the operating
        /// system has said it is the account running this Clay: an `AuthRequest` with no
        /// credential logs it in. Only ever set there, and a client honours it only on a
        /// channel it opened to the pipe itself (`ssh::SshSession::open_pipe`).
        #[serde(default)]
        peer_login: bool,
        /// This server takes the login tied to its certificate (src/login2.rs). Absent: an
        /// older server, or one that checks no password on this connection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login2: Option<crate::login2::Offer>,
    },

    // Authentication
    AuthRequest {
        #[serde(default)]
        username: Option<String>,  // Required in multiuser mode
        password_hash: String,
        #[serde(default)]
        current_world: Option<usize>,  // Client's current world (for reconnection)
        #[serde(default)]
        auth_key: Option<String>,  // Device auth key (alternative to password)
        #[serde(default)]
        request_key: bool,  // If true, request a new auth key after successful password auth
        #[serde(default)]
        challenge_response: bool,  // If true, password_hash is SHA256(SHA256(password) + challenge)
        #[serde(default)]
        resume: Vec<(usize, u64)>,  // Per-world (world_index, last_contiguous_seq) the client already
                                     // has, so the server can replay exactly the gap on reconnect.
                                     // See docs/design/PROTOCOL-ROADMAP.md Step 2 (single-user) and Step 6a
                                     // (multiuser, owner-scoped).
        /// Per-world `(world_index, seq_epoch)` for the buffers `resume` was built from -
        /// the client's copy of `World::seq_epoch` as it last saw it.
        ///
        /// Exists so `build_initial_state` can skip re-sending history the client is
        /// about to throw away. On an in-memory reconnect the client keeps its own buffer
        /// (`world.output_lines = dedupBySeq(priorWorld.output_lines)` in app.js's
        /// InitialState handler) and discards `output_lines_ts` entirely - so for a
        /// resumed world those lines are pure waste, and with `remote_initial_lines`
        /// at its 5000 default that is the whole budget being spent to be ignored.
        ///
        /// The epoch, not the index, is what makes the skip safe. It answers "is the world
        /// at this index the same world instance the client is talking about?", which the
        /// index alone cannot: worlds get added and removed, so index N may name a
        /// different world than it did when the client recorded its frontier. It also
        /// covers the case where the client discards its own buffer on arrival - it does
        /// that precisely when the epoch differs, which is exactly when the server keeps
        /// sending the history. Matching epochs means both sides agree the buffer stands.
        ///
        /// Empty from an older client (and always empty in multiuser, where `seq_epoch` is
        /// a hardcoded 0), in which case nothing is skipped and the full history is sent
        /// exactly as before.
        #[serde(default)]
        resume_epochs: Vec<(usize, u64)>,
        /// Which interface this client is: its program on its OS, as its fonts are kept
        /// (`font_profile::native_key()`, app.js's `fontProfileKey`, the SSH console's
        /// `REMOTE_CONSOLE_REVEAL_KEY`). The server keeps text-to-speech per interface
        /// (`Settings::tts_profiles`) and speaks to each client with its own. Empty from an
        /// older client, or one that never speaks (the editor pages, `/import`).
        #[serde(default)]
        interface_key: String,
        /// The login tied to the server's certificate (src/login2.rs), answering
        /// `ServerHello.login2`: `password_hash` and `auth_key` are empty then. An older server
        /// never offers it, so never sees it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login2: Option<crate::login2::Answer>,
        /// The client build's version string, logged next to WS-AUTH so a single log pull
        /// answers "what is this peer running?".
        ///
        /// Exists because that question was unanswerable exactly when it mattered: a fix had
        /// shipped, the diagnostics it added produced nothing, and there was no way to tell
        /// "the peer does not have the build yet" from "the build is installed and the thing
        /// being measured did not happen". Those need opposite next steps. An Android APK is
        /// the case that really needs it - it bundles its own assets, so unlike a web client
        /// (served by the server, hence always the same version) it can lag arbitrarily far
        /// behind the server it talks to.
        ///
        /// Empty from a client that predates this field, logged as "-".
        #[serde(default)]
        client_version: String,
        /// Stable, client-generated identity that survives reconnects (localStorage on
        /// web/Android, a per-process value on the Rust console). ▶ ownership
        /// (`OutputLine::display_id`) is keyed on this rather than the per-connection client
        /// id, so a brief transport drop does not lose a client's markers — a reconnect gets
        /// a fresh connection id but the same `client_uid`, and its claims still match.
        /// Empty from an older client, in which case ownership falls back to the connection
        /// id and behaves as before (markers lost on reconnect).
        #[serde(default)]
        client_uid: String,
        /// The running program this connection is from, the same for each of its windows
        /// (a native GUI's per-process id, the WebView GUI's `CLAY_INSTANCE_ID`). Two
        /// programs on one machine share `client_uid` (one file, one localStorage) and are
        /// still two interfaces to `/pause`. Empty from a browser, the phone app or an older
        /// client: its `client_uid` alone says which interface it is.
        #[serde(default)]
        instance_id: String,
    },
    AuthResponse {
        success: bool,
        error: Option<String>,
        #[serde(default)]
        username: Option<String>,  // Confirmed username on success (multiuser mode)
        #[serde(default)]
        multiuser_mode: bool,      // True if server is in multiuser mode
        /// The server's own proof, answering an `AuthRequest.login2` it took (src/login2.rs):
        /// a client that sent one goes on only if this is right.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login2_proof: Option<String>,
    },
    // Server sends auth key to client after successful password auth (if requested)
    KeyGenerated {
        auth_key: String,
    },
    // Client requests to revoke its auth key
    RevokeKey {
        auth_key: String,
    },
    // Server confirms key revocation
    KeyRevoked {
        success: bool,
    },
    // Client requests auth key regeneration (from web settings UI)
    RegenerateAuthKey,

    // ── Remote Access panel (reach.rs) ──────────────────────────────────────
    /// Toggle the router (UPnP) port mapping. Immediate effect, persisted, and
    /// broadcast to every client in `GlobalSettingsUpdated.settings.reachability_json`.
    /// Deliberately NOT a field of `UpdateGlobalSettings`: an older client that
    /// doesn't know it could otherwise silently reset the toggle on every save.
    SetPortMapping { enabled: bool },
    /// Windows Firewall action on the *server* machine. `action` is `"add"`: delete
    /// every inbound rule for this executable, then add a per-program Allow rule —
    /// one UAC prompt, shown on the server's own desktop even when a phone asked.
    /// Any other action is ignored.
    FirewallRule { action: String },
    /// Opt-in public IP lookup (contacts checkip.amazonaws.com). The answer comes
    /// back in the next reachability broadcast; never triggered automatically.
    LookupPublicIp,
    /// Re-query the firewall verdict and the router mapping.
    RefreshReachability,

    // Password change (multiuser mode)
    ChangePassword {
        old_password_hash: String,
        new_password_hash: String,
    },
    PasswordChanged {
        success: bool,
        error: Option<String>,
    },

    // Logout (multiuser mode - client -> server)
    Logout,
    // Logout response (server -> client)
    LoggedOut,

    // Initial state (server -> client after auth)
    InitialState {
        worlds: Vec<WorldStateMsg>,
        settings: GlobalSettingsMsg,
        current_world_index: usize,
        actions: Vec<Action>,
        #[serde(default)]
        splash_lines: Vec<String>,
        #[serde(default)]
        server_version: String,
        /// The server's build as `/version` names it after "Clay " (`crate::version_detail`):
        /// a client attached to it shows it as the `Remote` line of its own `/version`.
        /// Empty from an older server - the client falls back to `server_version`.
        #[serde(default)]
        server_version_detail: String,
        /// The last version at which the Android app itself (bundled app.js/index.html,
        /// the `android/` native shell, or the bundled libclay server) actually changed
        /// (`crate::ANDROID_APP_VERSION`). Android nags to reinstall only when its
        /// installed APK version is older than this - NOT simply whenever it differs
        /// from `server_version`, since a server-only release bumps `server_version` on
        /// every Android phone without the app itself having changed at all. Non-Android
        /// clients ignore this field and keep comparing against `server_version` as
        /// before. `serde(default)` = empty string against an older server, which the
        /// client treats as "unknown" (same placeholder-guard as `server_version`) and
        /// falls back to the old always-on comparison.
        #[serde(default)]
        android_app_version: String,
        /// The ▶ ownership id this client's markers are recorded under
        /// (`OutputLine::display_id`). A line renders ▶ iff its `display_id` equals this.
        /// Sent here rather than in `ServerHello` because it is derived from
        /// `AuthRequest.client_uid`, which the server hasn't seen at hello time. Stable
        /// across reconnects for a client that supplies a uid, which is what preserves its
        /// markers through a brief transport drop. `serde(default)` = 0 against an older
        /// server; 0 is the embedded GUI's id, so a remote client simply paints no ▶ rather
        /// than adopting somebody else's markers.
        #[serde(default)]
        your_display_id: u64,
        /// Capability advertisement for the server-push scrollback download
        /// (docs/design/PROTOCOL-ROADMAP.md Phase J). `true` = this server understands
        /// `ScrollbackSyncRequest`/`ScrollbackContinue` and will push `ScrollbackBatch`.
        /// `serde(default)` = false against an older server, which is exactly the signal a
        /// new client needs to fall back to the legacy `RequestScrollback` bulk fetch —
        /// without it a new client would send a sync request into an old server's `_ => {}`
        /// catch-all and wait forever for a batch that never comes.
        #[serde(default)]
        scrollback_push: bool,
        /// `true` = this server takes `OtherViews` (the native GUI's `/window`s). Sent only
        /// to a server that says so: an older one closes the connection on a message it
        /// can't parse, and a client that sent it again after each login would never stay
        /// connected. `serde(default)` = false.
        #[serde(default)]
        other_views: bool,
        /// `true` = this server takes `ExpandLine` (TF's expand_line key for a client: the
        /// variables are the server's). Gated as `other_views` is. `serde(default)` = false.
        #[serde(default)]
        expand_line: bool,
        /// `true` = this server takes `PictureUpload` (Import Picture: the server uploads
        /// the picture to the Settings' picture host). Gated as `other_views` is; a
        /// multiuser server says false. `serde(default)` = false.
        #[serde(default)]
        picture_upload: bool,
        /// `true` = this server takes `RequestHistory` (a client scrolled up past everything
        /// it holds: older lines from memory, then from the archive). Gated as `other_views`
        /// is; a multiuser server, which has no archive, says false. `serde(default)` = false.
        #[serde(default)]
        history_on_demand: bool,
        /// `true` = this server takes `GrepArchive` (`clay --grep=host -D`: search its
        /// archive). False where `history_on_demand` is: an instance with no files of its
        /// own. `serde(default)` = false (an older server).
        #[serde(default)]
        grep_archive: bool,
        /// `true` = this server takes `GrepLive` (`clay --grep=host`: it matches its own live
        /// lines and sends only those, rather than the client downloading every line with
        /// `RequestScrollback` to match them itself). False for a clay_web visitor, whose
        /// `Policy::message_refusal` refuses it. `serde(default)` = false (an older server).
        #[serde(default)]
        grep_live: bool,
        /// `true` = this server has the map (src/map) and takes `MapWatch`, `MapRoute`,
        /// `MapStop` and `MapSearch`. Gated as `other_views` is; a multiuser server says
        /// false. `serde(default)` = false.
        #[serde(default)]
        map: bool,
        /// `true` = this server takes `ResumeSession` (a paused client resumes on any use,
        /// not only on what it sends). Gated as `other_views` is; a multiuser server, which
        /// has no `/pause`, says false. `serde(default)` = false.
        #[serde(default)]
        resume_session: bool,
        /// `true` = this server takes `ShownThrough` (and sends it, and
        /// `PendingReleased.through_seq`). `serde(default)` = false (an older server).
        #[serde(default)]
        shown_through: bool,
        /// `true` = this server takes `RequestInfo` (`/info`'s report in a window). Gated
        /// as `other_views` is. `serde(default)` = false.
        #[serde(default)]
        info_report: bool,
        /// `true` = this server takes `CheckAction` (the Action editor's Save asks about a
        /// pattern that can never match). Gated as `other_views` is. `serde(default)` = false.
        #[serde(default)]
        check_action: bool,
        /// `true` = this server takes `TranslateText` (the right-click's Translate). Gated as
        /// `other_views` is; false for a clay_web visitor. `serde(default)` = false.
        #[serde(default)]
        translate: bool,
        /// The key in this server's link marks (src/linkmark.rs): a mark with any other
        /// key is not a link. Also the gate for `LinkSend`: 0 - a server before links, or
        /// one whose random source failed - means there are none and it must not be sent.
        #[serde(default)]
        link_key: u64,
        /// What this server calls itself (`App::server_id`: its host name and web port, plus
        /// the user's instance on clay_multi), the same however it was reached and across a
        /// restart. Clients key their world cache by it, so `localhost`, an address and a
        /// name for one server share one. Empty for a clay_web visitor (nothing to cache)
        /// and from an older server, where a client keys by the name it connected with.
        #[serde(default)]
        server_id: String,
        /// `true` = this server keeps the one input area every interface shares (user
        /// request 2026-11-30): a client reports each line entered with `InputEntered` and
        /// is sent everyone's. False for a clay_web visitor. `serde(default)` = false (an
        /// older server, where each interface keeps its own as before).
        #[serde(default)]
        input_sync: bool,
        /// The lines sent that stay above the one being typed (TF's `%cleardone` off), the
        /// last `App::INPUT_LOG_MAX` entered in any interface, oldest first; a masked line is
        /// an empty one. A client with `input_sync` replaces its own with these.
        #[serde(default)]
        input_sent: Vec<String>,
        /// The command history every interface recalls from (Up/Down, `^old^new`), the
        /// last 1,000, oldest first; never a line typed at a password prompt.
        #[serde(default)]
        input_history: Vec<String>,
        /// This server is a clay_web page: no commands, one world, a Reconnect overlay.
        /// `serde(default)` = false (any other server).
        #[serde(default)]
        web_front: bool,
        /// The server plays sound and speech of its own (a single Clay); an instance of a
        /// server never does, and Settings then offer only the device's voice. Defaults to
        /// true: an older server does play locally.
        #[serde(default = "default_true")]
        server_sound: bool,
        /// Change Password is answered here. False on clay_multi, whose password.dat is the
        /// operator's and read-only, so the menu item is hidden.
        #[serde(default = "default_true")]
        change_password: bool,
        /// `false` = this server can't run a shell world: it was built without the
        /// `shell-worlds` feature (a multiuser server never has it), so every world editor
        /// leaves the Shell type out. `serde(default)` = true: an older server always could.
        #[serde(default = "default_true")]
        shell_worlds: bool,
        /// The emoji picker's curated table, in the compact wire form
        /// `[[ch, name, "kw1 kw2", category_index], ...]` from `emoji::emoji_json()`. The
        /// table is static, so it is sent once per connection here rather than on every
        /// `GlobalSettingsMsg` settings broadcast. `serde(default)` = empty string against
        /// an older server (or a message built before this field existed), which the client
        /// must degrade to "picker opens with a notice" rather than throwing.
        #[serde(default)]
        emoji_json: String,
        /// The emoji picker's category tabs, in the compact wire form
        /// `[[index, name, glyph], ...]` from `emoji::emoji_categories_json()`, one row per
        /// `Category::all()` entry. Lets the web/GUI picker draw the same eight tab glyphs
        /// as the console instead of hardcoding them in JS and drifting from `Category`.
        /// The table is static, so it is sent once per connection here rather than on every
        /// `GlobalSettingsMsg` settings broadcast. `serde(default)` = empty string against
        /// an older server (or a message built before this field existed), which the client
        /// must degrade on by drawing no tab strip at all - global search and the full
    /// grid still work without one - rather than throwing or inventing labels. There is
    /// no "All" tab to fall back to; it was removed when search went global.
        #[serde(default)]
        emoji_categories_json: String,
        /// TF's status area for each world, once a script has made it its own
        /// (`tf::status`); empty while Clay's own status bar is shown. `serde(default)` =
        /// empty against an older server.
        #[serde(default)]
        tf_status: Vec<TfStatusEntry>,
    },

    // Real-time updates (server -> client)
    /// is_viewed: true if any interface (console/web/GUI) is viewing this world
    /// ts: timestamp in seconds since Unix epoch (when the line was received)
    /// from_server: true if data came from MUD server, false if client-generated
    /// end_seq: the seq of the LAST line in this batch, when the sender actually knows it
    /// (i.e. `data` was built from a contiguous slice of `output_lines`/`pending_lines` that
    /// really did consume seqs `seq..=end_seq`). `Option`, not a trimmed `u64`: seq 0 is a
    /// real value (a world's first line), so "field absent" must stay distinguishable from
    /// "value 0", the same reason `seq`/`ts` are never `skip_serializing_if`-trimmed. Lets a
    /// client derive a batch's true line count/span without re-deriving it by counting
    /// filtered lines locally (see docs/design/PROTOCOL-ROADMAP.md's seq-drift fix) - the sender always
    /// knows the true count; the receiver may not, once it applies its own line filters
    /// (ANSI-only lines, idler markers, grep mode).
    ServerData { world_index: usize, data: String, is_viewed: bool, #[serde(default)] ts: u64, #[serde(default = "default_true", skip_serializing_if = "is_true")] from_server: bool, #[serde(default)] seq: u64, #[serde(default, skip_serializing_if = "Option::is_none")] end_seq: Option<u64>, #[serde(default, skip_serializing_if = "is_false")] flush: bool, #[serde(default, skip_serializing_if = "is_false")] gagged: bool,
        /// Whole batch is `/recall -D` output — archived text delivered as ordinary live
        /// lines. Batch-level rather than per-line because `emit_recall` always emits a
        /// homogeneous block (the archive rows, or a single client notice, never a mix).
        /// Clients draw 🛢️ instead of ✨ for these. See `OutputLine::archive_sourced`.
        #[serde(default, skip_serializing_if = "is_false")] archive_sourced: bool,
        /// Per-line `/hilite` colours, parallel to the newline-separated lines in `data`.
        /// Empty (and omitted from the wire) whenever no line in the batch is highlighted —
        /// the overwhelming common case, so this costs nothing on the hot path.
        ///
        /// `highlight_color` used to be applied to the server-side buffer and never
        /// transmitted on the live path at all, so a highlighted line arrived and rendered
        /// plain on web/Android until some resync re-hydrated it from
        /// `InitialState`/`ScrollbackLines`, both of which do carry it per line.
        #[serde(default, skip_serializing_if = "Vec::is_empty")] highlight_colors: Vec<Option<String>>,
        /// Per line, parallel to `data` like `highlight_colors`: the MUD's own text of a line
        /// a `/substitute` rewrote (`OutputLine::original`), drawn in its place under F2.
        /// Empty (and omitted) unless a line in the batch was rewritten; an older client
        /// ignores it and shows the rewrite under F2 too.
        #[serde(default, skip_serializing_if = "Vec::is_empty")] originals: Vec<Option<String>> },
    /// `secure`: over TLS (false from a server before it).
    WorldConnected { world_index: usize, name: String, #[serde(default)] secure: bool },
    WorldDisconnected { world_index: usize },
    WorldAdded { world: Box<WorldStateMsg> },
    /// Response to CreateWorld - tells the requesting client the index of the new world
    WorldCreated { world_index: usize },
    WorldRemoved { world_index: usize },
    WorldSwitched { new_index: usize },
    PromptUpdate { world_index: usize, prompt: String },
    /// TF's status area as `world_index` shows it now (`tf::status::StatusView`, laid out
    /// by each client to its own width - app.js `layoutTfStatusRow`). `view: None`: no
    /// script has the status area any more, so every world shows Clay's own bar again.
    /// The separator bar's text items as they read now, by their text (src/sepbar.rs): all
    /// of them, whenever one changes. Sent only while a layout has one.
    BarTexts { texts: std::collections::BTreeMap<String, String> },
    TfStatus {
        world_index: usize,
        #[serde(default)]
        view: Option<crate::tf::status::StatusView>,
    },
    PendingLinesUpdate { world_index: usize, count: usize },
    /// Broadcast when pending lines are released (by any interface). `through_seq`: the
    /// seq of the last line released - a client lets go of its own held lines up to there
    /// (`ShownThrough`'s rule). `None` from an older server, or when nothing was released:
    /// the client then releases `count` of its oldest held lines, as it always did.
    PendingReleased {
        world_index: usize,
        count: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        through_seq: Option<u64>,
    },
    /// The newest line of `world_index` an interface has shown (more-mode). Client ->
    /// server, only to a server whose `InitialState.shown_through` is true: this client
    /// showed the world through `seq` - it released held lines, or switched to or away
    /// from it. Server -> every client: some interface has; let go of your own held lines
    /// up to there. A client's hold is sized to its own window, so a count (all that
    /// `PendingReleased` had) let held lines outlive their being read elsewhere (user
    /// report 2026-11-29).
    ShownThrough { world_index: usize, seq: u64 },
    UnseenCleared { world_index: usize },
    UnseenUpdate { world_index: usize, count: usize },
    /// This client now owns the ▶ new-text marker for exactly these seqs in `world_index`.
    /// Sent to ONE client (the one that just started displaying the world), never broadcast:
    /// a claim only moves lines from unowned to owned-by-that-client, so no other client's
    /// rendering changes.
    ///
    /// An explicit seq list rather than a range: unviewed lines are NOT a contiguous tail.
    /// `viewed` is decided per line by whether anyone was watching when it arrived, and that
    /// flips back and forth with no display event in between, so a range would wrongly sweep
    /// in already-viewed lines sitting between two unviewed ones. Bounded by the size of the
    /// backlog the user is about to read. See `OutputLine::display_id` in main.rs.
    ClaimedNew { world_index: usize, seqs: Vec<u64> },
    /// This client's ▶ markers in `world_index` are cleared — it switched away, hit Ctrl+L, or
    /// backgrounded. Sent to ONE client, for the same reason as `ClaimedNew`. The lines stay
    /// `viewed`, so no other client picks them up; this is what makes one instance's clear
    /// invisible to another instance, which the old shared watermark could not do.
    ReleasedNew { world_index: usize },
    /// Client → server: this client became visible or went to the background. Backgrounding
    /// is NOT a disconnect (Android keeps its socket open behind `MainActivity.onPause`), so
    /// it has to be signalled explicitly. A non-visible client stops counting as a viewer, so
    /// text arriving meanwhile is unviewed and becomes ▶ when it returns, and it releases the
    /// markers it currently holds.
    ClientVisibility { visible: bool },
    /// Broadcast server's activity count (number of worlds with activity)
    ActivityUpdate { count: usize },
    /// Sent to a specific client when its server-side pause state changes
    PausedState { paused: bool },
    /// The user did something at this client - a key, a click, a menu - while it showed
    /// PAUSED (client -> server; only to a server whose `InitialState.resume_session` is
    /// true). The server resumes it and answers `PausedState { paused: false }` either way.
    ResumeSession,
    /// `/info` at a client: the report on `world_index` (`None`: the world the client
    /// shows) for a window (client -> server; only to a server whose
    /// `InitialState.info_report` is true).
    RequestInfo {
        #[serde(default)]
        world_index: Option<usize>,
    },
    /// The answer to `RequestInfo`, to the asking client only (server -> client).
    InfoReport { world_index: usize, report: crate::info::InfoReport },
    /// A command link (src/linkmark.rs) was clicked or chosen (client -> server; only to
    /// a server whose `InitialState.link_key` is not 0). `command` is the link's own and
    /// goes to the world as text: never a Clay command, whatever it starts with
    /// (`App::send_link_command`).
    LinkSend { world_index: usize, command: String },
    /// Broadcast when show_tags setting changes (F2 or /tag command)
    ShowTagsChanged { show_tags: bool },
    /// Server is about to reload - clients should auto-reconnect
    ServerReloading,
    /// The server's own `/update` attempt, asked for by this client, is over
    /// (`src/selfupdate.rs`). `reloading` = it installed a new binary and a
    /// `ServerReloading` follows; the client then waits to be connected again before
    /// updating itself. `ok == false` with `reloading == false` = nothing to do or it
    /// failed; the lines saying why were sent separately, as ordinary client text. An
    /// older server never sends this (it bounces `/update` as `ExecuteLocalCommand`).
    UpdateOutcome { ok: bool, reloading: bool, #[serde(default)] version: String },
    /// Clear all output for a world (from /flush command)
    WorldFlushed { world_index: usize },
    /// Tell client to execute a command locally (for action commands like /worlds)
    ExecuteLocalCommand { command: String },
    /// Tell client to open a new window (browser tab), optionally locked to a world
    OpenWindow { world: Option<String> },
    /// Set client's input buffer (server -> client, for API lookup results like /dict, /urban, /translate)
    SetInputBuffer { text: String, #[serde(default)] cursor_start: bool },

    /// Notification for mobile clients (server -> client)
    Notification { title: String, message: String },

    /// Text-to-speech: speak text aloud on client (server -> client)
    /// Console uses espeak/say subprocess; web/Android uses Web Speech API
    ServerSpeak { text: String, world_index: usize },

    /// ANSI Music sequence to play (server -> client)
    AnsiMusic { world_index: usize, notes: Vec<MusicNote> },

    /// Per-world status display update (server -> client), mud-status-display.md Job 2.
    /// Coalesced by `App::flush_dirty_stats` to roughly one broadcast per ~150ms per world
    /// (plan D4) rather than one per underlying GMCP/MSDP update - `stats` is always the
    /// full, freshly recomputed `WorldStats::entries()` for `world_index`, not a delta, so a
    /// client just replaces whatever it was showing for that world. An empty `Vec` is a
    /// real, meaningful value (the world has no status data, or its connection just closed -
    /// see `World::clear_connection_state`), not "nothing changed" - visibility is derived
    /// from data being present at all (plan D1), so this is how a client is told to stop
    /// showing a display it had. `#[serde(default)]` on `stats` isn't needed here (the field
    /// isn't optional on this brand-new variant), but see `WorldStateMsg::stats` for the
    /// same data's `#[serde(default)]` initial-state counterpart, which does need it for an
    /// older server.
    StatsUpdate { world_index: usize, stats: Vec<crate::stats::StatEntry> },

    /// The map (src/map): where the user is on a world's map and the walk going on
    /// (server -> client, to the clients that show the world's map; `None` = no map).
    MapState { world_index: usize, state: Option<crate::map::wire::MapStateMsg> },
    /// The map: rooms of one area's level, nearest the view's centre. `replace` = these are
    /// all of them (an area or level change, a new view); else just the rooms that changed.
    MapArea {
        world_index: usize,
        area: String,
        #[serde(default)]
        area_name: String,
        level: i32,
        #[serde(default)]
        levels: Vec<i32>,
        replace: bool,
        #[serde(default)]
        truncated: bool,
        rooms: Vec<crate::map::wire::MapRoomMsg>,
    },
    /// The answer to a `MapRoute` (to the asking client only): the room meant and the route
    /// there, or why there is none.
    MapRouteResult {
        world_index: usize,
        request_id: u64,
        #[serde(default)]
        to: String,
        #[serde(default)]
        room: Option<crate::map::wire::MapRoomMsg>,
        #[serde(default)]
        route: Vec<crate::map::wire::MapStepMsg>,
        #[serde(default)]
        error: Option<String>,
    },
    /// The answer to a `MapSearch` (to the asking client only).
    MapSearchResult { world_index: usize, request_id: u64, rooms: Vec<crate::map::wire::MapRoomBrief> },
    /// What this client's map panes show (client -> server; only to a server whose
    /// `InitialState.map` is true). Sent after every InitialState; an empty list = it can
    /// show a map, but none is open.
    MapWatch { views: Vec<crate::map::wire::MapViewReq> },
    /// A room picked on the map, or typed (client -> server): `to` is "#id" or a name. With
    /// `walk`, walk there; else just answer the route (`MapRouteResult`).
    MapRoute { world_index: usize, request_id: u64, to: String, walk: bool },
    /// Stop a world's walk (client -> server).
    MapStop { world_index: usize },
    /// Rooms by name (client -> server); answered with `MapSearchResult`.
    MapSearch { world_index: usize, request_id: u64, query: String },

    /// GMCP data received from MUD server (server -> client)
    GmcpData { world_index: usize, package: String, data: String },
    /// MSDP variable update from MUD server (server -> client)
    MsdpData { world_index: usize, variable: String, value: String },
    /// MCMP media action (server -> client, specialized for Client.Media.*)
    McmpMedia { world_index: usize, action: String, data: String, default_url: String },
    /// GMCP user toggle state changed (server -> client broadcast)
    GmcpUserToggled { world_index: usize, enabled: bool },
    /// ECHO masking state changed (server -> client broadcast; plan Phase 3, step 3.4 /
    /// finding 7): the MUD sent `IAC WILL ECHO` (`masked: true`) or `IAC WONT ECHO`
    /// (`masked: false`). Server-authoritative and never client-initiated, unlike
    /// `GmcpUserToggled` — there is no `ToggleWorldEcho` counterpart. See
    /// `App::handle_echo_mask_changed` and `WorldStateMsg::echo_masked` (the initial
    /// value a freshly connecting/resyncing client gets).
    EchoMaskChanged { world_index: usize, masked: bool },

    // Commands (client -> server)
    /// Toggle GMCP user-enabled for a world (client -> server)
    ToggleWorldGmcp { world_index: usize },
    /// Send GMCP message to MUD server (client -> server)
    SendGmcp { world_index: usize, package: String, data: String },
    /// Send MSDP message to MUD server (client -> server)
    SendMsdp { world_index: usize, variable: String, value: String },
    SendCommand { world_index: usize, command: String },
    /// Client -> server (TF-parity plan Job 22a/P2.7): the client pressed a key that
    /// `GlobalSettingsMsg::tf_bound_keys_json` told it is bound by a `/bind`/`-b`/`-B` or
    /// `key_<name>` macro on the server, so it should run there instead of the client's own
    /// built-in action for that key. `key` is the canonical name (`crate::keynames`
    /// grammar, e.g. `"Esc-x"`, `"^X^R"`); `kbnum` is the client's own pending numeric
    /// prefix, if any, mirrored into the server's TF engine for the duration of the bound
    /// command (tf-help #kbnum) and cleared afterward. The server resolves `key` the exact
    /// same way the console does (`chords::resolve_bound_command`: a `/bind` macro, then a
    /// `key_<name>` macro) and executes the result in this client's own context — output
    /// comes back like any typed command. A `key` with no such binding (stale client-side
    /// cache, race with an `/unbind`) is ignored silently, never an error.
    /// `input`: the client's input line and cursor when the key was pressed, which the
    /// binding's kb* functions read (TF's keyboard buffer). `None` from an older client.
    RunKeyBinding { key: String, #[serde(default)] kbnum: Option<i64>, #[serde(default)] input: Option<InputSnapshot> },
    SwitchWorld { world_index: usize },
    ConnectWorld { world_index: usize },
    /// Server -> client: a MUD world's TLS certificate no longer matches the
    /// trust-on-first-use pin recorded in ~/.clay/known_hosts.dat. The connection
    /// was blocked; the client should show old/new fingerprints and offer a
    /// "Trust new certificate" action that replies with TrustCertificate.
    CertMismatch { world_index: usize, host: String, old_fingerprint: String, new_fingerprint: String },
    /// Client -> server: user explicitly accepted a changed certificate after a
    /// CertMismatch warning. Server re-pins the fingerprint and reconnects.
    TrustCertificate { world_index: usize, host: String, new_fingerprint: String },
    DisconnectWorld { world_index: usize },
    DeleteWorld { world_index: usize },
    CreateWorld { name: String },
    /// Request to release pending lines (count = number to release, 0 = all)
    ReleasePending { world_index: usize, count: usize },
    /// Selective flush: release only highlighted pending lines, discard rest
    SelectiveFlush { world_index: usize },
    /// `previous_world_index` is the world the client is leaving, so its `marked_new`
    /// indicators can be cleared even after a reconnect (new `client_id`) that lost the
    /// server's `ws_client_worlds` tracking of the client's prior world. Optional/defaulted
    /// for wire compat with older clients that don't send it (falls back to the
    /// `ws_client_worlds` lookup).
    MarkWorldSeen {
        world_index: usize,
        #[serde(default)] previous_world_index: Option<usize>,
        /// The client's other views as of this switch, when they change with it - a split's
        /// focus moving between panes (`/split`), whose world just left is still on screen:
        /// applied before the world left is released, so neither pane's ▶ markers go.
        /// `None` (an older client, or no change): as they were.
        #[serde(default)] other_views: Option<Vec<usize>>,
    },
    /// The worlds this client also shows, in other windows on this one connection (the
    /// native GUI's `/window`s, which send nothing of their own): each counts as on screen
    /// (`App::ws_client_viewing`), and one newly listed is marked seen, as `MarkWorldSeen`
    /// would - without moving this client's own world. The whole list each time. Only to a
    /// server whose `InitialState.other_views` says it takes it: an older one logs
    /// `WS-BAD-MESSAGE` and closes the connection. Also a split's other pane (`/split`):
    /// the server claims ▶ for a world newly listed and releases one that leaves the list.
    /// `dims`: the size each listed world is shown at, which pages it for this client
    /// (`App::min_viewer_lines`) and sizes a shell world's PTY; empty from an older client.
    OtherViews { worlds: Vec<usize>, #[serde(default)] dims: Vec<ViewDims> },
    /// Update client's view state (world index and visible lines for more-mode calculation)
    /// `splits`: this client splits its own output (`/split`), so a `/split` the server runs
    /// for it (an action, a macro, a TF key binding) is sent back to it to do
    /// (`ExecuteLocalCommand`); an older client sends false.
    /// `links`: this client has a link mode of its own (`/links`), so a `/links` the server
    /// runs for it is sent back for it to do (`App::ws_links_is_the_clients`).
    /// `input_sync`: this client takes `InputEntered` (the shared input area): only such
    /// a client is sent it, as an older one would report every one it can't read.
    UpdateViewState { world_index: usize, visible_lines: usize, #[serde(default)] visible_columns: Option<usize>, #[serde(default)] splits: bool, #[serde(default)] links: bool, #[serde(default)] input_sync: bool },
    /// (both ways) A line entered in an input area (user request 2026-11-30: every
    /// interface's input area is the main instance's). A client sends it for each line it
    /// takes out of its input - one it answers itself (`/split`, `/window --grep`)
    /// included - when `InitialState.input_sync` says the server takes it; the server keeps
    /// it (`App::record_input_line`) and sends it to every client that said
    /// `UpdateViewState.input_sync`, the sender included, and the console master shows it.
    /// `origin` is the window that typed it: each ignores its own (a native `/window`
    /// shares its main window's connection, so the sender's other windows need it).
    /// `kept` is what stays above the next line (empty for a masked line); `history` is
    /// the line as its history recorded it (`None`: nothing - empty, masked, or a failed
    /// `^old^new`; a `^old^new` that matched records the line it made).
    InputEntered {
        origin: String,
        #[serde(default)] kept: String,
        #[serde(default)] history: Option<String>,
    },
    /// Update client's output dimensions (for NAWS - report smallest across all instances)
    UpdateDimensions { width: u16, height: u16 },
    RequestState,  // Request full state resync
    /// Request state for a specific world (client -> server, used when switching worlds)
    RequestWorldState { world_index: usize },
    /// Response with current state for a specific world (server -> client)
    WorldStateResponse {
        world_index: usize,
        pending_count: usize,    // Number of pending lines (more-mode)
        prompt: String,          // Current prompt
        scroll_offset: usize,    // Current scroll position
        /// Recent output lines (only lines received since client's last known state)
        recent_lines: Vec<TimestampedLine>,
        /// Highest seq this world currently owes a caught-up client — `World::
        /// deliverable_high_seq` (docs/design/PROTOCOL-ROADMAP.md Phase C). Clients send
        /// `RequestWorldState` on every world switch, which makes this the cheapest place to
        /// verify a world the user is about to *look at*: if the client's own contiguous
        /// frontier is below this, it has a hole and asks for a gap-fill on the spot rather
        /// than waiting up to two keepalive cycles for the periodic ack audit to notice.
        /// Switching to a world was previously the one moment nothing checked — `SwitchWorld`
        /// sends no content at all and the client renders purely from its local buffer.
        /// `serde(default)` so an older client that ignores the field is unaffected.
        #[serde(default)]
        deliverable_high_seq: u64,
    },

    // Settings updates (client -> server)
    UpdateWorldSettings {
        world_index: usize,
        name: String,
        hostname: String,
        port: String,
        user: String,
        password: String,
        use_ssl: bool,
        log_enabled: bool,
        encoding: String,
        auto_login: String,
        keep_alive_type: String,
        keep_alive_cmd: String,
        #[serde(default)]
        gmcp_packages: String,
        #[serde(default)]
        auto_reconnect_secs: String,
        /// Job 14 (plan Phase 4): per-world MSP (`!!SOUND(...)`/`!!MUSIC(...)`)
        /// enable toggle. `serde(default)` (to `false`) would silently turn MSP off
        /// for an older client that omits this field, so instead this defaults to
        /// the feature's own default-on posture via a dedicated function - an older
        /// client omitting this field must resolve to that, not `false`.
        #[serde(default = "default_msp_enabled")]
        msp_enabled: bool,
        /// Job 15 (plan Phase 4): per-world MCP (`#$#`-prefixed in-band protocol,
        /// `dns-org-mud-moo-simpleedit`) enable toggle. Same `serde(default)`
        /// reasoning as `msp_enabled` above.
        #[serde(default = "default_mcp_enabled")]
        mcp_enabled: bool,
        /// Per-world MCCP2 (telnet option 86) compression enable toggle. Same
        /// `serde(default)` reasoning as `msp_enabled` above - an older client
        /// omitting this field must resolve to `true` (compression accepted),
        /// not `serde(default)`'s implicit `false`.
        #[serde(default = "default_mccp2_enabled")]
        mccp2_enabled: bool,
        /// World type (`"mud"`/`"mud_timed_prompt"`/`"slack"`/`"discord"`, see
        /// `WorldType::name`/`from_name`). Empty means "not sent, leave unchanged" -
        /// an older client that predates world-type-selectable-everywhere must never
        /// silently convert a Slack/Discord world back to MUD just because it omitted
        /// this field. `App::update_world_settings` only applies it when non-empty.
        #[serde(default)]
        world_type: String,
        /// Mirrors `WorldSettings::prompt_wait_ms` - see its doc comment. Unlike
        /// `world_type` there is no "leave unchanged" sentinel for a number (0 is a
        /// real, valid wait), so an older client that omits this field resolves to
        /// `DEFAULT_PROMPT_WAIT_MS` (1000) via `default_prompt_wait_ms`, same
        /// reasoning as `msp_enabled` resolving to its feature default rather than
        /// `serde(default)`'s implicit zero value.
        #[serde(default = "default_prompt_wait_ms")]
        prompt_wait_ms: u64,
        /// TinyFugue world type (`WorldSettings::tf_type`). None - an older client that
        /// doesn't know the field - leaves it unchanged; Some("") clears it.
        #[serde(default)]
        tf_type: Option<String>,
        /// Slack/Discord credentials and destination fields (mirrors the matching
        /// `WorldSettings` fields). Tokens follow the password precedent: sent
        /// plaintext, never masked (`secret()`-encrypted only at rest in
        /// `persistence.rs`). Same "leave unchanged when omitted/empty" contract as
        /// `password` above - an older client (or a save that never touched these
        /// fields) must not wipe a configured Slack/Discord world's credentials.
        #[serde(default)]
        slack_token: String,
        #[serde(default)]
        slack_channel: String,
        #[serde(default)]
        slack_workspace: String,
        #[serde(default)]
        discord_token: String,
        #[serde(default)]
        discord_guild: String,
        #[serde(default)]
        discord_channel: String,
        #[serde(default)]
        discord_dm_user: String,
        /// Chat-world settings from a client that knows the overhauled model. When
        /// present it is authoritative for the non-secret fields (an empty string
        /// CLEARS - the legacy fields above can't express that), and carries the new
        /// fields. Absent (older client): the legacy fields apply as before.
        #[serde(default)]
        chat: Option<ChatSettingsUpdate>,
        /// A Custom keepalive's Gag checkbox and text (`WorldSettings::keep_alive_gag_enabled`,
        /// `keep_alive_gag`). None - an older client that doesn't know them - leaves them.
        #[serde(default)]
        keep_alive_gag_enabled: Option<bool>,
        #[serde(default)]
        keep_alive_gag: Option<String>,
        /// Edit World's Login Command (`WorldSettings::login_command`, lines joined by
        /// `\n`). None - an older client that doesn't know it - leaves it; empty clears it.
        #[serde(default)]
        login_command: Option<String>,
        /// Edit World's First Command (`WorldSettings::first_command`). None - an older
        /// client - leaves it; empty clears it.
        #[serde(default)]
        first_command: Option<String>,
        /// Auto Login Custom's Character String and Password String
        /// (`WorldSettings::login_user_match` / `login_password_match`). None - an older
        /// client - leaves them; empty clears them.
        #[serde(default)]
        login_user_match: Option<String>,
        #[serde(default)]
        login_password_match: Option<String>,
        /// Edit World's Status Panel (`WorldSettings::status_panel`). None - an older
        /// client, or an editor with no such switch - leaves it.
        #[serde(default)]
        status_panel: Option<bool>,
        /// Edit World's Pueblo (`WorldSettings::pueblo_enabled`). None - an older client, or
        /// an editor with no such switch - leaves it (never a plain bool: an older client's
        /// Save would then switch it back on).
        #[serde(default)]
        pueblo_enabled: Option<bool>,
        /// Edit World's ANSI Music (`WorldSettings::ansi_music`). None - an older client -
        /// leaves it unchanged.
        #[serde(default)]
        ansi_music: Option<bool>,
        /// Edit World's Walk Command (`WorldSettings::walk_command`). None - an older
        /// client - leaves it; empty clears it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        walk_command: Option<String>,
        /// Edit World's Hide for a shell world (`WorldSettings::hidden`). None - an older
        /// client, or an editor without the row - leaves it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hidden: Option<bool>,
        /// Edit World's Hide Input for a shell world (`WorldSettings::hide_input`). None -
        /// an older client, or an editor without the row - leaves it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hide_input: Option<bool>,
        /// Edit World's Start In for a shell world (`WorldSettings::start_in`). None - an
        /// older client, or an editor without the row - leaves it; empty clears it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_in: Option<String>,
    },
    /// World editor "Fetch": look up a chat world's servers/channels with the given
    /// (possibly unsaved) tokens. Empty token = use the stored one. Reply:
    /// `ChatLookupResult` to the requesting client only; the token is never echoed.
    ChatLookup {
        request_id: u64,
        world_index: usize,
        world_type: String,
        #[serde(default)]
        token: String,
        #[serde(default)]
        app_token: String,
        #[serde(default)]
        server: String,
    },
    ChatLookupResult {
        request_id: u64,
        world_index: usize,
        result: ChatDirectoryMsg,
    },
    UpdateGlobalSettings {
        more_mode_enabled: bool,
        spell_check_enabled: bool,
        #[serde(default)]
        temp_convert_enabled: bool,
        world_switch_mode: String,
        show_tags: bool,
        #[serde(default)]
        debug_enabled: bool,
        ansi_music_enabled: bool,
        console_theme: String,
        gui_theme: String,
        gui_transparency: f32,
        #[serde(default)]
        color_offset_percent: u8,
        #[serde(default)]
        wrapspace: u8,
        #[serde(default = "default_remote_initial_lines")]
        remote_initial_lines: u16,
        input_height: u16,
        /// The input's height for one kind of client - phone, tablet or desktop, the
        /// browser's device classes; the GUIs are desktops - 1 to 15 rows. `None` leaves
        /// the server's value as it is (an older client sends none). The console's is
        /// `input_height`.
        #[serde(default)]
        input_height_phone: Option<u16>,
        #[serde(default)]
        input_height_tablet: Option<u16>,
        #[serde(default)]
        input_height_desktop: Option<u16>,
        font_name: String,
        font_size: f32,
        web_font_size_phone: f32,
        web_font_size_tablet: f32,
        web_font_size_desktop: f32,
        #[serde(default = "default_web_font_weight")]
        web_font_weight: u16,
        #[serde(default = "default_web_font_line_height")]
        web_font_line_height: f32,
        #[serde(default)]
        web_font_letter_spacing: f32,
        #[serde(default)]
        web_font_word_spacing: f32,
        ws_allow_list: String,
        /// Read by nothing (the server is always TLS-capable, D8). Still sent, because a
        /// 1.7.0 server requires the field.
        #[serde(default)]
        web_secure: bool,
        http_enabled: bool,
        http_port: u16,
        #[serde(default = "default_web_path")]
        web_path: String,
        ws_cert_file: String,
        ws_key_file: String,
        #[serde(default)]
        ws_password: String,
        /// Ignored: the TLS proxy is always used (2026-12-03). Clients send back what the
        /// server last sent, so an older server, which still reads it, keeps its own.
        tls_proxy_enabled: bool,
        /// Ignored: Console Mouse is gone. Clients still send `true`, because an older
        /// server reads a missing field as off and would turn its console's mouse off.
        #[serde(default)]
        mouse_enabled: bool,
        #[serde(default)]
        zwj_enabled: bool,
        #[serde(default)]
        new_line_indicator: bool,
        /// The new-text marker's style (`NewIndicator` name: "none" | "character" |
        /// "background"). `None` (an older client) = read `new_line_indicator` instead.
        #[serde(default)]
        new_indicator: Option<String>,
        #[serde(default)]
        tts_mode: String,
        #[serde(default)]
        tts_speak_mode: String,
        /// The Kokoro voice (src/kokoro.rs); empty = unchanged (an older client).
        #[serde(default)]
        tts_voice: String,
        #[serde(default)]
        scrollback_enabled: bool,
        /// See `Settings::log_input_enabled`'s doc comment in main.rs.
        #[serde(default)]
        log_input_enabled: bool,
        /// `Settings::clear_input_on_send` (TF's `%cleardone`). `None` (an older client,
        /// which doesn't know it) = unchanged: a save from it must not reset the setting.
        #[serde(default)]
        clear_input_on_send: Option<bool>,
        /// `Settings::taskbar_alert`. `None` (an older client, the console, a browser that
        /// was never sent it) = unchanged.
        #[serde(default)]
        taskbar_alert: Option<bool>,
        /// `Settings::partial_magnify` as the switch an app from before the choice sends
        /// (`PartialMagnify::from_switch`). `None` (every other client, this app) = unchanged.
        #[serde(default)]
        partial_magnify: Option<bool>,
        /// `Settings::partial_magnify` by name (`interface_settings::PartialMagnify`), the
        /// Android app's; it wins over `partial_magnify`. `None` (every other client, an
        /// older app) = unchanged; an older server ignores it.
        #[serde(default)]
        partial_magnify_mode: Option<String>,
        /// This client's own AutoSize ("on"/"off"), under its interface key. `None` (an older
        /// client, one with none of its own, or a server before it) = unchanged.
        #[serde(default)]
        auto_size_profile: Option<InterfaceChoice>,
        #[serde(default = "default_keyboard_always_visible")]
        keyboard_always_visible: bool,
        #[serde(default)]
        tabs: String,
        #[serde(default)]
        icon_bar: String,
        /// Import Picture's host (`picture::PictureService` value). `None` (an older client,
        /// which doesn't know it) = unchanged: a save from it must not reset the setting.
        #[serde(default)]
        picture_host: Option<String>,
        /// The console's separator-bar style (`SeparatorStyle` name: "web" | "tinyfugue"):
        /// one global setting that every interface's Settings shows (user ruling
        /// 2026-10-27), though only a console's bar changes. `None` (an older client) =
        /// unchanged.
        #[serde(default)]
        separator_style: Option<String>,
        /// This client's own Text Reveal (src/reveal.rs): its interface key and the
        /// `TextReveal` name. `None` (an older client, or one that never changed it) =
        /// unchanged. The console's own is never on the wire.
        #[serde(default)]
        text_reveal_profile: Option<TextRevealProfile>,
        /// This client's own fonts: its program on its OS (src/font_profile.rs). `None` (an
        /// older client, or one that never changed a font) = unchanged.
        #[serde(default)]
        font_profile: Option<crate::font_profile::FontProfileUpdate>,
        /// This client's own text-to-speech, under its interface key (user request
        /// 2026-10-28: each interface its own, set only there). `None` (an older client,
        /// or one that didn't touch it) = unchanged. A client that names its interface at
        /// login has its legacy `tts_mode`/`tts_speak_mode`/`tts_voice` ignored: those are
        /// the console's own, which only an older client still edits.
        #[serde(default)]
        tts_profile: Option<TtsProfileUpdate>,
        /// This client's own tab location (`TabsMode` name), under its interface key (user
        /// ruling 2026-11-01). `None` (an older client, or a server before the split) =
        /// unchanged; such a client edits the shared `tabs` instead.
        #[serde(default)]
        tabs_profile: Option<InterfaceChoice>,
        /// This client's own Screen Reader mode ("on"/"off"), under its interface key.
        /// `None` (an older client, one with none of its own, or a server before the
        /// split) = unchanged.
        #[serde(default)]
        screen_reader_profile: Option<InterfaceChoice>,
        /// This client's own Color Offset (0-100, as text), under its interface key (user
        /// request 2026-12-02: each interface's screen differs). `None` (an older client,
        /// one with none of its own, or a server before the split) = unchanged; such a
        /// client edits the shared `color_offset_percent` instead.
        #[serde(default)]
        color_offset_profile: Option<InterfaceChoice>,
        /// "MUDs: Screen Reader" (`Settings::announce_screen_reader`), one global setting.
        /// `None` (an older client) = unchanged.
        #[serde(default)]
        announce_screen_reader: Option<bool>,
        /// Settings' Status Panel (`Settings::status_panel`), one setting for the instance.
        /// `None` (an older client) = unchanged.
        #[serde(default)]
        status_panel: Option<bool>,
        /// Ignored: "/update to newest" is gone (2026-12-03; `/update --newest` asks). Sent
        /// `None` (unchanged on an older server).
        #[serde(default)]
        update_newest: Option<bool>,
        /// Web Settings' SSH Pipe (`Settings::ssh_pipe`, src/sshpipe.rs), one setting for the
        /// instance. `None` (an older client, or one shown no switch) = unchanged.
        #[serde(default)]
        ssh_pipe: Option<bool>,
        /// Settings' Show Clock (`Settings::show_clock`, `interface_settings::ShowClock` by
        /// name: `off`, `on`, `custom:<format>`), one setting for the instance. `None` (an
        /// older client) = unchanged; a name the server can't parse (a bad format) is refused.
        #[serde(default)]
        show_clock: Option<String>,
        /// This client's own icon bar place (`IconBarPlace` name), under its interface key
        /// (user request 2026-11-04). `None` (an older client, one with none of its own, or
        /// a server before the split) = unchanged; such a client edits the shared `icon_bar`.
        #[serde(default)]
        icon_bar_profile: Option<InterfaceChoice>,
        /// Settings' " [All]" (Ctrl+click; user request 2026-12-03): the per-interface
        /// settings (`interface_settings::ALL` names) the sender's own value of is set for
        /// every interface (`App::apply_to_all_interfaces`). Empty (an older client, or none
        /// marked) = only the sender's own, as before; an older server ignores it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        apply_all: Vec<String>,
    },

    // Settings update confirmations (server -> client)
    WorldSettingsUpdated { world_index: usize, settings: WorldSettingsMsg, name: String },
    GlobalSettingsUpdated { settings: GlobalSettingsMsg, input_height: u16 },

    // Actions (triggers)
    ActionsUpdated { actions: Vec<Action> },
    /// `patterns_checked`: this client has already asked its user about a pattern that can
    /// never match ("Save Anyway"), so the server doesn't say it again in the output. False
    /// from an older client, which only the output tells.
    UpdateActions {
        actions: Vec<Action>,
        #[serde(default)]
        patterns_checked: bool,
    },
    /// The Action editor's Save, before it saves: would any of `action`'s patterns never
    /// match (client -> server; only to a server whose `InitialState.check_action` is true)?
    /// For the web pages: a browser can't judge a Rust regular expression. The native GUI
    /// and the consoles ask `actions::new_pattern_problems` themselves.
    CheckAction { request_id: u64, action: Action },
    /// The answer to `CheckAction`, to the asking client only (server -> client): a line for
    /// each such pattern, none when the action can simply be saved.
    ActionProblems { request_id: u64, problems: Vec<String> },
    /// The right-click's Translate: highlighted text to put into English (client -> server;
    /// only to a server whose `InitialState.translate` is true). `App::ws_translate`.
    TranslateText { request_id: u64, text: String },
    /// The answer to `TranslateText`, to the asking client only (server -> client): the
    /// English, or why there is none (`error`, else empty).
    TranslateResult { request_id: u64, text: String, error: String },

    // Ban list management
    /// Request current ban list (client -> server)
    BanListRequest,
    /// Current ban list (server -> client)
    /// Each entry is (ip, ban_type, reason); ban_type is always "banned" (a ban lasts until
    /// `/unban`, kept in bans.dat across restarts: `http::BanList::kept`)
    BanListResponse { bans: Vec<(String, String, String)> },
    /// Request to unban a host (client -> server)
    UnbanRequest { host: String },
    /// Result of unban request (server -> client)
    UnbanResult { success: bool, host: String, error: Option<String> },

    // World switching calculation (client -> server). `exclude`: worlds never to land on -
    // the other pane of the client's split (`/split`); an older server ignores it.
    CalculateNextWorld { current_index: usize, #[serde(default)] exclude: Vec<usize> },
    CalculatePrevWorld { current_index: usize, #[serde(default)] exclude: Vec<usize> },
    /// Find world with oldest pending output (for Escape+w)
    CalculateOldestPending { current_index: usize, #[serde(default)] exclude: Vec<usize> },
    // World switching response (server -> client)
    CalculatedWorld { index: Option<usize> },

    /// Spelling suggestions for a word (the spell_check action, Ctrl+Q) from the server's
    /// checker (`spell.rs`), for a client with none of its own (web, Android) - client -> server
    SpellSuggest { word: String },
    /// The answer, to the asking client only: whether `word` is spelled right, and up to six
    /// suggestions when it isn't (as the console's Ctrl+Q) - server -> client
    SpellSuggestions { word: String, valid: bool, suggestions: Vec<String> },

    /// Request connections list (/l command) - client -> server
    RequestConnectionsList,
    /// Connections list response - server -> client
    /// Lines are pre-formatted for display
    ConnectionsListResponse { lines: Vec<String> },

    /// Report a sequence mismatch detected by a remote client (client -> server)
    ReportSeqMismatch {
        world_index: usize,
        expected_seq_gt: u64,
        actual_seq: u64,
        line_text: String,
        source: String,  // "web", "gui", "console"
    },

    /// Report a duplicate ServerData detected by a remote client (client -> server)
    ReportDuplicate {
        world_index: usize,
        line_seq: u64,
        max_seq: u64,
        line_text: String,
        source: String,  // "web", "gui", "android", "console"
    },

    /// Report that a client recovered an out-of-order ServerData batch that overlapped a
    /// gap it had recorded, instead of treating it as a duplicate (client -> server). See
    /// app.js's insertLinesBySeq/findOverlappingSeqGap (D-Termux-lines investigation).
    ReportOutOfOrder {
        world_index: usize,
        line_seq: u64,
        recovered_count: usize,
        source: String,  // "web", "gui", "android", "console"
    },

    /// Report a hole in the delivered-seq stream that repeated gap-fill requests failed to
    /// close (client -> server, docs/design/PROTOCOL-ROADMAP.md Phase F). `[hole_start, hole_end]` is the
    /// run of seqs the client has never received and the server did not return when asked
    /// for them; the client gives up on that run at this point and advances its
    /// `contiguousFrontier` past it, so the pair is a permanent-loss record, not a retry
    /// request.
    ///
    /// This is the one failure mode neither existing audit can see. The server-side ack audit
    /// only knows the client is behind, not which seqs are unfillable, and the server-side
    /// broadcast ledger only proves the server *sent* them — a hole that opens in transit
    /// (a dropped frame, a full outbound channel, a socket blip on Android) is invisible to
    /// both. Logged as `SEQ-HOLE` in `~/.clay/remote.log` so a user's log alone shows how
    /// often output is genuinely being lost and where.
    ReportGap {
        world_index: usize,
        hole_start: u64,
        hole_end: u64,
        attempts: u32,
        source: String,  // "web", "gui", "android", "console"
    },

    /// A client reporting its own Android lifecycle transitions (onCreate / onNewIntent /
    /// onResume / onDestroy), logged server-side as `CLIENT-LIFECYCLE` in `~/.clay/remote.log`.
    ///
    /// Exists because the question "did the app resume, or did it rebuild itself?" is only
    /// answerable from the Android side, and the answer used to require `adb logcat` — which
    /// means it could not be answered at all on a phone the user isn't willing to plug in.
    /// Routing it over the WebSocket the client already holds puts the evidence in the
    /// *desktop's* log instead, where it can just be read.
    ///
    /// `event` is the transition ("onCreate", "onResume", ...); `detail` carries the state
    /// that distinguishes a resume from a restart — the Activity-creation count, and whether
    /// the local server / SSH tunnel were still running at that moment. Buffered client-side
    /// until the socket is up, because the most diagnostic event (onCreate, i.e. the Activity
    /// was rebuilt) necessarily happens before there is any connection to report it on.
    ReportClientLifecycle {
        event: String,
        detail: String,
        source: String,  // "android", "web", "gui"
    },

    // Remote instance handling (client -> server)
    /// Client declares its type on connection (affects output delivery)
    ClientTypeDeclaration { client_type: RemoteClientType },
    /// Request to cycle to next/previous world (master applies switching rules)
    CycleWorld { direction: String },  // "up" or "down"
    /// Request scrollback lines from master (console clients only)
    /// before_seq: oldest sequence number the client has (server sends lines with seq < before_seq)
    /// after_seq: newest sequence number the client already has (server sends lines with
    /// seq > after_seq) - used for the reconnect gap-fill path, where the client kept its
    /// buffer across the reconnect and only wants what accumulated while it was away.
    /// At most one of before_seq/after_seq should be set; before_seq takes precedence.
    /// request_id: client-chosen correlator, echoed back on the matching `ScrollbackLines`
    /// reply (seq-drift fix, docs/design/PROTOCOL-ROADMAP.md follow-on). `#[serde(default)]` so an old
    /// client omitting it is unaffected; the server just echoes back whatever it received
    /// (including nothing, via the `Option`'s own default).
    RequestScrollback {
        world_index: usize,
        count: usize,
        #[serde(default)] before_seq: Option<u64>,
        #[serde(default)] after_seq: Option<u64>,
        #[serde(default)] request_id: Option<u64>,
    },

    // Remote instance handling (server -> client)
    /// Batch of output lines for a world (initial or incremental)
    OutputLines {
        world_index: usize,
        lines: Vec<TimestampedLine>,
        is_initial: bool,  // True for initial load or world switch
    },
    /// Periodic pending count update (sent every 2 seconds when pending count changes)
    PendingCountUpdate { world_index: usize, count: usize },
    /// Response to RequestScrollback with historical lines. request_id echoes the
    /// originating `RequestScrollback.request_id` when the reply was solicited by one; the
    /// RESERVED value `Some(0)` marks a server-initiated UNPROMPTED resume replay (the
    /// `AuthRequest.resume` path, `App::handle_ws_auth_initial_state`) - see that path's
    /// callers. `None` means either an old server that predates this field, or (defensively)
    /// a reply the server couldn't correlate to any specific request.
    /// `clamped_by_pending` disambiguates the two very different reasons an `after_seq`
    /// gap-fill can come back short, which `backfill_complete: false` alone conflates:
    ///
    /// - **more history is available right now** — the client should immediately ask again;
    /// - **more is owed but withheld** behind this world's unreleased more-mode backlog
    ///   (`handle_request_scrollback`'s pending clamp) — asking again returns the identical
    ///   answer until the backlog releases.
    ///
    /// Without the distinction a client can only pick one wrong behaviour: re-request in a
    /// tight loop (a livelock the client-side no-progress guard then has to break, which
    /// clears `_gapFillPending` and so loses the `PendingReleased` re-drive the clamp
    /// depends on), or stop and never resume. With it, a clamped reply means "stop asking,
    /// stay armed". `backfill_complete` is deliberately left as-is when clamped (still
    /// `false`) so an older client's behaviour is unchanged by this field's arrival.
    ScrollbackLines { world_index: usize, lines: Vec<TimestampedLine>, #[serde(default)] backfill_complete: bool, #[serde(default)] clamped_by_pending: bool, #[serde(default)] request_id: Option<u64> },
    /// World switch result with appropriate initial data
    WorldSwitchResult {
        world_index: usize,
        world_name: String,
        pending_count: usize,
        paused: bool,
    },

    // Settings import (client -> local server): /import host[:port] downloads
    // settings.dat/theme.dat/keybindings.dat from another Clay instance and merges
    // them in (remote wins on conflicts). See plan `i-d-like-to-make-snuggly-rain.md`.
    /// Client -> local server: start an import from `addr`. Collected client-side because
    /// the password/auth-key must never be sent as a bounced /import command line.
    ImportSettings { addr: String, password: Option<String>, auth_key: Option<String>, allow_insecure: bool },
    /// Local server -> client: the target has no TLS and `allow_insecure` was false.
    /// Client should show an explicit "passwords will be sent unencrypted" confirmation
    /// and, if accepted, resend ImportSettings with allow_insecure: true.
    ImportNeedsInsecureConfirm { addr: String },
    /// Local server -> client: final outcome of an import attempt.
    ImportResult { success: bool, summary: String },
    /// Importer -> target, sent over the outbound connection opened for the import: request
    /// the target's settings/theme/keybindings with all secrets decrypted.
    RequestSettingsExport,
    /// Target -> importer: raw file contents (secrets decrypted; importer re-encrypts under
    /// its own local machine key before saving).
    SettingsExport { settings_dat: String, theme_dat: String, keybindings_dat: String },

    // Theme editor (client -> server)
    RequestThemeEditorState,
    UpdateThemeColors { theme_name: String, colors_json: String },
    AddTheme { name: String, copy_from: String },
    DeleteTheme { name: String },
    SaveThemeFile,
    /// Console separator-bar style ("tinyfugue" | "web"). Applied to the running TUI
    /// immediately; persisted to settings.dat by the SaveThemeFile that follows.
    UpdateSeparatorStyle { style: String },
    /// One of the separator bars (its key in `sepbar::INTERFACES`), as its items;
    /// persisted by the SaveThemeFile that follows. Sent only to a server whose
    /// `ThemeEditorState` had `separator_bar`.
    UpdateSeparatorBar { key: String, layout: Vec<String>, #[serde(default)] clock_on: bool },

    // Theme editor (server -> client)
    ThemeEditorState {
        themes_json: String,
        theme_names: Vec<String>,
        active_theme: String,
        /// Console separator-bar style ("tinyfugue" | "web"); lives in settings.dat,
        /// not theme.dat, but is edited from the theme editor.
        #[serde(default)]
        separator_style: String,
        /// The separator bars' editor (src/sepbar.rs); `None` from a server before it.
        #[serde(default)]
        separator_bar: Option<crate::sepbar::EditorState>,
    },
    ThemeFileSaved { success: bool, error: Option<String> },
    ThemeCssVarsUpdated { css_vars: String, colors_json: String },

    // Action editor standalone page (client -> server)
    RequestActionEditorState,

    // Action editor standalone page (server -> client)
    ActionEditorState { actions_json: String, world_names_json: String },

    // Keybind editor (client -> server)
    RequestKeybindEditorState,
    UpdateKeybindEditorBindings { bindings_json: String },
    SaveKeybindFile,
    ResetKeybindDefaults,

    // Keybind editor (server -> client)
    KeybindEditorState { bindings_json: String, defaults_json: String, actions_json: String },
    KeybindFileSaved { success: bool, error: Option<String> },

    // Keybindings update (server -> all clients)
    KeybindingsUpdated {
        bindings_json: String,
        /// As `GlobalSettingsMsg::shell_cycle_keys`.
        #[serde(default)]
        shell_cycle_keys: Option<Vec<String>>,
    },

    // Note editor — opens as its own native OS window (webview-GUI) or a
    // separate browser tab (web), not a shell-out or an in-page modal. See
    // NOTE_MODE handling in web/app.js and WvEvent::NoteWindow in
    // webview_gui.rs. Backed by the same world.settings.notes the console
    // TUI's split-screen /note editor already uses.
    // (client -> server)
    RequestNoteEditorState { world_index: usize },
    UpdateNote { world_index: usize, notes: String },

    // Note editor (server -> client)
    NoteEditorState { world_index: usize, world_name: String, notes: String },

    // Broadcast whenever a world's notes go from empty to non-empty or back
    // (console /note edits, or a GUI/web note-editor Save) — lets any client
    // viewing that world update its has_notes indicator live. Deliberately a
    // narrow, single-field message rather than reusing WorldSettingsUpdated:
    // WorldSettingsUpdated has no client handler today and always carries an
    // empty password, so writing its first handler risks clobbering the
    // world editor's locally-cached plaintext password.
    NotesChanged { world_index: usize, has_notes: bool },

    // MCP simpleedit (plan Job 15, `dns-org-mud-moo-simpleedit`): unlike the note
    // editor above, this is server-initiated — the MUD decides when an edit session
    // opens, so there is no matching Request* message. Reuses the note editor's own
    // DOM/CSS (the same #note-editor-view) but as an in-place overlay in the current
    // window rather than a separate window/tab (see app.js's enterMcpEditMode):
    // auto-opening a real new tab/window from a message handler with no user gesture
    // risks a popup blocker, and Android's WebView can't multi-window at all anyway
    // (see enterNoteMode's own doc comment for that constraint).
    // (server -> client)
    McpEditOpen { world_index: usize, reference: String, name: String, edit_type: String, content: String },
    // (client -> server) — reference and edit_type must be echoed back exactly as
    // received in McpEditOpen (kept stateless server-side rather than tracked per
    // open session); content is the user's edited text, untrusted and never
    // interpreted, only framed back into an MCP `-set` message (see
    // mcp::McpState::build_simpleedit_set).
    McpEditSet { world_index: usize, reference: String, edit_type: String, content: String },

    // `/note <file>` from a client: the file is on the main instance's machine (user ruling
    // 2026-10-16), so the server reads it and sends it to the client that asked, which
    // edits it in its note editor and sends it back. A client sends SaveFile only for a
    // FileEditorState it was sent - an older server never sends one, so it never gets a
    // SaveFile it can't parse.
    // (server -> client)
    FileEditorState { path: String, content: String },
    // (client -> server)
    SaveFile { path: String, content: String },
    // (server -> client) the answer to SaveFile.
    FileSaved { path: String, ok: bool, #[serde(default)] error: Option<String> },
    // (server -> client) an `/import` that ran on the server (an action, a macro): open the
    // Import dialog with the address filled in; the password is typed there, client-side.
    // A message of its own rather than a bounced `/import`: an older client sends a bounced
    // command it doesn't know back to the server, which would bounce it again.
    OpenImport { addr: String },
    // (client -> server) TF's expand_line key: `text` (the client's input line) with the
    // server's TF variables substituted, answered with SetInputBuffer. Sent only to a server
    // whose InitialState.expand_line says it takes it.
    ExpandLine { text: String },
    // (client -> server) Import Picture: one chunk of a picture for the server to upload to
    // its picture host (src/picture.rs). `data` is base64 of at most picture::CHUNK_BYTES;
    // chunks go in order from offset 0, the last one says so. Sent only to a server whose
    // InitialState.picture_upload says it takes it.
    PictureUpload { id: u64, name: String, size: u64, offset: u64, data: String, last: bool },
    // (client -> server) The user scrolled up past everything this client holds of a world:
    // the next `count` older lines, asked for only then (never at connect). Where the client
    // is comes from its own buffer: `archive_before`, from its oldest archive line, once it
    // holds any; otherwise `before_seq`/`before_ts` of its oldest live line. Answered with
    // HistoryLines: memory first, then the archive. Sent only to a server whose
    // InitialState.history_on_demand says it takes it.
    RequestHistory {
        world_index: usize,
        count: usize,
        request_id: u64,
        #[serde(default)] before_seq: Option<u64>,
        #[serde(default)] before_ts: Option<u64>,
        #[serde(default)] archive_before: Option<ArchiveCursor>,
    },
    // (server -> client) The answer to RequestHistory, its position echoed so a client can
    // tell whether it still continues the buffer it holds. `lines` are live lines older than
    // `before_seq` (real seqs, oldest first); `archive` is older still, from scrollback.db
    // (oldest first, no protocol seq: an archive line must never take part in seq
    // tracking). `done`: nothing older exists.
    HistoryLines {
        world_index: usize,
        request_id: u64,
        #[serde(default)] before_seq: Option<u64>,
        #[serde(default)] archive_before: Option<ArchiveCursor>,
        #[serde(default)] lines: Vec<TimestampedLine>,
        #[serde(default)] archive: Vec<ArchiveLine>,
        #[serde(default)] done: bool,
    },
    // (client -> server) `clay --grep=host -D`: the archive's lines matching `regex`
    // (case-insensitive, matched against the line without its escape codes), of `world` or
    // of every world, each world Clay holds cut at its oldest live line as /recall -D cuts
    // it, so nothing the client also gets from RequestScrollback comes twice. Answered with
    // GrepArchiveLines. Sent only to a server whose InitialState.grep_archive says it takes it.
    GrepArchive {
        request_id: u64,
        #[serde(default)] world: Option<String>,
        regex: String,
        /// `clay --grep -o`: match and send the MUD's own text of a line a `/substitute`
        /// rewrote. A 1.7.38 server ignores it and matches the text as shown.
        #[serde(default, skip_serializing_if = "is_false")] original: bool,
    },
    // (client -> server) `clay --grep=host`: the live lines matching `regex` (as GrepArchive
    // matches), of `world` or of every world - each world's `output_lines` but the Activity
    // world's, from the MUD, none paged in from the archive: what InitialState and
    // RequestScrollback would have given the client to match itself. Answered with
    // GrepArchiveLines (this `request_id`), each world's lines in buffer order. Sent only to a
    // server whose InitialState.grep_live says it takes it.
    GrepLive {
        request_id: u64,
        #[serde(default)] world: Option<String>,
        regex: String,
        /// `clay --grep -o`: match and send the MUD's own text of a line a `/substitute`
        /// rewrote.
        #[serde(default, skip_serializing_if = "is_false")] original: bool,
    },
    // (server -> client) A part of the answer to GrepArchive (or GrepLive), oldest first
    // within a world; the last has `done`. `error`: no archive to search (the client still searches the live
    // lines).
    GrepArchiveLines {
        request_id: u64,
        #[serde(default)] lines: Vec<GrepArchiveHit>,
        #[serde(default)] done: bool,
        #[serde(default)] error: Option<String>,
    },
    // (server -> client) This many bytes of upload `id` have arrived (one per chunk; the
    // client keeps picture::ACK_WINDOW chunks unacknowledged).
    PictureUploadAck { id: u64, received: u64 },
    // (server -> client) Upload `id` is done: the link (shortened when the setting says),
    // or why not.
    PictureUploaded {
        id: u64,
        #[serde(default)] url: Option<String>,
        #[serde(default)] error: Option<String>,
    },
    // (server -> client) What a TF command this client ran (`/input`, `/grab`, `/dokey`,
    // the kb* functions) does to ITS input line, in order - as the console applies them to
    // its own. They used to be queued for the console, which applied them on its next
    // command: a web user's /grab edited the console's input line.
    InputOps { ops: Vec<InputOp> },
    // (server -> client) TF's /xtitle run by this client: its window's (or terminal's) title.
    SetTitle { title: String },
    // (server -> client) TF's /limit, /unlimit, /relimit run by this client: its own output
    // filter (F4). `action`: "apply", "clear" or "reapply"; `style`: TF's match style name.
    LimitOp {
        action: String,
        #[serde(default)] pattern: String,
        #[serde(default)] invert: bool,
        #[serde(default)] attrs_only: bool,
        #[serde(default)] style: String,
    },

    // Keepalive
    Ping,
    Pong,

    // Liveness check for /remote command (server -> client -> server)
    PingCheck { nonce: u64 },
    /// PongCheck also piggybacks the client's per-world delivery ack: `acked` is
    /// (world_index, last_contiguous_seq) for each world the client has received
    /// `ServerData` for, i.e. the highest seq such that every seq up to and including
    /// it has been seen with no gap. Lets the server replay exactly the missing range
    /// on reconnect instead of the client guessing. Live: `App::audit_client_acks`
    /// feeds this into `WebSocketServer::evaluate_ack_audit` on every keepalive and
    /// fires `ResyncRequired` below when a client is stalled (docs/design/PROTOCOL-ROADMAP.md).
    PongCheck { nonce: u64, #[serde(default)] acked: Vec<(usize, u64)> },

    /// Server -> client: this world's stream has a gap the server can't (or won't)
    /// silently patch — e.g. the client's outbound queue overflowed and messages were
    /// dropped (see docs/design/PROTOCOL-ROADMAP.md Step 3). `from_seq` is the seq the client
    /// should request via `RequestScrollback { after_seq: Some(from_seq), .. }` to
    /// resync. Live: sent by `App::audit_client_acks` above and handled by both the
    /// web client and the SSH remote console (`App::handle_remote_ws_message`).
    ResyncRequired { world_index: usize, from_seq: u64 },

    // ---- Server-push scrollback download (docs/design/PROTOCOL-ROADMAP.md Phase J) ----
    //
    // Replaces the client-pull backfill pump. The client reports, per world, the highest seq
    // below which it has NO gaps; the server pushes history newest-first until it reaches
    // that seq, spends the Remote Lines budget, or runs off the bottom of its buffer.
    // Completeness becomes the server's job, which is the whole point: eight phases of
    // patching the pull design failed because the client owned it and its bookkeeping kept
    // getting corrupted.
    //
    // NOTE for `message_world_index`: none of these three carry a single `world_index` and
    // none of them must ever appear there. See the comment at that function.
    /// Client -> server. Sent once per connection, AFTER `InitialState` has been applied.
    ///
    /// Deliberately NOT folded into `AuthRequest.resume`, and deliberately keyed by world
    /// NAME rather than array index. `AuthRequest` is sent *before* `InitialState`, so at
    /// that point a cold-started client has an empty `worlds` array and reports nothing at
    /// all (re-downloading history it already holds in its local cache), while a reconnecting
    /// client reports indices taken from the *previous* `InitialState` — which silently land
    /// on the wrong worlds if the world list changed meanwhile.
    ///
    /// `complete` is the explicit done-signal: `true` means "that is the entire list; for any
    /// world absent from it, I hold nothing". A client with many worlds may send several with
    /// `complete: false` and one final `complete: true`; the server accumulates.
    ScrollbackSyncRequest {
        worlds: Vec<ScrollbackClientWorld>,
        complete: bool,
        /// Client viewport height, for the screenful+10 first batch. Carried here rather
        /// than read from `WsClientInfo.viewport_height` because `UpdateViewState` arrives
        /// *after* `InitialState`, so the stored value is still the default 24 at the moment
        /// the first batch is planned.
        #[serde(default)]
        viewport_lines: usize,
        /// Client can decompress a zlib-deflated binary `ScrollbackBatch` frame. Set after
        /// feature-detecting `DecompressionStream`; when false the server sends batches as
        /// ordinary text frames.
        #[serde(default)]
        accepts_deflate: bool,
        /// Protocol generation, 1 today.
        #[serde(default)]
        version: u32,
    },
    /// Client -> server. Acknowledges one delivered cycle and asks for the next. One
    /// continue advances EVERY world, because a batch is a cycle across all worlds rather
    /// than one world's chunk — with 20 worlds, per-world ack-gating would cost 20 round
    /// trips per cycle instead of one.
    ScrollbackContinue { batch_id: u64 },

    /// Server -> client. One cycle's worth of history, covering every world still being
    /// filled. The server waits for the matching `ScrollbackContinue` before sending the
    /// next, and times send->continue on its own clock to decide whether to ramp up or back
    /// off (a client-supplied timestamp would measure clock skew, not transfer duration).
    ScrollbackBatch {
        batch_id: u64,
        worlds: Vec<ScrollbackWorldBatch>,
        /// Worlds that finished during this cycle.
        done: Vec<ScrollbackWorldDone>,
        /// Every world is finished: the client hides its progress badge and sends no further
        /// `ScrollbackContinue`.
        complete: bool,
    },

    // ----- Shell worlds (see src/shell) -----
    /// Server -> client. A shell world's screen, as rows of ANSI text. `base_frame: None`
    /// is a full frame (every row); `Some(n)` is a delta of only the changed rows, valid
    /// only against the client's frame `n` - a client holding another frame drops it and
    /// sends `RequestWorldState`. Sent only to clients viewing this world.
    ShellScreen {
        world_index: usize,
        frame: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_frame: Option<u64>,
        cols: u16,
        rows: u16,
        /// `(row, text)` for the rows in this frame.
        lines: Vec<(u16, String)>,
        cursor: ShellCursorMsg,
        mode: ShellModeMsg,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        bell: bool,
        #[serde(default = "default_true", skip_serializing_if = "is_true")]
        live: bool,
    },
    /// Client -> server. A key, typed/pasted text, or both, for a shell world's program.
    ShellInput {
        world_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<ShellKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        paste: bool,
    },
    /// Client -> server. A mouse event over a shell world's grid. The server decides what,
    /// if anything, the program receives (`shell::keys::mouse`). `kind`: down/up/drag/move/
    /// wheel_up/wheel_down; `button`: 0 left, 1 middle, 2 right.
    ShellMouse {
        world_index: usize,
        kind: String,
        #[serde(default)]
        button: u8,
        col: u16,
        row: u16,
        #[serde(default, skip_serializing_if = "is_false")]
        ctrl: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        alt: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        shift: bool,
    },
}

/// A key for a shell world's program: a name plus modifier bits. The name is a single
/// printable character, or one of Enter, Tab, Backspace, Delete, Insert, Escape, Up, Down,
/// Left, Right, Home, End, PageUp, PageDown, F1..F12. The server encodes it
/// (`shell::keys::encode`); no client has an encoder of its own.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct ShellKey {
    pub key: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
}

/// A shell world's cursor, for the client to draw.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ShellCursorMsg {
    pub col: u16,
    pub row: u16,
    /// 0 block, 1 underline, 2 beam, 3 hollow block.
    #[serde(default)]
    pub shape: u8,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub blink: bool,
}

/// A shell world's emulator modes, as a client and the key encoder need them.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ShellModeMsg {
    #[serde(default)]
    pub mouse_click: bool,
    #[serde(default)]
    pub mouse_drag: bool,
    #[serde(default)]
    pub mouse_motion: bool,
    #[serde(default)]
    pub sgr_mouse: bool,
    #[serde(default)]
    pub utf8_mouse: bool,
    #[serde(default)]
    pub alt_screen: bool,
    #[serde(default)]
    pub bracketed_paste: bool,
    #[serde(default)]
    pub app_cursor: bool,
    #[serde(default)]
    pub app_keypad: bool,
    #[serde(default)]
    pub alternate_scroll: bool,
}

/// A shell world's screen inside `WorldStateMsg` (and so `InitialState`): a full snapshot
/// a client starts from. A live screen is kept up to date by `ShellScreen` deltas.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ShellScreenMsg {
    pub frame: u64,
    pub cols: u16,
    pub rows: u16,
    /// Every row, in order.
    pub lines: Vec<String>,
    pub cursor: ShellCursorMsg,
    pub mode: ShellModeMsg,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default = "default_true")]
    pub live: bool,
}

/// One world's entry in a client's `ScrollbackSyncRequest`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ScrollbackClientWorld {
    /// World name, not index — see `ScrollbackSyncRequest`'s doc comment.
    pub name: String,
    /// "Don't send me anything at or below this." `None` = the client holds nothing for this
    /// world and wants a full download.
    ///
    /// This is a genuine "everything below here is gapless" claim, which the client can only
    /// make because a completed download collapses its delivered-seq record to a single range
    /// anchored at 0. A frontier derived from an un-collapsed record would be the *top of
    /// whatever contiguous run it happens to hold* — on a cold start, the tail slice from
    /// `InitialState` — and reporting that would make the server stop immediately and
    /// download nothing.
    #[serde(default)]
    pub gapless_seq: Option<u64>,
    /// Bottom/top of the contiguous run the client already holds above `gapless_seq`, so the
    /// server can skip re-sending what `InitialState` (or the client's local cache) just
    /// handed it. Both `None` degenerates to the plain `(world, gapless_seq)` behaviour.
    #[serde(default)]
    pub held_from: Option<u64>,
    #[serde(default)]
    pub held_to: Option<u64>,
}

/// One world's slice of a `ScrollbackBatch`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ScrollbackWorldBatch {
    /// Valid at send time; the client resolves by `world_name` and treats this as a hint,
    /// since an index can be retargeted by a world being added or removed mid-download.
    pub world_index: usize,
    pub world_name: String,
    /// ASCENDING by seq *within* a batch, so the client's existing seq-ordered insert works
    /// unchanged. Successive batches walk DOWNWARD: every seq in batch N+1 is strictly below
    /// every seq in batch N for the same world.
    pub lines: Vec<TimestampedLine>,
    /// Progress numerator/denominator, both server-computed. `planned_total` is the exact
    /// number of lines the server intends to send for this world, fixed at plan time — not
    /// `newest_seq - gapless_seq`, which overcounts, because seq ranges legitimately contain
    /// holes (a selective flush discards pending lines whose seqs were already allocated) and
    /// a badge built on it would stall short of 100% and never hide.
    pub delivered: usize,
    pub planned_total: usize,
}

/// Terminal marker for one world's download. The client raises its gapless seq ONLY on
/// receiving this — never on "I stopped receiving lines", which is indistinguishable from a
/// stalled or truncated download and is precisely how the historical frontier-poisoning bugs
/// happened.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ScrollbackWorldDone {
    pub world_index: usize,
    pub world_name: String,
    pub reason: ScrollbackDoneReason,
    /// Highest seq delivered during THIS download. The client collapses its delivered-seq
    /// record to `[0, high_seq]`, which is what makes its next `gapless_seq` claim true by
    /// declaration. `None` = nothing was delivered.
    pub high_seq: Option<u64>,
    /// Lowest seq delivered during this download.
    pub low_seq: Option<u64>,
    /// The oldest seq the server still holds in `output_lines` for this world. Without it, a
    /// client whose `gapless_seq` is 500 against a server buffer starting at 3000 can never
    /// advance its frontier past the unreachable 501..2999 hole, and re-requests that same
    /// range on every reconnect forever. With it, the client closes the hole and moves on.
    pub oldest_available_seq: Option<u64>,
    /// The stop point chosen at plan time. If this is BELOW the client's reported
    /// `gapless_seq`, the world's seq space was reset underneath it (a lost `settings.dat`,
    /// a recreated world) and the client must drop its record rather than trust seqs from a
    /// previous epoch.
    pub plan_high_seq: u64,
}

/// Why a world's download stopped.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum ScrollbackDoneReason {
    /// Reached the client's `gapless_seq` — it already has everything below.
    ReachedClientSeq,
    /// Spent the "Remote Lines" budget.
    HitLineLimit,
    /// Ran off the bottom of `output_lines`; see `oldest_available_seq`.
    BufferExhausted,
    /// Cancelled: continue timed out twice, the world was flushed or removed, or the client
    /// went away. Nothing is corrupt — the client never raised its gapless seq.
    Aborted,
    /// This server mode can't serve a seq-driven download. Multiuser emits `seq: 0` on every
    /// line, so there is nothing to walk; answering immediately stops the client's progress
    /// badge hanging forever waiting on a batch that will never come.
    Unsupported,
}

/// Where a client's history reaches into the archive: its oldest archive line's durable
/// sequence (`None` for a row read by timestamp) and time.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveCursor {
    #[serde(default)]
    pub wseq: Option<i64>,
    pub ts_ms: i64,
}

/// A line read from the scrollback.db archive for a client (`HistoryLines.archive`). It has
/// no protocol `seq` on purpose: see `HistoryLines`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ArchiveLine {
    pub text: String,
    pub ts_ms: i64,
    #[serde(default)]
    pub wseq: Option<i64>,
    #[serde(default)]
    pub gagged: bool,
    /// The MUD's own text of a line a `/substitute` rewrote, shown under F2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
}

/// One archive line that matched a `GrepArchive` (`GrepArchiveLines.lines`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GrepArchiveHit {
    pub world: String,
    pub ts_ms: i64,
    pub text: String,
}

/// A line of output with timestamp
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TimestampedLine {
    pub text: String,
    pub ts: u64, // seconds since Unix epoch
    #[serde(default)]
    pub gagged: bool, // true if line was gagged by an action (only shown with F2/show_tags)
    #[serde(default = "default_true")]
    pub from_server: bool, // true if from MUD server, false if client-generated
    #[serde(default)]
    pub seq: u64, // Unique sequential number within the world (for debugging)
    #[serde(default)]
    pub highlight_color: Option<String>, // Optional highlight color from /highlight action command
    #[serde(default)]
    pub from_archive: bool, // true if line was loaded from the scrollback.db archive
    /// Mirrors `OutputLine::archive_sourced` — a `/recall -D` result: archived *text*
    /// delivered as an ordinary live line. Display-only (draws 🛢️ instead of ✨).
    /// Deliberately NOT folded into `from_archive` on the wire: a `from_archive` line is
    /// one no client is ever sent (the pre-1.5.23 servers that sent them poisoned client
    /// buffers).
    #[serde(default)]
    pub archive_sourced: bool,
    /// Mirrors `OutputLine::viewed` — see its doc comment in main.rs. Carried on the wire so a
    /// client hydrating from InitialState/ScrollbackLines knows which lines are still
    /// unclaimed. `serde(default)` = false, matching an older peer that doesn't send it.
    #[serde(default)]
    pub viewed: bool,
    /// Mirrors `OutputLine::display_id` — the client that owns this line's ▶ marker. A client
    /// draws ▶ iff this equals its own id (`ServerHello.client_id`). `serde(default)` = None,
    /// so an older peer simply never shows a marker rather than showing a wrong one.
    #[serde(default)]
    pub display_id: Option<u64>,
    /// Mirrors `OutputLine::original`: the MUD's own text of a line a `/substitute`
    /// rewrote, shown under F2 in place of `text`. Omitted when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
}

impl TimestampedLine {
    /// The wire form of a stored line. **Use this rather than building the struct by hand.**
    ///
    /// Every field here has to match what the same line looks like when it arrives by any
    /// other route, because a client dedups and reasons across all of them. Hand-built
    /// copies did not: the five scrollback/world-state sites in `main.rs` passed
    /// `viewed: false, display_id: None` (placeholders from when Phase D added the fields)
    /// while `build_initial_output_lines` passed the real values, and only that one stripped
    /// `\r`.
    ///
    /// The `viewed: false` was user-visible. A world switch backfills, the backfilled lines
    /// claim to be unviewed, so `claimUnviewedLocally()` takes ▶ ownership of all of them and
    /// the whole screenful lights up — then the server's authoritative `ClaimedNew` claims
    /// nothing (it has them viewed) and the markers vanish a round trip later. Only on the
    /// *first* switch to a world, because the optimistic claim sets `viewed = true` on the
    /// client's own copies as it goes.
    ///
    /// `display_id: None` was the other half: a line this client genuinely owns arrives with
    /// its marker stripped, so real ▶ markers go missing depending on how the line was
    /// delivered.
    pub(crate) fn from_output_line(line: &crate::OutputLine) -> Self {
        TimestampedLine {
            // Prefix-free, same as live ServerData broadcasts - the "✨ " client-line marker
            // is added at display time only. None for what the user typed.
            text: line.wire_text(),
            ts: line.timestamp
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            gagged: line.gagged,
            from_server: line.from_server,
            seq: line.seq,
            highlight_color: line.highlight_color.clone(),
            from_archive: line.from_archive,
            archive_sourced: line.archive_sourced,
            viewed: line.viewed,
            display_id: line.display_id,
            // As `text`: never for what the user typed (never rewritten anyway).
            original: line.wire_original(),
        }
    }
}

/// World state for WebSocket protocol
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WorldStateMsg {
    pub index: usize,
    pub name: String,
    pub connected: bool,
    pub output_lines: Vec<String>,
    pub pending_lines: Vec<String>,
    pub scroll_offset: usize,
    pub paused: bool,
    pub prompt: String,
    pub unseen_lines: usize,
    pub settings: WorldSettingsMsg,
    // Timing info (seconds since event, None if never)
    pub last_send_secs: Option<u64>,
    pub last_recv_secs: Option<u64>,
    pub last_nop_secs: Option<u64>,
    /// How long the world has been connected (`None`: it isn't, or an older server).
    #[serde(default)]
    pub connected_secs: Option<u64>,
    /// Connected over TLS.
    #[serde(default)]
    pub secure: bool,
    pub keep_alive_type: String,
    // Timestamped versions of output/pending lines (optional for backward compat)
    #[serde(default)]
    pub output_lines_ts: Vec<TimestampedLine>,
    #[serde(default)]
    pub pending_lines_ts: Vec<TimestampedLine>,
    // Whether splash screen is being shown (for centering)
    #[serde(default)]
    pub showing_splash: bool,
    // Whether world has ever connected (for separator bar display)
    #[serde(default)]
    pub was_connected: bool,
    // Whether the connection uses a TLS proxy
    #[serde(default)]
    pub is_proxy: bool,
    // Whether GMCP user processing is enabled (F9 toggle)
    #[serde(default)]
    pub gmcp_user_enabled: bool,
    /// ECHO masking state (plan Phase 3, step 3.4 / finding 7): the MUD sent `IAC WILL
    /// ECHO` and this world's input should render masked. Initial value for a
    /// connecting/resyncing client; live changes arrive via `WsMessage::EchoMaskChanged`.
    /// `#[serde(default)]` so an older cached/serialized `WorldStateMsg` (or a peer that
    /// predates this field) deserializes to `false`, never a hard error.
    #[serde(default)]
    pub echo_masked: bool,
    // Total number of output lines on the server (for lazy backfill)
    #[serde(default)]
    pub total_output_lines: usize,
    // Total number of VISIBLE (non-gagged) output lines on the server - the download budget
    // (Remote Lines) is spent only on visible lines, so the client needs this (not
    // total_output_lines, which includes gagged lines it can't see) to know how much visible
    // history genuinely remains to fetch. `Option`, not a bare `usize`: 0 is a real value (a
    // world with no visible lines yet), so "field absent" (an older server that predates this)
    // must stay distinguishable from "genuinely zero" - the same reasoning `end_seq` uses.
    // app.js falls back to total_output_lines when this is `None`.
    #[serde(default)]
    pub total_visible_lines: Option<usize>,
    // Number of pending lines on the server (for More indicator on connect)
    #[serde(default)]
    pub pending_count: usize,
    /// The server-authoritative "highest seq issued so far this process" counter
    /// (`World::next_seq`) at connect/reconnect time. Lets a reconnecting client detect a
    /// server restart: seq counters reset to 0 on every fresh process start (only the
    /// hot-reload state file persists them across a `/reload`, not a real restart), so if a
    /// client's cached/in-memory buffer for this world claims a max seq >= this value, that
    /// buffer predates the current server session and must not be trusted for dedup/hydration
    /// (see the InitialState handler in app.js). A value of zero is a legitimate real value
    /// for a freshly-created world, so this is unconditionally serialized like `seq`/`ts`
    /// elsewhere in this file, not trimmed via `skip_serializing_if`.
    #[serde(default)]
    pub next_seq: u64,
    /// Identifies this world's sequence-number space (`World::seq_epoch`). A client caches
    /// this alongside the buffer and discards that buffer whenever the value it stored does
    /// not match the one here — its seqs then refer to a space that no longer exists.
    ///
    /// This supersedes the `next_seq` comparison above, which is arithmetic and therefore
    /// defeatable: the counter can move back above a stale cached high-water mark (ordinary
    /// output, or an archive load fabricating seqs) and the check falls silent while the
    /// cache is still poisoned. Equality against a random id has no such hole.
    ///
    /// `0` means "this peer does not speak epochs" — an older server, or multiuser, whose
    /// seqs are all hardcoded to 0 anyway. A client must treat 0 as "unknown" and fall back
    /// to the older heuristic rather than comparing it as a real epoch. `serde(default)` gives
    /// exactly that against a server predating this field.
    #[serde(default)]
    pub seq_epoch: u64,
    /// Status display data for this world at connect/resync time (mud-status-display.md
    /// Job 2), so a client shows stats immediately instead of waiting for the next
    /// `WsMessage::StatsUpdate` - which, coalesced to ~150ms (plan D4), could otherwise
    /// leave a freshly (re)connected client showing nothing for a world that already has
    /// data. Always the world's full current `WorldStats::entries()` (or empty, per plan
    /// D1 - a world with no status data at all). `#[serde(default)]` so a peer predating
    /// this field (or a message built before it, e.g. `create_world`'s brand-new-world
    /// literal) deserializes to an empty `Vec` rather than failing to parse - "no stats",
    /// same as every other field this pattern covers.
    #[serde(default)]
    pub stats: Vec<crate::stats::StatEntry>,
    /// Where the user is on this world's map (src/map), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<crate::map::wire::MapStateMsg>,
    /// A shell world's screen (see src/shell); `None` for every other world type, and for
    /// a shell world not connected. Carried in `InitialState` and on reconnect so a client
    /// starts from the full screen before deltas arrive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<ShellScreenMsg>,
    /// The seqs of every line in this world whose ▶ belongs to the client this
    /// `InitialState` is for (`OutputLine::display_id == your_display_id`), sent or not. A
    /// client keeps its own copy of the lines across a reconnect and in its disk cache, and
    /// that copy's markers can be stale - released while it was away, or cached before a
    /// release. A stale marker could never be cleared (leaving a world releases only what
    /// the server holds), so the client sets its markers from this list. `None` from a
    /// server before the field, and where nobody owns markers (multiuser, `WorldAdded`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_new_seqs: Option<Vec<u64>>,
    /// The Activity world (`World::is_activity`): every world's new lines, each after its
    /// world's name. A client hides it from its world lists, never holds it in more-mode or
    /// alerts from it, and names it with `act` too. Absent from an older server, which has
    /// none; an older client shows it as an ordinary unconnected world.
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_activity: bool,
}

/// Chat-world settings in `UpdateWorldSettings` (see its `chat` field).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ChatSettingsUpdate {
    #[serde(default)]
    pub discord_guild: String,
    #[serde(default)]
    pub discord_channel: String,
    #[serde(default)]
    pub discord_channels: String,
    #[serde(default)]
    pub slack_channel: String,
    #[serde(default)]
    pub slack_channels: String,
    #[serde(default)]
    pub slack_workspace: String,
    /// Secret: empty = leave unchanged (same as the tokens in the legacy fields).
    #[serde(default)]
    pub slack_app_token: String,
}

/// One entry in a Fetch result list. `value` is what the editor writes into the
/// text field when picked (`name (id)`, see `chat::spec::picker_value`).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ChatPickItem {
    pub id: String,
    pub name: String,
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub can_send: Option<bool>,
}

/// Result of a world editor Fetch (`chat::discord::lookup` / `chat::slack::lookup`).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ChatDirectoryMsg {
    pub ok: bool,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub bot_name: String,
    /// Discord: an OAuth2 link that adds the bot to a server with the permissions
    /// Clay needs. http(s) only; clients must still escape it.
    #[serde(default)]
    pub invite_url: String,
    #[serde(default)]
    pub servers: Vec<ChatPickItem>,
    /// The `value` of the server the channel list belongs to.
    #[serde(default)]
    pub selected_server: String,
    #[serde(default)]
    pub channels: Vec<ChatPickItem>,
    #[serde(default)]
    pub users: Vec<ChatPickItem>,
}

/// World settings for WebSocket protocol
/// Password is sent as plaintext to authenticated clients (stored encrypted in .dat file).
/// has_password mirrors whether the password field is non-empty.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WorldSettingsMsg {
    pub hostname: String,
    pub port: String,
    pub user: String,
    #[serde(default)]
    pub password: String,  // Empty from server; encrypted when client sends updates
    pub use_ssl: bool,
    pub log_enabled: bool,
    pub encoding: String,
    pub auto_connect_type: String,
    pub keep_alive_type: String,
    pub keep_alive_cmd: String,
    #[serde(default)]
    pub gmcp_packages: String,
    #[serde(default)]
    pub has_password: bool,  // True if a password is configured (password field is empty)
    #[serde(default)]
    pub auto_reconnect_secs: String,
    /// Mirrors whether world.settings.notes is non-empty, same idea as
    /// has_password — the note text itself is never sent here (see
    /// NoteEditorState, fetched on demand when the note editor opens).
    #[serde(default)]
    pub has_notes: bool,
    /// Job 14 (plan Phase 4): mirrors `WorldSettings::msp_enabled` so the
    /// web/GUI world editor shows the real per-world value instead of
    /// always defaulting on. See `default_msp_enabled` for why an older
    /// peer's omitted field resolves to `true`, not `serde(default)`'s
    /// `false`.
    #[serde(default = "default_msp_enabled")]
    pub msp_enabled: bool,
    /// Job 15 (plan Phase 4, finding-parallel to `msp_enabled` above): mirrors
    /// `WorldSettings::mcp_enabled` so the web/GUI world editor shows the real
    /// per-world value instead of always defaulting on.
    #[serde(default = "default_mcp_enabled")]
    pub mcp_enabled: bool,
    /// Mirrors `WorldSettings::mccp2_enabled` so the web/GUI world editor shows
    /// the real per-world value instead of always defaulting on. See
    /// `default_mccp2_enabled` for why an older peer's omitted field resolves
    /// to `true`, not `serde(default)`'s implicit `false`.
    #[serde(default = "default_mccp2_enabled")]
    pub mccp2_enabled: bool,
    /// Mirrors `WorldSettings::status_panel` (Edit World's Status Panel). `None` from a
    /// server before the switch: the status display shows, and the editors have no switch.
    #[serde(default)]
    pub status_panel: Option<bool>,
    /// Mirrors `WorldSettings::pueblo_enabled` (Edit World's Pueblo). `None` from a server
    /// before Pueblo: the editors have no switch.
    #[serde(default)]
    pub pueblo_enabled: Option<bool>,
    /// Mirrors `WorldSettings::ansi_music` (Edit World's ANSI Music). `None` from a server
    /// before per-world ANSI Music: off, and the editor shows no switch.
    #[serde(default)]
    pub ansi_music: Option<bool>,
    /// Mirrors `WorldSettings::walk_command` (Edit World's Walk Command). `None` from a
    /// server before it: the editors have no field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walk_command: Option<String>,
    /// Mirrors `WorldSettings::hidden` (Edit World's Hide, a shell world's; ask the
    /// clients' `is_hidden`, which reads it with the type). `None` from a server before it:
    /// not hidden, and the editors have no Hide row.
    #[serde(default)]
    pub hidden: Option<bool>,
    /// Mirrors `WorldSettings::hide_input` (Edit World's Hide Input, a shell world's; the
    /// clients ask `hides_input`, which reads it with the type and the shell's liveness).
    /// `None` from a server before it: the input shows, and the editors have no row.
    #[serde(default)]
    pub hide_input: Option<bool>,
    /// Mirrors `WorldSettings::start_in` (Edit World's Start In, a shell world's). `None`
    /// from a server before it: the editors have no row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_in: Option<String>,
    /// `World::activity_paused` (`/pause -w <world>`): no activity and no More for this
    /// world, the clients' paging and Taskbar Alert included. Runtime state, not a setting:
    /// no editor shows it and `UpdateWorldSettings` has no such field. `false` from a
    /// server before it.
    #[serde(default)]
    pub activity_paused: bool,
    /// `World::connecting`: a connect attempt is in flight - every client's separator bar
    /// says Pending while it shows the world, and drops it at `WorldConnected` or
    /// `WorldDisconnected` too. Runtime state, not a setting, like `activity_paused`:
    /// no editor shows it, `UpdateWorldSettings` has no such field. `false` from a server
    /// before it.
    #[serde(default)]
    pub connecting: bool,
    /// Mirrors `WorldSettings::world_type` (`WorldType::name()`) so the web/GUI
    /// editor can show/select MUD, MUD - Timed Prompt, Slack, or Discord - closing
    /// the pre-existing three-interface-rule gap where world type was console-only.
    /// An older peer's omitted field resolves to `"mud"` via `default_world_type_name`,
    /// same reasoning as `default_msp_enabled`.
    #[serde(default = "default_world_type_name")]
    pub world_type: String,
    /// Mirrors `WorldSettings::prompt_wait_ms`; only meaningful for
    /// `world_type == "mud_timed_prompt"`. An older peer's omitted field resolves to
    /// `DEFAULT_PROMPT_WAIT_MS` (1000) via `default_prompt_wait_ms`.
    #[serde(default = "default_prompt_wait_ms")]
    pub prompt_wait_ms: u64,
    /// Mirrors `WorldSettings::tf_type` (TinyFugue world type; empty = untyped).
    #[serde(default)]
    pub tf_type: String,
    /// Mirror `WorldSettings::keep_alive_gag_enabled`/`keep_alive_gag`.
    #[serde(default)]
    pub keep_alive_gag_enabled: bool,
    #[serde(default)]
    pub keep_alive_gag: String,
    /// Mirrors `WorldSettings::login_command` (lines joined by `\n`).
    #[serde(default)]
    pub login_command: String,
    /// Mirrors `WorldSettings::first_command`.
    #[serde(default)]
    pub first_command: String,
    /// Mirror `WorldSettings::login_user_match` / `login_password_match`.
    #[serde(default)]
    pub login_user_match: String,
    #[serde(default)]
    pub login_password_match: String,
    /// Mirror of `WorldSettings::slack_token`/`slack_channel`/`slack_workspace` and
    /// `discord_token`/`discord_guild`/`discord_channel`/`discord_dm_user`. Tokens
    /// follow the password precedent above: sent plaintext to authenticated clients,
    /// never masked (encryption is at-rest only, see `persistence.rs`).
    #[serde(default)]
    pub slack_token: String,
    #[serde(default)]
    pub slack_channel: String,
    #[serde(default)]
    pub slack_workspace: String,
    #[serde(default)]
    pub discord_token: String,
    #[serde(default)]
    pub discord_guild: String,
    #[serde(default)]
    pub discord_channel: String,
    #[serde(default)]
    pub discord_dm_user: String,
    #[serde(default)]
    pub discord_channels: String,
    #[serde(default)]
    pub slack_app_token: String,
    #[serde(default)]
    pub slack_channels: String,
    /// Whether each token is set - for clients that were sent a blanked token
    /// (multiuser non-owners), same idea as `has_password`.
    #[serde(default)]
    pub has_discord_token: bool,
    #[serde(default)]
    pub has_slack_token: bool,
    #[serde(default)]
    pub has_slack_app_token: bool,
}

/// The size a client shows one of its other views at (`WsMessage::OtherViews.dims`): a
/// split's other pane, or a native `/window`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ViewDims {
    pub world: usize,
    pub lines: usize,
    pub columns: usize,
}

/// One interface's own Text Reveal (`UpdateGlobalSettings.text_reveal_profile`): its key
/// and the `TextReveal` name it chose.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TextRevealProfile {
    pub key: String,
    pub value: String,
}

/// The settings an `UpdateGlobalSettings` carries that were added after the long list of
/// positional parameters to `App::update_global_settings` - kept together so the next one
/// is a field here, not another argument at every call. `Default` = an older client's save:
/// nothing of these changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsAdditions {
    pub tabs_profile: Option<InterfaceChoice>,
    pub screen_reader_profile: Option<InterfaceChoice>,
    pub announce_screen_reader: Option<bool>,
    pub status_panel: Option<bool>,
    pub icon_bar_profile: Option<InterfaceChoice>,
    pub color_offset_profile: Option<InterfaceChoice>,
    pub ssh_pipe: Option<bool>,
    /// Show Clock by name (`interface_settings::ShowClock`).
    pub show_clock: Option<String>,
    /// The Android app's Partial Magnify (`Settings::partial_magnify`): an older app's switch,
    /// and the choice by name, which wins.
    pub partial_magnify: Option<bool>,
    pub partial_magnify_mode: Option<String>,
    /// The sender's own AutoSize (`Settings::auto_size_profiles`).
    pub auto_size_profile: Option<InterfaceChoice>,
    /// `UpdateGlobalSettings.apply_all`: the settings the sender marked " [All]".
    pub apply_all: Vec<String>,
}

/// One interface's own choice of a per-interface setting, by name: its key
/// (`valid_interface_key`) and the value it chose (`UpdateGlobalSettings.tabs_profile`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct InterfaceChoice {
    pub key: String,
    pub value: String,
}

/// One interface's own text-to-speech (`GlobalSettingsMsg.tts_profiles`): `tts::TtsMode`,
/// `tts::TtsSpeakMode` and the Kokoro voice, by name.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct TtsSetting {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub speak_mode: String,
    #[serde(default)]
    pub voice: String,
}

/// A client's own text-to-speech (`UpdateGlobalSettings.tts_profile`): its interface key
/// and the setting it chose.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TtsProfileUpdate {
    pub key: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub speak_mode: String,
    #[serde(default)]
    pub voice: String,
}

impl GlobalSettingsMsg {
    /// The text-to-speech interface `key` speaks with: its own (`tts_profiles`, Off until it
    /// chose one), or - from a server before the split - the one shared setting.
    pub fn tts_for(&self, key: &str) -> crate::tts::TtsProfile {
        match &self.tts_profiles {
            Some(profiles) => profiles.get(key).map(crate::tts::TtsProfile::from_setting).unwrap_or_default(),
            None => crate::tts::TtsProfile::from_names(&self.tts_mode, &self.tts_speak_mode, &self.tts_voice),
        }
    }

    /// Set interface `key`'s own text-to-speech, as its Settings' Save does: under its key,
    /// or in the shared fields for a server before the split.
    pub fn set_tts_for(&mut self, key: &str, profile: &crate::tts::TtsProfile) {
        match &mut self.tts_profiles {
            Some(profiles) => {
                profiles.insert(key.to_string(), profile.to_setting());
            }
            None => {
                self.tts_mode = profile.mode.name().to_string();
                self.tts_speak_mode = profile.speak_mode.name().to_string();
                self.tts_voice = profile.voice.clone();
            }
        }
    }

    /// Where interface `key` puts its world tabs: its own, else the shared setting.
    pub fn tabs_for(&self, key: &str) -> String {
        self.tabs_profiles.as_ref().and_then(|p| p.get(key)).cloned().unwrap_or_else(|| self.tabs.clone())
    }

    /// Set interface `key`'s own tab location, as its Settings' Save does: under its key, or
    /// the shared setting for a server before the split.
    pub fn set_tabs_for(&mut self, key: &str, value: &str) {
        match &mut self.tabs_profiles {
            Some(profiles) => {
                profiles.insert(key.to_string(), value.to_string());
            }
            None => self.tabs = value.to_string(),
        }
    }

    /// Where interface `key` puts its icon bar (`IconBarPlace` name): its own place, else the
    /// one the shared setting gives it - `legacy_shows` is whether App/Tablet shows the bar
    /// in this interface (the GUIs, a tablet, the Android app with a keyboard and mouse).
    pub fn icon_bar_for(&self, key: &str, legacy_shows: bool) -> String {
        if let Some(own) = self.icon_bar_profiles.as_ref().and_then(|p| p.get(key)) {
            return own.clone();
        }
        let shows = match crate::IconBarMode::from_name(&self.icon_bar) {
            crate::IconBarMode::None => false,
            crate::IconBarMode::All => true,
            crate::IconBarMode::AppTablet => legacy_shows,
        };
        if shows { "top" } else { "none" }.to_string()
    }

    /// Set interface `key`'s own icon bar place, as its Settings' Save does: under its key,
    /// or, for a server before the split, the shared setting (Top is All there, None is
    /// None; a place the shared setting already gives leaves it as it was).
    pub fn set_icon_bar_for(&mut self, key: &str, place: &str, legacy_shows: bool) {
        let place = crate::IconBarPlace::from_name(place).name();
        if let Some(profiles) = &mut self.icon_bar_profiles {
            profiles.insert(key.to_string(), place.to_string());
        } else if self.icon_bar_for(key, legacy_shows) != place {
            self.icon_bar = if place == "none" { "none" } else { "all" }.to_string();
        }
    }

    /// The `UpdateGlobalSettings.icon_bar_profile` for interface `key`: its own, once the
    /// server keeps them and it has one.
    pub fn icon_bar_profile_update(&self, key: &str) -> Option<InterfaceChoice> {
        let value = self.icon_bar_profiles.as_ref()?.get(key)?;
        Some(InterfaceChoice { key: key.to_string(), value: value.clone() })
    }

    /// Interface `key`'s Color Offset: its own, else the shared one.
    pub fn color_offset_for(&self, key: &str) -> u8 {
        self.color_offset_profiles.as_ref().and_then(|p| p.get(key)).copied().unwrap_or(self.color_offset_percent).min(100)
    }

    /// Set interface `key`'s own Color Offset; on a server before the split, the shared one.
    pub fn set_color_offset_for(&mut self, key: &str, percent: u8) {
        match &mut self.color_offset_profiles {
            Some(profiles) => {
                profiles.insert(key.to_string(), percent.min(100));
            }
            None => self.color_offset_percent = percent.min(100),
        }
    }

    /// The `UpdateGlobalSettings.color_offset_profile` for interface `key`: its own, once the
    /// server keeps them and it has one.
    pub fn color_offset_profile_update(&self, key: &str) -> Option<InterfaceChoice> {
        let percent = self.color_offset_profiles.as_ref()?.get(key)?;
        Some(InterfaceChoice { key: key.to_string(), value: percent.to_string() })
    }

    /// Whether interface `key` has AutoSize on: its own choice, else off.
    pub fn auto_size_for(&self, key: &str) -> bool {
        self.auto_size_profiles.as_ref().and_then(|p| p.get(key)).copied().unwrap_or(false)
    }

    /// Set interface `key`'s own AutoSize (nothing to set on a server before it).
    pub fn set_auto_size_for(&mut self, key: &str, on: bool) {
        if let Some(profiles) = &mut self.auto_size_profiles {
            profiles.insert(key.to_string(), on);
        }
    }

    /// The `UpdateGlobalSettings.auto_size_profile` for interface `key`: its own, once it has
    /// one.
    pub fn auto_size_profile_update(&self, key: &str) -> Option<InterfaceChoice> {
        let on = self.auto_size_profiles.as_ref()?.get(key)?;
        Some(InterfaceChoice { key: key.to_string(), value: if *on { "on" } else { "off" }.to_string() })
    }

    /// Whether interface `key` is in Screen Reader mode: its own choice, else off.
    pub fn screen_reader_for(&self, key: &str) -> bool {
        self.screen_reader_profiles.as_ref().and_then(|p| p.get(key)).copied().unwrap_or(false)
    }

    /// Set interface `key`'s own Screen Reader mode (nothing to set on a server before it).
    pub fn set_screen_reader_for(&mut self, key: &str, on: bool) {
        if let Some(profiles) = &mut self.screen_reader_profiles {
            profiles.insert(key.to_string(), on);
        }
    }

    /// The `UpdateGlobalSettings.screen_reader_profile` for interface `key`: its own, once
    /// it has one.
    pub fn screen_reader_profile_update(&self, key: &str) -> Option<InterfaceChoice> {
        let on = self.screen_reader_profiles.as_ref()?.get(key)?;
        Some(InterfaceChoice { key: key.to_string(), value: if *on { "on" } else { "off" }.to_string() })
    }

    /// The `UpdateGlobalSettings.tabs_profile` for interface `key`: its own, once the server
    /// keeps them and it has one.
    pub fn tabs_profile_update(&self, key: &str) -> Option<InterfaceChoice> {
        let value = self.tabs_profiles.as_ref()?.get(key)?;
        Some(InterfaceChoice { key: key.to_string(), value: value.clone() })
    }

    /// The `UpdateGlobalSettings.tts_profile` for interface `key`: its own, once the server
    /// keeps them and it has one.
    pub fn tts_profile_update(&self, key: &str) -> Option<TtsProfileUpdate> {
        let s = self.tts_profiles.as_ref()?.get(key)?;
        Some(TtsProfileUpdate { key: key.to_string(), mode: s.mode.clone(), speak_mode: s.speak_mode.clone(), voice: s.voice.clone() })
    }
}

/// Global settings for WebSocket protocol
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GlobalSettingsMsg {
    pub more_mode_enabled: bool,
    pub spell_check_enabled: bool,
    #[serde(default)]
    pub temp_convert_enabled: bool,
    pub world_switch_mode: String,
    pub debug_enabled: bool,
    pub show_tags: bool,
    /// Always `true` since ANSI Music became per world (2026-12-03, Edit World): a server
    /// sends music only for a world with it on, and an older client, which reads this, then
    /// plays what arrives. Clients send back what they were sent.
    pub ansi_music_enabled: bool,
    pub console_theme: String,
    /// Console separator-bar style ("tinyfugue" | "web") — see SeparatorStyle. One global
    /// setting that every interface's Settings shows and sends back as
    /// `UpdateGlobalSettings.separator_style`. Empty = a server from before it was sent.
    #[serde(default)]
    pub separator_style: String,
    pub gui_theme: String,
    #[serde(default = "default_gui_transparency")]
    pub gui_transparency: f32,
    #[serde(default)]
    pub color_offset_percent: u8,
    #[serde(default)]
    pub wrapspace: u8,
    /// TF's %wrapsize, once a script sets it: the column output wraps at (0 = the
    /// window's edge). Clients cap their output's width to it.
    #[serde(default)]
    pub wrap_columns: usize,
    /// TF's %clock_format, once a script sets it: how the status bar's clock reads (empty:
    /// Clay's own 12-hour clock).
    #[serde(default)]
    pub clock_format: String,
    /// TF's %textdiv, once a script sets it ("off", "on", "always", "clear"): what a world
    /// brought forward shows between old and new text, in place of the ▶ markers (empty:
    /// Clay's own markers). `textdiv_str` is the divider's text.
    #[serde(default)]
    pub textdiv: String,
    #[serde(default)]
    pub textdiv_str: String,
    /// Number of visible (non-gagged) lines sent to a remote/web/GUI client per world
    /// on initial connect. See App::build_initial_state.
    #[serde(default = "default_remote_initial_lines")]
    pub remote_initial_lines: u16,
    pub input_height: u16,
    /// The input's height for a phone, tablet or desktop client (1-15), split by
    /// interface as the font sizes are. 0 from a server that predates the split: a client
    /// then uses `input_height`, the one setting every interface shared.
    #[serde(default)]
    pub input_height_phone: u16,
    #[serde(default)]
    pub input_height_tablet: u16,
    #[serde(default)]
    pub input_height_desktop: u16,
    pub font_name: String,
    pub font_size: f32,
    #[serde(default = "default_web_font_size_phone")]
    pub web_font_size_phone: f32,
    #[serde(default = "default_web_font_size_tablet")]
    pub web_font_size_tablet: f32,
    #[serde(default = "default_web_font_size_desktop")]
    pub web_font_size_desktop: f32,
    #[serde(default = "default_web_font_weight")]
    pub web_font_weight: u16,
    #[serde(default = "default_web_font_line_height")]
    pub web_font_line_height: f32,
    #[serde(default)]
    pub web_font_letter_spacing: f32,
    #[serde(default)]
    pub web_font_word_spacing: f32,
    /// Every program/OS's own fonts (src/font_profile.rs). `None` = a server from before
    /// the split: its clients show and edit the shared font fields above, as before.
    #[serde(default)]
    pub font_profiles: Option<crate::font_profile::FontProfiles>,
    pub ws_allow_list: String,
    /// Read by nothing (the server is always TLS-capable, D8). Still sent, because a
    /// 1.7.0 client requires the field.
    #[serde(default)]
    pub web_secure: bool,
    pub http_enabled: bool,
    pub http_port: u16,
    /// Stealth path prefix for the web UI (default "clay"; empty = legacy mode at "/")
    #[serde(default = "default_web_path")]
    pub web_path: String,
    pub ws_cert_file: String,  // Empty from server; populated when client sends updates
    pub ws_key_file: String,   // Empty from server; populated when client sends updates
    #[serde(default)]
    pub tls_configured: bool,  // True if TLS cert+key are configured
    /// Always `true`: TLS worlds always go through the proxy (2026-12-03).
    #[serde(default)]
    pub tls_proxy_enabled: bool,
    /// Always `true`: Console Mouse is gone. Still sent, because an older client reads a
    /// missing field as off (an older SSH console would then ignore the mouse).
    #[serde(default)]
    pub mouse_enabled: bool,
    #[serde(default)]
    pub zwj_enabled: bool,
    #[serde(default)]
    pub new_line_indicator: bool,
    /// The new-text marker's style (`NewIndicator` name); `new_line_indicator` is its bool
    /// for an older client. Empty = a server from before the styles: use the bool.
    #[serde(default)]
    pub new_indicator: String,
    /// The console's own text-to-speech (and, for an older client, the one shared
    /// setting). A client that knows `tts_profiles` reads its own there instead.
    #[serde(default)]
    pub tts_mode: String,
    #[serde(default)]
    pub tts_speak_mode: String,
    /// The Kokoro voice (src/kokoro.rs); empty from a server before it existed.
    #[serde(default)]
    pub tts_voice: String,
    /// Each interface's own text-to-speech, by its interface key (see
    /// `AuthRequest.interface_key`) - a key without one is Off. `None` from a server
    /// before the split: the client then shows and edits the shared fields above.
    #[serde(default)]
    pub tts_profiles: Option<std::collections::BTreeMap<String, TtsSetting>>,
    #[serde(default)]
    pub scrollback_enabled: bool,
    /// See `Settings::log_input_enabled`'s doc comment in main.rs.
    #[serde(default)]
    pub log_input_enabled: bool,
    /// `Settings::clear_input_on_send` (TF's `%cleardone`); false from a server before it
    /// existed, which keeps sent lines in the input area as TF does by default.
    #[serde(default)]
    pub clear_input_on_send: bool,
    /// `Settings::taskbar_alert`; false (off) from a server before it existed.
    #[serde(default)]
    pub taskbar_alert: bool,
    /// `Settings::partial_magnify` (the Android app's Partial Magnify) as a switch: on in
    /// some orientation (`PartialMagnify::any`), what an app from before the choice reads.
    /// `None` from a server before it.
    #[serde(default)]
    pub partial_magnify: Option<bool>,
    /// `Settings::partial_magnify` by name (`interface_settings::PartialMagnify`). `None` from
    /// a server before the choice: the app keeps the choice on the phone then.
    #[serde(default)]
    pub partial_magnify_mode: Option<String>,
    /// Each interface's own AutoSize, by its key; off until it chose one. `None` from a
    /// server before it: the Android app then keeps its own on the device, and the native
    /// GUI has none to show.
    #[serde(default)]
    pub auto_size_profiles: Option<std::collections::BTreeMap<String, bool>>,
    /// Force the on-screen keyboard visible on phone/tablet web clients (Android
    /// app included); ignored when a hardware keyboard is attached.
    #[serde(default = "default_keyboard_always_visible")]
    pub keyboard_always_visible: bool,
    /// The shared world-tabs location (`TabsMode` name: none (default), top, bottom, left,
    /// right) - what an interface without its own uses. web/GUI/Android only.
    #[serde(default)]
    pub tabs: String,
    /// The shared Icon Bar setting (`IconBarMode` name: "none" / "app_tablet" (default) /
    /// "all"): what an interface without its own place takes it from (`icon_bar_for`).
    /// web/GUI/Android only.
    #[serde(default)]
    pub icon_bar: String,
    /// Import Picture's host (`picture::PictureService` value; "off" = no uploads).
    /// Empty = a server from before Import Picture.
    #[serde(default)]
    pub picture_host: String,
    /// The console's own Text Reveal (`TextReveal` name: off, slow, normal, fast,
    /// superfast; src/reveal.rs). Empty = a server from before the effect. Shown for
    /// information only: every other interface has its own in `text_reveal_profiles`.
    #[serde(default)]
    pub text_reveal: String,
    /// Each interface's own Text Reveal, by its key (`font_profile::native_key()`, app.js's
    /// `fontProfileKey`, `REMOTE_CONSOLE_REVEAL_KEY`) - a key without one is Off. Missing
    /// altogether from a server before the effect (serde leaves it empty).
    #[serde(default)]
    pub text_reveal_profiles: std::collections::BTreeMap<String, String>,
    /// Each interface's own tab location (`TabsMode` name), by its key; a key without one
    /// uses the shared `tabs`. `None` from a server before the split: the client then edits
    /// the shared `tabs`, and offers only none/top/bottom, which such a server keeps.
    #[serde(default)]
    pub tabs_profiles: Option<std::collections::BTreeMap<String, String>>,
    /// Each interface's own icon bar place (`IconBarPlace` name), by its key; a key without
    /// one takes its place from the shared `icon_bar`. `None` from a server before the split:
    /// the client then edits the shared `icon_bar`, and offers only Top and None.
    #[serde(default)]
    pub icon_bar_profiles: Option<std::collections::BTreeMap<String, String>>,
    /// What each separator bar shows, by its key (`sepbar::INTERFACES`); an interface
    /// with none draws the usual bar. `None` from a server before layouts.
    #[serde(default)]
    pub separator_bars: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// The bars' text items as they read now (`WsMessage::BarTexts` follows them).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub bar_texts: std::collections::BTreeMap<String, String>,
    /// Each interface's own Screen Reader mode, by its key; off until it chose one. `None`
    /// from a server before Screen Reader mode: the client then has none to show.
    #[serde(default)]
    pub screen_reader_profiles: Option<std::collections::BTreeMap<String, bool>>,
    /// Each interface's own Color Offset (0-100), by its key; a key without one uses the
    /// shared `color_offset_percent`, which a client that knows profiles never changes.
    /// `None` from a server before the split: the client then edits the shared value.
    #[serde(default)]
    pub color_offset_profiles: Option<std::collections::BTreeMap<String, u8>>,
    /// "MUDs: Screen Reader": tell MUDs a screen reader is in use (MTTS). Global.
    #[serde(default)]
    pub announce_screen_reader: bool,
    /// Settings' Status Panel (`Settings::status_panel`), one setting for the instance. `None`
    /// from a server before it: the status display shows, and Settings has no switch.
    #[serde(default)]
    pub status_panel: Option<bool>,
    /// Always `None`: "/update to newest" is gone (2026-12-03; `/update --newest` asks), so
    /// an older client shows no switch.
    #[serde(default)]
    pub update_newest: Option<bool>,
    /// Web Settings' SSH Pipe (`Settings::ssh_pipe`, src/sshpipe.rs). `None` from a server
    /// before it and from one that can't have it (a clay_multi or clay_web instance, the
    /// Android app's own server): Web Settings shows no switch.
    #[serde(default)]
    pub ssh_pipe: Option<bool>,
    /// Settings' Show Clock (`Settings::show_clock`, `interface_settings::ShowClock` by
    /// name). `None` from a server before it: the clock shows as it always did (On), and
    /// Settings shows no row for it.
    #[serde(default)]
    pub show_clock: Option<String>,
    /// Theme colors from ~/.clay/theme.dat (serialized as hex strings)
    #[serde(default)]
    pub theme_colors_json: String,
    /// Keyboard bindings (serialized as JSON object: key -> action)
    #[serde(default)]
    pub keybindings_json: String,
    /// The keys bound to `world_shell` (^A Space), left out of `keybindings_json`
    /// (`KeyBindings::for_clients` says why). `None` from a server before it.
    #[serde(default)]
    pub shell_cycle_keys: Option<Vec<String>>,
    /// TF-parity plan Job 22a/P2.7: canonical key names currently answered by a `/bind`/
    /// `-b`/`-B` or `key_<name>` macro (JSON array of strings, e.g. `["Esc-x","^X^R"]`) -
    /// see `App::tf_bound_keys_json`'s doc comment. Tells a web/GUI client which keystrokes
    /// to hand to the server via `WsMessage::RunKeyBinding` instead of running its own
    /// built-in action for them, since TF customizations are engine state that otherwise
    /// never reaches a client at all.
    #[serde(default)]
    pub tf_bound_keys_json: String,
    /// Auth key value for display in web settings (only sent to authenticated clients)
    #[serde(default)]
    pub auth_key: String,
    /// Whether the server has a WebSocket password configured (the value itself is
    /// never sent). False from a server that predates it.
    #[serde(default)]
    pub ws_password_set: bool,
    /// The remote-access picture (`reach::ReachabilityInfo` as JSON): LAN/VPN/public
    /// addresses, Windows Firewall verdict, router (UPnP) mapping state and the "type
    /// this on the other device" hints. Display-only: clients render it, never
    /// recompute it, and `apply_global_settings` ignores it. Empty from a server that
    /// predates it.
    #[serde(default)]
    pub reachability_json: String,
}

fn default_gui_transparency() -> f32 {
    1.0
}

fn default_web_path() -> String {
    "clay".to_string()
}

fn default_remote_initial_lines() -> u16 {
    100
}

/// Job 14 (plan Phase 4): default for `UpdateWorldSettings::msp_enabled` and
/// `WorldSettingsMsg::msp_enabled` when an older peer's message omits the
/// field — matches `WorldSettings::msp_enabled`'s own default-on posture
/// (`TelnetConfig::default()`), rather than `serde(default)`'s implicit `false`.
fn default_msp_enabled() -> bool {
    true
}

/// Job 15 (plan Phase 4): default for `UpdateWorldSettings::mcp_enabled` and
/// `WorldSettingsMsg::mcp_enabled` when an older peer's message omits the field —
/// matches `WorldSettings::mcp_enabled`'s own default-on posture, same reasoning as
/// `default_msp_enabled`.
fn default_mcp_enabled() -> bool {
    true
}

/// Default for `UpdateWorldSettings::mccp2_enabled` and
/// `WorldSettingsMsg::mccp2_enabled` when an older peer's message omits the
/// field — matches `WorldSettings::mccp2_enabled`'s own default-on posture
/// (`TelnetConfig::default()`), rather than `serde(default)`'s implicit `false`.
fn default_mccp2_enabled() -> bool {
    true
}

/// Default for `UpdateWorldSettings::world_type`/`WorldSettingsMsg::world_type` when an
/// older peer's message omits the field. Matches `WorldType::default()`/`WorldType::Mud`'s
/// own name - see `WorldType::name`.
fn default_world_type_name() -> String {
    "mud".to_string()
}

/// Default for `UpdateWorldSettings::prompt_wait_ms`/`WorldSettingsMsg::prompt_wait_ms`
/// when an older peer's message omits the field. Matches `DEFAULT_PROMPT_WAIT_MS`.
fn default_prompt_wait_ms() -> u64 {
    crate::DEFAULT_PROMPT_WAIT_MS
}

fn default_web_font_size_phone() -> f32 {
    10.0
}

fn default_web_font_size_tablet() -> f32 {
    14.0
}

fn default_web_font_size_desktop() -> f32 {
    18.0
}

fn default_web_font_weight() -> u16 {
    400
}

fn default_web_font_line_height() -> f32 {
    1.2
}

fn default_keyboard_always_visible() -> bool {
    true
}

/// Type of remote client connected via WebSocket
/// A client's input line, for the server's TF keyboard functions (`RunKeyBinding.input`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputSnapshot {
    pub buffer: String,
    /// The cursor, in characters.
    pub cursor: usize,
}

impl InputSnapshot {
    /// TF's keyboard buffer for it, its cursor a byte offset as the console's is.
    pub fn keyboard_state(self) -> crate::tf::KeyboardBufferState {
        let cursor_position = self.buffer.char_indices().nth(self.cursor).map_or(self.buffer.len(), |(b, _)| b);
        crate::tf::KeyboardBufferState { buffer: self.buffer, cursor_position }
    }
}

/// One step a TF command (`/input`, `/grab`, `/dokey`, the kb* functions) takes on the input
/// line of the client that ran it (`WsMessage::InputOps`), as the console applies a
/// `tf::PendingKeyboardOp` to its own. Positions and counts are in characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum InputOp {
    /// The cursor to this position.
    Goto { pos: usize },
    /// Delete `count` characters after the cursor (before it, if negative).
    Delete { count: i32 },
    WordLeft,
    WordRight,
    /// Insert `text` at the cursor; `insert` false = overwrite (TF's `%insert` off).
    Insert { text: String, insert: bool },
    /// A `/dokey`: run this key action (`keybindings::ACTIONS` id).
    Action { id: String },
    /// `/dokey NEWLINE`: send the input line, as Enter does.
    Submit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[derive(Default)]
pub enum RemoteClientType {
    /// Web browser client - receives full history, scrolls locally
    #[default]
    Web,
    /// GUI client (webview) - receives full history, scrolls locally
    RemoteGUI,
    /// Remote console client (TUI) - receives screenful, requests scrollback from master
    RemoteConsole,
    /// Android app client (app.js running inside the Android WebView) - receives full
    /// history like Web, but declared separately so the source is distinguishable in
    /// diagnostics (e.g. the settings-save audit log).
    Android,
}

impl RemoteClientType {
    /// Short lowercase label used in diagnostics (e.g. the settings-save audit log).
    pub fn label(&self) -> &'static str {
        match self {
            RemoteClientType::Web => "web",
            RemoteClientType::RemoteGUI => "gui",
            RemoteClientType::RemoteConsole => "console",
            RemoteClientType::Android => "android",
        }
    }
}


/// A connection's order to close, given from outside its own loop
/// (`WebSocketServer::end_sessions`). `ended` is set and read with the client table locked,
/// so a login being checked at that moment can't slip through.
#[derive(Default)]
pub(crate) struct SessionEnd {
    ended: std::sync::atomic::AtomicBool,
    wake: tokio::sync::Notify,
}

impl SessionEnd {
    fn end(&self) {
        self.ended.store(true, std::sync::atomic::Ordering::SeqCst);
        self.wake.notify_one();
    }

    pub(crate) fn is_ended(&self) -> bool {
        self.ended.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits for `end` (at once when it has been called).
    async fn ended(&self) {
        while !self.is_ended() {
            self.wake.notified().await;
        }
    }
}

/// The hash a password login is checked against: a server's own, read at the moment of the
/// check, so a password changed while a connection was being set up counts for it too.
pub struct LoginHash(Arc<std::sync::RwLock<String>>);

impl From<Arc<std::sync::RwLock<String>>> for LoginHash {
    fn from(live: Arc<std::sync::RwLock<String>>) -> Self {
        LoginHash(live)
    }
}

impl From<String> for LoginHash {
    fn from(fixed: String) -> Self {
        LoginHash(Arc::new(std::sync::RwLock::new(fixed)))
    }
}

impl LoginHash {
    /// `None` when there is no password (the hash of an empty one lets nobody in).
    fn current(&self) -> Option<String> {
        let hash = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        (hash != hash_password("")).then_some(hash)
    }
}

/// Information about a connected WebSocket client
pub struct WsClientInfo {
    pub authenticated: bool,
    /// Bounded (docs/design/PROTOCOL-ROADMAP.md Step 3, capacity `WS_CLIENT_CHANNEL_CAPACITY`) —
    /// was `mpsc::UnboundedSender`. All send sites use `try_send` (non-blocking) rather
    /// than `.send().await`, both because the fan-out functions below are sync and
    /// because awaiting a send from inside `handle_ws_client`'s own select loop — the
    /// same task that drains this channel — would deadlock if the channel were ever full.
    /// Item type is `Outbound`, not `WsMessage` (docs/design/PROTOCOL-ROADMAP.md Step 8) — broadcasts
    /// serialize once and share the JSON (`Outbound::Shared`) across every recipient
    /// instead of each recipient's receive loop re-serializing its own clone.
    pub(crate) tx: mpsc::Sender<Outbound>,
    /// Logged in by the peer login (the SSH Pipe, a Clay attached on this machine, a GUI's
    /// own window): no password or key let it in, so a change of either doesn't end it.
    pub peer_login: bool,
    /// Tells this client's connection to close (`WebSocketServer::end_sessions`).
    pub(crate) end: Arc<SessionEnd>,
    /// Which world this client is currently viewing (for activity indicator)
    pub current_world: Option<usize>,
    /// Username of the authenticated user (multiuser mode only)
    pub username: Option<String>,
    /// Whether the client has received its InitialState message
    /// Clients only receive broadcasts after getting InitialState to prevent duplicates
    pub received_initial_state: bool,
    /// Type of remote client (web, GUI, console) - affects output delivery
    pub client_type: RemoteClientType,
    /// Client's viewport height (for calculating screenful)
    pub viewport_height: usize,
    /// Client's IP address
    pub ip_address: String,
    /// When this client connected
    pub connected_at: std::time::Instant,
    /// When the client last sent a message
    pub last_activity: std::time::Instant,
    /// True when this session has been paused via /remote --pause.
    /// Paused sessions don't suppress activity notices for their world.
    pub paused: bool,
    /// Per-world last-contiguous-acked seq (docs/design/PROTOCOL-ROADMAP.md Step 2): world_index ->
    /// highest seq such that every seq up to and including it has been delivered with no
    /// gap. Updated from `PongCheck.acked` and seeded from `AuthRequest.resume` on
    /// (re)connect, via `WebSocketServer::record_acked_seq`.
    pub acked_seq: std::collections::HashMap<usize, u64>,
    /// Worlds whose outbound stream to this client dropped a message because the bounded
    /// channel was full (docs/design/PROTOCOL-ROADMAP.md Step 3). Each entry means a `ResyncRequired`
    /// for that world is still owed to the client — set on a failed best-effort
    /// `try_send(ResyncRequired)` in `reconcile_resync`, cleared once one is delivered.
    pub needs_resync: std::collections::HashSet<usize>,
    /// Snapshot of `acked_seq` taken at the previous ack audit (docs/design/PROTOCOL-ROADMAP.md Phase C,
    /// `App::audit_client_acks`): world_index -> the acked seq this client reported one audit
    /// ago. The audit only acts on a world whose ack has NOT advanced since, which is what
    /// distinguishes a client that is genuinely stuck from one that is merely a batch or two
    /// behind on a busy world. Without it, ordinary in-flight lag would fire a resync on
    /// every keepalive.
    pub audit_prev_acked: std::collections::HashMap<usize, u64>,
    /// The acked seq each world's last audit-driven `ResyncRequired` was fired at
    /// (docs/design/PROTOCOL-ROADMAP.md Phase C). Suppresses re-firing for a world that is stalled at the
    /// same point — a seq the server can genuinely never deliver (trimmed out of the ring,
    /// or consumed by a line that never reached a broadcast) would otherwise produce one
    /// pointless resync per keepalive forever. Cleared for a world once its ack moves.
    pub audit_fired_at: std::collections::HashMap<usize, u64>,
    /// Audits observed since the last `ResyncRequired` for a world still stalled at
    /// `audit_fired_at`'s position. Suppression used to be permanent: one fire per (world,
    /// seq), then silence forever. That is wrong whenever the resync itself failed to arrive
    /// or failed to repair — a dropped `ResyncRequired` (the outbound channel was full, which
    /// is the very condition that produces most stalls), a reply lost to a network blip, or a
    /// client that hadn't finished hydrating. The client then sat permanently behind with the
    /// server having decided it was a lost cause, which is the opposite of what a safety net
    /// should do. Retry on a slow cadence instead: often enough to recover from a lost
    /// message, rare enough that a genuinely unfillable hole costs one message every
    /// `AUDIT_REFIRE_INTERVAL` keepalives rather than one per keepalive.
    pub audit_stall_ticks: std::collections::HashMap<usize, u32>,
    /// In-flight server-push scrollback download for this client, if any
    /// (docs/design/PROTOCOL-ROADMAP.md Phase J). `None` before the client sends a
    /// `ScrollbackSyncRequest`, and again once every world has finished.
    ///
    /// Lives here rather than in `App::ws_client_worlds`'s `ClientViewState` for three
    /// reasons, in order of weight:
    ///
    /// 1. **Borrow checker.** Every `App` send helper takes `&self` (`ws_send_to_client`,
    ///    `ws_broadcast`). With the state in `App`, driving the pump would need
    ///    `&mut self.ws_client_worlds` while reading `&self.worlds` and calling a `&self`
    ///    sender — a three-way conflict that forces a collect-plan-then-apply dance around
    ///    every mutation. Behind `WebSocketServer::clients` the whole pump runs on `&self`:
    ///    `take_push` under a short lock, drop the guard, plan against `&self.worlds`, send,
    ///    `put_push`.
    /// 2. **Lifetime.** `WsClientInfo` is removed when the socket drops. `ClientViewState`
    ///    deliberately outlives it by `WS_VIEWER_GRACE` so a transport blip doesn't look
    ///    like a world-switch. A download must die with its connection, not linger.
    /// 3. **Precedent.** `acked_seq`, `needs_resync` and the `audit_*` maps are already
    ///    per-client protocol bookkeeping in exactly this struct.
    #[allow(dead_code)]
    pub(crate) push: Option<Box<ScrollbackPush>>,
}

/// Keepalive audits to wait before re-sending a `ResyncRequired` to a client still stalled at
/// the same seq — see `WsClientInfo::audit_stall_ticks`.
pub(crate) const AUDIT_REFIRE_INTERVAL: u32 = 6;

// The `#[allow(dead_code)]` on the download state below and on `WsClientInfo::push` and its
// accessors is temporary scaffolding, not a permanent exemption. Phase J is built bottom-up:
// steps 1-6 land the schema, the per-client state and the pure planner/builder, and nothing
// outside the tests constructs any of it until `drive_scrollback_push` arrives in step 7.
// REMOVE all nine of these then - anything still warning after step 7 is genuinely
// unreachable and should be deleted rather than silenced.

/// Which stage of the download a client is in (docs/design/PROTOCOL-ROADMAP.md Phase J).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum PushPhase {
    /// First cycle: a screenful + `PUSH_INITIAL_EXTRA` lines per world, to fill the visible
    /// output area before depth-filling starts.
    Initial,
    /// Steady state: `cycle_lines` per world per cycle, ramping.
    Cycling,
}

/// A client's in-flight scrollback download (docs/design/PROTOCOL-ROADMAP.md Phase J).
///
/// One batch covers every unfinished world and is answered by a single `ScrollbackContinue`,
/// so this is per-client rather than per-(client, world): with 20 worlds, per-world
/// ack-gating would cost 20 round trips per cycle instead of one.
#[derive(Debug)]
#[allow(dead_code)]
pub(crate) struct ScrollbackPush {
    /// Per-world cursors, keyed by world NAME. An index would be retargeted onto a different
    /// world by an add or remove mid-download; the name is re-resolved each cycle.
    pub worlds: Vec<PushWorld>,
    /// Lines per world in the next cycle: starts at `PUSH_CYCLE_START`, ramps by
    /// `PUSH_CYCLE_STEP` up to `PUSH_CYCLE_MAX`.
    pub cycle_lines: usize,
    /// Set once a cycle came back slow, or a batch had to be trimmed to fit the size cap.
    /// The rate never increases again after this — a deliberate asymmetry: a client that has
    /// demonstrated it can't keep up shouldn't be probed repeatedly at a rate it already
    /// failed.
    pub ramp_locked: bool,
    /// `(batch_id, sent_at)` for the cycle awaiting a continue. Timed on the SERVER clock:
    /// a client-supplied timestamp compared against a server one measures clock skew plus
    /// latency, not transfer duration, and on a phone with a drifting clock can come out
    /// negative.
    pub inflight: Option<(u64, std::time::Instant)>,
    pub next_batch_id: u64,
    /// Consecutive overdue continues. At `PUSH_MAX_STALLS` the download aborts.
    pub stalls: u32,
    /// Suspended: the client backgrounded, or a continue is overdue. Cursors are kept, so a
    /// resume picks up exactly where it left off.
    pub parked: bool,
    pub phase: PushPhase,
    /// Viewport height reported in `ScrollbackSyncRequest`, for the first cycle's size.
    pub viewport_lines: usize,
    /// Client can decode a zlib-deflated binary batch frame.
    pub accepts_deflate: bool,
    /// True once a cycle overlapped a park or a visibility change: that cycle's elapsed time
    /// is meaningless as a throughput signal and must not drive the ramp either way.
    /// Without this a single 3-second backgrounding hiccup would pin the rate at
    /// `PUSH_CYCLE_START` for the rest of the download.
    pub timing_invalid: bool,
}

/// One world's cursor within a `ScrollbackPush`.
#[derive(Debug)]
#[allow(dead_code)]
pub(crate) struct PushWorld {
    pub name: String,
    /// The client's reported gapless seq: nothing at or below this is sent. `None` = the
    /// client holds nothing for this world.
    pub floor_seq: Option<u64>,
    /// Inclusive range the client already holds above `floor_seq`, skipped when encountered.
    pub skip: Option<(u64, u64)>,
    /// The next line delivered has `seq < cursor`. Walks downward as the download proceeds.
    pub cursor: u64,
    /// Stop point fixed when the download was planned. Fixing it (rather than chasing the
    /// live tail) is what makes the download terminate on a busy world, and what makes the
    /// push and live streams disjoint so neither needs to dedup against the other.
    pub plan_high_seq: u64,
    /// Oldest seq present in `output_lines` at plan time, reported in the done marker.
    pub oldest_at_plan: Option<u64>,
    /// Remaining "Remote Lines" budget, counted in VISIBLE lines.
    pub budget_left: usize,
    /// Exact number of lines this world's download intends to deliver, for the client's
    /// progress denominator.
    pub planned_total: usize,
    pub delivered: usize,
    /// Highest/lowest seq actually delivered, reported in the done marker. The client raises
    /// its gapless seq to `high_seq` and collapses its record to `[0, high_seq]`.
    pub high_seq: Option<u64>,
    pub low_seq: Option<u64>,
    pub done: bool,
}




/// WebSocket server state
pub struct WebSocketServer {
    /// Guarded by `std::sync::RwLock`, not `tokio::sync::RwLock`: every critical section here
    /// is a short map lookup/mutation plus an unbounded-channel `send()`, never held across an
    /// `.await`. A blocking `.read()`/`.write()` (as opposed to `try_read()`/`try_write()` with a
    /// spawn-fallback) guarantees broadcasts to a client are never reordered relative to one
    /// another and are never silently dropped under lock contention (see D-Termux-lines
    /// investigation: reordering + a couple of missed `try_write()`s combined to make output
    /// batches vanish permanently on the Android client).
    pub clients: Arc<std::sync::RwLock<HashMap<u64, WsClientInfo>>>,
    pub next_client_id: Arc<std::sync::Mutex<u64>>,
    pub password_hash: Arc<std::sync::RwLock<String>>,
    /// True when a non-empty password is configured; false for auth-key-only mode.
    /// When false, password-based authentication is rejected even if allow list matches.
    pub password_enabled: Arc<std::sync::RwLock<bool>>,
    pub running: Arc<RwLock<bool>>,
    pub shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    pub port: u16,
    /// Bind address (default "0.0.0.0", can be set to "127.0.0.1" for local-only)
    pub bind_addr: String,
    pub allow_list: Arc<std::sync::RwLock<Vec<String>>>,
    /// Single whitelisted host that can connect without password
    /// Set when a user authenticates from an allow-list host
    pub whitelisted_host: Arc<std::sync::RwLock<Option<String>>>,
    /// True if server is running in multiuser mode
    pub multiuser_mode: bool,
    /// Ban list for security (shared with HTTP server)
    pub ban_list: BanList,
    pub tls_acceptor: Option<Arc<tokio_rustls::TlsAcceptor>>,
}

/// Parse a CSV allow-list string into trimmed, non-empty entries.
pub fn parse_allow_list_csv(allow_list: &str) -> Vec<String> {
    allow_list
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

impl WebSocketServer {
    pub fn new(password: &str, port: u16, allow_list: &str, whitelisted_host: Option<String>, multiuser_mode: bool, ban_list: BanList) -> Self {
        let password_hash = hash_password(password);
        // Parse allow list: comma-separated, trimmed entries
        let allow_list_vec: Vec<String> = parse_allow_list_csv(allow_list);
        Self {
            clients: Arc::new(std::sync::RwLock::new(HashMap::new())),
            next_client_id: Arc::new(std::sync::Mutex::new(1)),
            password_hash: Arc::new(std::sync::RwLock::new(password_hash)),
            password_enabled: Arc::new(std::sync::RwLock::new(!password.is_empty())),
            running: Arc::new(RwLock::new(false)),
            shutdown_tx: None,
            port,
            bind_addr: "0.0.0.0".to_string(),
            allow_list: Arc::new(std::sync::RwLock::new(allow_list_vec)),
            whitelisted_host: Arc::new(std::sync::RwLock::new(whitelisted_host)),
            multiuser_mode,
            ban_list,
            tls_acceptor: None,
        }
    }

    /// An instance's client table shares the front's client ids, so a client's id is unique
    /// across every Clay the process runs (`instance::InstanceManager`).
    pub fn with_shared_client_ids(mut self, counter: Arc<std::sync::Mutex<u64>>) -> Self {
        self.next_client_id = counter;
        self
    }

    /// Extract shared connection state for the unified HTTP+WS server.
    /// The HTTP server uses this to hand off WebSocket upgrade requests.
    pub fn connection_state(&self, event_tx: mpsc::Sender<crate::AppEvent>) -> crate::http::WsConnectionState {
        crate::http::WsConnectionState {
            backend: crate::http::Backend::Single { clients: self.clients.clone(), event_tx },
            next_client_id: self.next_client_id.clone(),
            password_hash: self.password_hash.clone(),
            password_enabled: self.password_enabled.clone(),
            allow_list: self.allow_list.clone(),
            whitelisted_host: self.whitelisted_host.clone(),
            ban_list: self.ban_list.clone(),
        }
    }





    /// Get the IP address of a connected client
    pub fn get_client_ip(&self, client_id: u64) -> Option<String> {
        let clients = self.clients.read().unwrap();
        clients.get(&client_id).map(|c| c.ip_address.clone())
    }



    /// Broadcast a message to all authenticated clients (regardless of owner)
    /// Only sends to clients that have received their InitialState to prevent duplicates
    pub fn broadcast_to_all(&self, msg: WsMessage) {
        let world_index = message_world_index(&msg);
        // docs/design/PROTOCOL-ROADMAP.md Step 8 — see broadcast_to_owner.
        let Some(shared_json) = serialize_for_broadcast(&msg) else { return };
        let mut full: Vec<(u64, String)> = Vec::new();
        let mut flush_candidates: Vec<u64> = Vec::new();
        {
            let clients = self.clients.read().unwrap();
            for (&id, client) in clients.iter() {
                // Only broadcast to clients that are authenticated AND have received InitialState
                // This prevents duplicate messages when a client connects while data is streaming
                if client.authenticated && client.received_initial_state {
                    // Bounded channel (docs/design/PROTOCOL-ROADMAP.md Step 3) — see broadcast_to_owner.
                    match client.tx.try_send(Outbound::Shared(shared_json.clone())) {
                        Ok(()) => {
                            if let Some(wi) = world_index {
                                if client.needs_resync.contains(&wi) {
                                    flush_candidates.push(id);
                                }
                            }
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => full.push((id, client.ip_address.clone())),
                        Err(mpsc::error::TrySendError::Closed(_)) => {}
                    }
                }
            }
        }
        for (id, ip) in &full {
            log_channel_full(*id, ip,
                &format!("client={} world={:?} outbound channel full (capacity {}) - message dropped",
                    id, world_index, WS_CLIENT_CHANNEL_CAPACITY));
        }
        let full_ids: Vec<u64> = full.into_iter().map(|(id, _)| id).collect();
        reconcile_resync(&self.clients, world_index, &full_ids, &flush_candidates);
    }

    /// Mark a client as having received its InitialState
    /// After this, the client will receive broadcasts
    pub fn mark_initial_state_sent(&self, client_id: u64) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            client.received_initial_state = true;
        }
    }

    /// Send a message to a specific client. Single-recipient by construction, so this
    /// always carries `Outbound::Message` (docs/design/PROTOCOL-ROADMAP.md Step 8) — there is no
    /// second recipient to share a pre-serialized `Shared` payload with.
    pub fn send_to_client(&self, client_id: u64, msg: WsMessage) {
        let world_index = message_world_index(&msg);
        let outcome = {
            let clients = self.clients.read().unwrap();
            clients.get(&client_id).map(|client| {
                let was_flagged = world_index.map(|wi| client.needs_resync.contains(&wi)).unwrap_or(false);
                (client.tx.try_send(Outbound::Message(Box::new(msg))), client.ip_address.clone(), was_flagged)
            })
        };
        let Some((result, ip, was_flagged)) = outcome else { return };
        match result {
            Ok(()) => {
                if was_flagged {
                    reconcile_resync(&self.clients, world_index, &[], &[client_id]);
                }
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                log_channel_full(client_id, &ip,
                    &format!("client={} world={:?} outbound channel full (capacity {}) - message dropped",
                        client_id, world_index, WS_CLIENT_CHANNEL_CAPACITY));
                reconcile_resync(&self.clients, world_index, &[client_id], &[]);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    /// Send InitialState to a client AND mark received_initial_state = true, in one
    /// lock acquisition — avoids the race where a broadcast lands between sending the
    /// message and setting the flag.
    pub fn send_initial_state_and_mark(&self, client_id: u64, msg: WsMessage) {
        let mut guard = self.clients.write().unwrap();
        if let Some(client) = guard.get_mut(&client_id) {
            // InitialState carries no single world_index to target a resync at (it's the
            // whole-session bootstrap, not a per-world stream), so a `Full` here just gets
            // logged — nothing better to do than let the client hit its auth/keepalive
            // timeout and reconnect, at which point it gets a fresh InitialState anyway.
            // Single-recipient send, so Outbound::Message (docs/design/PROTOCOL-ROADMAP.md Step 8).
            if let Err(mpsc::error::TrySendError::Full(_)) = client.tx.try_send(Outbound::Message(Box::new(msg))) {
                log_channel_full(client_id, &client.ip_address,
                    &format!("client={} InitialState dropped - outbound channel full (capacity {})",
                        client_id, WS_CLIENT_CHANNEL_CAPACITY));
            }
            client.received_initial_state = true;
        }
    }

    /// Record (or seed) a client's per-world delivery ack (docs/design/PROTOCOL-ROADMAP.md Step 2).
    /// Called from the `PongCheck.acked` handler on every liveness reply, and once from
    /// the `AuthRequest.resume` handler on (re)connect so a client that resumes and then
    /// reconnects again immediately isn't re-sent lines it already proved it has. Keeps
    /// the max seen per world so a stale/out-of-order ack can never move the tracked
    /// position backwards.
    pub fn record_acked_seq(&self, client_id: u64, acked: &[(usize, u64)]) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            for &(world_index, seq) in acked {
                let entry = client.acked_seq.entry(world_index).or_insert(0);
                if seq > *entry {
                    *entry = seq;
                }
            }
        }
    }

    /// Remove a client's in-flight download state so the caller can drive it without holding
    /// the clients lock (docs/design/PROTOCOL-ROADMAP.md Phase J).
    ///
    /// Deliberately a `take` and not a clone. The lock must not be held across a send — a
    /// send can block on the outbound channel's internals, and every other WS operation
    /// needs this map — so the pump has to work on an owned copy. Taking guarantees that
    /// while one caller is driving a client's pump, no second caller can obtain the same
    /// state and drive it concurrently: the second `take_push` returns `None`. All dispatch
    /// currently happens in a single `select!` per process so there is no real concurrency
    /// today, but this makes the invariant structural rather than incidental.
    ///
    /// Callers MUST pair this with `put_push`, including on early returns, or the client
    /// silently stops downloading.
    #[allow(dead_code)]
    pub(crate) fn take_push(&self, client_id: u64) -> Option<Box<ScrollbackPush>> {
        let mut clients = self.clients.write().unwrap();
        clients.get_mut(&client_id).and_then(|c| c.push.take())
    }

    /// Return a client's download state after driving it. Drops it on the floor if the
    /// client disconnected in the meantime, which is the correct outcome — a download must
    /// not outlive its connection.
    #[allow(dead_code)]
    pub(crate) fn put_push(&self, client_id: u64, state: Box<ScrollbackPush>) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            client.push = Some(state);
        }
    }

    /// Clear a client's download state without driving it — used when the download aborts.
    #[allow(dead_code)]
    pub(crate) fn clear_push(&self, client_id: u64) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            client.push = None;
        }
    }

    /// `(client_id, when that client next needs attention)` for every client with an active
    /// download. Feeds the shared pacing timer's re-arm so the event loops sleep until there
    /// is genuinely something to do rather than polling.
    ///
    /// A client awaiting a continue is due at its timeout; one that is ready to send is due
    /// immediately; a parked one is not due at all (it is woken by a visibility change, not
    /// by the clock).
    #[allow(dead_code)]
    pub(crate) fn push_deadlines(&self, continue_timeout: std::time::Duration) -> Vec<(u64, std::time::Instant)> {
        let clients = self.clients.read().unwrap();
        clients
            .iter()
            .filter_map(|(&id, c)| {
                let push = c.push.as_ref()?;
                if push.parked {
                    return None;
                }
                match push.inflight {
                    Some((_, sent_at)) => Some((id, sent_at + continue_timeout)),
                    None => Some((id, std::time::Instant::now())),
                }
            })
            .collect()
    }

    /// Free slots in a client's outbound channel. The pump refuses to start a cycle below a
    /// floor, which is the difference between a download that *competes* with live output
    /// and one that *evicts* it: the channel is bounded and a full one discards messages.
    #[allow(dead_code)]
    pub(crate) fn client_channel_capacity(&self, client_id: u64) -> usize {
        let clients = self.clients.read().unwrap();
        clients.get(&client_id).map(|c| c.tx.capacity()).unwrap_or(0)
    }

}

/// Result of auditing one client's ack for one world (docs/design/PROTOCOL-ROADMAP.md Phase C).
/// See `WebSocketServer::evaluate_ack_audit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckAuditOutcome {
    /// Ack matches what the server owes — nothing to do, and nothing worth logging at
    /// normal verbosity (this is the steady state for every world on every keepalive).
    CaughtUp,
    /// Behind, but the ack moved since the previous audit — ordinary in-flight lag on a
    /// busy world, not a stall. Deliberately does not fire.
    Lagging,
    /// Behind at the same position across two consecutive audits: the caller should send
    /// `ResyncRequired { from_seq: acked }`.
    Fired,
    /// Still stuck at the exact seq we already fired a resync for. Suppressed so a seq the
    /// server genuinely cannot deliver (trimmed out of the ring, or consumed by a line that
    /// never reached a broadcast) costs one message rather than one per keepalive forever.
    StillStalled,
    /// Caught up again after a resync had been fired for this world — the audit worked.
    Recovered,
}

impl AckAuditOutcome {
    /// Whether this outcome is worth an unconditional `remote.log` entry. The two steady
    /// states (`CaughtUp`, `Lagging`) are not: with N worlds and M clients they would write
    /// N*M lines every keepalive and drown the log that exists to diagnose this very class
    /// of bug. `Fired`/`StillStalled`/`Recovered` are transitions and are always logged;
    /// the full live picture is available on demand from `/dump`.
    pub fn is_noteworthy(&self) -> bool {
        matches!(self, AckAuditOutcome::Fired | AckAuditOutcome::StillStalled | AckAuditOutcome::Recovered)
    }

    pub fn label(&self) -> &'static str {
        match self {
            AckAuditOutcome::CaughtUp => "ok",
            AckAuditOutcome::Lagging => "lagging",
            AckAuditOutcome::Fired => "RESYNC-SENT",
            AckAuditOutcome::StillStalled => "still-stalled (suppressed)",
            AckAuditOutcome::Recovered => "recovered",
        }
    }
}

/// A server's certificate chain and private key from PEM files - a key in PKCS#8, PKCS#1
/// (RSA) or SEC1 (EC) form. Through rustls's own PEM reader (`rustls::pki_types::pem`):
/// the rustls-pemfile crate this used to need is unmaintained (RUSTSEC-2025-0134).
pub(crate) fn load_pem_cert_and_key(
    cert_file: &str,
    key_file: &str,
) -> Result<(Vec<rustls::pki_types::CertificateDer<'static>>, rustls::pki_types::PrivateKeyDer<'static>), String> {
    use rustls::pki_types::pem::{Error as PemError, PemObject};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_file)
        .map_err(|e| format!("Failed to open cert file '{}': {}", cert_file, e))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Failed to parse cert file '{}': {}", cert_file, e))?;
    if certs.is_empty() {
        return Err(format!("No certificates found in cert file '{}'", cert_file));
    }
    let key = PrivateKeyDer::from_pem_file(key_file).map_err(|e| match e {
        PemError::NoItemsFound => format!("No private key found in key file '{}'", key_file),
        PemError::Io(e) => format!("Failed to open key file '{}': {}", key_file, e),
        e => format!("Failed to parse key file '{}': {}", key_file, e),
    })?;
    Ok((certs, key))
}

impl WebSocketServer {
    /// Decide, for one client, which worlds have fallen behind and need an audit-driven
    /// resync (docs/design/PROTOCOL-ROADMAP.md Phase C). `deliverables` is `(world_index,
    /// deliverable_high_seq)` for every world with real seqs, from
    /// `World::deliverable_high_seq`.
    ///
    /// This is the detector the protocol was missing. `ResyncRequired` previously fired
    /// *only* when this client's outbound channel overflowed (`reconcile_resync`), so the
    /// server had no way to notice a client that had quietly stopped keeping up — every
    /// gap detection lived on the client, in a high-water mark that four separate
    /// server-side ordering bugs were each able to poison. Comparing the client's own
    /// reported ack against what the server knows it owes needs no cooperation from the
    /// client's bookkeeping to be correct.
    ///
    /// Returns `(world_index, acked, deliverable, outcome)` per audited world. Every row is
    /// returned, including the uninteresting ones, so the caller decides what's worth
    /// logging — see `AckAuditOutcome` for which are high-signal.
    ///
    /// Bookkeeping (`audit_prev_acked`/`audit_fired_at`) is updated here, so this must be
    /// called exactly once per audit cycle per client.
    pub fn evaluate_ack_audit(&self, client_id: u64, deliverables: &[(usize, u64)]) -> Vec<(usize, u64, u64, AckAuditOutcome)> {
        let mut clients = self.clients.write().unwrap();
        let Some(client) = clients.get_mut(&client_id) else { return Vec::new() };
        if !client.authenticated || !client.received_initial_state {
            return Vec::new();
        }
        let mut out = Vec::new();
        for &(world_index, deliverable) in deliverables {
            // A world this client has never acked at all is deliberately skipped. That's the
            // "InitialState's aggregate line budget ran out before reaching this world" case
            // (see build_initial_state), which the client's own phase-1 backfill already
            // covers; firing a resync from 0 would instead pull the whole in-memory ring for
            // every such world on every connect.
            let Some(&acked) = client.acked_seq.get(&world_index) else { continue };
            if acked == 0 {
                continue;
            }
            let prev = client.audit_prev_acked.insert(world_index, acked);
            if acked >= deliverable {
                // Caught up. Clear any stall record so a future stall at this same seq is
                // still allowed to fire. Whether this is merely "fine" or an actual recovery
                // depends on whether we had previously fired at this world.
                let had_fired = client.audit_fired_at.remove(&world_index).is_some();
                client.audit_stall_ticks.remove(&world_index);
                out.push((world_index, acked, deliverable,
                    if had_fired { AckAuditOutcome::Recovered } else { AckAuditOutcome::CaughtUp }));
                continue;
            }
            // Behind. Only act once it has been behind at the SAME position across two
            // consecutive audits — a client that is still making progress is just lagging,
            // not stuck, and the lines it hasn't acked yet may well still be in flight.
            let stalled = prev == Some(acked);
            let already_fired_here = client.audit_fired_at.get(&world_index) == Some(&acked);
            let outcome = if !stalled {
                AckAuditOutcome::Lagging
            } else if already_fired_here {
                // Still stuck at the seq we already fired at. Count the tick and re-fire
                // every AUDIT_REFIRE_INTERVAL audits rather than staying silent forever —
                // see `audit_stall_ticks`. The counter resets on the re-fire so the cadence
                // stays even.
                let ticks = client.audit_stall_ticks.entry(world_index).or_insert(0);
                *ticks += 1;
                if *ticks >= AUDIT_REFIRE_INTERVAL {
                    *ticks = 0;
                    AckAuditOutcome::Fired
                } else {
                    AckAuditOutcome::StillStalled
                }
            } else {
                client.audit_fired_at.insert(world_index, acked);
                client.audit_stall_ticks.insert(world_index, 0);
                AckAuditOutcome::Fired
            };
            out.push((world_index, acked, deliverable, outcome));
        }
        out
    }

    /// Read-only snapshot of every authenticated client's ack-audit state, for `/dump`
    /// (docs/design/PROTOCOL-ROADMAP.md Phase C): `(client_id, ip, acked_seq, audit_prev_acked,
    /// audit_fired_at)`. Cloned rather than borrowed so the caller isn't holding the clients
    /// lock while it walks `self.worlds` and writes to a file.
    #[allow(clippy::type_complexity)]
    pub fn ack_audit_snapshot(&self) -> Vec<(u64, String, std::collections::HashMap<usize, u64>, std::collections::HashMap<usize, u64>, std::collections::HashMap<usize, u64>)> {
        let clients = self.clients.read().unwrap();
        let mut out: Vec<_> = clients.iter()
            .filter(|(_, c)| c.authenticated)
            .map(|(&id, c)| (id, c.ip_address.clone(), c.acked_seq.clone(), c.audit_prev_acked.clone(), c.audit_fired_at.clone()))
            .collect();
        out.sort_by_key(|(id, ..)| *id);
        out
    }

    /// Set the client type for a connected client
    pub fn set_client_type(&self, client_id: u64, client_type: RemoteClientType) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            client.client_type = client_type;
        }
    }

    /// Set the viewport height for a connected client
    pub fn set_client_viewport(&self, client_id: u64, height: usize) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            client.viewport_height = height;
        }
    }

    /// Set the current world being viewed by a connected client
    pub fn set_client_world(&self, client_id: u64, world_index: Option<usize>) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            client.current_world = world_index;
        }
    }

    /// Move every client's current world by `moved` (a world was removed: `App::fixup_indices_after_remove`).
    pub fn move_client_worlds(&self, moved: impl Fn(usize) -> usize) {
        let mut clients = self.clients.write().unwrap();
        for client in clients.values_mut() {
            client.current_world = client.current_world.map(&moved);
        }
    }

    /// Set the paused state for a connected client. Returns (was_paused, ip_address, current_world).
    pub fn set_client_paused(&self, client_id: u64, paused: bool) -> Option<(bool, String, Option<usize>)> {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            let was_paused = client.paused;
            client.paused = paused;
            return Some((was_paused, client.ip_address.clone(), client.current_world));
        }
        None
    }

    /// Set the authenticated status for a connected client
    pub fn set_client_authenticated(&self, client_id: u64, authenticated: bool) {
        let mut clients = self.clients.write().unwrap();
        if let Some(client) = clients.get_mut(&client_id) {
            client.authenticated = authenticated;
        }
    }

    /// Get the client type for a connected client
    pub fn get_client_type(&self, client_id: u64) -> Option<RemoteClientType> {
        let clients = self.clients.read().unwrap();
        clients.get(&client_id).map(|c| c.client_type)
    }

    /// Get the minimum viewport height across all clients viewing a specific world
    /// Returns None if no clients are viewing the world
    pub fn min_viewport_for_world(&self, world_index: usize) -> Option<usize> {
        let clients = self.clients.read().unwrap();
        let heights: Vec<usize> = clients.values()
            .filter(|c| c.authenticated && c.received_initial_state)
            .filter(|c| c.current_world == Some(world_index))
            .map(|c| c.viewport_height)
            .filter(|&h| h > 0)
            .collect();
        if heights.is_empty() {
            None
        } else {
            Some(*heights.iter().min().unwrap())
        }
    }

    /// Get list of client IDs viewing a specific world
    pub fn clients_viewing_world(&self, world_index: usize) -> Vec<u64> {
        let clients = self.clients.read().unwrap();
        clients.iter()
            .filter(|(_, c)| c.authenticated && c.received_initial_state)
            .filter(|(_, c)| c.current_world == Some(world_index))
            .map(|(&id, _)| id)
            .collect()
    }

    /// Broadcast a message to all authenticated clients (they filter by world_index client-side).
    ///
    /// This is deliberate, not merely unimplemented (docs/design/PROTOCOL-ROADMAP.md Step 9 investigated
    /// filtering this to `client.current_world == world_index` and rejected it): every connected
    /// client — every browser tab, the GUI, Android — maintains a full local buffer for *every*
    /// world simultaneously, not just the one currently focused (see `app.js`'s `ServerData`
    /// handler, which indexes `worlds[msg.world_index]` unconditionally). That's what makes
    /// switching tabs instant and keeps unseen-line badges live for background worlds. Filtering
    /// server-side by "currently viewed" would silently starve every world a client isn't actively
    /// looking at, which is a regression, not a bandwidth optimization. It also avoids race
    /// conditions where a client switches world locally before the server has processed the
    /// corresponding `SwitchWorld`/`UpdateViewState`.
    /// Uses a single blocking lock acquisition (not try_read+spawn-fallback) so broadcasts to the
    /// same world are never reordered relative to one another (see D-Termux-lines investigation).
    pub fn broadcast_to_world_viewers(&self, _world_index: usize, msg: WsMessage) {
        let world_index = message_world_index(&msg);
        // docs/design/PROTOCOL-ROADMAP.md Step 8 — see broadcast_to_owner.
        let Some(shared_json) = serialize_for_broadcast(&msg) else { return };
        let mut full: Vec<(u64, String)> = Vec::new();
        let mut flush_candidates: Vec<u64> = Vec::new();
        {
            let clients = self.clients.read().unwrap();
            for (&id, client) in clients.iter() {
                if client.authenticated && client.received_initial_state {
                    // Bounded channel (docs/design/PROTOCOL-ROADMAP.md Step 3) — see broadcast_to_owner.
                    match client.tx.try_send(Outbound::Shared(shared_json.clone())) {
                        Ok(()) => {
                            if let Some(wi) = world_index {
                                if client.needs_resync.contains(&wi) {
                                    flush_candidates.push(id);
                                }
                            }
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => full.push((id, client.ip_address.clone())),
                        Err(mpsc::error::TrySendError::Closed(_)) => {}
                    }
                }
            }
        }
        for (id, ip) in &full {
            log_channel_full(*id, ip,
                &format!("client={} world={:?} outbound channel full (capacity {}) - message dropped",
                    id, world_index, WS_CLIENT_CHANNEL_CAPACITY));
        }
        let full_ids: Vec<u64> = full.into_iter().map(|(id, _)| id).collect();
        reconcile_resync(&self.clients, world_index, &full_ids, &flush_candidates);
    }

    /// Configure TLS for WSS support
    pub fn configure_tls(&mut self, cert_file: &str, key_file: &str) -> Result<(), Box<dyn std::error::Error>> {
        let (certs, key) = load_pem_cert_and_key(cert_file, key_file)?;

        // Build TLS config
        let config = crate::platform::danger_rustls::server_config(certs, key)
            .map_err(|e| format!("Failed to build TLS config: {}", e))?;

        self.tls_acceptor = Some(Arc::new(tokio_rustls::TlsAcceptor::from(Arc::new(config))));
        Ok(())
    }

    pub fn update_allow_list(&self, allow_list: &str) {
        let allow_list_vec: Vec<String> = allow_list
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        // Clear whitelisted host if the new allow list no longer earns it the trust
        {
            let mut whitelist = self.whitelisted_host.write().unwrap();
            if let Some(ref host) = *whitelist {
                if !earns_whitelist(host, &allow_list_vec) {
                    *whitelist = None;
                }
            }
        }
        *self.allow_list.write().unwrap() = allow_list_vec;
    }

    /// Update the password hash on the running server (takes effect for new connections)
    pub fn update_password(&self, password: &str) {
        *self.password_hash.write().unwrap() = hash_password(password);
        *self.password_enabled.write().unwrap() = !password.is_empty();
    }

    /// End every session but `keep`'s (the one that made the change) after the password or
    /// the auth key changed: whoever still has a good credential comes back by itself, a lost
    /// phone doesn't. Whichever credential each used, and connections still at the login too.
    /// The peer logins stay - no credential let them in - and the whitelisted host loses its
    /// place, or it would come straight back with no login. Nothing more is sent to an ended
    /// session from this moment; its own loop closes the socket.
    pub fn end_sessions(&self, keep: u64) -> usize {
        let mut ended = Vec::new();
        {
            let mut clients = self.clients.write().unwrap();
            *self.whitelisted_host.write().unwrap() = None;
            for (&id, client) in clients.iter_mut() {
                if id == keep || client.peer_login {
                    continue;
                }
                client.authenticated = false;
                client.received_initial_state = false;
                client.end.end();
                ended.push(client.ip_address.clone());
            }
        }
        for ip in &ended {
            crate::http::log_remote_event("WS-SESSION-ENDED", ip, "the password or auth key changed");
        }
        ended.len()
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// True for an address that can only be this machine (IPv4-mapped loopback included).
pub fn is_loopback_ip(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_loopback(),
        std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
    }
}

/// Whether a successful login from `ip` makes it the trusted host whose later
/// connections skip the login (`whitelisted_host`). Never a loopback address: every
/// account on the machine, and every SSH user's tunnel, connects from there, and the
/// GUIs log in over it at every start, so a `*` or `localhost` allow list used to open
/// loopback to all of them (security fix 2026-12-03). Never by a bare `*` either: only a
/// specific allow-list entry earns it, as only a specific entry exempts from bans (D6) -
/// `*` means "anyone may reach the login", and an address shared by many (a carrier's
/// NAT) would let them all in.
pub fn earns_whitelist(ip: &str, allow_list: &[String]) -> bool {
    if whitelist_never_for(ip) {
        return false;
    }
    let specific: Vec<String> = allow_list.iter().filter(|p| p.trim() != "*").cloned().collect();
    !specific.is_empty() && is_ip_in_allow_list(ip, &specific)
}

/// Whether a connection from `ip` is let in without a login by `whitelisted`: only when
/// it is that host, and never for a loopback address (`earns_whitelist`), whatever was
/// stored.
pub fn whitelist_admits(ip: &str, whitelisted: Option<&str>) -> bool {
    !whitelist_never_for(ip) && whitelisted == Some(ip)
}

fn whitelist_never_for(ip: &str) -> bool {
    match ip.parse::<std::net::IpAddr>() {
        Ok(addr) => is_loopback_ip(&addr),
        Err(_) => ip.eq_ignore_ascii_case("localhost"),
    }
}

/// Whether an `AuthRequest` may carry a bare password hash / raw auth key (no
/// challenge-response). Those replay, so they are accepted only from loopback.
pub fn plain_credential_allowed(uses_challenge: bool, peer: &std::net::IpAddr) -> bool {
    uses_challenge || is_loopback_ip(peer)
}

/// Hash a password using SHA-256
pub fn hash_password(password: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(password.as_bytes());
    hex::encode(hasher.finalize())
}

/// Compute SHA256(stored_hash + challenge) for challenge-response auth verification
/// The random bytes in a login challenge (`ServerHello.challenge`, hex: 64 characters).
/// **Never 16** (32 characters, as it was until 1.7.40): a CLAY-KNOCK nonce is 32 bytes
/// and its answer is this same hash, so a 32-character challenge could be handed to a
/// client as a knock nonce before TLS and the answer used to log in
/// (`http::knock_nonce_could_be_login_challenge`, security review 2026-11-21). Clients
/// hash the challenge as the string it is, whatever its length.
pub const LOGIN_CHALLENGE_BYTES: usize = 32;

/// A fresh login challenge, or `None` when the random source fails (the connection is
/// then refused: a predictable challenge would let a recorded answer be replayed).
pub fn new_login_challenge() -> Option<String> {
    let mut bytes = [0u8; LOGIN_CHALLENGE_BYTES];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(hex::encode(bytes))
}

pub fn hash_with_challenge(stored_hash: &str, challenge: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(stored_hash.as_bytes());
    hasher.update(challenge.as_bytes());
    hex::encode(hasher.finalize())
}

/// Returns true if an allow list pattern is a hostname pattern (e.g. "*.rd.shawcable.net")
/// rather than an IP pattern (e.g. "192.168.1.*").
pub fn is_hostname_pattern(pattern: &str) -> bool {
    let p = pattern.trim();
    if p == "*" || p == "localhost" || p == "127.0.0.1" || p == "::1" {
        return false;
    }
    // Hostname wildcard prefix, or any alphabetic character (rules out pure IP patterns)
    p.starts_with("*.") || p.chars().any(|c| c.is_ascii_alphabetic())
}

/// Match a resolved hostname against a hostname pattern (case-insensitive).
/// Supports exact match and `*.suffix` wildcard (matches one or more subdomain labels).
fn matches_hostname_pattern(hostname: &str, pattern: &str) -> bool {
    let hn = hostname.trim().to_ascii_lowercase();
    let pat = pattern.trim().to_ascii_lowercase();
    if let Some(suffix) = pat.strip_prefix("*.") {
        // *.example.com matches foo.example.com but not example.com itself
        hn.ends_with(&format!(".{suffix}"))
    } else {
        hn == pat
    }
}

/// Check if an IP or its resolved hostname is in the allow list.
/// Handles both IP patterns (e.g. `192.168.1.*`) and hostname patterns (e.g. `*.example.com`).
/// Pass `hostname` as the result of a reverse DNS lookup when hostname patterns are present.
pub fn is_in_allow_list(ip: &str, hostname: Option<&str>, allow_list: &[String]) -> bool {
    let normalized_ip = if ip == "127.0.0.1" || ip == "::1" { "localhost" } else { ip };

    for pattern in allow_list {
        let trimmed = pattern.trim();

        // Bare "*" matches everything
        if trimmed == "*" {
            return true;
        }

        let normalized_pattern = if trimmed == "127.0.0.1" || trimmed == "::1" { "localhost" } else { trimmed };

        if is_hostname_pattern(normalized_pattern) {
            // Match against resolved hostname
            if let Some(hn) = hostname {
                if matches_hostname_pattern(hn, normalized_pattern) {
                    return true;
                }
            }
        } else if let Some(prefix) = normalized_pattern.strip_suffix('*') {
            // IP wildcard: reject overly broad patterns (must have at least 4 chars and a dot)
            if prefix.len() < 4 || !prefix.contains('.') {
                continue;
            }
            if normalized_ip.starts_with(prefix) {
                return true;
            }
        } else if normalized_ip == normalized_pattern {
            return true;
        }
    }
    false
}

/// Check if an IP address is in the allow list (IP patterns only; no hostname lookup).
pub fn is_ip_in_allow_list(ip: &str, allow_list: &[String]) -> bool {
    is_in_allow_list(ip, None, allow_list)
}

/// What a WebSocket handshake's `Origin` says about who opened it. A browser always sends
/// one, and a page can't choose it; every other client of Clay's sends none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageOrigin {
    /// No `Origin`: not a web page.
    NoPage,
    /// The page came from the address it connects to: Clay's own.
    Own,
    /// A page of another web site.
    OtherSite,
    /// Not a web address: the Android app's `file://`, Termux's `clay://`, or `null`,
    /// which any site can have too (a sandboxed frame).
    Unnamed,
}

/// Compare a handshake's `Origin` with the `Host` it asked for. Names of this machine
/// (`localhost`, `127.0.0.1`, `[::1]`) count as one host; the port must agree as well.
pub fn page_origin(origin: Option<&str>, host: Option<&str>) -> PageOrigin {
    let Some(origin) = origin.map(|o| o.trim().to_ascii_lowercase()) else { return PageOrigin::NoPage };
    let (page, default_port) = if let Some(rest) = origin.strip_prefix("https://") {
        (rest, "443")
    } else if let Some(rest) = origin.strip_prefix("http://") {
        (rest, "80")
    } else {
        return PageOrigin::Unnamed;
    };
    // "name", "name:port", "[v6]:port"
    let split = |address: &str| -> (String, String) {
        match address.rsplit_once(':') {
            Some((name, port)) if !port.contains(']') => (name.to_string(), port.to_string()),
            _ => (address.to_string(), default_port.to_string()),
        }
    };
    let (page_name, page_port) = split(page);
    let (host_name, host_port) = split(&host.unwrap_or("").trim().to_ascii_lowercase());
    let same_name = page_name == host_name
        || (crate::util::is_loopback_host(&page_name) && crate::util::is_loopback_host(&host_name));
    if !page_name.is_empty() && same_name && page_port == host_port { PageOrigin::Own } else { PageOrigin::OtherSite }
}

/// Look up an address's name for the allow list's hostname patterns, and believe it only
/// when the name leads back to the address. Whoever owns an address writes its reverse
/// record and can put any name there (security review 2026-12-21), but only the name's own
/// domain says which addresses it has. `None`: no name, or one that doesn't lead back.
pub async fn reverse_dns_lookup(ip: &str) -> Option<String> {
    let ip_owned = ip.to_string();
    tokio::task::spawn_blocking(move || {
        use std::net::ToSocketAddrs;
        let name = reverse_dns_lookup_blocking(&ip_owned)?;
        let addresses: Vec<std::net::IpAddr> = (name.as_str(), 0).to_socket_addrs().ok()?.map(|a| a.ip()).collect();
        if name_leads_back(&ip_owned, &addresses) {
            return Some(name);
        }
        crate::http::log_remote_event("DNS-MISMATCH", &ip_owned, &format!("calls itself {name}, which doesn't lead back to it"));
        None
    })
        .await
        .ok()
        .flatten()
}

/// Whether the addresses a name resolves to include the one that claimed the name.
fn name_leads_back(ip: &str, addresses: &[std::net::IpAddr]) -> bool {
    ip.parse::<std::net::IpAddr>().is_ok_and(|ip| addresses.iter().any(|a| a.to_canonical() == ip.to_canonical()))
}

#[cfg(unix)]
fn reverse_dns_lookup_blocking(ip: &str) -> Option<String> {
    use std::net::IpAddr;
    use std::str::FromStr;

    let addr = IpAddr::from_str(ip).ok()?;
    let mut host_buf = vec![0u8; 256];

    let ret = match addr {
        IpAddr::V4(v4) => unsafe {
            let mut sa: libc::sockaddr_in = std::mem::zeroed();
            sa.sin_family = libc::AF_INET as libc::sa_family_t;
            sa.sin_addr.s_addr = u32::from_ne_bytes(v4.octets());
            libc::getnameinfo(
                &sa as *const libc::sockaddr_in as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                host_buf.as_mut_ptr() as *mut libc::c_char,
                host_buf.len() as _,
                std::ptr::null_mut(), 0, 0,
            )
        },
        IpAddr::V6(v6) => unsafe {
            let mut sa: libc::sockaddr_in6 = std::mem::zeroed();
            sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            sa.sin6_addr.s6_addr = v6.octets();
            libc::getnameinfo(
                &sa as *const libc::sockaddr_in6 as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                host_buf.as_mut_ptr() as *mut libc::c_char,
                host_buf.len() as _,
                std::ptr::null_mut(), 0, 0,
            )
        },
    };

    if ret != 0 { return None; }
    let end = host_buf.iter().position(|&b| b == 0).unwrap_or(host_buf.len());
    let hostname = String::from_utf8(host_buf[..end].to_vec()).ok()?;
    // getnameinfo returns the IP string when no PTR record exists — filter it out
    if hostname == ip || hostname.is_empty() { None } else { Some(hostname) }
}

#[cfg(not(unix))]
fn reverse_dns_lookup_blocking(_ip: &str) -> Option<String> {
    None
}

/// Check if any entry in a CSV allow list string contains a bare "*" wildcard.
pub fn allow_list_has_wildcard(allow_list: &str) -> bool {
    allow_list.split(',').any(|s| s.trim() == "*")
}

/// A fresh client's entry in a Clay's client table.
pub(crate) fn new_client_info(tx: mpsc::Sender<Outbound>, client_ip: &str, authenticated: bool, username: Option<String>) -> WsClientInfo {
    WsClientInfo {
        authenticated,
        tx,
        peer_login: false,
        end: Default::default(),
        current_world: None,
        username,
        received_initial_state: false,
        client_type: RemoteClientType::Web,  // Default, updated by ClientTypeDeclaration
        viewport_height: 24,  // Default, updated by UpdateViewState
        ip_address: client_ip.to_string(),
        connected_at: std::time::Instant::now(),
        last_activity: std::time::Instant::now(),
        paused: false,
        acked_seq: std::collections::HashMap::new(),
        audit_prev_acked: std::collections::HashMap::new(),
        audit_fired_at: std::collections::HashMap::new(),
        audit_stall_ticks: std::collections::HashMap::new(),
        push: None,
        needs_resync: std::collections::HashSet::new(),
    }
}

/// Join an instance for a logged-in connection (`Backend::Multi`). The manager's `attach`
/// may start the instance - a thread, an App, its files - so it runs off the async workers.
async fn attach_to(attacher: &Arc<dyn crate::http::Attacher>, who: crate::http::Principal, client_id: u64) -> Result<crate::http::Attached, crate::http::Refused> {
    let attacher = attacher.clone();
    match tokio::task::spawn_blocking(move || attacher.attach(who, client_id)).await {
        Ok(result) => result,
        Err(_) => Err(crate::http::Refused::InstanceFailed("the attach task failed".to_string())),
    }
}

/// Check a login, off the async threads if it may take a moment (`Login::is_slow`).
async fn checked(
    login: crate::login2::Login,
    check: impl FnOnce(&crate::login2::Login) -> Option<crate::login2::Fits> + Send + 'static,
) -> Option<crate::login2::Fits> {
    if !login.is_slow() {
        return check(&login);
    }
    tokio::task::spawn_blocking(move || check(&login)).await.ok().flatten()
}

/// One WebSocket client, shown by the address it connected from and offered the old login
/// only (`handle_ws_client_shown` with neither): what the tests drive.
#[allow(clippy::too_many_arguments)]
pub async fn handle_ws_client<S>(
    stream: S,
    client_id: u64,
    backend: crate::http::Backend,
    password_hash: impl Into<LoginHash>,
    password_enabled: bool,
    allow_list: Arc<std::sync::RwLock<Vec<String>>>,
    whitelisted_host: Arc<std::sync::RwLock<Option<String>>>,
    client_addr: std::net::SocketAddr,
    ban_list: BanList,
    knocked: bool,
    peer_verified: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    handle_ws_client_shown(stream, client_id, backend, password_hash, password_enabled, allow_list, whitelisted_host, client_addr, ban_list, knocked, peer_verified, None, None).await
}

/// Handle a single WebSocket client connection.
///
/// Two phases. Before the login the connection belongs to nobody: with a
/// `Backend::Single` it is already in the one Clay's client table (as it always was),
/// with a `Backend::Multi` it has a table of its own with just itself in it. The login
/// names the Clay - a password or key for a user, nothing at all for a clay_web visitor -
/// and `attach` hands over that Clay's table and event channel; from then on the
/// connection is an ordinary client of an ordinary Clay.
#[allow(clippy::too_many_arguments)]
pub async fn handle_ws_client_shown<S>(
    stream: S,
    client_id: u64,
    backend: crate::http::Backend,
    password_hash: impl Into<LoginHash>,
    password_enabled: bool,
    allow_list: Arc<std::sync::RwLock<Vec<String>>>,
    whitelisted_host: Arc<std::sync::RwLock<Option<String>>>,
    client_addr: std::net::SocketAddr,
    ban_list: BanList,
    // True when this connection already passed the CLAY-KNOCK v1 preamble (D4,
    // docs/design/SECURITY-ROADMAP.md) at accept time. A knocked device has proven it holds a
    // currently-valid auth key (a revoked key fails the knock) — see the "not in allow
    // list" rejection below for why that matters here.
    knocked: bool,
    // True when the connection came through the SSH Pipe (`src/sshpipe.rs`): the operating
    // system said the peer is the account running this Clay. Its login needs no credential
    // (on a single Clay only: the many Clays of clay_multi/clay_web share one account).
    peer_verified: bool,
    // The address to show for this client in place of `client_addr`'s (`/remote`, the
    // logs, `%host%`): where an SSH Pipe connection's SSH login came from, as its bridge
    // said (`sshpipe::read_origin`). Shown only - every rule below goes by `client_addr`.
    shown_as: Option<String>,
    // What the login tied to this server's certificate is checked against (src/login2.rs).
    // `None`: not offered - the SSH Pipe and clay_web check no password.
    door: Option<crate::login2::Door>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use futures::{SinkExt, StreamExt};
    use crate::http::{Backend, MultiLogin, Principal};

    let password_hash: LoginHash = password_hash.into();
    let is_single = matches!(backend, Backend::Single { .. });
    // The client is asked for a username (ServerHello.multiuser_mode) when the login is a
    // user's; a visitor's page never is.
    let multiuser_mode = matches!(backend, Backend::Multi { login: MultiLogin::Users, .. });

    let client_ip = client_addr.ip().to_string();
    // What the client table and `/remote` show: the address an SSH Pipe connection's
    // login came from when its bridge said one, else the address it connected from. Only
    // a connection the operating system vouched for is believed even that far.
    let shown_ip = shown_as.filter(|_| peer_verified).unwrap_or_else(|| client_ip.clone());

    // Localhost always allowed for password auth (embedded GUI connects via 127.0.0.1)
    let is_localhost = client_ip == "127.0.0.1" || client_ip == "::1";

    // Check allow list for non-auth-key connections.
    // Auth key validation happens later (after WS handshake) and always bypasses allow list.
    // Here we just check if the IP is eligible for password-based auth.
    let in_allow_list = is_localhost || {
        // Determine if any hostname patterns require a reverse DNS lookup
        let has_hostname_patterns = {
            let allow_list_guard = allow_list.read().unwrap();
            allow_list_guard.iter().any(|p| is_hostname_pattern(p.trim()))
        };
        let hostname = if has_hostname_patterns {
            reverse_dns_lookup(&client_ip).await
        } else {
            None
        };
        let allow_list_guard = allow_list.read().unwrap();
        is_in_allow_list(&client_ip, hostname.as_deref(), &allow_list_guard)
    };
    // D5 (docs/design/SECURITY-ROADMAP.md): an empty allow list means password auth is allowed from
    // anywhere — it does NOT mean "in the list". Used below to skip the allow-list
    // rejection entirely when no list is configured.
    let allow_list_is_empty = !is_localhost && {
        let allow_list_guard = allow_list.read().unwrap();
        allow_list_guard.is_empty()
    };
    // B1 (security remediation): cap message/frame size so an unauthenticated client
    // can't pin large buffers pre-auth (the whole frame is buffered and serde_json-parsed
    // before AuthRequest is checked, below). NOTE: tungstenite enforces this cap
    // symmetrically - it also bounds the daemon's own OUTBOUND sends on this same
    // WebSocketConfig, including InitialState (see build_initial_state / ws_send_
    // initial_state_and_mark). The original 256 KiB was sized only against small
    // legitimate *inbound* client messages (commands, settings pushes) and didn't
    // account for that; a busy multi-world daemon's InitialState can genuinely exceed
    // it, which made ws_sink.send(...) fail and silently kill the connection right
    // after a successful auth (see the WS-SEND-FAIL logging below). 2 MiB/256 KiB still
    // bounds per-connection memory for a pre-auth sender comfortably (and is backed by
    // build_initial_state's own aggregate line budget, which keeps InitialState well
    // under this regardless of world count).
    let ws_config = WebSocketConfig {
        max_message_size: Some(2 * 1024 * 1024),
        max_frame_size: Some(256 * 1024),
        ..Default::default()
    };
    // The handshake: bounded, or half a request held its slot for good; and it says which
    // page is asking (security review 2026-12-21). A login from loopback is never banned, so
    // there a page of another site - any page open in a browser on this machine can reach
    // ws://127.0.0.1 - is refused outright, not left to guess the password. The pipe and
    // clay_web (no login to guess) are let be.
    let anonymous = matches!(backend, Backend::Multi { login: MultiLogin::Anonymous, .. });
    let mut page = PageOrigin::NoPage;
    let handshake = accept_hdr_async_with_config(
        stream,
        |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
            let header = |name: &str| req.headers().get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
            let origin = header("origin");
            page = page_origin(origin.as_deref(), header("host").as_deref());
            if page == PageOrigin::OtherSite && is_loopback_ip(&client_addr.ip()) && !peer_verified && !anonymous {
                crate::http::log_remote_event("WS-ORIGIN-REJECT", &client_ip,
                    &format!("a page of {} asked for this Clay", origin.as_deref().unwrap_or("?")));
                let mut refused = tokio_tungstenite::tungstenite::handshake::server::ErrorResponse::new(None);
                *refused.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN;
                return Err(refused);
            }
            Ok(resp)
        },
        Some(ws_config),
    );
    let handshake_limit = std::time::Duration::from_secs(crate::http::READ_TIMEOUT_SECS);
    let ws_stream = match tokio::time::timeout(handshake_limit, handshake).await {
        Ok(Ok(ws)) => ws,
        Ok(Err(e)) => {
            return Err(e.into());
        }
        Err(_) => {
            crate::http::log_remote_event("WS-HANDSHAKE-TIMEOUT", &client_ip, "the request was never finished");
            return Err("WebSocket handshake timed out".into());
        }
    };
    let (mut ws_sink, mut ws_source) = ws_stream.split();

    // Create channel for sending messages to this client. Bounded (docs/design/PROTOCOL-ROADMAP.md
    // Step 3) — see WS_CLIENT_CHANNEL_CAPACITY for sizing rationale.
    let (tx, mut rx) = mpsc::channel::<Outbound>(WS_CLIENT_CHANNEL_CAPACITY);

    // The client table and event channel this connection belongs to: a single Clay's from
    // the start; with a `Backend::Multi` the instance's, known only once the login names
    // it (`attach`), and until then a table of this connection's own.
    let (mut clients, mut event_tx) = match &backend {
        Backend::Single { clients, event_tx } => (clients.clone(), Some(event_tx.clone())),
        Backend::Multi { .. } => (Arc::new(std::sync::RwLock::new(HashMap::new())), None),
    };
    // What the instance handed out at the attach, given back when the connection ends.
    let mut ticket: Option<crate::http::Ticket> = None;

    // Generate random challenge for challenge-response auth. Fail closed: an all-zero
    // (or otherwise predictable) challenge would let an attacker who knows a user's
    // password hash replay a precomputed response, so refuse the connection outright
    // rather than proceeding with a weak/default challenge (C2, security remediation).
    let Some(challenge) = new_login_challenge() else {
        crate::http::log_remote_event("WS-REJECT", &client_ip, "rng failure generating auth challenge");
        return Err("failed to generate secure auth challenge".into());
    };

    // Send ServerHello immediately to tell client about multiuser mode
    let peer_login = peer_verified && is_single;
    try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::ServerHello { multiuser_mode, challenge: challenge.clone(), peer_login, login2: door.as_ref().map(crate::login2::Door::offer) });

    // Add client to clients map (auto-authenticated if whitelisted: a login from an
    // address the allow list names lets its next ones in without). A single Clay's rule
    // only, as a server of many has no one user to let in by address - and never a web page
    // but Clay's own: any site open in a browser at that address could connect and be in.
    // Asked with the table locked, so `end_sessions` either ends this one or came first.
    let end: Arc<SessionEnd> = Default::default();
    let is_whitelisted;
    {
        let mut clients_guard = clients.write().unwrap();
        is_whitelisted = is_single
            && matches!(page, PageOrigin::NoPage | PageOrigin::Own)
            && whitelist_admits(&client_ip, whitelisted_host.read().unwrap().as_deref());
        let info = new_client_info(tx.clone(), &shown_ip, is_whitelisted, None);
        clients_guard.insert(client_id, WsClientInfo { peer_login, end: end.clone(), ..info });
    }

    // Log connection
    crate::http::log_remote_event("WS-CONNECT", &client_ip,
        &format!("whitelisted={}", is_whitelisted));

    // Notify app of new connection (a single Clay's; an instance hears at the attach)
    if let Some(etx) = &event_tx {
        let _ = etx.send(AppEvent::WsClientConnected(client_id)).await;
    }

    // If auto-authenticated via whitelist, send success response and trigger initial state
    if is_whitelisted {
        let response = WsMessage::AuthResponse {
            success: true,
            error: None,
            username: None,
            multiuser_mode,
            // Not the answer to a login: src/login2.rs `BY_ADDRESS`.
            login2_proof: door.as_ref().map(|_| crate::login2::BY_ADDRESS.to_string()),
        };
        try_send_local(&clients, client_id, &tx, &client_ip, response);
        // Create a fake AuthRequest to trigger initial state send
        if let Some(etx) = &event_tx {
            let _ = etx.send(AppEvent::WsClientMessage(client_id, Box::new(WsMessage::AuthRequest { username: None, password_hash: String::new(), current_world: None, auth_key: None, request_key: false, challenge_response: false, resume: Vec::new(), resume_epochs: Vec::new(), client_version: String::new(), client_uid: String::new(), instance_id: String::new(), interface_key: String::new(), login2: None }))).await;
        }
    }

    // Combined receive/send/keepalive loop.
    // Auth deadline: absolute — unauthenticated clients have WS_AUTH_TIMEOUT_SECS to authenticate.
    // Keepalive: idle authenticated clients receive a protocol-level Ping every
    // WS_KEEPALIVE_INTERVAL_SECS; no Pong within WS_PONG_TIMEOUT_SECS = dead peer, disconnect.
    //
    // Both `keepalive_deadline` and `pong_deadline` are absolute instants, advanced only on
    // a real state transition (Ping just sent / Pong received) — never recomputed as a flat
    // "N seconds from now" on every loop iteration. That used to be the bug here: `sleep_dur`
    // was a fresh `Duration::from_secs(...)` each time, and `tokio::select!` re-enters this
    // loop (recomputing sleep_dur from scratch) whenever ANY arm fires — most commonly
    // `rx.recv()` delivering MUD output. On a world producing output more than once a minute,
    // the keepalive Ping was therefore never sent and a dead-but-locally-still-writable
    // connection was never detected (D-Termux-lines investigation).
    let auth_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(WS_AUTH_TIMEOUT_SECS);
    let mut keepalive_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(WS_KEEPALIVE_INTERVAL_SECS);
    let mut pong_deadline: Option<tokio::time::Instant> = None;
    let mut login_attempts = 0u32;

    loop {
        if end.is_ended() {
            // The password or the key changed (`end_sessions`): a proper close, so the
            // client knows at once and logs in again if it can.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), ws_sink.close()).await;
            break;
        }
        let authed = {
            let clients_guard = clients.read().unwrap();
            clients_guard.get(&client_id).map(|c| c.authenticated).unwrap_or(false)
        };

        let sleep_dur = if !authed {
            let remaining = auth_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                crate::http::log_remote_event("WS-AUTH-TIMEOUT", &client_ip, "unauthenticated grace period expired");
                break;
            }
            remaining
        } else if let Some(pd) = pong_deadline {
            pd.saturating_duration_since(tokio::time::Instant::now())
        } else {
            keepalive_deadline.saturating_duration_since(tokio::time::Instant::now())
        };

        tokio::select! {
            _ = end.ended() => continue,
            Some(first) = rx.recv() => {
                // Everything queued goes out in one write: each message is fed to the
                // sink and the socket flushed once at the end - one TLS record and one
                // syscall per batch rather than per message, which is what a flood of a
                // few hundred lines used to cost a remote client.
                let mut batch = vec![first];
                while batch.len() < WS_WRITE_BATCH_MAX {
                    match rx.try_recv() {
                        Ok(m) => batch.push(m),
                        Err(_) => break,
                    }
                }
                let mut failed = false;
                // A client that stops reading blocks these writes. One not yet logged in
                // may not hold its place past the login deadline that way, and an ended
                // session goes at once; a logged-in one on a slow link takes its time.
                let write = async {
                for outbound in batch {
                    // docs/design/PROTOCOL-ROADMAP.md Step 8: `Outbound::Shared` carries JSON that was
                    // already successfully serialized once, up front, by whichever broadcast
                    // call site produced it (see `serialize_for_broadcast`) - so there is no
                    // serialization step (and no WS-SERIALIZE-FAIL path) here for it, unlike
                    // the `Message` arm below which still serializes individually exactly as
                    // every send did before this step.
                    let send_outcome: Result<(String, usize), ()> = match outbound {
                        Outbound::Shared(json) => {
                            let msg_len = json.len();
                            Ok((json.to_string(), msg_len))
                        }
                        Outbound::Message(msg) => {
                            match serde_json::to_string(&msg) {
                                Ok(json) => {
                                    let msg_len = json.len();
                                    Ok((json, msg_len))
                                }
                                Err(e) => {
                                    // docs/design/PROTOCOL-ROADMAP.md Step 4: was previously silent - a serialization
                                    // failure here (e.g. a NaN/Infinity float slipping into a settings
                                    // message) vanished with zero trace, right after successfully being
                                    // dequeued, as if the message had been delivered. Log which message
                                    // *variant* failed (never the full Debug dump - some variants, e.g.
                                    // UpdateWorldSettings/AuthRequest, carry a plaintext password field
                                    // per CLAUDE.md's password-handling rule, so only the part of the
                                    // Debug output before the first field list is kept). The message is
                                    // dropped (not retried - a value that can't serialize now won't
                                    // serialize later) but the connection stays up.
                                    let debug_str = format!("{:?}", msg);
                                    let variant = debug_str.split(['{', '(']).next().unwrap_or(&debug_str).trim();
                                    crate::http::log_remote_event("WS-SERIALIZE-FAIL", &client_ip,
                                        &format!("variant={}: {}", variant, e));
                                    debug_log(true, &format!(
                                        "WS-SERIALIZE-FAIL: client={} variant={}: {}", client_ip, variant, e));
                                    Err(())
                                }
                            }
                        }
                    };
                    if let Ok((json, msg_len)) = send_outcome {
                        if let Err(e) = ws_sink.feed(WsRawMessage::Text(json)).await {
                            // Was previously silent - a send failure here (e.g. exceeding
                            // ws_config's max_message_size above) killed the connection right
                            // after a successful auth with zero trace in either log.
                            crate::http::log_remote_event("WS-SEND-FAIL", &client_ip,
                                &format!("{} bytes: {}", msg_len, e));
                            debug_log(is_debug_enabled(), &format!(
                                "WS-SEND-FAIL: client={} {} bytes: {}", client_ip, msg_len, e));
                            failed = true;
                            break;
                        }
                    }
                }
                if !failed {
                    if let Err(e) = ws_sink.flush().await {
                        crate::http::log_remote_event("WS-SEND-FAIL", &client_ip, &format!("flush: {}", e));
                        debug_log(is_debug_enabled(), &format!("WS-SEND-FAIL: client={} flush: {}", client_ip, e));
                        failed = true;
                    }
                }
                };
                let cut_short = tokio::select! {
                    _ = write => false,
                    _ = end.ended() => true,
                    _ = tokio::time::sleep_until(auth_deadline), if !authed => {
                        crate::http::log_remote_event("WS-AUTH-TIMEOUT", &client_ip, "unauthenticated and not reading");
                        true
                    }
                };
                if failed || cut_short {
                    break;
                }
                // docs/design/PROTOCOL-ROADMAP.md Step 3: draining `outbound` out of `rx` just freed
                // slots in this client's channel. If an earlier broadcast overflowed it
                // and left a `ResyncRequired` undelivered (`needs_resync`), this is
                // exactly the moment - right after a successful send, from the same
                // task that owns and drains this channel - to retry it, without any
                // risk of the lock-nesting/deadlock that ruled out doing this from
                // inside the sync fan-out functions themselves.
                let pending_worlds: Vec<usize> = {
                    let guard = clients.read().unwrap();
                    guard.get(&client_id).map(|c| c.needs_resync.iter().copied().collect()).unwrap_or_default()
                };
                for wi in pending_worlds {
                    reconcile_resync(&clients, Some(wi), &[], &[client_id]);
                }
            }
            msg_result = ws_source.next() => {
            match msg_result {
            Some(Ok(WsRawMessage::Text(text))) => {
                match serde_json::from_str::<WsMessage>(&text) {
                    Ok(ws_msg) => {
                    match &ws_msg {
                        WsMessage::AuthRequest { username, password_hash: client_hash, auth_key, request_key, challenge_response: uses_challenge, ref client_version, login2, .. } => {
                            use crate::login2::{Fits, Kind, Login, Secret};
                            let login2_kind = login2.as_ref().map(|a| a.kind);
                            let has_key = auth_key.as_ref().map(|k| !k.is_empty()).unwrap_or(false) || login2_kind == Some(Kind::Key);
                            let has_pw = !client_hash.is_empty() || login2_kind == Some(Kind::Password);
                            crate::http::log_remote_event("WS-AUTH", &client_ip,
                                &format!("has_key={}, has_password={}, challenge={}, login2={}", has_key, has_pw, uses_challenge, login2.is_some()));

                            // The SSH Pipe: the operating system vouched for the peer being
                            // the account running this Clay, which can read the password's
                            // key in ~/.clay anyway - no credential asked for, no address
                            // trusted for later, nothing for the ban list.
                            if peer_login {
                                crate::http::log_remote_event("PEER-LOGIN", &shown_ip,
                                    if client_version.is_empty() { "-" } else { client_version.as_str() });
                                if let Some(client) = clients.write().unwrap().get_mut(&client_id) {
                                    client.authenticated = true;
                                }
                                try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::AuthResponse {
                                    success: true,
                                    error: None,
                                    username: None,
                                    multiuser_mode,
                                    login2_proof: None,
                                });
                                let wants_key = *request_key;
                                if let Some(etx) = &event_tx {
                                    let _ = etx.send(AppEvent::WsClientMessage(client_id, Box::new(ws_msg))).await;
                                    if wants_key {
                                        let _ = etx.send(AppEvent::WsKeyRequest(client_id)).await;
                                    }
                                }
                                continue;
                            }

                            // Already in, or still at the door? (The app's answer to a key
                            // comes from outside this loop, so ask the table.)
                            let logged_in = clients.read().unwrap().get(&client_id).is_some_and(|c| c.authenticated);
                            if logged_in && !is_single {
                                // Its Clay is running: another login would start a second one
                                // for a visitor and leave the first running for good.
                                continue;
                            }
                            if !logged_in {
                                // The accept loop turns a banned address away, but this
                                // connection is past it: without this, guessing went on at full
                                // speed after the ban (security review 2026-12-21).
                                if ban_list.is_banned(&client_ip) {
                                    crate::http::log_remote_event("WS-REJECT", &client_ip, "banned while connected");
                                    break;
                                }
                                login_attempts += 1;
                                if login_attempts > WS_MAX_LOGIN_ATTEMPTS {
                                    crate::http::log_remote_event("WS-REJECT", &client_ip, "too many logins on one connection");
                                    break;
                                }
                                // A login that got a Clay but wasn't finished (a key its Clay
                                // refused): give that one back before trying for another.
                                if let (Backend::Multi { attacher, .. }, Some(held)) = (&backend, ticket.take()) {
                                    clients.write().unwrap().remove(&client_id);
                                    if let Some(etx) = event_tx.take() {
                                        let _ = etx.send(AppEvent::WsClientDisconnected(client_id)).await;
                                    }
                                    clients = Arc::new(std::sync::RwLock::new(HashMap::new()));
                                    clients.write().unwrap().insert(client_id, new_client_info(tx.clone(), &shown_ip, false, None));
                                    let attacher = attacher.clone();
                                    let _ = tokio::task::spawn_blocking(move || attacher.release(&held, client_id)).await;
                                }
                            }

                            // Without challenge-response the client sent the bare password
                            // hash or the raw auth key: replayable credentials, so anyone who
                            // ever captured one could log in with it. Only the local machine
                            // may do that (the local GUI's and the on-device server's
                            // AUTO_PASSWORD; an SSH tunnel's end is local too, and encrypted).
                            if !plain_credential_allowed(*uses_challenge, &client_addr.ip()) && (has_key || has_pw) {
                                crate::http::log_remote_event("WS-REJECT", &client_ip,
                                    "credential without challenge-response from a non-loopback address");
                                try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::AuthResponse {
                                    success: false,
                                    error: Some("Challenge-response authentication required".to_string()),
                                    username: None,
                                    multiuser_mode,
                                    login2_proof: None,
                                });
                                continue;
                            }

                            // The login tied to the certificate: the client must have seen
                            // this server's. Another one means someone in between has the
                            // client's connection and is passing it on (or a proxy ends TLS
                            // in front of Clay). Nothing was guessed, so nothing strikes.
                            if let Some(answer) = login2 {
                                let refusal = match &door {
                                    Some(door) if answer.binding == door.binding => None,
                                    Some(door) => {
                                        crate::http::log_remote_event("WS-BIND-MISMATCH", &client_ip,
                                            &format!("login made for certificate {}, this server's is {}", answer.binding, door.binding));
                                        Some("This login was made for another certificate than this server's: someone is between you and it, or a proxy is handling its encryption.")
                                    }
                                    None => Some("This login isn't offered here."),
                                };
                                if let Some(error) = refusal {
                                    try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::AuthResponse {
                                        success: false,
                                        error: Some(error.to_string()),
                                        username: None,
                                        multiuser_mode,
                                        login2_proof: None,
                                    });
                                    continue;
                                }
                            }
                            let Some(login) = Login::of(&ws_msg, &challenge, door.as_ref().map_or("", |d| &d.salt)) else { continue };

                            // Try auth_key first (device key authentication)
                            // auth_key validation must happen in the app since keys are stored there
                            // So we forward to app and let it respond (include challenge for verification)
                            if has_key {
                                match &backend {
                                    Backend::Single { .. } => {
                                        // Forward to app for key validation
                                        // App will send AuthResponse directly
                                        if let Some(etx) = &event_tx {
                                            let _ = etx.send(AppEvent::WsAuthKeyValidation(client_id, Box::new(ws_msg.clone()), client_ip.clone(), challenge.clone())).await;
                                        }
                                        continue;
                                    }
                                    Backend::Multi { attacher, login: MultiLogin::Users } => {
                                        // The key names its user (every user's key compared);
                                        // that user's own Clay then validates it and answers,
                                        // exactly as a single Clay does.
                                        let Some(user) = attacher.key_user(&login) else {
                                            log_ws_auth(&client_ip, false, None);
                                            ban_list.record_auth_failure(&client_ip, "WebSocket: failed key auth");
                                            try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::AuthResponse {
                                                success: false,
                                                error: Some("Authentication failed".to_string()),
                                                username: None,
                                                multiuser_mode,
                                                login2_proof: None,
                                            });
                                            continue;
                                        };
                                        match attach_to(attacher, Principal::User(user.clone()), client_id).await {
                                            Ok(attached) => {
                                                clients = attached.clients;
                                                event_tx = Some(attached.event_tx);
                                                ticket = Some(attached.ticket);
                                                let info = new_client_info(tx.clone(), &shown_ip, false, Some(user.clone()));
                                                clients.write().unwrap().insert(client_id, WsClientInfo { end: end.clone(), ..info });
                                                crate::http::log_remote_event("INSTANCE-ATTACH", &client_ip, &format!("user={user} (key)"));
                                                if let Some(etx) = &event_tx {
                                                    let _ = etx.send(AppEvent::WsClientConnected(client_id)).await;
                                                    let _ = etx.send(AppEvent::WsAuthKeyValidation(client_id, Box::new(ws_msg.clone()), client_ip.clone(), challenge.clone())).await;
                                                }
                                                continue;
                                            }
                                            Err(refused) => {
                                                crate::http::log_remote_event("WS-REJECT", &client_ip, &format!("attach refused: {refused:?}"));
                                                // Written straight to the socket: `break` leaves the
                                                // loop that drains `rx`, so a queued message would die
                                                // with the connection and the client would see only EOF.
                                                if let Ok(json) = serde_json::to_string(&WsMessage::AuthResponse {
                                                    success: false,
                                                    error: Some(refused.message()),
                                                    username: None,
                                                    multiuser_mode,
                                                    login2_proof: None,
                                                }) {
                                                    let _ = ws_sink.send(WsRawMessage::Text(json)).await;
                                                }
                                                break;
                                            }
                                        }
                                    }
                                    // A visitor's page: a key means nothing; the login below
                                    // takes anyone.
                                    Backend::Multi { login: MultiLogin::Anonymous, .. } => {}
                                }
                            }

                            // Password-based auth: reject if no password is configured.
                            // Single-user only: multiuser checks each user's own password
                            // (the users map below), and never sets the global one - this
                            // check used to reject every multiuser login unless a stray
                            // global websocket_password happened to be in multiuser.dat.
                            let stored_hash = password_hash.current();
                            if is_single && (!password_enabled || stored_hash.is_none()) {
                                crate::http::log_remote_event("WS-REJECT", &client_ip,
                                    "no password configured, auth key required");
                                try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::AuthResponse {
                                    success: false,
                                    error: Some("Password auth not available. Use an auth key.".to_string()),
                                    username: None,
                                    multiuser_mode,
                                    login2_proof: None,
                                });
                                continue;
                            }

                            // Password-based auth: check allow list (D5, docs/design/SECURITY-ROADMAP.md).
                            // - Empty allow list: password auth allowed from anywhere (no
                            //   rejection here — this is the D5 behavior change).
                            // - Non-empty allow list: IP must be in list or whitelisted.
                            if !allow_list_is_empty && !in_allow_list && !is_whitelisted {
                                crate::http::log_remote_event("WS-REJECT", &client_ip,
                                    "not in allow list");
                                // D6 (docs/design/SECURITY-ROADMAP.md): with the accept-time gate
                                // active, the only way a non-listed IP reaches this
                                // branch at all is a successful knock — proof it holds
                                // a currently-valid auth key. Don't strike it: a banned
                                // IP can't even knock (ban check runs before accept),
                                // so this would permanently lock the device out of its
                                // own recovery path with no way back in short of a
                                // server restart.
                                if !knocked {
                                    ban_list.record_violation(&client_ip, "WebSocket: not in allow list");
                                }
                                try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::AuthResponse {
                                    success: false,
                                    error: Some("Not authorized from this address".to_string()),
                                    username: None,
                                    multiuser_mode,
                                    login2_proof: None,
                                });
                                continue;
                            }

                            // Password-based authentication: the password's key is slow to
                            // make the first time, so that check has a thread of its own.
                            let fits = match &backend {
                                Backend::Single { .. } => {
                                    let stored = stored_hash.unwrap_or_default();
                                    checked(login, move |login| login.fits(Secret::PasswordHash(&stored))).await
                                }
                                // clay_multi: a username and its password.dat password; an
                                // unknown user and a wrong password are one answer.
                                Backend::Multi { attacher, login: MultiLogin::Users } => match username.clone().filter(|u| !u.is_empty()) {
                                    Some(user) => {
                                        let attacher = attacher.clone();
                                        checked(login, move |login| attacher.check_user_password(&user, login)).await
                                    }
                                    None => None,
                                },
                                // clay_web: anyone who reached the page.
                                Backend::Multi { login: MultiLogin::Anonymous, .. } => Some(Fits(None)),
                            };
                            let auth_success = fits.is_some();
                            let login2_proof = fits.and_then(|f| f.0);
                            let auth_error = (!auth_success).then(|| "Authentication failed".to_string());
                            let auth_username = username.clone().filter(|_| auth_success && matches!(&backend, Backend::Multi { login: MultiLogin::Users, .. }));

                            // A server of many Clays: join the one this login names, starting it
                            // if need be. Refused (too many sessions from this address, the server
                            // full, the instance failing to start) ends the connection with the
                            // reason.
                            if auth_success {
                                if let Backend::Multi { attacher, login } = &backend {
                                    let who = match login {
                                        MultiLogin::Users => Principal::User(auth_username.clone().unwrap_or_default()),
                                        MultiLogin::Anonymous => Principal::Visitor { ip: client_ip.clone() },
                                    };
                                    match attach_to(attacher, who, client_id).await {
                                        Ok(attached) => {
                                            clients = attached.clients;
                                            event_tx = Some(attached.event_tx);
                                            ticket = Some(attached.ticket);
                                            let info = new_client_info(tx.clone(), &shown_ip, true, auth_username.clone());
                                            clients.write().unwrap().insert(client_id, WsClientInfo { end: end.clone(), ..info });
                                            crate::http::log_remote_event("INSTANCE-ATTACH", &client_ip,
                                                &auth_username.as_deref().map(|u| format!("user={u}")).unwrap_or_else(|| "visitor".to_string()));
                                            if let Some(etx) = &event_tx {
                                                let _ = etx.send(AppEvent::WsClientConnected(client_id)).await;
                                            }
                                        }
                                        Err(refused) => {
                                            crate::http::log_remote_event("WS-REJECT", &client_ip, &format!("attach refused: {refused:?}"));
                                            // Straight to the socket, as above: the refusal must
                                            // reach the client before `break` ends the connection.
                                            if let Ok(json) = serde_json::to_string(&WsMessage::AuthResponse {
                                                success: false,
                                                error: Some(refused.message()),
                                                username: None,
                                                multiuser_mode,
                                                login2_proof: None,
                                            }) {
                                                let _ = ws_sink.send(WsRawMessage::Text(json)).await;
                                            }
                                            break;
                                        }
                                    }
                                }
                            }

                            if auth_success {
                                // In, and marked so with the table locked: `end_sessions` (the
                                // password changed this very moment) either ends the session
                                // here or finds it logged in and ends it there.
                                {
                                    let mut clients_guard = clients.write().unwrap();
                                    if end.is_ended() {
                                        continue;
                                    }
                                    if let Some(client) = clients_guard.get_mut(&client_id) {
                                        client.authenticated = true;
                                        client.username = auth_username.clone();
                                    }
                                    // A host a specific allow-list entry names becomes the
                                    // whitelisted one, replacing the last (single-user mode
                                    // only; never loopback, never by a bare `*`: earns_whitelist)
                                    if is_single && earns_whitelist(&client_ip, &allow_list.read().unwrap()) {
                                        *whitelisted_host.write().unwrap() = Some(client_ip.clone());
                                    }
                                }
                                // Log successful auth
                                log_ws_auth(&client_ip, true, auth_username.as_deref());
                                crate::http::log_remote_event("CLIENT-VERSION", &client_ip,
                                    if client_version.is_empty() { "-" } else { client_version.as_str() });
                                // Clear any accumulated violations so transient reconnect
                                // failures don't result in a ban after a successful login
                                ban_list.clear_violations(&client_ip);
                            } else {
                                // Log failed auth
                                log_ws_auth(&client_ip, false, None);
                                // Record violation for failed auth attempt. Bans at 5
                                // (not 2) and applies to allow-listed IPs too — see
                                // `BanList::record_auth_failure` (D6, docs/design/SECURITY-ROADMAP.md).
                                ban_list.record_auth_failure(&client_ip, "WebSocket: failed auth");
                                if is_localhost {
                                    tokio::time::sleep(LOOPBACK_WRONG_PASSWORD_DELAY).await;
                                }
                            }
                            // Send auth response
                            let response = WsMessage::AuthResponse {
                                success: auth_success,
                                error: auth_error,
                                username: auth_username,
                                multiuser_mode,
                                login2_proof,
                            };
                            try_send_local(&clients, client_id, &tx, &client_ip, response);

                            if auth_success {
                                // Extract request_key before moving ws_msg
                                let wants_key = *request_key;

                                // Forward to app to send initial state (and generate key if requested)
                                if let Some(etx) = &event_tx {
                                    let _ = etx.send(AppEvent::WsClientMessage(client_id, Box::new(ws_msg))).await;

                                    // If client requested a key, forward that info to app
                                    if wants_key {
                                        let _ = etx.send(AppEvent::WsKeyRequest(client_id)).await;
                                    }
                                }
                            }
                        }
                        WsMessage::Ping => {
                            try_send_local(&clients, client_id, &tx, &client_ip, WsMessage::Pong);
                        }
                        _ => {
                            // Check if authenticated before processing other messages
                            let is_authed = {
                                let clients_guard = clients.read().unwrap();
                                clients_guard.get(&client_id).map(|c| c.authenticated).unwrap_or(false)
                            };
                            if is_authed {
                                // Update last activity time
                                {
                                    let mut clients_guard = clients.write().unwrap();
                                    if let Some(client) = clients_guard.get_mut(&client_id) {
                                        client.last_activity = std::time::Instant::now();
                                    }
                                }
                                // Handle RevokeKey and RegenerateAuthKey inside auth check
                                let Some(etx) = event_tx.as_ref() else { break };
                                let forwarded = if let WsMessage::RevokeKey { ref auth_key } = ws_msg {
                                    etx.send(AppEvent::WsKeyRevoke(client_id, auth_key.clone())).await
                                } else if let WsMessage::RegenerateAuthKey = ws_msg {
                                    etx.send(AppEvent::WsKeyRequest(client_id)).await
                                } else {
                                    etx.send(AppEvent::WsClientMessage(client_id, Box::new(ws_msg))).await
                                };
                                if forwarded.is_err() {
                                    // The Clay this connection belongs to is gone (an instance
                                    // that ended): nothing more can be done for the client.
                                    crate::http::log_remote_event("WS-INSTANCE-GONE", &client_ip, "the connection's Clay has ended");
                                    break;
                                }
                            } else {
                                // Unauthenticated client trying to send non-auth messages - disconnect but don't ban
                                break;
                            }
                        }
                    }
                    }
                    Err(e) => {
                        // Invalid JSON / undeserializable message - disconnect but don't
                        // ban (T2.4: this used to be a bare `if let Ok(..)` with no else,
                        // so an unparseable message - e.g. a RunKeyBinding without kbnum
                        // before T2.6's `#[serde(default)]` fix - vanished with no trace
                        // in remote.log).
                        let type_field = serde_json::from_str::<serde_json::Value>(&text)
                            .ok()
                            .and_then(|v| v.get("type").and_then(|t| t.as_str().map(String::from)))
                            .unwrap_or_else(|| "?".to_string());
                        crate::http::log_remote_event("WS-BAD-MESSAGE", &client_ip,
                            &format!("type={} err={} len={}", type_field, e, text.len()));
                        break;
                    }
                }
            }
            Some(Ok(WsRawMessage::Pong(_))) => {
                // Response to our keepalive ping — peer is alive. Reset the keepalive
                // deadline from now, not from whenever this loop iteration happens to run.
                pong_deadline = None;
                keepalive_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(WS_KEEPALIVE_INTERVAL_SECS);
            }
            Some(Ok(WsRawMessage::Close(_))) => break,
            Some(Ok(WsRawMessage::Ping(_))) => {
                // Tungstenite auto-handles the protocol-level Pong reply
            }
            Some(Ok(WsRawMessage::Binary(_))) => break,
            Some(Err(_)) | None => break,
            _ => {}
        }
            }
            _ = tokio::time::sleep(sleep_dur) => {
                if !authed {
                    crate::http::log_remote_event("WS-AUTH-TIMEOUT", &client_ip, "unauthenticated grace period expired");
                    break;
                } else if pong_deadline.is_some() {
                    crate::http::log_remote_event("WS-DEAD", &client_ip, "no pong response to keepalive");
                    break;
                } else {
                    if let Err(e) = ws_sink.send(WsRawMessage::Ping(Vec::new())).await {
                        crate::http::log_remote_event("WS-SEND-FAIL", &client_ip, &format!("keepalive ping: {}", e));
                        break;
                    }
                    pong_deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(WS_PONG_TIMEOUT_SECS));
                }
            }
        }
    }

    // Clean up
    {
        let mut clients_guard = clients.write().unwrap();
        clients_guard.remove(&client_id);
    }
    if let Some(etx) = &event_tx {
        let _ = etx.send(AppEvent::WsClientDisconnected(client_id)).await;
    }
    // Give the instance its connection back (a visitor's instance ends with it; that join
    // is bounded but blocking, so off the async workers).
    if let (Backend::Multi { attacher, .. }, Some(ticket)) = (&backend, ticket) {
        let attacher = attacher.clone();
        let _ = tokio::task::spawn_blocking(move || attacher.release(&ticket, client_id)).await;
    }

    Ok(())
}

#[cfg(test)]
mod reverse_dns_tests {
    use super::name_leads_back;

    /// A name counts only if it resolves to the address that claims it.
    #[test]
    fn a_name_must_lead_back_to_its_address() {
        let of = |list: &[&str]| -> Vec<std::net::IpAddr> { list.iter().map(|a| a.parse().unwrap()).collect() };
        assert!(name_leads_back("203.0.113.5", &of(&["198.51.100.1", "203.0.113.5"])));
        assert!(name_leads_back("203.0.113.5", &of(&["::ffff:203.0.113.5"])));
        assert!(!name_leads_back("203.0.113.5", &of(&["198.51.100.1"])));
        assert!(!name_leads_back("203.0.113.5", &[]));
        assert!(!name_leads_back("not an address", &of(&["203.0.113.5"])));
    }
}
