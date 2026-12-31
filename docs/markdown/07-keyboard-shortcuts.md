# Keyboard Shortcuts

Clay's default keybindings follow TinyFugue (TF) 5.0's own defaults, with a
short, deliberate list of exceptions (`^Q`, `^R`, and a handful of Clay-only
extras — see the "Differences from TinyFugue" section of
`docs/markdown/06-tf-commands.md` and `docs/design/TINYFUGUE-COMPAT.md`). Every binding
below — including every chord — is stored in `~/.clay/keybindings.dat` and can
be freely rebound there or from the browser-based keybind editor
(`/keybind-editor`, once `/web` has a port and a password — see `/help web`;
the Settings of the web page and the GUIs open the same editor). A change in the editor takes effect at once;
**Save** keeps it, and **Cancel** (or closing the editor without saving) drops
every change made since it was opened or last saved and closes it. Rebind a
key to `UNBOUND` to remove a default without picking a replacement.

**Chords.** A chord is two or more keystrokes typed in quick succession that
together name one binding (`^X^R`, `Esc-^N`, `Esc-Left`). The moment a
keystroke could be the first half of a longer binding, Clay buffers it for up
to 500ms waiting for the next key; `^G` (the `bell` action, TF's own
chord/numeric-prefix cancel key) discards a buffered prefix immediately
without dispatching anything. If the window expires with nothing more typed,
the buffered prefix's own binding fires if it has one — a bare `Escape` with
nothing bound to it directly just rings the bell, the same as any other
unbound key.

**Key names.** `^X` = Ctrl+X; `Esc-x` = Escape then `x` (also written
`Alt-x`/`Meta-x`/`@x` — all four mean the same thing, and case is
significant: `Esc-j` and `Esc-J` are different bindings); `Ctrl-Up`/
`Shift-Tab`/`Alt-Down` = a real terminal modifier held with a named key (one
physical keystroke, distinct from `Esc-Up` which is Escape-then-Up as two
separate keystrokes). `keybindings.dat` and `/bind` also accept TinyFugue's
own raw spellings (`^[b`, `\033`, `\0x1B`, `\27`, raw terminal escape
sequences like `^[[1;5A`) — see `/help bind`.

## World Switching

