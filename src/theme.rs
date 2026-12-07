//! Классическая тема оформления Windows 2000 и шрифт Tahoma для интерфейса MST.
//!
//! Windows 2000 / Classic рисует «объёмные» двойные фаски: выпуклые панели и
//! кнопки (светлые верх/лево, тёмные низ/право) и вдавленные поля ввода
//! (инвертированные фаски). Здесь собраны палитра, загрузка шрифта и
//! небольшие виджеты, которые рисуют такие фаски вручную — egui по умолчанию
//! рисует современные скруглённые формы.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout,
    Margin, Pos2, Rect, Sense, Shadow, Stroke, StrokeKind, TextStyle, UiBuilder, Vec2, pos2, vec2,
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

/// Имена шрифтов в порядке приоритета: Tahoma, затем безопасные fallback-и с
/// поддержкой кириллицы и латиницы.
pub const FONT_PRIORITY: [&str; 4] = [
    "tahoma.ttf",
    "tahomabd.ttf",
    "DejaVuSans.ttf",
    "LiberationSans-Regular.ttf",
];

/// Варианты кегля текста перевода из настроек.
pub const FONT_SIZES: [f32; 4] = [11.0, 12.0, 14.0, 16.0];

/// Базовый кегль элементов интерфейса (Tahoma, как в Windows 2000).
pub const UI_FONT_SIZE: f32 = 13.0;

/// Умножить альфу цвета на `alpha` (0..=1) — «прозрачность окна/оверлея».
pub fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let a = (color.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

/// Каталоги `assets/fonts` рядом с запущенным бинарником и в рабочей директории.
///
/// Они проверяются первыми: `assets/fonts/tahoma.ttf` из поставки MST имеет
/// приоритет над системными шрифтами (версия 0.81).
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

/// Найти `tahoma.ttf` (или fallback) в системе. `MST_FONT_PATH` переопределяет
/// поиск (полезно для тестов и для шрифта, положенного рядом с программой).
///
/// Порядок (версия 0.81):
/// 1. `assets/fonts/tahoma.ttf` рядом с бинарником или в рабочем каталоге;
/// 2. `~/.local/share/fonts/tahoma/tahoma.ttf`, `~/.local/share/fonts/tahoma.ttf`,
///    `~/.fonts`;
/// 3. системные каталоги через `fc-match Tahoma` и `/usr/share/fonts`;
/// 4. fallback `DejaVuSans.ttf` / `LiberationSans-Regular.ttf`, иначе
///    встроенные шрифты egui.
pub fn find_font_file() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("MST_FONT_PATH") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }

    // 1. Шрифт из комплекта MST: assets/fonts рядом с бинарником или в cwd.
    for name in ["tahoma.ttf", "tahomabd.ttf"] {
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
    for name in ["tahoma.ttf", "tahomabd.ttf"] {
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

/// Установить Tahoma (или fallback) как основной шрифт интерфейса.
///
/// Возвращает путь к использованному файлу (`None` — остались встроенные
/// шрифты egui). Базовые шрифты остаются в списке fallback-ов, поэтому
/// эмодзи и редкие глифы продолжают отображаться.
pub fn install_fonts(ctx: &egui::Context) -> Option<String> {
    let path = find_font_file()?;
    let bytes = std::fs::read(&path).ok()?;
    let name = "MST-Tahoma".to_owned();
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
    tracing::info!(font = %path.display(), "установлен шрифт интерфейса");
    Some(path.display().to_string())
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

/// Классическая двойная фаска: `raised = true` — выпуклая, `false` — вдавленная.
pub fn bevel(painter: &egui::Painter, rect: Rect, raised: bool) {
    let (tl_outer, tl_inner, br_outer, br_inner) = if raised {
        (BEVEL_HILIGHT, BEVEL_LIGHT, BEVEL_DARK, BEVEL_SHADOW)
    } else {
        (BEVEL_DARK, BEVEL_SHADOW, BEVEL_HILIGHT, BEVEL_LIGHT)
    };
    bevel_frame(painter, rect, tl_outer, br_outer);
    bevel_frame(painter, rect.shrink(1.0), tl_inner, br_inner);
}

/// Крестик кнопки закрытия (чтобы не зависеть от наличия глифа в шрифте).
pub fn cross(painter: &egui::Painter, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    painter.line_segment([rect.left_top(), rect.right_bottom()], stroke);
    painter.line_segment([rect.right_top(), rect.left_bottom()], stroke);
}

/// Галочка чекбокса.
pub fn check_mark(painter: &egui::Painter, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    let a = pos2(
        rect.left() + rect.width() * 0.15,
        rect.top() + rect.height() * 0.55,
    );
    let b = pos2(
        rect.left() + rect.width() * 0.42,
        rect.bottom() - rect.height() * 0.15,
    );
    let c = pos2(
        rect.right() - rect.width() * 0.08,
        rect.top() + rect.height() * 0.15,
    );
    painter.line_segment([a, b], stroke);
    painter.line_segment([b, c], stroke);
}

/// Квадратная кнопка с фаской и смещением текста при нажатии.
pub fn button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    button_enabled(ui, label, true)
}

/// Рамка всплывающей подсказки Windows 2000.
///
/// Светло-жёлтый фон `#FFFFE1`, тонкая чёрная рамка 1 px, чёрный текст Tahoma,
/// нулевое скругление (версия 0.8).
pub fn win2000_tooltip_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(TOOLTIP_BG)
        .stroke(Stroke::new(1.0, TOOLTIP_BORDER))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(3))
}

/// Показать всплывающую подсказку в стиле Windows 2000.
///
/// egui использует один `window_fill` и для меню, и для подсказок, поэтому
/// подсказка рисуется собственным popup-фреймом [`win2000_tooltip_frame`] —
/// меню остаются серыми, а подсказка получает классический жёлтый фон.
/// Возвращает исходный [`egui::Response`], поэтому вызов можно объединять в
/// цепочку: `theme::tooltip(theme::button(ui, "…"), "…").clicked()`.
pub fn tooltip(response: egui::Response, text: impl Into<String>) -> egui::Response {
    let text = text.into();
    let mut tooltip = egui::containers::Tooltip::for_widget(&response).at_pointer();
    tooltip.popup = tooltip
        .popup
        .open(response.hovered())
        .frame(win2000_tooltip_frame());
    tooltip.show(|ui| {
        ui.label(egui::RichText::new(text).color(TEXT));
    });
    response
}

/// Нарисовать одну горизонтальную стрелку по целым пикселям.
fn paint_horizontal_arrow(
    painter: &egui::Painter,
    rect: Rect,
    color: Color32,
    rightward: bool,
) {
    let y = rect.center().y.round();
    let left = rect.left().round() + 1.0;
    let right = rect.right().round() - 1.0;
    if right - left < 4.0 {
        return;
    }
    let head = (rect.height().round() * 0.5).clamp(4.0, 8.0).min(right - left);
    let (start, base, tip) = if rightward {
        (left, right - head, right)
    } else {
        (right, left + head, left)
    };
    painter.line_segment([pos2(start, y), pos2(base, y)], Stroke::new(1.0, color));
    painter.add(egui::Shape::convex_polygon(
        vec![
            pos2(tip, y),
            pos2(base, y - head * 0.5),
            pos2(base, y + head * 0.5),
        ],
        color,
        Stroke::NONE,
    ));
}

