//! muddler's config file, `~/.muddler`: read for its worlds by `/load` (user request
//! 2026-11-24). Nothing here knows the App: `parse` replays the file into its worlds,
//! `commands::import_muddler_worlds` adds the ones Clay doesn't have.
//!
//! The file is a journal, one record a line. muddler appends a world's whole definition at
//! every change, so the last record for a key replaces the earlier one entirely - fields
//! are never merged - and a tombstone takes the world out:
//!
//! ```text
//! mush:{name:Mush;host:mush.example.org;port:4201;user:me;pass:a\;b;ssl:1}
//! mush:{%DELETE%}
//! p_theme:"dark"
//! ```
//!
//! `key:{...}` is a world (the key is its lower-cased name, the `name` field the spelling
//! shown), `key:"..."` one of muddler's own settings (skipped). In a world's value `\x`
//! stands for `x`, which is how a `;` or a `\` is written. An older muddler wrote
//! segments instead, which the current one still reads and so does this:
//!
//! ```text
//! mellow {
//!    type:address
//!    host:moomellow.com
//! }
//! state:p_port:9000
//! ```
//!
//! Every pattern below is muddler's own (`load`, `hashsplit` and `separate` in its source),
//! tried in `load`'s order: a line that matches none is a "Corrupted" line to muddler
//! and is skipped, as there. There are no comments and no header.

use std::collections::HashMap;
use std::fmt;

use crate::encoding::Encoding;
use crate::telnet::{AutoConnectType, KeepAliveType};

/// The file's own name: a file called this is muddler's whatever is in it.
pub const FILE_NAME: &str = ".muddler";

/// What a record holds in place of its fields when it removes the world.
const DELETED: &str = "%DELETE%";

/// One world of the file, as its last record left it.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    /// What muddler files the world under: its name, lower-cased.
    pub key: String,
    fields: HashMap<String, String>,
}

/// The password stays out of anything that prints an entry.
impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut fields: Vec<(&str, &str)> = self.fields.iter()
            .map(|(name, value)| (name.as_str(), if name == "pass" { "<hidden>" } else { value.as_str() }))
            .collect();
        fields.sort();
        f.debug_struct("Entry").field("key", &self.key).field("fields", &fields).finish()
    }
}

impl Entry {
    /// A field's value; a field the record doesn't have is empty (muddler never writes an
    /// empty value or a `0`).
    pub fn field(&self, name: &str) -> &str {
        self.fields.get(name).map(String::as_str).unwrap_or("")
    }

    /// muddler's own test of a flag (`ssl`, `log`): anything but nothing and `0`.
    fn flag(&self, name: &str) -> bool {
        !matches!(self.field(name), "" | "0")
    }

    /// The address to connect to. An entry without one is no world: muddler's own
    /// `muddler:{keepalive:...}`, an emptied `key:{}`.
    pub fn host(&self) -> &str {
        self.field("host").trim()
    }

    /// The world's name: the `name` field while it is the key's own spelling (the key is
    /// that name lower-cased), else the key. None for a temporary world, `(unnamed_#1)`.
    pub fn world_name(&self) -> Option<String> {
        if self.key.starts_with('(') {
            return None;
        }
        let shown = self.field("name");
        Some(if shown.to_lowercase() == self.key.to_lowercase() { shown.to_string() } else { self.key.clone() })
    }

    /// Give a new world this entry's settings. A field muddler has no say in keeps Clay's
    /// default, and so does the keepalive of a world that names none: muddler's built-in
    /// one (`help commands <n> ###`) is not the world's own setting.
    pub fn apply_to(&self, settings: &mut crate::WorldSettings) {
        settings.hostname = self.host().to_string();
        settings.port = self.field("port").trim().to_string();
        settings.use_ssl = self.flag("ssl");
        settings.user = self.field("user").to_string();
        settings.password = self.field("pass").to_string();
        settings.log_enabled = self.flag("log");
        // `connect`, `prompt` or `MOO_prompt`: Clay's own names for the same three.
        settings.auto_connect_type = AutoConnectType::from_name(self.field("connect").trim());
        // `encode` is a leftover the current muddler doesn't read either.
        settings.encoding = match self.field("decode").trim().to_lowercase().as_str() {
            "cp437" | "fansi" => Encoding::Fansi,
            "iso-8859-1" | "latin" | "latin1" | "cp1252" | "windows-1252" => Encoding::Latin1,
            _ => Encoding::Utf8,
        };
        let keepalive = self.field("keepalive").trim();
        if keepalive.eq_ignore_ascii_case("off") || keepalive.eq_ignore_ascii_case("none") {
            settings.keep_alive_type = KeepAliveType::None;
        } else if !keepalive.is_empty() {
            settings.keep_alive_type = KeepAliveType::Custom;
            settings.keep_alive_cmd = keepalive.to_string();
        }
    }
}

