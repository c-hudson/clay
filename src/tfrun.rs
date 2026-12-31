//! App-side application of TF effects (see `tf::effects`).
//!
//! The TF engine records everything a command does as an ordered list of effects; this
//! module applies them, in that order, in every mode. Output, errors, sends, `/recall`,
//! `/repeat`, unfinished `/quote`s and `addworld()` are applied the same way everywhere;
//! only a Clay command needs the host's own dispatcher, so the shared loop
//! (`App::apply_tf_effects_until_clay`) stops at each one and hands it to:
//!
//! - the interactive console: `commands::handle_command` (`run_tf_effects_console`)
//! - the console master answering a WebSocket client: `handle_ws_send_command_impl`
//!   (`App::run_tf_effects_client`)
//! - the headless/GUI master and `-D`: `daemon::handle_daemon_ws_message_impl`
//!   (`run_tf_effects_daemon`)
//!
//! Synchronous code (a hook fired from a connect handler, triggers inside
//! `process_server_data`) applies what it can at once and leaves the rest, from the first
//! Clay command on, for the event loop (`App::apply_tf_effects_now`,
//! `drain_deferred_tf_console`/`drain_deferred_tf_daemon`).
//!
//! A Clay command that came out of TF and still names nothing Clay knows is reported as
//! unknown here; it is never handed back to TF, which already passed on it.

use std::collections::VecDeque;

use tokio::sync::mpsc;

use crate::tf::effects::TfEffect;
use crate::{App, AppEvent, Command, WsAsyncAction, WsMessage};

/// A mail file as the last mail check found it (`App::check_tf_mail`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MailFile {
    pub unread: bool,
    /// The error checking it, reported once until it changes.
    pub error: Option<String>,
}

/// What a run of effects belongs to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TfEffectCtx {
    /// The world the command ran for: plain output goes here, and so do sends that name
    /// no world.
    pub world_idx: usize,
    /// Passed through to `App::emit_client_text`.
    pub daemon_mode: bool,
    /// Typed at the console's own input line: a send with no connection says so, and a
    /// started `/repeat` is announced.
    pub typed_at_console: bool,
    /// A web, GUI or remote-console client's command: it must never take over this
    /// machine's terminal (a /sh runs in the background instead).
    pub from_client: bool,
    /// A line a client typed (both handlers' TF-first routes): a send from it answers the
    /// world's prompt, as one typed at the console does (`App::answer_prompt`).
    pub typed_line: bool,
}

impl TfEffectCtx {
    /// A line the user typed at the console.
    pub(crate) fn typed(world_idx: usize) -> Self {
        TfEffectCtx { world_idx, daemon_mode: false, typed_at_console: true, from_client: false, typed_line: true }
    }

    /// A line typed in a client's input box, run through TF by either handler.
    pub(crate) fn typed_by_client(world_idx: usize, daemon_mode: bool) -> Self {
        TfEffectCtx { typed_line: true, ..Self::for_world(world_idx, daemon_mode) }
    }

    /// Anything else: a client's command, a trigger, a hook, a timer, a startup action.
    pub(crate) fn for_world(world_idx: usize, daemon_mode: bool) -> Self {
        TfEffectCtx { world_idx, daemon_mode, typed_at_console: false, from_client: false, typed_line: false }
    }
}

/// How a typed line's leading slashes read, as in real tf 5.0 beta 8 (whose
/// `/help interface` text says otherwise): one or two start a command (`//x` is `/x`);
/// three or more send the line, less two slashes, to the world as text (`///x` sends
/// `/x`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TypedSlashForm<'a> {
    /// Run (or send) this line as usual.
    Line(&'a str),
    /// Send this text to the world as is.
    SendText(&'a str),
}

pub(crate) fn typed_slash_form(line: &str) -> TypedSlashForm<'_> {
    if line.starts_with("///") {
        TypedSlashForm::SendText(&line[2..])
    } else if line.starts_with("//") {
        TypedSlashForm::Line(&line[1..])
    } else {
        TypedSlashForm::Line(line)
    }
}

/// Whether a line typed in a world of type `world_type` (its settings name) answers that
/// world's prompt: text going to a MUD world, as both handlers and the console route it -
/// a line not starting with `/`, or `///x` (sent as `/x`) while echo isn't masked. The
/// typing client clears its own prompt for such a line at once, rather than a moment later
/// when the server's empty `PromptUpdate` (`App::answer_prompt`, sent to every client)
/// arrives: a command that stays here (`/url`, `/dict`, `/set`) brings no new prompt, and a
/// chat world's prompt is its send target. The native GUI calls it
/// (`ClientCore::command_sent`); app.js `typedLineAnswersPrompt` is its port.
#[cfg(any(feature = "native-gui", test))]
pub(crate) fn typed_line_answers_prompt(line: &str, world_type: &str, masked: bool) -> bool {
    crate::WorldType::from_name(world_type).is_mud()
        && (!line.starts_with('/') || (!masked && matches!(typed_slash_form(line), TypedSlashForm::SendText(_))))
}

/// A background `/quote ... !<command>`'s command, still running (`App::quote_sources`).
/// Dropping it stops the reader, and the command with it (`kill_on_drop`).
pub(crate) struct QuoteSource {
    shell: crate::tf::QuoteShell,
    task: tokio::task::AbortHandle,
    /// `-i`: where the world's lines go in (`App::feed_quotes`).
    feed: Option<QuoteFeed>,
}

impl Drop for QuoteSource {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(feed) = &self.feed {
            feed.writer.abort();
        }
    }
}

/// How many of the world's lines a `/quote -i` command may have waiting to be read before
/// more are dropped: a command that stops reading never holds Clay up.
pub(crate) const QUOTE_FEED_MAX: usize = 4096;

/// A `/quote -i` command's input (`QuoteSource::feed`): the world whose lines it reads, by
/// name as the quote's process keeps it, and the queue a task writes to its stdin from.
pub(crate) struct QuoteFeed {
    world: String,
    tx: tokio::sync::mpsc::Sender<String>,
    writer: tokio::task::AbortHandle,
    /// Lines dropped because the command wasn't reading (logged once, the first time).
    dropped: u64,
}

/// The complete lines at the front of `pending` (a command's output so far), taken out
/// as `str::lines` splits them: at `\n`, with a `\r` before it dropped. At the end of the
/// output (`eof`) what is left is a last line too.
fn take_quote_lines(pending: &mut Vec<u8>, eof: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    while let Some(i) = pending[start..].iter().position(|&b| b == b'\n') {
        let line = &pending[start..start + i];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        lines.push(String::from_utf8_lossy(line).into_owned());
        start += i + 1;
    }
    pending.drain(..start);
    if eof && !pending.is_empty() {
        lines.push(String::from_utf8_lossy(pending).into_owned());
        pending.clear();
    }
    lines
}

impl App {
    /// Apply effects from the front of `queue` in order, until one is a Clay command;
    /// that command is returned for the host to run - with where it was in a file being
    /// loaded, if it came from one - and the rest stays queued.
    pub(crate) fn apply_tf_effects_until_clay(&mut self, queue: &mut VecDeque<TfEffect>, ctx: &TfEffectCtx) -> Option<(String, Option<String>)> {
        while let Some(effect) = queue.pop_front() {
            match effect {
                TfEffect::Clay { cmd, at } => return Some((cmd, at)),
                // A /connect becomes the /worlds command that connects the world - or an
                // error, TF's wording, when there's nothing to connect.
                TfEffect::Connect(req) => match self.prepare_tf_connect(req) {
                    Ok(Some(cmd)) => return Some((cmd, None)),
                    Ok(None) => {}
                    Err(e) => {
                        if !self.worlds.is_empty() {
                            let idx = ctx.world_idx.min(self.worlds.len() - 1);
                            self.emit_client_text(idx, &format!("% {}", e), ctx.daemon_mode);
                        }
                    }
                },
                other => self.apply_tf_effect(other, queue, ctx),
            }
        }
        None
    }

    /// TF's `/connect` (see `tf::builtins::cmd_connect`): find the world - the first
    /// defined one when none was named, a new temporary one for an address - set up this
    /// connection's `-l`/`-q`/`-x`, and return the `/worlds` command that connects it,
    /// in the foreground or not (None: nothing to run). Errors are TF's own.
    ///
    /// A world with no address is TF's "connectionless" kind: there is nothing to open,
    /// so `/connect` only brings it to the foreground (Clay keeps every world's output
    /// window anyway; `/echo -w` writes to it connected or not).
    pub(crate) fn prepare_tf_connect(&mut self, req: crate::tf::effects::ConnectRequest) -> Result<Option<String>, String> {
        let idx = match req.host_port {
            Some((host, port)) => self.create_temporary_world(&host, &port),
            None => {
                let name = match req.world {
                    Some(name) => name,
                    None => self.worlds.iter().find(|w| !w.is_temporary && !w.is_initial_world && !w.is_activity)
                        .map(|w| w.name.clone())
                        .ok_or_else(|| "CONNECT: default world: no such world".to_string())?,
                };
                let idx = self.find_world_index(&name).ok_or_else(|| format!("CONNECT: {}: no such world", name))?;
                // tf's answer for an open or a pending socket alike (World::connecting).
                if self.worlds[idx].connected_or_pending() {
                    return Err(format!("CONNECT: socket to {} already exists", self.worlds[idx].name));
                }
                if !self.worlds[idx].settings.has_connection_settings() {
                    return Ok((!req.background).then(|| format!("/worlds {}", self.worlds[idx].name)));
                }
                idx
            }
        };
        let world = &mut self.worlds[idx];
        world.quiet_login = req.quiet;
        world.force_ssl_once = req.ssl && !world.settings.use_ssl;
        let flags = match (req.background, req.no_login) {
            (true, true) => "-b -l ",
            (true, false) => "-b ",
            (false, true) => "-l ",
            (false, false) => "",
        };
        Ok(Some(format!("/worlds {}{}", flags, world.name)))
    }

    /// `text` shown in TF display attributes (`/echo -a`, `echo()`'s second argument,
    /// `/substitute -a`): "h", "E" and "W" are %hiliteattr, %error_attr, %warning_attr.
    /// `attrs` as the display attributes a line of `plain` text is drawn in (expanded), when
    /// there are any - kept on the line for `/recall -a` (`OutputLine::tf_attrs`).
    pub(crate) fn tf_own_attrs(&self, plain: &str, attrs: &str) -> Option<(String, crate::tf::TfAttributes)> {
        if attrs.is_empty() {
            return None;
        }
        let mut parsed = crate::tf::TfAttributes::parse(attrs).ok()?;
        let var = |name: &str| self.tf_engine.get_var(name).map(|v| v.to_string_value()).unwrap_or_default();
        parsed.expand(&var("hiliteattr"), &var("error_attr"), &var("warning_attr"));
        (!parsed.to_sgr().is_empty()).then(|| (plain.to_string(), parsed))
    }

