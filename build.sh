#!/bin/bash

# Build script for Clay MUD Client
# Automatically detects available features and falls back gracefully.
# The GUI it builds is the native one; the WebView GUI is built on Termux only.
#
# Usage: ./build.sh [--all] [--only clay|multi|web] [--no-shell-worlds] [--fast]
#
# With no option it builds the standard Clay and nothing else (user request 2026-11-23),
# copied to this directory (and kept out of git by .gitignore):
#   ./clay        the client, with shell worlds (the one the releases ship)
# --all builds the two servers after it as well:
#   ./clay_multi  the multiuser server: every user a full Clay of their own
#   ./clay_web    the web gateway: an anonymous page onto one MUD world
# The two servers never contain shell worlds and are never a release asset. cargo names
# every binary `clay`, so the servers are built in their own target directory
# (target/servers): cargo's usual target/release/clay (and the musl path) is always the
# client, as it was before the servers existed - release.sh and a plain `cargo build`
# read it (a server left there once made `--gui` say "this build is a server").
#
# --fast (user request 2026-12-16) builds in the least time and pays for it in size: the
# `fast` profile in Cargo.toml (no LTO, many codegen units, incremental) in place of the
# release one (fat LTO, one codegen unit). Its binaries come from target/fast (the servers'
# from target/servers/fast), so a fast build and a release build each keep their own
# compiled files and never undo each other's; ./clay is whichever was built last.

set -e

# --- Options ---
WORLD_FEATURE="shell-worlds"
ONLY=""
ALL=false
FAST=false
usage() {
    echo "Usage: ./build.sh [--all] [--only clay|multi|web] [--no-shell-worlds] [--fast]"
    echo "  (no option)        build ./clay, the standard Clay (with shell worlds)"
    echo "  --all              build ./clay, ./clay_multi and ./clay_web"
    echo "  --only clay        build only ./clay (the same as no option)"
    echo "  --only multi       build only ./clay_multi (the multiuser server)"
    echo "  --only web         build only ./clay_web (the web gateway)"
    echo "  --multiuser        the same as --only multi"
    echo "  --no-shell-worlds  build ./clay without shell worlds"
    echo "  --fast             build in the least time: a bigger, less optimized binary"
}
while [ $# -gt 0 ]; do
    case "$1" in
        --only) shift; ONLY="$1" ;;
        --only=*) ONLY="${1#--only=}" ;;
        --multiuser) ONLY="multi" ;;
        --all) ALL=true ;;
        --no-shell-worlds) WORLD_FEATURE="" ;;
        --fast) FAST=true ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1"; usage; exit 1 ;;
    esac
    shift
done
case "$ONLY" in
    ""|clay|multi|web) ;;
    *) echo "Unknown --only target: $ONLY (clay, multi or web)"; usage; exit 1 ;;
esac
# The cargo profile, and the directory under the target directory its binaries go to.
if $FAST; then
    PROFILE_FLAGS="--profile fast"
    PROFILE_DIR="fast"
else
    PROFILE_FLAGS="--release"
    PROFILE_DIR="release"
fi
if $ALL && [ -n "$ONLY" ]; then
    echo "--all builds everything and --only builds one binary: give one of them"
    usage
    exit 1
fi

# The minimum is Cargo.toml's rust-version (read from it, so the two can't drift apart).
REQUIRED_RUST_VERSION=$(grep -m1 '^rust-version' Cargo.toml 2>/dev/null | cut -d'"' -f2)
REQUIRED_RUST_VERSION=${REQUIRED_RUST_VERSION:-1.89}

echo "=============================================="
echo "  Clay MUD Client - Build Script"
echo "=============================================="
echo ""

# Detect OS and environment
OS="unknown"
IS_TERMUX=false
IS_ANDROID=false

if [ -n "$TERMUX_VERSION" ] || [ -d "/data/data/com.termux" ]; then
    OS="termux"
    IS_TERMUX=true
    IS_ANDROID=true
elif [[ "$OSTYPE" == "linux-gnu"* ]]; then
    OS="linux"
