//! The Theme Editor's Separator Bar section (theme-editor.html `buildBarEditor`; user requests
//! 2026-12-28): one interface's bar as chips to drag along it or off it, and under it the
//! list of the items that aren't on it, to add at its end. src/sepbar.rs has the rules both
//! editors share. Nothing is sent before Save.
//!
//! A press on a chip puts a layer over the window (`drag_layer`) that takes every move and
//! the release, so a drag works wherever the pointer goes; one that never moves
//! `BAR_DRAG_SLOP_PX` is a click.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, anchored, canvas, deferred, div, point, prelude::*, px, relative,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use gpui_component::tooltip::Tooltip;

use crate::native_gui::ui::ClayView;
use crate::native_gui::ui::chrome::SANS_LH;
use crate::native_gui::ui::kit::{Btn, Kit, Pick};
use crate::sepbar::{self, Arg, BarItem, Bars, EditorState, Layout, Offer};
use crate::websocket::WsMessage;

gpui::actions!(bar_editor, [NextItem, PrevItem]);

const CONTEXT: &str = "BarEditor";

/// Tab as an action: the window's own (the next control) takes the key before any
/// key-down handler sees it. The second context is for the text field, which has a Tab too.
pub fn bind_keys(cx: &mut gpui::App) {
    for at in [Some(CONTEXT), Some("BarEditor > Input")] {
        cx.bind_keys([gpui::KeyBinding::new("tab", NextItem, at), gpui::KeyBinding::new("shift-tab", PrevItem, at)]);
    }
}

/// How far outside the bar a chip may be dropped and still land on it.
const DROP_MARGIN: f32 = 14.0;

/// What the keyboard stands on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    /// The bar's item at this place: its options show.
    Bar(usize),
    /// The list of items to add.
    List,
}

struct ItemDrag {
    /// The dragged item's place on the bar.
    from: usize,
    start: Point<Pixels>,
    at: Point<Pixels>,
    moving: bool,
    /// Where it would land; `None` off the bar.
    over: Option<usize>,
}

pub struct BarEditor {
    main: WeakEntity<ClayView>,
    focus: FocusHandle,
    /// `None` until the server's state came, or from a server before layouts: no section.
    info: Option<EditorState>,
    key: String,
    bars: Bars,
    saved: Bars,
    /// The clock was put on a bar while Show Clock is Off: Save turns it on.
    clock_on: bool,
    chosen: Option<At>,
    /// The highlighted row of the list, as what it adds.
    picked: Option<BarItem>,
    list: ScrollHandle,
    drag: Option<ItemDrag>,
    pick: Option<Pick>,
    arg: Entity<InputState>,
    chips: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// The bar's one line's box, or a phone's two.
    strips: Rc<Cell<[Bounds<Pixels>; 2]>>,
}

