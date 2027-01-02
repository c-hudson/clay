# Commands

All Clay commands start with `/`. These are client commands, not sent to the MUD server.

## General Commands

### /help
Opens the help popup with quick reference information.

```
/help
```

**Controls in help popup:**
- `Up/Down` - Scroll content
- `PageUp/PageDown` - Scroll faster
- `Enter` or `Esc` - Close popup

### /quit
Exit Clay and disconnect all worlds.

```
/quit
```

You can also press `Ctrl+C` twice within 15 seconds to quit.

### /split and /unsplit
Split the output in two, one pane above the other, to watch two worlds at once (see
**Split Output** in the Interface chapter).

```
/split            # the next world in order opens above; the focus stays below
/split <world>    # that world above (or, already split, in the pane without the focus)
/split act        # the Activity world above: the other worlds' new lines (or /split activity)
/split -n 10      # the top pane 10 lines high: splits if not split, else only resizes it
/split -n 10 rome # rome above, 10 lines high
/split +3         # the top pane 3 lines higher (only while split)
/split -3         # the top pane 3 lines lower (only while split)
/unsplit          # close the pane without the focus (the × on the bar between the panes)
```

Shift+Tab moves the focus between the panes; in the GUI and the web client a click on a
pane does too. Neither command connects or disconnects anything. From an action, a macro
or a TF key binding, `/split` splits the interface that ran it.

Each pane always keeps at least one line: a `-n` too big for the window leaves the bottom
pane its one line. `+` and `-` count from the lines the top pane shows now and stop at
one line for either pane; they only resize a split, so without one they say "The output
isn't split." The size you last set, with `-n`, `+`, `-` or by dragging the bar between the
panes in the GUI and the web client, belongs to that program (each console, GUI window or
browser page has its own), and the next `/split` opens at it again; until then the panes
are half and half. It survives `/reload`.

### /links
Link mode: choose a link with the keyboard. A Pueblo game (see **Pueblo** in the Telnet
chapter) marks text as links, and a command link sends the game a command when it is
used. In the GUI, the web client and the Android app you click or tap one; on the console,
where the mouse belongs to the terminal, you use link mode. It works in every interface.

```
/links            # choose the lowest command link on screen (the key: Esc-k)
```

| Key | What it does |
|---|---|
| Tab, Right, Down | The next link (after the last, the first) |
| Shift+Tab, Left, Up | The link before |
| Enter | Send the link's command to the world, and leave |
| Esc, or Esc-k again | Leave without sending |
| Any other key | Leave, and the key does what it always does |

The chosen link is drawn reversed, and a box shows which link it is (`Link 2/5`), the
command it sends and the game's hint for it. When no command link is on screen, `/links`
says so. A link that has scrolled away is not sent. From an action, a macro or a TF key
binding, `/links` runs in the interface that ran it.

### /map
Show or hide the map of the world, and walk to a room on it (see **The Map**).

```
/map                   # show or hide the map
/map go <room or #id>  # walk there, one step per room the game reports
/map path <room>       # the route, without walking it
/map stop              # stop walking (Esc does too)
/map find <text>       # rooms whose name has it
/map here              # the room you are in
/map area [name]       # show another area (no name: yours)
/map level <n|up|down> # show another level
/map center            # back to the room you are in
/map forget <world>    # delete that world's map
```

Showing, hiding and moving the map act on the interface you typed them in, as `/split`
does. While TinyFugue's `map.tf` is loaded, its own `/map` macro wins, and `/@map`
reaches Clay's.

### /pause
Pause every interface except the one you typed it in: the console, and each GUI, browser,
phone and SSH console attached to this Clay. It is `/remote --pause` on each of them.

```
/pause
```

Clay answers with the ones it paused: `Console` for the console, and each other interface
by its address (`/remote` lists them in full):

```
Paused on: Console, 192.168.1.20, 127.0.0.1
```

