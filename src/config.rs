//! Persistent configuration stored in `~/.config/mst/config.json`.
//!
//! Stage 1 persists the portal `restore_token` (so later launches skip the
//! system picker) and the user-selected capture region (in the *physical*
//! pixels of the PipeWire stream, so cropping is exact at any GNOME scale).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Имя каталога приложения в `~/.config` и `~/.local/share`.
pub const APP_DIR: &str = "mst";

/// Прежнее имя каталога (версии ≤ 0.81). Используется только для одноразовой
/// миграции настроек, секретов и моделей OCR в [`APP_DIR`].
pub const LEGACY_APP_DIR: &str = "screen-translator";

/// A crop rectangle in the physical pixel space of the captured PipeWire
/// stream (origin = top-left corner of the captured monitor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Translation engine settings (Stage 3).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslateConfig {
    /// `google_free` | `yandex_free` | `lingva` | `mymemory` | `google_cloud` |
    /// `yandex` | `openrouter`.
    pub engine: String,
    /// Source language code, `"auto"` for autodetection.
    pub source_lang: String,
    /// Target language code.
    pub target_lang: String,
    pub google_cloud_key: String,
    pub yandex_key: String,
    pub yandex_folder: String,
    pub openrouter_key: String,
    pub openrouter_model: String,
    /// Свой адрес зеркала Lingva Translate (пусто — встроенный список).
    #[serde(default)]
    pub lingva_url: String,
    /// Необязательный email для MyMemory (параметр `de`, увеличивает лимит).
    #[serde(default)]
    pub mymemory_email: String,
    /// Term replacements `[[from, to], ...]`.
    pub glossary: Vec<[String; 2]>,
    /// Lines that should never be translated.
    pub ignore: Vec<String>,
}

impl Default for TranslateConfig {
    fn default() -> Self {
        Self {
            engine: "google_free".to_string(),
            source_lang: "auto".to_string(),
            target_lang: "ru".to_string(),
            google_cloud_key: String::new(),
            yandex_key: String::new(),
            yandex_folder: String::new(),
            openrouter_key: String::new(),
            openrouter_model: "meta-llama/llama-3.1-8b-instruct".to_string(),
            lingva_url: String::new(),
            mymemory_email: String::new(),
            glossary: Vec::new(),
            ignore: Vec::new(),
        }
    }
}

/// SOCKS5 proxy settings (Stage 4). The password lives in the keyring.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Engine ids routed through the proxy (e.g. `["google_free"]`).
    pub engines: Vec<String>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 1080,
            username: String::new(),
            engines: Vec::new(),
        }
    }
}

/// OCR settings: язык распознавания и профиль модели из каталога `models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrConfig {
    /// Язык оригинала: `"auto"` или код (`"en"`, `"ru"`, `"ja"`, …).
    ///
    /// По умолчанию — `"ru"`: кириллическая модель PP-OCRv3 cyrillic. Значение
    /// `"auto"` использует встроенную модель PP-OCRv4 (латиница и китайский),
    /// которая не умеет читать кириллицу и выдаёт латинские «двойники» букв.
    pub lang: String,
    /// Профиль моделей: `"ppocrv4"` (встроенный) или каталог в `models/`.
    pub model: String,
    /// Потоки ONNX Runtime на сессию (`0` — авто: не больше 4, чтобы OCR не
    /// занимал все ядра процессора).
    pub intra_threads: usize,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            lang: "ru".to_string(),
            model: "ppocrv4".to_string(),
            intra_threads: 0,
        }
    }
}

/// Режим запуска перевода.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationMode {
    /// Автоматически после каждого стабильного кадра (с интервалом).
    Auto,
    /// Только по горячей клавише / команде `--translate-now`.
    Hotkey,
    /// Только вручную кнопкой «Перевести сейчас».
    Manual,
}

impl TranslationMode {
    pub const ALL: [TranslationMode; 3] = [
        TranslationMode::Auto,
        TranslationMode::Hotkey,
        TranslationMode::Manual,
    ];

    /// Разбор строки из конфига (неизвестное значение — `Auto`).
    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "hotkey" => Self::Hotkey,
            "manual" => Self::Manual,
            _ => Self::Auto,
        }
    }

    /// Строка для конфига.
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Hotkey => "hotkey",
            Self::Manual => "manual",
        }
    }

    /// Подпись для интерфейса.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Автоматически (по изменению экрана)",
            Self::Hotkey => "По горячей клавише",
            Self::Manual => "Вручную",
        }
    }
}

