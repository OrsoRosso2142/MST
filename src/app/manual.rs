//! Встроенный ручной переводчик (как Google Translate, стиль Windows 2000).
//!
//! Живёт прямо в главном окне MST 0.91 двумя сворачиваемыми блоками:
//! «Ручной ввод» (движок, языки с обменом, поле ввода с автопереводом через
//! 1.5 с и мгновенным запуском по `Enter`) и «Перевод» (поле готового
//! перевода и кнопка «Копировать»).
//!
//! Результат приходит из [`crate::translate::worker`] в общие поля
//! [`crate::shared::State::manual_result`] / `manual_status`, поэтому то же
//! поле показывает и перевод области экрана, снятой через Spectacle.

use std::time::{Duration, Instant};

use eframe::egui::{self, vec2};

use crate::config::{self, Config};
use crate::theme;
use crate::translate::EngineKind;
use crate::translate::worker::Job;

use super::*;

/// Задержка автоперевода после последнего нажатия клавиши, мс.
///
/// 1500 мс: во время обычного набора слова промежуточные запросы к бесплатному
/// Google не уходят, а `Enter` переводит мгновенно.
pub const AUTOTRANSLATE_DEBOUNCE_MS: u64 = 1_500;

/// Минимальный интервал между автоматическими запросами, мс.
pub const AUTO_REQUEST_MIN_INTERVAL_MS: u64 = 1_500;

/// Сколько ещё ждать перед следующим автоматическим запросом.
///
/// Учитываются минимальный интервал между автозапросами и пауза (cooldown)
/// после `HTTP 429`. `Duration::ZERO` — можно отправлять прямо сейчас.
pub fn auto_request_wait(
    now: Instant,
    last_auto_request: Option<Instant>,
    cooldown_until: Option<Instant>,
) -> Duration {
    let mut wait = Duration::ZERO;
    if let Some(last) = last_auto_request {
        let interval = Duration::from_millis(AUTO_REQUEST_MIN_INTERVAL_MS);
        let elapsed = now.saturating_duration_since(last);
        if elapsed < interval {
            wait = interval - elapsed;
        }
    }
    if let Some(until) = cooldown_until
        && until > now
    {
        wait = wait.max(until.duration_since(now));
    }
    wait
}

/// Белое «вдавленное» поле с классическим скроллбаром Win2000.
///
/// `height` — точная высота поля (тянется разделителем блока), поэтому блоки
/// главного окна сохраняют заданный размер независимо от остального окна.
pub(super) fn field(ui: &mut egui::Ui, id: &str, height: f32, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height.max(24.0)), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, theme::FIELD_BG);
    theme::bevel(ui.painter(), rect, false);
    let inner = rect.shrink(3.0);
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
        |ui| {
            let _ = theme::scroll_area(ui, id, Some(inner.height()), true, add);
        },
    );
}

