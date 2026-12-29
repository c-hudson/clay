// Rendering/UI functions extracted from main.rs
// Handles terminal output rendering, ratatui frame composition, and popup rendering.

use std::ops::Range;

use crossterm::cursor;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use crate::{
    App, World, OutputLine, CachedNow, Settings,
    EditorSide, EditorFocus,
    WsMessage,
    strip_ansi_codes, display_width, chars_for_display_width,
    is_ansi_only_line, is_visually_empty, has_background_color,
    colorize_square_emojis, wrap_urls_with_osc8, convert_discord_emojis_with_links,
    strip_mud_tag, convert_temperatures, color_name_to_ansi_bg,
    compile_action_patterns, line_matches_compiled_patterns,
    is_debug_enabled, output_debug_log,
    popup,
};
use crate::util::{NLI_PREFIX_WIDTH, ARCHIVE_PREFIX_WIDTH};

// Break characters for word wrapping within long words
const BREAK_CHARS: &[char] = &[']', ')', ',', '\\', '/', '-', '_', '&', '=', '?', ';'];

// Wrap a line with ANSI codes by visible width, preferring to break at word boundaries
// Similar to CSS white-space: pre-wrap; word-wrap: break-word
// Optimized to track byte positions instead of cloning the full string at every break point
// (still clones the small active_codes vector, but that's typically 0-5 elements)
//
// `indent`: number of uncolored leading spaces to prepend to every continuation row (i.e.
// every wrapped row after the first) — the `wrapspace` setting. Clamped internally to
// `max_width - 1` so a pathologically large value can never eat the entire row width and
// stall progress; the caller doesn't need to pre-clamp. 0 reproduces the pre-wrapspace
// behavior exactly (continuation rows start at column 0, matching the old fixed function).
pub(crate) fn wrap_ansi_line(line: &str, max_width: usize, indent: usize) -> Vec<String> {
    if max_width == 0 {
        return vec![line.to_string()];
    }
    // Always leave at least 1 column for real content, no matter how large `indent` is
    // relative to `max_width` (e.g. a narrow terminal/window with a large wrapspace).
    let eff_indent = indent.min(max_width.saturating_sub(1));

    let mut result = Vec::new();
    let mut current_line = String::new();
    let mut current_width = 0;
    let mut in_csi = false;      // CSI sequence: \x1b[...
    let mut in_osc = false;      // OSC sequence: \x1b]...
    let mut escape_seq = String::new();
    let mut active_codes: Vec<String> = Vec::new();
    let mut active_hyperlink: Option<String> = None;  // Track active OSC 8 hyperlink URL

    // Track last word boundary (space) for wrapping - byte position instead of string clone
    let mut last_space_byte_pos: usize = 0;
    let mut last_space_width = 0;
    let mut last_space_codes: Vec<String> = Vec::new();  // small vec, ok to clone
    let mut last_space_hyperlink: Option<String> = None;
    let mut has_space_on_line = false;

    // Track break opportunities within long words (for BREAK_CHARS)
    let mut last_break_byte_pos: usize = 0;
    let mut last_break_width = 0;
    let mut last_break_codes: Vec<String> = Vec::new();
    let mut last_break_hyperlink: Option<String> = None;

    // Helper to build line prefix (color codes + hyperlink)
    // Using BEL (0x07) as OSC terminator for better terminal compatibility
    let build_prefix = |codes: &[String], hyperlink: &Option<String>| -> String {
        let mut prefix = codes.join("");
        if let Some(url) = hyperlink {
            prefix.push_str("\x1b]8;;");
            prefix.push_str(url);
            prefix.push('\x07');
        }
        prefix
    };

    // Helper to build line suffix (close hyperlink + reset colors)
    let build_suffix = |hyperlink: &Option<String>| -> String {
        let mut suffix = String::new();
        if hyperlink.is_some() {
            suffix.push_str("\x1b]8;;\x07");
        }
        suffix.push_str("\x1b[0m");
        suffix
    };

    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];

        // Handle CSI/OSC continuations first, before checking for new ESC
        if in_csi {
            escape_seq.push(c);
            // CSI ends with alphabetic char or ~
            if c.is_alphabetic() || c == '~' {
                in_csi = false;
                current_line.push_str(&escape_seq);
                if c == 'm' {
                    if escape_seq == "\x1b[0m" || escape_seq == "\x1b[m" {
                        active_codes.clear();
                    } else {
                        active_codes.push(escape_seq.clone());
                    }
                }
                escape_seq.clear();
            }
            i += 1;
            continue;
        } else if in_osc {
            // OSC ends with BEL (\x07) or ST (\x1b\\)
            if c == '\x07' {
                escape_seq.push(c);
                in_osc = false;
                // Check if this is an OSC 8 hyperlink
                if escape_seq.starts_with("\x1b]8;;") {
                    let url = &escape_seq[5..escape_seq.len()-1];
                    if url.is_empty() {
                        active_hyperlink = None;
                    } else {
                        active_hyperlink = Some(url.to_string());
                    }
                }
                current_line.push_str(&escape_seq);
                escape_seq.clear();
                i += 1;
                continue;
            } else if c == '\x1b' && i + 1 < chars.len() && chars[i + 1] == '\\' {
                // ST terminator
                escape_seq.push(c);
                escape_seq.push('\\');
                in_osc = false;
                // Check if this is an OSC 8 hyperlink
                if escape_seq.starts_with("\x1b]8;;") {
                    let url = &escape_seq[5..escape_seq.len()-2];
                    if url.is_empty() {
                        active_hyperlink = None;
                    } else {
                        active_hyperlink = Some(url.to_string());
                    }
                }
                current_line.push_str(&escape_seq);
                escape_seq.clear();
                i += 2;
                continue;
            } else {
                escape_seq.push(c);
                i += 1;
                continue;
            }
        } else if c == '\x1b' {
            escape_seq.push(c);
            // Check next char to determine sequence type
            if i + 1 < chars.len() {
                let next = chars[i + 1];
                if next == '[' {
                    in_csi = true;
                    escape_seq.push(next);
                    i += 2;
                    continue;
                } else if next == ']' {
                    in_osc = true;
                    escape_seq.push(next);
                    i += 2;
                    continue;
                } else if next == '\\' {
                    // ST (String Terminator) - standalone, pass through
                    escape_seq.push(next);
                    current_line.push_str(&escape_seq);
                    escape_seq.clear();
                    i += 2;
                    continue;
                }
            }
            // Lone ESC or unknown sequence
            current_line.push(c);
            escape_seq.clear();
            i += 1;
            continue;
        } else {
            // Tab characters are rendered as 8 spaces (see process_output_line),
            // but unicode_width returns None/0 for tabs. Use 8 to match rendering.
            let char_width = if c == '\t' { 8 } else {
                unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
            };

            // Check if we need to wrap before adding this character
            if current_width + char_width > max_width && current_width > 0 {
                // Prefer break char over space when it's further along (packs more on line)
                if last_break_width > last_space_width {
                    // Break at period/hyphen/etc within the current word
                    let mut break_line = current_line[..last_break_byte_pos].to_string();
                    break_line.push_str(&build_suffix(&last_break_hyperlink));
                    result.push(break_line);

                    let prefix = build_prefix(&last_break_codes, &last_break_hyperlink);
                    let remainder = &current_line[last_break_byte_pos..];
                    // Indent spaces go BEFORE the color prefix so they're never painted by
                    // an active background/foreground color — always plain uncolored indent.
                    current_line = " ".repeat(eff_indent) + &prefix + remainder;
                    current_width = current_width - last_break_width + eff_indent;
                } else if has_space_on_line && last_space_width > 0 {
                    // Break at word boundary - emit up to and including the space
                    let mut break_line = current_line[..last_space_byte_pos].to_string();
                    break_line.push_str(&build_suffix(&last_space_hyperlink));
                    result.push(break_line);

                    // Start new line with content after the space
                    let prefix = build_prefix(&last_space_codes, &last_space_hyperlink);
                    let remainder = &current_line[last_space_byte_pos..];
                    current_line = " ".repeat(eff_indent) + &prefix + remainder;
                    current_width = current_width - last_space_width + eff_indent;
                } else {
                    // No break point at all - hard wrap at current position
                    current_line.push_str(&build_suffix(&active_hyperlink));
                    result.push(current_line);
                    current_line = " ".repeat(eff_indent) + &build_prefix(&active_codes, &active_hyperlink);
                    current_width = eff_indent;
                }

                // Reset tracking for new line
                has_space_on_line = false;
                last_space_byte_pos = 0;
                last_space_width = 0;
                last_space_codes.clear();
                last_space_hyperlink = None;
                last_break_byte_pos = 0;
                last_break_width = 0;
                last_break_codes.clear();
                last_break_hyperlink = None;
            }

            // Add the character
            current_line.push(c);
            current_width += char_width;

            // Track break opportunities - save byte position (not string clone)
            if c.is_whitespace() {
                // Save position AFTER the space as a word boundary
                last_space_byte_pos = current_line.len();
                last_space_width = current_width;
                last_space_codes = active_codes.clone();  // small vec
                last_space_hyperlink = active_hyperlink.clone();
                has_space_on_line = true;
                // Reset break char tracking since we have a new word
                last_break_byte_pos = 0;
                last_break_width = 0;
            } else if BREAK_CHARS.contains(&c) {
                // Save as potential break point within a word (after this char)
                last_break_byte_pos = current_line.len();
                last_break_width = current_width;
                last_break_codes = active_codes.clone();
                last_break_hyperlink = active_hyperlink.clone();
            }

            i += 1;
        }
    }

    if !current_line.is_empty() || result.is_empty() {
        // Add suffix to close any active hyperlink and reset colors
        current_line.push_str(&build_suffix(&active_hyperlink));
        result.push(current_line);
    }

    result
}

/// The most rows the console's top split pane can have in an output area of `area_rows`
/// (the bar between the panes takes one, the bottom pane keeps one).
pub(crate) fn split_most_top_rows(area_rows: u16) -> u16 {
    area_rows.saturating_sub(2).max(1)
}

/// The console's split panes' rows (top, bottom) in an output area of `area_rows`: the top
/// pane `top_rows` (`/split -n`), else half with the bottom one taking any odd row, and
/// each pane one row at least.
pub(crate) fn split_pane_rows(area_rows: u16, top_rows: Option<usize>) -> (u16, u16) {
    let top = match top_rows {
        Some(n) => (n.min(split_most_top_rows(area_rows) as usize) as u16).max(1),
        None => (area_rows.saturating_sub(1) / 2).max(1),
    };
    (top, area_rows.saturating_sub(top + 1).max(1))
}

/// The cells right of a symbol made of several characters (a flag, `1️⃣`, a family) as this frame
/// draws them, and those of the last frame drawn over again. A terminal that doesn't join
/// such a symbol shows its characters side by side, and ratatui (since 0.30) writes only a
/// symbol's first cell when it goes: half a flag stayed in the input line.
fn redraw_beside_joined_symbols(buf: &mut ratatui::buffer::Buffer, last: &mut Vec<(u16, u16)>) {
    use unicode_width::UnicodeWidthStr;
    let mut now = Vec::new();
    for y in buf.area.top()..buf.area.bottom() {
        for x in buf.area.left()..buf.area.right().saturating_sub(1) {
            let symbol = buf[(x, y)].symbol();
            if symbol.len() > 4 && symbol.chars().nth(1).is_some() && symbol.width() == 2 {
                now.push((x + 1, y));
            }
        }
    }
    for &at in last.iter().filter(|at| !now.contains(at)) {
        if let Some(cell) = buf.cell_mut(at).filter(|c| c.diff_option == ratatui::buffer::CellDiffOption::None) {
            cell.set_diff_option(ratatui::buffer::CellDiffOption::AlwaysUpdate);
        }
    }
    *last = now;
}

/// One frame of the console's screen, the SSH console's too.
pub(crate) fn ui(f: &mut Frame, app: &mut App) {
    draw_ui(f, app);
    redraw_beside_joined_symbols(f.buffer_mut(), &mut app.joined_symbols);
}

fn draw_ui(f: &mut Frame, app: &mut App) {
    // Minimum 3 lines for output + separator + input. A shell world with Hide Input has
    // neither of the last two (`console_hides_chrome`), and its terminal takes every row.
    let total_height = f.area().height.max(3);

    // A world switch, however it happened: TF's %textdiv for the world now shown.
    let console_switched = app.track_console_world();

    // Status display line (mud-status-display.md Job 4, plan D3): 0 or 1 rows, latched
    // via World::stats_line_shown rather than read live off World::current_stat_entries()
    // every frame. This is the entire point of the latch - see its own doc comment - and
    // is why this check happens up here, ONCE, before output_height (and therefore
    // dimensions_changed below) is computed at all: reading the live emptiness check
    // directly into the layout would let a `Char.Vitals` update that briefly adds or drops
    // a field re-trigger the resize storm dimensions_changed causes on every occurrence,
    // exactly what D3 says this line must never do.
    // The status line is the bottom pane's world's (the only pane while not split).
    let bottom_world = console_bottom_world(app);
    {
        let world = &mut app.worlds[bottom_world];
        if !world.stats_line_shown && !world.current_stat_entries().is_empty() {
            world.stats_line_shown = true;
        }
    }
    // Status Panel off (Settings or the world's own) takes the row away; the latch stays.
    let stats_line_height: u16 = app.status_line_rows(bottom_world);

    // Layout: output area, status line (0 or 1), separator bar (1 line - or TF's status
    // area, when a script has it), input area
    let separator_height = app.separator_rows();
    let input_total_height = app.console_input_rows();
    let output_height = total_height.saturating_sub(separator_height + input_total_height + stats_line_height);

    // Split (`/split`): the output area is the top pane, the bar between the panes (one
    // row) and the bottom pane: the top pane `/split -n` rows, else half with the bottom one
    // taking any odd row, and each pane one row at least. `output_height` is the focused
    // pane's rows from here on: paging, more-mode and the rest act on the focused pane, as
    // they act on the current world.
    // The map pane (`/map`, src/map) takes the top rows of the output area, its bar under
    // them; the panes below share what is left. Its height depends only on the area's
    // (never on the map's contents), so a room arriving never resizes the output.
    let map_block = app.console_map_block(output_height);
    let area_rows = output_height.saturating_sub(map_block).max(1);
    let pane_rows = match app.split {
        Some(_) => split_pane_rows(area_rows, app.split_top_rows),
        None => (0, area_rows),
    };
    let focused_rows = match app.split {
        Some(split) if split.focus_top => pane_rows.0,
        _ => pane_rows.1,
    };

    // Store output dimensions for scrolling and more-mode calculations
    // Use max(1) to prevent any division by zero elsewhere
    let new_output_height = focused_rows.max(1);
    let new_output_width = f.area().width.max(1);
    // Mark output for redraw if dimensions changed (terminal resize, a split)
    let whole_output = output_height.max(1);
    let dimensions_changed = new_output_height != app.output_height || new_output_width != app.output_width
        || pane_rows != app.pane_rows || whole_output != app.output_area_rows || map_block != app.map_rows;
    app.pane_rows = pane_rows;
    // The whole output area (the map pane's rows included): what the status line, the
    // separator bar and the input are placed below.
    app.output_area_rows = whole_output;
    app.map_rows = map_block;
    if dimensions_changed {
        app.needs_output_redraw = true;
        // Width/height change invalidates visual_line_offset (wrap counts differ);
        // reveal the truncated rows rather than hide the wrong number of them.
        for w in app.worlds.iter_mut() {
            if w.visual_line_offset > 0 {
                w.reset_visual_truncation();
            }
        }
    }
    app.output_height = new_output_height;
    app.output_width = new_output_width;
    app.screen_size = Some((f.area().width, f.area().height));
    // Send NAWS updates if terminal was resized
    if dimensions_changed {
        app.send_naws_to_all_worlds();
        // TF's RESIZE hook, run from the event loop rather than in the middle of a draw.
        app.tf_resize = Some((f.area().width, f.area().height));
    }
    // A shell world's PTY is as big as the output area of whoever shows it, the console
    // included: re-size it when that area changes (a terminal resize, the input area, a
    // status line) and when the console comes to or leaves a shell world. Otherwise the
    // PTY keeps the size it started at, and any rows it has beyond the output area are
    // drawn off the bottom - the newest text and the prompt. No-op if nothing changed.
    if dimensions_changed || console_switched {
        app.resize_shell_worlds();
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(output_height),
            Constraint::Length(stats_line_height),
            Constraint::Length(separator_height),
            Constraint::Length(input_total_height),
        ])
        .split(f.area());

    let output_area = chunks[0];
    // The map pane's rows at its top; the panes carry their own place below them
    // (`console_panes`), the split editor is laid out in what is left.
    let map_area = Rect { height: map_block.min(output_area.height), ..output_area };
    let below_map = Rect { y: output_area.y + map_area.height, height: output_area.height - map_area.height, ..output_area };
    let stats_line_area = chunks[1];
    let separator_area = chunks[2];
    let input_area = chunks[3];

    fit_input_area(app, input_area.width);

    // The frame the output area goes back to crossterm (a popup closed, the splash or the
    // split editor went), crossterm must repaint all of it: ratatui no longer blanks it
    // (`mark_painted_by_crossterm`), so what ratatui drew there last would otherwise stay.
    // These are `render_output_crossterm`'s own conditions for drawing.
    let crossterm_paints = console_panes(app).iter().any(|p| !app.worlds[p.world].showing_splash) && !app.editor.visible
        && !app.confirm_dialog.visible && !app.has_new_popup();
    if crossterm_paints && !app.output_painted_by_crossterm {
        app.needs_output_redraw = true;
    }
    app.output_painted_by_crossterm = crossterm_paints;

    if map_area.height > 0 {
        render_map_pane(f, app, map_area);
    }

    // Check if editor is visible - split the output area if so
    if app.editor.visible {
        let output_area = below_map;
        // Split output area horizontally into editor and world output
        let half_width = output_area.width / 2;
        let (editor_area, world_area) = match app.settings.editor_side {
            EditorSide::Left => {
                let editor = Rect {
                    x: output_area.x,
                    y: output_area.y,
                    width: half_width,
                    height: output_area.height,
                };
                let world = Rect {
                    x: output_area.x + half_width,
                    y: output_area.y,
                    width: output_area.width - half_width,
                    height: output_area.height,
                };
                (editor, world)
            }
            EditorSide::Right => {
                let world = Rect {
                    x: output_area.x,
                    y: output_area.y,
                    width: half_width,
                    height: output_area.height,
                };
                let editor = Rect {
                    x: output_area.x + half_width,
                    y: output_area.y,
                    width: output_area.width - half_width,
                    height: output_area.height,
                };
                (editor, world)
            }
        };

        // Render editor panel
        render_editor_panel(f, app, editor_area);

        // Render world output on the other half: the focused pane's world (a split's other
        // pane waits until the editor closes).
        render_output_area(f, app, world_area, app.current_world_index, false);
    } else {
        // Each pane (one, or a split's two with the bar between them)
        for pane in console_panes(app) {
            let area = Rect { x: output_area.x, y: output_area.y + pane.y, width: output_area.width, height: pane.rows.min(output_area.height.saturating_sub(pane.y)) };
            render_output_area(f, app, area, pane.world, pane.live_end);
        }
        if let Some(split) = app.split {
            let bar = Rect { x: output_area.x, y: output_area.y + app.map_rows + pane_rows.0, width: output_area.width, height: 1 };
            if bar.y < output_area.bottom() {
                render_pane_bar(f, app, bar, split.worlds(app.current_world_index).0, split.focus_top);
            }
        }
    }

    // Render the status display line (plan Job 4/D3) - a no-op when stats_line_area has
    // zero height, i.e. this world's latch hasn't fired (see the height computation above).
    render_stats_line(f, app, stats_line_area);

    if app.console_hides_chrome() {
        // A shell world with Hide Input: no bar and no input, only the terminal. Its
        // cursor is still set here, as render_input_area would: ratatui hides the cursor
        // at the end of any draw that sets none.
        if let Some((x, y)) = shell_grid_cursor(app) {
            f.set_cursor_position((x, y));
        }
    } else {
        // Render separator bar
        render_separator_bar(f, app, separator_area);

        // Render input area
        render_input_area(f, app, input_area);
    }

    // Render popups if visible (confirm dialog last so it's on top)
    render_confirm_dialog(f, app);
    render_find_popup(f, app);
    // New unified popup system - renders on top of old popups
    render_new_popup(f, app);
}

/// Whether a line should render with the ▶ new-text indicator in THIS instance.
///
/// The marker is owned per line (`OutputLine::display_id`), and everything rendered through
/// this module — the master console TUI and the `--console=` remote mirror alike — draws for
/// the local instance, whose id is `CONSOLE_DISPLAY_ID`. Ownership is assigned server-side
/// (`App::claim_world_for`), so two instances can never both claim the same line, and one
/// instance clearing its markers is invisible to the other.
///
/// Replaces the old `line_is_new(line)` seq-window test
/// against a pair of per-WORLD watermarks — a single shared pair could not express "new for
/// you but not for me". See `OutputLine::display_id` in main.rs.
#[inline]
fn line_is_new(line: &OutputLine) -> bool {
    line.display_id == Some(crate::CONSOLE_DISPLAY_ID)
}

