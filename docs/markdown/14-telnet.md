# Telnet Features

Clay includes comprehensive telnet protocol support for proper MUD server communication.

## Automatic Negotiation

Clay automatically handles telnet negotiation:
- Detects telnet mode when IAC sequences are received
- Responds appropriately to server requests
- Strips telnet sequences from displayed output

Clay is **fully reactive**: it never sends an unsolicited `WILL`/`DO` of its own. Every
option Clay supports — TTYPE, NAWS, CHARSET, GMCP, MSDP, MSSP, MCCP2, MSP — is negotiated
only after the server offers or requests it first. A server that never speaks first (the
norm on plain MUSH/MOO servers) simply never gets GMCP/MSDP/MSSP/MCCP2/CHARSET turned on,
because nothing on Clay's side asks — the same as real telnet clients like TinyFugue. This
also means Clay never sends any telnet bytes at all on connect or on a hot `/reload` of a
live socket until the server sends something first; a `/reload` that reconnects the telnet
reader mid-session produces no "Huh?"-style garbage on a world that isn't telnet-aware.

To see what was negotiated on a connection, and when, use `/info` (see the **Commands**
chapter): it lists every option's state on both sides and logs each negotiation.

## Supported Telnet Options

| Option | Code | Direction |
|--------|------|-----------|
| ECHO | 1 | Server-driven only. Clay answers the server's `WILL`/`WONT ECHO` unconditionally, but never asks for it itself. Drives password masking — see below. |
| SGA | 3 | Server → Clay. Clay accepts `WILL SGA` from the server; it never asks first. |
| TTYPE | 24 | Server → Clay. Clay answers `DO TTYPE` with `WILL TTYPE` and then answers `SB TTYPE SEND` with a 3-answer cycle — see below. Clay never offers `WILL TTYPE` unprompted. |
| EOR | 25 | Both directions, server-initiated only. Clay accepts `WILL EOR` from the server (the server will send EOR) and answers a `DO EOR` request (Clay will send EOR) — but never asks for it first, same as SGA. |
| NAWS | 31 | Server → Clay. Clay answers `DO NAWS` with `WILL NAWS` and reports window size. Clay never offers `WILL NAWS` unprompted. |
| CHARSET | 42 | Server → Clay. Clay accepts `WILL CHARSET` if the server offers it; Clay never asks `DO CHARSET` itself. |
| MSDP | 69 | Server → Clay, same pattern as CHARSET. |
| MSSP | 70 | Server → Clay, same pattern as CHARSET. |
| MCCP2 | 86 | Server → Clay, same pattern as CHARSET. Also see **Compression and Hot Reload** below. |
| MSP | 90 | Server → Clay, same pattern as CHARSET — subject to the world's **MSP Sound** setting; see **MSP (Sound Effects)** below for what this option actually covers. |
| GMCP | 201 | Server → Clay, same pattern as CHARSET. |
| MCP 2.1 | in-band, no option number | Not a telnet option at all — detected from ordinary text lines that begin with `#$#`. See **MCP (MUD Client Protocol)** below. |

Every option above is negotiated only when the server offers or requests it first (`WILL x`
answered with `DO x`, or `DO x` answered with `WILL x`); Clay never sends an unsolicited
`WILL`/`DO` of its own for any option.

### ECHO and Password Masking

`IAC WILL ECHO` — the server telling Clay it will handle echoing, the standard way a MUD
asks a client to stop echoing locally so a typed password isn't shown in the clear — now
actually masks input, not just the wire reply (`DO ECHO`):

- The input area shows `*` for every typed character instead of the real text
- Typed text is excluded from command history (no arrow-key recall)
- Typed text is excluded from the per-world session log
- Typed text is excluded from scrollback (not archived, not `/recall`-able)

Masking clears when the server sends `IAC WONT ECHO` (Clay answers `DONT ECHO`), or when
the world disconnects/reconnects. Web, GUI, and Android clients mask their own input the
same way, mirrored from the server's echo state.

`WONT ECHO` only ends the masking: it does not mark a prompt (see **Prompt Detection**
below).

### SGA (Suppress Go Ahead)

Accepts server's WILL SGA with DO SGA. Most modern MUDs use SGA for character-at-a-time
mode. Clay does not ask for it first.

### TTYPE (Terminal Type)

Clay offers to report its terminal type (`WILL TTYPE`) only when the server asks with
`DO TTYPE` — never unprompted.

When the server sends `SB TTYPE SEND`, Clay answers with a three-answer cycle that repeats
its last answer forever — the standard MTTS convention servers use to know when the
client's list has ended:

