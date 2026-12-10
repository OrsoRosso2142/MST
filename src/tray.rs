//! System tray (StatusNotifierItem / AppIndicator) via `ksni`.
//!
//! Значок MST в трее KDE Plasma: левый клик открывает/показывает главное окно
//! (`show-main`), меню повторяет действия «Перевести область экрана…»,
//! «Открыть MST», «Сквозной клик окна перевода» (игровой HUD) и
//! «Выход». Трей живёт в фоновом демоне и работает, даже если главное окно
//! выгружено.

use std::sync::Arc;

use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use ksni::Tray;

use crate::config::Store;
use crate::shared::{Command, Shared};

struct TrayHandler {
    shared: Shared,
    store: Arc<Store>,
}

impl Tray for TrayHandler {
    fn id(&self) -> String {
        "MST".to_string()
    }

    fn title(&self) -> String {
        "MST".to_string()
    }

    fn icon_name(&self) -> String {
        // Тема hicolor: `~/.local/share/icons/hicolor/48x48/apps/mst.png`
        // устанавливается при старте (`icon::install_desktop_icon`).
        crate::icon::APP_ID.to_string()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // Настоящий значок MST (ARGB32), а не стандартная «белая W на жёлтом
        // фоне» из темы `applications-utilities` (версия 0.63.1).
        vec![crate::icon::tray_icon()]
    }

    /// Левый клик по значку: открыть/показать главное окно (0.95).
    fn activate(&mut self, _x: i32, _y: i32) {
        tracing::info!("трей: клик по значку — открыть окно MST");
        self.shared.push_command(Command::ShowMain);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, cmd: Command| -> MenuItem<TrayHandler> {
            StandardItem {
                label: label.to_string(),
                activate: Box::new(move |this: &mut TrayHandler| {
                    this.shared.push_command(cmd.clone());
                }),
                ..Default::default()
            }
            .into()
        };
        // Сквозной клик игрового HUD переключается прямо из трея:
        // окно результата подхватывает настройку по `mtime` конфига.
        let passthrough = self.store.snapshot().ui.result_window_passthrough;
        let passthrough_item: MenuItem<TrayHandler> = CheckmarkItem {
            label: "Сквозной клик окна перевода".to_string(),
            checked: passthrough,
            activate: Box::new(|this: &mut TrayHandler| {
                let next = !this.store.snapshot().ui.result_window_passthrough;
                match this.store.update(|c| c.ui.result_window_passthrough = next) {
                    Ok(()) => {
                        tracing::info!(passthrough = next, "трей: сквозной клик окна перевода")
                    }
                    Err(e) => tracing::warn!("трей: сквозной клик не сохранён: {e:#}"),
                }
                this.shared.wake_ui();
            }),
            ..Default::default()
        }
        .into();
        let mut items: Vec<MenuItem<TrayHandler>> = vec![
            item("Перевести область экрана…", Command::SnipTranslate),
            item("Открыть MST", Command::ShowMain),
            MenuItem::Separator,
        ];
        // Режим «Двигать HUD»: та же команда `--hud-move`, что
        // и из системного сочетания KDE. Подпись показывает, что произойдёт.
        let passthrough_on = self.store.snapshot().ui.result_window_passthrough;
        items.push(
            StandardItem {
                label: if passthrough_on {
                    "Двигать HUD".to_string()
                } else {
                    "Закрепить HUD".to_string()
                },
                activate: Box::new(|this: &mut TrayHandler| {
                    // Причина смены режима для лога (0.95.4).
                    tracing::info!(reason = "tray", "пункт трея «Двигать HUD / Закрепить HUD»");
                    this.shared.push_command(Command::HudMove);
                }),
                ..Default::default()
            }
            .into(),
        );
        // Сквозной клик тоже переключается из трея.
        items.push(passthrough_item);
        items.push(MenuItem::Separator);
        items.push(item("Выход", Command::Quit));
        items
    }
}

/// Spawn the tray service on a dedicated thread (best-effort).
pub fn spawn(shared: Shared, store: Arc<Store>) {
    std::thread::Builder::new()
        .name("tray".to_owned())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::warn!("tray runtime: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                use ksni::TrayMethods;
                match (TrayHandler { shared, store }).spawn().await {
                    Ok(handle) => {
                        tracing::info!("tray service started");
                        std::mem::forget(handle);
                        std::future::pending::<()>().await;
                    }
                    Err(e) => tracing::warn!("tray недоступен: {e}"),
                }
            });
        })
        .ok();
}

