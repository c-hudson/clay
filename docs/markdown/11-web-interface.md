# Web Interface

Clay includes a browser-based client that connects via WebSocket to control your MUD sessions from anywhere.

## Setup

Clay has one web server. It serves the page and the connection the page, the Android app
and other Clays talk over, on one port: encrypted (HTTPS) for every other device, plain
for this machine itself.

### 1. Turn it on and set a password

Open the Web settings: **☰ > Settings > Web** in the desktop app or the web page, `/web`
in a terminal.

| Field | What it is | Default |
|-------|------------|---------|
| Port | **9000**, **Custom** (then **Custom Port** holds the number) or **Disabled** (no web server) | Disabled |
| Password | What a browser, the Android app or another Clay logs in with | None: nothing else can log in until you set one |
| Web Path | The page is served under this path only | `clay` (the page is at `/clay/`) |
| Remote Lines | How many of a world's newest lines a device gets when it connects (10-5000); older ones load as you scroll up | 100 |
| WS Allow List | Addresses allowed to connect; empty allows any (the password is still needed) | Empty |
| Custom Cert File | **No**: Clay makes its own certificate. **Yes**: your own, in **Cert File** and **Key File** | No |

Set a **Password** and save. With Port set to Disabled, only Port, SSH Pipe and Remote
Lines are shown: the rest is the web server's.

If another program already has the port when Clay starts (a second Clay, as a rule), Clay
takes the next free port above it and says so in its output, naming the port to attach
to; the setting is left as it is.

**SSH Pipe** (an On/Off switch under Port, off by default): On lets anyone logged in to
this machine as the account running Clay use Clay without the Clay password - `clay`,
`clay --gui` and `clay --console` started here attach to it, and over SSH so do
`--gui=host --ssh`, `--console=host --ssh` and the Android app's SSH Connection Type. It
works with the web server disabled: with Port set to Disabled the page shows only Port,
SSH Pipe and Remote Lines, the rest being the web server's. See the Remote Console
chapter, "SSH Tunnel (--ssh)".

### 2. Open the page

On the machine Clay runs on:

```
http://localhost:9000/clay/
```

From any other device, with the address `/reach` reports:

```
https://192.168.1.20:9000/clay/
```

Another device is always served HTTPS. With Clay's own certificate the browser warns once
that it can't verify it: choose to continue (see [Security](28-security.md) for your own
certificate). Then enter the password. An address that gets it wrong five times is banned
until `/unban`.

