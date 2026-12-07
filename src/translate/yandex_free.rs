//! Yandex Translate — неофициальный бесплатный веб-эндпоинт (без API-ключа).
//!
//! Движок работает через веб-API Яндекс Переводчика (`tr.json`): API-ключ,
//! `folder_id` и регистрация не нужны. Идентификатор веб-сессии (`sid`) берётся
//! со страницы `https://yandex.ru` и кэшируется в памяти на
//! [`SESSION_TTL`] (25 минут). При ответе «сессия истекла» (`HTTP 403` или
//! `code: 403`) сессия сбрасывается и запрос повторяется один раз.
//!
//! Защита от частых запросов и сырого HTML такая же, как у бесплатного Google
//! (`google_free.rs`): браузерный `User-Agent`, короткое сообщение вместо HTML
//! и капчи, общий rate-limit 1.5 с и cooldown после `HTTP 429` в воркере.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::google_free::BROWSER_USER_AGENT;
use super::{
    cancelled, lang_code, looks_like_html, net_err, short, Request, Translation, Translator,
};

/// Веб-эндпоинт перевода Яндекса (`tr.json`).
///
/// Хост — `translate.yandex.net` (сервис бесплатного веб-перевода Яндекса).
pub const ENDPOINT: &str = "https://translate.yandex.net/api/v1/tr.json/translate";

/// Страница, с которой берётся идентификатор веб-сессии (`sid`/`id`).
pub const SESSION_PAGE: &str = "https://yandex.ru";

/// Название движка в интерфейсе, статусах и истории.
pub const ENGINE_NAME: &str = "Yandex (бесплатный)";

/// Сколько живёт кэшированный идентификатор веб-сессии.
///
/// 25 минут — внутри рекомендованного окна 20–30 минут: сессия не пересоздаётся
/// на каждый перевод, но и не успевает «протухнуть» незаметно.
pub const SESSION_TTL: Duration = Duration::from_secs(25 * 60);

/// Понятное короткое сообщение вместо сырой HTML-страницы, капчи или `HTTP 429`.
///
/// Фраза «Слишком много запросов» распознаётся воркером
/// ([`super::is_rate_limit`]) — он включает паузу автоперевода ручного окна.
pub const YANDEX_RATE_LIMIT_MESSAGE: &str =
    "Слишком много запросов к Яндекс Переводчик (HTTP 429) — подождите несколько секунд";

/// Параметр `lang` для веб-эндпоинта.
///
/// При явной паре языков — `en-ru`. При автоопределении источника (`auto`)
/// Яндекс ждёт **только целевой язык** (`ru`) и определяет исходный сам.
pub fn lang_param(source: &str, target: &str) -> String {
    let source = lang_code(source).to_ascii_lowercase();
    let target = lang_code(target).to_ascii_lowercase();
    if source == "auto" {
        target
    } else {
        format!("{source}-{target}")
    }
}

/// Query-параметры запроса к веб-эндпоинту.
///
/// `id` — `<sid>-0-0` (сессия + номер части), `srv=tr-text`,
/// `lang` — результат [`lang_param`], `format=plain`.
pub fn request_params(sid: &str, source: &str, target: &str) -> [(&'static str, String); 4] {
    [
        ("id", format!("{sid}-0-0")),
        ("srv", "tr-text".to_string()),
        ("lang", lang_param(source, target)),
        ("format", "plain".to_string()),
    ]
}

/// Код ответа из JSON веб-эндпоинта (`{"code":200,…}`).
pub fn response_code(body: &str) -> Option<i64> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("code").and_then(|c| c.as_i64()))
}

/// Текст ошибки для неуспешного HTTP-ответа (без сырого HTML).
///
/// `HTTP 429` и любая HTML-страница (в том числе капча) заменяются коротким
/// понятным сообщением. `403` без HTML означает истёкшую сессию.
pub fn http_error_message(status: reqwest::StatusCode, body: &str) -> String {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || looks_like_html(body) {
        YANDEX_RATE_LIMIT_MESSAGE.to_string()
    } else if status == reqwest::StatusCode::FORBIDDEN
        || status == reqwest::StatusCode::UNAUTHORIZED
    {
        "сессия Яндекс Переводчик истекла — повторите запрос".to_string()
    } else {
        format!("HTTP {status}: {}", short(body))
    }
}

