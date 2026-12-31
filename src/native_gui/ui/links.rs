//! Using the game's command links (src/linkmark.rs, Pueblo's `<a xch_cmd>`): a click
//! sends one, the mouse over one shows what it sends, and link mode chooses one with the
//! keyboard.
//!
//! Link mode is the console's (src/linkmode.rs), in every interface by the user's ruling
//! of 2026-11-25: the `link_mode` action (Esc-k) or `/links` chooses the bottom-most
//! command link the focused pane shows; Tab, Right and Down go to the next, Shift+Tab,
//! Left and Up to the one before, around the ends; Enter sends it and leaves; Esc or the
//! key again leaves; any other key leaves and does what it does. The choice is a line and
//! the link's number in it, so it holds while text scrolls, and Enter sends only what is
//! still on screen.
//!
//! What is on screen is read from the rows the output last painted (`Scroll::hits`), the
//! ones the mouse is tested against. What is sent goes as `LinkSend`, which the server
//! passes to the world as it is written - only to a server that marks links, since one
//! that doesn't know the message would close the connection on it.

use std::ops::Range;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyModifiers};
use gpui::{Anchor, AnyElement, Context, IntoElement, ParentElement, Styled, anchored, deferred, div, point, px, relative};

use super::ClayView;
use super::chrome::{SANS_LH, alpha};
use super::output::HitRow;
use crate::native_gui::core::style::{StyledLine, Target};

/// Said when link mode is asked for and the pane shows no command link (the console's words).
const NO_LINKS: &str = "No links on screen.";
/// Said when Enter finds the chosen link gone.
const LINK_GONE: &str = "That link is no longer on screen.";

/// The link chosen in link mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Chosen {
    /// The world it was chosen in, by name: link mode ends when the pane shows another.
    world: String,
    pub id: u64,
    /// Its number among its line's command links.
    pub ord: usize,
    pub command: String,
    pub hint: String,
}

/// A command link the focused pane shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ScreenLink {
    pub id: u64,
    pub ord: usize,
    /// Its bytes in its line's text.
    pub range: Range<usize>,
    pub command: String,
    pub hint: String,
}

#[derive(Default)]
pub(super) struct Links {
    pub mode: Option<Chosen>,
    /// A click on a command link, until the window sends it: (world, command). The click
    /// is handled with its pane's state swapped in (`in_other_pane`), where nothing may be
    /// sent; the world is that pane's.
    clicked: Option<(usize, String)>,
    /// The key being handled has just left link mode: if it turns out to be the link-mode
    /// key, that was the leaving, not a new entering.
    leaving: bool,
    /// Escape left link mode at this moment. It goes on as TF's meta prefix, so the `k` of
    /// an Esc-k pressed to leave completes the chord: the very next key, within the chord
    /// window, is that same press.
    left_by_esc: Option<Instant>,
}

/// The command links in `rows` (a pane's painted rows, top to bottom), in reading order:
/// each once, however many rows it runs over. `line` gives a row's styled line.
fn links_in_rows<'a>(rows: &[HitRow], line: impl Fn(u64) -> Option<&'a StyledLine>) -> Vec<ScreenLink> {
    let mut out: Vec<ScreenLink> = Vec::new();
    for row in rows {
        // (A shell world's rows and the splash's aren't kept as styled lines: no links.)
        let Some(styled) = line(row.id).filter(|s| !s.targets.is_empty()) else { continue };
        let (Some(first), Some(last)) = (row.stops.first(), row.stops.last()) else { continue };
        for (ord, (range, command, hint)) in styled.command_links().into_iter().enumerate() {
            // The row holds bytes first..last of its line.
            let on_row = range.start < last.0 && first.0 < range.end;
            if on_row && !out.iter().any(|l| l.id == row.id && l.ord == ord) {
                out.push(ScreenLink { id: row.id, ord, range, command: command.to_string(), hint: hint.to_string() });
            }
        }
    }
    out
}

/// Where a step from the chosen link lands among `links`: the next or the one before,
/// around the ends; from the bottom again when the chosen one has scrolled away.
fn step_from(links: &[ScreenLink], chosen: &Chosen, forward: bool) -> Option<usize> {
    let count = links.len();
    if count == 0 {
        return None;
    }
    Some(match links.iter().position(|l| l.id == chosen.id && l.ord == chosen.ord) {
        Some(at) if forward => (at + 1) % count,
        Some(at) => (at + count - 1) % count,
        None => count - 1,
    })
}

