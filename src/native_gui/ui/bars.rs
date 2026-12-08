//! The other bars around the output, as the web client draws them: the icon bar
//! (`#icon-bar`: the built-in tiles and the Actions marked as shortcuts), the world-tabs
//! ribbon (`#tabs-ribbon`) and the MUD's status panel (`#stats-panel`).

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Visibility, div, point, prelude::*, px, relative, svg,
};
use gpui_component::tooltip::Tooltip;

use super::ClayView;
use super::chrome::{MONO_LH, SANS_LH};
use super::assets::icon;
use crate::interface_settings::Bar;
use crate::native_gui::core::client;
use crate::stats::{StatEntry, StatValue};
use crate::websocket::WsMessage;

/// How far an arrow scrolls the tabs or the shortcuts.
const ARROW_STEP: f32 = 120.0;
/// The width of the world tabs when they sit beside the output (Tabs: Left/Right).
const TABS_COLUMN_WIDTH: f32 = 150.0;
/// The icon bar's padding round its tiles, the same as a row and as a column.
const ICON_BAR_PAD_X: f32 = 7.0;
const ICON_BAR_PAD_Y: f32 = 5.0;

/// The built-in tiles: (menu action, icon, label, title).
const TILES: &[(&str, &str, &str, &str)] = &[
    ("world-selector", "worlds", "Worlds", "World Selector"),
    ("actions", "actions", "Actions", "Actions"),
    ("setup", "settings", "Settings", "Settings"),
    ("filter", "find", "Find", "Find"),
    ("toggle-tags", "tags", "Tags", "Toggle Tags"),
];

/// Laid out but not drawn (`visibility: hidden`), so the row doesn't shift.
fn invisible<E: Styled>(mut e: E) -> E {
    e.style().visibility = Some(Visibility::Hidden);
    e
}

