//! The native GUI's client: everything the web client (`app.js`) does to stay in step
//! with a Clay server, with no I/O of its own.
//!
//! Connection events, server messages and clock ticks go in; [`Effect`]s come out (send
//! this message, open a connection, close it, store this key, redraw). The transport
//! (`net`) and the GUI carry the effects out, and the headless verifier
//! (`--gui-verify`) drives the very same core, so what it proves is what the GUI
//! does.
//!
//! The rules are app.js's, which is the protocol's reference client
//! (docs/design/PROTOCOL-ROADMAP.md, CLAUDE.md "Key Design Patterns"):
//!
//! - Output is deduped by exact seq membership ([`SeenRanges`]), and a batch's whole seq
//!   span is recorded even when some of its lines are filtered out.
//! - The client acks its contiguous frontier per world every keepalive (`PongCheck`) and
//!   sends it as `resume` when it logs in again, so the server replays exactly the gap.
//! - A hole is filled with `RequestScrollback { after_seq }`; after two replies that bring
//!   nothing, the client gives the hole up and reports it (`ReportGap`).
//! - A buffer kept across a reconnect is thrown away when the world's `seq_epoch` says
//!   its seqs belong to another numbering.
//! - The ▶ markers a line carries belong to one client (`display_id`), claimed and
//!   released by the server; the client guesses its claim before the server confirms it.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::cache::{CacheKey, CachedLine, CachedWorld};
use super::seq::SeenRanges;
use crate::actions::Action;
use crate::login2::{Credential, Made, Offer, Order, Sent, Server, THIS_MACHINE, Verdict, Way};
use crate::stats::StatEntry;
use crate::tf::status::StatusView;
use crate::websocket::{
    ArchiveCursor, ArchiveLine, GlobalSettingsMsg, RemoteClientType, TimestampedLine, WorldSettingsMsg, WorldStateMsg,
    WsMessage, hash_password,
};

/// What this client calls itself in the diagnostics it sends (`ReportGap` and friends).
pub const SOURCE: &str = "native";

const KEEPALIVE: Duration = Duration::from_secs(30);
/// No message at all for this long on a logged-in connection (the server answers every
/// keepalive Ping with a Pong) and the connection is dead without having said so.
const LIVENESS: Duration = Duration::from_secs(75);
/// The server must say hello this soon after the socket opens.
const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
/// A scrollback request with no reply in this long is given up (app.js's watchdog).
const SCROLLBACK_WATCHDOG: Duration = Duration::from_secs(15);
/// How long a resumed world waits for the server's unprompted replay before asking itself.
const REPLAY_WATCHDOG: Duration = Duration::from_secs(15);
/// A locally guessed ▶ claim older than this is not trusted when the server's arrives.
const CLAIM_TTL: Duration = Duration::from_secs(5);
/// Gap-fill replies in a row that bring nothing before the hole is given up.
const GAPFILL_MAX_NO_PROGRESS: u32 = 2;
const GAPFILL_COUNT: usize = 500;
/// Lines asked for at a time when the user scrolls up past everything held
/// (`RequestHistory`): the console's archive page.
const HISTORY_CHUNK: usize = 500;
/// A history request with no answer by then is given up, so the next scroll asks again.
const HISTORY_WATCHDOG: Duration = Duration::from_secs(15);
const BACKFILL_DELAY: Duration = Duration::from_millis(500);
/// A tick arriving this much later than the last means the machine slept: check the
/// connection is still alive before trusting it (app.js's wake check).
const SLEEP_GAP: Duration = Duration::from_secs(10);
const WAKE_TIMEOUT: Duration = Duration::from_secs(3);
/// After a `ServerReloading`, how many quick reconnects to try.
const RELOAD_RETRIES: u32 = 5;
/// Seconds between reconnect attempts, by attempt (the last repeats).
const BACKOFF: [u64; 6] = [2, 2, 5, 10, 20, 30];
/// A line's timestamp jumping back this far marks a corrupted buffer (app.js).
const CORRUPT_TS_REGRESSION: u64 = 3600;

/// What to log in with. A stored auth key is tried first (it also works from an address
/// the server's allow list doesn't name); the password is the fallback.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Credentials {
    pub username: Option<String>,
    pub password: Option<String>,
    pub auth_key: Option<String>,
}

/// A pinned certificate that no longer matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertMismatch {
    pub host: String,
    pub old_fingerprint: String,
    pub new_fingerprint: String,
}

/// The SSH login needs a password (`--ssh`, user request 2026-12-12): none was saved
/// and no key was accepted, or the one given was refused. The password itself never
/// reaches the core: the window hands it to the SSH link (`Session::ssh_password`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshPasswordAsk {
    /// `user@host`, as the question names it.
    pub login: String,
    pub refused: bool,
    /// The host key's `SHA256:` fingerprint when this was the first connection to it.
    pub new_host_key: Option<String>,
}

/// Where the connection stands, for the GUI's status line and screens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Connecting { attempt: u32 },
    LoggingIn,
    Online,
    /// The server wants credentials this client doesn't have (or refused the ones it had).
    NeedLogin { multiuser: bool, error: Option<String> },
    /// The server's certificate changed: nothing more happens until the user decides.
    CertMismatch(CertMismatch),
    /// A server never seen before that offers only the old login (`login2::Way::Ask`):
    /// nothing was sent to it, and nothing more happens until the user decides.
    UnknownServer { host: String, fingerprint: String },
    /// The SSH login needs a password: nothing more happens until one is typed.
    NeedSshPassword(SshPasswordAsk),
    Reconnecting { at: Instant, attempt: u32, reason: String },
    /// Won't reconnect on its own.
    Stopped(String),
}

/// What the core asks its owner to do.
#[derive(Clone, Debug)]
pub enum Effect {
    /// Open a connection (none is open).
    Connect,
    /// Close the open connection; a `Closed` input follows.
    Disconnect,
    Send(Box<WsMessage>),
    /// Make this login away from the UI's thread (it takes a moment): `Input::LoginMade`.
    MakeLogin(Box<Order>),
    /// Trust this certificate from now on (`persistence::replace_pin`).
    TrustCert { host: String, fingerprint: String },
    /// The server handed this client its auth key: keep it for the next login.
    StoreAuthKey(String),
    /// Something visible changed.
    Changed,
    /// A message the core doesn't handle itself, for the GUI.
    Event(Box<WsMessage>),
    /// `/update`, its own half (src/selfupdate.rs): the server's is over - update this
    /// program's binary now and restart attached again.
    SelfUpdate { want: crate::selfupdate::UpdateWant },
    /// The shared input area as the server keeps it (`InitialState.input_sent` and
    /// `input_history`): it replaces this window's sent lines and history, the line being
    /// typed left alone.
    InputArea { sent: Vec<String>, history: Vec<String> },
}

/// Which world to ask the server for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldRequest {
    Next,
    Prev,
    OldestPending,
}

/// What the transport reports.
#[derive(Clone, Debug)]
pub enum Input {
    /// A connection is open (the WebSocket handshake done) without TLS, on this machine.
    Opened,
    /// A connection is open over TLS: what was seen of the server (src/login2.rs).
    OpenedTls(Server),
    /// A connection is open through a Clay's pipe (src/sshpipe.rs), over SSH or on this
    /// machine: its login is the one with no credential (`ServerHello.peer_login`) and
    /// never anything else; honoured only here.
    OpenedOnPipe,
    /// The connection closed, or the attempt failed.
    Closed(String),
    /// The attempt failed on a changed certificate.
    CertMismatch(CertMismatch),
    /// The SSH login needs a password (`--ssh`).
    SshPassword(SshPasswordAsk),
    /// `Effect::MakeLogin` is done (`None`: the server's offer made no sense).
    LoginMade(Box<Order>, Option<Box<Made>>),
    Message(Box<WsMessage>),
}

/// One line of a world's output, raw (escape codes and all).
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Unique within this client, for caching what's drawn for it.
    pub id: u64,
    pub text: String,
    pub ts: u64,
    /// The server's number for it; `None` for a line that came without one (a notice the
    /// server never numbered).
    pub seq: Option<u64>,
    pub from_server: bool,
    pub gagged: bool,
    pub highlight: Option<String>,
    pub viewed: bool,
    /// Whose ▶ this line carries.
    pub display_id: Option<u64>,
    pub archive_sourced: bool,
    pub from_archive: bool,
    /// Came in a scrollback reply (a gap fill, the server's resume replay, a backfill):
    /// history this client is catching up on, never a live arrival for more-mode. A cold
    /// start's catch-up after the disk cache is appended at the tail like live output,
    /// so the position alone can't tell them apart.
    pub scrollback: bool,
    /// Read from the server's archive on demand (`HistoryLines.archive`): where it sits in
    /// the archive, which is where the next request continues. Such a line has no seq
    /// and is `from_archive`, so every seq rule, the cache, ▶ and New Only pass it by.
    pub archive: Option<ArchiveCursor>,
    /// The MUD's own text when an action's or TF's `/substitute` rewrote `text`
    /// (`OutputLine::original`): drawn in its place under F2 (`shown`).
    pub original: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct World {
    pub name: String,
    pub connected: bool,
    pub was_connected: bool,
    /// The server's Activity world (`WorldStateMsg::is_activity`): never in a world list,
    /// never held by more-mode, no alerts; reached only by `/world act`, `/split act`.
    pub is_activity: bool,
    pub showing_splash: bool,
    pub lines: Vec<Line>,
    pub prompt: String,
    pub pending_count: usize,
    pub unseen: usize,
    /// The world's settings as the server last described them (notes flag, reconnect
    /// interval, encoding, ...). `None` until the first InitialState.
    pub settings: Option<WorldSettingsMsg>,
    pub gmcp_user_enabled: bool,
    pub echo_masked: bool,
    /// The MUD status display's rows (GMCP/MSDP), empty when it has none.
    pub stats: Vec<StatEntry>,
    /// The world's map as the server sends it (src/map): where you are, the walk, the
    /// rooms of the areas the map pane has shown.
    pub map: crate::map::app::MirroredMap,
    /// TF's status area for this world, once a script has made it its own.
    pub tf_status: Option<StatusView>,
    /// When a line last went to or came from the MUD (Recent Worlds): seeded from
    /// InitialState's last_recv_secs/last_send_secs, then moved on by this client.
    pub last_activity: Option<Instant>,
    /// When the MUD last sent something, and when the world connected, over TLS or not (the
    /// separator bar's items, src/sepbar.rs).
    pub last_recv: Option<Instant>,
    pub connected_at: Option<Instant>,
    pub secure: bool,
    /// Bumped whenever `lines` change.
    pub revision: u64,
    pub seen: SeenRanges,
    /// A shell world's screen (see `crate::shell`): `Some` for a shell world, kept current
    /// by `ShellScreen` frames. `None` for every other world type.
    pub shell: Option<crate::shell::ShellScreen>,
    epoch: u64,
    /// Text after the last newline, held until the rest of its line arrives.
    partial: String,
    total_visible: usize,
    /// The Scrollback badge's count of this download (app.js `world._bf`): `bf_left` is the
    /// older visible lines the server holds that this client lacks (`total_visible` less the
    /// server lines held at `start_backfill`, less every visible line a scrollback reply has
    /// added since), `bf_got` the visible lines this download's own replies added.
    bf_left: usize,
    bf_got: usize,
    oldest_seq: Option<u64>,
    backfill_exhausted: bool,
    gap_fill_pending: bool,
    gap_no_progress: u32,
    /// Lines kept from before a reconnect rather than taken from `InitialState`.
    hydrated: bool,
    /// Listed in this connection's `resume`: the server replays its gap unprompted.
    resumed: bool,
    /// `InitialState`'s newest lines were merged into the kept buffer: the catch-up owes
    /// only the holes below them, never what follows (that comes live).
    holes_only: bool,
    replay_deadline: Option<Instant>,
    claim: Option<(HashSet<u64>, Instant)>,
    /// On-demand history: the server said nothing older exists.
    history_done: bool,
    /// The history request out: its id, the position it asked from, when it's given up.
    history_inflight: Option<(u64, HistoryPos, Instant)>,
    /// The view is scrolled back in this world (`ClientCore::set_pinned`): nothing is
    /// trimmed under the user.
    pinned: bool,
}

/// How many lines a world keeps: the newest. Every frame walks the shown world's lines
/// (and a day's output is hundreds of thousands), so the buffer is capped; what is
/// dropped is still in the server's memory and archive, read again on demand when the
/// user scrolls up (`request_history`). At least the server's one resume replay
/// (`RESUME_REPLAY_MAX`, 10 000) and verify.rs's 5000-line window.
pub const MAX_LINES: usize = 10_000;
/// Lines past the cap before a trim, so one `drain` does many lines at once.
const TRIM_SLACK: usize = MAX_LINES / 8;

/// Where a world's history begins, as `RequestHistory` names it: `(before_seq,
/// archive_before)`.
type HistoryPos = (Option<u64>, Option<ArchiveCursor>);

