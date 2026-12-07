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
//! Необязательный email (`translate.mymemory_email`) передаётся в параметре
//! `de` и увеличивает дневной лимит бесплатных переводов.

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
        tracing::debug!(details, "MyMemory: подробности ошибки");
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

    /// Один запрос к MyMemory (другие провайдеры не используются).
    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        let pair = langpair(req.source, req.target, req.text);
        let mut query: Vec<(&str, String)> = vec![
            ("q", req.text.to_string()),
            ("langpair", pair),
        ];
        let email = self.email.trim();
        if !email.is_empty() {
            query.push(("de", email.to_string()));
        }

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
}