To reach Clay from outside your home network, see
[Reaching Clay from outside your network](#reaching-clay-from-outside-your-network).

## Features

### Full MUD Client

The web interface provides a complete MUD experience:

- **ANSI color rendering**: Xubuntu Dark palette, 256-color and true color
- **Shade characters**: ░▒▓ drawn as dots of the text colour over the background, the way a DOS screen or a terminal draws them, in exact cells so shaded art lines up
- **Underlines in art**: underlined spaces on a background colour and underlined box-drawing characters are underlined, so a picture drawn in underlines shows (a brick wall of `┴┬` gets the line between its rows); block and shade characters (`▄ █ ░ ▒ ▓`) are never underlined (ANSI art often leaves an underline on over them), here, in the desktop GUI and on the console. Here and in the desktop GUI an underline is drawn on the bottom pixels of its row, as a DOS-style terminal draws it, so an underlined `■` has a gap between the square and its line; a link's underline stays just under its text
- **Clickable URLs**: Links in the theme's link colour, underlined, open in new tab
- **More-mode pausing**: Tab to release, same as console. Every world pauses on its own, so a world you switch to with a backlog shows one screenful and holds the rest under MORE, as the console does
- **Command history**: Ctrl+P/N navigation
- **Multiple worlds**: Full world switching support
- **Size while resizing**: resize the browser window and a small box in its middle shows
  the output's size in characters (`80x24`) until a second after you stop; on a phone or
  tablet it shows when you turn the device, not when the on-screen keyboard opens (see
  **Output Area** in the Interface chapter)

### Separator Bar and Button Row

On a desktop, the separator bar above the input carries the hamburger menu (☰) and the
font slider. What it shows, and in what order, is yours to arrange in the Theme Editor (see
the Interface chapter).

On a phone or tablet, a row of buttons sits under the separator bar:

- **PgUp** / **PgDn**: scroll the output. Hold **PgDn** for a second to jump to the end of it,
  releasing everything held by More (as `Esc-j`)
- **▲** next world, **▼** previous world (as Ctrl+Up and Ctrl+Down). Hold one for a second to
  recall what you typed before
- On a phone, the hamburger menu (☰) and the font slider move into this row too

On a phone, that row is the second line of its separator bar, and you can arrange both lines
in the Theme Editor. A tablet's row stays as it is.

The world tabs and the icon bar can be dragged to another edge of the page: with a mouse,
press anywhere on the bar and move it; with a finger, hold it for half a second first (a quick
swipe still scrolls the tabs). A band shows where it will land, and the new place is saved as
this interface's Tabs or Icon Bar setting (see the Interface chapter).

On a phone or tablet, and in the Android app, slide the separator bar up or down with a
finger to make the input taller or shorter. It moves a row at a time and always leaves
the output at least a line. The new height is saved as that device's Input height, so it
comes back on the next start. A tap on the bar's world name, More or ACT still works as a
tap.

**The Android app in landscape** uses the strip beside the front camera, which Android
otherwise leaves black, so the camera hole sits over a little of the screen on that side.
A phone's own per-app camera cutout setting, where it has one (Samsung's Camera cutout),
still decides: set to hide the cutout, it keeps the strip black.

**The Android app with a keyboard and a mouse** looks like the desktop GUI: the button
row goes, the separator bar carries the menu and the font slider, the icon bar (until
the app has an Icon Bar place of its own) and the output's scroll bar appear, and the menu offers the
Emoji Picker again. Unplug either one and the phone or tablet layout comes back. Your
phone or tablet font size and input height stay as they were, and dialogs keep the
layout that fits the screen.

**The Android app with a Bluetooth or USB keyboard** (mouse or not) keeps the on-screen
keyboard down: starting the app, tapping the input or a field of any window, typing and
turning the screen don't bring it up, even where Android's own "show on-screen keyboard"
setting for physical keyboards is on. Disconnect the keyboard and it comes back as before.
With Chinese, Japanese, Korean or Vietnamese enabled in your keyboard app, that app may
still come up as you type: it needs its place on the screen to offer the characters. The
theme, key and action editors open in the phone's browser, where Android's setting
decides.

Settings → Font sets the font, its size per device type and its weight. **Weight** steps
through the weights the chosen font comes in, by name: the JetBrains Mono that comes with
Clay goes from Thin to Extra Bold, while most system fonts, `monospace` among them, have
only Normal and Bold. The **Sample Text** card at the top shows two lines in the font as
you edit it, at the size the device you are on uses, so you can see a change before you
save it; a line too long for the window is cut off. Tick **Advanced** to unfold its
settings: **Input Ht** is the line height of the input line (the output's rows are
always the font's own height, as in a terminal, so every character fits in its row and
ANSI and box-drawing art joins up), **Letter** and **Word** add spacing to the
output and the input. Unticking it folds them away again; what they are set to still
applies. The desktop GUI's Settings window has the same controls.

Each program keeps its own fonts on each operating system: the native GUI, the WebView
GUI, a web browser and the Android app, on Windows, macOS, Linux, Android and iOS. A font
that suits the GUI on Windows can differ from the one it uses on Linux, and a browser on
the same machine keeps its own again. Settings → Font edits the fonts of the program and OS
you are in. Until you change a font, size or spacing in one of them (the slider counts), it
uses the fonts every interface shared before; from then on it has its own. The phone, tablet and
desktop sizes are kept inside each one as before. A Clay server from before this change
keeps one set for everything, as it always did.

### Translate

Right-click highlighted output for Clay's menu: Copy, Translate (into English, in a popup) and
Paste. On a phone or tablet a Translate button appears beside the highlighted text. See
**Translating Text** in the Interface chapter.

