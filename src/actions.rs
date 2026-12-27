use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::tf;
use crate::util::{strip_ansi_codes, strip_ansi_reuse, strip_mud_tag, strip_mud_tag_cow};
use crate::OutputLine;

/// Match type for action patterns
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum MatchType {
    #[default]
    Regexp,     // Regular expression matching
    Wildcard,   // Glob/wildcard matching (* and ?)
}

impl MatchType {
    pub fn as_str(self) -> &'static str {
        match self {
            MatchType::Regexp => "Regexp",
            MatchType::Wildcard => "Wildcard",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "wildcard" => MatchType::Wildcard,
            _ => MatchType::Regexp,
        }
    }
}

/// A single match pattern with a pre-compiled regex.
///
/// An action can hold multiple `MatchPattern`s; the action fires when **any** pattern
/// matches a line, and the **first** matching pattern supplies capture groups `$0..$9`.
/// The match type (Regexp/Wildcard) is stored on the parent `Action`, not per-pattern.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MatchPattern {
    /// The raw pattern string.
    pub pattern: String,
    /// Pre-compiled regex, rebuilt by `Action::compile_regex()`.  Not serialised.
    #[serde(skip)]
    pub compiled_regex: Option<Regex>,
}

/// Helper function for serde default to return true
fn default_enabled() -> bool { true }

/// User-defined action/trigger
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Action {
    pub name: String,           // Unique name (also used as /name command if no pattern)
    pub world: String,          // World name to match (empty = all worlds, comma-list OK)

    /// The authoritative list of match patterns.  Any matching pattern fires the action;
    /// the first matching pattern in list order supplies `$0..$9`.
    /// An empty list means the action is manual-only (invoked via `/name`).
    #[serde(default)]
    pub patterns: Vec<MatchPattern>,

    /// How to interpret all patterns: regular expression or glob/wildcard.
    /// This applies to every pattern in `patterns`.
    #[serde(default)]
    pub match_type: MatchType,

    pub command: String,        // Command(s) to execute, semicolon-separated
    #[serde(default = "default_enabled")]
    pub enabled: bool,          // If false, action will not fire
    #[serde(default)]
    pub startup: bool,          // If true, run commands on Clay startup
    #[serde(default)]
    pub gui_shortcut: bool,     // If true, show as a shortcut tile in the web/GUI icon bar
    /// If true, gag up to `SUPPRESS_BLANKS_MAX` blank lines immediately following a match.
    ///
    /// MUD output routinely pads a line with blanks, so gagging the line alone still leaves
    /// the vertical space behind. This cannot be expressed as a wider regex: lines are split
    /// (`combined_data.lines()`) before `check_action_triggers` ever sees them, so a pattern
    /// can never match a newline - and the split happens on TCP-packet boundaries, so even a
    /// multi-line haystack would only match when the blanks happened to arrive in the same
    /// read. The suppression is a counter on the world instead; see
    /// `World::suppress_blanks_remaining`.
    #[serde(default)]
    pub suppress_blanks: bool,
    /// Ignore Nospoof: the patterns are tried on the line without its leading MUSH tag
    /// (`util::strip_mud_tag`: `[Name(#123)->You] `, `[chan:] `), which is what the user
    /// sees with F2 off; off, on the line as the MUD sent it. On unless it was turned off,
    /// for a new action and for one saved before the option (user request 2026-12-24).
    #[serde(default = "default_enabled")]
    pub ignore_nospoof: bool,
}

impl Default for Action {
    fn default() -> Self {
        Self {
            name: String::new(),
            world: String::new(),
            patterns: Vec::new(),
            match_type: MatchType::Regexp,
            command: String::new(),
            enabled: true,
            startup: false,
            gui_shortcut: false,
            suppress_blanks: false,
            ignore_nospoof: true,
        }
    }
}

impl Action {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return a display-friendly preview of the first pattern (empty string if none).
    pub fn display_pattern(&self) -> &str {
        self.patterns.first().map(|mp| mp.pattern.as_str()).unwrap_or("")
    }

    /// Pre-compile the regex for **every** pattern in this action.
    ///
    /// Safe to call multiple times. The action-level `match_type` is applied uniformly to all patterns.
    /// - An empty pattern or a disabled action → `None` (never matches).
    /// - A bad regex → `None` (silently skipped; never panics).
    pub fn compile_regex(&mut self) {
        let match_type = self.match_type;
        for mp in &mut self.patterns {
            if mp.pattern.is_empty() || !self.enabled {
                mp.compiled_regex = None;
                continue;
            }
            let regex_pattern = match match_type {
                MatchType::Wildcard => wildcard_to_regex(&mp.pattern),
                MatchType::Regexp => mp.pattern.clone(),
            };
            mp.compiled_regex = RegexBuilder::new(&regex_pattern)
                .case_insensitive(true)
                .build()
                .ok();
        }
    }
}

/// Why `pattern` can never match under `match_type`, or `None` when it can: a Regexp
/// pattern the regex crate refuses (its reason is the last line of its report). Such a
/// pattern is dropped by `compile_regex`, so its action never fires; the commonest is a
/// wildcard pattern (`* waves at you.`) left at Match Type Regexp, a new action's default.
/// An empty pattern is no pattern (a manual action), not a bad one.
pub fn pattern_problem(match_type: MatchType, pattern: &str) -> Option<String> {
    if pattern.is_empty() {
        return None;
    }
    let source = match match_type {
        MatchType::Wildcard => wildcard_to_regex(pattern),
        MatchType::Regexp => pattern.to_string(),
    };
    let error = RegexBuilder::new(&source).case_insensitive(true).build().err()?;
    let report = error.to_string();
    let reason = report.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it is not valid");
    Some(reason.strip_prefix("error: ").unwrap_or(reason).to_string())
}

/// The part of `plain` (a line without escape codes) an action's patterns are tried on:
/// all of it, or with Ignore Nospoof on what follows its MUSH tag.
fn match_text(plain: &str, ignore_nospoof: bool) -> &str {
    if !ignore_nospoof {
        return plain;
    }
    // Without escape codes a tag is at the very start, so what is left is the line's end.
    let kept = strip_mud_tag_cow(plain).len();
    &plain[plain.len() - kept..]
}

impl Action {
    /// One line for each of this action's patterns that can never match
    /// ([`pattern_problem`]), for whoever just saved it; none for a disabled action,
    /// which matches nothing anyway.
    pub fn pattern_problems(&self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        self.patterns
            .iter()
            .filter_map(|mp| pattern_problem(self.match_type, &mp.pattern).map(|why| (mp, why)))
            .map(|(mp, why)| {
                let hint = if self.match_type == MatchType::Regexp { " For * and ? wildcards, set its Match Type to Wildcard." } else { "" };
                format!("Action '{}' will never match \"{}\": not a valid regular expression ({}).{}", self.name, mp.pattern, why, hint)
            })
            .collect()
    }

    /// Whether `other` matches lines as this action does: the same name, match type,
    /// enabled state and patterns.
    pub fn matches_as(&self, other: &Action) -> bool {
        self.name == other.name
            && self.match_type == other.match_type
            && self.enabled == other.enabled
            && self.patterns.len() == other.patterns.len()
            && self.patterns.iter().zip(&other.patterns).all(|(a, b)| a.pattern == b.pattern)
    }
}

/// The lines to tell whoever saved `new` over `old`: the pattern problems of every action
/// that is new or whose matching changed. An action saved as it was says nothing again.
pub fn new_pattern_problems(old: &[Action], new: &[Action]) -> Vec<String> {
    new.iter()
        .filter(|a| !old.iter().any(|o| o.matches_as(a)))
        .flat_map(Action::pattern_problems)
        .collect()
}

/// Returns `true` when an action's `world` field names no specific world — i.e. the
/// field is empty or contains only blank comma segments.  Such an action applies to
/// all worlds.
pub fn world_field_is_global(action_world: &str) -> bool {
    action_world.split(',').all(|w| w.trim().is_empty())
}

/// Returns `true` when an action with the given `world` field is eligible to run in
/// `world_name`.  A global field (see [`world_field_is_global`]) matches every world.
/// Otherwise the field is split on commas, each segment is trimmed of whitespace, and
/// the comparison is case-insensitive.
///
/// Examples:
/// - `action_matches_world("", "MUD1")` → `true` (global)
/// - `action_matches_world("MUD1, MUD2", "mud2")` → `true`
/// - `action_matches_world(" MUD1 , MUD2 ", "MUD1")` → `true`
/// - `action_matches_world("MUD1, MUD2", "MUD3")` → `false`
pub fn action_matches_world(action_world: &str, world_name: &str) -> bool {
    world_field_is_global(action_world)
        || action_world.split(',').any(|w| w.trim().eq_ignore_ascii_case(world_name))
}

