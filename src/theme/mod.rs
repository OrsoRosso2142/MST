//! Классическая тема оформления Windows 2000 и шрифт Tahoma для интерфейса MST.
//!
//! Windows 2000 / Classic рисует «объёмные» двойные фаски: выпуклые панели и
//! кнопки (светлые верх/лево, тёмные низ/право) и вдавленные поля ввода
//! (инвертированные фаски). Здесь собраны палитра, загрузка шрифта и
//! небольшие виджеты, которые рисуют такие фаски вручную — egui по умолчанию
//! рисует современные скруглённые формы.
//!
//! Шрифт интерфейса — **свободный Wine Tahoma** (GNU LGPL-2.1, проект WineHQ):
//! он совместим по метрикам с Tahoma и поддерживает кириллицу. Копия лежит в
//! `assets/fonts/wine_tahoma.ttf` и дополнительно встроена в бинарник через
//! [`BUNDLED_FONT_BYTES`], поэтому MST рисуется им даже без папки `assets`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Rect,
    Shadow, Stroke, TextStyle, pos2, vec2,
};

/// Классический серый фон окон и панелей.
pub const FACE: Color32 = Color32::from_rgb(0xD4, 0xD0, 0xC8);
/// Начало градиента заголовка активного окна (тёмно-синий).
pub const TITLE_ACTIVE_LEFT: Color32 = Color32::from_rgb(0x0A, 0x24, 0x6A);
/// Конец градиента заголовка активного окна (светло-синий).
pub const TITLE_ACTIVE_RIGHT: Color32 = Color32::from_rgb(0xA6, 0xCA, 0xF0);
/// Заголовок неактивного окна.
pub const TITLE_INACTIVE_LEFT: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
/// Конец градиента неактивного заголовка.
pub const TITLE_INACTIVE_RIGHT: Color32 = Color32::from_rgb(0xC0, 0xC0, 0xC0);
/// Белый текст заголовка.
pub const TITLE_TEXT: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
/// Светлая грань фаски (внутренняя).
pub const BEVEL_LIGHT: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
/// Полутон фаски (внешняя светлая грань).
pub const BEVEL_HILIGHT: Color32 = Color32::from_rgb(0xDF, 0xDF, 0xDF);
/// Тень фаски (внутренняя тёмная грань).
pub const BEVEL_SHADOW: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
/// Самая тёмная грань фаски (внутренняя).
pub const BEVEL_DARK: Color32 = Color32::from_rgb(0x40, 0x40, 0x40);
/// Самый контрастный (чёрный) край внешней рамки окна — как у Win2000 на
/// светлом рабочем столе.
pub const WINDOW_EDGE_DARK: Color32 = Color32::BLACK;
/// Фон полей ввода и областей вывода текста.
pub const FIELD_BG: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
/// Основной цвет текста.
pub const TEXT: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
/// Светло-жёлтый фон всплывающей подсказки Windows 2000 (`#FFFFE1`).
pub const TOOLTIP_BG: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xE1);
/// Тонкая чёрная рамка всплывающей подсказки.
pub const TOOLTIP_BORDER: Color32 = Color32::BLACK;
/// Фон выделенного пункта меню.
pub const MENU_HILIGHT: Color32 = TITLE_ACTIVE_LEFT;
/// Классический тёмно-красный цвет сообщений об ошибках.
pub const ERROR_TEXT: Color32 = Color32::from_rgb(0x80, 0x00, 0x00);

/// Имя свободного шрифта Wine Tahoma из комплекта MST (GNU LGPL-2.1).
pub const BUNDLED_FONT_NAME: &str = "wine_tahoma.ttf";

/// Встроенная копия свободного шрифта **Wine Tahoma** (GNU LGPL-2.1, WineHQ).
///
/// `include_bytes!` кладёт шрифт прямо в бинарник: даже одиночный файл
/// `MST_0.96` без папки `assets` рисует интерфейс свободным Tahoma-совместимым
/// шрифтом с поддержкой кириллицы.
pub const BUNDLED_FONT_BYTES: &[u8] = include_bytes!("../../assets/fonts/wine_tahoma.ttf");

/// Имена шрифтов в порядке приоритета: свободный Wine Tahoma из комплекта MST,
/// затем установленный в системе Tahoma (если пользователь поставил его сам),
/// затем безопасные fallback-и с поддержкой кириллицы и латиницы.
pub const FONT_PRIORITY: [&str; 5] = [
    BUNDLED_FONT_NAME,
    "tahoma.ttf",
    "tahomabd.ttf",
    "DejaVuSans.ttf",
    "LiberationSans-Regular.ttf",
];

/// Варианты кегля текста перевода из настроек.
/// Базовый кегль элементов интерфейса (Tahoma, как в Windows 2000).
pub const UI_FONT_SIZE: f32 = 13.0;