/// Чёткая векторная стрелка вправо `->` вместо Unicode `→` (версия 0.82).
///
/// Tahoma не содержит U+2192, поэтому стрелка рисуется `egui::Painter`
/// (линия + залитый треугольник) строго по целым пикселям.
pub fn paint_right_arrow(painter: &egui::Painter, rect: Rect, color: Color32) {
    paint_horizontal_arrow(painter, rect, color, true);
}

/// Две встречные стрелки `->` / `<-` для кнопки обмена языков (версия 0.82).
pub fn paint_swap_arrows(painter: &egui::Painter, rect: Rect, color: Color32) {
    let mid = rect.center().y.round();
    let gap = 2.0;
    let half = ((rect.height() - gap) * 0.5).max(4.0);
    let top = Rect::from_min_max(
        pos2(rect.left(), mid - gap * 0.5 - half),
        pos2(rect.right(), mid - gap * 0.5),
    );
    let bottom = Rect::from_min_max(
        pos2(rect.left(), mid + gap * 0.5),
        pos2(rect.right(), mid + gap * 0.5 + half),
    );
    paint_horizontal_arrow(painter, top, color, true);
    paint_horizontal_arrow(painter, bottom, color, false);
}

/// Пустая квадратная кнопка Win2000 с 3D-фаской (для векторной иконки).
///
/// Возвращает [`egui::Response`]; содержимое (стрелки) рисует вызывающий код
/// через `ui.painter()`, добавляя смещение 1 px при нажатии.
pub fn square_button(ui: &mut egui::Ui, side: f32, enabled: bool) -> egui::Response {
    let size = vec2(side.max(16.0), ui.spacing().interact_size.y.max(side));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let pressed = enabled && response.is_pointer_button_down_on();
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, FACE);
        bevel(painter, rect, !pressed);
    }
    response
}

/// Кнопка с поддержкой выключенного состояния.
pub fn button_enabled(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let size = {
        // Внутренние поля кнопки (`button_padding` = [10, 4]) не дают тексту
        // касаться 3D-фасок.
        let padding = ui.spacing().button_padding;
        vec2(
            galley.size().x + padding.x * 2.0,
            galley.size().y + padding.y * 2.0,
        )
        .max(ui.spacing().interact_size)
    };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let pressed = enabled && response.is_pointer_button_down_on();
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, FACE);
        bevel(painter, rect, !pressed);
        let color = if enabled { TEXT } else { BEVEL_SHADOW };
        let offset = if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
        let pos = rect.center() - galley.size() * 0.5 + offset;
        painter.galley(pos, galley, color);
    }
    response
}
/// Классический чекбокс (белый вдавленный квадрат + галочка).
pub fn checkbox(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> egui::Response {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let box_side = 13.0;
    let gap = 6.0;
    let height = galley.size().y.max(box_side) + 2.0;
    let width = box_side + gap + galley.size().x;
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let box_rect = Rect::from_center_size(
            pos2(rect.left() + box_side * 0.5, rect.center().y),
            Vec2::splat(box_side),
        );
        let painter = ui.painter();
        painter.rect_filled(box_rect, CornerRadius::ZERO, FIELD_BG);
        bevel(painter, box_rect, false);
        if *checked {
            check_mark(painter, box_rect.shrink(2.0), TEXT);
        }
        painter.galley(
            pos2(box_rect.right() + gap, rect.center().y - galley.size().y * 0.5),
            galley,
            TEXT,
        );
    }
    response
}

/// Текстовое поле с вдавленной фаской на белом фоне.
pub fn text_edit(
    ui: &mut egui::Ui,
    text: &mut String,
    width: f32,
    password: bool,
    hint: &str,
) -> egui::Response {
    let height = ui.spacing().interact_size.y.max(20.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, FIELD_BG);
    bevel(ui.painter(), rect, false);
    let inner = rect.shrink(3.0);
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            let mut edit = egui::TextEdit::singleline(text)
                .frame(egui::Frame::NONE)
                .hint_text(hint)
                .desired_width(inner.width())
                .font(TextStyle::Body);
            if password {
                edit = edit.password(true);
            }
            ui.add(edit)
        },
    )
    .inner
}

/// Горизонтальный разделитель в стиле Windows (тёмная + светлая линии).
pub fn separator(ui: &mut egui::Ui) {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 2.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(
        Rect::from_min_max(rect.left_top(), pos2(rect.right(), rect.top() + 1.0)),
        CornerRadius::ZERO,
        BEVEL_SHADOW,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left(), rect.top() + 1.0), rect.right_bottom()),
        CornerRadius::ZERO,
        BEVEL_LIGHT,
    );
}

/// Вертикальный разделитель для строк из горизонтальных элементов.
pub fn separator_vertical(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(2.0, 16.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(
        Rect::from_min_max(rect.left_top(), pos2(rect.left() + 1.0, rect.bottom())),
        CornerRadius::ZERO,
        BEVEL_SHADOW,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left() + 1.0, rect.top()), rect.right_bottom()),
        CornerRadius::ZERO,
        BEVEL_LIGHT,
    );
}

/// Вдавленная прямоугольная рамка (используется как «етчед» группы).
fn etched_rect(painter: &egui::Painter, rect: Rect) {
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, BEVEL_SHADOW),
        StrokeKind::Inside,
    );
    painter.rect_stroke(
        rect.shrink(1.0),
        CornerRadius::ZERO,
        Stroke::new(1.0, BEVEL_LIGHT),
        StrokeKind::Inside,
    );
}

/// Группа настроек с заголовком и вдавленной рамкой.
pub fn group_box(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let frame = egui::Frame::NONE.inner_margin(Margin {
        left: 9,
        right: 9,
        top: 4,
        bottom: 7,
    });
    let response = frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width().max(1.0));
        let size = TextStyle::Body.resolve(ui.style()).size;
        ui.label(egui::RichText::new(title).size(size));
        ui.add_space(3.0);
        add_contents(ui);
    });
    etched_rect(ui.painter(), response.response.rect);
}

/// Белая «утопленная» область вывода текста (OCR / перевод / история).
///
/// Область растягивается на всю доступную высоту родителя (версия 0.63.1):
/// когда блоки «OCR» и «История» скрыты, белое поле «Перевод» заполняет окно,
/// а под ним не остаётся пустого серого пространства.
pub fn output_box(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let fill_height = ui.available_height();
    let frame = egui::Frame::NONE
        .fill(FIELD_BG)
        .inner_margin(Margin::same(4));
    let response = frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width().max(1.0));
        if fill_height.is_finite() && fill_height > 16.0 {
            // 4 px внутреннего отступа сверху и снизу у вдавленной рамки.
            ui.set_min_height((fill_height - 8.0).max(1.0));
        }
        add_contents(ui);
    });
    bevel(ui.painter(), response.response.rect, false);
}

// ---------------------------------------------------------------------------
// Классическая полоса прокрутки Windows 2000
// ---------------------------------------------------------------------------

