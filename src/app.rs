//! Классический интерфейс MST в духе Windows 2000: собственный заголовок
//! окна, строка меню, окно настроек и оверлей перевода.
//!
//! Два режима одного eframe-окна:
//! * [`Mode::Selecting`] — полноэкранный полупрозрачный слой, где пользователь
//!   протягивает рамку области перевода;
//! * [`Mode::Running`] — компактное окно с предпросмотром захвата,
//!   распознанным текстом, переводом и историей.
//!
//! Позиция окна сохраняется в `~/.config/mst/config.json`
//! (`ui.window_pos`) и восстанавливается при следующем запуске. Под X11
//! координаты окна доступны; под Wayland композитор их не сообщает, поэтому
//! после перетаскивания позиция просто остаётся неизвестной (это логируется).

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, Rect, vec2};

use crate::config::{self, Config, ProxyConfig, Store, TranslateConfig, UiConfig};
use crate::secrets::Secrets;
use crate::shared::{Command, Mode, OverlayItem, Paragraph, Shared};
use crate::theme;
use crate::translate::worker::{Job, JobSender, Payload};
use crate::translate::EngineKind;

/// Разделы окна настроек.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Languages,
    OcrTranslate,
    Capture,
    Window,
    System,
}

/// Стартовый размер главного окна (точки).
///
/// Ширина — прежние 620 px, увеличенные на 20 % (620 · 1.2 = 744 px): строка
/// кнопок и чекбоксов тулбара (`Выбрать область` … `Сквозной клик`, `Превью`)
/// помещается целиком, правый край окна больше не обрезает последний чекбокс.
pub const WINDOW_SIZE: (f32, f32) = (744.0, 520.0);

/// Минимальный размер главного окна (точки): ширина тоже +20 %
/// (440 · 1.2 = 528 px), чтобы при сжатии элементы не вылезали за границу.
pub const MIN_WINDOW_SIZE: (f32, f32) = (528.0, 400.0);

/// Версия программы, отображаемая в заголовке окна и статус-баре.
pub const VERSION_LABEL: &str = "0.83";

/// Отступ версии в статус-баре от треугольного ресайз-грипа (точки).
///
/// Грип занимает правые [`theme::RESIZE_GRIP`] px, ещё 19 px — чёткий зазор,
/// чтобы надпись `ver. 0.83` не упиралась в уголок окна (версия 0.83).
pub const STATUS_VERSION_GAP: f32 = 19.0;

/// Родительская директория файла для кнопки «Открыть папку» в «О программе».
///
/// Возвращает `None` только для пути без родителя; для обычных файлов
/// (`…/config.json`, `…/tahoma.ttf`) — каталог, который нужно открыть.
pub fn parent_dir_for_open(path: &std::path::Path) -> Option<std::path::PathBuf> {
    path.parent().map(std::path::Path::to_path_buf)
}

/// Открыть директорию в системном файловом менеджере (`xdg-open`, best-effort).
fn open_directory(path: &std::path::Path) {
    match std::process::Command::new("xdg-open").arg(path).spawn() {
        Ok(_) => tracing::info!(path = %path.display(), "директория открыта в файловом менеджере"),
        Err(e) => tracing::warn!("не удалось открыть {}: {e}", path.display()),
    }
}

/// Заголовок языковой пары `EN -> RU` с векторной стрелкой.
///
/// Tahoma не содержит Unicode-стрелку U+2192, поэтому она рисуется
/// `theme::paint_right_arrow` (версия 0.82).
fn language_pair_heading(ui: &mut egui::Ui, from: &str, to: &str, note: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(from).strong());
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(16.0, 12.0), egui::Sense::hover());
        theme::paint_right_arrow(ui.painter(), rect, theme::TEXT);
        ui.label(egui::RichText::new(to).strong());
        ui.label(note);
    });
}

/// Блоки главного окна, высота которых регулируется (сплиттеры).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Ocr,
    Translation,
    History,
}

impl Panel {
    /// Индекс веса панели в [`TranslatorApp::panel_weights`].
    fn index(self) -> usize {
        match self {
            Panel::Ocr => 0,
            Panel::Translation => 1,
            Panel::History => 2,
        }
    }
}

