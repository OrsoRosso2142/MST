//! Самостоятельное окно результата перевода «MST — перевод».
//!
//! Окно живёт **отдельным процессом** (`--result-popup`), который демон
//! запускает сразу после готового перевода области. У процесса собственный
//! цикл перерисовки и соединение с Wayland: поэтому окно выходит поверх всех
//! окон (в том числе игр), а демон без GUI-поверхности может попросить его
//! скопировать перевод в буфер обмена.
//!
//! Два режима оформления (`ui.result_window_game_mode`):
//! * **классический** — окно Windows 2000: синий заголовок `_`/`□`/`×`,
//!   толстая 3D-рамка, нижняя панель «Копировать | - 100% +»;
//! * **игровой** — минималистичный полупрозрачный HUD без заголовка и нижней
//!   панели, с тонким контуром 1 px и **сквозным кликом** мыши
//!   (`ui.result_window_passthrough`): клики уходят прямо в игру. Сквозной клик
//!   включается **только вручную** (0.95.7): кнопкой «Закрепить» на козырьке,
//!   кнопкой «Сквозной клик» в главном окне, галочкой в настройках или пунктом
//!   трея — без `Space` и автотаймеров. Без сквозного клика окно можно тащить
//!   сколь угодно долго, растягивать за края, сворачивать кнопкой `_`,
//!   разворачивать на весь экран кнопкой `□` и закрывать компактной кнопкой `×`.
//!
//! Текст перевода, исходный OCR-текст, прозрачность и настройки приходят из
//! состояния демона (`$XDG_RUNTIME_DIR/mst-state.json`, см.
//! [`crate::daemon_state`]) и `~/.config/mst/config.json`
//! (`ui.translation_window*`). Закрытие окна завершает только этот процесс.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, StrokeKind, pos2, vec2};

use crate::config::{Config, Store};
use crate::daemon_state::{self, ClientRole};
use crate::shared::{Command, Shared};
use crate::theme;

/// Флаг CLI: открыть только компактное окно результата перевода.
pub const POPUP_FLAG: &str = crate::cli::RESULT_POPUP_FLAG;
/// Размер окна по умолчанию (точки).
///
/// Версия 0.97.4: 480×320 вместо 380×240 — стандартное окно сразу вмещает
/// крупные многострочные абзацы игровых диалогов.
pub const DEFAULT_SIZE: (f32, f32) = (480.0, 320.0);
/// Минимальный размер окна (точки).
///
/// В версии 0.64 сверху — синий заголовок Win2000 с тремя кнопками `_`, `□`,
/// `×`, снизу панель `Копировать | - 100% +`, между ними — поле перевода.
pub const MIN_SIZE: (f32, f32) = (240.0, 130.0);
/// Высота синей верхней полоски с кнопками `_`, `□` и `×` (точки).
pub const TOP_STRIP_HEIGHT: f32 = 22.0;
/// Сторона кнопок заголовка (`_`, `□`, `×`), точки.
pub const WINDOW_BUTTON_SIZE: f32 = theme::TITLE_BUTTON_SIZE;
/// Шаг изменения прозрачности кнопками `-` / `+`.
pub const OPACITY_STEP: f32 = 0.05;
/// Допустимый диапазон прозрачности окна перевода.
pub const OPACITY_RANGE: (f32, f32) = (0.2, 1.0);
/// Заголовок окна.
pub const TITLE: &str = "MST — перевод";
/// Прозрачность игрового HUD по умолчанию (80 %).
pub const GAME_MODE_DEFAULT_OPACITY: f32 = 0.8;
/// Тонкий контур игрового HUD (1 px, полупрозрачный серый).
pub const GAME_BORDER_RGBA: (u8, u8, u8, u8) = (180, 180, 180, 120);

/// Цвет тонкого контура игрового HUD (1 px).
pub fn game_border() -> Color32 {
    let (r, g, b, a) = GAME_BORDER_RGBA;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}
/// Подсказка в игровом HUD, когда сквозной клик отключён (0.95.7).
///
/// Клавиши `Space` больше нет: сквозной клик включается только кнопкой.
pub const GAME_HINT: &str = "Нажмите «Закрепить» в козырьке для сквозного клика";
/// Подпись кнопки на козырьке, включающей сквозной клик (только вручную).
pub const HUD_PIN_LABEL: &str = "Закрепить";
/// Подсказка кнопки «Закрепить» на козырьке игрового HUD.
pub const HUD_PIN_TOOLTIP: &str =
    "Включить сквозной клик: клики и движения мыши снова проходят в игру";
/// Подсказка кнопки «□» на козырьке игрового HUD (версия 0.95.7).
pub const HUD_MAXIMIZE_TOOLTIP: &str =
    "Развернуть окно перевода на весь экран / восстановить размер";
/// Подсказка кнопки «_» на козырьке игрового HUD (версия 0.96.1).
pub const HUD_MINIMIZE_TOOLTIP: &str = "Свернуть окно перевода";
/// Подсказка кнопки «×» на козырьке игрового HUD.
pub const HUD_CLOSE_TOOLTIP: &str = "Скрыть окно перевода (программа продолжит работу)";
/// Цвет текста игрового HUD.
pub const GAME_TEXT: Color32 = Color32::from_rgb(240, 240, 240);
/// Высота козырька (drag handle) игрового HUD (18–20 px, версия 0.95.4).
pub const HUD_HANDLE_HEIGHT: f32 = 19.0;
/// Подпись на козырьке: объясняет, что окно тащат именно за него.
pub const HUD_HANDLE_LABEL: &str = "Тяните за козырёк";
/// Яркая рамка режима перемещения (2 px, версия 0.95.4).
pub const HUD_MOVE_FRAME_RGBA: (u8, u8, u8, u8) = (255, 176, 0, 255);
/// Заглушка окна, пока перевода ещё нет.
pub const RESULT_PLACEHOLDER: &str = "Ожидание перевода…";
/// Максимальная безопасная высота окна перевода при автоподстройке (0.97.4).
///
/// Окно не растягивается выше, чтобы не уйти за нижний край экрана: длинный
/// текст листается полосой прокрутки (в классическом режиме и в игровом HUD без
/// сквозного клика).
pub const MAX_AUTO_HEIGHT: f32 = 680.0;
/// Доля высоты монитора, выше которой окно перевода не растягивается (0.97.4).
pub const MAX_AUTO_HEIGHT_MONITOR_SHARE: f32 = 0.75;
/// Порог (точки), ниже которого высота окна не меняется (0.97.4).
///
/// Меньшие расхождения — погрешность раскладки egui, из-за которой окно
/// дёргалось бы на каждом кадре.
pub const AUTO_HEIGHT_EPSILON: f32 = 4.0;
/// Высота нижней панели классического окна (`Копировать | - 100% +`) с учётом
/// отступов панели (0.97.4).
pub const CLASSIC_BOTTOM_PANEL_HEIGHT: f32 = 30.0;
/// Высота вдавленного поля перевода классического окна: отступ 4 px с каждой
/// стороны и фаска 1 px (0.97.4).
pub const CLASSIC_FIELD_INSET: f32 = 10.0;
/// Резерв под козырьком игрового HUD для подсказки «Нажмите «Закрепить»…».
pub const HUD_HINT_RESERVE: f32 = 12.0;

/// Высота синей полоски заголовка классического окна (0.97.4).
pub fn classic_strip_height() -> f32 {
    TOP_STRIP_HEIGHT.max(WINDOW_BUTTON_SIZE + 6.0)
}

/// Максимальная безопасная высота окна перевода (0.97.4).
///
/// `monitor_height` — высота монитора в точках (`ViewportInfo::monitor_size`);
/// `None` (композитор ещё не сообщил размер) — предел [`MAX_AUTO_HEIGHT`].
/// Окно никогда не поднимается выше 75 % высоты экрана и не опускается ниже
/// [`MIN_SIZE`], поэтому оно не уходит за нижний край и не становится уже
/// минимального размера.
pub fn max_auto_height(monitor_height: Option<f32>) -> f32 {
    match monitor_height {
        Some(height) if height.is_finite() && height > 0.0 => (height
            * MAX_AUTO_HEIGHT_MONITOR_SHARE)
            .min(MAX_AUTO_HEIGHT)
            .max(MIN_SIZE.1),
        _ => MAX_AUTO_HEIGHT,
    }
}

/// Высота «обвязки» окна перевода вокруг текста (0.97.4).
///
/// Игровой HUD: полоса козырька [`HUD_HANDLE_HEIGHT`] сверху и отступы текста
/// (`padding`) сверху и снизу. Классическое окно: синий заголовок (отступ 8 px +
/// полоска), нижняя панель с кнопками и вдавленное поле перевода.
pub fn window_chrome_height(game_mode: bool, padding: f32) -> f32 {
    if game_mode {
        HUD_HANDLE_HEIGHT + HUD_HINT_RESERVE + 2.0 * padding
    } else {
        8.0 + classic_strip_height() + CLASSIC_BOTTOM_PANEL_HEIGHT + CLASSIC_FIELD_INSET
            + 2.0 * padding
    }
}

/// Ширина, по которой переносится текст перевода (0.97.4).
///
/// Из ширины вьюпорта вычитаются отступы текста и внутренние рамки поля
/// (в классическом окне — 4 px отступа и фаска вдавленного поля), а в игровом
/// HUD — резерв под полосу прокрутки, которая появляется без сквозного клика.
pub fn result_text_wrap_width(game_mode: bool, inner_width: f32, padding: f32) -> f32 {
    let width = inner_width.max(MIN_SIZE.0) - 2.0 * padding;
    let inset = if game_mode {
        theme::SCROLLBAR_WIDTH * 0.5
    } else {
        2.0 * (4.0 + 1.0)
    };
    (width - inset).max(1.0)
}

/// Высота текста перевода при переносе по ширине `wrap_width` (0.97.4).
///
/// Раскладка выполняется тем же шрифтом, размером и цветом, что и отрисовка
/// ([`ResultTextStyle`]), поэтому число строк совпадает с тем, что видит
/// пользователь. Пустой текст высоты не требует.
pub fn wrapped_text_height(
    ctx: &egui::Context,
    text: &str,
    style: &ResultTextStyle,
    wrap_width: f32,
) -> f32 {
    if text.trim().is_empty() {
        return 0.0;
    }
    ctx.fonts_mut(|fonts| {
        fonts
            .layout(
                text.to_owned(),
                style.font.clone(),
                style.color,
                wrap_width.max(1.0),
            )
            .size()
            .y
    })
}

