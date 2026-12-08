//! Системные горячие клавиши MST (KDE Plasma).
//!
//! MST 0.91 поддерживает только KDE Plasma (Wayland / X11). Системные
//! сочетания назначаются двумя способами:
//! * **XDG GlobalShortcuts Portal** (`ashpd::desktop::global_shortcuts`) —
//!   нативно поддерживается в KDE Plasma 6 Wayland: сочетания назначаются
//!   системным диалогом портала, команды доходят до MST, даже когда окно
//!   скрыто в трее;
//! * **Параметры системы → Клавиатура → Сочетания клавиш** — пользователь
//!   вставляет готовую команду `/полный/путь/к/MST_0.91 --snip-translate`
//!   (или `--toggle`), скопированную кнопкой «Скопировать команду» на вкладке
//!   «Настройки → Горячие клавиши».
//!
//! Команда запуска всегда указывает на текущий бинарник (`current_exe()`),
//! поэтому после обновления на `MST_0.91` в системных настройках достаточно
//! заново скопировать команду — путь в ней уже актуальный.

use anyhow::{Context, Result};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;

use crate::config::HotkeysConfig;
use crate::shared::{Command, Shared};

/// Абсолютный канонический путь к текущему бинарнику MST.
///
/// `current_exe()` может вернуть путь через символическую ссылку или с
/// относительными компонентами. KDE запускает команду системного сочетания из
/// собственного окружения, где относительный `./MST_0.91` не существует,
/// поэтому в настройки клавиатуры обязан попадать именно канонический
/// абсолютный путь (`/home/mine/coding/MST/MST_0.91 --snip-translate`).
pub fn current_exe_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// Абсолютный путь к текущему бинарнику в виде строки (или `MST_0.91`).
fn current_exe_string() -> String {
    current_exe_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "MST_0.91".to_string())
}

/// Действия, для которых MST регистрирует системные сочетания.
///
/// В версии 0.91 остались только две операции: снимок области экрана
/// (Spectacle → RapidOCR → перевод) и показ/скрытие окна.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShortcutAction {
    SnipTranslate,
    ToggleWindow,
}

impl ShortcutAction {
    /// Все действия в порядке приоритета (перевод области — первым).
    pub const ALL: [ShortcutAction; 2] = [
        ShortcutAction::SnipTranslate,
        ShortcutAction::ToggleWindow,
    ];

    /// Имя действия для пользователя.
    pub fn label(self) -> &'static str {
        match self {
            Self::SnipTranslate => "Перевести область экрана (разовый)",
            Self::ToggleWindow => "Показать/скрыть окно",
        }
    }

    /// Название сочетания в системном диалоге XDG GlobalShortcuts Portal.
    pub fn portal_name(self) -> &'static str {
        match self {
            Self::SnipTranslate => "MST: Перевести область экрана",
            Self::ToggleWindow => "MST: Показать/скрыть окно",
        }
    }

    /// CLI-флаг команды.
    pub fn cli_flag(self) -> &'static str {
        match self {
            Self::SnipTranslate => "snip-translate",
            Self::ToggleWindow => "toggle",
        }
    }

    /// Назначенная пользователем комбинация из конфига.
    pub fn binding(self, cfg: &HotkeysConfig) -> &str {
        match self {
            Self::SnipTranslate => &cfg.snip_translate,
            Self::ToggleWindow => &cfg.show_hide,
        }
    }

    /// Команда запуска бинарника `exe` с нужным флагом.
    pub fn command(self, exe: &str) -> String {
        format!("\"{exe}\" --{}", self.cli_flag())
    }

    /// Команда для текущего исполняемого файла (или `MST_0.91`, если путь
    /// недоступен — например, в очень ограниченной песочнице).
    pub fn current_command(self) -> String {
        self.command(&current_exe_string())
    }

    /// Команда IPC/портала для этого действия.
    pub fn portal_command(self) -> Command {
        match self {
            Self::SnipTranslate => Command::SnipTranslate,
            Self::ToggleWindow => Command::ShowHide,
        }
    }
}

