//! Command execution functions extracted from main.rs
//! Includes: handle_command (main command router), API lookups, chat connections,
//! transliteration, and deferred command processing.

use std::sync::Arc;
#[allow(unused_imports)]
use std::time::{Duration, UNIX_EPOCH};

use async_recursion::async_recursion;
use tokio::sync::mpsc;

#[allow(unused_imports)]
use crate::{
    App, AppEvent, Command, LogAction, World, WorldType, SocketFd,
    WsMessage, WriteCommand, StreamReader, StreamWriter,
    Encoding, AutoConnectType, TelnetConfig, TelnetEvent,
    parse_command, get_version_string,
    action_commands_to_run,
    find_invocable_action,
    format_duration_short, current_timestamp_secs,
    generate_test_music_notes,
    local_time_from_epoch,
    VERSION, BUILD_DATE, BUILD_HASH,
    tf, persistence, telnet, util, stats,
    popup,
};
use crate::telnet_reader::{spawn_telnet_reader, TelnetTarget};
use crate::telnet_writer::spawn_telnet_writer;

use crate::platform::enable_tcp_keepalive;

#[cfg(all(unix, not(target_os = "android")))]
use crate::platform::{
    get_executable_path, exec_reload,
};
#[cfg(windows)]
use crate::platform::{
    get_executable_path, exec_reload,
    kill_proxy_process,
};


/// Convert UTF-8 characters with diacritics to ASCII equivalents
/// for better compatibility with non-UTF-8 MUD worlds
pub fn transliterate_to_ascii(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            // Accented vowels - lowercase
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => result.push('a'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => result.push('e'),
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => result.push('i'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' | 'ŏ' | 'ő' | 'ø' => result.push('o'),
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => result.push('u'),
            'ý' | 'ÿ' | 'ŷ' => result.push('y'),
            // Accented vowels - uppercase
            'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' => result.push('A'),
            'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => result.push('E'),
            'Ì' | 'Í' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' => result.push('I'),
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ō' | 'Ŏ' | 'Ő' | 'Ø' => result.push('O'),
            'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => result.push('U'),
            'Ý' | 'Ÿ' | 'Ŷ' => result.push('Y'),
            // Accented consonants - lowercase
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => result.push('c'),
            'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' => result.push('n'),
            'ś' | 'ŝ' | 'ş' | 'š' => result.push('s'),
            'ź' | 'ż' | 'ž' => result.push('z'),
            'ð' | 'đ' => result.push('d'),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => result.push('g'),
            'ĥ' | 'ħ' => result.push('h'),
            'ĵ' => result.push('j'),
            'ķ' | 'ĸ' => result.push('k'),
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => result.push('l'),
            'ŕ' | 'ŗ' | 'ř' => result.push('r'),
            'ţ' | 'ť' | 'ŧ' => result.push('t'),
            'ŵ' => result.push('w'),
            // Accented consonants - uppercase
            'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => result.push('C'),
            'Ñ' | 'Ń' | 'Ņ' | 'Ň' => result.push('N'),
            'Ś' | 'Ŝ' | 'Ş' | 'Š' => result.push('S'),
            'Ź' | 'Ż' | 'Ž' => result.push('Z'),
            'Ð' | 'Đ' => result.push('D'),
            'Ĝ' | 'Ğ' | 'Ġ' | 'Ģ' => result.push('G'),
            'Ĥ' | 'Ħ' => result.push('H'),
            'Ĵ' => result.push('J'),
            'Ķ' => result.push('K'),
            'Ĺ' | 'Ļ' | 'Ľ' | 'Ŀ' | 'Ł' => result.push('L'),
            'Ŕ' | 'Ŗ' | 'Ř' => result.push('R'),
            'Ţ' | 'Ť' | 'Ŧ' => result.push('T'),
            'Ŵ' => result.push('W'),
            // Ligatures (multi-char replacements)
            'æ' => result.push_str("ae"),
            'Æ' => result.push_str("AE"),
            'œ' => result.push_str("oe"),
            'Œ' => result.push_str("OE"),
            'ß' => result.push_str("ss"),
            'þ' => result.push_str("th"),
            'Þ' => result.push_str("Th"),
            'ĳ' => result.push_str("ij"),
            'Ĳ' => result.push_str("IJ"),
            // Quotes and punctuation (using unicode escapes for curly quotes)
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => result.push('\''),
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => result.push('"'),
            '–' | '—' => result.push('-'),
            '…' => result.push_str("..."),
            // Cyrillic - lowercase
            'а' => result.push('a'),
            'б' => result.push('b'),
            'в' => result.push('v'),
            'г' => result.push('g'),
            'д' => result.push('d'),
            'е' | 'э' => result.push('e'),
            'ё' => result.push_str("yo"),
            'ж' => result.push_str("zh"),
            'з' => result.push('z'),
            'и' | 'ы' => result.push('i'),
            'й' => result.push('y'),
            'к' => result.push('k'),
            'л' => result.push('l'),
            'м' => result.push('m'),
            'н' => result.push('n'),
            'о' => result.push('o'),
            'п' => result.push('p'),
            'р' => result.push('r'),
            'с' => result.push('s'),
            'т' => result.push('t'),
            'у' => result.push('u'),
            'ф' => result.push('f'),
            'х' => result.push_str("kh"),
            'ц' => result.push_str("ts"),
            'ч' => result.push_str("ch"),
            'ш' => result.push_str("sh"),
            'щ' => result.push_str("shch"),
            'ъ' => {} // hard sign - omit
            'ь' => {} // soft sign - omit
            'ю' => result.push_str("yu"),
            'я' => result.push_str("ya"),
            // Cyrillic - uppercase
            'А' => result.push('A'),
            'Б' => result.push('B'),
            'В' => result.push('V'),
            'Г' => result.push('G'),
            'Д' => result.push('D'),
            'Е' | 'Э' => result.push('E'),
            'Ё' => result.push_str("Yo"),
            'Ж' => result.push_str("Zh"),
            'З' => result.push('Z'),
            'И' | 'Ы' => result.push('I'),
            'Й' => result.push('Y'),
            'К' => result.push('K'),
            'Л' => result.push('L'),
            'М' => result.push('M'),
            'Н' => result.push('N'),
            'О' => result.push('O'),
            'П' => result.push('P'),
            'Р' => result.push('R'),
            'С' => result.push('S'),
            'Т' => result.push('T'),
            'У' => result.push('U'),
            'Ф' => result.push('F'),
            'Х' => result.push_str("Kh"),
            'Ц' => result.push_str("Ts"),
            'Ч' => result.push_str("Ch"),
            'Ш' => result.push_str("Sh"),
            'Щ' => result.push_str("Shch"),
            'Ъ' => {} // hard sign - omit
            'Ь' => {} // soft sign - omit
            'Ю' => result.push_str("Yu"),
            'Я' => result.push_str("Ya"),
            // Greek - lowercase
            'α' => result.push('a'),
            'β' => result.push('b'),
            'γ' => result.push('g'),
            'δ' => result.push('d'),
            'ε' => result.push('e'),
            'ζ' => result.push('z'),
            'η' => result.push('i'),
            'θ' => result.push_str("th"),
            'ι' => result.push('i'),
            'κ' => result.push('k'),
            'λ' => result.push('l'),
            'μ' => result.push('m'),
            'ν' => result.push('n'),
            'ξ' => result.push('x'),
            'ο' => result.push('o'),
            'π' => result.push('p'),
            'ρ' => result.push('r'),
            'σ' | 'ς' => result.push('s'),
            'τ' => result.push('t'),
            'υ' => result.push('y'),
            'φ' => result.push_str("ph"),
            'χ' => result.push_str("ch"),
            'ψ' => result.push_str("ps"),
            'ω' => result.push('o'),
            // Greek - uppercase
            'Α' => result.push('A'),
            'Β' => result.push('B'),
            'Γ' => result.push('G'),
            'Δ' => result.push('D'),
            'Ε' => result.push('E'),
            'Ζ' => result.push('Z'),
            'Η' => result.push('I'),
            'Θ' => result.push_str("Th"),
            'Ι' => result.push('I'),
            'Κ' => result.push('K'),
            'Λ' => result.push('L'),
            'Μ' => result.push('M'),
            'Ν' => result.push('N'),
            'Ξ' => result.push('X'),
            'Ο' => result.push('O'),
            'Π' => result.push('P'),
            'Ρ' => result.push('R'),
            'Σ' => result.push('S'),
            'Τ' => result.push('T'),
            'Υ' => result.push('Y'),
            'Φ' => result.push_str("Ph"),
            'Χ' => result.push_str("Ch"),
            'Ψ' => result.push_str("Ps"),
            'Ω' => result.push('O'),
            // Everything else passes through unchanged
            _ => result.push(c),
        }
    }
    result
}

