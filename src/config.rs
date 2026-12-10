//! Persistent configuration stored in `~/.config/mst/config.json`.
//!
//! Stage 1 persists the portal `restore_token` (so later launches skip the
//! system picker) and the user-selected capture region (in the *physical*
//! pixels of the captured image, so cropping is exact at any KDE scale).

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

/// Translation engine settings (Stage 3).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslateConfig {
    /// `google_free` | `yandex_free` | `lingva` | `mymemory` | `google_cloud` |
    /// `yandex` | `openrouter`.
    pub engine: String,
    /// Source language code, `"auto"` for autodetection.
    ///
    /// По умолчанию — `"en"` (0.97): тексты в играх и программах чаще всего
    /// английские, поэтому движок переводит их сразу, без лишнего шага
    /// автоопределения.
    pub source_lang: String,
    /// Target language code. По умолчанию — `"ru"` (русский).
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
            // 0.97: приоритетная пара перевода — английский → русский.
            source_lang: "en".to_string(),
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
    /// По умолчанию — `"en"` (0.96.1): встроенная модель PP-OCRv4 точнее всего
    /// читает латиницу в играх и программах. Для кириллицы выбирается `"ru"`
    /// (PP-OCRv3 cyrillic), `"auto"` — автоопределение движком.
    pub lang: String,
    /// Профиль моделей: `"ppocrv4"` (встроенный быстрый PP-OCRv4 Mobile),
    /// `"ppocrv4-server"` (точная серверная модель PP-OCRv4 Server) или каталог
    /// в `models/` с собственными `det.onnx` / `rec.onnx` / `dict.txt`.
    pub model: String,
    /// Потоки ONNX Runtime на сессию (`0` — авто: не больше 4, чтобы OCR не
    /// занимал все ядра процессора).
    pub intra_threads: usize,
    /// Игровая предобработка снимка: 2× увеличение (CatmullRom) → grayscale →
    /// автоинверсия тёмного фона → бинаризация Оцу (версия 0.93).
    #[serde(default = "default_true")]
    pub game_preprocess: bool,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            // 0.96.1: английский — встроенная PP-OCRv4 точнее читает латиницу.
            lang: "en".to_string(),
            model: "ppocrv4".to_string(),
            intra_threads: 0,
            game_preprocess: true,
        }
    }
}

/// Значение `true` по умолчанию для новых флагов конфигурации (`#[serde(default)]`).
fn default_true() -> bool {
    true
}

/// Размер шрифта текста перевода в окне `MST — перевод` по умолчанию (0.97.2).
pub const DEFAULT_RESULT_FONT_SIZE: f32 = 15.0;
/// Внутренний отступ текста от краёв окна перевода по умолчанию (0.97.2).
pub const DEFAULT_RESULT_PADDING: f32 = 8.0;
/// Семейство шрифта окна перевода по умолчанию: Wine Tahoma интерфейса (0.97.2).
pub const DEFAULT_RESULT_FONT_FAMILY: &str = "proportional";
/// Светлый цвет текста игрового HUD по умолчанию (0.97.2).
pub const DEFAULT_RESULT_TEXT_COLOR: [u8; 4] = [240, 240, 240, 255];
/// Чёрный цвет текста классического окна Win2000 по умолчанию (0.97.2).
pub const DEFAULT_RESULT_CLASSIC_TEXT_COLOR: [u8; 4] = [0, 0, 0, 255];
/// Цвет подложки игрового HUD по умолчанию — тёмный графит (0.97.2).
pub const DEFAULT_RESULT_BG_COLOR: [u8; 4] = [14, 14, 16, 255];
/// Допустимый диапазон размера шрифта окна перевода (точки, 0.97.2).
pub const RESULT_FONT_SIZE_RANGE: (f32, f32) = (10.0, 36.0);
/// Допустимый диапазон внутренних отступов текста окна перевода (0.97.2).
pub const RESULT_PADDING_RANGE: (f32, f32) = (2.0, 24.0);

/// Ограничить размер шрифта окна перевода допустимым диапазоном.
pub fn clamp_result_font_size(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(RESULT_FONT_SIZE_RANGE.0, RESULT_FONT_SIZE_RANGE.1)
    } else {
        DEFAULT_RESULT_FONT_SIZE
    }
}

/// Ограничить внутренний отступ текста окна перевода допустимым диапазоном.
pub fn clamp_result_padding(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(RESULT_PADDING_RANGE.0, RESULT_PADDING_RANGE.1)
    } else {
        DEFAULT_RESULT_PADDING
    }
}

fn default_result_font_size() -> f32 {
    DEFAULT_RESULT_FONT_SIZE
}

fn default_result_font_family() -> String {
    DEFAULT_RESULT_FONT_FAMILY.to_owned()
}

fn default_result_text_color() -> [u8; 4] {
    DEFAULT_RESULT_TEXT_COLOR
}

fn default_result_classic_text_color() -> [u8; 4] {
    DEFAULT_RESULT_CLASSIC_TEXT_COLOR
}

fn default_result_bg_color() -> [u8; 4] {
    DEFAULT_RESULT_BG_COLOR
}

fn default_result_padding() -> f32 {
    DEFAULT_RESULT_PADDING
}

