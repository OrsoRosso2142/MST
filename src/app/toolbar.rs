//! Верхний заголовок, меню, блок «Перевод области» и строка состояния.

use eframe::egui;

use crate::config::{self, Config};
use crate::theme;
use crate::translate::EngineKind;

use super::*;

/// Ширина выпадающего списка провайдера в верхней панели (точки).
///
/// 190 px вмещает самую длинную подпись (`Yandex (бесплатный)`,
/// `Bing / Edge (бесплатный)`) в шрифте Tahoma 13 px и вместе с кнопкой
/// «Перевести область экрана…» укладывается в стандартную ширину окна
/// 620 px без обрезки правым краем (версия 0.95.1).
pub const TOOLBAR_ENGINE_WIDTH: f32 = 190.0;

/// Ширина выпадающего списка языка OCR в верхней панели (точки).
///
/// 118 px вмещает самую длинную подпись (`Английский`, `Украинский`,
/// `Болгарский`) в шрифте Tahoma 13 px: кнопка «Перевести область экрана…»,
/// «Провайдер:» с селектором и «Язык текста:» с селектором укладываются в
/// стандартную ширину окна 620 px без обрезки (версия 0.97.1).
pub const TOOLBAR_OCR_WIDTH: f32 = 118.0;

/// Ширина выпадающего списка модели OCR в верхней панели (точки).
///
/// 165 px вмещает подписи `PP-OCRv4 Mobile` и `PP-OCRv4 Server` в шрифте
/// Tahoma 13 px вместе со стрелкой `▼` (версия 0.97.1).
pub const TOOLBAR_MODEL_WIDTH: f32 = 165.0;

/// Подпись языка распознавания в верхней панели (0.97.1).
///
/// Короткое `OCR:` заменено понятной подписью сбоку: `Язык текста: [ … ▼ ]`.
pub const OCR_LANG_LABEL: &str = "Язык текста:";

/// Подпись модели распознавания в верхней панели (0.97.1):
/// `Модель: [ PP-OCRv4 Mobile ▼ ]`.
pub const OCR_MODEL_LABEL: &str = "Модель:";

/// Профили модели OCR для быстрого выбора в верхней панели (0.97.1).
///
/// Коды — ровно [`config::OCR_MODELS`] (`ppocrv4`, `ppocrv4-server`), поэтому
/// выбор сразу пишется в `ocr.model`; подписи короткие, чтобы уместиться в
/// [`TOOLBAR_MODEL_WIDTH`].
pub const TOOLBAR_OCR_MODELS: [(&str, &str); 2] = [
    (config::OCR_MODELS[0].0, "PP-OCRv4 Mobile"),
    (config::OCR_MODELS[1].0, "PP-OCRv4 Server"),
];

/// Короткая подпись профиля модели OCR для верхней панели.
///
/// Известные профили показываются компактно (`PP-OCRv4 Mobile`,
/// `PP-OCRv4 Server`), пустое значение — как быстрый профиль по умолчанию, а
/// неизвестное имя (локальный профиль-каталог) — как есть.
pub fn toolbar_model_label(model: &str) -> &str {
    let name = model.trim();
    if name.is_empty() {
        return TOOLBAR_OCR_MODELS[0].1;
    }
    for (id, label) in TOOLBAR_OCR_MODELS {
        if name.eq_ignore_ascii_case(id) {
            return label;
        }
    }
    config::ocr_model_label(model)
}

impl TranslatorApp {
    /// Собственный заголовок окна Win2000: градиент, название, три кнопки
    /// управления (`_`, `□`/двойной квадрат, `×`) и перетаскивание окна мышью.
    pub(super) fn draw_title_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, opacity: f32) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 22.0),
            egui::Sense::click_and_drag(),
        );
        theme::title_bar_background(ui.painter(), rect, true, opacity);

        // Классическая группа из трёх квадратных кнопок справа.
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

        let title = format!("MST {VERSION_LABEL} — экранный переводчик");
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
        if response.double_clicked() {
            self.toggle_maximized(ctx);
        }
        if response.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }
}

