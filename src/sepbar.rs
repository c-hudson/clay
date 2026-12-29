//! The separator bar's layout (user request 2026-12-28): which items the bar shows and in
//! what order, arranged in the Theme Editor's Separator Bar section (native `windows/bar_editor.rs`
//! and `web/theme-editor.html`) and drawn by every interface: native `ui/sepbar.rs`, app.js
//! `layoutSeparatorBar`, and both consoles (`rendering::render_separator_bar`).
//!
//! A layout is a list of items, each `id` or `id:argument` (`vital:hp`, `text:HP %{hp}`),
//! kept as one line of JSON. There are four bars (`INTERFACES`): the GUI's, a phone's, a
//! tablet's and the web page's, and the console's; one never changed is the bar Clay always
//! drew. A phone's has two lines, with `ROW` between them in its list.
//! `.claude/rules/separator-bar.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const GUI: &str = "gui";
pub const PHONE: &str = "phone";
pub const WEB: &str = "web";
/// Both consoles, the main one and an attached one.
pub const CONSOLE: &str = "console";
/// The bars there are, by the names the editors give them.
pub const INTERFACES: [(&str, &str); 4] = [(GUI, "GUI"), (PHONE, "Phone"), (WEB, "Tablet / Web"), (CONSOLE, "Console")];
/// In a phone's layout, where its second line starts. Not an item: it is there once, and
/// nothing adds or removes it.
pub const ROW: &str = "row";
/// The most items a layout holds, and the longest argument, in characters.
pub const MAX_ITEMS: usize = 40;
pub const MAX_ARG: usize = 80;
/// The longest a text item reads once its variables are filled in.
const MAX_TEXT: usize = 200;

/// Every layout kept, by its key in `INTERFACES`.
pub type Bars = BTreeMap<String, Layout>;
pub type Layout = Vec<BarItem>;

/// One item on the bar: what it is, and which one (`arg`) where there can be several.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarItem {
    pub id: String,
    pub arg: String,
}

impl BarItem {
    pub fn new(id: &str, arg: &str) -> Self {
        BarItem { id: id.to_string(), arg: arg.to_string() }
    }

    /// `id` or `id:argument`; `None` for anything that couldn't be one. An id this Clay
    /// doesn't know (a newer one's) is kept, and drawn as nothing.
    pub fn parse(spec: &str) -> Option<Self> {
        let (id, arg) = spec.split_once(':').unwrap_or((spec, ""));
        let id_ok = !id.is_empty() && id.len() <= 24 && id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        let arg_ok = arg.chars().count() <= MAX_ARG && !arg.chars().any(char::is_control);
        (id_ok && arg_ok).then(|| BarItem::new(id, arg))
    }

    pub fn spec(&self) -> String {
        if self.arg.is_empty() { self.id.clone() } else { format!("{}:{}", self.id, self.arg) }
    }

    pub fn kind(&self) -> Option<&'static Kind> {
        KINDS.iter().find(|k| k.id == self.id)
    }
}

/// What an item's argument is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Arg {
    None,
    /// A stat the MUD sends (`stats::StatEntry::key`).
    Stat,
    /// A main menu item (`MENU_ITEMS`).
    Menu,
    /// One of the user's actions, by name.
    Action,
    /// The user's own text.
    Text,
}

/// One kind of item, as the editors list it.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Kind {
    pub id: &'static str,
    pub label: &'static str,
    /// What it shows, and when.
    pub hint: &'static str,
    /// What the editor's chip reads.
    pub sample: &'static str,
    pub arg: Arg,
    /// More than one may be on a bar.
    pub many: bool,
    /// The consoles draw it.
    pub console: bool,
    /// The GUI and the web page draw it, on any screen; the rest are a phone's buttons.
    pub gui: bool,
}

const fn kind(id: &'static str, label: &'static str, sample: &'static str, hint: &'static str, arg: Arg, many: bool, console: bool) -> Kind {
    Kind { id, label, hint, sample, arg, many, console, gui: true }
}

const fn phone_button(id: &'static str, label: &'static str, sample: &'static str, hint: &'static str) -> Kind {
    Kind { id, label, hint, sample, arg: Arg::None, many: false, console: false, gui: false }
}