/// Ширина вертикальной полосы прокрутки Win2000 (точки).
pub const SCROLLBAR_WIDTH: f32 = 16.0;
/// Минимальная длина ползунка (точки) — его всегда можно ухватить мышью.
pub const SCROLLBAR_HANDLE_MIN: f32 = 20.0;
/// Сторона квадратной кнопки со стрелкой `▲` / `▼` (точки).
pub const SCROLLBAR_ARROW: f32 = 16.0;
/// Шаг прокрутки при клике по стрелке (точки).
pub const SCROLL_STEP: f32 = 24.0;
/// Светло-серая дорожка прокрутки Win2000.
pub const SCROLL_TRACK: Color32 = Color32::from_rgb(0xEF, 0xEF, 0xEF);
/// Второй тон дорожки — лёгкая вдавленная грань у текста.
pub const SCROLL_TRACK_EDGE: Color32 = BEVEL_HILIGHT;

/// Стиль прокрутки Win2000: полоса занимает место и не прячется до наведения.
///
/// `floating = false` — дорожка не «всплывает» над текстом и не исчезает: она
/// явно видна всегда, когда содержимое выше области. Скругления берутся из
/// визуальных стилей виджетов (там `corner_radius` нулевой), поэтому полоса
/// остаётся строго прямоугольной.
pub fn win2000_scroll_style() -> egui::style::ScrollStyle {
    let mut style = egui::style::ScrollStyle::solid();
    style.floating = false;
    style.bar_width = SCROLLBAR_WIDTH;
    style.handle_min_length = SCROLLBAR_HANDLE_MIN;
    style.bar_inner_margin = 0.0;
    style.bar_outer_margin = 0.0;
    style.content_margin = Margin::ZERO;
    style.foreground_color = false;
    style
}

/// Геометрия полосы прокрутки: `(кнопка ▲, кнопка ▼, дорожка, бегунок)`.
///
/// Чистая функция: используется и при отрисовке, и в тестах. Бегунок
/// пропорционален видимой части содержимого, не короче
/// [`SCROLLBAR_HANDLE_MIN`] и никогда не выходит за дорожку между стрелками.
pub fn scroll_geometry(
    bar: Rect,
    offset: f32,
    viewport: f32,
    content: f32,
) -> (Rect, Rect, Rect, Rect) {
    let arrow = SCROLLBAR_ARROW.min(bar.height() * 0.5).max(0.0);
    let up = Rect::from_min_size(bar.min, vec2(bar.width(), arrow));
    let down = Rect::from_min_size(
        pos2(bar.left(), bar.bottom() - arrow),
        vec2(bar.width(), arrow),
    );
    let track = Rect::from_min_max(up.left_bottom(), down.right_top());
    let track_h = track.height().max(0.0);
    let view = viewport.max(1.0);
    let content = content.max(view);
    let ratio = (view / content).clamp(0.0, 1.0);
    let handle = (track_h * ratio).max(SCROLLBAR_HANDLE_MIN).min(track_h);
    let max_offset = (content - view).max(f32::EPSILON);
    let t = (offset / max_offset).clamp(0.0, 1.0);
    let top = track.top() + t * (track_h - handle).max(0.0);
    let thumb = Rect::from_min_size(pos2(track.left(), top), vec2(track.width(), handle));
    (up, down, track, thumb)
}

/// Квадратная кнопка прокрутки с 3D-фаской и чёрной стрелкой `▲` / `▼`.
pub fn scroll_arrow(painter: &egui::Painter, rect: Rect, pressed: bool, up: bool) {
    painter.rect_filled(rect, CornerRadius::ZERO, FACE);
    bevel(painter, rect, !pressed);
    let offset = if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
    let inner = rect.shrink(4.0).translate(offset);
    if inner.width() <= 0.0 || inner.height() <= 0.0 {
        return;
    }
    let points = if up {
        vec![
            pos2(inner.center().x, inner.top()),
            inner.left_bottom(),
            inner.right_bottom(),
        ]
    } else {
        vec![
            inner.left_top(),
            inner.right_top(),
            pos2(inner.center().x, inner.bottom()),
        ]
    };
    painter.add(egui::Shape::convex_polygon(points, TEXT, Stroke::NONE));
}

/// Нарисовать дорожку, стрелки и 3D-бегунок; вернуть шаг от нажатых стрелок.
fn paint_scrollbar(
    ui: &mut egui::Ui,
    id: egui::Id,
    bar: Rect,
    offset: f32,
    viewport: f32,
    content: f32,
) -> f32 {
    let (up, down, track, thumb) = scroll_geometry(bar, offset, viewport, content);
    let painter = ui.painter();
    // Дорожка: светло-серый Win2000 с лёгкой вдавленной гранью у текста.
    painter.rect_filled(bar, CornerRadius::ZERO, SCROLL_TRACK);
    painter.rect_filled(track, CornerRadius::ZERO, SCROLL_TRACK);
    painter.rect_filled(
        Rect::from_min_max(bar.left_top(), pos2(bar.left() + 1.0, bar.bottom())),
        CornerRadius::ZERO,
        SCROLL_TRACK_EDGE,
    );
    let up_response = ui.interact(up, id.with("up"), Sense::click());
    let down_response = ui.interact(down, id.with("down"), Sense::click());
    scroll_arrow(painter, up, up_response.is_pointer_button_down_on(), true);
    scroll_arrow(
        painter,
        down,
        down_response.is_pointer_button_down_on(),
        false,
    );
    // Бегунок: серый `#D4D0C8` с выпуклой двойной 3D-фаской.
    painter.rect_filled(thumb, CornerRadius::ZERO, FACE);
    bevel(painter, thumb, true);
    let mut step = 0.0;
    if up_response.clicked() {
        step -= SCROLL_STEP;
    }
    if down_response.clicked() {
        step += SCROLL_STEP;
    }
    step
}

/// Область прокрутки с классической полосой Windows 2000.
///
/// Поверх стандартной (но уже «сплошной», не плавающей) полосы egui рисуется
/// фирменная дорожка, кнопки `▲` / `▼` и 3D-бегунок; клик по стрелке
/// прокручивает содержимое на [`SCROLL_STEP`]. `fill` растягивает область на
/// всё доступное место (`auto_shrink = false`), `max_height` ограничивает её.
pub fn scroll_area(
    ui: &mut egui::Ui,
    id_salt: &str,
    max_height: Option<f32>,
    fill: bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let key = egui::Id::new(("mst-scroll", id_salt));
    let step: f32 = ui.ctx().data(|d| d.get_temp(key.with("step")).unwrap_or(0.0));
    let last: f32 = ui.ctx().data(|d| d.get_temp(key.with("offset")).unwrap_or(0.0));

    let mut area = egui::ScrollArea::vertical().id_salt(id_salt);
    if fill {
        area = area.auto_shrink([false, false]);
    }
    if let Some(height) = max_height {
        area = area.max_height(height);
    }
    // Шаг от прошлого клика по стрелке применяется один раз и только к этой
    // области (передаём абсолютное смещение, а не глобальную дельту прокрутки).
    if step != 0.0 {
        area = area.vertical_scroll_offset((last + step).max(0.0));
    }
    let output = area.show(ui, add_contents);
    ui.ctx().data_mut(|d| {
        let _ = d.remove_temp::<f32>(key.with("step"));
    });
    let offset = output.state.offset.y;
    ui.ctx()
        .data_mut(|d| d.insert_temp(key.with("offset"), offset));

    let viewport = output.inner_rect;
    let content = output.content_size.y;
    // Полоса нужна только когда содержимое выше области (и есть место под две
    // квадратные кнопки-стрелки).
    if content <= viewport.height() + 0.5 || viewport.height() <= SCROLLBAR_ARROW * 2.0 {
        return;
    }
    let bar = Rect::from_min_max(
        pos2(viewport.right(), viewport.top()),
        pos2(viewport.right() + SCROLLBAR_WIDTH, viewport.bottom()),
    );
    let step = paint_scrollbar(ui, key, bar, offset, viewport.height(), content);
    if step != 0.0 {
        ui.ctx().data_mut(|d| d.insert_temp(key.with("step"), step));
        ui.ctx().request_repaint();
    }
}

