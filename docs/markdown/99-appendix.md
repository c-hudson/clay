# Appendices

## A. Character Encodings

### UTF-8

Standard Unicode encoding (default):
- Full Unicode character support
- Variable-width encoding (1-4 bytes per character)
- Most compatible with modern systems

### Latin1 (ISO-8859-1)

Western European encoding:
- 256 characters (single byte)
- Direct byte-to-Unicode mapping
- Common for older MUDs

### Fansi (CP437)

IBM PC character set:
- Box drawing characters: ─│┌┐└┘├┤┬┴┼
- Block elements: ░▒▓█ (the GUIs and the web page draw the shades ░▒▓ as dots of the text colour over the background, as a terminal does)
- Line drawing symbols, and CP437's symbols for the control bytes (☺♥♦♣♠ ♫☼►◄ ...)
- Common for BBS-style MUDs

The bytes that are real controls on a MUD connection stay controls: BEL (7), BS (8), TAB (9), LF (10), CR (13) and ESC (27). Byte 14 is ♫, except where it ends an ANSI music sequence (`ESC[M...` or `ESC[N...`), where it ends the tune instead.

## B. WebSocket Protocol

Clay's WebSocket server uses JSON messages for communication.

### Message Types (Client → Server)

```json
{"type": "AuthRequest", "password_hash": "<sha256>"}
{"type": "SendCommand", "world": "name", "command": "text"}
{"type": "SwitchWorld", "world": "name"}
{"type": "ConnectWorld", "world": "name"}
{"type": "DisconnectWorld", "world": "name"}
{"type": "MarkWorldSeen", "world": "name"}
{"type": "Ping"}
```

### Message Types (Server → Client)

```json
{"type": "AuthResponse", "success": true}
{"type": "InitialState", "worlds": [...], "settings": {...}}
{"type": "ServerData", "world": "name", "data": "text", "timestamp": 123}
{"type": "WorldConnected", "world": "name"}
{"type": "WorldDisconnected", "world": "name"}
{"type": "WorldSwitched", "world": "name"}
{"type": "PromptUpdate", "world": "name", "prompt": "text"}
{"type": "UnseenCleared", "world": "name"}
{"type": "UnseenUpdate", "world": "name", "count": 5}
{"type": "ActivityUpdate", "count": 2}
{"type": "Pong"}
```

### Authentication Flow

1. Client connects to WebSocket
2. If IP is whitelisted, server sends InitialState immediately
3. Otherwise, client sends AuthRequest with SHA-256 hash of password
4. Server responds with AuthResponse
5. On success, server sends InitialState

### Password Hashing

```javascript
const hash = await crypto.subtle.digest('SHA-256',
    new TextEncoder().encode(password));
const hashHex = Array.from(new Uint8Array(hash))
    .map(b => b.toString(16).padStart(2, '0'))
    .join('');
```

## C. Configuration File Format

Settings are stored in `~/.clay/settings.dat` (`~/clay/settings.dat` on Windows), an
INI-like file Clay rewrites whenever a setting is saved. The listings below show the
common keys as Clay writes them; it writes more than these, and a key it doesn't know is
ignored.

### Global Section

```ini
[global]
more_mode=true
spell_check=true
temp_convert=false
world_switch_mode=Unseen First
input_height=3
input_height_phone=3
input_height_tablet=3
input_height_desktop=3
theme=dark                          # the console's: dark or light
gui_theme=dark                      # dark, light, dark-new or light-new: a [theme:name] in theme.dat
tts_mode=off                        # the console's own: off, local, kokoro or edge
tts_speak_mode=all                  # all or limit
tts_voice=af_heart                  # the Kokoro voice (/tts voices)
tts.app-android.mode=local          # another interface's own (program-os, or console-remote)
tts.app-android.speak_mode=all
tts.app-android.voice=af_heart
picture_host=catbox                 # catbox, sxcu, x0 or tmpfiles, each also +short; or off
http_enabled=false                  # the web server (Port in /web: false is Disabled)
http_port=9000
web_path=clay
websocket_password=ENC:...          # the web password, encrypted
websocket_allow_list=192.168.1.100,192.168.1.101
websocket_cert_file=/path/to/cert.pem
websocket_key_file=/path/to/key.pem
remote_initial_lines=100            # Remote Lines
ssh_pipe=false
```

### World Sections

```ini
[world:MyMUD]
world_type=mud
hostname=mud.example.com
port=4000
user=username
password=ENC:...
use_ssl=true
log_enabled=false
encoding=utf8
auto_connect_type=Connect
keep_alive_type=NOP
keep_alive_cmd=
```

Passwords, tokens and the web password are stored encrypted (`ENC:` and base64) with the
key in `secure.key` beside the file, so a settings.dat copied to another machine brings
no passwords with it; a value typed in by hand as plain text is read as it is and
encrypted at the next save.

A Custom keepalive's Gag is `keep_alive_gag_enabled=true` (written only when ticked) and
`keep_alive_gag=<text>`. A world with ANSI Music on has `ansi_music=true` (written only when
on). An older file's `[global]` `tls_proxy_enabled`, `ansi_music_enabled` and
`update_newest` are read and dropped: the TLS proxy is always used, ANSI Music is each
world's, and `/update --newest` asks for an alpha.

Slack/Discord worlds use `discord_token`, `discord_guild` (Server), `discord_channel`
(Send To), `discord_channels` (Show Only), `slack_token` (bot, `xoxb-`), `slack_app_token`
(`xapp-`), `slack_workspace`, `slack_channel` and `slack_channels`; tokens are stored
encrypted. `chat_settings_version`, written for Slack and Discord worlds only, records
which chat-settings model the world uses: a chat world without it is from before the
server-per-world model and is upgraded once on load (its old channel becomes both Send
To and Show Only, so it looks the same). The legacy `discord_dm_user` key is folded into
Send To/Show Only by that upgrade. MUD and shell worlds have nothing to upgrade and never
carry the key.

