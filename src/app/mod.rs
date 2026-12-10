//! Компактное главное окно MST 0.95 в стиле Windows 2000.
//!
//! Главное окно — отдельный GUI-процесс демона (`--gui`): две главные функции
//! (никакого постоянного захвата экрана):
//! * кнопка **«Перевести область экрана…»** — команда `snip-translate` демону:
//!   снимок области через KDE Spectacle (или XDG Screenshot Portal) → RapidOCR
//!   → перевод → окно результата «MST — перевод»;
//! * **ручной переводчик** — движок, языки с обменом, поле ввода с
//!   автопереводом через 1.5 с и по `Enter`, поле перевода и кнопка
//!   «Копировать»; задача перевода уходит демону по `mst.sock`.
//!
//! Внутренние блоки («Ручной ввод», «Перевод», «Распознанный текст (OCR)»,
//! «История») сворачиваются кнопкой `[-]`/`[+]` и растягиваются мышью за
//! разделитель; видимость и высоты сохраняются в `~/.config/mst/config.json`.

use std::sync::Arc;

use eframe::egui::{self, vec2};

use crate::config::{self, Config, ProxyConfig, Store, TranslateConfig, UiConfig};
use crate::secrets::Secrets;
use crate::shared::{Command, Shared};
use crate::theme;
use crate::translate::worker::JobSender;

/// Разделы окна настроек.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Ocr,
    Translate,
    /// Оформление и поведение окна «MST — перевод» (0.97.2).
    ResultWindow,
    Hotkeys,
    System,
}