1. First request: the client name, `CLAY`
2. Second request: the terminal type — the `TERM` environment variable, uppercased, or
   `ANSI` if `TERM` is unset
3. Third and every later request: `MTTS <bitmask>`

The MTTS bitmask always reports ANSI, UTF-8, 256-color, and truecolor support (all
genuinely implemented in Clay's ANSI parser and renderer); it adds the SSL bit when the
connection is using TLS, and the screen-reader bit when Settings' **Screen Reader** is Broadcast to MUD
or Both (see the **Accessibility** chapter). Clay does not claim VT100 line-drawing, mouse
tracking, proxy, MNES, or MSLP support — none of those exist in Clay today.

### EOR (End of Record)

Alternative prompt marker, treated the same as GA:
- When received, text from last newline is identified as prompt
- Prompt is displayed at the start of input area

Clay accepts EOR in either direction (the server offering to send it, or the server asking
Clay to send it) but never asks for it first.

### NAWS (Negotiate About Window Size)

Reports window dimensions to the server:
- Sends smallest width × height across all connected clients
- Updates sent when terminal resizes
- Updates sent when web/GUI client dimensions change
- Dimensions tracked per-world, reset on disconnect

### CHARSET (RFC 2066)

Lets the server and Clay agree on a character encoding mid-connection. If the world's
Encoding setting is the default (UTF-8), Clay accepts whatever the server offers that it
understands. If the user explicitly chose Latin-1 or Fansi for this world, a same-session
CHARSET offer cannot silently override that choice: Clay accepts the offer only if it
includes the chosen encoding, and rejects it outright otherwise, rather than accepting
something the user didn't ask for and never actually switching to it.

### MSSP (MUD Server Status Protocol)

Server-volunteered status data (name, players online, uptime, genre, and so on) as
name/value pairs. Read-only — Clay has nothing to send back beyond accepting the option.
View the current world's MSSP data with `/mssp` (see the **Commands** chapter).

### MSDP (MUD Server Data Protocol)

Structured name/value data exchange with the server, including nested tables and arrays.
Clay both receives MSDP data pushed by the server and can send outbound MSDP commands with
`/msdp <LIST|REPORT|UNREPORT|SEND> [target]` (see the **Commands** chapter).

Every MSDP variable Clay receives also feeds the per-world status display — the console's
status line, the web/GUI/Android status panel, and `/stats` (see the **Interface Overview**,
**Web Interface**, and **Commands** chapters), except MSDP's own protocol bookkeeping
(`REPORTABLE_VARIABLES` and its siblings), which never becomes a stat.

Clay asks for this data itself rather than waiting on the server or on you: as soon as MSDP
negotiates, Clay sends `LIST REPORTABLE_VARIABLES` to ask what the server can report, then
sends a `REPORT` for everything named in the reply (capped at 100 variables, so a server
advertising an enormous list can't turn one reply into an unbounded burst of requests). This
is why MSDP data now shows up without needing to type `/msdp REPORT` by hand — that command
still exists for reporting something the automatic pass didn't catch, or for a server that
doesn't answer `LIST` at all.

### MCCP2 (MUD Client Compression Protocol v2)

Once the server activates compression (`IAC SB MCCP2 IAC SE`), all further data on the
connection is a zlib stream that Clay decompresses transparently.

**Compression and Hot Reload:** the zlib decompressor's sliding window lives only in the
running process's memory and cannot survive a hot reload's `exec`. So at a `/reload` Clay
first asks each compressed world's server to stop compressing (`IAC DONT MCCP2`), says
"Waiting for compressed (MCCP2) connection(s) to finish before reloading...", and reloads as
soon as every stream has ended, which takes a moment, or after 2 seconds at the most. The
reloaded Clay asks for compression again. A world whose server never ended its stream is
disconnected with an explanatory message — `Compressed (MCCP2) connection was closed during
reload. Use /worlds to reconnect.` — instead of being handed to a fresh process that would
otherwise try to parse compressed bytes as plaintext and show garbage. Use `/worlds` to
reconnect afterward.

### MSP (Sound Effects)

MSP (MUD Sound Protocol) triggers one-shot sound and music playback from `!!SOUND(...)`/
`!!MUSIC(...)` markers embedded in the server's text output. It is **not** a general music
system: there is no persistent background-score tracking, and MSP music is not restarted
when you switch away from and back to a world (unlike GMCP `Client.Media` audio, which
Clay does track and resume on world switch). A background world's `!!MUSIC(Off)`/
`!!SOUND(Off)` still silences anything already playing, but a fresh trigger on a world
you're not currently viewing is simply dropped, not queued for later.

Controlled by the per-world **MSP Sound** setting (World Editor; defaults on). Turning it
off means MSP does not exist as far as this world's connection is concerned: Clay never
asks the server for the option, and any `!!SOUND(...)`/`!!MUSIC(...)` text that arrives
anyway is left in the output exactly as sent (not recognized, not stripped, not played) —
this is deliberately different from "recognized but silenced."

### GMCP (Generic MUD Communication Protocol)

Structured JSON message exchange with the server, keyed by dotted package names (e.g.
`Char.Items`, `Room.Info`). Configure which packages to request per world with the GMCP
field in the World Editor. GMCP also carries server-driven sound/music via
`Client.Media.*`, which — unlike MSP — Clay does resume when you switch back to a world.

`Char.*` packages (e.g. `Char.Vitals`) feed the same per-world status display as MSDP does —
`/stats`, the console status line, and the web/GUI/Android status panel (see the **Commands**,
**Interface Overview**, and **Web Interface** chapters). `Room.Info` builds the world's map
(see **The Map**). The GMCP field defaults to `Client.Media 1, Char 1, Room 1`, so a new
world declares support for the whole `Char` and `Room` package families as well as media — a spec-following server has no reason to withhold `Char.*` data from a
client that asked for it this way. An existing world created before this default changed picks
it up automatically too, unless its GMCP field (World Editor) was already customised: the
upgrade only ever replaces a value that is *exactly* the old `Client.Media 1` default, so
nobody's own edit is silently overwritten. Whether `Char.*` data
actually arrives still ultimately depends on the MUD — some send it unprompted to any
GMCP-enabled client regardless of what was requested, others honor only specific sub-packages
rather than the whole family, and a MOO/MUSH implementing no GMCP at all sends none either way.
GMCP itself is a Diku-family convention — MOOs and MUSHes generally don't
implement it at all, so the status display correctly never appears on those.

### MCP (MUD Client Protocol)

MCP 2.1 is not a telnet option — it is detected from ordinary output lines that begin with
`#$#`, mainly seen on MOO-family servers. Controlled by the per-world **MCP Edit** setting
(World Editor; defaults on); when on, Clay implements the core MCP 2.1 handshake/framing
and the `dns-org-mud-moo-simpleedit` package, which makes `@edit` open a real text editor
instead of dumping verb source into the scrollback. Turning it off makes Clay ignore
`#$#`-prefixed lines completely — they display as plain text instead of being parsed.

Every MCP message after the initial handshake must carry Clay's own per-connection
authentication key; a message with a wrong or missing key is treated as unauthenticated and
hidden rather than acted on, so another player's chat text that happens to contain `#$#`
can't forge protocol messages.

**MCP does not survive a hot reload.** Unlike MCCP2, a `/reload` does not disconnect an
MCP-enabled world — the socket itself survives the `exec` fine — but the MCP handshake
state (the per-connection key, any in-progress multiline edit) lives only in the old
process's memory and is gone afterward. MCP silently stops working for that world until it
reconnects; there is no automatic re-handshake, because the server has no reason to resend
its one-time invite mid-session. This is a known, deliberate scope limit, not a bug.

### Pueblo

Pueblo is the link protocol of the MUSH family (PennMUSH, TinyMUX, TinyMUSH). It is not a
telnet option: the game announces it with a line when you connect
(`This world is Pueblo 1.10 Enhanced.`), Clay answers (`PUEBLOCLIENT 2.50 md5="..."`), and
from then on the game marks up its text. Clay turns the markup into what you see:

| The game sends | You get |
|---|---|
| A command link (an exit, an object: `xch_cmd`) | A link that sends the game that command |
| A web link (`href`) | A link that opens in your browser |
| A picture (`img src`) | The picture, in the GUI, the web client and the Android app; a link on the console |
| Bold, italic, underline, colours, headings | The same, as ordinary colour codes |
| Line breaks, rules, lists | Lines, a row of dashes, `*` items |

**Using a command link.** In the GUI, the web client and the Android app, click or tap it;
with a mouse, the pointer over it shows the command and the game's hint first. On the
console, and in every other interface too, there is link mode: `/links` or `Esc-k` (see
**/links** in the Commands chapter). A link's command goes to the game exactly as the game
wrote it. It is the game's text, not yours, so Clay never reads it as one of its own
commands: a link whose command is `/quit` sends the game the text `/quit`.

**Pictures.** A picture is on a line of its own, never enlarged, and at most 16 rows high
and as wide as the output; click it to open the whole picture in the browser. Each program
fetches a picture itself, from the address the game gave, when its line is first shown, so
that host sees your address as any web site would. An `http://` picture cannot be drawn by
a page loaded over `https://` or by the Android app (the browser and Android refuse it);
there, and when a picture cannot be loaded, it is a link. Addresses inside your own network
are never fetched.

**Logging in.** A game takes Clay's answer at its login screen (a MOO takes it nowhere
else), so a world that logs in by itself waits a moment for the game's first words before
it sends the login: a fraction of a second. PennMUSH says nothing until spoken to, so
there the login goes first and the room you arrive in is plain; links start with the next
thing the game sends.

**The switch.** Edit World has a **Pueblo** switch for MUD worlds, beside Use SSL, **off by
default**: a new world and every world saved before the switch was added have it off, so
turn it on for each game you want links and pictures from. Off, the
game's announcement is left unanswered, the login is sent at once as it always was, and
the game sends plain text; a connection that
has already switched stays as it is until it closes. `/info` has a Pueblo row saying where
the connection stands. The web front (`clay_web`) does not offer Pueblo to its visitors.

**Triggers, the log and the archive** see the text, not the markup: an action matching
`^Obvious exits:` works the same with Pueblo on. Links in scrollback stop being links when
Clay starts cold (a hot `/reload` keeps them).

**Not done:** Pueblo's sound, panes, forms and image maps, and switching old links off
when the game clears its page (an old link stays usable and the game answers it).

## Not Supported

Clay does not implement MXP (MUD eXtension Protocol) or MSLP (MUD Simple Link Protocol).
Links that send a command exist in Clay now, for Pueblo (above), which says outright where
a link begins and ends. MSLP was not built because it reinterprets plain underline styling
as a clickable command by convention alone, which risks misfiring on any MUD that underlines
ordinary text for emphasis.

## Prompt Detection

Clay detects prompts using telnet GA (Go Ahead) or EOR (End of Record), and nothing else:
`IAC WONT ECHO` is not a prompt marker (some servers send it at the top of their welcome
screen, and the text in front of it was once taken for a prompt). A GA or EOR that arrives
on its own, after the line it marks has already arrived, still marks that line. A plain
`MUD` world never guesses a prompt from timing; only a **MUD - Timed Prompt** world does
(see below), or any MUD world while TinyFugue's `%lp` is on.

### How It Works

1. Server sends output ending with IAC GA or IAC EOR
2. Text after the last newline is identified as the prompt
3. Prompt is stored per-world
4. Prompt is displayed at the start of the input area (cyan)
5. Prompt is NOT shown in output area

### Prompt Handling

- Trailing spaces are normalized: stripped, then one space added
- ANSI codes in prompts are preserved
- A marker with nothing visible before it (a bare GA after a newline, or only spaces
  or colour codes, such as a trailing `ESC[0m` after unsolicited output) leaves the
  current prompt in place and is not counted for auto-login
- Cursor positioning uses visible prompt length
- Prompt cleared when user sends a command

### Auto-Login Prompt Detection

When Auto Login is set to "Prompt" or "MOO Prompt":
- First telnet prompt: Username sent automatically
- Second telnet prompt: Password sent automatically
- MOO Prompt third prompt: Username sent again

The first answer goes only in the first 5 seconds after the connection opens, and each
later one only within 3 lines of the one before (blank lines not counted; neither is text
the server sent together with the prompt just answered, such as a welcome banner); a step
too late ends the login. "String Match" and "Custom" answer lines by what they say instead
of counting prompts, under the same rules - see Settings, Authentication Settings.

Prompts that are auto-answered are cleared from the input area. So is a prompt answered
by a line typed in any interface: every attached interface clears it. A timed prompt answered
this way goes into the output as a line once the server replies (see Timed Prompts below).

### Timed Prompts (MUD - Timed Prompt worlds)

Some MUDs never send GA or EOR — Aardwolf's login prompt cannot, because the option that
would enable it belongs to a character that does not exist until after login. For those,
set the world type to **MUD - Timed Prompt**. Clay then holds a line the server leaves
unfinished and, if nothing further arrives within the world's *Prompt wait* (default
1000 ms), treats it exactly like a marked prompt: shown in the input area and counted for
`Prompt`/`MOO_prompt` auto-login. A marked prompt, if the server ever sends one, always
takes precedence.

