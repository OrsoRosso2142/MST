//! Yandex Translate — неофициальный бесплатный веб-эндпоинт (без API-ключа).
//!
//! Движок работает через веб-API Яндекс Переводчика (`tr.json`): API-ключ,
//! `folder_id` и регистрация не нужны. При открытии страницы переводчика
//! (`https://translate.yandex.ru/`) Яндекс выдаёт куки (`yandexuid`, `yuidss`)
//! и кладёт реальный `SID` в HTML/скрипты страницы. Запросы идут через
//! браузерный клиент `wreq` с TLS/HTTP2-отпечатком Chrome
//! (`proxy::build_browser_client`): куки (`cookie_store(true)`) и редиректы
//! браузера сохраняются, а `SID` кэшируется в памяти на
//! [`SESSION_TTL`] (25 минут). При ответе «сессия истекла» (`HTTP 403` или
//! `code: 403`) сессия сбрасывается и запрос повторяется один раз (версия
//! 0.65.1).
//!
//! Если `SID` не найден (Яндекс показал SmartCaptcha/капчу или изменил
//! разметку), возвращается понятное сообщение [`CAPTCHA_MESSAGE`] — фейковый
//! случайный `id` больше не подставляется.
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
    browser_net_err, cancelled, lang_code, looks_like_html, short, Request, Translation, Translator,
};

/// Веб-эндпоинт перевода Яндекса (`tr.json`).
///
/// Хост — `translate.yandex.net` (сервис бесплатного веб-перевода Яндекса).
pub const ENDPOINT: &str = "https://translate.yandex.net/api/v1/tr.json/translate";

/// Главная страница Яндекс Переводчика: оттуда берутся куки и реальный `SID`.
pub const SESSION_PAGE: &str = "https://translate.yandex.ru/";

/// Источник для заголовков `Origin` и `Referer` POST-запроса.
pub const YANDEX_ORIGIN: &str = "https://yandex.ru";

/// Браузерный `Accept-Language` — как у обычного клиента Яндекс Переводчика.
pub const BROWSER_ACCEPT_LANGUAGE: &str = "ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7";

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

