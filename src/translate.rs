//! Translating text with MyMemory (api.mymemory.translated.net; free, no key): `/translate`
//! and the GUIs' and web page's right-click Translate, which is always to English
//! (`App::ws_translate`). What the service does, as tested 2026-12-27: a query over 500
//! characters is refused, text already in the language asked for is refused, and a refusal
//! is an ordinary answer whose status is text (`"403"`) and whose translation is the
//! complaint. See `.claude/rules/translate.md`.

use crate::websocket::WsMessage;
use crate::{App, AppEvent};
use tokio::sync::mpsc;

/// The most the service takes in one query. Its limit is in characters; in bytes it is
/// never over.
const PIECE_MAX: usize = 500;

/// The most text one right-click translates: the service's free allowance is about 5,000
/// characters a day.
pub const TEXT_MAX: usize = 3000;

/// The service's words for "it is in that language already".
const SAME_LANGUAGE: &str = "PLEASE SELECT TWO DISTINCT LANGUAGES";

/// Why a translation didn't come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The text is already in the language asked for.
    SameLanguage,
    Other(String),
}

/// The service's reply as the translation, its line breaks kept, or why there is none.
pub fn parse_reply(http_ok: bool, http_status: &str, body: &str) -> Result<String, Refusal> {
    let other = |s: String| Err(Refusal::Other(s));
    let Ok(json) = serde_json::from_str::<serde_json::Value>(body) else {
        return other(if http_ok { "the service's answer made no sense".to_string() } else { format!("API error: {http_status}") });
    };
    let status = json.get("responseStatus").and_then(|s| s.as_i64().or_else(|| s.as_str().and_then(|s| s.trim().parse().ok())));
    let text = json.get("responseData").and_then(|d| d.get("translatedText")).and_then(|t| t.as_str()).unwrap_or("");
    let details = json.get("responseDetails").and_then(|d| d.as_str()).unwrap_or("");
    let complaint = if details.is_empty() { text } else { details };
    if complaint.to_uppercase().contains(SAME_LANGUAGE) {
        return Err(Refusal::SameLanguage);
    }
    // The day's allowance used up is a warning in the translation's place.
    if text.starts_with("MYMEMORY WARNING") {
        return other(text.to_string());
    }
    if !http_ok || status.is_some_and(|s| s != 200) {
        return other(if complaint.is_empty() { format!("API error: {http_status}") } else { complaint.to_string() });
    }
    if text.trim().is_empty() {
        return other("no translation in the answer".to_string());
    }
    Ok(crate::pueblo::decode_entities(text))
}

/// One query: `text` (at most `PIECE_MAX`) into the language `code`.
async fn query(client: &reqwest::Client, text: &str, code: &str) -> Result<String, Refusal> {
    let encoded: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("q", text)
        .append_pair("langpair", &format!("autodetect|{code}"))
        .finish();
    let failed = |e: reqwest::Error| Refusal::Other(format!("HTTP request failed: {}", e.without_url()));
    let response = client.get(format!("https://api.mymemory.translated.net/get?{encoded}")).send().await.map_err(failed)?;
    let status = response.status();
    let body = response.text().await.map_err(failed)?;
    parse_reply(status.is_success(), &status.to_string(), &body)
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))
}

/// `/translate`: `text` in `target_lang` (a code or a name), on one line.
pub async fn lookup_translation(text: &str, target_lang: &str) -> Result<String, String> {
    let code = crate::commands::normalize_language_code(target_lang);
    match query(&http_client()?, text, &code).await {
        Ok(t) => Ok(t.split_whitespace().collect::<Vec<_>>().join(" ")),
        Err(Refusal::SameLanguage) => Err(format!("the text is already in that language ({code})")),
        Err(Refusal::Other(e)) => Err(e),
    }
}

/// Where to cut `text` so the first part is at most `max` bytes: after the last sentence
/// that fits, else the last word, else the last character.
fn cut_at(text: &str, max: usize) -> usize {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    let after = |found: Option<(usize, char)>| found.map(|(i, c)| i + c.len_utf8());
    let sentence = head.char_indices().rfind(|&(i, c)| {
        matches!(c, '。' | '！' | '？')
            || (matches!(c, '.' | '!' | '?') && text[i + 1..].starts_with(char::is_whitespace))
    });
    after(sentence)
        .or_else(|| after(head.char_indices().rfind(|(_, c)| c.is_whitespace())))
        .filter(|&i| i > 0)
        .unwrap_or(end)
}

