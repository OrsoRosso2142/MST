//! Local OCR (PP-OCRv4) via ONNX Runtime.
//!
//! `OcrEngine::recognize` runs detection (DBNet) → per-box recognition (CRNN +
//! CTC) → garbage filtering → paragraph merging. The recogniser (model +
//! dictionary) follows `ocr.lang`: cyrillic / latin / japanese models are
//! downloaded next to the built-in PP-OCRv4 set (see [`models::lang_rec`]).
//! The [`spawn`] worker consumes cropped frames produced by the capture thread,
//! detects changes on a 32×32 grid of mean cell luma, waits for the image to
//! settle (350 ms without changes) and then runs OCR once per stable frame.
//! Automatic translation is rate-limited but never drops text: a deferred result
//! is sent as soon as the interval elapses.

pub mod det;
pub mod merge;
pub mod models;
pub mod preprocess;
pub mod rec;

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use image::{imageops, Rgba, RgbaImage};
use ort::session::Session;

use crate::shared::{Paragraph, Shared, TextLine};

/// Process-wide ONNX Runtime environment.
///
/// `ort::init().build()` may succeed **only once per process**: a second call
/// returns `only one environment is allowed per process`. The environment is
/// therefore created lazily, exactly once, and shared by every [`OcrEngine`].
/// Switching the OCR language / model (or retrying after an error) only rebuilds
/// the [`Session`]s and never touches the global environment again.
static ORT_ENV: OnceLock<ort::environment::Environment> = OnceLock::new();
/// Serialises the one-time environment creation (and keeps a transient failure
/// from being cached forever — the next OCR retry may succeed).
static ORT_INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The single ONNX Runtime environment of this process (created on first use).
fn ort_env() -> Result<&'static ort::environment::Environment> {
    if let Some(env) = ORT_ENV.get() {
        return Ok(env);
    }
    // Only the OCR worker calls this, but a mutex makes the singleton correct
    // even if a test or a future caller races with it.
    let _guard = ORT_INIT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(env) = ORT_ENV.get() {
        return Ok(env);
    }
    let env = ort::init().build().map_err(|e| anyhow!("ort init: {e}"))?;
    let _ = ORT_ENV.set(env);
    ORT_ENV
        .get()
        .ok_or_else(|| anyhow!("ort init: environment unavailable"))
}

/// Sender/receiver of cropped frames handed to the OCR worker.
pub type FrameSender = SyncSender<Arc<RgbaImage>>;
pub type FrameReceiver = Receiver<Arc<RgbaImage>>;

/// Очередь кадров разового перевода области (версия 0.83).
///
/// Capture-поток вырезает ровно запрошенный пользователем прямоугольник и
/// отправляет его сюда; OCR-воркер распознаёт кадр даже на паузе, не включая
/// постоянное фоновое считывание.
pub type OneShotFrameSender = SyncSender<Arc<RgbaImage>>;
pub type OneShotFrameReceiver = Receiver<Arc<RgbaImage>>;

/// Tunable OCR parameters.
#[derive(Clone, Copy)]
pub struct Settings {
    pub det_limit: u32,
    pub det_thresh: f32,
    pub box_thresh: f32,
    pub unclip: f32,
    pub rec_height: u32,
    pub rec_max_width: u32,
    pub min_conf: f32,
    pub min_len: usize,
    /// ONNX Runtime intra-op threads (`0` = one per CPU core).
    pub intra_threads: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            det_limit: 960,
            det_thresh: 0.3,
            box_thresh: 0.5,
            unclip: 1.5,
            rec_height: 48,
            rec_max_width: 640,
            min_conf: 0.55,
            min_len: 2,
            intra_threads: 0,
        }
    }
}

impl Settings {
    /// Effective ONNX intra-op thread count (`0` → one per logical core).
    fn threads(&self) -> usize {
        if self.intra_threads == 0 {
            default_threads()
        } else {
            self.intra_threads
        }
    }
}

/// Default ONNX thread count for the "auto" mode.
///
/// OCR runs for every stable frame, so using every core of a many-core machine
/// would starve the GUI and the rest of the system. The default is therefore
/// capped at four threads (fallback `2` if `available_parallelism` is unknown).
fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().min(4))
        .unwrap_or(2)
}

/// A loaded OCR pipeline.
pub struct OcrEngine {
    _env: ort::environment::Environment,
    det: Session,
    rec: Session,
    dict: Vec<String>,
    settings: Settings,
    /// Причина отката на встроенную модель (языковая пара недоступна).
    fallback_reason: Option<String>,
}

impl OcrEngine {
    /// Download (if needed) and load the PP-OCRv4 models of `profile`.
    ///
    /// `profile` is `"ppocrv4"` for the built-in model set or the name of a
    /// local sub-directory of `models/` containing `det.onnx`, `rec.onnx` and
    /// `dict.txt` (see [`models::profile_dir`]). Models are downloaded through
    /// the configured proxy (when enabled) with SHA-256 verification.
    pub fn new(
        settings: Settings,
        profile: &str,
        lang: &str,
        proxy: &crate::config::ProxyConfig,
        password: &str,
    ) -> Result<Self> {
        let paths = models::ensure_models_profile(profile, lang, proxy, password)?;
        tracing::info!(
            profile,
            lang,
            det = ?paths.det,
            rec = ?paths.rec,
            dict = ?paths.dict,
            "loading OCR models"
        );
        let dict = load_dict(&paths.dict)?;
        // Окружение ort — одно на процесс (см. [`ort_env`]): смена языка или
        // повторная инициализация после ошибки пересоздают только сессии.
        let env = ort_env()?.clone();
        // Число потоков ONNX настраивается (`ocr.intra_threads`), по умолчанию —
        // по числу логических ядер CPU.
        let threads = settings.threads();
        tracing::info!(threads, "OCR onnx threads");
        let det = Session::builder(&env)
            .map_err(|e| anyhow!("det builder: {e}"))?
            .with_intra_threads(threads)
            .map_err(|e| anyhow!("det threads: {e}"))?
            .commit_from_file(&paths.det)
            .map_err(|e| anyhow!("load det.onnx: {e}"))?;
        let rec = Session::builder(&env)
            .map_err(|e| anyhow!("rec builder: {e}"))?
            .with_intra_threads(threads)
            .map_err(|e| anyhow!("rec threads: {e}"))?
            .commit_from_file(&paths.rec)
            .map_err(|e| anyhow!("load rec.onnx: {e}"))?;
        Ok(Self {
            _env: env,
            det,
            rec,
            dict,
            settings,
            fallback_reason: paths.fallback_reason,
        })
    }