impl SettingsTab {
    /// Подписи вкладок в порядке отображения.
    const ALL: [(SettingsTab, &'static str); 5] = [
        (SettingsTab::Languages, "Языки"),
        (SettingsTab::OcrTranslate, "OCR и перевод"),
        (SettingsTab::Capture, "Захват"),
        (SettingsTab::Window, "Вид"),
        (SettingsTab::System, "Система"),
    ];
}

/// eframe application state.
pub struct TranslatorApp {
    shared: Shared,
    store: Arc<Store>,
    job_tx: JobSender,
    secrets: Arc<Secrets>,
    texture: Option<egui::TextureHandle>,
    shown_frames: u64,
    drag_start: Option<egui::Pos2>,
    drag_end: Option<egui::Pos2>,
    history_query: String,
    visible: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    /// Позиция окна настроек (перетаскивается за синий заголовок).
    settings_pos: Option<egui::Pos2>,
    about_open: bool,
    /// Позиция окна «О программе MST» (перетаскивается за синий заголовок).
    about_pos: Option<egui::Pos2>,
    /// Открыт диалог подтверждения закрытия (Win2000).
    close_confirm: bool,
    /// Пользователь подтвердил полный выход — системное закрытие не отменяем.
    allow_close: bool,
    initialized: bool,
    font_path: Option<String>,
    /// Относительные «веса» высот панелей «OCR», «Перевод», «История».
    /// Меняются перетаскиванием сплиттеров; панели пропорционально
    /// растягиваются, заполняя свободную высоту окна.
    panel_weights: [f32; 3],
    /// Свободное место под единственным активным блоком (0 — блок растянут на
    /// всю доступную высоту). Меняется нижним сплиттером (версия 0.63.1).
    bottom_gap: f32,
    /// Классические значки Windows 2000 для диалогов, предупреждений и статуса.
    icons: crate::icon::UiIcons,
}

impl TranslatorApp {
    /// Build the app from the shared capture state, the config store, the
    /// translation job sender and the secret store.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        shared: Shared,
        store: Arc<Store>,
        job_tx: JobSender,
        secrets: Arc<Secrets>,
    ) -> Self {
        // Шрифт Tahoma (или безопасный fallback) и классическая тема
        // устанавливаются один раз — до первого кадра.
        let font_path = theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, theme::UI_FONT_SIZE);
        if let Some(path) = &font_path {
            tracing::info!(font = %path, "шрифт интерфейса MST");
        } else {
            tracing::warn!("Tahoma/DejaVu не найден — используется встроенный шрифт egui");
        }
        Self {
            shared,
            store,
            job_tx,
            secrets,
            texture: None,
            shown_frames: 0,
            drag_start: None,
            drag_end: None,
            history_query: String::new(),
            visible: true,
            settings_open: false,
            settings_tab: SettingsTab::Languages,
            settings_pos: None,
            about_open: false,
            about_pos: None,
            close_confirm: false,
            allow_close: false,
            initialized: false,
            font_path,
            panel_weights: [140.0, 150.0, 140.0],
            bottom_gap: 0.0,
            icons: crate::icon::UiIcons::load(&cc.egui_ctx),
        }
    }

    /// Handle a control command (tray / global shortcut / CLI socket).
    fn handle_command(&mut self, cmd: Command, ctx: &egui::Context) {
        match cmd {
            Command::ShowHide => {
                self.visible = !self.visible;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(self.visible));
            }
            Command::SelectArea => self.enter_selector(ctx, false),
            Command::TranslateNow => self.translate_now(),
            Command::SnipTranslate => self.start_snip_translate(ctx),
            Command::ToggleOverlay => {
                let next = !self.shared.lock().overlay_enabled;
                self.shared.set_overlay_enabled(next);
            }
            Command::PauseResume => {
                let next = !self.shared.is_paused();
                self.shared.set_paused(next);
            }
            Command::Quit => {
                self.quit_now(ctx);
            }
        }
    }

    /// Свернуть окно в панель задач (кнопка `_`).
    fn minimize_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    /// Развернуть окно на весь экран или восстановить прежний размер
    /// (кнопка `□` и двойной клик по заголовку).
    fn toggle_maximized(&self, ctx: &egui::Context) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }

    /// Запросить закрытие: показать диалог «свернуть в трей или закрыть?».
    fn request_close(&mut self) {
        self.close_confirm = true;
        self.visible = true;
    }

    /// Спрятать окно, оставив фоновую работу и значок в трее.
    fn minimize_to_tray(&mut self, ctx: &egui::Context) {
        self.visible = false;
        self.close_confirm = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// Подтверждённый полный выход.
    fn quit_now(&mut self, ctx: &egui::Context) {
        self.allow_close = true;
        self.close_confirm = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Queue a translation of the latest OCR result (menu / hotkey / button).
    ///
    /// Also asks the OCR worker for a forced capture → OCR → translate cycle, so
    /// the button works even when the screen has not changed since the last run
    /// or when the previous OCR result is stale/empty (e.g. after a model
    /// reload). If text is already available it is translated immediately.
    fn translate_now(&self) {
        self.shared.request_ocr_force();
        let ocr = self.shared.lock().ocr_paragraphs.clone();
        let joined: String = ocr
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if joined.trim().is_empty() {
            self.shared
                .set_translation_status("перевод по запросу: распознавание экрана…");
            return;
        }
        self.shared.set_translation_status("перевод по запросу…");
        let _ = self.job_tx.send(Job::Translate(Payload {
            text: joined,
            blocks: build_blocks(&ocr),
        }));
    }

    fn save_ui(&self, f: impl FnOnce(&mut UiConfig)) {
        if let Err(e) = self.store.update(|c| f(&mut c.ui)) {
            tracing::warn!("не удалось сохранить настройки окна: {e:#}");
        }
    }

    fn save_ocr(&self, f: impl FnOnce(&mut config::OcrConfig)) {
        if let Err(e) = self.store.update(|c| f(&mut c.ocr)) {
            tracing::warn!("не удалось сохранить настройки OCR: {e:#}");
        }
    }

    /// Сохранить блок горячих клавиш (версия 0.83).
    fn save_hotkeys(&self, f: impl FnOnce(&mut config::HotkeysConfig)) {
        if let Err(e) = self.store.update(|c| f(&mut c.hotkeys)) {
            tracing::warn!("не удалось сохранить горячие клавиши: {e:#}");
        }
    }

    /// Строка редактирования одной горячей клавиши.
    fn hotkey_row(
        &self,
        ui: &mut egui::Ui,
        label: &str,
        value: &str,
        hint: &str,
        set: impl FnOnce(&mut config::HotkeysConfig, String),
    ) {
        ui.horizontal(|ui| {
            ui.label(label);
            let mut combo = value.to_string();
            let response = theme::text_edit(ui, &mut combo, 130.0, false, hint);
            let valid_now = config::parse_hotkey(&combo).is_some();
            if response.changed() && valid_now {
                let new_value = combo.clone();
                self.save_hotkeys(|c| set(c, new_value));
            }
            if !valid_now {
                ui.colored_label(theme::ERROR_TEXT, "не распознано");
            }
        });
    }

    fn save_translate(&self, f: impl FnOnce(&mut TranslateConfig)) {
        if let Err(e) = self.store.update(|c| f(&mut c.translate)) {
            tracing::warn!("не удалось сохранить настройки перевода: {e:#}");
        }
    }

    fn save_proxy(&self, f: impl FnOnce(&mut ProxyConfig)) {
        if let Err(e) = self.store.update(|c| f(&mut c.proxy)) {
            tracing::warn!("не удалось сохранить настройки прокси: {e:#}");
        }
    }

    fn save_secret(&self, key: &str, value: &str) {
        if let Err(e) = self.secrets.set(key, value) {
            tracing::warn!("не удалось сохранить секрет {key}: {e:#}");
        }
    }

    /// Нарисовать классический значок Win2000 указанного размера в текущем `ui`.
    fn ui_icon(&self, ui: &mut egui::Ui, kind: crate::icon::IconKind, size: f32) {
        let id = self.icons.get(kind).id();
        ui.add(egui::Image::new(egui::load::SizedTexture::new(
            id,
            vec2(size, size),
        )));
    }

    /// Очистить сохранённый регион и `restore_token` и сразу предложить
    /// выбрать область заново.
    fn reset_region(&mut self, ctx: &egui::Context) {
        if let Err(e) = self.store.update(|c| {
            c.region = None;
            c.restore_token = None;
            c.stream_size = None;
            c.stream_position = None;
            c.scale = None;
        }) {
            tracing::warn!("не удалось сбросить регион: {e:#}");
        }
        tracing::info!("сохранённый регион и restore_token очищены");
        self.enter_selector(ctx, false);
    }

    /// Попросить системный портал заново выбрать монитор / окно.
    ///
    /// Захват останавливается, `restore_token` сбрасывается, и диалог портала
    /// открывается заново — без перезапуска приложения. Если сохранённая
    /// область не помещается в новый видеопоток, capture-поток сам её сбросит
    /// и предложит выбрать область заново.
    fn request_reselect_source(&mut self) {
        self.shared.request_reselect_source();
        self.shared
            .set_status("Смена монитора / окна: выберите источник в диалоге системы…");
        tracing::info!("запрошена смена монитора / окна");
    }

    /// Применить сохранённые настройки окна (поверх всех окон, прозрачность).
    fn apply_window_state(&self, ctx: &egui::Context, cfg: &Config) {
        let level = if cfg.ui.always_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        {
            let mut s = self.shared.lock();
            s.always_on_top = cfg.ui.always_on_top;
            s.passthrough = false;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(false));
    }

    /// Запомнить текущую позицию окна после перетаскивания.
    fn persist_window_position(&self, ctx: &egui::Context) {
        let Some(rect) = ctx.input(|i| i.viewport().outer_rect) else {
            tracing::debug!("позиция окна недоступна (Wayland) — сохранять нечего");
            return;
        };
        let pos = (rect.min.x, rect.min.y);
        match self.store.update(|c| c.ui.window_pos = Some(pos)) {
            Ok(()) => tracing::info!(?pos, "позиция окна сохранена"),
            Err(e) => tracing::warn!("не удалось сохранить позицию окна: {e:#}"),
        }
    }

    /// Switch the window into the full-screen selection overlay.
    ///
    /// `one_shot` включает режим разового перевода области (версия 0.83):
    /// экран затемняется слабее, внутри рамки затемнение снимается, а
    /// выбранная область не сохраняется в конфиг — она сразу уходит на OCR.
    fn enter_selector(&mut self, ctx: &egui::Context, one_shot: bool) {
        self.settings_open = false;
        self.drag_start = None;
        self.drag_end = None;
        // Разовый перевод может прийти из трея / IPC, когда главное окно
        // скрыто: полноэкранный слой выделения должен стать видимым.
        self.visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        {
            let mut s = self.shared.lock();
            s.one_shot_translate = one_shot;
        }
        self.shared.set_mode(Mode::Selecting);
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
    }

    /// Запустить режим разового перевода области (кнопка / горячая клавиша /
    /// команда `--snip-translate`, версия 0.83).
    fn start_snip_translate(&mut self, ctx: &egui::Context) {
        self.shared
            .set_status("Выделите область для разового перевода (Esc — отмена)");
        self.enter_selector(ctx, true);
    }

    /// Switch the window back to the compact running view.
    fn enter_running(&mut self, ctx: &egui::Context) {
        let cfg = self.store.snapshot();
        self.shared.set_mode(Mode::Running);
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
            WINDOW_SIZE.0,
            WINDOW_SIZE.1,
        )));
        ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(
            self.shared.lock().passthrough,
        ));
        let level = if cfg.ui.always_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
    }

    fn set_passthrough(&self, ctx: &egui::Context, value: bool) {
        self.shared.lock().passthrough = value;
        ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(value));
    }

    fn set_always_on_top(&self, ctx: &egui::Context, value: bool) {
        self.shared.lock().always_on_top = value;
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if value {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }));
    }

    /// Draw the full-screen region-selection overlay.
    fn draw_selector(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
/// Draw the compact running window in the classic Windows 2000 style.
    fn draw_running(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let cfg = self.store.snapshot();
        if !self.initialized {
            self.initialized = true;
            self.apply_window_state(ctx, &cfg);
        }

        // Перетаскивание за пустую область панели (widgets, добавленные позже,
        // получают приоритет, поэтому кнопки и поля работают как обычно).
        let background = ui.interact(
            ui.max_rect(),
            egui::Id::new("mst-window-background"),
            egui::Sense::click_and_drag(),
        );

        let opacity = cfg.ui.opacity.clamp(0.25, 1.0);
        // Внутренние отступы 10 px по горизонтали: строка меню и кнопки не
        // прижимаются к левой/правой 3D-рамке окна. Вертикальный отступ 7 px
        // держит содержимое внутри интерактивной зоны ресайза.
        let frame = egui::Frame::NONE
            .fill(theme::with_alpha(theme::FACE, opacity))
            .inner_margin(egui::Margin {
                // Отступы 12 px по бокам и 10 px снизу: кнопки не прижимаются
                // к толстой 3D-рамке окна (версия 0.64).
                left: 12,
                right: 12,
                top: 8,
                bottom: 10,
            });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            self.draw_title_bar(ui, ctx, opacity);
            self.draw_menu_bar(ui, ctx, &cfg);
            theme::separator(ui);
            egui::Panel::bottom("mst-status-bar")
                .frame(egui::Frame::NONE)
                .show(ui, |ui| self.draw_status_bar(ui));
            // Без внешнего ScrollArea: у каждого текстового поля ровно один
            // классический скроллбар Win2000, а панели заполняют высоту окна и
            // регулируются интерактивными сплиттерами.
            self.draw_capture_panel(ui, &cfg);
            self.draw_panels_with_splitters(ui, &cfg);
        });
        // Классическая объёмная рамка окна по внешнему краю.
        theme::window_border(ui.painter(), ui.max_rect());

        if background.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if background.drag_stopped() {
            self.persist_window_position(ctx);
        }

        // Свободное изменение размера за 4 края и 4 угла: окно без системных
        // украшений, поэтому курсоры и `BeginResize` обрабатываются сами.
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !maximized {
            if let Some(direction) = theme::resize_handles(ui, ui.max_rect()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
            // Классический грип Win2000 в правом нижнем углу (интерактив
            // создаётся последним, поэтому он приоритетнее зоны угла).
            if let Some(direction) = theme::resize_grip(ui, ui.max_rect()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
        }

        self.draw_settings_window(ctx, &cfg);
        self.draw_about_window(ctx);
        self.draw_overlay_viewport(ctx, &cfg);
    }

    /// Нарисовать активные блоки «OCR», «Перевод», «История» с изменяемой
    /// высотой и интерактивными сплиттерами между ними.
    ///
    /// Высоты распределяются пропорционально весам [`TranslatorApp::panel_weights`]
    /// через [`theme::layout_panel_heights`], поэтому при растягивании окна
    /// панели растягиваются, заполняя свободное пространство. Перетаскивание
    /// сплиттера меняет веса соседних панелей.
    fn draw_panels_with_splitters(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let mut active: Vec<Panel> = Vec::with_capacity(3);
        if cfg.ui.show_ocr_panel {
            active.push(Panel::Ocr);
        }
        if cfg.ui.show_translation_panel {
            active.push(Panel::Translation);
        }
        if cfg.ui.show_history_panel {
            active.push(Panel::History);
        }
        if active.is_empty() {
            return;
        }
        let n = active.len();
        if n == 1 {
            // Единственный активный блок (например, «Перевод» при скрытых
            // OCR/Истории) адаптивно растягивается на всю доступную высоту
            // окна (версия 0.63.1). Нижний сплиттер позволяет вручную уменьшить
            // его высоту: перетаскивание вверх оставляет серое место под
            // блоком, вниз — снова растягивает блок на всё окно.
            let avail = ui.available_height().max(0.0);
            let min_height = 60.0;
            let max_gap = (avail - theme::SPLITTER_HEIGHT - min_height).max(0.0);
            self.bottom_gap = self.bottom_gap.clamp(0.0, max_gap);
            let height = (avail - theme::SPLITTER_HEIGHT - self.bottom_gap).max(min_height);
            self.draw_sized_panel(ui, height, active[0], cfg);
            if let Some(delta) = theme::splitter(ui, "mst-panel-bottom-split") {
                // Тянем вниз (delta > 0) — блок выше, зазор меньше.
                self.bottom_gap = (self.bottom_gap - delta).clamp(0.0, max_gap);
            }
            return;
        }
        // Несколько блоков: место делится по весам, между блоками — сплиттеры.
        self.bottom_gap = 0.0;
        let gap = theme::SPLITTER_HEIGHT * (n.saturating_sub(1)) as f32;
        let avail = (ui.available_height() - gap).max(0.0);
        let weights: Vec<f32> = active.iter().map(|p| self.panel_weights[p.index()]).collect();
        let heights = theme::layout_panel_heights(avail, &weights, 60.0);

        for (i, kind) in active.iter().enumerate() {
            if i > 0 {
                let above = active[i - 1];
                if let Some(delta) = theme::splitter(ui, &format!("mst-panel-split-{i}")) {
                    // Тянем вниз — текущая панель становится выше, верхняя ниже.
                    let ci = kind.index();
                    let pi = above.index();
                    self.panel_weights[ci] = (self.panel_weights[ci] + delta).max(40.0);
                    self.panel_weights[pi] = (self.panel_weights[pi] - delta).max(40.0);
                }
            }
            let height = heights.get(i).copied().unwrap_or(120.0);
            self.draw_sized_panel(ui, height, *kind, cfg);
        }
    }

    /// Нарисовать один блок в прямоугольнике заданной высоты. Внутреннее
    /// содержимое клипается по границам, а текстовое поле заполняет остаток
    /// высоты и прокручивается своим единственным классическим скроллбаром.
    fn draw_sized_panel(&mut self, ui: &mut egui::Ui, height: f32, kind: Panel, cfg: &Config) {
        let width = ui.available_width().max(1.0);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(width, height.max(20.0)), egui::Sense::hover());
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                match kind {
                    Panel::Ocr => self.draw_ocr_panel(ui),
                    Panel::Translation => self.draw_translation_panel(ui, cfg),
                    Panel::History => self.draw_history_panel(ui),
                }
            },
        );
    }