impl TranslatorApp {
    /// Блок «Ручной ввод»: движок, языки, поле ввода и кнопки.
    ///
    /// `height` — высота белого поля ввода (тянется разделителем блока).
    pub(super) fn draw_manual_input(&mut self, ui: &mut egui::Ui, cfg: &Config, height: f32) {
        let ctx = ui.ctx().clone();
        // Enter (без Shift) отправляет текст; Shift+Enter — перенос строки.
        let submit_key = ctx.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        let debounce = Duration::from_millis(AUTOTRANSLATE_DEBOUNCE_MS);
        let (translating, last_edit, last_request, last_auto, cooldown) = {
            let s = self.shared.lock();
            (
                s.manual_translating,
                s.manual_last_edit,
                s.manual_last_request.clone(),
                s.manual_last_auto_request,
                s.manual_cooldown_until,
            )
        };
        let mut last_edit = last_edit;
        let mut request = submit_key;
        let mut provider_changed = false;

        // ---- Движок / провайдер ----
        ui.horizontal_wrapped(|ui| {
            ui.label("Движок / провайдер:");
            let engine_opts: Vec<(&str, &str)> =
                EngineKind::ALL.iter().map(|k| (k.id(), k.label())).collect();
            let current = EngineKind::parse(&cfg.translate.engine);
            if let Some(id) =
                theme::combo(ui, "mst-manual-engine", 190.0, current.label(), &engine_opts)
            {
                let id = id.to_string();
                self.save_translate(|c| c.engine = id);
                provider_changed = true;
            }
        });

        // ---- Языки: оригинал, обмен, перевод ----
        let mut source_opts: Vec<(&str, &str)> =
            Vec::with_capacity(config::TRANSLATE_LANGS.len() + 1);
        source_opts.push(("auto", "Авто"));
        source_opts.extend(config::TRANSLATE_LANGS.iter().copied());
        ui.horizontal_wrapped(|ui| {
            ui.label("Язык оригинала:");
            if let Some(code) = theme::combo(
                ui,
                "mst-manual-source",
                112.0,
                theme::label_for(&cfg.translate.source_lang, &source_opts),
                &source_opts,
            ) {
                let code = code.to_string();
                self.save_translate(|c| c.source_lang = code);
            }
            // Обмен языков векторной кнопкой (для «Авто» менять нечего).
            let can_swap = cfg.translate.source_lang != "auto";
            let button = theme::square_button(ui, 22.0, can_swap);
            let pressed = can_swap && button.is_pointer_button_down_on();
            let arrow_rect = if pressed {
                button.rect.shrink(4.0).translate(vec2(1.0, 1.0))
            } else {
                button.rect.shrink(4.0)
            };
            theme::paint_swap_arrows(
                ui.painter(),
                arrow_rect,
                if can_swap {
                    theme::TEXT
                } else {
                    theme::BEVEL_SHADOW
                },
            );
            if theme::tooltip(button, "Поменять языки оригинала и перевода местами").clicked()
                && can_swap
            {
                let source = cfg.translate.source_lang.clone();
                let target = cfg.translate.target_lang.clone();
                self.save_translate(|c| {
                    c.source_lang = target;
                    c.target_lang = source;
                });
            }
            ui.label("Язык перевода:");
            if let Some(code) = theme::combo(
                ui,
                "mst-manual-target",
                112.0,
                theme::label_for(&cfg.translate.target_lang, &config::TRANSLATE_LANGS),
                &config::TRANSLATE_LANGS,
            ) {
                let code = code.to_string();
                self.save_translate(|c| c.target_lang = code);
            }
        });

        // ---- Поле ввода (высота тянется разделителем блока) ----
        let mut text_changed = false;
        field(ui, "mst-manual-input-scroll", height, |ui| {
            let edit = egui::TextEdit::multiline(&mut self.manual_input)
                .frame(egui::Frame::NONE)
                .desired_width(f32::INFINITY)
                .desired_rows(3)
                .hint_text("Введите или вставьте текст (Ctrl+V)…");
            if ui.add(edit).changed() {
                text_changed = true;
            }
        });
        if text_changed {
            let edited_at = Instant::now();
            {
                let mut s = self.shared.lock();
                s.manual_source = self.manual_input.clone();
                s.manual_last_edit = Some(edited_at);
            }
            last_edit = Some(edited_at);
            ctx.request_repaint_after(debounce);
        }
        // Enter: убираем только что вставленный перенос строки.
        if submit_key {
            if self.manual_input.ends_with('\n') {
                self.manual_input.pop();
            }
            let mut s = self.shared.lock();
            s.manual_source = self.manual_input.clone();
            s.manual_last_edit = None;
            drop(s);
            last_edit = None;
        }

        // ---- Кнопки под полем ввода ----
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if theme::tooltip(
                theme::button_enabled(
                    ui,
                    "Перевести",
                    !translating && !self.manual_input.trim().is_empty(),
                ),
                "Перевести введённый текст выбранным движком",
            )
            .clicked()
            {
                request = true;
            }
            if theme::tooltip(
                theme::button(ui, "Очистить"),
                "Очистить поле ввода и результат перевода",
            )
            .clicked()
            {
                self.manual_input.clear();
                let mut s = self.shared.lock();
                s.manual_source.clear();
                s.manual_result = None;
                s.manual_status = "ожидание".to_owned();
                s.manual_error = None;
                s.manual_last_edit = None;
                s.manual_last_request = None;
                drop(s);
                last_edit = None;
            }
            ui.add_space(6.0);
            ui.label("Enter — перевести, Shift+Enter — новая строка");
        });

        // ---- Debounce: автоперевод через 1.5 с после последнего нажатия ----
        let now = Instant::now();
        let trimmed = self.manual_input.trim().to_string();
        let auto_due = matches!(last_edit, Some(t) if now.duration_since(t) >= debounce);
        if let Some(t) = last_edit {
            let elapsed = now.duration_since(t);
            if elapsed < debounce {
                ctx.request_repaint_after(debounce - elapsed);
            }
        }
        let wait = auto_request_wait(now, last_auto, cooldown);
        if auto_due
            && !trimmed.is_empty()
            && last_request.as_deref() != Some(trimmed.as_str())
            && !translating
            && !wait.is_zero()
        {
            ctx.request_repaint_after(wait);
        }
        let need_auto = auto_due
            && !trimmed.is_empty()
            && last_request.as_deref() != Some(trimmed.as_str())
            && !translating
            && wait.is_zero();
        if !trimmed.is_empty() && (request || need_auto) && (!translating || provider_changed) {
            {
                let mut s = self.shared.lock();
                s.manual_source = self.manual_input.clone();
                s.manual_last_request = Some(trimmed.clone());
                s.manual_last_edit = None;
                if need_auto {
                    s.manual_last_auto_request = Some(now);
                }
            }
            self.shared.set_manual_status("перевод…");
            if self.job_tx.send(Job::TranslateText(trimmed)).is_err() {
                self.shared.set_manual_error("канал перевода закрыт");
            }
        }
    }
}