/// Требуемая высота окна перевода под текст (0.97.4).
///
/// Складывает высоту текста с обвязкой окна и ограничивает результат снизу
/// `min_height` ([`MIN_SIZE.1`]) и сверху `max_height`
/// ([`max_auto_height`]): короткий перевод не оставляет пустого места, длинный
/// не выходит за пределы экрана.
pub fn auto_window_height(text_height: f32, chrome: f32, min_height: f32, max_height: f32) -> f32 {
    let min_height = min_height.max(0.0);
    let max_height = max_height.max(min_height);
    (text_height.max(0.0) + chrome.max(0.0)).clamp(min_height, max_height)
}

/// Цвет яркой рамки режима перемещения (2 px).
pub fn hud_move_frame() -> Color32 {
    let (r, g, b, a) = HUD_MOVE_FRAME_RGBA;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Ограничить прозрачность допустимым диапазоном.
pub fn clamp_opacity(value: f32) -> f32 {
    value.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1)
}

/// Варианты выбора шрифта окна перевода в настройках (0.97.2).
pub const RESULT_FONT_OPTIONS: [(&str, &str); 2] = [
    ("proportional", "Wine Tahoma (интерфейс)"),
    ("monospace", "Моноширинный (Monospace)"),
];

/// Имя семьи шрифтов для пользовательского `.ttf`/`.otf`-файла (0.97.2).
pub const RESULT_CUSTOM_FAMILY: &str = "MST-Result";

/// Быстрые пресеты цвета текста окна перевода (0.97.2).
pub const RESULT_TEXT_PRESETS: [(&str, [u8; 4]); 5] = [
    ("Белый", [240, 240, 240, 255]),
    ("Жёлтый (субтитры)", [255, 235, 59, 255]),
    ("Зелёный", [120, 230, 120, 255]),
    ("Голубой", [130, 220, 255, 255]),
    ("Чёрный", [0, 0, 0, 255]),
];

/// Быстрые пресеты цвета подложки игрового HUD (0.97.2).
pub const RESULT_BG_PRESETS: [(&str, [u8; 4]); 3] = [
    ("Тёмный графит", [14, 14, 16, 255]),
    ("Чёрный", [0, 0, 0, 255]),
    ("Тёмно-синий Win2000", [10, 36, 106, 255]),
];

/// Пример текста для живого предпросмотра оформления (0.97.2).
pub const RESULT_PREVIEW_SAMPLE: &str =
    "Пример перевода: The quick brown fox jumps over the lazy dog → «Быстрая \
     коричневая лиса прыгает через ленивую собаку»";

/// Цвет из конфигурации (`[r, g, b, a]`) в [`Color32`].
pub fn rgba_to_color(rgba: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3])
}

/// Похоже ли значение настройки на путь к файлу шрифта (`.ttf`/`.otf`).
pub fn is_font_file(family: &str) -> bool {
    std::path::Path::new(family.trim())
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf"))
}

/// Семейство шрифта текста перевода по настройке
/// `ui.translation_window_font_family` (0.97.2).
///
/// `"monospace"` — моноширинный шрифт; путь к существующему `.ttf`/`.otf` —
/// семья [`RESULT_CUSTOM_FAMILY`] (файл регистрируется в
/// [`ensure_result_font`]); всё остальное, в том числе пустое значение и
/// несуществующий файл, — Wine Tahoma интерфейса.
pub fn result_font_family(family: &str) -> egui::FontFamily {
    let name = family.trim();
    if name.eq_ignore_ascii_case("monospace") {
        return egui::FontFamily::Monospace;
    }
    if is_font_file(name) && std::path::Path::new(name).is_file() {
        return egui::FontFamily::Name(RESULT_CUSTOM_FAMILY.into());
    }
    egui::FontFamily::Proportional
}

/// Зарегистрировать пользовательский шрифт окна перевода в egui (0.97.2).
///
/// Файл читается с диска один раз: путь запоминается в `ctx.data`, а при смене
/// файла шрифт регистрируется заново под именем с хешем пути. Ошибка чтения
/// только логируется — окно продолжает рисоваться шрифтом интерфейса.
pub fn ensure_result_font(ctx: &egui::Context, family: &str) {
    let name = family.trim();
    if !is_font_file(name) {
        return;
    }
    let key = egui::Id::new("mst-result-font-path");
    if ctx.data(|d| d.get_temp::<String>(key)).as_deref() == Some(name) {
        return;
    }
    let bytes = match std::fs::read(name) {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::warn!(path = name, "шрифт окна перевода не прочитан: {e}");
            return;
        }
    };
    // Имя шрифта содержит хеш пути: смена файла регистрирует новый шрифт, а
    // повторный кадр с тем же путём ничего не перезагружает.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(name, &mut hasher);
    let font_name = format!("mst-result-{:x}", std::hash::Hasher::finish(&hasher));
    ctx.add_font(egui::epaint::text::FontInsert::new(
        &font_name,
        egui::FontData::from_owned(bytes),
        vec![egui::epaint::text::InsertFontFamily {
            family: egui::FontFamily::Name(RESULT_CUSTOM_FAMILY.into()),
            priority: egui::epaint::text::FontPriority::Highest,
        }],
    ));
    ctx.data_mut(|d| d.insert_temp(key, name.to_owned()));
    tracing::info!(path = name, "шрифт окна перевода загружен");
}

/// Зарегистрирована ли уже семья [`RESULT_CUSTOM_FAMILY`] в этом контексте.
///
/// Нужно, чтобы не отдать egui неизвестную семью шрифтов: `Fonts` паникует,
/// если семья не привязана ни к одному шрифту. Поэтому кадр, в котором
/// пользовательский `.ttf` только поставлен в очередь загрузки, рисуется
/// шрифтом интерфейса.
pub fn result_custom_font_ready(ctx: &egui::Context) -> bool {
    ctx.fonts(|fonts| {
        fonts
            .definitions()
            .families
            .contains_key(&egui::FontFamily::Name(RESULT_CUSTOM_FAMILY.into()))
    })
}

/// Семейство шрифта текста перевода с учётом фактически загруженных шрифтов.
pub fn result_font_family_ready(ctx: &egui::Context, family: &str) -> egui::FontFamily {
    let family = result_font_family(family);
    if matches!(family, egui::FontFamily::Name(_)) && !result_custom_font_ready(ctx) {
        return egui::FontFamily::Proportional;
    }
    family
}

/// Оформление текста перевода, собранное из настроек (0.97.2).
#[derive(Clone, Debug, PartialEq)]
pub struct ResultTextStyle {
    /// Шрифт: размер `translation_window_font_size` и выбранная семья.
    pub font: FontId,
    /// Цвет текста: `translation_window_text_color` для игрового HUD,
    /// `translation_window_classic_text_color` для окна Windows 2000.
    pub color: Color32,
    /// Жирное начертание: вторая отрисовка со сдвигом 0.6 px.
    pub bold: bool,
    /// Внутренний отступ текста от краёв окна.
    pub padding: f32,
}

/// Собрать оформление текста окна перевода из конфигурации (0.97.2).
///
/// `game_mode = true` — игровой HUD (светлый текст по умолчанию), `false` —
/// классическое белое окно Win2000 (чёрный текст по умолчанию). Пользовательский
/// шрифт (`.ttf`/`.otf`) регистрируется здесь же; пока egui не применил его,
/// используется шрифт интерфейса — паники на неизвестной семье не будет.
pub fn result_text_style(
    ctx: &egui::Context,
    cfg: &crate::config::UiConfig,
    game_mode: bool,
) -> ResultTextStyle {
    let rgba = if game_mode {
        cfg.translation_window_text_color
    } else {
        cfg.translation_window_classic_text_color
    };
    ensure_result_font(ctx, &cfg.translation_window_font_family);
    ResultTextStyle {
        font: FontId::new(
            cfg.result_font_size(),
            result_font_family_ready(ctx, &cfg.translation_window_font_family),
        ),
        color: rgba_to_color(rgba),
        bold: cfg.translation_window_bold,
        padding: cfg.result_padding(),
    }
}

/// Нарисовать текст перевода с переносом по ширине и (при необходимости)
/// жирным начертанием — двойной отрисовкой со сдвигом 0.6 px (0.97.2).
pub fn paint_result_text(ui: &mut egui::Ui, text: &str, style: &ResultTextStyle) -> egui::Rect {
    let wrap = ui.available_width().max(1.0);
    let galley = ui
        .painter()
        .layout(text.to_owned(), style.font.clone(), style.color, wrap);
    let size = galley.size().max(vec2(1.0, 1.0));
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.galley(rect.min, galley.clone(), style.color);
    if style.bold {
        painter.galley(rect.min + vec2(0.6, 0.0), galley, style.color);
    }
    rect
}

/// Нарисовать текст перевода внутри заданного прямоугольника — используется
/// живым предпросмотром в настройках (0.97.2).
pub fn paint_result_text_in(
    painter: &egui::Painter,
    rect: egui::Rect,
    text: &str,
    style: &ResultTextStyle,
) {
    let galley = painter.layout(
        text.to_owned(),
        style.font.clone(),
        style.color,
        rect.width().max(1.0),
    );
    painter.galley(rect.min, galley.clone(), style.color);
    if style.bold {
        painter.galley(rect.min + vec2(0.6, 0.0), galley, style.color);
    }
}

/// Уровень окна перевода по настройке `ui.translation_window_on_top` (0.97.2).
pub fn window_level(on_top: bool) -> egui::WindowLevel {
    if on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    }
}

/// Нужно ли отправить `ViewportCommand::WindowLevel` в этом кадре (0.97.2).
///
/// Уровень подтверждается:
/// * при первом кадре и любом изменении настройки (`on_top != applied`) — в том
///   числе когда пользователь выключил «держать поверх всех окон»;
/// * при получении фокуса и переключении режима «игровой / классический»
///   (`focus`, `mode_changed`), но только если окно должно быть сверху: KWin
///   иногда снимает уровень после показа окна или смены режима.
pub fn should_apply_window_level(
    on_top: bool,
    applied: bool,
    focus: bool,
    mode_changed: bool,
) -> bool {
    if on_top != applied {
        return true;
    }
    on_top && (focus || mode_changed)
}

