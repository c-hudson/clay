#!/bin/bash
# Drop the parts of the native GUI's bundled JetBrains Mono NL faces that nothing can reach,
# and write them to assets/native-gui/fonts/.
#
#   tools/subset-fonts.sh <folder of full JetBrainsMonoNL-*.ttf faces> [out folder]
#
# Every character stays (1,363 in each face, all 16 alike: `bundled_faces_keep_every_character`
# checks it), with its outline, hinting and metrics, so nothing draws differently anywhere.
# What goes:
# - about 200 glyphs no character maps to: the alternates that ligature and stylistic-set
#   features reach, which the "NL" (no ligatures) faces don't have;
# - the glyph-name table (`post` format 3), which no renderer reads;
# - four name records describing those stylistic sets.
# It took the 16 faces from 3.38 MB to 2.83 MB (2026-12-10).
#
# Why not cut to the web's Latin subset (`fonts::in_primary_subset`, 0.56 MB)? The GUI
# draws more than that subset from these faces. A cluster the system's monospace font
# can't draw goes to JetBrains Mono instead (output.rs `text_runs`: DejaVu Sans Mono has no
# precomposed Vietnamese "ế"), and that cut drew "Tiếng" as "Tiếńg". User ruling 2026-12-10:
# keep every character.
#
# The full faces: JetBrains Mono 2.304 (name ID 5 "Version 2.304; ttfautohint
# (v1.8.4.7-5d5b)"), the "NL" TTFs of the release at
# https://github.com/JetBrains/JetBrainsMono/releases (fonts/ttf/), or this repository's
# copies before the cut: `git show 9c0f034:assets/native-gui/fonts/JetBrainsMonoNL-Regular.ttf`.
#
# Needs fontTools (`pip install fonttools`). Without pip, unpack its py3-none-any wheel from
# PyPI into a folder and point FONTTOOLS_PATH at it.
set -euo pipefail

SRC=${1:?usage: tools/subset-fonts.sh <folder of full faces> [out folder]}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${2:-$ROOT/assets/native-gui/fonts}
PY=${PYTHON:-python3}
if [ -n "${FONTTOOLS_PATH:-}" ]; then
    export PYTHONPATH="$FONTTOOLS_PATH${PYTHONPATH:+:$PYTHONPATH}"
fi

shopt -s nullglob
faces=("$SRC"/JetBrainsMonoNL-*.ttf)
[ ${#faces[@]} -eq 16 ] || { echo "expected 16 JetBrainsMonoNL-*.ttf faces in $SRC, found ${#faces[@]}" >&2; exit 1; }
mkdir -p "$OUT"
for face in "${faces[@]}"; do
    name=$(basename "$face")
    [ "$(cd "$(dirname "$face")" && pwd)/$name" != "$(cd "$OUT" && pwd)/$name" ] \
        || { echo "the source and output are the same file: $name" >&2; exit 1; }
    # Every character (`*`) and every name record are kept: the typographic family and
    # style (IDs 16 and 17) are how "JetBrains Mono NL" at weights 100-800 finds the right
    # face. Hinting is kept too.
    "$PY" -m fontTools.subset "$face" \
        --unicodes='*' \
        --layout-features='*' \
        --name-IDs='*' --name-languages='*' --name-legacy \
        --notdef-outline \
        --output-file="$OUT/$name"
    printf '%-40s %7d -> %7d bytes\n' "$name" "$(stat -c %s "$face")" "$(stat -c %s "$OUT/$name")"
done
