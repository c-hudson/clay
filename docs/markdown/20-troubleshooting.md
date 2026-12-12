# Troubleshooting

Common issues and their solutions.

## Connection Problems

### Can't Connect to MUD

**Symptoms:** Connection times out or refused

**Solutions:**
1. Verify hostname and port are correct
2. Check if MUD is online: `telnet hostname port`
3. Check firewall isn't blocking
4. Try IP address instead of hostname
5. Check if SSL is required but not enabled (or vice versa)

### Connection Drops

**Symptoms:** Disconnected after period of inactivity

**Solutions:**
1. Enable keepalive in World Settings
2. Try different keepalive type (NOP, Generic, Custom)
3. Check if MUD has short idle timeout
4. Verify network is stable

### SSL/TLS Handshake Fails

**Symptoms:** Connection refused or handshake error

**Solutions:**
1. Verify MUD actually supports SSL on that port
2. Check if MUD uses self-signed certificate (may need configuration)
3. Try without SSL to verify server is reachable
4. Update CA certificates: `sudo update-ca-certificates`

## Display Issues

### Garbled Output

**Symptoms:** Strange characters, wrong symbols

**Solutions:**
1. Check encoding in World Settings (try Latin1, Fansi)
2. Verify TERM environment variable is set correctly
3. Check terminal supports UTF-8
4. Press Ctrl+L to redraw

### Colors Wrong

**Symptoms:** Wrong colors or missing colors

**Solutions:**
1. Check TERM is set (e.g., `xterm-256color`)
2. Verify terminal supports colors
3. Try different theme in `/setup`
4. Check terminal color scheme

### Screen Corruption

**Symptoms:** Text overlapping, wrong positions

**Solutions:**
1. Press Ctrl+L to redraw
2. Resize terminal window
3. Check terminal size: `stty size`
4. Restart Clay if persistent

### Wide Characters Display Wrong

**Symptoms:** CJK characters, emoji misaligned

**Solutions:**
1. Ensure terminal uses monospace font with CJK support
2. Check font supports wide characters
3. Try different terminal emulator

## Input Problems

### Keys Not Working

**Symptoms:** Function keys, arrows don't work

**Solutions:**
1. Check TERM environment variable
2. Verify terminal sends correct escape sequences
3. Try different terminal emulator
4. Check for conflicting terminal shortcuts

### Input Lag

**Symptoms:** Typing feels slow

**Solutions:**
1. Check network latency to MUD
2. Disable spell checking in `/setup`
3. Verify not running in slow emulator

### Cursor Position Wrong

**Symptoms:** Cursor not where expected

**Solutions:**
1. Press Ctrl+L to redraw
2. Check for zero-width characters in input
3. Verify font is monospace

## WebSocket/Web Interface

### Can't Connect to Web Interface

**Symptoms:** Browser shows connection refused

**Solutions:**
1. Verify WebSocket server is enabled in `/web`
2. Check password is set
3. Verify correct port
4. Run `/reach` — it shows the firewall verdict, the router mapping state and the
   exact address to use (see Web Interface, "Reaching Clay from outside your network")
5. For HTTPS, verify TLS certificate is valid

### Web Interface Shows "Disconnected"

**Symptoms:** Connected then immediately disconnects

**Solutions:**
1. Check the password (Settings > Web > Password on the main Clay). Five wrong tries
   ban the address: `/ban` on the main Clay lists the bans, `/unban <address>` lifts one
2. Check the port: `/reach` on the main Clay shows the one in use
3. From another machine the address is `https://`; `http://` is for the main Clay's own
   machine only
4. Look for browser console errors

### Authentication Fails

**Symptoms:** Password rejected

**Solutions:**
1. Verify password matches `/web` settings
2. Check caps lock
3. Try clearing browser cache
4. If using allow list, verify IP is in list

## Hot Reload

### Reload Fails

**Symptoms:** `/reload` causes crash or disconnect

