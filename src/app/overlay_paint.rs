//! Полноэкранное выделение области и прозрачный оверлей перевода.

use eframe::egui;

use crate::config::Config;
use crate::theme;

use super::*;

impl TranslatorApp {
    /// Draw the full-screen region-selection overlay.
    pub(super) fn draw_selector(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // The root Ui spans the whole window with no margin, so its `max_rect`
        // is exactly the full-screen overlay area (in points).
        let screen = ui.max_rect();
        let one_shot = self.shared.is_one_shot_select();
        let painter = ui.painter().clone();

        let (pressed, down, released) = ctx.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
            )
        });
        let pos = ctx.input(|i| i.pointer.interact_pos());

        if pressed {
            self.drag_start = pos;
            self.drag_end = pos;
        }
        if down && self.drag_start.is_some() {
            self.drag_end = pos;
        }

        let rect = match (self.drag_start, self.drag_end) {
            (Some(a), Some(b)) => Some(egui::Rect::from_two_pos(a, b)),
            _ => None,
        };
        // Разовый перевод области (0.83): экран затемняется лишь слегка, а
        // внутри выделяемой рамки затемнение полностью убирается — область
        // остаётся светлой и чёткой. Обычный выбор области затемняется сильнее.
        let dim = if one_shot {
            egui::Color32::from_black_alpha(95)
        } else {
            egui::Color32::from_black_alpha(150)
        };
        match (one_shot, rect) {
            (true, Some(r)) => {
                let r = r.intersect(screen);
                for area in [
                    egui::Rect::from_min_max(screen.left_top(), egui::pos2(screen.right(), r.top())),
                    egui::Rect::from_min_max(
                        egui::pos2(screen.left(), r.bottom()),
                        screen.right_bottom(),
                    ),
                    egui::Rect::from_min_max(
                        egui::pos2(screen.left(), r.top()),
                        egui::pos2(r.left(), r.bottom()),
                    ),
                    egui::Rect::from_min_max(
                        egui::pos2(r.right(), r.top()),
                        egui::pos2(screen.right(), r.bottom()),
                    ),
                ] {
                    if area.width() > 0.0 && area.height() > 0.0 {
                        painter.rect_filled(area, egui::CornerRadius::ZERO, dim);
                    }
                }
            }
            _ => {
                painter.rect_filled(screen, egui::CornerRadius::ZERO, dim);
            }
        }

        if let Some(r) = rect {
            let stroke = egui::Stroke::new(2.0, egui::Color32::from_rgb(90, 220, 130));
            for (p1, p2) in [
                (r.left_top(), r.right_top()),
                (r.right_top(), r.right_bottom()),
                (r.right_bottom(), r.left_bottom()),
                (r.left_bottom(), r.left_top()),
            ] {
                painter.line_segment([p1, p2], stroke);
            }
            painter.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}×{}", r.width().round() as i32, r.height().round() as i32),
                egui::FontId::proportional(16.0),
                egui::Color32::WHITE,
            );
        }

        let (stream_ready, status) = {
            let s = self.shared.lock();
            (s.stream_size.is_some(), s.status.clone())
        };
        let hint = if !stream_ready {
            "Получение потока: выберите монитор в системном диалоге портала…"
        } else if one_shot {
            "Выделите область для разового перевода (Esc — отмена)"
        } else {
            "Протяните мышью рамку — область перевода. Esc — отмена."
        };
        painter.text(
            egui::pos2(screen.center().x, screen.top() + 40.0),
            egui::Align2::CENTER_CENTER,
            hint,
            egui::FontId::proportional(18.0),
            egui::Color32::from_rgb(235, 235, 235),
        );
        if !stream_ready {
            // Статус портала: ожидание диалога, отмена выбора источника и т. п.
            painter.text(
                egui::pos2(screen.center().x, screen.top() + 66.0),
                egui::Align2::CENTER_CENTER,
                status,
                egui::FontId::proportional(14.0),
                egui::Color32::from_rgb(205, 205, 205),
            );
        }

        // Esc или правая кнопка мыши отменяют выделение: затемнение
        // закрывается, состояние программы не меняется.
        let cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape))
            || ctx.input(|i| i.pointer.secondary_pressed());
        if cancel {
            self.cancel_selector(ctx);
            return;
        }

        if released {
            let stream = self.shared.lock().stream_size;
            if let (Some(r), Some(stream)) = (rect, stream)
                && r.width() >= 8.0
                && r.height() >= 8.0
            {
                let ratio = stream.0 as f32 / screen.width().max(1.0);
                let region = crate::config::to_physical_region(
                    stream,
                    (screen.width(), screen.height()),
                    (
                        r.min.x - screen.min.x,
                        r.min.y - screen.min.y,
                        r.width(),
                        r.height(),
                    ),
                );
                if one_shot {
                    // Сохранённый `region` не меняется, пауза не снимается:
                    // отправляем ровно эту временную область на OCR/перевод и
                    // открываем окно перевода, чтобы результат был сразу виден.
                    self.shared.request_one_shot_region(region);
                    self.shared.set_status("Разовый перевод области: распознавание…");
                    self.shared.clear_one_shot_select();
                    self.reveal_translation_window(ctx);
                    tracing::info!(?region, "one-shot region selected");
                    self.drag_start = None;
                    self.drag_end = None;
                    self.enter_running(ctx);
                    return;
                }
                if let Err(e) = self.store.update(|c| {
                    c.region = Some(region);
                    c.stream_size = Some(stream);
                    c.scale = Some(ratio as f64);
                }) {
                    tracing::warn!("не удалось сохранить регион: {e:#}");
                }
                tracing::info!(?region, "region selected");
                self.enter_running(ctx);
            }
            self.drag_start = None;
            self.drag_end = None;
        }
    }

    /// Отменить выделение области и вернуться в обычное окно.
    fn cancel_selector(&mut self, ctx: &egui::Context) {
        let was_one_shot = self.shared.is_one_shot_select();
        self.shared.clear_one_shot_select();
        self.drag_start = None;
        self.drag_end = None;
        if was_one_shot {
            self.shared.set_status("Разовый перевод области отменён");
        }
        self.enter_running(ctx);
    }

    /// Открыть окно перевода (если закрыто) и вывести его на передний план.
    fn reveal_translation_window(&self, ctx: &egui::Context) {
        self.save_ui(|c| c.translation_window = true);
        self.shared.request_translation_focus();
        ctx.send_viewport_cmd_to(
            crate::translation_window::viewport_id(),
            egui::ViewportCommand::Focus,
        );
        ctx.request_repaint();
    }
