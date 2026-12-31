//! Help popup definition
//!
//! Displays help content with keyboard shortcuts and commands.
//! Supports topic-specific help via /help <topic>.

use crate::popup::{
    Button, ButtonId, Field, FieldId, FieldKind, PopupDefinition, PopupId, PopupLayout,
};

// Field IDs
pub const HELP_FIELD_CONTENT: FieldId = FieldId(1);

// Button IDs
pub const HELP_BTN_OK: ButtonId = ButtonId(1);

/// The first page of `/help` (no topic). The only copy: TF's `cmd_help` answers a bare
/// `/help` with it too, which is what an SSH console and the server's other routes show.
pub const HELP_LINES: &[&str] = &[
    "Getting Started:",
    "  /world               - World selector: add, edit, connect",
    "  /world <name>        - Connect/switch to a world",
    "  /dc                  - Disconnect from current world",
    "  /connections         - Show all connected worlds",
    "  /info                - Behind the scenes: telnet, memory, ...",
    "  /quit                - Exit Clay",
    "",
    "Keys:",
    "  PgUp / PgDn          - Scroll through output history",
    "  Esc-Left / Esc-Right - Switch connected worlds",
    "  ^A Space             - Shell worlds and back",
    "  Ctrl-P / Ctrl-N      - Command history",
    "  Tab                  - Page down; at the bottom, release held output",
    "  Shift-Tab            - Move to the other pane (/split)",
    "  Esc-e                - Open the emoji picker",
    "",
    "Basic Configuration:",
    "  /setup               - Settings (more mode, TTS, display, ...)",
    "  /web                 - Web server / remote access settings",
    "  /reach               - How other devices can reach this Clay",
    "  /actions             - Manage triggers and actions",
    "",
    "For more help:",
    "  /help commands       - List of commands",
    "  /help functions      - List of functions",
    "  /help <command>      - Help on a specific command (e.g. /help def)",
    "  /help keys           - Keyboard bindings (short list)",
    "  /help web            - Remote access, and the browser editors",
    "  /help clay           - Command-line options",
];

