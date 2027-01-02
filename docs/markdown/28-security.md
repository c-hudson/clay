# Security

Clay's web server is how every other device reaches your Clay: the web page, the Android
app, the desktop GUI and the remote console all connect through its one port (9000 unless
you change it). It is off until you turn it on in Web Settings; the GUI running Clay
itself doesn't need it, and doesn't turn it on. This chapter explains what protects that port, how bans work, how Clay
checks the servers it connects out to, and the SSH Pipe. Settings are in `/web` (Web
Settings in every interface).

**This machine is always let in.** Connections from the same machine (`127.0.0.1`) skip
the gate, are never banned and use plain, unencrypted connections, since there is no
network to intercept. The desktop GUI's own window isn't one of them: it reaches the Clay
it runs through a private link inside the program, with no port at all.

## The web port

Every connection from another machine passes these checks, in order, before Clay answers
at all.

### The Web Path

The web interface is served only under a path, `/clay/` unless you change **Web Path**:
`https://yourhost:9000/clay/`. A request for any other path is dropped without a reply,
not even an error page, so a port scanner sees a dead port. Each such request is also a
strike toward a ban (see "Bans").

- **Set the Web Path to something nobody would guess.** `clay` is the default and no
  secret. With your own path, every crawler that tries the usual pages earns a strike,
  and only people you've given the address can find the login page.
- **`/favicon.ico` and `/apple-touch-icon*` are dropped without a strike,** because
  browsers ask for them on their own.
- **An empty Web Path** serves the interface at `/` and answers other paths with an
  ordinary "not found". Scanners can see the server again, so only do this if you must.

### The allow list

**WS Allow List** is a comma-separated list of addresses (`192.168.1.100`), patterns
(`192.168.1.*`) or host names. Empty, the default, means any address may reach the login.

- **When the list isn't empty, an address that doesn't match it is dropped before
  anything is sent back:** no encryption handshake, no certificate, no page. This is
  logged as `GATE-DROP` and is never a strike.
- **Being on the list doesn't log anyone in.** A listed address still needs the password
  or the auth key.
- **A listed address that logs in with the password is remembered** for this run of
  Clay: until another address logs in or Clay restarts, it reconnects without the
  password. Only an entry that names the address (an exact address or a pattern) earns
  this; a bare `*` lets anyone reach the login but remembers nobody, and this machine's own
  address is never remembered. A web page of another site, open in a browser there, always
  has to log in.
- **A host name counts only if it leads back to the address.** Clay looks up the address's
  name, then checks that the name has that address (`DNS-MISMATCH` in the log when not).
  A host whose provider doesn't set that up needs its address on the list instead.

### The auth key and the knock

The **Auth Key** (Web Settings, **Modify Key** to copy, regenerate or delete it) is a
long random key for your own devices. The Android app and the desktop GUI can use it
instead of the password.

An address that isn't on the allow list has exactly one way in: the knock. Before
anything else, the app proves it holds the auth key with a short exchange (CLAY-KNOCK),
and Clay lets that one connection through:

- **To the app connection only.** The web page stays closed to an address not on the
  list, and a knocked connection that asks for a page is dropped (`KNOCK-HTTP-DENIED`).
- **It isn't a login.** The app still logs in with the key afterwards.
- **It is automatic.** The Android app knocks whenever it has an auth key, and connects
  without knocking to a Clay too old to answer. Regenerating or deleting the key takes
  effect at once, without a restart.
- **A device whose knock works but whose login fails** (say, the key was changed in one
  place and not the other) has only its login refused. It isn't struck for "not on the
  allow list", so it can't ban itself out of its own fix.
- **The knock's answer can never be used as a login.** Clay's login challenge is longer
  than any knock challenge, and the apps refuse a knock challenge that looks like a login
  challenge. Before 1.7.40 someone on the network between a device with an auth key and
  its server could have done this, so update both ends if either is older.

**Who can log in, and how:**

| Allow list | Password | Auth key |
|---|---|---|
| Empty | Accepted from any address | Accepted |
| Set, the address matches | Accepted | Accepted |
| Set, the address doesn't match | Refused | Accepted (after a knock; the app only, never the page) |

With no **Password** set, nobody can log in with a password; the auth key and the SSH
Pipe still work.

### Encryption

**Every connection from another machine is encrypted.** There is nothing to set up:

- **On first use Clay makes its own self-signed certificate** and keeps it, encrypted, in
  `settings.dat`.
- **Clay's own clients** (the remote console, the desktop GUI, the Android app) accept it
  the first time and check it every time after (see "Connecting out").
- **A plain web browser** shows a one-time "not secure" warning for a self-signed
  certificate. To avoid it, set **Custom Cert File** to Yes and give a certificate signed
  by a real authority (**Cert File**, **Key File**).