impl BarEditor {
    pub fn new(main: WeakEntity<ClayView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let arg = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&arg, window, |this, input, ev: &InputEvent, _w, cx| {
            if let InputEvent::Change = ev {
                let typed = sepbar::clean_arg(&input.read(cx).value());
                this.set_arg(typed, cx);
            }
        })
        .detach();
        Self {
            main,
            focus: cx.focus_handle().tab_stop(true),
            info: None,
            key: sepbar::GUI.to_string(),
            bars: Bars::new(),
            saved: Bars::new(),
            clock_on: false,
            chosen: None,
            picked: None,
            list: ScrollHandle::new(),
            drag: None,
            pick: None,
            arg,
            chips: Default::default(),
            strips: Default::default(),
        }
    }

    /// The server's state (`ThemeEditorState`), which also comes after a theme is added or
    /// deleted: unsaved changes stay then.
    pub fn state(&mut self, info: Option<&EditorState>, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.modified();
        self.info = info.cloned();
        let Some(info) = &self.info else { return cx.notify() };
        self.saved = sepbar::from_wire(&info.bars);
        if !changed {
            self.bars = self.saved.clone();
        }
        let options: Vec<(&str, &str)> = info.interfaces.iter().map(|(k, l)| (k.as_str(), l.as_str())).collect();
        if let Some(pick) = self.pick.as_mut() {
            pick.replace(&options, &self.key, window, cx);
        } else {
            let pick = Pick::new(&options, &self.key, window, cx);
            cx.subscribe(&pick.state, |this, _, _: &gpui_component::select::SelectEvent<Vec<SharedString>>, cx| {
                if let Some(key) = this.pick.as_ref().map(|p| p.value(cx)).filter(|k| sepbar::valid_key(k)) {
                    this.key = key;
                    this.chosen = None;
                    this.picked = None;
                    cx.notify();
                }
            })
            .detach();
            self.pick = Some(pick);
        }
        cx.notify();
    }

    pub fn modified(&self) -> bool {
        self.bars != self.saved || self.clock_on
    }

    pub fn has_section(&self) -> bool {
        self.info.is_some()
    }

    pub fn layout(&self) -> Layout {
        sepbar::layout_for(&self.bars, &self.key)
    }

    /// What Save sends before `SaveThemeFile`.
    pub fn messages(&self) -> Vec<WsMessage> {
        let mut changes = sepbar::changes(&self.saved, &self.bars);
        // Only the clock's switch changed (its chip was taken off and put back).
        if changes.is_empty() && self.clock_on {
            changes.push((self.key.clone(), self.layout()));
        }
        changes.into_iter().map(|(key, l)| WsMessage::UpdateSeparatorBar { key, layout: sepbar::specs(&l), clock_on: self.clock_on }).collect()
    }

    pub fn saved(&mut self, cx: &mut Context<Self>) {
        self.saved = self.bars.clone();
        if let Some(info) = self.info.as_mut() {
            info.clock |= self.clock_on;
        }
        self.clock_on = false;
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.bars = self.saved.clone();
        self.clock_on = false;
        self.chosen = None;
        cx.notify();
    }

    fn put(&mut self, layout: Layout, cx: &mut Context<Self>) {
        sepbar::set(&mut self.bars, &self.key.clone(), layout);
        // The clock taken off again: nothing to turn on.
        if self.clock_on && !self.bars.values().flatten().any(|i| i.id == "clock") {
            self.clock_on = false;
        }
        cx.notify();
        cx.emit(BarEdited);
    }

    fn choose(&mut self, which: Option<At>, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = which;
        if let Some(At::Bar(i)) = self.chosen {
            if let Some(item) = self.layout().get(i) {
                let typed = item.arg.clone();
                self.arg.update(cx, |a, cx| a.set_value(typed, window, cx));
            }
        }
        cx.notify();
    }

    fn set_arg(&mut self, arg: String, cx: &mut Context<Self>) {
        let Some(At::Bar(i)) = self.chosen else { return };
        let mut layout = self.layout();
        if let Some(item) = layout.get_mut(i).filter(|i| i.arg != arg && i.kind().is_some_and(|k| k.arg != Arg::None)) {
            item.arg = arg;
            self.put(layout, cx);
        }
    }

    fn offers(&self) -> Vec<Offer> {
        self.info.as_ref().map_or(Vec::new(), |info| sepbar::available(&self.key, &self.layout(), info))
    }

    /// The highlighted row's item goes on the bar, last. The highlight stays with it, or goes
    /// to the row that takes its place.
    fn add(&mut self, cx: &mut Context<Self>) {
        let offers = self.offers();
        let Some(at) = self.picked.as_ref().and_then(|p| offers.iter().position(|o| o.item == *p)) else { return };
        let mut layout = self.layout();
        if layout.len() >= sepbar::MAX_ITEMS {
            return;
        }
        let item = offers[at].item.clone();
        if item.id == "clock" && self.info.as_ref().is_some_and(|i| !i.clock) {
            self.clock_on = true;
        }
        layout.push(item.clone());
        self.put(layout, cx);
        let left = self.offers();
        self.picked = left.iter().find(|o| o.item == item).or(left.get(at)).or(left.last()).map(|o| o.item.clone());
        if self.chosen != Some(At::List) {
            self.chosen = None;
        }
    }

    fn pick_row(&mut self, by: isize, cx: &mut Context<Self>) {
        let offers = self.offers();
        let at = self.picked.as_ref().and_then(|p| offers.iter().position(|o| o.item == *p));
        let to = at.map_or(0, |a| a as isize + by).clamp(0, offers.len().max(1) as isize - 1) as usize;
        self.picked = offers.get(to).map(|o| o.item.clone());
        self.list.scroll_to_item(to);
        cx.notify();
    }

    fn remove(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut layout = self.layout();
        if layout.get(i).is_some_and(|item| sepbar::removable(item, &self.key)) {
            layout.remove(i);
            // The chip that takes its place, if there is one on its line.
            let line = sepbar::lines(&layout).into_iter().find(|l| l.contains(&i) || l.end == i);
            let next = line.filter(|l| !l.is_empty()).map(|l| At::Bar(i.min(l.end - 1)));
            let was = self.chosen == Some(At::Bar(i));
            self.put(layout, cx);
            self.choose(next.filter(|_| was), window, cx);
        }
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(At::Bar(i)) = self.chosen else { return };
        let mut layout = self.layout();
        let to = i as isize + by;
        if i < layout.len() && (0..layout.len() as isize).contains(&to) {
            layout.swap(i, to as usize);
            self.put(layout, cx);
            self.choose(Some(At::Bar(to as usize)), window, cx);
        }
    }

    /// Tab and Shift+Tab: along the bar's chips, then the list, then on to the window's next
    /// control.
    fn tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let typing = self.arg.read(cx).focus_handle(cx).is_focused(window);
        if self.info.is_none() || !(typing || self.focus.is_focused(window)) {
            return cx.propagate();
        }
        let layout = self.layout();
        let stops: Vec<At> = (0..layout.len()).filter(|i| layout[*i].id != sepbar::ROW).map(At::Bar).chain([At::List]).collect();
        let next = match self.chosen.as_ref().and_then(|c| stops.iter().position(|s| s == c)) {
            Some(at) if back => at.checked_sub(1),
            Some(at) => Some(at + 1).filter(|n| *n < stops.len()),
            None if back => None,
            None => Some(0),
        };
        if typing {
            window.focus(&self.focus, cx);
        }
        let next = next.map(|n| stops[n]);
        let leaving = next.is_none();
        if next == Some(At::List) && self.picked.is_none() {
            self.pick_row(0, cx);
        }
        self.choose(next, window, cx);
        if leaving {
            cx.propagate();
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The text field has its own keys.
        if self.arg.read(cx).focus_handle(cx).is_focused(window) || self.info.is_none() {
            return;
        }
        let mods = &ev.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        match ev.keystroke.key.as_str() {
            "escape" if self.drag.is_some() => self.drag = None,
            "up" if self.chosen == Some(At::List) => self.pick_row(-1, cx),
            "down" if self.chosen == Some(At::List) => self.pick_row(1, cx),
            "left" => self.step(-1, window, cx),
            "right" => self.step(1, window, cx),
            "delete" | "backspace" => match self.chosen {
                Some(At::Bar(i)) => self.remove(i, window, cx),
                _ => return,
            },
            "enter" | "space" => match self.chosen {
                Some(At::List) => self.add(cx),
                _ => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn press(&mut self, from: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.drag = Some(ItemDrag { from, start: at, at, moving: false, over: None });
        cx.notify();
    }

    fn moved(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let layout = self.layout();
        let box_of = |b: &Bounds<Pixels>| (f32::from(b.left()), f32::from(b.top()), f32::from(b.right()), f32::from(b.bottom()));
        let strips = self.strips.get().map(|b| box_of(&b));
        let strips = &strips[..sepbar::lines(&layout).len()];
        let Some(d) = self.drag.as_mut() else { return };
        // Let go outside the window: no drop.
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return cx.notify();
        }
        d.at = ev.position;
        d.moving |= (ev.position - d.start).magnitude() as f32 >= crate::interface_settings::BAR_DRAG_SLOP_PX;
        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
        let on = strips.iter().any(|s| x >= s.0 - DROP_MARGIN && x <= s.2 + DROP_MARGIN && y >= s.1 - DROP_MARGIN && y <= s.3 + DROP_MARGIN);
        d.over = (d.moving && on).then(|| {
            let chips: Vec<_> = self.chips.borrow().iter().map(box_of).collect();
            sepbar::drop_place(&layout, strips, &chips, x, y)
        });
        cx.notify();
    }

    fn dropped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else { return };
        let i = d.from;
        match (d.moving, d.over) {
            (false, _) => self.choose(Some(At::Bar(i)), window, cx),
            (true, Some(to)) => {
                let mut layout = self.layout();
                if i < layout.len() {
                    let at = sepbar::move_item(&mut layout, i, to);
                    self.put(layout, cx);
                    self.choose(Some(At::Bar(at)), window, cx);
                }
            }
            (true, None) => self.remove(i, window, cx),
        }
        cx.notify();
    }

    /// A chip's look, on the bar and under the pointer.
    fn chip(&self, k: &Kit, text: String, on: bool) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(if on { k.t.accent } else { k.t.border })
            .bg(k.t.elevated)
            .text_color(k.t.fg)
            .text_size(px(12.0))
            .whitespace_nowrap()
            .cursor_grab()
            .child(div().max_w(px(180.0)).overflow_hidden().text_ellipsis().child(text))
    }

    /// Line `n` of the bar: the chips at these places of the layout.
    fn strip(&self, k: &Kit, layout: &Layout, n: usize, line: std::ops::Range<usize>, cx: &mut Context<Self>) -> AnyElement {
        let t = &k.t;
        let over = self.drag.as_ref().and_then(|d| d.over);
        let mark = || div().w(px(0.0)).h(px(24.0)).relative().child(div().absolute().left(px(-1.5)).top(px(-3.0)).w(px(3.0)).h(px(30.0)).rounded(px(1.5)).bg(t.highlight));
        let mut strip = div().relative().flex().flex_wrap().items_center().w_full().min_h(px(36.0)).px(px(3.0)).py(px(5.0)).gap_y(px(4.0)).rounded(px(5.0)).border_1().border_color(t.border).bg(t.bar);
        for (i, item) in layout.iter().enumerate().take(line.end).skip(line.start) {
            if over == Some(i) {
                strip = strip.child(mark());
            }
            let dragged = self.drag.as_ref().is_some_and(|d| d.moving && d.from == i);
            let boxes = self.chips.clone();
            let mut chip = self
                .chip(k, sepbar::chip_text(item), self.chosen == Some(At::Bar(i)))
                .mx(px(3.0))
                .relative()
                .when(item.id == "spacer", |d| d.flex_1().min_w(px(44.0)).justify_center().border_dashed())
                .when(dragged, |d| d.opacity(0.35))
                .child(
                    canvas(
                        move |b, _, _| {
                            if let Some(slot) = boxes.borrow_mut().get_mut(i) {
                                *slot = b;
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                );
            if sepbar::removable(item, &self.key) {
                let (dim, fg) = (t.muted, t.error);
                chip = chip.child(
                    div()
                        .id(SharedString::from(format!("bar-chip-x-{i}")))
                        .text_color(dim)
                        .hover(move |s| s.text_color(fg))
                        .cursor_pointer()
                        .child("×")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, w, cx| this.remove(i, w, cx))),
                );
            }
            let tip: SharedString = item.kind().map_or("From a newer Clay: kept, not drawn".to_string(), |k| format!("{}: {}", k.label, k.hint)).into();
            strip = strip.child(
                chip.id(SharedString::from(format!("bar-chip-{i}")))
                    .when(self.drag.is_none(), |d| d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, w, cx| this.press(i, ev.position, w, cx))),
            );
        }
        if over == Some(line.end) {
            strip = strip.child(mark());
        }
        let cell = self.strips.clone();
        let set = move |b| {
            let mut all = cell.get();
            all[n] = b;
            cell.set(all);
        };
        strip.child(canvas(move |b, _, _| set(b), |_, _, _, _| {}).absolute().inset_0()).into_any_element()
    }

    /// The items that can be added, one to a row; a double click adds.
    fn list(&self, k: &Kit, offers: &[Offer], cx: &mut Context<Self>) -> AnyElement {
        let t = &k.t;
        let edge = if self.chosen == Some(At::List) { t.accent } else { t.border };
        let rows = div()
            .id("bar-list")
            .role(gpui::accesskit::Role::ListBox)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.list)
            .rounded(px(5.0))
            .border_1()
            .border_color(edge)
            .bg(t.elevated)
            .flex()
            .flex_col()
            .children(offers.iter().map(|o| {
                let on = self.picked.as_ref() == Some(&o.item);
                let (hover, item) = (t.hover, o.item.clone());
                div()
                    .id(SharedString::from(format!("bar-offer-{}", o.item.spec())))
                    .role(gpui::accesskit::Role::ListBoxOption)
                    .aria_label(o.label.clone())
                    .flex()
                    .flex_shrink_0()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(4.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.accent).text_color(k.field_bg))
                    .when(!on, |d| d.hover(move |s| s.bg(hover)))
                    .child(div().w(px(190.0)).flex_shrink_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(o.label.clone()))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.5)).when(!on, |d| d.text_color(t.muted)).child(o.hint))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, w, cx| {
                        w.focus(&this.focus, cx);
                        this.chosen = Some(At::List);
                        // The second click of two on this row: the row an Add brings under
                        // the pointer isn't added by the same clicks.
                        if ev.click_count() == 2 && this.picked.as_ref() == Some(&item) {
                            this.add(cx);
                        } else {
                            this.picked = Some(item.clone());
                        }
                        cx.notify();
                    }))
            }));
        // Its scroll bar is there as long as there is more than fits.
        let bar = Scrollbar::vertical(&self.list).id("bar-list-scroll").mode(ScrollbarMode::Always);
        div().relative().flex_1().min_h(px(72.0)).child(rows).child(div().absolute().inset_0().child(bar)).into_any_element()
    }

    /// The chosen chip's options.
    fn options(&self, k: &Kit, layout: &Layout, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &k.t;
        let Some(At::Bar(i)) = self.chosen else { return None };
        let item = layout.get(i)?;
        let kind = item.kind()?;
        let small = |id: &'static str, label: &'static str, on: bool, f: fn(&mut BarEditor, usize, &mut Window, &mut Context<BarEditor>), cx: &mut Context<Self>| {
            let click: Option<crate::native_gui::ui::kit::Click> = on.then(|| Box::new(cx.listener(move |this: &mut BarEditor, _: &gpui::ClickEvent, w: &mut Window, cx: &mut Context<BarEditor>| f(this, i, w, cx))) as _);
            k.button(id, label, Btn::Plain, click).px(px(8.0)).py(px(2.0))
        };
        let mut box_ = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(8.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(t.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().font_weight(FontWeight::BOLD).flex_shrink_0().child(kind.label))
                    .child(div().flex_1().min_w_0().text_color(t.muted).text_size(px(11.5)).child(kind.hint))
                    .child(small("bar-left", "◀", i > 0, |this, _, w, cx| this.step(-1, w, cx), cx))
                    .child(small("bar-right", "▶", i + 1 < layout.len(), |this, _, w, cx| this.step(1, w, cx), cx))
                    .child(small("bar-remove", "Remove", sepbar::removable(item, &self.key), |this, i, w, cx| this.remove(i, w, cx), cx)),
            );
        if matches!(kind.arg, Arg::Text | Arg::Stat) {
            box_ = box_.child(k.input(&self.arg));
        }
        Some(box_.into_any_element())
    }

    /// Over the whole window while a chip is pressed: every move and the release come here,
    /// and the chip goes with the pointer.
    fn drag_layer(&self, k: &Kit, layout: &Layout, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.drag.as_ref()?;
        let item = layout.get(d.from)?;
        let text = sepbar::chip_text(item);
        let leaving = d.over.is_none() && sepbar::removable(item, &self.key);
        let ghost = d.moving.then(|| {
            self.chip(k, if leaving { format!("× {text}") } else { text }, true)
                .absolute()
                .left(d.at.x + px(8.0))
                .top(d.at.y + px(14.0))
                .opacity(0.9)
                .when(leaving, |e| e.border_color(k.t.error).text_color(k.t.error))
        });
        let size = window.viewport_size();
        let layer = div()
            .id("bar-drag-layer")
            .occlude()
            .w(size.width)
            .h(size.height)
            .cursor(if d.moving { gpui::CursorStyle::ClosedHand } else { gpui::CursorStyle::OpenHand })
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _w, cx| this.moved(ev, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, w, cx| this.dropped(w, cx)))
            .children(ghost);
        Some(deferred(anchored().position(point(px(0.0), px(0.0))).child(layer)).with_priority(5).into_any_element())
    }

    /// The editor as the snapshot harness's `bared` step prints it: its bar, and where to
    /// press each chip and each row of the list.
    #[cfg(feature = "native-gui-snapshot")]
    pub fn report(&self) -> String {
        let at: Vec<String> = self.chips.borrow().iter().map(|b| format!("{:.0},{:.0}", f32::from(b.center().x) - 8.0, f32::from(b.center().y))).collect();
        let offers = self.offers();
        let row = |i: usize| self.list.bounds_for_item(i).map_or("?".to_string(), |b| format!("{:.0},{:.0}", f32::from(b.center().x), f32::from(b.center().y)));
        let listed: Vec<String> = offers.iter().enumerate().map(|(i, o)| format!("{}@{}", o.item.spec(), row(i))).collect();
        format!(
            "key={} modified={} chosen={:?} picked={:?} clock_on={} chips=[{}] list=[{}] {}",
            self.key,
            self.modified(),
            self.chosen,
            self.picked.as_ref().map(BarItem::spec),
            self.clock_on,
            at.join(" "),
            listed.join(" "),
            sepbar::specs(&self.layout()).join(" ")
        )
    }
}

