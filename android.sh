#!/usr/bin/env bash
# Clay Android-only release script
# Usage: ./android.sh [version]
#   version: e.g. "1.2.0" or "v1.2.0" (optional; defaults to Cargo.toml version)
export APKSIGNER=/home/adrick/Android/Sdk/build-tools/36.1.0/apksigner

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

# ─── Colors ──────────────────────────────────────────────────────────────────
RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'; CYAN='\033[0;36m'; BOLD='\033[1m'; RESET='\033[0m'

log()  { echo -e "${CYAN}[android]${RESET} $*"; }
ok()   { echo -e "${GREEN}[  OK  ]${RESET} $*"; }
warn() { echo -e "${YELLOW}[ WARN ]${RESET} $*"; }
err()  { echo -e "${RED}[ERROR ]${RESET} $*" >&2; }
die()  { err "$*"; exit 1; }

# ─── Step 1: Determine version ───────────────────────────────────────────────
if [[ -n "${1:-}" ]]; then
    RAW_VERSION="${1}"
    BARE_VERSION="${RAW_VERSION#v}"
    BARE_VERSION="${BARE_VERSION// /-}"
    VERSION="v${BARE_VERSION}"
else
    BARE_VERSION=$(sed -n '3p' Cargo.toml | grep -oP '(?<=version = ")[^"]+')
    [[ -n "$BARE_VERSION" ]] || die "Could not read version from Cargo.toml"
    VERSION="v${BARE_VERSION}"
fi

log "Android release version: ${BOLD}${VERSION}${RESET}"

# ─── Step 2: Preflight checks ────────────────────────────────────────────────
log "Running preflight checks..."

command -v cargo  >/dev/null || die "'cargo' not found"
command -v git    >/dev/null || die "'git' not found"
command -v gh     >/dev/null || die "'gh' (GitHub CLI) not found"
command -v zipalign  >/dev/null || die "'zipalign' not found (Android build-tools)"
command -v $APKSIGNER >/dev/null || die "'apksigner' not found (Android build-tools)"
command -v jarsigner >/dev/null || die "'jarsigner' not found (JDK) — needed to sign the .aab"
command -v java >/dev/null || die "'java' not found — needed to run bundletool"

# jarsigner (unlike apksigner) needs the keystore's key alias explicitly.
KEYSTORE_ALIAS="clay"

# bundletool: verifies the signed .aab actually produces a valid installable APK (an .aab
# can't be sideloaded/installed directly - it's a Play-Console-only publishing format - so
# this is the only way to catch a broken bundle before it reaches Play Console). No
# standalone 'bundletool' CLI ships with the Android SDK; one-time setup (GitHub's
# releases/latest/download URL 404s for this repo since the asset filename is
# version-suffixed, so resolve the actual filename via the API first):
#   mkdir -p ~/.local/share/bundletool
#   url=$(wget -qO- https://api.github.com/repos/google/bundletool/releases/latest \
#       | grep -oP '"browser_download_url":\s*"\K[^"]+bundletool-all[^"]+\.jar')
#   wget -O ~/.local/share/bundletool/bundletool-all.jar "$url"
BUNDLETOOL_JAR="$HOME/.local/share/bundletool/bundletool-all.jar"
[[ -f "$BUNDLETOOL_JAR" ]] || die "bundletool not found: $BUNDLETOOL_JAR (see android.sh comment for one-time setup)"

# The .aab's key. The APK is signed with the one it replaced too: tools/sign-apk.sh.
KEYSTORE_PASS_FILE="$HOME/.clay-keystore-pass.new"
[[ -f "$KEYSTORE_PASS_FILE" ]] || die "Keystore password file not found: $KEYSTORE_PASS_FILE"
KEYSTORE_FILE="$HOME/.clay-signing/clay-release-2.keystore"
[[ -f "$KEYSTORE_FILE" ]] || die "Keystore not found: $KEYSTORE_FILE"

gh auth status >/dev/null 2>&1 || die "Not authenticated with GitHub CLI. Run: gh auth login"

ok "Preflight checks passed."

# ─── Step 3: Commit any pre-existing changes ─────────────────────────────────
if ! git diff --quiet HEAD || ! git diff --cached --quiet; then
    log "Committing pre-existing changes..."
    git add -A
    git commit -m "Pre-release changes"
    git push origin master
    ok "Pre-existing changes pushed."
elif [[ $(git rev-list --count @{u}..HEAD 2>/dev/null || echo 0) -gt 0 ]]; then
    log "Pushing existing unpushed commits..."
    git push origin master
    ok "Unpushed commits pushed."
fi

# ─── Step 4: Update version numbers ─────────────────────────────────────────
log "Updating version numbers to ${BARE_VERSION}..."

sed -i "s/^version = \".*\"/version = \"${BARE_VERSION}\"/" Cargo.toml
grep -q "version = \"${BARE_VERSION}\"" Cargo.toml || die "Failed to update Cargo.toml"

sed -i "s/^const VERSION: &str = \".*\";/const VERSION: \&str = \"${BARE_VERSION}\";/" src/main.rs
grep -q "const VERSION: &str = \"${BARE_VERSION}\"" src/main.rs || die "Failed to update src/main.rs"

sed -i "s/versionName \".*\"/versionName \"${BARE_VERSION}\"/" android/app/build.gradle
grep -q "versionName \"${BARE_VERSION}\"" android/app/build.gradle || die "Failed to update versionName in build.gradle"

CURRENT_VERSION_CODE=$(grep -oP 'versionCode \K\d+' android/app/build.gradle)
[[ -n "$CURRENT_VERSION_CODE" ]] || die "Could not read versionCode from build.gradle"
NEW_VERSION_CODE=$(( CURRENT_VERSION_CODE + 1 ))
sed -i "s/versionCode ${CURRENT_VERSION_CODE}/versionCode ${NEW_VERSION_CODE}/" android/app/build.gradle
ok "versionCode: ${CURRENT_VERSION_CODE} → ${NEW_VERSION_CODE}"

# ─── Step 5: Commit and push ─────────────────────────────────────────────────
log "Committing version bump..."
git add Cargo.toml src/main.rs android/app/build.gradle
git commit -m "Bump version to ${VERSION}"
git push origin master
ok "Pushed to origin/master."

# ─── Step 6: Build Android APK ───────────────────────────────────────────────
# assembleRelease also builds and bundles the standalone-mode native server (libclay.so) —
# see android/app/build.gradle's buildNativeServer task, which shells out to
# build-android-aarch64.sh and is wired via preBuild.dependsOn. Requires the Android NDK +
# rustup aarch64-linux-android target on this machine (see build-android-aarch64.sh).
log "Building Android APK..."
(cd android && ./gradlew assembleRelease) || die "Android Gradle build failed."

UNSIGNED_APK="android/app/build/outputs/apk/release/app-release-unsigned.apk"
[[ -f "$UNSIGNED_APK" ]] || die "Unsigned APK not found: $UNSIGNED_APK"

unzip -l "$UNSIGNED_APK" | grep -q "lib/arm64-v8a/libclay.so" \
    || die "libclay.so missing from APK — the standalone/local-server mode would silently break. Check buildNativeServer / build-android-aarch64.sh."
ok "libclay.so present in APK (standalone mode)."

log "Signing Android APK..."
rm -f android/clay-android-aligned.apk android/clay-android.apk
zipalign -v -p 4 "$UNSIGNED_APK" android/clay-android-aligned.apk \
    || die "zipalign failed."
tools/sign-apk.sh android/clay-android-aligned.apk android/clay-android.apk \
    || die "Signing failed."
[[ -f "android/clay-android.apk" ]] || die "Signed APK not produced."
ok "Android APK signed."
APK_SIZE=$(du -sh "android/clay-android.apk" | cut -f1)

# ─── Step 6b: Build + sign Android App Bundle (.aab) ─────────────────────────
# Google Play has required the AAB format for new app submissions since August 2021 - a
# plain APK (built above) can't be uploaded as a new Play listing. This doesn't replace the
# APK: clay-android.apk keeps feeding the existing GitHub Releases distribution, and
# clay-android.aab is produced alongside it purely for a future Play Store submission.
log "Building Android App Bundle (.aab)..."
(cd android && ./gradlew bundleRelease) || die "Android App Bundle build failed."

UNSIGNED_AAB="android/app/build/outputs/bundle/release/app-release.aab"
[[ -f "$UNSIGNED_AAB" ]] || die "Unsigned .aab not found: $UNSIGNED_AAB"

log "Signing Android App Bundle..."
rm -f android/clay-android.aab
cp "$UNSIGNED_AAB" android/clay-android.aab
jarsigner -keystore "$KEYSTORE_FILE" -storepass:file "$KEYSTORE_PASS_FILE" \
    -sigalg SHA256withRSA -digestalg SHA-256 \
    android/clay-android.aab "$KEYSTORE_ALIAS" \
    || die "jarsigner failed on .aab."
jarsigner -verify android/clay-android.aab >/dev/null \
    || die "Signed .aab failed verification."
ok "Android App Bundle signed and verified."
AAB_SIZE=$(du -sh "android/clay-android.aab" | cut -f1)

log "Verifying the .aab actually produces an installable APK (via bundletool)..."
rm -f android/clay-android-bundletool-check.apks
java -jar "$BUNDLETOOL_JAR" build-apks \
    --bundle=android/clay-android.aab \
    --output=android/clay-android-bundletool-check.apks \
    --mode=universal \
    --ks="$KEYSTORE_FILE" \
    --ks-key-alias="$KEYSTORE_ALIAS" \
    --ks-pass="file:${KEYSTORE_PASS_FILE}" \
    --overwrite \
    || die "bundletool could not generate an installable APK from the .aab — it would likely be rejected by Play Console."
unzip -p android/clay-android-bundletool-check.apks universal.apk > /tmp/clay-bundletool-universal.apk \
    || die "Failed to extract universal.apk from bundletool output."
$APKSIGNER verify /tmp/clay-bundletool-universal.apk >/dev/null \
    || die "The APK bundletool extracted from the .aab does not verify — the .aab is broken."
rm -f android/clay-android-bundletool-check.apks /tmp/clay-bundletool-universal.apk
ok "bundletool confirms the .aab produces a valid, verifiable APK."

# ─── Step 7: Upload to GitHub ─────────────────────────────────────────────────
log "Uploading Android APK to GitHub release ${VERSION}..."

if gh release view "${VERSION}" >/dev/null 2>&1; then
    log "Release ${VERSION} exists — replacing clay-android.apk..."
    gh release delete-asset "${VERSION}" clay-android.apk --yes 2>/dev/null || true
    gh release upload "${VERSION}" "android/clay-android.apk#clay-android.apk" --clobber \
        || die "gh release upload failed."
else
    gh release create "${VERSION}" \
        "android/clay-android.apk#clay-android.apk" \
        --title "Clay ${VERSION}" \
        --notes "Release ${VERSION}" \
        || die "gh release create failed."
fi

RELEASE_URL=$(gh release view "${VERSION}" --json url -q .url)
ok "Uploaded to: ${RELEASE_URL}"

# ─── Step 8: Summary ─────────────────────────────────────────────────────────
echo ""
echo -e "${BOLD}## Android Release ${VERSION} Summary${RESET}"
echo ""
printf "%-20s %-8s %-10s %s\n" "Target" "Status" "Size" "Uploaded"
printf "%-20s %-8s %-10s %s\n" "------" "------" "----" "--------"
printf "%-20s %-8s %-10s %s\n" "Android APK" "PASS" "$APK_SIZE" "Yes"
printf "%-20s %-8s %-10s %s\n" "Android AAB" "PASS (bundletool-verified)" "$AAB_SIZE" "No (local only)"
echo ""
echo -e "Release: ${RELEASE_URL}"
echo -e "AAB (for a future Play Store submission): android/clay-android.aab"