elif [[ "$OSTYPE" == "linux-android"* ]]; then
    OS="android"
    IS_ANDROID=true
elif [[ "$OSTYPE" == "darwin"* ]]; then
    OS="macos"
elif [[ "$OSTYPE" == "msys"* ]] || [[ "$OSTYPE" == "cygwin"* ]] || [[ "$OSTYPE" == "win32"* ]]; then
    OS="windows"
elif [[ "$OSTYPE" == "freebsd"* ]]; then
    OS="freebsd"
fi

echo "Platform:         $OS"
if $FAST; then
    echo "Build:            fast (no LTO: quicker to build, a bigger and slower binary)"
fi

# Check if cargo is installed
if ! command -v cargo &> /dev/null; then
    echo ""
    echo "Error: Cargo is not installed."
    echo ""
    echo "Install Rust via:"
    echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
    exit 1
fi

# Check Rust version
RUST_VERSION=$(rustc --version | grep -oE '[0-9]+\.[0-9]+\.[0-9]+')
echo "Rust version:     $RUST_VERSION (minimum: $REQUIRED_RUST_VERSION)"

version_ge() {
    [ "$(printf '%s\n' "$1" "$2" | sort -V | head -n1)" = "$2" ]
}

if ! version_ge "$RUST_VERSION" "$REQUIRED_RUST_VERSION"; then
    echo ""
    echo "Error: Rust version $REQUIRED_RUST_VERSION or higher is required."
    echo "Update Rust via: rustup update"
    exit 1
fi

# Detect available features
FEATURES=""
HAS_WEBVIEW=false
HAS_AUDIO=false
HAS_MUSL=false
EXTRA_RUSTFLAGS=""
MISSING_DEPS=""
AUDIO_MISSING_DEPS=""
BUILD_TARGET=""

echo ""
echo "Detecting available features..."

# --- TLS ---
# Always rustls, built in (pure Rust, no OpenSSL); nothing to choose.
echo "  [+] rustls (TLS, built in)"

# --- SSH-tunneled transport (--ssh) ---
# Pure Rust (russh + RustCrypto), no system library dependencies - unlike
# webview-gui/native-audio below, always included.
BASE_FEATURES="ssh-transport${WORLD_FEATURE:+,$WORLD_FEATURE}"
FEATURES="$BASE_FEATURES"
echo "  [+] ssh-transport (--ssh tunneling)"
case "$WORLD_FEATURE" in
    shell-worlds) echo "  [+] shell-worlds (local terminal worlds; the servers are built without them)" ;;
    *) echo "  [-] shell-worlds (left out by --no-shell-worlds)" ;;
esac

# --- musl static linking (Linux only) ---
if [ "$OS" = "linux" ]; then
    MUSL_TARGET="x86_64-unknown-linux-musl"
    if rustup target list --installed 2>/dev/null | grep -q "$MUSL_TARGET"; then
        HAS_MUSL=true
        echo "  [+] musl target available ($MUSL_TARGET)"
    else
        echo "  [-] musl target not installed (will use native target)"
        echo "      Install with: rustup target add $MUSL_TARGET"
    fi
fi

# --- Native GUI (GPUI) ---
# Needs a newer Rust than the rest of Clay (GPUI uses library features stabilized
# after 1.89; 1.98 is the release it's tested with): the default toolchain when it's new
# enough, else any rustup toolchain that is. Not on Termux/Android (GPUI has no Android
# backend).
NATIVE_RUST_VERSION="1.98.0"
NATIVE_TOOLCHAIN=""
NATIVE_MISSING_DEPS=""
NATIVE_LINK_DIR=""
HAS_NATIVE_GUI=false