/// Perl's `\s` on the bytes muddler matches against.
fn perl_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// A line of the file as text, with every CR gone as muddler's `s/\r|\n//g` leaves it.
/// muddler writes bytes with no encoding declared: UTF-8 when that is what they are, else
/// Latin-1.
fn decode_line(raw: &[u8]) -> String {
    let bytes: Vec<u8> = raw.iter().copied().filter(|b| *b != b'\r').collect();
    String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect())
}

/// `^([^:]+):{(.*)}$` - a world: its key and what is between the braces.
fn world_record(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.split_once(':')?;
    let inner = rest.strip_prefix('{')?.strip_suffix('}')?;
    (!key.is_empty()).then_some((key, inner))
}

/// `^([^:]+):"(.*)"$` - one of muddler's own settings.
fn setting_record(line: &str) -> bool {
    line.split_once(':').is_some_and(|(key, rest)| {
        !key.is_empty() && rest.strip_prefix('"').is_some_and(|value| value.ends_with('"'))
    })
}

/// `^\s*state:([^:]+):` - a setting as an older muddler wrote it.
fn legacy_setting(line: &str) -> bool {
    line.trim_start_matches(perl_space)
        .strip_prefix("state:")
        .is_some_and(|rest| rest.find(':').is_some_and(|colon| colon > 0))
}

/// `^\s*([^ ]+)\s*{\s*$` - the first line of an older muddler's segment: its name.
fn segment_start(line: &str) -> Option<&str> {
    let body = line.trim_matches(perl_space).strip_suffix('{')?;
    // `[^ ]+` runs to the first space, and only white space may come between it and the `{`.
    let (name, gap) = body.split_at(body.find(' ').unwrap_or(body.len()));
    (!name.is_empty() && gap.chars().all(perl_space)).then_some(name)
}

/// `^\s*([^:]+)\s*:\s*` - a line inside a segment: the field and the rest of the line.
fn segment_value(line: &str) -> Option<(&str, &str)> {
    let (field, value) = line.trim_start_matches(perl_space).split_once(':')?;
    (!field.is_empty()).then(|| (field, value.trim_start_matches(perl_space)))
}

/// `^\s*}\s*$` - a segment's last line.
fn segment_end(line: &str) -> bool {
    line.trim_matches(perl_space) == "}"
}

/// muddler's `separate(";", txt)`: the value up to the first `;` that isn't escaped, with
/// each `\x` read as `x`, and what follows that `;` (None at the end of the record).
fn separate(txt: &str) -> (String, Option<&str>) {
    let mut value = String::new();
    let mut chars = txt.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => value.extend(chars.next().map(|(_, escaped)| escaped)),
            ';' => return (value, Some(&txt[at + 1..])),
            _ => value.push(c),
        }
    }
    (value, None)
}

/// muddler's `hashsplit`: `field:value;field:value` into its fields, a later one of the
/// same name replacing the earlier.
fn hashsplit(mut txt: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    // while($txt =~ /^([^:]+):/)
    while let Some((name, rest)) = txt.split_once(':') {
        if name.is_empty() {
            break;
        }
        let (value, after) = separate(rest);
        fields.insert(name.to_string(), value);
        match after {
            Some(after) => txt = after,
            None => break,
        }
    }
    fields
}

