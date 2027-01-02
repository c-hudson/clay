//! The login tied to the server's certificate (src/login2.rs) for a page that can't see the
//! certificate: the WebView GUI's relay (webview_gui.rs `ws_proxy_bridge`) holds the
//! connection, so it makes the login. `HostLogin.java` is the Android app's, step for step.
//!
//! - The server's hello goes on to the page with `host_login`: `new` (this login), `old`, or
//!   `ask` with `host_cert` (`login2::Way`). A server's own `host_login` is overwritten.
//! - The page answers `new` with a `HostLogin` frame - the kind, the secret (a password's
//!   SHA-256, or the auth key) and the rest of the request - which becomes the
//!   `AuthRequest` and is never passed on itself; `ask` with `HostTrust` once the user said
//!   yes.
//! - Until an unknown server has proved itself, nothing else of it reaches the page, and no
//!   old login reaches it.

use crate::login2::{self, Credential, Made, Order, Sent, Server, Verdict, Way};
use serde_json::{Value, json};

pub struct HostLogin {
    server: Server,
    challenge: String,
    offer: Option<login2::Offer>,
    sent: Option<Sent>,
    /// Logged in: everything passes.
    done: bool,
}

/// What becomes of a message.
#[derive(Debug)]
pub enum Pass {
    On(String),
    Drop,
    /// Pass this on to the page and close the connection.
    Stop(String),
    /// Make this login (it takes a moment), then `made`.
    Make(Box<Order>, Value),
}

impl HostLogin {
    pub fn new(server: Server) -> HostLogin {
        HostLogin { server, challenge: String::new(), offer: None, sent: None, done: false }
    }

    pub fn from_server(&mut self, text: String) -> Pass {
        if self.done {
            return Pass::On(text);
        }
        let unknown = self.server.unknown().is_some();
        let Ok(mut msg) = serde_json::from_str::<Value>(&text) else { return if unknown { Pass::Drop } else { Pass::On(text) } };
        match msg["type"].as_str() {
            Some("ServerHello") => {
                self.challenge = msg["challenge"].as_str().unwrap_or_default().to_string();
                self.offer = serde_json::from_value(msg["login2"].take()).ok();
                msg["host_login"] = json!(match login2::way(self.offer.as_ref(), &self.server) {
                    Way::New => "new",
                    Way::Old => "old",
                    Way::Ask => "ask",
                });
                msg["host_cert"] = json!(self.server.unknown().map(|c| json!({ "host": c.host_port, "fingerprint": c.fingerprint, "why": login2::ASK })));
                Pass::On(msg.to_string())
            }
            Some("AuthResponse") => {
                let success = msg["success"].as_bool().unwrap_or(false);
                match login2::verdict(&self.server, self.sent.as_ref(), success, msg["error"].as_str(), msg["login2_proof"].as_str()) {
                    Verdict::In => {
                        self.server.trust();
                        self.done = true;
                        Pass::On(text)
                    }
                    Verdict::Unasked => Pass::Drop,
                    Verdict::Refused(why) => {
                        msg["error"] = json!(why);
                        Pass::On(msg.to_string())
                    }
                    Verdict::NoProof => stop(login2::NO_PROOF),
                }
            }
            _ if unknown => Pass::Drop,
            _ => Pass::On(text),
        }
    }

    pub fn from_page(&mut self, text: String) -> Pass {
        let may_log_in = !self.done && text.contains("\"AuthRequest\"");
        if !may_log_in && !text.contains("\"HostLogin\"") && !text.contains("\"HostTrust\"") {
            return Pass::On(text);
        }
        let Ok(mut msg) = serde_json::from_str::<Value>(&text) else { return Pass::On(text) };
        let filled = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty());
        match msg["type"].as_str() {
            Some("HostTrust") => {
                self.server.trust();
                Pass::Drop
            }
            Some("HostLogin") => {
                let request = msg["request"].take();
                let secret = msg["secret"].as_str().unwrap_or_default().to_string();
                let credential = if msg["kind"] == "key" { Credential::AuthKey(secret) } else { Credential::PasswordHash(secret) };
                if self.offer.is_none() || !request.is_object() {
                    return Pass::Drop;
                }
                let order = Order {
                    offer: self.offer.clone(),
                    challenge: self.challenge.clone(),
                    binding: self.server.binding().to_string(),
                    username: request["username"].as_str().map(str::to_string),
                    credential,
                };
                Pass::Make(Box::new(order), request)
            }
            Some("AuthRequest") if self.server.unknown().is_some() && (filled(&msg["password_hash"]) || filled(&msg["auth_key"])) => Pass::Drop,
            _ => Pass::On(text),
        }
    }

    /// The `AuthRequest` for the server (`Pass::On`), or what the page is told.
    pub fn made(&mut self, mut request: Value, made: Option<Made>) -> Pass {
        let Some(made) = made else { return stop(login2::BAD_OFFER) };
        request["type"] = json!("AuthRequest");
        request["password_hash"] = json!("");
        request["auth_key"] = Value::Null;
        request["login2"] = json!(made.login2);
        self.sent = made.sent;
        Pass::On(request.to_string())
    }
}