/// То же поле вывода, но с настраиваемой прозрачностью фона (окно перевода).
pub fn output_box_with_alpha(
    ui: &mut egui::Ui,
    alpha: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let frame = egui::Frame::NONE
        .fill(with_alpha(FIELD_BG, alpha))
        .inner_margin(Margin::same(4));
    let response = frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width().max(1.0));
        add_contents(ui);
    });
    bevel(ui.painter(), response.response.rect, false);
}
/// Пункт меню. Возвращает `true`, если по нему кликнули.
pub fn menu_item(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    menu_item_checked(ui, label, None, enabled)
}

/// Пункт меню с галочкой (переключатели).
pub fn menu_item_checked(
    ui: &mut egui::Ui,
    label: &str,
    checked: Option<bool>,
    enabled: bool,
) -> bool {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let width = ui.min_rect().width().max(galley.size().x + 36.0);
    let height = 19.0;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let painter = ui.painter();
        if hovered {
            painter.rect_filled(rect, CornerRadius::ZERO, MENU_HILIGHT);
        }
        let color = if !enabled {
            BEVEL_SHADOW
        } else if hovered {
            TITLE_TEXT
        } else {
            TEXT
        };
        if let Some(true) = checked {
            let mark = Rect::from_center_size(
                pos2(rect.left() + 11.0, rect.center().y),
                Vec2::splat(9.0),
            );
            check_mark(painter, mark, color);
        }
        painter.galley(
            pos2(rect.left() + 22.0, rect.center().y - galley.size().y * 0.5),
            galley,
            color,
        );
    }
    enabled && response.clicked()
}

/// Разделитель внутри выпадающего меню.
pub fn menu_separator(ui: &mut egui::Ui) {
    let width = ui.min_rect().width().max(140.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 7.0), Sense::hover());
    let painter = ui.painter();
    let y = rect.center().y;
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left() + 2.0, y - 1.0), pos2(rect.right() - 2.0, y)),
        CornerRadius::ZERO,
        BEVEL_SHADOW,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left() + 2.0, y), pos2(rect.right() - 2.0, y + 1.0)),
        CornerRadius::ZERO,
        BEVEL_LIGHT,
    );
}

/// Классическая «вкладка» настроек. Возвращает `true` при клике.
pub fn tab(ui: &mut egui::Ui, label: &str, selected: bool) -> bool {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 18.0, galley.size().y + 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, FACE);
        bevel(painter, rect, !selected);
        painter.galley(
            rect.center() - galley.size() * 0.5,
            galley,
            if selected { TEXT } else { BEVEL_DARK },
        );
    }
    response.clicked()
}

/// Фон заголовка окна: горизонтальный градиент Win2000.
pub fn title_bar_background(painter: &egui::Painter, rect: Rect, active: bool, alpha: f32) {
    let (left, right) = if active {
        (TITLE_ACTIVE_LEFT, TITLE_ACTIVE_RIGHT)
    } else {
        (TITLE_INACTIVE_LEFT, TITLE_INACTIVE_RIGHT)
    };
    let left = with_alpha(left, alpha);
    let right = with_alpha(right, alpha);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// «Жирный» текст заголовка (в системе обычно нет Tahoma Bold — рисуем дважды).
pub fn text_bold(
    painter: &egui::Painter,
    pos: Pos2,
    align: egui::Align2,
    text: &str,
    font: FontId,
    color: Color32,
) {
    painter.text(pos, align, text, font.clone(), color);
    painter.text(pos + vec2(0.6, 0.0), align, text, font, color);
}

/// Максимальная высота раскрывающегося списка комбо-бокса (точки).
pub const COMBO_MAX_HEIGHT: f32 = 220.0;

/// Выпадающий список из пар `(код, подпись)`. Возвращает выбранный код.
///
/// Собственная кнопка Win2000 с 3D-фаской и стрелкой `▼`, а раскрытый список
/// прокручивается тем же классическим скроллбаром [`scroll_area`], что и все
/// остальные поля (ширина 16 px, кнопки `▲`/`▼`, 3D-бегунок). Стандартный
/// серый слайдер `egui` в `ComboBox` больше не появляется (версия 0.63.1).
pub fn combo<'a>(
    ui: &mut egui::Ui,
    id_salt: &str,
    width: f32,
    selected: &str,
    options: &'a [(&'a str, &'a str)],
) -> Option<&'a str> {
    let mut picked = None;
    let button_id = ui.make_persistent_id(("mst-combo", id_salt));
    let popup_id = button_id.with("popup");
    let is_open = egui::Popup::is_id_open(ui.ctx(), popup_id);

    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(selected.to_owned(), font, Color32::PLACEHOLDER);
    let height = ui
        .spacing()
        .interact_size
        .y
        .max(galley.size().y + 6.0)
        .max(20.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let response = ui.interact(rect, button_id, Sense::click());
    if ui.is_rect_visible(rect) {
        let pressed = response.is_pointer_button_down_on() || is_open;
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, FACE);
        bevel(painter, rect, !pressed);
        let offset = if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
        painter.galley(
            pos2(rect.left() + 5.0, rect.center().y - galley.size().y * 0.5) + offset,
            galley,
            TEXT,
        );
        // Классическая стрелка вниз в правой части кнопки.
        let arrow = Rect::from_center_size(
            pos2(rect.right() - 9.0, rect.center().y),
            vec2(9.0, 5.0),
        )
        .translate(offset);
        painter.add(egui::Shape::convex_polygon(
            vec![
                arrow.left_top(),
                arrow.right_top(),
                pos2(arrow.center().x, arrow.bottom()),
            ],
            TEXT,
            Stroke::NONE,
        ));
    }

    egui::Popup::menu(&response)
        .id(popup_id)
        .width(width)
        .frame(
            egui::Frame::NONE
                .fill(FACE)
                .stroke(Stroke::new(1.0, BEVEL_DARK))
                .inner_margin(Margin::same(2)),
        )
        .show(|ui| {
            ui.set_min_width(ui.available_width());
            let scroll_id = format!("mst-combo-scroll-{id_salt}");
            scroll_area(ui, &scroll_id, Some(COMBO_MAX_HEIGHT), false, |ui| {
                for (code, label) in options {
                    if ui.selectable_label(false, *label).clicked() {
                        picked = Some(*code);
                    }
                }
            });
        });
    picked
}