/// Настройки окна и интерфейса (версия 0.91: сворачиваемые блоки).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Держать окно поверх остальных.
    pub always_on_top: bool,
    /// Прозрачность окна, 0.25..=1.0.
    pub opacity: f32,
    /// Кегль текста перевода, px.
    pub font_size: f32,
    /// Показывать блок «Распознанный текст (OCR)».
    pub show_ocr_text: bool,
    /// Показывать блок «Ручной ввод».
    pub show_manual_input: bool,
    /// Показывать блок «Перевод».
    pub show_translation: bool,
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
    /// Показывать сворачиваемый блок «История» в главном окне.
    pub show_history: bool,
    /// Высота поля блока «Ручной ввод» (точки, тянется сплиттером).
    pub manual_input_height: f32,
    /// Высота поля блока «Перевод» (точки, тянется сплиттером).
    pub translation_height: f32,
    /// Высота поля блока «Распознанный текст (OCR)» (точки).
    pub ocr_text_height: f32,
    /// Высота списка блока «История» (точки).
    pub history_height: f32,
    /// Копировать готовый перевод области в буфер обмена автоматически.
    pub auto_copy_result: bool,
    /// Игровой режим окна результата перевода (версия 0.95.2).
    ///
    /// `false` — классическое окно Windows 2000 с синим заголовком, кнопками
    /// `_`/`□`/`×`, 3D-рамкой и нижней панелью; `true` — минималистичный
    /// полупрозрачный HUD без заголовка и толстых рамок поверх игры.
    #[serde(default)]
    pub result_window_game_mode: bool,
    /// Сквозной клик мыши в игровом режиме окна результата (0.95.2).
    ///
    /// `true` — все клики и движения мыши проходят сквозь HUD прямо в игру;
    /// включается **только вручную** (0.95.7): кнопкой «Закрепить» на козырьке,
    /// кнопкой/галочкой «Сквозной клик» или пунктом трея — без `Space` и
    /// автотаймеров. Действует только при `result_window_game_mode == true`.
    #[serde(default)]
    pub result_window_passthrough: bool,
    /// Размер шрифта текста перевода в окне `MST — перевод` (0.97.2).
    ///
    /// Независим от мелкого системного шрифта интерфейса: диапазон
    /// [`RESULT_FONT_SIZE_RANGE`] (10–36 px), по умолчанию 15 px.
    #[serde(default = "default_result_font_size")]
    pub translation_window_font_size: f32,
    /// Шрифт текста перевода (0.97.2).
    ///
    /// `"proportional"` — основной шрифт Wine Tahoma, `"monospace"` —
    /// моноширинный, иное значение — путь к `.ttf`/`.otf`-файлу на диске
    /// (шрифт загружается в egui при первом кадре окна перевода).
    #[serde(default = "default_result_font_family")]
    pub translation_window_font_family: String,
    /// Жирное начертание текста перевода поверх игр (0.97.2).
    #[serde(default)]
    pub translation_window_bold: bool,
    /// Цвет текста игрового HUD: `[r, g, b, a]` (0.97.2).
    #[serde(default = "default_result_text_color")]
    pub translation_window_text_color: [u8; 4],
    /// Цвет текста классического окна Win2000: `[r, g, b, a]` (0.97.2).
    #[serde(default = "default_result_classic_text_color")]
    pub translation_window_classic_text_color: [u8; 4],
    /// Цвет подложки игрового HUD: `[r, g, b, a]` (0.97.2).
    ///
    /// Альфа-канал дополнительно умножается на
    /// `translation_window_opacity` (ползунок «Прозрачность окна», 20–100 %).
    #[serde(default = "default_result_bg_color")]
    pub translation_window_bg_color: [u8; 4],
    /// Внутренний отступ текста от краёв окна перевода (0.97.2).
    ///
    /// Диапазон [`RESULT_PADDING_RANGE`] (2–24 px), по умолчанию 8 px.
    #[serde(default = "default_result_padding")]
    pub translation_window_padding: f32,
    /// Автоматически подстраивать высоту окна перевода под длину текста
    /// (0.97.4).
    ///
    /// `true` — окно `MST — перевод` само увеличивает высоту под многострочные
    /// диалоги (до безопасного максимума: 680 точек или 75 % высоты монитора) и
    /// уменьшает её для коротких переводов. Ширина окна остаётся такой, какую
    /// выбрал пользователь. По умолчанию включено.
    #[serde(default = "default_true")]
    pub translation_window_auto_height: bool,
}

impl UiConfig {
    /// Размер шрифта окна перевода, ограниченный [`RESULT_FONT_SIZE_RANGE`].
    pub fn result_font_size(&self) -> f32 {
        clamp_result_font_size(self.translation_window_font_size)
    }

    /// Отступ текста окна перевода, ограниченный [`RESULT_PADDING_RANGE`].
    pub fn result_padding(&self) -> f32 {
        clamp_result_padding(self.translation_window_padding)
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            always_on_top: true,
            opacity: 1.0,
            font_size: 14.0,
            show_ocr_text: true,
            show_manual_input: true,
            show_translation: true,
            window_pos: None,
            translation_window: false,
            translation_window_pos: None,
            translation_window_size: None,
            translation_window_opacity: 1.0,
            translation_window_on_top: true,
            show_history: false,
            manual_input_height: 88.0,
            translation_height: 96.0,
            ocr_text_height: 72.0,
            history_height: 120.0,
            auto_copy_result: true,
            result_window_game_mode: false,
            result_window_passthrough: false,
            translation_window_font_size: DEFAULT_RESULT_FONT_SIZE,
            translation_window_font_family: DEFAULT_RESULT_FONT_FAMILY.to_owned(),
            translation_window_bold: false,
            translation_window_text_color: DEFAULT_RESULT_TEXT_COLOR,
            translation_window_classic_text_color: DEFAULT_RESULT_CLASSIC_TEXT_COLOR,
            translation_window_bg_color: DEFAULT_RESULT_BG_COLOR,
            translation_window_padding: DEFAULT_RESULT_PADDING,
            translation_window_auto_height: true,
        }
    }
}