    /// Причина отката на встроенную модель OCR (`None` — загружена выбранная).
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    /// Recognise all text in a cropped region image.
    pub fn recognize(&mut self, img: &RgbaImage) -> Result<(Vec<TextLine>, Vec<Paragraph>)> {
        // Детекция в отдельном блоке: выходные тензоры детектора отпускаются до
        // запуска распознавателя (иначе `self.det` остаётся занятым).
        let boxes = {
            let (data, nw, nh, sx, sy) = preprocess::to_det_tensor(img, self.settings.det_limit);
            let shape = [1i64, 3, nh as i64, nw as i64];
            let input = ort::value::Tensor::from_array((shape, data.into_boxed_slice()))?;
            let outputs = self.det.run(ort::inputs![input])?;
            let (prob_shape, prob) = outputs[0].try_extract_tensor::<f32>()?;

            let (ph, pw) = if prob_shape.len() >= 4 {
                (prob_shape[2] as usize, prob_shape[3] as usize)
            } else {
                (nh as usize, nw as usize)
            };
            det::postprocess(
                prob,
                pw,
                ph,
                sx,
                sy,
                self.settings.det_thresh,
                self.settings.box_thresh,
                self.settings.unclip,
                4,
            )
        };

        // Кропы один раз, затем распознавание группами близкой ширины: один
        // прогон ONNX на несколько строк (батчинг).
        let mut crops: Vec<(RgbaImage, [i32; 4])> = Vec::new();
        for b in boxes {
            let crop = crop(img, b);
            if crop.width() < 5 || crop.height() < 5 {
                continue;
            }
            crops.push((crop, b));
        }
        let lines = self.recognize_crops(&crops);

        let lines = merge::filter(lines, self.settings.min_conf, self.settings.min_len);
        let paragraphs = merge::merge_paragraphs(lines.clone());
        Ok((lines, paragraphs))
    }

    /// Recognise cropped lines, batching similar widths into one ONNX run.
    ///
    /// If the recognition model has no dynamic batch dimension the batched run
    /// fails; the lines of that group are then recognised one by one.
    fn recognize_crops(&mut self, crops: &[(RgbaImage, [i32; 4])]) -> Vec<TextLine> {
        let mut lines = Vec::new();
        if crops.is_empty() {
            return lines;
        }
        let height = self.settings.rec_height;
        let max_w = self.settings.rec_max_width;
        let widths: Vec<u32> = crops
            .iter()
            .map(|(crop, _)| preprocess::rec_width(crop.width(), crop.height(), height, max_w))
            .collect();

        for (net_w, group) in rec_batches(&widths, MAX_REC_BATCH) {
            let batch: Vec<&RgbaImage> = group.iter().map(|&idx| &crops[idx].0).collect();
            match self.recognize_batch(&batch, net_w) {
                Ok(decoded) => {
                    for (&idx, (text, conf)) in group.iter().zip(decoded) {
                        push_line(&mut lines, text, conf, crops[idx].1);
                    }
                }
                Err(e) if batch.len() > 1 => {
                    tracing::debug!("batched rec failed ({e:#}); recognising line by line");
                    for &idx in &group {
                        let one = [&crops[idx].0 as &RgbaImage];
                        if let Ok(decoded) = self.recognize_batch(&one, widths[idx]) {
                            for (text, conf) in decoded {
                                push_line(&mut lines, text, conf, crops[idx].1);
                            }
                        }
                    }
                }
                Err(e) => tracing::warn!("recognition failed: {e:#}"),
            }
        }
        lines
    }

    /// Run the recognition model on one batch, returning `(text, confidence)`
    /// for every image of the batch.
    fn recognize_batch(&mut self, batch: &[&RgbaImage], net_w: u32) -> Result<Vec<(String, f32)>> {
        let height = self.settings.rec_height;
        let data = preprocess::to_rec_batch(batch, height, net_w);
        let shape = [batch.len() as i64, 3, height as i64, net_w as i64];
        let input = ort::value::Tensor::from_array((shape, data.into_boxed_slice()))?;
        let outputs = self.rec.run(ort::inputs![input])?;
        let (oshape, odata) = outputs[0].try_extract_tensor::<f32>()?;
        let (n, t_steps, classes) = if oshape.len() >= 3 {
            (oshape[0] as usize, oshape[1] as usize, oshape[2] as usize)
        } else {
            (0, 0, 0)
        };

        Ok(decode_batch_output(
            odata,
            n,
            t_steps,
            classes,
            batch.len(),
            &self.dict,
        ))
    }
}

/// Разобрать выход распознавателя в ровно `count` подписей.
///
/// Подписи всегда идут в порядке слотов батча: строка и её бокс никогда не
/// смещаются. Отсутствующий слот, выход короче ожидаемого и нулевые размеры
/// (`t_steps`/`classes`) дают `("", 0.0)` — такая строка просто отбрасывается
/// фильтром уверенности, но не сдвигает остальные.
fn decode_batch_output(
    odata: &[f32],
    n: usize,
    t_steps: usize,
    classes: usize,
    count: usize,
    dict: &[String],
) -> Vec<(String, f32)> {
    let mut out = vec![(String::new(), 0.0); count];
    if t_steps == 0 || classes == 0 {
        return out;
    }
    let stride = t_steps.saturating_mul(classes);
    for (slot, entry) in out.iter_mut().enumerate().take(count.min(n)) {
        let start = slot * stride;
        let Some(probs) = odata.get(start..start + stride) else {
            continue;
        };
        let (text, conf) = rec::ctc_decode(probs, t_steps, classes, dict);
        *entry = (text.trim().to_string(), conf);
    }
    out
}

/// Maximum number of lines recognised in one ONNX run.
const MAX_REC_BATCH: usize = 8;
/// Recognition widths are bucketed to this many pixels.
const REC_BUCKET: u32 = 32;
/// Жёсткий порог уверенности: распознавания ниже него — мусор (шум, рамки,
/// случайные штрихи) и отбрасываются ещё до склейки в абзацы. Это нижняя
/// граница поверх настраиваемого `Settings::min_conf` (по умолчанию 0.55).
const REC_MIN_CONF: f32 = 0.45;

/// Bucket key of a recognition width (rounded up to [`REC_BUCKET`] px).
fn rec_bucket(width: u32) -> u32 {
    width.max(8).div_ceil(REC_BUCKET) * REC_BUCKET
}

