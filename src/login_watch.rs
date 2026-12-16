//! Auto Login's guard for the logins that answer what the MUD sends - Prompt, MOO_prompt,
//! String Match and Custom (user request 2026-12-12): "the sending of the username should
//! only be sent within the first 5 seconds and then the password only if the username is
//! matched/sent within 3 lines to prevent the username and password from being sent at the
//! wrong time. The username string and password string should not match the same line."
//!
//! One `LoginWatch` per connection (`World::login_watch`), made at connect for those
//! styles when Clay logs in at all (User and Password set, no `/worlds -l`, `%login` on),
//! and dropped when the login is done or its time or lines run out. The App feeds it every
//! line the MUD sends while it lives (`App::watch_login_line`): whole lines, the unfinished
//! line at the end of a read (`Password: ` often comes with no newline and no GA), and
//! prompts. Rulings the same day: String Match matches anywhere in the line (its patterns
//! are `*Character*name*`, `*User*name*`, `*Password*`), and blank lines don't count
//! toward the 3.
//!
//! Matching is a small glob with no regex (`util::glob_matches_ci`): nothing is compiled
//! per line or per login, and the watch lives for a few lines only.

use std::time::{Duration, Instant};

use crate::util::glob_matches_ci;

/// The username goes only this long after the connection opened.
pub const USER_WINDOW: Duration = Duration::from_secs(5);
/// Each later answer goes only within this many lines (non-blank lines and prompts) after
/// the one before it, the line asking included.
pub const STEP_LINES: u8 = 3;
/// String Match's patterns, and Custom's for a blank Character String / Password String.
pub const USER_PATTERNS: [&str; 2] = ["*Character*name*", "*User*name*"];
pub const PASSWORD_PATTERN: &str = "*Password*";

/// How a piece of the MUD's text reached the watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// A whole line.
    Line,
    /// The unfinished line at the end of a read: matched, not counted (it is counted once
    /// whole).
    Unfinished,
    /// A prompt the MUD marked (GA/EOR): a line of its own.
    Prompt,
    /// A prompt guessed from a pause (a timed prompt): still the parked unfinished line,
    /// so not counted; answering it makes it a line of its own (`World::answered_prompt`).
    Guess,
}

impl Seen {
    fn counts(self) -> bool {
        matches!(self, Seen::Line | Seen::Prompt)
    }

    /// A prompt: an answer to it clears it.
    pub fn is_prompt(self) -> bool {
        matches!(self, Seen::Prompt | Seen::Guess)
    }
}

/// What a matching login (String Match, Custom) sends for a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    User,
    Password,
}

/// A login in progress that answers the MUD.
#[derive(Clone, Debug)]
pub struct LoginWatch {
    started: Instant,
    /// Answers sent: 0 none, 1 the username, 2 the password, 3 MOO's username again.
    step: u8,
    /// Non-blank lines and prompts since the last answer (or since the connect).
    lines_since: u8,
    /// The unfinished line already answered: it is not matched or counted again when it
    /// comes whole or as a prompt.
    unfinished_answered: bool,
    /// A prompt was just answered and the rest of the read that brought it is still to
    /// come: the telnet reader hands the App a read's prompt before the text read with it
    /// (`AppEvent::PromptReadEnd` marks where that text ends). Those lines came before the
    /// prompt, so they are not the MUD's reply and don't count - a welcome banner sent with
    /// the name prompt used to use up the password's 3 lines (user report 2026-12-16).
    text_of_answered_read: bool,
}

impl LoginWatch {
    pub fn new(now: Instant) -> LoginWatch {
        LoginWatch { started: now, step: 0, lines_since: 0, unfinished_answered: false, text_of_answered_read: false }
    }

    /// The answers sent so far.
    pub fn step(&self) -> u8 {
        self.step
    }

    /// Take `plain` (escape codes stripped) from the MUD. `None`: the line an answer was
    /// already given for, again - nothing to do. `Some(false)`: the login's time or lines
    /// have run out, and it ends. `Some(true)`: it goes on.
    pub fn note(&mut self, seen: Seen, plain: &str, now: Instant) -> Option<bool> {
        if self.unfinished_answered {
            if matches!(seen, Seen::Line | Seen::Prompt) {
                self.unfinished_answered = false;
            }
            return None;
        }
        let read_with_the_prompt = seen == Seen::Line && self.text_of_answered_read;
        if seen.counts() && !read_with_the_prompt && !plain.trim().is_empty() {
            self.lines_since = self.lines_since.saturating_add(1);
        }
        Some(self.open(seen, now))
    }