/// Topic-specific help content for Clay commands.
/// Returns None if the topic is not a Clay command (might be a TF command).
pub fn get_topic_help(topic: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = match topic {
        "worlds" | "world" => vec![
            "/worlds                    Open world selector popup",
            "/worlds <name>             Switch to a world, connecting it",
            "/worlds <host> <port>      Connect to a host/port (temp world)",
            "/worlds -e [name]          Edit a world (the current one if no",
            "                           name; a new name makes a new world)",
            "/worlds -l <name>          Connect without auto-login",
            "/worlds -b <name>          Connect in the background",
            "/worlds -x <host> <port>   Use SSL (a named world uses its own",
            "                           SSL setting)",
            "/world activity (or act)   Other worlds' new lines as they",
            "                           arrive (/help activity)",
            "",
            "/world is the same command (TinyFugue's name for it).",
            "-q, -n and -f are accepted, not distinct.",
            "",
            "A world's name is one word: no spaces (My_World, not",
            "My World). A name saved with a space is renamed so.",
            "",
            "The world selector shows all worlds with columns:",
            "  World name, Hostname, Port, User",
            "",
            "Controls in world selector:",
            "  Up/Down - Navigate    Enter - Connect",
            "  Tab - Cycle buttons   Esc - Close",
            "  Type to filter        F - Focus filter",
            "  A Add  E Edit  D Delete  O Connect  C Cancel",
        ],
        "shell" => vec![
            "/shell                     Go to the shell world",
            "/sh                        The same (/sh <command> runs",
            "                           a command: /help sh)",
            "",
            "Switches to the world named \"shell\", a terminal on the",
            "machine Clay runs on. When there is no such world it is",
            "made: a Shell world running your login shell (change its",
            "Command with /worlds -e shell). When its shell isn't",
            "running, it is started; when it is, /shell only switches.",
            "",
            "Keys go to the terminal there; the switch-world keys still",
            "switch. A world named shell that isn't a Shell world is",
            "left alone. Not in a Clay built without shell worlds, such",
            "as the Android app's own server.",
            "",
            "Hide (a shell world's, in its editor): never switched to by",
            "the switch-world keys, not in the tabs, world menu,",
            "/connections or Recent Worlds, and never activity. /sh goes",
            "to it (the world named shell, else a hidden shell world),",
            "as do its name and the World Selector.",
        ],
        "disconnect" | "dc" => vec![
            "/disconnect (or /dc) [<world>|-ALL]   Disconnect a world",
            "",
            "With no argument, disconnects the current world. Given a world",
            "name, disconnects that world instead. Given -ALL (case-",
            "insensitive), disconnects every connected world.",
            "A world still connecting has its attempt stopped.",
        ],
        "connections" | "l" | "listsockets" => vec![
            "/connections (or /l)       List connected worlds, and those",
            "                           still connecting",
            "/listsockets [-s] [-S<field>] [<name>]  Same table, more options",
            "",
            "Shows a table with columns:",
            "  SSH     SSH: the connection uses TLS (PRX: through the",
            "          reload proxy)",
            "  World   * marks the current world",
            "  Unseen  Lines you haven't seen ([ Pending ] while the",
            "          world is still connecting)",
            "  Last    Since the last line received / sent",
            "  KA      Since the last keepalive / until the next",
            "  Buffer  Lines held for the world",
            "",
            "/listsockets -s prints one world name per line instead;",
            "-S<field> sorts by name/host/port/character/lines/idle.",
            "<name> lists only worlds whose name contains it.",
            "-n, -m and -T are accepted, not distinct.",
        ],
        "server" => vec![
            "/server                    This machine's default server (Settings > Remote)",
            "/server <host[:port]>      Attach to a remote Clay server",
            "/server <host> <port>      Attach to a remote Clay server",
            "/server --close            Detach and become an independent master",
            "/server --cancel           Cancel a pending confirmation",
            "",
            "Bare, it opens the Remote Server page: the Clay that `clay`,",
            "`clay --gui` and `clay --console` on this machine attach to",
            "when no Clay with its SSH Pipe on is running here, with its",
            "login - kept on this machine, the password and key encrypted,",
            "never sent to the Clay you're attached to. `--standalone`",
            "runs this machine's own Clay all the same.",
            "",
            "Relaunches this process as a remote client of the given Clay",
            "server (like starting with --console=host:port / --gui=host:port).",
            "From a master, this disconnects its own server and any connected",
            "worlds, so it asks for confirmation (repeat the command within",
            "15s to confirm). /server --close reverses this, detaching from",
            "whatever server you're attached to and starting a fresh,",
            "independent master. Only available from local console/GUI input.",
        ],
        "notify" => vec![
            "/notify <message>",
            "",
            "Send a notification, titled with the world's name: the",
            "Android app's, and the desktop's in both GUIs.",
            "Can be used in action commands: /notify Page from $1",
        ],
        "actions" => vec![
            "/actions                   Open the actions list",
            "/actions -w<world>         Only a world's actions (-w <world>",
            "                           too; the World field holds it,",
            "                           whole or in part)",
            "/actions <name>            Edit that action",
            "/actions zmc_*             * and ? are wildcards: the one",
            "                           match is edited, several listed",
            "",
            "Actions match incoming MUD output and execute commands.",
            "  Pattern: regex or wildcard (empty = manual-only)",
            "  Command: semicolon-separated, $1-$9 for captures",
            "  /gag in commands hides matched line",
            "  /substitute <text> shows the matched line as <text>",
            "    ($0-$9 in their colours); F2 shows it as it came,",
            "    /recall -ao searches it as it came",
            "  Enable 'Startup' to run on Clay start/reload",
        ],
        "setup" | "settings" | "setting" => vec![
            "/setup                     Open global settings",
            "/settings, /setting        The same",
            "",
            "Settings: more mode, spell check, temp convert, world",
            "switching, debug, input height, clear input on send,",
            "editor side, ZWJ, status line, new indicator, text",
            "reveal, screen reader, TTS engine, archive, log input,",
            "wrap space, picture host, separator style.",
            "Ctrl+Left/Right (or Ctrl+Space) on a setting each",
            "interface keeps for itself marks it [All]: Save then",
            "sets it for every interface.",
            "Import copies another Clay's settings (/help import).",
            "The ? button explains each one.",
        ],
        "web" => vec![
            "/web                       Web server settings",
            "/reach                     How other devices can reach this Clay",
            "",
            "One web server for the web page, the GUIs, the phone app",
            "and remote consoles: TLS for other devices, plain on this",
            "machine. /web sets its Port (or Disabled), Web Path,",
            "Remote Lines, Password, allow list, your own certificate",
            "and the Auth Key. Remote Access (also /reach) shows",
            "how other devices reach this Clay: addresses, firewall,",
            "router mapping.",
            "",
            "Browser editors, once /web has a port and a password:",
            "  http://localhost:<port>/theme-editor     GUI colours",
            "  http://localhost:<port>/action-editor    Actions",
            "  http://localhost:<port>/keybind-editor   Key bindings",
            "From another device: https://<host>:<port>/<web path>/...",
            "(/reach shows the port and addresses). The web page and",
            "the GUIs open all three from Settings.",
        ],
        "menu" => vec![
            "/menu                      Open the console's menu",
            "",
            "Lists every window and popup the console can open",
            "without anything more from you. Console only: the",
            "web and GUI interfaces have their \u{2630} menu.",
        ],
        "flush" => vec![
            "/flush                     Clear output buffer",
            "",
            "Clears the output buffer for the current world.",
        ],
        "dump" => vec![
            "/dump [-w world] [-n lines] Dump scrollback to file",
            "",
            "Writes Clay's state and every world's output buffer",
            "to dump.log in Clay's directory, on the machine Clay",
            "runs on. -w writes only that world; -n only the last",
            "that many lines of each world written. The space",
            "after -w and -n is optional.",
            "Example: /dump -w mymud -n 200",
        ],
        "info" => vec![
            "/info [world]              What goes on behind the scenes",
            "",
            "For the current world (or the world named): its connection",
            "(address, encryption, traffic, compression), every telnet",
            "option and how it was negotiated, a log of the negotiation,",
            "how prompts are found, and its buffers. Then Clay itself:",
            "version, process, memory use, the archive and map files,",
            "and the web clients attached. The console prints it; a GUI",
            "or the web page shows it in a window, with its own process",
            "and memory too when it is attached to another machine. A",
            "snapshot: /info again gives a new one.",
        ],
        "mssp" => vec![
            "/mssp                      Show MSSP server status",
            "",
            "Shows the current world's MSSP (telnet option 70) status",
            "listing - name/value pairs like NAME, PLAYERS, UPTIME,",
            "CODEBASE - as reported by the server. Read-only: MSSP is",
            "server -> client only, so there is nothing to send.",
        ],
        "stats" => vec![
            "/stats                     Show the current world's status display",
            "/stats hide|show           This world's Status Panel switch",
            "",
            "Shows every stat derived from GMCP Char.* packages and MSDP",
            "variables - vitals like HP/MP first, then everything else.",
            "A paired current/maximum (e.g. hp/maxhp) shows as one gauge",
            "entry. Shown only when the MUD has sent this data; nothing is",
            "requested. The console shows a one-line summary above the",
            "input area (the GUIs a panel) while this world's switch and",
            "/setup's Status Line are both on. hide/show (also off/on)",
            "set this world's switch, as the panel's x does in a GUI.",
        ],
        "msdp" => vec![
            "/msdp <LIST|REPORT|UNREPORT|SEND> [target]",
            "                           Send an MSDP command",
            "",
            "Sends an MSDP (telnet option 69) command to the current",
            "world. LIST targets: COMMANDS, LISTS,",
            "CONFIGURABLE_VARIABLES, REPORTABLE_VARIABLES,",
            "SENDABLE_VARIABLES, REPORTED_VARIABLES.",
            "Refused (with a message) if MSDP was never negotiated.",
            "Example: /msdp REPORT HEALTH",
        ],
        "note" | "notes" => vec![
            "/note [file]               Open split-screen editor",
            "/note -l                   List the worlds' notes",
            "",
            "Opens a notes editor. With no args, opens per-world",
            "notes. With a filename, opens that file for editing.",
            "Ctrl+S saves and closes, Esc closes without saving,",
            "Ctrl+Space moves between the editor and the input.",
            "Every interface has all three. A file is always on",
            "the main instance's machine: a remote console, the",
            "web page, the GUI and the app edit the server's.",
        ],
        "help" | "tfhelp" => vec![
            "/help [topic]              Show help",
            "",
            "Without a topic, shows the first help page.",
            "With a topic, shows help for that specific command.",
            "/tfhelp is the same command.",
            "",
            "Works for both Clay and TF commands:",
            "  /help worlds     - World management commands",
            "  /help def        - TF macro definition",
            "  /help functions  - TF expression functions",
            "  /help send       - Send command details",
            "",
            "A topic Clay doesn't cover comes from TinyFugue's help",
            "file when tf is installed (/help intro, /help kecho).",
            "Those topics are case-sensitive, as in TF.",
        ],
        // Every option a user types (user request 2026-11-17: `clay -h`, main.rs
        // CLI_USAGE, keeps the common ones). The internal ones (--reload, --crash,
        // --tls-proxy=, --gui-snapshot=, --gui-verify) stay out; a test pins the rest.
        "clay" => vec![
            "clay [options] [<world> | <host> <port>]",
            "",
            "Every command-line option (clay -h lists the common ones).",
            "",
            "Interfaces:",
            "  --console               The console (TUI)",
            "  --console=host[:port][/path]",
            "                          Attach the console to a Clay server",
            "                          (port 9000, web path clay)",
            "  --gui                   The GUI (the native one; a build",
            "                          without it opens the WebView one)",
            "  --gui=host[:port]       Attach the GUI to a Clay server",
            "  --web-gui[=host[:port]] The WebView GUI, where it is built",
            "                          (Termux); elsewhere the same as --gui",
            "  --ssh                   Reach the --console=, --gui= or",
            "                          --web-gui= host through SSH, written",
            "                          [user@]host[:sshport] (22 and your",
            "                          login name by default), to its",
            "                          Clay's SSH Pipe: no Clay password.",
            "                          Its SSH Pipe must be on (Web",
            "                          Settings) and the SSH user the one",
            "                          running it. The SSH login: the",
            "                          Remote Server page's saved key, else",
            "                          ssh-agent and ~/.ssh/id_*; then its",
            "                          SSH Password; else Clay asks for the",
            "                          password (a GUI in its window).",
            "  --local                 Attach to the Clay running on this",
            "                          machine through its pipe (its SSH",
            "                          Pipe on), or fail",
            "  --standalone            Run a Clay of its own, whatever runs",
            "                          here or is saved",
            "  With no host (a bare clay, --console, --gui): the Clay",
            "  running here when its SSH Pipe is on; else this machine's",
            "  default server (/server, Settings > Remote Server), Direct",
            "  or over SSH; else a Clay of its own. A bare clay opens in",
            "  the Preferred Interface (Settings > General), else the GUI",
            "  where a window can open (a desktop session, not a terminal",
            "  over SSH), else the console.",
            "",
            "Servers:",
            "  -D                      A headless daemon server",
            "  --multiuser             The multiuser server (clay_multi)",
            "  --web-front             The web gateway (clay_web)",
            "  --local-server          Headless and loopback-only, for an",
            "                          embedding client (the Android app);",
            "                          needs CLAY_WS_PASSWORD",
            "  --port=<N>              Its listen port (--local-server)",
            "  --ssh-proxy             Headless: forward 127.0.0.1:<listen",
            "                          port> to a Clay over SSH (the app)",
            "  --target=[user@]host[:sshport]",
            "                          Where to (with --ssh-proxy)",
            "  --listen-port=<N>       The local port (with --ssh-proxy);",
            "                          credentials in CLAY_SSH_KEY,",
            "                          CLAY_SSH_KEY_PASSPHRASE and",
            "                          CLAY_SSH_PASSWORD; exits 77 when a",
            "                          password is needed, 78 refused",
            "  --ssh-bridge            An SSH login's way into this",
            "                          account's Clay (the SSH Pipe), as",
            "                          ~/.clay/sock/bridge runs it",
            "",
            "Searching output:",
            "  --grep[=host[:port]] <pattern>",
            "                          Search a Clay's output: with no",
            "                          host, the Clay running here through",
            "                          its pipe (no password); with one,",
            "                          its port (9000) and the password in",
            "                          CLAY_PASSWORD",
            "  --grep=[user@]host[:sshport] --ssh <pattern>",
            "                          That machine's Clay through its SSH",
            "                          Pipe: no Clay password",
            "    -w <world>            Only that world",
            "    --regexp              A regexp (else a glob: * and ?),",
            "                          found anywhere in a line, any case",
            "    --noesc               Leave out the ANSI color codes",
            "    -f                    Follow new output until Ctrl+C",
            "    -D                    Its archive too, each line dated (a",
            "                          Clay older than this one can't)",
            "    -o                    Match and show a line an action's",
            "                          /substitute rewrote as the MUD sent",
            "                          it (else as it is shown)",
            "  --grep -D <pattern>     With no Clay running here: this",
            "                          machine's archive, read directly",
            "  --dump[=<dir>]          The archive to scrollback_dump.csv",
            "                          (default: the current directory)",
            "",
            "Other:",
            "  --conf=<path>           This settings file instead of",
            "                          ~/.clay/settings.dat (clay_web: the",
            "                          web.dat to read, default ./web.dat)",
            "  --upgrade               Install the newest stable release",
            "                          (1.8.0, 1.9.0, ...) from GitHub",
            "                          over this binary, and exit",
            "    --newest              The newest release of any kind,",
            "                          alphas too (1.8.1, 1.8.2, ...)",
            "  --tts-install           Download the Kokoro voice, and exit",
            "  -v, --version           Version and build information",
            "  -h, --help              The common options",
            "",
            "TinyFugue's (a local console or GUI, or -D):",
            "  <world>                 Connect to <world> once started",
            "  <host> <port>           Connect to a temporary world there",
            "  -f<file>                Load <file> as the startup rc, not",
            "                          the first of ~/.tfrc, ~/tfrc,",
            "                          ./.tfrc and ./tfrc",
            "  -f                      Load no rc",
            "  -c<cmd>                 Run <cmd> after the rc, as if typed",
            "  -L<dir>                 TinyFugue's library directory",
            "  -l                      No automatic login for <world>",
            "  -q                      Quiet login for <world>",
            "  -n                      Accepted; Clay never connects at",
            "                          startup by itself",
            "  TinyFugue's -v is Clay's version option.",
        ],
        "version" => vec![
            "/version                   Show version info",
            "",
            "Attached to another Clay (a GUI with --gui=host, the",
            "--console=host or SSH console, the Android app on a",
            "server), it shows this program's build and the server's:",
            "  Clay: Local  v1.7.12 (build ...) [windows/x86_64]",
            "        Remote v1.7.11 (build ...) [linux/x86_64]",
        ],
        "reach" => vec![
            "/reach                     How other devices can reach this Clay",
            "",
            "Shows this machine's LAN/VPN/public addresses, the Windows",
            "Firewall and router (UPnP) status, and exactly what to type",
            "on another device. The same panel is at /web -> Remote Access.",
            "",
            "/reach --refresh (-r)      Re-check firewall and router mapping",
            "/reach --lookup (-l)       Look up the public IP (asks",
            "                           checkip.amazonaws.com; never automatic)",
        ],
        "import" => vec![
            "/import [host[:port]]      Import settings from another Clay",
            "",
            "Copies another Clay's settings into this one, asking for",
            "its password or auth key (the host filled in if given).",
            "In the web page and the GUIs it is also the Import button",
            "on Settings' General tab. The main instance's own: a",
            "remote console can't.",
        ],
        "map" => crate::map::app::MAP_HELP.lines().chain([
            "",
            "Built from the rooms the game reports over GMCP. While",
            "TinyFugue's map.tf is loaded, /@map reaches Clay's.",
        ]).collect(),
        "reload" => vec![
            "/reload                    Hot reload binary",
            "/reload --console          ... coming back as the console",
            "/reload --gui              ... coming back as the GUI",
            "",
            "Saves state, exec()s new binary, restores state.",
            "TCP connections are preserved (TLS needs proxy).",
            "A reload stays in the interface it was in; when",
            "that can't run there (no display, no terminal),",
            "it comes back in the other and says so.",
            "--console/--gui switch it, if the other can run:",
            "a GUI needs a display, the console a terminal.",
            "An attached GUI or console switches itself and",
            "stays attached to the same server.",
            "Also: Ctrl+R or kill -USR1 $(pgrep clay)",
        ],
        "quit" => vec![
            "/quit                      Exit the client",
        ],
        "ban" => vec![
            "/ban                       Show banned hosts",
            "",
            "Lists all hosts currently banned from connecting",
            "to the WebSocket server. A ban is kept in",
            "~/.clay/bans.dat across restarts until /unban.",
        ],
        "unban" => vec![
            "/unban <host>              Remove host from ban list",
            "",
            "Also removes it from ~/.clay/bans.dat.",
        ],
        "testmusic" => vec![
            "/testmusic                 Play test ANSI music",
            "",
            "Plays a short tune (Super Mario Bros) to test audio.",
        ],
        "tag" | "tags" => vec![
            "/tag                       Toggle MUD tag display (F2)",
            "",
            "Shows/hides MUD tags and timestamps on lines.",
            "Tags: [name:] or [name(content)] at line start.",
            "Also shows gagged lines, and a line /substitute",
            "rewrote as the MUD sent it.",
        ],
        "dict" => vec![
            "/dict <word>",
            "",
            "Look up a word in the dictionary. Result is placed in",
            "the input buffer with cursor at start — type a prefix",
            "(e.g. 'say') then press Enter to send.",
        ],
        "urban" => vec![
            "/urban <word>",
            "",
            "Look up Urban Dictionary definition. Result is placed",
            "in the input buffer with cursor at start — type a prefix",
            "(e.g. 'say') then press Enter to send.",
        ],
        "translate" => vec![
            "/translate <lang> <text>",
            "",
            "Translate text to the specified language.",
            "<lang> can be a code (es, fr) or name (spanish).",
            "Result is placed in the input buffer with cursor at",
            "start — type a prefix then press Enter to send.",
            "(/tr is TinyFugue's character translation: /help tr.)",
        ],
        "url" => vec![
            "/url <url>",
            "",
            "Shorten a URL, trying several services until one",
            "works. Result is placed in the input buffer with",
            "cursor at start — type a prefix (e.g. 'say') then",
            "press Enter to send.",
        ],
        "remote" => vec![
            "/remote                    List connected clients",
            "/remote --kill <id>        Disconnect a client",
            "/remote --pause <id>       Toggle pause on a client",
            "/remote --pause console    Toggle pause on the console",
            "/pause                     Pause the other interfaces",
            "",
            "Lists all connected WebSocket clients with their ID,",
            "address, client type, ping liveness, and pause status.",
            "Use --kill <id> to forcibly disconnect a client.",
            "Use --pause <id> to pause/resume a client. While paused,",
            "activity on that session's world is visible to other",
            "sessions. The client resumes as soon as it is used.",
            "--pause console does the same for the console, from any",
            "interface: activity on the world it shows becomes new",
            "activity for everyone else. Any key pressed at the",
            "console resumes it.",
        ],
        "pause" => vec![
            "/pause                     Pause every other interface",
            "/pause -w [<world>] [on|off]  Pause a world's activity",
            "",
            "/remote --pause on the console and on every client but",
            "the one you typed it in (its other windows and tabs are",
            "left alone). A paused interface stops counting as",
            "watching its world, so activity there shows as new",
            "where you are. Each one resumes as soon as it is used.",
            "/remote shows which are paused.",
            "",
            "/pause -w <world> pauses a world instead, everywhere:",
            "its text no longer counts as activity (ACT, unseen",
            "counts, Esc-w, Taskbar Alert) and More never stops it.",
            "Its text still shows when you look at it. -w alone is",
            "the world you are in. The same command again, or a line",
            "you type to that world, ends it; on or off sets it.",
            "Kept by /reload, not saved.",
        ],
        "font" => vec![
            "/font                      Font settings (web/GUI)",
            "",
            "Opens Settings' Font tab in the web page and the GUIs:",
            "the font, its size per device, weight, line height and",
            "spacing. Each program keeps its own fonts on each OS.",
            "The console's font is the terminal's.",
        ],
        "update" => vec![
            "/update [-f] [--newest]    Download and install update",
            "",
            "Installs the newest stable release (1.8.0, 1.9.0, ...)",
            "from GitHub and reloads, keeping connections.",
            "  -f (--force)  Even if it is not newer than this one",
            "  --newest      The newest release of any kind, alphas",
            "                too (1.8.1, 1.8.2, ...)",
            "In a GUI or console attached to another Clay, the",
            "server is updated first, then this program.",
            "In the Android app, Android asks before installing.",
            "clay --upgrade installs it from a shell.",
        ],
        "activity" | "act" => vec![
            "/world activity  (or /world act)",
            "/split activity  (or /split act)",
            "",
            "The Activity world shows the new lines of every world you",
            "aren't looking at, as they arrive, each after the name of",
            "the world it came from, on a block of the New Indicator's",
            "colour (yellow when it has none). It never pauses for more,",
            "and nothing it shows is logged, fires a trigger or counts",
            "as activity: the lines did all that in their own worlds.",
            "",
            "Each interface has its own: it holds only what arrives",
            "while it is on screen there, starting empty each time you",
            "go to it, and leaves out any world that interface shows",
            "itself (the other pane, another window). Gagged and blank",
            "lines and Clay's own messages aren't shown. The switch keys",
            "and Esc-w never go to it, and no world list shows it;",
            "a world of your own named Activity takes its place.",
        ],
        "links" | "pueblo" => vec![
            "/links             Link mode: choose a link with the keyboard",
            "Esc-k              The same (the link_mode key)",
            "",
            "A Pueblo game (a MUSH that announces Pueblo when you",
            "connect) marks text as links: an exit, an object, a web",
            "address, a picture. A command link sends the game its",
            "command, exactly as the game wrote it.",
            "",
            "In the GUI, the web page and the app, click or tap a",
            "link; the pointer over it shows the command first. On the",
            "console the mouse is the terminal's, so use link mode:",
            "/links or Esc-k chooses the lowest link on screen, Tab,",
            "Right and Down go on, Shift-Tab, Left and Up go back,",
            "Enter sends it, Esc leaves. Link mode is in every",
            "interface.",
            "",
            "A web address opens in the browser. A picture is drawn in",
            "the GUI, the web page and the app, at most 16 rows high",
            "(click it for the whole picture), and is a link on the",
            "console. Each fetches a picture itself, from the address",
            "the game gave.",
            "",
            "Edit World has a Pueblo switch, beside Use SSL, off by",
            "default: turn it on for a world to answer the game's",
            "announcement; off, it sends plain text. /info shows where",
            "a connection stands.",
        ],
        "split" | "unsplit" => vec![
            "/split                     Split the output: the next world above",
            "/split <world>             Split with <world> above",
            "/split act                 Other worlds' new lines above",
            "                           (/help activity)",
            "/split -n <lines> [world]  The top pane <lines> high (split,",
            "                           -n alone just resizes it)",
            "/split +<lines>            The top pane <lines> more, or",
            "/split -<lines>            fewer (split only)",
            "/unsplit                   Close the pane without the focus",
            "                           (or the × on the bar between them,",
            "                           in the GUI and the web page)",
            "",
            "Two worlds at once, one pane above the other. The world",
            "you are in stays below and keeps the focus: what you type,",
            "commands and keys go to the focused pane. Shift-Tab moves",
            "the focus (in the GUI, so does a click on a pane). Its bar",
            "keeps the bar colour; the other pane's turns grey.",
            "",
            "The switch-world keys skip the world in the other pane;",
            "/world <name> may show one world in both. Already split,",
            "/split <world> puts it in the pane without the focus.",
            "Nothing connects or disconnects; the split survives",
            "/reload.",
            "",
            "Each pane keeps one line at least. The size, set by -n,",
            "+ or -, or (in the GUI and the web page) by dragging the",
            "bar between the panes, is this program's own, and the",
            "next /split opens at it again. + and - count from what",
            "the top pane shows now.",
        ],
        "window" => vec![
            "/window [world]            Open another window",
            "/window --grep <pattern> [-w <world>] [--regexp]",
            "                           Open a grep/filter window",
            "",
            "Opens another window of the web page or GUI, kept to",
            "<world> if one is named. The --grep form opens a half-",
            "height window showing only the lines of the current",
            "world (or <world>) that match <pattern>: a glob,",
            "or a regex with --regexp. Not in a console.",
        ],
        "say" => vec![
            "/say <text>                Speak text aloud (TTS)",
            "",
            "Speaks <text> in the interface it was typed in, with that",
            "interface's own TTS (set in its Settings; the console's",
            "in /setup): Local (espeak, say, PowerShell), Kokoro (the",
            "neural voice from /tts install) or Edge (cloud). Typed at",
            "the console or run by an action, every interface speaks",
            "it, each with its own.",
        ],
        "tts" => vec![
            "/tts                       Text-to-speech status",
            "/tts install               Fetch the Kokoro voice files",
            "/tts remove                Delete them again",
            "/tts voices                List Kokoro's 54 voices",
            "/tts voice <name>          Pick the Kokoro voice",
            "/tts test                  Speak a test line",
            "",
            "Kokoro is an offline neural voice. /tts install downloads",
            "its runtime and the model build this CPU runs fastest",
            "(160 to 340 MB) into ~/.clay/tts; then set TTS to Kokoro",
            "in this interface's Settings (the console's: /setup).",
            "Until the files are there, Kokoro mode speaks with the",
            "Local engine. A static build (the musl console) cannot",
            "load it; use the GUI build. A GUI attached to another",
            "Clay uses its own machine's files: /tts install there",
            "fetches them onto that machine (clay --tts-install too).",
        ],
        _ => return None,
    };
    Some(lines.into_iter().map(|s| s.to_string()).collect())
}