/// Group line indices into batches of close width.
///
/// Lines are sorted by width, so every returned group shares one bucketed input
/// width (its members differ by less than [`REC_BUCKET`] px) and holds at most
/// `max_batch` lines. The returned number is the padded tensor width.
fn rec_batches(widths: &[u32], max_batch: usize) -> Vec<(u32, Vec<usize>)> {
    let max_batch = max_batch.max(1);
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by_key(|&idx| widths[idx]);
    let mut batches: Vec<(u32, Vec<usize>)> = Vec::new();
    for idx in order {
        let bucket = rec_bucket(widths[idx]);
        match batches.last_mut() {
            Some((net_w, group)) if *net_w == bucket && group.len() < max_batch => group.push(idx),
            _ => batches.push((bucket, vec![idx])),
        }
    }
    batches
}

/// Keep a decoded line when it is not empty and confident enough.
///
/// The [`REC_MIN_CONF`] floor runs before paragraph merging, so noisy
/// recognitions (`УОТОВO`, random strokes) never reach the UI even if the
/// configurable `min_conf` were lowered.
fn push_line(lines: &mut Vec<TextLine>, text: String, conf: f32, rect: [i32; 4]) {
    if !text.is_empty() && conf >= REC_MIN_CONF {
        lines.push(TextLine { text, conf, rect });
    }
}

/// Crop a box `[x, y, w, h]` out of an image (clamped to its bounds).
fn crop(img: &RgbaImage, b: [i32; 4]) -> RgbaImage {
    let (w, h) = img.dimensions();
    let x0 = b[0].clamp(0, w as i32) as u32;
    let y0 = b[1].clamp(0, h as i32) as u32;
    let x1 = (b[0] + b[2]).clamp(0, w as i32) as u32;
    let y1 = (b[1] + b[3]).clamp(0, h as i32) as u32;
    let cw = x1.saturating_sub(x0).max(1);
    let ch = y1.saturating_sub(y0).max(1);
    imageops::crop_imm(img, x0, y0, cw, ch).to_image()
}

/// Read a PaddleOCR dictionary and append the trailing space class.
///
/// Файл обязан быть в UTF-8 (иначе ошибка, а не «кракозябры»): кириллический
/// словарь `dict_cyrillic.txt` состоит из кириллицы, и его нельзя читать как
/// ASCII/latin-1. Разбор (BOM, пробельная строка, класс пробела) — в
/// [`rec::parse_dict`].
fn load_dict(path: &std::path::Path) -> Result<Vec<String>> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("read dict {path:?} (ожидается UTF-8)"))?;
    Ok(rec::parse_dict(&content))
}

/// Минимальный интервал повтора инициализации OCR.
const OCR_RETRY_MIN: Duration = Duration::from_secs(2);
/// Потолок интервала повтора: дальше он не растёт.
const OCR_RETRY_MAX: Duration = Duration::from_secs(120);

/// Следующий интервал повтора: удвоение с потолком [`OCR_RETRY_MAX`].
fn grow_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(OCR_RETRY_MAX)
}

/// Скачать (при необходимости) и загрузить модель.
///
/// Ошибка не завершает воркер: она попадает в статус UI, а повтор выполняется
/// по расписанию (backoff) или по кнопке «Повторить».
fn init_engine(
    shared: &Shared,
    store: &Arc<crate::config::Store>,
    secrets: &Arc<crate::secrets::Secrets>,
    profile: &str,
    lang: &str,
) -> Option<OcrEngine> {
    let cfg = store.snapshot();
    let password = secrets.get("proxy_password").unwrap_or_default();
    shared.set_ocr_status("загрузка моделей OCR…");
    let settings = Settings {
        intra_threads: cfg.ocr.intra_threads,
        ..Settings::default()
    };
    match OcrEngine::new(settings, profile, lang, &cfg.proxy, &password) {
        Ok(engine) => {
            match engine.fallback_reason() {
                // Языковая модель недоступна — работаем на встроенной и честно
                // сообщаем об этом в статусе (кириллица при этом читается
                // латинскими «двойниками» букв).
                Some(reason) => {
                    tracing::warn!(
                        profile,
                        lang,
                        reason = %reason,
                        "используется встроенная модель OCR"
                    );
                    shared.set_ocr_status(format!(
                        "языковая модель недоступна, используется встроенная \
                         (латиница и китайский): {reason}"
                    ));
                }
                None => {
                    tracing::info!(profile, lang, "OCR engine ready");
                    shared.set_ocr_status(format!(
                        "модели загружены ({}) · ожидание стабильного кадра",
                        models::rec_label(lang)
                    ));
                }
            }
            Some(engine)
        }
        Err(e) => {
            // Упала и встроенная модель — прежний повтор по backoff.
            tracing::error!("OCR init failed: {e:#}");
            shared.set_ocr_status(format!("OCR недоступен: {e:#} · повтор автоматически"));
            None
        }
    }
}

/// Spawn the OCR worker thread that consumes cropped frames.
pub fn spawn(
    shared: Shared,
    store: Arc<crate::config::Store>,
    secrets: Arc<crate::secrets::Secrets>,
    rx: FrameReceiver,
    one_shot_rx: OneShotFrameReceiver,
    job_tx: crate::translate::worker::JobSender,
) {
    let worker_shared = shared.clone();
    let builder = std::thread::Builder::new()
        .name("ocr".to_owned())
        .spawn(move || run_worker(shared, store, secrets, rx, one_shot_rx, job_tx));
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток OCR: {e}");
        worker_shared.set_ocr_status(format!("OCR: не удалось запустить поток: {e}"));
    }
}

