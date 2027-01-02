//! `ClientCore` against scripted server messages: the web client's rules, one at a time.

use super::*;
use crate::selfupdate::UpdateWant;
use crate::login2::{Door, Fits, Login, Secret, Server};
use crate::websocket::{TimestampedLine, WorldStateMsg, WsMessage, hash_with_challenge};

const CHALLENGE: &str = "abc123";

/// A world as the real server describes it (`App::build_initial_state`), so these tests
/// can't drift from the wire format; then the parts a test cares about.
fn world_msg(index: usize, name: &str, seqs: std::ops::Range<u64>, epoch: u64) -> WorldStateMsg {
    let mut app = crate::App::new();
    app.worlds = vec![crate::World::new(name)];
    let WsMessage::InitialState { mut worlds, .. } = app.build_initial_state(0) else { panic!("InitialState") };
    let mut w = worlds.remove(0);
    w.index = index;
    w.output_lines_ts = seqs.clone().map(|s| tl(s, &format!("line {s}"))).collect();
    w.total_output_lines = w.output_lines_ts.len();
    w.total_visible_lines = Some(w.output_lines_ts.len());
    w.seq_epoch = epoch;
    w.next_seq = seqs.end;
    w
}

fn settings() -> crate::websocket::GlobalSettingsMsg {
    crate::App::new().build_global_settings_msg()
}

fn tl(seq: u64, text: &str) -> TimestampedLine {
    TimestampedLine {
        text: text.into(),
        ts: 1_000,
        gagged: false,
        from_server: true,
        seq,
        highlight_color: None,
        from_archive: false,
        archive_sourced: false,
        viewed: true,
        display_id: None,
        original: None,
    }
}

fn data(world: usize, seq: u64, text: &str) -> WsMessage {
    let lines = text.split_terminator('\n').count().max(1) as u64;
    WsMessage::ServerData {
        world_index: world,
        data: text.into(),
        is_viewed: true,
        ts: 1_000,
        from_server: true,
        seq,
        end_seq: Some(seq + lines - 1),
        flush: false,
        gagged: false,
        archive_sourced: false,
        highlight_colors: Vec::new(), originals: Vec::new(),
    }
}

struct H {
    core: ClientCore,
    now: Instant,
    effects: Vec<Effect>,
}

impl H {
    fn new(creds: Credentials) -> Self {
        let now = Instant::now();
        H { core: ClientCore::new(creds, "uid-1".into(), now), now, effects: Vec::new() }
    }

    fn password() -> Self {
        Self::new(Credentials { password: Some("pw".into()), ..Default::default() })
    }

    fn keep(&mut self, e: Vec<Effect>) -> &mut Self {
        self.effects.extend(e);
        self
    }

    fn input(&mut self, i: Input) -> &mut Self {
        let e = self.core.handle(i, self.now);
        self.keep(e)
    }

    fn msg(&mut self, m: WsMessage) -> &mut Self {
        self.input(Input::Message(Box::new(m)))
    }

    fn advance(&mut self, d: Duration) -> &mut Self {
        self.now += d;
        let e = self.core.tick(self.now);
        self.keep(e)
    }

    /// Everything sent since the last call.
    fn sent(&mut self) -> Vec<WsMessage> {
        std::mem::take(&mut self.effects)
            .into_iter()
            .filter_map(|e| if let Effect::Send(m) = e { Some(*m) } else { None })
            .collect()
    }

    fn drain(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    fn connect_and_login(&mut self) -> &mut Self {
        let e = self.core.start(self.now);
        self.keep(e);
        self.input(Input::Opened);
        self.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
        self.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None })
    }

    fn initial(&mut self, worlds: Vec<WorldStateMsg>) -> &mut Self {
        self.initial_from(worlds, "", false)
    }

    /// An InitialState from a server that calls itself `server_id` (empty: an older one).
    fn initial_from(&mut self, worlds: Vec<WorldStateMsg>, server_id: &str, web_front: bool) -> &mut Self {
        self.msg(WsMessage::InitialState {
            worlds,
            settings: settings(),
            current_world_index: 0,
            actions: Vec::new(),
            splash_lines: Vec::new(),
            server_version: String::new(),
            server_version_detail: String::new(),
            android_app_version: String::new(),
            your_display_id: 7,
            scrollback_push: false,
            other_views: true,
            expand_line: true,
            picture_upload: true,
            history_on_demand: true,
            grep_archive: false,
            grep_live: false,
            map: false,
            resume_session: true,
            shown_through: true,
            info_report: true,
            check_action: false,
            translate: false,
            link_key: 0,
            server_id: server_id.to_string(),
            input_sync: false,
            input_sent: Vec::new(),
            input_history: Vec::new(),
            shell_worlds: true,
            web_front,
            server_sound: true,
            change_password: true,
            emoji_json: String::new(),
            emoji_categories_json: String::new(),
            tf_status: Vec::new(),
        })
    }

    fn texts(&self, w: usize) -> Vec<String> {
        self.core.worlds[w].lines.iter().map(|l| l.text.clone()).collect()
    }

    fn seqs(&self, w: usize) -> Vec<u64> {
        self.core.worlds[w].lines.iter().filter_map(|l| l.seq).collect()
    }
}

fn auth_request(sent: &[WsMessage]) -> &WsMessage {
    sent.iter().find(|m| matches!(m, WsMessage::AuthRequest { .. })).expect("an AuthRequest")
}

// ---- logging in ----

#[test]
fn logs_in_with_the_password_answering_the_challenge() {
    let mut h = H::password();
    let e = h.core.start(h.now);
    assert!(e.iter().any(|e| matches!(e, Effect::Connect)));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    let sent = h.sent();
    let WsMessage::AuthRequest { password_hash, auth_key, challenge_response, client_uid, client_version, interface_key, .. } = auth_request(&sent) else {
        unreachable!()
    };
    assert_eq!(interface_key, crate::font_profile::native_key(), "the GUI names its interface (its text-to-speech is kept under it)");
    assert_eq!(password_hash, &hash_with_challenge(&hash_password("pw"), CHALLENGE));
    assert!(auth_key.is_none());
    assert!(challenge_response);
    assert_eq!(client_uid, "uid-1");
    assert_eq!(client_version, crate::VERSION);
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    assert!(matches!(h.sent().as_slice(), [WsMessage::ClientTypeDeclaration { client_type: RemoteClientType::RemoteGUI }]));
    assert_eq!(h.core.status(), &Status::Online);
}

#[test]
fn a_stored_key_goes_first_and_a_refused_key_falls_back_to_the_password() {
    let mut h = H::new(Credentials { password: Some("pw".into()), auth_key: Some("k3y".into()), ..Default::default() });
    h.core.start(h.now);
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    let sent = h.sent();
    let WsMessage::AuthRequest { password_hash, auth_key, .. } = auth_request(&sent) else { unreachable!() };
    assert!(password_hash.is_empty());
    assert_eq!(auth_key.as_deref(), Some(hash_with_challenge("k3y", CHALLENGE).as_str()), "the raw key never goes on the wire");
    h.msg(WsMessage::AuthResponse { success: false, error: Some("Invalid key".into()), username: None, multiuser_mode: false, login2_proof: None });
    let sent = h.sent();
    let WsMessage::AuthRequest { password_hash, auth_key, .. } = auth_request(&sent) else { unreachable!() };
    assert_eq!(password_hash, &hash_with_challenge(&hash_password("pw"), CHALLENGE));
    assert!(auth_key.is_none());
}

#[test]
fn without_credentials_it_asks_and_then_logs_in_on_the_same_connection() {
    let mut h = H::new(Credentials::default());
    h.core.start(h.now);
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    assert!(h.sent().is_empty());
    assert!(matches!(h.core.status(), Status::NeedLogin { multiuser: false, error: None }));
    let e = h.core.login(Credentials { password: Some("pw".into()), ..Default::default() }, h.now);
    h.keep(e);
    assert!(matches!(auth_request(&h.sent()), WsMessage::AuthRequest { .. }));
}

#[test]
fn a_refused_password_asks_again_and_the_login_screen_is_not_reconnected_under_the_user() {
    let mut h = H::password();
    h.core.start(h.now);
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: false, error: Some("Invalid password".into()), username: None, multiuser_mode: false, login2_proof: None });
    assert!(matches!(h.core.status(), Status::NeedLogin { error: Some(_), .. }));
    // The server closes the unauthenticated socket; nothing reconnects by itself.
    h.input(Input::Closed("timeout".into()));
    h.drain();
    h.advance(Duration::from_secs(60));
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::Connect)));
    // The user logs in: a fresh connection.
    let e = h.core.login(Credentials { password: Some("pw2".into()), ..Default::default() }, h.now);
    assert!(e.iter().any(|e| matches!(e, Effect::Connect)));
}

/// Through a Clay's pipe (src/sshpipe.rs: over SSH, or the one running here) the login is
/// the request alone - no password even when one is kept, no key - and it is honoured only
/// on a channel opened as the pipe: the same hello over the Clay port gets the password,
/// as always. Through a pipe it is the only login: a hello without it, or a refusal, stops.
#[test]
fn through_the_ssh_pipe_it_logs_in_with_no_credential() {
    let mut h = H::new(Credentials { password: Some("pw".into()), auth_key: Some("k3y".into()), ..Default::default() });
    h.core.start(h.now);
    h.input(Input::OpenedOnPipe);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: true, login2: None });
    let sent = h.sent();
    let WsMessage::AuthRequest { password_hash, auth_key, .. } = auth_request(&sent) else { unreachable!() };
    assert!(password_hash.is_empty() && auth_key.is_none());
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    assert_eq!(h.core.status(), &Status::Online);

    // A peer_login hello on a channel that isn't the pipe is not believed.
    let mut h = H::password();
    h.core.start(h.now);
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: true, login2: None });
    let sent = h.sent();
    let WsMessage::AuthRequest { password_hash, .. } = auth_request(&sent) else { unreachable!() };
    assert_eq!(password_hash, &hash_with_challenge(&hash_password("pw"), CHALLENGE));

    // Refused: no password tried after it - the window stops and says so.
    let mut h = H::password();
    h.core.start(h.now);
    h.input(Input::OpenedOnPipe);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: true, login2: None });
    h.sent();
    h.msg(WsMessage::AuthResponse { success: false, error: Some("no".into()), username: None, multiuser_mode: false, login2_proof: None });
    assert!(h.sent().iter().all(|m| !matches!(m, WsMessage::AuthRequest { .. })), "no password through the pipe");
    assert!(matches!(h.core.status(), Status::Stopped(why) if why.contains("refused")), "{:?}", h.core.status());

    // A Clay at the pipe's end that doesn't offer the login: stopped, nothing sent.
    let mut h = H::password();
    h.core.start(h.now);
    h.input(Input::OpenedOnPipe);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    assert!(h.sent().iter().all(|m| !matches!(m, WsMessage::AuthRequest { .. })));
    assert!(matches!(h.core.status(), Status::Stopped(_)), "{:?}", h.core.status());
}

#[test]
fn no_challenge_means_no_credentials_on_the_wire() {
    let mut h = H::password();
    h.core.start(h.now);
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: String::new(), peer_login: false, login2: None });
    let effects = h.drain();
    assert!(!effects.iter().any(|e| matches!(e, Effect::Send(m) if matches!(**m, WsMessage::AuthRequest { .. }))));
    assert!(effects.iter().any(|e| matches!(e, Effect::Disconnect)));
    assert!(matches!(h.core.status(), Status::Stopped(_)));
}

#[test]
fn the_servers_key_is_kept_for_next_time() {
    let mut h = H::password();
    h.connect_and_login();
    let mut s = settings();
    s.auth_key = "abcdef".into();
    h.msg(WsMessage::GlobalSettingsUpdated { settings: s, input_height: 1 });
    assert!(h.drain().iter().any(|e| matches!(e, Effect::StoreAuthKey(k) if k == "abcdef")));
}

// ---- output ----

#[test]
fn initial_state_lines_and_their_seqs_are_held_and_the_world_marked_seen() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    assert_eq!(h.seqs(0), vec![0, 1, 2, 3, 4]);
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(0, 4)]);
    assert_eq!(h.core.display_id, 7);
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::MarkWorldSeen { world_index: 0, previous_world_index: None, .. })));
}

#[test]
fn a_repeated_batch_is_dropped_and_reported() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.msg(data(0, 5, "five\nsix\n"));
    h.msg(data(0, 5, "five\nsix\n"));
    assert_eq!(h.seqs(0), vec![0, 1, 2, 3, 4, 5, 6]);
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::ReportDuplicate { line_seq: 5, .. })));
}

#[test]
fn every_line_is_kept_and_the_unshown_ones_are_marked_for_display() {
    // An escape-only line is never shown, and the keepalive's reply is gagged (shown under
    // F2 only), but both are kept (so the buffer matches the server's) and their seqs are
    // recorded like any other.
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    h.msg(data(0, 1, "a\n\x1b[0m\n###_idler_message_x_###\n\nb\n"));
    assert_eq!(h.texts(0), vec!["line 0", "a", "\x1b[0m", "###_idler_message_x_###", "", "b"]);
    let shown: Vec<String> = h.core.worlds[0].lines.iter().filter(|l| !l.gagged && !hidden_line(&l.text)).map(|l| l.text.clone()).collect();
    assert_eq!(shown, vec!["line 0", "a", "", "b"], "blank lines show");
    let gagged: Vec<String> = h.core.worlds[0].lines.iter().filter(|l| l.gagged).map(|l| l.text.clone()).collect();
    assert_eq!(gagged, vec!["###_idler_message_x_###"], "the reply is gagged, not hidden for good");
    assert!(!hidden_line("###_idler_message_x_###"), "F2 shows it");
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(0, 5)]);
}

#[test]
fn the_keepalives_gagged_reply_is_kept_from_a_connect_and_live() {
    // The server sends the reply gagged, in InitialState and as it arrives; the GUI keeps
    // both as gagged lines, so only F2 decides whether they show (user report 2026-11-01:
    // the GUI never showed them).
    let mut h = H::password();
    let mut w = world_msg(0, "A", 0..3, 9);
    w.output_lines_ts[1].text = "No help on '###_idler_message_4_###'.".into();
    w.output_lines_ts[1].gagged = true;
    h.connect_and_login().initial(vec![w]);
    let mut live = data(0, 3, "Huh? '###_idler_message_5_###'\n");
    if let WsMessage::ServerData { gagged, .. } = &mut live {
        *gagged = true;
    }
    h.msg(live);
    h.msg(data(0, 4, "after\n"));
    let lines = &h.core.worlds[0].lines;
    let flags: Vec<(u64, bool)> = lines.iter().map(|l| (l.seq.unwrap(), l.gagged)).collect();
    assert_eq!(flags, vec![(0, false), (1, true), (2, false), (3, true), (4, false)]);
    assert!(lines.iter().all(|l| !hidden_line(&l.text)), "nothing is hidden for good");
}

#[test]
fn what_the_user_typed_is_hidden_under_f2_too() {
    // The server sends a typed line as an empty gagged line (OutputLine::wire_text): kept
    // for its seq, never drawn, F2 or not (user ruling 2026-11-06). A gagged line with text
    // still shows under F2.
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    for d in ["\n", "spam\n"] {
        let mut m = data(0, if d == "\n" { 1 } else { 2 }, d);
        if let WsMessage::ServerData { gagged, .. } = &mut m {
            *gagged = true;
        }
        h.msg(m);
    }
    let lines = &h.core.worlds[0].lines;
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(0, 2)], "its seq is kept");
    let under_f2: Vec<&str> = lines.iter().filter(|l| !l.is_hidden(true)).map(|l| l.text.as_str()).collect();
    assert_eq!(under_f2, vec!["line 0", "spam"]);
    let without: Vec<&str> = lines.iter().filter(|l| !l.is_hidden(false)).map(|l| l.text.as_str()).collect();
    assert_eq!(without, vec!["line 0"]);
}

#[test]
fn a_rewritten_lines_original_is_kept_and_drawn_under_f2() {
    // `ServerData.originals` is parallel to its lines, as `highlight_colors` is; a line a
    // /substitute rewrote shows its original under F2 (`Line::shown`), the rest themselves.
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let mut m = data(0, 1, "plain\nZtheman says 'hi'\n");
    if let WsMessage::ServerData { originals, .. } = &mut m {
        *originals = vec![None, Some("AlwaysGreat Ztheman says 'hi'".into())];
    }
    h.msg(m);
    let lines = &h.core.worlds[0].lines;
    let shown = |f2: bool| lines.iter().map(|l| l.shown(f2).to_string()).collect::<Vec<_>>();
    assert_eq!(shown(false), vec!["line 0", "plain", "Ztheman says 'hi'"]);
    assert_eq!(shown(true), vec!["line 0", "plain", "AlwaysGreat Ztheman says 'hi'"]);
    // And from a line list (InitialState, scrollback), and through the disk cache.
    let mut w = world_msg(1, "B", 0..1, 9);
    w.output_lines_ts[0].original = Some("The Doctor says 'x'".into());
    let line = h.core.line_from_ts(&w.output_lines_ts[0]);
    assert_eq!(line.shown(true), "The Doctor says 'x'");
    assert_eq!(line.shown(false), "line 0");
}

