//! Local OCR (PP-OCRv4) via ONNX Runtime.
//!
//! `OcrEngine::recognize` выполняет **ровно один прогон** на снимок области:
//! `preprocess → det (DBNet) → rec (CRNN + CTC) → sort & join`. Распознаватель
//! (модель + словарь) выбирается по `ocr.lang`: cyrillic / latin / japanese
//! модели скачиваются рядом со встроенным набором PP-OCRv4 (см.
//! [`models::lang_rec`]). Воркер [`spawn`] получает готовые снимки выделенной
//! области, распознаёт каждый из них один раз и отправляет текст на перевод.

pub mod det;
pub mod merge;
pub mod models;
pub mod preprocess;
pub mod rec;

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use image::{imageops, RgbaImage};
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

/// Очередь снимков области (Spectacle / портал) для OCR-воркера.
///
/// В версии 0.91 постоянного видеопотока нет: capture-поток MST отсутствует,
/// поэтому воркер получает только готовые PNG-снимки выделенной области.
pub type SnipFrameSender = SyncSender<Arc<RgbaImage>>;
pub type SnipFrameReceiver = Receiver<Arc<RgbaImage>>;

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
    /// Игровая предобработка: 2× (CatmullRom) + grayscale + автоинверсия +
    /// бинаризация Оцу (0.93).
    pub game_preprocess: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // 1920: широкие строки игровых субтитров (особенно после 2×
            // увеличения) не сжимаются и не теряют символы.
            det_limit: 1920,
            // Стандартные пороги RapidOCR DBNet.
            det_thresh: 0.3,
            box_thresh: 0.5,
            // 1.6 (0.93): ровно как в эталонном Python-скрипте. Завышенный
            // unclip (1.8–2.0) раздувал боксы так, что соседние слова
            // накладывались и слипались.
            unclip: 1.6,
            rec_height: 48,
            // 3200 (0.95.6): распознаватель CRNN в RapidOCR/PaddleOCR имеет
            // динамическую ширину входа и не сжимает длинные строки. После 2×
            // увеличения и масштабирования до высоты 48 px строка абзаца имеет
            // ширину 1400–2200 px, поэтому прежний лимит 640 px сжимал её по
            // горизонтали в 2.5–3 раза — буквы превращались в нечитаемые
            // вертикальные чёрточки, и из абзаца терялись строки и слова.
            rec_max_width: 3200,
            // 0.45 (0.95.6): выровнен с жёстким порогом [`REC_MIN_CONF`],
            // чтобы строки на стилизованных игровых шрифтах с уверенностью
            // 0.46–0.54 не отбрасывались целиком.
            min_conf: 0.45,
            // 1 (0.95.5): детектор RapidOCR выделяет каждое слово отдельным
            // боксом, поэтому `min_len = 2` выбрасывал однобуквенные слова
            // (`I`, `a`, `A`) ещё до склейки строки — из английских предложений
            // пропадали артикли и местоимения. Одиночные знаки препинания и шум
            // по-прежнему отсекаются проверкой `is_alphanumeric()` в
            // [`merge::filter`].
            min_len: 1,
            intra_threads: 0,
            game_preprocess: true,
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
    /// Имя входного тензора детектора (в RapidOCR/PP-OCR — `x`).
    det_input: String,
    /// Имя входного тензора распознавателя (в PP-OCR — `x`).
    rec_input: String,
    dict: Vec<String>,
    settings: Settings,
    /// Причина отката на встроенную модель (языковая пара недоступна).
    fallback_reason: Option<String>,
}

/// Имя первого тензора из списка входов/выходов ONNX-сессии.
///
/// RapidOCR/PP-OCR называет вход `x`, а выход — `fetch_name_0` (или
/// `save_infer_model/scale_0.tmp_1`). Опираться на конкретные имена нельзя,
/// поэтому берётся **первый** вход и **первый** выход сессии.
fn first_tensor_name(names: &[&str]) -> Option<String> {
    names.first()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
}