### Hamburger Menu

Click the hamburger icon for:

| Option | Description |
|--------|-------------|
| Help | Keyboard shortcuts and commands (F1) |
| Worlds | Open the world selector (`/worlds`) |
| Actions | Open the actions editor (`/actions`) |
| Settings | Open Settings (`/setup`) |
| Emoji Picker | Insert an emoji (not on a phone or tablet, whose keyboard has its own, unless the Android app has a keyboard and mouse; `Esc-e` still opens it) |
| Share Picture | Upload a picture and put its link in the input line (on Android, choose a picture app) |
| Toggle Tags | Show/hide MUD tags (F2) |
| Find | Show only the matching lines (F4), or jump to them with its **Jump to** toggle on (F5) |
| Change Password | (multiuser servers that answer it; not `clay_multi`, whose password.dat is the operator's) Change your password |
| New Window | Another window on the same connection (not on Android) |
| Resync | Request full state refresh |
| Logout | (multiuser) Log out |

A world's notes are `/note`, or the 📝 on the status bar once it has some and has
connected, as its name is (the console shows the same 📝 on its separator bar), and
`/note -l` lists every world's. The
world you are in is edited with `/worlds -e`, or with **Edit** in the Worlds window, and
`/map` shows or hides the map. Recent
Worlds is the `recent_worlds` key action, which has no default key (bind one in the
keybind editor). Import Settings is the **Import** button on Settings' General tab (before
the `?`), and `/import` opens it too. Reload is `Ctrl+R` or `/reload`. A picture dragged
onto the page is uploaded as Share Picture's are (see **Sharing a Picture** in the
Interface chapter).

### World Selector

Access via hamburger menu or `/worlds` command:

- Filter worlds by name/hostname
- Arrow keys to navigate
- Enter to switch
- Shows connection status

### Connected Worlds List

Access via hamburger menu or `/connections`:

- Shows all connected worlds
- Unseen count per world
- Arrow keys to navigate
- Enter to switch

### Actions Editor

Access via hamburger menu or `/actions`:

- Full action editing capability
- Same interface as console
- Create, edit, delete actions

### Settings

Access via the hamburger menu or `/setup`. The dialog is the desktop GUI's Settings
window drawn in the browser: a sidebar of icon-and-label tiles on the left (General,
Web, Font, then the Theme, Keybind and Action editors, which open their own pages; the
Android app and the WebView GUI add Remote, the Remote Server page), and the section's settings
grouped in rounded cards on the right; in General the switches are on the left and every
choice on the right. On a phone the dialog fills the screen and the sidebar becomes a strip of
icons along the top. The Worlds and Actions dialogs use the same cards, and every
colour comes from the theme chosen in Settings (the Interface chapter lists them).

The General tab's footer has **Import** before the `?`: it closes Settings (an
import replaces what it shows, so a Save afterwards would put the old values back) and
opens the Import dialog, the same one as `/import`. The console's `/setup` has the same
button.

**Android: Allow Other Devices.** With Remote Server's Run Mode set to **Run on This
Phone**, the Clay on the phone accepts only the phone itself (the app, and other apps such
as Termux at `127.0.0.1`). **Allow Other Devices** lets computers and phones on the same
network connect to it too. It is off by default, and turning it on asks you to confirm
first: anyone on the network with the password can read your worlds, send commands and
change settings. Set a password of at least 8 characters and a port (9000 unless you
change it); the tab then shows the phone's address to use, for example
`clay --gui=192.168.1.20:9000`, the Android app's Host and Port, or
`https://192.168.1.20:9000/clay/` in a browser. Other devices get the same protection as
from any Clay server: an encrypted connection, the password, the allow list and bans.
Saving a change restarts Clay on the phone, which disconnects your worlds. If another app
already uses the port, Clay says so and doesn't start; choose another port. This works on
Wi-Fi; mobile data networks usually block incoming connections. While it is off, the
Remote Access panel says that only this device can connect.

