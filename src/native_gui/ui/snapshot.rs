//! `clay --gui=host --gui-snapshot=out.png`: connect, collect what the server
//! sends, render the main window offscreen with GPUI's headless renderer and save it as a
//! PNG. For comparing the native GUI's rendering against the WebView without opening a
//! window on anyone's desktop (`native-gui-snapshot` feature; Linux and macOS, where GPUI
//! has a headless renderer).

use std::time::{Duration, Instant};

use futures::channel::mpsc;
use gpui::{AppContext, HeadlessAppContext, px, size};

use super::{ClayView, fonts};
use crate::native_gui::core::client::{Input, Status};
use crate::native_gui::core::session::Session;

/// How long the output must be quiet, after the initial state, before the snapshot.
const SETTLE: Duration = Duration::from_millis(1500);
const TIMEOUT: Duration = Duration::from_secs(20);
/// How long to wait for Discord emoji images and the game's pictures.
const EMOJI_TIMEOUT: Duration = Duration::from_secs(15);

/// The frame just drawn asked for the pictures it shows (Discord emoji, a game's
/// pictures: gamepic.rs): wait for them and draw again, and again while the new frame
/// asks for more or a picture's look changed under it (one that failed at once is laid
/// out again as its link).
fn await_pictures(cx: &mut HeadlessAppContext, window: gpui::AnyWindowHandle, view: &gpui::Entity<ClayView>) {
    // `pictures:nowait` (a step): the steps after it report and photograph things as they
    // are, a picture still on its way included.
    if !WAIT_FOR_PICTURES.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let pending = || super::emoji::pending() + super::gamepic::pending();
    let mut drawn_at = None;
    for _ in 0..6 {
        let now = (super::emoji::generation(), super::gamepic::generation());
        if pending() == 0 && drawn_at == Some(now) {
            break;
        }
        let start = Instant::now();
        while pending() > 0 && start.elapsed() < EMOJI_TIMEOUT {
            std::thread::sleep(Duration::from_millis(50));
        }
        drawn_at = Some((super::emoji::generation(), super::gamepic::generation()));
        cx.update(|app| view.update(app, |_, cx| cx.notify()));
        cx.run_until_parked();
        let _ = cx.update_window(window, |_, window, app| {
            let _ = window.draw(app);
        });
    }
}

static WAIT_FOR_PICTURES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// A point on the pane's `n`th command link (as `links:` numbers them), to press.
fn link_point(v: &ClayView, n: usize) -> Option<(f32, f32)> {
    let scroll = v.scroll.borrow();
    let link = v.screen_links().into_iter().nth(n)?;
    scroll.spans_of(link.id, &link.range).first().map(|&(x0, x1, top)| ((x0 + x1) / 2.0, top + scroll.row_h / 2.0))
}

/// A point on the first painted occurrence of `needle` in the pane's text (its first
/// character), to press: any link, a picture by its text.
fn text_point(v: &ClayView, needle: &str) -> Option<(f32, f32)> {
    let scroll = v.scroll.borrow();
    scroll.hits.iter().find_map(|row| {
        let at = v.styled.get(&row.id)?.1.text.find(needle)?;
        let k = row.stops.iter().position(|s| s.0 == at)?;
        let next = row.stops.get(k + 1)?;
        Some(((row.stops[k].1 + next.1) / 2.0, row.top + scroll.row_h / 2.0))
    })
}

/// What a link goes to, for the `link:`/`olink:` steps: its kind and target, then the
/// text it is drawn as.
fn describe_link(to: &crate::native_gui::core::style::Target, text: &str) -> String {
    use crate::native_gui::core::style::Target;
    match to {
        Target::Url(url) => format!("url {url:?} text {text:?}"),
        Target::Command { command, hint } => format!("command {command:?} hint {hint:?} text {text:?}"),
        Target::Picture { url, alt } => format!("picture {url:?} alt {alt:?} text {text:?}"),
    }
}

/// The focused pane's command links as link mode sees them (`links:`), each with a point
/// on it to press, and link mode's state.
fn describe_links(v: &ClayView) -> String {
    let scroll = v.scroll.borrow();
    let links = v.screen_links();
    let mut out = format!("count={}", links.len());
    for (i, l) in links.iter().enumerate() {
        let at = scroll.spans_of(l.id, &l.range).first().map_or("off".to_string(), |&(x0, x1, top)| format!("{:.0},{:.0}", (x0 + x1) / 2.0, top + scroll.row_h / 2.0));
        out.push_str(&format!(" [{i}] ord={} command={:?} hint={:?} at={at}", l.ord, l.command, l.hint));
    }
    // The panel beside a link: link mode's, or the one under the mouse.
    out.push_str(&format!(" panel={}", v.link_panel().is_some()));
    match &v.links.mode {
        None => out.push_str(" mode=off"),
        Some(c) => {
            let place = links.iter().position(|l| l.id == c.id && l.ord == c.ord).map_or("gone".to_string(), |at| format!("{}/{}", at + 1, links.len()));
            let drawn = v.chosen_link().and_then(|(id, r)| v.styled.get(&id).map(|(_, s)| s.text[r].to_string()));
            out.push_str(&format!(" mode=on link={place} command={:?} hint={:?} reversed={drawn:?}", c.command, c.hint));
        }
    }
    out
}