fn run_worker(
    shared: Shared,
    store: Arc<crate::config::Store>,
    secrets: Arc<crate::secrets::Secrets>,
    rx: FrameReceiver,
    one_shot_rx: OneShotFrameReceiver,
    job_tx: crate::translate::worker::JobSender,
) {
    use crate::config::TranslationMode;

    let cfg0 = store.snapshot();
    let mut profile = cfg0.ocr.model;
    let mut lang = cfg0.ocr.lang;
    let mut intra_threads = cfg0.ocr.intra_threads;
    // Сбой загрузки моделей (например, нет интернета при первом запуске) не
    // завершает поток: статус ошибки виден в UI, попытка повторяется с
    // растущим интервалом, а также по кнопке «Повторить» / смене настроек.
    let mut engine: Option<OcrEngine> = None;
    let mut retry_at = Instant::now();
    let mut backoff = OCR_RETRY_MIN;
    shared.set_ocr_status("загрузка моделей OCR…");

    let stable = Duration::from_millis(350);
    let mut last = [0u8; GRID_CELLS];
    let mut done = [0u8; GRID_CELLS];
    let mut has_done = false;
    let mut checked = [0u8; GRID_CELLS];
    let mut has_checked = false;
    let mut changed_at = Instant::now();
    let mut last_auto: Option<Instant> = None;
    // Отложенный автоперевод: текст, распознанный во время действия
    // ограничителя частоты. Отправляется, как только истечёт `auto_interval_ms`,
    // поэтому перевод не теряется.
    let mut pending: Option<(crate::translate::worker::Payload, [u8; GRID_CELLS])> = None;
    // Принудительный полный цикл (кнопка «Перевести сейчас»): распознать
    // последний кадр заново и перевести его, даже если экран не менялся.
    let mut force_cycle = false;
    // Последний кадр разового перевода области, ожидающий загрузки моделей OCR
    // (версия 0.83): не теряем запрос, если модели ещё инициализируются.
    let mut pending_one_shot: Option<Arc<RgbaImage>> = None;

    loop {
        // Настройки читаются на каждой итерации, поэтому смена профиля
        // модели или режима перевода применяется без перезапуска.
        let cfg = store.snapshot();
        let settings_changed = cfg.ocr.model != profile
            || cfg.ocr.lang != lang
            || cfg.ocr.intra_threads != intra_threads;
        let retry_requested = shared.take_ocr_retry();
        let force_requested = shared.take_ocr_force();
        if force_requested {
            // «Перевести сейчас»: гарантированный полный цикл захват → OCR →
            // перевод, даже если кадр не менялся с прошлого раза.
            force_cycle = true;
            pending = None;
            tracing::debug!("принудительный цикл OCR → перевод");
        }
        if settings_changed || retry_requested {
            if settings_changed {
                profile = cfg.ocr.model.clone();
                lang = cfg.ocr.lang.clone();
                intra_threads = cfg.ocr.intra_threads;
                tracing::info!(
                    profile = %profile,
                    lang = %lang,
                    intra_threads,
                    "настройки OCR изменены — перезагрузка моделей"
                );
            }
            engine = None;
            retry_at = Instant::now();
            backoff = OCR_RETRY_MIN;
        }
        // Инициализация/скачивание моделей: ошибка не завершает поток, а
        // планирует повтор с растущим интервалом.
        if engine.is_none() && Instant::now() >= retry_at {
            engine = init_engine(&shared, &store, &secrets, &profile, &lang);
            if engine.is_some() {
                backoff = OCR_RETRY_MIN;
            } else {
                retry_at = Instant::now() + backoff;
                tracing::warn!(retry_in = ?backoff, "инициализация OCR повторится позже");
                backoff = grow_backoff(backoff);
            }
        }

        // Разовый перевод произвольной области (версия 0.83): кадр приходит из
        // capture-потока отдельной очередью и обрабатывается независимо от
        // паузы и выбранного режима перевода. Постоянный `region` не меняется.
        while let Ok(frame) = one_shot_rx.try_recv() {
            pending_one_shot = Some(frame);
        }
        if engine.is_some()
            && let Some(frame) = pending_one_shot.take()
        {
            recognize_one_shot(engine.as_mut(), &shared, &job_tx, &frame);
        } else if pending_one_shot.is_some() {
            shared.set_ocr_status("разовый перевод области: модели OCR ещё загружаются…");
        }

        // Ограничитель частоты: отложенный текст уходит на перевод сразу, как
        // только истёк `auto_interval_ms` — даже если новых кадров нет.
        let mode_now = TranslationMode::parse(&cfg.ui.translation_mode);
        if mode_now != TranslationMode::Auto {
            pending = None;
        } else if auto_due(last_auto, cfg.ui.auto_interval_ms)
            && let Some((payload, hash)) = pending.take()
        {
            last_auto = Some(Instant::now());
            done = hash;
            has_done = true;
            if job_tx
                .send(crate::translate::worker::Job::Translate(payload))
                .is_err()
            {
                tracing::warn!("OCR: канал перевода закрыт — результат не отправлен");
            }
        }

        let frame = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(frame) => frame,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };

        let cur = luma_map(&frame);
        if frame_changed(&last, &cur) {
            last = cur;
            changed_at = Instant::now();
            // Экран изменился: немедленно возвращаем захват к 8–10 FPS.
            shared.request_fast_capture(Duration::from_secs(3));
        }

        if changed_at.elapsed() < stable && !force_cycle {
            continue;
        }
        // Skip dirty frames we already validated (prevents re-blanking loops).
        // Принудительный цикл это правило игнорирует: пользователь явно
        // попросил перевести даже неизменившийся экран.
        if !force_cycle && has_checked && !frame_changed(&checked, &cur) {
            continue;
        }
        // Пауза останавливает автозахват, но принудительный цикл «Перевести
        // сейчас» должен работать в любой момент — даже на паузе.
        if shared.is_paused() && !force_cycle {
            continue;
        }

        // Модели ещё не загружены — кадр отбрасываем, но воркер остаётся живым
        // и продолжает попытки инициализации (см. retry/backoff выше).
        let Some(engine) = engine.as_mut() else {
            checked = cur;
            has_checked = true;
            continue;
        };

        // Fallback anti-self-recognition: blank the overlay and OCR a frame
        // captured while it is transparent.
        shared.blank_overlay_for(Duration::from_millis(300));
        let deadline = Instant::now() + Duration::from_millis(200);
        let mut clean = frame;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(30)) {
                Ok(next) => clean = next,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        let clean_hash = luma_map(&clean);

        // Принудительный цикл забираем здесь: он должен выполниться ровно один
        // раз, пока модели загружены (если движок ещё не готов, флаг сохраняется
        // и сработает на следующем кадре).
        let forced = force_cycle;
        force_cycle = false;
        if forced || !has_done || frame_changed(&done, &clean_hash) {
            let mut deferred = false;
            let started = Instant::now();
            // Защита от чтения собственного интерфейса: закрашиваем в копии
            // кадра области, занятые окнами MST (главным и окном перевода).
            // Кадр клонируется только если есть реальное пересечение.
            let windows = shared.mst_windows();
            let masked_frame;
            let ocr_ref: &RgbaImage = if windows.is_empty() {
                clean.as_ref()
            } else {
                let (spx, spy) = cfg.stream_position.unwrap_or((0, 0));
                let (rx, ry) = cfg
                    .region
                    .map(|r| (r.x.max(0), r.y.max(0)))
                    .unwrap_or((0, 0));
                let origin = (spx + rx, spy + ry);
                let overlaps = windows
                    .iter()
                    .any(|w| window_intersection(clean.dimensions(), origin, *w, MST_MASK_PADDING).is_some());
                if overlaps {
                    let mut img = (*clean).clone();
                    mask_mst_windows(&mut img, origin, &windows, MST_MASK_PADDING);
                    masked_frame = img;
                    &masked_frame
                } else {
                    clean.as_ref()
                }
            };
            match engine.recognize(ocr_ref) {
                Ok((lines, paragraphs)) => {
                    let preview: String = paragraphs
                        .iter()
                        .map(|p| p.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" | ");
                    let preview: String = preview.chars().take(240).collect();
                    tracing::info!(
                        ms = started.elapsed().as_millis() as u64,
                        lines = lines.len(),
                        paragraphs = paragraphs.len(),
                        text = %preview,
                        "OCR result"
                    );
                    shared.set_ocr_status(format!(
                        "прогон за {:.0} мс · строк: {} · абзацев: {}",
                        started.elapsed().as_millis(),
                        lines.len(),
                        paragraphs.len()
                    ));
                    let joined: String = paragraphs
                        .iter()
                        .map(|p| p.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !joined.trim().is_empty() {
                        let mut blocks: Vec<crate::shared::OverlayItem> = paragraphs
                            .iter()
                            .map(|p| crate::shared::OverlayItem {
                                rect: p.rect,
                                text: p.text.clone(),
                                source: p.text.clone(),
                            })
                            .collect();
                        blocks.sort_by_key(|b| {
                            std::cmp::Reverse(b.rect[2] as i64 * b.rect[3] as i64)
                        });
                        blocks.truncate(10);

                        // Режим «вручную» / «по горячей клавише» не запускает
                        // перевод сам; «автоматически» — с ограничением частоты.
                        // Принудительный цикл переводит сразу в любом режиме и
                        // без ограничителя частоты.
                        let mode = TranslationMode::parse(&cfg.ui.translation_mode);
                        let payload = crate::translate::worker::Payload {
                            text: joined,
                            blocks,
                        };
                        if forced {
                            last_auto = Some(Instant::now());
                            pending = None;
                            let _ =
                                job_tx.send(crate::translate::worker::Job::Translate(payload));
                        } else if mode != TranslationMode::Auto {
                            pending = None;
                        } else if auto_due(last_auto, cfg.ui.auto_interval_ms) {
                            last_auto = Some(Instant::now());
                            pending = None;
                            let _ =
                                job_tx.send(crate::translate::worker::Job::Translate(payload));
                        } else {
                            // Ограничитель частоты сработал: не теряем результат,
                            // а держим его до истечения `auto_interval_ms`.
                            pending = Some((payload, clean_hash));
                            deferred = true;
                        }
                    } else {
                        pending = None;
                    }
                    shared.set_ocr_result(lines, paragraphs);
                }
                Err(e) => {
                    tracing::warn!("OCR run failed: {e:#}");
                    shared.set_ocr_status(format!("OCR ошибка: {e:#}"));
                }
            }
            if !deferred {
                done = clean_hash;
                has_done = true;
            }
        }
        checked = cur;
        has_checked = true;
    }
}