A timed prompt is a guess, so Clay never takes its text out of the output:

- **The server sends more** (any visible text, or a new line): the guess is over. The
  prompt clears from the input area, and the text joins the line it belongs to. A line
  that only paused part-way therefore ends up whole in the output, and a real prompt
  followed by other text (chat arriving at the prompt) shows as a line of its own.
- **You answer it** (you or a script send a line, or auto-login does): it was a real
  prompt. When the server next sends something, the prompt's text goes into the output
  as a line of its own, ahead of the reply. That line is shown and logged but not matched
  by actions or triggers, since it was already handled as the prompt.
- A colour code with no text leaves the guess as it is.

A guess can still show briefly as the prompt for a line that was only arriving slowly;
raise the wait if that happens often. A GA or EOR prompt, once the server sends one, stops
the guessing for the rest of the connection (the server marks its prompts). Plain `MUD`
worlds never guess.

## Keepalive

Configurable keepalive prevents idle disconnection:

### When Sent

- Every 5 minutes of inactivity (no data sent)
- Only when in telnet mode
- Per-world timing

### Keepalive Types

Configure in World Settings:

| Type | Behavior |
|------|----------|
| NOP | Sends telnet NOP command (IAC NOP) |
| Custom | Sends your custom command |
| Generic | Sends `help commands ###_idler_message_<rand>_###` |