impl SettingsTab {
    /// Подписи вкладок в порядке отображения.
    const ALL: [(SettingsTab, &'static str); 5] = [
        (SettingsTab::Ocr, "OCR (RapidOCR)"),
        (SettingsTab::Translate, "Перевод и прокси"),
        (SettingsTab::ResultWindow, "Окно перевода"),
        (SettingsTab::Hotkeys, "Горячие клавиши"),
        (SettingsTab::System, "Система"),
    ];
}

/// Стартовый размер главного окна (точки).
pub const WINDOW_SIZE: (f32, f32) = (620.0, 600.0);

/// Минимальный размер главного окна (точки).
pub const MIN_WINDOW_SIZE: (f32, f32) = (500.0, 460.0);

/// Версия программы, отображаемая в заголовке окна и статус-баре.
pub const VERSION_LABEL: &str = "0.97.4";

/// Отступ версии в статус-баре от треугольного ресайз-грипа (точки).
///
/// Грип занимает правые `theme::RESIZE_GRIP` px, ещё 19 px — чёткий зазор,
/// чтобы надпись `ver. 0.96.1` не упиралась в уголок окна.
pub const STATUS_VERSION_GAP: f32 = 19.0;

/// Родительская директория файла для кнопки «Открыть папку» в «О программе».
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

/// eframe application state.
pub struct TranslatorApp {
    shared: Shared,
    store: Arc<Store>,
    job_tx: JobSender,
    secrets: Arc<Secrets>,
    /// Поиск по истории переводов.
    history_query: String,
    /// Буфер поля ввода ручного переводчика.
    manual_input: String,
    /// Окно скрыто в трей (`ViewportCommand::Visible(false)` +
    /// `Minimized(true)`, чтобы KWin на Wayland гарантированно убрал окно).
    hidden_to_tray: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    /// Позиция окна настроек (перетаскивается за синий заголовок).
    settings_pos: Option<egui::Pos2>,
    about_open: bool,
    /// Позиция окна «О программе MST».
    about_pos: Option<egui::Pos2>,
    /// Открыт диалог подтверждения закрытия (Win2000).
    close_confirm: bool,
    /// Пользователь подтвердил полный выход — системное закрытие не отменяем.
    allow_close: bool,
    /// Измеренная высота несгибаемой части окна (заголовки блоков, кнопка
    /// снимка области, разделители) — для пропорционального заполнения.
    block_overhead: f32,
    /// Идёт интерактивный захват сочетания клавиш (кнопка «Нажать сочетание…»).
    hotkey_capture: bool,
    /// Захваченная комбинация для установки в KDE (`Alt+Q`, `Ctrl+Shift+X`).
    hotkey_candidate: String,
    initialized: bool,
    font_path: Option<String>,
    /// Классические значки Windows 2000 для диалогов и статуса.
    icons: crate::icon::UiIcons,
}

mod blocks;
mod history;
mod manual;
mod settings;
mod toolbar;

impl TranslatorApp {
    /// Build the app from the shared state, the config store, the translation
    /// job sender and the secret store.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        shared: Shared,
        store: Arc<Store>,
        job_tx: JobSender,
        secrets: Arc<Secrets>,
    ) -> Self {
        // Свободный шрифт Wine Tahoma (или безопасный fallback) и классическая
        // тема устанавливаются один раз — до первого кадра. Если файлов нет,
        // `install_fonts` берёт встроенную копию Wine Tahoma (LGPL-2.1).
        let font_path = theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, theme::UI_FONT_SIZE);
        if let Some(path) = &font_path {
            tracing::info!(font = %path, "шрифт интерфейса MST (Wine Tahoma)");
        } else {
            tracing::warn!("шрифт интерфейса не установлен — остаются встроенные шрифты egui");
        }
        Self {
            shared,
            store,
            job_tx,
            secrets,
            history_query: String::new(),
            manual_input: String::new(),
            hidden_to_tray: false,
            settings_open: false,
            settings_tab: SettingsTab::Ocr,
            settings_pos: None,
            about_open: false,
            about_pos: None,
            close_confirm: false,
            allow_close: false,
            block_overhead: blocks::INITIAL_OVERHEAD,
            hotkey_capture: false,
            hotkey_candidate: String::new(),
            initialized: false,
            font_path,
            icons: crate::icon::UiIcons::load(&cc.egui_ctx),
        }
    }

    /// Handle a control command (menu / локальные сочетания клавиш).
    fn handle_command(&mut self, cmd: Command, ctx: &egui::Context) {
        match cmd {
            Command::ShowHide | Command::ShowMain => self.show_window(ctx),
            // Снимок области выполняет фоновый демон (Spectacle → OCR →
            // перевод → окно результата). Главное окно остаётся отзывчивым.
            Command::SnipTranslate => self.start_snip(ctx),
            // Готовый файл снимка от другого экземпляра — тоже работа демона.
            Command::SnipImage(path) => {
                if !crate::ipc::send_command(&Command::SnipImage(path)) {
                    tracing::warn!("демон MST не отвечает — снимок не передан");
                }
            }
            Command::Quit => self.quit_now(ctx),
            // Команды демону: окно передаёт их по `mst.sock`.
            Command::TranslateText(_)
            | Command::Check
            | Command::CheckProxy
            | Command::OcrRetry
            | Command::ConfigureShortcuts
            | Command::CopyDone
            | Command::ToggleResultWindow
            | Command::HudMove => {
                if !crate::ipc::send_command(&cmd) {
                    tracing::warn!(
                        command = cmd.as_str(),
                        "демон MST не отвечает по mst.sock"
                    );
                }
            }
        }
    }

    /// Вывести окно на передний план (клик по значку в трее, `--toggle`).
    fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden_to_tray = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// Запустить снимок области: команду выполняет фоновый демон.
    fn start_snip(&mut self, ctx: &egui::Context) {
        {
            let mut s = self.shared.lock();
            s.snip_active = true;
            s.status = "Снимок области экрана…".to_owned();
        }
        if !crate::ipc::send_command(&Command::SnipTranslate) {
            self.shared
                .set_status("Демон MST не запущен — снимок области недоступен");
            tracing::warn!("snip-translate не доставлен: mst.sock не отвечает");
        }
        ctx.request_repaint();
    }

    /// Свернуть окно в панель задач (кнопка `_`).
    fn minimize_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    /// Развернуть окно на весь экран или восстановить прежний размер.
    fn toggle_maximized(&self, ctx: &egui::Context) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }

    /// Запросить закрытие: показать диалог «свернуть в трей или закрыть?».
    fn request_close(&mut self) {
        self.close_confirm = true;
        self.hidden_to_tray = false;
    }

    /// «Свернуть в трей»: GUI-процесс главного окна **выгружается** целиком
    /// (`eframe` больше не держит скрытое окно, которое KWin «усыпляет»).
    ///
    /// Фоновый демон (`mst.sock`, значок в трее `ksni`, модели RapidOCR и
    /// воркеры перевода) продолжает работу в своём процессе — окно открывается
    /// снова кликом по значку в трее, `./MST_0.95` или `--toggle` (версия 0.95).
    fn minimize_to_tray(&mut self, ctx: &egui::Context) {
        self.hidden_to_tray = true;
        self.close_confirm = false;
        self.allow_close = true;
        tracing::info!("главное окно свёрнуто в трей — GUI-процесс выгружается");
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Подтверждённый полный выход: завершить демон (он закроет окна и сокет).
    fn quit_now(&mut self, ctx: &egui::Context) {
        let _ = crate::ipc::send_command(&Command::Quit);
        self.allow_close = true;
        self.close_confirm = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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

    /// Сохранить блок горячих клавиш.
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

    /// Нарисовать классический значок Win2000 указанного размера.
    fn ui_icon(&self, ui: &mut egui::Ui, kind: crate::icon::IconKind, size: f32) {
        let id = self.icons.get(kind).id();
        ui.add(egui::Image::new(egui::load::SizedTexture::new(
            id,
            vec2(size, size),
        )));
    }

    /// Применить сохранённые настройки окна (поверх всех окон).
    fn apply_window_state(&self, ctx: &egui::Context, cfg: &Config) {
        let level = if cfg.ui.always_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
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

    fn set_always_on_top(&self, ctx: &egui::Context, value: bool) {
        self.shared.lock().always_on_top = value;
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if value {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }));
    }

    /// Нарисовать компактное главное окно.
    fn draw_running(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let cfg = self.store.snapshot();
        if !self.initialized {
            self.initialized = true;
            self.apply_window_state(ctx, &cfg);
        }

        // Перетаскивание за пустую область панели.
        let background = ui.interact(
            ui.max_rect(),
            egui::Id::new("mst-window-background"),
            egui::Sense::click_and_drag(),
        );

        let opacity = cfg.ui.opacity.clamp(0.25, 1.0);
        let frame = egui::Frame::NONE
            .fill(theme::with_alpha(theme::FACE, opacity))
            .inner_margin(egui::Margin {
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
            // Содержимое в единственной классической области прокрутки, чтобы
            // сворачиваемые блоки помещались в компактном окне (0.91).
            let height = ui.available_height().max(120.0);
            let mut heights = blocks::BlockHeights::from_cfg(&cfg);
            let mut overhead = self.block_overhead;
            // Скроллбар Win2000 в главном окне: клик по дорожке/бегунку тоже
            // перехватывается полосой, поэтому её прямоугольник не нужен.
            let _ = theme::scroll_area(ui, "mst-main-scroll", Some(height), true, |ui| {
                let start = ui.cursor().min.y;
                self.draw_snip_section(ui, &cfg);
                ui.add_space(4.0);
                // Пропорциональное заполнение: активные блоки растягиваются на
                // свободную высоту окна (и снова сжимаются, когда оно меньше).
                let scale = blocks::fill_scale(height - overhead, &cfg, &heights);
                let bodies = heights.total_visible(&cfg) * scale;
                self.draw_blocks(ui, &cfg, &mut heights, scale);
                let end = ui.cursor().min.y;
                overhead = (end - start) - bodies;
            });
            // Несгибаемая часть окна измеряется каждый кадр — следующий кадр
            // распределяет свободную высоту точнее.
            self.block_overhead = overhead.clamp(0.0, height);
        });
        // Классическая объёмная рамка окна по внешнему краю.
        theme::window_border(ui.painter(), ui.max_rect());

        if background.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if background.drag_stopped() {
            self.persist_window_position(ctx);
        }

        // Свободное изменение размера за 4 края и 4 угла.
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !maximized {
            if let Some(direction) = theme::resize_handles(ui, ui.max_rect()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
            if let Some(direction) = theme::resize_grip(ui, ui.max_rect()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
        }

        self.draw_settings_window(ctx, &cfg);
        self.draw_about_window(ctx);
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
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        app_id,
                        vec2(48.0, 48.0),
                    )));
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("MST").size(18.0));
                        ui.label(egui::RichText::new("Mishenkin Screen Translator").size(12.0));
                        ui.label(format!(
                            "MST {VERSION_LABEL} — лёгкий экранный переводчик на Rust для \
                             Linux (Wayland / X11) в стиле Windows 2000: перевод области \
                             экрана через Spectacle + ручной переводчик + RapidOCR"
                        ));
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
                ui.add_space(10.0);
                if theme::tooltip(theme::button(ui, "Закрыть"), "Закрыть окно «О программе»")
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


    /// Модальный диалог подтверждения закрытия в стиле Windows 2000.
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
                ui.spacing_mut().item_spacing = egui::vec2(11.0, 8.0);
                theme::modal_title_bar(ui, "MST", 20.0);
                ui.add_space(8.0);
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

