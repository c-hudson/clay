//! Additional builtin commands for TinyFugue compatibility.
//!
//! Implements:
//! - Output commands: /beep, /gag, /ungag, /recall, /quote
//! - File operations: /load, /save, /log
//! - Miscellaneous: /time, /sh, /lcd

use std::fs;
use std::path::Path;
use std::io::{BufRead, BufReader, Read};
use std::time::{Duration, Instant};
use super::{TfEngine, TfProcess, TfCommandResult, RecallOptions, RecallSource, RecallWorld, RecallRange, RecallMatchStyle};

/// /beep [number|on|off] - Sound the terminal bell
pub fn cmd_beep(engine: &mut super::TfEngine, args: &str) -> TfCommandResult {
    let arg = args.trim().to_lowercase();
    match arg.as_str() {
        "off" => {
            engine.set_global("beep", super::TfValue::from("0"));
            return TfCommandResult::Success(Some("beep off".to_string()));
        }
        "on" => {
            engine.set_global("beep", super::TfValue::from("1"));
            return TfCommandResult::Success(Some("beep on".to_string()));
        }
        _ => {}
    }
    // Check if beep is disabled
    let beep_val = engine.get_var("beep").map(|v| v.to_string_value()).unwrap_or_default();
    if beep_val == "0" {
        return TfCommandResult::Success(None);
    }
    // Parse count (default 3)
    let count = if arg.is_empty() {
        3
    } else {
        arg.parse::<usize>().unwrap_or(3).min(100)
    };
    let beeps = "\x07".repeat(count);
    TfCommandResult::Success(Some(beeps))
}

/// /time [<format>] - TF: print the current time formatted by `<format>`
/// (`ftime()`-style; defaults to `%time_format`, itself defaulting to
/// "%H:%M" - see `/help time` and `/help ftime()`, both verified against
/// real tf), and set `%?` to the formatted string, same as `ftime()` itself.
///
/// `/time /command...` (an argument starting with `/`) is Clay's own kept
/// extension (finding B: "both" ruling) rather than a TF form: run
/// `<command>` and report how long it took. TF's own equivalent is the
/// native `/runtime` below, which this does NOT replace - `/time /cmd` never
/// substitutes `args` itself (see the `is_recall_command`-style exemption in
/// `parser::execute_tf_command` - a format string's own "%" strftime
/// specifiers, e.g. `-t"%H:%M:%S"`-shaped text, must not be eaten as TF
/// variable sigils before `cmd_time` ever sees them), so `<command>` gets
/// substituted fresh, exactly as if it had been typed directly.
pub fn cmd_time(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();

    if let Some(rest) = args.strip_prefix('/') {
        if rest.trim().is_empty() {
            return TfCommandResult::Error("Usage: /time /command".to_string());
        }
        let full_cmd = format!("/{}", rest);
        let start = Instant::now();
        let result = super::parser::execute_command(engine, &full_cmd);
        let elapsed = start.elapsed();
        let timing = TfCommandResult::Success(Some(format!("Elapsed: {:.3}s", elapsed.as_secs_f64())));
        return super::parser::aggregate_results_with_engine(engine, vec![result, timing]);
    }

    let format = if args.is_empty() {
        engine.get_var("time_format")
            .map(|v| v.to_string_value())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "%H:%M".to_string())
    } else {
        args.to_string()
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let epoch_secs = now.as_secs() as i64;
    let frac_secs = now.subsec_nanos() as f64 / 1_000_000_000.0;

    // "@" is ftime()'s own raw-system-time shorthand (`/help ftime()`), same as
    // expressions::evaluate's "ftime" function arm handles it.
    let formatted = if format == "@" {
        format!("{}.{:06}", epoch_secs, (frac_secs * 1_000_000.0).round() as i64)
    } else {
        let lt = crate::util::local_time_from_epoch(epoch_secs);
        super::expressions::format_tf_time(&lt, epoch_secs, frac_secs, &format)
    };

    engine.set_global("?", super::TfValue::String(formatted.clone()));
    TfCommandResult::Success(Some(formatted))
}

/// /runtime <command> - TF's stdlib macro (`stdlib.tf`: `/def -i runtime = ...
/// /test real:=time(), cpu:=cputime()%; /eval -s0 %{*}%; /let result=%?%;
/// /_echo real=$[time() - real] cpu=$[cputime() - cpu]%; /return result`),
/// implemented natively instead of shipped as GPL stdlib text (same
/// "native, not a shipped stdlib" call as the rest of finding C.11's
/// one-liners - survives hot reload, no three-UI plumbing needed). Runs
/// `<command>` exactly like `/eval -s0` (no extra substitution pass - `args`
/// already went through the ordinary top-level substitution before
/// `cmd_runtime` ever sees it, same as any other command's arguments), then
/// prints TF's own `"real=<secs> cpu=<secs>"` line - verified directly
/// against real tf's own `/runtime /echo x` output shape (the exact digits
/// are inherently timing-dependent and not reproducible). `cputime()` is -1
/// when unavailable (`expressions::process_cpu_time_secs`'s own documented
/// fallback); `cpu=` is then also -1, matching real tf on such a platform.
pub fn cmd_runtime(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let text = args.trim();
    if text.is_empty() {
        return TfCommandResult::Error("Usage: /runtime <command>".to_string());
    }

    let start_wall = Instant::now();
    let start_cpu = super::expressions::process_cpu_time_secs();

    let inner = if text.starts_with('/') {
        super::parser::execute_command_substituted(engine, text)
    } else {
        TfCommandResult::SendToMud(text.to_string())
    };

    let real = start_wall.elapsed().as_secs_f64();
    let cpu = if start_cpu >= 0.0 {
        let end_cpu = super::expressions::process_cpu_time_secs();
        if end_cpu >= 0.0 { end_cpu - start_cpu } else { -1.0 }
    } else {
        -1.0
    };

    let timing_line = format!(
        "real={} cpu={}",
        super::TfValue::Float(real).to_string_value(),
        super::TfValue::Float(cpu).to_string_value(),
    );

    super::parser::aggregate_results_with_engine(engine, vec![inner, TfCommandResult::Success(Some(timing_line))])
}

/// /lcd [<dir>] - Change local directory, or with no `<dir>`, report the
/// current one (`/help lcd`: "If <dir> is omitted with /lcd, the current
/// directory is displayed"). Message wording matches real tf directly
/// (verified: bare /lcd, and a successful `/lcd <dir>`, both say "Current
/// directory is <path>" - real tf does NOT say "Changed to <path>"; a
/// missing directory says "LCD: <path>: No such file or directory").
pub fn cmd_lcd(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    // /restrict FILE disables /lcd outright, report form included (`/help restrict`
    // level 2 explicitly lists "/lcd"; verified directly: a bare `/lcd` under
    // /restrict FILE also errors "LCD: restricted", not just a directory change).
    if engine.restrict_level >= super::RestrictLevel::File {
        return TfCommandResult::Error("LCD: restricted".to_string());
    }

    let dir = args.trim();

    if dir.is_empty() {
        // Show current directory. Real tf's own %? after a successful /lcd (report or
        // change) is 1, not the printed path (verified directly - unlike /pwd below,
        // which returns the path itself) - see this function's other return sites.
        engine.set_global("?", super::TfValue::Integer(1));
        if let Some(ref cd) = engine.current_dir {
            return TfCommandResult::Success(Some(format!("Current directory is {}", cd)));
        }
        if let Ok(cwd) = std::env::current_dir() {
            return TfCommandResult::Success(Some(format!("Current directory is {}", cwd.display())));
        }
        return TfCommandResult::Success(Some("Current directory is .".to_string()));
    }

    // Expand ~ to home directory
    let expanded = engine.expand_tilde(dir);

    // Verify directory exists
    let path = Path::new(&expanded);
    if path.is_dir() {
        engine.current_dir = Some(expanded.clone());
        engine.set_global("?", super::TfValue::Integer(1));
        TfCommandResult::Success(Some(format!("Current directory is {}", expanded)))
    } else {
        engine.set_global("?", super::TfValue::Integer(0));
        TfCommandResult::Error(format!("LCD: {}: No such file or directory", expanded))
    }
}

/// /cd [<dir>] - Change local directory, defaulting to `$HOME` when `<dir>`
/// is omitted (unlike bare `/lcd`, which reports the current directory
/// instead - `/help lcd`: "If <dir> is omitted with /cd, %{HOME} is
/// assumed", matching stdlib.tf's own `/def -i cd = /lcd %{*-%HOME}`).
pub fn cmd_cd(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let dir = args.trim();
    if dir.is_empty() {
        let home = engine.home_dir();
        if home.is_empty() || home == "." {
            TfCommandResult::Error("CD: HOME is not set".to_string())
        } else {
            cmd_lcd(engine, &home)
        }
    } else {
        cmd_lcd(engine, dir)
    }
}

/// /pwd - Display the current working directory (`/help lcd`: "/pwd
/// displays the current working directory", matching stdlib.tf's own `/def
/// -i pwd = /last $(/@lcd)` - i.e. always the bare-/lcd report form, with
/// none of its own "Current directory is" wrapper: real tf's `/last`
/// extracts just the value there, verified directly - `/pwd` prints only
/// the path).
pub fn cmd_pwd(engine: &mut TfEngine) -> TfCommandResult {
    let path = if let Some(ref cd) = engine.current_dir {
        cd.clone()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.display().to_string()
    } else {
        ".".to_string()
    };
    // Command form both prints and returns the path itself (Job 15, verified directly:
    // %? after /pwd holds the same path text) - unlike /lcd's own %?, which is a plain
    // 1/0 success flag.
    engine.set_global("?", super::TfValue::String(path.clone()));
    TfCommandResult::Success(Some(path))
}

/// /sh [-q] [<command>] - TF's shell escape (`/help sh`): run <command> with /bin/sh,
/// or with no <command> an interactive %SHELL, on the terminal - the App does that
/// (`TfEffect::Shell`), and sets %? to its exit status. First, unless -q, the SHELL hook
/// runs, and TF's "% Executing <type>: <command>" is shown unless that hook gags it.
pub fn cmd_sh(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if engine.restrict_level >= super::RestrictLevel::Shell {
        return TfCommandResult::Error("SH: restricted".to_string());
    }
    // tf's getopts: `-q`, `--`; another option is its error, never run (user request
    // 2026-12-10; `/sh -z ...` used to run "-z ..." as the command).
    let trimmed = args.trim_start();
    let (opts, at) = match scan_options(trimmed, "q") {
        Ok(found) => found,
        Err(opt) => return invalid_option(engine, "SH", opt, "-q"),
    };
    let quiet = !opts.is_empty();
    let args = &trimmed[at..];
    let command = (!args.trim().is_empty()).then(|| args.to_string());
    // Clay's: with no <command>, the shell is a world of its own, in every interface
    // (user request 2026-11-17, `commands::prepare_shell_world`) - TF's interactive shell
    // on the terminal only where the build has no shell worlds. No SHELL hook or
    // "% Executing" line: nothing is executed here.
    if command.is_none() && cfg!(feature = "shell-worlds") {
        return TfCommandResult::ClayCommand("/shell".to_string());
    }

    if !quiet {
        let (kind, what) = match &command {
            Some(cmd) => ("command", cmd.clone()),
            None => ("shell", engine.get_var("SHELL").map(|v| v.to_string_value())
                .filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".to_string())),
        };
        // The message comes first, then the hook's macros (unless the first gags it).
        let arg = format!("{} {}", kind, what);
        let selected = super::hooks::select_hooks(engine, super::TfHookEvent::Shell, &arg);
        if !selected.first().is_some_and(|m| m.attributes.gag) {
            engine.emit_output(format!("% Executing {}: {}", kind, what));
        }
        // (A /return in a hook macro ends only that macro.)
        let _ = super::hooks::run_selected_hooks(engine, selected, &arg);
    }
    engine.emit(super::effects::TfEffect::Shell { command });
    TfCommandResult::Success(None)
}

/// An I/O error worded as C's strerror() words it, which is how TF prints one
/// ("No such file or directory", without Rust's " (os error 2)").
fn os_error_text(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(i) if text.ends_with(')') => text[..i].to_string(),
        _ => text,
    }
}

/// TF's error for a bad option of `cmd`: which option, then the options there are.
pub(crate) fn invalid_option(engine: &mut TfEngine, cmd: &str, opt: char, usage: &str) -> TfCommandResult {
    let (first, second) = invalid_option_lines(cmd, opt, usage);
    engine.emit(super::effects::TfEffect::error(first));
    TfCommandResult::Error(second)
}

/// The two lines real tf says for a bad option, word for word (checked against tf 5.0b8 by
/// `bad_options_answer_as_real_tf_does`): `<cmd> -<opt>: invalid option`, then
/// `<cmd>: options: <usage>`. `cmd` keeps tf's case - upper for a builtin (`RECALL`),
/// lower for a tf-lib macro (`echo`, `send`, `world`).
pub(crate) fn invalid_option_lines(cmd: &str, opt: char, usage: &str) -> (String, String) {
    (format!("{} -{}: invalid option", cmd, opt), format!("{}: options: {}", cmd, usage))
}

/// tf's matching styles, as its "Invalid -m value" error lists them.
pub(crate) const MATCH_STYLES: &[&str] = &["simple", "glob", "regexp", "substr"];

/// `/send`'s options in `scan_options`' form, and as tf lists them (tf-lib's `send`).
pub(crate) const SEND_OPTIONS: &str = "hnWT:w:";
pub(crate) const SEND_USAGE: &str = "-hnW -T<string> -w<string>";
/// `/log`'s options.
pub(crate) const LOG_OPTIONS: &str = "lgiw:";
pub(crate) const LOG_USAGE: &str = "-lgi -w<string>";
/// `/world`'s options (tf-lib's `world`); Clay's `/worlds -e` is checked before them.
pub(crate) const WORLD_OPTIONS: &str = "nlqxfb";
pub(crate) const WORLD_USAGE: &str = "-nlqxfb";

/// TinyFugue's options at the front of a command's arguments, read as its getopts reads
/// them: each word starting with `-` (a lone `-` is not one) is one or more letters of
/// `spec`; a letter followed by `:` in `spec` takes the rest of its word as its value
/// (attached only, and it may be empty: tf's `-w` alone is the current world); `--` ends
/// the options. Returns the options in order and the byte offset in `args` where the rest
/// begins, or the first letter `spec` doesn't have.
pub(crate) fn scan_options(args: &str, spec: &str) -> Result<(Vec<(char, String)>, usize), char> {
    let mut opts = Vec::new();
    let mut pos = 0;
    loop {
        let rest = &args[pos..];
        let start = pos + (rest.len() - rest.trim_start().len());
        let word = args[start..].split_whitespace().next().unwrap_or("");
        if word == "--" {
            let after = start + 2;
            let tail = &args[after..];
            return Ok((opts, after + (tail.len() - tail.trim_start().len())));
        }
        if word.len() < 2 || !word.starts_with('-') {
            return Ok((opts, start));
        }
        let letters = &word[1..];
        for (i, c) in letters.char_indices() {
            let at = spec.find(c).filter(|_| c != ':').ok_or(c)?;
            if spec[at + c.len_utf8()..].starts_with(':') {
                opts.push((c, letters[i + c.len_utf8()..].to_string()));
                break;
            }
            opts.push((c, String::new()));
        }
        pos = start + word.len();
    }
}

/// TF's error for an enumerated option value it doesn't know.
pub(crate) fn invalid_enum_value(cmd: &str, opt: char, value: &str, valid: &[&str]) -> TfCommandResult {
    let list: Vec<String> = valid.iter().enumerate().map(|(i, v)| format!("{} ({})", v, i)).collect();
    TfCommandResult::Error(format!("{} -{}: Invalid -{} value \"{}\".  Valid values are: {}",
        cmd, opt, opt, value, list.join(", ")))
}

/// /quote [-d<disp>] [-w[<world>]] [-<time>|-S|-P] [-s<sub>] [-A] [<pre>] <src>[<suf>]
///
/// TF's /quote (`/help quote`, checked against real tf 5.0b8). It generates lines from
/// a file ('), a shell command (!, standard error included), a TF command (`) or
/// /recall (#), puts <pre> before and <suf> after each, and sends (`-dsend`), echoes
/// (`-decho`) or runs (`-dexec`) them: send when there is no <pre>, run when there is.
/// A run line is never %-expanded. The source is `"quoted"` when a <suf> follows it,
/// else it runs to the end of the line; a `\` in <pre> makes the next character
/// ordinary, so <pre> can hold '!`#.
///
/// Timing: `-S` does every line now, before anything after the /quote; otherwise the
/// quote is a background process (`/ps`, `/kill`) doing a line every `-<time>` (default
/// %ptime, the first an interval after the /quote) or, with `-P`, at each prompt. `%?`
/// is then its pid; after `-S` it is the shell's exit status, the TF command's value,
/// or for a file 1 (0 when it can't be read). `-A` (Clay's) keeps escape sequences,
/// which are otherwise removed from the generated text. `-i` (Clay's) gives a background
/// `!command` the quote's world's lines from the MUD on its standard input
/// (`App::feed_quotes`), so a helper program can read the game and answer it.
/// `/quote`'s `<pre>`, `<suf>` and ANSI stripping, applied to one line of its source.
pub(crate) fn decorate_quote_line(prefix: &str, line: &str, suffix: &str, strip_ansi: bool) -> String {
    // `-A` keeps colour codes, never a link mark: that is Clay's own, with this run's key.
    let line = format!("{}{}{}", prefix, crate::linkmark::strip(line), suffix);
    if strip_ansi { crate::util::strip_ansi_codes(&line) } else { line }
}

impl super::QuoteShell {
    /// One line the command printed, as the quote has it.
    pub fn decorate(&self, line: &str) -> String {
        decorate_quote_line(&self.prefix, line, &self.suffix, self.strip_ansi)
    }

    /// The process to run: `sh -c`, standard error merged in order as in TF, in TF's
    /// current directory with its exported environment. Its input is empty, or with `-i` a
    /// pipe the App writes the world's lines to.
    pub fn process(&self, engine: &super::TfEngine) -> std::process::Command {
        let mut cmd = std::process::Command::new("sh");
        let stdin = if self.feed { std::process::Stdio::piped() } else { std::process::Stdio::null() };
        cmd.arg("-c").arg(format!("exec 2>&1\n{}", self.command))
            .stdin(stdin).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        if let Some(ref dir) = engine.current_dir {
            cmd.current_dir(dir);
        }
        engine.apply_child_env(&mut cmd);
        cmd
    }

    /// Run it to the end: its lines and exit status. For `-S`, and wherever nothing can
    /// run in the background. The error is TF's message.
    pub fn run_blocking(&self, engine: &super::TfEngine) -> Result<(Vec<String>, i64), String> {
        match self.process(engine).output() {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stdout);
                Ok((text.lines().map(|line| self.decorate(line)).collect(), output.status.code().unwrap_or(-1) as i64))
            }
            Err(e) => Err(self.spawn_error(&e)),
        }
    }

    /// TF's message when the command can't be started.
    pub fn spawn_error(&self, e: &std::io::Error) -> String {
        format!("QUOTE: {}: {}", self.command, os_error_text(e))
    }
}

pub fn cmd_quote(engine: &mut super::TfEngine, args: &str) -> TfCommandResult {
    use super::{QuoteDisposition, QuoteTiming, SubMode, TfValue};
    const USAGE: &str = "-<time> -PS -w<string> -d<string> -s<string>";

    let mut rest = args.trim_start();
    let mut disposition: Option<QuoteDisposition> = None;
    let mut world: Option<String> = None;
    let mut sync = false;
    let mut on_prompt = false;
    let mut interval: Option<Duration> = None;
    let mut sub = SubMode::Full;
    let mut strip_ansi = true;
    let mut feed = false;

    // Options: a word starting with '-' (`--` ends them).
    while let Some(word_rest) = rest.strip_prefix('-') {
        let end = word_rest.find(char::is_whitespace).unwrap_or(word_rest.len());
        let word = &word_rest[..end];
        rest = word_rest[end..].trim_start();
        if word == "-" {
            break;
        }
        let mut i = 0;
        while let Some(c) = word[i..].chars().next() {
            let value = &word[i + c.len_utf8()..];
            match c {
                'd' => {
                    disposition = Some(match value {
                        "echo" | "0" => QuoteDisposition::Echo,
                        "send" | "1" => QuoteDisposition::Send,
                        "exec" | "2" => QuoteDisposition::Exec,
                        _ => return invalid_enum_value("QUOTE", 'd', value, &["echo", "send", "exec"]),
                    });
                    break;
                }
                's' => {
                    sub = match value {
                        "off" | "0" => SubMode::Off,
                        "on" | "1" => SubMode::On,
                        "full" | "2" => SubMode::Full,
                        _ => return invalid_enum_value("QUOTE", 's', value, &["off", "on", "full"]),
                    };
                    break;
                }
                'w' => {
                    world = Some(value.to_string());
                    break;
                }
                'S' => sync = true,
                'P' => on_prompt = true,
                'A' => strip_ansi = false,
                // Clay's own: a background !command reads the world's lines on its input.
                'i' => feed = true,
                c if c.is_ascii_digit() || c == '.' => {
                    // -<time>; any letters after it in the word are more options.
                    let len = word[i..].find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == ':'))
                        .unwrap_or(word.len() - i);
                    match parse_tf_time(&word[i..i + len]) {
                        Some(d) => interval = Some(d),
                        None => return invalid_option(engine, "QUOTE", c, USAGE),
                    }
                    i += len;
                    continue;
                }
                other => return invalid_option(engine, "QUOTE", other, USAGE),
            }
            i += c.len_utf8();
        }
    }

    // -w names a world that must exist; a bare -w is the current one.
    let world = match world {
        Some(name) if name.is_empty() => engine.context_world_name(),
        Some(name) => {
            if !engine.world_info_cache.iter().any(|w| w.name.eq_ignore_ascii_case(&name)) {
                return TfCommandResult::Error(format!("QUOTE -w: No world {}", name));
            }
            Some(name)
        }
        None => None,
    };

    // <pre>: up to the first source character not escaped by '\'.
    let mut prefix = String::new();
    let mut source = None;
    let mut chars = rest.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                if let Some((_, next)) = chars.next() {
                    prefix.push(next);
                }
            }
            '\'' | '!' | '`' | '#' => {
                source = Some((c, &rest[i + 1..]));
                break;
            }
            _ => prefix.push(c),
        }
    }
    let Some((source_char, after)) = source else {
        return TfCommandResult::Error("QUOTE: missing command character".to_string());
    };
    if feed && source_char != '!' {
        return TfCommandResult::Error("QUOTE: -i reads into a !command".to_string());
    }
    if feed && sync {
        return TfCommandResult::Error("QUOTE: -i needs a background quote (not -S)".to_string());
    }

    // The source: "quoted" (with \-escapes) and then <suf>, or the rest of the line.
    let (source_text, suffix) = match after.strip_prefix('"') {
        Some(quoted) => {
            let mut text = String::new();
            let mut suffix = "";
            let mut chars = quoted.char_indices();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, next)) = chars.next() {
                            text.push(next);
                        }
                    }
                    '"' => {
                        suffix = &quoted[i + 1..];
                        break;
                    }
                    _ => text.push(c),
                }
            }
            (text, suffix.to_string())
        }
        None => (after.to_string(), String::new()),
    };
    let label = format!("{}{}\"{}\"{}", prefix, source_char, source_text, suffix);
    let disposition = disposition.unwrap_or(if prefix.is_empty() { QuoteDisposition::Send } else { QuoteDisposition::Exec });
    let decorate = |line: &str| decorate_quote_line(&prefix, line, &suffix, strip_ansi);

    // What the source gives, and the value a synchronous quote returns.
    let mut recall_opts = None;
    let mut shell = None;
    let (lines, sync_value): (Vec<String>, TfValue) = match source_char {
        '\'' => {
            // /restrict FILE (`/help restrict`: "'quote' with '").
            if engine.restrict_level >= super::RestrictLevel::File {
                return TfCommandResult::Error("QUOTE: files restricted".to_string());
            }
            let mut path = std::path::PathBuf::from(engine.expand_tilde(&source_text));
            if path.is_relative() {
                if let Some(ref dir) = engine.current_dir {
                    path = Path::new(dir).join(path);
                }
            }
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    (text.lines().map(decorate).collect(), TfValue::Integer(1))
                }
                Err(e) => {
                    let msg = format!("QUOTE: {}: {}", source_text, os_error_text(&e));
                    if sync {
                        engine.set_global("?", TfValue::Integer(0));
                    }
                    return TfCommandResult::Error(msg);
                }
            }
        }
        '!' => {
            // /restrict SHELL (`/help restrict`: "Disables ... '/quote !'").
            if engine.restrict_level >= super::RestrictLevel::Shell {
                return TfCommandResult::Error(format!("QUOTE: {}: Operation not permitted", source_text));
            }
            let source = super::QuoteShell {
                command: source_text.clone(),
                prefix: prefix.clone(),
                suffix: suffix.clone(),
                strip_ansi,
                feed,
            };
            if sync {
                // -S: the whole output now, and its exit status is %? - TF blocks here too.
                match source.run_blocking(engine) {
                    Ok((lines, status)) => (lines, TfValue::Integer(status)),
                    Err(e) => return TfCommandResult::Error(e),
                }
            } else {
                // In the background the App runs it and quotes each line as it is printed
                // (App::start_quote): run here, a long command held all of Clay up.
                shell = Some(Box::new(source));
                (Vec::new(), TfValue::Integer(0))
            }
        }
        _ => {
            // ` runs a TF command - substituted per -s, a full macro body by default -
            // and takes its output; # is TF's shorthand for `/recall <args>.
            let command = if source_char == '#' { format!("/recall {}", source_text) } else { source_text.clone() };
            let effects = match sub {
                SubMode::Full if source_char == '`' => engine.run_body(&command),
                SubMode::On if source_char == '`' => {
                    super::sub_on_expand(&command).split('\n').flat_map(|piece| engine.run_unexpanded(piece)).collect()
                }
                _ => engine.run_unexpanded(&command),
            };
            let mut lines = Vec::new();
            for effect in effects {
                match effect {
                    super::effects::TfEffect::Output { text, world: None, .. } => {
                        lines.extend(text.strip_suffix('\n').unwrap_or(&text).split('\n').map(decorate));
                    }
                    // The world's history is the App's: it finds the lines.
                    super::effects::TfEffect::Recall(opts) => recall_opts = Some((opts, prefix.clone())),
                    // Everything else the command did still happens, in order.
                    other => engine.emit(other),
                }
            }
            let value = engine.get_var("?").cloned().unwrap_or(TfValue::Integer(0));
            (lines, value)
        }
    };

    let timing = if sync {
        QuoteTiming::Sync
    } else if on_prompt {
        QuoteTiming::Prompt
    } else {
        let given = interval.is_some();
        let interval = interval.unwrap_or_else(|| {
            engine.get_var("ptime")
                .and_then(|v| super::special_vars::dtime_secs(&v.to_string_value()))
                .map(Duration::from_secs_f64)
                .unwrap_or(Duration::from_secs(1))
        });
        QuoteTiming::Every { interval, given }
    };

    if timing == QuoteTiming::Sync {
        engine.set_global("?", sync_value);
        if recall_opts.is_none() {
            // Every line now, in place, so what they do is done before the next command.
            match disposition {
                QuoteDisposition::Exec => {
                    for line in &lines {
                        for effect in engine.run_unexpanded(line) {
                            engine.emit(effect);
                        }
                    }
                    return TfCommandResult::Success(None);
                }
                QuoteDisposition::Echo => {
                    if !lines.is_empty() {
                        engine.emit_output(lines.join("\n"));
                    }
                    return TfCommandResult::Success(None);
                }
                // Sent by the App, which knows the world and echoes them by %qecho.
                QuoteDisposition::Send => {}
            }
        }
        return TfCommandResult::Quote {
            lines, disposition, world, timing, recall_opts, strip_ansi, pid: None, label, shell: None,
        };
    }

    // A background process: its pid is the /quote's value.
    let pid = engine.next_process_id;
    engine.next_process_id += 1;
    engine.set_global("?", TfValue::Integer(pid as i64));
    let world = world.or_else(|| engine.context_world_name());
    TfCommandResult::Quote { lines, disposition, world, timing, recall_opts, strip_ansi, pid: Some(pid), label, shell }
}

/// /recall [-<count>] <pattern> - Search output history
/// Examples:
///   /recall *combat*     - Show all lines matching *combat*
///   /recall -10 *combat* - Show last 10 lines matching *combat*
/// Parse a time string like "1:30" or "1:30:45" into seconds
fn parse_time_to_seconds(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        2 => {
            // hours:minutes
            let hours: f64 = parts[0].parse().ok()?;
            let minutes: f64 = parts[1].parse().ok()?;
            Some(hours * 3600.0 + minutes * 60.0)
        }
        3 => {
            // hours:minutes:seconds
            let hours: f64 = parts[0].parse().ok()?;
            let minutes: f64 = parts[1].parse().ok()?;
            let seconds: f64 = parts[2].parse().ok()?;
            Some(hours * 3600.0 + minutes * 60.0 + seconds)
        }
        _ => None,
    }
}

/// Strip surrounding or embedded double-quotes from an option value.
/// TinyFugue allows quoting option arguments (e.g. -t"..." or -w"world name")
/// to protect spaces; the quotes are not part of the value.
fn strip_quotes(s: &str) -> String {
    s.replace('"', "")
}

/// Check if a string looks like a time format (contains colon with digits)
fn looks_like_time(s: &str) -> bool {
    s.contains(':') && s.chars().all(|c| c.is_ascii_digit() || c == ':' || c == '.')
}

/// `/recall`'s options as tf lists them (`RECALL: options: ...`).
const RECALL_USAGE: &str = "-lig -w<string> -a<string> -f<string> -t<string> -m<string> -vq -A<integer> -B<integer> -C<integer>";