    pub(crate) fn tf_attributed_text(&self, text: &str, attrs: &str) -> String {
        if attrs.is_empty() {
            return text.to_string();
        }
        let Ok(mut parsed) = crate::tf::TfAttributes::parse(attrs) else { return text.to_string() };
        let var = |name: &str| self.tf_engine.get_var(name).map(|v| v.to_string_value()).unwrap_or_default();
        parsed.expand(&var("hiliteattr"), &var("error_attr"), &var("warning_attr"));
        text.split('\n')
            .map(|line| crate::tf::attrs::apply_to_line(line, &parsed, &[]))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A user set one of the special variables that stand for Clay's own settings
    /// (`special_vars::BOUND`): apply it as the setting itself - saved and sent to every
    /// client, exactly as changing it in the settings would.
    pub(crate) fn apply_tf_setting(&mut self, name: &str, value: &crate::tf::TfValue) {
        let mut changed = false;
        match name {
            "more" => {
                let on = crate::tf::special_vars::flag_is_on(value);
                if self.settings.more_mode_enabled != on {
                    self.settings.more_mode_enabled = on;
                    changed = true;
                }
            }
            "wrapspace" => {
                let n = value.tf_int().clamp(0, u8::MAX as i64) as u8;
                if self.settings.wrapspace != n {
                    self.settings.wrapspace = n;
                    self.needs_output_redraw = true;
                    changed = true;
                }
            }
            "isize" => {
                let n = value.tf_int().clamp(1, 15) as u16;
                if self.input_height != n {
                    self.input_height = n;
                    self.input.visible_height = n;
                    self.input.adjust_viewport();
                    changed = true;
                }
            }
            "insert" => self.input.insert = crate::tf::special_vars::flag_is_on(value),
            "cleardone" => {
                let on = crate::tf::special_vars::flag_is_on(value);
                if self.settings.clear_input_on_send != on {
                    self.settings.clear_input_on_send = on;
                    changed = true;
                }
            }
            "wrap" | "wrapsize" => self.apply_tf_wrap(),
            "clock_format" => self.apply_tf_clock_format(Some(value.to_string_value())),
            "textdiv" | "textdiv_str" => self.apply_tf_textdiv(),
            _ => {}
        }
        if changed {
            let _ = crate::persistence::save_settings(self);
            let settings_msg = self.build_global_settings_msg();
            self.ws_broadcast(crate::websocket::WsMessage::GlobalSettingsUpdated { settings: settings_msg, input_height: self.input_height });
        }
        // Mirror back what Clay made of it (a clamped height, say).
        self.sync_tf_bound_settings();
    }

    /// TF's %wrap and %wrapsize, once a script sets them: output wraps at %wrapsize instead
    /// of the window's edge (unless %wrap is off) - in the console, and in every client,
    /// which caps its output's width to it.
    pub(crate) fn apply_tf_wrap(&mut self) {
        let off = self.tf_engine.get_var("wrap").is_some_and(|v| !crate::tf::special_vars::flag_is_on(v));
        let size = self.tf_engine.get_var("wrapsize").and_then(|v| v.to_int()).filter(|n| *n > 0);
        let columns = if off { 0 } else { size.unwrap_or(0) as usize };
        if self.settings.wrap_columns != columns {
            self.settings.wrap_columns = columns;
            self.needs_output_redraw = true;
            let settings_msg = self.build_global_settings_msg();
            self.ws_broadcast(crate::websocket::WsMessage::GlobalSettingsUpdated { settings: settings_msg, input_height: self.input_height });
        }
    }

    /// TF's %clock_format for Clay's own status bar clock, in every interface: `set` is a
    /// value a script just assigned; with None, the variable's value counts only when it
    /// differs from TF's default (a saved or restored one) - otherwise Clay's 12-hour
    /// clock stays.
    pub(crate) fn apply_tf_clock_format(&mut self, set: Option<String>) {
        let format = set.unwrap_or_else(|| {
            let value = self.tf_engine.get_var("clock_format").map(|v| v.to_string_value()).unwrap_or_default();
            if self.tf_engine.seed_values.get("clock_format") == Some(&value) { String::new() } else { value }
        });
        if self.settings.clock_format != format {
            self.settings.clock_format = format;
            self.needs_output_redraw = true;
            let settings_msg = self.build_global_settings_msg();
            self.ws_broadcast(crate::websocket::WsMessage::GlobalSettingsUpdated { settings: settings_msg, input_height: self.input_height });
        }
    }

    /// TF's %textdiv (and %textdiv_str) for every interface's windowed view: unset, Clay's
    /// own ▶ markers stay; set to anything, a world brought forward shows TF's divider (or,
    /// for "clear", no old text) instead - see `World::console_textdiv` and app.js.
    pub(crate) fn apply_tf_textdiv(&mut self) {
        let textdiv = self.tf_engine.get_var("textdiv").map(|v| v.to_string_value().to_lowercase()).unwrap_or_default();
        let textdiv_str = self.tf_engine.get_var("textdiv_str").map(|v| v.to_string_value()).unwrap_or_default();
        if self.settings.textdiv != textdiv || self.settings.textdiv_str != textdiv_str {
            self.settings.textdiv = textdiv;
            self.settings.textdiv_str = textdiv_str;
            self.needs_output_redraw = true;
            let settings_msg = self.build_global_settings_msg();
            self.ws_broadcast(crate::websocket::WsMessage::GlobalSettingsUpdated { settings: settings_msg, input_height: self.input_height });
        }
    }

    /// Mirror Clay's settings into the special variables that stand for them - marked as
    /// the engine's own values, so they are never written to settings.dat as TF variables.
    pub(crate) fn sync_tf_bound_settings(&mut self) {
        let values = [
            ("more", crate::tf::TfValue::String(if self.settings.more_mode_enabled { "on" } else { "off" }.to_string())),
            ("wrapspace", crate::tf::TfValue::Integer(self.settings.wrapspace as i64)),
            ("isize", crate::tf::TfValue::Integer(self.input_height as i64)),
            ("cleardone", crate::tf::TfValue::String(if self.settings.clear_input_on_send { "on" } else { "off" }.to_string())),
        ];
        for (name, value) in values {
            self.tf_engine.seed_values.insert(name.to_string(), value.to_string_value());
            self.tf_engine.set_global(name, value);
        }
    }

    /// A temporary world "(unnamed<N>)" for `/connect <host> <port>`, as TF names it.
    fn create_temporary_world(&mut self, host: &str, port: &str) -> usize {
        self.last_temp_world += 1;
        let name = loop {
            let candidate = format!("(unnamed{})", self.last_temp_world);
            if self.find_world_index(&candidate).is_none() {
                break candidate;
            }
            self.last_temp_world += 1;
        };
        let mut world = crate::World::new(&name);
        world.scrollback_tx = self.scrollback.as_ref().map(|db| db.sender());
        world.is_temporary = true;
        world.temp_connect_started = Some(std::time::Instant::now());
        world.settings.hostname = host.to_string();
        world.settings.port = port.to_string();
        world.settings.auto_connect_type = crate::AutoConnectType::NoLogin;
        self.worlds.push(world);
        let idx = self.worlds.len() - 1;
        self.broadcast_world_added(idx);
        idx
    }

    /// TF: "A temporary world will be undefined when it is no longer in use" - once it is
    /// disconnected, not being connected, and in nobody's foreground. Runs once per pass
    /// of the event loop (`drain_deferred_tf_*`), never mid-command: removing a world
    /// shifts the index of every world after it.
    pub(crate) fn reap_temporary_worlds(&mut self) {
        // Long enough for a slow connect to finish; a failed one goes after this.
        const CONNECT_GRACE: std::time::Duration = std::time::Duration::from_secs(120);
        let now = std::time::Instant::now();
        let mut i = 0;
        while i < self.worlds.len() {
            let w = &self.worlds[i];
            let connecting = w.temp_connect_started.is_some_and(|t| now.duration_since(t) < CONNECT_GRACE);
            let unused = w.is_temporary && !w.connected && !connecting && w.reconnect_at.is_none()
                && i != self.current_world_index && !self.ws_client_viewing(i);
            if unused && self.worlds.len() > 1 {
                self.delete_world(i);
            } else {
                i += 1;
            }
        }
    }

    /// Run one TF line for `world_idx` - TF's current world while it runs (see
    /// `TfEngine::context_world`) - and return what it did, in order.
    pub(crate) fn run_tf_in_world(&mut self, world_idx: usize, line: &str) -> Vec<TfEffect> {
        self.sync_tf_world_info();
        let world_name = self.worlds.get(world_idx).map(|w| w.name.clone());
        self.tf_engine.with_context_world(world_name.as_deref(), |engine| engine.run(line))
    }

    /// Run a line a user typed (into the console or a client's input box) for
    /// `world_idx`, the way TF processes typed lines by `%sub` (`TfEngine::run_typed`):
    /// with the default `sub=off`, nothing in it is substituted.
    pub(crate) fn run_typed_tf_in_world(&mut self, world_idx: usize, line: &str) -> Vec<TfEffect> {
        self.sync_tf_world_info();
        let world_name = self.worlds.get(world_idx).map(|w| w.name.clone());
        self.tf_engine.with_context_world(world_name.as_deref(), |engine| engine.run_typed(line))
    }

    /// Run a key binding's command (a `/bind` body, or `/key_<name>`) for `world_idx`.
    /// TF runs a binding as a macro body: split on `%;`, fully substituted.
    pub(crate) fn run_tf_body_in_world(&mut self, world_idx: usize, body: &str) -> Vec<TfEffect> {
        self.sync_tf_world_info();
        let world_name = self.worlds.get(world_idx).map(|w| w.name.clone());
        self.tf_engine.with_context_world(world_name.as_deref(), |engine| engine.run_body(body))
    }

    /// For synchronous callers: apply effects now. From the first Clay command on, the
    /// rest is kept for the event loop, which can run Clay commands
    /// (`drain_deferred_tf_console`/`drain_deferred_tf_daemon`), so order still holds.
    pub(crate) fn apply_tf_effects_now(&mut self, effects: Vec<TfEffect>, ctx: TfEffectCtx) {
        let mut queue: VecDeque<TfEffect> = effects.into();
        if let Some((cmd, at)) = self.apply_tf_effects_until_clay(&mut queue, &ctx) {
            queue.push_front(TfEffect::Clay { cmd, at });
            self.deferred_tf.push_back((ctx, queue));
        }
    }

    /// Effects emitted while no command frame was open (see `TfEngine::take_effects`),
    /// applied for the current world.
    pub(crate) fn apply_stray_tf_effects(&mut self, daemon_mode: bool) {
        let effects = self.tf_engine.take_effects();
        if !effects.is_empty() {
            let ctx = TfEffectCtx::for_world(self.current_world_index, daemon_mode);
            self.apply_tf_effects_now(effects, ctx);
        }
    }

    fn tf_world_or(&self, world: &Option<String>, fallback: usize) -> usize {
        match world {
            Some(name) if !name.is_empty() => self.worlds.iter()
                .position(|w| w.name.eq_ignore_ascii_case(name))
                .unwrap_or(fallback),
            _ => fallback,
        }
    }

    fn apply_tf_effect(&mut self, effect: TfEffect, queue: &mut VecDeque<TfEffect>, ctx: &TfEffectCtx) {
        if self.worlds.is_empty() {
            return;
        }
        let world_idx = ctx.world_idx.min(self.worlds.len() - 1);
        match effect {
            TfEffect::Output { text, attrs, world, plain } => {
                let idx = self.tf_world_or(&world, world_idx);
                let marks = crate::LineMarks::parse(&attrs);
                // The line's own attributes: already drawn in (`/echo -a`, whose text a $()
                // keeps as it is), or drawn in here (`echo()`'s second argument).
                let (text, own) = match plain {
                    Some(plain) => (text, self.tf_own_attrs(&plain, &attrs)),
                    None => {
                        let own = self.tf_own_attrs(&text, &attrs);
                        (self.tf_attributed_text(&text, &attrs), own)
                    }
                };
                self.emit_client_text_marked(idx, &text, ctx.daemon_mode, marks, own);
            }
            // An error with a place in a loaded file prints the way TF prints it.
            TfEffect::Error { msg, at: Some(at) } => {
                self.emit_client_text(world_idx, &format!("% {}: {}", at, msg), ctx.daemon_mode);
            }
            TfEffect::Error { msg, at: None } => {
                self.emit_tf_error(world_idx, &msg, ctx.daemon_mode);
            }
            TfEffect::Send { text, world, no_eol, telnet } => {
                let idx = self.tf_world_or(&world, world_idx);
                let sent = if telnet || no_eol {
                    self.send_script_to_world(idx, text, !no_eol)
                } else {
                    self.send_to_world(idx, text)
                };
                if sent {
                    self.worlds[idx].last_send_time = Some(std::time::Instant::now());
                    // A typed line answers the prompt, wherever it was typed.
                    if ctx.typed_line {
                        self.answer_prompt(idx);
                    }
                    if ctx.typed_at_console {
                        self.worlds[idx].last_user_command_time = Some(std::time::Instant::now());
                        self.worlds[idx].lines_since_pause = 0;
                    }
                } else if ctx.typed_at_console {
                    self.add_output("Not connected. Use /worlds to connect.");
                }
            }
            TfEffect::Clay { cmd, at } => {
                // Only reached through apply_tf_effects_until_clay's caller contract
                // being broken; keep the command rather than lose it.
                queue.push_front(TfEffect::Clay { cmd, at });
            }
            TfEffect::Recall(opts) => {
                self.emit_recall(&opts, world_idx, ctx.daemon_mode);
            }
            TfEffect::StartProcess(process) => {
                // Typed (at the console, or by a client - whose command is running while
                // `client_keyboard` is set): TF says it started, to whoever typed it -
                // unless `/repeat -q` asked for quiet.
                if (ctx.typed_at_console || self.client_keyboard.is_some()) && !process.quiet {
                    let id = process.id;
                    let interval = crate::format_duration_short(process.interval);
                    let count_str = process.count.map_or("infinite".to_string(), |c| c.to_string());
                    let cmd = process.command.clone();
                    self.register_repeat_process(process);
                    let notice = format!("% Process {} started: {} every {} ({} times)", id, cmd, interval, count_str);
                    if ctx.typed_at_console {
                        self.add_tf_output(&notice);
                    } else {
                        self.client_notices.push(notice);
                    }
                } else {
                    self.register_repeat_process(process);
                }
            }
            TfEffect::Quote(q) => {
                let disposition = q.disposition;
                let Some((target_idx, lines)) = self.start_quote(q, world_idx) else {
                    return;
                };
                match disposition {
                    crate::tf::QuoteDisposition::Send => {
                        if target_idx < self.worlds.len() && self.worlds[target_idx].connected {
                            for line in lines {
                                self.tf_echo_line(target_idx, "qecho", "qprefix", &line);
                                self.send_to_world_and_mark_sent(target_idx, line);
                            }
                        } else {
                            self.emit_client_text(world_idx, "Not connected", ctx.daemon_mode);
                        }
                    }
                    crate::tf::QuoteDisposition::Echo => {
                        if !lines.is_empty() {
                            self.emit_client_lines(world_idx, &lines, ctx.daemon_mode);
                        }
                    }
                    crate::tf::QuoteDisposition::Exec => {
                        // Each line runs as a TF command, unexpanded as TF runs quoted text;
                        // what they do comes next, ahead of anything already queued
                        // (depth-first, as TF would run them).
                        let mut produced = Vec::new();
                        self.sync_tf_world_info();
                        let world_name = self.worlds.get(target_idx).map(|w| w.name.clone());
                        for line in lines {
                            produced.extend(self.tf_engine.with_context_world(world_name.as_deref(), |engine| engine.run_unexpanded(&line)));
                        }
                        // Their current world is the quote's (`/help quote`: -w).
                        for effect in produced.iter_mut() {
                            if let TfEffect::Send { world: world @ None, .. } = effect {
                                *world = world_name.clone();
                            }
                        }
                        for effect in produced.into_iter().rev() {
                            queue.push_front(effect);
                        }
                    }
                }
            }
            TfEffect::WorldOp(op) => {
                crate::commands::apply_world_definition(self, op, world_idx, ctx.daemon_mode);
            }
            TfEffect::ImportWorlds { source, entries, quiet } => {
                crate::commands::import_muddler_worlds(self, &source, &entries, quiet, world_idx, ctx.daemon_mode);
            }
            TfEffect::Unknown(name) => {
                self.report_unknown_tf_command(&name, None, ctx);
            }
            TfEffect::Connect(req) => {
                // As for Clay above: only reached if a caller skipped
                // apply_tf_effects_until_clay; keep it rather than lose it.
                queue.push_front(TfEffect::Connect(req));
            }
            TfEffect::Setting(name, value) => {
                self.apply_tf_setting(&name, &value);
            }
            TfEffect::Shell { command } => self.start_tf_shell(command, world_idx, ctx),
            TfEffect::SetPrompt { text, world } => {
                let idx = self.tf_world_or(&Some(world), world_idx);
                self.set_world_prompt(idx, text);
            }
            TfEffect::RecordLine { text, target, world, time } => {
                let idx = self.tf_world_or(&world, world_idx);
                self.record_tf_line(idx, text, target, time);
            }
            TfEffect::LocalEcho { on, world } => {
                // IAC DONT ECHO (we echo) / IAC DO ECHO (the server does).
                let idx = self.tf_world_or(&Some(world), world_idx);
                let verb = if on { 254 } else { 253 };
                if let Some(tx) = self.worlds[idx].command_tx.as_ref() {
                    let _ = tx.try_send(crate::WriteCommand::Raw(vec![255, verb, 1]));
                }
            }
            TfEffect::Suspend => {
                if self.console_tui && !ctx.from_client {
                    self.pending_terminal_ops.push_back(crate::TerminalOp::Suspend);
                } else {
                    self.emit_tf_error(world_idx, "SUSPEND: only Clay's own console can be suspended", ctx.daemon_mode);
                }
            }
        }
    }

    /// TF's mail check (`/help mail`): every %maildelay, each file in %TFMAILPATH (else
    /// %MAIL) has unread mail when it was written more recently than read. New mail runs
    /// the MAIL hook, after TF's "% You have new mail in <file>." unless that hook gags it;
    /// mail already there at the first check is just mentioned; an error is reported
    /// once. `nmail()` and the status line's @mail count the files with unread mail.
    /// Clay checks only once a script asks for it - a MAIL hook, @mail on a status line
    /// that is the script's, or a mail path it set - not merely because $MAIL is set.
    pub(crate) fn check_tf_mail(&mut self) {
        // Under /restrict file the mail check would stat whatever file %MAIL or
        // %TFMAILPATH names: a way to probe the server's files, so none is made.
        if self.tf_engine.restrict_level >= crate::tf::RestrictLevel::File {
            return;
        }
        let now = std::time::Instant::now();
        if self.tf_mail_due.is_some_and(|due| now < due) {
            return;
        }
        let engine = &self.tf_engine;
        let delay = engine.get_var("maildelay")
            .and_then(|v| crate::tf::special_vars::dtime_secs(&v.to_string_value()))
            .unwrap_or(60.0);
        self.tf_mail_due = Some(now + std::time::Duration::from_secs_f64(delay.max(1.0)));
        let var = |name: &str| engine.get_var(name).map(|v| v.to_string_value()).filter(|s| !s.is_empty());
        let mail_env = engine.env_imported.get("MAIL").cloned();
        let asked = engine.macros.iter().any(|m| m.has_hook(crate::tf::TfHookEvent::Mail))
            || (engine.status.customized && engine.status.rows.iter().flatten().any(|f| f.name == "@mail"))
            || var("TFMAILPATH").is_some()
            || var("MAIL").is_some_and(|m| Some(&m) != mail_env.as_ref());
        if delay <= 0.0 || !asked {
            return;
        }
        let files: Vec<String> = match var("TFMAILPATH") {
            Some(path) => crate::tf::builtins::split_tf_path_list(&path),
            None => var("MAIL").into_iter().collect(),
        };
        let mut unread_count = 0;
        for name in files {
            let path = self.tf_engine.expand_tilde(&name);
            let state = match std::fs::metadata(&path) {
                Ok(meta) => {
                    let written = meta.modified().ok();
                    let read = meta.accessed().ok();
                    Ok(meta.len() > 0 && matches!((written, read), (Some(w), Some(r)) if w > r))
                }
                Err(e) => Err(e.to_string()),
            };
            let before = self.tf_mail_files.get(&name).cloned();
            match &state {
                Ok(unread) => {
                    if *unread {
                        unread_count += 1;
                    }
                    let was_unread = before.as_ref().is_some_and(|b| b.unread);
                    if *unread && !was_unread {
                        let idx = self.current_world_index;
                        if before.is_none() {
                            self.emit_client_text(idx, &format!("% You have mail in {}.", name), false);
                        } else {
                            let selected = crate::tf::hooks::select_hooks(&self.tf_engine, crate::tf::TfHookEvent::Mail, &name);
                            if !selected.first().is_some_and(|m| m.attributes.gag) {
                                self.emit_client_text(idx, &format!("% You have new mail in {}.", name), false);
                            }
                            self.fire_tf_hook(Some(idx), crate::tf::TfHookEvent::Mail, &name, false);
                        }
                    }
                }
                Err(error) => {
                    if before.as_ref().and_then(|b| b.error.as_ref()) != Some(error) {
                        let idx = self.current_world_index;
                        self.emit_client_text(idx, &format!("% {}: {}", name, error), false);
                    }
                }
            }
            self.tf_mail_files.insert(name, MailFile {
                unread: state.as_ref().is_ok_and(|u| *u),
                error: state.err(),
            });
        }
        self.tf_engine.mail_count = unread_count;
    }

    /// The rows between the output and the input area: TF's status area when a script has
    /// it (%status_height of them), else Clay's one-row bar - or none at all while a shell
    /// world with Hide Input owns every row (`console_hides_chrome`).
    pub(crate) fn separator_rows(&self) -> u16 {
        if self.console_hides_chrome() {
            return 0;
        }
        // The bar is the bottom pane's (`/split`), the only pane while not split.
        self.tf_status.get(&crate::rendering::console_bottom_world(self)).map_or(1, |view| view.rows.len() as u16)
    }

    /// TF's status area (`tf::status`), once a script has made it its own: evaluated for
    /// every world - at most every quarter second, or at once when its fields change -
    /// and sent to the clients when what a world shows changes; the console draws it
    /// from `tf_status`. When it stops being a script's, every interface goes back to
    /// Clay's own bar.
    /// Whether the console has something new to draw.
    pub(crate) fn refresh_tf_status(&mut self) -> bool {
        let mut changed = self.refresh_bar_texts();
        if !self.tf_engine.status.customized {
            if !self.tf_status.is_empty() {
                self.tf_status.clear();
                self.tf_status_at = None;
                self.ws_broadcast(WsMessage::TfStatus { world_index: 0, view: None });
                self.needs_output_redraw = true;
                changed = true;
            }
            return changed;
        }
        let now = std::time::Instant::now();
        if let Some((at, layout)) = &self.tf_status_at {
            if *layout == self.tf_engine.status && now.duration_since(*at) < std::time::Duration::from_millis(250) {
                return changed;
            }
        }
        self.tf_status_at = Some((now, self.tf_engine.status.clone()));
        self.sync_tf_world_info();
        for idx in 0..self.worlds.len() {
            let name = self.worlds[idx].name.clone();
            let view = crate::tf::status::evaluate(&mut self.tf_engine, Some(&name));
            if self.tf_status.get(&idx) != Some(&view) {
                self.tf_status.insert(idx, view.clone());
                self.ws_broadcast(WsMessage::TfStatus { world_index: idx, view: Some(view) });
                if idx == crate::rendering::console_bottom_world(self) {
                    self.needs_output_redraw = true;
                    changed = true;
                }
            }
        }
        let count = self.worlds.len();
        self.tf_status.retain(|idx, _| *idx < count);
        changed
    }

    /// `/sh` (`TfEffect::Shell`). On Clay's own console it gets the terminal, as in TF
    /// (the console loop runs it: `pending_terminal_ops`). Anywhere else - a web, GUI or
    /// remote-console client's command, a headless or -D Clay - there is no terminal to
    /// give: a command runs in the background and its output is shown when it is done
    /// (`AppEvent::TfShellDone`), and an interactive shell can't be had at all.
    fn start_tf_shell(&mut self, command: Option<String>, world_idx: usize, ctx: &TfEffectCtx) {
        // A Clay that may not start processes (a clay_multi user): the engine's own
        // /restrict refuses /sh first; this is the guard behind it.
        if !self.policy.processes {
            self.emit_tf_error(world_idx, "SH: restricted", ctx.daemon_mode);
            return;
        }
        if self.console_tui && !ctx.from_client {
            self.pending_terminal_ops.push_back(crate::TerminalOp::Shell { command, world_idx });
            return;
        }
        let Some(command) = command else {
            self.emit_tf_error(world_idx, "SH: an interactive shell needs Clay's own console; use /sh <command>", ctx.daemon_mode);
            return;
        };
        let mut cmd = shell_command(&command);
        if let Some(ref dir) = self.tf_engine.current_dir {
            cmd.current_dir(dir);
        }
        self.tf_engine.apply_child_env(&mut cmd);
        cmd.stdin(std::process::Stdio::null());
        let Some(tx) = self.tf_event_tx.clone() else {
            // No loop to report back to: run it now.
            let (output, status) = captured_shell_result(cmd.output());
            self.finish_tf_shell(world_idx, &output, status, ctx.daemon_mode);
            return;
        };
        let mut cmd = tokio::process::Command::from(cmd);
        cmd.kill_on_drop(true);
        tokio::spawn(async move {
            let (output, status) = captured_shell_result(cmd.output().await);
            let _ = tx.send(AppEvent::TfShellDone(world_idx, output, status)).await;
        });
    }

    /// A captured `/sh <command>` finished: show what it printed, and its exit status is
    /// `%?` (as /sh returns it in TF).
    pub(crate) fn finish_tf_shell(&mut self, world_idx: usize, output: &str, status: i32, daemon_mode: bool) {
        self.tf_engine.set_global("?", crate::tf::TfValue::Integer(status as i64));
        if self.worlds.is_empty() || output.is_empty() {
            return;
        }
        let idx = world_idx.min(self.worlds.len() - 1);
        self.emit_client_text(idx, output, daemon_mode);
    }

    /// Start a background `/quote ... !<command>`'s command for process `pid`
    /// (`App::start_quote`): what it prints comes back a read at a time as
    /// `AppEvent::TfQuoteOutput`, then `TfQuoteEnded`, and the quote runs at its own pace
    /// meanwhile. `Ok(Some(lines))`: there is no loop to report back to, so it ran to the
    /// end here. An error is TF's message.
    ///
    /// With `-i` (`shell.feed`) the command's standard input is a pipe a task of its own
    /// writes `world`'s lines to as they arrive (`feed_quotes`), a line and `\n` at a time;
    /// it stops when the command closes its input or the quote ends.
    pub(crate) fn start_quote_source(&mut self, pid: u32, shell: crate::tf::QuoteShell, world: Option<String>) -> Result<Option<Vec<String>>, String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let Some(tx) = self.tf_event_tx.clone() else {
            return shell.run_blocking(&self.tf_engine).map(|(lines, _status)| Some(lines));
        };
        let mut cmd = tokio::process::Command::from(shell.process(&self.tf_engine));
        cmd.kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| shell.spawn_error(&e))?;
        let feed = match (child.stdin.take(), world) {
            (Some(mut stdin), Some(world)) if shell.feed => {
                let (line_tx, mut line_rx) = tokio::sync::mpsc::channel::<String>(QUOTE_FEED_MAX);
                let writer = tokio::spawn(async move {
                    while let Some(mut line) = line_rx.recv().await {
                        line.push('\n');
                        if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                            break;
                        }
                    }
                });
                Some(QuoteFeed { world, tx: line_tx, writer: writer.abort_handle(), dropped: 0 })
            }
            _ => None,
        };
        let stdout = child.stdout.take();
        let task = tokio::spawn(async move {
            if let Some(mut out) = stdout {
                let mut pending = Vec::new();
                let mut chunk = vec![0u8; 8192];
                loop {
                    match out.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            pending.extend_from_slice(&chunk[..n]);
                            // One event per read, not per line: a build prints thousands.
                            let lines = take_quote_lines(&mut pending, false);
                            if !lines.is_empty() && tx.send(AppEvent::TfQuoteOutput(pid, lines)).await.is_err() {
                                return;
                            }
                        }
                    }
                }
                let lines = take_quote_lines(&mut pending, true);
                if !lines.is_empty() {
                    let _ = tx.send(AppEvent::TfQuoteOutput(pid, lines)).await;
                }
            }
            let _ = child.wait().await;
            let _ = tx.send(AppEvent::TfQuoteEnded(pid)).await;
        });
        self.quote_sources.insert(pid, QuoteSource { shell, task: task.abort_handle(), feed });
        Ok(None)
    }

    /// A complete line `world` received from the MUD (`process_server_data`, before its
    /// triggers, gags and `/substitute`), to every `/quote -i` command reading that world:
    /// without escape codes unless the quote said `-A`, never with a link mark. Nothing to
    /// do, and no cost, while no background quote's command runs. A command that isn't
    /// reading has the line dropped rather than holding Clay up; the first drop is logged.
    pub(crate) fn feed_quotes(&mut self, world: &str, line: &str) {
        if self.quote_sources.is_empty() {
            return;
        }
        for (pid, source) in self.quote_sources.iter_mut() {
            let Some(feed) = source.feed.as_mut().filter(|f| f.world.eq_ignore_ascii_case(world)) else { continue };
            let text = crate::linkmark::strip(line);
            let text = if source.shell.strip_ansi { crate::util::strip_ansi_codes(&text) } else { text.into_owned() };
            if let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) = feed.tx.try_send(text) {
                feed.dropped += 1;
                if feed.dropped == 1 {
                    crate::debug_log(true, &format!(
                        "QUOTE {pid}: its command isn't reading its input; {world}'s lines are dropped until it does"
                    ));
                }
            }
        }
    }

    /// Lines a background quote's command printed (`AppEvent::TfQuoteOutput`): they join
    /// its process, decorated, to be done at its pace. A quote that was /kill'ed loses its
    /// command here too, as TF's closed pipe ends it.
    pub(crate) fn quote_source_output(&mut self, pid: u32, lines: Vec<String>) {
        if !self.quote_sources.contains_key(&pid) {
            return;
        }
        let alive = self.tf_engine.processes.iter().any(|p| p.id == pid && p.kind == crate::tf::ProcessKind::Quote);
        if !alive {
            self.quote_sources.remove(&pid);
            return;
        }
        let shell = &self.quote_sources[&pid].shell;
        if let Some(p) = self.tf_engine.processes.iter_mut().find(|p| p.id == pid) {
            if p.lines.is_empty() {
                // It was waiting, not running: an interval quote doesn't make up for the
                // runs it had nothing for by doing them all now.
                p.next_run = p.next_run.max(std::time::Instant::now());
            }
            p.lines.extend(lines.iter().map(|line| shell.decorate(line)));
        }
    }

    /// A background quote's command ended (`AppEvent::TfQuoteEnded`): the quote ends
    /// once its lines are done - now, if none are left.
    pub(crate) fn quote_source_ended(&mut self, pid: u32) {
        if self.quote_sources.remove(&pid).is_none() {
            return;
        }
        self.tf_engine.processes.retain(|p| !(p.id == pid && p.kind == crate::tf::ProcessKind::Quote && p.lines.is_empty()));
        // The rest of its lines are all here now: /ps counts them.
        if let Some(p) = self.tf_engine.processes.iter_mut().find(|p| p.id == pid) {
            p.source_open = false;
        }
    }

    /// Stop the command of every background quote that is gone (`/kill`), as TF's closed
    /// pipe ends it - at once, not at its next output, which may never come. Each loop
    /// calls it where it arms the process timer.
    pub(crate) fn drop_killed_quote_sources(&mut self) {
        if self.quote_sources.is_empty() {
            return;
        }
        let processes = &self.tf_engine.processes;
        self.quote_sources.retain(|pid, _| processes.iter().any(|p| p.id == *pid));
    }

    /// A quote with no lines left whose command is still running: it waits, and is
    /// neither due nor done.
    fn quote_waiting(&self, p: &crate::tf::TfProcess) -> bool {
        p.kind == crate::tf::ProcessKind::Quote && p.lines.is_empty() && self.quote_sources.contains_key(&p.id)
    }

    /// Run every process that is due, once: a /repeat's body as a macro body, a /quote's
    /// next line (or all of them, for a quote with no interval). With %lpquote on, none
    /// runs on its timer - they all wait for prompts (`run_prompt_processes`). Returns
    /// what each run did, with the world it ran for, for the host loop to apply.
    /// Processes that are done are removed.
    pub(crate) fn tick_tf_processes(&mut self, now: std::time::Instant, daemon_mode: bool) -> Vec<(TfEffectCtx, Vec<TfEffect>)> {
        if self.tf_lpquote() {
            return Vec::new();
        }
        // Ids, not indices: a body can /kill or start processes while this runs.
        let due: Vec<u32> = self.tf_engine.processes.iter()
            .filter(|p| !p.on_prompt && p.next_run <= now && !self.quote_waiting(p))
            .map(|p| p.id)
            .collect();
        self.run_tf_processes(&due, false, daemon_mode)
    }

    /// A prompt arrived from `world_idx`: run, once, each process waiting for one - those
    /// started with -P, or all of them while %lpquote is on - unless it belongs to another
    /// world (`/help processes`). Returns what they did, as `tick_tf_processes` does.
    pub(crate) fn run_prompt_processes(&mut self, world_idx: usize, daemon_mode: bool) -> Vec<(TfEffectCtx, Vec<TfEffect>)> {
        let lpquote = self.tf_lpquote();
        let Some(name) = self.worlds.get(world_idx).map(|w| w.name.clone()) else { return Vec::new() };
        let due: Vec<u32> = self.tf_engine.processes.iter()
            .filter(|p| (p.on_prompt || lpquote) && !self.quote_waiting(p))
            .filter(|p| p.world.as_deref().is_none_or(|w| w.is_empty() || w.eq_ignore_ascii_case(&name)))
            .map(|p| p.id)
            .collect();
        self.run_tf_processes(&due, true, daemon_mode)
    }

    fn tf_lpquote(&self) -> bool {
        self.tf_engine.get_var("lpquote").is_some_and(crate::tf::special_vars::flag_is_on)
    }

    fn run_tf_processes(&mut self, ids: &[u32], on_prompt: bool, daemon_mode: bool) -> Vec<(TfEffectCtx, Vec<TfEffect>)> {
        let mut runs = Vec::new();
        for &id in ids {
            let Some(i) = self.tf_engine.processes.iter().position(|p| p.id == id) else { continue };
            let world_idx = match self.tf_engine.processes[i].world.clone() {
                Some(name) if !name.is_empty() => self.find_world_index(&name).unwrap_or(self.current_world_index),
                _ => self.current_world_index,
            };
            let p = &mut self.tf_engine.processes[i];
            if !on_prompt {
                p.next_run += p.interval;
            }
            if let Some(rem) = p.remaining.as_mut() {
                *rem = rem.saturating_sub(1);
            }
            let effects = match p.kind {
                crate::tf::ProcessKind::Quote => {
                    // Text a /quote generates is never expanded (`/help processes`).
                    let take = if p.interval.is_zero() && !p.on_prompt && !on_prompt { p.lines.len() } else { 1 };
                    let lines: Vec<String> = p.lines.drain(..take.min(p.lines.len())).collect();
                    vec![TfEffect::Quote(crate::tf::effects::QuoteRequest {
                        lines,
                        disposition: p.disposition,
                        world: p.world.clone(),
                        timing: crate::tf::QuoteTiming::Sync,
                        recall_opts: None,
                        strip_ansi: false,
                        pid: None,
                        label: String::new(),
                        shell: None,
                    })]
                }
                crate::tf::ProcessKind::Repeat => {
                    let command = p.command.clone();
                    self.sync_tf_world_info();
                    let world_name = self.worlds.get(world_idx).map(|w| w.name.clone());
                    self.tf_engine.with_context_world(world_name.as_deref(), |engine| engine.run_body(&command))
                }
            };
            runs.push((TfEffectCtx::for_world(world_idx, daemon_mode), effects));
        }
        // A quote is done when its lines are, unless its command is still printing more.
        let sources = &self.quote_sources;
        self.tf_engine.processes.retain(|p| {
            p.remaining != Some(0)
                && !(p.kind == crate::tf::ProcessKind::Quote && p.lines.is_empty() && !sources.contains_key(&p.id))
        });
        runs
    }

    /// When the next timed process is due, if any (for arming the loop's timer).
    pub(crate) fn next_tf_process_due(&self) -> Option<std::time::Instant> {
        if self.tf_lpquote() {
            return None;
        }
        // Not a quote waiting on its command: its next_run passes while it waits, and the
        // loop would spin on it.
        self.tf_engine.processes.iter()
            .filter(|p| !p.on_prompt && !self.quote_waiting(p))
            .map(|p| p.next_run)
            .min()
    }

    /// `addworld()`: create or update a world and save.
    /// The name of an unknown command, if `cmd` - a Clay command that came out of TF -
    /// names nothing Clay can run: not a Clay command, and no action by that name for
    /// `world_idx`. It must not go back to TF, which has already passed on it.
    pub(crate) fn unknown_tf_clay_command(&self, cmd: &str, world_idx: usize) -> Option<String> {
        if let Command::ActionCommand { name, .. } = crate::parse_command(cmd) {
            let world_name = self.worlds.get(world_idx).map(|w| w.name.as_str()).unwrap_or("");
            if crate::actions::find_invocable_action(&self.settings.actions, &name, world_name).is_none() {
                return Some(name.trim_start_matches('/').to_string());
            }
        }
        None
    }

    /// NOMACRO hook, then "Unknown command" - TF-style with the file and line when the
    /// command came from a file being loaded (`at`).
    pub(crate) fn report_unknown_tf_command(&mut self, name: &str, at: Option<&str>, ctx: &TfEffectCtx) {
        if self.worlds.is_empty() {
            return;
        }
        let world_idx = ctx.world_idx.min(self.worlds.len() - 1);
        self.fire_tf_hook(Some(world_idx), crate::tf::TfHookEvent::Nomacro, name, ctx.daemon_mode);
        let name = name.trim_start_matches('/');
        let text = match at {
            Some(at) => format!("% {}: Unknown command: /{}", at, name),
            None => format!("Unknown command: /{}", name),
        };
        self.emit_client_text(world_idx, &text, ctx.daemon_mode);
    }

    /// Master console answering a WebSocket client: apply effects, running each Clay
    /// command through this client's own command path. Only one async follow-up can be
    /// returned to the caller; a further connect is queued as a `ConnectWorldRequest`.
    pub(crate) fn run_tf_effects_client(&mut self, client_id: u64, effects: Vec<TfEffect>, ctx: TfEffectCtx, event_tx: &mpsc::Sender<AppEvent>) -> WsAsyncAction {
        let ctx = TfEffectCtx { from_client: true, ..ctx };
        let mut queue: VecDeque<TfEffect> = effects.into();
        let mut first_action = WsAsyncAction::Done;
        while let Some((cmd, at)) = self.apply_tf_effects_until_clay(&mut queue, &ctx) {
            if let Some(name) = self.unknown_tf_clay_command(&cmd, ctx.world_idx) {
                self.report_unknown_tf_command(&name, at.as_deref(), &ctx);
                continue;
            }
            let action = self.handle_ws_send_command_impl(client_id, ctx.world_idx, &cmd, event_tx);
            match action {
                WsAsyncAction::Done => {}
                other if matches!(first_action, WsAsyncAction::Done) => first_action = other,
                WsAsyncAction::Connect { world_index, .. } => {
                    let _ = event_tx.try_send(AppEvent::ConnectWorldRequest(world_index, String::new()));
                }
                _ => {}
            }
        }
        first_action
    }
}

