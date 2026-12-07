//! Async translation worker: consumes OCR text, serves from an LRU cache,
//! cancels stale requests via `CancellationToken`, retries with exponential
//! backoff and publishes results to the shared state.
//!
//! The worker keeps **one HTTP client and one engine per session**: they are
//! rebuilt only when the engine, the proxy settings or the API keys change.
//! Overlay blocks are translated with a single batched request (a numbered list
//! for LLM engines, a sentinel separator for the others) and not translated at
//! all while the overlay is hidden.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::cache::{self, LruCache};
use super::{
    RATE_LIMIT_COOLDOWN, build_engine, cancelled, glossary, is_rate_limit, proxy, sanitize_error,
    EngineKind, Request, Translation, Translator,
};
use crate::config::{Config, ProxyConfig, Store, TranslateConfig};
use crate::secrets::Secrets;
use crate::shared::{OverlayItem, Shared};

/// Text to translate plus the boxes to fill the overlay with.
pub struct Payload {
    /// Joined text of all paragraphs (result window + history).
    pub text: String,
    /// Up to a handful of paragraphs with their source boxes, for the overlay.
    pub blocks: Vec<crate::shared::OverlayItem>,
}

/// A job for the worker.
pub enum Job {
    /// Translate text (and produce overlay blocks).
    Translate(Payload),
    /// Перевести произвольный текст из окна ручного перевода (без OCR и
    /// оверлея); результат пишется в поля окна ручного перевода.
    TranslateManual(String),
    /// "Проверить подключение".
    Check,
    /// "Проверить прокси".
    CheckProxy,
}

/// Sender used by the OCR worker and the UI.
pub type JobSender = std::sync::mpsc::Sender<Job>;

/// API keys resolved once per session (keyring value, else config fallback).
struct ApiKeys {
    google_cloud: String,
    yandex: String,
    openrouter: String,
}

impl ApiKeys {
    fn resolve(cfg: &TranslateConfig, secrets: &Secrets) -> Self {
        let get = |name: &str, fallback: &str| {
            secrets
                .get(name)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fallback.to_string())
        };
        Self {
            google_cloud: get("google_cloud_key", &cfg.google_cloud_key),
            yandex: get("yandex_key", &cfg.yandex_key),
            openrouter: get("openrouter_key", &cfg.openrouter_key),
        }
    }
}

/// One HTTP client pair + one engine, reused for the whole worker session.
///
/// `client` — обычный `reqwest` для официальных REST API и загрузки моделей;
/// `browser` — `wreq` с TLS/HTTP2-отпечатком Chrome для бесплатных веб-движков
/// (версия 0.7.2). The engine is created lazily (exactly once) on top of these
/// clients, so the TLS session cache and the connection pool survive between
/// jobs. Everything is thrown away when the settings key changes (engine,
/// model/folder, API keys, proxy, proxy password).
struct Session {
    key: String,
    client: reqwest::Client,
    browser: wreq::Client,
    engine: OnceLock<Arc<dyn Translator>>,
}

impl Session {
    fn new(key: String, client: reqwest::Client, browser: wreq::Client) -> Self {
        Self {
            key,
            client,
            browser,
            engine: OnceLock::new(),
        }
    }

    /// The engine bound to the cached clients (built at most once).
    fn engine(&self, cfg: &TranslateConfig, secrets: &Secrets) -> Arc<dyn Translator> {
        self.engine
            .get_or_init(|| {
                build_engine(cfg, secrets, self.client.clone(), self.browser.clone())
            })
            .clone()
    }
}

/// Fingerprint of everything a session depends on.
///
/// API keys and the proxy password go in as SHA-256 digests, so the key itself
/// never contains a secret.
fn session_key(
    cfg: &TranslateConfig,
    proxy: &ProxyConfig,
    password: &str,
    keys: &ApiKeys,
) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}",
        cfg.engine,
        cfg.openrouter_model,
        cfg.yandex_folder,
        // Смена адреса зеркала Lingva или email MyMemory пересоздаёт движок:
        // оба значения попадают в конструктор при создании сессии.
        cfg.lingva_url,
        cfg.mymemory_email,
        cache::sha256_hex(&keys.google_cloud),
        cache::sha256_hex(&keys.yandex),
        cache::sha256_hex(&keys.openrouter),
        proxy::fingerprint(proxy, password),
    )
}

/// Reuse the cached session or (re)create it, returning its engine.
fn ensure_session(
    slot: &mut Option<Session>,
    cfg: &TranslateConfig,
    proxy: &ProxyConfig,
    password: &str,
    keys: &ApiKeys,
    secrets: &Secrets,
) -> Result<Arc<dyn Translator>> {
    let key = session_key(cfg, proxy, password, keys);
    let reusable = matches!(slot.as_ref(), Some(session) if session.key == key);
    if !reusable {
        let client = proxy::build_client(proxy, password, EngineKind::parse(&cfg.engine))?;
        // Кэшированный клиент с TLS/HTTP2-отпечатком Chrome: нужен бесплатным
        // Google/Yandex, остальные движки его просто не используют.
        let browser = proxy::build_browser_client(proxy, Some(password))?;
        tracing::info!(
            engine = %cfg.engine,
            emulation = proxy::BROWSER_EMULATION,
            "translation session created"
        );
        *slot = Some(Session::new(key, client, browser));
    }
    slot.as_ref()
        .map(|session| session.engine(cfg, secrets))
        .ok_or_else(|| anyhow!("translation session is not initialized"))
}

/// Everything a job needs: config handle, secrets, cache and the session slot.
#[derive(Clone)]
struct Ctx {
    shared: Shared,
    store: Arc<Store>,
    cache: Arc<Mutex<LruCache>>,
    secrets: Arc<Secrets>,
    session: Arc<Mutex<Option<Session>>>,
}

/// Mark the `translating` flag as owned by `task`.
///
/// An older (already superseded) task must not take the flag away from a newer
/// one, hence the `task >= owner` check: task ids grow monotonically.
fn begin_translating(shared: &Shared, task: u64) {
    let mut state = shared.lock();
    if state.translating_task.is_none_or(|owner| task >= owner) {
        state.translating = true;
        state.translating_task = Some(task);
    }
}

/// Clear the `translating` flag — but only for the task that owns it.
fn end_translating(shared: &Shared, task: u64) {
    let mut state = shared.lock();
    if state.translating_task == Some(task) {
        state.translating = false;
        state.translating_task = None;
    }
}

/// Mark the manual-translation flag as owned by `task`.
fn begin_manual_translating(shared: &Shared, task: u64) {
    let mut state = shared.lock();
    if state.manual_task.is_none_or(|owner| task >= owner) {
        state.manual_translating = true;
        state.manual_task = Some(task);
    }
}

/// Clear the manual-translation flag — only for the owning task.
fn end_manual_translating(shared: &Shared, task: u64) {
    let mut state = shared.lock();
    if state.manual_task == Some(task) {
        state.manual_translating = false;
        state.manual_task = None;
    }
}

/// True while `task` is still the newest main translation task.
///
/// Cancellation of the `CancellationToken` is the first line of defence; this
/// generation check closes the race where a cancelled task resumes between the
/// cancellation and the next write to [`Shared`].
fn current_translation_task(shared: &Shared, task: u64) -> bool {
    if shared.lock().translation_generation == task {
        true
    } else {
        tracing::debug!(task, "результат устаревшей задачи перевода проигнорирован");
        false
    }
}

/// True while `task` is still the newest manual translation task.
fn current_manual_task(shared: &Shared, task: u64) -> bool {
    if shared.lock().manual_generation == task {
        true
    } else {
        tracing::debug!(task, "результат устаревшей ручной задачи проигнорирован");
        false
    }
}

