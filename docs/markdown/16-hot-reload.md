# Hot Reload

Clay supports hot reloading - replacing the running binary with a new version while preserving active connections.

## How It Works

The hot reload process:

1. **Save state**: Complete application state is serialized
   - Output buffers and pending lines
   - Scroll positions
   - Per-world settings (encoding, auto-login type, etc.)
   - TinyFugue state: macros, triggers, hooks, key bindings, `/repeat`
     processes (each resumes where its timer was) and `/set` variables
   - Connection file descriptors

2. **Prepare sockets**: FD_CLOEXEC flag is cleared on socket file descriptors so they survive exec

3. **Execute**: `exec()` replaces the current process with the new binary

4. **Restore state**: New process detects reload mode and restores everything

5. **Reconstruct connections**: TCP sockets are rebuilt from preserved file descriptors

6. **Startup actions**: they do not run again when the TinyFugue state came
   through the reload — what they defined is already there, and running them twice
   would define every unnamed trigger twice.

7. **Cleanup**: Inconsistent states are fixed
   - Worlds without working command channels marked disconnected
   - Pending lines cleared for disconnected worlds
   - Pause state cleared for disconnected worlds

The output buffers are every line held in memory since Clay last started cold. A reload of
a million lines takes about half a second; each reload writes how long it took to
`~/.clay/debug.log` (`RELOAD-TIME:` lines; see **Troubleshooting**, "Reload Is Slow").
Banned addresses aren't part of the state: they are kept in `~/.clay/bans.dat`, which every
start reads.

## Triggering Reload

### /reload Command

```
/reload
/reload --console
/reload --gui
```

A reload comes back in the interface it was in, the console or the GUI, whatever the
command line said (a Clay started with no flag is told which one it chose). Where that one
can't run any more (the display has gone, or there is no terminal) it comes back in the other
and says so after "Reload successful". A reload from a Clay older than v1.7.28, which never
said, comes back as that version's default: the GUI on macOS and Windows, the console
elsewhere.