/// Look up a word definition from the Free Dictionary API
/// Returns the first definition, with multiple definitions joined by spaces
/// Result is a single line with newlines replaced by spaces
pub async fn lookup_definition(word: &str) -> Result<String, String> {
    let url = format!("https://api.dictionaryapi.dev/api/v2/entries/en/{}", word);

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {}", e))?;

    if response.status() == 404 {
        return Err(format!("Word '{}' not found", word));
    }

    if !response.status().is_success() {
        return Err(format!("API error: {}", response.status()));
    }

    let json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse JSON: {}", e))?;

    // Parse the response - it's an array of entries
    let entries = json.as_array()
        .ok_or_else(|| "Invalid response format".to_string())?;

    if entries.is_empty() {
        return Err(format!("No definitions found for '{}'", word));
    }

    // Collect definitions from the first entry
    let mut definitions = Vec::new();

    if let Some(meanings) = entries[0].get("meanings").and_then(|m| m.as_array()) {
        for meaning in meanings {
            if let Some(defs) = meaning.get("definitions").and_then(|d| d.as_array()) {
                for def in defs {
                    if let Some(definition) = def.get("definition").and_then(|d| d.as_str()) {
                        definitions.push(definition.to_string());
                    }
                }
            }
        }
    }

    if definitions.is_empty() {
        return Err(format!("No definitions found for '{}'", word));
    }

    // Join all definitions with spaces and ensure single line
    let result = definitions.join(" ")
        .replace('\n', " ")
        .replace('\r', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    Ok(result)
}

/// Look up a word definition from Urban Dictionary API
/// Returns the first definition only, as a single line
pub async fn lookup_urban_definition(word: &str) -> Result<String, String> {
    let encoded: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("term", word)
        .finish();
    let url = format!("https://api.urbandictionary.com/v0/define?{}", encoded);

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {}", e))?;

    if !response.status().is_success() {
        return Err(format!("API error: {}", response.status()));
    }

    let json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse JSON: {}", e))?;

    // Parse the response - it has a "list" array
    let list = json.get("list")
        .and_then(|l| l.as_array())
        .ok_or_else(|| "Invalid response format".to_string())?;

    if list.is_empty() {
        return Err(format!("No definitions found for '{}'", word));
    }

    // Get the first definition only
    let definition = list[0].get("definition")
        .and_then(|d| d.as_str())
        .ok_or_else(|| "No definition text found".to_string())?;

    // Clean up: remove brackets (Urban Dictionary uses [word] for links), ensure single line
    let result = definition
        .replace(['[', ']'], "")
        .replace('\n', " ")
        .replace('\r', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    Ok(result)
}

/// Convert language name or code to ISO 639-1 code (case-insensitive)
pub fn normalize_language_code(lang: &str) -> String {
    let lower = lang.to_lowercase();
    match lower.as_str() {
        // Already a 2-letter code - return as-is
        "en" | "es" | "fr" | "de" | "it" | "pt" | "ru" | "zh" | "ja" | "ko" |
        "ar" | "nl" | "pl" | "sv" | "da" | "no" | "fi" | "cs" | "el" | "he" |
        "hi" | "hu" | "id" | "ms" | "ro" | "sk" | "th" | "tr" | "uk" | "vi" |
        "bg" | "ca" | "hr" | "et" | "lv" | "lt" | "sl" | "sr" | "tl" | "fa" => lower,
        // Full language names
        "english" => "en".to_string(),
        "spanish" | "espanol" | "español" => "es".to_string(),
        "french" | "francais" | "français" => "fr".to_string(),
        "german" | "deutsch" => "de".to_string(),
        "italian" | "italiano" => "it".to_string(),
        "portuguese" | "portugues" | "português" => "pt".to_string(),
        "russian" | "russkiy" | "русский" => "ru".to_string(),
        "chinese" | "mandarin" | "zhongwen" => "zh".to_string(),
        "japanese" | "nihongo" => "ja".to_string(),
        "korean" | "hangugeo" => "ko".to_string(),
        "arabic" => "ar".to_string(),
        "dutch" | "nederlands" => "nl".to_string(),
        "polish" | "polski" => "pl".to_string(),
        "swedish" | "svenska" => "sv".to_string(),
        "danish" | "dansk" => "da".to_string(),
        "norwegian" | "norsk" => "no".to_string(),
        "finnish" | "suomi" => "fi".to_string(),
        "czech" | "cesky" | "čeština" => "cs".to_string(),
        "greek" | "ellinika" => "el".to_string(),
        "hebrew" | "ivrit" => "he".to_string(),
        "hindi" => "hi".to_string(),
        "hungarian" | "magyar" => "hu".to_string(),
        "indonesian" | "bahasa" => "id".to_string(),
        "malay" | "melayu" => "ms".to_string(),
        "romanian" | "romana" | "română" => "ro".to_string(),
        "slovak" | "slovencina" => "sk".to_string(),
        "thai" => "th".to_string(),
        "turkish" | "turkce" | "türkçe" => "tr".to_string(),
        "ukrainian" | "ukrainska" => "uk".to_string(),
        "vietnamese" | "tiengviet" => "vi".to_string(),
        "bulgarian" | "balgarski" => "bg".to_string(),
        "catalan" | "catala" | "català" => "ca".to_string(),
        "croatian" | "hrvatski" => "hr".to_string(),
        "estonian" | "eesti" => "et".to_string(),
        "latvian" | "latviesu" => "lv".to_string(),
        "lithuanian" | "lietuviu" => "lt".to_string(),
        "slovenian" | "slovenscina" => "sl".to_string(),
        "serbian" | "srpski" => "sr".to_string(),
        "tagalog" | "filipino" => "tl".to_string(),
        "persian" | "farsi" => "fa".to_string(),
        // Default: assume it's a code and pass through
        _ => lower,
    }
}

/// Remembers which service last succeeded, so `shorten_url_fallback` tries it first on
/// the next call. In-memory only (not persisted) - resets on restart. Never holds the
/// last-resort service (see below), so the memo can't reorder the tail of the list.
static LAST_WORKING_SHORTENER: std::sync::Mutex<Option<crate::encoding::UrlShortener>> =
    std::sync::Mutex::new(None);

/// The order `shorten_url_fallback` will actually try, given the configured list and the
/// last-known-good service. Pure so the two rules that aren't plain iteration are testable
/// without hitting the network: an empty list means the built-in default order, and the
/// last-known-good service is moved to the front *unless* it is the final (last-resort)
/// entry, which always stays last.
fn resolve_shortener_order(
    services: &[crate::encoding::UrlShortener],
    last_working: Option<crate::encoding::UrlShortener>,
) -> Vec<crate::encoding::UrlShortener> {
    use crate::encoding::UrlShortener;

    let mut order: Vec<UrlShortener> = if services.is_empty() {
        UrlShortener::default_order()
    } else {
        services.to_vec()
    };

    if let Some(last) = last_working {
        if let Some(pos) = order.iter().position(|s| *s == last) {
            if pos > 0 && pos + 1 < order.len() {
                let s = order.remove(pos);
                order.insert(0, s);
            }
        }
    }
    order
}

/// Shorten a URL, trying `services` in order and falling back to the next one on any
/// failure. `services` is the user's configured list (`Settings::url_shorteners`, from
/// settings.dat's hidden `url_shorteners=` key); an empty list means "use the built-in
/// default order" so a caller can't accidentally disable /url entirely.
///
/// Two rules on top of plain in-order iteration, both inherited from the fixed list this
/// replaced: the service that worked last time is promoted to the front, and the **last**
/// entry is exempt from that promotion - it's the designated last-resort fallback
/// (tinyurl by default) and is only ever reached after everything ahead of it failed.
pub async fn shorten_url_fallback(url: &str, services: &[crate::encoding::UrlShortener]) -> Result<String, String> {
    let order = resolve_shortener_order(services, *LAST_WORKING_SHORTENER.lock().unwrap());

    let mut last_err = "no URL shortener available".to_string();
    let total = order.len();
    for (i, service) in order.into_iter().enumerate() {
        match lookup_tinyurl(url, service).await {
            Ok(short) => {
                if i + 1 < total {
                    *LAST_WORKING_SHORTENER.lock().unwrap() = Some(service);
                }
                return Ok(short);
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Shorten a URL using the selected service. The reply is judged by
/// `parse_shortener_reply`.
pub async fn lookup_tinyurl(url: &str, service: crate::encoding::UrlShortener) -> Result<String, String> {
    use crate::encoding::ShortenRequest;

    let request = service.build_request(url);

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let pending = match &request {
        ShortenRequest::PlainGet(api_url) => client.get(api_url),
        ShortenRequest::JsonPost { url: api_url, body, .. } => client.post(*api_url).json(body),
    };
    let response = pending
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {}", e))?;

    let status = response.status();
    let body = response.text().await
        .map_err(|e| format!("Failed to read response: {}", e))?;

    parse_shortener_reply(&request, status, &body)
}

/// Turn a shortener's reply into the short link, or an error the fallback can move past.
/// Whatever comes back must actually be a URL (start with "http"): services answer
/// failures with 200 and a plain-text body ("Error, database insert failed", "Erreur"),
/// and those must not be handed to the user as a result.
fn parse_shortener_reply(
    request: &crate::encoding::ShortenRequest,
    status: reqwest::StatusCode,
    body: &str,
) -> Result<String, String> {
    use crate::encoding::ShortenRequest;

    let link = match request {
        ShortenRequest::PlainGet(_) => {
            if !status.is_success() {
                return Err(format!("API error: {}", status));
            }
            body.trim().to_string()
        }
        ShortenRequest::JsonPost { field, .. } => {
            let json: Option<serde_json::Value> = serde_json::from_str(body).ok();
            if !status.is_success() {
                // spoo.me explains a refusal as {"error": "...", ...}.
                return Err(json
                    .as_ref()
                    .and_then(|j| j.get("error"))
                    .and_then(|e| e.as_str())
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| format!("API error: {}", status)));
            }
            match json.as_ref().and_then(|j| j.get(*field)).and_then(|v| v.as_str()) {
                Some(link) => link.trim().to_string(),
                None => return Err(format!("no \"{}\" in the reply", field)),
            }
        }
    };

    if link.is_empty() {
        return Err("empty response".to_string());
    }
    if !link.to_lowercase().starts_with("http") {
        return Err(link);
    }
    Ok(link)
}

/// Translate text using MyMemory API (free, no API key required for up to 1000 words/day)
pub async fn lookup_translation(text: &str, target_lang: &str) -> Result<String, String> {
    // Normalize language input (accepts both codes and names)
    let lang_code = normalize_language_code(target_lang);

    // MyMemory API uses langpair format: source|target
    // Using "autodetect" as source to auto-detect the input language
    let encoded_text: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("q", text)
        .append_pair("langpair", &format!("autodetect|{}", lang_code))
        .finish();
    let url = format!("https://api.mymemory.translated.net/get?{}", encoded_text);

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {}", e))?;

    if !response.status().is_success() {
        return Err(format!("API error: {}", response.status()));
    }

    let json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse JSON: {}", e))?;

    // Check for error response
    if let Some(response_status) = json.get("responseStatus").and_then(|s| s.as_i64()) {
        if response_status != 200 {
            let error_msg = json.get("responseDetails")
                .and_then(|d| d.as_str())
                .unwrap_or("Unknown error");
            return Err(format!("Translation failed: {}", error_msg));
        }
    }

    // Get the translated text
    let translated = json.get("responseData")
        .and_then(|d| d.get("translatedText"))
        .and_then(|t| t.as_str())
        .ok_or_else(|| "No translation found in response".to_string())?;

    // Clean up: ensure single line
    let result = translated
        .replace('\n', " ")
        .replace('\r', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    Ok(result)
}

/// Cap a string to max_len bytes at a valid char boundary.
pub(crate) fn cap_text(s: String, max_len: usize) -> String {
    if s.len() <= max_len {
        s
    } else {
        let mut end = max_len;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        s[..end].to_string()
    }
}

/// `WsMessage::ImportSettings` handling — shared by master-WS and daemon (T37). Spawns the
/// import client and routes the result back via `AppEvent::ImportResult`. Confirmed genuinely
/// identical between the two dispatch sites (unlike most of this audit's other findings) — no
/// divergence to reconcile here, just duplication to remove.
pub fn spawn_import_settings(
    event_tx: mpsc::Sender<AppEvent>,
    client_id: u64,
    addr: String,
    password: Option<String>,
    auth_key: Option<String>,
    allow_insecure: bool,
) {
    tokio::spawn(async move {
        let result = crate::remote_client::run_import_client(
            &addr,
            password.as_deref(),
            auth_key.as_deref(),
            allow_insecure,
        ).await;
        let _ = event_tx.send(AppEvent::ImportResult(client_id, addr, result)).await;
    });
}

/// Spawn an async API lookup task for /dict, /urban, /translate, or /tiny commands.
/// Results are sent back via event_tx as ApiLookupResult for the main loop to route to the client.
pub fn spawn_api_lookup(
    event_tx: mpsc::Sender<AppEvent>,
    client_id: u64,
    world_index: usize,
    command: Command,
    // Configured shortener list for /url (Settings::url_shorteners); ignored by the
    // other commands, but taken here so the spawned task doesn't need App access.
    url_shorteners: Vec<crate::encoding::UrlShortener>,
) {
    match command {
        Command::Dict { word } => {
            tokio::spawn(async move {
                let result = match lookup_definition(&word).await {
                    Ok(def) => {
                        let ascii = transliterate_to_ascii(&def);
                        Ok(cap_text(format!("{}: {}", word, ascii), 1024))
                    }
                    Err(e) => Err(format!("Definition lookup failed: {}", e)),
                };
                let _ = event_tx.send(AppEvent::ApiLookupResult(client_id, world_index, result, true)).await;
            });
        }
        Command::Urban { word } => {
            tokio::spawn(async move {
                let result = match lookup_urban_definition(&word).await {
                    Ok(def) => {
                        let ascii = transliterate_to_ascii(&def);
                        Ok(cap_text(format!("{}: {}", word, ascii), 1024))
                    }
                    Err(e) => Err(format!("Urban Dictionary lookup failed: {}", e)),
                };
                let _ = event_tx.send(AppEvent::ApiLookupResult(client_id, world_index, result, true)).await;
            });
        }
        Command::Translate { lang, text } => {
            tokio::spawn(async move {
                let result = match lookup_translation(&text, &lang).await {
                    Ok(trans) => {
                        let ascii = transliterate_to_ascii(&trans);
                        Ok(cap_text(ascii, 1024))
                    }
                    Err(e) => Err(format!("Translation failed: {}", e)),
                };
                let _ = event_tx.send(AppEvent::ApiLookupResult(client_id, world_index, result, true)).await;
            });
        }
        Command::TinyUrl { url } => {
            tokio::spawn(async move {
                let result = match shorten_url_fallback(&url, &url_shorteners).await {
                    Ok(short) => Ok(short),
                    Err(e) => Err(format!("URL shortening failed: {}", e)),
                };
                let _ = event_tx.send(AppEvent::ApiLookupResult(client_id, world_index, result, true)).await;
            });
        }
        _ => {}
    }
}

/// Snapshot of a remote client for the /remote ping check
pub(crate) struct RemoteClientSnapshot {
    id: u64,
    ip: String,
    ctype: String,
    connected: String,
    idle: String,
    world: String,
    paused: bool,
}

/// The `/remote` table's columns.
const REMOTE_COLUMNS: [&str; 8] = ["ID", "IP", "Type", "Conn", "Idle", "Live", "Paused", "World"];

/// The `/remote` table's lines, each column as wide as its widest entry: fixed widths
/// were overrun by a client type (`RemoteConsole`), an idle time (`45m12s`) or an IPv6
/// address, and every column after it moved. The World column, last, isn't padded.
fn remote_table(rows: &[[String; 8]]) -> Vec<String> {
    let mut widths = [0usize; 8];
    for row in rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    rows.iter()
        .map(|row| {
            let mut line: String = row[..7].iter().zip(widths).map(|(cell, w)| format!("{cell:<w$} ")).collect();
            line.push_str(&row[7]);
            line
        })
        .collect()
}

/// Start an async /remote ping check: send PingCheck to all clients, wait 2s, build output.
/// `requesting_client_id` is 0 for console, or the WS client_id that invoked /remote.
pub(crate) fn spawn_remote_ping_check(
    app: &mut App,
    event_tx: mpsc::Sender<AppEvent>,
    requesting_client_id: u64,
    world_index: usize,
) {
    let responses = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::<u64>::new()));
    app.remote_ping_nonce += 1;
    let nonce = app.remote_ping_nonce;
    app.remote_ping_responses = Some(responses.clone());

    // Gather client snapshot and send PingCheck to each
    let mut snapshots = Vec::new();
    if let Some(ref ws_server) = app.ws_server {
        {
            let clients = ws_server.clients.read().unwrap();
            let mut sorted: Vec<_> = clients.iter()
                .filter(|(_, c)| c.authenticated)
                .collect();
            sorted.sort_by_key(|(id, _)| *id);
            for (&id, client) in &sorted {
                let world_name = client.current_world
                    .and_then(|wi| app.worlds.get(wi))
                    .map(|w| w.name.clone())
                    .unwrap_or_else(|| "-".to_string());
                snapshots.push(RemoteClientSnapshot {
                    id,
                    ip: client.ip_address.clone(),
                    ctype: format!("{:?}", client.client_type),
                    connected: format_duration_short(client.connected_at.elapsed()),
                    idle: format_duration_short(client.last_activity.elapsed()),
                    world: world_name,
                    paused: client.paused,
                });
            }
            // Send PingCheck to each authenticated client. Bounded channel (PROTOCOL-
            // ROADMAP.md Step 3) — try_send; a full channel just gets logged (PingCheck
            // carries no world_index, so there's no resync target to flag). Sent as
            // `Outbound::Message` (docs/design/PROTOCOL-ROADMAP.md Step 8) rather than a pre-shared
            // JSON blob: this is a rare, admin-triggered `/l` fan-out (not a hot broadcast
            // path), so it keeps the simpler per-client form used before this step.
            for (&id, client) in &sorted {
                if let Err(mpsc::error::TrySendError::Full(_)) = client.tx.try_send(crate::websocket::Outbound::Message(Box::new(WsMessage::PingCheck { nonce }))) {
                    crate::websocket::log_channel_full(id, &client.ip_address,
                        &format!("client={} PingCheck dropped - outbound channel full (capacity {})",
                            id, crate::websocket::WS_CLIENT_CHANNEL_CAPACITY));
                }
            }
        }
    }

    // Console line showing which world the console/server is viewing
    let console_world = app.worlds.get(app.current_world_index)
        .map(|w| w.name.clone())
        .unwrap_or_else(|| "-".to_string());
    let console_paused = if app.console_paused { "Yes" } else { "No" };
    let header = REMOTE_COLUMNS.map(String::from);
    let console_row = ["-", "localhost", "Console", "-", "-", "Yes", console_paused, &console_world].map(String::from);

    if snapshots.is_empty() {
        // No remote clients — still show console line
        app.remote_ping_responses = None;
        let lines = remote_table(&[header, console_row]);
        let event_tx_clone = event_tx.clone();
        tokio::spawn(async move {
            let _ = event_tx_clone.send(AppEvent::RemoteListResult(requesting_client_id, world_index, lines)).await;
        });
        return;
    }

    // Spawn a 2-second timer that builds the output
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let responded = responses.lock().unwrap().clone();

        let mut rows = vec![header, console_row];
        for snap in &snapshots {
            let alive = if responded.contains(&snap.id) { "Yes" } else { "No" };
            let paused = if snap.paused { "Yes" } else { "No" };
            rows.push([snap.id.to_string(), snap.ip.clone(), snap.ctype.clone(), snap.connected.clone(),
                snap.idle.clone(), alive.to_string(), paused.to_string(), snap.world.clone()]);
        }
        let lines = remote_table(&rows);

        let _ = event_tx.send(AppEvent::RemoteListResult(requesting_client_id, world_index, lines)).await;
    });
}

#[async_recursion(?Send)]
pub(crate) async fn handle_command(cmd: &str, app: &mut App, event_tx: mpsc::Sender<AppEvent>) -> bool {
    let parsed = parse_command(cmd);

    match parsed {
        Command::Help => {
            app.open_help_popup_new();
        }
        Command::HelpTopic { ref topic, ref raw } => {
            use popup::definitions::help::{get_topic_help, create_topic_help_popup, HELP_FIELD_CONTENT};
            if let Some(lines) = get_topic_help(topic) {
                app.popup_manager.open(create_topic_help_popup(lines));
                if let Some(state) = app.popup_manager.current_mut() {
                    state.select_field(HELP_FIELD_CONTENT);
                }
            } else {
                let text = tf::parser::help_text(&app.tf_engine, raw);
                app.emit_client_text(app.current_world_index, &text, false);
            }
        }
        Command::Version => {
            app.add_output(&get_version_string());
        }
        Command::Reach { refresh, lookup } => {
            if refresh {
                crate::reach::forget_local_addrs();
            }
            for line in crate::reach::format_reach_lines(&app.build_reachability_info()) {
                app.add_output(&line);
            }
            if refresh {
                app.add_output("Re-checking firewall and router status...");
                app.request_reachability_refresh(Some((0, 0)), event_tx.clone());
            }
            if lookup {
                app.add_output("Looking up public IP (checkip.amazonaws.com)...");
                app.request_public_ip_lookup(Some((0, 0)), event_tx.clone());
            }
        }
        Command::Menu => {
            app.open_menu_popup_new();
        }
        // Quiet when it works (the panes show it); only an error is said.
        Command::Split { args } => {
            if let Err(msg) = app.split_command(&args) {
                app.add_output(&msg);
            }
        }
        Command::Unsplit => {
            if let Err(msg) = app.split_close() {
                app.add_output(&msg);
            }
        }
        // Link mode (src/linkmode.rs): the console's own.
        Command::Links => app.toggle_link_mode(),
        // The map (src/map): its pane is this console's, the rest the world's.
        Command::Map { args } => app.console_map_command(&args),
        Command::Font => {
            app.add_output("Font settings are available in the web and GUI interfaces.");
        }
        Command::Quit => {
            app.quit_cleanup().await;
            return true; // Signal to quit
        }
        Command::Setup => {
            // Open settings popup for global settings only
            app.open_setup_popup_new();
        }
        Command::Web => {
            // Open web settings popup
            app.open_web_popup_new();
        }
        Command::WorldSelector => {
            // /worlds (no args) - show world selector popup
            app.open_world_selector_new();
        }
        Command::WorldEdit { name } => {
            // /worlds -e or /worlds -e <name>
            let (idx, created) = if let Some(ref world_name) = name {
                // /worlds -e <name> - find or create the world, then edit. Only truly
                // "created" if it didn't already exist - Cancel must roll back a fresh
                // creation but must never touch a pre-existing world.
                match app.find_world(world_name) {
                    Some(existing_idx) => (existing_idx, false),
                    None => {
                        // A new world's name is one word (App::world_name_refusal).
                        if let Some(refusal) = app.world_name_refusal(world_name.trim()) {
                            app.add_output(&refusal);
                            return false;
                        }
                        (app.find_or_create_world(world_name.trim()), true)
                    }
                }
            } else {
                // /worlds -e - edit current world
                (app.current_world_index, false)
            };
            if let Some(why) = app.activity_refusal(idx, "edited") {
                app.add_output(&why);
                return false;
            }
            app.open_world_editor_popup_new(idx, created);
        }
        Command::WorldConnectNoLogin { name } => {
            // /worlds -l <name> - connect without auto-login
            if let Some(idx) = app.find_world(&name) {
                app.switch_world(idx);
                if !app.current_world().connected {
                    if app.current_world().settings.has_connection_settings() {
                        // Set flag to skip auto-login
                        app.current_world_mut().skip_auto_login = true;
                        return Box::pin(handle_command("/__connect", app, event_tx)).await;
                    } else {
                        app.add_output(&format!("World '{}' has no connection settings.", name));
                    }
                }
            } else {
                app.add_output(&format!("World '{}' not found.", name));
            }
        }
        Command::WorldSwitch { name } => {
            // /worlds <name> - switch to world and connect if not already connected
            if let Some(idx) = app.find_world_typed(&name) {
                // World exists - switch to it
                app.switch_world(idx);
                // Connect if not already connected and has settings
                if !app.current_world().connected
                    && app.current_world().settings.has_connection_settings()
                {
                    return Box::pin(handle_command("/__connect", app, event_tx)).await;
                }
            } else {
                // World doesn't exist - show error message (goes through more-mode flow)
                app.add_output(&format!("World '{}' not found.", name));
            }
        }
        Command::WorldConnectBackground { name, no_login } => {
            // /worlds -b <name> - connect to world without switching to it
            if let Some(idx) = app.find_world(&name) {
                if app.worlds[idx].connected {
                    app.add_output(&format!("World '{}' is already connected.", name));
                } else if !app.worlds[idx].settings.has_connection_settings() {
                    app.add_output(&format!("World '{}' has no connection settings.", name));
                } else {
                    app.worlds[idx].skip_auto_login = no_login;
                    let saved_idx = app.current_world_index;
                    app.current_world_index = idx;
                    let result = Box::pin(handle_command("/__connect", app, event_tx)).await;
                    app.current_world_index = saved_idx;
                    return result;
                }
            } else {
                app.add_output(&format!("World '{}' not found.", name));
            }
        }
        Command::WorldsList => {
            // Output connected worlds list as text
            let current_idx = app.current_world_index;
            const KEEPALIVE_SECS: u64 = 5 * 60;
            let worlds_info: Vec<util::WorldListInfo> = app.worlds.iter().enumerate().map(|(idx, world)| {
                let now = std::time::Instant::now();
                let next_nop = if world.connected {
                    world.last_send_time.map(|t| KEEPALIVE_SECS.saturating_sub(t.elapsed().as_secs()))
                } else {
                    None
                };
                util::WorldListInfo {
                    name: world.name.clone(),
                    hidden: world.is_hidden(),
                    connected: world.connected,
                    is_current: idx == current_idx,
                    is_ssl: world.is_tls,
                    is_proxy: world.proxy_pid.is_some(),
                    unseen_lines: world.unseen_lines,
                    last_send_secs: world.last_user_command_time.map(|t| now.duration_since(t).as_secs()),
                    last_recv_secs: world.last_receive_time.map(|t| now.duration_since(t).as_secs()),
                    last_nop_secs: world.last_nop_time.map(|t| now.duration_since(t).as_secs()),
                    next_nop_secs: next_nop,
                    buffer_size: world.output_lines.len() + world.pending_lines.len(),
                }
            }).collect();
            let output = util::format_worlds_list(&worlds_info);
            app.add_output(&output);
        }
        Command::Actions { query } => app.run_actions_command(query),
        Command::RemoteAttach { addr, close, cancel } => {
            if cancel {
                if app.pending_remote_connect.take().is_some() {
                    app.add_output("Cancelled.");
                } else {
                    app.add_output("No pending /server to cancel.");
                }
                return false;
            }
            if close {
                // This process is already an independent master; nothing to detach from.
                app.add_output("Already running as an independent master.");
                return false;
            }
            // A bare /server: this machine's default server (src/clientconf.rs).
            if addr.is_empty() {
                app.open_server_popup();
                return false;
            }
            if !app.is_master {
                app.add_output("Only the master client can use /server.");
                return false;
            }
            if app.request_remote_attach(&addr) {
                let use_gui = app.gui_tx.is_some();
                if let Err(e) = crate::platform::exec_relaunch(Some(&addr), use_gui) {
                    if !use_gui {
                        // The terminal was handed back for the exec (mouse capture off
                        // with it): repaint all of it, the mouse turned on again if wanted.
                        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
                        app.mouse_capture_active = false;
                        app.needs_terminal_clear = true;
                    }
                    app.add_output(&format!("Connect failed: {}", e));
                }
            }
            return false;
        }
        Command::Import { addr } => {
            if !app.is_master {
                app.add_output("Only the master client can use /import.");
                return false;
            }
            // Opens a password/auth-key popup (host prefilled if given); submitting it
            // drives the in-process import (KeyAction::RunImport in input_handler.rs). See
            // plan i-d-like-to-make-snuggly-rain.md, step 8.
            app.popup_manager.open(popup::definitions::import::create_import_popup(&addr));
            return false;
        }
        Command::Connect { host: arg_host, port: arg_port, ssl: arg_ssl } => {
            // Only master client can initiate connections
            if !app.is_master {
                app.add_output("Only the master client can initiate connections.");
                return false;
            }
            if app.current_world().connected {
                app.add_output("Already connected. Use /disconnect first.");
                return false;
            }

            // Route connection based on world type
            let world_type = app.current_world().settings.world_type.clone();
            match world_type {
                WorldType::Slack | WorldType::Discord => {
                    // Background session (crate::chat); reports back via AppEvent::Chat.
                    let kind = if world_type == WorldType::Slack { "Slack" } else { "Discord" };
                    if !app.current_world().settings.has_connection_settings() {
                        app.add_output(&format!("Set the {} token first (/worlds -e).", kind));
                        return false;
                    }
                    app.add_output(&format!("Connecting to {}...", kind));
                    let idx = app.current_world_index;
                    app.spawn_chat_connect(idx, &event_tx);
                    return false;
                }
                WorldType::Shell => {
                    // A local terminal (crate::shell); reports back via AppEvent::Shell. A
                    // build without shell worlds says so instead (`spawn_shell_connect`).
                    if cfg!(feature = "shell-worlds") {
                        app.add_output("Starting shell...");
                    }
                    let idx = app.current_world_index;
                    app.spawn_shell_connect(idx);
                    return false;
                }
                WorldType::Mud | WorldType::MudTimedPrompt => {
                    // Continue with MUD connection below
                }
            }

            // MUD connection: Determine host/port/ssl: use args if provided, else use stored settings
            // (`/connect -x` asks for SSL this once).
            let force_ssl = std::mem::take(&mut app.current_world_mut().force_ssl_once);
            let world_settings = &app.current_world().settings;
            let (raw_host, port, use_ssl) = if let (Some(h), Some(p)) = (arg_host, arg_port) {
                (h, p, arg_ssl)
            } else if !world_settings.hostname.is_empty() && !world_settings.port.is_empty() {
                (
                    world_settings.hostname.clone(),
                    world_settings.port.clone(),
                    world_settings.use_ssl || force_ssl,
                )
            } else {
                app.add_output("Configure host/port in world settings (/worlds)");
                return false;
            };

            // Split comma-separated hostnames (primary,fallback)
            let (host, fallback_host) = if let Some(comma) = raw_host.find(',') {
                let primary = raw_host[..comma].trim().to_string();
                let fallback = raw_host[comma+1..].trim().to_string();
                (primary, if fallback.is_empty() { None } else { Some(fallback) })
            } else {
                (raw_host, None)
            };

            // A TLS world always goes through the proxy, which keeps it across a hot reload
            // (2026-12-03: no longer a setting), wherever this Clay may start processes.
            // Not on Android.
            #[cfg(not(target_os = "android"))]
            let use_tls_proxy = use_ssl && app.policy.processes;
            #[cfg(target_os = "android")]
            let use_tls_proxy = false;

            let ssl_msg = if use_ssl {
                if use_tls_proxy { " with SSL (via proxy)" } else { " with SSL" }
            } else { "" };
            // TF's PENDING hook ("world address"): a gagged one hides the message.
            let pending_arg = format!("{} {} {}", app.current_world().name, host, port);
            let pending_world = app.current_world_index;
            if !app.tf_hook_gagged_for(Some(pending_world), tf::TfHookEvent::Pending, &pending_arg) {
                app.add_output("");
                app.add_output(&format!("Connecting to {}:{}{}...", host, port, ssl_msg));
                app.add_output("");
            }
            app.fire_tf_hook(Some(pending_world), tf::TfHookEvent::Pending, &pending_arg, false);

            // Spawn connection in background to avoid blocking the UI. The console's own
            // connect: a First Command's %host% is this machine.
            app.current_world_mut().connect_ip = Some("127.0.0.1".to_string());
            app.current_world_mut().connection_id += 1;
            let reader_conn_id = app.current_world().connection_id;
            let diag = app.current_world_mut().protocol.new_diag();
            let world_name = app.current_world().name.clone();
            let connect_host = host.clone();
            let connect_fallback = fallback_host.clone();
            let connect_port = port.clone();
            let connect_use_ssl = use_ssl;
            let event_tx_connect = event_tx.clone();
            // Job 14 (plan Phase 4): captured before the spawn since this task has no
            // `app` access - for TelnetConfig::msp_enabled.
            let msp_enabled = app.current_world().settings.msp_enabled;
            let mccp2_enabled = app.current_world().settings.mccp2_enabled;
            let gmcp_enabled = app.policy.gmcp;
            // Job 13 (plan Phase 4, 4.4): same reasoning, for spawn_telnet_writer's
            // initial encoding.
            let initial_encoding = app.current_world().effective_encoding();
            #[cfg(not(target_os = "android"))]
            let proxy_settings = app.current_world().settings.clone();

            tokio::spawn(async move {
                // TLS proxy first, wherever one can run: the proxy holds the TLS connection so it
                // survives hot reload. Done here, in the task, because starting the proxy
                // waits for it to reach the MUD - seconds against a down host, and this
                // used to run on the event loop and freeze the UI for all of it.
                #[cfg(not(target_os = "android"))]
                if use_tls_proxy {
                    // skip_auto_login: handle_connection_success sends it (it also covers
                    // FANSI detection and skip_auto_login, which the proxy helper doesn't).
                    // The proxy is handed the fallback host too (`primary,fallback`), so it
                    // tries both as the direct connect below does.
                    let proxy_host = match &connect_fallback {
                        Some(fallback) => format!("{connect_host},{fallback}"),
                        None => connect_host.clone(),
                    };
                    match crate::daemon::connect_via_tls_proxy(
                        &world_name, &proxy_host, &connect_port, &proxy_settings,
                        event_tx_connect.clone(), reader_conn_id, true, gmcp_enabled, Some(diag.clone()),
                    ).await {
                        Ok((cmd_tx, proxy_pid, proxy_path)) => {
                            let _ = event_tx_connect.send(AppEvent::WorldConnectResult(
                                world_name, reader_conn_id, crate::ConnectOrigin::Console,
                                Ok((cmd_tx, None, true, Some(proxy_pid), Some(proxy_path))),
                            )).await;
                            return;
                        }
                        Err(e) => {
                            let _ = event_tx_connect.send(AppEvent::WorldNotice(
                                world_name.clone(),
                                format!("{}. Falling back to direct TLS connection...", e),
                            )).await;
                        }
                    }
                }

                // Every address of the host (then of the fallback host) in turn, IPv4
                // first - shared with the GUI/daemon connect path.
                let connect_result = crate::daemon::connect_tcp(
                    &world_name, &connect_host, connect_fallback.as_deref(), &connect_port, &event_tx_connect,
                ).await;
                match connect_result {
                    Ok((tcp_stream, failed_first)) => {
                        // Addresses that failed before this one: TF's ICONFAILs.
                        if !failed_first.is_empty() {
                            let _ = event_tx_connect.send(AppEvent::ConnectAttemptsFailed(
                                world_name.clone(), reader_conn_id, failed_first,
                            )).await;
                        }
                        // Where a TLS failure happened, for TF's CONFAIL text.
                        let (peer_addr, peer_port) = match tcp_stream.peer_addr() {
                            Ok(a) => {
                                diag.set_peer(a.to_string());
                                (a.ip().to_string(), a.port().to_string())
                            }
                            Err(_) => (connect_host.clone(), connect_port.clone()),
                        };
                        // Store the socket fd/handle for hot reload (before splitting)
                        #[cfg(unix)]
                        let socket_fd: Option<SocketFd> = {
                            use std::os::unix::io::AsRawFd;
                            Some(tcp_stream.as_raw_fd())
                        };
                        #[cfg(windows)]
                        let socket_fd: Option<SocketFd> = {
                            use std::os::windows::io::AsRawSocket;
                            Some(tcp_stream.as_raw_socket() as i64)
                        };
                        #[cfg(not(any(unix, windows)))]
                        let socket_fd: Option<SocketFd> = None;

                        // Enable TCP keepalive to detect dead connections faster
                        enable_tcp_keepalive(&tcp_stream);

                        // Handle SSL if needed
                        let connection_result: Result<(StreamReader, StreamWriter, bool), String> = if connect_use_ssl {
                            {
                                use rustls::RootCertStore;
                                use tokio_rustls::TlsConnector;
                                use rustls::pki_types::ServerName;

                                let mut root_store = RootCertStore::empty();
                                root_store.roots = webpki_roots::TLS_SERVER_ROOTS.to_vec();

                                let config = rustls::ClientConfig::builder()
                                    .dangerous()
                                    .with_custom_certificate_verifier(Arc::new(crate::platform::danger_rustls::TofuVerifier::new(format!("{}:{}", connect_host, connect_port))))
                                    .with_no_client_auth();

                                let connector = TlsConnector::from(Arc::new(config));
                                let server_name = match ServerName::try_from(connect_host.clone()) {
                                    Ok(sn) => sn,
                                    Err(e) => {
                                        let _ = event_tx_connect.send(AppEvent::ConnectionFailed(
                                            world_name.clone(),
                                            reader_conn_id,
                                            crate::daemon::ConnectFailure::at(peer_addr, peer_port, format!("Invalid server name: {}", e)),
                                        )).await;
                                        return;
                                    }
                                };

                                match connector.connect(server_name, tcp_stream).await {
                                    Ok(tls_stream) => {
                                        // TF's CONNECT hook names the cipher.
                                        if let Some(cipher) = crate::daemon::tls_cipher_name(tls_stream.get_ref().1) {
                                            let _ = event_tx_connect.send(AppEvent::TlsCipher(world_name.clone(), reader_conn_id, cipher)).await;
                                        }
                                        if let Some(version) = crate::daemon::tls_version_name(tls_stream.get_ref().1) {
                                            diag.set_tls_version(version);
                                        }
                                        let (r, w) = tokio::io::split(tls_stream);
                                        Ok((StreamReader::Tls(r), StreamWriter::Tls(w), true))
                                    }
                                    Err(e) => {
                                        Err(format!("SSL handshake failed: {}", e))
                                    }
                                }
                            }
                        } else {
                            let (r, w) = tcp_stream.into_split();
                            Ok((StreamReader::Plain(r), StreamWriter::Plain(w), false))
                        };

                        match connection_result {
                            Ok((read_half, write_half, is_tls)) => {
                                // Create writer task. Plan Job 13 (Phase 4, 4.4): migrated
                                // onto spawn_telnet_writer - see the two proxy sites above
                                // for the full reasoning.
                                let cmd_tx = spawn_telnet_writer(write_half, initial_encoding);

                                // Clone for reader task
                                let event_tx_read = event_tx_connect.clone();
                                let read_world_name = world_name.clone();

                                // Plan Job 6, 2.4 (investigate-differences-between-tinyfugu-
                                // fluffy-stallman.md): migrated onto spawn_telnet_reader (see
                                // Job 5's daemon.rs migration, telnet_reader.rs, for the worked
                                // example). This was already the richest of commands.rs's three
                                // reader loops - one of only two sites in the whole codebase that
                                // handled wont_echo_seen - so nothing is gained or lost here; see
                                // the Job 6 report for what the other two (which never
                                // decompressed MCCP2) gained.
                                let telnet_cfg = TelnetConfig {
                                    term_type: std::env::var("TERM").unwrap_or_else(|_| "ANSI".to_string()),
                                    msp_enabled,
                                    mccp2_enabled,
                                    gmcp_enabled,
                                    // Job 12 (plan Phase 4, 4.1): `is_tls` here is the bool the
                                    // connection_result match just destructured (true for the TLS
                                    // arm, false for the plain arm).
                                    is_tls,
                                    diag: Some(diag.clone()),
                                    ..TelnetConfig::default()
                                };
                                spawn_telnet_reader(
                                    read_half,
                                    cmd_tx.clone(),
                                    event_tx_read,
                                    TelnetTarget::World(read_world_name),
                                    reader_conn_id,
                                    telnet_cfg,
                                );

                                // Notify main loop of successful connection
                                // For TLS, socket_fd should be None (can't preserve across reload)
                                let final_socket_fd = if is_tls { None } else { socket_fd };
                                let _ = event_tx_connect.send(AppEvent::ConnectionSuccess(
                                    world_name,
                                    cmd_tx,
                                    final_socket_fd,
                                    is_tls
                                )).await;
                            }
                            Err(e) => {
                                let _ = event_tx_connect.send(AppEvent::ConnectionFailed(
                                    world_name, reader_conn_id, crate::daemon::ConnectFailure::at(peer_addr, peer_port, e),
                                )).await;
                            }
                        }
                    }
                    Err(failure) => {
                        let _ = event_tx_connect.send(AppEvent::ConnectionFailed(world_name, reader_conn_id, failure)).await;
                    }
                }
            });
        }
        Command::Disconnect { world } => {
            execute_disconnect_command(app, &world, app.current_world_index, false);
        }
        Command::Chat { world, args } => {
            let world_index = app.current_world_index;
            execute_chat_command(app, &world, &args, world_index, false);
        }
        Command::Flush => {
            let line_count = app.current_world().output_lines.len();
            app.current_world_mut().output_lines.clear();
            app.current_world_mut().pending_lines.clear();
            app.current_world_mut().scroll_offset = 0;
            app.current_world_mut().lines_since_pause = 0;
            app.current_world_mut().paused = false;
            // Broadcast flush to WebSocket clients
            let world_index = app.current_world_index;
            app.ws_broadcast(WsMessage::WorldFlushed { world_index });
            app.add_output(&format!("Flushed {} lines from output buffer.", line_count));
        }
        Command::Send { text, all_worlds, target_world, world_type, no_newline, run_hook } => {
            let world_index = app.current_world_index;
            execute_send_command(app, &text, all_worlds, &target_world, &world_type, no_newline, run_hook, world_index, false);
        }
        Command::Log { world, log_input, log_local: _, log_global: _, action } => {
            let world_index = app.current_world_index;
            execute_log_command(app, &world, log_input, &action, world_index, false);
        }
        Command::Reload { ui, bad } => {
            if let Some(bad) = bad {
                app.add_output(&crate::util::bad_argument(crate::RELOAD_USAGE, &bad));
                return false;
            }
            // Hot reload is not available on Android/Termux
            #[cfg(target_os = "android")]
            {
                let _ = ui;
                app.add_output("Hot reload is not available on this platform.");
                app.add_output("Restart the app manually to apply changes.");
            }

            #[cfg(not(target_os = "android"))]
            {
                // `/reload --console|--gui`: whether the other interface can run here is
                // asked before anything is said or saved (a successor that can't start
                // loses every connection).
                if let Some(problem) = app.reload_switch_problem(ui) {
                    app.add_output(&problem);
                    return false;
                }
                app.reload_ui = ui;

                // First check if we can find the executable (handling " (deleted)" suffix)
                let exe_path = match get_executable_path() {
                    Ok((p, _)) => p,
                    Err(e) => {
                        app.add_output(&format!("Cannot find executable: {}", e));
                        return false;
                    }
                };

                if !exe_path.exists() {
                    app.add_output(&format!("Executable not found: {}", exe_path.display()));
                    app.add_output("Hot reload requires the binary to exist on disk.");
                    app.add_output("If running via 'cargo run', try running the compiled binary directly.");
                    return false;
                }

                // Check if there are any TLS connections that will be lost (only those without proxy)
                let tls_worlds: Vec<_> = app
                    .worlds
                    .iter()
                    .filter(|w| w.connected && w.is_tls && w.proxy_pid.is_none())
                    .map(|w| w.name.clone())
                    .collect();

                if !tls_worlds.is_empty() {
                    app.add_output(&format!(
                        "Warning: TLS connections will be closed: {}",
                        tls_worlds.join(", ")
                    ));
                    app.add_output("These connections will need to be re-established after reload.");
                }

                // Binary path is only shown on failure (see error handler below)

                // Notify connected web/GUI clients to reconnect after reload
                app.ws_broadcast(WsMessage::ServerReloading);

                // MCCP2 hot-reload drain (job 2 of 2 - see CLAUDE.md's hot-reload notes):
                // if any connected world is compressed, defer instead of exec'ing now -
                // should_defer_reload_for_mccp2 has already sent it IAC DONT MCCP2 and
                // armed the drain deadline. run_app's own event loop (the only loop that
                // calls handle_command for /reload) polls mccp2_reload_ready_to_exec once
                // per pass and performs the terminal-restore + exec_reload below itself
                // once every drained world's stream ends, or the deadline passes.
                if app.should_defer_reload_for_mccp2() {
                    app.add_output("Waiting for compressed (MCCP2) connection(s) to finish before reloading...");
                    return false;
                }

                // Hand the terminal back before exec. Must disable mouse tracking and
                // bracketed paste *before* raw mode goes away — see
                // platform::restore_terminal_for_exec.
                crate::platform::restore_terminal_for_exec();
                app.mouse_capture_active = false;

                match exec_reload(app) {
                    Ok(()) => {
                        // This should never be reached - exec replaces the process
                        unreachable!();
                    }
                    Err(e) => {
                        // Restore terminal state if exec failed
                        let _ = crossterm::terminal::enable_raw_mode();
                        let _ = crossterm::execute!(
                            std::io::stdout(),
                            crossterm::terminal::EnterAlternateScreen,
                            crossterm::event::EnableBracketedPaste,
                            crossterm::terminal::Clear(crossterm::terminal::ClearType::All),
                            crossterm::cursor::MoveTo(0, 0)
                        );
                        // The screen is blank now, but ratatui takes it for its last frame.
                        app.needs_terminal_clear = true;
                        app.add_output(&format!("Hot reload failed: {}", e));
                        app.add_output(&format!("Executable path: {}", exe_path.display()));
                        app.reload_ui = None;
                    }
                }
            }
        }
        Command::Tts { args } => app.tts_command(&args, None, &event_tx),
        Command::Update { want } => {
            // The console is the server: its /update is the server's own update
            // (src/selfupdate.rs); the result comes back as AppEvent::UpdateResult.
            app.start_server_update(want, None, &event_tx);
        }
        Command::Remote => {
            // requesting_client_id 0 = console (results displayed via add_output in RemoteListResult handler)
            spawn_remote_ping_check(app, event_tx.clone(), 0, app.current_world_index);
        }
        Command::RemoteKill { client_id } => {
            let msg = if let Some(ref ws_server) = app.ws_server {
                let ip = {
                    let clients = ws_server.clients.read().unwrap();
                    clients.get(&client_id).map(|c| c.ip_address.clone())
                };
                if let Some(ip) = ip {
                    let mut clients_mut = ws_server.clients.write().unwrap();
                    clients_mut.remove(&client_id);
                    format!("Disconnected remote client {} ({})", client_id, ip)
                } else {
                    format!("No client with ID {}.", client_id)
                }
            } else {
                "WebSocket server is not running.".to_string()
            };
            app.add_output(&msg);
        }
        Command::RemotePause { client_id } => {
            let msg = match app.ws_toggle_client_paused(client_id) {
                Some((new_paused, ip)) => {
                    app.ws_send_to_client(client_id, WsMessage::PausedState { paused: new_paused });
                    app.broadcast_activity();
                    if new_paused {
                        format!("Paused remote client {} ({}) — activity now visible on other sessions.", client_id, ip)
                    } else {
                        format!("Resumed remote client {} ({}).", client_id, ip)
                    }
                }
                None => format!("No client with ID {}.", client_id),
            };
            app.add_output(&msg);
        }
        Command::RemotePauseConsole => {
            let msg = app.toggle_console_pause();
            app.add_output(&msg);
        }
        Command::Pause => {
            let msg = app.pause_other_interfaces(None);
            app.add_output(&msg);
        }
        Command::PauseWorld { world, set } => {
            let current = app.current_world_index;
            let msg = app.pause_world_command(world.as_deref(), set, current);
            app.add_output(&msg);
        }
        Command::PauseUsage => {
            app.add_output(crate::PAUSE_USAGE);
        }
        Command::BanList => {
            // Show current banned hosts. Format matches the WS/daemon copies
            // (main.rs, daemon.rs) exactly, including the Type column this
            // console version used to omit.
            let bans = app.ban_list.get_ban_info();
            if bans.is_empty() {
                app.add_output("No hosts are currently banned.");
            } else {
                app.add_output("");
                app.add_output("Banned Hosts:");
                app.add_output("─".repeat(70).as_str());
                app.add_output(&format!("{:<20} {:<12} {}", "Host", "Type", "Last URL/Reason"));
                app.add_output("─".repeat(70).as_str());
                for (ip, ban_type, reason) in &bans {
                    let reason_display = if reason.is_empty() { "(unknown)" } else { reason };
                    app.add_output(&format!("{:<20} {:<12} {}", ip, ban_type, reason_display));
                }
                app.add_output("─".repeat(70).as_str());
                app.add_output("Use /unban <host> to remove a ban.");
            }
            // Broadcast to remote clients
            app.ws_broadcast(WsMessage::BanListResponse { bans });
        }
        Command::Unban { host } => {
            // `remove_ban` takes it out of bans.dat too (http::BanList::kept).
            if app.ban_list.remove_ban(&host) {
                app.add_output(&format!("Removed ban for: {}", host));
                // Broadcast updated ban list to remote clients
                app.ws_broadcast(WsMessage::BanListResponse { bans: app.ban_list.get_ban_info() });
                app.ws_broadcast(WsMessage::UnbanResult { success: true, host: host.clone(), error: None });
            } else {
                app.add_output(&format!("No ban found for: {}", host));
                app.ws_broadcast(WsMessage::UnbanResult { success: false, host: host.clone(), error: Some("No ban found".to_string()) });
            }
        }
        Command::TestMusic => {
            let test_notes = generate_test_music_notes();
            app.play_ansi_music_console(&test_notes);
            app.add_output("Playing test music (Super Mario Bros)...");
        }
        Command::Notify { message } => {
            // Send notification to mobile clients
            let title = app.current_world().name.clone();
            app.ws_broadcast(WsMessage::Notification {
                title,
                message: message.clone(),
            });
            app.add_output(&format!("Notification sent: {}", message));
        }
        Command::Say { text } => {
            // Spoken by the console and for every client, each with its own text-to-speech.
            let world_index = app.current_world_index;
            app.say_everywhere(world_index, &text);
            app.add_output(&format!("TTS: {}", text));
        }
        // In the background (result: AppEvent::ApiLookupResult to client 0, the console)
        // - these used to be awaited here, freezing the UI for up to each lookup's 10s
        // timeout.
        cmd @ (Command::Dict { .. } | Command::Urban { .. }) => {
            let world_index = app.current_world_index;
            spawn_api_lookup(event_tx, 0, world_index, cmd, Vec::new());
        }
        Command::DictUsage => {
            let world_idx = app.current_world_index;
            app.emit_usage(world_idx, &[
                "Usage: /dict <word>",
                "  Looks up <word> in the dictionary and places the definition in the input buffer.",
                "  Example: /dict hello",
            ], false);
        }
        Command::UrbanUsage => {
            let world_idx = app.current_world_index;
            app.emit_usage(world_idx, &[
                "Usage: /urban <word>",
                "  Looks up <word> in Urban Dictionary and places the definition in the input buffer.",
                "  Example: /urban yeet",
            ], false);
        }
        cmd @ Command::Translate { .. } => {
            let world_index = app.current_world_index;
            spawn_api_lookup(event_tx, 0, world_index, cmd, Vec::new());
        }
        Command::TranslateUsage => {
            let world_idx = app.current_world_index;
            app.emit_usage(world_idx, &[
                "Usage: /translate <lang> <text>",
                "  Translates <text> to <lang> and places the result in the input buffer.",
                "  <lang> can be a code (es, fr, de) or name (spanish, french, german).",
                "  Example: /translate spanish Hello, how are you?",
                "  Example: /tr es Hello",
            ], false);
        }
        cmd @ Command::TinyUrl { .. } => {
            let world_index = app.current_world_index;
            spawn_api_lookup(event_tx, 0, world_index, cmd, app.settings.url_shorteners.clone());
        }
        Command::TinyUrlUsage => {
            let world_idx = app.current_world_index;
            app.emit_usage(world_idx, &[
                "Usage: /url <url>",
                "  Shortens <url> and places the result in the input buffer.",
                "  Example: /url https://github.com/c-hudson/clay",
            ], false);
        }
        Command::Dump { args } => {
            // Don't use add_output on success — it resets lines_since_pause and
            // scrolls. /dump must be passive and not disturb more-mode state.
            match app.resolve_dump_scope(&args) {
                Ok(scope) => {
                    let _ = app.write_debug_dump("console", &scope);
                }
                Err(e) => {
                    let world_idx = app.current_world_index;
                    app.emit_usage(world_idx, &[e.as_str()], false);
                }
            }
        }
        Command::Mssp => {
            let world_idx = app.current_world_index;
            execute_mssp_command(app, world_idx, false);
        }
        Command::Info { world } => {
            let here = app.current_world_index;
            match app.info_world(world.as_deref(), here) {
                Ok(idx) => {
                    let lines = crate::info::report_lines(&app.build_info_report(idx, None), true);
                    app.emit_client_lines(here, &lines, false);
                }
                Err(e) => app.add_output(&e),
            }
        }
        Command::Stats { show } => {
            let world_idx = app.current_world_index;
            execute_stats_command(app, world_idx, show, false);
        }
        Command::Msdp { verb, target } => {
            let world_idx = app.current_world_index;
            execute_msdp_command(app, world_idx, &verb, target.as_deref(), false);
        }
        Command::MsdpUsage => {
            let world_idx = app.current_world_index;
            app.emit_usage(world_idx, &[
                "Usage: /msdp <LIST|REPORT|UNREPORT|SEND> [target]",
                "  LIST targets: COMMANDS, LISTS, CONFIGURABLE_VARIABLES,",
                "                REPORTABLE_VARIABLES, SENDABLE_VARIABLES, REPORTED_VARIABLES",
                "  Example: /msdp LIST REPORTABLE_VARIABLES",
                "  Example: /msdp REPORT HEALTH",
            ], false);
        }
        Command::RemoveWorld { names } => {
            let world_idx = app.current_world_index;
            execute_remove_world_command(app, &names, world_idx, false);
        }
        Command::WorldConnectHostPort { host, port, use_ssl, no_login, background } => {
            match prepare_world_connect_host_port(app, &host, &port, use_ssl, no_login, background) {
                Ok(followup) => return Box::pin(handle_command(&followup, app, event_tx)).await,
                Err(e) => app.add_output(&e),
            }
        }
        Command::Shell { args } => match prepare_shell_world(app, &args) {
            Ok(followup) => return Box::pin(handle_command(&followup, app, event_tx)).await,
            Err(e) => app.add_output(&e),
        },
        Command::EditList | Command::Edit { .. } => {
            // The split-screen editor (App::run_note_command, shared with the remote console).
            app.run_note_command(&parsed);
        }
        Command::Window { .. } => {
            app.add_output("Use /window from a web or GUI client to open a new window.");
        }
        Command::Tag => {
            // Toggle MUD tag display (same as F2) - silent, no output
            app.show_tags = !app.show_tags;
            app.needs_output_redraw = true;
            // Broadcast to WebSocket clients
            app.ws_broadcast(WsMessage::ShowTagsChanged { show_tags: app.show_tags });
        }
        Command::ActionCommand { name, args } => {
            // Check if this is an action command (/name), respecting the action's world field.
            let current_world_name = app.current_world().name.clone();
            let action_found = find_invocable_action(&app.settings.actions, &name, &current_world_name).cloned();

            if let Some(action) = action_found {
                // Skip disabled actions
                if !action.enabled {
                    app.add_output(&format!("Action '{}' is disabled.", action.name));
                } else {
                // Execute the action's commands - process each individually
                let mut sent_to_server = false;
                for cmd_str in action_commands_to_run(&action, &args) {
                    let world_idx = app.current_world_index;
                    // Unified command system - route through TF parser, applying what each
                    // command did in order (see tfrun).
                    if cmd_str.starts_with('/') {
                        app.sync_tf_world_info();
                        let effects = app.tf_engine.run(&cmd_str);
                        if effects.iter().any(|e| matches!(e, tf::effects::TfEffect::Send { .. })) {
                            sent_to_server = true;
                        }
                        let ctx = crate::tfrun::TfEffectCtx::for_world(world_idx, false);
                        if crate::tfrun::run_tf_effects_console(app, effects, ctx, &event_tx).await {
                            return true;
                        }
                    } else {
                        // Plain text - send to server if connected (captured via
                        // send_to_world too - an action's command list entry with no
                        // leading '/' is the common case for a simple action).
                        if app.worlds[world_idx].command_tx.is_some() {
                            app.send_to_world(world_idx, cmd_str);
                            sent_to_server = true;
                        } else {
                            app.add_output(&format!("Not connected. Cannot send: {}", cmd_str));
                        }
                    }
                }
                if sent_to_server {
                    app.current_world_mut().last_send_time = Some(std::time::Instant::now());
                }
                }
            } else {
                // No matching action - try TF engine (handles /recall, /set, /echo, etc.).
                // A command TF doesn't know either comes back as a Clay command, which
                // `tfrun` reports as unknown rather than handing back to TF.
                app.sync_tf_world_info();
                let effects = app.tf_engine.run(cmd);
                let ctx = crate::tfrun::TfEffectCtx::for_world(app.current_world_index, false);
                if crate::tfrun::run_tf_effects_console(app, effects, ctx, &event_tx).await {
                    return true;
                }
            }
        }
        Command::NotACommand { text } => {
            // Not a command - send to MUD as regular input. Via send_to_world (captures
            // via capture_sent_line) rather than a raw tx.try_send: this arm is reached
            // both by genuinely typed input and by TF's dokey()/kbgoto()-driven
            // SendCommand simulation, so it must capture like every other send site.
            let world_idx = app.current_world_index;
            if app.send_to_world(world_idx, text) {
                app.worlds[world_idx].last_send_time = Some(std::time::Instant::now());
            }
        }
        Command::Unknown { cmd } => {
            app.add_output(&format!("Unknown command: {}", cmd));
        }
        // An argument the command doesn't take: its usage line, nothing done.
        Command::Usage { text } => {
            for line in text.lines() {
                app.add_output(line);
            }
        }
    }
    false
}

/// Job 15: drains the "engine records, App drains" queue `/xtitle` and the `/limit`
/// family use (`TfEngine::pending_xtitle`/`pending_limit_op` - see each command's own
/// doc comment in builtins.rs). (`/more` and `/wrap` are `TfEffect::Setting`s now,
/// applied in every interface.) **Console-only**: called from exactly one site, the interactive
/// console TUI's own per-typed-command post-processing (main.rs, right alongside
/// `process_pending_world_ops`/`process_pending_tf_commands`/`process_pending_tf_outputs`
/// above) - never from the WS/daemon dispatch paths, which have no terminal to set a
/// title on and no per-tick loop of their own to drain from. A WS/GUI/web client's
/// `/xtitle`/`/more`/`/wrap`/`/limit` still reaches the TF engine (which is shared by
/// the whole `App`) and sets these same fields, but nothing consumes them until the
/// LOCAL console next processes a typed command - a documented rough edge (finding 33
/// in the TF-parity plan), not a crash or data loss.
pub(crate) fn apply_pending_tf_console_ops(app: &mut App) {
    if let Some(title) = app.tf_engine.pending_xtitle.take() {
        // crossterm's own SetTitle command, queued straight to stdout - CLAUDE.md's
        // no-println!/eprintln! rule is about raw text/debug output corrupting the
        // ratatui screen; a terminal control command like this one is the same
        // mechanism the rest of the TUI already uses for mouse capture, alternate
        // screen, etc. (see the many other `crossterm::execute!(std::io::stdout(), ...)`
        // call sites in this file and main.rs) - never through `add_output`/the line
        // buffer, so it can never reach `/recall` or a client's own output stream.
        let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::SetTitle(title));
    }

    if let Some(op) = app.tf_engine.pending_limit_op.take() {
        apply_limit_op(app, op);
    }

    // TF-parity plan Job 22a/P2.7: this is the console's own single per-typed-command site
    // (see this function's own doc comment), so it's also the right place to check whether
    // the just-executed command was a `/bind`/`/def -b`/`-B`/`/unbind`/`/undef`/`/undefn`/
    // `/undeft`/`/purge` that changed which keys a web/GUI client should hand to the server
    // via `RunKeyBinding` - cheap even when it wasn't (a string compare against the last
    // value broadcast), so it's simplest to just always check rather than pattern-match the
    // command text for the handful of TF verbs that can affect it.
    app.refresh_tf_bound_keys_if_changed();
}

/// The actual `/limit`/`/unlimit`/`/relimit` work, driving the existing F4 filter popup
/// (`FilterPopup`) - see `apply_pending_tf_console_ops`'s doc comment for why this is
/// console-only, and `tf::PendingLimitOp`/`builtins::cmd_limit` for how a request gets
/// here. `pub(crate)` so `input_handler::dispatch_action_impl`'s `toggle_limit` action
/// (TF-parity plan Job 22a/P2.7, ruling table's `Esc-L`) can call it directly instead of
/// going through the queued `pending_limit_op`/`apply_pending_tf_console_ops` round trip -
/// a live keypress already has `&mut App` in hand, so there's nothing to queue.
pub(crate) fn apply_limit_op(app: &mut App, op: tf::PendingLimitOp) {
    match op {
        tf::PendingLimitOp::Clear => {
            app.filter_popup.close();
            app.needs_output_redraw = true;
        }
        tf::PendingLimitOp::Reapply => {
            if let Some((pattern, invert, attrs_only, style)) = app.last_limit.clone() {
                open_limit(app, pattern, invert, attrs_only, style);
            } else {
                app.add_output("No previous /limit to repeat.");
            }
        }
        tf::PendingLimitOp::Apply { pattern, invert, attrs_only, style } => {
            let pattern_text = pattern.unwrap_or_default();
            app.last_limit = Some((pattern_text.clone(), invert, attrs_only, style));
            open_limit(app, pattern_text, invert, attrs_only, style);
        }
    }
}

/// Shared by both `Apply` and `Reapply` above - sets the filter popup's fields and
/// re-runs its own `update_filter` against the current world's output.
fn open_limit(app: &mut App, pattern: String, invert: bool, attrs_only: bool, style: tf::TfMatchMode) {
    app.filter_popup.style = style;
    app.filter_popup.invert = invert;
    app.filter_popup.attrs_only = attrs_only;
    app.filter_popup.filter_text = pattern;
    app.filter_popup.cursor = app.filter_popup.filter_text.len();
    app.filter_popup.visible = true;
    app.refresh_filter();
    app.needs_output_redraw = true;
}

/// Execute a resolved `Command::Send` against one or more target worlds - shared by all
/// three interfaces that used to each hand-roll this (console: this file's own
/// `Command::Send` arm, `--multiuser`/`-D`: daemon.rs, master WS: main.rs), which had
/// drifted into three near-identical copies of the same all_worlds/target_world/no_newline
/// logic (CLAUDE.md: prefer one shared helper over patching a copy). Adds TF's `-T<type>`
/// (fan out to every connected world whose `WorldType::name()` glob-matches `world_type`,
/// case-insensitively) and `-h`/`run_hook` (fire the SEND hook per target world first,
/// skipping any world a matching non-quiet hook gags - see /help hooks' SEND rule and
/// finding C.10) on top of the pre-existing -W/-w/-n behavior. `message_world_idx` is both
/// the "current world" target when no -W/-T/-w is given and the destination for any
/// informational text this produces (mirrors every other per-command-source `emit_client_text`
/// call).
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_send_command(
    app: &mut App,
    text: &str,
    all_worlds: bool,
    target_world: &Option<String>,
    world_type: &Option<String>,
    no_newline: bool,
    run_hook: bool,
    message_world_idx: usize,
    is_daemon_mode: bool,
) -> Vec<usize> {
    // The world's encoding, IAC-escaped, with any telnet command a script wrote into the
    // line (char(255) and its byte) sent as that command (telnet::script_send_bytes); -n
    // leaves off the end-of-line. What is recorded is the line without its commands.
    let make_write_cmd = |t: &str| WriteCommand::Script { text: t.to_string(), eol: !no_newline };
    let recorded = crate::telnet::script_send_text(text);

    let targets: Vec<usize> = if all_worlds {
        // Every connected world but a hidden shell world (World::is_hidden).
        (0..app.worlds.len()).filter(|&i| app.worlds[i].connected && !app.worlds[i].is_hidden()).collect()
    } else if let Some(type_pattern) = world_type {
        // "mud" is a literal (no wildcard chars), so the anchored regex it compiles to
        // (`^mud$`) would not match `MudTimedPrompt::name()` ("mud_timed_prompt") even
        // though a Timed Prompt world is a MUD in every other sense. Special-case the
        // bare "mud" pattern to mean `WorldType::is_mud()` so `/send -T mud` reaches
        // both MUD types, same as connection routing and editor visibility do.
        let is_bare_mud_pattern = type_pattern.eq_ignore_ascii_case("mud");
        let regex_pattern = crate::actions::wildcard_to_regex(type_pattern);
        let re = regex::RegexBuilder::new(&regex_pattern).case_insensitive(true).build().ok();
        (0..app.worlds.len())
            .filter(|&i| app.worlds[i].connected)
            .filter(|&i| {
                if is_bare_mud_pattern {
                    return app.worlds[i].settings.world_type.is_mud();
                }
                let type_name = app.worlds[i].settings.world_type.name();
                re.as_ref().is_some_and(|r| r.is_match(type_name))
            })
            .collect()
    } else if let Some(target) = target_world {
        match app.find_world(target) {
            Some(idx) if app.worlds[idx].connected => vec![idx],
            Some(_) => {
                app.emit_client_text(message_world_idx, &format!("World '{}' is not connected.", target), is_daemon_mode);
                return Vec::new();
            }
            None => {
                app.emit_client_text(message_world_idx, &format!("World '{}' not found.", target), is_daemon_mode);
                return Vec::new();
            }
        }
    } else if message_world_idx < app.worlds.len() {
        if !app.worlds[message_world_idx].connected {
            app.emit_client_text(message_world_idx, "Not connected. Use /worlds to connect.", is_daemon_mode);
            return Vec::new();
        }
        vec![message_world_idx]
    } else {
        vec![]
    };

    if targets.is_empty() {
        let msg = match world_type {
            Some(t) => format!("No connected worlds match type '{}'.", t),
            None => "No connected worlds to send to.".to_string(),
        };
        app.emit_client_text(message_world_idx, &msg, is_daemon_mode);
        return Vec::new();
    }

    let single_target = targets.len() == 1 && !all_worlds && world_type.is_none();
    let mut sent = Vec::new();
    for idx in targets {
        if run_hook {
            // /help hooks' SEND rule: a matching non-quiet hook means the original text is
            // NOT sent - the same behavior ordinary typed input already gets (main.rs's
            // console key-handling loop). By default (run_hook == false) /send fires no
            // hook at all, matching real TF's own documented default.
            let suppressed = app.fire_tf_hook(Some(idx), tf::TfHookEvent::Send, text, is_daemon_mode);
            if suppressed {
                continue;
            }
        }
        if let Some(tx) = &app.worlds[idx].command_tx {
            if tx.try_send(make_write_cmd(text)).is_ok() {
                app.worlds[idx].last_send_time = Some(std::time::Instant::now());
                // Capture directly (not send_to_world: that frames a WriteCommand::Text,
                // and this is a Script line) - /send is the single shared implementation
                // for all three interfaces, so this one call covers typed AND
                // trigger-issued /send alike.
                app.capture_sent_line(idx, &recorded);
                sent.push(idx);
            }
        }
    }

    if sent.is_empty() {
        let msg = if single_target { "Failed to send command." } else { "No connected worlds to send to." };
        app.emit_client_text(message_world_idx, msg, is_daemon_mode);
    }
    sent
}

/// Execute a resolved `Command::Log` - shared by console (this file's own `Command::Log`
/// arm), `--multiuser`/`-D` (daemon.rs) and master WS (main.rs), same reasoning as
/// `execute_send_command`. Maps TF's multi-stream `/log` (`/help log`) onto Clay's simpler
/// one-log-per-world model (`WorldSettings::log_enabled` + `World::open_log_file`):
///
/// - A totally bare `/log` (no -wilg selector at all) lists every world currently logging.
///   Any selector present resolves to exactly one target world instead - named (`-w<world>`),
///   explicitly current (bare `-w`), or current by default (nothing at all, once some other
///   selector like `-i` made this a targeted call rather than the bare "list" case) - real
///   tf's own "-g is assumed if -ligw not given" default is deliberately NOT followed here;
///   Clay's per-world model has no combined-all-worlds stream to default to, so "current
///   world" is the one sensible default (matches `/help send`'s already-established
///   "no -w means current world" convention elsewhere in this same command family).
/// - `-i` toggles the global `Settings.log_input_enabled` - the one real Clay analog to TF's
///   separate "keyboard input" log stream.
/// - `-l`/`-g` are accepted (so a script using them doesn't error) but have no distinct
///   effect: Clay's per-world log already combines local and server output in one file, and
///   Clay has no single combined-all-worlds stream for `-g` to mean anything different.
/// - `ON` (re)opens the target's normal, auto-computed log file, clearing any earlier
///   `<file>` override. `<file>` logs to that exact path instead (`World::log_custom_path`,
///   `~` expanded the same way `/lcd` expands it). `OFF` stops logging and clears any
///   override so a later `ON` goes back to the normal file.
pub(crate) fn execute_log_command(
    app: &mut App,
    world: &Option<String>,
    log_input: bool,
    action: &LogAction,
    message_world_idx: usize,
    is_daemon_mode: bool,
) {
    // /restrict FILE disables /log (`/help restrict` level 2 lists it explicitly;
    // verified directly: "LOG: restricted"). Only the actions that actually open a
    // log file are blocked - Status (a read) and Off (never opens anything) are left
    // alone, matching every other restrict guard in this job (report/disable forms
    // stay available; only file-opening ones are refused).
    if matches!(action, LogAction::On | LogAction::File(_))
        && app.tf_engine.restrict_level >= tf::RestrictLevel::File
    {
        app.emit_client_text(message_world_idx, "LOG: restricted", is_daemon_mode);
        return;
    }

    // Bare /log: no selector at all and no explicit action - list every logging world.
    if world.is_none() && matches!(action, LogAction::Status) {
        let logging: Vec<String> = app.worlds.iter()
            .filter(|w| w.settings.log_enabled)
            .map(|w| format!("{}: {}", w.name, w.get_log_path().display()))
            .collect();
        let msg = if logging.is_empty() {
            "No logs are currently open.".to_string()
        } else {
            format!("Currently logging:\n{}", logging.join("\n"))
        };
        app.emit_client_text(message_world_idx, &msg, is_daemon_mode);
        return;
    }

    let target_idx = match world {
        Some(name) if !name.is_empty() => match app.find_world(name) {
            Some(idx) => idx,
            None => {
                app.emit_client_text(message_world_idx, &format!("World '{}' not found.", name), is_daemon_mode);
                return;
            }
        },
        _ => message_world_idx,
    };
    if target_idx >= app.worlds.len() {
        app.emit_client_text(message_world_idx, "Not connected. Use /worlds to connect.", is_daemon_mode);
        return;
    }
    let world_name = app.worlds[target_idx].name.clone();

    match action {
        LogAction::Status => {
            let msg = if app.worlds[target_idx].settings.log_enabled {
                format!("{}: logging to {}", world_name, app.worlds[target_idx].get_log_path().display())
            } else {
                format!("{}: not logging.", world_name)
            };
            app.emit_client_text(message_world_idx, &msg, is_daemon_mode);
        }
        LogAction::On => {
            app.worlds[target_idx].log_custom_path = None;
            app.worlds[target_idx].settings.log_enabled = true;
            let msg = if app.worlds[target_idx].open_log_file() {
                let path = app.worlds[target_idx].get_log_path().display().to_string();
                // TF's LOG hook: logging to a file began.
                app.fire_tf_hook(Some(target_idx), tf::TfHookEvent::Log, &path, is_daemon_mode);
                format!("Logging {} to {}.", world_name, path)
            } else {
                app.worlds[target_idx].settings.log_enabled = false;
                "Failed to open log file.".to_string()
            };
            app.emit_client_text(message_world_idx, &msg, is_daemon_mode);
            if log_input {
                app.settings.log_input_enabled = true;
            }
        }
        LogAction::File(path) => {
            let expanded = expand_tilde_path(path);
            app.worlds[target_idx].log_custom_path = Some(std::path::PathBuf::from(&expanded));
            app.worlds[target_idx].settings.log_enabled = true;
            let msg = if app.worlds[target_idx].open_log_file() {
                app.fire_tf_hook(Some(target_idx), tf::TfHookEvent::Log, &expanded, is_daemon_mode);
                format!("Logging {} to {}.", world_name, expanded)
            } else {
                app.worlds[target_idx].log_custom_path = None;
                app.worlds[target_idx].settings.log_enabled = false;
                format!("Cannot open '{}' for logging.", expanded)
            };
            app.emit_client_text(message_world_idx, &msg, is_daemon_mode);
            if log_input {
                app.settings.log_input_enabled = true;
            }
        }
        LogAction::Off => {
            app.worlds[target_idx].settings.log_enabled = false;
            app.worlds[target_idx].close_log_file();
            app.worlds[target_idx].log_custom_path = None;
            app.emit_client_text(message_world_idx, &format!("Stopped logging {}.", world_name), is_daemon_mode);
            if log_input {
                app.settings.log_input_enabled = false;
            }
        }
    }
}

/// Everything `/chat` needs to know about one chat session, whoever owns it (a
/// single-user world or a multiuser user's connection).
pub(crate) struct ChatCmdCtx<'a> {
    pub kind: crate::chat::ChatKind,
    pub connected: bool,
    pub dir: Option<std::sync::Arc<std::sync::RwLock<crate::chat::directory::ChatDirectory>>>,
    pub target: Option<&'a crate::chat::directory::ChatTarget>,
    pub command_tx: Option<&'a mpsc::Sender<WriteCommand>>,
    /// The world's Send To and Show Only settings (for `status`).
    pub send_to: String,
    pub filter: String,
}