/// Текст ошибки для ответа с `code ≠ 200` (капча, лимит, пустой перевод).
pub fn api_error_message(code: i64, body: &str) -> String {
    if code == 429 || looks_like_html(body) {
        return YANDEX_RATE_LIMIT_MESSAGE.to_string();
    }
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| short(body));
    format!("Яндекс Переводчик: {message}")
}

/// Текст ошибки для неожиданного (не JSON) успешного ответа.
pub fn unexpected_response_message(body: &str) -> String {
    if looks_like_html(body) {
        YANDEX_RATE_LIMIT_MESSAGE.to_string()
    } else {
        format!("неожиданный ответ: {}", short(body))
    }
}

/// Определённый Яндексом язык оригинала из поля `lang` (`"en-ru"` → `"en"`).
///
/// Для ответа на запрос с `lang=<target>` (автоопределение) исходный язык в
/// строке отсутствует, поэтому `detected` остаётся `None`.
pub fn detected_from_lang(lang: &str) -> Option<String> {
    let lang = lang.trim();
    let (source, _target) = lang.split_once('-')?;
    let source = source.trim();
    if source.is_empty() {
        None
    } else {
        Some(source.to_ascii_lowercase())
    }
}

/// Разобрать JSON-ответ веб-эндпоинта
/// `{"code":200,"lang":"en-ru","text":["…"]}`.
///
/// Элементы `text` — переведённые строки: несколько фрагментов склеиваются
/// через `\n` (Яндекс возвращает по элементу на строку исходного текста).
pub fn parse_response(body: &str) -> Result<Translation> {
    if looks_like_html(body) {
        return Err(anyhow!("{YANDEX_RATE_LIMIT_MESSAGE}"));
    }
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| anyhow!("{}", unexpected_response_message(body)))?;
    let code = value.get("code").and_then(|c| c.as_i64()).unwrap_or(200);
    if code != 200 {
        return Err(anyhow!("{}", api_error_message(code, body)));
    }
    let parts: Vec<&str> = value
        .get("text")
        .and_then(|t| t.as_array())
        .ok_or_else(|| anyhow!("{}", unexpected_response_message(body)))?
        .iter()
        .filter_map(|part| part.as_str())
        .collect();
    if parts.is_empty() {
        return Err(anyhow!("пустой перевод"));
    }
    let text = parts.join("\n");
    if text.trim().is_empty() {
        return Err(anyhow!("пустой перевод"));
    }
    let detected = value
        .get("lang")
        .and_then(|l| l.as_str())
        .and_then(detected_from_lang);
    Ok(Translation {
        text,
        detected,
        engine: ENGINE_NAME.to_string(),
    })
}

/// Свеж ли кэшированный идентификатор сессии (чистая функция для тестов).
pub fn session_is_fresh(now: Instant, obtained: Option<Instant>) -> bool {
    obtained.is_some_and(|at| now.saturating_duration_since(at) < SESSION_TTL)
}

/// Запасной идентификатор запроса: 32 hex-символа (UUID без дефисов).
///
/// Веб-эндпоинт принимает сгенерированный клиентом `id`; он используется, если
/// страница Яндекса не отдала `sid` (нет сети, изменилась разметка). Поэтому
/// перевод продолжает работать без API-ключа.
pub fn generated_request_id() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut first = RandomState::new().build_hasher();
    first.write_u128(seed);
    let mut second = RandomState::new().build_hasher();
    second.write_u128(seed.rotate_left(64) ^ 0x9E37_79B9_7F4A_7C15);
    format!("{:016x}{:016x}", first.finish(), second.finish())
}

