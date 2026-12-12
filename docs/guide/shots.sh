#!/bin/bash
# Retakes the guide's pictures: docs/guide/images/*.png.
#
#   docs/guide/shots.sh                 every picture but the phone's
#   docs/guide/shots.sh main worlds     only those (names: see the `want` lines below)
#   docs/guide/shots.sh android         the two phone pictures (see below)
#   docs/guide/shots.sh --raw <dir> …   also keep the untrimmed captures in <dir>
#
# Nothing here touches your own ~/.clay or opens a window on your desktop: Clay runs on a
# temporary HOME with made-up worlds, against demo-mud.py (a made-up game), and every
# picture is drawn off screen.
#
# Needs:
#   target/native-gui/debug/clay built with the snapshot harness:
#       NATIVE_GUI_FEATURES=native-gui-snapshot tests/native_gui/cargo-native.sh build
#   target/x86_64-unknown-linux-musl/debug/clay (the default build), for the terminal picture
#   python3 with PIL; firefox + geckodriver (the browser pictures); broadwayd + PyGObject
#   with Vte 2.91 (the terminal picture).
#   The two phone pictures are taken only when asked for by name (android) and only from a
#   running Android *emulator*: they reinstall the app there, which wipes its data.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
HERE=$ROOT/docs/guide
GUI=$ROOT/target/native-gui/debug/clay
TUI=$ROOT/target/x86_64-unknown-linux-musl/debug/clay
OUT=$HERE/images
MUD=19781; WEB=19782; BW=:48
RAW=
if [ "${1:-}" = --raw ]; then RAW=$2; shift 2; fi
ONLY=" $* "
want() { [ "$ONLY" = "  " ] || [[ "$ONLY" == *" $1 "* ]]; }
asked() { [[ "$ONLY" == *" $1 "* ]]; }

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
for bin in "$GUI" "$TUI"; do
    got=$("$bin" --version 2>/dev/null | sed -n 's/^Clay v\([0-9.]*\).*/\1/p' | head -1)
    if [ "$got" != "$VERSION" ]; then
        echo "shots.sh: $bin is version '${got:-missing}', Cargo.toml says $VERSION: rebuild it" >&2
        exit 1
    fi
done

WORK=$(mktemp -d)
[ -n "$RAW" ] || RAW=$WORK/raw
mkdir -p "$RAW" "$OUT"
PIDS=()
cleanup() {
    for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
    wait 2>/dev/null
    rm -rf "$WORK"
}
trap cleanup EXIT