/// Run a `/chat` subcommand. Returns the text to show, and - for `to ... -d` - the new
/// Send To value the caller should save. Pure apart from the in-band `command_tx`
/// sends, so every command path shares it.
pub(crate) fn run_chat_subcommand(ctx: &ChatCmdCtx, args: &str) -> (String, Option<String>) {
    let kind = ctx.kind;
    let mut words = args.split_whitespace();
    let sub = words.next().unwrap_or("status").to_lowercase();
    let rest: Vec<&str> = words.collect();
    if sub == "help" {
        return match tf::parser::chat_help() {
            tf::TfCommandResult::Success(Some(text)) => (text, None),
            _ => (String::new(), None),
        };
    }
    let live = ctx.connected && ctx.dir.is_some();
    if matches!(sub.as_str(), "channels" | "list" | "users" | "to" | "msg") && !live {
        return (format!("Not connected to {} - connect first (the channel list comes from the live session).", kind.name()), None);
    }
    match sub.as_str() {
        "status" => {
            let mut lines = Vec::new();
            match (&ctx.dir, ctx.connected) {
                (Some(d), true) => {
                    let d = d.read().unwrap();
                    lines.push(format!(
                        "{} {} - connected as {}, {} channels.",
                        kind.name(),
                        d.server.as_ref().map(|x| x.1.as_str()).unwrap_or("?"),
                        d.bot_name,
                        d.sorted_channels().len()
                    ));
                }
                (Some(_), false) => lines.push(format!("{}: connecting...", kind.name())),
                _ => lines.push(format!("{}: not connected.", kind.name())),
            }
            let target = ctx.target.map(|t| t.label.clone()).unwrap_or_else(|| "(none)".to_string());
            lines.push(format!("Sending to: {}   Default (Send To): {}", target, if ctx.send_to.is_empty() { "(none)" } else { &ctx.send_to }));
            lines.push(format!("Showing: {}", if ctx.filter.trim().is_empty() { "all channels".to_string() } else { ctx.filter.clone() }));
            lines.push("Commands: /chat channels | users | to <#channel|@user|-> [-d] | msg <target> <text> | help".to_string());
            (lines.join("\n"), None)
        }
        "channels" | "list" => {
            let filter = rest.join(" ").to_lowercase();
            let current = ctx.target.and_then(|t| t.channel_id.clone());
            let d = ctx.dir.as_ref().unwrap().read().unwrap();
            let mut lines = Vec::new();
            let mut last_cat: Option<String> = None;
            for c in d.sorted_channels() {
                if !filter.is_empty() && !c.name.to_lowercase().contains(filter.trim_start_matches('#')) {
                    continue;
                }
                let cat = d.category_name(c);
                if cat != last_cat {
                    if let Some(n) = &cat {
                        lines.push(format!("{}:", n));
                    }
                    last_cat = cat;
                }
                let mark = if current.as_deref() == Some(c.id.as_str()) { "*" } else { " " };
                let note = if c.can_send == Some(false) { " (bot not in channel - /invite it)" } else { "" };
                lines.push(format!(" {} #{}{}", mark, c.name, note));
            }
            if lines.is_empty() {
                lines.push("No channels match.".to_string());
            } else {
                lines.push("(* = where typing goes; change with /chat to <name>)".to_string());
            }
            (lines.join("\n"), None)
        }
        "users" => {
            let filter = rest.join(" ").to_lowercase();
            let d = ctx.dir.as_ref().unwrap().read().unwrap();
            let mut users: Vec<String> = d
                .users
                .values()
                .filter(|u| u.id != d.bot_id)
                .filter(|u| filter.is_empty() || u.username.to_lowercase().contains(&filter) || u.display.to_lowercase().contains(&filter))
                .map(|u| if u.display.is_empty() || u.display == u.username { format!("  @{}", u.username) } else { format!("  @{} ({})", u.username, u.display) })
                .collect();
            users.sort();
            if users.is_empty() {
                ("Nobody seen yet - names are learned as people post (DM with /chat to @name).".to_string(), None)
            } else {
                (format!("People seen since connecting:\n{}", users.join("\n")), None)
            }
        }
        "to" => {
            let save = rest.contains(&"-d");
            let spec: String = rest.iter().filter(|w| **w != "-d").copied().collect::<Vec<_>>().join(" ");
            if spec.is_empty() {
                return ("Usage: /chat to <#channel|@user|-> [-d]   (- = where the last message came from; -d also saves it as the default)".to_string(), None);
            }
            let resolved = ctx.dir.as_ref().unwrap().read().unwrap().resolve_target(&spec);
            match resolved {
                Ok(t) => {
                    if let Some(tx) = ctx.command_tx {
                        let _ = tx.try_send(WriteCommand::Chat(crate::chat::ChatOp::SetTarget(t.clone())));
                    }
                    if save {
                        let value = match (&t.channel_id, &t.user_id) {
                            (_, Some(uid)) => format!("{} ({})", t.label, uid),
                            (Some(cid), None) => format!("{} ({})", t.label, cid),
                            _ => t.label.clone(),
                        };
                        (format!("Now sending to {} (saved as this world's default).", t.label), Some(value))
                    } else {
                        (format!("Now sending to {}.", t.label), None)
                    }
                }
                Err(e) => (e, None),
            }
        }
        "msg" => {
            if rest.len() < 2 {
                return ("Usage: /chat msg <#channel|@user> <text>".to_string(), None);
            }
            let resolved = ctx.dir.as_ref().unwrap().read().unwrap().resolve_target(rest[0]);
            match resolved {
                Ok(t) => {
                    if let Some(tx) = ctx.command_tx {
                        let _ = tx.try_send(WriteCommand::Chat(crate::chat::ChatOp::SendTo(t, rest[1..].join(" "))));
                    }
                    (String::new(), None)
                }
                Err(e) => (e, None),
            }
        }
        other => (format!("Unknown /chat subcommand '{}'. Try /chat help.", other), None),
    }
}

