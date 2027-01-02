# Release Build Machines

Single source of truth for all build targets and machine details.

## Remote checkouts are routinely dirty — sync deliberately

Every remote (Mac VM, Windows VM) tends to carry a modified `Cargo.lock`,
because `cargo build` rewrites the `clay` version line whenever the committed lock file
lags the bumped `Cargo.toml`. A dirty tree makes `git pull` **abort**, and a `git pull &&
cargo build` chain then builds the *old* checkout without an obvious error — this has
shipped stale binaries. Always `git stash push -- Cargo.lock`, pull, and then assert
`git rev-parse HEAD` matches the release commit before building. See SKILL.md Step 6
("Syncing a remote"). Never `git reset --hard` a remote: it destroys work you can't see.

## Local Machine (localhost)

No SSH required — commands run directly.

**Every local build shares one `target/` directory**, so they cannot overlap: cargo takes an
exclusive lock on it and a second build waits on `Blocking waiting for file lock on build
directory`. That includes the three Termux cross-builds and the Android APK, whose
`buildNativeServer` Gradle task shells out to cargo. Run them one at a time and check each
artifact's mtime afterwards — a backgrounded build that blocks on the lock can end without
running its remaining steps while the shell still reports success (this shipped a stale
aarch64 binary and APK into the v1.5.41 staging area; SKILL.md Step 5).

### Linux musl (x86_64)
```bash
cargo build --release --target x86_64-unknown-linux-musl --no-default-features --features ssh-transport,shell-worlds
```
- Binary: `target/x86_64-unknown-linux-musl/release/clay`
- Release asset name: `clay-linux-x86_64-musl`
- **Every release asset has shell worlds and none has the multiuser server** (user ruling
  2026-11-07). `shell-worlds` is a default feature, so the GUI, Windows and macOS builds get
  it from `default`; every `--no-default-features` line (this one, the three Termux scripts)
  names it. The one exception is the Android app's on-device server
  (`build-android-aarch64.sh`), which must never start a subprocess. `multiuser` and
  `shell-worlds` can't be built together; a multiuser binary comes from `./build.sh --multiuser`.

### Linux GUI (native GUI + audio, x86_64, non-static)
```bash
./build-linux-gui.sh
```
- Binary: `target/native-gui/x86_64-unknown-linux-gnu/release/clay`, copied by the script to
  `/tmp/clay-linux-x86_64-gui` (avoids filename collision with musl build during upload)
- Release asset name: `clay-linux-x86_64-gui`
- **Linked against glibc 2.31, not this machine's** (user request 2026-11-18). Built plainly
  here it needed glibc 2.43 (v1.7.38), which only the newest distributions have - Ubuntu
  24.04, Mint 22, Debian 13, Fedora 43 and RHEL 9/10 could not start it, not even
  `--console`. The script links against Ubuntu 20.04's glibc and X11/ALSA/fontconfig
  libraries from `tools/glibc-sysroot.py` (`~/.cache/clay-glibc-sysroot/focal-<hash>`,
  about 60 MB: the focal release pocket, InRelease checked with gpgv against this machine's
  `ubuntu-archive-keyring.gpg`, every file by SHA256; a new directory whenever its package
  list changes, so every `-sys` build script reruns), with this machine's gcc and Rust
  1.98.1: `--sysroot` for the C code and the link, the sysroot's `lib/` searched before
  gcc's own directory (which is this machine's, and its `libgcc_s` needs glibc 2.34),
  pkg-config pointed at the sysroot, an explicit `--target` so build scripts and
  proc-macros still link against this machine's glibc. It fails unless the binary needs no glibc symbol version above 2.31 and
  `--version` runs under the sysroot's own 2.31 loader and libraries with `LD_BIND_NOW=1`.
  The asset then runs on Ubuntu 20.04+, Debian 11+, Mint 20+, Fedora 32+ and RHEL 9+.
  A new `-sys` crate whose build script asks pkg-config for a library stops the build with
  "`foo.pc` ... not found": add its focal `-dev` package to the tool's `ROOTS`.
