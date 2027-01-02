//! What an outsider reaches, driven through a real `handle_ws_client` (security review
//! 2026-12-21): guessing after a ban, a page of another site, repeated logins, half a
//! handshake, and sessions ended when the password or the auth key changes.

use crate::http::{Attached, Attacher, Backend, BanList, MultiLogin, Principal, Refused, Ticket};
use crate::websocket::{hash_password, hash_with_challenge, WebSocketServer, WsMessage};
use crate::{App, AppEvent, AuthKey};
use futures::{SinkExt, StreamExt};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as Raw};

const AWAY: &str = "203.0.113.5:4000";
const HERE: &str = "127.0.0.1:4000";

type Ws = tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>;

fn login(password_hash: String, auth_key: Option<String>) -> WsMessage {
    WsMessage::AuthRequest {
        username: None, password_hash, current_world: None, auth_key, request_key: false,
        challenge_response: true, resume: Vec::new(), resume_epochs: Vec::new(), client_version: String::new(),
        client_uid: String::new(), instance_id: String::new(), interface_key: String::new(),
        login2: None,
    }
}

/// A connection from `from` to `server`, up to its handshake's answer.
async fn connect(
    server: &WebSocketServer, backend: Backend, id: u64, from: &str, origin: Option<&str>, peer: bool,
) -> (Result<Ws, tokio_tungstenite::tungstenite::Error>, tokio::task::JoinHandle<()>) {
    let (near, far) = tokio::io::duplex(1 << 20);
    let (hash, enabled) = (server.password_hash.clone(), *server.password_enabled.read().unwrap());
    let (allow, white, bans) = (server.allow_list.clone(), server.whitelisted_host.clone(), server.ban_list.clone());
    let addr = from.parse().unwrap();
    let task = tokio::spawn(async move {
        let _ = crate::websocket::handle_ws_client(far, id, backend, hash, enabled, allow, white, addr, bans, false, peer).await;
    });
    let mut request = "ws://clay.example:9000/clay/ws".into_client_request().unwrap();
    if let Some(origin) = origin {
        request.headers_mut().insert("Origin", origin.parse().unwrap());
    }
    (tokio_tungstenite::client_async(request, near).await.map(|(ws, _)| ws), task)
}

/// The next message, or `None` once the connection is closed.
async fn next(ws: &mut Ws) -> Option<WsMessage> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                Some(Ok(Raw::Text(t))) => return serde_json::from_str(&t).ok(),
                Some(Ok(Raw::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => {}
            }
        }
    }).await.expect("an answer or a close within 5 s")
}

async fn challenge(ws: &mut Ws) -> String {
    match next(ws).await {
        Some(WsMessage::ServerHello { challenge, .. }) => challenge,
        other => panic!("expected ServerHello, got {other:?}"),
    }
}

async fn send(ws: &mut Ws, msg: &WsMessage) -> bool {
    ws.send(Raw::Text(serde_json::to_string(msg).unwrap())).await.is_ok()
}

/// Try a password: `Some(accepted)`, or `None` when the connection is closed instead.
async fn try_password(ws: &mut Ws, challenge: &str, password: &str) -> Option<bool> {
    if !send(ws, &login(hash_with_challenge(&hash_password(password), challenge), None)).await {
        return None;
    }
    match next(ws).await {
        Some(WsMessage::AuthResponse { success, .. }) => Some(success),
        None => None,
        other => panic!("expected AuthResponse, got {other:?}"),
    }
}

fn server(password: &str, allow_list: &str) -> (WebSocketServer, Backend, tokio::sync::mpsc::Receiver<AppEvent>) {
    let server = WebSocketServer::new(password, 0, allow_list, None, false, BanList::new());
    let (event_tx, event_rx) = tokio::sync::mpsc::channel(256);
    let backend = Backend::Single { clients: server.clients.clone(), event_tx };
    (server, backend, event_rx)
}

/// Five wrong passwords ban the address, and that ends the guessing on the connections it
/// already has: even the right password is refused there.
#[tokio::test]
async fn a_ban_ends_guessing_on_open_connections() {
    let (server, backend, _events) = server("right", "");
    let (ws, _t) = connect(&server, backend.clone(), 1, AWAY, None, false).await;
    let mut ws = ws.unwrap();
    let (other, _t) = connect(&server, backend, 2, AWAY, None, false).await;
    let mut other = other.unwrap();
    let nonce = challenge(&mut ws).await;
    for n in 1..=5 {
        assert_eq!(try_password(&mut ws, &nonce, "wrong").await, Some(false), "guess {n}");
    }
    assert!(server.ban_list.is_banned("203.0.113.5"));
    assert_eq!(try_password(&mut ws, &nonce, "right").await, None, "closed, not answered");
    let nonce = challenge(&mut other).await;
    assert_eq!(try_password(&mut other, &nonce, "right").await, None, "nor on its other connection");
}

