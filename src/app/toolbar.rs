//! Верхний заголовок, меню, панель кнопок и индикаторы захвата.

use eframe::egui::{self, Color32, CornerRadius, Rect, vec2};

use crate::config::Config;
use crate::theme;

use super::*;

impl TranslatorApp {
/// Собственный заголовок окна Win2000: градиент, название, три кнопки
    /// управления (`_`, `□`/двойной квадрат, `×`) и перетаскивание окна мышью.
    pub(super) fn draw_title_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, opacity: f32) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 22.0),
            egui::Sense::click_and_drag(),
        );
        // Синий заголовок Win2000 всегда (в том числе в неактивном окне):
        // серых шапок в интерфейсе быть не должно (версия 0.64).
        theme::title_bar_background(ui.painter(), rect, true, opacity);

        // Классическая группа из трёх квадратных кнопок справа; крестик
        // отделён чуть большим отступом от кнопки развёртывания.
        let side = 16.0;
        let top = rect.center().y - side * 0.5;
        let close_rect = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 3.0 - side, top),
            egui::vec2(side, side),
        );
        let maximize_rect = egui::Rect::from_min_size(
            egui::pos2(close_rect.left() - 4.0 - side, top),
            egui::vec2(side, side),
        );
        let minimize_rect = egui::Rect::from_min_size(
            egui::pos2(maximize_rect.left() - 2.0 - side, top),
            egui::vec2(side, side),
        );
        let minimize = ui.interact(
            minimize_rect,
            ui.id().with("mst-title-minimize"),
            egui::Sense::click(),
        );
        let maximize = ui.interact(
            maximize_rect,
            ui.id().with("mst-title-maximize"),
            egui::Sense::click(),
        );
        let close = ui.interact(
            close_rect,
            ui.id().with("mst-title-close"),
            egui::Sense::click(),
        );
        let minimize = theme::tooltip(minimize, "Свернуть окно MST");
        let maximize = theme::tooltip(
            maximize,
            if maximized {
                "Восстановить размер окна"
            } else {
                "Развернуть окно на весь экран"
            },
        );
        let close = theme::tooltip(close, "Закрыть окно MST (свернуть в трей или выйти)");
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

        let title = if self.shared.is_paused() {
            format!("MST {VERSION_LABEL} — экранный переводчик [остановлен]")
        } else {
            format!("MST {VERSION_LABEL} — экранный переводчик")
        };
        theme::text_bold(
            ui.painter(),
            egui::pos2(rect.left() + 6.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &title,
            egui::FontId::proportional(12.0),
            theme::TITLE_TEXT,
        );

        if minimize.clicked() {
            self.minimize_window(ctx);
        }
        if maximize.clicked() {
            self.toggle_maximized(ctx);
        }
        if close.clicked() {
            self.request_close();
        }
        // Двойной клик по заголовку разворачивает/восстанавливает окно.
        if response.double_clicked() {
            self.toggle_maximized(ctx);
        }
        if response.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if response.drag_stopped() {
            self.persist_window_position(ctx);
        }
    }
