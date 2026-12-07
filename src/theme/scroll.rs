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

