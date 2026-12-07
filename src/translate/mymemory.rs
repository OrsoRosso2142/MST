//! MyMemory — бесплатный REST-переводчик (без API-ключа и капчи).
//!
//! Публичный API MyMemory (`translated.net`) принимает GET-запрос:
//!
//! ```text
//! GET https://api.mymemory.translated.net/get?q=…&langpair=en|ru[&de=email]
//! ```
//!
//! Ответ — JSON с полями `responseData.translatedText`, `responseStatus` и
//! `responseDetails`. Параметр `auto` API не поддерживает, поэтому при
//! `source == "auto"` исходный язык определяется по алфавиту текста:
//! кириллица → `ru`, кана → `ja`, иероглифы → `zh`, иначе → `en`.
//!
//! Один GET-запрос MyMemory принимает не больше ~500 байт, поэтому длинный
//! текст заранее разбивается на части по [`MAX_CHUNK_BYTES`] (450 байт) по
//! границам предложений/слов без разрыва UTF-8 (версия 0.73).
//!
//! Необязательный email (`translate.mymemory_email`) передаётся в параметре
//! `de` и увеличивает дневной лимит с 5 000 до 50 000 символов.

use std::future::Future;
use std::pin::Pin;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::google_free::BROWSER_USER_AGENT;
use super::{
    cancelled, lang_code, looks_like_html, net_err, short, Request, Translation, Translator,
};

/// Публичный GET-эндпоинт MyMemory (`translated.net`).
pub const ENDPOINT: &str = "https://api.mymemory.translated.net/get";

/// Название движка в интерфейсе, статусах и истории.
pub const ENGINE_NAME: &str = "MyMemory (бесплатный)";

/// Понятное сообщение вместо сырого HTML при исчерпанном дневном лимите.
pub const LIMIT_MESSAGE: &str =
    "MyMemory: исчерпан дневной лимит бесплатных переводов — попробуйте позже";

/// Понятное сообщение, если сервис вернул HTML или неожиданный ответ.
pub const UNEXPECTED_MESSAGE: &str =
    "MyMemory: сервис недоступен или вернул неожиданный ответ — попробуйте позже";

/// Сообщение для ошибки «выберите два разных языка».
pub const SAME_LANGUAGE_MESSAGE: &str =
    "MyMemory: язык оригинала совпадает с языком перевода";

/// Максимальный размер одной части запроса MyMemory в байтах.
///
/// Лимит API — 500 байт на `q`; 450 байт оставляют запас на экранирование.
pub const MAX_CHUNK_BYTES: usize = 450;

/// Одна часть длинного текста для отдельного GET-запроса.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChunk {
    /// Текст части (без завершающих пробелов/переносов).
    pub text: String,
    /// Между этой и следующей частью в исходнике был перенос строки.
    pub newline_after: bool,
}