**Solutions:**
1. Verify new binary exists
2. Check disk space for state file
3. Ensure ~/.clay.reload is writable
4. For TLS connections, enable TLS Proxy

### Connections Lost After Reload

**Symptoms:** Worlds disconnected after `/reload`

**Solutions:**
1. TLS connections: Enable TLS Proxy in `/setup`
2. TCP connections: Network may have dropped
3. Check reload cleaned up stale connections

### Reload Is Slow

**Symptoms:** `/reload` (or `kill -USR1`) takes seconds before Clay is back

Every reload writes four lines to `~/.clay/debug.log`, whether Debug Mode is on or not:

```
RELOAD-TIME: waited 2000 ms for compressed (MCCP2) worlds, gave up
RELOAD-TIME: state saved: 1000001 lines, 120.8 MB in 225 ms
RELOAD-TIME: state loaded: 120.8 MB in 320 ms
RELOAD-TIME: ready 568 ms after the reload began
```

- **The first line appears only when a world uses compression.** Clay asks the game to stop
  compressing and waits for it, at most 2 seconds. A game that never answers costs those 2
  seconds, and that world is disconnected by the reload. Turning off MCCP2 in the world's
  settings avoids the wait.
- **The saved lines are every line Clay holds in memory**, for every world, since it last
  started cold (a reload keeps them). A million lines takes about half a second to save and
  load. Quitting and starting Clay again empties it; the archive keeps what was there.
- **The ready time** is from the old Clay starting to save to the new one being ready for
  clients. A GUI or phone attached to it waits a second or two more before reconnecting.

### State Incompatible

**Symptoms:** Error about state version