/// Process an output line for display. Returns None if the line should be skipped.
/// Returns Some(processed_text) with emoji colorization, client prefix, timestamp/tags, and tab expansion applied.
pub(crate) fn process_output_line(line: &OutputLine, show_tags: bool, temp_convert_enabled: bool, zwj_enabled: bool, cached_now: &CachedNow) -> Option<String> {
    // Skip gagged lines unless show_tags (F2) is enabled; typed input never shows
    if line.is_hidden(show_tags) {
        return None;
    }
    // Under F2 a line a /substitute rewrote shows as the MUD sent it.
    let shown = line.shown_text(show_tags);
    // Skip lines that are only ANSI codes (cursor control garbage)
    if is_ansi_only_line(shown) {
        return None;
    }
    // For legitimate blank lines (empty or whitespace-only without background colors), render as blank
    if is_visually_empty(shown) && !has_background_color(shown) {
        return Some(String::new());
    }
    // Colorize square emoji (🟩🟨 etc.) with ANSI codes
    let text = colorize_square_emojis(shown, zwj_enabled);
    // Strip the MUD tag BEFORE adding any prefix. strip_mud_tag only fires on a line that
    // starts with '[', so prefixing first silently suppresses it — which is why /recall
    // output used to keep tags that the same line shows stripped when it arrives live. It
    // also has to be prefix-independent for /recall -D, where one result block holds the
    // same MUD line from the archive (🛢️) and from the live buffer (✨).
    let text = if show_tags { text } else { strip_mud_tag(&text) };
    // Add ✨ prefix for client-generated messages. Archive-sourced lines (/recall -D
    // results) are client-emitted but their text came out of scrollback.db, so they take
    // the 🛢️ prefix the draw loop adds instead — same as Page Up scrollback.
    let text = if !line.from_server && !line.archive_sourced {
        format!("✨ {}", text)
    } else {
        text
    };
    let processed = if show_tags {
        // Show timestamp + original text when tags are shown
        let text_with_temps = if temp_convert_enabled {
            convert_temperatures(&text)
        } else {
            text
        };
        format!("\x1b[36m{}\x1b[0m {}", line.format_timestamp_with_now(cached_now), text_with_temps)
    } else {
        text
    };
    Some(processed.replace('\t', "        "))
}

/// Exact wrap width the console output renderer uses for one line.
///
/// The `▶ ` (new-line-indicator) and `🛢️ ` (archive) prefixes are printed by the draw loop
/// rather than baked into the wrapped text, so their columns must be reserved here.
///
/// Every row-counting caller must go through this. A counter that wraps at a different width
/// than the renderer draws is exactly what let Page Up walk past rows that were on screen.
pub(crate) fn display_wrap_width(
    term_width: usize,
    marked_new: bool,
    from_archive: bool,
    nli_enabled: bool,
) -> usize {
    let mut width = term_width;
    if nli_enabled && marked_new {
        width = width.saturating_sub(NLI_PREFIX_WIDTH);
    }
    if from_archive {
        width = width.saturating_sub(ARCHIVE_PREFIX_WIDTH);
    }
    width
}

/// The text the console renderer actually wraps: `process_output_line` plus OSC 8 URL
/// wrapping and Discord-emoji links.
///
/// `None` means the line is not drawn at all (gagged without F2, or ANSI-only garbage).
/// `Some("")` means it draws as a single blank row.
pub(crate) fn expand_for_display(
    line: &OutputLine,
    show_tags: bool,
    settings: &Settings,
    cached_now: &CachedNow,
) -> Option<String> {
    let expanded = process_output_line(
        line,
        show_tags,
        settings.temp_convert_enabled,
        settings.zwj_enabled,
        cached_now,
    )?;
    if expanded.is_empty() {
        return Some(String::new());
    }
    // Wrap URLs with OSC 8 hyperlink sequences for terminal clickability - outside the
    // links the game marked itself (src/linkmark.rs), which are drawn from their marks.
    let with_links = auto_link(&expanded);
    // Convert Discord custom emojis to clickable :name: links (after URL wrapping to avoid
    // conflicts). Skipped when show_tags is on so users can see the original text.
    let converted = if show_tags {
        with_links
    } else {
        convert_discord_emojis_with_links(&with_links)
    };
    // Last line of defence against C1 controls (see `encoding::is_c1_control`). `decode`
    // already strips them from live MUD output, but this is also the path that draws text
    // coming back out of scrollback.db — Page Up's prepend and `/recall -D` — and rows
    // archived before that guard existed still carry them. Stripping here rather than at
    // the `Print` sites keeps `visible_width`/`display_rows` measuring the same string the
    // renderer emits.
    let text = crate::encoding::strip_c1_controls(converted);
    // No underline under block, shade or box-drawing art, as in the GUIs.
    let text = match no_underline_on_blocks(&text) {
        std::borrow::Cow::Borrowed(_) => text,
        std::borrow::Cow::Owned(changed) => changed,
    };
    // Color Offset (src/contrast.rs): escape codes only, so the rows are the same.
    let bg = crate::contrast::console_default_bg(settings.theme);
    Some(match crate::contrast::adjust_sgr_line(&text, settings.console_color_offset() as u32, bg) {
        std::borrow::Cow::Borrowed(_) => text,
        std::borrow::Cow::Owned(adjusted) => adjusted,
    })
}

/// A block-element or shade character (U+2580-U+259F): the characters the GUIs draw as
/// filled cells (native `core::style` `Cell::Block`, app.js `BLOCK_ELEMENT_LAYERS`), which
/// no interface underlines. Box drawing (U+2500-U+257F) is not one: it is underlined.
pub(crate) fn is_block_graphic(c: char) -> bool {
    ('\u{2580}'..='\u{259F}').contains(&c)
}

/// The console's half of "an underline goes under text, spaces and box drawing, never under
/// block or shade art" (user reports 2026-12-02: ANSI art drawn with SGR 4 on its `░░` and
/// `▄▄` columns showed a line along every row in the GUIs; then a brick wall of underlined
/// `┴┬` needed its underline for the mortar line between rows, as the 8bit client draws
/// it): while an underline is on, a run of `is_block_graphic` characters is preceded by
/// `ESC[24m` and the underline is put back (as it was set: `4`, `21`, `4:3`) before the
/// next character that isn't one. Escape codes only, so rows and widths are unchanged; an
/// OSC string (Clay's own OSC 8 links) is copied through untouched. Borrows the line when
/// nothing changes.
pub(crate) fn no_underline_on_blocks(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("\x1b[") || !text.chars().any(is_block_graphic) {
        return std::borrow::Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    // The parameter that turned the underline on, while it is on.
    let mut underline: Option<&str> = None;
    // An `ESC[24m` of ours stands.
    let mut held = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    let start = i + 2;
                    let mut j = start;
                    while j < bytes.len() && !(0x40..=0x7E).contains(&bytes[j]) {
                        j += 1;
                    }
                    if j >= bytes.len() {
                        break;
                    }
                    if bytes[j] == b'm' {
                        let before = underline;
                        underline = sgr_underline(&text[start..j], underline);
                        // The line's own code set the underline afresh (or ended it): ours
                        // no longer stands.
                        if underline != before || text[start..j].split(';').any(|p| p == "4" || p.starts_with("4:") || p == "21") {
                            held = false;
                        }
                    }
                    i = j + 1;
                }
                b']' => {
                    // OSC: to BEL or ST.
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j] != 0x07 && !(bytes[j] == 0x1b && bytes.get(j + 1) == Some(&b'\\')) {
                        j += 1;
                    }
                    i = if j < bytes.len() && bytes[j] == 0x07 { j + 1 } else { (j + 2).min(bytes.len()) };
                }
                // Any other escape: the ESC alone (what follows may be a character).
                _ => i += 1,
            }
            continue;
        }
        let c = text[i..].chars().next().unwrap_or(' ');
        let graphic = is_block_graphic(c);
        if let Some(param) = underline {
            if graphic != held {
                let s = out.get_or_insert_with(|| String::with_capacity(text.len() + 32));
                s.push_str(&text[copied..i]);
                if graphic {
                    s.push_str("\x1b[24m");
                } else {
                    s.push_str("\x1b[");
                    s.push_str(param);
                    s.push('m');
                }
                copied = i;
                held = graphic;
            }
        }
        i += c.len_utf8();
    }
    match out {
        Some(mut s) => {
            s.push_str(&text[copied..]);
            if held {
                if let Some(param) = underline {
                    s.push_str("\x1b[");
                    s.push_str(param);
                    s.push('m');
                }
            }
            std::borrow::Cow::Owned(s)
        }
        None => std::borrow::Cow::Borrowed(text),
    }
}

/// The underline after an SGR's `params` (`ESC[<params>m`), from `now`: the parameter that
/// set it (`4`, `21`, `4:<style>`), or `None` once ended. A 38/48/58 colour's own numbers
/// are skipped, so the `4` of `38;5;4` is a colour, not an underline.
fn sgr_underline<'a>(params: &'a str, now: Option<&'a str>) -> Option<&'a str> {
    let parts: Vec<&str> = params.split(';').collect();
    let mut state = now;
    let mut k = 0;
    while k < parts.len() {
        let p = parts[k];
        if let Some(style) = p.strip_prefix("4:") {
            state = if style == "0" { None } else { Some(p) };
        } else if !p.contains(':') {
            match p.parse::<u32>().unwrap_or(if p.is_empty() { 0 } else { u32::MAX }) {
                0 | 24 => state = None,
                4 | 21 => state = Some(p),
                38 | 48 | 58 => {
                    k += match parts.get(k + 1).copied() {
                        Some("5") => 2,
                        Some("2") => 4,
                        _ => 0,
                    };
                }
                _ => {}
            }
        }
        k += 1;
    }
    state
}

/// `wrap_urls_with_osc8` for the text outside link marks: a URL the game wrapped in a link
/// of its own (a mark, whoever's key it carries) is that link's, not also a second one
/// nested inside it.
pub(crate) fn auto_link(text: &str) -> String {
    let marks = crate::linkmark::mark_ranges(text);
    if marks.is_empty() {
        return wrap_urls_with_osc8(text);
    }
    let mut out = String::with_capacity(text.len() + 32);
    let mut at = 0;
    let mut inside = false;
    for mark in marks {
        let between = &text[at..mark.start];
        if inside {
            out.push_str(between);
        } else {
            out.push_str(&wrap_urls_with_osc8(between));
        }
        let raw = &text[mark.clone()];
        out.push_str(raw);
        inside = raw != crate::linkmark::CLOSE;
        at = mark.end;
    }
    if inside {
        out.push_str(&text[at..]);
    } else {
        out.push_str(&wrap_urls_with_osc8(&text[at..]));
    }
    out
}

/// Makes each of a line's rows carry its own links, for the painter, which sees a row at a
/// time (and not always every row of a line): a link open at a row's end is closed there
/// and opened again on the next, and a row with a link begins with a tag only this file
/// reads, `ESC [ seq ; links-before ; continues y`, which tells the painter which link of
/// the line each one is. Rows are the console's own strings: neither the tag nor these
/// marks is ever stored or sent, and `render_row` takes both out before anything is printed.
pub(crate) fn link_rows(rows: &mut [String], key: u64, seq: u64) {
    use crate::linkmark::{self, Kind, Piece};
    if key == 0 || !rows.iter().any(|r| linkmark::may_have_mark(r)) {
        return;
    }
    // The link open at the end of the row before, as its mark, and whether it is a command.
    let mut open: Option<(String, bool)> = None;
    // Command links begun so far in the line.
    let mut commands = 0usize;
    for row in rows.iter_mut() {
        let begins_in = open.clone();
        let before = commands;
        let mut any = begins_in.is_some();
        for piece in linkmark::pieces(row, key) {
            match piece {
                Piece::Open { mark, raw } => {
                    any = true;
                    let is_command = mark.kind == Kind::Command;
                    if is_command {
                        commands += 1;
                    }
                    open = Some((raw.to_string(), is_command));
                }
                Piece::Close => open = None,
                Piece::Text(_) => {}
            }
        }
        if !any {
            continue;
        }
        let continues = begins_in.as_ref().is_some_and(|(_, is_command)| *is_command);
        let mut tagged = format!("\x1b[{};{};{}y", seq, before, u8::from(continues));
        if let Some((raw, _)) = &begins_in {
            tagged.push_str(raw);
        }
        tagged.push_str(row);
        if open.is_some() {
            tagged.push_str(linkmark::CLOSE);
        }
        *row = tagged;
    }
}

/// The tag `link_rows` puts in front of a row: (line seq, command links before this row,
/// whether the row begins inside one), and the row after it.
fn row_tag(row: &str) -> Option<(u64, usize, bool, &str)> {
    let rest = row.strip_prefix("\x1b[")?;
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == ';'))?;
    if rest.as_bytes()[end] != b'y' {
        return None;
    }
    let mut numbers = rest[..end].split(';');
    let seq = numbers.next()?.parse().ok()?;
    let before = numbers.next()?.parse().ok()?;
    let continues = numbers.next()? == "1";
    Some((seq, before, continues, &rest[end + 1..]))
}

/// A command link's stretch of one row: its line and number in the line, and the columns
/// of the row's own text it covers (`end` is one past the last).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowLink {
    pub seq: u64,
    pub ord: usize,
    pub start: usize,
    pub end: usize,
    pub command: String,
    pub hint: String,
}

/// One composed row as the terminal gets it: no link mark and no row tag (a terminal has
/// no use for either, and some would print them), a web link or a picture as an OSC 8
/// hyperlink around its words, a command link underlined, and the one link mode has chosen
/// (`selected`: line seq and number) in reverse. `found` collects the row's command links.
pub(crate) fn render_row<'a>(
    row: &'a str,
    key: u64,
    selected: Option<(u64, usize)>,
    mut found: Option<&mut Vec<RowLink>>,
) -> std::borrow::Cow<'a, str> {
    use crate::linkmark::{self, Kind, Piece};
    let Some((seq, before, continues, rest)) = row_tag(row) else {
        // No link of ours in it; a mark anyway is someone else's and goes.
        return linkmark::strip(row);
    };
    let mut out = String::with_capacity(rest.len() + 16);
    let mut column = 0usize;
    let mut next_ord = before;
    let mut first_open = true;
    // The link that is open: its mark, its number when it is a command, where it began.
    let mut open: Option<(linkmark::Mark, Option<usize>, usize)> = None;
    // What draws a command link, written again after every colour code inside it (a reset
    // in the link's own words would otherwise end the underline).
    let decoration = |ord: Option<usize>| -> &'static str {
        match ord {
            Some(ord) if selected == Some((seq, ord)) => "\x1b[4m\x1b[7m",
            Some(_) => "\x1b[4m",
            None => "",
        }
    };
    let close = |out: &mut String, open: &mut Option<(linkmark::Mark, Option<usize>, usize)>, column: usize, found: &mut Option<&mut Vec<RowLink>>| {
        let Some((mark, ord, start)) = open.take() else { return };
        match ord {
            Some(ord) => {
                out.push_str("\x1b[24m\x1b[27m");
                if let Some(found) = found.as_deref_mut() {
                    found.push(RowLink { seq, ord, start, end: column, command: mark.target, hint: mark.hint });
                }
            }
            None if linkmark::is_web_address(&mark.target) => out.push_str("\x1b]8;;\x07"),
            None => {}
        }
    };
    for piece in linkmark::pieces(rest, key) {
        match piece {
            Piece::Open { mark, .. } => {
                close(&mut out, &mut open, column, &mut found);
                let ord = if mark.kind != Kind::Command {
                    None
                } else if first_open && continues {
                    Some(before.saturating_sub(1))
                } else {
                    next_ord += 1;
                    Some(next_ord - 1)
                };
                first_open = false;
                match ord {
                    Some(_) => out.push_str(decoration(ord)),
                    None if linkmark::is_web_address(&mark.target) => {
                        out.push_str("\x1b]8;;");
                        out.push_str(&mark.target);
                        out.push('\x07');
                    }
                    None => {}
                }
                open = Some((mark, ord, column));
            }
            Piece::Close => close(&mut out, &mut open, column, &mut found),
            Piece::Text(text) => {
                column += crossterm_visible_width(text);
                match open.as_ref().and_then(|(_, ord, _)| *ord) {
                    Some(ord) => {
                        // After each colour code in the link's words, its look again.
                        let mut at = 0;
                        while let Some(off) = text[at..].find("\x1b[") {
                            let from = at + off;
                            let Some(len) = text[from + 2..].find(|c: char| !(c.is_ascii_digit() || c == ';')) else { break };
                            let end = from + 2 + len + 1;
                            out.push_str(&text[at..end.min(text.len())]);
                            if text.as_bytes()[end - 1] == b'm' {
                                out.push_str(decoration(Some(ord)));
                            }
                            at = end.min(text.len());
                        }
                        out.push_str(&text[at..]);
                    }
                    None => out.push_str(text),
                }
            }
        }
    }
    close(&mut out, &mut open, column, &mut found);
    std::borrow::Cow::Owned(out)
}

/// The wrapped rows of one line, exactly as the console renderer will draw them.
/// Empty vec when the line is not drawn.
pub(crate) fn display_wrapped(
    line: &OutputLine,
    term_width: usize,
    show_tags: bool,
    settings: &Settings,
    cached_now: &CachedNow,
) -> Vec<String> {
    display_wrapped_as(line, term_width, line_is_new(line), show_tags, settings, cached_now)
}

/// As `display_wrapped`, but with the ▶-ownership answer supplied rather than read off the
/// line.
///
/// Only more-mode's arrival budgeting needs this: when output lands on a world nobody is
/// watching, the line is not owned by anyone *yet* but will be claimed by whoever looks next,
/// so the budget has to reserve the indicator's columns for a marker that does not exist on
/// the line at this instant. Everything that measures what is on screen right now uses
/// `display_wrapped`.
pub(crate) fn display_wrapped_as(
    line: &OutputLine,
    term_width: usize,
    marked_new: bool,
    show_tags: bool,
    settings: &Settings,
    cached_now: &CachedNow,
) -> Vec<String> {
    let text = match expand_for_display(line, show_tags, settings, cached_now) {
        Some(t) => t,
        None => return Vec::new(),
    };
    if text.is_empty() {
        return vec![String::new()];
    }
    // TF's %wrapsize, when a script has set one, short of the window's edge.
    let term_width = match settings.wrap_columns {
        0 => term_width,
        cols => term_width.min(cols),
    };
    let width = display_wrap_width(
        term_width,
        marked_new,
        line.shows_archive_prefix(),
        // Only the ▶ character takes columns; the glow (New Background) is behind the text.
        settings.nli_prefix(),
    );
    wrap_ansi_line(&text, width, settings.wrapspace as usize)
}

/// Number of screen rows `line` occupies. 0 when the line is not drawn at all.
///
/// This is the single source of truth for row budgeting (page scrolling, more-mode pause
/// and release accounting). It calls the same functions the renderer calls, so it cannot
/// drift from what is actually on screen — unlike the `div_ceil` estimate it replaced,
/// which ignored word-wrap ragged edges, the `show_tags` timestamp, the `✨ ` client
/// prefix, and the `▶ `/`🛢️ ` prefix widths, and so under-counted every long line.
///
/// Returning 0 for gagged lines also retires the ad-hoc `show_tags || !line.gagged` guards
/// the row-walking loops used to carry.
pub(crate) fn display_rows(
    line: &OutputLine,
    term_width: usize,
    show_tags: bool,
    settings: &Settings,
    cached_now: &CachedNow,
) -> usize {
    display_wrapped(line, term_width, show_tags, settings, cached_now).len()
}

/// The bottom anchor of the console viewport, in exact rows: the display ends after row
/// `rows` (1-based) of logical line `line`.
///
/// This is the row-resolution form of the `(World::scroll_offset, World::visual_line_offset)`
/// pair — `visual_line_offset == 0` denormalizes to "all rows of that line". Ordering is row
/// order, so anchors can be compared and clamped directly.
///
/// Scrolling has to be expressed in rows rather than logical lines: a single wrapped
/// paragraph can be taller than the screen, so a line-granular anchor cannot honor "keep the
/// top two rows on a Page Up" and will skip content outright at the page boundary.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct Anchor {
    pub line: usize,
    pub rows: usize,
}

/// TF's %textdiv divider as the console draws it (`console_divider`): the rows it takes
/// (one divider row, or a screen-high blank for "clear"), above or below the line with
/// seq `line_seq`. They count as that line's rows, so paging stays row-exact across it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DividerRows {
    pub line_seq: u64,
    pub below: bool,
    pub rows: usize,
    pub clear: bool,
}

