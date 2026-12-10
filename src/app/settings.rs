//! Модальное окно настроек MST 0.9.
//!
//! Пять вкладок: **OCR (RapidOCR)**, **Перевод и прокси**, **Окно перевода**
//! (оформление окна `MST — перевод`, версия 0.97.2), **Горячие клавиши** и
//! **Система**. Настроек непрерывного захвата, FPS, стабилизации кадра и
//! оверлея больше нет — этих подсистем в версии 0.9 не существует.

use eframe::egui;

use crate::config::{self, Config};
use crate::hotkeys::ShortcutAction;
use crate::theme;
use crate::translate::EngineKind;
use crate::translate::worker::Job;
use crate::translation_window::{GAME_MODE_DEFAULT_OPACITY, clamp_opacity};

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
                // Вкладок стало пять (0.97.2): на узком окне они переносятся,
                // а не обрезаются правым краем.
                ui.horizontal_wrapped(|ui| {
                    for (candidate, label) in SettingsTab::ALL {
                        if theme::tab(ui, label, tab == candidate) {
                            tab = candidate;
                        }
                    }
                });
                theme::separator(ui);
                let _ = theme::scroll_area(ui, "mst-settings-scroll", Some(380.0), false, |ui| {
                    match tab {
                        SettingsTab::Ocr => self.settings_ocr(ui, cfg),
                        SettingsTab::Translate => {
                            self.settings_translate(ui, cfg);
                            ui.add_space(4.0);
                            self.settings_proxy(ui, cfg);
                        }
                        SettingsTab::Hotkeys => self.settings_hotkeys(ui, cfg),
                        SettingsTab::ResultWindow => self.settings_result_window(ui, cfg),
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

    /// Вкладка «OCR (RapidOCR)»: язык и модель, потоки ONNX, одна галочка
    /// игровой предобработки, статус моделей и повтор загрузки.
    ///
    /// Никаких длинных предупреждений и под-галочек: все подсказки — короткие
    /// строки с переносом (`.wrap()`), поэтому текст никогда не обрезается за
    /// правой границей окна.
    fn settings_ocr(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "RapidOCR", |ui| {
            // Профиль модели (0.97): быстрый PP-OCRv4 Mobile или точный
            // PP-OCRv4 Server. Обе модели хранятся рядом в ~/.local/share/mst/
            // models/, поэтому переключение мгновенное и без повторной загрузки.
            ui.horizontal(|ui| {
                ui.label("Модель OCR:");
                let current = config::ocr_model_label(&cfg.ocr.model);
                if let Some(id) = theme::combo(
                    ui,
                    "cfg-ocr-model",
                    250.0,
                    current,
                    &config::OCR_MODELS,
                ) {
                    self.save_ocr(|c| c.model = id.to_string());
                    self.shared.set_status(format!(
                        "Модель OCR: {} — фоновый демон перезагрузит модель",
                        config::ocr_model_label(id)
                    ));
                }
            });
            ui.add(
                egui::Label::new(
                    "Server-модель (~90 МБ) медленнее на CPU, но точнее читает \
                     стилизованные игровые шрифты и мелкие буквы",
                )
                .wrap(),
            );
            ui.horizontal(|ui| {
                ui.label("Язык оригинала (OCR):");
                if let Some(code) = theme::combo(
                    ui,
                    "cfg-ocr-lang",
                    170.0,
                    theme::label_for(&cfg.ocr.lang, &config::OCR_LANGS),
                    &config::OCR_LANGS,
                ) {
                    self.save_ocr(|c| c.lang = code.to_string());
                }
                ui.label(crate::ocr::models::active_rec_short_label(
                    &cfg.ocr.model,
                    &cfg.ocr.lang,
                ));
            });
            ui.add(
                egui::Label::new(
                    "Модели RapidOCR скачиваются один раз в ~/.local/share/mst/models/ \
                     с проверкой SHA-256.",
                )
                .wrap(),
            );
            // Подсказка выбора модели (0.95.5): какая модель точнее для игр на
            // английском, а какая — для русского текста.
            ui.add(
                egui::Label::new(
                    "Для игр на английском выбирайте «Английский» (модель PP-OCRv4 — \
                     точнее читает латиницу), для русского текста — «Русский» \
                     (PP-OCRv3 cyrillic).",
                )
                .wrap(),
            );
            if crate::ocr::models::lang_rec(&cfg.ocr.lang).is_none() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            "Для кириллицы выберите «Русский»: встроенная модель читает \
                             только латиницу и CJK.",
                        )
                        .color(theme::ERROR_TEXT),
                    )
                    .wrap(),
                );
            }
            ui.horizontal(|ui| {
                ui.label("Потоки ONNX:");
                let mut threads = cfg.ocr.intra_threads;
                let response = ui.add(
                    egui::DragValue::new(&mut threads)
                        .range(0..=16)
                        .speed(1.0),
                );
                if response.changed() {
                    self.save_ocr(|c| c.intra_threads = threads);
                }
                ui.add(egui::Label::new("(0 — авто)").wrap());
            });
            // Одна простая галочка: включена по умолчанию (миграция в config.rs).
            let mut game = cfg.ocr.game_preprocess;
            if theme::tooltip(
                theme::checkbox(
                    ui,
                    &mut game,
                    "Игровая предобработка (2× увеличение + автоинверсия + Оцу)",
                ),
                "Увеличить снимок вдвое (CatmullRom), перевести в оттенки серого, \
                 автоинвертировать тёмный фон и бинаризовать по Оцу — как в эталонном \
                 Python-скрипте",
            )
            .changed()
            {
                self.save_ocr(|c| c.game_preprocess = game);
            }
            let ocr_status = self.shared.lock().ocr_status.clone();
            ui.add(egui::Label::new(format!("Статус моделей: {ocr_status}")).wrap());
            if theme::tooltip(
                theme::button(ui, "Повторить загрузку моделей"),
                "Повторить скачивание моделей OCR, если первая загрузка не удалась",
            )
            .clicked()
            {
                // Инициализацию OCR повторяет фоновый демон (0.95).
                let _ = crate::ipc::send_command(&Command::OcrRetry);
            }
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
                let _ = crate::ipc::send_command(&Command::ConfigureShortcuts);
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
                // В Plasma 6 демон GlobalAccel живёт внутри KWin и читает список
                // компонентов при старте: если компонента ещё нет в живом
                // демоне, сочетание включится после перезапуска KWin.
                let live = crate::hotkeys::kde_shortcut_live();
                tracing::info!(shortcut = %kde, live, "системный шорткат KDE установлен");
                let status = if live {
                    format!("Системный шорткат KDE установлен: {kde}")
                } else {
                    format!(
                        "Системный шорткат KDE сохранён: {kde} · в Plasma 6 сочетание \
                         включится после перезапуска KWin (выход и вход)"
                    )
                };
                self.shared.set_status(status);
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
    /// Вкладка «Система»: автозапуск демона (systemd --user), пути, выход.
    /// Настройки окна перевода живут на отдельной вкладке «Окно перевода»
    /// (0.97.2).
    fn settings_system(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &Config) {
        theme::group_box(ui, "Автозапуск и трей", |ui| {
            let mut installed = crate::autostart::is_installed();
            if theme::tooltip(
                theme::checkbox(ui, &mut installed, "Запускать вместе с системой"),
                "Включить фоновый демон MST (systemd --user: ~/.config/systemd/user/mst.service)",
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
                "Служба systemd --user: {}",
                crate::autostart::service_path().display()
            ));
            ui.label(format!(
                "Резервный автозапуск: {}",
                crate::autostart::desktop_path().display()
            ));
            ui.label(format!(
                "Фоновый демон: mst.sock {} · состояние {}",
                crate::ipc::socket_path().display(),
                crate::daemon_state::state_path().display()
            ));
            let mut on_top = cfg.ui.always_on_top;
            if theme::checkbox(ui, &mut on_top, "Держать окно поверх остальных").changed() {
                self.save_ui(|c| c.always_on_top = on_top);
                self.set_always_on_top(ctx, on_top);
            }
            let mut result_window = cfg.ui.translation_window;
            if theme::tooltip(
                theme::checkbox(ui, &mut result_window, "Окно результата «MST — перевод»"),
                "Открывать отдельное окно с переводом области поверх всех окон",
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


impl TranslatorApp {
    /// Вкладка «Окно перевода» (0.97.2): режим окна `MST — перевод`, шрифт,
    /// размер, жирность, цвета текста и подложки, прозрачность, отступы и
    /// живой предпросмотр.
    ///
    /// Все значения сохраняются в `~/.config/mst/config.json`
    /// (`ui.translation_window_*`): окно перевода — отдельный процесс, поэтому
    /// оно подхватывает изменения по `mtime` конфигурации без перезапуска.
    fn settings_result_window(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        self.result_window_mode_group(ui, cfg);
        self.result_window_font_group(ui, cfg);
        self.result_window_color_group(ui, cfg);
    }
}


impl TranslatorApp {
    /// Группа «Режим и поведение»: режим окна, «поверх всех окон», автопоказ,
    /// сквозной клик и прозрачность.
    fn result_window_mode_group(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Режим и поведение", |ui| {
            let game_mode = cfg.ui.result_window_game_mode;
            ui.label("Режим окна «MST — перевод»:");
            let mut pick_game = game_mode;
            if theme::tooltip(
                theme::radio(ui, !game_mode, "Классический (окно Windows 2000)"),
                "Синий заголовок, 3D-рамка, кнопки _ □ × и нижняя панель \
                 «Копировать | - 100% +»",
            )
            .clicked()
            {
                pick_game = false;
            }
            if theme::tooltip(
                theme::radio(ui, game_mode, "Игровой (без рамок, сквозной клик)"),
                "Минималистичный полупрозрачный HUD поверх игры: без заголовка и \
                 толстых рамок, клики мыши проходят сквозь окно",
            )
            .clicked()
            {
                pick_game = true;
            }
            if pick_game != game_mode {
                self.save_ui(|c| {
                    c.result_window_game_mode = pick_game;
                    // Игровой HUD по умолчанию полупрозрачный (80 %).
                    if pick_game && (c.translation_window_opacity - 1.0).abs() < 1e-3 {
                        c.translation_window_opacity = GAME_MODE_DEFAULT_OPACITY;
                    }
                    // Сквозной клик включается только вручную (0.95.7).
                    if pick_game {
                        c.result_window_passthrough = false;
                    }
                });
                self.shared.set_status(if pick_game {
                    "Окно перевода: игровой режим — перетащите окно за козырёк и нажмите «Закрепить»"
                } else {
                    "Окно перевода: классический режим Windows 2000"
                });
            }
            // «Держать поверх всех окон» (0.97.2): окно перевода подтверждает
            // уровень AlwaysOnTop при первом кадре, при получении фокуса и при
            // смене режима, поэтому не уходит под игру или браузер.
            let mut on_top = cfg.ui.translation_window_on_top;
            if theme::tooltip(
                theme::checkbox(ui, &mut on_top, "Держать окно перевода поверх всех окон"),
                "Окно «MST — перевод» постоянно подтверждает уровень AlwaysOnTop \
                 (первый кадр, фокус, смена режима) — оно не уходит под игру или браузер",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window_on_top = on_top);
                self.shared.set_status(if on_top {
                    "Окно перевода: всегда поверх всех окон"
                } else {
                    "Окно перевода: обычный уровень окна"
                });
            }
            let mut open = cfg.ui.translation_window;
            if theme::tooltip(
                theme::checkbox(ui, &mut open, "Открывать автоматически при новом переводе"),
                "Показывать окно «MST — перевод» сразу после готового перевода области",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window = open);
            }
            // Автоподстройка высоты под длину текста (0.97.4): длинные диалоги
            // видны целиком, короткий перевод не оставляет пустого места.
            let mut auto_height = cfg.ui.translation_window_auto_height;
            if theme::tooltip(
                theme::checkbox(
                    ui,
                    &mut auto_height,
                    "Автоматически подстраивать высоту под длину текста",
                ),
                "Окно «MST — перевод» само увеличивает высоту под многострочные \
                 диалоги (до 680 точек или 75 % высоты экрана) и уменьшает её для \
                 коротких переводов. Ширина окна остаётся такой, какую выбрали вы",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window_auto_height = auto_height);
                self.shared.set_status(if auto_height {
                    "Окно перевода: высота подстраивается под длину текста"
                } else {
                    "Окно перевода: высота окна фиксирована"
                });
            }
            // «Сбросить размер окна» (0.97.4): сохранённый размер забывается, и
            // следующее окно открывается стандартным 480×320.
            if theme::tooltip(
                theme::button(ui, "Сбросить размер окна"),
                "Забыть сохранённый размер окна перевода: следующее окно откроется \
                 стандартным 480×320 (при включённой автоподстройке высота затем \
                 подстроится под текст)",
            )
            .clicked()
            {
                self.save_ui(|c| c.translation_window_size = None);
                self.shared.set_status(
                    "Размер окна перевода сброшен: стандартный 480×320",
                );
            }
            let mut passthrough = cfg.ui.result_window_passthrough;
            if theme::tooltip(
                theme::checkbox(ui, &mut passthrough, "Сквозной клик в игровом режиме"),
                "Клики и движения мыши проходят сквозь окно перевода прямо в игру. \
                 Включается только вручную — кнопкой «Закрепить» на козырьке, этой \
                 галочкой, кнопкой в верхней панели или пунктом трея; без пробела \
                 и автотаймеров",
            )
            .changed()
            {
                self.save_ui(|c| c.result_window_passthrough = passthrough);
            }
            // Прозрачность окна: ползунок 20–100 %.
            ui.horizontal(|ui| {
                ui.label("Прозрачность окна:");
                let mut percent =
                    (clamp_opacity(cfg.ui.translation_window_opacity) * 100.0).round();
                if theme::tooltip(
                    theme::trackbar(
                        ui,
                        "cfg-result-opacity",
                        170.0,
                        &mut percent,
                        (20.0, 100.0),
                        5.0,
                    ),
                    "Прозрачность окна перевода: 20 % (почти невидимое) — \
                     100 % (непрозрачное)",
                )
                .changed()
                {
                    self.save_ui(|c| c.translation_window_opacity = percent / 100.0);
                }
                ui.label(format!("{percent:.0}%"));
            });
            ui.label(if game_mode {
                "Игровой режим: HUD без заголовка и рамок, текст поверх любой сцены; \
                 сквозной клик включается вручную — кнопкой «Закрепить» на козырьке, \
                 кнопкой в верхней панели или пунктом трея."
            } else {
                "Классический режим: окно Windows 2000 с заголовком, рамкой и нижней панелью."
            });
            // Ограничение Wayland: позицию окна клиент не знает и не задаёт.
            if crate::translation_window::is_wayland() {
                ui.add(egui::Label::new(
                    "Wayland: позиция окна перевода не сохраняется — задайте правило окна \
                     KWin (Системные настройки → Правила окна → «MST — перевод» → \
                     «Положение» → «Применить сначала»).",
                )
                .wrap());
            }
        });
    }
}


