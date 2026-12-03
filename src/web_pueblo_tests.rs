//! The web client's side of Pueblo (src/web/app.js): its copies of the link-mark and
//! picture rules, pinned to `src/linkmark.rs`, and the page's other Pueblo pieces.
//!
//! Pinned by source, as the other app.js rules are: nothing here runs the page. When any
//! of it changes, run it for real in headless Firefox: the functions against `linkmark`'s
//! on generated lines, and the page against `reference/fake-pueblo-mud.py`.

use crate::linkmark::{self, Kind};

const JS: &str = include_str!("web/app.js");
const HTML: &str = include_str!("web/index.html");
const CSS: &str = include_str!("web/style.css");

/// One top-level function of app.js, from its `function name(` to the next one.
fn func(name: &str) -> &'static str {
    let start = JS.find(&format!("    function {name}(")).unwrap_or_else(|| panic!("app.js has no function {name}"));
    JS[start..].split("\n    function ").next().unwrap()
}

fn has(body: &str, part: &str, why: &str) {
    assert!(body.contains(part), "app.js no longer has {part:?}: {why}");
}

/// app.js reads a link mark by `linkmark`'s rules: the same numbers, the same refusals.
#[test]
fn app_js_reads_link_marks_as_linkmark_does() {
    has(JS, &format!("const LINK_MARK_OFFSET = {};", linkmark::OFFSET), "linkmark::OFFSET");
    has(JS, &format!("const LINK_MARK_MAX_TARGET = {};", linkmark::MAX_TARGET), "linkmark::MAX_TARGET");
    has(JS, &format!("const PICTURE_MAX_ROWS = {};", linkmark::PICTURE_MAX_ROWS), "linkmark::PICTURE_MAX_ROWS");
    // The kinds' numbers, read off real marks.
    let key = 4_503_599_627_000_123;
    let code = |kind| {
        let mark = linkmark::open(kind, key, "x", "").unwrap();
        mark["\x1b[".len()..].split(';').next().unwrap().to_string()
    };
    has(JS, &format!("const LINK_URL = {}, LINK_COMMAND = {}, LINK_PICTURE = {};", code(Kind::Url), code(Kind::Command), code(Kind::Picture)), "linkmark::Kind's codes");
    assert_eq!(linkmark::CLOSE, "\x1b[0z");

    // may_have_mark and next_mark: ESC [ digits-and-semicolons z, nothing else.
    has(func("mayHaveLinkMark"), r"return text.indexOf('\x1b[') !== -1 && text.indexOf('z') !== -1;", "linkmark::may_have_mark");
    let next = func("nextLinkMark");
    has(next, r"while ((i = text.indexOf('\x1b[', i)) !== -1 && i + 2 < n) {", "next_mark's scan");
    has(next, "if (!((c >= 48 && c <= 57) || c === 59)) break;", "digits and semicolons only");
    has(next, "if (j < n && text.charCodeAt(j) === 122) return [i, j + 1];", "the final z");

    // parse: a close is exactly "0"; a kind, then THIS server's key, or the mark is nobody's.
    let parse = func("parseLinkMark");
    has(parse, "if (params === '0') return LINK_MARK_CLOSE;", "the close mark");
    has(parse, "if (kind !== LINK_URL && kind !== LINK_COMMAND && kind !== LINK_PICTURE) return null;", "an unknown kind is no mark");
    has(parse, "if (!key || Number(parts[1]) !== key) return null;", "a mark with another key (or no key at all) is never a link");
    has(parse, "if (n === 0 && !inHint) { inHint = true; continue; }", "the hint follows a 0");
    has(parse, "const c = n - LINK_MARK_OFFSET;", "code points are offset");
    has(parse, "if (!(c >= 0 && c <= 0x10FFFF) || (c >= 0xD800 && c <= 0xDFFF)) return null;", "only a character");
    has(parse, "if (c < 0x20 || (c >= 0x7F && c <= 0x9F)) return null;", "a control character refuses the mark (char::is_control)");
    has(parse, "if (targetChars === 0 || targetChars > LINK_MARK_MAX_TARGET) return null;", "an empty or over-long target");
    has(parse, "if (parts[k] === '') return null;", "an empty parameter");

    // pieces and strip.
    let pieces = func("linkMarkPieces");
    has(pieces, "const mark = parseLinkMark(text.slice(m[0] + 2, m[1] - 1), key);", "the parameters between ESC [ and z");
    has(pieces, "} else if (mark !== null) {", "a foreign mark is left out, its words kept");
    has(func("stripLinkMarks"), "return at === 0 ? text : out + text.slice(at);", "linkmark::strip");
    has(func("isWebAddress"), r"return /^https?:\/\/[\s\S]/i.test(target);", "linkmark::is_web_address");

    // picture_box: never enlarged, the pane's width and the row cap, whole rows.
    let pbox = func("pictureBox");
    has(pbox, "function pictureBox(naturalW, naturalH, availWidth, rowHeight) {", "its signature");
    has(pbox, "if (!(naturalW > 0 && naturalH > 0 && availWidth > 0 && rowHeight > 0)) return null;", "no size, no box");
    has(pbox, "const scale = Math.min(1, availWidth / naturalW, maxHeight / naturalH);", "never enlarged");
    has(pbox, "const rows = Math.max(1, Math.ceil(height / rowHeight - 0.001));", "whole rows, a hair under one is that one");
    has(pbox, "rows: Math.min(rows, PICTURE_MAX_ROWS)", "the row cap");
    // The same cap in the style sheet, for a picture not yet measured.
    let rule = CSS[CSS.find("#output .game-pic img, #split-output .game-pic img {").expect("the picture's rule")..].split('}').next().unwrap();
    assert!(rule.contains(&format!("max-height: {}em;", linkmark::PICTURE_MAX_ROWS)), "{rule}");
}

