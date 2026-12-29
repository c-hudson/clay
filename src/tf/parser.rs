//! TinyFugue command parser.
//!
//! Parses commands starting with `/` and routes them to appropriate handlers.

use super::{TfCommandResult, TfEngine, TfValue, TfHookEvent, TfMacro, TfMatchMode};
use super::control_flow::{self, ControlState, ControlResult, IfState, WhileState, ForState};
use super::macros;
use super::hooks;
use super::builtins;

/// Check if input is a TF command (starts with / prefix)
pub fn is_tf_command(input: &str) -> bool {
    let trimmed = input.trim_start();
    trimmed.starts_with('/')
}

/// Check if a command name (without prefix) is a TF command
pub fn is_tf_command_name(cmd: &str) -> bool {
    // `dokey_<name>` (TF-parity plan Job 21/P2.5): every name kbfunc.tf's own
    // `dokey_<name>` wrapper macros cover, checked as a dynamic prefix rather
    // than one `matches!` arm per name (36 of them) - see
    // `builtins::DOKEY_WRAPPER_NAMES`.
    if let Some(suffix) = cmd.strip_prefix("dokey_") {
        if builtins::is_dokey_wrapper_name(suffix) {
            return true;
        }
    }
    matches!(cmd,
        "help" | "prompt" |
        "status_add" | "status_rm" | "status_edit" | "status_defaults" | "status_save" |
        "status_restore" | "clock" |
        "set" | "unset" | "let" | "setenv" | "listvar" |
        "echo" | "beep" | "quote" | "substitute" | "escape" | "hilite" | "nohilite" | "partial" | "export" |
        "expr" | "test" | "eval" |
        "if" | "elseif" | "else" | "endif" | "while" | "for" | "done" | "break" |
        "def" | "undef" | "undefn" | "undeft" | "list" | "listdef" | "purge" |
        "bind" | "unbind" | "hook" | "unhook" |
        "load" | "save" | "require" | "loaded" | "lcd" | "cd" | "pwd" | "log" |
        "sh" | "time" | "runtime" | "recall" | "repeat" | "ps" | "kill" |
        "fg" | "trigger" | "input" | "grab" | "gag" | "ungag" | "exit" | "shift" | "bamf" |
        // These are also TF commands (mapped to Clay equivalents)
        "say" |
        "quit" | "dc" | "disconnect" | "world" | "connect" | "listworlds" |
        "listsockets" | "connections" | "l" | "ban" | "addworld" | "version" |
        "addtiny" | "addlp" | "addlpp" | "adddiku" | "addtelnet" |
        // Note: "send" maps to Clay's /send command, but TF's /send has different options
        // so we route it through TF to handle -w flag properly
        "send" |
        // Tier 1: Simple commands
        "toggle" | "return" | "result" | "not" | "suspend" | "dokey" | "histsize" |
        "login" | "nologin" | "quiet" | "noquiet" | "quitdone" | "visual" | "lp" | "lpquote" |
        "insert" | "borg" | "redef" | "shpause" | "sockmload" | "background" | "clearfull" |
        "cleardone" | "gpri" | "hpri" | "isize" | "ptime" | "wrapspace" |
        "kecho" | "mecho" | "qecho" |
        "localecho" | "sub" | "replace" | "tr" | "cat" | "paste" | "endpaste" |
        // Tier 2: Trigger shortcuts
        "trig" | "trigp" | "trigc" | "trigpc" | "untrig" |
        // Tier 3: World management
        "unworld" | "purgeworld" | "saveworld" | "loadworld" |
        // Tier 4: Spam detection
        "watchdog" | "watchname" |
        // Tier 5: Stubs
        "telnet" | "finger" | "getfile" | "putfile" | "liststreams" |
        "changes" | "tick" | "edit" |
        // Job 15: missing builtins + stdlib one-liners (plan section B, P1.14)
        "recordline" |
        "ismacro" | "isvar" | "features" | "then" | "do" | "restrict" | "core" |
        "sys" | "xtitle" | "more" | "wrap" |
        "first" | "rest" | "last" | "nth" | "ver" | "man" | "nogag" |
        "true" | "false" | ":" |
        "limit" | "unlimit" | "relimit"
    )
}

/// Execute a TF command and return the result.
///
/// Runs in its own effect frame (see `super::effects`): everything the command did is
/// folded into the returned result, in order.
pub fn execute_command(engine: &mut TfEngine, input: &str) -> TfCommandResult {
    run_in_frame(engine, |engine| execute_command_impl(engine, input, false))
}

/// Execute a TF command with pre-substituted input (skip variable substitution).
/// Used by control_flow when it has already done substitution.
pub fn execute_command_substituted(engine: &mut TfEngine, input: &str) -> TfCommandResult {
    run_in_frame(engine, |engine| execute_command_impl(engine, input, true))
}

/// Run `f` in a fresh effect frame and fold the frame into one result. A control result
/// (`/return`, `/exit`, ...) propagates as itself; the effects that preceded it move to the
/// enclosing frame, whose own earlier effects were all emitted already, so order holds.
pub(crate) fn run_in_frame(engine: &mut TfEngine, f: impl FnOnce(&mut TfEngine) -> TfCommandResult) -> TfCommandResult {
    engine.begin_frame();
    let result = f(engine);
    let mut frame = engine.end_frame();
    if result.is_control() {
        for effect in frame {
            engine.emit(effect);
        }
        return result;
    }
    super::effects::push_result_effects(result, &mut frame);
    super::effects::effects_to_result(frame)
}

/// Internal implementation of execute_command.
fn execute_command_impl(engine: &mut TfEngine, input: &str, skip_substitution: bool) -> TfCommandResult {
    // Trailing space is part of the command's argument, as in TF (`/set kprefix=>> `).
    let input = input.trim_start().trim_end_matches(['\r', '\n']);

    // Check for internal encoded commands (from control flow)
    // These use \x1F (unit separator) as delimiter to avoid conflicts with : in content
    if input.starts_with("__tf_if_eval__\x1F") {
        let results = control_flow::execute_if_encoded(engine, input);
        return aggregate_results_with_engine(engine, results);
    }
    if input.starts_with("__tf_while_eval__\x1F") {
        let results = control_flow::execute_while_encoded(engine, input);
        return aggregate_results_with_engine(engine, results);
    }
    if input.starts_with("__tf_for_eval__\x1F") {
        let results = control_flow::execute_for_encoded(engine, input);
        return aggregate_results_with_engine(engine, results);
    }

    // Check if we're currently in a control flow state
    if !matches!(engine.control_state, ControlState::None) {
        let result = control_flow::process_control_line(&mut engine.control_state, input);
        return match result {
            ControlResult::Consumed => TfCommandResult::Success(None),
            ControlResult::Execute(commands) => {
                // Execute the collected commands, emitting each one's effects as it finishes
                for cmd in commands {
                    let result = execute_command(engine, &cmd);
                    if let Some(control) = engine.emit_result(result) {
                        return control;
                    }
                }
                TfCommandResult::Success(None)
            }
            ControlResult::Error(e) => {
                engine.control_state = ControlState::None;
                TfCommandResult::Error(e)
            }
            ControlResult::NotControlFlow => {
                // Shouldn't happen, but fall through
                TfCommandResult::Success(None)
            }
        };
    }

    // Handle commands starting with /
    if input.starts_with('/') {
        // Parse command name from /command format
        let cmd_part = input.split_whitespace().next().unwrap_or("");
        let raw_cmd_name = cmd_part.trim_start_matches('/').to_lowercase();
        let args_str = if input.len() > cmd_part.len() {
            input[cmd_part.len()..].trim_start()
        } else {
            ""
        };

        // "/@name" bypasses a same-named user-defined macro and forces the
        // builtin (finding C.6) - TinyFugue's own escape hatch for exactly
        // the precedence flip below. Only a *leading* "@" on the command
        // word itself is stripped.
        let (cmd_name, force_builtin) = match raw_cmd_name.strip_prefix('@') {
            Some(stripped) => (stripped.to_string(), true),
            None => (raw_cmd_name, false),
        };

        // Check for /tf prefix (TF-specific commands that conflict with Clay)
        // e.g., /tfhelp, /tfgag
        if cmd_name.starts_with("tf") && (cmd_name == "tfhelp" || cmd_name == "tfgag") {
            let tf_cmd_name = &cmd_name[2..]; // Strip "tf" prefix
            return execute_tf_command(engine, tf_cmd_name, args_str, skip_substitution);
        }

        // Control-flow keywords are TF syntax, not commands - real TF never
        // looks these up in the macro table at all, so a macro named e.g.
        // "if" can never shadow /if (this is the "at minimum keep Clay's
        // control flow working" case, independent of "/@").
        let is_control_flow_keyword = matches!(
            cmd_name.as_str(),
            "if" | "elseif" | "else" | "endif" | "while" | "for" | "done" | "break"
        );

        // TinyFugue runs a user-defined macro in preference to a builtin of
        // the same name (finding C.6) - "/@name" and the control-flow
        // keywords above are the only things a macro can never shadow.
        // This inverts Clay's historical order (builtin checked first via
        // is_tf_command_name, below), under which a same-named macro could
        // never be reached at all - see finding 16: a native stub like
        // "/tick" always won over a library's own same-named macro.
        if !force_builtin && !is_control_flow_keyword {
            if let Some(macro_def) = engine.macros.iter().find(|m| m.name.eq_ignore_ascii_case(&cmd_name)).cloned() {
                let results = super::macros::execute_macro_with_raw(engine, &macro_def, args_str, None);
                return aggregate_results_with_engine(engine, results);
            }
        }

        // Check if it's a TF command that should be handled here
        if is_tf_command_name(&cmd_name) {
            return execute_tf_command(engine, &cmd_name, args_str, skip_substitution);
        }

        // Not a TF command or macro - route to Clay
        return TfCommandResult::ClayCommand(input.to_string());
    }

    TfCommandResult::NotTfCommand
}

/// Execute a TF command by name with the given arguments.
/// Handles variable substitution, control flow detection, and dispatch.
fn execute_tf_command(engine: &mut TfEngine, cmd_name: &str, args: &str, skip_substitution: bool) -> TfCommandResult {
    // Trailing space belongs to the arguments, as in TF (`/set kprefix=>> `).
    let rest_check = args.trim_start();
    let lower_cmd = cmd_name.to_lowercase();

    // /if, /while and /for must never have their argument string substituted
    // here, whether or not it happens to contain a literal newline. Each of
    // the three has its own body/condition text that has to reach cmd_if/
    // cmd_while/cmd_for completely raw and be substituted later, at the
    // right granularity, by control_flow.rs itself:
    //   - a multi-line block (macro body, or a single physical line using
    //     "%;" as the separator) needs PER-LINE substitution so a loop body
    //     re-expands %vars on every iteration instead of once up front
    //     (this was already true before P1.7/P1.8 - see the old
    //     "is_inline_control_flow" name this replaces).
    //   - TF's own `/for var min max command` form and the command-form
    //     `/if /cmd%; /then ...` / `/while /cmd%; /do ...` conditions
    //     (P1.7/P1.8, finding C.7/C.8) are NOT multi-line at all when typed
    //     as a single command (e.g. "/for i 1 3 /echo n=%i" has no "\n" or
    //     "%;" anywhere) - substituting eagerly here would expand "%i"
    //     using whatever stale value the variable had *before* the loop's
    //     own /let ever runs, per the plan's explicit warning. So the gate
    //     below no longer requires an embedded "\n": it always defers for
    //     these three commands, the same way /def already always defers
    //     for its own body.
    let is_control_flow_command = matches!(lower_cmd.as_str(), "while" | "for" | "if");

    // Check if this is a /def (or /bind, its exact equivalent per `/help bind` -
    // finding 40 / plan Job 21: `cmd_bind` now builds the very same nameless -b
    // `TfMacro` a `/def -b'<key>' = <command>` would) command - if so, don't
    // substitute variables in the body/command text. It should be stored
    // literally and only substituted when the macro it becomes is actually run.
    let is_def_like_command = matches!(lower_cmd.as_str(), "def" | "bind");

    // /recall and /time args must not be %-substituted: both take a time format
    // (e.g. -t"%H:%M:%S", or /time's own <format> argument) whose "%" sequences are
    // strftime specifiers, not TF variable sigils. TinyFugue itself does not %-expand
    // typed commands, so skipping substitution here is TF-consistent (and matches
    // /time's own "/command" form, finding B's "both" ruling - the nested command must
    // get an ordinary, fresh substitution when `cmd_time` actually dispatches it, not
    // a premature one here using whatever "%" happens to appear in the raw text).
    let is_recall_command = matches!(lower_cmd.as_str(), "recall" | "time");

    // /eval does its OWN substitution pass on its argument (finding B / plan step
    // P1.12) - TF's `eval()`/`/eval` help: "<text> is evaluated as a macro body: it
    // goes through substitution". Since Clay (finding C.12) has not yet stopped
    // substituting every top-level command's arguments unconditionally, /eval must be
    // exempted here the same way /def's body is, or its own substitution pass
    // (`cmd_eval`) would just be a no-op second pass over already-substituted text -
    // which would also make `-s0` (no substitution) impossible to honor, since the
    // substitution would already have happened before `cmd_eval` ever saw the text.
    // /not (finding 13) shares /eval's own "-s<level>, then substitute, then execute"
    // shape and its exemption from the generic substitution pass below - see cmd_not's
    // doc comment.
    let is_eval_command = matches!(lower_cmd.as_str(), "eval" | "not");

    // Perform variable and command substitution before parsing (except for /def bodies, inline control flow,
    // or when called with pre-substituted input from control_flow)
    let substituted;
    let args = if skip_substitution {
        // Already substituted by caller (control_flow)
        rest_check
    } else if is_control_flow_command {
        // Don't substitute - control flow executor will handle per-iteration substitution
        rest_check
    } else if is_recall_command {
        // Don't substitute - strftime % specifiers in time formats must not be eaten
        rest_check
    } else if is_eval_command {
        // Don't substitute - cmd_eval does its own pass (see is_eval_command above)
        rest_check
    } else if is_def_like_command {
        // For /def (and /bind, its equivalent - see is_def_like_command above),
        // only substitute variables in options/key, not in the body/command.
        // Find the = separator and only substitute before it
        if let Some(eq_pos) = rest_check.find('=') {
            let before_eq = &rest_check[..eq_pos];
            let after_eq = &rest_check[eq_pos..];
            let substituted_before = super::variables::substitute_commands(engine, before_eq);
            substituted = format!("{}{}", substituted_before, after_eq);
            substituted.trim_start()
        } else {
            // No body (just /def or /def with options but no =), substitute normally
            substituted = super::variables::substitute_commands(engine, rest_check);
            substituted.trim_start()
        }
    } else {
        substituted = super::variables::substitute_commands(engine, rest_check);
        substituted.trim_start()
    };

    match lower_cmd.as_str() {
        // Variable commands
        "set" => cmd_set(engine, args),
        "unset" => cmd_unset(engine, args),
        "let" => cmd_let(engine, args),
        "setenv" => cmd_setenv(engine, args),

        // Output commands
        "echo" => cmd_echo(engine, args),
        "escape" => cmd_escape(engine, args),
        "send" => cmd_send(engine, args),
        "substitute" => cmd_substitute(engine, args),

        // Hilite/trigger shortcuts
        "hilite" => builtins::cmd_hilite(engine, args),
        "nohilite" => builtins::cmd_nohilite(engine, args),
        "partial" => builtins::cmd_partial(engine, args),

        // Variable commands
        "export" => builtins::cmd_export(engine, args),

        // Text-to-speech
        "say" => {
            if args.trim().is_empty() {
                TfCommandResult::Error("/say requires text to speak".to_string())
            } else {
                TfCommandResult::ClayCommand(format!("/say {}", args))
            }
        }

        // Mapped to Clay commands
        // tf's /quit takes -y (it never asks here). Another option is tf's two lines; a
        // word tf doesn't quit for either, and Clay says why (judgment call 2026-12-10:
        // tf says nothing). The same rule as Clay's own parser (`parse_command`).
        "quit" => match builtins::scan_options(args.trim(), "y") {
            Err(opt) => builtins::invalid_option(engine, "QUIT", opt, "-y"),
            Ok((_, at)) if at < args.trim().len() => TfCommandResult::Error("QUIT: options: -y".to_string()),
            Ok(_) => TfCommandResult::ClayCommand("/quit".to_string()),
        },
        "exit" => builtins::cmd_exit(engine, args),
        // /dc [<world>|-ALL] - forward args (plan Job 14b); this used to hardcode
        // "/disconnect" with no arguments at all, silently dropping a named-world
        // or -ALL target typed at the console.
        "dc" | "disconnect" => TfCommandResult::ClayCommand(format!("/disconnect {}", args).trim_end().to_string()),
        "world" => cmd_world(engine, args),
        "connect" => builtins::cmd_connect(engine, args),
        "listworlds" => cmd_listworlds(engine, args),
        "loadworld" => cmd_loadworld(engine, args),
        "listsockets" | "connections" | "l" => cmd_connections(engine, &lower_cmd.to_uppercase(), args),
        // `/ban` takes no arguments: with any, Clay's own parser says its usage line.
        "ban" if !args.trim().is_empty() => TfCommandResult::ClayCommand(format!("/ban {}", args.trim())),
        "ban" => cmd_banlist(engine, args),
        "addworld" => builtins::cmd_addworld(engine, args),
        // stdlib.tf's typed shorthands: `/def -i addtiny = /addworld -T"tiny" %*` etc.
        "addtiny" | "addlp" | "addlpp" | "adddiku" | "addtelnet" => {
            builtins::cmd_addworld(engine, &format!("-T{} {}", &lower_cmd[3..], args))
        }

        // Info commands
        "help" => cmd_help(engine, args),
        "prompt" => cmd_prompt(engine, args),
        "status_add" => super::status::cmd_status_add(engine, args),
        "status_rm" => super::status::cmd_status_rm(engine, args),
        "status_edit" => super::status::cmd_status_edit(engine, args),
        "status_defaults" => super::status::cmd_status_defaults(engine),
        "status_save" => super::status::cmd_status_save(engine, args),
        "status_restore" => super::status::cmd_status_restore(engine, args),
        "clock" => super::status::cmd_clock(engine, args),
        "version" => cmd_version(),

        // Control flow commands
        "if" => cmd_if(engine, args),
        "elseif" => TfCommandResult::Error("/elseif outside of /if block".to_string()),
        "else" => TfCommandResult::Error("/else outside of /if block".to_string()),
        "endif" => TfCommandResult::Error("/endif without matching /if".to_string()),
        "while" => cmd_while(engine, args),
        "for" => cmd_for(engine, args),
        "done" => TfCommandResult::Error("/done without matching /while or /for".to_string()),
        "break" => cmd_break(args),

        // Macro commands
        "def" => cmd_def(engine, args),
        "undef" => cmd_undef(engine, args),
        "undefn" => cmd_undefn(engine, args),
        "undeft" => cmd_undeft(engine, args),
        // stdlib.tf: `/def -i listdef = /list %*` - the same command under another name.
        "list" | "listdef" => cmd_list(engine, args),
        "purge" => cmd_purge(engine, args),

        // Expression commands
        "expr" => cmd_expr(engine, args),
        "eval" => cmd_eval(engine, args),
        "test" => cmd_test(engine, args),

        // Hook and keybinding commands
        "hook" => cmd_hook(engine, args),
        "unhook" => cmd_unhook(engine, args),
        "bind" => cmd_bind(engine, args),
        "unbind" => cmd_unbind(engine, args),

        // Additional builtins
        "beep" => builtins::cmd_beep(engine, args),
        "time" => builtins::cmd_time(engine, args),
        "runtime" => builtins::cmd_runtime(engine, args),
        "lcd" => builtins::cmd_lcd(engine, args),
        "cd" => builtins::cmd_cd(engine, args),
        "pwd" => builtins::cmd_pwd(engine),
        "sh" => builtins::cmd_sh(engine, args),
        "quote" => builtins::cmd_quote(engine, args),
        "recall" => builtins::cmd_recall(engine, args),
        "gag" => builtins::cmd_gag(engine, args),
        "ungag" => builtins::cmd_ungag(engine, args),
        "load" => builtins::cmd_load(engine, args),
        "require" => builtins::cmd_require(engine, args),
        "loaded" => builtins::cmd_loaded(engine, args),
        "save" => builtins::cmd_save(engine, args),
        "log" => builtins::cmd_log(engine, args),
        "repeat" => builtins::cmd_repeat(engine, args),
        "ps" => builtins::cmd_ps(engine, args),
        "kill" => builtins::cmd_kill(engine, args),

        // World switching
        "fg" => cmd_fg(engine, args),

        // Portal/bamf
        "bamf" => builtins::cmd_flag_command(engine, "bamf", args),
        // stdlib.tf's one-line `/def -i <name> = /set <name> %*` commands.
        name if builtins::FLAG_COMMANDS.contains(&name) => builtins::cmd_flag_command(engine, name, args),
        "nologin" | "noquiet" => builtins::cmd_flag_command(engine, &lower_cmd[2..], "off"),
        "kecho" | "mecho" | "qecho" => builtins::cmd_echo_prefix(engine, &lower_cmd[..1], args),

        // Argument manipulation
        "shift" => cmd_shift(engine, args),

        // Variable management
        "listvar" => cmd_listvar(engine, args),

        // Trigger commands
        "trigger" => cmd_trigger(engine, args),

        // Input manipulation
        "input" => cmd_input(engine, args),
        "grab" => cmd_grab(engine, args),

        // Tier 1: Simple commands
        "toggle" => builtins::cmd_toggle(engine, args),
        "return" => builtins::cmd_return(engine, args),
        "result" => builtins::cmd_result(engine, args),
        "not" => cmd_not(engine, args),
        "suspend" => builtins::cmd_suspend(engine),
        "dokey" => builtins::cmd_dokey(engine, args),
        "histsize" => builtins::cmd_histsize(engine, args),
        "localecho" => builtins::cmd_localecho(engine, args),
        "sub" => builtins::cmd_flag_command(engine, "sub", args),
        "replace" => builtins::cmd_replace(engine, args),
        "tr" => builtins::cmd_tr(engine, args),
        "cat" => TfCommandResult::Success(Some("% /cat not supported in Clay. Use bracketed paste instead.".to_string())),
        "paste" => TfCommandResult::Success(Some("% /paste not supported in Clay. Use bracketed paste instead.".to_string())),
        "endpaste" => TfCommandResult::Success(None),

        // Tier 2: Trigger shortcuts
        "trig" => builtins::cmd_trig(engine, args),
        "trigp" => builtins::cmd_trigp(engine, args),
        "trigc" => builtins::cmd_trigc(engine, args),
        "trigpc" => builtins::cmd_trigpc(engine, args),
        "untrig" => builtins::cmd_untrig(engine, args),

        // Tier 3: World management
        "unworld" => builtins::cmd_unworld(args),
        "purgeworld" => cmd_purgeworld(engine, args),
        "saveworld" => cmd_saveworld(engine, args),

        // Tier 4: Spam detection
        "watchdog" => builtins::cmd_watchdog(engine, args),
        "watchname" => builtins::cmd_watchname(engine, args),

        // Tier 5: Stubs
        "telnet" => TfCommandResult::Success(Some("% /telnet: Use /worlds to connect in Clay.".to_string())),
        "finger" => TfCommandResult::Success(Some("% /finger: Command not available in Clay.".to_string())),
        "getfile" | "putfile" => TfCommandResult::Success(Some("% File transfer not available in Clay.".to_string())),
        "liststreams" => TfCommandResult::Success(Some("% /liststreams: Streams not available in Clay.".to_string())),
        "changes" => TfCommandResult::Success(Some("% /changes: Not applicable in Clay. See /version.".to_string())),
        "tick" => TfCommandResult::Success(Some("% /tick: Use /repeat for timed commands in Clay.".to_string())),
        "recordline" => super::builtins::cmd_recordline(engine, args),
        "edit" => cmd_edit(engine, args),

        // Job 15: missing builtins + stdlib one-liners (plan section B, P1.14). Every
        // native-command doc comment lives on its own function in builtins.rs (or,
        // for /not, right here in parser.rs - see cmd_not's own doc comment).
        "ismacro" => builtins::cmd_ismacro(engine, args),
        "isvar" => builtins::cmd_isvar(engine, args),
        "features" => builtins::cmd_features(engine, args),
        // Bare /then or /do (real tf: "unexpected /THEN in outer block") - reachable
        // only when NOT immediately following an /if or /while's own command-form
        // condition (that shape is consumed entirely inside execute_inline_if_block/
        // execute_inline_while_block before dispatch ever sees a bare "/then"/"/do").
        "then" => TfCommandResult::Error("unexpected /THEN in outer block".to_string()),
        "do" => TfCommandResult::Error("unexpected /DO in outer block".to_string()),
        "restrict" => builtins::cmd_restrict(engine, args),
        "core" => builtins::cmd_core(),
        "sys" => builtins::cmd_sys(engine, args),
        "xtitle" => builtins::cmd_xtitle(engine, args),
        "more" => builtins::cmd_more(engine, args),
        "wrap" => builtins::cmd_wrap(engine, args),
        "first" => builtins::cmd_first(args),
        "rest" => builtins::cmd_rest(args),
        "last" => builtins::cmd_last(args),
        "nth" => builtins::cmd_nth(args),
        "ver" => builtins::cmd_ver(),
        "man" => cmd_help(engine, args),
        "nogag" => builtins::cmd_nogag(engine, args),
        "true" => builtins::cmd_true(engine, args),
        "false" => builtins::cmd_false(engine, args),
        ":" => builtins::cmd_null(engine, args),
        "limit" => builtins::cmd_limit(engine, args),
        "unlimit" => builtins::cmd_unlimit(engine, args),
        "relimit" => builtins::cmd_relimit(engine, args),

        // `dokey_<name>` native wrapper commands (plan Job 21/P2.5) - see
        // `is_tf_command_name`'s own matching arm and
        // `builtins::cmd_dokey_named`'s doc comment.
        name if name.strip_prefix("dokey_").is_some_and(builtins::is_dokey_wrapper_name) => {
            builtins::cmd_dokey_named(engine, &name["dokey_".len()..])
        }

        // Check for user-defined macro with this name
        _ => {
            // Look for a macro with this name (case-insensitive)
            if let Some(macro_def) = engine.macros.iter().find(|m| m.name.eq_ignore_ascii_case(&lower_cmd)).cloned() {
                let results = macros::execute_macro_with_raw(engine, &macro_def, args, None);
                aggregate_results_with_engine(engine, results)
            } else {
                TfCommandResult::UnknownCommand(lower_cmd.to_string())
            }
        }
    }
}

/// Emit a list of sub-results in order (see `TfEngine::emit_result`), stopping at the
/// first control result (`/return`, `/result`, `/exit`, an unwinding `/break`), which is
/// returned for the caller to act on. Nothing is folded or dropped here any more: every
/// Clay command, send and line of output reaches the App, in the order it happened.
pub(crate) fn aggregate_results_with_engine(engine: &mut super::TfEngine, results: Vec<TfCommandResult>) -> TfCommandResult {
    for result in results {
        if let Some(control) = engine.emit_result(result) {
            return control;
        }
    }
    TfCommandResult::Success(None)
}



// =============================================================================
// Command Implementations
// =============================================================================

/// Split a `/set`/`/let` argument string into (name, value) the way real TF
/// does (finding 19), rather than blindly `.trim()`-ing whatever comes after
/// an `=` found anywhere in the string:
///
/// - Leading whitespace before the name is skipped (it's just the separator
///   between the command word and its argument).
/// - If '=' immediately follows the name (no space before it), this is the
///   `name=value` form: `value` is everything after the '=' to the end of
///   the string, kept **completely verbatim** - TF's own `/set` help says
///   "there should be no spaces on either side of the '='" for this form,
///   precisely because any spaces that ARE there become part of the value.
/// - Otherwise (whitespace, or nothing, follows the name), this is the
///   `name value` form: the entire run of whitespace after the name (one
///   character or many - tf-lib's own color.tf lines up its `/set` values
///   in columns with runs of tabs) is consumed as the separator, and
///   `value` is everything from the first non-whitespace character to the
///   end of the string, kept verbatim from there - even if it happens to
///   start with a literal '=' (real TF prints a warning in that case -
///   "'=' following space is part of value" - but still keeps the '=' as
///   part of the value; Clay doesn't reproduce the warning, only the
///   storage behavior, since no fixture checks for it).
/// - A bare name with nothing after it, or only trailing whitespace after
///   it, (no '=') yields an empty value.
///
/// Verified directly against real tf 5.0 beta 8: `/set foo= bar ` stores
/// `" bar "`, `/set foo2 = bar2 ` stores `"= bar2 "` (the space-before-'='
/// warning case), `/set foo3 bar3 ` stores `"bar3 "`, and - the case that
/// matters for tab-aligned library files like color.tf -
/// `/set foo4\t\t\tbar4   ` stores `"bar4   "` (all three leading tabs
/// consumed as ONE separator, the three trailing spaces kept).
fn split_set_or_let_value(args: &str) -> Option<(&str, &str)> {
    let start = args.find(|c: char| !c.is_whitespace())?;
    let rest = &args[start..];
    let name_end = rest
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(rest.len());
    let name = &rest[..name_end];
    let after_name = &rest[name_end..];

    if let Some(value) = after_name.strip_prefix('=') {
        Some((name, value))
    } else {
        // after_name is empty, or starts with whitespace (the only other
        // way name_end could have stopped short of rest.len()) - skip the
        // whole run of whitespace, then take everything after it verbatim.
        let value_start = after_name.find(|c: char| !c.is_whitespace()).unwrap_or(after_name.len());
        Some((name, &after_name[value_start..]))
    }
}

/// /set varname=value - Set a global variable
/// Supports both /set var=value and /set var = value
fn cmd_set(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.trim().is_empty() {
        // No args: list all variables
        if engine.global_vars.is_empty() {
            return TfCommandResult::Success(Some("No variables set.".to_string()));
        }
        let mut lines: Vec<String> = engine
            .global_vars
            .iter()
            .map(|(k, v)| format!("{}={}", k, v.to_string_value()))
            .collect();
        lines.sort();
        return TfCommandResult::Success(Some(lines.join("\n")));
    }

    // `/set <name>` alone shows the variable (TF: "% name=value").
    let trimmed = args.trim();
    if !trimmed.contains(|c: char| c == '=' || c.is_whitespace()) {
        return match engine.global_vars.get(trimmed) {
            Some(v) => TfCommandResult::Success(Some(format!("% {}={}", trimmed, v.to_string_value()))),
            None => TfCommandResult::Success(Some(format!("% {} not set globally", trimmed))),
        };
    }

    let (name, value) = split_set_or_let_value(args).unwrap_or((args, ""));

    // Validate variable name
    if !is_valid_var_name(name) {
        return TfCommandResult::Error(format!(
            "Invalid variable name '{}': must start with letter and contain only letters, numbers, underscores",
            name
        ));
    }

    match engine.assign_global(name, TfValue::from(value)) {
        Ok(()) => TfCommandResult::Success(None),
        Err(e) => TfCommandResult::Error(e),
    }
}

/// /unset varname - Remove a global variable
fn cmd_unset(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let name = args.trim();

    if name.is_empty() {
        return TfCommandResult::Error("Usage: /unset varname".to_string());
    }

    if engine.unset_global(name) {
        if name.starts_with("status_") {
            super::status::on_unset(engine, name);
        }
        // A variable Clay applies (%wrapsize, %clock_format, %textdiv...) goes back to
        // Clay's own behaviour once unset - the App has to hear about it, as for a /set.
        if super::special_vars::APPLIED.contains(&name) {
            engine.emit(super::effects::TfEffect::Setting(name.to_string(), super::TfValue::String(String::new())));
        }
        TfCommandResult::Success(None)
    } else {
        TfCommandResult::Error(format!("Variable '{}' not found", name))
    }
}

/// /let varname=value - Set a local variable
/// Supports both /let var=value and /let var = value
fn cmd_let(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.trim().is_empty() {
        return TfCommandResult::Error("Usage: /let varname=value".to_string());
    }

    let (name, value) = split_set_or_let_value(args).unwrap_or((args, ""));

    if !is_valid_var_name(name) {
        return TfCommandResult::Error(format!(
            "Invalid variable name '{}': must start with letter and contain only letters, numbers, underscores",
            name
        ));
    }

    let value = TfValue::from(value);

    // TF warns when a new local hides a global of the same name (the SHADOW hook, which
    // runs after the warning and can gag it).
    let in_macro = !engine.local_vars_stack.is_empty();
    let already_local = engine.local_vars_stack.last().is_some_and(|scope| scope.contains_key(name));
    if in_macro && !already_local && engine.global_vars.contains_key(name) {
        let selected = super::hooks::select_hooks(engine, TfHookEvent::Shadow, name);
        if !selected.first().is_some_and(|m| m.attributes.gag) {
            engine.emit(super::effects::TfEffect::error(format!(
                "Warning:  Local variable \"{}\" overshadows global variable of same name.", name)));
        }
        let _ = super::hooks::run_selected_hooks(engine, selected, name);
    }
    engine.set_local(name, value);
    TfCommandResult::Success(None)
}

/// /setenv varname value - Set an environment variable (exported to shell)
fn cmd_setenv(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let parts: Vec<&str> = args.splitn(2, char::is_whitespace).collect();

    if parts.is_empty() || parts[0].is_empty() {
        return TfCommandResult::Error("Usage: /setenv varname value".to_string());
    }

    let name = parts[0];

    if !is_valid_var_name(name) {
        return TfCommandResult::Error(format!("Invalid variable name '{}'", name));
    }

    let value = if parts.len() > 1 {
        TfValue::from(parts[1])
    } else {
        TfValue::String(String::new())
    };

    engine.set_global(name, value);
    engine.env_vars.insert(name.to_string());

    // Also set in the actual environment - the main Clay's, unrestricted. The process
    // environment is one for every Clay a server runs, and under /restrict file a script
    // may not change what the server's processes see; TF's own copy of the environment
    // (`env_imported`, what %{VAR} reads) is updated either way.
    let value_str = if parts.len() > 1 { parts[1] } else { "" };
    if engine.restrict_level < crate::tf::RestrictLevel::File && crate::instance::is_main() {
        std::env::set_var(name, value_str);
    }
    engine.env_imported.insert(name.to_string(), value_str.to_string());

    TfCommandResult::Success(None)
}

/// /prompt [-a<attrs>] [-p] <text> - TF's: the current world's prompt is now <text>,
/// in <attrs> (`-p`: with its "@{<attr>}" codes applied). %? is 1, or 0 when there is
/// no world. Most useful from a PROMPT hook, which leaves showing the prompt to it.
fn cmd_prompt(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut remaining = args.trim_start();
    let mut attrs = String::new();
    let mut inline = false;
    while let Some(rest) = remaining.strip_prefix('-') {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let token = &rest[..end];
        remaining = rest[end..].trim_start();
        if token.is_empty() || token == "-" {
            break;
        }
        // tf's getopts (`-pa<attrs>` too); a letter it doesn't have is its two lines, named
        // as tf-lib's `prompt` is (it said "PROMPT -z" with no options line).
        match builtins::scan_options(&format!("-{token}"), "a:p") {
            Err(opt) => return builtins::invalid_option(engine, "prompt", opt, "-a<string> -p"),
            Ok((opts, _)) => {
                for (opt, value) in opts {
                    if opt == 'a' {
                        attrs = value;
                    } else {
                        inline = true;
                    }
                }
            }
        }
    }
    let vars = AttrVars::of(engine);
    let text = if inline { decode_inline_attrs(remaining, &vars, false).unwrap_or_default() } else { remaining.to_string() };
    let text = match attr_list_sgr(&attrs, &vars) {
        Ok(prefix) if !prefix.is_empty() => format!("{}{}\x1b[0m", prefix, text),
        _ => text,
    };
    set_prompt(engine, text);
    TfCommandResult::Success(None)
}

/// Make `text` the current world's prompt (`/prompt`, `prompt()`); %? says whether
/// there was a world to do it for.
pub(crate) fn set_prompt(engine: &mut TfEngine, text: String) -> bool {
    match engine.context_world_name() {
        Some(world) => {
            engine.emit(super::effects::TfEffect::SetPrompt { text, world });
            engine.set_global("?", TfValue::Integer(1));
            true
        }
        None => {
            engine.set_global("?", TfValue::Integer(0));
            false
        }
    }
}

