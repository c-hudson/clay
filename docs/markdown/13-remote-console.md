# Remote Console Client

Clay includes a remote console client that provides the full terminal interface while connecting to a master Clay instance via WebSocket.

## Running

```bash
./clay --console=hostname:port
```

Examples:
```bash
./clay --console=localhost:9000         # Local instance (default port: 9000)
./clay --console=mud.server.com:9000    # Remote server
./clay --console=mud.server.com:9000/mypath   # Remote server whose Web Path isn't "clay"
```

A server reached from another machine accepts the connection only at its Web Path
(`web_path`, `clay` unless changed in its `/web` settings) and drops anything else without
a reply. If the server's Web Path isn't `clay`, add it after the port, as above. The same
form works for `--gui=`, `--web-gui=`, `--grep=` and `/import`.

No special build features required - works with the standard musl build.

## Use Cases

- Access your MUD sessions from another terminal/SSH
- Run Clay on a server, connect from anywhere
- Have multiple terminal views of the same sessions

## What "Master Instance" Means: -D, clay_multi and clay_web

A remote console/GUI/web client always connects to some other Clay process's
WebSocket server. That process is one of three things:

- **`-D` (headless daemon)**: an ordinary Clay instance — the same worlds, settings,
  and single-user config file (`~/.clay/settings.dat`) as running `./clay` normally —
  just without a local terminal UI. Every connecting client shares the one account and
  the one set of worlds.
- **`clay_multi`** (a binary of its own, `./build.sh --only multi`): a server where every
  user gets a full Clay of their own. You log in with a username and password from the
  operator's `~/.clay/password.dat`; your settings, worlds, actions, TinyFugue scripts,
  scrollback archive, maps, notes, theme and keybindings live in `~/.clay/users/<you>/`
  on the server and are yours alone. Everything a Clay does works there, with these
  exceptions: no command may read or write the server's files or start a process (`/sh`,
  `/sys`, `/quote 'file` and `/quote !cmd`, `/load`, `/save`, `/lcd`, `/log <file>`,
  `/note <file>`, `fwrite()`, `tfopen()`; `/quote #` of your history works), `/reload`,
  `/update` and `/web` are the operator's, as are bans, the port mapping and the firewall,
  and nothing is played on the server's speakers (sound and speech go to your own device).
  Change Password is not offered: the operator edits password.dat. See the Multiuser
  Server chapter.
- **`clay_web`** (`./build.sh --only web`): a web page onto one MUD world with no login at
  all - see the Web Gateway chapter. Not a server to attach a console or GUI to.

```bash
./clay -D       # headless daemon, single account
./clay_multi    # the multiuser server (accounts in ~/.clay/password.dat)
./clay_web      # the web gateway (its ./web.dat; nothing under ~/.clay)
```

## Interface

The remote console provides the identical interface to the main console:

- Full terminal UI with ratatui/crossterm
- All popup dialogs (help, menu, settings, world selector, etc.)
- Output scrollback with PageUp/PageDown
- More-mode pausing
- World switching
- Command history
- Spell checking (if enabled on master)
- Importing a picture by dragging it onto the terminal: the file is read on this console's
  machine and sent to the server, which uploads it (see **Sharing a Picture** in the
  Interface chapter)

## Key Differences from Main Console

### No Direct Connections

- All MUD connections go through the master instance
- Commands are forwarded to the master
- Output is received via WebSocket

### Local World Switching

- Switching worlds only affects your view
- Doesn't change what the master or other clients see
- Each remote console can view different worlds

### Synchronized State

- Output history is shared across all clients
- Unseen counts sync when any client views a world
- Settings changes affect all clients

## Keyboard Shortcuts

All standard console shortcuts work:

| Keys | Action |
|------|--------|
| `Up/Down` | Move the cursor within a multi-line input |
| `Esc-{` / `Esc-}` | Switch active worlds |
| `Esc-Left` / `Esc-Right` | Switch connected worlds |
| `Shift+Up/Down` | Switch all worlds |
| `PageUp/PageDown` | Scroll output |
| `Tab` | More-mode release / scroll |
| `Escape+j` | Jump to end |
| `Ctrl+P/N` | Command history |
| `Ctrl+U` | Delete from the cursor back to the start of the line |
| `Ctrl+Up/Down` | Previous/next command history |
| `F1` | Help popup |
| `F2` | Toggle MUD tags |
| `F4` | Find: show only the matching lines |
| `F5` | Find with **Jump to** on: go to a matching line |
| `F8` | Action highlighting |
| `Ctrl+L` | Redraw screen, keeping only server output |