/// Interactive console: apply effects, running Clay commands with `handle_command`.
/// Returns true when a command asked to quit.
///
/// A trigger's or hook's command runs with its own world as the current one (a `/send`
/// with no `-w` goes there), as it always has; the console's previous world comes back
/// afterwards unless the command itself switched worlds.
pub(crate) async fn run_tf_effects_console(app: &mut App, effects: Vec<TfEffect>, ctx: TfEffectCtx, event_tx: &mpsc::Sender<AppEvent>) -> bool {
    let mut queue: VecDeque<TfEffect> = effects.into();
    run_tf_queue_console(app, &mut queue, ctx, event_tx).await
}

async fn run_tf_queue_console(app: &mut App, queue: &mut VecDeque<TfEffect>, ctx: TfEffectCtx, event_tx: &mpsc::Sender<AppEvent>) -> bool {
    while let Some((cmd, at)) = app.apply_tf_effects_until_clay(queue, &ctx) {
        if let Some(name) = app.unknown_tf_clay_command(&cmd, ctx.world_idx) {
            app.report_unknown_tf_command(&name, at.as_deref(), &ctx);
            continue;
        }
        let saved = app.current_world_index;
        let swap = !ctx.typed_at_console && ctx.world_idx < app.worlds.len() && ctx.world_idx != saved;
        if swap {
            app.current_world_index = ctx.world_idx;
        }
        let quit = Box::pin(crate::commands::handle_command(&cmd, app, event_tx.clone())).await;
        if swap && app.current_world_index == ctx.world_idx && saved < app.worlds.len() {
            app.current_world_index = saved;
        }
        if quit {
            return true;
        }
    }
    false
}

