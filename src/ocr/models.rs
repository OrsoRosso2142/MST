//! OCR model download & cache.
//!
//! Модели **RapidOCR** живут в `~/.local/share/mst/models/` и скачиваются один
//! раз при первом использовании: общий детектор `ch_PP-OCRv4_det_infer.onnx`
//! (`det.onnx`) плюс распознаватель под выбранный язык —
//! `ch_PP-OCRv4_rec_infer.onnx` + `ppocr_keys_v1.txt` для латиницы и CJK либо
//! `cyrillic_PP-OCRv3_rec_infer.onnx` + `dict_cyrillic.txt` (и аналогичные
//! latin/japan) для остальных языков. Профиль `"ppocrv4-server"` скачивает
//! точную серверную модель распознавания `ch_PP-OCRv4_rec_server_infer.onnx`
//! (`rec_server.onnx`) рядом с быстрой, поэтому переключение между профилями
//! мгновенное. Источники: RapidAI/RapidOCR (ModelScope v3.10.0) и зеркало
//! SWHL/RapidOCR на Hugging Face; каждая ссылка закреплена за коммитом/тегом и
//! проверяется по SHA-256.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use crate::config::ProxyConfig;

/// Явный таймаут скачивания модели (на весь запрос).
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Детектор PP-OCRv4 (`ch_PP-OCRv4_det_infer.onnx`), ревизия RapidOCR `1cfba2e`.
const DET_URL: &str = "https://huggingface.co/SWHL/RapidOCR/resolve/1cfba2e90fc938db55889873735088de210cc173/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx";
const DET_SHA256: &str = "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9";
/// Встроенный распознаватель PP-OCRv4 (`ch_PP-OCRv4_rec_infer.onnx`).
const REC_URL: &str = "https://huggingface.co/SWHL/RapidOCR/resolve/1cfba2e90fc938db55889873735088de210cc173/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx";
const REC_SHA256: &str = "48fc40f24f6d2a207a2b1091d3437eb3cc3eb6b676dc3ef9c37384005483683b";
/// Точный серверный распознаватель PP-OCRv4 (`ch_PP-OCRv4_rec_server_infer.onnx`,
/// 90 530 732 байта), та же закреплённая ревизия RapidOCR `1cfba2e`.
const SERVER_REC_URL: &str = "https://huggingface.co/SWHL/RapidOCR/resolve/1cfba2e90fc938db55889873735088de210cc173/PP-OCRv4/ch_PP-OCRv4_rec_server_infer.onnx";
const SERVER_REC_SHA256: &str =
    "6a2676219be9907c7fc9cf61ebaa843bf2898777def567925b78886fcd90c07a";

/// Идентификатор встроенного профиля точной серверной модели.
pub const SERVER_PROFILE: &str = "ppocrv4-server";
/// Имя серверного распознавателя в каталоге `models` (рядом с быстрым `rec.onnx`).
pub const SERVER_REC_FILE: &str = "rec_server.onnx";
/// Имя отдельного серверного детектора: используется, только если его положили
/// в каталог `models` вручную; иначе берётся общий быстрый `det.onnx`.
pub const SERVER_DET_FILE: &str = "det_server.onnx";
/// Словарь `ppocr_keys_v1.txt` (ревизия PaddleOCR `5cf9233`).
const DICT_URL: &str = "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/5cf92330404ea5860077b488557bdce2268e980e/ppocr/utils/ppocr_keys_v1.txt";
const DICT_SHA256: &str = "a1c84d9bdb9ab29043c58896224d32941783eb821629618416dcb08f12886492";

// Языковые распознаватели (RapidOCR / ModelScope, закреплённый релиз v3.10.0).
// Детектор у них общий (PP-OCRv4 DB), меняются только rec-модель и словарь.
const CYRILLIC_REC_URL: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv4/rec/cyrillic_PP-OCRv3_rec_mobile.onnx";
const CYRILLIC_REC_SHA256: &str =
    "1efb65bdc460af1c0e8733d005b20952b17ca5aac10ddb56c968333791c5eaa3";
const CYRILLIC_DICT_URL: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/paddle/PP-OCRv4/rec/cyrillic_PP-OCRv3_rec_mobile/cyrillic_dict.txt";
const CYRILLIC_DICT_SHA256: &str =
    "369a82c6c8c479784a5d726448b83b1eafb5fef0a4129a5eaa3929625ddcd132";
const LATIN_REC_URL: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv4/rec/latin_PP-OCRv3_rec_mobile.onnx";
const LATIN_REC_SHA256: &str =
    "e9d7a33667e8aaa702862975186adf2012e3f390cc0f9422865957125f8071cf";
const LATIN_DICT_URL: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/paddle/PP-OCRv4/rec/latin_PP-OCRv3_rec_mobile/latin_dict.txt";
const LATIN_DICT_SHA256: &str =
    "8e6d4e3629788c35c31f7e530287d6147b549bb7a265bd6708bb281134429e2c";
const JAPAN_REC_URL: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv4/rec/japan_PP-OCRv4_rec_mobile.onnx";
const JAPAN_REC_SHA256: &str =
    "e1075a67dba758ecfc7ebc78a10ae61c95ac8fb66a9c86fab5541e33f085cb7a";
const JAPAN_DICT_URL: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/paddle/PP-OCRv4/rec/japan_PP-OCRv4_rec_mobile/japan_dict.txt";
const JAPAN_DICT_SHA256: &str =
    "1dcfcb41eec90576a945b3084f22ade11ced506e24f14879245b071698f308e8";

