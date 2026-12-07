//! Bing / Edge (бесплатный) — Microsoft Edge Translator без API-ключа и капчи.
//!
//! Microsoft удалила JWT-эндпоинт `edge.microsoft.com/translate/auth` в
//! 2026-07. Движок сначала пробует прежнюю схему: JWT кэшируется в памяти на
//! [`TOKEN_TTL`] (8 минут) и передаётся в `Authorization: Bearer …`, запрос
//! идёт на `api-edge.cognitive.microsofttranslator.com/translate` с
//! `api-version=3.0` и телом `[{"Text":"…"}]`. Если эндпоинт токена недоступен
//! (404) или сессия отклонена, движок переходит на актуальный неавторизованный
//! `POST edge.microsoft.com/translate/translatetext` с телом `["…"]`.
//!
//! Оба адреса принадлежат одному сервису Microsoft Edge — на других
//! провайдеров движок не переключается.

use std::future::Future;
use std::pin::Pin;
use std::sync::PoisonError;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::google_free::BROWSER_USER_AGENT;
use super::{
    cancelled, lang_code, looks_like_html, net_err, short, Request, Translation, Translator,
};

/// Название движка в интерфейсе, статусах и истории.
pub const ENGINE_NAME: &str = "Bing / Edge (бесплатный)";

/// Прежний эндпоинт JWT-токена Edge (удалён Microsoft в 2026-07).
pub const TOKEN_ENDPOINT: &str = "https://edge.microsoft.com/translate/auth";

/// Прежний Microsoft Translator API v3 (нужен `Authorization: Bearer`).
pub const LEGACY_ENDPOINT: &str = "https://api-edge.cognitive.microsofttranslator.com/translate";

/// Актуальный (2026-07+) неавторизованный эндпоинт Edge Translator.
pub const EDGE_ENDPOINT: &str = "https://edge.microsoft.com/translate/translatetext";

/// Сколько живёт JWT-токен Edge в кэше (сам токен живёт 10 минут).
pub const TOKEN_TTL: Duration = Duration::from_secs(8 * 60);

/// Понятное сообщение при превышении частоты запросов.
pub const RATE_LIMIT_MESSAGE: &str =
    "Bing / Edge: слишком много запросов — подождите несколько секунд";

/// Понятное сообщение, если Microsoft отклонил сессию/токен.
pub const TOKEN_MESSAGE: &str = "Bing / Edge: сервис отклонил сессию — попробуйте ещё раз";

/// Понятное сообщение вместо сырого HTML/неожиданного ответа.
pub const UNEXPECTED_MESSAGE: &str =
    "Bing / Edge: сервис недоступен или вернул неожиданный ответ — попробуйте позже";

/// Нормализовать код языка под Microsoft Translator.
///
/// `zh` / `zh-CN` / `zh-SG` → `zh-Hans`, `zh-TW` / `zh-HK` → `zh-Hant`,
/// остальные ISO-коды (`en`, `ru`, `ja`, `de`, `fr`, `es`, `ko`, `uk`, `bg`)
/// передаются как есть в нижнем регистре. `auto` остаётся `auto`.
pub fn normalize_lang(code: &str) -> String {
    let code = lang_code(code);
    if code.eq_ignore_ascii_case("auto") {
        return "auto".to_string();
    }
    match code.to_ascii_lowercase().as_str() {
        "zh" | "zh-cn" | "zh-sg" | "zh-hans" => "zh-Hans".to_string(),
        "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant" => "zh-Hant".to_string(),
        other => other.to_string(),
    }
}

/// Query-параметры прежнего API v3.
///
/// `api-version=3.0`, `to=<target>`; `from` добавляется только для явно
/// заданного исходного языка — при `auto` Microsoft определяет его сам.
pub fn query_params(source: &str, target: &str) -> Vec<(&'static str, String)> {
    let target = normalize_lang(target);
    let source = normalize_lang(source);
    let mut params = vec![("api-version", "3.0".to_string()), ("to", target)];
    if source != "auto" {
        params.push(("from", source));
    }
    params
}

/// Query-параметры актуального эндпоинта Edge (`translatetext`).
///
/// При `auto` параметр `from` передаётся пустым — так Microsoft определяет
/// исходный язык автоматически.
pub fn edge_query_params(source: &str, target: &str) -> Vec<(&'static str, String)> {
    let target = normalize_lang(target);
    let source = normalize_lang(source);
    let from = if source == "auto" { String::new() } else { source };
    vec![
        ("from", from),
        ("to", target),
        ("isEnterpriseClient", "false".to_string()),
    ]
}