impl TranslatorApp {
    /// Группа «Шрифт и текст»: шрифт (Wine Tahoma / моноширинный / свой
    /// `.ttf`/`.otf`), размер 10–36 px, жирность и отступы 2–24 px (0.97.2).
    fn result_window_font_group(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Шрифт и текст", |ui| {
            let family = cfg.ui.translation_window_font_family.trim().to_string();
            let custom = crate::translation_window::is_font_file(&family);
            ui.horizontal(|ui| {
                ui.label("Шрифт:");
                let current = if custom {
                    "Свой шрифт (.ttf/.otf)"
                } else {
                    theme::label_for(&family, &crate::translation_window::RESULT_FONT_OPTIONS)
                };
                if let Some(id) = theme::combo(
                    ui,
                    "cfg-result-font",
                    250.0,
                    current,
                    &crate::translation_window::RESULT_FONT_OPTIONS,
                ) {
                    let label =
                        theme::label_for(id, &crate::translation_window::RESULT_FONT_OPTIONS);
                    self.save_ui(|c| c.translation_window_font_family = id.to_string());
                    self.shared
                        .set_status(format!("Шрифт окна перевода: {label}"));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Свой шрифт (.ttf/.otf):");
                let mut path = if custom { family.clone() } else { String::new() };
                if theme::text_edit(ui, &mut path, 240.0, false, "/usr/share/fonts/…/font.ttf")
                    .changed()
                {
                    let value = if path.trim().is_empty() {
                        config::DEFAULT_RESULT_FONT_FAMILY.to_string()
                    } else {
                        path.trim().to_string()
                    };
                    self.save_ui(move |c| c.translation_window_font_family = value);
                }
            });
            ui.label(
                "Путь к любому .ttf/.otf-файлу: шрифт загружается в окно перевода \
                 автоматически (кириллица должна быть в самом файле).",
            );
            // Размер шрифта: ползунок 10–36 px и кнопки `-` / `+`.
            ui.horizontal(|ui| {
                ui.label("Размер шрифта:");
                let mut size = cfg.ui.result_font_size();
                let mut changed = theme::trackbar(
                    ui,
                    "cfg-result-font-size",
                    150.0,
                    &mut size,
                    config::RESULT_FONT_SIZE_RANGE,
                    1.0,
                )
                .changed();
                if theme::tooltip(
                    theme::button(ui, "-"),
                    "Уменьшить шрифт перевода на 1 px",
                )
                .clicked()
                {
                    size = (size - 1.0).max(config::RESULT_FONT_SIZE_RANGE.0);
                    changed = true;
                }
                if theme::tooltip(
                    theme::button(ui, "+"),
                    "Увеличить шрифт перевода на 1 px",
                )
                .clicked()
                {
                    size = (size + 1.0).min(config::RESULT_FONT_SIZE_RANGE.1);
                    changed = true;
                }
                if changed {
                    let size = config::clamp_result_font_size(size);
                    self.save_ui(move |c| c.translation_window_font_size = size);
                }
                ui.label(format!(
                    "{:.0} px",
                    config::clamp_result_font_size(size)
                ));
            });
            let mut bold = cfg.ui.translation_window_bold;
            if theme::tooltip(
                theme::checkbox(ui, &mut bold, "Жирный шрифт"),
                "Жирное начертание перевода — лучше читается поверх светлых игровых сцен",
            )
            .changed()
            {
                self.save_ui(|c| c.translation_window_bold = bold);
            }
            // Отступы текста от краёв окна: 2–24 px.
            ui.horizontal(|ui| {
                ui.label("Отступы текста:");
                let mut padding = cfg.ui.result_padding();
                if theme::trackbar(
                    ui,
                    "cfg-result-padding",
                    150.0,
                    &mut padding,
                    config::RESULT_PADDING_RANGE,
                    1.0,
                )
                .changed()
                {
                    let padding = config::clamp_result_padding(padding);
                    self.save_ui(move |c| c.translation_window_padding = padding);
                }
                ui.label(format!(
                    "{:.0} px",
                    config::clamp_result_padding(padding)
                ));
            });
        });
    }
}