/// Собственный заголовок окна Win2000: градиент, название, три кнопки
    /// управления (`_`, `□`/двойной квадрат, `×`) и перетаскивание окна мышью.
    fn draw_title_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, opacity: f32) {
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
    fn draw_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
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
    fn draw_capture_panel(&mut self, ui: &mut egui::Ui, cfg: &Config) {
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

    /// Распознанный текст в белом «вдавленном» поле.
    fn draw_ocr_panel(&mut self, ui: &mut egui::Ui) {
        let (ocr_status, ocr_runs, paragraphs) = {
            let s = self.shared.lock();
            (
                s.ocr_status.clone(),
                s.ocr_runs,
                s.ocr_paragraphs.clone(),
            )
        };
        theme::group_box(ui, "Распознанный текст (OCR)", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{ocr_status} · прогонов: {ocr_runs}"));
                if theme::tooltip(
                    theme::button(ui, "Повторить загрузку моделей"),
                    "Повторить скачивание моделей OCR, если первая загрузка не удалась",
                )
                .clicked()
                {
                    self.shared.request_ocr_retry();
                }
            });
            theme::output_box(ui, |ui| {
                if paragraphs.is_empty() {
                    ui.label("Текст пока не распознан.");
                } else {
                    // Поле заполняет панель; прокрутка — единственный
                    // классический скроллбар Win2000 (без вложенного второго).
                    let height = ui.available_height().max(40.0);
                    theme::scroll_area(ui, "mst-ocr-scroll", Some(height), true, |ui| {
                        for p in &paragraphs {
                            ui.label(&p.text);
                        }
                    });
                }
            });
        });
    }