/// The picture lines of the pane (`pics:`): each one's address, how its picture stands,
/// the rows its line takes, how many of them are painted and where the first is.
fn describe_pictures(v: &ClayView) -> String {
    let scroll = v.scroll.borrow();
    let Some(world) = v.session.core.current_world() else { return "no world".into() };
    let mut out = String::new();
    for line in &world.lines {
        let Some(styled) = v.styled.get(&line.id).map(|(_, s)| s) else { continue };
        let Some(span) = styled.picture() else { continue };
        let look = match super::gamepic::peek(span.url) {
            None => "unasked".to_string(),
            Some(super::gamepic::Look::Loading) => "loading".to_string(),
            Some(super::gamepic::Look::Failed) => "failed".to_string(),
            Some(super::gamepic::Look::Ready(l)) => format!("ready {}x{} kept {:?}", l.natural.0, l.natural.1, l.image.size(0)),
        };
        let painted: Vec<&super::output::HitRow> = scroll.hits.iter().filter(|h| h.id == line.id).collect();
        // Where its first painted row is, and what the mouse finds in the middle of its
        // first and last painted rows (a picture is its link on every row of it).
        let found = |h: &super::output::HitRow| {
            let (x0, x1) = (h.stops.iter().find(|s| s.0 >= span.start).map_or(0.0, |s| s.1), h.stops.last().map_or(0.0, |s| s.1));
            let link = v.link_at_point((x0 + x1) / 2.0, h.top + scroll.row_h / 2.0);
            (x0, x1, link.map(|(_, r)| describe_link(&super::select::link_to(styled, &r), &styled.text[r])))
        };
        let first = match (painted.first(), painted.last()) {
            (Some(a), Some(b)) => {
                let ((x0, x1, on_first), (.., on_last)) = (found(a), found(b));
                format!("top={:.0} x={x0:.0}..{x1:.0} on_first_row={on_first:?} on_last_row={on_last:?}", a.top)
            }
            _ => "none".to_string(),
        };
        out.push_str(&format!(
            " [seq={} url={:?} look={look} text={:?} rows={} painted_rows={} {first}]",
            line.seq.map_or("-".to_string(), |s| s.to_string()),
            span.url,
            &styled.text[span.start..],
            scroll.rows_counted(line.id).map_or("?".to_string(), |r| r.to_string()),
            painted.len(),
        ));
    }
    if out.is_empty() {
        out.push_str(" none");
    }
    // (All the pictures kept, whatever world drew them.)
    format!("{out} kept={}", super::gamepic::cached_count())
}

