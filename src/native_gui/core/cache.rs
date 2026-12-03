//! The world cache: each world's newest lines kept on disk per server, so a cold start
//! shows them at once and asks only for what came after (app.js's IndexedDB cache,
//! `scheduleWorldCacheSave` / the InitialState hydration).
//!
//! - Capped at `remote_initial_lines` lines a world (at least 10), so it never holds more
//!   than a fresh connect would download.
//! - Stamped with the world's `seq_epoch` and its delivered-seq ranges. At the first
//!   InitialState a cached world is offered as the "prior" buffer, and the same checks as an
//!   in-memory reconnect decide whether it stands: a different epoch, or a corrupted buffer,
//!   and it's dropped. A world without an epoch (multiuser) is never cached.
//! - Never sent as a resume list: world indices in a cache can be stale, and the server's
//!   resume replay trusts them. A cached world takes the newest lines InitialState carries
//!   (`client.rs` `merge_newest`) and gap-fills the hole between them and the cache, out of
//!   view, as app.js's does (`mergeNewestLines`).
//!
//! One file per server in `~/.clay/native-gui-cache/`, owner-only (it holds MUD text),
//! named by what the server calls itself (`InitialState.server_id`: its host name and web
//! port), so `localhost`, an address and a name for one server share one file. A restart
//! of the server keeps the name; its worlds' new epochs make the old contents fail the
//! check above, and the next save overwrites them. An older server sends no id, and its
//! file is named by what this client connected to, as every file was before; reached
//! again through a server that has one, that file is read once and then deleted.
//! A file not written for `MAX_AGE_DAYS` belongs to a server not reached since: `sweep`
//! deletes it (app.js keeps the same age for its IndexedDB copy).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Bumped when the file's shape changes (an older file is then ignored).
const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedLine {
    pub text: String,
    pub ts: u64,
    pub seq: Option<u64>,
    pub from_server: bool,
    pub gagged: bool,
    pub highlight: Option<String>,
    /// `Line::original` (a file from before it has none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedWorld {
    pub name: String,
    pub epoch: u64,
    pub lines: Vec<CachedLine>,
    /// Every seq delivered, as inclusive ranges (more than `lines` holds: a hole known
    /// before the cap stays known).
    pub seen: Vec<(u64, u64)>,
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    worlds: Vec<CachedWorld>,
}

/// How long a cache file is kept without being written: a server not reached for this
/// long has its file deleted at the next start (`sweep`). app.js's
/// `WORLD_CACHE_MAX_AGE_MS` is the same age, pinned by a test below.
pub const MAX_AGE_DAYS: u64 = 30;

/// Which file a server's cache is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheKey {
    /// What the server calls itself (`InitialState.server_id`).
    Server(String),
    /// What this client connected to (`Target::key`): a server that sends no id.
    Target(String),
}

impl CacheKey {
    pub fn file_name(&self) -> String {
        let clean = |s: &str| -> String {
            s.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect()
        };
        match self {
            CacheKey::Server(id) => format!("server-{}.json", clean(id)),
            CacheKey::Target(key) => format!("{}.json", clean(key)),
        }
    }
}

fn dir() -> PathBuf {
    crate::clay_config_path("native-gui-cache")
}

fn path(key: &CacheKey) -> PathBuf {
    dir().join(key.file_name())
}

/// What's cached for a server (nothing, if the file is missing, old or unreadable).
pub fn load(key: &CacheKey) -> Vec<CachedWorld> {
    let Ok(text) = std::fs::read_to_string(path(key)) else { return Vec::new() };
    match serde_json::from_str::<File>(&text) {
        Ok(f) if f.version == VERSION => f.worlds,
        _ => Vec::new(),
    }
}

/// Write a server's cache: whole or not at all (a temporary file renamed over it), one
/// save at a time. Whether it was written.
pub fn save(key: &CacheKey, worlds: &[CachedWorld]) -> bool {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = path(key);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = File { version: VERSION, worlds: worlds.to_vec() };
    let bytes = match serde_json::to_vec(&file) {
        Ok(b) => b,
        Err(e) => {
            crate::debug_log(true, &format!("native-gui: can't encode the world cache: {e}"));
            return false;
        }
    };
    let tmp = p.with_extension("json.tmp");
    if let Err(e) = crate::util::write_secret_file(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &p)) {
        crate::debug_log(true, &format!("native-gui: can't save {}: {e}", p.display()));
        return false;
    }
    true
}

