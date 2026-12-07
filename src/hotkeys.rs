//! Global shortcuts via the XDG desktop portal (`ashpd::global_shortcuts`).

use anyhow::{Context, Result};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;

use crate::shared::{Command, Shared};

/// Spawn the global-shortcut listener on a dedicated thread.
pub fn spawn(shared: Shared) {
    std::thread::Builder::new()
        .name("hotkeys".to_owned())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::warn!("hotkeys runtime: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                if let Err(e) = run(shared).await {
                    tracing::warn!("global shortcuts недоступны: {e:#}");
                }
                std::future::pending::<()>().await;
            });
        })
        .ok();
}

async fn run(shared: Shared) -> Result<()> {
    let proxy = GlobalShortcuts::new().await.context("GlobalShortcuts")?;
    let session = proxy
        .create_session(Default::default())
        .await
        .context("create_session")?;
    let shortcuts = [
        NewShortcut::new("show_hide", "Показать/скрыть окно"),
        NewShortcut::new("select_area", "Выбрать область"),
        NewShortcut::new("translate_now", "Перевести сейчас"),
        NewShortcut::new("snip_translate", "Перевести область по запросу"),
    ];
    proxy
        .bind_shortcuts(&session, &shortcuts, None, Default::default())
        .await
        .context("bind_shortcuts")?
        .response()
        .context("bind response")?;
    tracing::info!("global shortcuts bound");

    let mut stream = proxy
        .receive_activated()
        .await
        .context("receive_activated")?;
    while let Some(activated) = stream.next().await {
        let cmd = match activated.shortcut_id() {
            "show_hide" => Command::ShowHide,
            "select_area" => Command::SelectArea,
            "translate_now" => Command::TranslateNow,
            "snip_translate" => Command::SnipTranslate,
            other => {
                tracing::debug!(shortcut = other, "ignored shortcut");
                continue;
            }
        };
        tracing::info!(shortcut = activated.shortcut_id(), "global shortcut");
        shared.push_command(cmd);
    }
    Ok(())
}