In a GUI the window comes back as it was: the same place and size, maximized or full
screen if it was (and restoring it then gives back the size it had before), with the
native GUI's zoom level (`Ctrl+plus`/`Ctrl+minus`). This holds for `/reload` and `Ctrl+R`
in a GUI that runs Clay itself and in one attached to another Clay, for a reload started
from elsewhere (another device's `/reload`, `/update`), and for `/server`. On Wayland
only the size and the maximized or full-screen state come back: a Wayland program is never
told where its window is, so the compositor places it. Other windows (`/window`, Settings)
aren't reopened by a reload. A start that isn't a reload opens the window at its usual
size, as before.

`--console` and `--gui` switch the interface at the reload. The GUI needs a build that has
one and a display: on Linux one that answers (a display forwarded over SSH counts), on
Windows and macOS a desktop session, never one reached over SSH; the console needs a terminal Clay is in the foreground of (a GUI started
from a desktop menu has none; on Windows the console gets a window of its own). When the
other one can't run, Clay says why and doesn't reload, so no connection is lost. The switch
keeps every connection a plain reload keeps; the line being typed isn't carried across.
In a GUI the server's Clay runs in, `/reload --console` switches the server's Clay; in a GUI
or console attached to another Clay, it restarts that program as the other kind, attached to
the same server.

### Keyboard Shortcut

Press `Ctrl+R`

### External Signal

Send SIGUSR1 to the process:

```bash
kill -USR1 $(pgrep clay)
```

Useful for:
- Automated deployment
- Scripts
- CI/CD pipelines

## Updated Binary Detection

On Linux, when you rebuild Clay while it's running:
- `/proc/self/exe` shows the path with " (deleted)" suffix
- The reload logic strips this suffix to find the new binary

This allows seamless workflow:
1. Make code changes
2. Run `cargo build`
3. Type `/reload` or press `Ctrl+R`
4. New code is active, connections preserved

## Updating (/update)

`/update` downloads the newest stable release for this platform (`--newest`: the newest
of any kind, alphas too), installs it over the
running binary and hot-reloads, so an update keeps your connections exactly as `/reload` does.
From a remote client it updates the server you are attached to first and then the
client's own binary - see `/update` in the **Commands** chapter for how the two steps
are ordered and how their messages are told apart. The Android app downloads its new version
too, and Android asks before installing it. `clay --upgrade` installs the newest
stable release from the command line without starting Clay; a Clay already running from that
file picks it up at its next `/reload` or restart.

## Limitations

### TLS/SSL Connections

TLS state (session keys, IVs, sequence numbers) exists only in process memory, and
`exec()` destroys it even though the TCP socket survives. So every TLS world is connected
through a TLS proxy, a process of its own that keeps the TLS session while Clay reloads
(always; see the **TLS Proxy** chapter). Where no proxy can run - Termux and the Android
app - a TLS world needs reconnecting after a reload.

### Compressed (MCCP2) Connections

- Compression state (the zlib stream) lives only in process memory, exactly like TLS session state
- A compressed world is **disconnected** on reload rather than left decoding garbage
- Clay reports `Compressed (MCCP2) connection was closed during reload. Use /worlds to reconnect.`, or `...during crash recovery...` when recovering from a crash
- This applies even with the TLS Proxy enabled. The proxy preserves the transport, but not the compression stream running inside it

### MCP (MOO) Sessions

- MCP session state does not survive a reload, and the server never resends its opening handshake
- MCP therefore goes quiet on that connection until you reconnect
- Unlike the MCCP2 case above this is **silent**, with no message shown
- Reconnect the world to restore MCP features such as server-driven editing

### State Compatibility

The new binary must be compatible with the saved state format. Major version changes may break reload compatibility.

### Auto-Login

Restored connections have auto-login disabled:
- Prevents duplicate login attempts
- Only fresh connections trigger auto-login

## Message Suppression

During reload, success messages are suppressed to reduce noise:
- WebSocket/HTTP/HTTPS server startup (only shown on failure)
- Binary path message (only shown on failure)

Warnings and errors are always shown.

## Use Cases

### Apply Code Changes

Develop and test without losing sessions:

```bash
# Terminal 1: Running Clay
./clay

# Terminal 2: Make changes
vim src/main.rs
cargo build

# Terminal 1: Reload
/reload
# Changes active, still connected!
```

### Deploy Bug Fixes

Fix a bug without disconnecting users:

1. Build new binary
2. Send SIGUSR1: `kill -USR1 $(pgrep clay)`
3. Fix is live

### Configuration Changes

Some settings require reload to take effect. Instead of restarting:

```
/reload
```

## State File

During reload, state is temporarily saved to `~/.clay.reload`:
- Contains serialized application state
- Socket file descriptors
- World configurations
- Output buffers

This file is:
- Created during reload
- Read by the new process
- Automatically cleaned up

## Reload vs Restart

| Aspect | Reload | Restart |
|--------|--------|---------|
| TCP connections | Preserved | Lost |
| TLS connections | Preserved (through the TLS proxy) | Lost |
| Compressed (MCCP2) connections | Disconnected, with a message | Lost |
| MCP (MOO) sessions | Silently inactive until reconnect | Lost |
| Output history | Preserved | Lost |
| Input area (the line being typed and the lines sent above it; in the console, the native GUI and the WebView GUI) | Preserved | Lost |
| Scroll position | Preserved | Reset |
| Settings | Preserved | Reloaded from file |
| Memory usage | Cleaned | Fresh start |

## Troubleshooting

### Reload Fails

1. Check binary exists and is executable
2. Verify sufficient disk space for state file
3. Check file permissions on ~/.clay.reload

### Connections Lost After Reload

1. For TLS: check the world's proxy is still running (`ps aux | grep clay`; see **TLS Proxy**)
2. For TCP: Check network didn't drop during reload
3. Verify world cleanup didn't mark healthy connections as dead

### State Incompatibility

If reload fails due to state format changes:
1. Disconnect all worlds
2. Save important settings manually
3. Restart normally
4. Reconnect worlds

### SIGUSR1 Not Working

1. Verify correct PID: `pgrep clay`
2. Check signal permissions
3. Ensure Clay is the foreground process (not backgrounded with wrong signal handling)

## Technical Details

### State Serialization

State is serialized using a binary format including:
- Version marker for compatibility
- Output line vectors
- Pending line vectors
- Scroll offsets
- World configurations
- Socket file descriptors (as integers)

### Socket Preservation

Before exec():
```rust
// Clear close-on-exec flag
fcntl(fd, F_SETFD, 0);
```

After exec():
```rust
// Reconstruct socket from fd
let socket = TcpStream::from_raw_fd(fd);
```

### Process Replacement

Uses `execve()` to replace the process image:
- Same PID maintained
- Same parent process
- File descriptors preserved (with cleared FD_CLOEXEC)
- Memory completely replaced

\newpage