### Custom Keepalive

Set "Keep alive" to "Custom" and configure "Keep alive cmd":

```
# Example custom keepalive: the reply is gagged
help ##rand##
```

`##rand##` becomes `###_idler_message_<rand>_###` (a new number each time), and the MUD's
reply holding it is gagged. Without `##rand##` the command is sent as typed and nothing is
gagged; the world editor warns about it. For a MUD whose reply doesn't repeat the command,
tick **Gag Text** and give text from the reply: a line holding it within 30 seconds
of the keepalive is gagged as well (case and colour codes ignored). A gagged reply is
kept, not dropped: F2 (Show Tags) shows it, in every interface. See
[Settings](08-settings.md#keep-alive-settings).

The generic option sends a command that:
- Works on most MUDs (help commands)
- Includes random text to avoid pattern detection
- Produces minimal server output

## Timing Fields

Track connection activity:

| Field | Description |
|-------|-------------|
| last_send_time | When user last sent a command |
| last_receive_time | When data was last received |

These are:
- Initialized on connect
- Reset after /reload
- Used to calculate keepalive timing
- Shown in `/connections` output

## Line Buffering

Clay properly buffers incoming data:

### Safe Splitting

- `find_safe_split_point()` checks for incomplete sequences
- ANSI CSI sequences not split mid-sequence
- Telnet commands not split mid-command
- Remaining buffer flushed on connection close

### Partial Lines

Lines without trailing newlines (e.g., prompts) are handled specially:
- Held back until the line completes — or, on a **MUD - Timed Prompt** world, also shown
  as the prompt once the world's Prompt wait passes with nothing further arriving (it
  stays held for the output, see "Timed Prompts" above)