/// Команды, которые будят окно перевода при новом тексте (версия 0.97.3).
///
/// `Minimized(false)` возвращает свёрнутое окно на экран, `Focus` поднимает его
/// поверх остальных окон на X11/XWayland. На Wayland композитор (KWin) не даёт
/// давно открытому фоновому окну токен активации и `Focus` игнорирует — там
/// демон пересоздаёт процесс окна при каждом новом переводе области
/// (см. [`crate::daemon::should_recreate_result_popup`]).
pub fn wake_commands(new_translation: bool, focus_requested: bool) -> Vec<egui::ViewportCommand> {
    let mut commands = Vec::new();
    if new_translation {
        // Свёрнутое окно с новым переводом снова показывается.
        commands.push(egui::ViewportCommand::Minimized(false));
    }
    if new_translation || focus_requested {
        commands.push(egui::ViewportCommand::Focus);
    }
    commands
}

/// Работаем ли под Wayland (в том числе XWayland-клиенты Wayland-сессии).
///
/// На Wayland клиент не может ни узнать координаты своего окна, ни задать их,
/// поэтому позиция окна перевода там не восстанавливается и не сохраняется
///.
pub fn is_wayland() -> bool {
    is_wayland_env(
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
    )
}

/// Тестируемая часть [`is_wayland`]: признак `WAYLAND_DISPLAY` и тип сессии.
pub fn is_wayland_env(wayland_display: bool, session_type: Option<&str>) -> bool {
    wayland_display || matches!(session_type, Some(t) if t.eq_ignore_ascii_case("wayland"))
}

/// Стоит ли сохранять позицию окна в конфиг.
///
/// Возвращает `Some(pos)`, если позицию нужно записать: только на X11 и только
/// когда окно действительно сообщило координаты (на Wayland `outer_rect`
/// отсутствует, да и протокол не позволяет клиенту задавать позицию).
pub fn position_to_persist(
    wayland: bool,
    outer_pos: Option<(f32, f32)>,
) -> Option<(f32, f32)> {
    if wayland {
        return None;
    }
    outer_pos
}

/// Следует ли включить сквозной клик по нажатию кнопки «Закрепить» (0.95.7).
///
/// Сквозной клик меняется **только явными действиями пользователя** (кнопка
/// «Закрепить» на козырьке, кнопка/галочка «Сквозной клик», пункт трея или
/// команда IPC). Перетаскивание козырька, отпускание кнопки мыши и бездействие
/// флаг не трогают: пока пользователь сам не нажал «Закрепить», окно остаётся
/// подвижным сколь угодно долго. Поэтому в сигнатуре нет ни таймера, ни
/// `drag_stopped` — сбросить режим автоматически нечем.
pub fn passthrough_on_pin_click(passthrough: bool, pin_clicked: bool) -> bool {
    passthrough || pin_clicked
}

/// Прямоугольник козырька: полоса по всей ширине окна сверху (0.95.4).
///
/// Козырёк рисуется поверх содержимого (а не панелью egui): после
/// `CentralPanel` панель получила бы уже израсходованную область и нулевой
/// размер.
pub fn handle_rect(outer: Rect) -> Rect {
    Rect::from_min_size(outer.min, vec2(outer.width(), HUD_HANDLE_HEIGHT))
}

/// Прямоугольники кнопок на козырьке слева направо (0.96.1):
/// `(Закрепить, _ — свернуть, □ — развернуть/восстановить, × — закрыть)`.
///
/// Все четыре кнопки помещаются в полоску высотой [`HUD_HANDLE_HEIGHT`] и идут
/// с зазором 4 px, поэтому не перекрываются и не заезжают на подпись козырька.
pub fn handle_buttons(handle: Rect) -> (Rect, Rect, Rect, Rect) {
    let button_size = HUD_HANDLE_HEIGHT - 5.0;
    let top = handle.top() + 2.5;
    let bottom = handle.bottom() - 2.5;
    let close = Rect::from_center_size(
        pos2(handle.right() - 3.0 - button_size * 0.5, handle.center().y),
        vec2(button_size, button_size),
    );
    // Квадратная кнопка, прижатая правым краем к `right`.
    let square = |right: f32| {
        Rect::from_min_max(pos2(right - button_size, top), pos2(right, bottom))
    };
    let maximize = square(close.left() - 4.0);
    // «_» (Свернуть) — слева от «□», между «Закрепить» и разворачиванием.
    let minimize = square(maximize.left() - 4.0);
    let pin_width = 62.0;
    let pin = Rect::from_min_max(
        pos2(minimize.left() - 4.0 - pin_width, top),
        pos2(minimize.left() - 4.0, bottom),
    );
    (pin, minimize, maximize, close)
}

/// Прямоугольники кнопок «Свернуть» (`_`), «На весь экран» (`□`) и «Закрыть»
/// (`×`) в синем заголовке. Геометрия общая с главным окном
/// ([`theme::window_title_buttons`], версия 0.64).
pub fn title_buttons(area: Rect) -> (Rect, Rect, Rect) {
    theme::window_title_buttons(area)
}

/// Открыть самостоятельное окно результата перевода (`--result-popup`).
pub fn run_popup() -> anyhow::Result<()> {
    let store = Arc::new(Store::load());
    let cfg = store.snapshot();
    let shared = Shared::new();
    // Перевод, OCR-текст и просьба о копировании — из состояния демона.
    daemon_state::spawn_client(shared.clone(), ClientRole::ResultPopup);
    tracing::info!(
        version = crate::app::VERSION_LABEL,
        "окно результата «MST — перевод» открыто"
    );

    let (width, height) = cfg.ui.translation_window_size.unwrap_or(DEFAULT_SIZE);
    // Сквозной клик применяется сразу при создании окна, но включается только
    // вручную (0.95.7): по умолчанию игровое окно подвижное, с козырьком.
    let game = cfg.ui.result_window_game_mode;
    let passthrough = game && cfg.ui.result_window_passthrough;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_app_id(crate::icon::APP_ID)
        .with_decorations(false)
        .with_resizable(true)
        .with_transparent(true)
        .with_mouse_passthrough(passthrough)
        .with_inner_size([width.max(MIN_SIZE.0), height.max(MIN_SIZE.1)])
        .with_min_inner_size([MIN_SIZE.0, MIN_SIZE.1])
        .with_window_level(if cfg.ui.translation_window_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        })
        .with_icon(crate::icon::shared());
    if let Some((x, y)) = cfg.ui.translation_window_pos
        && !is_wayland()
    {
        // Позиция восстанавливается только на X11/XWayland: на Wayland клиент
        // не может задать координаты окна.
        viewport = viewport.with_position(egui::pos2(x, y));
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let app = ResultWindowApp {
        shared: shared.clone(),
        store: store.clone(),
        passthrough,
        // Первый кадр всегда подтверждает уровень окна (0.97.2).
        on_top: false,
        game_mode: game,
        // Первый прочитанный перевод считается новым: окно выходит вперёд
        // (0.97.3).
        translation: None,
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::UI_FONT_SIZE);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))?;
    Ok(())
}

/// Процесс окна результата: рисует окно нужного режима, держит сквозной клик
/// и копирует перевод по просьбе демона.
struct ResultWindowApp {
    shared: Shared,
    store: Arc<Store>,
    /// Последнее применённое значение сквозного клика (`MousePassthrough`).
    passthrough: bool,
    /// Последнее применённое значение «окно поверх всех окон» (0.97.2).
    ///
    /// Начинается с `false`, поэтому первый же кадр подтверждает уровень
    /// `WindowLevel::AlwaysOnTop`, даже если `ViewportBuilder` его уже задал.
    on_top: bool,
    /// Последний применённый режим окна: смена «игровой / классический» заново
    /// подтверждает уровень окна (0.97.2).
    game_mode: bool,
    /// Последний показанный текст перевода (0.97.3).
    ///
    /// Смена текста означает новый перевод: окно выводится на передний план
    /// (`Minimized(false)` + `Focus`) и заново подтверждает уровень
    /// `AlwaysOnTop` — на X11/XWayland этого достаточно, чтобы перевод снова
    /// оказался поверх игры.
    translation: Option<String>,
}

impl eframe::App for ResultWindowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.shared.set_egui_ctx(ctx.clone());
        let cfg = self.store.snapshot();
        // Окно перевода всегда поверх остальных окон (0.97.2): уровень
        // подтверждается при первом кадре, при изменении настройки, при
        // получении фокуса и при смене режима — иначе KWin на Wayland может
        // опустить окно под игру или браузер.
        let on_top = cfg.ui.translation_window_on_top;
        let focus = self.shared.take_translation_focus();
        // Новый перевод (текст изменился) — окно выводится на передний план
        // (0.97.3): `Minimized(false)` возвращает свёрнутое окно, `Focus`
        // поднимает его поверх игры на X11/XWayland. На Wayland фоновое окно
        // активации не получает — там демон пересоздаёт процесс окна.
        let translation = self.shared.lock().translation.clone();
        let new_translation = translation != self.translation;
        self.translation = translation;
        for command in wake_commands(new_translation, focus) {
            ctx.send_viewport_cmd(command);
        }
        if new_translation {
            tracing::info!("окно перевода: новый перевод — вывод на передний план");
        }
        let mode_changed = self.game_mode != cfg.ui.result_window_game_mode;
        if should_apply_window_level(
            on_top,
            self.on_top,
            focus || new_translation,
            mode_changed,
        ) {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(window_level(on_top)));
            tracing::info!(
                on_top,
                focus,
                new_translation,
                mode_changed,
                "окно перевода: уровень окна подтверждён"
            );
        }
        self.on_top = on_top;
        self.game_mode = cfg.ui.result_window_game_mode;
        // Автоподстройка высоты под длину текста (0.97.4): длинные игровые
        // диалоги видны целиком, короткий перевод не оставляет пустого места.
        self.apply_auto_height(&ctx, &cfg);
        // Пользовательский шрифт окна перевода (`.ttf`/`.otf`) регистрируется
        // один раз на путь (0.97.2).
        ensure_result_font(&ctx, &cfg.ui.translation_window_font_family);
        // Сквозной клик мог измениться из настроек, трея, `--hud-move` или
        // кнопкой «Закрепить» — применяем к живому окну через `MousePassthrough`.
        let passthrough =
            cfg.ui.result_window_game_mode && cfg.ui.result_window_passthrough;
        if passthrough != self.passthrough {
            self.passthrough = passthrough;
            ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(passthrough));
            tracing::info!(
                passthrough,
                reason = "config",
                "окно результата: сквозной клик применён"
            );
        }

        // Демон просит скопировать свежий перевод области (у демона нет
        // соединения Wayland, чтобы владеть буфером обмена).
        let (pending, text) = {
            let s = self.shared.lock();
            (s.copy_pending, s.translation.clone().unwrap_or_default())
        };
        if pending && cfg.ui.auto_copy_result && !text.trim().is_empty() {
            ctx.copy_text(text);
            let _ = crate::ipc::send_command(&Command::CopyDone);
            self.shared.lock().copy_pending = false;
            tracing::info!("перевод области скопирован в буфер обмена");
        }

        // Рисуем окно. Сквозной клик и режим перемещения меняются только
        // явными действиями пользователя (0.95.7): ни перетаскивание козырька,
        // ни бездействие окно больше не закрепляют.
        let close = if cfg.ui.result_window_game_mode {
            draw_game(ui, &self.shared, &self.store, &cfg)
        } else {
            draw_classic(ui, &self.shared, &self.store);
            false
        };
        if close {
            hide(&ctx, &self.store, &cfg);
        }
    }
}


