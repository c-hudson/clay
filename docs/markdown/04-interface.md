# Interface Overview

## Screen Layout

Clay's terminal interface is divided into three main areas, stacked vertically, plus an
optional status line that appears once a world starts reporting data (see **Status Display**
below):

1. **Output Area** - Takes most of the screen, displays MUD text
2. **Status Line** *(only once a world has data)* - Single line of MUD-reported stats, sits
   directly above the separator bar
3. **Separator Bar** - Single line with status information
4. **Input Area** - Bottom section for typing commands (1-15 lines)

Example separator bar format (with Settings > Show Clock on; it is off by default):

    __________ ● HeartOfGold     (Activity: 2)              14:30
    [status]   [world name]      [activity]                 [time]

When paused or scrolled back:

    More: 1234 ● HeartOfGold     (Activity: 2)              14:30
    Hist:  500 ● HeartOfGold     (Activity: 2)              14:30

### Output Area

The output area displays text from the MUD server:

- **ANSI color support**: Full 256-color and 24-bit true color
- **Unlimited scrollback**: Output is stored in memory (grows with available RAM)
- **Word wrapping**: Long lines wrap intelligently, preserving ANSI codes
- **MUD tags**: Optional display of channel tags and timestamps (toggle with F2)
- **Size while resizing**: in the GUI, the web page and the Android app, a small box in
  the middle of the window shows the output's size in characters while you resize the
  window - `80x24` is 80 columns by 24 rows - and goes away a second after you stop. It
  is the output area alone (not the input area, the bars, the tabs or the icon bar): the
  size Clay wraps and pages the output by, and the size a shell world's terminal gets.
  While the output is split it is still the whole output area's, as if it weren't split,
  not one pane's. Moving the window doesn't show it, nor
  does the native GUI's own zoom (`Ctrl+plus`/`Ctrl+minus`) or a browser's page zoom, and
  on a phone or tablet the on-screen keyboard opening doesn't either (turning the device
  does). The console has none: a terminal's size is its window manager's to show, as
  xfce4 does for xfce4-terminal

### Separator Bar

The separator bar contains several indicators. Its gaps are spaces on the status bar
colour, or underscores with Settings > Separator Style set to TinyFugue (see **Settings**):

| Position | Component | Description |
|----------|-----------|-------------|
| Left (10 chars) | Status | `More: XXXX` when paused, `Hist: XXXX` when scrolled, underscores otherwise |
| After status | Connection | A ball (●) and the world's name: green when connected, amber while Clay is reconnecting, red when disconnected. Shown once the world has connected, or while it is connecting |
| After the name | Pending | `(Pending)` in red while a connect attempt is still trying (the GUI, the web page and the Android app show a red **Pending** tag) |
| Center | Activity | `(Activity: X)` count of worlds with unseen output |
| Right, before the time | Notes | 📝 when the current world has notes (`/note`), once it has connected (like its name) |
| Right | Time | The clock, when Settings > Show Clock asks for one: On is Clay's 12-hour H:MM (or TF's `%clock_format`, once a script sets one), Custom your own `date` format (see **Settings**). Off, the default, shows none |

**Status indicator formatting:**
- Numbers up to 9999 shown as-is
- 10000+ formatted as "10K", "999K"
- 1000000+ shown as "Alot"

### Arranging the Separator Bar

The Theme Editor (Settings > Theme) has a **Separator Bar** section: press **Separator Bar**
at the top of its left side. It shows the bar as chips, and under it a list of the items you
can add. It is in the GUI and on the web page.

First choose whose bar to arrange, from the list beside the title:

| Choice | Whose bar it is |
|--------|-----------------|
| GUI | The GUI's, on every computer |
| Phone | A phone's, in the Android app and in a phone's browser. It has two lines |
| Tablet / Web | A tablet's, and the web page's in a computer's browser |
| Console | The console's, attached consoles included |

- **Add an item**: highlight it in the list and press **Add**, or double-click it. It goes on
  the end of the bar (of line 2, on a phone) and leaves the list.
- **Move one**: drag its chip along the bar, or to a phone's other line. A line shows where it
  will land.
- **Take one off**: press the × on its chip, or drag it off the bar. It is in the list again.
- **Change one**: click its chip. A text's words and a vital's name can be typed over.
- **With the keyboard**: `Tab` to the list, choose with `Up` and `Down`, and press `Enter` to
  add. On a chip, `Left` and `Right` move it and `Delete` removes it. `Esc` cancels a drag.

