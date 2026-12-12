//! What this machine's Clay starts as: the Preferred Interface and the default server
//! (user request 2026-11-21). Kept in `~/.clay/client.dat` on the machine that starts
//! Clay and written only by the program running there - never in settings.dat, never on
//! the wire: an attached GUI's other settings are the server's, these are its own
//! machine's ("on a per host basis and not stored on the main instance").
//!
//! ```text
//! [client]
//! preferred_interface=gui        tui | gui | web-gui; absent = Clay's own default
//! default_server=host:port       absent = none
//! connection=ssh                 ssh | direct; absent = direct
//! ssh_user=name                  the SSH login (absent = this machine's user name)
//! ssh_port=22                    absent = 22
//! [server:host:port]
//! username=...                   a clay_multi server's account
//! password=ENC:...               encrypted as world passwords are (secure.key)
//! auth_key=ENC:...
//! [ssh:user@host:sshport]        an SSH login's own secrets (user request 2026-12-12)
//! key=ENC:...                    a pasted private key (PEM); ssh-agent and ~/.ssh when none
//! key_passphrase=ENC:...
//! password=ENC:...               the SSH account's password
//! ```
//!
//! **When it applies** (user rulings 2026-11-21 and 2026-12-03): to a start whose command
//! line names no host - a bare `clay`, the desktop launcher, `clay --gui`, `clay
//! --console` - which takes, in order, this machine's running Clay through its pipe
//! (src/sshpipe.rs; only while its SSH Pipe is on), else the default server here (Direct,
//! or SSH to its pipe, by its Connection Type), else a standalone Clay ([`resolve_attach`]).
//! `--local` is the pipe or an error, `--standalone` a Clay of its own. A host on the
//! command line is used as given - with the login saved for it here, unless
//! `CLAY_PASSWORD`/`CLAY_AUTH_KEY` say otherwise. A login is kept per server
//! (`host:port`), so every Direct attach to a server with one saved uses it: the default
//! server, `--gui=host`, `/server host` and a relaunch.

use std::collections::BTreeMap;
use std::path::PathBuf;

pub const FILE: &str = "client.dat";
/// Every key client.dat keeps encrypted.
const SECRET_KEYS: &[&str] = &["password", "auth_key", "key", "key_passphrase"];
/// The port a server address without one means (as `--console=host` and `--gui=host`).
pub const DEFAULT_PORT: u16 = 9000;
/// The SSH port a default server reached over SSH has when none is given.
pub const DEFAULT_SSH_PORT: u16 = 22;

/// How the Remote Server page's default server is reached (its Connection Type).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connection {
    /// The Clay port, with the password or auth key saved for it.
    #[default]
    Direct,
    /// SSH to the host, then its SSH Pipe (no Clay password).
    Ssh,
}

impl Connection {
    /// In select order (the user's "SSH or Direct").
    pub const ALL: [Connection; 2] = [Connection::Ssh, Connection::Direct];

    /// The name client.dat and the WebView page use.
    pub fn name(self) -> &'static str {
        match self {
            Connection::Direct => "direct",
            Connection::Ssh => "ssh",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Connection::Direct => "Direct",
            Connection::Ssh => "SSH",
        }
    }

    pub fn from_name(s: &str) -> Option<Connection> {
        Connection::ALL.into_iter().find(|c| s.trim().eq_ignore_ascii_case(c.name()))
    }
}

/// How a client attaches to another Clay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Via {
    /// The Clay port at this address (`[ws[s]://]host[:port][/path]`).
    Direct(String),
    /// SSH to this target, then its SSH Pipe.
    Ssh(crate::ssh::SshTarget),
}

/// The interfaces a Clay on this machine can start in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    Tui,
    Gui,
    WebGui,
}

impl Interface {
    /// Every one, in the order a select lists them.
    pub const ALL: [Interface; 3] = [Interface::Tui, Interface::Gui, Interface::WebGui];
    /// The order a start falls back in when the preferred one can't run here.
    pub const FALLBACK: [Interface; 3] = [Interface::Gui, Interface::WebGui, Interface::Tui];

    /// The name client.dat and the wire use.
    pub fn name(self) -> &'static str {
        match self {
            Interface::Tui => "tui",
            Interface::Gui => "gui",
            Interface::WebGui => "web-gui",
        }
    }

    /// What a select shows (the user's words: "TUI, gui, or web gui").
    pub fn label(self) -> &'static str {
        match self {
            Interface::Tui => "TUI",
            Interface::Gui => "GUI",
            Interface::WebGui => "Web GUI",
        }
    }

    /// From a name or a label, case-insensitively (`console` is the TUI).
    pub fn from_name(s: &str) -> Option<Interface> {
        let s = s.trim();
        Interface::ALL.into_iter().find(|i| s.eq_ignore_ascii_case(i.name()) || s.eq_ignore_ascii_case(i.label()))
            .or_else(|| s.eq_ignore_ascii_case("console").then_some(Interface::Tui))
    }

    /// The command-line flag that starts it.
    pub fn flag(self) -> &'static str {
        match self {
            Interface::Tui => "--console",
            Interface::Gui => "--gui",
            Interface::WebGui => "--web-gui",
        }
    }
}

/// The login saved for one server. Empty strings are "none".
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ServerLogin {
    pub username: String,
    pub password: String,
    pub auth_key: String,
}

/// What `{:?}` shows of a secret: whether there is one, never what it is (a log line or a
/// panic message must not carry a password; webview_gui.rs's `InheritedAuth` does the same).
fn redacted(secret: &str) -> &'static str {
    if secret.is_empty() { "" } else { "<redacted>" }
}

impl std::fmt::Debug for ServerLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerLogin")
            .field("username", &self.username)
            .field("password", &redacted(&self.password))
            .field("auth_key", &redacted(&self.auth_key))
            .finish()
    }
}

impl ServerLogin {
    pub fn is_empty(&self) -> bool {
        self.username.is_empty() && self.password.is_empty() && self.auth_key.is_empty()
    }

    /// The user name, when one is saved.
    pub fn username(&self) -> Option<&str> {
        Some(self.username.as_str()).filter(|u| !u.is_empty())
    }

    pub fn password(&self) -> Option<&str> {
        Some(self.password.as_str()).filter(|p| !p.is_empty())
    }

    pub fn auth_key(&self) -> Option<&str> {
        Some(self.auth_key.as_str()).filter(|k| !k.is_empty())
    }
}

/// What is saved for one SSH login (`[ssh:user@host:port]`): a pasted private key, its
/// passphrase and the account's password, tried in that order before Clay asks
/// (`ssh::SshCredentials::for_target`). Empty strings are "none".
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SshLogin {
    pub key: String,
    pub key_passphrase: String,
    pub password: String,
}

impl std::fmt::Debug for SshLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshLogin")
            .field("key", &redacted(&self.key))
            .field("key_passphrase", &redacted(&self.key_passphrase))
            .field("password", &redacted(&self.password))
            .finish()
    }
}

impl SshLogin {
    pub fn is_empty(&self) -> bool {
        self.key.is_empty() && self.key_passphrase.is_empty() && self.password.is_empty()
    }
}

/// A pasted key as it is kept: Windows line ends made Unix ones, the ends trimmed.
pub fn normalize_key_text(key: &str) -> String {
    key.replace("\r\n", "\n").replace('\r', "\n").trim().to_string()
}