/// app.js `formatStatLabel`: HP/MP/... upper-cased, other keys title-cased.
pub fn stat_label(key: &str) -> String {
    let lower = key.to_lowercase();
    if ["hp", "mp", "mv", "xp", "lvl", "lv"].contains(&lower.as_str()) {
        return key.to_uppercase();
    }
    key.replace(['.', '_'], " ")
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            let first = c.next().map(|f| f.to_uppercase().to_string()).unwrap_or_default();
            first + &c.as_str().to_lowercase()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn stat_value(v: &StatValue) -> String {
    match v {
        StatValue::Plain(s) => s.clone(),
        StatValue::Gauge { current, maximum } => format!("{current} / {maximum}"),
    }
}

/// How full a gauge is, 0 to 1.
pub fn gauge_fill(current: &str, maximum: &str) -> f32 {
    match (current.trim().parse::<f32>(), maximum.trim().parse::<f32>()) {
        (Ok(c), Ok(m)) if c.is_finite() && m.is_finite() && m > 0.0 => (c / m).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// Scroll a strip `step` pixels along (negative is left), within its range.
fn scroll_by(handle: &gpui::ScrollHandle, step: f32) {
    let max = f32::from(handle.max_offset().x);
    let now = f32::from(handle.offset().x);
    let x = (now - step).clamp(-max, 0.0);
    handle.set_offset(point(px(x), handle.offset().y));
}

/// The icon bar's thickness as a row and as a column, roughly (the drop band's size).
const ICON_BAR_ROW_HEIGHT: f32 = 62.0;
const ICON_BAR_COLUMN_WIDTH: f32 = 68.0;
/// Above the size box (10) is nothing; below it the drop band, over menus and popups (1-3).
const BAR_DROP_PRIORITY: usize = 9;

/// A press on the tabs or the icon bar (user request 2026-12-07; app.js `attachBarMove`):
/// a click if it never moves `BAR_DRAG_SLOP_PX`, else a drag that drops the bar on the
/// window's nearest edge (`interface_settings::bar_drop_place`) and saves that place as
/// this GUI's own, as Settings' Save does (`client::move_bar`).
pub struct BarMove {
    bar: Bar,
    from: gpui::Point<gpui::Pixels>,
    /// Past the slop: a drag, and the click it ends with is no click.
    dragging: bool,
    /// Esc: the drag drops nothing, and its release is still no click.
    cancelled: bool,
    /// Where a drop now puts the bar: a place the server offers that isn't the bar's own.
    target: Option<&'static str>,
}

impl ClayView {
    /// A press on `bar`: a drag once it moves (`bar_move_drag`), else the click it is.
    fn bar_press(&mut self, bar: Bar, at: gpui::Point<gpui::Pixels>) {
        self.chrome.bar_move = Some(BarMove { bar, from: at, dragging: false, cancelled: false, target: None });
    }

    /// Whether a bar is being dragged: its tabs' and tiles' clicks are no clicks then.
    pub(super) fn bar_dragging(&self) -> bool {
        self.chrome.bar_move.as_ref().is_some_and(|m| m.dragging)
    }

    /// The pointer moved with a bar pressed: a drag past the slop, aimed at the edge
    /// under it. A move with no button held is a release outside the window: no drop.
    pub(super) fn bar_move_drag(&mut self, ev: &gpui::MouseMoveEvent, window: &gpui::Window, cx: &mut Context<Self>) {
        let Some(m) = self.chrome.bar_move.as_ref() else { return };
        if ev.pressed_button != Some(gpui::MouseButton::Left) {
            self.chrome.bar_move = None;
            cx.notify();
            return;
        }
        if m.cancelled || (!m.dragging && ((ev.position - m.from).magnitude() as f32) < crate::interface_settings::BAR_DRAG_SLOP_PX) {
            return;
        }
        let bar = m.bar;
        let size = window.viewport_size();
        let place = crate::interface_settings::bar_drop_place(f32::from(ev.position.x), f32::from(ev.position.y), f32::from(size.width), f32::from(size.height));
        let target = place.filter(|p| {
            self.session.core.settings.as_ref().is_some_and(|s| {
                crate::interface_settings::bar_drop_offered(bar, client::bar_has_profiles(s, bar), p) && client::bar_place(s, bar) != *p
            })
        });
        let Some(m) = self.chrome.bar_move.as_mut() else { return };
        if !m.dragging || m.target != target {
            m.dragging = true;
            m.target = target;
            cx.notify();
        }
    }

    /// Esc while dragging a bar: it stays where it is (true: the key is taken).
    pub(super) fn bar_move_cancel(&mut self, cx: &mut Context<Self>) -> bool {
        match self.chrome.bar_move.as_mut() {
            Some(m) if m.dragging && !m.cancelled => {
                m.cancelled = true;
                m.target = None;
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// The press let go: a drag dropped on a new place moves the bar there and saves it.
    /// Forgotten only once this release's other listeners have run, so a tab's or tile's
    /// click from the same release still sees the drag, whatever the order.
    pub(super) fn bar_move_release(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.chrome.bar_move.as_ref() else { return };
        if let (true, Some(place)) = (m.dragging, m.target) {
            let bar = m.bar;
            if let Some(msg) = self.session.core.settings.as_mut().and_then(|s| client::move_bar(s, bar, place)) {
                let fx = self.session.send(msg);
                self.after(fx, cx);
            }
        }
        let me = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = me.update(cx, |v, cx| {
                v.chrome.bar_move = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// `el` (a bar's outermost box) starts a `bar` drag when pressed; its tabs' and tiles'
    /// own clicks still work, as nothing here stops the press.
    fn bar_grip<E: gpui::InteractiveElement>(&self, el: E, bar: Bar, cx: &mut Context<Self>) -> E {
        el.on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _w, _cx| this.bar_press(bar, ev.position)))
    }

    /// While a bar is dragged: the grabbing hand everywhere, and a band along the edge a
    /// drop would put it on, saying which ("Tabs: Left"). No listeners and nothing
    /// occluded, so the root's moves and the release still arrive.
    pub(super) fn bar_drop_layer(&self) -> Option<AnyElement> {
        let m = self.chrome.bar_move.as_ref().filter(|m| m.dragging)?;
        let t = &self.chrome.tokens;
        let mut layer = div().absolute().inset_0().cursor(gpui::CursorStyle::ClosedHand);
        if let Some(place) = m.target {
            let side = matches!(place, "left" | "right");
            let thick = match (m.bar, side) {
                (Bar::Tabs, false) => super::chrome::BAR_HEIGHT,
                (Bar::Tabs, true) => TABS_COLUMN_WIDTH,
                (Bar::IconBar, false) => ICON_BAR_ROW_HEIGHT,
                (Bar::IconBar, true) => ICON_BAR_COLUMN_WIDTH,
            }
            .max(34.0);
            let mut tint = t.accent;
            tint.a = 0.18;
            let name = crate::TabsMode::OPTIONS.iter().find(|(v, _)| *v == place).map_or(place, |(_, l)| *l);
            let pill = div()
                .px(px(8.0))
                .py(px(3.0))
                .bg(t.elevated)
                .border_1()
                .border_color(t.border)
                .rounded(px(4.0))
                .font_family(self.fonts.ui.clone())
                .text_size(px(12.0))
                .line_height(relative(1.2))
                .text_color(t.fg)
                .whitespace_nowrap()
                .child(format!("{}: {name}", m.bar.label()));
            let band = div().absolute().flex().items_center().justify_center().bg(tint).border_2().border_dashed().border_color(t.accent).child(pill);
            let band = match place {
                "top" => band.top_0().left_0().right_0().h(px(thick)),
                "bottom" => band.bottom_0().left_0().right_0().h(px(thick)),
                "left" => band.top_0().bottom_0().left_0().w(px(thick)),
                _ => band.top_0().bottom_0().right_0().w(px(thick)),
            };
            layer = layer.child(band);
        }
        Some(gpui::deferred(layer).with_priority(BAR_DROP_PRIORITY).into_any_element())
    }

    /// The bars' places, as the snapshot harness's `bars` step prints them.
    #[cfg(feature = "native-gui-snapshot")]
    pub(super) fn bars_report(&self) -> String {
        let dragging = self.chrome.bar_move.as_ref().filter(|m| m.dragging).map(|m| format!(" dragging={} target={}", m.bar.name(), m.target.unwrap_or("-")));
        format!("tabs={} icon={}{}", self.tabs_mode(), self.icon_bar_place(), dragging.unwrap_or_default())
    }
    /// Where this window's icon bar goes: "top", "bottom", "left", "right" or "none" - its
    /// own place (user request 2026-11-04), else the shared setting's, under which App/Tablet
    /// shows it here (this is the desktop app).
    pub(super) fn icon_bar_place(&self) -> String {
        self.session.core.settings.as_ref().map_or_else(|| "none".to_string(), |s| s.icon_bar_for(crate::font_profile::native_key(), true))
    }

    /// A tile: an icon over a label, lifted off the bar, lit when hovered or on.
    fn tile(&self, id: gpui::SharedString, icon_name: &str, label: String, title: String, on: bool) -> gpui::Stateful<gpui::Div> {
        let t = &self.chrome.tokens;
        let (bg, fg) = if on { (t.tile_hover_bg, t.tile_hover_fg) } else { (t.tile_rest, t.fg) };
        let (hover_bg, hover_fg) = (t.tile_hover_bg, t.tile_hover_fg);
        div()
            .id(id.clone())
            .role(gpui::accesskit::Role::Button)
            .aria_label(title.clone())
            .group(id.clone())
            .flex()
            .flex_col()
            .items_center()
            .flex_shrink_0()
            .gap(px(3.0))
            .w(px(53.0))
            .pt(px(6.0))
            .px(px(3.0))
            .pb(px(5.0))
            .rounded(px(8.0))
            .bg(bg)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(svg().path(icon(icon_name)).size(px(24.0)).text_color(fg).group_hover(id.clone(), move |s| s.text_color(hover_fg)))
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .text_center()
                    .font_family(self.fonts.ui.clone()).line_height(relative(SANS_LH))
                    .text_size(px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.1))
                    .text_color(fg)
                    .group_hover(id, move |s| s.text_color(hover_fg))
                    .child(label),
            )
            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
    }

    /// A round ‹ or › arrow that scrolls the shortcuts.
    fn round_arrow(&self, id: &'static str, icon_name: &str, title: &'static str, shown: bool) -> gpui::Stateful<gpui::Div> {
        let t = &self.chrome.tokens;
        let (hover_bg, hover_fg, muted) = (t.tile_hover_bg, t.tile_hover_fg, t.muted);
        let a = div()
            .id(id)
            .group(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(17.0))
            .rounded_full()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(svg().path(icon(icon_name)).size(px(10.0)).text_color(muted).group_hover(id, move |s| s.text_color(hover_fg)))
            .tooltip(move |w, cx| Tooltip::new(title).build(w, cx));
        if shown { a } else { invisible(a) }
    }

    /// The icon bar at `place` (`icon_bar_place`): a row above or below the output, a column
    /// beside it, or nothing.
    pub(super) fn icon_bar(&self, place: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        match place {
            "top" | "bottom" => Some(self.icon_bar_row(cx)),
            "left" | "right" => Some(self.icon_bar_column(place == "left", cx)),
            _ => None,
        }
    }

    /// The built-in tiles, each running its menu item.
    fn builtin_tiles(&self, cx: &mut Context<Self>) -> Vec<gpui::Stateful<gpui::Div>> {
        let show_tags = self.show_tags;
        TILES
            .iter()
            .map(|&(action, icon_name, label, title)| {
                let on = action == "toggle-tags" && show_tags;
                self.tile(format!("tile-{action}").into(), icon_name, label.to_string(), title.to_string(), on)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        // The release that ends dragging the bar is no click.
                        if !this.bar_dragging() {
                            this.menu_action(action, w, cx)
                        }
                    }))
            })
            .collect()
    }

    /// A tile for each enabled Action marked as a shortcut, each sending `/<name>`.
    fn shortcut_tiles(&self, cx: &mut Context<Self>) -> Vec<gpui::Stateful<gpui::Div>> {
        let shortcuts: Vec<(usize, String)> = self
            .session
            .core
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| a.enabled && a.gui_shortcut)
            .map(|(i, a)| (i, a.name.clone()))
            .collect();
        shortcuts
            .into_iter()
            .map(|(i, name)| {
                let title = name.clone();
                self.tile(format!("shortcut-{i}").into(), "star", name.clone(), title, false).on_click(cx.listener(move |this, _, _w, cx| {
                    if this.bar_dragging() {
                        return;
                    }
                    let command = format!("/{name}");
                    let world_index = this.session.core.current;
                    this.more_mut().caught_up();
                    let fx = this.session.send(WsMessage::SendCommand { world_index, command });
                    this.after(fx, cx);
                }))
            })
            .collect()
    }

    /// The icon bar as a row (Icon Bar: Top/Bottom): the built-in tiles at the left, the
    /// shortcuts at the right in a strip the ‹ › arrows scroll.
    fn icon_bar_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.chrome.tokens;
        let mut row = div().flex().items_center().px(px(ICON_BAR_PAD_X)).py(px(ICON_BAR_PAD_Y)).gap(px(2.0));
        row = row.children(self.builtin_tiles(cx));
        row = row.child(div().flex_1());
        let shortcuts = self.shortcut_tiles(cx);
        if !shortcuts.is_empty() {
            let handle = self.chrome.shortcuts_scroll.clone();
            let overflowing = f32::from(handle.max_offset().x) > 0.5;
            let strip = div().id("icon-bar-shortcuts").flex().items_center().gap(px(2.0)).min_w_0().max_w(px(221.0)).overflow_x_scroll().track_scroll(&handle).children(shortcuts);
            let (left, right) = (handle.clone(), handle);
            row = row
                .child(div().w(px(1.0)).self_stretch().mx(px(3.0)).my(px(7.0)).flex_shrink_0().bg(t.border))
                .child(self.round_arrow("icon-bar-left", "arrow-left", "Previous shortcuts", overflowing).on_click(move |_, w, _| {
                    scroll_by(&left, -ARROW_STEP);
                    w.refresh();
                }))
                .child(strip)
                .child(self.round_arrow("icon-bar-right", "arrow-right", "More shortcuts", overflowing).on_click(move |_, w, _| {
                    scroll_by(&right, ARROW_STEP);
                    w.refresh();
                }));
        }
        let bar = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(t.bar)
            .child(div().h(px(1.0)).bg(t.border))
            .child(row)
            .child(div().h(px(1.0)).bg(t.border_subtle));
        self.bar_grip(bar, Bar::IconBar, cx).into_any_element()
    }

    /// The icon bar as a column beside the output (Icon Bar: Left/Right): the built-in
    /// tiles, a line, then the shortcuts, the whole column scrolling when they don't fit -
    /// a wheel or a drag scrolls it, so it needs no arrows.
    fn icon_bar_column(&self, left: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.chrome.tokens;
        let mut list = div()
            .id("icon-bar-column")
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h_0()
            .gap(px(2.0))
            .px(px(ICON_BAR_PAD_X))
            .py(px(ICON_BAR_PAD_Y))
            .overflow_y_scroll()
            .track_scroll(&self.chrome.icon_column_scroll)
            .children(self.builtin_tiles(cx));
        let shortcuts = self.shortcut_tiles(cx);
        if !shortcuts.is_empty() {
            list = list.child(div().h(px(1.0)).w_full().my(px(3.0)).flex_shrink_0().bg(t.border)).children(shortcuts);
        }
        // The line between the column and the output, on the output's side.
        let line = div().w(px(1.0)).h_full().bg(t.border_subtle);
        let column = div().flex().flex_col().h_full().flex_shrink_0().bg(t.bar).child(list);
        let row = div().flex().flex_row().h_full().flex_shrink_0();
        let row = if left { row.child(column).child(line) } else { row.child(line).child(column) };
        self.bar_grip(row, Bar::IconBar, cx).into_any_element()
    }

    /// Where this window's tabs go: "top", "bottom", "left", "right" or nowhere - its own
    /// choice (user ruling 2026-11-01), else the shared setting.
    pub(super) fn tabs_mode(&self) -> String {
        self.session.core.settings.as_ref().map_or_else(|| "none".to_string(), |s| s.tabs_for(crate::font_profile::native_key()))
    }

    /// The world tabs: one per connected world, in a strip above or below the output, or
    /// a column beside it.
    pub(super) fn tabs_ribbon(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mode = self.tabs_mode();
        if !matches!(mode.as_str(), "top" | "bottom" | "left" | "right") {
            return None;
        }
        let core = &self.session.core;
        // A hidden shell world has no tab (`World::is_hidden`).
        let connected: Vec<(usize, String)> = core.worlds.iter().enumerate().filter(|(_, w)| w.connected && !w.is_hidden()).map(|(i, w)| (i, w.name.clone())).collect();
        if connected.is_empty() {
            return None;
        }
        if matches!(mode.as_str(), "left" | "right") {
            return Some(self.tabs_column(connected, mode == "left", cx));
        }
        let t = &self.chrome.tokens;
        let handle = self.chrome.tabs_scroll.clone();
        let overflowing = f32::from(handle.max_offset().x) > 0.5;
        let mut tabs = div().id("tabs-ribbon-tabs").flex().flex_1().items_center().gap(px(4.0)).min_w_0().h_full().overflow_x_scroll().track_scroll(&handle);
        for (i, name) in connected {
            let active = i == core.current;
            let (hover, fg) = (t.hover, t.fg);
            // Every tab has the tab shape; the current one is lifted onto the elevated
            // colour with the accent as its top edge, the others sit on a faint lift with
            // the border as theirs - so the ribbon needs no line of its own above them.
            let mut tab = div()
                .id(format!("tab-{i}"))
                .role(gpui::accesskit::Role::Tab)
                .aria_label(name.clone())
                .aria_selected(active)
                .flex()
                .items_center()
                .flex_shrink_0()
                .px(px(12.0))
                .pt(px(4.0))
                .pb(px(3.0))
                .rounded_tl(px(6.0))
                .rounded_tr(px(6.0))
                .border_t_2()
                .whitespace_nowrap()
                .cursor_pointer()
                .font_family(self.fonts.ui.clone()).line_height(relative(SANS_LH))
                .text_size(px(11.5))
                .child(name);
            tab = if active {
                tab.bg(t.elevated).border_color(t.accent).text_color(t.fg).font_weight(FontWeight::BOLD)
            } else {
                tab.bg(gpui::Hsla { a: 0.07, ..t.fg }).border_color(t.border).text_color(t.fg2).hover(move |s| s.bg(hover).text_color(fg))
            };
            tabs = tabs.child(tab.on_click(cx.listener(move |this, _, _w, cx| {
                // The release that ends dragging the tabs is no click.
                if !this.bar_dragging() {
                    this.switch_to(i, cx)
                }
            })));
        }
        let arrow = |id: &'static str, glyph: &'static str, title: &'static str, step: f32| {
            let (hover, fg) = (t.hover, t.fg);
            let h = handle.clone();
            let a = div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .w(px(18.0))
                .h_full()
                .rounded(px(4.0))
                .text_size(px(10.0))
                .text_color(t.fg2)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(fg))
                .child(glyph)
                .tooltip(move |w, cx| Tooltip::new(title).build(w, cx))
                .on_click(move |_, w, _| {
                    scroll_by(&h, step);
                    w.refresh();
                });
            if overflowing { a } else { invisible(a) }
        };
        // The tabs sit on the ribbon's top edge (no top line: each tab's own edge is the
        // line, and only where a tab is); the ribbon keeps its bottom line.
        let row = div()
            .flex()
            .items_start()
            .h(px(super::chrome::BAR_HEIGHT - 1.0))
            .px(px(4.0))
            .gap(px(4.0))
            .child(arrow("tabs-ribbon-left", "◀", "Scroll left", -ARROW_STEP))
            .child(tabs)
            .child(arrow("tabs-ribbon-right", "▶", "Scroll right", ARROW_STEP));
        let strip = div().flex().flex_col().flex_shrink_0().bg(t.bar).child(row).child(div().h(px(1.0)).bg(t.border_subtle));
        Some(self.bar_grip(strip, Bar::Tabs, cx).into_any_element())
    }

    /// The world tabs as a column beside the output (Tabs: Left or Right; user request
    /// 2026-11-01): one row per connected world, the current one lifted onto the elevated
    /// colour with the accent on its outer edge - the strip's tab shape turned on its side -
    /// the names cut short with an ellipsis, the column scrolling when the worlds don't fit.
    fn tabs_column(&self, connected: Vec<(usize, String)>, left: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.chrome.tokens;
        let core = &self.session.core;
        let mut list = div()
            .id("tabs-column")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(3.0))
            .py(px(6.0))
            .overflow_y_scroll()
            .track_scroll(&self.chrome.tabs_scroll);
        for (i, name) in connected {
            let active = i == core.current;
            let (hover, fg) = (t.hover, t.fg);
            let mut tab = div()
                .id(format!("tab-{i}"))
                .role(gpui::accesskit::Role::Tab)
                .aria_label(name.clone())
                .aria_selected(active)
                .flex()
                .items_center()
                .flex_shrink_0()
                .px(px(10.0))
                .py(px(5.0))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .cursor_pointer()
                .font_family(self.fonts.ui.clone()).line_height(relative(SANS_LH))
                .text_size(px(11.5))
                .child(name);
            tab = if left {
                tab.border_l_2().rounded_tr(px(6.0)).rounded_br(px(6.0)).mr(px(6.0))
            } else {
                tab.border_r_2().rounded_tl(px(6.0)).rounded_bl(px(6.0)).ml(px(6.0))
            };
            tab = if active {
                tab.bg(t.elevated).border_color(t.accent).text_color(t.fg).font_weight(FontWeight::BOLD)
            } else {
                tab.bg(gpui::Hsla { a: 0.07, ..t.fg }).border_color(t.border).text_color(t.fg2).hover(move |s| s.bg(hover).text_color(fg))
            };
            list = list.child(tab.on_click(cx.listener(move |this, _, _w, cx| {
                if !this.bar_dragging() {
                    this.switch_to(i, cx)
                }
            })));
        }
        // The line between the column and the output, on the output's side.
        let line = div().w(px(1.0)).h_full().bg(t.border_subtle);
        let column = div().flex().flex_col().w(px(TABS_COLUMN_WIDTH)).h_full().flex_shrink_0().bg(t.bar).child(list);
        let row = div().flex().flex_row().h_full().flex_shrink_0();
        let row = if left { row.child(column).child(line) } else { row.child(line).child(column) };
        self.bar_grip(row, Bar::Tabs, cx).into_any_element()
    }

    /// The MUD's status display (GMCP/MSDP vitals), when the world has any and neither
    /// Status Panel switch (Settings', for the instance, or the world's own) is off.
    pub(super) fn stats_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let core = &self.session.core;
        let world = core.current_world()?;
        if world.stats.is_empty() {
            return None;
        }
        // None: a server from before the switches - shown, and no × to hide it.
        let world_switch = world.settings.as_ref().and_then(|s| s.status_panel);
        if world_switch == Some(false) || core.settings.as_ref().and_then(|s| s.status_panel) == Some(false) {
            return None;
        }
        let t = &self.chrome.tokens;
        let collapsed = self.chrome.stats_collapsed;
        let header = div()
            .id("stats-panel-header")
            .flex_1()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(2.0))
            .cursor_pointer()
            .text_color(t.fg2)
            .child(div().font_weight(FontWeight::BOLD).text_size(px(10.0)).child("STATUS"))
            .child(div().ml_auto().text_size(px(10.0)).child(if collapsed { "▸" } else { "▾" }))
            .tooltip(move |w, cx| Tooltip::new(if collapsed { "Expand status panel" } else { "Collapse status panel" }).build(w, cx))
            .on_click(cx.listener(|this, _, _w, cx| {
                this.chrome.stats_collapsed = !this.chrome.stats_collapsed;
                crate::native_gui::core::store::set_pref("stats_collapsed", if this.chrome.stats_collapsed { "1" } else { "0" });
                cx.notify();
            }));
        let mut top = div().flex().items_center().child(header);
        // × hides it for this world: the world's own switch, through `/stats hide` (a
        // multiuser server's worlds are its operator's).
        if world_switch.is_some() && !core.is_multiuser() {
            let label: SharedString = format!("Hide for {}", world.name).into();
            let tip = label.clone();
            let world_index = core.current;
            let hover = t.hover;
            top = top.child(
                div()
                    .id("stats-panel-hide")
                    .role(gpui::accesskit::Role::Button)
                    .aria_label(label)
                    .mr(px(6.0))
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(t.fg2)
                    .hover(move |s| s.bg(hover))
                    .child("×")
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        this.send_message(WsMessage::SendCommand { world_index, command: "/stats hide".into() }, cx);
                    })),
            );
        }
        let mut panel = div().flex().flex_col().flex_shrink_0().font_family(self.fonts.ui.clone()).line_height(relative(SANS_LH)).text_size(px(11.0)).child(top);
        if !collapsed {
            let mut body = div().flex().flex_wrap().items_center().gap_x(px(16.0)).gap_y(px(3.0)).px(px(10.0)).pt(px(2.0)).pb(px(6.0));
            for entry in &world.stats {
                body = body.child(self.stat_row(entry));
            }
            panel = panel.child(body);
        }
        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .bg(t.bar)
                .child(div().h(px(1.0)).bg(t.border))
                .child(panel)
                .child(div().h(px(1.0)).bg(t.border_subtle))
                .into_any_element(),
        )
    }

    fn stat_row(&self, entry: &StatEntry) -> AnyElement {
        let t = &self.chrome.tokens;
        let mut row = div().flex().items_center().gap(px(6.0)).min_w(px(110.0)).child(div().text_color(t.fg2).whitespace_nowrap().child(stat_label(&entry.key)));
        if let StatValue::Gauge { current, maximum } = &entry.value {
            let fill = gauge_fill(current, maximum);
            row = row.child(
                div()
                    .w(px(60.0))
                    .h(px(6.0))
                    .flex_shrink_0()
                    .rounded(px(3.0))
                    .bg(t.elevated)
                    .border_1()
                    .border_color(t.border)
                    .overflow_hidden()
                    .child(div().h_full().w(relative(fill)).bg(t.accent)),
            );
        }
        row.child(div().text_color(t.fg).font_family(self.fonts.primary.clone()).line_height(relative(MONO_LH)).whitespace_nowrap().child(stat_value(&entry.value))).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_labels_and_gauges_read_like_the_web_client() {
        assert_eq!(stat_label("hp"), "HP");
        assert_eq!(stat_label("Mv"), "MV");
        assert_eq!(stat_label("char.vitals_max"), "Char Vitals Max");
        assert_eq!(stat_label("GOLD"), "Gold");
        assert_eq!(gauge_fill("50", "200"), 0.25);
        assert_eq!(gauge_fill("300", "200"), 1.0);
        assert_eq!(gauge_fill("x", "200"), 0.0);
        assert_eq!(gauge_fill("5", "0"), 0.0);
    }
}
