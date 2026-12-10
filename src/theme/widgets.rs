//! Классические виджеты Windows 2000: фаски, кнопки, меню, комбобоксы.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextStyle, UiBuilder, Vec2, pos2, vec2,
};

use super::*;
use super::scroll::scroll_area;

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
/// Кнопка-переключатель в стиле Windows 2000 (версия 0.95.3).
///
/// В нажатом состоянии (`active == true`) рисуется вдавленной и с «липким»
/// фоном, поэтому видно, что режим включён (например, кнопка «Окно перевода»
/// в верхней панели главного окна).
pub fn toggle_button(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let padding = ui.spacing().button_padding;
    let size = vec2(
        galley.size().x + padding.x * 2.0,
        galley.size().y + padding.y * 2.0,
    )
    .max(ui.spacing().interact_size);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let pressed = response.is_pointer_button_down_on() || active;
        let painter = ui.painter();
        // Включённый режим — светло-жёлтая «залипающая» подложка Win2000.
        let fill = if active {
            Color32::from_rgb(0xFF, 0xF8, 0xD0)
        } else {
            FACE
        };
        painter.rect_filled(rect, CornerRadius::ZERO, fill);
        bevel(painter, rect, !pressed);
        let offset = if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
        let pos = rect.center() - galley.size() * 0.5 + offset;
        painter.galley(pos, galley, TEXT);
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

/// Классическая радиокнопка Windows 2000: круг с точкой и подписью.
///
/// Используется для взаимоисключающего выбора (например, режим окна
/// результата перевода: классический / игровой).
pub fn radio(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let diameter = 12.0;
    let gap = 6.0;
    let height = galley.size().y.max(diameter) + 2.0;
    let width = diameter + gap + galley.size().x;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let center = pos2(rect.left() + diameter * 0.5, rect.center().y);
        let painter = ui.painter();
        let radius = diameter * 0.5;
        painter.circle_filled(center, radius, FIELD_BG);
        // Вдавленное кольцо: тёмная дуга снизу-справа, светлая — сверху-слева.
        painter.circle_stroke(center, radius, Stroke::new(1.0, BEVEL_DARK));
        painter.circle_stroke(
            center - vec2(0.5, 0.5),
            radius - 1.0,
            Stroke::new(1.0, BEVEL_HILIGHT),
        );
        if selected {
            painter.circle_filled(center, radius * 0.45, TEXT);
        }
        painter.galley(
            pos2(rect.left() + diameter + gap, rect.center().y - galley.size().y * 0.5),
            galley,
            TEXT,
        );
    }
    response
}