/// Подпись из списка `(код, подпись)` или «—», если код не найден.
pub fn label_for<'a>(code: &str, options: &'a [(&'a str, &'a str)]) -> &'a str {
    options
        .iter()
        .find(|(id, _)| *id == code)
        .map(|(_, label)| *label)
        .unwrap_or("—")
}

/// Закрыть текущее всплывающее меню.
pub fn close_menu(ui: &mut egui::Ui) {
    ui.close();
}

/// Толщина невидимой рамки изменения размера окна (точек).
///
/// Окно без системных украшений (Windows 2000 рисуется самим приложением),
/// поэтому края и углы приходится делать интерактивными вручную. 10 px —
/// комфортная зона: курсор ловится у самой границы, даже если пользователь
/// целится не идеально точно.
pub const RESIZE_BORDER: f32 = 10.0;

/// Зона захвата угла окна (точек) — квадрат `RESIZE_CORNER × RESIZE_CORNER`.
///
/// Угол намеренно больше края: диагональное растягивание — частое действие, и
/// промахнуться в него не должно быть проще, чем в край.
pub const RESIZE_CORNER: f32 = 16.0;

/// Сторона классического ресайз-грипа в правом нижнем углу (точек).
pub const RESIZE_GRIP: f32 = 16.0;

/// Одна зона изменения размера: направление, прямоугольник и курсор.
#[derive(Clone, Copy)]
pub struct ResizeZone {
    pub direction: egui::viewport::ResizeDirection,
    pub rect: Rect,
    pub cursor: egui::CursorIcon,
}

/// Зоны изменения размера: четыре края и четыре угла.
///
/// Зоны не перекрываются (края исключают полосы углов), поэтому попадание
/// всегда однозначно. Углы (`corner × corner`) идут последними — на маленьких
/// окнах они получают приоритет.
pub fn resize_zones(outer: Rect, border: f32, corner: f32) -> Vec<ResizeZone> {
    use egui::CursorIcon as Cursor;
    use egui::viewport::ResizeDirection as Dir;
    let limit = (outer.width().min(outer.height()) * 0.25).max(1.0);
    let b = border.clamp(1.0, limit);
    // Угол не может быть меньше края, иначе он «утонет» в полосе края.
    let c = corner.max(b).clamp(1.0, limit);
    let (l, t, r, bottom) = (outer.left(), outer.top(), outer.right(), outer.bottom());
    vec![
        ResizeZone {
            direction: Dir::North,
            rect: Rect::from_min_max(pos2(l + c, t), pos2(r - c, t + b)),
            cursor: Cursor::ResizeVertical,
        },
        ResizeZone {
            direction: Dir::South,
            rect: Rect::from_min_max(pos2(l + c, bottom - b), pos2(r - c, bottom)),
            cursor: Cursor::ResizeVertical,
        },
        ResizeZone {
            direction: Dir::West,
            rect: Rect::from_min_max(pos2(l, t + c), pos2(l + b, bottom - c)),
            cursor: Cursor::ResizeHorizontal,
        },
        ResizeZone {
            direction: Dir::East,
            rect: Rect::from_min_max(pos2(r - b, t + c), pos2(r, bottom - c)),
            cursor: Cursor::ResizeHorizontal,
        },
        ResizeZone {
            direction: Dir::NorthWest,
            rect: Rect::from_min_max(pos2(l, t), pos2(l + c, t + c)),
            cursor: Cursor::ResizeNwSe,
        },
        ResizeZone {
            direction: Dir::NorthEast,
            rect: Rect::from_min_max(pos2(r - c, t), pos2(r, t + c)),
            cursor: Cursor::ResizeNeSw,
        },
        ResizeZone {
            direction: Dir::SouthWest,
            rect: Rect::from_min_max(pos2(l, bottom - c), pos2(l + c, bottom)),
            cursor: Cursor::ResizeNeSw,
        },
        ResizeZone {
            direction: Dir::SouthEast,
            rect: Rect::from_min_max(pos2(r - c, bottom - c), pos2(r, bottom)),
            cursor: Cursor::ResizeNwSe,
        },
    ]
}

/// Направление изменения размера для точки `pos` (используется тестами).
#[cfg(test)]
pub fn resize_direction_at(
    outer: Rect,
    pos: Pos2,
    border: f32,
    corner: f32,
) -> Option<egui::viewport::ResizeDirection> {
    resize_zones(outer, border, corner)
        .into_iter()
        .find(|zone| zone.rect.contains(pos))
        .map(|zone| zone.direction)
}

/// Интерактивные края/углы окна: курсор изменения размера и `BeginResize`
/// при начале перетаскивания. Возвращает направление, если пользователь
/// потянул за край или угол.
pub fn resize_handles(
    ui: &mut egui::Ui,
    outer: Rect,
) -> Option<egui::viewport::ResizeDirection> {
    let mut started = None;
    for (index, zone) in resize_zones(outer, RESIZE_BORDER, RESIZE_CORNER)
        .into_iter()
        .enumerate()
    {
        if zone.rect.width() <= 0.0 || zone.rect.height() <= 0.0 {
            continue;
        }
        let response = ui.interact(
            zone.rect,
            ui.id().with(("mst-resize", index)),
            Sense::click_and_drag(),
        );
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(zone.cursor);
        }
        if response.drag_started() {
            started = Some(zone.direction);
        }
    }
    started
}

/// Прямоугольник ресайз-грипа в правом нижнем углу окна.
///
/// `None`, если окно настолько мало, что грип занял бы его заметную часть.
pub fn resize_grip_rect(outer: Rect) -> Option<Rect> {
    let size = RESIZE_GRIP.min(outer.width()).min(outer.height());
    if size < 8.0 {
        return None;
    }
    Some(Rect::from_min_max(
        pos2(outer.right() - size, outer.bottom() - size),
        outer.right_bottom(),
    ))
}

/// Классический ресайз-грип Windows 2000: три диагональные рельефные линии,
/// идущие от правого нижнего угла (тёмная линия + светлая подсветка рядом).
pub fn paint_resize_grip(painter: &egui::Painter, rect: Rect) {
    let side = rect.width().min(rect.height());
    for i in 0..3 {
        let offset = 3.0 + i as f32 * ((side - 3.0) / 3.0).max(2.0);
        if offset >= side {
            break;
        }
        let a = pos2(rect.right() - offset, rect.bottom() - 1.0);
        let b = pos2(rect.right() - 1.0, rect.bottom() - offset);
        painter.line_segment([a, b], Stroke::new(1.0, BEVEL_SHADOW));
        painter.line_segment(
            [a + vec2(-1.0, -1.0), b + vec2(-1.0, -1.0)],
            Stroke::new(1.0, BEVEL_LIGHT),
        );
    }
}

