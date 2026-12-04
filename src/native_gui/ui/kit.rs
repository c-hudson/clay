//! The parts dialogs and windows are built from, in Clay's theme: the web client's modal
//! styles (style.css `.modal-content`, `.modal-buttons`, `.popup-header`, `.btn-help`,
//! `.error`), with rounded corners and a shadow - the whole of the "nicer look" is in
//! here, so every dialog gets it the same.

use gpui::{
    App, BoxShadow, ClickEvent, Div, ElementId, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, point, prelude::*, px, relative, svg,
};
use gpui_component::input::{Input, InputState};

use super::chrome::{MONO_LH, SANS_LH, Tokens, alpha};
use super::fonts::Fonts;
use super::output::hsla;

/// `.btn-danger:hover`.
const DANGER_HOVER: [u8; 3] = [0xef, 0x44, 0x44];

#[derive(Clone)]
pub struct Kit {
    pub t: Tokens,
    pub fonts: Fonts,
    /// `--theme-bg`: what text fields sit on.
    pub field_bg: Hsla,
}

/// A button's kind (`.modal-buttons button`, `.btn-primary`, `.btn-danger`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    Plain,
    Primary,
    Danger,
}

pub type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

fn lighter(c: Hsla, by: f32) -> Hsla {
    Hsla { l: (c.l + by).min(1.0), ..c }
}