/// /echo [-a<attrs>] [-p] [-o|-e|-A|-r] [-w[<world>]] [--] message - Display message.
///
/// Options (`/help echo`'s command form - `-poerA -a<string> -w<string>` per real tf's own
/// getopts error text):
///   -a<attrs>   Echo with the given (comma-separated) display attributes, same convention
///               as `/def -a`/`decode_attr()` - wraps the whole message in ANSI codes.
///   -p          Interpret "@{attr}" sequences inline (`process_attr_codes` below already
///               runs unconditionally regardless of -p, so this is accepted for TF
///               compatibility rather than gating anything new - seen since before this
///               function had any option parsing at all).
///   -o          Echo to the normal (tfout) stream - the default; accepted, no distinct
///               effect (Clay has no separate stream concept for /echo's destination).
///   -e          Echo to the tferr stream. Same acceptance as -o: still ordinary displayed
///               text (real tf's own automatic "E" attribute default for this destination
///               is not applied - Clay has no error-stream rendering path that both looks
///               different AND still counts as ordinary, non-failing output).
///   -A          Echo to the alert stream. Same acceptance as -o/-e.
///   -r          Raw: text is NOT run through `process_attr_codes` at all, so "@{...}"
///               sequences appear completely literally (overrides -p and the always-on
///               default, since Clay's /echo interprets "@{...}" unconditionally otherwise).
///   -w[<world>] Echo into `<world>`'s output instead of wherever this /echo's own result
///               would otherwise land (queued via `engine.pending_outputs`, the same sink
///               the `echo()` expression function's own "dest" argument uses - see
///               `commands::process_pending_tf_outputs`). Bare -w (blank world) means the
///               *current* world, which needs no redirection - handled as a plain,
///               synchronous `Success(Some(_))` exactly like no -w at all.
///   --          End of options: TF's own convention for letting <message> begin with '-'
///               without it being mistaken for a flag (`/help echo`: "'-' by itself can be
///               used to mark the end of command options"; matched here as a bare, empty
///               token after the leading '-', which also covers "--" itself).
///
/// Multiple single-letter flags may be bundled in one token (e.g. "-pr"), matching the
/// bundled-option convention already used by `/def`/`/recall` elsewhere in this file - `-a`
/// and `-w` each consume the remainder of their own token as their (possibly empty) value.
fn cmd_echo(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut remaining = args.trim_start();
    let mut world: Option<String> = None;
    let mut attrs = String::new();
    let mut raw = false;

    while remaining.starts_with('-') {
        let token_end = remaining.find(char::is_whitespace).unwrap_or(remaining.len());
        let token = &remaining[1..token_end];
        let after_token = remaining[token_end..].trim_start();

        if token.is_empty() || token == "-" {
            // A bare "-" or "--" - end of options.
            remaining = after_token;
            break;
        }

        let chars: Vec<char> = token.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                'a' => {
                    attrs = chars[i + 1..].iter().collect();
                    i = chars.len();
                }
                'w' => {
                    world = Some(chars[i + 1..].iter().collect());
                    i = chars.len();
                }
                'p' | 'o' | 'e' | 'A' => i += 1,
                'r' => {
                    raw = true;
                    i += 1;
                }
                // tf's error (user request 2026-12-10; the letter used to be skipped).
                other => return builtins::invalid_option(engine, "echo", other, "-a<string> -poerA -w<string>"),
            }
        }
        remaining = after_token;
    }

    // @{attr} sequences: @{B} = bold, @{U} = underline, @{n} = normal/reset,
    // @{Crgb}/@{BCrgb} = foreground/background color - skipped entirely by -r.
    let vars = AttrVars::of(engine);
    let message = if raw {
        remaining.to_string()
    } else {
        // TF prints an unknown attribute's error instead of the text.
        match decode_inline_attrs(remaining, &vars, true) {
            Ok(text) => text,
            Err(e) => return TfCommandResult::Error(format!("echo: {}", e)),
        }
    };
    // TF's attribute grammar ("Bu", "Cred", "h") through the one attribute module, so a
    // run of letters works as in TF (it used to be read as one unknown name and drawn
    // plain); Clay's older comma-separated names ("red,bold") are still understood. The
    // attributes are drawn in here, so a $() keeps them, as TF's does.
    let plain = message.clone();
    let (message, drawn) = if attrs.is_empty() {
        (message, false)
    } else if let Ok(mut parsed) = super::TfAttributes::parse(&attrs) {
        parsed.expand(&vars.hilite, &vars.error, &vars.warning);
        if parsed.to_sgr().is_empty() {
            (message, false)
        } else {
            (super::attrs::apply_to_line(&message, &parsed, &[]), true)
        }
    } else {
        match attr_list_sgr(&attrs, &vars) {
            Ok(prefix) if prefix.is_empty() => (message, false),
            // Clay's older names: drawn, but not attributes TF could take off again.
            Ok(prefix) => (format!("{}{}\x1b[0m", prefix, message), false),
            Err(e) => return TfCommandResult::Error(format!("echo: {}", e)),
        }
    };

    // Bare -w: the current world, same as omitting -w entirely. A line with attributes of
    // its own travels with them - TF's g, G, L and A, which say nothing about how it
    // looks, and the display ones it was drawn in (for /recall -a).
    let world = world.filter(|w| !w.is_empty());
    let has_flags = super::TfAttributes::parse(&attrs)
        .is_ok_and(|a| a.gag || a.norecord || a.nolog || a.noactivity);
    if world.is_some() || drawn || has_flags {
        let (attrs, plain) = if drawn || has_flags { (attrs, drawn.then_some(plain)) } else { (String::new(), None) };
        engine.emit(super::effects::TfEffect::Output { text: message, attrs, world, plain });
        return TfCommandResult::Success(None);
    }

    TfCommandResult::Success(Some(message))
}

/// /escape metacharacters string - Escape metacharacters and backslashes in string
/// Echoes string with any metacharacters or '\' preceded by '\'.
fn cmd_escape(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /escape metacharacters string".to_string());
    }
    // First word is the set of metacharacters, rest is the string
    let (metacharacters, string) = if let Some(space_pos) = args.find(char::is_whitespace) {
        let meta = &args[..space_pos];
        let rest = args[space_pos..].trim_start();
        (meta, rest)
    } else {
        // Only metacharacters provided, no string — result is empty
        engine.set_global("?", TfValue::String(String::new()));
        return TfCommandResult::Success(Some(String::new()));
    };

    let result = tf_escape(metacharacters, string);
    // Command form both echoes AND returns the result (Job 15, verified directly
    // against real tf) - same dual nature as /replace and /pwd.
    engine.set_global("?", TfValue::String(result.clone()));
    TfCommandResult::Success(Some(result))
}

/// Core escape logic shared by /escape command and escape() function.
/// Precedes any character in `string` that is in `metacharacters` or is '\' with a '\'.
pub fn tf_escape(metacharacters: &str, string: &str) -> String {
    let mut result = String::with_capacity(string.len() * 2);
    for c in string.chars() {
        if c == '\\' || metacharacters.contains(c) {
            result.push('\\');
        }
        result.push(c);
    }
    result
}

/// /substitute [-a<attrs>] [-p] [--] text - Replace trigger line with substituted text
/// Options (`/help substitute`):
///   -a<attrs> - Attributes given to <text> (comma-optional letters, /help attributes)
///   -p        - Interpret "@{attr}" strings inline, as in /echo (see cmd_echo's doc
///               comment - process_attr_codes below already runs unconditionally
///               regardless of -p, so this is accepted for TF compatibility rather than
///               gating anything new)
///   --        - End of options marker
fn cmd_substitute(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    // Parse options: -a<attrs>, -p, --
    let mut remaining = args.trim();
    let mut attrs = String::new();

    while !remaining.is_empty() {
        if remaining.starts_with("--") {
            remaining = remaining[2..].trim_start();
            break;
        } else if remaining.starts_with("-a") {
            // -a<attrs>
            remaining = &remaining[2..];
            if let Some(space_pos) = remaining.find(' ') {
                attrs = remaining[..space_pos].to_string();
                remaining = remaining[space_pos..].trim_start();
            } else {
                attrs = remaining.to_string();
                remaining = "";
            }
        } else if remaining == "-p" || remaining.starts_with("-p ") || remaining.starts_with("-p\t") {
            remaining = remaining[2..].trim_start();
        } else if remaining.starts_with('-') && remaining.len() > 1 {
            // Bundled letters (`-pa<attrs>`) as tf's getopts reads them; one it doesn't
            // have is tf's error (user request 2026-12-10; it used to be skipped).
            let token = remaining.split_whitespace().next().unwrap_or("");
            match builtins::scan_options(token, "a:p") {
                Err(opt) => return builtins::invalid_option(engine, "substitute", opt, "-a<string> -p"),
                Ok((opts, _)) => {
                    for (opt, value) in opts {
                        if opt == 'a' {
                            attrs = value;
                        }
                    }
                }
            }
            remaining = remaining[token.len()..].trim_start();
        } else {
            break;
        }
    }

    // Process TF attribute codes in the text
    let text = decode_inline_attrs(remaining, &AttrVars::of(engine), false).unwrap_or_default();

    // Queue the substitution for main app to process
    engine.pending_substitution = Some(super::TfSubstitution {
        text,
        attrs,
    });

    TfCommandResult::Success(None)
}

/// What TF's "h", "E" and "W" attributes stand for: %hiliteattr, %error_attr and
/// %warning_attr.
pub(crate) struct AttrVars {
    hilite: String,
    error: String,
    warning: String,
}

impl AttrVars {
    pub(crate) fn of(engine: &TfEngine) -> Self {
        let var = |name: &str| engine.get_var(name).map(|v| v.to_string_value()).unwrap_or_default();
        AttrVars { hilite: var("hiliteattr"), error: var("error_attr"), warning: var("warning_attr") }
    }

    /// TF's defaults, for a caller with no engine at hand.
    #[cfg(test)]
    pub(crate) fn tf_defaults() -> Self {
        AttrVars { hilite: "B".to_string(), error: String::new(), warning: String::new() }
    }
}

/// The SGR that shows a TF attribute list (`-a<attrs>`) as TF reads one - a run of letters
/// ("Bu"), "C<color>", "h", comma lists - or, failing that, as Clay's older names ("red",
/// "bold,underline", "BC123"). Err: TF's message for a list neither understands.
pub(crate) fn attr_list_sgr(attrs: &str, vars: &AttrVars) -> Result<String, String> {
    match super::TfAttributes::parse(attrs) {
        Ok(mut parsed) => {
            parsed.expand(&vars.hilite, &vars.error, &vars.warning);
            Ok(parsed.to_sgr())
        }
        Err(e) => match attrs_to_ansi_prefix(attrs) {
            legacy if legacy.is_empty() => Err(e),
            legacy => Ok(legacy),
        },
    }
}

/// Decode TF's inline "@{<attrs>}" codes (`/echo -p`, `decode_attr()`) into SGR, as TF reads
/// them (checked against tf 5.0b8): each code adds to the attributes in force ("@{B}x@{u}y"
/// draws y bold and underlined), "@{n}" turns them all off, "@{x}" and "@{}" change
/// nothing, and "@@" is "@". Attributes still in force at the end are turned off there.
/// Err (only when `strict`): TF's message for an attribute it doesn't know, which TF prints
/// instead of the text; otherwise such a code is dropped, as Clay always did.
pub(crate) fn decode_inline_attrs(text: &str, vars: &AttrVars, strict: bool) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    // Attributes are in force, and text has been drawn in them since.
    let mut active = false;
    let mut drawn = false;
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        if at > 0 {
            out.push_str(&rest[..at]);
            drawn |= active;
        }
        let after = &rest[at + 1..];
        if let Some(r) = after.strip_prefix('@') {
            out.push('@');
            drawn |= active;
            rest = r;
            continue;
        }
        if let Some(close) = after.strip_prefix('{').and_then(|b| b.find('}')) {
            let spec = after[1..1 + close].trim();
            rest = &after[close + 2..];
            match spec {
                "" | "x" => {}
                "n" | "N" => {
                    out.push_str("\x1b[0m");
                    active = false;
                    drawn = false;
                }
                spec => match attr_list_sgr(spec, vars) {
                    Ok(sgr) if sgr.is_empty() => {}
                    Ok(sgr) => {
                        out.push_str(&sgr);
                        active = true;
                    }
                    Err(e) if strict => return Err(e),
                    Err(_) => {}
                },
            }
            continue;
        }
        out.push('@');
        drawn |= active;
        rest = after;
    }
    if !rest.is_empty() {
        out.push_str(rest);
        drawn |= active;
    }
    if active && drawn {
        out.push_str("\x1b[0m");
    }
    Ok(out)
}

/// `decode_inline_attrs` for a caller that doesn't report a bad code (it is dropped), with
/// TF's own %hiliteattr.
#[cfg(test)]
pub(crate) fn process_attr_codes(text: &str) -> String {
    decode_inline_attrs(text, &AttrVars::tf_defaults(), false).unwrap_or_else(|_| text.to_string())
}

/// Build an ANSI prefix for a comma-separated TF attribute list - the convention shared by
/// `/echo -a<attrs>`, `/substitute -a<attrs>`, and `decode_attr()`'s second argument (`/help
/// attributes`: "Use commas to separate attributes within an attribute list"). Empty parts
/// are skipped so a trailing/leading/doubled comma is harmless. Returns an empty string for
/// an empty or entirely-blank list - callers should skip the trailing reset in that case.
pub(crate) fn attrs_to_ansi_prefix(attrs: &str) -> String {
    let mut prefix = String::new();
    for part in attrs.split(',') {
        let part = part.trim();
        if !part.is_empty() {
            prefix.push_str(&attr_to_ansi(part));
        }
    }
    prefix
}

/// Convert TF attribute code to ANSI escape sequence
pub(crate) fn attr_to_ansi(attr: &str) -> String {
    // Real TF's "C<name>" (foreground) / "Cbg<name>" (background) color
    // attribute (see `/help attributes`, `/help colors`) - checked first so
    // it takes priority over Clay's own older, non-TF bare-name convention
    // below (kept for backward compatibility, though real TF always
    // requires the leading "C"). <name> is one of the 8 basic colors, one
    // of the 8 "bright"/aixterm colors, "rgb<R><G><B>" (6x6x6 color cube,
    // each digit 0-5), or "gray<N>" (0-23 grayscale ramp) - matching what
    // color.tf itself defines as %{start_color_<name>}/%{start_color_bg<name>}.
    if let Some(ansi) = tf_color_attr_to_ansi(attr) {
        return ansi;
    }

    match attr.to_uppercase().as_str() {
        // Basic attributes
        "N" | "NORMAL" => "\x1b[0m".to_string(),
        "B" | "BOLD" => "\x1b[1m".to_string(),
        "D" | "DIM" => "\x1b[2m".to_string(),
        "U" | "UNDERLINE" => "\x1b[4m".to_string(),
        "BLINK" | "FLASH" => "\x1b[5m".to_string(),
        "R" | "REVERSE" => "\x1b[7m".to_string(),

        // Standard colors (foreground) - Clay's own bare-name convention,
        // predating the TF-accurate "C<name>" form above; kept so existing
        // callers of Clay's /echo -p aren't broken.
        "BLACK" => "\x1b[30m".to_string(),
        "RED" => "\x1b[31m".to_string(),
        "GREEN" => "\x1b[32m".to_string(),
        "YELLOW" => "\x1b[33m".to_string(),
        "BLUE" => "\x1b[34m".to_string(),
        "MAGENTA" => "\x1b[35m".to_string(),
        "CYAN" => "\x1b[36m".to_string(),
        "WHITE" => "\x1b[37m".to_string(),

        // Standard colors (background)
        "BGBLACK" => "\x1b[40m".to_string(),
        "BGRED" => "\x1b[41m".to_string(),
        "BGGREEN" => "\x1b[42m".to_string(),
        "BGYELLOW" => "\x1b[43m".to_string(),
        "BGBLUE" => "\x1b[44m".to_string(),
        "BGMAGENTA" => "\x1b[45m".to_string(),
        "BGCYAN" => "\x1b[46m".to_string(),
        "BGWHITE" => "\x1b[47m".to_string(),

        // 216-color cube: Crgb where r,g,b are 0-5 (Clay's older 4-char
        // shorthand, distinct from TF's own "Crgb###" form handled above)
        _ if attr.len() == 4 && attr.starts_with('C') => {
            if let (Some(r), Some(g), Some(b)) = (
                attr.chars().nth(1).and_then(|c| c.to_digit(10)),
                attr.chars().nth(2).and_then(|c| c.to_digit(10)),
                attr.chars().nth(3).and_then(|c| c.to_digit(10)),
            ) {
                if r <= 5 && g <= 5 && b <= 5 {
                    // Convert to 256-color code: 16 + 36*r + 6*g + b
                    let code = 16 + 36 * r + 6 * g + b;
                    return format!("\x1b[38;5;{}m", code);
                }
            }
            String::new()
        }

        // Background 216-color: BCrgb
        _ if attr.len() == 5 && attr.starts_with("BC") => {
            if let (Some(r), Some(g), Some(b)) = (
                attr.chars().nth(2).and_then(|c| c.to_digit(10)),
                attr.chars().nth(3).and_then(|c| c.to_digit(10)),
                attr.chars().nth(4).and_then(|c| c.to_digit(10)),
            ) {
                if r <= 5 && g <= 5 && b <= 5 {
                    let code = 16 + 36 * r + 6 * g + b;
                    return format!("\x1b[48;5;{}m", code);
                }
            }
            String::new()
        }

        // Unknown attribute - return empty
        _ => String::new(),
    }
}

/// Real TF's "C<name>" / "Cbg<name>" color attribute (see `attr_to_ansi`'s
/// doc comment). Returns `None` (not an empty string) for anything that
/// isn't recognized as this form at all, so `attr_to_ansi` can fall back to
/// its own older conventions instead of treating e.g. a bare "Cred" typo as
/// "recognized but produces nothing".
fn tf_color_attr_to_ansi(attr: &str) -> Option<String> {
    let rest = attr.strip_prefix('C').or_else(|| attr.strip_prefix('c'))?;
    if rest.is_empty() {
        return None;
    }
    let rest_lower = rest.to_lowercase();
    let (is_bg, lower) = match rest_lower.strip_prefix("bg") {
        Some(after_bg) => (true, after_bg.to_string()),
        None => (false, rest_lower),
    };
    if lower.is_empty() {
        return None;
    }

    // 6x6x6 color cube: "rgb<R><G><B>", each digit 0-5.
    if let Some(digits) = lower.strip_prefix("rgb") {
        let d: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
        if d.len() == 3 && d.len() == digits.chars().count() && d.iter().all(|&n| n <= 5) {
            let code = 16 + 36 * d[0] + 6 * d[1] + d[2];
            return Some(format!("\x1b[{};5;{}m", if is_bg { 48 } else { 38 }, code));
        }
    }

    // Grayscale ramp: "gray<N>", 0-23 - but NOT bare "gray" with no digits,
    // which is instead the bright-color name handled below.
    if let Some(digits) = lower.strip_prefix("gray") {
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(n) = digits.parse::<u32>() {
                if n <= 23 {
                    let code = 232 + n;
                    return Some(format!("\x1b[{};5;{}m", if is_bg { 48 } else { 38 }, code));
                }
            }
        }
    }

    // 8 basic colors.
    let basic = match lower.as_str() {
        "black" => Some(0), "red" => Some(1), "green" => Some(2), "yellow" => Some(3),
        "blue" => Some(4), "magenta" => Some(5), "cyan" => Some(6), "white" => Some(7),
        _ => None,
    };
    if let Some(n) = basic {
        let base = if is_bg { 40 } else { 30 };
        return Some(format!("\x1b[{}m", base + n));
    }

    // 8 "bright"/aixterm colors (color.tf's own gray/brightred/.../brightwhite).
    let bright = match lower.as_str() {
        "gray" => Some(0), "brightred" => Some(1), "brightgreen" => Some(2), "brightyellow" => Some(3),
        "brightblue" => Some(4), "brightmagenta" => Some(5), "brightcyan" => Some(6), "brightwhite" => Some(7),
        _ => None,
    };
    if let Some(n) = bright {
        let base = if is_bg { 100 } else { 90 };
        return Some(format!("\x1b[{}m", base + n));
    }

    None
}

/// Strip TF's `@{...}` inline-attribute markup (in case it was never
/// decoded) and the ANSI SGR escape sequences `decode_attr()`/`/echo -p`
/// convert it into (in case it was) - the two forms an "attributed string"
/// can take in Clay's pragmatic text+embedded-codes representation (see
/// `expressions::eval_function`'s `decode_attr` doc comment). Used by the
/// `strip_attr()` function and by `strlen()`, which - like real TF, whose
/// attributes live in a channel entirely separate from the text - must
/// never count an attribute byte as a character.
pub(crate) fn strip_all_attributes(text: &str) -> String {
    let no_markup = strip_raw_attr_markup(text);
    strip_ansi_sgr(&no_markup)
}

/// Remove raw, undecoded "@{...}" sequences (does not interpret them).
fn strip_raw_attr_markup(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut result = String::with_capacity(text.len());
    let mut i = 0;
    while i < len {
        if chars[i] == '@' && i + 1 < len && chars[i + 1] == '{' {
            if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                i = i + 3 + end;
                continue;
            }
        }
        result.push(chars[i]);
        i += 1;
    }
    result
}

/// Remove ANSI SGR escape sequences ("\x1b[...m") - the only kind
/// `attr_to_ansi` ever generates.
fn strip_ansi_sgr(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut result = String::with_capacity(text.len());
    let mut i = 0;
    while i < len {
        if chars[i] == '\x1b' && i + 1 < len && chars[i + 1] == '[' {
            if let Some(end) = chars[i + 2..].iter().position(|&c| c == 'm') {
                i = i + 3 + end;
                continue;
            }
        }
        result.push(chars[i]);
        i += 1;
    }
    result
}

/// Inverse of `attr_to_ansi`'s TF-color-name handling (`tf_color_attr_to_ansi`)
/// plus the basic bold/underline/reverse/reset codes: turns one SGR escape's
/// numeric parameter list back into a `@{...}` attribute name. Returns
/// `None` for a code with no reasonable `@{...}` equivalent - `encode_attr`
/// leaves those bytes as-is rather than inventing a name for them.
fn ansi_params_to_attr_code(params: &str) -> Option<String> {
    match params {
        "0" => return Some("n".to_string()),
        "1" => return Some("B".to_string()),
        "4" => return Some("U".to_string()),
        "7" => return Some("R".to_string()),
        _ => {}
    }
    if let Some(rest) = params.strip_prefix("38;5;") {
        return rest.parse::<u32>().ok()
            .and_then(cube_or_gray_code_to_name)
            .map(|n| format!("C{}", n));
    }
    if let Some(rest) = params.strip_prefix("48;5;") {
        return rest.parse::<u32>().ok()
            .and_then(cube_or_gray_code_to_name)
            .map(|n| format!("Cbg{}", n));
    }
    let n: u32 = params.parse().ok()?;
    const BASIC: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
    const BRIGHT: [&str; 8] = ["gray", "brightred", "brightgreen", "brightyellow", "brightblue", "brightmagenta", "brightcyan", "brightwhite"];
    if (30..=37).contains(&n) {
        return Some(format!("C{}", BASIC[(n - 30) as usize]));
    }
    if (40..=47).contains(&n) {
        return Some(format!("Cbg{}", BASIC[(n - 40) as usize]));
    }
    if (90..=97).contains(&n) {
        return Some(format!("C{}", BRIGHT[(n - 90) as usize]));
    }
    if (100..=107).contains(&n) {
        return Some(format!("Cbg{}", BRIGHT[(n - 100) as usize]));
    }
    None
}

/// Inverse of the 6x6x6-cube/grayscale-ramp encoding in `tf_color_attr_to_ansi`.
fn cube_or_gray_code_to_name(code: u32) -> Option<String> {
    if (16..=231).contains(&code) {
        let c = code - 16;
        let (r, g, b) = (c / 36, (c % 36) / 6, c % 6);
        Some(format!("rgb{}{}{}", r, g, b))
    } else if (232..=255).contains(&code) {
        Some(format!("gray{}", code - 232))
    } else {
        None
    }
}

/// encode_attr() - inverse of `decode_attr()`/`process_attr_codes`: turns
/// embedded ANSI SGR escapes back into "@{...}" markup text. Round-trips
/// exactly for anything `attr_to_ansi` can produce (verified directly:
/// `encode_attr(decode_attr("@{Cbgrgb500}"))` == "@{Cbgrgb500}"), which is
/// the standard tf-lib idiom this needs to support (cylon.tf's own color
/// variables). An escape with no `@{...}` equivalent is left as-is.
pub(crate) fn encode_attr(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut result = String::with_capacity(text.len());
    let mut i = 0;
    while i < len {
        if chars[i] == '\x1b' && i + 1 < len && chars[i + 1] == '[' {
            if let Some(end) = chars[i + 2..].iter().position(|&c| c == 'm') {
                let params: String = chars[i + 2..i + 2 + end].iter().collect();
                match ansi_params_to_attr_code(&params) {
                    Some(name) => {
                        result.push_str("@{");
                        result.push_str(&name);
                        result.push('}');
                    }
                    None => {
                        // No @{...} equivalent - keep the raw escape.
                        result.push_str("\x1b[");
                        result.push_str(&params);
                        result.push('m');
                    }
                }
                i = i + 3 + end;
                continue;
            }
        }
        result.push(chars[i]);
        i += 1;
    }
    result
}

/// /send [-W] [-T<type>] [-w[<world>]] [-n] [-h] text - send text to a world (or several).
///
/// TF options (`/help send`): `-W` sends to every connected world; `-T<type>` sends to
/// every connected world whose type glob-matches `<type>`; `-w<world>` sends to a named
/// world (attached, no space - `-w` bare means the current world); `-n` sends without an
/// end-of-line marker; `-h` fires the SEND hook first (by default `/send` does NOT run
/// hooks, per TF's own documented default - matches ordinary typed text, which always
/// does). Only `-w<world>` used to be parsed here (and with a Clay-specific, incompatible
/// "-w world" *space-separated* syntax, unlike every other TF `-w<world>` convention).
///
/// Any leading flag is bounced wholesale to Clay's own `/send` (`Command::Send`, built by
/// `parse_send_command` and executed by `execute_send_command` in commands.rs) - the world
/// list, world-type fan-out and SEND-hook firing all need `&mut App`, which this
/// engine-only function does not have, and `parse_send_command` already speaks this exact
/// attached-flag token grammar, so it is not reimplemented a second time here. A plain,
/// flag-free send (the overwhelming common case) skips that round trip.
fn cmd_send(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let trimmed = args.trim_start();

    if trimmed.is_empty() {
        return TfCommandResult::Error("Usage: /send [-W] [-T<type>] [-w[<world>]] [-n] [-h] text".to_string());
    }

    // tf's getopts reads the options (bundled letters, `--` ends them): one tf doesn't
    // have is its two lines, never text for the MUD (`/send -z hi` used to send "-z hi").
    let (opts, at) = match builtins::scan_options(trimmed, builtins::SEND_OPTIONS) {
        Ok(found) => found,
        Err(opt) => return builtins::invalid_option(engine, "send", opt, builtins::SEND_USAGE),
    };
    let is_flag = !opts.is_empty();
    let trimmed = if is_flag { trimmed } else { &trimmed[at..] };
    if !is_flag {
        // A telnet command written into the line (char(255) and its byte) goes out as that
        // command (telnet::script_send_bytes); a line with no U+00FF is sent the same
        // either way, so it keeps the plain SendToMud shape.
        if trimmed.contains('\u{FF}') {
            return TfCommandResult::Effects(vec![super::effects::TfEffect::Send {
                text: trimmed.to_string(), world: None, no_eol: false, telnet: true,
            }]);
        }
        return TfCommandResult::SendToMud(trimmed.to_string());
    }

    TfCommandResult::ClayCommand(format!("/send {}", trimmed))
}

/// /world [name] - Switch to or connect to a world. Its options are checked here as tf's
/// getopts reads them (Clay's `parse_world_command` reads them the same way), so a script's
/// bad option is tf's two lines where it was typed; Clay's `-e` is Clay's.
fn cmd_world(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let name = args.trim();
    let clay_edit = name.split_whitespace().next() == Some("-e");
    if !clay_edit {
        if let Err(opt) = builtins::scan_options(name, builtins::WORLD_OPTIONS) {
            return builtins::invalid_option(engine, "world", opt, builtins::WORLD_USAGE);
        }
    }

    if name.is_empty() {
        // No argument: list worlds (same as /worlds)
        TfCommandResult::ClayCommand("/worlds".to_string())
    } else {
        // Connect/switch to named world
        TfCommandResult::ClayCommand(format!("/worlds {}", name))
    }
}

/// /addworld - Define a new world or redefine an existing world
///
/// Command usage:
///   /addworld [-xe] [-Ttype] name [char pass] host port
///   /addworld [-Ttype] name
///
/// Options:
///   -x  Use SSL/TLS for connections
///   -e  Echo sent text back (ignored in Clay)
///   -Ttype  World type (ignored in Clay, defaults to MUD)
///
/// Examples:
///   /addworld MyMUD mud.example.com 4000
///   /addworld -x SecureMUD secure.example.com 4443
///   /addworld MyMUD player password mud.example.com 4000
/// /shift [n] - Shift positional parameters left by `n` (default 1): `%(n+1)
/// ... %#` are renamed to `%1 ... %(#-n)` (`/help shift`). `n` is clamped to
/// `argc` (verified directly against real tf: `/shift 5` with only 3
/// positional params leaves zero, it does not error) - "useful only during
/// macro expansion" per that same help text, so a bare `/shift` outside one
/// (`argc == 0`) is a silent no-op, same as before this job.
fn cmd_shift(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let argc = engine.get_var("#")
        .and_then(|v| v.to_int())
        .unwrap_or(0) as usize;

    if argc == 0 {
        return TfCommandResult::Success(None);
    }

    let requested = args.trim().parse::<i64>().unwrap_or(1).max(0) as usize;
    let n = requested.min(argc);
    if n == 0 {
        return TfCommandResult::Success(None);
    }

    // Shift: (n+1)->1, (n+2)->2, etc.
    for i in 1..=(argc - n) {
        let next_val = engine.get_var(&(i + n).to_string()).cloned()
            .unwrap_or(super::TfValue::String(String::new()));
        engine.set_local(&i.to_string(), next_val);
    }

    // Clear the vacated trailing slots
    for i in (argc - n + 1)..=argc {
        engine.set_local(&i.to_string(), super::TfValue::String(String::new()));
    }

    // Decrement count
    engine.set_local("#", super::TfValue::Integer((argc - n) as i64));

    // %* loses the shifted words, keeping the rest exactly as written (TF)
    let raw = engine.get_var("*").map(|v| v.to_string_value()).unwrap_or_default();
    let rest = super::variables::skip_words(&raw, n).to_string();
    engine.set_local("*", super::TfValue::String(rest));

    TfCommandResult::Success(None)
}

/// /break [n] - Unconditionally terminate the nearest enclosing `/while` or
/// `/for` loop; with `<n>`, break out of `n` enclosing loops (`/help
/// break`). "If used outside a /while loop, the macro evaluation is
/// terminated" - both halves are implemented via one `TfCommandResult::Error`
/// marker (`control_flow::break_marker`/`parse_break_marker`): each of
/// control_flow.rs's 4 loop-body executors intercepts it, absorbing one
/// level and re-emitting it decremented if `n` isn't exhausted yet, while
/// `macros::execute_macro_with_context` intercepts an UNabsorbed one (no
/// enclosing loop at all) and stops the macro body outright. `n` floors at 1
/// (`/break 0`/`/break -5` both behave like a bare `/break` - verified
/// directly against real tf, same floor `/exit`'s own count uses).
fn cmd_break(args: &str) -> TfCommandResult {
    let n = args.trim().parse::<i64>().unwrap_or(1).max(1) as u32;
    TfCommandResult::Error(control_flow::break_marker(n))
}

/// One world as `/listworlds`, `/saveworld` and `/purgeworld` see it.
struct WorldRow {
    name: String,
    tf_type: String,
    host: String,
    port: String,
    character: String,
    password: String,
    file: String,
    flags: String,
    temporary: bool,
}

impl WorldRow {
    /// TF's `/listworlds -c` line: `/test addworld("name", "type", ...)`, trailing empty
    /// arguments left off (name and type always shown).
    fn command_line(&self) -> String {
        let fields = [&self.name, &self.tf_type, &self.host, &self.port, &self.character, &self.password, &self.file, &self.flags];
        let used = fields.iter().rposition(|f| !f.is_empty()).map_or(2, |i| (i + 1).max(2));
        let quoted: Vec<String> = fields[..used].iter()
            .map(|f| format!("\"{}\"", f.replace('\\', "\\\\").replace('"', "\\\"")))
            .collect();
        format!("/test addworld({})", quoted.join(", "))
    }
}

/// The worlds, in the order they were defined, then the DEFAULT world if it has anything.
fn world_rows(engine: &TfEngine) -> Vec<WorldRow> {
    let mut rows: Vec<WorldRow> = engine.world_info_cache.iter().filter(|w| !w.is_activity).map(|w| WorldRow {
        name: w.name.clone(),
        tf_type: w.tf_type.clone(),
        host: w.host.clone(),
        port: w.port.clone(),
        character: w.user.clone(),
        password: w.password.clone(),
        file: engine.world_files.get(&w.name.to_lowercase()).cloned().unwrap_or_default(),
        flags: if w.use_ssl { "x".to_string() } else { String::new() },
        temporary: w.is_temporary,
    }).collect();
    let (c, p, f) = (&engine.default_world_character, &engine.default_world_password, &engine.default_world_file);
    if c.is_some() || p.is_some() || f.is_some() {
        rows.push(WorldRow {
            name: "DEFAULT".to_string(),
            tf_type: String::new(),
            host: String::new(),
            port: String::new(),
            character: c.clone().unwrap_or_default(),
            password: p.clone().unwrap_or_default(),
            file: f.clone().unwrap_or_default(),
            flags: String::new(),
            temporary: false,
        });
    }
    rows
}

/// What `/listworlds`/`/purgeworld` select: their options, and the worlds matching them.
struct WorldSelection {
    short: bool,
    command: bool,
    rows: Vec<WorldRow>,
}

/// `[-cus] [-m<style>] [-S<field>] [-T<type>] [<name>]` (`/help listworlds`): name and
/// type patterns use `-m` or %matching; temporary worlds only with -u; sorted by name
/// (any case) unless -S says otherwise.
/// Why `select_worlds` refused: an option or matching style tf's `/listworlds` doesn't
/// have (tf's own errors, named LISTWORLDS for `/purgeworld` too, as tf names them), or
/// anything else.
enum WorldSelectError {
    Option(char),
    Style(String),
    Other(String),
}

impl WorldSelectError {
    /// The command's answer: tf's words for a bad option or style, else `<cmd>: <why>`.
    fn answer(self, engine: &mut TfEngine, cmd: &str) -> TfCommandResult {
        match self {
            WorldSelectError::Option(opt) => builtins::invalid_option(engine, "LISTWORLDS", opt, "-T<string> -usc -m<string> -S<string>"),
            WorldSelectError::Style(value) => builtins::invalid_enum_value("LISTWORLDS", 'm', &value, builtins::MATCH_STYLES),
            WorldSelectError::Other(e) => TfCommandResult::Error(format!("{}: {}", cmd, e)),
        }
    }
}

impl From<String> for WorldSelectError {
    fn from(e: String) -> Self {
        WorldSelectError::Other(e)
    }
}

fn select_worlds(engine: &TfEngine, args: &str) -> Result<WorldSelection, WorldSelectError> {
    let mut short = false;
    let mut command = false;
    let mut unnamed = false;
    let mut sort_field = 'n';
    let mut style = macros::default_matching_style(engine);
    let mut type_pattern: Option<String> = None;
    let mut name_pattern: Option<String> = None;
    let mut options_done = false;
    for word in args.split_whitespace() {
        if word == "--" && !options_done && name_pattern.is_none() {
            options_done = true;
            continue;
        }
        let Some(flags) = word.strip_prefix('-').filter(|f| !f.is_empty() && name_pattern.is_none() && !options_done) else {
            name_pattern = Some(word.to_string());
            continue;
        };
        let mut rest = flags;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match c {
                's' => short = true,
                'c' => command = true,
                'u' => unnamed = true,
                'S' => {
                    sort_field = rest.chars().next().unwrap_or('n');
                    rest = "";
                }
                'm' => {
                    style = super::TfMatchMode::parse(rest).ok_or_else(|| WorldSelectError::Style(rest.to_string()))?;
                    rest = "";
                }
                'T' => {
                    type_pattern = Some(rest.to_string());
                    rest = "";
                }
                other => return Err(WorldSelectError::Option(other)),
            }
        }
    }
    let matcher = |pattern: &str| -> Result<regex::Regex, String> {
        let re = macros::compile_pattern(pattern, style)?.ok_or_else(|| "bad pattern".to_string())?;
        match style {
            super::TfMatchMode::Regexp => Ok(re),
            _ => regex::Regex::new(&format!("^(?:{})$", re.as_str())).map_err(|e| e.to_string()),
        }
    };
    let type_re = type_pattern.as_deref().map(matcher).transpose()?;
    let name_re = name_pattern.as_deref().map(matcher).transpose()?;
    let mut rows: Vec<WorldRow> = world_rows(engine).into_iter()
        .filter(|w| unnamed || !w.temporary)
        .filter(|w| type_re.as_ref().is_none_or(|re| re.is_match(&w.tf_type)))
        .filter(|w| name_re.as_ref().is_none_or(|re| re.is_match(&w.name)))
        .collect();
    let key = |w: &WorldRow| -> String {
        match sort_field {
            't' => w.tf_type.to_lowercase(),
            'h' => w.host.to_lowercase(),
            'p' => w.port.clone(),
            'c' => w.character.to_lowercase(),
            _ => w.name.to_lowercase(),
        }
    };
    if sort_field != '-' {
        rows.sort_by_key(key);
    }
    Ok(WorldSelection { short, command, rows })
}

/// /listworlds [-cus] [-m<style>] [-S<field>] [-T<type>] [<name>] - list world
/// definitions in TF's format (`/help listworlds`); `%?` is how many.
fn cmd_listworlds(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let selection = match select_worlds(engine, args) {
        Ok(s) => s,
        Err(e) => return e.answer(engine, "LISTWORLDS"),
    };
    engine.set_global("?", TfValue::Integer(selection.rows.len() as i64));
    let lines: Vec<String> = if selection.short {
        selection.rows.iter().map(|w| w.name.clone()).collect()
    } else if selection.command {
        selection.rows.iter().map(WorldRow::command_line).collect()
    } else {
        std::iter::once(format!("{:<15.15} {:<15.15} {:>22.22} {:<6.6} {}", "NAME", "TYPE", "HOST", "PORT", "CHARACTER"))
            .chain(selection.rows.iter().map(|w| {
                format!("{:<15.15} {:<15.15} {:>22.22} {:<6.6} {}", w.name, w.tf_type, w.host, w.port, w.character)
            }))
            .collect()
    };
    TfCommandResult::Success(Some(lines.join("\n")))
}

/// /saveworld [-a] [<file>] - write every world definition to <file> (default: the
/// WORLDFILE macro's body, else TF's ~/tiny.world) as `/test addworld(...)` lines, which
/// /loadworld reads back; -a appends.
fn cmd_saveworld(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if engine.restrict_level >= super::RestrictLevel::File {
        return TfCommandResult::Error("SAVEWORLD: restricted".to_string());
    }
    // tf's getopts: `-a`, `--`; another option is its error (user request 2026-12-10;
    // `/saveworld -z` used to write a file named "-z").
    let (opts, at) = match builtins::scan_options(args.trim(), "a") {
        Ok(found) => found,
        Err(opt) => return builtins::invalid_option(engine, "SAVEWORLD", opt, "-a"),
    };
    let append = !opts.is_empty();
    let file = args.trim()[at..].split_whitespace().last().map(str::to_string);
    let file = file.unwrap_or_else(|| default_world_file(engine));
    let path = engine.expand_tilde(&file);
    let rows: Vec<WorldRow> = world_rows(engine).into_iter().filter(|w| !w.temporary).collect();
    let mut text: String = rows.iter().map(|w| w.command_line() + "\n").collect();
    if append {
        if let Ok(existing) = std::fs::read_to_string(&path) {
            text = existing + &text;
        }
    }
    // The file holds passwords: owner-only, like every secret file Clay writes.
    if let Err(e) = crate::util::write_secret_file(std::path::Path::new(&path), text.as_bytes()) {
        return TfCommandResult::Error(format!("SAVEWORLD: {}: {}", file, e));
    }
    engine.set_global("?", TfValue::Integer(rows.len() as i64));
    TfCommandResult::Success(Some(format!("% Writing world definitions to {}", path)))
}

/// TF's default world file: the WORLDFILE macro's body if there is one, else TF's own
/// default (stdlib.tf: ~/tiny.world on Unix, ~/world.tf elsewhere).
fn default_world_file(engine: &TfEngine) -> String {
    engine.macros.iter().find(|m| m.name == "WORLDFILE").map(|m| m.body.trim().to_string())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| if cfg!(unix) { "~/tiny.world".to_string() } else { "~/world.tf".to_string() })
}

/// /loadworld [<file>] - read world definitions back (stdlib.tf: `/load` of the file,
/// default as for /saveworld).
fn cmd_loadworld(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let file = args.trim();
    let file = if file.is_empty() { default_world_file(engine) } else { file.to_string() };
    builtins::cmd_load(engine, &file)
}