/// Разбить текст на части не длиннее `max_bytes` байт.
///
/// Границы выбираются по переносу строки, концу предложения (`. `, `! `,
/// `? `) или пробелу; UTF-8-символы не разрываются. Переносы строк
/// запоминаются в [`TextChunk::newline_after`], чтобы при склейке перевода
/// сохранить абзацы.
pub fn chunk_text(text: &str, max_bytes: usize) -> Vec<TextChunk> {
    if text.is_empty() {
        return Vec::new();
    }
    let max_bytes = max_bytes.max(1);
    if text.len() <= max_bytes {
        return vec![TextChunk {
            text: text.trim_end().to_string(),
            newline_after: false,
        }];
    }

    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        let remaining = text.len() - start;
        if remaining <= max_bytes {
            chunks.push(TextChunk {
                text: text[start..].trim_end().to_string(),
                newline_after: false,
            });
            break;
        }

        let mut end = start;
        let mut sentence_break: Option<usize> = None;
        let mut word_break: Option<usize> = None;
        let mut newline_break: Option<usize> = None;
        let mut prev: Option<char> = None;
        for (offset, ch) in text[start..].char_indices() {
            let pos = start + offset;
            let next = pos + ch.len_utf8();
            if next - start > max_bytes {
                break;
            }
            if ch == '\n' {
                newline_break = Some(next);
            } else if ch == ' ' {
                if prev.is_some_and(|p| matches!(p, '.' | '!' | '?')) {
                    sentence_break = Some(next);
                }
                word_break = Some(next);
            }
            if !ch.is_whitespace() {
                prev = Some(ch);
            }
            end = next;
        }

        // Конец предложения/абзаца предпочтительнее, но не в начале части.
        let min_good = start + (max_bytes / 2).max(1);
        let split = newline_break
            .filter(|pos| *pos >= min_good)
            .or(sentence_break.filter(|pos| *pos >= min_good))
            .or(word_break.filter(|pos| *pos > start))
            .unwrap_or(end);
        // Гарантируем прогресс даже на строке без пробелов.
        let split = if split <= start {
            text[start..]
                .char_indices()
                .nth(1)
                .map(|(offset, ch)| start + offset + ch.len_utf8())
                .unwrap_or(text.len())
        } else {
            split
        };

        let piece = text[start..split].trim_end().to_string();
        let mut newline_after = text[start..split].ends_with('\n');
        if !piece.is_empty() {
            chunks.push(TextChunk {
                text: piece,
                newline_after,
            });
        }

        // Пропускаем разделители между частями, запоминая перенос строки.
        start = split;
        while start < text.len() {
            let Some(ch) = text[start..].chars().next() else {
                break;
            };
            if ch == ' ' || ch == '\t' || ch == '\n' {
                if ch == '\n' {
                    newline_after = true;
                }
                start += ch.len_utf8();
            } else {
                break;
            }
        }
        if newline_after
            && let Some(last) = chunks.last_mut()
        {
            last.newline_after = true;
        }
    }
    chunks
}

/// Query-параметры MyMemory: `q`, `langpair` и необязательный `de=<email>`.
pub fn query_params(
    text: &str,
    source: &str,
    target: &str,
    email: &str,
) -> Vec<(&'static str, String)> {
    let mut params = vec![
        ("q", text.to_string()),
        ("langpair", langpair(source, target, text)),
    ];
    let email = email.trim();
    if !email.is_empty() {
        params.push(("de", email.to_string()));
    }
    params
}

/// Определить исходный язык по алфавиту текста.
///
/// MyMemory не принимает `auto` в `langpair`:
/// * кириллица (U+0400–U+04FF) → `ru`;
/// * кана (хирагана/катакана, U+3040–U+30FF) → `ja`;
/// * иероглифы (U+3400–U+9FFF) → `zh`;
/// * всё остальное (латиница и т. п.) → `en`.
pub fn detect_source(text: &str) -> &'static str {
    let mut cyrillic = false;
    let mut kana = false;
    let mut han = false;
    for ch in text.chars() {
        let code = ch as u32;
        if (0x0400..=0x04FF).contains(&code) {
            cyrillic = true;
        } else if (0x3040..=0x30FF).contains(&code) {
            kana = true;
        } else if (0x3400..=0x4DBF).contains(&code) || (0x4E00..=0x9FFF).contains(&code) {
            han = true;
        }
    }
    if cyrillic {
        "ru"
    } else if kana {
        "ja"
    } else if han {
        "zh"
    } else {
        "en"
    }
}

/// Сформировать `langpair` (`source|target`).
///
/// При `source == "auto"` исходный язык определяется по тексту
/// ([`detect_source`]): `ru|en`, `en|ru`, `ja|ru`, `zh|ru` и т. д.
pub fn langpair(source: &str, target: &str, text: &str) -> String {
    let target = lang_code(target).to_ascii_lowercase();
    let source = lang_code(source);
    let source = if source.eq_ignore_ascii_case("auto") {
        detect_source(text).to_string()
    } else {
        source.to_ascii_lowercase()
    };
    format!("{source}|{target}")
}

/// Код `responseStatus` (число или строка) — `200`, если поля нет.
fn response_code(value: &serde_json::Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
        .unwrap_or(200)
}