/// Похож ли текст на JWT (`header.payload.signature`, base64url).
pub fn looks_like_jwt(token: &str) -> bool {
    let token = token.trim();
    token.len() > 40 && token.starts_with("eyJ") && token.split('.').count() == 3
}

/// Текст ошибки для неуспешного HTTP-ответа (без сырого HTML).
pub fn http_error_message(status: reqwest::StatusCode, body: &str) -> String {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        RATE_LIMIT_MESSAGE.to_string()
    } else if status == reqwest::StatusCode::UNAUTHORIZED
        || status == reqwest::StatusCode::FORBIDDEN
    {
        TOKEN_MESSAGE.to_string()
    } else if looks_like_html(body) {
        UNEXPECTED_MESSAGE.to_string()
    } else {
        format!("{ENGINE_NAME}: HTTP {status}: {}", short(body))
    }
}

/// Разобрать ответ Microsoft Translator
/// `[{"translations":[{"text":"…","to":"ru"}]}]`.
///
/// Дополнительно возвращается определённый язык из `detectedLanguage.language`
/// (у нового Edge-эндпоинта он есть при `from=`).
pub fn parse_response(body: &str) -> Result<Translation> {
    if looks_like_html(body) {
        return Err(anyhow!("{UNEXPECTED_MESSAGE}"));
    }
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|_| anyhow!("{UNEXPECTED_MESSAGE}"))?;
    if let Some(error) = value.pointer("/error/message").and_then(|m| m.as_str()) {
        return Err(anyhow!("{ENGINE_NAME}: {}", short(error)));
    }
    let first = value
        .get(0)
        .ok_or_else(|| anyhow!("{UNEXPECTED_MESSAGE}"))?;
    let text = first
        .pointer("/translations/0/text")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim();
    if text.is_empty() {
        return Err(anyhow!("{ENGINE_NAME}: пустой перевод"));
    }
    let detected = first
        .pointer("/detectedLanguage/language")
        .and_then(|d| d.as_str())
        .map(str::to_string);
    Ok(Translation {
        text: text.to_string(),
        detected,
        engine: ENGINE_NAME.to_string(),
    })
}

/// Кэшированный JWT и состояние прежнего эндпоинта.
#[derive(Default)]
struct AuthState {
    token: Option<CachedToken>,
    /// `true`, если JWT-эндпоинт вернул 404 (удалён) — используется новый Edge API.
    legacy_unavailable: bool,
}

struct CachedToken {
    token: String,
    obtained: Instant,
}

/// Движок «Bing / Edge (бесплатный)»: кэшированный `reqwest::Client`,
/// JWT-токен на 8 минут и автоматический переход на актуальный Edge API.
pub struct BingTranslator {
    client: reqwest::Client,
    auth: Mutex<AuthState>,
}

