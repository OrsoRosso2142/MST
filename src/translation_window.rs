//! Отдельное окно готового перевода в стиле Windows 2000.
//!
//! Окно создаётся как `deferred viewport` egui: у него собственный цикл
//! перерисовки, поэтому перевод обновляется в реальном времени, даже когда
//! главное окно свёрнуто в трей. Видимость, геометрия и прозрачность
//! сохраняются в `~/.config/screen-translator/config.json`
//! (`ui.translation_window*`).

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Rect, vec2};

use crate::config::{Config, Store};
use crate::shared::Shared;
use crate::theme;

/// Стабильный идентификатор вьюпорта окна перевода.
const VIEWPORT_SALT: &str = "mst-translation-window";
/// Размер окна по умолчанию (точки).
pub const DEFAULT_SIZE: (f32, f32) = (380.0, 240.0);
/// Минимальный размер окна (точки).
///
/// Увеличен до 240×130, чтобы при открытии заголовок, поле текста и нижняя
/// панель (`Копировать | - 100% +`) помещались полностью с запасом и не
/// обрезались снизу.
pub const MIN_SIZE: (f32, f32) = (240.0, 130.0);
/// Шаг изменения прозрачности кнопками `-` / `+`.
pub const OPACITY_STEP: f32 = 0.05;
/// Допустимый диапазон прозрачности окна перевода.
pub const OPACITY_RANGE: (f32, f32) = (0.2, 1.0);
/// Заголовок окна.
pub const TITLE: &str = "MST — перевод";

/// Ограничить прозрачность допустимым диапазоном.
pub fn clamp_opacity(value: f32) -> f32 {
    value.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1)
}

/// id вьюпорта окна перевода.
pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of(VIEWPORT_SALT)
}

/// Показать окно перевода, если оно включено в настройках.
///
/// Вызывается каждый кадр. Пока флаг `ui.translation_window` включён, вьюпорт
/// существует; после выключения egui закрывает его сам.
pub fn show(ctx: &egui::Context, shared: Shared, store: Arc<Store>) {
    let cfg = store.snapshot();
    if !cfg.ui.translation_window {
        // Окно скрыто — его экранная область не должна маскироваться в OCR.
        shared.set_translation_window_rect(None);
        return;
    }
    let (width, height) = cfg.ui.translation_window_size.unwrap_or(DEFAULT_SIZE);
    let mut builder = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_decorations(false)
        .with_resizable(true)
        .with_transparent(true)
        .with_inner_size([width.max(MIN_SIZE.0), height.max(MIN_SIZE.1)])
        .with_min_inner_size([MIN_SIZE.0, MIN_SIZE.1])
        .with_window_level(if cfg.ui.translation_window_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        })
        .with_icon(crate::icon::shared());
    if let Some((x, y)) = cfg.ui.translation_window_pos {
        builder = builder.with_position(egui::pos2(x, y));
    }
    // Прозрачность применяется к фону окна (альфа заливки) в кадре отрисовки.
    ctx.show_viewport_deferred(viewport_id(), builder, move |ui, _class| {
        draw(ui, &shared, &store);
    });
}