/// An action's World field (a comma list) with the entry naming `old` (trimmed, case
/// ignored) changed to `new`, every other entry and its spacing as it was.
pub fn rename_in_world_list(field: &str, old: &str, new: &str) -> String {
    field
        .split(',')
        .map(|entry| {
            let name = entry.trim();
            if !name.is_empty() && name.eq_ignore_ascii_case(old) { entry.replacen(name, new, 1) } else { entry.to_string() }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// `/actions`' usage line.
pub const ACTIONS_USAGE: &str = "Usage: /actions [-w<world>] [<name>]";

/// What `/actions [-w<world>] [<name>]` asks for (user request 2026-11-19), one rule for
/// every interface: the console and the SSH console call it through
/// `App::run_actions_command`, the native GUI from `input_view.rs`, and app.js's
/// `parseActionsArgs`/`actionsQueryMatches`/`resolveActionsQuery`/`actionNameMatches` are
/// its port (pinned by `app_js_opens_actions_by_the_same_rule`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionsQuery {
    /// `-w<world>`: the actions whose World field holds this, whole or in part,
    /// case-insensitive.
    pub world: String,
    /// The actions with this name, case-insensitive: the whole name, or a wildcard
    /// (`*` any run of characters, `?` one) over the whole name.
    pub name: String,
}

/// What `/actions` opens for an [`ActionsQuery`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionsOpen {
    /// The Actions list, showing only the query's actions.
    List,
    /// The editor for the one action the name matched.
    Edit(usize),
    /// The name matched nothing: this line, and no window.
    Nothing(String),
}

impl ActionsQuery {
    /// `/actions`' arguments (the words after it): `-w<world>` or `-w <world>`, the other
    /// words the name. A `-w` with no world, or any other option, is the usage line.
    pub fn parse(args: &[&str]) -> Result<Self, String> {
        let mut query = Self::default();
        let mut name: Vec<&str> = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let arg = args[i];
            if let Some(world) = arg.strip_prefix("-w") {
                let world = if world.is_empty() {
                    i += 1;
                    args.get(i).copied().unwrap_or("")
                } else {
                    world
                };
                if world.is_empty() {
                    return Err(format!("{ACTIONS_USAGE} (-w needs a world)"));
                }
                query.world = world.to_string();
            } else if arg.len() > 1 && arg.starts_with('-') {
                return Err(format!("{ACTIONS_USAGE} (no option {arg})"));
            } else {
                name.push(arg);
            }
            i += 1;
        }
        query.name = name.join(" ");
        Ok(query)
    }

    /// Whether `action` is one of the query's.
    pub fn matches(&self, action: &Action) -> bool {
        (self.world.is_empty() || action.world.to_lowercase().contains(&self.world.to_lowercase()))
            && (self.name.is_empty() || action_name_matches(&self.name, &action.name))
    }

    /// The list's note of what it shows (`World: zmc  Name: zmc_*`); empty for all of them.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if !self.world.is_empty() {
            parts.push(format!("World: {}", self.world));
        }
        if !self.name.is_empty() {
            parts.push(format!("Name: {}", self.name));
        }
        parts.join("  ")
    }

    /// What `/actions` opens: the list when no name was given; with one, the editor when
    /// exactly one action matches, the list of them when more do, a line when none does.
    pub fn resolve(&self, actions: &[Action]) -> ActionsOpen {
        if self.name.is_empty() {
            return ActionsOpen::List;
        }
        let mut hits = actions.iter().enumerate().filter(|(_, a)| self.matches(a)).map(|(i, _)| i);
        match (hits.next(), hits.next()) {
            (None, _) => ActionsOpen::Nothing(self.no_match()),
            (Some(i), None) => ActionsOpen::Edit(i),
            _ => ActionsOpen::List,
        }
    }

    fn no_match(&self) -> String {
        if !self.world.is_empty() {
            return format!("No action matches '{}' in world '{}'.", self.name, self.world);
        }
        // `/actions <world>` was the world's list until 2026-11-19.
        if !self.name.contains(['*', '?']) {
            return format!("No action matches '{}'. A world's actions: /actions -w {}", self.name, self.name);
        }
        format!("No action matches '{}'.", self.name)
    }
}

/// An action's name against `/actions`' `pattern`, case-insensitive: `*` stands for any
/// run of characters, `?` for one, anything else for itself, over the whole name.
pub fn action_name_matches(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    // The last `*` seen and the name position it was tried at, to back up to.
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Find an action suitable for manual `/name` (or slash-less `name`) invocation
/// from the given world.
///
/// World eligibility is determined by [`action_matches_world`]: an empty `world`
/// field is available from every world; a comma-separated list is eligible from any
/// listed world (case-insensitive, whitespace around commas ignored). Within eligible
/// actions, an exact name match wins over a slash-stripped match, and a world-specific
/// action wins over a global one sharing the same name.
///
/// Only returns manual-only actions (no patterns) that are enabled and eligible for
/// `world_name`. Pattern-based actions are trigger-only and cannot be invoked as commands.
pub fn find_invocable_action<'a>(actions: &'a [Action], name: &str, world_name: &str) -> Option<&'a Action> {
    let no_slash = name.trim_start_matches('/');
    // Returns the first action in `scope` that matches by exact name then by
    // slash-stripped name.
    let find_in_scope = |world_specific: bool| -> Option<&'a Action> {
        let eligible = |a: &&Action| -> bool {
            // Pattern-based actions are trigger-only; they cannot be invoked as command aliases.
            if !a.patterns.is_empty() {
                return false;
            }
            if !a.enabled {
                return false;
            }
            if world_specific {
                !world_field_is_global(&a.world) && action_matches_world(&a.world, world_name)
            } else {
                world_field_is_global(&a.world)
            }
        };
        actions.iter().filter(|a| eligible(a)).find(|a| a.name.eq_ignore_ascii_case(name))
            .or_else(|| actions.iter().filter(|a| eligible(a)).find(|a| a.name.eq_ignore_ascii_case(no_slash)))
    };
    // Prefer a world-specific action over a global one.
    find_in_scope(true).or_else(|| find_in_scope(false))
}

/// If `command` has no leading slash and its first word matches an action that is
/// eligible for `world_name`, return the command rewritten with a leading slash so
/// it routes through the normal `ActionCommand` dispatch path.
///
/// This lets a user type `common` to invoke an action named `common` instead of
/// always requiring `/common`. World-scoped actions are only eligible when the
/// current world matches their `world` field; global actions (empty `world`) are
/// always eligible. Returns `None` when no rewrite is needed.
pub fn rewrite_slashless_action(command: &str, actions: &[Action], world_name: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.starts_with('/') {
        return None;
    }
    let first = trimmed.split_whitespace().next().unwrap_or("");
    if first.is_empty() {
        return None;
    }
    if find_invocable_action(actions, first, world_name).is_some() {
        Some(format!("/{}{}", first, &trimmed[first.len()..]))
    } else {
        None
    }
}

/// Pre-compile regexes for all actions.
/// Call after loading settings, restoring reload state, or bulk action updates.
pub fn compile_all_action_regexes(actions: &mut [Action]) {
    for action in actions.iter_mut() {
        action.compile_regex();
    }
}

/// Split action command string by semicolons, handling escaped semicolons (\;)
pub fn split_action_commands(command: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&';') {
            // Escaped semicolon - add literal semicolon
            chars.next(); // consume the semicolon
            current.push(';');
        } else if c == ';' {
            // Command separator
            let trimmed = current.trim().to_string();
            if !trimmed.is_empty() {
                result.push(trimmed);
            }
            current.clear();
        } else {
            current.push(c);
        }
    }

    // Don't forget the last command
    let trimmed = current.trim().to_string();
    if !trimmed.is_empty() {
        result.push(trimmed);
    }

    result
}

/// Substitute action arguments ($1-$9, $*) in a command string
/// args_str is the space-separated arguments passed to the action
pub fn substitute_action_args(command: &str, args_str: &str) -> String {
    // Split args into words
    let args: Vec<&str> = args_str.split_whitespace().collect();

    let mut result = String::with_capacity(command.len() + args_str.len());
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '$' {
            if let Some(&next) = chars.peek() {
                if next == '*' {
                    // $* - all arguments
                    chars.next();
                    result.push_str(args_str);
                } else if next.is_ascii_digit() && next != '0' {
                    // $1-$9
                    chars.next();
                    let idx = (next as usize) - ('1' as usize);
                    if idx < args.len() {
                        result.push_str(args[idx]);
                    }
                    // If arg doesn't exist, substitute with nothing
                } else {
                    // Not a substitution pattern, keep the $
                    result.push(c);
                }
            } else {
                // $ at end of string
                result.push(c);
            }
        } else {
            result.push(c);
        }
    }

    result
}

/// Splits an action's `command` field into sub-commands, substitutes `$1`-`$9`/`$*` with
/// `args`, and filters out any resulting `/gag` or `/substitute` invocation — manually invoking
/// an action must never toggle a gag, or rewrite the next line, as a side effect. Shared by all three `Command::ActionCommand` dispatch
/// sites (console/master-WS/daemon): each site still owns how it executes and displays the
/// result of each returned command string, since that part differs by transport (TF result
/// dispatch, `ClayCommand` handling, gating) — this only consolidates the identical
/// preprocessing step that used to be hand-copied at each site.
pub fn action_commands_to_run(action: &Action, args: &str) -> Vec<String> {
    split_action_commands(&action.command)
        .into_iter()
        .map(|cmd| substitute_action_args(&cmd, args))
        .filter(|cmd| !(cmd.eq_ignore_ascii_case("/gag") || cmd.to_lowercase().starts_with("/gag ")))
        // Invoked by hand there is no line to rewrite, and TF's /substitute would wait
        // for the next line from the MUD.
        .filter(|cmd| substitute_command_text(cmd).is_none())
        .collect()
}

/// Substitute pattern captures ($0-$9) in a command string
/// $0 is the entire match, $1-$9 are capture groups
/// captures[0] is the full match, captures[1..] are the groups
pub fn substitute_pattern_captures(command: &str, captures: &[&str]) -> String {
    let mut result = String::with_capacity(command.len() * 2);
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '$' {
            if let Some(&next) = chars.peek() {
                if next.is_ascii_digit() {
                    // $0-$9
                    chars.next();
                    let idx = (next as usize) - ('0' as usize);
                    if idx < captures.len() {
                        result.push_str(captures[idx]);
                    }
                    // If capture doesn't exist, substitute with nothing
                } else if next == '*' {
                    // $* - keep as-is for manual arg substitution later
                    result.push(c);
                } else {
                    // Not a substitution pattern, keep the $
                    result.push(c);
                }
            } else {
                // $ at end of string
                result.push(c);
            }
        } else {
            result.push(c);
        }
    }

    result
}

/// Result of checking action triggers on a line
pub struct ActionTriggerResult {
    pub should_gag: bool,           // If true, suppress the line from output
    pub commands: Vec<String>,      // Commands to execute
    pub highlight_color: Option<String>, // If Some, highlight the line with this color
    /// Mirrors `Action::suppress_blanks` on the action that fired: the caller should gag the
    /// blank lines that follow. Independent of `should_gag` - an action may want the blanks
    /// gone while keeping the line itself visible.
    pub suppress_blanks: bool,
    /// The action's `/substitute <text>`: the matched line is shown rewritten, in place,
    /// keeping what the MUD sent as `OutputLine::original` (F2 and `/recall -ao` show it).
    pub substitute: Option<ActionSubstitute>,
}