impl ClayView {
    /// The command links in the rows the focused pane last painted, in reading order.
    pub(super) fn screen_links(&self) -> Vec<ScreenLink> {
        links_in_rows(&self.scroll.borrow().hits, |id| self.styled.get(&id).map(|(_, s)| &**s))
    }

    /// The `link_mode` action: into link mode on the bottom-most link, or out of it.
    pub(super) fn toggle_link_mode(&mut self, cx: &mut Context<Self>) {
        // The key that has just left link mode is not the key that enters it again.
        if std::mem::take(&mut self.links.leaving) {
            return;
        }
        if self.links.mode.is_some() {
            self.leave_link_mode(cx);
            return;
        }
        match self.screen_links().pop() {
            Some(link) => self.choose_link(link, cx),
            None => self.client_line(NO_LINKS, cx),
        }
    }

    /// `/links`, typed here or run by the server for this window (an action, a macro).
    pub(super) fn links_command(&mut self, cx: &mut Context<Self>) {
        self.links.leaving = false;
        self.toggle_link_mode(cx);
    }

    fn choose_link(&mut self, link: ScreenLink, cx: &mut Context<Self>) {
        let world = self.session.core.current_world().map(|w| w.name.clone()).unwrap_or_default();
        self.links.mode = Some(Chosen { world, id: link.id, ord: link.ord, command: link.command, hint: link.hint });
        cx.notify();
    }

    pub(super) fn leave_link_mode(&mut self, cx: &mut Context<Self>) {
        if self.links.mode.take().is_some() {
            cx.notify();
        }
    }

    /// Before each frame: link mode is the world's it was entered in.
    pub(super) fn link_mode_follows_world(&mut self) {
        let here = self.session.core.current_world().map(|w| w.name.as_str());
        if self.links.mode.as_ref().is_some_and(|c| Some(c.world.as_str()) != here) {
            self.links.mode = None;
        }
    }

    /// A key is about to be resolved: whether the one before it left link mode by Escape
    /// (`Links::left_by_esc`).
    pub(super) fn link_mode_key_starts(&mut self) {
        self.links.leaving = self.links.left_by_esc.take().is_some_and(|at| at.elapsed() < crate::chords::DEFAULT_CHORD_WINDOW);
    }

    /// The key has been handled: whether it left link mode mattered only to itself.
    pub(super) fn link_mode_key_ends(&mut self) {
        self.links.leaving = false;
    }

    /// One key while link mode is on. True when link mode took it; else it left link mode
    /// and the key does what it always does.
    pub(super) fn link_mode_key(&mut self, code: KeyCode, mods: KeyModifiers, cx: &mut Context<Self>) -> bool {
        let plain = mods.is_empty();
        match code {
            KeyCode::Tab | KeyCode::Right | KeyCode::Down if plain => self.link_step(true, cx),
            KeyCode::BackTab => self.link_step(false, cx),
            KeyCode::Left | KeyCode::Up if plain => self.link_step(false, cx),
            KeyCode::Enter if plain => {
                let Some(chosen) = self.links.mode.take() else { return false };
                cx.notify();
                // Only what is still there is sent: the screen may have moved on.
                let still = self.screen_links().iter().any(|l| l.id == chosen.id && l.ord == chosen.ord && l.command == chosen.command);
                if still {
                    self.send_link(self.session.core.current, chosen.command, cx);
                } else {
                    self.client_line(LINK_GONE, cx);
                }
            }
            KeyCode::Esc if plain => {
                self.leave_link_mode(cx);
                self.links.left_by_esc = Some(Instant::now());
                return false;
            }
            _ => {
                self.leave_link_mode(cx);
                self.links.leaving = true;
                return false;
            }
        }
        true
    }