/// Панель перевода: быстрые настройки, кнопки, результат в белом поле.
    fn draw_translation_panel(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let (translation, engine_name, status, error, translating) = {
            let s = self.shared.lock();
            (
                s.translation.clone(),
                s.translation_engine.clone(),
                s.translation_status.clone(),
                s.translation_error.clone(),
                s.translating,
            )
        };
        theme::group_box(ui, "Перевод", |ui| {
            ui.horizontal(|ui| {
                ui.label("Движок:");
                let engine_opts: Vec<(&str, &str)> = EngineKind::ALL
                    .iter()
                    .map(|kind| (kind.id(), kind.label()))
                    .collect();
                let current = EngineKind::parse(&cfg.translate.engine);
                if let Some(id) = theme::combo(
                    ui,
                    "mst-main-engine",
                    190.0,
                    current.label(),
                    &engine_opts,
                ) {
                    self.save_translate(|c| c.engine = id.to_string());
                }
                let (arrow_rect, _) = ui.allocate_exact_size(
                    egui::vec2(16.0, 12.0),
                    egui::Sense::hover(),
                );
                theme::paint_right_arrow(ui.painter(), arrow_rect, theme::TEXT);
                if let Some(code) = theme::combo(
                    ui,
                    "mst-main-target",
                    140.0,
                    theme::label_for(&cfg.translate.target_lang, &config::TRANSLATE_LANGS),
                    &config::TRANSLATE_LANGS,
                ) {
                    self.save_translate(|c| c.target_lang = code.to_string());
                }
            });
            ui.horizontal_wrapped(|ui| {
                // Полный цикл: захват → OCR → перевод (даже если текст не
                // менялся), поэтому кнопка не зависит от готового OCR.
                if theme::tooltip(
                    theme::button(ui, "Перевести сейчас"),
                    "Немедленно захватить выбранную область, распознать текст и перевести",
                )
                .clicked()
                {
                    self.translate_now();
                }
                if theme::tooltip(
                    theme::button_enabled(ui, "Проверить подключение", !translating),
                    "Проверить доступность выбранного движка перевода",
                )
                .clicked()
                {
                    let _ = self.job_tx.send(Job::Check);
                }
                let status_line = if engine_name.is_empty() {
                    status.clone()
                } else {
                    format!("{status} · {engine_name}")
                };
                ui.label(status_line);
                if translating {
                    ui.spinner();
                }
            });
            if let Some(err) = &error {
                ui.horizontal(|ui| {
                    self.ui_icon(ui, crate::icon::IconKind::Warning, 16.0);
                    ui.colored_label(theme::ERROR_TEXT, format!("Ошибка: {err}"));
                });
            }
            // В белом поле результата — только перевод: название движка
            // показывается в строке статуса выше, а не вместо пустого текста.
            theme::output_box(ui, |ui| match translation.as_deref().map(str::trim) {
                Some(text) if !text.is_empty() => {
                    // Единственный классический скроллбар Win2000 на поле,
                    // заполняющее всю доступную высоту панели.
                    let height = ui.available_height().max(40.0);
                    theme::scroll_area(ui, "mst-translation-scroll", Some(height), true, |ui| {
                        ui.label(egui::RichText::new(text).size(cfg.ui.font_size));
                    });
                }
                _ => {
                    ui.label("Перевод ещё не готов.");
                }
            });
        });
    }

    /// История переводов с поиском.
    fn draw_history_panel(&mut self, ui: &mut egui::Ui) {
        let history = self.shared.lock().history.clone();
        theme::group_box(ui, "История", |ui| {
            ui.horizontal(|ui| {
                ui.label("Поиск:");
                theme::text_edit(ui, &mut self.history_query, 220.0, false, "поиск");
            });
            theme::output_box(ui, |ui| {
                let query = self.history_query.to_lowercase();
                let visible: Vec<&crate::shared::HistoryEntry> = history
                    .iter()
                    .filter(|h| {
                        query.is_empty()
                            || h.source.to_lowercase().contains(&query)
                            || h.translation.to_lowercase().contains(&query)
                    })
                    .collect();
                if visible.is_empty() {
                    ui.label("Пока пусто.");
                } else {
                    // Единственный классический скроллбар Win2000 на поле.
                    let height = ui.available_height().max(40.0);
                    theme::scroll_area(ui, "mst-history-scroll", Some(height), true, |ui| {
                        for h in &visible {
                            let tag = if h.cached { " (кэш)" } else { "" };
                            ui.label(format!(
                                "{} -> {}{tag} [{}]",
                                h.source.replace('\n', " "),
                                h.translation.replace('\n', " "),
                                h.engine
                            ));
                        }
                    });
                }
            });
        });
    }

    /// Классический статус-бар внизу окна со значком состояния.
    fn draw_status_bar(&mut self, ui: &mut egui::Ui) {
        let (status, paused, has_error, translating, mode) = {
            let s = self.shared.lock();
            (
                s.status.clone(),
                s.paused,
                s.error.is_some(),
                s.translating,
                s.mode,
            )
        };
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
        // Чёткий отступ 19 px от ресайз-грипа: надпись `ver. 0.83` не
        // упирается в уголок окна (версия 0.83).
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
/// Модальное окно настроек в стиле Win2000 (вкладки + группы).
    ///
    /// Стандартная серая шапка egui отключена (`title_bar(false)`): сверху
    /// рисуется фирменный контрастный синий заголовок Windows 2000
    /// (`#0A246A → #A6CAF0`) с белым жирным текстом и квадратной кнопкой `×`
    /// с 3D-фаской. Окно перетаскивается за этот заголовок, а по внешнему краю
    /// идёт толстая объёмная рамка `theme::window_border`.
    fn draw_settings_window(&mut self, ctx: &egui::Context, cfg: &Config) {
        if !self.settings_open {
            return;
        }
        let mut tab = self.settings_tab;
        let mut pos = self.settings_pos.unwrap_or(egui::pos2(60.0, 60.0));
        // Единое модальное окно Win2000: контрастный заголовок, кнопка `×`,
        // перетаскивание за заголовок и толстая объёмная рамка.
        let close = theme::modal_window(
            ctx,
            "mst-settings-window",
            "Настройки MST",
            &mut pos,
            560.0,
            |ui| {
                ui.horizontal(|ui| {
                    for (candidate, label) in SettingsTab::ALL {
                        if theme::tab(ui, label, tab == candidate) {
                            tab = candidate;
                        }
                    }
                });
                theme::separator(ui);
                theme::scroll_area(ui, "mst-settings-scroll", Some(360.0), false, |ui| {
                    match tab {
                        SettingsTab::Languages => self.settings_languages(ui, cfg),
                        SettingsTab::OcrTranslate => self.settings_ocr_translate(ui, cfg),
                        SettingsTab::Capture => self.settings_capture(ui, ctx, cfg),
                        SettingsTab::Window => self.settings_appearance(ui, ctx, cfg),
                        SettingsTab::System => self.settings_system(ui, ctx, cfg),
                    }
                });
            },
        );
        self.settings_pos = Some(pos);
        self.settings_tab = tab;
        if close {
            self.settings_open = false;
        }
    }

    /// Вкладка «Языки».
    fn settings_languages(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Языки", |ui| {
            ui.horizontal(|ui| {
                ui.label("Язык оригинала (OCR):");
                if let Some(code) = theme::combo(
                    ui,
                    "cfg-ocr-lang",
                    190.0,
                    theme::label_for(&cfg.ocr.lang, &config::OCR_LANGS),
                    &config::OCR_LANGS,
                ) {
                    self.save_ocr(|c| c.lang = code.to_string());
                }
                // Активная модель видна сразу рядом со списком языка: если
                // включена латинская, это заметно ещё до первого распознавания.
                ui.label(format!(
                    "модель: {}",
                    crate::ocr::models::rec_label(&cfg.ocr.lang)
                ));
            });
            if crate::ocr::models::lang_rec(&cfg.ocr.lang).is_none() {
                ui.horizontal(|ui| {
                    self.ui_icon(ui, crate::icon::IconKind::Warning, 16.0);
                    ui.colored_label(
                        theme::ERROR_TEXT,
                        "«Авто» и «Английский» используют встроенную модель PP-OCRv4 \
                         (латиница и китайский): кириллица распознаётся латинскими буквами. \
                         Для русского текста выберите «Русский» (кириллическая модель).",
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("Язык оригинала для перевода:");
                let mut options: Vec<(&str, &str)> =
                    Vec::with_capacity(config::TRANSLATE_LANGS.len() + 1);
                options.push(("auto", "Авто (определять автоматически)"));
                options.extend(config::TRANSLATE_LANGS.iter().copied());
                if let Some(code) = theme::combo(
                    ui,
                    "cfg-source-lang",
                    230.0,
                    theme::label_for(&cfg.translate.source_lang, &options),
                    &options,
                ) {
                    self.save_translate(|c| c.source_lang = code.to_string());
                }
            });
            ui.horizontal(|ui| {
                ui.label("Язык перевода:");
                if let Some(code) = theme::combo(
                    ui,
                    "cfg-target-lang",
                    230.0,
                    theme::label_for(&cfg.translate.target_lang, &config::TRANSLATE_LANGS),
                    &config::TRANSLATE_LANGS,
                ) {
                    self.save_translate(|c| c.target_lang = code.to_string());
                }
                if theme::tooltip(
                    theme::button(ui, "Поменять"),
                    "Поменять языки оригинала и перевода местами",
                )
                .clicked()
                {
                    let source = cfg.translate.source_lang.clone();
                    let target = cfg.translate.target_lang.clone();
                    self.save_translate(|c| {
                        c.source_lang = target;
                        c.target_lang = if source == "auto" {
                            "en".to_string()
                        } else {
                            source
                        };
                    });
                }
            });
            ui.label(
                "«Авто» передаётся движку перевода как auto — язык определяет он сам; \
                 язык OCR влияет только на модель распознавания.",
            );
        });
    }
/// Вкладка «OCR и перевод»: модель OCR, провайдер, ключ, глоссарий.
    fn settings_ocr_translate(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Как правильно настроить языки", |ui| {
            language_pair_heading(ui, "EN", "RU", "(английский — русский):");
            ui.label("• Язык оригинала (OCR): «Авто» или «Английский» — встроенная модель хорошо читает латиницу.");
            ui.label("• Язык перевода: «Русский».");
            ui.add_space(5.0);
            language_pair_heading(ui, "RU", "EN", "(русский — английский):");
            ui.label("• Язык оригинала (OCR): обязательно «Русский» — подключается кириллическая модель распознавания.");
            ui.label("• Язык перевода: «Английский».");
            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                self.ui_icon(ui, crate::icon::IconKind::Warning, 16.0);
                ui.colored_label(
                    theme::ERROR_TEXT,
                    "Важно: если на экране русский текст, а в OCR выбрано «Авто» или \
                     «Английский», русские буквы будут распознаны как похожие латинские \
                     символы.",
                );
            });
        });

        theme::group_box(ui, "OCR", |ui| {
            ui.horizontal(|ui| {
                ui.label("Движок / модель OCR:");
                let profiles = crate::ocr::models::profiles();
                let options: Vec<(&str, &str)> = profiles
                    .iter()
                    .map(|(id, label)| (id.as_str(), label.as_str()))
                    .collect();
                if let Some(name) = theme::combo(
                    ui,
                    "cfg-ocr-model",
                    230.0,
                    theme::label_for(&cfg.ocr.model, &options),
                    &options,
                ) {
                    self.save_ocr(|c| c.model = name.to_string());
                }
            });
            ui.label(format!(
                "Каталог моделей: {}",
                crate::ocr::models::models_dir().display()
            ));
            ui.label(format!(
                "Текущее распознавание: {}",
                crate::ocr::models::rec_label(&cfg.ocr.lang)
            ));
            ui.horizontal(|ui| {
                ui.label("Потоки ONNX (0 — по числу ядер CPU):");
                let mut threads = cfg.ocr.intra_threads.to_string();
                let response = theme::text_edit(ui, &mut threads, 60.0, false, "0");
                // Применяем после завершения ввода: смена числа потоков
                // перезагружает модели OCR.
                if response.lost_focus()
                    && let Ok(value) = threads.trim().parse::<usize>()
                {
                    self.save_ocr(|c| c.intra_threads = value.min(64));
                }
            });
        });

        theme::group_box(ui, "Перевод", |ui| {
            let kind = EngineKind::parse(&cfg.translate.engine);
            ui.horizontal(|ui| {
                ui.label("Провайдер перевода:");
                let engine_opts: Vec<(&str, &str)> = EngineKind::ALL
                    .iter()
                    .map(|k| (k.id(), k.label()))
                    .collect();
                if let Some(id) = theme::combo(ui, "cfg-engine", 210.0, kind.label(), &engine_opts)
                {
                    self.save_translate(|c| c.engine = id.to_string());
                }
            });

            match kind {
                EngineKind::GoogleFree => {
                    ui.label("API-ключ не требуется (неофициальный эндпоинт Google).");
                }
                EngineKind::YandexFree => {
                    ui.label(
                        "API-ключ и folder_id не требуются (бесплатный веб-эндпоинт Яндекса). \
                         Для пары EN / RU качество перевода выше.",
                    );
                }
                EngineKind::Lingva => {
                    ui.label(
                        "API-ключ и регистрация не требуются (открытый REST API Lingva \
                         Translate). Если одно зеркало недоступно, движок пробует \
                         следующее зеркало Lingva.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Свой адрес зеркала:");
                        let mut base = cfg.translate.lingva_url.clone();
                        if theme::text_edit(
                            ui,
                            &mut base,
                            260.0,
                            false,
                            "https://lingva.ml",
                        )
                        .changed()
                        {
                            self.save_translate(|c| c.lingva_url = base.clone());
                        }
                    });
                }
                EngineKind::MyMemory => {
                    ui.label(
                        "API-ключ и капча не требуются (бесплатный REST API MyMemory). \
                         Исходный язык при «Авто» определяется по алфавиту текста.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Email для MyMemory (опционально):");
                        let mut email = cfg.translate.mymemory_email.clone();
                        if theme::text_edit(ui, &mut email, 240.0, false, "you@example.com")
                            .changed()
                        {
                            self.save_translate(|c| c.mymemory_email = email.clone());
                        }
                    });
                    ui.label(
                        "Укажите любой email (без регистрации), чтобы увеличить лимит \
                         MyMemory с 5 000 до 50 000 символов в день.",
                    );
                }
                EngineKind::Bing => {
                    ui.label(
                        "API-ключ и регистрация не требуются (бесплатный Microsoft Edge \
                         Translator). JWT-сессия Edge обновляется автоматически; длинные \
                         тексты отправляются целиком.",
                    );
                }
                EngineKind::GoogleCloud => {
                    self.api_key_row(ui, "google_cloud_key", "Google Cloud API key");
                }
                EngineKind::Yandex => {
                    self.api_key_row(ui, "yandex_key", "Yandex API key");
                    ui.horizontal(|ui| {
                        ui.label("folder_id:");
                        let mut folder = cfg.translate.yandex_folder.clone();
                        if theme::text_edit(ui, &mut folder, 240.0, false, "folder_id").changed() {
                            self.save_translate(|c| c.yandex_folder = folder.clone());
                        }
                    });
                }
                EngineKind::OpenRouter => {
                    self.api_key_row(ui, "openrouter_key", "OpenRouter API key");
                    ui.horizontal(|ui| {
                        ui.label("Модель:");
                        let mut model = cfg.translate.openrouter_model.clone();
                        if theme::text_edit(ui, &mut model, 240.0, false, "model").changed() {
                            self.save_translate(|c| c.openrouter_model = model.clone());
                        }
                    });
                }
            }
            ui.label(
                "Ключи хранятся в службе ключей (GNOME Keyring / Secret Service), \
                 при её недоступности — в secrets.json с правами 0600.",
            );
        });

        egui::CollapsingHeader::new("Глоссарий (from=to на строку)").show(ui, |ui| {
            let mut glossary = cfg
                .translate
                .glossary
                .iter()
                .map(|pair| format!("{}={}", pair[0], pair[1]))
                .collect::<Vec<_>>()
                .join("\n");
            if ui
                .add(egui::TextEdit::multiline(&mut glossary).desired_rows(2))
                .changed()
            {
                let parsed = parse_glossary(&glossary);
                self.save_translate(|c| c.glossary = parsed.clone());
            }
        });
        egui::CollapsingHeader::new("Игнор-лист (по строке на запись)").show(ui, |ui| {
            let mut ignore = cfg.translate.ignore.join("\n");
            if ui
                .add(egui::TextEdit::multiline(&mut ignore).desired_rows(2))
                .changed()
            {
                let list: Vec<String> = ignore
                    .lines()
                    .map(|line| line.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .collect();
                self.save_translate(|c| c.ignore = list.clone());
            }
        });

        self.settings_proxy(ui, cfg);
    }

    /// Строка ввода API-ключа с маскировкой и сохранением в связку ключей.
    fn api_key_row(&self, ui: &mut egui::Ui, key_name: &str, hint: &str) {
        ui.horizontal(|ui| {
            ui.label("API-ключ:");
            let mut value = self.secrets.get(key_name).unwrap_or_default();
            if theme::text_edit(ui, &mut value, 260.0, true, hint).changed() {
                self.save_secret(key_name, &value);
            }
            if theme::tooltip(
                theme::button_enabled(ui, "Удалить", !value.is_empty()),
                "Удалить сохранённый API-ключ из связки ключей",
            )
            .clicked()
                && let Err(e) = self.secrets.delete(key_name)
            {
                tracing::warn!("не удалось удалить секрет {key_name}: {e:#}");
            }
        });
    }