/// Настройки окна, оверлея и режима работы.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Держать окно поверх остальных.
    pub always_on_top: bool,
    /// Прозрачность окна и оверлея, 0.25..=1.0.
    pub opacity: f32,
    /// Кегль текста перевода (и оверлея), px.
    pub font_size: f32,
    /// Показывать исходный текст (OCR) вместе с переводом.
    pub show_source: bool,
    /// Показывать ли превью выбранной области
    pub show_preview: bool,
    /// Режим перевода (`auto` / `hotkey` / `manual`).
    pub translation_mode: String,
    /// Минимальный интервал автоперевода, мс.
    pub auto_interval_ms: u64,
    /// Последняя позиция окна (в точках экрана, X11).
    pub window_pos: Option<(f32, f32)>,
    /// Показывать отдельное окно готового перевода.
    pub translation_window: bool,
    /// Последняя позиция окна перевода (в точках экрана, X11).
    pub translation_window_pos: Option<(f32, f32)>,
    /// Последний размер окна перевода (в точках).
    pub translation_window_size: Option<(f32, f32)>,
    /// Прозрачность окна перевода, 0.2..=1.0.
    pub translation_window_opacity: f32,
    /// Держать окно перевода поверх остальных окон.
    pub translation_window_on_top: bool,
    /// Показывать блок «Перевод» в главном окне.
    pub show_translation_panel: bool,
    /// Показывать блок «Распознанный текст (OCR)» в главном окне.
    pub show_ocr_panel: bool,
    /// Показывать блок «История» в главном окне.
    pub show_history_panel: bool,
    /// Показывать отдельное окно ручного перевода текста (как Google Translate).
    pub manual_translate_window: bool,
    /// Последняя позиция окна ручного перевода (в точках экрана, X11).
    pub manual_translate_window_pos: Option<(f32, f32)>,
    /// Последний размер окна ручного перевода (в точках).
    pub manual_translate_window_size: Option<(f32, f32)>,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            always_on_top: true,
            opacity: 1.0,
            font_size: 14.0,
            show_source: false,
            show_preview: true,
            translation_mode: "auto".to_string(),
            auto_interval_ms: 500,
            window_pos: None,
            translation_window: false,
            translation_window_pos: None,
            translation_window_size: None,
            translation_window_opacity: 1.0,
            translation_window_on_top: true,
            // Чистый интерфейс по умолчанию: виден только блок «Перевод».
            show_translation_panel: true,
            show_ocr_panel: false,
            show_history_panel: false,
            manual_translate_window: false,
            manual_translate_window_pos: None,
            manual_translate_window_size: None,
        }
    }
}

impl UiConfig {
    /// Режим перевода из строки конфига.
    pub fn mode(&self) -> TranslationMode {
        TranslationMode::parse(&self.translation_mode)
    }
}

/// Коды языков OCR (в порядке отображения в меню настроек).
///
/// Кириллические языки (`ru`, `uk`, `bg`) распознаются отдельной моделью
/// PP-OCRv3 cyrillic (см. `ocr::models::lang_rec`), латиница — встроенной или
/// языковой латинской моделью, `ja` — японской.
pub const OCR_LANGS: [(&str, &str); 8] = [
    ("auto", "Авто"),
    ("en", "Английский"),
    ("ru", "Русский"),
    ("uk", "Украинский"),
    ("bg", "Болгарский"),
    ("ja", "Японский"),
    ("zh", "Китайский"),
    ("de", "Немецкий"),
];

/// Коды целевых языков перевода.
pub const TRANSLATE_LANGS: [(&str, &str); 8] = [
    ("ru", "Русский"),
    ("en", "Английский"),
    ("de", "Немецкий"),
    ("fr", "Французский"),
    ("es", "Испанский"),
    ("ja", "Японский"),
    ("zh", "Китайский"),
    ("uk", "Украинский"),
];

/// Язык оригинала для движка перевода.
///
/// Возвращается ровно `translate.source_lang`, без подстановки языка OCR:
/// значение `auto` остаётся `auto`, и язык определяет сам движок перевода.
/// `ocr.lang` влияет только на выбор модели распознавания
/// ([`crate::ocr::models::lang_rec`]) — иначе английский текст на экране при
/// `ocr.lang = "ru"` уходил бы в движок как `ru → ru` и оставался без перевода.
pub fn effective_source(cfg: &Config) -> &str {
    &cfg.translate.source_lang
}

/// Совпадают ли два кода языка.
///
/// Регистр, окружающие пробелы и региональный суффикс после первого `-`/`_`
/// не учитываются: `ru`/`RU`/`ru-RU`/`ru_RU` — один и тот же язык, а `zh-CN`
/// совпадает с `zh`. Значение `auto` не равно никакому языку (в том числе
/// самому себе): при автоопределении решение оставляет движку перевода.
pub fn same_language(a: &str, b: &str) -> bool {
    /// Код без региона: `" zh-CN "` → `"zh"`.
    fn base(code: &str) -> &str {
        let code = code.trim();
        let end = code.find(['-', '_']).unwrap_or(code.len());
        code[..end].trim()
    }

    let (a, b) = (base(a), base(b));
    !a.is_empty()
        && !b.is_empty()
        && !a.eq_ignore_ascii_case("auto")
        && !b.eq_ignore_ascii_case("auto")
        && a.eq_ignore_ascii_case(b)
}