### Status Panel

A collapsible panel below the output area shows the current world's GMCP `Char.*`/MSDP
data — the same data as the console's status line and `/stats` (see the **Interface
Overview** and **Commands** chapters), shared by the web interface, the native WebView GUI,
and the Android app since all three run the same interface code.

- **Appears only when there's data**, and disappears again on disconnect. A world that never
  sends GMCP `Char.*` or MSDP data (most MOO and MUSH servers, for instance) simply never
  shows a panel.
- **The × hides it for the world shown**, in every interface: it turns off that world's
  Status Panel switch (Edit World), which is also where it comes back, or with `/stats show`.
  Settings' Status Panel hides it for every world.
- **Click the header to collapse or expand it.** The collapsed state is remembered per
  browser (`localStorage`), not synced between clients — collapsing it on your phone doesn't
  collapse it in a browser tab open to the same instance.
- A value paired with a maximum by name (e.g. `hp`/`maxhp`) renders as a gauge with a fill
  bar; everything else renders as a plain labelled row, unrecognized fields included. Field
  labels are cosmetically cleaned up for display (`race.name` shows as "Race Name"; common
  abbreviations like `hp`/`mp` stay upper-case) — the console's status line shows the raw
  field name instead.
- Switches with the current world along with the rest of the interface.

## Keyboard Shortcuts

