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

        let (stream_ready, status, monitor_count) = {
            let s = self.shared.lock();
            (s.stream_size.is_some(), s.status.clone(), s.monitors.len())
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
        } else if monitor_count < 2 {
            // Захвачен только один экран: подсказываем, как добавить второй,
            // иначе выделить область на другом мониторе невозможно
            // (версия 0.86).
            painter.text(
                egui::pos2(screen.center().x, screen.top() + 66.0),
                egui::Align2::CENTER_CENTER,
                "Захвачен один монитор: нажмите «Сменить монитор / окно…» и \
                 выделите в диалоге портала все экраны",
                egui::FontId::proportional(14.0),
                egui::Color32::from_rgb(240, 210, 120),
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

        // Дополнительные мониторы: каждый непокрытый экран получает
        // собственный безрамочный вьюпорт выделения (версия 0.86), поэтому
        // рамку можно протянуть на любом мониторе, а не только на том, где
        // находится главное окно MST.
        self.draw_extra_monitor_selectors(ctx);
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

    /// Независимые безрамочные селекторы на каждый монитор, который не покрыт
    /// основным вьюпортом (версия 0.86).
    ///
    /// Почему так: на Wayland (GNOME) `ViewportCommand::Fullscreen(true)`
    /// разворачивает окно **только на одном** мониторе — том, где окно
    /// находилось. Из-за этого при окне MST на Мониторе 1 слой выделения
    /// появлялся только там, и перевести текст на Мониторе 2 было невозможно.
    /// Теперь каждый остальной экран получает собственный вьюпорт
    /// (`show_viewport_deferred`) с фрагментом композитного кадра; рамка,
    /// протянутая на любом мониторе, пересчитывается в глобальные координаты
    /// общего холста (`global_from_local`).
    fn draw_extra_monitor_selectors(&self, ctx: &egui::Context) {
        let monitors = self.shared.monitors();
        if monitors.len() < 2 {
            return;
        }
        let Some((canvas, scale)) = self.capture_canvas(ctx, &monitors) else {
            return;
        };
        // Монитор основного fullscreen-вьюпорта второй раз не открываем.
        let covered = covered_monitor(ctx, &monitors);
        let one_shot = self.shared.is_one_shot_select();
        for (index, monitor) in monitors.iter().enumerate() {
            if covered == Some(index) {
                continue;
            }
            // Позиция монитора — абсолютная координата рабочего стола, поэтому
            // origin холста здесь не вычитается: иначе второй экран с
            // отрицательной координатой (`x = -1920`) уезжал бы за край.
            let pos = egui::pos2(monitor[0] as f32 / scale, monitor[1] as f32 / scale);
            let size = egui::vec2(monitor[2] as f32 / scale, monitor[3] as f32 / scale);
            let builder = egui::ViewportBuilder::default()
                .with_title("MST — выбор области")
                .with_app_id(crate::icon::APP_ID)
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_window_level(egui::WindowLevel::AlwaysOnTop)
                .with_position(pos)
                .with_inner_size(size);
            let shared = self.shared.clone();
            let monitor = *monitor;
            let cache = FrameTextureCache::default();
            let id = egui::ViewportId::from_hash_of((
                "mst-selector-monitor",
                monitor[0],
                monitor[1],
                index,
            ));
            ctx.show_viewport_deferred(id, builder, move |ui, _class| {
                draw_monitor_selector(ui, &shared, monitor, scale, canvas, one_shot, &cache);
            });
        }
    }

    /// Геометрия композитного холста захвата и масштаб «пиксель → точка».
    ///
    /// Источник истины — конфиг (его заполняет `capture::setup`), резервный
    /// вариант — общий прямоугольник известных мониторов (версия 0.86).
    fn capture_canvas(
        &self,
        ctx: &egui::Context,
        monitors: &[[i32; 4]],
    ) -> Option<([i32; 4], f32)> {
        let cfg = self.store.snapshot();
        let canvas = match (cfg.stream_position, cfg.stream_size) {
            (Some((px, py)), Some((sw, sh))) if sw > 0 && sh > 0 => Some([px, py, sw, sh]),
            _ => crate::capture::desktop_bounds(monitors),
        }?;
        let scale = cfg
            .scale
            .map(|s| s as f32)
            .filter(|s| *s > 0.0)
            .unwrap_or_else(|| ctx.pixels_per_point());
        let scale = if scale > 0.0 { scale } else { 1.0 };
        Some((canvas, scale))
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

/// Кэш текстуры кадра одного вьюпорта селектора.
///
/// Каждый вьюпорт имеет собственный `egui::Context` и свой менеджер текстур,
/// поэтому фрагмент композитного кадра загружается в GPU отдельно. Кадр
/// обновляется только при появлении нового (`frames_total`), а не в каждом
/// проходе (версия 0.86).
type FrameTextureCache = std::sync::Arc<std::sync::Mutex<Option<(u64, egui::TextureHandle)>>>;

/// Текстура последнего захваченного кадра для отдельного вьюпорта.
fn frame_texture(
    ctx: &egui::Context,
    shared: &crate::shared::Shared,
    cache: &FrameTextureCache,
) -> Option<egui::TextureHandle> {
    let total = shared.lock().frames_total;
    {
        let slot = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_total, texture)) = slot.as_ref()
            && *cached_total == total
        {
            return Some(texture.clone());
        }
    }
    let image = shared.lock().last_frame.clone()?;
    let mut slot = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match slot.as_mut() {
        Some((cached_total, texture)) => {
            texture.set(image, egui::TextureOptions::NEAREST);
            *cached_total = total;
            Some(texture.clone())
        }
        None => {
            let texture =
                ctx.load_texture("mst-selector-frame", image, egui::TextureOptions::NEAREST);
            *slot = Some((total, texture.clone()));
            Some(texture)
        }
    }
}

/// Площадь прямоугольника `[x, y, w, h]` (0 для вырожденных).
fn area_of(rect: [i32; 4]) -> i64 {
    if rect[2] <= 0 || rect[3] <= 0 {
        return 0;
    }
    rect[2] as i64 * rect[3] as i64
}

/// Площадь пересечения двух прямоугольников `[x, y, w, h]`.
fn intersection_area(a: [i32; 4], b: [i32; 4]) -> i64 {
    let x0 = a[0].max(b[0]) as i64;
    let y0 = a[1].max(b[1]) as i64;
    let x1 = (a[0] as i64 + a[2] as i64).min(b[0] as i64 + b[2] as i64);
    let y1 = (a[1] as i64 + a[3] as i64).min(b[1] as i64 + b[3] as i64);
    if x1 <= x0 || y1 <= y0 {
        0
    } else {
        (x1 - x0) * (y1 - y0)
    }
}

/// Какой монитор уже покрыт основным (полноэкранным) вьюпортом селектора.
///
/// На Wayland (GNOME) координаты окна композитор не сообщает (`outer_rect`
/// пуст), поэтому дополнительно сравнивается размер монитора с
/// `monitor_size` окна. `None` — определить не удалось: тогда открываются
/// вьюпорты на всех мониторах, чтобы ни один экран не остался без слоя
/// выделения (версия 0.86).
pub(super) fn covered_monitor(ctx: &egui::Context, monitors: &[[i32; 4]]) -> Option<usize> {
    if let Some(rect) = ctx.input(|i| i.viewport().outer_rect) {
        let physical = crate::shared::physical_rect(rect, ctx.pixels_per_point());
        // Монитор считается покрытым, если окно занимает хотя бы его половину:
        // края могут отличаться на несколько пикселей.
        let found = monitors
            .iter()
            .position(|monitor| intersection_area(physical, *monitor) * 2 >= area_of(*monitor));
        if found.is_some() {
            return found;
        }
    }
    let size = ctx.input(|i| i.viewport().monitor_size)?;
    let scale = ctx.pixels_per_point().max(f32::EPSILON);
    let (w, h) = ((size.x * scale).round() as i32, (size.y * scale).round() as i32);
    let matches: Vec<usize> = monitors
        .iter()
        .enumerate()
        .filter(|(_, monitor)| (monitor[2] - w).abs() <= 2 && (monitor[3] - h).abs() <= 2)
        .map(|(index, _)| index)
        .collect();
    if matches.len() == 1 {
        matches.first().copied()
    } else {
        None
    }
}

/// Локальная точка вьюпорта монитора → глобальные физические пиксели холста.
///
/// `monitor` — прямоугольник монитора `[x, y, w, h]` в координатах рабочего
/// стола, `scale` — масштаб «физический пиксель → точка». Именно так рамка,
/// протянутая на втором мониторе (`mon_x = 1920, mon_y = 0`), попадает в
/// систему координат композитного кадра (версия 0.86).
pub(super) fn global_from_local(monitor: [i32; 4], scale: f32, local: egui::Pos2) -> (i32, i32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    (
        monitor[0].saturating_add((local.x * scale).round() as i32),
        monitor[1].saturating_add((local.y * scale).round() as i32),
    )
}

/// Глобальные физические пиксели → локальная точка вьюпорта монитора.
pub(super) fn local_from_global(monitor: [i32; 4], scale: f32, global: (i32, i32)) -> egui::Pos2 {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    egui::pos2(
        (global.0 - monitor[0]) as f32 / scale,
        (global.1 - monitor[1]) as f32 / scale,
    )
}

/// UV-фрагмент композитного кадра, соответствующий одному монитору.
pub(super) fn fragment_uv(monitor: [i32; 4], canvas: [i32; 4]) -> egui::Rect {
    let cw = canvas[2].max(1) as f32;
    let ch = canvas[3].max(1) as f32;
    let u0 = ((monitor[0] - canvas[0]) as f32 / cw).clamp(0.0, 1.0);
    let v0 = ((monitor[1] - canvas[1]) as f32 / ch).clamp(0.0, 1.0);
    let u1 = ((monitor[0] - canvas[0] + monitor[2]) as f32 / cw).clamp(0.0, 1.0);
    let v1 = ((monitor[1] - canvas[1] + monitor[3]) as f32 / ch).clamp(0.0, 1.0);
    egui::Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u1, v1))
}