/// A sent line takes the world's prompt only when it answers it (user report 2026-11-13:
/// after `/url` the prompt was gone, Ctrl+L or not - the server sends no new prompt for a
/// command that stays there). Text for the MUD still clears it, and a chat world's prompt,
/// its send target, stays whatever is typed.
#[test]
fn a_command_keeps_the_prompt_and_text_for_the_world_answers_it() {
    let mut h = H::password();
    let mut chat = world_msg(1, "B", 0..1, 9);
    chat.settings.world_type = "discord".into();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9), chat]);
    h.msg(WsMessage::PromptUpdate { world_index: 0, prompt: "HP 100> ".into() });
    h.msg(WsMessage::PromptUpdate { world_index: 1, prompt: "[#general] ".into() });
    for line in ["/url https://example.com/a/long/path", "//echo hi", "/set x=1"] {
        h.core.command_sent(line);
        assert_eq!(h.core.worlds[0].prompt, "HP 100> ", "{line:?} kept the prompt");
    }
    h.core.command_sent("look");
    assert_eq!(h.core.worlds[0].prompt, "", "text for the MUD answers it");
    h.core.current = 1;
    h.core.command_sent("hello");
    assert_eq!(h.core.worlds[1].prompt, "[#general] ", "a chat world's send target stays");
}

#[test]
fn a_partial_line_waits_for_the_rest() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let mut m = data(0, 1, "whole\nhal");
    if let WsMessage::ServerData { end_seq, .. } = &mut m {
        *end_seq = None;
    }
    h.msg(m);
    assert_eq!(h.texts(0), vec!["line 0", "whole"]);
    h.msg(data(0, 2, "f done\n"));
    assert_eq!(h.texts(0), vec!["line 0", "whole", "half done"]);
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(0, 2)]);
}

#[test]
fn a_late_batch_fills_its_gap_in_order() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..3, 9)]);
    h.msg(data(0, 5, "five\n"));
    h.msg(data(0, 3, "three\nfour\n"));
    assert_eq!(h.seqs(0), vec![0, 1, 2, 3, 4, 5]);
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::ReportOutOfOrder { line_seq: 3, recovered_count: 2, .. })));
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(0, 5)]);
}

#[test]
fn a_flush_starts_the_world_over() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..3, 9)]);
    let mut m = data(0, 3, "after\n");
    if let WsMessage::ServerData { flush, .. } = &mut m {
        *flush = true;
    }
    h.msg(m);
    assert_eq!(h.texts(0), vec!["after"]);
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(3, 3)]);
}

/// The Activity world's emptying is a flush with no text: nothing else arrives with it.
#[test]
fn an_empty_flush_empties_the_activity_world_and_adds_nothing() {
    let mut h = H::password();
    let mut act = world_msg(1, "Activity", 0..3, 9);
    act.is_activity = true;
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..3, 9), act]);
    assert!(h.core.worlds[1].is_activity && !h.core.worlds[0].is_activity);
    h.msg(WsMessage::ServerData {
        world_index: 1,
        data: String::new(),
        is_viewed: true,
        ts: 0,
        from_server: true,
        seq: 0,
        end_seq: None,
        flush: true,
        gagged: false,
        archive_sourced: false,
        highlight_colors: Vec::new(), originals: Vec::new(),
    });
    assert!(h.texts(1).is_empty(), "{:?}", h.texts(1));
    // Its lines are copies: no Recent Worlds entry, no Taskbar Alert from them.
    h.core.worlds[1].last_activity = None;
    h.msg(data(1, 3, "A copied\n"));
    assert_eq!(h.texts(1), vec!["A copied"]);
    assert!(h.core.worlds[1].last_activity.is_none());
    assert!(!h.core.take_live_text());
    // A world that comes on screen here takes its lines out of the Activity world.
    h.msg(data(1, 4, "B other\n"));
    assert!(!h.core.drop_activity_from(&["C".to_string()]));
    assert!(h.core.drop_activity_from(&["a".to_string()]));
    assert_eq!(h.texts(1), vec!["B other"]);
    // `act` names it; a real world of that name would win.
    let names = h.core.worlds.iter().map(|w| (w.name.as_str(), w.is_activity));
    assert_eq!(crate::util::find_world_typed(names, "act"), Some(1));
}

// ---- keeping in step ----

#[test]
fn keepalive_acks_each_worlds_contiguous_frontier() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9), world_msg(1, "B", 0..0, 9)]);
    h.msg(data(0, 7, "seven\n")); // a hole at 5..6
    h.sent();
    h.advance(Duration::from_secs(1));
    let sent = h.sent();
    assert!(sent.iter().any(|m| matches!(m, WsMessage::Ping)));
    let acked = sent.iter().find_map(|m| if let WsMessage::PongCheck { acked, .. } = m { Some(acked.clone()) } else { None });
    assert_eq!(acked, Some(vec![(0, 4)]), "world B holds nothing and isn't listed");
    h.msg(WsMessage::PingCheck { nonce: 42 });
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::PongCheck { nonce: 42, .. })));
}

#[test]
fn a_resync_request_asks_for_everything_after_the_given_seq() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.sent();
    h.msg(WsMessage::ResyncRequired { world_index: 0, from_seq: 3 });
    let sent = h.sent();
    let Some(WsMessage::RequestScrollback { after_seq, before_seq, request_id, .. }) =
        sent.iter().find(|m| matches!(m, WsMessage::RequestScrollback { .. }))
    else {
        panic!("a gap-fill request: {sent:?}")
    };
    assert_eq!((*after_seq, *before_seq), (Some(3), None));
    assert!(request_id.is_some_and(|id| id > 0), "request id 0 is the server's own replay");
}

#[test]
fn a_hole_the_server_cant_fill_is_given_up_reported_and_passed() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.msg(data(0, 10, "ten\n")); // hole 5..9
    h.msg(WsMessage::ResyncRequired { world_index: 0, from_seq: 4 });
    let id = |sent: &[WsMessage]| {
        sent.iter().rev().find_map(|m| if let WsMessage::RequestScrollback { request_id, .. } = m { *request_id } else { None }).unwrap()
    };
    let first = id(&h.sent());
    let empty = |id| WsMessage::ScrollbackLines { world_index: 0, lines: Vec::new(), backfill_complete: false, clamped_by_pending: false, request_id: Some(id) };
    h.msg(empty(first));
    let second = id(&h.sent());
    h.msg(empty(second));
    let sent = h.sent();
    assert!(sent.iter().any(|m| matches!(m, WsMessage::ReportGap { hole_start: 5, hole_end: 9, attempts: 2, .. })), "{sent:?}");
    assert_eq!(h.core.worlds[0].seen.frontier(), 10);
    // And it carries on from past the hole.
    assert!(sent.iter().any(|m| matches!(m, WsMessage::RequestScrollback { after_seq: Some(10), .. })));
}

#[test]
fn a_reconnect_resumes_from_the_frontier_and_keeps_the_buffer() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.msg(data(0, 5, "five\n"));
    h.input(Input::Closed("network".into()));
    assert!(matches!(h.core.status(), Status::Reconnecting { .. }));
    h.drain();
    // Not before the backoff, then a fresh connection.
    h.advance(Duration::from_millis(500));
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::Connect)));
    h.advance(Duration::from_secs(2));
    assert!(h.drain().iter().any(|e| matches!(e, Effect::Connect)));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: "c2".into(), peer_login: false, login2: None });
    let sent = h.sent();
    let WsMessage::AuthRequest { resume, resume_epochs, .. } = auth_request(&sent) else { unreachable!() };
    assert_eq!(resume, &vec![(0, 5)]);
    assert_eq!(resume_epochs, &vec![(0, 9)]);
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    // The server skips the history the client still holds; whatever it sends is ignored.
    h.initial(vec![world_msg(0, "A", 3..6, 9)]);
    assert_eq!(h.texts(0), vec!["line 0", "line 1", "line 2", "line 3", "line 4", "five"]);
    // Resumed: it waits for the server's unprompted replay rather than asking.
    assert!(!h.sent().iter().any(|m| matches!(m, WsMessage::RequestScrollback { .. })));
    h.msg(WsMessage::ScrollbackLines { world_index: 0, lines: vec![tl(6, "six")], backfill_complete: true, clamped_by_pending: false, request_id: Some(0) });
    assert_eq!(h.seqs(0), vec![0, 1, 2, 3, 4, 5, 6]);
}

#[test]
fn a_resumed_world_whose_replay_never_comes_asks_for_it() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.input(Input::Closed("network".into()));
    h.advance(Duration::from_secs(3));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: "c2".into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    h.initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.sent();
    h.advance(Duration::from_secs(16));
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::RequestScrollback { after_seq: Some(4), .. })));
}

#[test]
fn a_new_epoch_throws_the_old_buffer_away() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.input(Input::Closed("server restarted".into()));
    h.advance(Duration::from_secs(3));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: "c2".into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    h.initial(vec![world_msg(0, "A", 0..2, 10)]);
    assert_eq!(h.texts(0), vec!["line 0", "line 1"]);
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(0, 1)]);
}

#[test]
fn a_state_refresh_is_not_a_reconnect() {
    // RequestState's answer carries no resume replay: a kept buffer takes the newest lines
    // it sent and gap-fills the hole below them itself.
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.sent();
    h.initial(vec![world_msg(0, "A", 6..8, 9)]);
    assert_eq!(h.seqs(0), vec![0, 1, 2, 3, 4, 6, 7]);
    h.advance(Duration::from_millis(10));
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::RequestScrollback { after_seq: Some(4), .. })));
}

#[test]
fn a_silent_connection_is_closed_and_reopened() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    h.drain();
    h.advance(Duration::from_secs(5));
    for _ in 0..16 {
        h.advance(Duration::from_secs(5));
    }
    assert!(h.drain().iter().any(|e| matches!(e, Effect::Disconnect)));
}

#[test]
fn after_a_server_reload_it_reconnects_quickly() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    h.msg(WsMessage::ServerReloading);
    h.input(Input::Closed("reload".into()));
    h.drain();
    h.advance(Duration::from_secs(2));
    assert!(h.drain().iter().any(|e| matches!(e, Effect::Connect)));
    h.input(Input::Closed("still reloading".into()));
    h.drain();
    h.advance(Duration::from_secs(1));
    assert!(h.drain().iter().any(|e| matches!(e, Effect::Connect)), "1 s after the first retry");
}

/// `/update` (src/selfupdate.rs): the server's half first, this GUI's own only after.
#[test]
fn update_asks_the_server_and_goes_on_with_its_own_half_when_the_server_answers() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    h.drain();
    let e = h.core.start_update(UpdateWant::default(), h.now);
    h.keep(e);
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::SendCommand { command, .. } if command == "/update")));
    assert!(h.core.update_in_progress());
    // Nothing of our own until the server has answered.
    h.advance(Duration::from_secs(5));
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { .. })));
    h.msg(WsMessage::UpdateOutcome { ok: false, reloading: false, version: String::new() });
    assert!(h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { want } if *want == UpdateWant::default())));
    assert!(!h.core.update_in_progress());
}

#[test]
fn update_waits_for_the_reconnect_when_the_server_reloads() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let e = h.core.start_update(UpdateWant { force: true, newest: false }, h.now);
    h.keep(e);
    h.drain();
    h.msg(WsMessage::UpdateOutcome { ok: true, reloading: true, version: "9.9.9".into() });
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { .. })), "not while the server reloads");
    h.msg(WsMessage::ServerReloading);
    h.input(Input::Closed("reload".into()));
    h.drain();
    h.advance(Duration::from_secs(2));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    h.drain();
    h.initial(vec![world_msg(0, "A", 0..1, 9)]);
    assert!(h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { want } if *want == UpdateWant { force: true, newest: false })), "once connected again");
}

#[test]
fn update_treats_an_old_servers_bounce_as_no_server_update() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let e = h.core.start_update(UpdateWant::default(), h.now);
    h.keep(e);
    h.drain();
    // An older server answers /update by sending it back as ExecuteLocalCommand.
    h.msg(WsMessage::ExecuteLocalCommand { command: "/update".into() });
    let effects = h.drain();
    assert!(effects.iter().any(|e| matches!(e, Effect::SelfUpdate { want } if *want == UpdateWant::default())));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Event(m) if matches!(**m, WsMessage::ExecuteLocalCommand { .. }))),
        "the bounce is consumed, never handed to the window (which would send it back: the old ping-pong)");
    assert!(h.texts(0).iter().any(|t| t.contains("too old")));
    assert!(h.sent().is_empty(), "and nothing goes back to the server");
}

#[test]
fn update_gives_up_waiting_for_the_server_after_the_timeout() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let e = h.core.start_update(UpdateWant::default(), h.now);
    h.keep(e);
    h.drain();
    h.advance(crate::selfupdate::SERVER_ANSWER_TIMEOUT - Duration::from_secs(1));
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { .. })));
    h.advance(Duration::from_secs(2));
    assert!(h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { want } if *want == UpdateWant::default())));
    assert!(h.texts(0).iter().any(|t| t.contains("no answer")));
}

#[test]
fn a_second_update_while_one_runs_is_refused() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let e = h.core.start_update(UpdateWant::default(), h.now);
    h.keep(e);
    h.drain();
    let e = h.core.start_update(UpdateWant::default(), h.now);
    h.keep(e);
    assert!(h.sent().is_empty());
    assert!(h.texts(0).iter().any(|t| t.contains("already in progress")));
}

/// `/update --newest` (user ruling 2026-11-23): the flag goes to the server and stays with
/// this GUI's own half, so both programs take the same release.
#[test]
fn update_newest_reaches_the_server_and_this_guis_own_half() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    h.drain();
    let e = h.core.start_update(UpdateWant { force: true, newest: true }, h.now);
    h.keep(e);
    // `-f` first: a server before `--newest` reads only the first argument.
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::SendCommand { command, .. } if command == "/update -f --newest")));
    h.msg(WsMessage::UpdateOutcome { ok: false, reloading: false, version: String::new() });
    assert!(h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { want } if *want == UpdateWant { force: true, newest: true })));
}

/// No setting makes a plain `/update` a `--newest` one (the "/update to newest" setting went
/// 2026-12-03): an older server that still sends one is not followed.
#[test]
fn a_plain_update_stays_on_the_stable_release() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let mut s = settings();
    s.update_newest = Some(true);
    h.msg(WsMessage::GlobalSettingsUpdated { settings: s, input_height: 1 });
    h.drain();
    let e = h.core.start_update(UpdateWant::default(), h.now);
    h.keep(e);
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::SendCommand { command, .. } if command == "/update")));
    h.msg(WsMessage::UpdateOutcome { ok: false, reloading: false, version: String::new() });
    assert!(h.drain().iter().any(|e| matches!(e, Effect::SelfUpdate { want } if *want == UpdateWant::default())));
}

/// The Settings window's Save sends what it was given back as it came for the settings the
/// server ignores now (the TLS proxy is always used, ANSI Music is each world's), and no
/// " [All]" unless the window put some in.
#[test]
fn the_settings_save_echoes_the_retired_switches() {
    let mut s = settings();
    s.tls_proxy_enabled = false;
    s.ansi_music_enabled = false;
    match crate::native_gui::core::client::settings_update(&s) {
        WsMessage::UpdateGlobalSettings { tls_proxy_enabled, ansi_music_enabled, update_newest, apply_all, .. } => {
            assert!(!tls_proxy_enabled && !ansi_music_enabled);
            assert_eq!(update_newest, None);
            assert!(apply_all.is_empty());
        }
        _ => unreachable!(),
    }
}

#[test]
fn backoff_grows_and_never_stops() {
    let mut h = H::password();
    h.core.start(h.now);
    let mut waits = Vec::new();
    for _ in 0..8 {
        h.input(Input::Closed("refused".into()));
        let Status::Reconnecting { at, .. } = h.core.status().clone() else { panic!() };
        waits.push(at.duration_since(h.now).as_secs());
        h.now = at;
        h.advance(Duration::ZERO);
        h.drain();
    }
    assert_eq!(waits, vec![2, 2, 5, 10, 20, 30, 30, 30]);
}