/// Wrong auth keys never ban, so one connection gets only so many logins.
#[tokio::test]
async fn one_connection_gets_ten_logins() {
    let (server, backend, mut events) = server("right", "");
    let (ws, task) = connect(&server, backend, 1, AWAY, None, false).await;
    let mut ws = ws.unwrap();
    challenge(&mut ws).await;
    for _ in 0..15 {
        if !send(&mut ws, &login(String::new(), Some("wrong".into()))).await { break; }
    }
    assert!(next(&mut ws).await.is_none(), "closed");
    task.await.unwrap();
    let mut asked = 0;
    while let Ok(event) = events.try_recv() {
        asked += matches!(event, AppEvent::WsAuthKeyValidation(..)) as usize;
    }
    assert_eq!(asked, 10);
}

#[test]
fn an_origin_is_told_apart_from_its_host() {
    use crate::websocket::{page_origin, PageOrigin::*};
    for (origin, host, want) in [
        (None, Some("clay.example:9000"), NoPage),
        (Some("https://clay.example:9000"), Some("clay.example:9000"), Own),
        (Some("https://Clay.Example"), Some("clay.example"), Own),
        (Some("https://clay.example"), Some("clay.example:443"), Own),
        (Some("http://localhost:9000"), Some("127.0.0.1:9000"), Own),
        (Some("http://[::1]:9000"), Some("localhost:9000"), Own),
        (Some("http://localhost:3000"), Some("localhost:9000"), OtherSite),
        (Some("https://evil.example"), Some("clay.example:9000"), OtherSite),
        (Some("https://clay.example.evil.example:9000"), Some("clay.example:9000"), OtherSite),
        (Some("https://evil.example"), None, OtherSite),
        (Some("http://"), None, OtherSite),
        (Some("null"), Some("clay.example:9000"), Unnamed),
        (Some("file://"), Some("127.0.0.1:9000"), Unnamed),
        (Some("clay://localhost"), Some("127.0.0.1:9000"), Unnamed),
    ] {
        assert_eq!(page_origin(origin, host), want, "{origin:?} asking {host:?}");
    }
}

/// The whitelisted host skips the login; a page of another site open in a browser there
/// doesn't, nor one that names no site.
#[tokio::test]
async fn another_sites_page_never_skips_the_login() {
    let (server, backend, _events) = server("right", "203.0.113.5");
    *server.whitelisted_host.write().unwrap() = Some("203.0.113.5".into());
    for (id, origin, skips) in [
        (1, None, true),
        (2, Some("https://clay.example:9000"), true),
        (3, Some("https://evil.example"), false),
        (4, Some("null"), false),
    ] {
        let (ws, _t) = connect(&server, backend.clone(), id, AWAY, origin, false).await;
        let mut ws = ws.unwrap();
        let nonce = challenge(&mut ws).await;
        assert_eq!(server.clients.read().unwrap()[&id].authenticated, skips, "{origin:?}");
        if !skips {
            assert_eq!(try_password(&mut ws, &nonce, "right").await, Some(true), "it may still log in");
        }
    }
}