/// Коды языков OCR (в порядке отображения в меню настроек).
///
/// Кириллические языки (`ru`, `uk`, `bg`) распознаются отдельной моделью
/// PP-OCRv3 cyrillic (см. `ocr::models::lang_rec`), латиница — встроенной или
/// языковой латинской моделью, `ja` — японской.
///
/// Для игр на английском выбирайте `"en"`: он использует встроенную модель
/// PP-OCRv4, которая точнее читает латиницу; для русского текста — `"ru"`
/// (PP-OCRv3 cyrillic). Подсказка продублирована на вкладке «Настройки → OCR».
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

/// Профили моделей OCR (в порядке отображения в «Настройки → OCR»).
///
/// * `ppocrv4` — встроенный быстрый набор: детектор PP-OCRv4 + распознаватель
///   `ch_PP-OCRv4_rec_infer.onnx` (mobile), плюс языковые пары (cyrillic /
///   latin / japan) для выбранного языка.
/// * `ppocrv4-server` — точная серверная модель распознавания
///   `ch_PP-OCRv4_rec_server_infer.onnx` (`rec_server.onnx` в каталоге
///   `~/.local/share/mst/models/`), общий детектор `det.onnx` и словарь
///   `dict.txt`. Обе модели хранятся рядом, поэтому переключение между ними
///   мгновенное и без повторного скачивания.
pub const OCR_MODELS: [(&str, &str); 2] = [
    ("ppocrv4", "PP-OCRv4 Mobile (быстрый)"),
    ("ppocrv4-server", "PP-OCRv4 Server (точная модель)"),
];

/// Подпись профиля модели OCR для интерфейса.
///
/// Неизвестное имя (локальный профиль-каталог, установленный вручную)
/// показывается как есть, пустое — как быстрый PP-OCRv4.
pub fn ocr_model_label(model: &str) -> &str {
    let name = model.trim();
    if name.is_empty() {
        return OCR_MODELS[0].1;
    }
    for (id, label) in OCR_MODELS {
        if name.eq_ignore_ascii_case(id) {
            return label;
        }
    }
    name
}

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
    /// Translation engine settings.
    pub translate: TranslateConfig,
    /// SOCKS5 proxy settings.
    pub proxy: ProxyConfig,
    /// OCR language and model profile.
    pub ocr: OcrConfig,
    /// Window / interface settings.
    pub ui: UiConfig,
    /// Горячие клавиши действий.
    pub hotkeys: HotkeysConfig,
}

/// Thread-safe, file-backed configuration handle.
pub struct Store {
    path: PathBuf,
    inner: Mutex<Config>,
    /// Время последней загрузки/записи файла конфигурации.
    ///
    /// В архитектуре 0.95 конфигурацию меняют два процесса: демон и главное
    /// окно. По `mtime` [`Store::snapshot`] подхватывает изменения, сделанные
    /// другим процессом, без перезапуска и без ручной синхронизации.
    mtime: Mutex<Option<std::time::SystemTime>>,
    /// Подхватывать изменения файла (выключено для тестового `ephemeral`).
    reload: bool,
}

/// Текущая ревизия схемы конфигурации.
///
/// Ревизия 2: язык OCR по умолчанию — русский, а конфиги, где стоял `"en"` или
/// `"auto"` (встроенная латинская модель), один раз переключаются на
/// кириллицу — иначе русский текст распознавался латинскими «двойниками» букв.
/// Ревизия 3 (0.93): игровая предобработка (2× + автоинверсия + Оцу) один раз
/// включается принудительно — простой 1-прогонный пайплайн теперь основной.
/// Ревизия 4 (0.95.7): сквозной клик игрового HUD включается только вручную,
/// поэтому старый `result_window_passthrough = true` сбрасывается — окно
/// сначала можно спокойно перетащить на нужное место.
/// Ревизия 5 (0.97): включается приоритетная пара перевода EN → RU
/// (`translate.source_lang = "en"`, `translate.target_lang = "ru"`) и
/// английский язык OCR; после обновления это выставляется один раз всем.
pub const CONFIG_REVISION: u32 = 5;