impl TranslatorApp {
    /// Группа «Цвета и предпросмотр»: пресеты и палитра цвета текста и
    /// подложки HUD, живой предпросмотр и сброс оформления (0.97.2).
    fn result_window_color_group(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Цвета и предпросмотр", |ui| {
            let game_mode = cfg.ui.result_window_game_mode;
            ui.label(if game_mode {
                "Цвет текста (игровой HUD):"
            } else {
                "Цвет текста (классическое окно):"
            });
            ui.horizontal_wrapped(|ui| {
                for (name, rgba) in crate::translation_window::RESULT_TEXT_PRESETS {
                    if theme::tooltip(
                        theme::button(ui, name),
                        format!("Быстрый цвет текста: {name}"),
                    )
                    .clicked()
                    {
                        self.save_ui(move |c| {
                            if c.result_window_game_mode {
                                c.translation_window_text_color = rgba;
                            } else {
                                c.translation_window_classic_text_color = rgba;
                            }
                        });
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Палитра текста:");
                let current = if game_mode {
                    cfg.ui.translation_window_text_color
                } else {
                    cfg.ui.translation_window_classic_text_color
                };
                let mut color = crate::translation_window::rgba_to_color(current);
                if ui.color_edit_button_srgba(&mut color).changed() {
                    let rgba = color.to_array();
                    self.save_ui(move |c| {
                        if c.result_window_game_mode {
                            c.translation_window_text_color = rgba;
                        } else {
                            c.translation_window_classic_text_color = rgba;
                        }
                    });
                }
            });
            ui.label("Цвет подложки игрового HUD:");
            ui.horizontal_wrapped(|ui| {
                for (name, rgba) in crate::translation_window::RESULT_BG_PRESETS {
                    if theme::tooltip(
                        theme::button(ui, name),
                        format!("Цвет подложки HUD: {name}"),
                    )
                    .clicked()
                    {
                        self.save_ui(move |c| c.translation_window_bg_color = rgba);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Палитра подложки:");
                let mut color = crate::translation_window::rgba_to_color(
                    cfg.ui.translation_window_bg_color,
                );
                if ui.color_edit_button_srgba(&mut color).changed() {
                    let rgba = color.to_array();
                    self.save_ui(move |c| c.translation_window_bg_color = rgba);
                }
            });
            self.result_window_preview(ui, cfg);
            if theme::tooltip(
                theme::button(ui, "Сбросить оформление по умолчанию"),
                "Вернуть шрифт Wine Tahoma 15 px, светлый текст HUD, чёрный текст \
                 классического окна, тёмную подложку и отступы 8 px",
            )
            .clicked()
            {
                self.save_ui(|c| {
                    c.translation_window_font_family =
                        config::DEFAULT_RESULT_FONT_FAMILY.to_string();
                    c.translation_window_font_size = config::DEFAULT_RESULT_FONT_SIZE;
                    c.translation_window_bold = false;
                    c.translation_window_text_color = config::DEFAULT_RESULT_TEXT_COLOR;
                    c.translation_window_classic_text_color =
                        config::DEFAULT_RESULT_CLASSIC_TEXT_COLOR;
                    c.translation_window_bg_color = config::DEFAULT_RESULT_BG_COLOR;
                    c.translation_window_padding = config::DEFAULT_RESULT_PADDING;
                });
                self.shared
                    .set_status("Оформление окна перевода сброшено по умолчанию");
            }
        });
    }
}


impl TranslatorApp {
    /// Компактный живой предпросмотр: фон, отступы, шрифт, размер, жирность и
    /// цвет текста ровно такие, как в окне `MST — перевод` (0.97.2).
    fn result_window_preview(&self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Живой предпросмотр", |ui| {
            let game_mode = cfg.ui.result_window_game_mode;
            let style =
                crate::translation_window::result_text_style(ui.ctx(), &cfg.ui, game_mode);
            let background = if game_mode {
                theme::with_alpha(
                    crate::translation_window::rgba_to_color(
                        cfg.ui.translation_window_bg_color,
                    ),
                    clamp_opacity(cfg.ui.translation_window_opacity),
                )
            } else {
                theme::FIELD_BG
            };
            let width = ui.available_width().max(200.0);
            let height = (style.font.size * 3.2).max(56.0);
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, egui::CornerRadius::ZERO, background);
            painter.rect_stroke(
                rect,
                egui::CornerRadius::ZERO,
                egui::Stroke::new(1.0, theme::BEVEL_DARK),
                egui::StrokeKind::Inside,
            );
            let inner = rect.shrink(style.padding);
            crate::translation_window::paint_result_text_in(
                painter,
                inner,
                crate::translation_window::RESULT_PREVIEW_SAMPLE,
                &style,
            );
        });
    }
}