pub fn run(mut session: Session, mut events: mpsc::UnboundedReceiver<Input>, out: &str, width: f32, height: f32) {
    // CLAY_SNAPSHOT_CACHE=1: a cold start as the real window makes one, from the world
    // cache (loaded here, and written after the capture as the real window writes it).
    let use_cache = std::env::var_os("CLAY_SNAPSHOT_CACHE").is_some();
    let cache_key = session.target.key();
    if use_cache {
        session.core.set_cache_source(cache_key.clone(), crate::native_gui::core::cache::load);
        session.core.prefer_world(crate::native_gui::core::store::server(&cache_key).last_world);
        // The real window sweeps on a thread; here it's done before anything else.
        crate::native_gui::core::cache::sweep(std::time::SystemTime::now());
    }
    // CLAY_SNAPSHOT_SETTLE=ms: how long the output must be quiet before the view takes
    // over. 0 hands the view the session as soon as the initial state is in, so what
    // follows (a cold start's catch-up) reaches it as it does the real window: `pump:`.
    let settle = std::env::var("CLAY_SNAPSHOT_SETTLE").ok().and_then(|s| s.parse().ok()).map_or(SETTLE, Duration::from_millis);
    // Run the session here until the output has settled: the headless app runs on a
    // deterministic test executor, so hand it a finished state rather than a live channel.
    let start = Instant::now();
    let mut last = Instant::now();
    let _ = session.start();
    // What the real window's view takes from the session's first messages and this loop
    // has no view for yet: the shared input area (InitialState), applied once it exists.
    let mut for_the_view = Vec::new();
    loop {
        match events.try_recv() {
            Ok(ev) => {
                if let Input::Closed(reason) = &ev {
                    eprintln!("snapshot: connection closed: {reason}");
                }
                let fx = session.handle(ev);
                for_the_view.extend(fx.into_iter().filter(|e| matches!(e, crate::native_gui::core::client::Effect::InputArea { .. })));
                last = Instant::now();
            }
            Err(mpsc::TryRecvError::Closed) => break,
            Err(mpsc::TryRecvError::Empty) => {
                let _ = session.tick();
                match session.core.status() {
                    Status::NeedLogin { .. } => fail("the server wants a login: set CLAY_PASSWORD"),
                    Status::UnknownServer { .. } => fail("the server has never been connected to and has only the old login"),
                    Status::CertMismatch(m) => fail(&format!("the certificate of {} has changed", m.host)),
                    // CLAY_SNAPSHOT_SSH_ASK=1: open the window at the question, for steps
                    // that type the password (`text:`, `key:enter`, `pump:`).
                    Status::NeedSshPassword(_) if std::env::var_os("CLAY_SNAPSHOT_SSH_ASK").is_some() => break,
                    Status::NeedSshPassword(ask) => fail(&format!("the SSH login {} needs a password", ask.login)),
                    Status::Stopped(why) => fail(why),
                    _ => {}
                }
                if session.core.is_online() && !session.core.worlds.is_empty() && last.elapsed() >= settle {
                    break;
                }
                if start.elapsed() >= TIMEOUT {
                    fail("timed out waiting for the server");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text_system, std::sync::Arc::new(super::assets::Assets), gpui_platform::current_headless_renderer);
    let fonts = cx.update(|app| {
        gpui_component::init(app);
        super::bind_main_keys(app);
        #[cfg(not(target_os = "windows"))]
        app.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        fonts::load(app)
    });
    let mut main = None;
    let window = cx
        .open_window(size(px(width), px(height)), |window, app| {
            let view = app.new(|cx| {
                let mut view = ClayView::new(fonts, session, window, cx);
                // CLAY_SNAPSHOT_MENU=main|worlds: draw with that menu open, for reviewing it.
                view.chrome.menu = match std::env::var("CLAY_SNAPSHOT_MENU").as_deref() {
                    Ok("main") => Some(super::chrome::MenuKind::Main),
                    Ok("worlds") => Some(super::chrome::MenuKind::Worlds),
                    _ => None,
                };
                // CLAY_SNAPSHOT_GREP=pattern: draw as a /window --grep window would.
                if let Ok(p) = std::env::var("CLAY_SNAPSHOT_GREP") {
                    view.mode.grep = Some(super::viewmode::Grep::new(&p, false));
                }
                // As the real window with the connection: it plays the sounds (and
                // speaks), so a /tts or ServerSpeak step goes through the same path.
                view.media = Some(crate::native_gui::core::media::Media::new(super::emoji::runtime()));
                view.warm_kokoro_if_wanted();
                // The session came online before the view existed: take its world as shown,
                // as the real window does when the InitialState arrives (else the first
                // change after this looks like a world switch and moves the view).
                view.follow_world();
                view.after(std::mem::take(&mut for_the_view), cx);
                window.focus(&view.focus.clone(), cx);
                view
            });
            main = Some(view.clone());
            app.new(|cx| gpui_component::Root::new(view, window, cx))
        })
        .expect("open the offscreen window");
    let view = main.expect("the main view");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, app| {
        let _ = window.draw(app);
    })
    .expect("draw the frame");
    // That frame asked for any Discord emoji and any of the game's pictures it shows:
    // wait for them, then draw again.
    await_pictures(&mut cx, window.into(), &view);
    let window_kind = |kind: &str| match kind {
        "settings" => super::windows::Kind::Settings,
        "help" => super::windows::Kind::Help,
        "actions" => super::windows::Kind::Actions,
        "worlds" => super::windows::Kind::Worlds,
        "notes" => super::windows::Kind::Notes(0),
        "theme" => super::windows::Kind::ThemeEditor,
        "keybind" => super::windows::Kind::KeybindEditor,
        "action" => super::windows::Kind::ActionEditor,
        "emoji" => super::windows::Kind::Emoji,
        "info" => super::windows::Kind::Info,
        "server" => super::windows::Kind::Server,
        other => fail(&format!("no window kind {other}")),
    };
    // CLAY_SNAPSHOT_INPUT: mouse and key events to replay before the capture, for
    // checking selection, menus and dialogs, e.g. "down:40,60;move:300,90;up:300,90;key:ctrl-c".
    if let Ok(script) = std::env::var("CLAY_SNAPSHOT_INPUT") {
        let mut left_down = false;
        // `win:help` sends what follows to that window (`win:main` back).
        let mut target: gpui::AnyWindowHandle = window.into();
        for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (verb, arg) = step.split_once(':').unwrap_or((step, ""));
            let nums: Vec<f32> = arg.split(',').filter_map(|n| n.trim().parse().ok()).collect();
            let at = || gpui::point(px(nums.first().copied().unwrap_or(0.0)), px(nums.get(1).copied().unwrap_or(0.0)));
            // `cdown`/`cup`: a press and release with Ctrl held (Settings' " [All]").
            let mods = if verb == "cdown" || verb == "cup" { gpui::Modifiers { control: true, ..Default::default() } } else { gpui::Modifiers::default() };
            let events: Vec<gpui::PlatformInput> = match verb {
                "down" | "rdown" | "cdown" => {
                    let button = if verb == "rdown" { gpui::MouseButton::Right } else { gpui::MouseButton::Left };
                    left_down |= verb != "rdown";
                    let click_count = nums.get(2).map_or(1, |n| *n as usize);
                    vec![gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: at(), modifiers: mods, click_count, first_mouse: false })]
                }
                "move" | "hover" => vec![gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: at(),
                    pressed_button: (verb == "move" && left_down).then_some(gpui::MouseButton::Left),
                    modifiers: mods,
                })],
                // The link a press at x,y would follow - where it goes (a web address, a
                // command with its hint, a picture's address) and the text it is drawn as:
                // in the focused pane (`link`), or in a split's other pane (`olink`).
                "link" | "olink" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    await_pictures(&mut cx, window.into(), &view);
                    let (x, y) = (nums.first().copied().unwrap_or(0.0), nums.get(1).copied().unwrap_or(0.0));
                    let other = verb == "olink";
                    cx.update(|app| {
                        view.update(app, |v, _| {
                            let find = |v: &mut ClayView| {
                                let (id, r) = v.link_at_point(x, y)?;
                                let s = v.styled.get(&id).map(|(_, s)| s.clone())?;
                                Some(describe_link(&super::select::link_to(&s, &r), &s.text[r]))
                            };
                            let link = if other { v.in_other_pane(find).flatten() } else { find(v) };
                            println!("snapshot-{verb}: {x},{y} {}", link.unwrap_or_else(|| "none".to_string()));
                        })
                    });
                    Vec::new()
                }
                // The command links link mode sees, each with a point to press, and link
                // mode's own state (the choice, its place, what is drawn reversed): the
                // focused pane's (`links`), or the other pane's links (`olinks`).
                "links" | "olinks" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    await_pictures(&mut cx, window.into(), &view);
                    let other = verb == "olinks";
                    cx.update(|app| {
                        view.update(app, |v, _| {
                            let text = if other { v.in_other_pane(|v| describe_links(v)).unwrap_or_else(|| "not split".into()) } else { describe_links(v) };
                            println!("snapshot-{verb}: {arg} {text}");
                        })
                    });
                    Vec::new()
                }
                // `pictures:nowait` / `pictures:wait`: whether the steps that report or
                // photograph wait for pictures still on their way (they do, to start with).
                "pictures" => {
                    WAIT_FOR_PICTURES.store(arg != "nowait", std::sync::atomic::Ordering::Relaxed);
                    Vec::new()
                }
                // The mouse on the pane's Nth command link (`links:` numbers them): over it
                // (`hoverlink`), a click (`presslink`), a right-click (`rpresslink`); with
                // `o`, in a split's other pane.
                "hoverlink" | "presslink" | "rpresslink" | "ohoverlink" | "opresslink" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    let n = nums.first().copied().unwrap_or(0.0) as usize;
                    let other = verb.starts_with('o');
                    let at = cx.update(|app| view.update(app, |v, _| if other { v.in_other_pane(|v| link_point(v, n)).flatten() } else { link_point(v, n) }));
                    let Some((x, y)) = at else { fail(&format!("{verb}: no link {n} on screen")) };
                    let position = gpui::point(px(x), px(y));
                    println!("snapshot-{verb}: {n} at {x:.0},{y:.0}");
                    let mut events = vec![gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: mods })];
                    match verb.trim_start_matches('o') {
                        "presslink" => events.extend([
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Left, position, modifiers: mods, click_count: 1, first_mouse: false }),
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Left, position, modifiers: mods, click_count: 1 }),
                        ]),
                        "rpresslink" => events.push(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Right, position, modifiers: mods, click_count: 1, first_mouse: false })),
                        _ => {}
                    }
                    events
                }
                // A click on the first place the pane shows `text` (`opresstext`: the other
                // pane): a web link, or a picture by its text. The address a click hands to
                // the browser is reported as `snapshot-opened:` (nothing is opened here).
                "presstext" | "opresstext" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    await_pictures(&mut cx, window.into(), &view);
                    let other = verb.starts_with('o');
                    let at = cx.update(|app| view.update(app, |v, _| if other { v.in_other_pane(|v| text_point(v, arg)).flatten() } else { text_point(v, arg) }));
                    let Some((x, y)) = at else { fail(&format!("{verb}: {arg:?} is not on screen")) };
                    let position = gpui::point(px(x), px(y));
                    println!("snapshot-{verb}: {arg:?} at {x:.0},{y:.0}");
                    vec![
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: mods }),
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Left, position, modifiers: mods, click_count: 1, first_mouse: false }),
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Left, position, modifiers: mods, click_count: 1 }),
                    ]
                }
                // A click on the output's right-click menu, its Nth item from the top (the
                // menu opens with its corner at the press).
                "menupress" => {
                    let n = nums.first().copied().unwrap_or(0.0);
                    let at = cx.update(|app| view.read(app).select.menu);
                    let Some(at) = at else { fail("menupress: no menu is open") };
                    // The panel's padding, then items of 12.5px text at 1.364 with 6px above and below.
                    let item = 12.5 * super::chrome::SANS_LH + 12.0;
                    let position = gpui::point(at.x + px(40.0), at.y + px(5.0 + 1.0 + item * (n + 0.5)));
                    vec![
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: mods }),
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Left, position, modifiers: mods, click_count: 1, first_mouse: false }),
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Left, position, modifiers: mods, click_count: 1 }),
                    ]
                }
                // The game's pictures in the pane (`opics`: the other pane): how each
                // stands and the rows it takes.
                "pics" | "opics" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    // `pics:now` reports before waiting for any picture (the room kept for it).
                    if arg != "now" {
                        await_pictures(&mut cx, window.into(), &view);
                    }
                    let other = verb == "opics";
                    cx.update(|app| {
                        view.update(app, |v, _| {
                            let text = if other { v.in_other_pane(|v| describe_pictures(v)).unwrap_or_else(|| " not split".into()) } else { describe_pictures(v) };
                            println!("snapshot-{verb}: {arg}{text}");
                        })
                    });
                    Vec::new()
                }
                // The split's size as text: the top pane's lines kept, and the whole lines it
                // shows with the most it can have (split.rs `split_lines_shown`).
                "split" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    cx.update(|app| {
                        view.update(app, |v, cx| {
                            let shown = v.split.is_some().then(|| v.split_lines_shown(cx));
                            println!("snapshot-split: kept {:?} shown {:?}", v.split_size.top_lines, shown);
                        })
                    });
                    Vec::new()
                }
                // The mouse wheel at x,y, `dy` lines (negative: up the page, to older lines).
                "wheel" => vec![gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                    position: at(),
                    delta: gpui::ScrollDelta::Lines(gpui::point(0.0, nums.get(2).copied().unwrap_or(0.0))),
                    modifiers: mods,
                    touch_phase: gpui::TouchPhase::Moved,
                })],
                "up" | "cup" => {
                    left_down = false;
                    vec![gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Left, position: at(), modifiers: mods, click_count: nums.get(2).map_or(1, |n| *n as usize) })]
                }
                // Files dropped onto the window as the platform delivers them:
                // `drop:x,y|/path/one|/path/two` (Import Picture).
                "drop" => {
                    let mut parts = arg.split('|');
                    let xy: Vec<f32> = parts.next().unwrap_or("").split(',').filter_map(|n| n.trim().parse().ok()).collect();
                    let position = gpui::point(px(xy.first().copied().unwrap_or(0.0)), px(xy.get(1).copied().unwrap_or(0.0)));
                    let paths = gpui::ExternalPaths(parts.map(std::path::PathBuf::from).collect());
                    vec![
                        gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Entered { position, paths }),
                        gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Pending { position }),
                        gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Submit { position }),
                    ]
                }
                // The main window's input line and cursor, as text.
                "inputline" => {
                    cx.run_until_parked();
                    cx.update(|app| {
                        let v = view.read(app);
                        let last: Vec<String> = v.session.core.current_world().map_or(Vec::new(), |w| {
                            w.lines.iter().rev().take(3).map(|l| super::find::plain(&l.text).into_owned()).collect()
                        });
                        let sent: Vec<String> = v.input.sent.iter().map(|e| e.text.clone()).collect();
                        println!("snapshot-input: {arg} text={:?} cursor={} last_lines={:?} picture_upload={} sent={:?} sent_rows={}", v.editor.text, v.editor.cursor, last, v.session.core.server_picture_upload, sent, v.input.sent_rows);
                    });
                    Vec::new()
                }
                "key" => match gpui::Keystroke::parse(arg) {
                    Ok(keystroke) => vec![gpui::PlatformInput::KeyDown(gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false })],
                    Err(e) => fail(&format!("bad key {arg}: {e}")),
                },
                // Text as the platform delivers it: to a focused Find/Search field, else
                // to the input line through its input handler; `compose` is an input
                // method's uncommitted text, `commit` its result.
                "type" | "compose" | "commit" => {
                    let text = arg.to_string();
                    cx.update_window(window.into(), |_, w, app| {
                        view.update(app, |v, cx| {
                            use gpui::EntityInputHandler;
                            if verb == "compose" {
                                v.replace_and_mark_text_in_range(None, &text, None, w, cx);
                            } else if verb == "commit" || !v.type_into_find(&text, w, cx) {
                                v.replace_text_in_range(None, &text, w, cx);
                            }
                        });
                    })
                    .expect("type");
                    Vec::new()
                }
                // Keys typed into whatever has the focus (a dialog's fields), one at a time,
                // as a keyboard without an input method sends them.
                "text" => {
                    for ch in arg.chars() {
                        let name = if ch == ' ' { "space".to_string() } else { ch.to_string() };
                        let keystroke = gpui::Keystroke::parse(&name).unwrap_or_else(|e| fail(&format!("bad key {ch}: {e}")));
                        cx.update_window(target, |_, w, app| {
                            w.dispatch_keystroke(keystroke, app);
                        })
                        .expect("type a key");
                        cx.run_until_parked();
                        cx.update_window(target, |_, w, app| {
                            let _ = w.draw(app);
                        })
                        .expect("draw after a key");
                    }
                    Vec::new()
                }
                "win" => {
                    target = if arg == "main" {
                        window.into()
                    } else if arg == "view" {
                        // The first window following this one (`/window`, `--grep`, New Window).
                        cx.update(|app| view.read(app).link.follower_window(0)).unwrap_or_else(|| fail("no /window is open"))
                    } else {
                        let kind = window_kind(arg);
                        let handle = cx.update(|app| view.read(app).windows.handle(kind)).unwrap_or_else(|| fail("that window isn't open (add an open: step)"));
                        // The list keeps a window's handle after it closes (its own Close,
                        // Save in the notes window): a closed one can't be updated.
                        if cx.update_window(handle, |_, _, _| ()).is_err() {
                            fail("that window has closed");
                        }
                        handle
                    };
                    Vec::new()
                }
                // A dialog by name (surfaces.rs `snapshot_open`).
                "open" => {
                    let what = arg.to_string();
                    cx.update_window(window.into(), |_, w, app| view.update(app, |v, cx| v.snapshot_open(&what, w, cx))).expect("open");
                    cx.run_until_parked();
                    cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    })
                    .expect("draw after open");
                    Vec::new()
                }
                // The target window's close button: the Action editor asks first when it has
                // changes (what its `on_window_should_close` hook answers); others just close.
                "close" => {
                    use super::windows::{Kind, action_editor::ActionEditor};
                    let guard = cx.update(|app| {
                        let v = view.read(app);
                        if v.windows.handle(Kind::ActionEditor) != Some(target) {
                            return None;
                        }
                        v.windows.frame(Kind::ActionEditor).and_then(|f| f.read(app).content::<ActionEditor>())
                    });
                    let _ = cx.update_window(target, |_, w, app| {
                        if guard.is_none_or(|e| e.update(app, |e, cx| e.may_close(w, cx))) {
                            w.remove_window();
                        }
                    });
                    cx.run_until_parked();
                    let _ = cx.update_window(target, |_, w, app| {
                        let _ = w.draw(app);
                    });
                    Vec::new()
                }
                // Real time with the connection live: the server's messages reach the view
                // (round trips: a Save, a reply, a window that opens on one).
                "pump" => {
                    let until = Instant::now() + Duration::from_millis(nums.first().copied().unwrap_or(500.0) as u64);
                    while Instant::now() < until {
                        while let Ok(ev) = events.try_recv() {
                            cx.update(|app| view.update(app, |v, cx| v.handle(ev, cx)));
                        }
                        cx.run_until_parked();
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let _ = cx.update_window(target, |_, w, app| {
                        let _ = w.draw(app);
                    });
                    await_pictures(&mut cx, window.into(), &view);
                    Vec::new()
                }
                // The main window's output as last drawn, as text: more-mode's counts, the
                // scroll, and the first and last rows painted (by seq), for measuring how
                // far a key moved the view.
                "state" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    cx.update(|app| {
                        let v = view.read(app);
                        let s = v.scroll.borrow();
                        let world = v.session.core.current_world();
                        let row = |id: u64| {
                            let line = world.and_then(|w| w.lines.iter().find(|l| l.id == id));
                            let seq = line.and_then(|l| l.seq).map_or("-".to_string(), |s| s.to_string());
                            let text: String = line.map(|l| super::find::plain(&l.text)).unwrap_or_default().chars().take(24).collect();
                            format!("{seq}:{text:?}")
                        };
                        let distinct = s.hits.iter().map(|h| h.id).collect::<std::collections::HashSet<_>>().len();
                        let bar = s.bar.map_or("none".to_string(), |b| {
                            format!("x={:.0} y={:.0}+{:.0} thumb={:.0}+{:.0} total={} hot={}", b.left, b.top, b.height, b.thumb_top, b.thumb_h, b.total, v.select.bar_hot())
                        });
                        println!(
                            "snapshot-state: {arg} status={:?} conn_log={} lines={} held={} pending={} paused={} follow={} rows_below={} view_rows={} painted_rows={} painted_lines={} first={} last={} bar[{bar}]",
                            v.session.core.status(),
                            v.surf.stack.is_open(&super::dialogs::Kind::ConnectionLog),
                            world.map_or(0, |w| w.lines.len()),
                            v.held_here(),
                            v.pending_total(),
                            v.more_paused(),
                            s.follow,
                            s.rows_below,
                            s.view_rows,
                            s.hits.len(),
                            distinct,
                            s.hits.first().map_or("none".into(), |h| row(h.id)),
                            s.hits.last().map_or("none".into(), |h| row(h.id)),
                        );
                    });
                    Vec::new()
                }
                // AutoSize: every line of the world with what it is and how it is drawn, then
                // the painted rows' places (`autosize:<label>`).
                "autosize" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(window.into(), |_, w, app| {
                        let _ = w.draw(app);
                    });
                    cx.update(|app| {
                        let v = view.read(app);
                        let s = v.scroll.borrow();
                        for line in v.session.core.current_world().into_iter().flat_map(|w| &w.lines) {
                            let Some(styled) = v.styled.get(&line.id).map(|(_, s)| s) else { continue };
                            let f = crate::native_gui::core::autosize::facts(styled).map_or("-".to_string(), |f| format!("{},{},{}", f.kind as u8, f.width, f.ink));
                            println!("snapshot-autosize: {arg}\t{f}\t{}\t{}", s.fit_text(line.id), styled.text);
                        }
                        for h in &s.hits {
                            println!("snapshot-row: {arg}\ttop={:.2}\th={:.2}\tright={:.1}\tid={}", h.top, h.h, h.stops.last().map_or(0.0, |s| s.1), h.id);
                        }
                    });
                    Vec::new()
                }
                // The world each window shows (the main one, then each `/window`), and
                // each world's unseen count as that window knows it.
                "worlds" => {
                    cx.run_until_parked();
                    cx.update(|app| {
                        let describe = |v: &ClayView| {
                            let core = &v.session.core;
                            let unseen: Vec<String> = core.worlds.iter().filter(|w| w.unseen > 0).map(|w| format!("{}={}", w.name, w.unseen)).collect();
                            // A split (`/split`): the other pane's world, where it is, and
                            // its more-mode hold.
                            let split = v.split.as_ref().map_or(String::new(), |p| {
                                let held = v.more.get(&p.world).map_or(0, |m| m.held());
                                format!(" split[other={} {} held={}]", p.world, if p.on_top { "top" } else { "bottom" }, held)
                            });
                            format!("{} (unseen: {}){split} activity={}", core.current_world().map_or("-", |w| w.name.as_str()), unseen.join(" "), core.activity)
                        };
                        let main = view.read(app);
                        let mut line = format!("snapshot-worlds: {arg} main={}", describe(main));
                        for (i, f) in main.link.follower_views().iter().enumerate() {
                            if let Some(f) = f.upgrade() {
                                line.push_str(&format!(" view{i}={}", describe(f.read(app))));
                            }
                        }
                        println!("{line}");
                    });
                    Vec::new()
                }
                // Text Reveal's New Only: each world's seen mark and how many of its lines
                // are newer than it (what a switch to the world types on).
                "reveal" => {
                    cx.run_until_parked();
                    cx.update(|app| {
                        let v = view.read(app);
                        let core = &v.session.core;
                        let worlds: Vec<String> = core.worlds.iter().map(|w| {
                            let seen = v.textdiv.seen(&w.name);
                            let newer = w.lines.iter().filter(|l| !l.from_archive && l.seq.is_some_and(|s| seen.is_none_or(|m| s > m))).count();
                            format!("{}[lines={} seen={} newer={}]", w.name, w.lines.len(), seen.map_or("-".to_string(), |s| s.to_string()), newer)
                        }).collect();
                        println!(
                            "snapshot-reveal: {arg} current={} new_only={} {}",
                            core.current_world().map_or("-", |w| w.name.as_str()),
                            v.reveal_new_only,
                            worlds.join(" ")
                        );
                    });
                    Vec::new()
                }
                // A capture of the main window now, as well as the one at the end.
                // The target window (`win:`; the main one until then) as a PNG.
                "shot" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(target, |_, w, app| {
                        let _ = w.draw(app);
                    });
                    await_pictures(&mut cx, window.into(), &view);
                    let _ = cx.update_window(target, |_, w, app| {
                        let _ = w.draw(app);
                    });
                    match cx.capture_screenshot(target) {
                        Ok(image) => match image.save(arg) {
                            Ok(()) => println!("snapshot: {arg} ({}x{})", image.width(), image.height()),
                            Err(e) => fail(&format!("can't write {arg}: {e}")),
                        },
                        Err(e) => fail(&format!("rendering failed: {e:#}")),
                    }
                    Vec::new()
                }
                "sleep" => {
                    std::thread::sleep(Duration::from_millis(nums.first().copied().unwrap_or(0.0) as u64));
                    Vec::new()
                }
                // This window's separator bar: its items (src/sepbar.rs).
                "sepbar" => {
                    cx.run_until_parked();
                    cx.update(|app| println!("snapshot-sepbar: {arg} {}", view.read(app).bar_report()));
                    Vec::new()
                }
                // The Theme Editor's separator bar and where to press its chips (open the
                // window first: `open:theme`).
                "bared" => {
                    use super::windows::{Kind, theme_editor::ThemeEditor};
                    let handle = cx.update(|app| view.read(app).windows.handle(Kind::ThemeEditor)).unwrap_or_else(|| fail("the theme editor isn't open"));
                    cx.run_until_parked();
                    let _ = cx.update_window(handle, |_, w, app| {
                        let _ = w.draw(app);
                    });
                    cx.update(|app| {
                        let editor = view.read(app).windows.frame(Kind::ThemeEditor).and_then(|f| f.read(app).content::<ThemeEditor>());
                        let text = editor.map_or("none".to_string(), |e| e.read(app).bar.read(app).report());
                        println!("snapshot-bared: {arg} {text}");
                    });
                    Vec::new()
                }
                // Where the tabs and the icon bar are, and a drag of one in progress (its
                // target edge), without drawing.
                "bars" => {
                    cx.run_until_parked();
                    let report = cx.update(|app| view.read(app).bars_report());
                    println!("snapshot-bars: {arg} {report}");
                    Vec::new()
                }
                // The main view's zoom (Ctrl+plus/minus/0, ui/zoom.rs): its level, the text
                // size it draws at and the target window's content size, without drawing.
                "zoom" => {
                    let _ = cx.update_window(target, |_, w, app| {
                        let v = view.read(app);
                        let vs = w.viewport_size();
                        println!("snapshot-zoom: {arg} level={} text={:.2} viewport={}x{}", v.zoom.level(), v.text_size(), f32::from(vs.width), f32::from(vs.height));
                    });
                    Vec::new()
                }
                // The target window resized to W,H as the platform would report it
                // (ui/sizepopup.rs): the headless window only stores a size, so the bounds
                // report is made here - what the platform's resize callback calls - then
                // the frame the new layout asks for. With no size the bounds are reported
                // as they stand: a move, or what follows the zoom's own resize.
                "resize" => {
                    let _ = cx.update_window(target, |_, w, app| {
                        if let (Some(width), Some(height)) = (nums.first(), nums.get(1)) {
                            w.resize(gpui::size(px(*width), px(*height)));
                        }
                        w.bounds_changed(app);
                    });
                    cx.run_until_parked();
                    let _ = cx.update_window(target, |_, w, app| {
                        let _ = w.draw(app);
                        w.simulate_next_frame(app);
                    });
                    cx.run_until_parked();
                    let _ = cx.update_window(target, |_, w, app| {
                        let _ = w.draw(app);
                    });
                    Vec::new()
                }
                // The main view's size popup (its label, or none), the cells its output
                // was last laid out to (the focused pane's, where the popup's are the
                // whole output's) and the target window's content size, without drawing.
                "size" => {
                    cx.run_until_parked();
                    let _ = cx.update_window(target, |_, w, app| {
                        let v = view.read(app);
                        let vs = w.viewport_size();
                        let cells = {
                            let s = v.scroll.borrow();
                            crate::sizepopup::label(s.view_cols, s.view_rows)
                        };
                        let popup = v.size_popup_label().unwrap_or_else(|| "none".to_string());
                        println!("snapshot-size: {arg} popup={popup} cells={cells} viewport={}x{}", f32::from(vs.width), f32::from(vs.height));
                    });
                    Vec::new()
                }
                // The connection and its dialog as they stand, without drawing (`state:`
                // draws first, which runs what the view queued for its next frame).
                "peek" => {
                    cx.update(|app| {
                        let v = view.read(app);
                        println!(
                            "snapshot-peek: {arg} status={:?} conn_log={} queued_for_next_frame={}",
                            v.session.core.status(),
                            v.surf.stack.is_open(&super::dialogs::Kind::ConnectionLog),
                            v.surf.later.len()
                        );
                    });
                    Vec::new()
                }
                // The view's clock, once (the real window's 250 ms timer, which this
                // harness doesn't run): keepalives, watchdogs, a reconnect that's due.
                "tick" => {
                    cx.update_window(window.into(), |_, w, app| view.update(app, |v, cx| v.tick(w, cx))).expect("tick");
                    cx.run_until_parked();
                    Vec::new()
                }
                "wait" => {
                    cx.advance_clock(Duration::from_millis(nums.first().copied().unwrap_or(0.0) as u64));
                    Vec::new()
                }
                other => fail(&format!("unknown input step {other}")),
            };
            for ev in events {
                cx.update_window(target, |_, window, app| {
                    let _ = window.dispatch_event(ev, app);
                })
                .expect("dispatch an event");
                // What the event had a browser open (a web link, a picture), if anything.
                if let Some(url) = super::links::take_opened() {
                    println!("snapshot-opened: {url}");
                }
                cx.run_until_parked();
                // A click can close the window it was in (Close, Ok): that's fine.
                let _ = cx.update_window(target, |_, window, app| {
                    let _ = window.draw(app);
                });
            }
        }
        if let Some(text) = cx.update(|app| app.read_from_clipboard()).and_then(|c| c.text()) {
            println!("snapshot-clipboard: {}", text.replace('\n', "\\n"));
        }
    }
    // CLAY_SNAPSHOT_BENCH=1: time frames scrolling the buffer and taking in 200 lines a
    // second, and report memory (the CPU side of the phase 2 performance targets). With
    // CLAY_SNAPSHOT_BENCH_PREFILL=N the shown world first takes N lines (a long session's
    // buffer); CLAY_SNAPSHOT_BENCH_BG=1 sends every line to world 1 as well (a background
    // world never switched to); CLAY_SNAPSHOT_BENCH_BURST=N ends with N lines arriving in
    // one wake, as N messages and then as one (a flood).
    if std::env::var_os("CLAY_SNAPSHOT_BENCH").is_some() {
        bench(&mut cx, window.into(), &view);
    }
    // CLAY_SNAPSHOT_WINDOW=help (etc.): photograph that window, opened by an `open:` step,
    // instead of the main one.
    let target: gpui::AnyWindowHandle = match std::env::var("CLAY_SNAPSHOT_WINDOW").ok().filter(|k| !k.is_empty()).as_deref() {
        Some(kind) => {
            let handle = if kind == "view" {
                cx.update(|app| view.read(app).link.follower_window(0)).unwrap_or_else(|| fail("no /window is open"))
            } else {
                let kind = window_kind(kind);
                cx.update(|app| view.read(app).windows.handle(kind)).unwrap_or_else(|| fail("that window isn't open (add an open: step)"))
            };
            cx.run_until_parked();
            cx.update_window(handle, |_, w, app| {
                let _ = w.draw(app);
            })
            .expect("draw the window");
            handle
        }
        None => {
            // Events sent to another window can change this one (a font preview).
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, app| {
                let _ = w.draw(app);
            })
            .expect("draw the main window");
            await_pictures(&mut cx, window.into(), &view);
            window.into()
        }
    };
    match cx.capture_screenshot(target) {
        Ok(image) => {
            if let Err(e) = image.save(out) {
                eprintln!("snapshot: can't write {out}: {e}");
                std::process::exit(1);
            }
            println!("snapshot: {} ({}x{})", out, image.width(), image.height());
        }
        Err(e) => {
            eprintln!("snapshot: rendering failed: {e:#}");
            std::process::exit(1);
        }
    }
    if use_cache {
        let (key, worlds, superseded) = cx.update(|app| {
            view.update(app, |v, _| (v.session.core.cache_key().cloned(), v.session.core.cache_snapshot(), v.session.core.take_superseded_cache()))
        });
        if let Some(key) = key.filter(|_| !worlds.is_empty()) {
            if crate::native_gui::core::cache::save(&key, &worlds) {
                if let Some(old) = superseded {
                    crate::native_gui::core::cache::forget(&old);
                }
            }
        }
    }
}