/// Nothing on this machine is ever banned, so a page of another site may not even try
/// there. Clay's own page, and the apps' pages, may.
#[tokio::test]
async fn another_sites_page_is_refused_on_loopback() {
    let (server, backend, _events) = server("right", "");
    for (id, origin, served) in [
        (1, Some("https://evil.example"), false),
        (2, Some("http://localhost:3000"), false),
        (3, Some("http://clay.example:9000"), true),
        (4, Some("file://"), true),
        (5, None, true),
    ] {
        let (ws, _t) = connect(&server, backend.clone(), id, HERE, origin, false).await;
        assert_eq!(ws.is_ok(), served, "{origin:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn half_a_handshake_is_dropped() {
    use tokio::io::AsyncWriteExt;
    let (server, backend, _events) = server("right", "");
    let (mut near, far) = tokio::io::duplex(4096);
    near.write_all(b"GET /clay/ws HTTP/1.1\r\nUpgrade: websocket\r\n").await.unwrap();
    let served = crate::websocket::handle_ws_client(
        far, 1, backend, server.password_hash.clone(), true, server.allow_list.clone(),
        server.whitelisted_host.clone(), AWAY.parse().unwrap(), BanList::new(), false, false,
    );
    assert!(tokio::time::timeout(Duration::from_secs(60), served).await.expect("given up on").is_err());
}

/// Before the login a client that never reads can't hold its place past the deadline.
#[tokio::test(start_paused = true)]
async fn a_client_that_never_reads_is_dropped_at_the_login_deadline() {
    let (server, backend, _events) = server("right", "");
    let (near, far) = tokio::io::duplex(512);
    let (hash, allow, white) = (server.password_hash.clone(), server.allow_list.clone(), server.whitelisted_host.clone());
    let task = tokio::spawn(async move {
        let _ = crate::websocket::handle_ws_client(far, 1, backend, hash, true, allow, white, AWAY.parse().unwrap(), BanList::new(), false, false).await;
    });
    let (ws, _) = tokio_tungstenite::client_async("ws://clay.example:9000/", near).await.unwrap();
    let (mut sink, _unread) = ws.split();
    let pings = tokio::spawn(async move {
        while sink.send(Raw::Text(serde_json::to_string(&WsMessage::Ping).unwrap())).await.is_ok() {}
    });
    tokio::time::timeout(Duration::from_secs(120), task).await.expect("dropped").unwrap();
    pings.abort();
}

/// Counts who is attached.
struct Seats {
    clients: Arc<RwLock<std::collections::HashMap<u64, crate::websocket::WsClientInfo>>>,
    event_tx: tokio::sync::mpsc::Sender<AppEvent>,
    held: Mutex<Vec<u64>>,
    taken: Mutex<u64>,
}

impl Attacher for Seats {
    fn key_user(&self, login: &crate::login2::Login) -> Option<String> {
        (login.response() == "stale").then(|| "alice".to_string())
    }
    fn check_user_password(&self, _: &str, _: &crate::login2::Login) -> Option<crate::login2::Fits> { None }
    fn attach(&self, _: Principal, _: u64) -> Result<Attached, Refused> {
        let mut taken = self.taken.lock().unwrap();
        *taken += 1;
        self.held.lock().unwrap().push(*taken);
        Ok(Attached { clients: self.clients.clone(), event_tx: self.event_tx.clone(), username: None, ticket: Ticket::Visitor(*taken) })
    }
    fn release(&self, ticket: &Ticket, _: u64) {
        self.held.lock().unwrap().retain(|n| *ticket != Ticket::Visitor(*n));
    }
}

/// One connection holds one Clay of a server of many, however often it logs in, and gives
/// it back when it ends.
#[tokio::test]
async fn one_connection_holds_one_clay() {
    for (login_kind, msg) in [(MultiLogin::Anonymous, login(String::new(), None)), (MultiLogin::Users, login(String::new(), Some("stale".into())))] {
        let (server, _, _) = server("", "");
        let (event_tx, _events) = tokio::sync::mpsc::channel(256);
        let seats = Arc::new(Seats { clients: Default::default(), event_tx, held: Default::default(), taken: Default::default() });
        let (ws, task) = connect(&server, Backend::Multi { attacher: seats.clone(), login: login_kind }, 1, AWAY, None, false).await;
        let mut ws = ws.unwrap();
        challenge(&mut ws).await;
        for _ in 0..4 {
            assert!(send(&mut ws, &msg).await);
        }
        // Answered in order, so the pong says the logins before it are done.
        assert!(send(&mut ws, &WsMessage::Ping).await);
        while !matches!(next(&mut ws).await, Some(WsMessage::Pong)) {}
        assert_eq!(seats.held.lock().unwrap().len(), 1, "{login_kind:?}");
        drop(ws);
        task.await.unwrap();
        assert!(seats.held.lock().unwrap().is_empty(), "{login_kind:?}: given back");
    }
}

// ----- the password or the key changes -----

/// An App with three sessions: a phone (1), the browser that will make the change (2) and
/// one through the SSH Pipe (3); and a connection still at the login (4).
async fn app_with_sessions() -> (App, Vec<Ws>, tokio::sync::mpsc::Receiver<AppEvent>) {
    let mut app = App::new();
    app.worlds.push(crate::World::new("test"));
    app.settings.websocket_password = "old".into();
    app.settings.websocket_auth_key = Some(AuthKey::new("old-key".into()));
    app.settings.websocket_allow_list = "203.0.113.5".into();
    let (server, backend, events) = server("old", "203.0.113.5");
    let mut sockets = Vec::new();
    for id in 1..=4 {
        let (ws, _t) = connect(&server, backend.clone(), id, if id == 3 { HERE } else { AWAY }, Some("https://other.example").filter(|_| id != 3), id == 3).await;
        let mut ws = ws.unwrap();
        let nonce = challenge(&mut ws).await;
        if id < 4 {
            assert_eq!(try_password(&mut ws, &nonce, "old").await, Some(true), "session {id}");
        }
        sockets.push(ws);
    }
    for client in server.clients.write().unwrap().values_mut().filter(|c| c.authenticated) {
        client.received_initial_state = true;
    }
    assert_eq!(server.whitelisted_host.read().unwrap().as_deref(), Some("203.0.113.5"));
    app.ws_server = Some(server);
    (app, sockets, events)
}

/// The phone and the half-made login are gone, never having been sent a new key; the
/// browser that made the change and the pipe are still there; nobody skips the login.
async fn only_the_changer_and_the_pipe_are_left(app: &App, sockets: &mut [Ws], changer: u64, what: &str) {
    assert_eq!(app.ws_server.as_ref().unwrap().whitelisted_host.read().unwrap().as_deref(), None, "{what}");
    for (i, ws) in sockets.iter_mut().enumerate() {
        let id = i as u64 + 1;
        if id == changer || id == 3 {
            assert!(send(ws, &WsMessage::Ping).await);
            loop {
                match next(ws).await {
                    Some(WsMessage::Pong) => break,
                    Some(_) => {}
                    None => panic!("{what}: session {id} was ended"),
                }
            }
        } else {
            while let Some(msg) = next(ws).await {
                assert!(!matches!(msg, WsMessage::KeyGenerated { .. }), "{what}: session {id} was sent the new key");
            }
        }
    }
}

fn web_settings(app: &App, password: &str) -> crate::WebSettings {
    crate::WebSettings {
        http_enabled: app.settings.http_enabled,
        http_port: app.settings.http_port.to_string(),
        web_path: app.settings.web_path.clone(),
        ws_password: password.to_string(),
        ws_allow_list: app.settings.websocket_allow_list.clone(),
        custom_cert: false,
        ws_cert_file: String::new(),
        ws_key_file: String::new(),
        remote_initial_lines: app.settings.remote_initial_lines as i64,
        ssh_pipe: None,
    }
}

#[tokio::test]
async fn a_new_password_or_key_ends_the_other_sessions() {
    type Change = fn(&mut App);
    let changes: [(&str, u64, Change); 5] = [
        ("the key regenerated by a client", 2, |app| app.handle_ws_key_request(2)),
        ("the key deleted by a client", 2, |app| app.handle_ws_key_revoke(2)),
        ("the key regenerated here", 0, |app| app.handle_ws_key_request(0)),
        ("the password changed here", 0, |app| { let s = web_settings(app, "new"); crate::apply_web_settings(app, &s) }),
        ("an import", 2, |app| app.handle_import_result(2, "host".into(), Ok(("[global]\nwebsocket_password=new\n".into(), String::new(), String::new())))),
    ];
    for (what, changer, change) in changes {
        let (mut app, mut sockets, _events) = app_with_sessions().await;
        change(&mut app);
        only_the_changer_and_the_pipe_are_left(&app, &mut sockets, changer, what).await;
    }
}

/// Saving Settings without touching the password ends nothing, nor does deleting a key
/// there isn't.
#[tokio::test]
async fn an_unchanged_password_ends_nothing() {
    let (mut app, mut sockets, _events) = app_with_sessions().await;
    let same = web_settings(&app, "old");
    crate::apply_web_settings(&mut app, &same);
    app.settings.websocket_auth_key = None;
    app.handle_ws_key_revoke(2);
    assert_eq!(app.ws_server.as_ref().unwrap().clients.read().unwrap().values().filter(|c| c.authenticated).count(), 3);
    // Every logged-in session still answers (settings broadcasts may come first).
    for (i, ws) in sockets.iter_mut().take(3).enumerate() {
        assert!(send(ws, &WsMessage::Ping).await);
        loop {
            match next(ws).await {
                Some(WsMessage::Pong) => break,
                Some(_) => {}
                None => panic!("session {} was ended", i + 1),
            }
        }
    }
}

/// Clearing the password at the console counts at once: neither the old password nor an
/// empty one is let in.
#[tokio::test]
async fn a_cleared_password_lets_nobody_in() {
    let (mut app, _sockets, _events) = app_with_sessions().await;
    let cleared = web_settings(&app, "");
    crate::apply_web_settings(&mut app, &cleared);
    let server = app.ws_server.as_ref().unwrap();
    let (event_tx, _rx) = tokio::sync::mpsc::channel(16);
    let backend = Backend::Single { clients: server.clients.clone(), event_tx };
    for (id, password) in [(10, "old"), (11, "")] {
        let (ws, _t) = connect(server, backend.clone(), id, AWAY, None, false).await;
        let mut ws = ws.unwrap();
        let nonce = challenge(&mut ws).await;
        assert_eq!(try_password(&mut ws, &nonce, password).await, Some(false), "{password:?}");
    }
}