/// Where `world`'s %textdiv divider goes on the console (`World::console_textdiv`), if
/// anywhere: above the first line drawn after what the console had seen, else - for
/// "always" and "clear" - below the last line drawn before it. A screen-high blank for
/// "clear", which draws the old text out of view the way TF clears it.
pub(crate) fn console_divider(world: &World, settings: &Settings, show_tags: bool, visible_height: usize) -> Option<DividerRows> {
    let textdiv = world.console_textdiv?;
    // The setting may have changed since the console arrived (a CLEAR's block stands anyway).
    if !textdiv.forced {
        crate::TextDivMode::from_setting(&settings.textdiv)?;
    }
    let now = CachedNow::new();
    let drawn = |l: &OutputLine| expand_for_display(l, show_tags, settings, &now).is_some();
    let lines = &world.output_lines;
    // output_lines is sorted by seq (see CLAUDE.md), so the new text is one tail.
    let first_new = match textdiv.after_seq {
        Some(seen) => lines.partition_point(|l| l.seq <= seen),
        None => 0,
    };
    let clear = textdiv.mode == crate::TextDivMode::Clear;
    let rows = if clear { visible_height.max(1) } else { 1 };
    if let Some(line) = lines[first_new..].iter().find(|l| drawn(l)) {
        return Some(DividerRows { line_seq: line.seq, below: false, rows, clear });
    }
    if textdiv.mode == crate::TextDivMode::On {
        return None;
    }
    lines[..first_new].iter().rev().find(|l| drawn(l))
        .map(|line| DividerRows { line_seq: line.seq, below: true, rows, clear })
}

/// The divider's own rows, to splice into `line`'s wrapped rows (`splice_divider`).
fn divider_rows(divider: &DividerRows, settings: &Settings, term_width: usize) -> Vec<String> {
    let text = if divider.clear {
        String::new()
    } else {
        // One row, as RowMetrics counts it: cut to the width rather than wrapped.
        crate::tf::status::cut_to(&settings.textdiv_str, term_width.max(1)).0
    };
    vec![text; divider.rows]
}

/// Add the console's %textdiv rows to `wrapped` (`line`'s rows, as the draw loop builds
/// them) when the divider belongs to that line. Neutral rows: no ▶, 🛢️ or highlight.
fn splice_divider(
    wrapped: &mut Vec<(String, bool, Option<String>, bool, bool)>,
    line: &OutputLine,
    divider: Option<&DividerRows>,
    settings: &Settings,
    term_width: usize,
) {
    let Some(divider) = divider.filter(|d| d.line_seq == line.seq) else { return };
    if wrapped.is_empty() {
        return;
    }
    let rows = divider_rows(divider, settings, term_width).into_iter().map(|t| (t, false, None, false, false));
    if divider.below {
        wrapped.extend(rows);
    } else {
        wrapped.splice(0..0, rows);
    }
}

/// Everything needed to measure how tall a line renders, bundled so the walking helpers below
/// don't take six arguments each. Borrows only `Settings`, so callers can still hold a
/// `&mut World` from a disjoint field of `App` at the same time.
pub(crate) struct RowMetrics<'a> {
    settings: &'a Settings,
    show_tags: bool,
    width: usize,
    now: CachedNow,
    /// The console's %textdiv rows, counted as their line's (`for_console`).
    divider: Option<DividerRows>,
}

impl<'a> RowMetrics<'a> {
    pub(crate) fn new(settings: &'a Settings, show_tags: bool, width: usize) -> Self {
        RowMetrics { settings, show_tags, width: width.max(1), now: CachedNow::new(), divider: None }
    }

    /// The console's own measure of its current world: as `new`, plus the rows TF's
    /// %textdiv divider adds there - so Page Up/Down and the partial-line anchor agree with
    /// what the console draws. Budgets for output that hasn't been drawn yet (more-mode)
    /// and measures for other viewers' widths use `new`.
    pub(crate) fn for_console(app: &'a App) -> Self {
        RowMetrics::new(&app.settings, app.show_tags, (app.output_width as usize).max(1))
            .with_divider(app.console_divider_rows())
    }

    /// These metrics with the console's %textdiv rows counted (`App::console_divider_rows`)
    /// - for a caller that goes on to change the world, which `for_console` would hold.
    pub(crate) fn with_divider(mut self, divider: Option<DividerRows>) -> Self {
        self.divider = divider;
        self
    }

    /// Rows this line occupies on screen; 0 if it isn't drawn at all.
    pub(crate) fn rows(&self, line: &OutputLine) -> usize {
        let rows = display_rows(line, self.width, self.show_tags, self.settings, &self.now);
        match self.divider {
            Some(d) if d.line_seq == line.seq && rows > 0 => rows + d.rows,
            _ => rows,
        }
    }

    /// Rows this line will occupy once `marked_new` is decided, for budgeting output that has
    /// not been claimed yet. See `display_wrapped_as`.
    pub(crate) fn rows_as(&self, line: &OutputLine, marked_new: bool) -> usize {
        display_wrapped_as(line, self.width, marked_new, self.show_tags, self.settings, &self.now).len()
    }

    fn prev_drawn(&self, lines: &[OutputLine], idx: usize) -> Option<usize> {
        (0..idx).rev().find(|&i| self.rows(&lines[i]) > 0)
    }

    fn next_drawn(&self, lines: &[OutputLine], idx: usize) -> Option<usize> {
        (idx + 1..lines.len()).find(|&i| self.rows(&lines[i]) > 0)
    }

    fn last_drawn(&self, lines: &[OutputLine]) -> Option<usize> {
        (0..lines.len()).rev().find(|&i| self.rows(&lines[i]) > 0)
    }

    /// Read the world's current viewport anchor. `None` when nothing is drawable.
    pub(crate) fn anchor_of(&self, world: &World) -> Option<Anchor> {
        let lines = &world.output_lines;
        if lines.is_empty() {
            return None;
        }
        let start = world.scroll_offset.min(lines.len() - 1);
        // scroll_offset can sit on a gagged line (gagged lines are appended, not removed);
        // the renderer draws the nearest drawn line at or below it.
        let line = if self.rows(&lines[start]) > 0 {
            start
        } else {
            self.prev_drawn(lines, start).or_else(|| self.next_drawn(lines, start))?
        };
        let total = self.rows(&lines[line]);
        // A visual_line_offset at or beyond the line's height is not a truncation — the
        // renderer's `wrapped.len() > visual_line_offset` guard declines it.
        let rows = if world.visual_line_offset > 0 && world.visual_line_offset < total {
            world.visual_line_offset
        } else {
            total
        };
        Some(Anchor { line, rows })
    }

    /// Write an anchor back to the world, normalizing "all rows shown" to
    /// `visual_line_offset == 0`.
    ///
    /// Setting `visual_line_offset` equal to the line's full height would be a silent
    /// mis-render: the renderer's truncation guard is `wrapped.len() > visual_line_offset`,
    /// so on equality it declines and truncates some *earlier* line instead.
    pub(crate) fn apply_anchor(&self, world: &mut World, anchor: Anchor) {
        let total = world
            .output_lines
            .get(anchor.line)
            .map(|l| self.rows(l))
            .unwrap_or(0);
        let full = anchor.rows >= total;
        world.visual_line_offset = if full { 0 } else { anchor.rows };
        // When fully showing the last drawn line, park scroll_offset on the true end of the
        // buffer so `is_at_bottom()` (and every "is the user following output" check built on
        // it) still reports true even if trailing lines are gagged.
        world.scroll_offset = if full && self.next_drawn(&world.output_lines, anchor.line).is_none() {
            world.output_lines.len().saturating_sub(1)
        } else {
            anchor.line
        };
    }

    /// Move the anchor back by exactly `n` drawn rows. Saturates at the first drawn row of
    /// the buffer.
    pub(crate) fn back(&self, world: &World, anchor: Anchor, mut n: usize) -> Anchor {
        let lines = &world.output_lines;
        let mut cur = anchor;
        loop {
            if n < cur.rows {
                cur.rows -= n;
                return cur;
            }
            n -= cur.rows;
            match self.prev_drawn(lines, cur.line) {
                Some(prev) => cur = Anchor { line: prev, rows: self.rows(&lines[prev]) },
                // Out of buffer: stay on the first row we can still show.
                None => return Anchor { line: cur.line, rows: 1 },
            }
            if n == 0 {
                return cur;
            }
        }
    }

    /// Move the anchor forward by exactly `n` drawn rows. Saturates at the last drawn row.
    pub(crate) fn forward(&self, world: &World, anchor: Anchor, mut n: usize) -> Anchor {
        let lines = &world.output_lines;
        let mut cur = anchor;
        loop {
            let total = self.rows(&lines[cur.line]);
            let room = total.saturating_sub(cur.rows);
            if n <= room {
                cur.rows += n;
                return cur;
            }
            n -= room;
            match self.next_drawn(lines, cur.line) {
                Some(next) => {
                    // Stepping onto the next line's first row costs one of the n rows.
                    cur = Anchor { line: next, rows: 1 };
                    n -= 1;
                }
                None => return Anchor { line: cur.line, rows: total },
            }
            if n == 0 {
                return cur;
            }
        }
    }

    /// The highest anchor that can still fill the screen — i.e. the anchor whose viewport
    /// begins at the first drawn row of the buffer. Scrolling up past this only redraws the
    /// same screen, so it is the clamp for Page Up.
    pub(crate) fn top_anchor(&self, world: &World, visible_height: usize) -> Option<Anchor> {
        let lines = &world.output_lines;
        let mut acc = 0usize;
        for (idx, line) in lines.iter().enumerate() {
            let rows = self.rows(line);
            if rows == 0 {
                continue;
            }
            if acc + rows >= visible_height {
                return Some(Anchor { line: idx, rows: visible_height - acc });
            }
            acc += rows;
        }
        // Whole buffer is shorter than the screen: the bottom is also the top.
        let last = self.last_drawn(lines)?;
        Some(Anchor { line: last, rows: self.rows(&lines[last]) })
    }

    /// The lowest anchor: the last drawn row in the buffer.
    pub(crate) fn bottom_anchor(&self, world: &World) -> Option<Anchor> {
        let last = self.last_drawn(&world.output_lines)?;
        Some(Anchor { line: last, rows: self.rows(&world.output_lines[last]) })
    }

    /// True when nothing is drawable above the viewport's top row.
    pub(crate) fn at_top(&self, world: &World, anchor: Anchor, visible_height: usize) -> bool {
        match self.top_anchor(world, visible_height) {
            Some(top) => anchor <= top,
            None => true,
        }
    }
}

/// Which collected rows are actually shown, given a bottom-anchored viewport of
/// `visible_height` rows. Returned as ranges into the collected row vector so no row data is
/// copied. A `None` tail means one contiguous slice — the normal case, and the only case that
/// can ever be correct when the user is reading scrollback.
///
/// The two-range form is the new-line-indicator "old context" composition: when new (▶) text
/// fills the screen, `min_old_context` old rows stay pinned at the top so the new block has
/// something to sit under, and rows are dropped out of the *middle* to make room.
///
/// That splice is only legitimate when it actually has old context to preserve and new rows to
/// preserve it for. Without those guards it fired on an all-old buffer purely because the row
/// total happened to land in `(visible_height, visible_height + min_old_context]`, silently
/// discarding 1-2 rows out of the middle of the screen — the "Page Up skipped lines and a
/// paragraph starts mid-sentence" bug, which also made rows blink in and out at the *top* of
/// the window on resize as the total slid in and out of that two-wide band. Pass
/// `min_old_context == 0` to disable it outright (done whenever the user is scrolled back,
/// where every row is old by definition).
///
/// `old_prefix` is the number of leading rows that are *not* new-marked.
pub(crate) fn visible_row_ranges(
    row_count: usize,
    visible_height: usize,
    min_old_context: usize,
    old_prefix: usize,
) -> (Range<usize>, Option<Range<usize>>) {
    if row_count <= visible_height {
        return (0..row_count, None);
    }
    let anchor_start = row_count - visible_height;

    // How much old context a plain bottom anchor would already leave on screen.
    let context_if_anchored = old_prefix.saturating_sub(anchor_start);
    // Never let the pinned context crowd out the whole viewport.
    let context = old_prefix
        .min(min_old_context)
        .min(visible_height.saturating_sub(1));

    if min_old_context > 0
        && row_count <= visible_height + min_old_context
        && context > 0
        // There must be new rows for the context to sit under...
        && old_prefix < row_count
        // ...and a plain bottom anchor must not already keep enough of them.
        && context_if_anchored < min_old_context
    {
        let newest_count = visible_height - context;
        let tail_start = row_count - newest_count;
        return (0..context, Some(tail_start..row_count));
    }

    (anchor_start..row_count, None)
}

/// Number of leading rows that are not new-marked, given a per-row "is new" probe.
fn old_row_prefix<T>(rows: &[T], is_new: impl Fn(&T) -> bool) -> usize {
    rows.iter().take_while(|r| !is_new(r)).count()
}

/// A single visual line as it would appear in the output display.
/// Used by `build_display_lines()` for testable display logic.
#[derive(Debug, Clone)]
pub struct DisplayLine {
    /// The text content of the visual line (may contain ANSI sequences)
    pub text: String,
    /// True if this line is marked as new/unseen
    pub marked_new: bool,
    /// True if this line matches highlight actions (F8)
    pub highlight_f8: bool,
    /// Optional highlight color from /highlight action
    pub highlight_color: Option<String>,
    /// True if this line was loaded from the scrollback archive (draws the 🛢️ prefix)
    pub from_archive: bool,
}

/// Build the list of visual lines that would be displayed in the output area.
/// This is the pure, testable core of `render_output_crossterm` — it computes
/// which lines are visible given the world state, settings, and terminal dimensions,
/// but does NOT perform any terminal I/O.
pub fn build_display_lines(
    world: &World,
    settings: &Settings,
    visible_height: usize,
    term_width: usize,
    show_tags: bool,
) -> Vec<DisplayLine> {
    let new_line_indicator = settings.nli_drawn();
    let cached_now = CachedNow::new();

    let expand_and_wrap = |line: &OutputLine, term_width: usize, show_tags: bool, highlight_f8: bool, cached_now: &CachedNow| -> Vec<(String, bool, Option<String>, bool, bool)> {
        let rows = display_wrapped(line, term_width, show_tags, settings, cached_now);
        if rows.len() == 1 && rows[0].is_empty() {
            // Blank line: drawn as one empty row with no ▶/🛢️ prefix, matching the draw loop.
            return vec![(String::new(), false, None, false, false)];
        }
        let hl_color = line.highlight_color.clone();
        let mn = line_is_new(line);
        let fa = line.shows_archive_prefix();
        rows.into_iter()
            .map(|s| (s, highlight_f8, hl_color.clone(), mn, fa))
            .collect()
    };

    // Old-context composition only makes sense while following live output; during
    // scrollback every row is old and splicing would discard rows out of the middle.
    let min_old_context: usize = if new_line_indicator && world.is_at_bottom() { 2 } else { 0 };

    if world.output_lines.is_empty() {
        return Vec::new();
    }

    // Normal unfiltered rendering
    let end_line = world.scroll_offset.min(world.output_lines.len().saturating_sub(1));
    // TF's %textdiv, when the console arrived at this world with a script's %textdiv set.
    let divider = console_divider(world, settings, show_tags, visible_height);

    let mut rev_lines: Vec<(String, bool, Option<String>, bool, bool)> = Vec::with_capacity(visible_height + 8);
    let mut first_line_idx = end_line;
    let mut old_visual_count: usize = 0;
    let mut applied_vlo = false;
    for line_idx in (0..=end_line).rev() {
        first_line_idx = line_idx;
        let line = &world.output_lines[line_idx];
        // No highlight action matching in this pure function (would need compiled patterns)
        let highlight = false;
        let mut wrapped = expand_and_wrap(line, term_width, show_tags, highlight, &cached_now);
        splice_divider(&mut wrapped, line, divider.as_ref(), settings, term_width);

        if !applied_vlo && world.visual_line_offset > 0
           && !wrapped.is_empty() && wrapped.len() > world.visual_line_offset {
            wrapped.truncate(world.visual_line_offset);
            applied_vlo = true;
        }

        let is_new = line_is_new(line);
        for w in wrapped.into_iter().rev() {
            rev_lines.push(w);
        }
        if !is_new {
            old_visual_count += 1;
        }

        // Keep collecting past a screenful only when the old-context composition is live and
        // still needs old rows to pin at the top; min_old_context is 0 otherwise, so
        // scrollback stops at exactly one screenful.
        if rev_lines.len() >= visible_height && old_visual_count >= min_old_context {
            break;
        }
        if rev_lines.len() >= visible_height * 2 {
            break;
        }
    }
    rev_lines.reverse();
    let mut visual_lines = rev_lines;

    // Pad from below only when the buffer above genuinely ran out. Never when the anchor is
    // deliberately hiding the rest of its line (`visual_line_offset`): those hidden rows, and
    // everything after them, are either held back by more-mode or simply below the viewport,
    // and pulling them up would both defeat the pause and punch a gap into the screen.
    if visual_lines.len() < visible_height && first_line_idx == 0 && !applied_vlo {
        for line_idx in (end_line + 1)..world.output_lines.len() {
            let line = &world.output_lines[line_idx];
            let highlight = false;
            let mut wrapped = expand_and_wrap(line, term_width, show_tags, highlight, &cached_now);
            splice_divider(&mut wrapped, line, divider.as_ref(), settings, term_width);

            for w in wrapped {
                visual_lines.push(w);
            }

            if visual_lines.len() >= visible_height {
                break;
            }
        }
    }

    // Build the final display slice (see visible_row_ranges for the NLI composition rules)
    let old_prefix = old_row_prefix(&visual_lines, |(_, _, _, mn, _)| *mn);
    let (head, tail) = visible_row_ranges(visual_lines.len(), visible_height, min_old_context, old_prefix);
    let mut final_lines: Vec<(String, bool, Option<String>, bool, bool)> =
        visual_lines[head].to_vec();
    if let Some(tail) = tail {
        final_lines.extend_from_slice(&visual_lines[tail]);
    }

    final_lines.into_iter().map(|(text, highlight_f8, highlight_color, marked_new, from_archive)| {
        DisplayLine { text, marked_new, highlight_f8, highlight_color, from_archive }
    }).collect()
}

/// One pane of the console's output area: the only one, or one of a split's two
/// (`/split`), as `console_panes` lays them out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ConsolePane {
    pub world: usize,
    /// The first row it is drawn on, and how many.
    pub y: u16,
    pub rows: u16,
    pub focused: bool,
    /// Show the world's newest lines whatever its scroll position: the pane without the
    /// focus showing the focused pane's world too, so one can be scrolled back while the
    /// other follows.
    pub live_end: bool,
}

/// The console's output panes, top to bottom: one, or a split's two with the bar between
/// them on row `pane_rows.0` (`ui()` lays them out).
pub(crate) fn console_panes(app: &App) -> Vec<ConsolePane> {
    let current = app.current_world_index;
    match app.split {
        Some(split) => {
            let (top_rows, bottom_rows) = app.pane_rows;
            let (top, bottom) = split.worlds(current);
            let twice = split.other == current;
            vec![
                ConsolePane { world: top, y: app.map_rows, rows: top_rows.max(1), focused: split.focus_top, live_end: twice && !split.focus_top },
                ConsolePane { world: bottom, y: app.map_rows + top_rows + 1, rows: bottom_rows.max(1), focused: !split.focus_top, live_end: twice && split.focus_top },
            ]
        }
        None => vec![ConsolePane { world: current, y: app.map_rows, rows: app.output_height.max(1), focused: true, live_end: false }],
    }
}

/// The world in the bottom pane - the only one while not split - which the separator bar
/// and the status line belong to.
pub(crate) fn console_bottom_world(app: &App) -> usize {
    match app.split {
        Some(split) => split.worlds(app.current_world_index).1,
        None => app.current_world_index,
    }
}

/// One output row as composed for drawing: (text, F8 highlight, /highlight colour, ▶ new,
/// from the archive).
pub(crate) type PaneRow = (String, bool, Option<String>, bool, bool);

/// Calculate visible width of a string (excluding ANSI escape sequences including OSC 8)
fn crossterm_visible_width(s: &str) -> usize {
    let mut width = 0;
    let mut in_csi = false;   // CSI sequence: \x1b[...
    let mut in_osc = false;   // OSC sequence: \x1b]...
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Handle CSI/OSC continuations first, before checking for new ESC
        if in_csi {
            if c.is_alphabetic() || c == '~' {
                in_csi = false;
            }
            i += 1;
            continue;
        } else if in_osc {
            // OSC ends with BEL or ST (\x1b\\)
            if c == '\x07' {
                in_osc = false;
                i += 1;
                continue;
            } else if c == '\x1b' && i + 1 < chars.len() && chars[i + 1] == '\\' {
                in_osc = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        } else if c == '\x1b' {
            // Start of new escape sequence
            if i + 1 < chars.len() {
                let next = chars[i + 1];
                if next == '[' {
                    in_csi = true;
                    i += 2;
                    continue;
                } else if next == ']' {
                    in_osc = true;
                    i += 2;
                    continue;
                } else if next == '\\' {
                    // ST terminator (standalone)
                    i += 2;
                    continue;
                }
            }
            i += 1;
            continue;
        } else {
            width += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
            i += 1;
        }
    }
    width
}

/// How often the console repaints for text that arrives by itself: at most once in this
/// long ([`DrawPacer`]). A screen refresh; nothing on the wire waits for it.
pub(crate) const DRAW_PACE: std::time::Duration = std::time::Duration::from_millis(16);