/// Горячие клавиши действий MST.
///
/// Строки хранят комбинацию в человекочитаемом виде (`"Alt+Q"`). XDG-портал
/// глобальных клавиш назначает реальные комбинации в системном диалоге, но
/// эти значения используются для локального перехвата в окне MST и как
/// подписи по умолчанию в настройках (версия 0.83). Все поля имеют
/// `#[serde(default)]`: старый конфиг без блока `hotkeys` загружается с
/// безопасными комбинациями по умолчанию.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    /// Показать / скрыть главное окно.
    pub show_hide: String,
    /// Выбрать постоянную область перевода.
    pub select_area: String,
    /// Немедленно перевести сохранённую область.
    pub translate_now: String,
    /// Одноразовый перевод произвольной области экрана (версия 0.83).
    pub snip_translate: String,
    /// Включить / выключить оверлей перевода.
    pub overlay: String,
    /// Пауза / старт автоперевода.
    pub pause: String,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            show_hide: "Ctrl+Alt+M".to_string(),
            select_area: "Ctrl+Alt+S".to_string(),
            translate_now: "Ctrl+Alt+T".to_string(),
            // Свободная комбинация, не совпадающая с остальными действиями
            // MST и с системным переключением раскладки.
            snip_translate: "Alt+Q".to_string(),
            overlay: "Ctrl+Alt+O".to_string(),
            pause: "Ctrl+Alt+P".to_string(),
        }
    }
}

/// Разобранная комбинация горячей клавиши: модификаторы и имя клавиши.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Имя клавиши в нотации egui (`"Q"`, `"X"`, `"F1"`, …).
    pub key: String,
}

/// Разобрать комбинацию вида `"Ctrl+Shift+X"` / `"Alt+Q"`.
///
/// Регистр не важен, пробелы вокруг частей игнорируются. `None` возвращается
/// для пустой строки и строки из одних модификаторов — такую комбинацию
/// невозможно перехватить.
pub fn parse_hotkey(combo: &str) -> Option<HotkeyBinding> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key = String::new();
    for part in combo.split('+') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            _ => key = part.to_string(),
        }
    }
    if key.is_empty() {
        return None;
    }
    Some(HotkeyBinding {
        ctrl,
        alt,
        shift,
        key,
    })
}

/// Serialized application configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Версия схемы конфигурации (для одноразовых миграций).
    pub config_revision: u32,
    /// Portal restore token, saved so later launches do not re-prompt.
    pub restore_token: Option<String>,
    /// Physical size (px) of the captured monitor when the region was chosen.
    pub stream_size: Option<(i32, i32)>,
    /// Physical position (px) of the captured monitor in the virtual desktop.
    pub stream_position: Option<(i32, i32)>,
    /// Selected crop region (physical pixels, relative to the stream origin).
    pub region: Option<Region>,
    /// Physical-pixels-per-point factor measured at selection time (diagnostics).
    pub scale: Option<f64>,
    /// Translation engine settings.
    pub translate: TranslateConfig,
    /// SOCKS5 proxy settings.
    pub proxy: ProxyConfig,
    /// OCR language and model profile.
    pub ocr: OcrConfig,
    /// Window / overlay / operating-mode settings.
    pub ui: UiConfig,
    /// Горячие клавиши действий (версия 0.83).
    pub hotkeys: HotkeysConfig,
}

/// Thread-safe, file-backed configuration handle.
pub struct Store {
    path: PathBuf,
    inner: Mutex<Config>,
}

/// Текущая ревизия схемы конфигурации.
///
/// Ревизия 2: язык OCR по умолчанию — русский, а конфиги, где стоял `"en"` или
/// `"auto"` (встроенная латинская модель), один раз переключаются на
/// кириллицу — иначе русский текст распознавался латинскими «двойниками» букв.
pub const CONFIG_REVISION: u32 = 2;

/// Одноразовая миграция конфигурации. Возвращает `true`, если что-то изменено.
///
/// До ревизии 2 язык OCR `"en"`/`"auto"` означал встроенную модель PP-OCRv4
/// (латиница и китайский): кириллица в ней читалась как похожие латинские
/// буквы (`KraHHbM…` вместо `Экранный…`). Такие конфиги переключаются на
/// `"ru"` (PP-OCRv3 cyrillic). Явный выбор пользователя после обновления
/// (ревизия уже актуальная) не трогается.
pub fn migrate(cfg: &mut Config) -> bool {
    if cfg.config_revision >= CONFIG_REVISION {
        return false;
    }
    if matches!(cfg.ocr.lang.as_str(), "auto" | "en") {
        cfg.ocr.lang = "ru".to_string();
        // Явный «en» был привязан к старой латинской модели. Теперь «Авто»
        // передаётся движку как auto, и язык определяет он сам, поэтому старый
        // источник сбрасывается в «auto».
        if cfg.translate.source_lang == "en" {
            cfg.translate.source_lang = "auto".to_string();
        }
    }
    cfg.config_revision = CONFIG_REVISION;
    true
}