/// Publish a main translation result only if `task` still owns the generation.
///
/// Проверка поколения и запись выполняются под одним мьютексом, поэтому
/// устаревшая задача не может перезаписать более новый перевод даже в гонке.
fn publish_translation_result(
    shared: &Shared,
    task: u64,
    text: String,
    engine: String,
    cached: bool,
) -> bool {
    let mut state = shared.lock();
    if state.translation_generation != task {
        tracing::debug!(task, "результат устаревшей задачи перевода проигнорирован");
        return false;
    }
    state.translation = Some(text);
    state.translation_engine = engine;
    state.translation_status = if cached {
        "из кэша".to_owned()
    } else {
        "готово".to_owned()
    };
    state.translation_error = None;
    true
}

/// Publish a manual translation result only if `task` still owns the generation.
fn publish_manual_result(shared: &Shared, task: u64, text: String, engine: String) -> bool {
    let mut state = shared.lock();
    if state.manual_generation != task {
        tracing::debug!(task, "результат устаревшей ручной задачи проигнорирован");
        return false;
    }
    state.manual_result = Some(text);
    state.manual_status = if engine.is_empty() {
        "готово".to_owned()
    } else {
        format!("готово · {engine}")
    };
    state.manual_error = None;
    true
}

/// Spawn the translation worker thread.
pub fn spawn(shared: Shared, store: Arc<Store>, secrets: Arc<Secrets>, rx: Receiver<Job>) {
    let worker_shared = shared.clone();
    let builder = std::thread::Builder::new()
        .name("translate".to_owned())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    worker_shared.set_translation_error(format!("runtime: {e}"));
                    return;
                }
            };
            let ctx = Ctx {
                shared: worker_shared,
                store,
                cache: Arc::new(Mutex::new(LruCache::new(256))),
                secrets,
                session: Arc::new(Mutex::new(None)),
            };
            let mut current: Option<CancellationToken> = None;

            while let Ok(job) = rx.recv() {
                // A new job always cancels the previous (possibly in-flight) one.
                if let Some(token) = current.take() {
                    token.cancel();
                }
                let token = CancellationToken::new();
                current = Some(token.clone());

                let ctx = ctx.clone();
                // Поколение задачи выдаётся атомарно: более новая задача
                // отменяет право старых записывать результат в Shared.
                let task = match job {
                    Job::TranslateManual(_) => ctx.shared.next_manual_task(),
                    _ => ctx.shared.next_translation_task(),
                };
                match job {
                    Job::Translate(payload) => {
                        rt.spawn(translate_job(ctx, payload, token, task));
                    }
                    Job::TranslateManual(text) => {
                        rt.spawn(translate_manual_job(ctx, text, token, task));
                    }
                    Job::Check => {
                        rt.spawn(check_job(ctx, token, task));
                    }
                    Job::CheckProxy => {
                        rt.spawn(check_proxy_job(ctx, token, task));
                    }
                }
            }
        });
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток перевода: {e}");
        shared.set_translation_error(format!("поток перевода: {e}"));
    }
}

async fn translate_job(ctx: Ctx, payload: Payload, token: CancellationToken, task: u64) {
    let text = payload.text.trim().to_string();
    if text.is_empty() {
        return;
    }
    // Задача могла устареть ещё до первого запроса (новый текст/разовый
    // перевод пришёл раньше) — ничего не публикуем и не шлём в сеть.
    if !ctx.shared.is_current_translation_task(task) || !current_translation_task(&ctx.shared, task) {
        return;
    }
    let snapshot = ctx.store.snapshot();
    let source_lang = crate::config::effective_source(&snapshot).to_owned();
    let cfg = snapshot.translate;
    if glossary::is_ignored(&text, &cfg.ignore) {
        if current_translation_task(&ctx.shared, task) {
            ctx.shared.set_translation_status("строка в игнор-листе");
        }
        return;
    }
    // Язык оригинала совпадает с языком перевода: движку нечего переводить,
    // в кэш ничего не пишем (иначе «ru → ru» навсегда занял бы ключ).
    if crate::config::same_language(&source_lang, &cfg.target_lang) {
        if current_translation_task(&ctx.shared, task) {
            ctx.shared
                .set_translation_status("язык оригинала совпадает с языком перевода");
        }
        return;
    }

    let password = ctx.secrets.get("proxy_password").unwrap_or_default();
    let keys = ApiKeys::resolve(&cfg, &ctx.secrets);
    let engine = {
        let mut slot = ctx
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match ensure_session(
            &mut slot,
            &cfg,
            &snapshot.proxy,
            &password,
            &keys,
            &ctx.secrets,
        ) {
            Ok(engine) => engine,
            Err(e) => {
                ctx.shared.set_translation_error(format!("HTTP-клиент: {e:#}"));
                return;
            }
        }
    };
    let glossary_hash = cache::glossary_hash(&cfg.glossary);
    let key = cache::key(
        &cfg.engine,
        &source_lang,
        &cfg.target_lang,
        &glossary_hash,
        &text,
    );

    if let Some(hit) = ctx
        .cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
    {
        if publish_translation_result(
            &ctx.shared,
            task,
            hit.clone(),
            engine.name().to_string(),
            true,
        ) {
            ctx.shared
                .push_history(text.clone(), hit, engine.name().to_string(), true);
        }
    } else {
        let prepared = glossary::apply(&text, &cfg.glossary);
        if !current_translation_task(&ctx.shared, task) {
            return;
        }
        begin_translating(&ctx.shared, task);
        if current_translation_task(&ctx.shared, task) {
            ctx.shared
                .set_translation_status(format!("перевод через {}…", engine.name()));
        }
        let result = translate_with_retry(
            engine.as_ref(),
            &prepared,
            &cfg,
            &source_lang,
            &token,
        )
        .await;
        end_translating(&ctx.shared, task);
        match result {
            Ok(tr) => {
                tracing::info!(engine = %tr.engine, detected = ?tr.detected, "translation ok");
                let final_text = glossary::apply(&tr.text, &cfg.glossary);
                ctx.cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .put(key, final_text.clone());
                if publish_translation_result(
                    &ctx.shared,
                    task,
                    final_text.clone(),
                    engine.name().to_string(),
                    false,
                ) {
                    ctx.shared.push_history(
                        text.clone(),
                        final_text,
                        engine.name().to_string(),
                        false,
                    );
                }
            }
            Err(_) if token.is_cancelled() => {
                if current_translation_task(&ctx.shared, task) {
                    ctx.shared
                        .set_translation_status("запрос отменён (появился новый текст)");
                }
            }
            Err(e) => {
                // Сырой HTML от Google (HTTP 429) в интерфейс не выводится.
                if current_translation_task(&ctx.shared, task) {
                    ctx.shared
                        .set_translation_error(sanitize_error(&format!("{e:#}")));
                }
            }
        }
    }

    // Overlay blocks: one batched request at most.
    let blocks = BlockCtx {
        shared: &ctx.shared,
        cache: &ctx.cache,
        engine: engine.as_ref(),
        cfg: &cfg,
        source_lang: &source_lang,
        glossary_hash: &glossary_hash,
        numbered: EngineKind::parse(&cfg.engine) == EngineKind::OpenRouter,
        task,
    };
    translate_blocks(&blocks, &payload.blocks, &token).await;
}