/// The bar changed: the Theme Editor's own mark and preview follow.
pub struct BarEdited;
impl gpui::EventEmitter<BarEdited> for BarEditor {}

impl Focusable for BarEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BarEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(k) = self.main.upgrade().map(|m| m.read(cx).kit()) else { return div().into_any_element() };
        let Some(info) = self.info.clone() else { return div().into_any_element() };
        let t = k.t.clone();
        let layout = self.layout();
        let label = |s: &'static str| div().text_size(px(11.0)).text_color(t.muted).child(s);
        self.chips.borrow_mut().resize(layout.len(), Bounds::default());
        let lines = sepbar::lines(&layout);
        let two = lines.len() > 1;
        let strips: Vec<AnyElement> = lines
            .into_iter()
            .enumerate()
            .map(|(n, line)| {
                let strip = self.strip(&k, &layout, n, line, cx);
                div().flex().flex_col().gap(px(3.0)).when(two, |d| d.child(label(if n == 0 { "LINE 1" } else { "LINE 2" }))).child(strip).into_any_element()
            })
            .collect();
        let offers = self.offers();
        let can_add = layout.len() < sepbar::MAX_ITEMS && self.picked.as_ref().is_some_and(|p| offers.iter().any(|o| o.item == *p));
        let add: Option<crate::native_gui::ui::kit::Click> = can_add.then(|| Box::new(cx.listener(|this: &mut BarEditor, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<BarEditor>| this.add(cx))) as _);
        div()
            .id("bar-editor")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextItem, w, cx| this.tab(false, w, cx)))
            .on_action(cx.listener(|this, _: &PrevItem, w, cx| this.tab(true, w, cx)))
            .on_key_down(cx.listener(|this, ev, w, cx| this.on_key(ev, w, cx)))
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .line_height(relative(SANS_LH))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(label("SEPARATOR BAR"))
                    .children(self.pick.as_ref().map(|p| div().w(px(170.0)).child(p.view())))
                    .child(div().flex_1())
                    .child(
                        k.button("bar-default", "Default Bar", Btn::Plain, Some(Box::new(cx.listener(|this, _, w, cx| {
                            let usual = sepbar::default_layout(&this.key);
                            this.put(usual, cx);
                            this.choose(None, w, cx);
                        }))))
                        .px(px(10.0))
                        .py(px(3.0)),
                    ),
            )
            .children(strips)
            .child(div().text_size(px(11.5)).text_color(t.muted).child("Drag an item along the bar to move it. Press its × to take it off."))
            .children(self.options(&k, &layout, cx))
            .children(sepbar::notes(&layout, &info, self.clock_on).into_iter().map(|n| div().text_size(px(11.5)).text_color(t.muted).child(n)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(label("ITEMS YOU CAN ADD"))
                    .child(div().flex_1())
                    .child(k.button("bar-add", "Add", if can_add { Btn::Primary } else { Btn::Plain }, add).px(px(16.0)).py(px(3.0))),
            )
            .child(self.list(&k, &offers, cx))
            .children(self.drag_layer(&k, &layout, window, cx))
            .into_any_element()
    }
}
