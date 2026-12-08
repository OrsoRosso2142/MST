//! Сворачиваемый блок «История» главного окна MST 0.9.

use eframe::egui;

use crate::theme;

use super::*;

impl TranslatorApp {
    /// История переводов с поиском (включается в меню «Настройки → История
    /// переводов» и живёт в главном окне, отдельного окна нет).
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
                    let height = ui.available_height().clamp(60.0, 160.0);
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