/// Нажата ли комбинация горячей клавиши `combo` в текущем кадре.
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
        // Ссылка на контекст нужна фоновым потокам (чтение состояния демона,
        // канал перевода в демон): по ней они будят окно через
        // `request_repaint()`.
        self.shared.set_egui_ctx(ctx.clone());
        for cmd in self.shared.drain_commands() {
            self.handle_command(cmd, &ctx);
        }
        // Демон просит показать окно (клик по значку в трее, `--toggle`,
        // `./MST_0.95.4` при уже открытом окне) — выводим его на передний план.
        if self.shared.take_main_focus() {
            self.show_window(&ctx);
        }
        // Автокопирование перевода области: если окно результата
        // закрыто, копирует главное окно — у него тоже есть соединение с
        // Wayland, чтобы владеть буфером обмена. Просьбу снимает `copy-done`.
        let (copy_pending, copy_text) = {
            let s = self.shared.lock();
            (s.copy_pending, s.translation.clone().unwrap_or_default())
        };
        if copy_pending
            && self.store.snapshot().ui.auto_copy_result
            && !copy_text.trim().is_empty()
        {
            ctx.copy_text(copy_text);
            let _ = crate::ipc::send_command(&Command::CopyDone);
            self.shared.lock().copy_pending = false;
            tracing::info!("перевод области скопирован в буфер обмена (главное окно)");
        }
        // Системное закрытие (Alt+F4 / кнопка ОС / крестик `×`) перехватываем
        // и показываем диалог; окно завершается только после подтверждения.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_close();
        }

        self.draw_running(ui, &ctx);

        self.draw_close_confirm(&ctx);

        // Локальный перехват горячих клавиш (работает и без XDG-портала).
        if !ctx.egui_wants_keyboard_input() {
            let keys = self.store.snapshot().hotkeys;
            if hotkey_pressed(&ctx, &keys.snip_translate) {
                self.start_snip(&ctx);
            } else if hotkey_pressed(&ctx, &keys.show_hide) {
                self.handle_command(Command::ShowHide, &ctx);
            }
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Версия `0.97.4` отображается в заголовке окна и в статус-баре, а отступ
    /// надписи `ver. 0.97.4` от ресайз-грипа — 18–20 px.
    #[test]
    fn version_and_status_bar_spacing_match_0_97_4() {
        assert_eq!(VERSION_LABEL, "0.97.4");
        assert!(
            (18.0..=20.0).contains(&STATUS_VERSION_GAP),
            "отступ {} px вне диапазона 18–20",
            STATUS_VERSION_GAP
        );
    }

    /// Компактное окно: стартовый размер вмещает кнопку перевода области,
    /// ручной переводчик и историю, а минимальный — остаётся читаемым.
    #[test]
    fn window_is_compact() {
        let (w, h) = WINDOW_SIZE;
        let (min_w, min_h) = MIN_WINDOW_SIZE;
        assert!(w >= 560.0 && h >= 520.0, "окно {w}×{h} слишком мало");
        assert!(min_w < w && min_h < h);
        assert!(min_w >= 480.0, "минимальная ширина {min_w} мала для панелей");
    }

    /// Кнопки вкладок настроек: OCR (RapidOCR), перевод и прокси, окно
    /// перевода, горячие клавиши, система — без вкладок захвата/оверлея.
    #[test]
    fn settings_tabs_cover_the_new_architecture() {
        let labels: Vec<&str> = SettingsTab::ALL.iter().map(|(_, label)| *label).collect();
        assert_eq!(
            labels,
            vec![
                "OCR (RapidOCR)",
                "Перевод и прокси",
                "Окно перевода",
                "Горячие клавиши",
                "Система"
            ]
        );
        assert!(!labels.iter().any(|l| l.contains("Захват")));
        // Отдельная вкладка оформления окна результата (0.97.2).
        assert!(labels.contains(&"Окно перевода"));
        assert_eq!(
            SettingsTab::ALL
                .iter()
                .position(|(tab, _)| *tab == SettingsTab::ResultWindow),
            Some(2)
        );
    }

    /// «Открыть папку» в «О программе» ведёт в родительский каталог файла.
    #[test]
    fn about_open_folder_buttons_use_parent_directories() {
        use std::path::{Path, PathBuf};
        assert_eq!(
            parent_dir_for_open(Path::new("/home/mine/.config/mst/config.json")),
            Some(PathBuf::from("/home/mine/.config/mst"))
        );
        assert_eq!(
            parent_dir_for_open(Path::new("/config.json")),
            Some(PathBuf::from("/"))
        );
    }
}

