//! Lingva Translate — открытый REST-переводчик (без API-ключа и капчи).
//!
//! Lingva Translate — свободная альтернативная фронтенд-обёртка Google
//! Translate с публичным REST API v1:
//!
//! ```text
//! GET {base_url}/api/v1/{source}/{target}/{url_encoded_text}
//! ```
//!
//! Ответ — JSON `{"translation": "…", "info": {"detectedSource": "en"}}`
//! (при ошибке — `{"error": "…"}`). Регистрация, API-ключ и капча не нужны.
//!
//! Публичные зеркала периодически недоступны, поэтому движок перебирает их по
//! очереди: таймаут/5xx/HTML/ошибка JSON одного зеркала означает переход к
//! следующему **именно Lingva** — на другие сервисы (Google, Yandex,
//! MyMemory, OpenRouter) движок никогда не переключается.
//!
//! В `config.json` можно задать свой адрес зеркала
//! (`translate.lingva_url`); пустое значение — встроенный список.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::google_free::BROWSER_USER_AGENT;
use super::proxy::percent_encode;
use super::{
    cancelled, lang_code, looks_like_html, net_err, short, Request, Translation, Translator,
};

/// Название движка в интерфейсе, статусах и истории.
pub const ENGINE_NAME: &str = "Lingva Translate (бесплатный)";

/// Публичные зеркала Lingva Translate (перебираются по порядку).
///
/// У провайдеров `thedaviddelta` и `garudalinux` сам переводчик живёт на
/// поддомене `lingva.*` (корневые сайты — обычные страницы без API), поэтому
/// здесь указаны полные рабочие адреса REST API.
pub const PUBLIC_INSTANCES: [&str; 3] = [
    "https://lingva.ml",
    "https://lingva.thedaviddelta.com",
    "https://lingva.garudalinux.org",
];

/// Таймаут на одно зеркало. Если зеркало не ответило за 5 секунд, движок
/// пробует следующее, не задерживая остальные переводы.
pub const INSTANCE_TIMEOUT: Duration = Duration::from_secs(5);

/// Список зеркал: свой адрес из `config.json` либо встроенный перебор.
///
/// * пусто — [`PUBLIC_INSTANCES`];
/// * `https://host[:port][/path]` — ровно один адрес;
/// * `host[:port]` — тот же адрес с добавленной схемой `https://`.
pub fn instances(custom: &str) -> Vec<String> {
    let custom = custom.trim().trim_end_matches('/');
    if custom.is_empty() {
        PUBLIC_INSTANCES.iter().map(|base| (*base).to_string()).collect()
    } else if custom.contains("://") {
        vec![custom.to_string()]
    } else {
        vec![format!("https://{custom}")]
    }
}

/// Адрес перевода `{base}/api/v1/{source}/{target}/{encoded_text}`.
///
/// Текст экранируется percent-encoding по RFC 3986: пробелы становятся
/// `%20`, переносы строк — `%0A`, символ `/` — `%2F`, кириллица — `%D0…`.
/// Поэтому многострочный текст и пути внутри текста не ломают URL.
pub fn request_url(base: &str, source: &str, target: &str, text: &str) -> String {
    format!(
        "{}/api/v1/{}/{}/{}",
        base.trim_end_matches('/'),
        percent_encode(lang_code(source)),
        percent_encode(lang_code(target)),
        percent_encode(text)
    )
}

/// Понятное сообщение о недоступности всех зеркал (без сырого HTML).
pub fn all_instances_failed(last: &str) -> String {
    if looks_like_html(last) {
        format!("{ENGINE_NAME}: все зеркала недоступны — сервер вернул HTML-страницу")
    } else {
        format!("{ENGINE_NAME}: все зеркала недоступны — {last}")
    }
}

/// Текст ошибки для неуспешного HTTP-ответа зеркала.
pub fn http_error_message(status: reqwest::StatusCode, body: &str) -> String {
    if looks_like_html(body) {
        format!("HTTP {status}: HTML-ответ сервера")
    } else {
        format!("HTTP {status}: {}", short(body))
    }
}

/// Разобрать JSON-ответ Lingva.
///
/// Успех — `{"translation": "…", "info": {"detectedSource": "en"}}`;
/// ошибка сервиса — `{"error": "…"}`. Сырой HTML в текст ошибки не попадает.
pub fn parse_response(body: &str) -> Result<Translation> {
    if looks_like_html(body) {
        return Err(anyhow!("{ENGINE_NAME}: сервер вернул HTML-страницу"));
    }
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| anyhow!("{ENGINE_NAME}: неожиданный ответ: {}", short(body)))?;
    if let Some(error) = value.get("error").and_then(|e| e.as_str()) {
        return Err(anyhow!("{ENGINE_NAME}: {}", short(error)));
    }
    let text = value
        .get("translation")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim();
    if text.is_empty() {
        return Err(anyhow!("{ENGINE_NAME}: пустой перевод"));
    }
    let detected = value
        .pointer("/info/detectedSource")
        .and_then(|d| d.as_str())
        .map(str::to_string);
    Ok(Translation {
        text: text.to_string(),
        detected,
        engine: ENGINE_NAME.to_string(),
    })
}