/// Умножить альфу цвета на `alpha` (0..=1) — «прозрачность окна/оверлея».
pub fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let a = (color.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

/// Каталоги `assets/fonts` рядом с запущенным бинарником и в рабочей директории.
///
/// Они проверяются первыми: `assets/fonts/wine_tahoma.ttf` из поставки MST
/// (свободный шрифт Wine Tahoma, LGPL-2.1) имеет приоритет над системными
/// шрифтами (версия 0.81; имя файла — с 0.96).
pub fn asset_font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.join("assets").join("fonts"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        let path = cwd.join("assets").join("fonts");
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    }
    dirs
}

/// Пользовательские каталоги шрифтов (в порядке приоритета).
fn user_font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        // Явный каталог установки Tahoma, затем общий пользовательский.
        dirs.push(home.join(".local/share/fonts/tahoma"));
        dirs.push(home.join(".fonts"));
        dirs.push(home.join(".local/share/fonts"));
    }
    if let Some(data) = dirs::data_dir() {
        dirs.push(data.join("fonts"));
    }
    dirs.retain(|dir| dir.is_dir());
    dirs
}

/// Системные каталоги шрифтов.
fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
    ];
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned());
    for dir in data_dirs.split(':') {
        let dir = dir.trim();
        if !dir.is_empty() {
            let path = PathBuf::from(dir).join("fonts");
            if !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    dirs.retain(|dir| dir.is_dir());
    dirs
}

/// Первый существующий файл из списка кандидатов.
pub fn first_existing_font(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|path| path.is_file()).cloned()
}

/// Системный Tahoma по данным fontconfig (`fc-match -f '%{file}' Tahoma`).
///
/// Нужен, если файл называется иначе или лежит вне стандартных каталогов.
fn fc_match_tahoma() -> Option<PathBuf> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", "Tahoma"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    path.is_file().then_some(path)
}

/// Каталоги, в которых ищется файл шрифта.
pub fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = asset_font_dirs();
    for dir in user_font_dirs().into_iter().chain(system_font_dirs()) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs.retain(|dir| dir.is_dir());
    dirs
}

/// Найти файл шрифта в заданных каталогах: приоритет — `FONT_PRIORITY`.
pub fn find_font_file_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    for name in FONT_PRIORITY {
        for dir in dirs {
            if let Some(found) = find_file_named(dir, name, 0, 4) {
                return Some(found);
            }
        }
    }
    None
}

/// Найти шрифт интерфейса (или fallback) в системе. `MST_FONT_PATH`
/// переопределяет поиск (полезно для тестов и для шрифта, положенного рядом с
/// программой).
///
/// Порядок (имя комплекта — `wine_tahoma.ttf`, версия 0.96):
/// 1. `assets/fonts/wine_tahoma.ttf` рядом с бинарником или в рабочем каталоге,
///    затем `tahoma.ttf`/`tahomabd.ttf` (если пользователь положил их сам);
/// 2. `~/.local/share/fonts/tahoma/wine_tahoma.ttf`, `…/tahoma.ttf`,
///    `~/.fonts`;
/// 3. системные каталоги через `fc-match Tahoma` и `/usr/share/fonts`;
/// 4. fallback `DejaVuSans.ttf` / `LiberationSans-Regular.ttf`, иначе
///    встроенная копия Wine Tahoma ([`BUNDLED_FONT_BYTES`]) в `install_fonts`.
pub fn find_font_file() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("MST_FONT_PATH") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }

    // 1. Шрифт из комплекта MST: `wine_tahoma.ttf` рядом с бинарником или в cwd.
    for name in [BUNDLED_FONT_NAME, "tahoma.ttf", "tahomabd.ttf"] {
        let candidates: Vec<PathBuf> = asset_font_dirs()
            .iter()
            .map(|dir| dir.join(name))
            .collect();
        if let Some(found) = first_existing_font(&candidates) {
            return Some(found);
        }
    }

    // 2. Пользовательский Tahoma (~/.local/share/fonts/tahoma/…).
    let user_dirs = user_font_dirs();
    for name in [BUNDLED_FONT_NAME, "tahoma.ttf", "tahomabd.ttf"] {
        if let Some(found) = find_font_file_named_in(&user_dirs, name) {
            return Some(found);
        }
    }

    // 3. Системный Tahoma по данным fontconfig.
    if let Some(found) = fc_match_tahoma() {
        return Some(found);
    }

    // 4. Полный поиск (системные каталоги + резервные DejaVu/Liberation).
    if let Some(found) = find_font_file_in(&font_dirs()) {
        return Some(found);
    }

    // 5. Встроенный fallback egui (шрифт интерфейса не найден).
    None
}

/// Найти файл с именем `name` в списке каталогов (рекурсивно, без учёта регистра).
fn find_font_file_named_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    dirs.iter()
        .find_map(|dir| find_file_named(dir, name, 0, 4))
}
/// Рекурсивный поиск файла с именем `name` (без учёта регистра).
fn find_file_named(dir: &Path, name: &str, depth: usize, max_depth: usize) -> Option<PathBuf> {
    if depth > max_depth {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => subdirs.push(path),
            Ok(ft) if ft.is_file() => {
                let matches = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.eq_ignore_ascii_case(name))
                    .unwrap_or(false);
                if matches {
                    return Some(path);
                }
            }
            _ => {}
        }
    }
    subdirs.sort();
    subdirs
        .iter()
        .find_map(|sub| find_file_named(sub, name, depth + 1, max_depth))
}