/// Понятное сообщение об ошибке сервиса по `responseStatus`/`responseDetails`.
///
/// Сырой HTML и английские служебные фразы MyMemory в интерфейс не выводятся:
/// исчерпанный лимит распознаётся по ключевым словам и заменяется
/// [`LIMIT_MESSAGE`], остальные ошибки — короткой русской строкой.
pub fn error_message(status: i64, details: &str) -> String {
    let details = details.trim();
    let lower = details.to_ascii_lowercase();
    if status == 429
        || lower.contains("all available free translations")
        || lower.contains("quota")
        || lower.contains("too many requests")
        || lower.contains("limit")
    {
        return LIMIT_MESSAGE.to_string();
    }
    if lower.contains("distinct languages") {
        return SAME_LANGUAGE_MESSAGE.to_string();
    }
    if details.is_empty() {
        return format!("MyMemory: ошибка сервиса (код {status})");
    }
    // Английский служебный текст MyMemory в интерфейс не выводится: только
    // короткая русская строка. Подробности остаются в логе.
    if !looks_like_html(details) {
        tracing::debug!(
            details = %super::redact_secrets(details),
            "MyMemory: подробности ошибки"
        );
    }
    UNEXPECTED_MESSAGE.to_string()
}

/// Текст ошибки для неуспешного HTTP-ответа.
pub fn http_error_message(status: reqwest::StatusCode, body: &str) -> String {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        LIMIT_MESSAGE.to_string()
    } else if looks_like_html(body) {
        UNEXPECTED_MESSAGE.to_string()
    } else {
        format!("MyMemory: HTTP {status}: {}", short(body))
    }
}

/// Разобрать JSON-ответ MyMemory.
///
/// Успех — `responseStatus == 200` и непустой `responseData.translatedText`.
/// Лимит/ошибка в `responseDetails` превращаются в понятное русское сообщение
/// без сырого HTML.
pub fn parse_response(body: &str) -> Result<Translation> {
    if looks_like_html(body) {
        return Err(anyhow!("{UNEXPECTED_MESSAGE}"));
    }
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| anyhow!("{UNEXPECTED_MESSAGE}"))?;
    let status = value.get("responseStatus").map_or(200, response_code);
    let details = value
        .get("responseDetails")
        .and_then(|d| d.as_str())
        .unwrap_or("")
        .trim();
    let translated = value
        .pointer("/responseData/translatedText")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim();

    if status != 200 {
        return Err(anyhow!("{}", error_message(status, details)));
    }
    // MyMemory иногда кладёт предупреждение о лимите в responseDetails при
    // формально успешном статусе или прямо в translatedText.
    let lower = details.to_ascii_lowercase();
    if lower.contains("all available free translations")
        || lower.contains("quota")
        || lower.contains("limit")
    {
        return Err(anyhow!("{}", error_message(status, details)));
    }
    if translated.is_empty() {
        if details.is_empty() {
            return Err(anyhow!("MyMemory: пустой перевод"));
        }
        return Err(anyhow!("{}", error_message(status, details)));
    }
    if translated.to_ascii_lowercase().contains("mymemory warning") {
        return Err(anyhow!("{}", error_message(status, translated)));
    }
    Ok(Translation {
        text: translated.to_string(),
        detected: None,
        engine: ENGINE_NAME.to_string(),
    })
}

pub struct MyMemoryTranslator {
    client: reqwest::Client,
    /// Необязательный email из `config.json` (параметр `de`).
    email: String,
}

impl MyMemoryTranslator {
    pub fn new(client: reqwest::Client, email: String) -> Self {
        Self { client, email }
    }

    /// Один GET-запрос к MyMemory (другие провайдеры не используются).
    async fn request(&self, text: &str, source: &str, target: &str) -> Result<Translation> {
        let query = query_params(text, source, target, &self.email);
        let response = self
            .client
            .get(ENDPOINT)
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
            .header(reqwest::header::ACCEPT, "application/json")
            .query(&query)
            .send()
            .await
            .map_err(net_err)?;
        let status = response.status();
        let body = response.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(anyhow!("{}", http_error_message(status, &body)));
        }
        parse_response(&body)
    }

    /// Перевод с разбиением длинного текста на части не длиннее
    /// [`MAX_CHUNK_BYTES`] (лимит MyMemory — ~500 байт на запрос).
    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        // Язык «авто» определяется один раз по полному тексту, чтобы все части
        // уходили с одинаковым `langpair`.
        let source = if lang_code(req.source).eq_ignore_ascii_case("auto") {
            detect_source(req.text).to_string()
        } else {
            lang_code(req.source).to_string()
        };
        let chunks = chunk_text(req.text, MAX_CHUNK_BYTES);
        if chunks.len() <= 1 {
            return self.request(req.text, &source, req.target).await;
        }

        let mut translated_text = String::new();
        for (index, chunk) in chunks.iter().enumerate() {
            let translated = self.request(&chunk.text, &source, req.target).await?;
            if index > 0 {
                // Сохраняем абзацы: между частями исходника был перенос строки.
                translated_text.push(if chunks[index - 1].newline_after {
                    '\n'
                } else {
                    ' '
                });
            }
            translated_text.push_str(translated.text.trim());
        }
        if translated_text.trim().is_empty() {
            return Err(anyhow!("MyMemory: пустой перевод"));
        }
        Ok(Translation {
            text: translated_text,
            detected: None,
            engine: ENGINE_NAME.to_string(),
        })
    }
}

