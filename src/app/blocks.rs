//! Сворачиваемые и растягиваемые блоки главного окна MST 0.91.
//!
//! Каждый внутренний блок — «Ручной ввод», «Перевод», «Распознанный текст
//! (OCR)» и «История» — можно свернуть компактной кнопкой `[-]` / `[+]` в
//! заголовке и растянуть мышью за разделитель (сплиттер) под блоком.
//! Видимость и высоты сохраняются в `~/.config/mst/config.json`
//! (`ui.show_*`, `ui.*_height`), а при увеличении самого окна активные блоки
//! пропорционально заполняют свободную высоту.

use eframe::egui;

use crate::config::Config;
use crate::theme;

use super::*;

/// Минимальная высота поля блока (точки).
pub const MIN_BLOCK_HEIGHT: f32 = 48.0;
/// Максимальная высота поля блока (точки) — с запасом больше любого монитора.
pub const MAX_BLOCK_HEIGHT: f32 = 900.0;
/// Начальная оценка несгибаемой части окна (кнопка снимка области, заголовки
/// блоков, разделители). Уточняется по фактической раскладке каждого кадра.
pub const INITIAL_OVERHEAD: f32 = 200.0;

/// Экранные высоты полей блоков главного окна.
#[derive(Clone, Copy, Debug)]
pub struct BlockHeights {
    pub manual_input: f32,
    pub translation: f32,
    pub ocr_text: f32,
    pub history: f32,
}

impl BlockHeights {
    /// Высоты из конфигурации (приведённые к допустимому диапазону).
    pub fn from_cfg(cfg: &Config) -> Self {
        let clamp = |value: f32| {
            if value.is_finite() {
                value.clamp(MIN_BLOCK_HEIGHT, MAX_BLOCK_HEIGHT)
            } else {
                MIN_BLOCK_HEIGHT
            }
        };
        Self {
            manual_input: clamp(cfg.ui.manual_input_height),
            translation: clamp(cfg.ui.translation_height),
            ocr_text: clamp(cfg.ui.ocr_text_height),
            history: clamp(cfg.ui.history_height),
        }
    }

    /// Суммарная высота полей видимых (раскрытых) блоков.
    pub fn total_visible(&self, cfg: &Config) -> f32 {
        let mut total = 0.0;
        if cfg.ui.show_manual_input {
            total += self.manual_input;
        }
        if cfg.ui.show_translation {
            total += self.translation;
        }
        if cfg.ui.show_ocr_text {
            total += self.ocr_text;
        }
        if cfg.ui.show_history {
            total += self.history;
        }
        total
    }
}

/// Коэффициент пропорционального заполнения окна.
///
/// Во сколько раз нужно растянуть поля блоков, чтобы они заняли всю свободную
/// высоту окна (`available`). Никогда не сжимает блоки: минимум — `1.0`,
/// максимум — `4.0` (чтобы одна строка текста не растянулась на весь экран).
pub fn fill_scale(available: f32, cfg: &Config, heights: &BlockHeights) -> f32 {
    let total = heights.total_visible(cfg);
    if total <= 0.0 || !available.is_finite() {
        return 1.0;
    }
    (available / total).clamp(1.0, 4.0)
}

/// Результат отрисовки одного блока.
#[derive(Clone, Copy, Debug, Default)]
pub struct BlockOutcome {
    /// Блок свёрнут/развёрнут — видимость нужно сохранить.
    pub toggled: bool,
    /// Пользователь отпустил разделитель — высоту нужно сохранить.
    pub resized: bool,
}

/// Отрисовать блок: заголовок с `[-]`/`[+]`, поле высотой `height * scale` и
/// (если блок раскрыт) интерактивный разделитель под ним.
pub fn block(
    ui: &mut egui::Ui,
    title: &str,
    visible: &mut bool,
    height: &mut f32,
    scale: f32,
    splitter_id: &str,
    body: impl FnOnce(&mut egui::Ui, f32),
) -> BlockOutcome {
    let mut outcome = BlockOutcome::default();
    let effective = (*height * scale).clamp(MIN_BLOCK_HEIGHT, MAX_BLOCK_HEIGHT * 4.0);
    if theme::collapsible_group_box(ui, title, visible, |ui| body(ui, effective)) {
        outcome.toggled = true;
    }
    if *visible {
        let split = theme::vertical_splitter(
            ui,
            splitter_id,
            height,
            MIN_BLOCK_HEIGHT,
            MAX_BLOCK_HEIGHT,
            scale,
        );
        outcome.resized = split.released;
    }
    outcome
}

impl TranslatorApp {
    /// Нарисовать внутренние блоки главного окна (0.91).
    ///
    /// Порядок: «Ручной ввод» → «Перевод» → «Распознанный текст (OCR)» →
    /// «История». Каждый блок сворачивается кнопкой `[-]`/`[+]` и растягивается
    /// разделителем под ним.
    pub(super) fn draw_blocks(
        &mut self,
        ui: &mut egui::Ui,
        cfg: &Config,
        heights: &mut BlockHeights,
        scale: f32,
    ) {
        let mut manual_open = cfg.ui.show_manual_input;
        let outcome = block(
            ui,
            "Ручной ввод",
            &mut manual_open,
            &mut heights.manual_input,
            scale,
            "mst-split-manual",
            |ui, height| self.draw_manual_input(ui, cfg, height),
        );
        if outcome.toggled {
            self.save_ui(|c| c.show_manual_input = manual_open);
        }
        if outcome.resized {
            let value = heights.manual_input;
            self.save_ui(|c| c.manual_input_height = value);
        }
        ui.add_space(2.0);

        let mut translation_open = cfg.ui.show_translation;
        let outcome = block(
            ui,
            "Перевод",
            &mut translation_open,
            &mut heights.translation,
            scale,
            "mst-split-translation",
            |ui, height| self.draw_translation_output(ui, cfg, height),
        );
        if outcome.toggled {
            self.save_ui(|c| c.show_translation = translation_open);
        }
        if outcome.resized {
            let value = heights.translation;
            self.save_ui(|c| c.translation_height = value);
        }
        ui.add_space(2.0);

        let mut ocr_open = cfg.ui.show_ocr_text;
        let outcome = block(
            ui,
            "Распознанный текст (OCR)",
            &mut ocr_open,
            &mut heights.ocr_text,
            scale,
            "mst-split-ocr",
            |ui, height| self.draw_ocr_text(ui, height),
        );
        if outcome.toggled {
            self.save_ui(|c| c.show_ocr_text = ocr_open);
        }
        if outcome.resized {
            let value = heights.ocr_text;
            self.save_ui(|c| c.ocr_text_height = value);
        }
        ui.add_space(2.0);

        let mut history_open = cfg.ui.show_history;
        let outcome = block(
            ui,
            "История",
            &mut history_open,
            &mut heights.history,
            scale,
            "mst-split-history",
            |ui, height| self.draw_history_panel(ui, height),
        );
        if outcome.toggled {
            self.save_ui(|c| c.show_history = history_open);
        }
        if outcome.resized {
            let value = heights.history;
            self.save_ui(|c| c.history_height = value);
        }
    }
}
