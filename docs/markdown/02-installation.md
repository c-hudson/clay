# Installation

## Pre-built Binaries

Pre-built binaries are available for common platforms. Download the appropriate binary for your system and make it executable:

```bash
# Linux x86_64 (static musl build - works on any Linux)
chmod +x clay-linux-x86_64-musl
./clay-linux-x86_64-musl

# Linux x86_64 with the GUI and audio (Ubuntu 20.04, Debian 11, Fedora 32, RHEL 9 or newer)
chmod +x clay-linux-x86_64-gui
./clay-linux-x86_64-gui

# Linux ARM64: Raspberry Pi 4/5 on 64-bit Pi OS, ARM servers (static musl, no GUI)
chmod +x clay-linux-aarch64-musl
./clay-linux-aarch64-musl

# Termux ARM64, no GUI (works on any Android device via Termux)
chmod +x clay-termux-aarch64-nogui
./clay-termux-aarch64-nogui
```

## Building from Source

### Prerequisites

You need Rust installed. If you don't have it:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source ~/.cargo/env
```

### The build script

`./build.sh` builds a release binary with whatever this machine supports. It adds the
native GUI (`native-gui`) where GPUI's libraries and a Rust 1.98 toolchain are found. The
WebView GUI (`webview-gui`) is built on Termux only, where the native one can't be: a
desktop that can't build the native GUI gets a build without a GUI, and the script says
what is missing. Audio and the SSH transport come along where they can, and a Linux
machine with none of the GUI or audio libraries gets the static musl build below.

`./build.sh --fast` builds the same Clay in a fraction of the time, for trying a change:
it uses Cargo's `fast` profile (no link-time optimization, many code units, incremental)
in place of the release one, so the binary is bigger and a little slower. It builds in
`target/fast`, leaving the release build's own files in `target/release` alone, and
`./clay` is whichever of the two was built last. The downloads are always the release
build.

### Linux (Recommended: musl build)

The musl build produces a fully static binary that works on any Linux system regardless of glibc version:

```bash
# Install musl target (one-time setup)
rustup target add x86_64-unknown-linux-musl

# Build
cargo build --target x86_64-unknown-linux-musl \
    --no-default-features --features ssh-transport,shell-worlds

# Binary location
./target/x86_64-unknown-linux-musl/debug/clay
```

**Why musl instead of glibc?**

- glibc static builds cause SIGFPE crashes during DNS resolution
- glibc's NSS requires dynamic loading even in static builds
- musl handles DNS resolution properly in fully static binaries

**TLS is rustls, always.** It is pure Rust, so it needs no OpenSSL and builds the same
on every platform, and Clay pins certificates itself (trust on first use) rather than
asking the operating system's trust store. `rustls-backend` is still accepted as a
feature name, doing nothing, so older build commands keep working.

### The WebView GUI (Termux; anywhere else only if you ask for it)

The WebView GUI is the Termux build's GUI. No desktop download has it and `./build.sh`
builds it nowhere else, but it stays a feature you can ask cargo for (`webview-gui` —
wry/tao; `native-audio` for ANSI music/MSP sound is on by default alongside it). On Linux:

```bash
# Install dependencies (Debian/Ubuntu)
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev

# Build with the WebView GUI (audio included by default)
cargo build --features webview-gui
```

A Linux binary built this way needs WebKitGTK on every machine it runs on, not only the
one that built it; without it the program does not start at all.

### macOS

macOS builds use the native toolchain (no musl needed):

```bash
# Terminal client only
cargo build --no-default-features --features ssh-transport,shell-worlds

# With the GUI (the native one; needs Rust 1.98 or newer; audio included by default)
cargo build --features native-gui

# Binary location
./target/debug/clay
```

Works on both Intel (x86_64) and Apple Silicon (aarch64) Macs — the official release
ships a universal binary combining both via `lipo`.

### Termux (Android)

```bash
# Install Rust in Termux
pkg install rust