/// Отрисовать и обработать выделение на одном мониторе в его вьюпорте.
///
/// Внутри вьюпорта показывается фрагмент захваченного композитного кадра с
/// лёгким затемнением; координаты рамки переводятся в глобальные физические
/// пиксели и публикуются через `Shared::multi_select`, а основной вьюпорт
/// закрывает все окна выделения и отправляет область на OCR (версия 0.86).
fn draw_monitor_selector(
    ui: &mut egui::Ui,
    shared: &crate::shared::Shared,
    monitor: [i32; 4],
    scale: f32,
    canvas: [i32; 4],
    one_shot: bool,
    cache: &FrameTextureCache,
) {
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new(("mst-selector-monitor", monitor[0], monitor[1])),
    ));
    // Замороженный фрагмент кадра этого монитора: слой выделения выглядит
    // ровно как экран в момент запуска.
    if let Some(texture) = frame_texture(&ctx, shared, cache) {
        painter.image(
            texture.id(),
            screen,
            fragment_uv(monitor, canvas),
            egui::Color32::WHITE,
        );
    }
    let dim = if one_shot {
        egui::Color32::from_black_alpha(95)
    } else {
        egui::Color32::from_black_alpha(150)
    };
    painter.rect_filled(screen, egui::CornerRadius::ZERO, dim);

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
    {
        let mut state = shared.lock();
        if pressed
            && let Some(p) = pos
        {
            let global = global_from_local(monitor, scale, p);
            state.multi_select.start = Some(global);
            state.multi_select.current = Some(global);
            state.multi_select.released = false;
            state.multi_select.cancelled = false;
        }
        if down
            && state.multi_select.start.is_some()
            && let Some(p) = pos
        {
            state.multi_select.current = Some(global_from_local(monitor, scale, p));
        }
        if released {
            state.multi_select.released = true;
        }
        if escape || secondary {
            state.multi_select.cancelled = true;
        }
    }
    if released || escape || secondary {
        // Основной вьюпорт обрабатывает готовую рамку в своём кадре — будим
        // его, чтобы область ушла на OCR без задержки.
        shared.wake_ui();
    }

    let selection = {
        let state = shared.lock();
        match (state.multi_select.start, state.multi_select.current) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        }
    };
    if let Some((a, b)) = selection {
        let rect = egui::Rect::from_two_pos(
            local_from_global(monitor, scale, a),
            local_from_global(monitor, scale, b),
        );
        painter.rect_stroke(
            rect,
            egui::CornerRadius::ZERO,
            egui::Stroke::new(2.0, egui::Color32::from_rgb(90, 220, 130)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!(
                "{}×{}",
                rect.width().round() as i32,
                rect.height().round() as i32
            ),
            egui::FontId::proportional(16.0),
            egui::Color32::WHITE,
        );
    }
    painter.text(
        egui::pos2(screen.center().x, screen.top() + 40.0),
        egui::Align2::CENTER_CENTER,
        if one_shot {
            "Выделите область для разового перевода (Esc — отмена)"
        } else {
            "Выделите область для перевода (Esc — отмена)"
        },
        egui::FontId::proportional(18.0),
        egui::Color32::from_rgb(235, 235, 235),
    );
    // Вьюпорт опрашивает общее состояние выделения 20 раз в секунду.
    ctx.request_repaint_after(std::time::Duration::from_millis(50));
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Выделение, начатое на **втором** мониторе (`mon_x = 1920, mon_y = 0`),
    /// переводится в глобальные координаты композитного холста (версия 0.86).
    #[test]
    fn second_monitor_selection_maps_to_global_canvas() {
        let monitors = [[0, 0, 1920, 1080], [1920, 0, 1920, 1080]];
        let canvas = crate::capture::desktop_bounds(&monitors).expect("холст");
        assert_eq!(canvas, [0, 0, 3840, 1080]);

        // Рамка на втором мониторе: от (100, 200) до (740, 580) в точках.
        let mon = monitors[1];
        let start = global_from_local(mon, 1.0, egui::pos2(100.0, 200.0));
        let end = global_from_local(mon, 1.0, egui::pos2(740.0, 580.0));
        assert_eq!(start, (2020, 200));
        assert_eq!(end, (2660, 580));

        // Регион отсчитывается от левого верхнего угла холста (0, 0).
        let region = [
            start.0.min(end.0) - canvas[0],
            start.1.min(end.1) - canvas[1],
            (end.0 - start.0).abs(),
            (end.1 - start.1).abs(),
        ];
        assert_eq!(region, [2020, 200, 640, 380]);

        // Обратное преобразование возвращает локальные точки вьюпорта.
        assert_eq!(local_from_global(mon, 1.0, start), egui::pos2(100.0, 200.0));
    }

    /// Второй монитор слева (`x = -1920`): origin холста отрицательный, а
    /// регион по-прежнему отсчитывается от угла холста, и позиция окна
    /// селектора берётся в абсолютных координатах монитора.
    #[test]
    fn negative_origin_canvas_maps_correctly() {
        let monitors = [[-1920, 0, 1920, 1080], [0, 0, 1920, 1080]];
        let canvas = crate::capture::desktop_bounds(&monitors).expect("холст");
        assert_eq!(canvas, [-1920, 0, 3840, 1080]);

        let global = global_from_local(monitors[1], 1.0, egui::pos2(10.0, 10.0));
        assert_eq!(global, (10, 10));
        assert_eq!(global.0 - canvas[0], 1930, "смещение внутри холста");

        // Позиция безрамочного вьюпорта — абсолютная координата монитора,
        // origin холста не вычитается (иначе окно уехало бы за край).
        assert_eq!(
            egui::pos2(monitors[0][0] as f32, monitors[0][1] as f32),
            egui::pos2(-1920.0, 0.0)
        );
    }

    /// Дробный масштаб (1.5) учитывается при переводе точек в пиксели;
    /// нулевой масштаб не ломает преобразование.
    #[test]
    fn global_from_local_applies_the_scale() {
        let mon = [1920, 0, 2560, 1440];
        assert_eq!(
            global_from_local(mon, 1.5, egui::pos2(100.0, 40.0)),
            (2070, 60)
        );
        assert_eq!(global_from_local(mon, 0.0, egui::pos2(5.0, 6.0)), (1925, 6));
    }

    /// Фрагмент кадра для второго монитора — правая половина холста.
    #[test]
    fn fragment_uv_points_to_the_monitor_inside_the_canvas() {
        let canvas = [0, 0, 3840, 1080];
        let first = fragment_uv([0, 0, 1920, 1080], canvas);
        assert_eq!(
            first,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(0.5, 1.0))
        );
        let second = fragment_uv([1920, 0, 1920, 1080], canvas);
        assert_eq!(
            second,
            egui::Rect::from_min_max(egui::pos2(0.5, 0.0), egui::pos2(1.0, 1.0))
        );
        // Монитор вне холста обрезается до его границ.
        let outside = fragment_uv([5000, 0, 1920, 1080], canvas);
        assert_eq!(
            outside,
            egui::Rect::from_min_max(egui::pos2(1.0, 0.0), egui::pos2(1.0, 1.0))
        );
    }

    /// Пересечения и площади прямоугольников — основа определения монитора,
    /// покрытого основным вьюпортом.
    #[test]
    fn intersection_area_of_monitors_is_computed() {
        let a = [0, 0, 1920, 1080];
        let b = [1920, 0, 1920, 1080];
        assert_eq!(intersection_area(a, b), 0, "мониторы не пересекаются");
        assert_eq!(intersection_area(a, a), area_of(a));
        assert_eq!(intersection_area(a, [960, 0, 1920, 1080]), 960 * 1080);
        assert_eq!(area_of([0, 0, 0, 100]), 0);
    }
}

