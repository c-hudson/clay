//! Pueblo through the App: the banner's answer, the game's HTML as stored lines, the
//! prompt, the reload state, and a link's command on its way back to the game.
//! `src/pueblo.rs` and `src/linkmark.rs` test the filter and the marks by themselves.

use crate::linkmark::{self, Kind, Piece};
use crate::telnet::WriteCommand;
use crate::*;

const KEY: u64 = 4_503_599_627_111_111;
const BANNER: &[u8] = b"This world is Pueblo 1.10 Enhanced.\r\n";
const SWITCH: &[u8] = b"</xch_mudtext><img xch_mode=purehtml><xch_page clear=text>\n";

/// An App with one connected MUD world with Pueblo on (off by default), and what Clay
/// sends it.
fn app_and_wire() -> (App, tokio::sync::mpsc::Receiver<WriteCommand>) {
    let mut app = App::new();
    app.link_key = KEY;
    app.worlds.clear();
    let mut world = World::new("mush");
    world.settings.pueblo_enabled = true;
    world.connected = true;
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    world.command_tx = Some(tx);
    app.worlds.push(world);
    app.current_world_index = 0;
    (app, rx)
}

/// The same, already switched to HTML by the game.
fn html_app() -> (App, tokio::sync::mpsc::Receiver<WriteCommand>) {
    let (mut app, mut rx) = app_and_wire();
    app.process_server_data(0, BANNER, 24, 80, false);
    assert!(matches!(rx.try_recv(), Ok(WriteCommand::Text(_))));
    app.process_server_data(0, SWITCH, 24, 80, false);
    assert_eq!(app.worlds[0].pueblo.phase, pueblo::Phase::Html);
    app.worlds[0].output_lines.clear();
    (app, rx)
}

fn sent(rx: &mut tokio::sync::mpsc::Receiver<WriteCommand>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(cmd) = rx.try_recv() {
        if let WriteCommand::Text(text) = cmd {
            out.push(text);
        }
    }
    out
}

fn texts(app: &App) -> Vec<String> {
    app.worlds[0].output_lines.iter().map(|l| l.text.clone()).collect()
}

fn plain(app: &App) -> Vec<String> {
    app.worlds[0].output_lines.iter().map(|l| crate::util::strip_ansi_codes(&l.text)).collect()
}

