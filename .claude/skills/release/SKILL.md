---
name: release
description: Automated multi-platform build and GitHub release for Clay. Builds locally (Linux musl and GUI, Linux ARM64, Termux cross-builds, Android, and macOS in a local QEMU VM) and on the Windows VM, uploads to GitHub.
---

# /release — Automated Multi-Platform Build & GitHub Release

This skill automates building Clay on all target platforms and uploading release binaries to GitHub.

The user's arguments are available as: $ARGUMENTS

## Instructions

Follow these steps in order. You are the orchestrator — read build output, diagnose errors, fix code if needed, and retry. Do NOT ask the user any questions during the process — handle everything automatically. The only exception is if a build fails due to an environment issue that you cannot fix.

### Step 1: Determine Version and Options

Parse `$ARGUMENTS` for the version and any platform flags:

- **Version**: The first non-flag token. Prepend `v` if it doesn't start with `v`. Normalize (e.g., "1.0 beta" → "v1.0.0-beta").
- **No version token** (user request 2026-12-12: "pick the next version number when no
  version number is provided. I.e. 1.8.13 and not 1.9.0"):
  - **A full release takes the next patch number** after the last one published: `Cargo.toml`
    says 1.8.12 and v1.8.12 is on GitHub, so this is 1.8.13 - never 1.9.0. Only the last
    number moves, so the result is always an alpha; a stable `X.Y.0` or a new series is
    released only by naming it.
  - **A version that was never published is taken as it is**: a run that bumped `Cargo.toml`
    and then failed before Step 8 is finished, not skipped over.
  - Decide it **after Step 2's `gh auth status` check**: without a working `gh`, every
    `gh release view` fails, the loop below never runs, and the published version would be
    built again under its own number.
    ```bash
    CUR=$(sed -n '3s/^version = "\([^"]*\)"/\1/p' Cargo.toml)   # e.g. 1.8.12
    VERSION=$CUR
    while gh release view "v$VERSION" >/dev/null 2>&1; do        # published: the next patch
      BASE=${VERSION%%-*}                                         # a -suffix dropped
      VERSION="${BASE%.*}.$(( ${BASE##*.} + 1 ))"
    done
    echo "Releasing v$VERSION"
    ```
  - **A platform-limited release** (`--android`, `--mac`, `--linux`, `--windows`) with no
    version keeps `Cargo.toml`'s version as it is: it re-uploads one platform's assets of the
    release that exists (Step 8 creates a release only in a full run).
  - The summary (Step 11) says the version was chosen this way.
- **Stable or alpha** (user ruling 2026-11-23): a version whose last number is 0
  (`1.8.0`, `1.9.0`) is a **stable** release; any other (`1.8.1`, `1.8.2`) is an **alpha**.
  The builds are the same. What differs is how the GitHub release is published in Step 8:
  an alpha is a **pre-release**, a stable version is a normal release and GitHub's latest.
  Clay's `/update` installs only stable versions unless `--newest` (or the "/update to
  newest" setting) asks for alphas too, and it chooses by version number. But every Clay up
  to 1.7.x asks GitHub for its "latest release", which is "the newest one not marked a
  pre-release" - so an alpha published without the mark would be installed by all of them,
  and the README's `releases/latest/download/...` links would hand out alphas.
  ```bash
  case "$VERSION" in *.0) KIND=stable ;; *) KIND=alpha ;; esac   # VERSION = X.Y.Z, no "v"
  ```
- **Platform flags**: `--android`, `--mac`, `--linux` — at most one may be specified. If present, the release is limited to that platform only (see "Platform-limited release" below).
- **No phone needed**: every Termux asset (GUI included) is cross-compiled locally in Step 5. macOS is built on the local Mac VM, which is started on demand.

#### Platform-limited release (`--android` / `--mac` / `--linux`)

When a platform flag is given:
- Only build the specified platform (skip all others).
- Only upload that platform's asset(s) to GitHub — do **not** delete or modify any other existing assets.
- Still commit any pending work, do the version bump, commit, and push (Steps 3–4) so the binary matches the tagged version.

Platform → assets built and uploaded:

| Flag | Builds | GitHub assets touched |
|------|--------|-----------------------|
| `--android` | Android APK | `clay-android.apk` |
| `--mac` | macOS universal (x86_64 + aarch64 via lipo) | `clay-macos-universal` |
| `--linux` | Linux musl + Linux GUI (native GUI + audio) + Linux ARM64 musl | `clay-linux-x86_64-musl`, `clay-linux-x86_64-gui`, `clay-linux-aarch64-musl` |
| `--windows` | Windows x86_64 via Windows VM (192.168.2.14) | `clay-windows-x86_64.exe` |

Examples:
- `/release 1.2.0` — Full release of v1.2.0
- `/release` — Full release of the next patch version (1.8.12 published → v1.8.13)
- `/release 1.2.0 --android` — Build and upload only the Android APK for v1.2.0
- `/release --mac` — Build and upload only the macOS binary for the current `Cargo.toml` version
- `/release --windows` — Build and upload only the Windows binary via the Windows VM

### Step 2: Read Machine Details and Verify GitHub Auth

Read the file `.claude/skills/release/machines.md` for exact IPs, ports, users, paths, and build commands. Use it as your single source of truth for all machine details and build commands throughout this process.

Also verify GitHub authentication is working **before** spending time on builds:
```bash
gh auth status
```
If the token is invalid or missing, stop immediately and tell the user to run `gh auth login -h github.com` (suggest they type `! gh auth login -h github.com` to run it in-session). Do not proceed until auth is confirmed working.

### Step 3: Commit Pending Work, Then Update Version Numbers

**Before editing anything**, check whether the working tree already has uncommitted or unpushed work:
```bash
git status
git diff --stat
git log origin/master..HEAD --oneline   # unpushed commits, if any
```
If `git status` shows anything (staged, unstaged, or untracked), commit it now, before touching the version files, so it stays a separate, properly-described commit rather than getting bundled into the version bump. Running `/release` means the user wants everything currently in the working tree to ship — not just the version bump — so don't ask, just commit it:
```bash
git add <files>   # review `git status` first; never stage anything that looks like a
                   # secret (.env, credentials, private keys, tokens) even under this
                   # "commit everything" rule — that baseline safety check still applies
git commit -m "<describe what the diff actually contains>"
```
If `git log origin/master..HEAD` shows unpushed commits (from the commit just made, or already sitting there from a prior session), push now:
```bash
git push origin master
```
If the tree was already clean and fully pushed, skip this — there's nothing to do.

Then update the version string (without the `v` prefix) in these three files:
1. `Cargo.toml` line 3: `version = "X.Y.Z"`
2. `src/main.rs`: `pub(crate) const VERSION: &str = "X.Y.Z";`

The Android app's `versionName`/`versionCode` are **derived from `Cargo.toml` by
`android/app/build.gradle`** (versionCode = major*1000000 + minor*1000 + patch), so the app
always reports exactly the Clay version — do not edit them by hand.

**`ANDROID_APP_VERSION` (`src/main.rs`)** is the minimum app version the server treats as fully
compatible; an older app shows a one-time "please update the Android app" warning. Set it to
the new version **iff the Android app changed since the previous release** — decide
mechanically, don't guess:
```bash
git fetch --tags -q
PREV=$(gh release list --limit 1 --json tagName --jq '.[0].tagName')   # previous release tag
git diff --quiet "$PREV"..HEAD -- src/web/ android/app/src/ android/app/build.gradle \
  && echo "app unchanged: leave ANDROID_APP_VERSION" \
  || echo "app changed: set ANDROID_APP_VERSION to X.Y.Z"
```
`src/web/` is the web client the APK bundles; `android/app/src/` and `build.gradle` are the
native app. (The release-built `android/clay-android.apk` is deliberately not in that list —
it changes every release.) A server-only release leaves it alone, which is what stops phones
being told to update when nothing in the app changed.

**Regenerate `Cargo.lock`** so the bump is committed together with its lock file:
```bash
cargo update -p clay --precise X.Y.Z 2>/dev/null || cargo check --quiet
```
(Any command that makes cargo rewrite the `clay` version line in `Cargo.lock` works.)

**Why this matters:** if the bump commit lands without the updated `Cargo.lock`, the first `cargo build` on *every* machine rewrites `Cargo.lock` locally. That leaves each remote's working tree dirty, and a dirty tree makes `git pull` abort — silently, since the build then proceeds against the **old checkout**. This has shipped stale binaries before. Never commit a version bump without its lock file.

### Step 4: Commit and Push

If any of the version files were actually modified in Step 3:
```bash
git add Cargo.toml Cargo.lock src/main.rs
git commit -m "Bump version to vX.Y.Z"
git push origin master
```

If all files were already at the target version (nothing changed), skip the commit and push — the existing HEAD is already correct.

Wait for push to complete before proceeding. Record the resulting commit SHA:
```bash
EXPECTED_SHA=$(git rev-parse HEAD)
```
Every remote build must be verified to be at this SHA (see Step 6).

### Step 5: Build Local Targets

Skip targets not selected by a platform flag.

**Release builds are fat LTO with one codegen unit** (`[profile.release]` in `Cargo.toml`,
since v1.8.1; `.claude/rules/performance.md`), so each one takes a few minutes even when
only Clay itself changed (the musl build about 3 min 40 s). A builder that can't finish with
it - out of memory, or far out of time - builds that one asset with
`CARGO_PROFILE_RELEASE_LTO=thin` set in its environment (cmd.exe: `set
CARGO_PROFILE_RELEASE_LTO=thin && cargo ...`), and the summary says which asset. Never edit
the profile for one platform.

**Run local cargo builds ONE AT A TIME.** They are not independent, whatever the target
triple says: cargo takes an exclusive lock on the whole `target/` directory, so a second
build prints `Blocking waiting for file lock on build directory` and waits. That is merely
slow when you are watching it — but a *backgrounded* build that blocks can end without ever
running its remaining steps, and the shell still reports **exit 0**. In the v1.5.41 run the
Termux chain was started while the Linux GUI build was still going; only armv7 built, the
aarch64 binary and the APK stayed at the previous release's bytes, and nothing failed. Every
local target below shares one `target/` dir — musl, GUI, the three Termux cross-builds, and the
APK (whose `buildNativeServer` task shells out to cargo).

Build in this order, each to completion before starting the next:

1. **Linux musl** — see machines.md for exact command
2. **Linux GUI (native GUI + audio)** — `./build-linux-gui.sh` (see machines.md): it links
   against Ubuntu 20.04's glibc 2.31 so the asset runs on older distributions, and it fails
   unless the binary needs no glibc above 2.31 and starts under that glibc's loader. Toolchain
   1.98.1, target dir `target/native-gui/`. **No desktop asset has the WebView GUI** (user
   ruling 2026-11-16: `webview-gui` is built for Termux only). The artifact lands at
   `/tmp/clay-linux-x86_64-gui`.
3. **Linux ARM64 musl** — `./build-linux-aarch64.sh` (see machines.md); output
   `/tmp/clay-linux-aarch64-musl`.
4. **Termux armv7 / aarch64 / aarch64-GUI cross-builds** — see below
5. **Android APK** — see machines.md for build, align, and sign commands

**A chain of local builds must fail loudly.** Do not string them together with newlines in
one backgrounded shell and read only the tail: a step that dies mid-chain looks identical to
one that succeeded. Either run each as its own command, or use `set -e` and check the exit
code. After every local build, confirm the artifact it was supposed to produce actually
exists **and was written by this run**:

```bash
BUMP_TS=$(git log -1 --format=%ct "$EXPECTED_SHA")   # the version-bump commit
f=<artifact>
[ -e "$f" ] && [ "$(stat -c %Y "$f")" -ge "$BUMP_TS" ] \
  || echo "STALE: $f predates the bump commit — that build did not run"
```

Compare against the **bump commit**, not a fixed time window: an artifact older than the
commit it is supposed to be built from cannot contain this release's code, and a real release
spans well over half an hour, so any "built in the last N minutes" rule produces false alarms
on whichever target finished first. Note also that `find -newermt '-30 minutes'` does **not**
work here — `find` on this machine is `bfs`, which rejects GNU's relative timestamp format and
errors out rather than matching.

This is the check that caught the v1.5.41 near-miss. Step 7's marker grep is the backstop
and would also have caught it (the previous release's binary greps 0 for a string added in
this one), but it runs only at the very end, after every other target has been built — and
it degrades on a release that adds no new strings. An mtime check costs nothing, catches the
failure at the point it happens, and does not depend on choosing a good marker.

**Commit the freshly-built APK immediately after signing it**, before moving on to remote
builds:
```bash
git add android/clay-android.apk android/clay-android.apk.idsig
git commit -m "Update Android APK for vX.Y.Z release"
git push origin master
```
Do this even though it isn't required for `EXPECTED_SHA`/remote-sync purposes (no remote
build touches `android/`). Skipping it leaves the repo's tracked APK silently out of sync
with the binary actually uploaded to the GitHub release — the same class of staleness this
skill works hard to prevent for source code, just for a binary asset instead. It also
means the *next* `/release` run starts with an already-dirty `android/` in its Step 3
`git status` check, i.e. a stale leftover APK sitting in the tree is exactly the kind of
prior-run residue that caused `zipalign` to silently refuse to regenerate
`clay-android-aligned.apk` and sign old code (see the `-f` note in machines.md's APK
Signing section) — committing here closes that gap at the source rather than relying on
the Step 7 freshness check to catch it after the fact.