/// Split a Send To / Show Only pair out of a world's settings for `kind`.
pub(crate) fn chat_send_to_and_filter(s: &crate::WorldSettings, kind: crate::chat::ChatKind) -> (String, String) {
    match kind {
        crate::chat::ChatKind::Discord => (s.discord_channel.clone(), s.discord_channels.clone()),
        crate::chat::ChatKind::Slack => (s.slack_channel.clone(), s.slack_channels.clone()),
    }
}

/// Save a new Send To (`/chat to ... -d`).
pub(crate) fn set_chat_send_to(app: &mut App, idx: usize, kind: crate::chat::ChatKind, value: String) {
    match kind {
        crate::chat::ChatKind::Discord => app.worlds[idx].settings.discord_channel = value,
        crate::chat::ChatKind::Slack => app.worlds[idx].settings.slack_channel = value,
    }
    let _ = persistence::save_settings(app);
}

/// Execute `/chat` (aliases `/discord`, `/slack`) for a single-user world - shared by
/// the console, master WS and `-D` command paths, same pattern as
/// `execute_disconnect_command`. Everything is synchronous: names resolve against the
/// session's `ChatDirectory` cache, and target changes ride the world's `command_tx`
/// in-band (`WriteCommand::Chat`). Multiuser calls `run_chat_subcommand` directly.
/// `/chat`'s usage line, said with a word it doesn't take (`util::bad_argument`).
pub(crate) const CHAT_USAGE: &str = "Usage: /chat [-w<world>] [status | channels | users | to <target> [-d] | msg <target> <text> | help]";

