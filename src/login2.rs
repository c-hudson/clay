//! The login tied to the server's certificate (docs/design/SECURITY-ROADMAP.md D11).
//!
//! The first login answered a random challenge with `SHA256(SHA256(password) + challenge)`.
//! Nothing in it said which server was being answered, so whoever sat between a client and
//! its server on a first connection - with a certificate of their own, which the client had
//! nothing to compare with yet - could pass the real server's challenge on, pass the answer
//! back, and be logged in. And a copy of the answer was cheap to guess the password from.
//!
//! Here both sides prove that they know the secret **and** which certificate they see:
//!
//! - the key: `PBKDF2-HMAC-SHA256(hex SHA256(password), salt, ITERATIONS)`, or the auth key
//!   itself (128 random bits: nothing to slow down);
//! - the proof: `HMAC-SHA256(key, label, challenge, nonce, binding, username)`, where the
//!   binding is the SHA-256 of the server's certificate as that side sees it, or `plain` on
//!   this machine, where there is none.
//!
//! An answer made for another certificate fits no other server, and a server that can't
//! give its own proof is left before anything is sent to it. Starting from the password's
//! SHA-256, which is what every Clay has kept all along, leaves what is stored as it is.
//!
//! Everything here is the same in `Login2.java` (the Android app), held to it by
//! `tests/android/login2.txt`. Another way to log in later (a PAKE) is another field beside
//! `login2` in the same three messages.

use crate::util::constant_time_eq;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Part of the protocol, not a setting, and never sent: whoever is in between could lower it.
pub const ITERATIONS: u32 = 600_000;
/// The binding of a connection with no TLS: only ever this machine's own.
pub const PLAIN: &str = "plain";

/// `ServerHello.login2`: this server takes the login below.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// 32 hex digits, hashed as the text they are.
    pub salt: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Password,
    Key,
}

/// `AuthRequest.login2`: the client's half.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub kind: Kind,
    /// The client's own random part (64 hex digits), so the server's proof is fresh too.
    pub nonce: String,
    /// The certificate this client sees; said openly so that a server can tell someone in
    /// between from a wrong password.
    pub binding: String,
    pub proof: String,
}

/// What a listener needs to take this login on one of its connections.
#[derive(Clone, Debug)]
pub struct Door {
    pub salt: String,
    /// What the client must see: the certificate's fingerprint, or `PLAIN`.
    pub binding: String,
}

impl Door {
    /// For a connection to the server whose certificate has this fingerprint: over TLS, or
    /// (`tls` false) a plain one from this machine.
    pub fn new(fingerprint: &str, tls: bool) -> Door {
        Door { salt: salt_of(fingerprint), binding: if tls { fingerprint } else { PLAIN }.to_string() }
    }

    pub fn offer(&self) -> Offer {
        Offer { salt: self.salt.clone() }
    }
}

/// A server's salt: its own, the same after a restart (the clients keep what they made of
/// it), and no secret.
fn salt_of(fingerprint: &str) -> String {
    crate::websocket::hash_password(&format!("clay-login2-salt {fingerprint}"))[..32].to_string()
}

/// What this client saw of the server it is about to log in to.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    /// `None` on a connection without TLS, which Clay only makes to this machine.
    pub cert: Option<crate::platform::danger_rustls::LoginCert>,
    /// The address is this machine's own: nobody is in between.
    pub local: bool,
}

/// A connection that never left this machine, or came through SSH: no certificate, and
/// nobody in between.
pub const THIS_MACHINE: Server = Server { cert: None, local: true };

impl Server {
    pub fn binding(&self) -> &str {
        self.cert.as_ref().map_or(PLAIN, |c| &c.fingerprint)
    }

    /// The certificate nobody has vouched for yet, if it is one.
    pub fn unknown(&self) -> Option<&crate::platform::danger_rustls::LoginCert> {
        self.cert.as_ref().filter(|c| !c.known && !self.local)
    }

    /// The server has proved itself (or the user said yes): its certificate is pinned.
    pub fn trust(&mut self) {
        if let Some(cert) = &mut self.cert {
            cert.trust();
            cert.known = true;
        }
    }
}

/// How a client logs in to a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// This login.
    New,
    /// The old one: the server has no other, and its certificate is already trusted.
    Old,
    /// The server has only the old one and its certificate has never been seen. It may be
    /// someone in between who left the offer out: the user decides, seeing the fingerprint.
    Ask,
}