- `partial_line` tracks incomplete lines
- When more data arrives, the line is updated in-place
- Prevents duplicate lines from TCP read splitting

## Telnet Sequences

### Common Sequences

| Sequence | Name | Purpose |
|----------|------|---------|
| IAC GA | Go Ahead | End of output, prompt follows |
| IAC EOR | End of Record | Alternative prompt marker |
| IAC NOP | No Operation | Keepalive |
| IAC WILL x | Will | Server offers option x |
| IAC WONT x | Won't | Server refuses option x |
| IAC DO x | Do | Client should enable option x |
| IAC DONT x | Don't | Client should disable option x |
| IAC SB ... IAC SE | Subnegotiation | Option-specific data |

### IAC Values

- IAC: 255 (0xFF)
- WILL: 251
- WONT: 252
- DO: 253
- DONT: 254
- SB: 250
- SE: 240
- GA: 249
- EOR: 239
- NOP: 241

## Troubleshooting

### No Prompt Detected

1. Verify MUD server sends GA or EOR
2. Check telnet mode is active (server sends IAC sequences)
3. Some MUDs require explicit telnet negotiation
4. If the MUD simply never marks its prompts, set the world type to **MUD - Timed
   Prompt** and adjust its Prompt wait (see "Timed Prompts" above)

### Wrong Terminal Type

1. Check TERM environment variable
2. Set explicitly: `TERM=xterm-256color ./clay`

### Disconnected for Idling

1. Enable keepalive in World Settings
2. Try different keepalive type
3. Reduce the 5-minute interval may require code change

### Garbled Output

1. Check character encoding in World Settings
2. Try Latin1 for older MUDs
3. Try Fansi for BBS-style output

\newpage