impl BingTranslator {
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            auth: Mutex::new(AuthState::default()),
        }
    }

    /// Свежий токен из кэша (моложе [`TOKEN_TTL`]).
    fn cached_token(&self, now: Instant) -> Option<String> {
        let guard = self.auth.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .token
            .as_ref()
            .filter(|cached| now.saturating_duration_since(cached.obtained) < TOKEN_TTL)
            .map(|cached| cached.token.clone())
    }

    fn store_token(&self, token: String, now: Instant) {
        let mut guard = self.auth.lock().unwrap_or_else(PoisonError::into_inner);
        guard.token = Some(CachedToken {
            token,
            obtained: now,
        });
    }

    fn invalidate_token(&self) {
        let mut guard = self.auth.lock().unwrap_or_else(PoisonError::into_inner);
        guard.token = None;
    }

    fn legacy_unavailable(&self) -> bool {
        self.auth
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .legacy_unavailable
    }

    fn mark_legacy_unavailable(&self) {
        let mut guard = self.auth.lock().unwrap_or_else(PoisonError::into_inner);
        guard.legacy_unavailable = true;
        guard.token = None;
    }

    /// Получить JWT Edge: из кэша (8 минут) или новым GET-запросом.
    async fn token(&self, refresh: bool) -> Result<String> {
        if !refresh
            && let Some(token) = self.cached_token(Instant::now())
        {
            return Ok(token);
        }
        let response = self
            .client
            .get(TOKEN_ENDPOINT)
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
            .header(reqwest::header::ACCEPT, "*/*")
            .send()
            .await
            .map_err(net_err)?;
        let status = response.status();
        let body = response.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(anyhow!("{}", http_error_message(status, &body)));
        }
        let token = body.trim().to_string();
        if !looks_like_jwt(&token) {
            return Err(anyhow!("{UNEXPECTED_MESSAGE}"));
        }
        self.store_token(token.clone(), Instant::now());
        Ok(token)
    }

    /// Перевод через прежний API v3 (Bearer JWT).
    ///
    /// При `HTTP 401/403` токен сбрасывается и запрос повторяется один раз с
    /// новым JWT (версия 0.73).
    async fn fetch_legacy(&self, req: &Request<'_>) -> Result<Translation> {
        let mut refreshed = false;
        loop {
            let token = self.token(refreshed).await?;
            let params = query_params(req.source, req.target);
            let body = serde_json::to_string(&[serde_json::json!({ "Text": req.text })])?;
            let response = self
                .client
                .post(LEGACY_ENDPOINT)
                .query(&params)
                .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
                .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(reqwest::header::ACCEPT, "application/json")
                .header(reqwest::header::ORIGIN, "https://bing.com")
                .header(reqwest::header::REFERER, "https://bing.com")
                .body(body)
                .send()
                .await
                .map_err(net_err)?;
            let status = response.status();
            let body = response.text().await.map_err(net_err)?;
            if matches!(
                status,
                reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
            ) && !refreshed
            {
                self.invalidate_token();
                refreshed = true;
                continue;
            }
            if !status.is_success() {
                return Err(anyhow!("{}", http_error_message(status, &body)));
            }
            return parse_response(&body);
        }
    }

    /// Перевод через актуальный неавторизованный Edge-эндпоинт.
    async fn fetch_edge(&self, req: &Request<'_>) -> Result<Translation> {
        let params = edge_query_params(req.source, req.target);
        let body = serde_json::to_string(&[req.text])?;
        let response = self
            .client
            .post(EDGE_ENDPOINT)
            .query(&params)
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::ORIGIN, "https://bing.com")
            .header(reqwest::header::REFERER, "https://bing.com/")
            .body(body)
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

    /// Перевод: сначала прежняя JWT-схема, затем актуальный Edge API.
    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        if !self.legacy_unavailable() {
            match self.fetch_legacy(&req).await {
                Ok(translation) => return Ok(translation),
                Err(e) => {
                    // JWT-эндпоинт Microsoft удалила (404) или сессия
                    // отклонена: дальше используется новый Edge API — это тот
                    // же сервис Microsoft, без переключения на других
                    // провайдеров.
                    tracing::debug!(
                        error = %super::redact_secrets(&format!("{e:#}")),
                        "Bing JWT недоступен — используется Edge translatetext"
                    );
                    self.mark_legacy_unavailable();
                }
            }
        }
        self.fetch_edge(&req).await
    }
}

impl Translator for BingTranslator {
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

    fn param<'a>(params: &'a [(&'static str, String)], key: &str) -> Option<&'a str> {
        params
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.as_str())
    }

    /// Старый API v3: при `auto` параметра `from` нет, при явном языке — есть.
    #[test]
    fn query_params_omit_from_for_auto_and_set_explicit_source() {
        let params = query_params("auto", "ru");
        assert_eq!(param(&params, "api-version"), Some("3.0"));
        assert_eq!(param(&params, "to"), Some("ru"));
        assert_eq!(param(&params, "from"), None, "auto не должен слать from");

        let params = query_params("EN", "RU");
        assert_eq!(param(&params, "from"), Some("en"));
        assert_eq!(param(&params, "to"), Some("ru"));

        // Китайский нормализуется и в параметре from.
        let params = query_params("zh-CN", "ru");
        assert_eq!(param(&params, "from"), Some("zh-Hans"));
    }

    /// Актуальный Edge-эндпоинт: `from` пустой при auto, явный — иначе.
    #[test]
    fn edge_query_params_use_empty_from_for_auto() {
        let params = edge_query_params("auto", "ru");
        assert_eq!(param(&params, "from"), Some(""));
        assert_eq!(param(&params, "to"), Some("ru"));
        assert_eq!(param(&params, "isEnterpriseClient"), Some("false"));

        let params = edge_query_params("en", "zh-TW");
        assert_eq!(param(&params, "from"), Some("en"));
        assert_eq!(param(&params, "to"), Some("zh-Hant"));
    }

    /// Нормализация кодов языков под Microsoft Translator.
    #[test]
    fn normalizes_language_codes_for_microsoft() {
        assert_eq!(normalize_lang("zh"), "zh-Hans");
        assert_eq!(normalize_lang("zh-CN"), "zh-Hans");
        assert_eq!(normalize_lang("ZH-cn"), "zh-Hans");
        assert_eq!(normalize_lang("zh-TW"), "zh-Hant");
        assert_eq!(normalize_lang("zh-HK"), "zh-Hant");
        assert_eq!(normalize_lang("EN"), "en");
        assert_eq!(normalize_lang(" ru "), "ru");
        assert_eq!(normalize_lang("ja"), "ja");
        assert_eq!(normalize_lang("de"), "de");
        assert_eq!(normalize_lang("fr"), "fr");
        assert_eq!(normalize_lang("es"), "es");
        assert_eq!(normalize_lang("ko"), "ko");
        assert_eq!(normalize_lang("uk"), "uk");
        assert_eq!(normalize_lang("bg"), "bg");
        assert_eq!(normalize_lang("auto"), "auto");
        assert_eq!(normalize_lang(""), "auto");
    }

    /// Ответ Microsoft `[{"translations":[{"text":"…","to":"ru"}]}]`.
    #[test]
    fn parses_microsoft_translation_response() {
        let body = r#"[{
            "detectedLanguage": {"language": "en", "score": 0.9},
            "translations": [{"text": "Здравствуйте, мир", "to": "ru"}]
        }]"#;
        let tr = parse_response(body).expect("ответ должен разобраться");
        assert_eq!(tr.text, "Здравствуйте, мир");
        assert_eq!(tr.detected.as_deref(), Some("en"));
        assert_eq!(tr.engine, ENGINE_NAME);