These clients share the console's keymap, so the full table in
`07-keyboard-shortcuts.md` applies: chords (`^X^R`), the numeric repeat prefix
(`Esc-3 Esc-d` deletes three words), insert/overwrite mode (`Insert` or `Esc-v`),
`Esc-Tab` completion, and any key you bind server-side with `/bind` or a
`key_<name>` macro. Rebind anything in `~/.clay/keybindings.dat` or the browser
keybind editor.

### Special Commands

| Command | Description |
|---------|-------------|
| `/menu` | Open the menu of windows and popups |
| `/version` | This console's build and the server's (`Clay: Local ...` / `Remote ...`) |

## Menu Popup

`/menu` lists every window and popup the console can open without anything
more from you. Pick one with the arrow keys and Enter.

| Item | Opens |
|------|-------|
| Help | Keyboard shortcuts and commands (`/help`) |
| Settings | Global settings (`/setup`) |
| Web Settings | Web server and remote access (`/web`) |
| Actions | Triggers and automation (`/actions`) |
| Worlds | Browse and connect to worlds (`/worlds`) |
| Recent Worlds | Worlds you were in lately |
| Notes | This world's notes (`/note`) |
| Notes List | Every world's notes (`/note -l`) |
| Import Settings | Settings from another Clay (`/import`) |
| Emoji Picker | Pick an emoji to type (`Esc-e`) |
| Find | Show only the matching lines (`F4`), or jump to them (`F5`) |

Import Settings is the main instance's own (it brings another Clay's settings into
the main instance), so a remote console's menu leaves it out and `/import` says so.
Notes and Notes List work as on the local console: the notes are the server's,
fetched when the editor opens and saved back with Ctrl+S (Esc cancels).
`/note <file>` edits a file on the main instance's machine, as it does from every
interface: the server reads it, and Ctrl+S sends it back; the editor closes once the
server has written it. `/menu` is the console's: the web and GUI interfaces have
their menu button (☰) instead; an action or macro that runs `/menu` opens this
console's menu.

## Commands run by the server

An action or a TF macro that runs a command whose window is the console's (`/quit`,
`/worlds -e`, `/world <name>`, `/note`, `/menu`, `/help`) runs it here as if you had
typed it. When a MUD sends text to edit (MCP simpleedit), it opens in the same
editor the notes use; Ctrl+S sends it back to the MUD. TF commands that act on the
input line (`/input`, `/grab`, `/dokey`, the `kb*` functions), the window title
(`/xtitle`) and the filter (`/limit`, `/unlimit`, `/relimit`) act on this console's,
not the main console's. Sound and speech the server sends - a world's MUD media,
ANSI music, `/say` and spoken output - play on this console's machine. A MUD whose
certificate changed shows the same trust dialog as the main console.

## When the server restarts or the connection drops