/// `text` in pieces of at most `max` bytes, each with what stood between it and the next:
/// whole lines together while they fit, a longer line cut by `cut_at`.
pub fn split_text(text: &str, max: usize) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    let mut open = false; // the last piece ends at a line's end, and may take the next line
    for line in text.split('\n') {
        if open {
            let last = out.last_mut().expect("open");
            if last.0.len() + 1 + line.len() <= max {
                last.0.push('\n');
                last.0.push_str(line);
                continue;
            }
        }
        let mut rest = line;
        while rest.len() > max {
            let at = cut_at(rest, max);
            let (head, tail) = rest.split_at(at);
            let trimmed = tail.trim_start();
            let spaced = head.ends_with(char::is_whitespace) || trimmed.len() < tail.len();
            out.push((head.trim_end().to_string(), if spaced { " " } else { "" }));
            rest = trimmed;
        }
        out.push((rest.to_string(), "\n"));
        open = true;
    }
    if let Some(last) = out.last_mut() {
        last.1 = "";
    }
    out
}

/// Highlighted text as it is sent: no colour codes, no control or zero-width characters
/// but the line breaks, and nothing blank around it.
pub fn clean(text: &str) -> String {
    let plain = crate::util::strip_ansi_codes(text);
    let kept: String = plain.chars().map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| *c == '\n' || !(c.is_control() || *c == '\u{200b}'))
        .collect();
    kept.trim().to_string()
}

/// The right-click's Translate: `text` in English, its line breaks kept. A piece already
/// in English, or with no letters in it, stays as it is.
pub async fn translate_to_english(text: &str) -> Result<String, String> {
    let text = clean(text);
    if !text.chars().any(char::is_alphabetic) {
        return Err("There is no text to translate.".to_string());
    }
    if text.len() > TEXT_MAX {
        return Err("That is too much text to translate at once. Highlight a shorter part.".to_string());
    }
    let client = http_client()?;
    let mut out = String::new();
    let mut translated = false;
    for (piece, between) in split_text(&text, PIECE_MAX) {
        if piece.chars().any(char::is_alphabetic) {
            match query(&client, &piece, "en").await {
                Ok(t) => {
                    translated = true;
                    out.push_str(t.trim_end());
                }
                Err(Refusal::SameLanguage) => out.push_str(&piece),
                Err(Refusal::Other(e)) => return Err(format!("Translation failed: {e}")),
            }
        } else {
            out.push_str(&piece);
        }
        out.push_str(between);
    }
    if translated { Ok(out) } else { Err("That text is already in English.".to_string()) }
}

impl App {
    /// `TranslateText`, from either handler: look it up in the background and answer the
    /// client with `TranslateResult`. One lookup at a time for each client: a new one ends
    /// the one before, which is answered too (it may be another of the client's windows).
    pub(crate) fn ws_translate(&mut self, client_id: u64, request_id: u64, text: String, event_tx: &mpsc::Sender<AppEvent>) {
        if !self.policy.parse_commands {
            return;
        }
        if let Some((old, task)) = self.translating.remove(&client_id) {
            task.abort();
            self.send_translation(client_id, old, Err("Another translation was asked for.".to_string()));
        }
        let event_tx = event_tx.clone();
        let task = tokio::spawn(async move {
            let result = translate_to_english(&text).await;
            let _ = event_tx.send(AppEvent::TranslateResult(client_id, request_id, result)).await;
        });
        self.translating.insert(client_id, (request_id, task.abort_handle()));
    }

    /// `ws_translate`'s lookup is over. One that was replaced meanwhile is answered already.
    pub(crate) fn apply_translate_result(&mut self, client_id: u64, request_id: u64, result: Result<String, String>) {
        if self.translating.get(&client_id).is_none_or(|(id, _)| *id != request_id) {
            return;
        }
        self.translating.remove(&client_id);
        self.send_translation(client_id, request_id, result);
    }