/// A world's record replaces the one before it whole, in its place; a new key goes last.
fn define(worlds: &mut Vec<Entry>, key: &str, fields: HashMap<String, String>) {
    match worlds.iter_mut().find(|world| world.key == key) {
        Some(world) => world.fields = fields,
        None => worlds.push(Entry { key: key.to_string(), fields }),
    }
}

/// The worlds of a muddler config file, replayed as muddler's `load` reads it: in the
/// order each was first defined, each as its last record left it, without the ones a
/// later record removed.
pub fn parse(bytes: &[u8]) -> Vec<Entry> {
    let mut worlds: Vec<Entry> = Vec::new();
    // An older muddler's segment being read: its name, and its lines so far.
    let mut segment: Option<String> = None;
    let mut data: HashMap<String, String> = HashMap::new();
    for raw in bytes.split(|b| *b == b'\n') {
        let line = decode_line(raw);
        if let Some((key, inner)) = world_record(&line) {
            if inner == DELETED {
                worlds.retain(|world| world.key != key);
            } else {
                define(&mut worlds, key, hashsplit(inner));
            }
        } else if setting_record(&line) || legacy_setting(&line) {
            // muddler's own settings and key bindings: not Clay's to take.
        } else if let Some(name) = segment_start(&line) {
            segment = Some(name.to_string());
            data.clear();
        } else if let Some((field, value)) = segment_value(&line) {
            if segment.is_some() {
                data.insert(field.to_string(), value.to_string());
            }
        } else if segment_end(&line) {
            if let Some(name) = segment.take() {
                if data.get("type").map(String::as_str) == Some("address") {
                    define(&mut worlds, &name, data.clone());
                }
            }
        }
    }
    worlds
}