A `/reload` (or `/update`) of the main instance, or a dropped connection, doesn't end
the console: it says it's reconnecting and logs in again on its own, with the password
you typed when it started (it keeps only the password's hash), or through the pipe again
when it came in through one. The input line, its history and an open editor stay; a
line you send while it's away is reported as not sent. Over `--ssh` it opens a new
channel on the same SSH login. If the login is refused (the password changed) or the
server's certificate changed, it stops trying and says so - start the console again to
log in or to check the certificate.

`/reload` typed in this console restarts this console (the main instance's reload is its
own). `/reload --gui` restarts it as a GUI attached to the same server, where a window can
open (a display, and a build with a GUI); otherwise it says why and stays.

## Popups

All popup dialogs work in remote console mode:

- **Help** (F1): Scrollable help content
- **Settings** (/setup): Global settings
- **Web Settings** (/web): WebSocket/HTTP configuration
- **World Selector** (/worlds): Browse and switch worlds
- **World Editor** (/worlds -e): Edit world settings
- **Actions** (/actions): Edit triggers
- **Find** (F4, F5): Show or jump to matching lines

Popups use the unified popup system with consistent controls.

## Authentication

Uses the same authentication as web interface:

1. Connect to master's WebSocket
2. Enter password (or auto-connect if whitelisted)
3. Receive full state sync
4. Begin using the client

## Building

No GUI features needed — the standard build in the **Installation** chapter works:

```bash
cargo build --target x86_64-unknown-linux-musl \
    --no-default-features --features ssh-transport,shell-worlds
```

## Example Setup

### Server Side (Master)

```bash
# Start Clay normally
./clay

# Enable the web/WebSocket server in /web settings:
# - Port: 9000
# - Password: your_password
```

### Client Side (Remote)

```bash
# Connect from anywhere
./clay --console=your-server.com:9000

# Enter password when prompted
```

## SSH Tunnel (--ssh)

If the underlying problem is that no port can be opened on the router or the
firewall at all, `/reach` and the Web Interface chapter's "Reaching Clay from
outside your network" walk through every option; the SSH tunnel below is the one
that needs no open port.

Clay can reach another Clay over SSH itself, with no open port at all - pass `--ssh`
and give the target in `[user@]host[:sshport]` form:

```bash
./clay --console=your-server.com --ssh     # "Connecting to Clay through its SSH Pipe..."
./clay --gui=alice@your-server.com:2222 --ssh
```

`sshport` defaults to 22 and the user to the local OS username. The SSH login, in order:

1. **A key**: the SSH Private Key saved on the Remote Server page for this login (with its
   Key Passphrase), or, when none is saved, an SSH agent's keys and then the default
   `~/.ssh/id_*` files. The console asks for a key file's passphrase; the GUIs ask only
   when started from a terminal.
2. **The SSH Password** saved on the Remote Server page for this login.
3. **Otherwise Clay asks for the password**, as `ssh` does, when the server takes one:
   the console and the WebView GUI on the terminal before they start (nothing typed is
   shown), the desktop GUI in its window, the Android app in a dialog. Three tries. The
   first time Clay meets a host it shows the host key's `SHA256:` fingerprint with the
   question: check it before sending a password. A server that takes only keys is never
   asked a password; Clay says so.

A typed password is kept until Clay quits: reconnects use it, and so does the Clay a
`/reload` or `/update` restarts. It is never written to disk. While the console is
running, a password the server refuses on a reconnect stops the reconnecting (start it
again to log in).

Over SSH Clay is reached only through its **SSH Pipe**, and asks for no Clay password.
On the server, turn on **SSH Pipe** in `/web` (Web Settings, under Port; off by default);
the web server can stay Disabled. Log in as the account that runs that Clay: `--ssh`
runs `~/.clay/sock/bridge` on the server over your SSH login (on a Windows server,
`clay\sock\bridge.cmd`), which opens a socket (a named pipe on Windows) that only your
own account can reach. With the SSH Pipe off, Clay not running there, or another account,
`--ssh` says so and stops: use the Clay port and its password instead (`--console=host`,
no `--ssh`). `clay_multi` and `clay_web` never offer the pipe, so they are reached only
that way. The older `host:clayport:sshport` form is refused with a message. The
connection is plain `ws://` inside the SSH channel (SSH already provides confidentiality
and integrity). See [Security](28-security.md#the-ssh-pipe) and `src/ssh.rs`; the Android app's
Remote Server page (Connection Type: SSH) is the mobile equivalent.

The Remote Server page (`/server`, Settings > Remote Server) can make an SSH server the
default: Connection Type **SSH**, then the host, SSH User and SSH Port, and if you like an
SSH Private Key (pasted), its Key Passphrase and the SSH Password. `clay`, `clay --gui` and
`clay --console` with no host then reach it over SSH, and a hand-typed `--gui=user@host
--ssh` to the same login uses the same saved key and password.

## On the same machine: --local

The SSH Pipe also lets a Clay started on the same machine, as the same account, attach
to the running one with no password. `clay`, `clay --gui` and `clay --console` with no
host try it first: when a Clay runs here with its SSH Pipe on, they attach to it;
otherwise they use the default server (the Remote Server page), and with none they run
a Clay of their own - with no message when there is no pipe.

```bash
./clay --console --local      # attach through the pipe, or fail if there is none
./clay --gui --standalone     # always a Clay of its own, whatever runs here
```

`--local` never falls back: with no Clay running here with its SSH Pipe on, it says so
and ends. `--standalone` is what `--console` and `--gui` did before: a Clay of its own,
whatever is running or saved.

`clay --grep <pattern>` with no host searches the Clay running here through the same
pipe, and `clay --grep=alice@your-server.com --ssh <pattern>` the one on that machine
through its SSH Pipe; neither needs `CLAY_PASSWORD`. With no Clay running here,
`--grep -D` reads this machine's archive file instead, and `--grep` without `-D` says so
and ends.

## Tips

### Manual SSH Forwarding

If you'd rather forward the port yourself instead of using `--ssh`:

```bash
# On client machine
ssh -L 9000:localhost:9000 your-server

# Then connect locally
./clay --console=localhost:9000
```

### Multiple Views

Run multiple remote consoles to:
- Monitor different worlds simultaneously
- Have different scroll positions
- Use different tag visibility settings

### Screen/Tmux

Combine with screen or tmux for persistent sessions:

```bash
# On server
tmux new -s clay
./clay

# From anywhere
ssh your-server -t tmux attach -t clay
```

## Troubleshooting

### Connection Refused

1. Verify master Clay is running
2. Check WebSocket is enabled in `/web`
3. Verify port matches

### Authentication Failed

1. Check password is correct
2. Verify allow list configuration if using whitelisting

### Display Issues

1. Check TERM environment variable
2. Try `Ctrl+L` to redraw
3. Verify terminal supports colors

### Sync Issues

1. Check network connection
2. Restart the remote console: it fetches the whole state again when it connects

\newpage