/// Настройки SOCKS5-прокси (на классических виджетах).
    fn settings_proxy(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let proxy = &cfg.proxy;
        theme::group_box(ui, "Прокси (SOCKS5)", |ui| {
            let mut enabled = proxy.enabled;
            if theme::tooltip(
                theme::checkbox(ui, &mut enabled, "Использовать SOCKS5-прокси"),
                "Направлять запросы выбранных движков через SOCKS5-прокси",
            )
            .changed()
            {
                self.save_proxy(|c| c.enabled = enabled);
            }
            ui.horizontal(|ui| {
                ui.label("Хост:");
                let mut host = proxy.host.clone();
                if theme::text_edit(ui, &mut host, 160.0, false, "127.0.0.1").changed() {
                    self.save_proxy(|c| c.host = host.clone());
                }
                ui.label("Порт:");
                let mut port = proxy.port.to_string();
                if theme::text_edit(ui, &mut port, 64.0, false, "1080").changed()
                    && let Ok(parsed) = port.trim().parse::<u16>()
                {
                    self.save_proxy(|c| c.port = parsed);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Логин:");
                let mut user = proxy.username.clone();
                if theme::text_edit(ui, &mut user, 140.0, false, "логин").changed() {
                    self.save_proxy(|c| c.username = user.clone());
                }
                ui.label("Пароль:");
                let mut pass = self.secrets.get("proxy_password").unwrap_or_default();
                if theme::text_edit(ui, &mut pass, 140.0, true, "пароль").changed() {
                    self.save_secret("proxy_password", &pass);
                }
            });
            ui.label("Через прокси пускать движки:");
            ui.horizontal(|ui| {
                for kind in EngineKind::ALL {
                    let mut on = proxy.engines.iter().any(|id| id == kind.id());
                    if theme::tooltip(
                        theme::checkbox(ui, &mut on, kind.label()),
                        format!("Пускать движок «{}» через прокси", kind.label()),
                    )
                    .changed()
                    {
                        let id = kind.id().to_string();
                        self.save_proxy(|c| {
                            if on {
                                if !c.engines.contains(&id) {
                                    c.engines.push(id.clone());
                                }
                            } else {
                                c.engines.retain(|existing| existing != &id);
                            }
                        });
                    }
                }
            });
            if theme::tooltip(
                theme::button(ui, "Проверить прокси"),
                "Проверить подключение через настроенный SOCKS5-прокси",
            )
            .clicked()
            {
                let _ = self.job_tx.send(Job::CheckProxy);
            }
        });
    }
/// Вкладка «Захват»: режим перевода, интервал, выбор/сброс области.
    fn settings_capture(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        theme::group_box(ui, "Режим перевода", |ui| {
            ui.horizontal(|ui| {
                ui.label("Режим:");
                let mode_opts: Vec<(&str, &str)> = config::TranslationMode::ALL
                    .iter()
                    .map(|mode| (mode.id(), mode.label()))
                    .collect();
                let current = cfg.ui.mode();
                if let Some(id) = theme::combo(ui, "cfg-mode", 300.0, current.label(), &mode_opts)
                {
                    self.save_ui(|c| c.translation_mode = id.to_string());
                }
            });
            ui.horizontal(|ui| {
                ui.label("Интервал автозахвата, мс:");
                let mut interval = cfg.ui.auto_interval_ms;
                let response = ui.add(
                    egui::DragValue::new(&mut interval)
                        .range(100..=10_000)
                        .speed(50.0),
                );
                if response.changed() {
                    self.save_ui(|c| c.auto_interval_ms = interval);
                }
            });
            ui.label("Автоматический режим переводит не чаще указанного интервала.");
        });

        theme::group_box(ui, "Монитор / источник", |ui| {
            let region = cfg
                .region
                .map(|r| format!("x={} y={} {}×{} px", r.x, r.y, r.w, r.h))
                .unwrap_or_else(|| "не задана".to_owned());
            let stream = cfg
                .stream_size
                .map(|(w, h)| format!("{w}×{h} px"))
                .unwrap_or_else(|| "—".to_owned());
            ui.horizontal(|ui| {
                if theme::tooltip(
                    theme::button(ui, "Сменить монитор / окно…"),
                    "Заново открыть системный диалог выбора монитора или окна для захвата",
                )
                .clicked()
                {
                    self.request_reselect_source();
                }
                ui.label(format!("Разрешение активного захвата: {stream}"));
            });
            ui.label(format!("Текущая область: {region}"));
            ui.horizontal(|ui| {
                if theme::tooltip(
                    theme::button(ui, "Выбрать область заново"),
                    "Выделить прямоугольную область экрана заново",
                )
                .clicked()
                {
                    self.enter_selector(ctx, false);
                }
                if theme::tooltip(
                    theme::button(ui, "Сбросить регион / токен"),
                    "Забыть сохранённую область и токен доступа к экрану",
                )
                .clicked()
                {
                    self.reset_region(ctx);
                }
            });
            ui.label(
                "«Сменить монитор / окно…» заново открывает диалог портала: выберите другой \
                 монитор или окно. Если область не помещается в новое разрешение, она будет \
                 сброшена и её нужно выбрать заново. Сброс региона удалит сохранённую область \
                 и restore_token — портал спросит заново.",
            );
        });
    }
/// Вкладка «Вид»: поверх всех окон, прозрачность, кегль, исходный текст.
    fn settings_appearance(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        theme::group_box(ui, "Панели главного окна", |ui| {
            let mut show_translation = cfg.ui.show_translation_panel;
            if theme::tooltip(
                theme::checkbox(ui, &mut show_translation, "Блок «Перевод»"),
                "Показать или скрыть панель «Перевод» в главном окне",
            )
            .changed()
            {
                self.save_ui(|c| c.show_translation_panel = show_translation);
            }
            let mut show_ocr = cfg.ui.show_ocr_panel;
            if theme::tooltip(
                theme::checkbox(ui, &mut show_ocr, "Блок «Распознанный текст (OCR)»"),
                "Показать или скрыть панель «Распознанный текст (OCR)» в главном окне",
            )
            .changed()
            {
                self.save_ui(|c| c.show_ocr_panel = show_ocr);
            }
            let mut show_history = cfg.ui.show_history_panel;
            if theme::tooltip(
                theme::checkbox(ui, &mut show_history, "Блок «История»"),
                "Показать или скрыть панель «История» в главном окне",
            )
            .changed()
            {
                self.save_ui(|c| c.show_history_panel = show_history);
            }
            let mut manual_window = cfg.ui.manual_translate_window;
            if theme::tooltip(
                theme::checkbox(ui, &mut manual_window, "Окно «Ручной перевод»"),
                "Открыть отдельное окно для ручного ввода и перевода любого текста",
            )
            .changed()
            {
                self.save_ui(|c| c.manual_translate_window = manual_window);
            }
            ui.label(
                "Выключенный блок полностью скрывается из главного окна. По умолчанию \
                 виден только блок «Перевод».",
            );
        });

        theme::group_box(ui, "Окно", |ui| {
            let mut on_top = cfg.ui.always_on_top;
            if theme::tooltip(
                theme::checkbox(ui, &mut on_top, "Поверх всех окон (Always on Top)"),
                "Держать главное окно MST поверх остальных окон",
            )
            .changed()
            {
                self.save_ui(|c| c.always_on_top = on_top);
                self.set_always_on_top(ctx, on_top);
            }
            let mut passthrough = self.shared.lock().passthrough;
            if theme::tooltip(
                theme::checkbox(
                    ui,
                    &mut passthrough,
                    "Сквозной клик мышью (Space — отключить)",
                ),
                "Пропускать клики мыши сквозь оверлей к окнам под ним. Чтобы отключить \
                 сквозной клик, нажмите клавишу Пробел (Spacebar)",
            )
            .changed()
            {
                self.set_passthrough(ctx, passthrough);
            }
            ui.horizontal(|ui| {
                ui.label("Прозрачность окна / оверлея:");
                let mut percent = (cfg.ui.opacity * 100.0).round() as u32;
                if ui
                    .add(egui::Slider::new(&mut percent, 25..=100).suffix(" %"))
                    .changed()
                {
                    self.save_ui(|c| c.opacity = percent as f32 / 100.0);
                }
            });
        });

        theme::group_box(ui, "Окно перевода", |ui| {
            let mut shown = cfg.ui.translation_window;
            if theme::tooltip(
                theme::checkbox(ui, &mut shown, "Показывать отдельное окно перевода"),
                "Открыть или скрыть отдельное компактное окно с готовым переводом",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window = shown);
            }
            let mut on_top = cfg.ui.translation_window_on_top;
            if theme::tooltip(
                theme::checkbox(ui, &mut on_top, "Окно перевода поверх всех окон"),
                "Держать окно перевода поверх остальных окон",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window_on_top = on_top);
            }
            ui.horizontal(|ui| {
                ui.label("Прозрачность окна перевода:");
                let mut percent = (cfg.ui.translation_window_opacity * 100.0).round() as u32;
                if ui
                    .add(
                        egui::Slider::new(&mut percent, 20..=100)
                            .suffix(" %")
                            .step_by(5.0),
                    )
                    .changed()
                {
                    self.save_ui(|c| c.translation_window_opacity = percent as f32 / 100.0);
                }
            });
            ui.label(
                "Окно перевода можно перетаскивать за заголовок, растягивать за края \
                 и менять его прозрачность кнопками «-» / «+» прямо в нём.",
            );
        });

        theme::group_box(ui, "Текст перевода", |ui| {
            ui.horizontal(|ui| {
                ui.label("Размер шрифта:");
                let sizes: Vec<(String, String)> = theme::FONT_SIZES
                    .iter()
                    .map(|size| (format!("{size:.0}"), format!("{size:.0} px")))
                    .collect();
                let options: Vec<(&str, &str)> = sizes
                    .iter()
                    .map(|(id, label)| (id.as_str(), label.as_str()))
                    .collect();
                let current = format!("{:.0}", cfg.ui.font_size);
                if let Some(id) = theme::combo(
                    ui,
                    "cfg-font-size",
                    120.0,
                    theme::label_for(&current, &options),
                    &options,
                ) && let Ok(size) = id.parse::<f32>()
                {
                    self.save_ui(|c| c.font_size = size);
                }
            });
            let mut show_source = cfg.ui.show_source;
            if theme::tooltip(
                theme::checkbox(
                    ui,
                    &mut show_source,
                    "Показывать исходный текст (OCR + перевод)",
                ),
                "Показывать распознанный исходный текст рядом с переводом",
            )
            .changed()
            {
                self.save_ui(|c| c.show_source = show_source);
            }
            ui.label("Шрифт интерфейса: Tahoma, при отсутствии — DejaVu Sans / Liberation Sans.");
        });
    }

    /// Вкладка «Система»: автозапуск, горячие клавиши, путь конфигурации.
    fn settings_system(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        theme::group_box(ui, "Автозапуск", |ui| {
            let mut installed = crate::autostart::is_installed();
            if theme::tooltip(
                theme::checkbox(ui, &mut installed, "Запускать вместе с системой"),
                "Добавить MST в автозапуск пользовательской сессии",
            )
            .changed()
            {
                let result = if installed {
                    crate::autostart::install().map(|_| ())
                } else {
                    crate::autostart::uninstall()
                };
                match result {
                    Ok(()) => tracing::info!(installed, "автозапуск обновлён"),
                    Err(e) => tracing::warn!("автозапуск: {e:#}"),
                }
            }
            ui.label(format!(
                "Файл: {}",
                crate::autostart::desktop_path().display()
            ));
        });

        theme::group_box(ui, "Горячие клавиши", |ui| {
            ui.label(
                "Комбинации назначаются в системном диалоге портала (XDG Global Shortcuts). \
                 В окне MST они дополнительно перехватываются локально:",
            );
            self.hotkey_row(
                ui,
                "Показать/скрыть окно:",
                &cfg.hotkeys.show_hide,
                "Ctrl+Alt+M",
                |c, v| c.show_hide = v,
            );
            self.hotkey_row(
                ui,
                "Выбрать область:",
                &cfg.hotkeys.select_area,
                "Ctrl+Alt+S",
                |c, v| c.select_area = v,
            );
            self.hotkey_row(
                ui,
                "Перевести сейчас:",
                &cfg.hotkeys.translate_now,
                "Ctrl+Alt+T",
                |c, v| c.translate_now = v,
            );
            self.hotkey_row(
                ui,
                "Перевести область по запросу:",
                &cfg.hotkeys.snip_translate,
                "Alt+Q",
                |c, v| c.snip_translate = v,
            );
            ui.label(
                "«Перевести область по запросу» (по умолчанию Alt+Q) открывает выделение \
                 с лёгким затемнением экрана и сразу переводит выбранный фрагмент, не \
                 включая постоянный мониторинг. Эту же команду можно повесить на любую \
                 системную комбинацию: ./MST_0.83 --snip-translate (GNOME / KDE / Wayland).",
            );
            ui.label("• Esc или правая кнопка мыши — отмена выделения области.");
        });

        theme::group_box(ui, "Прочее", |ui| {
            ui.label(format!("Конфигурация: {}", self.store.path().display()));
            if theme::tooltip(
                theme::button(ui, "Выход"),
                "Завершить работу программы MST",
            )
            .clicked()
            {
                self.quit_now(ctx);
            }
        });
    }

    /// Небольшое окно «О программе» в едином стиле Windows 2000.
    fn draw_about_window(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let mut pos = self.about_pos.unwrap_or(egui::pos2(120.0, 120.0));
        let mut body_close = false;
        let font_path = self.font_path.clone();
        let font_parent = font_path
            .as_deref()
            .and_then(|path| parent_dir_for_open(std::path::Path::new(path)));
        let config_path = self.store.path().display().to_string();
        let config_dir = parent_dir_for_open(std::path::Path::new(&config_path));
        let app_id = self.icons.app.id();
        let close = theme::modal_window(
            ctx,
            "mst-about-window",
            "О программе MST",
            &mut pos,
            380.0,
            |ui| {
                ui.horizontal(|ui| {
                    // Фирменный значок MST 48×48 рядом с описанием.
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        app_id,
                        vec2(48.0, 48.0),
                    )));
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("MST").size(18.0));
                        ui.label(
                            egui::RichText::new("Mishenkin Screen Translator").size(12.0),
                        );
                        ui.label(
                            "MST — Mishenkin Screen Translator — лёгкий экранный \
                             переводчик на Rust для Linux (Wayland / X11) в стиле \
                             Windows 2000",
                        );
                    });
                });
                theme::separator(ui);
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "Шрифт интерфейса: {}",
                        font_path.as_deref().unwrap_or("встроенный (fallback)")
                    ));
                    if theme::tooltip(
                        theme::button_enabled(ui, "Открыть папку", font_parent.is_some()),
                        "Открыть директорию со шрифтом в файловом менеджере",
                    )
                    .clicked()
                        && let Some(dir) = &font_parent
                    {
                        open_directory(dir);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(format!("Конфигурация: {config_path}"));
                    if theme::tooltip(
                        theme::button_enabled(ui, "Открыть папку", config_dir.is_some()),
                        "Открыть директорию конфигурации в файловом менеджере",
                    )
                    .clicked()
                        && let Some(dir) = &config_dir
                    {
                        open_directory(dir);
                    }
                });
                theme::separator(ui);
                ui.label("Создано с помощью:");
                ui.label("Claude — Архитектор");
                ui.label("Google Gemini (Gemini 3 Flash) — Прораб");
                ui.label("DeepSeek-flash-latest — рабочий");
                ui.label("Mishenka — Спонсор и продюсер");
                // Отступ между текстом и нижним рядом кнопок.
                ui.add_space(10.0);
                if theme::tooltip(
                    theme::button(ui, "Закрыть"),
                    "Закрыть окно «О программе»",
                )
                .clicked()
                {
                    body_close = true;
                }
            },
        );
        self.about_pos = Some(pos);
        if close || body_close {
            self.about_open = false;
        }
    }
    /// Модальный диалог подтверждения закрытия в стиле Windows 2000:
    /// свернуть в трей, закрыть полностью или отмена.
    fn draw_close_confirm(&mut self, ctx: &egui::Context) {
        if !self.close_confirm {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close_confirm = false;
            return;
        }
        let frame = egui::Frame::NONE
            .fill(theme::FACE)
            .inner_margin(egui::Margin::same(13));
        let shutdown_id = self.icons.shutdown.id();
        let response = egui::Modal::new(egui::Id::new("mst-close-confirm"))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(90))
            .show(ctx, |ui| {
                ui.set_min_width(340.0);
                // Кнопки в ряду диалога отстоят друг от друга на 11 px.
                ui.spacing_mut().item_spacing = egui::vec2(11.0, 8.0);
                // Единый контрастный заголовок Win2000 с кнопкой `×`.
                theme::modal_title_bar(ui, "MST", 20.0);
                ui.add_space(8.0);
                // Крупный значок «Завершение работы» слева от вопроса, как в
                // системном диалоге Windows 2000.
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        shutdown_id,
                        vec2(48.0, 48.0),
                    )));
                    ui.add_space(8.0);
                    ui.label("Свернуть программу в системный трей или закрыть полностью?");
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let minimize = theme::tooltip(
                        theme::button(ui, "Свернуть в трей"),
                        "Скрыть окно MST в системный трей, не завершая программу",
                    )
                    .clicked();
                    let close = theme::tooltip(
                        theme::button(ui, "Закрыть полностью"),
                        "Полностью завершить работу MST",
                    )
                    .clicked();
                    let cancel = theme::tooltip(
                        theme::button(ui, "Отмена"),
                        "Отменить закрытие и вернуться в программу",
                    )
                    .clicked();
                    (minimize, close, cancel)
                })
                .inner
            });
        // Толстая объёмная рамка модального окна поверх его края.
        {
            let painter = ctx.layer_painter(response.response.layer_id);
            theme::window_border(&painter, response.response.rect);
        }
        let (minimize, close, cancel) = response.inner;
        if minimize {
            self.minimize_to_tray(ctx);
        } else if close {
            self.quit_now(ctx);
        } else if cancel || response.backdrop_response.clicked() {
            self.close_confirm = false;
        }
    }

