# Connection Security — Release Notes

Clay's web server no longer answers unknown callers. Three changes, in order of how
likely they are to affect you.

## 1. The web UI moved to `/clay` (compatibility break)

The web interface is now served only under a stealth path prefix — by default
`http(s)://yourhost:9000/clay/`. Every other path is **silently dropped** for
non-localhost connections: no page, no 404, no response bytes at all. Port scanners
see a dead port instead of a login page.

**What breaks:**
- Bookmarks to `http(s)://yourhost:9000/` stop working from other machines. Use
  `http(s)://yourhost:9000/clay/` instead.
- Old Android APKs (built before knock support) can only connect from IPs on the
  allow list.

**Remedies, if you need the old behavior:**
- Set **Web Path** empty in Web Settings to restore legacy mode (UI at `/`, unknown
  paths get a 404 as before). This makes the server visible to scanners again.
- Or add the device's IP to the **WS Allow List**.
- Or update the Android app.

Localhost is unaffected: the GUI WebView and local browsers keep working at both `/`
and `/clay/` with zero configuration.

Repeatedly probing invalid paths still earns a ban under the existing two-strike rule —
**unless your address is on the WS Allow List.** Once an allow list is configured, the
server drops every non-listed connection before it can ever reach a probe-strike site
(see below), so a probe strike can only ever ban a legitimate, allow-listed caller —
never a scanner. Allow-listed addresses (and localhost) are therefore never banned for
bad paths, stale bookmarks, http/https typos, knock failures, or malformed requests;
they're still silently dropped, they just can't accumulate a ban from it. A bare `*` in
the allow list ("let anyone in") does **not** count as being "specifically listed" for
this purpose — it doesn't grant ban immunity. `/favicon.ico` and `/apple-touch-icon*`
are dropped without a strike for everyone, so browsers can't get you banned by asking
for an icon.

## 2. A configured allow list now hard-drops non-listed IPs at the TCP level

Previously the allow list only gated WebSocket password auth — the web pages were
still served to anyone. Now, when **WS Allow List** is non-empty, connections from
addresses that don't match it are dropped before anything is sent back: no TLS
handshake, no certificate, no HTTP redirect, no bytes. The event is recorded in
`~/.clay/remote.log` as `GATE-DROP` (it deliberately does *not* count as a ban strike).

Allow-list membership does **not** replace authentication — listed hosts still need a
password or auth key.

## 3. Android devices can knock in from anywhere with the auth key

An address that isn't on the allow list has exactly one way in: the Android app proves
possession of the **Auth Key** with an in-band preamble (CLAY-KNOCK v1) before any web
request. A successful knock admits the connection to the **WebSocket only** — the web
UI stays locked for non-listed addresses, and a knocked connection that asks for a page
gets dropped (`KNOCK-HTTP-DENIED`). The knock does not skip login: normal WebSocket auth
still follows.

The knock goes out before TLS, so its answer is built never to double as a login: since
1.7.40 a Clay server's login challenge is longer than any knock challenge, and the
Android app and the GUI refuse a knock challenge that looks like a login challenge
(before that, someone on the network path between a device holding an auth key and its
server could have used one to log in - update both ends).

The Android app knocks automatically whenever it has an auth key, over both `ws` and
`wss`, and falls back to a plain connection against older Clay servers. Regenerating or
revoking the key takes effect immediately, with no restart. A device that knocks
successfully but then fumbles the WebSocket password (e.g. the key was rotated on the
phone but the old key still knocks) is not struck for "not in allow list" — only the
login itself is rejected, so the device isn't banned out of its own recovery path.

**Auth summary:**

| Allow list | Password | Auth key |
|---|---|---|
| Not configured | Accepted from any address | Accepted |
| Configured, address matches | Accepted | Accepted |
| Configured, address doesn't match | Rejected | Accepted (knock → WebSocket only) |

On `clay_multi` every user's own auth key answers a knock (each is tried, in constant
time), so a user's phone knocks as it would at their own Clay. `clay_web` has no auth key
and no allow list: everyone may reach its page, and the stealth path, the bans and the
flood limit are what gate it.

### Connection floods

Every server variant counts new connections per address: more than 30 within 10 seconds
is a strike (`CONN-FLOOD` in `remote.log`), and strikes ban as described below. Loopback
and allow-listed addresses are never banned for it.

### clay_web has no password