pub struct LingvaTranslator {
    client: reqwest::Client,
    /// Свой адрес зеркала из `config.json` (пусто — встроенный список).
    base_url: String,
}

impl LingvaTranslator {
    pub fn new(client: reqwest::Client, base_url: String) -> Self {
        Self { client, base_url }
    }

    /// Один запрос к одному зеркалу.
    async fn try_instance(&self, url: &str) -> Result<Translation> {
        let response = self
            .client
            .get(url)
            // Обычный браузерный User-Agent: публичные зеркала отдают HTML
            // (капчу/заглушку) автоматическим клиентам без заголовка.
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
            .header(reqwest::header::ACCEPT, "application/json")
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

    /// Перебор зеркал Lingva; другие провайдеры не используются.
    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        let mut last = "нет доступных зеркал".to_string();
        for base in instances(&self.base_url) {
            let url = request_url(&base, req.source, req.target, req.text);
            match tokio::time::timeout(INSTANCE_TIMEOUT, self.try_instance(&url)).await {
                Ok(Ok(translation)) => return Ok(translation),
                Ok(Err(e)) => {
                    last = format!("{e:#}");
                    tracing::warn!(mirror = %base, error = %last, "зеркало Lingva недоступно");
                }
                Err(_) => {
                    last = format!(
                        "зеркало {base} не ответило за {} с",
                        INSTANCE_TIMEOUT.as_secs()
                    );
                    tracing::warn!(mirror = %base, "таймаут зеркала Lingva");
                }
            }
        }
        Err(anyhow!("{}", all_instances_failed(&last)))
    }
}

impl Translator for LingvaTranslator {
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

    /// Адрес перевода: пробелы, переносы строк и `/` экранируются, а `auto`
    /// в позиции исходного языка остаётся `auto`.
    #[test]
    fn url_encodes_spaces_newlines_and_slashes() {
        let url = request_url("https://lingva.ml/", "auto", "ru", "Hello world\nand/or");
        assert_eq!(
            url,
            "https://lingva.ml/api/v1/auto/ru/Hello%20world%0Aand%2For"
        );
        assert!(!url.contains(' '), "в URL остался пробел: {url}");
        assert!(!url.contains('\n'), "в URL остался перенос строки: {url}");
        // Явно заданный исходный язык и кириллица тоже кодируются корректно.
        let url = request_url("https://lingva.ml", "en", "ru", "Привет");
        assert!(url.starts_with(
            "https://lingva.ml/api/v1/en/ru/%D0%9F%D1%80%D0%B8%D0%B2%D0%B5%D1%82"
        ));
    }

    /// Разбор ответа `{"translation": …, "info": {"detectedSource": "en"}}`.
    #[test]
    fn parses_translation_and_detected_source() {
        let body = r#"{"translation":"Привет, мир!","info":{"detectedSource":"en"}}"#;
        let tr = parse_response(body).expect("ответ должен разобраться");
        assert_eq!(tr.text, "Привет, мир!");
        assert_eq!(tr.detected.as_deref(), Some("en"));
        assert_eq!(tr.engine, ENGINE_NAME);
    }

    /// Ответ без `info` принимается, а `{"error": …}` превращается в понятную
    /// ошибку без сырого HTML.
    #[test]
    fn parses_missing_info_and_service_errors() {
        let tr = parse_response(r#"{"translation":"Hello"}"#).expect("ответ без info");
        assert_eq!(tr.text, "Hello");
        assert_eq!(tr.detected, None);

        let err = parse_response(r#"{"error":"Translation provider temporarily unavailable."}"#)
            .expect_err("ошибка сервиса");
        let msg = format!("{err:#}");
        assert!(msg.contains("Lingva Translate"));
        assert!(msg.contains("temporarily unavailable"));
        assert!(!msg.contains('<'));
    }

    /// Свой адрес зеркала заменяет встроенный список; пустое значение — три
    /// публичных зеркала Lingva.
    #[test]
    fn custom_instance_overrides_the_builtin_list() {
        assert_eq!(instances(""), PUBLIC_INSTANCES.to_vec());
        assert_eq!(
            instances(" https://mirror.example/ "),
            vec!["https://mirror.example".to_string()]
        );
        assert_eq!(
            instances("mirror.example:3000"),
            vec!["https://mirror.example:3000".to_string()]
        );
        assert!(
            PUBLIC_INSTANCES
                .iter()
                .all(|base| base.starts_with("https://"))
        );
        assert_eq!(PUBLIC_INSTANCES[0], "https://lingva.ml");
    }
}