/// The name an SSH login's secrets are kept under: `user@host:port`, the host
/// lower-cased. The SSH port is part of it and the Clay port is not: over SSH the Clay is
/// reached through its pipe, so a hand-typed `--gui=user@host --ssh` finds them too.
pub fn ssh_key(target: &crate::ssh::SshTarget) -> String {
    format!("{}@{}:{}", target.user, target.host.to_lowercase(), target.ssh_port)
}

/// The name a server's login is kept under: `host:port`, lower-cased, the port 9000 when
/// none is given, any scheme and web path left off - what `--console=host`'s pin and the
/// native GUI's `Target::key` are kept under too. Empty for an empty address.
pub fn server_key(addr: &str) -> String {
    let addr = addr.trim();
    if addr.is_empty() {
        return String::new();
    }
    let rest = addr.split_once("://").map(|(_, r)| r).unwrap_or(addr);
    let host_port = rest.split('/').next().unwrap_or(rest);
    let host_port = if let Some(v6) = host_port.strip_prefix('[') {
        match v6.split_once(']') {
            Some((h, after)) if after.starts_with(':') => format!("[{h}]{after}"),
            Some((h, _)) => format!("[{h}]:{DEFAULT_PORT}"),
            None => host_port.to_string(),
        }
    } else {
        match host_port.rsplit_once(':') {
            Some((h, _)) if !h.contains(':') => host_port.to_string(),
            Some(_) => format!("[{host_port}]:{DEFAULT_PORT}"), // a bare IPv6 address
            None => format!("{host_port}:{DEFAULT_PORT}"),
        }
    };
    host_port.to_lowercase()
}

/// Whether `addr` holds only what an address is made of: ASCII letters and digits and
/// `. - _ : / [ ] %` (a name or address, a port, a `ws://` scheme, a web path, an IPv6
/// zone). The value goes into a command line, the log and the WebView page, so nothing
/// else - no space, quote, backslash or control character - is ever kept.
pub fn valid_address(addr: &str) -> bool {
    !addr.is_empty() && addr.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:/[]%".contains(c))
}

/// What the Remote Server page edits: the default server, how it is reached, and its login.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ServerPage {
    /// The host, with a web path after it when the server has one (`host/path`). Blank:
    /// no default server.
    pub host: String,
    pub connection: Connection,
    /// Direct: the Clay port. Blank is 9000.
    pub port: String,
    /// Direct: a clay_multi server's account.
    pub username: String,
    pub password: String,
    pub auth_key: String,
    /// SSH: the login name (blank: this machine's user name) and port (blank: 22).
    pub ssh_user: String,
    pub ssh_port: String,
    /// SSH: a pasted private key, its passphrase and the account's password, kept for
    /// this SSH login (`[ssh:user@host:port]`).
    pub ssh_key: String,
    pub ssh_key_passphrase: String,
    pub ssh_password: String,
}

impl std::fmt::Debug for ServerPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerPage")
            .field("host", &self.host)
            .field("connection", &self.connection)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &redacted(&self.password))
            .field("auth_key", &redacted(&self.auth_key))
            .field("ssh_user", &self.ssh_user)
            .field("ssh_port", &self.ssh_port)
            .field("ssh_key", &redacted(&self.ssh_key))
            .field("ssh_key_passphrase", &redacted(&self.ssh_key_passphrase))
            .field("ssh_password", &redacted(&self.ssh_password))
            .finish()
    }
}

/// The Server page as a page that is never given the stored secrets edits it (the WebView
/// GUI's, `ClientConf::set_server_page_edit`): a secret is `None` when it wasn't typed.
#[derive(Clone, Default)]
pub struct ServerPageEdit {
    pub host: String,
    pub connection: Connection,
    pub port: String,
    pub username: String,
    pub ssh_user: String,
    pub ssh_port: String,
    /// `None`: keep what is saved for this server. `Some`: this one ("" removes it).
    pub password: Option<String>,
    pub auth_key: Option<String>,
    /// The SSH login's secrets, the same way: `None` keeps what is saved for that login.
    pub ssh_key: Option<String>,
    pub ssh_key_passphrase: Option<String>,
    pub ssh_password: Option<String>,
    /// Drop what is saved for this server and its SSH login first (the page's Forget).
    pub forget: bool,
}

impl ServerPage {
    /// The address it names (`host:port[/path]`), or `None` with no host. A port typed
    /// into the Host field (`host:4000`) is used when the Port field is blank.
    pub fn address(&self) -> Result<Option<String>, String> {
        let host = self.host.trim();
        if host.is_empty() {
            return Ok(None);
        }
        if host.chars().any(char::is_whitespace) {
            return Err("A host has no spaces.".to_string());
        }
        if !valid_address(host) {
            return Err("A host has only letters, digits and . - _ : / [ ] %".to_string());
        }
        let (hostpart, path) = match host.find('/') {
            Some(i) if !host[..i].ends_with(':') => (&host[..i], &host[i..]),
            _ => (host, ""),
        };
        let typed_port = self.port.trim();
        if !typed_port.is_empty() {
            match typed_port.parse::<u16>() {
                Ok(p) if p > 0 => {}
                _ => return Err(format!("'{typed_port}' is not a port (1-65535).")),
            }
        }
        let has_port = match hostpart.strip_prefix('[') {
            Some(v6) => v6.split_once(']').is_some_and(|(_, after)| after.starts_with(':')),
            None => hostpart.rsplit_once(':').is_some_and(|(h, _)| !h.contains(':')),
        };
        let addr = if has_port {
            if !typed_port.is_empty() {
                // `host:4000` with a Port too: the Port field wins.
                let bare = match hostpart.strip_prefix('[') {
                    Some(v6) => format!("[{}]", v6.split_once(']').map(|(h, _)| h).unwrap_or(v6)),
                    None => hostpart.rsplit_once(':').map(|(h, _)| h.to_string()).unwrap_or_default(),
                };
                format!("{bare}:{typed_port}{path}")
            } else {
                format!("{hostpart}{path}")
            }
        } else {
            let port = if typed_port.is_empty() { DEFAULT_PORT.to_string() } else { typed_port.to_string() };
            let hostpart = if hostpart.contains(':') && !hostpart.starts_with('[') { format!("[{hostpart}]") } else { hostpart.to_string() };
            format!("{hostpart}:{port}{path}")
        };
        Ok(Some(addr))
    }

    /// The SSH target it names for an SSH connection, or `None` with no host: the host
    /// alone (no port, no web path - the SSH Port field is the port), the SSH user or this
    /// machine's user name, the SSH port or 22.
    pub fn ssh_target(&self) -> Result<Option<crate::ssh::SshTarget>, String> {
        let host = self.host.trim();
        if host.is_empty() {
            return Ok(None);
        }
        if host.chars().any(char::is_whitespace) {
            return Err("A host has no spaces.".to_string());
        }
        if !valid_address(host) || host.contains('/') || host.contains(':') {
            return Err("An SSH host is a name or an address alone: its port goes in SSH Port.".to_string());
        }
        let user = self.ssh_user.trim();
        if user.contains(['@', ':']) || !user.chars().all(|c| c.is_ascii_alphanumeric() || "._-$\\".contains(c)) {
            return Err(format!("'{user}' is not an SSH user name."));
        }
        let typed_port = self.ssh_port.trim();
        let ssh_port = if typed_port.is_empty() {
            DEFAULT_SSH_PORT
        } else {
            match typed_port.parse::<u16>() {
                Ok(p) if p > 0 => p,
                _ => return Err(format!("'{typed_port}' is not a port (1-65535).")),
            }
        };
        let user = if user.is_empty() { crate::ssh::local_os_username() } else { user.to_string() };
        Ok(Some(crate::ssh::SshTarget { user, host: host.to_string(), ssh_port }))
    }
}