# Build TUI only (no GUI dependencies)
cargo build --no-default-features --features ssh-transport,shell-worlds

# Binary location
./target/debug/clay
```

A WebView build is also possible on Termux with
[Termux:X11](https://github.com/termux/termux-x11) and the patches in
`./patches/apply-patches.sh` — see the pre-built `clay-termux-aarch64` release binary.

**Termux Limitations (regardless of GUI):**

- Hot reload not available (`exec()` limited on Android)
- TLS proxy not available
- Process suspension (Ctrl+Z) not available

### Windows

Native build (MSVC) — no WSL required:

```bash
# Install Rust from https://rustup.rs
# Install Visual Studio Build Tools (MSVC)

# Build with the GUI (the native one; needs Rust 1.98 or newer). Static CRT linking
# eliminates a vcruntime140.dll runtime dependency.
set RUSTFLAGS=-C target-feature=+crt-static
cargo build --release --features native-gui
```

## Feature Flags

| Feature | Description |
|---------|-------------|
| `rustls-backend` | Accepted and ignored: TLS is always rustls now |
| `native-gui` | Build the native GUI (GPUI; needs Rust 1.98 or newer and a display; `--gui`) |
| `webview-gui` | Build the WebView GUI client: the Termux build's GUI, in no desktop download and no `build.sh` build elsewhere (requires display; `--web-gui`, and `--gui` in a build without `native-gui`) |
| `native-audio` | ANSI music / MSP sound playback via rodio (on by default) |
| `ssh-transport` | SSH-tunneled `--console`/`--gui`/`--web-gui` and Android's SSH proxy (on by default) |
| `shell-worlds` | Shell worlds, a world that is a local terminal (on by default; in every release build except the Android app) |
| `multiuser` | The multiuser server, the `clay_multi` binary (off by default; in no release build). Never together with `shell-worlds` or `web-front` |
| `web-front` | The web gateway, the `clay_web` binary (off by default; in no release build). Never together with `shell-worlds` or `multiuser` |

`build.sh` builds the standard Clay into the repository directory: `./clay` (with shell
worlds). `./build.sh --all` builds the two servers after it as well, `./clay_multi` and
`./clay_web`; `./build.sh --only multi` or `--only web` builds one server alone, and
`./build.sh --no-shell-worlds` leaves shell worlds out of `./clay`. With cargo, a
build that names `--no-default-features` must add `shell-worlds` back itself; the servers
are `cargo build --release --no-default-features --features multiuser,ssh-transport` and
`cargo build --release --no-default-features --features web-front,ssh-transport` (cargo
names every binary `clay`; build.sh builds the servers in their own `target/servers`
directory and copies them under their own names, so cargo's usual `target/release/clay`
is always the client).

A build without shell worlds still loads, shows and saves a shell world from your
settings; connecting it says the build has none, and the world editor offers no Shell type.
A server build started with no options runs its server; `clay --multiuser` or
`clay --web-front` in a build without that server says which feature it needs.

## Verifying the Installation

```bash
# Run Clay
./clay

# Check version
./clay --version