/// `--ssh`: a login that needs a password waits for it (no reconnect timer), and the
/// password typed (handed to the SSH link, never to the core) connects again (user request
/// 2026-12-12).
#[test]
fn an_ssh_login_wanting_a_password_waits_for_it() {
    let mut h = H::new(Credentials::default());
    assert!(h.core.ssh_password_entered().is_empty(), "nothing to answer yet");
    h.core.start(h.now);
    let ask = SshPasswordAsk { login: "me@shell.example".into(), refused: false, new_host_key: Some("SHA256:abc".into()) };
    h.input(Input::SshPassword(ask.clone()));
    assert_eq!(h.core.status(), &Status::NeedSshPassword(ask));
    h.drain();
    h.advance(Duration::from_secs(60));
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::Connect)), "no reconnect while it waits");
    let e = h.core.ssh_password_entered();
    assert!(e.iter().any(|e| matches!(e, Effect::Connect)), "{e:?}");
    assert!(matches!(h.core.status(), Status::Connecting { attempt: 1 }));
    let refused = SshPasswordAsk { login: "me@shell.example".into(), refused: true, new_host_key: None };
    h.input(Input::SshPassword(refused.clone()));
    assert_eq!(h.core.status(), &Status::NeedSshPassword(refused), "a refused password asks again");
}

#[test]
fn a_changed_certificate_stops_everything_until_the_user_trusts_it() {
    let mut h = H::password();
    h.core.start(h.now);
    let m = CertMismatch { host: "h:9000".into(), old_fingerprint: "aa".into(), new_fingerprint: "bb".into() };
    h.input(Input::CertMismatch(m.clone()));
    assert_eq!(h.core.status(), &Status::CertMismatch(m));
    h.drain();
    h.advance(Duration::from_secs(120));
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::Connect)));
    let e = h.core.trust_cert();
    assert!(matches!(e.as_slice(), [Effect::TrustCert { fingerprint, .. }, Effect::Changed, Effect::Connect] if fingerprint == "bb"), "{e:?}");
}

// ---- the login tied to the server's certificate (src/login2.rs) ----

/// A server on another machine with certificate `aa11`, as this window sees it.
fn server(known: bool) -> Input {
    let cert = crate::platform::danger_rustls::LoginCert { host_port: "h:9000".into(), fingerprint: "aa11".into(), known };
    Input::OpenedTls(Server { cert: Some(cert), local: false })
}

fn hello(login2: Option<crate::login2::Offer>) -> WsMessage {
    WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2 }
}

fn answer(success: bool, proof: Option<&str>) -> WsMessage {
    let error = (!success).then(|| "Authentication failed".to_string());
    WsMessage::AuthResponse { success, error, username: None, multiuser_mode: false, login2_proof: proof.map(str::to_string) }
}

impl H {
    /// Carry out the `MakeLogin` asked for, as the connection's task does.
    fn make_login(&mut self) {
        let order = self.drain().into_iter().find_map(|e| if let Effect::MakeLogin(o) = e { Some(o) } else { None }).expect("a login to make");
        let made = order.make().map(Box::new);
        self.input(Input::LoginMade(order, made));
    }

    /// What a server with that password makes of the login sent.
    fn checked(&mut self, password: &str) -> Option<Fits> {
        let sent = self.sent();
        let hash = hash_password(password);
        Login::of(auth_request(&sent), CHALLENGE, &Door::new("aa11", true).salt).unwrap().fits(Secret::PasswordHash(&hash))
    }

    fn pinned(&mut self) -> bool {
        self.drain().iter().any(|e| matches!(e, Effect::TrustCert { host, fingerprint } if host == "h:9000" && fingerprint == "aa11"))
    }
}

#[test]
fn a_new_servers_certificate_is_pinned_once_it_proved_itself() {
    let door = Door::new("aa11", true);
    let mut h = H::password();
    h.core.start(h.now);
    h.input(server(false)).msg(hello(Some(door.offer())));
    assert!(!h.effects.iter().any(|e| matches!(e, Effect::Send(_))), "a password's login is made elsewhere first");
    h.make_login();
    let proof = h.checked("pw").expect("the right password").0;
    // Its state before its proof, or "you're in" to nobody's login: nothing of it counts.
    h.initial(vec![world_msg(0, "Fake", 0..3, 1)]).msg(answer(true, Some(crate::login2::BY_ADDRESS)));
    assert!(h.core.worlds.is_empty() && h.core.status() == &Status::LoggingIn && !h.pinned());
    h.msg(answer(true, proof.as_deref()));
    assert_eq!(h.core.status(), &Status::Online);
    assert!(h.pinned());
}

#[test]
fn a_server_without_a_proof_is_left_for_good() {
    for proof in [None, Some("00")] {
        let mut h = H::password();
        h.core.start(h.now);
        h.input(server(false)).msg(hello(Some(Door::new("aa11", true).offer())));
        h.make_login();
        h.drain();
        h.msg(answer(true, proof));
        assert!(matches!(h.core.status(), Status::Stopped(why) if why == crate::login2::NO_PROOF));
        assert!(h.effects.iter().any(|e| matches!(e, Effect::Disconnect)) && h.sent().is_empty() && !h.pinned());
        h.input(Input::Closed("bye".into())).advance(Duration::from_secs(120));
        assert!(!h.drain().iter().any(|e| matches!(e, Effect::Connect)));
    }
}

#[test]
fn a_refusal_by_a_new_server_names_its_certificate() {
    let mut h = H::password();
    h.core.start(h.now);
    h.input(server(false)).msg(hello(Some(Door::new("aa11", true).offer())));
    h.make_login();
    h.msg(answer(false, None));
    assert!(matches!(h.core.status(), Status::NeedLogin { error: Some(e), .. } if e.contains("aa11") && e.contains("intercepting")), "{:?}", h.core.status());
    assert!(!h.pinned());
}

/// A login made for a connection that is gone goes nowhere.
#[test]
fn a_login_made_too_late_is_not_sent() {
    let mut h = H::password();
    h.core.start(h.now);
    h.input(server(true)).msg(hello(Some(Door::new("aa11", true).offer())));
    let Some(Effect::MakeLogin(order)) = h.drain().into_iter().find(|e| matches!(e, Effect::MakeLogin(_))) else { panic!() };
    h.input(Input::Closed("lost".into())).input(server(true));
    let made = order.make().map(Box::new);
    h.input(Input::LoginMade(order, made));
    assert!(h.sent().is_empty());
}

/// A server nobody has seen before with only the old login: nothing is sent until the user
/// says yes, and then it is an old login to a certificate that is known.
#[test]
fn an_old_server_nobody_has_seen_is_asked_about_first() {
    let mut h = H::password();
    h.core.start(h.now);
    h.input(server(false)).msg(hello(None));
    assert_eq!(h.core.status(), &Status::UnknownServer { host: "h:9000".into(), fingerprint: "aa11".into() });
    assert!(h.sent().is_empty() && !h.pinned());
    h.input(Input::Closed("bye".into())).advance(Duration::from_secs(120));
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::Connect)), "nothing happens by itself");
    let e = h.core.trust_cert();
    assert!(matches!(e.as_slice(), [Effect::TrustCert { fingerprint, .. }, Effect::Changed, Effect::Connect] if fingerprint == "aa11"), "{e:?}");
    h.input(server(true)).msg(hello(None));
    assert!(matches!(auth_request(&h.sent()), WsMessage::AuthRequest { login2: None, password_hash, .. } if !password_hash.is_empty()));
    h.msg(answer(true, None));
    assert_eq!(h.core.status(), &Status::Online);
}

// ---- ▶ ownership ----

#[test]
fn a_local_claim_is_reconciled_with_the_servers() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9), world_msg(1, "B", 0..3, 9)]);
    for l in &mut h.core.worlds[1].lines {
        l.viewed = false;
    }
    h.sent();
    let e = h.core.switch_world(1, h.now);
    h.keep(e);
    let sent = h.sent();
    assert!(sent.iter().any(|m| matches!(m, WsMessage::MarkWorldSeen { world_index: 1, previous_world_index: Some(0), .. })));
    assert!(sent.iter().any(|m| matches!(m, WsMessage::RequestWorldState { world_index: 1 })));
    let mine = |h: &H| h.core.worlds[1].lines.iter().filter(|l| l.display_id == Some(7)).filter_map(|l| l.seq).collect::<Vec<_>>();
    assert_eq!(mine(&h), vec![0, 1, 2], "guessed before the server answers");
    h.msg(WsMessage::ClaimedNew { world_index: 1, seqs: vec![1, 2] });
    assert_eq!(mine(&h), vec![1, 2], "the server's word wins");
    h.msg(WsMessage::ReleasedNew { world_index: 1 });
    assert!(mine(&h).is_empty());
}

#[test]
fn a_hidden_window_says_so_after_connecting() {
    let mut h = H::password();
    h.core.visible = false;
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    let sent = h.sent();
    assert!(sent.iter().any(|m| matches!(m, WsMessage::ClientVisibility { visible: false })));
    assert!(!sent.iter().any(|m| matches!(m, WsMessage::MarkWorldSeen { .. })));
}

// ---- history ----

#[test]
fn a_world_short_of_its_history_fetches_older_lines() {
    let mut h = H::password();
    let mut w = world_msg(0, "A", 100..110, 9);
    w.total_visible_lines = Some(500);
    h.connect_and_login().initial(vec![w]);
    h.sent();
    h.advance(Duration::from_millis(600));
    let sent = h.sent();
    let Some(WsMessage::RequestScrollback { before_seq, count, request_id: Some(id), .. }) =
        sent.iter().find(|m| matches!(m, WsMessage::RequestScrollback { .. }))
    else {
        panic!("a backfill request: {sent:?}")
    };
    assert_eq!(*before_seq, Some(100));
    assert_eq!(*count, 65, "the first screenful-plus: 75 minus the 10 held");
    let older: Vec<TimestampedLine> = (90..100).map(|s| tl(s, "old")).collect();
    h.msg(WsMessage::ScrollbackLines { world_index: 0, lines: older, backfill_complete: false, clamped_by_pending: false, request_id: Some(*id) });
    assert_eq!(h.seqs(0)[..2], [90, 91]);
    assert_eq!(h.core.worlds[0].seen.frontier(), 109, "older lines don't move the frontier");
    let lines = &h.core.worlds[0].lines;
    assert!(lines[..10].iter().all(|l| l.scrollback) && !lines[10].scrollback, "fetched history says so; InitialState's lines don't");
}

#[test]
fn split_lines_matches_the_web_clients_split() {
    assert_eq!(split_lines("a\r\nb\nc\rd"), vec!["a", "b", "c", "d"]);
    assert_eq!(split_lines("a\n"), vec!["a", ""]);
    assert_eq!(split_lines(""), vec![""]);
    assert!(hidden_line("\x1b[0m\x1b[1;31m"));
    assert!(!hidden_line(""));
    assert!(!hidden_line("\x1b[0mx"));
}

#[test]
fn a_colour_only_line_with_a_background_is_a_blank_row_as_on_the_console() {
    // The Chatting Zone's look, as the server sent it (user report 2026-11-11): its blank
    // lines are colour codes ending in a black background. The console draws each as a
    // blank row and the server counts it as one; the GUI hid them all, so the look had no
    // gaps and a More held for the last one released nothing.
    let blank = "\x1b[0;36m\x1b[1m\x1b[0;37m\x1b[40m";
    let prompt_line = "\x1b[0;36m\x1b[1m";
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9)]);
    h.msg(data(0, 1, &format!("{prompt_line}\nThe Swan Pub\n{blank}\nObvious exits:\n{blank}\n")));
    let shown: Vec<&str> = h.core.worlds[0].lines.iter().filter(|l| !l.is_hidden(false)).map(|l| l.text.as_str()).collect();
    assert_eq!(shown, vec!["line 0", "The Swan Pub", blank, "Obvious exits:", blank]);
    // One rule with the console: what it hides is hidden here, and nothing else.
    for text in [blank, prompt_line, "", "   ", "\x1b[0m", "\x1b[0m  ", "\x1b[44m   \x1b[0m", "\x1b[48;5;15m", "\x1b[2J\x1b[H", "\x1b[0mx"] {
        assert_eq!(hidden_line(text), crate::encoding::is_ansi_only_line(text), "{text:?}");
    }
    assert!(!hidden_line(blank) && hidden_line(prompt_line));
}

#[test]
fn saving_the_settings_back_unchanged_changes_nothing_but_what_was_edited() {
    let mut app = crate::App::new();
    app.settings.web_font_size_desktop = 15.0;
    app.settings.websocket_allow_list = "10.0.0.*".into();
    let before = app.build_global_settings_msg();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let _ = app.handle_ws_client_msg(1, settings_update(&before), &tx);
    let after = app.build_global_settings_msg();
    let json = |s: &crate::websocket::GlobalSettingsMsg| serde_json::to_value(s).unwrap();
    assert_eq!(json(&before), json(&after));
    // And the one field the slider moves does move.
    let mut edited = after.clone();
    edited.web_font_size_desktop = 17.0;
    let _ = app.handle_ws_client_msg(1, settings_update(&edited), &tx);
    assert_eq!(app.settings.web_font_size_desktop, 17.0);
    assert_eq!(app.settings.websocket_allow_list, "10.0.0.*");
}

/// Separator Style (the console's bar) is one global setting, saved from this GUI's
/// New Indicator's style goes by name, with the bool an older server reads; from a server
/// that never sent a name nothing but the bool goes back, and that server keeps its style.
#[test]
fn the_new_indicator_style_is_saved_from_this_guis_settings() {
    let mut app = crate::App::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert_eq!((s.new_indicator.as_str(), s.new_line_indicator), ("none", false), "the default");
    s.new_indicator = "background".into();
    s.new_line_indicator = true;
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.new_indicator, crate::NewIndicator::Background);
    // An older server sent no name: only the bool goes back, and "on" leaves its style.
    s.new_indicator = String::new();
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { new_indicator: None, new_line_indicator: true, .. }));
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.new_indicator, crate::NewIndicator::Background, "on = the style it has");
    s.new_line_indicator = false;
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.new_indicator, crate::NewIndicator::None, "off = none");
    s.new_line_indicator = true;
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.new_indicator, crate::NewIndicator::Character, "on from none = the character");
}

/// Settings like any other: sent as the value shown, or as None from a server that never
/// sent one (user ruling 2026-10-27: every interface's Settings shows it).
#[test]
fn the_separator_style_is_saved_from_this_guis_settings() {
    let mut app = crate::App::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert_eq!(s.separator_style, "web", "the default");
    s.separator_style = "tinyfugue".into();
    app.needs_output_redraw = false;
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.separator_style, crate::SeparatorStyle::TinyFugue);
    assert!(app.needs_output_redraw, "the console's bar is redrawn");
}

#[test]
fn this_guis_fonts_are_its_own_on_this_os_and_the_shared_ones_stay() {
    let mut app = crate::App::new();
    app.settings.web_font_size_desktop = 15.0;
    app.settings.font_name = "Shared Mono".into();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let key = crate::font_profile::native_key();
    let mut s = app.build_global_settings_msg();
    // Nothing of its own yet: the shared fonts, and a save sends no profile.
    assert_eq!(s.font_for(key).size_desktop, 15.0);
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { font_profile: None, .. }));
    // The font slider (chrome.rs set_font_size).
    let mut font = s.font_for(key);
    font.size_desktop = 17.0;
    s.set_font_for(key, font);
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.web_font_size_desktop, 15.0, "the shared size stays");
    assert_eq!(app.settings.font_profiles[key].size_desktop, 17.0);
    assert_eq!(app.settings.font_profiles[key].name, "Shared Mono", "the rest starts from the shared fonts");
    let after = app.build_global_settings_msg();
    assert_eq!(after.font_for(key).size_desktop, 17.0);
    assert_eq!(after.font_for("browser-linux").size_desktop, 15.0, "other programs keep the shared fonts");
    // A server from before the split keeps no profiles: the slider moves the shared size.
    let mut old = after.clone();
    old.font_profiles = None;
    let mut font = old.font_for(key);
    font.size_desktop = 12.0;
    old.set_font_for(key, font);
    assert_eq!(old.web_font_size_desktop, 12.0);
    assert!(matches!(settings_update(&old), WsMessage::UpdateGlobalSettings { font_profile: None, web_font_size_desktop, .. } if web_font_size_desktop == 12.0));
}

/// This GUI's own Text Reveal round-trips through its Settings save under its key; the
/// console's stays what it was, and a GUI that never chose one sends `None`, "unchanged".
#[test]
fn text_reveal_saves_from_the_native_settings_under_its_own_key() {
    let key = crate::font_profile::native_key();
    let mut app = crate::App::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { text_reveal_profile: None, .. }));
    s.text_reveal_profiles.insert(key.to_string(), "fast".to_string());
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { text_reveal_profile: Some(ref p), .. } if p.key == key && p.value == "fast"));
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.text_reveal_for(key), crate::TextReveal::Fast);
    assert_eq!(app.settings.text_reveal, crate::TextReveal::Off, "the console's own is untouched");
    assert_eq!(app.build_global_settings_msg().text_reveal_profiles.get(key).map(String::as_str), Some("fast"));
}

