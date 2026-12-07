//! Translation engines, LRU cache and the async translation worker.
//!
//! A single [`Translator`] trait backs all eight engines. The trait returns
//! pinned boxed futures (instead of `async fn`) purely so it stays
//! `dyn`-compatible without pulling in an external `async-trait` crate.

pub mod bing;
pub mod cache;
pub mod glossary;
pub mod google;
pub mod google_free;
pub mod lingva;
pub mod mymemory;
pub mod openrouter;
pub mod proxy;
pub mod worker;
pub mod yandex;
pub mod yandex_free;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use crate::config::TranslateConfig;

/// A translation request (borrowed text, ISO-ish language codes; `"auto"` for
/// source-language autodetection).
pub struct Request<'a> {
    pub text: &'a str,
    pub source: &'a str,
    pub target: &'a str,
}

/// A completed translation.
#[derive(Clone, Debug)]
pub struct Translation {
    pub text: String,
    pub detected: Option<String>,
    pub engine: String,
}

/// The unified translation engine trait.
pub trait Translator: Send + Sync {
    fn name(&self) -> &'static str;

    fn translate<'a>(
        &'a self,
        req: Request<'a>,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Translation>> + Send + 'a>>;

    /// "Проверить подключение": perform a tiny round-trip.
    fn check<'a>(
        &'a self,
        source: &'a str,
        target: &'a str,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

/// Engine kinds, mirroring the config `engine` string.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EngineKind {
    GoogleFree,
    YandexFree,
    Lingva,
    MyMemory,
    Bing,
    GoogleCloud,
    Yandex,
    OpenRouter,
}

impl EngineKind {
    /// Все движки в порядке отображения в выпадающих списках (версия 0.73):
    /// сначала бесплатные (без ключей и капчи), затем облачные.
    pub const ALL: [EngineKind; 8] = [
        EngineKind::GoogleFree,
        EngineKind::YandexFree,
        EngineKind::Lingva,
        EngineKind::MyMemory,
        EngineKind::Bing,
        EngineKind::GoogleCloud,
        EngineKind::Yandex,
        EngineKind::OpenRouter,
    ];

    pub fn parse(s: &str) -> Self {
        match s {
            "yandex_free" => Self::YandexFree,
            "lingva" => Self::Lingva,
            "mymemory" => Self::MyMemory,
            "bing" => Self::Bing,
            "google_cloud" => Self::GoogleCloud,
            "yandex" => Self::Yandex,
            "openrouter" => Self::OpenRouter,
            _ => Self::GoogleFree,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::GoogleFree => "google_free",
            Self::YandexFree => "yandex_free",
            Self::Lingva => "lingva",
            Self::MyMemory => "mymemory",
            Self::Bing => "bing",
            Self::GoogleCloud => "google_cloud",
            Self::Yandex => "yandex",
            Self::OpenRouter => "openrouter",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GoogleFree => "Google (бесплатный)",
            Self::YandexFree => yandex_free::ENGINE_NAME,
            Self::Lingva => lingva::ENGINE_NAME,
            Self::MyMemory => mymemory::ENGINE_NAME,
            Self::Bing => bing::ENGINE_NAME,
            Self::GoogleCloud => "Google Cloud v2",
            Self::Yandex => "Yandex Cloud v2",
            Self::OpenRouter => "OpenRouter",
        }
    }
}

/// Construct the engine selected in the config. API keys come from the keyring
/// when present, otherwise from the config fallback.
pub fn build_engine(
    cfg: &TranslateConfig,
    secrets: &crate::secrets::Secrets,
    client: reqwest::Client,
    browser: wreq::Client,
) -> Arc<dyn Translator> {
    let key = |name: &str, fallback: &str| {
        secrets
            .get(name)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback.to_string())
    };
    match EngineKind::parse(&cfg.engine) {
        EngineKind::GoogleFree => Arc::new(google_free::GoogleFree::new(browser)),
        EngineKind::YandexFree => Arc::new(yandex_free::YandexFreeTranslator::new(browser)),
        EngineKind::Lingva => Arc::new(lingva::LingvaTranslator::new(
            client,
            cfg.lingva_url.clone(),
        )),
        EngineKind::MyMemory => Arc::new(mymemory::MyMemoryTranslator::new(
            client,
            cfg.mymemory_email.clone(),
        )),
        EngineKind::Bing => Arc::new(bing::BingTranslator::new(client)),
        EngineKind::GoogleCloud => Arc::new(google::GoogleCloud::new(
            client,
            key("google_cloud_key", &cfg.google_cloud_key),
        )),
        EngineKind::Yandex => Arc::new(yandex::Yandex::new(
            client,
            key("yandex_key", &cfg.yandex_key),
            cfg.yandex_folder.clone(),
        )),
        EngineKind::OpenRouter => Arc::new(openrouter::OpenRouter::new(
            client,
            key("openrouter_key", &cfg.openrouter_key),
            cfg.openrouter_model.clone(),
        )),
    }
}

/// Return `"auto"` unchanged, otherwise the code as-is.
pub fn lang_code(s: &str) -> &str {
    if s.trim().is_empty() {
        "auto"
    } else {
        s.trim()
    }
}

/// Short, log-friendly rendering of a response body.
pub fn short(body: &str) -> String {
    let s: String = body.chars().take(180).collect();
    s.replace('\n', " ")
}

/// Понятное короткое сообщение вместо сырого HTML от Google (HTTP 429).
///
/// Бесплатный endpoint Google при частых запросах отвечает страницей ошибки
/// `429 Too Many Requests`. В интерфейс нельзя выводить весь HTML — вместо него
/// показывается это сообщение (версия 0.63.1).
pub const RATE_LIMIT_MESSAGE: &str =
    "Слишком много запросов к Google (HTTP 429) — подождите несколько секунд";

/// Пауза перед следующими автоматическими запросами ручного перевода после
/// получения `HTTP 429` (версия 0.64: 10 секунд).
pub const RATE_LIMIT_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(10);

/// Похоже ли тело ответа (или текст ошибки) на HTML-страницу.
///
/// Проверяются только первые 512 символов: достаточно, чтобы отличить
/// HTML-ответ сервера от короткого диагностического сообщения.
pub fn looks_like_html(body: &str) -> bool {
    let head: String = body.chars().take(512).collect();
    let head = head.to_ascii_lowercase();
    head.contains("<!doctype") || head.contains("<html") || head.contains("<body")
}

/// Убрать сырой HTML из текста ошибки: такие ответы заменяются коротким
/// сообщением [`RATE_LIMIT_MESSAGE`].
pub fn sanitize_error(message: &str) -> String {
    if looks_like_html(message) {
        RATE_LIMIT_MESSAGE.to_string()
    } else {
        message.to_string()
    }
}

/// Относится ли ошибка к превышению лимита запросов (`HTTP 429`).
pub fn is_rate_limit(message: &str) -> bool {
    message.contains("429") || message.contains("Слишком много запросов")
}

/// Convert a reqwest error into an anyhow error with the URL stripped, so API
/// keys embedded in query strings never reach the logs (SPEC §4.4).
pub fn net_err(e: reqwest::Error) -> anyhow::Error {
    anyhow!("сетевая ошибка: {}", e.without_url())
}

/// То же для браузерного клиента `wreq` (TLS-эмуляция Chrome).
pub fn browser_net_err(e: wreq::Error) -> anyhow::Error {
    anyhow!("сетевая ошибка: {}", e.without_url())
}

/// Error helper used by the engines and the worker.
pub fn cancelled() -> anyhow::Error {
    anyhow!("запрос отменён")
}