**Solutions:**
1. Save important settings manually
2. Disconnect all worlds
3. Restart normally (don't reload)
4. Reconnect and reconfigure

## Performance

### High Memory Usage

**Symptoms:** Clay using lots of RAM

**Solutions:**
1. Reduce scrollback (code change required)
2. Disconnect unused worlds
3. Clear old output with Ctrl+L
4. Restart periodically

### High CPU Usage

**Symptoms:** Clay using CPU when idle

**Solutions:**
1. Check for runaway triggers
2. Disable ANSI music if not needed
3. Reduce web client refresh rate
4. Check for reconnection loops

### Slow Startup

**Symptoms:** Takes long to start

**Solutions:**
1. Check dictionary file size (for spell check)
2. Verify network DNS is fast
3. Disable auto-connect temporarily

## Settings

### Settings Not Saving

**Symptoms:** Changes lost on restart

**Solutions:**
1. Check `~/.clay/settings.dat` is writable
2. Verify disk space
3. Make sure to press Save in popups
4. Check file permissions

### Settings Corrupted

**Symptoms:** Error loading settings

**Solutions:**
1. Back up `~/.clay/settings.dat`
2. Delete file and restart (recreates with defaults)
3. Manually edit file to fix syntax

## Build Problems

### Musl Build Fails

**Symptoms:** Compilation errors with musl target

**Solutions:**
1. Install musl tools: `sudo apt install musl-tools`
2. Add target: `rustup target add x86_64-unknown-linux-musl`
3. Clean and rebuild: `cargo clean && cargo build`

### GUI Build Fails

**Symptoms:** `webview-gui` feature won't compile

**Solutions:**
1. Install GTK/WebKit libs (Linux): `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev`
2. For audio: `sudo apt install libasound2-dev`
3. Verify a display server is running (X11/Wayland on Linux, Termux:X11 on Android) —
   not needed on Windows (WebView2) or macOS (WKWebView)

### Missing Dependencies

**Symptoms:** Link errors

**Solutions:**
1. Use `--no-default-features --features ssh-transport,shell-worlds` for minimal
   deps (add `,ssh-transport` or `--ssh` silently stops working instead of erroring)
2. Check platform-specific requirements
3. Update Rust: `rustup update`

## Recovery

### Complete Freeze

If Clay becomes unresponsive:
1. Try Ctrl+C twice (quit)
2. Send SIGTERM: `kill $(pgrep clay)`
3. Send SIGKILL as last resort: `kill -9 $(pgrep clay)`

### Lost All Settings

Restore from backup:
```bash
cp ~/.clay/settings.dat.backup ~/.clay/settings.dat
```

Or start fresh - Clay creates defaults on startup.

### Crash on Startup

1. Rename the settings file: `mv ~/.clay/settings.dat ~/.clay/settings.dat.broken`
2. Start Clay (creates fresh settings)
3. Manually migrate important settings

### The GUI Window Does Not Open (Linux)

**Symptoms:** `clay` or `clay --gui` ends at once, with one of these on the terminal:

- `error while loading shared libraries: libwebkit2gtk-4.1.so.0`: the `-gui` downloads
  up to v1.7.36 held both GUIs, and the WebView one needs WebKitGTK, which a KDE desktop
  does not install by default. Later downloads hold the native GUI only and need no
  WebKitGTK, so download the current one. To keep the old file, install the library
  (`sudo apt install libwebkit2gtk-4.1-0` on Kubuntu and KDE neon). A build of your own
  with the `webview-gui` feature needs it the same way.
- `Clay could not open its window (...)`: the graphics driver refused the window. Clay
  already switches to software drawing by itself when the machine's own OpenGL can't be
  used (a virtual machine's graphics card, an old one); `debug.log` has a line saying so
  and why. To force software drawing, start it as `LIBGL_ALWAYS_SOFTWARE=1 clay`.

`clay --console` runs Clay in the terminal whatever the graphics.

### Clay Closed Unexpectedly

Every Clay - the console, a GUI, `-D`, `clay_multi` - writes how it ended to
`~/.clay/debug.log` (`~/clay/debug.log` on Windows), whether Debug mode is on or not. When
Clay closes without warning, send the log from the last `=== Clay` banner before that time,
and on Linux the kernel's log around it (`journalctl -k --since "<the session's start>"`).
`clay_web` keeps no debug.log: it reports the same lines on stderr, where its service
manager keeps them (see the Web Gateway chapter).

The lines to look for:

| Line | What it means |
|---|---|
| `session pid=N mode=...` | That Clay started, and which kind it was (`gui attached to mini`, `console`, `daemon`, ...). |
| `exit (quit) (pid N)` | It ended normally; the reason says how (`quit`, `window closed`, `SIGTERM`, `reload`, ...). |
| `CRASH (pid N, thread T): ...` | A crash inside Clay, with the line in Clay's code, a `CRASH CONTEXT` line about what was on screen, and a backtrace. This is what a fix needs. |
| `FATAL SIGNAL 11 (SIGSEGV) (pid N)` | The process was ended by a fatal signal (a crash in a library, or `kill -SEGV`). `FATAL EXCEPTION 0x...` is the Windows equivalent. |
| `previous session: Clay (...) ... crashed: ...` | Written by the next Clay to start, for an earlier one that crashed. The window or console also says so once. |
| `previous session: Clay (...) ... ended without a record` | An earlier Clay ended with none of the above: killed (`kill -9`, running out of memory), a logout, or the machine stopping. The kernel log shows an out-of-memory kill. |

After a crash, the console restarts itself and says `Clay restarted after a crash: ...`.

### The GUI Shows Text Late

A native GUI (`clay --gui=<host>`) started with `CLAY_NATIVE_PERF=1` in its environment
writes one line a second to its own `~/.clay/debug.log` while text arrives: how many
messages it handled and what handling them cost, how many frames it drew and what each
cost, how many lines it holds, and the time from a message leaving the socket to the first
frame drawn after it (`latency recv->frame`). Send those lines with a report of lagging
text. On the server, `grep WS-CHANNEL-FULL ~/.clay/remote.log` says whether a client fell
so far behind that the server had to drop messages and resynchronise it.

The GUI keeps the newest 10 000 lines of each world; scrolling up past them asks the server
for older ones, from its memory and then its archive.

\newpage