    /// The next or the previous link on screen, around the ends.
    fn link_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(chosen) = self.links.mode.clone() else { return };
        let mut links = self.screen_links();
        match step_from(&links, &chosen, forward) {
            Some(next) => self.choose_link(links.swap_remove(next), cx),
            // Nothing left to choose from.
            None => self.leave_link_mode(cx),
        }
    }

    /// The chosen link as the output draws it reversed: its line and bytes. None in a
    /// split's other pane (the choice is the focused pane's) and once its line has changed.
    pub(super) fn chosen_link(&self) -> Option<(u64, Range<usize>)> {
        let chosen = self.links.mode.as_ref().filter(|_| !self.drawing_other_pane)?;
        let styled = self.styled.get(&chosen.id).map(|(_, s)| s)?;
        let (range, command, _) = styled.command_links().into_iter().nth(chosen.ord)?;
        (command == chosen.command).then_some((chosen.id, range))
    }

    /// Where a link goes when it is clicked: a command to the pane's world (sent by
    /// `send_clicked_link` once the pane's state is back in place), anything else to the
    /// browser.
    pub(super) fn follow_link(&mut self, to: Target, cx: &mut Context<Self>) {
        match to {
            Target::Command { command, .. } => self.links.clicked = Some((self.session.core.current, command)),
            Target::Url(url) | Target::Picture { url, .. } => open_web(&url, cx),
        }
    }

    /// After a click in either pane: the command link it was on, sent.
    pub(super) fn send_clicked_link(&mut self, cx: &mut Context<Self>) {
        if let Some((world, command)) = self.links.clicked.take() {
            self.send_link(world, command, cx);
        }
    }

    /// Send a link's command to `world` (`ClientCore::link_send`: only to a server that
    /// marks links; a `/window` sends through its main window, as any message goes).
    pub(super) fn send_link(&mut self, world: usize, command: String, cx: &mut Context<Self>) {
        let fx = self.session.core.link_send(world, command);
        self.after(fx, cx);
    }

    /// The small panel beside a command link: what it sends and the game's hint, under the
    /// mouse's link or, in link mode, the chosen one with its place among those on screen
    /// (`Link 2/5`). The output is one painted canvas, so this stands in for a tooltip; it
    /// takes no mouse (no hitbox), so what is under it stays clickable.
    pub(super) fn link_panel(&self) -> Option<AnyElement> {
        if self.select.menu.is_some() {
            return None;
        }
        let (title, id, range, command, hint) = match self.links.mode.as_ref().filter(|_| !self.drawing_other_pane) {
            Some(chosen) => {
                let links = self.screen_links();
                let at = links.iter().position(|l| l.id == chosen.id && l.ord == chosen.ord);
                let title = at.map_or("Link".to_string(), |at| format!("Link {}/{}", at + 1, links.len()));
                let range = at.map(|at| links[at].range.clone());
                (Some(title), chosen.id, range, chosen.command.clone(), chosen.hint.clone())
            }
            None => {
                // Under the mouse - not while it is dragging a selection.
                if self.select.sel.is_some_and(|s| s.dragging) {
                    return None;
                }
                let (id, range) = self.select.hover_link.clone()?;
                let styled = self.styled.get(&id).map(|(_, s)| s)?;
                let Target::Command { command, hint } = super::select::link_to(styled, &range) else { return None };
                (None, id, Some(range), command, hint)
            }
        };
        let scroll = self.scroll.borrow();
        let spans = range.map(|r| scroll.spans_of(id, &r)).unwrap_or_default();
        let bar = scroll.bar?;
        // Under the link's last row; over its first when the pane ends too soon below.
        // A chosen link that scrolled out of view: the pane's top right corner.
        let lines = title.is_some() as usize + 1 + command.chars().count() / 56 + (!hint.is_empty()) as usize;
        let height = lines as f32 * 12.5 * SANS_LH + 18.0;
        let (at, corner) = match (spans.first(), spans.last()) {
            (Some(&(first_x, _, first_top)), Some(&(x, _, top))) => {
                let below = top + scroll.row_h + 3.0;
                if below + height <= bar.top + bar.height {
                    (point(px(x), px(below)), Anchor::TopLeft)
                } else {
                    (point(px(first_x), px(first_top - 3.0)), Anchor::BottomLeft)
                }
            }
            _ if title.is_some() => (point(px(bar.left - 6.0), px(bar.top + 6.0)), Anchor::TopRight),
            _ => return None,
        };
        drop(scroll);
        let t = &self.chrome.tokens;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .max_w(px(460.0))
            .px(px(10.0))
            .py(px(7.0))
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .rounded(px(8.0))
            .shadow(vec![gpui::BoxShadow {
                color: alpha([0, 0, 0], 0.3),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(8.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .font_family(self.fonts.ui.clone())
            .line_height(relative(SANS_LH))
            .text_size(px(12.5));
        if let Some(title) = title {
            panel = panel.child(div().text_size(px(11.0)).text_color(t.muted).child(title));
        }
        panel = panel.child(div().font_family(self.fonts.primary.clone()).text_color(t.fg).child(command));
        if !hint.is_empty() {
            panel = panel.child(div().text_color(t.fg2).child(hint));
        }
        Some(deferred(anchored().position(at).anchor(corner).snap_to_window().child(panel)).with_priority(1).into_any_element())
    }
}

/// Open an address in the browser - a web address and nothing else, whoever wrote it.
pub(super) fn open_web(url: &str, cx: &mut gpui::App) {
    if crate::linkmark::is_web_address(url) {
        #[cfg(feature = "native-gui-snapshot")]
        {
            *OPENED.lock().unwrap() = Some(url.to_string());
        }
        cx.open_url(url);
    }
}

/// The address last handed to the browser, for the offscreen harness to report (its
/// platform opens nothing).
#[cfg(feature = "native-gui-snapshot")]
static OPENED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(feature = "native-gui-snapshot")]
pub(super) fn take_opened() -> Option<String> {
    OPENED.lock().unwrap().take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linkmark::{CLOSE, Kind, open};
    use crate::native_gui::core::style::{Palette, StyleOptions, style_line};
    use std::collections::HashMap;

    const KEY: u64 = 4_503_599_627_000_123;

    fn styled(raw: &str) -> StyledLine {
        let palette = Palette::from_theme(&crate::theme::ThemeColors::dark_default());
        style_line(raw, &palette, &StyleOptions { link_key: KEY, ..StyleOptions::default() })
    }

    fn command(to: &str, hint: &str, words: &str) -> String {
        format!("{}{}{}", open(Kind::Command, KEY, to, hint).unwrap(), words, CLOSE)
    }

    /// A row holding bytes `from..to` of line `id` (only the ends matter here).
    fn row(id: u64, from: usize, to: usize) -> HitRow {
        HitRow { id, top: 0.0, h: 10.0, stops: vec![(from, 0.0), (to, 100.0)] }
    }

    fn names(links: &[ScreenLink]) -> Vec<(u64, usize, &str)> {
        links.iter().map(|l| (l.id, l.ord, l.command.as_str())).collect()
    }

    #[test]
    fn the_links_on_screen_are_the_command_links_of_the_painted_rows_in_reading_order() {
        let mut lines: HashMap<u64, StyledLine> = HashMap::new();
        // Line 1: a name to look at. Line 2: a web link and two exits. Line 3: no link.
        lines.insert(1, styled(&command("look #1", "", "Room One")));
        lines.insert(
            2,
            styled(&format!(
                "{} Exits: {}, {}",
                format_args!("{}site{}", open(Kind::Url, KEY, "https://example.com/", "").unwrap(), CLOSE),
                command("goto #2", "Go north", "North"),
                command("goto #3", "", "South"),
            )),
        );
        lines.insert(3, styled("plain text"));
        let n2 = lines[&2].text.len();
        let south = lines[&2].text.find("South").unwrap();
        let get = |id: u64| lines.get(&id);
        // All three lines painted: the name, then the exits in their order; the web link
        // and the plain line are none of link mode's.
        let all = links_in_rows(&[row(1, 0, 8), row(2, 0, n2), row(3, 0, 10)], get);
        assert_eq!(names(&all), vec![(1, 0, "look #1"), (2, 0, "goto #2"), (2, 1, "goto #3")]);
        assert_eq!(all[1].hint, "Go north");
        assert_eq!(&lines[&2].text[all[2].range.clone()], "South");
        // Line 2 wrapped, its second row alone on screen: only the link on that row - and
        // it keeps its number in the line.
        let tail = links_in_rows(&[row(2, south, n2)], get);
        assert_eq!(names(&tail), vec![(2, 1, "goto #3")]);
        // A link running over two rows is one link.
        let split = links_in_rows(&[row(2, 0, south + 2), row(2, south + 2, n2)], get);
        assert_eq!(names(&split), vec![(2, 0, "goto #2"), (2, 1, "goto #3")]);
        // Rows whose lines aren't kept (a shell's screen, the splash): nothing.
        assert!(links_in_rows(&[row(77, 0, 5)], get).is_empty());
    }

    #[test]
    fn a_step_goes_round_the_ends_and_starts_from_the_bottom_when_the_choice_is_gone() {
        let link = |id: u64, ord: usize| ScreenLink { id, ord, range: 0..1, command: format!("c{id}{ord}"), hint: String::new() };
        let links = vec![link(1, 0), link(2, 0), link(2, 1)];
        let chosen = |id: u64, ord: usize| Chosen { world: "w".into(), id, ord, command: String::new(), hint: String::new() };
        assert_eq!(step_from(&links, &chosen(2, 1), true), Some(0), "past the last: the first");
        assert_eq!(step_from(&links, &chosen(1, 0), false), Some(2), "before the first: the last");
        assert_eq!(step_from(&links, &chosen(2, 0), true), Some(2));
        assert_eq!(step_from(&links, &chosen(2, 0), false), Some(0));
        assert_eq!(step_from(&links, &chosen(9, 0), true), Some(2), "scrolled away: the bottom-most");
        assert_eq!(step_from(&[], &chosen(1, 0), true), None);
    }
}