- **This machine is never encrypted,** so a GUI or browser attached on the same machine
  never shows a certificate warning.

### Your Clay password on the network

Clay's password and the auth key never cross a network unencrypted, and never appear in a
web address:

- **Clay's clients never use an unencrypted connection to another machine**, and won't
  fall back to one. Only the same machine and the SSH Pipe (whose SSH connection is
  already encrypted) connect without Clay's own encryption.
- **The password itself is never sent.** Logging in answers a one-time random challenge.
- **A login is good for one server only** (v1.8.29 and later, on both sides). Clay's own
  consoles, GUIs and the Android app tie it to the certificate they see, and the server
  proves that it knows the password too. Someone who intercepts the connection can't pass
  the login on, can't pose as your server, and needs a slow calculation for every password
  they want to try. A browser can't do this; see below.
  The server refuses a bare password hash or raw key from anywhere but this machine.
- **The server never sends its password to anyone,** not even to a logged-in client: Web
  Settings only shows that one is set. Leave the field blank to keep it.
- **A new GUI window** (the note editor, `/window`) reuses the login of the window that
  opened it, inside the same program; nothing goes to disk or into an address.

A MUD world's password is separate: it goes to the MUD the way the MUD's own connection
does (unencrypted, unless the world uses SSL).

**Choose a long password.** Clay says so when you set one that is easy to guess (under 12
characters, or a common one), and `/info` shows it. It still works, but four unrelated words
are far better.

**Browsers are protected by their own certificate warning.** On a first visit, someone who
intercepts the connection could send you a page of their own, so check the certificate
before you accept it, or use one of Clay's own programs on networks you don't trust.

**A proxy that handles HTTPS in front of Clay** shows its own certificate, so Clay's
programs refuse to log in through it (`WS-BIND-MISMATCH` in `remote.log`). Give Clay the same
certificate under **Custom Cert File**, or let the proxy pass the connection through
untouched.

### Changing the password or the auth key

Changing or clearing the password, regenerating or deleting the auth key, or importing
settings that change either **ends every other session at once**, whichever of the two it
used, and forgets the remembered address:

- **A device whose login is still good** comes back by itself; any other has to log in
  again. After regenerating the key, give the new one to each device that used the old one.
- **What stays:** the session that made the change, and those that need no password: the
  SSH Pipe, a Clay attached on the same machine, and the desktop GUI's own windows.
- **Saving Web Settings without changing them** ends nothing.
- **On `clay_multi`,** a user's new key ends that user's other sessions. A password edited
  in `password.dat` counts at the next login; restart the server to end the old sessions.

### Other web sites

A page of another web site can't use your browser to reach a Clay on the same machine:
its connection is refused (`WS-ORIGIN-REJECT`). If you run a reverse proxy on Clay's
machine, have it pass on the browser's own `Host` header, or Clay takes its own page for
another site's.

## Bans

Clay counts strikes against each address and bans it after:

- **Two probes**, any mix of:
  - a request for a path outside the Web Path;
  - a malformed request;
  - a failed knock;
  - an encrypted connection started and never finished;
  - more than 30 new connections in 10 seconds (`CONN-FLOOD`).
- **Five wrong passwords.**

A banned address is dropped the moment it connects, and can't log in on a connection it
already had open. Any one connection gets ten logins at most. Who is never banned:

- **This machine**, for anything.
- **For probes only:** an address that a specific allow-list entry matches, or the one
  remembered after a login. Once there is an allow list, every other address is dropped
  before it can probe at all, so a probe strike could only ever ban you. Wrong passwords
  still count for these addresses: that is the strike that protects something.

**A ban lasts until you remove it**, across reloads, updates, quits and restarts:

- **`/ban`** lists the bans, **`/unban <address>`** removes one.
- **They are kept in `~/.clay/bans.dat`**, one line per ban: the address, when, and why.
- **Strikes aren't kept,** and a successful login clears an address's strikes.
- **The server builds have no `/unban`.** `clay_multi` keeps its bans in the operator's
  `~/.clay/bans.dat` and `clay_web` in a `bans.dat` beside its `web.dat`. To unban,
  delete the address's line, then restart the server or send it `SIGUSR1`.

To turn Clay's bans into firewall rules, so a banned address can't even see the port, see
`README.fail2ban.md` in the source repository.

## Connecting out: certificate pinning

When Clay connects out over an encrypted connection, it remembers the server's
certificate the first time and checks it every time after, the way SSH remembers host
keys. That covers MUD worlds using SSL and every connection to another Clay (the remote
console, the GUIs and the Android app).

- **The first connection** is silent: Clay saves the certificate's fingerprint in
  `~/.clay/known_hosts.dat` and connects. To another Clay it is saved only once the server
  has proved that it knows your password or key.
