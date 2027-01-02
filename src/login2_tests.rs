//! The login against someone sitting between a client and its server (src/login2.rs):
//! a real TLS server, Clay's own clients, and a relay with a certificate of its own.

use crate::http::{BanList, HttpsServer, KeySource, SecurityGate};
use crate::remote_client::ImportClientError;
use crate::websocket::{WebSocketServer, WsMessage};
use crate::{App, AppEvent, AuthKey};
use futures::{SinkExt, StreamExt};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as Raw;

fn pem(name: &str, file: &str) -> String {
    std::env::temp_dir().join(format!("clay-login2-{}-{name}", std::process::id())).join(file).to_string_lossy().into_owned()
}

fn certificate_of(name: &str) -> String {
    pem(name, "cert.pem")
}

fn key_of(name: &str) -> String {
    pem(name, "key.pem")
}

/// A certificate and its key as PEM files, in a directory of their own.
fn certificate(name: &str) -> (String, String) {
    let (cert, key) = (certificate_of(name), key_of(name));
    std::fs::create_dir_all(std::path::Path::new(&cert).parent().unwrap()).unwrap();
    crate::generate_self_signed_cert(cert.as_ref(), key.as_ref()).unwrap();
    (cert, key)
}

/// A running Clay with a password and an auth key, behind its real HTTPS server.
struct Clay {
    app: App,
    events: tokio::sync::mpsc::Receiver<AppEvent>,
    port: u16,
    _https: HttpsServer,
}

async fn clay(name: &str) -> Clay {
    let port = crate::testserver::free_port();
    let mut app = App::new();
    app.settings.websocket_password = "correct horse battery".into();
    app.settings.websocket_auth_key = Some(AuthKey::new("0123456789abcdef0123456789abcdef".into()));
    let server = WebSocketServer::new(&app.settings.websocket_password, port, "", None, false, BanList::new());
    let (event_tx, events) = tokio::sync::mpsc::channel(256);
    let state = Arc::new(server.connection_state(event_tx));
    app.ws_server = Some(server);
    let gate = SecurityGate {
        allow_list: state.allow_list.clone(),
        whitelisted_host: state.whitelisted_host.clone(),
        auth_key: KeySource::Single(Arc::new(RwLock::new(None))),
        web_path: "clay".into(),
        ban_list: BanList::new(),
    };
    let (cert, key) = certificate(name);
    let mut https = HttpsServer::new(port);
    crate::http::start_https_server(&mut https, Some((&cert, &key)), Some(state), BanList::new(), String::new(), gate).await.unwrap();
    Clay { app, events, port, _https: https }
}

impl Clay {
    /// Run `client` while this Clay answers what its server passes on to it.
    async fn while_running<T>(&mut self, client: impl std::future::Future<Output = T>) -> T {
        tokio::pin!(client);
        loop {
            tokio::select! {
                done = &mut client => return done,
                Some(event) = self.events.recv() => match event {
                    AppEvent::WsAuthKeyValidation(id, msg, ip, challenge) => self.app.handle_ws_auth_key_validation(id, *msg, &ip, &challenge),
                    AppEvent::WsClientMessage(id, msg) if matches!(*msg, WsMessage::RequestSettingsExport) => {
                        self.app.ws_send_to_client(id, WsMessage::SettingsExport { settings_dat: "the settings".into(), theme_dat: String::new(), keybindings_dat: String::new() });
                    }
                    _ => {}
                },
                _ = tokio::time::sleep(Duration::from_secs(20)) => panic!("nothing happened for 20 s"),
            }
        }
    }
}

/// What the relay saw the real server answer to the login it passed on.
type Seen = Arc<Mutex<Option<bool>>>;

/// What a relay does to a message on its way to the client (false) or the server (true).
type Tamper = fn(WsMessage, bool) -> WsMessage;