/// The Server page's help, in every interface that has one.
pub const SERVER_PAGE_HELP: &[&str] = &[
    "Remote Server - this machine's default server",
    "",
    "`clay`, `clay --gui` and `clay --console` with no host",
    "attach to the Clay already running on this machine",
    "when its SSH Pipe is on, else to this server, else",
    "run a Clay of their own (`--standalone` always does).",
    "",
    "Host: the other Clay's name or address. Blank: no",
    "  default server.",
    "Connection Type:",
    "  Direct: Clay's web port, with its password or key.",
    "    Port: its web port (9000 when blank); a web path",
    "      goes after the host (host/path).",
    "    Username: only for a multiuser (clay_multi) server.",
    "    Password / Clay Auth Key: its login. The key is",
    "      tried first, then the password; without either",
    "      Clay asks.",
    "  SSH: an SSH login to the host, then that Clay's SSH",
    "    Pipe: no Clay password. Its SSH Pipe must be on,",
    "    and the SSH user must be the account that runs it.",
    "    SSH User: blank is your user name here.",
    "    SSH Port: blank is 22.",
    "    SSH Private Key: a key to paste (PEM). Blank:",
    "      ssh-agent's keys, then ~/.ssh/id_*.",
    "    Key Passphrase: the pasted key's, if it has one.",
    "    SSH Password: the SSH account's password, tried",
    "      when no key is accepted. Without one Clay asks",
    "      when it connects.",
];

/// A bare `/server` where nothing starts Clay on this machine (a browser; app.js's copy is
/// pinned to this one).
pub const SERVER_PAGE_ELSEWHERE: &str = "A bare /server sets the default server of a machine that starts Clay, in its GUI or console; a browser starts no Clay, so it has none.";

/// A [`Via`] as a message names it.
pub fn via_label(via: &Via) -> String {
    match via {
        Via::Direct(addr) => addr.clone(),
        Via::Ssh(t) => format!("{} over SSH", t.spec()),
    }
}

/// This machine's client.dat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientConf {
    /// `None`: Clay's own default (the GUI where a window can open, else the console).
    pub preferred: Option<Interface>,
    /// `host:port[/path]`, empty for none.
    pub default_server: String,
    /// How the default server is reached.
    pub connection: Connection,
    /// The SSH login name and port for an SSH connection; empty for the defaults.
    pub ssh_user: String,
    pub ssh_port: String,
    /// Logins by `server_key`.
    pub servers: BTreeMap<String, ServerLogin>,
    /// SSH logins' secrets by `ssh_key`.
    pub ssh_logins: BTreeMap<String, SshLogin>,
}

fn path() -> PathBuf {
    crate::clay_config_path(FILE)
}