/// An action's `/substitute <text>`, handled like `/gag`: never run as a command (TF's
/// `/substitute` run after the packet would rewrite whatever line came next), but applied
/// to the line that matched. `template` is the text after `/substitute `, its `$0`-`$9`
/// standing for the captures; `build` puts each capture back in the colours it had.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionSubstitute {
    pub template: String,
    /// Byte ranges of `$0`-`$9` in the line without escape codes (`None`: no such group,
    /// or it didn't take part in the match).
    pub spans: Vec<Option<(usize, usize)>>,
}

impl ActionSubstitute {
    /// The rewritten line, from `line` (the line as received, escape codes and all): the
    /// template's text as written, each `$N` the capture copied out of `line` with its
    /// colours (`util::ansi_span`). `$` before anything but a digit stays a `$`.
    pub fn build(&self, line: &str) -> String {
        let mut out = String::with_capacity(self.template.len() + line.len());
        let mut chars = self.template.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '$' {
                if let Some(d) = chars.peek().and_then(|n| n.to_digit(10)) {
                    chars.next();
                    if let Some(Some((start, end))) = self.spans.get(d as usize) {
                        out.push_str(&crate::util::ansi_span(line, *start, *end));
                    }
                    continue;
                }
            }
            out.push(c);
        }
        out
    }
}

/// `/substitute <text>` (or a bare `/substitute`, which empties the line) as an action's
/// command: the text, else `None` for any other command.
pub(crate) fn substitute_command_text(cmd: &str) -> Option<&str> {
    const NAME: &str = "/substitute";
    let head = cmd.get(..NAME.len())?;
    if !head.eq_ignore_ascii_case(NAME) {
        return None;
    }
    match &cmd[NAME.len()..] {
        "" => Some(""),
        rest if rest.starts_with(' ') => Some(&rest[1..]),
        _ => None,
    }
}

/// Convert a wildcard pattern (* and ?) to a regex pattern
/// Supports \* and \? to match literal asterisk and question mark
/// Normalizes quotes: any double quote matches all double quote variants,
/// any single quote matches all single quote variants
/// Each * and ? becomes a capture group for $1, $2, etc. substitution
pub fn wildcard_to_regex(pattern: &str) -> String {
    // Wildcard patterns must match the entire line (anchored at start and end)
    let mut regex = String::with_capacity(pattern.len() * 2 + 2);
    regex.push('^');
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                // Check for escape sequences
                match chars.peek() {
                    Some('*') | Some('?') | Some('\\') => {
                        // Escaped wildcard or backslash - treat as literal
                        let escaped = chars.next().unwrap();
                        regex.push('\\');
                        regex.push(escaped);
                    }
                    _ => {
                        // Lone backslash - escape it for regex
                        regex.push_str("\\\\");
                    }
                }
            }
            // Wildcards become capture groups for $1, $2, etc.
            '*' => regex.push_str("(.*)"),
            '?' => regex.push_str("(.)"),
            // Normalize double quotes: " (U+0022), \u{201C} (U+201C), \u{201D} (U+201D)
            '"' | '\u{201C}' | '\u{201D}' => {
                regex.push_str("[\"\u{201C}\u{201D}]");
            }
            // Normalize single quotes: ' (U+0027), \u{2018} (U+2018), \u{2019} (U+2019)
            '\'' | '\u{2018}' | '\u{2019}' => {
                regex.push_str("['\u{2018}\u{2019}]");
            }
            // Escape regex special characters
            '.' | '+' | '^' | '$' | '|' | '(' | ')' | '[' | ']' | '{' | '}' => {
                regex.push('\\');
                regex.push(c);
            }
            _ => regex.push(c),
        }
    }
    regex.push('$');
    regex
}

/// `/recall -t` with no format of its own: the date and the time (user request
/// 2026-10-30). TinyFugue's default is `%time_format` (`%H:%M`).
pub const RECALL_TIME_FORMAT: &str = "%m/%d/%y %H:%M:%S";

/// Execute recall command with options, returning the list of matching lines
pub fn execute_recall<L: std::borrow::Borrow<OutputLine>>(opts: &tf::RecallOptions, output_lines: &[L], show_tags: bool) -> Vec<String> {
    execute_recall_with_source(opts, output_lines, show_tags)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// `execute_recall` plus, per match, whether the line it came from was archive-sourced
/// (`OutputLine::archive_sourced`). `/recall -D` searches the archive and the live buffer
/// together, so a single result block can contain both, and the caller needs to know which
/// is which to pick the 🛢️ or ✨ prefix.
///
/// `output_lines` is whatever holds the lines (`&[OutputLine]`, or `&[&OutputLine]` so the
/// App can search a world's buffer without copying it). Two passes: the first decides which
/// lines match, stripping each into one reused buffer; only the lines shown (the matches and
/// their `-A/-B/-C` context) are then made into display text - building it for every line
/// searched, `-t`'s local-time formatting included, was most of a /recall's work.
pub fn execute_recall_with_source<L: std::borrow::Borrow<OutputLine>>(opts: &tf::RecallOptions, output_lines: &[L], show_tags: bool) -> Vec<(String, bool)> {
    use tf::{RecallMatchStyle, RecallRange};

    // Build regex from pattern based on match style
    let regex = opts.pattern.as_ref().map(|pattern| {
        let regex_pattern = match opts.match_style {
            RecallMatchStyle::Simple => {
                // Simple: escape everything, just substring match
                regex::escape(pattern)
            }
            RecallMatchStyle::Glob => {
                // Glob: convert wildcards to regex
                wildcard_to_regex(pattern)
            }
            RecallMatchStyle::Regexp => {
                // Regexp: use as-is
                pattern.clone()
            }
        };
        regex::RegexBuilder::new(&regex_pattern)
            .case_insensitive(true)
            .build()
    });

    // Determine line range based on RecallRange
    let (start_idx, end_idx) = match &opts.range {
        RecallRange::All => (0, output_lines.len()),
        RecallRange::Last(n) => {
            let start = output_lines.len().saturating_sub(*n);
            (start, output_lines.len())
        }
        RecallRange::LastMatching(_n) => {
            // Will be handled specially below - get last n MATCHING lines
            (0, output_lines.len())
        }
        RecallRange::Range(x, y) => {
            // x and y are 1-based line numbers
            let start = x.saturating_sub(1).min(output_lines.len());
            let end = (*y).min(output_lines.len());
            (start, end)
        }
        RecallRange::Previous(n) => {
            // -y means yth previous line
            let idx = output_lines.len().saturating_sub(*n);
            (idx, idx + 1)
        }
        RecallRange::After(x) => {
            // x- means lines after x (1-based)
            let start = x.saturating_sub(1).min(output_lines.len());
            (start, output_lines.len())
        }
        // Time ranges are checked line by line (`time_window` below), not sliced: a line
        // /recordline -t recorded carries its own time, out of order with its neighbours.
        RecallRange::TimePeriod(_) | RecallRange::TimeRange(..) => (0, output_lines.len()),
    };

    // Every line that passes the source/gag filters, in buffer order - the pool -An/-Bn/-Cn
    // context is drawn from (real tf: context comes from the SAME history the match search
    // itself covers, clipped to the requested <range>, not the whole unfiltered buffer -
    // verified directly against real tf: -A/-B/-C never pulled a context line from outside
    // an explicit x-y <range>'s own bounds). `is_match` is precomputed here too so it can
    // drive both plain (no -A/-B/-C) and context-expanded selection below without
    // rerunning the regex.
    struct EligibleLine<'a> {
        line: &'a OutputLine,
        /// Its index in `output_lines`, for `#`.
        abs_idx: usize,
        is_match: bool,
    }

    let mut eligible: Vec<EligibleLine> = Vec::new();
    // The range is clamped as slicing would clamp it (`Previous` past the end is empty).
    let lines_to_check = output_lines.get(start_idx..end_idx).unwrap_or(&[]);
    // /recall -a<attrs>: the display attributes to take off a line's own (`g`, showing
    // gagged lines, is `show_gagged`).
    // `o` (-ao) is Clay's own letter, which TF's attribute grammar refuses.
    let suppress = tf::TfAttributes::parse(&opts.suppress_attrs.replace('o', "")).ok().filter(|a| {
        a.bold || a.underline || a.reverse || a.hilite || a.error || a.warning || a.fg.is_some() || a.bg.is_some()
    });
    let now = std::time::SystemTime::now();
    let time_window = match &opts.range {
        // Lines within the last `secs` seconds
        RecallRange::TimePeriod(secs) => Some((now - std::time::Duration::from_secs_f64(*secs), now)),
        // Lines between two time periods
        RecallRange::TimeRange(start_secs, end_secs) => Some((
            now - std::time::Duration::from_secs_f64(*start_secs),
            now - std::time::Duration::from_secs_f64(*end_secs),
        )),
        _ => None,
    };
    // The text each line is matched against, stripped into this one buffer.
    let mut plain_buf = String::new();

    for (rel_idx, line) in lines_to_check.iter().enumerate() {
        let line: &OutputLine = line.borrow();
        let abs_idx = start_idx + rel_idx;
        if let Some((from, to)) = time_window {
            if line.timestamp < from || line.timestamp > to {
                continue;
            }
        }

        // Skip gagged lines unless show_gagged is set. Captured user input carries
        // gagged:true purely as its invisibility mechanism (see OutputLine::is_input's doc
        // comment), NOT because an action gagged it - so -ag must not be required to
        // /recall it. The source match below is what decides whether input is in scope.
        // A line /recordline recorded is gagged the same way, purely to keep it off the
        // screen - it belongs to the history it was recorded into.
        if line.gagged && !line.is_input && line.hist.recorded.is_none() && !opts.show_gagged {
            continue;
        }

        // Filter by source: -w (default) = server only, -l = local only, -g = all
        match &opts.source {
            tf::RecallSource::Server => {
                // Default (no source flag): MUD server output only. Captured input is
                // from_server:false so it's already excluded via the from_server check;
                // the explicit is_input check is belt-and-braces so this stays correct if
                // input ever gains from_server:true for some reason.
                if line.is_input || !line.from_server {
                    continue;
                }
            }
            tf::RecallSource::Local => {
                // -l: client-generated output (TF output, system messages) AND everything
                // captured as input - both are from_server:false, so no extra check needed.
                // A line /recordline -g recorded is in the global history only.
                if line.from_server || line.hist.recorded == Some(crate::RecordScope::Global) {
                    continue;
                }
            }
            tf::RecallSource::Global => {
                // -g: server output + client-generated output + captured input.
            }
            tf::RecallSource::Input => {
                // -i: everything sent to the world as text input - typed commands PLUS
                // anything sent by triggers/actions, TF hooks, and /repeat batches (see
                // App::capture_sent_line, the single chokepoint that records all of
                // these). Was once "only what the user literally typed" and, before
                // that, an unconditional `continue` (dead code - /recall -i never
                // matched anything at all).
                if !line.is_input {
                    continue;
                }
            }
        }

        let is_match = match &regex {
            Some(Ok(re)) => {
                // -ao: a line a /substitute rewrote is matched as the MUD sent it; otherwise
                // as it is shown, rewritten (F2 changes neither). Visible text only: when
                // show_tags (F2) is off, without its MUD tag too.
                let source_text: &str = if opts.show_original { line.original_text() } else { &line.text };
                let untagged = if show_tags {
                    std::borrow::Cow::Borrowed(source_text)
                } else {
                    strip_mud_tag_cow(source_text)
                };
                let matched = re.is_match(strip_ansi_reuse(&untagged, &mut plain_buf));
                if opts.inverse_match { !matched } else { matched }
            }
            Some(Err(_)) => false, // Invalid regex
            None => true, // No pattern = match all
        };

        eligible.push(EligibleLine { line, abs_idx, is_match });
    }

    // A shown line's text, as /recall prints it.
    let display = |line: &OutputLine, abs_idx: usize| -> String {
        let source_text: &str = if opts.show_original { line.original_text() } else { &line.text };
        // -a<attrs> (besides g): TF shows the line without those of its own attributes.
        // The attributes kept are the shown text's, so an original is shown as it came.
        let text = match (&suppress, &line.tf_attrs) {
            _ if opts.show_original && line.original.is_some() => std::borrow::Cow::Borrowed(source_text),
            (Some(suppress), Some(own)) => own.without(suppress).map(std::borrow::Cow::Owned)
                .unwrap_or(std::borrow::Cow::Borrowed(line.text.as_str())),
            _ => std::borrow::Cow::Borrowed(line.text.as_str()),
        };
        let mut display_line = if show_tags {
            text.into_owned()
        } else {
            strip_mud_tag(&text)
        };

        // Mark captured user input so it's visually distinguishable from world output
        // and client notices in mixed -l/-g results - applied at render time only,
        // never baked into OutputLine.text (see INPUT_LINE_PREFIX's doc comment in
        // main.rs). Before the -t/# prefixes below, so the result reads
        // "12: [14:22:01] » north".
        if line.is_input {
            display_line = format!("{}{}", crate::INPUT_LINE_PREFIX, display_line);
        }

        // Add timestamp if requested, honoring the optional -t[format] (default
        // RECALL_TIME_FORMAT)
        if opts.show_timestamps {
            let epoch_secs = line.timestamp.duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0) as i64;
            let lt = crate::util::local_time_from_epoch(epoch_secs);
            let fmt = opts.timestamp_format.as_deref().unwrap_or(RECALL_TIME_FORMAT);
            let ts_str = crate::util::format_local_time(&lt, fmt);
            display_line = format!("[{}] {}", ts_str, display_line);
        }

        // Add line number if requested
        if opts.show_line_numbers {
            display_line = format!("{}: {}", abs_idx + 1, display_line);
        }
        display_line
    };
    // shows_archive_prefix(), not archive_sourced alone: the live buffer can already hold
    // archive text that Page Up prepended (from_archive), and it must report as archived
    // here or the same line renders 🛢️ in the buffer and ✨ in the recall of it.
    let shown = |l: &EligibleLine| (display(l.line, l.abs_idx), l.line.shows_archive_prefix());

    let mut match_positions: Vec<usize> = eligible.iter()
        .enumerate()
        .filter(|(_, l)| l.is_match)
        .map(|(pos, _)| pos)
        .collect();

    // Handle LastMatching - keep only last N matches
    if let RecallRange::LastMatching(n) = &opts.range {
        let skip = match_positions.len().saturating_sub(*n);
        match_positions = match_positions.into_iter().skip(skip).collect();
    }

    if opts.context_before == 0 && opts.context_after == 0 {
        return match_positions.into_iter()
            .map(|pos| shown(&eligible[pos]))
            .collect();
    }

    // -An/-Bn/-Cn: expand each match into an inclusive [start, end] window within
    // `eligible`, then merge overlapping/adjacent windows so a run of nearby matches
    // becomes one contiguous block instead of repeating shared lines. Real tf: "groups of
    // lines that are not adjacent in history will be separated by '--'."
    let last_idx = eligible.len().saturating_sub(1);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for pos in match_positions {
        let start = pos.saturating_sub(opts.context_before);
        let end = (pos + opts.context_after).min(last_idx);
        match ranges.last_mut() {
            Some((_, prev_end)) if start <= *prev_end + 1 => {
                *prev_end = (*prev_end).max(end);
            }
            _ => ranges.push((start, end)),
        }
    }

    let mut result: Vec<(String, bool)> = Vec::new();
    for (i, (start, end)) in ranges.into_iter().enumerate() {
        if i > 0 {
            // Separator between non-adjacent groups - Clay's own text, not a recalled
            // line, so it is never archive-sourced (matches "No matches"'s own convention).
            result.push(("--".to_string(), false));
        }
        for line in &eligible[start..=end] {
            result.push(shown(line));
        }
    }
    result
}