- **A first connection to a Clay older than v1.8.29 asks you first,** since that one can't
  prove itself. Compare the fingerprint shown with the **Certificate** line of `/info` on a
  newer server, or connect once from a network you trust. `clay --grep` and `/import` can't
  ask, so they refuse and show the fingerprint.
- **If a first login is refused,** the password is wrong or someone is intercepting the
  connection; the message shows the fingerprint to compare.
- **If the certificate later changes,** Clay blocks the connection and shows the old and
  new fingerprints, with a **Trust new certificate** button. Press it only if you know
  the server's certificate was renewed; otherwise someone may be intercepting the
  connection.
- **Self-signed certificates work,** as most MUDs and Clay's own server use them. To
  forget a server, delete its line from `known_hosts.dat`.

## The SSH Pipe

**Web Settings > SSH Pipe** (off by default) lets the account running Clay use it
without the Clay password:

- **Over SSH:** `clay --console=host --ssh`, `clay --gui=host --ssh`,
  `clay --grep=host --ssh` and the Android app's SSH connection type log in with nothing
  but your SSH login. It works with the web
  server off and no Clay password set. Over SSH this is the only way in: with the switch
  off, `--ssh` says so and stops.
- **On the same machine:** `clay`, `clay --gui` and `clay --console` attach to the
  running Clay through it (`--local` insists on it), and `clay --grep` with no host
  searches it.

**An SSH password** (the Remote Server page's SSH Password, or one Clay asked for) is
sent only to the SSH login it was saved or typed for. Clay first asks the server which
logins it takes, so a server that takes only keys is never sent a password. Clay pins an
SSH host's key the first time it sees it, silently, so the first password question for a
host shows the key's `SHA256:` fingerprint: compare it with the server's own
(`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` there) before typing. Declining the
question forgets that key again. A typed password is never written to disk; a restart
(`/reload`, `/update`) hands it to the new Clay through a pipe on Unix (the environment on
Windows).

`/remote` lists an SSH login under the address it came from, as your SSH server reports
it, and a Clay attached on the same machine as 127.0.0.1. The address is only shown: it
is never used to decide who gets in.

**Why it's safe:**

- **Only your own account can open it.** Clay listens on a private socket
  (`~/.clay/sock/clay.sock`; on Windows a named pipe with a random name). The folder is
  closed to everyone else, and the operating system tells Clay which account connected;
  any other is refused (`PEER-REJECT` in `remote.log`).
- **Your SSH login is the login.** An SSH client reaches the socket by running
  `~/.clay/sock/bridge` as you, through your SSH login (a key, or the account's
  password).
- **It gives nobody anything new.** Your account can already read `~/.clay`, including
  the key that decrypts the stored Clay password.
- **The tunnels' local ends are locked to their program.** The ends the WebView GUI and
  the Android app open on your computer or phone need a per-run token, so another
  account or app there can't ride in. The WebView GUI running Clay itself reaches it the
  same way, through the private link inside the program.
- **Never on the server builds** (`clay_multi`, `clay_web`), where every user shares one
  account.

**Check your forced-command keys.** An `authorized_keys` entry with a forced command
(`command="..."`) but without `restrict` or `no-port-forwarding` lets that key's holder
use the SSH Pipe too, since the bridge is an SSH command. Mark such keys `restrict`, or
leave the SSH Pipe off.

## Reaching Clay from the internet

`/reach` (console), or **Remote Access** in Web Settings, shows how other devices can
reach this Clay and offers three helpers. See "Reaching Clay from outside your network" in
the Web Interface chapter for the whole picture.

- **Port Mapping (UPnP)** asks your router to forward the web port to this machine. That
  opens the port to the whole internet, so it is off by default; everything in this
  chapter still applies to those connections. Turning it off, changing the port or
  quitting removes the mapping, and a reload keeps it. After a crash the mapping lasts
  until its one-hour lease runs out (or, on a router that only grants permanent ones,
  until Clay next starts).
- **Add Firewall Rule** (Windows) adds an inbound Windows Defender Firewall rule for
  Clay's program only. It removes any earlier inbound rule for it, including the Block
  rule Windows makes when its first-run alert is cancelled. One UAC prompt, on that
  machine's own screen.
- **Look Up Public IP** contacts `checkip.amazonaws.com`, only when you press it.

**Don't put Clay behind a proxy or tunnel** that rewrites the source address (nginx,
Cloudflare Tunnel). Every client would then have the proxy's address, so the allow list
and bans couldn't tell them apart.

## Shell worlds

A world whose type is **Shell** (see [Shell worlds](23-shell-worlds.md)) runs a terminal
on the machine where Clay runs, as the account running Clay. Every client that can log in
to that Clay can type into it, as with `/sh`.

- **Don't make a shell world on a Clay you expose to a network you don't fully trust.**
  Anyone who gets past the login has a shell as you.