/// Whether a file `/load` was given is muddler's: it is named `.muddler`, or its first
/// line that isn't blank is one of muddler's records. `head` is the start of the file.
/// No TinyFugue file is taken for one: a file TinyFugue can load starts with a `/command`
/// or a `;` or `#` comment, and none of those is asked.
pub fn is_muddler(path: &str, head: &[u8]) -> bool {
    if std::path::Path::new(path).file_name().is_some_and(|name| name == FILE_NAME) {
        return true;
    }
    let Some(line) = head.split(|b| *b == b'\n').map(decode_line).find(|line| !line.trim().is_empty()) else {
        return false;
    };
    if line.trim_start().starts_with(['/', ';', '#']) {
        return false;
    }
    world_record(&line).is_some() || setting_record(&line) || legacy_setting(&line) || segment_start(&line).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(worlds: &[Entry]) -> Vec<&str> {
        worlds.iter().map(|world| world.key.as_str()).collect()
    }

    fn one(text: &str) -> Entry {
        let mut worlds = parse(text.as_bytes());
        assert_eq!(worlds.len(), 1, "{worlds:?}");
        worlds.remove(0)
    }

    /// The last record for a key is the world: nothing of an earlier one is left, and the
    /// world stays where it was first defined.
    #[test]
    fn the_last_record_replaces_the_world_whole() {
        let worlds = parse(
            b"disc:{host:old.example.org;ssl:1;name:disc;port:4242;user:me}\n\
              wp:{host:waterpoint.example.org;port:8301}\n\
              disc:{host:new.example.org;name:disc;port:23}\n",
        );
        assert_eq!(keys(&worlds), ["disc", "wp"]);
        let disc = &worlds[0];
        assert_eq!(disc.host(), "new.example.org");
        assert_eq!(disc.field("port"), "23");
        assert_eq!(disc.field("ssl"), "", "the earlier record's fields are gone");
        assert_eq!(disc.field("user"), "");
    }

    /// A tombstone removes the world; one defined again after it is back (a rename that
    /// only changed the capitals writes exactly that), at the end.
    #[test]
    fn a_deleted_world_is_gone_unless_defined_again() {
        let worlds = parse(
            b"old:{host:a.example.org;port:1}\n\
              micro:{host:b.example.org;port:2}\n\
              wp:{host:c.example.org;port:3}\n\
              old:{%DELETE%}\n\
              micro:{%DELETE%}\n\
              micro:{name:Micro;host:d.example.org;port:4201}\n",
        );
        assert_eq!(keys(&worlds), ["wp", "micro"]);
        assert_eq!(worlds[1].host(), "d.example.org");
        assert_eq!(worlds[1].world_name().as_deref(), Some("Micro"));
    }

    /// `\x` is `x` in a value, and only the last `}` of the line closes the record.
    #[test]
    fn a_value_is_unescaped_as_muddler_does() {
        let world = one(r"w:{host:h.example.org;pass:a\;b\\c}d;user:x:y}");
        assert_eq!(world.field("pass"), r"a;b\c}d");
        assert_eq!(world.field("user"), "x:y", "only the first colon ends a field's name");
        assert_eq!(world.host(), "h.example.org");
    }

    /// Settings, key bindings, their tombstones, blank lines and lines muddler would call
    /// corrupted are passed over; CRs are dropped wherever they are.
    #[test]
    fn only_world_records_are_worlds() {
        let worlds = parse(
            b"p_web:\"1\"\r\n\
              p_key_Alt Up/Down:\"InputHistory\"\r\n\
              key_save:\"%DELETE%\"\r\n\
              \r\n\
              this line is nothing\r\n\
              w:{host:h.example.org;port:23} \r\n\
              ok:{host:k.example.org;port:23}\r\n\
              empty:{}\r\n",
        );
        // A space after the closing brace is a corrupted line to muddler too.
        assert_eq!(keys(&worlds), ["ok", "empty"]);
        assert_eq!(worlds[0].field("port"), "23");
        assert_eq!(worlds[1].host(), "");
    }

    /// Bytes that aren't UTF-8 are Latin-1; UTF-8 is kept.
    #[test]
    fn a_line_is_utf8_or_else_latin1() {
        let mut bytes = b"a:{host:h.example.org;user:Ren".to_vec();
        bytes.push(0xE9);
        bytes.extend_from_slice("}\nb:{host:h.example.org;user:Ren\u{e9}}\n".as_bytes());
        let worlds = parse(&bytes);
        assert_eq!(worlds[0].field("user"), "Ren\u{e9}");
        assert_eq!(worlds[1].field("user"), "Ren\u{e9}");
    }

    /// An older muddler's segments: a world only with `type:address`, its values as
    /// written after the colon, and replaced whole by a later record like any other.
    #[test]
    fn an_older_muddlers_segments_are_read() {
        let text = "mellow {\n   type:address\n   pass:se;cret\n   name:mellow\n   port:7777\n   ssl:0\n   host:  moomellow.com\n}\n\
                    notes {\n   type:other\n   host:nowhere.example.org\n}\n\
                    state:p_port:9000\n\
                    stray:value\n";
        let worlds = parse(text.as_bytes());
        assert_eq!(keys(&worlds), ["mellow"]);
        assert_eq!(worlds[0].host(), "moomellow.com");
        assert_eq!(worlds[0].field("pass"), "se;cret", "a segment's values aren't escaped");
        let mut settings = crate::WorldSettings::default();
        worlds[0].apply_to(&mut settings);
        assert!(!settings.use_ssl, "ssl:0 is off");

        let replaced = parse(format!("{text}mellow:{{host:new.example.org;port:1}}\n").as_bytes());
        assert_eq!(keys(&replaced), ["mellow"]);
        assert_eq!(replaced[0].host(), "new.example.org");
        assert_eq!(replaced[0].field("pass"), "");
    }

    /// The name shown is the `name` field while it spells the key; a temporary world has
    /// none.
    #[test]
    fn a_world_is_named_by_its_name_field_or_its_key() {
        assert_eq!(one("mush:{name:Mush;host:h}").world_name().as_deref(), Some("Mush"));
        assert_eq!(one("mush:{host:h}").world_name().as_deref(), Some("mush"));
        assert_eq!(one("mush:{name:Other;host:h}").world_name().as_deref(), Some("mush"));
        assert_eq!(one("(unnamed_#1):{host:h;port:23}").world_name(), None);
    }

    #[test]
    fn a_worlds_fields_become_clays_settings() {
        let mut settings = crate::WorldSettings::default();
        one("zmc:{connect:prompt;port: 8682 ;pass:pw;user:Me;host: zmc.example.org ;ssl:1;log:1;\
             keepalive:check news ##rand##;decode:iso-8859-1;name:zmc;encode:utf8;type:address}")
            .apply_to(&mut settings);
        assert_eq!(settings.hostname, "zmc.example.org");
        assert_eq!(settings.port, "8682");
        assert_eq!((settings.user.as_str(), settings.password.as_str()), ("Me", "pw"));
        assert!(settings.use_ssl && settings.log_enabled);
        assert!(settings.auto_connect_type == AutoConnectType::Prompt);
        assert_eq!(settings.encoding, Encoding::Latin1);
        assert_eq!(settings.keep_alive_type, KeepAliveType::Custom);
        assert_eq!(settings.keep_alive_cmd, "check news ##rand##");

        // What the record doesn't say is Clay's default, the keepalive included.
        let defaults = crate::WorldSettings::default();
        let mut plain = crate::WorldSettings::default();
        one("w:{host:h.example.org;port:23;encode:iso-8859-1}").apply_to(&mut plain);
        assert!(plain.auto_connect_type == AutoConnectType::Connect);
        assert_eq!(plain.encoding, Encoding::Utf8, "encode is not read, as in muddler");
        assert_eq!(plain.keep_alive_type, defaults.keep_alive_type);
        assert!(!plain.use_ssl && !plain.log_enabled);
        assert!(plain.user.is_empty() && plain.password.is_empty());

        for (decode, encoding) in [
            ("UTF-8", Encoding::Utf8), ("utf8", Encoding::Utf8), ("cp437", Encoding::Fansi),
            ("fansi", Encoding::Fansi), ("latin", Encoding::Latin1),
        ] {
            let mut s = crate::WorldSettings::default();
            one(&format!("w:{{host:h;decode:{decode}}}")).apply_to(&mut s);
            assert_eq!(s.encoding, encoding, "{decode}");
        }
        for (connect, login) in [("MOO_prompt", AutoConnectType::MooPrompt), ("connect", AutoConnectType::Connect)] {
            let mut s = crate::WorldSettings::default();
            one(&format!("w:{{host:h;connect:{connect}}}")).apply_to(&mut s);
            assert!(s.auto_connect_type == login, "{connect}");
        }
        for off in ["none", "Off"] {
            let mut s = crate::WorldSettings::default();
            one(&format!("w:{{host:h;keepalive:{off}}}")).apply_to(&mut s);
            assert_eq!(s.keep_alive_type, KeepAliveType::None, "{off}");
            assert!(s.keep_alive_cmd.is_empty());
        }
    }

    /// The password is in no debug print of an entry.
    #[test]
    fn an_entrys_debug_text_leaves_the_password_out() {
        let text = format!("{:?}", one("w:{host:h.example.org;pass:hunter2;user:me}"));
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("h.example.org") && text.contains("me"), "{text}");
    }

    /// A muddler file is known by its name or its first line; a TinyFugue file never is.
    #[test]
    fn a_muddler_file_is_recognised_and_a_tf_file_is_not() {
        for head in [
            "rhost:{decode:UTF-8;name:rhost;port:4096;host:rhost.example.org}\n",
            "p_web:\"1\"\nrhost:{host:h}\n",
            "\n\r\n  \nrhost:{host:h}\n",
            "mellow {\n   type:address\n}\n",
            "state:p_port:9000\n",
            "gone:{%DELETE%}\n",
        ] {
            assert!(is_muddler("/home/me/worlds.txt", head.as_bytes()), "{head:?}");
        }
        for head in [
            "/def foo = /echo x:{y}\n",
            ";; a comment:{x}\n",
            "# name {\n",
            "\n\n/set x:\"y\"\n",
            "  /addworld w:{h}\n",
            "plain text, which stops a load\n",
            "host:value\n",
            "",
        ] {
            assert!(!is_muddler("/home/me/rc.tf", head.as_bytes()), "{head:?}");
        }
        // Its own name is enough, whatever the first line is.
        assert!(is_muddler("/home/me/.muddler", b"\nsomething hand-edited\n"));
        assert!(is_muddler(".muddler", b""));
        assert!(!is_muddler("/home/me/.muddler.bak", b"/def x = y\n"));
    }
}