pub fn way(offer: Option<&Offer>, server: &Server) -> Way {
    match offer {
        Some(_) => Way::New,
        None if server.unknown().is_none() => Way::Old,
        None => Way::Ask,
    }
}

/// What a client logs in with.
#[derive(Clone, Copy)]
pub enum Secret<'a> {
    /// `websocket::hash_password` of the password.
    PasswordHash(&'a str),
    AuthKey(&'a str),
}

/// A login that was sent: what the server's own proof is checked with.
#[derive(Clone)]
pub struct Sent {
    key: Vec<u8>,
    kind: Kind,
    challenge: String,
    nonce: String,
    binding: String,
    username: String,
}

impl std::fmt::Debug for Sent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sent").field("kind", &self.kind).finish_non_exhaustive()
    }
}

/// The client's answer to a server's challenge. Slow the first time for a password (a
/// tenth of a second and more): never on a UI thread or in an async task itself. `None`
/// when the offer makes no sense or there is no randomness.
pub fn answer(secret: Secret, offer: &Offer, challenge: &str, binding: &str, username: Option<&str>) -> Option<(Answer, Sent)> {
    let mut nonce = [0u8; 32];
    getrandom::getrandom(&mut nonce).ok()?;
    answer_with_nonce(secret, offer, challenge, binding, username, &hex::encode(nonce))
}

fn answer_with_nonce(secret: Secret, offer: &Offer, challenge: &str, binding: &str, username: Option<&str>, nonce: &str) -> Option<(Answer, Sent)> {
    let salt_ok = offer.salt.len() == 32 && offer.salt.bytes().all(|b| b.is_ascii_hexdigit());
    if challenge.is_empty() || (!salt_ok && matches!(secret, Secret::PasswordHash(_))) {
        return None;
    }
    let (kind, key) = match secret {
        Secret::PasswordHash(hash) => (Kind::Password, password_key(hash, &offer.salt).to_vec()),
        Secret::AuthKey(key) => (Kind::Key, key.as_bytes().to_vec()),
    };
    let sent = Sent {
        key, kind, challenge: challenge.into(), nonce: nonce.into(), binding: binding.into(),
        username: username.unwrap_or_default().into(),
    };
    let proof = sent.proof(Side::Client);
    Some((Answer { kind, nonce: nonce.into(), binding: binding.into(), proof }, sent))
}

#[derive(Clone, Copy)]
enum Side {
    Client,
    Server,
}

impl Sent {
    /// HMAC over every part with its length in front, so no two logins read the same.
    fn proof(&self, side: Side) -> String {
        let label = match (side, self.kind) {
            (Side::Client, Kind::Password) => "clay-login2 client password",
            (Side::Client, Kind::Key) => "clay-login2 client key",
            (Side::Server, Kind::Password) => "clay-login2 server password",
            (Side::Server, Kind::Key) => "clay-login2 server key",
        };
        let mut mac = ring::hmac::Context::with_key(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &self.key));
        for part in [label, &self.challenge, &self.nonce, &self.binding, &self.username] {
            mac.update(&(part.len() as u32).to_be_bytes());
            mac.update(part.as_bytes());
        }
        hex::encode(mac.sign())
    }

    /// Whether the server's answer shows that it knows the secret and that its certificate
    /// is the one this client saw. Without it nothing it says is to be used.
    pub fn server_proved(&self, proof: Option<&str>) -> bool {
        proof.is_some_and(|p| constant_time_eq(p.as_bytes(), self.proof(Side::Server).as_bytes()))
    }
}

/// The `login2_proof` of a server letting a client in by its address (`websocket::
/// whitelist_admits`): an answer to no login, so neither a proof nor a failed one.
pub const BY_ADDRESS: &str = "";

/// What an `AuthResponse` means to the client that got it.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Logged in. The caller pins the certificate (`Server::trust`).
    In,
    /// "You're in", to no login of this client's, from a server it doesn't know: worth
    /// nothing. Go on waiting for the login's own answer.
    Unasked,
    /// The login was refused: what to say.
    Refused(String),
    /// It said yes and couldn't prove itself: leave at once, saying `NO_PROOF`.
    NoProof,
}

/// `sent`: the login being answered, `None` for the old kind (`Way::Old`, or the user said
/// yes to `Way::Ask`) and for none at all.
pub fn verdict(server: &Server, sent: Option<&Sent>, success: bool, error: Option<&str>, proof: Option<&str>) -> Verdict {
    if !success {
        let error = error.filter(|e| !e.is_empty()).unwrap_or("The server refused the login.");
        return Verdict::Refused(server.unknown().map_or_else(|| error.to_string(), |cert| refused_by_unknown(error, cert)));
    }
    match sent {
        Some(sent) if proof != Some(BY_ADDRESS) => if sent.server_proved(proof) { Verdict::In } else { Verdict::NoProof },
        _ if server.unknown().is_some() => Verdict::Unasked,
        _ => Verdict::In,
    }
}

