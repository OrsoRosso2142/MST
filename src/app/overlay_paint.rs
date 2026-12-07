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

        // Выделение, начатое на дополнительном мониторе (Wayland).
        let multi = self.shared.lock().multi_select;
        if multi.cancelled {
            self.shared.lock().multi_select = crate::shared::MultiSelectState::default();
            self.cancel_selector(ctx);
            return;
        }
        if multi.released {
            self.shared.lock().multi_select = crate::shared::MultiSelectState::default();
            let cfg = self.store.snapshot();
            if let (
                Some(a),
                Some(b),
                Some((sw, sh)),
                Some((ox, oy)),
            ) = (multi.start, multi.current, cfg.stream_size, cfg.stream_position)
            {
                let x0 = a.0.min(b.0).clamp(ox, ox + sw);
                let y0 = a.1.min(b.1).clamp(oy, oy + sh);
                let x1 = a.0.max(b.0).clamp(ox, ox + sw);
                let y1 = a.1.max(b.1).clamp(oy, oy + sh);
                if x1 - x0 >= 8 && y1 - y0 >= 8 {
                    let region = crate::config::Region {
                        x: x0 - ox,
                        y: y0 - oy,
                        w: x1 - x0,
                        h: y1 - y0,
                    };
                    if one_shot {
                        self.shared.request_one_shot_region(region);
                        self.shared.set_status("Разовый перевод области: распознавание…");
                        self.shared.clear_one_shot_select();
                        self.reveal_translation_window(ctx);
                    } else {
                        self.commit_region(
                            ctx,
                            region,
                            (sw, sh),
                            ctx.pixels_per_point() as f64,
                        );
                    }
                    self.enter_running(ctx);
                    return;
                }
            }
        }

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
                self.commit_region(ctx, region, stream, ratio as f64);
                self.drag_start = None;
                self.drag_end = None;
                return;
            }
            self.drag_start = None;
            self.drag_end = None;
        }

        // Дополнительные мониторы на Wayland: каждый получает свой
        // полноэкранный вьюпорт, но результаты читаются раз в кадр.
        let cfg = self.store.snapshot();
        if cfg.stream_size.is_some() {
            self.draw_extra_monitor_selectors(ctx, &cfg);
        }
    }

    /// Применить выбранный регион (обычный выбор или одноразовый перевод).
    fn commit_region(
        &mut self,
        ctx: &egui::Context,
        region: crate::config::Region,
        stream: (i32, i32),
        ratio: f64,
    ) {
        if let Err(e) = self.store.update(|c| {
            c.region = Some(region);
            c.stream_size = Some(stream);
            c.scale = Some(ratio);
        }) {
            tracing::warn!("не удалось сохранить регион: {e:#}");
        }
        tracing::info!(?region, "region selected");
        self.enter_running(ctx);
    }

    /// Дополнительные полноэкранные селекторы на каждый монитор (Wayland).
    fn draw_extra_monitor_selectors(
        &self,
        ctx: &egui::Context,
        cfg: &crate::config::Config,
    ) {
        if !wayland_session() {
            return;
        }
        let monitors = self.shared.monitors();
        if monitors.len() < 2 {
            return;
        }
        let (Some((ox, oy)), Some((sw, sh))) = (cfg.stream_position, cfg.stream_size) else {
            return;
        };
        let scale = cfg.scale.unwrap_or(1.0) as f32;
        if scale <= 0.0 {
            return;
        }
        let _ = (sw, sh);
        // Пропускаем монитор, на котором уже открыт основной fullscreen-селектор.
        let main_center = ctx
            .input(|i| i.viewport().outer_rect)
            .map(|r| crate::shared::physical_rect(r, ctx.pixels_per_point()))
            .map(|r| (r[0] + r[2] / 2, r[1] + r[3] / 2));
        let primary = main_center
            .and_then(|(x, y)| {
                monitors.iter().position(|m| {
                    x >= m[0] && x < m[0] + m[2] && y >= m[1] && y < m[1] + m[3]
                })
            })
            .unwrap_or(0);
        for (index, monitor) in monitors.iter().enumerate() {
            if index == primary {
                continue;
            }
            let pos = egui::pos2(
                (monitor[0] - ox) as f32 / scale,
                (monitor[1] - oy) as f32 / scale,
            );
            let size = egui::vec2(monitor[2] as f32 / scale, monitor[3] as f32 / scale);
            let builder = egui::ViewportBuilder::default()
                .with_title("MST — выбор области")
                .with_app_id(crate::icon::APP_ID)
                .with_decorations(false)
                .with_transparent(true)
                .with_window_level(egui::WindowLevel::AlwaysOnTop)
                .with_position(pos)
                .with_inner_size(size);
            let shared = self.shared.clone();
            let monitor = *monitor;
            let id = egui::ViewportId::from_hash_of(("mst-extra-selector", index));
            ctx.show_viewport_immediate(id, builder, move |vctx, _class| {
                draw_extra_monitor(vctx, &shared, monitor, scale);
            });
        }
    }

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