impl ResultWindowApp {
    /// Подстроить высоту окна перевода под объём переведённого текста
    /// (0.97.4).
    ///
    /// Ширина остаётся такой, какую выбрал пользователь, — меняется только
    /// высота:
    /// * высота текста считается раскладкой egui по фактической ширине
    ///   вьюпорта, шрифту, размеру и отступам из вкладки «Окно перевода»;
    /// * к тексту добавляется «обвязка» окна — козырёк HUD в игровом режиме,
    ///   синий заголовок и нижняя панель в классическом
    ///   ([`window_chrome_height`]);
    /// * результат ограничен снизу [`MIN_SIZE.1`] и сверху
    ///   [`max_auto_height`] (680 точек или 75 % высоты монитора), поэтому окно
    ///   не уходит за нижний край экрана, а слишком длинный текст листается
    ///   полосой прокрутки (в игровом HUD со сквозным кликом текст обрезается —
    ///   это осознанный режим «чистого HUD»);
    /// * `ViewportCommand::InnerSize` уходит только при расхождении больше
    ///   [`AUTO_HEIGHT_EPSILON`] и никогда — для развёрнутого на весь экран окна.
    fn apply_auto_height(&self, ctx: &egui::Context, cfg: &Config) {
        if !cfg.ui.translation_window_auto_height {
            return;
        }
        let Some(text) = self
            .translation
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        else {
            return;
        };
        let (inner_rect, monitor_size, maximized) = ctx.input(|i| {
            let viewport = i.viewport();
            (
                viewport.inner_rect,
                viewport.monitor_size,
                viewport.maximized.unwrap_or(false),
            )
        });
        // Развёрнутое на весь экран окно автоподстройка не трогает.
        if maximized {
            return;
        }
        let Some(inner) = inner_rect else {
            return;
        };
        let game_mode = cfg.ui.result_window_game_mode;
        let style = result_text_style(ctx, &cfg.ui, game_mode);
        let width = inner.width().max(MIN_SIZE.0);
        let wrap_width = result_text_wrap_width(game_mode, width, style.padding);
        let text_height = wrapped_text_height(ctx, text, &style, wrap_width);
        let chrome = window_chrome_height(game_mode, style.padding);
        let max_height = max_auto_height(monitor_size.map(|size| size.y));
        let target = auto_window_height(text_height, chrome, MIN_SIZE.1, max_height);
        if (target - inner.height()).abs() > AUTO_HEIGHT_EPSILON {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(width, target)));
            tracing::info!(
                current = inner.height(),
                target,
                text_height,
                wrap_width,
                "окно перевода: высота подстроена под длину текста"
            );
        }
    }
}

/// Содержимое окна перевода в классическом режиме Windows 2000.
fn draw_classic(ui: &mut egui::Ui, shared: &Shared, store: &Arc<Store>) {
    let ctx = ui.ctx().clone();
    // Фокус и подтверждение уровня окна обрабатываются в `ResultWindowApp::ui`
    // (0.97.2), поэтому окно перевода гарантированно остаётся поверх всех.
    let cfg = store.snapshot();
    let opacity = clamp_opacity(cfg.ui.translation_window_opacity);
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let released = ctx.input(|i| i.pointer.any_released());
    let text = shared.lock().translation.clone().unwrap_or_default();
    // Оформление текста из вкладки «Окно перевода» (0.97.2): свой размер
    // шрифта, шрифт, жирность, цвет классического окна и отступы.
    let style = result_text_style(&ctx, &cfg.ui, false);
    let padding = style.padding;
    // Внешний прямоугольник вьюпорта: по нему рисуется тонкая рамка окна и
    // вычисляются экранные координаты окна для маскирования в OCR.
    let outer_rect = ui.max_rect();

        // Серый фон Win2000 на всю область окна (с учётом прозрачности).
    ui.painter().rect_filled(
        outer_rect,
        egui::CornerRadius::ZERO,
        theme::with_alpha(theme::FACE, opacity),
    );

    // Синий градиентный заголовок Windows 2000 (`#0A246A → #A6CAF0`) с белым
    // жирным текстом — такой же, как в главном окне. Справа — три кнопки
    // `_`, `□`, `×` (версия 0.64). Интерактив кнопок создаётся позже, чтобы они
    // были приоритетнее зон ресайза у самого края окна.
    let strip_rect = egui::Panel::top("mst-translation-top")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 8,
            bottom: 0,
        }))
        .show(ui, |ui| {
            let strip_height = classic_strip_height();
            let (strip_rect, strip) = ui.allocate_exact_size(
                vec2(ui.available_width(), strip_height),
                egui::Sense::click_and_drag(),
            );
            let painter = ui.painter();
            // Всегда синий градиент (без серой неактивной шапки), версия 0.64.
            theme::title_bar_background(painter, strip_rect, true, 1.0);
            theme::text_bold(
                painter,
                egui::pos2(strip_rect.left() + 6.0, strip_rect.center().y),
                egui::Align2::LEFT_CENTER,
                TITLE,
                egui::FontId::proportional(11.0),
                theme::TITLE_TEXT,
            );
            // Окно тащится за синий заголовок; двойной клик разворачивает.
            if strip.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if strip.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
            if released {
                persist_geometry(&ctx, store, &cfg);
            }
            strip_rect
        })
        .inner;

    // Нижняя панель (`Копировать | - 100% +`) — отдельная bottom-панель, поэтому
    // она никогда не обрезается и не наезжает на нижнюю рамку окна. Справа
    // зарезервировано место под ресайз-грип.
    egui::Panel::bottom("mst-translation-bottom")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 8,
            right: 8 + theme::RESIZE_GRIP.round() as i8,
            top: 2,
            bottom: 8,
        }))
        .show(ui, |ui| {
            let width = ui.available_width().max(1.0);
            let inner = egui::Frame::NONE
                .fill(theme::with_alpha(theme::FACE, opacity))
                .show(ui, |ui| {
                    ui.set_min_width((width - 8.0).max(1.0));
                    ui.horizontal(|ui| {
                        if theme::tooltip(
                            theme::button_enabled(ui, "Копировать", !text.trim().is_empty()),
                            "Скопировать готовый перевод в буфер обмена",
                        )
                        .clicked()
                        {
                            ui.ctx().copy_text(text.clone());
                        }
                        ui.add_space(8.0);
                        if theme::tooltip(
                            theme::button(ui, "-"),
                            "Уменьшить прозрачность окна перевода",
                        )
                        .clicked()
                        {
                            set_opacity(store, opacity, -OPACITY_STEP);
                        }
                        let percent = (opacity * 100.0).round() as u32;
                        ui.label(format!("{percent}%"));
                        if theme::tooltip(
                            theme::button(ui, "+"),
                            "Увеличить прозрачность окна перевода",
                        )
                        .clicked()
                        {
                            set_opacity(store, opacity, OPACITY_STEP);
                        }
                    });
                });
            // Вдавленная 3D-ячейка строки состояния Win2000.
            theme::bevel(ui.painter(), inner.response.rect, false);
        });

    // Центральное белое вдавленное поле перевода со скроллом Win2000.
    // Внутренний отступ текста задаётся вкладкой «Окно перевода» (0.97.2).
    let pad = padding.round().clamp(0.0, 24.0) as i8;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: pad,
            right: pad,
            top: pad,
            bottom: pad,
        }))
        .show(ui, |ui| {
            let body_height = ui.available_height().max(10.0);
            // Заголовка нет: окно тащится за свободный фон и текст. Кнопки,
            // полоса прокрутки и ресайз-грип добавляются позже и получают
            // приоритет.
            let drag = ui.interact(
                ui.max_rect(),
                ui.id().with("mst-translation-drag"),
                egui::Sense::click_and_drag(),
            );
            // Полоса прокрутки создаёт свои интерактивные области уже после
            // `mst-translation-drag` (более поздние виджеты egui перехватывают
            // мышь первыми) и дополнительно возвращает свой прямоугольник:
            // клик по бегунку, дорожке или стрелке никогда не тащит окно
            // (версия 0.97.1).
            let mut scrollbar: Option<egui::Rect> = None;
            theme::output_box_with_alpha(ui, opacity, |ui| {
                ui.set_min_height((body_height - 8.0).max(10.0));
                scrollbar = theme::scroll_area(
                    ui,
                    "mst-translation-window-scroll",
                    None,
                    true,
                    |ui| {
                        if text.trim().is_empty() {
                            // Заглушка тем же шрифтом, но приглушённого цвета.
                            let mut placeholder = style.clone();
                            placeholder.color = theme::with_alpha(style.color, 0.6);
                            paint_result_text(ui, RESULT_PLACEHOLDER, &placeholder);
                        } else {
                            // Перенос строк по ширине с выбранным шрифтом,
                            // размером, жирностью и цветом (0.97.2).
                            paint_result_text(ui, &text, &style);
                        }
                    },
                );
            });
            let over_scrollbar = scrollbar.is_some_and(|bar| ui.rect_contains_pointer(bar));
            if drag.drag_started() && !over_scrollbar {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        });

    // Растягивание за 4 края и 4 угла (окно без системных украшений).
    // Зоны ресайза — по внешнему краю вьюпорта, как и рамка окна.
    if let Some(direction) = theme::resize_handles(ui, outer_rect) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
    // Классический грип Win2000 в правом нижнем углу.
    if let Some(direction) = theme::resize_grip(ui, outer_rect) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }

    // Тонкая (2 px) рамка вместо толстой 6 px — окно остаётся компактным.
    theme::thin_window_border(ui.painter(), outer_rect);

    // Кнопки `_`, `□`, `×` создаются последними: они приоритетнее зон ресайза
    // даже у самого верхнего края окна.
    let (minimize_rect, maximize_rect, close_rect) = title_buttons(strip_rect);
    let minimize = ui.interact(
        minimize_rect,
        ui.id().with("mst-translation-minimize"),
        egui::Sense::click(),
    );
    let maximize = ui.interact(
        maximize_rect,
        ui.id().with("mst-translation-maximize"),
        egui::Sense::click(),
    );
    let close = ui.interact(
        close_rect,
        ui.id().with("mst-translation-close"),
        egui::Sense::click(),
    );
    let minimize = theme::tooltip(minimize, "Свернуть окно перевода");
    let maximize = theme::tooltip(
        maximize,
        if maximized {
            "Восстановить размер окна перевода"
        } else {
            "Развернуть окно перевода на весь экран"
        },
    );
    let close = theme::tooltip(close, "Скрыть окно перевода (программа продолжит работу)");
    {
        let painter = ui.painter();
        theme::window_button(
            painter,
            minimize_rect,
            minimize.is_pointer_button_down_on(),
            theme::WindowGlyph::Minimize,
        );
        let glyph = if maximized {
            theme::WindowGlyph::Restore
        } else {
            theme::WindowGlyph::Maximize
        };
        theme::window_button(
            painter,
            maximize_rect,
            maximize.is_pointer_button_down_on(),
            glyph,
        );
        theme::window_button(
            painter,
            close_rect,
            close.is_pointer_button_down_on(),
            theme::WindowGlyph::Close,
        );
    }
    if minimize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    if maximize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    // Крестик `×` закрывает окно результата: процесс завершается, демон в
    // трее остаётся и снова откроет окно по следующему шорткату (0.95).
    if close.clicked() || close_requested {
        hide(&ctx, store, &cfg);
    }

    // Собственный цикл перерисовки: текст обновляется и тогда, когда главное
    // окно скрыто в трее.
    ctx.request_repaint_after(Duration::from_millis(200));
}