find_native_toolchain() {
    if version_ge "$RUST_VERSION" "$NATIVE_RUST_VERSION"; then
        return 0
    fi
    command -v rustup &> /dev/null || return 1
    local tc ver
    for tc in $(rustup toolchain list 2>/dev/null | awk '{print $1}'); do
        ver=$(rustc +"$tc" --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+')
        if [ -n "$ver" ] && version_ge "$ver" "$NATIVE_RUST_VERSION"; then
            NATIVE_TOOLCHAIN="+$tc"
            return 0
        fi
    done
    return 1
}

check_native_gui() {
    case "$OS" in
        linux)
            if ! command -v pkg-config &> /dev/null; then
                NATIVE_MISSING_DEPS=" pkg-config"
                return 1
            fi
            local pc
            for pc in xkbcommon wayland-client wayland-cursor fontconfig freetype2; do
                if ! pkg-config --exists "$pc" 2>/dev/null; then
                    case "$pc" in
                        xkbcommon) NATIVE_MISSING_DEPS="$NATIVE_MISSING_DEPS libxkbcommon-dev" ;;
                        wayland-*) case "$NATIVE_MISSING_DEPS" in *libwayland-dev*) ;; *) NATIVE_MISSING_DEPS="$NATIVE_MISSING_DEPS libwayland-dev" ;; esac ;;
                        fontconfig) NATIVE_MISSING_DEPS="$NATIVE_MISSING_DEPS libfontconfig-dev" ;;
                        freetype2) NATIVE_MISSING_DEPS="$NATIVE_MISSING_DEPS libfreetype-dev" ;;
                    esac
                fi
            done
            # libxkbcommon-x11: linking wants its development symlink. With only the
            # runtime library installed, a link of our own will do.
            if ! pkg-config --exists xkbcommon-x11 2>/dev/null; then
                local lib
                for lib in /usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 /usr/lib/aarch64-linux-gnu/libxkbcommon-x11.so.0 /usr/lib64/libxkbcommon-x11.so.0 /usr/lib/libxkbcommon-x11.so.0; do
                    if [ -e "$lib" ]; then
                        NATIVE_LINK_DIR="$PWD/target/native-gui-link"
                        mkdir -p "$NATIVE_LINK_DIR"
                        ln -sf "$lib" "$NATIVE_LINK_DIR/libxkbcommon-x11.so"
                        break
                    fi
                done
                [ -n "$NATIVE_LINK_DIR" ] || NATIVE_MISSING_DEPS="$NATIVE_MISSING_DEPS libxkbcommon-x11-dev"
            fi
            [ -z "$NATIVE_MISSING_DEPS" ]
            ;;
        macos|windows)
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

if $IS_ANDROID; then
    echo "  [-] native-gui (not available on Android/Termux)"
elif ! check_native_gui; then
    echo "  [-] native-gui (not available)"
    if [ -n "$NATIVE_MISSING_DEPS" ]; then
        echo "      Missing:$NATIVE_MISSING_DEPS"
        [ "$OS" = "linux" ] && echo "      Install: sudo apt install$NATIVE_MISSING_DEPS"
    fi
elif ! find_native_toolchain; then
    echo "  [-] native-gui (needs Rust $NATIVE_RUST_VERSION or newer; this is $RUST_VERSION)"
    echo "      Update with: rustup update   (or add one: rustup toolchain install 1.98.1)"