/// Набор распознавания под конкретное письмо/язык.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LangRec {
    /// Идентификатор набора (суффикс имён файлов в каталоге моделей).
    pub id: &'static str,
    /// Подпись для интерфейса.
    pub label: &'static str,
    /// Имя файла распознавателя в каталоге `models`.
    pub rec_file: &'static str,
    /// Имя файла словаря в каталоге `models`.
    pub dict_file: &'static str,
    rec_url: &'static str,
    rec_sha256: &'static str,
    dict_url: &'static str,
    dict_sha256: &'static str,
}

/// Кириллица: русский, украинский, белорусский, болгарский, сербский и др.
pub const CYRILLIC: LangRec = LangRec {
    id: "cyrillic",
    label: "кириллица (RapidOCR PP-OCRv3 cyrillic)",
    rec_file: "rec_cyrillic.onnx",
    dict_file: "dict_cyrillic.txt",
    rec_url: CYRILLIC_REC_URL,
    rec_sha256: CYRILLIC_REC_SHA256,
    dict_url: CYRILLIC_DICT_URL,
    dict_sha256: CYRILLIC_DICT_SHA256,
};

/// Латиница с диакритикой (немецкий, французский, испанский, …).
pub const LATIN: LangRec = LangRec {
    id: "latin",
    label: "латиница (RapidOCR PP-OCRv3 latin)",
    rec_file: "rec_latin.onnx",
    dict_file: "dict_latin.txt",
    rec_url: LATIN_REC_URL,
    rec_sha256: LATIN_REC_SHA256,
    dict_url: LATIN_DICT_URL,
    dict_sha256: LATIN_DICT_SHA256,
};

/// Японский.
pub const JAPAN: LangRec = LangRec {
    id: "japan",
    label: "японский (RapidOCR PP-OCRv4 japan)",
    rec_file: "rec_japan.onnx",
    dict_file: "dict_japan.txt",
    rec_url: JAPAN_REC_URL,
    rec_sha256: JAPAN_REC_SHA256,
    dict_url: JAPAN_DICT_URL,
    dict_sha256: JAPAN_DICT_SHA256,
};

/// Распознаватель, соответствующий языку оригинала из `ocr.lang`.
///
/// `None` — встроенный PP-OCRv4 (`ppocr_keys_v1.txt`: латиница + китайский).
pub fn lang_rec(lang: &str) -> Option<LangRec> {
    match lang.trim().to_ascii_lowercase().as_str() {
        "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "mn" => Some(CYRILLIC),
        "de" | "fr" | "es" | "it" | "pt" | "nl" | "pl" | "cs" | "sk" | "sv" | "tr" => Some(LATIN),
        "ja" => Some(JAPAN),
        _ => None,
    }
}

/// Подпись распознавателя, которым будет прочитан выбранный язык.
pub fn rec_label(lang: &str) -> &'static str {
    match lang_rec(lang) {
        Some(rec) => rec.label,
        None => "RapidOCR PP-OCRv4 (латиница и китайский)",
    }
}

/// Используется ли точная серверная модель (`"ppocrv4-server"`).
pub fn is_server_profile(profile: &str) -> bool {
    profile.trim().eq_ignore_ascii_case(SERVER_PROFILE)
}

/// Короткая подпись модели для вкладки «Настройки → OCR» (0.93).
///
/// Рядом с выпадающим списком языка помещается компактное имя модели:
/// `PP-OCRv4` (встроенная), `PP-OCRv3 cyrillic`, `PP-OCRv3 latin` или
/// `PP-OCRv4 japan`.
pub fn rec_short_label(lang: &str) -> &'static str {
    match lang_rec(lang) {
        Some(rec) => match rec.id {
            "cyrillic" => "PP-OCRv3 cyrillic",
            "latin" => "PP-OCRv3 latin",
            "japan" => "PP-OCRv4 japan",
            _ => "PP-OCRv4",
        },
        None => "PP-OCRv4",
    }
}

/// Короткая подпись серверной модели для вкладки «Настройки → OCR».
///
/// Кириллица и другие языковые пары читаются своими моделями и в серверном
/// профиле, поэтому подпись остаётся языковой (`PP-OCRv3 cyrillic`).
pub fn server_rec_short_label(lang: &str) -> &'static str {
    match lang_rec(lang) {
        Some(_) => rec_short_label(lang),
        None => "PP-OCRv4 Server",
    }
}

/// Короткая подпись активного распознавателя с учётом профиля модели.
pub fn active_rec_short_label(profile: &str, lang: &str) -> &'static str {
    if is_server_profile(profile) {
        server_rec_short_label(lang)
    } else {
        rec_short_label(lang)
    }
}

/// Полная подпись активного распознавателя (статус «модели загружены (…)»).
pub fn profile_rec_label(profile: &str, lang: &str) -> &'static str {
    if is_server_profile(profile) && lang_rec(lang).is_none() {
        "RapidOCR PP-OCRv4 Server (точная модель)"
    } else {
        rec_label(lang)
    }
}

/// Имена файлов языкового распознавателя в каталоге `models`
/// (`("rec_cyrillic.onnx", "dict_cyrillic.txt")` для русского).
pub fn lang_rec_files(lang: &str) -> Option<(&'static str, &'static str)> {
    lang_rec(lang).map(|rec| (rec.rec_file, rec.dict_file))
}

