#!/bin/bash
# The native GUI against a Pueblo game, offscreen: reference/fake-pueblo-mud.py (a
# PennMUSH-style one and a TinyMUX-style one) -> `clay --local-server` ->
# `clay --gui-snapshot`, driven by CLAY_SNAPSHOT_INPUT steps (ui/snapshot.rs: `links:`,
# `presslink:`, `pics:`, `key:`...). Each fake game logs what it receives, which is how a
# click's command is checked. Pictures come from files (CLAY_SNAPSHOT_PICTURES stands in
# for the host pictures.test): nothing leaves this machine.
#   tests/native_gui/pueblo.sh <outdir> [scenario...]     (default: all)
# Scenarios: links, linkmode, picture, failed, split, dropped, more; and `custom`, which
# runs the steps in $STEPS after the room is up (PICTURE names room #1's picture file).
# Needs target/native-gui/debug/clay built with NATIVE_GUI_FEATURES=native-gui-snapshot.
set -u
OUT=${1:?usage: pueblo.sh <outdir> [scenario...]}; shift
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
CLAY=${CLAY_NATIVE:-$ROOT/target/native-gui/debug/clay}
PENN=19411; MUX=19412; WEB=19413
PASS=0; FAIL=0
mkdir -p "$OUT"

# A PNG of W x H in four coloured quarters with a white frame, without any library.
png() {   # png <file> <w> <h>
    python3 -I - "$@" <<'PY'
import struct, sys, zlib
path, w, h = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
rows = bytearray()
for y in range(h):
    rows.append(0)
    for x in range(w):
        edge = x < 3 or y < 3 or x >= w - 3 or y >= h - 3
        quarter = ((200, 40, 40), (40, 160, 60), (50, 90, 220), (220, 180, 40))[(x * 2 >= w) + 2 * (y * 2 >= h)]
        rows += bytes((255, 255, 255) if edge else quarter)
def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
with open(path, "wb") as f:
    f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b""))
PY
}

# run <name> <picture file name in room #1> <steps> : prints the harness's lines, leaves
# $LOG (them), $RX_PENN and $RX_MUX (what each game received).
run() {
    local name=$1 picture=$2 steps=$3
    WORK=$(mktemp -d)
    LOG=$WORK/snapshot.log; RX_PENN=$WORK/penn.rx; RX_MUX=$WORK/mux.rx
    : > "$RX_PENN"; : > "$RX_MUX"
    mkdir -p "$WORK/home/.clay" "$WORK/pictures"; chmod 700 "$WORK/home/.clay"
    png "$WORK/pictures/room.png" 300 130
    png "$WORK/pictures/tall.png" 200 900
    png "$WORK/pictures/wide.png" 2400 300
    cat > "$WORK/home/.clay/settings.dat" <<CONF
[global]
http_enabled=true
http_port=$WEB
more_mode=${MORE_MODE:-false}

[world:Penn]
world_type=mud
hostname=127.0.0.1
port=$PENN
use_ssl=false
pueblo_enabled=true

[world:Mux]
world_type=mud
hostname=127.0.0.1
port=$MUX
use_ssl=false
pueblo_enabled=true

[action:connect-penn]
command=/connect Penn
startup=true

[action:connect-mux]
command=/connect Mux
startup=true

[action:golinks]
command=/links
CONF
    python3 -I "$ROOT/reference/fake-pueblo-mud.py" $PENN --style penn --picture "http://pictures.test/$picture" --rxlog "$RX_PENN" > "$WORK/penn.log" 2>&1 &
    local penn=$!
    python3 -I "$ROOT/reference/fake-pueblo-mud.py" $MUX --style mux --picture "http://pictures.test/${MUX_PICTURE:-room.png}" --rxlog "$RX_MUX" > "$WORK/mux.log" 2>&1 &
    local mux=$!
    sleep 0.5
    HOME=$WORK/home CLAY_WS_PASSWORD=pueblo "$CLAY" --local-server --port=$WEB > "$WORK/server.log" 2>&1 &
    local server=$!
    sleep 3
    echo "=== $name ==="
    (cd "$OUT" && HOME=$WORK/client CLAY_PASSWORD=pueblo CLAY_SNAPSHOT_PICTURES=$WORK/pictures CLAY_SNAPSHOT_PICTURE_DELAY=${PICTURE_DELAY:-0} \
        CLAY_SNAPSHOT_PICTURES_KEPT=${PICTURES_KEPT:-} \
        CLAY_SNAPSHOT_INPUT="$steps" "$CLAY" --gui=127.0.0.1:$WEB --gui-snapshot="$OUT/$name.png") > "$LOG" 2>&1
    grep -a "^snapshot" "$LOG"
    sed 's/^/penn got: /' "$RX_PENN"; sed 's/^/mux got: /' "$RX_MUX"
    # Only our own processes.
    kill $server $penn $mux 2>/dev/null
    wait $server $penn $mux 2>/dev/null
}

