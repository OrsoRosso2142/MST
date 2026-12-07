//! SOCKS5 proxy handling: safe `socks5h://` URL construction and per-engine
//! client creation.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use wreq_util::{Emulation, EmulationOption};

use super::EngineKind;
use crate::config::ProxyConfig;

/// RFC 3986 percent-encoding for URL userinfo (unreserved characters pass
/// through; everything else becomes `%XX`).
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        let c = byte as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') {
            out.push(c);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// Build `socks5h://user:pass@host:port` (credentials percent-encoded).
///
/// `socks5h` is mandatory so DNS resolution happens on the proxy side.
pub fn build_socks_url(cfg: &ProxyConfig, password: &str) -> Result<String> {
    let host = cfg.host.trim();
    if host.is_empty() {
        bail!("не задан хост прокси");
    }
    if cfg.port == 0 {
        bail!("не задан порт прокси");
    }
    let user = cfg.username.trim();
    if user.is_empty() {
        Ok(format!("socks5h://{host}:{}", cfg.port))
    } else {
        Ok(format!(
            "socks5h://{}:{}@{host}:{}",
            percent_encode(user),
            percent_encode(password),
            cfg.port
        ))
    }
}

/// Маска учётных данных в URL прокси: `socks5h://user:***@host:port`.
///
/// Пароль никогда не попадает в сообщения об ошибках и логи: ошибки
/// построения прокси содержат только замаскированный адрес.
pub fn mask_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return "<прокси>".to_string();
    };
    let Some((userinfo, host)) = rest.rsplit_once('@') else {
        return format!("{scheme}://{rest}");
    };
    let user = userinfo.split_once(':').map_or(userinfo, |(user, _)| user);
    format!("{scheme}://{user}:***@{host}")
}

/// Replace every occurrence of the password (raw or percent-encoded) with
/// `***`, so even a third-party error message cannot leak it.
fn sanitize(text: &str, password: &str) -> String {
    let mut out = text.to_string();
    for secret in [password.to_string(), percent_encode(password)] {
        if !secret.is_empty() {
            out = out.replace(&secret, "***");
        }
    }
    out
}

/// `reqwest::Proxy` из настроек; в тексте ошибки — только маскированный адрес.
fn proxy_from(cfg: &ProxyConfig, password: &str) -> Result<reqwest::Proxy> {
    let url = build_socks_url(cfg, password)?;
    let masked = mask_credentials(&url);
    reqwest::Proxy::all(&url).map_err(|e| {
        anyhow::anyhow!("некорректный адрес прокси {masked}: {}", sanitize(&e.to_string(), password))
    })
}

/// Fingerprint of the proxy settings, including the (hashed) password.
///
/// The worker keeps one HTTP client per session; a change of any proxy field —
/// or of the password — must invalidate it. The raw password never appears in
/// the fingerprint.
pub fn fingerprint(cfg: &ProxyConfig, password: &str) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        cfg.enabled,
        cfg.host.trim(),
        cfg.port,
        cfg.username.trim(),
        cfg.engines.join(","),
        super::cache::sha256_hex(password),
    )
}

/// Build an HTTP client, routing the given engine through the proxy when it is
/// enabled and the engine is in the proxy's engine list.
///
/// Клиент создаётся с включённым хранилищем cookies (версия 0.65.1): бесплатный
/// веб-движок Yandex получает `yandexuid`/`yuidss` при открытии страницы
/// переводчика, и эти куки обязаны автоматически уходить в последующих
/// POST-запросах к `tr.json` — без них Яндекс отвечает `HTTP 403`.
pub fn build_client(
    proxy: &ProxyConfig,
    password: &str,
    engine: EngineKind,
) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .cookie_store(true);
    if proxy.enabled && proxy.engines.iter().any(|e| e == engine.id()) {
        builder = builder.proxy(proxy_from(proxy, password)?);
    }
    builder.build().context("build http client")
}

/// Профиль браузера для эмуляции TLS/JA3/JA4 и HTTP/2 (версия 0.7.2).
///
/// `Chrome136` из `wreq-util`: TLS-шифры, ALPN, кривые, порядок расширений и
/// HTTP/2 SETTINGS/приоритеты совпадают с актуальным настольным Chrome.
pub const BROWSER_EMULATION: &str = "Chrome136";

/// Нужен ли прокси браузерному клиенту.
///
/// Один браузерный клиент обслуживает оба бесплатных веб-движка
/// (`google_free`, `yandex_free`), поэтому прокси применяется, если в списке
/// движков прокси выбран хотя бы один из них.
fn browser_proxy_enabled(cfg: &ProxyConfig) -> bool {
    cfg.enabled
        && cfg
            .engines
            .iter()
            .any(|engine| engine == "google_free" || engine == "yandex_free")
}

