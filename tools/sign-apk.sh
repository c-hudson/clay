#!/usr/bin/env bash
# Signs the Android app: tools/sign-apk.sh <aligned.apk> <out.apk>
#
# The one place that signs it, for android.sh and /release (.claude/skills/release/machines.md).
#
# Clay's signing key was replaced on 2027-01-01: the first one's keystore had been in this
# public repository. An APK is now signed with both:
#   - Android 9 (API 28) and later see the new key, with the proof that it follows the old one
#     (the lineage), so it installs over an app signed with the old key. From then on that
#     phone refuses an APK signed with the old key alone.
#   - Android 8 (API 26-27) can't replace a key: it goes on with the old one.
# 28, not apksigner's own 33: below it, a phone would go on trusting the old key.
#
# Everything is outside the repository, in ~/.clay-signing (a tracked file that stops being
# tracked is deleted by checking out an older commit and coming back). None of it can be made
# again: without the new keystore no installed Clay can be updated. Passwords are read from
# their files by apksigner itself, and never appear in a command line or in its output.
set -euo pipefail

APKSIGNER="${APKSIGNER:-$HOME/Android/Sdk/build-tools/36.1.0/apksigner}"
KEYS="$HOME/.clay-signing"
OLD_KEYSTORE="$KEYS/clay-release.keystore"
OLD_PASS="$HOME/.clay-keystore-pass"
NEW_KEYSTORE="$KEYS/clay-release-2.keystore"
NEW_PASS="$HOME/.clay-keystore-pass.new"
LINEAGE="$KEYS/clay-release.lineage"
# The certificates' SHA-256: public, in every signed APK.
OLD_CERT=2dee6b11ab0a0c228747e29e16a8722f0c073df02152b702728c0ba5a7ab552a
NEW_CERT=ca9058e7c3458ac761442868d7c60ee31f3ea1b0fce605c92b8f81aa9ed696b1

die() { echo "sign-apk: $*" >&2; exit 1; }

[[ $# -eq 2 ]] || die "usage: tools/sign-apk.sh <aligned.apk> <out.apk>"
in="$1" out="$2"
for f in "$in" "$APKSIGNER" "$OLD_KEYSTORE" "$OLD_PASS" "$NEW_KEYSTORE" "$NEW_PASS" "$LINEAGE"; do
    [[ -f "$f" ]] || die "not found: $f"
done

rm -f "$out" "$out.idsig"
"$APKSIGNER" sign \
    --ks "$OLD_KEYSTORE" --ks-key-alias clay --ks-pass "file:$OLD_PASS" \
    --next-signer \
    --ks "$NEW_KEYSTORE" --ks-key-alias clay --ks-pass "file:$NEW_PASS" \
    --lineage "$LINEAGE" \
    --rotation-min-sdk-version 28 \
    --out "$out" "$in" || die "apksigner failed"

# What a phone of each kind sees. An APK signed with one key only would verify too.
sees() {
    local api="$1" cert="$2" certs
    certs=$("$APKSIGNER" verify --min-sdk-version "$api" --max-sdk-version "$api" --print-certs "$out" 2>/dev/null) \
        || die "$out does not verify for API $api"
    [[ "$(grep -c 'certificate SHA-256 digest' <<<"$certs")" == 1 && "$certs" == *"$cert"* ]] \
        || die "$out has the wrong key for API $api"
}
sees 26 "$OLD_CERT"
sees 28 "$NEW_CERT"
sees 36 "$NEW_CERT"
echo "sign-apk: $out is signed with the new key (Android 9 and later) and the old one (Android 8)"