pub fn cmd_recall(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();

    if args.is_empty() {
        return TfCommandResult::Success(Some(
            "Usage: /recall [-wworld] [-ligv] [-t[format]] [-aattrs] [-mstyle] [-An] [-Bn] [-Cn] [#]range [pattern]".to_string()
        ));
    }

    let mut opts = RecallOptions::default();
    let mut remaining = args;
    let mut _saw_hash = false;

    // Parse options (start with -)
    while !remaining.is_empty() {
        let trimmed = remaining.trim_start();
        if trimmed.is_empty() {
            break;
        }

        // Check for # (show line numbers) - must be last option before range
        if trimmed.starts_with('#') && !trimmed.starts_with("#recall") {
            _saw_hash = true;
            opts.show_line_numbers = true;
            remaining = &trimmed[1..];
            break; // # must be last option
        }

        // Check for options starting with -
        if !trimmed.starts_with('-') {
            remaining = trimmed;
            break;
        }

        // Find end of this option (space or end), respecting double-quoted spans.
        // A space inside "..." does not end the token (TF allows -t"fmt with spaces").
        let opt_end = {
            let mut in_quote = false;
            let mut end = trimmed.len(); // default: whole remaining
            for (i, c) in trimmed[1..].char_indices() {
                match c {
                    '"' => in_quote = !in_quote,
                    ' ' | '\t' if !in_quote => { end = i + 1; break; }
                    _ => {}
                }
            }
            end
        };
        let opt = &trimmed[..opt_end];
        remaining = &trimmed[opt_end..];

        // Parse the option
        let opt_chars: Vec<char> = opt[1..].chars().collect();
        if opt_chars.is_empty() {
            // Just "-" alone, this is the start of range like "- -4"
            remaining = trimmed;
            break;
        }

        let mut i = 0;
        while i < opt_chars.len() {
            match opt_chars[i] {
                'w' => {
                    // -w or -wworld: which world to read from - independent of the
                    // source (line-type) filter below, so `-i -wmud` and `-wmud` (no
                    // `-i`) both keep whatever `source` already is.
                    if i + 1 < opt_chars.len() {
                        let world: String = opt_chars[i+1..].iter().collect();
                        opts.world = RecallWorld::Named(strip_quotes(&world));
                        i = opt_chars.len();
                    } else {
                        opts.world = RecallWorld::Current;
                        i += 1;
                    }
                }
                'l' => {
                    opts.source = RecallSource::Local;
                    i += 1;
                }
                'g' => {
                    opts.source = RecallSource::Global;
                    i += 1;
                }
                'i' => {
                    // -i: input sent to the world (typed + trigger/script sends) -
                    // combines with -w<world> (see RecallWorld) to scope to one world.
                    opts.source = RecallSource::Input;
                    i += 1;
                }
                'v' => {
                    opts.inverse_match = true;
                    i += 1;
                }
                'q' => {
                    opts.quiet = true;
                    i += 1;
                }
                't' => {
                    opts.show_timestamps = true;
                    // Check for optional format; strip quotes so -t"%H:%M:%S" works
                    if i + 1 < opt_chars.len() {
                        let fmt: String = opt_chars[i+1..].iter().collect();
                        opts.timestamp_format = Some(strip_quotes(&fmt));
                        i = opt_chars.len();
                    } else {
                        i += 1;
                    }
                }
                'a' => {
                    // -a<attrs> (/help recall: "suppress specified attributes, e.g. -ag
                    // shows gagged lines") - consumes the rest of this token as the
                    // attribute list, same convention -t/-m/-w already use here. 'g' shows
                    // gagged lines; display attributes are taken off each line's own as it
                    // is shown (see RecallOptions::suppress_attrs's doc comment).
                    let attrs: String = opt_chars[i+1..].iter().collect();
                    opts.show_gagged = attrs.contains('g');
                    opts.show_original = attrs.contains('o');
                    opts.suppress_attrs = attrs;
                    i = opt_chars.len();
                }
                'm' => {
                    // -mstyle
                    if i + 1 < opt_chars.len() {
                        let style_raw: String = opt_chars[i+1..].iter().collect();
                        let style = strip_quotes(&style_raw);
                        opts.match_style = match style.to_lowercase().as_str() {
                            "simple" => RecallMatchStyle::Simple,
                            // tf's substr: Clay's glob, as before (no substring style here).
                            "glob" | "substr" => RecallMatchStyle::Glob,
                            "regexp" | "regex" => RecallMatchStyle::Regexp,
                            // tf's error (it used to be glob without a word).
                            _ => return invalid_enum_value("RECALL", 'm', &style, &["simple", "glob", "regexp", "substr"]),
                        };
                        i = opt_chars.len();
                    } else {
                        i += 1;
                    }
                }
                'A' => {
                    // -An context after
                    let num: String = opt_chars[i+1..].iter().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(n) = num.parse::<usize>() {
                        opts.context_after = n;
                        i += 1 + num.len();
                    } else {
                        i += 1;
                    }
                }
                'B' => {
                    // -Bn context before
                    let num: String = opt_chars[i+1..].iter().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(n) = num.parse::<usize>() {
                        opts.context_before = n;
                        i += 1 + num.len();
                    } else {
                        i += 1;
                    }
                }
                'C' => {
                    // -Cn context both
                    let num: String = opt_chars[i+1..].iter().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(n) = num.parse::<usize>() {
                        opts.context_before = n;
                        opts.context_after = n;
                        i += 1 + num.len();
                    } else {
                        i += 1;
                    }
                }
                'D' => {
                    opts.archive = true;
                    i += 1;
                }
                // tf's -f<string>: accepted, not distinct.
                'f' => i = opt_chars.len(),
                _ => {
                    // A negative range like -4, or an option tf doesn't have: tf's error
                    // (user request 2026-12-10; the letter used to be skipped).
                    let rest: String = opt_chars[i..].iter().collect();
                    if rest.chars().all(|c| c.is_ascii_digit()) {
                        // This is a negative range, put it back
                        remaining = trimmed;
                        break;
                    }
                    return invalid_option(engine, "RECALL", opt_chars[i], RECALL_USAGE);
                }
            }
        }
    }

    // Parse range and pattern
    let remaining = remaining.trim();

    if remaining.is_empty() {
        // No range or pattern, recall all
        opts.range = RecallRange::All;
        return TfCommandResult::Recall(opts);
    }

    // Find where range ends and pattern begins
    // Range formats: /x, x, x-y, -y, x-, or time formats
    let mut range_end = 0;
    let chars: Vec<char> = remaining.chars().collect();

    if chars.first() == Some(&'/') {
        // /x format - last x matching lines
        let num_str: String = chars[1..].iter().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = num_str.parse::<usize>() {
            opts.range = RecallRange::LastMatching(n);
            range_end = 1 + num_str.len();
        }
    } else if chars.first() == Some(&'-') && chars.len() > 1 {
        // Could be: - -y (with space) or just part of options we already parsed
        // Look for the number after the dash
        let rest: String = chars[1..].iter().collect();
        let num_str: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == ':' || *c == '.').collect();
        if !num_str.is_empty() {
            if looks_like_time(&num_str) {
                if let Some(secs) = parse_time_to_seconds(&num_str) {
                    opts.range = RecallRange::TimePeriod(secs);
                    range_end = 1 + num_str.len();
                }
            } else if let Ok(n) = num_str.parse::<usize>() {
                opts.range = RecallRange::Previous(n);
                range_end = 1 + num_str.len();
            }
        }
    } else {
        // Parse as: x, x-y, x-, or time
        let range_str: String = chars.iter().take_while(|c|
            c.is_ascii_digit() || **c == '-' || **c == ':' || **c == '.'
        ).collect();

        if !range_str.is_empty() {
            range_end = range_str.len();

            if range_str.contains('-') && !range_str.starts_with('-') {
                // x-y or x- format
                let parts: Vec<&str> = range_str.splitn(2, '-').collect();
                if parts.len() == 2 {
                    if parts[1].is_empty() {
                        // x- format (after x)
                        if looks_like_time(parts[0]) {
                            if let Some(secs) = parse_time_to_seconds(parts[0]) {
                                opts.range = RecallRange::TimeRange(secs, 0.0);
                            }
                        } else if let Ok(x) = parts[0].parse::<usize>() {
                            opts.range = RecallRange::After(x);
                        }
                    } else {
                        // x-y format
                        if looks_like_time(parts[0]) && looks_like_time(parts[1]) {
                            if let (Some(start), Some(end)) = (parse_time_to_seconds(parts[0]), parse_time_to_seconds(parts[1])) {
                                opts.range = RecallRange::TimeRange(start, end);
                            }
                        } else if let (Ok(x), Ok(y)) = (parts[0].parse::<usize>(), parts[1].parse::<usize>()) {
                            opts.range = RecallRange::Range(x, y);
                        }
                    }
                }
            } else if looks_like_time(&range_str) {
                // Time period
                if let Some(secs) = parse_time_to_seconds(&range_str) {
                    opts.range = RecallRange::TimePeriod(secs);
                }
            } else if let Ok(n) = range_str.parse::<usize>() {
                // Plain number - last n lines
                opts.range = RecallRange::Last(n);
            }
        }
    }

    // Everything after range is the pattern
    let pattern = remaining[range_end..].trim();
    if !pattern.is_empty() {
        opts.pattern = Some(pattern.to_string());
    }

    TfCommandResult::Recall(opts)
}

/// /gag [<pattern> [= <response>]] (`/help gag`): with a pattern, `/def -ag -p%gpri
/// -t"<pattern>" [= <response>]` - matched by %matching, nameless, silent, %? its number;
/// with none, turn the %gag flag on ("% Gags enabled.", as TF says it).
pub fn cmd_gag(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.trim().is_empty() {
        if let Err(e) = engine.assign_global("gag", super::TfValue::Integer(1)) {
            return TfCommandResult::Error(e);
        }
        return TfCommandResult::Success(Some("% Gags enabled.".to_string()));
    }
    define_attribute_trigger(engine, args, "g", "gpri")
}

/// The trigger `/hilite` and `/gag` define: `/def -a<attrs> -p%<pri_var> -t"<pattern>"
/// [= <response>]`, nameless, with %matching's style - TF reads the priority and style
/// when it is defined. %? is its number.
fn define_attribute_trigger(engine: &mut TfEngine, args: &str, attrs: &str, pri_var: &str) -> TfCommandResult {
    let args = args.trim();
    let (pattern, body) = match args.find('=') {
        Some(eq) => (args[..eq].trim_end(), args[eq + 1..].trim_start()),
        None => (args, ""),
    };
    let priority = engine.get_var(pri_var).map(|v| v.tf_int()).unwrap_or(0);
    let quoted = format!("\"{}\"", pattern.replace('\\', "\\\\").replace('"', "\\\""));
    let def = if body.is_empty() {
        format!("-a{} -p{} -t{}", attrs, priority, quoted)
    } else {
        format!("-a{} -p{} -t{} = {}", attrs, priority, quoted, body)
    };
    match super::parser::execute_command(engine, &format!("/def {}", def)) {
        TfCommandResult::Error(e) => TfCommandResult::Error(e),
        _ => {
            let number = engine.macros.iter().map(|m| m.sequence_number).max().unwrap_or(0);
            engine.set_global("?", super::TfValue::Integer(number as i64));
            TfCommandResult::Success(None)
        }
    }
}

/// /ungag pattern - Remove a gag pattern
pub fn cmd_ungag(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let pattern = args.trim();

    if pattern.is_empty() {
        return TfCommandResult::Error("Usage: /ungag pattern".to_string());
    }

    let before = engine.macros.len();
    engine.macros.retain(|m| {
        if let Some(ref trigger) = m.trigger {
            !(m.attributes.gag && trigger.pattern == pattern)
        } else {
            true
        }
    });

    let removed = before - engine.macros.len();
    if removed > 0 {
        TfCommandResult::Success(Some(format!("Removed {} gag(s)", removed)))
    } else {
        TfCommandResult::Error(format!("Gag pattern '{}' not found", pattern))
    }
}

/// Expand ~ and search TFPATH/TFLIBDIR for a file
fn resolve_file_path(engine: &TfEngine, filename: &str) -> Option<String> {
    // Expand ~ and ~user
    let expanded = engine.expand_tilde(filename);

    // An absolute path (on Windows also `C:\\...` and `\\\\server\\...`) is used as is.
    let as_path = Path::new(&expanded);
    if as_path.is_absolute() || as_path.has_root() {
        return as_path.exists().then_some(expanded);
    }

    // Search order for relative paths (`/help load`):
    // 1. Current directory (from /lcd or actual cwd)
    // 2. If `filename` has no directory component: each directory in %TFPATH, or
    //    %TFLIBDIR when %TFPATH is blank or unset (never both).

    if let Some(ref cd) = engine.current_dir {
        let full_path = format!("{}/{}", cd, expanded);
        if Path::new(&full_path).exists() {
            return Some(full_path);
        }
    } else if let Ok(cwd) = std::env::current_dir() {
        let full_path = cwd.join(&expanded);
        if full_path.exists() {
            return Some(full_path.display().to_string());
        }
    }

    // TF only searches TFPATH/TFLIBDIR for a bare filename (no '/' in it) -
    // a path with a directory component (even a relative one like
    // "sub/file.tf") is never joined onto a library directory.
    if expanded.contains('/') || (cfg!(windows) && expanded.contains('\\')) {
        return None;
    }

    // Read as engine variables (set with /set, or defaulted from the environment at
    // engine start - see TfEngine::new) rather than from the process environment.
    let tfpath = engine.get_var("TFPATH").map(|v| v.to_string_value()).unwrap_or_default();
    let search_dirs = if tfpath.trim().is_empty() {
        engine.get_var("TFLIBDIR").map(|v| v.to_string_value())
            .filter(|dir| !dir.is_empty())
            .into_iter().collect()
    } else {
        split_tf_path_list(&tfpath)
    };

    for dir in search_dirs {
        let full_path = format!("{}/{}", engine.expand_tilde(&dir).trim_end_matches('/'), expanded);
        if Path::new(&full_path).exists() {
            return Some(full_path);
        }
    }

    None
}

/// Split a TF path list (%TFPATH, %TFMAILPATH): space-separated, with a literal space in
/// a name written `\ `.
pub(crate) fn split_tf_path_list(list: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut chars = list.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&' ') => {
                current.push(' ');
                chars.next();
            }
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    items.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        items.push(current);
    }
    items
}

/// Fire the LOADFAIL hook for a failed `/load`/`/require` and build the
/// result `load_file_internal` should return (finding 34). LOADFAIL was
/// already being fired (`hooks::fire_hook`) at both of `load_file_internal`'s
/// error sites, but the call's own `HookOutcome` was discarded and the
/// default error text returned unconditionally - so a matching `-ag` (gag)
/// hook macro, like stdlib.tf's own
///
/// ```text
/// /def -hloadfail -ag ~gagloadfail
/// /eval /load %{TFLIBDIR}/local.tf
/// /undef ~gagloadfail
/// ```
///
/// (guarding the load of an admin-optional file that legitimately doesn't
/// exist on most installs), could never actually suppress anything. Verified
/// directly against real tf 5.0 beta 8: a NON-gagged LOADFAIL hook fires
/// AND the default error message still appears (in that order - error
/// first, then the hook's own output); a GAGGED hook suppresses the default
/// error message entirely (matching TF's general "-ag" hook convention -
/// see `/help hooks`' SEND example) and only the hook's own output (if any -
/// stdlib.tf's own gag macro has an empty body, so nothing else prints)
/// shows. `first_fired_gagged` records only the FIRST macro that matched,
/// per `fire_hook`'s own doc comment - the same "one hook decides" rule
/// already used for CONFAIL/REDEF/SEND elsewhere in this file and parser.rs.
fn fire_loadfail(engine: &mut TfEngine, hook_arg: &str, default_error: String) -> TfCommandResult {
    // TF shows the default message before any hooked macro runs, unless the first hook
    // to fire is gagged.
    let selected = super::hooks::select_hooks(engine, super::TfHookEvent::Loadfail, hook_arg);
    let gagged = selected.first().is_some_and(|m| m.attributes.gag);
    if !gagged {
        engine.emit(super::effects::TfEffect::error(default_error));
    }
    super::hooks::run_selected_hooks(engine, selected, hook_arg);
    engine.set_global("?", super::TfValue::Integer(0));
    TfCommandResult::Success(None)
}

/// Internal load implementation used by both /load and /require.
///
/// `pub(crate)` (not just used by `cmd_load`/`cmd_require`): the Phase 0 TF-script
/// test harness (`src/tf/script_tests.rs`) calls this directly to run a whole
/// fixture file headlessly and inspect the aggregated result, without going
/// through the App/TUI at all. See that module for the harness itself.
pub(crate) fn load_file_internal(engine: &mut TfEngine, filename: &str, quiet: bool) -> TfCommandResult {
    // Resolve the file path
    let resolved = match resolve_file_path(engine, filename) {
        Some(p) => p,
        None => {
            let reason = "Cannot find file";
            return fire_loadfail(
                engine,
                &format!("{} {}", filename, reason),
                format!("{}: {}", reason, filename),
            );
        }
    };

    // Open the file
    let file = match fs::File::open(&resolved) {
        Ok(f) => f,
        Err(e) => {
            return fire_loadfail(
                engine,
                &format!("{} {}", resolved, e),
                format!("Cannot open '{}': {}", resolved, e),
            );
        }
    };

    let mut reader = BufReader::new(file);

    // muddler's config file (`crate::muddler`) is no script: its worlds are handed to the
    // App, which adds the ones Clay doesn't have. The peek consumes nothing, so a
    // TinyFugue file is read below exactly as it always was.
    let muddlers = reader.fill_buf().map(|head| crate::muddler::is_muddler(&resolved, head))
        .unwrap_or_else(|_| crate::muddler::is_muddler(&resolved, &[]));
    if muddlers {
        let mut bytes = Vec::new();
        if let Err(e) = reader.read_to_end(&mut bytes) {
            return fire_loadfail(
                engine,
                &format!("{} {}", resolved, e),
                format!("Cannot read '{}': {}", resolved, e),
            );
        }
        let quiet = quiet || engine.quiet_loads > 0;
        if !quiet {
            engine.emit_output(format!("% Loading worlds from {}.", resolved));
        }
        engine.emit(super::effects::TfEffect::ImportWorlds {
            source: resolved.clone(),
            entries: crate::muddler::parse(&bytes),
            quiet,
        });
        super::hooks::fire_hook(engine, super::TfHookEvent::Load, &resolved);
        engine.set_global("?", super::TfValue::Integer(1));
        return TfCommandResult::Success(None);
    }

    // Track that we're loading this file (for nested loads)
    engine.loading_files.push(resolved.clone());
    // Each load of a file may warn about a readable password in it once.
    engine.password_warned_files.remove(&resolved);

    // Show loading message unless quiet - TF's own wording. A quiet load quiets every
    // load nested in it, too.
    if !quiet && engine.quiet_loads == 0 {
        engine.emit_output(format!("% Loading commands from {}.", resolved));
    }

    // Every line's effects are emitted as the line runs (see `super::effects`): output,
    // errors (each tagged with its file and line), sends and Clay commands - a .tfrc's
    // /addworld, /world, /log and /repeat lines included - in the order they happened.
    let lines_iter = reader.lines().map(|l| l.unwrap_or_default());
    if quiet {
        engine.quiet_loads += 1;
    }
    let (exit_remaining, open_line) = load_lines(engine, lines_iter, &resolved);
    if quiet {
        engine.quiet_loads -= 1;
    }

    // EOF safety net (finding C.3): a file can leave the engine waiting on an
    // /if, /while or /for that never reaches its terminator - historically
    // this happened whenever a single-line block's closing keyword was glued
    // directly to "%;" with no space (now fixed - see
    // control_flow::split_percent_semi), but a script can still open a block
    // it genuinely never closes, or hit some other gap that leaves one open.
    // Either way, /load and /require must not leave the engine permanently
    // stuck waiting for a line that already went by - so reset the state and
    // report where the still-open block started. This does NOT apply to
    // someone interactively typing a multi-line /if a line at a time - that
    // path never calls load_file_internal, so it keeps waiting for /endif as
    // before.
    if !matches!(engine.control_state, super::control_flow::ControlState::None) {
        engine.control_state = super::control_flow::ControlState::None;
        engine.emit(super::effects::TfEffect::Error {
            msg: "unterminated /if, /while or /for (block opened here)".to_string(),
            at: Some(format!("{}, line {}", resolved, open_line.unwrap_or(0))),
        });
    }

    // Remove this file from the loading stack
    engine.loading_files.pop();

    // Fire LOAD hook (even for early exit)
    super::hooks::fire_hook(engine, super::TfHookEvent::Load, &resolved);

    engine.set_global("?", super::TfValue::Integer(1));
    match exit_remaining {
        // Early exit with more enclosing /load's still to abort (`/exit n` with n > 1):
        // re-raise ExitLoad so the next `load_file_internal` up the call stack catches
        // it the same way this one just did.
        Some(remaining) if remaining > 0 => TfCommandResult::ExitLoad(remaining),
        _ => TfCommandResult::Success(None),
    }
}

/// Load TF commands from a string (for tests and embedded scripts)
#[cfg(test)]
pub fn load_from_str(engine: &mut TfEngine, content: &str) -> TfCommandResult {
    let source = "<embedded>";
    let lines_iter = content.lines().map(|l| l.to_string());
    engine.begin_frame();
    let _ = load_lines(engine, lines_iter, source);
    let effects = engine.end_frame();

    let mut errors = Vec::new();
    let mut rest = Vec::new();
    for effect in effects {
        match effect {
            super::effects::TfEffect::Error { msg, at: Some(at) } => errors.push(format!("{}: {}", at, msg)),
            super::effects::TfEffect::Error { msg, at: None } => errors.push(msg),
            other => rest.push(other),
        }
    }
    for effect in rest {
        engine.emit(effect);
    }

    if !errors.is_empty() {
        let mut output = format!("Loaded with {} error(s)", errors.len());
        for error in &errors {
            output.push_str(&format!("\n   {}", error));
        }
        TfCommandResult::Error(output)
    } else {
        TfCommandResult::Success(None)
    }
}

/// Core line processing shared by file loading and string loading. Each line's
/// effects are emitted as it runs. Returns `(exit_remaining, open_line)`.
/// `exit_remaining` is `None` when no `/exit` fired; `Some(k)` when one did - `k` is
/// how many MORE enclosing `/load`s (beyond this one, already absorbed) still need
/// aborting, i.e. `/exit`'s own count minus one (`TfCommandResult::ExitLoad`'s doc
/// comment) - `load_file_internal` re-raises `ExitLoad(k)` when `k > 0`. `open_line`
/// is the 1-based line number at which `engine.control_state` most recently
/// transitioned from `None` to an open `/if`/`/while`/`/for` (`None` if it never did).
/// Since a nested control-flow construct is accumulated as raw body text inside the
/// outer one rather than as its own `control_state` transition (see
/// `control_flow::process_control_line`), this is exactly the line where whatever
/// block is still open at EOF was opened - used by `load_file_internal`'s finding-C.3
/// safety net to report where an unterminated block started.
fn load_lines(engine: &mut super::TfEngine, lines: impl Iterator<Item = String>, source: &str) -> (Option<u32>, Option<usize>) {
    use super::control_flow::ControlState;
    use super::effects::TfEffect;

    let mut line_num = 0;
    let mut continued_line = String::new();
    let mut exit_remaining: Option<u32> = None;
    let mut open_line: Option<usize> = None;
    // First line of the command being read (a command can continue over several lines).
    let mut first_line = 0;
    // The line that ended the previous command, for TF's indentation warning. A blank
    // line clears it; a comment doesn't.
    let mut last_command_line: Option<usize> = None;
    let mut aborted = false;

    // The (first, last) line of the command being processed, in lockstep with
    // `load_file_internal`'s own `loading_files` push/pop around this call - see
    // `TfEngine::diag_location_prefix` (finding 25) for what reads this.
    engine.loading_lines.push((0, 0));

    // TF's rules for a file, all checked against real tf 5.0 beta 8: a line starting with
    // ';' or '#' is a comment (in column 0 only - an indented one is not); a trailing "\"
    // continues a command onto the next line, whose leading space is dropped; a blank
    // line ends nothing and is skipped; an indented line starting a new command draws a
    // "possibly missing trailing \" warning naming the previous command's line, then
    // runs; and a line that is not a /command aborts the load.
    for line in lines {
        line_num += 1;
        // Inside a multi-line /if, /while or /for block (a Clay extension: TF needs "\"
        // continuations for those), lines belong to the block and indenting is normal.
        let in_block = !matches!(engine.control_state, ControlState::None);
        let trimmed = line.trim_start();

        let is_comment = line.starts_with(';') || line.starts_with('#')
            || (in_block && (trimmed.starts_with(';') || trimmed.starts_with('#')));
        if is_comment {
            continue;
        }

        if continued_line.is_empty() {
            if trimmed.is_empty() {
                last_command_line = None;
                continue;
            }
            first_line = line_num;
            if !in_block && trimmed.len() < line.len() {
                if let Some(prev) = last_command_line {
                    engine.emit_output(format!("% {}: line {}: Warning: possibly missing trailing \\", source, prev));
                }
            }
        }
        if let Some(current) = engine.loading_lines.last_mut() {
            *current = (first_line, line_num);
        }

        // Handle line continuation
        if trimmed.ends_with('\\') && !trimmed.ends_with("%\\") {
            // Line continues - append without the backslash
            continued_line.push_str(&trimmed[..trimmed.len() - 1]);
            continue;
        }

        // Build the complete line
        let complete_line = if !continued_line.is_empty() {
            let mut full = std::mem::take(&mut continued_line);
            full.push_str(trimmed);
            // Replace %\ with just \ (escaped backslash for line continuation)
            // Note: %; is NOT replaced here - it's handled during macro execution
            full.replace("%\\", "\\")
        } else {
            trimmed.replace("%\\", "\\")
        };

        // Leading space is gone already; trailing space is kept, as TF keeps it - it is
        // part of a value (`/set kprefix=>> `).
        let trimmed = complete_line.as_str();

        // Skip empty lines
        if trimmed.trim().is_empty() {
            continue;
        }

        last_command_line = Some(line_num);
        let location = if first_line < line_num {
            format!("{}, lines {}-{}", source, first_line, line_num)
        } else {
            format!("{}, line {}", source, line_num)
        };

        // A file holds commands; a plain-text line stops the load, as in TF.
        if !in_block && !trimmed.starts_with('/') {
            engine.emit(TfEffect::Error { msg: "Invalid command. Aborting.".to_string(), at: Some(location) });
            aborted = true;
            break;
        }
        // %mecho: the command, as TF echoes one run from a file ("+ LOAD: /foo").
        if let Some(prefix) = engine.mecho_prefix(true) {
            engine.emit_output(format!("{} LOAD: {}", prefix, trimmed));
        }

        // A top-level line in a file runs exactly as written: TF does not substitute
        // %var, $[...] or $(...) here - only inside a macro body or through /eval's own
        // pass (finding C.12). `/set time_format=%H:%M:%S` in a .tfrc must store the
        // format, not expand it.
        let result = super::parser::execute_command_substituted(engine, trimmed);
        if !in_block && !matches!(engine.control_state, ControlState::None) {
            open_line = Some(line_num);
        }

        // Emit what the line did, in order, each error (and each Clay command, should Clay
        // not know it) tied to where it happened. /exit stops the load; any other control
        // result (a stray /return or /break at top level) has nothing to act on here.
        match result {
            TfCommandResult::ExitLoad(n) => {
                // /exit was called - stop loading. This level absorbs one of
                // its `n` enclosing /load's; whatever's left (n - 1) still
                // needs aborting further out (see this function's own doc
                // comment and `TfCommandResult::ExitLoad`'s).
                exit_remaining = Some(n.saturating_sub(1));
                break;
            }
            other if other.is_control() => {}
            other => {
                let mut effects = Vec::new();
                super::effects::push_result_effects(other, &mut effects);
                for effect in effects {
                    if let Some(super::TfCommandResult::ExitLoad(n)) = engine.emit_effect(effect.located(&location)) {
                        exit_remaining = Some(n.saturating_sub(1));
                        break;
                    }
                }
                if exit_remaining.is_some() {
                    break;
                }
            }
        }
    }

    // TF says so when a file ends mid-command - and, after an abort, too: the aborting
    // line is the "command" it never finished.
    if aborted || !continued_line.is_empty() {
        engine.emit_output(format!("% {}: line {}: last command is incomplete because of trailing \\", source, line_num));
    }

    engine.loading_lines.pop();

    (exit_remaining, open_line)
}

/// `/addworld` - TF's stdlib wrapper around `addworld()` (`/help addworld`):
///   /addworld [-pxe] [-T<type>] [-s<srchost>] <name> [<char> <pass>] <host> <port> [<file>]
///   /addworld [-T<type>] [-s<srchost>] <name>
///   /addworld [-T<type>] DEFAULT [<char> <pass> [<file>]]
/// Up to four words after the options are <name> <host> <port> <file>; more are
/// <name> <char> <pass> <host> <port> <file> - the wrapper's own rule. An option's value
/// is attached (`-Ttiny`); `-T` alone sets no type.
pub fn cmd_addworld(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut op = super::PendingWorldOp::default();
    let mut i = 0;
    while i < words.len() {
        let word = words[i];
        if word == "--" {
            i += 1;
            break;
        }
        if word.len() < 2 || !word.starts_with('-') {
            break;
        }
        let mut rest = &word[1..];
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match c {
                'p' => {}
                'x' => op.use_ssl = true,
                'e' => op.echo = true,
                'T' => {
                    if !rest.is_empty() {
                        op.tf_type = Some(rest.to_string());
                    }
                    rest = "";
                }
                // srchost: the OS picks Clay's local address.
                's' => rest = "",
                // tf's two lines, as tf-lib's `addworld` says them.
                other => return invalid_option(engine, "addworld", other, "-pxe -T<string> -s<string>"),
            }
        }
        i += 1;
    }
    let words = &words[i..];
    let Some(&name) = words.first() else {
        return TfCommandResult::Error(
            "Usage: /addworld [-pxe] [-T<type>] <name> [<char> <pass>] <host> <port> [<file>]".to_string());
    };
    op.name = name.to_string();
    let word = |i: usize| words.get(i).map(|w| w.to_string());
    if name.eq_ignore_ascii_case("default") {
        (op.user, op.password, op.file) = (word(1), word(2), word(3));
    } else if words.len() <= 4 {
        (op.host, op.port, op.file) = (word(1), word(2), word(3));
    } else {
        (op.user, op.password, op.host, op.port, op.file) = (word(1), word(2), word(3), word(4), word(5));
    }
    submit_world_op(engine, op)
}

/// Check what TF checks of a world definition, warn (once per file loaded) about a
/// password in a file others can read, and hand it to the App (`TfEffect::WorldOp`).
pub(crate) fn submit_world_op(engine: &mut TfEngine, op: super::PendingWorldOp) -> TfCommandResult {
    if op.host.is_some() != op.port.is_some() {
        return TfCommandResult::Error(format!(
            "addworld: world {}: host and port must be both blank or both non-blank.", op.name));
    }
    if op.password.is_some() {
        warn_if_password_file_readable(engine);
    }
    engine.emit(super::effects::TfEffect::WorldOp(op));
    engine.set_global("?", super::TfValue::Integer(1));
    TfCommandResult::Success(None)
}

/// TF's warning for a world password in a loaded file that others can read.
fn warn_if_password_file_readable(engine: &mut TfEngine) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Some(file) = engine.loading_files.last().cloned() else { return };
        if !engine.password_warned_files.insert(file.clone()) {
            return;
        }
        if std::fs::metadata(&file).is_ok_and(|m| m.permissions().mode() & 0o044 != 0) {
            engine.emit(super::effects::TfEffect::error(
                "addworld: Warning: file contains passwords and is readable by others."));
        }
    }
    #[cfg(not(unix))]
    let _ = engine;
}

/// `/connect [-lqxbf] [<world>]` / `/connect [-lqxbf] <host> <port>` (`/help connect`):
/// open a world - the first defined one when none is named - or, given an address, a
/// temporary world for it. Whether the world exists is checked by the App when it gets
/// the request (`TfEffect::Connect`), after any `/addworld` before it has been applied.
///
/// TF brings the new socket to the foreground when `/connect` is run from the foreground
/// (typed, or from the foreground world's own trigger), and leaves it in the background
/// when run for a background world (its hook or trigger) - `-f`/`-b` override that.
pub fn cmd_connect(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut req = super::effects::ConnectRequest::default();
    let mut foreground = false;
    let mut rest: Vec<&str> = Vec::new();
    let mut options_done = false;
    for word in args.split_whitespace() {
        if !options_done && rest.is_empty() && word.len() > 1 && word.starts_with('-') {
            if word == "--" {
                options_done = true;
                continue;
            }
            for c in word[1..].chars() {
                match c {
                    'l' => req.no_login = true,
                    'q' => req.quiet = true,
                    'x' => req.ssl = true,
                    'b' => req.background = true,
                    'f' => foreground = true,
                    // tf's two lines (the options line was missing).
                    other => return invalid_option(engine, "CONNECT", other, "-lqxfb"),
                }
            }
        } else {
            rest.push(word);
        }
    }
    match rest.len() {
        0 => {}
        1 => req.world = Some(rest[0].to_string()),
        2 => {
            if engine.restrict_level >= super::RestrictLevel::World {
                return TfCommandResult::Error("CONNECT: arbitrary connections restricted".to_string());
            }
            req.host_port = Some((rest[0].to_string(), rest[1].to_string()));
        }
        _ => return TfCommandResult::Error("Usage: /connect [-lqxbf] [<world>]  or  /connect <host> <port>".to_string()),
    }
    if foreground {
        req.background = false;
    } else if !req.background && engine.typed_depth == 0 {
        let context = engine.context_world.last();
        req.background = context.is_some_and(|w| engine.current_world.as_ref().is_none_or(|fg| !fg.eq_ignore_ascii_case(w)));
    }
    engine.emit(super::effects::TfEffect::Connect(req));
    // The connection completes later (2 = pending, TF's own value for that).
    engine.set_global("?", super::TfValue::Integer(2));
    TfCommandResult::Success(None)
}

/// /load [-q] filename - Load and execute a TF script file
///
/// Options:
///   -q  Quiet mode - don't echo the "% Loading commands from..." message, for this
///       file or any file it loads
///
/// The file may contain TF commands starting with /; see `load_lines` for TF's rules.
/// Use /exit to abort loading early.
pub fn cmd_load(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if engine.restrict_level >= super::RestrictLevel::File {
        return TfCommandResult::Error("LOAD: restricted".to_string());
    }

    let args = args.trim();

    if args.is_empty() {
        return TfCommandResult::Error("Usage: /load [-q] filename".to_string());
    }

    // Parse options
    // tf's getopts: `-q`, `--`; another option is its error, named LOAD as tf names it
    // (user request 2026-12-10; it used to be read as part of the file's name).
    let (opts, at) = match scan_options(args, "q") {
        Ok(found) => found,
        Err(opt) => return invalid_option(engine, "LOAD", opt, "-q"),
    };
    let quiet = !opts.is_empty();
    let filename = &args[at..];
    if filename.is_empty() {
        return TfCommandResult::Error("Usage: /load [-q] filename".to_string());
    }

    load_file_internal(engine, filename, quiet)
}

/// /require [-q] filename - Load file only if not already loaded via /loaded
///
/// Same as /load, but if the file has already registered a token via /loaded,
/// the file will not be read again (but the LOAD hook is still called).
pub fn cmd_require(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if engine.restrict_level >= super::RestrictLevel::File {
        return TfCommandResult::Error("LOAD: restricted".to_string());
    }

    let args = args.trim();

    if args.is_empty() {
        return TfCommandResult::Error("Usage: /require [-q] filename".to_string());
    }

    // Parse options
    // tf's getopts: `-q`, `--`; another option is its error, named LOAD as tf names it
    // (user request 2026-12-10; it used to be read as part of the file's name).
    let (opts, at) = match scan_options(args, "q") {
        Ok(found) => found,
        Err(opt) => return invalid_option(engine, "LOAD", opt, "-q"),
    };
    let quiet = !opts.is_empty();
    let filename = &args[at..];
    if filename.is_empty() {
        return TfCommandResult::Error("Usage: /require [-q] filename".to_string());
    }

    // Note: We don't check loaded_tokens here - that's done by /loaded inside the file.
    // /require just calls /load; the difference is that files designed for /require
    // will have /loaded as their first command, which will abort if already loaded.
    load_file_internal(engine, filename, quiet)
}

/// /loaded token - Mark this file as loaded (for use with /require)
///
/// Should be the first command in a file designed for /require.
/// If the token has already been registered, aborts the file load and returns success.
/// Token should be unique (file's full path is recommended).
pub fn cmd_loaded(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let token = args.trim();

    if token.is_empty() {
        return TfCommandResult::Error("Usage: /loaded token".to_string());
    }

    // Check if already loaded
    if engine.loaded_tokens.contains(token) {
        // Already loaded - abort this file load
        return TfCommandResult::ExitLoad(1);
    }

    // Register the token
    engine.loaded_tokens.insert(token.to_string());
    TfCommandResult::Success(None)
}

