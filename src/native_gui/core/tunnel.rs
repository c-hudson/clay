//! `--gui=[user@]host[:sshport] --ssh`: the server reached through SSH, as
//! `--web-gui`/`--console` reach it (src/ssh.rs). The SSH session opens before any window
//! does, so a key's passphrase can be asked for on the terminal (the remote console's
//! rule); then each connection the client makes is a fresh channel of it to the server's
//! SSH Pipe, run as the WebSocket itself (`core::net`), plain `ws://` - SSH encrypts - with
//! no Clay password. Nothing listens on this machine.
//!
//! A login that needs a password nobody gave (none saved on the Remote Server page, no
//! key accepted), or whose saved one was refused, still opens the window: the link waits,
//! and the window asks for the password (`Status::NeedSshPassword`, user request
//! 2026-12-12).

use std::io::IsTerminal;

use crate::ssh::{self, AuthContext, SshCredentials, SshLink, SshTarget};

/// Log in to SSH; the link every connection goes through (waiting for a password when it
/// needs one), or what went wrong.
pub async fn start(target: SshTarget) -> Result<SshLink, String> {
    let creds = SshCredentials::for_target(&target);
    let ctx = if std::io::stdin().is_terminal() { AuthContext::InteractiveTerminal } else { AuthContext::NonInteractive };
    match ssh::establish_session(&target, &creds, ctx).await {
        Ok(session) => Ok(SshLink::new(target, creds, session)),
        Err(e) if e.wants_password() => Ok(SshLink::waiting_for_password(target, creds, &e)),
        Err(e) => Err(ssh::render_ssh_error(&e)),
    }
}
