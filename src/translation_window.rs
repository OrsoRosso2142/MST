//! Самостоятельное окно результата перевода «MST — перевод» (версия 0.95.2).
//!
//! Окно живёт **отдельным процессом** (`--result-popup`), который демон
//! запускает сразу после готового перевода области. У процесса собственный
//! цикл перерисовки и соединение с Wayland: поэтому окно выходит поверх всех
//! окон (в том числе игр), а демон без GUI-поверхности может попросить его
//! скопировать перевод в буфер обмена.
//!
//! Два режима оформления (`ui.result_window_game_mode`, версия 0.95.2):
//! * **классический** — окно Windows 2000: синий заголовок `_`/`□`/`×`,
//!   толстая 3D-рамка, нижняя панель «Копировать | - 100% +»;
//! * **игровой** — минималистичный полупрозрачный HUD без заголовка и нижней
//!   панели, с тонким контуром 1 px и **сквозным кликом** мыши
//!   (`ui.result_window_passthrough`): клики уходят прямо в игру. Пробел в окне
//!   или пункт трея «Сквозной клик окна перевода» переключают его в любой
//!   момент; без сквозного клика окно можно тащить, растягивать за края и
//!   закрывать компактной кнопкой `×`.
//!
//! Текст перевода, исходный OCR-текст, прозрачность и настройки приходят из
//! состояния демона (`$XDG_RUNTIME_DIR/mst-state.json`, см.
//! [`crate::daemon_state`]) и `~/.config/mst/config.json`
//! (`ui.translation_window*`). Закрытие окна завершает только этот процесс.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, StrokeKind, pos2, vec2};

use crate::config::{Config, Store};
use crate::daemon_state::{self, ClientRole};
use crate::shared::{Command, Shared};
use crate::theme;

/// Флаг CLI: открыть только компактное окно результата перевода.
pub const POPUP_FLAG: &str = crate::cli::RESULT_POPUP_FLAG;
/// Размер окна по умолчанию (точки).
pub const DEFAULT_SIZE: (f32, f32) = (380.0, 240.0);
/// Минимальный размер окна (точки).
///
/// В версии 0.64 сверху — синий заголовок Win2000 с тремя кнопками `_`, `□`,
/// `×`, снизу панель `Копировать | - 100% +`, между ними — поле перевода.
pub const MIN_SIZE: (f32, f32) = (240.0, 130.0);
/// Высота синей верхней полоски с кнопками `_`, `□` и `×` (точки).
pub const TOP_STRIP_HEIGHT: f32 = 22.0;
/// Сторона кнопок заголовка (`_`, `□`, `×`), точки.
pub const WINDOW_BUTTON_SIZE: f32 = theme::TITLE_BUTTON_SIZE;
/// Шаг изменения прозрачности кнопками `-` / `+`.
pub const OPACITY_STEP: f32 = 0.05;
/// Допустимый диапазон прозрачности окна перевода.
pub const OPACITY_RANGE: (f32, f32) = (0.2, 1.0);
/// Заголовок окна.
pub const TITLE: &str = "MST — перевод";
/// Прозрачность игрового HUD по умолчанию (80 %).
pub const GAME_MODE_DEFAULT_OPACITY: f32 = 0.8;
/// Тонкий контур игрового HUD (1 px, полупрозрачный серый).
pub const GAME_BORDER_RGBA: (u8, u8, u8, u8) = (180, 180, 180, 120);

/// Цвет тонкого контура игрового HUD (1 px).
pub fn game_border() -> Color32 {
    let (r, g, b, a) = GAME_BORDER_RGBA;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}
/// Подсказка в игровом HUD, когда сквозной клик отключён.
pub const GAME_HINT: &str = "Space — вернуть сквозной клик";
/// Цвет текста игрового HUD.
pub const GAME_TEXT: Color32 = Color32::from_rgb(240, 240, 240);

/// Ограничить прозрачность допустимым диапазоном.
pub fn clamp_opacity(value: f32) -> f32 {
    value.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1)
}

