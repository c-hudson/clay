//! The right-click menus' Translate (app.js `clayTranslate`): highlighted text put into
//! English by the server (`TranslateText`, src/translate.rs) and shown over the window,
//! with Copy and Ok.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, Styled, WeakEntity, Window, div, px, relative,
};
use gpui_component::input::{Textarea, TextareaState};

use super::{DialogEvent, Kind};
use crate::native_gui::core::client::Status;
use crate::native_gui::ui::ClayView;
use crate::native_gui::ui::kit::{Btn, Click};
use crate::websocket::WsMessage;

/// How long Copy says "Copied!".
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// One count for every window: windows that share a connection all see each answer, and
/// know their own by its number.
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

enum State {
    Waiting,
    English(String),
    Failed(String),
}

pub struct Translate {
    main: WeakEntity<ClayView>,
    focus: FocusHandle,
    request_id: u64,
    state: State,
    /// The English, to read, select and scroll; never edited.
    text: Entity<TextareaState>,
    copied_at: Option<Instant>,
}

impl Translate {
    fn new(main: WeakEntity<ClayView>, request_id: u64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // As tall as its text up to ten rows, then it scrolls.
        let text = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 10));
        Self { main, focus: cx.focus_handle(), request_id, state: State::Waiting, text, copied_at: None }
    }

    /// `TranslateResult`: this dialog's answer, or one meant for another.
    fn answered(&mut self, request_id: u64, text: &str, error: &str, window: &mut Window, cx: &mut Context<Self>) {
        if request_id != self.request_id || !matches!(self.state, State::Waiting) {
            return;
        }
        if error.is_empty() {
            let shown = text.to_string();
            self.text.update(cx, |t, cx| t.set_value(shown, window, cx));
            self.state = State::English(text.to_string());
        } else {
            self.state = State::Failed(error.to_string());
        }
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let State::English(text) = &self.state else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.copied_at = Some(Instant::now());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
}

impl EventEmitter<DialogEvent> for Translate {}
impl Focusable for Translate {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Translate {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(k) = self.main.upgrade().map(|m| m.read(cx).kit()) else { return div().into_any_element() };
        let copied = self.copied_at.is_some_and(|at| at.elapsed() < COPIED_FOR);
        let copy: Option<Click> = matches!(self.state, State::English(_)).then(|| Box::new(cx.listener(|this, _, _w, cx| this.copy(cx))) as Click);
        let width = (f32::from(window.viewport_size().width) - 40.0).clamp(240.0, 480.0);
        let max_height = (f32::from(window.viewport_size().height) - 160.0).max(60.0);
        let body = match &self.state {
            State::Waiting => div().py(px(8.0)).text_color(k.t.fg2).child("Translating...").into_any_element(),
            State::Failed(e) => div().py(px(8.0)).text_color(k.t.error).child(e.clone()).into_any_element(),
            State::English(_) => div()
                .max_h(px(max_height))
                .overflow_hidden()
                .child(
                    Textarea::new(&self.text)
                        .readonly(true)
                        .w_full()
                        .bg(k.field_bg)
                        .text_color(k.t.fg)
                        .font_family(k.fonts.ui.clone())
                        .text_size(px(14.0))
                        .line_height(relative(1.4))
                        .rounded(px(4.0)),
                )
                .into_any_element(),
        };
        k.panel("translate")
            .track_focus(&self.focus)
            .w(px(width))
            // Ahead of the text box, which would take Enter and Esc for itself.
            .capture_key_down(cx.listener(|_, ev: &KeyDownEvent, _w, cx| {
                if matches!(ev.keystroke.key.as_str(), "escape" | "enter") {
                    cx.emit(DialogEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .child(k.heading("Translation"))
            .child(body)
            .child(
                k.buttons()
                    .child(k.button("translate-copy", if copied { "Copied!" } else { "Copy" }, Btn::Plain, copy))
                    .child(k.button("translate-ok", "Ok", Btn::Primary, Some(Box::new(cx.listener(|_, _, _w, cx| cx.emit(DialogEvent::Close)))))),
            )
            .into_any_element()
    }
}

impl ClayView {
    /// Whether the menus offer Translate: a server that does it (not one from before it,
    /// nor clay_web).
    pub(in crate::native_gui::ui) fn can_translate(&self) -> bool {
        self.session.core.server_translate
    }

    /// Put `text` into English, in a dialog that says so until the answer comes.
    pub(in crate::native_gui::ui) fn translate(&mut self, text: String, cx: &mut Context<Self>) {
        let request_id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        self.later(
            move |v, window, cx| {
                let main = cx.entity().downgrade();
                let d = cx.new(|cx| Translate::new(main, request_id, window, cx));
                super::open(v, Kind::Translate, d, window, cx);
                if matches!(v.session.core.status(), Status::Online) {
                    v.send_message(WsMessage::TranslateText { request_id, text }, cx);
                } else {
                    v.translate_lost(cx);
                }
            },
            cx,
        );
    }

    pub(in crate::native_gui::ui) fn translate_answer(&mut self, request_id: u64, text: String, error: String, cx: &mut Context<Self>) {
        self.later(
            move |v, window, cx| {
                if let Some(d) = v.surf.stack.get::<Translate>(&Kind::Translate) {
                    d.update(cx, |d, cx| d.answered(request_id, &text, &error, window, cx));
                }
            },
            cx,
        );
    }

    /// No connection: a translation still waited for won't come.
    pub(in crate::native_gui::ui) fn translate_lost(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.surf.stack.get::<Translate>(&Kind::Translate) {
            d.update(cx, |d, cx| {
                if matches!(d.state, State::Waiting) {
                    d.state = State::Failed("Not connected to Clay's server. Try again once it is back.".to_string());
                    cx.notify();
                }
            });
        }
    }
}