/// Paces the console's draws that network and app events ask for.
///
/// A burst of MUD text is already one draw (the loops drain what is queued first), but
/// lines that trickle in one packet at a time each got a draw of their own: a whole
/// `terminal.draw` and a repaint of the output area, 4 KB and about 300 µs a packet in
/// the console and twice that in the remote console (measured 2026-11-23). Here such a
/// draw happens at once when the last one was at least [`DRAW_PACE`] ago, and otherwise
/// is *owed*: the loop arms a timer for [`DrawPacer::due`] and draws then, so the last
/// line of a stream is never left undrawn.
///
/// An **urgent** draw - a key, a paste, the mouse, a resize, a popup opening or closing,
/// a terminal clear, the text-reveal or any other timer - is never held back, and takes
/// an owed one with it. A draw for input alone doesn't count as a paced one, so the
/// first reply after a keystroke is drawn at once.
#[derive(Debug, Default)]
pub(crate) struct DrawPacer {
    /// A paced draw was held back and is still to be done.
    owed: bool,
    /// When paced changes were last drawn.
    last_paced: Option<std::time::Instant>,
}

impl DrawPacer {
    /// Should this turn of the loop draw? `paced`: something that may wait asked for a
    /// draw this turn; `urgent`: something that may not. Draws what is owed too.
    pub(crate) fn draw_now(&mut self, paced: bool, urgent: bool, now: std::time::Instant) -> bool {
        let waiting = paced || self.owed;
        if !urgent && !waiting {
            return false;
        }
        let in_time = self.last_paced.is_none_or(|at| now.saturating_duration_since(at) >= DRAW_PACE);
        if urgent || in_time {
            if waiting {
                self.last_paced = Some(now);
            }
            self.owed = false;
            true
        } else {
            self.owed = true;
            false
        }
    }

    /// When the owed draw is due, for the loop's timer; `None` when none is owed.
    pub(crate) fn due(&self) -> Option<std::time::Instant> {
        if !self.owed {
            return None;
        }
        Some(self.last_paced.map_or_else(std::time::Instant::now, |at| at + DRAW_PACE))
    }
}

/// Render output area using raw crossterm (bypasses ratatui's buggy rendering)
/// Returns early if a popup or the editor is visible (let ratatui handle those)
/// Paint the output area with raw crossterm, each pane on its own rows (`/split`); a pane
/// on its world's splash is ratatui's. Returns the delay until the text-reveal effect's next
/// frame (src/reveal.rs) when a line on screen is still being revealed, so the loop can
/// repaint then; `None` when nothing animates (the setting is off, every line has settled,
/// or the user scrolled the revealing lines away), and the loop's frame timer stays parked.
pub(crate) fn render_output_crossterm(app: &App) -> Option<std::time::Duration> {
    use std::io::Write;
    use crossterm::{style::Print, QueueableCommand};

    // When editor is visible, ratatui handles all rendering for the split-screen layout
    if app.editor.visible {
        return None;
    }

    // Skip if any overlay popup is visible - ratatui handles output rendering behind popups
    if app.has_new_popup() || app.confirm_dialog.visible {
        return None;
    }

    let panes = console_panes(app);
    // Every pane on its splash: ratatui drew the whole frame.
    if panes.iter().all(|p| app.worlds[p.world].showing_splash) {
        return None;
    }

    // The text-reveal effect: applied to the wrapped row strings only, inside
    // compose_pane, after the wrap and before anything counts or prints them. It never
    // changes a row's width or a line's row count, so paging is untouched.
    let reveal = match app.settings.console_text_reveal().chars_per_second() {
        cps if cps > 0.0 => Some(crate::reveal::Reveal::for_console(cps, app.settings.theme)),
        _ => None,
    };
    let mut next_frame: Option<std::time::Duration> = None;
    // Cache "now" for timestamp formatting - compute once per frame, not per line
    let cached_now = CachedNow::new();
    let mut composed: Vec<(ConsolePane, Vec<PaneRow>)> = Vec::new();
    for &pane in &panes {
        let world = &app.worlds[pane.world];
        if world.showing_splash || world.shell_screen.is_some() {
            continue;
        }
        let (rows, frame) = compose_pane(app, pane, reveal.as_ref(), &cached_now);
        if let Some(due) = frame {
            next_frame = Some(next_frame.map_or(due, |d| d.min(due)));
        }
        composed.push((pane, rows));
    }

    let mut stdout = std::io::stdout();
    // Undo any shell-world cursor shape (a prior frame on a shell world) unless a shell
    // pane has the focus, which sets its own below.
    let _ = stdout.queue(crossterm::cursor::SetCursorStyle::DefaultUserShape);
    let term_width = (app.output_width as usize).max(1);
    // Which style: the ▶ in front of a new row, or the glow behind its first cells.
    let new_prefix = app.settings.nli_prefix();
    let new_glow = app.settings.nli_glow_start().map(|start| (start, crate::newbg::console_target(app.settings.theme)));

    // A reveal frame rewrites every row a few times a second: ask a terminal that knows
    // synchronized output (DEC private mode 2026) to paint the frame in one go, so the
    // glitching cursor never tears. Any other terminal ignores the private mode.
    let synchronized = next_frame.is_some();
    if synchronized {
        let _ = stdout.queue(Print("\x1b[?2026h"));
    }

    for (pane, rows) in &composed {
        let pane = *pane;
        // Link mode's choice, drawn in the focused pane's own world.
        let selected = app.link_mode.as_ref().filter(|s| pane.focused && s.world == pane.world).map(|s| (s.seq, s.ord));
    for (row_idx, (wrapped, highlight_f8, hl_color, marked_new, from_archive)) in rows.iter().enumerate() {
        let row_y = pane.y + row_idx as u16;
        // The row as a terminal reads it: link marks out, links drawn (`render_row`).
        // Zero-width in, zero-width out, so every width below is the same as before.
        let rendered = render_row(wrapped, app.link_key, selected, None);
        let wrapped: &str = &rendered;

        let _ = stdout.queue(cursor::MoveTo(0, row_y));

        // New line indicator, the character style: green triangle prefix for unseen lines
        if new_prefix && *marked_new {
            let _ = stdout.queue(Print("\x1b[32m▶\x1b[0m "));
        }

        // Archive indicator: barrel emoji prefix for lines loaded from scrollback.db
        // Printed separately (not baked into `wrapped`) so that all width measurements
        // on `wrapped` remain accurate — `unicode_width` undercounts VS16 emoji width.
        if *from_archive {
            let _ = stdout.queue(Print("🛢️ "));
        }

        // Determine background color: /highlight color takes priority, then F8 highlight
        let bg_code = if let Some(color) = hl_color {
            Some(color_name_to_ansi_bg(color))
        } else if *highlight_f8 {
            // Dark yellow/brown background for F8 action-matched lines
            Some("\x1b[48;5;58m".to_string())
        } else {
            None
        };

        if let Some(ref bg) = bg_code {
            let _ = stdout.queue(Print(bg));
            // Replace \x1b[0m with \x1b[0m<bg_code> to preserve background
            let highlighted = wrapped.replace("\x1b[0m", &format!("\x1b[0m{}", bg));
            let _ = stdout.queue(Print(&highlighted));
            // Pad with spaces so the highlight background extends to end of line
            let line_visible_width = crossterm_visible_width(wrapped);
            if line_visible_width < term_width {
                let padding = " ".repeat(term_width - line_visible_width);
                let _ = stdout.queue(Print(padding));
            }
        } else if let Some((start, to)) = new_glow.filter(|_| *marked_new) {
            // New line indicator, the background style: the glow behind the row's first
            // cells (src/newbg.rs). A /highlight or F8 colour above takes the row instead.
            let _ = stdout.queue(Print(crate::newbg::glow_row(wrapped, start, to)));
        } else {
            let _ = stdout.queue(Print(wrapped));
        }

        // Reset colors and erase to end of line - more robust than space padding
        // for preventing background color bleed on macOS terminals
        let _ = stdout.queue(Print("\x1b[0m\x1b[K"));
    }

    for row_idx in rows.len()..pane.rows as usize {
        let row_y = pane.y + row_idx as u16;
        let _ = stdout.queue(cursor::MoveTo(0, row_y));
        let _ = stdout.queue(Print("\x1b[K"));
    }
    }
    // A shell world's pane: a live terminal, drawn row for row (src/shell).
    for pane in panes.iter().filter(|p| !app.worlds[p.world].showing_splash && app.worlds[p.world].shell_screen.is_some()) {
        render_shell_pane(app, *pane, &mut stdout);
    }

    // Status display line (mud-status-display.md Job 4, plan D3): repainted here,
    // unconditionally, rather than trusted to `render_stats_line`'s ratatui Paragraph
    // (drawn moments earlier in the same `terminal.draw()` call). The reason is the
    // exact hazard this row is uniquely exposed to: it can be a row that, until
    // `World::stats_line_shown` last flipped from false to true, WAS an ordinary
    // output row painted by this same bypass loop above. `render_output_area` used to
    // make ratatui BELIEVE every output-area cell was blank (a `Clear`) — this bypass
    // is what actually puts pixels there, entirely outside ratatui's own buffer
    // tracking — so on the very frame this row became the stats line, ratatui's diff
    // saw "new blank space == remembered blank" for every inter-field gap in the new
    // text and skipped writing them, leaving whatever MUD text was physically sitting
    // there a moment ago bleeding through the gaps — verified against the real binary
    // in a pty (see the plan's job-4 pty harness): "HEALTH963/1000" instead of
    // "HEALTH 963/1000" on the exact frame the line appeared. `mark_painted_by_crossterm`
    // now fixes that at the source (for the input area too); the repaint stays because
    // it keeps this row correct on every subsequent update (hp ticking every combat
    // round included) as long as something marks `needs_output_redraw` when stats
    // change — see `App::handle_gmcp_received`/`handle_msdp_received`.
    // The bottom pane's world's, under the whole output area (both panes while split).
    let bottom_idx = console_bottom_world(app);
    if app.status_line_rows(bottom_idx) > 0 {
        let bottom = &app.worlds[bottom_idx];
        let stats_row_y = app.output_area_rows;
        let entries = bottom.current_stat_entries();
        let text = build_stats_line_text(&entries, term_width).unwrap_or_default();
        let _ = stdout.queue(cursor::MoveTo(0, stats_row_y));
        let _ = stdout.queue(Print(text));
        let _ = stdout.queue(Print("\x1b[0m\x1b[K"));
    }

    // Link mode's box (src/linkmode.rs): which link is chosen and what it sends.
    if let Some(sel) = &app.link_mode {
        if let Some((pane, rows)) = composed.iter().find(|(p, _)| p.focused && p.world == sel.world) {
            let links = crate::linkmode::links_in_rows(app, *pane, rows);
            crate::linkmode::draw_box(&mut stdout, *pane, &links, sel, term_width);
        }
    }

    // The Find popup sits at the top of the focused pane.
    let focus_y = panes.iter().find(|p| p.focused).map_or(0, |p| p.y);
    // The Find popup (must be after output so it's on top)
    if app.find_visible() {
        let area = find_popup_area(app, term_width as u16);
        let rows = find_popup_rows(app, area.width.saturating_sub(2) as usize);
        let inner = area.width.saturating_sub(2) as usize;
        let dashes = inner.saturating_sub(FIND_TITLE.len());
        let _ = stdout.queue(cursor::MoveTo(area.x, focus_y));
        let _ = stdout.queue(Print(format!("\x1b[36m┌{}{}┐\x1b[0m", FIND_TITLE, "─".repeat(dashes))));
        for (i, (text, note)) in rows.iter().enumerate() {
            let pad = inner.saturating_sub(display_width(text) + display_width(note));
            let _ = stdout.queue(cursor::MoveTo(area.x, focus_y + 1 + i as u16));
            let _ = stdout.queue(Print(format!("\x1b[36m│\x1b[0m{}\x1b[2m{}\x1b[0m{}\x1b[36m│\x1b[0m", text, note, " ".repeat(pad))));
        }
        let _ = stdout.queue(cursor::MoveTo(area.x, focus_y + 1 + rows.len() as u16));
        let _ = stdout.queue(Print(format!("\x1b[36m└{}┘\x1b[0m", "─".repeat(inner))));
    }

    // The cursor: in the grid of a live shell world with the focus, else in the input.
    park_cursor(app, &mut stdout);

    if synchronized {
        let _ = stdout.queue(Print("\x1b[?2026l"));
    }
    let _ = stdout.flush();
    next_frame
}

/// One pane's rows, as drawn: the world's lines at its scroll position (the newest for a
/// `live_end` pane), wrapped, revealed and ▶-composed to fill `pane.rows`. Also the delay to
/// the text-reveal effect's next frame while a line on it is still revealing.
pub(crate) fn compose_pane(app: &App, pane: ConsolePane, reveal: Option<&crate::reveal::Reveal>, cached_now: &CachedNow) -> (Vec<PaneRow>, Option<std::time::Duration>) {
    let world = &app.worlds[pane.world];
    let visible_height = (pane.rows as usize).max(1);
    let term_width = (app.output_width as usize).max(1);
    let reveal_new_only = app.settings.console_text_reveal().new_only();
    let reveal_now = std::time::SystemTime::now();
    let mut frame: Option<std::time::Duration> = None;

    // Collect wrapped lines centered around scroll_offset to fill the screen
    // Each entry is (line_text, should_highlight_f8, highlight_color_from_action, marked_new, from_archive)
    let mut visual_lines: Vec<PaneRow> = Vec::new();
    let mut first_line_idx: usize = 0;

    let show_tags = app.show_tags;
    let highlight_actions = app.highlight_actions;
    let world_name = &world.name;
    // Pre-compile action patterns once (not per-line)
    let compiled_patterns = if highlight_actions {
        compile_action_patterns(world_name, &app.settings.actions)
    } else {
        Vec::new()
    };


    let new_line_indicator = app.settings.nli_drawn();
    // Minimum old (non-new) context rows to pin at the top when new text has arrived.
    // Zero while the user is scrolled back: there is no new text to give context to, and
    // composing would discard rows out of the middle of the screen (see visible_row_ranges).
    let min_old_context: usize = if new_line_indicator && (pane.live_end || world.is_at_bottom()) { 2 } else { 0 };
    let mut expand_and_wrap = |line: &OutputLine, term_width: usize, show_tags: bool, highlight_f8: bool, cached_now: &CachedNow| -> Vec<PaneRow> {
        // display_wrapped applies the same prefix-width reservations the draw loop below
        // relies on (▶ and 🛢️ are printed separately, not baked into the wrapped text).
        let mut rows = display_wrapped(line, term_width, show_tags, &app.settings, cached_now);
        if rows.len() == 1 && rows[0].is_empty() {
            // Blank line: one empty row, drawn without any prefix.
            return vec![(String::new(), false, None, false, false)];
        }
        if let Some(reveal) = reveal {
            // A line reveals from its arrival, the console's switch to this world or
            // more-mode's release of it, whichever came last (`World::console_reveal_anchor`;
            // in New Only, the switch only for a line the console hadn't shown).
            let anchor = world.console_reveal_anchor(line, reveal_new_only);
            if let Some(due) = reveal.apply(line.seq, anchor, reveal_now, &mut rows) {
                frame = Some(frame.map_or(due, |d| d.min(due)));
            }
        }
        // Each row told which of the line's links it holds (src/linkmark.rs), after the
        // wrap and the reveal: no width changes, and `render_row` reads it at the print.
        link_rows(&mut rows, app.link_key, line.seq);
        let hl_color = line.highlight_color.clone();
        let mn = line_is_new(line);
        let fa = line.shows_archive_prefix();
        rows.into_iter()
            .map(|s| (s, highlight_f8, hl_color.clone(), mn, fa))
            .collect()
    };

    // Helper to check if a line should be highlighted
    let should_highlight = |line: &OutputLine| -> bool {
        highlight_actions && line_matches_compiled_patterns(line.shown_text(show_tags), &compiled_patterns)
    };

    // Check if filter popup is active with a non-empty filter, OR (Job 15's /limit -a)
    // an attrs-only filter with no pattern at all - either way `filtered_indices` is
    // meaningful and must be used instead of falling through to normal rendering.
    // If filter is active but no matches, show nothing (don't fall through to normal rendering)
    // F4's filter is the focused pane's.
    if pane.focused && app.filter_popup.visible && (!app.filter_popup.filter_text.is_empty() || app.filter_popup.attrs_only) {
        // If no matches, visual_lines stays empty - that's correct behavior
        if !app.filter_popup.filtered_indices.is_empty() {
            // Use filtered indices
            let filtered = &app.filter_popup.filtered_indices;
            let end_pos = app.filter_popup.scroll_offset.min(filtered.len().saturating_sub(1));

            // Work backwards from scroll_offset to fill the screen
            // Collect in reverse, then reverse once (avoids O(n²) insert(0, ...))
            let mut rev_lines: Vec<PaneRow> = Vec::with_capacity(visible_height + 8);
            for pos in (0..=end_pos).rev() {
                let line_idx = filtered[pos];
                if line_idx < world.output_lines.len() {
                    let line = &world.output_lines[line_idx];
                    let highlight = should_highlight(line);
                    let wrapped = expand_and_wrap(line, term_width, show_tags, highlight, cached_now);

                    for w in wrapped.into_iter().rev() {
                        rev_lines.push(w);
                    }

                    if rev_lines.len() >= visible_height {
                        break;
                    }
                }
            }
            rev_lines.reverse();
            visual_lines = rev_lines;

            // If we still have room, show lines after scroll_offset
            if visual_lines.len() < visible_height {
                for &line_idx in filtered.iter().skip(end_pos + 1) {
                    if line_idx < world.output_lines.len() {
                        let line = &world.output_lines[line_idx];
                        let highlight = should_highlight(line);
                        let wrapped = expand_and_wrap(line, term_width, show_tags, highlight, cached_now);

                        for w in wrapped {
                            visual_lines.push(w);
                        }

                        if visual_lines.len() >= visible_height {
                            break;
                        }
                    }
                }
            }
        }
    } else if !world.output_lines.is_empty() {
        // Normal unfiltered rendering
        // The pane without the focus that shows the focused pane's world too follows its
        // newest lines, whatever the focused one has scrolled back to.
        let scroll_offset = if pane.live_end { world.output_lines.len().saturating_sub(1) } else { world.scroll_offset };
        let end_line = scroll_offset.min(world.output_lines.len().saturating_sub(1));
        // TF's %textdiv rows, as RowMetrics::for_console counts them.
        let divider = console_divider(world, &app.settings, show_tags, visible_height);

        // Collect lines in reverse order, then reverse once (avoids O(n²) insert(0, ...))
        let mut rev_lines: Vec<PaneRow> = Vec::with_capacity(visible_height + 8);
        first_line_idx = end_line;
        let mut old_visual_count: usize = 0;
        let mut applied_vlo = false;
        for line_idx in (0..=end_line).rev() {
            first_line_idx = line_idx;
            let line = &world.output_lines[line_idx];
            let highlight = should_highlight(line);
            let mut wrapped = expand_and_wrap(line, term_width, show_tags, highlight, cached_now);
            splice_divider(&mut wrapped, line, divider.as_ref(), &app.settings, term_width);

            // Partial line display: truncate the first visible line encountered from the end.
            // This may not be end_line itself if gagged lines were appended after the trigger.
            if !applied_vlo && world.visual_line_offset > 0
               && !wrapped.is_empty() && wrapped.len() > world.visual_line_offset {
                wrapped.truncate(world.visual_line_offset);
                applied_vlo = true;
            }

            let is_new = line_is_new(line);
            for w in wrapped.into_iter().rev() {
                rev_lines.push(w);
            }
            if !is_new {
                old_visual_count += 1;
            }

            // Collect enough to fill screen. When the old-context composition is live, keep
            // going past visible_height until we have min_old_context non-new lines, so the
            // display window can include them at the top. min_old_context is 0 during
            // scrollback, so that case stops at exactly one screenful.
            if rev_lines.len() >= visible_height && old_visual_count >= min_old_context {
                break;
            }
            // Safety limit: don't collect more than 2x screen height
            if rev_lines.len() >= visible_height * 2 {
                break;
            }
        }
        rev_lines.reverse();
        visual_lines = rev_lines;

        // Pad from below only when the buffer above genuinely ran out - never when the anchor
        // is deliberately hiding the rest of its line (see build_display_lines).
        if visual_lines.len() < visible_height && first_line_idx == 0 && !applied_vlo {
            for line_idx in (end_line + 1)..world.output_lines.len() {
                let line = &world.output_lines[line_idx];
                let highlight = should_highlight(line);
                let mut wrapped = expand_and_wrap(line, term_width, show_tags, highlight, cached_now);
                splice_divider(&mut wrapped, line, divider.as_ref(), &app.settings, term_width);

                for w in wrapped {
                    visual_lines.push(w);
                }

                if visual_lines.len() >= visible_height {
                    break;
                }
            }
        }
    }

    // Debug: verify output line sequence order (only check visible range, log mismatches)
    if is_debug_enabled() && !world.output_lines.is_empty() {
        let check_start = first_line_idx;
        let check_end = world.scroll_offset.min(world.output_lines.len().saturating_sub(1));
        let mut last_seq: Option<u64> = None;
        for idx in check_start..=check_end {
            let line = &world.output_lines[idx];
            if line.is_hidden(show_tags) {
                continue; // Skip lines not drawn
            }
            if let Some(prev_seq) = last_seq {
                if line.seq <= prev_seq {
                    if let Some(ref tx) = app.ws_client_tx {
                        // Remote console: report to master via WebSocket
                        let _ = tx.send(WsMessage::ReportSeqMismatch {
                            world_index: pane.world,
                            expected_seq_gt: prev_seq,
                            actual_seq: line.seq,
                            line_text: line.text.chars().take(80).collect::<String>(),
                            source: "console".to_string(),
                        });
                    } else {
                        // Local console: write to debug file
                        output_debug_log(&format!("SEQ MISMATCH in '{}': idx={}, expected seq>{}, got seq={}, text={:?}",
                            world.name, idx, prev_seq, line.seq,
                            line.text.chars().take(80).collect::<String>()));
                    }
                }
            }
            last_seq = Some(line.seq);
        }
    }

    // Build the final display slice. Normally a contiguous bottom anchor; the NLI
    // old-context composition (top context + newest tail, middle dropped) applies only
    // under the guards in visible_row_ranges. Collected as references so neither form
    // copies row data.
    let old_prefix = old_row_prefix(&visual_lines, |(_, _, _, mn, _)| *mn);
    let (head, tail) = visible_row_ranges(visual_lines.len(), visible_height, min_old_context, old_prefix);
    let mut lines_to_show: Vec<PaneRow> = visual_lines[head].to_vec();
    if let Some(tail) = tail {
        lines_to_show.extend_from_slice(&visual_lines[tail]);
    }
    (lines_to_show, frame)
}