/// Итоговые пути распознавателя для выбранного языка.
///
/// Для встроенного профиля (`builtin = true`) языковая пара **всегда** заменяет
/// стандартную `rec.onnx` / `dict.txt`: иначе русский текст читался бы
/// латинской моделью и превращался в «двойники» букв (`KraHHbM…`). Локальный
/// профиль используется как есть — это явно выбранный пользователем полный
/// набор моделей.
pub fn language_rec_paths(
    dir: &Path,
    builtin: bool,
    paths: ModelPaths,
    lang: &str,
) -> ModelPaths {
    if !builtin {
        return paths;
    }
    match lang_rec_files(lang) {
        Some((rec_file, dict_file)) => ModelPaths {
            rec: dir.join(rec_file),
            dict: dir.join(dict_file),
            ..paths
        },
        None => paths,
    }
}

/// Resolved paths to the three model files.
#[derive(Clone, Debug)]
pub struct ModelPaths {
    pub det: PathBuf,
    pub rec: PathBuf,
    pub dict: PathBuf,
    /// Причина отката на встроенную модель (`rec.onnx` + `dict.txt`).
    ///
    /// `Some(..)` — языковая пара (cyrillic / latin / japan) недоступна, и
    /// используется встроенный PP-OCRv4; `None` — выбранный распознаватель
    /// загружен (или это локальный профиль, где откат не применяется).
    pub fallback_reason: Option<String>,
}

/// `~/.local/share/mst/models/`.
pub fn models_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(crate::config::APP_DIR)
        .join("models")
}