/// Интерактивный ресайз-грип в правом нижнем углу окна.
///
/// Возвращает `SouthEast`, если пользователь потянул за уголок: вызывающий код
/// сразу отправляет `ViewportCommand::BeginResize`.
pub fn resize_grip(ui: &mut egui::Ui, outer: Rect) -> Option<egui::viewport::ResizeDirection> {
    let rect = resize_grip_rect(outer)?;
    paint_resize_grip(ui.painter(), rect);
    let response = ui.interact(
        rect,
        ui.id().with("mst-resize-grip"),
        Sense::click_and_drag(),
    );
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
    }
    if response.drag_started() {
        return Some(egui::viewport::ResizeDirection::SouthEast);
    }
    None
}

/// Толщина внешней объёмной рамки окна Win2000 (точки).
///
/// Раньше рамка была ~4 px и терялась на пёстром фоне рабочего стола. Теперь
/// это солидные 6 px из чередующихся светлых (`#FFFFFF`, `#DFDFDF`) и тёмных
/// (`#000000`, `#808080`) граней — окно легко читается на любом фоне.
pub const WINDOW_BORDER_THICKNESS: f32 = 6.0;

/// Внешняя рамка окна Win2000: толстая выпуклая многослойная фаска.
///
/// Рисуется по краю окна, поэтому видимая граница совпадает с интерактивной
/// зоной изменения размера, а не «прячется» внутри неё. Каждый слой — 1 px:
/// нечётные слои самые контрастные (`#FFFFFF` / `#000000`), чётные — мягкие
/// полутона (`#DFDFDF` / `#808080`), как у настоящих объёмных рамок Windows.
pub fn window_border(painter: &egui::Painter, rect: Rect) {
    let thickness = WINDOW_BORDER_THICKNESS.round() as usize;
    for layer in 0..thickness {
        let (tl, br) = if layer % 2 == 0 {
            (BEVEL_LIGHT, WINDOW_EDGE_DARK)
        } else {
            (BEVEL_HILIGHT, BEVEL_SHADOW)
        };
        let ring = rect.shrink(layer as f32);
        if ring.width() < 2.0 || ring.height() < 2.0 {
            break;
        }
        bevel_frame(painter, ring, tl, br);
    }
}

/// Толщина тонкой рамки компактного окна перевода (точки).
///
/// Окно перевода не должно «толстеть»: вместо 6 px объёмной рамки главного окна
/// используется лёгкий 2 px классический контур.
pub const THIN_BORDER_THICKNESS: f32 = 2.0;

/// Тонкая классическая 3D-рамка (2 px) для компактных окон.
///
/// Два вложенных слоя: внешний вдавленный (`#808080` сверху/слева, `#FFFFFF`
/// снизу/справа) и внутренний контрастный (`#404040` / `#DFDFDF`). Окно читается
/// на любом фоне, но не отнимает место у содержимого.
pub fn thin_window_border(painter: &egui::Painter, rect: Rect) {
    if rect.width() < 4.0 || rect.height() < 4.0 {
        return;
    }
    let layers = (THIN_BORDER_THICKNESS.round() as usize).max(1);
    for layer in 0..layers {
        let ring = rect.shrink(layer as f32);
        if layer == 0 {
            bevel_frame(painter, ring, BEVEL_SHADOW, BEVEL_LIGHT);
        } else {
            bevel_frame(painter, ring, BEVEL_DARK, BEVEL_HILIGHT);
        }
    }
}

/// Сторона квадратной кнопки заголовка (`_`, `□`, `×`), точки.
pub const TITLE_BUTTON_SIZE: f32 = 16.0;

/// Прямоугольники трёх классических кнопок заголовка Win2000 в `area`.
///
/// Возвращает `(minimize, maximize, close)`. Кнопка `×` прижата к правому краю
/// с отступом 3 px, между `□` и `×` — 4 px, между `_` и `□` — 2 px. Геометрия
/// едина для главного окна, окна перевода и окна ручного перевода (версия 0.64).
pub fn window_title_buttons(area: Rect) -> (Rect, Rect, Rect) {
    let side = TITLE_BUTTON_SIZE
        .min(area.height().max(0.0))
        .min((area.width() / 3.0).max(0.0));
    let top = area.center().y - side * 0.5;
    let close = Rect::from_min_size(
        pos2(area.right() - 3.0 - side, top),
        vec2(side, side),
    );
    let maximize = Rect::from_min_size(
        pos2(close.left() - 4.0 - side, top),
        vec2(side, side),
    );
    let minimize = Rect::from_min_size(
        pos2(maximize.left() - 2.0 - side, top),
        vec2(side, side),
    );
    (minimize, maximize, close)
}

/// Глиф на квадратной кнопке заголовка окна Win2000.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WindowGlyph {
    /// Свернуть (`_`).
    Minimize,
    /// Развернуть (`□`).
    Maximize,
    /// Восстановить (двойной квадрат).
    Restore,
    /// Закрыть (`×`).
    Close,
}

/// Квадратная кнопка заголовка с 3D-фаской и глифом.
pub fn window_button(painter: &egui::Painter, rect: Rect, pressed: bool, glyph: WindowGlyph) {
    painter.rect_filled(rect, CornerRadius::ZERO, FACE);
    bevel(painter, rect, !pressed);
    let offset = if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
    let inner = rect.shrink(3.0).translate(offset);
    let stroke = Stroke::new(1.0, TEXT);
    match glyph {
        WindowGlyph::Minimize => {
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(inner.left(), inner.bottom() - 2.0),
                    pos2(inner.right(), inner.bottom()),
                ),
                CornerRadius::ZERO,
                TEXT,
            );
        }
        WindowGlyph::Maximize => {
            painter.rect_stroke(inner, CornerRadius::ZERO, stroke, StrokeKind::Inside);
        }
        WindowGlyph::Restore => {
            let back = Rect::from_min_max(
                pos2(inner.left() + 2.0, inner.top()),
                pos2(inner.right(), inner.bottom() - 2.0),
            );
            let front = Rect::from_min_max(
                pos2(inner.left(), inner.top() + 2.0),
                pos2(inner.right() - 2.0, inner.bottom()),
            );
            painter.rect_stroke(back, CornerRadius::ZERO, stroke, StrokeKind::Inside);
            painter.rect_filled(front, CornerRadius::ZERO, FACE);
            painter.rect_stroke(front, CornerRadius::ZERO, stroke, StrokeKind::Inside);
        }
        WindowGlyph::Close => {
            cross(painter, inner, TEXT);
        }
    }
}

/// Результат отрисовки заголовка модального окна Win2000.
#[derive(Clone, Copy, Debug)]
pub struct TitleBarAction {
    /// Пользователь нажал квадратную кнопку `×`.
    pub close_clicked: bool,
    /// Смещение перетаскивания за заголовок (в точках).
    pub drag_delta: Vec2,
}

