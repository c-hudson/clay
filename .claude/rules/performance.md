---
paths:
  - "src/rendering.rs"
  - "src/remote_client.rs"
  - "src/scrollback.rs"
  - "src/reach.rs"
  - "src/tf/macros.rs"
  - "src/actions.rs"
  - "src/apploop.rs"
  - "src/web/app.js"
  - "src/native_gui/ui/find.rs"
  - "Cargo.toml"
---
# CPU performance: what was measured, and the rules that came of it

Design record for the CPU investigation of 2026-11-22/23 (v1.7.39) and the fixes shipped as v1.8.1 (user request: "investigate clay from a cpu performance perspective with the whole codebase to see if its as reasonably efficent as possible", then "do the performance fixes"). Claude Code loads this file when one of the paths above is read or edited. `.claude/rules/native-gui.md` holds the earlier output-speed round's rules (the bench, the trace, the native GUI's caches); this file is the server, the two consoles, the web page and the build.

**How it is measured.** `perf` is blocked on the development machine (`perf_event_paranoid=4`), so: CPU nanoseconds and voluntary context switches per thread from `/proc/<pid>/task/*/schedstat` and `status`; callgrind unpacked from its `.deb` for attribution (`valgrind.bin --tool=callgrind --instr-atstart=no`, `vgdb instrumentation on`); a flood MUD (N lines at once, or one line per packet at a set rate) into a release musl `clay -D` with one WebSocket client; the console and the SSH console in a pty with a small screen model; the web page in headless Firefox through geckodriver's HTTP API, reading the content process's main-thread CPU and `requestAnimationFrame` gaps. `-D` runs no startup actions (a client's `ConnectWorld` connects a world), and on `-D` world 0 always counts as watched, so an unwatched-world run floods world 1. Every number below is a median of three on that machine; compare runs made back to back, never against these.

- **Rows are counted only while more-mode is on** (`World::add_output`, `counting`). Measuring a line's rows wraps the whole line (`RowMetrics::rows_as` → `display_wrapped_as`), and with more-mode off the count was only added to `lines_since_pause`, which nothing then read: 37% of the server's work per line. Worse, for a world nobody viewed the count stayed at the page size, so the "recount the bottom screenful" block re-measured about a screenful of old lines on **every packet** (main thread 88 µs a packet against 26 for a watched world). With more-mode off nothing is measured: the recount, the two partial-line adjustments and `rows_as`. **Switching more-mode on resets and recounts nothing** (user ruling 2026-11-23: "Switching on the more mode should not get a fresh page. It should just start the counting of lines that are used as part of the more mode"): each world's count stands where it was (a sent command or a release still zeroes it) and rows are added from that moment, which is what the web page and the native GUI already did with their own counts. Result: a plain burst 5.8 → 4.0 µs a line, the unwatched world 135 → 73 µs a packet. A new reader of `lines_since_pause` must not assume it was kept while more-mode was off.
- **A TF `-T` pattern is compiled once per thread** (`tf::macros::with_world_type_regex`, the `WORLD_TYPE_PATTERNS` thread-local, keyed by matching style and pattern, 256 a style). `world_type_matches` runs for every `-T` macro on every line and every hook fire, and compiled its pattern each time, twice for a glob: 30 triggers of which 10 had `-T` cost 6,158 µs a line against 11 for 30 without; now 7.9. Keyed by what the regex is made from, so `/edit`, a new `-m` and a reload need no upkeep. The regex is lent to a closure, never cloned (a cloned `Regex` starts with an empty cache). Left alone because they measured as noise: `compile_hook_pattern` (twice per fired hook), `engine.world_types`, the per-line sort of trigger macros.
- **`is_match` before `captures`** in the two per-line matchers (`actions::check_action_triggers_plain`, `tf::macros::match_trigger`): nearly every line matches nearly nothing, and `captures` runs the capture-group search and allocates. 30 actions and 30 triggers: 14.0 → 9.1 µs a line (with the row count gone).
- **The machine's address list is kept a minute** (`reach::local_ipv4_addrs`, `LOCAL_ADDRS_TTL`; `still_fresh` is the rule). Listing it runs a subprocess on every platform (`hostname -I`, `ipconfig`, `ifconfig`), `build_reachability_info` asks for it, and `build_global_settings_msg` asks for that: so every login, every settings broadcast, on the event loop. Each login stalled the whole server 52 ms; now 1.4. `reach::forget_local_addrs` at the explicit refreshes (`/reach --refresh` before the report is built, `request_reachability_refresh`). The certificate's own listing (`get_local_ip_addresses`) is not cached: it runs at start only. And **`util::run_command_capture` waits in steps that grow from 1 ms to 50** (it slept a flat 50 ms before looking, so a 2 ms tool cost 50).
- **The archive writer sleeps while it has nothing queued** (`scrollback::WriterMsg`): `recv` with no timeout when its batch is empty, `recv_timeout(until the flush is due)` when it isn't. It woke every 50 ms for the life of the process, 20 times a second, to look at a shutdown flag; `flush_and_close` now sends `WriterMsg::Wake`. **Its two inserts are `prepare_cached`**: parsing them per row was two fifths of the writer's work (archive on: 17.8 → 12.5 µs a line).
- **The GUI reload flag wakes its loop** (`GUI_RELOAD_NOTIFY`, a `tokio::sync::Notify` as `GUI_QUIT` is): the headless loop polled `GUI_RELOAD_REQUESTED` every 100 ms in every GUI's in-process Clay and in the Android app's bundled server, which never sets it - 40 wake-ups a second, now none. Whoever sets the flag notifies.
- **The keepalive's "is `next_seq` above the buffer" check doesn't walk the buffer** (`World::highest_held_seq`): the paged-in archive prefix is scanned (made-up seqs in several runs), then the last live line and the last held line. 2.7 ms per client per keepalive on a million-line session, now 0.17. Under `cfg(test)` every call is checked against the plain scan.
- **The consoles pace the draws that network and app events ask for** (`rendering::DrawPacer`, `DRAW_PACE` 16 ms; a pure struct, one per loop). A burst was already one draw (the loops drain what is queued), but text arriving a line per packet drew everything per event: `terminal.draw` plus a repaint of the output area. Such a draw now happens at once when the last paced one was at least a frame ago and is otherwise **owed**, with a timer (`draw_sleep` in `run_app`, `draw_due` in `run_console_client`) that brings the loop back, so the last line is never left undrawn. **Urgent** causes never wait and take an owed draw with them: terminal input (keys, paste, mouse, resize), the keepalive/prompt/process/reveal timers, `needs_terminal_clear`, a popup coming or going, a `terminal.clear()` after a splash clear, a turn that ran `run_terminal_ops`. A draw for input alone opens no frame, so the first reply after a keystroke is drawn at once. A new cause of a draw is paced unless there is a reason it can't wait.
- **Only a world on the console's screen asks for an output repaint** (`App::console_shows`: either pane). `add_visible_run` and `handle_telnet_event`'s stats set `needs_output_redraw` for any world; a busy world in the background cost the console a whole repaint per packet. Two things that had been relying on that: the two `terminal.clear()` sites after a splash clear (`World::needs_redraw`) now set `needs_output_redraw` and an urgent draw themselves - without that a background world's first text would blank the screen; and a gagged run under F2 sets the flag for a shown world (`add_gagged_run`). `add_output_to_world`, `emit_client_lines_marked` and `handle_disconnected` ask `console_shows` too (they asked `current_world_index`, missing a split's other pane).
- **The SSH console draws what a message changed** (`App::remote_message_draw` → `RemoteDraw`, asked before the message is applied): nothing for text, stats or held-line counts of a world in neither pane, an unchanged `ActivityUpdate`, `UnseenUpdate`/`UnseenCleared`; the bar alone for a new activity count; everything for whatever isn't named, as before. It drew everything for every message, twice a packet (each packet's text is followed by an `ActivityUpdate`). Its loop keeps two kinds of draw: `needs_redraw` (input, timers: at once, and the output pass always - its key paths were written against always-repaint and set no flag) and `ws_dirty` (a server message: paced, the output pass only when `needs_output_redraw`, a popup change or a clear asks). `reveal_due` is set only by an output pass that ran.
- **The web page rebuilds its bar once a frame after the server's counter messages** (`statusBarSoon` in the `UnseenUpdate`, `UnseenCleared`, `ActivityUpdate` and `PendingLinesUpdate` handlers; at once while `document.hidden`, where no frame comes; `ActivityUpdate` calls `reportBadge()` itself so the taskbar badge never waits). Each rebuilt the whole bar on the spot and read the layout while the lines just inserted were unlaid-out: a layout per message, two or three messages a packet. With the palette below, the page's main thread: 0.82 → 0.54 ms a line at 200 lines a second, 0.58 → 0.20 at 1,000, and 0.27 → 0.12 ms a packet for a world it isn't showing. `the_web_page_rebuilds_its_bar_once_a_frame_and_reads_the_palette_once` pins both.
- **The web page reads the theme's ANSI palette once per theme** (`ansiPaletteKept`, `forgetAnsiPalette` in `applyThemeColors` and `applyThemeAppearance`, which every writer of `#theme-vars` calls). `parseAnsi` read the 16 CSS variables through `getComputedStyle` for every coloured line. The two variables are declared near the top of the script, before the theme functions can run at start; and never assign `parseAnsi`'s own locals from outside it (that once threw under strict mode on every theme change).
- **The clock's text is set only when it changes** (`updateTime`, every second).
- **The build.** The static Linux builds (`target_env = "musl"`: the x86_64 and ARM64 assets, the Drobo build) use **mimalloc** as the global allocator (`Cargo.toml` target dependency, `#[global_allocator]` in main.rs; `--version`'s Features line says `mimalloc`): musl's own `malloc` was 27% of the work per line and now and then fell into a slow mode (half the run in `mmap`/`munmap`). Every other platform keeps its own allocator. It costs memory: 132 MB against 62 after a 200,000-line burst, 34 against 23 after 20,000 lines (the user's choice, 2026-11-23). And **`[profile.release]` is fat LTO with one codegen unit** (the musl build 40 s → 3 min 40 s, 36.0 → 25.9 MB); a builder that can't finish with it builds that asset with `CARGO_PROFILE_RELEASE_LTO=thin` and the release summary says so.
- **`./build.sh --fast` is the quick build** (user request 2026-12-16, "less optimized ... the least amount of time without worrying about binary size"; it had been offered on 2026-12-02 and declined then for the binary's size). Cargo's `[profile.fast]`: `inherits = "release"` (so opt-level 3, no debug assertions or overflow checks, as the release build behaves), `lto = false`, `codegen-units = 256`, `incremental = true`; build.sh passes `--profile fast` and reads `target/fast` (the servers' `target/servers/fast`), so it never invalidates `target/release`. Measured on the development machine (12 threads), the build.sh GUI build (`native-gui,native-audio,ssh-transport,shell-worlds`): from nothing 3 min 21 s; Clay's crate after a one-line change **20 s against the release build's 6 min 17 s** (which runs on one core; peak memory 2.5 GB against 5.3); the binary 105 MB against 66. Speed, `clay -D` taking in a 500,000-line flood with one WebSocket client (CPU seconds, medians of three, back to back): release 1.40, fast 1.49 (+6%). **Clay's crate stays at opt-level 3**: `[profile.fast.package.clay] opt-level = 0` rebuilt in 7.3 s but took 8.8 s on the flood (6.3 times the release build), and 1 saved only 3 s (17.5). Never use the fast profile for a release asset.

**What it came to** (µs of server CPU per line or packet; v1.8.0 → the code fixes → with mimalloc → with fat LTO too):

| Run | v1.8.0 | code | + mimalloc | + LTO |
|---|---|---|---|---|
| 200,000 lines at once | 5.79 | 4.26 | 3.32 | 2.05 |
| the same, coloured | 7.77 | 5.54 | 4.02 | 2.43 |
| one line per packet, 2,000 a second | 75.2 | 68.0 | 69.8 | 57.6 |
| the same for a world nobody views | 135.5 | 71.6 | 71.1 | 60.9 |
| 30 actions and 30 TF triggers | 13.96 | 9.13 | 7.80 | 6.34 |
| 30 TF triggers, 10 with `-T` | 6,158 | 7.86 | | |
| archive on | 17.84 | 13.14 | 9.04 | 7.43 |

Console, one line per packet at 2,000 a second: 273 → 47 µs a packet, 58 MB of terminal output → 2 MB; at 200 lines a second 348 → 120 µs a line; a flood on a world not shown 263 → 46 µs a packet and 9.4 MB → 19 KB drawn. SSH console: 541 → 48, 598 → 123, 495 → 48 (25 MB → nothing drawn). A key typed during a flood is echoed within a millisecond, before and after.

**Found while checking, fixed after v1.8.1:** the console printed "✨ Connected!" only when `AppEvent::ConnectionSuccess` was handled by `run_app`'s batch-drain loop, never by its select arm, so the line came and went with timing (less often with the faster build). User ruling 2026-11-23: every successful connection says it once - see "A connection is made through one function" in `.claude/rules/connections.md`.

**Tried and taken out again: inserting the shown world's lines once a frame instead of once a message** (a `frameBatch` that `endAppendBatch` parked and the scroll frame flushed, with a `flushFrameBatch()` in front of every other writer of the output's lines). Built, checked for order and completeness in headless Firefox, and measured after the bar and palette fixes: nothing at 200 lines a second (2,236 ms against 2,179), 6% at 1,000, 3% on a burst. The browser already lays out once a frame once nothing reads the layout in between, so what remained was per frame, not per line. Not worth a standing rule that every new writer must flush first; don't redo it without a profile that says otherwise.

**Measured and left alone** (noise, or not worth its risk): decode's four passes; TF hooks and `sync_tf_world_info`; the session log; the per-client JSON copy; `ActivityUpdate` per packet on the wire (it shares the socket write with the text; sending it only when a client's count changed needs per-client state); `waitpid` per loop turn; more-mode holding and releasing; `InitialState`'s buffer scans (18 ms at a million lines); the web page's F4/F5 typing and more-mode release; the native GUI's per-frame walks; thin LTO (1-5%). **Not done:** the native GUI's idle wake-ups (about 68 a second, cause not profiled); the server's uncapped line buffer (268 MB per million lines: memory, a past decision); the web page's ResizeObserver invalidating its view metrics on every append (cheap once the bar and the insert are per frame, and skipping it risks a stale `UpdateViewState`).

**Searching (2026-11-30; user request: "speed up the searching via --grep or /recall ... make sure the regexp is compiled once instead of on each line"; out of scope by ruling: storing the output in the database again).** Measured with the `#[ignore]`d `bench_search_in_memory` (tests.rs: a million 80-column lines, half coloured) and `bench_search_archive` (scrollback.rs: a million rows over three worlds, kept in `$CLAY_BENCH_DIR`, never /tmp): `CLAY_BENCH_DIR=~/.cache/claude-scratch/clay/bench CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --release --target-dir ~/.cache/claude-scratch/clay/bench-target bench_search -- --ignored --nocapture --test-threads=1` (its own target dir, so the release `target/` is untouched). Medians of three, ms:

| Search | before | after |
|---|---|---|
| F4 `*dragon*`, one keystroke | 149,997 | 125 |
| `/limit -msimple dragon`, F5 `dragon` | 349, 346 | 110, 112 |
| `/recall *dragon*`, `*the*` | 490, 541 | 151, 210 |
| `/recall 10` | 103 | 3.6 |
| `/recall -t -A2 *dragon*` | 895 | 144 |
| `/recall -mregexp dragon` | 433 | 91 |
| archive, one world (`--grep=host -D`, `/recall -D`) | 359, 386 | 232, 254 |
| archive, every world (`clay --grep -D`) | 830 | 239 |
| `GrepArchive`, three worlds | 745 | 496 |
| `strip_ansi_codes`, a million lines | 199 | 49 |

- **A pattern is compiled once per search, never per line or per frame.** The console's F4 / `/limit` built a `Regex` for every line on every keystroke (Glob, F4's default, and Regexp): 150 s a keystroke on a million lines. Now `FilterPopup::matcher` → `LineMatcher`, once per `update_filter`; the native GUI's Find and Search build `find::Matcher` once per walk (`visible_lines` called `matches_filter` per line per frame); app.js keeps the last pattern's test (`filterTesterOf`, pinned by `app_js_builds_the_filter_test_once_per_pattern`). A substring test lower-cases its needle once and uses `util::contains_ignore_case` (no allocation while both are ASCII, the same answer as `to_lowercase().contains`).
- **Nothing copies a world's buffer to search it.** Every console F4/F5 key path cloned `output_lines` first (to dodge the borrow checker): `App::refresh_filter`/`refresh_search` borrow the fields apart. `/recall` cloned the buffer for every call, `/recall 10` and `/quote #` included: `recall_lines` collects pointers (`execute_recall_with_source` is generic over `Borrow<OutputLine>`).
- **Display text is built only for what is shown.** `execute_recall_with_source` made every searched line's display string (mud tag, `»`, `-t`'s local time, `#`) and then kept the matches: a first pass now decides the matches, a second builds the shown lines and their `-A/-B/-C` context.
- **Strip into a reused buffer.** `util::strip_ansi_reuse(s, &mut buf)` returns `s` itself when there's no escape code, else the buffer; `util::strip_mud_tag_cow` borrows when there's no tag; `strip_ansi_codes` copies the runs between escapes (4x faster, and it runs once per line on the server's trigger path too). Both rewrites are checked against the old char-by-char versions, kept as test oracles, on 200,000 generated strings. The native `find::plain` borrows when it can.
- **The archive** (`.claude/rules/archive.md`): rows read borrowed and copied out only on a match; one compile and one connection for every world; every world walks `id` instead of sorting the table by `wseq`; one world names its index. `PRAGMA mmap_size` (256 MB) was measured and left out: 4-10% here, inside the run-to-run noise, and a mapping is a question of its own on 32-bit Termux and Windows. Not done: one scan for a `GrepArchive` of every world (a world's rows are scattered through the table, so three per-world index walks cost twice one table scan; it would need each world's cut and limit applied in one pass).
- **Off the loop and over the network**: `/recall -D` and `GrepArchive` read the archive on a blocking thread, `clay --grep=host` has the server match its live lines (`GrepLive`) instead of downloading every line, and a large grep answer is paced to the client (all in archive.md).

**Hot reload (2026-12-09; user report: reloading "seems like it's currently taking a lot of time but maybe there's a lot to read in the scrollback", the console's, "specifically when sent a signal").** Measured with a release musl console in a pty (its own HOME, Debug Mode on), a fake MUD flooding N lines (`reference/fake-mud-server.py --flood=N --quiet`; `--mccp2-real`, `--mccp2-ignore-dont` and `--bursts` were added for this), then `SIGUSR1`, each step timed from debug.log as it appeared. ms from the signal to the successor ready:

| Run | before | after |
|---|---|---|
| 100,000 lines held | 785 (save 734) | 72 (save 23, load 32) |
| 1,000,000 lines held | 7,691 (save 7,319) | 566 (save 225, load 320) |
| an idle compressed world whose server never ends its stream | 12,937 | 2,022 |
| the same, the server ending its stream on `DONT MCCP2` | 25 | 25 |

- **The reload state is written through a 1 MiB `BufWriter`** (`persistence::save_reload_state`, flushed before the exec so a failed write is an error there). Each kept line was a `writeln!` straight to the `File`: a system call for each piece of each line. The file holds every line of every world since the last cold start (the uncapped buffer above), so it only grew. Loading was never the problem (linear, about 0.3 µs a line). `bench_reload_state` (tests.rs, `#[ignore]`, `$CLAY_BENCH_DIR`) compares the two writers and the load on a million lines.
- **A reload deferred for compressed worlds wakes its loop at the deadline** (`App::mccp2_reload_wake`, pulled into `prompt_check_sleep` by both loops next to the timed-prompt pull-in). `mccp2_reload_ready_to_exec` was polled once per loop pass and nothing woke the loop at the 2 s deadline, so an idle console waited for its 15 s keepalive (60 s headless) - a typed `/reload` hid it, the typist's next key being a wake-up; a signal to an idle console showed it.
- **Every reload leaves its times in debug.log, Debug Mode or not**: `RELOAD-TIME: waited N ms for compressed (MCCP2) worlds[, gave up]` and `state saved: <lines>, <MB> in N ms` from the old process (`CLAY_RELOAD_BEGAN`, Unix ms, set for the successor), `state loaded: <MB> in N ms` and `ready N ms after the reload began` from the new one (`persistence::note_reload_ready`, before each loop starts: the console's `run_app`, `apploop::run_app_loop`). Debug Mode's own lines can't bracket the load: it is applied after it.
- **Not changed, reported**: the attached clients' reconnect floor (native GUI 2 s, then 1 s steps; app.js 2 s), the native GUI master's 10 s start limit (`start_clay` gives up, and the state file is consumed by then), and the native GUI cache save's occasional `can't save .../native-gui-cache/server-<host>_<port>.json: No such file or directory` (two save threads sharing one `.json.tmp`, by reading; seen in this machine's debug.log).

# Binary size: what was measured, and what was ruled (2026-12-10)

User request 2026-12-09: smaller binaries by dropping libraries of little use or doing their
job another way; compressing the binary was ruled out.

**How to measure:**
- `nm -S -C --size-sort` on an unstripped release binary (`target/x86_64-unknown-linux-musl/release/clay`;
  `target/native-gui/x86_64-unknown-linux-gnu/release/clay`, which `build-linux-gui.sh` leaves behind),
  summed by each symbol's first path segment. That is what cargo-bloat does; LTO's inlining
  blurs the edges.
- `cargo tree --offline --target <triple> --features <f> --prune <crate>` gives the crates only
  one dependency brings in.
- **Trap:** generic code a dependency instantiates in a shared crate shows only once the
  dependency is gone. The keyring client measured 0.36 MB, and removing it saved 2.1 MB,
  1.6 MB of that zvariant code for its D-Bus types.

**v1.8.9, console musl (26.8 MB):**
- Clay's own code 5.2 MB; the unwind tables 1.8 MB.
- The embedded web client, 1.76 MB of text (0.48 MB comments, 0.33 MB indentation).
- russh 1.7 MB that only it brings in.
- igd-next about 0.4 MB: it alone turns on hyper's HTTP/2 (h2).
- regex, serde, SQLite, reqwest, rustls and alacritty_terminal are all needed.

**Done** (v1.8.10: Linux GUI 76.3 → 69.6 MB, Windows 58.4 → 57.6 MB, macOS universal 98.7 →
96.0 MB; `.claude/rules/native-gui.md`, the vendored crates). The image-format cut reaches
Linux only: gpui-pre-windows, -macos and -apple ask `image` for the same formats.
- gpui-pre and gpui-pre-linux vendored without OpenEXR/TIFF/etc., SVG text and the keyring:
  6.15 MB.
- The bundled fonts without unreachable glyphs: 0.54 MB.

**Declined, with their sizes:**
- **System `ssh` in place of russh** (1.7 MB): the Android app has no ssh program, so two
  transports would be kept.
- **Rewriting gpui-component's widgets** (2.9 MB): its text input above all.
- **Own UPnP code in place of igd-next** (0.4 MB).
- **Stripping comments from the embedded web files** (0.8 MB): "not now".
- **Cutting the fonts to the web's Latin subset** (2.8 MB): it breaks the GUI's fallback for
  characters the system monospace font lacks.
- **`panic = "abort"`**: never offered. `clay_multi`/`clay_web` catch one user's panic
  (`instance.rs`), and the unwind tables are what crash backtraces read.

**Not replaceable in the GUI:** naga/wgpu, accesskit (screen readers), and zbus (Clay's own app
menu, notifications and badge use it).
