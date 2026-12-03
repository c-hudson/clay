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
| `F4` | Filter popup |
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
| World Selector | Browse and connect to worlds (`/worlds`) |
| Edit World | This world's settings (`/worlds -e`) |
| Recent Worlds | Worlds you were in lately |
| Notes | This world's notes (`/note`) |
| Notes List | Every world's notes (`/note -l`) |
| Import Settings | Settings from another Clay (`/import`) |
| Emoji Picker | Pick an emoji to type (`Esc-e`) |
| Filter Output | Show only matching lines (`F4`) |
| Search Output | Find text in the output |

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
you typed when it started (it keeps only the password's hash). The input line, its
history and an open editor stay; a line you send while it's away is reported as not
sent. Over `--ssh` it opens a new channel on the same SSH login. If the login is
refused (the password changed) or the server's certificate changed, it stops trying
and says so - start the console again to log in or to check the certificate.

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
- **Filter** (F4): Search output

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

Clay can tunnel `--console=`/`--gui=`/`--web-gui=` over SSH itself instead of relying on a manual
port-forward — pass `--ssh` and give the target in
`[user@]host[:clayport[:sshport]]` form:

```bash
./clay --console=your-server.com --ssh
```

`clayport` defaults to 9000 (Clay's own WebSocket/HTTP port) and `sshport` to 22; the
user defaults to the local OS username. Clay tries an SSH agent first, then the
default `~/.ssh/id_*` key files — console mode may prompt for a passphrase, GUI mode
fails closed instead of prompting. The tunneled connection is plain `ws://` inside the
SSH channel (SSH already provides confidentiality/integrity end to end; no TLS cert is
needed or presented). See `SECURITY-NOTES.md` and `src/ssh.rs` for the full security
model, and the Android app's SSH tunnel feature for the mobile equivalent.

### No Clay password: the SSH Pipe

On the server, turn on **SSH Pipe** in `/web` (Web Settings, under Port; off by default).
From then on an SSH login as the account running that Clay is all it takes: `--ssh` asks
for no Clay password, and the Clay port doesn't matter (nor does the web server - it can
stay Disabled):

```bash
./clay --console=your-server.com --ssh     # "Connecting to Clay through its SSH Pipe..."
./clay --gui=your-server.com --ssh
```

It works by running `~/.clay/sock/bridge` on the server over your SSH login (on a Windows
server, `clay\sock\bridge.cmd`), which opens a socket (a named pipe on Windows) that only
your own account can reach. Another account on the server is refused; `clay_multi` and
`clay_web` never offer it. With the SSH Pipe off, or a server older than this, `--ssh`
falls back to the Clay port and the password as before. See `SECURITY-NOTES.md`, "SSH Pipe".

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