A paused interface stops counting as watching its world, so text arriving there shows as
new activity, and as new text (▶), where you are. Each one resumes as soon as it is used:
a key at the console; in a GUI, a browser or the phone app, any key, click, touch or turn
of the mouse wheel in any of its windows, or a choice from the desktop's menu (until
then the status bar says PAUSED); in an SSH console, a line sent, a world switch or held
text released. A pause is a connection's: one that reconnects (after the server's
`/reload`, say) starts unpaused. The other windows and tabs of the interface you typed it
in are left alone; two GUIs running on one computer are two interfaces. `/remote` lists
every interface and whether it is paused. On `clay_multi` it reaches only your own
interfaces.

#### /pause -w: pause a world's activity
`/pause -w <world>` pauses a world instead of an interface, on every interface at once.
It suits a busy world you leave running, such as a channel with a trivia bot:

- Its text no longer counts as activity: ACT, the world's unseen count, Esc-w and Unseen
  First switching, the Taskbar Alert and TinyFugue's ACTIVITY hook all leave it alone.
- More never stops it; anything already held for it is let go at once.
- Its text still arrives as usual. You see it when you go there, with its ▶ marks, and it
  still appears in the Activity world (`/world act`) and is spoken by text-to-speech.

```
/pause -w 8bit        # pause 8bit (or end it, if it is already paused)
/pause -w             # the world you are in
/pause -w 8bit on     # pause it, whatever it was (off ends it)
```

