//! Классическая полоса прокрутки Windows 2000 (16 px, стрелки, 3D-бегунок).

use eframe::egui::{self, Color32, CornerRadius, Margin, Rect, Sense, Stroke, Vec2, pos2, vec2};

use super::*;
use super::widgets::bevel;

/// Ширина вертикальной полосы прокрутки Win2000 (точки).
pub const SCROLLBAR_WIDTH: f32 = 16.0;
/// Минимальная длина ползунка (точки) — его всегда можно ухватить мышью.
pub const SCROLLBAR_HANDLE_MIN: f32 = 20.0;
/// Сторона квадратной кнопки со стрелкой `▲` / `▼` (точки).
pub const SCROLLBAR_ARROW: f32 = 16.0;
/// Шаг прокрутки при клике по стрелке (точки).
pub const SCROLL_STEP: f32 = 24.0;
/// Доля видимой высоты, на которую прокручивает клик по дорожке (0.85).
pub const SCROLL_PAGE: f32 = 0.85;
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

/// Дельта прокрутки при перетаскивании бегунка на `drag_dy` точек (0.97.1).
///
/// Свободная часть дорожки (`track_height - thumb_height`) отображается на всю
/// доступную прокрутку (`content - viewport`), поэтому перетаскивание бегунка
/// ровно на свободный ход дорожки прокручивает контент до конца. Вырожденные
/// случаи (дорожка короче бегунка, контент целиком виден) дают `0.0`, а не
/// деление на ноль и не `NaN`.
pub fn scroll_drag_delta(
    drag_dy: f32,
    track_height: f32,
    thumb_height: f32,
    viewport: f32,
    content: f32,
) -> f32 {
    let scrollable_track = (track_height - thumb_height).max(1.0);
    let max_offset = (content - viewport).max(0.0);
    drag_dy * (max_offset / scrollable_track)
}