/// Draw the click-through overlay window over the selected region.
    pub(super) fn draw_overlay_viewport(&self, ctx: &egui::Context, cfg: &Config) {
        if !self.shared.lock().overlay_enabled {
            return;
        }
        let Some(region) = cfg.region else {
            return;
        };
        let scale = cfg.scale.unwrap_or(1.0) as f32;
        if scale <= 0.0 {
            return;
        }
        let (px, py) = cfg.stream_position.unwrap_or((0, 0));
        let origin = egui::pos2(
            (px + region.x) as f32 / scale,
            (py + region.y) as f32 / scale,
        );
        let size = egui::vec2(
            (region.w as f32 / scale).max(1.0),
            (region.h as f32 / scale).max(1.0),
        );
        let items = self.shared.lock().overlay_items.clone();
        let blanked = self.shared.overlay_blanked();
        let opacity = cfg.ui.opacity.clamp(0.25, 1.0);
        let font_size = cfg.ui.font_size.clamp(9.0, 32.0);
        let show_source = cfg.ui.show_source;

        let builder = egui::ViewportBuilder::default()
            .with_title("MST overlay")
            .with_app_id(crate::icon::APP_ID)
            .with_icon(crate::icon::shared())
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_mouse_passthrough(true)
            .with_position(origin)
            .with_inner_size(size);

        let id = egui::ViewportId::from_hash_of("overlay");
        ctx.show_viewport_immediate(id, builder, move |vctx, _class| {
            if blanked {
                return;
            }
            let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("overlay"));
            let painter = vctx.layer_painter(layer);
            for item in &items {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(item.rect[0] as f32 / scale, item.rect[1] as f32 / scale),
                    egui::vec2(
                        (item.rect[2] as f32 / scale).max(1.0),
                        (item.rect[3] as f32 / scale).max(1.0),
                    ),
                );
                // Классическое белое поле вывода с чёрным текстом.
                painter.rect_filled(
                    rect,
                    egui::CornerRadius::ZERO,
                    theme::with_alpha(theme::FIELD_BG, opacity),
                );
                theme::bevel(&painter, rect, false);
                let mut y = rect.top() + 2.0;
                if show_source && !item.source.trim().is_empty() {
                    painter.text(
                        egui::pos2(rect.left() + 4.0, y),
                        egui::Align2::LEFT_TOP,
                        &item.source,
                        egui::FontId::proportional((font_size - 2.0).max(8.0)),
                        theme::with_alpha(theme::BEVEL_DARK, opacity),
                    );
                    y += font_size + 1.0;
                }
                painter.text(
                    egui::pos2(rect.left() + 4.0, y),
                    egui::Align2::LEFT_TOP,
                    &item.text,
                    egui::FontId::proportional(font_size),
                    theme::with_alpha(theme::TEXT, opacity),
                );
            }
        });
    }
}
