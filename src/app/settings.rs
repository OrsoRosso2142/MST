//! Модальное окно настроек MST 0.9.
//!
//! Четыре вкладки: **OCR (RapidOCR)**, **Перевод и прокси**, **Горячие
//! клавиши** и **Система**. Настроек непрерывного захвата, FPS, стабилизации
//! кадра и оверлея больше нет — этих подсистем в версии 0.9 не существует.

use eframe::egui;

use crate::config::{self, Config};
use crate::hotkeys::ShortcutAction;
use crate::theme;
use crate::translate::EngineKind;
use crate::translate::worker::Job;

use super::*;

impl TranslatorApp {
    /// Модальное окно настроек в стиле Win2000 (вкладки + группы).
    pub(super) fn draw_settings_window(&mut self, ctx: &egui::Context, cfg: &Config) {
        if !self.settings_open {
            return;
        }
        let mut tab = self.settings_tab;
        let mut pos = self.settings_pos.unwrap_or(egui::pos2(60.0, 60.0));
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
                theme::scroll_area(ui, "mst-settings-scroll", Some(380.0), false, |ui| {
                    match tab {
                        SettingsTab::Ocr => self.settings_ocr(ui, cfg),
                        SettingsTab::Translate => {
                            self.settings_translate(ui, cfg);
                            ui.add_space(4.0);
                            self.settings_proxy(ui, cfg);
                        }
                        SettingsTab::Hotkeys => self.settings_hotkeys(ui, cfg),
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

    /// Вкладка «OCR (RapidOCR)»: язык, модель, потоки ONNX, статус загрузки.
    fn settings_ocr(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "RapidOCR", |ui| {
            ui.horizontal_wrapped(|ui| {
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
                ui.label(format!(
                    "модель: {}",
                    crate::ocr::models::rec_label(&cfg.ocr.lang)
                ));
            });
            ui.label(
                "Модели RapidOCR (PP-OCRv4 det + cyrillic/latin/japan rec) скачиваются один \
                 раз в ~/.local/share/mst/models/ с проверкой SHA-256 и через настроенный прокси.",
            );
            if crate::ocr::models::lang_rec(&cfg.ocr.lang).is_none() {
                ui.horizontal(|ui| {
                    self.ui_icon(ui, crate::icon::IconKind::Warning, 16.0);
                    ui.colored_label(
                        theme::ERROR_TEXT,
                        "«Авто» и «Английский» используют встроенную модель PP-OCRv4 (латиница и \
                         китайский): кириллица распознаётся латинскими буквами. Для русского \
                         текста выберите «Русский» (кириллическая модель).",
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("Потоки ONNX (0 — авто, не больше 4):");
                let mut threads = cfg.ocr.intra_threads;
                let response = ui.add(
                    egui::DragValue::new(&mut threads)
                        .range(0..=16)
                        .speed(1.0),
                );
                if response.changed() {
                    self.save_ocr(|c| c.intra_threads = threads);
                }
            });
            // Игровая предобработка: мелкий светлый текст на тёмной плашке
            // распознаётся без склеивания слов (2× Triangle → grayscale →
            // автоинверсия → мягкое контрастное растяжение → белая рамка).
            let mut game = cfg.ocr.game_preprocess;
            if theme::tooltip(
                theme::checkbox(
                    ui,
                    &mut game,
                    "Игровая предобработка (2× + автоинверсия + растяжение контраста)",
                ),
                "Увеличить снимок вдвое (билинейно), перевести в оттенки серого, \
                 автоинвертировать тёмный фон, мягко растянуть контраст и добавить белую \
                 рамку 16 px — для мелкого светлого текста на тёмной плашке в играх",
            )
            .changed()
            {
                self.save_ocr(|c| c.game_preprocess = game);
            }
            if game {
                let mut hard = cfg.ocr.hard_binarize;
                if theme::tooltip(
                    theme::checkbox(ui, &mut hard, "Жёсткая бинаризация Оцу"),
                    "Чисто чёрный текст на чисто белом фоне (режим 0.91). На сглаженных \
                     игровых шрифтах утолщает буквы и склеивает слова — включайте только \
                     для очень чёткого пиксельного текста",
                )
                .changed()
                {
                    self.save_ocr(|c| c.hard_binarize = hard);
                }
                ui.label(
                    "Мягкое растяжение контраста (2–98 % процентили), автоинверсия \
                     (mean < 128) и белая рамка 16 px выполняются на чистом Rust; \
                     детектор работает с limit_side_len = 1920, unclip = 1.8.",
                );
            }
            let (ocr_status, runs) = {
                let s = self.shared.lock();
                (s.ocr_status.clone(), s.ocr_runs)
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Статус: {ocr_status} · прогонов: {runs}"));
                if theme::tooltip(
                    theme::button(ui, "Повторить загрузку моделей"),
                    "Повторить скачивание моделей OCR, если первая загрузка не удалась",
                )
                .clicked()
                {
                    self.shared.request_ocr_retry();
                }
            });
            ui.label(format!(
                "Каталог моделей: {}",
                crate::ocr::models::models_dir().display()
            ));
        });
    }
}

impl TranslatorApp {
    /// Вкладка «Перевод и прокси»: движок, языки, ключи, прокси.
    fn settings_translate(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Движок перевода", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Провайдер:");
                let engine_opts: Vec<(&str, &str)> =
                    EngineKind::ALL.iter().map(|k| (k.id(), k.label())).collect();
                let current = EngineKind::parse(&cfg.translate.engine);
                if let Some(id) =
                    theme::combo(ui, "cfg-engine", 220.0, current.label(), &engine_opts)
                {
                    self.save_translate(|c| c.engine = id.to_string());
                }
                let translating = self.shared.translating();
                if theme::tooltip(
                    theme::button_enabled(ui, "Проверить подключение", !translating),
                    "Проверить доступность выбранного движка перевода",
                )
                .clicked()
                    && self.job_tx.send(Job::Check).is_err()
                {
                    tracing::warn!("канал перевода закрыт — проверка не запущена");
                }
                if theme::tooltip(
                    theme::button_enabled(ui, "Проверить прокси", !translating),
                    "Запросить внешний IP через SOCKS5-прокси",
                )
                .clicked()
                    && self.job_tx.send(Job::CheckProxy).is_err()
                {
                    tracing::warn!("канал перевода закрыт — проверка прокси не запущена");
                }
            });
            let (status, error) = {
                let s = self.shared.lock();
                (s.translation_status.clone(), s.translation_error.clone())
            };
            ui.label(format!("Статус: {status}"));
            if let Some(err) = &error {
                ui.colored_label(theme::ERROR_TEXT, format!("Ошибка: {err}"));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Язык оригинала:");
                let mut options: Vec<(&str, &str)> =
                    Vec::with_capacity(config::TRANSLATE_LANGS.len() + 1);
                options.push(("auto", "Авто (определять автоматически)"));
                options.extend(config::TRANSLATE_LANGS.iter().copied());
                if let Some(code) = theme::combo(
                    ui,
                    "cfg-source-lang",
                    200.0,
                    theme::label_for(&cfg.translate.source_lang, &options),
                    &options,
                ) {
                    self.save_translate(|c| c.source_lang = code.to_string());
                }
                ui.label("Язык перевода:");
                if let Some(code) = theme::combo(
                    ui,
                    "cfg-target-lang",
                    180.0,
                    theme::label_for(&cfg.translate.target_lang, &config::TRANSLATE_LANGS),
                    &config::TRANSLATE_LANGS,
                ) {
                    self.save_translate(|c| c.target_lang = code.to_string());
                }
            });
        });

        theme::group_box(ui, "API-ключи и параметры провайдеров", |ui| {
            ui.label(
                "Ключи хранятся в системной службе keyring; поля ниже — резервная копия \
                 в config.json. Бесплатные движки ключей не требуют.",
            );
            let mut key = cfg.translate.google_cloud_key.clone();
            if theme::text_edit(ui, &mut key, 420.0, true, "Google Cloud API key").changed() {
                self.save_translate(|c| c.google_cloud_key = key.clone());
            }
            let mut key = cfg.translate.yandex_key.clone();
            if theme::text_edit(ui, &mut key, 420.0, true, "Yandex Cloud API key").changed() {
                self.save_translate(|c| c.yandex_key = key.clone());
            }
            let mut folder = cfg.translate.yandex_folder.clone();
            if theme::text_edit(ui, &mut folder, 300.0, false, "Yandex folder id").changed() {
                self.save_translate(|c| c.yandex_folder = folder.clone());
            }
            let mut key = cfg.translate.openrouter_key.clone();
            if theme::text_edit(ui, &mut key, 420.0, true, "OpenRouter API key").changed() {
                self.save_translate(|c| c.openrouter_key = key.clone());
            }
            let mut model = cfg.translate.openrouter_model.clone();
            if theme::text_edit(ui, &mut model, 300.0, false, "OpenRouter model").changed() {
                self.save_translate(|c| c.openrouter_model = model.clone());
            }
            let mut url = cfg.translate.lingva_url.clone();
            if theme::text_edit(ui, &mut url, 360.0, false, "Lingva URL").changed() {
                self.save_translate(|c| c.lingva_url = url.clone());
            }
            let mut email = cfg.translate.mymemory_email.clone();
            if theme::text_edit(ui, &mut email, 300.0, false, "MyMemory email (необязательно)")
                .changed()
            {
                self.save_translate(|c| c.mymemory_email = email.clone());
            }
        });
    }
}