/// Delete a server's cache file (one superseded by the server's own name).
pub fn forget(key: &CacheKey) {
    let p = path(key);
    match std::fs::remove_file(&p) {
        Ok(()) => crate::debug_log(true, &format!("native-gui: removed the superseded world cache {}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => crate::debug_log(true, &format!("native-gui: can't remove {}: {e}", p.display())),
    }
}

/// Delete every cache file not written for `MAX_AGE_DAYS` (a server not reached since),
/// and any temporary file left that old. How many went.
pub fn sweep(now: std::time::SystemTime) -> usize {
    sweep_dir(&dir(), now)
}

fn sweep_dir(dir: &std::path::Path, now: std::time::SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let max_age = std::time::Duration::from_secs(MAX_AGE_DAYS * 24 * 60 * 60);
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.ends_with(".json") || name.ends_with(".json.tmp")) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let old = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age > max_age);
        if old && std::fs::remove_file(entry.path()).is_ok() {
            crate::debug_log(true, &format!("native-gui: removed {name}, not used for {MAX_AGE_DAYS} days"));
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cache_round_trips_per_server() {
        let w = CachedWorld {
            name: "Mud".into(),
            epoch: 42,
            lines: vec![CachedLine { text: "hi".into(), ts: 5, seq: Some(7), from_server: true, gagged: false, highlight: None, original: None }],
            seen: vec![(0, 7)],
        };
        save(&CacheKey::Target("Cache.Test:9000".into()), std::slice::from_ref(&w));
        assert_eq!(load(&CacheKey::Target("cache.test:9000".into())), vec![w.clone()]);
        assert!(load(&CacheKey::Target("other:9000".into())).is_empty());
        // The server's own name is a file of its own, and forgetting one leaves the other.
        assert!(load(&CacheKey::Server("cache.test:9000".into())).is_empty());
        assert!(save(&CacheKey::Server("Cache.Test:9000".into()), std::slice::from_ref(&w)));
        forget(&CacheKey::Target("cache.test:9000".into()));
        assert!(load(&CacheKey::Target("cache.test:9000".into())).is_empty());
        assert_eq!(load(&CacheKey::Server("cache.test:9000".into())), vec![w]);
        forget(&CacheKey::Server("cache.test:9000".into()));
        forget(&CacheKey::Server("cache.test:9000".into())); // already gone: nothing to do
    }

    #[test]
    fn a_file_is_named_by_the_server_or_by_the_target() {
        assert_eq!(CacheKey::Server("mini:9000".into()).file_name(), "server-mini_9000.json");
        assert_eq!(CacheKey::Server("Mini:9000/user:alice".into()).file_name(), "server-mini_9000_user_alice.json");
        assert_eq!(CacheKey::Target("127.0.0.1:9000".into()).file_name(), "127.0.0.1_9000.json");
    }

    #[test]
    fn the_sweep_deletes_only_what_was_not_written_for_the_max_age() {
        let dir = std::env::temp_dir().join(format!("clay-cache-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now();
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        let put = |name: &str, age_days: u64| {
            let p = dir.join(name);
            std::fs::write(&p, b"{}").unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(now - day * age_days as u32).unwrap();
        };
        put("server-old_9000.json", MAX_AGE_DAYS + 1);
        put("old_9001.json.tmp", MAX_AGE_DAYS + 1);
        put("server-fresh_9000.json", MAX_AGE_DAYS - 1);
        put("notes.txt", MAX_AGE_DAYS + 5);
        assert_eq!(sweep_dir(&dir, now), 2);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, vec!["notes.txt", "server-fresh_9000.json"]);
        assert_eq!(sweep_dir(&dir.join("missing"), now), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The web client keeps its IndexedDB copy the same number of days.
    #[test]
    fn app_js_sweeps_at_the_same_age() {
        let js = include_str!("../../web/app.js");
        let want = format!("const WORLD_CACHE_MAX_AGE_MS = {MAX_AGE_DAYS} * 24 * 60 * 60 * 1000;");
        assert!(js.contains(&want), "app.js must define: {want}");
        assert!(js.contains("msg.server_id"), "app.js keys its cache by InitialState.server_id");
    }
}
