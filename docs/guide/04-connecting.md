# Connecting and disconnecting

## Connect

Open the World Selector, click the world, and then click **Connect**. The main window
switches to that world and connects it.

You can also connect by name. Type this in the input area at the bottom of the window and
press Enter:

```
/worlds Stonebridge
```

> **In a terminal:** the same command, or `/worlds` and then `O` on the selected world.

When the connection is made, the dot beside the world's name on the status bar turns
green and the game's own welcome appears.

<figure class="w90">
<img src="images/main.png" alt="The main window, connected to a world">
<figcaption>The main window. From the top: the icon bar, the game's text, the status bar
with ☰, the connection dot, the world's name and the text-size slider, and the input area.</figcaption>
</figure>

## Talk to the game

Type in the input area and press Enter. Whatever you type goes to the game, unless it
begins with `/`: those are commands to Clay itself.

The lines you have sent stay in the input area, above the one you are typing, until they
scroll away.

> **Tip:** When a lot of text arrives at once, Clay holds it back so you can read it a
> screenful at a time, and the status bar says **More**. Press <kbd>Tab</kbd> for the
> next screenful. Chapter 6 shows where to turn this off.

Use <kbd>Page Up</kbd> and <kbd>Page Down</kbd> to scroll back through what the game has
sent.

<figure class="w80">
<img src="images/terminal.png" alt="The same session in a terminal">
<figcaption>The same session in Clay's terminal interface: text, status bar, input area.</figcaption>
</figure>

## When a connection ends

If the game closes the connection, Clay says so in the world's text and the dot turns
red. Nothing is lost: the text stays where it was. Connect again the same way you did
the first time.

If the game can't be reached, no welcome appears. Connecting by name, as above, prints
`Connection failed:` and the reason. Check the Hostname and Port in the World Editor.

## Disconnect

Type `/dc` to disconnect the world you are looking at. Clay prints `Disconnected.` and
the dot turns red. The world stays in your list, ready to connect again.

To switch between two connected worlds, click the world's name on the status bar and
pick the other one.

> **In a terminal:** `/dc` works the same. <kbd>Alt</kbd>+<kbd>←</kbd> and
> <kbd>Alt</kbd>+<kbd>→</kbd> switch between connected worlds.

## Quit

Close the window, or type `/quit`. Quitting disconnects every world.

If you would rather stay connected while you are away from the computer, leave Clay
running and reach it from another device. Chapter 7 sets that up.