/// Горизонтальный ползунок (трекбар) в стиле Windows 2000.
///
/// Возвращает [`egui::Response`]; `response.changed()` — значение изменилось
/// (шаг `step`, диапазон `range`). Используется для прозрачности окна
/// результата перевода (20–100 %).
pub fn trackbar(
    ui: &mut egui::Ui,
    id_salt: &str,
    width: f32,
    value: &mut f32,
    range: (f32, f32),
    step: f32,
) -> egui::Response {
    let id = ui.make_persistent_id(("mst-trackbar", id_salt));
    let height = 20.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut response = ui.interact(rect, id, Sense::click_and_drag());
    let (lo, hi) = (range.0.min(range.1), range.1.max(range.0));
    let span = (hi - lo).max(f32::EPSILON);
    let thumb_width = 11.0;
    let track = Rect::from_min_max(
        pos2(rect.left() + thumb_width * 0.5, rect.center().y - 2.0),
        pos2(rect.right() - thumb_width * 0.5, rect.center().y + 2.0),
    );

    if (response.clicked() || response.dragged())
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let t = ((pointer.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
        let raw = lo + t * span;
        let snapped = if step > 0.0 {
            (raw / step).round() * step
        } else {
            raw
        };
        let next = snapped.clamp(lo, hi);
        if (next - *value).abs() > f32::EPSILON {
            *value = next;
            response.mark_changed();
        }
    }
    // Клавиатура: стрелки влево/вправо, когда трекбар в фокусе.
    if response.has_focus() {
        let delta = ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowRight) {
                step
            } else if i.key_pressed(egui::Key::ArrowLeft) {
                -step
            } else {
                0.0
            }
        });
        if delta != 0.0 {
            let next = (*value + delta).clamp(lo, hi);
            if (next - *value).abs() > f32::EPSILON {
                *value = next;
                response.mark_changed();
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        // Вдавленная канавка трекбара.
        painter.rect_filled(track, CornerRadius::ZERO, FIELD_BG);
        bevel(painter, track, false);
        // Классический объёмный ползунок.
        let t = ((*value - lo) / span).clamp(0.0, 1.0);
        let thumb_center = pos2(track.left() + t * track.width(), rect.center().y);
        let thumb = Rect::from_center_size(thumb_center, vec2(thumb_width, 15.0));
        painter.rect_filled(thumb, CornerRadius::ZERO, FACE);
        bevel(painter, thumb, true);
        // Вертикальная «насечка» на ползунке.
        let grip = Rect::from_center_size(thumb.center(), vec2(3.0, 7.0));
        painter.rect_filled(grip, CornerRadius::ZERO, BEVEL_SHADOW);
    }
    response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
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
/// Классический выпадающий список Windows 2000.
///
/// Тонкая обёртка над [`combo_response`]: возвращает только выбранный код
/// (`None`, если выбор не менялся).
pub fn combo<'a>(
    ui: &mut egui::Ui,
    id_salt: &str,
    width: f32,
    selected: &str,
    options: &'a [(&'a str, &'a str)],
) -> Option<&'a str> {
    combo_response(ui, id_salt, width, selected, options).1
}

/// Выпадающий список вместе с [`egui::Response`] (версия 0.95.1).
///
/// `Response` нужен, чтобы навесить классическую жёлтую подсказку Win2000
/// (`theme::tooltip`) на сам селектор — например, на быстрый выбор провайдера
/// перевода в верхней панели главного окна.
pub fn combo_response<'a>(
    ui: &mut egui::Ui,
    id_salt: &str,
    width: f32,
    selected: &str,
    options: &'a [(&'a str, &'a str)],
) -> (egui::Response, Option<&'a str>) {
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
    (response, picked)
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

// ---------------------------------------------------------------------------
// Индикаторы состояния и изменяемые по высоте панели (версия 0.63)
// ---------------------------------------------------------------------------

/// Зелёный «активный» индикатор захвата/программы.
pub const STATUS_DOT_GREEN: Color32 = Color32::from_rgb(0x00, 0xA8, 0x00);
/// Красный «остановлен / ошибка» индикатор.
pub const STATUS_DOT_RED: Color32 = Color32::from_rgb(0xC8, 0x00, 0x00);

/// Сторона квадратной кнопки-переключателя `[-]` / `[+]` в заголовке блока.
pub const COLLAPSE_BUTTON_SIZE: f32 = 13.0;

/// Компактная кнопка-переключатель `[-]` (блок раскрыт) / `[+]` (свёрнут).
///
/// Рисуется вручную (как и остальные виджеты Win2000): вдавленная белая
/// площадка с 3D-фаской и векторным минусом/плюсом — глиф не зависит от
/// наличия символов в шрифте.
pub fn collapse_button(ui: &mut egui::Ui, open: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::splat(COLLAPSE_BUTTON_SIZE),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let pressed = response.is_pointer_button_down_on();
        painter.rect_filled(rect, CornerRadius::ZERO, FIELD_BG);
        bevel(painter, rect, !pressed);
        let offset = if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
        let inner = rect.shrink(3.5).translate(offset);
        let y = inner.center().y.round();
        painter.line_segment(
            [
                pos2(inner.left(), y),
                pos2(inner.right(), y),
            ],
            Stroke::new(1.0, TEXT),
        );
        if !open {
            let x = inner.center().x.round();
            painter.line_segment(
                [pos2(x, inner.top()), pos2(x, inner.bottom())],
                Stroke::new(1.0, TEXT),
            );
        }
    }
    response
}