/// Сторона сетки детектора изменений: 32×32 ячейки (не реже требуемых 32×32).
const GRID_SIDE: usize = 32;
/// Число ячеек сетки.
const GRID_CELLS: usize = GRID_SIDE * GRID_SIDE;
/// Сколько точек внутри ячейки усредняется (выборка 4×4 на ячейку).
const CELL_SAMPLES: u32 = 4;
/// Средняя разница яркости ячейки, начиная с которой она считается изменившейся.
const CELL_DIFF_THRESHOLD: u32 = 10;
/// Сильное изменение одной ячейки: этого достаточно, чтобы кадр считался новым.
const STRONG_CELL_DIFF: u32 = 28;
/// Доля изменившихся ячеек (в процентах), при которой кадр считается изменившимся.
const CHANGED_CELLS_PERCENT: usize = 4;

/// Карта средней яркости по сетке 32×32.
///
/// Каждая ячейка — средняя luma по выборке 4×4 внутри неё, а не яркость одной
/// точки: мелкий шум сжатия усредняется и не выглядит как изменение кадра,
/// а строка текста затрагивает сразу несколько ячеек.
fn luma_map(img: &RgbaImage) -> [u8; GRID_CELLS] {
    let (w, h) = img.dimensions();
    let mut map = [0u8; GRID_CELLS];
    if w == 0 || h == 0 {
        return map;
    }
    for gy in 0..GRID_SIDE {
        let y0 = (gy as u32 * h / GRID_SIDE as u32).min(h - 1);
        let y1 = (((gy as u32 + 1) * h / GRID_SIDE as u32).max(y0 + 1)).min(h);
        for gx in 0..GRID_SIDE {
            let x0 = (gx as u32 * w / GRID_SIDE as u32).min(w - 1);
            let x1 = (((gx as u32 + 1) * w / GRID_SIDE as u32).max(x0 + 1)).min(w);
            let step_x = ((x1 - x0) / CELL_SAMPLES).max(1);
            let step_y = ((y1 - y0) / CELL_SAMPLES).max(1);
            let mut sum = 0u32;
            let mut n = 0u32;
            for sy in 0..CELL_SAMPLES {
                let y = (y0 + sy * step_y).min(y1 - 1);
                for sx in 0..CELL_SAMPLES {
                    let x = (x0 + sx * step_x).min(x1 - 1);
                    let p = img.get_pixel(x, y);
                    sum += (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
                    n += 1;
                }
            }
            map[gy * GRID_SIDE + gx] = (sum / n.max(1)) as u8;
        }
    }
    map
}

/// Разница двух карт: `(число изменившихся ячеек, максимальная разница ячейки)`.
fn diff_cells(a: &[u8; GRID_CELLS], b: &[u8; GRID_CELLS]) -> (usize, u32) {
    let mut changed = 0usize;
    let mut max_diff = 0u32;
    for (x, y) in a.iter().zip(b.iter()) {
        let diff = (*x as i32 - *y as i32).unsigned_abs();
        if diff > CELL_DIFF_THRESHOLD {
            changed += 1;
        }
        max_diff = max_diff.max(diff);
    }
    (changed, max_diff)
}

/// Изменился ли кадр: хотя бы одна ячейка изменилась сильнее [`STRONG_CELL_DIFF`]
/// либо доля изменившихся ячеек превышает [`CHANGED_CELLS_PERCENT`] %.
fn frame_changed(a: &[u8; GRID_CELLS], b: &[u8; GRID_CELLS]) -> bool {
    let (changed, max_diff) = diff_cells(a, b);
    max_diff > STRONG_CELL_DIFF || changed * 100 >= GRID_CELLS * CHANGED_CELLS_PERCENT
}

/// Истёк ли интервал автоперевода после прошлой отправки.
fn auto_due(last_auto: Option<Instant>, interval_ms: u64) -> bool {
    last_auto
        .map(|at| at.elapsed().as_millis() as u64 >= interval_ms)
        .unwrap_or(true)
}

/// Нейтральный серый цвет, которым закрашиваются окна MST в кадре OCR.
const MST_MASK_COLOR: [u8; 4] = [0x80, 0x80, 0x80, 0xFF];
/// Дополнительный запас вокруг окна MST при маскировании, px (2–4 по ТЗ).
const MST_MASK_PADDING: i32 = 3;

/// Пересечение прямоугольника окна с кадром в локальных координатах кадра.
///
/// `frame_size` — размеры кадра `(w, h)`, `origin` — экранная (физическая)
/// координата пикселя `(0, 0)` кадра, `window` — окно `[x, y, w, h]` в тех же
/// физических координатах рабочего стола, `padding` — запас вокруг окна.
/// Возвращает локальный прямоугольник `[x, y, w, h]` или `None`, если окно не
/// пересекается с кадром.
fn window_intersection(
    frame_size: (u32, u32),
    origin: (i32, i32),
    window: [i32; 4],
    padding: i32,
) -> Option<[u32; 4]> {
    let (fw, fh) = (frame_size.0 as i32, frame_size.1 as i32);
    if window[2] <= 0 || window[3] <= 0 || fw <= 0 || fh <= 0 {
        return None;
    }
    // Окно в координатах кадра (пиксель кадра (0,0) — экранная точка `origin`).
    let wx = window[0] - origin.0;
    let wy = window[1] - origin.1;
    let x0 = (wx - padding).max(0);
    let y0 = (wy - padding).max(0);
    let x1 = (wx + window[2] + padding).min(fw);
    let y1 = (wy + window[3] + padding).min(fh);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

/// Закрасить в кадре области, закрытые окнами MST, нейтральным серым, чтобы
/// детектор и распознаватель полностью игнорировали текст внутри интерфейса
/// приложения (и не переводили собственный перевод по кругу).
///
/// Возвращает количество окон, которые действительно пересеклись с кадром.
fn mask_mst_windows(
    frame: &mut RgbaImage,
    origin: (i32, i32),
    windows: &[[i32; 4]],
    padding: i32,
) -> usize {
    let size = frame.dimensions();
    let mut masked = 0;
    for &window in windows {
        let Some([x, y, w, h]) = window_intersection(size, origin, window, padding) else {
            continue;
        };
        masked += 1;
        for yy in y..y + h {
            for xx in x..x + w {
                frame.put_pixel(xx, yy, Rgba(MST_MASK_COLOR));
            }
        }
    }
    masked
}

/// Распознать кадр разового перевода области и сразу отправить его на перевод.
///
/// Вызывается OCR-воркером для кадров из [`OneShotFrameReceiver`] **до** любых
/// проверок паузы и режима перевода: пользователь явно попросил перевести
/// именно этот прямоугольник. Сохранённая область (`region`) и состояние
/// `paused` не меняются, поэтому после разового перевода постоянный мониторинг
/// не включается.
fn recognize_one_shot(
    engine: Option<&mut OcrEngine>,
    shared: &Shared,
    job_tx: &crate::translate::worker::JobSender,
    frame: &RgbaImage,
) {
    let Some(engine) = engine else {
        shared.set_ocr_status(
            "разовый перевод области: модели OCR ещё загружаются — повторите запрос",
        );
        return;
    };
    let started = Instant::now();
    match engine.recognize(frame) {
        Ok((lines, paragraphs)) => {
            let joined: String = paragraphs
                .iter()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let preview: String = joined.chars().take(240).collect();
            tracing::info!(
                ms = started.elapsed().as_millis() as u64,
                lines = lines.len(),
                paragraphs = paragraphs.len(),
                text = %preview,
                "OCR result (snip-and-translate)"
            );
            shared.set_ocr_status(format!(
                "разовый перевод области: распознано за {:.0} мс · строк: {} · абзацев: {}",
                started.elapsed().as_millis(),
                lines.len(),
                paragraphs.len()
            ));
            let mut blocks: Vec<crate::shared::OverlayItem> = paragraphs
                .iter()
                .map(|p| crate::shared::OverlayItem {
                    rect: p.rect,
                    text: p.text.clone(),
                    source: p.text.clone(),
                })
                .collect();
            blocks.sort_by_key(|b| std::cmp::Reverse(b.rect[2] as i64 * b.rect[3] as i64));
            blocks.truncate(10);
            shared.set_ocr_result(lines, paragraphs);
            if joined.trim().is_empty() {
                shared.set_translation_status("разовый перевод области: текст не распознан");
                return;
            }
            shared.set_translation_status("разовый перевод области: перевод…");
            if job_tx
                .send(crate::translate::worker::Job::Translate(
                    crate::translate::worker::Payload {
                        text: joined,
                        blocks,
                    },
                ))
                .is_err()
            {
                tracing::warn!("OCR: канал перевода закрыт — разовый перевод не отправлен");
            }
        }
        Err(e) => {
            tracing::warn!("разовый OCR области не удался: {e:#}");
            shared.set_ocr_status(format!("разовый OCR области: ошибка: {e:#}"));
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;


    fn solid(w: u32, h: u32, luma: u8) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([luma, luma, luma, 255]))
    }

    /// Горизонтальная «строка текста» на однотонном фоне.
    fn with_text_line(mut img: RgbaImage) -> RgbaImage {
        let (w, _h) = img.dimensions();
        for y in 140..165 {
            for x in 40..w.saturating_sub(40) {
                img.put_pixel(x, y, Rgba([20, 20, 20, 255]));
            }
        }
        img
    }

    /// Детерминированный «шум сжатия»: ±2 к каждому каналу каждого пикселя.
    fn with_compression_noise(img: &RgbaImage) -> RgbaImage {
        let mut out = img.clone();
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for px in out.pixels_mut() {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let delta = ((seed >> 33) % 5) as i32 - 2;
            for c in 0..3 {
                let v = px[c] as i32 + delta;
                px[c] = v.clamp(0, 255) as u8;
            }
        }
        out
    }

    /// Режим «Авто» не забирает все ядра: ONNX получает не больше 4 потоков
    /// (и не ноль), чтобы OCR не мешал GUI и остальной системе.
    #[test]
    fn auto_onnx_threads_are_capped_at_four() {
        let expected = std::thread::available_parallelism()
            .map(|n| n.get().min(4))
            .unwrap_or(2);
        assert_eq!(default_threads(), expected);
        assert!(
            (1..=4).contains(&default_threads()),
            "потоков ONNX: {}",
            default_threads()
        );
    }

    #[test]
    fn grid_is_at_least_32_by_32_cells() {
        let map = luma_map(&solid(64, 64, 128));
        assert_eq!(map.len(), GRID_CELLS);
        assert_eq!(GRID_CELLS, 32 * 32);
    }

    #[test]
    fn luma_map_averages_pixels_inside_a_cell() {
        // Левая половина чёрная, правая белая: ячейки левого столбца тёмные.
        let mut img = solid(320, 320, 255);
        for y in 0..320 {
            for x in 0..160 {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let map = luma_map(&img);
        let left = map[GRID_SIDE / 2 * GRID_SIDE];
        let right = map[GRID_SIDE / 2 * GRID_SIDE + GRID_SIDE - 1];
        assert!(left < 20, "left={left}");
        assert!(right > 235, "right={right}");
    }

    #[test]
    fn changed_text_line_is_detected() {
        let base = solid(640, 360, 240);
        let text = with_text_line(base.clone());
        let before = luma_map(&base);
        let after = luma_map(&text);
        assert!(!frame_changed(&before, &before));
        assert!(frame_changed(&before, &after));
    }

    #[test]
    fn compression_noise_is_ignored() {
        let base = solid(640, 360, 240);
        let noisy = with_compression_noise(&base);
        let before = luma_map(&base);
        let after = luma_map(&noisy);
        let (changed, max_diff) = diff_cells(&before, &after);
        assert!(max_diff <= CELL_DIFF_THRESHOLD, "max_diff={max_diff}");
        assert!(!frame_changed(&before, &after), "changed={changed}");
    }

    #[test]
    fn auto_interval_gate_defers_then_releases() {
        assert!(auto_due(None, 500));
        let now = Instant::now();
        assert!(!auto_due(Some(now), 500));
        let past = now.checked_sub(Duration::from_millis(600)).expect("instant");
        assert!(auto_due(Some(past), 500));
    }

    /// Батчинг распознавателя: похожие ширины попадают в один прогон, каждая
    /// строка встречается ровно один раз, размер батча ограничен.
    #[test]
    fn rec_batches_group_similar_widths() {
        let widths = [100u32, 105, 300, 640, 90];
        let batches = rec_batches(&widths, 4);

        let mut seen: Vec<usize> = batches
            .iter()
            .flat_map(|(_, group)| group.iter().copied())
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 2, 3, 4], "потеряна или задвоена строка");

        // 100 и 105 — одна корзина (128), 300 и 640 — свои.
        let near = batches
            .iter()
            .find(|(_, group)| group.contains(&0))
            .expect("группа для 100px");
        assert!(near.1.contains(&1), "близкие ширины не объединены");
        assert_eq!(near.0, 128);
        assert!(batches.iter().all(|(_, group)| group.len() <= 4));
        // Ширина тензора батча — это корзина самой широкой строки группы.
        for (net_w, group) in &batches {
            let widest = group.iter().map(|&idx| widths[idx]).max().expect("группа");
            assert_eq!(*net_w, rec_bucket(widest));
            assert_eq!(*net_w % REC_BUCKET, 0);
        }
    }

    /// Батч не превышает лимит даже внутри одной корзины.
    #[test]
    fn rec_batches_split_when_the_limit_is_reached() {
        let widths = [100u32; 5];
        let batches = rec_batches(&widths, 2);
        assert_eq!(batches.len(), 3);
        assert!(batches.iter().all(|(_, group)| group.len() <= 2));
        assert_eq!(
            batches.iter().map(|(_, g)| g.len()).sum::<usize>(),
            widths.len()
        );
    }

    /// Пустой вход — пустой набор батчей.
    #[test]
    fn rec_batches_of_nothing_is_empty() {
        assert!(rec_batches(&[], MAX_REC_BATCH).is_empty());
    }

    /// Словарь для тестов декодирования батча: blank + 'a' + 'b'.
    fn batch_dict() -> Vec<String> {
        ["a", "b"].iter().map(|s| s.to_string()).collect()
    }

    /// Два слота с разными текстами декодируются строго в свои позиции.
    #[test]
    fn batch_output_keeps_slots_aligned() {
        let dict = batch_dict();
        let classes = 3; // blank, 'a', 'b'
        let t_steps = 1;
        let mut data = vec![0.0f32; 2 * classes];
        data[1] = 0.9; // слот 0 → 'a'
        data[classes + 2] = 0.9; // слот 1 → 'b'
        let decoded = decode_batch_output(&data, 2, t_steps, classes, 2, &dict);
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].0, "a");
        assert_eq!(decoded[1].0, "b");
    }

    /// Выход короче ожидаемого: недостающие слоты пустые, порядок сохранён.
    #[test]
    fn batch_output_pads_a_short_tensor() {
        let dict = batch_dict();
        let classes = 3;
        let mut data = vec![0.0f32; classes];
        data[2] = 0.9; // слот 0 → 'b'
        let decoded = decode_batch_output(&data, 1, 1, classes, 3, &dict);
        assert_eq!(decoded.len(), 3, "длина выхода должна равняться числу слотов");
        assert_eq!(decoded[0].0, "b");
        assert_eq!(decoded[1], (String::new(), 0.0));
        assert_eq!(decoded[2], (String::new(), 0.0));
    }

    /// `n` меньше числа ожидаемых слотов — лишние слоты пустые.
    #[test]
    fn batch_output_with_fewer_tensor_slots_is_padded() {
        let dict = batch_dict();
        let classes = 3;
        let mut data = vec![0.0f32; classes];
        data[1] = 0.9; // слот 0 → 'a'
        let decoded = decode_batch_output(&data, 1, 1, classes, 2, &dict);
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].0, "a");
        assert_eq!(decoded[1], (String::new(), 0.0));
    }

    /// Нулевые `t_steps`/`classes` — все слоты пустые, паники нет.
    #[test]
    fn batch_output_with_zero_shape_is_empty() {
        let dict = batch_dict();
        let decoded = decode_batch_output(&[], 2, 0, 0, 2, &dict);
        assert_eq!(decoded.len(), 2);
        assert!(
            decoded
                .iter()
                .all(|(text, conf)| text.is_empty() && *conf == 0.0)
        );
    }

    /// Число потоков ONNX по умолчанию — по ядрам CPU, и его можно задать.
    #[test]
    fn onnx_threads_default_to_the_cpu_count() {
        let auto = Settings::default();
        assert_eq!(auto.intra_threads, 0);
        assert_eq!(auto.threads(), default_threads());
        assert!(auto.threads() >= 1);

        let fixed = Settings {
            intra_threads: 3,
            ..Settings::default()
        };
        assert_eq!(fixed.threads(), 3);
    }

    /// Повтор инициализации OCR: интервал удваивается и упирается в потолок.
    #[test]
    fn ocr_retry_backoff_grows_and_is_capped() {
        assert_eq!(grow_backoff(OCR_RETRY_MIN), Duration::from_secs(4));
        assert_eq!(
            grow_backoff(Duration::from_secs(8)),
            Duration::from_secs(16)
        );
        assert_eq!(
            grow_backoff(Duration::from_secs(100)),
            OCR_RETRY_MAX
        );
        assert_eq!(grow_backoff(OCR_RETRY_MAX), OCR_RETRY_MAX);
        assert_eq!(grow_backoff(OCR_RETRY_MAX * 4), OCR_RETRY_MAX);
    }

    /// Словарь читается как UTF-8: кириллица сохраняется, а не превращается в
    /// латинские «двойники» (проверяется на файле с BOM и CRLF).
    #[test]
    fn load_dict_reads_a_cyrillic_utf8_dictionary() {
        let dir = std::env::temp_dir().join("mst-dict-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dict_cyrillic.txt");
        std::fs::write(&path, "\u{feff} \r\nА\r\nБ\r\nВ\r\nЁ\r\nё\r\n").unwrap();

        let dict = load_dict(&path).expect("словарь читается");
        assert_eq!(dict.first().map(String::as_str), Some(" "));
        assert!(dict.iter().any(|s| s == "А"));
        assert!(dict.iter().any(|s| s == "Ё"));
        assert!(dict.iter().any(|s| s == "ё"));
        // Класс пробела добавлен в конец, «\r» в символах не осталось.
        assert_eq!(dict.last().map(String::as_str), Some(" "));
        assert!(dict.iter().all(|s| !s.contains('\r')));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Окружение ort — одно на процесс. Повторная инициализация при смене
    /// языка / перезагрузке моделей переиспользует его и не падает с ошибкой
    /// `only one environment is allowed per process`.
    #[test]
    fn ort_environment_is_a_process_singleton() {
        let first = ort_env().expect("первая инициализация ort");
        let second = ort_env().expect("повторная инициализация должна переиспользовать окружение");
        assert!(
            std::ptr::eq(first, second),
            "окружение ort было пересоздано при повторной инициализации"
        );
        // Прямой повтор `ort::init().build()` запрещён именно той ошибкой,
        // которая ломала смену языка; наш провайдер окружения не падает.
        assert!(
            ort::init().build().is_err(),
            "ort неожиданно разрешил второе окружение в процессе"
        );
        assert!(ort_env().is_ok(), "повторный вызов ort_env сломался");
    }

    /// Жёсткий порог уверенности: мусорные распознавания (< 0.45) отсекаются
    /// ещё до склейки в абзацы.
    #[test]
    fn low_confidence_recognitions_are_dropped_before_merging() {
        let mut lines = Vec::new();
        push_line(&mut lines, "УОТОВO".to_string(), 0.30, [0, 0, 60, 18]);
        push_line(&mut lines, "I Hыйи".to_string(), 0.44, [0, 20, 60, 18]);
        push_line(&mut lines, "Google".to_string(), 0.90, [0, 40, 60, 18]);
        assert_eq!(lines.len(), 1, "мусор прошёл порог уверенности");
        assert_eq!(lines[0].text, "Google");
        // Порог — не ниже требуемых 0.45 (проверяется на этапе компиляции).
        const { assert!(REC_MIN_CONF >= 0.45) };
    }

    /// Пересечение прямоугольника окна с кадром считается в локальных
    /// координатах кадра и обрезается по его границам.
    #[test]
    fn window_intersection_is_clamped_to_the_frame() {
        // Окно целиком внутри кадра (origin кадра — (100, 100)).
        assert_eq!(
            window_intersection((200, 200), (100, 100), [120, 130, 40, 30], 0),
            Some([20, 30, 40, 30])
        );
        // Запас расширяет область, но не выходит за край кадра.
        assert_eq!(
            window_intersection((200, 200), (0, 0), [0, 0, 40, 30], 3),
            Some([0, 0, 43, 33])
        );
        // Окно, прижатое к правому нижнему краю, обрезается по кадру.
        assert_eq!(
            window_intersection((200, 200), (0, 0), [180, 190, 100, 100], 3),
            Some([177, 187, 23, 13])
        );
        // Окно вне кадра — пересечения нет.
        assert_eq!(
            window_intersection((200, 200), (0, 0), [500, 500, 40, 40], 0),
            None
        );
        // Нулевые/отрицательные размеры окна игнорируются.
        assert_eq!(
            window_intersection((200, 200), (0, 0), [10, 10, 0, 40], 0),
            None
        );
    }

    /// Маскирование закрашивает пересекающуюся часть кадра нейтральным серым, а
    /// фон вокруг неё остаётся нетронутым (детектор эти окна уже не увидит).
    #[test]
    fn mask_blanks_the_overlapping_window_region() {
        let mut frame = solid(100, 80, 0xFF);
        let masked = mask_mst_windows(&mut frame, (0, 0), &[[20, 10, 40, 30]], 0);
        assert_eq!(masked, 1);
        // Внутри окна — серый 0x80.
        assert_eq!(frame.get_pixel(30, 20).0, MST_MASK_COLOR);
        assert_eq!(frame.get_pixel(59, 39).0, MST_MASK_COLOR);
        // За пределами окна фон не изменился.
        assert_eq!(frame.get_pixel(10, 5).0, [0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(frame.get_pixel(70, 60).0, [0xFF, 0xFF, 0xFF, 0xFF]);
    }

    /// Окно вне кадра ничего не маскирует и не портит кадр.
    #[test]
    fn mask_skips_windows_outside_the_frame() {
        let mut frame = solid(64, 64, 0x20);
        let masked = mask_mst_windows(&mut frame, (1000, 1000), &[[10, 10, 40, 40]], 3);
        assert_eq!(masked, 0);
        assert!(frame.pixels().all(|p| p.0 == [0x20, 0x20, 0x20, 0xFF]));
    }
}
