//! Модальное окно настроек MST 0.9.
//!
//! Четыре вкладки: **OCR (RapidOCR)**, **Перевод и прокси**, **Горячие
//! клавиши** и **Система**. Настроек непрерывного захвата, FPS, стабилизации
//! кадра и оверлея больше нет — этих подсистем в версии 0.9 не существует.

use eframe::egui;

use crate::config::{self, Config};
use crate::hotkeys::{self, ShortcutAction};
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
                        SettingsTab::Hotkeys => {
                            self.settings_hotkeys(ui, cfg);
                            ui.add_space(4.0);
                            self.settings_hotkey_diagnostics(ui);
                        }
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
    /// Вкладка «Горячие клавиши»: два действия, GNOME gsettings и диагностика.
    fn settings_hotkeys(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        theme::group_box(ui, "Горячие клавиши (системные)", |ui| {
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
                    if theme::tooltip(
                        theme::button(ui, "Скопировать команду"),
                        "Скопировать команду запуска текущего бинарника MST — вставьте её \
                         в настройках клавиатуры KDE, XFCE, Hyprland или Sway",
                    )
                    .clicked()
                    {
                        ui.ctx().copy_text(action.current_command());
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                if theme::tooltip(
                    theme::button(ui, "Установить в систему"),
                    "Зарегистрировать сочетания в GNOME (gsettings) и прописать путь \
                     к текущему бинарнику",
                )
                .clicked()
                {
                    match hotkeys::install_gnome_shortcuts(&cfg.hotkeys) {
                        Ok(paths) => self.shared.set_status(format!(
                            "Горячие клавиши MST установлены в GNOME ({})",
                            paths.len()
                        )),
                        Err(e) => {
                            tracing::warn!("не удалось установить горячие клавиши GNOME: {e:#}");
                            self.shared
                                .set_status(format!("Горячие клавиши GNOME: {e}"));
                        }
                    }
                }
                if theme::tooltip(
                    theme::button(ui, "Открыть диалог портала"),
                    "Открыть системный диалог назначения сочетаний XDG Global Shortcuts",
                )
                .clicked()
                {
                    self.shared.request_configure_shortcuts();
                    self.shared.set_status(
                        "Открытие диалога настройки сочетаний XDG Global Shortcuts…",
                    );
                }
                if theme::tooltip(
                    theme::button(ui, "Обновить путь в системе"),
                    "Прописать в уже установленных записях gsettings путь к текущему \
                     бинарнику MST, сохранив назначенные клавиши",
                )
                .clicked()
                {
                    match hotkeys::refresh_gnome_commands() {
                        Ok(updated) if updated.is_empty() => self.shared.set_status(
                            "Системные шорткаты: путь уже указывает на текущий бинарник",
                        ),
                        Ok(updated) => self.shared.set_status(format!(
                            "Системные шорткаты: путь обновлён для {} действий",
                            updated.len()
                        )),
                        Err(e) => {
                            tracing::warn!("не удалось обновить путь шорткатов: {e:#}");
                            self.shared
                                .set_status(format!("Обновление пути шорткатов: {e}"));
                        }
                    }
                }
                if theme::tooltip(
                    theme::button(ui, "Удалить из системы"),
                    "Удалить только записи MST из GNOME gsettings, не трогая чужие сочетания",
                )
                .clicked()
                {
                    match hotkeys::remove_gnome_shortcuts() {
                        Ok(()) => self
                            .shared
                            .set_status("Горячие клавиши MST удалены из GNOME"),
                        Err(e) => {
                            tracing::warn!("не удалось удалить горячие клавиши GNOME: {e:#}");
                            self.shared
                                .set_status(format!("Удаление горячих клавиш GNOME: {e}"));
                        }
                    }
                }
            });
            ui.label(
                "GNOME — кнопка «Установить в систему»; Wayland/KDE — диалог портала. Для \
                 XFCE, Hyprland и Sway скопируйте команду и вставьте её в настройках \
                 клавиатуры. Команда всегда указывает на текущий бинарник MST_0.9.",
            );
        });
    }

    /// Сохранить комбинацию одного системного действия.
    fn set_hotkey(&self, action: ShortcutAction, value: String) {
        self.save_hotkeys(|c| match action {
            ShortcutAction::SnipTranslate => c.snip_translate = value,
            ShortcutAction::ToggleWindow => c.show_hide = value,
        });
    }
}


impl TranslatorApp {
    /// Диагностика системного вызова (команда `mst-snip` и IPC).
    fn settings_hotkey_diagnostics(&mut self, ui: &mut egui::Ui) {
        theme::group_box(ui, "Диагностика системного вызова", |ui| {
            match hotkeys::installed_command(ShortcutAction::SnipTranslate) {
                Ok(Some(command)) => {
                    ui.label(format!("gsettings mst-snip → {command}"));
                    match hotkeys::command_executable(&command) {
                        Some(path) if std::path::Path::new(&path).exists() => {
                            ui.label(format!("• файл найден: {path}"));
                        }
                        Some(path) => {
                            ui.colored_label(
                                theme::ERROR_TEXT,
                                format!(
                                    "• файл не найден: {path} — нажмите «Установить в \
                                     систему», чтобы прописать текущий бинарник"
                                ),
                            );
                        }
                        None => {
                            ui.colored_label(
                                theme::ERROR_TEXT,
                                "• команда пуста — шорткат не сможет запустить MST",
                            );
                        }
                    }
                }
                Ok(None) => {
                    ui.label(
                        "gsettings: записи mst-snip нет — нажмите «Установить в систему» \
                         или назначьте сочетание в диалоге портала.",
                    );
                }
                Err(e) => {
                    ui.label(format!(
                        "gsettings недоступен ({e}) — назначьте сочетание в системных \
                         настройках клавиатуры."
                    ));
                }
            }
            if theme::tooltip(
                theme::button(ui, "Проверить IPC-вызов"),
                "Отправить команду snip-translate через сокет mst.sock — ровно так, как \
                 это делает системный шорткат",
            )
            .clicked()
            {
                let delivered = crate::ipc::send_command(&crate::shared::Command::SnipTranslate);
                self.shared.set_status(if delivered {
                    "IPC: команда snip-translate доставлена — открывается выделение области"
                } else {
                    "IPC: сокет mst.sock не отвечает — системный шорткат не разбудит MST"
                });
            }
        });
    }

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