/// This GUI's own text-to-speech round-trips through its Settings save under its key (user
/// request 2026-10-28: each interface keeps its own): sent once it has one, applied only
/// under its own name, the console's untouched; from a server before the split it edits
/// the shared fields instead.
#[test]
fn tts_saves_from_the_native_settings_under_its_own_key() {
    let key = crate::font_profile::native_key();
    let mut app = crate::App::new();
    app.settings.tts_mode = crate::tts::TtsMode::Edge;
    app.set_client_interface(1, key);
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert_eq!(s.tts_for(key).mode, crate::tts::TtsMode::Off, "never chosen: Off");
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { tts_profile: None, .. }));
    let mine = crate::tts::TtsProfile { mode: crate::tts::TtsMode::Kokoro, speak_mode: crate::tts::TtsSpeakMode::Limit, voice: "bf_emma".to_string() };
    s.set_tts_for(key, &mine);
    assert_eq!(s.tts_mode, "edge", "the shared fields go back as sent");
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.tts_profile_for(key), mine);
    assert_eq!(app.settings.tts_mode, crate::tts::TtsMode::Edge, "the console's own is untouched");
    // A server from before the split: the one shared setting.
    let mut old = app.build_global_settings_msg();
    old.tts_profiles = None;
    old.set_tts_for(key, &mine);
    assert_eq!((old.tts_mode.as_str(), old.tts_voice.as_str()), ("kokoro", "bf_emma"));
    assert!(matches!(settings_update(&old), WsMessage::UpdateGlobalSettings { tts_profile: None, .. }));
}

/// The world tabs' location saves from the native Settings under this GUI's own key (user
/// ruling 2026-11-01): the shared value goes back as sent, nothing is sent until it has
/// one of its own, and a server before the split gets the shared field instead.
#[test]
fn tabs_save_from_the_native_settings_under_its_own_key() {
    let key = crate::font_profile::native_key();
    let mut app = crate::App::new();
    app.settings.tabs = crate::TabsMode::Top;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert_eq!(s.tabs_for(key), "top", "never chosen: the shared value");
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { tabs_profile: None, .. }));
    s.set_tabs_for(key, "left");
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.tabs_for(key), crate::TabsMode::Left);
    assert_eq!(app.settings.tabs, crate::TabsMode::Top, "the shared value is untouched");
    let mut old = app.build_global_settings_msg();
    old.tabs_profiles = None;
    old.set_tabs_for(key, "bottom");
    assert!(matches!(settings_update(&old), WsMessage::UpdateGlobalSettings { tabs_profile: None, ref tabs, .. } if tabs == "bottom"));
}

/// Color Offset saves from the native Settings under this GUI's own key (user request
/// 2026-12-02: each interface's screen differs): the shared value goes back as sent,
/// nothing is sent until it has one of its own, the console's is untouched, and a server
/// before the split gets the shared field instead.
#[test]
fn color_offset_saves_from_the_native_settings_under_its_own_key() {
    let key = crate::font_profile::native_key();
    let mut app = crate::App::new();
    app.settings.color_offset_percent = 20;
    app.settings.console_color_offset = Some(5);
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert_eq!(s.color_offset_for(key), 20, "never chosen: the shared value");
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { color_offset_profile: None, .. }));
    s.set_color_offset_for(key, 65);
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.color_offset_profiles.get(key), Some(&65));
    assert_eq!(app.settings.color_offset_percent, 20, "the shared value is untouched");
    assert_eq!(app.settings.console_color_offset(), 5, "and so is the console's own");
    let mut old = app.build_global_settings_msg();
    old.color_offset_profiles = None;
    old.set_color_offset_for(key, 45);
    assert!(matches!(settings_update(&old), WsMessage::UpdateGlobalSettings { color_offset_profile: None, color_offset_percent: 45, .. }));
}

/// The icon bar's place saves from this GUI's Settings under its own key (user request
/// 2026-11-04): until it has one, the shared App/Tablet puts it at the top here; the shared
/// value goes back as sent; a server before the split gets the shared field instead, All for
/// a bar shown and None for none.
#[test]
fn icon_bar_saves_from_the_native_settings_under_its_own_key() {
    let key = crate::font_profile::native_key();
    let mut app = crate::App::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert_eq!(s.icon_bar, "app_tablet");
    assert_eq!(s.icon_bar_for(key, true), "top", "never chosen: App/Tablet shows it in the GUI");
    assert_eq!(s.icon_bar_for(key, false), "none", "and not where App/Tablet doesn't");
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { icon_bar_profile: None, .. }));
    s.set_icon_bar_for(key, "right", true);
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert_eq!(app.settings.icon_bar_profiles.get(key), Some(&crate::IconBarPlace::Right));
    assert_eq!(app.settings.icon_bar, crate::IconBarMode::AppTablet, "the shared value is untouched");
    assert_eq!(app.build_global_settings_msg().icon_bar_for(key, true), "right");
    let mut old = app.build_global_settings_msg();
    old.icon_bar_profiles = None;
    old.set_icon_bar_for(key, "top", true);
    assert_eq!(old.icon_bar, "app_tablet", "the place it already had: left as it was");
    old.set_icon_bar_for(key, "none", true);
    assert!(matches!(settings_update(&old), WsMessage::UpdateGlobalSettings { icon_bar_profile: None, ref icon_bar, .. } if icon_bar == "none"));
    old.set_icon_bar_for(key, "top", true);
    assert_eq!(old.icon_bar, "all");
}

/// A bar dragged to an edge (user request 2026-12-07) saves this GUI's own place, as its
/// Settings' Save does: the server applies it under the native key and leaves the shared
/// value; a drop where the bar already is, or on a place the server doesn't offer, sends
/// nothing; a server before the split gets the shared field.
#[test]
fn a_dragged_bar_saves_its_place_under_the_native_key() {
    use crate::interface_settings::Bar;
    let key = crate::font_profile::native_key();
    let mut app = crate::App::new();
    app.settings.tabs = crate::TabsMode::Top;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert_eq!(bar_place(&s, Bar::Tabs), "top");
    assert_eq!(bar_place(&s, Bar::IconBar), "top", "App/Tablet shows it in the GUI");
    assert!(move_bar(&mut s, Bar::Tabs, "top").is_none(), "where it already is");
    assert!(move_bar(&mut s, Bar::Tabs, "none").is_none(), "a drag never hides a bar");
    let msg = move_bar(&mut s, Bar::Tabs, "left").expect("a new place");
    assert!(matches!(&msg, WsMessage::UpdateGlobalSettings { tabs_profile: Some(c), tabs, .. } if c.key == key && c.value == "left" && tabs == "top"));
    let _ = app.handle_ws_client_msg(1, msg, &tx);
    assert_eq!(app.settings.tabs_for(key), crate::TabsMode::Left);
    assert_eq!(app.settings.tabs, crate::TabsMode::Top, "the shared value is untouched");
    let msg = move_bar(&mut s, Bar::IconBar, "bottom").expect("a new place");
    let _ = app.handle_ws_client_msg(1, msg, &tx);
    assert_eq!(app.settings.icon_bar_profiles.get(key), Some(&crate::IconBarPlace::Bottom));
    assert_eq!(app.settings.icon_bar, crate::IconBarMode::AppTablet, "the shared value is untouched");
    assert_eq!(app.settings.tabs_for(key), crate::TabsMode::Left, "the tabs' place was sent back as it is");
    // A server before the split: the places it can say, in the shared fields.
    let mut old = app.build_global_settings_msg();
    old.tabs_profiles = None;
    old.icon_bar_profiles = None;
    old.tabs = "top".to_string();
    old.icon_bar = "none".to_string();
    assert!(move_bar(&mut old, Bar::Tabs, "left").is_none(), "no side tabs there");
    assert!(move_bar(&mut old, Bar::IconBar, "bottom").is_none(), "the icon bar only at the top there");
    assert!(matches!(move_bar(&mut old, Bar::Tabs, "bottom"), Some(WsMessage::UpdateGlobalSettings { tabs_profile: None, ref tabs, .. }) if tabs == "bottom"));
    assert!(matches!(move_bar(&mut old, Bar::IconBar, "top"), Some(WsMessage::UpdateGlobalSettings { icon_bar_profile: None, ref icon_bar, .. }) if icon_bar == "all"));
}

/// Clear Input on Send (TF's %cleardone) round-trips through this GUI's Settings save, as
/// a value the server applies - never left out, which would mean "unchanged".
#[test]
fn clear_input_on_send_saves_from_the_native_settings() {
    let mut app = crate::App::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert!(!s.clear_input_on_send, "sent lines are kept by default, as in TF");
    s.clear_input_on_send = true;
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { clear_input_on_send: Some(true), .. }));
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert!(app.settings.clear_input_on_send);
    assert!(app.build_global_settings_msg().clear_input_on_send);
}

/// Taskbar Alert is the native GUI's to set: its Settings save sends it as a value.
#[test]
fn taskbar_alert_saves_from_the_native_settings() {
    let mut app = crate::App::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut s = app.build_global_settings_msg();
    assert!(!s.taskbar_alert, "off by default");
    s.taskbar_alert = true;
    assert!(matches!(settings_update(&s), WsMessage::UpdateGlobalSettings { taskbar_alert: Some(true), .. }));
    let _ = app.handle_ws_client_msg(1, settings_update(&s), &tx);
    assert!(app.settings.taskbar_alert);
}

/// Taskbar Alert's cue: text the MUD sends now - never what a connect hands over, a
/// refill of a gap, or a gagged line.
#[test]
fn live_text_is_what_the_mud_sends_now() {
    let mut t = H::password();
    t.connect_and_login();
    t.initial(vec![world_msg(0, "w", 0..10, 7)]);
    assert!(!t.core.take_live_text(), "what a connect hands over isn't news");
    t.msg(data(0, 20, "hello\n"));
    assert!(t.core.take_live_text());
    assert!(!t.core.take_live_text(), "taken");
    t.msg(data(0, 12, "a refill\n"));
    assert!(!t.core.take_live_text(), "a gap filled below what was seen");
    let mut gagged = data(0, 21, "hidden\n");
    if let WsMessage::ServerData { gagged: g, .. } = &mut gagged {
        *g = true;
    }
    t.msg(gagged);
    assert!(!t.core.take_live_text(), "a gagged line doesn't show");
    // Held by the server's more-mode: it came all the same; a release isn't news.
    t.msg(WsMessage::PendingLinesUpdate { world_index: 0, count: 5 });
    assert!(t.core.take_live_text());
    t.msg(WsMessage::PendingLinesUpdate { world_index: 0, count: 0 });
    assert!(!t.core.take_live_text());
}