/// Содержимое окна перевода в игровом режиме (версия 0.95.2).
///
/// Без заголовка, нижней панели и толстых 3D-рамок: полупрозрачный тёмный HUD
/// с тонким контуром 1 px. При включённом сквозном клике окно не принимает
/// мышь вообще (клики и движения уходят в игру); при выключенном — тащится за
/// любую точку сколь угодно долго, растягивается за края, разворачивается на
/// весь экран кнопкой `□` и закрывается компактной кнопкой `×`. Сквозной клик
/// (0.95.7) включается **только** кнопкой «Закрепить» — без `Space`, отпускания
/// мыши и таймеров бездействия. Возвращает `true`, если окно нужно закрыть.
fn draw_game(
    ui: &mut egui::Ui,
    shared: &Shared,
    store: &Arc<Store>,
    cfg: &Config,
) -> bool {
    let ctx = ui.ctx().clone();
    // Фокус и уровень окна подтверждаются в `ResultWindowApp::ui` (0.97.2).
    let opacity = clamp_opacity(cfg.ui.translation_window_opacity);
    let passthrough = cfg.ui.result_window_passthrough;
    let text = shared.lock().translation.clone().unwrap_or_default();
    // Оформление текста и подложки из вкладки «Окно перевода» (0.97.2).
    let style = result_text_style(&ctx, &cfg.ui, true);
    let padding = style.padding;
    let outer = ui.max_rect();
    let mut close = ctx.input(|i| i.viewport().close_requested());

    // Полупрозрачный фон HUD: цвет подложки задаётся в настройках, альфа-канал
    // умножается на ползунок «Прозрачность окна» (20–100 %).
    let background = theme::with_alpha(rgba_to_color(cfg.ui.translation_window_bg_color), opacity);
    let painter = ui.painter();
    painter.rect_filled(outer, egui::CornerRadius::ZERO, background);
    // В закреплённом режиме — тонкий контур 1 px, в режиме перемещения —
    // яркая рамка 2 px, чтобы режим был заметен на любом фоне (0.95.4).
    if passthrough {
        painter.rect_stroke(
            outer.shrink(0.5),
            egui::CornerRadius::ZERO,
            Stroke::new(1.0, game_border()),
            StrokeKind::Inside,
        );
    } else {
        painter.rect_stroke(
            outer.shrink(1.0),
            egui::CornerRadius::ZERO,
            Stroke::new(2.0, hud_move_frame()),
            StrokeKind::Inside,
        );
    }

    // 1) Перетаскивание за любую свободную область окна (края заняты
    //    растягиванием). Создаётся **до** содержимого: полоса прокрутки
    //    `mst-game-scroll` регистрируется позже и потому перехватывает мышь
    //    первой, а решение о начале перетаскивания принимается после отрисовки
    //    (версия 0.97.1).
    let mut drag_started = false;
    if !passthrough {
        let drag_area = outer.shrink(theme::RESIZE_BORDER.max(6.0));
        let background = ui.interact(
            drag_area,
            ui.id().with("mst-hud-drag-all"),
            egui::Sense::click_and_drag(),
        );
        drag_started = background.drag_started();
    }

    // Текст перевода: верхний отступ всегда резервирует место под козырёк,
    // поэтому текст не прыгает при переключении режимов (0.95.4). Остальные
    // отступы задаются вкладкой «Окно перевода» (0.97.2).
    let pad = padding.round().clamp(0.0, 24.0) as i8;
    let mut scrollbar: Option<Rect> = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: pad,
            right: pad,
            top: pad + HUD_HANDLE_HEIGHT as i8,
            bottom: pad,
        }))
        .show(ui, |ui| {
            let body = |ui: &mut egui::Ui| {
                ui.set_min_width(ui.available_width());
                if text.trim().is_empty() {
                    let mut placeholder = style.clone();
                    placeholder.color = theme::with_alpha(style.color, 0.55);
                    paint_result_text(ui, RESULT_PLACEHOLDER, &placeholder);
                } else {
                    paint_result_text(ui, &text, &style);
                }
            };
            if passthrough {
                // Сквозной клик: окно — чистый HUD без интерактивных элементов.
                body(ui);
            } else {
                // Без сквозного клика длинный перевод можно листать мышью.
                scrollbar = theme::scroll_area(ui, "mst-game-scroll", None, true, body);
            }
        });

    if !passthrough {
        // Клик по полосе прокрутки (бегунок, дорожка, стрелки) окно не тащит.
        let over_scrollbar = scrollbar.is_some_and(|bar| ui.rect_contains_pointer(bar));
        if drag_started && !over_scrollbar {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        // 2) Растягивание за края и углы (как раньше).
        if let Some(direction) = theme::resize_handles(ui, outer) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }

        // 3) Козырёк — оверлей поверх содержимого, с приоритетом над краями.
        close |= draw_hud_handle(ui, store, passthrough);

        // Подсказка, как включить сквозной клик (только кнопкой, 0.95.7):
        // цвет — тот же светлый, что и цвет текста HUD по умолчанию (0.97.2).
        ui.painter().text(
            pos2(outer.left() + 8.0, outer.bottom() - 6.0),
            Align2::LEFT_BOTTOM,
            GAME_HINT,
            FontId::proportional(10.0),
            theme::with_alpha(GAME_TEXT, 0.6),
        );
    }

    // Позиция окна сохраняется в момент отпускания мыши (0.97.3): демон
    // пересоздаёт окно при каждом новом переводе области, и на X11/XWayland
    // новое окно открывается ровно там же (на Wayland позицию задаёт KWin).
    if ctx.input(|i| i.pointer.any_released()) {
        persist_geometry(&ctx, store, cfg);
    }

    ctx.request_repaint_after(Duration::from_millis(200));
    close
}
/// Козырёк игрового HUD: перетаскивание окна и кнопки «Закрепить» / «□» / «×».
///
/// Рисуется **поверх содержимого** по фиксированному прямоугольнику
/// ([`handle_rect`]), а не панелью egui: после `CentralPanel` панель получила
/// бы уже израсходованную область и нулевой размер (ошибка 0.95.3, исправлено
/// в 0.95.4). Сквозной клик меняет **только** кнопка «Закрепить» (0.95.7);
/// кнопка `_` сворачивает окно (0.96.1), кнопка `□` разворачивает его на весь
/// экран и возвращает размер. Возвращает `true`, если нажата кнопка закрытия.
fn draw_hud_handle(ui: &mut egui::Ui, store: &Arc<Store>, passthrough: bool) -> bool {
    let ctx = ui.ctx().clone();
    let rect = handle_rect(ui.max_rect());
    let (pin_rect, minimize_rect, maximize_rect, close_rect) = handle_buttons(rect);
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

    // Интерактив: сначала козырёк, затем кнопки (более поздние виджеты
    // перехватывают указатель первыми).
    let handle = ui.interact(
        rect,
        ui.id().with("mst-hud-handle"),
        egui::Sense::click_and_drag(),
    );
    let pin = theme::tooltip(
        ui.interact(
            pin_rect,
            ui.id().with("mst-hud-pin"),
            egui::Sense::click(),
        ),
        HUD_PIN_TOOLTIP,
    );
    let minimize = theme::tooltip(
        ui.interact(
            minimize_rect,
            ui.id().with("mst-hud-minimize"),
            egui::Sense::click(),
        ),
        HUD_MINIMIZE_TOOLTIP,
    );
    let maximize = theme::tooltip(
        ui.interact(
            maximize_rect,
            ui.id().with("mst-hud-maximize"),
            egui::Sense::click(),
        ),
        HUD_MAXIMIZE_TOOLTIP,
    );
    let close = theme::tooltip(
        ui.interact(
            close_rect,
            ui.id().with("mst-hud-close"),
            egui::Sense::click(),
        ),
        HUD_CLOSE_TOOLTIP,
    );

    // Яркая непрозрачная плашка козырька: заметна на любом фоне игры.
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(64, 92, 140, 250),
    );
    painter.rect_stroke(
        rect,
        egui::CornerRadius::ZERO,
        Stroke::new(1.0, hud_move_frame()),
        StrokeKind::Inside,
    );
    // Два ряда светлых точек по центру — символ захвата.
    let dots = 6;
    let gap = 5.0;
    let total = (dots - 1) as f32 * gap;
    let start_x = rect.center().x - total * 0.5;
    let dot = Color32::from_rgba_unmultiplied(255, 255, 255, 235);
    for row in [-2.5_f32, 2.5] {
        for index in 0..dots {
            painter.circle_filled(
                pos2(start_x + index as f32 * gap, rect.center().y + row),
                1.4,
                dot,
            );
        }
    }
    // Подпись рядом с точками захвата.
    painter.text(
        pos2(start_x + total + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        HUD_HANDLE_LABEL,
        FontId::proportional(10.0),
        Color32::from_rgba_unmultiplied(255, 255, 255, 230),
    );

    // «×» — компактная кнопка закрытия.
    painter.rect_filled(
        close_rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(170, 40, 40, if close.hovered() { 245 } else { 200 }),
    );
    let arm = 3.0;
    let stroke = Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 235));
    painter.line_segment(
        [
            close_rect.center() - vec2(arm, arm),
            close_rect.center() + vec2(arm, arm),
        ],
        stroke,
    );
    painter.line_segment(
        [
            close_rect.center() + vec2(arm, -arm),
            close_rect.center() + vec2(-arm, arm),
        ],
        stroke,
    );
    // «_» — свернуть окно (0.96.1).
    theme::window_button(
        painter,
        minimize_rect,
        minimize.is_pointer_button_down_on(),
        theme::WindowGlyph::Minimize,
    );
    // «□» — развернуть на весь экран / восстановить размер (0.95.7).
    let glyph = if maximized {
        theme::WindowGlyph::Restore
    } else {
        theme::WindowGlyph::Maximize
    };
    theme::window_button(
        painter,
        maximize_rect,
        maximize.is_pointer_button_down_on(),
        glyph,
    );
    // «Закрепить» — светлая кнопка с текстом.
    painter.rect_filled(
        pin_rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(235, 238, 245, if pin.hovered() { 255 } else { 230 }),
    );
    painter.text(
        pin_rect.center(),
        Align2::CENTER_CENTER,
        HUD_PIN_LABEL,
        FontId::proportional(10.0),
        Color32::from_rgb(20, 20, 24),
    );

    let over_button = pin.hovered()
        || minimize.hovered()
        || maximize.hovered()
        || close.hovered();
    if handle.drag_started() && !over_button {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    // Двойной клик по козырьку — развернуть/восстановить, как в заголовке
    // классического окна (0.95.7).
    if handle.double_clicked() && !over_button {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    if minimize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        tracing::info!("окно перевода: свернуть");
    }
    if maximize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        tracing::info!(maximized = !maximized, "окно перевода: развернуть/восстановить");
    }
    // Сквозной клик включает только «Закрепить» — ни перетаскивание, ни
    // отпускание мыши флаг не меняют (0.95.7).
    let next = passthrough_on_pin_click(passthrough, pin.clicked());
    if next != passthrough {
        set_passthrough(store, next, "button");
        ctx.request_repaint();
    }
    close.clicked()
}




