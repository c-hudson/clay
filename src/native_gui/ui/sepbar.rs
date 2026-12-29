//! The items a user can put on the separator bar besides the ones it always had
//! (src/sepbar.rs, arranged in the Theme Editor): vitals, the room, times, lights, buttons
//! and text. `chrome::ClayView::bar_item` draws the rest and calls this for these.

use std::time::Instant;

use gpui::{AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px, relative};
use gpui_component::tooltip::Tooltip;

use super::ClayView;
use super::bars::gauge_fill;
use super::chrome::{MONO_LH, SANS_LH};
use crate::sepbar::{self, BarItem, Layout};
use crate::stats::StatValue;
use crate::websocket::WsMessage;

/// The width a room's name or a text takes at most before "…".
const TEXT_MAX: f32 = 420.0;

impl ClayView {
    /// This window's separator bar, and whether it was arranged (else the usual one).
    pub(super) fn bar_layout(&self) -> (Layout, bool) {
        let key = sepbar::GUI;
        let bars = self.session.core.settings.as_ref().and_then(|s| s.separator_bars.as_ref()).filter(|b| !b.is_empty()).map(sepbar::from_wire);
        match bars.as_ref().and_then(|b| sepbar::custom(b, key)) {
            Some(l) => (l.clone(), true),
            None => (sepbar::default_layout(key), false),
        }
    }

    /// What the bar's Connected For and Idle For read now, for the clock's tick: the window
    /// is drawn again when this changes. Empty while the bar has neither.
    pub(super) fn bar_times(&self) -> String {
        if self.session.core.settings.as_ref().and_then(|s| s.separator_bars.as_ref()).is_none_or(|b| b.is_empty()) {
            return String::new();
        }
        let (layout, _) = self.bar_layout();
        layout.iter().filter(|i| i.id == "uptime" || i.id == "idle").filter_map(|i| self.bar_time(&i.id)).collect::<Vec<_>>().join(" ")
    }

    fn bar_time(&self, id: &str) -> Option<String> {
        let w = self.session.core.current_world().filter(|w| w.connected)?;
        let ago = |at: Instant| Instant::now().saturating_duration_since(at).as_secs();
        match id {
            "uptime" => Some(sepbar::uptime_text(ago(w.connected_at?))),
            _ => sepbar::idle_text(ago(w.last_recv?)),
        }
    }

