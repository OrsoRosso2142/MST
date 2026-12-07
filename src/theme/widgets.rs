//! Классические виджеты Windows 2000: фаски, кнопки, меню, комбобоксы.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextStyle, UiBuilder, Vec2, pos2, vec2,
};

use super::*;
use super::scroll::{SCROLL_TRACK, scroll_area};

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