/// The one backfill request in `sent`: (world, request id, count, before_seq).
fn backfill_request(sent: &[WsMessage]) -> (usize, u64, usize, Option<u64>) {
    let asked: Vec<_> = sent
        .iter()
        .filter_map(|m| match m {
            WsMessage::RequestScrollback { world_index, count, before_seq, after_seq: None, request_id: Some(id) } => Some((*world_index, *id, *count, *before_seq)),
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 1, "one backfill request: {sent:?}");
    asked[0]
}

#[test]
fn the_scrollback_badge_counts_only_the_lines_it_downloads() {
    let mut t = H::password();
    t.connect_and_login();
    // "a" already holds all it has, and the Activity world has no history to fetch; "b"
    // holds 20 of its 1000 lines, so this download fetches 80 (remote_initial_lines' default
    // of 100). The 120 lines already here count for nothing: 0%, not 60% (user ruling
    // 2026-12-05).
    let a = world_msg(0, "a", 0..100, 7);
    let mut b = world_msg(1, "b", 900..1000, 7);
    b.output_lines_ts.drain(..80);
    b.total_visible_lines = Some(1000);
    let mut act = world_msg(2, "Activity", 0..5, 7);
    act.is_activity = true;
    act.total_visible_lines = Some(0);
    t.initial(vec![a, b, act]);
    assert_eq!(t.core.backfill_progress(), Some(0));
    t.sent();

    // Phase 1: b's screenful, 55 of the 80.
    t.advance(Duration::from_millis(600));
    let (world, id, count, before) = backfill_request(&t.sent());
    assert_eq!((world, count, before), (1, 55, Some(980)));
    let lines = (925..980).map(|s| tl(s, "old")).collect();
    t.msg(WsMessage::ScrollbackLines { world_index: 1, lines, backfill_complete: false, clamped_by_pending: false, request_id: Some(id) });
    assert_eq!(t.core.backfill_progress(), Some(60), "55 of 80, in tens");

    // Phase 2: the last 25 - and never a request for "a" or the Activity world.
    t.advance(Duration::from_millis(1));
    let (world, id, count, before) = backfill_request(&t.sent());
    assert_eq!((world, count, before), (1, 25, Some(925)));
    let lines = (900..925).map(|s| tl(s, "old")).collect();
    t.msg(WsMessage::ScrollbackLines { world_index: 1, lines, backfill_complete: false, clamped_by_pending: false, request_id: Some(id) });
    assert_eq!(t.core.backfill_progress(), None, "done the moment nothing is owed");
    t.advance(Duration::from_millis(100));
    assert!(t.sent().iter().all(|m| !matches!(m, WsMessage::RequestScrollback { .. })));
}

#[test]
fn the_scrollback_badge_leaves_out_what_will_not_be_fetched() {
    let mut t = H::password();
    t.connect_and_login();
    // Two worlds owe 80 each; the server runs out of b's history after 20 more.
    let mut a = world_msg(0, "a", 900..1000, 7);
    a.output_lines_ts.drain(..80);
    a.total_visible_lines = Some(1000);
    let mut b = world_msg(1, "b", 900..1000, 7);
    b.output_lines_ts.drain(..80);
    b.total_visible_lines = Some(1000);
    t.initial(vec![a, b]);
    assert_eq!(t.core.backfill_progress(), Some(0));
    t.sent();
    t.advance(Duration::from_millis(600));
    let (world, id, _, _) = backfill_request(&t.sent());
    assert_eq!(world, 0, "the current world first");
    let lines = (925..980).map(|s| tl(s, "old")).collect();
    t.msg(WsMessage::ScrollbackLines { world_index: 0, lines, backfill_complete: false, clamped_by_pending: false, request_id: Some(id) });
    assert_eq!(t.core.backfill_progress(), Some(30), "55 of 160");
    t.advance(Duration::from_millis(1));
    let (world, id, _, _) = backfill_request(&t.sent());
    assert_eq!(world, 1);
    let lines = (960..980).map(|s| tl(s, "old")).collect();
    t.msg(WsMessage::ScrollbackLines { world_index: 1, lines, backfill_complete: true, clamped_by_pending: false, request_id: Some(id) });
    // b is exhausted: its 60 unfetched lines leave the count. 75 fetched, 25 owed (a's).
    assert_eq!(t.core.backfill_progress(), Some(70));
}

#[test]
fn a_multiuser_logout_returns_to_the_login_screen_on_the_same_connection() {
    let mut t = H::new(Credentials { username: Some("ann".into()), password: Some("pw".into()), auth_key: None });
    let e = t.core.start(t.now);
    t.keep(e);
    t.input(Input::Opened);
    t.msg(WsMessage::ServerHello { multiuser_mode: true, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    t.msg(WsMessage::AuthResponse { success: true, error: None, username: Some("ann".into()), multiuser_mode: true, login2_proof: None });
    t.initial(vec![world_msg(0, "w", 0..3, 7)]);
    t.sent();
    let e = t.core.logout();
    t.keep(e);
    assert!(t.sent().iter().any(|m| matches!(m, WsMessage::Logout)));
    t.core.splash_lines = vec!["Welcome".into()];
    t.msg(WsMessage::LoggedOut);
    assert!(t.core.worlds.is_empty() && t.core.splash_lines.is_empty(), "as app.js clears them");
    assert!(matches!(t.core.status(), Status::NeedLogin { multiuser: true, .. }));
    let e = t.core.login(Credentials { username: Some("bob".into()), password: Some("pw2".into()), auth_key: None }, t.now);
    t.keep(e);
    let sent = t.sent();
    assert!(matches!(auth_request(&sent), WsMessage::AuthRequest { username: Some(u), .. } if u == "bob"));
}

#[test]
fn restarting_reconnects_at_once_and_fetches_everything_again() {
    let mut t = H::password();
    t.connect_and_login();
    t.initial(vec![world_msg(0, "w", 0..50, 7)]);
    t.drain();
    let e = t.core.restart();
    t.keep(e);
    assert!(t.drain().iter().any(|e| matches!(e, Effect::Disconnect)));
    assert!(t.core.worlds.is_empty());
    t.input(Input::Closed("closed by the client".into()));
    assert!(t.drain().iter().any(|e| matches!(e, Effect::Connect)), "no backoff");
    t.input(Input::Opened);
    t.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    let sent = t.sent();
    assert!(matches!(auth_request(&sent), WsMessage::AuthRequest { resume, .. } if resume.is_empty()), "nothing to resume");
}

fn cached(name: &str, epoch: u64, seqs: std::ops::Range<u64>) -> crate::native_gui::core::cache::CachedWorld {
    use crate::native_gui::core::cache::{CachedLine, CachedWorld};
    let lines: Vec<CachedLine> = seqs
        .clone()
        .map(|s| CachedLine { text: format!("cached {s}"), ts: 1_000, seq: Some(s), from_server: true, gagged: false, highlight: None, original: None })
        .collect();
    CachedWorld { name: name.into(), epoch, lines, seen: vec![(seqs.start, seqs.end - 1)] }
}

// ---- which file the cache is in ----

use crate::native_gui::core::cache::CacheKey;

thread_local! {
    /// The files `test_loader` was asked for, in order, and what it has.
    static ASKED: std::cell::RefCell<Vec<CacheKey>> = const { std::cell::RefCell::new(Vec::new()) };
    static ON_DISK: std::cell::RefCell<Vec<(CacheKey, Vec<crate::native_gui::core::cache::CachedWorld>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn test_loader(key: &CacheKey) -> Vec<crate::native_gui::core::cache::CachedWorld> {
    ASKED.with(|a| a.borrow_mut().push(key.clone()));
    ON_DISK.with(|d| d.borrow().iter().find(|(k, _)| k == key).map(|(_, w)| w.clone()).unwrap_or_default())
}

/// A window reached as `localhost:9000`, with `on_disk` in its cache folder.
fn cache_harness(on_disk: Vec<(CacheKey, Vec<crate::native_gui::core::cache::CachedWorld>)>) -> H {
    ASKED.with(|a| a.borrow_mut().clear());
    ON_DISK.with(|d| *d.borrow_mut() = on_disk);
    let mut h = H::password();
    h.core.set_cache_source("localhost:9000".into(), test_loader);
    h.connect_and_login();
    h
}

fn asked() -> Vec<CacheKey> {
    ASKED.with(|a| a.borrow().clone())
}

/// A server that names itself is one file however this window reached it: read by that
/// name, saved by it, and the file named by what was typed is superseded.
#[test]
fn a_server_that_names_itself_is_one_cache_however_it_was_reached() {
    let mine = CacheKey::Server("mini:9000".into());
    let mut h = cache_harness(vec![(mine.clone(), vec![cached("A", 9, 0..5)])]);
    assert!(asked().is_empty(), "nothing is read before the server has said who it is");
    assert_eq!(h.core.cache_key(), None, "and nothing would be saved");
    h.initial_from(vec![world_msg(0, "A", 0..8, 9)], "mini:9000", false);
    assert_eq!(asked(), vec![mine.clone()]);
    assert_eq!(h.texts(0), vec!["cached 0", "cached 1", "cached 2", "cached 3", "cached 4", "line 5", "line 6", "line 7"]);
    assert_eq!(h.core.cache_key(), Some(&mine));
    assert_eq!(h.core.take_superseded_cache(), Some(CacheKey::Target("localhost:9000".into())));
    assert_eq!(h.core.take_superseded_cache(), None, "taken once");
}

/// The first time a server is reached by its own name, the file named by what was typed
/// holds its lines: read in its place, then superseded.
#[test]
fn the_file_named_by_the_target_stands_in_until_the_server_has_its_own() {
    let typed = CacheKey::Target("localhost:9000".into());
    let mut h = cache_harness(vec![(typed.clone(), vec![cached("A", 9, 0..5)])]);
    h.initial_from(vec![world_msg(0, "A", 0..8, 9)], "mini:9000", false);
    assert_eq!(asked(), vec![CacheKey::Server("mini:9000".into()), typed.clone()]);
    assert_eq!(h.texts(0)[0], "cached 0");
    assert_eq!(h.core.cache_key(), Some(&CacheKey::Server("mini:9000".into())));
    assert_eq!(h.core.take_superseded_cache(), Some(typed));
}

/// An older server sends no id: the file is named by what was typed, as it always was.
#[test]
fn an_older_server_keeps_the_file_named_by_the_target() {
    let typed = CacheKey::Target("localhost:9000".into());
    let mut h = cache_harness(vec![(typed.clone(), vec![cached("A", 9, 0..5)])]);
    h.initial(vec![world_msg(0, "A", 0..8, 9)]);
    assert_eq!(asked(), vec![typed.clone()]);
    assert_eq!(h.texts(0)[0], "cached 0");
    assert_eq!(h.core.cache_key(), Some(&typed));
    assert_eq!(h.core.take_superseded_cache(), None);
}

/// A clay_web visit is a new Clay every time: nothing read, nothing saved.
#[test]
fn a_clay_web_page_keeps_no_cache() {
    let mut h = cache_harness(vec![(CacheKey::Target("localhost:9000".into()), vec![cached("A", 9, 0..5)])]);
    h.initial_from(vec![world_msg(0, "A", 0..8, 9)], "", true);
    assert!(asked().is_empty());
    assert_eq!(h.core.cache_key(), None);
    assert_eq!(h.texts(0)[0], "line 0");
}

/// The disk is read at the first InitialState only; a reconnect keeps what is in memory.
#[test]
fn only_the_first_initial_state_reads_the_cache() {
    let mut h = cache_harness(vec![(CacheKey::Server("mini:9000".into()), vec![cached("A", 9, 0..5)])]);
    h.initial_from(vec![world_msg(0, "A", 0..8, 9)], "mini:9000", false);
    h.initial_from(vec![world_msg(0, "A", 0..9, 9)], "mini:9000", false);
    assert_eq!(asked().len(), 1);
}

#[test]
fn a_cold_start_shows_the_cached_lines_with_the_newest_after_them() {
    let mut h = H::password();
    h.core.set_cache(vec![cached("A", 9, 0..5), cached("B", 3, 0..2)]);
    h.connect_and_login();
    let sent = h.sent();
    let WsMessage::AuthRequest { resume, .. } = auth_request(&sent) else { unreachable!() };
    assert!(resume.is_empty(), "a cache is never a resume list: its indices may be stale");
    // A's epoch still stands; B's sequence space is gone (a new epoch).
    h.initial(vec![world_msg(0, "A", 0..8, 9), world_msg(1, "B", 0..4, 4)]);
    assert_eq!(h.texts(0), vec!["cached 0", "cached 1", "cached 2", "cached 3", "cached 4", "line 5", "line 6", "line 7"]);
    assert_eq!(h.texts(1), vec!["line 0", "line 1", "line 2", "line 3"]);
    h.advance(Duration::from_secs(1));
    let asks: Vec<(usize, Option<u64>)> = h
        .sent()
        .into_iter()
        .filter_map(|m| if let WsMessage::RequestScrollback { world_index, after_seq, .. } = m { Some((world_index, after_seq)) } else { None })
        .collect();
    assert!(!asks.iter().any(|&(w, after)| w == 0 && after.is_some()), "A has nothing missing, so no gap fill: {asks:?}");
    // And what gets cached back is capped, epoch-stamped, with the seq ranges.
    let snap = h.core.cache_snapshot();
    assert_eq!(snap.len(), 2);
    assert_eq!(snap[1].epoch, 4);
    assert_eq!(snap[1].seen, vec![(0, 3)]);
}

/// A cold start long after the cache was written: the server's newest lines go on at
/// once, so the window opens on the current screen, and the catch-up fills only the hole
/// between them and the cache, above the view. It used to page forward from the cache's
/// end, appending at the bottom a reply at a time, and the window scrolled through
/// everything that had arrived while it was closed (user report 2026-10-26). Every line
/// caught up on says it is history, so more-mode doesn't take it for live output.
#[test]
fn a_cold_starts_catch_up_fills_the_hole_below_the_newest_lines() {
    let mut h = H::password();
    h.core.set_cache(vec![cached("A", 9, 0..5)]);
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 200..300, 9)]);
    assert_eq!(h.core.worlds[0].lines.last().and_then(|l| l.seq), Some(299), "the current screen, before any catch-up");
    h.advance(Duration::from_secs(1));
    let id = h
        .sent()
        .into_iter()
        .find_map(|m| if let WsMessage::RequestScrollback { after_seq: Some(4), request_id, .. } = m { request_id } else { None })
        .expect("a gap fill after the cached frontier");
    // The server answers oldest first, past the hole into lines already held.
    let reply: Vec<TimestampedLine> = (5..205).map(|s| tl(s, &format!("missed {s}"))).collect();
    h.msg(WsMessage::ScrollbackLines { world_index: 0, lines: reply, backfill_complete: false, clamped_by_pending: false, request_id: Some(id) });
    assert!(
        !h.sent().iter().any(|m| matches!(m, WsMessage::RequestScrollback { after_seq: Some(_), .. })),
        "the hole is filled: nothing more is owed, though the reply wasn't the last"
    );
    h.msg(data(0, 300, "live\n"));
    let lines = &h.core.worlds[0].lines;
    assert_eq!(h.seqs(0), (0..=300).collect::<Vec<u64>>(), "in order: the hole went in above the newest lines");
    assert_eq!(h.core.worlds[0].seen.ranges(), &[(0, 300)]);
    assert!(lines[..5].iter().all(|l| !l.scrollback), "the cached lines");
    assert!(lines[5..300].iter().all(|l| l.scrollback), "the hole and the newest lines");
    assert!(!lines[300].scrollback, "live output");
    // A follower window's copy keeps the mark.
    assert!(h.core.follower().worlds[0].lines[5].scrollback);
    // A range the server says this client is missing is still asked for whole.
    h.msg(WsMessage::ResyncRequired { world_index: 0, from_seq: 300 });
    let id = h
        .sent()
        .into_iter()
        .find_map(|m| if let WsMessage::RequestScrollback { after_seq: Some(300), request_id, .. } = m { request_id } else { None })
        .expect("the resync's gap fill");
    h.msg(WsMessage::ScrollbackLines { world_index: 0, lines: vec![tl(301, "a"), tl(302, "b")], backfill_complete: false, clamped_by_pending: false, request_id: Some(id) });
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::RequestScrollback { after_seq: Some(302), .. })), "and keeps going until the server says it's done");
}

/// The server's unprompted replay of a resumed world (request id 0) is history too.
#[test]
fn a_resumed_worlds_replay_is_marked_as_history() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.input(Input::Closed("network".into()));
    h.advance(Duration::from_secs(3));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: "c2".into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    h.initial(vec![world_msg(0, "A", 0..5, 9)]);
    h.msg(WsMessage::ScrollbackLines { world_index: 0, lines: vec![tl(5, "five"), tl(6, "six")], backfill_complete: true, clamped_by_pending: false, request_id: Some(0) });
    let lines = &h.core.worlds[0].lines;
    assert_eq!(h.seqs(0), vec![0, 1, 2, 3, 4, 5, 6]);
    assert!(lines[5].scrollback && lines[6].scrollback && !lines[4].scrollback);
}

#[test]
fn the_world_last_shown_wins_over_the_servers_current_one() {
    let mut h = H::password();
    h.core.prefer_world(Some("B".into()));
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 0..2, 1), world_msg(1, "B", 0..2, 2)]);
    assert_eq!(h.core.current, 1);
    // A world that's gone is no preference.
    let mut h = H::password();
    h.core.prefer_world(Some("Gone".into()));
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 0..2, 1), world_msg(1, "B", 0..2, 2)]);
    assert_eq!(h.core.current, 0);
}

/// A remembered world that hasn't connected since the server started is blank and has no
/// name for the bar: a cold start opens on one that has connected instead (user report
/// 2026-11-01). A resync stays on an unconnected world the window was already showing, but
/// leaves one that has stopped being connected since (the server restarted without it).
#[test]
fn a_remembered_world_that_never_connected_is_not_where_a_start_opens() {
    let connected = |i: usize, name: &str| {
        let mut w = world_msg(i, name, 0..2, i as u64 + 1);
        w.was_connected = true;
        w
    };
    // Cold start: B remembered but never connected; the server's current world (A) has.
    let mut h = H::password();
    h.core.prefer_world(Some("B".into()));
    h.connect_and_login();
    h.initial(vec![connected(0, "A"), world_msg(1, "B", 0..2, 2)]);
    assert_eq!(h.core.current, 0, "the server's current world");
    // Neither has: the first world that has connected.
    let mut h = H::password();
    h.core.prefer_world(Some("B".into()));
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 0..2, 1), world_msg(1, "B", 0..2, 2), connected(2, "C")]);
    assert_eq!(h.core.current, 2, "the first one that has connected");
    // Nothing has connected: the remembered world stands.
    let mut h = H::password();
    h.core.prefer_world(Some("B".into()));
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 0..2, 1), world_msg(1, "B", 0..2, 2)]);
    assert_eq!(h.core.current, 1);
    // A resync while showing an unconnected world stays on it.
    h.initial(vec![connected(0, "A"), world_msg(1, "B", 0..2, 2)]);
    assert_eq!(h.core.current, 1, "the window was already showing it");
    // Showing a connected world that the server no longer has connected (it restarted
    // without it): another that has.
    let mut h = H::password();
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 0..2, 1), connected(1, "B")]);
    h.core.current = 1;
    h.initial(vec![connected(0, "A"), world_msg(1, "B", 0..2, 2)]);
    assert_eq!(h.core.current, 0);
}

#[test]
fn a_live_theme_edit_reaches_the_settings() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 1)]);
    h.msg(WsMessage::ThemeCssVarsUpdated { css_vars: String::new(), colors_json: r##"{"bg":"#000000"}"##.into() });
    assert_eq!(h.core.settings.as_ref().unwrap().theme_colors_json, r##"{"bg":"#000000"}"##);
}

#[test]
fn the_server_can_fill_the_input_and_change_the_keys() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 1)]);
    h.drain();
    h.msg(WsMessage::SetInputBuffer { text: "say hi".into(), cursor_start: false });
    assert!(h.drain().iter().any(|e| matches!(e, Effect::Event(m) if matches!(**m, WsMessage::SetInputBuffer { .. }))));
    h.msg(WsMessage::KeybindingsUpdated { bindings_json: r#"{"F3":"redraw"}"#.into(), shell_cycle_keys: None });
    assert_eq!(h.core.settings.as_ref().unwrap().keybindings_json, r#"{"F3":"redraw"}"#);
}

#[test]
fn reconnect_now_skips_the_countdown_and_only_when_closed() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 1)]);
    assert_eq!(h.core.initial_states, 1);
    // Online: nothing to do.
    let e = h.core.reconnect_now();
    assert!(!e.iter().any(|e| matches!(e, Effect::Connect)));
    h.input(Input::Closed("network".into()));
    h.drain();
    // Counting down: connects at once, not after the backoff.
    let e = h.core.reconnect_now();
    assert!(e.iter().any(|e| matches!(e, Effect::Connect)));
    assert!(matches!(h.core.status(), Status::Connecting { .. }));
    // Already connecting: not again.
    let e = h.core.reconnect_now();
    assert!(!e.iter().any(|e| matches!(e, Effect::Connect)));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: "c2".into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    h.initial(vec![world_msg(0, "A", 0..2, 1)]);
    assert_eq!(h.core.initial_states, 2, "a held command waits for this");
}

#[test]
fn a_follower_keeps_up_with_its_leader_and_shows_a_world_of_its_own() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..3, 9), world_msg(1, "B", 0..2, 9)]);
    h.drain();
    let mut f = h.core.follower();
    let _ = f.switch_world(1, h.now);
    assert_eq!((h.core.current, f.current), (0, 1), "each has its own world on screen");
    let m = data(0, 3, "three\n");
    h.msg(m.clone());
    let _ = f.handle(Input::Message(Box::new(m)), h.now);
    let texts = |c: &ClientCore| c.worlds[0].lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>();
    assert_eq!(texts(&h.core), texts(&f));
}

#[test]
fn a_gap_fill_lands_in_a_follower_as_it_does_in_its_leader() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..5, 9)]);
    let mut f = h.core.follower();
    let ten = data(0, 10, "ten\n"); // a hole, 5..9
    h.msg(ten.clone());
    let _ = f.handle(Input::Message(Box::new(ten)), h.now);
    h.sent();
    h.msg(WsMessage::ResyncRequired { world_index: 0, from_seq: 4 });
    let id = h.sent().iter().find_map(|m| if let WsMessage::RequestScrollback { request_id, .. } = m { *request_id } else { None }).expect("leader asks");
    // The follower's own requests (never sent) are numbered apart from the leader's.
    let mine = f.handle(Input::Message(Box::new(WsMessage::ResyncRequired { world_index: 0, from_seq: 4 })), h.now);
    let my_id = mine
        .iter()
        .find_map(|e| match e {
            Effect::Send(m) => match &**m {
                WsMessage::RequestScrollback { request_id, .. } => *request_id,
                _ => None,
            },
            _ => None,
        })
        .expect("follower asks too");
    assert_ne!(id, my_id);
    // The answer to the leader's request, taken on first, lands the same in both.
    let fill = WsMessage::ScrollbackLines { world_index: 0, lines: (5..10).map(|s| tl(s, "fill")).collect(), backfill_complete: false, clamped_by_pending: false, request_id: Some(id) };
    f.adopt_request(id, h.core.pending_request(id).expect("still waiting"));
    h.msg(fill.clone());
    let _ = f.handle(Input::Message(Box::new(fill)), h.now);
    assert_eq!(h.seqs(0), f.worlds[0].lines.iter().filter_map(|l| l.seq).collect::<Vec<_>>());
    assert_eq!(h.core.worlds[0].seen.frontier(), 10);
    assert_eq!(f.worlds[0].seen.frontier(), 10);
}