/// Check if a line matches any action triggers.
///
/// For each eligible action, patterns are tested in list order.  The **first**
/// matching pattern fires the action once and supplies capture groups `$0..$9`.
/// Returns `None` if no action matched.
pub fn check_action_triggers(
    line: &str,
    world_name: &str,
    actions: &[Action],
) -> Option<ActionTriggerResult> {
    // Strip ANSI codes for pattern matching
    check_action_triggers_plain(&strip_ansi_codes(line), world_name, actions)
}

/// `check_action_triggers` for a line already stripped of its escape codes: the server
/// strips each line once and hands the same text to the TF triggers (`process_triggers`).
pub fn check_action_triggers_plain(
    plain_line: &str,
    world_name: &str,
    actions: &[Action],
) -> Option<ActionTriggerResult> {
    for action in actions {
        // Skip disabled actions
        if !action.enabled {
            continue;
        }

        // Skip actions with no patterns (manual /name only)
        if action.patterns.is_empty() {
            continue;
        }

        // Check if world matches (empty or comma-list = eligible worlds, case-insensitive)
        if !action_matches_world(&action.world, world_name) {
            continue;
        }

        // The whole line, or without its MUSH tag (Ignore Nospoof). `tag_len`: what was cut.
        let text = match_text(plain_line, action.ignore_nospoof);
        let tag_len = plain_line.len() - text.len();

        // Test each pattern in order; first match fires the action
        for mp in &action.patterns {
            if let Some(ref regex) = mp.compiled_regex {
                // Nearly every line matches nearly no action: `is_match` answers that
                // without the capture-group search `captures` runs (and its allocation).
                if !regex.is_match(text) {
                    continue;
                }
                if let Some(caps) = regex.captures(text) {
                    // Extract capture groups: $0 is full match, $1-$9 are groups
                    let captures: Vec<&str> = caps.iter()
                        .map(|m| m.map(|m| m.as_str()).unwrap_or(""))
                        .collect();

                    let commands = split_action_commands(&action.command);
                    let should_gag = commands.iter().any(|cmd|
                        cmd.eq_ignore_ascii_case("/gag") || cmd.to_lowercase().starts_with("/gag ")
                    );

                    // Check for /highlight command and extract color
                    let highlight_color = commands.iter().find_map(|cmd| {
                        let lower = cmd.to_lowercase();
                        if lower == "/highlight" {
                            Some(String::new()) // No color specified, use default
                        } else if lower.starts_with("/highlight ") {
                            Some(cmd[11..].trim().to_string()) // Extract color after "/highlight "
                        } else {
                            None
                        }
                    });

                    // `/substitute <text>` rewrites this line (the last one wins). It is
                    // not a command to run: run after the packet, TF's /substitute would
                    // rewrite whichever line arrived next.
                    let substitute = commands.iter().rev()
                        .find_map(|cmd| substitute_command_text(cmd))
                        .map(|template| ActionSubstitute {
                            template: template.to_string(),
                            spans: caps.iter().map(|m| m.map(|m| (m.start() + tag_len, m.end() + tag_len))).collect(),
                        });

                    // Filter out /gag, /highlight and /substitute, then substitute captures
                    // in commands
                    let filtered_commands: Vec<String> = commands.into_iter()
                        .filter(|cmd| {
                            let lower = cmd.to_lowercase();
                            !lower.eq_ignore_ascii_case("/gag")
                                && !lower.starts_with("/gag ")
                                && lower != "/highlight"
                                && !lower.starts_with("/highlight ")
                                && substitute_command_text(cmd).is_none()
                        })
                        .map(|cmd| substitute_pattern_captures(&cmd, &captures))
                        .collect();

                    return Some(ActionTriggerResult {
                        should_gag,
                        commands: filtered_commands,
                        highlight_color,
                        suppress_blanks: action.suppress_blanks,
                        substitute,
                    });
                }
            }
        }
    }

    None
}

/// Pre-compile action patterns into regexes for a specific world.
/// Flattens across all patterns of all eligible actions.
/// Each comes with its action's Ignore Nospoof. Call once before iterating over lines, not
/// per-line.
pub fn compile_action_patterns(
    world_name: &str,
    actions: &[Action],
) -> Vec<(Regex, bool)> {
    let mut compiled = Vec::new();
    for action in actions {
        if !action.enabled {
            continue;
        }
        if !action_matches_world(&action.world, world_name) {
            continue;
        }
        for mp in &action.patterns {
            if let Some(ref regex) = mp.compiled_regex {
                compiled.push((regex.clone(), action.ignore_nospoof));
            }
        }
    }
    compiled
}