/// Переключить сквозной клик игрового HUD и сохранить настройку.
///
/// `reason` — причина смены режима: по `RUST_LOG=info` видно, включил окно
/// пользователь кнопкой «Закрепить» (`button`) или это внешняя команда/пункт
/// трея (`ipc`, `toolbar`, `tray`). Автоматических причин (`space`,
/// `drag_stopped`, `idle`) в 0.95.7 больше нет.
fn set_passthrough(store: &Arc<Store>, value: bool, reason: &'static str) {
    match store.update(|c| c.ui.result_window_passthrough = value) {
        Ok(()) => tracing::info!(
            passthrough = value,
            reason,
            "игровой HUD: сквозной клик переключён"
        ),
        Err(e) => tracing::warn!(
            reason,
            "не удалось сохранить сквозной клик окна перевода: {e:#}"
        ),
    }
}

/// Скрыть окно перевода (не завершая программу).
fn hide(ctx: &egui::Context, store: &Arc<Store>, cfg: &Config) {
    // Самостоятельное окно результата просто закрывается: демон остаётся в
    // трее, а следующее нажатие системного шортката снова его откроет (0.95).
    persist_geometry(ctx, store, cfg);
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
}

/// Изменить прозрачность окна перевода на `delta` (с шагом 5 %).
fn set_opacity(store: &Arc<Store>, current: f32, delta: f32) {
    let next = (clamp_opacity(current + delta) * 100.0).round() / 100.0;
    if let Err(e) = store.update(|c| c.ui.translation_window_opacity = next) {
        tracing::warn!("не удалось сохранить прозрачность окна перевода: {e:#}");
    }
}