/// Имена входа и выхода сессии (`session.inputs()[0]` / `session.outputs()[0]`).
fn io_names(session: &Session) -> (String, Option<String>) {
    let input_names: Vec<&str> = session.inputs().iter().map(|i| i.name()).collect();
    let output_names: Vec<&str> = session.outputs().iter().map(|o| o.name()).collect();
    (
        first_tensor_name(&input_names).unwrap_or_else(|| "x".to_owned()),
        first_tensor_name(&output_names),
    )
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
        // Имена тензоров RapidOCR: вход `x`, выход `fetch_name_0`. Берём первый
        // вход и первый выход сессии, поэтому работают любые ревизии моделей.
        let (det_input, det_output) = io_names(&det);
        let (rec_input, rec_output) = io_names(&rec);
        tracing::info!(
            det.input = %det_input,
            det.output = det_output.as_deref().unwrap_or("-"),
            rec.input = %rec_input,
            rec.output = rec_output.as_deref().unwrap_or("-"),
            "OCR tensor names"
        );
        Ok(Self {
            _env: env,
            det,
            rec,
            det_input,
            rec_input,
            dict,
            settings,
            fallback_reason: paths.fallback_reason,
        })
    }

    /// Причина отката на встроенную модель OCR (`None` — загружена выбранная).
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    /// Включить/выключить игровую предобработку без перезагрузки моделей.
    pub fn set_preprocess(&mut self, game_preprocess: bool) {
        self.settings.game_preprocess = game_preprocess;
    }

    /// Recognise all text in a cropped region image — ровно один прогон:
    /// `preprocess → det → rec → sort & join`.
    pub fn recognize(&mut self, img: &RgbaImage) -> Result<(Vec<TextLine>, Vec<Paragraph>)> {
        // Игровая предобработка (0.93): 2× CatmullRom → grayscale →
        // автоинверсия тёмного фона → бинаризация Оцу → 3 канала RGB.
        let prepared: RgbaImage = if self.settings.game_preprocess {
            preprocess::preprocess_game_image(&image::DynamicImage::ImageRgba8(img.clone()))
                .to_rgba8()
        } else {
            img.clone()
        };
        let img = &prepared;
        // Детекция в отдельном блоке: выходные тензоры детектора отпускаются до
        // запуска распознавателя (иначе `self.det` остаётся занятым).
        let boxes = {
            let (data, nw, nh, sx, sy) = preprocess::to_det_tensor(img, self.settings.det_limit);
            let shape = [1i64, 3, nh as i64, nw as i64];
            let input = ort::value::Tensor::from_array((shape, data.into_boxed_slice()))?;
            let outputs = self.det.run(ort::inputs![self.det_input.as_str() => input])?;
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
                DET_MIN_SIZE,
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
        let mut lines = self.recognize_crops(&crops);
        // Порядок строк с учётом 2× масштаба игровой предобработки:
        // `(y / 20).round()`, затем `x` — слова одной строки идут строго слева
        // направо, без перескоков.
        preprocess::sort_lines_by_rows(&mut lines);

        // Мусор отбрасывается по одному боксу, затем боксы одной строки
        // объединяются через одиночный пробел — ровно как в эталонном
        // Python-скрипте.
        let lines = merge::filter(lines, self.settings.min_conf, self.settings.min_len);
        let lines = merge::join_row_words(lines);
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
        let outputs = self.rec.run(ort::inputs![self.rec_input.as_str() => input])?;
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
/// Минимальный размер компонента детектора в пикселях карты вероятностей.
///
/// `3` — значение RapidOCR по умолчанию (0.95.5): прежние `4` px отбрасывали
/// мелкие короткие слова (`I`, `a`) ещё на этапе детекции, хотя распознаватель
/// прочитал бы их уверенно.
const DET_MIN_SIZE: usize = 3;
/// Recognition widths are bucketed to this many pixels.
const REC_BUCKET: u32 = 32;
/// Жёсткий порог уверенности: распознавания ниже него — мусор (шум, рамки,
/// случайные штрихи) и отбрасываются ещё до склейки в абзацы. Это нижняя
/// граница поверх настраиваемого `Settings::min_conf` (в 0.95.6 порог выровнен
/// и тоже равен 0.45).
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
        game_preprocess: cfg.ocr.game_preprocess,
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
                        "выбранная модель OCR недоступна, используется встроенная быстрая \
                         (PP-OCRv4 Mobile, латиница и китайский): {reason}"
                    ));
                }
                None => {
                    tracing::info!(profile, lang, "OCR engine ready");
                    shared.set_ocr_status(format!(
                        "модели загружены ({}) · ожидание стабильного кадра",
                        models::profile_rec_label(profile, lang)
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
/// Spawn the OCR worker thread that consumes screenshots of the selected area.
pub fn spawn(
    shared: Shared,
    store: Arc<crate::config::Store>,
    secrets: Arc<crate::secrets::Secrets>,
    rx: SnipFrameReceiver,
    job_tx: crate::translate::worker::JobSender,
) {
    let worker_shared = shared.clone();
    let builder = std::thread::Builder::new()
        .name("ocr".to_owned())
        .spawn(move || run_worker(shared, store, secrets, rx, job_tx));
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток OCR: {e}");
        worker_shared.set_ocr_status(format!("OCR: не удалось запустить поток: {e}"));
    }
}

/// Цикл OCR-воркера: ждёт снимок области, распознаёт его **ровно один раз** и
/// отправляет текст на перевод (версия 0.93 — без постоянного видеопотока).
fn run_worker(
    shared: Shared,
    store: Arc<crate::config::Store>,
    secrets: Arc<crate::secrets::Secrets>,
    rx: SnipFrameReceiver,
    job_tx: crate::translate::worker::JobSender,
) {
    let cfg0 = store.snapshot();
    let mut profile = cfg0.ocr.model;
    let mut lang = cfg0.ocr.lang;
    let mut intra_threads = cfg0.ocr.intra_threads;
    let mut game_preprocess = cfg0.ocr.game_preprocess;
    // Модели загружаются при первом снимке: запуск программы мгновенный, а
    // скачивание RapidOCR не мешает работе ручного переводчика.
    let mut engine: Option<OcrEngine> = None;
    let mut retry_at = Instant::now();
    let mut backoff = OCR_RETRY_MIN;
    // Снимок, ожидающий загрузки моделей: запрос пользователя не теряется.
    let mut pending: Option<Arc<RgbaImage>> = None;
    shared.set_ocr_status("модели загружаются при первом снимке области");

    loop {
        let cfg = store.snapshot();
        let settings_changed = cfg.ocr.model != profile
            || cfg.ocr.lang != lang
            || cfg.ocr.intra_threads != intra_threads;
        let retry_requested = shared.take_ocr_retry();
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
                shared.set_ocr_status("настройки OCR изменены — модели перезагружаются…");
            }
            engine = None;
            retry_at = Instant::now();
            backoff = OCR_RETRY_MIN;
        }

        // Игровая предобработка переключается без перезагрузки моделей.
        if cfg.ocr.game_preprocess != game_preprocess {
            game_preprocess = cfg.ocr.game_preprocess;
            if let Some(engine) = engine.as_mut() {
                engine.set_preprocess(game_preprocess);
            }
            tracing::info!(game_preprocess, "игровая предобработка OCR изменена");
            shared.set_ocr_status(if game_preprocess {
                "игровая предобработка включена (2× + автоинверсия + Оцу)"
            } else {
                "игровая предобработка выключена"
            });
        }

        // Новые снимки области (последний важнее предыдущих).
        while let Ok(frame) = rx.try_recv() {
            pending = Some(frame);
        }

        // Прогрев моделей (0.95): демон просит загрузить ONNX-сессии сразу при
        // старте, чтобы первое нажатие системного шортката не ждало загрузки.
        let warm = shared.take_ocr_warm();

        if (pending.is_some() || warm) && engine.is_none() && Instant::now() >= retry_at {
            if warm && pending.is_none() {
                shared.set_ocr_status("загрузка моделей OCR (прогрев демона)…");
            }
            engine = init_engine(&shared, &store, &secrets, &profile, &lang);
            if engine.is_some() {
                backoff = OCR_RETRY_MIN;
                if warm && pending.is_none() {
                    shared.set_ocr_status("модели OCR загружены — готов к снимку области");
                }
            } else {
                retry_at = Instant::now() + backoff;
                backoff = grow_backoff(backoff);
            }
        }

        if let Some(frame) = pending.clone()
            && let Some(engine) = engine.as_mut()
        {
            pending = None;
            // Один снимок — ровно один прогон: preprocess → det → rec → sort & join.
            shared.set_ocr_status("распознавание снимка области…");
            recognize_and_translate(engine, &shared, &job_tx, &frame);
            shared.wake_ui();
        }

        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(frame) => pending = Some(frame),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Распознать снимок области и сразу отправить текст на перевод.
///
/// Результат попадает в общее поле перевода главного окна
/// (`manual_result`), а исходный текст — в поле ввода и блок «Исходный текст».
fn recognize_and_translate(
    engine: &mut OcrEngine,
    shared: &Shared,
    job_tx: &crate::translate::worker::JobSender,
    frame: &RgbaImage,
) {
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
                "OCR result (snip)"
            );
            let line_count = lines.len();
            let paragraph_count = paragraphs.len();
            shared.set_ocr_result(lines, paragraphs);
            shared.set_ocr_status(format!(
                "распознано за {:.0} мс · строк: {line_count} · абзацев: {paragraph_count}",
                started.elapsed().as_millis()
            ));
            if joined.trim().is_empty() {
                shared.set_manual_status("текст не распознан");
                shared.set_status("На снимке области не найден текст");
                // Окно результата не появится — снимок считаем завершённым.
                shared.lock().snip_active = false;
                return;
            }
            {
                let mut s = shared.lock();
                s.manual_source = joined.clone();
                // Тот же текст не должен уходить повторно как автоперевод.
                s.manual_last_request = Some(joined.trim().to_string());
                s.manual_last_edit = None;
            }
            shared.set_manual_status("перевод…");
            shared.set_status("Текст распознан — перевод…");
            if job_tx
                .send(crate::translate::worker::Job::TranslateText(joined))
                .is_err()
            {
                tracing::warn!("OCR: канал перевода закрыт — результат не отправлен");
                shared.set_manual_error("канал перевода закрыт");
            }
        }
        Err(e) => {
            tracing::warn!("OCR снимка не удался: {e:#}");
            shared.set_ocr_status(format!("OCR ошибка: {e:#}"));
            shared.set_status("Распознавание не удалось");
            shared.lock().snip_active = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    /// Имя входа/выхода сессии: берётся первый (`x`, `fetch_name_0`), пустые
    /// имена игнорируются.
    #[test]
    fn first_tensor_name_picks_the_first_non_empty() {
        assert_eq!(first_tensor_name(&["x"]), Some("x".to_string()));
        assert_eq!(
            first_tensor_name(&["fetch_name_0", "ignored"]),
            Some("fetch_name_0".to_string())
        );
        assert_eq!(first_tensor_name(&["  x  "]), Some("x".to_string()));
        assert_eq!(first_tensor_name(&["", "second"]), None);
        assert_eq!(first_tensor_name(&[]), None);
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

    /// Детектор работает с limit_side_len = 1920 и стандартными порогами
    /// RapidOCR DBNet (`thresh = 0.3`, `box_thresh = 0.5`, `unclip = 1.6`),
    /// как в эталонном Python-скрипте; игровая предобработка включена.
    #[test]
    fn detector_uses_rapidocr_defaults_and_game_preprocess_is_on() {
        let settings = Settings::default();
        assert_eq!(settings.det_limit, 1920);
        assert!(settings.game_preprocess);
        assert!((settings.det_thresh - 0.3).abs() < 1e-6);
        assert!((settings.box_thresh - 0.5).abs() < 1e-6);
        assert!(
            (settings.unclip - 1.6).abs() < 1e-6,
            "unclip {} должен быть 1.6, как в Python-скрипте",
            settings.unclip
        );
        // 3840×1080 (два монитора) сжимается ровно до 1920 по длинной стороне.
        let (w, h) = preprocess::det_input_size(3840, 1080, settings.det_limit);
        assert_eq!(w, 1920);
        assert!(h <= 1920);
        assert_eq!(w % 32, 0);
        assert_eq!(h % 32, 0);
    }

    /// Длинные строки не сжимаются по горизонтали, а порог уверенности
    /// выровнен с `REC_MIN_CONF` (0.95.6): `rec_max_width = 3200` px и
    /// `min_conf = 0.45`, поэтому широкий абзац читается целиком.
    #[test]
    fn long_lines_are_not_squeezed_and_confidence_is_aligned() {
        let settings = Settings::default();
        assert_eq!(
            settings.rec_max_width, 3200,
            "rec_max_width должен быть 3200 px: строка абзаца после 2× и высоты \
             48 px имеет ширину 1400–2200 px и не должна сжиматься"
        );
        assert!(
            (settings.min_conf - 0.45).abs() < 1e-6,
            "min_conf {} должен быть выровнен с REC_MIN_CONF = 0.45",
            settings.min_conf
        );
        assert!(
            settings.min_conf >= REC_MIN_CONF - 1e-6,
            "настраиваемый порог не может быть ниже жёсткого REC_MIN_CONF"
        );
        // Строка абзаца 1020 px при высоте 40 px → 1224 px: лимит не срабатывает.
        let net_w = preprocess::rec_width(1020, 40, settings.rec_height, settings.rec_max_width);
        assert_eq!(net_w, 1224, "ширина строки абзаца искажена");
    }

    /// Мелкие короткие слова не теряются на этапе детекции и фильтра:
    /// `min_size = 3` px (значение RapidOCR по умолчанию) и `min_len = 1`
    /// (однобуквенные `I` / `a` сохраняются, 0.95.5).
    #[test]
    fn short_words_are_kept_by_detector_and_filter() {
        assert_eq!(DET_MIN_SIZE, 3, "min_size детектора должен быть 3 px");
        assert_eq!(
            Settings::default().min_len,
            1,
            "однобуквенные слова (I, a) должны проходить фильтр"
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

}
