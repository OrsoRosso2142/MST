//! Минимальный CLI: сервисные флаги демона и команды запущенному демону.
//!
//! Версия 0.95: обычный запуск `./MST_0.95` означает «демон по умолчанию» —
//! фоновый демон поднимается (если ещё не запущен) и открывает главное окно, а
//! при уже работающем демоне команда `show-main` просто показывает окно.

use crate::shared::Command;

/// Флаг «запустить только фоновый демон» (используется systemd --user).
pub const DAEMON_FLAG: &str = "--daemon";
/// Флаг «открыть только главное окно» (дочерний процесс демона).
pub const MAIN_WINDOW_FLAG: &str = "--gui";
/// Флаг «открыть только окно результата перевода».
pub const RESULT_POPUP_FLAG: &str = "--result-popup";

/// Разобрать командный флаг из произвольного набора аргументов.
///
/// Отдельная функция (а не чтение `std::env::args`) делает разбор флагов
/// тестируемым: `./MST_0.95 --snip-translate` снимает область через Spectacle и
/// переводит её, `--toggle` показывает главное окно.
pub fn parse_command_from<I, S>(args: I) -> Option<Command>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for arg in args {
        match arg.as_ref() {
            "--toggle" | "-t" => return Some(Command::ShowHide),
            "--show" | "--show-main" => return Some(Command::ShowMain),
            // Разовый перевод области экрана через Spectacle (или портал):
            // этот флаг удобно повесить на системную горячую клавишу.
            "--snip-translate" | "--translate-region" => return Some(Command::SnipTranslate),
            // Окно результата: показать/скрыть без передачи текста (0.95.3).
            "--toggle-result-window" => return Some(Command::ToggleResultWindow),
            // Режим «Двигать HUD»: сквозной клик вкл/выкл (0.95.3). Удобно
            // повесить на системное сочетание KDE.
            "--hud-move" => return Some(Command::HudMove),
            "--quit" => return Some(Command::Quit),
            _ => {}
        }
    }
    None
}

/// Parse the action flag from `argv`, if any.
pub fn parse_command() -> Option<Command> {
    parse_command_from(std::env::args().skip(1))
}

/// Есть ли флаг `flag` среди аргументов (тестируемая часть).
pub fn has_flag_in<I, S>(args: I, flag: &str) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|arg| arg.as_ref() == flag)
}

/// Флаг `flag` в аргументах процесса.
fn has_flag(flag: &str) -> bool {
    has_flag_in(std::env::args().skip(1), flag)
}

/// `--daemon`: запустить только фоновый демон (без главного окна).
pub fn wants_daemon() -> bool {
    has_flag(DAEMON_FLAG) || has_flag("--background-daemon")
}

/// `--gui`: запустить только главное окно (дочерний процесс демона).
pub fn wants_main_window() -> bool {
    has_flag(MAIN_WINDOW_FLAG)
}

/// `--result-popup`: открыть только окно результата перевода.
pub fn wants_result_popup() -> bool {
    has_flag(RESULT_POPUP_FLAG)
}

/// Whether `--install-autostart` was requested.
pub fn wants_autostart() -> bool {
    has_flag("--install-autostart")
}

/// Whether `--uninstall-autostart` was requested.
pub fn wants_uninstall_autostart() -> bool {
    has_flag("--uninstall-autostart")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_flag_is_parsed() {
        assert_eq!(parse_command_from(["--toggle"]), Some(Command::ShowHide));
        assert_eq!(parse_command_from(["-t"]), Some(Command::ShowHide));
        assert_eq!(parse_command_from(["--show-main"]), Some(Command::ShowMain));
        assert_eq!(parse_command_from(["--show"]), Some(Command::ShowMain));
        assert_eq!(
            parse_command_from(["--snip-translate"]),
            Some(Command::SnipTranslate)
        );
        assert_eq!(
            parse_command_from(["--translate-region"]),
            Some(Command::SnipTranslate)
        );
        assert_eq!(parse_command_from(["--quit"]), Some(Command::Quit));
        assert_eq!(parse_command_from::<_, &str>([]), None);
        assert_eq!(parse_command_from(["--unknown", "--flag"]), None);
    }

    /// Холодный запуск по системному шорткату: `MST_0.95 --snip-translate`
    /// без запущенного демона поднимает его и переводит область.
    #[test]
    fn cold_start_snip_translate_flag_is_recognised() {
        let args = ["/home/mine/coding/MST/MST_0.95", "--snip-translate"];
        assert_eq!(parse_command_from(args), Some(Command::SnipTranslate));
    }

    /// Сервисные флаги демона и самостоятельных окон (версия 0.95).
    #[test]
    fn service_flags_are_recognised() {
        assert!(has_flag_in([DAEMON_FLAG], DAEMON_FLAG));
        assert!(has_flag_in(["/path/MST_0.95", DAEMON_FLAG], DAEMON_FLAG));
        assert!(!has_flag_in(["/path/MST_0.95"], DAEMON_FLAG));
        assert_eq!(DAEMON_FLAG, "--daemon");
        assert_eq!(MAIN_WINDOW_FLAG, "--gui");
        assert_eq!(RESULT_POPUP_FLAG, "--result-popup");
        // Сервисные флаги не превращаются в команды IPC.
        assert_eq!(parse_command_from([DAEMON_FLAG]), None);
        assert_eq!(parse_command_from([RESULT_POPUP_FLAG]), None);
        assert_eq!(parse_command_from([MAIN_WINDOW_FLAG]), None);
    }

    /// Флаги 0.95.3 — это команды демону (окно результата и «Двигать HUD»),
    /// а не сервисные режимы запуска процесса.
    #[test]
    fn result_window_flags_are_ipc_commands() {
        assert_eq!(
            parse_command_from(["--toggle-result-window"]),
            Some(Command::ToggleResultWindow)
        );
        assert_eq!(
            parse_command_from(["--hud-move"]),
            Some(Command::HudMove)
        );
        assert_eq!(
            parse_command_from(["/home/mine/coding/MST/MST_0.95.3", "--hud-move"]),
            Some(Command::HudMove)
        );
        // Ни один из них не запускает отдельный режим процесса.
        assert!(!has_flag_in(["--toggle-result-window"], DAEMON_FLAG));
        assert!(!has_flag_in(["--toggle-result-window"], MAIN_WINDOW_FLAG));
        assert!(!has_flag_in(["--toggle-result-window"], RESULT_POPUP_FLAG));
        assert!(!has_flag_in(["--hud-move"], RESULT_POPUP_FLAG));
    }
}