/// Рекурсивно скопировать каталог, не перезаписывая уже существующие файлы.
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if file_type.is_file() && !to.exists() {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Одноразово перенести модели из `~/.local/share/screen-translator/models/`
/// в `~/.local/share/mst/models/`, если новые модели ещё не скачаны.
pub fn migrate_models_in(old_root: &Path, new_root: &Path) -> std::io::Result<bool> {
    let old = old_root.join("models");
    let new = new_root.join("models");
    let new_has_models = new.is_dir() && fs::read_dir(&new)?.flatten().next().is_some();
    if new_has_models || !old.is_dir() {
        return Ok(false);
    }
    copy_dir_recursive(&old, &new)?;
    Ok(true)
}

/// Best-effort миграция моделей OCR при старте (версия 0.82).
pub fn migrate_legacy_models() -> bool {
    let Some(data) = dirs::data_dir() else {
        return false;
    };
    let old = data.join(crate::config::LEGACY_APP_DIR);
    let new = data.join(crate::config::APP_DIR);
    match migrate_models_in(&old, &new) {
        Ok(true) => {
            tracing::info!(
                old = %old.display(),
                new = %new.display(),
                "модели OCR перенесены из screen-translator в mst"
            );
            true
        }
        Ok(false) => false,
        Err(e) => {
            tracing::warn!("не удалось перенести модели OCR: {e}");
            false
        }
    }
}

/// Каталог выбранного профиля моделей.
///
/// `"ppocrv4"` (и пустое значение) и встроенный `"ppocrv4-server"` — набор
/// файлов в корне каталога `models`; любое другое имя — подкаталог с
/// собственными `det.onnx`/`rec.onnx`/`dict.txt`. Имена с разделителями пути и
/// `..` игнорируются (возвращается встроенный набор), чтобы выбор в UI не мог
/// выйти за пределы каталога `models`.
pub fn profile_dir(profile: &str) -> PathBuf {
    let base = models_dir();
    let name = profile.trim();
    let safe = !name.is_empty()
        && !name.eq_ignore_ascii_case("ppocrv4")
        && !is_server_profile(name)
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..");
    if !safe {
        return base;
    }
    let dir = base.join(name);
    if has_model_set(&dir) {
        dir
    } else {
        tracing::warn!(
            profile = name,
            dir = ?dir,
            "профиль OCR не найден, используется встроенный PP-OCRv4"
        );
        base
    }
}

/// Есть ли в каталоге полный набор файлов модели.
pub fn has_model_set(dir: &Path) -> bool {
    ["det.onnx", "rec.onnx", "dict.txt"]
        .iter()
        .all(|name| dir.join(name).is_file())
}

/// Пути к файлам выбранного профиля (без скачивания).
///
/// Встроенные профили хранят файлы в корне `models`: быстрый —
/// `det.onnx` + `rec.onnx` + `dict.txt`; точный серверный — `det.onnx` (или
/// отдельный `det_server.onnx`, если его положили в каталог вручную) +
/// `rec_server.onnx` + общий `dict.txt`.
pub fn profile_paths(profile: &str) -> ModelPaths {
    let dir = profile_dir(profile);
    if is_server_profile(profile) {
        let det_server = dir.join(SERVER_DET_FILE);
        return ModelPaths {
            det: if det_server.is_file() {
                det_server
            } else {
                dir.join("det.onnx")
            },
            rec: dir.join(SERVER_REC_FILE),
            dict: dir.join("dict.txt"),
            fallback_reason: None,
        };
    }
    ModelPaths {
        det: dir.join("det.onnx"),
        rec: dir.join("rec.onnx"),
        dict: dir.join("dict.txt"),
        fallback_reason: None,
    }
}

/// Ensure the files of `profile` exist for the selected OCR language.
///
/// The built-in `"ppocrv4"` profile downloads the PP-OCRv4 detector plus the
/// recogniser that matches `lang` (cyrillic / latin / japanese, else the fast
/// built-in one); `"ppocrv4-server"` downloads the precise server recogniser
/// (`rec_server.onnx`) next to the fast one, sharing `det.onnx` and `dict.txt`;
/// a custom profile must already contain all three files and is used as-is.
pub fn ensure_models_profile(
    profile: &str,
    lang: &str,
    proxy: &ProxyConfig,
    password: &str,
) -> Result<ModelPaths> {
    let dir = models_dir();
    fs::create_dir_all(&dir).with_context(|| format!("create {dir:?}"))?;
    let paths = profile_paths(profile);
    if is_server_profile(profile) {
        // Точная серверная модель: общий детектор и словарь, отдельный rec.
        let client =
            crate::translate::proxy::build_download_client(proxy, password, DOWNLOAD_TIMEOUT)?;
        return ensure_server_profile(&dir, paths, lang, &client);
    }
    if paths.det != dir.join("det.onnx") {
        // Локальный профиль: используются ровно его файлы.
        for path in [&paths.det, &paths.rec, &paths.dict] {
            if !path.is_file() {
                return Err(anyhow::anyhow!(
                    "в профиле OCR «{profile}» нет файла {}",
                    path.display()
                ));
            }
        }
        return Ok(paths);
    }

    // Скачивание идёт через настроенный SOCKS5/HTTP-прокси (если он включён)
    // с явным таймаутом.
    let client =
        crate::translate::proxy::build_download_client(proxy, password, DOWNLOAD_TIMEOUT)?;
    download_if_missing(&client, &paths.det, DET_URL, DET_SHA256, MODEL_MIN_BYTES)?;
    let Some(rec) = lang_rec(lang) else {
        download_if_missing(&client, &paths.rec, REC_URL, REC_SHA256, MODEL_MIN_BYTES)?;
        download_if_missing(&client, &paths.dict, DICT_URL, DICT_SHA256, DICT_MIN_BYTES)?;
        return Ok(paths);
    };
    ensure_language_recognizer(&client, &dir, paths, lang, rec)
}

/// Подготовить профиль `"ppocrv4-server"`: точный серверный распознаватель
/// (или языковая пара для кириллицы / латиницы с диакритикой / японского),
/// общий детектор `det.onnx` и словарь `dict.txt`.
///
/// Если скачивание серверной модели не удалось (нет сети, битая контрольная
/// сумма), профиль безопасно откатывается на быстрый встроенный `rec.onnx`
/// с понятной причиной в [`ModelPaths::fallback_reason`].
fn ensure_server_profile(
    dir: &Path,
    paths: ModelPaths,
    lang: &str,
    client: &reqwest::blocking::Client,
) -> Result<ModelPaths> {
    download_if_missing(client, &paths.det, DET_URL, DET_SHA256, MODEL_MIN_BYTES)?;
    // Кириллица, латиница с диакритикой и японский серверной моделью не
    // читаются — для них подключается та же языковая пара, что и в быстром
    // профиле (rec_cyrillic.onnx и т. п.), а в статусе видно активную модель.
    let Some(rec) = lang_rec(lang) else {
        let ready = download_if_missing(
            client,
            &paths.rec,
            SERVER_REC_URL,
            SERVER_REC_SHA256,
            MODEL_MIN_BYTES,
        )
        .and_then(|()| {
            download_if_missing(client, &paths.dict, DICT_URL, DICT_SHA256, DICT_MIN_BYTES)
        })
        .map_err(|e| format!("{e:#}"));
        return match choose_recognizer(ready) {
            RecChoice::Language => {
                tracing::info!(
                    lang,
                    rec = ?paths.rec,
                    dict = ?paths.dict,
                    "серверная модель OCR PP-OCRv4 Server"
                );
                Ok(paths)
            }
            RecChoice::Builtin(reason) => {
                tracing::warn!(
                    lang,
                    reason = %reason,
                    "серверная модель OCR недоступна — используется быстрая встроенная (PP-OCRv4 Mobile)"
                );
                for path in [&paths.rec, &paths.dict] {
                    let _ = fs::remove_file(path.with_extension("part"));
                }
                let mobile = ModelPaths {
                    rec: dir.join("rec.onnx"),
                    fallback_reason: None,
                    ..paths
                };
                download_if_missing(client, &mobile.rec, REC_URL, REC_SHA256, MODEL_MIN_BYTES)?;
                download_if_missing(client, &mobile.dict, DICT_URL, DICT_SHA256, DICT_MIN_BYTES)?;
                Ok(ModelPaths {
                    fallback_reason: Some(format!("серверная модель OCR недоступна: {reason}")),
                    ..mobile
                })
            }
        };
    };
    ensure_language_recognizer(client, dir, paths, lang, rec)
}

/// Скачать языковую пару (`rec_cyrillic.onnx` + `dict_cyrillic.txt` и
/// аналогичные) рядом со встроенными файлами и при ошибке безопасно
/// откатиться на быстрый встроенный распознаватель `rec.onnx`.
fn ensure_language_recognizer(
    client: &reqwest::blocking::Client,
    dir: &Path,
    paths: ModelPaths,
    lang: &str,
    rec: LangRec,
) -> Result<ModelPaths> {
    // Языковой распознаватель кладётся рядом, чтобы не затирать встроенный;
    // при выбранном языке используется всегда, а не «если найдётся».
    let lang_paths = language_rec_paths(dir, true, paths.clone(), lang);
    let lang_ready = download_if_missing(
        client,
        &lang_paths.rec,
        rec.rec_url,
        rec.rec_sha256,
        MODEL_MIN_BYTES,
    )
    .and_then(|()| {
        download_if_missing(
            client,
            &lang_paths.dict,
            rec.dict_url,
            rec.dict_sha256,
            DICT_MIN_BYTES,
        )
    })
    .map_err(|e| format!("{e:#}"));
    match choose_recognizer(lang_ready) {
        RecChoice::Language => {
            tracing::info!(
                lang,
                recognizer = rec.id,
                rec = ?lang_paths.rec,
                dict = ?lang_paths.dict,
                "языковая модель OCR"
            );
            Ok(lang_paths)
        }
        RecChoice::Builtin(reason) => {
            // Языковая модель недоступна (нет сети, битая контрольная сумма):
            // не срываем OCR, а один раз предупреждаем и используем встроенную
            // пару. Недокачанные `.part` удаляем, чтобы следующий запуск (или
            // кнопка «Повторить») начал загрузку заново.
            tracing::warn!(
                lang,
                recognizer = rec.id,
                reason = %reason,
                "языковая модель OCR недоступна — используется встроенная (латиница и китайский)"
            );
            for path in [&lang_paths.rec, &lang_paths.dict] {
                let _ = fs::remove_file(path.with_extension("part"));
            }
            let mobile = ModelPaths {
                rec: dir.join("rec.onnx"),
                fallback_reason: None,
                ..paths
            };
            download_if_missing(client, &mobile.rec, REC_URL, REC_SHA256, MODEL_MIN_BYTES)?;
            download_if_missing(client, &mobile.dict, DICT_URL, DICT_SHA256, DICT_MIN_BYTES)?;
            Ok(ModelPaths {
                fallback_reason: Some(reason),
                ..mobile
            })
        }
    }
}

/// Итог подготовки языкового распознавателя.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RecChoice {
    /// Языковая пара (`rec` + `dict`) уже на диске или скачана — используется она.
    Language,
    /// Языковая пара недоступна — используется встроенная модель; причина отката.
    Builtin(String),
}