- Non-static (links glibc dynamically). The native (GPUI) GUI and audio, **never the
  WebView GUI** (user ruling 2026-11-16: `webview-gui` is in the Termux GUI asset and no
  other; `--web-gui` opens the native GUI in a build without it). So it links no WebKitGTK
  or GTK and starts on a desktop without them (a stock Kubuntu has no WebKitGTK; the
  two-GUI asset up to v1.7.36 could not start there). About 107 MB unstripped.
- **The native GUI needs Rust 1.98.1** (GPUI; the host default toolchain is too old), so the
  script runs `cargo +1.98.1`, in `tests/native_gui/cargo-native.sh`'s target dir
  `target/native-gui/` (a separate cargo lock - still run it one at a time with the other
  local builds; its `--target` build lands in `x86_64-unknown-linux-gnu/` there, apart from
  the dev builds). One-time setup: `rustup toolchain install 1.98.1`; the libraries it links
  come from the sysroot, not this machine's -dev packages. There is no fallback build for
  this asset: if the native GUI can't be built, skip the asset and say so - never a
  `webview-gui` build in its place, and never a plain build linked against this machine's
  glibc.

### Linux ARM64 (static musl, cross-compiled, no GUI)
```bash
./build-linux-aarch64.sh
```
- Binary: `target/aarch64-unknown-linux-musl/release/clay`, copied by the script to
  `/tmp/clay-linux-aarch64-musl`
- Release asset name: `clay-linux-aarch64-musl` (user request 2026-11-18): the x86_64 musl
  build's features (`ssh-transport,shell-worlds`) for Raspberry Pi 4/5 on 64-bit Pi OS, ARM
  servers and Asahi Linux. `/update` on ARM64 Linux takes it (`platform::release_asset_for`),
  except from a build with a GUI, which it would lose.
- The C code is compiled by Zig 0.17.1, which the script fetches on first use into
  `~/.cache/clay-zig` (SHA256 pinned in the script; about 350 MB unpacked) and wraps in
  `target/zig-aarch64/` - the same approach as `build-drobo5n.sh`, including
  `-C link-self-contained=no`. Its Rust target `aarch64-unknown-linux-musl` is on the default
  toolchain (the script adds it when missing).
- Nothing here runs it. To try it: `apt-get download qemu-user` (no root), unpack it with
  `dpkg-deb -x` into `~/.cache/claude-scratch/clay/`, and run
  `.../usr/bin/qemu-aarch64 /tmp/clay-linux-aarch64-musl --version`.

### Windows (pre-built by user)

**Note:** Windows is now built remotely on the Windows VM (see below). This section is kept
for fallback: if the VM is unavailable and the user hand-builds `clay.exe`, place it in the
project root before running `/release`.

```cmd
set RUSTFLAGS=-C target-feature=+crt-static
cargo +1.98.1 build --release --features native-audio,native-gui
```

- Binary: `clay.exe` (project root, fallback only)
- Release asset name: `clay-windows-x86_64.exe`
- Static CRT linking (`+crt-static`) eliminates vcruntime140.dll dependency

### Termux armv7 binary (cross-compiled, no GUI)

Cross-compiled here on localhost via the Android NDK — there is no 32-bit device available, so
this one targets `armv7-linux-androideabi` using the NDK's clang. (The aarch64 no-GUI binary
below is now cross-compiled the same way; only the aarch64 *GUI* variant is still built
on-device.) No-GUI only, so no
tao/wry/X11 patches or libraries are needed.

**One-time setup:**
- Android NDK r26d unpacked at `~/Android/Sdk/ndk/26.3.11579264` (no `sdkmanager`/cmdline-tools
  needed — downloaded directly from `https://dl.google.com/android/repository/android-ndk-r26d-linux.zip`)
- `rustup target add armv7-linux-androideabi`
- `patchelf` installed at `~/.local/bin/patchelf` from the prebuilt static release
  (`https://github.com/NixOS/patchelf/releases/download/0.18.0/patchelf-0.18.0-x86_64.tar.gz`);
  no root/apt required