/// Установить Tahoma (Wine Tahoma или fallback) как основной шрифт интерфейса.
///
/// Источники по порядку: файл из [`find_font_file`] (комплект
/// `assets/fonts/wine_tahoma.ttf`, пользовательский или системный Tahoma,
/// резервные DejaVu/Liberation), затем — **встроенная копия** свободного Wine
/// Tahoma ([`BUNDLED_FONT_BYTES`]). Поэтому `Some(...)` возвращается всегда, и
/// интерфейс никогда не падает на встроенные шрифты egui без Tahoma.
/// Базовые шрифты egui остаются в fallback-ах, чтобы отображались эмодзи и
/// редкие глифы.
pub fn install_fonts(ctx: &egui::Context) -> Option<String> {
    let (bytes, source) = match find_font_file().and_then(|path| {
        std::fs::read(&path)
            .ok()
            .map(|bytes| (bytes, path.display().to_string()))
    }) {
        Some(found) => found,
        // Одиночный бинарник без папки assets: берём встроенный Wine Tahoma.
        None => (
            BUNDLED_FONT_BYTES.to_vec(),
            format!("{BUNDLED_FONT_NAME} (встроенный, LGPL-2.1)"),
        ),
    };
    let name = "MST-WineTahoma".to_owned();
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, name);
    ctx.set_fonts(fonts);
    tracing::info!(font = %source, "установлен свободный шрифт интерфейса Wine Tahoma");
    Some(source)
}

/// Применить классическую тему и кегль основного текста.
pub fn apply(ctx: &egui::Context, body_size: f32) {
    let body = body_size.clamp(9.0, 28.0);
    let small = (body - 1.0).max(8.0);
    let visuals = win2000_visuals();
    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(body + 2.0, FontFamily::Proportional),
            ),
            (TextStyle::Body, FontId::new(body, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(body, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(small, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(small, FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = vec2(7.0, 6.0);
        style.spacing.button_padding = vec2(10.0, 4.0);
        style.spacing.interact_size = vec2(24.0, 20.0);
        style.spacing.combo_width = 150.0;
        style.spacing.window_margin = Margin::same(3);
        style.spacing.menu_margin = Margin::same(2);
        // Классическая полоса прокрутки Win2000: сплошная, 16 px, не прячется.
        style.spacing.scroll = win2000_scroll_style();
        style.animation_time = 0.0;
    });
    // Классическая тема светлая в любом системном оформлении.
    ctx.set_theme(egui::ThemePreference::Light);
}

/// Плоский классический стиль: серые панели, белые поля, нулевые радиусы.
pub fn win2000_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::light();
    v.dark_mode = false;
    v.override_text_color = Some(TEXT);
    v.weak_text_color = Some(BEVEL_DARK);
    v.panel_fill = FACE;
    v.window_fill = FACE;
    v.extreme_bg_color = FIELD_BG;
    v.text_edit_bg_color = Some(FIELD_BG);
    v.faint_bg_color = BEVEL_HILIGHT;
    v.code_bg_color = FIELD_BG;
    v.window_stroke = Stroke::new(1.0, BEVEL_DARK);
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow::NONE;
    v.window_highlight_topmost = false;
    v.selection.bg_fill = MENU_HILIGHT;
    v.selection.stroke = Stroke::new(1.0, TITLE_TEXT);
    v.hyperlink_color = Color32::from_rgb(0x00, 0x00, 0x80);
    v.slider_trailing_fill = false;
    v.striped = false;
    v.widgets = egui::style::Widgets {
        noninteractive: widget_visuals(FACE, BEVEL_SHADOW, TEXT),
        inactive: widget_visuals(FACE, BEVEL_SHADOW, TEXT),
        hovered: widget_visuals(BEVEL_HILIGHT, BEVEL_SHADOW, TEXT),
        active: widget_visuals(BEVEL_HILIGHT, BEVEL_DARK, TEXT),
        open: widget_visuals(FACE, BEVEL_SHADOW, TEXT),
    };
    v
}

fn widget_visuals(bg: Color32, border: Color32, text: Color32) -> egui::style::WidgetVisuals {
    egui::style::WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0, border),
        corner_radius: CornerRadius::ZERO,
        fg_stroke: Stroke::new(1.0, text),
        expansion: 0.0,
}
}
/// Нарисовать 1px-линию сверху/слева цветом `light`, снизу/справа — `dark`.
fn bevel_frame(painter: &egui::Painter, rect: Rect, light: Color32, dark: Color32) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let crisp = CornerRadius::ZERO;
    // низ и право (тёмные)
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left(), rect.bottom() - 1.0), rect.right_bottom()),
        crisp,
        dark,
    );
    painter.rect_filled(
        Rect::from_min_max(
            pos2(rect.right() - 1.0, rect.top() + 1.0),
            pos2(rect.right(), rect.bottom() - 1.0),
        ),
        crisp,
        dark,
    );
    // верх и лево (светлые)
    painter.rect_filled(
        Rect::from_min_max(rect.left_top(), pos2(rect.right(), rect.top() + 1.0)),
        crisp,
        light,
    );
    painter.rect_filled(
        Rect::from_min_max(
            pos2(rect.left(), rect.top() + 1.0),
            pos2(rect.left() + 1.0, rect.bottom() - 1.0),
        ),
        crisp,
        light,
    );
}