port_free() { ! (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }
wait_port() {   # wait_port <port>: until something listens there (10 s)
    for _ in $(seq 100); do
        port_free "$1" || return 0
        sleep 0.1
    done
    echo "shots.sh: nothing is listening on port $1" >&2
    return 1
}

# The two actions of chapter 5, as settings.dat holds them.
ACTIONS=$(cat <<'EOF'
[action:quiet_crier]
match_type=wildcard
pattern.0.text=The town crier shouts, *
command=/gag

[action:wave_back]
match_type=wildcard
pattern.0.text=* waves at you.
command=wave $1
EOF
)

# "live": one world connected to the demo game. For pictures of a session.
home_live() {   # home_live <home name> <actions>
    mkdir -p "$WORK/$1/.clay"; chmod 700 "$WORK/$1/.clay"
    cat > "$WORK/$1/.clay/settings.dat" <<EOF
[global]
http_enabled=true
http_port=$WEB
more_mode=false

[world:Stonebridge]
world_type=mud
hostname=127.0.0.1
port=$MUD
use_ssl=false

[action:connect_at_start]
command=/connect Stonebridge
startup=true

$2
EOF
}

# "showcase": the worlds and actions a reader has after following the guide, nothing
# connected, so no test address shows in a list or an editor. It is an ordinary headless
# Clay (-D) on Clay's own port 9000 when that is free, so Settings shows what a reader's
# does. -D listens on every interface, hence the random password for the few seconds it runs.
SHOW=9000
port_free $SHOW || { SHOW=19783; echo "shots.sh: port 9000 is taken; the Web page picture will show a custom port" >&2; }
SHOW_PW=$(head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n')
home_showcase() {
    mkdir -p "$WORK/show/.clay"; chmod 700 "$WORK/show/.clay"
    cat > "$WORK/show/.clay/settings.dat" <<EOF
[global]
http_enabled=true
http_port=$SHOW
websocket_password=$SHOW_PW

[world:Stonebridge]
world_type=mud
hostname=stonebridge.example
port=4000
use_ssl=false

[world:Lanternlight]
world_type=mud
hostname=lantern.example
port=6250
use_ssl=true

[world:OldHarbor]
world_type=mud
hostname=oldharbor.example
port=2525
use_ssl=false

$ACTIONS
EOF
}

start_server() {   # start_server <home name> <port>: a loopback-only Clay, password "guide"
    HOME=$WORK/$1 CLAY_WS_PASSWORD=guide "$GUI" --local-server --port="$2" > "$WORK/$1.log" 2>&1 &
    PIDS+=($!)
    wait_port "$2"
}

stop_last() {   # whatever was started last
    kill "${PIDS[-1]}" 2>/dev/null; wait "${PIDS[-1]}" 2>/dev/null
    unset 'PIDS[-1]'
}

native() {   # native <home name> <port> <password> <picture> <window kind or ""> <steps> [menu]
    HOME=$WORK/$1 CLAY_PASSWORD=$3 CLAY_SNAPSHOT_WINDOW="$5" CLAY_SNAPSHOT_INPUT="$6" \
        CLAY_SNAPSHOT_MENU="${7:-}" "$GUI" --gui=127.0.0.1:"$2" --gui-snapshot="$RAW/$4.png" 2>&1 \
        | grep -E 'snapshot|panic|error' | sed "s|$RAW/||" | head -3
}

python3 -I "$HERE/demo-mud.py" $MUD "$WORK/mud.log" & PIDS+=($!)
wait_port $MUD

# ---- a session: the main window, its menu, the browser, the two actions at work -----
if want main || want menu; then
    home_live live ""
    start_server live $WEB
    sleep 2   # the startup action's connect, and the game's welcome
    want main && native live $WEB guide main "" "type:look;key:enter;pump:900"
    want menu && native live $WEB guide menu "" "pump:300" main
    stop_last
fi
if want browser; then   # its own session, so the page shows one `look`, not every picture's
    home_live web ""
    start_server web $WEB
    sleep 2
    python3 -I "$HERE/webshot.py" "http://127.0.0.1:$WEB/clay/" guide "$RAW/web-login.png" "$RAW/web-phone.png" 400 720 2 \
        | sed "s|$RAW/||"
    stop_last
fi
if want actions-at-work; then
    home_live work "$ACTIONS"
    : > "$WORK/mud.log"
    start_server work $WEB
    sleep 2
    native work $WEB guide actions-at-work "" "type:look;key:enter;pump:1200"
    stop_last
    # The proof behind chapter 5: the reply reached the game.
    grep -qx 'wave Tobias' "$WORK/mud.log" || { echo "shots.sh: the auto-reply never reached the game" >&2; exit 1; }
fi

# ---- the lists and editors ---------------------------------------------------------
if want worlds || want world-editor || want actions || want action-gag || want settings \
    || want web || want remote; then
    home_showcase
    HOME=$WORK/show "$GUI" -D > "$WORK/show.log" 2>&1 & PIDS+=($!)
    wait_port $SHOW
    sleep 1
    s() { native show $SHOW "$SHOW_PW" "$@"; }
    want worlds && s worlds worlds "open:world-selector;win:worlds;resize:640,330;wait:200"
    want world-editor && s world-editor worlds "open:world-editor;win:worlds;resize:640,400;wait:200"
    want actions && s actions actions "open:actions;win:actions;resize:760,300;wait:200"
    want action-gag && s action-gag actions "type:/actions quiet_crier;key:enter;pump:700"
    want settings && s settings settings "open:setup;wait:200"
    # A click in the Password box, then a made-up password typed into it.
    want web && s web settings "open:web;win:settings;resize:560,560;down:360,294;up:360,294;text:a-phrase-only-you-know;wait:300"
    want remote && s remote settings "open:server;win:settings;resize:560,400;down:360,65;up:360,65;text:192.168.1.20;wait:300"
    stop_last
fi

# ---- a brand-new Clay: no worlds yet ------------------------------------------------
if want fresh; then
    mkdir -p "$WORK/fresh/.clay"; chmod 700 "$WORK/fresh/.clay"
    printf '[global]\nhttp_enabled=true\nhttp_port=%s\nwebsocket_password=%s\n' 19784 "$SHOW_PW" > "$WORK/fresh/.clay/settings.dat"
    HOME=$WORK/fresh "$GUI" -D > "$WORK/fresh.log" 2>&1 & PIDS+=($!)
    wait_port 19784
    sleep 1
    native fresh 19784 "$SHOW_PW" fresh "" "pump:500"
    stop_last
fi

# ---- the terminal ------------------------------------------------------------------
if want terminal; then
    home_live term ""
    broadwayd $BW > "$WORK/bw.log" 2>&1 & PIDS+=($!)
    sleep 1
    GDK_BACKEND=broadway BROADWAY_DISPLAY=$BW timeout 60 python3 "$HERE/termshot.py" \
        "$RAW/terminal.png" "$WORK/term" 84 20 'look\r' -- "$TUI" --console --standalone 2>&1 \
        | grep termshot | sed "s|$RAW/||"
    stop_last
fi

# ---- the phone (only by name, only an emulator) --------------------------------------
if asked android; then
    ADB=${ADB:-$HOME/Android/Sdk/platform-tools/adb}
    DEV=$("$ADB" devices 2>/dev/null | awk '/^emulator-[0-9]+\tdevice/ { print $1; exit }')
    if [ -z "$DEV" ]; then
        echo "shots.sh: no running Android emulator: the phone pictures are left as they are" >&2
    else
        a() { "$ADB" -s "$DEV" "$@"; }
        retype() {   # retype <x> <y> <text>: tap a field, empty it, type, hide the keyboard
            a shell input tap "$1" "$2"; sleep 1.5
            a shell input keyevent 123
            for _ in $(seq 24); do a shell input keyevent 67; done
            a shell input text "$3"; sleep 0.5
            a shell input keyevent 4; sleep 1
        }
        a uninstall com.clay.mudclient > /dev/null 2>&1
        a install "$ROOT/android/clay-android.apk" > /dev/null
        a shell pm grant com.clay.mudclient android.permission.POST_NOTIFICATIONS
        a shell am start -n com.clay.mudclient/.MainActivity > /dev/null
        sleep 7
        a exec-out screencap -p > "$RAW/android-chooser.png"
        a shell input tap 727 1430   # CONNECT TO A SERVER
        sleep 4
        retype 800 505 192.168.1.20      # Host
        retype 800 1125 203.0.113.5      # Remote Host
        a shell input tap 540 1900; sleep 1.5
        a exec-out screencap -p > "$RAW/android-server.png"
        echo "android: android-chooser.png android-server.png"
    fi
fi

# ---- trim, and keep only what changed ----------------------------------------------
python3 -I - "$RAW" "$OUT" <<'PYEOF'
import os
import sys

from PIL import Image, ImageChops

raw, out = sys.argv[1:3]
# picture in docs/guide/images <- (capture, crop): a box in the capture's own pixels, a
# (width, height) cut from its centre, or None
PICTURES = {
    "main": ("main", None),
    "fresh": ("fresh", None),
    "menu": ("menu", (0, 110, 430, 1064)),
    "before": ("main", (0, 690, 1340, 940)),
    "after": ("actions-at-work", (0, 690, 1340, 988)),
    "worlds": ("worlds", None),
    "world-editor": ("world-editor", None),
    "actions": ("actions", None),
    "action-gag": ("action-gag", None),
    "settings": ("settings", None),
    "web": ("web", None),
    "remote": ("remote", None),
    "web-login": ("web-login", (840, 560)),
    "web-phone": ("web-phone", None),
    "terminal": ("terminal", None),
    "android-chooser": ("android-chooser", (40, 860, 1040, 1530)),
    "android-server": ("android-server", (0, 62, 1080, 1640)),
}
for name, (capture, box) in PICTURES.items():
    src = os.path.join(raw, capture + ".png")
    if not os.path.exists(src):
        continue
    im = Image.open(src).convert("RGB")
    if box and len(box) == 2:
        left, top = (im.width - box[0]) // 2, (im.height - box[1]) // 2
        box = (left, top, left + box[0], top + box[1])
    if box:
        im = im.crop(box)
    dst = os.path.join(out, name + ".png")
    if os.path.exists(dst):
        old = Image.open(dst).convert("RGB")
        if old.size == im.size and ImageChops.difference(old, im).getbbox() is None:
            continue
    im.save(dst, optimize=True)
    print(f"images/{name}.png  {im.size[0]}x{im.size[1]}  {os.path.getsize(dst) // 1024} KB")
PYEOF