`world_type` is one of `mud`, `mud_timed_prompt`, `slack`, `discord` or `shell` (absent
means `mud`). `prompt_wait_ms` (default 1000) applies to `mud_timed_prompt` worlds and is
written only when changed from the default. For a `shell` world the `hostname` key holds
the optional command to run instead of the login shell (see
[Shell worlds](23-shell-worlds.md)).

### Value Types

| Type | Format | Example |
|------|--------|---------|
| Boolean | `true`/`false` | `more_mode=true` |
| Integer | Decimal number | `port=4000` |
| String | Plain text | `hostname=mud.example.com` |
| Name | One of a fixed set, case ignored | `encoding=utf8` |

### Encoding Values

- `utf8` - UTF-8 (default)
- `latin1` - ISO-8859-1
- `fansi` - CP437

### Auto-Login Types

- `Connect` - Send "connect user password"
- `Lines` - Send the user and password as two lines
- `Prompt` - Answer the game's login prompts
- `MOO_prompt` - Prompt, then the user again at the third prompt
- `String_match` - Answer the lines asking for a character/user name and a password
- `Custom` - The same with the world's `login_user_match` and `login_password_match`
  patterns (`*` any text, `?` one character, any case)
- `None` - No login

### Keepalive Types

- `NOP` - Telnet NOP
- `Custom` - Custom command
- `Generic` - Generic help command
- `None` - No keepalive

### World Switch Modes

- `Unseen First` - Priority to worlds with unseen output
- `Alphabetical` - Alphabetical order

## D. Command Reference

### Slash Commands (/)

| Command | Description |
|---------|-------------|
| `/help` | Open help popup |
| `/quit` | Exit Clay |
| `/worlds` | Open world selector |
| `/worlds <name>` | Connect to world |
| `/worlds -e [name]` | Edit world |
| `/worlds -l <name>` | Connect without auto-login |
| `/connections`, `/l` | List connections |
| `/disconnect`, `/dc` | Disconnect current world |
| `/send [opts] <text>` | Send text to world(s) |
| `/setup` | Open global settings |
| `/web` | Open web settings |
| `/actions` | Open actions editor |
| `/reload` | Hot reload |
| `/testmusic` | Test ANSI music |
| `/say <text>` | Speak text aloud |
| `/tts [install\|voices\|...]` | Text-to-speech status and the Kokoro voice files |
| `/notify <msg>` | Send notification (Android, desktop GUIs) |
| `/gag` | In actions: hide matched line |

### TF Commands

TinyFugue's commands start with `/`, like Clay's own (there is no `#` prefix). The
**TinyFugue Commands** chapter describes each.

| Command | Description |
|---------|-------------|
| `/set var val` | Set variable |
| `/unset var` | Remove variable |
| `/let var val` | Local variable |
| `/echo msg` | Display message |
| `/send text` | Send to MUD |
| `/expr expr` | Evaluate expression |
| `/test expr` | Boolean test |
| `/if ... /endif` | Conditional |
| `/while ... /done` | While loop |
| `/for ... /done` | For loop |
| `/def name = body` | Define macro |
| `/undef name` | Remove macro |
| `/list [pat]` | List macros |
| `/bind key = cmd` | Key binding |
| `/load file` | Load script |
| `/save file` | Save macros |

## E. ANSI Color Codes

### Standard Colors (0-7)

| Code | Color |
|------|-------|
| 0 | Black |
| 1 | Red |
| 2 | Green |
| 3 | Yellow |
| 4 | Blue |
| 5 | Magenta |
| 6 | Cyan |
| 7 | White |

### Bright Colors (8-15)

Add 8 to standard color number.

### 256-Color Mode

```
ESC[38;5;<n>m    # Foreground
ESC[48;5;<n>m    # Background
```

Where n is:
- 0-7: Standard colors
- 8-15: Bright colors
- 16-231: 6x6x6 color cube
- 232-255: Grayscale

### True Color (24-bit)

```
ESC[38;2;<r>;<g>;<b>m    # Foreground
ESC[48;2;<r>;<g>;<b>m    # Background
```

## F. Telnet Protocol Reference

### IAC Commands

| Value | Name | Purpose |
|-------|------|---------|
| 255 | IAC | Interpret As Command |
| 254 | DONT | Refuse option |
| 253 | DO | Request option |
| 252 | WONT | Refuse to perform |
| 251 | WILL | Agree to perform |
| 250 | SB | Subnegotiation begin |
| 249 | GA | Go Ahead |
| 241 | NOP | No Operation |
| 240 | SE | Subnegotiation end |
| 239 | EOR | End of Record |

### Option Codes

See the **Telnet Features** chapter for which direction Clay negotiates each of these in
(accepted from the server, offered by Clay, or both).

| Value | Name | Description |
|-------|------|-------------|
| 1 | ECHO | Echo (drives password masking) |
| 3 | SGA | Suppress Go Ahead |
| 24 | TTYPE | Terminal Type |
| 25 | EOR | End of Record |
| 31 | NAWS | Window Size |
| 42 | CHARSET | Character Set (RFC 2066) |
| 69 | MSDP | MUD Server Data Protocol |
| 70 | MSSP | MUD Server Status Protocol |
| 86 | MCCP2 | MUD Client Compression Protocol v2 |
| 90 | MSP | MUD Sound Protocol |
| 201 | GMCP | Generic MUD Communication Protocol |

MCP (MUD Client Protocol) 2.1 has no telnet option number — it is an in-band protocol
detected from `#$#`-prefixed text lines. See the **Telnet Features** chapter.

\newpage