The web gateway (`clay_web`) logs every visitor in without a password: the page connects
them to the one MUD world, which does its own login, and tells the MUD who they are with
the world's First Command (`REMOTE_HOST %host%`, `%host%` being the visitor's address).
What protects it is the stealth path, the bans and the flood limit above, and a cap of
five sessions per address (200 in all); its `web.dat` has no allow list. Every typed line
is text for the game: no Clay command, no settings, no files of the server's, no picture
upload, no GMCP. `clay_web` never makes a self-signed certificate: name a real one in
web.dat (`cert_file`, `key_file`) or it serves plain, unencrypted http to everyone -
fine for a game that is itself plain telnet on your own network, not for a public page.

## Ban rules

- **Path/connection probes** (bad paths, malformed requests, knock failures, TLS
  timeouts, http/https typos): 2 strikes = banned, *except* for localhost and
  allow-listed addresses (see above), which are never banned for these — only silently
  dropped.
- **Failed WebSocket password login**: 5 attempts = banned, for **everyone**, including
  allow-listed addresses — this is the one strike that actually protects something, so
  it doesn't get the allow-list exemption, but it gives more room than 2 for a typo
  before locking a legitimate device out. Only localhost is exempt.
- **A ban lasts until `/unban`, across reloads, updates, quits and reboots**: it is kept in
  `~/.clay/bans.dat`, one `<address> <banned at> <why>` line per ban. `/ban` lists them.
  `clay_multi` keeps the operator's `~/.clay/bans.dat` and `clay_web` a `bans.dat` beside
  `web.dat`; neither has `/unban`, so delete the line and restart (or send `SIGUSR1`).
  Strikes are not kept, and a successful login clears a host's accumulated strikes.
- To turn Clay's bans into firewall rules with fail2ban, see
  [README.fail2ban.md](README.fail2ban.md).

## Debugging

`~/.clay/remote.log` gains these events: `HTTP-DROP` (stealth path probe),
`GATE-DROP` (not on allow list), `GATE-TIMEOUT` (connected, sent nothing),
`TLS-ON-PLAIN` (a browser sent a TLS ClientHello to a plain-HTTP server — logged, never
struck; happens when a browser remembers HTTPS from an earlier `web_secure=true` run),
`KNOCK-OK` / `KNOCK-FAIL` / `KNOCK-BAD-MAGIC`, `KNOCK-HTTP-DENIED` (knocked connection
asked for a page), and `WS-PATH-DROP` (WebSocket upgrade at the wrong path).

`cargo test` never writes to your real `~/.clay/remote.log` — logging is a no-op in test
builds.

Design record, including the wire protocol: `SECURITY-ROADMAP.md`.

---

# Security-audit hardening (v1.1.x)

A follow-up audit tightened several areas beyond the incoming-connection surface above.
The user-visible changes:

## TLS connections are now pinned (trust-on-first-use)

When Clay connects *out* over TLS — to a MUD, to another Clay via the remote console, or
the WebView proxy — it now remembers the server's certificate the first time and checks
it every time after. Previously it accepted any certificate, which meant a network
attacker could silently intercept the connection (including the one that carries your
password and commands).

- **First connection:** silent. Clay records the certificate's fingerprint in
  `~/.clay/known_hosts.dat` and connects.
- **Later connections:** if the certificate is unchanged, silent. If it *changed*, Clay
  **blocks the connection** and shows you the old vs new fingerprint with a "trust new
  certificate" button. Click it only if you know the server's cert was legitimately
  renewed; otherwise it may be an interception attempt.

