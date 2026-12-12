# The short guide: clay-documentation.pdf

This folder is the source of `clay-documentation.pdf` at the top of the repository: a
guide to Clay's basics, at most 30 pages, with its contents on one page. The full manual
is the chapters in `docs/markdown/`.

| File | What it is |
|---|---|
| `01-…md` to `10-…md` | The chapters, in order. One `#` heading each, `##` for sections. |
| `guide.css` | The print stylesheet. |
| `images/` | The pictures. Made by `shots.sh`, kept in git so a rebuild needs no retake. |
| `build.py` | Prints the PDF. |
| `shots.sh` | Retakes the pictures. `demo-mud.py`, `webshot.py` and `termshot.py` are its helpers. |
| `guide.stamp` | Written by `build.py`: the hash of the source the PDF was built from. |

## Rebuilding the PDF

```
docs/guide/build.py
```

It needs `python3` with `markdown_it`, `google-chrome` (or `chromium`) and poppler's
`pdfinfo`, `pdftotext` and `pdffonts`. Chrome prints the page twice, because the contents
page needs each heading's page number.

The build refuses to replace the PDF when the result breaks one of the guide's rules:

- more than 30 pages;
- a contents page that isn't exactly one page, or a Quick reference that isn't;
- a missing picture, or a link with no target;
- a font that isn't embedded;
- an address or host name in the text that isn't one of the made-up ones (192.168.1.x,
  203.0.113.x, `*.example`), or this machine's name or home folder anywhere in the file.

`docs/guide/build.py --draft out.pdf` prints without the checks, to look at a layout that
fails them.

## Writing conventions

- A terminal equivalent goes in a quote that starts `> **In a terminal:**`. `> **Tip:**`
  and `> **Note:**` make the other two kinds of box.
- A picture is a `<figure>` with a width class (`w40` … `w90`), optionally `right` to
  float it. `<figure class="browser" data-url="…">` draws an address bar above it.
- Keys are `<kbd>Tab</kbd>`. Commands and anything typed are in backticks.
- Every name and address is made up, except the project's own.

## Tests that hold the guide to the code

`cargo test guide::` (in `src/tests.rs`):

- every `/command` written in backticks is one Clay takes as written;
- the two actions of chapter 5, read from between the `<!-- recipe: … -->` markers, do
  what the chapter says, and the chapter's warning about Regexp is true;
- the `/reach` report of chapter 7, between the `<!-- reach: … -->` markers, is what
  `reach::format_reach_lines` prints;
- `guide.stamp` matches the source, so an edit without a rebuild fails.

## Retaking the pictures

```
NATIVE_GUI_FEATURES=native-gui-snapshot tests/native_gui/cargo-native.sh build
cargo build --target x86_64-unknown-linux-musl --no-default-features --features ssh-transport,shell-worlds
docs/guide/shots.sh              # every picture but the phone's
docs/guide/shots.sh web remote   # only those
docs/guide/shots.sh android      # the two phone pictures, from a running Android emulator
```

Nothing touches your own `~/.clay` or opens a window: Clay runs on a temporary HOME with
made-up worlds against `demo-mud.py`, and every picture is drawn off screen. The phone
pictures reinstall the app on the emulator, which wipes its data there, so they are taken
only when asked for by name.