/// A login to make: what it is made from. `Debug` leaves the secret out.
#[derive(Clone, PartialEq)]
pub struct Order {
    /// The server's offer; `None` makes the old login.
    pub offer: Option<Offer>,
    pub challenge: String,
    pub binding: String,
    pub username: Option<String>,
    pub credential: Credential,
}

/// A client's own copy of a [`Secret`].
#[derive(Clone, PartialEq)]
pub enum Credential {
    PasswordHash(String),
    AuthKey(String),
}

/// A login made: the parts of an `AuthRequest` that log in, and what its answer is judged
/// with.
#[derive(Clone, Debug)]
pub struct Made {
    pub password_hash: String,
    pub auth_key: Option<String>,
    pub login2: Option<Answer>,
    pub sent: Option<Sent>,
}

impl std::fmt::Debug for Order {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Order").field("offer", &self.offer).field("binding", &self.binding).finish_non_exhaustive()
    }
}

impl Order {
    /// May take a moment (`answer`). `None`: the server's offer makes no sense.
    pub fn make(&self) -> Option<Made> {
        let secret = match &self.credential {
            Credential::PasswordHash(hash) => Secret::PasswordHash(hash),
            Credential::AuthKey(key) => Secret::AuthKey(key),
        };
        let Some(offer) = &self.offer else {
            let (Secret::PasswordHash(s) | Secret::AuthKey(s)) = secret;
            let old = crate::websocket::hash_with_challenge(s, &self.challenge);
            let (password_hash, auth_key) = match secret {
                Secret::PasswordHash(_) => (old, None),
                Secret::AuthKey(_) => (String::new(), Some(old)),
            };
            return Some(Made { password_hash, auth_key, login2: None, sent: None });
        };
        let (answer, sent) = answer(secret, offer, &self.challenge, &self.binding, self.username.as_deref())?;
        Some(Made { password_hash: String::new(), auth_key: None, login2: Some(answer), sent: Some(sent) })
    }
}

/// What a client says when a server's offer makes no sense.
pub const BAD_OFFER: &str = "The server's login offer makes no sense; nothing was sent to it.";

/// A login as a server received it, the old kind or this one: what every check of a
/// password or key on the server goes through.
#[derive(Clone, Debug)]
pub struct Login {
    challenge: String,
    /// The old kind: `SHA256(secret + challenge)`, or from loopback the secret itself.
    response: String,
    uses_challenge: bool,
    new: Option<Answer>,
    salt: String,
    username: Option<String>,
}

/// A login that was right, and the server's proof that goes back with it (none for the old
/// kind).
#[derive(Clone, Debug, PartialEq)]
pub struct Fits(pub Option<String>);

impl Login {
    /// From an `AuthRequest` answering `challenge`; `salt` is the one this server offered.
    pub fn of(msg: &crate::websocket::WsMessage, challenge: &str, salt: &str) -> Option<Login> {
        let crate::websocket::WsMessage::AuthRequest { username, password_hash, auth_key, challenge_response, login2, .. } = msg else { return None };
        Some(Login {
            challenge: challenge.to_string(),
            response: auth_key.clone().filter(|k| !k.is_empty()).unwrap_or_else(|| password_hash.clone()),
            uses_challenge: *challenge_response,
            new: login2.clone(),
            salt: salt.to_string(),
            username: username.clone(),
        })
    }

    /// The old kind alone.
    pub fn old(challenge: &str, response: &str, uses_challenge: bool) -> Login {
        Login { challenge: challenge.into(), response: response.into(), uses_challenge, new: None, salt: String::new(), username: None }
    }

    #[cfg(test)]
    pub fn response(&self) -> &str {
        &self.response
    }

    /// Whether checking a password may take a moment: then not in an async task.
    pub fn is_slow(&self) -> bool {
        self.new.as_ref().is_some_and(|a| a.kind == Kind::Password)
    }

