# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

**What belongs here.** CLAUDE.md is loaded whole into every session, so it holds only the build commands, the critical rules, the file map and, under "Rules That Bite Everywhere", one to three sentences per rule with a pointer. The detail behind a rule - history, call sites, wire plumbing - lives in `.claude/rules/<area>.md`, path-scoped files Claude Code loads only when a file named in their `paths:` frontmatter is read or edited (never `src/main.rs`, which every session touches); read the file a pointer names when working on that area. A new rule for an existing area goes into its file; a new area gets a new file under 40k chars. Budget: 60k chars and 200 lines, pinned by `claude_md_and_rules_stay_within_budget` in `src/tests.rs` - stay well under it.

## Critical Rules

**All UI changes must be reflected in ALL interfaces.** Any new field, option, or window added to one interface (console TUI, web, webview-GUI, and the native GPUI GUI in `src/native_gui/`) must be added to all of them (the SSH remote console shares the console TUI's renderer, so it usually follows for free). New world/settings fields must also be saved to `~/.clay/settings.dat` in `persistence.rs` and loaded on startup and `/reload`.

**World passwords are stored encrypted in `~/.clay/settings.dat` but sent as plaintext to authenticated WebSocket clients and displayed as readable text in all UI editors.** Do not hide or mask world passwords in the world editor — the encryption is for at-rest storage only. The `has_password` field mirrors whether the password is non-empty.

**Do not write to stdout/stderr once the TUI is initialized (no `println!`, `eprintln!`, `dbg!`)**: it corrupts the ratatui screen. Before the TUI is up, in the headless modes (`-D`, the servers, `--ssh-proxy`, `--ssh-bridge`) and in the panic hook during teardown, printing is fine. Once it is live use `debug_log(true, msg)` / `debug_log(is_debug_enabled(), msg)` (`~/.clay/debug.log`), `output_debug_log(msg)` (`~/.clay/output.debug.log`), or `add_tf_output()`/`add_output()` for the output area.

## Build Commands

```bash
# Default build command (always use this)
cargo build --target x86_64-unknown-linux-musl --no-default-features --features ssh-transport,shell-worlds
# Output: target/x86_64-unknown-linux-musl/debug/clay

cargo build --features webview-gui   # The WebView GUI: Termux's; elsewhere only when asked for, in no desktop build
cargo test                           # Run all tests
cargo test test_name                 # Run a single test
cargo clippy                         # Lint
```

**Why musl:** glibc static builds cause SIGFPE crashes during DNS resolution. **TLS is always rustls** (ring; Clay pins certificates itself); the `rustls-backend` feature name is still accepted and does nothing.

**Features** (→ `.claude/rules/build-features.md`, `.claude/rules/instances.md`): `ssh-transport` and `shell-worlds` are in `default`, so **every `--no-default-features` line must name `ssh-transport,shell-worlds` again** (a missed `ssh-transport` silently loses `--ssh`) - except `build-android-aarch64.sh`, the Android app's on-device server, which must never start a subprocess. `multiuser` (`clay_multi`, a full Clay per user) and `web-front` (`clay_web`, a page onto one world) are the two server builds: off by default, in no release asset, never with shell worlds or each other (`compile_error!`); `build.sh --all` builds them into `target/servers` (by hand: `--no-default-features --features multiuser,ssh-transport` / `web-front,ssh-transport`). Every client-side part stays in every build. Unused `pub` items don't warn here, so a missed gate shows only by reading. Test all four sets: `cargo test`, `cargo test --no-default-features --features ssh-transport,native-audio,multiuser`, `cargo test --no-default-features --features ssh-transport,web-front`, `cargo test --no-default-features --features ssh-transport`.

### Cross-Platform Builds

- **Termux:** cross-compiled with the Android NDK: `./build-termux-aarch64.sh`, `./build-termux-armv7.sh` (no GUI), `./build-termux-aarch64-gui.sh` (WebView GUI against Termux's own packages). No hot reload, TLS proxy, or Ctrl+Z on Android.
- **Linux release assets:** `./build-linux-gui.sh` (linked against glibc 2.31 from an Ubuntu 20.04 sysroot, never this machine's) and `./build-linux-aarch64.sh` (static ARM64 musl, Zig as its C compiler). → `.claude/rules/build-features.md`
- **macOS:** `cargo build --no-default-features --features ssh-transport,shell-worlds` (no musl); the universal binary is `lipo` of the x86_64 and aarch64 builds.
- **Windows:** `set RUSTFLAGS=-C target-feature=+crt-static` then `cargo +1.98.1 build --release --features native-audio,native-gui` (MSVC, not cross-compiled).

## Architecture

Clay is a terminal-based MUD client built with ratatui/crossterm for TUI and tokio for async networking. Supports multiple simultaneous world connections with SSL/TLS.

### Key Structs

- **App**: Central state - worlds, input area, spell checker, settings, popups, keybindings, TF engine
- **World**: Per-connection state - output buffer, scroll position, connection, unseen lines, pause state, prompt
- **InputArea**: Input buffer with viewport scrolling, command history, cursor position, kill ring
- **PopupManager**: Unified popup system for all modal dialogs
- **WebSocketServer**: Embedded WebSocket server for GUI/web/remote console clients

### Files

**Core:** `src/main.rs` (TUI, event loop, worlds, connections, rendering), `src/apploop.rs` (the one headless setup and loop: `-D`, the GUI masters, every instance), `src/daemon.rs` (handler B), `src/instance.rs` (instances: config dir, `Policy`, `InstanceManager`), `src/server.rs` (`clay_multi`/`clay_web`), `src/encoding.rs`, `src/input.rs`, `src/actions.rs` (triggers), `src/telnet.rs`, `src/persistence.rs` (`~/.clay/settings.dat`), `src/keybindings.rs`.

**Networking:** `src/websocket.rs` (WebSocket server, message types), `src/http.rs` (the HTTPS server, the gate), `src/ssh.rs` (`--ssh`, `SshLink`), `src/sshpipe.rs` (the SSH Pipe), `src/reach.rs`, `src/firewall.rs`, `src/portmap.rs` (UPnP via `igd-next`).

**Subsystems** (each with user docs in `docs/markdown/` and a rules file): `src/chat/` (Slack/Discord worlds; → worlds.md), `src/shell/` (shell worlds: PTY + `alacritty_terminal`; → shell-worlds.md), `src/map/` (the auto-mapper; → map.md), `src/theme.rs` (GUI themes by name, `ThemeColors::is_light()`; → theme.md), `src/popup/` (popups: `mod.rs`, `console_renderer.rs`, `definitions/`), `src/tf/` + `src/tfrun.rs` + `src/tfstartup.rs` + `src/keynames.rs` + `src/chords.rs` (TinyFugue; → tinyfugue.md), `src/native_gui/` (the GPUI GUI; → native-gui.md).

**Other:** `src/kokoro.rs`, `src/selfupdate.rs`, `src/reveal.rs`, `src/picture.rs`, `src/desktop.rs`, `src/crashlog.rs`, `src/info.rs`, `src/scrollback.rs`, `src/newbg.rs`, `src/font_profile.rs`, `src/sizepopup.rs`, `src/keptwindow.rs`, `src/muddler.rs`, `src/pueblo.rs`, `src/linkmark.rs`, `src/linkmode.rs`, `src/contrast.rs`, `src/shade.rs` - each has a module doc and a rules file.

**Web Interface:** `src/web/index.html` (template), `style.css` (`var(--theme-*)`), `app.js` (the client for the web page, the WebView GUI and the Android app), `theme-editor.html`, `keybind-editor.html`.

**Docs:** `docs/markdown/` (the online manual), `docs/guide/` (source of `clay-documentation.pdf`, the 20-page basics guide: `build.py` prints it and enforces its limits, `shots.sh` retakes its pictures, `tests::guide` ties its text to the code).

**Data Files** (`~/.clay/` on Unix, `~/clay/` on Windows): `settings.dat` (INI: `[global]`, `[world:name]`), `secure.key` (per-machine AES-256 key, 0600), `theme.dat`, `keybindings.dat`, `client.dat` (this machine's Preferred Interface and default server), `known_hosts.dat` (TLS and SSH pins; → security.md), `scrollback.db` (the archive, schema v2; → archive.md), `maps.db`, `cert.pem`/`key.pem`, `media/`, `logs/<World>.<YYYY-MM-DD>.log`, `sock/` (the SSH Pipe); `password.dat` and `users/<name>/` for `clay_multi`. Logs: `debug.log`, `output.debug.log`, `remote.log` (connection events), `dump.log` (`/dump`), `settings-audit.log`.

### Rules That Bite Everywhere

One bullet per rule; the arrow names the `.claude/rules/` file holding its history, call sites and wire plumbing. Design records: `docs/design/PROTOCOL-ROADMAP.md` (output sync, Phases B-G), `docs/design/SECURITY-ROADMAP.md`, `docs/design/TINYFUGUE-COMPAT.md`.

- **Borrow checker with App**: clone data out of App before mutable borrows. **Async locks**: `try_read()`/`try_write()` on a tokio RwLock from sync code, never `blocking_read()`/`blocking_write()` inside the runtime. **Web content** is `include_str!()`'d: a change needs a rebuild + `/reload`. **TF macro bodies** split on `%;` through `split_body_preserving_control_flow()`.
- **WebSocket InitialState** sends only `output_lines` (never `pending_lines` or a partial line); a client opens on its remembered world only if that world has connected since the server started (app.js `startWorldIndex` = client.rs `start_world`). **`RequestState` is not a reconnect**: a resume record is consumed by the one `InitialState` after the `AuthRequest`. → `.claude/rules/output-sync.md`
- **Hot reload**: `exec()` replaces the process; TCP fds survive (FD_CLOEXEC cleared), TLS worlds need the proxy process. The HTTPS bind retries only for a successor whose predecessor held the port (or a restart), only on address-in-use; listeners are non-inheritable (`platform::not_inherited`). **A new exec path must call `keptwindow::pass_to_successor`.** → `.claude/rules/startup-reload.md`
- **Start-up**: the GUI is the default wherever a window can open (`platform::gui_can_open`); with no host, `clay`/`--gui`/`--console` attach to the Clay running here through its pipe, else this machine's default server (Direct or SSH), else run standalone (`clientconf::resolve_attach`; `--local` the pipe or an error, `--standalone` its own; client.dat, never settings.dat or the wire). A restart keeps its interface; a taken port means the next free one (read `App::web_port()`, never the setting); quitting a GUI runs `App::quit_cleanup`, never a reload. **A GUI never switches the web server on**: its windows reach the Clay it runs through the in-process link (`sshpipe::open_in_process`, the peer login), and only the Android app's `--local-server` forces it on (loopback, `apply_local_server_password`); a successor takes `http_enabled` and the web password from settings.dat. → `.claude/rules/startup-reload.md`
- **The WebView GUI (`webview-gui`) is Termux's only**: nothing builds or turns to it elsewhere, and a native-only build opens the native GUI for `--web-gui` (`platform::web_gui_to_native`). → `.claude/rules/build-features.md`
- **Native GUI: `ClayView::after` applies the core's effects itself**; what `ClayView::later` queues runs at the next frame, so a close must be queued too; row counts belong to the styled line they were measured from (`output::RowCount`). → `.claude/rules/native-gui.md`
- **Native GUI desktop integration**: the hamburger is also the app menu (`ui/appmenu.rs`, one `MAIN_MENU`; a choice reaches its window by the window's handle, never `update_in`); the taskbar goes through `src/desktop.rs` (`ensure_desktop_file` never rewrites a file that isn't Clay's); on Wayland `ui/wl.rs` talks to the compositor as a guest on GPUI's connection, answering `false` where it can't. → `.claude/rules/native-gui.md`
- **A `/window` (follower) shares the main window's connection** (its view upkeep dropped, its worlds reported as `OtherViews`). **A new client→server message must be gated by an `InitialState` flag**: a server closes the connection on any message it can't parse (`WS-BAD-MESSAGE`). → `.claude/rules/native-gui.md`
- **More-mode is per world in every client**; native `ui/more.rs` never counts a scrollback reply as arrivals (`Line::scrollback`), draws nothing below a held line and counts rows. **Holds are kept in step by position, never by count** (`ShownThrough`, `PendingReleased.through_seq`). → `.claude/rules/native-gui.md`, `.claude/rules/output-sync.md`
- **Window zoom (`^+`/`^-`/`^0`) is the native GUI's, per window, in memory** (`src/zoom.rs`): text at `ClayView::text_size()`, nothing writes `font_size`; the Android app zooms only its output and input text the same way (app.js `zoomText`); never a default key containing `=` (keybindings.dat and `/bind` split at it). The resize size box (`src/sizepopup.rs`) shows the pair that interface reports as `UpdateViewState`; the output's scroll bar is the same on every desktop. → `.claude/rules/native-gui.md`
- **Every interface does what the main instance does** unless the user ruled it interface-specific (ask before leaving one out). **There are two server handlers**: handler A (`App::handle_ws_client_msg`) for the console master, handler B (`daemon::handle_daemon_ws_message`) for `-D`, `--local-server` and both GUIs' in-process Clay - a client-facing behaviour goes in one shared `App` method both call, never one handler's arm. A client's typed line is routed as the console's is (`App::client_line_for_tf`). → `.claude/rules/interfaces.md`
- **Each interface's Settings shows only what acts there** (a hidden setting's value is still sent back); server-acting settings stay everywhere; Separator Style is shown everywhere (`App::set_separator_style`). `/note` is `App::run_note_command` for every console, `/note <file>` a file on the main instance's machine; `/help` has one first page (`help::HELP_LINES`) and one text per topic. → `.claude/rules/interfaces.md`
- **New settings travel in `websocket::SettingsAdditions`** (the last parameter of `App::update_global_settings`); a per-interface setting keeps the shared field for older peers plus a profile map per `valid_interface_key` (Text Reveal, TTS, fonts, Tabs, Icon Bar, Screen Reader, Color Offset), and Ctrl+click's " [All]" spreads one to every interface through `App::apply_to_all_interfaces` (`apply_all`). → `.claude/rules/interfaces.md`
- **The SSH/remote console reconnects** (`reconnect_once`) after `ServerReloading` or a drop, with the kept password **hash** or the SSH Pipe; a refused login or a changed certificate stops the retries. → `.claude/rules/console.md`
- **Console rendering**: `render_output_crossterm()` bypasses ratatui for the output; ANSI text becomes ratatui spans only through `rendering::ansi_line`. **Never write a C1 control (U+0080-U+009F) to the terminal**: strip in `Encoding::decode` and `rendering::expand_for_display`, never at the `Print` sites. The input area has one display-line walk (`InputArea::walk_line_starts`). → `.claude/rules/console.md`
- **A line of nothing but escape codes is drawn or hidden by one rule everywhere** (`encoding::is_ansi_only_line`, app.js `isFillerLine`): hidden unless it sets a background. More-mode's page is the smallest connected screen; a blank line counts and is held like any other. → `.claude/rules/console.md`
- **Lines sent stay in the input area, and every interface shares them and the history through the main instance** (`InputEntered`, `App::record_input_line`; never the line being typed). → `.claude/rules/console.md`
- **TF's `%textdiv` exists only as the console draws it** (page with `RowMetrics::for_console`); `OutputLine::hist` is a line's place in TF's history, and `App::push_hidden_line` is the one way to add a hidden line. → `.claude/rules/console.md`, `.claude/rules/archive.md`
- **Every line added to `World::output_lines` must be broadcast** (`App::push_and_broadcast_line`; a real seq needs `end_seq: Some(..)`), and **`output_lines` stays sorted by `seq`** (`hold_gagged_in_pending`). The server audits itself against a broadcast ledger (`SEQ-LEDGER`); clients dedup by exact seq membership (`_seenRanges`), and a gap that can't be filled is given up (`SEQ-HOLE`). → `.claude/rules/output-sync.md`
- **The ▶ new-text marker is owned per line, per viewer** (`viewed` + `display_id`); claims and releases go to one client, never broadcast; "is anybody watching" is `App::world_watched`; a client must never hold a marker the server doesn't. `/pause` pauses every interface but the asker's (`App::same_interface`). → `.claude/rules/output-sync.md`
- **Only the user un-pins the output view** (app.js `followBottom`): a new user-driven way to scroll must call `noteUserScrollIntent()`. → `.claude/rules/output-sync.md`
- **Split output is each interface's own**, and the focused pane's world is that interface's current world; ask `console_shows`/`console_watching`; a focus swap is ONE `MarkWorldSeen { other_views }`. → `.claude/rules/worlds.md`
- **Worlds**: one leaves `App::worlds` only with `fixup_indices_after_remove` and a `WorldRemoved` broadcast; its name is one word (`App::world_name_refusal`); its First Command goes out first and raw (`App::send_first_command`), its Login Command only where Clay's login finishes (`App::run_login_commands`); a login answering the MUD (Prompt, MOO, String Match, Custom) only through `App::watch_login_line`'s `LoginWatch` (5 s, 3 lines). → `.claude/rules/worlds.md`, `.claude/rules/auto-login.md`
- **A world editor's Connect saves, shows the world and connects it, everywhere**; a world still on its splash shows what Clay has said since under the art or the picture (`SPLASH_LINES`); an action editor's Save asks, in a popup, about a pattern that can never match (`actions::pattern_problem`; a web page asks the server with `CheckAction`). → `.claude/rules/first-use.md`
- **A connection ends through one path** (`commands::disconnect_world`; `CloseNotice` then `Disconnected`), the echo mask dies with it on both sides, and connect failures go through `App::report_connect_failure`. **One connect attempt at a time**: a pending one is `World::connecting` (changed only by `App::set_world_connecting`); every place that would connect asks `connected_or_pending()`, never `connected` alone. A keepalive's reply is gagged by `World::is_keepalive_reply` and never dropped. → `.claude/rules/connections.md`, `.claude/rules/worlds.md`
- **Only a guess comes from timing, and a guess never takes text out of the output**: prompts come from GA/EOR or `promote_due_timed_prompts` (`World::prompt_timed`). **A prompt changes only through `App::set_world_prompt`**, so every client is told; a typed line clears it through `App::answer_prompt`. → `.claude/rules/worlds.md`, `.claude/rules/output-sync.md`
- **What the user typed is never shown, F2 included** (`App::capture_sent_line`, `OutputLine::is_hidden`): **send stored lines to a client with `OutputLine::wire_text`, never `line.text`**. A `/substitute` keeps the MUD's text as `OutputLine::original`; draw from `shown_text(show_tags)`. → `.claude/rules/worlds.md`
- **The Activity world is a real `World`** (`is_activity`): `copy_to_activity` gives each interface its own copy, the console's never broadcast (the one exception); `note_activity_viewers` runs wherever a view moves. Esc-w's fallback is per viewer and by name (`App::client_history_after` wherever a view moves). → `.claude/rules/worlds.md`
- **Chat worlds are one session per world** (ended only by dropping its `ChatHandle`); every chat event goes through `App::handle_chat_event`; `process_server_data`'s MUD-only steps stay behind `is_mud`. → `.claude/rules/worlds.md`
- **The archive**: `OutputLine::archive_seq` (`wseq`, durable, `i64`) is not the protocol `seq`; only complete server lines are archived; FTS only filters candidates; an attached client reads the archive on demand (`RequestHistory`), and archive lines carry no seq. `strip_mud_tag` runs before any display prefix; only `from_archive` means "never deliver it". → `.claude/rules/archive.md`
- **The two server builds run many Clays in one process**: each instance is a regular `App` on its own thread with a `Policy`, checked in the shared `App` methods (never a handler arm, never `instance::kind()`); read `instance`'s thread-local with `try_with`, never `with`; clay_web touches nothing under `~/.clay` and reads `./web.dat` by `src/webdat.rs`'s strict grammar. → `.claude/rules/instances.md`
- **Performance**: the output path has a trace (`CLAY_NATIVE_PERF=1`) and a bench (`CLAY_SNAPSHOT_BENCH`); a new per-message or per-line step goes behind the same gates. Rows are counted only while more-mode is on; no subprocess or regex compile per line, packet, keystroke or login; an idle thread sleeps on an event, never a timer. → `.claude/rules/performance.md`, `.claude/rules/native-gui.md`
- **Output is a grid in the GUIs too** (cells, glyph fitting, rows the font's height); text reveal (`src/reveal.rs`) is drawn at paint time only. A game's link is a keyed mark in the line (`src/linkmark.rs`): draw `linkmark::pieces`, send with `App::send_link_command`. → `.claude/rules/output-grid.md`, `.claude/rules/text-reveal.md`, `.claude/rules/pueblo.md`
- **Every Clay leaves a trace of how it ended in debug.log** (`src/crashlog.rs`): a new exit path needs `crashlog::exit_reason` or `exit_process`, never a bare `process::exit` on Windows. Read debug.log first for a "closed without warning". → `.claude/rules/startup-reload.md`
- **`/update` updates the server's program first, then the client's own** (both can be one file); `X.Y.0` is stable, anything else an alpha, taken only with `--newest`. → `.claude/rules/startup-reload.md`
- **Text-to-speech is per interface** (`App::speak_arrivals` per viewer); TTS Engine is the engine and Kokoro's voice in one select (`tts::engine`); Kokoro is loaded at runtime, never linked, and audio opens through `audio::open_output_stream`. Screen Reader is one select (`ScreenReaderChoice`): its local half per interface, announcing only lines added to the screen. → `.claude/rules/tts.md`, `.claude/rules/interfaces.md`
- **The Android app's bundled server (`--local-server`) must never start a subprocess** (gate every probe on `LOCAL_SERVER_LOOPBACK_ONLY`). `/info` is one server-built report; `reachability_json` is rendered, never recomputed; Import Picture uploads on the server (`src/picture.rs`). → `.claude/rules/interfaces.md`, `.claude/rules/import-picture.md`
- **The map lives on the server and the server walks** (`src/map`); every client sends `MapWatch` at every login; `InitialState.map` gates the messages. → `.claude/rules/map.md`

### Connection Security

Incoming connections are gated in `src/http.rs` before anything is served. Design record `docs/design/SECURITY-ROADMAP.md` (D1-D9), user-facing `docs/markdown/28-security.md`, full rules → `.claude/rules/security.md`.

- **The gate**: the stealth path (`web_path`, default `clay`) drops any other path from a non-localhost client (`decide_route()`); a non-empty allow list drops unlisted addresses before TLS; CLAY-KNOCK v1 (first byte `0xC7`) lets an auth key through, and **its answer must never be a login answer** (32-hex nonces refused, 64-hex login challenges). Connection floods strike. Allow-list membership never skips authentication.
- **Bans and trust**: `SecurityGate::strike()` is the one strike site and never bans localhost, a whitelisted host or a *specific* allow-list match; **a whitelisted host is never loopback and never earned by a bare `*`** (`websocket::earns_whitelist`). A server's bans are kept in `bans.dat` until `/unban` (`BanList::kept`, at the start sites only). `remote.log` holds every event; `log_remote_event()` is a no-op under `#[cfg(test)]`.
- **The Clay password never crosses a network in the clear**: `GlobalSettingsMsg.ws_password` is always empty, an empty `UpdateGlobalSettings.ws_password` means unchanged, a bare hash or raw key is accepted only from loopback, plaintext `ws://` goes only to a loopback host.
- **Outbound TLS is pinned, not CA-verified (D7)** (`TofuVerifier`; signature checks MUST be real). Secret files go through `util::write_secret_file`; secrets compare with `util::constant_time_eq`; MUD text reaching the web client is escaped; a WebView page is never given a stored secret, and every value spliced into one is a `js_json` literal.
- **The web server is always TLS-capable for remote clients; localhost is always plain (D8)** - except clay_web with no certificate, which serves plain HTTP to everyone.
- **SSH Pipe (D9, `src/sshpipe.rs`)**: the account running Clay logs in through its own socket or named pipe (an SSH exec of `clay --ssh-bridge`, or `sshpipe::open_local` on the same machine), no password; never an instance. Over SSH it is the only way in; `peer_login` is honoured only on a pipe channel, where it is the only login; a client-side listener in front of a pipe is locked to its one program.

### TinyFugue Compatibility

Specced against real TF 5.0 in `docs/design/TINYFUGUE-COMPAT.md` (design record) and `docs/markdown/06-tf-commands.md` / `07-keyboard-shortcuts.md`; full rules → `.claude/rules/tinyfugue.md`.

- **Script tests**: `tests/tf/cases/*.tf` + `.expected` (`cargo test tf_script`); make an `.expected` with `tools/tf-oracle.sh --write <name>.tf` from real `tf`, never by hand. `tests/tf/xfail.txt` lists known failures only with a real, understood gap.
- **Keys**: every key name goes through `keynames::parse_key_name`/`KeySeq::canonical`; a key resolves `/bind`, then a `key_<name>` macro, then the action table, then literal input, the same everywhere. **A new action id goes in five places**: `ACTIONS`, `dispatch_action`, app.js `dispatchActionImpl`, `dispatch_remote_action` and the keybind editor's list (and its `order` array for a new category).
- **The engine records, the App applies**: a command's doings are ordered `TfEffect`s applied through `src/tfrun.rs`; never act on a `tf_engine.execute` result itself.
- **TF's command line and `.tfrc` run once at a cold start** (`src/tfstartup.rs`), never on a reload. **Tests never touch the real `~/.clay`** (a per-process temp home); a test needing a port takes `testserver::free_port()`, and none checks a port by listening on it for a moment (a sibling test's forked child holds the copy until its exec: `testserver::free_port`'s note).
- **TF's status line** replaces Clay's bar only once a script changes it; keep the Rust and JS layouts identical; Separator Style is its look too.
- **Two traps**: `%;` is **not** quote-aware, and TF does **not** expand `%var`/`$[...]`/`$(...)` on a bare top-level file line - only in a macro body or via `/eval`.

### /release Skill

Automated multi-platform build and GitHub release. Invoke with `/release [version]`. Skill files in `.claude/skills/release/`: `SKILL.md` (instructions), `machines.md` (machine details).