It lasts until `/pause -w <world>` is typed again or you type a line to that world (a
`/command` doesn't count, and neither do lines sent by actions, triggers or `/quote`).
It is kept by `/reload` but not saved: a fresh start of Clay begins with no world paused.
Shell worlds and the Activity world can't be paused.

## World Management

### /worlds
Open the World Selector popup or manage worlds.

```
/worlds                 # Open world selector popup
/worlds <name>          # Switch to a world, connecting it (an unknown name: "not found";
                        # one still connecting is only switched to)
/worlds act             # The Activity world: other worlds' new lines (or /worlds activity)
/worlds -e [name]       # Edit world settings (current if no name; a new name makes a world)
/worlds -l <name>       # Connect without auto-login
```

**World Selector Controls:**
- `Up/Down` - Navigate list
- `Enter` - Connect to selected world
- `A` - Add new world
- `E` - Edit selected world
- `Tab` - Cycle through buttons
- Type to filter worlds

### /shell (or /sh)
Go to the world named `shell`, a terminal on the machine Clay runs on.

```
/shell
/sh
```

When there is no world named `shell`, one is made: a Shell world that runs your login
shell (give it a Command with `/worlds -e shell`). When its shell isn't running it is
started; when it is, `/shell` only switches to it. A world named `shell` that isn't a
Shell world is left alone. `/sh <command>` is still TinyFugue's: it runs `<command>`.
A Clay built without shell worlds (the Android app's own server) has no `/shell`; there
a bare `/sh` is TinyFugue's interactive shell on the console. See
[Shell Worlds](23-shell-worlds.md).

### /connections (or /l)
List the connected worlds, and those still connecting, in a table format.

```
/connections
/l
```

**Output columns:**

| Column | Description |
|--------|-------------|
| SSH | `SSH` when the connection uses TLS, `PRX` when it goes through the reload proxy |
| World | World name (* = current) |
| Unseen | Count of unseen lines; `[ Pending ]` (red) while the world is still connecting |
| Last | Time since the last data received / the last command sent |
| KA | Time since the last keepalive / until the next |
| Buffer | Lines held for the world (output and pending) |

### /disconnect (or /dc)
Disconnect the current world and close its log file. For a world still connecting it stops
the attempt ("Connection attempt stopped.").

```
/disconnect
/dc
```

### /chat (or /discord, /slack)

Commands for Slack and Discord worlds: `/chat` shows status, `/chat channels` lists
channels, `/chat to #channel` (or `@user`) changes where typing goes, and
`/chat msg <target> <text>` sends one message. See the
[Chat Worlds](#chat-worlds-discord-and-slack) chapter.

## Sending Commands

### /send
Send text to one or more worlds.

```
/send <text>                # Send to current world
/send -w<world> <text>      # Send to specific world
/send -W <text>             # Send to ALL connected worlds
/send -n <text>             # Send without newline (no CR/LF)
```

**Examples:**
```
/send look                   # Send "look" to current world
/send -wMyMUD say hello     # Send "say hello" to MyMUD
/send -W ooc I'm here!      # Broadcast to all worlds
```

## Settings Commands

### /setup
Open the Global Settings popup. `/settings` and `/setting` are the same command.

```
/setup
/settings
```

**Available settings:**
- More mode - Enable/disable more-style pausing
- Spell check - Enable/disable spell checking
- Temp convert - Auto-convert temperatures in input
- World Switching - Cycling behavior (Unseen First, Alphabetical)
- Show tags - Show/hide MUD tags (also F2)
- Input height - The console's input area height (1-15); the GUI, the web page and the Android app each keep their own, set from their own Settings
- Console Theme - Dark or Light
- GUI Theme - Dark or Light (see Themes in the Interface chapter)
- Preferred Interface - What a bare `clay` on this machine starts in: TUI, GUI or Web GUI, only those it can run (kept on this machine, not the Clay you are attached to)

### /server
Alone: open the Server settings - this machine's default server, the Clay a bare `clay`
attaches to, and its login (Host, Port, Username, Password, Auth Key). Kept on this
machine in `~/.clay/client.dat`, the password and key encrypted; `clay --gui` and
`clay --console` still run this machine's own Clay. See **Server** in the Settings chapter.

```
/server                  This machine's default server
/server host[:port]      Start again attached to that Clay (asked twice within 15 s)
/server --close          Detach: start again as this machine's own Clay
/server --cancel         Forget a /server host waiting to be confirmed
```

### /web
Open the Web Settings popup: the web server's port and password, and who may connect.

```
/web
```

See the **Web Interface** chapter for details.

### /reach
Show how other devices can reach this Clay: LAN/VPN/public addresses, the
Windows Firewall verdict, the router (UPnP) mapping state, and exactly what to
type on the other device. The same panel is the **Remote Access** button in `/web`.

```
/reach              Show the report
/reach --refresh    Re-check the firewall and router mapping (-r)
/reach --lookup     Look up the public IP via checkip.amazonaws.com; never automatic (-l)
```

See the **Web Interface** chapter, "Reaching Clay from outside your network".

### /ban and /unban
List the addresses banned from connecting to this Clay, and lift a ban.

```
/ban                    List the banned addresses
/unban 192.168.1.30     Let that address connect again
```

An address is banned after five wrong passwords, or after repeated probing. A ban is
kept in `~/.clay/bans.dat` across restarts until `/unban`. See the
[Security](28-security.md) chapter.

### /actions
Open the Actions editor to create triggers, or one action's editor by its name.

```
/actions                 Every action
/actions -w <world>      Only that world's actions (also -w<world>)
/actions <name>          Edit the action with that name
/actions zmc_*           * and ? are wildcards: one match is edited, several are listed
```

See the **Actions** chapter for details.

## Utility Commands

### /reload
Hot reload the client with a new binary while preserving connections.

```
/reload              (stays in the console or the GUI it is in)
/reload --console    (comes back as the console)
/reload --gui        (comes back as the GUI)
```

`--console` and `--gui` switch the interface at the reload, when the other one can run
there: the GUI needs a display (and a build with a GUI; on Windows and macOS, not a session
reached over SSH), the console a terminal in the foreground. Otherwise Clay says why and doesn't reload. Typed in a GUI or console attached
to another Clay, they restart that program as the other kind, still attached to the same
server; in a browser or the phone app, which have neither, they are answered with a line.

Also triggered by:
- `Ctrl+R` keyboard shortcut
- `SIGUSR1` signal (`kill -USR1 $(pgrep clay)`)

See the **Hot Reload** chapter for details.

### /update
Update Clay to the newest stable release on GitHub.

```
/update [-f] [--newest]
```

Clay's versions come in two kinds. A version ending in `.0` (1.8.0, 1.9.0) is a **stable**
release. Any other number (1.8.1, 1.8.2) is an **alpha**: newer work, less tried.

| Command | Installs |
|---------|----------|
| `/update` | The newest stable release, if it is newer than the one running |
| `/update --newest` | The newest release of either kind, if it is newer |
| `/update -f` | The newest stable release, even when it is not newer. On an alpha this goes back to the stable version |
| `/update -f --newest` | The newest release of either kind, even when it is not newer |

Without `--newest`, updates stay on stable releases (`clay --upgrade --newest` likewise).

Typed in the console (or in a GUI that runs Clay itself), it checks GitHub, downloads
this platform's build, installs it over the running binary and hot-reloads, keeping your
connections. An update that works says two lines:

```
Updating Clay to v1.7.10 from v1.7.9
Reload successful
```

Already up to date, or a failed download, is one line saying so; it names the release it
compared with (`latest stable: v1.8.0`, or `newest: v1.8.3`).

`clay --upgrade` does the same download and install from the command line, without
starting the console or a GUI, and exits; it ends with a line saying where the new version
is installed (there is no reload to say so). `clay --upgrade --newest` takes the newest
release of either kind.

Typed in a remote client - the desktop GUI attached with `--gui=host`, the SSH console,
the web page, the Android app - it updates what can be updated: first the Clay you are
attached to (it hot-reloads; the client reconnects), then the client's own binary, which
restarts attached to the same server. The client's lines say which program they are about:

```
Server: updating Clay to v1.7.10 from v1.7.9
Reload successful
This GUI: updating Clay to v1.7.10 from v1.7.9
```

The two steps never run at the same time. When the client and the server are the same
binary on the same machine, the client notices that the server's install already
replaced its file and simply restarts. A browser page has no binary of its own to update;
a multiuser server is not updated by its users.

**In the Android app** the second step downloads the release's `clay-android.apk`, checks
it, and opens Android's own installer:

- Android always asks before it installs; tap **Update**, and **Open** when it is done. On
  phones with Google Play, Play Protect may ask too.
- The first time, Android's **Install unknown apps** setting opens. Allow Clay there and
  come back; the update goes on. Some Android versions close Clay when you allow it: open
  it and type `/update` again.
- Your settings, passwords and keys are kept. Clay closes while it is replaced. With **Run
  on This Phone**, its connections end, as that Clay is part of the app (so there is no
  server step either).
- Android never installs an older version over a newer one, so `/update -f` can't take an
  alpha back to the stable version; it can install the same version again.

An app from a store that updates its apps itself has no update of its own, and says so.

### /version
Show which build of Clay is running.

```
/version
```

In the console, or a GUI or Android app that runs Clay itself, it is one line:

```
Clay v1.7.11 (build 26/10/17 23:58-1d4a8b0a) [linux/x86_64]
```

In a client attached to another Clay - the desktop GUI with `--gui=host` or
`--web-gui=host`, the SSH or `--console=host` console, the Android app connected to a
server - it names both builds, this program's first:

```
Clay: Local  v1.7.12 (build 26/10/19 16:24-4049c2a4) [windows/x86_64]
      Remote v1.7.11 (build 26/10/17 23:58-1d4a8b0a) [linux/x86_64]
```

While the client's connection is down it shows its own line alone. A web page is the
server's own, so a browser shows the server's one line. `^X^V` shows the same.

### /say
Speak text aloud.

```
/say <text>
```

Reads `<text>` aloud where it was typed, with that interface's own text-to-speech (TTS:
Local, Kokoro or Edge - see the Settings chapter); a browser page or the Android app
reads it with the device's own voice. With TTS off the console says nothing but still
shows the line.

### /tts
Text-to-speech status, and the Kokoro voice's files.

```
/tts                  status: mode, voice, what is installed
/tts install          download Kokoro's runtime and model
/tts remove           delete them again
/tts voices           list the 54 Kokoro voices
/tts voice <name>     pick one (af_heart, am_michael, bf_emma, ...)
/tts test             speak a test line in the current mode
```

Kokoro is an offline neural voice (Kokoro-82M, Apache-2.0). It is not built into Clay:
`/tts install` fetches its runtime (sherpa-onnx, for this machine's platform) and the
model from the sherpa-onnx GitHub releases into `~/.clay/tts` (`~/clay/tts` on Windows;
`CLAY_TTS_DIR` overrides). The model comes in two builds and the install picks the one
this CPU runs fastest: the small int8 build (about 160 MB to download, 230 MB on disk)
where the CPU has 8-bit matrix instructions - x86 with AVX-512 VNNI, and ARM - and the
full-precision build (about 340 MB, 400 MB on disk) on an x86 CPU with only AVX2, where
int8 runs up to four times slower and can fall behind real time. `/tts status` names the
build installed, and `/tts install` on a machine that has the other switches it. The
install runs in the background and reports as it goes; afterwards set TTS to Kokoro in
`/setup` (or the GUI's Settings). `/tts status` and `/tts voice` are about the interface
you type them in: each keeps its own text-to-speech. Until
the files are there, Kokoro mode speaks with the Local engine, so nothing goes silent -
and Clay says so: once when Kokoro is selected without them, and once more the first
time a line is spoken that way, naming the command to run.

The model (about a second to load) is loaded in the background as soon as Kokoro is
selected, or at startup when it already is, so the first line spoken is as quick as any
other; each sentence plays as soon as it is synthesized. Kokoro is the most natural of
the three engines and also the heaviest: it uses every CPU the machine has (up to eight)
for the moment it takes to make a sentence, and on a desktop CPU that is a few times
faster than speaking, which is enough for a MUD, but not on a Raspberry Pi. With debug
mode on, `debug.log` records how long each line took to start. A new line always cuts
off the one being spoken, as with the Local engine. Between lines Kokoro costs nothing:
its audio stream is opened by the first line and closed again after half a minute of
silence (an open stream keeps the sound server mixing), and switching TTS to another
engine, or `/tts remove`, unloads the model and its threads until Kokoro is chosen again.

Where it works: the GUI builds on Linux, Windows and macOS, and the console when run
from one of those binaries (`clay` with no flags). The static Linux console build
(`clay-linux-x86_64-musl`) cannot load the runtime and says so; the Android app and
Termux keep their own engines. On Linux the voice (and the MUD's sounds) play through
the `pipewire` or `pulse` ALSA device when one exists, so they sit under the desktop's
mixer and volume like any other program; `/tts status` names the device after the first
line spoken. The voice plays wherever the lines are spoken: on the Clay itself for its
console, and on your own machine for a desktop GUI attached to a Clay elsewhere. In that GUI, `/tts`, `/tts install`, `/tts remove` and `/tts test` are about
your machine's files, and its notice says "not installed on this machine"; `/tts voices`
and `/tts voice` are the shared setting and go to the server. (`clay --tts-install` on
that machine does the same install from a shell.)

### /testmusic
Play a short tune (the Super Mario Bros theme) to verify that ANSI music plays.

```
/testmusic
```

It plays whatever a world's ANSI Music switch says: on the web page or GUI that typed it,
or on the console's machine in a build with sound.

### /notify
Send a notification: the Android app's, and the desktop's in the native and WebView GUIs
(see **On the Desktop** in the GUI chapter). It is titled with the world's name.

```
/notify <message>
```

Useful in action commands:
```
/notify Someone is paging you!
```

## Telnet Protocol Commands

See the **Telnet Features** chapter for background on MSSP/MSDP/GMCP.

### /info
Show what goes on behind the scenes: everything about a world's connection that is
normally hidden, and about Clay itself.

```
/info              # the current world
/info <world>      # another world
```

**What it covers:**
- **The world:** the address actually connected to, the encryption (TLS version and
  cipher) and certificate pin, how long it has been connected, the encoding in use, the
  auto-login type (never the password), the keepalive, when text last came and went, the
  bytes received and sent, and how much MCCP2 compression saved.
- **Telnet options:** each option and its state on both sides, with what was agreed.
  - NAWS shows the window size sent.
  - TTYPE shows Clay's answers, with the MTTS bits named.
  - CHARSET shows the agreed character set.
  - GMCP shows the packages announced and the messages received.
  - MSDP and MSSP show how many variables there are.
- **Negotiation log:** every negotiation with the time it happened, what the server sent
  (`<-`) and what Clay answered (`->`). It keeps the newest 200.
- **Prompts:** how prompts are found (GA/EOR from the server, or Clay's guess on a Timed
  Prompt world), and the current prompt.
- **The world's buffers:** lines kept and held by More, roughly what they take, and the line
  numbers used to keep clients in step.
- **Clay:** the version, how long it has run (through reloads), the program and settings
  files, CPU time.
- **Memory:** what the process uses now and at its peak, threads and open files, the output
  kept across worlds, TinyFugue's macros and variables, the archive (`scrollback.db`), the
  map file and the media cache.
- **Web server and clients:** the port, whether a password is set and easy to guess, the
  certificate's fingerprint (what a client shows at a first connection, to compare), and
  each client attached, with where it connects from, how long it has been attached and what
  it shows.

The console prints the report into the output area. The GUIs and the web page show it in a
window of its own. Copy puts it on the clipboard as text.

**Each interface adds a section about itself:**
- **The GUIs, the web page and the Android app:** what that window holds, and the script
  memory where the engine reports it.
- **A GUI or console attached to another machine's Clay:** its own process and memory too.

It is a snapshot: run `/info` again for a new one. A connection made before `/info` existed
(an older Clay that was reloaded into this one) has no negotiation log.

### /mssp
Show the current world's MSSP (MUD Server Status Protocol) data — name/value pairs the
server volunteers about itself (player count, uptime, genre, and so on).

```
/mssp
```

Says so if the server hasn't sent any (MSSP not negotiated on this connection, or
negotiated but nothing received yet).

### /msdp
Send an outbound MSDP (MUD Server Data Protocol) command to the current world.

```
/msdp <LIST|REPORT|UNREPORT|SEND> [target]
```

The verb is case-insensitive. A target is optional and, when given, is joined back into a
single value (e.g. `/msdp REPORT HEALTH MANA` sends `HEALTH MANA` as one target).

**Examples:**
```
/msdp LIST REPORTABLE_VARIABLES
/msdp REPORT HEALTH
```

Refuses with a message if MSDP was never negotiated on this connection.

Clay already sends `LIST REPORTABLE_VARIABLES` and reports back everything the server names
in its reply as soon as MSDP negotiates (see the **Telnet Features** chapter), so `/msdp
REPORT` by hand is mainly for a variable the automatic pass missed, or a server that doesn't
answer `LIST`.

### /stats
Show the current world's status display — every stat derived from GMCP `Char.*` packages and
MSDP variables received so far. Recognized vitals (health, mana, movement, experience, level)
come first, then everything else alphabetically. A value paired with its maximum by name
shape (`hp`/`maxhp`, `HEALTH`/`HEALTH_MAX`, and similar) renders as one current/maximum gauge
entry; anything else renders as a plain labelled value — unrecognized fields are always shown
rather than dropped, since there is no fixed schema to match them against.

```
/stats
```

Says so if the world hasn't sent any of this data yet. `/stats` only displays what has
already arrived — it doesn't request anything itself. The same data drives the console's
one-line status display above the separator bar and the collapsible status panel on web/GUI/
Android (see the **Interface Overview** and **Web Interface** chapters); both appear
automatically the moment any data arrives and disappear again on disconnect.

```
/stats hide     # hide the current world's status display, in every interface
/stats show     # show it again
```

`/stats hide` and `/stats show` (also `off` and `on`) set the world's own Status Panel switch,
the one in its editor. Settings has a Status Panel switch too, which hides the display for
every world; it shows only while both are on. Whether anything ever appears depends entirely on the MUD: GMCP `Char.*` and MSDP
are common on Diku-family servers, but MOOs and MUSHes generally implement neither, so
`/stats` — and the status line/panel — correctly stay empty there.

## Command Completion

When input starts with `/`, press `Tab` to cycle through matching commands:

- Matches internal commands (`/help`, `/disconnect`, etc.)
- Matches manual actions (actions with empty patterns)
- Case-insensitive matching
- Arguments after the command are preserved

**Example:**
```
/wo[Tab]        -> /worlds
/worlds -e[Tab] -> cycles through other /w commands
```

\newpage