/// Перевести текст из окна ручного перевода.
///
/// Использует тот же пайплайн, что и автоперевод (движок, прокси, ключи,
/// LRU‑кэш, глоссарий и игнор‑лист), но результат публикуется в поля
/// [`crate::shared::State::manual_result`] / `manual_status` и не затрагивает
/// оверлей и основной результат распознавания экрана.
async fn translate_manual_job(ctx: Ctx, text: String, token: CancellationToken, task: u64) {
    let text = text.trim().to_string();
    if text.is_empty() {
        if current_manual_task(&ctx.shared, task) {
            ctx.shared.set_manual_status("введите текст для перевода");
        }
        return;
    }
    if !ctx.shared.is_current_manual_task(task) || !current_manual_task(&ctx.shared, task) {
        return;
    }
    let snapshot = ctx.store.snapshot();
    let source_lang = crate::config::effective_source(&snapshot).to_owned();
    if glossary::is_ignored(&text, &snapshot.translate.ignore) {
        if current_manual_task(&ctx.shared, task) {
            ctx.shared.set_manual_status("строка в игнор-листе");
        }
        return;
    }
    if crate::config::same_language(&source_lang, &snapshot.translate.target_lang) {
        if current_manual_task(&ctx.shared, task) {
            ctx.shared
                .set_manual_status("язык оригинала совпадает с языком перевода");
        }
        return;
    }

    begin_manual_translating(&ctx.shared, task);
    if current_manual_task(&ctx.shared, task) {
        ctx.shared.set_manual_status("перевод…");
    }
    let result = manual_translate_core(&ctx, &snapshot, &source_lang, &text, &token).await;
    end_manual_translating(&ctx.shared, task);

    match result {
        Ok((out, engine, cached)) => {
            if publish_manual_result(&ctx.shared, task, out.clone(), engine.clone()) {
                ctx.shared.push_history(text, out, engine, cached);
            }
        }
        Err(_) if token.is_cancelled() => {
            if current_manual_task(&ctx.shared, task) {
                ctx.shared.set_manual_status("запрос отменён");
            }
        }
        Err(e) => {
            // Сообщение без сырого HTML; при HTTP 429 включаем паузу, чтобы
            // автоперевод не «долбил» бесплатный Google (версия 0.63.1).
            let msg = sanitize_error(&format!("{e:#}"));
            if current_manual_task(&ctx.shared, task) {
                if is_rate_limit(&msg) {
                    ctx.shared.start_manual_cooldown(RATE_LIMIT_COOLDOWN);
                    tracing::info!(
                        cooldown_ms = RATE_LIMIT_COOLDOWN.as_millis(),
                        "HTTP 429: пауза автоперевода ручного окна"
                    );
                }
                ctx.shared.set_manual_error(msg);
            }
        }
    }
}

/// Ядро ручного перевода: сессия/движок, кэш, глоссарий, повторы.
///
/// Возвращает `(перевод, имя движка, из_кэша)`.
async fn manual_translate_core(
    ctx: &Ctx,
    snapshot: &Config,
    source_lang: &str,
    text: &str,
    token: &CancellationToken,
) -> Result<(String, String, bool)> {
    let cfg = &snapshot.translate;
    let password = ctx.secrets.get("proxy_password").unwrap_or_default();
    let keys = ApiKeys::resolve(cfg, &ctx.secrets);
    let engine = {
        let mut slot = ctx
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ensure_session(
            &mut slot,
            cfg,
            &snapshot.proxy,
            &password,
            &keys,
            &ctx.secrets,
        )?
    };
    let glossary_hash = cache::glossary_hash(&cfg.glossary);
    let key = cache::key(
        &cfg.engine,
        source_lang,
        &cfg.target_lang,
        &glossary_hash,
        text,
    );
    if let Some(hit) = ctx
        .cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
    {
        return Ok((hit, engine.name().to_string(), true));
    }

    let prepared = glossary::apply(text, &cfg.glossary);
    let tr = translate_with_retry(engine.as_ref(), &prepared, cfg, source_lang, token).await?;
    tracing::info!(engine = %tr.engine, detected = ?tr.detected, "manual translation ok");
    let final_text = glossary::apply(&tr.text, &cfg.glossary);
    ctx.cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .put(key, final_text.clone());
    Ok((final_text, engine.name().to_string(), false))
}

/// Separator for batched block requests to non-LLM engines.
///
/// `␞` (U+241E, "symbol for record separator") is passed through machine
/// translation services unchanged, unlike a run of ordinary punctuation.
const BLOCK_SEPARATOR: &str = "\n\u{241e}\n";

/// Maximum number of overlay blocks translated in one request.
const MAX_BATCH_BLOCKS: usize = 10;

/// One overlay block on its way through the cache/engine.
struct Block {
    rect: [i32; 4],
    /// Original OCR text (kept for "Показывать исходный текст").
    source: String,
    /// Source text after the source-side glossary pass.
    prepared: String,
    key: String,
    translated: Option<String>,
}

/// Borrowed inputs shared by the block helpers.
struct BlockCtx<'a> {
    shared: &'a Shared,
    cache: &'a Arc<Mutex<LruCache>>,
    engine: &'a dyn Translator,
    cfg: &'a TranslateConfig,
    source_lang: &'a str,
    glossary_hash: &'a str,
    /// LLM engines get a numbered list, everything else a sentinel separator.
    numbered: bool,
    /// Поколение задачи: устаревшая задача не публикует блоки оверлея.
    task: u64,
}

/// Translate overlay blocks and publish the plates.
///
/// Cached blocks cost nothing; the remaining ones are translated with **one**
/// batched request. Only if that reply cannot be split back into the expected
/// number of blocks are they translated one by one (each with retries). While
/// the overlay is hidden nothing is translated at all.
async fn translate_blocks(ctx: &BlockCtx<'_>, blocks: &[OverlayItem], token: &CancellationToken) {
    if blocks.is_empty()
        || token.is_cancelled()
        || !ctx.shared.is_current_translation_task(ctx.task)
        || !current_translation_task(ctx.shared, ctx.task)
    {
        return;
    }
    // Оверлей не показан — по отдельным блокам переводить нечего.
    if !ctx.shared.overlay_enabled() {
        return;
    }

    let mut items: Vec<Block> = Vec::new();
    for block in blocks.iter().take(MAX_BATCH_BLOCKS) {
        if token.is_cancelled() || !current_translation_task(ctx.shared, ctx.task) {
            break;
        }
        let src = block.text.trim();
        if !super::cache::is_translatable(src) {
            continue;
        }
        let prepared = glossary::apply(src, &ctx.cfg.glossary);
        let key = cache::key(
            &ctx.cfg.engine,
            ctx.source_lang,
            &ctx.cfg.target_lang,
            ctx.glossary_hash,
            src,
        );
        let translated = ctx
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key);
        items.push(Block {
            rect: block.rect,
            source: block.source.clone(),
            prepared,
            key,
            translated,
        });
    }

    let missing: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, block)| block.translated.is_none())
        .map(|(idx, _)| idx)
        .collect();

    if !missing.is_empty() {
        let batch = if missing.len() > 1 {
            translate_batch(ctx, &items, &missing, token).await
        } else {
            None
        };
        match batch {
            Some(translations) => {
                for (&idx, text) in missing.iter().zip(translations) {
                    store_block(ctx, &mut items[idx], text);
                }
            }
            None => {
                // Один блок или неразборчивый пакетный ответ: переводим по
                // одному, с повторами и нарастающей задержкой.
                for &idx in &missing {
                    if token.is_cancelled() {
                        break;
                    }
                    if let Some(text) = translate_block(ctx, &items[idx].prepared, token).await {
                        store_block(ctx, &mut items[idx], text);
                    }
                }
            }
        }
    }

    let overlay: Vec<OverlayItem> = items
        .iter()
        .filter_map(|block| {
            block.translated.as_ref().map(|text| OverlayItem {
                rect: block.rect,
                text: text.clone(),
                source: block.source.clone(),
            })
        })
        .collect();
    if !overlay.is_empty() {
        let mut state = ctx.shared.lock();
        if state.translation_generation != ctx.task {
            return;
        }
        tracing::info!(blocks = overlay.len(), "overlay updated");
        state.overlay_items = overlay;
    }
}