/// `/chat`'s subcommand and its words (after any `-w<world>`), when `status` or `help` is
/// given more: the usage line naming the word. An unknown subcommand is
/// `run_chat_subcommand`'s to answer.
pub(crate) fn chat_args_problem(args: &[&str]) -> Option<String> {
    let sub = args.first()?.to_ascii_lowercase();
    match sub.as_str() {
        "status" | "help" => args.get(1).map(|extra| crate::util::bad_argument(CHAT_USAGE, extra)),
        _ => None,
    }
}

pub(crate) fn execute_chat_command(app: &mut App, world: &Option<String>, args: &str, message_world_idx: usize, is_daemon_mode: bool) {
    let idx = match world {
        Some(name) => match app.worlds.iter().position(|w| w.name.eq_ignore_ascii_case(name)) {
            Some(i) => i,
            None => {
                app.emit_client_text(message_world_idx, &format!("World '{}' not found.", name), is_daemon_mode);
                return;
            }
        },
        None => message_world_idx,
    };
    if idx >= app.worlds.len() {
        return;
    }
    let Some(kind) = crate::chat::ChatKind::from_world_type(&app.worlds[idx].settings.world_type) else {
        app.emit_client_text(idx, "/chat works on Slack and Discord worlds; this is a MUD world.", is_daemon_mode);
        return;
    };
    let (send_to, filter) = chat_send_to_and_filter(&app.worlds[idx].settings, kind);
    let (text, save) = {
        let w = &app.worlds[idx];
        let ctx = ChatCmdCtx {
            kind,
            connected: w.connected,
            dir: w.chat.as_ref().map(|h| h.dir.clone()),
            target: w.chat_target.as_ref(),
            command_tx: w.command_tx.as_ref(),
            send_to,
            filter,
        };
        run_chat_subcommand(&ctx, args)
    };
    if let Some(value) = save {
        set_chat_send_to(app, idx, kind, value);
    }
    if !text.is_empty() {
        app.emit_client_text(idx, &text, is_daemon_mode);
    }
}