#[test]
fn a_connection_given_up_on_is_reported_once_there_is_one_again() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..3, 9)]);
    h.sent();
    // Nothing from the server for longer than the liveness limit: given up.
    h.advance(Duration::from_secs(80));
    assert!(h.drain().iter().any(|e| matches!(e, Effect::Disconnect)));
    h.input(Input::Closed("gone".into()));
    h.advance(Duration::from_secs(5));
    h.sent();
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    let sent = h.sent();
    assert!(
        sent.iter().any(|m| matches!(m, WsMessage::ReportClientLifecycle { event, source, .. } if event == "forceReconnect" && source == SOURCE)),
        "{sent:?}"
    );
    // Once only.
    h.input(Input::Closed("again".into()));
    h.advance(Duration::from_secs(5));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    assert!(!h.sent().iter().any(|m| matches!(m, WsMessage::ReportClientLifecycle { .. })));
}

fn mine(h: &H, w: usize) -> Vec<u64> {
    let me = h.core.display_id;
    h.core.worlds[w].lines.iter().filter(|l| l.display_id == Some(me)).filter_map(|l| l.seq).collect()
}

#[test]
fn cached_lines_are_never_guessed_new() {
    // The disk cache can't know what's new: that's the server's to say (ClaimedNew). Taken
    // as unviewed, every cached line got a ▶ the moment its world was shown.
    let mut h = H::password();
    h.core.set_cache(vec![cached("A", 9, 0..5), cached("B", 3, 0..4)]);
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 0..5, 9), world_msg(1, "B", 0..4, 3)]);
    assert_eq!(h.texts(1), vec!["cached 0", "cached 1", "cached 2", "cached 3"], "B's cached buffer stands");
    let _ = h.core.switch_world(1, h.now);
    assert!(mine(&h, 1).is_empty(), "no ▶ guessed on cached lines: {:?}", mine(&h, 1));
    // What the server grants still shows.
    h.msg(WsMessage::ClaimedNew { world_index: 1, seqs: vec![3] });
    assert_eq!(mine(&h, 1), vec![3]);
}

#[test]
fn initial_state_says_which_kept_markers_are_still_ours() {
    // A reconnect keeps this client's own lines, ▶ and all, and the server may have released
    // some while it was away. Its list is what counts: a stale marker would never clear,
    // since leaving a world releases only what the server holds.
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9), world_msg(1, "B", 0..4, 3)]);
    for l in &mut h.core.worlds[1].lines {
        l.display_id = Some(7);
    }
    let mut b = world_msg(1, "B", 0..4, 3);
    b.output_lines_ts.clear(); // the server skips a buffer the client holds
    b.own_new_seqs = Some(vec![2]);
    h.initial(vec![world_msg(0, "A", 0..2, 9), b]);
    assert_eq!(h.texts(1).len(), 4, "the kept buffer stands");
    assert_eq!(mine(&h, 1), vec![2]);
}

#[test]
fn an_older_server_leaves_kept_markers_alone() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9), world_msg(1, "B", 0..4, 3)]);
    for l in &mut h.core.worlds[1].lines {
        l.display_id = Some(7);
    }
    let mut b = world_msg(1, "B", 0..4, 3);
    b.own_new_seqs = None;
    h.initial(vec![world_msg(0, "A", 0..2, 9), b]);
    assert_eq!(mine(&h, 1), vec![0, 1, 2, 3]);
}

#[test]
fn a_second_claim_keeps_the_first_guess_until_it_is_answered() {
    let mut h = H::password();
    let mut b = world_msg(1, "B", 0..4, 3);
    for l in &mut b.output_lines_ts {
        l.viewed = false;
    }
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9), b]);
    // Into B (a guess), out, and back before the server has answered the first visit.
    let _ = h.core.switch_world(1, h.now);
    let _ = h.core.switch_world(0, h.now);
    let _ = h.core.switch_world(1, h.now);
    assert_eq!(mine(&h, 1), vec![0, 1, 2, 3], "guessed");
    // Another viewer got there first: nothing was ours. The leaving released nothing on
    // the server, so no ReleasedNew comes; this answer must take the guess back.
    h.msg(WsMessage::ClaimedNew { world_index: 1, seqs: vec![] });
    assert!(mine(&h, 1).is_empty(), "the first visit's answer withdraws the guess: {:?}", mine(&h, 1));
}

#[test]
fn a_line_without_a_seq_is_never_guessed() {
    // The server grants by seq: a guess on a line without one could never be withdrawn.
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9), world_msg(1, "B", 0..2, 3)]);
    h.msg(WsMessage::ServerData {
        archive_sourced: false,
        world_index: 1,
        data: "unnumbered\n".into(),
        is_viewed: false,
        ts: 1_000,
        from_server: true,
        seq: 0,
        end_seq: None,
        flush: false,
        gagged: false,
        highlight_colors: Vec::new(), originals: Vec::new(),
    });
    let _ = h.core.switch_world(1, h.now);
    let me = h.core.display_id;
    let unnumbered = h.core.worlds[1].lines.iter().find(|l| l.text.starts_with("unnumbered")).expect("the line");
    assert_ne!(unnumbered.display_id, Some(me));
}

#[test]
fn recent_worlds_are_the_others_by_their_last_line_newest_first() {
    let mut h = H::password();
    let mut a = world_msg(0, "A", 0..1, 9);
    let mut b = world_msg(1, "B", 0..1, 9);
    let mut c = world_msg(2, "C", 0..1, 9);
    let d = world_msg(3, "D", 0..1, 9);
    a.last_recv_secs = Some(5);
    b.last_recv_secs = Some(600);
    b.last_send_secs = Some(30); // the newer of the two counts
    c.last_recv_secs = Some(120);
    h.connect_and_login().initial(vec![a, b, c, d]);
    // A is shown, D has never had a line.
    let order: Vec<usize> = h.core.recent_worlds(Instant::now()).into_iter().map(|(i, _)| i).collect();
    assert_eq!(order, vec![1, 2]);
    // Output arriving moves a world to the front; so does sending to it.
    h.msg(data(2, 1, "news\n"));
    assert_eq!(h.core.recent_worlds(Instant::now())[0].0, 2);
    let _ = h.core.send_message(WsMessage::SendCommand { world_index: 3, command: "hi".into() });
    assert_eq!(h.core.recent_worlds(Instant::now())[0].0, 3);
}

#[test]
fn a_switch_the_server_worked_out_tells_the_server_what_is_seen() {
    // Esc-w / Esc-{ / Esc-} ask the server (CalculateNextWorld...) and switch on its answer.
    // That switch has to say so: MarkWorldSeen is what clears the world's activity on the
    // server and drops this client's ▶ in the world it left. It used to be queued and then
    // thrown away with the switch's other effects.
    for answer in [WsMessage::CalculatedWorld { index: Some(1) },
                   WsMessage::WorldSwitchResult { world_index: 1, world_name: "B".into(), pending_count: 0, paused: false }] {
        let mut h = H::password();
        h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9), world_msg(1, "B", 0..2, 9)]);
        h.effects.clear();
        h.msg(answer);
        assert_eq!(h.core.current, 1);
        let sent = h.sent();
        assert!(sent.iter().any(|m| matches!(m, WsMessage::MarkWorldSeen { world_index: 1, previous_world_index: Some(0), .. })), "{sent:?}");
        assert!(sent.iter().any(|m| matches!(m, WsMessage::RequestWorldState { world_index: 1 })), "{sent:?}");
    }
}

/// The worlds the other windows on this connection (`/window`) show go to the server as
/// `OtherViews`: once per change, never while offline, and again after the next login
/// (a new connection is a new client there). Without it a world on screen only in a
/// second window stayed unseen, and Unseen First kept sending that window back to it.
#[test]
fn the_worlds_other_windows_show_are_told_once_per_change_and_again_after_a_login() {
    let other_views = |sent: &[WsMessage]| -> Vec<Vec<usize>> {
        sent.iter().filter_map(|m| if let WsMessage::OtherViews { worlds, .. } = m { Some(worlds.clone()) } else { None }).collect()
    };
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9), world_msg(1, "B", 0..2, 9), world_msg(2, "C", 0..2, 9)]);
    h.effects.clear();
    let e = h.core.set_other_views(vec![2, 1, 2], Vec::new());
    h.keep(e);
    assert_eq!(other_views(&h.sent()), vec![vec![1, 2]], "sorted, once each");
    let e = h.core.set_other_views(vec![1, 2], Vec::new());
    h.keep(e);
    assert!(other_views(&h.sent()).is_empty(), "unchanged: nothing sent");
    // Offline: remembered, said at the next login.
    h.input(Input::Closed("network".into()));
    h.drain();
    let e = h.core.set_other_views(vec![2], Vec::new());
    h.keep(e);
    assert!(other_views(&h.sent()).is_empty(), "nothing goes out while offline");
    h.advance(Duration::from_secs(3));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: "c2".into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    h.drain();
    h.initial(vec![world_msg(0, "A", 0..2, 9), world_msg(1, "B", 0..2, 9), world_msg(2, "C", 0..2, 9)]);
    assert_eq!(other_views(&h.sent()), vec![vec![2]], "the new connection is told");
    // The last window closed: an empty list says so.
    let e = h.core.set_other_views(Vec::new(), Vec::new());
    h.keep(e);
    assert_eq!(other_views(&h.sent()), vec![Vec::<usize>::new()]);

    // A server that doesn't say it takes OtherViews never gets one: an older server
    // closes the connection on a message it can't parse.
    let mut old = H::password();
    old.connect_and_login();
    old.msg(WsMessage::InitialState {
        worlds: vec![world_msg(0, "A", 0..2, 9), world_msg(1, "B", 0..2, 9)],
        settings: settings(),
        current_world_index: 0,
        actions: Vec::new(),
        splash_lines: Vec::new(),
        server_version: "1.7.8".into(),
        server_version_detail: String::new(),
        android_app_version: String::new(),
        your_display_id: 7,
        scrollback_push: false,
        other_views: false,
        expand_line: false,
        picture_upload: false,
        history_on_demand: false,
        grep_archive: false,
        grep_live: false,
        map: false,
        resume_session: false,
        shown_through: false,
        info_report: false,
        check_action: false,
        translate: false,
        link_key: 0,
        server_id: String::new(),
        input_sync: false,
        input_sent: Vec::new(),
        input_history: Vec::new(),
        shell_worlds: true,
        web_front: false,
        server_sound: true,
        change_password: true,
        emoji_json: String::new(),
        emoji_categories_json: String::new(),
        tf_status: Vec::new(),
    });
    old.effects.clear();
    let e = old.core.set_other_views(vec![1], Vec::new());
    old.keep(e);
    assert!(other_views(&old.sent()).is_empty(), "not to a server that doesn't take it");
}

// ---- the map ----

/// The map pane's view goes to a server with the map (`InitialState.map`): an empty one at
/// every login, so the server knows this window has a pane (a `/map` an action runs comes
/// back here), then each change once; a request (`map_send`) goes out as it is. A server
/// without the map is never sent either: an older server closes the connection on a
/// message it can't parse.
#[test]
fn the_map_view_is_told_at_login_and_on_each_change_and_only_to_a_server_with_the_map() {
    use crate::map::wire::MapViewReq;
    let initial = |map: bool| WsMessage::InitialState {
        worlds: vec![world_msg(0, "A", 0..2, 9)],
        settings: settings(),
        current_world_index: 0,
        actions: Vec::new(),
        splash_lines: Vec::new(),
        server_version: String::new(),
        server_version_detail: String::new(),
        android_app_version: String::new(),
        your_display_id: 7,
        scrollback_push: false,
        other_views: true,
        expand_line: true,
        picture_upload: true,
        history_on_demand: true,
        grep_archive: false,
        grep_live: false,
        map,
        resume_session: false,
        shown_through: false,
        info_report: false,
        check_action: false,
        translate: false,
        link_key: 0,
        server_id: String::new(),
        input_sync: false,
        input_sent: Vec::new(),
        input_history: Vec::new(),
        shell_worlds: true,
        web_front: false,
        server_sound: true,
        change_password: true,
        emoji_json: String::new(),
        emoji_categories_json: String::new(),
        tf_status: Vec::new(),
    };
    let watches = |sent: &[WsMessage]| -> Vec<Vec<MapViewReq>> {
        sent.iter().filter_map(|m| if let WsMessage::MapWatch { views } = m { Some(views.clone()) } else { None }).collect()
    };
    let mut h = H::password();
    h.connect_and_login();
    h.drain();
    h.msg(initial(true));
    assert_eq!(watches(&h.sent()), vec![Vec::<MapViewReq>::new()], "an empty view at login");
    let view = vec![MapViewReq { world_index: 0, area: None, level: None }];
    let e = h.core.map_watch(view.clone());
    h.keep(e);
    assert_eq!(watches(&h.sent()), vec![view.clone()], "the pane opened");
    let e = h.core.map_watch(view.clone());
    h.keep(e);
    assert!(watches(&h.sent()).is_empty(), "unchanged: nothing sent");
    let e = h.core.map_send(WsMessage::MapStop { world_index: 0 });
    h.keep(e);
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::MapStop { world_index: 0 })));

    let mut old = H::password();
    old.connect_and_login();
    old.drain();
    old.msg(initial(false));
    assert!(watches(&old.sent()).is_empty());
    let e = old.core.map_watch(view);
    old.keep(e);
    let e = old.core.map_send(WsMessage::MapStop { world_index: 0 });
    old.keep(e);
    let sent = old.sent();
    assert!(watches(&sent).is_empty() && !sent.iter().any(|m| matches!(m, WsMessage::MapStop { .. })), "{sent:?}");
}

// ---- /version ----

/// `/version` in a GUI attached to another Clay: this GUI's build, then the server's from
/// its `InitialState`, aligned (user ruling 2026-10-19); a server from before the detail
/// gives its version number; offline, this GUI's own line alone.
#[test]
fn version_names_this_gui_and_the_server() {
    let mut h = H::password();
    h.connect_and_login();
    h.msg(WsMessage::InitialState {
        worlds: vec![world_msg(0, "A", 0..2, 9)],
        settings: settings(),
        current_world_index: 0,
        actions: Vec::new(),
        splash_lines: Vec::new(),
        server_version: "1.7.10".into(),
        server_version_detail: "v1.7.10 (build 26/10/17 23:58-1d4a8b0a) [linux/x86_64]".into(),
        android_app_version: String::new(),
        your_display_id: 7,
        scrollback_push: false,
        other_views: true,
        expand_line: true,
        picture_upload: true,
        history_on_demand: true,
        grep_archive: false,
        grep_live: false,
        map: false,
        resume_session: false,
        shown_through: false,
        info_report: false,
        check_action: false,
        translate: false,
        link_key: 0,
        server_id: String::new(),
        input_sync: false,
        input_sent: Vec::new(),
        input_history: Vec::new(),
        shell_worlds: true,
        web_front: false,
        server_sound: true,
        change_password: true,
        emoji_json: String::new(),
        emoji_categories_json: String::new(),
        tf_status: Vec::new(),
    });
    let e = h.core.version_lines();
    h.keep(e);
    let texts = h.texts(0);
    assert_eq!(texts[texts.len() - 2..], [
        format!("Clay: Local  {}", crate::version_detail()),
        "      Remote v1.7.10 (build 26/10/17 23:58-1d4a8b0a) [linux/x86_64]".to_string(),
    ]);

    let mut old = H::password();
    old.connect_and_login();
    old.msg(WsMessage::InitialState {
        worlds: vec![world_msg(0, "A", 0..2, 9)],
        settings: settings(),
        current_world_index: 0,
        actions: Vec::new(),
        splash_lines: Vec::new(),
        server_version: "1.7.8".into(),
        server_version_detail: String::new(),
        android_app_version: String::new(),
        your_display_id: 7,
        scrollback_push: false,
        other_views: true,
        expand_line: true,
        picture_upload: true,
        history_on_demand: true,
        grep_archive: false,
        grep_live: false,
        map: false,
        resume_session: false,
        shown_through: false,
        info_report: false,
        check_action: false,
        translate: false,
        link_key: 0,
        server_id: String::new(),
        input_sync: false,
        input_sent: Vec::new(),
        input_history: Vec::new(),
        shell_worlds: true,
        web_front: false,
        server_sound: true,
        change_password: true,
        emoji_json: String::new(),
        emoji_categories_json: String::new(),
        tf_status: Vec::new(),
    });
    let e = old.core.version_lines();
    old.keep(e);
    assert_eq!(old.texts(0).last().unwrap(), "      Remote v1.7.8");

    old.input(Input::Closed("network".into()));
    let before = old.texts(0).len();
    let e = old.core.version_lines();
    old.keep(e);
    assert_eq!(old.texts(0)[before..], [crate::get_version_string()], "offline: this GUI's line alone");
}