/// Create the help popup definition (main help, no topic)
///
/// Titled "Help for Clay vX.Y.Z" so the build is visible without running `/version` — matching
/// the web/GUI/Android `#help-modal`, which is the only place those clients surface their own
/// version at all (see `openHelpPopup` in app.js). The per-topic popup below deliberately
/// keeps the plain "Help" title: it's contextual help for one setting, not the app's own help,
/// and its content already names its subject.
pub fn create_help_popup() -> PopupDefinition {
    PopupDefinition::new(PopupId("help"), format!("Help for Clay v{}", crate::VERSION))
        .with_field(Field::new(
            HELP_FIELD_CONTENT,
            "",
            // Use large visible_height - will be capped by terminal size
            FieldKind::scrollable_content_static(HELP_LINES, 100),
        ))
        .with_button(Button::new(HELP_BTN_OK, "Ok").primary().with_shortcut('O'))
        .with_layout(PopupLayout {
            label_width: 0,
            min_width: 1000, // Large value to ensure 90% width is used
            max_width_percent: 90,
            center_horizontal: true,
            center_vertical: false, // Position at top, not centered
            modal: true,
            buttons_right_align: false,
            blank_line_before_list: false,
            tab_buttons_only: false,
            anchor_bottom_left: false,
            anchor_x: 0,
        })
}