| Keys | Action |
|------|--------|
| `Up/Down` | Move the cursor within a multi-line input |
| `Esc-{` / `Esc-}` | Switch between active worlds |
| `Esc-Left` / `Esc-Right` | Switch between connected worlds |
| `PageUp/PageDown` | Scroll output (or drag the scroll bar on the output's right edge; see the Interface chapter) |
| `Tab` | Scroll down a page when scrolled back; at the bottom, release a screenful when paused |
| `Shift+Tab` | Split output (`/split`): move the focus to the other pane (a click on it does too) |
| `Escape+j` | Jump to end |
| `Ctrl+P/N` | Command history |
| `Ctrl+U` | Delete from the cursor back to the start of the line |
| `Ctrl+W` | Delete word |
| `Ctrl+A` | Move to start of line |
| `Ctrl+Up/Down` | Previous/next command history |
| `Alt+Up/Down` | Resize input area (or drag its top edge; the height is saved) |
| `F2` | Toggle MUD tags |
| `F4` | Find: show only the matching lines |
| `F5` | Find with **Jump to** on: go to a matching line |
| `F8` | Toggle action highlighting |
| `Enter` | Send command |
| `Escape` | Close popup |
| `Ctrl+plus` / `Ctrl+minus` / `Ctrl+0` | In a browser, the browser's own page zoom: Clay leaves these keys alone here (the native GUI zooms its window with them; see the Desktop GUI chapter). In the Android app they make the output's and the input's text bigger or smaller, 20% a step and seven steps each way (`Ctrl+=` zooms in too); the bars, buttons and dialogs keep their size, nothing is saved, and `Ctrl+0` returns to your font size. In a shell world these keys go to the shell |

These clients share the console's keymap, so the full table in
`07-keyboard-shortcuts.md` applies: chords (`^X^R`), the numeric repeat prefix
(`Esc-3 Esc-d` deletes three words), insert/overwrite mode (`Insert` or `Esc-v`),
`Esc-Tab` completion, and any key you bind server-side with `/bind` or a
`key_<name>` macro. Rebind anything in `~/.clay/keybindings.dat` or the browser
keybind editor.

## Mobile Support

The web interface is optimized for mobile devices:

### Layout Adjustments

- Fixed toolbar stays visible during scrolling
- Uses `100dvh` for proper mobile viewport
- Smooth scrolling on iOS
- Proper keyboard handling

### Touch Controls

- Tap toolbar buttons for common actions
- Swipe to scroll output
- Long-press for text selection

### AutoSize

Games lay their tables out for about 80 columns. A phone held upright shows about half of
that, and a narrow window or a large font shows fewer than 80 too. Settings > General >
**AutoSize** (off by default) decides for each line whether to shrink it or wrap it:

- **A sentence** wraps at your font size, however long it is.
- **A table, a frame or a picture** that is too wide is drawn smaller, just enough to fit.
  All its lines get the same size, so the columns stay lined up. One wider than 100 columns
  wraps instead.
- **A long line of `====` or `----`** is shortened to the output's width, and a title in it
  stays. Selecting and copying it still gives the whole line.

Every interface has it and **each has its own setting**: the GUI, the web page, the Android
app. Ctrl+click it (Cmd+click on a Mac) to set them all. The console doesn't have it, because
a terminal draws all its text in one size. On a phone it acts only while the phone is upright.
Shell worlds are never changed.

To see a shrunk table at your font size, tap it, or with a mouse Ctrl+click it (Cmd+click on a
Mac); do it again to shrink it. In the GUIs the right-click menu has **Full Size** and **Shrink
to Fit** as well. Clay judges what is a table by its spacing and its characters, so it is
sometimes wrong, and this helps there too. More mode still counts lines at your font size, so
it can pause a little early after a shrunk table. With Partial Magnify on as well, a line gets
the smaller of the two sizes.

### Partial Magnify (Android app)

Settings > General > **Partial Magnify** makes the output show more on a phone's screen. The
newest lines, from the input up to 40% of the output's height, are at your font size. Higher up
each line is a little smaller, until 60% of the way up, and everything above that is 8 px:

- Each line has one size for all of its rows, and it wraps at that size, so a long line
  takes fewer rows as it gets smaller.
- A line shrinks as newer lines push it up.
- History you scroll back to is 8 px. Scrolling never changes a line's size.
- When the keyboard opens and the output gets shorter, the sizes follow the new height.
- More-mode's pages, Page Up and Page Down still count rows at your font size. The History
  number on the status bar counts the rows as they are drawn.

It is a choice of four:

- **On**: always.
- **Off**: never (the default).
- **Landscape Only**: only while the phone is turned sideways.
- **Portrait Only**: only while the phone is held upright.

When you turn the phone, the output changes to match.

### Visibility Handling

- Auto-resync when tab becomes visible
- Handles sleep/wake properly
- Reconnects if connection dropped

## Security

Connections from other machines are always encrypted, reach the interface only under its
Web Path (`/clay/` by default), and need the password or the auth key; with an allow list
set, any other address is dropped before Clay answers. Repeated probes and wrong passwords
ban an address until `/unban`. The [Security](28-security.md) chapter has the details:
the allow list, the auth key, certificates, bans and the remote log.

## Reaching Clay from outside your network

Everything in this section is summarized live by `/reach` (console) and by the
**Remote Access** button in `/web` (all interfaces): your addresses, the Windows
Firewall verdict, the router mapping state, and exactly what to type on the other
device.

### 1. Same network (LAN)

Other devices on your Wi-Fi/LAN use the LAN address `/reach` shows:

| Client | What to enter |
|--------|---------------|
| Browser | `https://192.168.1.20:9000/clay/` (accept the one-time certificate warning) |
| Clay GUI | `clay --gui=192.168.1.20` |
| Clay console | `clay --console=192.168.1.20` |
| Android app | Host `192.168.1.20`, Port `9000` |

The `:9000` is implied when the port is the default.

### 2. Windows Firewall

Windows blocks incoming connections by default. The first time Clay's web server
starts, Windows shows a "Windows Defender Firewall has blocked some features"
alert. **Allow access** creates an Allow rule. **Cancel** creates a *Block* rule
for `clay.exe`, and a Block rule beats any Allow rule added later — this is the
most common reason a phone cannot reach a Windows PC.

Clay checks this for you: `/reach` reports the verdict (`allowed`, `no rule`,
`BLOCKED`), and Clay prints a one-line hint at startup when the verdict is bad.
**Add Firewall Rule** in Remote Access fixes it: one UAC prompt, after which Clay
removes every inbound rule for its own executable (the stale Block rule included)
and adds a per-program Allow rule named "Clay MUD Client". Notes:

- The UAC prompt appears on the Windows machine's own screen, even when the
  button was pressed from a phone or another Clay.
- The rule is per-program, not per-port, so changing the port never breaks it.
- It applies to all network profiles (Domain, Private, Public). Home networks
  are frequently classified "Public" by Windows, and Clay's stealth path,
  password, allow list and ban list are the real gate (see Security above).
- Manual equivalent, in an elevated prompt:
  `netsh advfirewall firewall add rule name="Clay MUD Client" dir=in action=allow program="C:\path\to\clay.exe" protocol=TCP enable=yes profile=any`
- On Linux and macOS Clay does not manage the firewall; open the port with
  `ufw`/`firewalld` or the macOS application firewall if one is active.

### 3. Your router

From the internet, connections arrive at your router's public address, and the
router must forward the port to the machine running Clay. Two ways:

**Port Mapping (UPnP)** — the toggle in Remote Access. Clay asks the router to
forward the port to this machine (UPnP IGD), renews the lease every 20 minutes,
and removes the mapping when you turn the toggle off, change the port, or quit.
A hot reload keeps it; a crash leaves it until the one-hour lease expires. The
router must have UPnP enabled. Off by default: it exposes the port to the whole
internet (see [Security](28-security.md) for what protects it).

**Manual port forward** — in the router's admin page, forward external TCP port
9000 to the LAN address `/reach` shows, port 9000. Give the Clay machine a fixed
LAN address (a DHCP reservation) so the forward keeps pointing at it.

Either way, the address to use from outside is your **public IP**. `/reach
--lookup` (or the Look Up Public IP button) asks `checkip.amazonaws.com` for it —
never automatically. Then: `clay --gui=203.0.113.5`, or the Android app's
Remote Host field.

**When it cannot work: double NAT / carrier-grade NAT.** If `/reach` shows the
router's WAN address as private (`10.x`, `172.16-31.x`, `192.168.x`, or
`100.64-127.x`), the router is itself behind another NAT — a second router, or
your ISP's carrier-grade NAT. No port forward on your router can reach the
internet then. Use option 4 or 5 instead.