else
    HAS_NATIVE_GUI=true
    FEATURES="$FEATURES,native-gui"
    NATIVE_LABEL=${NATIVE_TOOLCHAIN#+}
    echo "  [+] native-gui (native GUI, Rust ${NATIVE_LABEL:-$RUST_VERSION})"
fi

# --- WebView GUI ---
# The native GUI is Clay's GUI. The WebView GUI is Termux's, where the native one can't
# be built, and this script builds it nowhere else (user ruling 2026-11-16): a desktop
# that can't build the native GUI gets a build without a GUI, never the WebView one in
# its place. It stays a compile-time option of Clay's for whoever asks cargo for it
# (`cargo build --release --features webview-gui`); check_webview's desktop arms say what
# that needs, and only its Termux arm is reached from here.
check_webview() {
    case "$OS" in
        linux)
            # Need webkit2gtk and gtk3
            if command -v pkg-config &> /dev/null; then
                if pkg-config --exists webkit2gtk-4.1 2>/dev/null && \
                   pkg-config --exists gtk+-3.0 2>/dev/null; then
                    return 0
                fi
                # Check what's missing for helpful error
                if ! pkg-config --exists webkit2gtk-4.1 2>/dev/null; then
                    MISSING_DEPS="$MISSING_DEPS libwebkit2gtk-4.1-dev"
                fi
                if ! pkg-config --exists gtk+-3.0 2>/dev/null; then
                    MISSING_DEPS="$MISSING_DEPS libgtk-3-dev"
                fi
            else
                MISSING_DEPS="$MISSING_DEPS pkg-config"
            fi
            return 1
            ;;
        macos|windows)
            # WebView is always available (WKWebView / WebView2)
            return 0
            ;;
        termux)
            # Need patched tao/wry, webkit2gtk-4.1, and xorgproto
            local pkgcfg_path="/data/data/com.termux/files/usr/lib/pkgconfig"
            if ! PKG_CONFIG_PATH="$pkgcfg_path" pkg-config --exists webkit2gtk-4.1 2>/dev/null; then
                MISSING_DEPS="$MISSING_DEPS webkit2gtk-4.1"
                echo "      Install: pkg install webkit2gtk-4.1 xorgproto"
                return 1
            fi
            if [ -f "tao-0.34.5-patched/.patched" ] && [ -f "wry-0.48.1-patched/.patched" ]; then
                # Patched dirs exist but [patch.crates-io] may be missing after git stash/pull
                if ! grep -q '\[patch\.crates-io\]' Cargo.toml; then
                    echo "  [?] Re-adding [patch.crates-io] to Cargo.toml..."
                    cat >> Cargo.toml <<'PATCH'

[patch.crates-io]
tao = { path = "tao-0.34.5-patched" }
wry = { path = "wry-0.48.1-patched" }
PATCH
                fi
                return 0
            elif [ -f "patches/apply-patches.sh" ]; then
                echo "  [?] WebView patches not applied, applying now..."
                if ./patches/apply-patches.sh; then
                    return 0
                else
                    echo "  [!] apply-patches.sh failed — webview-gui disabled"
                fi
            fi
            return 1
            ;;
        *)
            return 1
            ;;
    esac
}

add_webview_if_available() {
    if check_webview; then
        HAS_WEBVIEW=true
        FEATURES="$FEATURES,webview-gui"
        echo "  [+] webview-gui (WebView GUI)"
    else
        echo "  [-] webview-gui (not available)"
        if [ -n "$MISSING_DEPS" ]; then
            echo "      Missing:$MISSING_DEPS"
            case "$OS" in
                linux)
                    echo "      Install: sudo apt install$MISSING_DEPS"
                    ;;
            esac
        fi
    fi
}

if $IS_TERMUX; then
    add_webview_if_available
else
    echo "  [-] webview-gui (built only on Termux)"
    if ! $HAS_NATIVE_GUI && ! $IS_ANDROID; then
        echo "      This build will have no GUI: fix what the native GUI is missing, above."
    fi
fi

# --- Native audio ---
check_audio() {
    if $IS_ANDROID; then
        # oboe/NDK C++ deps not available on Termux
        return 1
    fi
    case "$OS" in
        linux)
            if command -v pkg-config &> /dev/null && pkg-config --exists alsa 2>/dev/null; then
                return 0
            fi
            AUDIO_MISSING_DEPS="$AUDIO_MISSING_DEPS libasound2-dev"
            return 1
            ;;
        macos|windows)
            # CoreAudio / WASAPI always available
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

if check_audio; then
    HAS_AUDIO=true
    FEATURES="$FEATURES,native-audio"
    echo "  [+] native-audio (sound playback)"
else
    echo "  [-] native-audio (not available)"
    if [ -n "$AUDIO_MISSING_DEPS" ]; then
        echo "      Missing:$AUDIO_MISSING_DEPS"
        case "$OS" in
            linux)
                echo "      Install: sudo apt install$AUDIO_MISSING_DEPS"
                ;;
        esac
    fi
