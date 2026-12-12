# Installing Clay

## Download

Clay is one file with no installer. Download the file for your system from
`https://github.com/c-hudson/clay/releases/latest` and keep it wherever you like.

| Your system | File |
|---|---|
| Windows | `clay-windows-x86_64.exe` |
| macOS, Intel or Apple Silicon | `clay-macos-universal` |
| Linux desktop (Ubuntu 20.04, Debian 11, Fedora 32, RHEL 9 or newer) | `clay-linux-x86_64-gui` |
| Linux, terminal only, any distribution | `clay-linux-x86_64-musl` |
| Linux on ARM64, such as a Raspberry Pi 4 or 5 (terminal only) | `clay-linux-aarch64-musl` |
| Android phone or tablet | `clay-android.apk` |

The same page has builds for Termux on Android.

## Run it

**Windows.** Double-click the file. Windows may warn that it doesn't recognise the
program: choose **More info**, then **Run anyway**.

**macOS.** Open Terminal and type the two lines below. If macOS refuses to open a program
from an unidentified developer, allow it under System Settings > Privacy & Security.

```
chmod +x ~/Downloads/clay-macos-universal
~/Downloads/clay-macos-universal
```

**Linux.** The same two steps, with the file you downloaded:

```
chmod +x clay-linux-x86_64-gui
./clay-linux-x86_64-gui
```

**Android.** Open the downloaded file and allow your browser or file manager to install
apps when Android asks.

> **Tip:** On a computer, rename the file to `clay` (`clay.exe` on Windows) and put it in
> a folder on your PATH. This guide writes `clay` wherever the program is run by name.

## What opens

On a desktop, Clay opens its own window: the desktop app. Where no window can open (over
SSH, on a server, or with a terminal-only file) it starts its terminal interface instead.
The two do the same things. `clay --console` asks for the terminal on a desktop, and
`clay --gui` asks for the window.

A new Clay shows its logo and the line `/help for how to use clay`. Press <kbd>F1</kbd>
at any time for help.

<figure class="w60">
<img src="images/fresh.png" alt="A new Clay's window">
<figcaption>A new Clay, before any world has been set up.</figcaption>
</figure>

This guide describes the version of Clay named on its cover. `/version` shows which one
you have.

## The Android app's first question

<figure class="w40 right">
<img src="images/android-chooser.png" alt="The Android app's first question">
<figcaption>What the app asks the first time it opens.</figcaption>
</figure>

The Android app begins by asking how you want to run Clay:

- **Run on This Phone** makes the phone a complete Clay of its own. Chapters 3 to 6 apply
  to it as they do to a computer.
- **Connect to a Server** attaches the phone to a main Clay running somewhere else.
  Chapter 9 covers that.

You can change the answer later in the app's Settings.

<div class="clear"></div>