/// Блок с заголовком и кнопкой сворачивания `[-]` / `[+]` (версия 0.91).
///
/// Пока `open` равно `true`, содержимое рисуется; клик по кнопке (или по
/// заголовку) переключает `open`. Возвращает `true`, если состояние
/// изменилось — вызывающий код сохраняет его в `~/.config/mst/config.json`.
pub fn collapsible_group_box(
    ui: &mut egui::Ui,
    title: &str,
    open: &mut bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut toggled = false;
    let frame = egui::Frame::NONE.inner_margin(Margin {
        left: 9,
        right: 9,
        top: 4,
        bottom: if *open { 7 } else { 5 },
    });
    let response = frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width().max(1.0));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if tooltip(
                collapse_button(ui, *open),
                if *open {
                    "Свернуть блок"
                } else {
                    "Развернуть блок"
                },
            )
            .clicked()
            {
                *open = !*open;
                toggled = true;
            }
            let size = TextStyle::Body.resolve(ui.style()).size;
            ui.label(egui::RichText::new(title).size(size));
        });
        if *open {
            ui.add_space(3.0);
            add_contents(ui);
        }
    });
    etched_rect(ui.painter(), response.response.rect);
    toggled
}

/// Высота интерактивного разделителя между блоками (точки).
pub const SPLITTER_HEIGHT: f32 = 7.0;

/// Результат перетаскивания сплиттера.
#[derive(Clone, Copy, Debug, Default)]
pub struct SplitterOutcome {
    /// Высота изменилась в этом кадре.
    pub changed: bool,
    /// Пользователь отпустил кнопку мыши — значение пора сохранить.
    pub released: bool,
}

/// Горизонтальный разделитель (сплиттер) между блоками главного окна.
///
/// Тянется мышью по вертикали (курсор [`egui::CursorIcon::ResizeVertical`]) и
/// меняет высоту блока `value` в пределах `min..=max`. `scale` — коэффициент
/// пропорционального заполнения окна: перетаскивание на `delta` экранных
/// точек меняет сохранённую высоту на `delta / scale`.
pub fn vertical_splitter(
    ui: &mut egui::Ui,
    id_salt: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    scale: f32,
) -> SplitterOutcome {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, SPLITTER_HEIGHT), Sense::hover());
    // Стабильный id по имени разделителя: перетаскивание не сбивается при
    // перестройке блоков.
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("mst-splitter", id_salt)),
        Sense::click_and_drag(),
    );
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let mid = rect.center().y.round();
        // Классическая «ручка»: тёмная линия с подсветкой снизу.
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 6.0, mid - 1.0),
                pos2(rect.right() - 6.0, mid),
            ),
            CornerRadius::ZERO,
            BEVEL_SHADOW,
        );
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 6.0, mid),
                pos2(rect.right() - 6.0, mid + 1.0),
            ),
            CornerRadius::ZERO,
            BEVEL_LIGHT,
        );
        // Три насечки по центру — видно, что разделитель можно тянуть.
        for i in -1..=1 {
            let x = rect.center().x.round() + i as f32 * 6.0;
            painter.rect_filled(
                Rect::from_min_max(pos2(x, mid - 3.0), pos2(x + 1.0, mid + 3.0)),
                CornerRadius::ZERO,
                BEVEL_SHADOW,
            );
        }
    }
    let mut outcome = SplitterOutcome::default();
    if response.dragged() {
        let delta = response.drag_delta().y / scale.max(0.01);
        if delta.abs() > f32::EPSILON {
            let next = (*value + delta).clamp(min, max);
            if (next - *value).abs() > f32::EPSILON {
                *value = next;
                outcome.changed = true;
            }
        }
    }
    outcome.released = response.drag_stopped();
    outcome
}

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