    /// Whether the next answer may still go for a line seen as `seen` (just noted): the
    /// username within `USER_WINDOW` of the connect, each later one within `STEP_LINES`
    /// lines of the last (an uncounted line counts as the next one).
    pub fn open(&self, seen: Seen, now: Instant) -> bool {
        if self.step == 0 {
            now.saturating_duration_since(self.started) <= USER_WINDOW
        } else {
            let this_one = u8::from(!seen.counts());
            self.lines_since.saturating_add(this_one) <= STEP_LINES
        }
    }

    /// What a matching login answers to `plain`: the username to a line matching one of
    /// `user_patterns`, then the password to a line matching `password_pattern` - never on
    /// a line matching both.
    pub fn answer(&self, plain: &str, user_patterns: &[&str], password_pattern: &str) -> Option<Answer> {
        let text = plain.trim();
        if text.is_empty() {
            return None;
        }
        let user = user_patterns.iter().any(|p| glob_matches_ci(p, text));
        let password = glob_matches_ci(password_pattern, text);
        match self.step {
            0 if user && !password => Some(Answer::User),
            1 if password && !user => Some(Answer::Password),
            _ => None,
        }
    }

    /// The unfinished line answered already has become a line of its own another way (a
    /// guessed prompt, answered): it will not come again to be skipped.
    pub fn forget_unfinished(&mut self) {
        self.unfinished_answered = false;
    }

    /// An answer went out for a line seen as `seen`.
    pub fn sent(&mut self, seen: Seen) {
        self.step += 1;
        self.lines_since = 0;
        self.unfinished_answered = seen == Seen::Unfinished;
        self.text_of_answered_read = seen == Seen::Prompt;
    }

    /// The read that brought the last prompt has been handed over whole
    /// (`AppEvent::PromptReadEnd`): what comes now is the MUD's reply, and counts.
    pub fn read_ended(&mut self) {
        self.text_of_answered_read = false;
    }
}

/// A Custom pattern, or String Match's when it is blank.
pub fn user_patterns(custom: &str) -> Vec<&str> {
    match custom.trim() {
        "" => USER_PATTERNS.to_vec(),
        own => vec![own],
    }
}