**Windows**: Built remotely on the Windows VM (see Step 6b). Do NOT cross-compile.
- Windows is never built as part of `--linux`, `--android`, or `--mac` partial releases.
- Fallback: if the VM is unreachable *and* `clay.exe` exists in the project root, use it as a hand-built fallback (copy to `/tmp/clay-windows-x86_64.exe`). If it doesn't exist either, warn and skip Windows.

**Linux ARM64 (cross-compiled, static musl, no GUI)**: Built locally with Zig as the C
compiler — see machines.md.
- Run `./build-linux-aarch64.sh`; output lands at `/tmp/clay-linux-aarch64-musl`. It shares
  `target/` with the musl build, so it runs after it, never alongside.
- Part of a full release and of `--linux`; skip it for `--android`, `--mac` and `--windows`.

**Termux armv7 (cross-compiled, no GUI)**: Built locally via the Android NDK — see machines.md.
- Run `./build-termux-armv7.sh`; output lands at `/tmp/clay-termux-armv7-32bit-nogui`.
- Skip for `--android`, `--mac`, `--linux`, and `--windows` partial releases — Termux assets (all
  three) are full-release only.

**Termux aarch64 (cross-compiled, no GUI)**: Built locally via the same Android NDK — see machines.md.
- Run `./build-termux-aarch64.sh`; output lands at `/tmp/clay-termux-aarch64-nogui`.
- Termux's Bionic libc is exactly what the NDK targets, so no phone is involved.
- Skip for `--android`, `--mac`, `--linux`, and `--windows` partial releases — same rule as armv7.

