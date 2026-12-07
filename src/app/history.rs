//! Блоки OCR/перевода и панель истории переводов.

use eframe::egui;

use crate::config::{self, Config};
use crate::theme;
use crate::translate::worker::Job;
use crate::translate::EngineKind;

use super::*;

impl TranslatorApp {
    /// Распознанный текст в белом «вдавленном» поле.
    pub(super) fn draw_ocr_panel(&mut self, ui: &mut egui::Ui) {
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
    pub(super) fn draw_translation_panel(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let (translation, engine_name, status, error) = {
            let s = self.shared.lock();
            (
                s.translation.clone(),
                s.translation_engine.clone(),
                s.translation_status.clone(),
                s.translation_error.clone(),
            )
        };
        let translating = self.shared.translating();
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
                    && self.job_tx.send(Job::Check).is_err()
                {
                    tracing::warn!("канал перевода закрыт — проверка не запущена");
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
    pub(super) fn draw_history_panel(&mut self, ui: &mut egui::Ui) {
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

}
