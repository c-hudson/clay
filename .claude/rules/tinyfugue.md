---
paths:
  - "src/tf/**"
  - "src/tfrun.rs"
  - "src/tfstartup.rs"
  - "src/keynames.rs"
  - "src/chords.rs"
  - "src/keybindings.rs"
  - "tests/tf/**"
---
# TinyFugue compatibility

Design record for the TF engine, its script-test suite, the key-name grammar and dispatch order, the status line. Claude Code loads this file when one of the paths above is read or edited; CLAUDE.md ("Rules That Bite Everywhere") keeps each rule as one sentence with a pointer here. The text below is the full detail, history and function names, moved verbatim from CLAUDE.md on 2026-11-08. Complements docs/design/TINYFUGUE-COMPAT.md (design record) and reference/tf-engine.md.

Clay's TinyFugue (TF) compatibility layer (`src/tf/`) and its keybinding grammar
(`src/keynames.rs`, `src/chords.rs`, `src/keybindings.rs`) are specced against real TF
5.0 in `docs/design/TINYFUGUE-COMPAT.md` (design record — per-key and per-command ruling tables,
changed defaults, intentional differences) and `docs/markdown/06-tf-commands.md` /
`docs/markdown/07-keyboard-shortcuts.md` (user-facing).

- **Script-test suite**: `tests/tf/cases/*.tf` + `.expected`, run via `cargo test
  tf_script` (harness: `src/tf/script_tests.rs`). Add a fixture by writing the `.tf`
  file, then run `tools/tf-oracle.sh --write <name>.tf` to generate its `.expected`
  from real `tf` (needs `tf` on `PATH` — `apt install tf5`) — never hand-write an
  `.expected` file. A case needing the real TF library starts with `;; requires-lib`
  and is skipped (not failed) when `$TFLIBDIR`/`/usr/share/tf5/tf-lib` isn't found.
- **The xfail ledger** (`tests/tf/xfail.txt`, format `case-name | substring-of-failure`):
  a known-failing case is listed here, not silently left red. A listed case that
  starts passing is itself a test failure ("remove it from xfail.txt") — that's the
  signal a fix landed. Never add an entry to make a red test green without a real,
  understood gap behind it.
- **Key-name grammar and dispatch order**: every key name (`keybindings.dat`, `/bind`,
  a live keypress, the web keybind editor) is canonicalized through
  `crate::keynames::parse_key_name`/`KeySeq::canonical` — this is the one place chords
  (`^X^R`), TF's raw spellings (`^[b`, `\033`), and case-significant `Esc-` forms
  (`Esc-j` != `Esc-J`) are understood. A pressed key resolves in this order, identical
  on console and web/GUI/SSH-console clients: (1) a `/bind`/`/def -b`/`-B` match, (2) a
  `key_<name>` macro, (3) the built-in action table (`ACTIONS`/`dispatch_action`), (4)
  literal character input.
- **Three-UI rule for a new action id**: adding to `ACTIONS` in `src/keybindings.rs`
  is not enough on its own — `dispatch_action` (console), `dispatchActionImpl` in
  `app.js` (web/GUI), `dispatch_remote_action` in `src/remote_client.rs` (the SSH
  remote console keeps its **own** copy of the dispatcher, so this is a fourth site,
  not covered by the other three — an action missing here does nothing at all when the
  key is pressed over SSH), and the keybind editor's action list (it reads
  `actions_json`, but a new category string also needs adding to its own `order` array
  or the whole category is silently hidden) all need the new id, or an interface
  silently can't run it. `RunKeyBinding{key, kbnum}` is the wire message a remote client sends back to the
  server when a keypress matches a TF `/bind` entry the server told it about
  (`tf_bound_keys_json`/`GlobalSettingsMsg`) — TF `/bind` state lives only in the
  server's own `TfEngine`, so a remote client can't run one locally.
- **The engine records, the App applies.** A TF command's output, sends, Clay commands,
  world definitions, connects, shell escapes and the rest are ordered `TfEffect`s
  (`src/tf/effects.rs`) collected per command frame; the App applies them through
  `src/tfrun.rs` (`run_tf_effects_console`/`_client`/`_daemon`, and
  `apply_tf_effects_now` + `deferred_tf` for synchronous callers such as hooks and
  triggers). New App code should run TF through those, not act on a
  `tf_engine.execute` result itself, or it drops everything but the result. A special
  variable bound to a Clay setting (`special_vars::BOUND`: more, wrapspace, isize,
  insert) emits `TfEffect::Setting(name, value)` - the value must travel with
  the effect, because `sync_tf_world_info` re-mirrors Clay's settings into those
  variables and would otherwise overwrite the new value before the effect is applied
  (an rc's `/addworld` before a later `/set` of one did exactly that). Clay has no
  non-visual mode (user ruling): `%visual` always reads `on`, and `/visual off` is
  refused (`special_vars::NO_NONVISUAL_MODE`).
- **TinyFugue startup** (`src/tfstartup.rs`): TF's own command line (`clay mymud`,
  `-f`, `-c`, `-L`, `-n`/`-l`/`-q`) and the first of `~/.tfrc`, `~/tfrc`, `./.tfrc`,
  `./tfrc`, run once at a cold start - never on a reload or crash restart, which carry
  the whole TF state over instead (`src/tf/snapshot.rs`, `tf_state=` in the reload
  file). The user ruled `-v` stays "version" and nothing auto-connects to the first world.