    /// Makes the keys of all of a server's passwords before one of them is compared, so that
    /// how long the answer takes says nothing of which users exist. All but the changed ones
    /// were made at the start (`warm`).
    pub fn warm<'a>(&self, hashes: impl Iterator<Item = &'a String>) {
        if self.is_slow() {
            warm(&self.salt, hashes);
        }
    }

    /// Whether this login was made with `secret`, compared in constant time.
    pub fn fits(&self, secret: Secret) -> Option<Fits> {
        if let Some(answer) = &self.new {
            return check(secret, &self.salt, answer, &self.challenge, self.username.as_deref()).map(|proof| Fits(Some(proof)));
        }
        let (Secret::PasswordHash(stored) | Secret::AuthKey(stored)) = secret;
        let right = if self.uses_challenge {
            constant_time_eq(crate::websocket::hash_with_challenge(stored, &self.challenge).as_bytes(), self.response.as_bytes())
        } else {
            constant_time_eq(stored.as_bytes(), self.response.as_bytes())
        };
        right.then_some(Fits(None))
    }
}

/// The server's check of a login that fits its certificate (`Answer::binding`, which the
/// connection compares first): its own proof for the reply, or `None`.
fn check(secret: Secret, salt: &str, answer: &Answer, challenge: &str, username: Option<&str>) -> Option<String> {
    let kind = match secret {
        Secret::PasswordHash(_) => Kind::Password,
        Secret::AuthKey(_) => Kind::Key,
    };
    if answer.kind != kind || answer.nonce.len() != 64 {
        return None;
    }
    let (_, sent) = answer_with_nonce(secret, &Offer { salt: salt.into() }, challenge, &answer.binding, username, &answer.nonce)?;
    constant_time_eq(answer.proof.as_bytes(), sent.proof(Side::Client).as_bytes()).then(|| sent.proof(Side::Server))
}

/// Makes the keys of these passwords (`websocket::hash_password`) ahead of their use.
pub fn warm<'a>(salt: &str, hashes: impl Iterator<Item = &'a String>) {
    for hash in hashes {
        password_key(hash, salt);
    }
}

/// The slow key of a password, kept once made. One is made at a time, so a burst of logins
/// costs one core at most. Nothing is dropped: a server only ever makes its own passwords'
/// keys, whatever it is sent, and a client those its user typed.
fn password_key(hash: &str, salt: &str) -> [u8; 32] {
    static KEPT: Mutex<BTreeMap<(String, String), [u8; 32]>> = Mutex::new(BTreeMap::new());
    static MAKING: Mutex<()> = Mutex::new(());
    let of = (salt.to_string(), hash.to_string());
    let kept = || KEPT.lock().unwrap_or_else(|e| e.into_inner()).get(&of).copied();
    if let Some(key) = kept() {
        return key;
    }
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(key) = kept() {
        return key;
    }
    let key = derive(hash, salt, ITERATIONS);
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).insert(of, key);
    key
}

fn derive(hash: &str, salt: &str, iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    let iterations = std::num::NonZeroU32::new(iterations).expect("not zero");
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, iterations, salt.as_bytes(), hash.as_bytes(), &mut key);
    key
}

/// What a client says when the server gave no proof, or a wrong one, after accepting a login.
pub const NO_PROOF: &str = "The server took the login but couldn't prove it knows the password itself. Someone may be intercepting this connection; nothing more was sent to it.";

/// What a client says when a server it has never seen refuses the login: a wrong password
/// and someone in between look the same from here.
pub fn refused_by_unknown(error: &str, cert: &crate::platform::danger_rustls::LoginCert) -> String {
    format!(
        "{}. This is the first connection to {}: either the password or key is wrong, or someone is intercepting it. The certificate's fingerprint is {}.",
        error.trim_end_matches('.'), cert.host_port, cert.fingerprint
    )
}

/// What a client that asks (`Way::Ask`) says, under the server's name and fingerprint.
pub const ASK: &str = "This Clay has never been connected to from here, and it offers only the login of older Clays, which someone in between could pass on and be logged in with. \
    Updating it to v1.8.29 or later removes this question.";

/// What a client that can't ask says of a `Way::Ask` server.
pub fn ask_refused(cert: &crate::platform::danger_rustls::LoginCert) -> String {
    format!(
        "{} has never been connected to from here and offers only the login of Clays before v{FIRST_VERSION}, which someone in between could misuse. \
         Update that Clay, or connect to it once with a console or GUI and confirm its certificate ({}).",
        cert.host_port, cert.fingerprint
    )
}