/// Execute a resolved `Command::Disconnect` - shared by console (this file's own
/// `Command::Disconnect` arm), `--multiuser`/`-D` (daemon.rs) and master WS
/// (main.rs), same reasoning as `execute_send_command`/`execute_log_command`
/// above: this one action (kill proxy, clear connection state, tell the user)
/// used to be hand-rolled identically in all three places, which is exactly
/// how the plan's own `-ALL`/named-world work would have drifted a third time.
///
/// `world`: `None` disconnects `message_world_idx` itself (the console's
/// current world, or a WS/daemon client's own world); `Some("-ALL")` (case-
/// insensitive, real TF's own spelling) disconnects every connected world;
/// `Some(name)` disconnects one named world regardless of which world is
/// "current" for the caller. Real TF's own `/dc` never fires the DISCONNECT
/// hook (`/help dc`) - unchanged here, this only ever clears connection state.
pub(crate) fn execute_disconnect_command(
    app: &mut App,
    world: &Option<String>,
    message_world_idx: usize,
    is_daemon_mode: bool,
) {
    let targets: Vec<usize> = match world {
        None => vec![message_world_idx],
        Some(w) if w.eq_ignore_ascii_case("-all") => {
            (0..app.worlds.len()).filter(|&i| app.worlds[i].connected).collect()
        }
        Some(name) => match app.find_world(name) {
            Some(idx) => vec![idx],
            None => {
                app.emit_client_text(message_world_idx, &format!("World '{}' not found.", name), is_daemon_mode);
                return;
            }
        },
    };

    if targets.is_empty() {
        app.emit_client_text(message_world_idx, "Not connected.", is_daemon_mode);
        return;
    }

    for idx in targets {
        if app.worlds[idx].connected {
            disconnect_world(app, idx, is_daemon_mode);
        } else {
            app.emit_client_text(idx, "Not connected.", is_daemon_mode);
        }
    }
}

/// Close world `idx`'s connection because the user asked to (`/dc`, a client's Disconnect).
/// The socket really closes: its writer is told to shut down, which also stops its reader
/// (`telnet_reader::spawn_telnet_reader`) - dropping only our sender left both running, so
/// the server's text kept arriving and showing in a world marked disconnected. The
/// connection id moves on first, so anything that reader still reports is stale.
pub(crate) fn disconnect_world(app: &mut App, idx: usize, is_daemon_mode: bool) {
    let world = &mut app.worlds[idx];
    // A shell world ends by dropping its session (clear_connection_state does that: SIGHUP
    // + reap on the session's wrapper thread, and the screen freezes). The stale Exited
    // event the wrapper later sends is ignored on the bumped connection_id.
    let had_prompt = !world.prompt.is_empty();
    if world.shell.is_some() {
        world.clear_connection_state(true, true);
        app.tell_prompt_gone(idx, had_prompt);
        app.ws_broadcast(WsMessage::WorldDisconnected { world_index: idx });
        return;
    }
    if world.chat.is_none() {
        if let Some(tx) = &world.command_tx {
            let _ = tx.try_send(WriteCommand::Shutdown);
        }
    }
    world.connection_id += 1;
    #[cfg(unix)]
    if let Some(proxy_pid) = world.proxy_pid {
        unsafe { libc::kill(proxy_pid as libc::pid_t, libc::SIGTERM); }
    }
    #[cfg(windows)]
    if let Some(proxy_pid) = world.proxy_pid {
        kill_proxy_process(proxy_pid);
    }
    world.clear_connection_state(true, true);
    app.tell_prompt_gone(idx, had_prompt);
    app.emit_client_text(idx, "Disconnected.", is_daemon_mode);
    app.ws_broadcast(WsMessage::WorldDisconnected { world_index: idx });
}

/// Shared `/mssp` body (plan Job 12 / 4.2): show the current world's MSSP
/// (option 70) server status. Modeled on `execute_disconnect_command` above:
/// one function, called identically from the console (`handle_command`), the
/// single-user WS/GUI path (`App::handle_ws_send_command_impl`), and
/// multiuser (`daemon.rs`'s `SendCommand` handler) via `emit_client_text`/
/// `emit_client_lines`, rather than three hand-duplicated copies of the
/// formatting (the older pattern `Command::BanList` still uses in two of
/// those three places). Read-only: MSSP is server -> client only, so unlike
/// `execute_msdp_command` there's nothing to refuse - an empty
/// `World::mssp_data` (never negotiated, or negotiated but the server sent
/// nothing yet) just says so.
pub(crate) fn execute_mssp_command(app: &mut App, world_idx: usize, is_daemon_mode: bool) {
    if world_idx >= app.worlds.len() {
        return;
    }
    let pairs = app.worlds[world_idx].protocol.mssp_data.clone();
    let lines = mssp_lines(&pairs);
    if pairs.is_empty() {
        app.emit_client_text(world_idx, &lines[0], is_daemon_mode);
    } else {
        app.emit_client_lines(world_idx, &lines, is_daemon_mode);
    }
}

/// `/mssp`'s text for a connection's MSSP `pairs`: the table, or the one line saying
/// there is none. One formatter for the single-user paths (the `World`'s data) and
/// multiuser (the user's own connection's, `daemon::multiuser_typed_line`).
pub(crate) fn mssp_lines(pairs: &[(String, String)]) -> Vec<String> {
    if pairs.is_empty() {
        return vec!["No MSSP data for this world (not negotiated yet, or the server sent none).".to_string()];
    }
    let mut lines = Vec::with_capacity(pairs.len() + 2);
    lines.push("MSSP Server Status:".to_string());
    lines.push("\u{2500}".repeat(50));
    for (name, value) in pairs {
        let name = stats::sanitize_and_cap(name, stats::MAX_STAT_FIELD_WIDTH);
        let value = stats::sanitize_and_cap(value, stats::MAX_STAT_FIELD_WIDTH);
        lines.push(format!("{:<24} {}", name, value));
    }
    lines
}

/// Shared `/stats` body (mud-status-display.md Job 4; plan revision — D3 originally
/// called for a popup here, but that's strictly more surface than needed: this is
/// modeled directly on `execute_mssp_command` above instead, one function called
/// identically from the console, the single-user WS/GUI path, and multiuser via
/// `emit_client_text`/`emit_client_lines`, which already reaches every interface
/// (console, web, GUI, SSH remote console, Android) through the existing typed-command
/// routing with no per-interface rendering to add). Shows the FULL set
/// `WorldStats::entries()` has — unlike the console status line (`rendering.rs`),
/// which drops entries it has no room for, this never does (plan Job 4: "`/stats`
/// always shows the full set").
///
/// Every key and value here is MUD-supplied text (`Char.*` GMCP or MSDP), so each one
/// is run through `stats::sanitize_and_cap` before being placed in a line — the same
/// security requirement as the console status line, applied here too rather than only
/// in the row-accounting-sensitive path. Read-only, same as `/mssp`: this is a status
/// display derived from data the MUD already sent, not something to negotiate here.
pub(crate) fn execute_stats_command(app: &mut App, world_idx: usize, show: Option<bool>, is_daemon_mode: bool) {
    if world_idx >= app.worlds.len() {
        return;
    }
    // `/stats show|hide`: the world's own Status Panel switch.
    if let Some(on) = show {
        let line = app.set_world_status_panel(world_idx, on);
        app.emit_client_text(world_idx, &line, is_daemon_mode);
        return;
    }
    let entries = app.worlds[world_idx].current_stat_entries();
    let lines = stats_lines(&entries);
    if entries.is_empty() {
        app.emit_client_text(world_idx, &lines[0], is_daemon_mode);
    } else {
        app.emit_client_lines(world_idx, &lines, is_daemon_mode);
    }
}

/// `/stats`'s text for a connection's status `entries`: the table, or the one line saying
/// there is none (see `mssp_lines`).
pub(crate) fn stats_lines(entries: &[stats::StatEntry]) -> Vec<String> {
    if entries.is_empty() {
        return vec!["No status data for this world (no GMCP Char.* or MSDP data received yet).".to_string()];
    }
    let mut lines = Vec::with_capacity(entries.len() + 2);
    lines.push("Status Display:".to_string());
    lines.push("\u{2500}".repeat(50));
    for entry in entries {
        let key = stats::sanitize_and_cap(&entry.key, stats::MAX_STAT_FIELD_WIDTH);
        let value = match &entry.value {
            stats::StatValue::Plain(v) => stats::sanitize_and_cap(v, stats::MAX_STAT_FIELD_WIDTH),
            stats::StatValue::Gauge { current, maximum } => format!(
                "{}/{}",
                stats::sanitize_and_cap(current, stats::MAX_STAT_FIELD_WIDTH),
                stats::sanitize_and_cap(maximum, stats::MAX_STAT_FIELD_WIDTH),
            ),
        };
        lines.push(format!("{:<24} {}", key, value));
    }
    lines
}

