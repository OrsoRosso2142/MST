//! Модальные окна Win2000, синий заголовок и зоны растягивания.

use eframe::egui::{
    self, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2,
};

use super::*;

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