**Termux aarch64 GUI (cross-compiled, webview GUI)**: Built locally — see machines.md.
- Run `./build-termux-aarch64-gui.sh`; output lands at `/tmp/clay-termux-aarch64`.
- It links against Termux's own aarch64 GTK3/WebKit2GTK/X11 packages, which
  `tools/termux-sysroot.py` downloads into `~/.cache/clay-termux-sysroot` (cached; the first run
  fetches ~160 packages). The tao/wry Termux patches are applied in a throwaway git worktree, so
  the main checkout is never modified. This used to be built on the phone (192.168.2.50) and was
  skipped whenever its sshd was down (v1.6.14-v1.6.16); the phone is now only for testing.
- Same partial-release rule as armv7.

If any build fails, read the error output, attempt to fix the code, commit and push the fix, then retry the failed build.

### Step 6: Build Remote Targets

Skip if platform flag is `--android` or `--linux`.

Before building on each remote machine, **probe reachability** to decide whether to attempt the build or skip it. Build these in sequence (one SSH session at a time).

#### Syncing a remote — REQUIRED before every remote build

**Never run a bare `git pull && cargo build` on a remote.** A remote's working tree is routinely dirty (cargo rewrites `Cargo.lock`, stray scratch files accumulate). When the tree is dirty, `git pull` prints `Please commit your changes or stash them before you merge. Aborting` — and if you chained it with `&&` while tailing only the last line, the abort is easy to miss and **the build silently proceeds against the old checkout**. That has shipped stale binaries.