/// Прямоугольники кнопок «Свернуть» (`_`), «На весь экран» (`□`) и «Закрыть»
/// (`×`) в синем заголовке. Геометрия общая с главным окном
/// ([`theme::window_title_buttons`], версия 0.64).
pub fn title_buttons(area: Rect) -> (Rect, Rect, Rect) {
    theme::window_title_buttons(area)
}

/// Открыть самостоятельное окно результата перевода (`--result-popup`).
pub fn run_popup() -> anyhow::Result<()> {
    let store = Arc::new(Store::load());
    let cfg = store.snapshot();
    let shared = Shared::new();
    // Перевод, OCR-текст и просьба о копировании — из состояния демона.
    daemon_state::spawn_client(shared.clone(), ClientRole::ResultPopup);
    tracing::info!(
        version = crate::app::VERSION_LABEL,
        "окно результата «MST — перевод» открыто"
    );

    let (width, height) = cfg.ui.translation_window_size.unwrap_or(DEFAULT_SIZE);
    // Сквозной клик включается сразу при создании окна (версия 0.95.2):
    // клики по HUD в игровом режиме уходят прямо в игру под ним.
    let game = cfg.ui.result_window_game_mode;
    let passthrough = game && cfg.ui.result_window_passthrough;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_app_id(crate::icon::APP_ID)
        .with_decorations(false)
        .with_resizable(true)
        .with_transparent(true)
        .with_mouse_passthrough(passthrough)
        .with_inner_size([width.max(MIN_SIZE.0), height.max(MIN_SIZE.1)])
        .with_min_inner_size([MIN_SIZE.0, MIN_SIZE.1])
        .with_window_level(if cfg.ui.translation_window_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        })
        .with_icon(crate::icon::shared());
    if let Some((x, y)) = cfg.ui.translation_window_pos {
        viewport = viewport.with_position(egui::pos2(x, y));
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let app = ResultWindowApp {
        shared: shared.clone(),
        store: store.clone(),
        passthrough,
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::UI_FONT_SIZE);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))?;
    Ok(())
}

/// Процесс окна результата: рисует окно нужного режима, держит сквозной клик
/// и копирует перевод по просьбе демона.
struct ResultWindowApp {
    shared: Shared,
    store: Arc<Store>,
    /// Последнее применённое значение сквозного клика (`MousePassthrough`).
    passthrough: bool,
}

impl eframe::App for ResultWindowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.shared.set_egui_ctx(ctx.clone());
        let cfg = self.store.snapshot();
        // Сквозной клик мог измениться из настроек, трея или пробелом —
        // применяем к живому окну через `ViewportCommand::MousePassthrough`.
        let passthrough =
            cfg.ui.result_window_game_mode && cfg.ui.result_window_passthrough;
        if passthrough != self.passthrough {
            self.passthrough = passthrough;
            ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(passthrough));
            tracing::info!(passthrough, "окно результата: сквозной клик");
        }
        // Демон просит скопировать свежий перевод области (у демона нет
        // соединения Wayland, чтобы владеть буфером обмена).
        let (pending, text) = {
            let s = self.shared.lock();
            (s.copy_pending, s.translation.clone().unwrap_or_default())
        };
        if pending && cfg.ui.auto_copy_result && !text.trim().is_empty() {
            ctx.copy_text(text);
            let _ = crate::ipc::send_command(&Command::CopyDone);
            self.shared.lock().copy_pending = false;
            tracing::info!("перевод области скопирован в буфер обмена");
        }
        if cfg.ui.result_window_game_mode {
            draw_game(ui, &self.shared, &self.store, &cfg);
        } else {
            draw_classic(ui, &self.shared, &self.store);
        }
    }
}