/// Frame-time statistics, in milliseconds: mean, 95th percentile, worst.
fn stats(mut ms: Vec<f64>) -> (f64, f64, f64) {
    ms.sort_by(f64::total_cmp);
    let mean = ms.iter().sum::<f64>() / ms.len().max(1) as f64;
    let p95 = ms.get(ms.len() * 95 / 100).copied().unwrap_or(0.0);
    (mean, p95, ms.last().copied().unwrap_or(0.0))
}

fn rss_mb() -> f64 {
    crate::platform::process_stats().resident.map_or(0.0, |b| b as f64 / (1024.0 * 1024.0))
}

fn bench(cx: &mut HeadlessAppContext, window: gpui::AnyWindowHandle, view: &gpui::Entity<ClayView>) {
    let draw = |cx: &mut HeadlessAppContext| -> f64 {
        let t = Instant::now();
        cx.update_window(window, |_, window, app| {
            let _ = window.draw(app);
        })
        .expect("draw");
        t.elapsed().as_secs_f64() * 1000.0
    };
    let with_view = |cx: &mut HeadlessAppContext, f: &mut dyn FnMut(&mut ClayView, &mut gpui::Context<ClayView>)| {
        cx.update(|app| view.update(app, |v, cx| f(v, cx)));
    };
    let mut lines = 0;
    with_view(cx, &mut |v, _| lines = v.session.core.current_world().map_or(0, |w| w.lines.len()));
    println!("bench: {lines} lines in the current world, RSS {:.0} MB", rss_mb());
    let env_n = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let background = env_n("CLAY_SNAPSHOT_BENCH_BG") > 0;
    let targets = |v: &ClayView| -> Vec<usize> {
        let mut t = vec![v.session.core.current];
        if background && v.session.core.worlds.len() > 1 && v.session.core.current != 1 {
            t.push(1);
        }
        t
    };
    // A long session's buffer: N lines, 100 to a message, before anything is timed.
    let prefill = env_n("CLAY_SNAPSHOT_BENCH_PREFILL");
    if prefill > 0 {
        let t = Instant::now();
        let (mut core_s, mut after_s) = (0.0f64, 0.0f64);
        with_view(cx, &mut |v, cx| {
            for w in targets(v) {
                let mut sent = 0;
                while sent < prefill {
                    let n = (prefill - sent).min(100);
                    let (c, a) = feed_lines(v, cx, w, n as usize, true);
                    core_s += c;
                    after_s += a;
                    sent += n;
                }
            }
        });
        cx.run_until_parked();
        let frame_ms = draw(cx);
        with_view(cx, &mut |v, _| lines = v.session.core.current_world().map_or(0, |w| w.lines.len()));
        println!(
            "bench: prefill {prefill} lines{} took {:.0} ms (core {:.0} ms, follow-up {:.0} ms), first frame after {frame_ms:.2} ms, {lines} lines held, RSS {:.0} MB",
            if background { " (and the background world)" } else { "" },
            t.elapsed().as_secs_f64() * 1000.0,
            core_s * 1000.0,
            after_s * 1000.0,
            rss_mb()
        );
    }

    // Scrolling: three rows a frame (a wheel notch) up through the buffer, then a page at a
    // time back down, 600 frames.
    let mut ms = Vec::new();
    for k in 0..600 {
        let rows = if k < 400 { -3 } else { 30 };
        with_view(cx, &mut |v, cx| {
            v.user_scroll(rows);
            cx.notify();
        });
        cx.run_until_parked();
        ms.push(draw(cx));
    }
    let (mean, p95, worst) = stats(ms);
    println!("bench: scroll  frames {mean:.2} ms mean, {p95:.2} ms p95, {worst:.2} ms worst (60 fps = 16.7 ms)");

    // Incoming: 200 lines a second at 60 frames a second, following the bottom, 10 s.
    with_view(cx, &mut |v, _| v.scroll.borrow_mut().follow_bottom());
    let (mut ms, mut work) = (Vec::new(), 0.0);
    let (mut core_s, mut after_s) = (0.0f64, 0.0f64);
    let started = Instant::now();
    for frame in 0..600u64 {
        let due = ((frame + 1) * 200 / 60) - (frame * 200 / 60);
        with_view(cx, &mut |v, cx| {
            for w in targets(v) {
                for _ in 0..due {
                    let (c, a) = feed_lines(v, cx, w, 1, false);
                    core_s += c;
                    after_s += a;
                }
            }
        });
        // (The test executor's own turn isn't counted: the real event loop has none.)
        cx.run_until_parked();
        let frame_ms = draw(cx);
        ms.push(frame_ms);
        work += frame_ms / 1000.0;
    }
    work += core_s + after_s;
    let (mean, p95, worst) = stats(ms);
    println!(
        "bench: incoming frames {mean:.2} ms mean, {p95:.2} ms p95, {worst:.2} ms worst; drawing every frame and handling the lines took {:.1}% of one core over 10 s of 200 lines/s (ran in {:.1} s)",
        work / 10.0 * 100.0,
        started.elapsed().as_secs_f64()
    );
    println!("bench: of which the client core {:.0} ms and the view's follow-up {:.0} ms", core_s * 1000.0, after_s * 1000.0);
    // A flood: N lines in one wake, first as N messages, then as one message.
    let burst = env_n("CLAY_SNAPSHOT_BENCH_BURST");
    if burst > 0 {
        for one_message in [false, true] {
            let (mut core_s, mut after_s) = (0.0f64, 0.0f64);
            let t = Instant::now();
            with_view(cx, &mut |v, cx| {
                for w in targets(v) {
                    if one_message {
                        let (c, a) = feed_lines(v, cx, w, burst as usize, true);
                        core_s += c;
                        after_s += a;
                    } else {
                        for _ in 0..burst {
                            let (c, a) = feed_lines(v, cx, w, 1, false);
                            core_s += c;
                            after_s += a;
                        }
                    }
                }
            });
            let handled_ms = t.elapsed().as_secs_f64() * 1000.0;
            cx.run_until_parked();
            let frame_ms = draw(cx);
            println!(
                "bench: burst of {burst} lines as {} handled in {handled_ms:.1} ms (core {:.1} ms, follow-up {:.1} ms), next frame {frame_ms:.2} ms",
                if one_message { "one message" } else { "one message each" },
                core_s * 1000.0,
                after_s * 1000.0
            );
        }
    }
    with_view(cx, &mut |v, _| lines = v.session.core.current_world().map_or(0, |w| w.lines.len()));
    println!("bench: {lines} lines held after, RSS {:.0} MB", rss_mb());
}