// ---- the telnet echo mask ----

/// A password prompt's echo mask (the server's `EchoMaskChanged{true}`) ends with the
/// connection: `WorldDisconnected` clears it here, beside the server's own
/// `EchoMaskChanged{false}`, so nothing typed into the next connection shows as `*`.
#[test]
fn a_disconnect_ends_the_echo_mask() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9)]);
    h.msg(WsMessage::EchoMaskChanged { world_index: 0, masked: true });
    assert!(h.core.worlds[0].echo_masked, "precondition: the mask was taken");
    h.msg(WsMessage::WorldDisconnected { world_index: 0 });
    assert!(!h.core.worlds[0].echo_masked, "the mask ends with the connection");
    assert!(!h.core.worlds[0].connected);
}

/// The prompt ends with the connection too (the server puts it in the output as a line), as
/// it does when another interface answers it (an empty `PromptUpdate`, user report
/// 2026-12-16: a GUI kept "Password:" the phone had answered).
#[test]
fn a_disconnect_or_an_answer_elsewhere_ends_the_prompt() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..2, 9)]);
    h.msg(WsMessage::PromptUpdate { world_index: 0, prompt: "Password: ".into() });
    assert_eq!(h.core.worlds[0].prompt, "Password: ");
    h.msg(WsMessage::PromptUpdate { world_index: 0, prompt: String::new() });
    assert!(h.core.worlds[0].prompt.is_empty(), "answered on another interface");
    h.msg(WsMessage::PromptUpdate { world_index: 0, prompt: "Password: ".into() });
    h.msg(WsMessage::WorldDisconnected { world_index: 0 });
    assert!(h.core.worlds[0].prompt.is_empty(), "the prompt ends with the connection");
}

// ---- On-demand history (RequestHistory / HistoryLines) ----

fn archive_line(i: i64) -> crate::websocket::ArchiveLine {
    crate::websocket::ArchiveLine { text: format!("old {i}"), ts_ms: 500_000 + i, wseq: Some(40 + i), gagged: false, original: None }
}

/// The RequestHistory sent since the last look, if any.
fn history_request(h: &mut H) -> Option<(u64, Option<u64>, Option<crate::websocket::ArchiveCursor>)> {
    h.sent().into_iter().find_map(|m| match m {
        WsMessage::RequestHistory { request_id, before_seq, archive_before, .. } => Some((request_id, before_seq, archive_before)),
        _ => None,
    })
}

#[test]
fn scrolling_past_the_top_asks_for_history_memory_then_the_archive() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 100..110, 9)]);
    h.sent();
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    let (id, before_seq, archive_before) = history_request(&mut h).expect("a RequestHistory");
    assert_eq!((before_seq, archive_before), (Some(100), None), "from the oldest live line");
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    assert!(history_request(&mut h).is_none(), "one request at a time");

    // Memory's last lines and the archive below them.
    let live: Vec<TimestampedLine> = (95..100).map(|s| tl(s, &format!("line {s}"))).collect();
    let archive: Vec<_> = (0..3).map(archive_line).collect();
    h.msg(WsMessage::HistoryLines { world_index: 0, request_id: id, before_seq, archive_before, lines: live, archive, done: false });
    let w = &h.core.worlds[0];
    assert_eq!(h.texts(0)[..9], ["old 0", "old 1", "old 2", "line 95", "line 96", "line 97", "line 98", "line 99", "line 100"]);
    assert!(w.lines[..3].iter().all(|l| l.from_archive && l.seq.is_none() && l.archive.is_some()), "archive lines carry no seq");
    assert_eq!(w.seen.frontier(), 109, "older lines don't move the frontier");

    // The next one goes on from the oldest archive line; then nothing older.
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    let (id, before_seq, archive_before) = history_request(&mut h).expect("a second RequestHistory");
    assert_eq!(before_seq, None);
    assert_eq!(archive_before, Some(crate::websocket::ArchiveCursor { wseq: Some(40), ts_ms: 500_000 }));
    h.msg(WsMessage::HistoryLines { world_index: 0, request_id: id, before_seq, archive_before, lines: Vec::new(), archive: vec![archive_line(-1)], done: true });
    assert_eq!(h.texts(0)[0], "old -1");
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    assert!(history_request(&mut h).is_none(), "done: nothing older exists");
}

#[test]
fn a_history_reply_that_no_longer_fits_the_buffer_is_dropped() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 100..110, 9)]);
    h.sent();
    // Another window's answer (no request of ours), from where this buffer doesn't begin.
    h.msg(WsMessage::HistoryLines { world_index: 0, request_id: 77, before_seq: Some(50), archive_before: None,
        lines: vec![tl(40, "elsewhere")], archive: vec![archive_line(0)], done: false });
    assert_eq!(h.seqs(0), (100..110).collect::<Vec<_>>());
    // One that does fit applies in every window, asked or not.
    h.msg(WsMessage::HistoryLines { world_index: 0, request_id: 78, before_seq: Some(100), archive_before: None,
        lines: vec![tl(99, "line 99")], archive: Vec::new(), done: false });
    assert_eq!(h.seqs(0)[0], 99);
}

#[test]
fn no_history_request_to_a_server_that_doesnt_take_it() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 100..110, 9)]);
    h.sent();
    h.core.server_history_on_demand = false;
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    assert!(history_request(&mut h).is_none());
}

#[test]
fn archive_lines_survive_a_reconnect_and_stay_out_of_the_cache() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 100..110, 9)]);
    h.sent();
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    let (id, before_seq, archive_before) = history_request(&mut h).expect("a RequestHistory");
    h.msg(WsMessage::HistoryLines { world_index: 0, request_id: id, before_seq, archive_before,
        lines: Vec::new(), archive: (0..3).map(archive_line).collect(), done: false });
    assert!(h.core.cache_snapshot().iter().all(|w| w.lines.iter().all(|l| !l.text.starts_with("old "))), "never cached");
    // A reconnect to the same epoch keeps the buffer, archive lines and all.
    h.input(Input::Closed("blip".into()));
    h.advance(Duration::from_secs(3));
    h.input(Input::Opened);
    h.msg(WsMessage::ServerHello { multiuser_mode: false, challenge: "c2".into(), peer_login: false, login2: None });
    h.msg(WsMessage::AuthResponse { success: true, error: None, username: None, multiuser_mode: false, login2_proof: None });
    h.initial(vec![world_msg(0, "A", 108..112, 9)]);
    assert_eq!(h.texts(0)[..4], ["old 0", "old 1", "old 2", "line 100"]);
    assert_eq!(h.core.worlds[0].history_position().0, (None, Some(crate::websocket::ArchiveCursor { wseq: Some(40), ts_ms: 500_000 })));
    // A gap fill's lines go below the archive, never above it.
    assert_eq!(h.seqs(0).last(), Some(&111));
}

/// A pause is the server's word for this connection (user report 2026-11-04: the GUI kept
/// its PAUSED badge after the server reloaded, though it was used): any use asks once to
/// resume, and a login starts unpaused. A server that doesn't take `ResumeSession` is
/// never sent one (it would close the connection).
#[test]
fn a_paused_session_asks_once_to_resume_and_a_login_takes_the_badge_down() {
    let resumes = |sent: &[WsMessage]| sent.iter().filter(|m| matches!(m, WsMessage::ResumeSession)).count();
    let mut h = H::password();
    h.connect_and_login();
    // Its program, so another GUI on this machine (the same uid) is another interface.
    let sent = h.sent();
    assert!(matches!(auth_request(&sent), WsMessage::AuthRequest { instance_id, .. } if instance_id == crate::util::process_instance_id()));
    h.initial(vec![world_msg(0, "A", 0..2, 9)]);
    h.drain();
    let e = h.core.user_active();
    h.keep(e);
    assert_eq!(resumes(&h.sent()), 0, "not paused: nothing to ask");
    h.msg(WsMessage::PausedState { paused: true });
    assert!(h.core.paused);
    for _ in 0..3 {
        let e = h.core.user_active();
        h.keep(e);
    }
    assert_eq!(resumes(&h.sent()), 1, "once per pause");
    h.msg(WsMessage::PausedState { paused: false });
    assert!(!h.core.paused);
    h.msg(WsMessage::PausedState { paused: true });
    let e = h.core.user_active();
    h.keep(e);
    assert_eq!(resumes(&h.sent()), 1, "a new pause asks again");
    // Connected again (the server reloaded): the new connection isn't paused.
    h.initial(vec![world_msg(0, "A", 0..2, 9)]);
    assert!(!h.core.paused, "a login starts unpaused");

    let mut old = H::password();
    old.connect_and_login();
    old.msg(WsMessage::InitialState {
        worlds: vec![world_msg(0, "A", 0..2, 9)],
        settings: settings(),
        current_world_index: 0,
        actions: Vec::new(),
        splash_lines: Vec::new(),
        server_version: String::new(),
        server_version_detail: String::new(),
        android_app_version: String::new(),
        your_display_id: 7,
        scrollback_push: false,
        other_views: true,
        expand_line: true,
        picture_upload: true,
        history_on_demand: true,
        grep_archive: false,
        grep_live: false,
        map: false,
        resume_session: false,
        shown_through: false,
        info_report: false,
        check_action: false,
        translate: false,
        link_key: 0,
        server_id: String::new(),
        input_sync: false,
        input_sent: Vec::new(),
        input_history: Vec::new(),
        shell_worlds: true,
        web_front: false,
        server_sound: true,
        change_password: true,
        emoji_json: String::new(),
        emoji_categories_json: String::new(),
        tf_status: Vec::new(),
    });
    old.msg(WsMessage::PausedState { paused: true });
    old.drain();
    let e = old.core.user_active();
    old.keep(e);
    assert_eq!(resumes(&old.sent()), 0, "an older server is never sent it");
    assert!(old.core.paused, "and its badge shows until it says otherwise");
}

/// `/info`: the server says it answers `RequestInfo`, and the core asks for the world named,
/// or the one shown.
#[test]
fn info_is_asked_of_a_server_that_answers_it() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "A", 0..1, 9), world_msg(1, "B", 0..1, 9)]);
    assert!(h.core.server_info_report);
    h.sent();
    let e = h.core.request_info(Some(1));
    h.keep(e);
    assert!(matches!(h.sent().as_slice(), [WsMessage::RequestInfo { world_index: Some(1) }]));
    let e = h.core.request_info(None);
    h.keep(e);
    assert!(matches!(h.sent().as_slice(), [WsMessage::RequestInfo { world_index: Some(0) }]));
}

// ---- the buffer cap (World::trim) ----

/// `n` lines from seq `from`, 100 to a message, as the server batches a read.
fn feed(h: &mut H, world: usize, from: u64, n: u64) {
    let mut seq = from;
    while seq < from + n {
        let count = (from + n - seq).min(100);
        let text: String = (seq..seq + count).map(|s| format!("l{s}\n")).collect();
        h.msg(data(world, seq, &text));
        seq += count;
    }
}

/// Past the cap the oldest lines go: the newest are kept, every delivered seq stays
/// recorded, history starts at the oldest kept line and can be asked for again.
#[test]
fn the_buffer_keeps_the_newest_lines_once_past_the_cap() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "a", 0..10, 1)]);
    h.sent();
    let total = (MAX_LINES + TRIM_SLACK + 1) as u64;
    feed(&mut h, 0, 10, total - 10);
    let w = &h.core.worlds[0];
    assert_eq!(w.lines.len(), MAX_LINES);
    let oldest_kept = total - MAX_LINES as u64;
    assert_eq!(w.lines.first().and_then(|l| l.seq), Some(oldest_kept));
    assert_eq!(w.lines.last().and_then(|l| l.seq), Some(total - 1));
    assert_eq!(w.seen.ranges(), &[(0, total - 1)], "every delivered seq stays recorded");
    assert_eq!(w.history_position().0, (Some(oldest_kept), None));
    assert!(w.history_more());
    assert!(h.core.cache_snapshot()[0].lines.len() < MAX_LINES, "the disk cache keeps its own, smaller, slice");
    // Asked for history now, the request names the oldest kept line.
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    assert!(matches!(h.sent().as_slice(), [WsMessage::RequestHistory { before_seq: Some(s), archive_before: None, .. }] if *s == oldest_kept));
}

/// A world the user has scrolled back in is never trimmed under them; once the view
/// follows the bottom again, the next line that comes trims it.
#[test]
fn a_world_the_user_has_scrolled_back_is_never_trimmed() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "a", 0..10, 1)]);
    h.core.set_pinned(&[0]);
    let total = (MAX_LINES + TRIM_SLACK + 1) as u64;
    feed(&mut h, 0, 10, total - 10);
    assert_eq!(h.core.worlds[0].lines.len(), total as usize);
    h.core.set_pinned(&[]);
    h.msg(data(0, total, "one more\n"));
    assert_eq!(h.core.worlds[0].lines.len(), MAX_LINES);
    assert_eq!(h.core.worlds[0].lines.last().map(|l| l.text.as_str()), Some("one more"));
}

/// A hole in the delivered seqs below the kept lines is closed by the trim - a gap fill
/// for lines this client would only drop again is never asked for - while a late copy
/// of a dropped line is still a duplicate.
#[test]
fn a_hole_below_the_kept_lines_is_closed_and_never_asked_for() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "a", 0..10, 1)]);
    h.sent();
    // Seqs 10..20 never arrive, then everything past them.
    let total = (MAX_LINES + TRIM_SLACK + 30) as u64;
    feed(&mut h, 0, 20, total - 20);
    let w = &h.core.worlds[0];
    assert_eq!(w.lines.len(), MAX_LINES);
    assert_eq!(w.seen.ranges(), &[(0, total - 1)], "the hole below the kept lines is closed");
    assert!(w.seen.oldest_hole().is_none());
    // Nothing asks the server to fill it.
    h.advance(Duration::from_secs(3));
    assert!(!h.sent().iter().any(|m| matches!(m, WsMessage::RequestScrollback { .. })), "no gap fill for dropped lines");
    // A late copy of a seq that was never held but is recorded: a duplicate, not a line.
    h.msg(data(0, 15, "late\n"));
    assert!(matches!(h.sent().as_slice(), [WsMessage::ReportDuplicate { line_seq: 15, .. }]));
    assert_eq!(h.core.worlds[0].lines.len(), MAX_LINES);
}

/// Archive lines read on demand sit at the front, kept while the user is reading them
/// (the view is scrolled back) and the first to go once it isn't; history then starts
/// at the oldest kept live line again.
#[test]
fn archive_lines_go_first_and_only_when_unpinned() {
    let mut h = H::password();
    h.connect_and_login().initial(vec![world_msg(0, "a", 0..10, 1)]);
    h.sent();
    h.core.set_pinned(&[0]);
    let e = h.core.request_history(0, h.now);
    h.keep(e);
    let id = match h.sent().as_slice() {
        [WsMessage::RequestHistory { request_id, before_seq: Some(0), .. }] => *request_id,
        other => panic!("a history request, not {other:?}"),
    };
    let archive = (0..3)
        .map(|k| crate::websocket::ArchiveLine { text: format!("old {k}"), ts_ms: 1000 + k, wseq: Some(k), gagged: false, original: None })
        .collect();
    h.msg(WsMessage::HistoryLines { world_index: 0, request_id: id, before_seq: Some(0), archive_before: None, lines: Vec::new(), archive, done: false });
    assert_eq!(h.texts(0)[..3], ["old 0", "old 1", "old 2"]);
    let total = (MAX_LINES + TRIM_SLACK + 1) as u64;
    feed(&mut h, 0, 10, total - 10);
    let w = &h.core.worlds[0];
    assert_eq!(w.lines.len(), total as usize + 3, "pinned: nothing trimmed, the archive lines included");
    assert!(w.lines[0].archive.is_some());
    h.core.set_pinned(&[]);
    h.msg(data(0, total, "one more\n"));
    let w = &h.core.worlds[0];
    assert_eq!(w.lines.len(), MAX_LINES);
    assert!(w.lines[0].archive.is_none(), "the archive lead went first");
    assert_eq!(w.history_position().0, (Some(total + 1 - MAX_LINES as u64), None));
}