/// Правдоподобный ли идентификатор сессии (hex/цифры/`._-`, 16–64 символа).
fn is_plausible_sid(sid: &str) -> bool {
    (16..=64).contains(&sid.len())
        && sid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Достать `sid`/`session_id` из HTML/JSON страницы Яндекса (чистая функция).
pub fn extract_sid(body: &str) -> Option<String> {
    const KEYS: [&str; 4] = [
        "\"session_id\":\"",
        "\"sessionId\":\"",
        "\"sid\":\"",
        "sid=",
    ];
    for key in KEYS {
        if let Some(pos) = body.find(key) {
            let rest = &body[pos + key.len()..];
            let end = rest
                .find(['"', '&', ';', '<', ' ', '\'', '\\'])
                .unwrap_or(rest.len());
            let sid = rest[..end].trim();
            if is_plausible_sid(sid) {
                return Some(sid.to_string());
            }
        }
    }
    None
}

/// Кэшированная веб-сессия: идентификатор и момент получения.
struct CachedSession {
    sid: String,
    obtained: Instant,
}

/// Движок «Yandex (бесплатный)»: кэшированный HTTP-клиент + кэш веб-сессии.
pub struct YandexFreeTranslator {
    client: reqwest::Client,
    session: Mutex<Option<CachedSession>>,
}

impl YandexFreeTranslator {
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            session: Mutex::new(None),
        }
    }

    /// Свежий `sid` из памяти, если он не старше [`SESSION_TTL`].
    fn cached_sid(&self, now: Instant) -> Option<String> {
        let guard = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .as_ref()
            .filter(|cached| session_is_fresh(now, Some(cached.obtained)))
            .map(|cached| cached.sid.clone())
    }

    /// Сохранить `sid` в памяти на [`SESSION_TTL`].
    fn store_sid(&self, sid: String, now: Instant) {
        let mut guard = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(CachedSession { sid, obtained: now });
    }

    /// Сбросить кэш: следующий запрос получит новую сессию.
    fn invalidate_sid(&self) {
        let mut guard = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = None;
    }

    /// Получить `sid` со страницы Яндекса.
    async fn fetch_session_id(&self) -> Result<String> {
        let response = self
            .client
            .get(SESSION_PAGE)
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
            .header(
                reqwest::header::ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, "ru,en;q=0.8")
            .send()
            .await
            .map_err(net_err)?;
        let status = response.status();
        if !status.is_success() {
            return Err(anyhow!("HTTP {status}"));
        }
        let body = response.text().await.map_err(net_err)?;
        extract_sid(&body).ok_or_else(|| anyhow!("веб-сессия не найдена"))
    }

    /// `sid` на время сессии: из памяти, иначе со страницы/фолбэк.
    async fn session_id(&self, refresh: bool) -> String {
        let now = Instant::now();
        if !refresh
            && let Some(sid) = self.cached_sid(now)
        {
            return sid;
        }
        let sid = match self.fetch_session_id().await {
            Ok(sid) => sid,
            Err(e) => {
                // Сеть/разметка недоступны — используем сгенерированный id:
                // веб-эндпоинт принимает его как идентификатор запроса.
                tracing::warn!("yandex_free: веб-сессия недоступна ({e:#}), беру запросный id");
                generated_request_id()
            }
        };
        self.store_sid(sid.clone(), Instant::now());
        sid
    }

    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        // Одна повторная попытка после сброса истёкшей сессии.
        let mut refreshed = false;
        loop {
            let sid = self.session_id(refreshed).await;
            let params = request_params(&sid, req.source, req.target);
            let response = self
                .client
                .post(ENDPOINT)
                .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
                .header(reqwest::header::ACCEPT, "*/*")
                .header(reqwest::header::ACCEPT_LANGUAGE, "ru,en;q=0.8")
                .header(reqwest::header::REFERER, "https://translate.yandex.net/")
                .query(&params)
                .form(&[("text", req.text)])
                .send()
                .await
                .map_err(net_err)?;

            let status = response.status();
            let body = response.text().await.map_err(net_err)?;
            if status.is_success() {
                match parse_response(&body) {
                    Ok(tr) => return Ok(tr),
                    Err(e) => {
                        // `code: 401/403` в успешном HTTP-ответе — истёкшая сессия.
                        if !refreshed && matches!(response_code(&body), Some(401 | 403)) {
                            self.invalidate_sid();
                            refreshed = true;
                            continue;
                        }
                        return Err(e);
                    }
                }
            }

            // `HTTP 403/401` без HTML — тоже истёкшая сессия: обновляем один раз.
            // HTML (капча) сюда не относится — он сразу даёт короткое сообщение.
            let expired = matches!(
                status,
                reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::UNAUTHORIZED
            ) && !looks_like_html(&body);
            if !refreshed && expired {
                self.invalidate_sid();
                refreshed = true;
                continue;
            }
            return Err(anyhow!("{}", http_error_message(status, &body)));
        }
    }
}