/// `wreq::Proxy` из настроек; в тексте ошибки — только маскированный адрес.
fn browser_proxy_from(cfg: &ProxyConfig, password: &str) -> Result<wreq::Proxy> {
    let url = build_socks_url(cfg, password)?;
    let masked = mask_credentials(&url);
    wreq::Proxy::all(url.as_str()).map_err(|e| {
        anyhow::anyhow!(
            "некорректный адрес прокси {masked}: {}",
            sanitize(&e.to_string(), password)
        )
    })
}

/// HTTP-клиент с TLS/HTTP2-отпечатком браузера Chrome для бесплатных движков.
///
/// Использует `wreq` + `wreq-util` (`Emulation::Chrome136`): TLS-шифры, ALPN,
/// JA3/JA4 и порядок HTTP/2-фреймов такие же, как у настольного Chrome, поэтому
/// Google и Яндекс не принимают запрос за автоматический. Включены хранилище
/// cookies (нужно для `yandexuid`/`yuidss`), gzip/brotli, редиректы (как у
/// браузера) и SOCKS5-прокси. Пароль прокси в ошибках маскируется.
pub fn build_browser_client(
    cfg: &ProxyConfig,
    password: Option<&str>,
) -> Result<wreq::Client> {
    let password = password.unwrap_or("");
    let profile = EmulationOption::builder()
        .emulation(Emulation::Chrome136)
        .build();
    let mut builder = wreq::Client::builder()
        .emulation(profile)
        .cookie_store(true)
        // В отличие от reqwest, wreq по умолчанию не следует редиректам;
        // браузер их выполняет (в том числе yandex.ru → переводчик).
        .redirect(wreq::redirect::Policy::limited(10))
        .timeout(Duration::from_secs(10));
    if browser_proxy_enabled(cfg) {
        builder = builder.proxy(browser_proxy_from(cfg, password)?);
    }
    builder
        .build()
        .context("build browser http client (Chrome emulation)")
}

/// Build a client that always uses the proxy (for "Проверить прокси").
pub fn build_proxy_client(proxy: &ProxyConfig, password: &str) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .proxy(proxy_from(proxy, password)?)
        .build()
        .context("build proxied http client")
}