/// A connect attempt in flight (main.rs `World::connecting`): the native core reads it
/// from the world's settings, at a connect and when the server changes it, and lets it go
/// at `WorldConnected` or `WorldDisconnected` whatever order the settings come in; an
/// older server's missing field is never pending.
#[test]
fn a_world_still_connecting_is_known_until_the_attempt_ends() {
    let mut t = H::password();
    t.connect_and_login();
    let mut worlds = vec![world_msg(0, "a", 0..1, 7), world_msg(1, "down", 0..1, 7)];
    worlds[1].connected = false;
    worlds[1].settings.connecting = true;
    t.initial(worlds);
    assert!(t.core.worlds[1].connecting() && !t.core.worlds[0].connecting());
    t.msg(WsMessage::WorldConnected { world_index: 1, name: "down".into(), secure: false });
    assert!(!t.core.worlds[1].connecting(), "connected: no longer pending");
    t.msg(WsMessage::WorldDisconnected { world_index: 1 });
    let mut settings = world_msg(1, "down", 0..1, 7).settings;
    settings.connecting = true;
    t.msg(WsMessage::WorldSettingsUpdated { world_index: 1, settings: settings.clone(), name: "down".into() });
    assert!(t.core.worlds[1].connecting(), "a new attempt");
    settings.connecting = false;
    t.msg(WsMessage::WorldSettingsUpdated { world_index: 1, settings, name: "down".into() });
    assert!(!t.core.worlds[1].connecting(), "the server ended it");
    let older: crate::websocket::WorldSettingsMsg = serde_json::from_value(serde_json::json!({
        "hostname": "", "port": "", "user": "", "password": "", "use_ssl": false, "log_enabled": false,
        "encoding": "utf8", "auto_connect_type": "Connect", "keep_alive_type": "NOP", "keep_alive_cmd": "",
        "gmcp_packages": "", "has_password": false, "auto_reconnect_secs": "0", "has_notes": false,
    })).expect("an older server's settings");
    assert!(!older.connecting, "a server before it: never pending");
}

/// A rename reaches the window (what it keeps by name goes along), and only a rename does;
/// a new world with the old name is another world.
#[test]
fn a_renamed_world_is_followed_by_name() {
    let mut t = H::password();
    t.connect_and_login();
    t.initial(vec![world_msg(0, "Gom", 0..1, 7), world_msg(1, "b", 0..1, 7)]);
    let settings = world_msg(0, "Gom", 0..1, 7).settings;
    t.msg(WsMessage::WorldSettingsUpdated { world_index: 0, settings: settings.clone(), name: "Gom".into() });
    assert!(t.core.take_renames().is_empty(), "a save under the same name is no rename");
    t.msg(WsMessage::WorldSettingsUpdated { world_index: 0, settings, name: "Gom-God".into() });
    assert_eq!(t.core.take_renames(), [("Gom".to_string(), "Gom-God".to_string())]);
    assert!(t.core.take_renames().is_empty(), "told once");
    assert_eq!(t.core.worlds[0].name, "Gom-God");
}

/// `/pause -w` (main.rs `World::activity_paused`): the native core reads it from the
/// world's settings, at a connect and when the server changes it, and a paused world's
/// text asks for no Taskbar Alert; an older server's missing field pauses nothing.
#[test]
fn a_paused_world_is_known_and_asks_for_no_alert() {
    let mut t = H::password();
    t.connect_and_login();
    let mut worlds = vec![world_msg(0, "a", 0..1, 7), world_msg(1, "busy", 0..1, 7)];
    worlds[1].settings.activity_paused = true;
    t.initial(worlds);
    assert!(t.core.worlds[1].activity_paused() && !t.core.worlds[0].activity_paused());
    t.msg(data(1, 5, "chatter\n"));
    assert!(!t.core.take_live_text(), "a paused world's text is no alert");
    t.msg(WsMessage::PendingLinesUpdate { world_index: 1, count: 5 });
    assert!(!t.core.take_live_text());
    let mut settings = world_msg(1, "busy", 0..1, 7).settings;
    settings.activity_paused = false;
    t.msg(WsMessage::WorldSettingsUpdated { world_index: 1, settings, name: "busy".into() });
    assert!(!t.core.worlds[1].activity_paused(), "the server ended it");
    t.msg(data(1, 6, "news\n"));
    assert!(t.core.take_live_text());
}

/// A shell world with Hide on (main.rs `World::is_hidden`): the native core reads it from
/// the server's settings and its connected-world keys pass it by; another type's Hide, or
/// an older server's missing field, hides nothing.
#[test]
fn a_hidden_shell_world_is_passed_by_and_known_as_hidden() {
    let mut worlds: Vec<WorldStateMsg> = ["alpha", "term", "zulu"].iter().enumerate().map(|(i, n)| world_msg(i, n, 0..1, 1)).collect();
    for w in &mut worlds {
        w.connected = true;
    }
    worlds[1].settings.world_type = "shell".into();
    worlds[1].settings.hidden = Some(true);
    worlds[2].settings.hidden = Some(true);
    let mut h = H::password();
    h.connect_and_login().initial(worlds);
    assert!(h.core.worlds[1].is_hidden());
    assert!(!h.core.worlds[2].is_hidden(), "Hide is a shell world's only");
    for _ in 0..4 {
        let now = h.now;
        let fx = h.core.cycle_connected(1, now);
        h.keep(fx);
        assert_ne!(h.core.current, 1, "the connected-world keys pass it by");
    }
    let mut older = world_msg(0, "term", 0..1, 1);
    older.settings.world_type = "shell".into();
    older.settings.hidden = None;
    let mut h = H::password();
    h.connect_and_login().initial(vec![older]);
    assert!(!h.core.worlds[0].is_hidden(), "a server before Hide hides nothing");
}

/// A shell world with Hide Input (main.rs `App::hides_input`): the native core reads it from
/// the server's settings, and only while the shell is live - an exited one gives the input
/// back so `/connect` can be typed. Not a MUD world's, and a server before it hides nothing.
#[test]
fn hide_input_is_a_live_shell_worlds_only() {
    let mut worlds: Vec<WorldStateMsg> = ["alpha", "term"].iter().enumerate().map(|(i, n)| world_msg(i, n, 0..1, 1)).collect();
    worlds[0].settings.hide_input = Some(true);
    worlds[1].settings.world_type = "shell".into();
    worlds[1].settings.hide_input = Some(true);
    let mut h = H::password();
    h.connect_and_login().initial(worlds);
    assert!(!h.core.worlds[0].hides_input(), "Hide Input is a shell world's only");
    assert!(!h.core.worlds[1].hides_input(), "no screen yet: not running, the input shows");
    h.core.worlds[1].shell = Some(crate::shell::ShellScreen::new(80, 24));
    assert!(h.core.worlds[1].hides_input());
    h.core.current = 1;
    assert!(h.core.current_hides_input());
    h.core.current = 0;
    assert!(!h.core.current_hides_input(), "only the world on screen counts");
    h.core.current = 1;
    h.core.worlds[1].shell.as_mut().unwrap().set_exited();
    assert!(!h.core.current_hides_input(), "an exited shell gives the input back");

    let mut older = world_msg(0, "term", 0..1, 1);
    older.settings.world_type = "shell".into();
    older.settings.hide_input = None;
    let mut h = H::password();
    h.connect_and_login().initial(vec![older]);
    h.core.worlds[0].shell = Some(crate::shell::ShellScreen::new(80, 24));
    assert!(!h.core.worlds[0].hides_input(), "a server before Hide Input hides nothing");
}

/// The game's links (src/linkmark.rs): the server's key is kept for the styling, a link's
/// command goes as `LinkSend` only to a server that marks links (one that doesn't know the
/// message closes the connection on it), and this client says it has a link mode of its
/// own, so a `/links` the server runs comes back to it.
#[test]
fn a_links_command_goes_only_to_a_server_that_marks_links() {
    let link_sends = |sent: Vec<WsMessage>| -> Vec<(usize, String)> {
        sent.into_iter().filter_map(|m| if let WsMessage::LinkSend { world_index, command } = m { Some((world_index, command)) } else { None }).collect()
    };
    // A server before links: `link_key` 0.
    let mut old = H::password();
    old.connect_and_login().initial(vec![world_msg(0, "Mini", 0..2, 1)]);
    assert_eq!(old.core.server_link_key, 0);
    old.sent();
    let e = old.core.link_send(0, "goto #4".into());
    old.keep(e);
    assert!(link_sends(old.sent()).is_empty(), "never to a server that would not know it");

    // A real one: its InitialState carries the key its marks are written with.
    let mut app = crate::App::new();
    app.worlds = vec![crate::World::new("Mini")];
    let state = app.build_initial_state(7);
    let WsMessage::InitialState { link_key, .. } = &state else { panic!("InitialState") };
    let key = *link_key;
    assert_ne!(key, 0);
    let mut h = H::password();
    h.connect_and_login().msg(state);
    assert_eq!(h.core.server_link_key, key);
    let e = h.core.set_view(24, 80);
    h.keep(e);
    assert!(
        h.sent().iter().any(|m| matches!(m, WsMessage::UpdateViewState { links: true, splits: true, .. })),
        "it has a link mode of its own"
    );
    let e = h.core.link_send(0, "goto #4".into());
    h.keep(e);
    assert_eq!(link_sends(h.sent()), vec![(0, "goto #4".to_string())], "the command as the link has it");
    // A follower (a /window) has the leader's key from the moment it opens.
    assert_eq!(h.core.follower().server_link_key, key);
}

/// More-mode kept in step by position (user report 2026-11-29): another interface's
/// `ShownThrough`, and a release's `through_seq`, reach the window; the window's own goes
/// only to a server that takes it (an older one would answer an unknown message).
#[test]
fn shown_through_reaches_the_window_and_goes_only_to_a_server_that_takes_it() {
    let mut h = H::password();
    h.connect_and_login();
    h.initial(vec![world_msg(0, "A", 0..2, 9)]);
    h.drain();
    h.msg(WsMessage::ShownThrough { world_index: 0, seq: 5 });
    h.msg(WsMessage::PendingReleased { world_index: 0, count: 2, through_seq: Some(6) });
    let events: Vec<WsMessage> = h.drain().into_iter().filter_map(|e| if let Effect::Event(m) = e { Some(*m) } else { None }).collect();
    assert!(events.iter().any(|m| matches!(m, WsMessage::ShownThrough { world_index: 0, seq: 5 })), "{events:?}");
    assert!(events.iter().any(|m| matches!(m, WsMessage::PendingReleased { world_index: 0, count: 2, through_seq: Some(6) })), "{events:?}");
    let e = h.core.shown_through(0, 8);
    h.keep(e);
    assert!(matches!(h.sent().as_slice(), [WsMessage::ShownThrough { world_index: 0, seq: 8 }]));

    let mut old = H::password();
    old.connect_and_login();
    old.msg(WsMessage::InitialState {
        worlds: vec![world_msg(0, "A", 0..2, 9)],
        settings: settings(),
        current_world_index: 0,
        actions: Vec::new(),
        splash_lines: Vec::new(),
        server_version: String::new(),
        server_version_detail: String::new(),
        android_app_version: String::new(),
        your_display_id: 7,
        scrollback_push: false,
        other_views: true,
        expand_line: true,
        picture_upload: true,
        history_on_demand: true,
        grep_archive: false,
        grep_live: false,
        map: false,
        resume_session: false,
        shown_through: false,
        info_report: false,
        check_action: false,
        translate: false,
        link_key: 0,
        server_id: String::new(),
        input_sync: false,
        input_sent: Vec::new(),
        input_history: Vec::new(),
        shell_worlds: true,
        web_front: false,
        server_sound: true,
        change_password: true,
        emoji_json: String::new(),
        emoji_categories_json: String::new(),
        tf_status: Vec::new(),
    });
    old.drain();
    let e = old.core.shown_through(0, 8);
    old.keep(e);
    assert!(old.sent().is_empty(), "an older server is never sent one");
}

/// The shared input area (user request 2026-11-30). A server that keeps one hands each
/// window its lines and history to take as its own (`Effect::InputArea`), and the window's
/// view state says it takes them. A line it enters is reported only to such a server and
/// only while online; its own coming back is skipped (another window of the connection
/// typed it, or this one), anyone else's is handed to the GUI.
#[test]
fn the_shared_input_area_comes_in_and_goes_out() {
    let mut app = crate::App::new();
    app.worlds = vec![crate::World::new("Mini")];
    app.input_log.extend(["look".to_string(), String::new()]);
    app.input.history = vec!["north".to_string(), "look".to_string()];
    let state = app.build_initial_state(7);
    let mut h = H::password();
    h.connect_and_login().msg(state);
    assert!(h.core.server_input_sync);
    let adopted = h.drain().into_iter().find_map(|e| if let Effect::InputArea { sent, history } = e { Some((sent, history)) } else { None });
    assert_eq!(adopted, Some((vec!["look".to_string(), String::new()], vec!["north".to_string(), "look".to_string()])));
    let e = h.core.set_view(24, 80);
    h.keep(e);
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::UpdateViewState { input_sync: true, .. })), "says it takes them");

    // Out: this window's line, with its origin.
    let e = h.core.report_input_line("say hi".into(), Some("say hi".into()));
    h.keep(e);
    let origin = h.core.input_origin.clone();
    assert!(h.sent().iter().any(|m| matches!(m, WsMessage::InputEntered { origin: o, kept, history } if *o == origin && kept == "say hi" && history.as_deref() == Some("say hi"))));

    // In: its own is skipped, another's handed on.
    h.msg(WsMessage::InputEntered { origin: origin.clone(), kept: "say hi".into(), history: Some("say hi".into()) });
    assert!(!h.drain().iter().any(|e| matches!(e, Effect::Event(m) if matches!(**m, WsMessage::InputEntered { .. }))));
    h.msg(WsMessage::InputEntered { origin: "web-x".into(), kept: "west".into(), history: Some("west".into()) });
    assert!(h.drain().iter().any(|e| matches!(e, Effect::Event(m) if matches!(&**m, WsMessage::InputEntered { kept, .. } if kept == "west"))));

    // Two windows of one process are two origins.
    assert_ne!(H::password().core.input_origin, origin);

    // A server before the shared input area: nothing to adopt, nothing reported.
    let mut old = H::password();
    old.connect_and_login().initial(vec![world_msg(0, "Mini", 0..2, 1)]);
    assert!(!old.drain().iter().any(|e| matches!(e, Effect::InputArea { .. })));
    let e = old.core.report_input_line("say hi".into(), None);
    old.keep(e);
    assert!(!old.sent().iter().any(|m| matches!(m, WsMessage::InputEntered { .. })));
}

/// A world still on its splash: what Clay has said in it since the splash's own lines is
/// what the window draws under its picture (`World::splash_notices`). The picture alone
/// hid them, so a connection that was refused looked like a button that did nothing.
#[test]
fn a_splash_worlds_notices_are_what_clay_said_since() {
    // The world as the real server sends it while its splash shows.
    let mut app = crate::App::new();
    app.worlds.clear();
    app.ensure_has_world();
    let WsMessage::InitialState { worlds, .. } = app.build_initial_state(0) else { panic!("InitialState") };
    assert!(worlds[0].showing_splash);
    assert_eq!(worlds[0].output_lines_ts.len(), crate::SPLASH_LINES);
    let mut h = H::password();
    h.connect_and_login().initial(worlds);
    let notices = |h: &H| h.core.current_world().expect("a world").splash_notices().into_iter().map(str::to_string).collect::<Vec<_>>();
    assert!(h.core.current_world().unwrap().showing_splash);
    assert!(notices(&h).is_empty(), "the splash's own lines are not notices");

    // Unnumbered, as the server's "Connecting to..." comes; numbered, as a failure's line.
    let said = |text: &str, seq: u64| WsMessage::ServerData {
        world_index: 0,
        data: format!("{text}\n"),
        is_viewed: true,
        ts: 1_000,
        from_server: false,
        seq,
        end_seq: (seq > 0).then_some(seq),
        flush: false,
        gagged: false,
        archive_sourced: false,
        highlight_colors: Vec::new(),
        originals: Vec::new(),
    };
    let next = crate::SPLASH_LINES as u64;
    h.msg(said("Connecting to 127.0.0.1:1...", 0));
    h.msg(said("Connection failed: Connection refused", next));
    assert!(h.core.current_world().unwrap().showing_splash, "nothing from the game yet: still the splash");
    assert_eq!(notices(&h), ["Connecting to 127.0.0.1:1...", "Connection failed: Connection refused"]);

    // A blank line and a line of colour codes are not drawn, here or anywhere.
    h.msg(said("", next + 1));
    h.msg(said("\x1b[0;36m \x1b[1m", next + 2));
    assert_eq!(notices(&h).len(), 2);

    // Only the newest few fit under the picture.
    for i in 0..10 {
        h.msg(said(&format!("note {i}"), next + 3 + i));
    }
    let shown = notices(&h);
    assert_eq!(shown.len(), crate::SPLASH_NOTICES_MAX);
    assert_eq!(shown.last().map(String::as_str), Some("note 9"));
}