/// Check if a line matches any pre-compiled action pattern (for highlighting)
pub fn line_matches_compiled_patterns(
    line: &str,
    patterns: &[(Regex, bool)],
) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let plain_line = strip_ansi_codes(line);
    let untagged = match_text(&plain_line, true);
    patterns.iter().any(|(regex, ignore_nospoof)| regex.is_match(if *ignore_nospoof { untagged } else { &plain_line }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- /recall -t ---

    #[test]
    fn test_recall_t_defaults_to_date_and_time() {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_793_400_000);
        let lines = vec![OutputLine::new_with_timestamp("hello there".to_string(), at, 1)];
        let mut opts = tf::RecallOptions { show_timestamps: true, ..Default::default() };
        let out = execute_recall(&opts, &lines, false);
        let dated = regex::Regex::new(r"^\[\d\d/\d\d/\d\d \d\d:\d\d:\d\d\] hello there$").unwrap();
        assert!(out.len() == 1 && dated.is_match(&out[0]), "{out:?}");
        // The same moment as the local clock writes it.
        let expected = crate::util::format_local_time(&crate::util::local_time_from_epoch(1_793_400_000), "%m/%d/%y %H:%M:%S");
        assert_eq!(out[0], format!("[{expected}] hello there"));
        // An explicit format still wins.
        opts.timestamp_format = Some("%H:%M".to_string());
        let out = execute_recall(&opts, &lines, false);
        assert!(regex::Regex::new(r"^\[\d\d:\d\d\] hello there$").unwrap().is_match(&out[0]), "{out:?}");
    }

    // --- split_action_commands ---

    #[test]
    fn test_split_single_command() {
        assert_eq!(split_action_commands("say hello"), vec!["say hello"]);
    }

    #[test]
    fn test_split_multiple_commands() {
        assert_eq!(
            split_action_commands("say hello; wave; smile"),
            vec!["say hello", "wave", "smile"]
        );
    }

    #[test]
    fn test_split_escaped_semicolon() {
        assert_eq!(
            split_action_commands("say hello\\; world; wave"),
            vec!["say hello; world", "wave"]
        );
    }

    #[test]
    fn test_split_empty_segments() {
        // Empty segments between semicolons should be skipped
        assert_eq!(split_action_commands("say hi;;wave"), vec!["say hi", "wave"]);
    }

    #[test]
    fn test_split_empty_string() {
        let result: Vec<String> = Vec::new();
        assert_eq!(split_action_commands(""), result);
    }

    #[test]
    fn test_split_whitespace_trimming() {
        assert_eq!(
            split_action_commands("  say hi  ;  wave  "),
            vec!["say hi", "wave"]
        );
    }

    // --- substitute_action_args ---

    #[test]
    fn test_substitute_args_positional() {
        assert_eq!(
            substitute_action_args("say $1 to $2", "hello world"),
            "say hello to world"
        );
    }

    #[test]
    fn test_substitute_args_star() {
        assert_eq!(
            substitute_action_args("say $*", "hello world"),
            "say hello world"
        );
    }

    #[test]
    fn test_substitute_args_missing() {
        // Missing args substitute to nothing
        assert_eq!(
            substitute_action_args("say $1 $2 $3", "only one"),
            "say only one "
        );
    }

    #[test]
    fn test_substitute_args_no_substitution() {
        assert_eq!(
            substitute_action_args("plain text", "args"),
            "plain text"
        );
    }

    #[test]
    fn test_substitute_args_dollar_at_end() {
        assert_eq!(substitute_action_args("cost $", ""), "cost $");
    }

    #[test]
    fn test_substitute_args_dollar_zero_not_substituted() {
        // $0 is not substituted by substitute_action_args (only by pattern captures)
        assert_eq!(substitute_action_args("$0", "hello"), "$0");
    }

    // --- substitute_pattern_captures ---

    #[test]
    fn test_substitute_captures_basic() {
        let captures = vec!["full match", "group1", "group2"];
        assert_eq!(
            substitute_pattern_captures("got $1 and $2 from $0", &captures),
            "got group1 and group2 from full match"
        );
    }

    #[test]
    fn test_substitute_captures_missing() {
        let captures = vec!["match", "one"];
        assert_eq!(
            substitute_pattern_captures("$1 $2 $3", &captures),
            "one  "
        );
    }

    #[test]
    fn test_substitute_captures_star_preserved() {
        // $* should be preserved (not consumed) for later action arg substitution
        let captures = vec!["match"];
        assert_eq!(
            substitute_pattern_captures("$0 $*", &captures),
            "match $*"
        );
    }

    // --- wildcard_to_regex ---

    #[test]
    fn test_wildcard_star() {
        let re = Regex::new(&wildcard_to_regex("*hello*")).unwrap();
        assert!(re.is_match("say hello world"));
        assert!(!re.is_match("say goodbye"));
    }

    #[test]
    fn test_wildcard_question() {
        let re = Regex::new(&wildcard_to_regex("h?llo")).unwrap();
        assert!(re.is_match("hello"));
        assert!(re.is_match("hallo"));
        assert!(!re.is_match("hllo"));
    }

    #[test]
    fn test_wildcard_escaped() {
        let re = Regex::new(&wildcard_to_regex("what\\?")).unwrap();
        assert!(re.is_match("what?"));
        assert!(!re.is_match("whatx"));
    }

    #[test]
    fn test_wildcard_escaped_star() {
        let re = Regex::new(&wildcard_to_regex("5\\*5")).unwrap();
        assert!(re.is_match("5*5"));
        assert!(!re.is_match("5x5"));
    }

    #[test]
    fn test_wildcard_captures() {
        let re = Regex::new(&wildcard_to_regex("* tells you: *")).unwrap();
        let caps = re.captures("Bob tells you: Hello there").unwrap();
        assert_eq!(caps.get(1).unwrap().as_str(), "Bob");
        assert_eq!(caps.get(2).unwrap().as_str(), "Hello there");
    }

    #[test]
    fn test_wildcard_regex_special_chars_escaped() {
        // Regex special chars like . + should be escaped
        let re = Regex::new(&wildcard_to_regex("file.txt")).unwrap();
        assert!(re.is_match("file.txt"));
        assert!(!re.is_match("filextxt"));
    }

    #[test]
    fn test_wildcard_curly_quotes_normalized() {
        let re = Regex::new(&wildcard_to_regex("say \"hello\"")).unwrap();
        assert!(re.is_match("say \"hello\""));
        assert!(re.is_match("say \u{201C}hello\u{201D}")); // curly double quotes
    }

    // --- Action compile_regex() ---

    #[test]
    fn test_action_compile_regexp() {
        let mut action = Action {
            patterns: vec![MatchPattern { pattern: "^You say".to_string(), compiled_regex: None }],
            match_type: MatchType::Regexp,
            enabled: true,
            ..Action::default()
        };
        action.compile_regex();
        assert_eq!(action.patterns.len(), 1);
        assert!(action.patterns[0].compiled_regex.is_some());
        assert!(action.patterns[0].compiled_regex.as_ref().unwrap().is_match("You say hello"));
    }

    #[test]
    fn test_action_compile_wildcard() {
        let mut action = Action {
            patterns: vec![MatchPattern { pattern: "*tells you*".to_string(), compiled_regex: None }],
            match_type: MatchType::Wildcard,
            enabled: true,
            ..Action::default()
        };
        action.compile_regex();
        assert_eq!(action.patterns.len(), 1);
        assert!(action.patterns[0].compiled_regex.is_some());
        assert!(action.patterns[0].compiled_regex.as_ref().unwrap().is_match("Bob tells you hello"));
    }

    #[test]
    fn test_action_compile_disabled() {
        let mut action = Action {
            patterns: vec![MatchPattern { pattern: "test".to_string(), compiled_regex: None }],
            enabled: false,
            ..Action::default()
        };
        action.compile_regex();
        // Disabled: pattern exists in list but compiled_regex is None
        assert_eq!(action.patterns.len(), 1);
        assert!(action.patterns[0].compiled_regex.is_none());
    }

    #[test]
    fn test_action_compile_empty_pattern() {
        let mut action = Action {
            patterns: vec![MatchPattern { pattern: String::new(), compiled_regex: None }],
            enabled: true,
            ..Action::default()
        };
        action.compile_regex();
        // An empty pattern never matches.
        assert_eq!(action.patterns.len(), 1);
        assert!(action.patterns[0].compiled_regex.is_none());
    }

    #[test]
    fn test_comma_separated_world_list_fires_in_every_listed_world() {
        // Regression guard: a `world=a,b` action must trigger in BOTH worlds, not
        // just the first one listed. Exercises the real settings.dat loader so the
        // `\e` unescaping and the `pattern.N.text` keys are covered too.
        let conf = concat!(
            "[action:brig_dump]\n",
            "world=brig,haven\n",
            "match_type=wildcard\n",
            "pattern.0.text= -\\e> Starting Daily Backup*\n",
            "pattern.1.text= -\\e> Validating all rooms\n",
            "command=/gag\n",
            "suppress_blanks=true\n",
        );
        let mut app = crate::App::new();
        crate::persistence::load_settings_from_str(&mut app, conf);
        crate::compile_all_action_regexes(&mut app.settings.actions);
        let acts = &app.settings.actions;

        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].world, "brig,haven", "the comma list must survive loading verbatim");
        assert_eq!(acts[0].patterns.len(), 2);
        // `\e` in settings.dat is an escaped '=' (see unescape_action_value), so the
        // stored pattern is the MUD's literal " -=> " prefix.
        assert_eq!(acts[0].patterns[0].pattern, " -=> Starting Daily Backup*");

        for line in [" -=> Starting Daily Backup now", " -=> Validating all rooms"] {
            for world in ["brig", "haven", "BRIG", "Haven"] {
                let hit = check_action_triggers(line, world, acts);
                assert!(hit.is_some(), "{line:?} must fire in world {world:?}");
                assert!(hit.unwrap().should_gag, "/gag must be reported for {world:?}");
            }
            assert!(
                check_action_triggers(line, "elsewhere", acts).is_none(),
                "{line:?} must NOT fire in a world outside the list"
            );
        }
    }

    #[test]
    fn test_only_the_first_matching_action_fires() {
        // check_action_triggers returns on the first match in list order, so an
        // earlier action that also matches shadows every later one for that line.
        // This is what makes a multi-world action look like it "only works on one
        // world" when a world-specific action happens to sit above it.
        let mut first = Action::new();
        first.name = "shadower".to_string();
        first.world = "haven".to_string();
        first.match_type = MatchType::Wildcard;
        first.patterns = vec![MatchPattern { pattern: "*Daily Backup*".to_string(), compiled_regex: None }];
        first.command = "/echo shadowed".to_string();

        let mut second = Action::new();
        second.name = "brig_dump".to_string();
        second.world = "brig,haven".to_string();
        second.match_type = MatchType::Wildcard;
        second.patterns = vec![MatchPattern { pattern: "*Daily Backup*".to_string(), compiled_regex: None }];
        second.command = "/gag".to_string();

        let mut actions = vec![first, second];
        compile_all_action_regexes(&mut actions);

        let line = " -=> Starting Daily Backup now";
        // In brig only the second is eligible, so it gags.
        assert!(check_action_triggers(line, "brig", &actions).unwrap().should_gag);
        // In haven the earlier action wins and nothing is gagged — the reported symptom.
        assert!(!check_action_triggers(line, "haven", &actions).unwrap().should_gag);
    }

    #[test]
    fn test_compile_all_action_regexes() {
        let mut actions = vec![
            Action { patterns: vec![MatchPattern { pattern: "test1".to_string(), compiled_regex: None }], enabled: true, ..Action::default() },
            Action { patterns: vec![MatchPattern { pattern: "test2".to_string(), compiled_regex: None }], enabled: false, ..Action::default() },
            Action { patterns: vec![MatchPattern { pattern: "test3".to_string(), compiled_regex: None }], enabled: true, ..Action::default() },
        ];
        compile_all_action_regexes(&mut actions);
        assert!(actions[0].patterns[0].compiled_regex.is_some());
        assert!(actions[1].patterns[0].compiled_regex.is_none()); // disabled
        assert!(actions[2].patterns[0].compiled_regex.is_some());
    }

    // --- check_action_triggers ---

    fn make_action(name: &str, pattern: &str, command: &str, match_type: MatchType) -> Action {
        let mut a = Action {
            name: name.to_string(),
            patterns: vec![MatchPattern { pattern: pattern.to_string(), compiled_regex: None }],
            command: command.to_string(),
            match_type,
            enabled: true,
            ..Action::default()
        };
        a.compile_regex();
        a
    }

    #[test]
    fn test_trigger_regexp_match() {
        let actions = vec![make_action("test", r"^You say", "nod", MatchType::Regexp)];
        let result = check_action_triggers("You say hello", "", &actions);
        assert!(result.is_some());
        assert_eq!(result.unwrap().commands, vec!["nod"]);
    }

    #[test]
    fn test_trigger_wildcard_match() {
        let actions = vec![make_action("test", "*tells you*", "nod", MatchType::Wildcard)];
        let result = check_action_triggers("Bob tells you hi", "", &actions);
        assert!(result.is_some());
        assert_eq!(result.unwrap().commands, vec!["nod"]);
    }

    #[test]
    fn test_trigger_no_match() {
        let actions = vec![make_action("test", "zzzzz", "nod", MatchType::Regexp)];
        let result = check_action_triggers("Hello world", "", &actions);
        assert!(result.is_none());
    }

    #[test]
    fn test_trigger_case_insensitive() {
        let actions = vec![make_action("test", "hello", "nod", MatchType::Regexp)];
        let result = check_action_triggers("HELLO WORLD", "", &actions);
        assert!(result.is_some());
    }

    /// `suppress_blanks` is independent of `/gag`: an action may want the padding blanks gone
    /// while keeping the matched line itself visible.
    #[test]
    fn test_trigger_reports_suppress_blanks() {
        let mut action = make_action("test", "spam", "say hi", MatchType::Regexp);
        action.suppress_blanks = true;
        let result = check_action_triggers("spam message", "", &[action]).unwrap();
        assert!(result.suppress_blanks, "the flag must reach the caller so it can arm the counter");
        assert!(!result.should_gag, "suppress_blanks must not imply gagging the matched line");

        // Default off, and a non-matching line reports nothing at all.
        let plain = make_action("test", "spam", "say hi", MatchType::Regexp);
        assert!(!plain.suppress_blanks, "must default off");
        let result = check_action_triggers("spam message", "", &[plain]).unwrap();
        assert!(!result.suppress_blanks);
    }

    #[test]
    fn test_trigger_gag_command() {
        let actions = vec![make_action("test", "spam", "/gag; say filtered", MatchType::Regexp)];
        let result = check_action_triggers("spam message", "", &actions).unwrap();
        assert!(result.should_gag);
        // /gag itself should be filtered from commands
        assert_eq!(result.commands, vec!["say filtered"]);
    }

    #[test]
    fn test_trigger_highlight_command() {
        let actions = vec![make_action("test", "important", "/highlight red", MatchType::Regexp)];
        let result = check_action_triggers("important message", "", &actions).unwrap();
        assert_eq!(result.highlight_color, Some("red".to_string()));
        // /highlight should be filtered from commands
        assert!(result.commands.is_empty());
    }

    #[test]
    fn test_trigger_capture_substitution() {
        let actions = vec![make_action(
            "test", r"(\w+) tells you: (.*)", "say Thanks, $1! Got: $2", MatchType::Regexp
        )];
        let result = check_action_triggers("Bob tells you: Hello", "", &actions).unwrap();
        assert_eq!(result.commands, vec!["say Thanks, Bob! Got: Hello"]);
    }

    #[test]
    fn test_trigger_wildcard_capture_substitution() {
        let actions = vec![make_action(
            "test", "* tells you: *", "say Thanks, $1!", MatchType::Wildcard
        )];
        let result = check_action_triggers("Bob tells you: Hello", "", &actions).unwrap();
        assert_eq!(result.commands, vec!["say Thanks, Bob!"]);
    }

    #[test]
    fn test_trigger_world_filter() {
        let mut action = make_action("test", "hello", "wave", MatchType::Regexp);
        action.world = "MyWorld".to_string();
        let actions = vec![action];

        // Should match when world matches (case-insensitive)
        assert!(check_action_triggers("hello", "myworld", &actions).is_some());
        // Should not match for a different world
        assert!(check_action_triggers("hello", "OtherWorld", &actions).is_none());
    }

    #[test]
    fn test_trigger_disabled_skipped() {
        let mut action = make_action("test", "hello", "wave", MatchType::Regexp);
        action.enabled = false;
        action.compile_regex(); // re-compile after disabling
        let actions = vec![action];
        assert!(check_action_triggers("hello", "", &actions).is_none());
    }

    #[test]
    fn test_trigger_empty_pattern_skipped() {
        let actions = vec![make_action("manual", "", "wave", MatchType::Regexp)];
        assert!(check_action_triggers("anything", "", &actions).is_none());
    }

    /// Ignore Nospoof (user report 2026-12-24): on, the line without its MUSH tag; off, the
    /// line as sent. F8's match follows, and `/substitute` still copies the right text.
    #[test]
    fn ignore_nospoof_matches_the_line_without_its_mush_tag() {
        let tagged = "\x1b[1m[Toobis(#32483)->Adrick]\x1b[0m <Public> SpamBot says, \"Research for you, Adrick. Ready?\"";
        let mut on = make_action("bot", "<Public> SpamBot says, \"*Adrick*\"", "say $1;/substitute <$1>", MatchType::Wildcard);
        assert!(on.ignore_nospoof, "on unless it was turned off");
        let f8 = |line: &str, a: &Action| line_matches_compiled_patterns(line, &compile_action_patterns("", std::slice::from_ref(a)));
        let hit = check_action_triggers(tagged, "", std::slice::from_ref(&on)).expect("matches without the tag");
        assert_eq!(hit.commands, ["say Research for you, "]);
        assert_eq!(strip_ansi_codes(&hit.substitute.unwrap().build(tagged)), "<Research for you, >");
        assert!(f8(tagged, &on));
        // A line with no tag matches either way; a tagged one only with it on.
        let bare = "<Public> SpamBot says, \"Hi Adrick\"";
        assert!(check_action_triggers(bare, "", std::slice::from_ref(&on)).is_some());
        on.ignore_nospoof = false;
        assert!(check_action_triggers(bare, "", std::slice::from_ref(&on)).is_some());
        assert!(check_action_triggers(tagged, "", std::slice::from_ref(&on)).is_none());
        assert!(!f8(tagged, &on));

        // A pattern that names the tag needs it off.
        let mut tag = make_action("tag", r"^\[Toobis\(", "look", MatchType::Regexp);
        assert!(check_action_triggers(tagged, "", std::slice::from_ref(&tag)).is_none());
        tag.ignore_nospoof = false;
        assert!(check_action_triggers(tagged, "", std::slice::from_ref(&tag)).is_some());
        assert!(f8(tagged, &tag));

        // An action from an older client's save has no such field: on.
        let old: Action = serde_json::from_str(r#"{"name":"a","world":"","patterns":[],"command":""}"#).unwrap();
        assert!(old.ignore_nospoof);
    }

    #[test]
    fn test_trigger_strips_ansi() {
        let actions = vec![make_action("test", "hello", "wave", MatchType::Regexp)];
        // Line with ANSI color codes should still match
        let result = check_action_triggers("\x1b[31mhello\x1b[0m", "", &actions);
        assert!(result.is_some());
    }

    // --- Multi-pattern tests ---

    #[test]
    fn test_multi_pattern_any_match_fires() {
        // Action with two regexp patterns: either one matching should fire
        let mut action = Action {
            name: "test".to_string(),
            command: "wave".to_string(),
            enabled: true,
            match_type: MatchType::Regexp,
            patterns: vec![
                MatchPattern { pattern: "^You wave".to_string(), compiled_regex: None },
                MatchPattern { pattern: "^Bob waves".to_string(), compiled_regex: None },
            ],
            ..Action::default()
        };
        action.compile_regex();

        assert!(check_action_triggers("You wave goodbye", "", &[action.clone()]).is_some());
        assert!(check_action_triggers("Bob waves at you", "", &[action.clone()]).is_some());
        assert!(check_action_triggers("Nothing happened", "", &[action]).is_none());
    }

    #[test]
    fn test_multi_pattern_first_match_supplies_captures() {
        // Pattern 1: regexp with capture; Pattern 2: also regexp with capture.
        // Line matches ONLY pattern 1 → $1 comes from pattern 1's groups.
        let mut action = Action {
            name: "test".to_string(),
            command: "say $1".to_string(),
            enabled: true,
            match_type: MatchType::Regexp,
            patterns: vec![
                MatchPattern {
                    pattern: r"^(\w+) waves".to_string(),
                    compiled_regex: None,
                },
                MatchPattern {
                    pattern: r"^(\w+) tells you".to_string(),
                    compiled_regex: None,
                },
            ],
            ..Action::default()
        };
        action.compile_regex();

        // "Bob waves" matches pattern 1 → $1 = "Bob"
        let result = check_action_triggers("Bob waves", "", &[action.clone()]).unwrap();
        assert_eq!(result.commands, vec!["say Bob"]);

        // "Alice tells you hello" doesn't match pattern 1; matches pattern 2 → $1 = "Alice"
        let result2 = check_action_triggers("Alice tells you hello", "", &[action]).unwrap();
        assert_eq!(result2.commands, vec!["say Alice"]);
    }

    #[test]
    fn test_multi_pattern_fires_once_not_twice() {
        // Even if both patterns match the same line, the action fires only once
        let mut action = Action {
            name: "test".to_string(),
            command: "nod".to_string(),
            enabled: true,
            match_type: MatchType::Regexp,
            patterns: vec![
                MatchPattern { pattern: "hello".to_string(), compiled_regex: None },
                MatchPattern { pattern: "world".to_string(), compiled_regex: None },
            ],
            ..Action::default()
        };
        action.compile_regex();

        // "hello world" matches both patterns but check_action_triggers returns Some once
        let result = check_action_triggers("hello world", "", &[action]);
        assert!(result.is_some()); // fired once (not None, not multiple)
    }

    #[test]
    fn test_multi_pattern_wildcard_action() {
        // Wildcard match type applies to all patterns
        let mut action = Action {
            name: "test".to_string(),
            command: "wave".to_string(),
            enabled: true,
            match_type: MatchType::Wildcard,
            patterns: vec![
                MatchPattern { pattern: "* arrives *".to_string(), compiled_regex: None },
                MatchPattern { pattern: "* departs *".to_string(), compiled_regex: None },
            ],
            ..Action::default()
        };
        action.compile_regex();

        assert!(check_action_triggers("Bob arrives from the north", "", &[action.clone()]).is_some());
        assert!(check_action_triggers("Bob departs to the south", "", &[action.clone()]).is_some());
        assert!(check_action_triggers("Nothing happens", "", &[action]).is_none());
    }

    #[test]
    fn test_display_pattern_first_pattern() {
        let action = Action {
            patterns: vec![
                MatchPattern { pattern: "first".to_string(), ..Default::default() },
                MatchPattern { pattern: "second".to_string(), ..Default::default() },
            ],
            ..Action::default()
        };
        assert_eq!(action.display_pattern(), "first");
    }

    #[test]
    fn test_display_pattern_empty() {
        let action = Action::default();
        assert_eq!(action.display_pattern(), "");
    }

    // --- compile_action_patterns / line_matches_compiled_patterns ---

    #[test]
    fn test_compiled_patterns_match() {
        let actions = vec![
            make_action("a", "hello", "", MatchType::Regexp),
            make_action("b", "*world*", "", MatchType::Wildcard),
        ];
        let patterns = compile_action_patterns("", &actions);
        assert_eq!(patterns.len(), 2);
        assert!(line_matches_compiled_patterns("hello there", &patterns));
        assert!(line_matches_compiled_patterns("big world here", &patterns));
        assert!(!line_matches_compiled_patterns("nothing here", &patterns));
    }

    #[test]
    fn test_compiled_patterns_empty() {
        let patterns: Vec<(Regex, bool)> = Vec::new();
        assert!(!line_matches_compiled_patterns("anything", &patterns));
    }

    #[test]
    fn test_compiled_patterns_world_filter() {
        let mut action = make_action("test", "hello", "", MatchType::Regexp);
        action.world = "MyWorld".to_string();
        let actions = vec![action];

        let patterns = compile_action_patterns("MyWorld", &actions);
        assert_eq!(patterns.len(), 1);

        let patterns = compile_action_patterns("Other", &actions);
        assert_eq!(patterns.len(), 0);
    }

    #[test]
    fn test_compiled_patterns_multi_pattern_action() {
        // An action with 2 patterns contributes 2 compiled regexes to the highlight set
        let mut action = Action {
            name: "test".to_string(),
            enabled: true,
            match_type: MatchType::Regexp,
            patterns: vec![
                MatchPattern { pattern: "hello".to_string(), compiled_regex: None },
                MatchPattern { pattern: "world".to_string(), compiled_regex: None },
            ],
            ..Action::default()
        };
        action.compile_regex();
        let actions = vec![action];

        let patterns = compile_action_patterns("", &actions);
        assert_eq!(patterns.len(), 2);
        assert!(line_matches_compiled_patterns("hello there", &patterns));
        assert!(line_matches_compiled_patterns("world peace", &patterns));
        assert!(!line_matches_compiled_patterns("nothing", &patterns));
    }

    // --- MatchType ---

    #[test]
    fn test_match_type_parse() {
        assert_eq!(MatchType::parse("Wildcard"), MatchType::Wildcard);
        assert_eq!(MatchType::parse("wildcard"), MatchType::Wildcard);
        assert_eq!(MatchType::parse("Regexp"), MatchType::Regexp);
        assert_eq!(MatchType::parse("anything_else"), MatchType::Regexp);
    }

    #[test]
    fn test_match_type_as_str() {
        assert_eq!(MatchType::Regexp.as_str(), "Regexp");
        assert_eq!(MatchType::Wildcard.as_str(), "Wildcard");
    }

    // --- action_commands_to_run ---

    #[test]
    fn test_action_commands_to_run_splits_substitutes_and_filters_gag() {
        let action = Action {
            command: "say hello $1; /gag; look $2".to_string(),
            ..Action::default()
        };
        let result = action_commands_to_run(&action, "world here");
        assert_eq!(result, vec!["say hello world".to_string(), "look here".to_string()]);
    }

    #[test]
    fn test_action_commands_to_run_filters_gag_with_pattern_argument() {
        let action = Action { command: "/gag foo; look".to_string(), ..Action::default() };
        let result = action_commands_to_run(&action, "");
        assert_eq!(result, vec!["look".to_string()]);
    }

    #[test]
    fn test_action_commands_to_run_gag_check_is_case_insensitive() {
        let action = Action { command: "/GAG; look".to_string(), ..Action::default() };
        let result = action_commands_to_run(&action, "");
        assert_eq!(result, vec!["look".to_string()]);
    }

    #[test]
    fn test_action_commands_to_run_star_substitution() {
        let action = Action { command: "say $*".to_string(), ..Action::default() };
        let result = action_commands_to_run(&action, "all the words");
        assert_eq!(result, vec!["say all the words".to_string()]);
    }

    // --- find_invocable_action / rewrite_slashless_action ---

    fn named_action(name: &str) -> Action {
        Action { name: name.to_string(), ..Action::default() }
    }

    fn scoped_action(name: &str, world: &str) -> Action {
        Action { name: name.to_string(), world: world.to_string(), ..Action::default() }
    }

    // -- name matching (global actions, world_name = "") --

    #[test]
    fn test_find_invocable_action_exact() {
        let actions = vec![named_action("common")];
        let found = find_invocable_action(&actions, "common", "");
        assert!(found.is_some());
        assert_eq!(found.unwrap().name, "common");
    }

    #[test]
    fn test_find_invocable_action_slash_strips_for_fallback() {
        // typing "/common" finds action named "common" via fallback
        let actions = vec![named_action("common")];
        let found = find_invocable_action(&actions, "/common", "");
        assert!(found.is_some());
        assert_eq!(found.unwrap().name, "common");
    }

    #[test]
    fn test_find_invocable_action_slash_name_wins() {
        // action named "/common" wins over "common" when both exist
        let actions = vec![named_action("common"), named_action("/common")];
        let found = find_invocable_action(&actions, "/common", "");
        assert!(found.is_some());
        assert_eq!(found.unwrap().name, "/common");
    }

    #[test]
    fn test_find_invocable_action_case_insensitive() {
        let actions = vec![named_action("Common")];
        assert!(find_invocable_action(&actions, "COMMON", "").is_some());
        assert!(find_invocable_action(&actions, "/common", "").is_some());
    }

    #[test]
    fn test_find_invocable_action_not_found() {
        let actions = vec![named_action("other")];
        assert!(find_invocable_action(&actions, "common", "").is_none());
    }

    // -- world filtering --

    #[test]
    fn test_find_invocable_action_world_specific_own_world() {
        // scoped action found from its own world
        let actions = vec![scoped_action("greet", "MUD1")];
        assert!(find_invocable_action(&actions, "greet", "MUD1").is_some());
        assert!(find_invocable_action(&actions, "/greet", "MUD1").is_some());
    }

    #[test]
    fn test_find_invocable_action_world_specific_other_world() {
        // scoped action NOT found from a different world
        let actions = vec![scoped_action("greet", "MUD1")];
        assert!(find_invocable_action(&actions, "greet", "MUD2").is_none());
        assert!(find_invocable_action(&actions, "greet", "").is_none());
    }

    #[test]
    fn test_find_invocable_action_world_case_insensitive() {
        let actions = vec![scoped_action("greet", "MUD1")];
        assert!(find_invocable_action(&actions, "greet", "mud1").is_some());
    }

    #[test]
    fn test_find_invocable_action_global_works_anywhere() {
        let actions = vec![named_action("greet")];
        assert!(find_invocable_action(&actions, "greet", "MUD1").is_some());
        assert!(find_invocable_action(&actions, "greet", "MUD2").is_some());
        assert!(find_invocable_action(&actions, "greet", "").is_some());
    }

    #[test]
    fn test_find_invocable_action_world_specific_wins_over_global() {
        // both "greet" (global) and "greet" (MUD1-scoped) exist; from MUD1 get the scoped one
        let global = named_action("greet");
        let local  = scoped_action("greet", "MUD1");
        let actions = vec![global, local];
        let found = find_invocable_action(&actions, "greet", "MUD1").unwrap();
        assert_eq!(found.world, "MUD1");
        // from another world, fall back to the global one
        let found2 = find_invocable_action(&actions, "greet", "MUD2").unwrap();
        assert!(found2.world.is_empty());
    }

    // -- rewrite_slashless_action --

    #[test]
    fn test_rewrite_slashless_no_op_for_slash_input() {
        let actions = vec![named_action("common")];
        assert_eq!(rewrite_slashless_action("/common", &actions, ""), None);
    }

    #[test]
    fn test_rewrite_slashless_no_op_for_unknown_word() {
        let actions = vec![named_action("common")];
        assert_eq!(rewrite_slashless_action("look", &actions, ""), None);
    }

    #[test]
    fn test_rewrite_slashless_rewrites_when_action_found() {
        let actions = vec![named_action("common")];
        assert_eq!(
            rewrite_slashless_action("common", &actions, ""),
            Some("/common".to_string())
        );
    }

    #[test]
    fn test_rewrite_slashless_preserves_args() {
        let actions = vec![named_action("common")];
        assert_eq!(
            rewrite_slashless_action("common foo bar", &actions, ""),
            Some("/common foo bar".to_string())
        );
    }

    #[test]
    fn test_rewrite_slashless_case_insensitive() {
        let actions = vec![named_action("Common")];
        assert_eq!(
            rewrite_slashless_action("COMMON", &actions, ""),
            Some("/COMMON".to_string())
        );
    }

    #[test]
    fn test_rewrite_slashless_world_scoped_own_world() {
        let actions = vec![scoped_action("greet", "MUD1")];
        assert_eq!(
            rewrite_slashless_action("greet", &actions, "MUD1"),
            Some("/greet".to_string())
        );
    }

    #[test]
    fn test_rewrite_slashless_world_scoped_other_world() {
        // scoped to MUD1, so from MUD2 the word is NOT rewritten
        let actions = vec![scoped_action("greet", "MUD1")];
        assert_eq!(rewrite_slashless_action("greet", &actions, "MUD2"), None);
    }

    // -- world_field_is_global --

    #[test]
    fn test_world_field_is_global_empty() {
        assert!(world_field_is_global(""));
    }

    #[test]
    fn test_world_field_is_global_blank() {
        assert!(world_field_is_global("  "));
    }

    #[test]
    fn test_world_field_is_global_blank_comma_segments() {
        // ", ," has only blank segments → still global
        assert!(world_field_is_global(", ,"));
        assert!(world_field_is_global(" , "));
    }

    #[test]
    fn test_world_field_is_global_single_name() {
        assert!(!world_field_is_global("MUD1"));
    }

    #[test]
    fn test_world_field_is_global_comma_list() {
        assert!(!world_field_is_global("MUD1, MUD2"));
    }

    // -- action_matches_world --

    #[test]
    fn test_action_matches_world_global_matches_any() {
        assert!(action_matches_world("", "MUD1"));
        assert!(action_matches_world("", ""));
    }

    #[test]
    fn test_action_matches_world_single_match() {
        assert!(action_matches_world("MUD1", "MUD1"));
        assert!(!action_matches_world("MUD1", "MUD2"));
    }

    #[test]
    fn test_action_matches_world_comma_list() {
        assert!(action_matches_world("MUD1, MUD2", "MUD1"));
        assert!(action_matches_world("MUD1, MUD2", "MUD2"));
        assert!(!action_matches_world("MUD1, MUD2", "MUD3"));
    }

    #[test]
    fn test_action_matches_world_case_insensitive() {
        assert!(action_matches_world("MUD1, MUD2", "mud2"));
        assert!(action_matches_world("mud1", "MUD1"));
    }

    #[test]
    fn test_action_matches_world_spaces_around_commas() {
        // extra whitespace is trimmed
        assert!(action_matches_world(" MUD1 , MUD2 ", "MUD1"));
        assert!(action_matches_world(" MUD1 , MUD2 ", "MUD2"));
        assert!(!action_matches_world(" MUD1 , MUD2 ", "MUD3"));
    }

    // -- find_invocable_action with comma-list world --

    #[test]
    fn test_find_invocable_action_multi_world_match() {
        let actions = vec![scoped_action("greet", "MUD1, MUD2")];
        assert!(find_invocable_action(&actions, "greet", "MUD1").is_some());
        assert!(find_invocable_action(&actions, "greet", "MUD2").is_some());
        assert!(find_invocable_action(&actions, "greet", "MUD3").is_none());
    }

    #[test]
    fn test_find_invocable_action_multi_world_wins_over_global() {
        let global = named_action("greet");
        let local  = scoped_action("greet", "MUD1, MUD2");
        let actions = vec![global, local];
        // from MUD1 → multi-world action wins
        let found = find_invocable_action(&actions, "greet", "MUD1").unwrap();
        assert_eq!(found.world, "MUD1, MUD2");
        // from MUD3 → falls back to global
        let found2 = find_invocable_action(&actions, "greet", "MUD3").unwrap();
        assert!(found2.world.is_empty());
    }

    #[test]
    fn test_find_invocable_action_ignores_pattern_based() {
        // An action with a pattern is trigger-only and must not be found as a command alias.
        let mut action = named_action("adrick");
        action.patterns.push(MatchPattern { pattern: "*adrick*".to_string(), compiled_regex: None });
        let actions = vec![action];
        assert!(find_invocable_action(&actions, "adrick", "").is_none());
        assert!(find_invocable_action(&actions, "/adrick", "").is_none());
    }

    #[test]
    fn test_find_invocable_action_ignores_disabled() {
        // A disabled action must not be found as a command alias (silently ignored).
        let mut action = named_action("greet");
        action.enabled = false;
        let actions = vec![action];
        assert!(find_invocable_action(&actions, "greet", "").is_none());
    }

    #[test]
    fn test_rewrite_slashless_multi_world() {
        let actions = vec![scoped_action("greet", "MUD1, MUD2")];
        assert_eq!(
            rewrite_slashless_action("greet", &actions, "MUD1"),
            Some("/greet".to_string())
        );
        assert_eq!(
            rewrite_slashless_action("greet", &actions, "MUD2"),
            Some("/greet".to_string())
        );
        assert_eq!(rewrite_slashless_action("greet", &actions, "MUD3"), None);
    }

    // --- /actions [-w<world>] [<name>] ---

    fn named(name: &str, world: &str) -> Action {
        Action { name: name.to_string(), world: world.to_string(), ..Default::default() }
    }

    #[test]
    fn actions_args_take_w_either_way_and_the_rest_as_the_name() {
        let q = |w: &str, n: &str| ActionsQuery { world: w.to_string(), name: n.to_string() };
        assert_eq!(ActionsQuery::parse(&[]), Ok(q("", "")));
        assert_eq!(ActionsQuery::parse(&["-wzmc"]), Ok(q("zmc", "")));
        assert_eq!(ActionsQuery::parse(&["-w", "zmc"]), Ok(q("zmc", "")));
        assert_eq!(ActionsQuery::parse(&["zmc_idle"]), Ok(q("", "zmc_idle")));
        assert_eq!(ActionsQuery::parse(&["-w", "zmc", "zmc_*"]), Ok(q("zmc", "zmc_*")));
        assert_eq!(ActionsQuery::parse(&["zmc_*", "-wzmc"]), Ok(q("zmc", "zmc_*")));
        assert!(ActionsQuery::parse(&["-w"]).unwrap_err().contains("-w needs a world"));
        assert!(ActionsQuery::parse(&["-x", "a"]).unwrap_err().contains("no option -x"));
        assert!(ActionsQuery::parse(&["-x"]).unwrap_err().starts_with(ACTIONS_USAGE));
    }

    #[test]
    fn action_names_match_whole_with_star_and_question_mark() {
        assert!(action_name_matches("zmc_idle", "ZMC_Idle"), "case is ignored");
        assert!(!action_name_matches("zmc", "zmc_idle"), "without a wildcard, the whole name");
        assert!(action_name_matches("zmc_*", "zmc_idle"));
        assert!(action_name_matches("zmc_*", "zmc_"));
        assert!(!action_name_matches("zmc_*", "zmc"));
        assert!(action_name_matches("*idle", "zmc_idle"));
        assert!(action_name_matches("*_*_*", "a_b_c"));
        assert!(!action_name_matches("*_*_*", "a_b"));
        assert!(action_name_matches("z?c*", "zmc_idle"));
        assert!(!action_name_matches("z?c", "zc"));
        assert!(action_name_matches("*", ""));
        assert!(action_name_matches("a*b*c", "aXbYbZc"), "backs up past an early b");
        assert!(action_name_matches("é?", "Éa"), "characters, not bytes");
    }

    #[test]
    fn actions_opens_the_editor_for_one_match_the_list_for_more() {
        let actions = vec![named("zmc_idle", "ZMC"), named("zmc_heal", "zmc2"), named("tell_reply", ""), named("heal", "Other")];
        let open = |args: &[&str]| ActionsQuery::parse(args).unwrap().resolve(&actions);
        assert_eq!(open(&[]), ActionsOpen::List);
        assert_eq!(open(&["-w", "zmc"]), ActionsOpen::List, "-w alone is always the list");
        assert_eq!(open(&["ZMC_IDLE"]), ActionsOpen::Edit(0));
        assert_eq!(open(&["zmc_*"]), ActionsOpen::List);
        assert_eq!(open(&["*_reply"]), ActionsOpen::Edit(2));
        assert_eq!(open(&["-wzmc2", "zmc_*"]), ActionsOpen::Edit(1), "both narrow");
        assert_eq!(
            open(&["zmc"]),
            ActionsOpen::Nothing("No action matches 'zmc'. A world's actions: /actions -w zmc".to_string()),
            "the old /actions <world> is pointed at -w"
        );
        assert_eq!(open(&["zz*"]), ActionsOpen::Nothing("No action matches 'zz*'.".to_string()));
        assert_eq!(open(&["-w", "other", "zmc_*"]), ActionsOpen::Nothing("No action matches 'zmc_*' in world 'other'.".to_string()));

        let query = ActionsQuery::parse(&["-w", "zmc", "zmc_*"]).unwrap();
        let listed: Vec<&str> = actions.iter().filter(|a| query.matches(a)).map(|a| a.name.as_str()).collect();
        assert_eq!(listed, ["zmc_idle", "zmc_heal"], "the World field holds it, whole or in part");
        assert_eq!(query.label(), "World: zmc  Name: zmc_*");
        assert_eq!(ActionsQuery::default().label(), "");
    }
}