impl World {
    pub fn is_shell(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| s.world_type == "shell")
    }

    /// A shell world with Hide on: main.rs `World::is_hidden`'s copy, read from the
    /// server's settings (an older server sends no `hidden`: not hidden). Left out of the
    /// tabs, the world menu, Recent Worlds, connected cycling, `/split`'s pick and the
    /// Taskbar Alert.
    pub fn is_hidden(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| s.world_type == "shell" && s.hidden == Some(true))
    }

    /// What a world still on its splash has been told since (a failed connect, a reload's
    /// notice): its lines after the splash's own `SPLASH_LINES`, the newest
    /// `SPLASH_NOTICES_MAX` of those that are drawn at all. The window draws them under
    /// the picture; before, the picture hid them and a refused connection looked like a
    /// button that did nothing.
    pub fn splash_notices(&self) -> Vec<&str> {
        let mut shown: Vec<&str> = self
            .lines
            .iter()
            .skip(crate::SPLASH_LINES)
            .filter(|l| !l.is_hidden(false) && !crate::util::strip_ansi_codes(&l.text).trim().is_empty())
            .map(|l| l.text.as_str())
            .collect();
        let extra = shown.len().saturating_sub(crate::SPLASH_NOTICES_MAX);
        shown.drain(..extra);
        shown
    }

    /// `/pause -w <world>` (main.rs `World::activity_paused`, from the server's settings;
    /// an older server sends none): More never holds this world here, and its text asks
    /// for no Taskbar Alert.
    pub fn activity_paused(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| s.activity_paused)
    }

    /// A connect attempt in flight (main.rs `World::connecting`, from the server's
    /// settings; an older server sends none): the status bar's Pending badge.
    pub fn connecting(&self) -> bool {
        !self.connected && self.settings.as_ref().is_some_and(|s| s.connecting)
    }

    /// A live shell world with Hide Input on: main.rs `App::hides_input`'s copy (an older
    /// server sends no `hide_input`: the input shows). While it is the world on screen and
    /// the output is not split, the window draws no status bar and no input
    /// (`ClayView::hides_chrome`).
    pub fn hides_input(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| s.world_type == "shell" && s.hide_input == Some(true))
            && self.shell.as_ref().is_some_and(|s| s.live)
    }

    /// Where the next older lines come from: the oldest archive line once the buffer
    /// starts with some, else the oldest live line (with its time, for a server that has
    /// lost it).
    fn history_position(&self) -> (HistoryPos, Option<u64>) {
        if let Some(c) = self.lines.first().and_then(|l| l.archive) {
            return ((None, Some(c)), None);
        }
        let ts = self.oldest_seq.and_then(|s| self.lines.iter().find(|l| l.seq == Some(s))).map(|l| l.ts);
        ((self.oldest_seq, None), ts)
    }

    /// Lines held that aren't archive lines read on demand.
    fn live_len(&self) -> usize {
        self.lines.len() - archive_lead(&self.lines)
    }

    /// The server's lines held that its `total_visible_lines` counts: visible, with a seq.
    fn server_visible(&self) -> usize {
        self.lines.iter().filter(|l| l.seq.is_some() && !l.gagged && !l.from_archive && l.archive.is_none()).count()
    }

    /// Whether the startup download may still ask for this world's history, up to `target`
    /// lines (`pump_backfill`'s test, less its "no gap fill outstanding"). Never the
    /// Activity world: the server holds no history of it for a client.
    fn backfill_may_fetch(&self, target: usize) -> bool {
        !self.is_activity
            && self.live_len() < target
            && self.total_visible > self.live_len()
            && !self.backfill_exhausted
            && self.history_inflight.is_none()
    }

    /// A scrollback reply added `added` visible lines: no longer owed as history, and
    /// counted as fetched when it answered the download itself (`fetched`), not a gap fill.
    fn note_backfill_lines(&mut self, added: usize, fetched: bool) {
        self.bf_left = self.bf_left.saturating_sub(added);
        if fetched {
            self.bf_got += added;
        }
    }

    /// Whether more history can be asked for (not done, nothing out).
    pub fn history_more(&self) -> bool {
        !self.history_done && self.history_inflight.is_none()
    }
    /// The last line held, if it has a real seq (for the order check).
    fn last_real_seq(&self) -> Option<u64> {
        self.lines.iter().rev().find_map(|l| l.seq)
    }

    /// Drop the oldest lines once more than `cap` plus the slack are held, down to `cap`;
    /// how many went. Never while the view is scrolled back in this world (`pinned`) or a
    /// history reply is on its way: the archive lines read on demand sit at the front and
    /// would go first. Afterwards history starts at the oldest kept line and can be asked
    /// for again, and any hole in the delivered seqs below it is closed - a gap fill for
    /// lines this client would only drop again must never be asked for - while the ranges
    /// above stay, so a late copy of a dropped line is still a duplicate.
    fn trim(&mut self, cap: usize) -> usize {
        if self.pinned || self.history_inflight.is_some() || self.lines.len() <= cap + TRIM_SLACK {
            return 0;
        }
        let n = self.lines.len() - cap;
        self.lines.drain(..n);
        // The tail isn't guaranteed sorted (a mismatched seq is kept after being reported).
        self.oldest_seq = self.lines.iter().filter_map(|l| l.seq).min();
        self.history_done = false;
        if let (Some(oldest), Some(&(first, _))) = (self.oldest_seq, self.seen.ranges().first()) {
            if oldest > first {
                self.seen.mark(first, oldest - 1);
            }
        }
        self.touch();
        n
    }

    fn touch(&mut self) {
        self.revision += 1;
    }

    /// The server's id for this world's seq space (`seq_epoch`; 0 when it sends none): a
    /// seq means nothing against a buffer from another epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    #[cfg(test)]
    pub fn set_epoch(&mut self, epoch: u64) {
        self.epoch = epoch;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RequestKind {
    GapFill,
    Backfill,
    InitialFill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Connecting,
    AwaitHello,
    AwaitAuth { with_key: bool },
    NeedLogin,
    Online,
    Closed,
}

/// A scrollback request in flight: what it was for, its world, when to give up on it.
#[derive(Clone, Copy, Debug)]
pub struct PendingRequest(RequestKind, usize, Instant);

#[derive(Clone)]
pub struct ClientCore {
    /// How many `InitialState`s have come (a new one means the worlds were sent afresh).
    pub initial_states: u64,
    /// Bumped whenever the settings may have changed (Settings windows redraw on it).
    pub settings_rev: u64,
    /// Bumped whenever `actions` are assigned (the view rebuilds its matcher on it).
    pub actions_rev: u64,
    creds: Credentials,
    client_uid: String,
    client_version: String,
    phase: Phase,
    status: Status,
    /// Never reconnect on our own until the user acts (bad login, changed certificate).
    held: bool,
    challenge: String,
    /// The server as this connection sees it, and its offer of the login tied to that.
    server: Server,
    offer: Option<Offer>,
    /// The challenge a login is being made for (`Effect::MakeLogin`).
    making: Option<String>,
    /// The login sent, when it was that kind: what the server's answer is judged with.
    sent: Option<Sent>,
    multiuser: bool,
    key_failed: bool,
    /// This connection runs through the server's SSH Pipe (`Input::OpenedOnPipe`).
    on_pipe: bool,
    /// The SSH Pipe's hello offered a login with no credential, not yet refused.
    peer_offered: bool,
    failures: u32,
    reconnect_at: Option<Instant>,
    reload_retries: Option<u32>,
    /// Where a `/update` stands while the server's half runs (src/selfupdate.rs).
    update_flow: Option<crate::selfupdate::ClientFlow>,
    /// The user asked to start over: reconnect the moment the old connection is gone.
    restarting: bool,
    hello_deadline: Option<Instant>,
    last_rx: Instant,
    last_tick: Option<Instant>,
    next_keepalive: Option<Instant>,
    wake_deadline: Option<Instant>,

    pub display_id: u64,
    pub worlds: Vec<World>,
    pub current: usize,
    pub settings: Option<GlobalSettingsMsg>,
    /// The server's actions (F8 highlighting, shortcut tiles).
    pub actions: Vec<Action>,
    /// Worlds with activity, as the server counts them (`ActivityUpdate`).
    pub activity: usize,
    /// The MUD sent text that shows (live, not history, not gagged) since `take_live_text`
    /// last looked: Taskbar Alert's cue (ui/taskbar.rs).
    live_text: bool,
    /// An operator paused this client (`/remote --pause`, `/pause`). Only the server's
    /// word for this connection: cleared at each login, set again by its `PausedState`.
    pub paused: bool,
    /// `ResumeSession` went for this pause; the server's `PausedState` answers it.
    resume_asked: bool,
    /// The server takes `ResumeSession` (`InitialState.resume_session`): any use of a
    /// paused window resumes it, not only what it sends.
    server_resumes: bool,
    /// The server takes `ShownThrough` (`InitialState.shown_through`): this window tells it
    /// when it shows a world through a line (`shown_through`).
    server_shown_through: bool,
    /// The server takes `RequestInfo` (`InitialState.info_report`): `/info` opens a window.
    pub server_info_report: bool,
    /// The server takes `TranslateText` (`InitialState.translate`): the right-click menus
    /// offer Translate.
    pub server_translate: bool,
    /// The server keeps the input area every interface shares (`InitialState.input_sync`):
    /// each line this window enters is reported (`report_input_line`).
    pub server_input_sync: bool,
    /// This window's `InputEntered.origin`: its own lines come back from the server (for
    /// the other windows on the connection) and are skipped here. Each window has a core.
    pub input_origin: String,
    /// The server can run a shell world (`InitialState.shell_worlds`): the world editor
    /// offers the Shell type only then, or for a world that already is one.
    pub server_shell_worlds: bool,
    pub visible: bool,
    /// The ASCII splash shown before there's any world (multiuser, before connecting).
    pub splash_lines: Vec<String>,
    /// Worlds from the disk cache, offered once, at the first InitialState.
    cached: HashMap<String, CachedWorld>,
    /// What this window connected to (`Target::key`): the cache file of a server that
    /// sends no `server_id`. None where nothing is kept on disk (the tests).
    cache_target: Option<String>,
    /// Reads a server's cache file (`cache::load`), once: at the first InitialState,
    /// when the server has said what it calls itself.
    cache_loader: Option<fn(&CacheKey) -> Vec<CachedWorld>>,
    /// The file this server's cache goes in, from the latest InitialState: the server's
    /// own name (`InitialState.server_id`), else `cache_target`. None for a clay_web page.
    cache_key: Option<CacheKey>,
    /// `cache_target`'s file, superseded by the server's own name: deleted once the cache
    /// has been saved under that (`take_superseded_cache`).
    superseded_cache: Option<CacheKey>,
    /// The world to show when there's none on screen yet (the one last shown, from the
    /// previous run): it wins over the server's current world.
    preferred_world: Option<String>,
    view: Option<(usize, usize)>,
    /// World name -> index, for the worlds listed in this connection's `resume`.
    resume_sent: HashMap<String, usize>,
    /// The worlds this connection's other windows show (`set_other_views`).
    other_views: Vec<usize>,
    /// The size each other view is shown at (`OtherViews.dims`), sent with the list.
    other_view_dims: Vec<crate::websocket::ViewDims>,
    /// The world in a split's other pane (`/split`): the switch keys never land on it.
    pub split_skip: Option<usize>,
    /// Where ^A Space comes back to: the last world on this window that isn't a shell
    /// world, by name.
    shell_from: Option<String>,
    /// Worlds renamed since the window last looked (old name, new name), for what it keeps
    /// by name (`take_renames`).
    renames: Vec<(String, String)>,
    /// The server takes `OtherViews` (its `InitialState` says so); an older one would
    /// close the connection on it.
    server_takes_other_views: bool,
    /// The server takes `ExpandLine` (`InitialState.expand_line`).
    pub server_expands_line: bool,
    /// The server takes `PictureUpload` (`InitialState.picture_upload`): Import Picture.
    pub server_picture_upload: bool,
    /// The server's `InitialState.link_key`: the number its link marks carry
    /// (src/linkmark.rs), and what says it takes `LinkSend`. 0: no links (an older server).
    pub server_link_key: u64,
    /// InitialState: the server is a clay_web page; it plays sound of its own; it answers
    /// Change Password (not clay_multi, whose password.dat is the operator's).
    pub server_web_front: bool,
    pub server_sound: bool,
    pub server_change_password: bool,
    /// The server takes `RequestHistory` (`InitialState.history_on_demand`): scrolling up
    /// past everything held asks it for older lines, then its archive's.
    pub server_history_on_demand: bool,
    /// The server has the map (`InitialState.map`): it takes MapWatch, MapRoute, MapStop
    /// and MapSearch.
    pub server_map: bool,
    /// What this window's map pane shows (`MapWatch`): sent when it changes and after
    /// every login (empty too: the server then knows this window has a pane).
    map_views: Vec<crate::map::wire::MapViewReq>,
    /// The server's build, for the `Remote` line of `/version` (`version_lines`).
    server_version_detail: Option<String>,
    requests: HashMap<u64, (RequestKind, usize, Instant)>,
    next_request_id: u64,
    backfill_at: Option<Instant>,
    backfill_queue: Vec<usize>,
    backfill_phase: u8,
    backfill_inflight: bool,
    next_line_id: u64,
    /// Why the last connections were given up (`ReportClientLifecycle`), sent once there's
    /// a connection again: the server's remote.log is where a remote client's trouble
    /// can be read afterwards (the Android app reports the same events).
    reports: Vec<(&'static str, String)>,
    out: Vec<Effect>,
}

impl ClientCore {
    pub fn new(creds: Credentials, client_uid: String, now: Instant) -> Self {
        ClientCore {
            initial_states: 0,
            settings_rev: 0,
            actions_rev: 0,
            creds,
            client_uid,
            client_version: crate::VERSION.to_string(),
            phase: Phase::Idle,
            server: THIS_MACHINE,
            offer: None,
            making: None,
            sent: None,
            status: Status::Idle,
            held: false,
            challenge: String::new(),
            multiuser: false,
            key_failed: false,
            on_pipe: false,
            peer_offered: false,
            failures: 0,
            reconnect_at: None,
            reload_retries: None,
            update_flow: None,
            restarting: false,
            hello_deadline: None,
            last_rx: now,
            last_tick: None,
            next_keepalive: None,
            wake_deadline: None,
            display_id: 0,
            worlds: Vec::new(),
            current: 0,
            settings: None,
            actions: Vec::new(),
            activity: 0,
            live_text: false,
            paused: false,
            resume_asked: false,
            server_resumes: false,
            server_shown_through: false,
            server_info_report: false,
            server_translate: false,
            server_input_sync: false,
            input_origin: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("native-{}-{n}", crate::util::process_instance_id())
            },
            server_shell_worlds: true,
            splash_lines: Vec::new(),
            cached: HashMap::new(),
            cache_target: None,
            cache_loader: None,
            cache_key: None,
            superseded_cache: None,
            preferred_world: None,
            visible: true,
            view: None,
            resume_sent: HashMap::new(),
            other_views: Vec::new(),
            other_view_dims: Vec::new(),
            split_skip: None,
            shell_from: None,
            renames: Vec::new(),
            server_takes_other_views: false,
            server_expands_line: false,
            server_picture_upload: false,
            server_link_key: 0,
            server_web_front: false,
            server_sound: true,
            server_change_password: true,
            server_history_on_demand: false,
            server_map: false,
            map_views: Vec::new(),
            server_version_detail: None,
            requests: HashMap::new(),
            next_request_id: 1,
            backfill_at: None,
            backfill_queue: Vec::new(),
            backfill_phase: 0,
            backfill_inflight: false,
            next_line_id: 1,
            reports: Vec::new(),
            out: Vec::new(),
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn is_online(&self) -> bool {
        self.phase == Phase::Online
    }

    /// Whether the MUD sent text that shows since the last call (`live_text`).
    pub fn take_live_text(&mut self) -> bool {
        std::mem::take(&mut self.live_text)
    }

    pub fn is_multiuser(&self) -> bool {
        self.multiuser
    }


    /// Worlds from the disk cache, to stand in for what a fresh connect would download.
    pub fn set_cache(&mut self, worlds: Vec<CachedWorld>) {
        self.cached = worlds.into_iter().filter(|w| w.epoch != 0 && !w.lines.is_empty()).map(|w| (w.name.clone(), w)).collect();
    }

    /// Where this window's disk cache comes from: `loader` reads a server's file at the
    /// first InitialState, by the server's own name or, from a server that sends none,
    /// by `target` (what this window connected to).
    pub fn set_cache_source(&mut self, target: String, loader: fn(&CacheKey) -> Vec<CachedWorld>) {
        self.cache_target = Some(target);
        self.cache_loader = Some(loader);
    }

    /// The file this server's cache is saved in; None before the first InitialState, on
    /// a clay_web page, and where nothing is kept on disk.
    pub fn cache_key(&self) -> Option<&CacheKey> {
        self.cache_key.as_ref()
    }

    /// The file named by what this window connected to, once the server's own name has
    /// replaced it: the caller deletes it after a successful save under `cache_key`.
    pub fn take_superseded_cache(&mut self) -> Option<CacheKey> {
        self.superseded_cache.take()
    }

    /// Decide this server's cache file from its InitialState, and read it the first time.
    /// A server that names itself is one file however it was reached; reached for the
    /// first time that way, the file named by the target is read in its place (it holds
    /// this server's lines from before) and is then superseded.
    fn note_cache_key(&mut self, server_id: &str, web_front: bool) {
        let Some(target) = self.cache_target.clone() else { return };
        if web_front {
            // A clay_web visit is a new Clay every time: nothing to keep.
            self.cache_key = None;
            self.cache_loader = None;
            self.superseded_cache = None;
            return;
        }
        let by_target = CacheKey::Target(target);
        let key = if server_id.is_empty() { by_target.clone() } else { CacheKey::Server(server_id.to_string()) };
        if let Some(load) = self.cache_loader.take() {
            if self.cached.is_empty() {
                let mut worlds = load(&key);
                if worlds.is_empty() && key != by_target {
                    worlds = load(&by_target);
                }
                self.set_cache(worlds);
            }
        }
        self.superseded_cache = (key != by_target).then_some(by_target);
        self.cache_key = Some(key);
    }

    /// The renames since the last call, oldest first.
    pub fn take_renames(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.renames)
    }

    /// The world to come back to (the user's last, or one just switched to).
    pub fn prefer_world(&mut self, name: Option<String>) {
        self.preferred_world = name;
    }

    /// Each world's newest lines for the disk cache, capped at `remote_initial_lines`
    /// (at least 10). Worlds without an epoch aren't cached.
    pub fn cache_snapshot(&self) -> Vec<CachedWorld> {
        let initial = self.settings.as_ref().map_or(0, |s| s.remote_initial_lines as usize);
        let cap = if initial == 0 { 100 } else { initial }.max(10);
        self.worlds
            .iter()
            .filter(|w| w.epoch != 0 && !w.lines.is_empty())
            .map(|w| {
                let lines: Vec<&Line> = w.lines.iter().filter(|l| !l.from_archive).collect();
                let lines = lines[lines.len().saturating_sub(cap)..]
                    .iter()
                    .map(|l| CachedLine {
                        text: l.text.clone(),
                        ts: l.ts,
                        seq: l.seq,
                        from_server: l.from_server,
                        gagged: l.gagged,
                        highlight: l.highlight.clone(),
                        original: l.original.clone(),
                    })
                    .collect();
                CachedWorld { name: w.name.clone(), epoch: w.epoch, lines, seen: w.seen.ranges().to_vec() }
            })
            .collect()
    }

    /// Changes whenever what `cache_snapshot` would return may have.
    pub fn cache_revision(&self) -> u64 {
        self.worlds.iter().map(|w| w.revision.wrapping_add(w.epoch)).fold(self.worlds.len() as u64, u64::wrapping_add)
    }

    fn world_from_cache(&mut self, c: CachedWorld) -> World {
        let lines = c
            .lines
            .iter()
            .map(|cl| {
                let mut l = self.new_line(&cl.text, cl.ts, cl.seq);
                l.from_server = cl.from_server;
                l.gagged = cl.gagged;
                l.highlight = cl.highlight.clone();
                l.original = cl.original.clone();
                // Shown before, and what's new is the server's to say (ClaimedNew): taken as
                // unviewed, every cached line was guessed ▶ when its world was shown (app.js
                // caches its lines whole, `viewed` and all, so its guesses stay right).
                l.viewed = true;
                l
            })
            .collect();
        let mut seen = SeenRanges::new();
        for &(a, b) in &c.seen {
            seen.mark(a, b);
        }
        World { name: c.name, epoch: c.epoch, lines, seen, ..World::default() }
    }

    /// How far the scrollback download after a connect has got, in tens of percent
    /// (the status bar's Scrollback badge, app.js `updateScrollbackProgress`); `None` once
    /// it's done, or when there was nothing to fetch. It counts the lines this download
    /// fetches, never what a world holds (user ruling 2026-12-05): fetched over fetched plus
    /// still owed, where a world the download is done with or will skip owes nothing, and
    /// lines held before it began - InitialState's, a kept buffer, the disk cache - are in
    /// neither number.
    pub fn backfill_progress(&self) -> Option<u32> {
        if self.backfill_phase == 0 {
            return None;
        }
        let (_, total) = self.backfill_targets();
        let (mut got, mut owed) = (0, 0);
        for (i, w) in self.worlds.iter().enumerate() {
            got += w.bf_got;
            if self.backfill_still_fetching(i, total) {
                owed += w.bf_left.min(total.saturating_sub(w.live_len()));
            }
        }
        (owed > 0).then(|| (got * 100 / (got + owed)) as u32 / 10 * 10)
    }

    /// The download's two targets in lines: a screenful for every world first (phase 1),
    /// then Remote Lines (phase 2), as app.js `startBackfill` sets them.
    fn backfill_targets(&self) -> (usize, usize) {
        let rows = self.view.map_or(24, |v| v.0);
        let phase1 = 75.max(rows);
        let initial = self.settings.as_ref().map_or(0, |s| s.remote_initial_lines as usize);
        (phase1, if initial == 0 { 100 } else { initial }.max(phase1))
    }

    /// Whether the download will still ask for world `i`: queued, asked, or still to be
    /// queued once phase 1 is done.
    fn backfill_still_fetching(&self, i: usize, total: usize) -> bool {
        self.worlds[i].backfill_may_fetch(total)
            && (self.backfill_phase == 1
                || self.backfill_queue.contains(&i)
                || self.requests.values().any(|&(k, w, _)| w == i && k != RequestKind::GapFill))
    }

    fn take(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.out)
    }

    fn send(&mut self, msg: WsMessage) {
        self.out.push(Effect::Send(Box::new(msg)));
    }

    fn changed(&mut self) {
        if !matches!(self.out.last(), Some(Effect::Changed)) {
            self.out.push(Effect::Changed);
        }
    }

    fn set_status(&mut self, s: Status) {
        if self.status != s {
            self.status = s;
            self.changed();
        }
    }

    // ---- what the owner calls ----

    /// Begin: open the first connection.
    pub fn start(&mut self, _now: Instant) -> Vec<Effect> {
        self.connect();
        self.take()
    }

    fn connect(&mut self) {
        self.phase = Phase::Connecting;
        self.reconnect_at = None;
        self.set_status(Status::Connecting { attempt: self.failures + 1 });
        self.out.push(Effect::Connect);
    }

    /// The user typed credentials (after `Status::NeedLogin`).
    pub fn login(&mut self, creds: Credentials, now: Instant) -> Vec<Effect> {
        let keep_key = self.creds.auth_key.clone();
        self.creds = Credentials { auth_key: creds.auth_key.or(keep_key), ..creds };
        self.held = false;
        if self.phase == Phase::NeedLogin && !self.challenge.is_empty() {
            self.authenticate();
        } else if matches!(self.phase, Phase::Closed | Phase::Idle) {
            self.connect();
        }
        let _ = now;
        self.take()
    }

    /// Start over on a fresh connection, as reloading the web page does (the menu's
    /// Reload and Resync): nothing kept, everything fetched again.
    pub fn restart(&mut self) -> Vec<Effect> {
        self.worlds.clear();
        self.actions.clear();
        self.current = 0;
        self.activity = 0;
        self.paused = false;
        self.changed();
        match self.phase {
            Phase::Idle | Phase::Closed => {
                self.reconnect_at = None;
                self.connect();
            }
            Phase::NeedLogin => {}
            _ => {
                self.restarting = true;
                self.out.push(Effect::Disconnect);
            }
        }
        self.take()
    }

    /// Try again now rather than wait out the countdown (app.js `forceReconnect`: the
    /// connection log's Retry, Connection Lost's Reconnect).
    pub fn reconnect_now(&mut self) -> Vec<Effect> {
        if self.phase == Phase::Closed && matches!(self.status, Status::Reconnecting { .. } | Status::Stopped(_)) {
            self.held = false;
            self.connect();
            self.changed();
        }
        self.take()
    }

    /// What this client logged in with, for another window to log in the same way.
    pub fn credentials(&self) -> Credentials {
        self.creds.clone()
    }

    /// The key was deleted (Settings' Modify Key → Delete): it shows as none.
    pub fn forget_auth_key(&mut self) {
        if let Some(s) = self.settings.as_mut() {
            self.settings_rev = self.settings_rev.wrapping_add(1);
            s.auth_key.clear();
            self.changed();
        }
    }

    /// A line this client shows itself, in the current world and never sent anywhere
    /// (app.js `appendClientLine`).
    /// `/update` typed here (src/selfupdate.rs): the server's half first - its answer
    /// (`UpdateOutcome`), an old server's bounce, a reconnect after its reload, or the
    /// timeout in `tick` then yields `Effect::SelfUpdate` for this program's own half.
    pub fn start_update(&mut self, want: crate::selfupdate::UpdateWant, now: Instant) -> Vec<Effect> {
        if self.update_flow.is_some() {
            return self.client_line("An update is already in progress.");
        }
        self.update_flow = Some(crate::selfupdate::ClientFlow::WaitingServer { want, since: now });
        let world_index = self.current;
        self.send(WsMessage::SendCommand { world_index, command: want.command() });
        self.take()
    }

    /// Is a `/update` under way (waiting for the server, or for it to come back)?
    pub fn update_in_progress(&self) -> bool {
        self.update_flow.is_some()
    }

    pub fn client_line(&mut self, text: &str) -> Vec<Effect> {
        let mut line = self.new_line(text, unix_now(), None);
        line.from_server = false;
        line.viewed = true;
        if let Some(w) = self.worlds.get_mut(self.current) {
            w.lines.push(line);
            w.touch();
            self.changed();
        }
        self.take()
    }

    /// `/version` in a GUI attached to another Clay: this GUI's build and, while it is
    /// online, the server's (`crate::attached_version_lines`); offline, its own line alone.
    pub fn version_lines(&mut self) -> Vec<Effect> {
        let lines: Vec<String> = match self.server_version_detail.clone().filter(|_| self.is_online()) {
            Some(remote) => crate::attached_version_lines(&crate::version_detail(), &remote).into(),
            None => vec![crate::get_version_string()],
        };
        let mut fx = Vec::new();
        for line in lines {
            fx.extend(self.client_line(&line));
        }
        fx
    }

    /// `/info`: ask the server for its report on `world` (`None`: the world shown).
    pub fn request_info(&mut self, world: Option<usize>) -> Vec<Effect> {
        self.send(WsMessage::RequestInfo { world_index: world.or(Some(self.current)) });
        self.take()
    }

    /// `line` was sent: the current world's splash goes, and its prompt too when the line
    /// answers it (`tfrun::typed_line_answers_prompt`: text for a MUD world, as the server
    /// clears its own; the MUD sends the next one). A command that stays on the server
    /// (`/url`, `/set`...) keeps the prompt - nothing would bring it back - and so does a
    /// chat world, whose prompt is its send target.
    pub fn command_sent(&mut self, line: &str) -> Vec<Effect> {
        if let Some(w) = self.worlds.get_mut(self.current) {
            let world_type = w.settings.as_ref().map_or("mud", |s| s.world_type.as_str());
            if crate::tfrun::typed_line_answers_prompt(line, world_type, w.echo_masked) {
                w.prompt.clear();
            }
            w.showing_splash = false;
            self.changed();
        }
        self.take()
    }

    /// A line this window took out of its input: reported to the server's shared input
    /// area (`InputEntered`) - what stays above (empty when masked) and the line as this
    /// window's history took it - when the server keeps one and the connection is up.
    pub fn report_input_line(&mut self, kept: String, history: Option<String>) -> Vec<Effect> {
        if self.server_input_sync && self.is_online() {
            self.send(WsMessage::InputEntered { origin: self.input_origin.clone(), kept, history });
        }
        self.take()
    }

    /// Multiuser: end this user's session (the server answers `LoggedOut`).
    pub fn logout(&mut self) -> Vec<Effect> {
        if self.multiuser && self.is_online() {
            self.send(WsMessage::Logout);
        }
        self.take()
    }

    /// The SSH password was typed (after `Status::NeedSshPassword`), and the SSH link has
    /// it: try again.
    pub fn ssh_password_entered(&mut self) -> Vec<Effect> {
        if matches!(self.status, Status::NeedSshPassword(_)) {
            self.held = false;
            self.failures = 0;
            self.connect();
        }
        self.take()
    }

    /// The user chose to trust a changed certificate, or an unknown server's.
    pub fn trust_cert(&mut self) -> Vec<Effect> {
        let trusted = match self.status.clone() {
            Status::CertMismatch(m) => Some((m.host, m.new_fingerprint)),
            Status::UnknownServer { host, fingerprint } => Some((host, fingerprint)),
            _ => None,
        };
        if let Some((host, fingerprint)) = trusted {
            self.out.push(Effect::TrustCert { host, fingerprint });
            self.held = false;
            self.connect();
        }
        self.take()
    }

    /// The window became visible or hidden (minimised).
    pub fn set_visible(&mut self, visible: bool, now: Instant) -> Vec<Effect> {
        if visible != self.visible {
            self.visible = visible;
            if self.is_online() {
                self.send(WsMessage::ClientVisibility { visible });
                if visible {
                    let cur = self.current;
                    self.claim_locally(cur, now);
                }
            }
        }
        self.take()
    }

    /// The output area holds this many rows and columns.
    /// The worlds whose view is scrolled back in this window (the shown world, a split's
    /// other pane): their buffers are never trimmed meanwhile (`World::trim`).
    pub fn set_pinned(&mut self, worlds: &[usize]) {
        for (i, w) in self.worlds.iter_mut().enumerate() {
            w.pinned = worlds.contains(&i);
        }
    }

    pub fn set_view(&mut self, rows: usize, cols: usize) -> Vec<Effect> {
        if self.view != Some((rows, cols)) {
            self.view = Some((rows, cols));
            if self.is_online() && !self.worlds.is_empty() {
                self.send_view_state();
            }
        }
        self.take()
    }

    fn send_view_state(&mut self) {
        if let Some((rows, cols)) = self.view {
            // `splits`, `links`: this GUI splits its own output and has its own link mode, so
            // a /split or /links the server ran comes back.
            self.send(WsMessage::UpdateViewState { world_index: self.current, visible_lines: rows, visible_columns: Some(cols), splits: true, links: true, input_sync: true });
        }
    }

    /// The worlds the switch keys skip: a split's other pane, unless it shows this one.
    fn skip(&self) -> Vec<usize> {
        self.split_skip.filter(|&w| w != self.current).into_iter().collect()
    }

    /// The worlds this connection's other windows (`/window`) show, for the server
    /// (`WsMessage::OtherViews`): they send nothing of their own, so without it a world
    /// on screen in one of them was unseen to the server, and Unseen First sent that
    /// window back to it from everywhere. Sent when the set changes, and again at each
    /// login (a new connection is a new client to the server).
    /// Also a split's other pane (`/split`); `dims` the size each is shown at.
    pub fn set_other_views(&mut self, mut worlds: Vec<usize>, dims: Vec<crate::websocket::ViewDims>) -> Vec<Effect> {
        worlds.sort_unstable();
        worlds.dedup();
        if worlds != self.other_views || dims != self.other_view_dims {
            self.other_views = worlds;
            self.other_view_dims = dims;
            if self.is_online() && self.server_takes_other_views {
                self.send_other_views();
            }
        }
        self.take()
    }

    fn send_other_views(&mut self) {
        self.send(WsMessage::OtherViews { worlds: self.other_views.clone(), dims: self.other_view_dims.clone() });
    }

    /// A split's focus moving to the other pane (`/split`): `index` becomes this window's
    /// world while the one left stays on screen there, so the server hears both at once -
    /// `MarkWorldSeen` with the other views as they are now (`others`) - and neither pane
    /// loses its ▶ markers. No world switch: nothing is claimed or asked for afresh.
    pub fn focus_world(&mut self, index: usize, mut others: Vec<usize>) -> Vec<Effect> {
        if index < self.worlds.len() && index != self.current {
            let previous = self.current;
            self.leaving_for_shell_cycle();
            self.current = index;
            others.sort_unstable();
            others.dedup();
            self.other_views = others.clone();
            if self.is_online() {
                let other_views = self.server_takes_other_views.then_some(others);
                self.send(WsMessage::MarkWorldSeen { world_index: index, previous_world_index: Some(previous), other_views });
                self.send_view_state();
            }
            self.changed();
        }
        self.take()
    }

    /// Show another world (the client keeps its own current world, as app.js does).
    pub fn switch_world(&mut self, index: usize, now: Instant) -> Vec<Effect> {
        self.switch_to(index, now);
        self.take()
    }

    /// True if the current world is a shell world the server still reports live (keys go
    /// to it, src/shell).
    pub fn current_is_live_shell(&self) -> bool {
        self.worlds.get(self.current).and_then(|w| w.shell.as_ref()).is_some_and(|s| s.live)
    }

    /// True if the current world hides its input (`World::hides_input`).
    pub fn current_hides_input(&self) -> bool {
        self.worlds.get(self.current).is_some_and(World::hides_input)
    }

    /// Send a key to the current shell world's program.
    pub fn shell_key(&mut self, key: crate::websocket::ShellKey) -> Vec<Effect> {
        let world_index = self.current;
        self.send(WsMessage::ShellInput { world_index, key: Some(key), text: None, paste: false });
        self.take()
    }

    /// Send typed/IME text to the current shell world's program.
    pub fn shell_text(&mut self, text: String) -> Vec<Effect> {
        let world_index = self.current;
        self.send(WsMessage::ShellInput { world_index, key: None, text: Some(text), paste: false });
        self.take()
    }

    /// Send a paste to the current shell world's program.
    pub fn shell_paste(&mut self, text: String) -> Vec<Effect> {
        let world_index = self.current;
        self.send(WsMessage::ShellInput { world_index, key: None, text: Some(text), paste: true });
        self.take()
    }

    /// Send a mouse event over the current shell world's grid.
    #[allow(clippy::too_many_arguments)]
    pub fn shell_mouse(&mut self, kind: &str, button: u8, col: u16, row: u16, ctrl: bool, alt: bool, shift: bool) -> Vec<Effect> {
        let world_index = self.current;
        self.send(WsMessage::ShellMouse { world_index, kind: kind.to_string(), button, col, row, ctrl, alt, shift });
        self.take()
    }

    fn switch_to(&mut self, index: usize, now: Instant) {
        if index < self.worlds.len() && index != self.current {
            let previous = self.current;
            self.leaving_for_shell_cycle();
            self.current = index;
            // A world that has had output since its splash shows the output (app.js
            // switchWorldLocal).
            if let Some(w) = self.worlds.get_mut(index) {
                if w.showing_splash && w.was_connected && !w.lines.is_empty() {
                    w.showing_splash = false;
                }
            }
            self.claim_locally(index, now);
            if self.is_online() {
                self.send(WsMessage::MarkWorldSeen { world_index: index, previous_world_index: Some(previous), other_views: None });
                self.send(WsMessage::RequestWorldState { world_index: index });
                self.send_view_state();
            }
            self.changed();
        }
    }

    /// Ask the server which world comes next, previous, or has the oldest pending output
    /// (its switching rules: unseen-first or alphabetical). The answer, `CalculatedWorld`,
    /// switches.
    pub fn request_world(&mut self, which: WorldRequest) -> Vec<Effect> {
        let current_index = self.current;
        // Never onto the world in a split's other pane.
        let exclude = self.skip();
        let msg = match which {
            WorldRequest::Next => WsMessage::CalculateNextWorld { current_index, exclude },
            WorldRequest::Prev => WsMessage::CalculatePrevWorld { current_index, exclude },
            WorldRequest::OldestPending => WsMessage::CalculateOldestPending { current_index, exclude },
        };
        if self.is_online() {
            self.send(msg);
        }
        self.take()
    }

    /// ^A Space: the next shell world, or back.
    pub fn cycle_shell(&mut self, now: Instant) -> Vec<Effect> {
        if let Some(target) = self.shell_cycle_target() {
            self.switch_to(target, now);
        }
        self.take()
    }

    /// Step through the connected worlds in list order, `n` at a time (app.js
    /// `cycleConnectedWorldLocal`); negative goes back.
    pub fn cycle_connected(&mut self, n: isize, now: Instant) -> Vec<Effect> {
        let skip = self.skip();
        // A hidden shell world isn't one of the connected worlds cycled through.
        let connected: Vec<usize> = (0..self.worlds.len()).filter(|&i| self.worlds[i].connected && !self.worlds[i].is_hidden() && !skip.contains(&i)).collect();
        if !connected.is_empty() {
            let pos = connected.iter().position(|&i| i == self.current);
            let len = connected.len() as isize;
            let next = match pos {
                Some(p) => (p as isize + n).rem_euclid(len),
                None if n >= 0 => 0,
                None => len - 1,
            };
            self.switch_to(connected[next as usize], now);
        }
        self.take()
    }

    /// Where ^A Space goes from here (`shell::cycle::next`).
    pub fn shell_cycle_target(&self) -> Option<usize> {
        let places: Vec<crate::shell::cycle::Place> = self.worlds.iter()
            .map(|w| crate::shell::cycle::Place { name: &w.name, shell: w.is_shell(), connected: w.connected, activity: w.is_activity })
            .collect();
        crate::shell::cycle::next(&places, self.current, self.shell_from.as_deref(), &self.skip())
    }

    /// The world left is the one ^A Space comes back to, unless it is a shell world.
    fn leaving_for_shell_cycle(&mut self) {
        if let Some(w) = self.worlds.get(self.current).filter(|w| !w.is_shell()) {
            self.shell_from = Some(w.name.clone());
        }
    }

    /// What the map pane shows (none when it is closed): the server hears it when it
    /// changes, and again after each login.
    pub fn map_watch(&mut self, views: Vec<crate::map::wire::MapViewReq>) -> Vec<Effect> {
        if views != self.map_views {
            self.map_views = views;
            if self.phase == Phase::Online && self.server_map {
                self.send(WsMessage::MapWatch { views: self.map_views.clone() });
            }
        }
        self.take()
    }

    /// A map request to the server (MapRoute, MapStop, MapSearch), when it has the map
    /// and this client is online.
    pub fn map_send(&mut self, msg: WsMessage) -> Vec<Effect> {
        if self.phase == Phase::Online && self.server_map {
            self.send(msg);
        }
        self.take()
    }

    /// This window showed `world` through `seq` (more-mode, `ui/more.rs`): it released held
    /// lines, or switched to or away from the world. Every other interface lets go of its
    /// own held lines up to there. Only to a server that takes it.
    pub fn shown_through(&mut self, world: usize, seq: u64) -> Vec<Effect> {
        if self.phase == Phase::Online && self.server_shown_through {
            self.send(WsMessage::ShownThrough { world_index: world, seq });
        }
        self.take()
    }

    /// Release `count` screen rows of the server's held output for `world` (0 = all),
    /// counting them released straight away as app.js does.
    pub fn release_pending(&mut self, world: usize, count: usize) -> Vec<Effect> {
        if let Some(w) = self.worlds.get_mut(world) {
            if w.pending_count > 0 {
                w.pending_count = if count == 0 { 0 } else { w.pending_count.saturating_sub(count) };
                let msg = WsMessage::ReleasePending { world_index: world, count };
                if self.phase == Phase::Online {
                    self.send(msg);
                }
                self.changed();
            }
        }
        self.take()
    }

    /// The Activity world: drop the lines that came from a `shown` world, now on screen in
    /// this program (any window, any pane), so no longer activity here (user request
    /// 2026-11-05). The server already sends none from them while they are; this takes the
    /// ones that came before. True when any went.
    pub fn drop_activity_from(&mut self, shown: &[String]) -> bool {
        let Some(w) = self.worlds.iter_mut().find(|w| w.is_activity) else { return false };
        let before = w.lines.len();
        w.lines.retain(|l| {
            !crate::util::activity_line_world(&l.text).is_some_and(|n| shown.iter().any(|s| s.eq_ignore_ascii_case(&n)))
        });
        if w.lines.len() == before {
            return false;
        }
        w.touch();
        self.changed();
        true
    }

    /// Ctrl+L (app.js `redraw`): drop this client's own notices from the current world and
    /// clear its ▶ markers there.
    pub fn redraw(&mut self) -> Vec<Effect> {
        let me = self.display_id;
        if let Some(w) = self.worlds.get_mut(self.current) {
            w.lines.retain(|l| l.from_server);
            for l in &mut w.lines {
                if l.display_id == Some(me) {
                    l.display_id = None;
                }
            }
            w.claim = None;
            w.touch();
            self.changed();
        }
        self.take()
    }

    /// Anything else the GUI sends (commands and the like), if connected.
    /// A copy for another window of this connection (see `Session::follower`): the same
    /// worlds, output and settings, then the same messages as they come. Its own requests
    /// are numbered apart from this one's, so the two can never answer to each other's.
    pub fn follower(&self) -> ClientCore {
        let mut c = self.clone();
        c.out.clear();
        c.next_request_id = c.next_request_id.max(1) + (1 << 40);
        c
    }

    /// The scrollback request `id`, if this core made it and it's still waiting.
    pub fn pending_request(&self, id: u64) -> Option<PendingRequest> {
        self.requests.get(&id).map(|&(k, w, at)| PendingRequest(k, w, at))
    }

    /// Take on another core's request (a follower, before the answer to its leader's
    /// request): so the answer lands in the same place in both.
    pub fn adopt_request(&mut self, id: u64, request: PendingRequest) {
        self.requests.insert(id, (request.0, request.1, request.2));
    }

    /// The user did something in this window (a key, a click, the wheel, a menu): a
    /// paused session asks the server to resume it, once.
    pub fn user_active(&mut self) -> Vec<Effect> {
        if self.paused && self.server_resumes && !self.resume_asked && self.is_online() {
            self.resume_asked = true;
            self.send(WsMessage::ResumeSession);
        }
        self.take()
    }

    /// A click on a command link, or Enter on one in link mode: the server sends `command`
    /// to that world as it is written. Only to a server that marks links (`server_link_key`):
    /// an older one would close the connection on a message it doesn't know.
    pub fn link_send(&mut self, world_index: usize, command: String) -> Vec<Effect> {
        if self.server_link_key != 0 && self.is_online() {
            if let Some(w) = self.worlds.get_mut(world_index) {
                w.last_activity = Some(Instant::now());
            }
            self.send(WsMessage::LinkSend { world_index, command });
        }
        self.take()
    }

    pub fn send_message(&mut self, msg: WsMessage) -> Vec<Effect> {
        if self.is_online() {
            if let WsMessage::SendCommand { world_index, .. } = &msg {
                if let Some(w) = self.worlds.get_mut(*world_index) {
                    w.last_activity = Some(Instant::now());
                }
            }
            self.send(msg);
        }
        self.take()
    }

    pub fn handle(&mut self, input: Input, now: Instant) -> Vec<Effect> {
        let on_pipe = matches!(input, Input::OpenedOnPipe);
        match input {
            Input::Opened | Input::OpenedOnPipe | Input::OpenedTls(_) => {
                self.on_pipe = on_pipe;
                self.server = if let Input::OpenedTls(server) = input { server } else { THIS_MACHINE };
                self.making = None;
                self.sent = None;
                self.peer_offered = false;
                self.phase = Phase::AwaitHello;
                self.challenge.clear();
                self.last_rx = now;
                self.hello_deadline = Some(now + HELLO_TIMEOUT);
                self.set_status(Status::LoggingIn);
            }
            Input::Closed(reason) => self.on_closed(reason, now),
            Input::CertMismatch(m) => {
                self.held = true;
                self.phase = Phase::Closed;
                self.reconnect_at = None;
                self.set_status(Status::CertMismatch(m));
            }
            Input::SshPassword(ask) => {
                self.held = true;
                self.phase = Phase::Closed;
                self.reconnect_at = None;
                self.set_status(Status::NeedSshPassword(ask));
            }
            Input::LoginMade(order, made) => {
                // One made for a connection that is gone answers nothing.
                if self.making.as_ref() == Some(&order.challenge) {
                    self.making = None;
                    match made {
                        Some(made) => self.send_login(*made, order.username),
                        None => self.stop(crate::login2::BAD_OFFER),
                    }
                }
            }
            Input::Message(msg) => {
                self.last_rx = now;
                self.on_message(*msg, now);
            }
        }
        self.take()
    }

    /// The clock moved on: keepalives, watchdogs, reconnects, the backfill pump.
    pub fn tick(&mut self, now: Instant) -> Vec<Effect> {
        let slept = self.last_tick.is_some_and(|t| now.saturating_duration_since(t) > SLEEP_GAP);
        self.last_tick = Some(now);
        if let Some(at) = self.reconnect_at {
            if now >= at {
                self.connect();
            }
        }
        if self.phase == Phase::AwaitHello && self.hello_deadline.is_some_and(|d| now >= d) {
            self.hello_deadline = None;
            self.out.push(Effect::Disconnect);
        }
        // The server never answered the /update: go on with our own half.
        if let Some(crate::selfupdate::ClientFlow::WaitingServer { want, since }) = self.update_flow {
            if now.saturating_duration_since(since) >= crate::selfupdate::SERVER_ANSWER_TIMEOUT {
                self.update_flow = None;
                self.client_line(&crate::selfupdate::server_no_answer());
                self.out.push(Effect::SelfUpdate { want });
            }
        }
        if self.is_online() {
            if slept && self.wake_deadline.is_none() {
                // The machine slept: a socket can look open and be long dead.
                self.wake_deadline = Some(now + WAKE_TIMEOUT);
                self.send(WsMessage::Ping);
            }
            if self.wake_deadline.is_some_and(|d| now >= d) || now.saturating_duration_since(self.last_rx) > LIVENESS {
                let silent = now.saturating_duration_since(self.last_rx).as_secs();
                match self.wake_deadline.take() {
                    Some(_) => self.reports.push(("resumeReconnect", format!("reason=pongTimeout after sleep, silent {silent}s"))),
                    None => self.reports.push(("forceReconnect", format!("reason=silent {silent}s"))),
                }
                self.out.push(Effect::Disconnect);
                return self.take();
            }
            if self.next_keepalive.is_none_or(|t| now >= t) {
                self.next_keepalive = Some(now + KEEPALIVE);
                self.send(WsMessage::Ping);
                let acked = self.ack_list();
                self.send(WsMessage::PongCheck { nonce: 0, acked });
            }
            self.watchdogs(now);
            self.pump_backfill(now);
        }
        self.take()
    }

    // ---- connection ----

    fn on_closed(&mut self, reason: String, now: Instant) {
        let was_online = self.is_online();
        let awaiting_user = self.phase == Phase::NeedLogin;
        self.phase = Phase::Closed;
        self.hello_deadline = None;
        self.wake_deadline = None;
        self.next_keepalive = None;
        self.requests.clear();
        self.backfill_inflight = false;
        self.backfill_at = None;
        self.resume_sent.clear();
        for w in &mut self.worlds {
            w.connected = false;
        }
        if awaiting_user {
            // The server gave up waiting for a login; reconnect once the user has typed it,
            // not on a timer under their login screen.
            self.held = true;
        }
        if self.held {
            return;
        }
        if was_online {
            self.failures = 0;
        }
        if std::mem::take(&mut self.restarting) {
            self.reconnect_at = None;
            self.connect();
            self.changed();
            return;
        }
        let delay = match self.reload_retries.as_mut() {
            Some(n) if *n < RELOAD_RETRIES => {
                *n += 1;
                Duration::from_secs(if *n == 1 { 2 } else { 1 })
            }
            _ => {
                self.reload_retries = None;
                self.failures += 1;
                Duration::from_secs(BACKOFF[(self.failures as usize - 1).min(BACKOFF.len() - 1)])
            }
        };
        let at = now + delay;
        self.reconnect_at = Some(at);
        self.set_status(Status::Reconnecting { at, attempt: self.failures + 1, reason });
        self.changed();
    }

    fn on_message(&mut self, msg: WsMessage, now: Instant) {
        // Nothing from a server that hasn't proved itself yet (src/login2.rs).
        if self.server.unknown().is_some() && !matches!(msg, WsMessage::ServerHello { .. } | WsMessage::AuthResponse { .. }) {
            return;
        }
        match msg {
            WsMessage::ServerHello { multiuser_mode, challenge, peer_login, login2 } => {
                self.hello_deadline = None;
                self.multiuser = multiuser_mode;
                // Only on a channel this client opened as the pipe, whatever a hello says; and
                // through a pipe it is the only login there is.
                if self.on_pipe && !peer_login {
                    self.held = true;
                    self.set_status(Status::Stopped("That Clay doesn't offer the SSH Pipe's login (an older Clay?): attach to its port instead.".into()));
                    self.out.push(Effect::Disconnect);
                    return;
                }
                self.peer_offered = peer_login && self.on_pipe;
                if challenge.is_empty() {
                    // Never answer without a challenge: a bare hash replays (CLAUDE.md).
                    self.held = true;
                    self.set_status(Status::Stopped("The server sent no login challenge.".into()));
                    self.out.push(Effect::Disconnect);
                    return;
                }
                self.challenge = challenge;
                self.offer = login2;
                if let (Way::Ask, Some(cert)) = (crate::login2::way(self.offer.as_ref(), &self.server), self.server.unknown()) {
                    let (host, fingerprint) = (cert.host_port.clone(), cert.fingerprint.clone());
                    self.held = true;
                    self.set_status(Status::UnknownServer { host, fingerprint });
                    self.out.push(Effect::Disconnect);
                    return;
                }
                self.authenticate();
            }
            WsMessage::AuthResponse { success, error, multiuser_mode, login2_proof, .. } => {
                match crate::login2::verdict(&self.server, self.sent.as_ref(), success, error.as_deref(), login2_proof.as_deref()) {
                    Verdict::In => {
                        if let Some(cert) = self.server.cert.as_mut().filter(|c| !c.known) {
                            cert.known = true;
                            self.out.push(Effect::TrustCert { host: cert.host_port.clone(), fingerprint: cert.fingerprint.clone() });
                        }
                        self.on_auth_response(true, None, multiuser_mode);
                    }
                    Verdict::Unasked => {}
                    // `error` as the server said it where something looks at its text.
                    Verdict::Refused(why) => {
                        self.multiuser |= error.as_deref() == Some("Username required");
                        self.on_auth_response(false, Some(why), multiuser_mode);
                    }
                    Verdict::NoProof => self.stop(crate::login2::NO_PROOF),
                }
            }
            WsMessage::KeyGenerated { auth_key } => self.adopt_key(auth_key),
            WsMessage::ThemeCssVarsUpdated { colors_json, .. } => {
                // A live theme edit (the theme editor): the colours as the settings carry them.
                if let Some(s) = self.settings.as_mut() {
                    self.settings_rev = self.settings_rev.wrapping_add(1);
                    if !colors_json.is_empty() && s.theme_colors_json != colors_json {
                        s.theme_colors_json = colors_json;
                        self.changed();
                    }
                }
            }
            // The server's half of this client's /update is over (src/selfupdate.rs):
            // wait to be connected again if it reloads, else go on with our own.
            WsMessage::UpdateOutcome { reloading, .. } => {
                if let Some(flow) = self.update_flow.take() {
                    if reloading {
                        self.update_flow = Some(crate::selfupdate::ClientFlow::WaitingReconnect { want: flow.want() });
                    } else {
                        self.out.push(Effect::SelfUpdate { want: flow.want() });
                    }
                }
            }
            // A server from before UpdateOutcome bounces /update back instead of
            // answering it: it can't be updated from here, so go on with our own.
            WsMessage::ExecuteLocalCommand { command } if self.update_flow.is_some() && is_update_command(&command) => {
                let flow = self.update_flow.take().expect("checked");
                self.client_line(&crate::selfupdate::server_too_old());
                self.out.push(Effect::SelfUpdate { want: flow.want() });
            }
            // A command the server parsed that opens something on this side (app.js
            // `executeLocalCommand`): the window acts on it.
            m @ (WsMessage::ExecuteLocalCommand { .. } | WsMessage::SetInputBuffer { .. }) => self.out.push(Effect::Event(Box::new(m))),
            WsMessage::KeybindingsUpdated { bindings_json, shell_cycle_keys } => {
                // The key table changed (the keybind editor): the window's keys follow.
                if let Some(s) = self.settings.as_mut() {
                    self.settings_rev = self.settings_rev.wrapping_add(1);
                    if !bindings_json.is_empty() && (s.keybindings_json != bindings_json || s.shell_cycle_keys != shell_cycle_keys) {
                        s.keybindings_json = bindings_json;
                        s.shell_cycle_keys = shell_cycle_keys;
                        self.changed();
                    }
                }
            }
            WsMessage::LoggedOut => {
                // Multiuser: this login is over; the connection stays for the next one.
                self.worlds.clear();
                self.actions.clear();
                self.splash_lines.clear();
                self.current = 0;
                self.activity = 0;
                self.creds.password = None;
                self.phase = Phase::NeedLogin;
                self.set_status(Status::NeedLogin { multiuser: self.multiuser, error: None });
                self.changed();
            }
            WsMessage::InitialState { worlds, settings, current_world_index, your_display_id, actions, tf_status, splash_lines, other_views, expand_line, picture_upload, history_on_demand, server_version, server_version_detail, map, resume_session, info_report, translate, shell_worlds, web_front, server_sound, change_password, link_key, shown_through, server_id, input_sync, input_sent, input_history, .. } => {
                self.server_map = map;
                // The input area is the server's: its lines and history replace this window's.
                self.server_input_sync = input_sync;
                if input_sync {
                    self.out.push(Effect::InputArea { sent: input_sent, history: input_history });
                }
                self.server_link_key = link_key;
                self.server_web_front = web_front;
                self.server_sound = server_sound;
                self.server_change_password = change_password;
                self.server_info_report = info_report;
                self.server_translate = translate;
                self.server_shell_worlds = shell_worlds;
                // A pause is a connection's: a new one starts unpaused, and a resync's
                // `PausedState` follows if this one still is. Kept, the badge outlived a
                // reconnect (a server's reload) and nothing ever took it down.
                self.paused = false;
                self.resume_asked = false;
                self.server_resumes = resume_session;
                self.server_shown_through = shown_through;
                self.server_version_detail = crate::server_version_detail(&server_version_detail, &server_version);
                self.server_takes_other_views = other_views;
                self.server_expands_line = expand_line;
                self.server_picture_upload = picture_upload;
                self.server_history_on_demand = history_on_demand;
                self.initial_states += 1;
                self.actions = actions;
                self.actions_rev = self.actions_rev.wrapping_add(1);
                self.splash_lines = splash_lines;
                self.note_cache_key(&server_id, web_front);
                self.on_initial_state(worlds, settings, current_world_index, your_display_id, now);
                // Connected again after the server's /update reload: our own half now.
                if let Some(crate::selfupdate::ClientFlow::WaitingReconnect { want }) = self.update_flow.take() {
                    self.out.push(Effect::SelfUpdate { want });
                }
                for entry in tf_status {
                    if let Some(w) = self.worlds.get_mut(entry.world_index) {
                        w.tf_status = Some(entry.view);
                    }
                }
                // Until the server's next ActivityUpdate: the other worlds with something
                // to read (app.js recomputes it the same way on connect).
                let cur = self.current;
                self.activity =
                    self.worlds.iter().enumerate().filter(|(i, w)| *i != cur && !w.activity_paused() && (w.unseen > 0 || w.pending_count > 0)).count();
            }
            WsMessage::GlobalSettingsUpdated { settings, .. } => {
                if !settings.auth_key.is_empty() {
                    self.adopt_key(settings.auth_key.clone());
                }
                self.settings = Some(settings);
                self.settings_rev = self.settings_rev.wrapping_add(1);
                self.changed();
            }
            WsMessage::ServerData { world_index, data, is_viewed, ts, from_server, seq, end_seq, flush, gagged, archive_sourced, highlight_colors, originals } => {
                let d = Data { world_index, data, is_viewed, ts, from_server, seq, end_seq, flush, gagged, archive_sourced, highlight_colors, originals };
                self.on_server_data(d);
            }
            WsMessage::ScrollbackLines { world_index, lines, backfill_complete, clamped_by_pending, request_id } => {
                self.on_scrollback(world_index, lines, backfill_complete, clamped_by_pending, request_id, now)
            }
            WsMessage::HistoryLines { world_index, request_id, before_seq, archive_before, lines, archive, done } => {
                self.on_history(world_index, request_id, (before_seq, archive_before), lines, archive, done)
            }
            WsMessage::ResyncRequired { world_index, from_seq } => self.request_gap_fill(world_index, Some(from_seq), now),
            WsMessage::WorldStateResponse { world_index, pending_count, prompt, deliverable_high_seq, .. } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.pending_count = pending_count;
                    w.prompt = prompt;
                    let have = w.seen.frontier();
                    let pending = w.gap_fill_pending;
                    self.changed();
                    if have > 0 && have < deliverable_high_seq && !pending {
                        self.request_gap_fill(world_index, Some(have), now);
                    }
                }
            }
            WsMessage::PendingReleased { world_index, count, through_seq } => {
                // A gap-fill held back behind the backlog can go now.
                if self.worlds.get(world_index).is_some_and(|w| w.gap_fill_pending) {
                    self.worlds[world_index].gap_fill_pending = false;
                    self.request_gap_fill(world_index, None, now);
                }
                self.out.push(Effect::Event(Box::new(WsMessage::PendingReleased { world_index, count, through_seq })));
            }
            // Another interface showed a world through a line: the window lets go of its own
            // held lines up to there.
            m @ WsMessage::ShownThrough { .. } => self.out.push(Effect::Event(Box::new(m))),
            WsMessage::Ping => self.send(WsMessage::Pong),
            WsMessage::Pong => {
                if self.wake_deadline.take().is_some() {
                    // Awake and still connected: catch up on what happened meanwhile.
                    self.send(WsMessage::RequestState);
                }
            }
            WsMessage::PingCheck { nonce } => {
                let acked = self.ack_list();
                self.send(WsMessage::PongCheck { nonce, acked });
            }
            WsMessage::ServerReloading => self.reload_retries = Some(0),
            WsMessage::ClaimedNew { world_index, seqs } => self.on_claimed(world_index, seqs, now),
            WsMessage::ReleasedNew { world_index } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.claim = None;
                    let me = self.display_id;
                    let mut any = false;
                    for l in &mut w.lines {
                        if l.display_id == Some(me) {
                            l.display_id = None;
                            any = true;
                        }
                    }
                    if any {
                        w.touch();
                        self.changed();
                    }
                }
            }
            WsMessage::WorldFlushed { world_index } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.showing_splash = false;
                    w.lines.clear();
                    w.partial.clear();
                    w.history_done = false;
                    w.history_inflight = None;
                    w.touch();
                    self.changed();
                }
            }
            WsMessage::PromptUpdate { world_index, prompt } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.prompt = prompt;
                    self.changed();
                }
            }
            WsMessage::PendingLinesUpdate { world_index, count } | WsMessage::PendingCountUpdate { world_index, count } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    // Text held by the server's more-mode came from the MUD all the same.
                    self.live_text |= count > w.pending_count && !w.activity_paused();
                    w.pending_count = count;
                    self.changed();
                }
            }
            WsMessage::UnseenUpdate { world_index, count } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.unseen = count;
                    self.changed();
                }
            }
            WsMessage::UnseenCleared { world_index } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.unseen = 0;
                    self.changed();
                }
            }
            WsMessage::WorldConnected { world_index, name, secure } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.connected = true;
                    w.connected_at = Some(Instant::now());
                    w.secure = secure;
                    w.was_connected = true;
                    w.name = name;
                    // The attempt is over, whatever order the settings come in.
                    if let Some(s) = w.settings.as_mut() {
                        s.connecting = false;
                    }
                    self.changed();
                }
            }
            WsMessage::WorldDisconnected { world_index } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.connected = false;
                    if let Some(s) = w.settings.as_mut() {
                        s.connecting = false;
                    }
                    // The connection's echo mask (a password prompt's IAC WILL ECHO) ends
                    // with it; keeping it masked every key typed into the next connection.
                    w.echo_masked = false;
                    // So does its prompt (the server put it in the output as a line).
                    w.prompt.clear();
                    // A shell world: freeze its screen (the session is gone server-side).
                    if let Some(screen) = w.shell.as_mut() {
                        screen.set_exited();
                    }
                    self.changed();
                }
            }
            WsMessage::ShellScreen { world_index, frame, base_frame, cols, rows, lines, cursor, mode, title, live, .. } => {
                let accepted = match self.worlds.get_mut(world_index) {
                    Some(w) => match w.shell.as_mut() {
                        Some(screen) => screen.apply_msg(frame, base_frame, cols, rows, &lines, cursor, mode, title.clone(), live),
                        None if base_frame.is_none() => {
                            let mut screen = crate::shell::ShellScreen::new(cols, rows);
                            let ok = screen.apply_msg(frame, None, cols, rows, &lines, cursor, mode, title.clone(), live);
                            w.shell = Some(screen);
                            ok
                        }
                        None => false,
                    },
                    None => true,
                };
                if !accepted {
                    // A delta we can't build on: ask for the whole screen.
                    self.send(WsMessage::RequestWorldState { world_index });
                }
                self.changed();
            }
            WsMessage::WorldAdded { world } => {
                let at = world.index.min(self.worlds.len());
                let w = self.world_from_msg(&world, true);
                self.worlds.insert(at, w);
                if self.current >= at && self.worlds.len() > 1 {
                    self.current += 1;
                }
                self.changed();
            }
            WsMessage::WorldRemoved { world_index } => {
                if world_index < self.worlds.len() {
                    self.worlds.remove(world_index);
                    if self.current > world_index || self.current >= self.worlds.len() {
                        self.current = self.current.saturating_sub(1);
                    }
                    self.requests.retain(|_, r| r.1 != world_index);
                    for r in self.requests.values_mut() {
                        if r.1 > world_index {
                            r.1 -= 1;
                        }
                    }
                    self.changed();
                }
            }
            WsMessage::ShowTagsChanged { show_tags } => {
                if let Some(s) = self.settings.as_mut() {
                    self.settings_rev = self.settings_rev.wrapping_add(1);
                    s.show_tags = show_tags;
                }
                self.changed();
            }
            // The client keeps its own current world (app.js ignores the console's switch).
            WsMessage::WorldSwitched { .. } => {}
            WsMessage::ActionsUpdated { actions } => {
                self.actions = actions;
                self.actions_rev = self.actions_rev.wrapping_add(1);
                self.changed();
            }
            WsMessage::ActivityUpdate { count } => {
                self.activity = count;
                self.changed();
            }
            WsMessage::PausedState { paused } => {
                self.paused = paused;
                self.resume_asked = false;
                self.changed();
            }
            WsMessage::StatsUpdate { world_index, stats } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.stats = stats;
                    self.changed();
                }
            }
            // The map (src/map): where you are and the walk; an area's rooms.
            WsMessage::MapState { world_index, state } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.map.state = state;
                    self.changed();
                }
            }
            WsMessage::MapArea { world_index, area, area_name, level, levels, replace, rooms, .. } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.map.note_area_name(&area, &area_name);
                    if !levels.is_empty() {
                        w.map.levels.insert(area.clone(), levels);
                    }
                    w.map.apply_area(area, level, replace, rooms);
                    self.changed();
                }
            }
            WsMessage::BarTexts { texts } => {
                if let Some(s) = self.settings.as_mut() {
                    s.bar_texts = texts;
                    self.changed();
                }
            }
            WsMessage::TfStatus { world_index, view } => {
                match view {
                    // No view: TF's status area is gone everywhere.
                    None => self.worlds.iter_mut().for_each(|w| w.tf_status = None),
                    Some(v) => {
                        if let Some(w) = self.worlds.get_mut(world_index) {
                            w.tf_status = Some(v);
                        }
                    }
                }
                self.changed();
            }
            WsMessage::GmcpUserToggled { world_index, enabled } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.gmcp_user_enabled = enabled;
                    self.changed();
                }
            }
            WsMessage::EchoMaskChanged { world_index, masked } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.echo_masked = masked;
                    self.changed();
                }
            }
            WsMessage::NotesChanged { world_index, has_notes } => {
                if let Some(s) = self.worlds.get_mut(world_index).and_then(|w| w.settings.as_mut()) {
                    s.has_notes = has_notes;
                    self.changed();
                }
            }
            WsMessage::WorldSettingsUpdated { world_index, settings, name } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.settings = Some(settings);
                    let old = std::mem::replace(&mut w.name, name.clone());
                    if old != name {
                        for kept in self.shell_from.iter_mut().chain(&mut self.preferred_world) {
                            if *kept == old {
                                *kept = name.clone();
                            }
                        }
                        if let Some(i) = self.resume_sent.remove(&old) {
                            self.resume_sent.insert(name.clone(), i);
                        }
                        self.renames.push((old, name));
                    }
                    self.changed();
                }
            }
            // The server's answer to Esc-w / Esc-{ / Esc-} (or a /world). switch_to, not
            // switch_world: that one takes the queued effects, and dropping them here threw
            // away the MarkWorldSeen that clears the world's activity on the server and
            // releases this client's ▶ in the world it left.
            WsMessage::CalculatedWorld { index: Some(index) } => {
                self.switch_to(index, now);
                self.out.push(Effect::Changed);
            }
            WsMessage::CalculatedWorld { index: None } => {}
            WsMessage::WorldSwitchResult { world_index, pending_count, .. } => {
                if let Some(w) = self.worlds.get_mut(world_index) {
                    w.pending_count = pending_count;
                }
                self.switch_to(world_index, now);
                self.out.push(Effect::Changed);
            }
            // This window's own line, back from the server for the other windows on the
            // connection; the window that typed it has it already.
            WsMessage::InputEntered { ref origin, .. } if *origin == self.input_origin => {}
            other => self.out.push(Effect::Event(Box::new(other))),
        }
    }

    /// Nothing more goes to this server, and nothing reconnects by itself.
    fn stop(&mut self, why: &str) {
        self.held = true;
        self.set_status(Status::Stopped(why.into()));
        self.out.push(Effect::Disconnect);
    }

    /// The login, and where this window was (what it has of each world).
    fn send_login(&mut self, made: Made, username: Option<String>) {
        let resume = self.ack_list();
        let resume_epochs: Vec<(usize, u64)> = self
            .worlds
            .iter()
            .enumerate()
            .filter(|(_, w)| w.seen.frontier() > 0 && w.epoch != 0)
            .map(|(i, w)| (i, w.epoch))
            .collect();
        self.resume_sent =
            resume.iter().filter_map(|&(i, _)| self.worlds.get(i).map(|w| (w.name.clone(), i))).collect();
        self.sent = made.sent;
        self.send(WsMessage::AuthRequest {
            username,
            password_hash: made.password_hash,
            current_world: None,
            auth_key: made.auth_key,
            request_key: false,
            challenge_response: true,
            resume,
            resume_epochs,
            client_version: self.client_version.clone(),
            client_uid: self.client_uid.clone(),
            // This GUI's other windows share the connection; another GUI on this machine
            // shares the uid, not this.
            instance_id: crate::util::process_instance_id().to_string(),
            // This GUI's text-to-speech is kept under its key (its program on its OS).
            interface_key: crate::font_profile::native_key().to_string(),
            login2: made.login2,
        });
    }

    fn authenticate(&mut self) {
        let order = |credential: Credential, username: Option<String>| Order {
            offer: self.offer.clone(),
            challenge: self.challenge.clone(),
            binding: self.server.binding().to_string(),
            username,
            credential,
        };
        // Through the SSH Pipe: no credential at all (src/sshpipe.rs).
        if self.peer_offered {
            self.phase = Phase::AwaitAuth { with_key: false };
            self.send_login(Made { password_hash: String::new(), auth_key: None, login2: None, sent: None }, None);
            return;
        }
        let key = self.creds.auth_key.clone().filter(|k| !k.is_empty());
        // A key logs in on a clay_multi server too: the server names the user by it.
        if let (Some(key), false) = (key, self.key_failed) {
            let made = order(Credential::AuthKey(key), None).make();
            self.phase = Phase::AwaitAuth { with_key: true };
            match made {
                Some(made) => self.send_login(made, None),
                None => self.stop(crate::login2::BAD_OFFER),
            }
            return;
        }
        let username = self.creds.username.clone().filter(|u| !u.is_empty());
        match self.creds.password.clone() {
            Some(pw) if !self.multiuser || username.is_some() => {
                let order = order(Credential::PasswordHash(hash_password(pw.trim())), if self.multiuser { username } else { None });
                self.phase = Phase::AwaitAuth { with_key: false };
                // A password's own key takes a moment to make: not here.
                if self.offer.is_some() {
                    self.making = Some(self.challenge.clone());
                    self.out.push(Effect::MakeLogin(Box::new(order)));
                } else if let Some(made) = order.make() {
                    self.send_login(made, order.username);
                }
            }
            _ => {
                self.phase = Phase::NeedLogin;
                self.set_status(Status::NeedLogin { multiuser: self.multiuser, error: None });
            }
        }
    }

    fn on_auth_response(&mut self, success: bool, error: Option<String>, multiuser_mode: bool) {
        let with_key = matches!(self.phase, Phase::AwaitAuth { with_key: true });
        if success {
            self.phase = Phase::Online;
            self.failures = 0;
            self.reload_retries = None;
            self.key_failed = false;
            self.next_keepalive = None;
            self.send(WsMessage::ClientTypeDeclaration { client_type: RemoteClientType::RemoteGUI });
            for (event, detail) in std::mem::take(&mut self.reports) {
                self.send(WsMessage::ReportClientLifecycle { event: event.into(), detail, source: SOURCE.into() });
            }
            self.set_status(Status::Online);
            return;
        }
        self.multiuser |= multiuser_mode;
        if self.peer_offered {
            // The SSH Pipe's login refused: through a pipe there is no other.
            self.peer_offered = false;
            self.held = true;
            self.set_status(Status::Stopped(format!("The SSH Pipe's login was refused ({}).", error.unwrap_or_else(|| "no reason given".into()))));
            self.out.push(Effect::Disconnect);
            return;
        }
        if with_key {
            // A stale key: fall back to the password on the same connection.
            self.key_failed = true;
            self.authenticate();
            return;
        }
        self.creds.password = None;
        self.phase = Phase::NeedLogin;
        self.set_status(Status::NeedLogin { multiuser: self.multiuser, error: Some(error.unwrap_or_else(|| "Login refused".into())) });
    }

    fn adopt_key(&mut self, key: String) {
        // What Settings shows as the Auth Key (app.js serverAuthKey: KeyGenerated or
        // the settings, whichever came last).
        if let Some(s) = self.settings.as_mut() {
            self.settings_rev = self.settings_rev.wrapping_add(1);
            if !key.is_empty() && s.auth_key != key {
                s.auth_key = key.clone();
                self.changed();
            }
        }
        if !key.is_empty() && self.creds.auth_key.as_deref() != Some(key.as_str()) {
            self.creds.auth_key = Some(key.clone());
            self.key_failed = false;
            self.out.push(Effect::StoreAuthKey(key));
        }
    }

    /// `(world, contiguous frontier)` for every world with one: what `PongCheck` acks and
    /// `AuthRequest` resumes from (app.js `buildResumeAckList`).
    fn ack_list(&self) -> Vec<(usize, u64)> {
        self.worlds.iter().enumerate().filter(|(_, w)| w.seen.frontier() > 0).map(|(i, w)| (i, w.seen.frontier())).collect()
    }

    // ---- state ----

    fn new_line(&mut self, text: &str, ts: u64, seq: Option<u64>) -> Line {
        let id = self.next_line_id;
        self.next_line_id += 1;
        let text = super::decor::truncate(text).into_owned();
        Line {
            id,
            text,
            ts,
            seq,
            from_server: true,
            gagged: false,
            highlight: None,
            viewed: false,
            display_id: None,
            archive_sourced: false,
            from_archive: false,
            scrollback: false,
            archive: None,
            original: None,
        }
    }

    /// A line from `HistoryLines.archive`.
    fn line_from_archive(&mut self, a: &ArchiveLine) -> Line {
        let mut l = self.new_line(&a.text, (a.ts_ms.max(0) / 1000) as u64, None);
        l.gagged = a.gagged;
        l.original = a.original.as_deref().map(|o| super::decor::truncate(o).into_owned());
        l.viewed = true;
        l.from_archive = true;
        l.scrollback = true;
        l.archive = Some(ArchiveCursor { wseq: a.wseq, ts_ms: a.ts_ms });
        l
    }

    fn line_from_ts(&mut self, t: &TimestampedLine) -> Line {
        let mut l = self.new_line(&t.text, t.ts, Some(t.seq));
        l.from_server = t.from_server;
        l.gagged = t.gagged || crate::telnet::has_keep_alive_marker(&t.text);
        l.highlight = t.highlight_color.clone();
        l.original = t.original.as_deref().map(|o| super::decor::truncate(o).into_owned());
        l.viewed = t.viewed;
        l.display_id = t.display_id;
        l.archive_sourced = t.archive_sourced;
        l.from_archive = t.from_archive;
        l
    }

    fn world_from_msg(&mut self, m: &WorldStateMsg, with_lines: bool) -> World {
        let lines: Vec<Line> = if !with_lines {
            Vec::new()
        } else if !m.output_lines_ts.is_empty() {
            m.output_lines_ts.iter().map(|t| self.line_from_ts(t)).collect()
        } else {
            let now_secs = unix_now();
            m.output_lines.iter().map(|t| self.new_line(t, now_secs, None)).collect()
        };
        let mut w = World {
            name: m.name.clone(),
            connected: m.connected,
            was_connected: m.was_connected,
            is_activity: m.is_activity,
            showing_splash: m.showing_splash,
            prompt: m.prompt.clone(),
            pending_count: m.pending_count,
            unseen: m.unseen_lines,
            epoch: m.seq_epoch,
            total_visible: m.total_visible_lines.unwrap_or_default(),
            settings: Some(m.settings.clone()),
            gmcp_user_enabled: m.gmcp_user_enabled,
            echo_masked: m.echo_masked,
            stats: m.stats.clone(),
            map: crate::map::app::MirroredMap { state: m.map.clone(), ..Default::default() },
            shell: m.shell.as_ref().map(crate::shell::ShellScreen::from_state_msg),
            last_activity: [m.last_recv_secs, m.last_send_secs]
                .into_iter()
                .flatten()
                .min()
                .and_then(|ago| Instant::now().checked_sub(std::time::Duration::from_secs(ago))),
            last_recv: m.last_recv_secs.and_then(|s| Instant::now().checked_sub(std::time::Duration::from_secs(s))),
            connected_at: m.connected_secs.and_then(|s| Instant::now().checked_sub(std::time::Duration::from_secs(s))),
            secure: m.secure,
            lines,
            ..World::default()
        };
        rebuild_seen(&mut w, None);
        w
    }

    /// Up to six worlds other than the one shown, by their last line to or from the MUD,
    /// newest first, with how long ago (the console's Recent Worlds popup).
    pub fn recent_worlds(&self, now: Instant) -> Vec<(usize, std::time::Duration)> {
        let mut list: Vec<(usize, std::time::Duration)> = self
            .worlds
            .iter()
            .enumerate()
            .filter(|(i, w)| *i != self.current && !w.is_activity && !w.is_hidden())
            .filter_map(|(i, w)| w.last_activity.map(|at| (i, now.saturating_duration_since(at))))
            .collect();
        list.sort_by_key(|&(_, ago)| ago);
        list.truncate(6);
        list
    }

    fn on_initial_state(
        &mut self,
        worlds: Vec<WorldStateMsg>,
        settings: GlobalSettingsMsg,
        current_world_index: usize,
        your_display_id: u64,
        now: Instant,
    ) {
        self.display_id = your_display_id;
        // The world shown a moment ago (a reconnect), else the one remembered from last time.
        let shown = self.worlds.get(self.current).map(|w| (w.name.clone(), w.was_connected));
        // Looking at a world that hadn't connected either: a resync stays there.
        let keep_unconnected = shown.as_ref().is_some_and(|(_, connected)| !connected);
        let shown_name = shown.map(|(name, _)| name).or_else(|| self.preferred_world.clone());
        let mut prior: HashMap<String, World> =
            std::mem::take(&mut self.worlds).into_iter().filter(|w| !w.lines.is_empty()).map(|w| (w.name.clone(), w)).collect();
        // A cold start: the disk cache stands in for the buffers a reconnect would keep
        // (and is checked the same way).
        for (name, c) in std::mem::take(&mut self.cached) {
            if let std::collections::hash_map::Entry::Vacant(e) = prior.entry(name) {
                e.insert(self.world_from_cache(c));
            }
        }
        let mut out = Vec::with_capacity(worlds.len());
        for (index, m) in worlds.iter().enumerate() {
            let keep = prior.remove(&m.name).filter(|p| keep_buffer(p, m));
            let mut w = match keep {
                Some(p) => {
                    // The buffer this client already has stands; the server's copy of the
                    // history is ignored (the same as app.js's in-memory hydration).
                    let mut w = self.world_from_msg(m, false);
                    w.lines = dedup_by_seq(p.lines);
                    w.seen = p.seen;
                    rebuild_seen(&mut w, None);
                    // The newest lines the server just sent, which a buffer from a while
                    // ago (the disk cache above all) is short of: merged in, so the window
                    // opens on the current screen and the catch-up fills only the hole
                    // below them, out of view. Catching up from the buffer's end instead
                    // appended everything that had arrived since at the bottom, 500 lines
                    // a reply, and the window scrolled through all of it (user report
                    // 2026-10-26).
                    let newest: Vec<Line> = m
                        .output_lines_ts
                        .iter()
                        .map(|t| {
                            let mut l = self.line_from_ts(t);
                            l.scrollback = true;
                            l
                        })
                        .collect();
                    w.holes_only = !newest.is_empty();
                    merge_newest(&mut w, newest);
                    // ▶ on the kept lines is the server's to say: ours can be stale (see
                    // `WorldStateMsg::own_new_seqs`).
                    if let Some(own) = &m.own_new_seqs {
                        set_own_markers(&mut w.lines, own, self.display_id);
                    }
                    w.revision = p.revision + 1;
                    w.hydrated = true;
                    w.resumed = self.resume_sent.get(&m.name) == Some(&index);
                    w
                }
                None => self.world_from_msg(m, true),
            };
            w.oldest_seq = w.lines.iter().filter_map(|l| l.seq).min();
            w.gap_fill_pending = w.resumed;
            w.replay_deadline = w.resumed.then_some(now + REPLAY_WATCHDOG);
            if w.was_connected && !w.lines.is_empty() {
                w.showing_splash = false;
            }
            out.push(w);
        }
        self.worlds = out;
        let picked = shown_name
            .and_then(|n| self.worlds.iter().position(|w| w.name == n))
            .unwrap_or(current_world_index)
            .min(self.worlds.len().saturating_sub(1));
        self.current = start_world(&self.worlds, picked, current_world_index, keep_unconnected);
        self.settings = Some(settings);
        self.settings_rev = self.settings_rev.wrapping_add(1);
        if let Some(key) = self.settings.as_ref().map(|s| s.auth_key.clone()) {
            self.adopt_key(key);
        }
        // The resume record is used by exactly one InitialState (CLAUDE.md: a RequestState
        // answer is not a reconnect).
        self.resume_sent.clear();
        if !self.worlds.is_empty() {
            self.send_view_state();
            if !self.other_views.is_empty() && self.server_takes_other_views {
                self.send_other_views();
            }
            // Always, even with the pane closed: it tells the server this window has a
            // map pane, so a `/map` an action runs comes back here to show it.
            if self.server_map {
                self.send(WsMessage::MapWatch { views: self.map_views.clone() });
            }
            if self.visible {
                self.send(WsMessage::MarkWorldSeen { world_index: self.current, previous_world_index: None, other_views: None });
            } else {
                // app.js only says so when it changes; a window that starts minimised must
                // say so too, or text arriving meanwhile is born "viewed".
                self.send(WsMessage::ClientVisibility { visible: false });
            }
        }
        self.start_backfill(now);
        self.changed();
    }

    fn on_server_data(&mut self, d: Data) {
        if d.world_index >= self.worlds.len() {
            return;
        }
        let has_real = d.seq > 0 || d.end_seq.is_some();
        let mut gap_fill = false;
        if has_real {
            // Only a server from before `end_seq` makes this count the lines here.
            let approx_end = d.end_seq.unwrap_or_else(|| d.seq + split_lines(&d.data).len().saturating_sub(1) as u64);
            let w = &self.worlds[d.world_index];
            if !d.flush && w.seen.contains_range(d.seq, approx_end) {
                let max_seq = w.seen.max_seen();
                self.send(WsMessage::ReportDuplicate {
                    world_index: d.world_index,
                    line_seq: d.seq,
                    max_seq,
                    line_text: d.data.chars().take(200).collect(),
                    source: SOURCE.into(),
                });
                return;
            }
            gap_fill = approx_end < w.seen.max_seen();
        }
        if d.flush {
            let w = &mut self.worlds[d.world_index];
            w.showing_splash = false;
            w.lines.clear();
            w.seen.clear();
            w.partial.clear();
            w.history_done = false;
            w.history_inflight = None;
            w.touch();
            gap_fill = false;
            // A flush with no text (the Activity world emptied) is all there is.
            if d.data.is_empty() {
                return;
            }
        }
        let mut data = d.data;
        if d.from_server && !gap_fill && !self.worlds[d.world_index].is_activity && !self.worlds[d.world_index].is_hidden() {
            // Output from the MUD now, not a refill of history. (The Activity world's lines
            // are copies: their own worlds already counted them. A hidden shell world
            // raises no activity at all.)
            self.worlds[d.world_index].last_activity = Some(Instant::now());
            self.worlds[d.world_index].last_recv = Some(Instant::now());
            // A world under `/pause -w` asks for no Taskbar Alert (it still orders Recent
            // Worlds, a list).
            self.live_text |= !d.gagged && !data.is_empty() && !self.worlds[d.world_index].activity_paused();
        }
        if d.from_server {
            let held = std::mem::take(&mut self.worlds[d.world_index].partial);
            if !held.is_empty() {
                data = held + &data;
            }
        }
        let ends_complete = data.ends_with('\n') || data.ends_with('\r');
        let mut raw: Vec<String> = split_lines(&data).into_iter().map(str::to_string).collect();
        if ends_complete && raw.last().is_some_and(|l| l.is_empty()) {
            raw.pop();
        }
        if d.from_server && !ends_complete {
            if let Some(p) = raw.pop() {
                self.worlds[d.world_index].partial = p;
            }
        }
        let ts = if d.ts > 0 { d.ts } else { unix_now() };
        let mut fresh = Vec::new();
        for (k, text) in raw.iter().enumerate() {
            let seq = has_real.then_some(d.seq + k as u64);
            if seq.is_some_and(|s| self.worlds[d.world_index].seen.contains(s)) {
                continue;
            }
            let mut line = self.new_line(text, ts, seq);
            line.from_server = d.from_server;
            // The keepalive's reply is a gagged line, F2 or not, as on the console.
            line.gagged = d.gagged || crate::telnet::has_keep_alive_marker(text);
            line.highlight = d.highlight_colors.get(k).cloned().flatten();
            line.original = d.originals.get(k).cloned().flatten().map(|o| super::decor::truncate(&o).into_owned());
            line.viewed = d.is_viewed;
            line.archive_sourced = d.archive_sourced;
            fresh.push(line);
        }
        let w = &mut self.worlds[d.world_index];
        if gap_fill {
            if let Some(first) = fresh.first().and_then(|l| l.seq) {
                let count = fresh.len();
                insert_by_seq(w, fresh);
                self.send(WsMessage::ReportOutOfOrder { world_index: d.world_index, line_seq: first, recovered_count: count, source: SOURCE.into() });
            }
        } else {
            for line in fresh {
                // The order check only for numbered lines: `last_real_seq` walks back over
                // every unnumbered line, the whole buffer in the Activity world.
                if let (true, Some(s)) = (d.seq > 0, line.seq) {
                    if let Some(prev) = self.worlds[d.world_index].last_real_seq() {
                        if s <= prev {
                            self.send(WsMessage::ReportSeqMismatch {
                                world_index: d.world_index,
                                expected_seq_gt: prev,
                                actual_seq: s,
                                line_text: line.text.chars().take(80).collect(),
                                source: SOURCE.into(),
                            });
                        }
                    }
                }
                self.worlds[d.world_index].lines.push(line);
            }
        }
        let w = &mut self.worlds[d.world_index];
        if has_real {
            // The whole span, even lines filtered out above: they used up their seqs.
            let end = d.end_seq.unwrap_or_else(|| (d.seq + raw.len() as u64).saturating_sub(1));
            if d.end_seq.is_some() || !raw.is_empty() {
                w.seen.mark(d.seq, end);
            }
        }
        w.trim(MAX_LINES);
        w.touch();
        self.changed();
    }

    fn on_scrollback(
        &mut self,
        world_index: usize,
        lines: Vec<TimestampedLine>,
        complete: bool,
        clamped: bool,
        request_id: Option<u64>,
        now: Instant,
    ) {
        let Some(pending) = self.worlds.get(world_index).map(|w| w.gap_fill_pending) else { return };
        let registered = request_id.and_then(|id| self.requests.remove(&id));
        let kind = match (request_id, registered) {
            (Some(0), _) => {
                // The server's unprompted replay of a resumed world's gap.
                self.worlds[world_index].replay_deadline = None;
                RequestKind::GapFill
            }
            (_, Some((k, _, _))) => k,
            _ if pending => RequestKind::GapFill,
            _ => RequestKind::Backfill,
        };
        let new_lines: Vec<Line> = lines
            .iter()
            .map(|t| {
                let mut l = self.line_from_ts(t);
                l.scrollback = true;
                l
            })
            .collect();
        match kind {
            RequestKind::GapFill => {
                let w = &mut self.worlds[world_index];
                let mut appended = false;
                let mut visible = 0;
                for line in new_lines {
                    let Some(s) = line.seq else { continue };
                    if w.seen.contains(s) {
                        continue;
                    }
                    if !line.gagged {
                        visible += 1;
                    }
                    if s > w.seen.max_seen() || w.seen.is_empty() {
                        w.lines.push(line);
                    } else {
                        insert_by_seq(w, vec![line]);
                    }
                    w.seen.mark(s, s);
                    appended = true;
                }
                if appended {
                    w.trim(MAX_LINES);
                    w.touch();
                }
                // Newer lines the server's total counted: no longer owed as history.
                w.note_backfill_lines(visible, false);
                w.gap_no_progress = if appended || clamped { 0 } else { w.gap_no_progress + 1 };
                if w.gap_no_progress >= GAPFILL_MAX_NO_PROGRESS {
                    // The server can't produce this hole (flushed, or past its buffer):
                    // give it up, say so, and carry on from past it.
                    w.gap_no_progress = 0;
                    let closed = w.seen.oldest_hole().filter(|_| w.seen.close_oldest_hole());
                    if let Some((hole_start, hole_end)) = closed {
                        self.send(WsMessage::ReportGap { world_index, hole_start, hole_end, attempts: GAPFILL_MAX_NO_PROGRESS, source: SOURCE.into() });
                    } else {
                        w.gap_fill_pending = false;
                        self.changed();
                        return;
                    }
                }
                let w = &mut self.worlds[world_index];
                if complete || (w.holes_only && w.seen.oldest_hole().is_none()) {
                    w.gap_fill_pending = false;
                    w.holes_only = false;
                } else if !clamped {
                    // Stay armed while clamped: `PendingReleased` asks again.
                    self.request_gap_fill(world_index, None, now);
                }
            }
            RequestKind::InitialFill | RequestKind::Backfill => {
                self.backfill_inflight = false;
                let w = &mut self.worlds[world_index];
                let visible_before = w.lines.iter().filter(|l| !l.gagged).count();
                if kind == RequestKind::InitialFill {
                    let mut add = Vec::new();
                    for line in new_lines {
                        if let Some(s) = line.seq {
                            if !w.seen.contains(s) {
                                w.seen.mark(s, s);
                                add.push(line);
                            }
                        }
                    }
                    insert_by_seq(w, add);
                } else {
                    // Older lines: prepended, and deliberately not marked as delivered —
                    // marking them would pull the frontier back to them.
                    prepend_live(w, new_lines);
                }
                if let Some(min) = lines.iter().map(|l| l.seq).min() {
                    w.oldest_seq = Some(w.oldest_seq.map_or(min, |o| o.min(min)));
                }
                if complete {
                    w.backfill_exhausted = true;
                }
                // What this download fetched (the Scrollback badge's count).
                let added = w.lines.iter().filter(|l| !l.gagged).count().saturating_sub(visible_before);
                w.note_backfill_lines(added, true);
                w.touch();
                if self.backfill_phase == 2 && !self.backfill_queue.contains(&world_index) {
                    self.backfill_queue.push(world_index);
                }
                self.backfill_at = Some(now + Duration::from_millis(if self.backfill_phase == 1 { 0 } else { 30 }));
            }
        }
        self.changed();
    }

    /// The user scrolled up to the top of what this client holds of `world_index`: ask the
    /// server for what is older (its memory, then its archive), unless it said there is
    /// none, a request is out, the server can't take one, or the startup backfill is still
    /// fetching this world (its reply moves where the history begins). Never called but
    /// for a scroll the user made.
    pub fn request_history(&mut self, world_index: usize, now: Instant) -> Vec<Effect> {
        let pumping = self.requests.values().any(|&(k, w, _)| w == world_index && k != RequestKind::GapFill);
        if self.phase == Phase::Online && self.server_history_on_demand && !pumping {
            if let Some(w) = self.worlds.get_mut(world_index) {
                if w.history_more() && w.shell.is_none() {
                    let (pos, before_ts) = w.history_position();
                    let id = self.next_request_id;
                    self.next_request_id += 1;
                    w.history_inflight = Some((id, pos, now + HISTORY_WATCHDOG));
                    self.send(WsMessage::RequestHistory {
                        world_index,
                        count: HISTORY_CHUNK,
                        request_id: id,
                        before_seq: pos.0,
                        before_ts,
                        archive_before: pos.1,
                    });
                }
            }
        }
        self.take()
    }

    /// `HistoryLines`: older lines, put in front of the buffer when it still begins where
    /// the request said (a reply that doesn't fit - stale, or another window's that this
    /// one has already had - is dropped). Live lines go before the live lines held and the
    /// archive's before everything. Every window on this connection gets the reply, so the
    /// windows showing the world grow alike.
    fn on_history(&mut self, world_index: usize, request_id: u64, pos: HistoryPos, lines: Vec<TimestampedLine>, archive: Vec<ArchiveLine>, done: bool) {
        let Some(w) = self.worlds.get_mut(world_index) else { return };
        if w.history_inflight.is_some_and(|(id, _, _)| id == request_id) {
            w.history_inflight = None;
        }
        if w.history_position().0 != pos {
            return;
        }
        let live: Vec<Line> = lines
            .iter()
            .filter(|t| !t.from_archive && pos.0.is_none_or(|b| t.seq < b))
            .map(|t| {
                let mut l = self.line_from_ts(t);
                l.scrollback = true;
                l
            })
            .collect();
        let archive: Vec<Line> = archive.iter().map(|a| self.line_from_archive(a)).collect();
        let w = &mut self.worlds[world_index];
        w.history_done = done;
        if let Some(min) = live.iter().filter_map(|l| l.seq).min() {
            w.oldest_seq = Some(w.oldest_seq.map_or(min, |o| o.min(min)));
        }
        // Older live lines, like the startup backfill's: not marked as delivered, which
        // would pull the frontier back to them.
        prepend_live(w, live);
        w.lines.splice(0..0, archive);
        w.touch();
        self.changed();
    }

    /// Ask for everything after `from` (default: this client's frontier).
    fn request_gap_fill(&mut self, world_index: usize, from: Option<u64>, now: Instant) {
        if self.phase != Phase::Online {
            return;
        }
        let Some(w) = self.worlds.get_mut(world_index) else { return };
        if from.is_none() && w.seen.is_empty() {
            return;
        }
        let after = from.unwrap_or_else(|| w.seen.frontier());
        // A range the server names (a resync) is owed whole.
        if from.is_some() {
            w.holes_only = false;
        }
        w.gap_fill_pending = true;
        let id = self.next_request_id;
        self.next_request_id += 1;
        self.requests.insert(id, (RequestKind::GapFill, world_index, now + SCROLLBACK_WATCHDOG));
        self.send(WsMessage::RequestScrollback {
            world_index,
            count: GAPFILL_COUNT,
            before_seq: None,
            after_seq: Some(after),
            request_id: Some(id),
        });
    }

    fn watchdogs(&mut self, now: Instant) {
        let expired: Vec<(u64, RequestKind, usize)> =
            self.requests.iter().filter(|(_, r)| now >= r.2).map(|(&id, r)| (id, r.0, r.1)).collect();
        for (id, kind, world) in expired {
            self.requests.remove(&id);
            match kind {
                RequestKind::GapFill => {
                    if let Some(w) = self.worlds.get_mut(world) {
                        w.gap_fill_pending = false;
                    }
                }
                _ => {
                    self.backfill_inflight = false;
                    self.backfill_at = Some(now);
                }
            }
        }
        for w in &mut self.worlds {
            if w.history_inflight.is_some_and(|(_, _, until)| now >= until) {
                w.history_inflight = None;
            }
        }
        let replays: Vec<usize> =
            self.worlds.iter().enumerate().filter(|(_, w)| w.replay_deadline.is_some_and(|d| now >= d)).map(|(i, _)| i).collect();
        for i in replays {
            let w = &mut self.worlds[i];
            w.replay_deadline = None;
            if w.gap_fill_pending {
                w.gap_fill_pending = false;
                self.request_gap_fill(i, None, now);
            }
        }
    }

    /// After `InitialState`: gap-fill the buffers kept across a reconnect that the server
    /// isn't replaying, then fetch history worlds are short of (app.js `startBackfill`).
    fn start_backfill(&mut self, now: Instant) {
        let (phase1, _) = self.backfill_targets();
        for i in 0..self.worlds.len() {
            let w = &mut self.worlds[i];
            // What this client holds now is not downloaded (the Scrollback badge).
            w.bf_left = w.total_visible.saturating_sub(w.server_visible());
            w.bf_got = 0;
            if w.holes_only && w.seen.oldest_hole().is_none() {
                // Merged up to the newest line with nothing missing below: caught up.
                w.holes_only = false;
            } else if w.hydrated && !w.seen.is_empty() && !w.resumed {
                self.request_gap_fill(i, None, now);
            }
        }
        let mut queue: Vec<usize> = (0..self.worlds.len())
            .filter(|&i| {
                let w = &self.worlds[i];
                w.total_visible > w.lines.len() && w.lines.len() < phase1 && !w.gap_fill_pending
            })
            .collect();
        queue.sort_by_key(|&i| i != self.current);
        self.backfill_queue = queue;
        self.backfill_phase = 1;
        self.backfill_inflight = false;
        self.backfill_at = Some(now + BACKFILL_DELAY);
    }

    fn pump_backfill(&mut self, now: Instant) {
        if self.backfill_inflight || self.backfill_at.is_none_or(|t| now < t) {
            return;
        }
        let (phase1, total) = self.backfill_targets();
        let wanted = |w: &World, target: usize| w.backfill_may_fetch(target) && !w.gap_fill_pending;
        loop {
            if self.backfill_phase == 1 && self.backfill_queue.is_empty() {
                self.backfill_phase = 2;
                self.backfill_queue = (0..self.worlds.len()).filter(|&i| wanted(&self.worlds[i], total)).collect();
            }
            let Some(i) = (!self.backfill_queue.is_empty()).then(|| self.backfill_queue.remove(0)) else {
                self.backfill_at = None;
                self.backfill_phase = 0;
                return;
            };
            let target = if self.backfill_phase == 1 { phase1 } else { total };
            let Some(w) = self.worlds.get(i) else { continue };
            if !wanted(w, target) {
                continue;
            }
            let count = if self.backfill_phase == 1 { target - w.live_len() } else { 500.min(target - w.live_len()) };
            let kind = if w.oldest_seq.is_none() { RequestKind::InitialFill } else { RequestKind::Backfill };
            let before_seq = w.oldest_seq;
            let id = self.next_request_id;
            self.next_request_id += 1;
            self.requests.insert(id, (kind, i, now + SCROLLBACK_WATCHDOG));
            self.backfill_inflight = true;
            self.backfill_at = None;
            self.send(WsMessage::RequestScrollback { world_index: i, count, before_seq, after_seq: None, request_id: Some(id) });
            return;
        }
    }

    /// Guess this client's ▶ claim before the server confirms it, so the first paint
    /// already shows the markers (app.js `claimUnviewedLocally`).
    fn claim_locally(&mut self, index: usize, now: Instant) {
        let me = self.display_id;
        let Some(w) = self.worlds.get_mut(index) else { return };
        // A guess not yet answered stays: a second visit before the server has answered the
        // first finds nothing new, and must not forget what the first guessed, or that
        // answer can't take a wrong guess back. (Leaving the world doesn't either: the server
        // releases only what it owned, so a wrong guess gets no ReleasedNew.)
        let mut guessed: HashSet<u64> = w.claim.take().filter(|(_, at)| now.saturating_duration_since(*at) < CLAIM_TTL).map(|(g, _)| g).unwrap_or_default();
        for l in &mut w.lines {
            if l.viewed {
                continue;
            }
            l.viewed = true;
            // The server grants by seq, so only a line with one can be guessed: a guess on
            // one without could never be withdrawn.
            if let (true, false, Some(s)) = (l.from_server, l.from_archive, l.seq) {
                l.display_id = Some(me);
                guessed.insert(s);
            }
        }
        w.claim = (!guessed.is_empty()).then_some((guessed, now));
        w.touch();
    }

    fn on_claimed(&mut self, index: usize, seqs: Vec<u64>, now: Instant) {
        let me = self.display_id;
        let Some(w) = self.worlds.get_mut(index) else { return };
        let granted: HashSet<u64> = seqs.into_iter().collect();
        let guessed = w.claim.take().filter(|(_, at)| now.saturating_duration_since(*at) < CLAIM_TTL).map(|(g, _)| g).unwrap_or_default();
        let mut any = false;
        for l in &mut w.lines {
            let Some(s) = l.seq else { continue };
            if granted.contains(&s) {
                if l.display_id != Some(me) || !l.viewed {
                    l.display_id = Some(me);
                    l.viewed = true;
                    any = true;
                }
            } else if guessed.contains(&s) && l.display_id == Some(me) {
                l.display_id = None;
                any = true;
            }
        }
        if any {
            w.touch();
            self.changed();
        }
    }

    /// Lines of the current world, for drawing.
    pub fn current_world(&self) -> Option<&World> {
        self.worlds.get(self.current)
    }
}

