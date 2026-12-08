//! Minimal CLI: action flags are forwarded to a running instance via IPC.

use crate::shared::Command;

/// Разобрать командный флаг из произвольного набора аргументов.
///
/// Отдельная функция (а не чтение `std::env::args`) делает разбор флагов
/// тестируемым: холодный запуск `./MST_0.86.1 --snip-translate` должен сразу
/// открывать режим разового выделения области (версия 0.86).
pub fn parse_command_from<I, S>(args: I) -> Option<Command>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for arg in args {
        match arg.as_ref() {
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

/// Parse the action flag from `argv`, if any.
pub fn parse_command() -> Option<Command> {
    parse_command_from(std::env::args().skip(1))
}

/// Whether `--install-autostart` was requested.
pub fn wants_autostart() -> bool {
    std::env::args().any(|a| a == "--install-autostart")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_flag_is_parsed() {
        assert_eq!(parse_command_from(["--toggle"]), Some(Command::ShowHide));
        assert_eq!(parse_command_from(["-t"]), Some(Command::ShowHide));
        assert_eq!(
            parse_command_from(["--select-area"]),
            Some(Command::SelectArea)
        );
        assert_eq!(
            parse_command_from(["--translate-now"]),
            Some(Command::TranslateNow)
        );
        assert_eq!(
            parse_command_from(["--translate-once"]),
            Some(Command::TranslateNow)
        );
        assert_eq!(
            parse_command_from(["--snip-translate"]),
            Some(Command::SnipTranslate)
        );
        assert_eq!(
            parse_command_from(["--overlay"]),
            Some(Command::ToggleOverlay)
        );
        assert_eq!(parse_command_from(["--pause"]), Some(Command::PauseResume));
        assert_eq!(parse_command_from(["--quit"]), Some(Command::Quit));
        assert_eq!(parse_command_from::<_, &str>([]), None);
        assert_eq!(parse_command_from(["--unknown", "--flag"]), None);
    }

    /// Холодный запуск по системному шорткату: `MST_0.86.1 --snip-translate`
    /// без запущенного экземпляра сразу включает разовое выделение области.
    #[test]
    fn cold_start_snip_translate_flag_is_recognised() {
        let args = ["/home/mine/coding/MST/MST_0.86.1", "--snip-translate"];
        assert_eq!(parse_command_from(args), Some(Command::SnipTranslate));
    }
}