/// Queue the real cursor's move to its spot in the input area, for the crossterm pass
/// (`render_output_crossterm`), which runs after ratatui's draw and must leave the cursor
/// where typing goes.
fn queue_input_cursor(app: &App, stdout: &mut std::io::Stdout) {
    use crossterm::QueueableCommand;
    let term_width = (app.output_width as usize).max(1);

    // Calculate and set cursor position in input area
    // This replicates the logic from render_input_area to avoid Save/Restore timing issues.
    // ECHO masking (plan Phase 3, step 3.4): this is the "second, crossterm-based replica"
    // of render_input_area's cursor-column arithmetic - both call input_cursor_char_width
    // so a masked world's cursor column agrees with what render_input actually draws
    // (one INPUT_MASK_CHAR glyph per character) instead of the real, possibly-wider,
    // character being typed.
    let prompt = &app.current_world().prompt;
    let prompt_len = strip_ansi_codes(prompt).chars().count();
    let cursor_line = app.input.cursor_line();
    let viewport_line = cursor_line.saturating_sub(app.input.viewport_start_line);

    // Input area starts after output + status line (0 or 1, plan Job 4/D3) + separator
    // bar (1 line). Reads the same World::stats_line_shown latch `ui()` used to size
    // the layout this frame - not a live current_stat_entries() check - so this stays
    // in agreement with the actual rendered layout even on the one frame where the
    // latch just flipped (ui() already updated app.output_height by the time this
    // crossterm pass runs after it).
    // The output area is both panes and the bar between them while split
    // (`output_area_rows`), and the status line is the bottom pane's world's.
    let stats_line_height: u16 = app.status_line_rows(console_bottom_world(app));
    let input_area_y = app.output_area_rows + stats_line_height + app.separator_rows();
    let input_area_width = term_width.max(1);
    let (sent_rows, live_height) = input_rows_split(app);

    if viewport_line < live_height {
        // Calculate cursor column accounting for newlines in the buffer
        let masked = app.current_world().protocol.echo_masked;
        let first_line_capacity = input_area_width.saturating_sub(prompt_len);
        let text_before_cursor = &app.input.buffer[..app.input.cursor_position];

        let mut col_width = 0usize;
        let mut is_first_line = true;

        for c in text_before_cursor.chars() {
            if c == '\n' {
                col_width = 0;
                is_first_line = false;
                continue;
            }
            let cw = input_cursor_char_width(c, masked);
            let capacity = if is_first_line { first_line_capacity } else { input_area_width };
            col_width += cw;
            if capacity > 0 && col_width >= capacity {
                if col_width == capacity {
                    col_width = 0;
                } else {
                    col_width = cw;
                }
                is_first_line = false;
            }
        }

        let cursor_col = if is_first_line && app.input.viewport_start_line == 0 {
            col_width + prompt_len
        } else {
            col_width
        };

        let cursor_x = cursor_col as u16;
        // Calculate visual line within viewport
        let cursor_y = input_area_y + (sent_rows + viewport_line) as u16;
        let max_y = input_area_y + app.input_height - 1;
        let _ = stdout.queue(cursor::MoveTo(cursor_x, cursor_y.min(max_y)));
    } else {
        // The cursor's line is outside the input's viewport (the next key scrolls to it):
        // still leave the cursor in the input area, never where the last print ended - a
        // screen reader reads from where the cursor is.
        let _ = stdout.queue(cursor::MoveTo(0, input_area_y + sent_rows as u16));
    }
}

/// Leave the real cursor where typing goes: in the grid of a live shell world in the
/// focused pane, with its shape (unless off-screen or hidden), else in the input area.
fn park_cursor(app: &App, stdout: &mut std::io::Stdout) {
    use crossterm::cursor::{MoveTo, SetCursorStyle, Show};
    use crossterm::QueueableCommand;
    if let Some(screen) = app.current_world().shell_screen.as_ref().filter(|_| app.shell_live(app.current_world_index)) {
        if let Some((col, row)) = shell_grid_cursor(app) {
            let c = &screen.cursor;
            let style = match (c.shape, c.blink) {
                (1, true) => SetCursorStyle::BlinkingUnderScore,
                (1, false) => SetCursorStyle::SteadyUnderScore,
                (2, true) => SetCursorStyle::BlinkingBar,
                (2, false) => SetCursorStyle::SteadyBar,
                (_, true) => SetCursorStyle::BlinkingBlock,
                (_, false) => SetCursorStyle::SteadyBlock,
            };
            let _ = stdout.queue(style);
            let _ = stdout.queue(MoveTo(col, row));
            let _ = stdout.queue(Show);
        }
        return;
    }
    // Not a live shell (or it exited): typing goes to the input area (to /connect), so the
    // cursor goes back there too, with its normal shape.
    let _ = stdout.queue(SetCursorStyle::DefaultUserShape);
    queue_input_cursor(app, stdout);
    let _ = stdout.queue(Show);
}

/// Draw a shell world's screen into its pane: each row as it stands (src/shell). The
/// separator bar and input area are still drawn by ratatui in the same frame; the cursor is
/// `park_cursor`'s.
fn render_shell_pane(app: &App, pane: ConsolePane, stdout: &mut std::io::Stdout) {
    use crossterm::cursor::{Hide, MoveTo};
    use crossterm::style::Print;
    use crossterm::QueueableCommand;

    let Some(screen) = app.worlds[pane.world].shell_screen.as_ref() else { return };
    // Hidden while the rows are written, so it doesn't sweep across them.
    let _ = stdout.queue(Hide);
    let first = screen.first_shown_row(pane.rows) as usize;
    for y in 0..pane.rows {
        let _ = stdout.queue(MoveTo(0, pane.y + y));
        if let Some(line) = screen.lines.get(first + y as usize) {
            // The row carries its own SGR; reset + clear to end so nothing bleeds.
            let _ = stdout.queue(Print("\x1b[0m"));
            let _ = stdout.queue(Print(line));
        }
        let _ = stdout.queue(Print("\x1b[0m\x1b[K"));
    }
}

/// Where the cursor of the shell world in the focused pane sits, while that shell is live:
/// the terminal's own cursor cell, on the screen (the pane's rows offset), or `None` when
/// the program has hidden it (or it is below the pane). The ratatui frame and the crossterm
/// pass both place the cursor from this, so a draw that doesn't repaint the grid can't move
/// it anywhere else.
fn shell_grid_cursor(app: &App) -> Option<(u16, u16)> {
    if !app.shell_live(app.current_world_index) {
        return None;
    }
    let pane = console_panes(app).into_iter().find(|p| p.focused)?;
    let c = &app.current_world().shell_screen.as_ref()?.cursor;
    (c.visible && c.row < pane.rows.max(1)).then_some((c.col, pane.y + c.row))
}

/// Write an ANSI-colored string directly to a ratatui buffer at (x, y).
/// Parses ANSI SGR escape sequences and sets cell styles accordingly.
/// This bypasses ansi_to_tui and Paragraph for reliable color reproduction.
pub(crate) fn ansi_string_to_buffer(buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, s: &str, max_width: u16) {
    use ratatui::style::Color;

    let mut col = 0u16;
    let mut style = Style::default();
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if col >= max_width {
            break;
        }

        if c == '\x1b' {
            // Parse escape sequence
            if chars.peek() == Some(&'[') {
                chars.next(); // consume '['
                let mut params = String::new();
                // Collect parameter bytes
                while let Some(&pc) = chars.peek() {
                    if pc.is_ascii_digit() || pc == ';' {
                        params.push(pc);
                        chars.next();
                    } else {
                        break;
                    }
                }
                // Get the final byte
                if let Some(final_byte) = chars.next() {
                    if final_byte == 'm' {
                        // SGR sequence - parse parameters
                        let nums: Vec<u32> = params.split(';')
                            .filter(|s| !s.is_empty())
                            .filter_map(|s| s.parse().ok())
                            .collect();
                        if nums.is_empty() {
                            // \x1b[m = reset
                            style = Style::default();
                        } else {
                            let mut i = 0;
                            while i < nums.len() {
                                match nums[i] {
                                    0 => style = Style::default(),
                                    1 => style = style.add_modifier(Modifier::BOLD),
                                    2 => style = style.add_modifier(Modifier::DIM),
                                    3 => style = style.add_modifier(Modifier::ITALIC),
                                    4 => style = style.add_modifier(Modifier::UNDERLINED),
                                    5 | 6 => style = style.add_modifier(Modifier::SLOW_BLINK),
                                    7 => style = style.add_modifier(Modifier::REVERSED),
                                    8 => style = style.add_modifier(Modifier::HIDDEN),
                                    9 => style = style.add_modifier(Modifier::CROSSED_OUT),
                                    22 => style = style.remove_modifier(Modifier::BOLD | Modifier::DIM),
                                    23 => style = style.remove_modifier(Modifier::ITALIC),
                                    24 => style = style.remove_modifier(Modifier::UNDERLINED),
                                    25 => style = style.remove_modifier(Modifier::SLOW_BLINK),
                                    27 => style = style.remove_modifier(Modifier::REVERSED),
                                    28 => style = style.remove_modifier(Modifier::HIDDEN),
                                    29 => style = style.remove_modifier(Modifier::CROSSED_OUT),
                                    // Use Indexed colors to exactly match SGR codes.
                                    // ratatui's named Color variants (Red, White, etc.) map
                                    // through crossterm to different palette indices than
                                    // the raw SGR codes, causing bright/dark mismatches.
                                    30..=37 => style = style.fg(Color::Indexed((nums[i] - 30) as u8)),
                                    38 => {
                                        // Extended foreground color
                                        if i + 1 < nums.len() && nums[i + 1] == 5 && i + 2 < nums.len() {
                                            style = style.fg(Color::Indexed(nums[i + 2] as u8));
                                            i += 2;
                                        } else if i + 1 < nums.len() && nums[i + 1] == 2 && i + 4 < nums.len() {
                                            style = style.fg(Color::Rgb(
                                                nums[i + 2] as u8,
                                                nums[i + 3] as u8,
                                                nums[i + 4] as u8,
                                            ));
                                            i += 4;
                                        }
                                    }
                                    39 => style = style.fg(Color::Reset),
                                    40..=47 => style = style.bg(Color::Indexed((nums[i] - 40) as u8)),
                                    48 => {
                                        // Extended background color
                                        if i + 1 < nums.len() && nums[i + 1] == 5 && i + 2 < nums.len() {
                                            style = style.bg(Color::Indexed(nums[i + 2] as u8));
                                            i += 2;
                                        } else if i + 1 < nums.len() && nums[i + 1] == 2 && i + 4 < nums.len() {
                                            style = style.bg(Color::Rgb(
                                                nums[i + 2] as u8,
                                                nums[i + 3] as u8,
                                                nums[i + 4] as u8,
                                            ));
                                            i += 4;
                                        }
                                    }
                                    49 => style = style.bg(Color::Reset),
                                    90..=97 => style = style.fg(Color::Indexed((nums[i] - 90 + 8) as u8)),
                                    100..=107 => style = style.bg(Color::Indexed((nums[i] - 100 + 8) as u8)),
                                    _ => {}
                                }
                                i += 1;
                            }
                        }
                    }
                    // Non-SGR CSI sequences (e.g., cursor movement) are ignored
                }
            } else if chars.peek() == Some(&']') {
                // OSC sequence - skip until BEL or ST
                chars.next(); // consume ']'
                while let Some(oc) = chars.next() {
                    if oc == '\x07' {
                        break;
                    }
                    if oc == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Other escape sequences are ignored
            continue;
        }

        // Regular character - write to buffer
        let char_width = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if char_width == 0 && c != ' ' {
            // Zero-width character (ZWJ, combining marks, etc.) - skip
            continue;
        }

        let cell_x = x + col;
        if cell_x < x + max_width {
            let cell = &mut buf[(cell_x, y)];
            cell.set_char(c);
            cell.set_style(style);
            col += char_width as u16;
            // For wide characters, mark the next cell as continuation
            if char_width == 2 && col <= max_width {
                let next_cell = &mut buf[(x + col - 1, y)];
                next_cell.set_char(' ');
                next_cell.set_style(style);
            }
        } else {
            break;
        }
    }
}

/// The output area as ratatui's buffer holds it while `render_output_crossterm` paints it:
/// cells ratatui never writes (`skip`) and doesn't know (`UNKNOWN_CELL`). It used to hold
/// blanks (`Clear`), which was a lie whenever crossterm had put text there - so when a row
/// stopped being output (the input area grew, a world went back to its splash), ratatui
/// took the new blanks there for what the screen already showed and skipped them, and the
/// old output stayed in the input area or around the splash. Whatever ratatui draws over
/// an unknown cell is always written.
fn mark_painted_by_crossterm(f: &mut Frame, area: Rect) {
    let buf = f.buffer_mut();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buf[(x, y)].set_symbol(popup::console_renderer::UNKNOWN_CELL).set_diff_option(ratatui::buffer::CellDiffOption::Skip);
        }
    }
}

/// One pane's output area, `world` in `area` (the whole output area while not split).
/// `live_end`: the pane without the focus showing the focused pane's world too, which
/// crossterm draws at its newest lines; behind a popup it is drawn as the focused one is.
pub(crate) fn render_output_area(f: &mut Frame, app: &App, area: Rect, world: usize, live_end: bool) {
    let _ = live_end;
    let world = &app.worlds[world];
    let visible_height = area.height as usize;
    let area_width = area.width as usize;

    // Check if showing splash screen - ratatui handles splash rendering
    if world.showing_splash {
        f.render_widget(ratatui::widgets::Clear, area);
        let output_text = render_splash_centered(world, visible_height, area_width);
        let output_paragraph = Paragraph::new(output_text);
        f.render_widget(output_paragraph, area);
        return;
    }

    // A shell world's screen, behind a popup (crossterm is skipped while a popup is up, so
    // draw the rows into the ratatui buffer here). Without a popup the crossterm path owns
    // it, same as ordinary output below.
    if world.shell_screen.is_some() && (app.confirm_dialog.visible || app.has_new_popup()) {
        f.render_widget(ratatui::widgets::Clear, area);
        if let Some(screen) = world.shell_screen.as_ref() {
            let first = screen.first_shown_row(visible_height as u16) as usize;
            for (y, line) in screen.lines.iter().skip(first).enumerate().take(visible_height) {
                ansi_string_to_buffer(f.buffer_mut(), area.x, area.y + y as u16, line, area.width);
            }
        }
        return;
    }

    // Check if any overlay popup is visible (setup, help, world selector, etc.)
    let has_overlay_popup = app.confirm_dialog.visible || app.has_new_popup();

    // If no overlay popup and no editor, raw crossterm will handle output rendering
    // (it provides better ANSI color handling than ratatui's ansi_to_tui conversion)
    if !has_overlay_popup && !app.editor.visible {
        mark_painted_by_crossterm(f, area);
        return;
    }

    // Overlay popup or editor is visible - render output with ratatui
    // (crossterm is skipped when popups are shown to avoid bleed-through)
    // Write directly to the ratatui buffer, bypassing Paragraph widget,
    // with manual ANSI parsing for proper color reproduction.

    // Fill the entire output area with background first
    f.render_widget(ratatui::widgets::Clear, area);

    // Share the same viewport core as the crossterm renderer rather than keeping a third
    // hand-rolled copy of the collect-backwards-and-wrap loop. The copy this replaces
    // ignored visual_line_offset entirely and reserved prefix widths on its own, so the
    // screen could shift the moment a popup or the split editor opened.
    //
    // Note `area.width`, not `app.output_width`: the split editor halves this area, and the
    // wrap must follow the area actually being drawn into.
    //
    // Still crossterm-only, deliberately unchanged here: F8 highlight-action matching and
    // /highlight background painting, which this path has never drawn.
    let new_prefix = app.settings.nli_prefix();
    let new_glow = app.settings.nli_glow_start().map(|start| (start, crate::newbg::console_target(app.settings.theme)));
    let display = build_display_lines(world, &app.settings, visible_height, area_width, app.show_tags);
    let wrapped_lines: Vec<String> = display
        .into_iter()
        .map(|d| {
            // The ▶ and 🛢️ prefixes are added here, matching the width reserved for them by
            // display_wrap_width. ARCHIVE_PREFIX_WIDTH is hardcoded rather than measured
            // because the VS16 emoji "🛢️" reports 1 col but renders as 2 cells. The glow
            // (New Background) goes behind the row's first cells instead (src/newbg.rs).
            let text = match new_glow.filter(|_| d.marked_new) {
                Some((start, to)) => crate::newbg::glow_row(&d.text, start, to),
                None => d.text,
            };
            match (new_prefix && d.marked_new, d.from_archive) {
                (true, true) => format!("\x1b[32m▶\x1b[0m 🛢️ {}", text),
                (true, false) => format!("\x1b[32m▶\x1b[0m {}", text),
                (false, true) => format!("🛢️ {}", text),
                (false, false) => text,
            }
        })
        .collect();

    // Write each line directly to the ratatui buffer with ANSI-parsed styles
    let buf = f.buffer_mut();
    for (row_idx, line) in wrapped_lines.iter().enumerate() {
        if row_idx >= visible_height {
            break;
        }
        let y = area.y + row_idx as u16;
        ansi_string_to_buffer(buf, area.x, y, line, area.width);
    }
}

/// Render the split-screen editor panel
pub(crate) fn render_editor_panel(f: &mut Frame, app: &App, area: Rect) {
    let theme = app.settings.theme;

    // Get editor title with world name if editing notes
    let world_name = app.editor.world_index.and_then(|idx| app.worlds.get(idx)).map(|w| w.name.as_str());
    let title = app.editor.title(world_name);

    // Add focus indicator to title
    let title_with_focus = if app.editor.focus == EditorFocus::Editor {
        format!("[Ctrl+Space] {}", title)
    } else {
        format!(" {} ", title)
    };

    // Create bordered block - highlight border when focused
    let border_style = if app.editor.focus == EditorFocus::Editor {
        Style::default().fg(theme.fg_highlight())
    } else {
        Style::default().fg(theme.fg_dim())
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(title_with_focus)
        .style(Style::default().bg(theme.bg()));

    // Calculate inner area (accounting for border and button row)
    let inner = block.inner(area);
    let button_height = 1;
    let content_height = inner.height.saturating_sub(button_height);
    let content_width = inner.width as usize;

    // Split inner area into content and button row
    let content_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: content_height,
    };
    let button_area = Rect {
        x: inner.x,
        y: inner.y + content_height,
        width: inner.width,
        height: button_height,
    };

    // Clear the entire area first to prevent any bleed-through
    f.render_widget(ratatui::widgets::Clear, area);

    // Fill the entire area with background color
    let background = Block::default().style(Style::default().bg(theme.bg()));
    f.render_widget(background, area);

    // Render the border on top
    f.render_widget(block, area);

    // Get logical lines from buffer
    let logical_lines: Vec<&str> = app.editor.lines();
    let visible_lines = content_height as usize;
    let scroll_offset = app.editor.scroll_offset;

    // Wrap lines by character (letter wrapping) and track cursor position
    // Each visual line is (text, Option<cursor_col>) where cursor_col is Some if cursor is on this visual line
    let mut visual_lines: Vec<(String, Option<usize>)> = Vec::new();

    let cursor_line = app.editor.cursor_line;
    let cursor_col = app.editor.cursor_col;
    let show_cursor = app.editor.focus == EditorFocus::Editor;

    for (line_idx, line) in logical_lines.iter().enumerate() {
        let is_cursor_line = line_idx == cursor_line;
        let chars: Vec<char> = line.chars().collect();

        if chars.is_empty() {
            // Empty line - just add it, with cursor if applicable
            if is_cursor_line && show_cursor {
                visual_lines.push((String::new(), Some(0)));
            } else {
                visual_lines.push((String::new(), None));
            }
        } else if content_width == 0 {
            // Edge case: no width
            visual_lines.push((String::new(), None));
        } else {
            // Wrap the line by characters
            let mut pos = 0;
            while pos < chars.len() {
                let end = (pos + content_width).min(chars.len());
                let segment: String = chars[pos..end].iter().collect();

                // Check if cursor is in this segment
                let cursor_in_segment = if is_cursor_line && show_cursor {
                    if cursor_col >= pos && cursor_col <= end {
                        Some(cursor_col - pos)
                    } else {
                        None
                    }
                } else {
                    None
                };

                visual_lines.push((segment, cursor_in_segment));
                pos = end;
            }

            // If cursor is at end of line and line length is exact multiple of width,
            // we need an extra visual line for the cursor
            if is_cursor_line && show_cursor && cursor_col == chars.len() && chars.len().is_multiple_of(content_width) && !chars.is_empty() {
                visual_lines.push((String::new(), Some(0)));
            }
        }
    }

    // Build display lines from scroll_offset
    let mut display_lines: Vec<Line<'_>> = Vec::with_capacity(visible_lines);

    for (text, cursor_pos) in visual_lines.iter().skip(scroll_offset).take(visible_lines) {
        if let Some(col) = cursor_pos {
            // This visual line has the cursor
            let chars: Vec<char> = text.chars().collect();
            let col = (*col).min(chars.len());
            let before: String = chars[..col].iter().collect();
            let after: String = chars[col..].iter().collect();

            let spans = vec![
                Span::raw(before),
                Span::styled("│", Style::default().fg(theme.fg_highlight())),
                Span::raw(after),
            ];
            display_lines.push(Line::from(spans));
        } else {
            display_lines.push(Line::raw(text.clone()));
        }
    }

    // Fill remaining lines if content is shorter than visible area
    while display_lines.len() < visible_lines {
        display_lines.push(Line::raw("~"));
    }

    let content = Text::from(display_lines);
    let content_paragraph = Paragraph::new(content)
        .style(Style::default().bg(theme.bg()).fg(theme.fg()));
    f.render_widget(content_paragraph, content_area);

    // Render button row with proper background
    let save_style = Style::default().fg(theme.fg_success());
    let cancel_style = Style::default().fg(theme.fg_error());
    let button_text = Line::from(vec![
        Span::raw(" "),
        Span::styled("[S]", save_style),
        Span::raw("ave "),
        Span::styled("[Esc]", cancel_style),
        Span::raw(" Cancel"),
    ]);
    let button_paragraph = Paragraph::new(button_text)
        .style(Style::default().bg(theme.bg()).fg(theme.fg()));
    f.render_widget(button_paragraph, button_area);
}