/// A link is only what the server marked: app.js reads the marks from the real ESC
/// characters, with the server's key, BEFORE `parseAnsi` turns the printable text `\x1b`
/// into an ESC - after that a mark could be one a player typed. Nothing else in the page
/// makes a link of a mark, and a pane that is not a world's output (a prompt, a shell
/// world's rows) asks for none.
#[test]
fn app_js_reads_marks_before_text_can_become_an_escape() {
    let parse = func("parseAnsi");
    let marks = parse.find("text = linkSentinelText(text, marks);").expect("parseAnsi reads the marks");
    let normalise = parse.find(r"text = text.replace(/\\x1b/gi, '\x1b');").expect("parseAnsi's \\x1b normalisation");
    assert!(marks < normalise, "the marks must be read before the printable \\x1b becomes an ESC");
    assert!(parse[..marks].contains("if (links) {"), "only when the caller asks for links");

    let sentinel = func("linkSentinelText");
    has(sentinel, "const pieces = linkMarkPieces(text, linkKey);", "with the server's key");
    has(sentinel, "out += p.replace(LINK_SENTINELS, '');", "the text can't hold a sentinel of its own");

    // The key is the server's, and only lineHtml asks for links - with a key, and only for
    // a line that can hold a mark at all (nothing new per line for the rest).
    has(JS, "linkKey = (typeof msg.link_key === 'number' && msg.link_key > 0) ? msg.link_key : 0;", "InitialState.link_key");
    has(func("lineHtml"), "const links = (linkKey && mayHaveLinkMark(ansiText) && LINK_MARK_ANY.test(ansiText))", "the cheap tests in front");
    has(JS, r"const LINK_MARK_ANY = /\x1b\[[0-9;]*z/;", "a mark, as next_mark finds one");
    has(func("lineHtml"), "const processed = linkifyUrls(parseAnsi(ansiText, links));", "lineHtml draws the links");
    // Every other call gives parseAnsi the text alone (a comma inside nested brackets is
    // an inner call's).
    let mut with_links = 0;
    for (at, _) in JS.match_indices("parseAnsi(") {
        if JS[..at].ends_with("function ") || JS[..at].rsplit('\n').next().unwrap().trim_start().starts_with("//") {
            continue;
        }
        let mut depth = 0;
        let mut second_argument = false;
        for c in JS[at + "parseAnsi".len()..].chars() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 1 => second_argument = true,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        if second_argument {
            with_links += 1;
        }
    }
    assert_eq!(with_links, 1, "only lineHtml gives parseAnsi links");

    // What a link's tag holds is the game's text: escaped, and out of reach of the passes
    // that follow (an address in a command is not linked, a "[0m" in one is not dropped).
    let tags = func("linkTags");
    has(tags, r#"data-cmd="' + attrText(mark.target) + '""#, "the command, escaped");
    has(tags, r#"data-hint="' + attrText(mark.hint) + '""#, "the hint, escaped");
    has(tags, "if (!isWebAddress(mark.target)) return LINK_NO_TAGS;", "only http and https are opened or fetched");
    has(tags, r#"referrerpolicy="no-referrer""#, "a picture's host is not told where the page is");
    has(func("attrText"), "return escapeHtml(text).replace(", "escapeHtml first");
    has(func("linkifyUrls"), "if (html.indexOf('<a ') !== -1) {", "an address inside a link is not linked again");
}

/// A command link's click, tap or Enter is `LinkSend` for the world its pane shows - and
/// only to a server that gave a link key (an older one closes on a message it can't
/// parse). Link mode and `/links` are this page's own, as `/split` is.
#[test]
fn app_js_sends_a_links_command_only_with_a_key() {
    let send = func("sendLinkCommand");
    let gate = send.find("if (!linkKey || !command || !worlds[worldIndex]) return false;").expect("the key gates LinkSend");
    let message = send.find("send({ type: 'LinkSend', world_index: worldIndex, command: command })").expect("LinkSend");
    assert!(gate < message);
    assert_eq!(JS.matches("'LinkSend'").count(), 1, "LinkSend is sent from one place");

    let watch = func("watchOutputLinks");
    has(watch, "sendLinkCommand(inSplit ? splitWorldIndex() : currentWorldIndex, a.dataset.cmd);", "the pane's own world");
    has(watch, "e.preventDefault();", "a command link never navigates");
    // The release sends (a line being typed on by Text Reveal is drawn anew between the
    // press and the release, and then no click comes), for the link that was pressed, in
    // the same place, with nothing selected: a drag selects, it does not send.
    has(watch, "container.addEventListener('pointerup', guard('linkPress', function(e) {", "the release sends");
    has(watch, "if (!a || !container.contains(a) || a.dataset.cmd !== press.cmd) return;", "pressed and released on the one link");
    has(watch, "if (Math.abs(e.clientX - press.x) > LINK_DRAG_PX || Math.abs(e.clientY - press.y) > LINK_DRAG_PX) return;", "a drag is not a click");
    has(watch, "if (sel && sel.toString().length > 0) return;", "a selection is not a click");
    has(watch, "if (e.detail === 0) use(a);", "a real click was already sent by its release: never twice");
    has(watch, "if (e.pointerType !== 'mouse') return;", "a touch has no hover");
    // Both panes.
    has(JS, "watchOutputLinks(elements.outputContainer);", "the focused pane's links");
    has(func("splitBuild"), "watchOutputLinks(container);", "a split's other pane's links");

    // Link mode: the action, the typed command, and the server's /links sent back.
    has(func("dispatchActionImpl"), "case 'link_mode':\n                toggleLinkMode();", "the link_mode action");
    has(func("sendCommandLine"), r"if (/^\/links(\s|$)/i.test(cmdTrimmed)) {", "/links typed here");
    has(func("executeLocalCommand"), "case '/links':\n                toggleLinkMode();", "/links run on the server");
    has(func("sendViewStateIfChanged"), "links: true", "UpdateViewState.links");
    has(JS, "document.addEventListener('keydown', guard('linkModeKey', linkModeKey), true);", "its keys come before the input's");
    let key = func("linkModeKey");
    has(key, "if (still) sendLinkCommand(sel.world, sel.cmd);", "Enter sends only a link still on screen");
    has(func("chooseLink"), "linkMode = { world: currentWorldIndex, lid: link.lid, ord: link.ord, cmd: link.cmd, hint: link.hint };", "the choice is a line and a number in it");
    // The console's words (src/linkmode.rs).
    let console = include_str!("linkmode.rs");
    for said in ["No links on screen.", "That link is no longer on screen."] {
        assert!(console.contains(said) && JS.contains(&format!("appendClientLine('{said}');")), "{said}");
    }
    assert!(HTML.contains(r#"<div id="link-box" aria-hidden="true"></div>"#), "the box a link's command shows in");
    let rule = CSS[CSS.find("\n#link-box {").expect("the box's rule")..].split('}').next().unwrap();
    assert!(rule.contains("pointer-events: none;"), "never in the mouse's way");
}

/// `sanitizeHtml` renames an event-handler attribute's NAME inside a tag and touches
/// nothing else. It used to rewrite `on...=` anywhere in a line's HTML: `one=1` was shown
/// as `data-blocked=1`, and a link to `...?online=1` opened `...?data-blocked=1`.
#[test]
fn app_js_sanitize_html_rewrites_attribute_names_only() {
    assert!(!JS.contains(r"return html.replace(/\bon\w+\s*=/gi, 'data-blocked=');"), "the rewrite of the whole string is back");
    let sanitize = func("sanitizeHtml");
    has(JS, r"const SANITIZE_QUICK = /\bon\w+\s*=/i;", "the cheap test");
    has(sanitize, "if (!SANITIZE_QUICK.test(html)) return html;", "nearly every line stops at the test");
    has(sanitize, "while ((i = html.indexOf('<', i)) !== -1) {", "only inside tags");
    has(sanitize, "out += html.slice(from, nameAt) + 'data-blocked';", "the name is replaced, nothing else");
    has(sanitize, "const close = html.indexOf(quote === 34 ? '\"' : \"'\", i + 1);", "a quoted value is skipped whole");
    // What the walk does not read as the browser does - a comment, an element whose
    // contents are text - is none of this page's HTML: there every `on...=` goes, as before.
    has(sanitize, "if (end || first === 33 || first === 63) return html.replace(SANITIZE_ALL, 'data-blocked=');", "a comment");
    has(sanitize, "if (SANITIZE_OTHER_RULES.has(html.slice(tagAt, i).toLowerCase())) return html.replace(SANITIZE_ALL, 'data-blocked=');", "script, style, textarea...");
    for tag in ["script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript", "plaintext", "svg", "math"] {
        assert!(JS[JS.find("const SANITIZE_OTHER_RULES = new Set([").unwrap()..].split("]);").next().unwrap().contains(&format!("'{tag}'")), "{tag}");
    }
}

/// A game's picture is fetched by the browser, so the page's policy must let it: any
/// http or https host, where only Discord's emoji host was allowed.
#[test]
fn the_page_may_load_a_games_picture() {
    let http = include_str!("http.rs");
    let csp = http.lines().find(|l| l.contains("Content-Security-Policy:")).expect("the policy header");
    assert!(csp.contains("; img-src 'self' data: https: http:; "), "{csp}");
    // Nothing else moved.
    assert!(csp.contains("default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src"), "{csp}");
    assert!(csp.contains("; connect-src 'self' ws: wss:; frame-ancestors 'none'"), "{csp}");
}

/// A picture takes the rows the size rule gives it, everywhere the page counts or draws
/// rows: 16 while it loads, its own once loaded, its one row of text if it failed.
#[test]
fn app_js_counts_a_pictures_rows_as_it_draws_them() {
    let rows = func("lineRows");
    has(rows, "const picture = linePicture(clean);", "more-mode counts a picture's rows");
    has(rows, "if (size === undefined) return PICTURE_MAX_ROWS;", "16 until its size is known");
    let tags = func("linkTags");
    has(tags, "(box ? box.rows : PICTURE_MAX_ROWS) + 'em\">'", "the same rows drawn");
    has(tags, "if (size === false || (size && !box)) return { open: anchor + '\">', close: '</a>' };", "a failed picture is its link at once");
    has(func("linePicture"), "if (!linkKey || text.indexOf(picturePrefix) === -1) return null;", "one cheap test per line");
    // Never typed on by Text Reveal: that draws the line anew thirty times a second.
    has(func("lineHtml"), "if (o.reveal && !linePicture(ansiText)) {", "no reveal for a picture's line");
    // Loads and failures are watched in both panes, and a following pane stays pinned.
    has(JS, "watchOutputImages(elements.output);", "the focused pane's images");
    let split = func("splitBuild");
    has(split, "watchOutputImages(output);", "a split's other pane's images");
    has(split, "if (repinObserver) repinObserver.observe(output);", "the other pane stays at its bottom");
    has(func("settlePicture"), "const anchor = followBottom ? null : viewAnchor();", "a reader scrolled back keeps their place");
}

/// Edit World's Pueblo switch: shown for a MUD world when the server sends the setting,
/// and sent back only then (`null` = unchanged, so a page from before it can't reset it).
#[test]
fn the_web_world_editor_has_the_pueblo_switch() {
    assert!(HTML.contains(r#"id="world-edit-pueblo-field""#) && HTML.contains(r#"<div id="world-edit-pueblo-toggle" class="toggle"></div>"#));
    assert!(HTML.contains(r#"<span class="setting-label">Pueblo</span>"#));
    has(JS, "const puebloKnown = typeof world.settings?.pueblo_enabled === 'boolean';", "no switch for an older server");
    has(JS, "elements.worldEditPuebloToggle.classList.toggle('active', world.settings?.pueblo_enabled === true);", "default off");
    has(JS, "pueblo_enabled: elements.worldEditPuebloField.style.display === 'none' ? null : elements.worldEditPuebloToggle.classList.contains('active'),", "sent back only when shown");
    let ids = JS[JS.find("const WORLD_EDIT_MUD_FIELD_IDS = [").unwrap()..].split("];").next().unwrap();
    assert!(ids.contains("'worldEditPuebloField'"), "a MUD world's field");
}
