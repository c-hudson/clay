//! `--gui=[user@]host[:clayport[:sshport]] --ssh`: the server reached through SSH,
//! as `--web-gui`/`--console` reach it (src/ssh.rs). The SSH session opens before any window
//! does, so a key's passphrase can be asked for on the terminal (the remote console's
//! rule); then each connection the client makes is a fresh channel of it, run as the
//! WebSocket itself (`core::net`): the server's SSH Pipe when it has one on (no password),
//! else its own loopback port, plain `ws://` - SSH encrypts - with the login it would take
//! on the server's machine. Nothing listens on this machine.

use std::io::IsTerminal;

use crate::ssh::{self, AuthContext, SshCredentials, SshLink, SshTarget};

/// Log in to SSH; the link every connection goes through, or what went wrong.
pub async fn start(target: SshTarget) -> Result<SshLink, String> {
    let creds = SshCredentials::desktop_default();
    let ctx = if std::io::stdin().is_terminal() { AuthContext::InteractiveTerminal } else { AuthContext::NonInteractive };
    let session = ssh::establish_session(&target, &creds, ctx).await.map_err(|e| ssh::render_ssh_error(&e))?;
    Ok(SshLink::new(target, creds, session))
}