/// Every item there is, in the order the editors list them.
pub const KINDS: &[Kind] = &[
    kind("menu", "Menu", "☰", "The main menu. It can be moved, not removed.", Arg::None, false, false),
    kind("world", "World", "● MudWorld", "The world's connection dot and name.", Arg::None, false, true),
    kind("pending", "Pending", "Pending", "Shown while the world is connecting.", Arg::None, false, true),
    kind("more", "More / History", "More 12", "Lines waiting, or how far back you have scrolled.", Arg::None, false, true),
    kind("activity", "Activity", "ACT 2", "How many other worlds have something new.", Arg::None, false, true),
    kind("paused", "Paused", "PAUSED", "Shown while this interface is paused.", Arg::None, false, true),
    kind("notes", "Notes", "📝", "Shown when the world has notes.", Arg::None, false, true),
    kind("font", "Font Slider", "A ─●─ 14", "The text size.", Arg::None, false, false),
    kind("scrollback", "Scrollback", "Scrollback 40%", "Shown while history is being fetched.", Arg::None, false, false),
    kind("clock", "Clock", "12:34", "The time, as Settings > Show Clock has it.", Arg::None, false, true),
    phone_button("pgup", "Page Up", "PgUp", "Scrolls back a page."),
    phone_button("pgdn", "Page Down", "PgDn", "Scrolls on a page, or shows the lines waiting."),
    phone_button("next_world", "Next World", "▲", "Goes to the next world."),
    phone_button("prev_world", "Previous World", "▼", "Goes to the previous world."),
    kind("vital", "Vital", "HP 80/100", "One of the values the game sends (GMCP or MSDP).", Arg::Stat, true, true),
    kind("room", "Room", "The Tavern [n s e]", "The room you are in and its exits, on a world with a map.", Arg::None, false, true),
    kind("uptime", "Connected For", "up 2h14m", "How long the world has been connected.", Arg::None, false, true),
    kind("idle", "Idle For", "idle 3m", "How long the game has sent nothing, from one minute up.", Arg::None, false, true),
    kind("lights", "Status Lights", "TLS LOG TAG", "Secure connection, logging and tags shown: each only while it is so.", Arg::None, false, true),
    kind("button", "Menu Button", "Find", "A button for one of the main menu's items.", Arg::Menu, true, false),
    kind("action", "Action Button", "my_action", "A button that runs one of your actions.", Arg::Action, true, false),
    kind("text", "Text", "HP: %{hp}", "Your own text. %{name} shows a variable.", Arg::Text, true, true),
    kind("spacer", "Spacer", "↔", "An empty stretch that takes the room left over.", Arg::None, true, true),
    kind("divider", "Divider", "|", "A thin line.", Arg::None, true, true),
];

/// The main menu's items a button can stand for, by the action both menus use.
pub const MENU_ITEMS: &[(&str, &str)] = &[
    ("help", "Help"),
    ("world-selector", "Worlds"),
    ("actions", "Actions"),
    ("setup", "Settings"),
    ("filter", "Find"),
    ("toggle-tags", "Tags"),
    ("emoji_picker", "Emoji"),
    ("import-picture", "Share Picture"),
    ("new-window", "New Window"),
    ("resync", "Resync"),
];

/// The bar the GUIs and the web page always drew.
pub const DEFAULT_GUI: &[&str] = &["menu", "world", "pending", "more", "activity", "paused", "spacer", "notes", "font", "scrollback", "clock"];
/// A phone's: the bar, and the row of buttons under it.
pub const DEFAULT_PHONE: &[&str] = &["world", "pending", "more", "activity", "paused", "spacer", "notes", "scrollback", "clock", ROW, "menu", "pgup", "pgdn", "font", "spacer", "next_world", "prev_world"];
/// The consoles' - what the editor starts from; a console on its default draws the bar with
/// its own code, unchanged (`rendering::render_separator_bar`).
pub const DEFAULT_CONSOLE: &[&str] = &["more", "world", "pending", "paused", "activity", "spacer", "notes", "clock"];