/// /exit [n] - Abort loading the current file early (`/help exit`).
///
/// "When called directly or indirectly during a /load, /exit aborts
/// execution of all enclosing macro bodies" - the macro-body half is
/// `execute_macro_with_context`'s own `TfCommandResult::ExitLoad(_)` check,
/// not this function - "and aborts <n> (default 1) enclosing /load's."
/// `n` floors at 1 (`/exit 0` and `/exit -5` both behave like a bare
/// `/exit` - verified directly against real tf); `load_file_internal`
/// decrements it by one per enclosing file as it propagates outward.
///
/// "When called outside of a /load, /exit has no effect" (verified directly
/// against real tf - NOT "equivalent to /quit", despite this function's old
/// doc comment, which real tf's own help flatly contradicts).
pub fn cmd_exit(engine: &TfEngine, args: &str) -> TfCommandResult {
    if engine.loading_files.is_empty() {
        // Not loading a file - /exit has no effect (per TF spec)
        TfCommandResult::Success(None)
    } else {
        let n = args.trim().parse::<i64>().unwrap_or(1).max(1) as u32;
        TfCommandResult::ExitLoad(n)
    }
}

/// /hilite [<pattern> [= <response>]] (`/help hilite`): with a pattern, `/def -ah
/// -p%hpri -t"<pattern>" [= <response>]` ("h" is %hiliteattr), as `/gag` does; with none,
/// turn the %hilite flag on ("% Hilites enabled.").
pub fn cmd_hilite(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if args.trim().is_empty() {
        if let Err(e) = engine.assign_global("hilite", super::TfValue::Integer(1)) {
            return TfCommandResult::Error(e);
        }
        return TfCommandResult::Success(Some("% Hilites enabled.".to_string()));
    }
    define_attribute_trigger(engine, args, "h", "hpri")
}

/// /nohilite [<pattern>] (stdlib.tf): with a pattern, remove the display-attribute
/// triggers on it (`/untrig -aurfdhbBC0 - <pattern>`); with none, turn %hilite off.
pub fn cmd_nohilite(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let pattern = args.trim();
    if pattern.is_empty() {
        if let Err(e) = engine.assign_global("hilite", super::TfValue::Integer(0)) {
            return TfCommandResult::Error(e);
        }
        return TfCommandResult::Success(Some("% Hilites disabled.".to_string()));
    }
    cmd_untrig(engine, &format!("-aurfdhbBC0 - {}", pattern))
}

/// /partial regexp - Hilite matching portion of lines (partial hilite)
/// Equivalent to /def -Ph -F -tregexp
pub fn cmd_partial(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let pattern = args.trim();

    if pattern.is_empty() {
        return TfCommandResult::Error("Usage: /partial regexp".to_string());
    }

    // Get hiliteattr from variable (default "B" = bold)
    let hiliteattr = engine.get_var("hiliteattr")
        .map(|v| v.to_string_value())
        .unwrap_or_else(|| "B".to_string());

    let attrs = super::macros::parse_hiliteattr(&hiliteattr);
    // stdlib.tf: `/def -F -p%{hpri-0} -Ph -t"..."` - the whole match (part 0) in the
    // hilite attributes, fall-through, at priority %hpri.
    let priority = engine.get_var("hpri").map(|v| v.tf_int() as i32).unwrap_or(0);

    let partial_name = format!("__partial_{}", engine.next_macro_sequence);
    let macro_def = super::TfMacro {
        name: partial_name,
        body: String::new(),
        trigger: Some(super::TfTrigger {
            pattern: pattern.to_string(),
            match_mode: super::TfMatchMode::Regexp,
            compiled: regex::Regex::new(pattern).ok(),
        }),
        fall_through: true,
        priority,
        partials: vec![super::PartialSpec { part: super::PartialPart::Group(0), attrs }],
        ..Default::default()
    };

    let macro_num = engine.next_macro_sequence;
    engine.add_macro(macro_def);
    TfCommandResult::Success(Some(format!("{}", macro_num)))
}

/// /export variable - Make a global variable an environment variable
pub fn cmd_export(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let var_name = args.trim();

    if var_name.is_empty() {
        return TfCommandResult::Error("Usage: /export variable".to_string());
    }

    if let Some(value) = engine.get_var(var_name) {
        let val_str = value.to_string_value();
        std::env::set_var(var_name, &val_str);
        TfCommandResult::Success(None)
    } else {
        TfCommandResult::Error(format!("Variable '{}' not found.", var_name))
    }
}

/// /save [-a] <file> [<list-options>] - Save matching macros to `<file>`,
/// one per line in reloadable `/def` form (`/help save`: "the <list-options>
/// are the same as those in the /list command" - `macros::MacroFilter`, Job
/// 7's grammar; "Invisible macros will not be saved unless -i is
/// specified" - `MacroFilter`'s own default `InvisibleMode`). `-a` appends;
/// otherwise `<file>` is overwritten. Real tf's own `/save` writes ONLY
/// macros (no variables, no keybinding table) - verified directly against
/// real tf; the previous Clay implementation also dumped every variable and
/// every raw `/bind` entry unconditionally, ignoring its own arguments
/// entirely (no filter support, no `-a`), which is why a `/save` round-trip
/// through `/load` used to duplicate content instead of reproducing it.
///
/// Message wording matches real tf directly (verified): "Writing macros to
/// <file>" / "Appending macros to <file>" - not the previous "Saved to
/// '<file>'".
pub fn cmd_save(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if engine.restrict_level >= super::RestrictLevel::File {
        return TfCommandResult::Error("SAVE: restricted".to_string());
    }
    let mut rest = args.trim_start();

    // "-a" must be its own token (`/help save`: "/SAVE [-a] <file>") - unlike
    // <list-options>' own `-a<attrs>` (a completely different option, /def's
    // attribute flag), which only ever appears further along.
    let append = if let Some(after) = rest.strip_prefix("-a") {
        if after.is_empty() || after.starts_with(char::is_whitespace) {
            rest = after.trim_start();
            true
        } else {
            false
        }
    } else {
        false
    };
    // Any other option is tf's error (user request 2026-12-10; `/save -z` used to write a
    // file named "-z").
    if let Err(opt) = scan_options(rest, "a") {
        return invalid_option(engine, "SAVE", opt, "-a");
    }
    if let Some(after) = rest.strip_prefix("--").filter(|a| a.is_empty() || a.starts_with(char::is_whitespace)) {
        rest = after.trim_start();
    }

    let (filename, options) = match rest.find(char::is_whitespace) {
        Some(pos) => (&rest[..pos], rest[pos..].trim_start()),
        None => (rest, ""),
    };
    if filename.is_empty() {
        return TfCommandResult::Error("Usage: /save [-a] <file> [<list-options>]".to_string());
    }

    let default_style = super::macros::default_matching_style(engine);
    let filter = match super::macros::MacroFilter::parse(options, super::macros::FilterKind::List, default_style) {
        Ok(f) => f,
        Err(e) => return super::macros::option_error(engine, "SAVE", super::macros::DEF_USAGE, e),
    };

    let mut matched: Vec<&super::TfMacro> = engine.macros.iter().filter(|m| filter.matches(m)).collect();
    if filter.sort {
        matched.sort_by(|a, b| a.name.cmp(&b.name));
    }

    let mut last_number = 0u32;
    let mut output = String::new();
    for macro_def in &matched {
        output.push_str(&super::macros::format_def_line(macro_def));
        output.push('\n');
        last_number = macro_def.sequence_number;
    }
    engine.set_global("?", super::TfValue::Integer(last_number as i64));

    // Expand ~ to home directory
    if filename == "~" {
        return TfCommandResult::Error("Cannot save to home directory".to_string());
    }
    let expanded = engine.expand_tilde(filename);

    let write_result = if append {
        use std::io::Write as _;
        fs::OpenOptions::new().create(true).append(true).open(&expanded)
            .and_then(|mut f| f.write_all(output.as_bytes()))
    } else {
        fs::write(&expanded, &output)
    };

    match write_result {
        Ok(()) => {
            let verb = if append { "Appending" } else { "Writing" };
            TfCommandResult::Success(Some(format!("{} macros to {}", verb, expanded)))
        }
        Err(e) => TfCommandResult::Error(format!("Cannot write '{}': {}", expanded, e)),
    }
}

/// /log [-w[<world>]] [-i] [-l] [-g] [OFF|ON|<file>] - per-world output logging.
///
/// Resolving this needs `&mut App` (per-world settings, enumerating every world for a bare
/// `/log`), which this engine-only function does not have - always bounces to Clay's own
/// `/log` (`Command::Log`, parsed by `parse_log_command` and executed by
/// `commands::execute_log_command`), the same way `/send`'s flag forms do. See
/// `execute_log_command`'s doc comment for exactly what maps onto Clay's simpler
/// one-log-per-world model and what's accepted but not distinct.
pub fn cmd_log(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if let Err(opt) = scan_options(args.trim(), LOG_OPTIONS) {
        return invalid_option(engine, "LOG", opt, LOG_USAGE);
    }
    TfCommandResult::ClayCommand(format!("/log {}", args.trim()))
}

/// Parse a TF time string into a Duration
/// Formats: "S" (seconds, supports decimals), "M:S", "H:M:S"
/// Leading '-' is stripped (TF convention for repeat intervals)
pub fn parse_tf_time(s: &str) -> Option<Duration> {
    let s = s.strip_prefix('-').unwrap_or(s);
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        1 => {
            // Just seconds (supports decimals)
            let secs: f64 = parts[0].parse().ok()?;
            if secs < 0.0 { return None; }
            Some(Duration::from_secs_f64(secs))
        }
        2 => {
            // H:M, as in TF ("<hours>:<minutes>")
            let hours: f64 = parts[0].parse().ok()?;
            let mins: f64 = parts[1].parse().ok()?;
            if hours < 0.0 || mins < 0.0 { return None; }
            Some(Duration::from_secs_f64(hours * 3600.0 + mins * 60.0))
        }
        3 => {
            // H:M:S
            let hours: f64 = parts[0].parse().ok()?;
            let mins: f64 = parts[1].parse().ok()?;
            let secs: f64 = parts[2].parse().ok()?;
            if hours < 0.0 || mins < 0.0 || secs < 0.0 { return None; }
            Some(Duration::from_secs_f64(hours * 3600.0 + mins * 60.0 + secs))
        }
        _ => None,
    }
}

/// /repeat [-w[world]] [-n] [-i <name> [-o]] [-q] {[-time]|-S|-P} count command
///
/// `-i <name>`, `-o` and `-q` are Clay's own (user request 2026-12-16): a name a second
/// /repeat may not take while this one lives (`-o` replaces the one that has it), and
/// quiet - no message at all, the start notice included (`TfProcess::quiet`). A failure
/// sets `%?` to 0, and with `-q` says nothing.
pub fn cmd_repeat(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let quiet = repeat_is_quiet(args);
    match repeat_command(engine, args, quiet) {
        Ok(result) => result,
        Err(mut lines) => {
            engine.set_global("?", super::TfValue::Integer(0));
            if quiet {
                return TfCommandResult::Success(None);
            }
            let last = lines.pop().unwrap_or_default();
            for line in lines {
                engine.emit(super::effects::TfEffect::error(line));
            }
            TfCommandResult::Error(last)
        }
    }
}

/// Whether /repeat's options hold `-q`: read before the rest, so that every error the
/// options or the arguments after them cause is silent too.
fn repeat_is_quiet(args: &str) -> bool {
    let mut words = args.split_whitespace();
    while let Some(word) = words.next() {
        // The options end at the first word that isn't one (the count), and at `--`.
        let Some(letters) = word.strip_prefix('-') else { return false };
        if letters.is_empty() || letters == "-" {
            return false;
        }
        if letters.starts_with(|c: char| c.is_ascii_digit()) {
            continue; // the interval
        }
        for (at, c) in letters.char_indices() {
            match c {
                'q' => return true,
                // The rest of the word is the option's value; a bare `-i` takes the next.
                'w' | 'p' => break,
                'i' => {
                    if at + 1 == letters.len() {
                        words.next();
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    false
}

/// `/repeat`'s work; `Err` holds the lines to say (the last one the error itself).
fn repeat_command(engine: &mut TfEngine, args: &str, quiet: bool) -> Result<TfCommandResult, Vec<String>> {
    const REPEAT_USAGE: &str = "-<time> -PS -w<string> -n";
    let args = args.trim();
    if args.is_empty() {
        return Err(vec!["Usage: /repeat [-w[world]] [-n] {[-time]|-S|-P} count command".to_string()]);
    }

    let mut world: Option<String> = None;
    let mut no_initial_delay = false;
    let mut synchronous = false;
    let mut on_prompt = false;
    let mut interval: Option<Duration> = None;
    let mut priority: i32 = 0;
    let mut name: Option<String> = None;
    let mut replace = false;
    let mut remaining = args;

    // `-i`'s name: the rest of the word, else the next word.
    fn take_name<'a>(attached: &str, rest: &'a str) -> Result<(String, &'a str), Vec<String>> {
        let (value, tail) = if attached.is_empty() {
            let rest = rest.trim_start();
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        } else {
            (attached, rest)
        };
        if value.is_empty() || value.starts_with('-') {
            return Err(vec!["/repeat: -i needs a name".to_string()]);
        }
        Ok((value.to_string(), tail))
    }

    // Parse flags
    loop {
        remaining = remaining.trim_start();
        if remaining.is_empty() {
            break;
        }

        if remaining.starts_with("-w") {
            // -w or -wworld
            let rest = &remaining[2..];
            if rest.starts_with(char::is_whitespace) || rest.is_empty() {
                // -w with no world name — current world
                world = Some(String::new());
                remaining = rest.trim_start();
            } else {
                // -wworld
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                world = Some(rest[..end].to_string());
                remaining = &rest[end..];
            }
            continue;
        }

        if let Some(rest) = remaining.strip_prefix("-i") {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let (value, tail) = take_name(&rest[..end], &rest[end..])?;
            name = Some(value);
            remaining = tail;
            continue;
        }

        let flag = |remaining: &str, f: &str| remaining.starts_with(f)
            && (remaining.len() == 2 || remaining[2..].starts_with(char::is_whitespace));
        if flag(remaining, "-n") {
            no_initial_delay = true;
            remaining = &remaining[2..];
            continue;
        }
        if flag(remaining, "-o") {
            replace = true;
            remaining = &remaining[2..];
            continue;
        }
        if flag(remaining, "-q") {
            remaining = &remaining[2..];
            continue;
        }

        if flag(remaining, "-S") {
            synchronous = true;
            remaining = &remaining[2..];
            continue;
        }

        if flag(remaining, "-P") {
            on_prompt = true;
            remaining = &remaining[2..];
            continue;
        }

        // Check for -p priority
        if remaining.starts_with("-p") {
            let rest = &remaining[2..];
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if let Ok(p) = rest[..end].parse::<i32>() {
                priority = p;
                remaining = &rest[end..];
                continue;
            }
        }

        // Check for -time (e.g. -30, -0:30, -1:0:0)
        if remaining.starts_with('-') {
            let rest = &remaining[1..];
            let time_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let time_str = &rest[..time_end];
            // Must start with a digit to be a time value (not another flag)
            if time_str.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                if let Some(dur) = parse_tf_time(time_str) {
                    interval = Some(dur);
                    remaining = &rest[time_end..];
                    continue;
                }
            }
        }

        // Bundled letters (`-nS`, `-oqi foo`), `--`, or an option tf doesn't have: its error
        // (user request 2026-12-10; it used to read as "invalid count"). The options line
        // is tf's own, word for word: -i, -o and -q are Clay's.
        let token = remaining.split_whitespace().next().unwrap_or("");
        if token == "--" {
            remaining = &remaining[2..];
            break;
        }
        if token.len() > 1 && token.starts_with('-') && !token[1..].starts_with(|c: char| c.is_ascii_digit()) {
            let (opts, _) = match scan_options(token, "nSPoqi:w:p:") {
                Ok(found) => found,
                Err(opt) => {
                    let (first, second) = invalid_option_lines("REPEAT", opt, REPEAT_USAGE);
                    return Err(vec![first, second]);
                }
            };
            remaining = &remaining[token.len()..];
            for (opt, value) in opts {
                match opt {
                    'n' => no_initial_delay = true,
                    'S' => synchronous = true,
                    'P' => on_prompt = true,
                    'o' => replace = true,
                    'q' => {}
                    'w' => world = Some(value),
                    'i' => {
                        let (value, tail) = take_name(&value, remaining)?;
                        name = Some(value);
                        remaining = tail;
                    }
                    _ => match value.parse::<i32>() {
                        Ok(p) => priority = p,
                        Err(_) => {
                            let (first, second) = invalid_option_lines("REPEAT", 'p', REPEAT_USAGE);
                            return Err(vec![first, second]);
                        }
                    },
                }
            }
            continue;
        }

        break;
    }

    remaining = remaining.trim_start();

    // Parse count: integer or "i" for infinite
    let count_end = remaining.find(char::is_whitespace).unwrap_or(remaining.len());
    let count_str = &remaining[..count_end];
    let count: Option<u32> = if count_str.eq_ignore_ascii_case("i") {
        None // infinite
    } else if let Ok(n) = count_str.parse::<u32>() {
        if n == 0 {
            return Err(vec!["/repeat: count must be > 0".to_string()]);
        }
        Some(n)
    } else {
        return Err(vec![format!("/repeat: invalid count '{}'", count_str)]);
    };
    remaining = remaining[count_end..].trim_start();

    // Parse command (rest of args)
    let command = remaining.to_string();
    if command.is_empty() {
        return Err(vec!["/repeat: no command specified".to_string()]);
    }

    // The name: never a number (it would read as a pid where a pid goes), and while a
    // process has it, a second one is refused - or, with -o, takes its place.
    if replace && name.is_none() {
        return Err(vec!["/repeat: -o needs -i <name>".to_string()]);
    }
    if let Some(name) = &name {
        if name.bytes().all(|b| b.is_ascii_digit()) {
            return Err(vec!["/repeat: a process name can't be a number".to_string()]);
        }
        if let Some(pid) = engine.process_named(name) {
            if !replace {
                return Err(vec![format!("/repeat: process {} is already running (pid {}); -o replaces it", name, pid)]);
            }
            // Replaced, not killed: no KILL hook (that is /kill's), as /ps -c0 ends one.
            engine.remove_process_named(name);
        }
    }

    // Synchronous mode: execute all iterations immediately, each one's effects in order
    if synchronous {
        let iterations = count.unwrap_or(1);
        for _ in 0..iterations {
            for effect in engine.run_body(&command) {
                engine.emit(effect);
            }
        }
        return Ok(TfCommandResult::Success(None));
    }

    // Need an interval for async mode: %ptime when none is given (`/help repeat`)
    let interval_given = interval.is_some();
    let interval = interval.unwrap_or_else(|| {
        engine.get_var("ptime")
            .and_then(|v| super::special_vars::dtime_secs(&v.to_string_value()))
            .map(Duration::from_secs_f64)
            .unwrap_or(Duration::from_secs(1))
    });

    // Create process
    let id = engine.next_process_id;
    engine.next_process_id += 1;

    // TF runs the first iteration after one interval (`/help repeat`: "the first run is
    // not done until after the first interval"); -n runs it right away.
    let next_run = if no_initial_delay { Instant::now() } else { Instant::now() + interval };

    // Bound to the world it was invoked on: a bare -w means that world (TF); with no -w
    // at all Clay keeps the same binding rather than following the foreground world.
    let world = match world {
        Some(w) if w.is_empty() => engine.current_world.clone(),
        Some(w) => Some(w),
        None => engine.current_world.clone(),
    };
    engine.set_global("?", super::TfValue::Integer(id as i64));

    let process = TfProcess {
        id,
        command,
        interval,
        interval_given,
        count,
        remaining: count,
        next_run,
        world,
        synchronous: false,
        on_prompt,
        priority,
        kind: super::ProcessKind::Repeat,
        lines: Default::default(),
        disposition: Default::default(),
        name,
        quiet,
        source_open: false,
    };

    Ok(TfCommandResult::RepeatProcess(process))
}

/// /ps [-srq] [-w[<world>]] [<pid>] - List the background /quote and /repeat
/// processes (`/help ps`), in TF's own table: PID, time to the next run, type (q/r),
/// a quote's disposition (s/e/x), world, the interval when one was given, the runs a
/// /repeat has left - or the lines a /quote has left, where they are known (Clay's own) -
/// and the command. `-s` lists just the pids, one a line; `-r`/`-q` only /repeats or
/// /quotes; `-w` one world's (bare: the current one); a <pid> just that. `-<time> <pid>`
/// and `-c<count> <pid>` (Clay's own) change a process instead (`ps_change`).
pub fn cmd_ps(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut remaining = args.trim();
    let mut short = false;
    let mut repeats_only = false;
    let mut quotes_only = false;
    let mut world_arg: Option<Option<String>> = None; // Some(None) = bare -w; Some(Some(name)) = -w<name>
    let mut count_arg: Option<String> = None; // -c<count>, Clay's own
    let mut time_arg: Option<Duration> = None; // -<time>, Clay's own

    'options: while let Some(rest) = remaining.strip_prefix('-') {
        if rest.is_empty() {
            break;
        }
        if let Some(after_w) = rest.strip_prefix('w') {
            let token_end = after_w.find(char::is_whitespace).unwrap_or(after_w.len());
            let (value, tail) = after_w.split_at(token_end);
            world_arg = Some(if value.is_empty() { None } else { Some(value.to_string()) });
            remaining = tail.trim_start();
            continue;
        }
        let token_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (token, tail) = rest.split_at(token_end);
        if token == "-" {
            // `--`: the end of the options.
            remaining = tail.trim_start();
            break;
        }
        let mut at = 0;
        while let Some(c) = token[at..].chars().next() {
            match c {
                // -<time> (Clay's own), read as /quote reads its -<time> (`parse_tf_time`):
                // seconds, hours:minutes or hours:minutes:seconds. Letters after it in the
                // word are more options.
                c if c.is_ascii_digit() || c == '.' => {
                    let len = token[at..].find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == ':'))
                        .unwrap_or(token.len() - at);
                    let text = &token[at..at + len];
                    match parse_tf_time(text) {
                        Some(d) => time_arg = Some(d),
                        None => return TfCommandResult::Error(format!(
                            "PS -{text}: Invalid time (seconds, hours:minutes or hours:minutes:seconds)")),
                    }
                    at += len;
                    continue;
                }
                's' => short = true,
                'r' => repeats_only = true,
                'q' => quotes_only = true,
                // The rest of the word is the count (`-c5`, `-c+2`, `-c-1`), else the next
                // word (`-c 5`, `-c -1`).
                'c' => {
                    let attached = &token[at + 1..];
                    let tail = tail.trim_start();
                    if attached.is_empty() {
                        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
                        count_arg = Some(tail[..end].to_string());
                        remaining = tail[end..].trim_start();
                    } else {
                        count_arg = Some(attached.to_string());
                        remaining = tail;
                    }
                    continue 'options;
                }
                // tf's error (user request 2026-12-10; it used to read as "Invalid pid").
                // Its options line is tf's own, word for word: -c and -<time> are Clay's.
                other => return invalid_option(engine, "PS", other, "-srq -w<string>"),
            }
            at += c.len_utf8();
        }
        remaining = tail.trim_start();
    }

    if count_arg.is_some() || time_arg.is_some() {
        return ps_change(engine, time_arg, count_arg.as_deref(), remaining);
    }

    let world_filter = match world_arg {
        Some(name) => {
            let resolved = name.or_else(|| engine.current_world.clone());
            match resolved {
                Some(name) if engine.world_info_cache.iter().any(|w| w.name.eq_ignore_ascii_case(&name)) => Some(name),
                Some(name) => return TfCommandResult::Error(format!("PS -w: No world {}", name)),
                None => return TfCommandResult::Error("PS -w: No world".to_string()),
            }
        }
        None => None,
    };

    // A pid, or a process's name (`/repeat -i`).
    let pid_filter: Option<u32> = if remaining.is_empty() {
        None
    } else {
        match engine.process_ref(remaining) {
            Some(pid) => Some(pid),
            None => return TfCommandResult::Error(format!("Invalid pid: {}", remaining)),
        }
    };

    let procs: Vec<&TfProcess> = engine.processes.iter()
        .filter(|p| !repeats_only || p.kind == super::ProcessKind::Repeat)
        .filter(|p| !quotes_only || p.kind == super::ProcessKind::Quote)
        .filter(|p| world_filter.as_deref().is_none_or(|w| p.world.as_deref().is_some_and(|pw| pw.eq_ignore_ascii_case(w))))
        .filter(|p| pid_filter.is_none_or(|pid| p.id == pid))
        .collect();

    if short {
        if procs.is_empty() {
            return TfCommandResult::Success(None);
        }
        let ids: Vec<String> = procs.iter().map(|p| p.id.to_string()).collect();
        return TfCommandResult::Success(Some(ids.join("\n")));
    }

    // A NAME column before COMMAND when a listed process has a name (`/repeat -i`); with
    // none, tf's own table.
    let name_width = procs.iter().filter_map(|p| p.name.as_deref()).map(|n| n.chars().count()).max()
        .map(|w| w.max(4));
    let name_cell = |name: Option<&str>| match name_width {
        Some(width) => format!("{:<width$} ", name.unwrap_or("")),
        None => String::new(),
    };
    let now = Instant::now();
    let mut lines = vec![format!("  PID     NEXT T D WORLD       PTIME COUNT {}COMMAND", name_cell(Some("NAME")))];
    for p in procs {
        let (next, ptime) = if p.on_prompt {
            ("P".to_string(), "P".to_string())
        } else {
            let ptime = if p.interval_given { ps_time(p.interval) } else { String::new() };
            (ps_time(p.next_run.saturating_duration_since(now)), ptime)
        };
        let (kind, disposition, count) = match p.kind {
            // The lines a /quote has left (Clay's own; tf leaves it blank): unknown while
            // a `!command` may still print more.
            super::ProcessKind::Quote => ('q', p.disposition.letter(),
                if p.source_open { String::new() } else { p.lines.len().to_string() }),
            super::ProcessKind::Repeat => ('r', ' ', p.remaining.map_or("i".to_string(), |r| r.to_string())),
        };
        lines.push(format!("{:>5} {:>8} {} {} {:<8.8} {:>8} {:>5} {}{}",
            p.id, next, kind, disposition, p.world.as_deref().unwrap_or(""), ptime, count,
            name_cell(p.name.as_deref()), p.command));
    }
    TfCommandResult::Success(Some(lines.join("\n")))
}

/// `/ps -<time> <pid>` and `/ps -c<count> <pid>` (Clay's own), alone or together. Silent on
/// success, as /kill is; an error changes nothing.
///
/// `-<time>` (user request 2026-12-21) is the time between a process's runs - a /quote's
/// lines, a /repeat's runs - read as /quote reads its own. The next run is the new time after
/// the last one, or now if that has passed (never a burst to catch up); a process that ran
/// on prompts (`-P`) runs on the timer from then on. /ps shows it under PTIME.
///
/// `-c<count>` (user request 2026-12-15) sets the runs a /repeat has left (its COUNT): `5`
/// sets it, `+2` adds to it, `-1` takes from it. A count that comes to 0 ends the process at
/// once, as a /repeat ends when its count runs out (no KILL hook: that is /kill's). One that
/// repeats forever (COUNT `i`) can be given a count, never added to; a /quote has no count.
fn ps_change(engine: &mut TfEngine, time: Option<Duration>, count: Option<&str>, pid: &str) -> TfCommandResult {
    enum Change { Set(u32), Add(u32), Sub(u32) }
    let number = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse::<u32>().unwrap_or(u32::MAX));
    let change = match count {
        None => None,
        Some(count) => {
            let change = if let Some(n) = count.strip_prefix('+') {
                number(n).map(Change::Add)
            } else if let Some(n) = count.strip_prefix('-') {
                number(n).map(Change::Sub)
            } else {
                number(count).map(Change::Set)
            };
            match change {
                Some(change) => Some(change),
                None => return TfCommandResult::Error(format!(
                    "PS -c: Invalid count \"{}\" (a number, +number or -number)", count)),
            }
        }
    };
    let what = if change.is_some() { "PS -c" } else { "PS" };
    let pid = pid.trim();
    if pid.is_empty() {
        return TfCommandResult::Error(match (time.is_some(), change.is_some()) {
            (true, true) => "Usage: /ps -<time> -c<count> <pid>",
            (true, false) => "Usage: /ps -<time> <pid>",
            _ => "Usage: /ps -c<count> <pid>",
        }.to_string());
    }
    // A pid, or a process's name (`/repeat -i`).
    let Some(pid) = engine.process_ref(pid) else {
        return TfCommandResult::Error(format!("Invalid pid: {}", pid));
    };
    let Some(i) = engine.processes.iter().position(|p| p.id == pid) else {
        return TfCommandResult::Error(format!("{what}: no process {}", pid));
    };
    // Every check before anything changes.
    let p = &engine.processes[i];
    let left = match change {
        None => None,
        Some(_) if p.kind == super::ProcessKind::Quote => {
            return TfCommandResult::Error(format!("PS -c: process {} is a /quote, which has no count", pid));
        }
        Some(change) => Some(match (change, p.remaining) {
            (Change::Set(n), _) => n,
            (Change::Add(n), Some(r)) => r.saturating_add(n),
            (Change::Sub(n), Some(r)) => r.saturating_sub(n),
            (_, None) => return TfCommandResult::Error(format!(
                "PS -c: process {} repeats forever; give it a count without + or -", pid)),
        }),
    };
    let p = &mut engine.processes[i];
    if let Some(interval) = time {
        let now = Instant::now();
        p.next_run = if p.on_prompt {
            p.on_prompt = false;
            now + interval
        } else {
            // The loop moves next_run on by the interval at each run, so the last run was
            // due an interval before it.
            let since_last = p.interval.saturating_sub(p.next_run.saturating_duration_since(now));
            now + interval.saturating_sub(since_last)
        };
        p.interval = interval;
        p.interval_given = true;
    }
    match left {
        Some(0) => { engine.processes.remove(i); }
        Some(n) => p.remaining = Some(n),
        None => {}
    }
    TfCommandResult::Success(None)
}

/// A /ps time, as TF shows one: seconds to the millisecond under a minute, else h:mm:ss.
fn ps_time(d: Duration) -> String {
    let secs = d.as_secs_f64();
    if secs < 60.0 {
        format!("{:.3}", (secs * 1000.0).floor() / 1000.0)
    } else {
        let whole = d.as_secs();
        format!("{}:{:02}:{:02}", whole / 3600, whole / 60 % 60, whole % 60)
    }
}

/// /kill <pid>... - For each `<pid>` given, terminate the corresponding
/// process (`/help kill`). Each pid is processed independently - one bad
/// pid doesn't stop the rest (same pattern as /undef and /undefn: `/kill 1
/// nosuch 2` still kills both 1 and 2). Silent on success (matches real
/// tf's own behaviour - verified directly: neither pid is echoed back); a
/// missing or non-numeric pid prints its own `% [loc]KILL: ...` diagnostic
/// (`TfEngine::format_diag`, finding 25's convention), real tf's own
/// wording ("no process N" / "invalid or missing numeric argument",
/// matching `/undefn`'s own two failure messages).
pub fn cmd_kill(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /kill <pid>...".to_string());
    }

    let mut messages = Vec::new();
    for tok in args.split_whitespace() {
        // A pid, or a process's name (`/repeat -i`); the KILL hook is told the pid.
        match engine.process_ref(tok) {
            Some(pid) => {
                let before = engine.processes.len();
                engine.processes.retain(|p| p.id != pid);
                if engine.processes.len() < before {
                    // KILL hook: "pid (process ends)" - see /help hooks.
                    let outcome = super::hooks::fire_hook(engine, super::TfHookEvent::Kill, &pid.to_string());
                    for r in outcome.results {
                        if let TfCommandResult::Success(Some(m)) = r {
                            messages.push(m);
                        }
                    }
                } else {
                    messages.push(engine.format_diag(&format!("KILL: no process {}", pid)));
                }
            }
            None => {
                messages.push(engine.format_diag("KILL: invalid or missing numeric argument"));
            }
        }
    }

    if messages.is_empty() {
        TfCommandResult::Success(None)
    } else {
        TfCommandResult::Success(Some(messages.join("\n")))
    }
}

/// Convert glob pattern to regex (re-exported from macros for use here)
pub use super::macros::glob_to_regex;

// =============================================================================
// Tier 1: Simple commands
// =============================================================================

/// /toggle var - Toggle a variable between 0 and 1. Silent on success - real tf's own
/// `/toggle` (`/help toggle`) never echoes the new value (verified directly: only a
/// following `/echo %var` prints anything); Clay used to echo "name=newval" here, which
/// duplicated output for any script that also reads the variable back afterward (Job 15).
pub fn cmd_toggle(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let name = args.trim();
    if name.is_empty() {
        return TfCommandResult::Error("Usage: /toggle varname".to_string());
    }

    // TF's own /toggle (stdlib: `/test %1 := !%1`): a flag flips between off and on,
    // anything else between 0 and 1 - read and stored the way an expression would.
    let current = engine.get_var(name)
        .map(|v| super::special_vars::expr_value(name, v).to_bool())
        .unwrap_or(false);
    let new_val = super::TfValue::Integer(if current { 0 } else { 1 });
    match engine.assign_global(name, new_val) {
        Ok(()) => TfCommandResult::Success(None),
        Err(e) => TfCommandResult::Error(e),
    }
}