/// Draw the click-through overlay window over the selected region.
    fn draw_overlay_viewport(&self, ctx: &egui::Context, cfg: &Config) {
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
/// Build overlay blocks from OCR paragraphs (source text kept for display).
fn build_blocks(paragraphs: &[Paragraph]) -> Vec<OverlayItem> {
    let mut blocks: Vec<OverlayItem> = paragraphs
        .iter()
        .map(|p| OverlayItem {
            rect: p.rect,
            text: p.text.clone(),
            source: p.text.clone(),
        })
        .collect();
    blocks.truncate(10);
    blocks
}

/// Parse `from=to` lines into glossary pairs.
fn parse_glossary(text: &str) -> Vec<[String; 2]> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let (from, to) = line.split_once('=')?;
            Some([from.trim().to_string(), to.trim().to_string()])
        })
        .collect()
}

/// Дополнительный текст строки состояния захвата.
///
/// В строке уже показано одно актуальное состояние захвата («Захват активен» или
/// «Захват остановлен / Пауза», версия 0.65.1). Статус вида
/// «Захват активен (capturing)» его дублирует и справа обрезается краем окна,
/// поэтому он скрывается; прочие сообщения (выбор области, перевод, ошибка)
/// дополняют строку через разделитель.
fn capture_extra_status(status: &str) -> Option<&str> {
    let status = status.trim();
    if status.is_empty() || status.starts_with("Захват") {
        None
    } else {
        Some(status)
    }
}