/// Someone between a client and the Clay on `server_port`, both at `host`: their own
/// certificate to the client, their own connection to the server, every message passed on.
async fn relay(name: &str, host: &str, server_port: u16, tamper: Tamper) -> (u16, Seen) {
    let (cert, key) = certificate(name);
    let (certs, key) = crate::websocket::load_pem_cert_and_key(&cert, &key).unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(crate::platform::danger_rustls::server_config(certs, key).unwrap()));
    let listener = tokio::net::TcpListener::bind((host, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let logged_in = seen.clone();
    let url = format!("wss://{host}:{server_port}/clay/ws");
    let tampered = move |msg: Raw, to_server: bool| match &msg {
        Raw::Text(text) => match serde_json::from_str::<WsMessage>(text) {
            Ok(known) => Raw::Text(serde_json::to_string(&tamper(known, to_server)).unwrap()),
            Err(_) => msg,
        },
        _ => msg,
    };
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let Ok(tls) = acceptor.accept(tcp).await else { continue };
            let Ok(mut client) = tokio_tungstenite::accept_async(tls).await else { continue };
            let config = crate::platform::danger_rustls::client_config(format!("relay.invalid:{server_port}"));
            let (mut server, _) = tokio_tungstenite::connect_async_tls_with_config(
                url.as_str(), None, false,
                Some(tokio_tungstenite::Connector::Rustls(Arc::new(config))),
            ).await.unwrap();
            loop {
                tokio::select! {
                    msg = client.next() => match msg {
                        Some(Ok(msg)) => if server.send(tampered(msg, true)).await.is_err() { break },
                        _ => break,
                    },
                    msg = server.next() => match msg {
                        Some(Ok(msg)) => {
                            if let Raw::Text(text) = &msg {
                                if let Ok(WsMessage::AuthResponse { success, .. }) = serde_json::from_str(text) {
                                    *logged_in.lock().unwrap() = Some(success);
                                }
                            }
                            if client.send(tampered(msg, false)).await.is_err() { break }
                        }
                        _ => break,
                    },
                }
            }
        }
    });
    (port, seen)
}

const PASSWORD: Option<&str> = Some("correct horse battery");
const KEY: Option<&str> = Some("0123456789abcdef0123456789abcdef");

fn as_it_is(msg: WsMessage, _: bool) -> WsMessage {
    msg
}

/// What someone in between would try first: a server that has only the old login.
fn no_offer(msg: WsMessage, _: bool) -> WsMessage {
    match msg {
        WsMessage::ServerHello { multiuser_mode, challenge, peer_login, .. } => WsMessage::ServerHello { multiuser_mode, challenge, peer_login, login2: None },
        other => other,
    }
}

/// An address of this machine's that isn't loopback, where a client and a server treat each
/// other as strangers; nothing is sent to find it. `None`: no network here.
fn lan() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
}

type Got = Result<(String, String, String), ImportClientError>;

async fn import(clay: &mut Clay, addr: &str, password: Option<&str>, key: Option<&str>) -> Got {
    clay.while_running(crate::remote_client::run_import_client(addr, password, key, false)).await
}

fn why(got: Got) -> String {
    match got {
        Ok(_) => "logged in".into(),
        Err(ImportClientError::AuthFailed(why) | ImportClientError::ConnectFailed(why)) => why,
        Err(ImportClientError::NeedsInsecureConfirm) => "needs confirmation".into(),
    }
}

/// A login passed on by someone in between never logs them in, whichever credential it is,
/// nor at the second try, and costs the real server's user no strike.
#[tokio::test]
async fn a_relayed_login_lets_nobody_in() {
    for (what, password, key) in [("password", PASSWORD, None), ("auth key", None, KEY)] {
        let mut clay = clay(&format!("relayed-{}", &what[..4])).await;
        let host = lan().unwrap_or_else(|| "127.0.0.1".into());
        let (port, seen) = relay(&format!("relay-{}", &what[..4]), &host, clay.port, as_it_is).await;
        let addr = format!("{host}:{port}");
        crate::persistence::remove_pin(&addr);
        // More tries than the five wrong passwords that ban an address.
        for _ in 0..7 {
            let got = import(&mut clay, &addr, password, key).await;
            assert_ne!(*seen.lock().unwrap(), Some(true), "the one in between was logged in with the {what}");
            assert!(got.is_err(), "{what}: the client went on through the relay");
            assert_eq!(crate::persistence::get_pin(&addr), None, "{what}: the relay's certificate is not trusted");
        }
        let direct = format!("{host}:{}", clay.port);
        crate::persistence::remove_pin(&direct);
        assert_eq!(why(import(&mut clay, &direct, password, key).await), "logged in", "{what}: not banned");
        assert!(crate::persistence::get_pin(&direct).is_some(), "{what}: a server that proved itself is pinned");
    }
}

