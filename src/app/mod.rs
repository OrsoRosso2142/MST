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

use eframe::egui::{self, vec2};

use crate::config::{self, Config, ProxyConfig, Store, TranslateConfig, UiConfig};
use crate::secrets::Secrets;
use crate::shared::{Command, Mode, OverlayItem, Paragraph, Shared};
use crate::theme;
use crate::translate::worker::{Job, JobSender, Payload};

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
pub const VERSION_LABEL: &str = "0.86.1";

/// Отступ версии в статус-баре от треугольного ресайз-грипа (точки).
///
/// Грип занимает правые [`theme::RESIZE_GRIP`] px, ещё 19 px — чёткий зазор,
/// чтобы надпись `ver. 0.86.1` не упиралась в уголок окна (версия 0.86.1).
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


mod history;
mod overlay_paint;
mod settings;
mod toolbar;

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

    /// Показать и активировать главное окно перед выделением области.
    ///
    /// Команда `snip-translate` / `select-area` может прийти из трея, IPC-сокета
    /// или системного шортката, когда главное окно скрыто (`Visible(false)`) или
    /// свёрнуто. Раньше в этом случае слой выделения не появлялся, пока
    /// пользователь сам не наводил мышь на окно. Теперь окно восстанавливается,
    /// показывается и получает фокус сразу, а кадр запрашивается немедленно
    /// (версия 0.86).
    fn reveal_main_window(&mut self, ctx: &egui::Context) {
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        self.visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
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
        if self
            .job_tx
            .send(Job::Translate(Payload {
                text: joined,
                blocks: build_blocks(&ocr),
            }))
            .is_err()
        {
            tracing::warn!("канал перевода закрыт — запрос не отправлен");
        }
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
        // Разовый перевод может прийти из трея / IPC / системного шортката,
        // когда главное окно скрыто или свёрнуто: окно показывается, снимается
        // со свёрнутого состояния и получает фокус, чтобы слой выделения
        // появился сразу (версия 0.86).
        self.reveal_main_window(ctx);
        {
            let mut s = self.shared.lock();
            s.one_shot_translate = one_shot;
        }
        self.shared.set_mode(Mode::Selecting);
        let cfg = self.store.snapshot();
        // X11/XWayland: растягиваем селектор на весь виртуальный рабочий стол
        // (все мониторы). На Wayland композитор ограничивает fullscreen одним
        // экраном, поэтому основной вьюпорт полноэкранный, а каждый остальной
        // монитор получает независимый безрамочный вьюпорт выделения
        // (`overlay_paint::draw_extra_monitor_selectors`, версия 0.86).
        if !overlay_paint::wayland_session()
            && let (Some((px, py)), Some((sw, sh)), Some(scale)) =
                (cfg.stream_position, cfg.stream_size, cfg.scale)
            && scale > 0.0
        {
            let ppp = scale as f32;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
                px as f32 / ppp,
                py as f32 / ppp,
            )));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                sw as f32 / ppp,
                sh as f32 / ppp,
            )));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(true));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        // Кадр сразу: слой выделения рисуется без задержки, даже если окно
        // только что вышло из трея.
        ctx.request_repaint();
        self.shared.request_fast_capture(std::time::Duration::from_secs(3));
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
        // Ссылка на контекст нужна фоновым потокам (слушатель IPC-сокета
        // `mst.sock`, XDG GlobalShortcuts Portal, трей): по ней они будят UI
        // через `request_repaint()`, поэтому команда `snip-translate`
        // выполняется сразу, а не после следующего кадра (версия 0.86).
        self.shared.set_egui_ctx(ctx.clone());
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

        // Локальный перехват горячих клавиш MST (работает и без XDG-портала;
        // при скрытом окне глобальные сочетания регистрируются через портал
        // или GNOME gsettings). Порядок важен: сначала разовый перевод области.
        if mode == Mode::Running && !ctx.egui_wants_keyboard_input() {
            let keys = self.store.snapshot().hotkeys;
            if hotkey_pressed(&ctx, &keys.snip_translate) {
                self.start_snip_translate(&ctx);
            } else if hotkey_pressed(&ctx, &keys.translate_now) {
                self.translate_now();
            } else if hotkey_pressed(&ctx, &keys.show_hide) {
                self.handle_command(Command::ShowHide, &ctx);
            } else if hotkey_pressed(&ctx, &keys.overlay) {
                self.handle_command(Command::ToggleOverlay, &ctx);
            } else if hotkey_pressed(&ctx, &keys.pause) {
                self.handle_command(Command::PauseResume, &ctx);
            } else if hotkey_pressed(&ctx, &keys.select_area) {
                self.handle_command(Command::SelectArea, &ctx);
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

    /// Версия `0.86.1` отображается в заголовке и статус-баре, а отступ
    /// надписи `ver. 0.86.1` от ресайз-грипа — 18–20 px.
    #[test]
    fn version_and_status_bar_spacing_match_0_86_1() {
        assert_eq!(VERSION_LABEL, "0.86.1");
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