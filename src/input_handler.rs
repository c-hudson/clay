//! Input handling and mouse event functions extracted from main.rs

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::{
    popup, persistence, chords,
    WsMessage,
    WorldSwitchMode, SeparatorStyle,
    Encoding, AutoConnectType, KeepAliveType, WorldType,
    App, World, EditorFocus, EditorSide, TabsMode, IconBarMode, DEBUG_ENABLED,
    handle_new_popup_key, NewPopupAction,
    WorldSelectorAction, ActionsListAction, NotesListAction, RecentWorldsAction,
    web_settings_from_custom_data, apply_web_settings,
};

/// Save editor content (to file, world notes, or an MCP simpleedit reply) and close
/// editor.
pub(crate) fn save_editor_content(app: &mut App) -> KeyAction {
    if let Some(ctx) = app.editor.mcp_edit.clone() {
        // MCP simpleedit (plan Job 15): send a `-set` reply down the world's
        // connection rather than writing world notes or a file. `content` is the
        // user's own edited text - untrusted server-supplied text never reaches this
        // path at all except as the starting buffer, and `reference` is echoed back
        // verbatim, never interpreted.
        if !app.is_master {
            // A remote console: the MCP session is the server's, so the text goes back to
            // it. Not sent (the connection's writer is gone): the editor stays open.
            let msg = WsMessage::McpEditSet {
                world_index: ctx.world_index,
                reference: ctx.reference.clone(),
                edit_type: ctx.edit_type.as_str().to_string(),
                content: app.editor.buffer.clone(),
            };
            let sent = app.ws_client_tx.as_ref().is_some_and(|tx| tx.send(msg).is_ok());
            if !sent {
                app.add_output("Not connected - not sent.");
                return KeyAction::None;
            }
            app.add_output("Sent.");
        } else if ctx.world_index < app.worlds.len() {
            let content = app.editor.buffer.clone();
            match app.worlds[ctx.world_index].mcp.build_simpleedit_set(&ctx.reference, ctx.edit_type, &content) {
                Some(lines) => {
                    for line in lines {
                        app.send_to_world(ctx.world_index, line);
                    }
                    app.add_output("Sent.");
                }
                None => {
                    app.add_output("Could not send the edited text: the MCP session is no longer available (reconnect and ask the server to resend).");
                }
            }
        }
    } else if let Some(path) = app.editor.server_file.clone() {
        // A file on the main instance's machine (a remote console's `/note <file>`): it
        // goes back to the server, and the editor closes when the server says it is saved
        // (`FileSaved`). Not sent: the editor stays open with the edits.
        let msg = WsMessage::SaveFile { path, content: app.editor.buffer.clone() };
        let sent = app.ws_client_tx.as_ref().is_some_and(|tx| tx.send(msg).is_ok());
        if !sent {
            app.add_output("Not connected - not saved.");
        }
        return KeyAction::None;
    } else if let Some(ref path) = app.editor.file_path {
        // Save to file
        match std::fs::write(path, &app.editor.buffer) {
            Ok(()) => {
                app.add_output(&format!("Saved: {}", path.display()));
            }
            Err(e) => {
                app.add_output(&format!("Failed to save file: {}", e));
                return KeyAction::None; // Don't close on error
            }
        }
    } else if let Some(world_idx) = app.editor.world_index.filter(|_| !app.is_master) {
        // A remote console: the notes are the server's (App::open_notes_editor fetched
        // them), so they go back to it. Its connection's writer gone, nothing was sent:
        // the editor stays open with the edits.
        let notes = app.editor.buffer.clone();
        let sent = app.ws_client_tx.as_ref().is_some_and(|tx| tx.send(WsMessage::UpdateNote { world_index: world_idx, notes: notes.clone() }).is_ok());
        if !sent {
            app.add_output("Not connected - notes not saved.");
            return KeyAction::None;
        }
        if let Some(world) = app.worlds.get_mut(world_idx) {
            world.settings.notes = notes;
        }
        app.add_output("Notes saved.");
    } else if let Some(world_idx) = app.editor.world_index {
        // Save to world notes
        if world_idx < app.worlds.len() {
            app.worlds[world_idx].settings.notes = app.editor.buffer.clone();
            let has_notes = !app.worlds[world_idx].settings.notes.is_empty();
            // Save settings to persist notes
            let _ = persistence::save_settings(app);
            app.add_output("Notes saved.");
            // Tell any web/GUI client viewing this world to update its note
            // indicator icon — this is the console's own note-save path, so
            // it's the one place that previously told no one.
            app.ws_broadcast(WsMessage::NotesChanged { world_index: world_idx, has_notes });
        }
    }
    app.editor.close();
    app.needs_output_redraw = true;
    app.needs_terminal_clear = true;
    KeyAction::None
}

/// F5's match in the middle of the output (user ruling 2026-11-05: every interface; the GUIs
/// used to cut their output off at it), as far as the lines before and after it allow:
/// shown whole, with half the rows to spare below it.
fn show_search_match(app: &mut App, line_idx: usize) {
    let height = (app.output_height as usize).max(1);
    let divider = app.console_divider_rows();
    let metrics = crate::rendering::RowMetrics::new(&app.settings, app.show_tags, (app.output_width as usize).max(1)).with_divider(divider);
    let world = &mut app.worlds[app.current_world_index];
    world.scroll_offset = line_idx;
    world.visual_line_offset = 0;
    let Some(at) = metrics.anchor_of(world) else { return };
    let mut anchor = metrics.forward(world, at, height.saturating_sub(at.rows) / 2);
    if let Some(top) = metrics.top_anchor(world, height) {
        anchor = anchor.max(top);
    }
    metrics.apply_anchor(world, anchor);
}

/// The F5 Search History popup's keys, for both consoles (the remote console had none).
pub(crate) fn handle_search_popup_key(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc | KeyCode::F(5) => {
            app.search_popup.close();
            let w = app.current_world_mut();
            w.search_active = false;
            w.scroll_to_bottom();
            app.needs_output_redraw = true;
        }
        KeyCode::Enter => {
            // Re-update in case lines changed
            app.refresh_search();
            if let Some(line_idx) = app.search_popup.advance() {
                show_search_match(app, line_idx);
                app.needs_output_redraw = true;
            }
        }
        KeyCode::Backspace => {
            if app.search_popup.cursor > 0 {
                app.search_popup.cursor -= 1;
                app.search_popup.search_text.remove(app.search_popup.cursor);
                app.refresh_search();
                if let Some(line_idx) = app.search_popup.current_match_line() {
                    show_search_match(app, line_idx);
                }
                app.needs_output_redraw = true;
            }
        }
        KeyCode::Delete => {
            if app.search_popup.cursor < app.search_popup.search_text.len() {
                app.search_popup.search_text.remove(app.search_popup.cursor);
                app.refresh_search();
                if let Some(line_idx) = app.search_popup.current_match_line() {
                    show_search_match(app, line_idx);
                }
                app.needs_output_redraw = true;
            }
        }
        KeyCode::Up => {
            if let Some(line_idx) = app.search_popup.advance() {
                show_search_match(app, line_idx);
                app.needs_output_redraw = true;
            }
        }
        KeyCode::Down => {
            if let Some(line_idx) = app.search_popup.retreat() {
                show_search_match(app, line_idx);
                app.needs_output_redraw = true;
            }
        }
        KeyCode::Left => {
            if app.search_popup.cursor > 0 {
                app.search_popup.cursor -= 1;
            }
        }
        KeyCode::Right => {
            if app.search_popup.cursor < app.search_popup.search_text.len() {
                app.search_popup.cursor += 1;
            }
        }
        KeyCode::Home => { app.search_popup.cursor = 0; }
        KeyCode::End => { app.search_popup.cursor = app.search_popup.search_text.len(); }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.search_popup.search_text.insert(app.search_popup.cursor, c);
            app.search_popup.cursor += 1;
            app.refresh_search();
            if let Some(line_idx) = app.search_popup.current_match_line() {
                show_search_match(app, line_idx);
            }
            app.needs_output_redraw = true;
        }
        _ => {}
    }
}

pub(crate) enum KeyAction {
    Quit,
    SendCommand(String),
    /// A key bound by `/bind`/`/def -b` (or a `key_<name>` macro): its command runs as a
    /// macro body - TF's rule for bindings - not as a typed line.
    RunBound(String),
    Connect, // Trigger connection from settings popup
    Redraw,  // Force screen redraw + drop client-generated lines (TF-parity plan: action
             // `redraw_server_only`, Clay's historical ^L behavior)
    Refresh, // Force screen redraw only, no line filtering (TF's real REFRESH/^L; action
             // `refresh_line`) - see the two `KeyAction::Redraw` call sites in `run_app`,
             // which handle `Refresh` identically minus the `filter_to_server_output` call.
    Reload,  // Trigger /reload
    Suspend, // Ctrl+Z to suspend process
    SwitchedWorld(usize), // Console switched to this world, broadcast unseen clear
    /// Run the /import driver in-process for the master console TUI (plan
    /// i-d-like-to-make-snuggly-rain.md, step 8). handle_key_event has no event_tx, so —
    /// same reasoning as KeyAction::Connect ("/__connect") — the actual async spawn is
    /// deferred to the one loop that does: the network round-trip can't happen here.
    RunImport { addr: String, password: Option<String>, auth_key: Option<String>, allow_insecure: bool },
    /// World editor Fetch (chat worlds) from the console - spawned by the loop that
    /// has event_tx, same reasoning as `RunImport`. See `App::spawn_chat_lookup`.
    ChatLookup { world_index: usize, world_type: String, token: String, app_token: String, server: String, request_id: u64 },
    None,
}