/// Решение «языковая пара или откат на встроенную модель» по итогу загрузки.
///
/// Чистая функция без сети: оба исхода проверяются юнит-тестами.
fn choose_recognizer(lang_ready: Result<(), String>) -> RecChoice {
    match lang_ready {
        Ok(()) => RecChoice::Language,
        Err(reason) => RecChoice::Builtin(reason),
    }
}

/// Минимальный размер «уже скачанной» модели (ONNX-файлы — мегабайты).
const MODEL_MIN_BYTES: u64 = 1024 * 1024;
/// Минимальный размер «уже скачанного» словаря: `dict_cyrillic.txt` занимает
/// всего ~410 байт, поэтому общий порог в 1 КБ здесь недопустим — иначе словарь
/// скачивался бы заново при каждом запуске OCR (и падал бы без сети).
const DICT_MIN_BYTES: u64 = 64;

/// Скачать файл, если его нет: потоково в `.part`, сверка SHA-256 и атомарный
/// `rename`. Файл с несовпавшей контрольной суммой удаляется и считается
/// ошибкой. Уже существующий файл принимается, если он не меньше `min_bytes`.
fn download_if_missing(
    client: &reqwest::blocking::Client,
    path: &Path,
    url: &str,
    sha256: &str,
    min_bytes: u64,
) -> Result<()> {
    if !needs_download(path, min_bytes) {
        return Ok(());
    }
    tracing::info!(%url, dest = ?path, "downloading OCR model");
    let response = client
        .get(url)
        .send()
        .map_err(crate::translate::net_err)
        .with_context(|| format!("GET {url}"))?;
    let mut response = response
        .error_for_status()
        .with_context(|| format!("HTTP status for {url}"))?;

    let tmp = path.with_extension("part");
    let _ = fs::remove_file(&tmp);
    let mut hasher = Sha256::new();
    let mut written: u64 = 0;
    {
        let mut file = fs::File::create(&tmp).with_context(|| format!("create {tmp:?}"))?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = response.read(&mut buf).context("read model body")?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).context("write model file")?;
            written += n as u64;
        }
        file.sync_all().context("sync model file")?;
    }
    let actual = hex_digest(hasher.finalize().as_slice());
    if !checksum_matches(&actual, sha256) {
        let _ = fs::remove_file(&tmp);
        return Err(anyhow::anyhow!(
            "контрольная сумма {url} не совпала: ожидалось {sha256}, получено {actual}"
        ));
    }
    fs::rename(&tmp, path).with_context(|| format!("rename into {path:?}"))?;
    tracing::info!(dest = ?path, bytes = written, "model downloaded");
    Ok(())
}

/// Нужно ли скачивать файл: его нет или он подозрительно мал (обрыв загрузки).
fn needs_download(path: &Path, min_bytes: u64) -> bool {
    match fs::metadata(path) {
        Ok(meta) => meta.len() < min_bytes,
        Err(_) => true,
    }
}