# want <what> <file> <pattern> / wantnot: a line of the run matching (or none matching).
want() { if grep -aEq -- "$3" "$2"; then PASS=$((PASS + 1)); else FAIL=$((FAIL + 1)); echo "FAILED: $1 (no /$3/)"; fi; }
wantnot() { if grep -aEq -- "$3" "$2"; then FAIL=$((FAIL + 1)); echo "FAILED: $1 (found /$3/)"; else PASS=$((PASS + 1)); fi; }
done_run() { [ -n "${KEEP_WORK:-}" ] && echo "kept: $WORK" || rm -rf "$WORK"; }

# The first steps of every run: the PennMUSH-style world in front, and its room as HTML
# (the games switch a moment after the connect, once Clay has answered their banner).
LOOK="type:look;key:enter;pump:1200"
START="type:/world Penn;key:enter;pump:600;$LOOK"

scenarios=${*:-links linkmode picture failed split dropped more}
for s in $scenarios; do
    case $s in
        links)
            # The room's links as the output draws them; the mouse over an exit shows its
            # command; a click sends exactly that; the right-click menu sends too.
            run links room.png "$START;links:room1;hoverlink:2;links:hover;shot:links-hover.png;presslink:2;pump:1200;links:room2;rpresslink:3;shot:links-menu.png;menupress:0;pump:800;rpresslink:4;menupress:1;state:end"
            want "the room's three command links" "$LOG" 'snapshot-links: room1 count=3 \[0\] ord=0 command="look #1" .* \[1\] ord=0 command="look #3" .* \[2\] ord=0 command="goto #2" hint="Go north"'
            want "the panel under the mouse" "$LOG" 'snapshot-links: hover .* panel=true mode=off'
            want "the click's command reached the game as written" "$RX_PENN" '^goto #2$'
            want "the next room's links under the first's" "$LOG" 'snapshot-links: room2 count=5 .* \[3\] ord=0 command="look #2" .* \[4\] ord=0 command="goto #1" hint="Go south"'
            want "Send Command from the menu" "$RX_PENN" '^look #2$'
            want "Copy Command from the menu" "$LOG" '^snapshot-clipboard: goto #1$'
            wantnot "nothing else was sent" "$RX_PENN" '^(goto #1|look #1|look #3)$'
            done_run ;;
        linkmode)
            # Esc-k chooses the bottom-most link; Tab and Shift+Tab step round; Enter sends
            # and leaves; /links enters too; Esc-k pressed in link mode leaves (its Esc leaves,
            # its k doesn't come back in); another key leaves and does what it does.
            run linkmode room.png "$START;key:escape;key:k;links:entered;shot:linkmode-chosen.png;key:tab;links:tab;key:shift-tab;key:shift-tab;links:back2;key:up;links:up;key:enter;pump:1200;links:sent;type:/links;key:enter;links:typed;key:escape;key:k;links:left;key:escape;key:k;links:again;key:pageup;links:pageup;state:pageup;key:pagedown;type:/golinks;key:enter;pump:800;links:action"
            want "entered on the bottom-most" "$LOG" 'snapshot-links: entered count=3 .* panel=true mode=on link=3/3 command="goto #2" hint="Go north" reversed=Some\("North"\)'
            want "Tab wraps to the first" "$LOG" 'snapshot-links: tab .* mode=on link=1/3 command="look #1"'
            want "Shift+Tab twice: the second" "$LOG" 'snapshot-links: back2 .* mode=on link=2/3 command="look #3"'
            want "Up: the one before" "$LOG" 'snapshot-links: up .* mode=on link=1/3 command="look #1"'
            want "Enter sent the chosen link" "$RX_PENN" '^look #1$'
            want "and left link mode" "$LOG" 'snapshot-links: sent .* mode=off'
            want "/links enters" "$LOG" 'snapshot-links: typed .* mode=on link=[0-9]+/[0-9]+ command="goto #2"'
            want "Esc-k pressed in link mode leaves" "$LOG" 'snapshot-links: left .* mode=off'
            want "Esc-k again enters" "$LOG" 'snapshot-links: again .* mode=on'
            want "another key leaves" "$LOG" 'snapshot-links: pageup .* mode=off'
            want "and does what it does (Page Up scrolled)" "$LOG" 'snapshot-state: pageup .* follow=false'
            want "a /links the server ran (an action) comes back here" "$LOG" 'snapshot-links: action .* mode=on'
            wantnot "only the one link was sent" "$RX_PENN" '^(goto|look #3)'
            done_run ;;
        picture)
            # A picture: 16 rows kept while it is on its way, the rows its size needs once
            # it is here (300x130 at 18px rows: 8), found by the mouse on every row of it.
            PICTURE_DELAY=1500 run picture room.png "pictures:nowait;$START;pics:loading;state:loading;shot:picture-loading.png;pictures:wait;pics:loaded;state:loaded;shot:picture-loaded.png;presstext:The room"
            want "room kept while it loads" "$LOG" 'snapshot-pics: loading \[seq=[0-9]+ url="http://pictures.test/room.png" look=loading text="The room" rows=16 painted_rows=16'
            want "its own rows once here" "$LOG" 'snapshot-pics: loaded \[seq=[0-9]+ url="http://pictures.test/room.png" look=ready 300x130 .* rows=8 painted_rows=8 .* on_first_row=Some\("picture \\"http://pictures.test/room.png\\" alt \\"The room\\" text \\"The room\\""\) on_last_row=Some\("picture'
            want "a click on the picture opens its address" "$LOG" '^snapshot-opened: http://pictures.test/room.png$'
            done_run
            # Taller than 16 rows and wider than the pane: reduced, never enlarged.
            run picture-tall tall.png "$START;pics:tall;shot:picture-tall.png"
            want "a tall picture takes 16 rows" "$LOG" 'snapshot-pics: tall \[seq=[0-9]+ url="http://pictures.test/tall.png" look=ready 200x900 .* rows=16 painted_rows=16'
            done_run
            run picture-wide wide.png "$START;pics:wide;shot:picture-wide.png"
            want "a wide picture is reduced to the pane" "$LOG" 'snapshot-pics: wide \[seq=[0-9]+ url="http://pictures.test/wide.png" look=ready 2400x300 .* rows=[0-9]+ painted_rows=[0-9]+ top=[0-9]+ x=4\.\.7[0-9][0-9] '
            done_run ;;
        failed)
            # A picture that can't be had is its link: one row of its alt text.
            run failed missing.png "$START;pics:failed;shot:picture-failed.png;presstext:The room"
            want "a failed picture is one row" "$LOG" 'snapshot-pics: failed \[seq=[0-9]+ url="http://pictures.test/missing.png" look=failed text="The room" rows=1 painted_rows=1 .* on_first_row=Some\("picture \\"http://pictures.test/missing.png\\"'
            want "and a click on it opens the address" "$LOG" '^snapshot-opened: http://pictures.test/missing.png$'
            done_run ;;
        split)
            # The other pane (the TinyMUX-style game, above): its own links, picture and
            # world - a click there goes to that game and the focus stays below.
            run split room.png "$START;type:/split Mux;key:enter;key:shift-tab;$LOOK;key:shift-tab;worlds:split;olinks:mux;opics:mux;links:penn;shot:split-panes.png;opresslink:1;pump:1200;worlds:after;olinks:mux2;shot:split-after.png;opresstext:Help;worlds:web"
            want "split, the focus below" "$LOG" 'snapshot-worlds: split main=Penn .* split\[other=Mux top'
            want "the other pane's links" "$LOG" 'snapshot-olinks: mux count=2 \[0\] ord=0 command="look Widget" .* \[1\] ord=0 command="North"'
            want "the other pane's picture" "$LOG" 'snapshot-opics: mux \[seq=[0-9]+ url="http://pictures.test/room.png" look=ready 300x130 .* text="\[image\]" rows=8'
            want "the focused pane's links are its own" "$LOG" 'snapshot-links: penn count=[0-9]+ .*command="goto #2" hint="Go north"'
            want "the click went to the other pane's game" "$RX_MUX" '^North$'
            wantnot "and not to the focused one's" "$RX_PENN" '^North$'
            want "the focus stayed" "$LOG" 'snapshot-worlds: after main=Penn .* split\[other=Mux top'
            want "the other pane moved on" "$LOG" 'snapshot-olinks: mux2 count=[0-9]+ .*command="South"'
            want "a web link there goes where the game's mark says, not what its words say" "$LOG" '^snapshot-opened: https://example.com/help$'
            want "and following it leaves the focus too" "$LOG" 'snapshot-worlds: web main=Penn .* split\[other=Mux top'
            done_run ;;
        dropped)
            # More pictures than are kept (one here; 64 for real): the one drawn longest ago
            # is dropped, from memory and from the window's atlas, and fetched again when
            # its line is drawn again.
            PICTURES_KEPT=1 run dropped wide.png "$START;pics:first;type:/world Mux;key:enter;pump:600;sleep:2500;$LOOK;pics:second;sleep:2500;type:/world Penn;key:enter;pump:800;pics:back;shot:dropped-back.png"
            want "the first picture" "$LOG" 'snapshot-pics: first \[seq=[0-9]+ url="http://pictures.test/wide.png" look=ready 2400x300 .* kept=1$'
            want "the second took its place" "$LOG" 'snapshot-pics: second \[seq=[0-9]+ url="http://pictures.test/room.png" look=ready 300x130 .* kept=1$'
            # (Two kept now: the second was on screen a moment ago, and one on screen is never dropped.)
            want "the first came back, fetched again" "$LOG" 'snapshot-pics: back \[seq=[0-9]+ url="http://pictures.test/wide.png" look=ready 2400x300 .* rows=6 painted_rows=6 .* kept=2$'
            done_run ;;
        more)
            # More-mode counts a picture's rows as they will be drawn: the room is 8 lines,
            # but with 16 rows kept for its picture it is more than a screenful (24 rows).
            MORE_MODE=true run more room.png "$START;state:more;key:tab;state:released"
            want "the screenful is full before the room ends" "$LOG" 'snapshot-state: more .* held=[1-9][0-9]* .* paused=true'
            want "Tab lets the rest through" "$LOG" 'snapshot-state: released .* held=0 pending=0 paused=false'
            done_run ;;
        custom)
            run custom "${PICTURE:-room.png}" "$START;${STEPS:?custom needs STEPS}"
            done_run ;;
        *) echo "unknown scenario $s"; FAIL=$((FAIL + 1)) ;;
    esac
done
echo "pueblo: $PASS checks passed, $FAIL failed"
[ $FAIL -eq 0 ]