/// Shared `/msdp <verb> [target]` body (plan Job 12 / 4.3): send an outbound
/// MSDP (option 69) command - `LIST`/`REPORT`/`UNREPORT`/`SEND` - through the
/// same wire path `App` already uses for a remote client's
/// `WsMessage::SendMsdp` (`world.command_tx` + a `telnet::build_msdp_*`
/// builder + `WriteCommand::Raw`; see the `WsMessage::SendMsdp` handlers in
/// main.rs/daemon.rs) rather than a new one - the design commitment that
/// only `TelnetSession` may emit option negotiation (WILL/WONT/DO/DONT) does
/// not restrict who may send a subnegotiation, and this is exactly the
/// existing subnegotiation-sending path.
///
/// A `target` sends the standard two-part `MSDP_VAR <verb> MSDP_VAL <target>`
/// form (`build_msdp_set`); a bare verb (`/msdp LIST` with nothing after it)
/// sends just `MSDP_VAR <verb>` (`build_msdp_request` - the builder that
/// existed but was never called before this job).
///
/// Refuses, with a message rather than silently, when MSDP was never
/// negotiated on this connection (`World::msdp_enabled`, set by
/// `App::handle_telnet_event` on a real `OptionEnabled(MSDP)`) - writing
/// these bytes into a connection that never agreed to MSDP is not "sending
/// nothing," it's sending noise the far end has no reason to expect.
pub(crate) fn execute_msdp_command(
    app: &mut App,
    world_idx: usize,
    verb: &str,
    target: Option<&str>,
    is_daemon_mode: bool,
) {
    if world_idx >= app.worlds.len() {
        return;
    }
    if !app.worlds[world_idx].protocol.msdp_enabled {
        app.emit_client_text(
            world_idx,
            "MSDP has not been negotiated on this connection - nothing sent.",
            is_daemon_mode,
        );
        return;
    }
    let tx = match app.worlds[world_idx].command_tx.clone() {
        Some(tx) => tx,
        None => {
            app.emit_client_text(world_idx, "Not connected.", is_daemon_mode);
            return;
        }
    };
    let (msg, shown) = match target {
        Some(t) => (telnet::build_msdp_set(verb, t), format!("Sent MSDP {} {}", verb, t)),
        None => (telnet::build_msdp_request(verb), format!("Sent MSDP {}", verb)),
    };
    let _ = tx.try_send(WriteCommand::Raw(msg));
    app.emit_client_text(world_idx, &shown, is_daemon_mode);
}

/// Shared body for `WsMessage::SendGmcp` (plan Job 13, Phase 4 / 4.4): a GUI/
/// web client sending one outbound GMCP package + JSON payload directly,
/// distinct from the `/msdp` console command above. Modeled on
/// `execute_disconnect_command`/`execute_mssp_command`/`execute_msdp_command`:
/// this one function replaces three near-identical copies (main.rs's
/// `App::handle_ws_client_msg` and daemon.rs's `handle_daemon_ws_message_impl`
/// and `handle_multiuser_ws_message`), which is exactly the drift Job 12's
/// handover named this for. Unlike `execute_msdp_command` this has no
/// `msdp_enabled` refusal check: none of the three copies it replaces had
/// one, and adding one would be a behavior change this consolidation job
/// isn't the place to make silently.
pub(crate) fn execute_send_gmcp(app: &mut App, world_index: usize, package: &str, data: &str) {
    if world_index < app.worlds.len() {
        if let Some(ref tx) = app.worlds[world_index].command_tx {
            let msg = telnet::build_gmcp_message(package, data);
            let _ = tx.try_send(WriteCommand::Raw(msg));
        }
    }
}

/// Shared body for `WsMessage::SendMsdp` (plan Job 13, Phase 4 / 4.4) - the
/// WS-message counterpart of `execute_send_gmcp` above, same reasoning.
pub(crate) fn execute_send_msdp(app: &mut App, world_index: usize, variable: &str, value: &str) {
    if world_index < app.worlds.len() {
        if let Some(ref tx) = app.worlds[world_index].command_tx {
            let msg = telnet::build_msdp_set(variable, value);
            let _ = tx.try_send(WriteCommand::Raw(msg));
        }
    }
}

/// Shared `/addworld` create-or-update body: finds `name` (case-insensitive) or
/// creates it, then applies the given settings. Returns `(world_idx, existed)`.
///
/// This used to be duplicated near-verbatim across commands.rs, daemon.rs and
/// main.rs's `handle_ws_send_command` - and had actually drifted: only the
/// daemon.rs copy remembered to wire `scrollback_tx` on a freshly-created
/// world (matching `App::find_or_create_world`), so a world added via console
/// or WS `/addworld` never archived a single line to scrollback.db. This is
/// the one copy now; it fixes that gap for every caller at once.
fn add_or_update_world(
    app: &mut App,
    name: &str,
    host: Option<String>,
    port: Option<String>,
    user: Option<String>,
    password: Option<String>,
    use_ssl: bool,
) -> Result<(usize, bool), String> {
    if app.reserved_world_name(name) {
        return Err(format!("Error: {} is the Activity world's name", crate::util::ACTIVITY_WORLD_NAME));
    }
    let existing_idx = app.worlds.iter().position(|w| w.name.eq_ignore_ascii_case(name));
    let world_idx = if let Some(idx) = existing_idx {
        idx
    } else {
        // One word (util::world_name_problem): not empty, no whitespace, no leading "(".
        if let Some(problem) = crate::util::world_name_problem(name) {
            return Err(format!("Error: {problem}"));
        }
        let mut new_world = World::new(name);
        new_world.scrollback_tx = app.scrollback.as_ref().map(|db| db.sender());
        app.worlds.push(new_world);
        app.worlds.len() - 1
    };

    if let Some(h) = host { app.worlds[world_idx].settings.hostname = h; }
    if let Some(p) = port { app.worlds[world_idx].settings.port = p; }
    if let Some(u) = user { app.worlds[world_idx].settings.user = u; }
    if let Some(p) = password { app.worlds[world_idx].settings.password = p; }
    // -x turns SSL on; nothing here turns it off (the world editor does).
    if use_ssl {
        app.worlds[world_idx].settings.use_ssl = true;
    }

    Ok((world_idx, existing_idx.is_some()))
}

/// Define or update a world from `/addworld` or `addworld()` (`tf::PendingWorldOp`). Only
/// the fields given change, and when they already hold what was given nothing happens at
/// all - no message, no save - so a .tfrc's `/addworld` lines can run on every start.
/// `-T<type>` also picks the login TF's library gives that type, and, for a MUD world,
/// whether it needs prompts inferred from silence (TF's `lp`).
pub(crate) fn apply_world_definition(
    app: &mut App,
    op: tf::PendingWorldOp,
    message_world_idx: usize,
    is_daemon_mode: bool,
) {
    // /restrict WORLD disables /addworld (`/help restrict` level 3; verified directly:
    // "addworld: restricted", lower-case unlike SH/LOAD/SAVE/LCD/LOG above - matches
    // real tf's own inconsistent capitalization here).
    if app.tf_engine.restrict_level >= tf::RestrictLevel::World {
        app.emit_client_text(message_world_idx, "addworld: restricted", is_daemon_mode);
        return;
    }
    // The DEFAULT world: the character, password and macro file of every world that has
    // none of its own (`TfEngine::default_world_character`; saved in settings.dat's
    // [world_default]).
    if op.name.eq_ignore_ascii_case("default") {
        let engine = &mut app.tf_engine;
        let mut changed = false;
        for (slot, value) in [
            (&mut engine.default_world_character, op.user),
            (&mut engine.default_world_password, op.password),
            (&mut engine.default_world_file, op.file),
        ] {
            if value.is_some() && *slot != value {
                *slot = value;
                changed = true;
            }
        }
        if changed {
            let _ = persistence::save_settings(app);
            if !op.quiet {
                app.emit_client_text(message_world_idx, "Updated world 'DEFAULT'.", is_daemon_mode);
            }
        }
        return;
    }
    let (idx, added) = match app.find_world_index(&op.name) {
        Some(idx) => (idx, false),
        None => {
            // TF: a new world's name may not begin with "(" (a temporary world's); Clay's
            // is one word too (util::world_name_problem, any whitespace).
            if crate::util::world_name_problem(&op.name).is_some() {
                app.emit_client_text(message_world_idx, &format!("addworld: illegal world name: {}", op.name), is_daemon_mode);
                return;
            }
            let mut world = World::new(&op.name);
            world.scrollback_tx = app.scrollback.as_ref().map(|db| db.sender());
            app.worlds.push(world);
            (app.worlds.len() - 1, true)
        }
    };
    let mut changed = added;
    {
        let settings = &mut app.worlds[idx].settings;
        for (field, value) in [
            (&mut settings.hostname, op.host),
            (&mut settings.port, op.port),
            (&mut settings.user, op.user),
            (&mut settings.password, op.password),
        ] {
            if let Some(value) = value {
                if *field != value {
                    *field = value;
                    changed = true;
                }
            }
        }
        // No /addworld form turns SSL off (TF keeps "x"); the world editor does.
        if op.use_ssl && !settings.use_ssl {
            settings.use_ssl = true;
            changed = true;
        }
        if let Some(tf_type) = op.tf_type {
            if settings.tf_type != tf_type {
                settings.auto_connect_type = AutoConnectType::for_tf_type(&tf_type);
                if settings.world_type.is_mud() {
                    if let Some(lp) = tf_type_wants_lp(&tf_type) {
                        settings.world_type = if lp { WorldType::MudTimedPrompt } else { WorldType::Mud };
                    }
                }
                settings.tf_type = tf_type;
                changed = true;
            }
        }
    }
    if let Some(file) = op.file {
        let key = app.worlds[idx].name.to_lowercase();
        if app.tf_engine.world_files.get(&key) != Some(&file) {
            app.tf_engine.world_files.insert(key, file);
            changed = true;
        }
    }
    if !changed {
        return;
    }
    let _ = persistence::save_settings(app);
    // Triggers and hooks match -T against the engine's copy of the worlds.
    app.sync_tf_world_info();
    if added {
        app.broadcast_world_added(idx);
    } else {
        app.broadcast_world_settings(idx);
    }
    if !op.quiet {
        let settings = &app.worlds[idx].settings;
        let host_info = if !settings.hostname.is_empty() {
            format!(" ({}:{}{})", settings.hostname, settings.port, if settings.use_ssl { " SSL" } else { "" })
        } else {
            " (connectionless)".to_string()
        };
        let action = if added { "Added" } else { "Updated" };
        let text = format!("{} world '{}'{}.", action, app.worlds[idx].name, host_info);
        app.emit_client_text(message_world_idx, &text, is_daemon_mode);
    }
}

/// Add the worlds of a muddler config file that Clay doesn't have (`/load ~/.muddler`,
/// `crate::muddler`; user request 2026-11-24). A world already defined under the name,
/// case ignored, is kept exactly as it is; a new one gets the file's settings. One save
/// for the lot, and every interface is told of each world.
pub(crate) fn import_muddler_worlds(
    app: &mut App,
    source: &str,
    entries: &[crate::muddler::Entry],
    quiet: bool,
    message_world_idx: usize,
    is_daemon_mode: bool,
) {
    // Defining worlds is what /restrict WORLD takes away, by whatever command.
    if app.tf_engine.restrict_level >= tf::RestrictLevel::World {
        app.emit_client_text(message_world_idx, "addworld: restricted", is_daemon_mode);
        return;
    }
    let mut added: Vec<usize> = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    for entry in entries {
        // No address: not a world (muddler's own "muddler" entry). No name: a temporary one.
        if entry.host().is_empty() {
            continue;
        }
        let Some(name) = entry.world_name() else { continue };
        // Clay's names are one word; muddler's may hold spaces, as Clay's own once did.
        let name = if name.chars().any(char::is_whitespace) { crate::util::one_word_world_name(&name) } else { name };
        let problem = if name.chars().any(char::is_control) {
            Some("a control character in the name".to_string())
        } else {
            app.world_name_refusal(&name)
        };
        if let Some(problem) = problem {
            let shown: String = name.chars().filter(|c| !c.is_control()).collect();
            refused.push(format!("{shown} ({problem})"));
            continue;
        }
        if let Some(idx) = app.find_world_index(&name) {
            // Clay's own world stays as it is. One this file added a moment ago (two of
            // its names made the same word) is no news.
            if !added.contains(&idx) {
                kept.push(app.worlds[idx].name.clone());
            }
            continue;
        }
        let mut world = World::new(&name);
        world.scrollback_tx = app.scrollback.as_ref().map(|db| db.sender());
        entry.apply_to(&mut world.settings);
        app.worlds.push(world);
        added.push(app.worlds.len() - 1);
    }
    if !added.is_empty() {
        let _ = persistence::save_settings(app);
        // Triggers and hooks match -T against the engine's copy of the worlds.
        app.sync_tf_world_info();
        for &idx in &added {
            app.broadcast_world_added(idx);
        }
    }
    let mut report: Vec<String> = Vec::new();
    if !added.is_empty() {
        let names: Vec<&str> = added.iter().map(|&idx| app.worlds[idx].name.as_str()).collect();
        let worlds = if names.len() == 1 { "world" } else { "worlds" };
        report.push(format!("% Added {} {}: {}", names.len(), worlds, names.join(", ")));
    }
    // A quiet load says only what it changed or couldn't do.
    if !kept.is_empty() && !quiet {
        report.push(format!("% Already defined, kept: {}", kept.join(", ")));
    }
    if !refused.is_empty() {
        report.push(format!("% Not imported: {}", refused.join(", ")));
    }
    if report.is_empty() && !quiet {
        report.push(format!("% No worlds in {}.", source));
    }
    for line in &report {
        app.emit_client_text(message_world_idx, line, is_daemon_mode);
    }
}

/// Whether TF's library turns `lp` (prompts without a newline) on for a world of this
/// type: on for lp, diku, aber and telnet, off for lpp and tiny; None leaves it alone.
fn tf_type_wants_lp(tf_type: &str) -> Option<bool> {
    match tf_type.split('.').next().unwrap_or("").to_lowercase().as_str() {
        "lp" | "diku" | "aber" | "telnet" => Some(true),
        "lpp" | "tiny" => Some(false),
        _ => None,
    }
}

/// Execute a resolved `Command::RemoveWorld` (`/unworld <name>...`) - shared
/// by console, daemon.rs and main.rs's `handle_ws_send_command`, exactly
/// like `execute_add_world_command` above (see that function's own doc
/// comment for why this consolidation exists, and `Command::RemoveWorld`'s
/// for why /unworld needs a native `Command` at all). Each name is looked
/// up fresh (never by a pre-computed index) since removing one shifts every
/// later world's index - `/help unworld`: "For each <name> given, /unworld
/// removes the definition of the world with that name", processed
/// independently, matching /kill and /undef's own per-item diagnostics
/// (`TfEngine::format_diag`, finding 25's convention). Silent on success.
/// Clay never removes its last remaining world (`App::delete_world`'s own
/// rule, a Clay-only UX guard with no TF equivalent) - that case gets its
/// own diagnostic rather than being silently skipped.
pub(crate) fn execute_remove_world_command(
    app: &mut App,
    names: &[String],
    message_world_idx: usize,
    is_daemon_mode: bool,
) {
    let mut messages = Vec::new();
    for name in names {
        match app.worlds.iter().position(|w| w.name.eq_ignore_ascii_case(name)) {
            Some(idx) if app.worlds.len() > 1 => {
                app.delete_world(idx);
            }
            Some(_) => {
                messages.push(app.tf_engine.format_diag(&format!(
                    "UNWORLD: Cannot remove '{}' (at least one world must remain).", name
                )));
            }
            None => {
                messages.push(app.tf_engine.format_diag(&format!("UNWORLD: No world {}", name)));
            }
        }
    }
    if !messages.is_empty() {
        app.emit_client_text(message_world_idx, &messages.join("\n"), is_daemon_mode);
    }
}

