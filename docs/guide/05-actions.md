# Actions

An **action** watches the text a game sends. When a line matches the action's pattern,
Clay does what the action says: hide the line, send a reply, or both. Other clients call
these triggers.

This chapter makes two. The first hides a line you are tired of seeing. The second
answers a line automatically.

## Open the Actions list

Click **☰**, then **Actions**, or use the **Actions** button on the icon bar. **Add**
makes a new action, **Edit** changes the selected one, and **Ok** closes the list.

> **In a terminal:** type `/actions`. Press `A` to add and `E` to edit. Before you save a
> new action, check that its **Enabled** box is ticked.

<figure class="w70">
<img src="images/actions.png" alt="The Actions list">
<figcaption>The Actions list, holding the two actions this chapter makes.</figcaption>
</figure>

## The fields that matter

| Field | What it is |
|---|---|
| Name | Your name for the action. One word. |
| World | Leave empty for every world, or name the one world it is for. |
| Match Type | How the pattern is read. Choose **Wildcard** for both actions here. |
| Patterns | The line to look for. |
| Command | What to do when a line matches. |

A Wildcard pattern describes a **whole line**. Write the part that stays the same, and
put `*` wherever the text varies: `*` stands for any run of characters. Capital and small
letters count as the same.

> **Note:** A new action starts with Match Type set to **Regexp**, a more exacting pattern
> language. Change it to **Wildcard** before you use `*`. A pattern that begins with `*`
> means nothing as a Regexp, and such an action never runs.

## Action 1: hide a line

Stonebridge's town crier shouts the same thing every few minutes:

```
The town crier shouts, "Hear ye! The market closes at dusk!"
```

To stop seeing it, click **Add** in the Actions list, fill in the form, and click **Save**:

<!-- recipe: begin -->

| Field | Enter |
|---|---|
| Name | `quiet_crier` |
| Match Type | Wildcard |
| Patterns | `The town crier shouts, *` |
| Command | `/gag` |

<!-- recipe: end -->

<figure class="w70">
<img src="images/action-gag.png" alt="The action editor showing the first action">
<figcaption>The first action in the editor.</figcaption>
</figure>

`/gag` hides every line that matches. The `*` covers whatever he shouts, so the action
keeps working when the announcement changes.

A hidden line is not thrown away. Press <kbd>F2</kbd> to see the lines your actions have
hidden, and <kbd>F2</kbd> again to hide them.

## Action 2: answer a line

When someone waves at you, wave back. Add a second action:

<!-- recipe: begin -->

| Field | Enter |
|---|---|
| Name | `wave_back` |
| Match Type | Wildcard |
| Patterns | `* waves at you.` |
| Command | `wave $1` |

<!-- recipe: end -->

A Command that doesn't begin with `/` is sent to the game as if you had typed it. `$1`
is replaced by whatever the first `*` in the pattern matched. When the game sends
`Tobias waves at you.`, Clay sends `wave Tobias`.

To send more than one command, separate them with `;`.

<figure class="w70">
<img src="images/before.png" alt="The game's text before the two actions">
<figcaption>Before: the crier's shout is shown, and nobody waves back.</figcaption>
</figure>

<figure class="w70">
<img src="images/after.png" alt="The game's text with the two actions">
<figcaption>After: the shout is hidden, and Clay has waved back to Tobias.</figcaption>
</figure>

> **Tip:** Keep automatic replies rare and harmless. A reply that makes the game send a
> line matching the same pattern repeats without end, and other players soon tire of
> talking to a machine.

## Change or switch off an action

In the Actions list, click the action and then **Edit**. Setting **Enabled** to **No**
switches it off without deleting it. **Delete** removes it.