/// Translate a single block (retries included); `None` on failure/cancel.
async fn translate_block(
    ctx: &BlockCtx<'_>,
    text: &str,
    token: &CancellationToken,
) -> Option<String> {
    translate_with_retry(ctx.engine, text, ctx.cfg, ctx.source_lang, token)
        .await
        .ok()
        .map(|tr| tr.text)
}

/// Translate all missing blocks in one request.
///
/// Returns `None` when the request failed, was cancelled, or the reply cannot be
/// split back into the same number of blocks.
async fn translate_batch(
    ctx: &BlockCtx<'_>,
    blocks: &[Block],
    missing: &[usize],
    token: &CancellationToken,
) -> Option<Vec<String>> {
    let batch: Vec<&Block> = missing.iter().map(|&idx| &blocks[idx]).collect();
    let request = if ctx.numbered {
        numbered_list(&batch)
    } else {
        separated_list(&batch)
    };
    let reply = translate_with_retry(ctx.engine, &request, ctx.cfg, ctx.source_lang, token)
        .await
        .ok()?
        .text;
    if ctx.numbered {
        parse_numbered(&reply, batch.len())
    } else {
        parse_separated(&reply, batch.len())
    }
}

/// Apply the target-side glossary pass, cache the result and keep it.
fn store_block(ctx: &BlockCtx<'_>, block: &mut Block, translated: String) {
    let final_text = glossary::apply(&translated, &ctx.cfg.glossary);
    ctx.cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .put(block.key.clone(), final_text.clone());
    block.translated = Some(final_text);
}

/// `1. first\n2. second` — an ordered list survives most LLM replies intact.
fn numbered_list(blocks: &[&Block]) -> String {
    blocks
        .iter()
        .enumerate()
        .map(|(i, block)| format!("{}. {}", i + 1, block.prepared))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `first\n␞\nsecond` — sentinel-separated batch for non-LLM engines.
fn separated_list(blocks: &[&Block]) -> String {
    blocks
        .iter()
        .map(|block| block.prepared.as_str())
        .collect::<Vec<_>>()
        .join(BLOCK_SEPARATOR)
}

/// Split a numbered-list reply back into `expected` translations.
///
/// Маркером нового элемента считается только номер, строго равный следующему
/// ожидаемому по порядку (`1`, затем `2`, …). Любая другая строка с числом —
/// повтор номера, номер из текста, пункт вне порядка — продолжение текущего
/// элемента, поэтому подписи блоков никогда не «съезжают». Если найдены не все
/// элементы или хотя бы один пуст, возвращается `None` (вызывающий переводит
/// блоки по одному).
fn parse_numbered(reply: &str, expected: usize) -> Option<Vec<String>> {
    if expected == 0 {
        return None;
    }
    let mut out: Vec<String> = vec![String::new(); expected];
    let mut next = 1usize;
    let mut current: Option<usize> = None;
    for line in reply.lines() {
        let trimmed = line.trim();
        if let Some((number, rest)) = split_number(trimmed)
            && number == next
            && next <= expected
        {
            let idx = number - 1;
            push_piece(&mut out[idx], rest);
            current = Some(idx);
            next += 1;
            continue;
        }
        if let Some(idx) = current {
            push_piece(&mut out[idx], trimmed);
        }
    }
    if next > expected && out.iter().all(|text| !text.is_empty()) {
        Some(out)
    } else {
        None
    }
}

/// `"12. text"` / `"12) text"` → `(12, "text")`.
fn split_number(line: &str) -> Option<(usize, &str)> {
    let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
    let rest = line.get(digits.len()..)?;
    let rest = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')'))?;
    Some((digits.parse().ok()?, rest))
}

/// Split a sentinel-separated reply back into `expected` translations.
fn parse_separated(reply: &str, expected: usize) -> Option<Vec<String>> {
    let parts: Vec<String> = reply.split('\u{241e}').map(tidy).collect();
    if parts.len() == expected && parts.iter().all(|part| !part.is_empty()) {
        Some(parts)
    } else {
        None
    }
}

/// Append `piece` to `out`, separating non-empty pieces with a space.
fn push_piece(out: &mut String, piece: &str) {
    let piece = tidy(piece);
    if piece.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(&piece);
}

/// Strip the markdown emphasis LLMs sometimes wrap a whole line in.
fn tidy(text: &str) -> String {
    text.trim()
        .trim_matches('*')
        .trim_matches('`')
        .trim()
        .to_string()
}

async fn check_job(ctx: Ctx, token: CancellationToken, task: u64) {
    let snapshot = ctx.store.snapshot();
    let source_lang = crate::config::effective_source(&snapshot).to_owned();
    let cfg = snapshot.translate;
    let password = ctx.secrets.get("proxy_password").unwrap_or_default();
    let keys = ApiKeys::resolve(&cfg, &ctx.secrets);
    let engine = {
        let mut slot = ctx
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match ensure_session(
            &mut slot,
            &cfg,
            &snapshot.proxy,
            &password,
            &keys,
            &ctx.secrets,
        ) {
            Ok(engine) => engine,
            Err(e) => {
                ctx.shared.set_translation_error(format!("HTTP-клиент: {e:#}"));
                return;
            }
        }
    };
    begin_translating(&ctx.shared, task);
    ctx.shared
        .set_translation_status(format!("проверка подключения ({})…", engine.name()));
    let result = engine.check(&source_lang, &cfg.target_lang, &token).await;
    end_translating(&ctx.shared, task);
    if !current_translation_task(&ctx.shared, task) {
        return;
    }
    match result {
        Ok(()) => ctx
            .shared
            .set_translation_status(format!("подключение OK ({})", engine.name())),
        Err(_) if token.is_cancelled() => ctx.shared.set_translation_status("проверка отменена"),
        Err(e) => ctx.shared.set_translation_error(sanitize_error(&format!(
            "проверка не удалась: {e:#}"
        ))),
    }
}

/// "Проверить прокси": fetch our public IP through the SOCKS5 proxy.
async fn check_proxy_job(ctx: Ctx, token: CancellationToken, task: u64) {
    let snapshot = ctx.store.snapshot();
    let password = ctx.secrets.get("proxy_password").unwrap_or_default();
    begin_translating(&ctx.shared, task);
    ctx.shared.set_translation_status("проверка прокси…");
    let result = tokio::select! {
        _ = token.cancelled() => Err(cancelled()),
        r = async {
            let client = proxy::build_proxy_client(&snapshot.proxy, &password)?;
            let resp = client
                .get("https://api.ipify.org")
                .send()
                .await
                .map_err(crate::translate::net_err)?;
            let body = resp.text().await.map_err(crate::translate::net_err)?;
            anyhow::Ok(body)
        } => r,
    };
    end_translating(&ctx.shared, task);
    if !current_translation_task(&ctx.shared, task) {
        return;
    }
    match result {
        Ok(ip) => ctx
            .shared
            .set_translation_status(format!("прокси OK, внешний IP: {}", ip.trim())),
        Err(_) if token.is_cancelled() => ctx
            .shared
            .set_translation_status("проверка прокси отменена"),
        Err(e) => ctx.shared.set_translation_error(sanitize_error(&format!(
            "прокси не работает: {e:#}"
        ))),
    }
}

