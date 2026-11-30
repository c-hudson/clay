//! Link mode on the console and the SSH console: choosing a command link with the keyboard.
//!
//! The console leaves the mouse to the terminal (its own text selection), so a command
//! link (src/linkmark.rs) is used with keys instead (user ruling 2026-11-25): the
//! `link_mode` action (Esc-k) or `/links` chooses the bottom-most command link on screen;
//! Tab, Right and Down go to the next, Shift+Tab, Left and Up to the one before; Enter
//! sends it; Esc, the key again or any other key leaves. A web link stays the
//! terminal's own (OSC 8), as every URL on the console is.
//!
//! Nothing is stored about the screen: [`screen_links`] composes the focused pane again
//! and reads the links off its rows, the same rows the painter draws. The choice is a
//! line's `seq` and the link's number in that line, so it holds while text scrolls.

use crate::rendering::{self, ConsolePane, PaneRow};
use crate::App;
use crossterm::event::{KeyCode, KeyEvent};

/// The link that is chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkSel {
    pub world: usize,
    pub seq: u64,
    pub ord: usize,
    pub command: String,
    pub hint: String,
}

/// A command link as it is on the screen: its cells are `(row, first column, column past
/// the last)`, one per row it runs over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScreenLink {
    pub seq: u64,
    pub ord: usize,
    pub command: String,
    pub hint: String,
    pub cells: Vec<(u16, u16, u16)>,
}

/// The command links in `rows`, a pane's rows as composed for drawing, in reading order.
pub(crate) fn links_in_rows(app: &App, pane: ConsolePane, rows: &[PaneRow]) -> Vec<ScreenLink> {
    let new_prefix = app.settings.nli_prefix();
    let mut out: Vec<ScreenLink> = Vec::new();
    let mut found = Vec::new();
    for (i, (text, _, _, marked_new, from_archive)) in rows.iter().enumerate() {
        found.clear();
        rendering::render_row(text, app.link_key, None, Some(&mut found));
        // The ▶ and 🛢️ prefixes are printed in front of the row's own text.
        let mut x = 0;
        if new_prefix && *marked_new {
            x += crate::util::NLI_PREFIX_WIDTH;
        }
        if *from_archive {
            x += crate::util::ARCHIVE_PREFIX_WIDTH;
        }
        let y = pane.y + i as u16;
        for link in found.drain(..) {
            let cell = (y, (x + link.start) as u16, (x + link.end) as u16);
            match out.iter_mut().find(|l| l.seq == link.seq && l.ord == link.ord) {
                Some(known) => known.cells.push(cell),
                None => out.push(ScreenLink { seq: link.seq, ord: link.ord, command: link.command, hint: link.hint, cells: vec![cell] }),
            }
        }
    }
    out
}

/// The command links the focused pane shows now.
pub(crate) fn screen_links(app: &App) -> Vec<ScreenLink> {
    if app.has_new_popup() || app.confirm_dialog.visible {
        return Vec::new();
    }
    let Some(pane) = rendering::console_panes(app).into_iter().find(|p| p.focused) else {
        return Vec::new();
    };
    let world = &app.worlds[pane.world];
    if world.showing_splash || world.shell_screen.is_some() {
        return Vec::new();
    }
    let (rows, _) = rendering::compose_pane(app, pane, None, &crate::CachedNow::new());
    links_in_rows(app, pane, &rows)
}

impl App {
    /// The `link_mode` action and `/links`: into link mode on the bottom-most link, or out.
    pub(crate) fn toggle_link_mode(&mut self) {
        // The key that just left link mode is not the key that enters it again
        // (`link_mode_key`): the very next key after it, pressed within the chord window.
        let just_left = self.link_mode_left_at.take().is_some_and(|at| at.elapsed() <= self.chord_window);
        if std::mem::take(&mut self.link_mode_esc) == 1 && just_left {
            return;
        }
        if self.link_mode.is_some() {
            self.leave_link_mode();
            return;
        }
        match screen_links(self).pop() {
            Some(link) => self.choose_link(link),
            None => self.add_output("No links on screen."),
        }
    }

    fn choose_link(&mut self, link: ScreenLink) {
        self.link_mode = Some(LinkSel { world: self.current_world_index, seq: link.seq, ord: link.ord, command: link.command, hint: link.hint });
        self.needs_output_redraw = true;
    }

    pub(crate) fn leave_link_mode(&mut self) {
        if self.link_mode.take().is_some() {
            self.needs_output_redraw = true;
        }
    }
}

/// What a key in link mode came to.
pub(crate) enum LinkKey {
    /// Link mode took it.
    Consumed,
    /// Enter on a link: send `command` to `world` (`App::send_link_command` on the main
    /// console, `LinkSend` from an attached one).
    Send { world: usize, command: String },
    /// Not link mode's: the key does what it always does.
    PassOn,
}

