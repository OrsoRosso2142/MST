//! System tray (StatusNotifierItem / AppIndicator) via `ksni`.

use ksni::menu::{MenuItem, StandardItem};
use ksni::Tray;

use crate::shared::{Command, Shared};

struct TrayHandler {
    shared: Shared,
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

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, cmd: Command| -> MenuItem<TrayHandler> {
            StandardItem {
                label: label.to_string(),
                activate: Box::new(move |this: &mut TrayHandler| {
                    this.shared.push_command(cmd);
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            item("Показать/Скрыть окно", Command::ShowHide),
            item("Выбрать область", Command::SelectArea),
            item("Перевести сейчас", Command::TranslateNow),
            item("Режим наложения", Command::ToggleOverlay),
            item("Пауза/Старт", Command::PauseResume),
            MenuItem::Separator,
            item("Выход", Command::Quit),
        ]
    }
}

/// Spawn the tray service on a dedicated thread (best-effort).
pub fn spawn(shared: Shared) {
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
                match (TrayHandler { shared }).spawn().await {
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