impl TranslatorApp {
    /// SOCKS5-прокси (отдельный блок той же вкладки).
    fn settings_proxy(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "SOCKS5-прокси", |ui| {
            let mut enabled = cfg.proxy.enabled;
            if theme::tooltip(
                theme::checkbox(ui, &mut enabled, "Использовать прокси"),
                "Передавать запросы движков и загрузку моделей через SOCKS5-прокси",
            )
            .changed()
            {
                self.save_proxy(|c| c.enabled = enabled);
            }
            ui.horizontal(|ui| {
                ui.label("Хост:");
                let mut host = cfg.proxy.host.clone();
                if theme::text_edit(ui, &mut host, 200.0, false, "127.0.0.1").changed() {
                    self.save_proxy(|c| c.host = host.clone());
                }
                ui.label("Порт:");
                let mut port = cfg.proxy.port;
                if ui
                    .add(egui::DragValue::new(&mut port).range(1..=65535))
                    .changed()
                {
                    self.save_proxy(|c| c.port = port);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Пользователь:");
                let mut user = cfg.proxy.username.clone();
                if theme::text_edit(ui, &mut user, 200.0, false, "необязательно").changed() {
                    self.save_proxy(|c| c.username = user.clone());
                }
            });
            ui.horizontal(|ui| {
                ui.label("Пароль:");
                let mut password = self.secrets.get("proxy_password").unwrap_or_default();
                if theme::text_edit(ui, &mut password, 200.0, true, "необязательно").changed() {
                    self.save_secret("proxy_password", &password);
                }
            });
            ui.label("Пароль хранится в системной службе keyring, а не в config.json.");
        });
    }
}