/// /purgeworld [-m<style>] [-T<type>] [<name>] - remove the matching world definitions
/// (stdlib.tf: `/unworld $(/@listworlds -s %*)`); `%?` is how many.
fn cmd_purgeworld(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let selection = match select_worlds(engine, args) {
        Ok(s) => s,
        Err(e) => return e.answer(engine, "PURGEWORLD"),
    };
    let names: Vec<String> = selection.rows.into_iter()
        .filter(|w| w.name != "DEFAULT")
        .map(|w| w.name)
        .collect();
    engine.set_global("?", TfValue::Integer(names.len() as i64));
    if names.is_empty() {
        return TfCommandResult::Success(None);
    }
    TfCommandResult::ClayCommand(format!("/unworld {}", names.join(" ")))
}

/// /connections, /listsockets, /l - List connected worlds with stats (unseen count,
/// last recv/send, last/next keepalive, buffer size). This is the TF-native
/// implementation of the same output Command::WorldsList (commands.rs) produces for
/// non-TF-nested callers (e.g. a plain typed /l on a WS/GUI/web client, which never
/// reaches the TF engine at all - see handle_ws_send_command's own Command::WorldsList
/// arm). Returning real Success(Some(text)) here (instead of the ClayCommand bounce
/// those other paths use) is what makes `/quote `` `/l` `` capturable - cmd_quote's
/// backtick-source handling discards ClayCommand results as "not capturable output",
/// which is exactly what made this command silently produce "(no output)" before.
///
/// TF options added in plan Job 14b (`/help listsockets`): `-s` (short: one world
/// NAME per line, connected worlds only - what stdlib's `/send -W` depends on via
/// `$(/@listsockets -s)`), `<name>` (substring filter, same matching style
/// cmd_listworlds already uses), and `-S<field>` (sort by name/host/port/
/// character/lines/idle/-, "lines" meaning buffer_size and "idle" meaning time
/// since last receive). `-n` (print host/port in numeric form), `-m<style>`
/// (pattern matching style) and `-T<type>` are parsed - so their attached value
/// can't be misread as bundled boolean flags - but none of the three changes
/// Clay's output: Clay stores whatever host string the user typed (no separate
/// "numeric form" to toggle), always matches by substring (no glob/regexp style
/// selector), and has no per-world "type" field to filter or sort by (see
/// cmd_listworlds's identical rulings on the same three letters).
fn cmd_connections(engine: &mut TfEngine, name: &str, args: &str) -> TfCommandResult {
    let mut short = false;
    let mut sort_field = "-";
    let mut name_pattern: Option<String> = None;

    // tf's getopts reads the options; one it doesn't have, or a sort it doesn't know, is
    // tf's error, named by the command typed (they used to be skipped).
    let (opts, at) = match builtins::scan_options(args.trim(), "m:sT:nS:") {
        Ok(found) => found,
        Err(opt) => return builtins::invalid_option(engine, name, opt, "-m<string> -s -T<string> -n -S<string>"),
    };
    for (opt, value) in opts {
        match opt {
            'S' => {
                sort_field = match value.chars().next() {
                    Some('n') => "name",
                    Some('h') => "host",
                    Some('p') => "port",
                    Some('c') => "character",
                    Some('l') => "lines",
                    Some('i') => "idle",
                    // tf's "type" and "no sort": nothing to sort by here.
                    None | Some('t') | Some('-') => "-",
                    Some(_) => return TfCommandResult::Error(format!("{name} -S: invalid sort criterion")),
                };
            }
            's' => short = true,
            _ => {} // -T<type>, -m<style>, -n: accepted, not distinct (see doc comment)
        }
    }
    if let Some(pattern) = args.trim()[at..].split_whitespace().last() {
        name_pattern = Some(pattern.to_string());
    }

    // A hidden shell world isn't one of the connected worlds listed; a world still
    // connecting is, as real tf lists a pending socket (`-s` too).
    let mut worlds: Vec<&super::WorldInfoCache> = engine.world_info_cache.iter()
        .filter(|w| (w.is_connected || w.is_connecting) && !w.hidden)
        .collect();

    if let Some(ref pattern) = name_pattern {
        let pat = pattern.to_lowercase();
        worlds.retain(|w| w.name.to_lowercase().contains(&pat));
    }

    match sort_field {
        "name" => worlds.sort_by(|a, b| a.name.cmp(&b.name)),
        "host" => worlds.sort_by(|a, b| a.host.cmp(&b.host)),
        "port" => worlds.sort_by(|a, b| a.port.cmp(&b.port)),
        "character" => worlds.sort_by(|a, b| a.user.cmp(&b.user)),
        "lines" => worlds.sort_by_key(|w| w.buffer_size),
        "idle" => worlds.sort_by(|a, b| {
            a.last_receive_secs_ago.unwrap_or(i64::MAX).cmp(&b.last_receive_secs_ago.unwrap_or(i64::MAX))
        }),
        _ => {} // "-" (default): creation order, matching Clay's existing behavior
    }

    if short {
        let names: Vec<&str> = worlds.iter().map(|w| w.name.as_str()).collect();
        return if names.is_empty() {
            TfCommandResult::Success(None)
        } else {
            TfCommandResult::Success(Some(names.join("\n")))
        };
    }

    let worlds_info: Vec<crate::util::WorldListInfo> = worlds.iter().map(|w| {
        crate::util::WorldListInfo {
            name: w.name.clone(),
            hidden: w.hidden,
            connected: w.is_connected,
            pending: w.is_connecting,
            is_current: engine.current_world.as_deref() == Some(w.name.as_str()),
            is_ssl: w.use_ssl,
            is_proxy: w.is_proxy,
            unseen_lines: w.unseen_lines,
            last_send_secs: w.last_user_command_secs_ago.map(|s| s.max(0) as u64),
            last_recv_secs: w.last_receive_secs_ago.map(|s| s.max(0) as u64),
            last_nop_secs: w.last_nop_secs_ago.map(|s| s.max(0) as u64),
            next_nop_secs: w.next_nop_secs,
            buffer_size: w.buffer_size,
        }
    }).collect();
    TfCommandResult::Success(Some(crate::util::format_worlds_list(&worlds_info)))
}

/// /ban - List currently banned hosts. TF-native counterpart to Command::BanList
/// (commands.rs), same reasoning as cmd_connections above: returning real text here
/// (instead of the ClayCommand bounce Command::BanList's own call site used) is what
/// makes `/quote `` `/ban` `` capturable.
///
/// Known, accepted gap: Command::BanList also broadcasts WsMessage::BanListResponse
/// so an open ban-management popup on another client stays fresh even when a
/// *different* interface is the one that ran /ban. This TF-native path has no App
/// access and can't send that broadcast — a console-typed plain `/ban` (which now
/// resolves here instead of round-tripping through Command::BanList) will show the
/// list correctly but won't proactively refresh someone else's already-open popup.
/// Not worth threading a side-channel through the TF engine for; the popup still
/// refreshes correctly the next time anyone actually changes the ban list.
fn cmd_banlist(engine: &TfEngine, _args: &str) -> TfCommandResult {
    let bans = &engine.ban_info_cache;
    if bans.is_empty() {
        return TfCommandResult::Success(Some("No hosts are currently banned.".to_string()));
    }
    let mut lines = vec![
        String::new(),
        "Banned Hosts:".to_string(),
        "─".repeat(70),
        format!("{:<20} {:<12} {}", "Host", "Type", "Last URL/Reason"),
        "─".repeat(70),
    ];
    for (ip, ban_type, reason) in bans {
        let reason_display = if reason.is_empty() { "(unknown)" } else { reason };
        lines.push(format!("{:<20} {:<12} {}", ip, ban_type, reason_display));
    }
    lines.push("─".repeat(70));
    lines.push("Use /unban <host> to remove a ban.".to_string());
    TfCommandResult::Success(Some(lines.join("\n")))
}

/// /help [topic] or /tfhelp [topic] - Display TF help
/// `/help chat` (also shown by `/chat help`).
pub(crate) fn chat_help() -> TfCommandResult {
    TfCommandResult::Success(Some(
        r#"/chat [-w<world>] [subcommand]      (aliases: /discord, /slack)

Commands for Slack and Discord worlds. A chat world shows every channel of
its server (Discord) or workspace (Slack) that the bot can read, each line
tagged with where it came from:
  #general <Alice> hello           a channel message
  #general/bugs <Bob> fixed        a Discord thread
  @alice <Alice> psst              a direct message to the bot
  #general * Carol joined          a system/action line
Whatever you type goes to the current send target, shown as the prompt.

  /chat                    Status: server, bot, where typing goes
  /chat channels [text]    List channels (* marks the send target)
  /chat users [text]       People seen since connecting
  /chat to <target>        Send typed text to <target> from now on
  /chat to <target> -d     ...and save it as the world's default (Send To)
  /chat to -               Reply where the last message came from
  /chat msg <target> <text>  Send one message without switching

<target> is #channel, a channel name, @user, or an id. Names are matched
case-insensitively; if two channels share a name, use the id shown by the
world editor's Fetch list.

Triggers see the tagged line, e.g. /def -mregexp -t"^#general <(.*)> (.*)" ...
Your own messages are shown but never fire triggers.

Setup: /worlds -e, set Type to Discord or Slack, paste the token(s), press
Fetch to pick the server and channel. See the "Chat Worlds" docs chapter
for creating the bot."#
            .to_string(),
    ))
}

/// What `/help <args>` shows - for the routes that answer a client's `/help` without
/// running it as a command (so a topic like `%kecho` is never substituted).
pub fn help_text(engine: &TfEngine, args: &str) -> String {
    match cmd_help(engine, args) {
        TfCommandResult::Success(Some(text)) => text,
        _ => String::new(),
    }
}