/// Сообщение, если Яндекс не отдал `SID` (SmartCaptcha/капча или смена разметки).
pub const CAPTCHA_MESSAGE: &str =
    "Яндекс Переводчик запросил проверку (капчу) — попробуйте позже или выберите другой движок";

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
/// `lang` — результат [`lang_param`], `reason=auto`, `format=plain`.
pub fn request_params(sid: &str, source: &str, target: &str) -> [(&'static str, String); 5] {
    [
        ("id", format!("{sid}-0-0")),
        ("srv", "tr-text".to_string()),
        ("lang", lang_param(source, target)),
        ("reason", "auto".to_string()),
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
/// понятным сообщением. `403`/`401` после обновления сессии означает, что
/// Яндекс отклонил запрос (капча/блокировка) — выводится [`CAPTCHA_MESSAGE`].
pub fn http_error_message(status: wreq::StatusCode, body: &str) -> String {
    if status == wreq::StatusCode::TOO_MANY_REQUESTS || looks_like_html(body) {
        YANDEX_RATE_LIMIT_MESSAGE.to_string()
    } else if status == wreq::StatusCode::FORBIDDEN
        || status == wreq::StatusCode::UNAUTHORIZED
    {
        CAPTCHA_MESSAGE.to_string()
    } else {
        format!("HTTP {status}: {}", short(body))
    }
}

/// Текст ошибки для ответа с `code ≠ 200` (капча, лимит, пустой перевод).
pub fn api_error_message(code: i64, body: &str) -> String {
    if code == 429 || looks_like_html(body) {
        return YANDEX_RATE_LIMIT_MESSAGE.to_string();
    }
    if code == 401 || code == 403 {
        return CAPTCHA_MESSAGE.to_string();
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

/// Похожа ли страница на проверку SmartCaptcha/капчу.
///
/// Яндекс при подозрительной активности отдаёт страницу проверки вместо
/// переводчика. Такая страница очищается до короткого сообщения
/// [`CAPTCHA_MESSAGE`] и в интерфейс не попадает (версия 0.65.1).
pub fn looks_like_captcha(body: &str) -> bool {
    let head: String = body
        .chars()
        .take(200_000)
        .collect::<String>()
        .to_lowercase();
    [
        "smartcaptcha",
        "showcaptcha",
        "checkcaptcha",
        "captcha-form",
        "captcha-page",
        "верификация",
    ]
    .iter()
    .any(|marker| head.contains(marker))
}

/// Правдоподобный ли идентификатор сессии (hex/цифры/`._-`, 16–128 символов).
///
/// Реальный `SID` Яндекс Переводчика — длинная hex-подобная строка, иногда
/// склеенная из нескольких частей. Слишком короткие и «мусорные» значения
/// отбрасываются.
fn is_plausible_sid(sid: &str) -> bool {
    (16..=128).contains(&sid.len())
        && sid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Прочитать JS-строку в одинарных или двойных кавычках, возможно склеенную
/// через `+`: `'part1' + 'part2'` → `part1part2` (Яндекс иногда разбивает `SID`).
fn parse_js_string(rest: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = rest.trim_start();
    loop {
        let quote = rest.chars().next()?;
        if quote != '\'' && quote != '"' {
            return None;
        }
        let body = &rest[1..];
        let end = body.find(quote)?;
        out.push_str(&body[..end]);
        rest = body[end + 1..].trim_start();
        if let Some(tail) = rest.strip_prefix('+') {
            rest = tail.trim_start();
            continue;
        }
        break;
    }
    Some(out)
}

/// Достать реальный `SID` из HTML/скриптов страницы Яндекс Переводчика.
///
/// Поддерживаются форматы `SID: '...'`, `"SID":"..."`, `sid: '...'`,
/// `"session_id":"..."` и конкатенация частей `'...' + '...'`. Кукам и
/// `sid=` в query тоже уделено внимание.
pub fn extract_sid(body: &str) -> Option<String> {
    const JS_KEYS: [&str; 9] = [
        "\"SID\":",
        "SID:",
        "SID :",
        "SID=",
        "sid:",
        "sid :",
        "\"sid\":",
        "\"session_id\":",
        "\"sessionId\":",
    ];
    for key in JS_KEYS {
        if let Some(pos) = body.find(key) {
            let rest = &body[pos + key.len()..];
            if let Some(sid) = parse_js_string(rest)
                && is_plausible_sid(&sid)
            {
                return Some(sid);
            }
        }
    }
    // `sid=` в query-строке или cookie (значение без кавычек).
    if let Some(pos) = body.find("sid=") {
        let rest = &body[pos + 4..];
        let end = rest
            .find(['&', ';', '<', ' ', '\'', '"', '\\'])
            .unwrap_or(rest.len());
        let sid = rest[..end].trim();
        if is_plausible_sid(sid) {
            return Some(sid.to_string());
        }
    }
    None
}

/// Кэшированная веб-сессия: идентификатор и момент получения.
struct CachedSession {
    sid: String,
    obtained: Instant,
}

/// Движок «Yandex (бесплатный)»: кэшированный браузерный HTTP-клиент с
/// TLS-отпечатком Chrome + кэш веб-сессии.
pub struct YandexFreeTranslator {
    client: wreq::Client,
    session: Mutex<Option<CachedSession>>,
}

impl YandexFreeTranslator {
    pub fn new(client: wreq::Client) -> Self {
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

    /// Получить `SID` и куки со страницы Яндекс Переводчика.
    ///
    /// Клиент хранит cookies (`.cookie_store(true)`), поэтому `yandexuid`/
    /// `yuidss`, выданные при этом GET-запросе, автоматически уйдут в POST.
    async fn fetch_session_id(&self) -> Result<String> {
        let response = self
            .client
            .get(SESSION_PAGE)
            .header(wreq::header::USER_AGENT, BROWSER_USER_AGENT)
            .header(
                wreq::header::ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(wreq::header::ACCEPT_LANGUAGE, BROWSER_ACCEPT_LANGUAGE)
            .send()
            .await
            .map_err(browser_net_err)?;
        let status = response.status();
        if !status.is_success() {
            return Err(anyhow!("{}", http_error_message(status, "")));
        }
        // Итоговый URL после редиректов: `showcaptchafast` — страница проверки.
        let captcha_redirect = response.url().as_str().contains("showcaptcha");
        let body = response.text().await.map_err(browser_net_err)?;
        // Сначала ищем реальный SID: если страница переводчика его отдала,
        // капча-маркеры в её скриптах не мешают переводу.
        if let Some(sid) = extract_sid(&body) {
            return Ok(sid);
        }
        if captcha_redirect || looks_like_captcha(&body) {
            tracing::warn!("yandex_free: Яндекс показал SmartCaptcha вместо страницы переводчика");
        }
        Err(anyhow!("{CAPTCHA_MESSAGE}"))
    }

    /// `SID` на время сессии: из памяти, иначе со страницы переводчика.
    async fn session_id(&self, refresh: bool) -> Result<String> {
        let now = Instant::now();
        if !refresh
            && let Some(sid) = self.cached_sid(now)
        {
            return Ok(sid);
        }
        let sid = self.fetch_session_id().await?;
        self.store_sid(sid.clone(), Instant::now());
        Ok(sid)
    }

    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        // Одна повторная попытка после сброса истёкшей сессии.
        let mut refreshed = false;
        loop {
            let sid = self.session_id(refreshed).await?;
            let params = request_params(&sid, req.source, req.target);
            let response = self
                .client
                .post(ENDPOINT)
                .header(wreq::header::USER_AGENT, BROWSER_USER_AGENT)
                .header(wreq::header::ACCEPT, "*/*")
                .header(wreq::header::ACCEPT_LANGUAGE, BROWSER_ACCEPT_LANGUAGE)
                // Браузерные заголовки веб-клиента Яндекс Переводчика
                // (версия 0.65.1): без Origin/Referer `tr.json` отклоняет сессию.
                .header(wreq::header::ORIGIN, YANDEX_ORIGIN)
                .header(wreq::header::REFERER, YANDEX_ORIGIN)
                .header("X-Requested-With", "XMLHttpRequest")
                .query(&params)
                .form(&[("text", req.text)])
                .send()
                .await
                .map_err(browser_net_err)?;

            let status = response.status();
            let body = response.text().await.map_err(browser_net_err)?;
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
                wreq::StatusCode::FORBIDDEN | wreq::StatusCode::UNAUTHORIZED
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

    /// Параметры запроса: `id=<sid>-0-0`, `srv=tr-text`, `lang`, `reason=auto`,
    /// `format=plain`.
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
        assert_eq!(get("reason"), Some("auto"));
        assert_eq!(get("format"), Some("plain"));
        assert_eq!(params.len(), 5);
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

        let msg = http_error_message(wreq::StatusCode::TOO_MANY_REQUESTS, HTML_BODY);
        assert_eq!(msg, YANDEX_RATE_LIMIT_MESSAGE);
        assert!(!msg.contains("<html"));

        // HTML с другим статусом тоже очищается.
        let msg = http_error_message(wreq::StatusCode::BAD_GATEWAY, HTML_BODY);
        assert_eq!(msg, YANDEX_RATE_LIMIT_MESSAGE);
        let msg = unexpected_response_message(HTML_BODY);
        assert_eq!(msg, YANDEX_RATE_LIMIT_MESSAGE);

        // Успешный HTTP с HTML-телом не превращается в перевод.
        let err = format!("{:#}", parse_response(HTML_BODY).unwrap_err());
        assert!(!err.contains('<'), "в ошибке остался HTML: {err}");
        assert!(super::super::is_rate_limit(&err));
    }

    /// 403/401 после обновления сессии — подсказка про капчу, а не сырой HTML.
    #[test]
    fn rejected_session_points_to_captcha() {
        assert_eq!(
            api_error_message(403, r#"{"code":403,"message":"Session expired"}"#),
            CAPTCHA_MESSAGE
        );
        assert_eq!(
            http_error_message(wreq::StatusCode::UNAUTHORIZED, ""),
            CAPTCHA_MESSAGE
        );
        assert_eq!(response_code(r#"{"code":403}"#), Some(403));
        assert!(!CAPTCHA_MESSAGE.is_empty());
        assert!(!CAPTCHA_MESSAGE.contains('<'));

        let msg = http_error_message(wreq::StatusCode::BAD_REQUEST, "bad input");
        assert_eq!(msg, "HTTP 400 Bad Request: bad input");
    }

    /// Реальный `SID` достаётся из разных форматов страницы, включая склейку
    /// частей `'part1' + 'part2'` (версия 0.65.1).
    #[test]
    fn extracts_sid_in_script_formats_and_concatenation() {
        let html = r#"<script>window.Ya={ "SID":"abcDEF0123456789xyz" };</script>"#;
        assert_eq!(extract_sid(html), Some("abcDEF0123456789xyz".to_string()));

        let html = r#"<script>window.Ya.SID: 'abcdef0123456789abcdef';</script>"#;
        assert_eq!(extract_sid(html), Some("abcdef0123456789abcdef".to_string()));

        let html = r#"<script>var sid: "0123456789abcdef0123";</script>"#;
        assert_eq!(extract_sid(html), Some("0123456789abcdef0123".to_string()));

        // Яндекс иногда разбивает строку: `'...' + '...'`.
        let html = "<script>SID: 'abcdef0123456789' + 'abcdef0123456789';</script>";
        assert_eq!(
            extract_sid(html),
            Some("abcdef0123456789abcdef0123456789".to_string())
        );
        let html = "<script>SID: \"abcdef0123456789\" +\n  \"abcdef0123456789\";</script>";
        assert_eq!(
            extract_sid(html),
            Some("abcdef0123456789abcdef0123456789".to_string())
        );

        // `sid` в query/cookie страницы.
        let html = r#"<a href="https://yandex.ru/?sid=0123456789abcdef0123456789abcdef">x</a>"#;
        assert_eq!(
            extract_sid(html),
            Some("0123456789abcdef0123456789abcdef".to_string())
        );

        assert_eq!(extract_sid("<html><body>нет сессии</body></html>"), None);
        // Слишком короткая строка не принимается за сессию.
        assert_eq!(extract_sid(r#""sid":"short""#), None);
    }

    /// SmartCaptcha-страница распознаётся, `SID` с неё не извлекается, а
    /// пользователь получает понятное сообщение (версия 0.65.1).
    #[test]
    fn smartcaptcha_page_is_detected_without_a_sid() {
        let captcha = r#"<!DOCTYPE html><html><body>
            <div class="SmartCaptcha"><form id="captcha-form"></form></div>
            </body></html>"#;
        assert!(looks_like_captcha(captcha));
        assert_eq!(extract_sid(captcha), None);
        // Реальная страница проверки Яндекса (`showcaptchafast`) — «Верификация».
        assert!(looks_like_captcha(
            "<html><head><title>Верификация</title></head><body></body></html>"
        ));
        assert!(!looks_like_captcha(
            r#"<script>window.Ya={ "SID":"abcDEF0123456789xyz" };</script>"#
        ));

        assert!(CAPTCHA_MESSAGE.contains("капч"));
        assert!(!CAPTCHA_MESSAGE.contains('<'));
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

    /// Движок публикует понятное имя, использует страницу переводчика для SID
    /// и попадает под общий rate-limit.
    #[test]
    fn engine_name_and_session_page_match_the_free_endpoint() {
        assert_eq!(ENGINE_NAME, "Yandex (бесплатный)");
        assert!(SESSION_PAGE.starts_with("https://translate.yandex"));
        assert_eq!(YANDEX_ORIGIN, "https://yandex.ru");
        assert!(BROWSER_ACCEPT_LANGUAGE.contains("ru-RU"));
        assert!(
            YANDEX_RATE_LIMIT_MESSAGE.contains("Слишком много запросов"),
            "сообщение должно включать паузу в воркере"
        );
    }
}