/// The page shows why, and tries nothing more by itself (`host_stopped`).
fn stop(why: &str) -> Pass {
    Pass::Stop(json!({ "type": "AuthResponse", "success": false, "error": why, "host_stopped": true }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::login2::{Door, Login, Secret};
    use crate::platform::danger_rustls::LoginCert;
    use crate::websocket::WsMessage;

    const CHALLENGE: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    const KEY: &str = "0123456789abcdef0123456789abcdef";

    fn host(known: bool) -> HostLogin {
        host_named("hostlogin.invalid:9000", known)
    }

    /// A test that looks at pins takes a name of its own: the tests share one known_hosts.dat.
    fn host_named(host_port: &str, known: bool) -> HostLogin {
        let cert = LoginCert { host_port: host_port.into(), fingerprint: "aa11".into(), known };
        HostLogin::new(Server { cert: Some(cert), local: false })
    }

    fn hello(h: &mut HostLogin, door: Option<&Door>) -> Value {
        let hello = WsMessage::ServerHello { multiuser_mode: false, challenge: CHALLENGE.into(), peer_login: false, login2: door.map(Door::offer) };
        let mut hello = serde_json::to_value(hello).unwrap();
        hello["host_login"] = json!("old"); // a server's own word on it counts for nothing
        on(h.from_server(hello.to_string()))
    }

    fn on(p: Pass) -> Value {
        match p {
            Pass::On(t) | Pass::Stop(t) => serde_json::from_str(&t).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    fn dropped(p: Pass) -> bool {
        matches!(p, Pass::Drop)
    }

    /// The page's login through the host, and the server's answer to it.
    fn log_in(h: &mut HostLogin, door: &Door, key: &str) -> Option<login2::Fits> {
        let frame = json!({ "type": "HostLogin", "kind": "key", "secret": KEY, "request": { "type": "AuthRequest", "client_uid": "u1", "resume": [[0, 5]] } });
        let Pass::Make(order, request) = h.from_page(frame.to_string()) else { panic!() };
        let sent = on(h.made(request, order.make()));
        assert!(!sent.to_string().contains(KEY), "the secret stays here: {sent}");
        assert_eq!((&sent["client_uid"], &sent["resume"]), (&json!("u1"), &json!([[0, 5]])), "the rest goes along");
        let msg: WsMessage = serde_json::from_value(sent).expect("a request every server reads");
        Login::of(&msg, CHALLENGE, &door.salt).unwrap().fits(Secret::AuthKey(key))
    }

    fn answer(success: bool, proof: Option<&str>) -> String {
        json!({ "type": "AuthResponse", "success": success, "error": null, "username": null, "multiuser_mode": false, "login2_proof": proof }).to_string()
    }

    #[test]
    fn the_host_logs_in_to_a_server_that_proves_itself() {
        let door = Door::new("aa11", true);
        crate::persistence::remove_pin("proves.invalid:9000");
        let mut h = host_named("proves.invalid:9000", false);
        let hello = hello(&mut h, Some(&door));
        assert_eq!((&hello["host_login"], &hello["host_cert"]["fingerprint"]), (&json!("new"), &json!("aa11")));
        let state = json!({ "type": "InitialState" }).to_string();
        assert!(dropped(h.from_server(state.clone())), "nothing of it is shown yet");
        assert!(dropped(h.from_server(answer(true, Some(login2::BY_ADDRESS)))), "an answer to no login");
        let proof = log_in(&mut h, &door, KEY).expect("the right key").0;
        assert_eq!(crate::persistence::get_pin("proves.invalid:9000"), None);
        assert_eq!(on(h.from_server(answer(true, proof.as_deref())))["success"], json!(true));
        assert_eq!(crate::persistence::get_pin("proves.invalid:9000").as_deref(), Some("aa11"));
        assert!(matches!(h.from_server(state), Pass::On(_)));
        crate::persistence::remove_pin("proves.invalid:9000");
    }

    #[test]
    fn a_server_that_cannot_prove_itself_is_left() {
        let door = Door::new("aa11", true);
        for proof in [None, Some("00")] {
            let mut h = host(false);
            hello(&mut h, Some(&door));
            log_in(&mut h, &door, KEY);
            let Pass::Stop(told) = h.from_server(answer(true, proof)) else { panic!("{proof:?}") };
            assert!(told.contains("couldn't prove") && told.contains("host_stopped"), "{told}");
        }
        let mut h = host(false);
        hello(&mut h, Some(&door));
        assert!(log_in(&mut h, &door, "another key").is_none());
        let why = on(h.from_server(answer(false, None)))["error"].to_string();
        assert!(why.contains("aa11") && why.contains("intercepting"), "{why}");
    }

    #[test]
    fn an_old_login_goes_to_an_unknown_server_only_when_the_user_says_so() {
        let old = json!({ "type": "AuthRequest", "password_hash": "ab" }).to_string();
        let mut h = host(false);
        assert!(dropped(h.from_page(old.clone())), "nor before its hello");
        let asked = hello(&mut h, None);
        assert_eq!((&asked["host_login"], &asked["host_cert"]["host"]), (&json!("ask"), &json!("hostlogin.invalid:9000")));
        assert!(dropped(h.from_page(old.clone())) && dropped(h.from_page(json!({ "type": "HostLogin", "kind": "key", "secret": KEY, "request": {} }).to_string())));
        assert!(dropped(h.from_page(json!({ "type": "HostTrust" }).to_string())));
        assert!(matches!(h.from_page(old.clone()), Pass::On(_)));
        assert!(matches!(h.from_server(answer(true, None)), Pass::On(_)));
        crate::persistence::remove_pin("hostlogin.invalid:9000");
        let mut known = host(true);
        assert_eq!(hello(&mut known, None)["host_login"], json!("old"));
        assert!(matches!(known.from_page(old), Pass::On(_)));
    }

    /// Typed text that reads like a frame of the host's own is the user's text.
    #[test]
    fn other_messages_pass_as_they_are() {
        let mut h = host(true);
        let typed = json!({ "type": "SendCommand", "world_index": 0, "command": "say {\"type\":\"HostLogin\"}" }).to_string();
        let Pass::On(text) = h.from_page(typed.clone()) else { panic!() };
        assert_eq!(text, typed);
    }
}