/// With the offer taken out of the hello, an unknown certificate gets no login at all; a
/// known one (an older Clay) still gets the old login.
#[tokio::test]
async fn an_old_login_goes_to_known_certificates_only() {
    let Some(host) = lan() else {
        println!("no network here: loopback is never asked about");
        return;
    };
    for (what, password, key) in [("password", PASSWORD, None), ("auth key", None, KEY)] {
        let mut clay = clay(&format!("old-{}", &what[..4])).await;
        let name = format!("oldrelay-{}", &what[..4]);
        let (port, seen) = relay(&name, &host, clay.port, no_offer).await;
        let addr = format!("{host}:{port}");
        crate::persistence::remove_pin(&addr);
        for _ in 0..2 {
            let refused = why(import(&mut clay, &addr, password, key).await);
            assert!(refused.contains("never been connected to"), "{what}: {refused}");
            assert_eq!(*seen.lock().unwrap(), None, "{what}: nothing was sent");
            assert_eq!(crate::persistence::get_pin(&addr), None);
        }
        let (certs, _) = crate::websocket::load_pem_cert_and_key(&certificate_of(&name), &key_of(&name)).unwrap();
        crate::persistence::add_pin(&addr, &crate::platform::danger_rustls::fingerprint(&certs[0]));
        assert_eq!(why(import(&mut clay, &addr, password, key).await), "logged in", "{what}");
        assert_eq!(*seen.lock().unwrap(), Some(true), "{what}: the old login, to a certificate that is known");
        crate::persistence::remove_pin(&addr);
    }
}

/// A wrong password, a server that says yes to anything, and one that lets this address in
/// without a login: none of them is pinned or believed.
#[tokio::test]
async fn only_a_server_that_knows_the_password_is_believed() {
    let host = lan().unwrap_or_else(|| "127.0.0.1".into());
    let mut clay = clay("believed").await;
    let direct = format!("{host}:{}", clay.port);
    crate::persistence::remove_pin(&direct);
    let refused = why(import(&mut clay, &direct, Some("wrong"), None).await);
    assert!(refused.contains("Authentication failed"), "{refused}");
    assert_eq!(crate::persistence::get_pin(&direct), None);

    fn yes(msg: WsMessage, _: bool) -> WsMessage {
        match msg {
            WsMessage::AuthResponse { username, multiuser_mode, .. } => WsMessage::AuthResponse { success: true, error: None, username, multiuser_mode, login2_proof: None },
            other => other,
        }
    }
    let (port, _) = relay("yes", &host, clay.port, yes).await;
    let addr = format!("{host}:{port}");
    crate::persistence::remove_pin(&addr);
    assert_eq!(why(import(&mut clay, &addr, PASSWORD, None).await), crate::login2::NO_PROOF);
    assert_eq!(crate::persistence::get_pin(&addr), None);
}

/// A server whose allow list names this address lets it in before any login: a client that
/// doesn't know the server waits for the answer to its own.
#[tokio::test]
async fn let_in_by_address_an_unknown_server_still_has_to_prove_itself() {
    let Some(host) = lan() else { return };
    let mut clay = clay("by-address").await;
    clay.app.ws_server.as_ref().unwrap().update_allow_list(&host);
    let direct = format!("{host}:{}", clay.port);
    for known in [false, true, false] {
        if !known {
            crate::persistence::remove_pin(&direct);
        }
        assert_eq!(why(import(&mut clay, &direct, PASSWORD, None).await), "logged in");
        assert!(crate::persistence::get_pin(&direct).is_some());
    }
}