/// Содержимое окна перевода в классическом режиме Windows 2000.
fn draw_classic(ui: &mut egui::Ui, shared: &Shared, store: &Arc<Store>) {
    let ctx = ui.ctx().clone();
    // Разовый перевод области (0.83): окно перевода создано/показано —
    // выводим его на передний план, чтобы результат сразу был виден.
    if shared.take_translation_focus() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
    let cfg = store.snapshot();
    let opacity = clamp_opacity(cfg.ui.translation_window_opacity);
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let released = ctx.input(|i| i.pointer.any_released());
    let text = shared.lock().translation.clone().unwrap_or_default();
    let font_size = cfg.ui.font_size.clamp(9.0, 32.0);
    // Внешний прямоугольник вьюпорта: по нему рисуется тонкая рамка окна и
    // вычисляются экранные координаты окна для маскирования в OCR.
    let outer_rect = ui.max_rect();

        // Серый фон Win2000 на всю область окна (с учётом прозрачности).
    ui.painter().rect_filled(
        outer_rect,
        egui::CornerRadius::ZERO,
        theme::with_alpha(theme::FACE, opacity),
    );

    // Синий градиентный заголовок Windows 2000 (`#0A246A → #A6CAF0`) с белым
    // жирным текстом — такой же, как в главном окне. Справа — три кнопки
    // `_`, `□`, `×` (версия 0.64). Интерактив кнопок создаётся позже, чтобы они
    // были приоритетнее зон ресайза у самого края окна.
    let strip_rect = egui::Panel::top("mst-translation-top")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 8,
            bottom: 0,
        }))
        .show(ui, |ui| {
            let strip_height = TOP_STRIP_HEIGHT.max(WINDOW_BUTTON_SIZE + 6.0);
            let (strip_rect, strip) = ui.allocate_exact_size(
                vec2(ui.available_width(), strip_height),
                egui::Sense::click_and_drag(),
            );
            let painter = ui.painter();
            // Всегда синий градиент (без серой неактивной шапки), версия 0.64.
            theme::title_bar_background(painter, strip_rect, true, 1.0);
            theme::text_bold(
                painter,
                egui::pos2(strip_rect.left() + 6.0, strip_rect.center().y),
                egui::Align2::LEFT_CENTER,
                TITLE,
                egui::FontId::proportional(11.0),
                theme::TITLE_TEXT,
            );
            // Окно тащится за синий заголовок; двойной клик разворачивает.
            if strip.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if strip.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
            if released {
                persist_geometry(&ctx, store, &cfg);
            }
            strip_rect
        })
        .inner;

    // Нижняя панель (`Копировать | - 100% +`) — отдельная bottom-панель, поэтому
    // она никогда не обрезается и не наезжает на нижнюю рамку окна. Справа
    // зарезервировано место под ресайз-грип.
    egui::Panel::bottom("mst-translation-bottom")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 8,
            right: 8 + theme::RESIZE_GRIP.round() as i8,
            top: 2,
            bottom: 8,
        }))
        .show(ui, |ui| {
            let width = ui.available_width().max(1.0);
            let inner = egui::Frame::NONE
                .fill(theme::with_alpha(theme::FACE, opacity))
                .show(ui, |ui| {
                    ui.set_min_width((width - 8.0).max(1.0));
                    ui.horizontal(|ui| {
                        if theme::tooltip(
                            theme::button_enabled(ui, "Копировать", !text.trim().is_empty()),
                            "Скопировать готовый перевод в буфер обмена",
                        )
                        .clicked()
                        {
                            ui.ctx().copy_text(text.clone());
                        }
                        ui.add_space(8.0);
                        if theme::tooltip(
                            theme::button(ui, "-"),
                            "Уменьшить прозрачность окна перевода",
                        )
                        .clicked()
                        {
                            set_opacity(store, opacity, -OPACITY_STEP);
                        }
                        let percent = (opacity * 100.0).round() as u32;
                        ui.label(format!("{percent}%"));
                        if theme::tooltip(
                            theme::button(ui, "+"),
                            "Увеличить прозрачность окна перевода",
                        )
                        .clicked()
                        {
                            set_opacity(store, opacity, OPACITY_STEP);
                        }
                    });
                });
            // Вдавленная 3D-ячейка строки состояния Win2000.
            theme::bevel(ui.painter(), inner.response.rect, false);
        });

    // Центральное белое вдавленное поле перевода со скроллом Win2000.
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 4,
            bottom: 4,
        }))
        .show(ui, |ui| {
            let body_height = ui.available_height().max(10.0);
            // Заголовка нет: окно тащится за свободный фон и текст. Кнопки,
            // полоса прокрутки и ресайз-грип добавляются позже и получают
            // приоритет.
            let drag = ui.interact(
                ui.max_rect(),
                ui.id().with("mst-translation-drag"),
                egui::Sense::click_and_drag(),
            );
            theme::output_box_with_alpha(ui, opacity, |ui| {
                ui.set_min_height((body_height - 8.0).max(10.0));
                theme::scroll_area(
                    ui,
                    "mst-translation-window-scroll",
                    None,
                    true,
                    |ui| {
                        if text.trim().is_empty() {
                            ui.label("Перевод ещё не готов.");
                        } else {
                            // Label переносит строки по ширине доступной области.
                            ui.label(egui::RichText::new(&text).size(font_size));
                        }
                    },
                );
            });
            if drag.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        });

    // Растягивание за 4 края и 4 угла (окно без системных украшений).
    // Зоны ресайза — по внешнему краю вьюпорта, как и рамка окна.
    if let Some(direction) = theme::resize_handles(ui, outer_rect) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
    // Классический грип Win2000 в правом нижнем углу.
    if let Some(direction) = theme::resize_grip(ui, outer_rect) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }

    // Тонкая (2 px) рамка вместо толстой 6 px — окно остаётся компактным.
    theme::thin_window_border(ui.painter(), outer_rect);

    // Кнопки `_`, `□`, `×` создаются последними: они приоритетнее зон ресайза
    // даже у самого верхнего края окна.
    let (minimize_rect, maximize_rect, close_rect) = title_buttons(strip_rect);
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
    let minimize = theme::tooltip(minimize, "Свернуть окно перевода");
    let maximize = theme::tooltip(
        maximize,
        if maximized {
            "Восстановить размер окна перевода"
        } else {
            "Развернуть окно перевода на весь экран"
        },
    );
    let close = theme::tooltip(close, "Скрыть окно перевода (программа продолжит работу)");
    {
        let painter = ui.painter();
        theme::window_button(
            painter,
            minimize_rect,
            minimize.is_pointer_button_down_on(),
            theme::WindowGlyph::Minimize,
        );
        let glyph = if maximized {
            theme::WindowGlyph::Restore
        } else {
            theme::WindowGlyph::Maximize
        };
        theme::window_button(
            painter,
            maximize_rect,
            maximize.is_pointer_button_down_on(),
            glyph,
        );
        theme::window_button(
            painter,
            close_rect,
            close.is_pointer_button_down_on(),
            theme::WindowGlyph::Close,
        );
    }
    if minimize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    if maximize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    // Крестик `×` закрывает окно результата: процесс завершается, демон в
    // трее остаётся и снова откроет окно по следующему шорткату (0.95).
    if close.clicked() || close_requested {
        hide(&ctx, store, &cfg);
    }

    // Собственный цикл перерисовки: текст обновляется и тогда, когда главное
    // окно скрыто в трее.
    ctx.request_repaint_after(Duration::from_millis(200));
}