/// Выбрать классический значок для строки состояния по текущему состоянию.
///
/// Приоритет: ошибки/предупреждения (`warning`, жёлтый треугольник) → загрузка/
/// перевод/пауза (`busy`, песочные часы) → выбор области или смена источника
/// (`capture`, монитор) → сохранение настроек (`settings`) → успешный перевод
/// (`translate`).
fn status_icon_kind(
    status: &str,
    has_error: bool,
    paused: bool,
    translating: bool,
    mode: Mode,
) -> crate::icon::IconKind {
    use crate::icon::IconKind;
    let s = status.to_lowercase();
    let any = |keys: &[&str]| keys.iter().any(|k| s.contains(k));
    if has_error
        || any(&[
            "ошибк",
            "недоступ",
            "отмен",
            "сбро",
            "предупр",
            "остановлен",
        ])
    {
        return IconKind::Warning;
    }
    if paused
        || translating
        || any(&["загруз", "ожидан", "перевод идёт", "идёт перевод"])
    {
        return IconKind::Busy;
    }
    if mode == Mode::Selecting
        || any(&["выбор", "источник", "монитор", "захват активен", "область экрана"])
    {
        return IconKind::Capture;
    }
    if any(&["настрой", "сохран", "параметр"]) {
        return IconKind::Settings;
    }
    IconKind::Translate
}