**Build:**
```bash
export PATH="$HOME/.local/bin:$PATH"   # required: ~/.local/bin is NOT on PATH in a
                                       # non-interactive shell, so the script's patchelf
                                       # lookup fails with "patchelf not found on PATH"
./build-termux-armv7.sh
```
This sets `CC_armv7_linux_androideabi`/`CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER` etc. to the
NDK's `armv7a-linux-androideabi24-clang`, runs `cargo build --release --target armv7-linux-androideabi
--no-default-features --features ssh-transport,shell-worlds`, then `patchelf --set-rpath` (mirroring the aarch64
convention but with `/system/lib` instead of `/system/lib64`), and copies the result out.
- Binary: `target/armv7-linux-androideabi/release/clay` → copied to `/tmp/clay-termux-armv7-32bit-nogui`
- Release asset name: `clay-termux-armv7-32bit-nogui`
- Verified: builds clean, produces a valid `ELF32 ARM EABI5` binary, and has been confirmed to run
  on the aarch64 Termux phone (192.168.2.50) via its 32-bit userspace compatibility layer.

### Termux aarch64 binary (cross-compiled, no GUI)

Cross-compiled here on localhost via the same Android NDK as the armv7 build above, targeting
`aarch64-linux-android` instead. Termux doesn't ship its own libc — it links against Android's
Bionic (`/system/lib64/libc.so`), the exact libc the NDK's `aarch64-linux-android24-clang`
targets, so this cross-compile is ABI-compatible with the on-device Termux environment. No-GUI
only, same as armv7 — no tao/wry/X11 patches or libraries needed. The
GUI variant is the next section.

**One-time setup:** same as armv7 above (NDK + `patchelf` already covered) plus
`rustup target add aarch64-linux-android`.

**Build:**
```bash
export PATH="$HOME/.local/bin:$PATH"   # same PATH note as armv7 — non-interactive shells
                                       # don't have ~/.local/bin by default