fi

# --- Termux-specific setup ---
if $IS_TERMUX; then
    # Need -L /system/lib64 for libandroid.so (ndk crate) + rpath so the
    # system libandroid.so (versioned) is found before Termux's stub.
    if [ -f "/system/lib64/libandroid.so" ]; then
        EXTRA_RUSTFLAGS="-L /system/lib64 -C link-arg=-Wl,-rpath,/system/lib64"
        echo "  [+] Android system libraries found"
    elif [ -f "/system/lib/libandroid.so" ]; then
        EXTRA_RUSTFLAGS="-L /system/lib -C link-arg=-Wl,-rpath,/system/lib"
        echo "  [+] Android system libraries found (32-bit)"
    fi
    # webkit2gtk-4.1 pkg-config files live under Termux prefix
    export PKG_CONFIG_PATH="/data/data/com.termux/files/usr/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
fi

# --- Determine build target ---
if [ "$OS" = "linux" ] && $HAS_MUSL && ! $HAS_WEBVIEW && ! $HAS_AUDIO && ! $HAS_NATIVE_GUI; then
    # Static musl build (TUI only, no GUI/audio)
    BUILD_TARGET="--target x86_64-unknown-linux-musl --no-default-features"
else
    # Native target
    BUILD_TARGET="--no-default-features"
fi

# --- Windows static CRT ---
if [ "$OS" = "windows" ]; then
    EXTRA_RUSTFLAGS="-C target-feature=+crt-static"
    echo "  [+] Static CRT linking (no vcruntime140.dll dependency)"
fi

# Where cargo puts the binary for the chosen target, under the target directory given
# (cargo's own `target` by default).
find_built_binary() {
    local dir="${1:-target}"
    if echo "$BUILD_TARGET" | grep -q "musl"; then
        echo "$dir/x86_64-unknown-linux-musl/$PROFILE_DIR/clay"
    elif [ -f "$dir/$PROFILE_DIR/clay" ] || [ -f "$dir/$PROFILE_DIR/clay.exe" ]; then
        if [ -f "$dir/$PROFILE_DIR/clay.exe" ]; then echo "$dir/$PROFILE_DIR/clay.exe"; else echo "$dir/$PROFILE_DIR/clay"; fi
    else
        local native_target
        native_target=$(rustc -vV | grep host | cut -d' ' -f2)
        echo "$dir/$native_target/$PROFILE_DIR/clay"
    fi
}

# --- The two server builds: clay_multi and clay_web ---
# Headless (no GUI or audio features), with ssh-transport so a server binary can still
# attach as a client (`--console=host --ssh`). cargo names every binary `clay`, so they
# are built in their own target directory, leaving cargo's target/release/clay the client
# (see the top of this file); each is then copied here under its own name.
SERVER_TARGET_DIR="target/servers"

# Put a built binary in place under its name. A running ./clay_web (or ./clay) keeps the
# file it was started from busy, so cp over it fails with "Text file busy"; a copy beside
# it moved into place replaces the name while the running program keeps its own file -
# and a server's `kill -USR1` cold reload then starts the new build.
install_binary() {
    local built="$1" dest="$2"
    cp "$built" "$dest.new" && mv -f "$dest.new" "$dest"
}

build_server() {
    local name="$1" feature="$2"
    echo ""
    echo "Building $name (features: ssh-transport,$feature) in $SERVER_TARGET_DIR..."
    if ! RUSTFLAGS="$EXTRA_RUSTFLAGS" cargo build $PROFILE_FLAGS $BUILD_TARGET --target-dir "$SERVER_TARGET_DIR" --features "ssh-transport,$feature" 2>&1; then
        echo "Error: $name failed to build"
        return 1
    fi
    local built
    built=$(find_built_binary "$SERVER_TARGET_DIR")
    install_binary "$built" "./$name"
    echo "  -> ./$name ($(du -h "./$name" | cut -f1))"
}