/// The first version with this login.
pub const FIRST_VERSION: &str = "1.8.29";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::danger_rustls::LoginCert;

    const CHALLENGE: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn door() -> Door {
        Door::new("aa11", true)
    }

    fn hash() -> String {
        crate::websocket::hash_password("correct horse")
    }

    #[test]
    fn a_login_is_taken_by_the_server_it_was_made_for_only() {
        let (hash, door) = (hash(), door());
        for (secret, wrong) in [
            (Secret::PasswordHash(&hash), Secret::PasswordHash("another")),
            (Secret::AuthKey("the-key"), Secret::AuthKey("another")),
        ] {
            let (answer, sent) = answer(secret, &door.offer(), CHALLENGE, &door.binding, Some("alice")).unwrap();
            let proof = check(secret, &door.salt, &answer, CHALLENGE, Some("alice")).expect("the right secret");
            assert!(sent.server_proved(Some(&proof)));
            assert!(!sent.server_proved(None) && !sent.server_proved(Some("")) && !sent.server_proved(Some(&answer.proof)), "the client's own proof sent back is none");
            assert!(check(wrong, &door.salt, &answer, CHALLENGE, Some("alice")).is_none(), "another secret");
            assert!(check(secret, &door.salt, &answer, "another challenge", Some("alice")).is_none());
            assert!(check(secret, &door.salt, &answer, CHALLENGE, Some("bob")).is_none() && check(secret, &door.salt, &answer, CHALLENGE, None).is_none());
            let other = Answer { binding: "bb22".into(), ..answer.clone() };
            assert!(check(secret, &door.salt, &other, CHALLENGE, Some("alice")).is_none(), "another certificate");
        }
        // A key's answer is no password's, and no offer worth answering means no answer.
        let (key, _) = answer(Secret::AuthKey(&hash), &door.offer(), CHALLENGE, &door.binding, None).unwrap();
        assert!(check(Secret::PasswordHash(&hash), &door.salt, &key, CHALLENGE, None).is_none());
        for salt in ["", "abc", "zz112233445566778899aabbccddeeff"] {
            assert!(answer(Secret::PasswordHash(&hash), &Offer { salt: salt.into() }, CHALLENGE, "x", None).is_none(), "{salt:?}");
        }
        assert!(answer(Secret::AuthKey("k"), &door.offer(), "", "x", None).is_none(), "no challenge");
    }

    #[test]
    fn an_old_login_goes_only_where_the_certificate_is_known() {
        let cert = |known| Some(LoginCert { host_port: "h:9000".into(), fingerprint: "aa".into(), known });
        let offer = door().offer();
        for (offered, cert, local, expected) in [
            (true, cert(false), false, Way::New),
            (true, cert(true), false, Way::New),
            (true, None, true, Way::New),
            (false, cert(true), false, Way::Old),
            (false, cert(false), false, Way::Ask),
            (false, cert(false), true, Way::Old),
            (false, None, true, Way::Old),
        ] {
            let server = Server { cert, local };
            assert_eq!(way(offered.then_some(&offer), &server), expected, "offered {offered}, {server:?}");
        }
    }

    /// The Android app makes the same answer in Java (Login2.java): the same table through
    /// both. The Java half needs a JDK, and says so where there is none.
    #[test]
    fn the_android_app_makes_the_same_login() {
        let table = include_str!("../tests/android/login2.txt");
        let mut cases = 0;
        for line in table.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            cases += 1;
            let w: Vec<&str> = line.split_whitespace().map(|w| if w == "-" { "" } else { w }).collect();
            let [kind, secret, salt, challenge, nonce, binding, username, client, server] = w[..] else { panic!("{line}") };
            let secret = if kind == "password" { Secret::PasswordHash(secret) } else { Secret::AuthKey(secret) };
            let (answer, sent) = answer_with_nonce(secret, &Offer { salt: salt.into() }, challenge, binding, Some(username), nonce).unwrap();
            assert_eq!((answer.proof.as_str(), sent.proof(Side::Server).as_str()), (client, server), "{line}");
        }
        assert!(cases >= 4);

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let out = std::env::temp_dir().join(format!("clay-login2-java-{}", std::process::id()));
        let built = std::process::Command::new("javac").arg("-d").arg(&out)
            .arg(root.join("android/app/src/main/java/com/clay/mudclient/Login2.java"))
            .arg(root.join("tests/android/Login2Test.java"))
            .output();
        let Ok(built) = built else {
            println!("no javac here: Login2.java not run");
            return;
        };
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let ran = std::process::Command::new("java").arg("-cp").arg(&out).arg("com.clay.mudclient.Login2Test")
            .arg(root.join("tests/android/login2.txt")).output().expect("java");
        let _ = std::fs::remove_dir_all(&out);
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
        assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), format!("{cases} cases"));
    }
}