impl TranslatorApp {
    /// Вкладка «Горячие клавиши»: установка системного шортката KDE Plasma в
    /// один клик, два действия и настройка через XDG GlobalShortcuts Portal.
    fn settings_hotkeys(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        self.settings_kde_shortcut(ui, cfg);
        theme::group_box(ui, "Горячие клавиши (KDE Plasma)", |ui| {
            ui.label(
                "Комбинации работают глобально, даже когда окно MST скрыто в трее. \
                 «Перевести область экрана» снимает выделение через Spectacle и переводит его.",
            );
            for action in ShortcutAction::ALL {
                ui.horizontal_wrapped(|ui| {
                    ui.label(action.label());
                    let mut value = action.binding(&cfg.hotkeys).to_string();
                    let valid = config::parse_hotkey(&value).is_some();
                    if theme::text_edit(ui, &mut value, 130.0, false, "Alt+Q").changed()
                        && config::parse_hotkey(&value).is_some()
                    {
                        self.set_hotkey(action, value.clone());
                    }
                    if !valid {
                        ui.colored_label(theme::ERROR_TEXT, "не распознано");
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Команда:");
                    let command = action.current_command();
                    ui.add(egui::Label::new(egui::RichText::new(&command).size(11.0)).truncate());
                    if theme::tooltip(
                        theme::button(ui, "Скопировать команду"),
                        "Скопировать команду запуска текущего бинарника MST — вставьте её \
                         в «Параметры системы → Клавиатура → Сочетания клавиш» KDE Plasma",
                    )
                    .clicked()
                    {
                        ui.ctx().copy_text(command.clone());
                        self.shared
                            .set_status(format!("Команда скопирована: {command}"));
                    }
                    if theme::tooltip(
                        theme::button(ui, "Проверить IPC-вызов"),
                        "Отправить команду через сокет mst.sock — ровно так, как это делает \
                         системное сочетание клавиш KDE",
                    )
                    .clicked()
                    {
                        self.check_ipc(action);
                    }
                });
            }
            ui.add_space(2.0);
            if theme::tooltip(
                theme::button(ui, "Открыть диалог портала"),
                "Открыть системный диалог назначения сочетаний XDG Global Shortcuts \
                 (KDE Plasma 6 Wayland)",
            )
            .clicked()
            {
                self.shared.request_configure_shortcuts();
                self.shared
                    .set_status("Открытие диалога настройки сочетаний XDG Global Shortcuts…");
            }
            ui.label(
                "KDE Plasma: Параметры системы → Клавиатура → Сочетания клавиш → Добавить \
                 новую → Команда или сценарий… — вставьте скопированную команду.",
            );
            ui.label(
                "XDG GlobalShortcuts Portal (KDE Plasma 6 Wayland): сочетания назначаются \
                 системным диалогом, а команды доходят до MST, даже когда окно скрыто в трее.",
            );
        });
    }

    /// Блок «Системный шорткат KDE Plasma»: захват комбинации и установка в KDE
    /// одним нажатием кнопки «Установить шорткат в KDE».
    fn settings_kde_shortcut(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        if self.hotkey_candidate.is_empty() {
            self.hotkey_candidate = cfg.hotkeys.snip_translate.clone();
        }
        theme::group_box(ui, "Системный шорткат KDE Plasma", |ui| {
            ui.label(
                "Нажмите сочетание клавиш и кнопку «Установить шорткат в KDE» — MST сам \
                 создаст действие mst-snip.desktop и пропишет комбинацию в kglobalshortcutsrc. \
                 Сочетание работает во всей системе KDE Plasma, поверх игр и любых окон.",
            );
            // Захват нажатия: одна клавиша с модификаторами (Esc — отмена).
            if self.hotkey_capture
                && let Some(combo) = capture_hotkey_combo(ui.ctx())
            {
                self.hotkey_capture = false;
                if !combo.is_empty() {
                    self.hotkey_candidate = combo;
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Сочетание:");
                let mut candidate = self.hotkey_candidate.clone();
                if theme::text_edit(ui, &mut candidate, 130.0, false, "Alt+Q").changed() {
                    self.hotkey_candidate = candidate;
                }
                let label = if self.hotkey_capture {
                    "Нажмите сочетание… (Esc — отмена)"
                } else {
                    "Нажать сочетание…"
                };
                if theme::tooltip(
                    theme::button(ui, label),
                    "Нажмите кнопку, затем нужную комбинацию на клавиатуре \
                     (например, Alt+Q или Ctrl+Shift+X)",
                )
                .clicked()
                {
                    self.hotkey_capture = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Готовые комбинации:");
                for preset in HOTKEY_PRESETS {
                    if theme::button(ui, preset).clicked() {
                        self.hotkey_candidate = preset.to_string();
                        self.hotkey_capture = false;
                    }
                }
            });
            // Статус установки в KDE.
            match crate::hotkeys::installed_kde_shortcut() {
                Some(combo) => {
                    ui.label(format!("Установлен в KDE: {combo}"));
                }
                None => {
                    ui.label("В KDE сочетание ещё не установлено.");
                }
            }
            ui.horizontal_wrapped(|ui| {
                if theme::tooltip(
                    theme::button(ui, "Установить шорткат в KDE"),
                    "Создать действие mst-snip.desktop и прописать сочетание в \
                     kglobalshortcutsrc — сочетание сразу заработает во всей системе",
                )
                .clicked()
                {
                    let combo = self.hotkey_candidate.clone();
                    self.install_kde_hotkey(&combo);
                }
                let installed = crate::hotkeys::installed_kde_shortcut().is_some();
                if theme::tooltip(
                    theme::button_enabled(ui, "Удалить из KDE", installed),
                    "Убрать действие mst-snip.desktop и сочетание из настроек KDE",
                )
                .clicked()
                {
                    self.remove_kde_hotkey();
                }
                if theme::tooltip(
                    theme::button(ui, "Скопировать команду"),
                    "Запасной путь: скопировать команду запуска и вставить её вручную \
                     в «Параметры системы → Клавиатура → Сочетания клавиш»",
                )
                .clicked()
                {
                    let command = ShortcutAction::SnipTranslate.current_command();
                    ui.ctx().copy_text(command.clone());
                    self.shared
                        .set_status(format!("Команда скопирована: {command}"));
                }
            });
            ui.label(format!(
                "Файлы KDE: {} и {}",
                crate::hotkeys::kde_desktop_path().display(),
                crate::hotkeys::kglobalshortcuts_path().display()
            ));
        });
    }

    /// Установить системный шорткат KDE и синхронизировать комбинацию в конфиге.
    fn install_kde_hotkey(&mut self, combo: &str) {
        let Some(exe) = crate::hotkeys::current_exe_path() else {
            self.shared
                .set_status("Шорткат KDE не установлен: не найден путь к бинарнику MST");
            return;
        };
        match crate::hotkeys::install_kde_shortcut(combo, &exe) {
            Ok(()) => {
                let kde = crate::hotkeys::kde_shortcut(combo).unwrap_or_else(|| combo.to_string());
                self.set_hotkey(ShortcutAction::SnipTranslate, kde.clone());
                tracing::info!(shortcut = %kde, "системный шорткат KDE установлен");
                self.shared
                    .set_status(format!("Системный шорткат KDE установлен: {kde}"));
            }
            Err(e) => {
                tracing::warn!("шорткат KDE не установлен: {e:#}");
                self.shared
                    .set_status(format!("Шорткат KDE не установлен: {e}"));
            }
        }
    }

    /// Удалить системный шорткат KDE.
    fn remove_kde_hotkey(&mut self) {
        match crate::hotkeys::remove_kde_shortcut() {
            Ok(()) => {
                tracing::info!("системный шорткат KDE удалён");
                self.shared
                    .set_status("Системный шорткат KDE удалён (mst-snip.desktop)");
            }
            Err(e) => {
                tracing::warn!("шорткат KDE не удалён: {e:#}");
                self.shared
                    .set_status(format!("Не удалось удалить шорткат KDE: {e}"));
            }
        }
    }

    /// Сохранить комбинацию одного системного действия.
    fn set_hotkey(&self, action: ShortcutAction, value: String) {
        self.save_hotkeys(|c| match action {
            ShortcutAction::SnipTranslate => c.snip_translate = value,
            ShortcutAction::ToggleWindow => c.show_hide = value,
        });
    }

    /// Проверить системный вызов: отправить IPC-команду действия через
    /// `mst.sock` — ровно так, как это делает сочетание клавиш KDE.
    fn check_ipc(&mut self, action: ShortcutAction) {
        let delivered = crate::ipc::send_command(&action.portal_command());
        self.shared.set_status(if delivered {
            match action {
                ShortcutAction::SnipTranslate => {
                    "IPC: команда snip-translate доставлена — открывается выделение области"
                }
                ShortcutAction::ToggleWindow => {
                    "IPC: команда toggle доставлена — окно MST показано/скрыто"
                }
            }
        } else {
            "IPC: сокет mst.sock не отвечает — системный шорткат не разбудит MST"
        });
    }
}

impl TranslatorApp {
    /// Вкладка «Система»: автозапуск, окно результата, пути, выход.
    fn settings_system(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        theme::group_box(ui, "Автозапуск и трей", |ui| {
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
                "Файл автозапуска: {}",
                crate::autostart::desktop_path().display()
            ));
            let mut on_top = cfg.ui.always_on_top;
            if theme::checkbox(ui, &mut on_top, "Держать окно поверх остальных").changed() {
                self.save_ui(|c| c.always_on_top = on_top);
                self.set_always_on_top(ctx, on_top);
            }
            let mut result_window = cfg.ui.translation_window;
            if theme::tooltip(
                theme::checkbox(ui, &mut result_window, "Окно результата «MST — перевод»"),
                "Показывать компактное окно с переводом, когда главное окно скрыто в трее",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window = result_window);
            }
            let mut auto_copy = cfg.ui.auto_copy_result;
            if theme::tooltip(
                theme::checkbox(
                    ui,
                    &mut auto_copy,
                    "Копировать перевод области в буфер обмена",
                ),
                "После перевода области по системному сочетанию KDE результат сразу \
                 попадает в буфер обмена",
            )
            .changed()
            {
                self.save_ui(|c| c.auto_copy_result = auto_copy);
            }
        });