| Key | Action |
|---|---|
| `Esc-Left` / `Alt-Left` | Previous connected world (TF SOCKETB) |
| `Esc-Right` / `Alt-Right` | Next connected world (TF SOCKETF) |
| `Esc-{` | Previous active world (Clay's unseen-first cycling) |
| `Esc-}` | Next active world (Clay's unseen-first cycling) |
| `Shift-Up` | Next world, cycling through all worlds (including disconnected) |
| `Shift-Down` | Previous world, cycling through all worlds |
| `Esc-w` | Switch to the world with activity, oldest first (held output, then unseen output); with none left, back to the last world you visited that is still connected — TinyFugue's `world-q.tf` ESC-w |
| `^A` then `Space` | Your shell worlds, in alphabetical order, then back to the world you started from ([Shell worlds](23-shell-worlds.md)). Nothing without a shell world. `^A` alone still goes to the start of the line |
| `^]` | Background all worlds (TF `/bg`) — a no-op in Clay's single-pane console, kept for scripting parity |
| `Shift-Tab` | Split output (`/split`): move the focus to the other pane — the one that gets what you type, the commands and the keys. Nothing when the output isn't split; in a shell world, Shift-Tab goes to the shell then |

`Alt-<key>` is a synonym for `Esc-<key>` on every named key, matching TF's own
`key_meta_<x>` = `key_esc_<x>` aliases. Which one your terminal actually sends
depends on its meta handling: "meta sends escape" produces the `Esc-` form, while
`modifyOtherKeys`-style terminals send a real Alt modifier — both now land on the
same action, so `Alt-Left`/`Alt-Right` switch worlds either way.

Two cycling styles, two key pairs. `Esc-Left`/`Esc-Right` are TF's own
SOCKETB/SOCKETF and step through *connected* worlds in list order.
`Esc-{`/`Esc-}` run Clay's `world_prev`/`world_next` — the
alphabetical-or-unseen-first behavior set by the "World Switching" setting in
`/setup`. TF binds all four to socket cycling; Clay gives the redundant pair
to its own cycling so neither style loses a default key. The
`world_previous`/`world_forward`/`recent_worlds` actions still have no default
key — bind them in `keybindings.dat` or the keybind editor.

While the output is split (`/split`), every switch key above steps over the world shown
in the other pane, so the two panes never end up on the same world by accident; only
`/world <name>` (or `/split <name>`) shows one world in both.

## Input Editing

| Key | Action |
|---|---|
| `Left` / `^B` | Cursor left |
| `Right` / `^F` | Cursor right |
| `Esc-b` / `Ctrl-Left` | Word left |
| `Esc-f` / `Ctrl-Right` | Word right |
| `^A` / `Home` | Jump to start of line |
| `^E` / `End` | Jump to end of line |
| `Up` / `Down` | Cursor up/down within a multi-row input; from its first row Up recalls the previous command, from its last row Down the next (TF's `kb_up_or_recallb`), in every interface |
| `Backspace` | Delete backward |
| `Delete` / `^D` | Delete forward |
| `^W` | Delete word backward |
| `Esc-d` | Delete word forward |
| `Esc-Backspace` / `Esc-^H` / `^X^?` | Delete word backward, punctuation-delimited |
| `^K` | Kill to end of line |
| `^U` | Kill to start of line (TF's real `^U`; Clay's older "clear whole line" is `clear_line`, TF's own `/dokey DLINE`, unbound by default) |
| `^T` | Transpose the two characters before the cursor |
| `^V` | Literal next (insert the next keystroke as a literal character) |
| `^Y` | Yank (paste the most recent kill-ring entry) |
| `Esc-c` / `Esc-l` / `Esc-u` | Capitalize / lowercase / uppercase word |
| `Esc-Space` | Collapse surrounding spaces to one |
| `Esc-m` (or `Esc-M`) | Scramble the letters inside every word on the input line, keeping the first and last letter of words of four letters or more (shorter words shuffle whole) and leaving punctuation, digits and a leading `/command` name in place (see below) |
| `Esc-=` | Goto matching bracket (`()[]{}`) |
| `Esc-.` / `Esc-_` | Insert the last word of the previous history entry |
| `Esc-^E` | Expand line (substitute `%var`/`$[...]`/`$(...)` in the input line in place — TF `kb_expand_line`) |
| `Esc-Tab` | Command completion (`Tab` itself keeps its own more-mode-priority paging behavior — see Output/Scrollback below) |
| `Alt-Up` / `Alt-Down` | Grow/shrink the input area (1-15 lines; saved as the Input height setting, as a drag of the input's top edge in the GUI and web client is) |
| `^Q` | Spell suggestions (Clay keeps this; TF's own `^Q` is literal-next, which Clay puts on `^V`) |

**Kill ring:** `^K`, `^U`, `^W`, `Esc-d`, and `Esc-Backspace` all push the
deleted text to the kill ring; `^Y` pastes the most recent entry.

**Scrambled words (`Esc-m`):** reorders the letters inside each word while keeping
the text readable, the way the well-known "jumbled letters" passages do.

- Words of **four letters or more** keep their **first and last letter** where they
  are, and only the middle is reordered. No letter is added or lost.
- Interior letters move, but never more than four places from where they started.
  Reading cost tracks how *far* a letter travels rather than whether it moved at
  all, so holding letters near home is what keeps a whole sentence readable instead
  of just a short word.
- **Two- and three-letter words are shuffled whole**, first and last letter
  included. Pinning both edges of a three-letter word leaves a single interior
  letter and so no possible rearrangement, which is why they would otherwise never
  change. A one-letter word has no second arrangement and never changes.
- **Capitalisation stays with the position, not the letter.** `The` becomes `Hte`,
  never `hTe`; `Bob` becomes `Obb`, never `obB`. A capital stranded mid-word reads
  as a glitch rather than as scrambled text.
- **Nothing that is not a letter moves.** A leading `"`, `'`, `:` or `;` say/emote
  prefix keeps its position, digits keep their value and order (`150` never becomes
  `105`), and punctuation stays put. A leading Clay `/command` name is skipped too.
  The line therefore stays sendable exactly as typed, with nothing to repair
  afterwards.

Bound on both `Esc-m` and `Esc-M`, so it works whether or not Shift is held.

It applies to the **whole input line**, unlike the word-at-cursor case transforms
(`Esc-c`/`Esc-l`/`Esc-u`), because the effect is a sentence-level one.

```
"everybody understands scrambled sentences perfectly well
"evreyodby undesrtadns scarbmled stenneces prefectly wlel

The dog ran to the inn at the top of the hill
Hte ogd anr ot hte nni ta eht opt fo hte hlil
```

## Numeric Prefix (kbnum)

TF's `%kbnum` (tf-help `#kbnum`): build up a repeat count or motion magnitude
one digit at a time before an action, the way a shell `readline` numeric
argument works.

| Key | Action |
|---|---|
| `Esc-0` … `Esc-9` | Add a digit to the pending numeric prefix |
| `Esc--` | Start (or negate) the pending numeric prefix |

The prefix shows as `[N]` next to the world name in the separator bar while
it's pending. It is consumed by cursor/word movement, delete, transpose,
capitalize/lowercase/uppercase word, history navigation, `recall_begin`/
`recall_end`, page/half-page/line scrolling, and world-socket cycling; a
negative prefix reverses the action's direction. `%kbnum` is cleared
automatically after the next action that isn't itself a digit or `Esc--`,
and by `^G`. The magnitude is clamped to TF's own documented `max_kbnum`
default of 999.

## Insert Mode

| Key | Action |
|---|---|
| `Insert` / `Esc-v` | Toggle insert/overwrite mode |

TF's own `Insert`/`Esc-v` toggle (`%insert`). While overwrite is active,
typing a character replaces the one under the cursor instead of pushing it
right (typing at the end of the line still appends, since there's nothing to
overwrite). Mirrored the same way in the web/GUI client.

## History

| Key | Action |
|---|---|
| `^P` / `Ctrl-Up` | Previous history entry |
| `^N` / `Ctrl-Down` | Next history entry |
| `Esc-p` | Search history backward (entries starting with the current input) |
| `Esc-n` | Search history forward (continues a backward search) |
| `Ctrl-Home` / `Esc-<` | Jump to the oldest history entry (TF RECALLBEG) |
| `Ctrl-End` / `Esc->` | Jump to the newest history entry (TF RECALLEND) |

`Ctrl-Up`/`Ctrl-Down` recall history under the TF-parity defaults — they used
to switch worlds; see "World Switching" above and `docs/design/TINYFUGUE-COMPAT.md` for
the full list of changed defaults.

## Output / Scrollback

| Key | Action |
|---|---|
| `PageUp` | Scroll back (enables more-mode pause) |
| `PageDown` | Scroll forward (unpauses at the bottom) |
| `Alt-PageUp` / `Esc-PageUp` | Scroll back half a page |
| `Alt-PageDown` / `Esc-PageDown` | Scroll forward half a page, or release half a screenful of pending output |
| `Tab` | Pages like `PageDown`: scrolled back, it scrolls down a page; at the bottom, it releases one screenful of pending output when paused. Command completion when the input starts with `/` |
| `Esc-j` | Jump to end, release all pending output |
| `Esc-J` | Selective flush: keep highlighted pending lines, discard the rest |
| `Esc-h` | Half-page scroll forward, or release half a screenful of pending output |
| `Esc-^N` | Scroll forward one line (TF LINE) |
| `Esc-^P` | Scroll back one line (TF LINEBACK) |
| `Esc-^L` | Clear the view (TF CLEAR): the output goes blank and new text appears below the blank; scrolling back still shows the old text, and the blank goes when you switch worlds |
| `^S` | Pause the current world so new output queues as pending (TF PAUSE) |
| `Ctrl-PageDown` | Same as `Esc-j` |
| `Esc-L` | Toggle the F4 filter popup between no limit and the last limit applied |
| `^X[` / `^X]` | Half-page back / half-page forward (TF's own `^X` prefix map) |
| `^X{` / `^X}` | Page back / page forward |
| `F4` | Open Find: show only the matching lines |

## General

| Key | Action |
|---|---|
| `F1` | Help |
| `F2` | Toggle MUD tag display (channel tags, timestamps and gagged lines; never what you typed, which only `/recall -i` shows) |
| `F5` | Open Find with **Jump to** on: the newest match is shown in the middle of the output, Enter steps to older ones, and you can scroll back and forward from there |
| `F8` | Toggle action-pattern highlighting |
| `F9` | Toggle GMCP media audio |
| `Esc-e` | Open the emoji picker |
| `^G` | Bell — also cancels a buffered chord or a pending numeric prefix |
| `^L` | Redraw the screen, keeping only server output (drops client-generated lines). Unchanged from earlier Clay releases. TF's plain repaint is the separate `refresh_line` action, unbound by default |
| `^R` / `^X^R` | Hot reload (same as `/reload`). Clay keeps this on `^R`; TF's own `^R` is "refresh line", available as the unbound `refresh_line` action or `/dokey REFRESH` |
| `^X^V` | Show version (same as `/version`) |
| `^Z` | Suspend (resume with `fg` in your shell) |
| `^+` / `^-` / `^0` | Zoom the native GUI's window (`--gui`), as xfce4-terminal does: the text and the window grow or shrink together, 20% a step and seven steps each way; a window that would outgrow its monitor becomes the size of the screen instead (the whole usable area, frame included), and further steps do nothing; `^0` returns to 1:1 and the window's original size and place. The zoom is that window's alone and never saved. In the Android app the same keys (and `Ctrl+=`) size the text of the output and the input line by the same steps, full screen or in a window, never the bars, the buttons or dialogs; nothing is saved and the font size setting stays as it is, so `^0` returns to it. The console has no window, and in a browser these keys stay the browser's own page zoom |
| `Ctrl-C` (twice within 15 seconds) | Quit |
| `Enter` | Send the current input line |

## Popup Controls (All Popups)

| Key | Action |
|---|---|
| `Up` / `Down` | Navigate between fields |
| `Tab` / `Shift-Tab` | Cycle through buttons only |
| `Left` / `Right` | Navigate between buttons; change select/toggle values |
| `Enter` | Edit text field / toggle option / activate button |
| `Space` | Toggle boolean / cycle options |
| `Esc` | Close popup or cancel text edit |

**Button shortcuts:** the highlighted letter in a button's label (e.g.
**S**ave, **C**ancel, **D**elete) activates it directly, without needing to
tab to it first.

## Find Popup (F4, F5)

One popup with a text field and a **Jump to** toggle. With it off (`F4`) only the lines that
match are shown; with it on (`F5`) the output stays whole and goes to a matching line. While
the popup is open the other key flips the toggle and keeps what you typed. `*` stands for
any text and `?` for one character.

On a shell world the popup is hidden, so the keys go to the shell; it comes back, with your
text, when you go to another world.

| Key | Action |
|---|---|
| Type text | Show the matching lines, or jump to the newest one |
| `Tab` (console) | Flip **Jump to**; a click on it does too, in every interface |
| `Enter` | Jump to on: the next older match |
| `Up` / `Down` (console) | Jump to on: an older / a newer match |
| `PageUp` / `PageDown` (console) | Jump to off: scroll through the matching lines |
| `Backspace` / `Delete` | Edit the text |
| `Left` / `Right` | Move cursor in the text |
| `Home` / `End` | Go to the start/end of the text |
| `Esc`, or the key of the mode you are in | Close Find and go back to the normal view |

## Help Popup (F1)

| Key | Action |
|---|---|
| `Up` / `Down` | Scroll one line |
| `PageUp` / `PageDown` | Scroll multiple lines |
| `O` | Highlight the Ok button |
| `Enter` / `Esc` | Close popup |

## World Selector (/worlds)

| Key | Action |
|---|---|
| `Up` / `Down` | Navigate the world list |
| `Enter` | Connect to the selected world / activate the focused button |
| `Tab` / `Shift-Tab` | Cycle: filter field → Add → Edit → Delete → Cancel → Connect |
| `A` | Add a new world |
| `E` | Edit the selected world |
| `D` | Delete the selected world |
| `O` | Connect to the selected world |
| `C` | Cancel/close |
| `F` | Focus the filter field |
| `Esc` | Close popup |

## Actions List (/actions)

| Key | Action |
|---|---|
| `Up` / `Down` | Navigate the action list |
| `Space` | Toggle enable/disable on the selected action |
| `Enter` | Edit the selected action |
| `Tab` | Cycle between the filter field, list, and buttons |
| `A` | Add a new action |
| `E` | Edit the selected action |
| `D` | Delete the selected action |
| `O` | Ok (close) |
| `F` or `/` | Focus the filter field |
| `Esc` | Close popup |

## Emoji Picker (Esc-e)

Three zones, top to bottom: the search box, the category tab strip (one glyph per
category), and the emoji grid. Navigation is arrow keys only — there is no `Tab`
cycling and no help button; the highlighted cell and the `Emoji — <Category>` title
are the only affordances.

| Key | Search | Tabs | Grid |
|---|---|---|---|
| Type text / `Backspace` | Edit the query at the caret | Edit the query (appends/erases at the end) | Edit the query (appends/erases at the end) |
| `Up` | (already at the top) | Move to Search | Top row moves to Tabs; otherwise up a row |
| `Down` | Move to Tabs | Move to Grid | Down a row (clamps at the bottom) |
| `Left` / `Right` | Move the caret | Previous/next category — **clears the search** | Previous/next cell (clamps at both ends) |
| `Home` / `End` | Caret to start/end | First/last category — **clears the search** | First/last cell |
| `PageUp` / `PageDown` | Scroll the grid a page | Scroll the grid a page | Scroll the grid a page |
| `Enter` | Insert the selected emoji and close | Insert the selected emoji and close | Insert the selected emoji and close |
| `Esc` | Close the popup | Close the popup | Close the popup |
| `Tab` / `Shift-Tab` | Does nothing | Does nothing | Does nothing |

Typing always edits the search box, no matter which zone has focus, and a non-empty
query searches every category at once regardless of the active tab. Merely moving
through the tab strip with `Up`/`Down` does not change or clear the search — only a
deliberate `Left`/`Right`/`Home`/`End` *on* the tab row switches category, and that's
the only thing that clears it.

**With the mouse** (console, web, GUI alike): clicking an emoji puts it in the input
and leaves the picker open, so several can be picked in a row; clicking a tab switches
category (clearing the search, like `Left`/`Right` on the tab row); the `[x]` in the
top-right corner (the ✕ on web and GUI) closes it, as `Esc` does. `Enter` still inserts
the highlighted emoji and closes. The native GUI opens the picker in a window of its
own, like Settings and Help, so it can sit beside the main window while you type.

## Confirmation Dialogs

| Key | Action |
|---|---|
| `Left` / `Right` / `Up` / `Down` / `Tab` | Toggle between Yes/No |
| `Y` | Select Yes |
| `N` | Select No |
| `Enter` | Confirm the current selection |
| `Esc` | Cancel and close |

## Mouse (Console)

The console takes the mouse only while a popup is open or a shell world is on screen.
Everywhere else the terminal keeps it, so its own select, copy and paste work over the
output. In a popup or a shell world, most terminals still select text while you hold Shift
(Option in iTerm2, Fn in macOS Terminal).

- Click popup buttons and fields to interact
- Click list items to select them
- Scroll wheel to scroll lists and scrollable content in popups (and the emoji grid), and to
  move through the fields of a popup like `/setup` or the world editor
- Click and drag to highlight lines in scrollable content
- The emoji picker: click an emoji to insert it (the picker stays open), a tab to switch
  category, and the `[x]` in its top-right corner to close it
- In a shell world, clicks, drags and the wheel go to a program that asked for the mouse
  (like `vi` or `tmux`)

Resizing the input area by dragging is in the GUI and the web client only (the line above
the input); in the console use `Alt-Up` / `Alt-Down`.

---

## Appendix: Every Default Binding

The complete, definitive list — every entry `KeyBindings::defaults()`
(`src/keybindings.rs`) produces, sorted by key name. `cargo test
test_docs_key_table_matches_defaults` parses this exact table out of this
file and asserts it matches the code's own `PINNED_DEFAULTS` table in both
directions, so this appendix and the code cannot silently drift apart — if
you change a default, update both.

<!-- BEGIN DEFAULT KEY TABLE -->
| Key | Action id |
|---|---|
| `Alt-Backspace` | `delete_word_backward_punct` |
| `Alt-Down` | `input_shrink` |
| `Alt-Left` | `world_socket_prev` |
| `Alt-PageDown` | `scroll_half_page` |
| `Alt-PageUp` | `scroll_half_page_back` |
| `Alt-Right` | `world_socket_next` |
| `Alt-Space` | `collapse_spaces` |
| `Alt-Tab` | `completion` |
| `Alt-Up` | `input_grow` |
| `Backspace` | `delete_backward` |
| `Ctrl-Down` | `history_next` |
| `Ctrl-End` | `recall_end` |
| `Ctrl-Home` | `recall_begin` |
| `Ctrl-Left` | `cursor_word_left` |
| `Ctrl-PageDown` | `flush_output` |
| `Ctrl-Right` | `cursor_word_right` |
| `Ctrl-Up` | `history_prev` |
| `Delete` | `delete_forward` |
| `Down` | `cursor_down` |
| `End` | `cursor_end` |
| `Esc--` | `kbnum_negative` |
| `Esc-.` | `insert_last_arg` |
| `Esc-0` | `kbnum_0` |
| `Esc-1` | `kbnum_1` |
| `Esc-2` | `kbnum_2` |
| `Esc-3` | `kbnum_3` |
| `Esc-4` | `kbnum_4` |
| `Esc-5` | `kbnum_5` |
| `Esc-6` | `kbnum_6` |
| `Esc-7` | `kbnum_7` |
| `Esc-8` | `kbnum_8` |
| `Esc-9` | `kbnum_9` |
| `Esc-<` | `recall_begin` |
| `Esc-=` | `goto_matching_bracket` |
| `Esc->` | `recall_end` |
| `Esc-Backspace` | `delete_word_backward_punct` |
| `Esc-J` | `selective_flush` |
| `Esc-L` | `toggle_limit` |
| `Esc-Left` | `world_socket_prev` |
| `Esc-M` | `scramble_words` |
| `Esc-PageDown` | `scroll_half_page` |
| `Esc-PageUp` | `scroll_half_page_back` |
| `Esc-Right` | `world_socket_next` |
| `Esc-Space` | `collapse_spaces` |
| `Esc-Tab` | `completion` |
| `Esc-^E` | `expand_line` |
| `Esc-^H` | `delete_word_backward_punct` |
| `Esc-^L` | `clear_screen` |
| `Esc-^N` | `scroll_line_forward` |
| `Esc-^P` | `scroll_line_back` |
| `Esc-_` | `insert_last_arg` |
| `Esc-b` | `cursor_word_left` |
| `Esc-c` | `capitalize_word` |
| `Esc-d` | `delete_word_forward` |
| `Esc-e` | `emoji_picker` |
| `Esc-f` | `cursor_word_right` |
| `Esc-h` | `scroll_half_page` |
| `Esc-j` | `flush_output` |
| `Esc-k` | `link_mode` |
| `Esc-l` | `lowercase_word` |
| `Esc-m` | `scramble_words` |
| `Esc-n` | `history_search_forward` |
| `Esc-p` | `history_search_backward` |
| `Esc-u` | `uppercase_word` |
| `Esc-v` | `toggle_insert` |
| `Esc-w` | `world_activity` |
| `Esc-{` | `world_prev` |
| `Esc-}` | `world_next` |
| `F1` | `help` |
| `F2` | `toggle_tags` |
| `F4` | `filter_popup` |
| `F5` | `search_popup` |
| `F8` | `toggle_action_highlight` |
| `F9` | `toggle_gmcp_media` |
| `Home` | `cursor_home` |
| `Insert` | `toggle_insert` |
| `Left` | `cursor_left` |
| `PageDown` | `scroll_page_down` |
| `PageUp` | `scroll_page_up` |
| `Right` | `cursor_right` |
| `Shift-Down` | `world_all_prev` |
| `Shift-Tab` | `split_focus` |
| `Shift-Up` | `world_all_next` |
| `Tab` | `tab_key` |
| `Up` | `cursor_up` |
| `^+` | `zoom_in` |
| `^-` | `zoom_out` |
| `^0` | `zoom_reset` |
| `^A` | `cursor_home` |
| `^ASpace` | `world_shell` |
| `^B` | `cursor_left` |
| `^D` | `delete_forward` |
| `^E` | `cursor_end` |
| `^F` | `cursor_right` |
| `^G` | `bell` |
| `^K` | `kill_to_end` |
| `^L` | `redraw` |
| `^N` | `history_next` |
| `^P` | `history_prev` |
| `^Q` | `spell_check` |
| `^R` | `reload` |
| `^S` | `pause_output` |
| `^T` | `transpose_chars` |
| `^U` | `kill_to_start` |
| `^V` | `literal_next` |
| `^W` | `delete_word_backward` |
| `^X[` | `scroll_half_page_back` |
| `^X]` | `scroll_half_page` |
| `^X^?` | `delete_word_backward_punct` |
| `^X^R` | `reload` |
| `^X^V` | `show_version` |
| `^X{` | `scroll_page_back` |
| `^X}` | `scroll_page_down` |
| `^Y` | `yank` |
| `^Z` | `suspend` |
| `^]` | `bg_all_worlds` |
<!-- END DEFAULT KEY TABLE -->

\newpage