/// SHA-256 в нижнем hex-регистре.
fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Регистронезависимое сравнение hex-дайджеста с ожидаемым.
fn checksum_matches(actual: &str, expected: &str) -> bool {
    !expected.is_empty() && actual.eq_ignore_ascii_case(expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_profile_uses_the_models_root() {
        assert_eq!(profile_dir("ppocrv4"), models_dir());
        assert_eq!(profile_dir(""), models_dir());
        assert_eq!(profile_dir("  PP-OCRv4 "), models_dir());
    }

    #[test]
    fn unsafe_profile_names_cannot_escape_the_models_dir() {
        for name in ["../etc", "a/b", "a\\b", "..", "x/../y"] {
            assert_eq!(profile_dir(name), models_dir(), "profile {name}");
        }
    }

    #[test]
    fn missing_custom_profile_falls_back_to_builtin_paths() {
        let paths = profile_paths("definitely-not-installed");
        let dir = models_dir();
        assert_eq!(paths.det, dir.join("det.onnx"));
        assert_eq!(paths.rec, dir.join("rec.onnx"));
        assert_eq!(paths.dict, dir.join("dict.txt"));
    }

    /// Профиль точной серверной модели хранит `rec_server.onnx` в корне
    /// каталога `models/` рядом с быстрым `rec.onnx` и общим `dict.txt`.
    #[test]
    fn server_profile_uses_the_models_root_with_its_own_recognizer() {
        assert!(is_server_profile("ppocrv4-server"));
        assert!(is_server_profile("  PPOCRv4-SERVER "));
        assert!(!is_server_profile("ppocrv4"));
        assert_eq!(profile_dir("ppocrv4-server"), models_dir());

        let dir = models_dir();
        let paths = profile_paths("ppocrv4-server");
        assert_eq!(paths.rec, dir.join("rec_server.onnx"));
        assert_eq!(paths.rec, dir.join(SERVER_REC_FILE));
        // Быстрый распознаватель серверный профиль не перезаписывает.
        assert_ne!(paths.rec, dir.join("rec.onnx"));
        assert_eq!(paths.dict, dir.join("dict.txt"));
        // Детектор общий; отдельный `det_server.onnx` — только если он уже
        // лежит в каталоге моделей.
        let expected_det = if dir.join(SERVER_DET_FILE).is_file() {
            dir.join(SERVER_DET_FILE)
        } else {
            dir.join("det.onnx")
        };
        assert_eq!(paths.det, expected_det);
    }

    /// Точный серверный распознаватель — официальный файл RapidOCR
    /// (`ch_PP-OCRv4_rec_server_infer.onnx`): ссылка закреплена коммитом
    /// `1cfba2e`, SHA-256 — 64 hex-символа.
    #[test]
    fn server_recognizer_url_is_pinned_with_checksum() {
        assert!(
            SERVER_REC_URL.contains("ch_PP-OCRv4_rec_server_infer.onnx"),
            "{SERVER_REC_URL}"
        );
        assert!(
            SERVER_REC_URL.contains("1cfba2e90fc938db55889873735088de210cc173"),
            "{SERVER_REC_URL}"
        );
        assert!(
            !SERVER_REC_URL.contains("/main/") && !SERVER_REC_URL.contains("/master/"),
            "ссылка на ветку: {SERVER_REC_URL}"
        );
        assert_eq!(
            SERVER_REC_SHA256,
            "6a2676219be9907c7fc9cf61ebaa843bf2898777def567925b78886fcd90c07a"
        );
        assert_eq!(SERVER_REC_SHA256.len(), 64);
        assert!(
            SERVER_REC_SHA256.chars().all(|c| c.is_ascii_hexdigit()),
            "SHA-256 не hex: {SERVER_REC_SHA256}"
        );
    }

    /// Подписи активного распознавателя учитывают профиль: серверная модель
    /// для латиницы/авто, языковая пара — для кириллицы.
    #[test]
    fn server_profile_labels_describe_the_active_recognizer() {
        assert_eq!(
            active_rec_short_label("ppocrv4-server", "en"),
            "PP-OCRv4 Server"
        );
        assert_eq!(
            active_rec_short_label("ppocrv4-server", "auto"),
            "PP-OCRv4 Server"
        );
        assert_eq!(
            active_rec_short_label("ppocrv4-server", "ru"),
            "PP-OCRv3 cyrillic"
        );
        assert_eq!(active_rec_short_label("ppocrv4", "en"), "PP-OCRv4");
        assert!(profile_rec_label("ppocrv4-server", "en").contains("Server"));
        assert_eq!(profile_rec_label("ppocrv4", "ru"), rec_label("ru"));
    }

    #[test]
    fn has_model_set_requires_all_three_files() {
        let dir = std::env::temp_dir().join("mst-models-test");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["det.onnx", "rec.onnx", "dict.txt"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
        assert!(!has_model_set(&dir));
        for name in ["det.onnx", "rec.onnx"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        assert!(!has_model_set(&dir));
        std::fs::write(dir.join("dict.txt"), b"x").unwrap();
        assert!(has_model_set(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn language_recognisers_follow_the_language() {
        assert_eq!(lang_rec("ru"), Some(CYRILLIC));
        assert_eq!(lang_rec("  RU "), Some(CYRILLIC));
        assert_eq!(lang_rec("uk"), Some(CYRILLIC));
        assert_eq!(lang_rec("ja"), Some(JAPAN));
        assert_eq!(lang_rec("de"), Some(LATIN));
        // Встроенный PP-OCRv4: латиница + китайский, отдельная rec-модель не нужна.
        assert_eq!(lang_rec("auto"), None);
        assert_eq!(lang_rec("zh"), None);
        assert_eq!(lang_rec("en"), None);
    }

    #[test]
    fn every_ocr_language_has_a_recogniser_label() {
        for (id, _) in crate::config::OCR_LANGS {
            assert!(!rec_label(id).is_empty(), "lang {id}");
        }
        assert!(rec_label("ru").to_ascii_lowercase().contains("cyrillic"));
    }

    /// Короткая подпись модели рядом с языком: `PP-OCRv4` / `PP-OCRv3 cyrillic`.
    #[test]
    fn short_model_labels_are_compact() {
        assert_eq!(rec_short_label("ru"), "PP-OCRv3 cyrillic");
        assert_eq!(rec_short_label("de"), "PP-OCRv3 latin");
        assert_eq!(rec_short_label("ja"), "PP-OCRv4 japan");
        assert_eq!(rec_short_label("auto"), "PP-OCRv4");
        assert_eq!(rec_short_label("en"), "PP-OCRv4");
        // Компактная подпись всегда короче полной подписи интерфейса.
        for (id, _) in crate::config::OCR_LANGS {
            assert!(
                rec_short_label(id).chars().count() <= rec_label(id).chars().count(),
                "lang {id}"
            );
        }
    }

    /// Русский язык жёстко привязан к кириллической паре файлов.
    #[test]
    fn russian_uses_the_cyrillic_files() {
        assert_eq!(
            lang_rec_files("ru"),
            Some(("rec_cyrillic.onnx", "dict_cyrillic.txt"))
        );
        assert_eq!(lang_rec_files("  RU "), lang_rec_files("ru"));
        assert_eq!(lang_rec_files("uk"), lang_rec_files("ru"));
        assert_eq!(
            lang_rec_files("de"),
            Some(("rec_latin.onnx", "dict_latin.txt"))
        );
        assert_eq!(
            lang_rec_files("ja"),
            Some(("rec_japan.onnx", "dict_japan.txt"))
        );
        // Встроенная модель (латиница + китайский) — без отдельной пары.
        assert_eq!(lang_rec_files("auto"), None);
        assert_eq!(lang_rec_files("en"), None);
    }

    /// Для встроенного профиля языковая пара подменяет `rec.onnx` / `dict.txt`
    /// даже если эти файлы уже лежат в каталоге моделей.
    #[test]
    fn builtin_profile_always_switches_to_the_language_recognizer() {
        let dir = Path::new("/models");
        let builtin = ModelPaths {
            det: dir.join("det.onnx"),
            rec: dir.join("rec.onnx"),
            dict: dir.join("dict.txt"),
            fallback_reason: None,
        };

        let ru = language_rec_paths(dir, true, builtin.clone(), "ru");
        assert_eq!(ru.det, dir.join("det.onnx"));
        assert_eq!(ru.rec, dir.join("rec_cyrillic.onnx"));
        assert_eq!(ru.dict, dir.join("dict_cyrillic.txt"));

        // «Авто»/«Английский» остаются на встроенной модели.
        let en = language_rec_paths(dir, true, builtin.clone(), "en");
        assert_eq!(en.rec, dir.join("rec.onnx"));
        assert_eq!(en.dict, dir.join("dict.txt"));

        // Локальный профиль используется как есть (явный выбор пользователя).
        let custom = ModelPaths {
            det: dir.join("custom/det.onnx"),
            rec: dir.join("custom/rec.onnx"),
            dict: dir.join("custom/dict.txt"),
            fallback_reason: None,
        };
        let kept = language_rec_paths(dir, false, custom.clone(), "ru");
        assert_eq!(kept.rec, custom.rec);
        assert_eq!(kept.dict, custom.dict);
    }

    /// Скачанный кириллический словарь (если он уже есть на диске) — UTF-8
    /// без BOM, содержит русские буквы и читается тем же парсером, что и OCR.
    #[test]
    fn downloaded_cyrillic_dict_contains_russian_letters() {
        let path = models_dir().join("dict_cyrillic.txt");
        let Ok(content) = fs::read_to_string(&path) else {
            // Модели ещё не скачаны на этой машине — проверять нечего.
            return;
        };
        assert!(!content.starts_with('\u{feff}'), "словарь с BOM: {path:?}");
        let dict = crate::ocr::rec::parse_dict(&content);
        let has = |pred: fn(char) -> bool| dict.iter().any(|s| s.chars().any(pred));
        assert!(has(|c| ('А'..='Я').contains(&c)), "нет заглавных А–Я");
        assert!(has(|c| ('а'..='я').contains(&c)), "нет строчных а–я");
        assert!(has(|c| c == 'Ё'), "нет Ё");
        assert!(has(|c| c == 'ё'), "нет ё");
        assert!(dict.last().is_some_and(|s| s == " "), "нет класса пробела");
    }

    /// Скачанный кириллический словарь (если он есть на диске) содержит и
    /// латиницу `A`–`Z` / `a`–`z`: кириллическая модель иногда выдаёт латинские
    /// «двойники» букв, и они должны декодироваться, а не теряться.
    #[test]
    fn downloaded_cyrillic_dict_contains_latin_letters() {
        let path = models_dir().join("dict_cyrillic.txt");
        let Ok(content) = fs::read_to_string(&path) else {
            // Модели ещё не скачаны на этой машине — проверять нечего.
            return;
        };
        let dict = crate::ocr::rec::parse_dict(&content);
        let has = |pred: fn(char) -> bool| dict.iter().any(|s| s.chars().any(pred));
        assert!(
            has(|c: char| c.is_ascii_uppercase()),
            "нет заглавных A–Z"
        );
        assert!(
            has(|c: char| c.is_ascii_lowercase()),
            "нет строчных a–z"
        );
    }

    /// Решение «языковая пара или откат на встроенную модель»: успешная
    /// загрузка оставляет языковую пару, ошибка включает откат с причиной.
    #[test]
    fn language_model_failure_switches_to_the_builtin_recognizer() {
        assert_eq!(choose_recognizer(Ok(())), RecChoice::Language);
        assert_eq!(
            choose_recognizer(Err("нет сети".to_string())),
            RecChoice::Builtin("нет сети".to_string())
        );
    }

    /// Словарь кириллицы (~410 байт) не должен считаться «битым» файлом:
    /// иначе он скачивался бы заново при каждом запуске OCR.
    #[test]
    fn small_dictionaries_are_not_re_downloaded() {
        let dir = std::env::temp_dir().join("mst-download-test");
        std::fs::create_dir_all(&dir).unwrap();
        let dict = dir.join("dict_cyrillic.txt");
        std::fs::write(&dict, [b'x'; 410]).unwrap();

        assert!(!needs_download(&dict, DICT_MIN_BYTES));
        // Модель такого размера — явно обрыв загрузки.
        assert!(needs_download(&dict, MODEL_MIN_BYTES));
        // Отсутствующий файл скачивается всегда.
        assert!(needs_download(&dir.join("missing.onnx"), DICT_MIN_BYTES));
        // Пустой/огрызок словаря — тоже.
        std::fs::write(&dict, b"").unwrap();
        assert!(needs_download(&dict, DICT_MIN_BYTES));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_hex_matches_a_known_digest() {
        let mut hasher = Sha256::new();
        hasher.update(b"abc");
        assert_eq!(
            hex_digest(hasher.finalize().as_slice()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn checksum_comparison_is_case_insensitive() {
        assert!(checksum_matches("ABCD", "abcd"));
        assert!(!checksum_matches("abcd", "abce"));
        assert!(!checksum_matches("", ""));
    }

    /// Модели — из релизов RapidOCR: детектор и общий распознаватель
    /// PP-OCRv4, кириллический распознаватель PP-OCRv3 со своим словарём.
    #[test]
    fn models_come_from_rapidocr_releases() {
        assert!(DET_URL.contains("ch_PP-OCRv4_det_infer.onnx"), "{DET_URL}");
        assert!(REC_URL.contains("ch_PP-OCRv4_rec_infer.onnx"), "{REC_URL}");
        assert!(DICT_URL.contains("ppocr_keys_v1.txt"), "{DICT_URL}");
        assert!(CYRILLIC.rec_url.contains("cyrillic"), "{}", CYRILLIC.rec_url);
        assert!(CYRILLIC.rec_url.contains("PP-OCRv3_rec"), "{}", CYRILLIC.rec_url);
        assert_eq!(CYRILLIC.dict_file, "dict_cyrillic.txt");
        // Источник — RapidOCR (ModelScope) или его зеркало SWHL/RapidOCR.
        for url in [DET_URL, REC_URL, CYRILLIC.rec_url, LATIN.rec_url, JAPAN.rec_url] {
            assert!(
                url.contains("RapidOCR") || url.contains("RapidAI"),
                "не RapidOCR: {url}"
            );
        }
        // Подписи явно называют RapidOCR.
        assert!(rec_label("ru").contains("RapidOCR"));
        assert!(rec_label("en").contains("RapidOCR"));
    }

    /// Все ссылки на модели закреплены за коммитом/тегом (не за веткой `main`)
    /// и у каждого файла есть SHA-256.
    #[test]
    fn model_urls_are_pinned_with_checksums() {
        let files = [
            (DET_URL, DET_SHA256),
            (REC_URL, REC_SHA256),
            (SERVER_REC_URL, SERVER_REC_SHA256),
            (DICT_URL, DICT_SHA256),
            (CYRILLIC.rec_url, CYRILLIC.rec_sha256),
            (CYRILLIC.dict_url, CYRILLIC.dict_sha256),
            (LATIN.rec_url, LATIN.rec_sha256),
            (LATIN.dict_url, LATIN.dict_sha256),
            (JAPAN.rec_url, JAPAN.rec_sha256),
            (JAPAN.dict_url, JAPAN.dict_sha256),
        ];
        for (url, sha) in files {
            assert!(url.starts_with("https://"), "не HTTPS: {url}");
            assert!(
                !url.contains("/main/") && !url.contains("/master/"),
                "ссылка на ветку: {url}"
            );
            // Ревизия закреплена либо 40-символьным коммитом, либо тегом `vX.Y.Z`.
            let has_commit = url
                .split('/')
                .any(|seg| seg.len() == 40 && seg.chars().all(|c| c.is_ascii_hexdigit()));
            let has_tag = url.split('/').any(|seg| {
                seg.len() > 1 && seg.starts_with('v') && seg.as_bytes()[1].is_ascii_digit()
            });
            assert!(
                has_commit || has_tag,
                "нет закреплённой ревизии: {url}"
            );
            assert_eq!(sha.len(), 64, "SHA-256 неверной длины для {url}");
            assert!(
                sha.chars().all(|c| c.is_ascii_hexdigit()),
                "SHA-256 не hex: {url}"
            );
        }
    }


    /// 0.81 → 0.82: уже скачанные модели копируются из старого каталога
    /// screen-translator в mst и не скачиваются заново.
    #[test]
    fn legacy_models_are_migrated_once() {
        let base = std::env::temp_dir().join(format!(
            "mst-models-migrate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let old_root = base.join("screen-translator");
        let new_root = base.join("mst");
        fs::create_dir_all(old_root.join("models/cyrillic")).unwrap();
        fs::write(old_root.join("models/det.onnx"), b"det").unwrap();
        fs::write(old_root.join("models/cyrillic/rec.onnx"), b"rec").unwrap();

        assert!(migrate_models_in(&old_root, &new_root).unwrap());
        assert_eq!(fs::read(new_root.join("models/det.onnx")).unwrap(), b"det");
        assert_eq!(
            fs::read(new_root.join("models/cyrillic/rec.onnx")).unwrap(),
            b"rec"
        );
        // Повторный запуск ничего не делает и не перезаписывает модели.
        assert!(!migrate_models_in(&old_root, &new_root).unwrap());
        let _ = fs::remove_dir_all(&base);
    }
}
