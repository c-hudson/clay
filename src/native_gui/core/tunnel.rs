//! `--gui=[user@]host[:sshport] --ssh`: the server reached through SSH, as
//! `--web-gui`/`--console` reach it (src/ssh.rs). The SSH session opens before any window
//! does, so a key's passphrase can be asked for on the terminal (the remote console's
//! rule); then each connection the client makes is a fresh channel of it to the server's
//! SSH Pipe, run as the WebSocket itself (`core::net`), plain `ws://` - SSH encrypts - with
//! no Clay password. Nothing listens on this machine.

use std::io::IsTerminal;

use crate::ssh::{self, AuthContext, SshCredentials, SshLink, SshTarget};

/// Log in to SSH; the link every connection goes through, or what went wrong.
pub async fn start(target: SshTarget) -> Result<SshLink, String> {
    let creds = SshCredentials::desktop_default();
    let ctx = if std::io::stdin().is_terminal() { AuthContext::InteractiveTerminal } else { AuthContext::NonInteractive };
    let session = ssh::establish_session(&target, &creds, ctx).await.map_err(|e| ssh::render_ssh_error(&e))?;
    Ok(SshLink::new(target, creds, session))
}