/// Содержимое окна перевода.
fn draw(ui: &mut egui::Ui, shared: &Shared, store: &Arc<Store>) {
    let ctx = ui.ctx().clone();
    let cfg = store.snapshot();
    let opacity = clamp_opacity(cfg.ui.translation_window_opacity);
    let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    let released = ctx.input(|i| i.pointer.any_released());
    let text = shared.lock().translation.clone().unwrap_or_default();
    let font_size = cfg.ui.font_size.clamp(9.0, 32.0);
    // Внешний прямоугольник вьюпорта: по нему рисуется толстая рамка окна и
    // вычисляются экранные координаты окна для маскирования в OCR.
    let outer_rect = ui.max_rect();

    // Экранный прямоугольник окна перевода (физические пиксели) — OCR-воркер
    // закрашивает его, чтобы не распознавать собственный перевод по кругу.
    let window_rect = ctx
        .input(|i| {
            let vp = i.viewport();
            if vp.minimized.unwrap_or(false) {
                None
            } else {
                vp.outer_rect
            }
        })
        .map(|r| crate::shared::physical_rect(r, ctx.pixels_per_point()));
    shared.set_translation_window_rect(window_rect);

    // Серый фон Win2000 на всю область окна (с учётом прозрачности).
    ui.painter().rect_filled(
        outer_rect,
        egui::CornerRadius::ZERO,
        theme::with_alpha(theme::FACE, opacity),
    );

    // Заголовок окна (верхняя панель): контрастный синий Win2000 и три кнопки.
    egui::Panel::top("mst-translation-title")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 7,
            right: 7,
            top: 7,
            bottom: 0,
        }))
        .show(ui, |ui| {
        // Синий заголовок Win2000 и три кнопки управления.
        let (title_rect, title) = ui.allocate_exact_size(
            vec2(ui.available_width(), 20.0),
            egui::Sense::click_and_drag(),
        );
        theme::title_bar_background(ui.painter(), title_rect, focused, opacity);

        let side = 15.0;
        let top = title_rect.center().y - side * 0.5;
        let close_rect = Rect::from_min_size(
            egui::pos2(title_rect.right() - 3.0 - side, top),
            vec2(side, side),
        );
        let maximize_rect = Rect::from_min_size(
            egui::pos2(close_rect.left() - 4.0 - side, top),
            vec2(side, side),
        );
        let minimize_rect = Rect::from_min_size(
            egui::pos2(maximize_rect.left() - 2.0 - side, top),
            vec2(side, side),
        );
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
        {
            let painter = ui.painter();
            theme::window_button(
                painter,
                minimize_rect,
                minimize.is_pointer_button_down_on(),
                theme::WindowGlyph::Minimize,
            );
            theme::window_button(
                painter,
                maximize_rect,
                maximize.is_pointer_button_down_on(),
                if maximized {
                    theme::WindowGlyph::Restore
                } else {
                    theme::WindowGlyph::Maximize
                },
            );
            theme::window_button(
                painter,
                close_rect,
                close.is_pointer_button_down_on(),
                theme::WindowGlyph::Close,
            );
        }
        theme::text_bold(
            ui.painter(),
            egui::pos2(title_rect.left() + 5.0, title_rect.center().y),
            egui::Align2::LEFT_CENTER,
            TITLE,
            egui::FontId::proportional(12.0),
            theme::TITLE_TEXT,
        );


        if minimize.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if maximize.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        if title.double_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        if title.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if released {
            persist_geometry(&ctx, store, &cfg);
        }
        // Крестик скрывает только окно перевода — программа продолжает работу.
        if close.clicked() || close_requested {
            if close_requested {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            persist_geometry(&ctx, store, &cfg);
            hide(&ctx, store);
        }

        });
    // конец верхней панели заголовка

    // Нижняя панель (`Копировать | - 100% +`) — отдельная bottom-панель, поэтому
    // она никогда не обрезается и не наезжает на нижнюю рамку окна. Справа
    // зарезервировано место под ресайз-грип.
    egui::Panel::bottom("mst-translation-bottom")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 7,
            right: 7 + theme::RESIZE_GRIP.round() as i8,
            top: 2,
            bottom: 7,
        }))
        .show(ui, |ui| {
            let width = ui.available_width().max(1.0);
            let inner = egui::Frame::NONE
                .fill(theme::with_alpha(theme::FACE, opacity))
                .show(ui, |ui| {
                    ui.set_min_width((width - 8.0).max(1.0));
                    ui.horizontal(|ui| {
                        if theme::button_enabled(ui, "Копировать", !text.trim().is_empty()).clicked()
                        {
                            ui.ctx().copy_text(text.clone());
                        }
                        ui.add_space(8.0);
                        if theme::button(ui, "-").clicked() {
                            set_opacity(store, opacity, -OPACITY_STEP);
                        }
                        let percent = (opacity * 100.0).round() as u32;
                        ui.label(format!("{percent}%"));
                        if theme::button(ui, "+").clicked() {
                            set_opacity(store, opacity, OPACITY_STEP);
                        }
                    });
                });
            // Вдавленная 3D-ячейка строки состояния Win2000.
            theme::bevel(ui.painter(), inner.response.rect, false);
        });

    // Центральное белое вдавленное поле перевода со скроллом.
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 7,
            right: 7,
            top: 4,
            bottom: 4,
        }))
        .show(ui, |ui| {
            let body_height = ui.available_height().max(10.0);
            theme::output_box_with_alpha(ui, opacity, |ui| {
                ui.set_min_height((body_height - 8.0).max(10.0));
                egui::ScrollArea::vertical()
                    .id_salt("mst-translation-window-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if text.trim().is_empty() {
                            ui.label("Перевод ещё не готов.");
                        } else {
                            // Label переносит строки по ширине доступной области.
                            ui.label(egui::RichText::new(&text).size(font_size));
                        }
                    });
            });
        });

    // Растягивание за 4 края и 4 угла (окно без системных украшений).
    if !maximized {
        // Зоны ресайза — по внешнему краю вьюпорта, как и рамка окна.
        if let Some(direction) = theme::resize_handles(ui, outer_rect) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
        // Классический грип Win2000 в правом нижнем углу.
        if let Some(direction) = theme::resize_grip(ui, outer_rect) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
    }

    // Объёмная рамка окна по внешнему краю (совпадает с зоной ресайза).
    theme::window_border(ui.painter(), outer_rect);

    // Собственный цикл перерисовки: текст обновляется и тогда, когда главное
    // окно скрыто в трее.
    ctx.request_repaint_after(Duration::from_millis(200));
}

