---
paths:
  - "src/emoji.rs"
  - "src/popup/definitions/emoji.rs"
  - "src/native_gui/ui/windows/emoji.rs"
---
# The emoji picker

Design record for the emoji picker (the `emoji_picker` action, `Esc-e` by default) in the console, the web client (and the WebView GUI and Android app, which run app.js) and the native GUI. Claude Code loads this file when one of the paths above is read or edited. Kept from `EMOJI-PICKER-ROADMAP.md` (2026-09 to 2026-10-13), whose finished step lists were deleted on 2026-12-09; git history has the whole file (`git show 51f2c08:EMOJI-PICKER-ROADMAP.md`). Code comments still tag changes with its item names: `Step 1`-`Step 8` (the first build, v1.6.x), `R1`-`R14` (the navigation rework, v1.6.12; `R13` is the web's arrow-key parity, `R14` the console glyphs).

## What it is

- **A curated table** (`src/emoji.rs`, 389 entries, eight categories), not the full Unicode set. `:shortcode:` lookup (`encoding::emoji_name_to_unicode`) reads the same table.
- **It inserts the emoji character, never a `:shortcode:`.** Nothing is kept between openings: no skin tones, no recently used, nothing in settings.dat.
- **The console popup is the title, then the search box, the tab strip and the grid, in that order (draw order follows definition order); nothing else.** No footer, no `?` help button, no help text, no blank spacer rows. The title names the active category (`┌ Emoji — Nature ──┐`). The grid draws only the rows it has content for, so the popup's height changes between categories and as a search narrows (accepted).
- **Tabs are glyphs**, in `Category::all()` order: `😀 👋 🐶 🍕 ⚽ 💡 ⭐ 🏁`. There is no `All` tab.
- **The mode is derived, never stored: browsing if and only if the query is empty.** A non-empty query searches every category, and no tab is active (the strip is drawn without its underline).

## Key map: arrows only, three zones (console and web)

Search (row 0), Tabs, Grid. The web mirrors the console exactly.

| Key | Search | Tabs | Grid |
|---|---|---|---|
| printable / `Backspace` | edit the query at the caret | edit the query (at its end) | edit the query (at its end) |
| `↑` | nothing (top) | to Search | top row: to Tabs; else up a row |
| `↓` | to Tabs | to Grid | down a row, clamps |
| `←` `→` | move the caret | previous/next category, **clears the query** | previous/next cell, **clamps at both ends** |
| `Home` `End` | caret to start/end | first/last category, clears the query | first/last cell |
| `PageUp` `PageDown` | scroll the grid a page | the same | the same |
| `Enter` | insert the selected cell and close | the same | the same |
| `Esc` | close | close | close |
| `Tab` / `Shift-Tab` | **nothing** | **nothing** | **nothing** |

- **`Tab`/`Shift-Tab` are inert** and must not fall through to anything else.
- **Passing through the tab row doesn't clear the query.** Only a deliberate `←`/`→`/`Home`/`End` on it changes the category, and only that clears the search: typing `heart` then `↓↓` walks into the results with the query intact.
- **Arriving on the tab row** lands on whatever `Tabs.selected_index` already held (Smileys at open); it is never reset.

## Mouse (2026-10-13)

- **A click on a cell inserts it and the picker stays open**, for several picks in a row. `Enter` inserts and closes, everywhere. `Esc` or the `[x]`/✕ closes.
- **Console:** a click maps through the renderer's own layout (`console_renderer::grid_cell_at`, `tab_at_column`). A tab click is a deliberate category pick: the query is cleared and the grid homed. The `[x]` is `PopupDefinition::with_close_button`. `handle_popup_mouse_highlight_start` declines a Grid field, or it swallows every grid click as a text highlight.
- **Web:** `insertEmoji(e, stayOpen)` inserts at the input's caret without focusing it, then returns focus to the search box.
- **Native GUI:** the picker is a real OS window (`windows::Kind::Emoji`, `ui/windows/emoji.rs`), opened for the view that asked, so a `/window`'s picks go into that window's input; asking again brings it forward and retargets it. Columns follow the window's width (`columns_for`). It is 420 wide with 32px cells, and `height()` is the chrome plus the rows the largest category (Smileys) needs, so no tab scrolls. `CHROME` is measured from a capture: a padding change in `render` must be mirrored there.

## Console glyphs: what's painted is not what's inserted

`unicode_width` answering 2 is not a promise that the terminal draws 2 columns: a terminal that ignores VS16 draws `❤️` in one, and one that can't compose a ZWJ sequence draws `❤️‍🔥` in four. Either way the row slides and its last cell lands on the popup's border.

- **The fix:** `emoji::console_glyph` strips VS16 and cuts at the first ZWJ (`❤️` → `❤`). Regional-indicator flag pairs pass through unchanged, since they take 2 columns either way. Every entry's console glyph measures 1 or 2 columns, and the renderer's per-cell padding (`emoji_cell_width`, every cell starting on a `CELL_STRIDE` boundary) depends on that.
- **`emoji_list_item` paints `console_glyph(entry.ch)` but keeps `id = entry.ch`**, so `Enter` inserts the real ❤️. That split must never converge.
- **`filter_emoji_console` is the same set as `filter_emoji`**: every emoji is reachable from console search.

## Traps

- **Matching is one rule in two languages:** `filter_emoji` (Rust) and `getFilteredEmoji` (app.js) are cross-checked. Global search is `filter_emoji(None, q)`; the "category or everything" choice (`if query.is_empty() { tab } else { None }`) lives in the callers on both sides. Don't move it into the filters.
- **The tab strip measures display columns, not chars.** A glyph tab is 1 char and 2 columns; counting `chars()` puts the `═` underline under the wrong tab (`compute_tab_window`, `render_tabs_field`).
- **The grid is drawn by two paths that must stay identical:** the ratatui path (`render_grid_field`) and the raw crossterm partial repaint (`render_popup_content_direct`'s Grid arm, on mouse-wheel scroll). If they differ, the highlight flickers and the grid shifts.
- **The highlight is the background.** Terminals draw emoji in their own colours, so `fg` on a selected cell is decorative. Focused: `button_selected_bg()`. Unfocused: `fg_dim()`, never `fg_accent()` (Blue in the Light theme, which collides with the focused colour). The highlight covers the glyph's 2 columns, not the whole stride.
- **`?` is a search character:** the generic popup help guard in main.rs excludes the emoji popup.
- **The search text:** the `EMOJI_FIELD_SEARCH` field's `value` is the one source of truth. `edit_buffer`/`edit_cursor` are a working copy that exists only while the search row has focus. `emoji_focus` is the only thing that moves focus (commit, select, `start_edit` if the target is Search); typing while focus is elsewhere appends to the field's value directly.
- **One refilter:** `refilter_emoji_console` (grid, title, `Tabs.active` in one pass) serves both console front ends and `open_emoji_popup`. It is pinned by `test_refilter_emoji_console_used_by_both_front_ends`.
- **Web focus:** DOM focus never leaves the search input while the picker is open, so its native caret keeps working. The zone is only `data-zone` on `#emoji-modal` (`emojiSetZone`), and the CSS keys every focused look off it. The command input's own `keydown` returns at once while `emojiPopupOpen`, and the nav dispatch doesn't call `elements.input.focus()` then.
- **Tests:** don't assert every tab glyph is an entry in its own category (🐶 isn't in the table; it has 🐕). Assert `console_glyph` width, and that the glyphs are distinct.