/// Нарисовать контрастный синий заголовок окна Windows 2000 с белым жирным
/// текстом и классической квадратной кнопкой `×` с 3D-фаской.
///
/// Единый заголовок для всех вторичных и модальных окон приложения, чтобы нигде
/// не оставалось неконтрастной серой шапки egui.
pub fn modal_title_bar(ui: &mut egui::Ui, title: &str, height: f32) -> TitleBarAction {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    title_bar_background(ui.painter(), rect, true, 1.0);

    let side = 16.0;
    let close_rect = Rect::from_min_size(
        pos2(rect.right() - 3.0 - side, rect.center().y - side * 0.5),
        vec2(side, side),
    );
    let close = ui.interact(close_rect, ui.id().with("mst-modal-close"), Sense::click());
    window_button(
        ui.painter(),
        close_rect,
        close.is_pointer_button_down_on(),
        WindowGlyph::Close,
    );
    text_bold(
        ui.painter(),
        pos2(rect.left() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.0),
        TITLE_TEXT,
    );

    TitleBarAction {
        close_clicked: close.clicked(),
        drag_delta: if response.dragged() {
            response.drag_delta()
        } else {
            Vec2::ZERO
        },
    }
}

/// Единое модальное / всплывающее окно в стиле Windows 2000.
///
/// Отключает стандартную серую шапку egui (`title_bar(false)`), рисует фирменный
/// синий заголовок [`modal_title_bar`] (с кнопкой `×` и перетаскиванием за
/// заголовок) и обводит окно толстой объёмной рамкой [`window_border`]. Позиция
/// окна сохраняется в `pos` после перетаскивания.
///
/// Возвращает `true`, если пользователь нажал `×`.
pub fn modal_window(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    pos: &mut Pos2,
    default_width: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut close = false;
    // Внутренний отступ 13 px: содержимое диалога не прижимается к 3D-рамке.
    let frame = egui::Frame::NONE.fill(FACE).inner_margin(Margin::same(13));
    let response = egui::Window::new(title)
        .id(egui::Id::new(id))
        .title_bar(false)
        .collapsible(false)
        .resizable(true)
        .movable(false)
        .current_pos(*pos)
        .default_width(default_width)
        .frame(frame)
        .show(ctx, |ui| {
            // Кнопки в ряду диалога отстоят друг от друга на 11 px.
            ui.spacing_mut().item_spacing = vec2(11.0, 8.0);
            let action = modal_title_bar(ui, title, 22.0);
            if action.close_clicked {
                close = true;
            }
            *pos += action.drag_delta;
            // Вертикальный отступ между заголовком и содержимым.
            ui.add_space(8.0);
            add_contents(ui);
        });
    if let Some(inner) = &response {
        let painter = ctx.layer_painter(inner.response.layer_id);
        window_border(&painter, inner.response.rect);
    }
    close
}

/// Вписать изображение `image_size` в `container` с сохранением пропорций и
/// центрированием (поля letterbox по краям, картинка не обрезается).
pub fn fit_rect(container: Rect, image_size: Vec2) -> Rect {
    let cw = container.width().max(1.0);
    let ch = container.height().max(1.0);
    let iw = image_size.x.max(1.0);
    let ih = image_size.y.max(1.0);
    let scale = (cw / iw).min(ch / ih);
    Rect::from_center_size(container.center(), vec2(iw * scale, ih * scale))
}

// ---------------------------------------------------------------------------
// Индикаторы состояния и изменяемые по высоте панели (версия 0.63)
// ---------------------------------------------------------------------------

/// Зелёный «активный» индикатор захвата/программы.
pub const STATUS_DOT_GREEN: Color32 = Color32::from_rgb(0x00, 0xA8, 0x00);
/// Красный «остановлен / ошибка» индикатор.
pub const STATUS_DOT_RED: Color32 = Color32::from_rgb(0xC8, 0x00, 0x00);

/// Круглый цветной индикатор состояния с тёмной окантовкой 1 px.
///
/// `active = true` — зелёный кружок (`#00A800`), иначе красный (`#C80000`).
/// Используется вместо текстового счётчика FPS/кадров в тулбаре и в правом
/// нижнем углу статус-бара.
pub fn status_dot(painter: &egui::Painter, center: Pos2, radius: f32, active: bool) {
    let fill = if active {
        STATUS_DOT_GREEN
    } else {
        STATUS_DOT_RED
    };
    let r = radius.max(1.0);
    painter.circle_filled(center, r, fill);
    // Тёмная окантовка 1 px, чтобы кружок читался на сером фоне Win2000.
    painter.circle_stroke(center, r, Stroke::new(1.0, BEVEL_DARK));
}

/// Высота интерактивного разделителя (сплиттера) панелей, точки.
pub const SPLITTER_HEIGHT: f32 = 6.0;