impl TranslatorApp {
    /// Строка меню «Файл / Настройки / Справка».
    pub(super) fn draw_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        let frame = egui::Frame::NONE.fill(theme::FACE);
        frame.show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                let _ = ui.menu_button("Файл", |ui| {
                    if theme::menu_item(ui, "Перевести область экрана…", true) {
                        self.start_snip(ctx);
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
                        self.settings_tab = SettingsTab::Ocr;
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
                        "Блок «Ручной ввод»",
                        Some(cfg.ui.show_manual_input),
                        true,
                    ) {
                        let next = !cfg.ui.show_manual_input;
                        self.save_ui(|c| c.show_manual_input = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Блок «Перевод»",
                        Some(cfg.ui.show_translation),
                        true,
                    ) {
                        let next = !cfg.ui.show_translation;
                        self.save_ui(|c| c.show_translation = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Блок «Распознанный текст (OCR)»",
                        Some(cfg.ui.show_ocr_text),
                        true,
                    ) {
                        let next = !cfg.ui.show_ocr_text;
                        self.save_ui(|c| c.show_ocr_text = next);
                        theme::close_menu(ui);
                    }
                    if theme::menu_item_checked(
                        ui,
                        "Блок «История»",
                        Some(cfg.ui.show_history),
                        true,
                    ) {
                        let next = !cfg.ui.show_history;
                        self.save_ui(|c| c.show_history = next);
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
                    theme::menu_separator(ui);
                    if theme::menu_item(ui, "Горячие клавиши…", true) {
                        self.settings_open = true;
                        self.settings_tab = SettingsTab::Hotkeys;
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
}


impl TranslatorApp {
    /// Верхний блок «Перевод области экрана»: кнопка снимка, быстрый выбор
    /// провайдера перевода, статус и ошибка.
    ///
    /// Готовый перевод показывается в блоке «Перевод», а распознанный текст —
    /// в блоке «Распознанный текст (OCR)» (0.91): каждый блок можно свернуть.
    pub(super) fn draw_snip_section(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let (status, snip_active, error, ocr_status, translating) = {
            let s = self.shared.lock();
            (
                s.status.clone(),
                s.snip_active,
                s.manual_error.clone(),
                s.ocr_status.clone(),
                s.manual_translating,
            )
        };
        theme::group_box(ui, "Перевод области экрана", |ui| {
            // Кнопка снимка области и провайдер перевода — в одной строке:
            // селектор стоит рядом с кнопкой (версия 0.95.1).
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                let busy = snip_active || translating;
                if theme::tooltip(
                    theme::button(ui, "Перевести область экрана…"),
                    "Выделить область экрана (KDE Spectacle или системный портал) и перевести \
                     распознанный текст",
                )
                .clicked()
                {
                    self.start_snip(ui.ctx());
                }
                if busy {
                    ui.spinner();
                }
                self.draw_engine_picker(ui, cfg);
                // Кнопки окна результата перевода.
                self.draw_result_window_buttons(ui, cfg);
            });
            // Язык текста и модель OCR — соседние селекторы с подписями сбоку
            // (0.97.1): `Язык текста: [ Английский ▼ ]  Модель: [ PP-OCRv4 Mobile ▼ ]`.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                self.draw_ocr_lang_picker(ui, cfg);
                self.draw_ocr_model_picker(ui, cfg);
            });
            // Статус идёт отдельной строкой, чтобы селектор провайдера не
            // сдвигал его и не обрезался правым краем окна.
            ui.horizontal(|ui| {
                let line = if error.is_some() {
                    status.clone()
                } else {
                    format!("{status} · {ocr_status}")
                };
                ui.add(egui::Label::new(egui::RichText::new(line)).truncate());
            });
            if let Some(err) = &error {
                ui.horizontal(|ui| {
                    self.ui_icon(ui, crate::icon::IconKind::Warning, 16.0);
                    ui.colored_label(theme::ERROR_TEXT, format!("Ошибка: {err}"));
                });
            }
        });
    }

    /// Кнопки окна результата перевода в верхней панели.
    ///
    /// * **«Окно перевода»** — переключатель видимости: нажатый вид означает,
    ///   что окно «MST — перевод» реально открыто (`shared.result_window_visible`
    ///   из демона). Один клик показывает окно и включает настройку
    ///   `ui.translation_window` («открывать при новом переводе»), второй —
    ///   скрывает окно и выключает настройку.
    /// * **«Сквозной клик»** — только в игровом режиме: переключает
    ///   `ui.result_window_passthrough` вручную (0.95.7), чтобы перетащить HUD
    ///   за козырёк или, наоборот, закрепить окно. Автотаймеров и `Space` нет.
    fn draw_result_window_buttons(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let visible = self.shared.lock().result_window_visible;
        if theme::tooltip(
            theme::toggle_button(ui, "Окно перевода", visible),
            "Показать или скрыть отдельное окно результата перевода",
        )
        .clicked()
        {
            if !crate::ipc::send_command(&Command::ToggleResultWindow) {
                tracing::warn!("toggle-result-window не доставлен: mst.sock не отвечает");
            }
            let next = !visible;
            // Настройка «открывать окно при новом переводе» следует за кнопкой.
            self.save_ui(|c| c.translation_window = next);
            self.shared.set_status(if next {
                "Окно перевода открыто (будет открываться и при новом переводе)"
            } else {
                "Окно перевода скрыто (автопоказ выключен)"
            });
            ui.ctx().request_repaint();
        }
        if cfg.ui.result_window_game_mode
            && theme::tooltip(
                theme::toggle_button(
                    ui,
                    "Сквозной клик",
                    cfg.ui.result_window_passthrough,
                ),
                "Включить или выключить сквозной клик игрового окна перевода. \
                 Только вручную — без пробела и автотаймеров: выключите, чтобы \
                 перетащить окно за козырёк, и включите кнопкой «Закрепить»",
            )
            .clicked()
        {
            // Причина смены режима для лога: `RUST_LOG=info`.
            tracing::info!(reason = "toolbar", "кнопка «Сквозной клик» в тулбаре");
            if !crate::ipc::send_command(&Command::HudMove) {
                tracing::warn!("hud-move не доставлен: mst.sock не отвечает");
            }
        }
    }

    /// Быстрый выбор провайдера перевода в верхней панели (версия 0.95.1).
    ///
    /// Выбор сразу сохраняется в `~/.config/mst/config.json`
    /// (`translate.engine`): фоновый демон подхватывает файл по `mtime`, поэтому
    /// следующий `--snip-translate` и ручной перевод используют новый движок.
    /// Те же поля читают блок «Ручной ввод» и вкладка «Настройки → Перевод»,
    /// поэтому все три места синхронизированы.
    fn draw_engine_picker(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        ui.label("Провайдер:");
        let options: Vec<(&str, &str)> = EngineKind::ALL
            .iter()
            .map(|kind| (kind.id(), kind.label()))
            .collect();
        let current = EngineKind::parse(&cfg.translate.engine);
        let (response, picked) = theme::combo_response(
            ui,
            "mst-toolbar-engine",
            TOOLBAR_ENGINE_WIDTH,
            current.label(),
            &options,
        );
        theme::tooltip(
            response,
            "Выбор провайдера перевода для области экрана и ручного ввода",
        );
        if let Some(id) = picked
            && id != cfg.translate.engine
        {
            let id = id.to_string();
            tracing::info!(engine = %id, "провайдер перевода выбран в верхней панели");
            self.save_translate(|c| c.engine = id);
        }
    }

    /// Быстрый выбор языка распознавания текста в верхней панели (0.96.1).
    ///
    /// Список — [`config::OCR_LANGS`] (`Авто`, `Английский`, `Русский`,
    /// `Украинский`, `Болгарский`, `Японский`, `Китайский`, `Немецкий`). Выбор
    /// сразу сохраняется в `~/.config/mst/config.json` (`ocr.lang`): фоновый
    /// демон подхватывает файл по `mtime`, и следующий снимок области
    /// распознаётся уже моделью RapidOCR выбранного языка.
    fn draw_ocr_lang_picker(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        ui.label(OCR_LANG_LABEL);
        let (response, picked) = theme::combo_response(
            ui,
            "mst-toolbar-ocr-lang",
            TOOLBAR_OCR_WIDTH,
            theme::label_for(&cfg.ocr.lang, &config::OCR_LANGS),
            &config::OCR_LANGS,
        );
        theme::tooltip(
            response,
            "Язык текста на экране для распознавания (OCR): для игр на английском \
             выбирайте «Английский» (PP-OCRv4), для кириллицы — «Русский»",
        );
        if let Some(code) = picked
            && code != cfg.ocr.lang
        {
            let code = code.to_string();
            let label = theme::label_for(&code, &config::OCR_LANGS);
            tracing::info!(ocr_lang = %code, "язык OCR выбран в верхней панели");
            self.save_ocr(move |c| c.lang = code);
            self.shared.set_status(format!("Язык распознавания: {label}"));
        }
    }

    /// Быстрый выбор модели распознавания в верхней панели (0.97.1).
    ///
    /// Стоит рядом с языком текста: `Модель: [ PP-OCRv4 Mobile ▼ ]`. Список —
    /// [`TOOLBAR_OCR_MODELS`] (те же коды, что в [`config::OCR_MODELS`]:
    /// `ppocrv4` — быстрая mobile-модель, `ppocrv4-server` — точная серверная).
    /// Выбор сразу сохраняется в `~/.config/mst/config.json` (`ocr.model`):
    /// фоновый демон подхватывает файл по `mtime` и перезагружает модель
    /// RapidOCR без перезапуска.
    fn draw_ocr_model_picker(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        ui.label(OCR_MODEL_LABEL);
        let (response, picked) = theme::combo_response(
            ui,
            "mst-toolbar-ocr-model",
            TOOLBAR_MODEL_WIDTH,
            toolbar_model_label(&cfg.ocr.model),
            &TOOLBAR_OCR_MODELS,
        );
        theme::tooltip(
            response,
            "Выбор модели распознавания RapidOCR: Mobile — быстрая (по умолчанию), \
             Server — повышенная точность для сложных игровых шрифтов",
        );
        if let Some(id) = picked
            && id != cfg.ocr.model
        {
            let label = toolbar_model_label(id);
            let id = id.to_string();
            tracing::info!(ocr_model = %id, "модель OCR выбрана в верхней панели");
            self.save_ocr(move |c| c.model = id);
            self.shared.set_status(format!(
                "Модель OCR: {label} — фоновый демон перезагрузит модель"
            ));
        }
    }
}

impl TranslatorApp {
    /// Блок «Распознанный текст (OCR)»: что именно прочитал RapidOCR.
    ///
    /// `height` — высота белого поля (тянется разделителем блока).
    pub(super) fn draw_ocr_text(&mut self, ui: &mut egui::Ui, height: f32) {
        let (source, ocr_status) = {
            let s = self.shared.lock();
            (
                s.ocr_paragraphs
                    .iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                s.ocr_status.clone(),
            )
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let has_source = !source.trim().is_empty();
            if theme::tooltip(
                theme::button_enabled(ui, "Копировать", has_source),
                "Скопировать распознанный текст в буфер обмена",
            )
            .clicked()
                && has_source
            {
                ui.ctx().copy_text(source.clone());
            }
            ui.add(egui::Label::new(egui::RichText::new(ocr_status)).truncate());
        });
        // Точная высота поля распознанного текста (тянется разделителем).
        super::manual::field(
            ui,
            "mst-ocr-source-scroll",
            height.max(super::blocks::MIN_BLOCK_HEIGHT),
            |ui| {
                if source.trim().is_empty() {
                    ui.label("Распознанный текст появится здесь после перевода области экрана.");
                } else {
                    ui.label(&source);
                }
            },
        );
    }
}


impl TranslatorApp {
    /// Строка состояния внизу окна со значком состояния и версией.
    pub(super) fn draw_status_bar(&mut self, ui: &mut egui::Ui) {
        let (status, has_error, translating) = {
            let s = self.shared.lock();
            (s.status.clone(), s.error.is_some(), s.manual_translating)
        };
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 20.0),
            egui::Sense::hover(),
        );
        let kind = if has_error {
            crate::icon::IconKind::Warning
        } else if translating {
            crate::icon::IconKind::Busy
        } else {
            crate::icon::IconKind::Translate
        };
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
        // Версия — в правом нижнем углу, слева от треугольного ресайз-грипа.
        let version_text = format!("ver. {VERSION_LABEL}");
        let galley_version = painter.layout_no_wrap(
            version_text,
            egui::FontId::proportional(11.0),
            theme::TEXT,
        );
        let right_x = rect.right() - theme::RESIZE_GRIP - STATUS_VERSION_GAP;
        let text_pos = egui::pos2(
            right_x - galley_version.size().x,
            rect.center().y - galley_version.size().y * 0.5,
        );
        // Текст статуса обрезается до места перед версией.
        let status_galley = painter.layout(
            status,
            egui::FontId::proportional(11.0),
            theme::TEXT,
            (text_pos.x - 8.0 - (rect.left() + 24.0)).max(1.0),
        );
        painter.galley(
            egui::pos2(
                rect.left() + 24.0,
                rect.center().y - status_galley.size().y * 0.5,
            ),
            status_galley,
            theme::TEXT,
        );
        painter.galley(text_pos, galley_version, theme::TEXT);
        // Кружок состояния — слева от версии.
        theme::status_dot(
            painter,
            egui::pos2(text_pos.x - 9.0, rect.center().y),
            5.0,
            !has_error,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Верхняя панель предлагает все восемь движков, коды совпадают с
    /// `translate.engine` конфигурации, а селектор вместе с кнопкой
    /// «Перевести область экрана…» укладывается в стандартную ширину окна
    /// (версия 0.95.1).
    #[test]
    fn toolbar_engine_picker_lists_every_engine() {
        let options: Vec<(&str, &str)> = EngineKind::ALL
            .iter()
            .map(|kind| (kind.id(), kind.label()))
            .collect();
        assert_eq!(options.len(), 8, "движков: {}", options.len());
        for (id, label) in &options {
            assert!(!label.is_empty(), "пустая подпись для {id}");
            // Код из списка — ровно то, что сохраняется в config.json.
            assert_eq!(EngineKind::parse(id).id(), *id, "код {id} не разбирается");
        }
        for expected in [
            "Google (бесплатный)",
            "Yandex (бесплатный)",
            "Bing / Edge (бесплатный)",
            "Google Cloud v2",
            "Yandex Cloud v2",
            "OpenRouter",
        ] {
            assert!(
                options.iter().any(|(_, label)| *label == expected),
                "нет подписи «{expected}»"
            );
        }
        // 190 px селектора + кнопка (~180 px) + подпись «Провайдер:» (~65 px)
        // укладываются в 620 px окна без переноса и обрезки.
        assert!(
            (170.0..=200.0).contains(&TOOLBAR_ENGINE_WIDTH),
            "ширина селектора {} px",
            TOOLBAR_ENGINE_WIDTH
        );
    }

    /// Подсказка Win2000 на селекторе — классический жёлтый `#FFFFE1`.
    #[test]
    fn engine_picker_tooltip_is_classic_win2000_yellow() {
        assert_eq!(
            theme::TOOLTIP_BG,
            egui::Color32::from_rgb(0xFF, 0xFF, 0xE1)
        );
    }

    /// Быстрый выбор языка OCR в верхней панели (0.96.1): список содержит все
    /// языки `config::OCR_LANGS`, каждая подпись находится, а выбранный код
    /// сохраняется в `ocr.lang` и переживает запись конфигурации.
    #[test]
    fn toolbar_ocr_picker_lists_and_saves_every_language() {
        let options: Vec<(&str, &str)> = config::OCR_LANGS.to_vec();
        assert_eq!(options.len(), 8, "языков OCR: {}", options.len());
        for (code, label) in &options {
            assert!(!label.is_empty(), "пустая подпись для {code}");
            assert_eq!(
                theme::label_for(code, &config::OCR_LANGS),
                *label,
                "язык {code} не находится в списке"
            );
            // Пункт списка сохраняется в `ocr.lang` — ровно так селектор
            // вызывает `save_ocr`, и значение переживает запись config.json.
            let mut cfg = Config::default();
            cfg.ocr.lang = (*code).to_string();
            let json = serde_json::to_string(&cfg).expect("сериализация конфига");
            let back: Config = serde_json::from_str(&json).expect("десериализация конфига");
            assert_eq!(back.ocr.lang, *code, "язык {code} не сохранился");
        }
        // Подписи из требований на месте.
        assert_eq!(theme::label_for("auto", &config::OCR_LANGS), "Авто");
        assert_eq!(theme::label_for("en", &config::OCR_LANGS), "Английский");
        assert_eq!(theme::label_for("ru", &config::OCR_LANGS), "Русский");
        assert_eq!(theme::label_for("uk", &config::OCR_LANGS), "Украинский");
        assert_eq!(theme::label_for("bg", &config::OCR_LANGS), "Болгарский");
        assert_eq!(theme::label_for("ja", &config::OCR_LANGS), "Японский");
        assert_eq!(theme::label_for("zh", &config::OCR_LANGS), "Китайский");
        assert_eq!(theme::label_for("de", &config::OCR_LANGS), "Немецкий");

        // Селектор компактный: строка верхней панели укладывается в окно 620 px.
        assert!(
            (100.0..=150.0).contains(&TOOLBAR_OCR_WIDTH),
            "ширина селектора OCR {} px",
            TOOLBAR_OCR_WIDTH
        );
        // Подпись сбоку вместо короткого «OCR:» (0.97.1).
        assert_eq!(OCR_LANG_LABEL, "Язык текста:");
        // Язык текста и модель OCR стоят рядом на отдельной строке панели:
        // `Язык текста: [ … ▼ ]  Модель: [ … ▼ ]` укладывается в окно 620 px.
        let ocr_row = 95.0 + 9.0 + TOOLBAR_OCR_WIDTH + 9.0 + 70.0 + 9.0 + TOOLBAR_MODEL_WIDTH;
        assert!(ocr_row <= 620.0, "строка OCR шире окна: {ocr_row} px");
    }

    /// Быстрый выбор модели OCR на главной панели (0.97.1): оба профиля из
    /// `config::OCR_MODELS` (`ppocrv4` и `ppocrv4-server`) есть в списке, коды
    /// совпадают и сохраняются в `cfg.ocr.model`, а подписи короткие — селектор
    /// шириной 165 px не обрезает их.
    #[test]
    fn toolbar_model_picker_lists_and_saves_every_profile() {
        assert_eq!(TOOLBAR_OCR_MODELS.len(), config::OCR_MODELS.len());
        for ((id, label), (expected_id, _)) in TOOLBAR_OCR_MODELS.iter().zip(config::OCR_MODELS.iter())
        {
            assert_eq!(id, expected_id, "код профиля не совпадает с config::OCR_MODELS");
            assert!(!label.is_empty(), "пустая подпись для {id}");
            // Подпись умещается в 165 px (Tahoma 13 px — ~7 px на символ).
            assert!(
                label.chars().count() <= 20,
                "подпись «{label}» длиннее 20 символов"
            );
            // Пункт списка сохраняется в `ocr.model` — ровно так селектор
            // вызывает `save_ocr`, и значение переживает запись config.json.
            let mut cfg = Config::default();
            cfg.ocr.model = (*id).to_string();
            let json = serde_json::to_string(&cfg).expect("сериализация конфига");
            let back: Config = serde_json::from_str(&json).expect("десериализация конфига");
            assert_eq!(back.ocr.model, *id, "модель {id} не сохранилась");
        }
        // Подписи и коды из требований на месте.
        assert_eq!(TOOLBAR_OCR_MODELS[0], ("ppocrv4", "PP-OCRv4 Mobile"));
        assert_eq!(
            TOOLBAR_OCR_MODELS[1],
            ("ppocrv4-server", "PP-OCRv4 Server")
        );
        assert_eq!(toolbar_model_label("ppocrv4"), "PP-OCRv4 Mobile");
        assert_eq!(toolbar_model_label(" PPOCRv4-SERVER "), "PP-OCRv4 Server");
        assert_eq!(toolbar_model_label(""), "PP-OCRv4 Mobile");
        assert_eq!(toolbar_model_label("my-models"), "my-models");
        assert_eq!(OCR_MODEL_LABEL, "Модель:");
        assert!(
            (150.0..=180.0).contains(&TOOLBAR_MODEL_WIDTH),
            "ширина селектора модели {} px",
            TOOLBAR_MODEL_WIDTH
        );
    }
}


