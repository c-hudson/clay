# gpui-pre-linux 0.3.8, without a keyring

A copy of crates.io `gpui-pre-linux` 0.3.8 (Zed's `gpui_linux`), made 2026-12-10 to make the
Linux GUI binary smaller. `[patch.crates-io]` in Clay's `Cargo.toml` points at it. Everything
is unchanged except the one cut below (`.cargo-ok` was left out).

## No keyring client

GPUI's Linux platform stored credentials in the desktop keyring through `oo7`, a Secret
Service client over D-Bus. The dependency is not optional upstream. Clay never calls GPUI's
credential API (nor do gpui-component and gpui-base). Measured on the release build, removing
it took about 2.1 MB off the Linux GUI: oo7's own 322 KB, plus 1.6 MB of zvariant and 0.2 MB of
zbus code generated for its D-Bus types.

`Cargo.toml`:

```diff
-[target.'cfg(any(target_os = "linux", target_os = "freebsd"))'.dependencies.oo7]
-version = "0.6"
-features = [
-    "async-std",
-    "native_crypto",
-]
-default-features = false
```

`src/linux/platform.rs`:
- `KEYRING_LABEL` is removed;
- the three credential methods no longer touch a keyring.

```rust
fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
    Task::ready(Err(anyhow!("no keyring in this build")))
}
fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
    Task::ready(Ok(None))
}
fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
    Task::ready(Err(anyhow!("no keyring in this build")))
}
```

## Upgrading GPUI

Copy the new `gpui-pre-linux` from `~/.cargo/registry/src/*/` without `.cargo-ok`, and
reapply both edits. Re-vendor `vendor/gpui-pre` and `vendor/gpui-pre-wgpu` at the same time
(see their `CLAY-PATCH.md`).