/// Handle a mouse click on a popup. Returns true if a button was activated (caller should
/// then call handle_new_popup_key with Enter to trigger the button action).
///
/// The emoji picker's parts act on the click itself, so the caller has nothing to
/// synthesize: a grid cell is inserted into the input and the picker **stays open**
/// (the user may want several); a tab switches category; the `[x]` closes it.
pub(crate) fn handle_popup_mouse_click(app: &mut App, column: u16, row: u16) -> bool {
    if let Some(state) = app.popup_manager.current_mut() {
        let is_emoji = state.definition.id == popup::PopupId("emoji");
        let hit = state
            .hit_areas
            .iter()
            .find(|(rect, _)| column >= rect.x && column < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height)
            .map(|(rect, element)| (*rect, element.clone()));
        if let Some((rect, element)) = hit {
            {
                match &element {
                    popup::ElementSelection::Field(field_id) => {
                        let field_id = *field_id;
                        let (rel_col, rel_row) = ((column - rect.x) as usize, (row - rect.y) as usize);
                        // If currently editing a different field, commit the edit first
                        if state.editing {
                            if let popup::ElementSelection::Field(current_id) = &state.selected {
                                if *current_id != field_id {
                                    state.commit_edit();
                                }
                            }
                        }
                        state.selected = popup::ElementSelection::Field(field_id);
                        // Toggle or enter edit based on field type
                        if let Some(field) = state.definition.fields.iter().find(|f| f.id == field_id) {
                            match &field.kind {
                                popup::FieldKind::Toggle { .. } => {
                                    state.toggle_current();
                                }
                                popup::FieldKind::Select { .. } => {
                                    state.cycle_selected();
                                }
                                popup::FieldKind::Text { .. } | popup::FieldKind::MultilineText { .. } => {
                                    if !state.editing {
                                        state.start_edit();
                                    }
                                }
                                popup::FieldKind::Grid { cells, columns, scroll_offset, visible_rows, .. } => {
                                    let hit = popup::console_renderer::grid_cell_at(cells.len(), *columns, *scroll_offset, *visible_rows, rel_col, rel_row);
                                    if let Some(index) = hit {
                                        state.grid_select(index);
                                        if is_emoji {
                                            if let Some(text) = state.get_selected_grid_item().map(|item| item.id.clone()) {
                                                app.input.insert_str(&text);
                                            }
                                        }
                                    }
                                }
                                popup::FieldKind::Tabs { labels, selected_index, .. } => {
                                    // The strip is the field's first row; its underline is the second.
                                    let hit = popup::console_renderer::tab_at_column(labels, *selected_index, rect.width as usize, rel_col);
                                    if let Some(tab) = hit {
                                        if let Some(popup::FieldKind::Tabs { selected_index, .. }) = state.field_mut(field_id).map(|f| &mut f.kind) {
                                            *selected_index = tab;
                                        }
                                        if is_emoji {
                                            // A deliberate category pick: the console's Left/Right-on-Tabs rule.
                                            use popup::definitions::emoji::{emoji_query_clear, refilter_emoji_console};
                                            emoji_query_clear(state);
                                            state.grid_home();
                                            refilter_emoji_console(state);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        return false;
                    }
                    popup::ElementSelection::Button(button_id) => {
                        let button_id = *button_id;
                        if button_id == popup::POPUP_BTN_CLOSE {
                            // The border's [x]: close, as Esc would.
                            app.popup_manager.close();
                            return false;
                        }
                        if state.editing {
                            state.commit_edit();
                        }
                        state.selected = popup::ElementSelection::Button(button_id);
                        return true; // Caller should trigger button action
                    }
                    popup::ElementSelection::None => {}
                }
            }
        }
    }
    false
}

/// Map screen coordinates to a content line in a popup content area.
/// Returns (field_id, content_line_index) if the click is within a content area.
pub(crate) fn screen_to_content_line(app: &App, column: u16, row: u16) -> Option<(popup::FieldId, usize)> {
    if let Some(state) = app.popup_manager.current() {
        for ca in &state.content_areas {
            if column >= ca.area.x && column < ca.area.x + ca.area.width
                && row >= ca.area.y && row < ca.area.y + ca.area.height
            {
                let line = ca.scroll_offset + (row - ca.area.y) as usize;
                if line < ca.total_lines {
                    return Some((ca.field_id, line));
                }
            }
        }
    }
    None
}

/// Start a mouse highlight on mouse down in a content area.
/// Returns true if the click was in a content area (highlight started or scrollbar clicked).
pub(crate) fn handle_popup_mouse_highlight_start(app: &mut App, column: u16, row: u16) -> bool {
    // Check for scrollbar clicks first (rightmost column of content areas with overflow)
    if let Some(state) = app.popup_manager.current() {
        for ca in &state.content_areas {
            let scrollbar_x = ca.area.x + ca.area.width.saturating_sub(1);
            if column == scrollbar_x
                && row >= ca.area.y && row < ca.area.y + ca.area.height
                && ca.total_lines > ca.area.height as usize
            {
                let visible = ca.area.height as usize;
                let total = ca.total_lines;
                let max_scroll = total.saturating_sub(visible);
                let scroll = ca.scroll_offset;
                let thumb_size = (visible as f64 / total as f64 * visible as f64).max(1.0) as usize;
                let thumb_pos = if max_scroll == 0 { 0 } else {
                    (scroll as f64 / max_scroll as f64 * (visible - thumb_size) as f64) as usize
                };
                let click_row = (row - ca.area.y) as usize;
                let page = visible.saturating_sub(1).max(1);
                if click_row < thumb_pos {
                    let state = app.popup_manager.current_mut().unwrap();
                    state.mouse_scroll_up_by(page);
                } else if click_row >= thumb_pos + thumb_size {
                    let state = app.popup_manager.current_mut().unwrap();
                    state.mouse_scroll_down_by(page);
                }
                return true;
            }
        }
    }

    if let Some((field_id, line)) = screen_to_content_line(app, column, row) {
        if let Some(state) = app.popup_manager.current_mut() {
            // A Grid's rows are cells, not text: its clicks are `handle_popup_mouse_click`'s
            // (the content area exists for the scrollbar above).
            if state.field(field_id).is_some_and(|f| matches!(f.kind, popup::FieldKind::Grid { .. })) {
                return false;
            }
            // Select this field
            state.selected = popup::ElementSelection::Field(field_id);

            // For list fields, also update the list's selected_index
            if let Some(field) = state.definition.fields.iter_mut().find(|f| f.id == field_id) {
                if let popup::FieldKind::List { items, selected_index, .. } = &mut field.kind {
                    if line < items.len() {
                        *selected_index = line;
                    }
                }
            }

            state.highlight = Some(popup::PopupHighlight {
                field_id,
                start_line: line,
                end_line: line,
                dragging: true,
            });
        }
        return true;
    }
    // Click was not in a content area - clear any existing highlight
    if let Some(state) = app.popup_manager.current_mut() {
        state.highlight = None;
    }
    false
}

/// Extend a mouse highlight on drag.
pub(crate) fn handle_popup_mouse_highlight_drag(app: &mut App, _column: u16, row: u16) {
    // Check if we're currently dragging
    let is_dragging = app.popup_manager.current()
        .and_then(|s| s.highlight.as_ref())
        .is_some_and(|h| h.dragging);
    if !is_dragging {
        return;
    }

    // Get the field_id we're highlighting
    let highlight_field = app.popup_manager.current()
        .and_then(|s| s.highlight.as_ref())
        .map(|h| h.field_id);
    let Some(field_id) = highlight_field else { return };

    // Find the content area for this field and clamp the row
    let content_line = app.popup_manager.current().and_then(|state| {
        state.content_areas.iter().find(|ca| ca.field_id == field_id).map(|ca| {
            let clamped_row = row.max(ca.area.y).min(ca.area.y + ca.area.height.saturating_sub(1));
            let line = ca.scroll_offset + (clamped_row - ca.area.y) as usize;
            line.min(ca.total_lines.saturating_sub(1))
        })
    });

    if let Some(line) = content_line {
        if let Some(state) = app.popup_manager.current_mut() {
            if let Some(highlight) = &mut state.highlight {
                highlight.end_line = line;
            }
        }
    }
}

/// End a mouse highlight on mouse up.
pub(crate) fn handle_popup_mouse_highlight_end(app: &mut App) {
    if let Some(state) = app.popup_manager.current_mut() {
        if let Some(highlight) = &mut state.highlight {
            highlight.dragging = false;
            // If start == end (single click), clear the highlight
            if highlight.start_line == highlight.end_line {
                state.highlight = None;
            }
        }
    }
}

/// The split-screen editor's keys (`/note`, `/note <file>`, an MCP edit), for the console
/// and the remote console alike: both ask here after a confirm dialog and before popups.
/// `None`: not the editor's key - it isn't open, or the input line has the focus.
pub(crate) fn handle_editor_key(app: &mut App, key: KeyEvent) -> Option<KeyAction> {
    if !app.editor.visible {
        return None;
    }
    // Ctrl+Space toggles focus between editor and input
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char(' ') {
        app.editor.toggle_focus();
        return Some(KeyAction::None);
    }

    // When editor is focused, handle editor keys
    if app.editor.focus == EditorFocus::Editor {
        match key.code {
            KeyCode::Esc => {
                // Close editor without saving
                app.editor.close();
                app.needs_output_redraw = true;
                app.needs_terminal_clear = true;
                return Some(KeyAction::None);
            }
            KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                // Save and close
                return Some(save_editor_content(app));
            }
            KeyCode::Char('s') | KeyCode::Char('S') if !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT) => {
                // Just 'S' key - check if at start of buffer (for shortcut)
                // Actually, we want S anywhere to be a shortcut when not typing
                // Let's make S work as a shortcut only without any modifiers
                // But we should insert 's' when typing... let's just use Ctrl+S
                // Insert the character
                app.editor.insert_char('s');
                return Some(KeyAction::None);
            }
            KeyCode::Char('c') | KeyCode::Char('C') if !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT) => {
                // Insert the character
                app.editor.insert_char(if key.code == KeyCode::Char('C') { 'C' } else { 'c' });
                return Some(KeyAction::None);
            }
            KeyCode::Up => {
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.cursor_up(editor_width);
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Down => {
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.cursor_down(editor_width);
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Left => {
                app.editor.cursor_left();
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Right => {
                app.editor.cursor_right();
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Home => {
                app.editor.cursor_home();
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::End => {
                app.editor.cursor_end();
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::PageUp => {
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.page_up(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::PageDown => {
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.page_down(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Enter => {
                app.editor.insert_char('\n');
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Backspace => {
                app.editor.delete_backward();
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Delete => {
                app.editor.delete_forward();
                return Some(KeyAction::None);
            }
            KeyCode::Tab => {
                // Insert 4 spaces for tab
                for _ in 0..4 {
                    app.editor.insert_char(' ');
                }
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            KeyCode::Char(c) => {
                // Insert character
                let ch = if key.modifiers.contains(KeyModifiers::SHIFT) {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                app.editor.insert_char(ch);
                let visible_lines = app.output_height.saturating_sub(2) as usize;
                let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
                app.editor.ensure_cursor_visible(visible_lines, editor_width);
                return Some(KeyAction::None);
            }
            _ => {}
        }
        return Some(KeyAction::None);
    }
    // The input line has the focus: its keys are handled as usual.
    None
}

pub(crate) fn handle_key_event(key: KeyEvent, app: &mut App) -> KeyAction {
    // Import Picture: the separate trailing space of a drop the terminal typed belongs to
    // the drop (src/picture.rs DropSniffer) - before any popup could take it as a press.
    let plain_space = key.code == KeyCode::Char(' ') && !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    if app.drop_sniffer.swallow(plain_space, std::time::Instant::now()) {
        return KeyAction::None;
    }
    app.drop_sniffer.begin_key();

    // Handle confirm dialog first (highest priority)
    if app.confirm_dialog.visible {
        match key.code {
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Tab => {
                // Toggle between Yes and No
                app.confirm_dialog.yes_selected = !app.confirm_dialog.yes_selected;
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                app.confirm_dialog.yes_selected = true;
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                app.confirm_dialog.yes_selected = false;
            }
            KeyCode::Enter => {
                // ConfirmAction::None is the only variant now
                app.confirm_dialog.close();
            }
            KeyCode::Esc => {
                // Cancel - just close the dialog
                app.confirm_dialog.close();
            }
            _ => {}
        }
        return KeyAction::None;
    }

    // Handle split-screen editor (before popups, after confirm dialog)
    if let Some(action) = handle_editor_key(app, key) {
        return action;
    }

    // Handle new unified popup system (help popup and others)
    if app.has_new_popup() {
        match handle_new_popup_key(app, key) {
            NewPopupAction::Command(cmd) => {
                // A menu item that a key opens (the emoji picker and the like).
                if let Some(action) = popup::definitions::menu::menu_action(&cmd) {
                    return dispatch_action(action, app);
                }
                // Web-only editors: show URL hint in console
                if cmd == "/theme-editor" || cmd == "/keybind-editor" {
                    let page = cmd.trim_start_matches('/');
                    // Localhost is always served plain (see http::route_connection).
                    let proto = "http";
                    if app.settings.http_enabled {
                        app.add_output(&format!("Open in browser: {}://localhost:{}/{}", proto, app.settings.http_port, page));
                    } else {
                        app.add_output(&format!("Enable HTTP in /web settings, then open /{} in a browser.", page));
                    }
                    return KeyAction::None;
                }
                // Menu command selected - execute it
                return KeyAction::SendCommand(cmd);
            }
            NewPopupAction::Confirm(data) => {
                // Handle confirmed action
                if let (Some(world_index_str), Some(host), Some(new_fp)) = (
                    data.get(popup::definitions::confirm::CERT_MISMATCH_WORLD_INDEX),
                    data.get(popup::definitions::confirm::CERT_MISMATCH_HOST),
                    data.get(popup::definitions::confirm::CERT_MISMATCH_NEW_FP),
                ) {
                    // User trusted the new TLS certificate after a pin mismatch warning.
                    if let Ok(world_index) = world_index_str.parse::<usize>() {
                        if world_index < app.worlds.len() {
                            persistence::replace_pin(host, new_fp);
                            app.add_output_to_world(world_index, &format!("Trusting new certificate for {}, reconnecting...", host));
                            app.worlds[world_index].reconnect_at = Some(std::time::Instant::now());
                        }
                    }
                } else if let Some(world_index_str) = data.get("world_index") {
                    if let Ok(world_index) = world_index_str.parse::<usize>() {
                        // Delete the world
                        if app.worlds.len() > 1 && world_index < app.worlds.len() {
                            let world_name = app.worlds[world_index].name.clone();
                            app.worlds.remove(world_index);
                            // Adjust current_world_index if needed
                            if app.current_world_index >= app.worlds.len() {
                                app.current_world_index = app.worlds.len().saturating_sub(1);
                            } else if app.current_world_index > world_index {
                                app.current_world_index -= 1;
                            }
                            app.add_output(&format!("World '{}' deleted.", world_name));
                            // Reopen world selector to show updated list
                            app.open_world_selector_new();
                        }
                    }
                } else if let Some(action_index_str) = data.get("action_index") {
                    if let Ok(action_index) = action_index_str.parse::<usize>() {
                        // Delete the action
                        if action_index < app.settings.actions.len() {
                            let action_name = app.settings.actions[action_index].name.clone();
                            app.settings.actions.remove(action_index);
                            app.add_output(&format!("Action '{}' deleted.", action_name));
                            // Save settings to disk
                            let _ = persistence::save_settings(app);
                            // Back to the actions list, to show it updated
                            app.return_to_actions_list();
                        }
                    }
                } else if data.contains_key("web_save") {
                    // Allow list wildcard warning confirmed — apply settings
                    let settings = web_settings_from_custom_data(&data);
                    apply_web_settings(app, &settings);
                } else if data.contains_key(popup::definitions::confirm::IMPORT_INSECURE_ADDR) {
                    // /import's TLS attempt failed and the user accepted sending the
                    // password/auth-key unencrypted — retry with the credentials stashed
                    // when the import was first submitted (never re-prompted for them).
                    if let Some((addr, password, auth_key)) = app.pending_console_import.clone() {
                        return KeyAction::RunImport { addr, password, auth_key, allow_insecure: true };
                    }
                } else if data.contains_key(popup::definitions::confirm::IMPORT_RELOAD_OFFER) {
                    // Post-import "reload now?" offer confirmed.
                    return KeyAction::Reload;
                } else if data.contains_key(popup::definitions::confirm::PICTURE_UPLOAD) {
                    app.picture_drop_answered(true);
                }
            }
            NewPopupAction::ConfirmCancelled(data) => {
                // Reopen the parent list popup when confirm dialog is cancelled
                if data.contains_key("world_index") {
                    app.open_world_selector_new();
                } else if data.contains_key("action_index") {
                    app.return_to_actions_list();
                } else if data.contains_key(popup::definitions::confirm::IMPORT_INSECURE_ADDR) {
                    app.pending_console_import = None;
                    app.add_output("Import cancelled.");
                } else if data.contains_key(popup::definitions::confirm::IMPORT_RELOAD_OFFER) {
                    app.add_output("Settings imported and saved — run /reload later to fully apply.");
                } else if data.contains_key(popup::definitions::confirm::PICTURE_UPLOAD) {
                    app.picture_drop_answered(false);
                }
            }
            NewPopupAction::WorldSelector(action) => {
                match action {
                    WorldSelectorAction::Connect(name) => {
                        // Find world and connect to it
                        if let Some(idx) = app.find_world(&name) {
                            app.switch_world(idx);
                            if !app.current_world().connected {
                                if app.current_world().settings.has_connection_settings() {
                                    return KeyAction::SendCommand("/__connect".to_string());
                                } else {
                                    app.add_output(&format!("World '{}' has no connection settings.", name));
                                }
                            }
                        }
                    }
                    WorldSelectorAction::Edit(name) => {
                        // Open world editor using new popup. Editing an existing,
                        // already-saved world - not a fresh creation, so Cancel must not
                        // remove it.
                        if let Some(idx) = app.find_world(&name) {
                            app.open_world_editor_popup_new(idx, false);
                        }
                    }
                    WorldSelectorAction::Delete(name) => {
                        // Open confirmation dialog for delete
                        if let Some(idx) = app.find_world(&name) {
                            if app.worlds.len() > 1 {
                                app.open_delete_world_confirm(&name, idx);
                            } else {
                                app.add_output("Cannot delete the last world.");
                            }
                        }
                    }
                    WorldSelectorAction::Add => {
                        // Create new world and open editor using new popup. Freshly
                        // created purely to populate the editor - Cancel must roll it
                        // back, same as /world -e <new name>.
                        let names: Vec<&str> = app.worlds.iter().map(|w| w.name.as_str()).collect();
                        let new_name = crate::util::new_world_name(&names);
                        let new_world = World::new(&new_name);
                        app.worlds.push(new_world);
                        let idx = app.worlds.len() - 1;
                        app.open_world_editor_popup_new(idx, true);
                    }
                }
            }
            NewPopupAction::WorldSelectorFilter => app.refilter_world_selector(),
            NewPopupAction::SetupSaved(settings) => {
                // Apply saved settings
                app.settings.more_mode_enabled = settings.more_mode;
                app.settings.spell_check_enabled = settings.spell_check;
                app.settings.temp_convert_enabled = settings.temp_convert;
                app.settings.world_switch_mode = if settings.world_switching == "unseen_first" {
                    WorldSwitchMode::UnseenFirst
                } else {
                    WorldSwitchMode::Alphabetical
                };
                app.settings.debug_enabled = settings.debug;
                DEBUG_ENABLED.store(settings.debug, Ordering::Relaxed);
                // Note: show_tags is not in setup anymore - controlled by F2 or /tag
                app.input_height = settings.input_height as u16;
                app.settings.gui_theme = crate::theme::normalize_theme_name(&settings.gui_theme);
                app.settings.editor_side = EditorSide::from_name(&settings.editor_side);
                app.settings.text_reveal = crate::TextReveal::from_name(&settings.text_reveal);
                // Screen Reader mode changes what the console draws (no reveal, no clock).
                if app.settings.screen_reader != settings.screen_reader {
                    app.settings.screen_reader = settings.screen_reader;
                    app.needs_output_redraw = true;
                }
                app.settings.announce_screen_reader = settings.announce_screen_reader;
                crate::telnet::set_announce_screen_reader(settings.announce_screen_reader);
                // Status Line moves the output's rows.
                if app.settings.status_panel != settings.status_panel {
                    app.settings.status_panel = settings.status_panel;
                    app.needs_output_redraw = true;
                }
                // The console's own Color Offset (src/contrast.rs), kept apart from every other
                // interface's: a terminal draws colours unlike a GUI.
                if let Some(percent) = settings.color_offset {
                    let percent = percent.clamp(0, 100) as u8;
                    if app.settings.console_color_offset() != percent {
                        app.needs_output_redraw = true;
                    }
                    // Once it has one, or picks other than the shared one: merely saving
                    // Setup doesn't make one.
                    if app.settings.console_color_offset.is_some() || percent != app.settings.color_offset_percent {
                        app.settings.console_color_offset = Some(percent);
                    }
                }
                app.settings.zwj_enabled = settings.zwj_enabled;
                app.settings.new_indicator = crate::NewIndicator::from_name(&settings.new_indicator);
                app.settings.keyboard_always_visible = settings.keyboard_always_visible;
                app.settings.tabs = TabsMode::from_name(&settings.tabs);
                app.settings.icon_bar = IconBarMode::from_name(&settings.icon_bar);
                app.settings.picture_host = crate::picture::PictureService::from_name(&settings.picture_host);
                app.set_separator_style(SeparatorStyle::from_name(&settings.separator_style));
                // Show Clock: one setting for the instance, drawn on the bar at once.
                if let Some(clock) = settings.show_clock.as_deref().and_then(crate::interface_settings::ShowClock::parse) {
                    app.settings.show_clock = clock;
                }
                // The console's own text-to-speech (every other interface keeps its own).
                let old_tts_mode = app.settings.tts_mode;
                let was_kokoro = app.local_kokoro_voice().is_some();
                app.settings.tts_mode = crate::tts::TtsMode::from_name(&settings.tts_mode);
                app.settings.tts_speak_mode = crate::tts::TtsSpeakMode::from_name(&settings.tts_speak_mode);
                app.settings.tts_voice = crate::kokoro::normalize_voice(&settings.tts_voice);
                // After the voice, so a new voice is the one loaded.
                app.note_kokoro_selected(was_kokoro);
                // Auto-unmute when TTS is enabled from Off
                if old_tts_mode == crate::tts::TtsMode::Off && app.settings.tts_mode != crate::tts::TtsMode::Off {
                    app.settings.tts_muted = false;
                }
                // Archiver: the archive (reinitialize the DB if it changed) and Log Input.
                let (scrollback, log_input) = settings.archive.settings(app.settings.log_input_enabled);
                let scrollback_changed = app.settings.scrollback_enabled != scrollback;
                app.settings.scrollback_enabled = scrollback;
                if scrollback_changed {
                    app.init_scrollback();
                }
                app.settings.log_input_enabled = log_input;
                app.settings.clear_input_on_send = settings.clear_input_on_send;
                // Rewrap already-visible output immediately (mirrors a terminal resize) only
                // when wrapspace actually changed, so an unrelated setup save doesn't force
                // a spurious redraw. No clamp beyond the popup's 0-20 field range — the
                // width-aware clamp inside wrap_ansi_line/visual_line_count handles the rest.
                let new_wrapspace = settings.wrapspace.clamp(0, 20) as u8;
                if app.settings.wrapspace != new_wrapspace {
                    app.settings.wrapspace = new_wrapspace;
                    app.needs_output_redraw = true;
                }
                // The rows marked " [All]": this console's value in every interface.
                app.apply_to_all_interfaces(&settings.apply_all, None);
                // Save settings to disk
                let _ = persistence::save_settings(app);
                // Tell every attached client, as a client's own save does: a GUI's Settings
                // window edits the copy it was last sent and its Save sends it all back, so
                // without this a GUI's next save put the console's old choices back.
                let settings_msg = app.build_global_settings_msg();
                app.ws_broadcast(WsMessage::GlobalSettingsUpdated {
                    settings: settings_msg,
                    input_height: app.input_height,
                });
            }
            NewPopupAction::WebSaved(settings) => {
                // Check for wildcard '*' in allow list — warn user
                if crate::websocket::allow_list_has_wildcard(&settings.ws_allow_list) {
                    use popup::definitions::confirm::create_allow_list_warning_dialog;
                    let mut def = create_allow_list_warning_dialog();
                    // Store settings in custom_data for retrieval on confirm
                    def.custom_data.insert("web_save".to_string(), "1".to_string());
                    def.custom_data.insert("http_enabled".to_string(), settings.http_enabled.to_string());
                    def.custom_data.insert("http_port".to_string(), settings.http_port);
                    def.custom_data.insert("web_path".to_string(), settings.web_path);
                    def.custom_data.insert("ws_password".to_string(), settings.ws_password);
                    def.custom_data.insert("ws_allow_list".to_string(), settings.ws_allow_list);
                    def.custom_data.insert("custom_cert".to_string(), settings.custom_cert.to_string());
                    def.custom_data.insert("ws_cert_file".to_string(), settings.ws_cert_file);
                    def.custom_data.insert("ws_key_file".to_string(), settings.ws_key_file);
                    def.custom_data.insert("remote_initial_lines".to_string(), settings.remote_initial_lines.to_string());
                    if let Some(on) = settings.ssh_pipe {
                        def.custom_data.insert("ssh_pipe".to_string(), on.to_string());
                    }
                    app.popup_manager.open(def);
                } else {
                    apply_web_settings(app, &settings);
                }
            }
            NewPopupAction::ConnectionsClose => {
                // Nothing to do, popup is already closed
            }
            NewPopupAction::ActionsList(action) => {
                match action {
                    ActionsListAction::Add => {
                        // Open action editor for new action
                        app.open_action_editor_popup(None);
                    }
                    ActionsListAction::Edit(idx) => {
                        // Open action editor for existing action
                        if idx < app.settings.actions.len() {
                            app.open_action_editor_popup(Some(idx));
                        }
                    }
                    ActionsListAction::Delete(idx) => {
                        // Open confirmation dialog for delete
                        if idx < app.settings.actions.len() {
                            let name = app.settings.actions[idx].name.clone();
                            app.open_delete_action_confirm(&name, idx);
                        }
                    }
                    ActionsListAction::Toggle(idx) => {
                        // Toggle enable/disable for the action
                        if idx < app.settings.actions.len() {
                            app.settings.actions[idx].enabled = !app.settings.actions[idx].enabled;
                            app.settings.actions[idx].compile_regex();
                            let _ = persistence::save_settings(app);

                            // Update the list display in the popup
                            use popup::definitions::actions::{ActionInfo, filter_actions, ACTIONS_FIELD_FILTER, ACTIONS_FIELD_LIST};
                            if let Some(state) = app.popup_manager.current_mut() {
                                // Get current filter text
                                let filter_text = if state.editing && state.is_field_selected(ACTIONS_FIELD_FILTER) {
                                    state.edit_buffer.clone()
                                } else {
                                    state.get_text(ACTIONS_FIELD_FILTER).unwrap_or("").to_string()
                                };
                                // Build action info list
                                let all_actions: Vec<ActionInfo> = app.settings.actions
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, a)| app.actions_scope.matches(a))
                                    .map(|(i, a)| ActionInfo {
                                        name: a.name.clone(),
                                        world: a.world.clone(),
                                        pattern: a.display_pattern().to_string(),
                                        enabled: a.enabled,
                                        index: i,
                                    })
                                    .collect();
                                // Apply filter and sort alphabetically
                                let mut filtered = filter_actions(&all_actions, &filter_text);
                                filtered.sort_by_key(|a| a.name.to_lowercase());
                                // Update the list in the popup state
                                if let Some(field) = state.field_mut(ACTIONS_FIELD_LIST) {
                                    if let popup::FieldKind::List { items, .. } = &mut field.kind {
                                        // Rebuild items with indices
                                        *items = filtered.iter().map(|info| {
                                                #[cfg(not(windows))]
                                                let status = if info.enabled { "[✓]" } else { "[ ]" };
                                                #[cfg(windows)]
                                                let status = if info.enabled { "[x]" } else { "[ ]" };
                                                let world_part = if info.world.is_empty() {
                                                    String::new()
                                                } else {
                                                    format!("({})", info.world)
                                                };
                                                let pattern_preview = crate::util::truncate_str(&info.pattern, 30);
                                                popup::ListItem {
                                                    id: info.index.to_string(),
                                                    columns: vec![
                                                        format!("{} {}", status, info.name),
                                                        world_part,
                                                        pattern_preview,
                                                    ],
                                                    style: popup::ListItemStyle { swatch: None,
                                                        is_disabled: !info.enabled,
                                                        ..Default::default()
                                                    },
                                                }
                                        }).collect();
                                    }
                                }
                            }
                        }
                    }
                }
            }
            NewPopupAction::ActionsListFilter => {
                // Filter changed - update the actions list
                use popup::definitions::actions::{ActionInfo, filter_actions, ACTIONS_FIELD_FILTER};
                if let Some(state) = app.popup_manager.current_mut() {
                    // Use edit_buffer if currently editing, otherwise use field value
                    let filter_text = if state.editing && state.is_field_selected(ACTIONS_FIELD_FILTER) {
                        state.edit_buffer.clone()
                    } else {
                        state.get_text(ACTIONS_FIELD_FILTER).unwrap_or("").to_string()
                    };
                    // Build action info list
                    let all_actions: Vec<ActionInfo> = app.settings.actions
                        .iter()
                        .enumerate()
                        .filter(|(_, a)| app.actions_scope.matches(a))
                        .map(|(i, a)| ActionInfo {
                            name: a.name.clone(),
                            world: a.world.clone(),
                            pattern: a.display_pattern().to_string(),
                            enabled: a.enabled,
                            index: i,
                        })
                        .collect();
                    // Apply filter and sort alphabetically
                    let mut filtered = filter_actions(&all_actions, &filter_text);
                    filtered.sort_by_key(|a| a.name.to_lowercase());
                    // Update the list in the popup state
                    if let Some(field) = state.field_mut(popup::definitions::actions::ACTIONS_FIELD_LIST) {
                        if let popup::FieldKind::List { items, selected_index, scroll_offset, .. } = &mut field.kind {
                            let old_len = items.len();
                            // Rebuild items with indices
                            *items = filtered.iter().map(|info| {
                                    #[cfg(not(windows))]
                                    let status = if info.enabled { "[✓]" } else { "[ ]" };
                                    #[cfg(windows)]
                                    let status = if info.enabled { "[x]" } else { "[ ]" };
                                    let world_part = if info.world.is_empty() {
                                        String::new()
                                    } else {
                                        format!("({})", info.world)
                                    };
                                    let pattern_preview = crate::util::truncate_str(&info.pattern, 30);
                                    popup::ListItem {
                                        id: info.index.to_string(),  // Store original index as ID
                                        columns: vec![
                                            format!("{} {}", status, info.name),
                                            world_part,
                                            pattern_preview,
                                        ],
                                        style: popup::ListItemStyle { swatch: None,
                                            is_disabled: !info.enabled,
                                            ..Default::default()
                                        },
                                    }
                            }).collect();
                            // Reset selection if list changed significantly
                            if items.is_empty() {
                                *selected_index = 0;
                                *scroll_offset = 0;
                            } else if *selected_index >= items.len() {
                                *selected_index = items.len().saturating_sub(1);
                            }
                            if old_len != items.len() {
                                *scroll_offset = 0;
                            }
                        }
                    }
                }
            }
            NewPopupAction::ActionEditorSave { action, editing_index } => {
                // Validate action
                if action.name.trim().is_empty() {
                    app.add_output("Action name cannot be empty.");
                } else {
                    // Check for duplicate names (case-insensitive)
                    let name_lower = action.name.to_lowercase();
                    let is_duplicate = app.settings.actions.iter().enumerate().any(|(i, a)| {
                        a.name.to_lowercase() == name_lower && Some(i) != editing_index
                    });
                    if is_duplicate {
                        app.add_output(&format!("An action named '{}' already exists.", action.name));
                    } else {
                        // Save the action
                        if let Some(idx) = editing_index {
                            if idx < app.settings.actions.len() {
                                app.settings.actions[idx] = action.clone();
                                app.settings.actions[idx].compile_regex();
                                app.add_output(&format!("Action '{}' updated.", action.name));
                            }
                        } else {
                            app.settings.actions.push(action.clone());
                            app.settings.actions.last_mut().unwrap().compile_regex();
                            app.add_output(&format!("Action '{}' created.", action.name));
                        }
                        // A pattern that can never match: said, not dropped in silence.
                        for line in action.pattern_problems() {
                            app.add_output(&line);
                        }
                        // Save settings to disk
                        let _ = persistence::save_settings(app);
                        // Back to the actions list, to show it updated
                        app.return_to_actions_list();
                    }
                }
            }
            NewPopupAction::ActionEditorDelete { editing_index } => {
                if editing_index < app.settings.actions.len() {
                    let name = app.settings.actions[editing_index].name.clone();
                    app.open_delete_action_confirm(&name, editing_index);
                }
            }
            NewPopupAction::WorldEditorSaved(settings) => {
                let idx = settings.world_index;
                let connect = settings.connect;
                if idx < app.worlds.len() {
                    // Update world name, carrying the actions that name it (saved below)
                    let old_name = std::mem::replace(&mut app.worlds[idx].name, settings.name.clone());
                    if app.carry_world_rename(&old_name, &settings.name) {
                        app.broadcast_actions();
                    }

                    // Update world type. A change away from MudTimedPrompt invalidates
                    // any parked timed-prompt promotion, mirroring the same guard in
                    // App::update_world_settings (the wire-driven equivalent of this
                    // console-direct apply).
                    let new_world_type = WorldType::from_name(&settings.world_type);
                    if app.worlds[idx].settings.world_type == WorldType::MudTimedPrompt
                        && new_world_type != WorldType::MudTimedPrompt {
                        app.worlds[idx].timed_prompt_since = None;
                    }
                    app.worlds[idx].settings.world_type = new_world_type;
                    app.worlds[idx].settings.prompt_wait_ms = settings.prompt_wait_ms;
                    app.worlds[idx].settings.tf_type = settings.tf_type.clone();

                    // Update MUD settings
                    app.worlds[idx].settings.hostname = settings.hostname;
                    app.worlds[idx].settings.port = settings.port;
                    app.worlds[idx].settings.user = settings.user;
                    app.worlds[idx].settings.password = settings.password;
                    app.worlds[idx].settings.use_ssl = settings.use_ssl;
                    app.worlds[idx].settings.log_enabled = settings.log_enabled;
                    app.worlds[idx].settings.msp_enabled = settings.msp_enabled;
                    app.worlds[idx].settings.mcp_enabled = settings.mcp_enabled;
                    // Toggle a live connection's MCCP2 negotiation before overwriting the
                    // stored value - the helper needs the old value to know whether the
                    // setting actually changed (see main.rs's `send_mccp2_toggle_if_changed`).
                    let old_mccp2_enabled = app.worlds[idx].settings.mccp2_enabled;
                    app.worlds[idx].settings.mccp2_enabled = settings.mccp2_enabled;
                    crate::send_mccp2_toggle_if_changed(
                        app.worlds[idx].command_tx.as_ref(),
                        old_mccp2_enabled,
                        settings.mccp2_enabled,
                    );

                    // Update encoding
                    app.worlds[idx].settings.encoding = Encoding::from_name(&settings.encoding);

                    // Update auto connect type
                    app.worlds[idx].settings.auto_connect_type = match settings.auto_connect.as_str() {
                        "prompt" => AutoConnectType::Prompt,
                        "moo_prompt" => AutoConnectType::MooPrompt,
                        "lines" => AutoConnectType::Lines,
                        "none" => AutoConnectType::NoLogin,
                        _ => AutoConnectType::Connect,
                    };

                    // Update keep alive type
                    app.worlds[idx].settings.keep_alive_type = match settings.keep_alive.as_str() {
                        "none" => KeepAliveType::None,
                        "custom" => KeepAliveType::Custom,
                        "generic" => KeepAliveType::Generic,
                        _ => KeepAliveType::Nop,
                    };
                    app.worlds[idx].settings.keep_alive_cmd = settings.keep_alive_cmd;
                    app.worlds[idx].settings.keep_alive_gag_enabled = settings.keep_alive_gag_enabled;
                    app.worlds[idx].settings.keep_alive_gag = settings.keep_alive_gag;
                    app.worlds[idx].settings.login_command = settings.login_command;
                    app.worlds[idx].settings.first_command = settings.first_command;
                    app.worlds[idx].settings.status_panel = settings.status_panel;
                    app.worlds[idx].settings.pueblo_enabled = settings.pueblo_enabled;
                    app.worlds[idx].settings.ansi_music = settings.ansi_music;
                    app.worlds[idx].settings.walk_command = settings.walk_command;
                    // Hide, a shell world's, after its type (set above).
                    app.set_world_hidden(idx, settings.hidden);
                    app.set_world_hide_input(idx, settings.hide_input);
                    app.worlds[idx].settings.gmcp_packages = settings.gmcp_packages;
                    let (ar_secs, ar_on_web) = crate::WorldSettings::parse_auto_reconnect(&settings.auto_reconnect_secs);
                    app.worlds[idx].settings.auto_reconnect_secs = ar_secs;
                    app.worlds[idx].settings.auto_reconnect_on_web = ar_on_web;
                    if ar_secs == 0 {
                        app.worlds[idx].reconnect_at = None;
                    }

                    // Update Slack settings
                    app.worlds[idx].settings.slack_token = settings.slack_token;
                    app.worlds[idx].settings.slack_channel = settings.slack_channel;
                    app.worlds[idx].settings.slack_workspace = settings.slack_workspace;

                    // Update Discord settings
                    app.worlds[idx].settings.discord_token = settings.discord_token;
                    app.worlds[idx].settings.discord_guild = settings.discord_guild;
                    app.worlds[idx].settings.discord_channel = settings.discord_channel;
                    app.worlds[idx].settings.discord_dm_user = settings.discord_dm_user;
                    app.worlds[idx].settings.discord_channels = settings.discord_channels;
                    app.worlds[idx].settings.slack_app_token = settings.slack_app_token;
                    app.worlds[idx].settings.slack_channels = settings.slack_channels;

                    app.add_output(&format!("World '{}' saved.", app.worlds[idx].name));
                    let _ = persistence::save_settings(app);
                    // The GUIs' copies too (their status panel follows the world's switch).
                    app.broadcast_world_settings(idx);
                    // The editor's Connect: now that it is saved, show it and connect it.
                    if connect {
                        app.switch_world(idx);
                        if !app.current_world().connected {
                            return KeyAction::Connect;
                        }
                    }
                }
            }
            NewPopupAction::WorldEditorDelete(idx) => {
                if app.worlds.len() > 1 && idx < app.worlds.len() {
                    let name = app.worlds[idx].name.clone();
                    app.open_delete_world_confirm(&name, idx);
                } else {
                    app.add_output("Cannot delete the last world.");
                }
            }
            NewPopupAction::WorldEditorChatLookup { world_index, world_type, token, app_token, server, request_id } => {
                return KeyAction::ChatLookup { world_index, world_type, token, app_token, server, request_id };
            }
            NewPopupAction::NotesList(action) => {
                match action {
                    NotesListAction::Open(name) => {
                        if let Some(idx) = app.find_world(&name) {
                            app.open_notes_editor(idx);
                        }
                    }
                }
            }
            NewPopupAction::RecentWorlds(action) => {
                match action {
                    RecentWorldsAction::Switch(name) => {
                        if let Some(idx) = app.find_world(&name) {
                            app.switch_world(idx);
                            return KeyAction::SwitchedWorld(app.current_world_index);
                        }
                    }
                    RecentWorldsAction::Close => {}
                }
            }
            NewPopupAction::ImportSubmit { addr, password, auth_key } => {
                return KeyAction::RunImport { addr, password, auth_key, allow_insecure: false };
            }
            NewPopupAction::EmojiFilter => {
                use popup::definitions::emoji::refilter_emoji_console;
                if let Some(state) = app.popup_manager.current_mut() {
                    refilter_emoji_console(state);
                }
            }
            NewPopupAction::InsertText(text) => {
                app.input.insert_str(&text);
                app.popup_manager.close();
            }
            NewPopupAction::None => {}
        }
        return KeyAction::None;
    }


    // Handle filter popup input
    if app.filter_popup.visible {
        match key.code {
            KeyCode::Esc => {
                app.filter_popup.close();
                app.needs_output_redraw = true;
            }
            KeyCode::F(4) => {
                // F4 again closes the filter
                app.filter_popup.close();
                app.needs_output_redraw = true;
            }
            KeyCode::F(2) => {
                // F2 toggles show_tags while filter is open
                app.show_tags = !app.show_tags;
                app.refresh_filter();
                app.needs_output_redraw = true;
            }
            KeyCode::Backspace => {
                if app.filter_popup.cursor > 0 {
                    app.filter_popup.cursor -= 1;
                    app.filter_popup.filter_text.remove(app.filter_popup.cursor);
                    app.refresh_filter();
                    app.needs_output_redraw = true;
                }
            }
            KeyCode::Delete => {
                if app.filter_popup.cursor < app.filter_popup.filter_text.len() {
                    app.filter_popup.filter_text.remove(app.filter_popup.cursor);
                    app.refresh_filter();
                    app.needs_output_redraw = true;
                }
            }
            KeyCode::Left | KeyCode::Char('b') if key.code == KeyCode::Left || key.modifiers.contains(KeyModifiers::CONTROL) => {
                // Left or Ctrl+B = cursor left
                if app.filter_popup.cursor > 0 {
                    app.filter_popup.cursor -= 1;
                }
            }
            KeyCode::Right | KeyCode::Char('f') if key.code == KeyCode::Right || key.modifiers.contains(KeyModifiers::CONTROL) => {
                // Right or Ctrl+F = cursor right
                if app.filter_popup.cursor < app.filter_popup.filter_text.len() {
                    app.filter_popup.cursor += 1;
                }
            }
            KeyCode::Home => {
                app.filter_popup.cursor = 0;
            }
            KeyCode::End => {
                app.filter_popup.cursor = app.filter_popup.filter_text.len();
            }
            KeyCode::PageUp => {
                // Scroll up in filtered results
                let visible_height = app.output_height as usize;
                app.filter_popup.scroll_offset = app.filter_popup.scroll_offset
                    .saturating_sub(visible_height.saturating_sub(2));
                app.needs_output_redraw = true;
            }
            KeyCode::PageDown => {
                // Scroll down in filtered results
                let visible_height = app.output_height as usize;
                let max_offset = app.filter_popup.filtered_indices.len().saturating_sub(1);
                app.filter_popup.scroll_offset = (app.filter_popup.scroll_offset + visible_height.saturating_sub(2))
                    .min(max_offset);
                app.needs_output_redraw = true;
            }
            KeyCode::Char(c) => {
                app.filter_popup.filter_text.insert(app.filter_popup.cursor, c);
                app.filter_popup.cursor += 1;
                app.refresh_filter();
                app.needs_output_redraw = true;
            }
            _ => {}
        }
        return KeyAction::None;
    }

    // Handle search popup (F5) input
    if app.search_popup.visible {
        handle_search_popup_key(app, key);
        return KeyAction::None;
    }

    // Link mode (src/linkmode.rs): Tab and the arrows move between the command links on
    // screen, Enter sends the chosen one, anything else leaves.
    app.link_mode_esc = app.link_mode_esc.saturating_sub(1);
    if app.link_mode.is_some() {
        match crate::linkmode::link_mode_key(app, &key) {
            crate::linkmode::LinkKey::Consumed => return KeyAction::None,
            crate::linkmode::LinkKey::Send { world, command } => {
                if let Err(why) = app.send_link_command(world, &command) {
                    app.add_output(why);
                }
                return KeyAction::None;
            }
            crate::linkmode::LinkKey::PassOn => {}
        }
    }

    // A walk (src/map) stops on a bare Escape; the key goes on to do what it always does
    // (TF's meta key), so Esc-w still switches worlds.
    if key.code == KeyCode::Esc && key.modifiers.is_empty() {
        app.console_esc_stops_walk();
    }

    // A live shell world (src/shell) captures the keyboard: only the ten world-switch
    // actions still run; everything else goes to the PTY. Overlays (confirm/editor/popup/
    // F4/F5) were handled above and returned, so reaching here means ordinary input.
    if let Some(action) = shell_key_intercept(key, app) {
        return action;
    }

    // Handle Tab - more-mode takes priority over command completion
    // Check more-mode first: scroll down when viewing history, release pending when at bottom and paused
    if key.code == KeyCode::Tab && key.modifiers.is_empty() {
        if !app.current_world().is_at_bottom() {
            // Viewing history (Hist indicator showing) - scroll down like PgDn
            app.scroll_output_down();
            app.needs_output_redraw = true;
            return KeyAction::None;
        } else if app.current_world().paused {
            // At bottom and paused - release one screenful (or just unpause if pending is empty)
            app.release_pending_screenful();
            return KeyAction::None;
        }
    }

    // Handle Tab for command completion when input starts with / (only if not in more-mode).
    // The actual completion logic lives in `perform_completion` (shared with the standalone
    // `completion` action - TF-parity plan Job 19/P2.3, bound to Esc-Tab from Job 22 onward)
    // so Tab and Esc-Tab can never drift into two different completion behaviors. Tab itself
    // keeps its historical fallback: if nothing completed, fall through to whatever Tab would
    // otherwise do (its default `tab_key` paging action).
    let is_command_prefix = app.input.buffer.starts_with('/');
    if key.code == KeyCode::Tab && key.modifiers.is_empty() && is_command_prefix
        && perform_completion(app)
    {
        return KeyAction::None;
    }

    // Ctrl+V literal next: insert next character literally
    if app.literal_next {
        app.literal_next = false;
        // Insert the literal character this keypress stands for, including control
        // codes (^V ^A -> 0x01) and Esc (0x1B) — the reason `^V` exists. Previously
        // this matched only `KeyCode::Char` and dropped the modifier, so `^V ^A`
        // inserted a plain "a" and `^V Esc` inserted nothing at all.
        if let Some(c) = crate::input::literal_char(key.code, key.modifiers) {
            app.input.insert_char(c);
        }
        return KeyAction::None;
    }

    // Resolve this keystroke through the shared chord machinery (plan Phase
    // 2 step P2.2): handles a bare Escape waiting for its Esc-<token>
    // continuation exactly as before, plus genuinely new chords like
    // `^X^R` (`app.chord`, `crate::chords`) - shared with
    // `remote_client::handle_remote_client_key` so the two lookup paths
    // Job 17 found duplicated can't drift again.
    let key_name = match chords::resolve_key_name(app, key.code, key.modifiers) {
        chords::KeyResolution::Pending => return KeyAction::None,
        chords::KeyResolution::NotAKey => None,
        chords::KeyResolution::Dispatch(name) => Some(name),
    };

    // Clear history search state on any non-search key
    if let Some(ref name) = key_name {
        if name != "Esc-p" && name != "Esc-n" && name != "Escape" {
            app.input.search_prefix = None;
            app.input.search_index = None;
        }
    }

    // TF-parity plan finding A / Phase 2 step P2.5: a resolved keystroke is
    // dispatched in this fixed order -
    //   1. a `/bind`/`/def -b`/`-B` binding (a real, possibly-nameless TF
    //      macro since finding 40 - see `hooks::get_binding`'s own doc
    //      comment for the `engine.keybindings` lookup cache it reads)
    //   2. a `key_<name>` macro (TF's own two-level named-key mapping,
    //      `/help keys`'s "Mapping Named Keys to functions" - `keynames::
    //      key_macro_names`)
    //   3. the built-in action table (`app.keybindings.get_action`)
    //   4. plain character input
    // - matching real TF's own layering exactly (a direct `/bind`/`-b`
    // always wins over the named-key macro layer, which in turn is how a
    // script overrides Clay's own built-in behavior for a key).

    // 1-2. Check TF /bind bindings, then a `key_<name>` macro - shared with
    // `remote_client::handle_remote_client_key` and `App::handle_ws_client_msg`'s
    // `WsMessage::RunKeyBinding` handler (Job 22a/P2.7) via `chords::resolve_bound_command`,
    // so the three "what does this bound key run" lookups can never drift apart. `key_name`
    // is already the same canonical form `/bind`/`/def -b`/`-B` normalize their key into
    // (see keynames.rs and tf::hooks::bind_key), so no separate translation is needed here.
    if let Some(ref name) = key_name {
        if let Some(cmd) = chords::resolve_bound_command(app, name) {
            return KeyAction::RunBound(cmd);
        }
    }

    // 3. Check configurable action bindings
    if let Some(ref name) = key_name {
        if let Some(action_id) = app.keybindings.get_action(name).map(|s| s.to_string()) {
            return dispatch_action(&action_id, app);
        }
    }

    // Enter key (not bound by default via action system - always active)
    if key.code == KeyCode::Enter {
        // ECHO masking (plan Phase 3, step 3.4): a masked line must never enter
        // arrow-key recall history - see InputArea::take_input's doc comment.
        let record_history = !app.current_world().protocol.echo_masked;
        let input = app.take_input_line(record_history);
        if !input.is_empty() || app.current_world().connected {
            // /dump is passive — don't reset more-mode state
            let is_dump = crate::is_dump_command(&input);
            if !is_dump {
                app.current_world_mut().reset_more_mode_on_send();
            }
            return KeyAction::SendCommand(input);
        }
        return KeyAction::None;
    }

    // Fall through to character input (unbound keys)
    if let KeyCode::Char(c) = key.code {
        if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            if !c.is_alphabetic() && app.spell_state.showing_suggestions {
                app.spell_state.reset();
            }
            if !c.is_whitespace() && !matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '}') {
                app.skip_temp_conversion = None;
            }
            let at = app.input.cursor_position;
            let insert_mode = app.input.insert;
            app.input.insert_char(c);
            app.last_input_was_delete = false;
            // A drop the terminal types arrives here a character at a time (Import Picture).
            if insert_mode && !app.settings.picture_host.is_off() {
                app.drop_sniffer.typed(at, c);
            }
            return KeyAction::None;
        }
    }

    KeyAction::None
}

/// Sanitize pasted text for a target field: normalize CRLF/CR to LF, drop other
/// control characters, and either keep line breaks (multi-line targets) or
/// collapse each into a single space (single-line targets, so the whole paste
/// stays visible and editable on one line instead of silently losing everything
/// after the first line break).
/// Largest bracketed paste accepted into the command line, in bytes.
///
/// The command line is a place to type a MUD command, not a document: even a
/// generous multi-line paste of commands or a long description is a few kilobytes.
/// A paste far past that is a misdirected one - the report behind this limit was a
/// 700KB Perl source file pasted into the input pane by accident - and sending it
/// would flood the world as well as the client.
///
/// This is a backstop, not the fix for the slowness that report also described:
/// scrolling and editing a buffer that size are handled in `input.rs` and
/// `rendering.rs` (one shared display-line walk, and a renderer that materialises
/// only the lines it can actually draw). The limit exists so an accidental paste is
/// refused outright and said so, rather than silently becoming the next command.
pub(crate) const MAX_INPUT_PASTE_BYTES: usize = 64 * 1024;

/// The message to show when a paste is too big for the command line, or `None` when
/// it fits. Rejecting outright rather than truncating is deliberate: a silently
/// clipped paste in a command line is a command the user did not write.
pub(crate) fn oversized_paste_message(text: &str) -> Option<String> {
    if text.len() <= MAX_INPUT_PASTE_BYTES {
        return None;
    }
    Some(format!(
        "Paste rejected: {} KB exceeds the {} KB limit for the input line. \
         Nothing was inserted.",
        text.len() / 1024,
        MAX_INPUT_PASTE_BYTES / 1024
    ))
}

fn sanitize_paste(text: &str, keep_newlines: bool) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .map(|c| if c == '\n' && !keep_newlines { ' ' } else { c })
        .collect()
}

/// Route a bracketed-paste event to whichever widget currently has focus,
/// mirroring the priority ladder `handle_key_event` uses for typed characters:
/// confirm dialog -> split-screen editor -> unified popup -> filter popup ->
/// search popup -> input area. Text is spliced in directly rather than replayed
/// as synthetic keystrokes (as the old `Event::Paste` arm did for popups), so a
/// paste can't be misinterpreted as button hotkeys and doesn't lose embedded
/// newlines.
/// A paste into the split-screen editor, if it is open with the focus (the console's
/// `handle_paste` and the remote console's paste both ask). False: not the editor's.
pub(crate) fn paste_into_editor(app: &mut App, text: &str) -> bool {
    if !(app.editor.visible && app.editor.focus == EditorFocus::Editor) {
        return false;
    }
    app.editor.insert_str(&sanitize_paste(text, true));
    let visible_lines = app.output_height.saturating_sub(2) as usize;
    let editor_width = (app.output_width / 2).saturating_sub(2) as usize;
    app.editor.ensure_cursor_visible(visible_lines, editor_width);
    true
}

pub(crate) fn handle_paste(app: &mut App, text: &str) {
    app.last_input_was_delete = false;

    // Confirm dialog first (highest priority, same as handle_key_event) - it has
    // no text field, so a paste while it's up simply has nothing to do.
    if app.confirm_dialog.visible {
        return;
    }

    // Split-screen editor (before popups, after confirm dialog) - e.g. /note.
    // If the input side is focused instead, fall through to normal handling
    // below (including the popup/filter/search checks), same as handle_key_event.
    if paste_into_editor(app, text) {
        return;
    }

    // Unified popup system (world editor, action editor, etc.).
    if app.has_new_popup() {
        if let Some(state) = app.popup_manager.current_mut() {
            if state.is_editing_text() {
                let is_multiline = state.selected_field()
                    .map(|f| matches!(&f.kind, popup::FieldKind::MultilineText { .. }))
                    .unwrap_or(false);
                state.insert_str(&sanitize_paste(text, is_multiline));
                if is_multiline {
                    state.ensure_multiline_cursor_visible();
                }
            }
            // Not editing a text field: ignore. Replaying the paste as
            // per-character keys here would fire button hotkeys instead.
        }
        return;
    }

    // Filter popup (F4).
    if app.filter_popup.visible {
        let clean = sanitize_paste(text, false);
        app.filter_popup.filter_text.insert_str(app.filter_popup.cursor, &clean);
        app.filter_popup.cursor += clean.len();
        app.refresh_filter();
        app.needs_output_redraw = true;
        return;
    }

    // Search popup (F5).
    if app.search_popup.visible {
        let clean = sanitize_paste(text, false);
        app.search_popup.search_text.insert_str(app.search_popup.cursor, &clean);
        app.search_popup.cursor += clean.len();
        app.refresh_search();
        if let Some(line_idx) = app.search_popup.current_match_line() {
            show_search_match(app, line_idx);
        }
        app.needs_output_redraw = true;
        return;
    }

    // A live shell world (src/shell): a paste goes to the PTY (bracketed when the program
    // asked), not the command line.
    if app.shell_live(app.current_world_index) {
        if let Some(msg) = oversized_paste_message(text) {
            app.add_tf_output(&msg);
            return;
        }
        app.shell_input(app.current_world_index, None, Some(text.to_string()), true);
        return;
    }

    // A picture dropped onto the terminal arrives as its path (Import Picture): asked
    // about, never typed.
    if let Some(paths) = app.picture_drop(text) {
        app.ask_picture_upload(paths);
        return;
    }

    // Nothing above claimed it: the command line. It's multi-line capable, so
    // keep literal newlines, same as today's behavior.
    if let Some(msg) = oversized_paste_message(text) {
        app.add_tf_output(&msg);
        return;
    }
    app.input.insert_str(&sanitize_paste(text, true));
}

/// A live shell world captures the keyboard. Returns `Some(KeyAction)` when the key was
/// for the shell (a world switch, or forwarded to the PTY), `None` to let ordinary input
/// handling continue (no shell world, or no live session). See src/shell.
fn shell_key_intercept(key: KeyEvent, app: &mut App) -> Option<KeyAction> {
    let idx = app.current_world_index;
    if !app.shell_live(idx) {
        app.shell_esc_armed_at = None;
        return None;
    }
    // A bare Escape goes to the PTY now (vi needs it) and opens the chord window, so a
    // slow "Esc, }" still switches worlds.
    if key.code == KeyCode::Esc && key.modifiers.is_empty() {
        app.shell_input(idx, Some(crate::websocket::ShellKey { key: "Escape".into(), ..Default::default() }), None, false);
        app.shell_esc_armed_at = Some(std::time::Instant::now());
        return Some(KeyAction::None);
    }
    let esc_armed = app
        .shell_esc_armed_at
        .map(|t| t.elapsed() < app.chord_window)
        .unwrap_or(false);
    app.shell_esc_armed_at = None;
    match crate::shell::keys::classify(key.code, key.modifiers, &app.keybindings, esc_armed, app.split.is_some()) {
        crate::shell::keys::Decision::Switch(action) => Some(dispatch_action(&action, app)),
        crate::shell::keys::Decision::Forward(k) => {
            app.shell_input(idx, Some(k), None, false);
            Some(KeyAction::None)
        }
        crate::shell::keys::Decision::Text(c) => {
            if c != '\0' {
                app.shell_input(idx, None, Some(c.to_string()), false);
            }
            Some(KeyAction::None)
        }
    }
}

/// Tab-style `/`-command (and `/worlds`/`/world` name) completion against the current
/// input buffer. Shared by the inline Tab handling above (only tried when the buffer
/// already starts with `/` and more-mode isn't intercepting the keystroke first) and the
/// standalone `completion` action (TF-parity plan Job 19/P2.3 - bound to Esc-Tab from Job
/// 22 onward, so completion can be invoked without Tab's own more-mode-paging priority
/// getting in the way). Returns true if it consumed the keystroke (replaced the buffer, or
/// there was nothing left to do but nothing else should happen either - the bare `-e`/`-l`
/// flag case below); false means "found no match", so a Tab-key caller should fall through
/// to whatever Tab would otherwise do.
pub(crate) fn perform_completion(app: &mut App) -> bool {
    let input = app.input.buffer.clone();
    let partial = if let Some(space_pos) = input.find(' ') {
        &input[..space_pos]
    } else {
        input.as_str()
    };

    // A world name after /world or /worlds (crate::input::complete_world_arg, the native
    // GUI's and app.js's rule too).
    if let Some(text) = crate::input::complete_world_arg(&input, app.worlds.iter().map(|w| w.name.as_str())) {
        if text != input {
            app.input.buffer = text;
            app.input.cursor_position = app.input.buffer.len();
        }
        return true;
    }

    // Only complete if we're still in the command part (no space yet or cursor before space)
    if !input.contains(' ') || app.input.cursor_position <= input.find(' ').unwrap_or(input.len()) {
        let matches = {
            // Unified / commands: Clay commands + TF commands + manual actions + macros
            let internal_commands = vec![
                // Clay-specific commands
                "/help", "/disconnect", "/dc", "/worlds", "/world", "/shell", "/connections", "/server",
                "/setup", "/web", "/actions", "/reload", "/update", "/quit", "/gag",
                "/testmusic", "/dump", "/edit", "/tag", "/menu", "/notify", "/split", "/unsplit", "/links", "/map", "/pause",
                // TF commands (now available with / prefix)
                "/set", "/unset", "/let", "/echo", "/send", "/beep", "/quote",
                "/expr", "/test", "/eval", "/if", "/elseif", "/else", "/endif",
                "/while", "/done", "/for", "/break", "/def", "/undef", "/undefn",
                "/undeft", "/list", "/purge", "/bind", "/unbind", "/load", "/save",
                "/lcd", "/time", "/version", "/ps", "/kill", "/sh", "/recall",
                "/setenv", "/listvar", "/repeat", "/fg", "/trigger", "/input",
                "/grab", "/ungag", "/exit", "/addworld", "/connect",
                // TF-specific versions (for conflicting commands)
                "/tfhelp", "/tfgag",
            ];

            // Get manual actions (no patterns = manual-only via /name)
            let manual_actions: Vec<String> = app.settings.actions.iter()
                .filter(|a| a.patterns.is_empty())
                .map(|a| format!("/{}", a.name))
                .collect();

            // Get user-defined macro names
            let macro_names: Vec<String> = app.tf_engine.macros.iter()
                .map(|m| format!("/{}", m.name))
                .collect();

            // Find all matches
            let partial_lower = partial.to_lowercase();
            let mut m: Vec<String> = internal_commands.iter()
                .filter(|cmd| cmd.to_lowercase().starts_with(&partial_lower))
                .map(|s| s.to_string())
                .collect();
            m.extend(manual_actions.iter()
                .filter(|cmd| cmd.to_lowercase().starts_with(&partial_lower))
                .cloned());
            m.extend(macro_names.iter()
                .filter(|cmd| cmd.to_lowercase().starts_with(&partial_lower))
                .cloned());
            m.sort();
            m.dedup();
            m
        };

        if !matches.is_empty() {
            // Find current match index if we're already on a completed command
            let current_idx = matches.iter().position(|m| m.eq_ignore_ascii_case(partial));

            // Get next match (cycle through)
            let next_idx = match current_idx {
                Some(idx) => (idx + 1) % matches.len(),
                None => 0,
            };

            // Replace the command part with the completion
            let completion = &matches[next_idx];
            if input.contains(' ') {
                // Preserve arguments after the command
                let args_start = input.find(' ').unwrap();
                app.input.buffer = format!("{}{}", completion, &input[args_start..]);
            } else {
                app.input.buffer = completion.clone();
            }
            app.input.cursor_position = completion.len();
            return true;
        }
    }
    false
}

/// True for the actions that *build* a pending numeric prefix (`Esc-0`..`Esc-9`/`Esc--`) -
/// the one exception to "every other action clears `kbnum`" (`dispatch_action`'s own
/// auto-clear below, and `remote_client::dispatch_remote_action`'s local-only mirror of the
/// same rule). Shared so the two dispatchers can't drift on the exception list.
pub(crate) fn is_kbnum_setting_action(action: &str) -> bool {
    matches!(action,
        "kbnum_0" | "kbnum_1" | "kbnum_2" | "kbnum_3" | "kbnum_4"
        | "kbnum_5" | "kbnum_6" | "kbnum_7" | "kbnum_8" | "kbnum_9"
        | "kbnum_negative")
}

/// Dispatch a keybinding action ID to the corresponding behavior. Every id in
/// `keybindings::ACTIONS` must be handled here (see `dispatch_action_impl`'s doc comment) -
/// unrecognised ids (e.g. a stale name left in an old `keybindings.dat`) fall through to
/// `KeyAction::None` rather than panicking, since a corrupt binding must never crash the app.
///
/// TF-parity plan Job 20 (P2.4): any action other than the numeric-prefix-building ones
/// above clears a pending `kbnum`, whether or not it actually consumed one (tf-help
/// #kbnum: "Whether the keybinding uses the value or not, %kbnum is cleared after the
/// keybinding has run") - this is also what makes `bell`/`^G` cancel a pending prefix
/// without honoring it (kbbind.tf: "^G does NOT honor kbnum, so it can be used to cancel
/// kbnum entry"), with no special case needed in `bell`'s own arm.
pub(crate) fn dispatch_action(action: &str, app: &mut App) -> KeyAction {
    let result = dispatch_action_impl(action, app).unwrap_or(KeyAction::None);
    if !is_kbnum_setting_action(action) {
        app.input.clear_kbnum();
    }
    result
}

/// Test-only: distinguishes "recognised action id that happens to produce `KeyAction::None`"
/// from "fell through to the unknown-action arm", which `dispatch_action` alone can't do
/// since both cases return the same value. Backs
/// `test_dispatch_action_handles_every_action_id` (src/tests.rs), which iterates
/// `keybindings::ACTIONS` and asserts every id is recognised here.
#[cfg(test)]
pub(crate) fn dispatch_action_is_known(action: &str, app: &mut App) -> bool {
    dispatch_action_impl(action, app).is_some()
}

fn dispatch_action_impl(action: &str, app: &mut App) -> Option<KeyAction> {
    Some(match action {
        // Cursor Movement - all four honor a pending numeric prefix (TF-parity plan Job 20
        // /P2.4): `n = kbnum.unwrap_or(1)` (kbfunc.tf: `dokey_left = /@test kbgoto(kbpoint()
        // - (kbnum?:1))`), with a negative `n` reversing direction (tf-help #kbnum).
        "cursor_left" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.move_cursor_left(); }
            } else {
                for _ in 0..(-n) { app.input.move_cursor_right(); }
            }
            KeyAction::None
        }
        "cursor_right" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.move_cursor_right(); }
            } else {
                for _ in 0..(-n) { app.input.move_cursor_left(); }
            }
            KeyAction::None
        }
        "cursor_word_left" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.word_left(); }
            } else {
                for _ in 0..(-n) { app.input.word_right(); }
            }
            KeyAction::None
        }
        "cursor_word_right" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.word_right(); }
            } else {
                for _ in 0..(-n) { app.input.word_left(); }
            }
            KeyAction::None
        }
        "cursor_home" => {
            app.input.home();
            KeyAction::None
        }
        "cursor_end" => {
            app.input.end();
            KeyAction::None
        }
        "cursor_up" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n {
                    if app.input.move_cursor_up() { app.input.history_prev(); }
                }
            } else {
                for _ in 0..(-n) {
                    if app.input.move_cursor_down() { app.input.history_next(); }
                }
            }
            KeyAction::None
        }
        "cursor_down" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n {
                    if app.input.move_cursor_down() { app.input.history_next(); }
                }
            } else {
                for _ in 0..(-n) {
                    if app.input.move_cursor_up() { app.input.history_prev(); }
                }
            }
            KeyAction::None
        }

        // Editing - deletion actions honor `n = kbnum.unwrap_or(1)`, negative `n` reversing
        // direction, same as the cursor-movement arms above (TF-parity plan Job 20/P2.4;
        // kbfunc.tf: `dokey_bspc = /@test kbdel(kbpoint() - (kbnum?:1))`).
        "delete_backward" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.delete_char(); }
            } else {
                for _ in 0..(-n) { app.input.delete_char_forward(); }
            }
            app.last_input_was_delete = true;
            KeyAction::None
        }
        "delete_forward" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.delete_char_forward(); }
            } else {
                for _ in 0..(-n) { app.input.delete_char(); }
            }
            app.last_input_was_delete = true;
            KeyAction::None
        }
        "delete_word_backward" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.delete_word_before_cursor(); }
            } else {
                for _ in 0..(-n) { app.input.delete_word_forward(); }
            }
            app.spell_state.reset();
            app.suggestion_message = None;
            app.last_input_was_delete = true;
            KeyAction::None
        }
        "delete_word_forward" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.delete_word_forward(); }
            } else {
                for _ in 0..(-n) { app.input.delete_word_before_cursor(); }
            }
            app.last_input_was_delete = true;
            KeyAction::None
        }
        // No punctuation-aware *forward* variant exists to reverse into, so a negative
        // prefix falls back to the plain (non-punctuation) forward delete.
        "delete_word_backward_punct" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.backward_kill_word_punctuation(); }
            } else {
                for _ in 0..(-n) { app.input.delete_word_forward(); }
            }
            app.last_input_was_delete = true;
            KeyAction::None
        }
        "kill_to_end" => {
            app.input.kill_to_end();
            app.last_input_was_delete = true;
            KeyAction::None
        }
        "clear_line" => {
            app.input.clear();
            app.spell_state.reset();
            app.suggestion_message = None;
            KeyAction::None
        }
        // Repeat, not direction (there's no "transpose backward") - TF's own
        // kb_transpose_chars uses kbnum to widen the swapped substring instead, which
        // Clay's simpler two-char transpose_chars has no equivalent of; repeating it `n`
        // times is the closest faithful match to "most kbnum keybindings are a repeat
        // count" (tf-help #kbnum).
        "transpose_chars" => {
            let n = app.input.take_kbnum_positive();
            for _ in 0..n { app.input.transpose_chars(); }
            KeyAction::None
        }
        "literal_next" => {
            app.literal_next = true;
            KeyAction::None
        }
        // Word-case actions: TF's kb_capitalize_word/kb_downcase_word/kb_upcase_word all use
        // `/repeat -S $[kbnum>0?+kbnum:1]` - no direction, negative/zero both default to 1.
        "capitalize_word" => {
            let n = app.input.take_kbnum_positive();
            for _ in 0..n { app.input.capitalize_word(); }
            KeyAction::None
        }
        "lowercase_word" => {
            let n = app.input.take_kbnum_positive();
            for _ in 0..n { app.input.lowercase_word(); }
            KeyAction::None
        }
        "uppercase_word" => {
            let n = app.input.take_kbnum_positive();
            for _ in 0..n { app.input.uppercase_word(); }
            KeyAction::None
        }
        // Clay extension (Esc-M): scramble every word's interior letters on the line.
        // Whole-line like collapse_spaces, not word-at-cursor like the case transforms.
        "scramble_words" => {
            app.input.scramble_words();
            KeyAction::None
        }
        "collapse_spaces" => {
            app.input.collapse_spaces();
            KeyAction::None
        }
        "goto_matching_bracket" => {
            app.input.goto_matching_bracket();
            KeyAction::None
        }
        "insert_last_arg" => {
            app.input.last_argument();
            KeyAction::None
        }
        "yank" => {
            app.input.yank();
            KeyAction::None
        }
        // TF `Insert`/`Esc-v`: `/@test insert := !insert` (kbbind.tf).
        "toggle_insert" => {
            app.input.insert = !app.input.insert;
            KeyAction::None
        }
        // TF-parity plan Job 20 (P2.4): numeric prefix entry. See
        // `InputArea::kbnum_digit`/`kbnum_negative` for the accumulation rule.
        "kbnum_0" => { app.input.kbnum_digit(0); KeyAction::None }
        "kbnum_1" => { app.input.kbnum_digit(1); KeyAction::None }
        "kbnum_2" => { app.input.kbnum_digit(2); KeyAction::None }
        "kbnum_3" => { app.input.kbnum_digit(3); KeyAction::None }
        "kbnum_4" => { app.input.kbnum_digit(4); KeyAction::None }
        "kbnum_5" => { app.input.kbnum_digit(5); KeyAction::None }
        "kbnum_6" => { app.input.kbnum_digit(6); KeyAction::None }
        "kbnum_7" => { app.input.kbnum_digit(7); KeyAction::None }
        "kbnum_8" => { app.input.kbnum_digit(8); KeyAction::None }
        "kbnum_9" => { app.input.kbnum_digit(9); KeyAction::None }
        "kbnum_negative" => { app.input.kbnum_negative(); KeyAction::None }

        // History - repeat `n` times in the given direction, negative `n` reversing
        // (TF-parity plan Job 20/P2.4).
        "history_prev" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.history_prev(); }
            } else {
                for _ in 0..(-n) { app.input.history_next(); }
            }
            app.spell_state.reset();
            KeyAction::None
        }
        "history_next" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.history_next(); }
            } else {
                for _ in 0..(-n) { app.input.history_prev(); }
            }
            app.spell_state.reset();
            KeyAction::None
        }
        "history_search_backward" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.history_search_backward(); }
            } else {
                for _ in 0..(-n) { app.input.history_search_forward(); }
            }
            KeyAction::None
        }
        "history_search_forward" => {
            let n = app.input.take_kbnum();
            if n >= 0 {
                for _ in 0..n { app.input.history_search_forward(); }
            } else {
                for _ in 0..(-n) { app.input.history_search_backward(); }
            }
            KeyAction::None
        }

        // Scrollback - "page/half-page/line scroll actions" all honor kbnum as a row-count
        // multiplier, negative `n` reversing direction (TF-parity plan Job 20/P2.4;
        // kbfunc.tf: `dokey_page = /test morescroll(winlines() * (kbnum?:1))`,
        // `dokey_pageback = /test morescroll(-winlines() * (kbnum?:1))`).
        "scroll_page_up" => {
            let n = app.input.take_kbnum();
            let rows = app.page_step().saturating_mul(n.unsigned_abs() as usize).max(1);
            if n >= 0 {
                app.scroll_output_up_by(rows);
            } else {
                app.dokey_scroll_forward(rows);
            }
            KeyAction::None
        }
        "scroll_page_down" => {
            let n = app.input.take_kbnum();
            let rows = app.page_step().saturating_mul(n.unsigned_abs() as usize).max(1);
            if n >= 0 {
                app.dokey_scroll_forward(rows);
            } else {
                app.scroll_output_up_by(rows);
            }
            KeyAction::None
        }
        // TF HPAGE: half page forward. Shares `dokey_scroll_forward` with `/dokey HPAGE`
        // (`perform_dokey`'s HalfPageForward) instead of a bespoke body - the old one only
        // ever scrolled backward (`scroll_output_up_by`) outside the "paused with pending
        // output" case, which was wrong for a key whose whole point is "forward": scrolled
        // up in history with more-mode off, or paused with nothing pending yet, both need
        // to move toward the bottom, not further away from it. `dokey_scroll_forward`
        // already handles the "release pending while parked at the bottom" case via
        // `release_pending_up_to` (the same row-budget-aware release `Tab`/PgDn use), so
        // nothing here is lost - see that function's own doc comment.
        "scroll_half_page" => {
            let n = app.input.take_kbnum();
            let half = (app.page_step() / 2).max(1).saturating_mul(n.unsigned_abs() as usize).max(1);
            if n >= 0 {
                app.dokey_scroll_forward(half);
            } else {
                app.scroll_output_up_by(half);
            }
            KeyAction::None
        }
        "flush_output" => {
            if app.current_world().paused {
                let world_idx = app.current_world_index;
                // release_all_pending() returns exactly the lines it moved into output_lines,
                // so the broadcast (via the shared App::broadcast_released_lines) can never
                // diverge from what was actually released - see that helper's doc comment.
                let released_lines = app.current_world_mut().release_all_pending();
                app.broadcast_released_lines(world_idx, &released_lines, None); // console key
                app.announce_release(world_idx, &released_lines);
                app.needs_output_redraw = true;
            } else if !app.current_world().is_at_bottom() {
                app.current_world_mut().scroll_to_bottom();
                app.needs_output_redraw = true;
            }
            KeyAction::None
        }
        "selective_flush" => {
            if app.current_world().paused {
                let world_idx = app.current_world_index;
                let pending = std::mem::take(&mut app.worlds[world_idx].pending_lines);
                let mut kept = Vec::new();
                for line in pending {
                    if line.highlight_color.is_some() {
                        kept.push(line);
                    }
                }
                app.worlds[world_idx].output_lines.extend(kept.iter().cloned());
                // Shared release broadcaster (see App::broadcast_released_lines' doc comment)
                // instead of a local per-line loop that sent each line's original `seq` - a
                // value that can be <= the client's _max_seq, causing kept lines to be
                // silently dropped as false duplicates instead of shown.
                app.broadcast_released_lines(world_idx, &kept, None); // console Ctrl+L
                app.worlds[world_idx].paused = false;
                app.worlds[world_idx].lines_since_pause = 0;
                app.ws_broadcast(WsMessage::PendingLinesUpdate { world_index: world_idx, count: 0 });
                app.broadcast_activity();
                app.needs_output_redraw = true;
            }
            KeyAction::None
        }
        "tab_key" => {
            // Tab in more-mode releases a screenful, otherwise no-op for now
            // (Tab completion is handled earlier in the function)
            if app.current_world().paused {
                app.release_pending_screenful();
            } else if !app.current_world().is_at_bottom() {
                app.scroll_output_down();
            }
            KeyAction::None
        }

        // World
        "world_next" => {
            app.next_world();
            KeyAction::SwitchedWorld(app.current_world_index)
        }
        "world_prev" => {
            app.prev_world();
            KeyAction::SwitchedWorld(app.current_world_index)
        }
        "world_all_next" => {
            app.next_world();
            KeyAction::SwitchedWorld(app.current_world_index)
        }
        "world_all_prev" => {
            app.prev_world();
            KeyAction::SwitchedWorld(app.current_world_index)
        }
        "world_activity" => {
            app.switch_to_oldest_pending();
            KeyAction::None
        }
        "recent_worlds" => {
            app.open_recent_worlds_popup();
            KeyAction::None
        }
        "world_previous" => {
            app.prev_world();
            KeyAction::SwitchedWorld(app.current_world_index)
        }
        "world_forward" => {
            app.next_world();
            KeyAction::SwitchedWorld(app.current_world_index)
        }

        // System
        "help" => {
            app.open_help_popup_new();
            KeyAction::None
        }
        "redraw" => {
            // TF's redraw clears its input window too, lines left by %cleardone included.
            app.input.clear_sent();
            KeyAction::Redraw
        }
        "reload" => KeyAction::Reload,
        "quit" => {
            // Double-press Ctrl+C logic
            if let Some(last_time) = app.last_ctrl_c {
                if last_time.elapsed() < Duration::from_secs(15) {
                    return Some(KeyAction::Quit);
                }
            }
            app.last_ctrl_c = Some(std::time::Instant::now());
            app.add_output("Press again within 15 seconds to exit, or use /quit");
            KeyAction::None
        }
        "suspend" => KeyAction::Suspend,
        "bell" => {
            print!("\x07");
            KeyAction::None
        }
        "spell_check" => {
            app.handle_spell_check();
            KeyAction::None
        }

        // Clay Extensions
        "toggle_tags" => {
            app.show_tags = !app.show_tags;
            app.current_world_mut().reset_visual_truncation();
            KeyAction::Redraw
        }
        "filter_popup" => {
            app.filter_popup.open();
            app.refresh_filter();
            app.needs_output_redraw = true;
            KeyAction::None
        }
        "search_popup" => {
            app.search_popup.open();
            app.current_world_mut().search_active = true;
            app.refresh_search();
            app.needs_output_redraw = true;
            KeyAction::None
        }
        "toggle_action_highlight" => {
            app.highlight_actions = !app.highlight_actions;
            KeyAction::Redraw
        }
        "toggle_gmcp_media" => {
            let idx = app.current_world_index;
            app.worlds[idx].gmcp_user_enabled = !app.worlds[idx].gmcp_user_enabled;
            app.ws_broadcast(WsMessage::GmcpUserToggled {
                world_index: idx,
                enabled: app.worlds[idx].gmcp_user_enabled,
            });
            if app.worlds[idx].gmcp_user_enabled {
                app.restart_world_media(idx);
            } else {
                app.stop_world_media(idx);
            }
            // Also toggle TTS mute
            app.settings.tts_muted = !app.settings.tts_muted;
            if app.settings.tts_muted {
                crate::tts::stop(&app.tts_backend);
            }
            app.needs_output_redraw = true;
            KeyAction::Redraw
        }
        "input_grow" => {
            app.increase_input_height();
            KeyAction::None
        }
        "input_shrink" => {
            app.decrease_input_height();
            KeyAction::None
        }
        "emoji_picker" => {
            app.open_emoji_popup();
            KeyAction::None
        }
        "link_mode" => {
            app.toggle_link_mode();
            KeyAction::None
        }

        // TF-parity plan Job 19 (P2.3): new bindable actions, reusing the exact code paths
        // `App::perform_dokey` uses so `/dokey NAME` and the keyboard action share one
        // implementation (see `perform_dokey`'s own doc comment for the reverse direction).

        // History: TF RECALLBEG/RECALLEND, kbnum-aware (Job 20/P2.4) - see
        // `InputArea::history_begin_n`'s doc comment for the "n-th entry from that end"
        // interpretation (real RECALLBEG/RECALLEND are C builtins with no kbfunc.tf wrapper
        // to read a documented kbnum behavior from).
        "recall_begin" => {
            let n = app.input.take_kbnum();
            app.input.history_begin_n(n);
            KeyAction::None
        }
        "recall_end" => {
            let n = app.input.take_kbnum();
            app.input.history_end_n(n);
            KeyAction::None
        }

        // Scrollback: TF LINE/LINEBACK - scroll by exactly one output line, times kbnum.
        "scroll_line_forward" => {
            let n = app.input.take_kbnum();
            let amount = n.unsigned_abs().max(1) as usize;
            if n >= 0 {
                app.dokey_scroll_forward(amount);
            } else {
                app.scroll_output_up_by(amount);
            }
            KeyAction::None
        }
        "scroll_line_back" => {
            let n = app.input.take_kbnum();
            let amount = n.unsigned_abs().max(1) as usize;
            if n >= 0 {
                app.scroll_output_up_by(amount);
            } else {
                app.dokey_scroll_forward(amount);
            }
            KeyAction::None
        }
        // TF PAGEBACK is identical to scroll_page_up (full page backward) - a real alias,
        // not a second implementation, so the two can never drift apart.
        "scroll_page_back" => dispatch_action("scroll_page_up", app),
        // TF HPAGEBACK: half page backward (scroll_half_page's own arm, above, covers
        // HPAGE/forward - see its doc comment there).
        "scroll_half_page_back" => {
            let n = app.input.take_kbnum();
            let half = (app.page_step() / 2).max(1).saturating_mul(n.unsigned_abs() as usize).max(1);
            if n >= 0 {
                app.scroll_output_up_by(half);
            } else {
                app.dokey_scroll_forward(half);
            }
            KeyAction::None
        }
        // TF CLEAR: empty the view without dropping any lines - scrolling back (still fully
        // intact in output_lines) refills it (App::clear_console_view).
        "clear_screen" => {
            app.clear_console_view();
            KeyAction::None
        }
        // TF PAUSE: pause the current world so new output queues as pending.
        "pause_output" => {
            // A world under `/pause -w` is never held (World::pages).
            if !app.current_world().activity_paused {
                app.current_world_mut().paused = true;
            }
            KeyAction::None
        }

        // Editing: TF kb_backward_kill_line (real TF's own ^U).
        "kill_to_start" => {
            app.input.kill_to_start();
            app.last_input_was_delete = true;
            KeyAction::None
        }
        // TF kb_expand_line (`/eval /grab $(/recall -i 1)`): TF's own input history
        // "records ... the current line" (tf-help's `history` topic), so this reduces to
        // one substitution pass over the current buffer, replacing it with the result.
        "expand_line" => {
            let text = app.input.buffer.clone();
            let expanded = crate::tf::variables::substitute_commands(&mut app.tf_engine, &text);
            app.input.buffer = expanded;
            app.input.cursor_position = app.input.buffer.len();
            KeyAction::None
        }
        // Tab completion as a standalone, unconditional action (Esc-Tab), sharing
        // `perform_completion` with Tab's own inline handling above.
        "completion" => {
            perform_completion(app);
            KeyAction::None
        }

        // World: TF SOCKETB/SOCKETF (`/fg -<`/`/fg ->`) - cycle CONNECTED worlds only, in
        // world-list order, `n = kbnum.unwrap_or(1)` connected worlds at a time
        // (kbfunc.tf: `dokey_socketb = /fg -c$[-kbnum?:-1]`, `dokey_socketf = /fg
        // -c$[+kbnum?:1]` - `cmd_fg`'s `-c<N>` already takes an arbitrary step count, so
        // this needs no per-step looping).
        "world_socket_prev" => {
            let n = app.input.take_kbnum() as i32;
            match app.cycle_connected_world(-n) {
                Some(idx) => KeyAction::SwitchedWorld(idx),
                None => KeyAction::None,
            }
        }
        "world_socket_next" => {
            let n = app.input.take_kbnum() as i32;
            match app.cycle_connected_world(n) {
                Some(idx) => KeyAction::SwitchedWorld(idx),
                None => KeyAction::None,
            }
        }
        // TF /bg (= /fg -n): background every world / no foreground - a no-op in Clay's
        // single-pane console, exactly like cmd_fg's own -n handling (tf/parser.rs).
        "bg_all_worlds" => KeyAction::None,
        // The GUI window's zoom (src/zoom.rs): a terminal has no window to zoom (and
        // crossterm can't even name Ctrl+minus), so nothing here.
        "zoom_in" | "zoom_out" | "zoom_reset" => KeyAction::None,
        // Shift+Tab: the focus moves to the split's other pane (`/split`).
        "split_focus" => {
            app.split_swap_focus();
            KeyAction::None
        }

        // System: TF REFRESH (plain repaint) vs. Clay's historical filtering ^L. Both
        // trigger the same terminal teardown/rebuild at the call site; only `Redraw` also
        // runs `World::filter_to_server_output` there (see `KeyAction::Refresh`'s doc
        // comment).
        "refresh_line" => KeyAction::Refresh,
        "redraw_server_only" => {
            app.input.clear_sent();
            KeyAction::Redraw
        }

        // TF-parity plan Job 22a (P2.6/finding A ruling table, `Esc-L`): toggle the F4
        // filter popup between "no limit" and "the last limit applied" - real TF has no
        // single dokey for this (`/limit`/`/unlimit`/`/relimit` are separate commands), so
        // this is Clay's own convenience binding, reusing Job 15's `PendingLimitOp` plumbing
        // directly (`commands::apply_limit_op`) rather than the queued round trip
        // `apply_pending_tf_console_ops` drains for a typed command - a live keypress
        // already holds `&mut App`.
        "toggle_limit" => {
            let op = if app.filter_popup.visible {
                crate::tf::PendingLimitOp::Clear
            } else {
                crate::tf::PendingLimitOp::Reapply
            };
            crate::commands::apply_limit_op(app, op);
            KeyAction::None
        }
        // TF-parity plan Job 22a (`^X^V`): same text `Command::Version` prints for a typed
        // `/version` (main.rs's `handle_command`) - not a `KeyAction::SendCommand("/version")`
        // round trip, since this is simpler and behaves identically.
        "show_version" => {
            app.add_output(&crate::get_version_string());
            KeyAction::None
        }

        _ => return None,
    })
}
