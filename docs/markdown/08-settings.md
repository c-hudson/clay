# Settings

Clay has three levels of settings: global settings, per-world settings, and web/server settings.

## Global Settings (/setup)

Open with `/setup` (or `/settings`):

![Global Settings](images/tui/setup.png)

### Available Options

| Setting | Description | Default |
|---------|-------------|---------|
| More mode | Enable more-style pausing: output stops when a screenful has arrived, until you release it. Switched on in the middle of a session, it counts the lines that arrive from that moment on; nothing already on screen is held or recounted | On |
| Spell check | Enable spell checking | On |
| Temp convert | Auto-convert temperatures in input | Off |
| World Switching | World cycling behavior | Unseen First |
| Show tags | Show MUD tags at line start | Off |
| Input height | Input area height in lines (1-15), kept per interface: the console's here, and one each for phone, tablet and desktop clients (the GUIs and a desktop browser are desktops), each set from that interface's own Settings, `Alt-Up/Down` or, in the GUI and web client, a drag of the input's top edge. In `settings.dat`: `input_height` (console), `input_height_phone`, `input_height_tablet`, `input_height_desktop`; a file from before the split starts all three at the console's | 3 |
| Clear Input on Send | TinyFugue's `%cleardone`. Off: each line you send stays in the input area above the next one until it scrolls off the top (see **Input Area**); `Ctrl+L` clears them. On: Enter clears the input area. Phones always clear. In `settings.dat`: `clear_input_on_send` | Off |
| Taskbar Alert | Flash the taskbar button (bounce the Dock icon on macOS) when the MUD sends text while no Clay window has focus, once until a Clay window has the focus again (see **On the Desktop** in the GUI chapter). In `settings.dat`: `taskbar_alert` | Off |
| AutoSize | Each interface's own, everywhere but the console. A table, frame or picture too wide for the output is drawn smaller, just enough to fit, up to 100 columns; on a phone, while it is held upright. See [the web interface](11-web-interface.md#autosize). In `settings.dat`: `auto_size.<interface>` | Off |
| Partial Magnify | The Android app only. The newest lines, from the input up to 40% of the output's height, are drawn at your font size. Between 40% and 60% of the way up, each older line is drawn a little smaller, down to 8 px, and every line above that is 8 px, so the screen holds more. Each line keeps one size for all of its rows and wraps at that size. History you scroll back to stays 8 px, and scrolling changes no line's size. On, Off, Landscape Only (only while the phone is turned sideways) or Portrait Only (only while it is upright). In `settings.dat`: `partial_magnify` (`on`, `off`, `landscape` or `portrait`); with a Clay from before the choice, the app keeps it on the phone | Off |
| Debug Mode | Write Clay's debug messages to `~/.clay/debug.log`. In `settings.dat`: `debug_enabled` | Off |
| Archiver | Off, World Output, or World Output and Input. World Output keeps every world's output in the archive (`~/.clay/scrollback.db` on the Clay you are attached to), so `/recall -D` can search it and PageUp goes on past what's in memory (see **Scrollback Navigation** in the Interface chapter); it starts or stops at the next restart or `/reload`. World Output and Input also writes the lines you type to the world's log file, when that world's Log is on (`/recall -i` finds them either way). Choosing Off leaves the typed lines' logging as it was, as `/log -i` sets it too. One global setting, shown everywhere. In `settings.dat`: `scrollback_enabled` and `log_input_enabled` | Off |
| Text Reveal | A newly arrived line is typed onto the screen left to right behind a glitching cursor, the way tfr's terminal reveal draws it. Kept per interface: the console's here, and one each for the native GUI, the WebView GUI, a browser and the Android app (per OS, as fonts are) and for a console attached to another Clay, each set from that interface's own Settings and Off until it is: Slow 30, Normal 60, Fast 120 or Super Fast 240 characters a second (200 in the native GUI and the Android app), or Custom, which asks for the number (1 to 10000) in a popup and then shows it as "Custom (n)", or New Only, which asks for a number the same way ("New Only (n)") but types on only text this interface hasn't shown yet (each line a little faster or slower than the last; a wrapped line's rows are typed on together, so it takes as long as its longest row; a long line is sped up so none takes over 10 s). Stepping through the choices with the keys never asks, nor does moving on to the next setting, so you can go past Custom to New Only: press Enter on Custom or New Only to type its number (or to change it), and Save asks for it if you haven't. Picture rows (FANSI) reveal cell by cell like text. The screen you switch to is typed on the same way, as if its text had just arrived; with New Only, only the lines that arrived since you last looked at that world are, and the rest is drawn whole at once, so new text stands out and a switch draws faster. A page held by more-mode is typed on when Tab or Page Down lets it through. Only the drawing changes: wrapping, scrolling, paging and more-mode are what they were, and a line restored by `/reload` or read from the archive is shown whole. In `settings.dat`: `text_reveal` (the console), `text_reveal.<interface key>` (the others); a custom speed is `custom:<n>`, a New Only one `new:<n>` | Off |
| Console Theme | Terminal color scheme | Dark |
| GUI Theme | Colour scheme of the GUI, the web page and the Android app: Dark, Light or a custom theme from `theme.dat` | Dark |
| Color Offset | Text in a colour too close to the background it is drawn on is drawn lighter (on a dark background) or darker (on a light one), just enough to read, keeping its hue. 0 is off; the higher the number, the more contrast is asked for, up to 4.5:1 (the usual minimum for readable text) at 100. Box-drawing, block, shade and geometric-shape characters (`╔ ║ ▄ █ ░ ■ ▲`) keep the colours the game gave them: in ANSI art, a shape a shade away from its background is meant to be hard to see. The GUIs and the web page judge against the theme's background. The console judges against black (white with the Light console theme), since it can't read the terminal's own background, and changes only 24-bit and 256-colour text; the 16 basic colours are drawn in the terminal's own palette, so set those in the terminal. Kept per interface, since screens and terminals draw colours differently: the console's here, and one each for every GUI, browser, the Android app and an attached console, each set in its own Settings (see the table below). An interface that never set its own uses the shared value (the one set before Color Offset was split). In `settings.dat`: `console_color_offset` (the console's), `color_offset.<interface>` (each other interface's) and `color_offset_percent` (the shared one) | 0 (off) |
| New Indicator | How lines that arrived while you were in another world are marked once you switch to it. Character: a green ▶ in front of each one. Background: a green glow behind its first four characters, fading to the theme's background (black or white on the console). Custom: the same glow in another colour, chosen from a window of ten (Teal, Cyan, Blue, Indigo, Purple, Magenta, Red, Orange, Gold, Slate), each shown as the word "Clay" with its fade; it opens when you pick the entry (in the console, press Enter on it), and the entry then reads "Custom (Teal)". None: not marked. The marks go when you leave the world or press Ctrl+L, in every style, and the glows add no text, so lines wrap as without them. One global setting, shown in every interface's Settings. In `settings.dat`: `new_indicator` (`none`, `character`, `background`, `custom:<colour>`) | None |
| TTS Engine | Text-to-speech for incoming lines, for this interface only: each interface keeps its own and sets it in its own Settings (see the table below). Off; Local (espeak or espeak-ng on Linux, `say` on macOS, the Windows voices; in a browser or the Android app, the device's own voice); Edge (Microsoft's cloud voices, needs internet); Kokoro, an offline neural voice installed once with `/tts install`, listed with its voice: "Kokoro -- af_heart", and "Kokoro -- Custom...", which opens a window of all 54 voices by language (the one download holds them all). The voice chosen there then shows on that entry ("Kokoro -- bm_george") and is kept through a switch to another engine. A browser and the Android app offer Off and Local only, and the static Linux console offers no Kokoro. Each interface hears the lines of the world it shows, even in the background. F9 mutes the console's. In `settings.dat`: `tts_mode` and `tts_voice` (the console's), `tts.<interface>.mode` and `.voice` (the others') | Off |
| Speak Mode | All: every line. Limit: only lines like `Name says, "..."` and later lines from the same speakers | All |
| Tabs | Where the tabs of the connected worlds go in the GUIs, the web page and the Android app: Top (a strip above the output), Bottom (a strip above the status bar), Left or Right (a column beside the output, names cut short to fit), or None. Kept per interface, so a desktop window can have them at the side while a phone keeps them at the top: each interface's own Settings sets its own, and one that never chose uses the shared value. Clicking a tab switches to that world; dragging the tabs to an edge of the window sets this too (Interface chapter, "Moving the Tabs and the Icon Bar"). In `settings.dat`: `tabs` (the shared value), `tabs.<interface key>` (each interface's own) | None |
| Icon Bar | Where the large Worlds, Actions, Settings, Find and Tags buttons (and any Action with GUI Menu on) go in the GUIs, the web page and the Android app: Top (a row above the output), Bottom (a row above the status bar), Left or Right (a column beside the output, outside the tabs; it scrolls when the buttons don't fit), or None. Kept per interface: each interface's own Settings sets its own, and the others keep theirs. One that never chose keeps what it showed before: at the top in the GUIs, on a tablet and in the Android app with a keyboard and a mouse, nothing in a desktop browser or on a phone. Dragging the icon bar to an edge of the window sets this too. In `settings.dat`: `icon_bar.<interface key>` (each interface's own); `icon_bar` is the older shared setting (`none`, `app_tablet`, `all`) that an interface without its own place follows | Top in the GUIs and on a tablet, else None |
| Screen Reader | For use with a screen reader (see **Accessibility**): Off, Enable Locally, Broadcast to MUD or Both. Locally (Enable Locally, Both): new lines are read out once as they appear, Text Reveal is off, this interface's TTS stays quiet so nothing is read twice, and the focus stays where you put it - kept per interface, set in each interface's own Settings, and turned on by itself, once, in the GUI and the Android app when a screen reader is running and that interface never chose. Broadcast to MUD (Broadcast to MUD, Both): tell the games you connect to that you use a screen reader (the MTTS screen-reader flag), so a game that knows it can send simpler text - one setting for every interface, from the next connect. In `settings.dat`: `screen_reader` (the console), `screen_reader.<interface key>` (the others) for the first half, `announce_screen_reader` for the second | Off |
| Status Panel | Show the stats a game sends over GMCP `Char.*` or MSDP (HP, mana and the like): the panel above the bar in the GUIs, the web page and the Android app, the status line in the console, where `/setup` calls it Status Line (see **Status Display** in the Interface chapter). Off hides it for every world, in every interface; each world also has its own switch in its editor. One global setting, shown everywhere. In `settings.dat`: `status_panel` | On |
| Picture Host | Where Share Picture uploads a picture (see **Sharing a Picture**): catbox.moe, sxcu.net, x0.at or tmpfiles.org (2d: deleted after two days), each also "+ URL Short" (the link goes through `/url`'s shortening), or Off. In `settings.dat`: `picture_host` (`catbox`, `catbox+short`, ..., `off`) | catbox.moe |
| Show Clock | The clock at the right end of the status bar, in every interface. Off: none. On: Clay's 12-hour clock (`2:05`), or TF's `%clock_format` once a script sets one. Custom: your own format, typed as the `date` command takes it (`date +%H:%M:%S`; the `+` may be left out), asked for in a popup when you pick the entry (in the console, press Enter on it; Save asks too if it has none), and then shown as "Custom (%H:%M:%S)". The popup's OK checks the format and refuses one that isn't a date format, saying why: no conversion at all (`HH:MM`), a `%` with nothing after it, a conversion `date` doesn't have (`%Q`), `%n`, `%t` or `%N` (the bar is one line, drawn once a second), a field width (`%10A`), a control character, or more than 40 characters. The conversions are `date`'s: `%a %A %b %B %c %C %d %D %e %F %g %G %h %H %I %j %k %l %m %M %p %P %q %r %R %s %S %T %u %U %V %w %W %x %X %y %Y %z %Z` and `%%`, in English, with its flags after the `%`: `-` (no padding: `%-I:%M` is `2:05`), `_` (spaces), `0` (zeros), `^` (upper case) and `#` (the other case). Each interface draws its own machine's time. In Screen Reader mode the console shows none (see **Accessibility**). One global setting, shown in every interface's Settings. In `settings.dat`: `show_clock` (`off`, `on`, `custom:<format>`) | Off |
| Preferred Interface | What a bare `clay` on this machine starts in (a command line that names `--console`, `--gui` or `--web-gui` still chooses): TUI, GUI or Web GUI. Only those this machine can run are offered: the GUI where the build has it and a window can open in the session Settings is shown in (not over SSH), the Web GUI only in a build with it (Termux's). Started where it can't run, Clay takes one that can (GUI, then Web GUI, then TUI). This machine's own, not the Clay you are attached to: kept in `~/.clay/client.dat` (`preferred_interface`), saved only when you change it - so a Save in `/setup` over SSH, which offers no GUI, keeps a GUI preference. Shown in the console's `/setup` and the two GUIs' Settings, not a browser or the Android app, which start no Clay | Clay's own default |
| Separator Style | The look of the bar above the input. Clay: the gaps are spaces on the status bar colour, the look of the GUIs and the web page. TinyFugue: the gaps are underscores on the terminal background, as TinyFugue draws its status line. The look applies to TF's status line too once a script has changed it (see **Switching from TinyFugue**), in every interface; a `%status_pad` or `%status_attr` the script set is honoured in either look. Changing the setting from TinyFugue back to Clay hands the bar back to Clay: TF's layout and every `status_*` variable a script set go back to their defaults (set them again if wanted). One global setting, shown in every interface's Settings (the Theme Editor's Separator Bar group sets the same value). In `settings.dat`: `separator_style` (`web` for Clay, `tinyfugue`) | Clay |

### Settings Shown per Interface

Each interface's Settings shows only what acts in that interface. A setting that isn't
shown keeps its value; saving from there never changes it.

| Setting | Shown in |
|---------|----------|
| GUI Theme, Tabs, Icon Bar | the GUIs, the web page and the Android app; not the console's `/setup` |
| Keyboard Visible | the web page on a phone or tablet layout (the Android app, a mobile browser). In the Android app a Bluetooth or USB keyboard overrides it: see [Web Interface](11-web-interface.md) |
| ZWJ Sequence | the console's `/setup` only |
| Clear Input on Send | everywhere but a phone, which always clears |
| Taskbar Alert | the native and WebView GUIs only, the interfaces that have a taskbar button |
| AutoSize | everywhere but the console, which has one size of text |
| Partial Magnify | the Android app only; attached to a Clay from before the choice, the app keeps it on the phone |
| Font sizes: Phone and Tablet | a browser and the Android app; the GUIs are desktops and show only Desktop |
| Separator Style | everywhere: one global setting, the look of Clay's bar in the console and of TF's status line in every interface |
| Show Clock | everywhere: one global setting; not in an interface attached to a Clay from before it, which always shows its clock |
| Preferred Interface, Remote Server | the console's `/setup` and `/server`, the native and WebView GUIs: this machine's own (client.dat); not a browser, not the Android app (its Remote Server tab is its own) |
| TTS Engine, Speak Mode | everywhere, but each interface's own: the console's `/setup` sets the console's, a phone's Settings the phone's (the Android app's), a GUI's that GUI's, kept per program and OS like fonts |
| Color Offset | everywhere, but each interface's own: the console's `/setup` sets the console's, a GUI's Settings that GUI's, a browser's that browser's (per program and OS, like fonts), the Android app's its own; an attached console has its own too |
| TTS Engine's Kokoro entries | where Kokoro can speak: the GUIs and the console (not its static Linux build); not a browser or the Android app, which speak with the device's own voice |

The GUI, phones, tablets with the web page, and the console each have a separator bar of
their own to arrange, in the Theme Editor (see **Arranging
the Separator Bar** in the Interface chapter).

### Setting It for Every Interface ([All])

The settings each interface keeps for itself - Input height, TTS Engine and Speak Mode,
Text Reveal, Screen Reader's local half, Color Offset, Tabs, Icon Bar and the Font tab -
can be set for every interface at once: change one with **Ctrl** held (**Cmd** on a Mac,
where Ctrl+click is a right-click) and it reads " [All]" ("Fast [All]", "3 [All]"). Save
then gives every interface the value you chose: the console, each GUI, browser and phone
that has a value of its own, each one connected now, and the value an interface that
never chose uses. A change made without Ctrl takes the mark off.

- **The console's `/setup`:** Ctrl+Left or Ctrl+Right changes the setting and marks it;
  Ctrl+Space marks it (or takes the mark off) without changing it.
- **The GUIs and a browser:** Ctrl+click (Cmd+click) a choice in the list, or a stepper's
  − or +, or a font in the Font tab's list.
- **A phone or tablet:** press and hold the setting to mark it, or to take the mark off;
  its value stays as it is.

TTS Engine and Speak Mode go together, as do all of the Font tab's settings. A setting
kept once for the whole Clay (More mode, New Indicator and the rest) has no mark.

### World Switching Modes

**Unseen First:**
- If any OTHER world has unseen output, switch to the world that received unseen output first (oldest)
- Otherwise, switch alphabetically

**Alphabetical:**
- Always switch to the alphabetically next world by name
- Wraps from last world back to first

### Temperature Conversion

When enabled (and F2/Show tags is on), temperatures typed in the input area are auto-converted:
- Type `32F ` → Shows `32F(0C) `
- Type `100C ` → Shows `100C(212F) `

Useful for international MUD players.

## Remote Server (/server)

This machine's default server: the Clay that `clay`, `clay --gui` and `clay --console`
with no host attach to when no Clay with its SSH Pipe on runs here, as the Android app's
Remote Server tab sets the app's. `/server` alone opens it - in the console and the SSH
console a popup, in the GUIs the Remote Server page of Settings, under the Remote tile (a
window of its own while the GUI has no connection, so a server that can't be reached can be
put right there).

| Field | Description |
|-------|-------------|
| Host | The other Clay's name or address (Direct: with its web path after it if it has one, `host/path`). Blank: no default server; the logins saved stay, for an attach by name |
| Connection Type | **SSH** or **Direct**; each shows only its own rows |
| Port | Direct: its web port; 9000 when blank |
| Username | Direct: only for a multiuser (`clay_multi`) server |
| Password | Direct: its login password |
| Auth Key | Direct: its auth key (Settings > Web on that Clay). Tried first, then the password; when neither works Clay asks as it would without them |
| SSH User | SSH: the login name; your own when blank |
| SSH Port | SSH: 22 when blank. The server's SSH Pipe must be on and the SSH user the account that runs it |
| SSH Private Key | SSH: a private key to paste (PEM). Blank: ssh-agent's keys, then `~/.ssh/id_*` |
| Key Passphrase | SSH: the pasted key's passphrase, if it has one |
| SSH Password | SSH: the SSH account's password, tried when no key is accepted. Blank: Clay asks for it when it connects (kept until Clay quits, never saved) |

The login is kept per server (`host:port`), so any attach to that server uses it: the
default server, `clay --gui=host`, `clay --console=host`, `/server host` and a `/reload`
of an attached GUI. The SSH rows are kept per SSH login (`user@host:sshport`), so a
`--gui=user@host --ssh` typed by hand uses them too. `CLAY_PASSWORD` and `CLAY_AUTH_KEY` still win for the native GUI. The
page is this machine's: kept in `~/.clay/client.dat` (written owner-only, the passwords and
keys encrypted with this machine's `secure.key` as world passwords are), never in
settings.dat and never sent to the Clay you are attached to. `clay --standalone` always
runs this machine's own Clay. Not in a browser, which starts no Clay; the Android app
keeps its own Remote Server tab.

In the WebView GUI the page is never shown a saved password or key: the fields open
blank, reading "Saved - leave blank to keep" when one is saved. Type a new one to
replace it, or press Forget to drop them all at the next Save. The native GUI and the
console show the passwords masked and a pasted SSH key as pasted.

## Per-World Settings (/worlds -e)

Open with `/worlds -e`, the menu's **Edit World** (web, WebView and native GUIs, the
Android app, and the desktop menus the native GUI fills), or edit from World Selector:

![World Editor](images/tui/world-editor.png)

### Connection Settings

| Setting | Description |
|---------|-------------|
| World name | This world's name: one word, no spaces (`My_MUD`, not `My MUD`). Every editor refuses a name with a space, and a world saved with one before this rule is renamed with `_` at start (`My MUD` becomes `My_MUD`), with a line saying so. A rename, either way, carries the actions whose World field names the world |
| World type | `MUD`, `MUD - Timed Prompt`, `Slack`, `Discord`, or `Shell` (in a Clay that has shell worlds). The two MUD types connect identically; **MUD - Timed Prompt** additionally takes a line the server leaves unfinished as the prompt (see Prompt wait below). The guess never takes the text out of the output |
| Hostname | Server address (e.g., mud.example.com) |
| Port | Server port (e.g., 4000) |
| Use SSL | Enable TLS/SSL connection |
| Pueblo | Answer a game that offers Pueblo, so its text carries links and pictures (see **Pueblo** in the Telnet chapter). Off by default, worlds saved before it was added included |

Slack and Discord worlds have their own fields instead (Token, Server/Workspace,
Send To, Show Only, and a **Fetch** button that fills in pick lists); see the
[Chat Worlds](#chat-worlds-discord-and-slack) chapter.

A Shell world's editor has only its Server section: **Command** (what to run; blank is
your login shell) and **Hide**, which keeps the world out of world switching, the tabs,
the world menu, `/connections` and Recent Worlds, and makes its text never count as
activity. `/sh`, its name and the World Selector still reach it. See the Shell Worlds
chapter.

### Authentication Settings

| Setting | Description |
|---------|-------------|
| User | Username for auto-login |
| Password | Password for auto-login (plaintext) |
| Auto Login | Login method (see below) |
| Character String | Custom only: the line that asks for the username |
| Password String | Custom only: the line that asks for the password |

**Auto Login types:**

| Type | Behavior |
|------|----------|
| Connect | Sends `connect <user> <password>` as soon as the connection is up |
| Lines | Sends the username and the password as two lines as soon as the connection is up (LP/Diku) |
| Prompt | Sends the username at the first prompt, the password at the second |
| MOO Prompt | Like Prompt, then the username again at the third prompt |
| String Match | Sends the username on a line holding `Character` ... `name` or `User` ... `name`, then the password on a line holding `Password` (any case) |
| Custom | Like String Match, with the world's own Character String and Password String |
| None | Doesn't log in |

Auto-login happens only when BOTH the username and the password are set, and not after
`/worlds -l` or with TF's `%login` off.

**Prompt, MOO Prompt, String Match and Custom answer what the game sends**, so they are
guarded against answering at the wrong time:

- The username goes only in the first 5 seconds after the connection opens.
- Each later answer (the password, MOO Prompt's second username) goes only within 3
  lines of the one before it, the line asking included. Blank lines don't count.
- A line that matches both the username's and the password's pattern sends nothing.
- Once a step is too late, that login is over: nothing more is sent on that connection.

String Match and Custom look at every line, at a prompt, and at a line still waiting for
its end (a `Password: ` with no newline). The colours are ignored and so are the spaces
around the text.

**Character String and Password String** (shown for Custom only) are patterns matched
against the whole line: `*` is any text, `?` one character, and case doesn't matter. So
`*name:*` matches `Your name: `, and `Login:*` only a line that starts with `Login:`. A
blank one uses String Match's: `*Character*name*` or `*User*name*` for the username,
`*Password*` for the password. `/info` shows the ones in use.

### Login Command

The **Login Command** card in the editor's Options (the console's **Login Cmd**, three
lines tall in every interface) holds commands Clay runs once its auto-login is done:
right after the `connect` line (Connect) or the two lines (Lines), after the answer to
the last login prompt (Prompt, MOO_prompt), and for a FANSI world after the login it
holds back while it detects the client. Each line is a command, and `;` separates
commands on one line (`\;` sends a `;`), as in an action's command:

```
say hello;say goodbye
look somewhere
```

is three commands sent in that order: `say hello`, `say goodbye`, `look somewhere`. A
line starting with `/` runs as if typed (a Clay or TinyFugue command, a macro, an
action); anything else goes to the MUD. Nothing runs when Clay doesn't log in: no User
or Password, Auto Login set to None, `/worlds -l`, or TinyFugue's `%login` off. In
`settings.dat`: `login_command` (newlines written as `\n`).

### First Command

The **First Command** (the console's **First Cmd**) is sent the moment the connection is
up, before anything else - before the auto-login, whatever its type - exactly as typed,
never through TinyFugue. `%host%` in it becomes the address of the client whose command
connected the world: `REMOTE_HOST %host%` tells a MUD who is behind a shared Clay (the
web gateway, `clay_web`, exists for this). From the console, or when a trigger or script
connects, `%host%` is `127.0.0.1`; an auto-reconnect sends the address of the last
connect again. Several lines are sent in order; blank lines are skipped. In
`settings.dat`: `first_command`.

### Prompt Detection

Clay normally recognises a prompt only when the server marks it with telnet GA/EOR. Some
MUDs never mark their prompts at all — Aardwolf's login
prompt is the reference case — so `Prompt`/`MOO_prompt` auto-login could never fire there.

| Setting | Description | Default |
|---------|-------------|---------|
| Prompt wait (ms) | Shown only for **MUD - Timed Prompt** worlds. A line the server leaves unfinished is shown as the prompt once nothing further has arrived for this long. If more text follows, the prompt clears and the line shows whole in the output; once you answer the prompt, it goes into the output as its own line. Raise it on a slow link if a line that was merely arriving slowly keeps flashing up as the prompt; lower it if prompts feel late | 1000 |

Plain `MUD` worlds never infer a prompt from timing (unless a TinyFugue script turns `%lp`
on), so a server that sends long lines in several pieces cannot produce a false prompt there. For a
world whose prompts carry no marker, set its type to **MUD - Timed Prompt**.

### Keep-Alive Settings

| Setting | Description |
|---------|-------------|
| Keep alive | Keepalive type (NOP, Custom, Generic) |
| Keep alive cmd | Custom command (when type is Custom); put `##rand##` in it to have the reply gagged |
| Gag text | Custom only: tick its box to also gag a reply line holding this text (the console calls it KA Gag) |

**Keepalive types:**

| Type | Behavior |
|------|----------|
| NOP | Sends telnet NOP command (IAC NOP) every 5 minutes |
| Custom | Sends your custom command |
| Generic | Sends `help commands ###_idler_message_<rand>_###` |

**Gagging the reply.** Clay replaces `##rand##` in a Custom command with a marker,
`###_idler_message_<rand>_###`, a new number each time; a line from the MUD that holds the
marker is `/gag`ged, as the Generic keepalive's is, along with one blank line after it.
For example `help ##rand##` sends `help ###_idler_message_42_###`, and a reply such as
`No help on '###_idler_message_42_###'.` is gagged. A command without `##rand##` is sent
as it is and nothing is gagged; the world editor says so under the field: *Keep alive
message does not contain ##rand## and is not /gagged automatically*.

Some MUDs answer without repeating what was typed (`Huh?`, `There is no help on that
topic.`). For those, tick **Gag Text** (the box comes before its name) and type
text from the reply: within 30 seconds of a Custom keepalive going out, a line holding
that text is gagged too. Case and colour codes are ignored. The 30 seconds keep the same
words from anything else later showing as normal. The marker is still gagged at any time
when the command has `##rand##`. A gagged reply is kept like any other gagged line: F2
(Show Tags) shows it, in every interface.

### Other Settings

| Setting | Description |
|---------|-------------|
| Log file | Path to output log file (append mode) |
| Encoding | Character encoding (UTF-8, Latin1, Fansi) |

**Encoding types:**

| Type | Description |
|------|-------------|
| UTF-8 | Standard UTF-8 (default) |
| Latin1 | ISO-8859-1 for older MUDs |
| Fansi | CP437-like with box drawing characters |

### Protocol Settings

See the **Telnet Features** chapter for what each of these actually negotiates.

| Setting | Description | Default |
|---------|-------------|---------|
| MSP Sound | Play `!!SOUND(...)`/`!!MUSIC(...)` triggers the MUD sends (MUD Sound Protocol). Off means these triggers are not recognized at all — the option is never requested, and any trigger text that still arrives is left in the output unstripped and unplayed | On |
| MCP Edit | Support MCP (MUD Client Protocol), mainly used by MOOs — makes `@edit` open a real text editor instead of dumping verb source into the scrollback. Off means `#$#`-prefixed protocol lines display as plain text instead of being parsed | On |
| MCCP2 | Accept MCCP2 compression when the server offers it. Off declines it at negotiation; toggling it on a live connection starts or stops compression immediately. Compressed connections survive `/reload` | On |
| Status Panel | Show this world's GMCP `Char.*`/MSDP stats, in every interface (the console's world editor calls it Status Line). Off hides them for this world only; `/stats hide` and `/stats show`, or the × on the GUIs' panel, set it too. Settings' own Status Panel hides them for every world | On |
| Walk Command | What a map walk (**Walk here**, `/map go`) sends for each step, with the exit's name where `%exit%` is: `go %exit%` for a game that moves only with `go`, and an exit with a space is put in double quotes (`go "climb rope"`). Blank sends the exit's name alone. A `go north` you type is read back through it, so the map still learns which way you went (see the **Mapper** chapter). The console's world editor calls it Walk Cmd. In `settings.dat`: `walk_command` | Blank |

## Web Settings (/web)

Open with `/web` in a terminal, or **☰ > Settings > Web** in the desktop app and the web
page:

![Web Settings](images/tui/web.png)

There is a single server, not separate secure and non-secure listeners: it serves the web
page and the connection its clients use on one port, encrypted for other machines and
plain for this one (see [Security](28-security.md)).

| Setting | Description | Default |
|---------|-------------|---------|
| Port | **9000**, **Custom** (with **Custom Port**) or **Disabled**, which turns the web server off | Disabled |
| SSH Pipe | On lets the account running Clay attach without the password, here or over SSH (see the Web Interface chapter) | Off |
| Web Path | The path the page is served under | `clay` |
| Remote Lines | Lines of a world sent to a device when it connects (10-5000) | 100 |
| Password | What other devices log in with; none can until it is set | None |
| WS Allow List | Addresses allowed to connect; empty allows any | Empty |
| Custom Cert File | Yes to use your own certificate, in **Cert File** and **Key File** | No |

The Web Interface chapter walks through setting it up. In `settings.dat` the port is
`http_enabled` and `http_port`, the path `web_path`.

## Settings Persistence

Settings are saved to `~/.clay/settings.dat` (`~/clay/settings.dat` on Windows):

- Global settings are saved when you save the Settings popup
- World settings are saved when you save the World Editor
- The file is INI-like, with a `[global]` section and a `[world:name]` section for each
  world; passwords are stored encrypted (`ENC:...`) with a key kept beside it

### Example settings.dat

A shortened example (Clay writes more keys than these):

```ini
[global]
more_mode=true
spell_check=true
world_switch_mode=Unseen First
http_enabled=false
http_port=9000
web_path=clay

[world:MyMUD]
world_type=mud
hostname=mud.example.com
port=4000
user=myname
password=ENC:HV2hHPZqMKStFrMkXOdpgsH1jhIeOTg7QyIdenWyKHaBHw==
use_ssl=true
encoding=utf8
auto_connect_type=Connect
```

\newpage

