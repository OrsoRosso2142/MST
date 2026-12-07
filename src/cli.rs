//! Minimal CLI: action flags are forwarded to a running instance via IPC.

use crate::shared::Command;

/// Parse the action flag from `argv`, if any.
pub fn parse_command() -> Option<Command> {
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--toggle" | "-t" => return Some(Command::ShowHide),
            "--select-area" => return Some(Command::SelectArea),
            "--translate-once" | "--translate-now" => return Some(Command::TranslateNow),
            // Одноразовый перевод произвольной области экрана (версия 0.83):
            // этот флаг удобно повесить на системную горячую клавишу
            // GNOME / KDE / Wayland.
            "--snip-translate" => return Some(Command::SnipTranslate),
            "--overlay" => return Some(Command::ToggleOverlay),
            "--pause" => return Some(Command::PauseResume),
            "--quit" => return Some(Command::Quit),
            _ => {}
        }
    }
    None
}

/// Whether `--install-autostart` was requested.
pub fn wants_autostart() -> bool {
    std::env::args().any(|a| a == "--install-autostart")
}