/// Нажата ли комбинация горячей клавиши `combo` в текущем кадре.
///
/// Комбинация разбирается [`config::parse_hotkey`]; имя клавиши — в нотации
/// egui (`Q`, `X`, `F1`, …). Модификаторы должны совпадать точно, поэтому
/// `Alt+Q` не срабатывает на `Ctrl+Alt+Q`. Функция чистая относительно
/// состояния: вызывающий сам решает, когда её проверять (версия 0.83).
fn hotkey_pressed(ctx: &egui::Context, combo: &str) -> bool {
    let Some(binding) = config::parse_hotkey(combo) else {
        return false;
    };
    let Some(key) = egui::Key::from_name(&binding.key) else {
        return false;
    };
    ctx.input(|i| {
        i.key_pressed(key)
            && i.modifiers.ctrl == binding.ctrl
            && i.modifiers.alt == binding.alt
            && i.modifiers.shift == binding.shift
    })
}

impl eframe::App for TranslatorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for cmd in self.shared.drain_commands() {
            self.handle_command(cmd, &ctx);
        }
        // Системное закрытие (Alt+F4 / кнопка ОС) перехватываем и показываем
        // диалог; программа завершается только после подтверждения.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_close();
        }
        let mode = self.shared.lock().mode;
        // Экранный прямоугольник главного окна — OCR-воркер закрашивает его,
        // чтобы не распознавать собственный интерфейс. Скрытое/свёрнутое окно
        // и полноэкранный выбор области прямоугольник не публикуют (иначе был
        // бы закрашен весь кадр).
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let main_rect = if self.visible && mode == Mode::Running && !minimized {
            ctx.input(|i| i.viewport().outer_rect)
                .map(|r| crate::shared::physical_rect(r, ctx.pixels_per_point()))
        } else {
            None
        };
        self.shared.set_main_window_rect(main_rect);
        match mode {
            Mode::Selecting => self.draw_selector(ui, &ctx),
            Mode::Running => self.draw_running(ui, &ctx),
        }
        // Отдельное окно готового перевода (deferred viewport).
        crate::translation_window::show(&ctx, self.shared.clone(), self.store.clone());
        // Отдельное окно ручного перевода текста (deferred viewport).
        crate::manual_translate_window::show(
            &ctx,
            self.shared.clone(),
            self.store.clone(),
            self.job_tx.clone(),
        );
        self.draw_close_confirm(&ctx);

        // Локальный перехват горячей клавиши разового перевода области
        // (версия 0.83): работает и без XDG-портала. В системных настройках
        // GNOME / KDE ту же команду можно назначить на
        // `./MST_0.83 --snip-translate`.
        if mode == Mode::Running && !ctx.egui_wants_keyboard_input() {
            let combo = self.store.snapshot().hotkeys.snip_translate;
            if hotkey_pressed(&ctx, &combo) {
                self.start_snip_translate(&ctx);
            }
        }

        // Пробел переключает сквозной клик, но не мешает вводу в поля.
        if mode == Mode::Running
            && !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(egui::Key::Space))
        {
            let next = !self.shared.lock().passthrough;
            self.set_passthrough(&ctx, next);
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_blocks_keep_source_text_and_are_bounded() {
        let paragraphs: Vec<Paragraph> = (0..15)
            .map(|i| Paragraph {
                text: format!("строка {i}"),
                rect: [0, i * 20, 100, 18],
            })
            .collect();
        let blocks = build_blocks(&paragraphs);
        assert_eq!(blocks.len(), 10);
        assert_eq!(blocks[0].text, "строка 0");
        assert_eq!(blocks[0].source, "строка 0");
    }

    #[test]
    fn glossary_parser_ignores_bad_lines() {
        let parsed = parse_glossary("cat=кот\n\nbad line\n dog = пёс ");
        assert_eq!(
            parsed,
            vec![
                ["cat".to_string(), "кот".to_string()],
                ["dog".to_string(), "пёс".to_string()],
            ]
        );
    }

    /// Главное окно стало на 20 % шире: 620 → 744 px, минимальное 440 → 528 px.
    #[test]
    fn window_is_twenty_percent_wider() {
        let (w, h) = WINDOW_SIZE;
        let (min_w, min_h) = MIN_WINDOW_SIZE;

        assert!((w - 620.0 * 1.2).abs() < 1e-3, "ширина {w}");
        assert!((h - 520.0).abs() < 1e-3, "высота {h}");
        assert!((min_w - 440.0 * 1.2).abs() < 1e-3, "мин. ширина {min_w}");
        assert!((min_h - 400.0).abs() < 1e-3, "мин. высота {min_h}");
        assert!(min_w < w && min_h < h);

        // Запас справа: тулбар с кнопками и чекбоксами шире прежних 620 px.
        assert!(w >= 744.0, "ширина {w} не покрывает тулбар");
        assert!((w / 620.0 - 1.2).abs() < 1e-3, "прирост {}", w / 620.0);
    }

    /// Версия `0.83` отображается в заголовке и статус-баре, а отступ надписи
    /// `ver. 0.83` от ресайз-грипа — 18–20 px.
    #[test]
    fn version_and_status_bar_spacing_match_0_83() {
        assert_eq!(VERSION_LABEL, "0.83");
        assert!(
            (18.0..=20.0).contains(&STATUS_VERSION_GAP),
            "отступ {} px вне диапазона 18–20",
            STATUS_VERSION_GAP
        );
        // Надпись не попадает в зону треугольного грипа (16 px) — проверяется
        // диапазоном выше: 19 px > 16 px.
    }

    /// Строка захвата показывает ровно одно состояние: дублирующий статус
    /// «Захват …» скрыт, прочие сообщения остаются (версия 0.65.1).
    #[test]
    fn capture_status_line_shows_a_single_state() {
        assert_eq!(capture_extra_status("Захват активен (capturing)"), None);
        assert_eq!(
            capture_extra_status("Захват остановлен: нажмите «Сменить монитор / окно…»"),
            None
        );
        assert_eq!(capture_extra_status(""), None);
        assert_eq!(capture_extra_status("   "), None);
        assert_eq!(
            capture_extra_status("Выбор области экрана"),
            Some("Выбор области экрана")
        );
        assert_eq!(capture_extra_status("перевод…"), Some("перевод…"));
    }

    /// Значок строки состояния выбирается по состоянию: ошибки — warning,
    /// загрузка/перевод — busy, выбор/смена источника — capture, сохранение
    /// настроек — settings, готовый перевод — translate.
    #[test]
    fn status_icon_matches_the_application_state() {
        use crate::icon::IconKind;
        // Ошибки и предупреждения.
        assert_eq!(
            status_icon_kind("Захват остановлен", true, false, false, Mode::Running),
            IconKind::Warning
        );
        assert_eq!(
            status_icon_kind("Выбор источника отменён", false, false, false, Mode::Running),
            IconKind::Warning
        );
        assert_eq!(
            status_icon_kind("OCR недоступен: нет сети", false, false, false, Mode::Running),
            IconKind::Warning
        );
        assert_eq!(
            status_icon_kind("сохранённая область сброшена", false, false, false, Mode::Running),
            IconKind::Warning
        );
        // Загрузка моделей / идёт перевод / пауза.
        assert_eq!(
            status_icon_kind("загрузка моделей OCR…", false, false, false, Mode::Running),
            IconKind::Busy
        );
        assert_eq!(
            status_icon_kind("перевод…", false, false, true, Mode::Running),
            IconKind::Busy
        );
        assert_eq!(
            status_icon_kind("готово", false, true, false, Mode::Running),
            IconKind::Busy
        );
        // Выбор области и смена источника.
        assert_eq!(
            status_icon_kind("Захват активен", false, false, false, Mode::Running),
            IconKind::Capture
        );
        assert_eq!(
            status_icon_kind("", false, false, false, Mode::Selecting),
            IconKind::Capture
        );
        assert_eq!(
            status_icon_kind("Смена монитора / окна", false, false, false, Mode::Running),
            IconKind::Capture
        );
        // Сохранение настроек.
        assert_eq!(
            status_icon_kind("настройки сохранены", false, false, false, Mode::Running),
            IconKind::Settings
        );
        // Успешный перевод / копирование — по умолчанию.
        assert_eq!(
            status_icon_kind("готово · Google", false, false, false, Mode::Running),
            IconKind::Translate
        );
    }

    /// Кнопки «Открыть папку» в «О программе» открывают родительскую
    /// директорию файла шрифта и config.json (версия 0.8).
    #[test]
    fn about_open_folder_buttons_use_parent_directories() {
        use std::path::{Path, PathBuf};
        assert_eq!(
            parent_dir_for_open(Path::new("/home/mine/.config/mst/config.json")),
            Some(PathBuf::from("/home/mine/.config/mst"))
        );
        assert_eq!(
            parent_dir_for_open(Path::new("/usr/share/fonts/truetype/tahoma.ttf")),
            Some(PathBuf::from("/usr/share/fonts/truetype"))
        );
        assert_eq!(
            parent_dir_for_open(Path::new("/config.json")),
            Some(PathBuf::from("/"))
        );
    }
}