pub(crate) fn render_splash_centered<'a>(world: &World, visible_height: usize, area_width: usize) -> Text<'a> {
    let mut lines: Vec<Line<'static>> = Vec::new();

    // Calculate visible width of a string (excluding ANSI escape sequences)
    fn visible_width(s: &str) -> usize {
        let mut width = 0;
        let mut in_escape = false;
        for c in s.chars() {
            if c == '\x1b' {
                in_escape = true;
            } else if in_escape {
                if c == 'm' {
                    in_escape = false;
                }
            } else {
                width += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
            }
        }
        width
    }

    // Calculate vertical centering - how many blank lines to add at top
    let content_height = world.output_lines.len();
    let vertical_padding = if visible_height > content_height {
        (visible_height - content_height) / 2
    } else {
        0
    };

    // Add vertical padding
    for _ in 0..vertical_padding {
        lines.push(Line::from(""));
    }

    // Center all lines while splash is showing
    for line in &world.output_lines {
        let line_width = visible_width(&line.text);
        let padding = if area_width > line_width {
            (area_width - line_width) / 2
        } else {
            0
        };

        // Create padded line
        let padded = if padding > 0 {
            format!("{:width$}{}", "", line.text, width = padding)
        } else {
            line.text.clone()
        };

        // Its ANSI colours as spans (a reset goes back to the paragraph's own style).
        for part in padded.split('\n') {
            lines.push(ansi_line(part, Style::default()));
        }
    }

    Text::from(lines)
}

/// Number to show in the More indicator, or None to hide it.
/// Counts pending lines (local, or daemon-mirrored pending_count in remote
/// console mode) plus visual rows hidden by visual_line_offset truncation,
/// so truncated output is never silently invisible.
pub(crate) fn more_indicator_count(
    world: &World,
    metrics: &RowMetrics,
) -> Option<usize> {
    let pending = if !world.pending_lines.is_empty() {
        world.pending_lines.len()
    } else {
        world.pending_count
    };
    let hidden = world.hidden_visual_rows(metrics);
    let total = if world.paused { pending + hidden } else { hidden };
    if total > 0 { Some(total) } else { None }
}

pub(crate) fn format_more_count(count: usize) -> String {
    // Returns exactly 4 characters to make "More XXXX" or "Hist XXXX" = 9 chars total (right-justified)
    if count <= 9999 {
        format!("{:>4}", count)
    } else if count < 1_000_000 {
        // 10K, 99K, 100K, 999K etc.
        format!("{:>3}K", (count / 1000).min(999))
    } else {
        "Alot".to_string()
    }
}

/// Per-entry display budget on the console status line (plan Job 4 security
/// requirement): caps any single MUD-supplied key or value so one huge value cannot
/// crowd out every other entry on this one shared row. Deliberately much tighter than
/// `stats::MAX_STAT_FIELD_WIDTH` (used by the full `/stats` listing, which has a whole
/// line per entry to spend) — this line has to fit several entries across one row.
const STATS_LINE_FIELD_WIDTH: usize = 24;

/// Separator placed between adjacent entries on the status line.
const STATS_LINE_SEP: &str = "  ";

/// A stat's value as the console writes it: `80/100`, or the value alone.
fn stat_value_text(value: &crate::stats::StatValue) -> String {
    match value {
        crate::stats::StatValue::Gauge { current, maximum } => format!(
            "{}/{}",
            crate::stats::sanitize_and_cap(current, STATS_LINE_FIELD_WIDTH),
            crate::stats::sanitize_and_cap(maximum, STATS_LINE_FIELD_WIDTH),
        ),
        crate::stats::StatValue::Plain(v) => crate::stats::sanitize_and_cap(v, STATS_LINE_FIELD_WIDTH),
    }
}

/// Builds the console status line's plain text (plan Job 4, D3) for a row `max_width`
/// columns wide, from `World::current_stat_entries()` in the exact order that method
/// returns (vitals first, per D2 point 5 — never re-sorted here). `None` when there is
/// nothing to show. The single source of truth for both places this row is ever
/// painted — see `render_stats_line` (ratatui, used only while a popup/editor/splash
/// covers the whole screen) and `render_output_crossterm`'s own repaint of this row
/// (the one that's actually visible during ordinary MUD interaction) — so the two can
/// never drift apart on what "the status line" contains.
///
/// Security (plan Job 4): every key and value here is MUD-supplied text (`Char.*`
/// GMCP or an MSDP variable), so each one is run through `stats::sanitize_and_cap`
/// before it is ever placed in the returned string - stripping C0 (incl. ESC/newline/
/// CR/tab), C1 (the terminal-corrupting APC hazard CLAUDE.md documents), and DEL, then
/// capping the rendered width so a single oversized value can't push every other entry
/// off the row. This is the one thing that must never regress here: a raw MUD string
/// reaching the terminal unsanitized.
pub(crate) fn build_stats_line_text(entries: &[crate::stats::StatEntry], max_width: usize) -> Option<String> {
    if entries.is_empty() {
        return None;
    }

    let mut text = String::new();
    let mut used_width: usize = 0;
    let mut shown = 0usize;

    for entry in entries {
        let key = crate::stats::sanitize_and_cap(&entry.key, STATS_LINE_FIELD_WIDTH);
        let value_text = stat_value_text(&entry.value);
        let key_width = display_width(&key);
        let value_width = display_width(&value_text);
        let sep_width = if text.is_empty() { 0 } else { display_width(STATS_LINE_SEP) };
        // +1 for the single space between key and value.
        let entry_width = key_width + 1 + value_width;
        if used_width + sep_width + entry_width > max_width {
            break;
        }
        if !text.is_empty() {
            text.push_str(STATS_LINE_SEP);
        }
        text.push_str(&key);
        text.push(' ');
        text.push_str(&value_text);
        used_width += sep_width + entry_width;
        shown += 1;
    }

    let remaining = entries.len() - shown;
    if remaining > 0 {
        let marker = format!(" +{remaining} more");
        // Only append the marker if it fits - otherwise the line is still correct,
        // just without it, rather than overrunning max_width.
        if used_width + display_width(&marker) <= max_width {
            text.push_str(&marker);
        }
    }

    Some(text)
}

/// Renders the fixed-height MUD status line (plan Job 4, D3) via ratatui. This path is
/// only ever the one actually visible on screen while a popup, the split editor, or
/// the splash screen covers the whole display — in every other state
/// `render_output_crossterm`'s own repaint of this same row wins (it runs
/// unconditionally, right after this ratatui pass, whenever it isn't itself skipped
/// for exactly those same three reasons — see its doc comment for why it must
/// independently repaint here rather than trust this ratatui draw).
///
/// A no-op when `area.height` is 0 (this world's `stats_line_shown` latch hasn't fired
/// yet) or entries are empty (the world just disconnected and the latch hasn't caught
/// up to that on this exact frame — better to render a blank reserved row for one
/// frame than stale text).
/// Clear the screen and make ratatui draw every cell again. Never `Terminal::clear`: since
/// ratatui 0.30 it first asks the terminal where the cursor is, and while the main loop's
/// `EventStream` thread is reading the keyboard that answer never comes, so 2 s later it
/// failed and the console exited - at every clear no key had caused, a world connecting
/// among them (v1.8.22 and v1.8.23). A resize to the same size clears just the same.
pub(crate) fn clear_terminal<B: ratatui::backend::Backend>(terminal: &mut ratatui::Terminal<B>) -> Result<(), B::Error> {
    let size = terminal.size()?;
    terminal.resize(Rect::new(0, 0, size.width, size.height))
}

/// ANSI text as ratatui spans, one per style run, starting from `base`: what a reset,
/// `39` and `49` go back to - the row's own colours, never the terminal's defaults. Only a
/// CSI `...m` changes the style; every other escape sequence is dropped.
///
/// Clay's own, because ansi-to-tui 4 dropped every SGR sequence with two or more
/// parameters whole (`ESC[96;44m` applied nothing while `ESC[44m` alone worked, so TF's
/// `status_attr=Cbrightcyan,Cbgblue` showed no colour - user report 2026-10-28; a MUD's
/// `ESC[1;31m` lost both behind a popup) and turned a reset into `Color::Reset`, which
/// overrode the Paragraph's base and lost the Web look's bar colour after a field with
/// its own attributes.
pub(crate) fn ansi_line(text: &str, base: Style) -> Line<'static> {
    use crate::tf::attrs::Piece;
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut style = base;
    let mut run = String::new();
    for piece in crate::tf::attrs::pieces(text) {
        match piece {
            Piece::Char(c) => run.push(c),
            Piece::Escape(seq) => {
                let Some(params) = seq.strip_prefix("\x1b[").and_then(|s| s.strip_suffix('m')) else { continue };
                let next = apply_sgr(style, base, params);
                if next != style {
                    if !run.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut run), style));
                    }
                    style = next;
                }
            }
        }
    }
    if !run.is_empty() || spans.is_empty() {
        spans.push(Span::styled(run, style));
    }
    Line::from(spans)
}

/// `style` after the SGR parameters `params` ("1;44", "38;5;208", "" = reset), read as
/// a terminal reads them.
fn apply_sgr(mut style: Style, base: Style, params: &str) -> Style {
    use ratatui::style::Color;
    let nums: Vec<Option<u16>> =
        if params.is_empty() { vec![Some(0)] } else { params.split(';').map(|p| p.parse::<u16>().ok()).collect() };
    let mut k = 0;
    while k < nums.len() {
        match nums[k] {
            Some(0) => style = base,
            Some(1) => style = style.add_modifier(Modifier::BOLD),
            Some(2) => style = style.add_modifier(Modifier::DIM),
            Some(3) => style = style.add_modifier(Modifier::ITALIC),
            Some(4) => style = style.add_modifier(Modifier::UNDERLINED),
            Some(5) | Some(6) => style = style.add_modifier(Modifier::SLOW_BLINK),
            Some(7) => style = style.add_modifier(Modifier::REVERSED),
            Some(8) => style = style.add_modifier(Modifier::HIDDEN),
            Some(9) => style = style.add_modifier(Modifier::CROSSED_OUT),
            Some(22) => style = style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            Some(23) => style = style.remove_modifier(Modifier::ITALIC),
            Some(24) => style = style.remove_modifier(Modifier::UNDERLINED),
            Some(25) => style = style.remove_modifier(Modifier::SLOW_BLINK | Modifier::RAPID_BLINK),
            Some(27) => style = style.remove_modifier(Modifier::REVERSED),
            Some(28) => style = style.remove_modifier(Modifier::HIDDEN),
            Some(29) => style = style.remove_modifier(Modifier::CROSSED_OUT),
            Some(c @ 30..=37) => style.fg = Some(Color::Indexed((c - 30) as u8)),
            Some(c @ 90..=97) => style.fg = Some(Color::Indexed((c - 90 + 8) as u8)),
            Some(c @ 40..=47) => style.bg = Some(Color::Indexed((c - 40) as u8)),
            Some(c @ 100..=107) => style.bg = Some(Color::Indexed((c - 100 + 8) as u8)),
            Some(39) => style.fg = base.fg,
            Some(49) => style.bg = base.bg,
            Some(c @ (38 | 48)) => {
                let (color, used) = extended_color(&nums[k + 1..]);
                if let Some(color) = color {
                    if c == 38 {
                        style.fg = Some(color);
                    } else {
                        style.bg = Some(color);
                    }
                }
                k += used;
            }
            _ => {}
        }
        k += 1;
    }
    style
}

/// The colour after a `38`/`48` (`5;n` or `2;r;g;b`) and how many parameters it took.
fn extended_color(rest: &[Option<u16>]) -> (Option<ratatui::style::Color>, usize) {
    use ratatui::style::Color;
    let at = |i: usize| rest.get(i).copied().flatten().filter(|v| *v < 256).map(|v| v as u8);
    match rest.first().copied().flatten() {
        Some(5) => (at(1).map(Color::Indexed), 2),
        Some(2) => match (at(1), at(2), at(3)) {
            (Some(r), Some(g), Some(b)) => (Some(Color::Rgb(r, g, b)), 4),
            _ => (None, 4),
        },
        _ => (None, 0),
    }
}

/// TF's status area (`tf::status`) in place of the separator bar: each row laid out to
/// the screen's width as TF draws it, in the Separator Style's look (user ruling
/// 2026-10-28) - Web on the theme's status-bar colour with spaces between the fields,
/// TinyFugue on the terminal background with `_`; a %status_pad the script set is used in
/// either, and %status_attr comes through the row's SGR.
fn render_tf_status(f: &mut Frame, app: &App, view: &crate::tf::status::StatusView, area: Rect) {
    let theme = app.settings.theme;
    let look = app.settings.separator_style;
    let bg = match look {
        crate::SeparatorStyle::TinyFugue => theme.bg(),
        crate::SeparatorStyle::Web => app.theme_colors().status_bar_bg.to_ratatui(),
    };
    let base = Style::default().bg(bg).fg(theme.fg());
    let pad = crate::tf::status::pad_for(&view.pad, look.fill_char());
    for (i, cells) in view.rows.iter().enumerate().take(area.height as usize) {
        let row_area = Rect { x: area.x, y: area.y + i as u16, width: area.width, height: 1 };
        let line = crate::tf::status::layout_row(cells, area.width as usize, &pad, &view.attr);
        f.render_widget(Paragraph::new(ansi_line(&line, base)).style(base), row_area);
    }
}

pub(crate) fn render_stats_line(f: &mut Frame, app: &App, area: Rect) {
    if area.height == 0 {
        return;
    }
    let entries = app.current_world().current_stat_entries();
    let Some(text) = build_stats_line_text(&entries, area.width as usize) else {
        return;
    };

    let theme = app.settings.theme;
    let paragraph = Paragraph::new(Line::from(Span::raw(text)))
        .style(Style::default().bg(theme.bg()).fg(theme.fg()));
    f.render_widget(paragraph, area);
}

/// A separator bar's background: TinyFugue style's is the terminal's own, Web style's the
/// console theme's status_bar.bg - turned to a grey of the same lightness on the bar of a
/// split's pane without the focus (`/split`).
fn bar_background(app: &App, focused: bool) -> ratatui::style::Color {
    match app.settings.separator_style {
        crate::SeparatorStyle::TinyFugue => app.settings.theme.bg(),
        crate::SeparatorStyle::Web => {
            let bg = app.theme_colors().status_bar_bg;
            if focused { bg.to_ratatui() } else { bg.grey_of_same_lightness().to_ratatui() }
        }
    }
}

/// A bar of a split's pane without the focus in TinyFugue style, which has no colour of its
/// own to turn grey: its text goes grey instead, the status ball excepted.
fn grey_bar_text<'a>(spans: Vec<Span<'a>>, app: &App) -> Vec<Span<'a>> {
    let dim = app.settings.theme.fg_dim();
    spans.into_iter()
        .map(|s| if s.content == "● " { s } else { s.patch_style(Style::default().fg(dim)) })
        .collect()
}

/// The ball showing a world's connection: green when connected, amber while auto-reconnect
/// is actively retrying (`World::is_reconnecting` - distinct from a plain disconnect so
/// "still trying" reads differently from "gave up"), red when disconnected outright.
fn connection_ball(world: &World, theme: crate::Theme) -> Span<'static> {
    // The Activity world has no connection; it is live whenever it is shown.
    let dot_color = if world.connected || world.is_activity {
        theme.fg_success()
    } else if world.is_reconnecting() {
        theme.fg_highlight()
    } else {
        theme.fg_error()
    };
    Span::styled("● ", Style::default().fg(dot_color))
}

/// The bar between a split's two panes (`/split`): the top pane's world - its connection
/// ball and its name, nothing else (user request 2026-10-30) - lined up with the full bar
/// below, in the current Separator Style, grey when the top pane hasn't the focus.
/// Width of a bar's More/Hist indicator: "More XXXX" / "Hist XXXX".
const STATUS_INDICATOR_LEN: usize = 9;

/// A bar's More/Hist indicator for one world, as the bar shows it: `Hist N` while the
/// world is scrolled back (it wins), `More N` while it holds lines (or rows hidden below
/// the screen), else the bar's fill. The main bar asks it for its pane's world, a split's
/// pane bar for the top pane's, so both read the same. A shell world has no scrollback and
/// holds nothing: its screen is always "the whole thing, now".
pub(crate) fn status_indicator(app: &App, world_index: usize) -> (String, bool) {
    let fill = || app.settings.separator_style.fill_char().to_string().repeat(STATUS_INDICATOR_LEN);
    let Some(world) = app.worlds.get(world_index) else { return (fill(), false) };
    if world.settings.world_type.is_shell() {
        return (fill(), false);
    }
    if !world.is_at_bottom() {
        return (format!("Hist {}", format_more_count(world.lines_from_bottom(app.show_tags))), true);
    }
    let metrics = if world_index == app.current_world_index {
        RowMetrics::for_console(app)
    } else {
        RowMetrics::new(&app.settings, app.show_tags, (app.output_width as usize).max(1))
    };
    match more_indicator_count(world, &metrics) {
        Some(count) => (format!("More {}", format_more_count(count)), true),
        None => (fill(), false),
    }
}

/// The console separator bar's mark for a world whose connect attempt is in flight
/// (`World::connecting`), after its name, in the theme's error red.
pub(crate) const PENDING_INDICATOR: &str = " (Pending)";

/// The indicator's colours: black on red while it says something, the bar's dim fill when not.
fn status_indicator_style(theme: crate::Theme, active: bool) -> Style {
    if active {
        Style::default().fg(theme.button_selected_fg()).bg(theme.fg_error())
    } else {
        Style::default().fg(theme.fg_dim())
    }
}

/// The map pane (`/map`, src/map): the map's rows, then its bar - "Map · area · level ·
/// rooms" and the walk going on - on the bar's colour.
fn render_map_pane(f: &mut Frame, app: &App, area: Rect) {
    let theme = app.settings.theme;
    let rows = area.height.saturating_sub(1);
    let (lines, bar) = app.console_map_lines(area.width as usize, rows as usize);
    let base = Style::default().fg(theme.fg());
    let text: Vec<Line> = lines.iter().take(rows as usize).map(|l| ansi_line(l, base)).collect();
    f.render_widget(ratatui::widgets::Clear, Rect { height: rows, ..area });
    f.render_widget(Paragraph::new(text), Rect { height: rows, ..area });
    let bar_area = Rect { y: area.y + rows, height: 1, ..area };
    let fill = app.settings.separator_style.fill_char().to_string();
    let text = format!("{fill}{fill} {bar} ");
    let width = crate::input::display_width(&text);
    let line = Line::from(vec![
        Span::styled(text, Style::default().fg(theme.fg())),
        Span::styled(fill.repeat((area.width as usize).saturating_sub(width)), Style::default().fg(theme.fg_dim())),
    ]);
    f.render_widget(Paragraph::new(line).style(Style::default().bg(bar_background(app, true))), bar_area);
}

