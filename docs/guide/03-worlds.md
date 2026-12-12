# Setting up a world

A **world** is Clay's name for one game you connect to: its address, and if you like,
your character's login. You set a world up once and connect to it by name from then on.

## Open the World Selector

<figure class="w30 right">
<img src="images/menu.png" alt="The menu">
<figcaption>The ☰ menu. The grey text beside an item is the command that does the same.</figcaption>
</figure>

Click **☰**, then **World Selector**. The **Worlds** button on the icon bar at the top of
the window opens it too.

The selector lists every world you have set up, with its address and port. A `*` marks
the world the main window is showing. Type in the filter box to narrow a long list.

A new Clay already lists one world, named after the program and with no address. It is a
placeholder, and it goes away once you connect to a world of your own.

> **In a terminal:** type `/worlds`. The same list opens as a popup. Press `A` to add a
> world, `E` to edit the selected one, and `O` or Enter to connect to it.

<div class="clear"></div>

<figure class="w70">
<img src="images/worlds.png" alt="The World Selector">
<figcaption>The World Selector with three worlds.</figcaption>
</figure>

## Add a world

Click **Add**. The World Editor opens on its **Server** page. Fill in these fields:

| Field | What to enter |
|---|---|
| Name | Your name for the world. One word: use `_` where you want a space. |
| Type | Leave it at **MUD**. |
| Hostname | The game's address, from its website. It looks like `stonebridge.example`. |
| Port | The game's port number, from the same place. |
| Use SSL | Turn on only if the game says that port is encrypted (SSL or TLS). |

<figure class="w70">
<img src="images/world-editor.png" alt="The World Editor's Server page">
<figcaption>The World Editor. Server, Login and Options at the left are its three pages.</figcaption>
</figure>

Then click **Save**. The world is now in your list, and the next chapter connects to it.

If you have no game in mind yet, `teenymush.dynu.net` with port `4096` is a real one you
can try.

The **Login** page has **User** and **Password** boxes. Fill in both and Clay logs your
character in each time it connects. Leave them empty and you log in by typing, as the
game asks. The **Options** page can stay as it is.

> **In a terminal:** in a form, the arrow keys move between fields, Enter begins and ends
> typing in a text field, and Space changes a tick box or a choice. Press `?` for the
> form's own help.

## Change or delete a world

Open the World Selector, click the world, then **Edit**. The editor opens with that
world's settings, and **Delete** at its lower left removes the world after asking you to
confirm. **☰ > Edit World** opens the editor for the world you are looking at.

> **In a terminal:** `/worlds -e` edits the current world, and `/worlds -e Stonebridge`
> edits a world by name.