pub fn valid_key(key: &str) -> bool {
    INTERFACES.iter().any(|(k, _)| *k == key)
}

fn default_ids(key: &str) -> &'static [&'static str] {
    match key {
        CONSOLE => DEFAULT_CONSOLE,
        PHONE => DEFAULT_PHONE,
        _ => DEFAULT_GUI,
    }
}

pub fn default_layout(key: &str) -> Layout {
    default_ids(key).iter().map(|id| BarItem::new(id, "")).collect()
}

/// The places in `layout` of each line's items: one line, or a phone's two.
pub fn lines(layout: &[BarItem]) -> Vec<std::ops::Range<usize>> {
    match layout.iter().position(|i| i.id == ROW) {
        Some(at) => vec![0..at, at + 1..layout.len()],
        None => std::iter::once(0..layout.len()).collect(),
    }
}

/// A layout from its items as written: refused whole when an item couldn't be one or there
/// are too many. An item that may be there only once keeps its first place, and the menu is
/// put back at the front where a layout that needs it has none (a phone's: of its second
/// line). A phone's layout has its `ROW` once, at the end if it named none; no other has one.
pub fn from_specs<S: AsRef<str>>(key: &str, specs: &[S]) -> Option<Layout> {
    if specs.len() > MAX_ITEMS {
        return None;
    }
    let mut out: Layout = Vec::with_capacity(specs.len() + 1);
    for spec in specs {
        let item = BarItem::parse(spec.as_ref())?;
        if item.id == ROW && key != PHONE {
            continue;
        }
        let once = item.id == ROW || item.kind().is_some_and(|k| !k.many);
        if !(once && out.iter().any(|i| i.id == item.id)) {
            out.push(item);
        }
    }
    if key == PHONE && !out.iter().any(|i| i.id == ROW) {
        out.push(BarItem::new(ROW, ""));
    }
    if key != CONSOLE && !out.iter().any(|i| i.id == "menu") {
        let at = lines(&out).last().map_or(0, |l| l.start);
        out.insert(at, BarItem::new("menu", ""));
    }
    Some(out)
}

pub fn specs(layout: &[BarItem]) -> Vec<String> {
    layout.iter().map(BarItem::spec).collect()
}

/// As settings.dat keeps it, and back.
pub fn to_line(layout: &[BarItem]) -> String {
    serde_json::to_string(&specs(layout)).unwrap_or_default()
}

pub fn from_line(key: &str, line: &str) -> Option<Layout> {
    from_specs(key, &serde_json::from_str::<Vec<String>>(line).ok()?)
}

/// Interface `key`'s layout, when it isn't the one Clay always drew.
pub fn custom<'a>(bars: &'a Bars, key: &str) -> Option<&'a Layout> {
    bars.get(key).filter(|l| **l != default_layout(key))
}

/// Interface `key`'s layout.
pub fn layout_for(bars: &Bars, key: &str) -> Layout {
    custom(bars, key).cloned().unwrap_or_else(|| default_layout(key))
}

/// The layouts as they travel (`GlobalSettingsMsg.separator_bars`), and back.
pub fn to_wire(bars: &Bars) -> BTreeMap<String, Vec<String>> {
    bars.iter().map(|(k, l)| (k.clone(), specs(l))).collect()
}

pub fn from_wire(wire: &BTreeMap<String, Vec<String>>) -> Bars {
    wire.iter().filter_map(|(k, l)| valid_key(k).then(|| Some((k.clone(), from_specs(k, l)?)))?).collect()
}

/// Give interface `key` this layout; the usual bar isn't kept.
pub fn set(bars: &mut Bars, key: &str, layout: Layout) {
    if layout == default_layout(key) {
        bars.remove(key);
    } else {
        bars.insert(key.to_string(), layout);
    }
}

/// What to send so that a server holding `saved` holds `bars`.
pub fn changes(saved: &Bars, bars: &Bars) -> Vec<(String, Layout)> {
    INTERFACES.iter().filter(|(k, _)| saved.get(*k) != bars.get(*k)).map(|(k, _)| (k.to_string(), layout_for(bars, k))).collect()
}