        theme::group_box(ui, "Прочее", |ui| {
            ui.label(format!("Конфигурация: {}", self.store.path().display()));
            ui.label(format!(
                "Модели OCR: {}",
                crate::ocr::models::models_dir().display()
            ));
            ui.label("Снимок области: Spectacle (KDE Plasma), иначе XDG Screenshot Portal.");
            if theme::tooltip(theme::button(ui, "Выход"), "Завершить работу программы MST")
                .clicked()
            {
                self.quit_now(ctx);
            }
        });
    }
}

/// Готовые комбинации для системного шортката KDE (популярные и свободные).
const HOTKEY_PRESETS: [&str; 4] = ["Alt+Q", "Alt+W", "Ctrl+Shift+X", "Print"];

/// Считать нажатую в этом кадре комбинацию в нотации `Ctrl+Shift+X`.
///
/// Возвращает `None`, если клавиш не нажимали, и `Some("")` при `Esc` — так
/// интерактивный захват отменяется.
fn capture_hotkey_combo(ctx: &egui::Context) -> Option<String> {
    let events = ctx.input(|i| i.events.clone());
    for event in events {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        {
            if key == egui::Key::Escape {
                return Some(String::new());
            }
            return Some(combo_from_key(key, modifiers));
        }
    }
    None
}