/// Клиент для загрузки моделей OCR: прокси применяется всегда, когда он включён
/// (список движков здесь не важен), таймаут задаётся вызывающей стороной.
pub fn build_download_client(
    proxy: &ProxyConfig,
    password: &str,
    timeout: Duration,
) -> Result<reqwest::blocking::Client> {
    let mut builder = reqwest::blocking::Client::builder().timeout(timeout);
    if proxy.enabled {
        builder = builder.proxy(proxy_from(proxy, password)?);
    }
    builder.build().context("build download client")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(host: &str, user: &str) -> ProxyConfig {
        ProxyConfig {
            enabled: true,
            host: host.to_string(),
            port: 1080,
            username: user.to_string(),
            engines: vec!["google_free".to_string()],
        }
    }

    /// Acceptance test from the spec: password `p@ss:w/rd#1%`.
    #[test]
    fn percent_encodes_special_password() {
        assert_eq!(percent_encode("p@ss:w/rd#1%"), "p%40ss%3Aw%2Frd%231%25");
    }

    #[test]
    fn socks_url_with_credentials() {
        let c = cfg("127.0.0.1", "my user");
        let url = build_socks_url(&c, "p@ss:w/rd#1%").unwrap();
        assert_eq!(
            url,
            "socks5h://my%20user:p%40ss%3Aw%2Frd%231%25@127.0.0.1:1080"
        );
        assert!(url.starts_with("socks5h://"));
    }

    #[test]
    fn socks_url_without_credentials() {
        let c = cfg("10.0.0.1", "");
        assert_eq!(
            build_socks_url(&c, "ignored").unwrap(),
            "socks5h://10.0.0.1:1080"
        );
    }

    #[test]
    fn missing_host_is_an_error() {
        let c = ProxyConfig::default();
        assert!(build_socks_url(&c, "x").is_err());
    }

    #[test]
    fn client_builds_with_and_without_proxy() {
        let c = cfg("127.0.0.1", "u");
        // Engine in the list -> proxied; still must build successfully.
        assert!(build_client(&c, "p@ss:w/rd#1%", EngineKind::GoogleFree).is_ok());
        // Engine not in the list -> direct, also builds.
        assert!(build_client(&c, "p@ss:w/rd#1%", EngineKind::OpenRouter).is_ok());
    }

    /// Клиент с TLS-эмуляцией Chrome создаётся и маскирует пароль прокси в
    /// ошибках (версия 0.7.2).
    #[test]
    fn browser_client_uses_chrome_emulation_and_masks_proxy_password() {
        assert_eq!(BROWSER_EMULATION, "Chrome136");

        // Без прокси клиент создаётся.
        let mut c = ProxyConfig::default();
        assert!(build_browser_client(&c, None).is_ok());
        assert!(build_browser_client(&c, Some("p@ss:w/rd#1%")).is_ok());

        // Прокси включён, но бесплатные движки в списке нет — прямой клиент.
        c.enabled = true;
        c.host = "127.0.0.1".to_string();
        c.engines = vec!["openrouter".to_string()];
        assert!(build_browser_client(&c, Some("p@ss:w/rd#1%")).is_ok());

        // Некорректный адрес прокси для бесплатного движка: ошибка без пароля.
        c.host = "bad host".to_string();
        c.engines = vec!["google_free".to_string()];
        let err = format!(
            "{:#}",
            build_browser_client(&c, Some("p@ss:w/rd#1%")).expect_err("некорректный прокси")
        );
        assert!(!err.contains("p@ss:w/rd#1%"), "пароль утёк в ошибку: {err}");
        assert!(!err.contains("p%40ss"), "пароль утёк в ошибку: {err}");
        assert!(err.contains("прокси") || err.contains("***"), "ошибка: {err}");

        // Пустой хост — понятная ошибка, тоже без пароля.
        c.host.clear();
        let err = format!(
            "{:#}",
            build_browser_client(&c, Some("p@ss:w/rd#1%")).expect_err("нет хоста")
        );
        assert!(!err.contains("p@ss:w/rd#1%"), "пароль утёк в ошибку: {err}");
    }

    #[test]
    fn mask_hides_the_password_but_keeps_user_and_host() {
        let masked = mask_credentials("socks5h://user:p%40ss%3Aw%2Frd%231%25@10.0.0.1:1080");
        assert_eq!(masked, "socks5h://user:***@10.0.0.1:1080");
        assert!(!masked.contains("p%40ss"));
        assert!(!masked.contains("p@ss"));
    }

    #[test]
    fn mask_keeps_urls_without_credentials() {
        assert_eq!(
            mask_credentials("socks5h://10.0.0.1:1080"),
            "socks5h://10.0.0.1:1080"
        );
    }

    /// Отпечаток настроек прокси меняется при смене пароля/хоста/порта и не
    /// содержит сам пароль (ТЗ, задача 12).
    #[test]
    fn fingerprint_tracks_settings_without_leaking_the_password() {
        let c = cfg("127.0.0.1", "user");
        let password = "p@ss:w/rd#1%";
        let base = fingerprint(&c, password);

        assert_eq!(base, fingerprint(&c, password), "отпечаток нестабилен");
        assert!(!base.contains(password), "пароль в отпечатке: {base}");
        assert!(!base.contains(&percent_encode(password)));

        // Смена пароля/хоста/порта/движков инвалидирует кеш клиента.
        assert_ne!(base, fingerprint(&c, "other"));
        let mut moved = c.clone();
        moved.port = 1081;
        assert_ne!(base, fingerprint(&moved, password));
        let mut other_host = c.clone();
        other_host.host = "10.0.0.2".to_string();
        assert_ne!(base, fingerprint(&other_host, password));
        let mut other_engine = c.clone();
        other_engine.engines = vec!["yandex".to_string()];
        assert_ne!(base, fingerprint(&other_engine, password));
    }

    /// SPEC §7: ошибка некорректного прокси не должна содержать пароль —
    /// ни в исходном, ни в percent-encoded виде.
    #[test]
    fn proxy_error_does_not_contain_the_password() {
        // Пробел в хосте не даёт собрать URL, поэтому построение прокси падает.
        let c = cfg("неверный хост", "user");
        let password = "p@ss:w/rd#1%";
        let err = build_proxy_client(&c, password).expect_err("ожидалась ошибка прокси");
        let text = format!("{err:#}");
        assert!(!text.contains(password), "пароль в ошибке: {text}");
        assert!(
            !text.contains(&percent_encode(password)),
            "percent-encoded пароль в ошибке: {text}"
        );
        assert!(text.contains("***"), "нет маски в ошибке: {text}");
    }
}