/// Сохранить размер окна перевода и (только на X11) его позицию.
///
/// На Wayland клиент не может ни узнать координаты своего окна, ни задать их,
/// поэтому позиция в конфиг не пишется, а размер продолжает сохраняться
///.
fn persist_geometry(ctx: &egui::Context, store: &Arc<Store>, cfg: &Config) {
    let (outer_pos, inner) = ctx.input(|i| {
        let viewport = i.viewport();
        (
            viewport.outer_rect.map(|rect| (rect.min.x, rect.min.y)),
            viewport.inner_rect,
        )
    });
    let pos = position_to_persist(is_wayland(), outer_pos);
    let size = inner.map(|rect| (rect.width(), rect.height()));
    let pos_changed = match pos {
        Some(pos) => cfg
            .ui
            .translation_window_pos
            .is_none_or(|(x, y)| (x - pos.0).abs() > 0.5 || (y - pos.1).abs() > 0.5),
        None => false,
    };
    let size_changed = match (size, cfg.ui.translation_window_size) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() > 0.5 || (a.1 - b.1).abs() > 0.5,
        (Some(_), None) => true,
        (None, _) => false,
    };
    if !pos_changed && !size_changed {
        return;
    }
    if let Err(e) = store.update(|c| {
        if let Some(pos) = pos {
            c.ui.translation_window_pos = Some(pos);
        }
        if let Some(size) = size {
            c.ui.translation_window_size = Some(size);
        }
    }) {
        tracing::warn!("не удалось сохранить геометрию окна перевода: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_is_clamped_to_the_allowed_range() {
        assert_eq!(clamp_opacity(0.0), 0.2);
        assert_eq!(clamp_opacity(0.65), 0.65);
        assert_eq!(clamp_opacity(2.0), 1.0);
    }

    /// Флаг CLI окна результата — `--result-popup` (версия 0.95).
    #[test]
    fn popup_flag_is_result_popup() {
        assert_eq!(POPUP_FLAG, "--result-popup");
        assert_eq!(TITLE, "MST — перевод");
    }

    /// Козырёк (0.95.7): высота 18–20 px, яркая рамка, подпись, заглушка
    /// «Ожидание перевода…». Подсказка внизу больше **не** упоминает `Space`:
    /// сквозной клик включается только кнопкой «Закрепить».
    #[test]
    fn hud_handle_constants_match_the_spec() {
        assert!(
            (18.0..=20.0).contains(&HUD_HANDLE_HEIGHT),
            "высота козырька {} px",
            HUD_HANDLE_HEIGHT
        );
        assert!(HUD_HANDLE_LABEL.contains("козырёк"), "подпись: {HUD_HANDLE_LABEL}");
        assert_eq!(HUD_PIN_LABEL, "Закрепить");
        assert!(RESULT_PLACEHOLDER.contains("Ожидание перевода"));
        assert!(
            GAME_HINT.contains(HUD_PIN_LABEL),
            "подсказка должна указывать на кнопку «Закрепить»: {GAME_HINT}"
        );
        assert!(
            !GAME_HINT.to_lowercase().contains("space") && !GAME_HINT.contains("Пробел"),
            "в подсказке не должно быть клавиши: {GAME_HINT}"
        );
        // Рамка режима перемещения яркая и полностью непрозрачная.
        assert_eq!(HUD_MOVE_FRAME_RGBA, (255, 176, 0, 255));
        assert_eq!(
            hud_move_frame(),
            egui::Color32::from_rgba_unmultiplied(255, 176, 0, 255)
        );
    }

    /// Геометрия козырька: полоса во всю ширину окна сверху, четыре кнопки
    /// («Закрепить», `_`, `□`, `×`) внутри неё, слева направо и без перекрытий
    /// (версия 0.96.1).
    #[test]
    fn handle_rect_and_buttons_match_the_spec() {
        let outer = Rect::from_min_size(egui::pos2(40.0, 60.0), vec2(300.0, 120.0));
        let handle = handle_rect(outer);
        assert_eq!(handle.min, outer.min, "козырёк начинается в левом верхнем углу");
        assert_eq!(handle.width(), outer.width(), "козырёк во всю ширину окна");
        assert_eq!(handle.height(), HUD_HANDLE_HEIGHT);
        assert!(outer.contains_rect(handle));
        let (pin, minimize, maximize, close) = handle_buttons(handle);
        for (rect, name) in [
            (pin, "Закрепить"),
            (minimize, "_"),
            (maximize, "□"),
            (close, "×"),
        ] {
            assert!(handle.contains_rect(rect), "кнопка {name} вне козырька");
            assert!(
                rect.height() < HUD_HANDLE_HEIGHT && rect.height() > 0.0,
                "кнопка {name} не помещается по высоте"
            );
        }
        // Порядок справа налево: ×, □, _, «Закрепить» — без перекрытий.
        assert!(pin.right() < minimize.left(), "«Закрепить» и `_` перекрываются");
        assert!(minimize.right() < maximize.left(), "`_` и `□` перекрываются");
        assert!(maximize.right() < close.left(), "`□` и `×` перекрываются");
        for (rect, name) in [(minimize, "_"), (maximize, "□"), (close, "×")] {
            assert_eq!(
                rect.width(),
                rect.height(),
                "кнопка {name} должна быть квадратной"
            );
        }
        assert!(pin.left() > handle.left(), "«Закрепить» выходит за левый край");
        assert_eq!(HUD_MINIMIZE_TOOLTIP, "Свернуть окно перевода");
    }

    /// Сквозной клик включается **только** явным нажатием «Закрепить» (0.95.7).
    ///
    /// Ни кадр без нажатия кнопки, ни перетаскивание козырька, ни отпускание
    /// мыши, ни бездействие флаг не сбрасывают: у функции просто нет для этого
    /// аргументов. Пока пользователь сам не нажал кнопку, окно остаётся
    /// подвижным сколь угодно долго.
    #[test]
    fn passthrough_changes_only_by_explicit_pin_click() {
        // Окно в режиме перемещения — само по себе оно не закрепляется.
        assert!(!passthrough_on_pin_click(false, false));
        // Нажали «Закрепить» — сквозной клик включился.
        assert!(passthrough_on_pin_click(false, true));
        // Уже включён — повторное нажатие ничего не ломает.
        assert!(passthrough_on_pin_click(true, false));
        assert!(passthrough_on_pin_click(true, true));
        // И ни одно значение не выключает сквозной клик автоматически.
        for passthrough in [false, true] {
            assert_eq!(
                passthrough_on_pin_click(passthrough, false),
                passthrough,
                "кадр без нажатия «Закрепить» изменил сквозной клик"
            );
        }
    }

    /// Позиция окна сохраняется и восстанавливается только на X11; на Wayland
    /// она не пишется в конфиг.
    #[test]
    fn window_position_is_persisted_only_on_x11() {
        assert_eq!(position_to_persist(false, Some((10.0, 20.0))), Some((10.0, 20.0)));
        assert_eq!(position_to_persist(true, Some((10.0, 20.0))), None);
        assert_eq!(position_to_persist(false, None), None);
        assert_eq!(position_to_persist(true, None), None);
        // Определение Wayland по окружению.
        assert!(is_wayland_env(true, None));
        assert!(is_wayland_env(true, Some("x11")));
        assert!(is_wayland_env(false, Some("wayland")));
        assert!(is_wayland_env(false, Some("Wayland")));
        assert!(!is_wayland_env(false, Some("x11")));
        assert!(!is_wayland_env(false, None));
    }

    /// Игровой режим (версия 0.95.2): HUD собран без заголовка и нижней панели,
    /// прозрачность по умолчанию 75–85 %, контур ровно 1 px и подсказка про
    /// кнопку «Закрепить» (без клавиши `Space`, версия 0.95.7).
    #[test]
    fn game_mode_defaults_and_thin_border() {
        assert!(
            (0.75..=0.85).contains(&GAME_MODE_DEFAULT_OPACITY),
            "прозрачность игрового HUD {}",
            GAME_MODE_DEFAULT_OPACITY
        );
        // Контур — полупрозрачный серый 180/180/180 с альфой 120.
        assert_eq!(GAME_BORDER_RGBA, (180, 180, 180, 120));
        assert_eq!(
            game_border(),
            egui::Color32::from_rgba_unmultiplied(180, 180, 180, 120)
        );
        assert!(GAME_HINT.contains(HUD_PIN_LABEL), "подсказка: {GAME_HINT}");
        assert!(!GAME_HINT.to_lowercase().contains("space"));
        // Игровой HUD не рисует ни заголовка, ни нижней панели: все константы
        // классического окна остаются только у классического режима.
        assert!(TOP_STRIP_HEIGHT > 0.0 && WINDOW_BUTTON_SIZE > 0.0);
    }

    #[test]
    fn sizes_and_opacity_bounds_are_consistent() {
        assert!(MIN_SIZE.0 < DEFAULT_SIZE.0);
        assert!(MIN_SIZE.1 < DEFAULT_SIZE.1);
        assert!(OPACITY_RANGE.0 >= 0.0 && OPACITY_RANGE.1 <= 1.0);
        // Диапазон 20…100 % делится на шаги по 5 % без остатка.
        let steps = (OPACITY_RANGE.1 - OPACITY_RANGE.0) / OPACITY_STEP;
        assert!((steps - 16.0).abs() < 1e-3, "steps = {steps}");
    }

    /// Минимальный размер окна перевода компактный, но вмещает полоску с
    /// кнопками, поле перевода и нижнюю панель (`Копировать | - 100% +`).
    #[test]
    fn minimum_size_fits_the_whole_layout() {
        assert!(MIN_SIZE.0 >= 240.0, "мин. ширина {}", MIN_SIZE.0);
        assert!(MIN_SIZE.1 >= 130.0, "мин. высота {}", MIN_SIZE.1);
        // Полоска с кнопками + нижняя панель + хотя бы немного белого поля.
        assert!(
            MIN_SIZE.1 > TOP_STRIP_HEIGHT + 24.0 + 10.0,
            "мин. высота {}",
            MIN_SIZE.1
        );
    }

    /// Верхняя полоска содержит полный набор из трёх кнопок `_`, `□`, `×`
    /// справа (версия 0.64).
    #[test]
    fn title_buttons_are_compact_and_right_aligned() {
        let area = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(300.0, TOP_STRIP_HEIGHT));
        let (minimize, maximize, close) = title_buttons(area);
        for (rect, label) in [
            (minimize, "`_`"),
            (maximize, "`□`"),
            (close, "`×`"),
        ] {
            assert_eq!(rect.size(), vec2(WINDOW_BUTTON_SIZE, WINDOW_BUTTON_SIZE));
            assert!(area.contains_rect(rect), "кнопка {label} вне полоски");
        }
        assert!(close.right() <= area.right(), "кнопка `×` выходит за край");
        assert!(
            minimize.right() < maximize.left() && maximize.right() < close.left(),
            "кнопки заголовка перекрываются"
        );
    }

    /// Рамка окна перевода тонкая (не толще 2 px) — в отличие от 6 px главного.
    #[test]
    fn border_is_thin_and_compact() {
        let thin = theme::THIN_BORDER_THICKNESS;
        let thick = theme::WINDOW_BORDER_THICKNESS;
        assert!(thin > 0.0 && thin <= 2.0, "тонкая рамка {thin} px");
        assert!(thin < thick, "рамка окна перевода не тоньше главного окна");
    }

    /// Оформление текста окна перевода берётся из настроек (0.97.2): размер
    /// шрифта 10–36 px, жирность, отступы 2–24 px и разные цвета для игрового
    /// HUD и классического окна Win2000.
    #[test]
    fn result_text_style_follows_the_settings() {
        egui::__run_test_ui(|ui| {
            let ctx = ui.ctx();
            let mut cfg = Config::default();
            let hud = result_text_style(ctx, &cfg.ui, true);
            assert_eq!(hud.font.size, 15.0);
            assert_eq!(hud.font.family, egui::FontFamily::Proportional);
            assert_eq!(hud.color, egui::Color32::from_rgb(240, 240, 240));
            assert!(!hud.bold);
            assert_eq!(hud.padding, 8.0);
            // Классическое окно — чёрный текст на белом поле.
            assert_eq!(
                result_text_style(ctx, &cfg.ui, false).color,
                egui::Color32::BLACK
            );

            cfg.ui.translation_window_font_size = 30.0;
            cfg.ui.translation_window_bold = true;
            cfg.ui.translation_window_padding = 16.0;
            cfg.ui.translation_window_font_family = "monospace".to_string();
            cfg.ui.translation_window_text_color = [255, 235, 59, 255];
            let hud = result_text_style(ctx, &cfg.ui, true);
            assert_eq!(hud.font.size, 30.0);
            assert_eq!(hud.font.family, egui::FontFamily::Monospace);
            assert!(hud.bold);
            assert_eq!(hud.padding, 16.0);
            assert_eq!(hud.color, egui::Color32::from_rgb(255, 235, 59));

            // Значения вне диапазона обрезаются: 10–36 px и 2–24 px.
            cfg.ui.translation_window_font_size = 100.0;
            cfg.ui.translation_window_padding = 0.0;
            let hud = result_text_style(ctx, &cfg.ui, true);
            assert_eq!(hud.font.size, 36.0);
            assert_eq!(hud.padding, 2.0);
            cfg.ui.translation_window_font_size = 1.0;
            cfg.ui.translation_window_padding = 200.0;
            let hud = result_text_style(ctx, &cfg.ui, true);
            assert_eq!(hud.font.size, 10.0);
            assert_eq!(hud.padding, 24.0);
        });
    }

    /// Шрифт окна перевода: `proportional` / `monospace` / путь к `.ttf`/`.otf`
    /// (0.97.2). Несуществующий файл безопасно откатывается на Wine Tahoma.
    #[test]
    fn result_font_family_detects_the_font_kind() {
        assert!(is_font_file("/usr/share/fonts/TTF/DejaVuSans.ttf"));
        assert!(is_font_file("C:\\fonts\\font.OTF"));
        assert!(!is_font_file("proportional"));
        assert!(!is_font_file("monospace"));
        assert!(!is_font_file(""));
        assert_eq!(
            result_font_family("proportional"),
            egui::FontFamily::Proportional
        );
        assert_eq!(
            result_font_family(" Monospace "),
            egui::FontFamily::Monospace
        );
        assert_eq!(result_font_family(""), egui::FontFamily::Proportional);
        assert_eq!(
            result_font_family("/nope/missing.ttf"),
            egui::FontFamily::Proportional
        );
        assert_eq!(RESULT_CUSTOM_FAMILY, "MST-Result");
        // Оба варианта выбора есть в списке настроек.
        let ids: Vec<&str> = RESULT_FONT_OPTIONS.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec!["proportional", "monospace"]);
    }

    /// Новый перевод будит окно (0.97.3): `Minimized(false)` возвращает
    /// свёрнутое окно, `Focus` поднимает его поверх игры на X11/XWayland.
    /// Кадр без нового перевода и без запроса демона окно не трогает.
    #[test]
    fn new_translation_wakes_the_result_window() {
        use egui::ViewportCommand;
        assert_eq!(
            wake_commands(true, false),
            vec![ViewportCommand::Minimized(false), ViewportCommand::Focus]
        );
        // Запрос демона без нового текста — только фокус.
        assert_eq!(wake_commands(false, true), vec![ViewportCommand::Focus]);
        // Ни нового перевода, ни запроса — команд нет.
        assert!(wake_commands(false, false).is_empty());
        // Новый перевод всегда разворачивает окно и просит фокус.
        let commands = wake_commands(true, true);
        assert!(commands.contains(&ViewportCommand::Minimized(false)));
        assert!(commands.contains(&ViewportCommand::Focus));
        assert_eq!(commands.len(), 2);
    }

    /// Автоподстройка высоты (0.97.4): одна строка упирается в минимальную
    /// высоту, 15 строк дают высоту «текст + обвязка окна», а очень длинный
    /// текст ограничивается сверху `max_height` — окно не уходит за нижний край
    /// экрана, и остаётся полоса прокрутки.
    #[test]
    fn auto_height_follows_the_text_length_and_is_capped() {
        let ctx = egui::Context::default();
        // Шрифт окна перевода регистрируется так же, как в `run_popup`.
        theme::install_fonts(&ctx);
        theme::apply(&ctx, theme::UI_FONT_SIZE);
        let _ = ctx.run_ui(Default::default(), |ui| {
            let cfg = Config::default();
            let style = result_text_style(ui.ctx(), &cfg.ui, true);
            let padding = style.padding;
            let wrap = result_text_wrap_width(true, DEFAULT_SIZE.0, padding);
            assert!(
                wrap > 0.0 && wrap < DEFAULT_SIZE.0,
                "ширина переноса {wrap} вне окна"
            );

            let max_height = max_auto_height(Some(1080.0));
            assert_eq!(max_height, MAX_AUTO_HEIGHT);
            let chrome = window_chrome_height(true, padding);
            assert!(chrome > 0.0);

            // Короткий перевод (одна строка) — высота упирается в минимум.
            let short = wrapped_text_height(ui.ctx(), "Короткий перевод.", &style, wrap);
            assert!(short > 0.0, "одна строка: {short}");
            let height = auto_window_height(short, chrome, MIN_SIZE.1, max_height);
            assert_eq!(height, MIN_SIZE.1, "одна строка: высота {height}");

            // 15 строк — высота под текст, но ниже безопасного максимума.
            let long: String = (1..=15)
                .map(|i| format!("Строка {i}: длинный игровой диалог."))
                .collect::<Vec<_>>()
                .join("\n");
            let long_height = wrapped_text_height(ui.ctx(), &long, &style, wrap);
            assert!(
                long_height > short * 5.0,
                "15 строк: {long_height} против {short}"
            );
            let height = auto_window_height(long_height, chrome, MIN_SIZE.1, max_height);
            assert!(
                height > MIN_SIZE.1 && height <= max_height,
                "15 строк: высота {height}"
            );
            assert!(
                (height - (long_height + chrome)).abs() < 0.5,
                "высота {height} != текст {long_height} + обвязка {chrome}"
            );

            // Очень длинный текст — упор в безопасный максимум.
            let huge: String = (1..=400)
                .map(|i| format!("Строка {i}: очень длинный диалог с переносом."))
                .collect::<Vec<_>>()
                .join("\n");
            let huge_height = wrapped_text_height(ui.ctx(), &huge, &style, wrap);
            assert!(huge_height > max_height, "400 строк: {huge_height}");
            let height = auto_window_height(huge_height, chrome, MIN_SIZE.1, max_height);
            assert_eq!(
                height, max_height,
                "длинный текст должен упираться в максимум"
            );
        });
    }

    /// Стандартный размер окна увеличен до 480×320 (0.97.4): крупный
    /// многострочный абзац помещается с первого открытия.
    #[test]
    fn default_size_fits_long_dialogs() {
        assert_eq!(DEFAULT_SIZE, (480.0, 320.0));
        assert!(DEFAULT_SIZE.0 >= 480.0, "ширина {}", DEFAULT_SIZE.0);
        assert!(DEFAULT_SIZE.1 >= 320.0, "высота {}", DEFAULT_SIZE.1);
        assert!(MIN_SIZE.0 < DEFAULT_SIZE.0 && MIN_SIZE.1 < DEFAULT_SIZE.1);
        assert!(MAX_AUTO_HEIGHT > DEFAULT_SIZE.1, "предел автовысоты");
    }

    /// Предел автовысоты зависит от монитора (0.97.4): 75 % его высоты, но не
    /// больше 680 точек и не меньше минимального размера окна. Обвязка окна
    /// классического режима выше, чем у игрового HUD.
    #[test]
    fn max_auto_height_follows_the_monitor() {
        assert_eq!(max_auto_height(None), MAX_AUTO_HEIGHT);
        assert_eq!(max_auto_height(Some(f32::NAN)), MAX_AUTO_HEIGHT);
        assert_eq!(max_auto_height(Some(0.0)), MAX_AUTO_HEIGHT);
        assert_eq!(max_auto_height(Some(1080.0)), MAX_AUTO_HEIGHT);
        // Ноутбук 768 точек: 75 % — 576 точек, окно не закрывает весь экран.
        assert!((max_auto_height(Some(768.0)) - 576.0).abs() < 0.5);
        // Совсем низкий экран — не ниже минимальной высоты окна.
        assert_eq!(max_auto_height(Some(100.0)), MIN_SIZE.1);
        assert!(max_auto_height(Some(100.0)) >= MIN_SIZE.1);

        // Обвязка: HUD — козырёк и отступы текста, классика — заголовок,
        // нижняя панель и вдавленное поле.
        let hud = window_chrome_height(true, 8.0);
        let classic = window_chrome_height(false, 8.0);
        assert!(
            (hud - (HUD_HANDLE_HEIGHT + HUD_HINT_RESERVE + 16.0)).abs() < 0.01,
            "обвязка HUD {hud}"
        );
        assert!(classic > hud, "классическая обвязка {classic} против {hud}");
        // Вдавленное поле классического окна переносит текст уже, чем HUD.
        let inner = DEFAULT_SIZE.0;
        assert!(
            result_text_wrap_width(false, inner, 8.0) < result_text_wrap_width(true, inner, 8.0),
            "классическое поле должно быть уже HUD"
        );
    }

}

    /// Уровень окна перевода: по умолчанию поверх всех, а команда
    /// `WindowLevel` уходит на первом кадре, при смене настройки, при фокусе и
    /// при смене режима (0.97.2).
    #[test]
    fn result_window_is_kept_on_top() {
        let cfg = Config::default();
        assert!(
            cfg.ui.translation_window_on_top,
            "по умолчанию окно перевода поверх всех окон"
        );
        assert_eq!(window_level(true), egui::WindowLevel::AlwaysOnTop);
        assert_eq!(window_level(false), egui::WindowLevel::Normal);
        // Первый кадр: `applied = false` → уровень подтверждается.
        assert!(should_apply_window_level(true, false, false, false));
        // Ничего не изменилось — повторно не отправляем.
        assert!(!should_apply_window_level(true, true, false, false));
        // Фокус и смена режима заново подтверждают AlwaysOnTop.
        assert!(should_apply_window_level(true, true, true, false));
        assert!(should_apply_window_level(true, true, false, true));
        // Пользователь выключил «поверх всех» — команда Normal уходит один раз.
        assert!(should_apply_window_level(false, true, false, false));
        assert!(!should_apply_window_level(false, false, false, false));
        assert!(!should_apply_window_level(false, false, true, true));
    }

    /// Пресеты цветов и предпросмотр (0.97.2): подписи из требований, цвет
    /// подложки с учётом прозрачности окна.
    #[test]
    fn result_color_presets_cover_the_required_colors() {
        let names: Vec<&str> = RESULT_TEXT_PRESETS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec!["Белый", "Жёлтый (субтитры)", "Зелёный", "Голубой", "Чёрный"]
        );
        assert_eq!(
            RESULT_TEXT_PRESETS[0].1,
            crate::config::DEFAULT_RESULT_TEXT_COLOR
        );
        assert_eq!(RESULT_TEXT_PRESETS[4].1, [0, 0, 0, 255]);
        let backgrounds: Vec<&str> = RESULT_BG_PRESETS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            backgrounds,
            vec!["Тёмный графит", "Чёрный", "Тёмно-синий Win2000"]
        );
        assert_eq!(
            RESULT_BG_PRESETS[0].1,
            crate::config::DEFAULT_RESULT_BG_COLOR
        );
        assert_eq!(RESULT_BG_PRESETS[2].1, [10, 36, 106, 255]);
        assert!(RESULT_PREVIEW_SAMPLE.contains("Пример перевода"));
        // Альфа подложки умножается на прозрачность окна (20–100 %).
        let opaque = theme::with_alpha(rgba_to_color(RESULT_BG_PRESETS[0].1), 1.0);
        assert_eq!(opaque.a(), 255);
        let half = theme::with_alpha(rgba_to_color(RESULT_BG_PRESETS[0].1), 0.5);
        assert_eq!(half.a(), 128);
    }

    /// Отрисовка текста перевода и живой предпросмотр работают без окна.
    #[test]
    fn result_text_renders_headless() {
        egui::__run_test_ui(|ui| {
            theme::apply(ui.ctx(), 13.0);
            let mut cfg = Config::default();
            cfg.ui.translation_window_bold = true;
            let style = result_text_style(ui.ctx(), &cfg.ui, true);
            let rect = paint_result_text(ui, "Привет, MST!", &style);
            assert!(rect.width() >= 0.0 && rect.height() >= 0.0);
            paint_result_text_in(ui.painter(), rect, RESULT_PREVIEW_SAMPLE, &style);
            // Регистрация шрифта не паникует ни для варианта по умолчанию, ни
            // для отсутствующего файла.
            ensure_result_font(ui.ctx(), "proportional");
            ensure_result_font(ui.ctx(), "/nope/missing.ttf");
        });
    }

    /// Пользовательский `.ttf` подхватывается на следующем кадре (0.97.2):
    /// первый кадр рисуется шрифтом интерфейса (egui ещё не применил файл), а
    /// второй — уже выбранным шрифтом, без паники на неизвестной семье.
    #[test]
    fn custom_font_is_used_from_the_next_frame() {
        let Some(path) = [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file())
        else {
            return; // в системе нет .ttf — проверять нечего
        };
        let ctx = egui::Context::default();
        let mut cfg = Config::default();
        cfg.ui.translation_window_font_family = path.to_string();
        let mut families: Vec<Option<egui::FontFamily>> = Vec::new();
        for _ in 0..2 {
            // `run_ui` может выполнить несколько проходов за кадр — берём семью
            // первого прохода, чтобы не плодить записи.
            let mut recorded = None;
            let _ = ctx.run_ui(Default::default(), |ui| {
                let style = result_text_style(ui.ctx(), &cfg.ui, true);
                if recorded.is_none() {
                    recorded = Some(style.font.family.clone());
                }
                let _ = paint_result_text(ui, "MST — перевод", &style);
            });
            families.push(recorded);
        }
        assert_eq!(
            families.first().cloned().flatten(),
            Some(egui::FontFamily::Proportional),
            "первый кадр — шрифт интерфейса: {families:?}"
        );
        assert_eq!(
            families.get(1).cloned().flatten(),
            Some(egui::FontFamily::Name(RESULT_CUSTOM_FAMILY.into())),
            "второй кадр — пользовательский шрифт: {families:?}"
        );
        assert!(result_custom_font_ready(&ctx));
    }