/// Tests that write client.dat (one per test process, `get_home_dir`'s temp home) hold
/// this, or two of them running at once would read each other's file.
#[cfg(test)]
pub(crate) static FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl ClientConf {
    /// Read client.dat's text; secrets are decrypted with this machine's key. An `ENC:`
    /// value this machine can't decrypt (another machine's file, a replaced secure.key) is
    /// no secret at all: used as a literal password it would be refused at every start,
    /// and five refusals ban this address on the server. An address with anything but
    /// address characters (`valid_address`) is dropped the same way.
    pub fn parse(text: &str) -> ClientConf {
        fn secret(stored: &str) -> String {
            let plain = crate::persistence::decrypt_password(stored);
            if stored.starts_with("ENC:") && plain == stored { String::new() } else { plain }
        }
        let mut conf = ClientConf::default();
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_string();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            if section == "client" {
                match k {
                    "preferred_interface" => conf.preferred = Interface::from_name(v),
                    "default_server" if valid_address(v) => conf.default_server = v.to_string(),
                    "connection" => conf.connection = Connection::from_name(v).unwrap_or_default(),
                    "ssh_user" if v.chars().all(|c| c.is_ascii_alphanumeric() || "._-$\\".contains(c)) => conf.ssh_user = v.to_string(),
                    "ssh_port" if v.parse::<u16>().is_ok_and(|p| p > 0) => conf.ssh_port = v.to_string(),
                    _ => {}
                }
            } else if let Some(server) = section.strip_prefix("server:").filter(|s| valid_address(s.trim())) {
                let login = conf.servers.entry(server_key(server)).or_default();
                match k {
                    "username" => login.username = v.chars().filter(|c| !c.is_control()).collect(),
                    "password" => login.password = secret(v),
                    "auth_key" => login.auth_key = secret(v),
                    _ => {}
                }
            } else if let Some(target) = section.strip_prefix("ssh:").and_then(|t| crate::ssh::parse_ssh_target(t.trim()).ok())
                .filter(|t| t.host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)))
            {
                let login = conf.ssh_logins.entry(ssh_key(&target)).or_default();
                match k {
                    "key" => login.key = normalize_key_text(&secret(v)),
                    "key_passphrase" => login.key_passphrase = secret(v),
                    "password" => login.password = secret(v),
                    _ => {}
                }
            }
        }
        conf.servers.retain(|k, l| !k.is_empty() && !l.is_empty());
        conf.ssh_logins.retain(|_, l| !l.is_empty());
        conf
    }

    /// client.dat's text, secrets encrypted.
    pub fn to_text(&self) -> String {
        let mut text = String::from("# This machine's Clay start-up choices (Settings > General's Preferred Interface,\n# Settings > Remote). Written by Clay; the passwords and keys are encrypted.\n[client]\n");
        if let Some(i) = self.preferred {
            text.push_str(&format!("preferred_interface={}\n", i.name()));
        }
        if !self.default_server.is_empty() {
            text.push_str(&format!("default_server={}\n", self.default_server));
        }
        if self.connection != Connection::Direct {
            text.push_str(&format!("connection={}\n", self.connection.name()));
        }
        if !self.ssh_user.is_empty() {
            text.push_str(&format!("ssh_user={}\n", self.ssh_user));
        }
        if !self.ssh_port.is_empty() {
            text.push_str(&format!("ssh_port={}\n", self.ssh_port));
        }
        for (server, login) in &self.servers {
            if server.is_empty() || login.is_empty() {
                continue;
            }
            text.push_str(&format!("\n[server:{server}]\n"));
            if !login.username.is_empty() {
                text.push_str(&format!("username={}\n", login.username));
            }
            if !login.password.is_empty() {
                text.push_str(&format!("password={}\n", crate::persistence::encrypt_password(&login.password)));
            }
            if !login.auth_key.is_empty() {
                text.push_str(&format!("auth_key={}\n", crate::persistence::encrypt_password(&login.auth_key)));
            }
        }
        for (name, login) in &self.ssh_logins {
            if login.is_empty() {
                continue;
            }
            text.push_str(&format!("\n[ssh:{name}]\n"));
            for (k, v) in [("key", &login.key), ("key_passphrase", &login.key_passphrase), ("password", &login.password)] {
                if !v.is_empty() {
                    text.push_str(&format!("{k}={}\n", crate::persistence::encrypt_password(v)));
                }
            }
        }
        text
    }

    /// Whether every secret line of client.dat's `text` is encrypted.
    fn secrets_encrypted(text: &str) -> bool {
        text.lines().filter_map(|l| l.trim().split_once('='))
            .filter(|(k, _)| SECRET_KEYS.contains(&k.trim()))
            .all(|(_, v)| v.trim().starts_with("ENC:"))
    }

    pub fn load() -> ClientConf {
        std::fs::read_to_string(path()).map(|t| ClientConf::parse(&t)).unwrap_or_default()
    }

    /// Write client.dat (owner-only: it holds credentials), unless it already says this
    /// with every secret encrypted (a file written by hand is rewritten encrypted).
    pub fn save(&self) -> Result<(), String> {
        if let Ok(text) = std::fs::read_to_string(path()) {
            if ClientConf::secrets_encrypted(&text) && ClientConf::parse(&text) == *self {
                return Ok(());
            }
        }
        // A secret that couldn't be encrypted is never written in the clear (a pasted key
        // would also break the file into lines).
        let text = self.to_text();
        if !ClientConf::secrets_encrypted(&text) {
            return Err(format!("Couldn't save {}: a password or key could not be encrypted.", path().display()));
        }
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // A file made by hand keeps its mode through a write (`write_secret_file` sets the
        // mode only on a file it creates): owner-only before a secret goes into it.
        #[cfg(unix)]
        if p.exists() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("Couldn't save {}: {e}", p.display()))?;
        }
        crate::util::write_secret_file(&p, text.as_bytes())
            .map_err(|e| format!("Couldn't save {}: {e}", p.display()))
    }

    /// What is saved for the SSH login `target`, if anything.
    pub fn ssh_login(&self, target: &crate::ssh::SshTarget) -> Option<SshLogin> {
        self.ssh_logins.get(&ssh_key(target)).filter(|l| !l.is_empty()).cloned()
    }

    /// The login saved for the server at `addr`, if any.
    pub fn login_for(&self, addr: &str) -> Option<ServerLogin> {
        self.servers.get(&server_key(addr)).filter(|l| !l.is_empty()).cloned()
    }

    /// The default server, if one is set.
    pub fn default_server(&self) -> Option<&str> {
        Some(self.default_server.trim()).filter(|s| !s.is_empty())
    }

    /// How the default server is reached, if one is set.
    pub fn default_via(&self) -> Option<Via> {
        let addr = self.default_server()?;
        match self.connection {
            Connection::Direct => Some(Via::Direct(addr.to_string())),
            Connection::Ssh => self.server_page().ssh_target().ok().flatten().map(Via::Ssh),
        }
    }

    /// The Server page as this file has it.
    pub fn server_page(&self) -> ServerPage {
        let ssh = ServerPage {
            connection: self.connection,
            ssh_user: self.ssh_user.clone(),
            ssh_port: if self.ssh_port.is_empty() { DEFAULT_SSH_PORT.to_string() } else { self.ssh_port.clone() },
            ..ServerPage::default()
        };
        let Some(addr) = self.default_server() else { return ServerPage { port: DEFAULT_PORT.to_string(), ..ssh } };
        let (hostport, path) = match addr.find('/') {
            Some(i) => (&addr[..i], &addr[i..]),
            None => (addr, ""),
        };
        let (host, port) = match hostport.strip_prefix('[') {
            Some(v6) => match v6.split_once(']') {
                Some((h, after)) => (format!("[{h}]"), after.strip_prefix(':').unwrap_or("").to_string()),
                None => (hostport.to_string(), String::new()),
            },
            None => match hostport.rsplit_once(':') {
                Some((h, p)) if !h.contains(':') => (h.to_string(), p.to_string()),
                _ => (hostport.to_string(), String::new()),
            },
        };
        let login = self.login_for(addr).unwrap_or_default();
        let page = ServerPage {
            host: format!("{host}{path}"),
            port: if port.is_empty() { DEFAULT_PORT.to_string() } else { port },
            username: login.username,
            password: login.password,
            auth_key: login.auth_key,
            ..ssh
        };
        let ssh_login = page.ssh_target().ok().flatten().and_then(|t| self.ssh_login(&t)).unwrap_or_default();
        ServerPage {
            ssh_key: ssh_login.key,
            ssh_key_passphrase: ssh_login.key_passphrase,
            ssh_password: ssh_login.password,
            ..page
        }
    }

    /// Take the Server page's values: the default server and that server's login. A blank
    /// Host clears the default and keeps every saved login.
    pub fn set_server_page(&mut self, page: &ServerPage) -> Result<(), String> {
        let Some(addr) = page.address()? else {
            self.default_server.clear();
            return Ok(());
        };
        let ssh_target = if page.connection == Connection::Ssh { page.ssh_target()? } else { None };
        if [&page.ssh_key, &page.ssh_key_passphrase, &page.ssh_password].iter().any(|s| s.contains('\0')) {
            return Err("An SSH key or password has no NUL characters.".to_string());
        }
        self.connection = page.connection;
        self.ssh_user = page.ssh_user.trim().to_string();
        self.ssh_port = match page.ssh_port.trim() {
            p if p.is_empty() || p == DEFAULT_SSH_PORT.to_string() => String::new(),
            p => p.to_string(),
        };
        if page.username.chars().any(char::is_control) {
            return Err("A user name has no control characters.".to_string());
        }
        let key = server_key(&addr);
        let login = ServerLogin {
            username: page.username.trim().to_string(),
            password: page.password.clone(),
            auth_key: page.auth_key.trim().to_string(),
        };
        if login.is_empty() {
            self.servers.remove(&key);
        } else {
            self.servers.insert(key, login);
        }
        // The SSH login's secrets go with an SSH connection only: a Direct page has no
        // such rows, and leaves what is saved for SSH logins alone.
        if let Some(target) = ssh_target {
            let ssh_login = SshLogin {
                key: normalize_key_text(&page.ssh_key),
                key_passphrase: page.ssh_key_passphrase.clone(),
                password: page.ssh_password.clone(),
            };
            if ssh_login.is_empty() {
                self.ssh_logins.remove(&ssh_key(&target));
            } else {
                self.ssh_logins.insert(ssh_key(&target), ssh_login);
            }
        }
        self.default_server = addr;
        Ok(())
    }

    /// The same from a page that was never given the stored secrets (the WebView GUI's):
    /// a secret it didn't supply stays as saved **for that same server** - a page that
    /// changes the host never moves one server's login to another - and `forget` drops
    /// what is saved for it first.
    pub fn set_server_page_edit(&mut self, edit: &ServerPageEdit) -> Result<(), String> {
        let base = ServerPage {
            host: edit.host.clone(),
            connection: edit.connection,
            port: edit.port.clone(),
            username: edit.username.clone(),
            ssh_user: edit.ssh_user.clone(),
            ssh_port: edit.ssh_port.clone(),
            ..Default::default()
        };
        let Some(addr) = base.address()? else {
            self.default_server.clear();
            return Ok(());
        };
        let saved = if edit.forget { ServerLogin::default() } else { self.login_for(&addr).unwrap_or_default() };
        let saved_ssh = match base.ssh_target() {
            Ok(Some(t)) if !edit.forget => self.ssh_login(&t).unwrap_or_default(),
            _ => SshLogin::default(),
        };
        self.set_server_page(&ServerPage {
            password: edit.password.clone().unwrap_or(saved.password),
            auth_key: edit.auth_key.clone().unwrap_or(saved.auth_key),
            ssh_key: edit.ssh_key.clone().unwrap_or(saved_ssh.key),
            ssh_key_passphrase: edit.ssh_key_passphrase.clone().unwrap_or(saved_ssh.key_passphrase),
            ssh_password: edit.ssh_password.clone().unwrap_or(saved_ssh.password),
            ..base
        })
    }
}