/// Скрыть окно перевода (не завершая программу).
fn hide(ctx: &egui::Context, store: &Arc<Store>) {
    if let Err(e) = store.update(|c| c.ui.translation_window = false) {
        tracing::warn!("не удалось скрыть окно перевода: {e:#}");
    }
    // Прячем окно сразу; следующий проход родителя окно уже не создаёт.
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
}

/// Изменить прозрачность окна перевода на `delta` (с шагом 5 %).
fn set_opacity(store: &Arc<Store>, current: f32, delta: f32) {
    let next = (clamp_opacity(current + delta) * 100.0).round() / 100.0;
    if let Err(e) = store.update(|c| c.ui.translation_window_opacity = next) {
        tracing::warn!("не удалось сохранить прозрачность окна перевода: {e:#}");
    }
}

/// Сохранить позицию и размер окна перевода (только если они изменились).
fn persist_geometry(ctx: &egui::Context, store: &Arc<Store>, cfg: &Config) {
    let (outer, inner) = ctx.input(|i| {
        let viewport = i.viewport();
        (viewport.outer_rect, viewport.inner_rect)
    });
    let Some(outer) = outer else {
        // Wayland не сообщает координаты окна — сохранять нечего.
        return;
    };
    let pos = (outer.min.x, outer.min.y);
    let size = inner.map(|rect| (rect.width(), rect.height()));
    let pos_changed = cfg
        .ui
        .translation_window_pos
        .is_none_or(|(x, y)| (x - pos.0).abs() > 0.5 || (y - pos.1).abs() > 0.5);
    let size_changed = match (size, cfg.ui.translation_window_size) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() > 0.5 || (a.1 - b.1).abs() > 0.5,
        (Some(_), None) => true,
        (None, _) => false,
    };
    if !pos_changed && !size_changed {
        return;
    }
    if let Err(e) = store.update(|c| {
        c.ui.translation_window_pos = Some(pos);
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

    #[test]
    fn viewport_id_is_stable() {
        assert_eq!(viewport_id(), viewport_id());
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

    /// Минимальный размер окна перевода увеличен, чтобы заголовок, поле текста и
    /// нижняя панель (`Копировать | - 100% +`) помещались полностью без обрезки.
    #[test]
    fn minimum_size_fits_the_whole_layout() {
        assert!(MIN_SIZE.0 >= 240.0, "мин. ширина {}", MIN_SIZE.0);
        assert!(MIN_SIZE.1 >= 130.0, "мин. высота {}", MIN_SIZE.1);
        // Нижняя панель + заголовок + хотя бы немного белого поля.
        assert!(MIN_SIZE.1 > 20.0 + 24.0, "мин. высота {}", MIN_SIZE.1);
    }
}