/// Console: run one line typed at the input area through TF, the way TF processes typed
/// lines (by `%sub`, see `TfEngine::run_typed`), and apply what it did. Returns true
/// when it asked to quit.
pub(crate) async fn run_tf_line_console(app: &mut App, line: &str, event_tx: &mpsc::Sender<AppEvent>) -> bool {
    let world_idx = app.current_world_index;
    let effects = app.run_typed_tf_in_world(world_idx, line);
    let ctx = TfEffectCtx::typed(world_idx);
    run_tf_effects_console(app, effects, ctx, event_tx).await
}

/// Console: run a key binding's command as a macro body (see `run_tf_body_in_world`).
pub(crate) async fn run_tf_binding_console(app: &mut App, body: &str, event_tx: &mpsc::Sender<AppEvent>) -> bool {
    let world_idx = app.current_world_index;
    let effects = app.run_tf_body_in_world(world_idx, body);
    let ctx = TfEffectCtx::for_world(world_idx, false);
    run_tf_effects_console(app, effects, ctx, event_tx).await
}

/// `sh -c <command>` with standard error joined to standard output, in order (as TF's
/// captured output has it); `cmd /C` on Windows.
fn shell_command(command: &str) -> std::process::Command {
    #[cfg(unix)]
    {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg("-c").arg(format!("exec 2>&1\n{}", command));
        cmd
    }
    #[cfg(not(unix))]
    {
        let mut cmd = std::process::Command::new("cmd");
        cmd.arg("/C").arg(command);
        cmd
    }
}

/// The text and exit status of a captured `/sh` (-1 if it didn't exit normally).
fn captured_shell_result(result: std::io::Result<std::process::Output>) -> (String, i32) {
    match result {
        Ok(output) => {
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            (text, output.status.code().unwrap_or(-1))
        }
        Err(e) => (format!("% SH: {}", e), -1),
    }
}

/// Console: run what synchronous code left for the event loop.
pub(crate) async fn drain_deferred_tf_console(app: &mut App, event_tx: &mpsc::Sender<AppEvent>) -> bool {
    if let Some((columns, lines)) = app.tf_resize.take() {
        app.fire_tf_hook(None, crate::tf::TfHookEvent::Resize, &format!("{} {}", columns, lines), false);
    }
    app.apply_stray_tf_effects(false);
    while let Some((ctx, mut queue)) = app.deferred_tf.pop_front() {
        if run_tf_queue_console(app, &mut queue, ctx, event_tx).await {
            return true;
        }
    }
    app.reap_temporary_worlds();
    false
}

/// Headless/GUI master and `-D`: apply effects, running Clay commands through the
/// daemon's client command path on behalf of `client_id` (0 = no particular client).
pub(crate) async fn run_tf_effects_daemon(app: &mut App, client_id: u64, effects: Vec<TfEffect>, ctx: TfEffectCtx, event_tx: &mpsc::Sender<AppEvent>) {
    let mut queue: VecDeque<TfEffect> = effects.into();
    run_tf_queue_daemon(app, client_id, &mut queue, ctx, event_tx).await;
}

async fn run_tf_queue_daemon(app: &mut App, client_id: u64, queue: &mut VecDeque<TfEffect>, ctx: TfEffectCtx, event_tx: &mpsc::Sender<AppEvent>) {
    while let Some((cmd, at)) = app.apply_tf_effects_until_clay(queue, &ctx) {
        if let Some(name) = app.unknown_tf_clay_command(&cmd, ctx.world_idx) {
            app.report_unknown_tf_command(&name, at.as_deref(), &ctx);
            continue;
        }
        // No particular client (a trigger, hook or timer): /notify and /say go to every
        // client, not just the one the daemon path would answer.
        if client_id == 0 && app.handle_triggered_notify_or_say(crate::parse_command(&cmd), ctx.world_idx) {
            continue;
        }
        Box::pin(crate::daemon::handle_daemon_ws_message_impl(
            app, client_id, WsMessage::SendCommand { world_index: ctx.world_idx, command: cmd }, event_tx,
        )).await;
    }
}

