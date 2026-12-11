# gpui-pre 0.3.8, trimmed for Clay's native GUI

A copy of crates.io `gpui-pre` 0.3.8 (Zed's `gpui`), made 2026-12-10 to make the GUI
binaries smaller. `[patch.crates-io]` in Clay's `Cargo.toml` points at it. GPUI offers no
feature switch for either cut below: both lists are fixed in its manifest. Measured on the
Linux GUI release build, the two cuts took about 1.3 MB off it (OpenEXR 356 KB, TIFF 143 KB,
rustybuzz 216 KB, and the image, usvg, zune-jpeg and ttf-parser code they used).

**The image cut works on Linux only.** `gpui-pre-windows`, `gpui-pre-macos` and
`gpui-pre-apple` each ask the `image` crate for the same full list, and Cargo merges every
crate's features. So OpenEXR and TIFF are still in the Windows and macOS builds (v1.8.10:
Windows 0.78 MB smaller, macOS universal 2.69 MB, from the SVG cut and the fonts). Taking
them out there too would mean vendoring those three crates as well (not done).

## What was left out of the copy

`examples/` (5 MB), `tests/` and `.cargo-ok`, with the 44 `[[example]]` targets and the
`[[test]]` target that named them removed from `Cargo.toml`. The only files of theirs the
library refers to are included under `#[cfg(test)]`, which a dependency never builds.

## 1. Image formats: the ones a browser shows

```diff
 [dependencies.image]
 features = [
     "bmp",
-    "dds",
-    "exr",
-    "ff",
     "gif",
-    "hdr",
     "ico",
     "jpeg",
     "png",
-    "pnm",
-    "qoi",
     "rayon",
-    "tga",
-    "tiff",
     "webp",
 ]
```

Nothing Clay shows changes:
- Clay decodes a game's picture (`ui/gamepic.rs` `decode`, which takes only PNG, JPEG, GIF
  and WebP) and a Discord emoji (`ui/emoji.rs`) itself.
- The only image GPUI decodes for it is the splash logo, a PNG.

Checked 2026-12-10 with `tests/native_gui/pueblo.sh`: a room picture as PNG, GIF, JPEG and
WebP shows, and as TIFF it fails, before and after the cut alike. GPUI's own
`ImageFormat::Tiff`/`Pnm` arms in `src/platform.rs` are unchanged: `decode_static_image`
returns an error for them. `rayon` stays, since GPUI's sum tree uses it anyway.

## 2. SVG without text

```diff
 [dependencies.resvg]
-features = [
-    "text",
-    "system-fonts",
-    "memmap-fonts",
-    "raster-images",
-]
+features = ["raster-images"]
```

Without `text`, usvg has no font database, so `src/svg_renderer.rs` loses everything that fed
one:
- `EMOJI_FONT_FAMILIES`, `is_emoji_presentation`, `font_has_char` and `select_emoji_font`;
- the font resolver in `SvgRenderer::new`, which is now `usvg::Options::default()`;
- `load_bundled_fonts` and `fix_generic_font_families`;
- the tests, which rendered text with fonts the crate doesn't ship.

An SVG's `<text>` is not drawn. None of Clay's icons (`assets/native-gui/icons/`) or
gpui-component's has any. A side effect: the first SVG drawn no longer loads every system
font into a font database.

## Upgrading GPUI

Copy the new `gpui-pre` from `~/.cargo/registry/src/*/gpui-pre-<version>/` without
`examples/`, `tests/` and `.cargo-ok`, then reapply the three manifest edits and the
`svg_renderer.rs` cut above. Do the same for `vendor/gpui-pre-linux` and
`vendor/gpui-pre-wgpu` (each has a `CLAY-PATCH.md`), since the three versions move together.
Then check that the GUI builds with no warnings, and that `cargo tree -i exr`, `-i tiff`,
`-i rustybuzz` and `-i oo7` (with `--features native-gui`) find nothing.