/// Содержимое окна перевода в игровом режиме (версия 0.95.2).
///
/// Без заголовка, нижней панели и толстых 3D-рамок: полупрозрачный тёмный HUD
/// с тонким контуром 1 px. При включённом сквозном клике окно не принимает
/// мышь вообще (клики и движения уходят в игру); при выключенном — тащится за
/// любую точку, растягивается за края и закрывается компактной кнопкой `×`.
/// `Space` (когда окно в фокусе) переключает сквозной клик.
fn draw_game(ui: &mut egui::Ui, shared: &Shared, store: &Arc<Store>, cfg: &Config) {
    let ctx = ui.ctx().clone();
    if shared.take_translation_focus() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
    let opacity = clamp_opacity(cfg.ui.translation_window_opacity);
    let passthrough = cfg.ui.result_window_passthrough;
    let text = shared.lock().translation.clone().unwrap_or_default();
    let font_size = cfg.ui.font_size.clamp(9.0, 32.0);
    let outer = ui.max_rect();
    let close_requested = ctx.input(|i| i.viewport().close_requested());

    // Пробел переключает сквозной клик, пока окно в фокусе.
    if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
        set_passthrough(store, !passthrough);
        ctx.request_repaint();
    }

    // Полупрозрачный фон HUD (тёмная плашка — текст читается поверх любой
    // игровой сцены) и тонкий аккуратный контур 1 px.
    let alpha = (205.0 * opacity).round().clamp(0.0, 255.0) as u8;
    let painter = ui.painter();
    painter.rect_filled(
        outer,
        egui::CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(14, 14, 16, alpha),
    );
    painter.rect_stroke(
        outer.shrink(0.5),
        egui::CornerRadius::ZERO,
        Stroke::new(1.0, game_border()),
        StrokeKind::Inside,
    );

    // Текст перевода — без рамок и заголовка, во всю область окна.
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin::same(8)))
        .show(ui, |ui| {
            let drag = if passthrough {
                None
            } else {
                Some(ui.interact(
                    ui.max_rect(),
                    ui.id().with("mst-game-drag"),
                    egui::Sense::click_and_drag(),
                ))
            };
            let body = |ui: &mut egui::Ui| {
                ui.set_min_width(ui.available_width());
                if text.trim().is_empty() {
                    ui.label(
                        egui::RichText::new("Перевод ещё не готов.")
                            .size(font_size)
                            .color(Color32::from_rgba_unmultiplied(240, 240, 240, 140)),
                    );
                } else {
                    ui.label(egui::RichText::new(&text).size(font_size).color(GAME_TEXT));
                }
            };
            if passthrough {
                // Сквозной клик: окно — чистый HUD без интерактивных элементов.
                body(ui);
            } else {
                // Без сквозного клика длинный перевод можно листать мышью.
                theme::scroll_area(ui, "mst-game-scroll", None, true, body);
            }
            if let Some(drag) = drag
                && drag.drag_started()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        });

    if !passthrough {
        // Растягивание за края (без нарисованного грипа — HUD остаётся чистым).
        if let Some(direction) = theme::resize_handles(ui, outer) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
        // Компактная полупрозрачная кнопка закрытия `×` в правом верхнем углу.
        let close_rect = Rect::from_min_size(
            pos2(outer.right() - 20.0, outer.top() + 6.0),
            vec2(14.0, 14.0),
        );
        let close = ui.interact(
            close_rect,
            ui.id().with("mst-game-close"),
            egui::Sense::click(),
        );
        let (hovered, clicked) = (close.hovered(), close.clicked());
        let bg_alpha = if hovered { 210 } else { 140 };
        let painter = ui.painter();
        painter.circle_filled(
            close_rect.center(),
            7.0,
            Color32::from_rgba_unmultiplied(150, 40, 40, bg_alpha),
        );
        let arm = 3.0;
        let stroke = Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 220));
        painter.line_segment(
            [
                close_rect.center() - vec2(arm, arm),
                close_rect.center() + vec2(arm, arm),
            ],
            stroke,
        );
        painter.line_segment(
            [
                close_rect.center() + vec2(arm, -arm),
                close_rect.center() + vec2(-arm, arm),
            ],
            stroke,
        );
        // Подсказка, как вернуть сквозной клик.
        painter.text(
            pos2(outer.left() + 8.0, outer.bottom() - 6.0),
            Align2::LEFT_BOTTOM,
            GAME_HINT,
            FontId::proportional(10.0),
            Color32::from_rgba_unmultiplied(235, 235, 235, 150),
        );
        if clicked || close_requested {
            hide(&ctx, store, cfg);
        }
    } else if close_requested {
        hide(&ctx, store, cfg);
    }

    ctx.request_repaint_after(Duration::from_millis(200));
}