/// Новое смещение прокрутки после клика по дорожке: страница `viewport * 0.85`.
///
/// `up = true` — клик выше бегунка (прокрутка вверх), `false` — ниже
/// (прокрутка вниз). Результат всегда в диапазоне `0.0 ..= content - viewport`.
pub fn scroll_page_offset(offset: f32, viewport: f32, content: f32, up: bool) -> f32 {
    let max_offset = (content - viewport).max(0.0);
    let page = viewport.max(0.0) * SCROLL_PAGE;
    let next = if up { offset - page } else { offset + page };
    next.clamp(0.0, max_offset)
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

/// Нарисовать дорожку, стрелки и 3D-бегунок; вернуть новое смещение прокрутки.
///
/// Полоса полностью интерактивна (0.97.1):
/// * `▲` / `▼` — шаг [`SCROLL_STEP`] за клик;
/// * клик выше/ниже бегунка по дорожке — страница [`SCROLL_PAGE`] от видимой
///   высоты ([`scroll_page_offset`]);
/// * бегунок тянется мышью — смещение переводится в прокрутку контента через
///   [`scroll_drag_delta`], так что полный ход дорожки прокручивает до конца.
///
/// Возвращает `Some(new_offset)`, если смещение нужно применить: вызывающий
/// код передаёт его в `ScrollArea::vertical_scroll_offset` следующего кадра.
fn paint_scrollbar(
    ui: &mut egui::Ui,
    id: egui::Id,
    bar: Rect,
    offset: f32,
    viewport: f32,
    content: f32,
) -> Option<f32> {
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
    // Дорожка и бегунок интерактивны: дорожка — клик страницей, бегунок —
    // перетаскивание. Бегунок регистрируется последним и потому лежит поверх
    // дорожки, поэтому его захват мыши имеет приоритет.
    let track_response = ui.interact(track, id.with("track"), Sense::click());
    let thumb_response = ui.interact(thumb, id.with("thumb"), Sense::click_and_drag());
    if thumb_response.hovered() || thumb_response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    scroll_arrow(painter, up, up_response.is_pointer_button_down_on(), true);
    scroll_arrow(
        painter,
        down,
        down_response.is_pointer_button_down_on(),
        false,
    );
    // Бегунок: серый `#D4D0C8` с 3D-фаской; при захвате фаска вдавленная.
    painter.rect_filled(thumb, CornerRadius::ZERO, FACE);
    bevel(painter, thumb, !thumb_response.is_pointer_button_down_on());

    let max_offset = (content - viewport).max(0.0);
    let mut next: Option<f32> = None;
    if up_response.clicked() {
        next = Some(offset - SCROLL_STEP);
    }
    if down_response.clicked() {
        next = Some(offset + SCROLL_STEP);
    }
    if track_response.clicked()
        && let Some(pos) = track_response.interact_pointer_pos()
    {
        if pos.y < thumb.top() {
            next = Some(scroll_page_offset(offset, viewport, content, true));
        } else if pos.y > thumb.bottom() {
            next = Some(scroll_page_offset(offset, viewport, content, false));
        }
    }
    if thumb_response.dragged() {
        let delta = scroll_drag_delta(
            thumb_response.drag_delta().y,
            track.height(),
            thumb.height(),
            viewport,
            content,
        );
        if delta != 0.0 {
            next = Some(offset + delta);
        }
    }
    next.map(|value| value.clamp(0.0, max_offset))
}

/// Область прокрутки с классической полосой Windows 2000.
///
/// Встроенная полоса `egui` скрыта
/// (`egui::scroll_area::ScrollBarVisibility::AlwaysHidden`): ту же полосу
/// справа занимает собственная дорожка, кнопки `▲` / `▼` и 3D-бегунок, поэтому
/// ни один виджет `egui` не перехватывает клики по полосе. Когда содержимое
/// выше области, справа явно резервируется [`SCROLLBAR_WIDTH`] точек — текст не
/// залезает под полосу прокрутки.
///
/// Полоса полностью интерактивна (0.97.1): стрелки прокручивают на
/// [`SCROLL_STEP`], клик по дорожке — страницу [`SCROLL_PAGE`], бегунок
/// перетаскивается мышью. Новое смещение применяется абсолютным значением
/// через `ScrollArea::vertical_scroll_offset`, а прокрутка колёсиком мыши
/// продолжает приходить из `output.state.offset.y`.
///
/// `fill` растягивает область на всё доступное место (`auto_shrink = false`),
/// `max_height` ограничивает её. Возвращает прямоугольник нарисованной полосы
/// прокрутки (`None`, если она не нужна) — по нему окна не начинают
/// перетаскивание окна с полосы.
pub fn scroll_area(
    ui: &mut egui::Ui,
    id_salt: &str,
    max_height: Option<f32>,
    fill: bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> Option<Rect> {
    let key = egui::Id::new(("mst-scroll", id_salt));
    // Нужна ли полоса, известно только после раскладки, поэтому резерв ширины
    // берётся из прошлого кадра: ширина меняется на один кадр (как у анимаций
    // egui), и сразу же запрашивается перерисовка.
    let (pending, needed) = ui.ctx().data(|d| {
        (
            d.get_temp::<f32>(key.with("pending")),
            d.get_temp::<bool>(key.with("needed")).unwrap_or(false),
        )
    });

    let mut area = egui::ScrollArea::vertical()
        .id_salt(id_salt)
        // Стандартная полоса egui скрыта: иначе она занимает ту же полосу
        // справа и перехватывает клики по нашему Win2000-скроллбару.
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    if fill {
        area = area.auto_shrink([false, false]);
    }
    if let Some(height) = max_height {
        area = area.max_height(height);
    }
    if needed {
        // Резерв справа под полосу прокрутки: текст переносится до неё.
        let width = (ui.available_width() - SCROLLBAR_WIDTH).max(SCROLLBAR_WIDTH);
        area = area.max_width(width);
    }
    // Смещение от бегунка, дорожки или стрелок применяется один раз и только к
    // этой области (передаём абсолютное значение, а не глобальную дельту).
    if let Some(next) = pending {
        area = area.vertical_scroll_offset(next.max(0.0));
    }
    let output = area.show(ui, add_contents);
    ui.ctx().data_mut(|d| {
        let _ = d.remove_temp::<f32>(key.with("pending"));
    });
    let offset = output.state.offset.y;
    ui.ctx()
        .data_mut(|d| d.insert_temp(key.with("offset"), offset));

    let viewport = output.inner_rect;
    let content = output.content_size.y;
    // Полоса нужна только когда содержимое выше области.
    let scrollable = content > viewport.height() + 0.5;
    ui.ctx()
        .data_mut(|d| d.insert_temp(key.with("needed"), scrollable));
    // ...и когда есть место под две квадратные кнопки-стрелки.
    if !scrollable || viewport.height() <= SCROLLBAR_ARROW * 2.0 {
        return None;
    }
    let bar = Rect::from_min_max(
        pos2(viewport.right(), viewport.top()),
        pos2(viewport.right() + SCROLLBAR_WIDTH, viewport.bottom()),
    );
    if let Some(next) = paint_scrollbar(ui, key, bar, offset, viewport.height(), content) {
        ui.ctx().data_mut(|d| d.insert_temp(key.with("pending"), next));
        ui.ctx().request_repaint();
    }
    Some(bar)
}