/// `ServerData`'s fields.
struct Data {
    world_index: usize,
    data: String,
    is_viewed: bool,
    ts: u64,
    from_server: bool,
    seq: u64,
    end_seq: Option<u64>,
    flush: bool,
    gagged: bool,
    archive_sourced: bool,
    highlight_colors: Vec<Option<String>>,
    originals: Vec<Option<String>>,
}

/// Split on any line ending (`\r\n`, `\n`, `\r`), as `data.split(/\r\n|\n|\r/)`.
fn split_lines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                out.push(&s[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                start = i;
            }
            b'\n' => {
                out.push(&s[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push(&s[start..]);
    out
}

/// Save the server's global settings with whatever this client changed in `s` (the
/// font slider): every field echoed back as the server sent it, so nothing else moves.
/// The shared font fields too: this GUI's own fonts go as its profile.
/// The password goes back empty, which the server reads as "unchanged".
pub fn settings_update(s: &GlobalSettingsMsg) -> WsMessage {
    WsMessage::UpdateGlobalSettings {
        more_mode_enabled: s.more_mode_enabled,
        spell_check_enabled: s.spell_check_enabled,
        temp_convert_enabled: s.temp_convert_enabled,
        world_switch_mode: s.world_switch_mode.clone(),
        show_tags: s.show_tags,
        debug_enabled: s.debug_enabled,
        ansi_music_enabled: s.ansi_music_enabled,
        console_theme: s.console_theme.clone(),
        gui_theme: s.gui_theme.clone(),
        gui_transparency: s.gui_transparency,
        color_offset_percent: s.color_offset_percent,
        wrapspace: s.wrapspace,
        remote_initial_lines: s.remote_initial_lines,
        input_height: s.input_height,
        // 0 = a server from before the split sent none: leave them be.
        input_height_phone: (s.input_height_phone > 0).then_some(s.input_height_phone),
        input_height_tablet: (s.input_height_tablet > 0).then_some(s.input_height_tablet),
        input_height_desktop: (s.input_height_desktop > 0).then_some(s.input_height_desktop),
        font_name: s.font_name.clone(),
        font_size: s.font_size,
        web_font_size_phone: s.web_font_size_phone,
        web_font_size_tablet: s.web_font_size_tablet,
        web_font_size_desktop: s.web_font_size_desktop,
        web_font_weight: s.web_font_weight,
        web_font_line_height: s.web_font_line_height,
        web_font_letter_spacing: s.web_font_letter_spacing,
        web_font_word_spacing: s.web_font_word_spacing,
        ws_allow_list: s.ws_allow_list.clone(),
        web_secure: true,
        http_enabled: s.http_enabled,
        http_port: s.http_port,
        web_path: s.web_path.clone(),
        ws_cert_file: s.ws_cert_file.clone(),
        ws_key_file: s.ws_key_file.clone(),
        ws_password: String::new(),
        tls_proxy_enabled: s.tls_proxy_enabled,
        mouse_enabled: s.mouse_enabled,
        zwj_enabled: s.zwj_enabled,
        new_line_indicator: s.new_line_indicator,
        // Empty: a server from before the indicator had styles (it reads the bool).
        new_indicator: (!s.new_indicator.is_empty()).then(|| s.new_indicator.clone()),
        tts_mode: s.tts_mode.clone(),
        tts_speak_mode: s.tts_speak_mode.clone(),
        tts_voice: s.tts_voice.clone(),
        scrollback_enabled: s.scrollback_enabled,
        log_input_enabled: s.log_input_enabled,
        clear_input_on_send: Some(s.clear_input_on_send),
        taskbar_alert: Some(s.taskbar_alert),
        // The Android app's Partial Magnify: this GUI's save leaves it as it is.
        partial_magnify: None,
        partial_magnify_mode: None,
        auto_size_profile: s.auto_size_profile_update(crate::font_profile::native_key()),
        keyboard_always_visible: s.keyboard_always_visible,
        tabs: s.tabs.clone(),
        icon_bar: s.icon_bar.clone(),
        // Empty: a server from before Import Picture sent none.
        picture_host: (!s.picture_host.is_empty()).then(|| s.picture_host.clone()),
        separator_style: Some(s.separator_style.clone()),
        // This GUI's own Text Reveal on this OS, once it has one (the Settings window
        // puts it under the GUI's key).
        text_reveal_profile: s.text_reveal_profiles.get(crate::font_profile::native_key()).map(|value| {
            crate::websocket::TextRevealProfile { key: crate::font_profile::native_key().to_string(), value: value.clone() }
        }),
        // This GUI's own fonts on this OS, once it has them (src/font_profile.rs).
        font_profile: s.font_update_for(crate::font_profile::native_key()),
        // This GUI's own text-to-speech, once the server keeps them and it has one.
        tts_profile: s.tts_profile_update(crate::font_profile::native_key()),
        tabs_profile: s.tabs_profile_update(crate::font_profile::native_key()),
        screen_reader_profile: s.screen_reader_profile_update(crate::font_profile::native_key()),
        // As it was sent (`None`: a server that can't have one), or as Web Settings set it.
        ssh_pipe: s.ssh_pipe,
        announce_screen_reader: Some(s.announce_screen_reader),
        // None from a server before Status Panel: nothing to send back.
        status_panel: s.status_panel,
        // Show Clock, as it was sent or as Settings set it (None: a server before it).
        show_clock: s.show_clock.clone(),
        icon_bar_profile: s.icon_bar_profile_update(crate::font_profile::native_key()),
        update_newest: None,
        // This GUI's own Color Offset, once it has one; `color_offset_percent` above is
        // the shared one, sent back as it came (a server before the split: the edit).
        color_offset_profile: s.color_offset_profile_update(crate::font_profile::native_key()),
        // Settings' " [All]" marks: the Settings window's Save puts them in.
        apply_all: Vec::new(),
    }
}

/// Where this GUI puts `bar` now: its own place, else the one the shared setting gives it.
pub fn bar_place(s: &GlobalSettingsMsg, bar: crate::interface_settings::Bar) -> String {
    let key = crate::font_profile::native_key();
    match bar {
        crate::interface_settings::Bar::Tabs => s.tabs_for(key),
        crate::interface_settings::Bar::IconBar => s.icon_bar_for(key, true),
    }
}

/// Whether the server keeps each interface's own place for `bar` (else only the shared
/// setting's places are offered: `interface_settings::bar_places`).
pub fn bar_has_profiles(s: &GlobalSettingsMsg, bar: crate::interface_settings::Bar) -> bool {
    match bar {
        crate::interface_settings::Bar::Tabs => s.tabs_profiles.is_some(),
        crate::interface_settings::Bar::IconBar => s.icon_bar_profiles.is_some(),
    }
}

/// `bar` dragged to `place` (user request 2026-12-07): this GUI's own place set in `s`, as
/// the Settings window's Save sets it, and the message that saves it - `None` when the
/// place isn't one the server offers or is where the bar already is.
pub fn move_bar(s: &mut GlobalSettingsMsg, bar: crate::interface_settings::Bar, place: &str) -> Option<WsMessage> {
    if !crate::interface_settings::bar_drop_offered(bar, bar_has_profiles(s, bar), place) || bar_place(s, bar) == place {
        return None;
    }
    let key = crate::font_profile::native_key();
    match bar {
        crate::interface_settings::Bar::Tabs => s.set_tabs_for(key, place),
        crate::interface_settings::Bar::IconBar => s.set_icon_bar_for(key, place, true),
    }
    Some(settings_update(s))
}

/// `/update` with whatever flags, as the server echoes it back (src/selfupdate.rs).
fn is_update_command(command: &str) -> bool {
    command.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("/update"))
}

/// A line never drawn, F2 or not: the console's own rule, `encoding::is_ansi_only_line` -
/// nothing but escape codes (and spaces), unless one of them sets a background colour,
/// which makes it a blank row. The GUI had a rule of its own with no such exception, so a
/// MUD whose blank lines are colour codes ending in `ESC[40m` lost every one of them here
/// while the console and telnet showed them, and the server - which counts rows as the
/// console draws them - held one back for a More the GUI then released as nothing (user
/// report 2026-11-11). app.js `isFillerLine` is the same rule, pinned by a test.
/// The keepalive's reply is not one of these: it is a gagged line (`Line::gagged`, set on
/// arrival), shown under F2 as the console shows it - the GUI used to hide it for good
/// (user report 2026-11-01).
pub fn hidden_line(text: &str) -> bool {
    crate::encoding::is_ansi_only_line(text)
}

impl Line {
    /// Whether the line is left out of the output: gagged unless F2 shows it, or
    /// `hidden_line`. A gagged line with no text isn't shown under F2 either: what the user
    /// typed comes as one, the server keeping the text for `/recall` alone (the console's
    /// `OutputLine::is_hidden`).
    pub fn is_hidden(&self, show_tags: bool) -> bool {
        (self.gagged && (!show_tags || self.text.is_empty())) || hidden_line(self.shown(show_tags))
    }

    /// The text drawn for the line: the MUD's own under F2 when a `/substitute` rewrote
    /// it, else `text` (`OutputLine::shown_text`).
    pub fn shown(&self, show_tags: bool) -> &str {
        match &self.original {
            Some(original) if show_tags => original,
            _ => &self.text,
        }
    }
}

/// Insert lines (ascending by seq) after the last held line with a lower seq (app.js
/// `insertLinesBySeq`).
/// Add the lines of `newest` that `w` doesn't hold, in seq order, as delivered.
fn merge_newest(w: &mut World, newest: Vec<Line>) {
    let add: Vec<Line> = newest.into_iter().filter(|l| l.seq.is_some_and(|s| !w.seen.contains(s))).collect();
    for s in add.iter().filter_map(|l| l.seq) {
        w.seen.mark(s, s);
    }
    insert_by_seq(w, add);
}

fn insert_by_seq(w: &mut World, mut add: Vec<Line>) {
    add.sort_by_key(|l| l.seq);
    for line in add {
        let s = line.seq.unwrap_or(u64::MAX);
        let lead = archive_lead(&w.lines);
        let at = w.lines.iter().rposition(|l| l.seq.is_some_and(|x| x < s)).map_or(lead, |p| (p + 1).max(lead));
        w.lines.insert(at, line);
    }
}

/// How many lines at the front are archive lines read on demand (always the oldest).
fn archive_lead(lines: &[Line]) -> usize {
    lines.iter().take_while(|l| l.archive.is_some()).count()
}

/// Older live lines put in front of the live lines held - after the archive lines, which
/// are older still - dropping any already held.
fn prepend_live(w: &mut World, lines: Vec<Line>) {
    let held: HashSet<u64> = w.lines.iter().filter_map(|l| l.seq).collect();
    let older: Vec<Line> = lines.into_iter().filter(|l| l.seq.is_none_or(|s| !held.contains(&s))).collect();
    let at = archive_lead(&w.lines);
    w.lines.splice(at..at, older);
}

/// This client's ▶ markers on `lines` are exactly `own` (`InitialState.own_new_seqs`).
fn set_own_markers(lines: &mut [Line], own: &[u64], me: u64) {
    let own: HashSet<u64> = own.iter().copied().collect();
    for l in lines {
        if l.seq.is_some_and(|s| own.contains(&s)) && !l.from_archive {
            l.display_id = Some(me);
            l.viewed = true;
        } else if l.display_id == Some(me) {
            l.display_id = None;
        }
    }
}

fn dedup_by_seq(lines: Vec<Line>) -> Vec<Line> {
    let mut seen = HashSet::new();
    lines.into_iter().filter(|l| l.seq.is_none_or(|s| seen.insert(s))).collect()
}

/// Whether a buffer kept from before a reconnect still belongs to the world the server
/// now describes (app.js's InitialState checks: epoch, then the old `next_seq` heuristic,
/// then corruption).
fn keep_buffer(prior: &World, m: &WorldStateMsg) -> bool {
    if m.seq_epoch != 0 {
        if prior.epoch != m.seq_epoch {
            return false;
        }
    } else if prior.seen.max_seen() > 0 && prior.seen.max_seen() >= m.next_seq {
        return false;
    }
    !is_corrupted(&prior.lines)
}

fn is_corrupted(lines: &[Line]) -> bool {
    let (mut prev_seq, mut prev_ts): (Option<u64>, Option<u64>) = (None, None);
    for l in lines {
        if l.archive.is_some() {
            // Read from the archive on demand: older than everything, and seq-less.
            continue;
        }
        if l.ts > 0 {
            if prev_ts.is_some_and(|p| l.ts + CORRUPT_TS_REGRESSION < p) {
                return true;
            }
            prev_ts = Some(prev_ts.map_or(l.ts, |p| p.max(l.ts)));
        }
        let Some(s) = l.seq else { continue };
        if prev_seq.is_some_and(|p| s < p || (s == p && s != 0)) {
            return true;
        }
        prev_seq = Some(s);
    }
    false
}

/// The seen-record from a world's lines, plus whatever it already carried.
fn rebuild_seen(w: &mut World, carried: Option<&SeenRanges>) {
    if let Some(c) = carried {
        w.seen = c.clone();
    }
    for l in &w.lines {
        if let Some(s) = l.seq {
            w.seen.mark(s, s);
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The world an InitialState opens on: `picked`, unless it hasn't connected since the Clay it
/// talks to started (nothing to show, no name for the bar - it looked like a broken window,
/// user report 2026-11-01) and `keep_unconnected` is false; then the server's current world,
/// else the first one that has connected. app.js `startWorldIndex` is the same rule.
pub(crate) fn start_world(worlds: &[World], picked: usize, server_current: usize, keep_unconnected: bool) -> usize {
    let connected = |i: usize| worlds.get(i).is_some_and(|w| w.was_connected);
    if connected(picked) || keep_unconnected {
        picked
    } else if connected(server_current) {
        server_current
    } else {
        worlds.iter().position(|w| w.was_connected).unwrap_or(picked)
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