/// Одноразовая миграция конфигурации. Возвращает `true`, если что-то изменено.
///
/// Каждый шаг применяется по номеру ревизии, поэтому обновление с любой
/// версии выполняет только недостающие шаги:
/// * До ревизии 2 язык OCR `"en"`/`"auto"` означал встроенную модель PP-OCRv4
///   (латиница и китайский): кириллица в ней читалась как похожие латинские
///   буквы. Тогда же явный источник `en` уступал автоопределению.
/// * До ревизии 3 игровая предобработка (`2×` CatmullRom + автоинверсия + Оцу)
///   могла быть выключена в 0.92 — в 0.93 она включена по умолчанию.
/// * До ревизии 4 (0.95.7) сквозной клик игрового HUD включался автоматически
///   (пробел, отпускание мыши, таймаут) — старый `true` сбрасывается.
/// * До ревизии 5 (0.97) включается приоритетный перевод EN → RU: источник
///   `"en"`, цель `"ru"`, язык OCR `"en"`.
///
/// Явный выбор пользователя после обновления (ревизия уже актуальная) не
/// трогается.
pub fn migrate(cfg: &mut Config) -> bool {
    if cfg.config_revision >= CONFIG_REVISION {
        return false;
    }
    // До ревизии 2: явный «en» был привязан к старой латинской модели. Теперь
    // «Авто» передаётся движку как auto, и язык определяет он сам, поэтому
    // старый источник сбрасывается в «auto».
    if cfg.config_revision < 2
        && matches!(cfg.ocr.lang.as_str(), "auto" | "en")
        && cfg.translate.source_lang == "en"
    {
        cfg.translate.source_lang = "auto".to_string();
    }
    // 0.93: простая игровая предобработка (2× + автоинверсия + Оцу).
    if cfg.config_revision < 3 {
        cfg.ocr.game_preprocess = true;
    }
    // 0.95.7: сквозной клик — только вручную, без `Space` и автотаймеров.
    if cfg.config_revision < 4 {
        cfg.ui.result_window_passthrough = false;
    }
    // 0.97: приоритетная языковая пара — английский → русский, а язык OCR —
    // английский (PP-OCRv4 точнее читает латиницу). Ручной выбор после
    // миграции сохраняется: ревизия уже актуальная.
    if cfg.config_revision < 5 {
        cfg.translate.source_lang = "en".to_string();
        cfg.translate.target_lang = "ru".to_string();
        cfg.ocr.lang = "en".to_string();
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
        let mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
        let store = Self {
            path,
            inner: Mutex::new(config),
            mtime: Mutex::new(mtime),
            reload: true,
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
    ///
    /// Перед копией проверяется `mtime` файла: изменения, сделанные другим
    /// процессом MST (демон ↔ главное окно), подхватываются автоматически
    /// (версия 0.95).
    pub fn snapshot(&self) -> Config {
        self.reload_if_changed();
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Перечитать конфигурацию, если файл изменил другой процесс.
    ///
    /// Ошибки чтения/разбора игнорируются: в памяти остаётся последняя
    /// корректная конфигурация (частично записанный файл не должен ломать UI).
    pub fn reload_if_changed(&self) {
        if !self.reload {
            return;
        }
        let Ok(modified) = fs::metadata(&self.path).and_then(|m| m.modified()) else {
            return;
        };
        {
            let seen = self
                .mtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *seen == Some(modified) {
                return;
            }
        }
        let Ok(text) = fs::read_to_string(&self.path) else {
            return;
        };
        let Ok(config) = serde_json::from_str::<Config>(&text) else {
            return;
        };
        *self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = config;
        *self
            .mtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(modified);
        tracing::debug!(path = %self.path.display(), "конфигурация перечитана из файла");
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
        // Свой же файл не должен считаться «изменённым извне».
        let mtime = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        *self
            .mtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = mtime;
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
            mtime: Mutex::new(None),
            reload: false,
        }
    }

    /// Store на заданном файле с включённым подхватом изменений (только тесты).
    ///
    /// Ведёт себя как настоящий `Store::load()`: запись в файл и чтение
    /// `mtime`, поэтому проверяет синхронизацию «главное окно ↔ демон».
    #[cfg(test)]
    pub fn at(path: std::path::PathBuf, config: Config) -> Self {
        Self {
            path,
            inner: Mutex::new(config),
            // Как `Store::load()`: первый `snapshot` читает файл с диска.
            mtime: Mutex::new(None),
            reload: true,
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


#[cfg(test)]
mod tests {
    use super::*;

    /// Настройки окна по умолчанию: окно поверх всех, прозрачность 100 %,
    /// кегль 14 px, блоки «Ручной ввод», «Перевод» и OCR видны, история
    /// свёрнута, окно результата выключено, игровая предобработка включена.
    #[test]
    fn ui_defaults_are_classic() {
        let ui = UiConfig::default();
        assert!(ui.always_on_top);
        assert!((ui.opacity - 1.0).abs() < 1e-6);
        assert!((ui.font_size - 14.0).abs() < 1e-6);
        assert!(ui.show_ocr_text);
        assert!(ui.show_manual_input);
        assert!(ui.show_translation);
        assert!(ui.auto_copy_result);
        assert!(!ui.translation_window);
        assert!(!ui.show_history);
        assert!(ui.manual_input_height >= 48.0);
        assert!(ui.translation_height >= 48.0);
        assert!(ui.ocr_text_height >= 48.0);
        assert!(ui.history_height >= 48.0);
        assert!(OcrConfig::default().game_preprocess);
    }

    /// Видимость блоков и их высоты сохраняются в `config.json` (0.91).
    #[test]
    fn block_visibility_and_heights_roundtrip() {
        let mut cfg = Config::default();
        cfg.ui.show_manual_input = false;
        cfg.ui.show_translation = true;
        cfg.ui.show_ocr_text = false;
        cfg.ui.manual_input_height = 140.0;
        cfg.ui.translation_height = 210.0;
        cfg.ui.ocr_text_height = 64.0;
        cfg.ui.history_height = 300.0;
        let json = serde_json::to_string(&cfg).expect("сериализация");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert!(!back.ui.show_manual_input);
        assert!(back.ui.show_translation);
        assert!(!back.ui.show_ocr_text);
        assert!((back.ui.manual_input_height - 140.0).abs() < 1e-6);
        assert!((back.ui.translation_height - 210.0).abs() < 1e-6);
        assert!((back.ui.ocr_text_height - 64.0).abs() < 1e-6);
        assert!((back.ui.history_height - 300.0).abs() < 1e-6);
    }

    /// Старый конфиг без новых полей читается: блоки видны, высоты —
    /// значения по умолчанию, игровая предобработка включена.
    #[test]
    fn old_config_without_block_fields_uses_defaults() {
        let json = r#"{"config_revision":2,"ui":{"show_history":true},
            "ocr":{"lang":"ru","model":"ppocrv4"}}"#;
        let cfg: Config = serde_json::from_str(json).expect("конфиг читается");
        assert!(cfg.ui.show_manual_input);
        assert!(cfg.ui.show_translation);
        assert!(cfg.ui.show_ocr_text);
        assert!(cfg.ocr.game_preprocess);
        assert!((cfg.ui.manual_input_height - UiConfig::default().manual_input_height).abs() < 1e-6);
    }

    /// Конфигурация переживает сериализацию: движок, языки и горячие клавиши.
    #[test]
    fn config_roundtrip_keeps_engine_languages_and_hotkeys() {
        let mut cfg = Config::default();
        cfg.translate.engine = "lingva".to_string();
        cfg.translate.source_lang = "en".to_string();
        cfg.translate.target_lang = "ru".to_string();
        cfg.hotkeys.snip_translate = "Alt+Q".to_string();
        cfg.ui.show_history = true;
        let json = serde_json::to_string(&cfg).expect("сериализация");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert_eq!(back.translate.engine, "lingva");
        assert_eq!(back.translate.source_lang, "en");
        assert_eq!(back.translate.target_lang, "ru");
        assert_eq!(back.hotkeys.snip_translate, "Alt+Q");
        assert!(back.ui.show_history);
    }

    /// Старый `config.json` (с полями захвата/превью/оверлея) читается без
    /// ошибок: неизвестные поля игнорируются, значения по умолчанию целы.
    #[test]
    fn old_config_with_capture_fields_still_loads() {
        let json = r#"{
            "config_revision": 2,
            "restore_token": "token",
            "stream_size": [1920, 1080],
            "region": {"x": 1, "y": 2, "w": 3, "h": 4},
            "scale": 1.25,
            "ui": {
                "always_on_top": false,
                "show_preview": true,
                "translation_mode": "auto",
                "auto_interval_ms": 500,
                "show_history_panel": true
            },
            "ocr": {"lang": "ru", "model": "ppocrv4"},
            "translate": {"engine": "google_free"}
        }"#;
        let cfg: Config = serde_json::from_str(json).expect("старый конфиг читается");
        assert!(!cfg.ui.always_on_top);
        assert_eq!(cfg.translate.engine, "google_free");
        assert_eq!(cfg.ocr.lang, "ru");
        // Новые поля берут значения по умолчанию.
        assert!(!cfg.ui.show_history);
        assert_eq!(cfg.config_revision, 2);
    }

    /// Оформление окна перевода (0.97.2): все новые поля сохраняются и
    /// читаются, а старый `config.json` без них загружается со значениями по
    /// умолчанию (`#[serde(default)]`), не теряя остальные настройки.
    #[test]
    fn result_window_style_defaults_and_roundtrip() {
        let cfg = Config::default();
        assert_eq!(cfg.ui.translation_window_font_size, 15.0);
        assert_eq!(cfg.ui.translation_window_font_family, "proportional");
        assert!(!cfg.ui.translation_window_bold);
        assert_eq!(cfg.ui.translation_window_text_color, [240, 240, 240, 255]);
        assert_eq!(
            cfg.ui.translation_window_classic_text_color,
            [0, 0, 0, 255]
        );
        assert_eq!(cfg.ui.translation_window_bg_color, [14, 14, 16, 255]);
        assert_eq!(cfg.ui.translation_window_padding, 8.0);
        // По умолчанию окно перевода всегда поверх остальных окон (0.97.2).
        assert!(cfg.ui.translation_window_on_top);

        let mut custom = Config::default();
        custom.ui.translation_window_font_size = 26.0;
        custom.ui.translation_window_font_family = "/usr/share/fonts/TTF/DejaVuSans.ttf".to_string();
        custom.ui.translation_window_bold = true;
        custom.ui.translation_window_text_color = [255, 235, 59, 255];
        custom.ui.translation_window_classic_text_color = [10, 36, 106, 255];
        custom.ui.translation_window_bg_color = [0, 0, 0, 200];
        custom.ui.translation_window_padding = 14.0;
        custom.ui.result_window_game_mode = true;
        let json = serde_json::to_string(&custom).expect("сериализация конфига");
        assert!(json.contains("\"translation_window_font_size\":26"), "json: {json}");
        assert!(json.contains("translation_window_font_family"), "json: {json}");
        assert!(json.contains("\"translation_window_bold\":true"), "json: {json}");
        assert!(json.contains("translation_window_classic_text_color"), "json: {json}");
        let back: Config = serde_json::from_str(&json).expect("десериализация конфига");
        assert_eq!(back.ui.translation_window_font_size, 26.0);
        assert_eq!(
            back.ui.translation_window_font_family,
            "/usr/share/fonts/TTF/DejaVuSans.ttf"
        );
        assert!(back.ui.translation_window_bold);
        assert_eq!(back.ui.translation_window_text_color, [255, 235, 59, 255]);
        assert_eq!(
            back.ui.translation_window_classic_text_color,
            [10, 36, 106, 255]
        );
        assert_eq!(back.ui.translation_window_bg_color, [0, 0, 0, 200]);
        assert_eq!(back.ui.translation_window_padding, 14.0);

        // Старый config.json без полей оформления: значения по умолчанию.
        let old = r#"{
            "config_revision": 5,
            "ui": { "translation_window_opacity": 0.75, "translation_window_on_top": false }
        }"#;
        let old: Config = serde_json::from_str(old).expect("старый конфиг читается");
        assert!((old.ui.translation_window_opacity - 0.75).abs() < 1e-6);
        assert!(!old.ui.translation_window_on_top);
        assert_eq!(old.ui.translation_window_font_size, 15.0);
        assert_eq!(old.ui.translation_window_font_family, "proportional");
        assert!(!old.ui.translation_window_bold);
        assert_eq!(old.ui.translation_window_text_color, [240, 240, 240, 255]);
        assert_eq!(old.ui.translation_window_classic_text_color, [0, 0, 0, 255]);
        assert_eq!(old.ui.translation_window_bg_color, [14, 14, 16, 255]);
        assert_eq!(old.ui.translation_window_padding, 8.0);
    }

    /// Размер шрифта (10–36 px) и отступы (2–24 px) окна перевода
    /// ограничиваются допустимым диапазоном (0.97.2).
    #[test]
    fn result_window_font_size_and_padding_are_clamped() {
        assert_eq!(RESULT_FONT_SIZE_RANGE, (10.0, 36.0));
        assert_eq!(RESULT_PADDING_RANGE, (2.0, 24.0));
        assert_eq!(clamp_result_font_size(1.0), 10.0);
        assert_eq!(clamp_result_font_size(200.0), 36.0);
        assert_eq!(clamp_result_font_size(f32::NAN), DEFAULT_RESULT_FONT_SIZE);
        assert_eq!(clamp_result_padding(-5.0), 2.0);
        assert_eq!(clamp_result_padding(100.0), 24.0);
        assert_eq!(clamp_result_padding(f32::INFINITY), DEFAULT_RESULT_PADDING);

        let mut cfg = Config::default();
        cfg.ui.translation_window_font_size = 4.0;
        cfg.ui.translation_window_padding = 99.0;
        assert_eq!(cfg.ui.result_font_size(), 10.0);
        assert_eq!(cfg.ui.result_padding(), 24.0);
        cfg.ui.translation_window_font_size = 22.0;
        cfg.ui.translation_window_padding = 12.0;
        assert_eq!(cfg.ui.result_font_size(), 22.0);
        assert_eq!(cfg.ui.result_padding(), 12.0);
    }


    /// Провайдер, выбранный в верхней панели, сохраняется в
    /// `translate.engine` и мгновенно подхватывается вторым процессом
    /// (демоном) по `mtime` файла конфигурации (версия 0.95.1).
    #[test]
    fn engine_choice_is_saved_and_picked_up_by_the_daemon() {
        let dir = std::env::temp_dir().join(format!(
            "mst-config-engine-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("каталог");
        let path = dir.join("config.json");

        // GUI-процесс: выбор провайдера в верхней панели.
        let gui = Store::at(path.clone(), Config::default());
        let initial = gui.snapshot().translate.engine;
        assert_eq!(initial, "google_free");
        gui.update(|c| c.translate.engine = "yandex_free".to_string())
            .expect("сохранение провайдера");
        assert_eq!(gui.snapshot().translate.engine, "yandex_free");

        // Демон: свой Store на том же файле видит новый провайдер.
        let daemon = Store::at(path.clone(), Config::default());
        assert_eq!(daemon.snapshot().translate.engine, "yandex_free");

        // Обратное направление: демон/другой процесс меняет движок —
        // GUI подхватывает изменение без перезапуска.
        std::thread::sleep(std::time::Duration::from_millis(10));
        let other = Store::at(path.clone(), Config::default());
        other
            .update(|c| c.translate.engine = "lingva".to_string())
            .expect("сохранение провайдера из другого процесса");
        assert_eq!(gui.snapshot().translate.engine, "lingva");

        // Файл на диске действительно содержит выбранный провайдер.
        let text = std::fs::read_to_string(&path).expect("чтение конфигурации");
        assert!(text.contains("\"engine\": \"lingva\""), "config: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Окно результата: геометрия, прозрачность и «поверх всех» сохраняются.
    #[test]
    fn translation_window_settings_roundtrip() {
        let mut cfg = Config::default();
        cfg.ui.translation_window = true;
        cfg.ui.translation_window_pos = Some((10.0, 20.0));
        cfg.ui.translation_window_size = Some((400.0, 300.0));
        cfg.ui.translation_window_opacity = 0.75;
        cfg.ui.translation_window_on_top = false;
        let json = serde_json::to_string(&cfg).expect("сериализация");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert!(back.ui.translation_window);
        assert_eq!(back.ui.translation_window_pos, Some((10.0, 20.0)));
        assert_eq!(back.ui.translation_window_size, Some((400.0, 300.0)));
        assert!((back.ui.translation_window_opacity - 0.75).abs() < 1e-6);
        assert!(!back.ui.translation_window_on_top);
    }

    /// Автоподстройка высоты окна перевода (0.97.4): по умолчанию включена,
    /// явное значение сохраняется, а старый конфиг без поля разбирается
    /// благодаря `#[serde(default = "default_true")]`.
    #[test]
    fn translation_window_auto_height_is_on_by_default_and_roundtrips() {
        let cfg = Config::default();
        assert!(
            cfg.ui.translation_window_auto_height,
            "автоподстройка высоты включена по умолчанию"
        );
        let json = serde_json::to_string(&cfg).expect("сериализация");
        assert!(
            json.contains("\"translation_window_auto_height\":true"),
            "json: {json}"
        );

        // Конфиг версии 0.97.3: поля ещё нет — автоподстройка включается.
        let mut value = serde_json::to_value(Config::default()).expect("config json");
        let ui = value
            .get_mut("ui")
            .and_then(|ui| ui.as_object_mut())
            .expect("раздел ui");
        assert!(ui.remove("translation_window_auto_height").is_some());
        let old: Config = serde_json::from_value(value).expect("старый конфиг");
        assert!(old.ui.translation_window_auto_height);

        // Явное выключение пользователем сохраняется.
        let mut off = Config::default();
        off.ui.translation_window_auto_height = false;
        let json = serde_json::to_string(&off).expect("сериализация");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert!(!back.ui.translation_window_auto_height);
    }

    /// Игровой режим окна результата (версия 0.95.2): новые поля сохраняются,
    /// а старый конфиг без них разбирается благодаря `#[serde(default)]` —
    /// классическое окно и **выключенный** сквозной клик (0.95.7).
    #[test]
    fn result_window_game_mode_defaults_and_roundtrip() {
        // По умолчанию — классический вид Win2000; сквозной клик выключен,
        // чтобы игровое окно сначала можно было перетащить («Закрепить» — вручную).
        let cfg = Config::default();
        assert!(!cfg.ui.result_window_game_mode);
        assert!(!cfg.ui.result_window_passthrough);

        // Конфиг версии ≤ 0.95.1: полей ещё нет — они берутся по умолчанию.
        let mut value = serde_json::to_value(Config::default()).expect("config json");
        let ui = value
            .get_mut("ui")
            .and_then(|ui| ui.as_object_mut())
            .expect("раздел ui");
        assert!(ui.remove("result_window_game_mode").is_some());
        assert!(ui.remove("result_window_passthrough").is_some());
        let old: Config = serde_json::from_value(value).expect("старый конфиг");
        assert!(!old.ui.result_window_game_mode);
        assert!(!old.ui.result_window_passthrough);

        // Игровой режим со сквозным кликом: значения доходят до файла и назад.
        let mut game = Config::default();
        game.ui.result_window_game_mode = true;
        game.ui.result_window_passthrough = true;
        game.ui.translation_window_opacity = 0.75;
        let json = serde_json::to_string(&game).expect("сериализация");
        assert!(json.contains("\"result_window_game_mode\":true"), "json: {json}");
        assert!(json.contains("\"result_window_passthrough\":true"), "json: {json}");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert!(back.ui.result_window_game_mode);
        assert!(back.ui.result_window_passthrough);
        assert!((back.ui.translation_window_opacity - 0.75).abs() < 1e-6);
    }

    /// Миграция ревизии 4 (0.95.7): старый включённый сквозной клик
    /// сбрасывается — окно сначала перетаскивают, затем закрепляют вручную.
    #[test]
    fn old_config_gets_manual_passthrough() {
        let mut cfg = Config::default();
        cfg.config_revision = 3;
        cfg.ui.result_window_game_mode = true;
        cfg.ui.result_window_passthrough = true;
        assert!(migrate(&mut cfg));
        assert!(!cfg.ui.result_window_passthrough, "сквозной клик должен выключиться");
        assert_eq!(cfg.config_revision, CONFIG_REVISION);
        // Повторная миграция ручной выбор пользователя не трогает.
        cfg.ui.result_window_passthrough = true;
        assert!(!migrate(&mut cfg));
        assert!(cfg.ui.result_window_passthrough);
    }
}


#[cfg(test)]
mod tests_languages {
    use super::*;

    /// «Авто» остаётся «авто» независимо от языка OCR, а по умолчанию пара
    /// перевода — английский → русский (0.97).
    #[test]
    fn effective_source_keeps_auto_regardless_of_ocr_language() {
        let default = Config::default();
        assert_eq!(effective_source(&default), "en");
        assert_eq!(default.translate.target_lang, "ru");

        let mut cfg = Config::default();
        cfg.ocr.lang = "ru".to_string();
        cfg.translate.source_lang = "auto".to_string();
        assert_eq!(effective_source(&cfg), "auto");
        cfg.translate.source_lang = "en".to_string();
        assert_eq!(effective_source(&cfg), "en");
    }

    /// 0.97: MST по умолчанию переводит с английского на русский без шага
    /// автоопределения и читает экран английской моделью PP-OCRv4.
    #[test]
    fn defaults_translate_english_to_russian() {
        let cfg = Config::default();
        assert_eq!(cfg.translate.source_lang, "en");
        assert_eq!(cfg.translate.target_lang, "ru");
        assert_eq!(cfg.ocr.lang, "en");
        assert_eq!(cfg.ocr.model, "ppocrv4");
    }

    /// Профили моделей OCR: быстрый PP-OCRv4 Mobile и точный PP-OCRv4 Server;
    /// подписи выпадающего списка и разбор неизвестного имени.
    #[test]
    fn ocr_profiles_offer_fast_and_server_models() {
        assert_eq!(OCR_MODELS.len(), 2);
        assert_eq!(OCR_MODELS[0].0, "ppocrv4");
        assert_eq!(OCR_MODELS[1].0, crate::ocr::models::SERVER_PROFILE);
        assert!(OCR_MODELS[0].1.contains("Mobile"));
        assert!(OCR_MODELS[1].1.contains("Server"));
        assert_eq!(ocr_model_label("ppocrv4"), "PP-OCRv4 Mobile (быстрый)");
        assert_eq!(
            ocr_model_label(" PPOCRv4-SERVER "),
            "PP-OCRv4 Server (точная модель)"
        );
        assert_eq!(ocr_model_label(""), "PP-OCRv4 Mobile (быстрый)");
        // Локальный профиль-каталог показывается как есть.
        assert_eq!(ocr_model_label("my-models"), "my-models");
    }

    /// Совпадение языков определяется с нормализацией кодов и игнором «auto».
    #[test]
    fn same_language_normalizes_codes_and_ignores_auto() {
        assert!(same_language("ru", "RU"));
        assert!(same_language("zh-CN", "zh"));
        assert!(!same_language("auto", "ru"));
        assert!(!same_language("en", "ru"));
    }

    /// Потоки ONNX по умолчанию — «авто» (0) и сохраняются в конфиге.
    #[test]
    fn ocr_threads_roundtrip_and_default_to_auto() {
        let mut cfg = Config::default();
        assert_eq!(cfg.ocr.intra_threads, 0);
        cfg.ocr.intra_threads = 3;
        let json = serde_json::to_string(&cfg).expect("сериализация");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert_eq!(back.ocr.intra_threads, 3);
    }

    /// Таблицы языков непустые, без дублей; по умолчанию распознаётся
    /// английский текст (PP-OCRv4), а переводится он на русский (0.97).
    #[test]
    fn language_tables_are_usable_in_menu_order() {
        assert!(OCR_LANGS.len() >= 5);
        assert!(TRANSLATE_LANGS.len() >= 5);
        let mut ids: Vec<&str> = OCR_LANGS.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), OCR_LANGS.len());
        assert_eq!(OcrConfig::default().lang, "en");
        assert_eq!(Config::default().ocr.lang, "en");
        assert!(OCR_LANGS.iter().any(|(id, _)| *id == "en"));
        assert!(OCR_LANGS.iter().any(|(id, _)| *id == "ru"));
    }

    /// Миграция ревизии 5 (0.97): старый конфиг один раз получает приоритетную
    /// пару EN → RU и английский OCR; повторная миграция ручной выбор не трогает.
    #[test]
    fn old_config_gets_english_to_russian_translation() {
        let mut cfg = Config::default();
        cfg.config_revision = 1;
        cfg.ocr.lang = "ru".to_string();
        cfg.translate.source_lang = "auto".to_string();
        cfg.translate.target_lang = "de".to_string();
        assert!(migrate(&mut cfg));
        assert_eq!(
            cfg.translate.source_lang, "en",
            "источник перевода должен стать английским"
        );
        assert_eq!(
            cfg.translate.target_lang, "ru",
            "цель перевода должна стать русской"
        );
        assert_eq!(cfg.ocr.lang, "en", "язык OCR должен стать английским");
        assert_eq!(cfg.config_revision, CONFIG_REVISION);

        // Повторная миграция ручной выбор пользователя не трогает.
        cfg.translate.source_lang = "auto".to_string();
        cfg.translate.target_lang = "de".to_string();
        cfg.ocr.lang = "ru".to_string();
        assert!(!migrate(&mut cfg));
        assert_eq!(cfg.translate.source_lang, "auto");
        assert_eq!(cfg.translate.target_lang, "de");
        assert_eq!(cfg.ocr.lang, "ru");
    }

    /// Конфиг 0.96.1 (ревизия 4) после обновления получает пару EN → RU и
    /// английский OCR, но ручной выбор сквозного клика и предобработки не
    /// перезаписывается.
    #[test]
    fn revision_4_config_gets_en_ru_translation() {
        let mut cfg = Config::default();
        cfg.config_revision = 4;
        cfg.ocr.lang = "ru".to_string();
        cfg.translate.source_lang = "auto".to_string();
        cfg.translate.target_lang = "uk".to_string();
        cfg.ui.result_window_passthrough = true;
        cfg.ocr.game_preprocess = false;
        assert!(migrate(&mut cfg));
        assert_eq!(cfg.translate.source_lang, "en");
        assert_eq!(cfg.translate.target_lang, "ru");
        assert_eq!(cfg.ocr.lang, "en");
        assert!(cfg.ui.result_window_passthrough, "сквозной клик не трогаем");
        assert!(!cfg.ocr.game_preprocess, "предобработку не трогаем");
        assert_eq!(cfg.config_revision, CONFIG_REVISION);
    }

    /// Миграция ревизии 3: игровая предобработка (2× + автоинверсия + Оцу)
    /// включается автоматически — простой пайплайн 0.93 основной.
    #[test]
    fn old_config_gets_game_preprocess_enabled() {
        let mut cfg = Config::default();
        cfg.config_revision = 2;
        cfg.ocr.game_preprocess = false;
        assert!(migrate(&mut cfg));
        assert!(cfg.ocr.game_preprocess, "предобработка должна включиться");
        assert_eq!(cfg.config_revision, CONFIG_REVISION);
        // Повторная миграция ничего не меняет (выбор пользователя уважается).
        cfg.ocr.game_preprocess = false;
        assert!(!migrate(&mut cfg));
        assert!(!cfg.ocr.game_preprocess);
    }

    /// Lingva и MyMemory: значения по умолчанию и сохранение в конфиге.
    #[test]
    fn lingva_and_mymemory_settings_default_and_roundtrip() {
        let mut cfg = Config::default();
        // По умолчанию зеркало Lingva не задано — используется публичный адрес.
        assert!(cfg.translate.lingva_url.is_empty());
        assert!(cfg.translate.mymemory_email.is_empty());
        cfg.translate.mymemory_email = "user@example.com".to_string();
        cfg.translate.lingva_url = "https://mirror.example".to_string();
        let json = serde_json::to_string(&cfg).expect("сериализация");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert_eq!(back.translate.mymemory_email, "user@example.com");
        assert_eq!(back.translate.lingva_url, "https://mirror.example");
    }

    /// Старый конфиг без блока горячих клавиш получает значения по умолчанию.
    #[test]
    fn old_config_without_hotkeys_uses_defaults() {
        let json = r#"{"config_revision":2,"translate":{"engine":"google_free"}}"#;
        let cfg: Config = serde_json::from_str(json).expect("конфиг читается");
        assert_eq!(
            cfg.hotkeys.snip_translate,
            HotkeysConfig::default().snip_translate
        );
    }

    /// Горячие клавиши: сериализация и разбор комбинаций.
    #[test]
    fn hotkeys_roundtrip_and_parse() {
        let mut cfg = Config::default();
        cfg.hotkeys.snip_translate = "Ctrl+Shift+X".to_string();
        let json = serde_json::to_string(&cfg).expect("сериализация");
        let back: Config = serde_json::from_str(&json).expect("десериализация");
        assert_eq!(back.hotkeys.snip_translate, "Ctrl+Shift+X");

        let binding = parse_hotkey("Ctrl+Alt+F1").expect("комбинация");
        assert!(binding.ctrl && binding.alt && !binding.shift);
        assert_eq!(binding.key, "F1");
        assert!(parse_hotkey("").is_none());
        assert!(parse_hotkey("Ctrl+").is_none());
    }
}