/// Headless/GUI master and `-D`: run what synchronous code left for the event loop.
pub(crate) async fn drain_deferred_tf_daemon(app: &mut App, event_tx: &mpsc::Sender<AppEvent>) {
    app.apply_stray_tf_effects(true);
    while let Some((ctx, mut queue)) = app.deferred_tf.pop_front() {
        run_tf_queue_daemon(app, 0, &mut queue, ctx, event_tx).await;
    }
    app.reap_temporary_worlds();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::World;

    fn app_with_world() -> App {
        let mut app = App::new();
        app.worlds.clear();
        app.worlds.push(World::new("Test"));
        app.current_world_index = 0;
        app
    }

    fn texts(app: &App) -> Vec<String> {
        app.worlds[0].output_lines.iter().map(|l| l.text.clone()).collect()
    }

    /// A due process runs once, as a macro body (split on %;), and is advanced; one that
    /// is not due yet stays put.
    #[test]
    fn test_tick_runs_due_processes_as_macro_bodies() {
        let mut app = app_with_world();
        let now = std::time::Instant::now();
        let make = |id: u32, command: &str, next_run: std::time::Instant| crate::tf::TfProcess {
            id,
            command: command.to_string(),
            interval: std::time::Duration::from_millis(500),
            count: Some(2),
            remaining: Some(2),
            next_run,
            world: None,
            synchronous: false,
            on_prompt: false,
            priority: 0,
            kind: crate::tf::ProcessKind::Repeat,
            interval_given: true,
            lines: Default::default(),
            disposition: Default::default(),
            name: None,
            quiet: false,
            source_open: false,
        };
        app.register_repeat_process(make(1, "/echo a%; /echo b", now));
        app.register_repeat_process(make(2, "/echo later", now + std::time::Duration::from_secs(60)));

        let runs = app.tick_tf_processes(now, false);
        assert_eq!(runs.len(), 1);
        let (_, effects) = &runs[0];
        let outputs: Vec<&str> = effects.iter().filter_map(|e| match e {
            TfEffect::Output { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(outputs, vec!["a", "b"]);
        let p = app.tf_engine.processes.iter().find(|p| p.id == 1).unwrap();
        assert_eq!(p.remaining, Some(1));
        assert_eq!(p.next_run, now + std::time::Duration::from_millis(500));
        assert_eq!(app.next_tf_process_due(), Some(now + std::time::Duration::from_millis(500)));

        // The second run uses up the count and removes the process.
        let _ = app.tick_tf_processes(now + std::time::Duration::from_millis(500), false);
        assert!(app.tf_engine.processes.iter().all(|p| p.id != 1));
    }

    /// `/ps -c` changes the runs a live /repeat has left, and the process loop honours it: a
    /// repeat set to 1 runs once more and ends; one set to 0 ends without running.
    #[test]
    fn test_ps_c_count_is_what_the_process_loop_runs() {
        let mut app = app_with_world();
        let now = std::time::Instant::now();
        let make = |id: u32, command: &str| crate::tf::TfProcess {
            id,
            command: command.to_string(),
            interval: std::time::Duration::from_millis(500),
            count: Some(5),
            remaining: Some(5),
            next_run: now,
            world: None,
            synchronous: false,
            on_prompt: false,
            priority: 0,
            kind: crate::tf::ProcessKind::Repeat,
            interval_given: true,
            lines: Default::default(),
            disposition: Default::default(),
            name: None,
            quiet: false,
            source_open: false,
        };
        app.register_repeat_process(make(1, "/echo one"));
        app.register_repeat_process(make(2, "/echo two"));
        assert!(matches!(app.tf_engine.execute("/ps -c-4 1"), crate::tf::TfCommandResult::Success(None)));
        assert!(matches!(app.tf_engine.execute("/ps -c0 2"), crate::tf::TfCommandResult::Success(None)));
        assert!(app.tf_engine.processes.iter().all(|p| p.id != 2), "set to 0: ended at once");

        let runs = app.tick_tf_processes(now, false);
        let outputs: Vec<&str> = runs.iter().flat_map(|(_, effects)| effects.iter()).filter_map(|e| match e {
            TfEffect::Output { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(outputs, vec!["one"]);
        assert!(app.tf_engine.processes.is_empty(), "its last run ended it");
    }

    /// `/ps -<time>` (user request 2026-12-21) on a live /quote from a file: the process
    /// loop sends its next line at the new pace - none before it is due, one when it is, the
    /// next a new interval later - and /ps counts the lines left (9 of 10, then 8).
    #[test]
    fn test_ps_time_is_what_the_process_loop_runs() {
        let mut app = app_with_world();
        let file = std::env::temp_dir().join(format!("clay-ps-time-{}.txt", std::process::id()));
        std::fs::write(&file, (1..=10).map(|i| format!("/echo line {i}\n")).collect::<String>()).unwrap();
        let effects = app.run_typed_tf_in_world(0, &format!("/quote -30 -dexec '{}", file.display()));
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        let _ = std::fs::remove_file(&file);
        let pid = app.tf_engine.processes[0].id;
        let lines_out = |runs: Vec<(TfEffectCtx, Vec<TfEffect>)>| runs.into_iter().flat_map(|(_, e)| e).filter(|e| matches!(e, TfEffect::Quote(_))).count();
        let count = |app: &mut App| match app.tf_engine.execute(&format!("/ps {pid}")) {
            crate::tf::TfCommandResult::Success(Some(table)) => table.lines().nth(1).unwrap()[37..42].trim().to_string(),
            other => panic!("expected the quote's row, got {other:?}"),
        };
        assert_eq!(count(&mut app), "10", "all its lines are left");

        // From every 30 s to every 2 s: the first line, due 2 s after the start, not 30.
        assert!(matches!(app.tf_engine.execute(&format!("/ps -2 {pid}")), crate::tf::TfCommandResult::Success(None)));
        let now = std::time::Instant::now();
        assert_eq!(lines_out(app.tick_tf_processes(now, false)), 0, "not due yet");
        let due = now + std::time::Duration::from_millis(2100);
        assert_eq!(lines_out(app.tick_tf_processes(due, false)), 1, "due at the new time");
        assert_eq!(count(&mut app), "9");
        assert_eq!(lines_out(app.tick_tf_processes(due + std::time::Duration::from_millis(1000), false)), 0, "the next 2 s later, not at once");
        assert_eq!(lines_out(app.tick_tf_processes(due + std::time::Duration::from_millis(2000), false)), 1);
        assert_eq!(count(&mut app), "8");
    }

    /// /ps's COUNT for a `!command` quote: blank while the command may print more, its lines
    /// left once the command has ended (`TfProcess::source_open`).
    #[tokio::test]
    async fn ps_counts_a_command_quotes_lines_once_its_command_has_ended() {
        let mut app = app_with_world();
        let (event_tx, mut event_rx) = mpsc::channel::<AppEvent>(16);
        app.tf_event_tx = Some(event_tx);
        let effects = app.tf_engine.run_typed("/quote -60 -decho !sleep 1; printf 'x\\ny\\nz\\n'");
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        let pid = app.tf_engine.processes[0].id;
        let count = |app: &mut App| match app.tf_engine.execute(&format!("/ps {pid}")) {
            crate::tf::TfCommandResult::Success(Some(table)) => table.lines().nth(1).unwrap()[37..42].trim().to_string(),
            other => panic!("expected the quote's row, got {other:?}"),
        };
        assert!(app.tf_engine.processes[0].source_open);
        assert_eq!(count(&mut app), "", "not known while the command runs");
        follow_quote_source(&mut app, &mut event_rx, std::time::Duration::from_secs(20)).await;
        assert!(!app.tf_engine.processes[0].source_open);
        assert_eq!(count(&mut app), "3", "all its lines are here");
    }

    /// A typed `/repeat` says it started; `/repeat -q` (Clay's own, user request 2026-12-16)
    /// starts just the same, saying nothing.
    #[test]
    fn test_a_quiet_repeat_starts_without_its_notice() {
        let mut app = app_with_world();
        for line in ["/repeat -30 2 /echo loud", "/repeat -q -i quiet -30 2 /echo quiet"] {
            let effects = app.run_typed_tf_in_world(0, line);
            app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        }
        assert_eq!(app.tf_engine.processes.len(), 2, "both started");
        let notices: Vec<String> = texts(&app).into_iter().filter(|t| t.contains("% Process")).collect();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("/echo loud"), "{notices:?}");
    }

    /// Synchronous code applies output at once and leaves everything from the first Clay
    /// command on for the event loop, in order.
    #[test]
    fn test_apply_now_defers_from_the_first_clay_command() {
        let mut app = app_with_world();
        let effects = vec![
            TfEffect::Output { text: "first".into(), attrs: String::new(), world: None, plain: None },
            TfEffect::clay("/tag"),
            TfEffect::Output { text: "second".into(), attrs: String::new(), world: None, plain: None },
        ];
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert!(texts(&app).iter().any(|t| t == "first"));
        assert!(!texts(&app).iter().any(|t| t == "second"));
        assert_eq!(app.deferred_tf.len(), 1);
        assert_eq!(app.deferred_tf[0].1.len(), 2);
    }

    /// A Clay command from TF that names nothing Clay knows is reported, never handed
    /// back to TF.
    #[test]
    fn test_unknown_clay_command_from_tf_is_detected() {
        let app = app_with_world();
        assert_eq!(app.unknown_tf_clay_command("/zzz_nothing x", 0), Some("zzz_nothing".to_string()));
        assert_eq!(app.unknown_tf_clay_command("/tag", 0), None);
        assert_eq!(app.unknown_tf_clay_command("/worlds", 0), None);
    }

    /// The console applies a macro's effects in order, runs its Clay commands, and
    /// reports an unknown one without looping back into TF.
    #[tokio::test]
    async fn test_console_runs_effects_in_order() {
        let mut app = app_with_world();
        let (event_tx, _event_rx) = mpsc::channel::<AppEvent>(16);
        let show_tags_before = app.show_tags;
        app.tf_engine.execute("/def m = /echo before%; /tag%; /zzz_nothing%; /echo after");
        let quit = run_tf_line_console(&mut app, "/m", &event_tx).await;
        assert!(!quit);
        assert_ne!(app.show_tags, show_tags_before, "/tag must have run");
        let t = texts(&app);
        let pos = |needle: &str| t.iter().position(|l| l.contains(needle));
        let (before, unknown, after) = (pos("before"), pos("Unknown command: /zzz_nothing"), pos("after"));
        assert!(before.is_some() && unknown.is_some() && after.is_some(), "{t:?}");
        assert!(before < unknown && unknown < after, "{t:?}");
    }

    fn connect_requests(effects: &[TfEffect]) -> Vec<crate::tf::effects::ConnectRequest> {
        effects.iter().filter_map(|e| match e {
            TfEffect::Connect(req) => Some(req.clone()),
            _ => None,
        }).collect()
    }

    /// /connect's options and arguments, and TF's foreground rule: typed, it comes to the
    /// foreground; from a hook running for a background world, it doesn't (-f overrides).
    #[test]
    fn test_connect_parses_options_and_picks_foreground() {
        let mut app = app_with_world();
        app.worlds.push(World::new("Other"));
        let typed = app.run_typed_tf_in_world(0, "/connect -lqx Other");
        assert_eq!(connect_requests(&typed), vec![crate::tf::effects::ConnectRequest {
            world: Some("Other".into()), no_login: true, quiet: true, ssl: true, ..Default::default()
        }]);
        let addr = app.run_typed_tf_in_world(0, "/connect -b mud.example.com 4000");
        assert_eq!(connect_requests(&addr)[0].host_port, Some(("mud.example.com".into(), "4000".into())));
        assert!(connect_requests(&addr)[0].background);
        // A DISCONNECT-style hook running for Other (a background world) reconnects it in
        // the background - unless -f.
        app.sync_tf_world_info();
        let bg = app.tf_engine.with_context_world(Some("Other"), |e| e.run_body("/connect Other"));
        assert!(connect_requests(&bg)[0].background);
        let fg = app.tf_engine.with_context_world(Some("Other"), |e| e.run_body("/connect -f Other"));
        assert!(!connect_requests(&fg)[0].background);
        let mine = app.tf_engine.with_context_world(Some("Test"), |e| e.run_body("/connect Other"));
        assert!(!connect_requests(&mine)[0].background, "a hook for the foreground world is in the foreground");
    }

    /// The App turns /connect into the /worlds command that connects the world, with TF's
    /// errors for a world that doesn't exist or is already open.
    #[test]
    fn test_prepare_tf_connect() {
        use crate::tf::effects::ConnectRequest;
        let mut app = app_with_world();
        app.worlds[0].settings.hostname = "localhost".into();
        app.worlds[0].settings.port = "4000".into();
        app.worlds.push(World::new("Second"));
        app.worlds[1].settings.hostname = "localhost".into();
        app.worlds[1].settings.port = "4001".into();

        let req = |world: Option<&str>| ConnectRequest { world: world.map(str::to_string), ..Default::default() };
        assert_eq!(app.prepare_tf_connect(req(Some("second"))), Ok(Some("/worlds Second".to_string())));
        assert_eq!(app.prepare_tf_connect(req(None)), Ok(Some("/worlds Test".to_string())), "the first defined world");
        assert_eq!(app.prepare_tf_connect(req(Some("nosuch"))), Err("CONNECT: nosuch: no such world".to_string()));
        app.worlds[1].connected = true;
        assert_eq!(app.prepare_tf_connect(req(Some("Second"))), Err("CONNECT: socket to Second already exists".to_string()));
        let flags = ConnectRequest { world: Some("Test".into()), no_login: true, background: true, quiet: true, ssl: true, ..Default::default() };
        assert_eq!(app.prepare_tf_connect(flags), Ok(Some("/worlds -b -l Test".to_string())));
        assert!(app.worlds[0].quiet_login && app.worlds[0].force_ssl_once);

        // A world with no address ("connectionless"): just brought to the foreground.
        app.worlds.push(World::new("Window"));
        assert_eq!(app.prepare_tf_connect(req(Some("Window"))), Ok(Some("/worlds Window".to_string())));
        let bg = ConnectRequest { world: Some("Window".into()), background: true, ..Default::default() };
        assert_eq!(app.prepare_tf_connect(bg), Ok(None));

        let mut empty = App::new();
        empty.worlds.clear();
        empty.worlds.push(World::new("placeholder"));
        empty.worlds[0].is_initial_world = true;
        assert_eq!(empty.prepare_tf_connect(req(None)), Err("CONNECT: default world: no such world".to_string()));
    }

    /// /connect <host> <port> makes a temporary "(unnamed<N>)" world: never saved, kept
    /// while connecting, connected or in the foreground, removed once none of those.
    #[test]
    fn test_temporary_world_lifecycle() {
        use crate::tf::effects::ConnectRequest;
        let mut app = app_with_world();
        let req = ConnectRequest { host_port: Some(("127.0.0.1".into(), "4000".into())), background: true, ..Default::default() };
        assert_eq!(app.prepare_tf_connect(req.clone()), Ok(Some("/worlds -b (unnamed1)".to_string())));
        assert_eq!(app.prepare_tf_connect(req), Ok(Some("/worlds -b (unnamed2)".to_string())));
        assert!(app.worlds[1].is_temporary && app.worlds[2].is_temporary);

        let saved = crate::persistence::serialize_settings_for_export(&app);
        assert!(!saved.contains("unnamed"), "a temporary world is never saved");

        app.reap_temporary_worlds();
        assert_eq!(app.worlds.len(), 3, "still connecting");
        app.worlds[1].temp_connect_started = None;
        app.worlds[2].temp_connect_started = None;
        app.worlds[2].connected = true;
        app.current_world_index = 0;
        app.reap_temporary_worlds();
        assert_eq!(app.worlds.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), vec!["Test", "(unnamed2)"]);
        // Disconnected but in the foreground: kept until left.
        app.worlds[1].connected = false;
        app.current_world_index = 1;
        app.reap_temporary_worlds();
        assert_eq!(app.worlds.len(), 2);
        app.current_world_index = 0;
        app.reap_temporary_worlds();
        assert_eq!(app.worlds.len(), 1);
    }

    /// stdlib.tf's flag commands and `/set <name>`, checked against real tf.
    #[test]
    fn test_flag_commands_and_set_display() {
        let mut engine = crate::tf::TfEngine::new();
        let shown = |engine: &mut crate::tf::TfEngine, line: &str| -> Vec<String> {
            engine.run(line).into_iter().filter_map(|e| match e {
                TfEffect::Output { text, .. } => Some(text),
                TfEffect::Error { msg, .. } => Some(format!("error: {}", msg)),
                _ => None,
            }).collect()
        };
        assert!(shown(&mut engine, "/login off").is_empty());
        assert_eq!(shown(&mut engine, "/login"), vec!["% login=off"]);
        assert!(shown(&mut engine, "/login on").is_empty());
        assert!(shown(&mut engine, "/nologin").is_empty());
        assert_eq!(engine.get_var("login").map(|v| v.to_string_value()).as_deref(), Some("off"));
        assert_eq!(shown(&mut engine, "/set nosuchvar"), vec!["% nosuchvar not set globally"]);
        assert_eq!(shown(&mut engine, "/login maybe"), vec!["error: Invalid login value \"maybe\".  Valid values are: off (0), on (1)"]);
        assert_eq!(shown(&mut engine, "/kecho >> "), vec!["% kprefix=>>"]);
        assert_eq!(engine.get_var("kecho").map(|v| v.to_string_value()).as_deref(), Some("on"));
        assert!(shown(&mut engine, "/kecho off").is_empty());
        assert!(shown(&mut engine, "/isize 4").is_empty());
        assert_eq!(engine.get_var("isize").map(|v| v.to_string_value()).as_deref(), Some("4"));
    }

    /// %hook off silences every hook; %kecho shows what is typed, behind %kprefix; %lp
    /// makes every MUD world take a silent partial line as its prompt after %prompt_wait.
    #[test]
    fn test_hook_kecho_and_lp_flags() {
        let mut app = app_with_world();
        app.tf_engine.execute("/def -hCONNECT onconn = /echo HOOKED");
        app.tf_engine.execute("/set hook=off");
        app.fire_tf_hook(Some(0), crate::tf::TfHookEvent::Connect, "Test", false);
        assert!(!texts(&app).iter().any(|t| t == "HOOKED"));
        app.tf_engine.execute("/set hook=on");
        app.fire_tf_hook(Some(0), crate::tf::TfHookEvent::Connect, "Test", false);
        assert!(texts(&app).iter().any(|t| t == "HOOKED"));

        app.tf_engine.execute("/set kecho=on");
        app.tf_engine.execute("/set kprefix=>> ");
        // (Never within the login window after a connect, where a password is typed.)
        app.worlds[0].login_capture_guard = 0;
        let (event_tx, _event_rx) = mpsc::channel::<AppEvent>(16);
        let _ = app.handle_ws_send_command_impl(1, 0, "look", &event_tx);
        assert!(texts(&app).iter().any(|t| t == ">> look"), "{:?}", texts(&app));

        assert_eq!(app.timed_prompt_wait(&app.worlds[0]), None, "a plain MUD world doesn't infer prompts");
        app.tf_engine.execute("/set lp=on");
        assert_eq!(app.timed_prompt_wait(&app.worlds[0]), Some(std::time::Duration::from_millis(250)));
        app.tf_engine.execute("/set prompt_wait=1.5");
        assert_eq!(app.timed_prompt_wait(&app.worlds[0]), Some(std::time::Duration::from_millis(1500)));
    }

    /// TF's DISCONNECT hook gets real tf's arguments - the world alone when the server
    /// closed the connection, "<world> recv <error>" after a failed read - and Clay's
    /// message goes out as server text, unless the hook is gagged, which hides
    /// "Disconnected." too. A stale connection (replaced by /dc or a reconnect) says nothing.
    #[test]
    fn test_disconnect_hook_reason_and_gag() {
        use crate::telnet_reader::CloseReason;
        let mut app = app_with_world();
        app.worlds[0].connected = true;
        app.worlds[0].connection_id = 7;
        app.tf_engine.execute("/def -hDISCONNECT ondc = /echo HOOK-DISCONNECT=[%*]");
        let reset = CloseReason::ReadError("Connection reset by peer".to_string());
        match app.close_notice(app.key_of("Test"), 7, &reset) {
            Some(AppEvent::ServerData(name, bytes)) => {
                assert_eq!(name, app.key_of("Test"));
                assert_eq!(bytes, b"Read error: Connection reset by peer\n");
            }
            _ => panic!("expected the close message as server text"),
        }
        assert!(app.close_notice(app.key_of("Test"), 6, &reset).is_none(), "a stale connection says nothing");
        // A partial line held for its trigger check is completed first.
        app.worlds[0].trigger_partial_line = "half a line".to_string();
        match app.close_notice(app.key_of("Test"), 7, &CloseReason::ByServer) {
            Some(AppEvent::ServerData(_, bytes)) => assert_eq!(bytes, b"\nConnection closed by server.\n"),
            _ => panic!("expected the close message"),
        }
        app.worlds[0].trigger_partial_line.clear();
        app.handle_disconnected(0, &reset);
        let t = texts(&app);
        assert!(t.iter().any(|t| t == "HOOK-DISCONNECT=[Test recv Connection reset by peer]"), "{:?}", t);
        assert!(t.iter().any(|t| t == "Disconnected."), "{:?}", t);

        // A server close: the world alone. A gagged hook hides both of Clay's messages.
        let mut app = app_with_world();
        app.worlds[0].connected = true;
        app.tf_engine.execute("/def -ag -hDISCONNECT ondc = /echo GAGGED-HOOK=[%*]");
        let id = app.worlds[0].connection_id;
        assert!(app.close_notice(app.key_of("Test"), id, &CloseReason::ByServer).is_none(), "gagged: no message");
        app.handle_disconnected(0, &CloseReason::ByServer);
        let t = texts(&app);
        assert!(t.iter().any(|t| t == "GAGGED-HOOK=[Test]"), "{:?}", t);
        assert!(!t.iter().any(|t| t == "Disconnected."), "{:?}", t);
    }

    /// A world-restricted (-w) hook is judged against the world the event is about, not
    /// the one in the foreground: a background world's gagged DISCONNECT hides its message.
    #[test]
    fn test_hook_gag_follows_the_event_world() {
        use crate::telnet_reader::CloseReason;
        let mut app = app_with_world();
        app.worlds.push(World::new("Other"));
        app.worlds[1].connected = true;
        app.current_world_index = 0;
        app.tf_engine.execute("/def -ag -wOther -hDISCONNECT quiet_other = /echo x");
        assert!(app.tf_hook_gagged_for(Some(1), crate::tf::TfHookEvent::Disconnect, "Other"));
        assert!(!app.tf_hook_gagged_for(Some(0), crate::tf::TfHookEvent::Disconnect, "Test"));
        let id = app.worlds[1].connection_id;
        assert!(app.close_notice(app.key_of("Other"), id, &CloseReason::ByServer).is_none());
    }

    /// /dc really closes the connection: its writer is told to shut down (which stops the
    /// reader too) and the connection id moves on, so what the old reader still reports
    /// is stale. TF's /dc fires no DISCONNECT hook.
    #[test]
    fn test_dc_shuts_the_connection_down() {
        use crate::telnet_reader::CloseReason;
        let mut app = app_with_world();
        let (tx, mut rx) = mpsc::channel::<crate::telnet::WriteCommand>(4);
        app.worlds[0].connected = true;
        app.worlds[0].command_tx = Some(tx);
        app.tf_engine.execute("/def -hDISCONNECT ondc = /echo FIRED");
        let id = app.worlds[0].connection_id;
        crate::commands::execute_disconnect_command(&mut app, &None, 0, false);
        assert!(matches!(rx.try_recv(), Ok(crate::telnet::WriteCommand::Shutdown)));
        assert_ne!(app.worlds[0].connection_id, id);
        assert!(!app.worlds[0].connected);
        assert!(app.close_notice(app.key_of("Test"), id, &CloseReason::SendFailed).is_none(), "the old reader's report is stale");
        let t = texts(&app);
        assert!(t.iter().any(|t| t == "Disconnected."), "{:?}", t);
        assert!(!t.iter().any(|t| t == "FIRED"), "/dc fires no DISCONNECT: {:?}", t);
    }

    /// CONFAIL and ICONFAIL get real tf's "<world> <address> <port>: <reason>" on the
    /// client/GUI/-D connect path too (it used to fire neither, so tf-lib's /retry stopped
    /// after one failure there); Clay says "Connection failed: <reason>" once, unless the
    /// CONFAIL hook is gagged. A connect that succeeds on a later address fires its
    /// ICONFAILs first.
    #[test]
    fn test_connect_failure_hooks() {
        use crate::daemon::{AddrFailure, ConnectFailure};
        let mut app = app_with_world();
        app.tf_engine.execute("/def -hCONFAIL cf = /echo CONFAIL=[%*]");
        app.tf_engine.execute("/def -hICONFAIL icf = /echo ICONFAIL=[%*]");
        let failure = ConnectFailure { attempts: vec![
            AddrFailure::new("127.0.0.1", "4000", "Connection refused"),
            AddrFailure::new("::1", "4000", "Network is unreachable"),
        ] };
        let id = app.worlds[0].connection_id;
        app.handle_world_connect_result(app.key_of("Test"), id, crate::ConnectOrigin::Client { report_failure: true, client_id: 0 }, Err(failure.clone()));
        let t = texts(&app);
        let hooks: Vec<&String> = t.iter().filter(|t| t.contains("CONFAIL=")).collect();
        assert_eq!(hooks, ["ICONFAIL=[Test 127.0.0.1 4000: Connection refused]", "CONFAIL=[Test ::1 4000: Network is unreachable]"]);
        // Clay's own account prefers the IPv4 address's error, and says it once.
        assert_eq!(t.iter().filter(|t| t.starts_with("Connection failed")).collect::<Vec<_>>(), ["Connection failed: Connection refused"]);

        let mut app = app_with_world();
        app.tf_engine.execute("/def -ag -hCONFAIL cf = /echo QUIET=[%*]");
        let refused = ConnectFailure::at("127.0.0.1", "1", "Connection refused");
        let id = app.worlds[0].connection_id;
        app.handle_world_connect_result(app.key_of("Test"), id, crate::ConnectOrigin::Console, Err(refused));
        let t = texts(&app);
        assert!(t.iter().any(|t| t == "QUIET=[Test 127.0.0.1 1: Connection refused]"), "{:?}", t);
        assert!(!t.iter().any(|t| t.starts_with("Connection failed")), "a gagged CONFAIL hides it: {:?}", t);

        let mut app = app_with_world();
        app.tf_engine.execute("/def -hICONFAIL icf = /echo ICONFAIL=[%*]");
        let id = app.worlds[0].connection_id;
        let first = vec![AddrFailure::new("10.0.0.1", "23", "Connection timed out")];
        assert!(app.preprocess_event(AppEvent::ConnectAttemptsFailed(app.key_of("Test"), id, first.clone())).is_none());
        assert!(app.preprocess_event(AppEvent::ConnectAttemptsFailed(app.key_of("Test"), id + 1, first)).is_none());
        assert_eq!(texts(&app).iter().filter(|t| t.starts_with("ICONFAIL=")).count(), 1, "a stale attempt fires nothing");
    }

    /// %textdiv, once a script sets it, replaces Clay's ▶ markers in every interface (the
    /// setting reaches the clients); /unset gives them back - as /unset of %clock_format
    /// gives Clay's own clock back, which it used not to.
    #[test]
    fn test_textdiv_setting_and_unset() {
        let mut app = app_with_world();
        app.settings.new_indicator = crate::NewIndicator::Character;
        app.apply_tf_textdiv();
        assert_eq!(app.settings.textdiv, "", "unset: Clay's own markers");
        assert!(app.settings.nli_drawn());
        let effects = app.tf_engine.run_typed("/set textdiv=always");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.settings.textdiv, "always");
        assert!(!app.settings.nli_drawn(), "TF's divider takes the markers' place");
        assert!(app.build_global_settings_msg().textdiv == "always");
        let effects = app.tf_engine.run_typed("/unset textdiv");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.settings.textdiv, "");
        assert!(app.settings.nli_drawn());

        let effects = app.tf_engine.run_typed("/set clock_format=%H:%M:%S");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.settings.clock_format, "%H:%M:%S");
        let effects = app.tf_engine.run_typed("/unset clock_format");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.settings.clock_format, "", "back to Clay's own clock");
    }

    /// /echo -ag, as in tf: the line isn't shown, but it is kept - /recall -ag finds it.
    #[test]
    fn test_echo_gag_keeps_the_line_hidden() {
        let mut app = app_with_world();
        app.worlds[0].showing_splash = false;
        let effects = app.run_tf_in_world(0, "/echo -ag gagged-echo");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        let line = app.worlds[0].output_lines.iter().find(|l| l.text == "gagged-echo").expect("kept");
        assert!(line.gagged, "not shown");
        let found = |app: &App, show_gagged: bool| -> Vec<String> {
            let opts = crate::tf::RecallOptions { source: crate::tf::RecallSource::Local, show_gagged, ..Default::default() };
            app.recall_matches(&opts, 0).unwrap().into_iter().map(|(t, _)| t).collect()
        };
        assert!(!found(&app, false).iter().any(|t| t.contains("gagged-echo")));
        assert!(found(&app, true).iter().any(|t| t.contains("gagged-echo")));
    }

    /// Leading slashes on a typed line, as in real tf: one or two run a command, three or
    /// more send the line less two slashes.
    #[test]
    fn test_typed_slash_form() {
        assert_eq!(typed_slash_form("/echo x"), TypedSlashForm::Line("/echo x"));
        assert_eq!(typed_slash_form("//echo x"), TypedSlashForm::Line("/echo x"));
        assert_eq!(typed_slash_form("///y"), TypedSlashForm::SendText("/y"));
        assert_eq!(typed_slash_form("////q"), TypedSlashForm::SendText("//q"));
        assert_eq!(typed_slash_form("say http://x"), TypedSlashForm::Line("say http://x"));
    }

    /// Only text for a MUD world answers its prompt: a command that stays here (the
    /// user's report: `/url` lost a world's prompt in the GUIs for good) doesn't, nor does
    /// anything typed in a chat world, whose prompt is its send target.
    #[test]
    fn only_text_for_a_mud_world_answers_its_prompt() {
        for mud in ["mud", "mud_timed_prompt"] {
            assert!(typed_line_answers_prompt("look", mud, false));
            assert!(typed_line_answers_prompt("", mud, false), "a bare Enter goes to the world too");
            assert!(typed_line_answers_prompt("///look", mud, false), "sent as /look");
            assert!(typed_line_answers_prompt("secret", mud, true), "a password answers its prompt");
            assert!(!typed_line_answers_prompt("/url https://example.com/a/long/path", mud, false));
            assert!(!typed_line_answers_prompt("//echo hi", mud, false), "runs /echo");
            assert!(!typed_line_answers_prompt("///x", mud, true), "masked: no slash forms, a command");
        }
        for chat in ["discord", "slack"] {
            assert!(!typed_line_answers_prompt("hello", chat, false));
        }
    }

    /// A client's "///look" goes to the world as "/look"; "//echo hi" runs /echo.
    #[test]
    fn test_client_slash_forms_follow_tf() {
        let mut app = app_with_world();
        let (tx, mut rx) = mpsc::channel::<crate::WriteCommand>(8);
        app.worlds[0].command_tx = Some(tx);
        app.worlds[0].connected = true;
        let (event_tx, _event_rx) = mpsc::channel::<AppEvent>(16);
        let _ = app.handle_ws_send_command_impl(1, 0, "///look", &event_tx);
        match rx.try_recv() {
            Ok(crate::WriteCommand::Text(text)) => assert_eq!(text, "/look"),
            other => panic!("expected /look to be sent, got {:?}", other.map(|_| ())),
        }
        let _ = app.handle_ws_send_command_impl(1, 0, "//echo hi", &event_tx);
        assert!(texts(&app).iter().any(|t| t == "hi"), "{:?}", texts(&app));
        assert!(rx.try_recv().is_err(), "//echo must not reach the world");
    }

    /// Clay's own bar stays until a script changes TF's status area; from then on each
    /// world's view is evaluated, sent to the clients (and in InitialState), and the
    /// console gives it %status_height rows.
    #[test]
    fn test_tf_status_area_reaches_every_interface() {
        let mut app = app_with_world();
        let sent = |app: &App| app.ws_broadcast_log.lock().unwrap().iter()
            .filter(|m| matches!(m, crate::WsMessage::TfStatus { .. })).count();
        app.refresh_tf_status();
        assert!(app.tf_status.is_empty());
        assert_eq!(app.separator_rows(), 1);
        assert_eq!(sent(&app), 0, "nothing until a script has the status area");

        app.tf_engine.execute("/status_add -c \"HP:\" hp:4 :1 @world");
        app.tf_engine.execute("/set hp=42");
        app.refresh_tf_status();
        let view = app.tf_status.get(&0).expect("the world's view").clone();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0][1].text, "42");
        assert_eq!(sent(&app), 1);
        app.refresh_tf_status();
        assert_eq!(sent(&app), 1, "unchanged: not sent again");
        match app.build_initial_state(0) {
            crate::WsMessage::InitialState { tf_status, .. } => {
                assert_eq!(tf_status.len(), 1);
                assert_eq!(tf_status[0].view, view);
            }
            _ => unreachable!(),
        }

        app.tf_engine.execute("/set status_height=2");
        app.tf_status_at = None;
        app.refresh_tf_status();
        assert_eq!(app.separator_rows(), 2);
    }

    /// Mail checking, once a script asks for it: mail there at the first check is
    /// mentioned, new mail after that runs the MAIL hook after TF's message, and nmail()
    /// counts the files with unread mail.
    #[test]
    fn test_mail_check() {
        use std::time::{Duration, SystemTime};
        let mut app = app_with_world();
        let dir = std::env::temp_dir().join(format!("clay_mail_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mailbox = dir.join("inbox");
        let write_mail = |unread: bool| {
            std::fs::write(&mailbox, "From someone\n").unwrap();
            let base = SystemTime::now() - Duration::from_secs(100);
            let (read, written) = if unread { (base, base + Duration::from_secs(10)) } else { (base + Duration::from_secs(10), base) };
            let file = std::fs::File::options().write(true).open(&mailbox).unwrap();
            file.set_times(std::fs::FileTimes::new().set_accessed(read).set_modified(written)).unwrap();
        };
        write_mail(false);
        app.check_tf_mail();
        assert!(app.tf_mail_files.is_empty(), "not asked for: nothing checked");

        app.tf_engine.execute(&format!("/set TFMAILPATH={}", mailbox.display()));
        app.tf_engine.execute("/def -hMAIL onmail = /echo hooked %*");
        app.tf_mail_due = None;
        app.check_tf_mail();
        assert_eq!(app.tf_engine.mail_count, 0);
        write_mail(true);
        app.tf_mail_due = None;
        app.check_tf_mail();
        assert_eq!(app.tf_engine.mail_count, 1);
        let t = texts(&app);
        let new = t.iter().position(|l| l == &format!("% You have new mail in {}.", mailbox.display())).expect("TF's message");
        let hooked = t.iter().position(|l| l.starts_with("hooked ")).expect("the MAIL hook");
        assert!(new < hooked, "{:?}", t);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A trigger's `A` attribute keeps its line from counting as activity on a background
    /// world (TF's noactivity); its `L` marks the line not to be logged.
    #[test]
    fn test_noactivity_attribute() {
        let mut app = app_with_world();
        let mut other = crate::World::new("Other");
        other.showing_splash = false;
        app.worlds.push(other);
        app.current_world_index = 0;
        app.tf_engine.execute("/def -aA -t\"chatter*\" quiet");
        app.process_server_data(1, b"chatter one\r\nreal news\r\nchatter two\r\n", 24, 80, false);
        assert_eq!(app.worlds[1].unseen_lines, 1, "only the line without A is activity");
        assert_eq!(app.worlds[1].output_lines.len(), 3, "A lines are still shown");
        assert!(app.worlds[1].tf_noactivity.is_empty() && app.worlds[1].tf_nolog.is_empty());
    }

    /// Clay's own status bar keeps its 12-hour clock until a script sets %clock_format;
    /// then it reads that way, and clients are told.
    #[test]
    fn test_clock_format_reaches_clays_bar() {
        let mut app = app_with_world();
        app.apply_tf_clock_format(None);
        assert_eq!(app.settings.clock_format, "", "TF's default alone doesn't change Clay's clock");
        // As typed (or in an rc): not %-expanded.
        let effects = app.tf_engine.run_typed("/set clock_format=%H:%M:%S");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.settings.clock_format, "%H:%M:%S");
        let told = app.ws_broadcast_log.lock().unwrap().iter().any(|m| matches!(m,
            crate::WsMessage::GlobalSettingsUpdated { settings, .. } if settings.clock_format == "%H:%M:%S"));
        assert!(told);
        assert_eq!(crate::util::format_clock("%H:%M:%S").len(), 8);
    }

    /// %wrapsize, once a script sets it, is where output wraps (unless %wrap is off) - in
    /// the console's own rows, and clients are told; unset, the window's edge.
    #[test]
    fn test_wrapsize_caps_output_width() {
        let mut app = app_with_world();
        assert_eq!(app.settings.wrap_columns, 0);
        let effects = app.tf_engine.run("/wrap 20");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.settings.wrap_columns, 20);
        let line = crate::OutputLine::new("word ".repeat(10).trim_end().to_string(), 1);
        let rows = crate::rendering::display_wrapped(&line, 80, false, &app.settings, &crate::CachedNow::new());
        assert!(rows.len() > 1 && rows.iter().all(|r| crate::tf::status::text_columns(r) <= 20), "{:?}", rows);
        let told = app.ws_broadcast_log.lock().unwrap().iter().any(|m| matches!(m,
            crate::WsMessage::GlobalSettingsUpdated { settings, .. } if settings.wrap_columns == 20));
        assert!(told, "clients cap their output too");
        let effects = app.tf_engine.run("/set wrap=off");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.settings.wrap_columns, 0, "wrap off: the window's edge");
    }

    /// A bound variable's new value survives a re-sync of Clay's settings that happens
    /// before its effect is applied - an /addworld earlier in the same rc re-syncs them,
    /// which used to set a variable later in the rc back to Clay's value.
    #[test]
    fn test_bound_setting_survives_resync() {
        let mut app = app_with_world();
        let effects = app.tf_engine.run("/set isize=5");
        app.sync_tf_world_info();
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.input_height, 5);
        let effects = app.tf_engine.run("/set more=on");
        app.sync_tf_world_info();
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert!(app.settings.more_mode_enabled);
    }

    /// columns(), lines(), winlines(), moresize(), morepaused() and nlog() report the
    /// App's own state, synced with the world info.
    #[test]
    fn test_screen_and_more_functions_read_app_state() {
        let mut app = app_with_world();
        app.screen_size = Some((132, 50));
        app.output_height = 45;
        app.worlds[0].paused = true;
        app.worlds[0].pending_lines = vec![crate::OutputLine::new("a".to_string(), 1), crate::OutputLine::new("b".to_string(), 2)];
        let log = std::env::temp_dir().join(format!("clay_nlog_{}", std::process::id()));
        app.worlds[0].log_handle = Some(std::sync::Arc::new(std::sync::Mutex::new(std::io::BufWriter::new(std::fs::File::create(&log).unwrap()))));
        app.sync_tf_world_info();
        let world = app.worlds[0].name.clone();
        let mut eval = |expr: &str| crate::tf::expressions::evaluate(&mut app.tf_engine, expr).unwrap().to_string_value();
        assert_eq!(eval("columns()"), "132");
        assert_eq!(eval("lines()"), "50");
        assert_eq!(eval("winlines()"), "45");
        assert_eq!(eval(&format!("moresize(\"\", \"{}\")", world)), "2");
        assert_eq!(eval(&format!("moresize(\"ln\", \"{}\")", world)), "2");
        assert_eq!(eval(&format!("morepaused(\"{}\")", world)), "1");
        assert_eq!(eval("moresize(\"\", \"nosuch\")"), "0");
        assert_eq!(eval("nlog()"), "1");
        let _ = std::fs::remove_file(&log);
    }

    /// TF's catch-prompt idiom: a PROMPT hook takes the prompt over and shows its own
    /// with prompt(); /prompt -aB sets one in bold. Both reach the world's prompt.
    #[test]
    fn test_prompt_hook_and_prompt_command() {
        let mut app = app_with_world();
        app.worlds[0].connected = true;
        app.tf_engine.execute("/def -h\"PROMPT *>\" catch = /test prompt(strcat(\"[\", {*}, \"]\"))");
        app.handle_prompt_text(0, "HP:10> ", crate::PromptSource::Marker);
        assert_eq!(app.worlds[0].prompt, "[HP:10>]");

        app.sync_tf_world_info();
        let effects = app.run_tf_in_world(0, "/prompt -aB ready");
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
        assert_eq!(app.worlds[0].prompt, "\x1b[1mready\x1b[0m");
        assert_eq!(app.tf_engine.get_var("?").map(|v| v.to_string_value()).as_deref(), Some("1"));
    }

    /// /sh on the console gets the terminal (queued for the console loop); from a client
    /// it runs in the background, its output and status coming back as TfShellDone. A
    /// bare /sh is the shell world (/shell) - or, in a build without shell worlds, an
    /// interactive shell, which a client can't have.
    #[tokio::test]
    async fn test_sh_console_gets_terminal_client_runs_captured() {
        let mut app = app_with_world();
        app.console_tui = true;
        let (event_tx, mut event_rx) = mpsc::channel::<AppEvent>(16);
        app.tf_event_tx = Some(event_tx.clone());

        let effects = app.tf_engine.run_typed("/sh -q echo typed");
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        assert_eq!(app.pending_terminal_ops.pop_front(),
            Some(crate::TerminalOp::Shell { command: Some("echo typed".to_string()), world_idx: 0 }));

        let _ = app.handle_ws_send_command_impl(1, 0, "/sh -q echo from client; exit 4", &event_tx);
        assert!(app.pending_terminal_ops.is_empty(), "a client never gets this machine's terminal");
        let done = tokio::time::timeout(std::time::Duration::from_secs(10), event_rx.recv()).await;
        match done {
            Ok(Some(AppEvent::TfShellDone(world_idx, output, status))) => {
                assert_eq!((world_idx, output.as_str(), status), (0, "from client\n", 4));
                app.finish_tf_shell(world_idx, &output, status, false);
            }
            _ => panic!("expected the shell's result"),
        }
        assert!(texts(&app).iter().any(|t| t == "from client"), "{:?}", texts(&app));
        assert_eq!(app.tf_engine.get_var("?").map(|v| v.to_string_value()).as_deref(), Some("4"));

        let action = app.handle_ws_send_command_impl(1, 0, "/sh", &event_tx);
        if cfg!(feature = "shell-worlds") {
            // Made, switched to and handed back to be connected.
            let idx = app.worlds.iter().position(|w| w.name == "shell").expect("the shell world");
            assert_eq!(app.worlds[idx].settings.world_type, crate::WorldType::Shell);
            assert!(matches!(action, WsAsyncAction::Connect { world_index, .. } if world_index == idx));
        } else {
            assert!(texts(&app).iter().any(|t| t.contains("interactive shell needs Clay's own console")), "{:?}", texts(&app));
        }
        assert!(app.pending_terminal_ops.is_empty());
        let _ = app.handle_ws_send_command_impl(1, 0, "/suspend", &event_tx);
        assert!(app.pending_terminal_ops.is_empty());
    }

    /// Hand every event a background quote's command sends to the App, as the loops do,
    /// until it ends (or `limit` passes).
    async fn follow_quote_source(app: &mut App, rx: &mut mpsc::Receiver<AppEvent>, limit: std::time::Duration) {
        let until = tokio::time::Instant::now() + limit;
        while let Ok(Some(event)) = tokio::time::timeout_at(until, rx.recv()).await {
            match event {
                AppEvent::TfQuoteOutput(pid, lines) => app.quote_source_output(pid, lines),
                AppEvent::TfQuoteEnded(pid) => {
                    app.quote_source_ended(pid);
                    return;
                }
                _ => {}
            }
        }
        panic!("the quote's command never ended");
    }

    /// The user's report (2026-11-13): `/quote -0 think !~/clay/copy.sh` froze Clay for the
    /// whole build. A background quote's command runs beside Clay, as in real TF (a
    /// /repeat keeps ticking through `/quote -0 !sleep 3`): the /quote returns at once, the
    /// quote waits without being due (no spin), and its lines are done once printed.
    #[tokio::test]
    async fn a_background_shell_quote_never_holds_clay_up() {
        let mut app = app_with_world();
        let (event_tx, mut event_rx) = mpsc::channel::<AppEvent>(16);
        app.tf_event_tx = Some(event_tx);

        let started = std::time::Instant::now();
        let effects = app.tf_engine.run_typed("/quote -0 -decho !sleep 2; echo first; echo second");
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "the /quote waited for its command");
        assert_eq!(app.tf_engine.processes.len(), 1, "the quote runs as a process meanwhile");
        assert!(app.tf_engine.processes[0].lines.is_empty());
        assert_eq!(app.next_tf_process_due(), None, "a quote waiting on its command is never due");
        assert!(app.tick_tf_processes(std::time::Instant::now() + std::time::Duration::from_secs(60), false).is_empty());

        follow_quote_source(&mut app, &mut event_rx, std::time::Duration::from_secs(20)).await;
        for (ctx, effects) in app.tick_tf_processes(std::time::Instant::now(), false) {
            app.apply_tf_effects_now(effects, ctx);
        }
        let shown = texts(&app);
        assert!(shown.ends_with(&["first".to_string(), "second".to_string()]), "{shown:?}");
        assert!(app.tf_engine.processes.is_empty(), "done with its command's last line");
        assert!(app.quote_sources.is_empty());
    }

    /// `/kill` ends a background quote's command at once (TF's closed pipe ends it at its
    /// next write; one that prints nothing would run on). An interval quote whose lines come
    /// late does one per interval from then, not all the runs it had nothing for.
    #[tokio::test]
    async fn a_killed_shell_quote_stops_its_command_and_a_late_one_keeps_its_pace() {
        let mut app = app_with_world();
        let (event_tx, mut event_rx) = mpsc::channel::<AppEvent>(16);
        app.tf_event_tx = Some(event_tx);

        let marker = std::env::temp_dir().join(format!("clay-quote-kill-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let effects = app.tf_engine.run_typed(&format!("/quote -0 -decho !sleep 1; touch {}", marker.display()));
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        let pid = app.tf_engine.processes[0].id;
        let effects = app.tf_engine.run_typed(&format!("/kill {pid}"));
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        app.drop_killed_quote_sources();
        assert!(app.quote_sources.is_empty());
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        assert!(!marker.exists(), "the killed quote's command ran on");

        let effects = app.tf_engine.run_typed("/quote -1 -decho !printf 'a\\nb\\n'");
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        // Long overdue by the time its lines come.
        app.tf_engine.processes[0].next_run = std::time::Instant::now() - std::time::Duration::from_secs(30);
        follow_quote_source(&mut app, &mut event_rx, std::time::Duration::from_secs(20)).await;
        let now = std::time::Instant::now();
        assert_eq!(app.tick_tf_processes(now, false).len(), 1, "one line now");
        assert!(app.tick_tf_processes(now, false).is_empty(), "the next an interval later, not at once");
        assert_eq!(app.tf_engine.processes[0].lines, ["b"]);
    }

    /// A command's output is split into lines as `str::lines` would split it, wherever its
    /// reads end - mid-line, mid-character, between a `\r` and its `\n`.
    #[test]
    fn a_commands_output_is_split_into_lines_across_reads() {
        let mut pending = Vec::new();
        let mut lines = Vec::new();
        let text = "one\r\ntwo é\nthree".as_bytes();
        for chunk in [&text[..2], &text[2..4], &text[4..9], &text[9..10], &text[10..]] {
            pending.extend_from_slice(chunk);
            lines.extend(take_quote_lines(&mut pending, false));
        }
        assert_eq!(lines, ["one", "two é"]);
        lines.extend(take_quote_lines(&mut pending, true));
        assert_eq!(lines, "one\r\ntwo é\nthree".lines().collect::<Vec<_>>());
        assert!(pending.is_empty());
    }

    /// A `/quote -i` feed for `world` with no command behind it: what it is fed is read
    /// straight from the returned queue.
    fn test_feed(app: &mut App, pid: u32, world: &str, strip_ansi: bool) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel(QUOTE_FEED_MAX);
        let shell = crate::tf::QuoteShell { command: "cat".into(), prefix: String::new(), suffix: String::new(), strip_ansi, feed: true };
        let task = tokio::spawn(async {}).abort_handle();
        let writer = tokio::spawn(async {}).abort_handle();
        app.quote_sources.insert(pid, QuoteSource { shell, task, feed: Some(QuoteFeed { world: world.into(), tx, writer, dropped: 0 }) });
        rx
    }

    fn fed(rx: &mut mpsc::Receiver<String>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(line) = rx.try_recv() {
            out.push(line);
        }
        out
    }

    /// `/quote -i` (Clay's): what a world receives from the MUD reaches the quotes reading
    /// that world - each complete line once, before triggers gag or rewrite it (a gagged
    /// line, a /substitute'd one as the MUD sent it), without escape codes unless -A - and
    /// not Clay's own (the keepalive's reply), nor a line still arriving, nor another
    /// world's.
    #[tokio::test]
    async fn a_worlds_lines_reach_the_quotes_reading_it_as_the_mud_sent_them() {
        let mut app = app_with_world();
        app.settings.more_mode_enabled = false;
        {
            let w = &mut app.worlds[0];
            w.showing_splash = false;
            w.settings.keep_alive_type = crate::KeepAliveType::Custom;
            w.settings.keep_alive_cmd = "help idlecheck".to_string();
            w.settings.keep_alive_gag_enabled = true;
            w.settings.keep_alive_gag = "idlecheck".to_string();
            w.last_nop_time = Some(std::time::Instant::now());
        }
        app.worlds.push(World::new("Other"));
        app.tf_engine.execute("/def -ag -t\"gag*\" gag_it");
        app.tf_engine.execute("/def -t\"swap*\" swap_it = /substitute swapped");
        let mut plain = test_feed(&mut app, 1, "test", true);
        let mut raw = test_feed(&mut app, 2, "Test", false);
        let mut other = test_feed(&mut app, 3, "Other", true);

        app.process_server_data(0, b"\x1b[1mone\x1b[0m\r\ngag me\r\nswap this\r\nNo help on idlecheck.\r\nprompt> ", 24, 80, false);
        assert_eq!(fed(&mut plain), ["one", "gag me", "swap this"], "world names in any case");
        assert_eq!(fed(&mut raw), ["\x1b[1mone\x1b[0m", "gag me", "swap this"], "-A keeps the escape codes");
        assert!(fed(&mut other).is_empty(), "another world's lines");
        // The line that was arriving, once it's complete.
        app.process_server_data(0, b"look\r\n", 24, 80, false);
        assert_eq!(fed(&mut plain), ["prompt> look"]);
        // And nothing is fed while no quote reads: the call returns at once.
        app.quote_sources.clear();
        app.feed_quotes("Test", "nobody reads this");
    }

    /// A real `/quote -i` command reads the lines and its answers come back as any quote's
    /// do; one that doesn't read has lines dropped (counted, logged once) rather than Clay
    /// held up; only a background `!` quote takes -i.
    #[tokio::test]
    async fn a_quote_with_i_reads_its_worlds_lines_on_its_input() {
        let mut app = app_with_world();
        let (event_tx, mut event_rx) = mpsc::channel::<AppEvent>(64);
        app.tf_event_tx = Some(event_tx);

        let effects = app.tf_engine.run_typed("/quote -0 -i -decho !head -n 2");
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        assert_eq!(app.quote_sources.len(), 1);
        app.feed_quotes("Other", "not this world's");
        app.feed_quotes("Test", "\x1b[1;31mhello\x1b[0m world");
        app.feed_quotes("Test", "second");
        follow_quote_source(&mut app, &mut event_rx, std::time::Duration::from_secs(20)).await;
        for (ctx, effects) in app.tick_tf_processes(std::time::Instant::now(), false) {
            app.apply_tf_effects_now(effects, ctx);
        }
        let shown = texts(&app);
        assert!(shown.ends_with(&["hello world".to_string(), "second".to_string()]), "{shown:?}");

        // A command that never reads: Clay goes on, the overflow is dropped and counted.
        let effects = app.tf_engine.run_typed("/quote -0 -i -decho !sleep 30");
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        let started = std::time::Instant::now();
        for i in 0..(QUOTE_FEED_MAX + 500) {
            app.feed_quotes("Test", &format!("line {i}"));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "feeding never waits on the command");
        let dropped: u64 = app.quote_sources.values().filter_map(|s| s.feed.as_ref()).map(|f| f.dropped).sum();
        assert!(dropped >= 500, "dropped {dropped}");
        let pid = app.tf_engine.processes[0].id;
        let effects = app.tf_engine.run_typed(&format!("/kill {pid}"));
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        app.drop_killed_quote_sources();
        assert!(app.quote_sources.is_empty());

        // -i is a background !command's.
        let before = texts(&app).len();
        for line in ["/quote -i -S !cat", "/quote -i '/etc/hostname", "/quote -i `/echo hi"] {
            let effects = app.tf_engine.run_typed(line);
            app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        }
        let said: Vec<String> = texts(&app)[before..].to_vec();
        assert!(said.iter().any(|t| t.contains("-i needs a background quote")), "{said:?}");
        assert_eq!(said.iter().filter(|t| t.contains("-i reads into a !command")).count(), 2, "{said:?}");
        assert!(app.quote_sources.is_empty() && app.tf_engine.processes.is_empty());
    }

    /// A Clay that may not start processes refuses a background quote's command too.
    #[tokio::test]
    async fn a_shell_quote_is_refused_where_processes_are() {
        let mut app = app_with_world();
        let (event_tx, _event_rx) = mpsc::channel::<AppEvent>(16);
        app.tf_event_tx = Some(event_tx);
        app.policy.processes = false;
        let effects = app.tf_engine.run_typed("/quote -0 -decho !echo hi");
        app.apply_tf_effects_now(effects, TfEffectCtx::typed(0));
        assert!(app.tf_engine.processes.is_empty() && app.quote_sources.is_empty());
        assert!(texts(&app).iter().any(|t| t.contains("Operation not permitted")), "{:?}", texts(&app));
    }

    /// A client's /help on a topic only TinyFugue's help file has gets that help, to that
    /// client alone: several words, original case, and `%kecho` looked up, not expanded.
    #[test]
    fn test_client_help_reads_tf_help_file() {
        let mut app = app_with_world();
        let dir = std::env::temp_dir().join(format!("clay_tfrun_help_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tf-help");
        std::fs::write(&file, "&special variables\n\nall of them\n#kecho\n#%kecho\n  kecho=off\n").unwrap();
        app.tf_engine.set_global("TFHELP", crate::tf::TfValue::String(file.display().to_string()));
        let (gui_tx, mut gui_rx) = mpsc::unbounded_channel::<crate::WsMessage>();
        app.gui_tx = Some(gui_tx);
        let (event_tx, _event_rx) = mpsc::channel::<AppEvent>(16);
        let mut answer = |app: &mut App, line: &str| {
            let _ = app.handle_ws_send_command_impl(0, 0, line, &event_tx);
            let mut data = String::new();
            while let Ok(msg) = gui_rx.try_recv() {
                if let crate::WsMessage::ServerData { data: d, .. } = msg {
                    data.push_str(&d);
                }
            }
            data
        };
        assert!(answer(&mut app, "/help special variables").starts_with("Help on: special variables\n\nall of them"));
        assert!(answer(&mut app, "/help %kecho").starts_with("Help on: special variables: %kecho\n  kecho=off"));
        assert_eq!(answer(&mut app, "/help Nosuch Topic"), "% Help on subject Nosuch Topic not found.\n");
        assert!(texts(&app).iter().all(|t| !t.contains("Help on")), "help is the asking client's alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Loading a file, an error and an unknown command each say where they are in it,
    /// TF-style; the same error typed keeps Clay's "Error:" form.
    #[tokio::test]
    async fn test_load_errors_and_unknown_commands_name_their_line() {
        let mut app = app_with_world();
        let (event_tx, _event_rx) = mpsc::channel::<AppEvent>(16);
        let dir = std::env::temp_dir().join(format!("clay_tfrun_load_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("rc.tf");
        std::fs::write(&file, "/set more=foo\n/zzz_nothing x\n/echo done\n").unwrap();
        let _ = run_tf_line_console(&mut app, &format!("/load {}", file.display()), &event_tx).await;
        let _ = run_tf_line_console(&mut app, "/set more=bar", &event_tx).await;
        let _ = std::fs::remove_dir_all(&dir);
        let path = file.display().to_string();
        let t = texts(&app);
        let has = |needle: &str| t.iter().any(|l| l == needle);
        assert!(has(&format!("% {}, line 1: Invalid more value \"foo\".  Valid values are: off (0), on (1)", path)), "{t:?}");
        assert!(has(&format!("% {}, line 2: Unknown command: /zzz_nothing", path)), "{t:?}");
        assert!(has("done"), "{t:?}");
        assert!(has("Error: Invalid more value \"bar\".  Valid values are: off (0), on (1)"), "{t:?}");
    }

    /// A Clay of its own in `dir` (its settings.dat there, as a clay_multi user's is), so a
    /// test can read back what a command saved while other tests save theirs.
    fn in_own_config_dir<R>(dir: &std::path::Path, f: impl FnOnce() -> R) -> R {
        std::fs::create_dir_all(dir).unwrap();
        crate::instance::with_scoped(crate::instance::InstanceCtx::user("muddler-test", dir.to_path_buf()), f)
    }

    fn load_line(app: &mut App, line: &str) {
        let effects = app.run_tf_in_world(0, line);
        app.apply_tf_effects_now(effects, TfEffectCtx::for_world(0, false));
    }

    fn worlds_added(app: &App) -> Vec<String> {
        app.ws_broadcast_log.lock().unwrap().iter()
            .filter_map(|m| match m {
                WsMessage::WorldAdded { world } => Some(world.name.clone()),
                _ => None,
            })
            .collect()
    }

    const MUDDLER_FILE: &str = "\
rhost:{decode:UTF-8;name:rhost;pass:rhostpw;user:Adrick;port:4096;host:rhost.example.org;encode:utf8}
p_web:\"1\"
mush:{name:Mush;decode:iso-8859-1;pass:mushpw;user:adrick;port:4201;type:address;host:mush.example.org;keepalive:think}
disc:{host:old.example.org;ssl:1;name:disc;port:4242}
gone:{host:gone.example.org;port:1}
muddler:{keepalive:idle}
(unnamed_#1):{host:temp.example.org;port:23}
my world:{host:spaced.example.org;port:5000;connect:MOO_prompt;log:1}
gone:{%DELETE%}
disc:{host:disc.example.org;name:disc;port:23}
p_key_Alt Up/Down:\"InputHistory\"
";

    /// `/load` of muddler's config file adds the worlds Clay doesn't have, with the file's
    /// settings, tells every interface and saves them; a world Clay already has under the
    /// name - whatever its capitals - is left exactly as it was.
    #[test]
    fn test_load_adds_the_muddler_worlds_clay_does_not_have() {
        let dir = std::env::temp_dir().join(format!("clay_muddler_add_{}", std::process::id()));
        in_own_config_dir(&dir, || {
            let file = dir.join(".muddler");
            std::fs::write(&file, MUDDLER_FILE).unwrap();
            let path = file.display().to_string();
            let mut app = app_with_world();
            let mut mine = World::new("MUSH");
            mine.settings.hostname = "my.own.example.org".to_string();
            mine.settings.port = "9999".to_string();
            mine.settings.password = "my-own-password".to_string();
            app.worlds.push(mine);

            load_line(&mut app, &format!("/load {path}"));

            let names: Vec<&str> = app.worlds.iter().map(|w| w.name.as_str()).collect();
            assert_eq!(names, ["Test", "MUSH", "rhost", "disc", "my_world"], "in the file's order, after Clay's own");
            let mush = &app.worlds[1].settings;
            assert_eq!(
                (mush.hostname.as_str(), mush.port.as_str(), mush.password.as_str(), mush.user.as_str()),
                ("my.own.example.org", "9999", "my-own-password", ""),
                "a world Clay has is kept as it is"
            );
            assert!(mush.encoding == crate::encoding::Encoding::Utf8 && mush.keep_alive_cmd.is_empty());
            let rhost = &app.worlds[2].settings;
            assert_eq!(
                (rhost.hostname.as_str(), rhost.port.as_str(), rhost.user.as_str(), rhost.password.as_str()),
                ("rhost.example.org", "4096", "Adrick", "rhostpw")
            );
            let disc = &app.worlds[3].settings;
            assert_eq!((disc.hostname.as_str(), disc.port.as_str(), disc.use_ssl), ("disc.example.org", "23", false),
                "the last record for a world is the world");
            let spaced = &app.worlds[4].settings;
            assert!(spaced.auto_connect_type == crate::telnet::AutoConnectType::MooPrompt && spaced.log_enabled);

            assert_eq!(texts(&app), [
                format!("% Loading worlds from {path}."),
                "% Added 3 worlds: rhost, disc, my_world".to_string(),
                "% Already defined, kept: MUSH".to_string(),
            ]);
            assert_eq!(worlds_added(&app), ["rhost", "disc", "my_world"], "every interface hears of each world");
            assert_eq!(app.tf_engine.get_var("?").map(|v| v.to_string_value()), Some("1".to_string()));

            // Saved, the passwords encrypted as any world's are.
            let saved = std::fs::read_to_string(crate::get_settings_path()).expect("settings.dat was written");
            assert!(crate::get_settings_path().starts_with(&dir), "this test's own settings.dat");
            for section in ["[world:rhost]", "[world:disc]", "[world:my_world]", "[world:MUSH]"] {
                assert!(saved.contains(section), "{section} in:\n{saved}");
            }
            assert!(saved.contains("hostname=rhost.example.org"), "{saved}");
            assert!(!saved.contains("rhostpw") && saved.contains("password=ENC:"), "{saved}");
            assert!(!saved.contains("gone.example.org") && !saved.contains("temp.example.org"), "{saved}");

            // Again: everything is there, so nothing is added, said to anyone or changed.
            let before = app.worlds.len();
            load_line(&mut app, &format!("/load {path}"));
            assert_eq!(app.worlds.len(), before);
            assert_eq!(worlds_added(&app).len(), 3);
            assert_eq!(texts(&app)[3..], [
                format!("% Loading worlds from {path}."),
                "% Already defined, kept: rhost, MUSH, disc, my_world".to_string(),
            ]);
            // Quietly, a load that changes nothing says nothing.
            load_line(&mut app, &format!("/load -q {path}"));
            assert_eq!(texts(&app).len(), 5, "{:?}", texts(&app));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A muddler file is known by its first line under any name, `~` is the home
    /// directory as for any load, and a quiet load still says what it added.
    #[test]
    fn test_load_knows_a_muddler_file_by_its_first_line() {
        let dir = std::env::temp_dir().join(format!("clay_muddler_named_{}", std::process::id()));
        in_own_config_dir(&dir, || {
            let home = crate::get_home_dir();
            std::fs::create_dir_all(&home).unwrap();
            let file = std::path::Path::new(&home).join("clay_muddler_worlds.txt");
            std::fs::write(&file, "wp:{type:address;host:waterpoint.example.org;port:8301;name:wp}\n").unwrap();
            let mut app = app_with_world();
            load_line(&mut app, "/load -q ~/clay_muddler_worlds.txt");
            let _ = std::fs::remove_file(&file);
            assert_eq!(texts(&app), ["% Added 1 world: wp"]);
            assert_eq!(app.worlds[1].settings.hostname, "waterpoint.example.org");

            // A file with no world in it says so; a TinyFugue file is still a script.
            let empty = dir.join(".muddler");
            std::fs::write(&empty, "p_web:\"1\"\nmuddler:{keepalive:idle}\n").unwrap();
            load_line(&mut app, &format!("/load {}", empty.display()));
            assert_eq!(texts(&app)[1..], [
                format!("% Loading worlds from {}.", empty.display()),
                format!("% No worlds in {}.", empty.display()),
            ]);
            let script = dir.join("rc.tf");
            std::fs::write(&script, "; name:{x}\n/echo from the script\n").unwrap();
            load_line(&mut app, &format!("/load -q {}", script.display()));
            assert_eq!(texts(&app).last().map(String::as_str), Some("from the script"));
            assert_eq!(app.worlds.len(), 2);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What can't be a world of Clay's is named with its reason, quiet or not. A
    /// restricted Clay adds none: `/restrict file` and above refuse the `/load`, and worlds
    /// read before a `/restrict world` took hold are refused as `/addworld`'s are.
    #[test]
    fn test_load_of_a_muddler_file_refuses_what_addworld_would() {
        let dir = std::env::temp_dir().join(format!("clay_muddler_refuse_{}", std::process::id()));
        in_own_config_dir(&dir, || {
            let file = dir.join(".muddler");
            std::fs::write(&file, "activity:{host:a.example.org;port:1;name:Activity}\nok:{host:b.example.org;port:2}\n").unwrap();
            let mut app = app_with_world();
            app.ensure_activity_world();
            assert!(app.activity_world().is_some());
            load_line(&mut app, &format!("/load -q {}", file.display()));
            assert_eq!(texts(&app), [
                "% Added 1 world: ok".to_string(),
                format!("% Not imported: Activity ({} is the Activity world's name; pick another.)", crate::util::ACTIVITY_WORLD_NAME),
            ]);

            let mut restricted = app_with_world();
            restricted.tf_engine.restrict_level = crate::tf::RestrictLevel::File;
            load_line(&mut restricted, &format!("/load -q {}", file.display()));
            assert_eq!(restricted.worlds.len(), 1);
            assert_eq!(texts(&restricted), ["Error: LOAD: restricted"]);

            let entries = crate::muddler::parse(b"ok:{host:b.example.org;port:2}\n");
            restricted.tf_engine.restrict_level = crate::tf::RestrictLevel::World;
            crate::commands::import_muddler_worlds(&mut restricted, "x", &entries, false, 0, false);
            assert_eq!(restricted.worlds.len(), 1);
            assert_eq!(texts(&restricted).last().map(String::as_str), Some("addworld: restricted"));
            assert!(worlds_added(&restricted).is_empty());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