impl Store {
    /// Load the configuration (or create a default one on first run).
    pub fn load() -> Self {
        // Одноразовая миграция 0.81 → 0.82: старый каталог screen-translator
        // переносится в ~/.config/mst до чтения настроек.
        let migrated_paths = migrate_legacy_config();
        let path = config_path();
        let (mut config, existed) = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(config) => (config, true),
                Err(e) => {
                    tracing::warn!(
                        path = %path.display(),
                        "не удалось разобрать конфигурацию ({e}); используются значения по умолчанию"
                    );
                    (Config::default(), true)
                }
            },
            Err(_) => (Config::default(), false),
        };
        let migrated = migrate(&mut config);
        tracing::debug!(?path, migrated, migrated_paths, "loaded config");
        let store = Self {
            path,
            inner: Mutex::new(config),
        };
        // Миграция сохраняется сразу, чтобы её результат не потерялся.
        if migrated
            && existed
            && let Err(e) = store.update(|_| {})
        {
            tracing::warn!("не удалось сохранить миграцию конфигурации: {e:#}");
        }
        store
    }

    /// Return a copy of the current configuration.
    pub fn snapshot(&self) -> Config {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Mutate the configuration and persist it atomically.
    pub fn update(&self, f: impl FnOnce(&mut Config)) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut guard);
        let data = serde_json::to_string_pretty(&*guard)?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).with_context(|| format!("create dir {dir:?}"))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        {
            let mut file = fs::File::create(&tmp).with_context(|| format!("create {tmp:?}"))?;
            file.write_all(data.as_bytes())?;
            file.sync_all().ok();
        }
        fs::rename(&tmp, &self.path).with_context(|| format!("rename into {:?}", self.path))?;
        Ok(())
    }

    /// The absolute path of the config file (for logging / UI).
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Store с заданным конфигом и временным путём (только для тестов).
    ///
    /// Позволяет проверять воркеры на подготовленной конфигурации, не читая и
    /// не перезаписывая настоящий `~/.config/mst/config.json`.
    #[cfg(test)]
    pub fn ephemeral(config: Config) -> Self {
        Self {
            path: std::env::temp_dir().join(format!("mst-config-test-{}.json", std::process::id())),
            inner: Mutex::new(config),
        }
    }
}

/// `~/.config/mst/config.json`.
fn config_path() -> PathBuf {
    config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("config.json")
}

/// `~/.config/mst`.
pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|base| base.join(APP_DIR))
}

/// `~/.config/screen-translator` — только для миграции версий ≤ 0.81.
fn legacy_config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|base| base.join(LEGACY_APP_DIR))
}

/// Скопировать `config.json` и `secrets.json` из старого каталога в новый.
///
/// Миграция выполняется один раз: если в новом каталоге уже есть `config.json`,
/// пользовательские настройки не перезаписываются. `secrets.json` получает
/// права `0600` и при копировании.
pub fn migrate_config_dir_in(old: &Path, new: &Path) -> std::io::Result<bool> {
    if new.join("config.json").is_file() || !old.is_dir() {
        return Ok(false);
    }
    fs::create_dir_all(new)?;
    let mut migrated = false;
    for name in ["config.json", "secrets.json"] {
        let source = old.join(name);
        if !source.is_file() {
            continue;
        }
        let target = new.join(name);
        if target.exists() {
            continue;
        }
        fs::copy(&source, &target)?;
        #[cfg(unix)]
        if name == "secrets.json" {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
        }
        migrated = true;
    }
    Ok(migrated)
}

/// Best-effort миграция каталога конфигурации при старте (версия 0.82).
pub fn migrate_legacy_config() -> bool {
    let (Some(old), Some(new)) = (legacy_config_dir(), config_dir()) else {
        return false;
    };
    match migrate_config_dir_in(&old, &new) {
        Ok(true) => {
            tracing::info!(
                old = %old.display(),
                new = %new.display(),
                "настройки перенесены из screen-translator в mst"
            );
            true
        }
        Ok(false) => false,
        Err(e) => {
            tracing::warn!("не удалось перенести старую конфигурацию: {e}");
            false
        }
    }
}