# Show help
./clay --help
```

On first run, Clay creates its settings directory, `~/.clay/` (`~/clay/` on Windows), with the settings file `settings.dat` in it, and shows its splash screen.

With no flag, a binary that has a GUI opens it wherever a window can be shown (a desktop
session; on Linux, a display server listening), and the console otherwise - in a terminal
reached over SSH, say. `--gui` and `--console` choose for you; see "With no flag" in the
GUI chapter.

Two settings kept on this machine change what a bare `clay` does (and the desktop
launcher, which runs a bare `clay`):

- **Preferred Interface** (Settings > General, the console's `/setup`): TUI, GUI or Web
  GUI, offered only where this machine can run it. Started where it can't run (the GUI over
  SSH, the TUI from the desktop launcher, which has no terminal), Clay takes one that can,
  in the order GUI, Web GUI, TUI.
- **The default server** (Settings > Remote Server, or `/server` alone): the address of
  another Clay and how to reach it - Direct (its web port, logging in with the saved auth
  key or password, asking only when neither works) or SSH (an SSH login to its SSH Pipe,
  no Clay password).

`clay`, `clay --gui` and `clay --console` with no host first attach to the Clay already
running on this machine, when its SSH Pipe is on (Settings > Web); else to the default
server; else they run a Clay of their own. `--standalone` always runs a Clay of its own,
`--local` only ever attaches to the one running here, and `--gui=host` attaches to the
host it names - with the login saved for that host, if there is one. Both settings are
kept in `~/.clay/client.dat` (`~/clay/client.dat` on Windows), the password and key
encrypted with this machine's key as world passwords are; nothing of them goes to the
Clay you are attached to.

## Command-Line Options

| Option | Description |
|--------|-------------|
| `-v`, `--version` | Show version and exit |
| `--conf=<path>` | Use alternate config file instead of `~/.clay/settings.dat` |
| `--console[=host[:port]]` | Console (TUI) mode; with an address, connects to a running Clay instance instead of starting a local one (default port: 9000) |
| `--gui[=host[:port]]` | GUI mode: the native GUI (`native-gui` feature; a build with only the WebView GUI, as on Termux, opens that instead); same local-vs-remote distinction as `--console` |
| `--web-gui[=host[:port]]` | WebView GUI mode, where it is built in (the Termux GUI binary, or a build of your own with the `webview-gui` feature). A build with only the native GUI opens that instead, as `--gui` does; same local-vs-remote distinction as `--console` |
| `--ssh` | Tunnel `--console=`/`--gui=`/`--web-gui=` through SSH instead of connecting directly (requires the `ssh-transport` feature) |
| `-D` | Run as a headless daemon server |
| `--multiuser` | Run the multiuser server (the `clay_multi` build runs it with no options too; see the Multiuser Server chapter) |
| `--web-front` | Run the web gateway (the `clay_web` build runs it with no options too; see the Web Gateway chapter) |
| `--local-server` | Run headless, loopback-only, for an embedding client (e.g. the Android app); with `CLAY_LOCAL_SERVER_LAN=1` in the environment it listens on every interface (the app's Allow Other Devices) |
| `--port=<N>` | Override the listen port (used with `--local-server`) |
| `--upgrade` | Download the newest stable release (1.8.0, 1.9.0, ...) from GitHub, install it over this binary and exit, without starting the console or a GUI (`/update`'s install, from the command line). With `--newest`, the newest release of any kind, alphas too. A Clay already running from the same file keeps its version until it restarts or `/reload`s. Not on Termux |
| `--grep[=host[:port]] <pattern>` | Search a running Clay's output and print the matching lines (and nothing else, so it can be piped): with no host, the Clay running here through its SSH Pipe, no password; with one, its port and the password in `CLAY_PASSWORD`. `-w <world>` one world, `--regexp` a regular expression instead of a glob, `--noesc` without colour codes, `-f` follow new output like `tail -f`, `-D` its archive too, each line dated, `-o` a line an action's `/substitute` rewrote matched and printed as the MUD sent it |
| `--grep=[user@]host[:sshport] --ssh <pattern>` | The same for the Clay on that machine, through its SSH Pipe: no Clay password (see the Remote Console chapter) |
| `--grep -D <pattern>` | With no Clay running here with its SSH Pipe on: this machine's archive (`~/.clay/scrollback.db`), read directly; `-w`, `--regexp`, `--noesc` and `-o` as above |
| `--dump[=<dir>]` | Export the archive to `scrollback_dump.csv` (default: the current directory) |

`clay -h` lists the common options. Inside Clay, `/help clay` lists them all, the
TinyFugue ones (`-f<file>`, `-c<cmd>`, ...) included.

Remote connections always use `--console=host:port`, `--gui=host:port` or `--web-gui=host:port` — there is
no separate flag for it.

**Example using alternate config:**

```bash
./clay --conf=/path/to/my-config.dat
```

\newpage