/// What an editor's chip reads for `item`.
pub fn chip_text(item: &BarItem) -> String {
    let Some(kind) = item.kind() else { return format!("{}?", item.id) };
    match kind.arg {
        Arg::None => kind.sample.to_string(),
        Arg::Stat => format!("{} 80/100", crate::stats::stat_label(&item.arg)),
        Arg::Menu => MENU_ITEMS.iter().find(|(a, _)| *a == item.arg).map_or(item.arg.as_str(), |(_, l)| l).to_string(),
        Arg::Action | Arg::Text => item.arg.clone(),
    }
}

/// An item the editor's list offers: what Add puts on the bar, and its row's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub item: BarItem,
    pub label: String,
    pub hint: &'static str,
}

/// The items that can be added to interface `key`'s bar: all it can show less those on it
/// (user request 2026-12-28). A vital, a menu button and an action button are listed one by
/// one, each gone while it is on the bar; a text, a spacer and a divider can be there many
/// times, so they stay.
pub fn available(key: &str, layout: &[BarItem], info: &EditorState) -> Vec<Offer> {
    let on_bar = |id: &str, arg: &str| layout.iter().any(|i| i.id == id && i.arg.eq_ignore_ascii_case(arg));
    let mut out = Vec::new();
    for kind in KINDS.iter().filter(|k| offered(k, key)) {
        let named = |l: &[String]| l.iter().map(|a| (a.clone(), a.clone())).collect();
        let args: Vec<(String, String)> = match kind.arg {
            Arg::None | Arg::Text => {
                if kind.many || !on_bar(kind.id, "") {
                    let arg = if kind.arg == Arg::Text { "Text" } else { "" };
                    out.push(Offer { item: BarItem::new(kind.id, arg), label: kind.label.to_string(), hint: kind.hint });
                }
                continue;
            }
            // With none sent yet, one to type another name over.
            Arg::Stat if info.stats.is_empty() => vec![("hp".to_string(), "HP".to_string())],
            Arg::Stat => info.stats.iter().map(|s| (s.clone(), crate::stats::stat_label(s))).collect(),
            Arg::Menu => info.menu.clone(),
            Arg::Action => named(&info.actions),
        };
        for (arg, label) in args {
            let item = BarItem::new(kind.id, &arg);
            if !on_bar(kind.id, &arg) && BarItem::parse(&item.spec()).is_some() {
                out.push(Offer { item, label: format!("{}: {label}", kind.label), hint: kind.hint });
            }
        }
    }
    out
}

/// What is typed for an argument, as an item can keep it.
pub fn clean_arg(typed: &str) -> String {
    typed.chars().filter(|c| !c.is_control()).take(MAX_ARG).collect()
}

/// What the editor says under a bar.
pub fn notes(layout: &[BarItem], info: &EditorState, clock_on: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    if layout.len() >= MAX_ITEMS {
        out.push("The bar is full.");
    }
    if info.tf_line {
        out.push("A TinyFugue script draws the separator bar now: it shows in place of this one.");
    }
    if layout.iter().any(|i| i.id == "clock") && !info.clock {
        out.push(if clock_on { "Save also turns on Show Clock (Settings > General)." } else { "The clock is hidden: Show Clock is Off in Settings > General." });
    }
    out
}

/// Whether the editor offers `kind` for interface `key`.
pub fn offered(kind: &Kind, key: &str) -> bool {
    match key {
        CONSOLE => kind.console,
        PHONE => true,
        _ => kind.gui,
    }
}

/// Whether the editor lets `item` be taken off interface `key`'s bar: outside the
/// console the menu is the way back to Settings.
pub fn removable(item: &BarItem, key: &str) -> bool {
    item.id != "menu" || key == CONSOLE
}

/// Where a chip dropped at (`x`, `y`) lands among the `chips` (left, top, right, bottom),
/// which may stand on several rows: before the first on the nearest row whose middle is to
/// its right.
pub fn drop_index(chips: &[(f32, f32, f32, f32)], x: f32, y: f32) -> usize {
    let off = |c: &(f32, f32, f32, f32)| (c.1 - y).max(y - c.3).max(0.0);
    let Some(nearest) = chips.iter().map(off).min_by(f32::total_cmp) else { return 0 };
    let row = |c: &(f32, f32, f32, f32)| off(c) <= nearest + 0.5;
    chips
        .iter()
        .position(|c| row(c) && x < (c.0 + c.2) / 2.0)
        .unwrap_or_else(|| chips.iter().rposition(row).map_or(0, |i| i + 1))
}