/// One key while link mode is on, for both consoles.
pub(crate) fn link_mode_key(app: &mut App, key: &KeyEvent) -> LinkKey {
    let Some(sel) = app.link_mode.clone() else {
        return LinkKey::PassOn;
    };
    // The choice was made in the world that had the focus then.
    if sel.world != app.current_world_index {
        app.leave_link_mode();
        return LinkKey::PassOn;
    }
    let plain = key.modifiers.is_empty();
    match key.code {
        KeyCode::Tab | KeyCode::Right | KeyCode::Down if plain => step(app, &sel, true),
        KeyCode::BackTab => step(app, &sel, false),
        KeyCode::Left | KeyCode::Up if plain => step(app, &sel, false),
        KeyCode::Enter if plain => {
            app.leave_link_mode();
            // Only what is still there is sent: the screen may have moved on.
            let still = screen_links(app).into_iter().any(|l| l.seq == sel.seq && l.ord == sel.ord && l.command == sel.command);
            if !still {
                app.add_output("That link is no longer on screen.");
                return LinkKey::Consumed;
            }
            return LinkKey::Send { world: sel.world, command: sel.command };
        }
        KeyCode::Esc if plain => {
            // Esc leaves - and goes on as TF's meta prefix, as it does when it stops a
            // walk. The key after it must not be read as "enter link mode": that is
            // Esc-k being pressed to leave. 2: this key and the next.
            app.leave_link_mode();
            app.link_mode_esc = 2;
            app.link_mode_left_at = Some(std::time::Instant::now());
            return LinkKey::PassOn;
        }
        _ => {
            // Any other key leaves and does what it does; if it is the link-mode key
            // itself (Alt-k in one event), that is leaving too.
            app.leave_link_mode();
            app.link_mode_esc = 1;
            app.link_mode_left_at = Some(std::time::Instant::now());
            return LinkKey::PassOn;
        }
    }
    LinkKey::Consumed
}

/// Moves the choice to the next or the previous link on screen, around the ends.
fn step(app: &mut App, sel: &LinkSel, forward: bool) {
    let mut links = screen_links(app);
    if links.is_empty() {
        app.leave_link_mode();
        return;
    }
    let count = links.len();
    let next = match links.iter().position(|l| l.seq == sel.seq && l.ord == sel.ord) {
        Some(at) if forward => (at + 1) % count,
        Some(at) => (at + count - 1) % count,
        // The chosen link scrolled away: start again from the bottom.
        None => count - 1,
    };
    app.choose_link(links.swap_remove(next));
}

fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Link mode's box in the focused pane's top right corner (bottom right when the chosen
/// link is under it): which link of how many, the command it sends and its hint.
pub(crate) fn draw_box(stdout: &mut std::io::Stdout, pane: ConsolePane, links: &[ScreenLink], sel: &LinkSel, term_width: usize) {
    use crossterm::{cursor, style::Print, QueueableCommand};
    let chosen = links.iter().position(|l| l.seq == sel.seq && l.ord == sel.ord);
    let title = match chosen {
        Some(at) => format!(" Link {}/{} [Tab Enter Esc] ", at + 1, links.len()),
        None => " Link [Esc] ".to_string(),
    };
    let mut content = vec![sel.command.as_str()];
    if !sel.hint.is_empty() {
        content.push(sel.hint.as_str());
    }
    let widest = content.iter().map(|c| c.chars().count()).max().unwrap_or(0).max(title.chars().count());
    let width = (widest + 2).min(term_width).min(64);
    let height = content.len() + 2;
    if width < 14 || (pane.rows as usize) <= height {
        return;
    }
    let inner = width - 2;
    let x = (term_width - width) as u16;
    let under = chosen.is_some_and(|at| {
        links[at].cells.iter().any(|&(y, _, end)| (y as usize) < pane.y as usize + height && end > x)
    });
    let top = if under { pane.y + pane.rows - height as u16 } else { pane.y };
    let title = clip(&title, inner);
    let _ = stdout.queue(cursor::MoveTo(x, top));
    let _ = stdout.queue(Print(format!("\x1b[36m┌{}{}┐\x1b[0m", title, "─".repeat(inner - title.chars().count()))));
    for (i, text) in content.iter().enumerate() {
        let text = clip(text, inner);
        let _ = stdout.queue(cursor::MoveTo(x, top + 1 + i as u16));
        let _ = stdout.queue(Print(format!("\x1b[36m│\x1b[0m{}{}\x1b[36m│\x1b[0m", text, " ".repeat(inner - text.chars().count()))));
    }
    let _ = stdout.queue(cursor::MoveTo(x, top + height as u16 - 1));
    let _ = stdout.queue(Print(format!("\x1b[36m└{}┘\x1b[0m", "─".repeat(inner))));
}