/// What can run on this machine for a start: each interface's build and, for the GUIs,
/// whether a window can open here; for the TUI, whether there is a terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Can {
    pub tui: bool,
    pub gui: bool,
    pub web_gui: bool,
}

impl Can {
    pub fn has(self, i: Interface) -> bool {
        match i {
            Interface::Tui => self.tui,
            Interface::Gui => self.gui,
            Interface::WebGui => self.web_gui,
        }
    }

    /// This start: a foreground terminal for the TUI; for the GUIs, the build and
    /// `platform::gui_can_open` (not over SSH, a display listening).
    pub fn at_start() -> Can {
        let window = crate::platform::GUI_BUILT && crate::platform::gui_can_open();
        Can {
            tui: crate::platform::console_can_run(),
            gui: cfg!(feature = "native-gui") && window,
            web_gui: cfg!(feature = "webview-gui") && window,
        }
    }

    /// What a Settings page offers (the user's "only provide which options are
    /// available"): the TUI always, since any start from a terminal can run it; a GUI
    /// only when it is built in and a window can open in this session.
    pub fn for_settings() -> Can {
        Can { tui: true, ..Can::at_start() }
    }
}

/// The interfaces a Settings page offers, in select order.
pub fn offered() -> Vec<Interface> {
    let can = Can::for_settings();
    Interface::ALL.into_iter().filter(|i| can.has(*i)).collect()
}

/// What a bare start of this build opens with no preference saved: the GUI where a window
/// can be shown, else the console (main.rs's own default, which this mirrors).
pub fn clay_default(can: Can) -> Interface {
    if can.gui {
        Interface::Gui
    } else if can.web_gui {
        Interface::WebGui
    } else {
        Interface::Tui
    }
}

/// The interface a bare start opens: the preferred one when it can run here, else the
/// first of GUI, Web GUI and TUI that can, else Clay's own default (which then says why
/// it can't run).
pub fn pick_interface(preferred: Option<Interface>, can: Can) -> Interface {
    match preferred {
        Some(p) if can.has(p) => p,
        Some(_) => Interface::FALLBACK.into_iter().find(|i| can.has(*i)).unwrap_or_else(|| clay_default(can)),
        None => clay_default(can),
    }
}

/// What a select shows: the saved choice when it is offered, else what a bare start here
/// would open.
pub fn shown_preference(conf: &ClientConf) -> Interface {
    let offered = offered();
    match conf.preferred {
        Some(p) if offered.contains(&p) => p,
        _ => {
            let pick = pick_interface(conf.preferred, Can::for_settings());
            if offered.contains(&pick) { pick } else { offered.first().copied().unwrap_or(Interface::Tui) }
        }
    }
}

/// A Settings page's Save of the select: `chosen` is written only when it differs from
/// what was shown, so a page that offered less than the saved choice (Settings over SSH
/// offers no GUI) never overwrites it.
pub fn save_preference(conf: &mut ClientConf, shown: Interface, chosen: Interface) -> bool {
    if chosen == shown {
        return false;
    }
    conf.preferred = Some(chosen);
    true
}

/// What a start with no host on its command line asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartAsk {
    /// The interface it named (`--console`, `--gui`, `--web-gui`), if any.
    pub named: Option<Interface>,
    /// `--local`: this machine's running Clay through its pipe, or an error.
    pub local: bool,
    /// `--standalone`: a Clay of its own.
    pub standalone: bool,
    /// A TinyFugue world or option on the command line, which a Clay of its own runs.
    pub tf_given: bool,
}

/// How a start with no host on its command line runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    /// Attached to this machine's running Clay through its pipe.
    Local,
    /// Attached to the default server.
    Server(Via),
    /// A Clay of its own.
    Standalone,
}

/// The interface (`None`: nothing named and no preference saved, so main's own default
/// decides) and the way such a start runs (user rulings 2026-12-03): `--standalone` a Clay
/// of its own; `--local` the pipe, else the error `pipe` carries; a TinyFugue world or
/// option a Clay of its own; otherwise the pipe when there is one (`pipe`, found at start;
/// no error when there isn't), else the default server, else a Clay of its own.
pub fn resolve_attach(ask: StartAsk, conf: &ClientConf, can: Can, pipe: Result<(), String>) -> Result<(Option<Interface>, How), String> {
    if ask.local && ask.standalone {
        return Err("--local and --standalone can't be used together.".to_string());
    }
    if ask.local && ask.tf_given {
        return Err("--local attaches to the Clay running here; a TinyFugue world or option needs a Clay of its own.".to_string());
    }
    let how = if ask.standalone || (ask.tf_given && !ask.local) {
        How::Standalone
    } else if ask.local {
        pipe.map(|_| How::Local)?
    } else if pipe.is_ok() {
        How::Local
    } else if let Some(via) = conf.default_via() {
        How::Server(via)
    } else {
        How::Standalone
    };
    let iface = match ask.named {
        Some(named) => Some(named),
        None if conf.preferred.is_some() || how != How::Standalone => Some(pick_interface(conf.preferred, can)),
        None => None,
    };
    Ok((iface, how))
}

// What a start with no host turned into (`--gui=host:port`, `--gui=user@host:22 --ssh`,
// `--gui --local`), for an attached relaunch: such a start has no host on its command line,
// and a relaunch must come back attached the same way.
static RESOLVED_ATTACH: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Record how this start attached when its command line named no host.
pub fn note_resolved_attach(iface: Interface, how: &How) {
    let args = match how {
        How::Local => vec![iface.flag().to_string(), "--local".to_string()],
        How::Server(Via::Direct(addr)) => vec![format!("{}={addr}", iface.flag())],
        How::Server(Via::Ssh(t)) => vec![format!("{}={}", iface.flag(), t.spec()), "--ssh".to_string()],
        How::Standalone => return,
    };
    let _ = RESOLVED_ATTACH.set(args);
}

/// This process's command line (without the program) for an attached relaunch: as it was
/// started, with the attach a start with no host resolved to in place of its bare
/// interface flag, so `/reload`, `/reload --console` and an update come back attached to
/// the same Clay.
pub fn launch_args() -> Vec<String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    with_resolved(args, RESOLVED_ATTACH.get())
}