/// Retry policy for a translation request.
#[derive(Clone, Copy, Debug)]
struct Retry {
    /// Total attempts (initial try + retries).
    attempts: u32,
    /// Delay before the first retry.
    initial: Duration,
    /// Multiplier applied to the delay after every failed attempt.
    factor: u32,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            attempts: 3,
            initial: Duration::from_millis(300),
            factor: 3,
        }
    }
}

/// Минимальный интервал между последовательными запросами к бесплатным
/// веб-эндпоинтам (Google, Яндекс, Lingva, MyMemory) — **1.5 с** (версия 0.7).
///
/// Бесплатные неофициальные endpoint’ы отвечают `HTTP 429` при частых
/// обращениях. Даже если пользователь печатает быстро, воркер выдерживает этот
/// интервал в фоновом асинхронном потоке и не отправляет запрос раньше срока.
pub const GOOGLE_FREE_MIN_INTERVAL: Duration = Duration::from_millis(1_500);

/// Глобальный слот последнего запроса к бесплатному веб-эндпоинту.
///
/// Один на процесс, поэтому ограничение действует и для автоперевода, и для
/// окна ручного перевода одновременно. `tokio::sync::Mutex` позволяет держать
/// блокировку во время асинхронного ожидания слота.
fn google_free_slot() -> &'static tokio::sync::Mutex<Option<Instant>> {
    static SLOT: OnceLock<tokio::sync::Mutex<Option<Instant>>> = OnceLock::new();
    SLOT.get_or_init(|| tokio::sync::Mutex::new(None))
}

/// Сколько ещё ждать до разрешённого момента запроса (чистая функция).
pub fn google_free_slot_delay(now: Instant, last: Option<Instant>) -> Duration {
    match last {
        Some(last) => GOOGLE_FREE_MIN_INTERVAL.saturating_sub(now.saturating_duration_since(last)),
        None => Duration::ZERO,
    }
}

/// Дождаться истечения минимального интервала с прошлого запроса.
///
/// Ожидание прерывается отменой задачи и не блокирует GUI-поток.
async fn await_free_web_slot(cancel: &CancellationToken) -> Result<()> {
    let mut last = google_free_slot().lock().await;
    let delay = google_free_slot_delay(Instant::now(), *last);
    if !delay.is_zero() {
        tokio::select! {
            _ = cancel.cancelled() => return Err(cancelled()),
            _ = tokio::time::sleep(delay) => {}
        }
    }
    *last = Some(Instant::now());
    Ok(())
}

/// Относится ли движок к бесплатным веб-эндпоинтам (для них действует
/// rate-limit): Google, Yandex, Lingva, MyMemory и Bing / Edge (версия 0.73).
fn is_free_web_engine(engine: &dyn Translator) -> bool {
    let name = engine.name();
    name == EngineKind::GoogleFree.label()
        || name == EngineKind::YandexFree.label()
        || name == EngineKind::Lingva.label()
        || name == EngineKind::MyMemory.label()
        || name == EngineKind::Bing.label()
}

/// Up to three attempts (initial + 2 retries) with exponential backoff.
async fn translate_with_retry(
    engine: &dyn Translator,
    text: &str,
    cfg: &TranslateConfig,
    source_lang: &str,
    cancel: &CancellationToken,
) -> Result<Translation> {
    translate_with_policy(engine, text, cfg, source_lang, cancel, Retry::default()).await
}