/// Нативная Wayland-сессия (композитор ограничивает fullscreen одним экраном).
pub(super) fn wayland_session() -> bool {
    std::env::var("XDG_SESSION_TYPE")
        .map(|value| value.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Отрисовать и обработать выделение на дополнительном мониторе.
fn draw_extra_monitor(
    ctx: &egui::Context,
    shared: &crate::shared::Shared,
    monitor: [i32; 4],
    scale: f32,
) {
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new(("mst-extra-selector", monitor[0], monitor[1])),
    ));
    painter.rect_filled(
        screen,
        egui::CornerRadius::ZERO,
        egui::Color32::from_black_alpha(95),
    );

    let (pressed, down, released, pos, escape, secondary) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.pointer.interact_pos(),
            i.key_pressed(egui::Key::Escape),
            i.pointer.secondary_pressed(),
        )
    });
    let to_global = |p: egui::Pos2| {
        (
            monitor[0] + (p.x * scale).round() as i32,
            monitor[1] + (p.y * scale).round() as i32,
        )
    };
    {
        let mut state = shared.lock();
        if pressed
            && let Some(p) = pos
        {
            let global = to_global(p);
            state.multi_select.start = Some(global);
            state.multi_select.current = Some(global);
            state.multi_select.released = false;
            state.multi_select.cancelled = false;
        }
        if down
            && state.multi_select.start.is_some()
            && let Some(p) = pos
        {
            state.multi_select.current = Some(to_global(p));
        }
        if released {
            state.multi_select.released = true;
        }
        if escape || secondary {
            state.multi_select.cancelled = true;
        }
    }

    let selection = {
        let state = shared.lock();
        match (state.multi_select.start, state.multi_select.current) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        }
    };
    if let Some((a, b)) = selection {
        let to_local = |g: (i32, i32)| {
            egui::pos2(
                (g.0 - monitor[0]) as f32 / scale,
                (g.1 - monitor[1]) as f32 / scale,
            )
        };
        let rect = egui::Rect::from_two_pos(to_local(a), to_local(b));
        painter.rect_stroke(
            rect,
            egui::CornerRadius::ZERO,
            egui::Stroke::new(2.0, egui::Color32::from_rgb(90, 220, 130)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}×{}", rect.width().round() as i32, rect.height().round() as i32),
            egui::FontId::proportional(16.0),
            egui::Color32::WHITE,
        );
    }
    painter.text(
        egui::pos2(screen.center().x, screen.top() + 40.0),
        egui::Align2::CENTER_CENTER,
        "Выделите область для перевода (Esc — отмена)",
        egui::FontId::proportional(18.0),
        egui::Color32::from_rgb(235, 235, 235),
    );
    ctx.request_repaint_after(std::time::Duration::from_millis(50));
}