Use this sequence on every **bash** remote (the Mac VM — `<dir>` from machines.md):
```bash
cd <dir>
git stash push -- Cargo.lock          # harmless: cargo regenerates it
git pull
git rev-parse HEAD                    # MUST equal $EXPECTED_SHA from Step 4
```

**The Windows VM (192.168.2.14) runs `cmd.exe`, NOT bash.** The bash sequence above silently fails there — `;` is not a command separator in cmd, `2>/dev/null` is bash-only (cmd uses `2>nul`), and `test "$(...)"` doesn't exist — so `git pull` never runs and the build proceeds on the OLD checkout (this shipped a stale Windows binary in the v1.1.0 re-cut; the marker check below caught it). Use cmd.exe syntax instead:
```cmd
cd clay && git checkout -- Cargo.lock && git pull && git rev-parse HEAD
```
- `&&` (not `;`) chains commands in cmd and stops on the first failure, so a `git pull` abort halts the chain instead of being skipped past.
- `git checkout -- Cargo.lock` discards the locally-rewritten lock (it's committed, so this is safe) — simpler than `stash` and avoids any `2>/dev/null` redirect. Do NOT append `2>/dev/null`/`2>nul`; you want to SEE a pull error.
- Then compare the printed `git rev-parse HEAD` to `EXPECTED_SHA` yourself before running the build command.

If `git rev-parse HEAD` does not match `EXPECTED_SHA` (on any remote), **stop — do not build**. Investigate (another dirty file, a diverged branch, a detached HEAD) and resolve it before continuing. Do not use `git reset --hard`: it destroys uncommitted work you cannot see.

**Then verify the binary you copied back is actually the new code** — build logs lie when the checkout is stale. Pick a string unique to this release (a function name, a new setting, or the version) and grep the finished binary:
```bash
strings /tmp/<asset> | grep -c '<string-added-in-this-release>'   # must be > 0
```
A `0` means you built stale source: re-sync and rebuild. Do this for *every* asset before Step 8 — it is the only check that catches a silent stale build.

#### Long remote builds

The GUI builds with the native GUI are long (Windows ~21 min cold, macOS two targets). A
remote `cargo` started inside a single `ssh` command dies with that session, so a harness
timeout on the SSH command kills the build mid-way and leaves a half-linked binary. Start the
build detached on the remote and poll its log instead:

```bash
# Mac VM (bash): nohup keeps cargo alive after the ssh command returns
~/VMs/macos/macvm.sh ssh 'cd ~/clay && nohup bash -c "<build command>" > build.log 2>&1 < /dev/null & echo started'
~/VMs/macos/macvm.sh ssh 'tail -3 ~/clay/build.log'            # poll until Finished/error
```
On the Windows VM (cmd.exe) the equivalent is a scheduled task or `start /b` with output
redirected to a file; the simplest reliable form is to run the ssh command from a
`setsid nohup ssh ... > log &` on this host, so the local tool timeout cannot kill the ssh
client, and poll the local log. Whichever form, read the log's tail for `Finished` or
`error` before copying the binary back — the detached start always "succeeds".

#### 6a. Mac VM (localhost, QEMU/KVM)

macOS is built **only** on the Mac VM (macOS 26 Tahoe, `~/VMs/macos`) — the physical Mac
(192.168.2.12) is no longer used for releases. See machines.md's "Mac VM" section for every
command. The VM needs AMD-V to itself, so it must never run at the same time as the Windows
VirtualBox VM: finish 6a (including the stop) before starting 6b.

1. Start it: `~/VMs/macos/macvm.sh start && ~/VMs/macos/macvm.sh wait-ssh 300`.
   `start` refuses while a VirtualBox VM is running — stop that VM first. If SSH doesn't come
   up, run `macvm.sh stop` and mark macOS "Skipped (Mac VM did not come up)".
2. Sync per **Syncing a remote**, through `macvm.sh ssh '...'` (a bash remote, dir `~/clay`),
   and assert `git rev-parse HEAD` equals `EXPECTED_SHA`.
3. Run the Mac VM build command from machines.md (it exports `MACOSX_DEPLOYMENT_TARGET=11.0`,
   builds both `x86_64-apple-darwin` and `aarch64-apple-darwin` with `cargo +1.98.1` and the
   `native-audio,native-gui` features, and `lipo`s them). Run it detached (see
   "Long remote builds" below); it is a long build.
4. Copy it back:
   `scp -P 2222 -o UserKnownHostsFile=$HOME/VMs/macos/known_hosts adrick@127.0.0.1:clay/clay-macos-universal /tmp/clay-macos-universal`,
   then verify it contains this release's code, like any other asset.
5. Prune its `target/` (see Step 10; the VM's python3 is 3.9, which the script supports):
   `~/VMs/macos/macvm.sh ssh 'cd ~/clay && python3 tools/prune-target.py'`. The deleted space
   goes back to the host, because the disk is attached with discard.
6. **Always** `~/VMs/macos/macvm.sh stop` afterwards, whether the build passed or failed
   (graceful shutdown; never kill QEMU except as a last resort).

If a build fails with a code issue: fix locally, commit, push, then re-sync the VM (step 2)
and rebuild — the VM can stay up for the retry, just stop it at the end.

#### 6b. Windows VM (192.168.2.14)

Skip if platform flag is `--android`, `--linux`, or `--mac`.

**Start the VM** (it is kept shut down when not in use):
```bash
VBoxManage startvm clay-win11 --type headless
```
- If this returns an error containing "already running", the VM is already up — continue.
- If VBoxManage itself is not found or returns a different error, skip Windows and mark as "Skipped (VirtualBox unavailable)".

**Wait for SSH** to become available (VM takes ~30s to boot):
```bash
for i in $(seq 1 24); do
  nc -z -w 3 192.168.2.14 22 && break
  sleep 5
done
```
After the loop, probe one final time:
```bash
ssh -o ConnectTimeout=5 -o BatchMode=yes -o StrictHostKeyChecking=no adrick@192.168.2.14 exit
```
- Exit 0 → SSH is up, proceed with build.
- Any other result → shut the VM back down. SSH is unreachable here, so the graceful route below is unavailable: use `VBoxManage controlvm clay-win11 acpipowerbutton` and poll for `poweroff`, falling back to `VBoxManage controlvm clay-win11 poweroff` only if it is still running after ~60s (see the hard-poweroff warning in machines.md — it corrupts the checkout). Then check for a fallback `clay.exe` in the project root (copy it to `/tmp/clay-windows-x86_64.exe` if present); otherwise mark Windows as "Skipped (VM did not come up)" in summary.

**Build (cmd.exe — this VM is NOT bash; see the cmd.exe note in "Syncing a remote"):**
1. Sync + build in one cmd.exe invocation, then read the printed SHA and confirm it equals `EXPECTED_SHA` before trusting the binary:
   ```cmd
   cd clay && git checkout -- Cargo.lock && git pull && git rev-parse HEAD && set RUSTFLAGS=-C target-feature=+crt-static && cargo +1.98.1 build --release --features native-audio,native-gui
   ```
   (`set VAR=val && cargo ...` in the same line is how cmd passes an env var to the build; that part was already correct in machines.md — the sync prefix is the new part.) `+1.98.1` is the
   native GUI's toolchain (installed on the VM). A cold build takes ~21 minutes: run it
   detached (see "Long remote builds" below) rather than inside one SSH command that a tool
   timeout can kill mid-link.
2. `scp` the binary back: `scp adrick@192.168.2.14:clay/target/release/clay.exe /tmp/clay-windows-x86_64.exe`
3. **Verify** it contains this release's code (`strings /tmp/clay-windows-x86_64.exe | grep -c '<release-marker>'` must be > 0). A `0` here means the cmd.exe sync didn't take and you built stale source — re-run step 1 and re-check the printed SHA.
4. Prune its `target\` (see Step 10). This matters most here, because C: is only 70 GB. The VM
   has no installed Python, so use the portable one from machines.md:
   `ssh adrick@192.168.2.14 "cd clay && %USERPROFILE%\python-embed\python.exe tools\prune-target.py"`

**Shut the VM down gracefully** (always, whether the build succeeded or failed). A hard
`controlvm poweroff` discards Windows' recent disk writes and corrupts the VM's git index,
which silently ships a stale binary on a later run — see machines.md for the evidence:
```bash
ssh -o ConnectTimeout=10 -o BatchMode=yes -o StrictHostKeyChecking=no \
    adrick@192.168.2.14 "shutdown /s /t 0"
for i in $(seq 1 36); do
  st=$(VBoxManage showvminfo clay-win11 --machinereadable 2>/dev/null | grep '^VMState=' | cut -d'"' -f2)
  [ "$st" = "poweroff" ] && break
  sleep 5
done
```
If it is still running after that loop, try `VBoxManage controlvm clay-win11 acpipowerbutton`
and poll again; use `poweroff` only as a genuine last resort.

If a remote build fails:
- Read the error output
- If it's a code issue: fix the code locally, commit, push, start the VM again, then `git pull` on the VM and retry; shut down after retry
- If it's an environment issue (missing tool, etc.): shut the VM down, report to the user and ask how to proceed

### Step 7: Collect Release Assets

Gather only the assets being released. Omit any remote target that was skipped due to being unreachable.

**Before uploading, verify every collected asset contains this release's code** (see "Syncing a remote" in Step 6). Grep each binary for a string unique to this release and require a non-zero count; for the APK, check the packaged asset instead:
```bash
strings /tmp/clay-linux-x86_64-musl | grep -c '<string-added-in-this-release>'
unzip -p android/clay-android.apk assets/web/app.js | grep -c '<string-added-in-this-release>'
```
Any asset returning `0` was built from stale source — do not upload it; re-sync that machine and rebuild. (A macOS universal binary reports roughly double the count: two architectures.)

**And check every asset's mtime in one go**, which catches a build that never ran at all —
including one whose shell reported success (see Step 5):

```bash
BUMP_TS=$(git log -1 --format=%ct "$EXPECTED_SHA")
for f in /tmp/clay-linux-x86_64-musl /tmp/clay-linux-x86_64-gui /tmp/clay-linux-aarch64-musl \
         /tmp/clay-windows-x86_64.exe android/clay-android.apk /tmp/clay-macos-universal \
         /tmp/clay-termux-aarch64 /tmp/clay-termux-aarch64-nogui /tmp/clay-termux-armv7-32bit-nogui; do
  if [ -e "$f" ] && [ "$(stat -c %Y "$f")" -ge "$BUMP_TS" ]; then st=OK; else st=STALE; fi
  printf '  %-42s %s\n' "$(basename "$f")" "$st"
done
```

Every asset must say OK. A STALE one is the signature of the v1.5.41 near-miss: the artifact
from the *previous* release is still sitting at that path, so nothing looks broken until you
compare timestamps. Skip any asset whose target was deliberately skipped. This check does not
depend on how good the release marker is, so run it even when the greps all pass.

**Check the features of each binary that runs here** (machines.md: every asset has shell
worlds, none has multiuser):
```bash
for f in /tmp/clay-linux-x86_64-musl /tmp/clay-linux-x86_64-gui; do
  "$f" --version | grep '^Features:' | grep -q 'shell-worlds' && ! "$f" --version | grep -q multiuser \
    && echo "  $(basename "$f"): features OK" || echo "  $(basename "$f"): WRONG FEATURES"
done
```
For the binaries that don't run here, `strings <asset> | grep -c alacritty_terminal` must be
above 0 (shell worlds are in) - except the APK's `libclay.so`, where it must be 0.

**The Linux GUI asset must run on glibc 2.31** (`build-linux-gui.sh` checks this before
copying it; check the staged copy again, since a stale one from an older build would not):
```bash
objdump -T /tmp/clay-linux-x86_64-gui | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1   # GLIBC_2.31 or lower
file /tmp/clay-linux-aarch64-musl | grep -q 'ARM aarch64.*statically linked' && echo "  aarch64: static ARM64 OK"
```

**Only the Termux GUI asset has the WebView GUI** (user ruling 2026-11-16). The Linux GUI
asset must say so itself and need no WebKitGTK; for the rest, a text only a `webview-gui`
build holds must be absent from the desktop assets and present in Termux's:
```bash
f=/tmp/clay-linux-x86_64-gui
! "$f" --version | grep -q webview-gui && [ "$(ldd "$f" | grep -ci 'webkit\|libgtk')" = 0 ] \
  && echo "  $(basename "$f"): no WebView GUI, OK" || echo "  $(basename "$f"): HAS THE WEBVIEW GUI"
for f in /tmp/clay-linux-x86_64-gui /tmp/clay-windows-x86_64.exe /tmp/clay-macos-universal /tmp/clay-termux-aarch64; do
  [ -e "$f" ] && printf '  %-28s %s\n' "$(basename "$f")" "$(strings "$f" | grep -c 'web-gui attached to')"
done
```
The three desktop counts must be 0 and `clay-termux-aarch64`'s above 0.

**Also verify the Android APK bundles the standalone-mode native server** — `android.sh` already
asserts this before signing, but if the APK was produced some other way, check it here too:
```bash
unzip -l android/clay-android.apk | grep -c 'lib/arm64-v8a/libclay.so'
```
A `0` here means standalone/local-server mode is silently broken in this build (see machines.md's
Android APK section) — do not upload it.

**And that it can update itself** (`clay.selfUpdate`, on for GitHub's APK; only a Google Play
build is made with `-Pclay.selfUpdate=false`, and that one is never uploaded here):
```bash
~/Android/Sdk/build-tools/35.0.0/aapt2 dump permissions android/clay-android.apk | grep -c REQUEST_INSTALL_PACKAGES   # 1
```

For a full release:

| Source | Local Path | Asset Name |
|--------|-----------|------------|
| Linux musl | `target/x86_64-unknown-linux-musl/release/clay` | `clay-linux-x86_64-musl` |
| Linux GUI (native) | `/tmp/clay-linux-x86_64-gui` | `clay-linux-x86_64-gui` |
| Linux ARM64 musl (cross-compiled locally) | `/tmp/clay-linux-aarch64-musl` | `clay-linux-aarch64-musl` |
| Windows (if reachable) | `/tmp/clay-windows-x86_64.exe` | `clay-windows-x86_64.exe` |
| Android | `android/clay-android.apk` | `clay-android.apk` |
| Mac (Mac VM) | `/tmp/clay-macos-universal` | `clay-macos-universal` |
| Termux aarch64 GUI (cross-compiled locally) | `/tmp/clay-termux-aarch64` | `clay-termux-aarch64` |
| Termux aarch64 no-GUI (cross-compiled locally) | `/tmp/clay-termux-aarch64-nogui` | `clay-termux-aarch64-nogui` |
| Termux armv7 no-GUI (cross-compiled locally) | `/tmp/clay-termux-armv7-32bit-nogui` | `clay-termux-armv7-32bit-nogui` |

For platform-limited releases, only collect the asset(s) listed in the platform table in Step 1.

**Note on Linux/Mac assets**: `gh release upload path#name` uses the source filename, not the label, as the asset name. Always copy binaries to a file whose name matches the asset name before uploading:
```bash
cp target/x86_64-unknown-linux-musl/release/clay /tmp/clay-linux-x86_64-musl
# Windows is already at /tmp/clay-windows-x86_64.exe (scp'd from VM, or copied from fallback clay.exe)
# Linux GUI, Linux ARM64 and Mac are already copied to /tmp with the correct name
```

### Step 8: Create or Update GitHub Release

Check if the release tag already exists:
```bash
gh release view vX.Y.Z 2>/dev/null
```

**If the release exists:** Delete only the assets being replaced, then upload:
```bash
# For each asset name being uploaded that already exists on the release:
gh release delete-asset vX.Y.Z <asset-name> --yes

# Upload assets (using /tmp copies with correct filenames):
gh release upload vX.Y.Z /tmp/clay-linux-x86_64-musl#clay-linux-x86_64-musl /tmp/clay-termux-aarch64-nogui#clay-termux-aarch64-nogui /tmp/clay-termux-armv7-32bit-nogui#clay-termux-armv7-32bit-nogui ...
```

Do **not** delete assets for platforms not being released in this run.

**If the release doesn't exist (full release only):** Create it with whatever assets were collected (omit paths for any machine that was skipped/unreachable). **An alpha (Step 1's `KIND`) is created with `--prerelease`, a stable version with `--latest`**:
```bash
[ "$KIND" = alpha ] && KIND_FLAG=--prerelease || KIND_FLAG=--latest
gh release create vX.Y.Z $KIND_FLAG \
    /tmp/clay-linux-x86_64-musl#clay-linux-x86_64-musl \
    /tmp/clay-linux-x86_64-gui#clay-linux-x86_64-gui \
    /tmp/clay-linux-aarch64-musl#clay-linux-aarch64-musl \
    [/tmp/clay-windows-x86_64.exe#clay-windows-x86_64.exe if Windows was reachable] \
    android/clay-android.apk#clay-android.apk \
    [/tmp/clay-macos-universal#clay-macos-universal if the Mac VM build succeeded] \
    /tmp/clay-termux-aarch64#clay-termux-aarch64 \
    /tmp/clay-termux-aarch64-nogui#clay-termux-aarch64-nogui \
    /tmp/clay-termux-armv7-32bit-nogui#clay-termux-armv7-32bit-nogui \
    --title "Clay vX.Y.Z" \
    --notes "Release vX.Y.Z"
```

Note: the Linux ARM64 asset and the three Termux assets are not bracketed above — all are
cross-compiled locally (Step 5), so they're always included in a full release.

**Then check what GitHub calls the latest release, every time** (a partial release too: an
existing release keeps its kind, but look anyway). It must be the newest **stable**
version: vX.Y.Z itself after a stable release, the series' `X.Y.0` after an alpha.
```bash
gh api repos/c-hudson/clay/releases/latest --jq .tag_name      # a vN.N.0 tag, never an alpha
gh release view vX.Y.Z --json isPrerelease --jq .isPrerelease  # true for an alpha, false for stable
```
If an alpha came out as the latest (the flag was forgotten, or the release already existed
from a run before this rule), fix it at once, before anything else:
`gh release edit vX.Y.Z --prerelease`, then check again. A stable release that isn't the
latest: `gh release edit vX.Y.Z --prerelease=false --latest`.

### Step 9: Delete Old GitHub Releases

Run this after every successful Step 8, partial releases included. A series is a
major.minor (1.5, 1.6, 1.7). The current series keeps every release. Each older series keeps
only its first and last version, so v1.5.0 ... v1.5.43 keeps v1.5.0 and v1.5.43. When 1.8.0
ships, 1.7 drops to v1.7.0 and its last version:
```bash
python3 -I .claude/skills/release/prune-releases.py --current vX.Y.Z --dry-run   # the plan
python3 -I .claude/skills/release/prune-releases.py --current vX.Y.Z
```
- **The current series** is the highest series released, or vX.Y.Z's if that is higher.
  Releasing an older patch (a 1.6.26 after 1.7.x) leaves 1.7 current. It makes v1.6.26 that
  series' last version, and v1.6.25 then goes.
- **Versions order as semver**, so a pre-release comes before its release: 1.0 keeps
  v1.0.0-alpha and v1.0.4.
- **Never touched:** drafts, tags not of the form vMAJOR.MINOR.PATCH[-PRE], and vX.Y.Z
  itself.
- **Git tags stay.** Only the release pages and their binaries go (`gh release delete`
  without `--cleanup-tag`).
- **If vX.Y.Z isn't a published release,** the script deletes nothing and exits 1. That way
  a failed upload never also costs old releases.
- **Don't ask before deleting:** the user asked for this step.
- **A deletion that fails** is listed and makes the script exit 1. Report it in the summary
  and carry on; the next release's run retries it.

Record the deleted tags for the summary.

### Step 10: Clean Up /tmp and target/

`/tmp` on this machine is a RAM-backed tmpfs, so the staged binaries (about 0.5 GB) hold RAM
until deleted. Once `gh release view vX.Y.Z --json assets` lists every uploaded asset, record
each one's size for the summary, then delete the staged copies:
```bash
rm -f /tmp/clay-linux-x86_64-musl /tmp/clay-linux-x86_64-gui /tmp/clay-linux-aarch64-musl \
      /tmp/clay-windows-x86_64.exe /tmp/clay-macos-universal /tmp/clay-termux-aarch64 \
      /tmp/clay-termux-aarch64-nogui /tmp/clay-termux-armv7-32bit-nogui
```
Delete them only after a successful upload: if the upload failed, keep them for the retry.
The APK is never staged in `/tmp` (it is uploaded from `android/clay-android.apk`, which is
committed). Also stop the Gradle daemon the APK build left running, about 1.3 GB:
`cd android && JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64 ./gradlew --stop`.

**Then prune `target/`.** cargo never deletes anything from it: every release leaves a whole
set of Clay binaries and incremental caches behind under the previous version's hashes, next
to every dependency version, feature set and toolchain ever built. It had reached 188 GB by
v1.7.16. Run this only once every local build of this release has finished, the APK's
included, because the version bump is what makes the old Clay artifacts dead:
```bash
python3 tools/prune-target.py
```
It keeps everything that a Clay build from the last 14 days uses (dependencies, build-script
output, host proc-macros), so the next debug, test, GUI, Termux or release build recompiles
only Clay itself, as it has to after a version bump anyway. It deletes the rest, including
the pre-bump Clay binaries and incremental caches. It never touches final binaries such as
`target/x86_64-unknown-linux-musl/debug/clay`, and it skips any target dir whose lock a
running cargo holds. `--dry-run --list` shows what it would delete. The Mac and Windows VMs
prune their own `target/` in Steps 6a and 6b. Report each `Freed N GB` line in the summary.

### Step 11: Print Summary

Print a summary table showing:
- Whether vX.Y.Z is a stable release or an alpha (a pre-release), and which tag GitHub now
  calls the latest
- Each build target attempted, pass/fail status, and file size
- Skipped targets marked as "Skipped"
- The GitHub release URL
- Total number of assets uploaded
- The space `tools/prune-target.py` freed here and on each VM
- The old releases Step 9 deleted (count and tags), or "none"

Example (full release, all machines reachable):
```
## Release vX.Y.Z Summary

| Target | Status | Size | Uploaded |
|--------|--------|------|----------|
| Linux musl x86_64 | PASS | 12.3 MB | Yes |
| Linux GUI x86_64 | PASS | 18.5 MB | Yes |
| Linux ARM64 musl | PASS | 33.0 MB | Yes |
| Windows x86_64 (VM) | PASS | 14.1 MB | Yes |
| Android APK | PASS | 8.2 MB | Yes |
| macOS universal | PASS | 15.0 MB | Yes |
| Termux aarch64 (GUI) | PASS | 11.8 MB | Yes |
| Termux aarch64 (no GUI) | PASS | 6.4 MB | Yes |
| Termux armv7 (no GUI) | PASS | 6.1 MB | Yes |

Release: https://github.com/user/repo/releases/tag/vX.Y.Z
Assets uploaded: 9
Pruned target/: 41.2 GB here, 1.6 GB Mac VM, 1.9 GB Windows VM
Old releases deleted: 22 (v1.7.1 ... v1.7.22; 1.7 keeps v1.7.0 and v1.7.23)
```

Example (full release, Windows VM unreachable, Mac VM did not come up):
```
## Release vX.Y.Z Summary

| Target | Status | Size | Uploaded |
|--------|--------|------|----------|
| Linux musl x86_64 | PASS | 12.3 MB | Yes |
| Linux GUI x86_64 | PASS | 18.5 MB | Yes |
| Linux ARM64 musl | PASS | 33.0 MB | Yes |
| Windows x86_64 (VM) | Skipped (unreachable) | — | No |
| Android APK | PASS | 8.2 MB | Yes |
| macOS universal | Skipped (Mac VM did not come up) | — | No |
| Termux aarch64 (GUI) | PASS | 27.7 MB | Yes |
| Termux aarch64 (no GUI) | PASS | 5.8 MB | Yes |
| Termux armv7 (no GUI) | PASS | 6.1 MB | Yes |

Release: https://github.com/user/repo/releases/tag/vX.Y.Z
Assets uploaded: 7
```

Example (--android only):
```
## Release vX.Y.Z Summary (Android only)

| Target | Status | Size | Uploaded |
|--------|--------|------|----------|
| Android APK | PASS | 8.2 MB | Yes |
| Linux musl x86_64 | Skipped | — | No |
| Linux GUI x86_64 | Skipped | — | No |
| Linux ARM64 musl | Skipped | — | No |
| Windows x86_64 | Skipped | — | No |
| macOS universal | Skipped | — | No |
| Termux aarch64 (GUI) | Skipped | — | No |
| Termux aarch64 (no GUI) | Skipped | — | No |
| Termux armv7 (no GUI) | Skipped | — | No |

Release: https://github.com/user/repo/releases/tag/vX.Y.Z
Assets uploaded: 1
```

Example (--windows only):
```
## Release vX.Y.Z Summary (Windows only)

| Target | Status | Size | Uploaded |
|--------|--------|------|----------|
| Windows x86_64 (VM) | PASS | 14.1 MB | Yes |
| Linux musl x86_64 | Skipped | — | No |
| Linux GUI x86_64 | Skipped | — | No |
| Linux ARM64 musl | Skipped | — | No |
| Android APK | Skipped | — | No |
| macOS universal | Skipped | — | No |
| Termux aarch64 (GUI) | Skipped | — | No |
| Termux aarch64 (no GUI) | Skipped | — | No |
| Termux armv7 (no GUI) | Skipped | — | No |

Release: https://github.com/user/repo/releases/tag/vX.Y.Z
Assets uploaded: 1
```

## Error Handling

- **Build failure**: Read the error, fix the code, commit + push, git pull on remotes, retry
- **SSH failure**: Report to user, ask if they want to skip that target or retry
- **GitHub release failure**: Show the error and ask the user how to proceed
- **Old-release deletion failure** (Step 9): report the failed tags in the summary, don't ask; the next release retries them
- **Signing failure**: Check if keystore exists, report error details to user