/// /return [expr] - Stop macro execution, set %? to expr result
pub fn cmd_return(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    if args.is_empty() {
        return TfCommandResult::Return("1".to_string());
    }

    match super::expressions::evaluate(engine, args) {
        Ok(value) => TfCommandResult::Return(value.to_string_value()),
        Err(e) => TfCommandResult::Error(format!("Expression error: {}", e)),
    }
}

/// /result [expr] - like /return, but when the enclosing macro was called
/// as a command (not as a function), the value is also echoed to tfout -
/// see macros::execute_macro_with_context. With no expression the value is
/// the empty string (TF: "If the expression is omitted, the return value
/// of the macro is the empty string" - unlike /return, whose no-argument
/// default is preserved above as-is per this job's brief).
pub fn cmd_result(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    if args.is_empty() {
        return TfCommandResult::Result(String::new());
    }

    match super::expressions::evaluate(engine, args) {
        Ok(value) => TfCommandResult::Result(value.to_string_value()),
        Err(e) => TfCommandResult::Error(format!("Expression error: {}", e)),
    }
}

/// /suspend - Suspend the process (Ctrl+Z)
pub fn cmd_suspend(engine: &mut TfEngine) -> TfCommandResult {
    engine.emit(super::effects::TfEffect::Suspend);
    TfCommandResult::Success(None)
}

/// /dokey name - Execute an edit key function by name
///
/// TF's full 35-name vocabulary (see `tf-help`'s `/dokey` table, and finding A / plan step
/// P1.11 in the TF-parity plan). Sets `%?` to TF's documented return value where that's
/// cheap to compute from the cached `KeyboardBufferState` (movement/deletion -> new cursor
/// position - deleting *forward* of the cursor never moves it, so DCH/DWORD/DEOL return the
/// unchanged position); everything else (recall, search, world switch, scrolling, redraw,
/// pause, ...) sets it to 1, same as `/not`'s pattern of `set_global("?", ...)` alongside
/// `Success(None)`.
///
/// Names that only need the cached buffer/cursor (BSPC, DLINE, LEFT, RIGHT, HOME, END, DCH,
/// WLEFT, WRIGHT) are performed synchronously via the existing `Goto`/`Delete`/`WordLeft`/
/// `WordRight` ops. Everything else needs real App/World state (input history, scrollback,
/// the world list, ...) that the engine can't reach, so it's deferred via
/// `PendingKeyboardOp::Dokey` to `App::process_pending_keyboard_ops` - see that function's
/// doc comment for how the resulting `KeyAction`s (NEWLINE -> `SendCommand`, REDRAW ->
/// `Redraw`, SOCKETB/F -> `SwitchedWorld`) are handled at the call site.
pub fn cmd_dokey(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    use super::{DokeyName, PendingKeyboardOp, TfValue};

    let name = args.trim().to_uppercase();
    if name.is_empty() {
        return TfCommandResult::Error("Usage: /dokey keyname".to_string());
    }

    // Cheap, synchronous names: cmd_dokey already has everything it needs in
    // `engine.keyboard_state`, so these don't need a PendingKeyboardOp::Dokey round trip.
    match name.as_str() {
        "BSPC" | "BACKSPACE" => {
            let pos = engine.keyboard_state.cursor_position;
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Delete(-1));
            engine.set_global("?", TfValue::Integer(pos.saturating_sub(1) as i64));
            return TfCommandResult::Success(None);
        }
        "DLINE" | "DELINE" => {
            // Delete entire line
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Goto(0));
            let len = engine.keyboard_state.buffer.len() as i32;
            if len > 0 {
                engine.pending_keyboard_ops.push(PendingKeyboardOp::Delete(len));
            }
            engine.set_global("?", TfValue::Integer(0));
            return TfCommandResult::Success(None);
        }
        "LEFT" => {
            let pos = engine.keyboard_state.cursor_position;
            if pos > 0 {
                engine.pending_keyboard_ops.push(PendingKeyboardOp::Goto(pos - 1));
            }
            engine.set_global("?", TfValue::Integer(pos.saturating_sub(1) as i64));
            return TfCommandResult::Success(None);
        }
        "RIGHT" => {
            let pos = engine.keyboard_state.cursor_position;
            let len = engine.keyboard_state.buffer.chars().count();
            let new_pos = if pos < len {
                engine.pending_keyboard_ops.push(PendingKeyboardOp::Goto(pos + 1));
                pos + 1
            } else {
                pos
            };
            engine.set_global("?", TfValue::Integer(new_pos as i64));
            return TfCommandResult::Success(None);
        }
        "HOME" => {
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Goto(0));
            engine.set_global("?", TfValue::Integer(0));
            return TfCommandResult::Success(None);
        }
        "END" => {
            let len = engine.keyboard_state.buffer.chars().count();
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Goto(len));
            engine.set_global("?", TfValue::Integer(len as i64));
            return TfCommandResult::Success(None);
        }
        "DCH" | "DELETE" => {
            let pos = engine.keyboard_state.cursor_position;
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Delete(1));
            engine.set_global("?", TfValue::Integer(pos as i64));
            return TfCommandResult::Success(None);
        }
        "WLEFT" => {
            let chars: Vec<char> = engine.keyboard_state.buffer.chars().collect();
            let mut pos = engine.keyboard_state.cursor_position;
            while pos > 0 && !chars[pos - 1].is_alphanumeric() {
                pos -= 1;
            }
            while pos > 0 && chars[pos - 1].is_alphanumeric() {
                pos -= 1;
            }
            engine.pending_keyboard_ops.push(PendingKeyboardOp::WordLeft);
            engine.set_global("?", TfValue::Integer(pos as i64));
            return TfCommandResult::Success(None);
        }
        "WRIGHT" => {
            let chars: Vec<char> = engine.keyboard_state.buffer.chars().collect();
            let mut pos = engine.keyboard_state.cursor_position;
            while pos < chars.len() && chars[pos].is_alphanumeric() {
                pos += 1;
            }
            while pos < chars.len() && !chars[pos].is_alphanumeric() {
                pos += 1;
            }
            engine.pending_keyboard_ops.push(PendingKeyboardOp::WordRight);
            engine.set_global("?", TfValue::Integer(pos as i64));
            return TfCommandResult::Success(None);
        }
        "BWORD" => {
            // Same skip-whitespace-then-skip-word algorithm as
            // InputArea::delete_word_before_cursor, run here against the cached buffer so
            // the cursor's landing position is cheap to report in %? without waiting for
            // App::process_pending_keyboard_ops to actually perform the delete.
            let buf = &engine.keyboard_state.buffer;
            let pos = engine.keyboard_state.cursor_position.min(buf.len());
            let mut chars: Vec<char> = buf[..pos].chars().collect();
            while chars.last().is_some_and(|c| c.is_whitespace()) {
                chars.pop();
            }
            while chars.last().is_some_and(|c| !c.is_whitespace()) {
                chars.pop();
            }
            let new_pos: usize = chars.iter().map(|c| c.len_utf8()).sum();
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Dokey(DokeyName::BackwardWord));
            engine.set_global("?", TfValue::Integer(new_pos as i64));
            return TfCommandResult::Success(None);
        }
        "DWORD" => {
            // Deleting forward of the cursor never moves it.
            let pos = engine.keyboard_state.cursor_position;
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Dokey(DokeyName::ForwardWord));
            engine.set_global("?", TfValue::Integer(pos as i64));
            return TfCommandResult::Success(None);
        }
        "DEOL" => {
            let pos = engine.keyboard_state.cursor_position;
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Dokey(DokeyName::KillToEol));
            engine.set_global("?", TfValue::Integer(pos as i64));
            return TfCommandResult::Success(None);
        }
        _ => {}
    }

    // Everything else needs real App/World state - deferred via PendingKeyboardOp::Dokey.
    // TF: "The return values of other actions aren't very useful" - 1 for all of them.
    let dokey_name = match name.as_str() {
        "UP" => DokeyName::CursorUp,
        "DOWN" => DokeyName::CursorDown,
        "NEWLINE" | "ENTER" => DokeyName::Newline,
        "RECALLB" => DokeyName::HistoryPrev,
        "RECALLF" => DokeyName::HistoryNext,
        "RECALLBEG" => DokeyName::HistoryBegin,
        "RECALLEND" => DokeyName::HistoryEnd,
        "SEARCHB" => DokeyName::HistorySearchBack,
        "SEARCHF" => DokeyName::HistorySearchForward,
        "SOCKETB" => DokeyName::WorldPrev,
        "SOCKETF" => DokeyName::WorldNext,
        "REDRAW" | "REFRESH" => DokeyName::Redraw,
        "CLEAR" => DokeyName::ClearView,
        "PAUSE" => DokeyName::Pause,
        "LNEXT" => DokeyName::LiteralNext,
        "PAGE" | "PAGEDN" | "PAGEDOWN" | "PGDN" => DokeyName::PageForward,
        "PAGEBACK" | "PAGEUP" | "PGUP" => DokeyName::PageBackward,
        "HPAGE" => DokeyName::HalfPageForward,
        "HPAGEBACK" => DokeyName::HalfPageBackward,
        "LINE" => DokeyName::LineForward,
        "LINEBACK" => DokeyName::LineBackward,
        "FLUSH" => DokeyName::Flush,
        "SELFLUSH" => DokeyName::SelectiveFlush,
        _ => return TfCommandResult::Error(format!("Unknown key name: {}", name)),
    };
    engine.pending_keyboard_ops.push(PendingKeyboardOp::Dokey(dokey_name));
    engine.set_global("?", TfValue::Integer(1));
    TfCommandResult::Success(None)
}

/// Every name TinyFugue's own `tf-lib/kbfunc.tf` defines a `/def -i dokey_<name>
/// = ...` wrapper macro for (see that file's own comment block and its 36
/// `dokey_<name>` lines) - the set `is_tf_command_name` accepts a `dokey_`
/// prefix for, and [`cmd_dokey_named`]'s own `match` arms below. TF-parity plan
/// Job 21 / P2.5.
pub const DOKEY_WRAPPER_NAMES: &[&str] = &[
    "bspc", "bword", "dch", "deol", "dline", "down", "dword", "end", "home", "left",
    "lnext", "newline", "pause", "recallb", "recallbeg", "recallend", "recallf",
    "redraw", "right", "searchb", "searchf", "socketb", "socketf", "up", "wleft",
    "wright", "page", "pageback", "hpage", "hpageback", "line", "lineback", "flush",
    "selflush", "pgup", "pgdn",
];

/// True iff `name` (already lower-cased, with no `dokey_` prefix) is one of
/// [`DOKEY_WRAPPER_NAMES`].
pub fn is_dokey_wrapper_name(name: &str) -> bool {
    DOKEY_WRAPPER_NAMES.contains(&name)
}

/// The current numeric prefix the way kbfunc.tf's own `(kbnum?:1)` idiom reads
/// it: `%kbnum` mirrored into `engine.global_vars` right before `execute()`
/// (`App::sync_tf_world_info`, TF-parity plan Job 20/P2.4) - unset *or exactly
/// zero* both default to `1`, matching TF's `?:` truthiness test exactly the
/// way `InputArea::take_kbnum` does on the App side.
fn engine_kbnum(engine: &TfEngine) -> i64 {
    match engine.global_vars.get("kbnum").and_then(super::TfValue::to_int) {
        Some(n) if n != 0 => n,
        _ => 1,
    }
}

/// `/dokey_<name>` (TF-parity plan Job 21/P2.5): the "second level" of TF's own
/// two-level key mapping (`/help keys`'s "Mapping Named Keys to functions" -
/// `key_<name>` macros call these). Real kbfunc.tf defines them as invisible
/// `-i` macros, which shadow this native fallback whenever the library is
/// loaded via ordinary macro-before-builtin precedence (`execute_command_impl`
/// checks `engine.macros` before `is_tf_command_name` - nothing special is
/// needed here for that).
///
/// Real TF's own `/dokey` builtin ([`cmd_dokey`]) is always a single step -
/// see that function's doc comment - so the handful of these wrappers that
/// kbfunc.tf documents as reading `%kbnum` itself (`dokey_left = /@test
/// kbgoto(kbpoint() - (kbnum?:1))`, and BSPC/DCH/WLEFT/WRIGHT/UP/DOWN
/// alongside it) have to apply that multiplication at this layer instead,
/// exactly the way the library macro does - a negative `kbnum` reverses
/// direction (tf-help `#kbnum`), same convention as `input_handler::
/// dispatch_action`'s own kbnum-aware arms. Everything else forwards to
/// `cmd_dokey` completely unchanged, either because it is already kbnum-aware
/// one layer down (DWORD, and every name `perform_dokey` routes through
/// `dispatch_action` - RECALLB/RECALLF/SEARCHB/SEARCHF/SOCKETB/SOCKETF/PAGE/
/// PAGEBACK/HPAGE/HPAGEBACK/LINE/LINEBACK all read `app.input.kbnum` there,
/// Job 20) or because kbfunc.tf's own body doesn't read `kbnum` for it either
/// (HOME/END/DLINE/DEOL/BWORD/NEWLINE/RECALLBEG/RECALLEND/REDRAW/PAUSE/LNEXT/
/// FLUSH/SELFLUSH).
pub fn cmd_dokey_named(engine: &mut TfEngine, name: &str) -> TfCommandResult {
    use super::{DokeyName, PendingKeyboardOp, TfValue};

    let n = engine_kbnum(engine);

    match name {
        "left" => {
            let pos = engine.keyboard_state.cursor_position as i64;
            let len = engine.keyboard_state.buffer.chars().count() as i64;
            let new_pos = (pos - n).clamp(0, len);
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Goto(new_pos as usize));
            engine.set_global("?", TfValue::Integer(new_pos));
            TfCommandResult::Success(None)
        }
        "right" => {
            let pos = engine.keyboard_state.cursor_position as i64;
            let len = engine.keyboard_state.buffer.chars().count() as i64;
            let new_pos = (pos + n).clamp(0, len);
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Goto(new_pos as usize));
            engine.set_global("?", TfValue::Integer(new_pos));
            TfCommandResult::Success(None)
        }
        "bspc" => {
            let pos = engine.keyboard_state.cursor_position as i64;
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Delete(-n as i32));
            let new_pos = if n >= 0 { (pos - n).max(0) } else { pos };
            engine.set_global("?", TfValue::Integer(new_pos));
            TfCommandResult::Success(None)
        }
        "dch" => {
            let pos = engine.keyboard_state.cursor_position as i64;
            engine.pending_keyboard_ops.push(PendingKeyboardOp::Delete(n as i32));
            let new_pos = if n >= 0 { pos } else { (pos + n).max(0) };
            engine.set_global("?", TfValue::Integer(new_pos));
            TfCommandResult::Success(None)
        }
        "wleft" => {
            let count = n.unsigned_abs();
            let forward = n < 0; // negative kbnum reverses direction
            let chars: Vec<char> = engine.keyboard_state.buffer.chars().collect();
            let mut pos = engine.keyboard_state.cursor_position.min(chars.len());
            for _ in 0..count {
                if forward {
                    while pos < chars.len() && chars[pos].is_alphanumeric() { pos += 1; }
                    while pos < chars.len() && !chars[pos].is_alphanumeric() { pos += 1; }
                    engine.pending_keyboard_ops.push(PendingKeyboardOp::WordRight);
                } else {
                    while pos > 0 && !chars[pos - 1].is_alphanumeric() { pos -= 1; }
                    while pos > 0 && chars[pos - 1].is_alphanumeric() { pos -= 1; }
                    engine.pending_keyboard_ops.push(PendingKeyboardOp::WordLeft);
                }
            }
            engine.set_global("?", TfValue::Integer(pos as i64));
            TfCommandResult::Success(None)
        }
        "wright" => {
            let count = n.unsigned_abs();
            let backward = n < 0; // negative kbnum reverses direction
            let chars: Vec<char> = engine.keyboard_state.buffer.chars().collect();
            let mut pos = engine.keyboard_state.cursor_position.min(chars.len());
            for _ in 0..count {
                if backward {
                    while pos > 0 && !chars[pos - 1].is_alphanumeric() { pos -= 1; }
                    while pos > 0 && chars[pos - 1].is_alphanumeric() { pos -= 1; }
                    engine.pending_keyboard_ops.push(PendingKeyboardOp::WordLeft);
                } else {
                    while pos < chars.len() && chars[pos].is_alphanumeric() { pos += 1; }
                    while pos < chars.len() && !chars[pos].is_alphanumeric() { pos += 1; }
                    engine.pending_keyboard_ops.push(PendingKeyboardOp::WordRight);
                }
            }
            engine.set_global("?", TfValue::Integer(pos as i64));
            TfCommandResult::Success(None)
        }
        "up" => {
            let count = n.unsigned_abs();
            let dokey = if n >= 0 { DokeyName::CursorUp } else { DokeyName::CursorDown };
            for _ in 0..count { engine.pending_keyboard_ops.push(PendingKeyboardOp::Dokey(dokey)); }
            engine.set_global("?", TfValue::Integer(1));
            TfCommandResult::Success(None)
        }
        "down" => {
            let count = n.unsigned_abs();
            let dokey = if n >= 0 { DokeyName::CursorDown } else { DokeyName::CursorUp };
            for _ in 0..count { engine.pending_keyboard_ops.push(PendingKeyboardOp::Dokey(dokey)); }
            engine.set_global("?", TfValue::Integer(1));
            TfCommandResult::Success(None)
        }
        // Everything else forwards unchanged to the raw single-step primitive -
        // see this function's own doc comment for why each of these either
        // already honors `kbnum` one layer down or is correct not to.
        other => cmd_dokey(engine, &other.to_uppercase()),
    }
}

/// /recordline [-lig] [-w[<world>]] [-t<time>] [-a<attrs>] [-p] [--] <text>
///
/// Put <text> into a history without showing or logging it (tf-help, checked against
/// real tf 5.0b8): `-w` the world's (bare: the current one), `-l` local, `-g` global (the
/// default), `-i` input. `-t` gives it a time (seconds since the epoch, as `/recall -t@`
/// shows), `-a` attributes, `-p` interprets `@{...}` inline. Leading spaces of <text> are
/// lost, as in TF.
pub fn cmd_recordline(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    use super::effects::RecordTarget;
    const USAGE: &str = "-lgi -w<string> -t<time> -a<string> -p";
    let mut rest = args.trim_start();
    let mut target = RecordTarget::Global;
    let mut world: Option<String> = None;
    let mut time: Option<f64> = None;
    let mut attrs = String::new();
    let mut inline = false;
    while let Some(after_dash) = rest.strip_prefix('-') {
        let end = after_dash.find(char::is_whitespace).unwrap_or(after_dash.len());
        let token = &after_dash[..end];
        rest = after_dash[end..].trim_start();
        if token.is_empty() || token == "-" {
            break;
        }
        for (at, c) in token.char_indices() {
            let value = &token[at + c.len_utf8()..];
            match c {
                'l' => target = RecordTarget::Local,
                'g' => target = RecordTarget::Global,
                'i' => target = RecordTarget::Input,
                'p' => inline = true,
                'w' => {
                    target = RecordTarget::World;
                    world = Some(value.to_string());
                    break;
                }
                't' => {
                    match value.parse::<f64>() {
                        Ok(t) => time = Some(t),
                        Err(_) => return TfCommandResult::Error(format!("RECORDLINE -t: invalid time \"{}\"", value)),
                    }
                    break;
                }
                'a' => {
                    attrs = value.to_string();
                    break;
                }
                other => return invalid_option(engine, "RECORDLINE", other, USAGE),
            }
        }
    }
    // -w names a world that must exist; a bare -w is the current one.
    let world = match world {
        Some(name) if name.is_empty() => engine.context_world_name(),
        Some(name) => {
            if !engine.world_info_cache.iter().any(|w| w.name.eq_ignore_ascii_case(&name)) {
                return TfCommandResult::Error(format!("RECORDLINE -w: No world {}", name));
            }
            Some(name)
        }
        None => None,
    };
    let vars = super::parser::AttrVars::of(engine);
    let mut text = if inline { super::parser::decode_inline_attrs(rest, &vars, false).unwrap_or_default() } else { rest.to_string() };
    if !attrs.is_empty() {
        if let Ok(mut parsed) = super::TfAttributes::parse(&attrs) {
            let var = |name: &str| engine.get_var(name).map(|v| v.to_string_value()).unwrap_or_default();
            parsed.expand(&var("hiliteattr"), &var("error_attr"), &var("warning_attr"));
            if !parsed.to_sgr().is_empty() {
                text = super::attrs::apply_to_line(&text, &parsed, &[]);
            }
        }
    }
    engine.emit(super::effects::TfEffect::RecordLine { text, target, world, time });
    TfCommandResult::Success(None)
}

/// /histsize [-lig] [-w[<world>]] [<size>] (`/help histsize`). TF's histories have a
/// capacity; Clay's don't - it keeps a world's whole output (and archives it) and the
/// whole input history - so this says so in TF's words, and a size can't be set (%? 0,
/// TF's failure; %histsize still holds what was asked for).
pub fn cmd_histsize(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut remaining = args.trim();
    let mut kind = "global".to_string();
    while let Some(rest) = remaining.strip_prefix('-') {
        if rest.is_empty() {
            break;
        }
        if let Some(after_w) = rest.strip_prefix('w') {
            let token_end = after_w.find(char::is_whitespace).unwrap_or(after_w.len());
            let (value, tail) = after_w.split_at(token_end);
            let name = if value.is_empty() { engine.context_world_name() } else { Some(value.to_string()) };
            match name {
                Some(name) if engine.world_info_cache.iter().any(|w| w.name.eq_ignore_ascii_case(&name)) => {
                    kind = format!("{} world", name);
                }
                Some(name) => return TfCommandResult::Error(format!("HISTSIZE -w: No world {}", name)),
                None => return TfCommandResult::Error("HISTSIZE -w: No world".to_string()),
            }
            remaining = tail.trim_start();
            continue;
        }
        let token_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (token, tail) = rest.split_at(token_end);
        if token == "-" {
            // `--`: the end of the options.
            remaining = tail.trim_start();
            break;
        }
        // tf's error for a letter it doesn't have (user request 2026-12-10; it used to read
        // as "Invalid size").
        if let Some(bad) = token.chars().find(|c| !"lig".contains(*c)) {
            return invalid_option(engine, "HISTSIZE", bad, "-lgi -w<string>");
        }
        if let Some(c) = token.chars().last() {
            kind = match c { 'l' => "local", 'i' => "input", _ => "global" }.to_string();
        }
        remaining = tail.trim_start();
    }

    engine.set_global("?", super::TfValue::Integer(0));
    if remaining.is_empty() {
        return TfCommandResult::Success(Some(format!("% {} history capacity is unlimited: Clay keeps all of it.", kind)));
    }
    match remaining.parse::<i64>() {
        Ok(size) if size > 0 => {
            engine.set_global("histsize", super::TfValue::Integer(size));
            TfCommandResult::Success(Some(format!("% {} history capacity is unlimited: Clay keeps all of it.", kind)))
        }
        _ => TfCommandResult::Error(format!("HISTSIZE: Invalid size {}", remaining)),
    }
}

/// /localecho [on|off] (`/help localecho`). With no argument, %? says whether the
/// current world's input is echoed locally (1) or left to the server (0). ON asks the
/// server not to echo (DONT ECHO), OFF asks it to (DO ECHO) - only for a connected world
/// that speaks telnet; the change happens when the server agrees. %? is then 1, or 0
/// when there was nothing to ask.
pub fn cmd_localecho(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let world = engine.context_world_name()
        .and_then(|name| engine.world_info_cache.iter().find(|w| w.name.eq_ignore_ascii_case(&name)).cloned());
    let on = match args.trim().to_lowercase().as_str() {
        "" => {
            let local = world.is_some_and(|w| w.local_echo);
            engine.set_global("?", super::TfValue::Integer(local as i64));
            return TfCommandResult::Success(None);
        }
        "on" | "1" => true,
        "off" | "0" => false,
        other => return TfCommandResult::Error(format!(
            "LOCALECHO: Invalid value \"{}\".  Valid values are: off (0), on (1)", other)),
    };
    match world {
        Some(w) if w.is_connected && w.telnet => {
            engine.emit(super::effects::TfEffect::LocalEcho { on, world: w.name });
            engine.set_global("?", super::TfValue::Integer(1));
        }
        _ => engine.set_global("?", super::TfValue::Integer(0)),
    }
    TfCommandResult::Success(None)
}

/// stdlib.tf's flag commands, each `/def -i <name> = /set <name> %*` (with `/sub`
/// and `/bamf` too): `/login off` sets %login; with no argument the variable is shown.
pub const FLAG_COMMANDS: &[&str] = &[
    "login", "quiet", "quitdone", "visual", "lp", "lpquote", "insert", "borg", "redef",
    "shpause", "sockmload", "background", "clearfull", "cleardone", "gpri", "hpri", "isize",
    "ptime", "wrapspace",
];

pub fn cmd_flag_command(engine: &mut TfEngine, var: &str, args: &str) -> TfCommandResult {
    let value = args.trim();
    if value.is_empty() {
        return super::parser::execute_command(engine, &format!("/set {}", var));
    }
    match engine.assign_global(var, super::TfValue::from(value)) {
        Ok(()) => TfCommandResult::Success(None),
        Err(e) => TfCommandResult::Error(e),
    }
}

/// `/kecho`, `/mecho`, `/qecho` (stdlib.tf's `~do_prefix`): on/off (and "all" for mecho)
/// set the flag; anything else is the prefix to echo with, and turns echoing on.
pub fn cmd_echo_prefix(engine: &mut TfEngine, which: &str, args: &str) -> TfCommandResult {
    let value = args.trim();
    let flag = format!("{}echo", which);
    let is_flag_value = matches!(value.to_lowercase().as_str(), "" | "off" | "0" | "on" | "1")
        || (which == "m" && matches!(value.to_lowercase().as_str(), "all" | "2"));
    if is_flag_value {
        return cmd_flag_command(engine, &flag, value);
    }
    let prefix = format!("{}prefix", which);
    engine.set_global(&prefix, super::TfValue::String(value.to_string()));
    let shown = format!("% {}={}", prefix, value);
    match engine.assign_global(&flag, super::TfValue::Integer(1)) {
        Ok(()) => TfCommandResult::Success(Some(shown)),
        Err(e) => TfCommandResult::Error(e),
    }
}

/// /replace old new string - Replace occurrences in string
pub fn cmd_replace(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /replace old new string".to_string());
    }

    // Parse: first two words are old and new, rest is string
    let parts: Vec<&str> = args.splitn(3, char::is_whitespace).collect();
    if parts.len() < 3 {
        return TfCommandResult::Error("Usage: /replace old new string".to_string());
    }

    let old = parts[0];
    let new = parts[1];
    let string = parts[2];

    let result = string.replace(old, new);
    // Command form both echoes the result AND sets %? to it (Job 15, verified directly
    // against real tf: `/replace a o banana` prints "bonono" and a following `%?` also
    // reads "bonono") - same "echo (command) or return (function)" dual nature as
    // /escape and /pwd below.
    engine.set_global("?", super::TfValue::String(result.clone()));
    TfCommandResult::Success(Some(result))
}

/// /tr domain range string - Translate characters
/// Maps each char in domain to the corresponding char in range
pub fn cmd_tr(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let _ = engine;
    let args = args.trim();
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /tr domain range string".to_string());
    }

    let parts: Vec<&str> = args.splitn(3, char::is_whitespace).collect();
    if parts.len() < 3 {
        return TfCommandResult::Error("Usage: /tr domain range string".to_string());
    }

    let domain: Vec<char> = parts[0].chars().collect();
    let range: Vec<char> = parts[1].chars().collect();
    let string = parts[2];

    let result = tr_translate(&domain, &range, string);
    TfCommandResult::Success(Some(result))
}

/// Core tr translation logic - shared by /tr command and tr() function
pub fn tr_translate(domain: &[char], range: &[char], string: &str) -> String {
    string.chars().map(|c| {
        if let Some(pos) = domain.iter().position(|&d| d == c) {
            if pos < range.len() {
                range[pos]
            } else if !range.is_empty() {
                *range.last().unwrap()
            } else {
                c
            }
        } else {
            c
        }
    }).collect()
}

// =============================================================================
// Tier 2: Trigger shortcuts
// =============================================================================

/// /trig pattern = body - Create unnamed trigger (glob mode)
pub fn cmd_trig(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /trig pattern = body".to_string());
    }

    let (pattern, body) = split_trigger_pattern_body(args);
    create_trigger_macro(engine, &pattern, &body, 0, None)
}

/// /trigp pri pattern = body - Create trigger with priority
pub fn cmd_trigp(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    let parts: Vec<&str> = args.splitn(2, char::is_whitespace).collect();
    if parts.len() < 2 {
        return TfCommandResult::Error("Usage: /trigp priority pattern = body".to_string());
    }

    let priority = parts[0].parse::<i32>().unwrap_or(0);
    let (pattern, body) = split_trigger_pattern_body(parts[1]);
    create_trigger_macro(engine, &pattern, &body, priority, None)
}

/// /trigc chance pattern = body - Create trigger with probability
pub fn cmd_trigc(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    let parts: Vec<&str> = args.splitn(2, char::is_whitespace).collect();
    if parts.len() < 2 {
        return TfCommandResult::Error("Usage: /trigc chance pattern = body".to_string());
    }

    let chance = parts[0].parse::<f32>().unwrap_or(1.0);
    let (pattern, body) = split_trigger_pattern_body(parts[1]);
    create_trigger_macro(engine, &pattern, &body, 0, Some(chance))
}

/// /trigpc pri chance pattern = body - Create trigger with priority and probability
pub fn cmd_trigpc(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();
    let parts: Vec<&str> = args.splitn(3, char::is_whitespace).collect();
    if parts.len() < 3 {
        return TfCommandResult::Error("Usage: /trigpc priority chance pattern = body".to_string());
    }

    let priority = parts[0].parse::<i32>().unwrap_or(0);
    let chance = parts[1].parse::<f32>().unwrap_or(1.0);
    let (pattern, body) = split_trigger_pattern_body(parts[2]);
    create_trigger_macro(engine, &pattern, &body, priority, Some(chance))
}

/// Split "pattern = body" or "pattern" from trigger shortcut args
fn split_trigger_pattern_body(args: &str) -> (String, String) {
    if let Some(eq_pos) = args.find('=') {
        let before = args[..eq_pos].trim_end();
        let after = args[eq_pos + 1..].trim_start();
        (before.to_string(), after.to_string())
    } else {
        (args.to_string(), String::new())
    }
}

/// Create a trigger macro (shared by /trig, /trigp, /trigc, /trigpc)
fn create_trigger_macro(engine: &mut TfEngine, pattern: &str, body: &str, priority: i32, probability: Option<f32>) -> TfCommandResult {
    let trig_name = format!("__trig_{}", engine.next_macro_sequence);
    let macro_def = super::TfMacro {
        name: trig_name,
        body: body.to_string(),
        trigger: Some(super::TfTrigger {
            pattern: pattern.to_string(),
            match_mode: super::TfMatchMode::Glob,
            compiled: regex::Regex::new(&super::macros::glob_to_regex(pattern)).ok(),
        }),
        priority,
        probability,
        ..Default::default()
    };

    let macro_num = engine.next_macro_sequence;
    engine.add_macro(macro_def);
    TfCommandResult::Success(Some(format!("{}", macro_num)))
}

/// /untrig [-a<attrs>] [-] <trigger> - remove the triggers on exactly <trigger>; with
/// -a, only those whose display attributes are among <attrs> (so stdlib.tf's `/nogag`,
/// `/untrig -ag - %*`, leaves a hilite on the same text alone). Silent, as in TF; "% No
/// trigger on <trigger>." when nothing matched.
pub fn cmd_untrig(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut rest = args.trim();
    let mut allowed: Option<String> = None;
    while let Some(word) = rest.split_whitespace().next().filter(|w| w.starts_with('-')) {
        rest = rest[word.len()..].trim_start();
        if word == "-" || word == "--" {
            break;
        }
        match word.strip_prefix("-a") {
            Some(attrs) => allowed = Some(attrs.to_string()),
            // tf's two lines, as tf-lib's `untrig` says them.
            None => return invalid_option(engine, "untrig", word[1..].chars().next().unwrap_or('-'), "-a<string>"),
        }
    }
    let pattern = rest;
    if pattern.is_empty() {
        return TfCommandResult::Error("Usage: /untrig [-a<attrs>] <trigger>".to_string());
    }
    // A macro's attributes are "among" the allowed ones when each of its letters is - and
    // any color counts as "C".
    let fits = |m: &super::TfMacro| -> bool {
        let Some(ref allowed) = allowed else { return true };
        let a = &m.attributes;
        let letters = [
            (a.exclusive, 'x'), (a.gag, 'g'), (a.norecord, 'G'), (a.nolog, 'L'), (a.noactivity, 'A'),
            (a.underline, 'u'), (a.reverse, 'r'), (a.bold, 'B'), (a.bell, 'b'), (a.hilite, 'h'),
            (a.error, 'E'), (a.warning, 'W'), (a.fg.is_some() || a.bg.is_some(), 'C'),
        ];
        let any = letters.iter().any(|(on, _)| *on);
        any && letters.iter().all(|(on, c)| !on || allowed.contains(*c))
    };
    let before = engine.macros.len();
    engine.macros.retain(|m| !(m.trigger.as_ref().is_some_and(|t| t.pattern == pattern) && fits(m)));
    if engine.macros.len() == before {
        return TfCommandResult::Success(Some(format!("% No trigger on {}.", pattern)));
    }
    engine.pattern_cache.clear();
    TfCommandResult::Success(None)
}