pub fn password_pattern(custom: &str) -> &str {
    match custom.trim() {
        "" => PASSWORD_PATTERN,
        own => own,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn string_match_answers_the_name_then_the_password_anywhere_in_the_line() {
        let t0 = Instant::now();
        let mut w = LoginWatch::new(t0);
        let user = &USER_PATTERNS[..];
        assert_eq!(w.note(Seen::Line, "Welcome to the game!", at(t0, 100)), Some(true));
        assert_eq!(w.answer("Welcome to the game!", user, PASSWORD_PATTERN), None);
        let ask = "Enter your CHARACTER name:";
        assert_eq!(w.note(Seen::Line, ask, at(t0, 200)), Some(true));
        assert_eq!(w.answer(ask, user, PASSWORD_PATTERN), Some(Answer::User));
        w.sent(Seen::Line);
        assert_eq!(w.answer(ask, user, PASSWORD_PATTERN), None, "the name goes once");
        assert_eq!(w.note(Seen::Unfinished, "password: ", at(t0, 300)), Some(true));
        assert_eq!(w.answer("password: ", user, PASSWORD_PATTERN), Some(Answer::Password));
        w.sent(Seen::Unfinished);
        assert_eq!(w.step(), 2);
        assert_eq!(w.note(Seen::Line, "password: ", at(t0, 400)), None, "the same line, now whole, is not taken again");
        assert_eq!(w.note(Seen::Line, "What is your user name?", at(t0, 500)), Some(true));
        assert_eq!(w.answer("What is your user name?", user, PASSWORD_PATTERN), None, "done");
    }

    #[test]
    fn the_name_goes_only_in_the_first_five_seconds() {
        let t0 = Instant::now();
        let mut w = LoginWatch::new(t0);
        assert_eq!(w.note(Seen::Line, "By what name? Username:", at(t0, 5_000)), Some(true));
        let mut late = LoginWatch::new(t0);
        assert_eq!(late.note(Seen::Line, "Username:", at(t0, 5_001)), Some(false), "too late: the login ends");
    }

    #[test]
    fn the_password_goes_only_within_three_non_blank_lines() {
        let t0 = Instant::now();
        let user = &USER_PATTERNS[..];
        let mut w = LoginWatch::new(t0);
        w.note(Seen::Line, "Username:", t0);
        w.sent(Seen::Line);
        for line in ["", "  ", "\t"] {
            assert_eq!(w.note(Seen::Line, line, t0), Some(true), "blank lines don't count");
        }
        assert_eq!(w.note(Seen::Line, "Hello there.", t0), Some(true));
        assert_eq!(w.note(Seen::Line, "Checking your name...", t0), Some(true));
        assert_eq!(w.note(Seen::Line, "Password:", t0), Some(true), "the third line may ask");
        assert_eq!(w.answer("Password:", user, PASSWORD_PATTERN), Some(Answer::Password));

        let mut slow = LoginWatch::new(t0);
        slow.note(Seen::Line, "Username:", t0);
        slow.sent(Seen::Line);
        for line in ["one", "two", "three"] {
            assert_eq!(slow.note(Seen::Line, line, t0), Some(true));
        }
        assert_eq!(slow.note(Seen::Unfinished, "Password: ", t0), Some(false), "a fourth line is too late");
        assert_eq!(slow.note(Seen::Line, "Password: ", t0), Some(false));
    }

    #[test]
    fn a_line_matching_both_sends_nothing() {
        let t0 = Instant::now();
        let w = LoginWatch::new(t0);
        assert_eq!(w.answer("Enter your username and password", &USER_PATTERNS, PASSWORD_PATTERN), None);
        let mut after_user = LoginWatch::new(t0);
        after_user.sent(Seen::Line);
        assert_eq!(after_user.answer("Character name or Password:", &USER_PATTERNS, PASSWORD_PATTERN), None);
    }

    #[test]
    fn custom_strings_replace_string_matchs_and_blank_ones_fall_back() {
        assert_eq!(user_patterns(""), USER_PATTERNS.to_vec());
        assert_eq!(password_pattern("  "), PASSWORD_PATTERN);
        let t0 = Instant::now();
        let mut w = LoginWatch::new(t0);
        let user = user_patterns("Who goes there?*");
        let pw = password_pattern("*secret word*");
        assert_eq!(w.answer("Character name:", &user, pw), None, "Custom's own string only");
        assert_eq!(w.answer("who goes there? ", &user, pw), Some(Answer::User));
        w.sent(Seen::Prompt);
        assert_eq!(w.answer("Password:", &user, pw), None);
        assert_eq!(w.answer("Speak the SECRET WORD:", &user, pw), Some(Answer::Password));
    }

    #[test]
    fn a_timed_guess_is_matched_like_a_prompt_but_counted_once() {
        let t0 = Instant::now();
        let mut w = LoginWatch::new(t0);
        w.sent(Seen::Line);
        for line in ["one", "two"] {
            w.note(Seen::Line, line, t0);
        }
        // The guessed prompt is the parked line: it may still be answered as the third.
        assert_eq!(w.note(Seen::Guess, "Password: ", t0), Some(true));
        assert!(w.open(Seen::Guess, t0));
        // Not answered: it comes whole later and counts then.
        assert_eq!(w.note(Seen::Line, "Password: and more", t0), Some(true));
        assert!(!w.open(Seen::Unfinished, t0), "the next would be the fourth");
    }

    /// The reader hands over a read's prompt before the text read with it: a banner sent
    /// with the name prompt comes after the name was answered, and is not the MUD's reply
    /// (user report 2026-12-16: the password never went).
    #[test]
    fn the_text_read_with_an_answered_prompt_does_not_count() {
        let t0 = Instant::now();
        let mut w = LoginWatch::new(t0);
        assert_eq!(w.note(Seen::Prompt, "By what name are you known?", t0), Some(true));
        w.sent(Seen::Prompt);
        for line in ["Welcome to the Game!", "Est. 1993", "Players online: 12", "News: none", "Have fun."] {
            assert_eq!(w.note(Seen::Line, line, t0), Some(true), "the banner before the prompt");
        }
        w.read_ended();
        assert_eq!(w.note(Seen::Line, "Welcome back.", t0), Some(true), "the reply counts");
        assert_eq!(w.note(Seen::Line, "Last on from somewhere.", t0), Some(true));
        assert_eq!(w.note(Seen::Prompt, "Password:", t0), Some(true), "the third line may still ask");

        // Only whole lines are excused: a prompt in the same read still counts, and the
        // excuse ends at the read's end.
        let mut w = LoginWatch::new(t0);
        w.sent(Seen::Prompt);
        w.note(Seen::Prompt, "Another prompt:", t0);
        w.read_ended();
        for line in ["one", "two"] {
            w.note(Seen::Line, line, t0);
        }
        assert_eq!(w.note(Seen::Line, "three", t0), Some(false), "1 prompt + 3 lines");

        // An answer to a line (String Match) leaves nothing to excuse.
        let mut w = LoginWatch::new(t0);
        w.sent(Seen::Line);
        for line in ["one", "two", "three"] {
            w.note(Seen::Line, line, t0);
        }
        assert_eq!(w.note(Seen::Line, "four", t0), Some(false));
    }
}