impl Translator for MyMemoryTranslator {
    fn name(&self) -> &'static str {
        ENGINE_NAME
    }

    fn translate<'a>(
        &'a self,
        req: Request<'a>,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Translation>> + Send + 'a>> {
        Box::pin(async move {
            tokio::select! {
                _ = cancel.cancelled() => Err(cancelled()),
                r = self.fetch(req) => r,
            }
        })
    }

    fn check<'a>(
        &'a self,
        source: &'a str,
        target: &'a str,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.translate(
                Request {
                    text: "ping",
                    source,
                    target,
                },
                cancel,
            )
            .await
            .map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `langpair` при `source == "auto"`: кириллица → `ru`, латиница → `en`.
    #[test]
    fn langpair_detects_auto_source_by_alphabet() {
        assert_eq!(langpair("auto", "en", "Привет, мир!"), "ru|en");
        assert_eq!(langpair("auto", "ru", "Hello, world"), "en|ru");
        assert_eq!(langpair("auto", "ru", "こんにちは"), "ja|ru");
        assert_eq!(langpair("auto", "ru", "你好，世界"), "zh|ru");
        // Явно заданный язык не подменяется алфавитом текста.
        assert_eq!(langpair("EN", "RU", "Привет"), "en|ru");
        // Пустой код — это «авто».
        assert_eq!(langpair("", "en", "Hello"), "en|en");
        // Японский текст с кандзи определяется как японский (кана важнее
        // иероглифов), а чистый китайский — как китайский.
        assert_eq!(detect_source("日本語のテキスト"), "ja");
        assert_eq!(detect_source("中文文本"), "zh");
    }

    /// Разбор успешного ответа MyMemory: `responseData.translatedText`.
    #[test]
    fn parses_mymemory_json_response() {
        let body = r#"{
            "responseData": {"translatedText": "Привет, мир!", "match": 1},
            "quotaFinished": false,
            "responseDetails": "",
            "responseStatus": 200
        }"#;
        let tr = parse_response(body).expect("ответ должен разобраться");
        assert_eq!(tr.text, "Привет, мир!");
        assert_eq!(tr.detected, None);
        assert_eq!(tr.engine, ENGINE_NAME);
        // `responseStatus` строкой тоже принимается.
        let body = r#"{"responseData":{"translatedText":"Hello"},"responseStatus":"200"}"#;
        assert_eq!(parse_response(body).unwrap().text, "Hello");
    }

    /// Исчерпанный лимит и HTML заменяются понятными русскими сообщениями.
    #[test]
    fn limit_and_html_errors_are_friendly() {
        let body = r#"{
            "responseData": {"translatedText": ""},
            "responseDetails": "MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS FOR TODAY.",
            "responseStatus": 403
        }"#;
        let err = parse_response(body).expect_err("лимит");
        assert_eq!(format!("{err:#}"), LIMIT_MESSAGE);

        let err = parse_response("<!DOCTYPE html><html><body>busy</body></html>")
            .expect_err("HTML");
        assert_eq!(format!("{err:#}"), UNEXPECTED_MESSAGE);
        assert!(!format!("{err:#}").contains('<'));

        assert_eq!(
            http_error_message(reqwest::StatusCode::TOO_MANY_REQUESTS, "429"),
            LIMIT_MESSAGE
        );

        // Одинаковые языки и прочие английские ошибки — по-русски, без деталей.
        assert_eq!(
            error_message(403, "PLEASE SELECT TWO DISTINCT LANGUAGES"),
            SAME_LANGUAGE_MESSAGE
        );
        let msg = error_message(500, "some english server text");
        assert_eq!(msg, UNEXPECTED_MESSAGE);
        assert!(!msg.contains("english"));
    }

    /// Эндпоинт — публичный GET MyMemory; ключей и капчи нет.
    #[test]
    fn endpoint_and_engine_name_match_the_free_service() {
        assert_eq!(ENGINE_NAME, "MyMemory (бесплатный)");
        assert!(ENDPOINT.starts_with("https://api.mymemory.translated.net/"));
        assert!(ENDPOINT.ends_with("/get"));
    }

    /// Длинный текст (>500 байт) режется на части <= 450 байт по границам
    /// предложений/слов; UTF-8-символы не разрываются.
    #[test]
    fn chunks_long_text_by_sentences_without_breaking_utf8() {
        let text = "Привет, мир! Это длинный текст для проверки чанкинга. ".repeat(30);
        assert!(text.len() > 500, "тест должен быть длиннее лимита");
        let chunks = chunk_text(&text, MAX_CHUNK_BYTES);
        assert!(chunks.len() > 1, "длинный текст должен разбиться");
        for chunk in &chunks {
            assert!(!chunk.text.is_empty());
            assert!(
                chunk.text.len() <= MAX_CHUNK_BYTES,
                "часть {} байт > лимита",
                chunk.text.len()
            );
            // Срез строки в Rust всегда лежит на границе UTF-8.
            assert!(std::str::from_utf8(chunk.text.as_bytes()).is_ok());
        }
        // Содержимое сохраняется (с точностью до пробелов/переносов).
        let joined: String = chunks
            .iter()
            .enumerate()
            .map(|(index, chunk)| {
                let mut part = String::new();
                if index > 0 {
                    part.push(if chunks[index - 1].newline_after { '\n' } else { ' ' });
                }
                part.push_str(&chunk.text);
                part
            })
            .collect();
        assert_eq!(
            joined.split_whitespace().collect::<Vec<_>>(),
            text.split_whitespace().collect::<Vec<_>>()
        );
    }

    /// Перенос строки между абзацами сохраняется при склейке перевода.
    #[test]
    fn chunking_preserves_newlines_between_paragraphs() {
        let text = format!("{}\n{}", "a".repeat(300), "b".repeat(300));
        let chunks = chunk_text(&text, MAX_CHUNK_BYTES);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].text, "a".repeat(300));
        assert_eq!(chunks[1].text, "b".repeat(300));
        assert!(chunks[0].newline_after, "перенос строки потерян");
    }

    /// Очень длинное слово без пробелов режется по границе символа.
    #[test]
    fn chunking_never_breaks_utf8_on_a_long_word() {
        let text = "ж".repeat(500); // 1000 байт, ни одного пробела
        let chunks = chunk_text(&text, MAX_CHUNK_BYTES);
        assert!(chunks.len() >= 3);
        for chunk in &chunks {
            assert!(chunk.text.len() <= MAX_CHUNK_BYTES);
            assert!(chunk.text.chars().all(|ch| ch == 'ж'));
        }
        assert!(text.is_char_boundary(0));
    }

    /// Email из настроек уходит в query-параметр `de`, пустой — не уходит.
    #[test]
    fn query_params_pass_email_only_when_set() {
        let params = query_params("Hello", "auto", "ru", "user@example.com");
        let get = |key: &str| {
            params
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(get("q"), Some("Hello"));
        assert_eq!(get("langpair"), Some("en|ru"));
        assert_eq!(get("de"), Some("user@example.com"));

        let params = query_params("Привет", "auto", "en", "   ");
        assert!(params.iter().all(|(name, _)| *name != "de"));
        assert_eq!(
            params
                .iter()
                .find(|(name, _)| *name == "langpair")
                .map(|(_, value)| value.as_str()),
            Some("ru|en")
        );

        // Явные языки сохраняются, автоопределение не подменяет их.
        let params = query_params("Привет", "ru", "en", "");
        assert_eq!(
            params
                .iter()
                .find(|(name, _)| *name == "langpair")
                .map(|(_, value)| value.as_str()),
            Some("ru|en")
        );
    }
}