pub(crate) fn render_pane_bar(f: &mut Frame, app: &App, area: Rect, world_index: usize, focused: bool) {
    let Some(world) = app.worlds.get(world_index) else { return };
    let theme = app.settings.theme;
    let sep_style = app.settings.separator_style;
    let fill = sep_style.fill_char().to_string();
    // The full bar's 9-column More/Hist indicator, for this pane's world: Hist while it is
    // scrolled back, More while it holds lines (user request 2026-11-01).
    let (status_str, status_active) = status_indicator(app, world_index);
    let name_width = crate::input::display_width(&world.name);
    let mut spans = vec![
        Span::styled(status_str, status_indicator_style(theme, status_active)),
        connection_ball(world, theme),
        Span::styled(world.name.clone(), Style::default().fg(theme.fg())),
    ];
    let used = STATUS_INDICATOR_LEN + 2 + name_width;
    spans.push(Span::styled(fill.repeat((area.width as usize).saturating_sub(used)), Style::default().fg(theme.fg_dim())));
    if !focused && sep_style == crate::SeparatorStyle::TinyFugue {
        spans = grey_bar_text(spans, app);
    }
    let paragraph = Paragraph::new(Line::from(spans)).style(Style::default().bg(bar_background(app, focused)));
    f.render_widget(paragraph, area);
}

/// One item of a bar the user arranged: its text, or a spacer. `shrink`: the span that may
/// be cut short, with "…", where the bar is too narrow.
struct BarPiece<'a> {
    spans: Vec<Span<'a>>,
    shrink: Option<usize>,
    spacer: bool,
}

impl<'a> BarPiece<'a> {
    fn new(spans: Vec<Span<'a>>) -> Self {
        BarPiece { spans, shrink: None, spacer: false }
    }

    fn width(&self) -> usize {
        self.spans.iter().map(|s| display_width(&s.content)).sum()
    }
}

/// The narrowest a name, a room or a text is cut to.
const BAR_ITEM_MIN: usize = 8;

/// The separator bar as the user arranged it (src/sepbar.rs): each item the console can
/// draw, a column between two, the room left over shared by the spacers. An item with
/// nothing to say takes no room. Too narrow, the widest name, room or text is cut first;
/// More, Activity and the clock never are.
fn render_bar_layout(f: &mut Frame, app: &App, layout: &[crate::sepbar::BarItem], world_index: usize, focused: bool, area: Rect) {
    let theme = app.settings.theme;
    let sep_style = app.settings.separator_style;
    let width = area.width as usize;
    let mut pieces: Vec<BarPiece> = layout.iter().filter_map(|item| bar_piece(app, layout, item, world_index, width)).collect();

    // A column between two items that both say something.
    let gaps = |pieces: &[BarPiece]| pieces.windows(2).filter(|w| !w[0].spacer && !w[1].spacer).count();
    let mut room = width.saturating_sub(gaps(&pieces));
    let mut used: usize = pieces.iter().map(BarPiece::width).sum();
    while used > room {
        let Some((i, at, cols)) = pieces.iter().enumerate()
            .filter_map(|(i, p)| p.shrink.map(|at| (i, at, display_width(&p.spans[at].content))))
            .filter(|(_, _, cols)| *cols > BAR_ITEM_MIN)
            .max_by_key(|(_, _, cols)| *cols)
        else {
            // All as short as they get: the last room or text goes, before anything beside
            // it is cut off at the edge.
            let Some(i) = pieces.iter().rposition(|p| p.shrink == Some(0)) else { break };
            used -= pieces.remove(i).width();
            room = width.saturating_sub(gaps(&pieces));
            continue;
        };
        let to = cols.saturating_sub(used - room).max(BAR_ITEM_MIN).min(cols - 1);
        let cut = crate::stats::sanitize_and_cap(&pieces[i].spans[at].content, to);
        used = used - cols + display_width(&cut);
        pieces[i].spans[at].content = cut.into();
    }

    let fill = |n: usize| Span::styled(sep_style.fill_char().to_string().repeat(n), Style::default().fg(theme.fg_dim()));
    let left = room.saturating_sub(used);
    let spacers = pieces.iter().filter(|p| p.spacer).count();
    let mut spans: Vec<Span> = Vec::new();
    let (mut nth, mut before) = (0, None);
    for piece in pieces {
        if piece.spacer {
            // The odd columns go to the first ones.
            spans.push(fill(left / spacers + usize::from(nth < left % spacers)));
            nth += 1;
        } else if before == Some(false) {
            spans.push(fill(1));
        }
        before = Some(piece.spacer);
        spans.extend(piece.spans);
    }
    if spacers == 0 {
        spans.push(fill(left));
    }
    if !focused && sep_style == crate::SeparatorStyle::TinyFugue {
        spans = grey_bar_text(spans, app);
    }
    f.render_widget(Paragraph::new(Line::from(spans)).style(Style::default().bg(bar_background(app, focused))), area);
}

/// What `item` says now for `world_index`, `None` for nothing (or a thing only the GUIs
/// draw).
fn bar_piece<'a>(app: &'a App, layout: &[crate::sepbar::BarItem], item: &'a crate::sepbar::BarItem, world_index: usize, width: usize) -> Option<BarPiece<'a>> {
    use crate::sepbar;
    let world = app.worlds.get(world_index)?;
    let theme = app.settings.theme;
    let plain = Style::default().fg(theme.fg());
    let accent = Style::default().fg(theme.fg_accent());
    let bold = Style::default().fg(theme.fg_highlight()).add_modifier(Modifier::BOLD);
    let text = |t: String| (!t.is_empty()).then(|| BarPiece { spans: vec![Span::styled(t, plain)], shrink: Some(0), spacer: false });
    let one = |t: String, style: Style| Some(BarPiece::new(vec![Span::styled(t, style)]));
    // As the usual bar has it: a world never connected isn't named, unless it is connecting.
    let was_connected = world.was_connected || world.is_activity;
    let pending = world.connecting && !world.connected;
    match item.id.as_str() {
        "spacer" => Some(BarPiece { spans: Vec::new(), shrink: None, spacer: true }),
        "divider" => one("|".into(), Style::default().fg(theme.fg_dim())),
        // Its own columns, filled or not, so the bar doesn't jump as lines are held.
        "more" => {
            let (label, active) = status_indicator(app, world_index);
            one(label, status_indicator_style(theme, active))
        }
        "world" => {
            let mut spans = Vec::new();
            let named = was_connected || pending;
            if named {
                spans.push(connection_ball(world, theme));
                spans.push(Span::styled(world.name.clone(), plain));
                if app.show_tags && !layout.iter().any(|i| i.id == "lights") {
                    spans.push(Span::styled(" [tag]", accent));
                }
                if world.gmcp_user_enabled {
                    spans.push(Span::styled(" [g]", accent));
                }
            }
            if let Some(n) = app.input.kbnum {
                spans.push(Span::styled(format!(" [{n}]"), bold));
            }
            (!spans.is_empty()).then_some(BarPiece { spans, shrink: named.then_some(1), spacer: false })
        }
        "pending" if pending => one(PENDING_INDICATOR.trim_start().into(), Style::default().fg(theme.fg_error()).add_modifier(Modifier::BOLD)),
        "paused" if app.console_paused => one("[paused]".into(), Style::default().fg(theme.fg_highlight())),
        "activity" => {
            let count = if app.is_master { app.activity_count() } else { app.server_activity_count };
            let label = if width < 60 { "Act" } else { "Activity:" };
            if count > 0 { one(format!("({label} {count})"), bold) } else { None }
        }
        "notes" if was_connected && world.has_notes(app.is_master) => one("📝".into(), plain),
        "clock" => app.console_clock().and_then(|t| one(t, plain)),
        "vital" => {
            let entries = world.current_stat_entries();
            let entry = entries.iter().find(|e| e.key.eq_ignore_ascii_case(&item.arg))?;
            Some(BarPiece::new(vec![
                Span::styled(format!("{} ", crate::stats::sanitize_and_cap(&crate::stats::stat_label(&entry.key), STATS_LINE_FIELD_WIDTH)), Style::default().fg(theme.fg_dim())),
                Span::styled(stat_value_text(&entry.value), plain),
            ]))
        }
        "room" => {
            let room = app.world_map_room(world_index)?;
            text(crate::stats::sanitize_stat_text(&sepbar::room_text(&room)))
        }
        "uptime" => world.connected_secs().and_then(|s| one(sepbar::uptime_text(s), plain)),
        "idle" if world.connected => one(sepbar::idle_text(world.last_receive_time?.elapsed().as_secs())?, plain),
        "lights" => {
            let on = [
                (world.connected && world.is_tls, "[tls]"),
                (world.settings.log_enabled, "[log]"),
                (app.show_tags, "[tag]"),
            ];
            let lit: Vec<&str> = on.iter().filter(|(on, _)| *on).map(|(_, t)| *t).collect();
            if lit.is_empty() { None } else { one(lit.join(" "), accent) }
        }
        "text" => text(crate::stats::sanitize_stat_text(app.bar_texts.get(&item.arg)?)),
        _ => None,
    }
}

pub(crate) fn render_separator_bar(f: &mut Frame, app: &App, area: Rect) {
    // The bottom pane's world (the only pane while not split), grey while a split's top
    // pane has the focus.
    let world_index = console_bottom_world(app);
    let focused = !app.split.is_some_and(|s| s.focus_top);
    if let Some(view) = app.tf_status.get(&world_index) {
        render_tf_status(f, app, view, area);
        return;
    }
    if let Some(layout) = crate::sepbar::custom(&app.settings.separator_bars, crate::sepbar::CONSOLE) {
        render_bar_layout(f, app, layout, world_index, focused, area);
        return;
    }
    let width = area.width as usize;
    let world = &app.worlds[world_index];
    let theme = app.settings.theme;
    // TinyFugue style fills every gap with '_' over the terminal background; Web style
    // uses plain spaces over the console theme's status_bar.bg (the web/GUI status bar
    // color). Everything else about the bar is identical between the two.
    let sep_style = app.settings.separator_style;
    let fill = sep_style.fill_char();
    let fill_str = |n: usize| -> String { fill.to_string().repeat(n) };
    let bar_bg = bar_background(app, focused);

    // Build bar components
    // Show Clock (`App::console_clock`): none when Off or in Screen Reader mode, Clay's
    // 12-hour clock (or TF's %clock_format) when On, the user's own format when Custom.
    let time_str = app.console_clock().unwrap_or_default();

    let (status_str, status_active) = status_indicator(app, world_index);

    // World name
    let world_display = world.name.clone();

    // Tag indicator (only shown when F2 toggled to show tags)
    let tag_indicator = if app.show_tags { " [tag]" } else { "" };

    // GMCP indicator (only shown when F9 toggled to enable GMCP processing)
    let gmcp_indicator = if world.gmcp_user_enabled { " [g]" } else { "" };

    // `/remote --pause console`: the console doesn't count as watching its world.
    let paused_indicator = if app.console_paused { " [paused]" } else { "" };

    // A connect attempt in flight (`World::connecting`), in red: the console's form of the
    // GUIs' Pending tag (user request 2026-12-20).
    let pending_indicator = if world.connecting && !world.connected { PENDING_INDICATOR } else { "" };

    // Numeric prefix indicator (TF-parity plan Job 20/P2.4): shown only while a kbnum
    // prefix is pending (Esc-0..9/Esc--), mirroring real TF's own status-line kbnum
    // display (tf-help #kbnum: "the current %kbnum value is displayed near the right end
    // of the status line").
    let kbnum_indicator = match app.input.kbnum {
        Some(n) => format!(" [{n}]"),
        None => String::new(),
    };

    // Activity indicator - positioned at column 24
    const ACTIVITY_POSITION: usize = 24;
    // In remote client mode, use the server's activity count
    let activity_count = if app.is_master {
        app.activity_count()
    } else {
        app.server_activity_count
    };

    // Determine activity string based on available space
    // Full format: "(Activity: X)", Short format: "(Act X)"
    let activity_str = if activity_count > 0 {
        let full_format = format!("(Activity: {})", activity_count);
        let short_format = format!("(Act {})", activity_count);
        // Use short format if screen is narrow (less than 60 chars)
        if width < 60 {
            short_format
        } else {
            full_format
        }
    } else {
        String::new()
    };

    // Time on the right (no space before it, underscores fill to it)
    let time_display = time_str.clone();

    // Only show connection ball, world name, and tag indicator if world has ever connected
    // Use world.was_connected flag (set to true on first connection) - or is connecting
    // now: "(Pending)" with no name beside it would name no world.
    let was_connected = world.was_connected || world.is_activity;
    let shows_name = was_connected || !pending_indicator.is_empty();

    // The current world has notes (`/note`): "📝 " just before the time, the same symbol
    // the web/GUI status bar shows - and, like the world's name, only once the world has
    // connected (a 📝 with no name beside it named no world). 📝 is East Asian Wide, two
    // columns in every width table, so ratatui, the terminal and any multiplexer between
    // them agree. Never a VS16 sequence such as 🗒️: ratatui reserves two cells for it,
    // VTE (xfce4-terminal), tmux and screen draw one, and the cells after it - the clock -
    // came out garbled.
    let note_indicator = if was_connected && world.has_notes(app.is_master) { "📝 " } else { "" };
    let note_width = if note_indicator.is_empty() { 0 } else { 3 };

    // Create styled spans
    let mut spans = Vec::new();

    // Status indicator on the left (black on red if active, dim underscores if not)
    spans.push(Span::styled(status_str.clone(), status_indicator_style(theme, status_active)));

    let current_pos = if shows_name {
        // Connection status ball (`connection_ball`). Reused for the SSH remote console for
        // free - it renders through this same function on its mirrored worlds.
        spans.push(connection_ball(world, theme));

        // World name
        spans.push(Span::styled(
            world_display.clone(),
            Style::default().fg(theme.fg()),
        ));

        if !pending_indicator.is_empty() {
            spans.push(Span::styled(pending_indicator, Style::default().fg(theme.fg_error()).add_modifier(Modifier::BOLD)));
        }

        // Tag indicator (cyan, like prompt)
        if !tag_indicator.is_empty() {
            spans.push(Span::styled(
                tag_indicator.to_string(),
                Style::default().fg(theme.fg_accent()),
            ));
        }

        // GMCP indicator (cyan, like prompt)
        if !gmcp_indicator.is_empty() {
            spans.push(Span::styled(
                gmcp_indicator.to_string(),
                Style::default().fg(theme.fg_accent()),
            ));
        }

        if !paused_indicator.is_empty() {
            spans.push(Span::styled(paused_indicator, Style::default().fg(theme.fg_highlight())));
        }

        // Numeric prefix indicator (bold, like a real TF status line's kbnum display)
        if !kbnum_indicator.is_empty() {
            spans.push(Span::styled(
                kbnum_indicator.clone(),
                Style::default().fg(theme.fg_highlight()).add_modifier(Modifier::BOLD),
            ));
        }

        // Calculate position: status + ball (2 chars) + world name + pending/tag/gmcp/paused/kbnum indicators
        status_str.len() + 2 + world_display.len() + pending_indicator.len() + tag_indicator.len() + gmcp_indicator.len()
            + paused_indicator.len() + kbnum_indicator.len()
    } else {
        // World never connected - don't show ball or name (still show paused and kbnum)
        if !paused_indicator.is_empty() {
            spans.push(Span::styled(paused_indicator, Style::default().fg(theme.fg_highlight())));
        }
        if !kbnum_indicator.is_empty() {
            spans.push(Span::styled(
                kbnum_indicator.clone(),
                Style::default().fg(theme.fg_highlight()).add_modifier(Modifier::BOLD),
            ));
        }
        status_str.len() + paused_indicator.len() + kbnum_indicator.len()
    };

    // Pad to reach position 24 (or as close as possible)
    if !activity_str.is_empty() && current_pos < ACTIVITY_POSITION {
        let padding = ACTIVITY_POSITION - current_pos;
        spans.push(Span::styled(
            fill_str(padding),
            Style::default().fg(theme.fg_dim()),
        ));
    }

    // Activity indicator (highlight color)
    if !activity_str.is_empty() {
        spans.push(Span::styled(
            activity_str.clone(),
            Style::default()
                .fg(theme.fg_highlight())
                .add_modifier(Modifier::BOLD),
        ));
    }

    // Calculate padding - fill between content and time
    let used_len = if activity_str.is_empty() {
        current_pos
    } else {
        ACTIVITY_POSITION.max(current_pos) + activity_str.len()
    };
    // Subtract 2 for the fixed gap before time
    let fill_count = width.saturating_sub(used_len + note_width + time_display.len() + 2);

    spans.push(Span::styled(
        fill_str(fill_count),
        Style::default().fg(theme.fg_dim()),
    ));

    // Separator before time (2 chars for extra spacing)
    spans.push(Span::styled(fill_str(2), Style::default().fg(theme.fg_dim())));

    if !note_indicator.is_empty() {
        spans.push(Span::styled(note_indicator, Style::default().fg(theme.fg())));
    }

    // Time on the right (no spaces around it)
    spans.push(Span::styled(time_display, Style::default().fg(theme.fg())));

    if !focused && sep_style == crate::SeparatorStyle::TinyFugue {
        spans = grey_bar_text(spans, app);
    }
    let line = Line::from(spans);
    let paragraph = Paragraph::new(line).style(Style::default().bg(bar_bg));

    f.render_widget(paragraph, area);
}

/// Fixed glyph substituted for every non-newline input character while
/// `World::echo_masked` is set (plan Phase 3, step 3.4 / finding 7 — a MUD sent `IAC
/// WILL ECHO`, the standard password/login-prompt signal). ASCII, not a Unicode bullet:
/// `unicode_width` guarantees it exactly one display column on every terminal encoding,
/// which is what keeps the masked cursor-column arithmetic below (and its crossterm
/// replica in `render_output_crossterm`) exact for a wide/multi-byte character being
/// typed into a masked prompt.
const INPUT_MASK_CHAR: char = '*';

/// Display width of one input-area character for cursor-column arithmetic, honoring
/// ECHO masking: a masked world renders every non-newline character as one single-column
/// `INPUT_MASK_CHAR` glyph, never the real character's own width, so a wide/multi-byte
/// character typed into a masked password prompt doesn't leave the cursor sitting in the
/// wrong column. Both `render_input_area`'s ratatui cursor placement below and
/// `render_output_crossterm`'s crossterm replica of the same arithmetic call this - see
/// that function's own comment for why the second copy exists at all.
fn input_cursor_char_width(c: char, masked: bool) -> usize {
    // Unmasked: measure exactly what `render_input` draws for this character - the
    // `display_control_char` substitution, not the raw character (see
    // `input::input_char_width`). Measuring the raw character reported 0 columns for
    // a `^V`-inserted control that the renderer draws as one cell, and allocated a
    // `String` per character scanned, which cost ~10ms per keystroke on a large paste.
    if masked { 1 } else { crate::input::input_char_width(c) }
}

pub(crate) fn render_input_area(f: &mut Frame, app: &mut App, area: Rect) {
    // A live shell world owns the keyboard (keys go to the PTY, not this buffer), so the
    // input area is inert here - but it is still drawn normally so whatever text was
    // already in it stays visible. Its cursor is placed in the grid instead (below).
    // Get prompt for current world only (clone to avoid borrow conflict)
    let prompt = app.current_world().prompt.clone();
    // Use visible length (without ANSI codes) for cursor positioning
    let prompt_len = strip_ansi_codes(&prompt).chars().count();

    let input_text = render_input(app, area.width as usize, &prompt);

    let input_paragraph = Paragraph::new(input_text);
    f.render_widget(input_paragraph, area);

    // A live shell world's cursor belongs in its grid, where render_shell_crossterm puts
    // it. This frame has to agree: ratatui moves the cursor to whatever is set here at the
    // end of every draw, including the many that don't repaint the grid, so pointing it at
    // the input area pulled it down there after each keystroke's echo. No position (the
    // program hid its cursor) makes ratatui hide it, as render_shell_crossterm does.
    if app.shell_live(app.current_world_index) {
        if let Some((x, y)) = shell_grid_cursor(app) {
            f.set_cursor_position((x, y));
        }
        return;
    }

    // Set cursor position (offset by prompt length on first line), below any sent lines
    let cursor_line = app.input.cursor_line();
    let viewport_line = cursor_line.saturating_sub(app.input.viewport_start_line);
    let (sent_rows, live_height) = input_rows_split(app);

    if viewport_line < live_height {
        let masked = app.current_world().protocol.echo_masked;
        let inner_width = area.width.max(1) as usize;
        let first_line_capacity = inner_width.saturating_sub(prompt_len);
        let text_before_cursor = &app.input.buffer[..app.input.cursor_position];

        let mut col_width = 0usize;
        let mut is_first_line = true;

        for c in text_before_cursor.chars() {
            if c == '\n' {
                col_width = 0;
                is_first_line = false;
                continue;
            }
            let cw = input_cursor_char_width(c, masked);
            let capacity = if is_first_line { first_line_capacity } else { inner_width };
            col_width += cw;
            if capacity > 0 && col_width >= capacity {
                if col_width == capacity {
                    col_width = 0;
                } else {
                    col_width = cw;
                }
                is_first_line = false;
            }
        }

        let cursor_col = if is_first_line && app.input.viewport_start_line == 0 {
            col_width + prompt_len
        } else {
            col_width
        };

        let cursor_x = area.x + cursor_col as u16;
        // Calculate visual line within viewport
        let cursor_y = area.y + (sent_rows + viewport_line) as u16;
        f.set_cursor_position((cursor_x, cursor_y.min(area.y + area.height - 1)));
    }
}