fn cmd_help(engine: &TfEngine, args: &str) -> TfCommandResult {
    let topic = args.trim().trim_start_matches('/').to_lowercase();

    if topic.is_empty() {
        TfCommandResult::Success(Some(crate::popup::definitions::help::HELP_LINES.join("\n")))
    } else {
        match topic.as_str() {
            "set" => TfCommandResult::Success(Some(
                "/set [name [value]]\n\nSet a global variable. Without arguments, lists all variables.\nExamples:\n  /set foo bar    - Set foo to \"bar\"\n  /set count 42   - Set count to 42\n  /set            - List all variables".to_string()
            )),
            "echo" => TfCommandResult::Success(Some(
                "/echo [-a<attrs>] [-p] [-o|-e|-A|-r] [-w[<world>]] [--] message\n\nDisplay a message locally (not sent to MUD). Variable substitution is\nperformed on the message before /echo ever sees it.\n\nOptions:\n  -a<attrs>   Echo with the given display attributes (comma-separated,\n              /help attributes) - wraps the whole message in ANSI codes\n  -p          Interpret \"@{attr}\" sequences inline (already always on)\n  -o          Normal output stream (the default)\n  -e          Error stream (accepted; same rendering as -o)\n  -A          Alert stream (accepted; same rendering as -o)\n  -r          Raw: do not interpret \"@{...}\" sequences at all\n  -w[<world>] Echo into <world>'s output instead (bare -w = current world)\n  --          End of options, in case message begins with '-'\n\nExamples:\n  /echo Hello %{name}!\n  /echo -aCred -p @{u}Warning@{n}: low on cash\n  /echo -wOtherMUD Message for another world's window".to_string()
            )),
            "escape" => TfCommandResult::Success(Some(
                "/escape metacharacters string\n\nEchoes string with any metacharacters or '\\' characters\npreceded by a '\\' character.\n\nFunction form: $[escape(metacharacters, string)]\n\nExample:\n  /def blue = /def -aCblue -t\"$(/escape \" %*)\"\n  /blue * pages, \"*\"\n  => /def -aCblue -t\"* pages, \\\"*\\\"\"".to_string()
            )),
            "hilite" => TfCommandResult::Success(Some(
                "/hilite [pattern [= response]]\n\nWith no args: enables hilite (sets %{hilite} to 1).\nWith args: creates a trigger that hilites matching lines.\nEquivalent to: /def -ah -t\"pattern\" [= response]\n\nHilite style is set by %{hiliteattr} (default: B = bold).\nExample: /hilite {*} tried to kill you!".to_string()
            )),
            "nohilite" => TfCommandResult::Success(Some(
                "/nohilite [pattern]\n\nWith no args: disables hilite (sets %{hilite} to 0).\nWith a pattern: removes hilite macros matching that pattern.".to_string()
            )),
            "partial" => TfCommandResult::Success(Some(
                "/partial regexp\n\nHilites the matched portion of lines (not the whole line).\nCreates a fall-through trigger so multiple can match.\nEquivalent to: /def -Ph -F -tregexp\n\nHilite style is set by %{hiliteattr} (default: B = bold).\nExample: /partial [Hh]awkeye".to_string()
            )),
            "export" => TfCommandResult::Success(Some(
                "/export variable\n\nMakes a global variable an environment variable,\navailable to /sh and /quote commands.\nLocal variables may not be exported.\n\nSee also: /setenv".to_string()
            )),
            "send" => TfCommandResult::Success(Some(
                "/send [-W] [-T<type>] [-w[<world>]] [-n] [-h] text\n\nSend text to a world (or several), bypassing macro/alias expansion.\n\nOptions:\n  -W          Send to every connected world\n  -T<type>    Send to every connected world whose type matches <type>\n  -w<world>   Send to <world> (attached, no space; bare -w means the current world)\n  -n          Do not append an end-of-line marker\n  -h          Fire the SEND hook first (by default /send does not run hooks)\n\nA telnet command written into the text as char(255) and the command's\nbyte goes out as that command; the rest is sent as typed text is.\n\nExamples:\n  /send say Hello everyone!\n  /send -wOtherMUD look\n  /send -W quit\n  /send -Tmud who\n  /eval /send -n $[strcat(char(255), char(246))]   (IAC AYT)".to_string()
            )),
            "def" => TfCommandResult::Success(Some(
                r#"/def [options] name = body
Define a macro. Options:
  -t"pattern"   Trigger pattern (fires on matching MUD output)
  -mtype        Match type: simple, glob (default), regexp
  -p priority   Execution priority (higher = first)
  -F            Fall-through (continue checking other triggers)
  -1            One-shot (delete after firing once)
  -n count      Fire only N times
  -ag           Gag (suppress) matched line
  -ah           Highlight matched line
  -ab           Bold
  -au           Underline
  -E"expr"      Conditional (only fire if expression is true)
  -c chance     Probability (0.0-1.0)
  -w world      Restrict to specific world
  -T type       Restrict to worlds of a given type (glob/regexp per -m)
  -hEVENT       Hook event (any of TF's 31 - see /help hooks), matches every occurrence
  -h"EVENT pat" Hook event with an argument pattern (matched like -t)
  -b"key"       Key binding
  -i, -I        Invisible: hidden from /list, /save, /purge unless forced
  -q            Quiet: doesn't count toward BACKGROUND hook / /trigger's
                return value; a SEND hook doesn't suppress the input
  -f            Same as -a, for backward compatibility

Name is optional if -t, -b, -B, or -h is given: such a macro is addressed
only by its number (#N, shown by /list).

Examples:
  /def -t"You are hungry" eat = get food bag%; eat food
  /def -t"^(\w+) tells you" -mregexp reply = tell %1 Got it!
  /def -hCONNECT greet = look
  /def -h"SEND greet*" hi = /echo greetings %*"#.to_string()
            )),
            "if" => TfCommandResult::Success(Some(
                "/if (expression) command\n/if (expr) ... /elseif (expr) ... /else ... /endif\n/if /command%; /then list [/elseif /command%; /then list]... [/else list] /endif\n\nConditional execution. The parenthesized form evaluates an expression;\nthe command form runs a command (or a \"%;\"-separated list of them) and\nuses its own return status as the truth value - nonzero is true. A\nleading \"/!\" on a command negates its status. Either form sets %?.\nExamples:\n  /if (hp < 50) cast heal\n  /if (%1 == \"yes\") /echo Confirmed /else /echo Cancelled /endif\n  /if /test 1%; /then /echo yes%; /endif\n  /if /!ismacro foo%; /then /echo not defined yet%; /endif".to_string()
            )),
            "while" => TfCommandResult::Success(Some(
                "/while (expression) ... /done\n/while /command%; /do list /done\n\nRepeat commands while expression (or a command's own return status,\nnonzero = true) is true. The command form re-runs its command(s) fresh\nbefore every iteration, so a condition like \"/let _i=...%; /@test _i >= 0\"\nsees the updated value each time; a leading \"/!\" negates a command's\nstatus. Either form sets %?.\nExamples:\n  /while (count < 10) /echo %count%; /set count $[count+1] /done\n  /while /let _i=$[strchr(_tail, _old)]%; /@test _i >= 0%; /do ... /done".to_string()
            )),
            "for" => TfCommandResult::Success(Some(
                "/for <var> <min> <max> <command>\n/for <var> <start> <end> [step] ... /done\n\nThe first form is TinyFugue's own: <var> takes on every integer from\n<min> to <max> inclusive (counting up only - nothing runs if <max> is\nless than <min>), and <command> (the rest of the line, optionally a\n\"%;\"-separated list) runs once per iteration with <var> set as a local;\nit is substituted fresh on each pass, so \"%i\"/\"${i}\" see that\niteration's value. The second, multi-line form is a Clay extension: an\nexplicit numeric [step] (default 1, or -1 when <end> < <start>), body\nlines collected up to a following /done.\nExamples:\n  /for i 1 3 /echo n=%i\n  /for i 1 5 /echo Number %i /done".to_string()
            )),
            "break" => TfCommandResult::Success(Some(
                "/break [<n>]\n\nDuring macro evaluation, unconditionally terminates the nearest\nenclosing /while or /for loop. With <n>, breaks out of <n> enclosing\nloops instead. If used outside a loop, terminates the macro evaluation\ninstead.\n\nExample:\n  /def worlds = /while ({#}) /if (%1 == \"stop\") /break%; /endif%; /world %1%; /shift%; /done".to_string()
            )),
            "expr" => TfCommandResult::Success(Some(
                "/expr expression\n\nEvaluate expression and display result.\nOperators: + - * / % == != < > <= >= & | ! =~ !~ ?:\nFunctions: strlen() substr() strcat() tolower() toupper() rand() time() abs() min() max()\nExample: /expr 2 + 2 * 3".to_string()
            )),
            "test" => TfCommandResult::Success(Some(
                r#"/test expression

Evaluate expression and return its value, setting %?.

Evaluates the expression and returns its value (any type).
Also sets the special variable %? to the result.
Useful for evaluating expressions for side effects.

Examples:
  /test 2 + 2           - Returns 4, sets %? to 4
  /test strlen("hello") - Returns 5, sets %? to 5
  /test hp < 50         - Returns 1 or 0, sets %?

Unlike /expr, /test does not display the result automatically.
The result is stored in %? for later use."#.to_string()
            )),
            "bind" => TfCommandResult::Success(Some(
                r#"/bind [<sequence> [= <command>]]

Bind a key sequence to a command. /bind <sequence> = <command> is exactly
equivalent to /def -b"<sequence>" = <command> - it creates a real (nameless)
macro, so <command> is substituted fresh every time the key is pressed, not
once at bind time.

  /bind                 List every binding.
  /bind <sequence>      Show what <sequence> is bound to.
  /unbind <sequence>    Remove the macro bound to <sequence>.

Key names: F1-F20, ^A-^Z (Ctrl), Esc-x/Alt-x/Meta-x/@x (all four equivalent),
Up/Down/Left/Right, Home/End, PgUp/PgDn, Insert/Delete, Tab - and chords of
these written back to back with no separator (^X^R, Esc-Left). TF's own raw
forms are also accepted: ^[b, \033, \0x1B, \27 (the escape byte); ^[[A etc
(raw terminal escape sequences).

Dispatch order for a pressed key: a /bind/-b/-B match first, then a
key_<name> macro (see /help keys), then the built-in action table.

Examples:
  /bind F5 = cast heal
  /bind ^S = /save macros.tf

See: keys, /def, /dokey, /unbind, /input"#.to_string()
            )),
            "hook" | "hooks" => TfCommandResult::Success(Some(
                r#"Hooks fire macros when something happens inside Clay, the same way
triggers fire macros on text from a socket. A hook has an <event> and an
optional argument <pattern> (matched against the event's own argument
text - see /help patterns - the way a trigger pattern matches a line).

Register with:
  /def -hEVENT name = body                  (matches every occurrence)
  /def -h"EVENT pattern" name = body        (pattern matched like -t)
  /hook EVENT[ pattern] [= body]            (equivalent to the above)

Manage with:
  /hook                    List all registered hooks
  /unhook EVENT            Remove every hook on EVENT (any pattern)
  /unhook EVENT pattern    Remove only the hook whose pattern is exactly this
  /trigger -hEVENT text    Fire a hook manually, as if <text> were its
                           argument - useful for testing without a live
                           connection (see /help /trigger)

Events (argument text in parens):
  ACTIVITY(world) BAMF(world) BGTEXT(world) BGTRIG(world) CONFAIL(world,
  reason) CONFLICT(macro) CONNECT(world, cipher) DISCONNECT(world, reason)
  ICONFAIL(world, reason) KILL(pid) LOAD(file) LOADFAIL(file, reason)
  LOG(file) LOGIN(world) MAIL(file) MORE NOMACRO(name) PENDING(world[,
  address]) PREACTIVITY(world) PROCESS(pid) PROMPT(text) PROXY(world)
  REDEF(obj_type, name) RESIZE(columns, lines) SEND(text) SHADOW(var_name)
  SHELL(type, command) SIGHUP SIGTERM SIGUSR1 SIGUSR2 WORLD(world)

SEND is special: if a non-quiet (no -q) SEND hook matches the text about
to be sent, that text is NOT sent - the hook's own body runs instead. This
is how /alias and speedwalking work. A quiet (-q) SEND hook runs alongside
the text without suppressing it.

Examples:
  /def -hCONNECT auto_look = look
  /def -h"SEND greet*" hi = /echo greetings %*
  /trigger -hSEND greet bob"#.to_string()
            )),
            "repeat" => TfCommandResult::Success(Some(
                r#"/repeat [-w[world]] [-n] [-i <name> [-o]] [-q] {[-time]|-S|-P} count command

Run command (a macro body: substituted each time it runs) count times, as a
background process (/ps, /kill). The first run comes one interval after the
/repeat, as in TF; -n runs it at once.

Options:
  -w[world]  Run it with <world> as the current world (bare -w: this one;
             with no -w, Clay keeps the world it was started in)
  -n         First run now instead of after one interval
  -S         Synchronous: every run now, before the next command
  -P         A run each time a prompt arrives (from <world>, with -w)
  -time      Interval: seconds, H:M, or H:M:S; default %ptime (1 second)
  -i <name>  Name the process: while it runs, another /repeat -i <name> is
             refused. /ps shows the name; /kill and /ps take it for the pid.
  -o         With -i: replace the process that has the name
  -q         Quiet: no message at all, not even the start notice
  (-i, -o and -q are Clay's own.)

Count: integer or "i" for infinite. %? is the new process's pid (0 if it
was refused).
With %lpquote on, every process runs on prompts instead of its timer.

Examples:
  /repeat -30 5 /echo hi        - every 30s, 5 times
  /repeat -n -0:30 i /echo hi   - now, then every 30 minutes, forever
  /repeat -S 3 /echo sync       - 3 times, right now
  /repeat -i hp -60 i hp        - every minute; a second one is refused"#.to_string()
            )),
            "ps" => TfCommandResult::Success(Some(
                "/ps [-srq] [-w[<world>]] [<pid>]\n/ps -<time> <pid>\n/ps -c[+|-]<count> <pid>\n\nList background /repeat and /quote processes, or one specific <pid>,\nas TF does: PID, NEXT (time to the next run, or P for on-prompt), T (q or r),\nD (a quote's disposition: s, e or x), WORLD, PTIME (the interval, when one\nwas given), COUNT (runs a /repeat has left; for a /quote, the lines it has\nleft, blank while a !command may still print more) and COMMAND. When a\nprocess has a name (/repeat -i), a NAME column comes before COMMAND, and\nthe name works wherever a <pid> does.\n\nOptions:\n  -s           Short form: the PIDs only, one a line\n  -r           List /repeats only\n  -q           List /quotes only\n  -w[<world>]  List only processes for <world> (bare -w: current world)\n  -<time>      Set the time between <pid>'s runs (a /quote's lines), as\n               /quote's -<time>: seconds (-10, -2.5), hours:minutes\n               (-0:30 is 30 minutes) or hours:minutes:seconds (-0:00:30).\n               The next run comes that long after the last one. Clay's\n               own option.\n  -c<count>    Set the runs /repeat <pid> has left; -c+<n> adds n, -c-<n>\n               takes n away. At 0 the repeat ends. Clay's own option.\n\nExamples:\n  /ps -10 3        - pid 3 runs every 10 seconds from now on\n  /ps -0:00:30 hp  - the /repeat named hp, every 30 seconds".to_string()
            )),
            "kill" => TfCommandResult::Success(Some(
                "/kill <pid>...\n\nKill each background process named by <pid> (or by its /repeat -i name).\nEach pid is processed\nindependently - a bad pid doesn't stop the rest. Silent on success.\nUse /ps to see running processes.".to_string()
            )),
            "load" => TfCommandResult::Success(Some(
                r#"/load [-q] filename

Load and execute commands from a TF script file.

Options:
  -q  Quiet mode - don't echo the "% Loading commands from..." message,
      for this file or any file it loads

The file may contain:
  - TF commands starting with / (e.g., /def, /set)
  - Comments: lines starting with ; or # (in the first column)
  - Blank lines (ignored)
Any other line (plain text) aborts the load. Errors are shown as
"% <file>, line N: <message>" and loading continues.

Line continuation: End a line with \ to continue on next line.
Use %\ for a literal backslash at end of line.

File search order (for relative paths):
  1. Current directory (from /lcd or actual cwd)
  2. For a bare file name: the directories in %TFPATH (space-separated,
     "\ " for a space in a name) - or, when %TFPATH is blank, %TFLIBDIR

Use /exit to abort loading early.

muddler's config file (~/.muddler, or any file whose first line is one
of its records) is read for its worlds instead: each world Clay doesn't
have is added, with its address, SSL, character, password, login type,
encoding, keepalive command and logging, and saved. A world Clay
already has under the name is kept as it is. Nothing else in the file
is used. With -q only what was added, or could not be, is shown.

Example:
  /load ~/.tf/init.tf
  /load -q mylib.tf
  /load ~/.muddler"#.to_string()
            )),
            "require" => TfCommandResult::Success(Some(
                r#"/require [-q] filename

Load a file only if not already loaded via /loaded.

Same as /load, but if the file has already registered a token
via /loaded, the file will not be read again.

Files designed for /require should have /loaded as their first
command with a unique token (usually the file's full path).

Example file (mylib.tf):
  /loaded mylib.tf
  /def myfunc = /echo Hello from mylib

Usage:
  /require mylib.tf   - Loads the file
  /require mylib.tf   - Does nothing (already loaded)"#.to_string()
            )),
            "loaded" => TfCommandResult::Success(Some(
                r#"/loaded token

Mark a file as loaded (for use with /require).

Should be the first command in a file designed for /require.
If the token has already been registered by a previous /loaded
call, the current file load is aborted (returns success).

Token should be unique - the file's full path is recommended.

Example (in mylib.tf):
  /loaded mylib.tf
  ; Rest of file only executed once"#.to_string()
            )),
            "exit" => TfCommandResult::Success(Some(
                r#"/exit [<n>]

Abort loading the current file early.

When called during /load or /require, stops reading the
current file immediately, and aborts <n> (default 1)
enclosing /load's - each one further out is only aborted
if <n> is high enough to still reach it. Commands already
executed are not undone.

When called outside of file loading, /exit has no effect."#.to_string()
            )),
            "bamf" => TfCommandResult::Success(Some(
                r#"/bamf [off|on|old]

Controls portal handling. A portal is text from a MUD server
of the form:
  #### Please reconnect to Name@addr (host) port NNN ####

If bamf is OFF (default), portal lines have no effect.

If bamf is ON, Clay will disconnect from the current world
and connect to the new world specified in the portal.

If bamf is OLD, Clay will connect to the new world without
disconnecting from the current one.

If %{login} is also set to 1, Clay will auto-login to the
new world using the current world's username and password.

Warning: On many servers, other users can spoof portal text
to redirect your client. Enable with caution.

Examples:
  /bamf on           Enable portals (disconnect + reconnect)
  /bamf old          Enable portals (keep old connection)
  /bamf off          Disable portals
  /set login=1       Enable auto-login on portal"#.to_string()
            )),
            "addworld" => TfCommandResult::Success(Some(
                r#"/addworld [-pxe] [-Ttype] [-s<srchost>] name [char pass] host port [file]
/addworld [-Ttype] [-s<srchost>] name
/addworld [-Ttype] DEFAULT [char pass [file]]

Define a new world, update an existing world, or set DEFAULT's fallback
character/password/file for any world missing its own.

Command form:
  /addworld MyMUD mud.example.com 4000
  /addworld -x SecureMUD secure.example.com 4443
  /addworld MyMUD player password mud.example.com 4000
  /addworld DEFAULT player password

Function form:
  addworld(name, type, host, port, char, pass, file, flags, srchost)

Options:
  -x    Use SSL/TLS for connections
  -e    Echo sent text (ignored)
  -Ttype The world's TF type, saved with it. It picks the auto-login
         style, and lp, diku, aber and telnet make a MUD world Timed
         Prompt (lpp and tiny make it a plain MUD world)
  -p    No proxy (ignored)
  -s<srchost>  Local bind address for the connection (accepted, not
               persisted - Clay has no per-world bind-address setting)
  file  Per-world script loaded on connect. Kept in memory only for this
        session (world_info(name, "file")); not saved to settings.dat.
  DEFAULT  Sets the character/password/file used by any world that has
           none of its own (${world_character}, ${world_password}).
           Stored as engine variables, not a real world - it never shows
           up in /listworlds.

Function flags string:
  "x" = use SSL

Examples:
  /addworld Cave cave.tcp.com 2283
  /addworld -x Secure secure.tcp.com 4443
  /addworld DEFAULT player password
  /test addworld("Cave", "", "cave.tcp.com", "2283")
  /test addworld("Secure", "", "ssl.tcp.com", "4443", "", "", "", "x")"#.to_string()
            )),
            "functions" | "func" | "funcs" => TfCommandResult::Success(Some(
                r#"Expression Functions

String Functions:
  strlen(str)              - Length of string
  substr(str, start [,len]) - Substring extraction
  strcat(s1, s2, ...)      - Concatenate strings
  strstr(str, substr)      - Find substring position (-1 if not found)
  strchr(str, chars)       - Find first char from set (-1 if not found)
  strrchr(str, chars)      - Find last char from set (-1 if not found)
  strcmp(s, t)             - Compare strings (<0, 0, >0)
  strncmp(s, t, n)         - Compare first n chars
  strrep(str, n)           - Repeat string n times
  tolower(str)             - Convert to lowercase
  toupper(str)             - Convert to uppercase
  escape(meta, str)        - Escape metacharacters in string
  replace(old, new, str [,count]) - Replace occurrences (TF argument order;
                             note this is a behavior change from Clay's
                             previous (str, old, new) order)
  tr(domain, range, str)   - Translate characters
  ascii(str)               - ASCII code of first character
  char(code)               - Character from ASCII code
  sprintf(fmt, args...)    - Formatted string (%s, %d, %c, %%)
  pad(s, w, ...)           - Pad strings (+ = right-justify, - = left)
  strip_attr(str)          - Remove display attributes/color codes
  encode_attr(str)         - Encode display attributes as @{attr} codes
  decode_attr(str [,attrs [,f]]) - Interpret @{attr} codes (as /echo -p);
                             optional attrs applied to the whole string
  encode_ansi(str)         - Encode display attributes as terminal codes
  decode_ansi(str)         - Interpret terminal attribute codes
  strcmpattr(s, t)         - Compare strings, including attributes

Math Functions:
  abs(n)                   - Absolute value
  min(a, b, ...)           - Minimum value
  max(a, b, ...)           - Maximum value
  mod(i, j)                - Remainder of i / j
  trunc(x)                 - Integer part of float
  rand([max])              - Random number
  rand(min, max)           - Random in range [min, max]
  sin(x), cos(x), tan(x)   - Trigonometric (radians)
  asin(x), acos(x), atan(x) - Inverse trig
  exp(x)                   - e^x
  pow(x, y)                - x^y
  sqrt(x)                  - Square root
  log(x), ln(x)            - Natural logarithm
  log10(x)                 - Base-10 logarithm

Pattern Matching:
  regmatch(pattern, str)   - Regex match, sets %P0-%P9 captures

World Functions:
  fg_world()               - Current world name
  world_info(field [,world]) - Get world info (name/host/port/character)
  nactive()                - Count of connected worlds
  nactive(world)           - Unseen lines in named world
  nworlds()                - Total world count
  is_connected([world])    - Check if world is connected
  is_open([world])         - Check if world's socket is open
  idle([world])            - Seconds since last receive
  sidle([world])           - Seconds since last send

Info Functions:
  time()                   - Current Unix timestamp
  ftime([fmt [,time]])     - Format timestamp (default: now); supports
                             %Y %y %m %d %H %I %M %S %p %a %A %b %B %F %T
                             %j %w %s %% %@ (raw epoch.microseconds)
                             %. (microseconds since the whole second)
  mktime(y [,mo [,d [,h [,mi [,s [,usec]]]]]]) - Epoch seconds from local
                             date/time fields
  cputime()                - Process CPU time in seconds (real), or -1
  columns()                - Screen width
  lines()                  - Screen height
  winlines()               - Output window height (lines() minus reserved rows)
  moresize([world])        - Lines waiting at the world's more prompt
  morepaused([world])      - 1 if world's output is paused by more/pause
  nlog()                   - Number of worlds being logged
  getpid()                 - Process ID
  gethostname()            - Local host name
  systype()                - System type ("unix"; "cygwin32" on Windows)
  filename(path)           - Expand ~ in path
  features([name])         - List optional features, or test one by name
  status_fields([i])       - Fields of status row i (/help status)

Macro Functions:
  ismacro(name)            - Check if macro exists
  getopts(opts [,init])    - Parse the CURRENT macro's own positional
                             parameters (%1.. / %*) as command options,
                             per <opts> ("x" flag, "x:" string arg, "x#"
                             integer arg); sets local opt_x variables and
                             shifts the consumed options out of %*

Command Functions:
  echo(text [,attrs])      - Display local message (queues output)
  send(text [,world [,f]])  - Send text to MUD (f=0/"off": no EOL)
  prompt(text)             - Make text the current world's prompt
  substitute(text [,attrs]) - Replace trigger line with text
  keycode(str)             - Key sequence for string (^X for ctrl)

Keyboard Buffer:
  kbhead()                 - Text before cursor
  kbtail()                 - Text after cursor
  kbpoint()                - Cursor position
  kblen()                  - Input buffer length
  kbgoto(pos)              - Move cursor to position
  kbdel(count)             - Delete characters
  kbmatch([pos])           - Find matching brace/paren
  kbword()                 - Word at cursor
  kbwordleft([pos])        - Position of word start left of pos
  kbwordright([pos])       - Position past word end right of pos
  input(text)              - Insert text at cursor

File I/O:
  tfopen(path, mode)       - Open file (r/w/a), returns handle
  tfclose(handle)          - Close file
  tfread(handle, var)      - Read line into variable
  tfwrite(handle, text)    - Write text to file
  tfflush(handle [,auto])  - Flush file buffer (auto: on/off)
  tfeof(handle)            - Check for end of file
  fwrite(file, text)       - Append text to file (simple)

Macro/Builtin Call Syntax:
  macroname(arg1, arg2)    - Call macro with positional params (%1, %2)
  command(args)            - Call builtin as function (e.g. def("-t..."))

Usage: $[function(args)] or in /expr//test"#.to_string()
            )),
            "commands" | "cmds" => TfCommandResult::Success(Some(
                r#"Commands (/help <command> for details)
Clay:
  /setup (/settings)  /web  /reach  /actions  /menu  /connections
  /world  /shell  /server  /disconnect  /dc  /addworld  /unworld
  /reload  /version  /quit  /remote  /pause  /ban  /unban
  /flush  /dump  /note  /tag  /notify  /import  /window
  /font  /update  /dict  /urban  /translate  /url  /testmusic
  /mssp  /msdp  /stats  /info  /chat  /split  /unsplit  /links  /map  /say  /tts
Variables:
  /set  /unset  /let  /setenv  /listvar  /toggle  /export
Expressions & Control Flow:
  /expr  /test  /eval  /not  /return  /result
  /if  /elseif  /else  /endif  /while  /for  /done  /break
  /true  /false  /:  /then  /do
Macros & Triggers:
  /def  /undef  /undefn  /undeft  /list  /listdef  /purge  /edit
  /trig  /trigp  /trigc  /trigpc  /untrig
  /bind  /unbind  /hook  /unhook  /dokey  /ismacro  /isvar
Output:
  /echo  /send  /beep  /quote  /recall  /substitute  /prompt
  /hilite  /nohilite  /partial  /gag  /ungag  /nogag
  /escape  /replace  /tr  /first  /rest  /last  /nth
  /limit  /unlimit  /relimit  /xtitle
Status line:
  /status_add  /status_rm  /status_edit  /status_defaults
  /status_save  /status_restore  /clock
World:
  /fg  /addworld  /connect  /dc  /world  /listworlds  /listsockets  /l
  /addtiny  /addlp  /addlpp  /adddiku  /addtelnet
  /saveworld  /loadworld  /purgeworld  /unworld
  /watchdog  /watchname  /bamf
Files & Scripts:
  /load  /require  /loaded  /save  /lcd  /cd  /pwd  /exit  /log  /sh  /sys
Process:
  /repeat  /ps  /kill
Settings:
  /histsize  /localecho  /sub  /suspend  /time  /runtime  /shift
  /login  /nologin  /quiet  /noquiet  /quitdone  /visual  /lp  /lpquote
  /insert  /borg  /redef  /shpause  /sockmload  /background  /clearfull
  /cleardone  /gpri  /hpri  /isize  /ptime  /wrapspace  /kecho  /mecho  /qecho
  /input  /grab  /trigger  /more  /wrap  /restrict  /core
  /features  /ver  /man
Legacy/stub (accepted for script compatibility; mapped to a Clay
equivalent or a no-op - see /help <command>):
  /telnet  /finger  /getfile  /putfile  /liststreams  /changes
  /tick  /recordline  /cat  /paste  /endpaste
TinyFugue prefix escape (checked before the table above):
  /tfhelp  /tfgag"#.to_string()
            )),
            "keys" | "keybindings" => TfCommandResult::Success(Some(
                r#"Keyboard Shortcuts (short form - the full table, every chord included,
is the Keyboard Shortcuts chapter of Clay's documentation)

World Switching:
  Esc+Left/Right       - Cycle connected worlds (TF SOCKETB/SOCKETF)
  Esc+{ / Esc+}        - Previous/next active world (World Switching order)
  Shift+Up/Down        - Cycle through all worlds
  Esc+w                - Switch to world with activity
  Shift+Tab            - Move to the other pane (/split)

Input Editing:
  Left/Right, Ctrl+B/F - Move cursor
  Esc+b/f, Ctrl+Left/Right - Word left/right
  Up/Down              - Cursor up/down; past the top or bottom row, history
  Alt+Up/Down          - Resize input area
  Ctrl+A / Home        - Jump to start of line
  Ctrl+E / End         - Jump to end of line
  Ctrl+K               - Kill to end of line
  Ctrl+U               - Kill to start of line (TF's real ^U; kill ring kept)
  Ctrl+W               - Delete word before cursor
  Ctrl+D               - Delete character under cursor
  Ctrl+T               - Transpose characters
  Ctrl+Y               - Yank (paste killed text)
  Esc+d                - Delete word forward
  Esc+c/l/u            - Capitalize / lowercase / uppercase word forward
  Esc+Space            - Collapse spaces to one
  Esc+=                - Goto matching bracket
  Esc+. or Esc+_       - Insert last arg from history
  Ctrl+P/N, Ctrl+Up/Down - Command history
  Ctrl+Home/End, Esc+</> - Jump to oldest/newest history entry
  Esc+p                - Search history backward
  Esc+n                - Search history forward
  Insert, Esc+v        - Toggle insert/overwrite mode
  Esc+0-9, Esc+-       - Build a numeric repeat-count prefix (%kbnum)
  Ctrl+Q               - Spell suggestions
  Tab                  - Complete a /command (see Output for the rest)
  Esc+Tab              - Command completion

Output:
  PageUp/PageDown      - Scroll output
  Tab                  - Page down; at the bottom, release held output
  Esc+j                - Jump to end, release all
  Esc+J                - Selective flush (keep hilite)
  Esc+h                - Half-page scroll/release
  Esc+L                - Toggle the F4 filter (the last /limit)
  Ctrl+S               - Pause output (TF PAUSE)

Display:
  F1                   - Show help
  F2                   - Toggle MUD tag display
  F4                   - Find: show only matching lines
  F5                   - Find with Jump to on: go to a match
  F8                   - Highlight action matches
  F9                   - Toggle GMCP media audio
  Esc+e                - Open the emoji picker

System:
  Ctrl+C (twice)       - Quit
  Ctrl+L               - Redraw screen, keeping only server output (TF's own
                          plain repaint is the unbound refresh_line action)
  Ctrl+R, Ctrl+X Ctrl+R - Hot reload
  Ctrl+X Ctrl+V        - Show version
  Ctrl+Z               - Suspend

Mapping named keys to functions:
  Every key press is dispatched in this order:
    1. A /bind/-b/-B binding for the exact key (or chord) pressed.
    2. A key_<name> macro (TF's own two-level naming: a physical key like F5,
       Ctrl-Left, or Esc-Left is named "f5"/"ctrl_left"/"esc_left" - redefine
       its behavior with /def key_<name> = ... instead of rebinding the raw
       sequence). key_meta_<x> falls back to key_esc_<x> when undefined.
    3. Clay's built-in action for that key (customize in the keybind editor
       or keybindings.dat).
  /def -B<name> binds the physical key <name> directly (deprecated upstream,
  still accepted) - prefer key_<name> for most customization.
  /dokey_<name> (e.g. /dokey_home, /dokey_left) is the primitive a key_<name>
  macro typically calls; unlike bare /dokey <NAME> (always a single step),
  the movement-related dokey_<name> commands honor the numeric prefix above.

Customize with /bind, /def -b/-B, or /def key_<name> - or the keybind editor
(Settings in the web page and the GUIs; from the console, /help web):
  /bind F5 = cast heal
  /def key_up = /dokey_recallb
  /bind ^S = /save macros.tf"#.to_string()
            )),
            "toggle" => TfCommandResult::Success(Some(
                "/toggle varname\n\nToggle a variable between 0 and 1.\nIf current value is 0, sets to 1; otherwise sets to 0.\n\nExample: /toggle gag".to_string()
            )),
            "return" => TfCommandResult::Success(Some(
                "/return [expression]\n\nStop executing the current macro and return.\nIf an expression is given, it is evaluated and %? is set to the result.\nWithout an argument, %? is set to 1.\n/return never echoes its value - see /help result for the form that can.\n\nExample:\n  /def check = /if (hp > 50) /return 1%; /echo Low HP!".to_string()
            )),
            "result" => TfCommandResult::Success(Some(
                "/result [expression]\n\nLike /return: stop executing the current macro, and set its return\nvalue (%? and the value seen by $[name(args)] / $(/name args)) to the\nstring value of expression - the empty string if expression is omitted.\n\nThe difference from /return: when the macro was called as a command\n(\"/name ...\", a trigger, or a hook) rather than as a function\n(\"name(args)\"), /result ALSO echoes the value, so the same macro works\nusefully as either. When called as a function, /result behaves exactly\nlike /return (no echo).\n\nExample:\n  /def dbl = /result {1} * 2\n  $[dbl(21)]   => 42 (no echo, just the value)\n  $(/dbl 5)    => \"10\" (the echoed value, captured)\n  /dbl 5       => echoes \"10\"\n\nSee also: /help substitution".to_string()
            )),
            "substitution" | "subst" => TfCommandResult::Success(Some(
                r#"Substitution: %selector, %{selector}, %{selector-default}

Before a macro body (or /eval's argument) runs, %-sequences are replaced:
  %{name}    Value of variable/macro "name" (braces optional if the text
             after it can't be mistaken for part of the name)
  %1, %2 ... The corresponding positional parameter (macro args, trigger
             match words, or function-call arguments - any number > %{#}
             is just empty)
  %*         All positional parameters, space-separated
  %#         Number of positional parameters
  %?         Return value of the most recently executed command
  %L, %L2 .. The last positional parameter, second-to-last, etc. ("%L" is
             "%L1")
  %-1, %-2 . All positional parameters except the first, first two, etc.
  %-L, %-L2  All positional parameters except the last, last two, etc.
  %P0-%P9    Regexp capture groups from the last match (%P0 = whole match)
  %PL, %PR   Text to the left/right of the last regexp match
  %{sel-def} "def" is substituted instead whenever "sel" would be empty -
             e.g. %{1-DEF} is arg 1, or "DEF" if there's no arg 1
  %%         A literal "%" (also true anywhere %% appears, e.g. inside
             %%; to keep a literal "%;" out of the command separator)

Other substitutions (see /help eval, /help expr):
  $[expression]   Value of an expression
  $(command)      A command's echoed output, captured as text
  ${name}         A macro's body, substituted literally

Example:
  /def greet = :waves to %{1-Jack}.
  /greet        => :waves to Jack.
  /greet Dave   => :waves to Dave.

See also: /help result, /help return, /help def, /help shift"#.to_string()
            )),
            "not" => TfCommandResult::Success(Some(
                "/not [-s<level>] <command>\n\nRun <command> exactly like /eval does (substitution, then execution),\nand set %? to the LOGICAL NEGATION of whatever %? the command left.\n\nExample:\n  /not /test 1   => %?=0\n  /not /test 0   => %?=1\n\nSee also: /help eval, /help test".to_string()
            )),
            "ismacro" => TfCommandResult::Success(Some(
                "/ismacro [<macro-options>]\n\nCommand form of the macro-existence test: takes the same option\ngrammar as /list and /purge (-i -I -m<style> -t -b -B -h -a -w -p -n ...)\nand sets %? to the sequence number of the LAST macro that matches every\ngiven option, or 0 if none do. No output.\n\nDistinct from the ismacro(name) FUNCTION (an exact-name-only check).\n\nExample: /ismacro -msimple -ib'^R'\n\nSee also: /help list, /help isvar".to_string()
            )),
            "isvar" => TfCommandResult::Success(Some(
                "/isvar <name>\n\nSets %? to 1 if <name> is set as a variable (local or global scope),\nelse 0. No output.\n\nExample: /isvar HOME".to_string()
            )),
            "features" => TfCommandResult::Success(Some(
                "/features [<name>]\n\nWith no argument, prints Clay's optional-feature list, each prefixed\n+ (enabled) or - (disabled). With <name>, sets %? to 1/0 and prints\nnothing.\n\nExample:\n  /features\n  /features ssl".to_string()
            )),
            "restrict" => TfCommandResult::Success(Some(
                "/restrict [SHELL|FILE|WORLD]\n\nWith no argument, reports the current restriction level. With an\nargument, RAISES the level - it can never be lowered again.\n\n  SHELL  Disables /sh, /sys, /quote !...\n  FILE   Implies SHELL. Disables /load, /require, /save, /lcd, /cd,\n         /log (opening a file), /quote '...\n  WORLD  Implies FILE. Disables /addworld and the arbitrary\n         \"<host> <port>\" form of /world.\n\nExample: /restrict shell".to_string()
            )),
            "core" => TfCommandResult::Success(Some(
                "/core\n\nNot supported in Clay - real tf uses this to dump core on a fatal\nsignal for debugging its own C implementation.".to_string()
            )),
            "sys" => TfCommandResult::Success(Some(
                "/sys <command>\n\nRun <command> via the shell, echo every stdout/stderr line, and set\n%? to the command's real process exit status (not a 0/1 boolean).\nHonours /restrict (SHELL and above refuse it).\n\nExample: /sys ls -la".to_string()
            )),
            "xtitle" => TfCommandResult::Success(Some(
                "/xtitle <text>\n\nPut <text> on the console's terminal tab or title bar, or, typed in the\nweb page or a GUI, on its browser tab or window. An SSH console leaves\nits terminal's title alone.".to_string()
            )),
            "more" => TfCommandResult::Success(Some(
                "/more [on|off|1|0]\n\nTurn Clay's more-mode (pause when the screen fills) on or off. With no\nargument, show whether it is on. Any other argument is an error.\n\nExample: /more on".to_string()
            )),
            "wrap" => TfCommandResult::Success(Some(
                "/wrap [on|off|<n>]\n\nA numeric argument sets Clay's own output hang-indent width\n(Settings::wrapspace, same as the wrapspace setting) and turns on the\nTF-visible %wrap variable. on/off only update %wrap - Clay has no\noutput-wrapping on/off toggle to apply them to.\n\nExample: /wrap 4".to_string()
            )),
            "first" => TfCommandResult::Success(Some(
                "/first <args...>\n\nPrint and return (%?) the first whitespace-separated word.\n\nSee also: /help rest, /help last, /help nth".to_string()
            )),
            "rest" => TfCommandResult::Success(Some(
                "/rest <args...>\n\nPrint and return (%?) every word after the first.\n\nSee also: /help first, /help last, /help nth".to_string()
            )),
            "last" => TfCommandResult::Success(Some(
                "/last <args...>\n\nPrint and return (%?) the last whitespace-separated word.\n\nSee also: /help first, /help rest, /help nth".to_string()
            )),
            "nth" => TfCommandResult::Success(Some(
                "/nth <n> <args...>\n\nPrint and return (%?) the <n>th word (1-based). A non-numeric or\nnon-positive <n>, or one past the end, gives \"\".\n\nExample: /nth 2 a b c   => b".to_string()
            )),
            "ver" => TfCommandResult::Success(Some(
                "/ver\n\nPrint and return (%?) Clay's bare version number.\n\nSee also: /help version".to_string()
            )),
            "man" => TfCommandResult::Success(Some(
                "/man <topic>\n\nSame as /help <topic>.".to_string()
            )),
            "nogag" => TfCommandResult::Success(Some(
                "/nogag [<pattern>]\n\nWith no argument, turns off the %gag flag (disabling all gag\nattributes) and prints \"Gags disabled.\". With <pattern>, removes a\ngag-attributed macro matching it (same as /untrig -ag <pattern>).\n\nSee also: /help gag, /help untrig".to_string()
            )),
            "true" => TfCommandResult::Success(Some(
                "/true\n\nA no-op that always sets %?=1. No output.".to_string()
            )),
            "false" => TfCommandResult::Success(Some(
                "/false\n\nA no-op that always sets %?=0. No output.".to_string()
            )),
            ":" => TfCommandResult::Success(Some(
                "/:\n\nThe null command: a no-op that always sets %?=1. No output.".to_string()
            )),
            "limit" => TfCommandResult::Success(Some(
                "/limit [-v] [-a] [-m<style>] [<pattern>]\n\nOpen the F4 filter popup, showing only lines matching <pattern>,\nin the interface it was typed in (see /help unlimit, /help relimit).\n\n  -v         show only lines that DON'T match <pattern>\n  -a         show only lines that have attributes\n  -m<style>  simple, glob or regexp instead of %matching's default\n\nWith no options or pattern, %? is 1 if a limit is in effect, 0 if not.\n\nExample: /limit -v error".to_string()
            )),
            "unlimit" => TfCommandResult::Success(Some(
                "/unlimit\n\nClose the F4 filter popup opened by /limit, in the interface it was\ntyped in.\n\nSee also: /help limit, /help relimit".to_string()
            )),
            "relimit" => TfCommandResult::Success(Some(
                "/relimit\n\nRe-apply the most recently applied /limit, in the interface it was\ntyped in.\n\nSee also: /help limit, /help unlimit".to_string()
            )),
            "status_add" | "status_rm" | "status_edit" | "status_defaults" | "status_save"
            | "status_restore" | "clock" | "status" | "status line" => TfCommandResult::Success(Some(
                r#"TF's status line: rows of fields, each name[:width[:attributes]].
Clay draws its own bar until a script changes the status line (any of these
commands, or setting a status_* variable); from then on it draws TF's, in
every interface. %status_height says how many rows there are.

  /status_add [-r<N>] [-A[<field>]] [-B[<field>]] [-s<N>] [-x] [-c] <field>...
              add fields to row N (0): after <field> or at the end (-A),
              before <field> or at the start (-B), -s<N> spaces from it,
              -x only if not there already, -c after clearing the row
  /status_rm [-r<N>] <name>      remove a field (and a pad beside it)
  /status_edit [-r<N>] <field>   change a field's width or attributes
  /status_defaults               TF's fields and formats for row 0
  /status_save <name>, /status_restore <name>   keep and bring back row 0
  /clock [on|off|<format>]       the @clock field, formatted by %clock_format
  status_fields([<row>])         a row's fields

Fields: "" (padding, :<width>), @more @world @read @active @log @mail @clock
(shown by the expression in %status_int_<name>), a variable (shown by
%status_var_<name>, else its value), or a "literal". One field may have no
width: it takes what the others leave; a negative width right-justifies.
%status_pad fills fields out; %status_attr colors the whole line. Unset, the
look of Settings > Separator Style decides: Clay draws the fields with spaces
between them on the bar's colour, TinyFugue with _ on the terminal
background. Changing that setting from TinyFugue back to Clay puts the status
line back to Clay's (TF's layout and the status_* variables reset).

Example: /status_add -A@world hp:4"#.to_string()
            )),
            "prompt" => TfCommandResult::Success(Some(
                "/prompt [-a<attrs>] [-p] <text>\nprompt(<text>)\n\nMake <text> the current world's prompt (shown in the input area),\nreplacing the one it has. -a<attrs> shows it in those attributes; -p\napplies \"@{<attr>}\" codes within <text>. %? (or the function's\nvalue) is 1, or 0 when there is no world.\n\nMost useful from a PROMPT hook, which takes the prompt over:\n  /def -h\"PROMPT *> \" catch_prompt = /test prompt({*})".to_string()
            )),
            "suspend" => TfCommandResult::Success(Some(
                "/suspend\n\nSuspend Clay, as ^Z does, if the shell it runs under has job control;\nits fg brings Clay back, redrawn. Clay's console, or an SSH or\nremote console (which suspends itself, not the server).".to_string()
            )),
            "dokey" => TfCommandResult::Success(Some(
                "/dokey keyname\n\nSimulate pressing a named edit key. Sets %? to TF's documented\nreturn value where that's cheap to compute (movement/deletion: new\ncursor position; otherwise 1).\n\nKey names:\n  BSPC/BACKSPACE     - Backspace\n  BWORD              - Delete previous word\n  DLINE/DELINE       - Delete entire line\n  REFRESH/REDRAW     - Redraw screen\n  LNEXT              - Treat the next key literally\n  UP                 - Cursor up (no history fallback - that's the key's job)\n  DOWN               - Cursor down (no history fallback)\n  LEFT/RIGHT         - Move cursor\n  HOME/END           - Start/end of line\n  NEWLINE/ENTER      - Submit input\n  RECALLB            - Previous history entry\n  RECALLF            - Next history entry\n  RECALLBEG          - First history entry\n  RECALLEND          - Last history entry\n  SEARCHB/SEARCHF    - Search history backward/forward\n  SOCKETB/SOCKETF    - Previous/next world\n  DWORD              - Delete next word\n  DCH/DELETE         - Delete character under cursor\n  CLEAR              - Clear the output view (scrollback refills it)\n  WLEFT/WRIGHT       - Word left/right\n  DEOL               - Delete to end of line\n  PAUSE              - Pause output\n  PAGE/PGDN          - Page forward\n  PAGEBACK/PGUP/PAGEUP - Page backward\n  HPAGE              - Half page forward\n  HPAGEBACK          - Half page backward\n  LINE               - Scroll forward one line\n  LINEBACK           - Scroll backward one line\n  FLUSH              - Jump to end, releasing all pending output\n  SELFLUSH           - Show highlighted pending lines, then jump to end".to_string()
            )),
            "histsize" => TfCommandResult::Success(Some(
                "/histsize [-lig] [-w[<world>]] [<size>]\n\nIn TF, the capacity of a history: -g global (the default), -l local,\n-i input, -w<world> a world's (bare -w: the current one). Clay's\nhistories have no capacity - it keeps a world's whole output (archived\nin scrollback.db) and the whole input history - so /histsize says so,\nand a <size> changes nothing but %{histsize} (%? is 0, TF's failure).".to_string()
            )),
            "localecho" => TfCommandResult::Success(Some(
                "/localecho [on|off]\n\nWith no argument, %? is 1 if the current world's input is echoed\nlocally, 0 if the server echoes it (it negotiated telnet ECHO, as for a\npassword). ON asks the server to stop echoing (DONT ECHO), OFF asks it to\necho (DO ECHO); the change happens when it agrees. %? is 0 for a world\nthat isn't connected or doesn't speak telnet. Meant for library hooks\n(the telnet world type's), not for typing.".to_string()
            )),
            "sub" => TfCommandResult::Success(Some(
                "/sub [off|on|full]\n\nGet or set the substitution mode.\n  off  - No variable substitution\n  on   - Normal substitution (default)\n  full - Full substitution".to_string()
            )),
            "replace" => TfCommandResult::Success(Some(
                "/replace old new string\n\nReplace all occurrences of 'old' with 'new' in string.\nEchoes the result.\n\nFunction form: $[replace(old, new, str [,count])]\n(TF argument order - note this is a behavior change from Clay's\nprevious (str, old, new) function argument order; the /replace\ncommand's own argument order is unchanged.)\n\nExample: /replace foo bar \"foo and foo\"  => \"bar and bar\"".to_string()
            )),
            "tr" => TfCommandResult::Success(Some(
                "/tr domain range string\n\nTranslate characters: each character in 'domain' is replaced\nby the corresponding character in 'range'.\n\nFunction form: $[tr(domain, range, string)]\n\nExample: /tr abc ABC \"a big cat\"  => \"A Big CAt\"\n\nClay's translation into another language is /translate.".to_string()
            )),
            "trig" => TfCommandResult::Success(Some(
                "/trig pattern = body\n\nCreate an unnamed trigger (glob mode).\nEquivalent to: /def -t\"pattern\" = body\n\nSee also: /trigp, /trigc, /trigpc, /untrig".to_string()
            )),
            "trigp" => TfCommandResult::Success(Some(
                "/trigp priority pattern = body\n\nCreate a trigger with specified priority.\nEquivalent to: /def -p<pri> -t\"pattern\" = body".to_string()
            )),
            "trigc" => TfCommandResult::Success(Some(
                "/trigc chance pattern = body\n\nCreate a trigger with specified probability (0.0-1.0).\nEquivalent to: /def -c<chance> -t\"pattern\" = body".to_string()
            )),
            "trigpc" => TfCommandResult::Success(Some(
                "/trigpc priority chance pattern = body\n\nCreate a trigger with both priority and probability.\nEquivalent to: /def -p<pri> -c<chance> -t\"pattern\" = body".to_string()
            )),
            "untrig" => TfCommandResult::Success(Some(
                "/untrig [-a attrs] pattern\n\nRemove triggers matching the given pattern.\n\nExample: /untrig * says *".to_string()
            )),
            "unworld" => TfCommandResult::Success(Some(
                "/unworld <name>...\n\nRemove the definition of each named world. Each name is processed\nindependently - a missing name doesn't stop the rest. Silent on\nsuccess. Clay never removes its last remaining world.\n\nExample: /unworld OldMud1 OldMud2".to_string()
            )),
            "watchdog" => TfCommandResult::Success(Some(
                "/watchdog [-w<world>] [off|on|n1 [n2]]\n\nSuppress duplicate lines from the MUD.\nIf a line has appeared n1 times in the last n2 lines, it is gagged.\n\nDefaults: n1=2 (threshold), n2=5 (window size)\n\n  -w<world>   Apply only to the named world. Per-world settings\n              take precedence over the global setting.\n\nExamples:\n  /watchdog on          - Enable globally with defaults\n  /watchdog 3 10        - Gag after 3 repeats in last 10 lines\n  /watchdog off         - Disable globally\n  /watchdog             - Show global settings\n  /watchdog -wMyMUD on  - Enable only on world MyMUD\n  /watchdog -wMyMUD 3 10 - Per-world threshold/window\n  /watchdog -wMyMUD off - Disable only on world MyMUD\n  /watchdog -wMyMUD     - Show settings for world MyMUD".to_string()
            )),
            "watchname" => TfCommandResult::Success(Some(
                "/watchname [off|on|n1 [n2]]\n\nSuppress spam from repeated character names.\nIf the first word of a line has appeared as the first word\nof n1 of the last n2 lines, the line is gagged.\n\nDefaults: n1=4 (threshold), n2=5 (window size)\n\nExamples:\n  /watchname on      - Enable with defaults\n  /watchname 3 8     - Gag after name appears 3 times in last 8 lines\n  /watchname off     - Disable".to_string()
            )),
            "unset" => TfCommandResult::Success(Some(
                "/unset name\n\nRemove a global variable.\n\nExample: /unset foo".to_string()
            )),
            "let" => TfCommandResult::Success(Some(
                "/let name=value\n\nSet a local variable in the current scope.\nLocal variables shadow globals and are removed when\nthe macro finishes executing.\n\nExamples:\n  /let x=hello\n  /let count=0".to_string()
            )),
            "setenv" => TfCommandResult::Success(Some(
                "/setenv name [value]\n\nSet or export a variable to the shell environment.\nIf value is given, sets the variable first.\nThe variable becomes available to /sh and child processes.\n\nExample: /setenv TERM vt100".to_string()
            )),
            "listvar" => TfCommandResult::Success(Some(
                "/listvar [-m<matching>] [-gxsv] [<name> [<value>]]\n\nList variables whose name (and, if given, value) match <name> and\n<value>, sorted by name. Default output (and -g/-x) is reloadable\n\"/set NAME=value\" / \"/setenv NAME=value\" text. Silent when nothing\nmatches.\n\nOptions:\n  -m<matching>  Matching style for <name>/<value> (default %{matching})\n  -g            List only global (unexported) variables\n  -x            List only exported variables\n  -s            Short format: names only\n  -v            Values only\n\nExamples:\n  /listvar        - List all variables\n  /listvar foo*   - List variables starting with foo\n  /listvar -s foo* - Just the matching names".to_string()
            )),
            "eval" => TfCommandResult::Success(Some(
                "/eval [-s<level>] <text>\n\nPerform one more substitution pass on <text> (%vars, $[...], $(...), and\nthe %; command separator), then execute the result: a /-command runs\nthrough the usual macro-or-builtin lookup, anything else is sent to the\nworld.\n\n-s0   Skip the substitution pass - dispatch <text> exactly as given.\n\nExamples:\n  /set v=7\n  /eval /echo v=%v      - prints \"v=7\"\n  /set cmdtail=echo hi\n  /eval /%cmdtail        - prints \"hi\"\n  /eval -s0 /echo v=%v   - prints \"v=%v\" literally (no substitution)".to_string()
            )),
            "beep" => TfCommandResult::Success(Some(
                "/beep [<number>|ON|OFF]\n\nSound the terminal bell <number> times (default 3, capped at 100).\nON re-enables /beep after OFF; OFF makes /beep (and gag-triggered\nbeeps) do nothing until ON is used again - sets the \"beep\" variable.\n\nExamples:\n  /beep       - Three beeps\n  /beep 5     - Five beeps\n  /beep OFF   - Disable beeping\n  /beep ON    - Re-enable beeping".to_string()
            )),
            "quote" => TfCommandResult::Success(Some(
                r#"/quote [options] [<pre>] '"<file>"[<suf>]
/quote [options] [<pre>] `"<TF_cmd>"[<suf>]
/quote [options] [<pre>] !"<shell_cmd>"[<suf>]
/quote [options] [<pre>] #"<recall_args>"[<suf>]

Generates lines of text, one per line of a file, TF command, shell command or
/recall search, puts <pre> before and <suf> after each, then sends, echoes or
runs each one, as TF does. The double quotes (and <suf>) may be omitted: the
source then runs to the end of the line. To use one of '`!# in <pre>, put a
\ before it.

Sources:
  '<file>          The lines of a file
  `<TF_cmd>        The output of a TF command (expanded as a macro body
                   unless -s says otherwise)
  !<shell_cmd>     The output of a shell command, standard error included
  #<recall_args>   The output of /recall <recall_args>

Options:
  -d<disp>    What is done with each line: "send" (to the world - the default
              with no <pre>), "echo" (to the screen), or "exec" (run as a
              command, never expanded - the default when there is a <pre>)
  -w[<world>] The world the lines are sent to, or run for (bare -w: this one)
  -<time>     A line every <time> (seconds, H:M or H:M:S), the first one after
              that long; default %ptime (1 second). -0: all of them at once,
              just after this command
  -S          Synchronous: every line now, before the next command
  -P          A line each time a prompt arrives (also: %lpquote on)
  -i          (Clay) A background !<shell_cmd> reads the world's lines from the
              MUD on its standard input, one per line, while it runs: a helper
              program can read the game and answer it. Escape codes are removed
              unless -A.
  -s<sub>     Expand <TF_cmd> as %sub=<sub> would (off, on, full; default full)
  -A          Keep escape sequences in the lines (Clay; removed by default)

A background quote is a process (/ps, /kill) and %? is its pid. After -S, %?
is the shell command's exit status, the TF command's value, or 1 for a file
read (0 when it can't be).

Examples:
  /quote -S '"/etc/motd"         - Sends each line of /etc/motd, now
  /quote say '"/tmp/lines.txt"   - Runs "say <line>" for each line, 1 a second
  /quote think `"/version"       - Sends "think <version>"
  /quote -S -decho !ls           - Shows the output of ls
  /quote -S /_fgrep `"/echo x"   - Runs "/_fgrep x" once, synchronously
  /quote -0 :heard: #-wCave /2 *pages* - Sends the last 2 matching lines
  /quote -0 -i -wmud !~/bin/bot  - ~/bin/bot reads mud's lines and its
                                   answers are sent to mud"#.to_string()
            )),
            "recall" => TfCommandResult::Success(Some(
                r#"/recall [options] [#]range [pattern]

Search output history.

Options:
  -w[world]   Which world to search (default: current). Combines with any
              other option below, including -i (e.g. -i -wmud).
  -l          Search local (TF) output + input sent to the world
  -g          Search all worlds + local + input sent to the world
  -i          Search input sent to the world: everything sent as text, not
              just what you typed - also triggers/actions, TF hooks, and
              /repeat/quote batches. Combine with -w<world> to scope to one
              world (-i alone uses the current world).
  -D          Search long-term archive (~/.clay/scrollback.db)
  -t[format]  Show timestamps (default %m/%d/%y %H:%M:%S)
  -v          Invert match (show non-matching)
  -q          Quiet (set %? but don't display)
  -mtype      Match type: simple, glob (default), regexp
  -a<attrs>   Suppress the given attributes (comma-optional letters, /help
              attributes - e.g. -ag shows gagged lines; the display letters
              take a line's own attributes off). Clay adds -ao: a line a
              /substitute rewrote is matched and shown as the MUD sent it
              (without it, as it is shown). -ago does both.
  -An         Show n lines of context after each match
  -Bn         Show n lines of context before each match
  -Cn         Equivalent to -An -Bn
  #           Show line numbers (must come right before range)

When -A, -B, or -C is used, non-adjacent groups of matched+context lines are
separated by a "--" line, matching real tf.

Everything sent to a world as text input is captured invisibly - it never
appears in normal output. Press F2 (show tags) to see it inline, or use
/recall -i/-l/-g. This input is never written to the archive (the "Log Input"
setting writes typed input to the per-world log FILE only), so -D reaches it
through the in-memory half below.

-D searches the offline archive AND the in-memory buffer together, oldest
first, cut so the overlap between them isn't listed twice. Rows that came out
of the archive are marked with the same symbol Page Up scrollback uses; rows
still in memory keep the client-output symbol, as does Clay's own text
(e.g. "No matches").

A line is matched as it is shown: while F2 hides MUD tags, without its tag
(a channel's [Public:] or a MUSH's nospoof [name(#123)]), so a glob such as
"name says*" finds it; with F2 on, the tag is part of the line. -D matches
the archive the same way.

Range: N (last N), -N (Nth previous), N-M, N-

Examples:
  /recall 20                       - Last 20 lines
  /recall -i /def                  - Input sent to the world matching /def
  /recall -i *tell*                - Anything sent containing "tell"
  /recall -i -wmud *tell*          - Same, but only for world "mud"
  /recall -mregexp \d{3}-\d{4}     - Regex match
  /recall -D dragon                - Search archive for "dragon"
  /recall -D -wmud.example.com *   - All archived lines for a world"#.to_string()
            )),
            "gag" => TfCommandResult::Success(Some(
                "/gag [pattern [= response]]\n\nWith no args: turn gags on (sets %{gag} to 1).\nWith a pattern: create a trigger that suppresses matching lines,\nmatched in %{matching}'s style (glob by default), at priority %{gpri}.\nEquivalent to: /def -ag -t\"pattern\" [= response]\nGagged lines are still shown with F2.\n\nExample: /gag * has left the game.".to_string()
            )),
            "ungag" => TfCommandResult::Success(Some(
                "/ungag pattern\n\nRemove gag triggers matching the given pattern.\n\nExample: /ungag * has left the game.".to_string()
            )),
            "fg" => TfCommandResult::Success(Some(
                r#"/fg [-nsq<>l] [-c<N>] [<world>]

Switch to (foreground) a world. Without arguments, equivalent to
/connections.

Options:
  -<        Cycle to the previous connected world.
  ->        Cycle to the next connected world.
  -c<N>     Move N connected worlds forward (negative: backward) instead
            of one. If more than one of -c<N>/-</-> is given, the LAST
            one wins (matches real tf).
  -s        Suppress "world not found" instead of showing an error.
  -n        Accepted, not distinct: Clay's console always shows a
            world, so there is no "no world foreground" state to enter.
  -q, -l    Accepted, not distinct.

Examples:
  /fg MyMUD
  /fg ->
  /fg -c2 -<
  /fg -s SomeWorldThatMightNotExist"#.to_string()
            )),
            "chat" | "discord" | "slack" => chat_help(),
            "connect" => TfCommandResult::Success(Some(
                r#"/connect [-lqxbf] [<world>]
/connect [-lqxbf] <host> <port>

Open a connection to <world> - the first defined world if none is named.
Given a host and port instead, connect to a temporary world named
"(unnamed<N>)", which is removed once it is disconnected and no longer
in the foreground (it is never saved).

Typed (or run for the foreground world), the world is brought to the
foreground; run from a hook or trigger for a background world, it
connects in the background.

Options:
  -l    No automatic login.
  -q    Quiet login.
  -x    Use SSL for this connection.
  -b    Connect in the background.
  -f    Connect in the foreground.

Errors: "CONNECT: <name>: no such world",
        "CONNECT: socket to <name> already exists".

Clay's own command to attach to another Clay server is /server."#.to_string()
            )),
            "listworlds" => TfCommandResult::Success(Some(
                r#"/listworlds [-cus] [-m<style>] [-S<field>] [-T<type>] [<name>]

List defined worlds (connected or not), in TinyFugue's format. %? is
how many were listed.

Options:
  -s          Short form: world names only.
  -c          Command form: /test addworld(...) lines (includes
              passwords) - what /saveworld writes.
  -u          Include temporary worlds (/connect <host> <port>).
  -m<style>   Match <name> and <type> as simple, glob or regexp
              (default: %matching).
  -T<type>    Only worlds whose TF type matches (-T{} = untyped).
  -S<field>   Sort by name/type/host/port/character/- (default: name).
  <name>      Only worlds whose name matches.

Examples:
  /listworlds
  /listworlds -s
  /listworlds -c
  /listworlds -Sh Cave"#.to_string()
            )),
            "undef" => TfCommandResult::Success(Some(
                "/undef <name>...\n\nFor each <name> given, remove the macro with that exact name. Each name\nis processed independently - a missing name doesn't stop the rest.\nSilent on success; reports a diagnostic message per missing name.\n\nExample: /undef my_trigger other_macro".to_string()
            )),
            "undefn" => TfCommandResult::Success(Some(
                "/undefn number...\n\nRemove the macro(s) with the given sequence number(s) - see /list, or\nthe return value (%?) of the /def (or /edit) that created it. Silent on\nsuccess; a missing or invalid number reports its own diagnostic and the\nrest of the numbers are still processed.\n\nExample:\n  /def a = /echo a\n  /undefn %?".to_string()
            )),
            "undeft" => TfCommandResult::Success(Some(
                "/undeft pattern\n\nRemove all macros whose trigger matches the given pattern.\n\nExample: /undeft * tells you *".to_string()
            )),
            "list" => TfCommandResult::Success(Some(
r##"/list [-s] [-S] [-i|-I] [-m<style>] [-t[pat]] [-b[pat]] [-B[pat]] [-E[pat]]
      [-T[pat]] [-h[<event>[ <pattern>]]] [-a<attrs>] [-w[world]] [-p<pri>]
      [-n<shots>] [-F] [-P] [-q] [-] [<name>] [= <body>]

List macros having ALL the specified options. Omitted options are "don't
care". With no arguments, lists all non-invisible macros.

  -s          Short format: one "N: name" line per macro.
  -S          Sort macros by name.
  -m<style>   Matching style (simple/glob/regexp) for the pattern options
              below and for <name>/<body>. Default: %{matching}, or glob.
  -t[pat]     Has a trigger [matching pat]. "-t{}" (glob) or "-t^$" (regexp)
              selects macros with NO trigger.
  -b[pat]     Has a key binding [matching pat]; "-b{}"/"-b^$" = no binding.
  -B[pat]     Has a named-key binding [matching pat] (see -b).
  -E[pat]     Has a condition (-E) [matching pat].
  -T[pat]     Has a world-type restriction (-T) [matching pat].
  -h[event[ pattern]]
              "-h" alone = has any hook; "-h0" = no hook; "-hEVENT" = that
              hook event.
  -a<attrs>   Has one or more of the given display attributes.
  -w[world]   Restricted to a world [matching world].
  -p<pri>     Priority equals <pri>.
  -n<shots>   Shot count equals <shots> (0 = permanent).
  -F          Fall-through is set.
  -P          Partial-hilite (-P) is set.
  -q          Quiet (-q) is set.
  -           End option parsing (so <name> may itself start with "-").
  <name>      Pattern macro names must match; "#pattern" matches against
              macro numbers instead. "{}"/"^$" matches nameless macros.
  = <body>    Pattern macro bodies must match.

Examples:
  /list -mregexp -t -aurh ^foo    - triggered macros named foo* with any
                                     of underline/reverse/hilite
  /list -s -i ~alias_*            - short-format listing incl. invisible"##.to_string()
            )),
            "listdef" => TfCommandResult::Success(Some(
                "/listdef [<macro-options>] [<name>] [= <body>]\n\nThe same as /list with the same arguments (TinyFugue's standard library\ndefines it as `/list %*`). See /help list for the options.\n\nExamples:\n  /listdef            - every non-invisible macro\n  /listdef -s foo*    - short listing of the macros named foo*".to_string()
            )),
            "purge" => TfCommandResult::Success(Some(
r##"/purge [<macro-options>] [<name>] [= <body>]

Remove all macros matching the given filter - same <macro-options> as
/list (see "/help list"), except /purge never takes -s/-S. Invisible
macros are not purged unless -i/-I is given. With no arguments, removes
every non-invisible macro.

Examples:
  /purge drop                     - remove only the macro named "drop"
  /purge -mglob a*                - remove macros whose name matches a*
  /purge -I ~alias_call_*         - remove only matching invisible macros"##.to_string()
            )),
            "unbind" => TfCommandResult::Success(Some(
                "/unbind key\n\nRemove a key binding.\nKey names: F1-F12, ^A-^Z (Ctrl), @a-@z (Alt)\n\nExample: /unbind F5".to_string()
            )),
            "unhook" => TfCommandResult::Success(Some(
                "/unhook event [pattern]\n\nRemove hooked macros. Without pattern: removes every macro hooked to\nevent, regardless of its own pattern. With pattern: removes only the\nmacro whose own -h pattern is exactly this string (compared literally,\nnot matched against it) - see /help hooks.\n\nExamples:\n  /unhook CONNECT\n  /unhook SEND greet*".to_string()
            )),
            "save" => TfCommandResult::Success(Some(
                "/save [-a] <file> [<list-options>]\n\nSave macros matching <list-options> (same grammar as /list - see\n/help list) to <file>, one per line in reloadable /def form. Invisible\nmacros are excluded unless -i is given. -a appends; otherwise <file> is\noverwritten. The saved file can be loaded later with /load.\n\nExamples:\n  /save ~/.tf/macros.tf              - save every non-invisible macro\n  /save -a ~/.tf/macros.tf ~alias_*  - append only macros matching a pattern".to_string()
            )),
            "lcd" => TfCommandResult::Success(Some(
                "/lcd [<dir>]\n/cd [<dir>]\n/pwd\n\n/lcd and /cd change the local working directory (affects /sh, /load,\nand file operations). With no <dir>, /lcd reports the current\ndirectory; /cd instead defaults to $HOME. /pwd always reports the\ncurrent directory.\n\nExamples:\n  /lcd ~/tf-scripts\n  /lcd            - show the current directory\n  /cd             - change to $HOME".to_string()
            )),
            "log" => TfCommandResult::Success(Some(
                "/log [-w[<world>]] [-i] [-l] [-g] [OFF|ON|<file>]\n\nStart, stop, or list per-world output logging.\n\nOptions:\n  -w<world>   Act on <world> (attached, no space; bare -w = current world)\n  -i          Also toggle the global \"log input\" setting\n  -l          Accepted; Clay's log already includes local (client) output\n  -g          Accepted; Clay logs per-world, not one combined stream\n\nArguments:\n  ON          Resume the target's normal log file\n  <file>      Log the target to this exact file instead\n  OFF         Stop logging the target\n  (none)      With a -wilg option: same as ON. Otherwise: list every\n              world that is currently logging.\n\nExamples:\n  /log                - List every world currently logging\n  /log ON             - Start logging the current world\n  /log ~/mud.log      - Log the current world to this file\n  /log -wOtherMUD OFF - Stop logging a different world\n  /log -i             - Start logging the current world, plus typed input".to_string()
            )),
            "sh" => TfCommandResult::Success(Some(
                "/sh [-q] [<command>]\n\nRun <command> with /bin/sh on the terminal, as TF does: Clay's screen is\nput away, the command runs, and the screen comes back (after a keypress,\nwhen %{shpause} is on). %? is the exit status, or -1 if it didn't exit\nnormally. Variables from the environment or /setenv are passed to it.\n^C and ^\\ reach only the command.\n\nOnly Clay's own console has a terminal to lend. From a web, GUI or\nremote-console client, or a Clay without a console (-D, the GUI), the\ncommand runs in the background instead and its output is shown when it\nfinishes.\n\nWith no <command>, /sh is /shell: the world named \"shell\", a terminal in\nevery interface (/help shell). Only a Clay built without shell worlds\nruns TF's interactive %{SHELL} on the console instead.\n\n-q leaves out the SHELL hook and TF's \"% Executing command: <command>\"\nline. For TF's /psh, /require psh.tf.\n\nExample: /sh ls -la".to_string()
            )),
            "time" => TfCommandResult::Success(Some(
                "/time [<format>]\n/time /command\n\nWithout a /command argument, print the current time formatted by\n<format> (ftime()-style conversions: %Y %m %d %H %M %S %a %A %b %B ...);\nwithout <format>, uses %{time_format} (default \"%H:%M\"). Sets %? to the\nformatted string.\n\nWith a \"/command\" argument (Clay's own kept extension - see /runtime for\nTF's own real=/cpu= timing report), run <command> and report how long it\ntook.\n\nExamples:\n  /time\n  /time %Y-%m-%d\n  /time /load big_script.tf".to_string()
            )),
            "runtime" => TfCommandResult::Success(Some(
                "/runtime <command>\n\nRun <command>, then print \"real=<secs> cpu=<secs>\" - the wall-clock and\nCPU time it took. <command>'s own output (if any) is shown first.\n\nExample:\n  /runtime /load big_script.tf".to_string()
            )),
            "shift" => TfCommandResult::Success(Some(
                "/shift [<n>]\n\nShift positional parameters left by <n> (default 1): %(n+1)...%# become\n%1...%(#-n). <n> is clamped to the argument count rather than erroring.\nUsed inside macros to iterate through arguments.\n\nExample:\n  /def showargs = /while ({1} !~ \"\") /echo %1%; /shift%; /done".to_string()
            )),
            "trigger" => TfCommandResult::Success(Some(
                "/trigger [-ln] [-g] [-w[<world>]] [-h[<event>]] [-d] <text>\n\nRun <text> through the trigger matcher exactly as if it had arrived from\na world (or, with -h, as if a hook event had fired with <text> as its\nargument) - the same priority/fall-through/one-shot/gag rules a real line\nwould get. Returns the number of non-quiet macros that fired.\n\n-g          Match only global triggers (not restricted to a world).\n-w[world]   Match triggers for [world], or the current world if omitted.\n            Neither -g nor -w given: both are matched (TF's default).\n-n          Don't execute - list which macros would match.\n-l          Like -n, but list each macro in full (as /list would).\n-h<event>   Match hooks for <event> instead of line triggers - <text> is\n            the hook's own argument text. See /help hooks.\n-d          Delete every macro whose trigger matches <text> (Clay extra).\n\nExamples:\n  /def -t\"hello*\" greet = /echo hi %1\n  /trigger hello world         - prints \"hi hello\"\n  /trigger -n You are hungry   - lists matches without running them\n  /trigger -hCONNECT somehost\n  /trigger -hSEND greet bob".to_string()
            )),
            "input" => TfCommandResult::Success(Some(
                "/input text\n\nInsert text into the input buffer at the cursor position.\n\nFunction form: $[input(text)]\n\nExample: /input say hello".to_string()
            )),
            "grab" => TfCommandResult::Success(Some(
                "/grab <text>\n\nPut <text> into the input buffer. Any text already in the input\nbuffer is discarded first (unlike /input, which inserts without\ndiscarding).\n\nExample:\n  /def reedit = /grab /edit %1 = $%1".to_string()
            )),
            "substitute" => TfCommandResult::Success(Some(
                "/substitute [-a<attrs>] [-p] text\n\nReplace the current trigger line with different text.\nOnly works inside a trigger body. The line keeps its place, and\nwhat the MUD sent is kept with it: F2 shows that instead, and\n/recall -ao searches it. (In a Clay action's command, /substitute\nis applied to the matched line the same way, $0-$9 keeping their\ncolours.)\n\nOptions:\n  -a<attrs>  Give text the named display attributes\n  -p         Interpret \"@{attr}\" sequences inline, as in /echo\n\nFunction form: $[substitute(text [,attrs [,inline]])]\n\nExample:\n  /def -t\"* says *\" colorize = /substitute [%1] %2".to_string()
            )),
            "cat" | "paste" => TfCommandResult::Success(Some(
                "/cat and /paste are not supported in Clay.\nUse bracketed paste instead (paste normally into the input area).".to_string()
            )),
            "purgeworld" | "saveworld" | "loadworld" => TfCommandResult::Success(Some(
                "/saveworld [-a] [<file>]\n  Write every world definition to <file> (default ~/tiny.world)\n  as /test addworld(...) lines; -a appends. The file holds passwords\n  and is written readable by you only.\n\n/loadworld [<file>]\n  Read world definitions back (a /load of the file).\n\n/purgeworld [-m<style>] [-T<type>] [<name>]\n  Remove the world definitions matching <name> and <type> (all of\n  them when neither is given) - Clay's saved worlds included.".to_string()
            )),
            "telnet" | "finger" => TfCommandResult::Success(Some(
                "/telnet and /finger are not implemented.\nUse /sh to run system commands instead.\n\nExample: /sh telnet host port".to_string()
            )),
            "getfile" | "putfile" => TfCommandResult::Success(Some(
                "/getfile and /putfile are not implemented.\nFile transfer protocols are not supported.".to_string()
            )),
            "liststreams" => TfCommandResult::Success(Some(
                "/liststreams\n\nList active streams. Not implemented in Clay.".to_string()
            )),
            "changes" => TfCommandResult::Success(Some(
                "/changes\n\nShow TF changelog. Not implemented in Clay.\nUse /version for version info.".to_string()
            )),
            "tick" => TfCommandResult::Success(Some(
                "/tick\n\nTick timer (for MUD combat rounds). Not implemented in Clay.\nUse /repeat for periodic timers instead.".to_string()
            )),
            "recordline" => TfCommandResult::Success(Some(
                "/recordline [-lig] [-w[<world>]] [-t<time>] [-a<attrs>] [-p] [--] <text>\n\nRecord <text> into a history without displaying or logging it:\n/recall finds it there.\n\nOptions:\n  -w[<world>] <world>'s history (bare -w: the current world)\n  -l          local history (Clay's own output)\n  -g          global history (the default)\n  -i          input history (also the console's Up/Down history)\n  -t<time>    record it with this time (seconds, as /recall -t@ shows)\n  -a<attrs>   with these display attributes\n  -p          interpret \"@{attr}\" sequences inline\n\nExample:\n  /recordline -i look".to_string()
            )),
            "edit" => TfCommandResult::Success(Some(
                r#"/edit [options] name [= body]

Edit an existing macro. The macro is found by name, or:
  #num       Find by sequence number (from /list)
  $pattern   Find by trigger pattern

Options are the same as /def. Only specified options are
changed; unspecified options remain from the original.

Body is only changed if "=" is present. Use "=" alone
to clear the body.

Examples:
  /edit -c0 greet           - Set probability to 0%
  /edit -p5 greet           - Change priority to 5
  /edit #42 = new body      - Edit macro #42's body
  /edit $"* says *" -ag     - Add gag to trigger

See also: /def, /list, /undef"#.to_string()
            )),
            _ => {
                // Clay's own topics, then TinyFugue's help file, as TF would answer.
                if let Some(lines) = crate::popup::definitions::help::get_topic_help(topic.as_str()) {
                    TfCommandResult::Success(Some(lines.join("\n")))
                } else if let Some(text) = super::help::lookup(engine, args) {
                    TfCommandResult::Success(Some(text))
                } else {
                    TfCommandResult::Success(Some(format!("% Help on subject {} not found.", args.trim())))
                }
            }
        }
    }
}

/// /version - Show version info
fn cmd_version() -> TfCommandResult {
    TfCommandResult::Success(Some(crate::get_version_string()))
}

/// /expr expression - Evaluate expression and display result
fn cmd_expr(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /expr expression".to_string());
    }

    match super::expressions::evaluate(engine, args) {
        Ok(value) => {
            // Job 15: also set %? (verified directly against real tf: "/expr 1+2"
            // prints "3" AND leaves %?="3" - Clay used to only print it).
            engine.set_global("?", value.clone());
            TfCommandResult::Success(Some(value.to_string_value()))
        }
        Err(e) => TfCommandResult::Error(format!("Expression error: {}", e)),
    }
}

/// /eval [-s<level>] <text> - TF's "one more substitution pass, then execute"
/// (finding B; `/help eval`, verified against real tf 5.0 beta 8): `<text>`
/// arrives here completely raw (`execute_tf_command`'s `is_eval_command`
/// exemption - see its own doc comment) and this does the substitution pass
/// itself, rather than the old pass-through that just dispatched whatever the
/// generic top-level substitution had already produced.
///
/// `-s<level>` (default 1, TF's own default is "full") is accepted but
/// simplified to a boolean rather than TF's real off(0)/on(1)/full(2)
/// three-way `%sub` flag (`/help sub`) - the only value any real script in
/// this corpus ever passes is `-s0` (TF's stdlib `/runtime` and its own
/// `/help eval` example both use exactly that, meaning "don't substitute,
/// just dispatch"), so `level == 0` skips the substitution pass entirely and
/// anything else does the ordinary full pass. `-s1`/`-s2`/... are accepted
/// syntactically but all behave like the default.
///
/// After substitution, the result is executed as a genuine command line
/// (`execute_command_substituted` - a `/`-command dispatches through the same
/// macro-or-builtin lookup a typed command would, never re-substituted a
/// second time) or, if it doesn't start with `/`, sent to the MUD - exactly
/// TF's own "goes through substitution, and is executed" description of
/// `eval()`/`/eval`.
fn cmd_eval(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let (level, text) = match parse_eval_level(engine, args) {
        Ok(found) => found,
        Err(error) => return *error,
    };
    let text = text.trim();
    if text.is_empty() {
        return TfCommandResult::Success(None);
    }

    // TF evaluates the text "as a macro body" (`/help eval`): split into commands at %;
    // and %| (pipes), each substituted as it runs - a /while's body once per iteration,
    // not once up front - in the current scope (see macros::run_list).
    macros::run_list(engine, text, level != 0)
}

/// /not [-s<level>] <command> - finding 13: run <command> as a command (identical
/// substitution/dispatch to `cmd_eval` above, including the shared `-s<level>` option -
/// `/help eval`: "Command usage: /EVAL [-s<level>] <text> / /NOT [-s<level>] <text>")
/// and set %? to the LOGICAL NEGATION of whatever the command left there (`/help eval`:
/// "the return value of /not is the logical negation of return value of the last
/// command in <text>"). Clay used to treat the argument as a bare EXPRESSION, which
/// made e.g. "/not /test 1" fail outright ("Unexpected token: Slash") instead of
/// running /test and negating its result.
///
/// Lives here (not builtins.rs, where every other Tier-1 command is) because it needs
/// `execute_command_substituted` and `parse_eval_level`, both private to this module -
/// same reason `cmd_eval` itself is here. An `Error` result is passed through as-is,
/// without touching %? - there's no legitimate return value to negate in that case.
fn cmd_not(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let (level, text) = match parse_eval_level(engine, args) {
        Ok(found) => found,
        Err(error) => return *error,
    };
    let text = text.trim();
    if text.is_empty() {
        return TfCommandResult::Error("Usage: /not [-s<level>] <command>".to_string());
    }

    let substituted = if level == 0 {
        text.to_string()
    } else {
        super::variables::substitute_commands(engine, text)
    };
    let substituted = substituted.trim();
    if substituted.is_empty() {
        return TfCommandResult::Error("Usage: /not [-s<level>] <command>".to_string());
    }

    let result = if substituted.starts_with('/') {
        execute_command_substituted(engine, substituted)
    } else {
        // A "simple command" (plain text sent to the world) - real tf's own condition
        // rule for this shape is "true iff there is a current socket"
        // (`control_flow::execute_condition_command` already implements the same rule
        // for "/if <text>%; /then" - mirrored here rather than shared, since that
        // function returns a `(TfValue, TfCommandResult)` pair this call site doesn't
        // need). Approximated as "always sent successfully" since this engine has no
        // socket-connectivity state of its own to consult.
        engine.set_global("?", TfValue::Integer(1));
        TfCommandResult::SendToMud(substituted.to_string())
    };

    if !matches!(result, TfCommandResult::Error(_)) {
        let current = engine.get_var("?").map(|v| v.to_bool()).unwrap_or(false);
        engine.set_global("?", TfValue::Integer(if current { 0 } else { 1 }));
    }

    result
}

/// Parse `/eval`'s (and `/not`'s, which shares the same option) leading
/// `-s<level>` option: `"-s0 %{*}"` -> `(0, "%{*}")`; `"/echo hi"` (no flag)
/// -> `(1, "/echo hi")`. The options are read as tf's getopts reads them (`--` ends
/// them), and the level is one of tf's (off/on/full or 0-2): another option or level is
/// tf's error, named EVAL for `/not` too as tf names it (user request 2026-12-10; `-z hi`
/// used to be run, and so sent to the MUD).
fn parse_eval_level<'a>(engine: &mut TfEngine, args: &'a str) -> Result<(u32, &'a str), Box<TfCommandResult>> {
    let trimmed = args.trim_start();
    let (opts, at) = builtins::scan_options(trimmed, "s:")
        .map_err(|opt| Box::new(builtins::invalid_option(engine, "EVAL", opt, "-s<string>")))?;
    let mut level = 1;
    for (_, value) in opts {
        level = match value.to_ascii_lowercase().as_str() {
            "0" | "off" => 0,
            "1" | "on" => 1,
            "2" | "full" => 2,
            _ => return Err(Box::new(builtins::invalid_enum_value("EVAL", 's', &value, &["off", "on", "full"]))),
        };
    }
    Ok((level, &trimmed[at..]))
}

/// /test expression - Evaluate expression and return its value, setting %?
///
/// Evaluates the expression and returns its value (any type).
/// Also sets the special variable %? to the result.
/// Useful for evaluating expressions for side effects.
///
/// Examples:
///   /test 2 + 2           -> returns 4, sets %? to 4
///   /test strlen("hello") -> returns 5, sets %? to 5
///   /test regmatch("foo(.*)", "foobar") -> sets %P1 to "bar"
fn cmd_test(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /test expression".to_string());
    }

    match super::expressions::evaluate(engine, args) {
        Ok(value) => {
            // Set the special %? variable to the result
            engine.set_global("?", value.clone());
            // /test is silent - it only sets %?, doesn't produce output
            TfCommandResult::Success(None)
        }
        Err(e) => TfCommandResult::Error(format!("Expression error: {}", e)),
    }
}

/// Check if a variable name is valid (starts with letter, contains only alphanumeric and underscore)
fn is_valid_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' => {
            chars.all(|c| c.is_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

// =============================================================================
// Control Flow Commands
// =============================================================================

/// /if (condition) [command] - Conditional execution
fn cmd_if(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    // Check if this is a complete inline block (from macro execution, or a
    // single physical line using TF's "%;" command separator - finding C.3).
    // A macro body's control-flow block already arrives with real newlines
    // (macros::split_body_preserving_control_flow); a single-line /if using
    // "%;" (with or without a space before the following keyword - both must
    // behave the same) is normalised to the same newline-joined form here so
    // both share the one inline-block executor below instead of the
    // whitespace-sensitive single-line heuristic mishandling one of them.
    let normalized = control_flow::normalize_percent_semi_to_lines(args);
    let if_args_lower = normalized.to_lowercase();
    if normalized.contains('\n') && if_args_lower.contains("/endif") {
        // Reconstruct the full block by prepending "/if "
        let full_block = format!("/if {}", normalized);
        let results = control_flow::execute_inline_if_block(engine, &full_block);
        return aggregate_inline_results(engine, results);
    }

    // Check for single-line form: /if (condition) command
    if let Some((condition, command)) = control_flow::parse_single_line_if(args) {
        return control_flow::execute_single_if(engine, &condition, &command);
    }

    // TF's command-form condition ("/if /command%; /then ..." - finding
    // C.8/P1.8) always needs an explicit /then on the same logical line
    // (joined above via "%;" or a macro body's own newlines, same as
    // /endif above) - real TF has no bare "/if /cmd body" shorthand the
    // way the parenthesized form does. If we get here, that didn't happen
    // (missing /then, missing /endif, or some other malformed shape), so
    // give a clear, TF-specific error instead of the generic "must be
    // enclosed in parentheses" below - and, like that Err arm, never touch
    // engine.control_state, so a forgotten /then can't leave the engine
    // stuck in an unterminated /if.
    if control_flow::is_command_form_condition(args) {
        return TfCommandResult::Error(
            "/if command-form condition (\"/if /command%; /then ...\") requires /then".to_string()
        );
    }

    // Multi-line form: /if (condition)
    match control_flow::parse_condition(args) {
        Ok(condition) => {
            engine.control_state = ControlState::If(IfState::new(condition));
            TfCommandResult::Success(None)
        }
        Err(e) => TfCommandResult::Error(e),
    }
}

/// Aggregate results from inline control flow execution
fn aggregate_inline_results(engine: &mut super::TfEngine, results: Vec<TfCommandResult>) -> TfCommandResult {
    // Emits each result's effects in order (sends included - inline control flow
    // (while/for/if) must not silently drop them) and returns any control result.
    aggregate_results_with_engine(engine, results)
}

/// /while (condition) - Start a while loop
fn cmd_while(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    // Check if this is a complete inline block (from macro execution, or a
    // single physical line using "%;" as the body/terminator separator -
    // see cmd_if's comment and finding C.3).
    let normalized = control_flow::normalize_percent_semi_to_lines(args);
    let args_lower = normalized.to_lowercase();
    if normalized.contains('\n') && args_lower.contains("/done") {
        // Reconstruct the full block by prepending "/while "
        let full_block = format!("/while {}", normalized);
        let results = control_flow::execute_inline_while_block(engine, &full_block);
        return aggregate_inline_results(engine, results);
    }

    // TF's command-form condition ("/while /command%; /do ..." - finding
    // C.8/P1.8) - see cmd_if's matching comment for why this must always
    // reach the inline-block path above (an explicit /do on the same
    // logical line), and why falling through here means something in that
    // shape was malformed rather than that a bare "/while /cmd" should
    // start an open-ended ControlState.
    if control_flow::is_command_form_condition(args) {
        return TfCommandResult::Error(
            "/while command-form condition (\"/while /command%; /do ...\") requires /do".to_string()
        );
    }

    match control_flow::parse_condition(args) {
        Ok(condition) => {
            engine.control_state = ControlState::While(WhileState::new(condition));
            TfCommandResult::Success(None)
        }
        Err(e) => TfCommandResult::Error(e),
    }
}

/// /for var start end [step] - Start a for loop
fn cmd_for(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    // Check if this is a complete inline block (from macro execution, or a
    // single physical line using "%;" as the body/terminator separator -
    // see cmd_if's comment and finding C.3).
    let normalized = control_flow::normalize_percent_semi_to_lines(args);
    let for_args_lower = normalized.to_lowercase();
    if normalized.contains('\n') && for_args_lower.contains("/done") {
        let full_block = format!("/for {}", normalized);
        let results = control_flow::execute_inline_for_block(engine, &full_block);
        return aggregate_inline_results(engine, results);
    }

    // TF's OWN `/for var min max command` form (finding C.7/P1.7): unlike
    // Clay's numeric extension below, <command> is not a later physical
    // line collected via ControlState - it is the rest of *this* line, run
    // once per iteration (tf-help /for: "The <variable> will take on all
    // numeric values between <start> and <end> ... The <commands> will be
    // executed once for each of the values"). `split_for_command_form`
    // detects this by peeking at the 4th raw (still-unsubstituted - see
    // execute_tf_command's is_control_flow_command gate) token: Clay's own
    // numeric [step] extension never puts anything but a number there, so
    // anything else can only be the start of a command.
    //
    // Critical substitution timing (P1.7): `command_text` is passed to
    // execute_for_loop completely unsubstituted; that function (shared
    // with the numeric block form's /done path above) re-substitutes each
    // body line fresh on every iteration, which is what makes "%i" pick up
    // the loop variable's *current* value instead of whatever it was (or
    // wasn't) before the loop started.
    if let Some((var_name, min_text, max_text, command_text)) =
        control_flow::split_for_command_form(args)
    {
        let min_text = super::variables::substitute_commands(engine, &min_text);
        let max_text = super::variables::substitute_commands(engine, &max_text);
        let start: i64 = match min_text.trim().parse() {
            Ok(v) => v,
            Err(_) => return TfCommandResult::Error(format!("Invalid start value: {}", min_text.trim())),
        };
        let end: i64 = match max_text.trim().parse() {
            Ok(v) => v,
            Err(_) => return TfCommandResult::Error(format!("Invalid end value: {}", max_text.trim())),
        };
        // Real TF's /for only ever counts up - "If <end> is less than
        // <start>, <commands> will not be executed" (tf-help /for), not a
        // reversed step the way Clay's own numeric extension below has.
        let body: Vec<String> = control_flow::split_percent_semi(&command_text)
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let results = control_flow::execute_for_loop(engine, &var_name, start, end, 1, &body);
        return aggregate_inline_results(engine, results);
    }

    // Clay extension: /for var start end [step] ... /done - numeric bounds,
    // body arrives via later physical lines (documented in /help for).
    match control_flow::parse_for_args(&super::variables::substitute_commands(engine, args)) {
        Ok((var_name, start, end, step)) => {
            engine.control_state = ControlState::For(ForState::new(var_name, start, end, step));
            TfCommandResult::Success(None)
        }
        Err(e) => TfCommandResult::Error(e),
    }
}

// =============================================================================
// Macro Commands
// =============================================================================

/// /def [options] name = body - Define a macro
/// Names real tf 5.0b8 will not give a macro (`DEF: "set" is a reserved word.`) - found by
/// defining a macro of every command name in it.
const TF_RESERVED_WORDS: &[&str] = &[
    "break", "do", "done", "else", "elseif", "endif", "eval", "exit", "if", "let", "result",
    "return", "set", "setenv", "test", "then", "while",
];

/// Real tf 5.0b8's builtin commands that a macro may shadow, with a warning and the CONFLICT
/// hook (found the same way). Commands TF defines in its library instead (/echo, /send,
/// /kecho, ...) are not among them: redefining those just redefines a macro.
const TF_BUILTIN_COMMANDS: &[&str] = &[
    "beep", "bind", "connect", "core", "dc", "def", "dokey", "edit", "export", "features", "fg",
    "gag", "help", "hilite", "histsize", "hook", "input", "kill", "lcd", "limit", "list",
    "listsockets", "liststreams", "listvar", "listworlds", "load", "localecho", "log", "ps",
    "purge", "quit", "quote", "recall", "recordline", "relimit", "repeat", "restrict", "save",
    "saveworld", "sh", "shift", "status_add", "status_edit", "status_rm", "suspend", "trigger",
    "trigpc", "unbind", "undef", "undefn", "unlimit", "unset", "unworld", "version", "watchdog",
    "watchname",
];

fn cmd_def(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.trim().is_empty() {
        // No args: list all macros (silent when there are none, as in TF)
        let text = macros::list_macros(engine, None, false);
        return TfCommandResult::Success((!text.is_empty()).then_some(text));
    }

    // -m defaults to %matching (`/help def`)
    match macros::parse_def_with_default(args, macros::default_matching_style(engine)) {
        Ok(mut macro_def) => {
            if let Err(e) = macros::resolve_priority_expr(engine, &mut macro_def) {
                return TfCommandResult::Error(e);
            }
            let name = macro_def.name.to_lowercase();
            if TF_RESERVED_WORDS.contains(&name.as_str()) {
                return TfCommandResult::Error(format!("DEF: \"{}\" is a reserved word.", macro_def.name));
            }
            // A new macro shadowing one of TF's builtins: TF's warning, unless a CONFLICT
            // hook gags it (it runs after the warning).
            if TF_BUILTIN_COMMANDS.contains(&name.as_str()) && !engine.macros.iter().any(|m| m.name == macro_def.name) {
                let selected = super::hooks::select_hooks(engine, TfHookEvent::Conflict, &macro_def.name);
                if !selected.first().is_some_and(|m| m.attributes.gag) {
                    engine.emit(super::effects::TfEffect::error(format!(
                        "DEF: warning: macro \"{}\" conflicts with the builtin command.", macro_def.name)));
                }
                let _ = super::hooks::run_selected_hooks(engine, selected, &macro_def.name);
            }
            expand_def_attributes(engine, &mut macro_def);
            apply_macro_def(engine, macro_def)
        }
        Err(e) => macros::option_error(engine, "DEF", macros::DEF_USAGE, e),
    }
}

/// TF replaces "h", "E" and "W" in a macro's attributes with %hiliteattr,
/// %error_attr and %warning_attr when the macro is defined (`/def -ah` lists as
/// `-aB` - verified against real tf).
pub(crate) fn expand_def_attributes(engine: &TfEngine, macro_def: &mut TfMacro) {
    let var = |name: &str| engine.get_var(name).map(|v| v.to_string_value()).unwrap_or_default();
    let (hilite, error, warning) = (var("hiliteattr"), var("error_attr"), var("warning_attr"));
    macro_def.attributes.expand(&hilite, &error, &warning);
    for partial in &mut macro_def.partials {
        partial.attrs.expand(&hilite, &error, &warning);
    }
}

/// Register an already-built [`TfMacro`] - shared by [`cmd_def`] (after
/// `macros::parse_def` builds `macro_def` from typed `/def` option syntax) and
/// `cmd_bind` (which builds the same nameless, keybinding-only `TfMacro`
/// directly, with no `/def` text to parse at all - TinyFugue: "`/bind
/// <sequence> = <command>` is equivalent to `/def -b"<sequence>" = <command>`",
/// `/help bind` - TF-parity plan finding 40 / Job 21). Handles redefinition,
/// the REDEF hook, and keybinding-table registration identically regardless of
/// which caller built `macro_def`, so `/bind`'s body defers substitution to
/// keypress exactly the way `/def -b`'s own body always has, instead of being
/// substituted once, eagerly, at bind time.
fn apply_macro_def(engine: &mut TfEngine, macro_def: TfMacro) -> TfCommandResult {
    // Check if macro with same name exists. A nameless macro (P1.2) never
    // redefines anything - every nameless /def creates a brand new macro,
    // matching TF (its only handle is its number, assigned fresh below).
    let existing_idx = if macro_def.name.is_empty() {
        None
    } else {
        engine.macros.iter().position(|m| m.name == macro_def.name)
    };

    // Hook registration needs no separate step: `macro_def.hook` (set above by
    // `macros::parse_def`) is all `hooks::fire_hook`/`list_hooks` need - both
    // scan `engine.macros` directly (finding C.10 / plan step P1.9 removed the
    // old by-name `engine.hooks` registry this used to also populate).

    // Register keybinding if present. A binding's target runs as a macro body
    // (input_handler.rs's KeyAction::RunBound): a named macro is bound as a call to
    // it ("/name"); a nameless macro has no name to call, so bind directly to its
    // body instead - the same "runs the body" contract, just without a name in the way.
    if let Some(ref keys) = macro_def.keybinding {
        let binding_target = if macro_def.name.is_empty() {
            macro_def.body.clone()
        } else {
            format!("/{}", macro_def.name)
        };
        engine.keybindings.insert(keys.clone(), binding_target);
    }

    // Replace existing or add new
    if let Some(idx) = existing_idx {
        if !engine.redef_enabled() {
            // TF: with `redef` off, redefining an existing macro is a hard
            // error instead - and the OLD definition is kept (verified
            // directly against real tf: `% <path>, line N: DEF: macro a
            // already exists`, `/help redef`). Finding 25.
            return TfCommandResult::Success(Some(engine.format_diag(
                &format!("DEF: macro {} already exists", macro_def.name)
            )));
        }

        // Real TF fires the REDEF hook - and prints its own default
        // message, "% [loc]DEF: Redefined macro <name>" - only when the
        // new definition is NOT identical to the old one (`/help hooks`:
        // "the REDEF hook will be called, unless the new macro is
        // identical to the original" - verified directly against real
        // tf). kbbind.tf relies on the hook half of this (`/def -i -ag
        // -hREDEF ~gag_redef` gags every REDEF message while it loads
        // its many key-name macro definitions, then `/undef`s the gag
        // macro when done) - finding 25.
        let identical = macro_definitions_equal(&engine.macros[idx], &macro_def);
        let name = macro_def.name.clone();
        let sequence_number = engine.macros[idx].sequence_number;
        engine.replace_macro(idx, macro_def);
        // %? = the macro's own number, same as a fresh /def below (`/help
        // def`: "the macro with /list, or from the return value of /def or
        // /edit") - preserved by `replace_macro`, so this is the SAME number
        // the macro already had.
        engine.set_global("?", TfValue::Integer(sequence_number as i64));

        if identical {
            return TfCommandResult::Success(None);
        }

        let outcome = hooks::fire_hook(engine, TfHookEvent::Redef, &name);
        let gagged = outcome.matched_any && outcome.first_fired_gagged == Some(true);
        let mut results = outcome.results;
        if !gagged {
            results.push(TfCommandResult::Success(Some(
                engine.format_diag(&format!("DEF: Redefined macro {}", name))
            )));
        }
        aggregate_results_with_engine(engine, results)
    } else {
        let sequence_number = engine.add_macro(macro_def);
        // %? = the new macro's number (`/help undefn`'s own cross-reference:
        // "Macro numbers can be determined with /list, or from the return
        // value of the command used to create the macro" - finding B, needed
        // for /undefn's own documented `/undefn %?` idiom to have anything to
        // read).
        engine.set_global("?", TfValue::Integer(sequence_number as i64));
        TfCommandResult::Success(None)
    }
}

/// Whether two macro definitions are "the same definition" for TF's own
/// REDEF-hook carve-out (`/help hooks`: "the REDEF hook will be called,
/// unless the new macro is identical to the original") - compares every
/// field that defines the macro's own behaviour, deliberately excluding
/// `sequence_number` (bookkeeping - a redefinition keeps the OLD one, see
/// `TfEngine::replace_macro`) and `shots_remaining` (runtime one-shot
/// countdown state, not part of what was actually /def'd).
fn macro_definitions_equal(a: &TfMacro, b: &TfMacro) -> bool {
    let trigger_key = |m: &TfMacro| m.trigger.as_ref().map(|t| (t.pattern.clone(), t.match_mode));
    a.body == b.body
        && trigger_key(a) == trigger_key(b)
        && a.hook == b.hook
        && a.hook_pattern == b.hook_pattern
        && a.keybinding == b.keybinding
        && a.attributes == b.attributes
        && a.priority == b.priority
        && a.fall_through == b.fall_through
        && a.partials == b.partials
        && a.extra_hooks == b.extra_hooks
        && a.one_shot == b.one_shot
        && a.condition == b.condition
        && a.probability == b.probability
        && a.world == b.world
        && a.invisible == b.invisible
        && a.quiet == b.quiet
        && a.world_type == b.world_type
}

/// /edit [options] name [= body] - Edit an existing macro
fn cmd_edit(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args_trimmed = args.trim();
    if args_trimmed.is_empty() {
        return TfCommandResult::Error("Usage: /edit [options] name [= body]".to_string());
    }

    // Parse the edit args the same way as /def
    let mut edit_def = match macros::parse_def(args_trimmed) {
        Ok(d) => d,
        Err(e) => return macros::option_error(engine, "EDIT", macros::DEF_USAGE, e),
    };
    if let Err(e) = macros::resolve_priority_expr(engine, &mut edit_def) {
        return TfCommandResult::Error(e);
    }

    // Find the existing macro by name, #num, or $pattern
    let name = &edit_def.name;
    let existing_idx = if let Some(num_str) = name.strip_prefix('#') {
        // #num — find by sequence number
        if let Ok(num) = num_str.parse::<u32>() {
            engine.macros.iter().position(|m| m.sequence_number == num)
        } else {
            None
        }
    } else if let Some(pattern) = name.strip_prefix('$') {
        // $pattern — find by trigger pattern
        engine.macros.iter().position(|m| {
            m.trigger.as_ref().map(|t| t.pattern == pattern).unwrap_or(false)
        })
    } else if name.is_empty() {
        // A nameless macro is addressed only by #N (or, if it has a trigger, by
        // $pattern above) - an empty name here must never match one by accident.
        None
    } else {
        engine.macros.iter().position(|m| m.name.eq_ignore_ascii_case(name))
    };

    let idx = match existing_idx {
        Some(i) => i,
        None => return TfCommandResult::Error(format!("Macro '{}' not found.", name)),
    };

    // Clone the existing macro and apply edits
    let mut edited = engine.macros[idx].clone();

    // Apply options from the edit command (only if explicitly given)
    // Trigger
    if edit_def.trigger.is_some() {
        edited.trigger = edit_def.trigger;
    }
    // Hook
    if edit_def.hook.is_some() {
        edited.hook = edit_def.hook;
    }
    // Keybinding
    if edit_def.keybinding.is_some() {
        edited.keybinding = edit_def.keybinding;
    }
    // Priority (non-default)
    if edit_def.priority != 0 {
        edited.priority = edit_def.priority;
    }
    // Fall-through
    if edit_def.fall_through {
        edited.fall_through = true;
    }
    // One-shot
    if edit_def.one_shot.is_some() {
        edited.one_shot = edit_def.one_shot;
        edited.shots_remaining = edit_def.one_shot;
    }
    // Attributes (apply if any are set)
    if !edit_def.attributes.is_empty() {
        edited.attributes = edit_def.attributes;
    }
    // Condition
    if edit_def.condition.is_some() {
        edited.condition = edit_def.condition;
    }
    // Probability
    if edit_def.probability.is_some() {
        edited.probability = edit_def.probability;
    }
    // World
    if edit_def.world.is_some() {
        edited.world = edit_def.world;
    }
    // Partial hilite
    if !edit_def.partials.is_empty() {
        edited.partials = edit_def.partials;
    }
    // World type (-T)
    if edit_def.world_type.is_some() {
        edited.world_type = edit_def.world_type;
    }
    // Invisible / quiet (sticky once set - /edit has no way to clear a bare flag)
    if edit_def.invisible {
        edited.invisible = true;
    }
    if edit_def.quiet {
        edited.quiet = true;
    }

    // Body: only update if '=' was present in the args
    if args_trimmed.contains(" = ") || args_trimmed.ends_with(" =") {
        edited.body = edit_def.body;
    }

    // Replace the macro (preserves sequence number)
    engine.replace_macro(idx, edited);

    TfCommandResult::Success(Some(format!("Macro '{}' edited.", engine.macros[idx].name)))
}

/// /undef <name>... - TF: for each `<name>` given, remove the macro with
/// that name (`/help undef`). Each name is processed independently - one
/// missing name doesn't stop the rest (same pattern as `cmd_undefn` below,
/// verified directly against real tf: `/undef a nosuch b` still removes
/// both `a` and `b`). Silent on success (verified directly against real tf:
/// neither an interactive nor a loaded-file `/undef` of an existing macro
/// prints anything); on a missing name, prints TF's own diagnostic per name
/// - finding 25 - `% [<path>, line <N>: ]UNDEF: Macro "<name>" was not
/// defined.` (`TfEngine::format_diag`).
fn cmd_undef(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();

    if args.is_empty() {
        return TfCommandResult::Error("Usage: /undef <name>...".to_string());
    }

    let mut messages = Vec::new();
    for name in args.split_whitespace() {
        if !macros::undef_macro(engine, name) {
            messages.push(engine.format_diag(&format!("UNDEF: Macro \"{}\" was not defined.", name)));
        }
    }

    if messages.is_empty() {
        TfCommandResult::Success(None)
    } else {
        TfCommandResult::Success(Some(messages.join("\n")))
    }
}

/// /undefn <number>... - TF: remove the macro(s) with the given sequence
/// number(s) - `/def`'s own return value, `%?` (`/help undefn`; finding B:
/// Clay's `/undefn` used to take a NAME PATTERN instead, which is now
/// `/purge -mglob`). Silent on success; each bad token (not a number, or no
/// macro with that number) prints its own `% [loc]UNDEFN: ...` diagnostic
/// and processing continues with the rest of the tokens - verified directly
/// against real tf (`/undefn 555 999998 780` still removes 555 and 780 even
/// though the middle, nonexistent number errors on its own). The exact
/// wording ("no macro with number N" / "invalid or missing numeric
/// argument") is real tf's own, not the more generic phrasing `/help
/// undefn` itself might suggest.
fn cmd_undefn(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();

    if args.is_empty() {
        return TfCommandResult::Error("Usage: /undefn <number>...".to_string());
    }

    let mut messages = Vec::new();
    for tok in args.split_whitespace() {
        match tok.parse::<u32>() {
            Ok(number) => {
                if !macros::undef_by_number(engine, number) {
                    messages.push(engine.format_diag(&format!("UNDEFN: no macro with number {}", number)));
                }
            }
            Err(_) => {
                messages.push(engine.format_diag("UNDEFN: invalid or missing numeric argument"));
            }
        }
    }

    if messages.is_empty() {
        TfCommandResult::Success(None)
    } else {
        TfCommandResult::Success(Some(messages.join("\n")))
    }
}

/// /undeft pattern - Undefine macros by trigger pattern
fn cmd_undeft(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let pattern = args.trim();

    if pattern.is_empty() {
        return TfCommandResult::Error("Usage: /undeft pattern".to_string());
    }

    let count = macros::undef_by_trigger_pattern(engine, pattern);
    TfCommandResult::Success(Some(format!("{} macro(s) undefined.", count)))
}

/// /list [<macro-options>] [<name>] [= <body>] - List macros matching a filter.
/// See `macros::MacroFilter` for the option grammar (finding C.4, plan step P1.5).
fn cmd_list(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let default_style = macros::default_matching_style(engine);
    match macros::MacroFilter::parse(args, macros::FilterKind::List, default_style) {
        Ok(filter) => {
            // Job 15: %? is the sequence number of the LAST matching macro, or 0 if
            // none match (verified directly against real tf: "/list -s -i foo" leaves
            // %?=foo's own number; a filter matching nothing leaves %?=0). This is what
            // makes stdlib.tf's own "ismacro"/"isvar" shadow macros (both wrappers
            // around "/@list ...") work once stdlib.tf is loaded, the same way this
            // job's native /ismacro (used when it ISN'T) sets %? itself.
            let last = engine.macros.iter()
                .filter(|m| filter.matches(m))
                .map(|m| m.sequence_number)
                .max()
                .unwrap_or(0);
            let text = macros::list_macros_with_filter(engine, &filter);
            engine.set_global("?", TfValue::Integer(last as i64));
            // Nothing matched: no output at all, as real tf (tests/tf/cases/listdef.tf).
            TfCommandResult::Success((!text.is_empty()).then_some(text))
        }
        Err(e) => macros::option_error(engine, "LIST", macros::LIST_USAGE, e),
    }
}

/// /purge [<macro-options>] [<name>] [= <body>] - Remove macros matching a filter
/// (no arguments: every non-invisible macro). Same option grammar as /list, except
/// /purge never takes -s/-S. See `macros::MacroFilter`.
///
/// Silent on success (`Success(None)`), matching real TinyFugue exactly: verified
/// against `tf` directly (a `/purge` from a loaded file or typed interactively
/// prints nothing either way) and by tests/tf/cases/purge_args.tf's own oracle
/// `.expected` file, which has no "N macro(s) purged." line. `purge_macros_with_filter`
/// still returns the count for any future caller that needs it (e.g. TF's own %?).
fn cmd_purge(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let default_style = macros::default_matching_style(engine);
    match macros::MacroFilter::parse(args, macros::FilterKind::Purge, default_style) {
        Ok(filter) => {
            macros::purge_macros_with_filter(engine, &filter);
            TfCommandResult::Success(None)
        }
        Err(e) => macros::option_error(engine, "PURGE", macros::DEF_USAGE, e),
    }
}

// =============================================================================
// Hook and Keybinding Commands
// =============================================================================

/// /hook [ON|OFF] | /hook <event>[ <pattern>] [= <body>] - the %hook flag, or
/// register a hook. Per `/help hook`: "`/hook <event>[ <pattern>] [=<response>]`
/// is equivalent to `/def -h"<event>[ <pattern>]" [=<response>]`" - so this
/// just builds that `-h"..."` argument string and delegates to `cmd_def`
/// rather than re-implementing macro-definition semantics (name-optional,
/// priority, silent-on-success, ...) a second time (finding C.10 / plan P1.9).
/// Verified against real tf: a bare `/hook EVENT` with no `=` creates a new
/// nameless, empty-body hook - it does NOT list existing hooks for that event
/// (Clay's own pre-Job-10 behavior did the latter; this fixes that to match).
fn cmd_hook(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();

    if args.is_empty() {
        // Bare /hook: list all hooks (mirrors bare /def listing all macros).
        return TfCommandResult::Success(Some(hooks::list_hooks(engine)));
    }

    let upper = args.to_uppercase();
    if upper == "ON" || upper == "OFF" {
        engine.set_global("hook", TfValue::from(if upper == "ON" { "1" } else { "0" }));
        return TfCommandResult::Success(None);
    }

    let (event_and_pattern, body) = match args.find('=') {
        Some(pos) => (args[..pos].trim(), Some(args[pos + 1..].trim())),
        None => (args, None),
    };
    // tf's words for an event it doesn't have (it said "Unknown hook event: -z").
    let events = event_and_pattern.split_whitespace().next().unwrap_or("");
    if let Some(bad) = events.split('|').find(|name| TfHookEvent::parse(name).is_none()) {
        return TfCommandResult::Error(format!("HOOK: invalid hook event \"{}\"", bad));
    }
    let escaped = event_and_pattern.replace('\\', "\\\\").replace('"', "\\\"");
    let def_args = match body {
        Some(b) => format!("-h\"{}\" = {}", escaped, b),
        None => format!("-h\"{}\"", escaped),
    };
    cmd_def(engine, &def_args)
}

/// /unhook <event> [<pattern>] - remove hooked macros. Verified against real
/// tf: omitting `<pattern>` removes EVERY macro hooked to `<event>` regardless
/// of its own pattern, silently, whether or not any existed; giving a
/// `<pattern>` removes only macros whose own hook pattern is EXACTLY that
/// string, and prints "No hook on <event> <pattern>." when nothing matched
/// (see `hooks::unregister_hooks`'s doc comment for the exact-match rule).
fn cmd_unhook(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return TfCommandResult::Error("Usage: /unhook event [pattern]".to_string());
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let event_str = parts.next().unwrap_or("");
    let pattern = parts.next().map(|p| p.trim_start()).filter(|p| !p.is_empty());

    let event = match TfHookEvent::parse(event_str) {
        Some(e) => e,
        // tf's words: its /unhook is a /purge -h.
        None => return TfCommandResult::Error(format!("PURGE -h: invalid hook event \"{}\"", event_str)),
    };

    let removed = hooks::unregister_hooks(engine, event, pattern);
    if pattern.is_some() && removed == 0 {
        TfCommandResult::Error(format!("No hook on {}.", trimmed))
    } else {
        TfCommandResult::Success(None)
    }
}

/// /bind [key [= command]] - Register or list keybindings.
///
/// TF-parity plan finding 40 / Job 21: real TF's own `/help bind` says
/// "`/bind <sequence> = <command>` is equivalent to `/def -b"<sequence>" =
/// <command>`" - so `key = command` builds exactly the nameless,
/// keybinding-only `TfMacro` a typed `/def -b'<key>' = <command>` would, and
/// registers it through the same [`apply_macro_def`] `/def` itself uses,
/// rather than writing `command` into `engine.keybindings` directly. This is
/// what makes the command text defer substitution to keypress time (handled
/// by whatever runs the macro body later) instead of being substituted once,
/// eagerly, right now - the bug finding 40 identified (also see
/// `execute_tf_command`'s `is_def_like_command`, which keeps `/bind`'s own
/// argument line out of the generic top-level substitution pass the exact
/// same way it already does for `/def`'s).
fn cmd_bind(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();

    if args.is_empty() {
        // List all bindings
        return TfCommandResult::Success(Some(hooks::list_bindings(engine)));
    }

    // Parse key = command
    if let Some(eq_pos) = args.find('=') {
        let key = args[..eq_pos].trim();
        let command = args[eq_pos + 1..].trim();

        let canonical = match hooks::parse_key_name(key) {
            Ok(k) => k,
            Err(e) => return TfCommandResult::Error(e),
        };
        let macro_def = TfMacro {
            keybinding: Some(canonical),
            body: command.to_string(),
            ..Default::default()
        };
        apply_macro_def(engine, macro_def)
    } else {
        // Show binding for this key
        match hooks::get_binding(engine, args) {
            Some(cmd) => TfCommandResult::Success(Some(format!("{} = {}", args, cmd))),
            None => TfCommandResult::Success(Some(format!("{} is not bound", args))),
        }
    }
}

/// /unbind key - Remove a keybinding
fn cmd_unbind(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let key = args.trim();

    if key.is_empty() {
        return TfCommandResult::Error("Usage: /unbind key".to_string());
    }

    match hooks::unbind_key(engine, key) {
        Ok(true) => TfCommandResult::Success(Some(format!("Unbound {}", key))),
        Ok(false) => TfCommandResult::Error(format!("{} was not bound", key)),
        Err(e) => TfCommandResult::Error(e),
    }
}

/// /fg [-nsq<>l] [-c<N>] [<world>] - switch to (foreground) a world.
///
/// Options added in plan Job 14b (`/help fg`), verified directly against real
/// tf 5.0 beta 8 (`/listsockets`'s `*`/`fg` marker as the oracle, since there's
/// no other way to observe which socket is "current" in batch mode):
///
///   -<, ->    Cycle to the previous/next CONNECTED world, in `world_info_cache`
///             order (Phase 2 wires Esc-Left/Esc-Right to these).
///   -c<N>     Move N sockets forward (negative: backward) instead of one.
///             Real TF quirk, verified empirically: when more than one of
///             `-c<N>`/`-<`/`->` appears on the same command line, only the
///             LAST one sets the actual move amount - `/fg -c2 ->` moves only
///             1 socket (the trailing `->` overwrites `-c2`'s pending 2 with
///             1), but `/fg -> -c2` moves 2 (here `-c2` is last). This
///             implementation matches that: each of the three just
///             overwrites the same pending "how far to move" value.
///   -s        Suppress the "world not found" error - Clay-specific scoping:
///             real TF's own `-s` covers "no socket named X" (not connected),
///             but Clay's plain `/fg <name>` (no other flags) has always
///             auto-connected an unconnected-but-*defined* world as a
///             convenience (bouncing to `/worlds <name>`, which has both
///             foreground-and-connect behavior) - `-s` only silences the case
///             that convenience can't already handle: `<name>` isn't a world
///             Clay knows about at all.
///   -n        Real TF backgrounds every open socket outright, discarding any
///             world/cycle argument that came with it (verified: `/fg -n foo`
///             leaves NO socket marked current, regardless of `foo`). Clay's
///             single-pane console always displays exactly one world, so
///             "no world is foreground" has nothing to represent - accepted,
///             not distinct: `-n` alone is a no-op success (stdlib's `/bg` is
///             `/fg -n`).
///   -q, -l    Accepted, not distinct: `-q` is TF's "jump to the bottom
///             instead of resuming the old scroll position" (Clay's world
///             switch doesn't track a separate "last foregrounded" scroll
///             offset to resume from a different place than the freshest
///             backlog), and `-l` is a no-op in real TF too ("/help fg": "-l
///             ignored").
///
/// Bare `/fg` (no args at all) is unchanged: shows the current world/
/// connections list, same as `/connections`/`/l` (see cmd_connections).
fn cmd_fg(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        // No argument - show current world or list. Call cmd_connections directly
        // (same as /connections/l) instead of bouncing through ClayCommand, so
        // `/quote `` `/fg` `` can capture it — see cmd_connections's own doc comment.
        return cmd_connections(engine, "FG", "");
    }

    let mut silent = false;
    let mut no_fg = false;
    let mut cycle: Option<i32> = None;
    let mut rest_tokens: Vec<&str> = Vec::new();

    for tok in trimmed.split_whitespace() {
        if tok == "-<" {
            cycle = Some(-1);
        } else if tok == "->" {
            cycle = Some(1);
        } else if let Some(n) = tok.strip_prefix("-c").filter(|n| !n.is_empty()).and_then(|n| n.parse::<i32>().ok()) {
            cycle = Some(n);
        } else if tok.len() > 1 && tok.starts_with('-') && !tok.starts_with("-c") {
            for c in tok[1..].chars() {
                match c {
                    'n' => no_fg = true,
                    's' => silent = true,
                    'q' | 'l' => {} // accepted, not distinct - see doc comment
                    // tf's error (it used to become the world's name)
                    other => return builtins::invalid_option(engine, "FG", other, "-nlq -s -<> -c<integer>"),
                }
            }
        } else {
            rest_tokens.push(tok);
        }
    }

    if no_fg {
        // See -n's doc comment above: not representable in Clay's single-pane
        // display, so this is a silent no-op (matches real TF printing nothing
        // of its own on a successful /fg either).
        return TfCommandResult::Success(None);
    }

    if let Some(n) = cycle {
        let names: Vec<&str> = engine.world_info_cache.iter()
            .filter(|w| w.is_connected && !w.hidden)
            .map(|w| w.name.as_str())
            .collect();
        if names.is_empty() {
            return if silent {
                TfCommandResult::Success(None)
            } else {
                TfCommandResult::Error("FG: no sockets are open".to_string())
            };
        }
        let current_pos = engine.current_world.as_deref()
            .and_then(|cur| names.iter().position(|name| *name == cur));
        let len = names.len() as i32;
        let target = match current_pos {
            Some(pos) => (((pos as i32 + n) % len) + len) % len,
            None => 0,
        };
        return TfCommandResult::ClayCommand(format!("/worlds {}", names[target as usize]));
    }

    let world = rest_tokens.join(" ");
    if world.is_empty() {
        return cmd_connections(engine, "FG", "");
    }

    if silent {
        let exists = engine.world_info_cache.iter().any(|w| w.name.eq_ignore_ascii_case(&world));
        if !exists {
            return TfCommandResult::Success(None);
        }
    }

    // Switch to specified world
    TfCommandResult::ClayCommand(format!("/worlds {}", world))
}


/// /listvar [-m<matching>] [-gxsv] [<name> [<value>]] - list variables
/// whose name and value match `<name>` and `<value>` under `<matching>`
/// (default `%{matching}`, `macros::default_matching_style`), sorted by
/// name (`/help listvar`). Default output (and `-g`/`-x`) is real tf's own
/// reloadable form - "/set NAME=value" for a plain global, "/setenv
/// NAME=value" for one exported via `/setenv`/`/export` - verified
/// directly against real tf (Clay used to print "NAME = value", which real
/// tf never does). With neither `-g` nor `-x`, both kinds are listed
/// together, each in its own form. `-s` lists names only, `-v` lists
/// values only (neither prefixed). Silent (empty) when nothing matches,
/// matching real tf exactly - no "No variables" placeholder line.
fn cmd_listvar(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let default_style = macros::default_matching_style(engine);
    let mut remaining = args.trim_start();
    let mut style = default_style;
    let mut globals_only = false;
    let mut exported_only = false;
    let mut short = false;
    let mut values_only = false;

    while let Some(rest) = remaining.strip_prefix('-') {
        if rest.is_empty() {
            break;
        }
        // "--" (end-of-options marker, needed so a <name> pattern that
        // itself starts with "-" can never be misread as more flags) -
        // stdlib.tf's own "isvar"/"ismacro" idiom relies on exactly this:
        // `/listvar -msimple -- %*` so `isvar("-foo")` isn't misparsed.
        // Verified directly against real tf: "--" is consumed and parsing
        // stops there, same as getopt(3)'s own convention.
        if let Some(after_dashes) = rest.strip_prefix('-') {
            if after_dashes.is_empty() || after_dashes.starts_with(char::is_whitespace) {
                remaining = after_dashes.trim_start();
                break;
            }
        }
        if let Some(after_m) = rest.strip_prefix('m') {
            let token_end = after_m.find(char::is_whitespace).unwrap_or(after_m.len());
            let (value, tail) = after_m.split_at(token_end);
            style = match TfMatchMode::parse(value) {
                Some(s) => s,
                None => return builtins::invalid_enum_value("LISTVAR", 'm', value, builtins::MATCH_STYLES),
            };
            remaining = tail.trim_start();
            continue;
        }
        let token_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (token, tail) = rest.split_at(token_end);
        // The letters as tf's getopts reads them (`-gm<style>` too); one it doesn't have is
        // its error (user request 2026-12-10; `-z` used to become the name pattern).
        match builtins::scan_options(&format!("-{token}"), "m:gxsv") {
            Err(opt) => return builtins::invalid_option(engine, "LISTVAR", opt, "-m<string> -gxsv"),
            Ok((opts, _)) => {
                for (opt, value) in opts {
                    match opt {
                        'm' => {
                            style = match TfMatchMode::parse(&value) {
                                Some(s) => s,
                                None => return builtins::invalid_enum_value("LISTVAR", 'm', &value, builtins::MATCH_STYLES),
                            }
                        }
                        'g' => globals_only = true,
                        'x' => exported_only = true,
                        's' => short = true,
                        _ => values_only = true, // 'v'
                    }
                }
            }
        }
        remaining = tail.trim_start();
    }

    let mut parts = remaining.splitn(2, char::is_whitespace);
    let name_pattern = parts.next().unwrap_or("").trim();
    let value_pattern = parts.next().map(|s| s.trim()).filter(|s| !s.is_empty());

    // Collected into owned values (not `&String`/`&TfValue` borrows) so the
    // `%?` write below isn't blocked by an immutable borrow of `engine`
    // that would otherwise have to outlive this whole function.
    let mut vars: Vec<(String, TfValue)> = engine.global_vars.iter()
        .filter(|(name, _)| {
            let is_exported = engine.env_vars.contains(name.as_str());
            !((globals_only && is_exported) || (exported_only && !is_exported))
        })
        .filter(|(name, _)| name_pattern.is_empty() || macros::full_match(name, name_pattern, style))
        .filter(|(_, value)| {
            value_pattern.is_none_or(|p| macros::full_match(&value.to_string_value(), p, style))
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    vars.sort_by(|a, b| a.0.cmp(&b.0));

    // `/help listvar`: "The return value of /listvar is the number of
    // variables listed" - verified directly against real tf (3 vars
    // matching a glob leaves %?=3, not capped at 1). stdlib.tf's own
    // "isvar" macro (`/def -i isvar = /test tfclose("o")%; /listvar
    // -msimple -- %*`) has no explicit /return - it depends entirely on
    // THIS setting %? itself; before this, %? was left exactly as
    // whatever the macro's earlier "/test tfclose(...)" call happened to
    // leave it (0), so isvar() reported "not set" even for a variable
    // that unquestionably existed.
    engine.set_global("?", TfValue::Integer(vars.len() as i64));

    if vars.is_empty() {
        return TfCommandResult::Success(None);
    }

    let mut lines = Vec::with_capacity(vars.len());
    for (name, value) in vars {
        if short {
            lines.push(name.clone());
        } else if values_only {
            lines.push(value.to_string_value());
        } else if engine.env_vars.contains(name.as_str()) {
            lines.push(format!("/setenv {}={}", name, value.to_string_value()));
        } else {
            lines.push(format!("/set {}={}", name, value.to_string_value()));
        }
    }
    TfCommandResult::Success(Some(lines.join("\n")))
}

/// Fire a trigger (or, with `-h<event>`, a hook) manually.
fn cmd_trigger(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let trimmed = args.trim_start();

    // /trigger -h<event> <text> - fire a hook exactly as if <text> were its
    // argument (finding C.10 / plan step P1.9; see /help /trigger: "-h<event>
    // Match hooks where <event> matches the hook event and <text> matches the
    // hook argument pattern"). Real TF prints nothing of its own here - what
    // hooks.tf/lib_alias.tf actually see on screen comes from two things: the
    // fired macro(s)' own output, and (verified directly against real tf,
    // repeatable) a local-echo of <text> itself, standing in for the default
    // hook message that real TF would otherwise route to a world's own output
    // stream - except there's no live world under /trigger's simulation, so
    // for the six "W"-tagged events (see TfHookEvent::is_world_stream_event)
    // nothing is ever echoed. That echo is itself suppressed exactly the way a
    // real default hook message would be: gagged by the attributes of the
    // macro that actually fired (verified against alias.tf's own "-ag" SEND
    // hook, whose default message never appears - lib_alias.tf's oracle output
    // is just "greetings bob", no raw "greet bob" line).
    if let Some(rest) = trimmed.strip_prefix("-h") {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return TfCommandResult::Error("Usage: /trigger -h<event> <text>".to_string());
        }
        let (event_str, text) = match rest.find(char::is_whitespace) {
            Some(pos) => (&rest[..pos], rest[pos..].trim_start()),
            None => (rest, ""),
        };
        let event = match TfHookEvent::parse(event_str) {
            Some(e) => e,
            None => return TfCommandResult::Error(format!("TRIGGER -h: invalid hook event \"{}\"", event_str)),
        };

        // The echo stands in for the hook's default message, which TF shows before any
        // hooked macro runs - so decide it from the hooks about to fire, then run them.
        let selected = hooks::select_hooks(engine, event, text);
        if !event.is_world_stream_event() && !text.is_empty() {
            let gagged = selected.first().is_some_and(|m| m.attributes.gag);
            if !gagged {
                engine.emit_output(text.to_string());
            }
        }
        let outcome = hooks::run_selected_hooks(engine, selected, text);
        return aggregate_results_with_engine(engine, outcome.results);
    }

    // Parse the remaining flags (`/help /trigger`: "[-ln] [-g] [-w[<world>]] <text>"),
    // plus Clay's own kept `-d` extension (delete matching triggers - finding B ruling:
    // "TF, keep -d"). None of tf-help's own usage bundles these together with a real
    // fixture, so only single-flag tokens are recognised (no "-ln"-style bundling),
    // which is enough for every documented spelling to parse.
    let mut list_only = false;
    let mut list_full = false;
    let mut delete = false;
    let mut want_global = false;
    let mut world_filter: Option<Option<String>> = None; // Some(None) = bare -w; Some(Some(x)) = -wx
    let mut rest = trimmed;
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("-w") {
            let (world_name, after) = match r.find(char::is_whitespace) {
                Some(pos) => (&r[..pos], &r[pos..]),
                None => (r, ""),
            };
            world_filter = Some(if world_name.is_empty() { None } else { Some(world_name.to_string()) });
            rest = after;
            continue;
        }
        if let Some(r) = rest.strip_prefix("-l") {
            if r.is_empty() || r.starts_with(char::is_whitespace) {
                list_only = true;
                list_full = true;
                rest = r;
                continue;
            }
        }
        if let Some(r) = rest.strip_prefix("-n") {
            if r.is_empty() || r.starts_with(char::is_whitespace) {
                list_only = true;
                rest = r;
                continue;
            }
        }
        if let Some(r) = rest.strip_prefix("-g") {
            if r.is_empty() || r.starts_with(char::is_whitespace) {
                want_global = true;
                rest = r;
                continue;
            }
        }
        if let Some(r) = rest.strip_prefix("-d") {
            if r.is_empty() || r.starts_with(char::is_whitespace) {
                delete = true;
                rest = r;
                continue;
            }
        }
        // Bundled letters (`-ln`), `--`, or an option tf doesn't have - its error (user
        // request 2026-12-10; `-z foo` used to be fired as the trigger text).
        let token = rest.split_whitespace().next().unwrap_or("");
        if token == "--" {
            rest = &rest[2..];
            break;
        }
        if token.len() > 1 && token.starts_with('-') {
            match builtins::scan_options(token, "gw:h:nld") {
                Err(opt) => return builtins::invalid_option(engine, "TRIGGER", opt, "-g -w<string> -h<string> -nl"),
                Ok((opts, _)) => {
                    for (opt, value) in opts {
                        match opt {
                            'l' => {
                                list_only = true;
                                list_full = true;
                            }
                            'n' => list_only = true,
                            'g' => want_global = true,
                            'd' => delete = true,
                            'w' => world_filter = Some((!value.is_empty()).then_some(value)),
                            _ => {} // -h inside a bundle: not distinct
                        }
                    }
                    rest = &rest[token.len()..];
                    continue;
                }
            }
        }
        break;
    }

    let text = rest.trim();
    if text.is_empty() {
        return TfCommandResult::Error("Usage: /trigger [-ln] [-g] [-w<world>] <text>".to_string());
    }

    // A world name that provably matches no real world's own macros, used below to
    // simulate "-g alone" (globals only, no world-scoped triggers at all) on top of
    // `process_triggers`'s/`collect_trigger_matches`'s existing world filter, which
    // otherwise has no "exclude every world-scoped macro" mode of its own (`world:
    // None` means "don't filter by world", i.e. match everything, not "globals
    // only" - the opposite of what bare `-g` needs).
    const GLOBAL_ONLY_SENTINEL: &str = "\u{0}__trigger_global_only__\u{0}";

    // "-g" and/or "-w<world>"; neither given means "both assumed" (`/help /trigger`),
    // which is exactly `process_triggers`'s own default world-filtering behaviour
    // (globals always match; a world-scoped macro matches only the given world).
    let world_arg: Option<String> = if want_global && world_filter.is_none() {
        Some(GLOBAL_ONLY_SENTINEL.to_string())
    } else if let Some(w) = world_filter {
        Some(w.unwrap_or_else(|| engine.current_world.clone().unwrap_or_default()))
    } else {
        engine.current_world.clone()
    };

    if delete {
        // Clay's own extension (not real TF): remove every macro whose trigger
        // pattern matches `text`, without executing anything.
        let mut to_remove: Vec<usize> = engine.macros.iter()
            .enumerate()
            .filter(|(_, m)| m.trigger.as_ref().is_some_and(|t| macros::match_trigger(t, text).is_some()))
            .map(|(idx, _)| idx)
            .collect();
        to_remove.sort_unstable_by(|a, b| b.cmp(a));
        for idx in to_remove {
            engine.macros.remove(idx);
        }
        return TfCommandResult::Success(None);
    }

    // Same matcher real socket input goes through (macros::process_triggers /
    // macros::match_trigger - finding B: this used to be Clay's own substring-based
    // approximation of a trigger pattern against the given text, matching neither
    // priority, fall-through, one-shot, world, nor real glob/regexp semantics).
    let matched = collect_trigger_matches(engine, text, world_arg.as_deref());

    if list_only {
        // "-n"/"-l": report what WOULD fire, without executing anything.
        if matched.is_empty() {
            return TfCommandResult::Success(None);
        }
        let lines: Vec<String> = matched.iter()
            .map(|&idx| {
                if list_full {
                    macros::format_macro_full(&engine.macros[idx])
                } else {
                    macros::format_trigger_match_summary(&engine.macros[idx])
                }
            })
            .collect();
        return TfCommandResult::Success(Some(lines.join("\n")));
    }

    if matched.is_empty() {
        // Real TF's /trigger returns 0 and prints nothing when no macro matches - it
        // does not error (see tf-help's /trigger: "the number of ... macros that were
        // executed"), and (verified directly against real tf) never echoes the raw
        // <text> either - unlike a real socket line, /trigger's own output is only
        // ever whatever the matched macro(s) themselves produce.
        return TfCommandResult::Success(None);
    }

    // %? = the number of NON-QUIET macros that fired (`/help /trigger`: "the return
    // value of /trigger is the number of (non-quiet) macros that were executed").
    let non_quiet_count = matched.iter().filter(|&&idx| !engine.macros[idx].quiet).count();
    engine.set_global("?", TfValue::Integer(non_quiet_count as i64));

    let clay_type = engine.world_types(world_arg.as_deref()).map(|(_, clay)| clay);
    let results = macros::process_triggers(engine, text, world_arg.as_deref(), clay_type.as_deref());
    aggregate_results_with_engine(engine, results)
}

/// Indices (into `engine.macros`, priority order) of the macros that would actually
/// fire for `text` under `macros::process_triggers`'s own matching rules (world,
/// world-type, shots-remaining, pattern; stop at the first non-fall-through match) -
/// WITHOUT executing anything. Shared by `/trigger`'s `-n`/`-l` (list, don't fire)
/// modes and its own `%?` return-value count.
fn collect_trigger_matches(engine: &TfEngine, text: &str, world: Option<&str>) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..engine.macros.len()).collect();
    indices.sort_by(|&a, &b| engine.macros[b].priority.cmp(&engine.macros[a].priority));

    let types = engine.world_types(world);
    let types = types.as_ref().map(|(tf, clay)| (tf.as_str(), clay.as_str()));
    let mut matched = Vec::new();
    for idx in indices {
        let m = &engine.macros[idx];

        if let Some(ref macro_world) = m.world {
            if let Some(current_world) = world {
                if macro_world != current_world {
                    continue;
                }
            }
        }

        // -T: the types of the world /trigger runs for (-w, else the current world).
        if !macros::world_type_matches(m, types) {
            continue;
        }

        if let Some(remaining) = m.shots_remaining {
            if remaining == 0 {
                continue;
            }
        }

        let trigger = match &m.trigger {
            Some(t) if !t.pattern.is_empty() => t,
            _ => continue,
        };

        if macros::match_trigger(trigger, text).is_some() {
            let fall_through = m.fall_through;
            matched.push(idx);
            if !fall_through {
                break;
            }
        }
    }
    matched
}

/// Insert text into input buffer
fn cmd_input(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /input text".to_string());
    }

    // Substitute variables in the text
    let text = super::variables::substitute_variables(engine, args);

    // Queue the text insertion
    let insert_mode = engine.insert_mode();
    engine.pending_keyboard_ops.push(super::PendingKeyboardOp::Insert(text, insert_mode));
    TfCommandResult::Success(None)
}

/// /grab <text> - Put `<text>` into the input buffer, discarding whatever
/// was already there (`/help grab`: "Any text already in the input buffer
/// is discarded" - the one difference from `/input`, which inserts without
/// discarding; `cmd_input`'s own doc comment). Implemented as the same
/// clear-then-insert `PendingKeyboardOp` sequence `/dokey DLINE` uses to
/// clear the whole line (`builtins::cmd_dokey`'s "DLINE"/"DELINE" arm)
/// followed by `/input`'s own `Insert` (Job 12's `PendingKeyboardOp`
/// mechanism - job 14c's plan step explicitly calls this combination out).
fn cmd_grab(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /grab text".to_string());
    }

    // Substitute variables in the text, same as /input.
    let text = super::variables::substitute_variables(engine, args);

    let len = engine.keyboard_state.buffer.len() as i32;
    engine.pending_keyboard_ops.push(super::PendingKeyboardOp::Goto(0));
    if len > 0 {
        engine.pending_keyboard_ops.push(super::PendingKeyboardOp::Delete(len));
    }
    let insert_mode = engine.insert_mode();
    engine.pending_keyboard_ops.push(super::PendingKeyboardOp::Insert(text, insert_mode));
    TfCommandResult::Success(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::WorldInfoCache;

    /// Inline "@{...}" attributes read as real tf reads them (checked against tf 5.0b8):
    /// letters run together ("Bu"), each code adds to what's in force, "@{n}" resets,
    /// "@{x}" and "@{}" change nothing, "@@" is "@", an unknown attribute is TF's error;
    /// Clay's older names ("red") still work.
    #[test]
    fn test_inline_attributes_follow_tf() {
        let vars = AttrVars::tf_defaults();
        let d = |t: &str| decode_inline_attrs(t, &vars, true);
        assert_eq!(d("A@{Bu}bu@{n}N").unwrap(), "A\x1b[1;4mbu\x1b[0mN");
        assert_eq!(d("1@{B}b@{u}u@{n}N").unwrap(), "1\x1b[1mb\x1b[4mu\x1b[0mN", "codes add up");
        assert_eq!(d("B@{Cred}r@{x}x@{n}n").unwrap(), "B\x1b[31mrx\x1b[0mn", "@{{x}} changes nothing");
        assert_eq!(d("6@{rCgreen}rg@{}e").unwrap(), "6\x1b[7;32mrge\x1b[0m", "nor @{{}}; reset at the end");
        assert_eq!(d("E@@F@{B}bold").unwrap(), "E@F\x1b[1mbold\x1b[0m");
        assert_eq!(d("C@{h}hi@{n}D").unwrap(), "C\x1b[1mhi\x1b[0mD", "h is %hiliteattr");
        assert_eq!(d("@{red}r").unwrap(), "\x1b[31mr\x1b[0m", "Clay's older names");
        assert_eq!(d("5@{nonsense}z").unwrap_err(), "invalid display attribute 'o'");
        assert_eq!(decode_inline_attrs("5@{nonsense}z", &vars, false).unwrap(), "5z", "dropped when not strict");

        let mut engine = TfEngine::new();
        match execute_command(&mut engine, "/echo -aBu hi") {
            // The line carries its attributes along (for /recall -a), drawn in already.
            TfCommandResult::Effects(effects) => match effects.as_slice() {
                [super::super::effects::TfEffect::Output { text, attrs, plain, .. }] => {
                    assert!(text.contains("\x1b[1;4m") && crate::util::strip_ansi_codes(text) == "hi", "{text:?}");
                    assert_eq!((attrs.as_str(), plain.as_deref()), ("Bu", Some("hi")));
                }
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
        match execute_command(&mut engine, "/echo -p @{Bu}x") {
            TfCommandResult::Success(Some(t)) => assert_eq!(t, "\x1b[1;4mx\x1b[0m"),
            other => panic!("{other:?}"),
        }
        match execute_command(&mut engine, "/echo -p 5@{nonsense}z") {
            TfCommandResult::Error(e) => assert_eq!(e, "echo: invalid display attribute 'o'"),
            other => panic!("{other:?}"),
        }
        engine.set_global("hiliteattr", TfValue::String("u".to_string()));
        assert_eq!(
            crate::tf::expressions::evaluate(&mut engine, "decode_attr(\"@{h}x\", \"Bu\")").unwrap().to_string_value(),
            "\x1b[1;4m\x1b[4mx\x1b[0m\x1b[0m",
            "decode_attr: h follows %hiliteattr, and its attribute list is read as TF reads one"
        );
    }

    #[test]
    fn test_is_tf_command() {
        // Only / prefix is recognized as TF command
        assert!(is_tf_command("/quit"));
        assert!(is_tf_command("/set foo"));
        assert!(is_tf_command("  /echo hello"));
        assert!(!is_tf_command("#set foo bar"));  // # is not a command prefix
        assert!(!is_tf_command("say hello"));  // Plain text, not a command
    }

    /// TF-parity plan Job 23 (P2.8, docs): `/help commands` must (a) mention every
    /// name `is_tf_command_name` dispatches, and (b) mention no OTHER "/word" except
    /// a documented Clay-native-only command (verified against `main.rs::parse_command`)
    /// or the special `/tf<name>` prefix escape (`tfhelp`/`tfgag`, handled before the
    /// dispatch match in `execute_command_impl`). This is exactly the class of bug
    /// finding A called out - a stale command name (`/keybinds`) lingering in help text
    /// after the real command was renamed or removed - except automated, so it can't
    /// silently happen again.
    #[test]
    fn test_help_commands_matches_dispatch() {
        // Every literal name `is_tf_command_name`'s `matches!` accepts, pinned (the
        // `dokey_<name>` dynamic-prefix rule is excluded - not a fixed literal, and
        // none of its 35 individual names need their own mention in the help text).
        const DISPATCH_COMMANDS: &[&str] = &[
            ":", "adddiku", "addlp", "addlpp", "addtelnet", "addtiny", "addworld", "background", "bamf", "ban",
            "beep", "bind", "borg", "break", "cat", "cd", "changes", "cleardone", "clearfull", "clock", "connect",
            "connections", "core", "dc", "def", "disconnect", "do", "dokey", "done", "echo", "edit",
            "else", "elseif", "endif", "endpaste", "escape", "eval", "exit", "export", "expr", "false",
            "features", "fg", "finger", "first", "for", "gag", "getfile", "gpri", "grab", "help",
            "hilite", "histsize", "hook", "hpri", "if", "input", "insert", "isize", "ismacro", "isvar",
            "kecho", "kill", "l", "last", "lcd", "let", "limit", "list", "listdef", "listsockets", "liststreams",
            "listvar", "listworlds", "load", "loaded", "loadworld", "localecho", "log", "login", "lp", "lpquote",
            "man", "mecho", "more", "nogag", "nohilite", "nologin", "noquiet", "not", "nth", "partial",
            "paste", "prompt", "ps", "ptime", "purge", "purgeworld", "putfile", "pwd", "qecho", "quiet", "quit",
            "quitdone", "quote", "recall", "recordline", "redef", "relimit", "repeat", "replace", "require", "rest",
            "restrict", "result", "return", "runtime", "save", "saveworld", "say", "send", "set", "setenv",
            "sh", "shift", "shpause", "sockmload", "status_add", "status_defaults", "status_edit", "status_restore",
            "status_rm", "status_save", "sub", "substitute", "suspend", "sys", "telnet", "test",
            "then", "tick", "time", "toggle", "tr", "trig", "trigc", "trigger", "trigp", "trigpc",
            "true", "unbind", "undef", "undefn", "undeft", "ungag", "unhook", "unlimit", "unset", "untrig",
            "unworld", "ver", "version", "visual", "watchdog", "watchname", "while", "world", "wrap", "wrapspace",
            "xtitle",
        ];
        assert_eq!(DISPATCH_COMMANDS.len(), 170, "unexpected count - is_tf_command_name's own list changed size?");
        for name in DISPATCH_COMMANDS {
            assert!(is_tf_command_name(name),
                "{name:?} is pinned in DISPATCH_COMMANDS but is_tf_command_name doesn't \
                 recognize it - update this list to match reality");
        }

        // Genuinely real Clay-native (non-TF) commands this text legitimately mentions
        // (reachable via `main.rs::parse_command`), plus the `/tf<name>` prefix escape.
        const CLAY_NATIVE_ONLY: &[&str] = &[
            "actions", "chat", "dict", "dump", "flush", "font", "import", "info",
            "menu", "msdp", "mssp", "note", "notify", "pause", "reload", "remote", "server", "settings", "setup", "shell", "stats", "tag",
            "links", "map", "reach", "split", "testmusic", "tfgag", "tfhelp", "translate", "tts", "unban", "unsplit", "update",
            "urban", "url", "web", "window",
        ];

        let help_text = match cmd_help(&TfEngine::new(), "commands") {
            TfCommandResult::Success(Some(text)) => text,
            other => panic!("expected /help commands to return text, got {other:?}"),
        };

        let mut missing: Vec<&str> = DISPATCH_COMMANDS.iter().copied()
            .filter(|name| !help_text.contains(&format!("/{name}")))
            .collect();
        missing.sort();
        assert!(missing.is_empty(), "/help commands text is missing dispatched command(s): {missing:?}");

        let known: std::collections::HashSet<&str> = DISPATCH_COMMANDS.iter().copied()
            .chain(CLAY_NATIVE_ONLY.iter().copied())
            .collect();
        let mut unexpected: Vec<String> = Vec::new();
        for line in help_text.lines() {
            for tok in line.split_whitespace() {
                let Some(rest) = tok.strip_prefix('/') else { continue };
                let trimmed = rest.trim_end_matches(|c: char| ".,:;)".contains(c));
                let name = if trimmed.is_empty() && rest.starts_with(':') { ":" } else { trimmed };
                if name.is_empty() || name.contains('<') {
                    continue; // "<command>", "<port>" placeholders in prose
                }
                if !known.contains(name) {
                    unexpected.push(format!("{tok:?} (parsed name {name:?})"));
                }
            }
        }
        unexpected.sort();
        unexpected.dedup();
        assert!(unexpected.is_empty(),
            "/help commands mentions a name that is neither a dispatched TF command nor \
             listed in CLAY_NATIVE_ONLY - stale, renamed, or typo'd: {unexpected:#?}");
    }

    #[test]
    fn test_is_valid_var_name() {
        assert!(is_valid_var_name("foo"));
        assert!(is_valid_var_name("_bar"));
        assert!(is_valid_var_name("foo_bar_123"));
        assert!(!is_valid_var_name("123foo"));
        assert!(!is_valid_var_name("foo-bar"));
        assert!(!is_valid_var_name(""));
    }

    #[test]
    fn test_cmd_set() {
        let mut engine = TfEngine::new();

        // Set a variable
        let result = cmd_set(&mut engine, "foo bar");
        assert!(matches!(result, TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("foo").map(|v| v.to_string_value()), Some("bar".to_string()));

        // Set numeric
        cmd_set(&mut engine, "num 42");
        assert_eq!(engine.get_var("num").and_then(|v| v.to_int()), Some(42));

        // Invalid name
        let result = cmd_set(&mut engine, "123bad value");
        assert!(matches!(result, TfCommandResult::Error(_)));
    }

    /// Finding 19: /set and /let must not trim the value - leading and
    /// trailing spaces in the value are meaningful and TF keeps them.
    /// Verified directly against real tf 5.0 beta 8 (see
    /// `split_set_or_let_value`'s own doc comment for the exact cases).
    #[test]
    fn test_cmd_set_does_not_trim_value_finding_19() {
        let mut engine = TfEngine::new();

        // "name=value" form: value is everything after '=', verbatim.
        cmd_set(&mut engine, "foo= bar ");
        assert_eq!(engine.get_var("foo").map(|v| v.to_string_value()), Some(" bar ".to_string()));

        // A space before '=' makes the '=' itself part of the value (real
        // tf's own "'=' following space is part of value" warning case).
        cmd_set(&mut engine, "foo2 = bar2 ");
        assert_eq!(engine.get_var("foo2").map(|v| v.to_string_value()), Some("= bar2 ".to_string()));

        // "name value" form: exactly the separator whitespace is consumed;
        // trailing whitespace in the value is kept.
        cmd_set(&mut engine, "foo3 bar3 ");
        assert_eq!(engine.get_var("foo3").map(|v| v.to_string_value()), Some("bar3 ".to_string()));

        // Tab-aligned values (tf-lib's own color.tf idiom): the WHOLE run
        // of separator whitespace is consumed, however many characters.
        cmd_set(&mut engine, "foo4\t\t\tbar4   ");
        assert_eq!(engine.get_var("foo4").map(|v| v.to_string_value()), Some("bar4   ".to_string()));
    }

    /// Finding 19 for /let, and finding 20's ": /let always creates/updates
    /// the CURRENT local scope (unlike := - see
    /// `TfEngine::set_existing_or_global`'s doc comment).
    #[test]
    fn test_cmd_let_does_not_trim_value_and_stays_local() {
        let mut engine = TfEngine::new();

        // No local scope: /let falls back to global (existing `set_local`
        // behavior, unchanged by finding 20).
        cmd_let(&mut engine, "x=hello");
        assert_eq!(engine.global_vars.get("x"), Some(&TfValue::String("hello".to_string())));

        // lisp.tf's own /remove idiom: a leading space in the value,
        // produced by "%{_result} %{1}" when _result is empty, must
        // survive.
        engine.push_scope();
        engine.set_global("outer", TfValue::Integer(1));
        cmd_let(&mut engine, "_result= b");
        assert_eq!(
            engine.local_vars_stack.last().unwrap().get("_result").map(|v| v.to_string_value()),
            Some(" b".to_string())
        );
        // /let never touches an existing global of the same name, unlike :=.
        cmd_let(&mut engine, "outer=2");
        assert_eq!(engine.global_vars.get("outer"), Some(&TfValue::Integer(1)), "global must be untouched");
        assert_eq!(
            engine.local_vars_stack.last().unwrap().get("outer").map(|v| v.to_int()),
            Some(Some(2))
        );
        engine.pop_scope();
    }

    #[test]
    fn test_cmd_unset() {
        let mut engine = TfEngine::new();
        engine.set_global("foo", TfValue::String("bar".to_string()));

        let result = cmd_unset(&mut engine, "foo");
        assert!(matches!(result, TfCommandResult::Success(None)));
        assert!(engine.get_var("foo").is_none());

        // Unset nonexistent
        let result = cmd_unset(&mut engine, "nonexistent");
        assert!(matches!(result, TfCommandResult::Error(_)));
    }

    #[test]
    fn test_cmd_echo() {
        let mut engine = TfEngine::new();
        let result = cmd_echo(&mut engine, "Hello world");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "Hello world"),
            _ => panic!("Expected success with message"),
        }
    }

    /// What `/echo <args>` shows: returned as its result, or - for a line carrying
    /// attributes of its own (`-a`) - emitted as output with them.
    fn echo_text(engine: &mut TfEngine, args: &str) -> String {
        match cmd_echo(engine, args) {
            TfCommandResult::Success(Some(msg)) => msg,
            TfCommandResult::Success(None) => match engine.take_effects().pop() {
                Some(super::super::effects::TfEffect::Output { text, .. }) => text,
                other => panic!("Expected output for {:?}, got {:?}", args, other),
            },
            other => panic!("Expected Success for {:?}, got {:?}", args, other),
        }
    }

    #[test]
    fn test_cmd_echo_destination_flags_accepted_no_distinct_effect() {
        // -o (default), -e (error stream) and -A (alert stream) are all accepted and all
        // land as ordinary displayed text - Clay has no separate stream for /echo's
        // destination (see cmd_echo's own doc comment on -e specifically: real tf prints
        // "/echo -e %% text" as an ordinary "% text" line, so it must reach the caller as
        // Success(Some(_)), never TfCommandResult::Error).
        let mut engine = TfEngine::new();
        assert_eq!(echo_text(&mut engine, "-o plain"), "plain");
        // "%%" -> "%" is done by the substitution pass BEFORE cmd_echo ever sees the text
        // (variables::substitute_commands), not by cmd_echo itself - this only checks that
        // -e's own text reaches cmd_echo's output untouched, matching real tf's "-e" simply
        // choosing a destination stream rather than transforming the text.
        assert_eq!(echo_text(&mut engine, "-e %% Warning: conflicting defintions."), "%% Warning: conflicting defintions.");
        assert_eq!(echo_text(&mut engine, "-A alert text"), "alert text");
    }

    #[test]
    fn test_cmd_echo_raw_skips_attr_interpretation() {
        let mut engine = TfEngine::new();
        // Without -r, "@{n}" is interpreted (always-on default - see cmd_echo's own doc
        // comment on -p).
        assert_eq!(echo_text(&mut engine, "before @{n} after"), "before \x1b[0m after");
        // With -r, it must appear completely literally.
        assert_eq!(echo_text(&mut engine, "-r before @{n} after"), "before @{n} after");
        // -r bundled with another boolean flag in one token.
        assert_eq!(echo_text(&mut engine, "-pr literal @{n}"), "literal @{n}");
    }

    #[test]
    fn test_cmd_echo_a_attrs_wraps_message() {
        let mut engine = TfEngine::new();
        let msg = echo_text(&mut engine, "-aCred hello");
        assert!(msg.starts_with("\x1b[") && msg.ends_with("\x1b[0m"), "got {:?}", msg);
        assert!(msg.contains("hello"));
    }

    #[test]
    fn test_cmd_echo_w_world_emits_targeted_output() {
        use super::super::effects::TfEffect;
        let mut engine = TfEngine::new();
        // -w<world> (attached): emitted as output for that world, NOT returned directly.
        let result = cmd_echo(&mut engine, "-wOtherMUD hello there");
        assert!(matches!(result, TfCommandResult::Success(None)));
        let effects = engine.take_effects();
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            TfEffect::Output { text, world, .. } => {
                assert_eq!(text, "hello there");
                assert_eq!(world.as_deref(), Some("OtherMUD"));
            }
            other => panic!("Expected Output, got {:?}", other),
        }

        // Bare -w (blank world) means the current world - same as omitting -w entirely,
        // so it is returned directly, not emitted for another world.
        let result = cmd_echo(&mut engine, "-w hello there");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "hello there"),
            other => panic!("Expected Success(Some), got {:?}", other),
        }
        assert!(engine.take_effects().is_empty());
    }

    #[test]
    fn test_cmd_echo_end_of_options_marker() {
        let mut engine = TfEngine::new();
        // A message that itself begins with '-' needs the "-" end-of-options marker
        // (/help echo) so it isn't mistaken for a flag.
        assert_eq!(echo_text(&mut engine, "- -1 point penalty"), "-1 point penalty");
    }

    #[test]
    fn test_cmd_send() {
        let mut engine = TfEngine::new();

        // Simple send: no leading flag at all - the fast path, no ClayCommand round trip.
        let result = cmd_send(&mut engine, "say hello");
        match result {
            TfCommandResult::SendToMud(text) => assert_eq!(text, "say hello"),
            _ => panic!("Expected SendToMud"),
        }

        // Any recognized leading flag bounces the WHOLE, UNMODIFIED text to Clay's own
        // /send (Command::Send / parse_send_command), which already speaks TF's real
        // attached-flag grammar (-w<world>, no space) - not reimplemented a second time
        // here. This also means "-w TestWorld say hello" (space after -w) is bare -w
        // (current world) with "TestWorld say hello" as the literal message text, per real
        // tf's own -w[<world>] convention - NOT a Clay-specific "-w <world>" shorthand.
        let result = cmd_send(&mut engine, "-w TestWorld say hello");
        match result {
            TfCommandResult::ClayCommand(cmd) => assert_eq!(cmd, "/send -w TestWorld say hello"),
            _ => panic!("Expected ClayCommand"),
        }

        // The real TF attached form.
        let result = cmd_send(&mut engine, "-wTestWorld say hello");
        match result {
            TfCommandResult::ClayCommand(cmd) => assert_eq!(cmd, "/send -wTestWorld say hello"),
            _ => panic!("Expected ClayCommand"),
        }

        // New TF options (-W, -T<type>, -n, -h) all bounce the same way.
        for flagged in ["-W quit", "-Tmud who", "-n look", "-h say hi"] {
            match cmd_send(&mut engine, flagged) {
                TfCommandResult::ClayCommand(cmd) => assert_eq!(cmd, format!("/send {}", flagged)),
                other => panic!("Expected ClayCommand for {:?}, got {:?}", flagged, other),
            }
        }

        // A leading "-" that isn't one of send's own options is tf's error, never text for
        // the MUD (checked against real tf 2026-12-10: "send -1: invalid option"); `--`
        // ends the options, so the text can start with "-".
        match cmd_send(&mut engine, "-1 point penalty") {
            TfCommandResult::Error(e) => assert_eq!(e, "send: options: -hnW -T<string> -w<string>"),
            other => panic!("Expected the options line, got {:?}", other),
        }
        assert!(engine.take_effects().iter().any(|e| matches!(e, crate::tf::effects::TfEffect::Error { msg, .. } if msg == "send -1: invalid option")));
        match cmd_send(&mut engine, "-- -1 point penalty") {
            TfCommandResult::SendToMud(text) => assert_eq!(text, "-1 point penalty"),
            other => panic!("Expected SendToMud, got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_substitute_p_flag_accepted() {
        let mut engine = TfEngine::new();

        // -p is accepted (a no-op beyond parsing - see cmd_substitute's own doc comment):
        // "@{...}" is already interpreted unconditionally, with or without -p.
        assert!(matches!(cmd_substitute(&mut engine, "-p hello"), TfCommandResult::Success(None)));
        assert_eq!(engine.pending_substitution.as_ref().unwrap().text, "hello");

        // -p combined with -a<attrs>, either order.
        engine.pending_substitution = None;
        cmd_substitute(&mut engine, "-aCred -p @{n}hello");
        let sub = engine.pending_substitution.take().unwrap();
        assert_eq!(sub.attrs, "Cred");
        assert_eq!(sub.text, "\x1b[0mhello");
    }

    #[test]
    fn test_variable_substitution_in_command() {
        let mut engine = TfEngine::new();
        engine.set_global("target", TfValue::String("orc".to_string()));

        let result = execute_command(&mut engine, "/echo Attack the %{target}!");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "Attack the orc!"),
            _ => panic!("Expected success with substituted message"),
        }
    }

    #[test]
    fn test_echo_e_flag_lands_as_ordinary_echoed_text() {
        // Real tf prints "/echo -e %% text" as an ordinary "% text" line - -e must land as
        // Success(Some(_)) (echoed), never TfCommandResult::Error, and the top-level
        // substitution pass (not cmd_echo itself) is what turns "%%" into a literal "%".
        let mut engine = TfEngine::new();
        let result = execute_command(&mut engine, "/echo -e %% Warning: conflicting defintions.");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "% Warning: conflicting defintions."),
            other => panic!("Expected Success(Some), got {:?}", other),
        }
    }

    #[test]
    fn test_invoke_macro_by_name() {
        use super::super::TfMacro;

        let mut engine = TfEngine::new();

        // Define a simple macro
        engine.macros.push(TfMacro {
            name: "greet".to_string(),
            body: "/echo Hello there!".to_string(),
            ..Default::default()
        });

        // Invoke it by name
        let result = execute_command(&mut engine, "/greet");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "Hello there!"),
            _ => panic!("Expected success with message, got {:?}", result),
        }
    }

    #[test]
    fn test_quote_inside_macro_body_is_no_longer_swallowed() {
        // Finding 14 / grep.tf's own shape (/_fgrep + /fgrep): a macro's body issues a
        // synchronous /quote -S <prefix> `<TF_cmd>, whose auto-Exec disposition (a <pre>
        // defaults disposition to "exec" - /help quote) runs "<prefix><captured line>" as
        // a real command. aggregate_results_with_engine used to hit its `_ => {}`
        // catch-all and silently drop the whole TfCommandResult::Quote whenever /quote was
        // called from INSIDE a macro body, so none of this ever actually ran. It must now
        // resolve in-engine and fold the exec'd command's own output back into this call's
        // result.
        use super::super::TfMacro;
        let mut engine = TfEngine::new();
        engine.macros.push(TfMacro {
            name: "echoback".to_string(),
            body: "/echo got: %*".to_string(),
            ..Default::default()
        });
        engine.macros.push(TfMacro {
            name: "runner".to_string(),
            body: "/quote -S /echoback `/echo captured".to_string(),
            ..Default::default()
        });

        let result = execute_command(&mut engine, "/runner");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "got: captured"),
            other => panic!("Expected Success(Some(\"got: captured\")), got {:?}", other),
        }
    }

    #[test]
    fn test_quote_send_disposition_inside_macro_body_goes_to_the_app() {
        // A -S quote's sends are the App's to make (it knows the world and %qecho).
        use super::super::TfMacro;
        let mut engine = TfEngine::new();
        engine.macros.push(TfMacro {
            name: "sayit".to_string(),
            body: "/quote -S -dsend `/echo look".to_string(),
            ..Default::default()
        });

        match execute_command(&mut engine, "/sayit") {
            TfCommandResult::Quote { lines, disposition, timing, .. } => {
                assert_eq!(lines, vec!["look".to_string()]);
                assert_eq!(disposition, super::super::QuoteDisposition::Send);
                assert_eq!(timing, super::super::QuoteTiming::Sync);
            }
            other => panic!("Expected the quote to reach the App, got {:?}", other),
        }
    }

    #[test]
    fn test_quote_needing_app_bounces_upward_from_macro_body() {
        // A /quote this function genuinely cannot finish itself (here: a scheduled delay)
        // must propagate outward as a real TfCommandResult::Quote, not be silently dropped
        // or half-resolved - exactly like a nested /return/Result already does.
        use super::super::TfMacro;
        let mut engine = TfEngine::new();
        engine.macros.push(TfMacro {
            name: "delayed".to_string(),
            body: "/quote -1 -decho `/echo hello".to_string(),
            ..Default::default()
        });

        match execute_command(&mut engine, "/delayed") {
            TfCommandResult::Quote { timing, pid, .. } => {
                assert_eq!(timing, super::super::QuoteTiming::Every { interval: std::time::Duration::from_secs(1), given: true });
                assert!(pid.is_some(), "a background quote is a process");
            }
            other => panic!("Expected the unresolved Quote to bounce upward, got {:?}", other),
        }
    }

    #[test]
    fn test_invoke_macro_case_insensitive() {
        use super::super::TfMacro;

        let mut engine = TfEngine::new();

        engine.macros.push(TfMacro {
            name: "MyMacro".to_string(),
            body: "/echo Works!".to_string(),
            ..Default::default()
        });

        // Should work with different cases
        let result = execute_command(&mut engine, "/mymacro");
        assert!(matches!(result, TfCommandResult::Success(Some(_))));

        let result = execute_command(&mut engine, "/MYMACRO");
        assert!(matches!(result, TfCommandResult::Success(Some(_))));
    }

    #[test]
    fn test_unknown_command_when_no_macro() {
        let mut engine = TfEngine::new();

        // /nonexistent is not a TF command or macro, so it goes to Clay
        let result = execute_command(&mut engine, "/nonexistent");
        assert!(matches!(result, TfCommandResult::ClayCommand(_)));
    }

    /// Plan Job 14c: default `/listvar` output (and `-g`/`-x`) is real tf's
    /// own reloadable "/set NAME=value" / "/setenv NAME=value" form
    /// (verified directly against real tf - Clay used to print "NAME =
    /// value", which real tf never does); `-s` names only, `-v` values
    /// only; a `<name>` pattern filters by name, an optional `<value>`
    /// pattern also filters by value; silent (no output) when nothing
    /// matches.
    #[test]
    fn test_listvar_default_form_and_filters() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/set fooA bar");
        execute_command(&mut engine, "/setenv fooB exported_val");

        match execute_command(&mut engine, "/listvar foo*") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "/set fooA=bar\n/setenv fooB=exported_val");
            }
            other => panic!("got {:?}", other),
        }

        match execute_command(&mut engine, "/listvar -g foo*") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "/set fooA=bar"),
            other => panic!("got {:?}", other),
        }
        match execute_command(&mut engine, "/listvar -x foo*") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "/setenv fooB=exported_val"),
            other => panic!("got {:?}", other),
        }
        match execute_command(&mut engine, "/listvar -s foo*") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "fooA\nfooB"),
            other => panic!("got {:?}", other),
        }
        match execute_command(&mut engine, "/listvar -v foo*") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "bar\nexported_val"),
            other => panic!("got {:?}", other),
        }
        // <name> <value> - both patterns must match.
        match execute_command(&mut engine, "/listvar foo* ba?") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "/set fooA=bar"),
            other => panic!("got {:?}", other),
        }
        match execute_command(&mut engine, "/listvar foo* zzz") {
            TfCommandResult::Success(None) => {}
            other => panic!("expected silent no-match, got {:?}", other),
        }
    }

    /// Job 15b-i: `/help listvar` - "The return value of /listvar is the
    /// number of variables listed" (verified directly against real tf: a
    /// single match leaves %?=1, three matches leave %?=3, no match
    /// leaves %?=0) - `cmd_listvar` used to take `&TfEngine` (not `&mut`)
    /// and so could never set %? at all, leaving stdlib.tf's own "isvar"
    /// macro (`/listvar -msimple -- %*`, no explicit /return) always
    /// reading whatever the PRECEDING command in its body left %? at.
    #[test]
    fn test_listvar_sets_question_mark_to_match_count() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/set fooA=1");
        execute_command(&mut engine, "/set fooB=2");
        execute_command(&mut engine, "/set fooC=3");

        execute_command(&mut engine, "/listvar -msimple -- fooA");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));

        execute_command(&mut engine, "/listvar foo*");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(3));

        execute_command(&mut engine, "/listvar no_such_var_xyz");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));
    }

    /// Job 15b-i: a bare "--" ends option parsing (real tf's own
    /// getopt(3)-style convention, needed so a <name> pattern that itself
    /// starts with "-" can never be misread as more flags) - verified
    /// directly against real tf: "/listvar -msimple -- HOME" matches HOME
    /// (leaving %?=1), not "--" itself as a literal (nonexistent) pattern.
    /// `cmd_listvar`'s option loop used to have no such case, so "--"
    /// consumed only its own first '-' and left "- HOME" as the <name>
    /// pattern (matching nothing).
    #[test]
    fn test_listvar_double_dash_ends_options() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/set myvar=1");
        execute_command(&mut engine, "/listvar -msimple -- myvar");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));
    }

    /// Job 15b-i: real tf's own "/ismacro" (a stdlib.tf macro, `/def -i
    /// ismacro = /test tfclose("o")%; /@list -s -i %{*-@}`) hardcodes
    /// "-i" ahead of whatever the caller passes, so it matches an
    /// INVISIBLE macro even when the caller's own args never mention
    /// invisibility at all - verified directly against real tf (`/def -i
    /// foo = ...` then a bare `/ismacro foo`, no "-i" of its own, leaves
    /// %? nonzero). Clay's native `/ismacro` command used to pass the
    /// caller's args straight through with no such default, silently
    /// excluding every invisible macro - which is how spedwalk.tf's own
    /// invisible `~speedwalk` hook macro (defined with `-ip%{maxpri}`)
    /// went unseen by `/if /ismacro ~speedwalk%; /then ...`.
    #[test]
    fn test_ismacro_finds_invisible_macros_by_default() {
        let mut engine = TfEngine::new();
        // A decoy macro first, so "foo"'s own sequence number is nonzero -
        // otherwise %?'s "found, sequence 0" and "not found" (also 0)
        // outcomes would be indistinguishable.
        engine.add_macro(macros::parse_def("decoy = /echo decoy").unwrap());
        let foo_seq = engine.add_macro(macros::parse_def("-i foo = /echo hi").unwrap());
        let result = builtins::cmd_ismacro(&mut engine, "foo");
        assert!(matches!(result, TfCommandResult::Success(None)), "{:?}", result);
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(foo_seq as i64));

        // An explicit "-I" (only-invisible) from the caller still applies
        // normally - forcing "-i" ahead of it must not prevent that.
        engine.add_macro(macros::parse_def("visible = /echo bye").unwrap());
        builtins::cmd_ismacro(&mut engine, "-I visible");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));
    }

    #[test]
    fn test_def_command_body_parsing() {
        let mut engine = TfEngine::new();

        // Define a macro using /def command
        let result = execute_command(&mut engine, "/def foo = bar");
        assert!(matches!(result, TfCommandResult::Success(_)));

        // Check the macro was defined correctly
        let macro_def = engine.macros.iter().find(|m| m.name == "foo").unwrap();
        assert_eq!(macro_def.name, "foo");
        assert_eq!(macro_def.body, "bar", "Body should be 'bar', not '= bar'");
    }

    #[test]
    fn test_def_and_invoke_macro() {
        let mut engine = TfEngine::new();

        // Define a macro that echoes
        let result = execute_command(&mut engine, "/def greet = /echo Hello World");
        assert!(matches!(result, TfCommandResult::Success(_)));

        // Verify the body doesn't include the =
        let macro_def = engine.macros.iter().find(|m| m.name == "greet").unwrap();
        assert_eq!(macro_def.body, "/echo Hello World");

        // Invoke the macro
        let result = execute_command(&mut engine, "/greet");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "Hello World"),
            _ => panic!("Expected success with 'Hello World', got {:?}", result),
        }
    }

    #[test]
    fn test_macro_with_arguments() {
        let mut engine = TfEngine::new();

        // Define a macro that uses %* (all arguments)
        execute_command(&mut engine, "/def say_all = /echo You said: %*");

        // Invoke the macro with arguments
        let result = execute_command(&mut engine, "/say_all hello world");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "You said: hello world"),
            _ => panic!("Expected success with 'You said: hello world', got {:?}", result),
        }

        // Define a macro that uses positional parameters
        execute_command(&mut engine, "/def greet_person = /echo Hello %1, you are %2");

        // Invoke with arguments
        let result = execute_command(&mut engine, "/greet_person Alice great");
        match result {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "Hello Alice, you are great"),
            _ => panic!("Expected success, got {:?}", result),
        }
    }

    #[test]
    fn test_macro_sequence_numbers() {
        let mut engine = TfEngine::new();

        // Define several macros
        execute_command(&mut engine, "/def first = one");
        execute_command(&mut engine, "/def second = two");
        execute_command(&mut engine, "/def third = three");

        // Check sequence numbers
        let first = engine.macros.iter().find(|m| m.name == "first").unwrap();
        let second = engine.macros.iter().find(|m| m.name == "second").unwrap();
        let third = engine.macros.iter().find(|m| m.name == "third").unwrap();

        assert_eq!(first.sequence_number, 0);
        assert_eq!(second.sequence_number, 1);
        assert_eq!(third.sequence_number, 2);

        // Redefine a macro - should keep its original sequence number
        execute_command(&mut engine, "/def second = two_updated");
        let second = engine.macros.iter().find(|m| m.name == "second").unwrap();
        assert_eq!(second.sequence_number, 1, "Redefining a macro should preserve its sequence number");
        assert_eq!(second.body, "two_updated");

        // Check /list output contains sequence numbers
        let list_output = super::super::macros::list_macros(&engine, None, false);
        assert!(list_output.contains("0: /def"), "List should contain sequence number 0");
        assert!(list_output.contains("1: /def"), "List should contain sequence number 1");
        assert!(list_output.contains("2: /def"), "List should contain sequence number 2");
    }

    /// As real tf: a reserved word can't name a macro; one of TF's builtins can, with a
    /// warning (a gagging CONFLICT hook hides it); a local hiding a global warns too
    /// (SHADOW).
    #[test]
    fn test_reserved_conflict_and_shadow() {
        use super::super::effects::TfEffect;
        let mut engine = TfEngine::new();
        match execute_command(&mut engine, "/def set = /echo x") {
            TfCommandResult::Error(e) => assert_eq!(e, "DEF: \"set\" is a reserved word."),
            other => panic!("{:?}", other),
        }
        assert!(!engine.macros.iter().any(|m| m.name == "set"));
        let errors = |engine: &mut TfEngine, line: &str| -> Vec<String> {
            engine.run(line).into_iter().filter_map(|e| match e { TfEffect::Error { msg, .. } => Some(msg), _ => None }).collect()
        };
        assert_eq!(errors(&mut engine, "/def dc = /echo x"), ["DEF: warning: macro \"dc\" conflicts with the builtin command."]);
        assert!(errors(&mut engine, "/def kecho = /echo x").is_empty(), "/kecho is a TF library macro, not a builtin");
        engine.execute("/def -ag -hCONFLICT quiet = /@echo hidden");
        assert!(errors(&mut engine, "/def quit = /echo x").is_empty(), "a gagging CONFLICT hook hides it");

        engine.set_global("gv", TfValue::Integer(1));
        engine.execute("/def shadow = /let gv=2%; /let other=3");
        assert_eq!(errors(&mut engine, "/shadow"), ["Warning:  Local variable \"gv\" overshadows global variable of same name."]);
    }

    #[test]
    fn test_def_preserves_body() {
        let mut engine = TfEngine::new();

        // Define a macro with %R and other variables in the body
        // The body should be preserved literally for later substitution when executed
        execute_command(&mut engine, "/def random = /echo -- %R");
        execute_command(&mut engine, "/def probe = /echo %1 %* %L %myvar");

        let random = engine.macros.iter().find(|m| m.name == "random").unwrap();
        assert_eq!(random.body, "/echo -- %R", "Body should preserve %R literally");

        let test = engine.macros.iter().find(|m| m.name == "probe").unwrap();
        assert_eq!(test.body, "/echo %1 %* %L %myvar", "Body should preserve all variables");

        // When a macro is EXECUTED (not defined), variables are substituted
        // This is handled by execute_macro, not by /def parsing
    }

    #[test]
    fn test_nameless_def_always_creates_a_new_macro() {
        // TF allows /def -t/-b/-B/-h with no name (finding C.9); such macros are
        // addressed only by number, and - unlike named macros - a second nameless
        // /def must never be treated as a redefinition of the first.
        let mut engine = TfEngine::new();

        let r1 = execute_command(&mut engine, r#"/def -t"pat" = /echo a"#);
        assert!(matches!(r1, TfCommandResult::Success(None)), "unexpected result: {:?}", r1);
        let r2 = execute_command(&mut engine, r#"/def -t"pat" = /echo b"#);
        assert!(matches!(r2, TfCommandResult::Success(None)), "unexpected result: {:?}", r2);

        let nameless: Vec<_> = engine.macros.iter().filter(|m| m.name.is_empty()).collect();
        assert_eq!(nameless.len(), 2,
            "each nameless /def must create a distinct macro, never a redefinition: {:?}",
            engine.macros.iter().map(|m| (&m.name, &m.body)).collect::<Vec<_>>());
        // Distinct sequence numbers confirm they're genuinely separate macros.
        assert_ne!(nameless[0].sequence_number, nameless[1].sequence_number);
    }

    #[test]
    fn test_nameless_binding_fires_through_get_binding() {
        // A nameless -B/-b macro has no name to re-invoke by, so cmd_def binds the key
        // directly to the macro's body instead (see cmd_def's keybinding registration
        // comment). Verify the binding round-trips through hooks::get_binding, the same
        // lookup input_handler.rs uses for a pressed key.
        let mut engine = TfEngine::new();
        let result = execute_command(&mut engine, r#"/def -B"F5" = /echo pressed"#);
        assert!(matches!(result, TfCommandResult::Success(None)), "unexpected result: {:?}", result);

        assert_eq!(hooks::get_binding(&engine, "F5"), Some("/echo pressed".to_string()));

        // A named macro's -b/-B binding binds to a call of the macro (the binding runs
        // as a macro body).
        let result = execute_command(&mut engine, r#"/def -B"F6" named = /echo named"#);
        assert!(matches!(result, TfCommandResult::Success(None)), "unexpected result: {:?}", result);
        assert_eq!(hooks::get_binding(&engine, "F6"), Some("/named".to_string()));
    }

    #[test]
    fn test_macro_while_loop_count() {
        // /def count = /let i=1%; /while (i <= {1}) /echo num: %{i}%; /let i=$[i + 1]%; /done
        // /count 10 → "num: 1" through "num: 10"
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def count =  /let i=1%;  /while (i <= {1})  /echo num: %{i}%;  /let i=$[i + 1]%; /done");

        let result = execute_command(&mut engine, "/count 10");
        match result {
            TfCommandResult::Success(Some(msg)) => {
                let lines: Vec<&str> = msg.lines().collect();
                assert_eq!(lines.len(), 10, "Expected 10 lines, got {}: {:?}", lines.len(), lines);
                for i in 1..=10 {
                    assert_eq!(lines[i - 1], format!("num: {}", i),
                        "Line {} should be 'num: {}', got '{}'", i, i, lines[i - 1]);
                }
            }
            other => panic!("Expected success with num output, got {:?}", other),
        }

        // Also test with plain text (SendToMud), each send in order
        execute_command(&mut engine, "/def count2 =  /let i=1%;  /while (i <= {1})  think num: %{i}%;  /let i=$[i + 1]%; /done");
        let mut effects = Vec::new();
        super::super::effects::push_result_effects(execute_command(&mut engine, "/count2 10"), &mut effects);
        let cmds: Vec<String> = effects.into_iter().filter_map(|e| match e {
            super::super::effects::TfEffect::Send { text, .. } => Some(text),
            _ => None,
        }).collect();
        assert_eq!(cmds.len(), 10, "Expected 10 sends, got {:?}", cmds);
        for i in 1..=10 {
            assert_eq!(cmds[i - 1], format!("think num: {}", i));
        }
    }

    #[test]
    fn test_macro_while_shift() {
        // /def w = /while ({#}) /echo # %1%; /shift%; /done
        // /w global 8bit → "# global" then "# 8bit"
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def w = /while ({#}) /echo # %1%; /shift%; /done");

        let result = execute_command(&mut engine, "/w global 8bit");
        match result {
            TfCommandResult::Success(Some(msg)) => {
                let lines: Vec<&str> = msg.lines().collect();
                assert_eq!(lines.len(), 2, "Expected 2 lines, got {}: {:?}", lines.len(), lines);
                assert_eq!(lines[0], "# global");
                assert_eq!(lines[1], "# 8bit");
            }
            other => panic!("Expected success with world output, got {:?}", other),
        }
    }

    /// Plan Job 14c: `/shift [n]` shifts by `n` (default 1), clamped to the
    /// argument count rather than erroring (verified directly against real
    /// tf: `/shift 5` with only 3 positional params leaves zero).
    #[test]
    fn test_shift_with_count() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def w2 = /shift 2%; /echo #=%{#} star=%*");
        match execute_command(&mut engine, "/w2 a b c d") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "#=2 star=c d"),
            other => panic!("got {:?}", other),
        }

        execute_command(&mut engine, "/def w5 = /shift 5%; /echo #=%{#} star=%*");
        match execute_command(&mut engine, "/w5 a b c") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "#=0 star="),
            other => panic!("got {:?}", other),
        }
    }

    /// Plan Job 14c: `/break 2` inside a nested `/while` unwinds BOTH loops
    /// (`/help break`: "unconditionally terminates the nearest enclosing
    /// /WHILE loop. If <n> is specified, it will break out of <n> enclosing
    /// /WHILE loops") - it does not terminate the enclosing macro itself,
    /// so a command after the outer loop's /done still runs.
    #[test]
    fn test_break_2_unwinds_two_nested_while_loops() {
        // Verified via variable state (i, j) rather than echoed text: a
        // `/break N` with N > 1 that crosses an aggregation boundary loses
        // any Success text echoed earlier in that same iteration (see the
        // matching arm in `aggregate_results_with_engine`'s own doc comment
        // - the same documented trade-off `/return`/`/result` already have)
        // but variable side effects are unaffected either way, and are a
        // more direct check of exactly how many iterations actually ran.
        //
        // Without i incrementing (never reached: `/break 2` fires from
        // inside the inner loop, before the outer loop's own `/let
        // i=$[i+1]`) and with j incrementing once before the break check
        // trips on its second inner iteration, the expected final state
        // after both loops unwind is i=0, j=1 - proving the outer loop
        // never got past its first iteration either.
        let mut engine = TfEngine::new();
        execute_command(&mut engine,
            "/def bt = /let i=0%; \
             /while (i < 3) \
               /let j=0%; \
               /while (j < 3) \
                 /if (j == 1) /break 2%; /endif%; \
                 /let j=$[j+1]%; \
               /done%; \
               /let i=$[i+1]%; \
             /done%; \
             /echo after-loops i=%{i} j=%{j}"
        );

        match execute_command(&mut engine, "/bt") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "after-loops i=0 j=1",
                    "break 2 should stop both loops on the inner loop's second \
                     iteration, but let the macro body continue past the outer /done");
            }
            other => panic!("got {:?}", other),
        }
    }

    /// Same nested shape, but a bare `/break` (no count) only unwinds the
    /// INNER loop - the outer loop keeps running its remaining iterations.
    #[test]
    fn test_bare_break_unwinds_only_the_inner_loop() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine,
            "/def bt1 = /let i=0%; \
             /while (i < 2) \
               /let j=0%; \
               /while (j < 3) \
                 /if (j == 1) /break%; /endif%; \
                 /echo i=%{i} j=%{j}%; \
                 /let j=$[j+1]%; \
               /done%; \
               /let i=$[i+1]%; \
             /done"
        );

        match execute_command(&mut engine, "/bt1") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "i=0 j=0\ni=1 j=0",
                    "a bare /break should only stop the inner loop each time, \
                     letting the outer loop run both its iterations");
            }
            other => panic!("got {:?}", other),
        }
    }

    // =======================================================================
    // /list and /purge macro-option filters (finding C.4, plan step P1.5,
    // Job 7). Each idiom below is taken directly from real TinyFugue's own
    // stdlib.tf/alias.tf/color.tf ("/@list"/"/@purge" is tested here as plain
    // "list"/"purge" - the "/@" builtin-bypass prefix itself is Job 8).
    // =======================================================================

    #[test]
    fn test_cmd_purge_by_name_leaves_other_macros() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("keep = /echo keep").unwrap());
        engine.add_macro(macros::parse_def("drop = /echo drop").unwrap());

        let result = cmd_purge(&mut engine, "drop");
        assert!(matches!(result, TfCommandResult::Success(None)), "/purge must be silent, matching real TF: {result:?}");
        assert!(engine.macros.iter().any(|m| m.name == "keep"));
        assert!(!engine.macros.iter().any(|m| m.name == "drop"));
    }

    #[test]
    fn test_cmd_purge_glob_pattern_leaves_non_matching() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("a1 = /echo a1").unwrap());
        engine.add_macro(macros::parse_def("a2 = /echo a2").unwrap());
        engine.add_macro(macros::parse_def("keep = /echo keep").unwrap());

        cmd_purge(&mut engine, "-mglob a*");

        assert!(!engine.macros.iter().any(|m| m.name == "a1"));
        assert!(!engine.macros.iter().any(|m| m.name == "a2"));
        assert!(engine.macros.iter().any(|m| m.name == "keep"));
    }

    #[test]
    fn test_cmd_purge_bare_keeps_invisible_macros() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-i secret = /echo hi").unwrap());
        engine.add_macro(macros::parse_def("visible = /echo bye").unwrap());

        cmd_purge(&mut engine, "");

        assert!(engine.macros.iter().any(|m| m.name == "secret"), "bare /purge must not delete invisible macros");
        assert!(!engine.macros.iter().any(|m| m.name == "visible"));
    }

    #[test]
    fn test_field_filter_t_empty_selects_only_triggerless_macros() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def(r#"-t"foo" triggered = /echo t"#).unwrap());
        engine.add_macro(macros::parse_def("plain = /echo p").unwrap());

        match cmd_list(&mut engine, "-mglob -t{}") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("plain"), "expected the trigger-less macro listed: {msg}");
                assert!(!msg.contains("triggered"), "a macro WITH a trigger must not match -t{{}}: {msg}");
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_hook_filter_h0_selects_only_hookless_macros() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-hCONNECT hooked = /echo h").unwrap());
        engine.add_macro(macros::parse_def("plain = /echo p").unwrap());

        match cmd_list(&mut engine, "-mglob -h0") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("plain"));
                assert!(!msg.contains("hooked"));
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_bare_dash_ends_option_parsing_for_dash_prefixed_name() {
        let mut engine = TfEngine::new();
        // No macro is actually named "-weird" here - this only proves "-weird"
        // parses as a <name> pattern (via the "-" end-of-options marker)
        // instead of erroring out as an unrecognised option cluster.
        let result = cmd_list(&mut engine, "-mglob - -weird");
        assert!(matches!(result, TfCommandResult::Success(_)), "expected success, got {result:?}");
    }

    #[test]
    fn test_list_short_invisible_glob_alias_body() {
        // alias.tf: /list -s -i -mglob ~alias_body_*
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-i ~alias_body_greet = /echo hi %1").unwrap());
        engine.add_macro(macros::parse_def("-i ~alias_body_bye = /echo bye").unwrap());
        engine.add_macro(macros::parse_def("other = /echo other").unwrap());

        match cmd_list(&mut engine, "-s -i -mglob ~alias_body_*") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("~alias_body_greet"));
                assert!(msg.contains("~alias_body_bye"));
                assert!(!msg.contains("other"));
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_list_only_invisible_excludes_visible_same_name() {
        // alias.tf: /@list -s -I -mglob x (tested here as plain "list ...")
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("x = /echo visible-x").unwrap());
        match cmd_list(&mut engine, "-s -I -mglob x") {
            // Nothing listed: silent, as in real tf.
            TfCommandResult::Success(None) => {}
            other => panic!("a visible macro must not satisfy -I (expected an empty listing): {other:?}"),
        }

        engine.macros.clear();
        engine.add_macro(macros::parse_def("-i x = /echo invisible-x").unwrap());
        match cmd_list(&mut engine, "-s -I -mglob x") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains('x'), "expected the invisible macro to be listed: {msg}");
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_purge_invisible_regexp_color_on_off() {
        // color.tf: /purge -i -mregexp ^color_(on|off)$
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-i color_on = /echo on").unwrap());
        engine.add_macro(macros::parse_def("-i color_off = /echo off").unwrap());
        engine.add_macro(macros::parse_def("-i color_middle = /echo mid").unwrap());
        engine.add_macro(macros::parse_def("keep = /echo keep").unwrap());

        cmd_purge(&mut engine, r#"-i -mregexp ^color_(on|off)$"#);

        assert!(!engine.macros.iter().any(|m| m.name == "color_on"));
        assert!(!engine.macros.iter().any(|m| m.name == "color_off"));
        assert!(engine.macros.iter().any(|m| m.name == "color_middle"), "the regexp anchors must not over-match");
        assert!(engine.macros.iter().any(|m| m.name == "keep"));
    }

    #[test]
    fn test_purge_glob_alternation_retry_macros() {
        // stdlib.tf retry_off: /purge -mglob {~retry_fail_*|~retry_succ_*}
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("~retry_fail_1 = /echo f").unwrap());
        engine.add_macro(macros::parse_def("~retry_succ_1 = /echo s").unwrap());
        engine.add_macro(macros::parse_def("~retry_other = /echo o").unwrap());

        cmd_purge(&mut engine, "-mglob {~retry_fail_*|~retry_succ_*}");

        assert!(!engine.macros.iter().any(|m| m.name == "~retry_fail_1"));
        assert!(!engine.macros.iter().any(|m| m.name == "~retry_succ_1"));
        assert!(engine.macros.iter().any(|m| m.name == "~retry_other"));
    }

    #[test]
    fn test_purge_only_invisible_alias_call_macros() {
        // alias.tf purgealias: /purge -I ~alias_call_*
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-i ~alias_call_greet = /echo g").unwrap());
        engine.add_macro(macros::parse_def("~alias_call_visible = /echo v").unwrap());
        engine.add_macro(macros::parse_def("keep = /echo k").unwrap());

        cmd_purge(&mut engine, "-I ~alias_call_*");

        assert!(!engine.macros.iter().any(|m| m.name == "~alias_call_greet"));
        assert!(engine.macros.iter().any(|m| m.name == "~alias_call_visible"), "-I must not touch a visible macro even if the name matches");
        assert!(engine.macros.iter().any(|m| m.name == "keep"));
    }

    #[test]
    fn test_list_plain_defs_no_trigger_no_bind_no_hook() {
        // stdlib.tf listdef: /list -mglob -h0 -b{} -t{} ?*
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("plain = /echo p").unwrap());
        engine.add_macro(macros::parse_def(r#"-t"foo" triggered = /echo t"#).unwrap());
        engine.add_macro(macros::parse_def("-b'^A' bound = /echo b").unwrap());
        engine.add_macro(macros::parse_def("-hCONNECT hooked = /echo h").unwrap());

        match cmd_list(&mut engine, "-mglob -h0 -b{} -t{} ?*") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("plain"));
                assert!(!msg.contains("triggered"));
                assert!(!msg.contains("bound"));
                assert!(!msg.contains("hooked"));
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_list_fullhilite_style_filter() {
        // stdlib.tf listfullhilite: /list -mglob -h0 -b{} -t'pat' -aurfdhbBC0
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def(r#"-mglob -aur -t"pat" hilited = /echo h"#).unwrap());
        engine.add_macro(macros::parse_def(r#"-mglob -t"pat" plain_trigger = /echo p"#).unwrap());
        engine.add_macro(macros::parse_def(r#"-mglob -aur -t"other" wrong_pattern = /echo w"#).unwrap());

        match cmd_list(&mut engine, "-mglob -h0 -b{} -t'pat' -aurfdhbBC0") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("hilited"));
                assert!(!msg.contains("plain_trigger"), "no attributes must not satisfy -aurfdhbBC0: {msg}");
                assert!(!msg.contains("wrong_pattern"), "trigger 'other' must not match -t'pat': {msg}");
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_purge_bare_dash_then_wildcard_purgedef() {
        // stdlib.tf purgedef: /purge -mglob -h0 -b{} - ?*
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("plain = /echo p").unwrap());
        engine.add_macro(macros::parse_def("-hCONNECT hooked = /echo h").unwrap());

        cmd_purge(&mut engine, "-mglob -h0 -b{} - ?*");

        assert!(!engine.macros.iter().any(|m| m.name == "plain"), "purgedef must remove an ordinary macro");
        assert!(engine.macros.iter().any(|m| m.name == "hooked"), "a hooked macro must survive -h0");
    }

    #[test]
    fn test_list_hook_event_connect() {
        // stdlib.tf listhook idiom: /list -mglob -h'CONNECT'
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-hCONNECT on_connect = /echo c").unwrap());
        engine.add_macro(macros::parse_def("-hDISCONNECT on_disconnect = /echo d").unwrap());
        engine.add_macro(macros::parse_def("plain = /echo p").unwrap());

        match cmd_list(&mut engine, "-mglob -h'CONNECT'") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("on_connect"));
                assert!(!msg.contains("on_disconnect"));
                assert!(!msg.contains("plain"));
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_list_hook_event_with_pattern_filter() {
        // Job 10: -h"EVENT pattern" now filters on the macro's own hook
        // pattern too, not just the event.
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-h\"SEND greet*\" g = /echo g").unwrap());
        engine.add_macro(macros::parse_def("-h\"SEND bye*\" b = /echo b").unwrap());
        engine.add_macro(macros::parse_def("-hSEND anypat = /echo a").unwrap());

        match cmd_list(&mut engine, "-h\"SEND greet*\"") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("= /echo g"));
                assert!(!msg.contains("= /echo b"));
                assert!(!msg.contains("= /echo a"));
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_unhook_with_pattern_removes_only_exact_match() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-h\"SEND greet*\" g = /echo g").unwrap());
        engine.add_macro(macros::parse_def("-h\"SEND bye*\" b = /echo b").unwrap());

        let result = cmd_unhook(&mut engine, "SEND greet*");
        assert!(matches!(result, TfCommandResult::Success(None)), "got {result:?}");
        assert!(!engine.macros.iter().any(|m| m.name == "g"), "g should be removed");
        assert!(engine.macros.iter().any(|m| m.name == "b"), "b must survive");
    }

    #[test]
    fn test_unhook_without_pattern_removes_all_for_event() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-h\"SEND greet*\" g = /echo g").unwrap());
        engine.add_macro(macros::parse_def("-h\"SEND bye*\" b = /echo b").unwrap());
        engine.add_macro(macros::parse_def("-hCONNECT c = /echo c").unwrap());

        let result = cmd_unhook(&mut engine, "SEND");
        assert!(matches!(result, TfCommandResult::Success(None)), "got {result:?}");
        assert!(!engine.macros.iter().any(|m| m.hook == Some(TfHookEvent::Send)));
        assert!(engine.macros.iter().any(|m| m.name == "c"), "CONNECT hook must survive an /unhook SEND");
    }

    #[test]
    fn test_unhook_pattern_no_match_errors() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-h\"SEND greet*\" g = /echo g").unwrap());

        let result = cmd_unhook(&mut engine, "SEND nomatch*");
        assert!(matches!(result, TfCommandResult::Error(_)), "got {result:?}");
        assert!(engine.macros.iter().any(|m| m.name == "g"), "no match means nothing removed");
    }

    #[test]
    fn test_trigger_h_connect_fires_matching_hook() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-hCONNECT h = /echo connected").unwrap());

        match run_in_frame(&mut engine, |e| cmd_trigger(e, "-hCONNECT somehost")) {
            TfCommandResult::Success(Some(msg)) => {
                // CONNECT is a "W"-tagged event (TfHookEvent::is_world_stream_event) -
                // no local-echo of "somehost" under /trigger's simulation, only the
                // macro's own output.
                assert_eq!(msg, "connected");
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_trigger_h_send_echoes_text_then_hook_output() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-h\"SEND greet*\" h = /echo send-hook %*").unwrap());

        match run_in_frame(&mut engine, |e| cmd_trigger(e, "-hSEND greet bob")) {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "greet bob\nsend-hook greet bob");
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_trigger_h_send_gagged_hook_suppresses_echo() {
        // lib_alias.tf's own idiom: -ag (gag) on the matching SEND hook means
        // its own default-message-echo of the raw text never shows, only the
        // macro's own output (verified against real tf: lib_alias.expected is
        // just "greetings bob", no separate "greet bob" line).
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-ag -h\"SEND greet*\" h = /shift%; /echo greetings %1").unwrap());

        match run_in_frame(&mut engine, |e| cmd_trigger(e, "-hSEND greet bob")) {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "greetings bob");
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_list_bundled_invisible_and_bind_options() {
        // "/list -ib'^A'": -i and -b'^A' bundled under one leading '-'.
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-i -b'^A' bound_invisible = /echo a").unwrap());
        engine.add_macro(macros::parse_def("-b'^A' bound_visible = /echo av").unwrap());
        engine.add_macro(macros::parse_def("-b'^B' other_bind = /echo b").unwrap());

        match cmd_list(&mut engine, "-ib'^A'") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("bound_invisible"));
                assert!(msg.contains("bound_visible"), "-i widens visibility rather than narrowing it: {msg}");
                assert!(!msg.contains("other_bind"));
            }
            other => panic!("expected success: {other:?}"),
        }
    }

    #[test]
    fn test_purge_char_class_hilite_page() {
        // stdlib.tf nohilite_page: /purge -mglob -I ~hilite_page[1-9]
        let mut engine = TfEngine::new();
        for n in 1..=5 {
            engine.add_macro(macros::parse_def(&format!("-i -ah ~hilite_page{} = /echo p{}", n, n)).unwrap());
        }
        engine.add_macro(macros::parse_def("-i ~hilite_page0 = /echo p0").unwrap());
        engine.add_macro(macros::parse_def("-i ~hilite_pageA = /echo pA").unwrap());

        cmd_purge(&mut engine, "-mglob -I ~hilite_page[1-9]");

        for n in 1..=5 {
            let name = format!("~hilite_page{}", n);
            assert!(!engine.macros.iter().any(|m| m.name == name), "{} should be purged", name);
        }
        assert!(engine.macros.iter().any(|m| m.name == "~hilite_page0"), "page0 ('0' is not in [1-9]) must survive");
        assert!(engine.macros.iter().any(|m| m.name == "~hilite_pageA"), "pageA (non-digit) must survive");
    }

    #[test]
    fn test_macro_takes_precedence_over_builtin() {
        // TinyFugue runs a user-defined macro in preference to a builtin of
        // the same name (finding C.6/16) - this is the inverse of Clay's
        // old order, under which a same-named macro could never be reached
        // at all. "tick" is one of Clay's own native stub commands
        // (parser.rs's Tier-5-stubs list; see also lib_tick.tf's xfail
        // history), so it's a real, reachable example of the shadowing
        // finding 16 describes, not just a synthetic one.
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def tick = /echo from-macro");
        match execute_command(&mut engine, "/tick") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "from-macro"),
            other => panic!("expected the macro to win over the builtin stub, got {:?}", other),
        }
    }

    #[test]
    fn test_at_prefix_forces_builtin_over_macro() {
        // "/@name" bypasses a same-named user-defined macro and runs the
        // builtin instead - TinyFugue's escape hatch for the precedence
        // flip above.
        let mut engine = TfEngine::new();
        // The macro's own body reaches the real builtin via "/@echo" -
        // without that escape hatch, plain "/echo" here would recurse into
        // this same macro and hit the recursion guard instead (see
        // test_recursion_guard_stops_self_calling_macro in macros.rs).
        execute_command(&mut engine, "/def echo = /@echo from-macro");
        // Plain "/echo" reaches the macro first (precedence flip).
        match execute_command(&mut engine, "/echo hi") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "from-macro"),
            other => panic!("expected the macro to run, got {:?}", other),
        }
        // "/@echo" bypasses that same macro and reaches the real builtin.
        match execute_command(&mut engine, "/@echo hi") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "hi"),
            other => panic!("expected /@echo to reach the builtin, got {:?}", other),
        }
    }

    #[test]
    fn test_control_flow_keywords_are_never_shadowed_by_a_macro() {
        // Control-flow keywords (/if /elseif /else /endif /while /for /done
        // /break) are TF syntax, not commands - a macro named "if" must
        // never intercept /if. Defining one, then running an ordinary
        // single-line /if, must still take the control-flow path.
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def if = /echo should-not-run");
        match execute_command(&mut engine, "/if (1) /echo real-if%; /endif") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "real-if"),
            other => panic!("expected /if's own control flow to run, got {:?}", other),
        }
    }

    // ---- Job 13: /eval, /trigger, /undefn, /undef, DEF's REDEF message ----

    #[test]
    fn test_eval_expands_vars_and_command_substitution_then_executes() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/set v=7");
        match execute_command(&mut engine, "/eval /echo v=%v") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "v=7"),
            other => panic!("expected Success(Some(\"v=7\")), got {:?}", other),
        }

        match execute_command(&mut engine, "/eval /echo nested=$(/echo $(/echo deep))") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "nested=deep"),
            other => panic!("expected Success(Some(\"nested=deep\")), got {:?}", other),
        }
    }

    #[test]
    fn test_eval_sends_non_command_text_to_the_mud() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/set greeting=hello");
        match execute_command(&mut engine, "/eval %greeting there") {
            TfCommandResult::SendToMud(text) => assert_eq!(text, "hello there"),
            other => panic!("expected SendToMud, got {:?}", other),
        }
    }

    #[test]
    fn test_eval_s0_skips_the_substitution_pass() {
        // "-s0" (real tf's /help eval example, and stdlib's own /runtime) means
        // "don't substitute, just dispatch" - a literal, unexpanded "%v" reaches
        // /echo verbatim.
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/set v=7");
        match execute_command(&mut engine, "/eval -s0 /echo v=%v") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "v=%v"),
            other => panic!("expected the literal, unsubstituted text, got {:?}", other),
        }
    }

    #[test]
    fn test_trigger_matches_real_patterns_with_captures() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, r#"/def -t"hello*" -mglob greet = /echo matched %1"#);
        match execute_command(&mut engine, "/trigger hello world") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "matched hello"),
            other => panic!("expected Success(Some(\"matched hello\")), got {:?}", other),
        }

        execute_command(&mut engine, r#"/def -t"^goodbye (.*)$" -mregexp bye = /echo bye-to=%P1"#);
        match execute_command(&mut engine, "/trigger goodbye world") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "bye-to=world"),
            other => panic!("expected Success(Some(\"bye-to=world\")), got {:?}", other),
        }

        // No pattern matches: silent, not an error (real tf: /trigger returns 0
        // and prints nothing).
        assert!(matches!(
            execute_command(&mut engine, "/trigger this matches nothing at all"),
            TfCommandResult::Success(None)
        ));
    }

    #[test]
    fn test_trigger_honours_one_shot_and_gag() {
        let mut engine = TfEngine::new();
        // One-shot: fires once, then the macro is gone.
        execute_command(&mut engine, r#"/def -1 -t"once" fire_once = /echo fired"#);
        match execute_command(&mut engine, "/trigger once") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "fired"),
            other => panic!("expected the one-shot to fire, got {:?}", other),
        }
        assert!(matches!(
            execute_command(&mut engine, "/trigger once"),
            TfCommandResult::Success(None)
        ));

        // A gagged trigger still executes (and still counts toward %?), but
        // /trigger itself never echoes the raw triggering text either way - see
        // test_trigger_matches_real_patterns_with_captures's third probe. Verify
        // the gag attribute doesn't prevent the macro's own output.
        execute_command(&mut engine, r#"/def -ag -t"quietly" hush = /echo still-runs"#);
        match execute_command(&mut engine, "/trigger quietly") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "still-runs"),
            other => panic!("expected the gagged macro to still run, got {:?}", other),
        }
    }

    #[test]
    fn test_undefn_removes_by_number_and_is_silent() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def a = /echo a");
        let n = engine.get_var("?").unwrap().to_string_value();

        assert!(matches!(
            execute_command(&mut engine, &format!("/undefn {}", n)),
            TfCommandResult::Success(None)
        ));
        assert!(!engine.macros.iter().any(|m| m.name == "a"));
    }

    #[test]
    fn test_undefn_missing_number_reports_diagnostic_and_continues() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def a = /echo a");
        execute_command(&mut engine, "/def b = /echo b");
        let a_num = engine.macros.iter().find(|m| m.name == "a").unwrap().sequence_number;
        let b_num = engine.macros.iter().find(|m| m.name == "b").unwrap().sequence_number;

        match execute_command(&mut engine, &format!("/undefn {} 999999 {}", a_num, b_num)) {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("UNDEFN: no macro with number 999999"), "{msg}");
            }
            other => panic!("expected a diagnostic message, got {:?}", other),
        }
        // The valid numbers on either side of the bad one still got removed.
        assert!(!engine.macros.iter().any(|m| m.name == "a" || m.name == "b"));
    }

    #[test]
    fn test_undef_is_silent_on_success_and_diagnoses_a_missing_name() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def a = /echo a");

        assert!(matches!(execute_command(&mut engine, "/undef a"), TfCommandResult::Success(None)));

        match execute_command(&mut engine, "/undef a") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "% UNDEF: Macro \"a\" was not defined.");
            }
            other => panic!("expected a diagnostic message, got {:?}", other),
        }
    }

    /// Plan Job 14c: `/UNDEF <name>...` processes each name independently -
    /// a missing name in the middle doesn't stop the rest from being removed
    /// (verified directly against real tf: `/undef a nosuch b` still removes
    /// both `a` and `b`).
    #[test]
    fn test_undef_multiple_names_processed_independently() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def a = /echo a");
        execute_command(&mut engine, "/def b = /echo b");

        match execute_command(&mut engine, "/undef a nosuch b") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "% UNDEF: Macro \"nosuch\" was not defined.");
            }
            other => panic!("expected a single diagnostic for the missing name, got {:?}", other),
        }
        assert!(!macros::undef_macro(&mut engine, "a"), "a should already be gone");
        assert!(!macros::undef_macro(&mut engine, "b"), "b should already be gone");
    }

    #[test]
    fn test_def_redefinition_prints_redef_message_with_and_without_location() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def a = /echo a");

        // Interactively (no file being loaded): no location prefix.
        match execute_command(&mut engine, "/def a = /echo a2") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "% DEF: Redefined macro a");
            }
            other => panic!("expected the REDEF message, got {:?}", other),
        }

        // Simulate being inside a file load (`builtins::load_lines` maintains
        // these two stacks in lockstep - see `TfEngine::diag_location_prefix`).
        engine.loading_files.push("/tmp/fixture.tf".to_string());
        engine.loading_lines.push((9, 9));
        match execute_command(&mut engine, "/def a = /echo a3") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "% /tmp/fixture.tf, line 9: DEF: Redefined macro a");
            }
            other => panic!("expected the located REDEF message, got {:?}", other),
        }
        engine.loading_files.pop();
        engine.loading_lines.pop();
    }

    #[test]
    fn test_def_redefinition_is_gagged_by_a_redef_hook() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def -i -ag -hREDEF gag_redef");
        execute_command(&mut engine, "/def a = /echo a");

        // The REDEF message is suppressed while the gagging hook is defined.
        assert!(matches!(
            execute_command(&mut engine, "/def a = /echo a2"),
            TfCommandResult::Success(None)
        ));

        // Once the gag hook is gone, the message returns.
        execute_command(&mut engine, "/undef gag_redef");
        match execute_command(&mut engine, "/def a = /echo a3") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "% DEF: Redefined macro a"),
            other => panic!("expected the REDEF message again, got {:?}", other),
        }
    }

    #[test]
    fn test_def_identical_redefinition_is_completely_silent() {
        // `/help hooks`: "the REDEF hook will be called, unless the new macro is
        // identical to the original" - verified directly against real tf.
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def a = /echo a");
        assert!(matches!(
            execute_command(&mut engine, "/def a = /echo a"),
            TfCommandResult::Success(None)
        ));
    }

    #[test]
    fn test_def_redefinition_errors_when_redef_is_off() {
        let mut engine = TfEngine::new();
        execute_command(&mut engine, "/def a = /echo a");
        execute_command(&mut engine, "/set redef=off");
        match execute_command(&mut engine, "/def a = /echo a2") {
            TfCommandResult::Success(Some(msg)) => {
                assert_eq!(msg, "% DEF: macro a already exists");
            }
            other => panic!("expected the redef=off diagnostic, got {:?}", other),
        }
        // The old body is kept.
        assert_eq!(engine.macros.iter().find(|m| m.name == "a").unwrap().body, "/echo a");
    }

    // ---- Plan Job 14b: /fg, /listsockets, /listworlds option parsing ----

    fn fake_world(name: &str, connected: bool) -> WorldInfoCache {
        WorldInfoCache {
            name: name.to_string(),
            host: format!("{name}.example.com"),
            port: "4000".to_string(),
            is_connected: connected,
            ..Default::default()
        }
    }

    #[test]
    fn test_cmd_fg_cycle_next_and_prev() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![
            fake_world("Alpha", true),
            fake_world("Beta", true),
            fake_world("Gamma", true),
        ];
        engine.current_world = Some("Alpha".to_string());

        assert!(matches!(
            cmd_fg(&mut engine, "->"),
            TfCommandResult::ClayCommand(ref c) if c == "/worlds Beta"
        ));
        assert!(matches!(
            cmd_fg(&mut engine, "-<"),
            TfCommandResult::ClayCommand(ref c) if c == "/worlds Gamma"
        ), "cycling back from the first world must wrap to the last");
    }

    #[test]
    fn test_cmd_fg_cycle_by_count() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![
            fake_world("Alpha", true),
            fake_world("Beta", true),
            fake_world("Gamma", true),
            fake_world("Delta", true),
        ];
        engine.current_world = Some("Alpha".to_string());

        assert!(matches!(
            cmd_fg(&mut engine, "-c2"),
            TfCommandResult::ClayCommand(ref c) if c == "/worlds Gamma"
        ));
        assert!(matches!(
            cmd_fg(&mut engine, "-c-1"),
            TfCommandResult::ClayCommand(ref c) if c == "/worlds Delta"
        ), "negative -c<N> must move backward, wrapping");
    }

    /// Real tf 5.0 beta 8 quirk, verified directly against the oracle: when more than
    /// one of `-c<N>`/`-<`/`->` appears on one command line, only the LAST one sets the
    /// actual move amount - `/fg -c2 ->` moves only 1 (the trailing `->` overwrites -c2's
    /// pending 2 with 1), but `/fg -> -c2` moves 2.
    #[test]
    fn test_cmd_fg_last_cycle_flag_wins() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![
            fake_world("Alpha", true),
            fake_world("Beta", true),
            fake_world("Gamma", true),
        ];
        engine.current_world = Some("Alpha".to_string());

        assert!(matches!(
            cmd_fg(&mut engine, "-c2 ->"),
            TfCommandResult::ClayCommand(ref c) if c == "/worlds Beta"
        ), "-c2 ->  must move only 1 (-> is last)");
        assert!(matches!(
            cmd_fg(&mut engine, "-> -c2"),
            TfCommandResult::ClayCommand(ref c) if c == "/worlds Gamma"
        ), "-> -c2  must move 2 (-c2 is last)");
    }

    #[test]
    fn test_cmd_fg_silent_suppresses_not_found() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![fake_world("Alpha", true)];
        engine.current_world = Some("Alpha".to_string());

        // Without -s: a nonexistent world still bounces (Clay's own convenience lets
        // /worlds decide whether that's an error - cmd_fg only pre-checks under -s).
        assert!(matches!(cmd_fg(&mut engine, "Nope"), TfCommandResult::ClayCommand(_)));
        // With -s: cmd_fg itself short-circuits to a silent no-op.
        assert!(matches!(cmd_fg(&mut engine, "-s Nope"), TfCommandResult::Success(None)));
    }

    #[test]
    fn test_cmd_fg_no_fg_flag_is_noop() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![fake_world("Alpha", true)];
        engine.current_world = Some("Alpha".to_string());

        assert!(matches!(cmd_fg(&mut engine, "-n"), TfCommandResult::Success(None)));
        assert!(matches!(cmd_fg(&mut engine, "-n SomeWorld"), TfCommandResult::Success(None)),
            "real tf's -n discards any world argument too - see cmd_fg's doc comment");
    }

    #[test]
    fn test_cmd_connections_short_form_lists_connected_names_only() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![
            fake_world("Alpha", true),
            fake_world("Beta", false),
            fake_world("Gamma", true),
        ];

        match cmd_connections(&mut engine, "L", "-s") {
            TfCommandResult::Success(Some(text)) => {
                assert_eq!(text, "Alpha\nGamma", "short form must list only CONNECTED worlds, one name per line");
            }
            other => panic!("expected Success(Some(...)), got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_connections_short_form_empty_is_silent() {
        let mut engine = TfEngine::new();
        assert!(matches!(cmd_connections(&mut engine, "L", "-s"), TfCommandResult::Success(None)));
    }

    #[test]
    fn test_cmd_connections_name_filter_and_sort() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![
            fake_world("Zulu", true),
            fake_world("Alpha", true),
        ];

        match cmd_connections(&mut engine, "L", "-Sn -s") {
            TfCommandResult::Success(Some(text)) => {
                assert_eq!(text, "Alpha\nZulu", "-Sn must sort by name");
            }
            other => panic!("expected Success(Some(...)), got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_connections_type_and_match_style_flags_dont_corrupt_output() {
        // -T<type> and -m<style> must consume their own attached value instead of being
        // scanned char-by-char (a value happening to contain 's' would otherwise wrongly
        // enable the short form) - regression guard for the bug this job's doc comment
        // describes.
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![fake_world("Alpha", true)];

        match cmd_connections(&mut engine, "L", "-Tsomething -s") {
            TfCommandResult::Success(Some(text)) => assert_eq!(text, "Alpha"),
            other => panic!("expected short-form output, got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_listworlds_u_m_t_flags_dont_corrupt_output() {
        let mut engine = TfEngine::new();
        let mut w = fake_world("Alpha", false);
        w.tf_type = "something".to_string();
        engine.world_info_cache = vec![w];

        // -Tsomething must not be parsed char-by-char (an 's' in "something" would
        // otherwise wrongly enable -s's short form) - same regression class as
        // cmd_connections above. It is a type pattern, and this world has that type.
        match cmd_listworlds(&mut engine, "-u -mglob -Tsomething") {
            TfCommandResult::Success(Some(text)) => {
                assert!(text.starts_with("NAME") && text.contains("Alpha"), "a table, not the short form: {text:?}");
            }
            other => panic!("expected table output, got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_listworlds_c_format_includes_password() {
        let mut engine = TfEngine::new();
        let mut w = fake_world("Alpha", false);
        w.user = "hero".to_string();
        w.password = "secret".to_string();
        engine.world_info_cache = vec![w];

        match cmd_listworlds(&mut engine, "-c") {
            TfCommandResult::Success(Some(text)) => {
                assert!(text.contains("hero") && text.contains("secret"),
                    "-c must include character/password (TF: 'including passwords'): {text:?}");
            }
            other => panic!("expected Success(Some(...)), got {:?}", other),
        }
    }

    /// /listworlds in TF's exact formats (each line checked against real tf): the table's
    /// column widths, -c with trailing empty fields left off, -T and name patterns
    /// matched whole, temporary worlds only with -u, and %? the count.
    #[test]
    fn test_cmd_listworlds_matches_tf() {
        let mut engine = TfEngine::new();
        let world = |name: &str, tf_type: &str, host: &str, port: &str, user: &str, pass: &str| WorldInfoCache {
            name: name.into(), tf_type: tf_type.into(), host: host.into(), port: port.into(),
            user: user.into(), password: pass.into(), world_type: "mud".into(), ..Default::default()
        };
        engine.world_info_cache = vec![
            world("averyveryverylongworldname", "tiny", "mud.example.com", "4000", "bob", "pw"),
            world("short", "lp", "localhost", "23", "", ""),
            world("plain", "", "h.example.org", "1234", "", ""),
            world("nohost", "", "", "", "", ""),
        ];
        let mut temp = world("(unnamed1)", "", "127.0.0.1", "4000", "", "");
        temp.is_temporary = true;
        engine.world_info_cache.push(temp);
        let out = |engine: &mut TfEngine, args: &str| match cmd_listworlds(engine, args) {
            TfCommandResult::Success(Some(text)) => text,
            other => panic!("{other:?}"),
        };
        assert_eq!(out(&mut engine, ""), [
            "NAME            TYPE                              HOST PORT   CHARACTER",
            "averyveryverylo tiny                   mud.example.com 4000   bob",
            "nohost                                                        ",
            "plain                                    h.example.org 1234   ",
            "short           lp                           localhost 23     ",
        ].join("\n"));
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()).as_deref(), Some("4"));
        assert_eq!(out(&mut engine, "-s -T{}"), "nohost\nplain");
        assert_eq!(out(&mut engine, "-s s*"), "short");
        assert_eq!(out(&mut engine, "-s -mregexp ^p"), "plain");
        assert_eq!(out(&mut engine, "-s -Sh"), "nohost\nplain\nshort\naveryveryverylongworldname");
        assert_eq!(out(&mut engine, "-s -u -T{}"), "(unnamed1)\nnohost\nplain");
        assert_eq!(out(&mut engine, "-c short"), "/test addworld(\"short\", \"lp\", \"localhost\", \"23\")");
        assert_eq!(out(&mut engine, "-c nohost"), "/test addworld(\"nohost\", \"\")");
        engine.default_world_character = Some("dchar".into());
        engine.default_world_password = Some("dpass".into());
        assert_eq!(out(&mut engine, "-c DEFAULT"), "/test addworld(\"DEFAULT\", \"\", \"\", \"\", \"dchar\", \"dpass\")");
    }

    /// /saveworld writes the definitions (owner-only: they hold passwords), /loadworld
    /// reads them back, /purgeworld removes the matching ones through Clay's /unworld.
    #[test]
    fn test_saveworld_loadworld_purgeworld() {
        let mut engine = TfEngine::new();
        engine.world_info_cache = vec![WorldInfoCache {
            name: "foo".into(), tf_type: "lp".into(), host: "localhost".into(), port: "4001".into(),
            user: "bob".into(), password: "secret".into(), use_ssl: true, world_type: "mud".into(), ..Default::default()
        }];
        let dir = std::env::temp_dir().join(format!("clay_saveworld_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("worlds.tf");
        match cmd_saveworld(&mut engine, &file.display().to_string()) {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, format!("% Writing world definitions to {}", file.display())),
            other => panic!("{other:?}"),
        }
        let saved = std::fs::read_to_string(&file).unwrap();
        assert_eq!(saved, "/test addworld(\"foo\", \"lp\", \"localhost\", \"4001\", \"bob\", \"secret\", \"\", \"x\")\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0, "world file holds passwords");
        }
        let effects = engine.run(&format!("/loadworld {}", file.display()));
        let op = effects.iter().find_map(|e| match e {
            crate::tf::effects::TfEffect::WorldOp(op) => Some(op.clone()),
            _ => None,
        }).expect("the saved definition is read back");
        assert_eq!((op.name.as_str(), op.tf_type.as_deref(), op.host.as_deref(), op.use_ssl), ("foo", Some("lp"), Some("localhost"), true));
        let _ = std::fs::remove_dir_all(&dir);

        match cmd_purgeworld(&mut engine, "f*") {
            TfCommandResult::ClayCommand(cmd) => assert_eq!(cmd, "/unworld foo"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(cmd_purgeworld(&mut engine, "zzz"), TfCommandResult::Success(None)));
    }

    #[test]
    fn test_dc_dispatch_forwards_args_from_tf_layer() {
        // Job 14b regression guard: cmd_dispatch used to hardcode "/disconnect" with no
        // arguments at all, silently dropping a named-world or -ALL target typed at the
        // console (see finding: `is_tf_command_name` includes "dc"/"disconnect", so every
        // console-typed /dc went through this bounce first).
        let mut engine = TfEngine::new();
        assert!(matches!(
            execute_command(&mut engine, "/dc -ALL"),
            TfCommandResult::ClayCommand(ref c) if c == "/disconnect -ALL"
        ));
        assert!(matches!(
            execute_command(&mut engine, "/dc MyMUD"),
            TfCommandResult::ClayCommand(ref c) if c == "/disconnect MyMUD"
        ));
        assert!(matches!(
            execute_command(&mut engine, "/dc"),
            TfCommandResult::ClayCommand(ref c) if c == "/disconnect"
        ));
    }

    // ========================================================================
    // Job 15: /not (finding 13), and %? fixes for /expr, /escape, /replace, /list
    // ========================================================================

    /// Finding 13: /not must run its argument as a COMMAND and negate whatever %? it
    /// left, not treat the argument as a bare expression (the old behavior made
    /// "/not /test 1" fail outright: "Unexpected token: Slash").
    #[test]
    fn test_cmd_not_runs_command_and_negates_status() {
        let mut engine = TfEngine::new();
        assert!(matches!(execute_command(&mut engine, "/not /test 1"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));

        assert!(matches!(execute_command(&mut engine, "/not /test 0"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));
    }

    #[test]
    fn test_cmd_not_bare_is_a_clear_error() {
        let mut engine = TfEngine::new();
        assert!(matches!(execute_command(&mut engine, "/not"), TfCommandResult::Error(_)));
    }

    #[test]
    fn test_cmd_not_dash_s0_skips_substitution_like_eval() {
        let mut engine = TfEngine::new();
        engine.set_global("x", TfValue::Integer(1));
        // With substitution, "%x" would become "1" - /test 1 succeeds, /not negates to 0.
        assert!(matches!(execute_command(&mut engine, "/not /test %x"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));
    }

    #[test]
    fn test_cmd_expr_sets_status_as_well_as_printing() {
        let mut engine = TfEngine::new();
        match execute_command(&mut engine, "/expr 1+2") {
            TfCommandResult::Success(Some(ref s)) => assert_eq!(s, "3"),
            other => panic!("got {:?}", other),
        }
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()), Some("3".to_string()));
    }

    #[test]
    fn test_cmd_escape_echoes_and_sets_status_to_same_value() {
        let mut engine = TfEngine::new();
        // Metacharacters "x", string "axbxc" - every 'x' (and any '\') gets a
        // preceding backslash.
        match execute_command(&mut engine, "/escape x axbxc") {
            TfCommandResult::Success(Some(ref s)) => assert_eq!(s, r"a\xb\xc"),
            other => panic!("got {:?}", other),
        }
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()), Some(r"a\xb\xc".to_string()));
    }

    #[test]
    fn test_cmd_replace_echoes_and_sets_status_to_same_value() {
        let mut engine = TfEngine::new();
        match execute_command(&mut engine, "/replace a o banana") {
            TfCommandResult::Success(Some(ref s)) => assert_eq!(s, "bonono"),
            other => panic!("got {:?}", other),
        }
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()), Some("bonono".to_string()));
    }

    #[test]
    fn test_cmd_toggle_is_silent_and_does_not_touch_status() {
        let mut engine = TfEngine::new();
        engine.set_global("?", TfValue::Integer(42));
        engine.set_global("flag", TfValue::Integer(0));
        assert!(matches!(execute_command(&mut engine, "/toggle flag"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("flag").and_then(|v| v.to_int()), Some(1));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(42), "/toggle must never touch %?");
    }

    #[test]
    fn test_cmd_list_sets_status_to_last_matching_sequence_number() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("foo = /echo hi").unwrap());
        let bar_seq = engine.add_macro(macros::parse_def("bar = /echo bye").unwrap());
        execute_command(&mut engine, "/list bar");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(bar_seq as i64));

        execute_command(&mut engine, "/list no_such_macro_xyz");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));
    }

    /// Bare /then and /do (outside any /if or /while's own command-form condition) are
    /// clear, immediate errors - never a stuck ControlState (real tf: "unexpected /THEN
    /// in outer block").
    #[test]
    fn test_bare_then_and_do_are_clear_errors_not_a_stuck_state() {
        let mut engine = TfEngine::new();
        assert!(matches!(execute_command(&mut engine, "/then"), TfCommandResult::Error(_)));
        assert!(matches!(execute_command(&mut engine, "/do"), TfCommandResult::Error(_)));
        assert!(matches!(engine.control_state, ControlState::None));
        // The engine must still work normally afterward.
        assert!(matches!(execute_command(&mut engine, "/echo still alive"), TfCommandResult::Success(Some(_))));
    }

    /// Full command-dispatch coverage (not just the bare `cmd_*` functions) for the
    /// punctuation-named `/:` command and `/man`'s delegation to `/help`.
    #[test]
    fn test_colon_and_man_dispatch_end_to_end() {
        let mut engine = TfEngine::new();
        assert!(matches!(execute_command(&mut engine, "/:"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));

        match execute_command(&mut engine, "/man limit") {
            TfCommandResult::Success(Some(ref s)) => assert!(s.contains("/limit")),
            other => panic!("got {:?}", other),
        }
    }

    /// `/restrict file` closes the file functions, the help file and the process
    /// environment too: `fwrite()`/`tfopen()` refuse, `%TFHELP` is not read, `/setenv`
    /// changes TF's copy of the environment and never the process's.
    #[test]
    fn test_restrict_file_closes_file_functions_help_file_and_setenv() {
        let mut engine = TfEngine::new();
        assert!(matches!(execute_command(&mut engine, "/restrict FILE"), TfCommandResult::Success(None)));
        let tmp = std::env::temp_dir().join(format!("clay-restrict-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let r = crate::tf::expressions::evaluate(&mut engine, &format!("fwrite(\"{}\", \"x\")", tmp.display()));
        assert!(matches!(r, Err(ref e) if e.contains("restricted")), "{r:?}");
        let r = crate::tf::expressions::evaluate(&mut engine, &format!("tfopen(\"{}\", \"w\")", tmp.display()));
        assert!(matches!(r, Err(ref e) if e.contains("restricted")), "{r:?}");
        assert!(!tmp.exists(), "nothing was created");

        std::fs::write(&tmp, "help text\n").unwrap();
        engine.set_global("TFHELP", TfValue::from(tmp.to_string_lossy().as_ref()));
        assert!(crate::tf::help::help_file(&engine).is_none(), "the help file is not read under /restrict file");
        let _ = std::fs::remove_file(&tmp);

        let var = "CLAY_RESTRICT_SETENV_TEST";
        assert!(std::env::var(var).is_err(), "the test's variable starts unset");
        assert!(matches!(cmd_setenv(&mut engine, &format!("{var} shown")), TfCommandResult::Success(None)));
        assert!(std::env::var(var).is_err(), "the process environment is untouched");
        assert_eq!(engine.env_imported.get(var).map(String::as_str), Some("shown"), "TF's own copy has it");
        assert_eq!(engine.get_var(var).map(|v| v.to_string_value()), Some("shown".to_string()));
    }
}