/// Create-or-update the temporary world for `/world <host> <port>`'s host+port
/// form (`Command::WorldConnectHostPort`, see `parse_world_command`) and
/// return the follow-up `/worlds ...` command string each dispatch site
/// should re-run through its own command pipeline, reusing the existing
/// WorldSwitch/WorldConnectNoLogin/WorldConnectBackground handling instead of
/// a fourth copy of "switch and connect if needed". The three call sites'
/// re-dispatch mechanisms differ too much to share (an async `Box::pin`
/// recursion in commands.rs/daemon.rs vs. a plain sync self-call in main.rs's
/// `handle_ws_send_command`), so this stops short of doing that part itself.
pub(crate) fn prepare_world_connect_host_port(
    app: &mut App,
    host: &str,
    port: &str,
    use_ssl: bool,
    no_login: bool,
    background: bool,
) -> Result<String, String> {
    // /restrict WORLD disables the "/world <host> <port>" arbitrary-connection form
    // (`/help restrict` level 3; verified directly against real tf: "CONNECT: arbitrary
    // connections restricted", same message real tf's own `/connect <host> <port>`
    // uses - Clay's remote-console attach (`/server`) is unrelated to this raw-socket
    // concept, so only this host/port form is guarded here).
    if app.tf_engine.restrict_level >= tf::RestrictLevel::World {
        return Err("CONNECT: arbitrary connections restricted".to_string());
    }
    let name = format!("{}:{}", host, port);
    add_or_update_world(app, &name, Some(host.to_string()), Some(port.to_string()), None, None, use_ssl)?;
    Ok(if background {
        format!("/worlds -b {}", name)
    } else if no_login {
        format!("/worlds -l {}", name)
    } else {
        format!("/worlds {}", name)
    })
}

/// The world `/shell` (and a bare `/sh`) goes to.
pub(crate) const SHELL_WORLD_NAME: &str = "shell";

/// `/shell`, and a bare TF `/sh` (user request 2026-11-17): make the world named "shell"
/// when there is none - a Shell world with no Command, so it runs the login shell - and
/// return the `/worlds <name>` command each dispatch site re-runs through its own
/// pipeline, as `prepare_world_connect_host_port` does: that switches to the world and
/// starts its shell unless it is running, the same in every interface and both handlers.
/// A world named "shell" that isn't a Shell world is left alone, and a build without
/// shell worlds makes none.
pub(crate) fn prepare_shell_world(app: &mut App, args: &str) -> Result<String, String> {
    if !args.trim().is_empty() {
        return Err("Usage: /shell  (go to the shell world; /sh <command> runs a command)".to_string());
    }
    if let Some(idx) = app.worlds.iter().position(|w| w.name.eq_ignore_ascii_case(SHELL_WORLD_NAME)) {
        let world = &app.worlds[idx];
        if world.settings.world_type != WorldType::Shell {
            return Err(format!("World '{}' isn't a shell world, so /shell leaves it alone.", world.name));
        }
        return Ok(format!("/worlds {}", world.name));
    }
    // No world named shell: a hidden shell world (World::is_hidden) is /sh's - one renamed,
    // say - before a new one is made.
    if let Some(world) = app.worlds.iter().find(|w| w.is_hidden()) {
        return Ok(format!("/worlds {}", world.name));
    }
    #[cfg(not(feature = "shell-worlds"))]
    {
        Err(crate::shell::NOT_IN_THIS_BUILD.to_string())
    }
    #[cfg(feature = "shell-worlds")]
    {
        let mut world = World::new(SHELL_WORLD_NAME);
        world.scrollback_tx = app.scrollback.as_ref().map(|db| db.sender());
        world.settings.world_type = WorldType::Shell;
        app.worlds.push(world);
        let idx = app.worlds.len() - 1;
        let _ = persistence::save_settings(app);
        // Triggers and hooks match -T against the engine's copy of the worlds.
        app.sync_tf_world_info();
        app.broadcast_world_added(idx);
        Ok(format!("/worlds {}", SHELL_WORLD_NAME))
    }
}

/// Expand a leading `~` (home directory) in a user-supplied path, same convention `/lcd`
/// already applies inline - factored out here so `/log <file>` gets it too.
fn expand_tilde_path(path: &str) -> String {
    let home_str = crate::get_home_dir();
    if path == "~" {
        return home_str;
    } else if let Some(rest) = path.strip_prefix("~/") {
        return format!("{}/{}", home_str, rest);
    }
    path.to_string()
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::UrlShortener;

    /// `/shell` makes the "shell" world once - a Shell world with no Command, so the login
    /// shell - and after that only goes to it; a world of that name of another type is
    /// left alone, and the usage line answers anything typed after it.
    #[test]
    fn shell_makes_its_world_once_and_then_goes_to_it() {
        assert_eq!(crate::parse_command("/shell"), Command::Shell { args: String::new() });
        assert_eq!(crate::parse_command("/SHELL top"), Command::Shell { args: "top".to_string() });

        let mut app = App::new();
        app.worlds = vec![World::new("mud")];
        assert!(prepare_shell_world(&mut app, "top").unwrap_err().starts_with("Usage: /shell"));
        assert_eq!(app.worlds.len(), 1, "a usage error makes nothing");

        let first = prepare_shell_world(&mut app, "");
        if cfg!(feature = "shell-worlds") {
            assert_eq!(first.as_deref(), Ok("/worlds shell"));
            assert_eq!(app.worlds.len(), 2);
            let shell = &app.worlds[1];
            assert_eq!((shell.name.as_str(), &shell.settings.world_type), ("shell", &WorldType::Shell));
            assert!(shell.settings.hostname.is_empty(), "no Command: the login shell");
            assert!(shell.settings.has_connection_settings(), "so /worlds starts it");
            assert_eq!(prepare_shell_world(&mut app, "").as_deref(), Ok("/worlds shell"));
            assert_eq!(app.worlds.len(), 2, "made once");
        } else {
            assert!(first.is_err());
            assert_eq!(app.worlds.len(), 1, "a build without shell worlds makes none");
        }

        // Someone's MUD world named Shell is not taken over.
        let mut app = App::new();
        app.worlds = vec![World::new("Shell")];
        let refused = prepare_shell_world(&mut app, "").unwrap_err();
        assert!(refused.contains("'Shell' isn't a shell world"), "{refused}");
        assert_eq!(app.worlds.len(), 1);

        // A Shell world named SHELL is the one, by its own name.
        app.worlds[0].name = "SHELL".to_string();
        app.worlds[0].settings.world_type = WorldType::Shell;
        assert_eq!(prepare_shell_world(&mut app, "").as_deref(), Ok("/worlds SHELL"));
    }

    /// Every entry starts under its column's heading, whatever the widths before it.
    #[test]
    fn test_remote_table_lines_up_long_entries() {
        let rows = [
            REMOTE_COLUMNS.map(String::from),
            ["-", "localhost", "Console", "-", "-", "Yes", "No", "8bit"].map(String::from),
            ["12", "::ffff:192.168.2.100", "RemoteConsole", "1h23m", "45m12s", "Yes", "No", "Other"].map(String::from),
            ["3", "10.0.0.2", "Web", "5s", "5s", "No", "Yes", "-"].map(String::from),
        ];
        let lines = remote_table(&rows);
        for (k, heading) in REMOTE_COLUMNS.iter().enumerate() {
            let at = lines[0].find(heading).unwrap();
            for (row, line) in rows.iter().zip(&lines).skip(1) {
                assert_eq!(&line[at..at + row[k].len()], row[k], "{heading} in {line:?}");
            }
        }
        assert!(lines[2].ends_with(" Other"));
    }

    #[test]
    fn test_shortener_order_uses_configured_list_verbatim() {
        let cfg = vec![UrlShortener::VGd, UrlShortener::IsGd, UrlShortener::TinyUrl];
        assert_eq!(resolve_shortener_order(&cfg, None), cfg);
    }

    #[test]
    fn test_shortener_order_empty_list_falls_back_to_default() {
        assert_eq!(resolve_shortener_order(&[], None), UrlShortener::default_order());
    }

    #[test]
    fn test_shortener_order_promotes_last_known_good() {
        let cfg = vec![UrlShortener::IsGd, UrlShortener::VGd, UrlShortener::TinyUrl];
        assert_eq!(
            resolve_shortener_order(&cfg, Some(UrlShortener::VGd)),
            vec![UrlShortener::VGd, UrlShortener::IsGd, UrlShortener::TinyUrl]
        );
    }

    #[test]
    fn test_shortener_order_never_promotes_the_last_resort_entry() {
        // tinyurl is last in the default list, so even a win doesn't move it up.
        let cfg = vec![UrlShortener::IsGd, UrlShortener::VGd, UrlShortener::TinyUrl];
        assert_eq!(resolve_shortener_order(&cfg, Some(UrlShortener::TinyUrl)), cfg);
        // ...but that's positional, not tinyurl-specific: put it mid-list and it promotes.
        let cfg2 = vec![UrlShortener::IsGd, UrlShortener::TinyUrl, UrlShortener::VGd];
        assert_eq!(
            resolve_shortener_order(&cfg2, Some(UrlShortener::TinyUrl)),
            vec![UrlShortener::TinyUrl, UrlShortener::IsGd, UrlShortener::VGd]
        );
    }

    #[test]
    fn test_shortener_order_ignores_last_known_good_removed_from_list() {
        // User dropped da.gd from url_shorteners= while the in-memory memo still held it.
        let cfg = vec![UrlShortener::IsGd, UrlShortener::VGd, UrlShortener::TinyUrl];
        assert_eq!(resolve_shortener_order(&cfg, Some(UrlShortener::DaGd)), cfg);
    }

    #[test]
    fn test_shortener_order_single_entry_list() {
        let cfg = vec![UrlShortener::IsGd];
        assert_eq!(resolve_shortener_order(&cfg, Some(UrlShortener::IsGd)), cfg);
    }

    // Reply bodies below are the services' real answers, captured with curl.

    #[test]
    fn test_shortener_reply_spoo_me_success() {
        let req = UrlShortener::SpooMe.build_request("https://example.com/search?q=a%20b&x=1#frag");
        let body = r#"{"id":"6ac57087084d81f33b2eee6f","alias":"IUGjn2d","short_url":"https://spoo.me/IUGjn2d","long_url":"https://example.com/search?q=a%20b&x=1#frag","owner_id":null,"status":"ACTIVE"}"#;
        assert_eq!(
            parse_shortener_reply(&req, reqwest::StatusCode::CREATED, body),
            Ok("https://spoo.me/IUGjn2d".to_string())
        );
    }

    #[test]
    fn test_shortener_reply_spoo_me_refusal_reports_its_reason() {
        let req = UrlShortener::SpooMe.build_request("not a url");
        let body = r#"{"error":"URL is not allowed or invalid","code":"validation_error","field":"long_url"}"#;
        assert_eq!(
            parse_shortener_reply(&req, reqwest::StatusCode::BAD_REQUEST, body),
            Err("URL is not allowed or invalid".to_string())
        );
    }

    #[test]
    fn test_shortener_reply_spoo_me_rate_limit_is_an_error() {
        // A rate-limited reply must fail so the next service in the list gets its turn.
        let req = UrlShortener::SpooMe.build_request("https://example.com/");
        let err = parse_shortener_reply(&req, reqwest::StatusCode::TOO_MANY_REQUESTS, "rate limited")
            .unwrap_err();
        assert!(err.contains("429"), "got {err}");
    }

    #[test]
    fn test_shortener_reply_json_without_the_link_is_an_error() {
        let req = UrlShortener::SpooMe.build_request("https://example.com/");
        assert!(parse_shortener_reply(&req, reqwest::StatusCode::CREATED, r#"{"alias":"x"}"#).is_err());
        assert!(parse_shortener_reply(&req, reqwest::StatusCode::CREATED, "<html>oops</html>").is_err());
        assert!(parse_shortener_reply(&req, reqwest::StatusCode::CREATED, r#"{"short_url":"spoo.me/x"}"#).is_err());
    }

    #[test]
    fn test_shortener_reply_plain_text() {
        let urlz = UrlShortener::UrlzFr.build_request("https://example.com/");
        assert_eq!(
            parse_shortener_reply(&urlz, reqwest::StatusCode::OK, "https://urlz.fr/vjk4"),
            Ok("https://urlz.fr/vjk4".to_string())
        );
        assert_eq!(
            parse_shortener_reply(&urlz, reqwest::StatusCode::OK, "Erreur"),
            Err("Erreur".to_string())
        );
        let isgd = UrlShortener::IsGd.build_request("https://example.com/");
        assert_eq!(
            parse_shortener_reply(&isgd, reqwest::StatusCode::OK, "Error, database insert failed"),
            Err("Error, database insert failed".to_string())
        );
        assert_eq!(
            parse_shortener_reply(&isgd, reqwest::StatusCode::OK, "https://is.gd/cySk6U\n"),
            Ok("https://is.gd/cySk6U".to_string())
        );
        assert!(parse_shortener_reply(&isgd, reqwest::StatusCode::SERVICE_UNAVAILABLE, "https://is.gd/x").is_err());
        assert_eq!(
            parse_shortener_reply(&isgd, reqwest::StatusCode::OK, "  \n"),
            Err("empty response".to_string())
        );
    }
}

#[cfg(test)]
mod telnet_reader_migration_tests {
    // Plan Job 6 (2.4 of investigate-differences-between-tinyfugu-fluffy-stallman.md):
    // commands.rs's three reader loops inside handle_command's Command::Connect handling
    // (direct-connect, Unix-socket TLS-proxy, named-pipe TLS-proxy) were migrated from a
    // hand-rolled process_telnet/find_safe_split_point loop onto the shared
    // spawn_telnet_reader (telnet_reader.rs), mirroring Job 5's daemon.rs migration.
    //
    // This drives a real fake MUD server (testserver.rs) through the actual production
    // handle_command function with a Command::Connect (via the internal "/__connect"
    // command string, which parse_connect_command maps to it - "/server" is a different,
    // unrelated feature: remote-attach), proving the migrated
    // direct-connect loop still delivers `IAC WONT ECHO` (as
    // AppEvent::Telnet(.., TelnetEvent::EchoOn), which unmasks the input; it was
    // AppEvent::WontEchoSeen when this test was written in Job 6), and - since
    // 2026-11-03 - that the line in front of it is text, not a prompt.
    //
    // The proxy loops' new MCCP2 decompression (finding 1's live form on this path - they
    // used to accept IAC DO MCCP2 and then render the compressed stream as text) is not
    // re-tested here: both proxy loops now call spawn_telnet_reader with the exact same
    // TelnetTarget::World shape as the direct-connect loop below, and that shape is already
    // covered end-to-end by telnet_reader.rs's own
    // `proxy_shaped_reader_decompresses_mccp2_and_still_closes_cleanly` test (added in Job
    // 5, which made the same call for daemon.rs's identically-shaped proxy loops rather
    // than wiring a real Unix-socket/named-pipe TLS proxy - spawned process, certs - into a
    // test just to re-prove the same generic reader behaviour).
    use super::*;
    use crate::testserver::{self, ServerAction, PortScenario};
    use crate::telnet::{TELNET_IAC, TELNET_WONT, TELNET_OPT_ECHO};

    fn find_free_port() -> u16 {
        crate::testserver::free_port()
    }

    /// "Login: " followed by IAC WONT ECHO, as a single raw write - matches the shape a
    /// real MUD sends when it wants the client to stop local-echoing a password.
    fn wont_echo_scenario() -> PortScenario {
        let mut raw = b"Login: ".to_vec();
        raw.extend_from_slice(&[TELNET_IAC, TELNET_WONT, TELNET_OPT_ECHO]);
        PortScenario {
            actions: vec![
                ServerAction::SendRaw(raw),
                ServerAction::Sleep(Duration::from_millis(300)),
                ServerAction::Disconnect,
            ],
            telnet_negotiate: false,
        }
    }

    /// End-to-end proof that the migrated direct-connect reader loop still carries
    /// `IAC WONT ECHO` (`TelnetEvent::EchoOn`) from the wire through
    /// `TelnetSession`/`spawn_telnet_reader` to the `AppEvent` channel `handle_command`'s
    /// caller reads from. This is the same production `handle_command` function and
    /// `Command::Connect` arm a real `/__connect` (Connect button) drives; only the fake
    /// MUD server on the other end is test infrastructure.
    #[tokio::test]
    async fn direct_connect_carries_wont_echo_seen_to_the_app_event_channel() {
        let port = find_free_port();
        let server = tokio::spawn(testserver::run_server_port(port, wont_echo_scenario()));
        tokio::time::sleep(Duration::from_millis(100)).await;

        let mut app = App::new();
        let mut world = World::new("wonttest");
        world.settings.hostname = "127.0.0.1".to_string();
        world.settings.port = port.to_string();
        world.showing_splash = false;
        app.worlds = vec![world];
        app.current_world_index = 0;

        let (event_tx, mut event_rx) = mpsc::channel::<AppEvent>(32);
        // handle_command's bool return means "should quit" (true only for Command::Quit);
        // Command::Connect always returns false.
        let should_quit = handle_command("/__connect", &mut app, event_tx).await;
        assert!(!should_quit);

        let mut saw_wont_echo = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !saw_wont_echo {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, event_rx.recv()).await {
                Ok(Some(AppEvent::Prompt(..))) => panic!("WONT ECHO is not a prompt marker"),
                Ok(Some(AppEvent::Telnet(TelnetTarget::World(name), TelnetEvent::EchoOn)))
                    if name == "wonttest" =>
                {
                    saw_wont_echo = true;
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        assert!(saw_wont_echo, "expected AppEvent::Telnet(.., EchoOn) on the channel handle_command's caller reads from");

        let _ = server.await;
    }
}