/// Create a help popup for a specific topic
pub fn create_topic_help_popup(lines: Vec<String>) -> PopupDefinition {
    PopupDefinition::new(PopupId("help"), "Help")
        .with_field(Field::new(
            HELP_FIELD_CONTENT,
            "",
            FieldKind::scrollable_content(lines, 100),
        ))
        .with_button(Button::new(HELP_BTN_OK, "Ok").primary().with_shortcut('O'))
        .with_layout(PopupLayout {
            label_width: 0,
            min_width: 1000,
            max_width_percent: 90,
            center_horizontal: true,
            center_vertical: false,
            modal: true,
            buttons_right_align: false,
            blank_line_before_list: false,
            tab_buttons_only: false,
            anchor_bottom_left: false,
            anchor_x: 0,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::PopupState;

    #[test]
    fn test_help_popup_creation() {
        let def = create_help_popup();
        let state = PopupState::new(def);

        assert_eq!(state.definition.id, PopupId("help"));
        // The title carries the running build so a user can identify it without /version.
        assert_eq!(state.definition.title, format!("Help for Clay v{}", crate::VERSION));
        assert!(state.definition.title.contains(crate::VERSION),
            "the version must be the real one, not a hardcoded copy that can go stale");
        assert!(!state.definition.buttons.is_empty());
    }

    #[test]
    fn test_topic_help() {
        assert!(get_topic_help("worlds").is_some());
        assert!(get_topic_help("nonexistent").is_none());
    }

    /// The first page names each command once (`/setup` used to be on it twice) and
    /// leaves the browser editors to `/help web`: they need `/web` set up first.
    #[test]
    fn the_first_page_names_each_command_once_and_no_editor() {
        let mut seen = std::collections::HashSet::new();
        for line in HELP_LINES.iter().filter(|l| l.trim_start().starts_with('/')) {
            // What is typed: "/world" and "/world <name>" are two entries.
            let typed = line.split(" - ").next().unwrap_or(line).trim();
            assert!(seen.insert(typed), "listed twice on the first page: {line:?}");
        }
        assert!(!HELP_LINES.iter().any(|l| l.contains("-editor")), "the editors are /help web's");
        assert!(get_topic_help("web").unwrap().iter().any(|l| l.contains("/keybind-editor")));
    }

    /// One first page: TF's bare `/help`, which the SSH console and the server's other
    /// routes show, is this one. Two copies drifted apart.
    #[test]
    fn a_bare_help_is_this_page_everywhere() {
        assert_eq!(crate::tf::parser::help_text(&crate::tf::TfEngine::new(), ""), HELP_LINES.join("\n"));
    }

    /// `/help clay` has every option a user types: each `--name` the command-line parser
    /// in main.rs takes, and everything `clay -h` (`CLI_USAGE`) shows. A new option the
    /// topic doesn't name fails here.
    #[test]
    fn help_clay_names_every_command_line_option() {
        let topic = get_topic_help("clay").unwrap().join("\n");
        let names = |text: &str| -> Vec<String> {
            regex::Regex::new(r"--[a-z][a-z-]*").unwrap()
                .find_iter(text).map(|m| m.as_str().to_string()).collect()
        };
        let src = include_str!("../../main.rs");
        let parser = &src[src.find("let mut grep_mode = false;").expect("the parser's start")..];
        let parser = &parser[..parser.find("// TinyFugue's startup options belong").expect("the parser's end")];
        // Internal: what Clay starts itself with, never typed.
        const INTERNAL: &[&str] = &["--reload", "--crash", "--tls-proxy", "--gui-snapshot", "--gui-verify"];
        let mut checked = 0;
        for name in names(parser).into_iter().chain(names(crate::CLI_USAGE)) {
            if INTERNAL.contains(&name.as_str()) || name == "--grep-archive" {
                continue;
            }
            assert!(topic.contains(&name), "/help clay doesn't name {name}");
            checked += 1;
        }
        assert!(checked > 20, "the parser wasn't found: {checked}");
        for short in ["-D", "-v", "-h", "-w", "-f", "-c<cmd>", "-L<dir>", "-l", "-q", "-n"] {
            assert!(topic.contains(&format!("  {short}")) || topic.contains(&format!(" {short} ")), "/help clay doesn't name {short}");
        }
    }

    /// `clay -h` is the user's text (2026-11-17), its last line naming the topic.
    #[test]
    fn clay_h_points_at_the_topic() {
        assert!(crate::CLI_USAGE.starts_with("Usage: clay [OPTIONS] [<world> | <host> <port>]\n"));
        assert!(crate::CLI_USAGE.trim_end().ends_with("See clay help for additional command line options."));
        assert!(get_topic_help("clay").is_some());
        assert!(HELP_LINES.iter().any(|l| l.contains("/help clay")));
    }

    /// A topic lives in one file. The console asks this file first, every other
    /// interface asks TF's `cmd_help` first, so a topic both defined showed different
    /// text depending on where `/help <topic>` was typed (a GUI's `/help version` said
    /// "Display Clay version information.").
    #[test]
    fn every_clay_topic_is_answered_the_same_by_tf() {
        let src = include_str!("help.rs");
        let body = &src[src.find("pub fn get_topic_help").unwrap()..];
        let body = &body[..body.find("        _ => return None,").unwrap()];
        let mut names = Vec::new();
        for line in body.lines() {
            let Some(arms) = line.strip_prefix("        \"").and_then(|l| l.split(" =>").next()) else { continue };
            names.extend(arms.split('|').map(|a| a.trim().trim_matches('"')));
        }
        assert!(names.len() > 40, "{names:?}");
        let engine = crate::tf::TfEngine::new();
        for name in names {
            let lines = get_topic_help(name).unwrap_or_else(|| panic!("{name:?} has an arm but no help"));
            assert_eq!(crate::tf::parser::help_text(&engine, name), lines.join("\n"),
                "/help {name}: TF's cmd_help has its own text - keep one");
        }
    }
}