/// Комбинация клавиш в нотации MST/KDE для нажатия egui.
fn combo_from_key(key: egui::Key, modifiers: egui::Modifiers) -> String {
    let mut combo = String::new();
    for (enabled, name) in [
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (modifiers.mac_cmd, "Meta"),
    ] {
        if enabled {
            combo.push_str(name);
            combo.push('+');
        }
    }
    combo.push_str(key.name());
    combo
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Захват клавиш собирает комбинацию ровно в формате KDE.
    #[test]
    fn hotkey_capture_formats_the_pressed_combination() {
        assert_eq!(
            combo_from_key(egui::Key::Q, egui::Modifiers::ALT),
            "Alt+Q"
        );
        assert_eq!(
            combo_from_key(
                egui::Key::X,
                egui::Modifiers::CTRL.plus(egui::Modifiers::SHIFT)
            ),
            "Ctrl+Shift+X"
        );
        assert_eq!(
            combo_from_key(
                egui::Key::S,
                egui::Modifiers::SHIFT.plus(egui::Modifiers::MAC_CMD)
            ),
            "Shift+Meta+S"
        );
        assert_eq!(combo_from_key(egui::Key::F5, egui::Modifiers::NONE), "F5");
    }

    /// Готовые комбинации — валидные для KDE и уникальные.
    #[test]
    fn hotkey_presets_are_valid_kde_combinations() {
        let mut names: Vec<String> = Vec::new();
        for preset in HOTKEY_PRESETS {
            let combo = crate::hotkeys::kde_shortcut(preset)
                .unwrap_or_else(|| panic!("пресет {preset} не форматируется"));
            names.push(combo);
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), HOTKEY_PRESETS.len(), "пресеты повторяются");
        assert!(HOTKEY_PRESETS.contains(&"Alt+Q"));
        assert!(HOTKEY_PRESETS.contains(&"Print"));
    }
}