impl Translator for YandexFreeTranslator {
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

    const HTML_BODY: &str = "<!DOCTYPE html><html><head><title>captcha</title></head>\
<body>Are you a robot?</body></html>";

    /// Явная пара языков — `en-ru`, автоопределение — только целевой язык.
    #[test]
    fn lang_param_encodes_explicit_pair_and_auto() {
        assert_eq!(lang_param("en", "ru"), "en-ru");
        assert_eq!(lang_param(" EN ", " RU "), "en-ru");
        assert_eq!(lang_param("auto", "ru"), "ru");
        assert_eq!(lang_param("", "ru"), "ru");
        assert_eq!(lang_param("auto", "en"), "en");
    }

    /// Параметры запроса: `id=<sid>-0-0`, `srv=tr-text`, `lang`, `format=plain`.
    #[test]
    fn request_params_match_the_web_endpoint_contract() {
        let params = request_params("sid123", "auto", "ru");
        let get = |key: &str| {
            params
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(get("id"), Some("sid123-0-0"));
        assert_eq!(get("srv"), Some("tr-text"));
        assert_eq!(get("lang"), Some("ru"));
        assert_eq!(get("format"), Some("plain"));
        assert_eq!(params.len(), 4);
        assert!(ENDPOINT.starts_with("https://"));
        assert!(ENDPOINT.ends_with("/tr.json/translate"));

        let params = request_params("abc", "en", "ru");
        let lang = params.iter().find(|(name, _)| *name == "lang").unwrap();
        assert_eq!(lang.1, "en-ru");
    }

    /// JSON-ответ `{"code":200,"lang":"en-ru","text":["…"]}` разбирается.
    #[test]
    fn parses_successful_json_response() {
        let body = r#"{"code":200,"lang":"en-ru","text":["Hello world"]}"#;
        let tr = parse_response(body).expect("ответ должен разобраться");
        assert_eq!(tr.text, "Hello world");
        assert_eq!(tr.detected.as_deref(), Some("en"));
        assert_eq!(tr.engine, ENGINE_NAME);

        // Несколько строк исходника — элементы `text` склеиваются через `\n`.
        let body = r#"{"code":200,"lang":"en-ru","text":["Hello","world"]}"#;
        let tr = parse_response(body).expect("ответ должен разобраться");
        assert_eq!(tr.text, "Hello\nworld");

        // Автоопределение: `lang` без пары — исходный язык не определён.
        let body = r#"{"code":200,"lang":"ru","text":["Привет"]}"#;
        let tr = parse_response(body).unwrap();
        assert_eq!(tr.detected, None);
        assert_eq!(tr.text, "Привет");
    }

    /// Ошибка/капча без сырого HTML: короткое сообщение, 429 распознаётся.
    #[test]
    fn captcha_and_rate_limit_errors_never_leak_html() {
        let msg = api_error_message(429, HTML_BODY);
        assert_eq!(msg, YANDEX_RATE_LIMIT_MESSAGE);
        assert!(!msg.contains('<'));
        assert!(!msg.contains("DOCTYPE"));
        assert!(msg.contains("429"));
        assert!(super::super::is_rate_limit(&msg));

        let msg = http_error_message(reqwest::StatusCode::TOO_MANY_REQUESTS, HTML_BODY);
        assert_eq!(msg, YANDEX_RATE_LIMIT_MESSAGE);
        assert!(!msg.contains("<html"));

        // HTML с другим статусом тоже очищается.
        let msg = http_error_message(reqwest::StatusCode::BAD_GATEWAY, HTML_BODY);
        assert_eq!(msg, YANDEX_RATE_LIMIT_MESSAGE);
        let msg = unexpected_response_message(HTML_BODY);
        assert_eq!(msg, YANDEX_RATE_LIMIT_MESSAGE);

        // Успешный HTTP с HTML-телом не превращается в перевод.
        let err = format!("{:#}", parse_response(HTML_BODY).unwrap_err());
        assert!(!err.contains('<'), "в ошибке остался HTML: {err}");
        assert!(super::super::is_rate_limit(&err));
    }

    /// Обычные ошибки сохраняют короткую диагностику без HTML.
    #[test]
    fn plain_api_errors_stay_short() {
        let body = r#"{"code":403,"message":"Session expired"}"#;
        let msg = api_error_message(403, body);
        assert!(msg.contains("Session expired"));
        assert!(!msg.contains('<'));
        assert_eq!(response_code(body), Some(403));

        let msg = http_error_message(reqwest::StatusCode::BAD_REQUEST, "bad input");
        assert_eq!(msg, "HTTP 400 Bad Request: bad input");
    }

    /// `sid` достаётся со страницы Яндекса и проверяется по формату.
    #[test]
    fn extracts_a_plausible_session_id() {
        let html = r#"<script>window.Ya={ "session_id":"abcDEF0123456789xyz" };</script>"#;
        assert_eq!(extract_sid(html), Some("abcDEF0123456789xyz".to_string()));
        let html = r#"<a href="https://yandex.ru/?sid=0123456789abcdef0123456789abcdef">x</a>"#;
        assert_eq!(
            extract_sid(html),
            Some("0123456789abcdef0123456789abcdef".to_string())
        );
        assert_eq!(extract_sid("<html><body>нет сессии</body></html>"), None);
        // Слишком короткая строка не принимается за сессию.
        assert_eq!(extract_sid(r#""sid":"short""#), None);
    }

    /// Время жизни сессии — 20–30 минут, свежесть считается по времени.
    #[test]
    fn session_id_ttl_is_twenty_to_thirty_minutes() {
        assert!((20 * 60..=30 * 60).contains(&SESSION_TTL.as_secs()));
        let now = Instant::now();
        assert!(session_is_fresh(now, Some(now)));
        let five_minutes = now.checked_sub(Duration::from_secs(5 * 60)).unwrap();
        assert!(session_is_fresh(now, Some(five_minutes)));
        let stale = now
            .checked_sub(SESSION_TTL + Duration::from_secs(1))
            .unwrap();
        assert!(!session_is_fresh(now, Some(stale)));
        assert!(!session_is_fresh(now, None));
    }

    /// Запасной идентификатор запроса — 32 hex-символа, каждый раз новый.
    #[test]
    fn generated_request_id_is_random_hex() {
        let a = generated_request_id();
        let b = generated_request_id();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(b.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    /// Разбор поля `lang`: исходный язык только при явной паре.
    #[test]
    fn detected_language_comes_from_the_lang_pair() {
        assert_eq!(detected_from_lang("en-ru").as_deref(), Some("en"));
        assert_eq!(detected_from_lang("EN-RU").as_deref(), Some("en"));
        assert_eq!(detected_from_lang("ru"), None);
        assert_eq!(detected_from_lang(""), None);
    }

    /// Движок публикует понятное имя и попадает под общий rate-limit.
    #[test]
    fn engine_name_is_the_russian_free_label() {
        assert_eq!(ENGINE_NAME, "Yandex (бесплатный)");
        assert!(
            YANDEX_RATE_LIMIT_MESSAGE.contains("Слишком много запросов"),
            "сообщение должно включать паузу в воркере"
        );
    }
}