if [ "$ONLY" = "multi" ] || [ "$ONLY" = "web" ]; then
    case "$ONLY" in
        multi) build_server clay_multi multiuser ;;
        web) build_server clay_web web-front ;;
    esac
    echo ""
    echo "Done."
    exit 0
fi

echo ""
echo "Features: $FEATURES"
echo ""
if $FAST; then
    echo "Building (fast profile)..."
else
    echo "Building release..."
fi
echo ""

# --- Build with fallback ---
build_with_fallback() {
    local features="$1"
    local target_flags="$2"
    local rustflags="$3"
    local desc="$4"
    local toolchain=""
    local flags="$rustflags"
    # The native GUI builds with its own toolchain (when the default is too old) and,
    # on Linux, may need the libxkbcommon-x11 link made above.
    case ",$features," in
        *,native-gui,*)
            toolchain="$NATIVE_TOOLCHAIN"
            [ -n "$NATIVE_LINK_DIR" ] && flags="$flags -L native=$NATIVE_LINK_DIR"
            ;;
    esac

    echo "Attempting: $desc"
    if RUSTFLAGS="$flags" cargo $toolchain build $PROFILE_FLAGS $target_flags --features "$features" 2>&1; then
        return 0
    fi
    return 1
}

BUILD_OK=false

# Try full feature set first
if build_with_fallback "$FEATURES" "$BUILD_TARGET" "$EXTRA_RUSTFLAGS" "full feature build ($FEATURES)"; then
    BUILD_OK=true
fi

# Fallback: try without the native GUI. What comes out has no GUI: the WebView GUI is not
# built in its place (it is Termux's, see above).
if ! $BUILD_OK && $HAS_NATIVE_GUI; then
    echo ""
    echo "Full build failed. Retrying without native-gui (the result has no GUI)..."
    FEATURES=$(echo "$FEATURES" | sed 's/,native-gui//')
    HAS_NATIVE_GUI=false
    if build_with_fallback "$FEATURES" "$BUILD_TARGET" "$EXTRA_RUSTFLAGS" "without native-gui ($FEATURES)"; then
        BUILD_OK=true
    fi
fi

# Fallback: try without audio
if ! $BUILD_OK && $HAS_AUDIO; then
    echo ""
    echo "Full build failed. Retrying without native-audio..."
    FALLBACK_FEATURES=$(echo "$FEATURES" | sed 's/,native-audio//')
    if build_with_fallback "$FALLBACK_FEATURES" "$BUILD_TARGET" "$EXTRA_RUSTFLAGS" "without audio ($FALLBACK_FEATURES)"; then
        BUILD_OK=true
        FEATURES="$FALLBACK_FEATURES"
    fi
fi

# Fallback: try without webview
if ! $BUILD_OK && $HAS_WEBVIEW; then
    echo ""
    echo "Build failed. Retrying without webview-gui..."
    FALLBACK_FEATURES=$(echo "$FEATURES" | sed 's/,webview-gui//' | sed 's/,native-audio//')
    if build_with_fallback "$FALLBACK_FEATURES" "$BUILD_TARGET" "$EXTRA_RUSTFLAGS" "TUI only ($FALLBACK_FEATURES)"; then
        BUILD_OK=true
        FEATURES="$FALLBACK_FEATURES"
    fi
fi

# Fallback: try musl static on Linux
if ! $BUILD_OK && [ "$OS" = "linux" ] && $HAS_MUSL; then
    echo ""
    echo "Build failed. Retrying with musl static build..."
    if build_with_fallback "$BASE_FEATURES" "--target x86_64-unknown-linux-musl --no-default-features" "" "musl static ($BASE_FEATURES)"; then
        BUILD_OK=true
        FEATURES="$BASE_FEATURES"
        BUILD_TARGET="--target x86_64-unknown-linux-musl --no-default-features"
    fi
fi

# Final fallback: minimal build
if ! $BUILD_OK; then
    echo ""
    echo "All attempts failed. Trying minimal build..."
    if build_with_fallback "$BASE_FEATURES" "--no-default-features" "" "minimal ($BASE_FEATURES)"; then
        BUILD_OK=true
        FEATURES="$BASE_FEATURES"
    fi