// =============================================================================
// Tier 3: World management
// =============================================================================

/// /unworld <name>... - For each `<name>` given, remove the definition of
/// the world with that name (`/help unworld`). Bounces to Clay's own native
/// `/unworld` (`Command::RemoveWorld`, `commands::execute_remove_world_command`)
/// the same way `/addworld` already does - this engine-only function has no
/// `&mut App` to actually delete a world with (the previous implementation
/// bounced to a Clay `/close` command that has never existed, so `/unworld`
/// did nothing at all before this job). Multiple names are forwarded as one
/// space-separated `Command::RemoveWorld` call so each is diagnosed
/// independently, same pattern as /kill and /undef.
pub fn cmd_unworld(args: &str) -> TfCommandResult {
    let args = args.trim();
    if args.is_empty() {
        return TfCommandResult::Error("Usage: /unworld <name>...".to_string());
    }
    TfCommandResult::ClayCommand(format!("/unworld {}", args))
}

// =============================================================================
// Tier 4: Spam detection
// =============================================================================

/// /watchdog [-w<world>] [off|on|n1 [n2]] - Suppress duplicate lines
pub fn cmd_watchdog(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut args = args.trim();

    // Parse optional -w<world> flag
    let mut target_world: Option<String> = None;
    if args.starts_with("-w") {
        let rest = &args[2..];
        if rest.is_empty() {
            return TfCommandResult::Error("Usage: /watchdog [-w<world>] [off|on|n1 [n2]]".to_string());
        }
        // -w<world> (no space) or -w <world> (with space)
        let (world_name, remainder) = if let Some(sp) = rest.find(char::is_whitespace) {
            (rest[..sp].trim(), rest[sp..].trim())
        } else {
            (rest.trim(), "")
        };
        if world_name.is_empty() {
            return TfCommandResult::Error("Usage: /watchdog [-w<world>] [off|on|n1 [n2]]".to_string());
        }
        target_world = Some(world_name.to_string());
        args = remainder;
    }

    if let Some(world) = target_world {
        // Per-world operation
        if args.is_empty() {
            // Report resolved config for this world
            let (status, n1, n2, source) = match engine.watchdog_overrides.get(&world) {
                Some(cfg) => (if cfg.enabled { "on" } else { "off" }, cfg.n1, cfg.n2, "(override)"),
                None => (
                    if engine.watchdog_enabled { "on" } else { "off" },
                    engine.watchdog_n1, engine.watchdog_n2, "(global)"
                ),
            };
            return TfCommandResult::Success(Some(format!(
                "watchdog[{}]={} (threshold={}, window={}) {}",
                world, status, n1, n2, source
            )));
        }

        match args.to_lowercase().as_str() {
            "on" => {
                let (n1, n2) = match engine.watchdog_overrides.get(&world) {
                    Some(cfg) => (cfg.n1, cfg.n2),
                    None => (engine.watchdog_n1, engine.watchdog_n2),
                };
                engine.watchdog_overrides.insert(world.clone(), super::WatchdogConfig { enabled: true, n1, n2 });
                TfCommandResult::Success(Some(format!("watchdog[{}]=on", world)))
            }
            "off" => {
                let (n1, n2) = match engine.watchdog_overrides.get(&world) {
                    Some(cfg) => (cfg.n1, cfg.n2),
                    None => (engine.watchdog_n1, engine.watchdog_n2),
                };
                engine.watchdog_overrides.insert(world.clone(), super::WatchdogConfig { enabled: false, n1, n2 });
                TfCommandResult::Success(Some(format!("watchdog[{}]=off", world)))
            }
            _ => {
                let parts: Vec<&str> = args.split_whitespace().collect();
                if let Ok(n1) = parts[0].parse::<usize>() {
                    let n2 = if parts.len() > 1 {
                        parts[1].parse::<usize>().unwrap_or_else(|_| {
                            engine.watchdog_overrides.get(&world).map(|c| c.n2).unwrap_or(engine.watchdog_n2)
                        })
                    } else {
                        engine.watchdog_overrides.get(&world).map(|c| c.n2).unwrap_or(engine.watchdog_n2)
                    };
                    engine.watchdog_overrides.insert(world.clone(), super::WatchdogConfig { enabled: true, n1, n2 });
                    TfCommandResult::Success(Some(format!(
                        "watchdog[{}]=on (threshold={}, window={})", world, n1, n2
                    )))
                } else {
                    TfCommandResult::Error("Usage: /watchdog [-w<world>] [off|on|n1 [n2]]".to_string())
                }
            }
        }
    } else {
        // Global operation (original behavior)
        if args.is_empty() {
            let status = if engine.watchdog_enabled { "on" } else { "off" };
            let mut msg = format!(
                "watchdog={} (threshold={}, window={})",
                status, engine.watchdog_n1, engine.watchdog_n2
            );
            if !engine.watchdog_overrides.is_empty() {
                let mut worlds: Vec<&String> = engine.watchdog_overrides.keys().collect();
                worlds.sort();
                for world in worlds {
                    let cfg = &engine.watchdog_overrides[world];
                    let ws = if cfg.enabled { "on" } else { "off" };
                    msg.push_str(&format!(
                        "\n  {}: {} (threshold={}, window={})",
                        world, ws, cfg.n1, cfg.n2
                    ));
                }
            }
            return TfCommandResult::Success(Some(msg));
        }

        match args.to_lowercase().as_str() {
            "on" => {
                engine.watchdog_enabled = true;
                TfCommandResult::Success(Some("watchdog=on".to_string()))
            }
            "off" => {
                engine.watchdog_enabled = false;
                TfCommandResult::Success(Some("watchdog=off".to_string()))
            }
            _ => {
                let parts: Vec<&str> = args.split_whitespace().collect();
                if let Ok(n1) = parts[0].parse::<usize>() {
                    engine.watchdog_n1 = n1;
                    if parts.len() > 1 {
                        if let Ok(n2) = parts[1].parse::<usize>() {
                            engine.watchdog_n2 = n2;
                        }
                    }
                    engine.watchdog_enabled = true;
                    TfCommandResult::Success(Some(format!(
                        "watchdog=on (threshold={}, window={})",
                        engine.watchdog_n1, engine.watchdog_n2
                    )))
                } else {
                    // tf's words (user request 2026-12-10).
                    TfCommandResult::Error("WATCHDOG: invalid or missing numeric argument".to_string())
                }
            }
        }
    }
}

/// /watchname [off|on|n1 [n2]] - Suppress spam from repeated character names
pub fn cmd_watchname(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let args = args.trim();

    if args.is_empty() {
        let status = if engine.watchname_enabled { "on" } else { "off" };
        return TfCommandResult::Success(Some(format!(
            "watchname={} (threshold={}, window={})",
            status, engine.watchname_n1, engine.watchname_n2
        )));
    }

    match args.to_lowercase().as_str() {
        "on" => {
            engine.watchname_enabled = true;
            TfCommandResult::Success(Some("watchname=on".to_string()))
        }
        "off" => {
            engine.watchname_enabled = false;
            TfCommandResult::Success(Some("watchname=off".to_string()))
        }
        _ => {
            let parts: Vec<&str> = args.split_whitespace().collect();
            if let Ok(n1) = parts[0].parse::<usize>() {
                engine.watchname_n1 = n1;
                if parts.len() > 1 {
                    if let Ok(n2) = parts[1].parse::<usize>() {
                        engine.watchname_n2 = n2;
                    }
                }
                engine.watchname_enabled = true;
                TfCommandResult::Success(Some(format!(
                    "watchname=on (threshold={}, window={})",
                    engine.watchname_n1, engine.watchname_n2
                )))
            } else {
                TfCommandResult::Error("Usage: /watchname [off|on|n1 [n2]]".to_string())
            }
        }
    }
}

// =============================================================================
// Job 15: missing builtins + stdlib one-liners (see the TF-parity plan, section B
// "Missing TF commands", and Phase 1 step P1.14).
// =============================================================================

/// /ismacro <macro-options> - the command FORM (distinct from the `ismacro(name)`
/// expression FUNCTION in expressions.rs, which only ever does an exact-name check).
/// Takes the same macro-option filter grammar `/list`/`/purge` use (Job 7's
/// `MacroFilter`) and sets %? to the sequence number of the LAST macro that matches
/// every given option, or 0 if none match - no output is echoed either way, matching
/// real tf's own `/ismacro` (a stdlib.tf macro, `/def -i ismacro = /test tfclose("o")%;
/// /@list -s -i %{*-@}`) exactly (verified directly: only %? changes).
///
/// This is what unblocks kbbind.tf's own `~bind_if_not_bound` (finding 28): once
/// stdlib.tf is NOT loaded (no macro named "ismacro" in scope to shadow this), a plain
/// `/ismacro -msimple -ib'^R'` reaches this native command instead of falling through
/// to Clay's Clay-command fallback as literal, unsubstituted text. The OTHER half of
/// finding 28 - that macro's own condition losing its "%1" - was a separate bug in
/// `control_flow::evaluate_condition` (see that function's own doc comment), fixed
/// alongside this.
pub fn cmd_ismacro(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let default_style = super::macros::default_matching_style(engine);
    // Real tf's own "/ismacro" is itself a stdlib.tf macro whose body
    // hardcodes "-i" ahead of whatever the caller passed (`/def -i ismacro
    // = /test tfclose("o")%; /@list -s -i %{*-@}`) - so a caller that
    // never mentions invisibility at all still matches an invisible macro
    // (verified directly: `/def -i foo = ...` then a bare `/ismacro foo`,
    // with no "-i" of its own, leaves %? nonzero). Prepending it here the
    // same way, ahead of the caller's own args, means a caller-supplied
    // "-I" (only-invisible) still wins - same left-to-right override order
    // real tf's own reconstructed command line has. Without this,
    // spedwalk.tf's own "/if /ismacro ~speedwalk%; /then ..." toggle never
    // saw its own (invisible, `-i`-defined) hook macro as already defined,
    // so `/speedwalk` could only ever take the "enable" branch.
    let filter = match super::macros::MacroFilter::parse(&format!("-i {}", args), super::macros::FilterKind::List, default_style) {
        Ok(f) => f,
        Err(e) => return super::macros::option_error(engine, "LIST", super::macros::LIST_USAGE, e),
    };
    let last = engine.macros.iter()
        .filter(|m| filter.matches(m))
        .map(|m| m.sequence_number)
        .max()
        .unwrap_or(0);
    engine.set_global("?", super::TfValue::Integer(last as i64));
    TfCommandResult::Success(None)
}

/// /isvar <name> - 1 if <name> is set as a variable (local or global scope), else 0.
/// No output, %? only - same shape as /ismacro above and real tf's own `/isvar`
/// (`/def -i isvar = /test tfclose("o")%; /listvar -msimple -- %*`).
pub fn cmd_isvar(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let name = args.trim().trim_start_matches('%');
    let set = if name.is_empty() { false } else { engine.get_var(name).is_some() };
    engine.set_global("?", super::TfValue::Integer(if set { 1 } else { 0 }));
    TfCommandResult::Success(None)
}

/// /features [<name>] - with no argument, prints the same `+name`/`-name` list as the
/// `features()` expression function (sharing its table, `super::expressions::features_table`);
/// with a `<name>`, sets %? to 1/0 (enabled/disabled or unknown) and prints nothing -
/// verified directly against real tf 5.0 beta 8 for both forms.
pub fn cmd_features(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let name = args.trim();
    let (order, off) = super::expressions::features_table();
    if name.is_empty() {
        let parts: Vec<String> = order.iter().map(|(key, disp)| {
            let on = !off.contains(key);
            format!("{}{}", if on { "+" } else { "-" }, disp)
        }).collect();
        TfCommandResult::Success(Some(parts.join(" ")))
    } else {
        let lname = name.to_lowercase();
        let known = order.iter().any(|(key, _)| *key == lname);
        let on = known && !off.contains(&lname.as_str());
        engine.set_global("?", super::TfValue::Integer(if on { 1 } else { 0 }));
        TfCommandResult::Success(None)
    }
}

/// /true - stdlib.tf: `/def -i true = /@test 1`. Silent (no output), sets %?=1. Note
/// `/not <command>` (finding 13) lives in `parser.rs` as `cmd_not`, not here - it needs
/// `execute_command_substituted`/`parse_eval_level`, both private to that module.
pub fn cmd_true(engine: &mut TfEngine, _args: &str) -> TfCommandResult {
    engine.set_global("?", super::TfValue::Integer(1));
    TfCommandResult::Success(None)
}

/// /false - stdlib.tf: `/def -i false = /@test 0`. Silent, %?=0.
pub fn cmd_false(engine: &mut TfEngine, _args: &str) -> TfCommandResult {
    engine.set_global("?", super::TfValue::Integer(0));
    TfCommandResult::Success(None)
}

/// /: - stdlib.tf's null command: `/def -i : = /@test 1`. Silent, %?=1 (same as /true -
/// TF documents both as a no-op that "always succeeds").
pub fn cmd_null(engine: &mut TfEngine, _args: &str) -> TfCommandResult {
    engine.set_global("?", super::TfValue::Integer(1));
    TfCommandResult::Success(None)
}

/// /first <args...> - stdlib.tf: `/def -i first = /result {1}`. Prints (command form)
/// and returns (%?) the first whitespace-separated word of its arguments.
pub fn cmd_first(args: &str) -> TfCommandResult {
    let first = args.split_whitespace().next().unwrap_or("").to_string();
    TfCommandResult::Result(first)
}

/// /rest <args...> - stdlib.tf: `/def -i rest = /result {-1}` - TF's `{-N}` means "all
/// but the first N" (finding C.5, fixed Job 8), so `{-1}` is every word after the first.
pub fn cmd_rest(args: &str) -> TfCommandResult {
    let rest = match args.trim().split_once(char::is_whitespace) {
        Some((_, rest)) => rest.trim_start().to_string(),
        None => String::new(),
    };
    TfCommandResult::Result(rest)
}

/// /last <args...> - stdlib.tf: `/def -i last = /result {L}` - the last word.
pub fn cmd_last(args: &str) -> TfCommandResult {
    let last = args.split_whitespace().last().unwrap_or("").to_string();
    TfCommandResult::Result(last)
}

/// /nth <n> <args...> (stdlib.tf: `/def -i nth = /result {1} > 0 ? shift({1}), {1} : ""`):
/// drop the first <n> words, then take the next one (1-based). Real tf: a non-numeric
/// or non-positive <n> gives "" (verified: `{1} > 0` is false whenever `{1}` isn't a
/// positive number - TF's own `>` on a non-numeric string is false, not an error).
pub fn cmd_nth(args: &str) -> TfCommandResult {
    let mut words = args.split_whitespace();
    let n = match words.next().and_then(|s| s.parse::<i64>().ok()) {
        Some(n) if n > 0 => n as usize,
        _ => return TfCommandResult::Result(String::new()),
    };
    let nth = words.nth(n - 1).unwrap_or("").to_string();
    TfCommandResult::Result(nth)
}

/// /ver - stdlib.tf's own `/ver` extracts just the version number out of `/version`'s
/// text via a regexp match on real tf's own output shape ("version X.Y. Copyright").
/// Clay's `/version` output doesn't have that shape (`get_version_string()`: "Clay vX.Y.Z
/// (build ...) [platform/arch]"), so this returns Clay's bare version number directly
/// (the `VERSION` constant) rather than porting a regexp that would never match.
pub fn cmd_ver() -> TfCommandResult {
    TfCommandResult::Result(crate::VERSION.to_string())
}

/// /nogag [<pattern>] - `/help nogag`: with no argument, turn off the `%gag` flag
/// (disabling all gag attributes) and print "% Gags disabled."; with a <pattern>,
/// remove a gag-attributed macro matching it (delegates to the existing `/untrig -ag`
/// implementation, per this job's own brief).
pub fn cmd_nogag(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let pattern = args.trim();
    if pattern.is_empty() {
        if let Err(e) = engine.assign_global("gag", super::TfValue::Integer(0)) {
            return TfCommandResult::Error(e);
        }
        TfCommandResult::Success(Some("% Gags disabled.".to_string()))
    } else {
        cmd_untrig(engine, &format!("-ag - {}", pattern))
    }
}

/// /sys <command> - a genuine native builtin (unlike real tf's own `/sys`, which is a
/// stdlib.tf macro over `/quote -S -decho`, `/def -i sys = /quote -S -decho \!!%{*-:}` -
/// this job's brief asks for it natively instead). Runs `<command>` inline via `sh -c`
/// (no interactive tty, same constraint `/sh` documents), echoes every stdout/stderr
/// line, and sets %? to the REAL process exit status (verified directly against real
/// tf's own `/sys`/`/quote`: %? after a shell command is its exit code, e.g. 7 after
/// "exit 7" - not a 0/1 boolean the way most other commands' %? is). Honours /restrict
/// (>= SHELL refuses, matching real tf's own "/sh" and "/quote !").
pub fn cmd_sys(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    if engine.restrict_level >= super::RestrictLevel::Shell {
        return TfCommandResult::Error("SYS: restricted".to_string());
    }
    let cmd = args.trim();
    if cmd.is_empty() {
        return TfCommandResult::Error("Usage: /sys <command>".to_string());
    }
    match std::process::Command::new("sh").arg("-c").arg(cmd).output() {
        Ok(output) => {
            let mut lines = Vec::new();
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                lines.push(line.to_string());
            }
            for line in String::from_utf8_lossy(&output.stderr).lines() {
                lines.push(line.to_string());
            }
            let code = output.status.code().unwrap_or(-1) as i64;
            engine.set_global("?", super::TfValue::Integer(code));
            if lines.is_empty() {
                TfCommandResult::Success(None)
            } else {
                TfCommandResult::Success(Some(lines.join("\n")))
            }
        }
        Err(e) => TfCommandResult::Error(format!("SYS: {}", e)),
    }
}

/// /restrict [SHELL|FILE|WORLD] - report or raise TF's security ratchet (`RestrictLevel`).
/// No argument: print "% restriction level: <level>" (verified directly against real
/// tf, lower-case level name). With an argument: raise the level - never lower it, per
/// `/help restrict`: "Once restriction has been set to a particular level, it can not
/// be lowered." Silent on success (verified: setting a level prints nothing itself,
/// only a later bare `/restrict` reports it).
pub fn cmd_restrict(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let arg = args.trim();
    if arg.is_empty() {
        return TfCommandResult::Success(Some(format!("restriction level: {}", engine.restrict_level.name())));
    }
    match super::RestrictLevel::parse(arg) {
        Some(level) => {
            if level > engine.restrict_level {
                engine.restrict_level = level;
            }
            TfCommandResult::Success(None)
        }
        None => TfCommandResult::Error(format!("RESTRICT: {}: not a valid restriction level", arg)),
    }
}

/// /core - real tf: on receipt of a fatal signal, dump core if `features("core")` is
/// enabled (a debugging aid for tf's own C implementation). Meaningless for Clay, which
/// has no such native crash-dump concept - report that instead of silently no-opping,
/// matching the wording style of Clay's other "not applicable" stubs (`/telnet`,
/// `/changes`, ...).
pub fn cmd_core() -> TfCommandResult {
    TfCommandResult::Success(Some("% /core: Not supported in Clay.".to_string()))
}

/// /xtitle <text> - put <text> on the console's terminal-tab/titlebar (`/help xtitle`,
/// tools.tf's own `/def -i xtitle = ...`, implemented natively here per this job's
/// brief). The engine has no terminal to write to - queues the request
/// (`TfEngine::pending_xtitle`) for `App::apply_pending_tf_console_ops` (main.rs) to
/// apply via crossterm's `SetTitle` command, mirroring `/dokey`'s own
/// `PendingKeyboardOp` "engine records, App drains" pattern. CLAUDE.md forbids ever
/// printing a raw escape sequence into the output area once the TUI is live - this
/// never does; `SetTitle` is queued straight to stdout by the drain. Console-only by
/// construction: a web/GUI/remote-console/daemon client has no terminal tab of its own
/// to rename, so `/xtitle` there is accepted (the field is set) but has no visible
/// effect - not a missing feature, just nothing to apply it to.
pub fn cmd_xtitle(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let text = args.trim();
    if text.is_empty() {
        return TfCommandResult::Error("Usage: /xtitle <text>".to_string());
    }
    engine.pending_xtitle = Some(text.to_string());
    TfCommandResult::Success(None)
}

/// /more [on|off|1|0] - stdlib.tf's `/set more %*`, which says how to page when turning
/// it on (verified: "% \"More\" paging enabled.  Use TAB to scroll."; "off" is silent).
/// Anything else is the flag's own validation error. A bare /more reports the setting
/// (user request 2026-11-14; real tf's bare /more is that error). %more is Clay's
/// more-paging (`special_vars::BOUND`, mirrored from Settings before each command): the
/// App applies it, in every interface.
pub fn cmd_more(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let arg = args.trim();
    if arg.is_empty() {
        let on = engine.get_var("more").is_some_and(super::special_vars::flag_is_on);
        return TfCommandResult::Success(Some(format!("% \"More\" paging is {}.", if on { "on" } else { "off" })));
    }
    if let Err(e) = engine.assign_global("more", super::TfValue::from(arg)) {
        return TfCommandResult::Error(format!("more: {}.", e));
    }
    if engine.get_var("more").is_some_and(super::special_vars::flag_is_on) {
        return TfCommandResult::Success(Some("% \"More\" paging enabled.  Use TAB to scroll.".to_string()));
    }
    TfCommandResult::Success(None)
}

/// /wrap [on|off|<n>] - stdlib.tf: `/def -i wrap = /if ({*} =/ '[0-9]*') /set
/// wrapsize=%*%; /set wrap=1%; /else /set wrap %*%; /endif` - a number sets the width
/// lines are wrapped at (%wrapsize) and turns wrapping on.
pub fn cmd_wrap(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let arg = args.trim();
    if arg.is_empty() {
        return TfCommandResult::Error("Usage: /wrap [on|off|<n>]".to_string());
    }
    let result = if arg.chars().all(|c| c.is_ascii_digit()) {
        engine.assign_global("wrapsize", super::TfValue::from(arg))
            .and_then(|_| engine.assign_global("wrap", super::TfValue::Integer(1)))
    } else {
        engine.assign_global("wrap", super::TfValue::from(arg))
    };
    match result {
        Ok(()) => TfCommandResult::Success(None),
        Err(e) => TfCommandResult::Error(e),
    }
}

/// /limit [-v] [-a] [-m<style>] [<pattern>] - `/help limit`: redraw the window showing
/// only lines matching <pattern> (`-v`: only NON-matching lines; `-a`: only lines with
/// attributes; `-m<style>`: simple/glob/regexp instead of `%matching`'s default). A
/// real feature (a filtered scrollback view), implemented on top of Clay's existing F4
/// filter popup (`FilterPopup`, main.rs) rather than a new one - this engine has no
/// access to `App`/`FilterPopup`, so it only parses the arguments and queues a
/// `PendingLimitOp` for `App::apply_pending_tf_console_ops` to act on (same "engine
/// records, App drains" pattern as `/xtitle`/`/more`/`/wrap` above).
///
/// Console-only by construction (finding 33 in the TF-parity plan): a web/GUI client's
/// F4 filter is independent client-side state (`app.js`'s own `openFilterPopup`), and
/// there is no existing WS message that drives it remotely from server-side text -
/// building one is explicitly out of this job's scope.
///
/// With no options and no pattern, `/limit` silently returns 1 if a limit is in effect,
/// 0 if not, as in TF (`TfEngine::screen`).
pub fn cmd_limit(engine: &mut TfEngine, args: &str) -> TfCommandResult {
    let mut remaining = args.trim();
    let mut invert = false;
    let mut attrs_only = false;
    let mut explicit_style: Option<super::TfMatchMode> = None;

    // tf's getopts (bundled `-va`, `--`); an option or style it doesn't have is its error
    // (user request 2026-12-10; `-z foo` used to become the pattern).
    let (opts, at) = match scan_options(remaining, "avm:") {
        Ok(found) => found,
        Err(opt) => return invalid_option(engine, "LIMIT", opt, "-av -m<string>"),
    };
    for (opt, value) in opts {
        match opt {
            'v' => invert = true,
            'a' => attrs_only = true,
            _ => match super::TfMatchMode::parse(&value) {
                Some(m) => explicit_style = Some(m),
                None => return invalid_enum_value("LIMIT", 'm', &value, MATCH_STYLES),
            },
        }
    }
    remaining = &remaining[at..];

    let pattern = if remaining.is_empty() { None } else { Some(remaining.to_string()) };
    if pattern.is_none() && !invert && !attrs_only && explicit_style.is_none() {
        let active = engine.screen.limit;
        engine.set_global("?", super::TfValue::Integer(active as i64));
    } else {
        let style = explicit_style.unwrap_or_else(|| super::macros::default_matching_style(engine));
        engine.pending_limit_op = Some(super::PendingLimitOp::Apply { pattern, invert, attrs_only, style });
    }
    TfCommandResult::Success(None)
}

/// /unlimit - clear any active `/limit`. See `cmd_limit`'s doc comment.
pub fn cmd_unlimit(engine: &mut TfEngine, _args: &str) -> TfCommandResult {
    engine.pending_limit_op = Some(super::PendingLimitOp::Clear);
    TfCommandResult::Success(None)
}