./build-termux-aarch64.sh
```
This sets `CC_aarch64_linux_android`/`CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER` etc. to the
NDK's `aarch64-linux-android24-clang`, runs `cargo build --release --target aarch64-linux-android
--no-default-features --features ssh-transport,shell-worlds`, then `patchelf --set-rpath
'/system/lib64:/data/data/com.termux/files/usr/lib'` (the same rpath the on-device build used to
apply itself), and copies the result out.
- Binary: `target/aarch64-linux-android/release/clay` → copied to `/tmp/clay-termux-aarch64-nogui`
- Release asset name: `clay-termux-aarch64-nogui`
- Verified: builds clean, produces a valid `ELF 64-bit ARM aarch64` binary; confirmed by copying
  it to the Termux phone (192.168.2.50) and running it there directly — `--version` printed
  correctly, and a `--local-server` smoke test (bundled SQLite + socket bind + HTTP request)
  returned `HTTP 200`, both under the phone's real Bionic/Termux environment.

### Termux aarch64 binary (cross-compiled, with webview GUI, no audio)

Cross-compiled here with the same NDK clang as the no-GUI build. It links against Termux's
own aarch64 GTK3/WebKit2GTK/libsoup/X11 libraries, taken from Termux's apt repositories:
Termux builds every package by cross-compiling with the NDK, so its `.deb`s are a ready-made
sysroot. `tools/termux-sysroot.py` resolves the dependency closure of `webkit2gtk-4.1`, `gtk3`
and `libc++` from the `termux-main` and `termux-x11` indexes, downloads each package
(SHA256-checked; cached in `~/.cache/clay-termux-sysroot/.debs`, ~160 packages, ~850 MB
unpacked) and unpacks it with `dpkg-deb -x`. pkg-config is pointed at it via
`PKG_CONFIG_SYSROOT_DIR`, since Termux's `.pc` files carry the on-device prefix.

**Build:**
```bash
export PATH="$HOME/.local/bin:$PATH"   # patchelf, as for the other Termux builds
./build-termux-aarch64-gui.sh
```
The tao/wry Termux patches (`patches/apply-patches.sh`) append `[patch.crates-io]` to
`Cargo.toml`, so the script builds in a throwaway `git worktree` at HEAD
(`target/termux-gui-wt`, removed afterwards) — the main checkout is never modified. Build
output goes to `target/termux-gui/` so dependencies are reused between releases.
- Binary: copied to `/tmp/clay-termux-aarch64`
- Release asset name: `clay-termux-aarch64`
- Verified 2026-09-24 (v1.6.16): its `NEEDED` list and RUNPATH are identical to the last
  phone-built asset (v1.6.13), and it loads all 95 GTK/WebKit libraries and runs `--version`
  on the x86_64 emulator under ARM translation. Emulator-test gotchas: `LD_LIBRARY_PATH` leaks
  into the x86 translator (use a test copy with patchelf'd RUNPATH instead); `/system/lib64` there
  holds x86 libs (drop it from the test copy's RUNPATH); and some Termux libs record NEEDED as
  absolute `/data/data/com.termux/...` paths (fine on a phone; `patchelf --replace-needed` on the
  test copies). Not yet launched as a window in Termux:X11 on the phone.

### Android APK
```bash
cd android && JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64 ./gradlew assembleRelease
```
**Note:** The system default JDK (Java 25) is too new for Gradle 8.2 — always force Java 21 via `JAVA_HOME`.
- Unsigned APK: `android/app/build/outputs/apk/release/app-release-unsigned.apk`
- After signing, the release asset name: `clay-android.apk`

**Standalone mode (`libclay.so`):** `assembleRelease` automatically cross-compiles and bundles the
headless Clay server for the app's on-device/standalone run mode — no separate manual step. This
is the `buildNativeServer` Gradle task (`android/app/build.gradle`), wired via
`preBuild.dependsOn`, which shells out to `build-android-aarch64.sh` (repo root) using the same
NDK already set up for the armv7 Termux build above, just targeting `aarch64-linux-android`
instead. One-time setup: `rustup target add aarch64-linux-android` (NDK r26d is already required
for the armv7 build; no separate download). It builds in its own target dir, `target/android/`:
the Termux aarch64 build above has the same target and features but the API 24 clang, and while
the two shared `target/aarch64-linux-android/` each rebuilt every dependency after the other. `android.sh` asserts `lib/arm64-v8a/libclay.so` is
present in the unsigned APK before signing — if that check fails, the NDK/rustup target is
probably missing on this machine.

**APK Signing** (run from the repo root, not from `android/`). Use the **full path** to
`zipalign` — the Android build-tools dir is not on PATH in a non-interactive shell.

`zipalign` refuses to overwrite an existing output file and exits non-zero (`Output file
'...' exists`) rather than failing loudly enough to notice in a scrollback — a prior
release run left `android/clay-android-aligned.apk` on disk, this step silently declined
to regenerate it, and `apksigner` went on to sign that stale, previous-version intermediate
(caught only afterward, by the Step 7 asset-freshness check). Always pass `-f` to force
the overwrite so this can't happen again:
```bash
BT=~/Android/Sdk/build-tools/35.0.0
# Align (-f: force-overwrite any stale aligned APK left from a prior run, see above)
$BT/zipalign -f -p 4 android/app/build/outputs/apk/release/app-release-unsigned.apk android/clay-android-aligned.apk
# Sign, and check the keys each Android sees (it fails loudly)
tools/sign-apk.sh android/clay-android-aligned.apk android/clay-android.apk
```
**Never sign with `apksigner` by hand.** The key was replaced on 2027-01-01 (the old one had been
in the public repo), and an APK signed with one key only still says "Verifies" but can't be
installed: with the old key alone, phones that have the new one refuse it; with the new key alone,
phones that have the old one do. The keystores and the lineage are in `~/.clay-signing/`, their
passwords in `~/.clay-keystore-pass` (old) and `~/.clay-keystore-pass.new` (new), all outside the
repo. If one is missing, stop and ask: a new one can't take its place. Never print a password
file, and give a password to a tool only as `file:`.
Do not treat the Step 7 freshness check as a substitute for this — it catches a stale APK
*after* the fact (and only because it happens to grep for a string added in the current
release); `-f` prevents the staleness from being introduced in the first place.

## Windows VM (192.168.2.14) — VirtualBox guest on Linux host

- User: `adrick`
- SSH port: `22`
- Path: `C:\Users\adrick\clay`
- SSH command: `ssh adrick@192.168.2.14`
- Python: none is installed (`python` is only the Microsoft Store stub). For
  `tools/prune-target.py` (SKILL.md Step 6b), python.org's embeddable Python 3.13.17 is unpacked
  in `C:\Users\adrick\python-embed` (2026-10-23; not on PATH, no installer). Run it by full path:
  `%USERPROFILE%\python-embed\python.exe`. To replace it, unpack another
  `python-<ver>-embed-amd64.zip` from python.org/ftp/python into the same folder.
- **Lifecycle:** VM is kept powered off when not in use. `/release` starts it before building and powers it off after (see SKILL.md Step 6b).
- Start: `VBoxManage startvm clay-win11 --type headless`
- Stop: `ssh adrick@192.168.2.14 "shutdown /s /t 0"`, then poll
  `VBoxManage showvminfo clay-win11 --machinereadable | grep '^VMState='` until it reads
  `poweroff`. **Do not use `VBoxManage controlvm ... poweroff`** except as a last resort when
  SSH is unreachable (try `acpipowerbutton` first): it is a hard power cut, and Windows
  discards recent writes on the next boot. Verified 2026-09-06 in both directions — a
  completed `git checkout -- .` was rolled back after a hard poweroff and survived after a
  graceful one. This is also what corrupts `.git/index` on that VM (`bad signature
  0x00000000`), and a corrupt index makes every later `git pull` abort, so a build then
  proceeds against the **old checkout** and ships a stale binary. Repair is
  `del .git\index` then `git reset` (the index is a rebuildable cache; no commits or
  working-tree content are lost).
- **Disk:** C: is ~70GB (resized from 50GB on 2026-07-29). Since 2026-10-12 there are **no
  snapshots**: both ("provisioned", "Provision+20G") were merged into the single
  `clay-win11.vdi` (UUID `5d1c7350-94a5-45d4-bc1e-5033b72a949a`, attached at SATA-0-0), which
  was then zero-filled (`sdelete64 -z C:`) and compacted, 117 GB -> 47 GB on the host. A
  snapshot makes every later write land in a differencing image that never shrinks (that
  chain had grown to 117 GB for a 70 GB disk), so prefer a copy (`VBoxManage clonemedium`)
  over a live snapshot as a rollback point. To shrink it again: clean up inside, `sdelete64
  -z C:` (in `C:\Users\adrick\sdelete`), graceful shutdown, `VBoxManage modifymedium disk
  5d1c7350-94a5-45d4-bc1e-5033b72a949a --compact`. Only toolchain is 1.98.1 (the default;
  `stable` was removed).

**Resizing this disk again — known gotchas (hit 2026-07-29, corrected 2026-07-30):**
1. The trailing WinRE recovery partition sits at the very end of the disk, so newly-added virtual space isn't adjacent to C: until that partition is deleted (`diskpart`: `select partition N` / `delete partition override`) and C: is extended into the reclaimed + new space.
2. After `modifymedium --resize` (done while the VM is off), the guest **will not see the new size** even after `diskpart rescan` while running — a full poweroff + startvm cycle is required before Windows reports the new disk size (confirmed via `Get-Disk`).
3. A recurring `BLKCACHE_IOERR` VM-pause during/after the resize was originally (2026-07-29) misdiagnosed as a VirtualBox I/O quirk fixable by `VBoxManage controlvm clay-win11 resume`. **Actual root cause (per the user, 2026-07-30): the NTFS partition table ended up claiming 70GB while the underlying virtual disk medium was still actually 50GB** — a genuine size mismatch, not a transient bug. `Get-Disk` inside the guest reported 70GB correctly but that didn't guarantee the backing medium truly matched. User has since fixed this directly; nothing outstanding. **Next resize: verify the medium's actual resized capacity is real before trusting `diskpart extend`, not just what the guest reports.**

### Windows x86_64 binary (MSVC, native GUI + audio; no WebView GUI, as on Linux)

Toolchain **1.98.1** (installed on the VM; `rustup toolchain list` shows it) for the native
GUI, hence `cargo +1.98.1`. About 70 MB (v1.7.37; 73 MB with both GUIs in v1.7.36), static CRT. A cold build takes ~21 minutes (a warm
one a few), so run it detached from the SSH session (see SKILL.md "Long remote builds").

This VM runs **cmd.exe**, not bash — use `&&` (not `;`), no `2>/dev/null`, no `test "$()"`.
`git checkout -- Cargo.lock` first: cargo rewrites `Cargo.lock` on every build, and a bare
`git pull` on the resulting dirty tree ABORTS, silently building stale code (a `&&` chain
stops on the abort, which is why the chain form below is safe — but only if the discard
runs first). Confirm the printed SHA equals the release commit before trusting the binary.
```cmd
cd clay && git checkout -- Cargo.lock && git pull && git rev-parse HEAD && set RUSTFLAGS=-C target-feature=+crt-static && cargo +1.98.1 build --release --features native-audio,native-gui
```
- Binary: `target\release\clay.exe`
- Release asset name: `clay-windows-x86_64.exe`
- SCP back: `scp adrick@192.168.2.14:clay/target/release/clay.exe /tmp/clay-windows-x86_64.exe`
- Static CRT (`+crt-static`) eliminates vcruntime140.dll dependency

## Mac (192.168.2.12) — retired from releases

The physical Mac (Intel i7-4790K, macOS 11.7 Big Sur, user `user`, checkout `~/clay`) is no
longer used by `/release`; macOS release builds come only from the Mac VM below (decided
2026-09-23). It is kept here for reference only.

## Mac VM (localhost, QEMU/KVM) — the macOS release builder

macOS 26.7 Tahoe (installed 2026-09-23) in QEMU/KVM with OpenCore (from https://github.com/kholia/OSX-KVM, checked out
at `~/VMs/OSX-KVM`), running on this AMD host. It is the only macOS builder for `/release`
(Step 6a); it is kept powered off and started on demand.

- Control script: `~/VMs/macos/macvm.sh {start|stop|status|wait-ssh|ssh|screenshot|qmp}`
  (disk `~/VMs/macos/mac_hdd.qcow2`, 100 GB sparse; VNC on `127.0.0.1:5905` for the GUI).
- SSH: user `adrick`, `127.0.0.1` port **2222** (QEMU user-net forward), known-hosts file
  `~/VMs/macos/known_hosts`. `macvm.sh ssh '<cmd>'` wraps the right options.
- Toolchain: Xcode Command Line Tools 26.6 (no full Xcode), rustup **1.98.1** only (the
  default; `stable` was removed 2026-10-12), with `x86_64-apple-darwin` +
  `aarch64-apple-darwin`. Checkout at `~/clay`. The VM has no Metal, so it can build the
  native GUI but not run it.
- **Keep `~/clay/target/release`** even though the release builds into
  `target/{x86_64,aarch64}-apple-darwin`: with an explicit `--target`, cargo puts the build
  scripts and proc-macros (built for the host) in `target/release`, and deleting it costs a
  ~10-minute rebuild of both targets (found 2026-10-12).
- Disk space goes back to the host: `macvm.sh` attaches the disk with `rotation_rate=1` (macOS
  sees an SSD with TRIM Support: Yes, no `trimforce` needed), `discard=unmap` and
  `detect-zeroes=unmap`, so APFS's TRIM of deleted files shrinks `mac_hdd.qcow2`'s allocation
  (42.6 -> 37 GiB on 2026-10-12). Automatic macOS update downloads are still on
  (`softwareupdate --schedule off` is ignored on macOS 26); turning them off needs a password.
- **Never run it at the same time as a VirtualBox VM** (the Windows VM): KVM and
  VirtualBox both need AMD-V. `macvm.sh start` refuses while a VirtualBox VM is running.
- **Stop it gracefully** with `macvm.sh stop`: it shuts macOS down over SSH (passwordless
  `sudo shutdown`/`pmset`/`softwareupdate` are allowed in the VM by
  `/etc/sudoers.d/clay-build`). macOS on OpenCore often halts *without* powering the virtual
  machine off (vCPUs spin, QEMU stays up), so once SSH is gone the script waits until the
  disk has taken no writes for 15 s and then quits QEMU - the equivalent of a real Mac
  cutting power at the end of shutdown. ACPI powerdown is the fallback. Never kill QEMU
  while macOS is up: a hard cut risks the same lost-writes problem as the Windows VM.
- **Unattended boot:** normal starts use `~/VMs/macos/OpenCore-nopicker.qcow2`, a copy of
  OSX-KVM's OpenCore image with `ShowPicker=false` and `ScanPolicy=17760515` (APFS on
  SATA/NVMe only), because the stock picker never times out under QEMU (the virtual
  tablet's pointer input cancels its countdown) and defaults to a non-bootable "EFI" entry.
  `macvm.sh start --installer` uses the stock image plus the macOS installer disk
  (`~/VMs/OSX-KVM/BaseSystem.img`), for reinstalling.
- **GUI access** (rarely needed): `macvm.sh start --window` opens the screen in a local QEMU
  GTK window (faster than VNC; needs a desktop session, VNC stays available too), or
  `vncviewer localhost:5905` (tigervnc-viewer is installed), or `macvm.sh screenshot /tmp/x.png`.
  `/release` always uses the plain headless `start`. The account stays at the login window; SSH builds
  don't need a desktop session.
- The host needs `kvm ignore_msrs=1` (`/etc/modprobe.d/kvm.conf`, installed from
  OSX-KVM's `kvm_amd.conf`), or macOS crashes at boot.

### macOS universal binary (Mac VM, native GUI + audio; no WebView GUI, as on Linux)
```bash
~/VMs/macos/macvm.sh ssh 'source ~/.cargo/env; cd ~/clay && git stash push -- Cargo.lock; git pull && git rev-parse HEAD'
# compare the printed SHA to EXPECTED_SHA, then (detached - see SKILL.md "Long remote builds"):
~/VMs/macos/macvm.sh ssh 'source ~/.cargo/env; cd ~/clay && export MACOSX_DEPLOYMENT_TARGET=11.0 && set -e &&
  cargo +1.98.1 build --release --target x86_64-apple-darwin --features native-audio,native-gui &&
  cargo +1.98.1 build --release --target aarch64-apple-darwin --features native-audio,native-gui &&
  rm -f clay-macos-universal &&
  lipo -create target/x86_64-apple-darwin/release/clay target/aarch64-apple-darwin/release/clay -output clay-macos-universal'
scp -P 2222 -o UserKnownHostsFile=$HOME/VMs/macos/known_hosts adrick@127.0.0.1:clay/clay-macos-universal /tmp/clay-macos-universal
```
About 138 MB (v1.7.37; 144 MB with both GUIs in v1.7.36).
`MACOSX_DEPLOYMENT_TARGET=11.0` is required: the VM's SDK is macOS 26. Rust code already
defaults to an old minimum, but C dependencies built by `cc`/clang (SQLite, ring, ...) default
to the SDK's own version, which would stop the binary loading on older macOS. 11.0 matches
what the physical Mac (Big Sur) produces, so users on Big Sur and later keep working.

## Termux phone (192.168.2.50) — testing only

No release target is built here any more (the GUI build moved to the local cross-build above
on 2026-09-24). Use it to test the Termux binaries on a real device.

- User: `adrick`, SSH port `8022`, checkout `~/clay`
- SSH command: `ssh -p 8022 adrick@192.168.2.50`
