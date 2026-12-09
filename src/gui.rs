//! Главное окно MST как отдельный GUI-процесс демона (версия 0.95).
//!
//! Запускается демоном (`--gui`) по команде `show-main`, `--toggle` или
//! обычному `./MST_0.95`. Собственных моделей OCR и воркеров перевода у окна
//! нет: задачи уходят демону по `mst.sock`, состояние приходит из
//! `$XDG_RUNTIME_DIR/mst-state.json`. Поэтому закрытие окна в трей завершает
//! только этот процесс — фоновый демон и значок в трее остаются на месте.

use std::sync::Arc;

use eframe::egui;

use crate::app;
use crate::config::Store;
use crate::daemon_state::{self, ClientRole};
use crate::secrets::Secrets;
use crate::shared::Shared;

/// Флаг CLI: запустить только главное окно (дочерний процесс демона).
pub const MAIN_WINDOW_FLAG: &str = crate::cli::MAIN_WINDOW_FLAG;

/// Открыть главное окно MST (клиент фонового демона).
pub fn run() -> anyhow::Result<()> {
    if !crate::ipc::is_alive() {
        tracing::warn!("демон MST не отвечает по mst.sock — окно работает в режиме ожидания");
    }

    let store = Arc::new(Store::load());
    let cfg = store.snapshot();
    tracing::info!(
        version = app::VERSION_LABEL,
        config = %store.path().display(),
        "starting mst main window"
    );

    let shared = Shared::new();
    shared.lock().always_on_top = cfg.ui.always_on_top;
    // Состояние демона: перевод, распознанный текст, история, статусы.
    daemon_state::spawn_client(shared.clone(), ClientRole::MainWindow);

    let secrets = Arc::new(Secrets::load());
    // Ручной переводчик: задача уходит демону по IPC (результат — в состоянии).
    let job_tx = crate::translate::worker::spawn_client_bridge(shared.clone());

    let window_level = if cfg.ui.always_on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("MST")
        .with_app_id(crate::icon::APP_ID)
        .with_inner_size([app::WINDOW_SIZE.0, app::WINDOW_SIZE.1])
        .with_min_inner_size([app::MIN_WINDOW_SIZE.0, app::MIN_WINDOW_SIZE.1])
        .with_resizable(true)
        .with_transparent(true)
        .with_decorations(false)
        .with_window_level(window_level)
        .with_icon(crate::icon::shared());
    if let Some((x, y)) = cfg.ui.window_pos {
        viewport = viewport.with_position(egui::pos2(x, y));
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "MST",
        options,
        Box::new({
            let shared = shared.clone();
            let store = store.clone();
            let job_tx = job_tx.clone();
            let secrets = secrets.clone();
            move |cc| {
                Ok(Box::new(app::TranslatorApp::new(
                    cc,
                    shared.clone(),
                    store.clone(),
                    job_tx.clone(),
                    secrets.clone(),
                )))
            }
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))?;

    tracing::info!("окно MST закрыто — фоновый демон продолжает работу");
    Ok(())
}