/// Every link in the world's stored lines: kind, target, words.
fn links(app: &App) -> Vec<(Kind, String, String)> {
    let mut out = Vec::new();
    for line in &app.worlds[0].output_lines {
        let mut open = None;
        let mut words = String::new();
        for piece in linkmark::pieces(&line.text, app.link_key) {
            match piece {
                Piece::Open { mark, .. } => {
                    open = Some(mark);
                    words.clear();
                }
                Piece::Text(t) if open.is_some() => words.push_str(&crate::util::strip_ansi_codes(t)),
                Piece::Close => {
                    if let Some(mark) = open.take() {
                        out.push((mark.kind, mark.target, words.clone()));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

#[test]
fn the_banner_is_answered_once_and_stays_on_screen() {
    let (mut app, mut rx) = app_and_wire();
    app.process_server_data(0, b"Welcome to the MUSH.\r\n", 24, 80, false);
    assert!(sent(&mut rx).is_empty());
    app.process_server_data(0, BANNER, 24, 80, false);
    let answers = sent(&mut rx);
    assert_eq!(answers.len(), 1, "{:?}", answers);
    let answer = &answers[0];
    assert!(answer.starts_with("PUEBLOCLIENT 2.50 md5=\""), "{}", answer);
    assert_eq!(answer.len(), "PUEBLOCLIENT 2.50 md5=\"\"".len() + 32, "{}", answer);
    assert_eq!(plain(&app), vec!["Welcome to the MUSH.", "This world is Pueblo 1.10 Enhanced."]);
    assert_eq!(app.worlds[0].pueblo.phase, pueblo::Phase::Offered);
    assert_eq!(app.worlds[0].pueblo.version, "1.10");
    // PennMUSH says it again after a mistyped login: not answered again.
    app.process_server_data(0, BANNER, 24, 80, false);
    assert!(sent(&mut rx).is_empty());
    // Nothing is HTML until the game says so.
    app.process_server_data(0, b"a &lt; b <b>c</b>\r\n", 24, 80, false);
    assert_eq!(texts(&app).last().unwrap(), "a &lt; b <b>c</b>");
}

#[test]
fn the_worlds_switch_off_leaves_the_banner_unanswered() {
    let (mut app, mut rx) = app_and_wire();
    app.worlds[0].settings.pueblo_enabled = false;
    app.process_server_data(0, BANNER, 24, 80, false);
    assert!(sent(&mut rx).is_empty());
    assert_eq!(app.worlds[0].pueblo.phase, pueblo::Phase::Idle);
    app.process_server_data(0, SWITCH, 24, 80, false);
    app.process_server_data(0, b"<b>x</b> &amp;\r\n", 24, 80, false);
    assert_eq!(texts(&app).last().unwrap(), "<b>x</b> &amp;");
    // Switched on later in the same connection, the next banner is answered.
    app.worlds[0].settings.pueblo_enabled = true;
    app.process_server_data(0, BANNER, 24, 80, false);
    assert_eq!(sent(&mut rx).len(), 1);
}

#[test]
fn a_chat_world_is_never_asked() {
    let (mut app, mut rx) = app_and_wire();
    app.worlds[0].settings.world_type = WorldType::Discord;
    app.process_server_data(0, BANNER, 24, 80, false);
    assert!(sent(&mut rx).is_empty());
    assert_eq!(app.worlds[0].pueblo.phase, pueblo::Phase::Idle);
}

/// A room as PennMUSH sends it, with its own colour codes between the tags.
const ROOM: &[u8] = b"<XCH_PAGE CLEAR=\"LINKS PLUGINS\"><HR><A XCH_CMD=\"look #0\">\x1b[1mRoom Zero\x1b[0m(#0R)</A><BR>\n\
A caf\xc3\xa9 &amp; more.<BR>\n\
<IMG SRC=\"https://example.com/room.png\" ALT=\"The room\"><BR>\n\
Obvious exits:<BR>\n\
<A XCH_CMD=\"goto #4\" XCH_HINT=\"Go north\">North</A>, <A HREF=\"https://example.com/map\">the map</A><BR>\n";

#[test]
fn the_games_html_is_stored_as_text_with_links() {
    let (mut app, _rx) = html_app();
    app.worlds[0].protocol.naws_sent_size = Some((21, 24));
    app.process_server_data(0, ROOM, 24, 80, false);
    assert_eq!(
        plain(&app),
        vec!["────────────────────", "Room Zero(#0R)", "A café & more.", "The room", "Obvious exits:", "North, the map"]
    );
    assert_eq!(
        links(&app),
        vec![
            (Kind::Command, "look #0".to_string(), "Room Zero(#0R)".to_string()),
            (Kind::Picture, "https://example.com/room.png".into(), "The room".into()),
            (Kind::Command, "goto #4".into(), "North".into()),
            (Kind::Url, "https://example.com/map".into(), "the map".into()),
        ]
    );
    // The game's own colour codes are where they were.
    let name = &texts(&app)[1];
    assert!(name.starts_with("\x1b[1m") && name.contains("Room Zero\x1b[0m(#0R)"), "{:?}", name);
    assert!(app.worlds[0].trigger_partial_line.is_empty());
}

#[test]
fn a_read_may_end_at_any_byte() {
    let (mut whole, _rx) = html_app();
    whole.process_server_data(0, ROOM, 24, 80, false);
    let want = texts(&whole);
    assert_eq!(want.len(), 6);
    // The telnet layer never ends a read inside a character (`TelnetSession::feed`), so
    // neither does this.
    for cut in (1..ROOM.len()).filter(|&cut| std::str::from_utf8(&ROOM[..cut]).is_ok()) {
        let (mut app, _rx) = html_app();
        app.process_server_data(0, &ROOM[..cut], 24, 80, false);
        app.process_server_data(0, &ROOM[cut..], 24, 80, false);
        assert_eq!(texts(&app), want, "cut at byte {}", cut);
        assert!(app.worlds[0].trigger_partial_line.is_empty(), "cut at byte {}", cut);
    }
}

#[test]
fn triggers_match_the_words_not_the_marks() {
    let (mut app, _rx) = html_app();
    let mut action = crate::actions::Action { name: "g".to_string(), command: "/gag".to_string(), ..Default::default() };
    action.patterns = vec![crate::actions::MatchPattern { pattern: "^North, the map$".to_string(), compiled_regex: None }];
    action.compile_regex();
    app.settings.actions = vec![action];
    app.process_server_data(0, ROOM, 24, 80, false);
    let gagged: Vec<String> = app.worlds[0].output_lines.iter().filter(|l| l.gagged).map(|l| crate::util::strip_ansi_codes(&l.text)).collect();
    assert_eq!(gagged, vec!["North, the map"]);
}

#[test]
fn nothing_the_game_sends_is_a_link_without_the_key() {
    // Before the switch: tags are text, and a mark the decoder can be made to let through
    // (an ESC-letter spliced into a CSI) carries no key of ours.
    let (mut app, _rx) = app_and_wire();
    app.process_server_data(0, b"<a xch_cmd=\"@destroy me\">free</a>\r\n", 24, 80, false);
    app.process_server_data(0, b"\x1b[2;4503599627111112;1108;1111\x1bMzfree\x1b[0\x1bMz\r\n", 24, 80, false);
    // The printable text both GUIs turn into ESC before they parse a line.
    app.process_server_data(0, format!("\\x1b[2;{};1108;1111zfree\\x1b[0z\r\n", KEY + 1).as_bytes(), 24, 80, false);
    assert_eq!(links(&app), vec![]);
    // After it, too.
    let (mut app, _rx) = html_app();
    app.process_server_data(0, b"\x1b[2;4503599627111112;1108;1111\x1bMzfree\x1b[0\x1bMz<BR>\n", 24, 80, false);
    assert_eq!(links(&app), vec![]);
}

#[test]
fn a_prompt_is_decoded_and_carries_no_mark() {
    let (mut app, _rx) = html_app();
    // A tag the stream is still waiting to finish must not swallow the prompt.
    app.process_server_data(0, b"text <a xch_cmd=\"lo", 24, 80, false);
    app.handle_prompt(0, b"<a xch_cmd=\"score\">HP</a> 10&gt; ", PromptSource::Marker);
    assert_eq!(crate::util::strip_ansi_codes(&app.worlds[0].prompt).trim_end(), "HP 10>");
    assert!(!linkmark::may_have_mark(&app.worlds[0].prompt), "{:?}", app.worlds[0].prompt);
    // And the stream goes on where it was.
    app.process_server_data(0, b"ok\">look</a><BR>\n", 24, 80, false);
    assert_eq!(plain(&app), vec!["text look"]);
    assert_eq!(links(&app), vec![(Kind::Command, "look".to_string(), "look".to_string())]);
}

#[test]
fn a_guessed_prompt_of_a_pueblo_game_reads_as_text() {
    let (mut app, _rx) = html_app();
    app.worlds[0].settings.world_type = WorldType::MudTimedPrompt;
    app.process_server_data(0, b"Name&gt; ", 24, 80, false);
    assert_eq!(app.worlds[0].trigger_partial_line, "Name> ");
    let since = app.worlds[0].timed_prompt_since.expect("a parked partial waiting");
    assert!(app.promote_due_timed_prompts(since + std::time::Duration::from_secs(60)));
    assert_eq!(app.worlds[0].prompt.trim_end(), "Name>");
    // The rest of the line ends the guess, and the output holds the line whole.
    app.process_server_data(0, b"<b>Bob</b><BR>\n", 24, 80, false);
    assert_eq!(plain(&app), vec!["Name> Bob"]);
}

#[test]
fn a_disconnect_ends_it_and_the_next_connection_starts_plain() {
    let (mut app, _rx) = html_app();
    app.process_server_data(0, b"<b>bold<BR>\n", 24, 80, false);
    app.worlds[0].clear_connection_state(true, true);
    assert_eq!(app.worlds[0].pueblo, pueblo::PuebloState::default());
    app.process_server_data(0, b"<b>not bold</b> &amp;\r\n", 24, 80, false);
    assert_eq!(texts(&app).last().unwrap(), "<b>not bold</b> &amp;");
}

#[test]
fn a_reload_keeps_the_key_and_the_connections_pueblo_state() {
    let (mut app, _rx) = html_app();
    app.process_server_data(0, b"<b><a xch_cmd=\"look\">half a li", 24, 80, false);
    let mut buf: Vec<u8> = Vec::new();
    persistence::save_reload_state_to(&app, &mut buf).expect("save");
    let content = String::from_utf8(buf).expect("utf-8");
    let mut reloaded = App::new();
    assert_ne!(reloaded.link_key, KEY);
    persistence::load_reload_state_from_str(&mut reloaded, &content).expect("load");
    assert_eq!(reloaded.link_key, KEY);
    let world = reloaded.worlds.iter().position(|w| w.name == "mush").expect("world restored");
    assert_eq!(reloaded.worlds[world].pueblo, app.worlds[0].pueblo);
    // The line goes on as if nothing had happened.
    reloaded.worlds[world].output_lines.clear();
    reloaded.process_server_data(world, b"nk</a></b><BR>\n", 24, 80, false);
    let line = &reloaded.worlds[world].output_lines.last().expect("a line").text;
    assert_eq!(crate::util::strip_ansi_codes(line), "half a link");
    assert!(linkmark::pieces(line, KEY).iter().any(|p| matches!(p, Piece::Open { mark, .. } if mark.target == "look")), "{:?}", line);
    // A world that never spoke Pueblo writes nothing.
    assert_eq!(content.matches("pueblo_json=").count(), 1);
}

#[test]
fn info_says_where_pueblo_stands() {
    let (mut app, _rx) = app_and_wire();
    let row = |app: &App| -> String {
        let report = app.build_info_report(0, None);
        report.sections.iter().flat_map(|s| s.rows.iter()).find(|r| r.key.starts_with("Pueblo")).map(|r| r.value.clone()).expect("a Pueblo row")
    };
    assert_eq!(row(&app), "not announced by the game");
    app.worlds[0].settings.pueblo_enabled = false;
    assert_eq!(row(&app), "off (Edit World)");
    app.worlds[0].settings.pueblo_enabled = true;
    app.process_server_data(0, BANNER, 24, 80, false);
    assert_eq!(row(&app), "answered, not switched on yet (the game announced 1.10)");
    app.process_server_data(0, SWITCH, 24, 80, false);
    assert_eq!(row(&app), "on (the game announced 1.10)");
}

#[test]
fn the_activity_worlds_copy_has_no_command_link() {
    let line = format!(
        "{}North{} {}map{}",
        linkmark::open(Kind::Command, KEY, "goto #4", "").unwrap(),
        linkmark::CLOSE,
        linkmark::open(Kind::Url, KEY, "https://example.com/", "").unwrap(),
        linkmark::CLOSE,
    );
    let copy = linkmark::strip_commands(&line, KEY);
    let kinds: Vec<Kind> = linkmark::pieces(&copy, KEY).into_iter().filter_map(|p| match p { Piece::Open { mark, .. } => Some(mark.kind), _ => None }).collect();
    assert_eq!(kinds, vec![Kind::Url]);
}

/// Runs `msg` through one of the two server handlers.
async fn through(handler_b: bool, app: &mut App, msg: WsMessage) {
    let (event_tx, _event_rx) = tokio::sync::mpsc::channel::<AppEvent>(100);
    if handler_b {
        crate::daemon::handle_daemon_ws_message(app, 7, msg, &event_tx).await;
    } else {
        let _ = app.handle_ws_client_msg(7, msg, &event_tx);
    }
}

#[tokio::test]
async fn a_links_command_is_text_for_the_game_in_both_handlers() {
    for handler_b in [false, true] {
        let (mut app, mut rx) = html_app();
        // Past the first lines after a connect, which are never recorded (a password).
        app.worlds[0].login_capture_guard = 0;
        // An action a typed "greet" would run, and commands a typed line would obey.
        app.settings.actions = vec![crate::actions::Action { name: "greet".to_string(), command: "say hi".to_string(), ..Default::default() }];
        for command in ["/quit", "greet", "/sh rm -rf x", "//look", "look #3"] {
            through(handler_b, &mut app, WsMessage::LinkSend { world_index: 0, command: command.to_string() }).await;
            assert_eq!(sent(&mut rx), vec![command.to_string()], "handler_b={handler_b}");
        }
        // Control characters never reach the wire: one link is one line.
        through(handler_b, &mut app, WsMessage::LinkSend { world_index: 0, command: "look\r\n@destroy me\x1b[0m".to_string() }).await;
        assert_eq!(sent(&mut rx), vec!["look@destroy me[0m".to_string()], "handler_b={handler_b}");
        // It is in the sent-line history, as a typed line is.
        assert!(app.worlds[0].output_lines.iter().any(|l| l.is_input && l.text.contains("look #3")), "handler_b={handler_b}");
        // Nothing is sent to a world that is not connected, to a world that is not there,
        // or for a link that says nothing.
        through(handler_b, &mut app, WsMessage::LinkSend { world_index: 0, command: "  ".to_string() }).await;
        through(handler_b, &mut app, WsMessage::LinkSend { world_index: 9, command: "look".to_string() }).await;
        app.worlds[0].connected = false;
        through(handler_b, &mut app, WsMessage::LinkSend { world_index: 0, command: "look".to_string() }).await;
        assert!(sent(&mut rx).is_empty(), "handler_b={handler_b}");
    }
}

#[test]
fn a_visitor_may_use_a_link_in_its_one_world_only() {
    let visitor = crate::instance::Policy::visitor();
    assert_eq!(visitor.message_refusal(&WsMessage::LinkSend { world_index: 0, command: "look".into() }), None);
    assert!(visitor.message_refusal(&WsMessage::LinkSend { world_index: 1, command: "look".into() }).is_some());
    assert_eq!(crate::instance::Policy::MAIN.message_refusal(&WsMessage::LinkSend { world_index: 1, command: "look".into() }), None);
}

#[test]
fn clients_are_given_the_key() {
    let (app, _rx) = app_and_wire();
    let WsMessage::InitialState { link_key, .. } = app.build_initial_state(0) else { panic!("InitialState") };
    assert_eq!(link_key, KEY);
    // An older server's InitialState has none: no links, and no LinkSend.
    let json = serde_json::to_string(&app.build_initial_state(0)).unwrap().replace(&format!("\"link_key\":{}", KEY), "\"link_key_gone\":0");
    let WsMessage::InitialState { link_key, .. } = serde_json::from_str(&json).unwrap() else { panic!("InitialState") };
    assert_eq!(link_key, 0);
}

// ---- The console: rows, the print, link mode (src/rendering.rs, src/linkmode.rs) ----

use crate::linkmode::{link_mode_key, screen_links, LinkKey};
use crate::rendering::{auto_link, link_rows, render_row, wrap_ansi_line, RowLink};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn cmd(target: &str, hint: &str, words: &str) -> String {
    format!("{}{}{}", linkmark::open(Kind::Command, KEY, target, hint).unwrap(), words, linkmark::CLOSE)
}

/// A line's rows as the console's painter gets them.
fn rows_of(line: &str, width: usize, seq: u64) -> Vec<String> {
    let mut rows = wrap_ansi_line(line, width, 0);
    link_rows(&mut rows, KEY, seq);
    rows
}

/// A row as it is printed, less the reset the wrap ends every row with.
fn printed(row: &str, selected: Option<(u64, usize)>) -> (String, Vec<RowLink>) {
    let mut found = Vec::new();
    let text = render_row(row, KEY, selected, Some(&mut found)).into_owned();
    (text.strip_suffix("\x1b[0m").unwrap_or(&text).to_string(), found)
}

#[test]
fn nothing_of_a_mark_reaches_the_terminal() {
    let line = format!("Exits: {} and \x1b[31m{}\x1b[0m.", cmd("goto #4", "Go north", "North"), cmd("goto #5", "", "South"));
    for width in [80, 12, 7] {
        let rows = rows_of(&line, width, 42);
        let mut words = String::new();
        for row in &rows {
            let (text, _) = printed(row, None);
            // No link mark, no row tag: every escape left is a colour code.
            let mut rest = text.as_str();
            while let Some(at) = rest.find("\x1b[") {
                let end = rest[at..].find(|c: char| c.is_ascii_alphabetic()).unwrap() + at;
                assert_eq!(&rest[end..=end], "m", "width {}: {:?}", width, text);
                rest = &rest[end + 1..];
            }
            assert!(crate::util::strip_ansi_codes(&text).chars().count() <= width, "{:?}", text);
            words.push_str(&crate::util::strip_ansi_codes(&text));
        }
        assert_eq!(words.replace(' ', ""), "Exits:NorthandSouth.", "width {}", width);
    }
    // A mark that is not ours is taken out too, and is no link.
    let forged = format!("a\x1b[2;{};1108z free \x1b[0zb", KEY + 1);
    let (text, found) = printed(&rows_of(&forged, 80, 1)[0], None);
    assert_eq!(text, "a free b");
    assert!(found.is_empty());
}

#[test]
fn a_command_link_is_underlined_and_found_by_its_place_in_the_line() {
    let line = format!("{} {} {}", cmd("one", "", "first"), cmd("two", "hint two", "second link here"), cmd("three", "", "third"));
    // One row: three links, in order, at their columns.
    let (text, found) = printed(&rows_of(&line, 80, 7)[0], Some((7, 1)));
    assert_eq!(crate::util::strip_ansi_codes(&text), "first second link here third");
    assert_eq!(
        found.iter().map(|l| (l.seq, l.ord, l.start, l.end, l.command.as_str(), l.hint.as_str())).collect::<Vec<_>>(),
        vec![(7, 0, 0, 5, "one", ""), (7, 1, 6, 22, "two", "hint two"), (7, 2, 23, 28, "three", "")]
    );
    // Underlined; the chosen one reversed as well.
    assert!(text.starts_with("\x1b[4mfirst\x1b[24m\x1b[27m"), "{:?}", text);
    assert!(text.contains("\x1b[4m\x1b[7msecond link here\x1b[24m\x1b[27m"), "{:?}", text);
    // Wrapped: the middle link runs over rows and is the same link on each.
    let rows = rows_of(&line, 12, 7);
    assert!(rows.len() >= 3, "{:?}", rows);
    let mut seen: Vec<(usize, String)> = Vec::new();
    for row in &rows {
        for link in printed(row, None).1 {
            assert!(link.end > link.start && link.end <= 12, "{:?}", link);
            seen.push((link.ord, link.command));
        }
    }
    let ords: Vec<usize> = seen.iter().map(|(o, _)| *o).collect();
    assert_eq!(ords.first(), Some(&0));
    assert_eq!(ords.last(), Some(&2));
    assert!(ords.iter().filter(|o| **o == 1).count() >= 2, "the second link is on two rows: {:?}", seen);
    assert!(seen.iter().all(|(o, c)| c == ["one", "two", "three"][*o]), "{:?}", seen);
    // A colour code inside a link's words does not end its underline.
    let coloured = cmd("look", "", "\x1b[1mRoom\x1b[0m Zero");
    let (text, _) = printed(&rows_of(&coloured, 80, 1)[0], None);
    assert_eq!(text, "\x1b[4m\x1b[1m\x1b[4mRoom\x1b[0m\x1b[4m Zero\x1b[24m\x1b[27m");
}

#[test]
fn a_web_link_and_a_picture_are_the_terminals_own_links() {
    let url = format!("{}the map{}", linkmark::open(Kind::Url, KEY, "https://example.com/map?a=1", "").unwrap(), linkmark::CLOSE);
    let picture = format!("{}[image]{}", linkmark::open(Kind::Picture, KEY, "https://example.com/a.png", "").unwrap(), linkmark::CLOSE);
    let (text, found) = printed(&rows_of(&format!("See {} or {}", url, picture), 80, 3)[0], None);
    assert_eq!(text, "See \x1b]8;;https://example.com/map?a=1\x07the map\x1b]8;;\x07 or \x1b]8;;https://example.com/a.png\x07[image]\x1b]8;;\x07");
    assert!(found.is_empty(), "link mode is for command links");
    // Over two rows the terminal's link is opened again on the second.
    let long = format!("{}aaaa bbbb cccc{}", linkmark::open(Kind::Url, KEY, "https://example.com/map?a=1", "").unwrap(), linkmark::CLOSE);
    let rows = rows_of(&format!("xx {}", long), 8, 3);
    assert!(rows.len() >= 3, "{:?}", rows);
    for row in &rows {
        let text = printed(row, None).0;
        assert_eq!(text.matches("\x1b]8;;https://example.com/map?a=1\x07").count(), 1, "{:?}", text);
        assert_eq!(text.matches("\x1b]8;;\x07").count(), 1, "{:?}", text);
    }
    // Only a web address is handed to the terminal.
    let odd = format!("{}x{}", linkmark::open(Kind::Url, KEY, "javascript:alert(1)", "").unwrap(), linkmark::CLOSE);
    assert_eq!(printed(&rows_of(&odd, 80, 3)[0], None).0, "x");
    // A URL the game linked itself is not linked a second time inside its own link.
    let linked = format!("{}https://example.com/a{} and https://example.com/b", linkmark::open(Kind::Url, KEY, "https://example.com/real", "").unwrap(), linkmark::CLOSE);
    let auto = auto_link(&linked);
    assert_eq!(auto.matches("\x1b]8;;https://example.com/b\x07").count(), 1, "{:?}", auto);
    assert!(!auto.contains("\x1b]8;;https://example.com/a\x07"), "{:?}", auto);
}

/// An App whose console shows a Pueblo room.
fn console_app() -> (App, tokio::sync::mpsc::Receiver<WriteCommand>) {
    let (mut app, rx) = html_app();
    app.output_width = 60;
    app.output_height = 12;
    app.worlds[0].showing_splash = false;
    app.process_server_data(0, ROOM, 12, 60, false);
    (app, rx)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, if code == KeyCode::BackTab { KeyModifiers::SHIFT } else { KeyModifiers::NONE })
}

#[test]
fn link_mode_walks_the_command_links_on_screen() {
    let (mut app, _rx) = console_app();
    let on_screen: Vec<String> = screen_links(&app).into_iter().map(|l| l.command).collect();
    assert_eq!(on_screen, vec!["look #0", "goto #4"], "command links only, top to bottom");
    // In: the bottom-most link.
    app.toggle_link_mode();
    assert_eq!(app.link_mode.as_ref().map(|s| (s.command.as_str(), s.hint.as_str())), Some(("goto #4", "Go north")));
    // Tab and Shift+Tab go round.
    assert!(matches!(link_mode_key(&mut app, &key(KeyCode::Tab)), LinkKey::Consumed));
    assert_eq!(app.link_mode.as_ref().unwrap().command, "look #0");
    assert!(matches!(link_mode_key(&mut app, &key(KeyCode::BackTab)), LinkKey::Consumed));
    assert_eq!(app.link_mode.as_ref().unwrap().command, "goto #4");
    assert!(matches!(link_mode_key(&mut app, &key(KeyCode::Up)), LinkKey::Consumed));
    assert_eq!(app.link_mode.as_ref().unwrap().command, "look #0");
    // Enter: this link's command for this world, and out.
    match link_mode_key(&mut app, &key(KeyCode::Enter)) {
        LinkKey::Send { world, command } => assert_eq!((world, command.as_str()), (0, "look #0")),
        _ => panic!("Enter sends"),
    }
    assert!(app.link_mode.is_none());
}

#[test]
fn the_key_that_leaves_link_mode_does_not_enter_it_again() {
    let (mut app, _rx) = console_app();
    // Esc leaves and goes on as the meta prefix; the `k` after it completes Esc-k, which
    // is then the key that left.
    app.toggle_link_mode();
    assert!(matches!(link_mode_key(&mut app, &key(KeyCode::Esc)), LinkKey::PassOn));
    assert!(app.link_mode.is_none());
    app.link_mode_esc = app.link_mode_esc.saturating_sub(1); // the next key arrives
    app.toggle_link_mode();
    assert!(app.link_mode.is_none(), "Esc-k pressed to leave must not enter");
    // After that it enters as ever.
    app.toggle_link_mode();
    assert!(app.link_mode.is_some());
    // Esc to leave, a pause, then Esc-k: that is a new press, and enters.
    assert!(matches!(link_mode_key(&mut app, &key(KeyCode::Esc)), LinkKey::PassOn));
    app.link_mode_left_at = std::time::Instant::now().checked_sub(app.chord_window * 4);
    assert!(app.link_mode_left_at.is_some(), "the test machine has been up longer than four chord windows");
    app.link_mode_esc = app.link_mode_esc.saturating_sub(1);
    app.toggle_link_mode();
    assert!(app.link_mode.is_some(), "Esc-k after a pause enters");
    // Any other key leaves and is not swallowed.
    assert!(matches!(link_mode_key(&mut app, &key(KeyCode::Char('x'))), LinkKey::PassOn));
    assert!(app.link_mode.is_none());
    app.link_mode_esc = app.link_mode_esc.saturating_sub(1);
    app.toggle_link_mode();
    assert!(app.link_mode.is_some(), "a later Esc-k enters again");
}

#[test]
fn link_mode_sends_only_what_is_still_on_screen() {
    let (mut app, _rx) = console_app();
    // (More-mode would hold the new lines back and keep the room on screen.)
    app.settings.more_mode_enabled = false;
    app.toggle_link_mode();
    // The screen moves on: the room scrolls away.
    for n in 0..40 {
        app.process_server_data(0, format!("line {}<BR>\n", n).as_bytes(), 12, 60, false);
    }
    assert!(matches!(link_mode_key(&mut app, &key(KeyCode::Enter)), LinkKey::Consumed));
    assert!(app.link_mode.is_none());
    // And with no link at all there is nothing to enter.
    app.toggle_link_mode();
    assert!(app.link_mode.is_none());
    assert!(app.worlds[0].output_lines.iter().any(|l| l.text.contains("No links on screen.")));
}

#[test]
fn a_mark_never_leaves_clay_with_the_text() {
    let line = format!("Exits: \x1b[1m{}\x1b[0m", cmd("goto #4", "Go north", "North"));
    // `/quote -A` keeps colour codes; a mark would hand this run's key to the game.
    assert_eq!(crate::tf::builtins::decorate_quote_line("> ", &line, "", false), "> Exits: \x1b[1mNorth\x1b[0m");
    assert_eq!(crate::tf::builtins::decorate_quote_line("> ", &line, "", true), "> Exits: North");
    // `clay --grep` with its colours kept prints to a terminal.
    let out = crate::remote_client::grep_line(0, false, "w", &line, false);
    assert!(out.ends_with("Exits: \x1b[1mNorth\x1b[0m"), "{:?}", out);
}

// ---- The login waits for the banner (a MOO takes the answer only before login) ----

/// A world that logs in by itself, just connected: the App, what it sent so far, the wire.
fn auto_login_app(pueblo: bool) -> (App, tokio::sync::mpsc::Receiver<WriteCommand>) {
    let mut app = App::new();
    app.link_key = KEY;
    app.worlds.clear();
    let mut world = World::new("moo");
    world.settings.user = "bob".to_string();
    world.settings.password = "pw".to_string();
    world.settings.login_command = "look".to_string();
    world.settings.pueblo_enabled = pueblo;
    app.worlds.push(world);
    app.current_world_index = 0;
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let id = app.worlds[0].connection_id;
    app.handle_world_connect_result(app.key_of("moo"), id, ConnectOrigin::Client { report_failure: true, client_id: 0 }, Ok((tx, None, false, None, None)));
    (app, rx)
}

#[test]
fn the_answer_to_the_banner_goes_before_the_login() {
    // A MOO: the banner is the first line of the welcome text.
    let (mut app, mut rx) = auto_login_app(true);
    assert!(sent(&mut rx).is_empty(), "nothing is sent before the game has spoken");
    app.process_server_data(0, b"This world is Pueblo 1.10 enhanced.\r\nWelcome to the MOO\r\n", 24, 80, false);
    let wire = sent(&mut rx);
    assert_eq!(wire.len(), 3, "{:?}", wire);
    assert!(wire[0].starts_with("PUEBLOCLIENT 2.50 md5="), "{:?}", wire);
    assert_eq!(&wire[1..], ["connect bob pw", "look"], "the login, then the world's Login Command");
    assert!(app.worlds[0].pueblo_login_hold.is_none());
    // Nothing is sent twice when the timer comes round.
    app.finish_due_fansi_logins(std::time::Instant::now() + pueblo::LOGIN_HOLD_MAX);
    assert!(sent(&mut rx).is_empty());
}

#[test]
fn a_game_with_no_banner_is_logged_into_a_moment_later() {
    // Welcome text and no banner: the login goes once the text has stopped.
    let (mut app, mut rx) = auto_login_app(true);
    app.process_server_data(0, b"Welcome to a plain MUD\r\n", 24, 80, false);
    assert!(sent(&mut rx).is_empty(), "the rest of the welcome text may hold the banner");
    let now = std::time::Instant::now();
    app.finish_due_fansi_logins(now);
    assert!(sent(&mut rx).is_empty(), "not before the quiet moment is over");
    app.finish_due_fansi_logins(now + pueblo::LOGIN_HOLD_QUIET + std::time::Duration::from_millis(50));
    assert_eq!(sent(&mut rx), ["connect bob pw", "look"]);
    // A game that says nothing at all (PennMUSH, for its first second): the login goes
    // anyway, and the banner it then sends is answered after it (PennMUSH takes that).
    let (mut app, mut rx) = auto_login_app(true);
    let now = std::time::Instant::now();
    app.finish_due_fansi_logins(now + pueblo::LOGIN_HOLD_SILENT / 2);
    assert!(sent(&mut rx).is_empty());
    app.finish_due_fansi_logins(now + pueblo::LOGIN_HOLD_SILENT + std::time::Duration::from_millis(50));
    assert_eq!(sent(&mut rx), ["connect bob pw", "look"]);
    app.process_server_data(0, BANNER, 24, 80, false);
    let wire = sent(&mut rx);
    assert!(wire.len() == 1 && wire[0].starts_with("PUEBLOCLIENT "), "{:?}", wire);
    // Text that keeps coming never holds the login past its cap.
    let (mut app, mut rx) = auto_login_app(true);
    let cap = app.worlds[0].pueblo_login_hold.as_ref().unwrap().cap;
    app.process_server_data(0, b"a long welcome\r\n", 24, 80, false);
    assert!(app.worlds[0].pueblo_login_hold.as_ref().unwrap().until <= cap);
    app.finish_due_fansi_logins(cap);
    assert_eq!(sent(&mut rx), ["connect bob pw", "look"]);
}

#[test]
fn with_pueblo_off_the_login_is_sent_at_once_as_before() {
    let (mut app, mut rx) = auto_login_app(false);
    assert_eq!(sent(&mut rx), ["connect bob pw", "look"]);
    assert!(app.worlds[0].pueblo_login_hold.is_none());
    app.process_server_data(0, BANNER, 24, 80, false);
    assert!(sent(&mut rx).is_empty());
}

#[test]
fn a_held_login_dies_with_its_connection() {
    let (mut app, mut rx) = auto_login_app(true);
    app.worlds[0].clear_connection_state(true, true);
    app.finish_due_fansi_logins(std::time::Instant::now() + pueblo::LOGIN_HOLD_MAX);
    assert!(sent(&mut rx).is_empty());
}