        // Ответ без detectedLanguage тоже принимается.
        let body = r#"[{"translations":[{"text":"Hello","to":"en"}]}]"#;
        let tr = parse_response(body).unwrap();
        assert_eq!(tr.text, "Hello");
        assert_eq!(tr.detected, None);
    }

    /// Ошибки Microsoft — по-русски и без сырого HTML.
    #[test]
    fn errors_are_friendly_without_html() {
        let html = "<!DOCTYPE html><html><body>blocked</body></html>";
        let msg = http_error_message(reqwest::StatusCode::TOO_MANY_REQUESTS, html);
        assert_eq!(msg, RATE_LIMIT_MESSAGE);
        let msg = http_error_message(reqwest::StatusCode::BAD_GATEWAY, html);
        assert_eq!(msg, UNEXPECTED_MESSAGE);
        assert!(!msg.contains('<'));

        let err = parse_response(html).expect_err("HTML не перевод");
        assert!(!format!("{err:#}").contains('<'));

        let err = parse_response(r#"{"error":{"code":400001,"message":"The request is invalid."}}"#)
            .expect_err("ошибка API");
        let msg = format!("{err:#}");
        assert!(msg.contains("Bing / Edge"));
        assert!(!msg.contains('<'));

        assert_eq!(
            http_error_message(reqwest::StatusCode::UNAUTHORIZED, ""),
            TOKEN_MESSAGE
        );
    }

    /// JWT-токен кэшируется на 8 минут и сбрасывается при 401/403.
    #[test]
    fn token_cache_ttl_and_jwt_shape() {
        assert!((8 * 60..=9 * 60).contains(&TOKEN_TTL.as_secs()));
        let jwt = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signature";
        assert!(looks_like_jwt(jwt));
        assert!(!looks_like_jwt("<!DOCTYPE html><html></html>"));
        assert!(!looks_like_jwt("short"));

        let translator = BingTranslator::new(reqwest::Client::new());
        let now = Instant::now();
        assert!(translator.cached_token(now).is_none());
        translator.store_token(jwt.to_string(), now);
        assert_eq!(translator.cached_token(now).as_deref(), Some(jwt));
        assert!(
            translator.cached_token(now + TOKEN_TTL).is_none(),
            "истёкший токен не должен использоваться"
        );
        translator.invalidate_token();
        assert!(translator.cached_token(now).is_none());

        assert!(!translator.legacy_unavailable());
        translator.mark_legacy_unavailable();
        assert!(translator.legacy_unavailable());
    }

    /// Оба эндпоинта — Microsoft Edge/Bing, без ключей и капчи.
    #[test]
    fn endpoints_and_engine_name_match_microsoft_edge() {
        assert_eq!(ENGINE_NAME, "Bing / Edge (бесплатный)");
        assert!(TOKEN_ENDPOINT.starts_with("https://edge.microsoft.com/"));
        assert!(LEGACY_ENDPOINT.starts_with("https://api-edge.cognitive.microsofttranslator.com/"));
        assert!(EDGE_ENDPOINT.starts_with("https://edge.microsoft.com/translate/"));
    }
}