Nothing changes until **Save**, which saves and closes the editor (a browser page Clay can't
close says so instead). **Reset** drops what you haven't saved, and **Default** brings
back Clay's own.

| Item | What it shows | In the console |
|------|---------------|----------------|
| Menu, Name (the world's), Pending, More (or History), Activity, Paused, Notes, Font, Scrollback, Clock | Clay's usual bar | All but the menu, font slider and scrollback |
| Page Up, Page Down, Next World, Previous World | The phone's buttons; only its bar has them | No |
| Vital | One value the game sends (GMCP or MSDP), as a small gauge, or as a number if it has no maximum. Each value is in the list by name | `HP 80/100` |
| Room | The room's name and exits, in a world with a map | Yes |
| Uptime | How long this world has been connected | `up 2h14m` |
| Idle | How long since the game last sent anything, from one minute | `idle 3m` |
| Lights | TLS, LOG and TAG, each only while the connection is encrypted, the world is logged or tags are shown (`F2`) | `[tls] [log] [tag]` |
| Menu: Find, and the rest | A button for one item of the main menu. Each is in the list by name | No |
| Action | A button that runs one of your actions, as its icon bar button does. Each action is in the list by name | No |
| Text | Your own words, with variables: `Zone: %{zone}` shows what `/set zone` last set, `%{zone-none}` shows `none` until it is set | Yes |
| Spacer, Divider | A gap that takes the space left over, and a thin line | Yes |

- An item with nothing to say, such as a vital the game hasn't sent, takes no room.
- A text only reads variables. It never runs a command, so `$[...]` and `$(...)` stay as typed.
- The menu can be moved but not taken off (the console has none).
- Texts, spacers and dividers stay in the list, since a bar can have several.
- A tablet's row of buttons under the bar stays as it is.
- Putting the clock on the bar while Settings > Show Clock is Off turns Show Clock on when you
  save.
- A script's own TinyFugue status line shows in place of the bar.

### Moving the Tabs and the Icon Bar

In the GUI, the web page and the Android app, the world tabs and the icon bar can be dragged
to another edge of the window: Top, Bottom, Left or Right.

- **With a mouse**, press anywhere on the bar (on a tab or an icon too) and move it. A press
  that doesn't move is still a click.
- **With a finger**, hold the bar still for half a second, then drag it. A quick swipe still
  scrolls the tabs.

While you drag, a band along the edge under the pointer shows where the bar will go
("Tabs: Left"). Let go there to move it; let go in the middle of the window, or press `Esc`,
and it stays where it was. The new place is saved as that interface's own Tabs or Icon Bar
setting (Settings > General), exactly as if you had picked it there, so it comes back on the
next start. A Settings window that is open at the time shows the new place, unless you had
already changed that choice in it. Hiding a bar (None) is done in Settings. A Clay server
older than the per-interface places offers only what its own Settings offered: the tabs at
the top or the bottom, the icon bar at the top.

### Input Area

The input area is where you type commands:

- **Prompt display**: Server prompts (detected via telnet GA/EOR, or by timing on MUD - Timed Prompt worlds) shown in cyan
- **Multi-line support**: Resize with `Alt+Up/Down` (1-15 lines). In the GUI and the web client you can also drag the line above the input up or down with the mouse. On a phone or tablet, and in the Android app, slide the separator bar itself up or down with a finger; a tap on its world name or indicators still works as a tap. The console has no drag, only the keys. A right-click anywhere in the input area, the lines already sent above the one being typed included, opens a Cut, Copy, Translate, Paste and Select All menu for the input: in the GUI, the web page and the Android app with a mouse. On the typed line itself, the web page and the Android app show the browser's own menu, with its spelling suggestions; a browser may ask once before Clay's Paste can read the clipboard. Either way the height is kept (it is that interface's Input height setting: the console, phones, tablets and desktop clients each have their own) and comes back on the next start and after `/reload`
- **Lines sent stay on screen**: as in TinyFugue, a line you send stays in the input area (its text alone; the prompt belongs to the line you are typing, which shows the current world's), and the next one starts on the row below. Once the area is full, the oldest row scrolls off the top, and the line being typed takes the rows it needs from them. A line typed at a password prompt leaves an empty row. `Ctrl+L` (Redraw) clears them. Turn **Clear Input on Send** on in Settings (TF's `/cleardone on`) to have Enter clear the input instead. On a phone the input always clears
- **One input area everywhere**: the console, the GUIs, the web page, the Android app and an SSH console attached to one Clay share their input area through it. A line sent from any of them appears above the line being typed in all the others, and joins every one's history, so Up recalls a line typed somewhere else. An interface that connects starts with the lines and history the others have. What you are typing in one is never touched by another. A line typed at a password prompt is never passed on (an empty row, nothing in history); `Ctrl+L` clears only the interface it is pressed in.
- **Cursor**: Standard text cursor with left/right movement
- **Spell checking**: Misspelled words highlighted in red

### Split Output

`/split` splits the output area in two, one above the other, so you can watch two worlds
at once. It works the same in every interface: the console, the SSH console, the GUI, the
web page and the Android app.

    Rome: the forum is busy today...
    __________ ● Rome________________________________________________
    You are standing in the HeartOfGold's galley...
    __________ ● HeartOfGold     (Activity: 2)                   14:30
    > _

- **`/split`** opens a pane above the output. The world you are in stays in the bottom
  pane and keeps the focus; the new top pane shows the next world in order (the next
  connected one alphabetically, else the next of all worlds). **`/split <world>`** shows
  that world instead (an unknown name is an error); while already split, it puts that
  world in the pane without the focus.
- **`/unsplit`** closes the pane that does *not* have the focus. In the GUI, the web page
  and the Android app, so does the **×** at the right end of the bar between the panes. The
  console has no ×.
- Neither command connects or disconnects anything.
- **The focus** is the pane that gets what you type, your commands and your keys: `/world
  X` switches the focused pane, Page Up scrolls it. Move it with **Shift+Tab** in every
  interface, or, in the GUI, the web page and the Android app, by clicking (tapping) the
  other pane, as long as the click doesn't select text or follow a link.
- **The bars.** The bar between the panes belongs to the top pane and shows its world's
  name and connection ball, and its own `More` or `Hist` count, just as the bottom bar
  does for its pane: `More` while the top world is paused with lines held, `Hist` while
  the top pane is scrolled back. Clicking that count in the GUI or the web page releases a
  screenful of the top pane. The usual bar under the bottom pane belongs to the bottom one,
  with everything it always shows; its activity count leaves out both worlds on screen. The
  focused pane's bar keeps the bar colour, the other one turns grey.
- **The panes' size.** `/split -n <lines>` makes the top pane that many lines high, in
  every interface: it splits the output if it isn't split, and only resizes it if it is.
  `/split +<lines>` and `/split -<lines>` make the top pane that many lines higher or
  lower than it is now; they only resize a split that is open.
  In the GUI and the web page (the Android app too) you can also drag the bar between the
  panes up or down, a line at a time, with a finger on a touch screen. Each pane keeps at
  least one line. A press on the bar also gives its pane the focus; it becomes a drag only
  once it moves a little, so a tap doesn't resize. The size is that
  program's own (each console, GUI window and browser page has its own); the next
  `/split` opens at it again, and it survives `/reload`. Until you set one, the panes are
  half and half.
- **Both panes stay live.** Each takes its world's output under the usual rules: more-mode
  pauses each at its own height, ▶ marks what arrived unseen, and neither counts as activity
  while it is on screen.
- **The switch keys** (`Esc-{`, `Esc-}`, `Esc-w`, `Esc-Left`/`Right` and the rest) skip the
  world in the other pane, so the two never show the same world by accident. `/world X`
  (or `/split X`) may show one world in both: in the GUI and the web page each pane then
  scrolls on its own; in the console the pane without the focus keeps showing the newest
  lines while the focused one is scrolled back.
- A split survives `/reload` and `/update`, and a GUI restart. Deleting a world shown in a
  pane closes the split.

## Status Display

Above the separator bar, Clay can show a single line summarizing the current world's GMCP
`Char.*` and MSDP data — HP/mana-style vitals and whatever else the MUD reports. `/stats`
(see the **Commands** chapter) shows the same data in full; the web interface, the native
WebView GUI, and the Android app show it as a collapsible panel instead (see the **Web
Interface** chapter).

- **Appears with data.** The line appears the moment the world's first stat arrives and
  disappears again on disconnect. A world that never sends anything relevant — most MOO and
  MUSH servers, which generally implement neither GMCP `Char.*` nor MSDP — simply never shows
  a status line. That is correct behavior, not a fault.
- **Two switches hide it.** **Status Line** in `/setup` (Status Panel in the GUIs' and the
  web page's Settings) hides it for every world, in every interface. **Status Line** in a
  world's editor (Status Panel in the GUIs' Edit World) hides it for that world, in every
  interface; `/stats hide` and `/stats show` set the same switch for the current world, and
  so does the × on the GUIs' panel. It shows only while both are on, and `/stats` lists the
  data either way.
- **Fixed height once shown.** The line goes from 0 to 1 row exactly once per connection and
  stays 1 row for the rest of it, even as individual fields come and go — a MUD dropping or
  adding a stat mid-session never resizes the output area or disturbs scroll position.
- **As many entries fit.** A value paired with its maximum by name (e.g. `hp`/`maxhp`) shows
  as `key current/maximum`; anything else shows as `key value`. Entries are packed left to
  right until the line runs out of width, with a trailing `+N more` when some don't fit —
  `/stats` lists everything regardless of width.
- **Field names are exactly what the MUD sends**, with no reformatting — there is no fixed
  schema, so Clay pairs a value with its maximum by name shape rather than by a lookup table
  of known field names. This is also why an unrecognized field is never hidden: it just shows
  as a plain `key value` entry.

## More-Mode Pausing

When a lot of output arrives at once, Clay pauses to let you read. The separator bar displays `More: XXXX` (where XXXX is the number of pending lines) in red, indicating that output is being held back. This prevents fast-scrolling text from flying past before you can read it.

**Trigger conditions:**
- Automatic: After (screen height - 2) lines of output without user input
- Manual: When you scroll up with PageUp

**Controls when paused:**
- `Tab` - Release one screenful of pending lines
- `PageDown` - Release all pending and scroll to bottom
- `Escape` then `j` - Jump to end, release all pending
- `Enter` - Sends your command but does NOT release pending lines

**Pending line counter:**
- Shows `More: XXXX` in the separator bar
- Counts lines waiting to be displayed

**Several interfaces at once.** Each interface pauses at its own screen's height, but
output you have read on one counts as read on all of them. Page through a world on the
phone, a GUI or the console, or switch to it and see it all on one screen, and every other
interface shows that world down to the same line, with no `More` for what you've read.
Output that only scrolls by on a screen you're watching, without a switch or a page,
doesn't count: Clay can't tell whether anyone is looking at a console left running.

## Scrollback Navigation

Use PageUp/PageDown to scroll through output history:

- **PageUp**: Scroll back in history (enables more-pause mode)
- **PageDown**: Scroll forward (unpauses if you reach the bottom)
- **Escape+j**: Jump to the bottom and release all pending

When scrolled back, the separator shows `Hist: XXXX` indicating lines from bottom.

With Archiver on (World Output, or World Output and Input), PageUp at the top of what's in memory goes on into the
archive (`scrollback.db`), 500 lines at a time; archived lines are marked 🛢️.

A GUI, a browser, the Android app or a console attached to another Clay scrolls back the
same way. When it connects it downloads only the newest lines (the **Remote Lines**
setting's worth), never the archive. While that download runs, the GUIs, the browser page
and the app show **Scrollback N%** on the status bar: how much of what it is fetching has
arrived, in steps of ten. Lines it already holds (from before a reconnect, or its cache) are
not counted, and the badge goes as soon as nothing is left to fetch. Scrolling or paging up past the oldest line it holds
(the mouse wheel, a drag, PageUp) asks the server for more, 500 lines at a time: first the
rest of the server's memory, then its archive. Each batch is asked for only when you reach
it. A browser page or the app keeps 5000 lines on the page at once; going further back
drops the newest from the page, and they come back as you scroll down again.

In the GUIs (`--gui` and `--web-gui`) and in a desktop browser, the output also has a
scroll bar along its right edge. Drag its thumb to move through the scrollback, or click
the bar beside the thumb to jump there (in Firefox a click there moves one page instead).
Dragging up pauses output just as PageUp does, and dragging back to the bottom follows new
output again. The thumb takes the theme's muted text colour and brightens under the mouse.
The bar covers what the GUI holds, and grows as scrolling back fetches more. Phones and
tablets keep the platform's own scroll bar.

## Themes

Clay supports light and dark themes for both console and GUI:

**Console themes** (set in `/setup`):
- Dark (default): Light text on dark background
- Light: Dark text on light background

**GUI themes** (set in `/setup`; the web and GUI share them):
- Dark (default): slate blues built from the separator bar's colour, with a warm orange accent and high-contrast text. On a phone (the web page's phone layout and the Android app), the buttons and font slider in the row under the separator bar, and the input area's background and the line above it, are a neutral grey instead.
- Light: a warm off-white interface with charcoal text and a terracotta accent

These were called Dark - New and Light - New until they replaced the first Dark and Light.
Clay converts your settings and `theme.dat` the first time it starts: colours you changed in
Dark - New or Light - New come along, and a first Dark or Light you had changed is kept as a
custom theme called `dark-old` or `light-old`.

Each is a `[theme:name]` section in `~/.clay/theme.dat` (`dark`, `light`) and can be edited in the theme editor.

The desktop GUI, the web page and the Android app draw the same chrome from whichever
theme is chosen: settings grouped in rounded cards, a sidebar of icon-and-label tiles
(icons only on a phone), the accent colour on the primary buttons and switches, world
tabs sitting on the ribbon with the current one raised, and the input bar on the surface
colour under a thin line. Whether a theme counts as light is decided from its background
colour, not its name, so a custom light theme gets the light treatment too. The theme,
keybind and action editor pages follow the theme as well.

## Translating Text

Highlight some text, right-click it and choose **Translate**: a popup shows it in English. **Copy** puts the English on the clipboard, and **Ok** closes the popup (so do `Enter` and `Esc`).

- **GUI**: in the right-click menu of the output and of the input area.
- **Web page**: right-click the highlighted output. Anywhere else the browser's own menu opens, as before. On a phone or tablet a Translate button appears beside the highlighted text.
- **Android app**: long-press the text, then choose **Clay Translate** in the bar with Copy. A plain Translate beside it is Google's, not Clay's.
- **Console**: not available, because the terminal does the highlighting. `/translate <lang> <text>` translates text you type, in every interface.

The highlighted text is sent to the service `/translate` uses (MyMemory) when you choose Translate, and not before. It is free, with a small daily limit, so highlight up to 3,000 characters at a time (fewer in alphabets other than the Latin one). Text that is already in English is reported as such.

## Sharing a Picture

A picture can go into what you type as a link: Clay uploads it to a free picture host and
puts the link into the input line at the cursor. Text already in the line stays as it is
(a space is added where the link would touch a word), and the cursor is left at the start
of the link.

- **Console and remote console**: drag the picture onto the terminal. The terminal hands
  Clay the file's path, so Clay asks first: "Upload cat.png (2.1 MB) to catbox.moe?" (a
  pasted path to a picture looks the same as a dropped one, and uploads are public). No
  is the default. Anything that isn't a picture types its path as before.
- **Web page**: drag the picture onto the page, or Menu > Share Picture.
- **Android app**: Menu > Share Picture, then choose a gallery, photos or files app.
- **GUIs**: Menu > Share Picture (a file dialog), or drag the picture onto the window.

Several pictures at once go up one after another, and their links go in together. The
upload always runs on the Clay server (the main instance), whose **Picture Host** setting
(Settings > General) chooses the host: catbox.moe (the default; kept until nobody has
viewed it for two years), sxcu.net (pictures only, three uploads a minute), x0.at (kept
3 to 100 days, shorter for big files) or tmpfiles.org (deleted after two days; its link
opens tmpfiles' page with the picture and a Download button, not the picture alone). Each
has a "+ URL Short" choice that runs the link through `/url`'s shortening. Off turns
uploads off.
Pictures over 32 MB aren't uploaded. Anyone with a link can see the picture, and these
hosts don't let you delete it.

## Colored Square Emoji

Clay renders colored square emoji (🟥🟧🟨🟩🟦🟪🟫⬛⬜) with proper colors:

- **Console**: Converted to ANSI true-color block characters (██)
- **Web/GUI**: Native rendering with correct colors

This ensures consistent color display across all interfaces.

## Display Width Handling

Clay correctly handles:
- **Wide characters**: CJK characters, emoji (2 columns wide)
- **Zero-width characters**: Combining marks, zero-width spaces
- **Mixed content**: Cursor positioning works correctly with any mix

\newpage