mod scroll;
mod widgets;
mod win2000;

pub use scroll::*;
pub use widgets::*;
pub use win2000::*;


#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, Sense, Vec2};

    /// Свободный Wine Tahoma из комплекта MST идёт первым, затем системный
    /// Tahoma пользователя и безопасные fallback-и (версия 0.96).
    #[test]
    fn font_priority_starts_with_bundled_wine_tahoma() {
        assert_eq!(BUNDLED_FONT_NAME, "wine_tahoma.ttf");
        assert_eq!(FONT_PRIORITY[0], BUNDLED_FONT_NAME);
        assert_eq!(FONT_PRIORITY[1], "tahoma.ttf");
        assert!(FONT_PRIORITY.contains(&"tahomabd.ttf"));
        assert!(FONT_PRIORITY.contains(&"DejaVuSans.ttf"));
        assert!(FONT_PRIORITY.contains(&"LiberationSans-Regular.ttf"));
    }

    /// Встроенная копия — валидный TrueType-шрифт, а не HTML-страница ошибки:
    /// магия `0x00010000`, таблица `glyf` и заметный размер (Wine Tahoma).
    #[test]
    fn bundled_wine_tahoma_is_a_valid_ttf() {
        assert!(
            BUNDLED_FONT_BYTES.len() > 100_000,
            "размер встроенного шрифта {} байт",
            BUNDLED_FONT_BYTES.len()
        );
        assert_eq!(
            &BUNDLED_FONT_BYTES[..4],
            &[0x00, 0x01, 0x00, 0x00],
            "встроенный файл не является TrueType-шрифтом"
        );
        let head = String::from_utf8_lossy(&BUNDLED_FONT_BYTES[..64]).to_lowercase();
        assert!(
            !head.contains("<!doctype") && !head.contains("<html"),
            "вместо шрифта встроена HTML-страница"
        );
        // Каталог таблиц TTF лежит в первых 1 КБ — там обязательна `glyf`.
        let tables = &BUNDLED_FONT_BYTES[..1024.min(BUNDLED_FONT_BYTES.len())];
        assert!(
            tables.windows(4).any(|window| window == b"glyf"),
            "в TrueType-шрифте нет таблицы glyf"
        );
    }

    #[test]
    fn font_search_prefers_wine_tahoma_over_fallback_in_same_dir() {
        let base = std::env::temp_dir().join("mst-theme-font-test");
        let _ = std::fs::remove_dir_all(&base);
        let sub = base.join("truetype/fonts");
        std::fs::create_dir_all(&sub).unwrap();
        for name in FONT_PRIORITY {
            std::fs::write(sub.join(name), b"fake-font").unwrap();
        }
        let found = find_font_file_in(std::slice::from_ref(&base)).expect("font found");
        assert!(found.ends_with(BUNDLED_FONT_NAME), "found {found:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Функция выбора находит `wine_tahoma.ttf` по заданному пути и пропускает
    /// отсутствующие кандидаты (версия 0.81; имя файла — с 0.96).
    #[test]
    fn first_existing_font_finds_wine_tahoma_and_skips_missing_paths() {
        let base = std::env::temp_dir().join(format!(
            "mst-font-first-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let tahoma = base.join(BUNDLED_FONT_NAME);
        std::fs::write(&tahoma, b"fake-wine-tahoma").unwrap();

        let candidates = [
            base.join("missing.ttf"),
            tahoma.clone(),
            base.join("DejaVuSans.ttf"),
        ];
        assert_eq!(first_existing_font(&candidates), Some(tahoma.clone()));

        // Если Wine Tahoma нет, первый существующий fallback находится корректно.
        let fallback = base.join("DejaVuSans.ttf");
        std::fs::write(&fallback, b"fake-dejavu").unwrap();
        assert_eq!(
            first_existing_font(&[base.join("missing.ttf"), fallback.clone()]),
            Some(fallback)
        );
        // Совсем нет файлов — None (тогда `install_fonts` берёт встроенный Wine Tahoma).
        assert_eq!(first_existing_font(&[base.join("absent.ttf")]), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Если `wine_tahoma.ttf` отсутствует, поиск откатывается на DejaVuSans.ttf.
    #[test]
    fn font_search_falls_back_when_wine_tahoma_is_absent() {
        let base = std::env::temp_dir().join(format!(
            "mst-font-fallback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("DejaVuSans.ttf"), b"fake-dejavu").unwrap();

        let found = find_font_file_in(std::slice::from_ref(&base)).expect("fallback найден");
        assert!(
            found.ends_with("DejaVuSans.ttf"),
            "ожидался fallback, найден {found:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn alpha_scales_the_base_colour() {
        assert_eq!(with_alpha(TEXT, 1.0), TEXT);
        let half = with_alpha(TEXT, 0.5);
        assert_eq!(half.a(), 128);
        assert_eq!(with_alpha(TEXT, 0.0).a(), 0);
        // Значение вне диапазона обрезается.
        assert_eq!(with_alpha(TEXT, 2.0), TEXT);
    }

    #[test]
    fn visuals_are_classic_win2000() {
        let v = win2000_visuals();
        assert_eq!(v.panel_fill, FACE);
        assert_eq!(v.window_corner_radius, CornerRadius::ZERO);
        assert_eq!(v.widgets.inactive.corner_radius, CornerRadius::ZERO);
        assert_eq!(v.widgets.inactive.bg_fill, FACE);
        assert_eq!(v.extreme_bg_color, FIELD_BG);
        assert_eq!(v.window_shadow, Shadow::NONE);
        assert!(!v.dark_mode);
    }

    #[test]
    fn palette_matches_the_specification() {
        assert_eq!(FACE, Color32::from_rgb(0xD4, 0xD0, 0xC8));
        assert_eq!(TITLE_ACTIVE_LEFT, Color32::from_rgb(0x0A, 0x24, 0x6A));
        assert_eq!(TITLE_ACTIVE_RIGHT, Color32::from_rgb(0xA6, 0xCA, 0xF0));
        assert_eq!(BEVEL_LIGHT, Color32::from_rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(BEVEL_HILIGHT, Color32::from_rgb(0xDF, 0xDF, 0xDF));
        assert_eq!(BEVEL_SHADOW, Color32::from_rgb(0x80, 0x80, 0x80));
        assert_eq!(BEVEL_DARK, Color32::from_rgb(0x40, 0x40, 0x40));
        assert_eq!(FIELD_BG, Color32::WHITE);
        assert_eq!(TEXT, Color32::BLACK);
    }

    /// Внешняя рамка окон стала толще и контрастнее: 6 px с чередованием
    /// светлых (`#FFFFFF`, `#DFDFDF`) и тёмных (`#000000`, `#808080`) граней.
    #[test]
    fn window_border_is_thick_and_high_contrast() {
        assert!((WINDOW_BORDER_THICKNESS - 6.0).abs() < 1e-3);
        assert_eq!(WINDOW_EDGE_DARK, Color32::BLACK);
        assert_eq!(BEVEL_LIGHT, Color32::WHITE);
        assert_eq!(BEVEL_HILIGHT, Color32::from_rgb(0xDF, 0xDF, 0xDF));
        assert_eq!(BEVEL_SHADOW, Color32::from_rgb(0x80, 0x80, 0x80));
        egui::__run_test_ui(|ui| {
            let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 120.0));
            window_border(ui.painter(), rect);
            // Крошечный прямоугольник не паникует (слои просто пропускаются).
            window_border(ui.painter(), Rect::from_min_size(Pos2::ZERO, vec2(3.0, 3.0)));
        });
    }

    #[test]
    fn label_for_falls_back_to_dash() {
        let opts = [("en", "Английский"), ("ru", "Русский")];
        assert_eq!(label_for("ru", &opts), "Русский");
        assert_eq!(label_for("ja", &opts), "—");
    }

    #[test]
    fn resize_zones_cover_edges_and_corners() {
        use egui::viewport::ResizeDirection as Dir;
        let outer = Rect::from_min_size(pos2(0.0, 0.0), vec2(440.0, 400.0));
        let zones = resize_zones(outer, RESIZE_BORDER, RESIZE_CORNER);
        assert_eq!(zones.len(), 8);
        assert_eq!(
            resize_direction_at(outer, pos2(2.0, 2.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::NorthWest)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(438.0, 2.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::NorthEast)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(2.0, 398.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::SouthWest)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(438.0, 398.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::SouthEast)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(220.0, 1.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::North)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(220.0, 399.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::South)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(1.0, 200.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::West)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(439.0, 200.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::East)
        );
        assert_eq!(
            resize_direction_at(outer, outer.center(), RESIZE_BORDER, RESIZE_CORNER),
            None
        );
        for (i, a) in zones.iter().enumerate() {
            for b in &zones[i + 1..] {
                assert_ne!(a.direction, b.direction, "зоны не должны повторяться");
            }
            assert!(a.rect.width() > 0.0 && a.rect.height() > 0.0);
        }
    }

    /// Рамки ресайза стали толще: край — 10 px, угол — квадрат 16×16, поэтому
    /// курсор ловится даже при неточном наведении.
    #[test]
    fn resize_zones_are_comfortable_to_hit() {
        use egui::viewport::ResizeDirection as Dir;
        assert_eq!(RESIZE_BORDER, 10.0);
        assert_eq!(RESIZE_CORNER, 16.0);

        let outer = Rect::from_min_size(pos2(0.0, 0.0), vec2(440.0, 400.0));
        let zones = resize_zones(outer, RESIZE_BORDER, RESIZE_CORNER);
        for zone in &zones {
            match zone.direction {
                Dir::NorthWest | Dir::NorthEast | Dir::SouthWest | Dir::SouthEast => {
                    assert!(
                        zone.rect.width() >= RESIZE_CORNER && zone.rect.height() >= RESIZE_CORNER,
                        "угол меньше {RESIZE_CORNER} px: {:?}",
                        zone.rect
                    );
                }
                _ => {
                    let thin = zone.rect.width().min(zone.rect.height());
                    assert!(
                        (thin - RESIZE_BORDER).abs() < 1e-3,
                        "край не {RESIZE_BORDER} px: {:?}",
                        zone.rect
                    );
                }
            }
        }
        // Точка в 9 px от края — всё ещё край (было бы «мимо» при 5 px).
        assert_eq!(
            resize_direction_at(outer, pos2(220.0, 9.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::North)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(9.0, 200.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::West)
        );
        // 14 px от угла — попадание в угол, 20 px — уже нет.
        assert_eq!(
            resize_direction_at(outer, pos2(14.0, 14.0), RESIZE_BORDER, RESIZE_CORNER),
            Some(Dir::NorthWest)
        );
        assert_eq!(
            resize_direction_at(outer, pos2(20.0, 20.0), RESIZE_BORDER, RESIZE_CORNER),
            None
        );
    }

    /// Ресайз-грип: 16×16 в правом нижнем углу, рисуется без окна, на очень
    /// маленьком окне не появляется.
    #[test]
    fn resize_grip_sits_in_the_bottom_right_corner() {
        let outer = Rect::from_min_size(pos2(10.0, 20.0), vec2(440.0, 400.0));
        let grip = resize_grip_rect(outer).expect("грип в обычном окне");
        assert!((grip.width() - RESIZE_GRIP).abs() < 1e-3, "grip: {grip:?}");
        assert!((grip.height() - RESIZE_GRIP).abs() < 1e-3, "grip: {grip:?}");
        assert_eq!(grip.right_bottom(), outer.right_bottom());
        assert!(outer.contains_rect(grip));
        // Маленькое окно — грипа нет, чтобы он не съел всё окно.
        let tiny = Rect::from_min_size(pos2(0.0, 0.0), vec2(6.0, 6.0));
        assert_eq!(resize_grip_rect(tiny), None);

        egui::__run_test_ui(|ui| {
            let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(64.0, 48.0));
            paint_resize_grip(ui.painter(), rect);
            window_border(ui.painter(), rect);
        });
    }

    /// Единая геометрия трёх кнопок заголовка: `_`, `□`, `×` справа, без
    /// перекрытий и выхода за границу (версия 0.64).
    #[test]
    fn window_title_buttons_are_three_and_right_aligned() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 22.0));
        let (minimize, maximize, close) = window_title_buttons(area);
        for rect in [minimize, maximize, close] {
            assert_eq!(rect.size(), vec2(TITLE_BUTTON_SIZE, TITLE_BUTTON_SIZE));
            assert!(area.contains_rect(rect), "кнопка вне заголовка: {rect:?}");
        }
        assert!(close.right() <= area.right());
        assert!((close.right() - (area.right() - 3.0)).abs() < 1e-3);
        assert!(minimize.right() < maximize.left());
        assert!(maximize.right() < close.left());
    }

    #[test]
    fn window_glyphs_render_headless() {
        egui::__run_test_ui(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            for glyph in [
                WindowGlyph::Minimize,
                WindowGlyph::Maximize,
                WindowGlyph::Restore,
                WindowGlyph::Close,
            ] {
                window_button(ui.painter(), rect, false, glyph);
                window_button(ui.painter(), rect, true, glyph);
            }
        });
    }

    /// Единый заголовок модальных окон рисуется без окна и возвращает действие.
    #[test]
    fn modal_title_bar_renders_headless() {
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            let action = modal_title_bar(ui, "О программе MST", 22.0);
            // Без ввода клика и перетаскивания действия пустые.
            assert!(!action.close_clicked);
            assert_eq!(action.drag_delta, Vec2::ZERO);
        });
    }

    /// Индикатор состояния рисуется без окна и не паникует.
    #[test]
    fn status_dot_renders_headless() {
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            let center = pos2(10.0, 10.0);
            status_dot(ui.painter(), center, 6.0, true);
            status_dot(ui.painter(), center, 6.0, false);
            assert_eq!(STATUS_DOT_GREEN, Color32::from_rgb(0x00, 0xA8, 0x00));
            assert_eq!(STATUS_DOT_RED, Color32::from_rgb(0xC8, 0x00, 0x00));
        });
    }

    #[test]
    fn theme_can_be_applied_to_a_context() {
        let ctx = egui::Context::default();
        apply(&ctx, 14.0);
        let style = ctx.style_of(egui::Theme::Light);
        assert_eq!(style.visuals.panel_fill, FACE);
        let body = style
            .text_styles
            .get(&TextStyle::Body)
            .cloned()
            .expect("body font");
        assert!((body.size - 14.0).abs() < f32::EPSILON);
    }

    #[test]
    fn classic_widgets_render_headless() {
        // `__run_test_ui` прогоняет один кадр egui без окна и GPU: если
        // кастомные виджеты (фаски, меню, поля) паникуют на раскладке —
        // тест упадёт.
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            let _ = button(ui, "OK");
            let _ = button_enabled(ui, "Отмена", false);
            let mut checked = true;
            let _ = checkbox(ui, &mut checked, "Поверх всех окон");
            let mut text = String::from("MST");
            let _ = text_edit(ui, &mut text, 120.0, false, "подсказка");
            separator(ui);
            group_box(ui, "Группа", |ui| {
                ui.label("содержимое");
            });
            output_box_with_alpha(ui, 1.0, |ui| {
                ui.label("текст перевода");
            });
            let _ = menu_item(ui, "Пункт", true);
            let _ = menu_item_checked(ui, "Флажок", Some(true), true);
            menu_separator(ui);
            let _ = tab(ui, "Языки", true);
            let opts = [("en", "Английский"), ("ru", "Русский")];
            assert_eq!(combo(ui, "test-combo", 120.0, "Английский", &opts), None);
        });
    }

    /// Раскрытый список комбо-бокса прокручивается тем же классическим
    /// скроллбаром Win2000, высота списка ограничена (версия 0.63.1).
    #[test]
    fn combo_uses_the_classic_scrollbar() {
        let heights = [COMBO_MAX_HEIGHT];
        assert!(
            heights[0] >= 160.0,
            "высота списка {} слишком мала",
            heights[0]
        );
        let style = win2000_scroll_style();
        assert_eq!(style.bar_width, SCROLLBAR_WIDTH);
        assert!(!style.floating);
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            let opts = [("en", "Английский"), ("ru", "Русский")];
            assert_eq!(
                combo(ui, "test-combo-style", 120.0, "Русский", &opts),
                None
            );
        });
    }

    /// Полоса прокрутки Win2000: сплошная (не прячется), 16 px, минимальный
    /// бегунок 20 px, без скруглений (их берут из визуальных стилей виджетов).
    #[test]
    fn scroll_style_is_classic_win2000() {
        let style = win2000_scroll_style();
        assert!(!style.floating, "полоса не должна прятаться до наведения");
        assert_eq!(style.bar_width, 16.0);
        assert_eq!(style.handle_min_length, 20.0);
        assert_eq!(style.bar_inner_margin, 0.0);
        assert_eq!(style.bar_outer_margin, 0.0);
        assert_eq!(
            win2000_visuals().widgets.inactive.corner_radius,
            CornerRadius::ZERO
        );
        // Стиль и отступы реально применяются темой.
        let ctx = egui::Context::default();
        apply(&ctx, 13.0);
        let applied = ctx.style_of(egui::Theme::Light);
        assert!(!applied.spacing.scroll.floating);
        assert_eq!(applied.spacing.scroll.bar_width, SCROLLBAR_WIDTH);
        assert_eq!(applied.spacing.item_spacing, vec2(7.0, 6.0));
        assert_eq!(applied.spacing.button_padding, vec2(10.0, 4.0));
    }

    /// Геометрия полосы: стрелки `16×16`, дорожка между ними, бегунок не короче
    /// 20 px и не выходит за дорожку; в начале он сверху, в конце — снизу.
    #[test]
    fn scroll_geometry_keeps_the_handle_inside_the_track() {
        let bar = Rect::from_min_size(pos2(0.0, 0.0), vec2(16.0, 200.0));
        let (up, down, track, thumb) = scroll_geometry(bar, 0.0, 100.0, 400.0);
        assert_eq!(up.size(), vec2(16.0, 16.0));
        assert_eq!(down.size(), vec2(16.0, 16.0));
        assert!((track.height() - 168.0).abs() < 1e-3, "track = {track:?}");
        assert!(thumb.height() >= SCROLLBAR_HANDLE_MIN);
        assert!(
            (thumb.top() - track.top()).abs() < 0.01,
            "бегунок не в начале"
        );
        let (_, _, _, bottom) = scroll_geometry(bar, 300.0, 100.0, 400.0);
        assert!(
            (bottom.bottom() - track.bottom()).abs() < 0.01,
            "бегунок не в конце"
        );
        // Всё содержимое видно — бегунок занимает всю дорожку.
        let (_, _, _, full) = scroll_geometry(bar, 0.0, 400.0, 400.0);
        assert!((full.height() - track.height()).abs() < 0.01);
        // Отрисовка стрелок без окна не паникует.
        egui::__run_test_ui(|ui| {
            scroll_arrow(ui.painter(), up, false, true);
            scroll_arrow(ui.painter(), down, true, false);
        });
    }

    /// Перетаскивание бегунка (0.97.1): смещение мыши переводится в прокрутку
    /// контента, поэтому полный свободный ход дорожки
    /// (`track_height - thumb_height`) даёт ровно `content - viewport`, а
    /// нулевое смещение — `0.0`.
    #[test]
    fn scroll_drag_delta_maps_the_whole_track_to_the_content() {
        let (track_height, thumb_height, viewport, content) = (168.0, 40.0, 100.0, 400.0);
        let free = track_height - thumb_height;
        let max_offset = content - viewport;
        assert_eq!(
            scroll_drag_delta(0.0, track_height, thumb_height, viewport, content),
            0.0
        );
        assert!(
            (scroll_drag_delta(free, track_height, thumb_height, viewport, content) - max_offset)
                .abs()
                < 1e-3,
            "полный ход дорожки должен прокручивать до конца"
        );
        assert!(
            (scroll_drag_delta(
                free * 0.5,
                track_height,
                thumb_height,
                viewport,
                content
            ) - max_offset * 0.5)
                .abs()
                < 1e-3,
            "половина дорожки — половина прокрутки"
        );
        // Содержимое целиком видно — прокручивать некуда.
        assert_eq!(
            scroll_drag_delta(30.0, track_height, thumb_height, 400.0, 400.0),
            0.0
        );
        // Вырожденная дорожка (бегунок во всю дорожку) не даёт NaN/∞.
        let tiny = scroll_drag_delta(10.0, 20.0, 20.0, viewport, content);
        assert!(tiny.is_finite() && tiny > 0.0, "delta = {tiny}");
    }

    /// Клик по дорожке листает страницу `viewport * 0.85` и не выходит за
    /// пределы прокрутки (0.97.1).
    #[test]
    fn scroll_page_offset_moves_one_page_and_stays_in_range() {
        assert_eq!(SCROLL_PAGE, 0.85);
        let (viewport, content) = (100.0, 400.0);
        assert!((scroll_page_offset(0.0, viewport, content, false) - 85.0).abs() < 1e-3);
        assert!((scroll_page_offset(300.0, viewport, content, true) - 215.0).abs() < 1e-3);
        // Вверх от нуля и вниз от конца — по границам, без переполнения.
        assert_eq!(scroll_page_offset(0.0, viewport, content, true), 0.0);
        assert_eq!(scroll_page_offset(300.0, viewport, content, false), 300.0);
        // Короткое содержимое — прокрутки нет.
        assert_eq!(scroll_page_offset(0.0, viewport, viewport, false), 0.0);
    }

    /// Классическая область прокрутки рисуется без окна и не паникует.
    #[test]
    fn scroll_area_renders_headless() {
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            let bar = scroll_area(ui, "mst-test-scroll", Some(120.0), false, |ui| {
                // Без загруженных шрифтов (headless) высота строк нулевая, поэтому
                // содержимое задаётся явно: 600 px против области 120 px.
                let _ = ui.allocate_exact_size(vec2(40.0, 600.0), Sense::hover());
                for i in 0..40 {
                    ui.label(format!("строка {i}"));
                }
            });
            // Полоса нужна — прямоугольник известен и шириной ровно
            // SCROLLBAR_WIDTH (16 px) справа от области.
            let bar = bar.expect("полоса прокрутки должна быть нарисована");
            assert!((bar.width() - SCROLLBAR_WIDTH).abs() < 1e-3, "bar = {bar:?}");
            assert!(bar.height() > 0.0);
        });
    }

    /// Подсказка Win2000: светло-жёлтый фон #FFFFE1, чёрная рамка 1 px,
    /// нулевое скругление и чёрный текст (версия 0.8).
    #[test]
    fn tooltip_uses_classic_win2000_colors() {
        assert_eq!(TOOLTIP_BG, Color32::from_rgb(255, 255, 225));
        assert_eq!(TOOLTIP_BG, Color32::from_rgb(0xFF, 0xFF, 0xE1));
        assert_eq!(TOOLTIP_BORDER, Color32::BLACK);
        let frame = win2000_tooltip_frame();
        assert_eq!(frame.fill, TOOLTIP_BG);
        assert_eq!(frame.stroke.color, Color32::BLACK);
        assert_eq!(frame.stroke.width, 1.0);
        assert_eq!(frame.corner_radius, CornerRadius::ZERO);
        assert_eq!(frame.inner_margin, Margin::same(3));
    }


    /// Подсказка рисуется без окна и не паникует.
    #[test]
    fn tooltip_renders_headless() {
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            let response = button(ui, "OK");
            tooltip(response, "Подсказка Win2000");
        });
    }


    /// Векторные стрелки и пустая квадратная кнопка рисуются без окна.
    #[test]
    fn vector_arrows_render_headless() {
        egui::__run_test_ui(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 12.0), Sense::hover());
            paint_swap_arrows(ui.painter(), rect, TEXT);
            let response = square_button(ui, 22.0, true);
            paint_swap_arrows(ui.painter(), response.rect.shrink(4.0), TEXT);
        });
    }
}