/// Feed `n` bench lines to world `world_index` through the view's own path, as one
/// `ServerData` (`batch`) or one message each; the seconds the client core and the view's
/// follow-up took.
fn feed_lines(v: &mut ClayView, cx: &mut gpui::Context<ClayView>, world_index: usize, n: usize, batch: bool) -> (f64, f64) {
    let (mut core_s, mut after_s) = (0.0f64, 0.0f64);
    let mut send = |v: &mut ClayView, cx: &mut gpui::Context<ClayView>, count: usize| {
        let next = v.session.core.worlds.get(world_index).map_or(1, |w| w.seen.max_seen() + 1);
        let data: String = (0..count as u64)
            .map(|i| format!("\x1b[1;32mbench\x1b[0m line {}: the quick brown fox jumps over the lazy dog, again and again until it wraps\n", next + i))
            .collect();
        let msg = crate::websocket::WsMessage::ServerData {
            world_index,
            data,
            is_viewed: true,
            ts: 0,
            from_server: true,
            seq: next,
            end_seq: Some(next + count as u64 - 1),
            flush: false,
            gagged: false,
            archive_sourced: false,
            highlight_colors: Vec::new(), originals: Vec::new(),
        };
        let t0 = Instant::now();
        let fx = v.session.handle(crate::native_gui::core::client::Input::Message(Box::new(msg)));
        let t1 = Instant::now();
        v.after(fx, cx);
        core_s += (t1 - t0).as_secs_f64();
        after_s += t1.elapsed().as_secs_f64();
    };
    if batch {
        send(v, cx, n);
    } else {
        for _ in 0..n {
            send(v, cx, 1);
        }
    }
    (core_s, after_s)
}

fn fail(why: &str) -> ! {
    eprintln!("snapshot: {why}");
    std::process::exit(1);
}