/// Convert a selection rectangle (in egui points, relative to the overlay
/// window's top-left) into a physical-pixel [`Region`] of the PipeWire stream.
///
/// `stream` is the physical size of the captured monitor and `window_logical`
/// is the overlay window's size in points. Their ratio absorbs 100% / 125% /
/// 150% scaling and HiDPI, so the same selection always maps onto exactly the
/// same pixels of the captured buffer.
pub fn to_physical_region(
    stream: (i32, i32),
    window_logical: (f32, f32),
    rect_points: (f32, f32, f32, f32),
) -> Region {
    let (sw, sh) = stream;
    let (lw, lh) = window_logical;
    let sx = if lw > 0.0 { sw as f32 / lw } else { 1.0 };
    let sy = if lh > 0.0 { sh as f32 / lh } else { 1.0 };

    let (rx, ry, rw, rh) = rect_points;
    let x0 = (rx * sx).round() as i32;
    let y0 = (ry * sy).round() as i32;
    let x1 = ((rx + rw) * sx).round() as i32;
    let y1 = ((ry + rh) * sy).round() as i32;

    let x0 = x0.clamp(0, sw.max(0));
    let y0 = y0.clamp(0, sh.max(0));
    let x1 = x1.clamp(x0, sw.max(0));
    let y1 = y1.clamp(y0, sh.max(0));

    Region {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_100_percent_is_identity() {
        let r = to_physical_region((1920, 1080), (1920.0, 1080.0), (100.0, 50.0, 200.0, 100.0));
        assert_eq!(
            r,
            Region {
                x: 100,
                y: 50,
                w: 200,
                h: 100
            }
        );
    }

    #[test]
    fn scale_150_percent_scales_selection() {
        // 150%: a 1920x1080 buffer is presented as a 1280x720 point surface.
        let r = to_physical_region((1920, 1080), (1280.0, 720.0), (100.0, 50.0, 200.0, 100.0));
        assert_eq!(
            r,
            Region {
                x: 150,
                y: 75,
                w: 300,
                h: 150
            }
        );
    }

    #[test]
    fn scale_125_percent_scales_selection() {
        // 125%: 1920 -> 1536 points, 1080 -> 864 points.
        let r = to_physical_region((1920, 1080), (1536.0, 864.0), (100.0, 100.0, 80.0, 80.0));
        assert_eq!(
            r,
            Region {
                x: 125,
                y: 125,
                w: 100,
                h: 100
            }
        );
    }

    #[test]
    fn clamps_selection_to_stream_bounds() {
        let r = to_physical_region((1920, 1080), (1920.0, 1080.0), (-10.0, -10.0, 5000.0, 5000.0));
        assert_eq!(
            r,
            Region {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            }
        );
    }

    #[test]
    fn config_roundtrip_keeps_restore_token_and_region() {
        let cfg = Config {
            config_revision: CONFIG_REVISION,
            restore_token: Some("tok-123".into()),
            stream_size: Some((1920, 1080)),
            stream_position: Some((0, 0)),
            region: Some(Region {
                x: 10,
                y: 20,
                w: 30,
                h: 40,
            }),
            scale: Some(1.5),
            translate: TranslateConfig::default(),
            proxy: ProxyConfig::default(),
            ocr: OcrConfig::default(),
            ui: UiConfig::default(),
            hotkeys: HotkeysConfig::default(),
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.restore_token.as_deref(), Some("tok-123"));
        assert_eq!(back.region, cfg.region);
        assert_eq!(back.stream_size, Some((1920, 1080)));
    }

    #[test]
    fn ui_defaults_are_classic() {
        let ui = UiConfig::default();
        assert!(ui.always_on_top);
        assert_eq!(ui.opacity, 1.0);
        assert_eq!(ui.font_size, 14.0);
        assert!(!ui.show_source);
        assert_eq!(ui.mode(), TranslationMode::Auto);
        assert_eq!(ui.auto_interval_ms, 500);
        assert_eq!(ui.window_pos, None);
        // Окно перевода по умолчанию скрыто, непрозрачное и поверх всех окон.
        assert!(!ui.translation_window);
        assert_eq!(ui.translation_window_pos, None);
        assert_eq!(ui.translation_window_size, None);
        assert_eq!(ui.translation_window_opacity, 1.0);
        assert!(ui.translation_window_on_top);
        // Чистый интерфейс по умолчанию: виден только блок «Перевод».
        assert!(ui.show_translation_panel);
        assert!(!ui.show_ocr_panel);
        assert!(!ui.show_history_panel);
        assert!(!ui.manual_translate_window);
        assert_eq!(ui.manual_translate_window_pos, None);
        assert_eq!(ui.manual_translate_window_size, None);
    }

    /// Видимость панелей и окно ручного перевода сохраняются и восстанавливаются.
    #[test]
    fn panel_visibility_and_manual_window_roundtrip() {
        let mut cfg = Config::default();
        cfg.ui.show_translation_panel = false;
        cfg.ui.show_ocr_panel = true;
        cfg.ui.show_history_panel = true;
        cfg.ui.manual_translate_window = true;
        cfg.ui.manual_translate_window_pos = Some((88.0, 99.5));
        cfg.ui.manual_translate_window_size = Some((520.0, 430.0));

        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert!(!back.ui.show_translation_panel);
        assert!(back.ui.show_ocr_panel);
        assert!(back.ui.show_history_panel);
        assert!(back.ui.manual_translate_window);
        assert_eq!(back.ui.manual_translate_window_pos, Some((88.0, 99.5)));
        assert_eq!(back.ui.manual_translate_window_size, Some((520.0, 430.0)));
    }

    /// Старый конфиг без полей видимости панелей загружается с безопасными
    /// значениями по умолчанию благодаря `#[serde(default)]`: включён только
    /// блок «Перевод».
    #[test]
    fn old_config_without_panel_fields_uses_defaults() {
        let json = r#"{
            "ui": {
                "always_on_top": true,
                "opacity": 0.9,
                "translation_window": true
            }
        }"#;
        let cfg: Config = serde_json::from_str(json).unwrap();
        assert!(cfg.ui.translation_window);
        assert!((cfg.ui.opacity - 0.9).abs() < f32::EPSILON);
        assert!(cfg.ui.show_translation_panel);
        assert!(!cfg.ui.show_ocr_panel);
        assert!(!cfg.ui.show_history_panel);
        assert!(!cfg.ui.manual_translate_window);
    }

    /// Приложение стартует с неактивным переводом (`paused == true`).
    #[test]
    fn application_starts_paused() {
        let shared = crate::shared::Shared::new();
        assert!(shared.is_paused(), "перевод должен стартовать на паузе");
    }

    #[test]
    fn translation_window_settings_roundtrip() {
        let mut cfg = Config::default();
        cfg.ui.translation_window = true;
        cfg.ui.translation_window_pos = Some((320.0, 180.5));
        cfg.ui.translation_window_size = Some((460.0, 280.0));
        cfg.ui.translation_window_opacity = 0.65;
        cfg.ui.translation_window_on_top = false;

        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert!(back.ui.translation_window);
        assert_eq!(back.ui.translation_window_pos, Some((320.0, 180.5)));
        assert_eq!(back.ui.translation_window_size, Some((460.0, 280.0)));
        assert!((back.ui.translation_window_opacity - 0.65).abs() < f32::EPSILON);
        assert!(!back.ui.translation_window_on_top);
    }

    #[test]
    fn old_config_without_translation_window_fields_uses_defaults() {
        // Конфиг предыдущей версии (без полей окна перевода) загружается с
        // безопасными значениями по умолчанию благодаря `#[serde(default)]`.
        let json = r#"{
            "ui": {
                "always_on_top": false,
                "opacity": 0.8,
                "font_size": 16.0,
                "show_source": true,
                "window_pos": [10.0, 20.0]
            }
        }"#;
        let cfg: Config = serde_json::from_str(json).unwrap();
        assert!(!cfg.ui.always_on_top);
        assert!((cfg.ui.opacity - 0.8).abs() < f32::EPSILON);
        assert_eq!(cfg.ui.window_pos, Some((10.0, 20.0)));
        assert!(!cfg.ui.translation_window);
        assert_eq!(cfg.ui.translation_window_pos, None);
        assert_eq!(cfg.ui.translation_window_size, None);
        assert_eq!(cfg.ui.translation_window_opacity, 1.0);
        assert!(cfg.ui.translation_window_on_top);
    }

    #[test]
    fn ui_roundtrip_keeps_window_position_and_appearance() {
        let mut cfg = Config::default();
        cfg.ui.window_pos = Some((120.5, 240.25));
        cfg.ui.opacity = 0.75;
        cfg.ui.font_size = 16.0;
        cfg.ui.show_source = true;
        cfg.ui.always_on_top = false;
        cfg.ui.translation_mode = "manual".to_string();
        cfg.ocr.lang = "ja".to_string();
        cfg.ocr.model = "custom".to_string();

        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.ui.window_pos, Some((120.5, 240.25)));
        assert!((back.ui.opacity - 0.75).abs() < f32::EPSILON);
        assert!((back.ui.font_size - 16.0).abs() < f32::EPSILON);
        assert!(back.ui.show_source);
        assert!(!back.ui.always_on_top);
        assert_eq!(back.ui.mode(), TranslationMode::Manual);
        assert_eq!(back.ocr.lang, "ja");
        assert_eq!(back.ocr.model, "custom");
    }

    #[test]
    fn old_config_without_new_fields_still_loads() {
        // Файл конфигурации без `ocr`/`ui` (как до доработки) должен
        // подхватываться с настройками по умолчанию.
        let json = r#"{
            "restore_token": "keep-me",
            "region": {"x": 1, "y": 2, "w": 3, "h": 4},
            "translate": {"engine": "yandex", "source_lang": "en", "target_lang": "ru"},
            "proxy": {"enabled": true, "host": "127.0.0.1", "port": 1080}
        }"#;
        let cfg: Config = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.restore_token.as_deref(), Some("keep-me"));
        assert_eq!(cfg.region.map(|r| r.w), Some(3));
        assert_eq!(cfg.translate.engine, "yandex");
        assert_eq!(cfg.ocr, OcrConfig::default());
        assert_eq!(cfg.ui.font_size, 14.0);
    }

    #[test]
    fn translation_mode_roundtrips_and_unknown_falls_back() {
        for mode in TranslationMode::ALL {
            assert_eq!(TranslationMode::parse(mode.id()), mode);
            assert!(!mode.label().is_empty());
        }
        assert_eq!(TranslationMode::parse("nonsense"), TranslationMode::Auto);
        assert_eq!(TranslationMode::parse("  manual "), TranslationMode::Manual);
        assert_eq!(TranslationMode::parse("hotkey"), TranslationMode::Hotkey);
    }

    /// «Авто» в переводе остаётся «авто» при любом языке OCR: язык определяет
    /// сам движок, иначе `ru → ru` не переводил бы английский текст.
    #[test]
    fn effective_source_keeps_auto_regardless_of_ocr_language() {
        let mut cfg = Config::default();
        cfg.translate.source_lang = "auto".to_string();
        cfg.ocr.lang = "ja".to_string();
        assert_eq!(effective_source(&cfg), "auto");

        cfg.ocr.lang = "auto".to_string();
        assert_eq!(effective_source(&cfg), "auto");

        cfg.ocr.lang = "ru".to_string();
        assert_eq!(effective_source(&cfg), "auto");

        // Явно выбранный язык источника не подменяется языком OCR.
        cfg.translate.source_lang = "en".to_string();
        cfg.ocr.lang = "de".to_string();
        assert_eq!(effective_source(&cfg), "en");
    }

    /// Сравнение кодов языков: регистр, регион и `auto` учитываются так, чтобы
    /// перевод `ru → ru` не отправлялся в движок.
    #[test]
    fn same_language_normalizes_codes_and_ignores_auto() {
        assert!(same_language("ru", "ru"));
        assert!(same_language("ru", "RU"));
        assert!(same_language(" ru ", "RU"));
        assert!(same_language("zh-CN", "zh"));
        assert!(same_language("pt_BR", "pt"));
        assert!(!same_language("en", "ru"));
        assert!(!same_language("auto", "ru"));
        assert!(!same_language("ru", "auto"));
        assert!(!same_language("auto", "auto"));
        assert!(!same_language("", "ru"));
    }

    /// Потоки ONNX настраиваются; по умолчанию — «авто» (по ядрам CPU).
    #[test]
    fn ocr_threads_roundtrip_and_default_to_auto() {
        assert_eq!(OcrConfig::default().intra_threads, 0);

        let mut cfg = Config::default();
        cfg.ocr.intra_threads = 4;
        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.ocr.intra_threads, 4);

        // Старый конфиг без поля подхватывается со значением «авто».
        let old: Config = serde_json::from_str(r#"{"ocr": {"lang": "en"}}"#).unwrap();
        assert_eq!(old.ocr.intra_threads, 0);
        assert_eq!(old.ocr.lang, "en");
    }

    #[test]
    fn language_tables_are_usable_in_menu_order() {
        assert_eq!(OCR_LANGS[0].0, "auto");
        assert_eq!(TRANSLATE_LANGS[0].0, "ru");
        assert!(OCR_LANGS.iter().any(|(id, _)| *id == "ja"));
        // Кириллица выбирается в меню и уходит на отдельную модель OCR.
        assert!(OCR_LANGS.iter().any(|(id, _)| *id == "ru"));
        assert!(OCR_LANGS.iter().any(|(id, _)| *id == "uk"));
        assert!(TRANSLATE_LANGS.iter().any(|(id, _)| *id == "en"));
    }

    /// Язык OCR по умолчанию — русский, поэтому из коробки загружается
    /// кириллическая модель, а не встроенная латинская (иначе русский текст
    /// распознаётся латинскими «двойниками» букв).
    #[test]
    fn default_ocr_language_is_russian() {
        let ocr = OcrConfig::default();
        assert_eq!(ocr.lang, "ru");
        assert_eq!(
            crate::ocr::models::lang_rec(&ocr.lang),
            Some(crate::ocr::models::CYRILLIC)
        );
        // Язык перевода «Авто» остаётся «авто»: язык определяет движок,
        // язык OCR влияет только на модель распознавания.
        let cfg = Config::default();
        assert_eq!(effective_source(&cfg), "auto");
        // «Авто» и «Английский» по-прежнему используют встроенную модель.
        assert_eq!(crate::ocr::models::lang_rec("auto"), None);
        assert_eq!(crate::ocr::models::lang_rec("en"), None);
    }

    /// Старый конфиг с английским (латинским) OCR один раз переключается на
    /// кириллицу — именно из-за `"lang": "en"` русский текст читался
    /// латинскими буквами.
    #[test]
    fn old_english_ocr_config_is_migrated_to_cyrillic() {
        let json = r#"{
            "restore_token": "tok",
            "translate": {"engine": "google_free", "source_lang": "en", "target_lang": "ru"},
            "ocr": {"lang": "en", "model": "ppocrv4", "intra_threads": 0}
        }"#;
        let mut cfg: Config = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.config_revision, 0);
        assert!(migrate(&mut cfg));
        assert_eq!(cfg.ocr.lang, "ru");
        assert_eq!(
            crate::ocr::models::lang_rec(&cfg.ocr.lang),
            Some(crate::ocr::models::CYRILLIC)
        );
        // Источник перевода больше не «английский»: он остаётся «авто», а
        // язык определяет движок перевода.
        assert_eq!(cfg.translate.source_lang, "auto");
        assert_eq!(effective_source(&cfg), "auto");
        assert_eq!(cfg.config_revision, CONFIG_REVISION);
        // Повторная миграция ничего не меняет.
        assert!(!migrate(&mut cfg));
        assert_eq!(cfg.ocr.lang, "ru");
    }

    /// Миграция не переписывает «auto» на «en» и не трогает конфиг, где
    /// пользователь уже выбрал кириллический язык.
    #[test]
    fn migration_keeps_cyrillic_and_respects_the_revision() {
        let mut cyrillic = Config::default();
        cyrillic.ocr.lang = "uk".to_string();
        cyrillic.translate.source_lang = "en".to_string();
        assert!(migrate(&mut cyrillic));
        // Украинский — уже кириллица: язык OCR и источник перевода не меняются.
        assert_eq!(cyrillic.ocr.lang, "uk");
        assert_eq!(cyrillic.translate.source_lang, "en");

        // Конфиг текущей ревизии с явным английским не мигрируется.
        let mut explicit = Config {
            config_revision: CONFIG_REVISION,
            ..Config::default()
        };
        explicit.ocr.lang = "en".to_string();
        assert!(!migrate(&mut explicit));
        assert_eq!(explicit.ocr.lang, "en");
    }

    /// «Авто» в старом конфиге тоже означало встроенную латинскую модель.
    #[test]
    fn old_auto_ocr_config_is_migrated_to_russian() {
        let mut cfg = Config::default();
        cfg.ocr.lang = "auto".to_string();
        cfg.translate.source_lang = "auto".to_string();
        assert!(migrate(&mut cfg));
        assert_eq!(cfg.ocr.lang, "ru");
        // «Авто» в переводе остаётся «Авто»: язык определяет движок перевода.
        assert_eq!(cfg.translate.source_lang, "auto");
    }

    /// Настройки новых бесплатных движков по умолчанию пустые, сохраняются и
    /// читаются старым конфигом без этих полей (версия 0.7).
    #[test]
    fn lingva_and_mymemory_settings_default_and_roundtrip() {
        let defaults = TranslateConfig::default();
        assert!(defaults.lingva_url.is_empty());
        assert!(defaults.mymemory_email.is_empty());

        let mut cfg = Config::default();
        cfg.translate.lingva_url = "https://lingva.example".to_string();
        cfg.translate.mymemory_email = "user@example.com".to_string();
        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.translate.lingva_url, "https://lingva.example");
        assert_eq!(back.translate.mymemory_email, "user@example.com");
        assert_eq!(back.translate.engine, "google_free");

        // Старый конфиг без новых полей подхватывается с пустыми значениями.
        let old: Config = serde_json::from_str(
            r#"{"translate": {"engine": "lingva", "source_lang": "auto", "target_lang": "ru"}}"#,
        )
        .unwrap();
        assert_eq!(old.translate.engine, "lingva");
        assert!(old.translate.lingva_url.is_empty());
        assert!(old.translate.mymemory_email.is_empty());
    }


    /// Старый конфиг без блока `hotkeys` подхватывает комбинации по умолчанию
    /// (`#[serde(default)]`), новая — «Alt+Q» для разового перевода области.
    #[test]
    fn old_config_without_hotkeys_uses_defaults() {
        let cfg: Config = serde_json::from_str(r#"{"restore_token":"keep-me"}"#).unwrap();
        assert_eq!(cfg.restore_token.as_deref(), Some("keep-me"));
        assert_eq!(cfg.hotkeys, HotkeysConfig::default());
        assert_eq!(cfg.hotkeys.snip_translate, "Alt+Q");
        // Комбинация разового перевода не конфликтует с остальными действиями.
        let snip = parse_hotkey(&cfg.hotkeys.snip_translate).expect("Alt+Q разбирается");
        for combo in [
            &cfg.hotkeys.show_hide,
            &cfg.hotkeys.select_area,
            &cfg.hotkeys.translate_now,
            &cfg.hotkeys.overlay,
            &cfg.hotkeys.pause,
        ] {
            assert_ne!(parse_hotkey(combo), Some(snip.clone()));
        }
        assert_eq!(cfg.hotkeys.overlay, "Ctrl+Alt+O");
        assert_eq!(cfg.hotkeys.pause, "Ctrl+Alt+P");
    }

    /// Блок горячих клавиш сохраняется и читается без потерь (версия 0.83).
    #[test]
    fn hotkeys_roundtrip() {
        let mut cfg = Config::default();
        cfg.hotkeys.snip_translate = "Ctrl+Shift+X".to_string();
        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.hotkeys.snip_translate, "Ctrl+Shift+X");
        assert_eq!(back.hotkeys, cfg.hotkeys);
    }

    /// Разбор комбинации: модификаторы и клавиша, регистр и пробелы не важны.
    #[test]
    fn parse_hotkey_reads_modifiers_and_key() {
        let alt_q = parse_hotkey(" alt + q ").expect("комбинация");
        assert!(alt_q.alt && !alt_q.ctrl && !alt_q.shift);
        assert_eq!(alt_q.key, "q");

        let ctrl_shift_x = parse_hotkey("Ctrl+Shift+X").expect("комбинация");
        assert!(ctrl_shift_x.ctrl && ctrl_shift_x.shift && !ctrl_shift_x.alt);
        assert_eq!(ctrl_shift_x.key, "X");

        assert_eq!(parse_hotkey(""), None);
        assert_eq!(parse_hotkey("Ctrl+Alt"), None);
    }

    /// screen-translator в новый mst; secrets.json получает права 0600.
    #[cfg(unix)]
    #[test]
    fn legacy_config_and_secrets_are_migrated_once() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!(
            "mst-config-migrate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let old = base.join("screen-translator");
        let new = base.join("mst");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("config.json"), br#"{"restore_token":"tok"}"#).unwrap();
        fs::write(old.join("secrets.json"), br#"{"yandex_key":"secret"}"#).unwrap();
        fs::set_permissions(old.join("secrets.json"), fs::Permissions::from_mode(0o644)).unwrap();

        assert!(migrate_config_dir_in(&old, &new).unwrap());
        assert!(new.join("config.json").is_file());
        let config = fs::read_to_string(new.join("config.json")).unwrap();
        assert!(config.contains("restore_token"));
        let secrets = new.join("secrets.json");
        assert_eq!(fs::read_to_string(&secrets).unwrap(), r#"{"yandex_key":"secret"}"#);
        assert_eq!(fs::metadata(&secrets).unwrap().permissions().mode() & 0o777, 0o600);

        // Повторная миграция не перезаписывает существующий config.json.
        fs::write(new.join("config.json"), br#"{"kept":true}"#).unwrap();
        assert!(!migrate_config_dir_in(&old, &new).unwrap());
        assert_eq!(fs::read_to_string(new.join("config.json")).unwrap(), r#"{"kept":true}"#);
        let _ = fs::remove_dir_all(&base);
    }
}