impl TranslatorApp {
    /// Блок «Перевод»: статус, кнопка «Копировать» и поле готового перевода.
    ///
    /// `height` — высота белого поля перевода (тянется разделителем блока).
    pub(super) fn draw_translation_output(
        &mut self,
        ui: &mut egui::Ui,
        cfg: &Config,
        height: f32,
    ) {
        let (result, status, error, translating) = {
            let s = self.shared.lock();
            (
                s.manual_result.clone(),
                s.manual_status.clone(),
                s.manual_error.clone(),
                s.manual_translating,
            )
        };
        // ---- Статус и кнопка «Копировать» ----
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let has_result = result
                    .as_deref()
                    .map(|t| !t.trim().is_empty())
                    .unwrap_or(false);
                if theme::tooltip(
                    theme::button_enabled(ui, "Копировать", has_result),
                    "Скопировать перевод в буфер обмена",
                )
                .clicked()
                    && let Some(text) = &result
                {
                    ui.ctx().copy_text(text.clone());
                }
                if translating {
                    ui.spinner();
                }
                let (text, color) = if let Some(err) = &error {
                    (format!("ошибка: {err}"), theme::ERROR_TEXT)
                } else {
                    (status.clone(), theme::TEXT)
                };
                ui.add(egui::Label::new(egui::RichText::new(text).color(color)).truncate());
            });
        });

        // ---- Поле готового перевода ----
        field(ui, "mst-manual-output-scroll", height, |ui| {
            match result.as_deref().map(str::trim) {
                Some(text) if !text.is_empty() => {
                    ui.label(egui::RichText::new(text).size(cfg.ui.font_size));
                }
                _ if translating => {
                    ui.label("Перевод…");
                }
                _ => {
                    ui.label("Перевод появится здесь.");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Автоперевод ждёт минимальный интервал между запросами.
    #[test]
    fn auto_request_waits_for_the_min_interval() {
        let now = Instant::now();
        let interval = Duration::from_millis(AUTO_REQUEST_MIN_INTERVAL_MS);
        assert_eq!(auto_request_wait(now, None, None), Duration::ZERO);
        let wait = auto_request_wait(now, Some(now), None);
        assert_eq!(wait, interval);
        let half = now - Duration::from_millis(AUTO_REQUEST_MIN_INTERVAL_MS / 2);
        assert!(auto_request_wait(now, Some(half), None) < interval);
        let old = now - Duration::from_millis(AUTO_REQUEST_MIN_INTERVAL_MS * 2);
        assert_eq!(auto_request_wait(now, Some(old), None), Duration::ZERO);
    }

    /// Пауза после `HTTP 429` важнее интервала между запросами.
    #[test]
    fn cooldown_dominates_the_wait() {
        let now = Instant::now();
        let cooldown = now + Duration::from_secs(30);
        assert_eq!(
            auto_request_wait(now, None, Some(cooldown)),
            Duration::from_secs(30)
        );
        let past = now - Duration::from_secs(5);
        assert_eq!(auto_request_wait(now, None, Some(past)), Duration::ZERO);
    }

    /// Задержка автоперевода — 1.5 с (как в README).
    #[test]
    fn autotranslate_debounce_is_one_and_a_half_seconds() {
        assert_eq!(AUTOTRANSLATE_DEBOUNCE_MS, 1_500);
        assert_eq!(AUTO_REQUEST_MIN_INTERVAL_MS, 1_500);
    }
}
