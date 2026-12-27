//! Find, as the web client has it: one small popup at the top right with a text field and
//! a "Jump to" toggle (user request 2026-12-25; it was two popups, Find and Search History).
//! Off (F4), only the lines containing its text are shown (`*` and `?` are wildcards);
//! Esc-L (`toggle_limit`) closes it and brings it back with the last text. On (F5), a
//! matching line is shown in the middle of the output, Enter stepping to older matches; the
//! lines before and after it can be scrolled to (user ruling 2026-11-05: it used to cut the
//! output off at the match, so nothing after it could be).

use std::borrow::Cow;
use std::sync::OnceLock;

use gpui::{
    AnyElement, Anchor, AppContext, Context, Entity, FontWeight, IntoElement, KeyDownEvent, ParentElement, Styled, Window,
    anchored, deferred, div, point, prelude::*, px, relative,
};
use gpui_component::input::{Input, InputEvent, InputState};
use regex::Regex;

use super::ClayView;
use crate::native_gui::core::client::World;

/// app.js `stripAnsiForFilter`.
pub fn strip_ansi(text: &str) -> Cow<'_, str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\x1b\[[0-9;?]*[@-~]").expect("valid")).replace_all(text, "")
}

/// app.js `filterWildcardToRegex`: contains, case-insensitive, `*` any run, `?` one
/// character, `\*` `\?` `\\` literal.
fn wildcard_regex(pattern: &str) -> Option<Regex> {
    let mut re = String::from("(?i)");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if matches!(chars.peek(), Some('*' | '?' | '\\')) => {
                re.push('\\');
                re.push(chars.next().expect("peeked"));
            }
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    Regex::new(&re).ok()
}

/// One line against one pattern, for the tests: what `Matcher` does for a whole walk.
#[cfg(test)]
fn matches_filter(text: &str, pattern: &str) -> bool {
    Matcher::new(pattern).matches(text)
}

/// app.js `matchesFilter`: a plain substring test unless the pattern has a wildcard - built
/// once for a pattern, so a walk over every line (each frame while Find is open) compiles
/// nothing per line. It compiled a regex for every line (user request 2026-11-30).
pub enum Matcher {
    /// No wildcard: a substring, any case (the needle lower-cased once).
    Contains(String),
    /// `*`/`?`: `None` when it didn't compile, which matches nothing.
    Wild(Option<Regex>),
}

impl Matcher {
    pub fn new(pattern: &str) -> Matcher {
        if pattern.contains(['*', '?']) {
            Matcher::Wild(wildcard_regex(pattern))
        } else {
            Matcher::Contains(pattern.to_lowercase())
        }
    }

    pub fn matches(&self, text: &str) -> bool {
        match self {
            Matcher::Contains(needle) => crate::util::contains_ignore_case(text, needle),
            Matcher::Wild(re) => re.as_ref().is_some_and(|re| re.is_match(text)),
        }
    }
}

/// A line's text as Find and Search see it: no escape codes, no line breaks. Borrowed when
/// there is nothing to take out, as for nearly every line.
pub fn plain(text: &str) -> Cow<'_, str> {
    match strip_ansi(text) {
        Cow::Borrowed(t) if !t.contains(['\r', '\n']) => Cow::Borrowed(t),
        t => Cow::Owned(t.replace(['\r', '\n'], "")),
    }
}

pub struct FindState {
    open: bool,
    /// Put away while the window is on a shell world (`follow_find`).
    hidden: bool,
    /// The world it was last on and whether that is a shell, and whether its field had the
    /// focus when it was put away.
    place: Option<(String, bool)>,
    refocus: bool,
    /// "Jump to": go to a matching line instead of showing only the matching ones.
    jump: bool,
    text: String,
    /// The last text the filter had, for Esc-L.
    last_filter: String,
    /// The ids of the lines matching while jumping, oldest first, and the one shown.
    matches: Vec<u64>,
    pos: Option<usize>,
    input: Entity<InputState>,
}