/// Where a chip dropped at (`x`, `y`) lands in `layout`: on the line whose box in `strips`
/// is nearest, among that line's `chips` (one box for each item, `ROW`'s unused).
pub fn drop_place(layout: &[BarItem], strips: &[(f32, f32, f32, f32)], chips: &[(f32, f32, f32, f32)], x: f32, y: f32) -> usize {
    let off = |s: &(f32, f32, f32, f32)| (s.1 - y).max(y - s.3).max(0.0);
    let near = lines(layout).into_iter().zip(strips).min_by(|a, b| off(a.1).total_cmp(&off(b.1)));
    near.map_or(0, |(line, _)| line.start + drop_index(chips.get(line).unwrap_or_default(), x, y))
}

/// Move item `from` to stand before the one now at `to`; where it ends up.
pub fn move_item(layout: &mut Layout, from: usize, to: usize) -> usize {
    let item = layout.remove(from);
    let at = if to > from { to - 1 } else { to }.min(layout.len());
    layout.insert(at, item);
    at
}

/// Every text item's text, in any layout.
pub fn texts(bars: &Bars) -> std::collections::BTreeSet<&str> {
    bars.values().flatten().filter(|i| i.id == "text" && !i.arg.is_empty()).map(|i| i.arg.as_str()).collect()
}

/// A text item as it reads now: its variables filled in and nothing run (`%{name}` and
/// `%name` alone: `$[...]` and `$(...)` stay as typed, since this is read several times a
/// second), without colour codes or control characters.
pub fn expand_text(engine: &crate::tf::TfEngine, text: &str) -> String {
    let filled = engine.substitute_vars(text);
    crate::util::strip_ansi_codes(&filled).chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

/// `2h14m`, `3d4h`, `12m`, `40s`: the two largest units.
pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d}d{h}h")
    } else if h > 0 {
        format!("{h}h{m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

pub fn uptime_text(secs: u64) -> String {
    format!("up {}", if secs < 60 { "<1m".to_string() } else { duration(secs) })
}

/// Nothing under a minute.
pub fn idle_text(secs: u64) -> Option<String> {
    (secs >= 60).then(|| format!("idle {}", duration(secs)))
}

/// The room and its exits: `The Tavern [n s e]`, a compass exit by its short name.
pub fn room_text(room: &crate::map::wire::MapRoomMsg) -> String {
    let name = room.name.trim();
    let exits: Vec<&str> = room.exits.iter().map(|e| e.dir.as_deref().unwrap_or(&e.cmd)).map(short_exit).collect();
    if exits.is_empty() { name.to_string() } else { format!("{name} [{}]", exits.join(" ")).trim().to_string() }
}

fn short_exit(dir: &str) -> &str {
    match dir {
        "north" => "n",
        "south" => "s",
        "east" => "e",
        "west" => "w",
        "northeast" => "ne",
        "northwest" => "nw",
        "southeast" => "se",
        "southwest" => "sw",
        "up" => "u",
        "down" => "d",
        other => other,
    }
}

/// What the editors need besides the themes (`ThemeEditorState.separator_bar`). Its being
/// there is also what tells them the server takes `UpdateSeparatorBar`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EditorState {
    #[serde(default)]
    pub bars: BTreeMap<String, Vec<String>>,
    /// `INTERFACES`, and each one's usual bar.
    #[serde(default)]
    pub interfaces: Vec<(String, String)>,
    #[serde(default)]
    pub usual: BTreeMap<String, Vec<String>>,
    /// `KINDS`, for the web page's editor.
    #[serde(default)]
    pub kinds: serde_json::Value,
    #[serde(default)]
    pub menu: Vec<(String, String)>,
    /// The user's actions, by name, and the stats the worlds have sent.
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default)]
    pub stats: Vec<String>,
    /// Show Clock isn't Off.
    #[serde(default)]
    pub clock: bool,
    /// A TF script draws the bar (`tf::status`): no layout shows until it stops.
    #[serde(default)]
    pub tf_line: bool,
}