- **The server builds have no shell worlds**, since a shell there would run as the server's
  operator.
- **A shell world never touches your clipboard** through the terminal (OSC 52 is off), and
  its output is never logged or archived.

## The Android app's own server

**Run on This Phone** (the app's standalone mode) starts a Clay inside the app that listens
on the phone itself (`127.0.0.1`) only, so nothing else can reach it, and none of the gate
above is needed. Its password is a new random one at every start and never leaves the
phone.

## The Android app's update

`/update` in the app downloads only from Clay's GitHub releases, over HTTPS. Before
Android's installer opens, the file must have the size and SHA-256 GitHub lists, be Clay,
be the version asked for and be signed with the same key as the installed app, or with one
that proves it replaced that key; Android checks the key again itself and always asks you.
The app holds Android's permission to install apps for this alone, and it does nothing
until you allow it.

**The app's signing key was replaced on 2027-01-01.** The first one had been in Clay's
public repository, protected by a password. On Android 9 and later the next version
installs over the one you have, keeps its settings, and from then on your phone refuses
anything signed with the old key alone. v1.8.28's own `/update` doesn't know about a
replaced key and on most phones says "the release is signed with another key than this
app": download that one update from the GitHub release page yourself. Android 8 can't
replace a key and goes on with the old one, so there take Clay only from its GitHub
releases.

## The server builds

- **`clay_multi`** runs a separate Clay for each user, each with its own password and
  worlds. Every user's own auth key answers a knock (each is tried, in constant time).
- **`clay_web`** has no password: its page connects every visitor to its one MUD world,
  which does its own login, and tells the MUD who they are with the world's First Command
  (`REMOTE_HOST %host%`). It has no auth key and no allow list. The Web Path, the bans,
  the flood limit and a cap of five sessions per address (200 in all) protect it. Every
  typed line is text for the game: no Clay command, no settings, no files, no picture
  upload, no GMCP.
- **`clay_web` never makes a self-signed certificate.** Visitors' browsers would warn
  about one, and in-app browsers refuse it. With `cert_file` and `key_file` in its
  `web.dat` it serves https; without them it serves plain, unencrypted http to everyone.
  That's fine for a game that is itself plain telnet on your own network, not for a
  public page.

## Other protections

- **Text from a game can't run scripts** in the web page or the apps.
- **Files holding secrets are readable only by you** (`secure.key`, `settings.dat`,
  `key.pem`, `known_hosts.dat`, `bans.dat` and the reload state), and `~/.clay` itself is
  closed to other accounts.
- **A game can't make Clay fetch whatever it likes.** Media and a game's pictures are
  fetched only over `http`/`https`, and never from this machine or your own network.
- **A game's links (Pueblo) only ever send text to the game.** A link's command is never
  read as a Clay or TinyFugue command or an action. Only the running Clay can mark text as
  a link, so text a game or another player sends can't make itself one.

## The remote log

`~/.clay/remote.log` records every connection event from another machine, one line each
in local time. The ones about security:

| Event | Meaning |
|---|---|
| `HTTP-DROP` | A request for a path outside the Web Path (a strike, except the icons) |
| `GATE-DROP` | An address not on the allow list, dropped (never a strike) |
| `GATE-TIMEOUT` | Connected and sent nothing |
| `TLS-ERROR` | An encrypted connection that failed, e.g. a browser refusing the certificate (never a strike) |
| `TLS-ON-PLAIN` | A browser asked for https from a server serving plain http (`clay_web` without a certificate; never a strike) |
| `KNOCK-OK`, `KNOCK-FAIL`, `KNOCK-BAD-MAGIC` | A knock that worked, or failed (a strike) |
| `KNOCK-HTTP-DENIED` | A knocked connection asked for a page |
| `WS-PATH-DROP` | An app connection at the wrong path |
| `WS-REJECT` | A login refused before it was checked (no password set, or not on the allow list) |
| `WS-BIND-MISMATCH` | A login made for another certificate than this server's: a proxy in front of Clay, or someone passing a login on. Nobody was logged in |
| `WS-ORIGIN-REJECT` | A page of another web site tried to reach Clay through a browser on this machine |
| `WS-SESSION-ENDED` | A session ended because the password or auth key changed |
| `WS-HANDSHAKE-TIMEOUT` | A connection that never finished its first request |
| `DNS-MISMATCH` | An address whose name doesn't lead back to it, so no host name on the allow list matches it |
| `ACCEPT-ERROR` | Clay couldn't take new connections for a moment (too many open files) |
| `CONN-FLOOD` | Too many new connections in 10 seconds (a strike) |
| `BANNED` | An address was banned, with the reason |
| `PEER-REJECT` | Another account tried to open the SSH Pipe |