/// /relimit - re-apply the most recently applied `/limit`. See `cmd_limit`'s doc comment.
pub fn cmd_relimit(engine: &mut TfEngine, _args: &str) -> TfCommandResult {
    engine.pending_limit_op = Some(super::PendingLimitOp::Reapply);
    TfCommandResult::Success(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::QuoteDisposition;
    use super::super::RecallRange;
    use super::super::ProcessKind;
    use super::super::WorldInfoCache;
    use super::super::macros;
    use super::super::parser::execute_command;

    /// tf's getopts as `scan_options` reads it: bundled letters, a value attached (and may
    /// be empty), `--` ending the options, a lone `-` and text left alone, and the first
    /// letter the spec doesn't have.
    #[test]
    fn options_are_scanned_as_tfs_getopts_reads_them() {
        assert_eq!(scan_options("-nh  hi there", "hnWT:w:"), Ok((vec![('n', String::new()), ('h', String::new())], 5)));
        assert_eq!(scan_options("-wfoo -T x", "hnWT:w:"), Ok((vec![('w', "foo".to_string()), ('T', String::new())], 9)));
        assert_eq!(scan_options("-- -z", "hnWT:w:"), Ok((vec![], 3)));
        assert_eq!(scan_options("- -z", "hnWT:w:"), Ok((vec![], 0)));
        assert_eq!(scan_options("hello -z", "hnWT:w:"), Ok((vec![], 0)));
        assert_eq!(scan_options("-nz hi", "hnWT:w:"), Err('z'));
        assert_eq!(scan_options("-:", "a:"), Err(':'));
        assert_eq!(scan_options("", "q"), Ok((vec![], 0)));
    }

    // ---- /recall argument parsing tests ----

    fn recall_opts(args: &str) -> RecallOptions {
        match cmd_recall(&mut TfEngine::new(), args) {
            TfCommandResult::Recall(opts) => opts,
            other => panic!("Expected Recall result, got {:?}", other),
        }
    }

    #[test]
    fn test_recall_quoted_format_and_last_matching() {
        // The canonical bug: /recall -t"%m/%d/%y %H:%M:%S" /10
        let opts = recall_opts(r#"-t"%m/%d/%y %H:%M:%S" /10"#);
        assert!(opts.show_timestamps);
        assert_eq!(opts.timestamp_format.as_deref(), Some("%m/%d/%y %H:%M:%S"));
        assert_eq!(opts.range, RecallRange::LastMatching(10));
        assert_eq!(opts.pattern, None);
    }

    #[test]
    fn test_recall_i_parses_input_source() {
        // Cheap parser lock so a future flag refactor can't silently re-break -i (it was a
        // dead no-op for a while - see actions.rs's RecallSource::Input arm).
        assert_eq!(recall_opts("-i north").source, RecallSource::Input);
        assert_eq!(recall_opts("-i *tell*").pattern.as_deref(), Some("*tell*"));
    }

    #[test]
    fn test_recall_w_sets_world_not_source() {
        // Part B: -w<world> must only ever touch RecallOptions::world, never
        // `source` - this is what makes -i -wmud and -wmud (no -i) both work, since
        // they're now independent fields instead of one shared one.
        let opts = recall_opts("-wmud combat");
        assert_eq!(opts.world, RecallWorld::Named("mud".to_string()));
        assert_eq!(opts.source, RecallSource::Server);

        let opts = recall_opts("-w combat");
        assert_eq!(opts.world, RecallWorld::Current);
        assert_eq!(opts.source, RecallSource::Server);
    }

    #[test]
    fn test_recall_i_and_w_combine() {
        // The specific case that used to be impossible (both flags wrote the same
        // field): -i -wmud must set source=Input AND world=Named("mud") together,
        // regardless of option order.
        let opts = recall_opts("-i -wmud combat");
        assert_eq!(opts.source, RecallSource::Input);
        assert_eq!(opts.world, RecallWorld::Named("mud".to_string()));

        let opts = recall_opts("-wmud -i combat");
        assert_eq!(opts.source, RecallSource::Input);
        assert_eq!(opts.world, RecallWorld::Named("mud".to_string()));
    }

    #[test]
    fn test_recall_a_attrs_generalized() {
        // -ag: the one attribute letter with a distinct effect (show gagged lines).
        let opts = recall_opts("-ag combat");
        assert!(opts.show_gagged);
        assert_eq!(opts.suppress_attrs, "g");
        assert_eq!(opts.pattern.as_deref(), Some("combat"));

        // -a<attrs> consumes the WHOLE token as the attribute list (matching -t/-m/-w's own
        // "rest of token" convention here), not just a lone trailing 'g' - a multi-letter
        // list still sets show_gagged when 'g' is anywhere in it, and the full list is kept:
        // its display attributes come off the lines' own as they are shown.
        let opts = recall_opts("-agu combat");
        assert!(opts.show_gagged);
        assert_eq!(opts.suppress_attrs, "gu");

        // An attribute list without 'g' must NOT show gagged lines.
        let opts = recall_opts("-au combat");
        assert!(!opts.show_gagged);
        assert_eq!(opts.suppress_attrs, "u");
    }

    #[test]
    fn test_recall_context_options_parse() {
        let opts = recall_opts("-A2 combat");
        assert_eq!(opts.context_after, 2);
        assert_eq!(opts.context_before, 0);

        let opts = recall_opts("-B3 combat");
        assert_eq!(opts.context_before, 3);
        assert_eq!(opts.context_after, 0);

        let opts = recall_opts("-C1 combat");
        assert_eq!(opts.context_before, 1);
        assert_eq!(opts.context_after, 1);

        // Combined, in one command line.
        let opts = recall_opts("-B1 -A1 combat");
        assert_eq!(opts.context_before, 1);
        assert_eq!(opts.context_after, 1);
    }

    #[test]
    fn test_recall_hash_range_prefix_parses() {
        // "#" must be recognized immediately before <range>, setting show_line_numbers and
        // NOT itself becoming part of the range/pattern text.
        let opts = recall_opts("#10");
        assert!(opts.show_line_numbers);
        assert_eq!(opts.range, RecallRange::Last(10));

        let opts = recall_opts("#1-5 combat");
        assert!(opts.show_line_numbers);
        assert_eq!(opts.range, RecallRange::Range(1, 5));
        assert_eq!(opts.pattern.as_deref(), Some("combat"));

        // "#" combined with a preceding option.
        let opts = recall_opts("-l #10");
        assert!(opts.show_line_numbers);
        assert_eq!(opts.source, RecallSource::Local);
        assert_eq!(opts.range, RecallRange::Last(10));
    }

    #[test]
    fn test_recall_t_no_format() {
        // -t alone → show_timestamps true, no custom format, range applied
        let opts = recall_opts("-t /5");
        assert!(opts.show_timestamps);
        assert_eq!(opts.timestamp_format, None);
        assert_eq!(opts.range, RecallRange::LastMatching(5));
    }

    #[test]
    fn test_recall_quoted_format_with_pattern() {
        // Quoted format followed by a plain-text pattern
        let opts = recall_opts(r#"-t"%H:%M:%S" /10 hello"#);
        assert!(opts.show_timestamps);
        assert_eq!(opts.timestamp_format.as_deref(), Some("%H:%M:%S"));
        assert_eq!(opts.range, RecallRange::LastMatching(10));
        assert_eq!(opts.pattern.as_deref(), Some("hello"));
    }

    #[test]
    fn test_recall_unquoted_simple_format() {
        // -t%H:%M:%S (no spaces in format, no quotes needed)
        let opts = recall_opts("-t%H:%M:%S /3");
        assert!(opts.show_timestamps);
        assert_eq!(opts.timestamp_format.as_deref(), Some("%H:%M:%S"));
        assert_eq!(opts.range, RecallRange::LastMatching(3));
    }

    #[test]
    fn test_recall_no_args_returns_usage() {
        match cmd_recall(&mut TfEngine::new(), "") {
            TfCommandResult::Success(Some(msg)) => assert!(msg.contains("Usage")),
            other => panic!("Expected usage message, got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_beep() {
        let mut engine = super::TfEngine::new();
        // Default: 3 beeps
        let result = cmd_beep(&mut engine, "");
        assert!(matches!(result, TfCommandResult::Success(Some(ref s)) if s == "\x07\x07\x07"));
        // Explicit count
        let result = cmd_beep(&mut engine, "5");
        assert!(matches!(result, TfCommandResult::Success(Some(ref s)) if s == "\x07\x07\x07\x07\x07"));
        // Off
        let result = cmd_beep(&mut engine, "off");
        assert!(matches!(result, TfCommandResult::Success(Some(ref s)) if s == "beep off"));
        // Beep while off does nothing
        let result = cmd_beep(&mut engine, "");
        assert!(matches!(result, TfCommandResult::Success(None)));
        // On
        let result = cmd_beep(&mut engine, "on");
        assert!(matches!(result, TfCommandResult::Success(Some(ref s)) if s == "beep on"));
        // Works again
        let result = cmd_beep(&mut engine, "1");
        assert!(matches!(result, TfCommandResult::Success(Some(ref s)) if s == "\x07"));
    }

    #[test]
    fn test_cmd_beep_on_off_case_insensitive_and_count_capped() {
        let mut engine = super::TfEngine::new();

        // ON/OFF (uppercase, matching /help beep's own usage text) work the same as
        // lowercase, and set the "beep" variable.
        cmd_beep(&mut engine, "OFF");
        assert_eq!(engine.get_var("beep").map(|v| v.to_string_value()).as_deref(), Some("0"));
        cmd_beep(&mut engine, "ON");
        assert_eq!(engine.get_var("beep").map(|v| v.to_string_value()).as_deref(), Some("1"));

        // A huge count is capped sensibly rather than generating gigabytes of output.
        let result = cmd_beep(&mut engine, "999999");
        match result {
            TfCommandResult::Success(Some(s)) => assert_eq!(s.len(), 100, "expected the count to be capped at 100 beeps"),
            other => panic!("Expected Success(Some), got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_time() {
        let mut engine = TfEngine::new();

        // No format: defaults to %time_format ("%H:%M" - see TfEngine::new), which
        // never contains a literal digit-only string, but %? must still be set to
        // whatever it produced.
        let result = cmd_time(&mut engine, "");
        assert!(matches!(result, TfCommandResult::Success(Some(_))));
        assert!(engine.get_var("?").is_some());

        // An explicit numeric-yielding format
        let result = cmd_time(&mut engine, "%s");
        if let TfCommandResult::Success(Some(s)) = result {
            assert!(s.parse::<u64>().is_ok());
        } else {
            panic!("expected Success(Some(_))");
        }

        // A 4-digit year, unaffected by the current date
        let result = cmd_time(&mut engine, "%Y");
        if let TfCommandResult::Success(Some(s)) = result {
            assert_eq!(s.len(), 4);
            assert!(s.chars().all(|c| c.is_ascii_digit()));
        } else {
            panic!("expected Success(Some(_))");
        }

        // Clay's own kept extension: /time /command times a nested command instead.
        let result = crate::tf::parser::run_in_frame(&mut engine, |e| cmd_time(e, "/echo hi"));
        match result {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("hi"), "expected the echoed text in {msg:?}");
                assert!(msg.contains("Elapsed:"), "expected a timing line in {msg:?}");
            }
            other => panic!("expected Success(Some(_)), got {other:?}"),
        }
    }

    #[test]
    fn test_cmd_runtime() {
        let mut engine = TfEngine::new();

        let result = crate::tf::parser::run_in_frame(&mut engine, |e| cmd_runtime(e, "/echo hi"));
        match result {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("hi"), "expected the echoed text in {msg:?}");
                assert!(msg.contains("real="), "expected TF's real= line in {msg:?}");
                assert!(msg.contains("cpu="), "expected TF's cpu= line in {msg:?}");
            }
            other => panic!("expected Success(Some(_)), got {other:?}"),
        }

        // No argument is an error, matching /help runtime's "Usage" shape.
        assert!(matches!(cmd_runtime(&mut engine, ""), TfCommandResult::Error(_)));
    }

    #[test]
    fn test_cmd_lcd() {
        let mut engine = TfEngine::new();

        // Show current directory
        let result = cmd_lcd(&mut engine, "");
        assert!(matches!(result, TfCommandResult::Success(Some(_))));

        // Change to the platform temp dir (portable: `/tmp` does not exist on
        // Termux/Android, which uses $PREFIX/tmp).
        let tmp = std::env::temp_dir();
        let tmp_str = tmp.to_string_lossy().to_string();
        let result = cmd_lcd(&mut engine, &tmp_str);
        assert!(matches!(result, TfCommandResult::Success(_)));
        assert_eq!(engine.current_dir, Some(tmp_str));

        // Try non-existent directory
        let result = cmd_lcd(&mut engine, "/nonexistent_dir_12345");
        assert!(matches!(result, TfCommandResult::Error(_)));
    }

    /// A background `!` quote's lines, as the App gets them: the engine hands the command
    /// over unrun (`App::start_quote` runs it), so here it is run to the end.
    fn shell_quote_lines(engine: &TfEngine, lines: &[String], shell: &Option<Box<super::super::QuoteShell>>) -> Vec<String> {
        assert!(lines.is_empty(), "a background shell quote's lines come from its command");
        shell.as_ref().expect("the command to run").run_blocking(engine).expect("it runs").0
    }

    #[test]
    fn test_cmd_quote() {
        let mut engine = TfEngine::new();

        // A source is required (TF: "QUOTE: missing command character").
        match cmd_quote(&mut engine, "hello world") {
            TfCommandResult::Error(e) => assert_eq!(e, "QUOTE: missing command character"),
            other => panic!("expected TF's error, got {:?}", other),
        }
        assert!(matches!(cmd_quote(&mut engine, ""), TfCommandResult::Error(_)));

        // -decho, in the background by default (%ptime), its pid the /quote's value.
        match cmd_quote(&mut engine, "-decho `/echo test message") {
            TfCommandResult::Quote { lines, disposition, world, timing, pid, label, .. } => {
                assert_eq!(lines, vec!["test message"]);
                assert_eq!(disposition, QuoteDisposition::Echo);
                assert!(world.is_none());
                assert_eq!(timing, super::super::QuoteTiming::Every { interval: Duration::from_secs(1), given: false });
                let pid = pid.expect("a background quote is a process");
                assert_eq!(engine.get_var("?").map(|v| v.to_string_value()), Some(pid.to_string()));
                assert_eq!(label, "`\"/echo test message\"");
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }

        // -w names a world that must exist.
        match cmd_quote(&mut engine, "-wmyworld !echo hello") {
            TfCommandResult::Error(e) => assert_eq!(e, "QUOTE -w: No world myworld"),
            other => panic!("expected TF's error, got {:?}", other),
        }
        engine.world_info_cache.push(WorldInfoCache { name: "myworld".to_string(), ..Default::default() });
        match cmd_quote(&mut engine, "-wmyworld -2:30 !echo hello") {
            TfCommandResult::Quote { lines, disposition, world, timing, shell, .. } => {
                assert_eq!(shell_quote_lines(&engine, &lines, &shell), vec!["hello"]);
                assert_eq!(disposition, QuoteDisposition::Send);
                assert_eq!(world, Some("myworld".to_string()));
                // h:m, as in TF
                assert_eq!(timing, super::super::QuoteTiming::Every { interval: Duration::from_secs(9000), given: true });
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }
    }

    /// TF's option errors, word for word (checked against real tf 5.0b8).
    #[test]
    fn test_cmd_quote_option_errors() {
        let mut engine = TfEngine::new();
        engine.begin_frame();
        let result = cmd_quote(&mut engine, "-z !echo x");
        let frame = engine.end_frame();
        assert!(matches!(&frame[..], [super::super::effects::TfEffect::Error { msg, .. }] if msg == "QUOTE -z: invalid option"), "{:?}", frame);
        match result {
            TfCommandResult::Error(e) => assert_eq!(e, "QUOTE: options: -<time> -PS -w<string> -d<string> -s<string>"),
            other => panic!("got {:?}", other),
        }
        match cmd_quote(&mut engine, "-dfoo !echo x") {
            TfCommandResult::Error(e) => assert_eq!(e, "QUOTE -d: Invalid -d value \"foo\".  Valid values are: echo (0), send (1), exec (2)"),
            other => panic!("got {:?}", other),
        }
        match cmd_quote(&mut engine, "-S -sfoo -decho `/echo x") {
            TfCommandResult::Error(e) => assert_eq!(e, "QUOTE -s: Invalid -s value \"foo\".  Valid values are: off (0), on (1), full (2)"),
            other => panic!("got {:?}", other),
        }
        engine.begin_frame();
        let result = cmd_quote(&mut engine, "-1x !echo x");
        let _ = engine.end_frame();
        assert!(matches!(result, TfCommandResult::Error(ref e) if e.starts_with("QUOTE: options:")), "{:?}", result);
        match cmd_quote(&mut engine, "-S -decho '\"/nonexistent/clay-quote\"") {
            TfCommandResult::Error(e) => assert_eq!(e, "QUOTE: /nonexistent/clay-quote: No such file or directory"),
            other => panic!("got {:?}", other),
        }
    }

    /// <pre> and <suf> as TF builds them: `\` makes any character ordinary, a quoted
    /// source keeps the text after it verbatim, an unquoted one runs to the end of the
    /// line, and a <pre> means the lines are run, not sent.
    #[test]
    fn test_cmd_quote_prefix_suffix_and_default_disposition() {
        let mut engine = TfEngine::new();
        engine.begin_frame();
        assert!(matches!(cmd_quote(&mut engine, r"-S -decho a\b\\c\!d !echo x"), TfCommandResult::Success(None)));
        assert!(matches!(cmd_quote(&mut engine, "-S -decho !\"echo hi\" suf"), TfCommandResult::Success(None)));
        assert!(matches!(cmd_quote(&mut engine, "-S -decho !\"echo \\\"q\\\"\" end"), TfCommandResult::Success(None)));
        let echoed: Vec<String> = engine.end_frame().into_iter().filter_map(|e| match e {
            super::super::effects::TfEffect::Output { text, .. } => Some(text),
            _ => None,
        }).collect();
        assert_eq!(echoed, ["ab\\c!d x", "hi suf", "q end"]);

        match cmd_quote(&mut engine, "say !echo hello world") {
            TfCommandResult::Quote { lines, disposition, shell, .. } => {
                assert_eq!(shell_quote_lines(&engine, &lines, &shell), ["say hello world"]);
                assert_eq!(disposition, QuoteDisposition::Exec, "a <pre> means exec (/help quote)");
            }
            other => panic!("got {:?}", other),
        }
    }

    /// `-S`: done before the next command, -dexec lines run exactly as generated (no %
    /// expansion, no %; split), and %? is what the source returned.
    #[test]
    fn test_cmd_quote_sync_exec_and_values() {
        let mut engine = TfEngine::new();
        engine.set_global("foo", super::super::TfValue::String("bar".to_string()));
        let dir = std::env::temp_dir().join(format!("clay_quote_exec_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("lines");
        std::fs::write(&file, "/echo [%{foo}]\n/echo a%;/echo b\n").unwrap();
        engine.begin_frame();
        assert!(matches!(cmd_quote(&mut engine, &format!("-S -dexec '\"{}\"", file.display())), TfCommandResult::Success(None)));
        let frame = engine.end_frame();
        let echoed: Vec<String> = frame.into_iter().filter_map(|e| match e {
            super::super::effects::TfEffect::Output { text, .. } => Some(text),
            _ => None,
        }).collect();
        assert_eq!(echoed, ["[%{foo}]", "a%;/echo b"]);
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()).as_deref(), Some("1"), "a read file is 1");

        engine.begin_frame();
        let _ = cmd_quote(&mut engine, "-S -decho !exit 3");
        let _ = engine.end_frame();
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()).as_deref(), Some("3"), "the shell's status");

        // A TF command is expanded fully by default, not at all with -soff.
        engine.begin_frame();
        let _ = cmd_quote(&mut engine, "-S -decho `/echo [%{foo}]");
        let _ = cmd_quote(&mut engine, "-S -soff -decho `/echo [%{foo}]");
        let _ = cmd_quote(&mut engine, "-S -decho `\"/echo a%;/echo b\"suf");
        let echoed: Vec<String> = engine.end_frame().into_iter().filter_map(|e| match e {
            super::super::effects::TfEffect::Output { text, .. } => Some(text),
            _ => None,
        }).collect();
        assert_eq!(echoed, ["[bar]", "[%{foo}]", "asuf\nbsuf"]);

        // Standard error comes along, in order.
        engine.begin_frame();
        let _ = cmd_quote(&mut engine, "-S -decho !echo a; echo b >&2; echo c");
        let echoed: Vec<String> = engine.end_frame().into_iter().filter_map(|e| match e {
            super::super::effects::TfEffect::Output { text, .. } => Some(text),
            _ => None,
        }).collect();
        assert_eq!(echoed, ["a\nb\nc"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cmd_quote_ansi_stripping() {
        let mut engine = TfEngine::new();

        // Default: ANSI stripped from shell source
        let result = cmd_quote(&mut engine, "!printf '\\033[31mred\\033[0m'");
        match result {
            TfCommandResult::Quote { lines, strip_ansi, shell, .. } => {
                assert!(strip_ansi, "strip_ansi should default to true");
                assert_eq!(shell_quote_lines(&engine, &lines, &shell), vec!["red"], "ANSI should be stripped by default");
            }
            _ => panic!("Expected Quote result"),
        }

        // -A: ANSI preserved from shell source
        let result = cmd_quote(&mut engine, "-A !printf '\\033[31mred\\033[0m'");
        match result {
            TfCommandResult::Quote { lines, strip_ansi, shell, .. } => {
                assert!(!strip_ansi, "strip_ansi should be false with -A");
                assert!(shell_quote_lines(&engine, &lines, &shell)[0].contains('\x1b'), "ANSI sequences should be preserved with -A");
            }
            _ => panic!("Expected Quote result"),
        }

        // Default: ANSI stripped from a TF command's output too
        let result = cmd_quote(&mut engine, "`/echo \x1b[31mhello\x1b[0m");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert_eq!(lines, vec!["hello"], "ANSI stripped by default");
            }
            _ => panic!("Expected Quote result"),
        }

        // -A trailing with no source: error
        let result = cmd_quote(&mut engine, "-A");
        assert!(matches!(result, TfCommandResult::Error(_)), "bare -A with no source should error");
    }

    /// /sh asks the App to run the shell (`TfEffect::Shell`) after TF's "% Executing"
    /// line, which a gagging SHELL hook hides and -q leaves out along with the hook.
    #[test]
    fn test_cmd_sh_emits_shell_after_tf_message() {
        use super::super::effects::TfEffect;
        let run = |engine: &mut TfEngine, args: &str| {
            engine.begin_frame();
            let result = cmd_sh(engine, args);
            assert!(matches!(result, TfCommandResult::Success(None)), "{:?}", result);
            engine.end_frame()
        };
        let mut engine = TfEngine::new();
        engine.set_global("SHELL", super::super::TfValue::String("/bin/zsh".to_string()));

        let frame = run(&mut engine, "echo hi");
        assert!(matches!(&frame[..], [
            TfEffect::Output { text, .. },
            TfEffect::Shell { command: Some(cmd) },
        ] if text == "% Executing command: echo hi" && cmd == "echo hi"), "{:?}", frame);

        // A bare /sh is the shell world (`/shell`) where the build has them, else TF's
        // interactive %SHELL.
        if cfg!(feature = "shell-worlds") {
            for args in ["", "-q", "  "] {
                engine.begin_frame();
                let result = cmd_sh(&mut engine, args);
                assert!(matches!(&result, TfCommandResult::ClayCommand(c) if c == "/shell"), "{:?}: {:?}", args, result);
                assert!(engine.end_frame().is_empty(), "no hook, no message");
            }
        } else {
            let frame = run(&mut engine, "");
            assert!(matches!(&frame[..], [
                TfEffect::Output { text, .. },
                TfEffect::Shell { command: None },
            ] if text == "% Executing shell: /bin/zsh"), "{:?}", frame);
        }

        let frame = run(&mut engine, "-q echo hi");
        assert!(matches!(&frame[..], [TfEffect::Shell { command: Some(_) }]), "{:?}", frame);

        // A SHELL hook runs after the message; a gagging one hides it.
        let _ = crate::tf::parser::execute_command(&mut engine, "/def -hSHELL onsh = /echo hooked %*");
        let frame = run(&mut engine, "ls");
        let texts: Vec<&str> = frame.iter().filter_map(|e| match e { TfEffect::Output { text, .. } => Some(text.as_str()), _ => None }).collect();
        assert_eq!(texts, ["% Executing command: ls", "hooked command ls"]);
        let _ = crate::tf::parser::execute_command(&mut engine, "/def -ag -hSHELL onsh = /echo hooked %*");
        let frame = run(&mut engine, "ls");
        let texts: Vec<&str> = frame.iter().filter_map(|e| match e { TfEffect::Output { text, .. } => Some(text.as_str()), _ => None }).collect();
        assert_eq!(texts, ["hooked command ls"]);
    }

    #[test]
    fn test_cmd_quote_file() {
        use std::io::Write;
        let mut engine = TfEngine::new();

        // Create a temp file
        let temp_dir = std::env::temp_dir();
        let temp_file = temp_dir.join("clay_quote_test.txt");
        {
            let mut file = std::fs::File::create(&temp_file).unwrap();
            writeln!(file, "line one").unwrap();
            writeln!(file, "line two").unwrap();
            writeln!(file, "line three").unwrap();
        }

        // Test reading from file
        let path = temp_file.to_string_lossy();
        let result = cmd_quote(&mut engine, &format!("'\"{}\"", path));
        match result {
            TfCommandResult::Quote { lines, disposition, world, .. } => {
                assert_eq!(lines.len(), 3);
                assert_eq!(lines[0], "line one");
                assert_eq!(lines[1], "line two");
                assert_eq!(lines[2], "line three");
                assert_eq!(disposition, QuoteDisposition::Send);
                assert!(world.is_none());
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }

        // Test with prefix: run, not sent (TF: "exec" if there is a <pre>)
        let result = cmd_quote(&mut engine, &format!("say '\"{}\"", path));
        match result {
            TfCommandResult::Quote { lines, disposition, .. } => {
                assert_eq!(lines.len(), 3);
                assert_eq!(lines[0], "say line one");
                assert_eq!(lines[1], "say line two");
                assert_eq!(lines[2], "say line three");
                assert_eq!(disposition, QuoteDisposition::Exec);
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }

        // Test with -decho option
        let result = cmd_quote(&mut engine, &format!("-decho '\"{}\"", path));
        match result {
            TfCommandResult::Quote { lines, disposition, .. } => {
                assert_eq!(lines.len(), 3);
                assert_eq!(disposition, QuoteDisposition::Echo);
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }

        // Clean up
        let _ = std::fs::remove_file(&temp_file);
    }

    #[test]
    fn test_cmd_quote_shell() {
        let mut engine = TfEngine::new();

        // Test reading from shell command (using ! prefix)
        let result = cmd_quote(&mut engine, "!\"echo hello\"");
        match result {
            TfCommandResult::Quote { lines, disposition, world, shell, .. } => {
                assert_eq!(shell_quote_lines(&engine, &lines, &shell), ["hello"]);
                assert_eq!(disposition, QuoteDisposition::Send);
                assert!(world.is_none());
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }

        // Test with prefix
        let result = cmd_quote(&mut engine, "say !\"echo world\"");
        match result {
            TfCommandResult::Quote { lines, shell, .. } => {
                assert_eq!(shell_quote_lines(&engine, &lines, &shell), ["say world"]);
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }
    }

    #[test]
    fn test_cmd_quote_internal() {
        let mut engine = TfEngine::new();

        // Test reading from internal command (using ` prefix)
        // /version returns a success message
        let result = cmd_quote(&mut engine, "`\"/version\"");
        match result {
            TfCommandResult::Quote { lines, disposition, .. } => {
                assert!(!lines.is_empty());
                assert!(lines[0].contains("Clay") || lines[0].contains("TF"));
                assert_eq!(disposition, QuoteDisposition::Send);
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }

        // Test with prefix
        let result = cmd_quote(&mut engine, "think `\"/version\"");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert!(!lines.is_empty());
                assert!(lines[0].starts_with("think "));
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }

        // Test /version (Clay command) is also capturable
        let result = cmd_quote(&mut engine, "think `\"/version\"");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert!(!lines.is_empty());
                assert!(lines[0].contains("Clay v"));
            }
            _ => panic!("Expected Quote result, got {:?}", result),
        }
    }

    /// Regression test: `/quote :> `/l` used to silently produce "(no output)"
    /// because /l (and its full names /connections, /listsockets) were routed
    /// to TfCommandResult::ClayCommand, which cmd_quote's backtick-source
    /// handling explicitly cannot capture (see the D-quote-l-capture
    /// investigation). /l is now a genuine TF-native command
    /// (cmd_connections) that returns real text, same as /version already did.
    #[test]
    fn test_cmd_quote_l_captures_connections_output() {
        let mut engine = TfEngine::new();
        engine.current_world = Some("MyMud".to_string());
        engine.world_info_cache.push(WorldInfoCache {
            name: "MyMud".to_string(),
            is_connected: true,
            unseen_lines: 3,
            ..Default::default()
        });

        // Unquoted backtick source, exactly as the user typed it.
        let result = cmd_quote(&mut engine, ":> `/l");
        match result {
            TfCommandResult::Quote { lines, disposition, .. } => {
                assert!(!lines.is_empty(), "expected /l's world-list output to be captured, got no lines");
                assert!(lines.iter().any(|l| l.contains("MyMud")),
                    "expected the connected world's name in the captured output: {:?}", lines);
                assert!(lines.iter().all(|l| l.starts_with(":> ")),
                    "every captured line must carry the prefix: {:?}", lines);
                // A <pre> means the lines are run (TF), which sends plain text anyway.
                assert_eq!(disposition, QuoteDisposition::Exec);
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }

        // /connections and /listsockets are full-name aliases for the same command.
        for alias in ["`/connections", "`/listsockets"] {
            let result = cmd_quote(&mut engine, alias);
            match result {
                TfCommandResult::Quote { lines, .. } => {
                    assert!(lines.iter().any(|l| l.contains("MyMud")), "alias {alias} did not capture output");
                }
                other => panic!("alias {alias}: expected Quote result, got {:?}", other),
            }
        }
    }

    /// Same bug, same fix, different command: /fg with no arguments is documented as
    /// "equivalent to /connections" but still routed through ClayCommand until now.
    #[test]
    fn test_cmd_quote_fg_no_args_captures_connections_output() {
        let mut engine = TfEngine::new();
        engine.current_world = Some("MyMud".to_string());
        engine.world_info_cache.push(WorldInfoCache {
            name: "MyMud".to_string(),
            is_connected: true,
            ..Default::default()
        });

        let result = cmd_quote(&mut engine, "`/fg");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert!(lines.iter().any(|l| l.contains("MyMud")),
                    "expected /fg (no args) to capture the same output as /connections: {:?}", lines);
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }

        // /fg <world> is a real switch action, not informational - it gives no lines, and
        // still happens (a Clay command), unlike the no-args form above.
        let _ = engine.take_effects();
        let result = cmd_quote(&mut engine, "`/fg MyMud");
        match result {
            TfCommandResult::Quote { lines, .. } => assert!(lines.is_empty(), "{:?}", lines),
            other => panic!("Expected a quote of nothing for /fg <world>, got {:?}", other),
        }
        assert!(engine.take_effects().iter().any(|e| matches!(e, super::super::effects::TfEffect::Clay { .. })),
            "the switch itself still happens");
    }

    /// Same bug, same fix: /ban (list banned hosts) was never in TF's own command
    /// table at all, so it always fell through to the generic ClayCommand fallback -
    /// same silent-drop symptom as /l before that fix.
    #[test]
    fn test_cmd_quote_ban_captures_banlist_output() {
        let mut engine = TfEngine::new();

        // Empty ban list: still real captured text, just the "no bans" message.
        let result = cmd_quote(&mut engine, "`/ban");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert!(lines.iter().any(|l| l.contains("No hosts are currently banned")),
                    "expected the empty-ban-list message to be captured: {:?}", lines);
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }

        // Populated ban list: the banned host must appear in the captured text.
        engine.ban_info_cache.push(("1.2.3.4".to_string(), "temporary".to_string(), "too many failed logins".to_string()));
        let result = cmd_quote(&mut engine, "`/ban");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert!(lines.iter().any(|l| l.contains("1.2.3.4")),
                    "expected the banned host to appear in captured output: {:?}", lines);
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_quote_backtick_captures_tf_command_output_finding_14() {
        // The exact mechanism grep.tf's /fgrep relies on: `` `"<TF_cmd>" `` must capture
        // the command's actual output (execute it through the engine and collect every
        // Success(Some) line), not produce an empty/uncaptured invocation.
        let mut engine = TfEngine::new();

        let result = cmd_quote(&mut engine, "`/echo banana");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert_eq!(lines, vec!["banana".to_string()]);
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }

        // A multi-line Success(Some) message must be split into one generated line each.
        let result = cmd_quote(&mut engine, "`/echo one\ntwo\nthree");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert_eq!(lines, vec!["one".to_string(), "two".to_string(), "three".to_string()]);
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }

        // <pre> is prepended to every captured line.
        let result = cmd_quote(&mut engine, "captured: `/echo banana");
        match result {
            TfCommandResult::Quote { lines, .. } => {
                assert_eq!(lines, vec!["captured: banana".to_string()]);
            }
            other => panic!("Expected Quote result, got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_quote_hash_source_is_recall_shorthand() {
        // "/help quote"'s own "nearly equivalent pairs": `/quote <opts> `/recall <args>`
        // == `/quote <opts> #<args>` - the '#' source must reach the SAME Recall-result
        // path the explicit backtick form does (needs the caller's output_lines, so it
        // comes back as recall_opts, not already-resolved lines).
        let mut engine = TfEngine::new();

        let result = cmd_quote(&mut engine, "#\"combat\"");
        match result {
            TfCommandResult::Quote { recall_opts: Some((opts, prefix)), lines, .. } => {
                assert_eq!(opts.pattern.as_deref(), Some("combat"));
                assert_eq!(prefix, "");
                assert!(lines.is_empty());
            }
            other => panic!("Expected Quote with recall_opts, got {:?}", other),
        }

        // Explicit backtick spelling of the exact same thing must behave identically.
        let result = cmd_quote(&mut engine, "`\"/recall combat\"");
        match result {
            TfCommandResult::Quote { recall_opts: Some((opts, _)), .. } => {
                assert_eq!(opts.pattern.as_deref(), Some("combat"));
            }
            other => panic!("Expected Quote with recall_opts, got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_gag_ungag() {
        let mut engine = TfEngine::new();

        // Add a gag
        let result = cmd_gag(&mut engine, "spam*");
        assert!(matches!(result, TfCommandResult::Success(_)));
        assert!(engine.macros.iter().any(|m| m.attributes.gag));

        // Remove the gag
        let result = cmd_ungag(&mut engine, "spam*");
        assert!(matches!(result, TfCommandResult::Success(_)));
        assert!(!engine.macros.iter().any(|m| m.attributes.gag && m.trigger.as_ref().map(|t| t.pattern == "spam*").unwrap_or(false)));
    }

    const CRYPT_TF: &str = r#";
;
; encrypt.tf
;    This is an implimentation of some really simple encryption.
;    Its probably slightly more effective then say rot13. Don't
;    trust this code to deter dedicated people. Trust this code
;    to baffle newbies.
;
; Useage:
;    /e <text>                 Encrypts <text> using the password set by
;                              the /passwd command.
;    /passwd <text>            Set the password to <text>.
;

/def random = /echo -- %R

/def passwd = \
   /let i=0%;\
   /let eol=$[strlen({*})]%;\
   /while (i < eol) \
      /let char=$[ascii(substr({*},i,1))]%;\
      /if (char >= 32) \
         /if (char <=  126) \
            /let tmppwd=%tmppwd$[char(char)]%;\
         /endif%;\
      /endif%;\
      /test ++i%;\
   /done%;\
   /def crypt_pwd=%tmppwd%;\

/def encrypt = \
   /let i=0%;\
    /while (i < strlen({*})) \
      /let char=$[mod(ascii(substr({*},i,1)) + \
         ascii(substr(${crypt_pwd},mod(i,strlen(${crypt_pwd})),1)) - \
         64,95)+32]%;\
      /let printable=x$(/makeprintable %{i} %{char})x%;\
      /let result=%result$[substr(printable,1,strlen(printable)-2)]%;\
      /test ++i%;\
   /done%;\
   /echo -- %result%;\

/def decrypt = \
   /let i=1%;\
   /let j=0%;\
   /while (i < (strlen({-1}) - 1)) \
      /let char=$[ascii(substr({-1},i,1))]%;\
      /if ({1} & char == 92) \
         /let char=$[ascii(substr({-1},++i,1))]%;\
      /elseif ({1} & (substr({-1},i,2)) =/ "%b") \
         /let char=32%;\
         /test ++i%;\
      /endif%;\
      /let code=$[substr(code,0,strlen(code)-1)]$[char(mod({char} - \
         ascii(substr(${crypt_pwd},j,1)) + 190,95) + 32)]a%;\
      /let j=$[mod(++j,strlen(${crypt_pwd}))]%;\
      /test ++i%;\
   /done%;\
   /echo -- $[substr(code,0,strlen(code)-1)]

/def makeprintable = \
   /if ({-1} == 32) \
      /echo -- \%b%;\
   /elseif ({1} == 0) \
      /echo -- $[char({-1})]%;\
   /elseif ({-1}==92 | {-1}==91 | {-1}==93 | {-1}==123 | {-1}==125 | {-1}==37) \
      /echo -- \\$[char({-1})]%;\
   /else \
      /echo -- $[char({-1})]%;\
   /endif

/def e = \
   /echo -- say \\$(/encrypt %*3.14)%;\
   say \\$(/encrypt %*3.14)

/def p = \
   +pub \\$(/encrypt %*3.14)

/def -p5000 -mregexp -t' (say|says|says,|say,) "(.*)"$$' \
      listen_mush = \
   /if (substr({P2},0,1) =~ "\\") \
   	/let dcrypt=$(/decrypt 1 x%P2x)%;\
   /else \
        /let dcrypt=$(/decrypt 0 x%P2x)%;\
   /endif%;\
   /if (dcrypt =/ "*3.14") \
      /if (dcrypt =/ "\:*") \
         /echo -w${world_name} -ag -- %*%;\
         /substitute -aCred -- %% * %PL $[substr(dcrypt,strstr(dcrypt,":")+1,\
            strlen(dcrypt)-5)]%;\
      /else \
         /echo -w${world_name} -ag -- %*%;\
         /substitute -aCred -- %% %PL %P1 \
            "$[substr(dcrypt,0,strlen(dcrypt)-4)]"%;\
      /endif%;\
   /endif

;/passwd welcometoencryptionpartyongarth
/passwd Fredrik
; /passwd test
"#;

    #[test]
    fn test_load_crypt_tf() {
        let mut engine = TfEngine::new();

        // Load crypt.tf from embedded content
        let result = load_from_str(&mut engine, CRYPT_TF);

        match &result {
            TfCommandResult::Success(_) => {
                // Good - loaded successfully
            }
            TfCommandResult::Error(e) => {
                // Some errors might be OK (e.g., from executing /passwd)
                // but check it's not a fundamental failure
                panic!("Failed to load crypt.tf: {}", e);
            }
            _ => {}
        }

        // Verify macros were defined
        let macro_names: Vec<&str> = engine.macros.iter().map(|m| m.name.as_str()).collect();

        // Check that key macros exist
        assert!(macro_names.contains(&"random"), "random macro not defined");
        assert!(macro_names.contains(&"passwd"), "passwd macro not defined");
        assert!(macro_names.contains(&"encrypt"), "encrypt macro not defined");
        assert!(macro_names.contains(&"decrypt"), "decrypt macro not defined");
        assert!(macro_names.contains(&"makeprintable"), "makeprintable macro not defined");
        assert!(macro_names.contains(&"e"), "e macro not defined");
        assert!(macro_names.contains(&"p"), "p macro not defined");
        assert!(macro_names.contains(&"listen_mush"), "listen_mush macro not defined");

        // Verify that %R was preserved in the random macro body
        let random_macro = engine.macros.iter().find(|m| m.name == "random").unwrap();
        assert!(random_macro.body.contains("%R"),
            "random macro body should contain %R, got: {}", random_macro.body);

        // Verify the "e" macro body contains say command with command substitution
        let e_macro = engine.macros.iter().find(|m| m.name == "e").unwrap();
        assert!(e_macro.body.contains("say"),
            "e macro body should contain 'say', got: {}", e_macro.body);
        assert!(e_macro.body.contains("\\$("),
            "e macro body should have \\$( for command substitution, got: {}", e_macro.body);

        // Verify listen_mush has a trigger pattern
        let listen_macro = engine.macros.iter().find(|m| m.name == "listen_mush").unwrap();
        assert!(listen_macro.trigger.is_some(), "listen_mush should have a trigger");
        assert_eq!(listen_macro.priority, 5000, "listen_mush should have priority 5000");

        // Verify crypt_pwd was set by /passwd Fredrik (line 99 of crypt.tf)
        // The passwd macro uses /while, /if, /let, /def with / prefix - these must work in macro bodies
        let crypt_pwd_macro = engine.macros.iter().find(|m| m.name == "crypt_pwd");
        assert!(crypt_pwd_macro.is_some(), "crypt_pwd macro should be defined after /passwd Fredrik");
        assert_eq!(crypt_pwd_macro.unwrap().body, "Fredrik",
            "crypt_pwd should be 'Fredrik', got: '{}'", crypt_pwd_macro.unwrap().body);

    }

    #[test]
    fn test_capture_groups_in_expressions() {
        // Test that {P1} works in expression context within trigger macros
        let mut engine = TfEngine::new();

        // Define a simple trigger that uses {P1} in expression context
        let result = engine.execute(r#"/def -mregexp -t"^Hello (.+)$" test_capture = /let first=$[substr({P1},0,1)]%;/echo %{first}"#);
        assert!(matches!(result, TfCommandResult::Success(_)),
            "Failed to define trigger: {:?}", result);

        // Verify trigger was stored
        let mac = engine.macros.iter().find(|m| m.name == "test_capture");
        assert!(mac.is_some(), "test_capture macro not found");
        let mac = mac.unwrap();
        assert!(mac.trigger.is_some(), "trigger should be set");
        let trigger = mac.trigger.as_ref().unwrap();
        assert_eq!(trigger.pattern, "^Hello (.+)$",
            "trigger pattern wrong: {}", trigger.pattern);

        // Fire the trigger
        let _ = crate::tf::macros::process_triggers(&mut engine, "Hello World", None, None);
        let effects = engine.take_effects();

        // The trigger should have fired and set P1 = "World"
        // Then {P1} in the expression should resolve, substr gets "W"
        let has_output = effects.iter().any(|e| {
            matches!(e, crate::tf::effects::TfEffect::Output { text, .. } if text.contains("W"))
        });
        assert!(has_output, "Expected output containing 'W' from substr({{P1}},0,1), got: {:?}", effects);
    }

    #[test]
    fn test_encrypt_decrypt_roundtrip() {
        // Test encrypt→decrypt round trip with crypt.tf
        let mut engine = TfEngine::new();

        // Load crypt.tf from embedded content
        let _ = load_from_str(&mut engine, CRYPT_TF);

        // Verify crypt_pwd is set
        let pwd = engine.macros.iter().find(|m| m.name == "crypt_pwd");
        assert!(pwd.is_some(), "crypt_pwd should be set");
        assert_eq!(pwd.unwrap().body, "Fredrik");

        // Encrypt a test string
        let result = engine.execute("/encrypt Hello World3.14");
        let encrypted = match &result {
            TfCommandResult::Success(Some(msg)) => msg.trim().to_string(),
            other => panic!("Expected output from /encrypt, got: {:?}", other),
        };
        assert!(!encrypted.is_empty(), "Encrypted output should not be empty");

        // The encrypted text may contain backslash-escaped characters
        // Decrypt in mode 0 (no backslash handling - for worlds that evaluate escapes)
        // First, strip backslashes to simulate world evaluation
        let unescaped: String = {
            let chars: Vec<char> = encrypted.chars().collect();
            let mut result = String::new();
            let mut i = 0;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    // Skip backslash, keep next char
                    result.push(chars[i + 1]);
                    i += 2;
                } else {
                    result.push(chars[i]);
                    i += 1;
                }
            }
            result
        };

        // Also handle %b → space
        let unescaped = unescaped.replace("%b", " ");

        // Decrypt in mode 0 (no backslash escapes in text)
        let decrypt_cmd = format!("/decrypt 0 x{}x", unescaped);
        let result = engine.execute(&decrypt_cmd);
        let decrypted = match &result {
            TfCommandResult::Success(Some(msg)) => msg.trim().to_string(),
            other => panic!("Expected output from mode-0 /decrypt, got: {:?}", other),
        };
        assert_eq!(decrypted, "Hello World3.14",
            "Mode 0 decrypt should recover original text, got: '{}'", decrypted);

        // Decrypt in mode 1 (backslash escapes preserved - verbatim case)
        let decrypt_cmd = format!("/decrypt 1 x{}x", encrypted);
        let result = engine.execute(&decrypt_cmd);
        let decrypted = match &result {
            TfCommandResult::Success(Some(msg)) => msg.trim().to_string(),
            other => panic!("Expected output from mode-1 /decrypt, got: {:?}", other),
        };
        assert_eq!(decrypted, "Hello World3.14",
            "Mode 1 decrypt should recover original text, got: '{}'", decrypted);
    }

    // ---- resolve_file_path / %TFPATH / %TFLIBDIR search (finding C.2) ----

    /// A fresh, unique scratch directory under the system temp dir, so
    /// parallel `#[test]` threads never collide. Caller removes it.
    fn unique_scratch_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "clay_tf_resolve_{}_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            n
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn test_resolve_file_path_finds_via_tflibdir() {
        let cwd_dir = unique_scratch_dir("cwd_empty");
        let lib_dir = unique_scratch_dir("tflibdir");
        std::fs::write(lib_dir.join("dummy_lib.tf"), "/echo hi\n").unwrap();

        let mut engine = TfEngine::new();
        engine.current_dir = Some(cwd_dir.display().to_string());
        engine.set_global("TFLIBDIR", super::super::TfValue::String(lib_dir.display().to_string()));
        engine.set_global("TFPATH", super::super::TfValue::String(String::new()));

        let resolved = resolve_file_path(&engine, "dummy_lib.tf");
        assert_eq!(
            resolved,
            Some(lib_dir.join("dummy_lib.tf").display().to_string()),
            "bare filename should resolve via %TFLIBDIR when not found relative to cwd"
        );

        let _ = std::fs::remove_dir_all(&cwd_dir);
        let _ = std::fs::remove_dir_all(&lib_dir);
    }

    #[test]
    fn test_resolve_file_path_finds_via_tfpath_entry() {
        let cwd_dir = unique_scratch_dir("cwd_empty2");
        let unrelated_dir = unique_scratch_dir("tfpath_miss");
        let path_dir = unique_scratch_dir("tfpath_hit");
        std::fs::write(path_dir.join("dummy_path.tf"), "/echo hi\n").unwrap();

        let mut engine = TfEngine::new();
        engine.current_dir = Some(cwd_dir.display().to_string());
        // TFPATH is space-separated (TF semantics); the first entry doesn't
        // have the file, the second does.
        engine.set_global(
            "TFPATH",
            super::super::TfValue::String(format!("{} {}", unrelated_dir.display(), path_dir.display())),
        );

        let resolved = resolve_file_path(&engine, "dummy_path.tf");
        assert_eq!(
            resolved,
            Some(path_dir.join("dummy_path.tf").display().to_string()),
            "bare filename should resolve via a %TFPATH directory when not found relative to cwd"
        );

        let _ = std::fs::remove_dir_all(&cwd_dir);
        let _ = std::fs::remove_dir_all(&unrelated_dir);
        let _ = std::fs::remove_dir_all(&path_dir);
    }

    /// A %TFPATH directory name may hold a space written `\ `; and once %TFPATH is set,
    /// %TFLIBDIR is not searched at all (`/help TFPATH`, checked in real tf).
    #[test]
    fn test_resolve_file_path_tfpath_escapes_and_replaces_tflibdir() {
        assert_eq!(split_tf_path_list(r"/a /b\ c  /d"), vec!["/a", "/b c", "/d"]);

        let cwd_dir = unique_scratch_dir("cwd_empty4");
        let base = unique_scratch_dir("tfpath_space");
        let spaced = base.join("lib 2");
        let lib_dir = base.join("libdir");
        std::fs::create_dir_all(&spaced).unwrap();
        std::fs::create_dir_all(&lib_dir).unwrap();
        std::fs::write(spaced.join("b.tf"), "/echo b\n").unwrap();
        std::fs::write(lib_dir.join("c.tf"), "/echo c\n").unwrap();

        let mut engine = TfEngine::new();
        engine.current_dir = Some(cwd_dir.display().to_string());
        engine.set_global("TFLIBDIR", super::super::TfValue::String(lib_dir.display().to_string()));
        engine.set_global("TFPATH", super::super::TfValue::String(spaced.display().to_string().replace(' ', "\\ ")));
        assert_eq!(resolve_file_path(&engine, "b.tf"), Some(spaced.join("b.tf").display().to_string()));
        assert_eq!(resolve_file_path(&engine, "c.tf"), None, "TFLIBDIR must be ignored while TFPATH is set");
        engine.set_global("TFPATH", super::super::TfValue::String(" ".to_string()));
        assert_eq!(resolve_file_path(&engine, "c.tf"), Some(lib_dir.join("c.tf").display().to_string()));

        let _ = std::fs::remove_dir_all(&cwd_dir);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `~` takes %HOME, `~user` that user's home directory, an unknown user is left alone.
    #[test]
    fn test_expand_tilde_home_and_user() {
        let mut engine = TfEngine::new();
        engine.set_global("HOME", super::super::TfValue::String("/home/someone".to_string()));
        assert_eq!(engine.expand_tilde("~"), "/home/someone");
        assert_eq!(engine.expand_tilde("~/x.tf"), "/home/someone/x.tf");
        assert_eq!(engine.expand_tilde("a~b"), "a~b");
        assert_eq!(engine.expand_tilde("~no_such_user_zz9/x.tf"), "~no_such_user_zz9/x.tf");
        #[cfg(unix)]
        {
            assert_eq!(engine.expand_tilde("~root"), "/root");
            assert_eq!(engine.expand_tilde("~root/x.tf"), "/root/x.tf");
        }
    }

    /// `/load -q` quiets the loads nested in it too, as in TF.
    #[test]
    fn test_quiet_load_quiets_nested_loads() {
        let dir = unique_scratch_dir("quiet_nested");
        let inner = dir.join("inner.tf");
        let outer = dir.join("outer.tf");
        std::fs::write(&inner, "/echo inner\n").unwrap();
        std::fs::write(&outer, format!("/echo outer\n/load {}\n", inner.display())).unwrap();
        let mut engine = TfEngine::new();
        let quiet = engine.run(&format!("/load -q {}", outer.display()));
        let loud = engine.run(&format!("/load {}", outer.display()));
        let _ = std::fs::remove_dir_all(&dir);
        let text = |effects: &[super::super::effects::TfEffect]| -> Vec<String> {
            effects.iter().filter_map(|e| match e {
                super::super::effects::TfEffect::Output { text, .. } => Some(text.clone()),
                _ => None,
            }).flat_map(|t| t.split('\n').map(str::to_string).collect::<Vec<_>>()).collect()
        };
        assert_eq!(text(&quiet), vec!["outer", "inner"]);
        assert_eq!(text(&loud), vec![
            format!("% Loading commands from {}.", outer.display()), "outer".to_string(),
            format!("% Loading commands from {}.", inner.display()), "inner".to_string(),
        ]);
        assert_eq!(engine.quiet_loads, 0);
    }

    #[test]
    fn test_resolve_file_path_prefers_cwd_over_tflibdir() {
        let cwd_dir = unique_scratch_dir("cwd_hit");
        let lib_dir = unique_scratch_dir("tflibdir_also_has_it");
        // Same filename in both places - the cwd copy must win.
        std::fs::write(cwd_dir.join("shared_name.tf"), "/echo from-cwd\n").unwrap();
        std::fs::write(lib_dir.join("shared_name.tf"), "/echo from-tflibdir\n").unwrap();

        let mut engine = TfEngine::new();
        engine.current_dir = Some(cwd_dir.display().to_string());
        engine.set_global("TFLIBDIR", super::super::TfValue::String(lib_dir.display().to_string()));

        let resolved = resolve_file_path(&engine, "shared_name.tf");
        assert_eq!(
            resolved,
            Some(cwd_dir.join("shared_name.tf").display().to_string()),
            "a file present relative to the current directory must win over %TFLIBDIR"
        );

        let _ = std::fs::remove_dir_all(&cwd_dir);
        let _ = std::fs::remove_dir_all(&lib_dir);
    }

    #[test]
    fn test_resolve_file_path_with_directory_component_ignores_tfpath() {
        // A filename that already has a directory component ("sub/x.tf")
        // must never be joined onto a %TFPATH/%TFLIBDIR entry - only a bare
        // filename gets that search, matching real TF.
        let cwd_dir = unique_scratch_dir("cwd_empty3");
        let lib_dir = unique_scratch_dir("tflibdir_with_sub");
        std::fs::create_dir_all(lib_dir.join("sub")).unwrap();
        std::fs::write(lib_dir.join("sub").join("x.tf"), "/echo hi\n").unwrap();

        let mut engine = TfEngine::new();
        engine.current_dir = Some(cwd_dir.display().to_string());
        engine.set_global("TFLIBDIR", super::super::TfValue::String(lib_dir.display().to_string()));
        engine.set_global("TFPATH", super::super::TfValue::String(String::new()));

        let resolved = resolve_file_path(&engine, "sub/x.tf");
        assert_eq!(resolved, None, "a filename with a directory component must not search %TFLIBDIR");

        let _ = std::fs::remove_dir_all(&cwd_dir);
        let _ = std::fs::remove_dir_all(&lib_dir);
    }

    /// Plan Job 14c: `/KILL <pid>...` processes each pid independently - a
    /// bad pid in the middle doesn't stop the rest from being killed
    /// (verified directly against real tf: `/kill 1 nosuch 2` still kills
    /// both 1 and 2), and is silent on success.
    #[test]
    fn test_kill_multiple_pids_processed_independently() {
        let mut engine = TfEngine::new();
        for id in [1u32, 2u32] {
            engine.processes.push(TfProcess {
                id,
                command: "/echo hi".to_string(),
                interval: Duration::from_secs(10),
                count: Some(1),
                remaining: Some(1),
                next_run: Instant::now(),
                world: None,
                synchronous: false,
                on_prompt: false,
                priority: 0,
                kind: ProcessKind::Repeat,
                interval_given: true,
                lines: Default::default(),
                disposition: Default::default(),
                name: None,
                quiet: false,
                source_open: false,
            });
        }

        match cmd_kill(&mut engine, "1 nosuch 2") {
            TfCommandResult::Success(Some(msg)) => {
                assert!(msg.contains("invalid or missing numeric argument"), "got {msg:?}");
            }
            other => panic!("expected a single diagnostic for the bad token, got {:?}", other),
        }
        assert!(engine.processes.is_empty(), "both 1 and 2 should have been killed");

        // Silent on success.
        engine.processes.push(TfProcess {
            id: 3,
            command: "/echo hi".to_string(),
            interval: Duration::from_secs(10),
            count: Some(1),
            remaining: Some(1),
            next_run: Instant::now(),
            world: None,
            synchronous: false,
            on_prompt: false,
            priority: 0,
            kind: ProcessKind::Repeat,
            interval_given: true,
            lines: Default::default(),
            disposition: Default::default(),
            name: None,
            quiet: false,
            source_open: false,
        });
        assert!(matches!(cmd_kill(&mut engine, "3"), TfCommandResult::Success(None)));
    }

    /// Plan Job 14c: `/ps -r`/`-q` filter by `ProcessKind`; `-s` lists PIDs
    /// only; `-w<world>` filters by world and validates the name.
    #[test]
    fn test_ps_filters() {
        let mut engine = TfEngine::new();
        engine.world_info_cache.push(WorldInfoCache {
            name: "myworld".to_string(),
            ..Default::default()
        });
        engine.processes.push(TfProcess {
            id: 1,
            command: "/echo repeat".to_string(),
            interval: Duration::from_secs(10),
            count: None,
            remaining: None,
            next_run: Instant::now(),
            world: Some("myworld".to_string()),
            synchronous: false,
            on_prompt: false,
            priority: 0,
            kind: ProcessKind::Repeat,
            interval_given: true,
            lines: Default::default(),
            disposition: Default::default(),
            name: None,
            quiet: false,
            source_open: false,
        });
        engine.processes.push(TfProcess {
            id: 2,
            command: "line".to_string(),
            interval: Duration::from_secs(1),
            count: Some(1),
            remaining: Some(1),
            next_run: Instant::now(),
            world: None,
            synchronous: false,
            on_prompt: false,
            priority: 0,
            kind: ProcessKind::Quote,
            interval_given: true,
            lines: Default::default(),
            disposition: Default::default(),
            name: None,
            quiet: false,
            source_open: false,
        });

        match cmd_ps(&mut engine, "-s") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "1\n2"),
            other => panic!("expected both pids, got {:?}", other),
        }
        match cmd_ps(&mut engine, "-r -s") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "1"),
            other => panic!("expected only the repeat's pid, got {:?}", other),
        }
        match cmd_ps(&mut engine, "-q -s") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "2"),
            other => panic!("expected only the quote's pid, got {:?}", other),
        }
        match cmd_ps(&mut engine, "-wmyworld -s") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "1"),
            other => panic!("expected only the world-scoped process, got {:?}", other),
        }
        match cmd_ps(&mut engine, "-wnosuchworld") {
            TfCommandResult::Error(e) => assert!(e.contains("No world nosuchworld")),
            other => panic!("expected a No world diagnostic, got {:?}", other),
        }
        match cmd_ps(&mut engine, "1") {
            TfCommandResult::Success(Some(s)) => {
                assert!(s.lines().any(|line| line.trim_start().starts_with('1')),
                    "table should contain pid 1's row: {s:?}");
                assert!(!s.contains("line"), "should not contain the other process: {s:?}");
            }
            other => panic!("expected a one-row table, got {:?}", other),
        }
    }

    /// The COUNT cell of a /ps table row (`{:>5}` after PID, NEXT, T, D, WORLD and PTIME).
    fn ps_count_cell(row: &str) -> &str {
        row[37..42].trim()
    }

    /// `/ps -<time> <pid>` (Clay's own, user request 2026-12-21): the time between a
    /// process's runs, read as /quote reads its time (`-10` seconds, `-0:30` hours:minutes,
    /// `-0:00:45` hours:minutes:seconds), by pid or name. The next run is the new time after
    /// the last one, or now if that has passed; an on-prompt quote goes on the timer; PTIME
    /// shows it; it goes with `-c` in either order; errors change nothing.
    #[test]
    fn test_ps_time_changes_the_time_between_runs() {
        let mut engine = TfEngine::new();
        let start = Instant::now();
        let make = |id: u32, kind: ProcessKind, interval: u64, next_in: u64, on_prompt: bool| TfProcess {
            id,
            command: format!("cmd{id}"),
            interval: Duration::from_secs(interval),
            count: None,
            remaining: if kind == ProcessKind::Repeat { Some(9) } else { None },
            next_run: start + Duration::from_secs(next_in),
            world: None,
            synchronous: false,
            on_prompt,
            priority: 0,
            kind,
            interval_given: false,
            lines: ["a".to_string(), "b".to_string()].into_iter().collect(),
            disposition: Default::default(),
            name: if id == 2 { Some("ticker".to_string()) } else { None },
            quiet: false,
            source_open: false,
        };
        engine.processes.push(make(1, ProcessKind::Quote, 30, 20, false)); // its last line 10 s ago
        engine.processes.push(make(2, ProcessKind::Repeat, 30, 25, false)); // its last run 5 s ago
        engine.processes.push(make(3, ProcessKind::Quote, 0, 0, true)); // on prompts
        fn get(engine: &TfEngine, id: u32) -> &TfProcess {
            engine.processes.iter().find(|p| p.id == id).expect("process")
        }
        let next_in = |p: &TfProcess| p.next_run.saturating_duration_since(start).as_secs_f64();

        // 10 s after a line sent 10 s ago: now (not a burst of the runs it "missed").
        assert!(matches!(cmd_ps(&mut engine, "-10 1"), TfCommandResult::Success(None)));
        let p = get(&engine, 1);
        assert_eq!((p.interval, p.interval_given), (Duration::from_secs(10), true));
        assert!(p.next_run >= start && next_in(&p) < 1.0, "now: {}", next_in(&p));
        // hours:minutes, by name: 30 minutes after a run 5 s ago.
        assert!(matches!(cmd_ps(&mut engine, "-0:30 ticker"), TfCommandResult::Success(None)));
        let p = get(&engine, 2);
        assert_eq!(p.interval, Duration::from_secs(1800));
        assert!((next_in(&p) - 1795.0).abs() < 1.0, "{}", next_in(&p));
        // hours:minutes:seconds and decimals.
        assert!(matches!(cmd_ps(&mut engine, "-0:00:45 2"), TfCommandResult::Success(None)));
        assert_eq!(get(&engine, 2).interval, Duration::from_secs(45));
        assert!(matches!(cmd_ps(&mut engine, "-2.5 2"), TfCommandResult::Success(None)));
        assert_eq!(get(&engine, 2).interval, Duration::from_millis(2500));
        // An on-prompt quote runs on the timer from now on.
        assert!(matches!(cmd_ps(&mut engine, "-5 3"), TfCommandResult::Success(None)));
        let p = get(&engine, 3);
        assert!(!p.on_prompt && (next_in(&p) - 5.0).abs() < 1.0, "{}", next_in(&p));
        // With -c, in either order, on a /repeat.
        assert!(matches!(cmd_ps(&mut engine, "-7 -c4 2"), TfCommandResult::Success(None)));
        assert_eq!((get(&engine, 2).interval, get(&engine, 2).remaining), (Duration::from_secs(7), Some(4)));
        assert!(matches!(cmd_ps(&mut engine, "-c3 -6 2"), TfCommandResult::Success(None)));
        assert_eq!((get(&engine, 2).interval, get(&engine, 2).remaining), (Duration::from_secs(6), Some(3)));
        // PTIME shows it.
        match cmd_ps(&mut engine, "2") {
            TfCommandResult::Success(Some(s)) => assert!(s.lines().nth(1).unwrap().contains("   6.000     3 ticker"), "{s:?}"),
            other => panic!("expected pid 2's row, got {other:?}"),
        }

        // Errors change nothing.
        for (args, says) in [
            ("-10", "Usage: /ps -<time> <pid>"), ("-10 -c2", "Usage: /ps -<time> -c<count> <pid>"),
            ("-1:2:3:4 1", "PS -1:2:3:4: Invalid time"), ("-1.2.3 1", "Invalid time"),
            ("-10 9", "PS: no process 9"), ("-10 nobody", "Invalid pid: nobody"),
            ("-60 -c2 1", "process 1 is a /quote"),
        ] {
            match cmd_ps(&mut engine, args) {
                TfCommandResult::Error(e) => assert!(e.contains(says), "{args}: {e:?}"),
                other => panic!("{args}: expected an error, got {other:?}"),
            }
        }
        assert_eq!(get(&engine, 1).interval, Duration::from_secs(10), "the refused -60 -c2 changed nothing");
        // A bad option letter is still tf's own answer.
        assert!(matches!(cmd_ps(&mut engine, "-10z 1"), TfCommandResult::Error(_)));
    }

    /// /ps's COUNT for a /quote (Clay's own, user request 2026-12-21; tf leaves it blank):
    /// the lines it has left, blank while a `!command` may still print more. A /repeat's is
    /// its runs left, as before.
    #[test]
    fn test_ps_count_shows_a_quotes_lines_left() {
        let mut engine = TfEngine::new();
        let make = |id: u32, kind: ProcessKind, lines: usize, source_open: bool| TfProcess {
            id,
            command: format!("cmd{id}"),
            interval: Duration::from_secs(10),
            count: Some(5),
            remaining: Some(5),
            next_run: Instant::now(),
            world: None,
            synchronous: false,
            on_prompt: false,
            priority: 0,
            kind,
            interval_given: true,
            lines: (0..lines).map(|i| format!("line {i}")).collect(),
            disposition: Default::default(),
            name: None,
            quiet: false,
            source_open,
        };
        engine.processes.push(make(1, ProcessKind::Quote, 9164, false));
        engine.processes.push(make(2, ProcessKind::Quote, 3, true));
        engine.processes.push(make(3, ProcessKind::Repeat, 0, false));
        let TfCommandResult::Success(Some(table)) = cmd_ps(&mut engine, "") else { panic!("a table") };
        let rows: Vec<&str> = table.lines().collect();
        assert_eq!(ps_count_cell(rows[0]), "COUNT", "{table}");
        assert_eq!(ps_count_cell(rows[1]), "9164", "a quote's lines left: {table}");
        assert_eq!(ps_count_cell(rows[2]), "", "a command still printing: not known yet: {table}");
        assert_eq!(ps_count_cell(rows[3]), "5", "a repeat's runs left: {table}");
    }

    /// `/ps -c` (Clay's own, user request 2026-12-15) sets a /repeat's runs left (`-c5`,
    /// `-c 5`), adds to them (`-c+2`) or takes from them (`-c-1`, `-c -1`); at 0 the repeat
    /// ends; a /quote has no count, a forever repeat takes a count but no + or -; a bad
    /// count, a missing pid and an unknown pid are errors that change nothing.
    #[test]
    fn test_ps_c_changes_a_repeats_count() {
        let mut engine = TfEngine::new();
        let make = |id: u32, kind: ProcessKind, remaining: Option<u32>| TfProcess {
            id,
            command: "/echo hi".to_string(),
            interval: Duration::from_secs(10),
            count: remaining,
            remaining,
            next_run: Instant::now(),
            world: None,
            synchronous: false,
            on_prompt: false,
            priority: 0,
            kind,
            interval_given: true,
            lines: Default::default(),
            disposition: Default::default(),
            name: None,
            quiet: false,
            source_open: false,
        };
        engine.processes.push(make(1, ProcessKind::Repeat, Some(5)));
        engine.processes.push(make(2, ProcessKind::Repeat, None));
        engine.processes.push(make(3, ProcessKind::Quote, Some(1)));
        let left = |engine: &TfEngine, id: u32| engine.processes.iter().find(|p| p.id == id).map(|p| p.remaining);

        for (args, want) in [
            ("-c8 1", Some(8)), ("-c+2 1", Some(10)), ("-c-3 1", Some(7)),
            ("-c 4 1", Some(4)), ("-c -1 1", Some(3)), ("-c +1 1", Some(4)),
            ("-sc2 1", Some(2)), ("-c+4294967295 1", Some(u32::MAX)), ("-c3 1", Some(3)),
        ] {
            assert!(matches!(cmd_ps(&mut engine, args), TfCommandResult::Success(None)), "{args}: not silent");
            assert_eq!(left(&engine, 1), Some(want), "{args}");
        }
        // The table shows the new count.
        match cmd_ps(&mut engine, "1") {
            TfCommandResult::Success(Some(s)) => assert!(s.lines().nth(1).unwrap().contains("    3 /echo hi"), "{s:?}"),
            other => panic!("expected pid 1's row, got {other:?}"),
        }

        // Bad input changes nothing.
        for (args, says) in [
            ("-cx 1", "Invalid count \"x\""), ("-c+ 1", "Invalid count \"+\""), ("-c1.5 1", "Invalid count"),
            ("-c2", "Usage: /ps -c<count> <pid>"), ("-c2 one", "Invalid pid: one"),
            ("-c2 9", "PS -c: no process 9"),
            ("-c2 3", "process 3 is a /quote"),
            ("-c+1 2", "process 2 repeats forever"), ("-c-1 2", "process 2 repeats forever"),
        ] {
            match cmd_ps(&mut engine, args) {
                TfCommandResult::Error(e) => assert!(e.contains(says), "{args}: {e:?}"),
                other => panic!("{args}: expected an error, got {other:?}"),
            }
        }
        assert_eq!((left(&engine, 1), left(&engine, 2), left(&engine, 3)), (Some(Some(3)), Some(None), Some(Some(1))));

        // A forever repeat takes a count; the count coming to 0 ends a repeat, by - or by 0.
        assert!(matches!(cmd_ps(&mut engine, "-c6 2"), TfCommandResult::Success(None)));
        assert_eq!(left(&engine, 2), Some(Some(6)));
        assert!(matches!(cmd_ps(&mut engine, "-c-9 1"), TfCommandResult::Success(None)));
        assert_eq!(left(&engine, 1), None, "taken below 0: ended");
        assert!(matches!(cmd_ps(&mut engine, "-c0 2"), TfCommandResult::Success(None)));
        assert_eq!(left(&engine, 2), None, "set to 0: ended");
        assert_eq!(engine.processes.len(), 1, "the quote is left");

        // A bad option still gets real tf's options line, without -c.
        match cmd_ps(&mut engine, "-z") {
            TfCommandResult::Success(Some(s)) | TfCommandResult::Error(s) => assert_eq!(s, "PS: options: -srq -w<string>"),
            other => panic!("expected tf's lines, got {other:?}"),
        }
    }

    /// `/repeat` as the App would start it: the process registered, and `started <pid>`.
    fn start_repeat(engine: &mut TfEngine, args: &str) -> TfCommandResult {
        match cmd_repeat(engine, args) {
            TfCommandResult::RepeatProcess(p) => {
                let id = p.id;
                engine.processes.push(p);
                TfCommandResult::Success(Some(format!("started {id}")))
            }
            other => other,
        }
    }

    /// The pid of a /repeat that `start_repeat` started.
    fn started(result: TfCommandResult) -> u32 {
        match result {
            TfCommandResult::Success(Some(s)) if s.starts_with("started ") => s[8..].parse().unwrap(),
            other => panic!("not started: {other:?}"),
        }
    }

    fn status(engine: &TfEngine) -> String {
        engine.get_var("?").map(|v| v.to_string_value()).unwrap_or_default()
    }

    /// `/repeat -i <name>`, `-o`, `-q` (Clay's own; user request 2026-12-16): a name a second
    /// /repeat can't take while the first runs, `-o` to replace that one, and quiet.
    #[test]
    fn test_repeat_names_replace_and_quiet() {
        let mut engine = TfEngine::new();
        let named = |engine: &TfEngine, name: &str| -> Vec<(u32, String)> {
            engine.processes.iter().filter(|p| p.name.as_deref() == Some(name))
                .map(|p| (p.id, p.command.clone())).collect()
        };
        let first = started(start_repeat(&mut engine, "-i foo -30 i /echo hi"));
        assert_eq!(status(&engine), first.to_string());
        match start_repeat(&mut engine, "-i foo -30 i /echo again") {
            TfCommandResult::Error(e) => assert_eq!(e, format!("/repeat: process foo is already running (pid {first}); -o replaces it")),
            other => panic!("expected the refusal, got {other:?}"),
        }
        assert_eq!(status(&engine), "0", "a refused /repeat returns 0");
        assert_eq!(named(&engine, "foo"), vec![(first, "/echo hi".to_string())], "the first keeps running");

        // -o replaces it, with a new pid; bundled, and with the name attached.
        let second = started(start_repeat(&mut engine, "-o -i foo -10 2 /echo bye"));
        assert!(second > first);
        assert_eq!(named(&engine, "foo"), vec![(second, "/echo bye".to_string())]);
        let third = started(start_repeat(&mut engine, "-oifoo -10 2 /echo three"));
        let fourth = started(start_repeat(&mut engine, "-oi foo -n -10 2 /echo four"));
        assert!(fourth > third);
        assert_eq!(named(&engine, "foo"), vec![(fourth, "/echo four".to_string())]);
        assert_eq!(engine.processes.len(), 1);
        // A different name, or none, is another process; names are case-sensitive.
        started(start_repeat(&mut engine, "-i Foo -10 2 /echo cap"));
        started(start_repeat(&mut engine, "-10 2 /echo anon"));
        assert_eq!(engine.processes.len(), 3);

        // Refused, nothing started: a number for a name, -o alone, -i with no name.
        for (args, says) in [
            ("-i 42 -10 1 x", "/repeat: a process name can't be a number"),
            ("-o -10 1 x", "/repeat: -o needs -i <name>"),
            ("-i", "/repeat: -i needs a name"),
            ("-i -10 1 x", "/repeat: -i needs a name"),
        ] {
            match start_repeat(&mut engine, args) {
                TfCommandResult::Error(e) => assert_eq!(e, says, "{args}"),
                other => panic!("{args}: expected an error, got {other:?}"),
            }
        }
        assert_eq!(engine.processes.len(), 3);

        // -q: every refusal and error is silent, and %? is 0; a start carries `quiet`.
        let _ = engine.take_effects();
        for args in ["-q -i foo -10 1 x", "-q -10 0 x", "-q -10 x y", "-qz 1 x", "-z -q 1 x",
                     "-q -10 1", "-qi 42 -10 1 x", "-q -o -10 1 x"] {
            assert!(matches!(start_repeat(&mut engine, args), TfCommandResult::Success(None)), "{args}: not silent");
            assert_eq!(status(&engine), "0", "{args}");
        }
        assert!(engine.take_effects().is_empty(), "-q said something");
        let quiet = started(start_repeat(&mut engine, "-q -i bar -10 1 x"));
        assert!(engine.processes.iter().any(|p| p.id == quiet && p.quiet));
        assert!(!engine.processes.iter().find(|p| p.id == fourth).unwrap().quiet);
        // Without -q a bad option is still tf's two lines, tf's options line.
        match start_repeat(&mut engine, "-z 1 x") {
            TfCommandResult::Error(e) => assert_eq!(e, "REPEAT: options: -<time> -PS -w<string> -n"),
            other => panic!("expected tf's lines, got {other:?}"),
        }
    }

    /// Two `/repeat -i a` in one macro body: the first is still a `StartProcess` waiting for
    /// the App when the second runs, and it is found there.
    #[test]
    fn test_repeat_name_is_seen_before_the_app_registers_it() {
        let mut engine = TfEngine::new();
        let started = |effects: &[crate::tf::effects::TfEffect]| -> Vec<String> {
            effects.iter().filter_map(|e| match e {
                crate::tf::effects::TfEffect::StartProcess(p) => Some(p.command.clone()),
                _ => None,
            }).collect()
        };
        let effects = engine.run_body("/repeat -i a -10 1 one%;/repeat -i a -10 1 two");
        assert_eq!(started(&effects), vec!["one"], "the second was refused");
        let effects = engine.run_body("/repeat -i b -10 1 one%;/repeat -o -i b -10 1 two");
        assert_eq!(started(&effects), vec!["two"], "the second replaced the first");
    }

    /// A process's name works wherever a pid goes, and /ps shows it in a NAME column only
    /// when a listed process has one.
    #[test]
    fn test_a_name_works_where_a_pid_goes_and_ps_shows_it() {
        let mut engine = TfEngine::new();
        let plain = started(start_repeat(&mut engine, "-10 5 /echo plain"));
        let header = |engine: &mut TfEngine, args: &str| match cmd_ps(engine, args) {
            TfCommandResult::Success(Some(s)) => s,
            other => panic!("{args}: {other:?}"),
        };
        assert_eq!(header(&mut engine, "").lines().next().unwrap(), "  PID     NEXT T D WORLD       PTIME COUNT COMMAND", "no names: tf's table");

        let hp = started(start_repeat(&mut engine, "-i hpwatch -10 i /echo hp"));
        let table = header(&mut engine, "");
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines[0], "  PID     NEXT T D WORLD       PTIME COUNT NAME    COMMAND");
        assert!(lines[1].ends_with("    5         /echo plain"), "{:?}", lines[1]);
        assert!(lines[2].ends_with("    i hpwatch /echo hp"), "{:?}", lines[2]);
        // One process by name; a listing with no named process is tf's again.
        let one = header(&mut engine, "hpwatch");
        assert_eq!(one.lines().count(), 2);
        assert!(one.lines().nth(1).unwrap().starts_with(&format!("{hp:>5} ")));
        assert_eq!(header(&mut engine, &plain.to_string()).lines().next().unwrap(),
            "  PID     NEXT T D WORLD       PTIME COUNT COMMAND");
        match cmd_ps(&mut engine, "nosuch") {
            TfCommandResult::Error(e) => assert_eq!(e, "Invalid pid: nosuch"),
            other => panic!("{other:?}"),
        }

        // /ps -c and /kill take the name.
        assert!(matches!(cmd_ps(&mut engine, "-c3 hpwatch"), TfCommandResult::Success(None)));
        assert_eq!(engine.processes.iter().find(|p| p.id == hp).unwrap().remaining, Some(3));
        assert!(matches!(cmd_kill(&mut engine, "hpwatch"), TfCommandResult::Success(None)));
        assert!(engine.processes.iter().all(|p| p.id != hp));
        match cmd_kill(&mut engine, "hpwatch") {
            TfCommandResult::Success(Some(s)) => assert!(s.contains("KILL: invalid or missing numeric argument"), "{s}"),
            other => panic!("{other:?}"),
        }
        // The name is free again.
        started(start_repeat(&mut engine, "-i hpwatch -10 i /echo hp"));
    }

    /// /recordline's options and errors, in real tf's words: a bad option names itself and
    /// lists the options; -w needs a world that exists; the text loses its leading spaces;
    /// -a's attributes are applied to it; the default history is the global one.
    #[test]
    fn test_recordline_options() {
        use crate::tf::effects::{RecordTarget, TfEffect};
        let mut engine = TfEngine::new();
        engine.world_info_cache.push(WorldInfoCache { name: "here".to_string(), ..Default::default() });
        match cmd_recordline(&mut engine, "-z foo") {
            TfCommandResult::Error(e) => assert_eq!(e, "RECORDLINE: options: -lgi -w<string> -t<time> -a<string> -p"),
            other => panic!("got {:?}", other),
        }
        assert!(engine.take_effects().iter().any(|e| matches!(e, TfEffect::Error { msg, .. } if msg == "RECORDLINE -z: invalid option")));
        match cmd_recordline(&mut engine, "-wnosuch hello") {
            TfCommandResult::Error(e) => assert_eq!(e, "RECORDLINE -w: No world nosuch"),
            other => panic!("got {:?}", other),
        }
        let recorded = |engine: &mut TfEngine, args: &str| -> (String, RecordTarget, Option<String>, Option<f64>) {
            assert!(matches!(cmd_recordline(engine, args), TfCommandResult::Success(None)));
            match engine.take_effects().pop() {
                Some(TfEffect::RecordLine { text, target, world, time }) => (text, target, world, time),
                _ => panic!("expected a RecordLine for {:?}", args),
            }
        };
        assert_eq!(recorded(&mut engine, "  spaced   text"), ("spaced   text".to_string(), RecordTarget::Global, None, None));
        assert_eq!(recorded(&mut engine, "-l -t1696000000.5 timed"), ("timed".to_string(), RecordTarget::Local, None, Some(1696000000.5)));
        assert_eq!(recorded(&mut engine, "-where -- -dash"), ("-dash".to_string(), RecordTarget::World, Some("here".to_string()), None));
        assert_eq!(recorded(&mut engine, "-i look").1, RecordTarget::Input);
        assert_eq!(recorded(&mut engine, "-aB bold").0, "\x1b[1mbold\x1b[0m");
    }

    /// Plan Job 14c: `-w[<world>]` reports/sets the same shared value as
    /// -g/-l/-i (Clay has no separate per-world history size), but still
    /// validates the world name.
    #[test]
    fn test_histsize_dash_w() {
        let mut engine = TfEngine::new();
        engine.world_info_cache.push(WorldInfoCache {
            name: "myworld".to_string(),
            ..Default::default()
        });

        // Clay keeps whole histories: said in TF's words, with TF's failure value.
        match cmd_histsize(&mut engine, "-wmyworld 500") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "% myworld world history capacity is unlimited: Clay keeps all of it."),
            other => panic!("got {:?}", other),
        }
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()).as_deref(), Some("0"));
        assert_eq!(engine.get_var("histsize").map(|v| v.to_string_value()).as_deref(), Some("500"));
        match cmd_histsize(&mut engine, "-i") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "% input history capacity is unlimited: Clay keeps all of it."),
            other => panic!("got {:?}", other),
        }
        match cmd_histsize(&mut engine, "") {
            TfCommandResult::Success(Some(s)) => assert!(s.starts_with("% global history capacity")),
            other => panic!("got {:?}", other),
        }
        match cmd_histsize(&mut engine, "-wnosuchworld") {
            TfCommandResult::Error(e) => assert!(e.contains("No world nosuchworld")),
            other => panic!("expected a No world diagnostic, got {:?}", other),
        }
    }

    /// Plan Job 14c: bare `/lcd` reports the current directory; `/cd` with
    /// no argument defaults to `$HOME` instead (`/help lcd`); `/pwd` always
    /// reports the current directory with no wrapper text.
    #[test]
    fn test_lcd_cd_pwd() {
        let mut engine = TfEngine::new();
        let dir = unique_scratch_dir("lcd_cd_pwd");
        let dir_str = dir.display().to_string();

        match cmd_lcd(&mut engine, &dir_str) {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, format!("Current directory is {}", dir_str)),
            other => panic!("got {:?}", other),
        }
        match cmd_lcd(&mut engine, "") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, format!("Current directory is {}", dir_str)),
            other => panic!("got {:?}", other),
        }
        match cmd_pwd(&mut engine) {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, dir_str, "pwd has no 'Current directory is' wrapper"),
            other => panic!("got {:?}", other),
        }

        // /cd with no argument defaults to %HOME. Set the engine variable, never the
        // process environment: tests run in parallel and share one environment.
        engine.set_global("HOME", crate::tf::TfValue::String(dir.parent().unwrap().display().to_string()));
        match cmd_cd(&mut engine, "") {
            TfCommandResult::Success(Some(s)) => {
                assert_eq!(s, format!("Current directory is {}", dir.parent().unwrap().display()));
            }
            other => panic!("got {:?}", other),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan Job 14c: `/save -mglob -h0 -b{} -t{} ?*` (stdlib's own
    /// `/savedef` idiom) saves only matching, non-invisible macros in
    /// reloadable `/def` form, and a subsequent `/load` reproduces them
    /// exactly - the round trip the plan's own test list calls for.
    #[test]
    fn test_save_mglob_filters_then_load_round_trips() {
        let mut engine = TfEngine::new();
        // Plain def: matches the /savedef-style filter below.
        execute_command(&mut engine, "/def plainmac = /echo plain");
        // Has a trigger: -t{} (glob, matches only an EMPTY trigger) excludes it.
        execute_command(&mut engine, "/def -t\"foo*\" trigmac = /echo trig");
        // Invisible: excluded by default (no -i on /save's own filter).
        execute_command(&mut engine, "/def -i hiddenmac = /echo hidden");

        let dir = unique_scratch_dir("save_load_roundtrip");
        let file = dir.join("saved.tf");
        let file_str = file.display().to_string();

        match cmd_save(&mut engine, &format!("{} -mglob -h0 -b{{}} -t{{}} ?*", file_str)) {
            TfCommandResult::Success(Some(s)) => assert!(s.starts_with("Writing macros to")),
            other => panic!("got {:?}", other),
        }

        let saved = std::fs::read_to_string(&file).expect("saved file must exist");
        assert!(saved.contains("plainmac"), "saved file should contain plainmac: {saved:?}");
        assert!(!saved.contains("trigmac"), "saved file should exclude the triggered macro: {saved:?}");
        assert!(!saved.contains("hiddenmac"), "saved file should exclude the invisible macro: {saved:?}");

        // Round-trip: undef everything, then /load the saved file back.
        macros::undef_macro(&mut engine, "plainmac");
        assert!(!engine.macros.iter().any(|m| m.name == "plainmac"));

        if let TfCommandResult::Error(e) = cmd_load(&mut engine, &file_str) {
            panic!("load of saved file failed: {e}");
        }
        let reloaded = engine.macros.iter().find(|m| m.name == "plainmac")
            .expect("plainmac should be back after /load");
        assert_eq!(reloaded.body, "/echo plain");

        // -a appends rather than overwriting.
        match cmd_save(&mut engine, &format!("-a {} -mglob ?*", file_str)) {
            TfCommandResult::Success(Some(s)) => assert!(s.starts_with("Appending macros to")),
            other => panic!("got {:?}", other),
        }
        let appended = std::fs::read_to_string(&file).unwrap();
        assert!(appended.len() > saved.len(), "-a should have appended, not overwritten");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan Job 14c: `/exit [n]` aborts `n` (default/floor 1) ENCLOSING
    /// `/load`s (`/help exit`). Verified directly against real tf with this
    /// exact two-level nesting shape: `/exit 2` from the innermost file
    /// aborts both it and its caller, but not a third, outer level.
    /// Verified via variable state, not echoed text: a `/load` that ends via
    /// early exit is silent on success (pre-existing behavior, unrelated to
    /// this job's own `n`-count addition - `load_file_internal`'s own doc
    /// comment on its `exit_remaining` handling), so a level that got
    /// aborted never surfaces its own "before" text either. `/set` side
    /// effects aren't affected by that, and more directly show exactly how
    /// many levels actually ran to completion.
    #[test]
    fn test_exit_n_aborts_n_enclosing_loads() {
        let dir = unique_scratch_dir("exit_n_nested_loads");
        let inner = dir.join("inner.tf");
        let outer = dir.join("outer.tf");
        let top = dir.join("top.tf");
        // /exit 2 from inner.tf must abort both inner.tf and outer.tf, but
        // NOT top.tf - a third enclosing level (verified directly against
        // real tf with this exact 3-level shape).
        std::fs::write(&inner, "/exit 2\n/set inner_ran_after 1\n").unwrap();
        std::fs::write(&outer, format!("/load {}\n/set outer_ran_after 1\n", inner.display())).unwrap();
        std::fs::write(&top, format!("/load {}\n/set top_ran_after 1\n", outer.display())).unwrap();

        let mut engine = TfEngine::new();
        if let TfCommandResult::Error(e) = cmd_load(&mut engine, &top.display().to_string()) {
            panic!("load of top.tf failed: {e}");
        }

        assert!(engine.get_var("inner_ran_after").is_none(), "exit 2 should abort inner.tf");
        assert!(engine.get_var("outer_ran_after").is_none(), "exit 2 should abort outer.tf too");
        assert!(engine.get_var("top_ran_after").is_some(),
            "exit 2 should NOT reach a third enclosing level (top.tf)");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What loading `content` shows, the way Clay prints it: output as is, an error
    /// TF-style (`% <file>, line N: msg`) when it knows where it happened, a Clay command
    /// as `clay[<where>] <cmd>`. `F` stands for the file's path.
    fn load_rules_transcript(name: &str, content: &str) -> Vec<String> {
        use super::super::effects::TfEffect;
        let dir = unique_scratch_dir(name);
        let file = dir.join("f.tf");
        std::fs::write(&file, content).unwrap();
        let path = file.display().to_string();
        let mut engine = TfEngine::new();
        let effects = engine.run(&format!("/load {}", path));
        let _ = std::fs::remove_dir_all(&dir);
        let mut shown = Vec::new();
        for effect in effects {
            let line = match effect {
                TfEffect::Output { text, .. } => text,
                TfEffect::Error { msg, at: Some(at) } => format!("% {}: {}", at, msg),
                TfEffect::Error { msg, at: None } => format!("Error: {}", msg),
                TfEffect::Clay { cmd, at } => format!("clay[{}] {}", at.unwrap_or_default(), cmd),
                other => format!("{:?}", other),
            };
            // (A frame of plain output comes back joined into one.)
            shown.extend(line.replace(&path, "F").split('\n').map(str::to_string));
        }
        shown
    }

    /// TF's file rules, each line checked against real tf 5.0 beta 8: any line starting
    /// with ';' or '#' is a comment; an indented line starting a command is warned about
    /// (naming the previous command's last line - comments don't count, a blank line
    /// clears it) and still runs; a continuation's own indentation is not warned about.
    #[test]
    fn test_load_comments_and_the_indentation_warning_match_tf() {
        assert_eq!(load_rules_transcript("load_rules_comments",
            "/echo one\n;comment\n#comment here\n#\n# spaced\n/echo two\n"),
            vec!["% Loading commands from F.", "one", "two"]);
        assert_eq!(load_rules_transcript("load_rules_indent",
            "/echo one\n;c1\n#c2\n   /echo two\n"),
            vec!["% Loading commands from F.", "one", "% F: line 1: Warning: possibly missing trailing \\", "two"]);
        // A blank (or whitespace-only) line clears it; a comment doesn't restore it.
        assert_eq!(load_rules_transcript("load_rules_blank",
            "/echo one\n\n   /echo two\n/echo three\n \t\n;c\n   /echo four\n/echo five\n   /echo six\n"),
            vec!["% Loading commands from F.", "one", "two", "three", "four", "five",
                 "% F: line 8: Warning: possibly missing trailing \\", "six"]);
        // Continued commands: the warning names where the previous one ended, and a
        // continuation line's indentation is dropped without comment.
        assert_eq!(load_rules_transcript("load_rules_continued",
            "/echo a\\\nb\n   /echo c\n/echo five\\\n   /echo cont\n"),
            vec!["% Loading commands from F.", "ab", "% F: line 2: Warning: possibly missing trailing \\", "c",
                 "five/echo cont"]);
    }

    /// A line that is not a /command aborts the load (TF also reports the aborted line as
    /// an unfinished command); so does an indented comment, which in TF is no comment. A
    /// file ending mid-continuation says so and does not run the partial command.
    #[test]
    fn test_load_plain_text_aborts_and_unfinished_commands_are_reported_like_tf() {
        assert_eq!(load_rules_transcript("load_rules_abort",
            "/echo one\nplain text\n/echo after\n"),
            vec!["% Loading commands from F.", "one",
                 "% F, line 2: Invalid command. Aborting.",
                 "% F: line 2: last command is incomplete because of trailing \\"]);
        assert_eq!(load_rules_transcript("load_rules_indented_comment",
            "/echo one\n   ;indented comment\n/echo after\n"),
            vec!["% Loading commands from F.", "one",
                 "% F: line 1: Warning: possibly missing trailing \\",
                 "% F, line 2: Invalid command. Aborting.",
                 "% F: line 2: last command is incomplete because of trailing \\"]);
        assert_eq!(load_rules_transcript("load_rules_eof_continuation",
            "/echo one\n/echo two\\\n"),
            vec!["% Loading commands from F.", "one",
                 "% F: line 2: last command is incomplete because of trailing \\"]);
    }

    /// An error says where it happened - `lines A-B` for a continued command - and the
    /// load goes on; a nested load's error keeps its own file's place; a Clay command
    /// carries its place too, so one Clay doesn't know can be reported with it.
    #[test]
    fn test_load_errors_and_clay_commands_carry_their_place_in_the_file() {
        assert_eq!(load_rules_transcript("load_rules_errors",
            "/echo one\n/set more=foo\n/set more=\\\nfoo\n/zzz_clay x\n/echo two\n"),
            vec!["% Loading commands from F.", "one",
                 "% F, line 2: Invalid more value \"foo\".  Valid values are: off (0), on (1)",
                 "% F, lines 3-4: Invalid more value \"foo\".  Valid values are: off (0), on (1)",
                 "clay[F, line 5] /zzz_clay x",
                 "two"]);

        let dir = unique_scratch_dir("load_rules_nested");
        let inner = dir.join("inner.tf");
        std::fs::write(&inner, "/echo in\n/set more=bad\n").unwrap();
        let shown = load_rules_transcript("load_rules_nested_outer",
            &format!("/echo out\n/load -q {}\n/echo back\n", inner.display()));
        let inner_path = inner.display().to_string();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(shown, vec![
            "% Loading commands from F.".to_string(), "out".to_string(), "in".to_string(),
            format!("% {}, line 2: Invalid more value \"bad\".  Valid values are: off (0), on (1)", inner_path),
            "back".to_string(),
        ]);
    }

    /// A bare `/exit` (n=1, the default) only aborts the file it's actually
    /// in - the caller's own remaining lines still run.
    #[test]
    fn test_bare_exit_aborts_only_the_current_file() {
        let dir = unique_scratch_dir("exit_default_one_level");
        let inner = dir.join("inner.tf");
        let outer = dir.join("outer.tf");
        std::fs::write(&inner, "/exit\n/set inner_ran_after 1\n").unwrap();
        std::fs::write(&outer, format!("/load {}\n/set outer_ran_after 1\n", inner.display())).unwrap();

        let mut engine = TfEngine::new();
        if let TfCommandResult::Error(e) = cmd_load(&mut engine, &outer.display().to_string()) {
            panic!("load of outer.tf failed: {e}");
        }

        assert!(engine.get_var("inner_ran_after").is_none(), "bare /exit should abort the inner file");
        assert!(engine.get_var("outer_ran_after").is_some(), "bare /exit should NOT abort the outer file");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan Job 14c / finding 32: `/unworld <name>...` bounces to Clay's
    /// native `Command::RemoveWorld` (this engine-only function has no
    /// `&mut App` to actually delete a world with) - the previous
    /// implementation bounced to a `/close` command that never existed, so
    /// /unworld silently did nothing at all before this job.
    #[test]
    fn test_cmd_unworld_bounces_to_native_removeworld_command() {
        match cmd_unworld("foo bar") {
            TfCommandResult::ClayCommand(cmd) => assert_eq!(cmd, "/unworld foo bar"),
            other => panic!("got {:?}", other),
        }
        assert!(matches!(cmd_unworld(""), TfCommandResult::Error(_)));
    }

    // ========================================================================
    // Job 15: missing builtins + stdlib one-liners
    // ========================================================================

    #[test]
    fn test_cmd_ismacro_sets_last_matching_sequence_number_or_zero() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("foo = /echo hi").unwrap());
        let foo_seq = engine.add_macro(macros::parse_def("bar = /echo bye").unwrap());

        assert!(matches!(cmd_ismacro(&mut engine, "bar"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(foo_seq as i64));

        assert!(matches!(cmd_ismacro(&mut engine, "no_such_macro"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));
    }

    /// Finding 28's own reproduction: `-msimple -ib'<pattern>'` filters by bind text.
    #[test]
    fn test_cmd_ismacro_bind_filter_matches_kbbind_idiom() {
        let mut engine = TfEngine::new();
        // This engine's very first macro legitimately gets sequence number 0, same as
        // "no match" - so a second, later macro is used here to keep the assertion
        // unambiguous (a real /ismacro caller can't tell "matched seq 0" from "no
        // match" either, but that's a real tf property, not a test artifact).
        engine.add_macro(macros::parse_def("placeholder = /echo unrelated").unwrap());
        let bound_seq = engine.add_macro(macros::parse_def("-ib'^R' = /dokey refresh").unwrap());

        cmd_ismacro(&mut engine, "-msimple -ib'^R'");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(bound_seq as i64), "a macro bound to ^R should match");

        cmd_ismacro(&mut engine, "-msimple -ib'^Q'");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0), "nothing is bound to ^Q");
    }

    #[test]
    fn test_cmd_isvar_any_scope_no_output() {
        let mut engine = TfEngine::new();
        engine.set_global("HOME", crate::tf::TfValue::String("/home/x".to_string()));
        assert!(matches!(cmd_isvar(&mut engine, "HOME"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));

        assert!(matches!(cmd_isvar(&mut engine, "no_such_var_xyz"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));

        engine.push_scope();
        engine.set_local("localonly", crate::tf::TfValue::Integer(1));
        cmd_isvar(&mut engine, "localonly");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1), "isvar must see local scope too");
    }

    #[test]
    fn test_cmd_features_list_and_single_name() {
        let mut engine = TfEngine::new();
        match cmd_features(&mut engine, "") {
            TfCommandResult::Success(Some(s)) => {
                assert!(s.contains("+ssl"));
                assert!(s.contains("-core"));
            }
            other => panic!("expected the full list: {other:?}"),
        }

        assert!(matches!(cmd_features(&mut engine, "ssl"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));

        cmd_features(&mut engine, "CORE");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0), "case-insensitive, and core is off");

        cmd_features(&mut engine, "no_such_feature");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));
    }

    #[test]
    fn test_cmd_true_false_null_are_silent_and_set_status() {
        let mut engine = TfEngine::new();
        assert!(matches!(cmd_true(&mut engine, ""), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));
        assert!(matches!(cmd_false(&mut engine, ""), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));
        assert!(matches!(cmd_null(&mut engine, ""), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(1));
    }

    #[test]
    fn test_cmd_first_rest_last_nth() {
        assert!(matches!(cmd_first("a b c"), TfCommandResult::Result(ref s) if s == "a"));
        assert!(matches!(cmd_rest("a b c"), TfCommandResult::Result(ref s) if s == "b c"));
        assert!(matches!(cmd_last("a b c"), TfCommandResult::Result(ref s) if s == "c"));
        assert!(matches!(cmd_nth("2 a b c"), TfCommandResult::Result(ref s) if s == "b"));
        // Edge cases matching real tf: a single word has empty /rest; nth with a
        // non-positive or out-of-range n gives "".
        assert!(matches!(cmd_rest("only"), TfCommandResult::Result(ref s) if s.is_empty()));
        assert!(matches!(cmd_nth("0 a b c"), TfCommandResult::Result(ref s) if s.is_empty()));
        assert!(matches!(cmd_nth("99 a b c"), TfCommandResult::Result(ref s) if s.is_empty()));
    }

    #[test]
    fn test_cmd_ver_returns_bare_version_constant() {
        assert!(matches!(cmd_ver(), TfCommandResult::Result(ref s) if s == crate::VERSION));
    }

    #[test]
    fn test_cmd_nogag_no_arg_disables_and_sets_gag_zero() {
        let mut engine = TfEngine::new();
        match cmd_nogag(&mut engine, "") {
            TfCommandResult::Success(Some(ref s)) => assert_eq!(s, "% Gags disabled."),
            other => panic!("got {:?}", other),
        }
        assert_eq!(engine.get_var("gag").map(|v| v.to_string_value()).as_deref(), Some("off"));
    }

    /// TF's /hilite and /gag, each checked against real tf: with no pattern they turn
    /// their flag on and say so; with one they define a nameless trigger (silently, %?
    /// its number) at %hpri/%gpri with %matching's style; /nogag and /nohilite with a
    /// pattern remove only their own kind of trigger on it.
    #[test]
    fn test_hilite_and_gag_match_tf() {
        let mut engine = TfEngine::new();
        engine.execute("/set matching=regexp");
        engine.execute("/set hpri=3");
        match cmd_hilite(&mut engine, "") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "% Hilites enabled."),
            other => panic!("{other:?}"),
        }
        match cmd_gag(&mut engine, "") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "% Gags enabled."),
            other => panic!("{other:?}"),
        }
        assert!(matches!(cmd_hilite(&mut engine, "^foo"), TfCommandResult::Success(None)));
        assert!(matches!(cmd_gag(&mut engine, "^foo"), TfCommandResult::Success(None)));
        let hilite = engine.macros.iter().find(|m| m.attributes.bold).expect("the hilite (h = %hiliteattr B)");
        assert!(hilite.name.is_empty());
        assert_eq!(hilite.priority, 3);
        assert_eq!(hilite.trigger.as_ref().unwrap().match_mode, crate::tf::TfMatchMode::Regexp);
        let gag_number = engine.macros.iter().find(|m| m.attributes.gag).unwrap().sequence_number;
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()), Some(gag_number.to_string()));

        assert!(matches!(cmd_nogag(&mut engine, "^foo"), TfCommandResult::Success(None)));
        assert!(!engine.macros.iter().any(|m| m.attributes.gag), "the gag went");
        assert!(engine.macros.iter().any(|m| m.attributes.bold), "the hilite on the same text stays");
        assert!(matches!(cmd_nohilite(&mut engine, "^foo"), TfCommandResult::Success(None)));
        assert!(engine.macros.iter().all(|m| m.trigger.is_none()));
        match cmd_nogag(&mut engine, "nothere") {
            TfCommandResult::Success(Some(s)) => assert_eq!(s, "% No trigger on nothere."),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn test_cmd_nogag_with_pattern_delegates_to_untrig() {
        let mut engine = TfEngine::new();
        engine.add_macro(macros::parse_def("-ag -t'foo*' = /echo gagged").unwrap());
        cmd_nogag(&mut engine, "foo*");
        assert!(engine.macros.is_empty(), "the gag-attributed trigger matching the pattern should be removed");
    }

    #[test]
    fn test_cmd_sys_runs_shell_and_sets_real_exit_status() {
        let mut engine = TfEngine::new();
        match cmd_sys(&mut engine, "echo hi") {
            TfCommandResult::Success(Some(ref s)) => assert_eq!(s, "hi"),
            other => panic!("got {:?}", other),
        }
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(0));

        cmd_sys(&mut engine, "exit 7");
        assert_eq!(engine.get_var("?").and_then(|v| v.to_int()), Some(7), "%? must be the real exit code, not a 0/1 boolean");
    }

    #[test]
    fn test_cmd_restrict_report_and_monotonic_raise() {
        let mut engine = TfEngine::new();
        match cmd_restrict(&mut engine, "") {
            TfCommandResult::Success(Some(ref s)) => assert_eq!(s, "restriction level: none"),
            other => panic!("got {:?}", other),
        }

        assert!(matches!(cmd_restrict(&mut engine, "FILE"), TfCommandResult::Success(None)));
        match cmd_restrict(&mut engine, "") {
            TfCommandResult::Success(Some(ref s)) => assert_eq!(s, "restriction level: file"),
            other => panic!("got {:?}", other),
        }

        // Never lowered, even by an explicit attempt to set a lower level.
        cmd_restrict(&mut engine, "SHELL");
        assert_eq!(engine.restrict_level, crate::tf::RestrictLevel::File, "restrict must never be lowered");

        cmd_restrict(&mut engine, "WORLD");
        assert_eq!(engine.restrict_level, crate::tf::RestrictLevel::World);

        assert!(matches!(cmd_restrict(&mut engine, "bogus"), TfCommandResult::Error(_)));
    }

    #[test]
    fn test_restrict_shell_blocks_sh_and_sys() {
        let mut engine = TfEngine::new();
        cmd_restrict(&mut engine, "SHELL");
        assert!(matches!(cmd_sh(&mut engine, "echo hi"), TfCommandResult::Error(ref e) if e == "SH: restricted"));
        assert!(matches!(cmd_sys(&mut engine, "echo hi"), TfCommandResult::Error(ref e) if e == "SYS: restricted"));
    }

    #[test]
    fn test_restrict_file_blocks_load_save_lcd() {
        let mut engine = TfEngine::new();
        cmd_restrict(&mut engine, "FILE");
        assert!(matches!(cmd_load(&mut engine, "foo.tf"), TfCommandResult::Error(ref e) if e == "LOAD: restricted"));
        assert!(matches!(cmd_save(&mut engine, "foo.tf"), TfCommandResult::Error(ref e) if e == "SAVE: restricted"));
        assert!(matches!(cmd_lcd(&mut engine, "/tmp"), TfCommandResult::Error(ref e) if e == "LCD: restricted"));
        assert!(matches!(cmd_lcd(&mut engine, ""), TfCommandResult::Error(ref e) if e == "LCD: restricted"), "the report form is restricted too");
        // /restrict FILE implies SHELL.
        assert!(matches!(cmd_sh(&mut engine, "echo hi"), TfCommandResult::Error(_)));
    }

    #[test]
    fn test_cmd_core_reports_not_supported() {
        match cmd_core() {
            TfCommandResult::Success(Some(ref s)) => assert!(s.contains("Not supported in Clay")),
            other => panic!("got {:?}", other),
        }
    }

    #[test]
    fn test_cmd_xtitle_queues_and_requires_text() {
        let mut engine = TfEngine::new();
        assert!(matches!(cmd_xtitle(&mut engine, "My Title"), TfCommandResult::Success(None)));
        assert_eq!(engine.pending_xtitle, Some("My Title".to_string()));
        assert!(matches!(cmd_xtitle(&mut engine, ""), TfCommandResult::Error(_)));
    }

    #[test]
    fn test_cmd_more_valid_values_and_error() {
        let mut engine = TfEngine::new();
        match cmd_more(&mut engine, "on") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "% \"More\" paging enabled.  Use TAB to scroll."),
            other => panic!("{other:?}"),
        }
        assert_eq!(engine.get_var("more").map(|v| v.to_string_value()).as_deref(), Some("on"));
        assert!(matches!(cmd_more(&mut engine, "0"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("more").map(|v| v.to_string_value()).as_deref(), Some("off"));
        // Each assignment tells the App to apply it (Clay's more-paging).
        let settings: Vec<_> = engine.take_effects().into_iter()
            .filter(|e| matches!(e, crate::tf::effects::TfEffect::Setting(n, _) if n == "more")).collect();
        assert_eq!(settings.len(), 2);

        // A bare /more reports the setting and changes nothing.
        match cmd_more(&mut engine, "") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "% \"More\" paging is off."),
            other => panic!("{other:?}"),
        }
        cmd_more(&mut engine, "1");
        engine.take_effects();
        match cmd_more(&mut engine, "  ") {
            TfCommandResult::Success(Some(msg)) => assert_eq!(msg, "% \"More\" paging is on."),
            other => panic!("{other:?}"),
        }
        assert!(engine.take_effects().is_empty(), "reporting the setting must not set it");

        // Anything but on/off/1/0 is the invalid-value message, and leaves it alone.
        match cmd_more(&mut engine, "sideways") {
            TfCommandResult::Error(e) => assert_eq!(e,
                "more: Invalid more value \"sideways\".  Valid values are: off (0), on (1)."),
            other => panic!("{other:?}"),
        }
        assert_eq!(engine.get_var("more").map(|v| v.to_string_value()).as_deref(), Some("on"));
    }

    /// `/wrap <n>` is TF's wrap width (%wrapsize) - not Clay's wrap indent (%wrapspace),
    /// which it used to set.
    #[test]
    fn test_cmd_wrap_numeric_vs_on_off() {
        let mut engine = TfEngine::new();
        let wrapspace_before = engine.get_var("wrapspace").cloned();
        assert!(matches!(cmd_wrap(&mut engine, "12"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("wrapsize").and_then(|v| v.to_int()), Some(12));
        assert_eq!(engine.get_var("wrap").map(|v| v.to_string_value()).as_deref(), Some("on"));
        assert_eq!(engine.get_var("wrapspace").cloned(), wrapspace_before);

        assert!(matches!(cmd_wrap(&mut engine, "off"), TfCommandResult::Success(None)));
        assert_eq!(engine.get_var("wrap").map(|v| v.to_string_value()), Some("off".to_string()));

        assert!(matches!(cmd_wrap(&mut engine, ""), TfCommandResult::Error(_)));
    }

    #[test]
    fn test_cmd_limit_family_queues_the_right_pending_op() {
        let mut engine = TfEngine::new();
        cmd_limit(&mut engine, "-v -a -msimple foo");
        match engine.pending_limit_op.take() {
            Some(crate::tf::PendingLimitOp::Apply { pattern, invert, attrs_only, style }) => {
                assert_eq!(pattern.as_deref(), Some("foo"));
                assert!(invert);
                assert!(attrs_only);
                assert_eq!(style, crate::tf::TfMatchMode::Simple);
            }
            other => panic!("got {:?}", other),
        }

        // Bare /limit: %? says whether one is in effect, as in TF.
        engine.screen.limit = true;
        cmd_limit(&mut engine, "");
        assert!(engine.pending_limit_op.is_none());
        assert_eq!(engine.get_var("?").map(|v| v.to_string_value()).as_deref(), Some("1"));

        cmd_unlimit(&mut engine, "");
        assert!(matches!(engine.pending_limit_op.take(), Some(crate::tf::PendingLimitOp::Clear)));

        cmd_relimit(&mut engine, "");
        assert!(matches!(engine.pending_limit_op.take(), Some(crate::tf::PendingLimitOp::Reapply)));

        assert!(matches!(cmd_limit(&mut engine, "-mbogus x"), TfCommandResult::Error(_)));
    }
}