/// Same as [`translate_with_retry`] with an explicit [`Retry`] policy.
async fn translate_with_policy(
    engine: &dyn Translator,
    text: &str,
    cfg: &TranslateConfig,
    source_lang: &str,
    cancel: &CancellationToken,
    policy: Retry,
) -> Result<Translation> {
    let mut delay = policy.initial;
    let mut last: Option<anyhow::Error> = None;
    let attempts = policy.attempts.max(1);

    for attempt in 0..attempts {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        // Для бесплатных веб-движков (Google/Яндекс/Lingva/MyMemory)
        // выдерживаем минимальный интервал между запросами (версия 0.7):
        // новый текст ждёт своей очереди асинхронно.
        if is_free_web_engine(engine) {
            await_free_web_slot(cancel).await?;
        }
        let req = Request {
            text,
            source: source_lang,
            target: &cfg.target_lang,
        };
        match engine.translate(req, cancel).await {
            Ok(tr) => return Ok(tr),
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err(e);
                }
                // HTTP 429 не повторяем: каждый лишний запрос только продлевает
                // блокировку бесплатного Google (версия 0.63.1).
                if is_rate_limit(&format!("{e:#}")) {
                    return Err(e);
                }
                last = Some(e);
                if attempt + 1 < attempts {
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(cancelled()),
                        _ = tokio::time::sleep(delay) => {}
                    }
                    delay = delay.saturating_mul(policy.factor.max(1));
                }
            }
        }
    }

    Err(last.unwrap_or_else(|| anyhow!("неизвестная ошибка перевода")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Test engine: fails the first `failures` calls, then succeeds.
    struct Fake {
        failures: u32,
        calls: AtomicU32,
    }

    impl Fake {
        fn new(failures: u32) -> Self {
            Self {
                failures,
                calls: AtomicU32::new(0),
            }
        }

        fn calls(&self) -> u32 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Translator for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn translate<'a>(
            &'a self,
            req: Request<'a>,
            _cancel: &'a CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Translation>> + Send + 'a>> {
            Box::pin(async move {
                let call = self.calls.fetch_add(1, Ordering::SeqCst);
                if call < self.failures {
                    return Err(anyhow!("временный сетевой сбой"));
                }
                Ok(Translation {
                    text: format!("[{}]", req.text),
                    detected: None,
                    engine: "fake".to_string(),
                })
            })
        }

        fn check<'a>(
            &'a self,
            _source: &'a str,
            _target: &'a str,
            _cancel: &'a CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
    }

    /// Fast retry policy so the tests do not sleep for seconds.
    fn fast_retry() -> Retry {
        Retry {
            attempts: 3,
            initial: Duration::from_millis(1),
            factor: 2,
        }
    }

    fn overlay_block(text: &str, y: i32) -> OverlayItem {
        OverlayItem {
            rect: [0, y, 100, 20],
            text: text.to_string(),
            source: text.to_string(),
        }
    }

    fn empty_keys() -> ApiKeys {
        ApiKeys {
            google_cloud: String::new(),
            yandex: String::new(),
            openrouter: String::new(),
        }
    }

    /// Повторные попытки с backoff: два сбоя, затем успех (ТЗ, задача 13.3).
    #[tokio::test]
    async fn retries_temporary_failures_then_succeeds() {
        let engine = Fake::new(2);
        let cfg = TranslateConfig::default();
        let token = CancellationToken::new();
        let tr = translate_with_policy(&engine, "hello", &cfg, "en", &token, fast_retry())
            .await
            .expect("перевод должен удаться с третьей попытки");
        assert_eq!(tr.text, "[hello]");
        assert_eq!(engine.calls(), 3, "ожидалось 3 попытки");
    }

    /// Число попыток ограничено политикой.
    #[tokio::test]
    async fn gives_up_after_the_policy_attempts() {
        let engine = Fake::new(10);
        let cfg = TranslateConfig::default();
        let token = CancellationToken::new();
        let err = translate_with_policy(&engine, "hello", &cfg, "en", &token, fast_retry())
            .await
            .expect_err("перевод не должен удаться");
        assert!(format!("{err:#}").contains("временный"));
        assert_eq!(engine.calls(), 3);
    }

    /// Движок, который всегда отвечает `HTTP 429` (превышен лимит запросов).
    struct RateLimited {
        calls: AtomicU32,
    }

    impl Translator for RateLimited {
        fn name(&self) -> &'static str {
            "rate-limited"
        }

        fn translate<'a>(
            &'a self,
            _req: Request<'a>,
            _cancel: &'a CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Translation>> + Send + 'a>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Err(anyhow!(crate::translate::RATE_LIMIT_MESSAGE))
            })
        }

        fn check<'a>(
            &'a self,
            _source: &'a str,
            _target: &'a str,
            _cancel: &'a CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
    }

    /// `HTTP 429` не повторяется: повторные запросы только продлевают блокировку
    /// (версия 0.63.1).
    #[tokio::test]
    async fn rate_limit_is_not_retried() {
        let engine = RateLimited {
            calls: AtomicU32::new(0),
        };
        let cfg = TranslateConfig::default();
        let token = CancellationToken::new();
        let err = translate_with_policy(&engine, "hello", &cfg, "en", &token, fast_retry())
            .await
            .expect_err("429 должен вернуть ошибку");
        assert_eq!(format!("{err:#}"), crate::translate::RATE_LIMIT_MESSAGE);
        assert_eq!(engine.calls.load(Ordering::SeqCst), 1, "429 повторился");
    }

    /// `HTTP 429` включает паузу (cooldown) для автоперевода ручного окна.
    #[test]
    fn rate_limit_starts_the_manual_cooldown() {
        let shared = Shared::new();
        assert!(shared.lock().manual_cooldown_until.is_none());
        shared.start_manual_cooldown(Duration::from_millis(50));
        assert!(shared.lock().manual_cooldown_until.is_some());
    }

    /// Rate-limit бесплатного Google — 1.5–2.0 секунды (версия 0.64).
    #[test]
    fn google_free_interval_is_within_1_5_to_2_seconds() {
        let intervals = [GOOGLE_FREE_MIN_INTERVAL];
        assert!(intervals[0] >= Duration::from_millis(1_500));
        assert!(intervals[0] <= Duration::from_millis(2_000));
    }

    /// Между двумя запросами к Google выдерживается полный интервал.
    #[test]
    fn google_free_slot_delay_waits_for_the_interval() {
        let now = Instant::now();
        assert!(google_free_slot_delay(now, None).is_zero());
        assert_eq!(
            google_free_slot_delay(now, Some(now)),
            GOOGLE_FREE_MIN_INTERVAL
        );
        let half = now - Duration::from_millis(500);
        assert_eq!(
            google_free_slot_delay(now, Some(half)),
            Duration::from_millis(1_000)
        );
        let expired = now - GOOGLE_FREE_MIN_INTERVAL;
        assert!(google_free_slot_delay(now, Some(expired)).is_zero());
    }

    /// Движок с заданным именем (проверка rate-limit бесплатных эндпоинтов).
    struct Named(&'static str);

    impl Translator for Named {
        fn name(&self) -> &'static str {
            self.0
        }

        fn translate<'a>(
            &'a self,
            _req: Request<'a>,
            _cancel: &'a CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Translation>> + Send + 'a>> {
            Box::pin(async { Err(anyhow!("no")) })
        }

        fn check<'a>(
            &'a self,
            _source: &'a str,
            _target: &'a str,
            _cancel: &'a CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
    }

    /// Бесплатные Google, Yandex, Lingva, MyMemory и Bing / Edge попадают под
    /// общий rate-limit, платные — нет (версия 0.73).
    #[test]
    fn free_web_engines_are_rate_limited() {
        assert!(is_free_web_engine(&Named(EngineKind::GoogleFree.label())));
        assert!(is_free_web_engine(&Named(EngineKind::YandexFree.label())));
        assert!(is_free_web_engine(&Named(EngineKind::Lingva.label())));
        assert!(is_free_web_engine(&Named(EngineKind::MyMemory.label())));
        assert!(is_free_web_engine(&Named(EngineKind::Bing.label())));
        assert!(!is_free_web_engine(&Named(EngineKind::GoogleCloud.label())));
        assert!(!is_free_web_engine(&Named(EngineKind::Yandex.label())));
        assert!(!is_free_web_engine(&Named(EngineKind::OpenRouter.label())));
    }

    /// Отменённая задача не делает ни одного запроса.
    #[tokio::test]
    async fn cancelled_task_stops_before_the_first_request() {
        let engine = Fake::new(0);
        let cfg = TranslateConfig::default();
        let token = CancellationToken::new();
        token.cancel();
        let err = translate_with_policy(&engine, "hello", &cfg, "en", &token, fast_retry())
            .await
            .expect_err("ожидалась отмена");
        assert!(format!("{err:#}").contains("отменён"));
        assert_eq!(engine.calls(), 0);
    }

    /// Устаревшая задача не затирает флаг `translating` новой (ТЗ, задача 15).
    #[test]
    fn stale_task_cannot_clear_the_new_task_flag() {
        let shared = Shared::new();
        begin_translating(&shared, 1);
        assert!(shared.lock().translating);

        // Более новая задача захватывает флаг…
        begin_translating(&shared, 2);
        // …поэтому отставшая задача 1 не может его сбросить.
        end_translating(&shared, 1);
        assert!(shared.lock().translating, "устаревшая задача сбросила флаг");
        assert_eq!(shared.lock().translating_task, Some(2));

        // Владелец сбрасывает флаг.
        end_translating(&shared, 2);
        assert!(!shared.lock().translating);
        assert_eq!(shared.lock().translating_task, None);
    }

    /// Задача с меньшим номером не перехватывает флаг у более новой.
    #[test]
    fn older_task_cannot_take_the_flag_from_a_newer_one() {
        let shared = Shared::new();
        begin_translating(&shared, 5);
        begin_translating(&shared, 3);
        assert_eq!(shared.lock().translating_task, Some(5));
        end_translating(&shared, 3);
        assert!(shared.lock().translating, "не владелец сбросил флаг");
        end_translating(&shared, 5);
        assert!(!shared.lock().translating);
    }

    /// Ключ кэша учитывает глоссарий (ТЗ, задача 14).
    #[test]
    fn cache_key_includes_the_glossary_hash() {
        let before = vec![["API".to_string(), "интерфейс".to_string()]];
        let after = vec![["API".to_string(), "шлюз".to_string()]];
        let a = cache::key(
            "google_free",
            "en",
            "ru",
            &cache::glossary_hash(&before),
            "use the API",
        );
        let b = cache::key(
            "google_free",
            "en",
            "ru",
            &cache::glossary_hash(&after),
            "use the API",
        );
        assert_ne!(a, b, "правка глоссария должна менять ключ");
    }

    /// Сессия воркера пересоздаётся только при смене настроек (задача 12).
    #[test]
    fn session_is_reused_until_the_settings_change() {
        let secrets = Secrets::empty();
        let cfg = TranslateConfig::default();
        let proxy = ProxyConfig::default();
        let keys = empty_keys();
        let mut slot: Option<Session> = None;

        let first = ensure_session(&mut slot, &cfg, &proxy, "", &keys, &secrets)
            .expect("сессия должна создаться");
        let again = ensure_session(&mut slot, &cfg, &proxy, "", &keys, &secrets)
            .expect("сессия должна переиспользоваться");
        assert!(Arc::ptr_eq(&first, &again), "движок пересоздан без причины");

        let mut switched = cfg.clone();
        switched.engine = "yandex".to_string();
        let rebuilt = ensure_session(&mut slot, &switched, &proxy, "", &keys, &secrets)
            .expect("сессия должна пересоздаться");
        assert!(!Arc::ptr_eq(&first, &rebuilt), "смена движка не применена");
    }

    /// Отпечаток сессии меняется при смене движка, ключей и пароля прокси.
    #[test]
    fn session_key_tracks_engine_keys_and_proxy() {
        let cfg = TranslateConfig::default();
        let proxy = ProxyConfig::default();
        let keys = empty_keys();
        let base = session_key(&cfg, &proxy, "", &keys);
        assert_eq!(base, session_key(&cfg, &proxy, "", &keys));

        let mut other_engine = cfg.clone();
        other_engine.engine = "openrouter".to_string();
        assert_ne!(base, session_key(&other_engine, &proxy, "", &keys));

        let mut other_key = empty_keys();
        other_key.openrouter = "sk-or-1".to_string();
        assert_ne!(base, session_key(&cfg, &proxy, "", &other_key));

        // Свой адрес зеркала Lingva и email MyMemory меняют сессию.
        let mut other_lingva = cfg.clone();
        other_lingva.lingva_url = "https://mirror.example".to_string();
        assert_ne!(base, session_key(&other_lingva, &proxy, "", &keys));
        let mut other_mymemory = cfg.clone();
        other_mymemory.mymemory_email = "user@example.com".to_string();
        assert_ne!(base, session_key(&other_mymemory, &proxy, "", &keys));

        assert_ne!(base, session_key(&cfg, &proxy, "hunter2", &keys));
    }

    /// Оверлей выключен — блоки не переводятся вовсе (ТЗ, задача 13.2).
    #[tokio::test]
    async fn blocks_are_skipped_while_the_overlay_is_hidden() {
        let shared = Shared::new();
        let lru = Arc::new(Mutex::new(LruCache::new(8)));
        let engine = Fake::new(0);
        let cfg = TranslateConfig::default();
        let hash = cache::glossary_hash(&cfg.glossary);
        let ctx = BlockCtx {
            shared: &shared,
            cache: &lru,
            engine: &engine,
            cfg: &cfg,
            source_lang: "en",
            glossary_hash: &hash,
            numbered: false,
            task: 0,
        };
        let token = CancellationToken::new();
        let blocks = vec![overlay_block("hello", 0), overlay_block("world", 40)];
        translate_blocks(&ctx, &blocks, &token).await;

        assert_eq!(engine.calls(), 0, "блоки переведены при скрытом оверлее");
        assert!(shared.lock().overlay_items.is_empty());
    }

    /// Включённый оверлей: несколько блоков — один пакетный запрос.
    #[tokio::test]
    async fn blocks_are_translated_in_one_batched_request() {
        let shared = Shared::new();
        shared.set_overlay_enabled(true);
        let lru = Arc::new(Mutex::new(LruCache::new(8)));
        let engine = Fake::new(0);
        let cfg = TranslateConfig::default();
        let hash = cache::glossary_hash(&cfg.glossary);
        let ctx = BlockCtx {
            shared: &shared,
            cache: &lru,
            engine: &engine,
            cfg: &cfg,
            source_lang: "en",
            glossary_hash: &hash,
            numbered: false,
            task: 0,
        };
        let token = CancellationToken::new();
        let blocks = vec![
            overlay_block("hello", 0),
            overlay_block("world", 40),
            overlay_block("again", 80),
        ];
        translate_blocks(&ctx, &blocks, &token).await;

        assert_eq!(engine.calls(), 1, "ожидался один пакетный запрос");
        let items = shared.lock().overlay_items.clone();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].rect, [0, 0, 100, 20]);
        assert_eq!(items[0].source, "hello");
    }

    /// Второй прогон блоков обслуживается кэшем (без сети).
    #[tokio::test]
    async fn cached_blocks_do_not_hit_the_network_again() {
        let shared = Shared::new();
        shared.set_overlay_enabled(true);
        let lru = Arc::new(Mutex::new(LruCache::new(8)));
        let engine = Fake::new(0);
        let cfg = TranslateConfig::default();
        let hash = cache::glossary_hash(&cfg.glossary);
        let ctx = BlockCtx {
            shared: &shared,
            cache: &lru,
            engine: &engine,
            cfg: &cfg,
            source_lang: "en",
            glossary_hash: &hash,
            numbered: false,
            task: 0,
        };
        let token = CancellationToken::new();
        let blocks = vec![overlay_block("hello", 0), overlay_block("world", 40)];
        translate_blocks(&ctx, &blocks, &token).await;
        assert_eq!(engine.calls(), 1);
        translate_blocks(&ctx, &blocks, &token).await;
        assert_eq!(engine.calls(), 1, "кэш не сработал");
    }

    /// Пакетная отправка: нумерованный список для LLM и разделитель для
    /// остальных движков.
    #[test]
    fn batch_requests_use_numbering_or_a_separator() {
        let blocks = [
            Block {
                rect: [0, 0, 10, 10],
                source: "a".to_string(),
                prepared: "first".to_string(),
                key: "k1".to_string(),
                translated: None,
            },
            Block {
                rect: [0, 20, 10, 10],
                source: "b".to_string(),
                prepared: "second".to_string(),
                key: "k2".to_string(),
                translated: None,
            },
        ];
        let refs: Vec<&Block> = blocks.iter().collect();
        assert_eq!(numbered_list(&refs), "1. first\n2. second");
        assert_eq!(
            separated_list(&refs),
            format!("first{BLOCK_SEPARATOR}second")
        );
    }

    /// Ответ LLM в виде нумерованного списка разбирается обратно по блокам.
    #[test]
    fn numbered_reply_is_split_back_into_blocks() {
        let reply = "1. Привет\n2. **Мир**\nпродолжение\n3) Конец";
        let parts = parse_numbered(reply, 3).expect("ответ должен разобраться");
        assert_eq!(parts, ["Привет", "Мир продолжение", "Конец"]);
    }

    /// Пропущенный пункт — сигнал переводить блоки по одному.
    #[test]
    fn numbered_reply_with_a_missing_item_is_rejected() {
        assert!(parse_numbered("1. one\n3. three", 3).is_none());
    }

    /// Ответ с разделителем разбирается обратно по блокам.
    #[test]
    fn separated_reply_is_split_back_into_blocks() {
        let reply = format!("один{BLOCK_SEPARATOR}два{BLOCK_SEPARATOR}три");
        let parts = parse_separated(&reply, 3).expect("ответ должен разобраться");
        assert_eq!(parts, ["один", "два", "три"]);
        assert!(parse_separated("один", 2).is_none());
    }

    /// Несовпадение числа разделителей (или пустая часть) — сигнал переводить
    /// блоки по одному.
    #[test]
    fn separated_reply_with_a_wrong_part_count_is_rejected() {
        let reply = format!("один{BLOCK_SEPARATOR}два{BLOCK_SEPARATOR}три");
        assert!(parse_separated(&reply, 2).is_none(), "лишняя часть принята");
        assert!(parse_separated(&reply, 4).is_none(), "недостача принята");
        let empty_part = format!("один{BLOCK_SEPARATOR}   ");
        assert!(parse_separated(&empty_part, 2).is_none(), "пустая часть принята");
    }

    /// Корректный список из трёх пунктов разбирается целиком.
    #[test]
    fn numbered_reply_with_three_items_is_parsed() {
        let parts = parse_numbered("1. один\n2. два\n3. три", 3).expect("ответ должен разобраться");
        assert_eq!(parts, ["один", "два", "три"]);
    }

    /// Многострочный пункт склеивается, а не превращается в новый элемент.
    #[test]
    fn numbered_reply_keeps_a_multiline_item() {
        let reply = "1. первая строка\nвторая строка\n2. второй пункт";
        let parts = parse_numbered(reply, 2).expect("ответ должен разобраться");
        assert_eq!(parts, ["первая строка вторая строка", "второй пункт"]);
    }

    /// Строка «2. текст» внутри первого элемента — продолжение, а не маркер:
    /// второго пункта не ожидается, поэтому нумерация не «съезжает».
    #[test]
    fn numbered_line_inside_an_item_is_a_continuation() {
        let parts = parse_numbered("1. Первый\n2. текст внутри первого", 1)
            .expect("ответ должен разобраться");
        assert_eq!(parts, ["Первый 2. текст внутри первого"]);
    }

    /// Номер вне порядка (пропуск, повтор) не становится маркером; неполный
    /// список отвергается целиком.
    #[test]
    fn out_of_order_number_is_not_a_marker() {
        // «3.» раньше «2.» — продолжение первого элемента, пункт 2 потерян.
        assert!(parse_numbered("1. один\n3. три\n2. два", 3).is_none());
        // Повтор номера — продолжение второго элемента.
        let parts = parse_numbered("1. один\n2. два\n2. ещё\n3. три", 3)
            .expect("ответ должен разобраться");
        assert_eq!(parts, ["один", "два 2. ещё", "три"]);
    }

    /// Неразборчивый пакетный ответ LLM → откат на поштучный перевод каждого
    /// блока (с повторами), а не потеря перевода.
    #[tokio::test]
    async fn unparsable_numbered_reply_falls_back_to_single_blocks() {
        let shared = Shared::new();
        shared.set_overlay_enabled(true);
        let lru = Arc::new(Mutex::new(LruCache::new(8)));
        let engine = Fake::new(0);
        let cfg = TranslateConfig::default();
        let hash = cache::glossary_hash(&cfg.glossary);
        let ctx = BlockCtx {
            shared: &shared,
            cache: &lru,
            engine: &engine,
            cfg: &cfg,
            source_lang: "en",
            glossary_hash: &hash,
            numbered: true,
            task: 0,
        };
        let token = CancellationToken::new();
        let blocks = vec![overlay_block("hello", 0), overlay_block("world", 40)];
        translate_blocks(&ctx, &blocks, &token).await;

        // Один пакетный запрос («[1. hello / 2. world]» не разбирается) + два
        // поштучных.
        assert_eq!(engine.calls(), 3, "нет отката на поштучный перевод");
        let items = shared.lock().overlay_items.clone();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, "[hello]");
        assert_eq!(items[1].text, "[world]");
    }

    /// Устаревшая задача перевода не перезаписывает результат более новой.
    #[test]
    fn stale_translation_task_cannot_overwrite_result() {
        let shared = Shared::new();
        let stale = shared.next_translation_task();
        assert!(publish_translation_result(
            &shared,
            stale,
            "актуальный".to_string(),
            "engine".to_string(),
            false
        ));
        let current = shared.next_translation_task();
        assert!(
            !publish_translation_result(
                &shared,
                stale,
                "устаревший".to_string(),
                "engine".to_string(),
                false
            ),
            "устаревшая задача опубликовала результат"
        );
        assert_eq!(shared.lock().translation.as_deref(), Some("актуальный"));
        assert!(publish_translation_result(
            &shared,
            current,
            "новый".to_string(),
            "engine".to_string(),
            false
        ));
        assert_eq!(shared.lock().translation.as_deref(), Some("новый"));
    }

    /// Устаревшая ручная задача также не перезаписывает результат.
    #[test]
    fn stale_manual_task_cannot_overwrite_result() {
        let shared = Shared::new();
        let stale = shared.next_manual_task();
        assert!(publish_manual_result(
            &shared,
            stale,
            "актуальный".to_string(),
            "engine".to_string()
        ));
        let current = shared.next_manual_task();
        assert!(!publish_manual_result(
            &shared,
            stale,
            "устаревший".to_string(),
            "engine".to_string()
        ));
        assert_eq!(shared.lock().manual_result.as_deref(), Some("актуальный"));
        assert!(publish_manual_result(
            &shared,
            current,
            "новый".to_string(),
            "engine".to_string()
        ));
        assert_eq!(shared.lock().manual_result.as_deref(), Some("новый"));
    }

    /// `ru → ru`: движок не вызывается, в кэш и историю ничего не пишется, а
    /// статус — информационный, не ошибка.
    #[tokio::test]
    async fn translate_job_skips_identical_source_and_target() {
        use crate::config::Config;

        let mut cfg = Config::default();
        cfg.translate.source_lang = "ru".to_string();
        cfg.translate.target_lang = "ru".to_string();
        let shared = Shared::new();
        let lru = Arc::new(Mutex::new(LruCache::new(8)));
        let ctx = Ctx {
            shared: shared.clone(),
            store: Arc::new(Store::ephemeral(cfg)),
            cache: lru.clone(),
            secrets: Arc::new(Secrets::empty()),
            session: Arc::new(Mutex::new(None)),
        };
        let payload = Payload {
            text: "Привет, мир".to_string(),
            blocks: vec![overlay_block("Привет", 0)],
        };
        translate_job(ctx, payload, CancellationToken::new(), 0).await;

        let state = shared.lock();
        assert_eq!(
            state.translation_status,
            "язык оригинала совпадает с языком перевода"
        );
        assert!(state.translation.is_none(), "движок всё-таки вызван");
        assert!(state.translation_error.is_none(), "статус выставлен как ошибка");
        assert!(state.history.is_empty());
        assert!(state.overlay_items.is_empty());
        drop(state);
        // Ни пакетный, ни основной перевод в кэш не попали.
        assert_eq!(
            lru.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            0,
            "в кэш записан перевод «ru → ru»"
        );
    }

    /// Ручной перевод с совпадающими языками не вызывает движок и пишет
    /// информационный статус в поля окна ручного перевода.
    #[tokio::test]
    async fn manual_job_skips_identical_source_and_target() {
        use crate::config::Config;

        let mut cfg = Config::default();
        cfg.translate.source_lang = "ru".to_string();
        cfg.translate.target_lang = "ru".to_string();
        let shared = Shared::new();
        let lru = Arc::new(Mutex::new(LruCache::new(8)));
        let ctx = Ctx {
            shared: shared.clone(),
            store: Arc::new(Store::ephemeral(cfg)),
            cache: lru.clone(),
            secrets: Arc::new(Secrets::empty()),
            session: Arc::new(Mutex::new(None)),
        };
        translate_manual_job(ctx, "Привет, мир".to_string(), CancellationToken::new(), 0).await;

        let state = shared.lock();
        assert_eq!(
            state.manual_status,
            "язык оригинала совпадает с языком перевода"
        );
        assert!(state.manual_result.is_none(), "движок всё-таки вызван");
        assert!(state.manual_error.is_none(), "статус выставлен как ошибка");
        assert!(!state.manual_translating);
        drop(state);
        assert_eq!(
            lru.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            0,
            "в кэш записан перевод «ru → ru»"
        );
    }

    /// Пустой текст ручного перевода не запускает движок, а подсказывает
    /// пользователю ввести текст.
    #[tokio::test]
    async fn manual_job_rejects_empty_text() {
        use crate::config::Config;

        let shared = Shared::new();
        let ctx = Ctx {
            shared: shared.clone(),
            store: Arc::new(Store::ephemeral(Config::default())),
            cache: Arc::new(Mutex::new(LruCache::new(8))),
            secrets: Arc::new(Secrets::empty()),
            session: Arc::new(Mutex::new(None)),
        };
        translate_manual_job(ctx, "   ".to_string(), CancellationToken::new(), 0).await;
        assert_eq!(shared.lock().manual_status, "введите текст для перевода");
        assert!(shared.lock().manual_result.is_none());
    }
}


