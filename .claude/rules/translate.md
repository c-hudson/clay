---
paths:
  - "src/translate.rs"
  - "src/native_gui/ui/dialogs/translate.rs"
  - "src/native_gui/ui/select.rs"
  - "src/webview_gui.rs"
  - "android/app/src/main/java/com/clay/mudclient/ClayWebView.java"
---

# Translate (right-click, and `/translate`)

Design record for putting highlighted text into English (user request 2026-12-27: "whenever text is highlighted, and you right click on the text, give the option to Translate ... the same api that /translate uses but always translate to english ... a pop up window with an Ok and Copy button").

- **Where it is offered.** Native GUI: `select.rs` `context_menu` and `input_view.rs` `input_menu`, after Copy, off with nothing highlighted. WebView GUI (Termux): webview_gui.rs's output menu. Desktop browser: a menu of ours (Open Link, Copy, Translate, Paste) **only on a right-click on highlighted output**; anywhere else the browser's own stays (user ruling). Clay's own input menu has it in every page. Touch browser: a floating button beside highlighted output (`#translate-float`; user ruling), since their bar takes no items. Android app: the bar over the selection (`ClayWebView.WithTranslate`, an `ActionMode.Callback2` around the WebView's), as **Clay Translate**, because Android puts Google's own Translate beside it when it sees another language. Consoles: none, the terminal does the highlighting (user ruling).
- **The wire.** `TranslateText { request_id, text }`, answered to the asker alone with `TranslateResult { request_id, text, error }`, only if `InitialState.translate` (an older server closes the connection on a message it can't parse). `App::ws_translate` is the one method both handlers call; the answer comes back as `AppEvent::TranslateResult` in all three event loops. The flag is `Policy::parse_commands`: a clay_web visitor, who has no `/translate`, isn't offered it and is refused. One lookup per client: a new one ends the last, which is told so.
- **The service (MyMemory, no key)**, as tested 2026-12-27: a refusal is HTTP 200 with `responseStatus` a number **or text** (`"403"`) and the complaint in `translatedText`. Reading only the number had `/translate` put "PLEASE SELECT TWO DISTINCT LANGUAGES" in the input line; `translate::parse_reply` reads both. Text already in English is refused (`Refusal::SameLanguage`: said so when all of it is, kept as it is when a piece of it is). 500 characters at most a request, so `split_text` cuts at lines, then sentences, then words; `TEXT_MAX` (3000 bytes) keeps one highlight from using up the day's small allowance. Nothing is sent until Translate is chosen, and never what is typed at a password prompt.
- **The popup.** Opens at once with "Translating...", then the English or the reason; Copy is off until there is English; Ok, Enter and Esc close it. Native `dialogs/translate.rs` (`Kind::Translate`): a read-only `Textarea` that grows to ten rows, its keys captured ahead of the box. **Request ids are one count for the whole process**: windows sharing a connection all see an answer and take only their own, so it is not in `follow.rs`'s `is_reply`. A lost connection ends the wait (`translate_lost`; app.js at the next InitialState, or 90 s). app.js `clayTranslate`; its keydown handler is a capture one on the document, ahead of all others.
- **The floating button** keeps the text it was shown for: pressing it can undo the selection before the click arrives.
- **Tests:** `translate::tests`, `tests::highlighted_text_is_offered_in_english`. Checked for real on the day: native snapshots, headless Firefox (mouse and touch, Copy on plain http), the WebView GUI's script in WebKitGTK, and the Android app on the emulator (long press, popup, Copy, paste). Not checked: an iPhone's browser, and the Termux GUI itself.