- **Tests never touch the real `~/.clay`**: under `cfg(test)` `get_home_dir()` is a
  per-process temp home and the engine's `HOME` points there too. A test that needs
  a file writes it under that home or `std::env::temp_dir()`. A test that needs a port
  for a server to bind takes `testserver::free_port()` - never "bind port 0, read it,
  drop it, bind again": the kernel can hand that same ephemeral port to another test in
  between, which is how "Address in use" failures came and went at random.
- **TF's status line** (`src/tf/status.rs`) replaces Clay's separator bar - in the
  console, web/GUI/Android (`#tf-status`, `layoutTfStatusRow` in app.js, a port of
  `status::layout_row`) and the SSH console - only once a script changes it
  (`StatusLayout::customized`); `App::refresh_tf_status` evaluates every world's view
  and sends `WsMessage::TfStatus` on change. Keep the Rust and JS layouts identical.
  **Separator Style is the look of TF's line too** (user ruling 2026-10-28): each
  interface pads with `_` on its output background for TinyFugue and with spaces on the
  status-bar colour for Web (`status::pad_for`; console `render_tf_status`, app.js
  `renderTfStatus` + `tf-status-tinyfugue`, native `chrome.rs status_bar`). `StatusView.pad`
  is non-empty only when a script set `%status_pad` (`StatusLayout::set_vars`, kept by
  `on_assign`/`on_unset`); a script's `%status_attr` applies in either look. The setting
  is applied through one path, `App::set_separator_style` (Settings in every interface,
  `/setup`, the Theme Editor's `UpdateSeparatorStyle`), which on TinyFugue → Web calls
  `status::reset_to_clay` (TF's layout and the `status_*` variables a script set back to a
  fresh engine's, the flag off) - the one way back to Clay's bar short of a cold start,
  since nothing else clears the flag and the TF snapshot carries it through `/reload`.
- **`/quote -i` (Clay's own; user request 2026-11-30, for a trivia helper): a background `!command` reads its world's lines on its standard input.** `QuoteShell::feed` pipes the command's stdin (`QuoteShell::process`); `App::start_quote_source` gives the `QuoteSource` a `QuoteFeed` - the quote's world by name (its process's), a bounded queue (`QUOTE_FEED_MAX`, a line that finds it full is dropped and counted, logged once: a command that stops reading never holds Clay up) and a writer task, aborted with the reader when the source drops (`/kill`, the command ending, quit; a `/reload` ends it as it ends every background quote's command). `App::feed_quotes` is called once per complete MUD line at the top of `process_server_data`'s complete-line branch - before the quiet-login, suppress-blanks and watchdog gags and `process_triggers`, so a gagged line is fed and a `/substitute`d one as the MUD sent it; not partial lines or prompts, not the keepalive reply, not Clay's own lines - and returns at once while `quote_sources` is empty (a per-line step behind a gate). Escape codes come off unless `-A`; link marks always. `-i` is refused with `-S` and for any source but `!`. The point: MUD text reaches a helper as data, never through a shell command line an action builds.
- **`/ps -c<count> <pid>` (Clay's own; user request 2026-12-15) changes the runs a `/repeat` has left** (`TfProcess::remaining`, /ps's COUNT): `5` sets it, `+2` adds, `-1` takes away; the count is the rest of the word or the next word (`-c 5`, `-c -1`). `builtins::ps_change`. A count that comes to 0 removes the process at once - leaving it at `Some(0)` would cost one more run, since the loop decrements before running and removes after - with no KILL hook (that is `/kill`'s, and a repeat that runs out fires none). Errors, nothing changed: a `/quote` (no count), `+`/`-` on a repeat with no count (`i`; a plain count gives it one), an unknown or missing pid. Silent on success, like `/kill`. PS's bad-option line stays real tf's (`-srq -w<string>`), as QUOTE's leaves out `-i`.
- **`/ps -<time> <pid>` (Clay's own; user request 2026-12-21) changes the time between a process's runs, and /ps's COUNT shows a `/quote`'s lines left.** The time is read as `/quote` reads its own (`parse_tf_time`: seconds, **hours:minutes** - `-0:30` is 30 minutes, as real tf's PTIME shows it `0:30:00` - or hours:minutes:seconds), a digit or `.` in an option word, letters after it more options; with `-c` in either order, both checked before either applies (`ps_change`). The next run is the new interval after the last one, never earlier than now: the loop moves `next_run` on by `interval` at each run (`run_tf_processes`), so the last run was due `interval` before it, and an earlier `next_run` would make the loop catch up in a burst. A `-P` process goes on the timer (`on_prompt` off); `interval_given` is set, so PTIME shows it; the snapshot keeps both. A bad time is `PS -<text>: Invalid time (...)`, tf's own bad-option line unchanged. **COUNT** for a quote is `lines.len()` unless `TfProcess::source_open` - a background `!command` still running (set by `App::start_quote`, cleared by `App::quote_source_ended`, false in a restored snapshot: the reload ended the command) - where it stays blank; real tf leaves a quote's COUNT blank (checked 2026-12-21), so this is a known difference. Tests: `test_ps_time_changes_the_time_between_runs`, `test_ps_count_shows_a_quotes_lines_left` (builtins), `test_ps_time_is_what_the_process_loop_runs`, `ps_counts_a_command_quotes_lines_once_its_command_has_ended` (tfrun).
- **`/repeat -i <name>`, `-o`, `-q` (Clay's own; user request 2026-12-16) name a repeat, replace the one with the name, and keep quiet** (`TfProcess::name`/`quiet`). A name is one word, case-sensitive, never all digits (it would read as a pid); while a process has it - registered, or a `StartProcess` still waiting in `engine.effect_frames`/`effects` (two in one macro body; `TfEngine::process_named`) - a second `-i` of it is refused (`%?` 0) and `-o` removes the old one with no KILL hook (`remove_process_named`), the new one taking the next pid; `-o` alone is an error; `-S` with `-i` checks and replaces but holds no name after. **`-q` silences every message**: `repeat_is_quiet` reads the options first, `repeat_command` returns its error lines instead of emitting them, `cmd_repeat` drops them, and the `StartProcess` arm skips the start notice for a quiet process. **A name works wherever a pid goes** (user answer the same day): `TfEngine::process_ref` in `/kill` (the KILL hook still gets the pid), `/ps <pid>` and `/ps -c`. `/ps` adds a NAME column before COMMAND only when a listed process has a name (as wide as the longest, at least 4), so a table with no names is tf's. The snapshot keeps the name (`SnapProcess::name`). REPEAT's bad-option line stays tf's (`-<time> -PS -w<string> -n`).
- **A bad option gets real tf's answer, word for word** (user request 2026-12-10: a dozen commands said nothing, sent the text to the MUD or wrote a file named `-z`). `builtins::invalid_option` (`<NAME> -z: invalid option`, then `<NAME>: options: ...`; the name keeps tf's case - upper for a builtin, lower for a tf-lib macro such as `echo`, `send`, `world`, `prompt`), `invalid_enum_value` for a bad `-m`/`-s` value, and `builtins::scan_options` for the options as tf's getopts reads them (bundled letters, a value attached and possibly empty, `--` ends them). The `/def` grammar marks its errors (`macros::BAD_OPTION`/`BAD_STYLE`/`BAD_HOOK`) and each command words them with its own name (`macros::option_error`). `getopts()` prints the two lines with the macro's name (`%0`). The check is `bad_option_cases` (script_tests.rs): `bad_options_answer_as_real_tf_does` runs Clay, `bad_options_table_is_real_tfs` runs real tf on the same lines - not an `.expected` fixture, since the script harness fails any case that errs. `/send`, `/log`, `/world` and `/quit` are read the same way by TF's function (the console) and `parse_command` (clients), which says tf's lines as `Command::Usage`.
- **Two traps found the hard way**: `%;` (TF's command separator) is **not**
  quote-aware — a naive quote-aware splitter looks more correct but is wrong; real TF
  splits on every `%;` regardless of surrounding quotes. And TinyFugue does **not**
  expand `%var`/`$[...]`/`$(...)` on a bare top-level line read from a file — only
  inside a macro body, or via `/eval`'s own substitution pass; a script-test probe
  that needs expansion must be wrapped in a macro or `/eval`, and any engine change
  that substitutes a top-level file line unconditionally is reintroducing this bug.
- **TF control flow in macros** (moved from CLAUDE.md, 2026-12-03): a body is split by `%;`, its blocks grouped by `split_body_preserving_control_flow()`; plain text in a loop body becomes `SendToMud`, queued in `engine.pending_commands`.