impl FindState {
    pub fn new(window: &mut Window, cx: &mut Context<ClayView>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _w, cx| {
            match ev {
                InputEvent::Change => {
                    this.find.text = input.read(cx).value().to_string();
                    this.find_again();
                }
                InputEvent::PressEnter { .. } if this.find.jump => {
                    this.advance_search();
                    this.show_search_match();
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        FindState { open: false, hidden: false, place: None, refocus: false, jump: false, text: String::new(), last_filter: String::new(), matches: Vec::new(), pos: None, input }
    }

    /// The text the output is filtered by (open, not jumping, with text).
    pub fn filtering(&self) -> Option<&str> {
        (self.open && !self.hidden && !self.jump && !self.text.is_empty()).then_some(self.text.as_str())
    }

    /// The line "Jump to" shows, if any.
    pub fn search_match(&self) -> Option<u64> {
        if !self.open || self.hidden || !self.jump {
            return None;
        }
        self.pos.and_then(|p| self.matches.get(p).copied())
    }

    /// "(n/m)" or "(no matches)" beside the field while jumping.
    fn match_info(&self) -> String {
        if !self.jump || self.text.is_empty() {
            String::new()
        } else if self.matches.is_empty() {
            "(no matches)".into()
        } else {
            format!("({}/{})", self.pos.map_or(0, |p| p + 1), self.matches.len())
        }
    }
}

/// The ids of a world's lines matching a search, oldest first (gagged ones included, as
/// app.js counts them).
pub fn search_matches(world: &World, text: &str) -> Vec<u64> {
    if text.is_empty() {
        return Vec::new();
    }
    let matcher = Matcher::new(text);
    world.lines.iter().filter(|l| matcher.matches(&plain(&l.text))).map(|l| l.id).collect()
}

impl ClayView {
    /// The search's match in the middle of the output; no match, the newest lines.
    fn show_search_match(&mut self) {
        match self.find.search_match() {
            Some(id) => self.scroll.borrow_mut().center_on(id),
            None => self.scroll.borrow_mut().follow_bottom(),
        }
    }

    fn compute_search(&mut self) {
        let matches = self.session.core.current_world().map(|w| search_matches(w, &self.find.text)).unwrap_or_default();
        self.find.pos = matches.len().checked_sub(1);
        self.find.matches = matches;
    }

    /// Enter: the next older match, wrapping to the newest.
    fn advance_search(&mut self) {
        let n = self.find.matches.len();
        if n == 0 {
            return;
        }
        self.find.pos = Some(match self.find.pos {
            Some(p) if p > 0 => p - 1,
            _ => n - 1,
        });
    }

    /// The popup's text or mode changed: the output follows it.
    fn find_again(&mut self) {
        if self.find.jump {
            self.compute_search();
            self.show_search_match();
        } else {
            self.find.matches.clear();
            self.find.pos = None;
            if !self.find.text.is_empty() {
                self.find.last_filter = self.find.text.clone();
            }
            self.scroll.borrow_mut().follow_bottom();
        }
    }

    /// F4 (`jump` off) and F5 (on): opens Find that way; its own key again closes it, the
    /// other one's flips the toggle and keeps the text.
    pub(super) fn toggle_find(&mut self, jump: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.on_shell_world() {
            return;
        }
        if self.find.open && self.find.jump == jump {
            self.close_find(window, cx);
        } else if self.find.open {
            self.set_find_jump(jump, window, cx);
        } else {
            self.show_find(jump, String::new(), window, cx);
            self.find.input.clone().update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// The menu's and the icon bar's Find: opens it with "Jump to" off, or closes it.
    pub(super) fn find_from_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let jump = self.find.open && self.find.jump;
        self.toggle_find(jump, window, cx);
    }

    /// The popup up in one mode with this text, the output following it.
    fn show_find(&mut self, jump: bool, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = true;
        self.find.jump = jump;
        let still = text.is_empty() && self.find.text.is_empty();
        self.find.text = text.clone();
        self.find.input.clone().update(cx, |s, cx| s.set_value(text, window, cx));
        if !still {
            self.find_again();
        }
        cx.notify();
    }

    /// The "Jump to" toggle: the same text in the other mode.
    fn set_find_jump(&mut self, jump: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.find.jump = jump;
        // With nothing typed the view stays where it is.
        if !self.find.text.is_empty() {
            self.find_again();
        }
        self.find.input.clone().update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn on_shell_world(&self) -> bool {
        self.session.core.current_world().and_then(|w| w.settings.as_ref()).is_some_and(|s| s.world_type == "shell")
    }

    /// Find follows the window's world, before each frame (user request 2026-12-25): put
    /// away on a shell world, whose output is a terminal's and whose keys are the shell's,
    /// and back with its text when that world is left; on another world it looks again.
    pub(super) fn follow_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.open {
            self.find.hidden = false;
            self.find.place = None;
            return;
        }
        let Some(name) = self.session.core.current_world().map(|w| w.name.clone()) else { return };
        let now = (name, self.on_shell_world());
        if self.find.place.as_ref() == Some(&now) {
            return;
        }
        let shell = now.1;
        let moved = self.find.place.replace(now).is_some();
        if shell {
            if !self.find.hidden {
                self.find.hidden = true;
                self.find.refocus = gpui::Focusable::focus_handle(self.find.input.read(cx), cx).is_focused(window);
                if self.find.refocus {
                    window.focus(&self.focus, cx);
                }
            }
            return;
        }
        let back = std::mem::take(&mut self.find.hidden);
        if moved && !self.find.text.is_empty() {
            self.find_again();
        }
        if back && std::mem::take(&mut self.find.refocus) {
            self.find.input.clone().update(cx, |s, cx| s.focus(window, cx));
        }
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.text.clear();
        self.find.matches.clear();
        self.find.pos = None;
        self.scroll.borrow_mut().follow_bottom();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// TF's /limit, /unlimit, /relimit run by this window (`LimitOp`): its Find with "Jump
    /// to" off, as the console's /limit drives its own. This filter matches text (with * and
    /// ?): the pattern is shown as typed, whatever its TF match style.
    pub(super) fn apply_limit(&mut self, action: &str, pattern: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = match action {
            "clear" => {
                if self.find.open && !self.find.jump {
                    self.close_find(window, cx);
                }
                return;
            }
            "reapply" if self.find.last_filter.is_empty() => {
                self.client_line("No previous /limit to repeat.", cx);
                return;
            }
            "reapply" => self.find.last_filter.clone(),
            _ => pattern.to_string(),
        };
        self.show_find(false, text, window, cx);
    }

    /// Esc-L: close the filter, or bring it back with its last text.
    pub(super) fn toggle_limit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.open && !self.find.jump {
            self.close_find(window, cx);
        } else if !self.find.last_filter.is_empty() {
            self.show_find(false, self.find.last_filter.clone(), window, cx);
        }
    }

    /// The snapshot tool's typing: into the field when it has the focus, then what a real
    /// edit does. False when it hasn't.
    #[cfg(feature = "native-gui-snapshot")]
    pub(super) fn type_into_find(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let input = self.find.input.clone();
        if !gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window) {
            return false;
        }
        input.update(cx, |s, cx| s.insert(text.to_string(), window, cx));
        self.find.text = input.read(cx).value().to_string();
        self.find_again();
        cx.notify();
        true
    }

    /// The popup (`.filter-popup`): a header with its title and ✕, the field, the toggle.
    fn find_popup(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = &self.chrome.tokens;
        let jump = self.find.jump;
        let mono = self.fonts.primary.clone();
        let close = div()
            .id("filter-close")
            .px(px(4.0))
            .cursor_pointer()
            .text_color(t.accent)
            .child("✕")
            .on_click(cx.listener(|this, _, w, cx| this.close_find(w, cx)));
        let note = |text: String| div().opacity(0.6).text_color(t.fg).whitespace_nowrap().child(text);
        let field = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().text_color(t.fg).whitespace_nowrap().child("Find:"))
            .child(
                Input::new(&self.find.input)
                    .flex_1()
                    // A browser's text input is 20 characters wide by default.
                    .min_w(px(20.0 * 0.6 * self.text_size() + 18.0))
                    .text_color(t.fg)
                    .font_family(mono.clone())
                    .text_size(px(self.text_size()))
                    .bg(super::output::hsla([self.theme.bg.r, self.theme.bg.g, self.theme.bg.b]))
                    .rounded(px(0.0)),
            )
            .children(jump.then(|| note(self.find.match_info())));
        let toggle = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().text_color(t.fg).whitespace_nowrap().child("Jump to:"))
            .child(self.kit().toggle("find-jump", jump, cx.listener(move |this, _, w, cx| this.set_find_jump(!jump, w, cx))));
        div()
            .id("filter-popup")
            .occlude()
            .min_w(px(250.0))
            .bg(t.elevated)
            .border_1()
            .border_color(t.accent)
            .rounded(px(4.0))
            .font_family(mono)
            .line_height(relative(1.2))
            .text_size(px(self.text_size()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .bg(t.hover)
                    .text_color(t.accent)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::NORMAL)
                    .border_b_1()
                    .border_color(t.accent)
                    .child("Find")
                    .child(close),
            )
            .child(div().flex().flex_col().gap(px(8.0)).p(px(8.0)).child(field).child(toggle))
            // Escape closes it; F4 and F5 do here what they do outside it.
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.close_find(w, cx),
                    "f4" => this.toggle_find(false, w, cx),
                    "f5" => this.toggle_find(true, w, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
    }

    /// The popup while it is open, top right of the window.
    pub(super) fn find_popups(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.find.open || self.find.hidden {
            return None;
        }
        let vp = window.viewport_size();
        let popup = self.find_popup(cx);
        Some(deferred(anchored().anchor(Anchor::TopRight).position(point(vp.width - px(10.0), px(10.0))).child(popup)).with_priority(1).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_matches_like_the_web_client() {
        assert!(matches_filter("You are in a Forest", "forest"));
        assert!(!matches_filter("You are in a Forest", "desert"));
        assert!(matches_filter("hp: 50/100", "hp*/100"));
        assert!(matches_filter("abc", "a?c"));
        assert!(!matches_filter("abc", "a?d"));
        assert!(matches_filter("2*3=6", r"2\*3"));
        assert!(!matches_filter("2x3=6", r"2\*3"));
        assert!(matches_filter("a.b", "a.b*"), "regex characters are literal");
        assert!(!matches_filter("axb", "a.b*"));
        assert_eq!(plain("\x1b[1;31mred\x1b[0m\r\n"), "red");
    }
}