This works with self-signed certificates (Clay's own server and most MUDs use them), so
there's nothing to configure. To forget a pin, remove its line from
`~/.clay/known_hosts.dat`.

## Other fixes

- **Web client:** text from a MUD can no longer inject scripts into the web/mobile
  interface (an emoji-rendering XSS hole is closed).
- **Multiuser mode:** one user can no longer connect to, or see the server/login details
  of, another user's worlds; and changing a user's password now actually works (it
  previously locked the account out on the next login).
- **File permissions:** all files holding secrets (`secure.key`, `settings.dat`,
  `multiuser.dat`, `key.pem`, `known_hosts.dat`, the reload-state and audit-log files)
  are now owner-only (0600), and `~/.clay` is 0700. The auto-generated TLS private key
  was previously world-readable.
- **Media auto-download:** a MUD can no longer make Clay fetch arbitrary URLs — only
  `http`/`https` media URLs are allowed, and internal/loopback/`file://` targets are
  refused.
- **Links from a game (Pueblo):** a link's command is sent to the game as text and is
  never read as a Clay command, a TinyFugue command or an action, whatever it starts with.
  Only the running Clay can mark text as a link (its marks carry a random key), so text a
  game or another player sends cannot make itself one. A game's picture is fetched only
  from `http`/`https` addresses outside your own network.
- WebSocket frames are size-capped, credential comparisons are constant-time, and a few
  crash-resistance/logging issues were cleaned up.

**Known follow-up:** `cargo audit` flags a few dependencies (`rustls-webpki`, `idna`,
`time`) with advisories whose fixes require a larger dependency/toolchain upgrade,
tracked separately. Clay's certificate pinning does not exercise the vulnerable
`rustls-webpki` code paths.

Design record: `SECURITY-ROADMAP.md` (decision D7).

---

# Always-secure web server, no more Protocol setting

The `/web` settings no longer have a Protocol (Secure/Non-Secure) choice — the server is
now always TLS-encrypted for anyone connecting from outside this machine, automatically.

- **Nothing to configure.** On first use, Clay generates its own self-signed certificate
  and stores it (encrypted) in `settings.dat`, alongside your other settings.
- **Other Clay instances just work.** The remote console, another Clay's WebView, and
  the Android app all use the same trust-on-first-use pinning described above — they
  silently trust the certificate the first time and only ask you to confirm if it later
  changes. There's no extra step for this to work.
- **This machine (localhost) is never encrypted.** The desktop app's own window talks to
  the server over plain, unencrypted loopback — the same machine, so there's no network
  to intercept — which means it never shows you a certificate warning.
- **A plain web browser** connecting remotely will show a one-time "not secure" warning
  the first time, same as any self-signed certificate — that's expected. If you'd rather
  not see that, set **Custom Cert File** to Yes and point it at a CA-signed certificate.
- **`clay_web` is the one exception.** It never makes a self-signed certificate (its
  visitors are strangers' browsers, which warn about one, and in-app browsers refuse it):
  with `cert_file` and `key_file` in its web.dat it serves https; without them it serves
  plain http to everyone, unencrypted (its first start-up line says `http`).
- **The Auth Key field is now read-only** in `/web` settings; use the new **Modify Key**
  button to copy, regenerate, or delete it. Regenerating or deleting takes effect
  immediately, same as before.

Design record: `SECURITY-ROADMAP.md` (decision D8).

---

# Standalone (on-device) Android mode

The Android app can now run its own bundled Clay server on the phone instead of
connecting to one elsewhere — pick "Run on This Phone" at first launch, or switch later
in Settings.

- The on-device server binds **loopback only** (`127.0.0.1`), never the LAN — it's not
  reachable from other devices, so none of the allow-list/knock/ban machinery above
  applies to it or is needed for it.
- Its WebSocket password is a fresh random value generated by the app on every start and
  never leaves the device (it is never written to the server's settings.dat either);
  there's nothing to configure or remember.
- **Not available in this mode:** hot reload and the TLS proxy (already unsupported on
  Android/Termux generally — see `CLAUDE.md`). Standalone mode has no separate process to
  reload into and no remote MUD connections that would need the outbound TLS proxy.
  Everything else — worlds, actions, TF scripting, scrollback — works the same as remote
  mode.

# Router port mapping (UPnP) and the Windows Firewall rule

Two Remote Access helpers (`/web` → Remote Access, or `/reach`) change what can reach the
web server from outside:

- **Port Mapping (UPnP)** asks your router to forward the web port to this machine, which
  exposes the port to the whole internet. Off by default. Everything above stays in force
  for those connections: the stealth path (scanners see a dead port), the password, the
  allow list, the ban list and the knock. Turning the toggle off, changing the port or
  quitting removes the mapping; a hot reload keeps it; a crash leaves it until its one-hour
  lease expires (a router that only grants permanent leases keeps it until the next Clay
  start removes or re-adds it).
- **Add Firewall Rule** (Windows) adds an inbound Windows Defender Firewall rule for Clay's
  executable — per-program, TCP, all profiles — and removes any inbound rule for that
  executable that was there before, including the Block rule Windows creates when the
  first-run alert is cancelled. One UAC prompt, on the Windows machine's own screen. It
  only affects the Clay program; no port is opened for anything else.
- **Look Up Public IP** contacts `checkip.amazonaws.com` when you press it, and never on
  its own.

## Your Clay password on the network

Clay's own login password (and the device auth key) is never sent across a network
unencrypted, and never appears in a URL:

- Remote clients always reach the server over TLS (`https`/`wss`), in every server mode —
  the TUI, the desktop GUI, `-D` and `--multiuser`. Only connections from the same machine
  (the local GUI, the Android on-device server, a manual `ssh -L` forward's local end) and
  the SSH Pipe (below) use plain `ws`.
  Clay's clients will not fall back to plain `ws` for a remote host.
- The login is a challenge-response: the password itself is never sent, only a one-time
  answer to a random challenge. The server refuses a bare password hash or raw auth key
  from anywhere but the same machine.
- The server never sends its password to clients, not even to logged-in ones: the Web
  settings show only that a password is set. Leave the field blank to keep it.
- A new GUI window (note editor, `/window`) reuses the login of the window that opened it
  inside the same process; nothing is written to disk or put in a URL.

MUD world passwords are separate: they go to the MUD exactly as the MUD's own connection
requires (unencrypted on a non-SSL world).


# SSH Pipe: SSH logins without the Clay password

**Web Settings → SSH Pipe** (an On/Off switch, off by default) lets anyone logged in to the
server machine as the account running Clay use Clay without the Clay password. `clay
--console=host --ssh` and `clay --gui=host --ssh` (and the Android app's SSH Connection
Type, and the Termux WebView GUI's `--ssh`) then connect with nothing more than your SSH
login, and `clay`, `clay --gui` and `clay --console` started on that machine attach to it
the same way (`--local` insists on it). It works with the web server off and no Clay
password set at all. Over SSH it is the only way in: with the switch off, `--ssh` says so
and stops, and the Clay port with its password is the way to that Clay.

How it stays safe:

- Clay listens on a private socket (`~/.clay/sock/clay.sock` on Linux, macOS and Termux; a
  named pipe on Windows, whose name is random and kept in `~/clay/sock/pipe-name`). Only
  your own account can open it: the directory is closed to everyone else, the operating
  system tells Clay which account connected, and any other account is refused (logged
  as `PEER-REJECT` in `remote.log`).
- An SSH client reaches it by running `~/.clay/sock/bridge` (written by Clay; it runs
  `clay --ssh-bridge`) as you, through your SSH login. So your SSH key is the login. A Clay
  started on the same machine opens the socket itself; the operating system checks it the
  same way.
- Your account can already read `~/.clay`, including the key that decrypts the stored Clay
  password, so the pipe gives nobody anything they could not already get.
- Never for `clay_multi` or `clay_web`: every user of those servers shares one account.
- The local ends of the GUIs' and the Android app's SSH tunnels are locked to that one
  program (the native GUI has none; the WebView GUI's needs a per-run token in its URL,
  the Android app's `--ssh-proxy` a per-start token before any bytes), so another account
  or app on your computer or phone cannot ride the tunnel in.

One thing to check: an `authorized_keys` entry with a forced command (`command="..."`)
but without `restrict` or `no-port-forwarding` lets that key's holder ask for the SSH Pipe
too (the bridge is an SSH exec). Mark such keys `restrict`, or leave the SSH Pipe off.
To turn the pipe off for everyone at once, switch it off in Web Settings.


# Shell worlds give remote clients a shell

A world whose Type is **Shell** (see `docs/markdown/23-shell-worlds.md`) runs a terminal —
your login shell by default — on the machine where Clay runs, as the user running Clay.
Every client that can connect to that Clay can type into it: the local console, the
desktop GUI, the web/Android client and a remote console over SSH. This is the same reach
the existing `/sh` command gives those clients, but it bears repeating:

- **Do not create a shell world on a Clay instance you expose to a network you do not
  fully trust.** Anyone who gets past the login (or shares the session) has a shell as you.
- Shell worlds are not in the server builds (`clay_multi`, `clay_web`) at all — there a
  shell would run as the server operator on behalf of whoever is logged in.
- A shell world never reads or writes your clipboard through the terminal (OSC 52 is
  disabled), and its output is never logged or archived.

If you want Clay reachable remotely but without this exposure, simply do not define any
shell worlds; nothing else changes.