    /// One of the added items (`nth` on the bar), `None` while it has nothing to say.
    pub(super) fn bar_extra(&self, item: &BarItem, nth: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &self.chrome.tokens;
        let core = &self.session.core;
        let world = core.current_world();
        let id: SharedString = format!("bar-item-{nth}").into();
        let mono = self.fonts.primary.clone();
        let quiet = |text: String| div().flex_shrink_0().whitespace_nowrap().text_color(t.fg2).child(text).into_any_element();
        // Long text gives way before anything else does.
        let long = |text: String| {
            let tip: SharedString = text.clone().into();
            div()
                .id(id.clone())
                .min_w(px(40.0))
                .max_w(px(TEXT_MAX))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(t.fg)
                .child(text)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .into_any_element()
        };
        match item.id.as_str() {
            "divider" => Some(div().flex_shrink_0().w(px(1.0)).h(px(14.0)).bg(t.border).into_any_element()),
            "vital" => {
                let entry = world?.stats.iter().find(|e| e.key.eq_ignore_ascii_case(&item.arg))?;
                let mut el = div().flex().items_center().flex_shrink_0().gap(px(5.0)).whitespace_nowrap().child(div().text_color(t.fg2).child(crate::stats::stat_label(&entry.key)));
                let value = match &entry.value {
                    StatValue::Plain(v) => crate::stats::sanitize_and_cap(v, 24),
                    StatValue::Gauge { current, maximum } => {
                        el = el.child(
                            div()
                                .w(px(46.0))
                                .h(px(6.0))
                                .flex_shrink_0()
                                .rounded(px(3.0))
                                .bg(t.elevated)
                                .border_1()
                                .border_color(t.border)
                                .overflow_hidden()
                                .child(div().h_full().w(relative(gauge_fill(current, maximum))).bg(t.accent)),
                        );
                        format!("{current}/{maximum}")
                    }
                };
                Some(el.child(div().text_color(t.fg).font_family(mono).line_height(relative(MONO_LH)).text_size(px(11.0)).child(value)).into_any_element())
            }
            "room" => {
                let room = world?.map.state.as_ref()?.here.as_ref()?;
                Some(sepbar::room_text(room)).filter(|r| !r.is_empty()).map(long)
            }
            "uptime" | "idle" => self.bar_time(&item.id).map(quiet),
            "lights" => {
                let w = world?;
                let on = [
                    (w.connected && w.secure, "TLS", "The connection is encrypted"),
                    (w.settings.as_ref().is_some_and(|s| s.log_enabled), "LOG", "This world's output is written to a log file"),
                    (self.show_tags, "TAG", "Tags are shown (F2)"),
                ];
                let lit: Vec<AnyElement> = on
                    .into_iter()
                    .filter(|(on, ..)| *on)
                    .map(|(_, label, tip)| {
                        div()
                            .id(SharedString::from(format!("{id}-{label}")))
                            .px(px(4.0))
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(t.border)
                            .text_color(t.accent)
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .child(label)
                            .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                            .into_any_element()
                    })
                    .collect();
                (!lit.is_empty()).then(|| div().flex().flex_shrink_0().gap(px(4.0)).children(lit).into_any_element())
            }
            "button" => {
                let (action, label) = *sepbar::MENU_ITEMS.iter().find(|(a, _)| *a == item.arg)?;
                if !super::chrome::menu_shows(action, super::appmenu::Shown::of(core)) {
                    return None;
                }
                let lit = action == "toggle-tags" && self.show_tags;
                Some(self.bar_button(id, label.to_string(), lit).on_click(cx.listener(move |this, _, w, cx| this.menu_action(action, w, cx))).into_any_element())
            }
            "action" => {
                let name = core.actions.iter().find(|a| a.enabled && a.name.eq_ignore_ascii_case(&item.arg))?.name.clone();
                Some(self.bar_button(id, name.clone(), false).on_click(cx.listener(move |this, _, _w, cx| this.run_shortcut(&name, cx))).into_any_element())
            }
            "text" => {
                let texts = &core.settings.as_ref()?.bar_texts;
                texts.get(&item.arg).filter(|t| !t.trim().is_empty()).cloned().map(long)
            }
            _ => None,
        }
    }

    /// A button on the bar: its words in a frame that lights up when hovered.
    fn bar_button(&self, id: SharedString, label: String, lit: bool) -> gpui::Stateful<gpui::Div> {
        let t = &self.chrome.tokens;
        let (hover, accent) = (t.hover, t.accent);
        div()
            .id(id)
            .role(gpui::accesskit::Role::Button)
            .aria_label(label.clone())
            .flex_shrink_0()
            .max_w(px(160.0))
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .px(px(7.0))
            .py(px(1.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(t.border)
            .text_color(if lit { accent } else { t.fg })
            .line_height(relative(SANS_LH))
            .cursor_pointer()
            .hover(move |s| s.bg(hover).text_color(accent))
            .child(label)
    }

    /// Run the action `name` as its icon bar shortcut does.
    pub(super) fn run_shortcut(&mut self, name: &str, cx: &mut Context<Self>) {
        let command = format!("/{name}");
        let world_index = self.session.core.current;
        self.more_mut().caught_up();
        let fx = self.session.send(WsMessage::SendCommand { world_index, command });
        self.after(fx, cx);
    }

    /// The bar's items as the snapshot harness's `sepbar` step prints them.
    #[cfg(feature = "native-gui-snapshot")]
    pub(super) fn bar_report(&self) -> String {
        let (layout, arranged) = self.bar_layout();
        format!("arranged={arranged} times={:?} {}", self.bar_times(), sepbar::specs(&layout).join(" "))
    }
}