impl Kit {
    /// `.modal-content`: a dialog's box.
    pub fn panel(&self, id: impl Into<ElementId>) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(20.0))
            .min_w(px(280.0))
            .bg(self.t.elevated)
            .border_1()
            .border_color(self.t.border)
            .rounded(px(8.0))
            .shadow(vec![BoxShadow {
                color: alpha([0, 0, 0], 0.45),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .font_family(self.fonts.ui.clone())
            .text_size(px(13.0))
            .line_height(relative(SANS_LH))
            .text_color(self.t.fg)
    }

    /// A card: a group of rows lifted off the window on its own rounded panel, in the
    /// surface colour with the medium border as its edge. The Settings, Worlds and
    /// Actions windows group their rows this way.
    pub fn card(&self) -> Div {
        self.card_frame().px(px(12.0)).py(px(10.0))
    }

    /// A card with no padding of its own, for a list that fills it edge to edge (put the
    /// scrolling element inside it).
    pub fn card_frame(&self) -> Div {
        div()
            .bg(self.t.surface)
            .border_1()
            .border_color(self.t.border)
            .rounded(px(8.0))
            .overflow_hidden()
            .shadow(vec![BoxShadow {
                color: alpha([0, 0, 0], 0.35),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(16.0),
                spread_radius: px(0.0),
                inset: false,
            }])
    }

    /// The sidebar the Settings and World editor windows have: in the card colour, with
    /// the card edge as its line, holding `side_tile`s.
    pub fn sidebar(&self) -> Div {
        div().w(px(74.0)).flex_shrink_0().flex().flex_col().items_center().gap(px(4.0)).pt(px(8.0)).bg(self.t.surface).border_r_1().border_color(self.t.border)
    }

    /// A line between a sidebar's groups of tiles.
    pub fn sidebar_divider(&self) -> Div {
        div().w(px(44.0)).h(px(1.0)).my(px(6.0)).bg(self.t.border)
    }

    /// A sidebar tile: an icon over its label, in the accent on a faint accent plate when
    /// it is the current section (the web's phone/tablet layouts keep icons alone; the
    /// desktop has the room for the words).
    pub fn side_tile(&self, id: impl Into<ElementId>, icon_path: SharedString, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
        let t = &self.t;
        let (fg, bg) = if active { (t.accent, Hsla { a: 0.14, ..t.accent }) } else { (t.fg2, gpui::transparent_black()) };
        let hover_bg = Hsla { a: 0.08, ..t.fg };
        div()
            .id(id)
            .w(px(64.0))
            .pt(px(6.0))
            .pb(px(5.0))
            .rounded(px(7.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(3.0))
            .bg(bg)
            .text_color(fg)
            .cursor_pointer()
            .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
            .child(svg().path(icon_path).size(px(20.0)).text_color(fg))
            // Centred: a label that wraps (Remote Server) stays under its icon.
            .child(div().font_family(self.fonts.ui.clone()).text_size(px(9.5)).font_weight(FontWeight::BOLD).line_height(relative(1.1)).text_center().child(label.into()))
    }

    /// `.modal-content h2`: the title of the older dialogs, in the accent.
    pub fn heading(&self, text: impl Into<SharedString>) -> Div {
        div().text_size(px(16.0)).font_weight(FontWeight::BOLD).text_color(self.t.accent).child(text.into())
    }

    /// A title in a colour of its own (the certificate dialogs' red).
    pub fn heading_in(&self, text: impl Into<SharedString>, color: Hsla) -> Div {
        div().text_size(px(16.0)).font_weight(FontWeight::BOLD).text_color(color).child(text.into())
    }

    /// `.popup-header`: the title and the ✕ that closes.
    pub fn header(&self, id: impl Into<ElementId>, title: impl Into<SharedString>, close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Div {
        self.header_with(id, div().text_size(px(16.0)).font_weight(FontWeight::BOLD).child(title.into()), close)
    }

    /// A header with a title of its own styling.
    pub fn header_with(&self, id: impl Into<ElementId>, title: impl IntoElement, close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Div {
        div().flex().items_center().justify_between().child(title).child(self.close_button(id, close))
    }

    /// `.popup-close`: the ✕.
    pub fn close_button(&self, id: impl Into<ElementId>, close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
        let (surface, hover, muted, fg) = (self.t.surface, self.t.hover, self.t.muted, self.t.fg);
        div()
            .id(id)
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(surface)
            .text_color(muted)
            .text_size(px(13.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover).text_color(fg))
            .child("✕")
            .on_click(close)
    }

    /// Body text (`.modal-content p`).
    pub fn text(&self, text: impl Into<SharedString>) -> Div {
        div().text_color(self.t.fg).child(text.into())
    }

    /// Text with some of it bold, wrapping as one paragraph.
    pub fn rich(&self, parts: &[(&str, bool)]) -> gpui::StyledText {
        let mut text = String::new();
        let mut bold = Vec::new();
        for (part, b) in parts {
            let start = text.len();
            text.push_str(part);
            if *b {
                bold.push((start..text.len(), gpui::HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() }));
            }
        }
        gpui::StyledText::new(text).with_highlights(bold)
    }

    /// Quieter text: explanations under a title.
    pub fn note(&self, text: impl Into<SharedString>) -> Div {
        div().text_color(self.t.fg2).child(text.into())
    }

    /// Monospace text that breaks anywhere (fingerprints, addresses).
    pub fn mono(&self, text: impl Into<SharedString>) -> Div {
        div().font_family(self.fonts.primary.clone()).text_size(px(12.0)).line_height(relative(MONO_LH)).child(text.into())
    }

    /// `.error`: a line kept for an error even when there is none, so the box doesn't jump.
    pub fn error(&self, text: Option<&str>) -> Div {
        div().min_h(px(17.0)).text_color(self.t.error).children(text.map(|t| t.to_string()))
    }

    /// `.modal-buttons`: buttons on the right (a Delete goes left with `.mr_auto()`).
    pub fn buttons(&self) -> Div {
        div().flex().items_center().justify_end().gap(px(6.0)).mt(px(4.0))
    }

    /// A button; `on_click` is left off when it's disabled.
    pub fn button(&self, id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Btn, on_click: Option<Click>) -> Stateful<Div> {
        let t = &self.t;
        // Primary is the theme's accent with the window ground as its text (it used to be
        // its own cyan, which no theme could change).
        let (bg, fg, border) = match kind {
            Btn::Plain => (t.hover, t.fg, t.border),
            Btn::Primary => (t.accent, self.field_bg, t.accent),
            Btn::Danger => (t.error, gpui::white(), t.error),
        };
        let hover_bg = match kind {
            Btn::Plain => lighter(t.hover, 0.06),
            Btn::Primary => lighter(t.accent, 0.08),
            Btn::Danger => hsla(DANGER_HOVER),
        };
        let b = div()
            .id(id)
            .px(px(16.0))
            .py(px(6.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .font_weight(if kind == Btn::Plain { FontWeight::NORMAL } else { FontWeight::SEMIBOLD })
            .child(label.into());
        match on_click {
            Some(f) => b.cursor_pointer().hover(move |s| s.bg(hover_bg).border_color(hover_bg)).on_click(f),
            None => b.opacity(0.45),
        }
    }

    /// `.btn-help`: the round "?" that explains the dialog it's in.
    pub fn help_button(&self, id: impl Into<ElementId>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
        let (border, fg, hover) = (self.t.border, self.t.fg, self.t.hover);
        div()
            .id(id)
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(border)
            .text_color(fg)
            .font_weight(FontWeight::BOLD)
            .text_size(px(14.0))
            .opacity(0.7)
            .cursor_pointer()
            .hover(move |s| s.opacity(1.0).bg(hover))
            .child("?")
            .on_click(on_click)
    }

    /// `.toggle`: a 32x18 switch, the knob right and the track in the accent when on.
    pub fn toggle(&self, id: impl Into<ElementId>, on: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
        let (track, border, knob) = if on { (self.t.accent, self.t.accent, self.field_bg) } else { (self.field_bg, self.t.border_subtle, self.t.muted) };
        div()
            .id(id)
            .w(px(32.0))
            .h(px(18.0))
            .flex_shrink_0()
            .relative()
            .rounded(px(9.0))
            .border_1()
            .border_color(border)
            .bg(track)
            .cursor_pointer()
            .child(div().absolute().top(px(2.0)).left(px(if on { 16.0 } else { 2.0 })).size(px(12.0)).rounded_full().bg(knob))
            .on_click(on_click)
    }

    /// A labelled text field: the label above, the field across the box.
    pub fn field(&self, label: impl Into<SharedString>, input: &Entity<InputState>) -> Div {
        div().flex().flex_col().gap(px(4.0)).child(div().text_color(self.t.fg2).child(label.into())).child(self.input(input))
    }

    /// A text field (`.modal-content input`).
    pub fn input(&self, input: &Entity<InputState>) -> Input {
        Input::new(input).w_full().bg(self.field_bg).text_color(self.t.fg).font_family(self.fonts.ui.clone()).text_size(px(13.0)).rounded(px(4.0))
    }
}

gpui::actions!(clay_list, [ListUp, ListDown, ListPageUp, ListPageDown, ListHome, ListEnd, ListEnter, ListEscape]);

/// The context a list's filter box sits in: its keys move the list, not the caret.
pub const LIST_CONTEXT: &str = "ClayList";

/// A list's keys while its filter box has the keyboard (a deeper context than the text
/// field's own; bound after gpui-component's, so they win). Home and End stay the box's.
pub fn bind_list_keys(cx: &mut App) {
    let at = Some("ClayList > Input");
    cx.bind_keys([
        gpui::KeyBinding::new("up", ListUp, at),
        gpui::KeyBinding::new("down", ListDown, at),
        gpui::KeyBinding::new("pageup", ListPageUp, at),
        gpui::KeyBinding::new("pagedown", ListPageDown, at),
        gpui::KeyBinding::new("enter", ListEnter, at),
        gpui::KeyBinding::new("escape", ListEscape, at),
    ]);
}

/// The next position in a list of `len` when moving by `by`, wrapping at the ends as the
/// web client's lists do (`None` when empty).
pub fn list_step(at: Option<usize>, len: usize, by: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let Some(at) = at.filter(|a| *a < len) else { return Some(if by < 0 { len - 1 } else { 0 }) };
    Some((at as isize + by).rem_euclid(len as isize) as usize)
}

/// A choice whose labels and values differ ("UTF-8" is `utf8`): gpui-component's select,
/// and the values behind its rows. Its owner redraws when it changes.
pub struct Pick {
    pub state: Entity<gpui_component::select::SelectState<Vec<SharedString>>>,
    values: Vec<String>,
    labels: Vec<String>,
    /// Settings' " [All]" (`set_marked`): the chosen entry says it.
    marked: bool,
}

impl Pick {
    /// `options` are (value, label); `value` is matched without regard to case (the first
    /// option when none matches).
    pub fn new<V: 'static>(options: &[(&str, &str)], value: &str, window: &mut Window, cx: &mut gpui::Context<V>) -> Self {
        use gpui::AppContext;
        let labels: Vec<SharedString> = options.iter().map(|(_, l)| SharedString::from(l.to_string())).collect();
        let values: Vec<String> = options.iter().map(|(v, _)| v.to_string()).collect();
        let at = values.iter().position(|v| v.eq_ignore_ascii_case(value)).unwrap_or(0);
        let state = cx.new(|cx| gpui_component::select::SelectState::new(labels, Some(gpui_component::IndexPath::new(at)), window, cx));
        cx.subscribe(&state, |_, _, _: &gpui_component::select::SelectEvent<Vec<SharedString>>, cx| cx.notify()).detach();
        Self { state, values, labels: options.iter().map(|(_, l)| l.to_string()).collect(), marked: false }
    }

    /// Whether the chosen entry is marked " [All]" (a per-interface setting Save sets for
    /// every interface).
    pub fn is_marked(&self) -> bool {
        self.marked
    }

    /// Mark the chosen entry " [All]" (`on`) or take the mark off; it follows the choice
    /// through `replace`.
    pub fn set_marked(&mut self, on: bool, window: &mut Window, cx: &mut App) {
        self.marked = on;
        self.relabel(window, cx);
    }

    /// The labels again, the chosen one marked when `marked`, nothing emitted.
    fn relabel(&self, window: &mut Window, cx: &mut App) {
        let at = self.state.read(cx).selected_index(cx).map(|i| i.row);
        let labels: Vec<SharedString> = self
            .labels
            .iter()
            .enumerate()
            .map(|(i, l)| SharedString::from(crate::interface_settings::marked(l, self.marked && Some(i) == at)))
            .collect();
        self.state.update(cx, |s, cx| {
            s.set_items(labels, window, cx);
            s.set_selected_index(at.map(gpui_component::IndexPath::new), window, cx);
        });
    }

    pub fn value(&self, cx: &App) -> String {
        self.state.read(cx).selected_index(cx).and_then(|i| self.values.get(i.row)).cloned().unwrap_or_default()
    }

    /// New options and value, in place: the owner's subscriptions stay, and nothing is
    /// emitted (a programmatic choice is not the user's).
    pub fn replace(&mut self, options: &[(&str, &str)], value: &str, window: &mut Window, cx: &mut App) {
        let labels: Vec<SharedString> = options.iter().map(|(_, l)| SharedString::from(l.to_string())).collect();
        self.values = options.iter().map(|(v, _)| v.to_string()).collect();
        self.labels = options.iter().map(|(_, l)| l.to_string()).collect();
        let at = self.values.iter().position(|v| v.eq_ignore_ascii_case(value)).unwrap_or(0);
        self.state.update(cx, |s, cx| {
            s.set_items(labels, window, cx);
            s.set_selected_index(Some(gpui_component::IndexPath::new(at)), window, cx);
        });
        if self.marked {
            self.relabel(window, cx);
        }
    }

    /// The select, full width.
    pub fn view(&self) -> gpui::AnyElement {
        use gpui::IntoElement;
        gpui_component::select::Select::new(&self.state).w_full().into_any_element()
    }
}