fn with_resolved(mut args: Vec<String>, resolved: Option<&Vec<String>>) -> Vec<String> {
    if let Some(resolved) = resolved {
        let has_host = args.iter().any(|a| a.starts_with("--console=") || a.starts_with("--gui=") || a.starts_with("--web-gui="));
        if !has_host {
            args.retain(|a| !matches!(a.as_str(), "--console" | "--gui" | "--web-gui" | "--local"));
            args.extend(resolved.iter().cloned());
        }
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Can = Can { tui: true, gui: true, web_gui: true };

    #[test]
    fn a_server_is_kept_under_host_and_port() {
        assert_eq!(server_key("Example.com"), "example.com:9000");
        assert_eq!(server_key("example.com:4000"), "example.com:4000");
        assert_eq!(server_key("wss://example.com:4000/clay"), "example.com:4000");
        assert_eq!(server_key("example.com/stealth"), "example.com:9000");
        assert_eq!(server_key("[::1]:4000"), "[::1]:4000");
        assert_eq!(server_key("[::1]"), "[::1]:9000");
        assert_eq!(server_key("::1"), "[::1]:9000");
        assert_eq!(server_key("  "), "");
    }

    #[test]
    fn the_server_page_names_an_address() {
        let page = |host: &str, port: &str| ServerPage { host: host.into(), port: port.into(), ..Default::default() };
        assert_eq!(page("", "9000").address(), Ok(None));
        assert_eq!(page("example.com", "").address(), Ok(Some("example.com:9000".into())));
        assert_eq!(page("example.com", "4000").address(), Ok(Some("example.com:4000".into())));
        assert_eq!(page("example.com:4000", "").address(), Ok(Some("example.com:4000".into())));
        assert_eq!(page("example.com:4000", "5000").address(), Ok(Some("example.com:5000".into())));
        assert_eq!(page("example.com/stealth", "4000").address(), Ok(Some("example.com:4000/stealth".into())));
        assert_eq!(page("::1", "").address(), Ok(Some("[::1]:9000".into())));
        assert!(page("example.com", "x").address().is_err());
        assert!(page("example.com", "70000").address().is_err());
        assert!(page("a host", "").address().is_err());
    }

    #[test]
    fn the_file_round_trips_with_its_secrets_encrypted() {
        let mut conf = ClientConf { preferred: Some(Interface::Gui), ..Default::default() };
        conf.set_server_page(&ServerPage {
            host: "Mud.Example".into(),
            port: "4000".into(),
            username: "alice".into(),
            password: "pw-secret".into(),
            auth_key: "key-secret".into(),
            ..Default::default()
        }).unwrap();
        let text = conf.to_text();
        assert!(!text.contains("pw-secret") && !text.contains("key-secret"), "{text}");
        assert!(text.contains("password=ENC:") && text.contains("auth_key=ENC:"), "{text}");
        assert!(text.contains("[server:mud.example:4000]"), "{text}");
        let back = ClientConf::parse(&text);
        assert_eq!(back, conf);
        assert_eq!(back.default_server(), Some("Mud.Example:4000"));
        let login = back.login_for("mud.example:4000").unwrap();
        assert_eq!((login.username(), login.password(), login.auth_key()), (Some("alice"), Some("pw-secret"), Some("key-secret")));
        assert_eq!(back.login_for("mud.example"), None, "another port is another server");
        let page = back.server_page();
        assert_eq!((page.host.as_str(), page.port.as_str(), page.password.as_str()), ("Mud.Example", "4000", "pw-secret"));
    }

    #[test]
    fn a_blank_host_clears_the_default_and_keeps_the_logins() {
        let mut conf = ClientConf::default();
        conf.set_server_page(&ServerPage { host: "a.example".into(), password: "x".into(), ..Default::default() }).unwrap();
        conf.set_server_page(&ServerPage::default()).unwrap();
        assert_eq!(conf.default_server(), None);
        assert!(conf.login_for("a.example").is_some(), "kept for an attach by name");
        // A server saved with no login keeps none.
        conf.set_server_page(&ServerPage { host: "a.example".into(), ..Default::default() }).unwrap();
        assert!(conf.login_for("a.example").is_none());
        assert_eq!(conf.default_server(), Some("a.example:9000"));
    }

    #[test]
    fn a_secret_this_machine_cannot_decrypt_is_no_secret() {
        // Another machine's client.dat: valid base64 of a nonce and ciphertext this key
        // never made. Used as a literal it would be a wrong password at every start.
        let text = "[client]\ndefault_server=h.example:9000\n[server:h.example:9000]\nusername=bob\npassword=ENC:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\nauth_key=ENC:not-base64!\n";
        let conf = ClientConf::parse(text);
        let login = conf.login_for("h.example:9000").expect("the user name is kept");
        assert_eq!((login.username(), login.password(), login.auth_key()), (Some("bob"), None, None));
        // A plain value written by hand is still read (and encrypted at the next save).
        let conf = ClientConf::parse("[server:h.example:9000]\npassword=typed by hand\n");
        assert_eq!(conf.login_for("h.example").unwrap().password(), Some("typed by hand"));
    }

    #[test]
    fn debug_output_never_shows_a_secret() {
        let mut conf = ClientConf::default();
        conf.set_server_page(&ServerPage { host: "h.example".into(), username: "bob".into(), password: "pw-secret".into(), auth_key: "key-secret".into(), ..Default::default() }).unwrap();
        for shown in [format!("{conf:?}"), format!("{:?}", conf.server_page()), format!("{:?}", conf.login_for("h.example"))] {
            assert!(!shown.contains("pw-secret") && !shown.contains("key-secret"), "{shown}");
            assert!(shown.contains("<redacted>") && shown.contains("bob"), "{shown}");
        }
    }

    #[test]
    fn an_address_holds_only_address_characters() {
        for ok in ["mud.example", "mud.example:4000/stealth", "[fe80::1%eth0]:9000", "wss://mud.example:9000", "10.0.0.2"] {
            assert!(valid_address(ok), "{ok}");
        }
        for bad in ["", "a b", "a'b", "a\"b", "a\\b", "a<b", "a\u{1b}[2J", "a;b", "a\u{e9}"] {
            assert!(!valid_address(bad), "{bad:?}");
        }
        let page = |host: &str| ServerPage { host: host.into(), ..Default::default() };
        assert!(page("mud.example';alert(1)//").address().is_err());
        assert!(page("mud.example\\").address().is_err());
        // A file edited by hand: a bad address is dropped, not passed to a command line.
        let conf = ClientConf::parse("[client]\ndefault_server=h.example';x\n[server:h\"x:9000]\npassword=p\n");
        assert_eq!(conf.default_server(), None);
        assert!(conf.servers.is_empty());
        let mut conf = ClientConf::default();
        assert!(conf.set_server_page(&ServerPage { host: "h.example".into(), username: "bob\ndefault_server=evil".into(), ..Default::default() }).is_err());
        assert!(!ClientConf::parse("[server:h.example:9000]\nusername=a\u{7}b\npassword=p\n").login_for("h.example").unwrap().username.contains('\u{7}'));
    }

    #[test]
    fn a_page_without_the_secrets_keeps_them_for_the_same_server_only() {
        let mut conf = ClientConf::default();
        conf.set_server_page(&ServerPage { host: "a.example".into(), password: "pw-a".into(), auth_key: "key-a".into(), ..Default::default() }).unwrap();
        let edit = |host: &str| ServerPageEdit { host: host.into(), ..Default::default() };
        // Saved untouched: both stay.
        conf.set_server_page_edit(&edit("a.example")).unwrap();
        let login = conf.login_for("a.example").unwrap();
        assert_eq!((login.password(), login.auth_key()), (Some("pw-a"), Some("key-a")));
        // A typed password replaces it; the key it didn't type stays.
        conf.set_server_page_edit(&ServerPageEdit { password: Some("new".into()), ..edit("a.example") }).unwrap();
        let login = conf.login_for("a.example").unwrap();
        assert_eq!((login.password(), login.auth_key()), (Some("new"), Some("key-a")));
        // Another host never inherits it, and a.example's stays its own.
        conf.set_server_page_edit(&edit("b.example")).unwrap();
        assert_eq!(conf.default_server(), Some("b.example:9000"));
        assert!(conf.login_for("b.example").is_none());
        assert_eq!(conf.login_for("a.example").unwrap().password(), Some("new"));
        // Forget drops what is saved for the server named.
        conf.set_server_page_edit(&ServerPageEdit { forget: true, ..edit("a.example") }).unwrap();
        assert!(conf.login_for("a.example").is_none());
        // A blank host clears the default, as the full page does.
        conf.set_server_page_edit(&edit("")).unwrap();
        assert_eq!(conf.default_server(), None);
    }

    #[test]
    fn the_preferred_interface_falls_back_to_one_that_can_run() {
        assert_eq!(pick_interface(Some(Interface::Tui), ALL), Interface::Tui);
        assert_eq!(pick_interface(Some(Interface::WebGui), ALL), Interface::WebGui);
        // Over SSH: no window.
        let ssh = Can { tui: true, gui: false, web_gui: false };
        assert_eq!(pick_interface(Some(Interface::Gui), ssh), Interface::Tui);
        // The desktop launcher: no terminal.
        let launcher = Can { tui: false, gui: true, web_gui: false };
        assert_eq!(pick_interface(Some(Interface::Tui), launcher), Interface::Gui);
        // A Termux build: the WebView GUI and no native one.
        let termux = Can { tui: false, gui: false, web_gui: true };
        assert_eq!(pick_interface(Some(Interface::Gui), termux), Interface::WebGui);
        // Nothing can run: Clay's own default, which then says why.
        assert_eq!(pick_interface(Some(Interface::Gui), Can::default()), Interface::Tui);
        // No preference: the GUI where a window opens, else the console.
        assert_eq!(pick_interface(None, ALL), Interface::Gui);
        assert_eq!(pick_interface(None, ssh), Interface::Tui);
    }

    /// A start with no host (user rulings 2026-12-03): the pipe, else the default server,
    /// else a Clay of its own; `--local` the pipe or an error; `--standalone` its own.
    #[test]
    fn a_start_with_no_host_takes_the_pipe_then_the_default_server() {
        let no_pipe = || Err("no pipe".to_string());
        let bare = StartAsk::default();
        let mut conf = ClientConf::default();
        assert_eq!(resolve_attach(bare, &conf, ALL, no_pipe()), Ok((None, How::Standalone)), "nothing saved: Clay's own default");
        assert_eq!(resolve_attach(bare, &conf, ALL, Ok(())), Ok((Some(Interface::Gui), How::Local)), "a Clay running here with its pipe");
        conf.preferred = Some(Interface::Tui);
        assert_eq!(resolve_attach(bare, &conf, ALL, no_pipe()), Ok((Some(Interface::Tui), How::Standalone)));
        conf.default_server = "mud.example:9000".into();
        let direct = How::Server(Via::Direct("mud.example:9000".into()));
        assert_eq!(resolve_attach(bare, &conf, ALL, no_pipe()), Ok((Some(Interface::Tui), direct.clone())));
        assert_eq!(resolve_attach(bare, &conf, ALL, Ok(())), Ok((Some(Interface::Tui), How::Local)), "the pipe first");
        // `--gui`/`--console` with no host: the same order, in the interface named.
        let gui = StartAsk { named: Some(Interface::Gui), ..bare };
        assert_eq!(resolve_attach(gui, &conf, ALL, no_pipe()), Ok((Some(Interface::Gui), direct.clone())));
        assert_eq!(resolve_attach(gui, &conf, ALL, Ok(())), Ok((Some(Interface::Gui), How::Local)));
        // A TinyFugue world on the command line: this machine's own Clay.
        let tf = StartAsk { tf_given: true, ..bare };
        assert_eq!(resolve_attach(tf, &conf, ALL, Ok(())), Ok((Some(Interface::Tui), How::Standalone)));
        // --standalone: its own, whatever is running or saved.
        let own = StartAsk { standalone: true, ..gui };
        assert_eq!(resolve_attach(own, &conf, ALL, Ok(())), Ok((Some(Interface::Gui), How::Standalone)));
        // --local: the pipe, or the reason there is none - never the default server.
        let local = StartAsk { local: true, ..bare };
        assert_eq!(resolve_attach(local, &conf, ALL, Ok(())), Ok((Some(Interface::Tui), How::Local)));
        assert_eq!(resolve_attach(local, &conf, ALL, no_pipe()), Err("no pipe".to_string()));
        assert!(resolve_attach(StartAsk { standalone: true, ..local }, &conf, ALL, Ok(())).is_err());
        assert!(resolve_attach(StartAsk { tf_given: true, ..local }, &conf, ALL, Ok(())).is_err());
        // An SSH default server.
        conf.connection = Connection::Ssh;
        conf.ssh_user = "alice".into();
        conf.ssh_port = "2222".into();
        let ssh = How::Server(Via::Ssh(crate::ssh::SshTarget { user: "alice".into(), host: "mud.example".into(), ssh_port: 2222 }));
        assert_eq!(resolve_attach(bare, &conf, ALL, no_pipe()), Ok((Some(Interface::Tui), ssh)));
        conf.preferred = None;
        assert_eq!(resolve_attach(tf, &conf, ALL, no_pipe()), Ok((None, How::Standalone)));
    }

    /// The Connection Type and the SSH login read and write back, and a file from before
    /// them is Direct.
    #[test]
    fn the_connection_type_reads_back() {
        let conf = ClientConf::parse("[client]\ndefault_server=mud.example:9000\n");
        assert_eq!(conf.connection, Connection::Direct);
        assert_eq!(conf.default_via(), Some(Via::Direct("mud.example:9000".into())));
        let mut conf = ClientConf::default();
        let page = ServerPage {
            host: "mud.example".into(), connection: Connection::Ssh, port: "9000".into(),
            ssh_user: "alice".into(), ssh_port: "2222".into(), ..Default::default()
        };
        conf.set_server_page(&page).unwrap();
        let back = ClientConf::parse(&conf.to_text());
        assert_eq!(back, conf);
        assert_eq!(back.server_page().connection, Connection::Ssh);
        assert_eq!((back.server_page().ssh_user.as_str(), back.server_page().ssh_port.as_str()), ("alice", "2222"));
        assert_eq!(back.server_page().host, "mud.example");
        // An SSH host is a host alone.
        let bad = ServerPage { host: "mud.example/clay".into(), ..page.clone() };
        assert!(conf.set_server_page(&bad).is_err());
        let bad = ServerPage { ssh_port: "x".into(), ..page.clone() };
        assert!(conf.set_server_page(&bad).is_err());
        // The SSH port's default is kept as none.
        conf.set_server_page(&ServerPage { ssh_port: "22".into(), ..page }).unwrap();
        assert!(!conf.to_text().contains("ssh_port"));
        assert_eq!(conf.server_page().ssh_port, "22");
    }

    #[test]
    fn a_save_writes_the_preference_only_when_it_was_changed() {
        let mut conf = ClientConf { preferred: Some(Interface::Gui), ..Default::default() };
        // Settings over SSH offered no GUI and showed the TUI; Save with it unchanged.
        assert!(!save_preference(&mut conf, Interface::Tui, Interface::Tui));
        assert_eq!(conf.preferred, Some(Interface::Gui));
        assert!(save_preference(&mut conf, Interface::Gui, Interface::Tui));
        assert_eq!(conf.preferred, Some(Interface::Tui));
    }

    #[cfg(any(not(target_os = "android"), feature = "webview-gui"))]
    #[test]
    fn a_relaunch_keeps_the_attach_a_bare_start_resolved_to() {
        note_resolved_attach(Interface::Gui, &How::Server(Via::Direct("mud.example:9000".into())));
        let args = launch_args();
        assert_eq!(args.last().map(String::as_str), Some("--gui=mud.example:9000"));
        // `/reload --console` from it: the same server in the console.
        let switched = crate::platform::attached_switch_args(args, crate::platform::UiKind::Console);
        assert_eq!(switched.last().map(String::as_str), Some("--console=mud.example:9000"));
        // `clay --gui` that found the pipe comes back through it; over SSH with --ssh.
        let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let local = vec!["--gui".to_string(), "--local".to_string()];
        assert_eq!(with_resolved(s(&["--conf=x", "--gui"]), Some(&local)), s(&["--conf=x", "--gui", "--local"]));
        let switched = crate::platform::attached_switch_args(s(&["--gui", "--local"]), crate::platform::UiKind::Console);
        assert_eq!(switched, s(&["--console", "--local"]));
        let ssh = vec!["--gui=alice@mud.example:22".to_string(), "--ssh".to_string()];
        assert_eq!(with_resolved(s(&[]), Some(&ssh)), ssh);
        // A host on the command line is never replaced.
        assert_eq!(with_resolved(s(&["--gui=other:9000"]), Some(&local)), s(&["--gui=other:9000"]));
    }

    #[test]
    fn the_help_and_the_browsers_line_are_app_js_own() {
        let js = crate::http::WEB_APP_JS;
        assert!(js.contains(&format!("const SERVER_PAGE_ELSEWHERE = \"{SERVER_PAGE_ELSEWHERE}\";")));
        let quoted: Vec<String> = SERVER_PAGE_HELP.iter().map(|l| format!("'{}'", l.replace('\'', "\\'"))).collect();
        let entry = format!("        server: [\n            {}\n        ],", quoted.join(",\n            "));
        assert!(js.contains(&entry), "app.js popupHelpTexts.server is not clientconf::SERVER_PAGE_HELP");
    }

    #[test]
    fn names_and_labels_read_back() {
        for i in Interface::ALL {
            assert_eq!(Interface::from_name(i.name()), Some(i));
            assert_eq!(Interface::from_name(i.label()), Some(i));
        }
        assert_eq!(Interface::from_name("Console"), Some(Interface::Tui));
        assert_eq!(Interface::from_name("x"), None);
    }

    #[test]
    fn the_file_is_written_owner_only_and_read_back() {
        let _lock = FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let conf = ClientConf {
            preferred: Some(Interface::WebGui),
            default_server: "h.example:9000".into(),
            servers: [("h.example:9000".to_string(), ServerLogin { password: "p".into(), ..Default::default() })].into(),
            ..Default::default()
        };
        conf.save().unwrap();
        assert_eq!(ClientConf::load(), conf);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_file(path());
    }

    /// An SSH login's key, passphrase and password (user request 2026-12-12) are kept
    /// encrypted under `[ssh:user@host:port]`, read back for that login alone, hidden from
    /// `{:?}`, and a hand-written plain one is rewritten encrypted.
    #[test]
    fn an_ssh_logins_secrets_are_kept_encrypted_for_that_login() {
        let _lock = FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\nAAAA\n-----END OPENSSH PRIVATE KEY-----";
        let mut conf = ClientConf::default();
        let page = ServerPage {
            host: "Shell.Example".into(),
            connection: Connection::Ssh,
            ssh_user: "alice".into(),
            ssh_port: "2222".into(),
            ssh_key: format!("{key}\r\n").replace('\n', "\r\n"),
            ssh_key_passphrase: "unlock-it".into(),
            ssh_password: "sshpw".into(),
            ..ServerPage::default()
        };
        conf.set_server_page(&page).unwrap();
        let text = conf.to_text();
        assert!(text.contains("[ssh:alice@shell.example:2222]"), "{text}");
        for secret in ["unlock-it", "sshpw", "OPENSSH"] {
            assert!(!text.contains(secret), "{secret} in the clear: {text}");
        }
        assert!(ClientConf::secrets_encrypted(&text));
        let back = ClientConf::parse(&text);
        let target = crate::ssh::SshTarget { user: "alice".into(), host: "shell.example".into(), ssh_port: 2222 };
        let login = back.ssh_login(&target).expect("kept for alice@shell.example:2222");
        assert_eq!(login.key, key, "line ends made Unix ones");
        assert_eq!((login.key_passphrase.as_str(), login.password.as_str()), ("unlock-it", "sshpw"));
        assert!(back.ssh_login(&crate::ssh::SshTarget { ssh_port: 22, ..target.clone() }).is_none(), "another port is another login");
        assert!(back.ssh_login(&crate::ssh::SshTarget { user: "bob".into(), ..target.clone() }).is_none());
        let shown = back.server_page();
        assert_eq!((shown.ssh_key.as_str(), shown.ssh_password.as_str()), (key, "sshpw"), "the page shows them");
        let debug = format!("{login:?} {shown:?}");
        assert!(!debug.contains("sshpw") && !debug.contains("unlock-it") && !debug.contains("OPENSSH"), "{debug}");

        // Written by hand in the clear: read, and saved again encrypted.
        let plain = "[client]\n[ssh:alice@shell.example:2222]\npassword=handwritten\n";
        std::fs::create_dir_all(path().parent().unwrap()).unwrap();
        std::fs::write(path(), plain).unwrap();
        let loaded = ClientConf::load();
        assert_eq!(loaded.ssh_login(&target).unwrap().password, "handwritten");
        loaded.save().unwrap();
        let saved = std::fs::read_to_string(path()).unwrap();
        assert!(!saved.contains("handwritten") && ClientConf::secrets_encrypted(&saved), "{saved}");

        // The SSH password, a desktop login's: with no key saved, ssh-agent and ~/.ssh too.
        let creds = crate::ssh::SshCredentials::for_target(&target);
        assert_eq!(creds.password.as_deref(), Some("handwritten"));
        assert!(creds.use_agent && creds.try_default_key_files && creds.key_pem.is_none());
        let _ = std::fs::remove_file(path());
    }

    /// The WebView page's edit: a secret it didn't type stays as saved for that SSH login,
    /// Forget drops them, and a Direct page leaves SSH logins alone.
    #[test]
    fn the_webview_page_keeps_or_forgets_an_ssh_logins_secrets() {
        let mut conf = ClientConf::default();
        let edit = |ssh_password: Option<&str>, forget: bool| ServerPageEdit {
            host: "shell.example".into(),
            connection: Connection::Ssh,
            ssh_user: "alice".into(),
            ssh_password: ssh_password.map(str::to_string),
            forget,
            ..ServerPageEdit::default()
        };
        conf.set_server_page_edit(&ServerPageEdit { ssh_key: Some("KEYTEXT".into()), ..edit(Some("one"), false) }).unwrap();
        let target = crate::ssh::SshTarget { user: "alice".into(), host: "shell.example".into(), ssh_port: 22 };
        conf.set_server_page_edit(&edit(None, false)).unwrap();
        let kept = conf.ssh_login(&target).unwrap();
        assert_eq!((kept.key.as_str(), kept.password.as_str()), ("KEYTEXT", "one"), "untyped means kept");
        conf.set_server_page(&ServerPage { host: "shell.example".into(), connection: Connection::Direct, ..ServerPage::default() }).unwrap();
        assert!(conf.ssh_login(&target).is_some(), "a Direct page leaves the SSH login alone");
        conf.set_server_page_edit(&edit(None, true)).unwrap();
        assert!(conf.ssh_login(&target).is_none(), "Forget drops them");
    }
}