/// Строка меню: «Файл», «Настройки», «Справка».
    pub(super) fn draw_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        let frame = egui::Frame::NONE.fill(theme::FACE);
        frame.show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                let _ = ui.menu_button("Файл", |ui| {
                    if theme::menu_item(ui, "Выбрать область экрана", true) {
                        self.enter_selector(ctx, false);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item(ui, "Перевести область…", true) {
                        self.start_snip_translate(ctx);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item(ui, "Сменить монитор / окно…", true) {
                        self.request_reselect_source();
                        theme::close_menu(ui);
                    }
                    // «Перевести сейчас» запускает полный цикл захват → OCR →
                    // перевод, поэтому доступно и без готового текста.
                    if theme::menu_item(ui, "Перевести сейчас", true) {
                        self.translate_now();
                        theme::close_menu(ui);
                    }
                    let paused = self.shared.is_paused();
                    let pause_label = if paused { "Запустить перевод" } else { "Пауза" };
                    if theme::menu_item(ui, pause_label, true) {
                        self.shared.set_paused(!paused);
                        theme::close_menu(ui);
                    }
                    let overlay = self.shared.lock().overlay_enabled;
                    let overlay_label = if overlay {
                        "Скрыть наложение"
                    } else {
                        "Показать наложение"
                    };
                    if theme::menu_item(ui, overlay_label, true) {
                        self.shared.set_overlay_enabled(!overlay);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Окно перевода",
                        Some(cfg.ui.translation_window),
                        true,
                    ) {
                        let next = !cfg.ui.translation_window;
                        self.save_ui(|c| c.translation_window = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Ручной перевод",
                        Some(cfg.ui.manual_translate_window),
                        true,
                    ) {
                        let next = !cfg.ui.manual_translate_window;
                        self.save_ui(|c| c.manual_translate_window = next);
                        theme::close_menu(ui);
                    }
                    theme::menu_separator(ui);
                    if theme::menu_item(ui, "Выход", true) {
                        self.quit_now(ctx);
                        theme::close_menu(ui);
                    }
                });

                let _ = ui.menu_button("Настройки", |ui| {
                    if theme::menu_item(ui, "Параметры…", true) {
                        self.settings_open = true;
                        self.settings_tab = SettingsTab::Languages;
                        theme::close_menu(ui);
                    }
                    theme::menu_separator(ui);
                    if theme::menu_item_checked(
                        ui,
                        "Поверх всех окон",
                        Some(cfg.ui.always_on_top),
                        true,
                    ) {
                        let next = !cfg.ui.always_on_top;
                        self.save_ui(|c| c.always_on_top = next);
                        self.set_always_on_top(ctx, next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Показывать исходный текст",
                        Some(cfg.ui.show_source),
                        true,
                    ) {
                        let next = !cfg.ui.show_source;
                        self.save_ui(|c| c.show_source = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Окно перевода",
                        Some(cfg.ui.translation_window),
                        true,
                    ) {
                        let next = !cfg.ui.translation_window;
                        self.save_ui(|c| c.translation_window = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Ручной перевод",
                        Some(cfg.ui.manual_translate_window),
                        true,
                    ) {
                        let next = !cfg.ui.manual_translate_window;
                        self.save_ui(|c| c.manual_translate_window = next);
                        theme::close_menu(ui);
                    }
                    theme::menu_separator(ui);
                    // Видимость блоков главного окна.
                    if theme::menu_item_checked(
                        ui,
                        "Панель «Перевод»",
                        Some(cfg.ui.show_translation_panel),
                        true,
                    ) {
                        let next = !cfg.ui.show_translation_panel;
                        self.save_ui(|c| c.show_translation_panel = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Панель «OCR»",
                        Some(cfg.ui.show_ocr_panel),
                        true,
                    ) {
                        let next = !cfg.ui.show_ocr_panel;
                        self.save_ui(|c| c.show_ocr_panel = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Панель «История»",
                        Some(cfg.ui.show_history_panel),
                        true,
                    ) {
                        let next = !cfg.ui.show_history_panel;
                        self.save_ui(|c| c.show_history_panel = next);
                        theme::close_menu(ui);
                    }
                    theme::menu_separator(ui);
                    if theme::menu_item_checked(
                        ui,
                        "Автозапуск",
                        Some(crate::autostart::is_installed()),
                        true,
                    ) {
                        let result = if crate::autostart::is_installed() {
                            crate::autostart::uninstall()
                        } else {
                            crate::autostart::install().map(|_| ())
                        };
                        if let Err(e) = result {
                            tracing::warn!("автозапуск: {e:#}");
                        }
                        theme::close_menu(ui);
                    }
                    theme::menu_separator(ui);
                    if theme::menu_item(ui, "Сменить монитор / окно…", true) {
                        self.request_reselect_source();
                        theme::close_menu(ui);
                    }
                    if theme::menu_item(ui, "Сбросить регион и токен", true) {
                        self.reset_region(ctx);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item(ui, "Горячие клавиши…", true) {
                        self.settings_open = true;
                        self.settings_tab = SettingsTab::System;
                        theme::close_menu(ui);
                    }
                });

                let _ = ui.menu_button("Справка", |ui| {
                    if theme::menu_item(ui, "О программе MST", true) {
                        self.about_open = true;
                        theme::close_menu(ui);
                    }
                });
            });
        });
    }
/// Статистика захвата, быстрые действия и предпросмотр.
    pub(super) fn draw_capture_panel(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let (total, status, error, width, height, frame, stream, passthrough) = {
            let s = self.shared.lock();
            (
                s.frames_total,
                s.status.clone(),
                s.error.clone(),
                s.width,
                s.height,
                s.last_frame.clone(),
                s.stream_size,
                s.passthrough,
            )
        };
        if let Some(img) = frame
            && (total != self.shown_frames || self.texture.is_none())
        {
            self.shown_frames = total;
            match &mut self.texture {
                Some(tex) => tex.set(img, egui::TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ui.ctx().load_texture(
                        "frame",
                        img,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }

        // Вместо текстового счётчика FPS/кадров — наглядный цветной индикатор:
        // зелёный кружок «Захват активен» или красный «Захват остановлен / Пауза».
        // В строке остаётся ровно одно состояние захвата (версия 0.65.1):
        // статус вида «Захват активен (capturing)» не дублируется и не
        // обрезается краем окна, а прочие сообщения переносятся на новую строку.
        let capture_active = !self.shared.is_paused() && error.is_none() && cfg.region.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            let (dot_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
            theme::status_dot(ui.painter(), dot_rect.center(), 6.0, capture_active);
            let label = if capture_active {
                "Захват активен"
            } else {
                "Захват остановлен / Пауза"
            };
            ui.label(label);
            if let Some(extra) = capture_extra_status(&status) {
                theme::separator_vertical(ui);
                ui.label(extra);
            }
        });
        if let Some(err) = &error {
            ui.horizontal(|ui| {
                self.ui_icon(ui, crate::icon::IconKind::Warning, 16.0);
                ui.colored_label(theme::ERROR_TEXT, format!("Ошибка: {err}"));
            });
        }

        // Кнопки и чекбоксы переносятся на следующую строку при сужении окна
        // (`horizontal_wrapped`), поэтому правый край ничего не обрезает.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            if theme::tooltip(
                theme::button(ui, "Выбрать область"),
                "Выделить прямоугольную область экрана для распознавания и перевода текста",
            )
            .clicked()
            {
                self.enter_selector(ui.ctx(), false);
            }
            if theme::tooltip(
                theme::button(ui, "Перевести область…"),
                "Выделить любую область экрана с лёгким затемнением для разового \
                 перевода без включения постоянного мониторинга",
            )
            .clicked()
            {
                self.start_snip_translate(ui.ctx());
            }
            if theme::tooltip(
                theme::button(ui, "Перевести сейчас"),
                "Немедленно захватить выбранную область, распознать текст и перевести",
            )
            .clicked()
            {
                self.translate_now();
            }
            // По умолчанию перевод стоит на паузе: кнопка «Старт» запускает
            // автозахват, а в активном режиме превращается в «Пауза».
            let paused = self.shared.is_paused();
            let start_label = if paused { "Старт" } else { "Пауза" };
            if theme::tooltip(
                theme::button(ui, start_label),
                "Запустить или приостановить автоматический перевод выбранной области экрана",
            )
            .clicked()
            {
                self.shared.set_paused(!paused);
            }
            let mut overlay = self.shared.lock().overlay_enabled;
            if theme::tooltip(
                theme::checkbox(ui, &mut overlay, "Наложение"),
                "Показывать прозрачный слой (оверлей) с переводом прямо поверх \
                 оригинального текста на экране",
            )
            .changed()
            {
                self.shared.set_overlay_enabled(overlay);
            }
            let mut translation_window = cfg.ui.translation_window;
            if theme::tooltip(
                theme::checkbox(ui, &mut translation_window, "Окно перевода"),
                "Открыть или скрыть отдельное компактное окно с готовым переводом",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window = translation_window);
            }
            let mut manual_window = cfg.ui.manual_translate_window;
            if theme::tooltip(
                theme::checkbox(ui, &mut manual_window, "Ручной перевод"),
                "Открыть отдельное окно для ручного ввода и перевода любого текста \
                 (как в Google Translate)",
            )
            .changed()
            {
                self.save_ui(|c| c.manual_translate_window = manual_window);
            }
            let mut pt = passthrough;
            if theme::tooltip(
                theme::checkbox(ui, &mut pt, "Сквозной клик (Space — отключить)"),
                "Пропускать клики мыши сквозь оверлей к окнам под ним. Чтобы отключить \
                 сквозной клик, нажмите клавишу Пробел (Spacebar)",
            )
            .changed()
            {
                self.set_passthrough(ui.ctx(), pt);
            }
            // Тумблер предпросмотра области
            let mut show_preview = cfg.ui.show_preview;
            if theme::tooltip(
                theme::checkbox(ui, &mut show_preview, "Превью"),
                "Показывать превью выбранной области захвата в главном окне",
            )
            .changed()
            {
                self.save_ui(|c| c.show_preview = show_preview);
            }
        });
        // Переключатели видимости блоков главного окна: выключенный блок
        // полностью скрывается, поэтому интерфейс остаётся компактным.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            ui.label("Блоки:");
            let mut show_translation = cfg.ui.show_translation_panel;
            if theme::tooltip(
                theme::checkbox(ui, &mut show_translation, "Перевод"),
                "Показать или скрыть панель «Перевод» в главном окне",
            )
            .changed()
            {
                self.save_ui(|c| c.show_translation_panel = show_translation);
            }
            let mut show_ocr = cfg.ui.show_ocr_panel;
            if theme::tooltip(
                theme::checkbox(ui, &mut show_ocr, "OCR"),
                "Показать или скрыть панель «Распознанный текст (OCR)» в главном окне",
            )
            .changed()
            {
                self.save_ui(|c| c.show_ocr_panel = show_ocr);
            }
            let mut show_history = cfg.ui.show_history_panel;
            if theme::tooltip(
                theme::checkbox(ui, &mut show_history, "История"),
                "Показать или скрыть панель «История» в главном окне",
            )
            .changed()
            {
                self.save_ui(|c| c.show_history_panel = show_history);
            }
        });

        let stream_txt = stream
            .map(|(w, h)| format!("{w}×{h} px"))
            .unwrap_or_else(|| "—".to_owned());
        let region_txt = cfg
            .region
            .map(|r| format!("x={} y={} {}×{} px", r.x, r.y, r.w, r.h))
            .unwrap_or_else(|| "не задана".to_owned());
        // Смена источника в два клика: кнопка рядом с текущим разрешением.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            if theme::tooltip(
                theme::button(ui, "Сменить монитор / окно…"),
                "Заново открыть системный диалог выбора монитора или окна для захвата",
            )
            .clicked()
            {
                self.request_reselect_source();
            }
            ui.label(format!("Разрешение захвата: {stream_txt}"));
        });
        ui.label(format!("Область: {region_txt}"));

        if cfg.ui.show_preview {
            if let Some(tex) = &self.texture {
                if width > 0 && height > 0 {
                    // Контейнер превью занимает всю ширину панели (симметричные
                    // отступы), высота подстраивается под пропорции кадра и
                    // окно; изображение вписывается по центру без обрезки.
                    let avail_w = ui.available_width().max(1.0);
                    let aspect = width as f32 / height as f32;
                    // Превью ограничено по высоте, чтобы под ним оставалось
                    // место для изменяемых панелей «Перевод»/«OCR»/«История».
                    let max_h = ui.available_height().clamp(110.0, 220.0);
                    let container_h = (avail_w / aspect).clamp(96.0, max_h);
                    let (frame_rect, _) = ui.allocate_exact_size(
                        vec2(avail_w, container_h),
                        egui::Sense::hover(),
                    );
                    let painter = ui.painter();
                    // Серый контейнер превью с двойной вдавленной 3D-рамкой.
                    painter.rect_filled(
                        frame_rect,
                        CornerRadius::ZERO,
                        theme::with_alpha(Color32::from_gray(20), 1.0),
                    );
                    theme::bevel(painter, frame_rect, false);
                    theme::bevel(painter, frame_rect.shrink(1.0), false);
                    let inner = frame_rect.shrink(3.0);
                    if cfg.region.is_some() && !self.shared.is_paused() {
                        // Изображение области с сохранением пропорций, строго
                        // по центру контейнера (letterbox по краям).
                        let image_rect =
                            theme::fit_rect(inner, vec2(width as f32, height as f32));
                        painter.image(
                            tex.id(),
                            image_rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        // Заглушка: пауза или область не выбрана.
                        let msg = if self.shared.is_paused() {
                            "Пауза"
                        } else {
                            "Область не выбрана"
                        };
                        painter.text(
                            inner.center(),
                            egui::Align2::CENTER_CENTER,
                            msg,
                            egui::FontId::proportional(13.0),
                            theme::TEXT,
                        );
                    }
                }
            } else if error.is_none() {
                ui.label("Ожидание первого кадра…");
            }
        } else {
            // Заглушка рисуется ровно один раз, когда предпросмотр выключен.
            let size = vec2(
                ui.available_width().clamp(120.0, 240.0),
                ui.available_height().clamp(80.0, 135.0),
            );
            let _ = ui.allocate_ui(size, |ui| {
                theme::output_box(ui, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.colored_label(theme::BEVEL_DARK, "Превью отключено");
                    });
                });
            });
        }
    }

    /// Классический статус-бар внизу окна со значком состояния.
    pub(super) fn draw_status_bar(&mut self, ui: &mut egui::Ui) {
        let (status, has_error, mode) = {
            let s = self.shared.lock();
            (s.status.clone(), s.error.is_some(), s.mode)
        };
        // Пауза и признак перевода читаются из lock-free зеркал/коротких
        // хелперов, не удерживая мьютекс состояния.
        let paused = self.shared.is_paused();
        let translating = self.shared.translating();
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 20.0),
            egui::Sense::hover(),
        );
        let left = if paused {
            "Перевод остановлен — нажмите «Старт»".to_owned()
        } else {
            status
        };
        // Значок Win2000 по состоянию (ошибка / загрузка / захват / настройки /
        // перевод) — компактный 16×16 слева от текста.
        let kind = status_icon_kind(&left, has_error, paused, translating, mode);
        let icon_id = self.icons.get(kind).id();
        let painter = ui.painter();
        painter.rect_filled(rect, egui::CornerRadius::ZERO, theme::FACE);
        theme::bevel(painter, rect, false);
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, rect.center().y - 8.0),
            egui::vec2(16.0, 16.0),
        );
        painter.image(
            icon_id,
            icon_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        painter.text(
            egui::pos2(rect.left() + 24.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            left,
            egui::FontId::proportional(11.0),
            theme::TEXT,
        );
        // Правый нижний угол: круглый индикатор состояния программы + версия,
        // слева от треугольного ресайз-грипа (вместо счётчика FPS).
        let program_active = !paused && !has_error;
        // Чёткий отступ 19 px от ресайз-грипа: надпись `ver. 0.86.1` не
        // упирается в уголок окна (версия 0.86.1).
        let right_x = rect.right() - theme::RESIZE_GRIP - STATUS_VERSION_GAP;
        let version_text = format!("ver. {VERSION_LABEL}");
        let galley = painter.layout_no_wrap(
            version_text,
            egui::FontId::proportional(11.0),
            theme::TEXT,
        );
        let text_pos = egui::pos2(
            right_x - galley.size().x,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, theme::TEXT);
        // Кружок состояния — слева от версии, тоже с небольшим зазором.
        theme::status_dot(
            painter,
            egui::pos2(text_pos.x - 9.0, rect.center().y),
            5.0,
            program_active,
        );
    }
}