    fn send_translation(&self, client_id: u64, request_id: u64, result: Result<String, String>) {
        let (text, error) = match result {
            Ok(t) => (t, String::new()),
            Err(e) => (String::new(), e),
        };
        self.ws_send_to_client(client_id, WsMessage::TranslateResult { request_id, text, error });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: &str, text: &str, details: &str) -> String {
        format!(r#"{{"responseData":{{"translatedText":"{text}"}},"responseDetails":"{details}","responseStatus":{status}}}"#)
    }

    /// The service's answers as it gave them on 2026-12-27: a refusal has its status as
    /// text and its complaint where the translation goes, which `/translate` once took for one.
    #[test]
    fn a_refusal_is_never_the_translation() {
        assert_eq!(parse_reply(true, "200 OK", &reply("200", "The dog.\\nThe cat&#39;s here.", "")), Ok("The dog.\nThe cat's here.".to_string()));
        assert_eq!(parse_reply(true, "200 OK", &reply("\"200\"", "Hi", "")), Ok("Hi".to_string()));
        let same = "PLEASE SELECT TWO DISTINCT LANGUAGES";
        assert_eq!(parse_reply(true, "200 OK", &reply("\"403\"", same, same)), Err(Refusal::SameLanguage));
        let long = "QUERY LENGTH LIMIT EXCEEDED. MAX ALLOWED QUERY : 500 CHARS";
        assert_eq!(parse_reply(true, "200 OK", &reply("\"403\"", long, long)), Err(Refusal::Other(long.to_string())));
        assert_eq!(parse_reply(true, "200 OK", &reply("403", long, "")), Err(Refusal::Other(long.to_string())));
        let used = "MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS FOR TODAY.";
        assert_eq!(parse_reply(false, "429 Too Many Requests", &reply("429", used, "")), Err(Refusal::Other(used.to_string())));
        assert_eq!(parse_reply(false, "502 Bad Gateway", "<html>"), Err(Refusal::Other("API error: 502 Bad Gateway".to_string())));
        assert!(parse_reply(true, "200 OK", "{}").is_err());
    }

    #[test]
    fn long_text_goes_in_pieces_that_join_up_again() {
        let join = |p: &[(String, &str)]| p.iter().map(|(t, b)| format!("{t}{b}")).collect::<String>();
        let lines = (0..40).map(|i| format!("Línea número {i} de la historia.")).collect::<Vec<_>>().join("\n");
        let sentence = "El perro corre por la casa. ".repeat(60).trim().to_string();
        let words = "ñandú ".repeat(200).trim().to_string();
        let chinese = "狗在大房子里跑".repeat(60);
        for text in [&lines, &sentence, &words, &chinese, &"one\n\n\ntwo".to_string()] {
            let pieces = split_text(text, PIECE_MAX);
            assert!(pieces.iter().all(|(p, _)| p.len() <= PIECE_MAX), "{pieces:?}");
            assert_eq!(&join(&pieces), text);
        }
        assert!(split_text(&sentence, PIECE_MAX).iter().all(|(p, _)| p.ends_with('.')), "cut between sentences");
        assert_eq!(split_text("uno\ndos", PIECE_MAX).len(), 1);
    }

    #[test]
    fn what_is_sent_has_no_codes_in_it() {
        assert_eq!(clean(" \x1b[31mHola\x1b[0m\u{200b} a\ttodos\r\n\x07adiós \n"), "Hola a todos\nadiós");
    }

    /// Nothing is asked of the service for these.
    #[tokio::test]
    async fn no_text_and_too_much_are_answered_here() {
        assert!(translate_to_english(" --- 123 ").await.unwrap_err().contains("no text"));
        assert!(translate_to_english(&"hola ".repeat(700)).await.unwrap_err().contains("shorter"));
    }

    /// Both handlers answer the client that asked and nobody else; a second question ends
    /// the first, which is answered too; a late answer to it is dropped. (Text with no
    /// letters: the lookup never leaves this machine.)
    #[tokio::test]
    async fn the_asker_alone_is_answered() {
        for handler_b in [false, true] {
            let mut app = App::new();
            let (tx, mut rx) = mpsc::unbounded_channel();
            app.gui_tx = Some(tx);
            let (event_tx, mut events) = mpsc::channel(10);
            for request_id in [1, 2] {
                let msg = WsMessage::TranslateText { request_id, text: "123".to_string() };
                if handler_b {
                    crate::daemon::handle_daemon_ws_message(&mut app, 0, msg, &event_tx).await;
                } else {
                    app.handle_ws_client_msg(0, msg, &event_tx);
                }
            }
            let answers = |rx: &mut mpsc::UnboundedReceiver<WsMessage>| {
                std::iter::from_fn(|| rx.try_recv().ok())
                    .filter_map(|m| match m {
                        WsMessage::TranslateResult { request_id, error, .. } => Some((request_id, error)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(answers(&mut rx), [(1, "Another translation was asked for.".to_string())], "handler_b {handler_b}");
            let Some(AppEvent::TranslateResult(client, id, result)) = events.recv().await else { panic!("no result") };
            app.apply_translate_result(client, 1, Ok("late".to_string()));
            assert!(answers(&mut rx).is_empty(), "the first was answered already");
            app.apply_translate_result(9, id, Ok("someone else's".to_string()));
            assert!(answers(&mut rx).is_empty());
            app.apply_translate_result(client, id, result);
            assert_eq!(answers(&mut rx), [(2, "There is no text to translate.".to_string())]);
            assert!(app.translating.is_empty());
        }
    }

    /// A clay_web visitor has no `/translate`, and no Translate.
    #[test]
    fn a_visitor_is_not_offered_it() {
        let mut app = App::new();
        assert!(matches!(app.build_initial_state(0), WsMessage::InitialState { translate: true, .. }));
        app.policy = crate::instance::Policy::visitor();
        assert!(matches!(app.build_initial_state(0), WsMessage::InitialState { translate: false, .. }));
        let msg = WsMessage::TranslateText { request_id: 1, text: "hola".to_string() };
        assert!(app.policy.message_refusal(&msg).is_some());
        assert!(crate::instance::Policy::user().message_refusal(&msg).is_none());
    }
}
