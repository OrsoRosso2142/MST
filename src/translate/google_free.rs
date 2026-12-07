//! Google Translate — unofficial free endpoint (no API key).

use std::future::Future;
use std::pin::Pin;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::{
    RATE_LIMIT_MESSAGE, browser_net_err, cancelled, lang_code, looks_like_html, short, Request,
    Translation, Translator,
};

const ENDPOINT: &str = "https://translate.googleapis.com/translate_a/single";

/// Стандартный браузерный `User-Agent` (версия 0.64).
///
/// Бесплатный endpoint Google отвечает `HTTP 429`, если запросы выглядят как
/// автоматические (пустой/нестандартный `User-Agent`). Заголовок повторяет
/// обычный настольный Chrome на Linux и снижает вероятность ложной блокировки.
pub const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
     Chrome/122.0.0.0 Safari/537.36";

/// Текст ошибки для неуспешного HTTP-ответа.
///
/// `HTTP 429 Too Many Requests` и любой HTML-ответ сервера заменяются коротким
/// понятным сообщением [`RATE_LIMIT_MESSAGE`]: сырой HTML (`<!DOCTYPE …`,
/// `<html …`) в интерфейс и логи больше не попадает (версия 0.63.1).
pub fn http_error_message(status: wreq::StatusCode, body: &str) -> String {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || looks_like_html(body) {
        RATE_LIMIT_MESSAGE.to_string()
    } else {
        format!("HTTP {status}: {}", short(body))
    }
}

/// Текст ошибки для неожиданного (не JSON) успешного ответа.
pub fn unexpected_response_message(body: &str) -> String {
    if looks_like_html(body) {
        RATE_LIMIT_MESSAGE.to_string()
    } else {
        format!("неожиданный ответ: {}", short(body))
    }
}

pub struct GoogleFree {
    /// Кэшированный клиент с TLS/HTTP2-отпечатком браузера Chrome (wreq).
    client: wreq::Client,
}

impl GoogleFree {
    pub fn new(client: wreq::Client) -> Self {
        Self { client }
    }

    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        let sl = lang_code(req.source);
        let tl = lang_code(req.target);
        // Текст уходит в теле `application/x-www-form-urlencoded` POST-запроса,
        // поэтому длинные фрагменты не упираются в ограничение длины URL.
        let response = self
            .client
            .post(ENDPOINT)
            // Браузерный User-Agent и `client=gtx`, как у обычного веб-клиента
            // Google Translate: меньше шансов получить HTTP 429.
            .header(wreq::header::USER_AGENT, BROWSER_USER_AGENT)
            .header(wreq::header::ACCEPT, "*/*")
            .query(&[("client", "gtx"), ("sl", sl), ("tl", tl), ("dt", "t")])
            .form(&[("q", req.text)])
            .send()
            .await
            .map_err(browser_net_err)?;

        let status = response.status();
        let body = response.text().await.map_err(browser_net_err)?;
        if !status.is_success() {
            return Err(anyhow!("{}", http_error_message(status, &body)));
        }

        let value: serde_json::Value = serde_json::from_str(&body)?;
        let segments = value
            .get(0)
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow!("{}", unexpected_response_message(&body)))?;

        let mut text = String::new();
        for seg in segments {
            if let Some(part) = seg.get(0).and_then(|v| v.as_str()) {
                text.push_str(part);
            }
        }
        if text.trim().is_empty() {
            return Err(anyhow!("пустой перевод"));
        }
        let detected = value
            .get(2)
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Ok(Translation {
            text,
            detected,
            engine: "Google (бесплатный)".to_string(),
        })
    }
}

impl Translator for GoogleFree {
    fn name(&self) -> &'static str {
        "Google (бесплатный)"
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

    const HTML_BODY: &str = "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01 Transitional//EN\">\
<html><head><title>429 Too Many Requests</title></head><body>rate limited</body></html>";

    /// `HTTP 429` с HTML-телом даёт короткое понятное сообщение без сырого HTML.
    #[test]
    fn http_429_is_replaced_with_a_short_human_message() {
        let msg = http_error_message(reqwest::StatusCode::TOO_MANY_REQUESTS, HTML_BODY);
        assert_eq!(msg, RATE_LIMIT_MESSAGE);
        assert!(!msg.contains('<'), "в сообщении остался HTML: {msg}");
        assert!(!msg.contains("DOCTYPE"));
        assert!(msg.contains("429"));
    }

    /// `HTTP 429` с пустым телом — тоже короткое сообщение, а не «HTTP 429: ».
    #[test]
    fn http_429_with_empty_body_is_still_friendly() {
        let msg = http_error_message(reqwest::StatusCode::TOO_MANY_REQUESTS, "");
        assert_eq!(msg, RATE_LIMIT_MESSAGE);
    }

    /// Любой HTML-ответ (даже с другим статусом) не попадает в интерфейс.
    #[test]
    fn html_bodies_never_leak_into_errors() {
        let msg = http_error_message(reqwest::StatusCode::FORBIDDEN, HTML_BODY);
        assert_eq!(msg, RATE_LIMIT_MESSAGE);
        assert!(!msg.contains("<html"));
        // Неожиданный успешный ответ с HTML тоже очищается.
        let msg = unexpected_response_message(HTML_BODY);
        assert_eq!(msg, RATE_LIMIT_MESSAGE);
        assert!(!msg.contains("DOCTYPE"));
    }

    /// Обычный статус без HTML сохраняет короткую диагностику.
    #[test]
    fn plain_http_errors_keep_the_short_body() {
        let msg = http_error_message(reqwest::StatusCode::BAD_REQUEST, "bad input");
        assert_eq!(msg, "HTTP 400 Bad Request: bad input");
        let msg = unexpected_response_message("not json");
        assert_eq!(msg, "неожиданный ответ: not json");
    }

    /// Запрос к бесплатному Google выглядит как обычный браузер (версия 0.64).
    #[test]
    fn browser_user_agent_is_a_standard_desktop_browser() {
        assert!(BROWSER_USER_AGENT.starts_with("Mozilla/5.0"));
        assert!(BROWSER_USER_AGENT.contains("X11; Linux x86_64"));
        assert!(BROWSER_USER_AGENT.contains("Chrome/122"));
        assert!(!BROWSER_USER_AGENT.contains('\n'));
        assert!(!BROWSER_USER_AGENT.trim().is_empty());
    }

    /// `sanitize_error` убирает HTML из уже собранного текста ошибки воркера,
    /// а `is_rate_limit` распознаёт 429 для включения cooldown.
    #[test]
    fn worker_error_sanitizer_hides_html_and_detects_429() {
        let raw = format!("HTTP 429 Too Many Requests: {HTML_BODY}");
        assert_eq!(super::super::sanitize_error(&raw), RATE_LIMIT_MESSAGE);
        assert!(super::super::is_rate_limit(RATE_LIMIT_MESSAGE));
        assert!(!super::super::is_rate_limit("обычная ошибка сети"));
    }
}