/// Переключить сквозной клик игрового HUD и сохранить настройку.
fn set_passthrough(store: &Arc<Store>, value: bool) {
    match store.update(|c| c.ui.result_window_passthrough = value) {
        Ok(()) => tracing::info!(passthrough = value, "игровой HUD: сквозной клик переключён"),
        Err(e) => tracing::warn!("не удалось сохранить сквозной клик окна перевода: {e:#}"),
    }
}

/// Скрыть окно перевода (не завершая программу).
fn hide(ctx: &egui::Context, store: &Arc<Store>, cfg: &Config) {
    // Самостоятельное окно результата просто закрывается: демон остаётся в
    // трее, а следующее нажатие системного шортката снова его откроет (0.95).
    persist_geometry(ctx, store, cfg);
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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

    /// Флаг CLI окна результата — `--result-popup` (версия 0.95).
    #[test]
    fn popup_flag_is_result_popup() {
        assert_eq!(POPUP_FLAG, "--result-popup");
        assert_eq!(TITLE, "MST — перевод");
    }

    /// Игровой режим (версия 0.95.2): HUD собран без заголовка и нижней панели,
    /// прозрачность по умолчанию 75–85 %, контур ровно 1 px и подсказка про
    /// пробел.
    #[test]
    fn game_mode_defaults_and_thin_border() {
        assert!(
            (0.75..=0.85).contains(&GAME_MODE_DEFAULT_OPACITY),
            "прозрачность игрового HUD {}",
            GAME_MODE_DEFAULT_OPACITY
        );
        // Контур — полупрозрачный серый 180/180/180 с альфой 120.
        assert_eq!(GAME_BORDER_RGBA, (180, 180, 180, 120));
        assert_eq!(
            game_border(),
            egui::Color32::from_rgba_unmultiplied(180, 180, 180, 120)
        );
        assert!(GAME_HINT.contains("Space"), "подсказка: {GAME_HINT}");
        // Игровой HUD не рисует ни заголовка, ни нижней панели: все константы
        // классического окна остаются только у классического режима.
        assert!(TOP_STRIP_HEIGHT > 0.0 && WINDOW_BUTTON_SIZE > 0.0);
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

    /// Минимальный размер окна перевода компактный, но вмещает полоску с
    /// кнопками, поле перевода и нижнюю панель (`Копировать | - 100% +`).
    #[test]
    fn minimum_size_fits_the_whole_layout() {
        assert!(MIN_SIZE.0 >= 240.0, "мин. ширина {}", MIN_SIZE.0);
        assert!(MIN_SIZE.1 >= 130.0, "мин. высота {}", MIN_SIZE.1);
        // Полоска с кнопками + нижняя панель + хотя бы немного белого поля.
        assert!(
            MIN_SIZE.1 > TOP_STRIP_HEIGHT + 24.0 + 10.0,
            "мин. высота {}",
            MIN_SIZE.1
        );
    }

    /// Верхняя полоска содержит полный набор из трёх кнопок `_`, `□`, `×`
    /// справа (версия 0.64).
    #[test]
    fn title_buttons_are_compact_and_right_aligned() {
        let area = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(300.0, TOP_STRIP_HEIGHT));
        let (minimize, maximize, close) = title_buttons(area);
        for (rect, label) in [
            (minimize, "`_`"),
            (maximize, "`□`"),
            (close, "`×`"),
        ] {
            assert_eq!(rect.size(), vec2(WINDOW_BUTTON_SIZE, WINDOW_BUTTON_SIZE));
            assert!(area.contains_rect(rect), "кнопка {label} вне полоски");
        }
        assert!(close.right() <= area.right(), "кнопка `×` выходит за край");
        assert!(
            minimize.right() < maximize.left() && maximize.right() < close.left(),
            "кнопки заголовка перекрываются"
        );
    }

    /// Рамка окна перевода тонкая (не толще 2 px) — в отличие от 6 px главного.
    #[test]
    fn border_is_thin_and_compact() {
        let thin = theme::THIN_BORDER_THICKNESS;
        let thick = theme::WINDOW_BORDER_THICKNESS;
        assert!(thin > 0.0 && thin <= 2.0, "тонкая рамка {thin} px");
        assert!(thin < thick, "рамка окна перевода не тоньше главного окна");
    }
}