/// Like chars_for_display_width but also breaks at '\n'.
/// Returns (chars_count, has_newline). If has_newline is true, the caller should
/// skip the newline character after advancing by chars_count.
pub(crate) fn chars_for_line(chars: &[char], width: usize) -> (usize, bool) {
    // Check for newline before the width-based wrap point
    let (wrap_count, _) = chars_for_display_width(chars, width);
    if let Some(nl_pos) = chars[..wrap_count].iter().position(|&c| c == '\n') {
        (nl_pos, true)
    } else {
        (wrap_count, false)
    }
}

pub(crate) fn render_input(app: &mut App, width: usize, prompt: &str) -> Text<'static> {
    let tc = app.settings.theme;
    // ECHO masking (plan Phase 3, step 3.4 / finding 7): substitute every non-newline
    // input character for INPUT_MASK_CHAR before any wrapping/width math runs, so the
    // rest of this function (chars_for_line, chars_for_display_width, the spans built
    // below) all measure and draw the masked glyphs rather than the real characters -
    // there is no separate "masked width" path to keep in sync here, unlike the two
    // cursor-column computations in render_input_area/render_output_crossterm, which
    // operate on the raw buffer directly and need input_cursor_char_width instead.
    // Spell-checking a masked line would be pointless and would still leak word
    // boundaries via the misspelling highlight below, so it's skipped entirely.
    let masked = app.current_world().protocol.echo_masked;

    // Only the display lines inside the viewport can possibly be drawn, so locate that
    // window first and work on it alone. Copying the whole buffer into a `Vec<char>`
    // here (and spell-checking all of it) cost ~12ms per frame on an accidental 700KB
    // paste, to draw three visible lines. `line_window_bytes` is also the *same* walk
    // the cursor uses, so the drawn text can no longer drift away from the cursor the
    // way this function's own private walk did on consecutive blank lines.
    let win_lines = (app.input_height as usize).saturating_add(1);
    let (win_start, win_end) = app.input.line_window_bytes(app.input.viewport_start_line, win_lines);
    // Spell-check the window before borrowing the buffer for it: the ranges come back
    // window-relative, which is how the span-building code below indexes `chars`.
    let misspelled: Vec<(usize, usize)> = if masked {
        Vec::new()
    } else {
        app.find_misspelled_words_in_window(win_start, win_end)
    };
    let window: &str = app.input.buffer.get(win_start..win_end).unwrap_or("");
    let chars: Vec<char> = if masked {
        window.chars().map(|c| if c == '\n' { '\n' } else { INPUT_MASK_CHAR }).collect()
    } else {
        // A literal control character (inserted via `^V`) must be drawn as a visible
        // stand-in, never emitted raw — see `input::display_control_char`.
        window.chars().map(crate::input::display_control_char).collect()
    };

    // Calculate visible prompt length (without ANSI codes)
    let prompt_visible_len = strip_ansi_codes(prompt).chars().count();

    if width == 0 {
        return Text::default();
    }

    let mut lines: Vec<Line<'static>> = Vec::new();

    // The rows left for the line being typed, below the lines already sent.
    let (sent_rows, live_height) = input_rows_split(app);

    // If we're at the start, render the prompt first
    if app.input.viewport_start_line == 0 && !prompt.is_empty() {
        let spans = prompt_spans(prompt);
        if !spans.is_empty() {
            lines.push(Line::from(spans));
        }
    }

    // Build a combined first line if prompt doesn't fill the width
    if app.input.viewport_start_line == 0 && !prompt.is_empty() && !lines.is_empty() {
        let prompt_line_chars = prompt_visible_len % width;
        let remaining_width = if prompt_line_chars == 0 && prompt_visible_len > 0 {
            0
        } else {
            width - prompt_line_chars
        };

        if remaining_width > 0 && !chars.is_empty() {
            // Add user input to the same line as prompt
            // Use display width to determine how many chars fit
            let (input_chars_on_first_line, first_line_has_nl) = chars_for_line(&chars, remaining_width);
            let first_input: String = chars[..input_chars_on_first_line].iter().collect();

            // Get the last line (which has the prompt) and append user input
            if let Some(last_line) = lines.last_mut() {
                let mut new_spans = last_line.spans.clone();
                // Check for misspellings in this portion
                let misspelled_in_range: Vec<_> = misspelled
                    .iter()
                    .filter(|(s, e)| *s < input_chars_on_first_line || *e <= input_chars_on_first_line)
                    .cloned()
                    .collect();

                if misspelled_in_range.is_empty() {
                    new_spans.push(Span::raw(first_input));
                } else {
                    // Handle misspellings
                    let mut pos = 0;
                    for (start, end) in &misspelled_in_range {
                        let s = (*start).min(input_chars_on_first_line);
                        let e = (*end).min(input_chars_on_first_line);
                        if pos < s {
                            let text: String = chars[pos..s].iter().collect();
                            new_spans.push(Span::raw(text));
                        }
                        if s < e {
                            let text: String = chars[s..e].iter().collect();
                            new_spans.push(Span::styled(text, Style::default().fg(tc.fg_error()).add_modifier(Modifier::BOLD)));
                        }
                        pos = e;
                    }
                    if pos < input_chars_on_first_line {
                        let text: String = chars[pos..input_chars_on_first_line].iter().collect();
                        new_spans.push(Span::raw(text));
                    }
                }
                *last_line = Line::from(new_spans);
            }

            // Now handle remaining input on subsequent lines
            let mut char_pos = input_chars_on_first_line;
            // Skip newline char from first line if present
            if first_line_has_nl && char_pos < chars.len() && chars[char_pos] == '\n' {
                char_pos += 1;
            }
            while char_pos < chars.len() && lines.len() < live_height {
                let (chars_on_line, has_nl) = chars_for_line(&chars[char_pos..], width);
                let line_end = char_pos + chars_on_line;
                let mut spans: Vec<Span<'static>> = Vec::new();
                let mut current_pos = char_pos;

                while current_pos < line_end {
                    let in_misspelled = misspelled
                        .iter()
                        .find(|(s, e)| current_pos >= *s && current_pos < *e);

                    if let Some(&(word_start, word_end)) = in_misspelled {
                        if current_pos > char_pos && spans.is_empty() {
                            let before_end = word_start.min(line_end);
                            if before_end > char_pos {
                                let text: String = chars[char_pos..before_end].iter().collect();
                                spans.push(Span::raw(text));
                            }
                        }
                        let mis_start = word_start.max(char_pos);
                        let mis_end = word_end.min(line_end);
                        let text: String = chars[mis_start..mis_end].iter().collect();
                        spans.push(Span::styled(text, Style::default().fg(tc.fg_error()).add_modifier(Modifier::BOLD)));
                        current_pos = mis_end;
                    } else {
                        let next_mis = misspelled
                            .iter()
                            .filter(|(s, _)| *s > current_pos && *s < line_end)
                            .map(|(s, _)| *s)
                            .min();
                        let chunk_end = next_mis.unwrap_or(line_end);
                        let text: String = chars[current_pos..chunk_end].iter().collect();
                        spans.push(Span::raw(text));
                        current_pos = chunk_end;
                    }
                }

                if spans.is_empty() {
                    let text: String = chars[char_pos..line_end].iter().collect();
                    lines.push(Line::from(text));
                } else {
                    lines.push(Line::from(spans));
                }
                char_pos = line_end;
                // Skip the newline character
                if has_nl && char_pos < chars.len() && chars[char_pos] == '\n' {
                    char_pos += 1;
                }
            }
        } else if remaining_width == 0 {
            // Prompt fills the line exactly, user input starts on next line
            let mut char_pos = 0;
            while char_pos < chars.len() && lines.len() < live_height {
                let (chars_on_line, has_nl) = chars_for_line(&chars[char_pos..], width);
                let line_end = char_pos + chars_on_line;
                let text: String = chars[char_pos..line_end].iter().collect();
                lines.push(Line::from(text));
                char_pos = line_end;
                if has_nl && char_pos < chars.len() && chars[char_pos] == '\n' {
                    char_pos += 1;
                }
            }
        }
    } else if app.input.viewport_start_line == 0 && prompt.is_empty() {
        // No prompt, just render user input
        let mut char_pos = 0;
        while char_pos < chars.len() && lines.len() < live_height {
            let (chars_on_line, has_nl) = chars_for_line(&chars[char_pos..], width);
            let line_end = char_pos + chars_on_line;
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut current_pos = char_pos;

            while current_pos < line_end {
                let in_misspelled = misspelled
                    .iter()
                    .find(|(s, e)| current_pos >= *s && current_pos < *e);

                if let Some(&(word_start, word_end)) = in_misspelled {
                    if current_pos > char_pos && spans.is_empty() {
                        let before_end = word_start.min(line_end);
                        if before_end > char_pos {
                            let text: String = chars[char_pos..before_end].iter().collect();
                            spans.push(Span::raw(text));
                        }
                    }
                    let mis_start = word_start.max(char_pos);
                    let mis_end = word_end.min(line_end);
                    let text: String = chars[mis_start..mis_end].iter().collect();
                    spans.push(Span::styled(text, Style::default().fg(tc.fg_error()).add_modifier(Modifier::BOLD)));
                    current_pos = mis_end;
                } else {
                    let next_mis = misspelled
                        .iter()
                        .filter(|(s, _)| *s > current_pos && *s < line_end)
                        .map(|(s, _)| *s)
                        .min();
                    let chunk_end = next_mis.unwrap_or(line_end);
                    let text: String = chars[current_pos..chunk_end].iter().collect();
                    spans.push(Span::raw(text));
                    current_pos = chunk_end;
                }
            }

            if spans.is_empty() {
                let text: String = chars[char_pos..line_end].iter().collect();
                lines.push(Line::from(text));
            } else {
                lines.push(Line::from(spans));
            }
            char_pos = line_end;
            if has_nl && char_pos < chars.len() && chars[char_pos] == '\n' {
                char_pos += 1;
            }
        }
    } else {
        // Scrolled down, don't show prompt. `chars` already begins exactly at the first
        // visible display line (`line_window_bytes` above), so there is nothing to walk
        // to here. The loop this replaces was a second, subtly different implementation
        // of that same walk: on an empty line it advanced past the newline with `.max(1)`
        // and then skipped the *following* newline as well, losing one display line per
        // pair of consecutive blank lines. The error accumulated, so on a large paste
        // holding many blank lines the text drawn here came from a completely different
        // part of the buffer than the one the cursor was placed in.
        let mut char_pos = 0usize;
        while char_pos < chars.len() && lines.len() < live_height {
            let (chars_on_line, has_nl) = chars_for_line(&chars[char_pos..], width);
            let line_end = char_pos + chars_on_line;
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut current_pos = char_pos;

            while current_pos < line_end {
                let in_misspelled = misspelled
                    .iter()
                    .find(|(s, e)| current_pos >= *s && current_pos < *e);

                if let Some(&(word_start, word_end)) = in_misspelled {
                    if current_pos > char_pos && spans.is_empty() {
                        let before_end = word_start.min(line_end);
                        if before_end > char_pos {
                            let text: String = chars[char_pos..before_end].iter().collect();
                            spans.push(Span::raw(text));
                        }
                    }
                    let mis_start = word_start.max(char_pos);
                    let mis_end = word_end.min(line_end);
                    let text: String = chars[mis_start..mis_end].iter().collect();
                    spans.push(Span::styled(text, Style::default().fg(tc.fg_error()).add_modifier(Modifier::BOLD)));
                    current_pos = mis_end;
                } else {
                    let next_mis = misspelled
                        .iter()
                        .filter(|(s, _)| *s > current_pos && *s < line_end)
                        .map(|(s, _)| *s)
                        .min();
                    let chunk_end = next_mis.unwrap_or(line_end);
                    let text: String = chars[current_pos..chunk_end].iter().collect();
                    spans.push(Span::raw(text));
                    current_pos = chunk_end;
                }
            }

            if spans.is_empty() {
                let text: String = chars[char_pos..line_end].iter().collect();
                lines.push(Line::from(text));
            } else {
                lines.push(Line::from(spans));
            }
            char_pos = line_end;
            if has_nl && char_pos < chars.len() && chars[char_pos] == '\n' {
                char_pos += 1;
            }
        }
    }

    // Pad remaining lines
    while lines.len() < live_height {
        lines.push(Line::from(""));
    }

    if sent_rows > 0 {
        let mut all = sent_lines(&app.input, width, sent_rows);
        all.extend(lines);
        lines = all;
    }
    Text::from(lines)
}

/// Size the input area for this frame, `width` columns: its prompt, and the split between
/// lines already sent (TF's %cleardone off), which take its top rows, and the line being
/// typed, which gets the rest - its viewport scrolls in those alone.
pub(crate) fn fit_input_area(app: &mut App, width: u16) {
    app.input.prompt_len = strip_ansi_codes(&app.current_world().prompt).chars().count();
    app.input.set_dimensions(width, app.input_height);
    if app.settings.clear_input_on_send {
        app.input.clear_sent();
    }
    let sent_rows = app.input.fit_sent(app.input_height as usize) as u16;
    if sent_rows > 0 {
        app.input.set_dimensions(width, app.input_height - sent_rows);
    }
}

/// The input area's rows as (lines sent, still shown above - TF's %cleardone off; rows
/// for the line being typed). `ui()` fits `InputArea::sent_rows` to the area each frame;
/// this only keeps a caller that skipped it from drawing past the area.
pub(crate) fn input_rows_split(app: &App) -> (usize, usize) {
    let height = (app.input_height as usize).max(1);
    let sent = app.input.sent_rows.min(height - 1);
    (sent, height - sent)
}

/// A prompt as spans: its ANSI colours, or as-is when it has none.
fn prompt_spans(prompt: &str) -> Vec<Span<'static>> {
    if !prompt.contains("\x1b[") {
        return vec![Span::raw(prompt.to_string())];
    }
    // On one row: a prompt is drawn on a single line.
    ansi_line(&prompt.replace('\n', ""), Style::default()).spans
}

/// The last `count` rows of the lines sent from the input area (TF's %cleardone off),
/// their text alone (no prompt: that is the typed line's), wrapped at `width` as
/// `SentEntry::rows` wraps them.
fn sent_lines(input: &crate::input::InputArea, width: usize, count: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    // Newest first, so only the entries that can show are wrapped.
    for entry in input.sent.iter().rev() {
        if lines.len() >= count {
            break;
        }
        let mut rows: Vec<Line<'static>> = entry.rows(width).into_iter().map(|text| Line::from(Span::raw(text))).collect();
        rows.extend(lines);
        lines = rows;
    }
    let skip = lines.len().saturating_sub(count);
    lines.drain(..skip);
    lines
}

pub(crate) fn render_confirm_dialog(f: &mut Frame, app: &App) {
    if !app.confirm_dialog.visible {
        return;
    }

    let area = f.area();
    let dialog = &app.confirm_dialog;
    let theme = app.settings.theme;

    // Build button styles with background highlight
    let yes_style = if dialog.yes_selected {
        Style::default().fg(theme.button_selected_fg()).bg(theme.button_selected_bg()).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.fg())
    };
    let no_style = if !dialog.yes_selected {
        Style::default().fg(theme.button_selected_fg()).bg(theme.button_selected_bg()).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.fg())
    };

    let lines = vec![
        Line::from(""),
        Line::from(Span::styled(dialog.message.clone(), Style::default().fg(theme.fg()))).alignment(Alignment::Center),
        Line::from(""),
        Line::from(vec![
            Span::styled("[ Yes ]", yes_style),
            Span::raw("  "),
            Span::styled("[ No ]", no_style),
        ]).alignment(Alignment::Center),
    ];

    // Calculate dynamic size based on content
    let message_width = dialog.message.chars().count();
    let buttons_width = 17; // "[ Yes ]  [ No ]"
    let content_width = message_width.max(buttons_width);
    let popup_width = ((content_width + 6) as u16).min(area.width.saturating_sub(4)); // +6 for borders and padding
    let popup_height = ((lines.len() + 2) as u16).min(area.height.saturating_sub(2)); // +2 for borders

    let x = area.width.saturating_sub(popup_width) / 2;
    let y = area.height.saturating_sub(popup_height) / 2;

    let popup_area = Rect::new(x, y, popup_width, popup_height);

    // Clear the background
    f.render_widget(ratatui::widgets::Clear, popup_area);

    let popup_block = Block::default()
        .title(" Confirm ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.fg_error()))
        .style(Style::default().bg(theme.popup_bg()));

    let popup_text = Paragraph::new(lines).block(popup_block);

    f.render_widget(popup_text, popup_area);
}

const FIND_TITLE: &str = " Find [Esc to close] ";

/// Where the console's Find popup is on a screen `width` columns wide: the top right of the
/// focused pane.
fn find_popup_area(app: &App, width: u16) -> Rect {
    let y = console_panes(app).iter().find(|p| p.focused).map_or(0, |p| p.y);
    let w = 44u16.min(width);
    Rect::new(width - w, y, w, 4)
}

/// The popup's "Jump to" row, which a click flips.
pub(crate) fn find_toggle_area(app: &App) -> Rect {
    let area = find_popup_area(app, app.output_width);
    Rect { x: area.x + 1, y: area.y + 2, width: area.width.saturating_sub(2), height: 1 }
}

/// The Find popup's two rows within `inner` columns, each its text and a dim note: the
/// field with its cursor (the part of a long text around the cursor), and the toggle.
fn find_popup_rows(app: &App, inner: usize) -> [(String, String); 2] {
    let search = &app.search_popup;
    let jump = search.visible;
    let (text, cursor) = if jump { (&search.search_text, search.cursor) } else { (&app.filter_popup.filter_text, app.filter_popup.cursor) };
    let info = if !jump || text.is_empty() {
        String::new()
    } else if search.match_indices.is_empty() {
        " (no matches)".to_string()
    } else {
        format!(" ({}/{})", search.current_pos + 1, search.match_indices.len())
    };
    let label = "Find: ";
    let room = inner.saturating_sub(label.len() + info.len());
    let mut from = 0;
    while display_width(&text[from..cursor]) + 1 > room && from < cursor {
        from += text[from..].chars().next().map_or(1, char::len_utf8);
    }
    let mut shown = format!("{}▏{}", &text[from..cursor], &text[cursor..]);
    while display_width(&shown) > room && shown.pop().is_some() {}
    let toggle = format!("Jump to: {}", if jump { "[x]" } else { "[ ]" });
    let mut hint = if jump { "  Tab: off" } else { "  Tab: on" }.to_string();
    hint.truncate(inner.saturating_sub(toggle.len()));
    [(format!("{label}{shown}"), info), (toggle, hint)]
}

pub(crate) fn render_find_popup(f: &mut Frame, app: &App) {
    if !app.find_visible() {
        return;
    }
    let screen = f.area();
    let theme = app.settings.theme;
    let area = find_popup_area(app, screen.width).intersection(screen);
    f.render_widget(ratatui::widgets::Clear, area);
    let lines: Vec<Line> = find_popup_rows(app, area.width.saturating_sub(2) as usize)
        .into_iter()
        .map(|(text, note)| Line::from(vec![Span::styled(text, Style::default().fg(theme.fg())), Span::styled(note, Style::default().fg(theme.fg_dim()))]))
        .collect();
    let block = Block::default()
        .title(FIND_TITLE)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.popup_border()))
        .style(Style::default().bg(theme.popup_bg()));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

/// Render new unified popup system
pub(crate) fn render_new_popup(f: &mut Frame, app: &mut App) {
    let tc = app.settings.theme;
    if let Some(state) = app.popup_manager.current_mut() {
        popup::console_renderer::render_popup(f, state, &tc);
    }
}

#[cfg(test)]
mod joined_symbol_tests {
    use ratatui::{buffer::Buffer, layout::Rect, style::Style};

    /// Half a flag stayed on terminals that draw its two letters apart (found 2026-12-22,
    /// moving to ratatui 0.30): the cell beside it is written when the flag goes, once.
    #[test]
    fn the_cell_beside_an_erased_flag_is_written() {
        for symbol in ["🇫🇷", "1️⃣", "👨‍👩‍👧"] {
            let area = Rect::new(0, 0, 10, 1);
            let mut last = Vec::new();
            let mut frame = |text: &str| {
                let mut buf = Buffer::empty(area);
                buf.set_string(0, 0, text, Style::default());
                super::redraw_beside_joined_symbols(&mut buf, &mut last);
                buf
            };
            let written = |a: &Buffer, b: &Buffer| a.diff(b).iter().map(|(x, _, _)| *x).collect::<Vec<_>>();
            let shown = frame(&format!("ab{symbol}c"));
            assert_eq!(written(&shown, &frame(&format!("ab{symbol}c"))), Vec::<u16>::new(), "{symbol}: nothing changed");
            let gone = frame("ab");
            assert_eq!(written(&shown, &gone), vec![2, 3, 4], "{symbol}: its both cells and the c");
            let _ = frame("ab");
            assert_eq!(written(&frame("ab"), &frame("ab")), Vec::<u16>::new(), "{symbol}: and no more after");
        }
    }
}
