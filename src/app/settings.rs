//! Модальное окно настроек MST со всеми вкладками.

use eframe::egui;

use crate::config::{self, Config};
use crate::hotkeys::{self, ShortcutAction};
use crate::theme;
use crate::translate::worker::Job;
use crate::translate::EngineKind;

use super::*;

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

impl TranslatorApp {
/// Модальное окно настроек в стиле Win2000 (вкладки + группы).
    ///
    /// Стандартная серая шапка egui отключена (`title_bar(false)`): сверху
    /// рисуется фирменный контрастный синий заголовок Windows 2000
    /// (`#0A246A → #A6CAF0`) с белым жирным текстом и квадратной кнопкой `×`
    /// с 3D-фаской. Окно перетаскивается за этот заголовок, а по внешнему краю
    /// идёт толстая объёмная рамка `theme::window_border`.
    pub(super) fn draw_settings_window(&mut self, ctx: &egui::Context, cfg: &Config) {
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
                ui.label("Потоки ONNX (0 — авто, не больше 4):");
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
                && self.job_tx.send(Job::CheckProxy).is_err()
            {
                tracing::warn!("канал перевода закрыт — проверка прокси не запущена");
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
            // Подсказка про второй монитор (версия 0.86): сохранённый
            // restore_token мог закрепить только один экран, и тогда выделение
            // на другом мониторе технически невозможно — в кадре нет его
            // пикселей.
            if self.shared.monitors().len() < 2 {
                ui.horizontal_wrapped(|ui| {
                    self.ui_icon(ui, crate::icon::IconKind::Warning, 16.0);
                    ui.label(
                        "Захвачен один монитор: чтобы переводить текст со второго экрана, \
                         нажмите «Сменить монитор / окно…» и выделите в диалоге портала \
                         оба монитора (для этого в запросе включён multiple).",
                    );
                });
            }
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

        theme::group_box(ui, "Горячие клавиши (системные)", |ui| {
            ui.label(
                "Приоритет — «Перевод области по запросу»: разовое выделение с лёгким \
                 затемнением, сразу перевод и отдельное окно результата. Комбинации \
                 работают глобально, даже когда окно MST скрыто в трее:",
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
                         в настройки клавиатуры KDE, XFCE, Hyprland или Sway",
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
                    "Зарегистрировать все пять сочетаний в GNOME (gsettings) и обновить \
                     путь Exec на текущий бинарник MST",
                )
                .clicked()
                {
                    match hotkeys::install_gnome_shortcuts(&cfg.hotkeys) {
                        Ok(paths) => self.shared.set_status(format!(
                            "Горячие клавиши MST установлены в GNOME ({} действий)",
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
                    "Открыть системный диалог назначения сочетаний XDG Global Shortcuts \
                     (Wayland / GNOME / KDE)",
                )
                .clicked()
                {
                    self.shared.request_configure_shortcuts();
                    self.shared.set_status(
                        "Открытие диалога настройки сочетаний XDG Global Shortcuts…",
                    );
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
                "GNOME — кнопка «Установить в систему»; Wayland/KDE — диалог портала. \
                 Для XFCE, Hyprland и Sway скопируйте команду и вставьте её в настройках \
                 клавиатуры. Команда всегда указывает на текущий бинарник MST_0.86.1; \
                 после обновления версии путь в системных шорткатах обновляется \
                 автоматически, а назначенная клавиша сохраняется.",
            );
            ui.label("• Esc или правая кнопка мыши — отмена выделения области.");

            // Диагностика системного шортката (версия 0.86): какая именно
            // команда прописана в gsettings для `mst-snip` и существует ли
            // этот файл на диске. Если путь устарел, шорткат молча не
            // срабатывает — отсюда и «не работает из фона».
            theme::separator(ui);
            ui.label("Диагностика системного вызова:");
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
                                    "• файл не найден: {path} — нажмите «Установить в систему», \
                                     чтобы прописать текущий бинарник"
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
            ui.horizontal_wrapped(|ui| {
                if theme::tooltip(
                    theme::button(ui, "Проверить IPC-вызов"),
                    "Отправить команду snip-translate через сокет mst.sock — ровно так, \
                     как это делает системный шорткат: должно открыться выделение области",
                )
                .clicked()
                {
                    let delivered = crate::ipc::send_command(crate::shared::Command::SnipTranslate);
                    self.shared.set_status(if delivered {
                        "IPC: команда snip-translate доставлена — открывается выделение области"
                    } else {
                        "IPC: сокет mst.sock не отвечает — системный шорткат не разбудит MST"
                    });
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
            });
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

    /// Сохранить комбинацию одного системного действия.
    fn set_hotkey(&self, action: ShortcutAction, value: String) {
        self.save_hotkeys(|c| match action {
            ShortcutAction::SnipTranslate => c.snip_translate = value,
            ShortcutAction::TranslateNow => c.translate_now = value,
            ShortcutAction::ToggleWindow => c.show_hide = value,
            ShortcutAction::Overlay => c.overlay = value,
            ShortcutAction::Pause => c.pause = value,
        });
    }
}