/// Скомпилировать портальные шорткаты (ID совпадают с `Activated`).
fn portal_shortcuts() -> [NewShortcut; 2] {
    [
        NewShortcut::new("snip_translate", ShortcutAction::SnipTranslate.portal_name()),
        NewShortcut::new("show_hide", ShortcutAction::ToggleWindow.portal_name()),
    ]
}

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
    let shortcuts = portal_shortcuts();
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
    loop {
        tokio::select! {
            activated = stream.next() => {
                let Some(activated) = activated else { break };
                let action = match activated.shortcut_id() {
                    "snip_translate" => ShortcutAction::SnipTranslate,
                    "show_hide" => ShortcutAction::ToggleWindow,
                    other => {
                        tracing::debug!(shortcut = other, "ignored shortcut");
                        continue;
                    }
                };
                tracing::info!(shortcut = action.cli_flag(), "global shortcut");
                shared.push_command(action.portal_command());
            }
            _ = shared.wait_configure_shortcuts() => {
                if let Err(e) = proxy
                    .configure_shortcuts(&session, None, Default::default())
                    .await
                {
                    tracing::warn!("не удалось открыть настройку шорткатов портала: {e:#}");
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// У каждого действия свой CLI-флаг и своё имя в диалоге портала.
    #[test]
    fn actions_have_unique_flags_and_portal_names() {
        let cmds: Vec<String> = ShortcutAction::ALL
            .iter()
            .map(|a| a.command("/opt/MST/MST_0.91"))
            .collect();
        assert!(cmds.iter().all(|c| c.contains("--")));
        assert!(cmds.iter().any(|c| c.ends_with("--snip-translate")));
        assert!(cmds.iter().any(|c| c.ends_with("--toggle")));

        let mut names: Vec<&str> = ShortcutAction::ALL.iter().map(|a| a.portal_name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ShortcutAction::ALL.len());
        assert!(names.iter().all(|name| name.starts_with("MST:")));

        let mut flags: Vec<&str> = ShortcutAction::ALL.iter().map(|a| a.cli_flag()).collect();
        flags.sort_unstable();
        flags.dedup();
        assert_eq!(flags.len(), ShortcutAction::ALL.len());
    }

    /// Портальные сочетания отправляют в UI те же команды, что и трей.
    #[test]
    fn portal_commands_match_the_shared_commands() {
        assert_eq!(
            ShortcutAction::SnipTranslate.portal_command(),
            Command::SnipTranslate
        );
        assert_eq!(
            ShortcutAction::ToggleWindow.portal_command(),
            Command::ShowHide
        );
        // Портальные шорткаты собираются по одному на действие.
        assert_eq!(portal_shortcuts().len(), ShortcutAction::ALL.len());
    }

    /// Команда системного шортката содержит **абсолютный канонический** путь
    /// к бинарнику: KDE запускает её из своего окружения, где относительный
    /// `./MST_0.91` не существует.
    #[test]
    fn shortcut_command_uses_the_canonical_absolute_path() {
        let exe = current_exe_path().expect("путь к тестовому бинарнику");
        assert!(exe.is_absolute(), "путь {} не абсолютный", exe.display());
        let command = ShortcutAction::SnipTranslate.current_command();
        assert_eq!(
            command,
            format!("\"{}\" --snip-translate", exe.display()),
            "команда должна указывать на текущий бинарник"
        );
        assert!(!command.contains("./"), "относительных путей быть не должно");
    }

    /// Комбинация из конфига читается для каждого действия (подписи в UI).
    #[test]
    fn bindings_are_taken_from_the_config() {
        let cfg = HotkeysConfig::default();
        assert_eq!(
            ShortcutAction::SnipTranslate.binding(&cfg),
            cfg.snip_translate
        );
        assert_eq!(ShortcutAction::ToggleWindow.binding(&cfg), cfg.show_hide);
    }
}