fi

# --- Termux: reorder RUNPATH so system libandroid.so wins over Termux stub ---
if $BUILD_OK && $IS_TERMUX && $HAS_WEBVIEW; then
    if ! command -v patchelf &>/dev/null; then
        echo "  [+] Installing patchelf (required for Termux webview)..."
        pkg install patchelf -y &>/dev/null || true
    fi
    if command -v patchelf &>/dev/null; then
        patchelf --set-rpath '/system/lib64:/data/data/com.termux/files/usr/lib' "target/$PROFILE_DIR/clay" \
            && echo "  [+] RUNPATH reordered (system libandroid.so takes priority)" \
            || echo "  [!] patchelf failed — binary may not run (CANNOT LINK EXECUTABLE)"
    else
        echo "  [!] patchelf not found and could not be installed."
        echo "      Install manually: pkg install patchelf"
        echo "      Then run: patchelf --set-rpath '/system/lib64:/data/data/com.termux/files/usr/lib' target/$PROFILE_DIR/clay"
    fi
fi

if ! $BUILD_OK; then
    echo ""
    echo "=============================================="
    echo "  Build failed!"
    echo "=============================================="
    echo ""
    echo "Troubleshooting:"
    echo "  1. Make sure Rust is up to date: rustup update"
    echo "  2. Check for missing system libraries above"
    echo "  3. Report issues at: https://github.com/c-hudson/clay/issues"
    exit 1
fi

# Find the built binary
if echo "$BUILD_TARGET" | grep -q "musl"; then
    BINARY_PATH="target/x86_64-unknown-linux-musl/$PROFILE_DIR/clay"
else
    BINARY_PATH="target/$PROFILE_DIR/clay"
fi

if [ ! -f "$BINARY_PATH" ]; then
    # Try native target path
    NATIVE_TARGET=$(rustc -vV | grep host | cut -d' ' -f2)
    BINARY_PATH="target/$NATIVE_TARGET/$PROFILE_DIR/clay"
fi

if [ ! -f "$BINARY_PATH" ]; then
    echo "Error: Could not find built binary"
    exit 1
fi

SIZE=$(du -h "$BINARY_PATH" | cut -f1)

echo ""
echo "=============================================="
echo "  Build successful!"
echo "=============================================="
echo ""
echo "Binary:   $BINARY_PATH ($SIZE)"
echo "Features: $FEATURES"
if $FAST; then
    echo "Build:    fast (for trying a change; ./build.sh without --fast for the release build)"
fi
echo ""
# The client's binary at ./clay too, beside the servers --all builds below; $BINARY_PATH
# stays the client as well (the servers build in their own target directory).
install_binary "$BINARY_PATH" ./clay
echo "Copied to ./clay"
echo ""
echo "Run Clay:"
echo "  ./clay"
if echo "$FEATURES" | grep -q "webview-gui"; then
    echo ""
    echo "Run the WebView GUI, or attach it to a running Clay:"
    echo "  ./$BINARY_PATH --web-gui"
    echo "  ./$BINARY_PATH --web-gui=hostname:port"
fi
if echo "$FEATURES" | grep -q "native-gui"; then
    echo ""
    echo "Run Clay with the native GUI, or attach it to a running Clay:"
    echo "  ./$BINARY_PATH --gui"
    echo "  ./$BINARY_PATH --gui=hostname:port"
fi
echo ""

# --- The servers, only with --all ---
if $ALL; then
    build_server clay_multi multiuser
    build_server clay_web web-front
    echo ""
    echo "Run the multiuser server (accounts in ~/.clay/password.dat):"
    echo "  ./clay_multi"
    echo "Run the web gateway (the first world of ~/.clay/settings.dat):"
    echo "  ./clay_web"
    echo ""
else
    echo "Not built: the servers ./clay_multi and ./clay_web (./build.sh --all, or --only multi|web)"
    echo ""
fi
