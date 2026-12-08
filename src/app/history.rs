//! Сворачиваемый блок «История» главного окна MST 0.91.

use eframe::egui;

use crate::theme;

use super::*;

impl TranslatorApp {
    /// История переводов с поиском (блок главного окна, отдельного окна нет).
    ///
    /// `height` — высота списка истории (тянется разделителем блока).
    pub(super) fn draw_history_panel(&mut self, ui: &mut egui::Ui, height: f32) {
        let history = self.shared.lock().history.clone();
        ui.horizontal(|ui| {
            ui.label("Поиск:");
            theme::text_edit(ui, &mut self.history_query, 220.0, false, "поиск");
        });
        // Точная высота поля (тянется разделителем блока).
        let query = self.history_query.to_lowercase();
        let visible: Vec<crate::shared::HistoryEntry> = history
            .into_iter()
            .filter(|h| {
                query.is_empty()
                    || h.source.to_lowercase().contains(&query)
                    || h.translation.to_lowercase().contains(&query)
            })
            .collect();
        super::manual::field(
            ui,
            "mst-history-scroll",
            height.max(super::blocks::MIN_BLOCK_HEIGHT),
            |ui| {
                if visible.is_empty() {
                    ui.label("Пока пусто.");
                    return;
                }
                for h in &visible {
                    let tag = if h.cached { " (кэш)" } else { "" };
                    ui.label(format!(
                        "{} -> {}{tag} [{}]",
                        h.source.replace('\n', " "),
                        h.translation.replace('\n', " "),
                        h.engine
                    ));
                }
            },
        );
    }
}