### 4. SSH tunnel

If you can log in over SSH to the Clay machine as the account that runs Clay (with a
key or the account's password), and its SSH Pipe is on (Settings > Web), other Clays
need no open port at all and no Clay password:

```bash
clay --gui=user@host --ssh
```

See the **Remote Console** chapter, "SSH Tunnel", for the details and the
Android app's SSH Connection Type.

### 5. Mesh VPN (Tailscale, WireGuard, ZeroTier)

A mesh VPN gives every device a private address that works from anywhere, with
no port forwarding and no public exposure. Clay lists a Tailscale-style
`100.64.x.x` address on this machine as **VPN** in `/reach`; any device on the
same VPN connects to it like a LAN address. This is the simplest option when you
are behind carrier-grade NAT.

A reverse tunnel that lets the Clay machine publish itself through an SSH host
you own (no port opened anywhere) is planned.

## Cross-Interface Sync

The web interface stays synchronized with console and GUI:

| Event | Behavior |
|-------|----------|
| Output arrives | All clients receive it |
| World switched | All clients notified |
| Unseen cleared | Broadcast to all clients |
| Activity count | Broadcast when changed |
| Status data updates | Broadcast to all clients, coalesced to roughly one update per 150ms so a busy combat round doesn't flood the connection |

Each client can independently:
- View different worlds
- Have different scroll positions
- Use different tag visibility

## Troubleshooting

### Can't Connect

1. Verify server is running (check Clay console)
2. Run `/reach` — it shows the address to use, the firewall verdict and the
   router mapping state (see "Reaching Clay from outside your network")
3. Verify password is correct
4. A remote browser gets HTTPS with a self-signed certificate — accept the
   one-time warning

### Connection Drops

1. Check network stability
2. Enable keepalive in world settings
3. Use "Resync" from hamburger menu

### Display Issues

1. Try different browser
2. Clear browser cache
3. Use "Resync" to refresh state

\newpage

