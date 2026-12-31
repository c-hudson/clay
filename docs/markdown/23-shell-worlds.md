# Shell Worlds

A **Shell** world is a world whose "connection" is a terminal running on the computer
where Clay itself runs. Set a world's **Type** to **Shell** and connecting it opens your
login shell — you can run `vi`, `top`, `ssh`, `git`, anything — right where a MUD's output
would be. It is a full terminal, not a command box.

## Creating one

The quickest way is **`/shell`** (or a bare **`/sh`**): it goes to the world named
`shell`, and makes it first if there isn't one - a Shell world running your login shell.
If its shell isn't running, `/shell` starts it; if it is, `/shell` just switches to it.
It works the same from the console, the GUI, the web page and the Android app attached
to a Clay that has shell worlds. A world you already have named `shell` that isn't a Shell
world is left alone. (`/sh <command>` is still TinyFugue's: it runs that command.)

To make one of your own, in the world editor choose **Type: Shell**. A shell world's
editor has only its Server section (no Login or Options), with four fields,
**Command**, **Start In**, **Hide** and **Hide Input**:

- Leave Command blank to run your login shell (`$SHELL -l`; on Windows, the command
  interpreter in `%COMSPEC%`, usually `cmd.exe`).
- Set it to run something else instead, for example `top`, `ssh server`, or
  `tmux attach`. It runs through your shell (`$SHELL -lc "<command>"`).
- Set **Start In** to the folder the shell (or the Command) starts in, for example
  `~/src` or `/var/log`. It is a folder on the machine Clay runs on. Leave it blank to
  start in your home folder; `~` stands for that folder, and a path that doesn't begin
  with `/` (or a drive, on Windows) is taken from it. A change is used the next time the
  world connects. If the folder doesn't exist or can't be entered, the shell isn't started
  and Clay says why. A `cd` in your shell's own startup files still wins.

## Hide

Turn **Hide** on to keep a shell world out of the way:

- **Switching:** next/previous world, Esc-w, the connected-world keys (Esc-Left/Right)
  and a bare `/split` never land on it.
- **Lists of connected worlds:** it is not in the tabs, the status bar's world menu,
  `/connections` (`/l`), TinyFugue's `/listsockets`, `%nactive`, `/send -W`, or Recent
  Worlds.
- **Activity:** new text in it never counts. No ACT, no unseen count, no Taskbar Alert,
  and no ACTIVITY hook.

**`Ctrl+A` then `Space`** still goes to it (see Keys below), as do `/sh` and `/shell`. Those two go to the world named `shell`, or, when there is
none, to a hidden shell world. Its name (`/world <name>`) and the World Selector still
reach it too, and that is where you edit it to turn Hide off again.

## Hide Input

Turn **Hide Input** on to make the shell the whole window. While its shell is running and
it is the world on screen, Clay draws no input area and no status bar. The terminal gets
their rows, and Clay becomes one terminal window. The keys are the same as without it:
everything goes to the terminal except the world-switching keys (see Keys below), which
still switch worlds. Switch to another world and its status bar and input are back.

- **When it applies:** only while the shell is running. When the program exits, the
  status bar and the input come back so you can type `/connect` or any other command.
  The last screen moves up so the exit note stays in view.
- **Not while split:** with `/split`, the status bar and the input serve both panes, so
  they stay.
- **What stays:** the GUI's and the web page's tabs and icon bar. On a phone or a tablet
  (the Android app, or a phone's browser) the button row stays too, because its ▲/▼
  buttons are the way to switch worlds without a keyboard. To keep the status bar and
  the input area there, turn Hide Input off for that world.
- **In the web page and the Android app:** typing still goes through the (now invisible)
  input box. Click or tap the terminal if the keys stop reaching it, and on a phone a
  tap brings the keyboard back.
- **Size:** a shell's terminal is as big as the smallest window showing it. If another
  window (the console, another browser) shows the same shell world with less room, the
  shell keeps that smaller size.

Then connect the world the way you connect any other — `/worlds <name>`, the Connect
button, or switching to it. Disconnecting (`/dc`, the Disconnect button) ends the shell;
when the program exits on its own, the world shows `[Clay: shell exited (code N)]` and
stops. While the shell is not running, the world behaves normally again, so you can type
`/connect` to start a fresh one.

## Keys

While a shell world is on screen, **every key goes to the terminal** — including Tab,
the arrow keys, Ctrl+C, Ctrl+Z, Ctrl+D, function keys and Page Up/Down. The one
exception is the keys bound to **switching between worlds**:

- Next / previous active world (`Esc-}` / `Esc-{` by default)
- Next / previous world of all (`Shift-Up` / `Shift-Down`)
- The world with activity (`Esc-w`)
- Next / previous connected world (`Esc-Left` / `Esc-Right`, `Alt-Left` / `Alt-Right`)
- The recent-worlds list, and switch-to-previous / switch-forward
- Shell worlds and back (`Ctrl+A` then `Space`)

Those still switch worlds. Everything else — all other TinyFugue keys, triggers, Actions
and macros — does not apply inside a shell world; the terminal gets the keystrokes raw.
On a phone or a tablet, the **PgUp** and **PgDn** buttons send Page Up and Page Down to
the terminal too, and the **▲**/**▼** buttons still switch worlds.
Pressing **Escape** sends Escape to the terminal immediately (so `vi` works), and still
begins a world-switch chord, so a slow "Escape then `}`" also switches.

**`Ctrl+A` then `Space`** steps through your shell worlds. From any other world it goes to
the first one, in alphabetical order; pressed again, to the next; and after the last, back
to the world you started from. It includes hidden shell worlds and ones that aren't running
(it doesn't start them). Press Space within half a second of Ctrl+A, or it is an ordinary
space.

Ctrl+A still works in the shell: Clay holds it until your next key, or for half a second,
and then sends it. To give Ctrl+A straight to the shell, move the shortcut to another key in
the keybind editor ("Shell Worlds and Back"), or remove it.

Because Clay's own commands are keystrokes to the shell, to run a Clay command (or quit
Clay) from a shell world, switch to another world first.

The mouse is passed to a program that asked for it (like `vi` or `tmux`): the wheel on
every interface, and clicks and drags in the console and the web/WebView client. There is
no separate scrollback for a shell world, so the wheel does nothing at a plain prompt.

## In a browser

The web client forwards what it can, but a browser keeps a few shortcuts for itself —
Ctrl+W, Ctrl+T, Ctrl+N and the like cannot be captured in a browser tab. For a shell
world where you need every key, use the desktop GUI, the WebView, or the console. Typing,
including with an input method (IME) and on a phone's on-screen keyboard, is sent to the
terminal as you type.

On a phone, the Clay app tells the on-screen keyboard not to build words in a shell world
(no suggestions or autocorrect there), so each letter goes to the shell as you press it and
nothing collects in the input box. A phone's web browser can't be told this: there each
letter is still sent as you type it, and when the keyboard rewrites a word (its own
Backspace, an autocorrection) the shell is sent Backspaces and the new letters. That is
fine at a shell prompt; in a full-screen program such as an editor, use the app. On a
desktop, an input method's composition (Chinese, Japanese, Korean) is sent once you pick
the text.

## What a shell world does not do

A shell world is deliberately plain: its output is **not** logged, archived, searched
with `/recall`, matched by triggers or Actions, highlighted, or kept in history. Clay
tracks only **activity** for it — and only when a printable character actually appears on
the screen. Moving the cursor around or redrawing with the same text does not light the
activity indicator; new text does. Blinking text is not shown.

## Security

A shell world hands a shell **as the user running Clay** to anyone who can connect to
that Clay — the local console, the desktop GUI, and every authenticated remote client
(the web client, Android, a remote console over SSH). This is the same reach the `/sh`
command already gives those clients, but it is worth stating plainly: **do not create a
shell world on a Clay you expose to a network you do not trust.** The server builds,
`clay_multi` and `clay_web`, contain no shell-world code at all: there a shell would run
as the server's user on behalf of whoever is logged in.

Shell worlds are built in to every release download except the Android app, whose
on-device server never starts a program. A build without them (`./build.sh
--no-shell-worlds`, or a cargo build that leaves out the `shell-worlds` feature) keeps a
shell world in your settings, but connecting it says the build has none, and no world
editor offers the Shell type.

Surviving a reload: on Linux, a `/reload` keeps shell worlds running — the program you
left open (your editor, `top`, an `ssh` session) is still there afterward, and repaints
itself (that repaint does not count as activity in a shell world you are not looking
at). On macOS and Windows a reload closes shell worlds (the program ends), like other
non-MUD worlds. Note that, because every key goes to the terminal, you cannot type
`/reload` *in* a shell world; switch to another world first (or Clay reloads on its own
after an update).