/// Чистый расчёт высот панелей «Перевод», «OCR» и «История».
///
/// На вход — доступная по высоте область `avail` (уже без учёта сплиттеров),
/// «веса» панелей `weights` (пропорции, заданные пользователем) и минимальная
/// высота одной панели `min_each`. Возвращает высоты панелей так, чтобы их
/// сумма равнялась `avail`:
/// * если места мало (`avail <= n · min_each`), все панели получают поровну —
///   панели остаются видимыми, а переполнение уходит во внутренний скролл;
/// * иначе веса масштабируются под `avail`, но ни одна панель не становится
///   ниже `min_each` (излишек пропорционально снимается с самых высоких).
///
/// Функция детерминирована и покрыта тестами (расчёт высот панелей).
pub fn layout_panel_heights(avail: f32, weights: &[f32], min_each: f32) -> Vec<f32> {
    let n = weights.len();
    if n == 0 {
        return Vec::new();
    }
    let min_each = min_each.max(1.0);
    let avail = avail.max(0.0);
    if avail <= min_each * n as f32 {
        let share = (avail / n as f32).max(0.0);
        return vec![share; n];
    }
    let mut w: Vec<f32> = weights
        .iter()
        .map(|value| {
            if value.is_finite() && *value > 0.0 {
                *value
            } else {
                1.0
            }
        })
        .collect();
    for value in &mut w {
        *value = value.max(min_each);
    }
    let sum: f32 = w.iter().sum();
    let scale = if sum > 0.0 { avail / sum } else { 1.0 };
    let mut heights: Vec<f32> = w.iter().map(|value| value * scale).collect();

    // Ни одна панель не ниже минимальной; дефицит снимаем с высоких.
    let mut deficit = 0.0;
    for height in &mut heights {
        if *height < min_each {
            deficit += min_each - *height;
            *height = min_each;
        }
    }
    if deficit > 0.0 {
        let spare: f32 = heights.iter().map(|h| (h - min_each).max(0.0)).sum();
        if spare > 0.0 {
            let factor = (deficit / spare).min(1.0);
            for height in &mut heights {
                let above = (*height - min_each).max(0.0);
                *height -= above * factor;
            }
        }
    }

    // Точная подгонка суммы к `avail` (излишек отдаём самой высокой панели).
    let total: f32 = heights.iter().sum();
    let diff = avail - total;
    if let Some(max_index) = (0..n).max_by(|&a, &b| {
        heights[a]
            .partial_cmp(&heights[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    }) {
        heights[max_index] = (heights[max_index] + diff).max(min_each);
    }
    heights
}

/// Горизонтальный интерактивный разделитель (сплиттер) панелей.
///
/// Занимает [`SPLITTER_HEIGHT`] точек по высоте и всю ширину; при наведении и
/// перетаскивании показывает курсор [`egui::CursorIcon::ResizeVertical`].
/// Возвращает вертикальную дельту перетаскивания (точек) только пока
/// пользователь реально тянет разделитель.
pub fn splitter(ui: &mut egui::Ui, id_salt: &str) -> Option<f32> {
    ui.push_id(id_salt, |ui| {
        let width = ui.available_width().max(1.0);
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, SPLITTER_HEIGHT), Sense::click_and_drag());
        let hovered = response.hovered() || response.dragged();
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        let painter = ui.painter();
        // Светлая «вдавленная» дорожка с двумя рельефными линиями по центру.
        painter.rect_filled(rect, CornerRadius::ZERO, SCROLL_TRACK);
        let mid_y = rect.center().y;
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 2.0, mid_y - 1.0),
                pos2(rect.right() - 2.0, mid_y),
            ),
            CornerRadius::ZERO,
            BEVEL_SHADOW,
        );
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 2.0, mid_y),
                pos2(rect.right() - 2.0, mid_y + 1.0),
            ),
            CornerRadius::ZERO,
            BEVEL_LIGHT,
        );
        if response.dragged() {
            Some(response.drag_delta().y)
        } else {
            None
        }
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_priority_starts_with_tahoma() {
        assert_eq!(FONT_PRIORITY[0], "tahoma.ttf");
        assert!(FONT_PRIORITY.contains(&"DejaVuSans.ttf"));
        assert!(FONT_PRIORITY.contains(&"LiberationSans-Regular.ttf"));
    }

    #[test]
    fn font_search_prefers_tahoma_over_fallback_in_same_dir() {
        let base = std::env::temp_dir().join("mst-theme-font-test");
        let sub = base.join("truetype/fonts");
        std::fs::create_dir_all(&sub).unwrap();
        for name in FONT_PRIORITY {
            std::fs::write(sub.join(name), b"fake-font").unwrap();
        }
        let found = find_font_file_in(std::slice::from_ref(&base)).expect("font found");
        assert!(found.ends_with("tahoma.ttf"), "found {found:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Функция выбора находит `tahoma.ttf` по заданному пути и пропускает
    /// отсутствующие кандидаты (версия 0.81).
    #[test]
    fn first_existing_font_finds_tahoma_and_skips_missing_paths() {
        let base = std::env::temp_dir().join(format!(
            "mst-font-first-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let tahoma = base.join("tahoma.ttf");
        std::fs::write(&tahoma, b"fake-tahoma").unwrap();

        let candidates = [
            base.join("missing.ttf"),
            tahoma.clone(),
            base.join("DejaVuSans.ttf"),
        ];
        assert_eq!(first_existing_font(&candidates), Some(tahoma.clone()));

        // Если Tahoma нет, первый существующий fallback находится корректно.
        let fallback = base.join("DejaVuSans.ttf");
        std::fs::write(&fallback, b"fake-dejavu").unwrap();
        assert_eq!(
            first_existing_font(&[base.join("missing.ttf"), fallback.clone()]),
            Some(fallback)
        );
        // Совсем нет файлов — None (в приложении остаётся встроенный egui-шрифт).
        assert_eq!(first_existing_font(&[base.join("absent.ttf")]), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Если `tahoma.ttf` отсутствует, поиск откатывается на DejaVuSans.ttf.
    #[test]
    fn font_search_falls_back_when_tahoma_is_absent() {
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

    #[test]
    fn fit_rect_centres_the_image_and_keeps_aspect_ratio() {
        let container = Rect::from_min_size(pos2(10.0, 20.0), vec2(200.0, 100.0));
        let fit = fit_rect(container, vec2(100.0, 100.0));
        assert_eq!(fit.center(), container.center());
        assert!((fit.width() - 100.0).abs() < 1e-3, "fit: {fit:?}");
        assert!((fit.height() - 100.0).abs() < 1e-3, "fit: {fit:?}");
        let wide = fit_rect(container, vec2(400.0, 100.0));
        assert!((wide.width() - 200.0).abs() < 1e-3, "wide: {wide:?}");
        assert!((wide.height() - 50.0).abs() < 1e-3, "wide: {wide:?}");
        // Даже «пустой» размер не ломает раскладку.
        let degenerate = fit_rect(container, Vec2::ZERO);
        assert!(degenerate.width() > 0.0 && degenerate.height() > 0.0);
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

    /// Расчёт высот панелей: сумма равна доступной области, панели не ниже
    /// минимума, веса масштабируются пропорционально, при нехватке места —
    /// поровну.
    #[test]
    fn panel_heights_fill_available_space() {
        // Веса масштабируются под доступную высоту: сумма == avail.
        let heights = layout_panel_heights(300.0, &[100.0, 200.0], 40.0);
        assert_eq!(heights.len(), 2);
        let sum: f32 = heights.iter().sum();
        assert!((sum - 300.0).abs() < 0.01, "sum = {sum}");
        // Больший вес — большая панель.
        assert!(heights[1] > heights[0], "heights = {heights:?}");

        // Места хватает с запасом — растягиваются на всё свободное пространство.
        let grown = layout_panel_heights(600.0, &[100.0, 200.0], 40.0);
        let grown_sum: f32 = grown.iter().sum();
        assert!((grown_sum - 600.0).abs() < 0.01, "sum = {grown_sum}");

        // Слишком мало места — панели получают поровну и остаются видимыми.
        let tiny = layout_panel_heights(80.0, &[100.0, 200.0, 150.0], 40.0);
        assert_eq!(tiny.len(), 3);
        let tiny_sum: f32 = tiny.iter().sum();
        assert!((tiny_sum - 80.0).abs() < 0.01, "sum = {tiny_sum}");
        for h in &tiny {
            assert!(*h > 0.0, "панель исчезла: {tiny:?}");
        }

        // Ни одна панель не ниже минимума при достаточном месте.
        let floored = layout_panel_heights(400.0, &[1.0, 1000.0], 50.0);
        assert!(floored[0] >= 50.0 - 0.01, "heights = {floored:?}");
        // Пустой список — пустой результат.
        assert!(layout_panel_heights(100.0, &[], 40.0).is_empty());
    }

    /// Индикатор состояния и сплиттер рисуются без окна и не паникуют.
    #[test]
    fn status_dot_and_splitter_render_headless() {
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            let center = pos2(10.0, 10.0);
            status_dot(ui.painter(), center, 6.0, true);
            status_dot(ui.painter(), center, 6.0, false);
            let _ = splitter(ui, "mst-test-splitter");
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
            output_box(ui, |ui| {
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

    /// Классическая область прокрутки рисуется без окна и не паникует.
    #[test]
    fn scroll_area_renders_headless() {
        egui::__run_test_ui(|ui| {
            apply(ui.ctx(), 13.0);
            scroll_area(ui, "mst-test-scroll", Some(120.0), false, |ui| {
                for i in 0..40 {
                    ui.label(format!("строка {i}"));
                }
            });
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
            paint_right_arrow(ui.painter(), rect, TEXT);
            paint_swap_arrows(ui.painter(), rect, TEXT);
            let response = square_button(ui, 22.0, true);
            paint_swap_arrows(ui.painter(), response.rect.shrink(4.0), TEXT);
        });
    }
}