impl EditorState {
    /// What is the same for every Clay; the App fills in the rest.
    pub fn catalogue() -> Self {
        EditorState {
            interfaces: INTERFACES.iter().map(|(k, l)| (k.to_string(), l.to_string())).collect(),
            usual: INTERFACES.iter().map(|(k, _)| (k.to_string(), specs(&default_layout(k)))).collect(),
            kinds: serde_json::to_value(KINDS).unwrap_or_default(),
            menu: MENU_ITEMS.iter().map(|(a, l)| (a.to_string(), l.to_string())).collect(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_round_trips_and_a_bad_one_is_refused() {
        let line = r#"["menu","vital:hp","text:HP: %{hp} [now]","spacer","divider","spacer","clock"]"#;
        let l = from_line("web", line).unwrap();
        assert_eq!(l[2], BarItem::new("text", "HP: %{hp} [now]"));
        assert_eq!(to_line(&l), line);
        for bad in ["", "menu", r#"["Menu"]"#, r#"[""]"#, r#"[":x"]"#, r#"["text:a\nb"]"#, r#"["text:a\u001b[31m"]"#, r#"[1]"#] {
            assert!(from_line("web", bad).is_none(), "{bad}");
        }
        let long = format!("text:{}", "é".repeat(MAX_ARG));
        assert!(from_specs("console", &[long.clone()]).is_some(), "counted in characters");
        assert!(from_specs("console", &[long + "x"]).is_none());
        assert!(from_specs("console", &["spacer"; MAX_ITEMS]).is_some());
        assert!(from_specs("console", &["spacer"; MAX_ITEMS + 1]).is_none());
    }

    #[test]
    fn the_menu_stays_and_single_items_stay_single() {
        let ids = |l: Layout| specs(&l).join(" ");
        assert_eq!(ids(from_specs(WEB, &["clock", "row", "world", "clock"]).unwrap()), "menu clock world");
        assert_eq!(ids(from_specs(PHONE, &["clock", "row", "world", "row"]).unwrap()), "clock row menu world");
        assert_eq!(ids(from_specs(PHONE, &["world"]).unwrap()), "world row menu", "two lines, always");
        assert_eq!(ids(from_specs(PHONE, &["menu", "row"]).unwrap()), "menu row", "the menu may be on either");
        assert_eq!(ids(from_specs("console", &["clock"]).unwrap()), "clock", "a console has no menu button");
        assert_eq!(ids(from_specs("console", &["spacer", "newer_thing:x", "spacer"]).unwrap()), "spacer newer_thing:x spacer");
    }

    #[test]
    fn each_interface_has_its_own_bar() {
        let mut bars = Bars::new();
        set(&mut bars, GUI, from_specs(GUI, &["menu", "clock"]).unwrap());
        set(&mut bars, CONSOLE, default_layout(CONSOLE));
        assert_eq!(bars.keys().collect::<Vec<_>>(), [GUI], "a usual bar isn't kept");
        assert_eq!(specs(&layout_for(&bars, GUI)), ["menu", "clock"]);
        assert_eq!(custom(&bars, WEB), None);
        assert_eq!(layout_for(&bars, PHONE), default_layout(PHONE));
        assert_eq!(from_wire(&to_wire(&bars)), bars);
        assert!(from_wire(&BTreeMap::from([("native-linux".to_string(), vec!["menu".to_string()])])).is_empty());
        set(&mut bars, GUI, default_layout(GUI));
        assert!(bars.is_empty());
    }

    #[test]
    fn every_default_item_is_a_kind_its_interface_draws() {
        for (key, _) in INTERFACES {
            let usual = default_layout(key);
            for item in usual.iter().filter(|i| i.id != ROW) {
                assert!(KINDS.iter().any(|k| k.id == item.id && offered(k, key)), "{key} {}", item.id);
            }
            assert_eq!(from_specs(key, &specs(&usual)).unwrap(), usual, "{key}");
        }
        assert!(KINDS.iter().all(|k| BarItem::parse(k.id).is_some()));
    }

    #[test]
    fn a_chip_lands_where_it_is_dropped() {
        // Two rows: three chips, then two.
        let chips = [(0.0, 0.0, 40.0, 20.0), (44.0, 0.0, 84.0, 20.0), (88.0, 0.0, 128.0, 20.0), (0.0, 24.0, 40.0, 44.0), (44.0, 24.0, 84.0, 44.0)];
        assert_eq!(drop_index(&chips, -5.0, 10.0), 0);
        assert_eq!(drop_index(&chips, 50.0, 10.0), 1);
        assert_eq!(drop_index(&chips, 70.0, 10.0), 2);
        assert_eq!(drop_index(&chips, 300.0, 5.0), 3, "past the first row's end");
        assert_eq!(drop_index(&chips, 5.0, 60.0), 3, "under the second row");
        assert_eq!(drop_index(&chips, 300.0, 40.0), 5);
        assert_eq!(drop_index(&[], 3.0, 3.0), 0);
        let mut l: Layout = ["menu", "world", "clock"].iter().map(|s| BarItem::new(s, "")).collect();
        assert_eq!(move_item(&mut l, 0, 3), 2);
        assert_eq!(specs(&l), ["world", "clock", "menu"]);
        assert_eq!(move_item(&mut l, 2, 1), 1);
        assert_eq!(move_item(&mut l, 1, 1), 1);
        assert_eq!(specs(&l), ["world", "menu", "clock"]);
    }

    #[test]
    fn a_chip_lands_on_either_line_of_a_phones_bar() {
        let l = from_specs(PHONE, &["world", "clock", "row", "menu"]).unwrap();
        assert_eq!(lines(&l), [0..2, 3..4]);
        let strips = [(0.0, 0.0, 200.0, 30.0), (0.0, 40.0, 200.0, 70.0)];
        let none = (0.0, 0.0, 0.0, 0.0);
        let chips = [(5.0, 5.0, 45.0, 25.0), (50.0, 5.0, 90.0, 25.0), none, (5.0, 45.0, 45.0, 65.0)];
        let at = |x, y| drop_place(&l, &strips, &chips, x, y);
        assert_eq!([at(0.0, 10.0), at(60.0, 10.0), at(190.0, 33.0)], [0, 1, 2]);
        assert_eq!([at(0.0, 50.0), at(190.0, 50.0)], [3, 4]);
        let mut moved = l.clone();
        assert_eq!(move_item(&mut moved, 1, at(0.0, 50.0)), 2);
        assert_eq!(specs(&moved), ["world", "row", "clock", "menu"]);
        let mut back = moved.clone();
        move_item(&mut back, 3, 1);
        assert_eq!(specs(&back), ["world", "menu", "row", "clock"]);
        // A line with nothing on it takes a chip all the same.
        let bare = from_specs(PHONE, &["menu", "row"]).unwrap();
        assert_eq!(drop_place(&bare, &strips, &[chips[0], none], 100.0, 50.0), 2);
        assert_eq!(drop_place(&l[..2], &strips[..1], &chips[..2], 190.0, 10.0), 2);
    }

    #[test]
    fn changes_bring_a_server_to_the_edited_bars() {
        let bars = |of: &[(&str, &[&str])]| -> Bars { of.iter().map(|(k, l)| (k.to_string(), from_specs(k, l).unwrap())).collect() };
        let states = [bars(&[]), bars(&[(GUI, &["menu", "clock"])]), bars(&[(PHONE, &["menu"]), (CONSOLE, &[])]), bars(&[(GUI, &["menu"]), (WEB, &["menu", "text:x"])])];
        for (i, saved) in states.iter().enumerate() {
            for (j, bars) in states.iter().enumerate() {
                let mut server = saved.clone();
                let sent = changes(saved, bars);
                assert_eq!(sent.is_empty(), i == j);
                for (key, layout) in sent {
                    set(&mut server, &key, layout);
                }
                assert_eq!(&server, bars, "{i} to {j}");
            }
        }
    }

    #[test]
    fn the_list_offers_what_is_not_on_the_bar() {
        let info = EditorState { stats: vec!["hp".into(), "mana".into()], actions: vec!["heal".into()], ..EditorState::catalogue() };
        let listed = |key: &str, l: &[BarItem]| available(key, l, &info).into_iter().map(|o| o.item.spec()).collect::<Vec<_>>();
        let has = |l: &[String], s: &str| l.iter().any(|i| i == s);
        let mut bar = default_layout(GUI);
        let before = listed(GUI, &bar);
        for (key, _) in INTERFACES {
            let usual = default_layout(key);
            assert!(!listed(key, &usual).iter().any(|s| s != "spacer" && usual.iter().any(|i| i.spec() == *s)), "{key}");
        }
        for s in ["room", "vital:hp", "vital:mana", "button:filter", "action:heal", "text:Text", "spacer", "divider"] {
            assert!(has(&before, s), "{s}");
        }
        assert!(!has(&before, "pgup") && !has(&listed(CONSOLE, &[]), "menu") && has(&listed(PHONE, &[]), "pgup"));
        for s in ["room", "vital:HP", "action:heal"] {
            bar.push(BarItem::parse(s).unwrap());
        }
        let after = listed(GUI, &bar);
        assert!(!["room", "vital:hp", "action:heal"].iter().any(|s| has(&after, s)) && has(&after, "vital:mana"));
        // Taken off, it is offered again, in its old place.
        bar.truncate(DEFAULT_GUI.len());
        assert_eq!(listed(GUI, &bar), before);
        bar.extend(["text:Text", "spacer", "divider"].map(|s| BarItem::parse(s).unwrap()));
        assert_eq!(listed(GUI, &bar), before, "these can be there many times");
        let label = |spec: &str| available(GUI, &[], &info).into_iter().find(|o| o.item.spec() == spec).unwrap().label;
        assert_eq!([label("room"), label("vital:mana"), label("button:filter")], ["Room", "Vital: Mana", "Menu Button: Find"]);
        assert!(available(GUI, &[], &EditorState::default()).iter().any(|o| o.item.spec() == "vital:hp"), "to type a name over");
        assert_eq!(clean_arg(&format!("a\tb{}", "x".repeat(200))).chars().count(), MAX_ARG);
        assert_eq!(chip_text(&BarItem::new("vital", "mana")), "Mana 80/100");
        assert_eq!(chip_text(&BarItem::new("button", "filter")), "Find");
        assert_eq!(chip_text(&BarItem::new("later", "x")), "later?");
    }

    #[test]
    fn times_and_rooms_read_short() {
        assert_eq!([0, 59, 60, 3599, 3600, 8040, 86400 * 3 + 7200].map(uptime_text), ["up <1m", "up <1m", "up 1m", "up 59m", "up 1h00m", "up 2h14m", "up 3d2h"]);
        assert_eq!(idle_text(59), None);
        assert_eq!(idle_text(200).unwrap(), "idle 3m");
        let exit = |cmd: &str, dir: Option<&str>| crate::map::wire::MapExitMsg { cmd: cmd.into(), dir: dir.map(Into::into), to: None, kind: 0 };
        let mut room = crate::map::wire::MapRoomMsg { id: "1".into(), name: "The Tavern".into(), x: 0, y: 0, z: 0, env: String::new(), exits: vec![] };
        assert_eq!(room_text(&room), "The Tavern");
        room.exits = vec![exit("north", Some("north")), exit("enter gate", None), exit("se", Some("southeast"))];
        assert_eq!(room_text(&room), "The Tavern [n enter gate se]");
    }

    #[test]
    fn a_text_reads_variables_and_runs_nothing() {
        let mut e = crate::tf::TfEngine::new();
        e.set_global("hp", crate::tf::TfValue::String("8\x1b[31m0\x07".into()));
        assert_eq!(expand_text(&e, "HP %{hp} of %hp"), "HP 80 of 80");
        assert_eq!(expand_text(&e, "%{none-?}"), "?");
        for same in ["$[1+1]", "$(/set hp=0)", "/quit"] {
            assert_eq!(expand_text(&e, same), same);
        }
        assert_eq!(expand_text(&e, "%{hp}"), "80", "nothing ran");
    }
}
