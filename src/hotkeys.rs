//! Системные горячие клавиши MST.
//!
//! Два независимых механизма:
//! * XDG GlobalShortcuts Portal (`ashpd::desktop::global_shortcuts`) — работает
//!   на Wayland, в GNOME и KDE; сочетания назначаются системным диалогом;
//! * GNOME `gsettings` (`org.gnome.settings-daemon.plugins.media-keys`) —
//!   регистрация пяти действий MST в один клик без открытия диалога портала.
//!
//! Команда запуска всегда указывает на текущий бинарник (`current_exe()`),
//! поэтому после обновления на `MST_0.86.1` путь `command` в уже установленных
//! записях GNOME обновляется автоматически при запуске
//! ([`refresh_gnome_commands`]) — назначенная пользователем клавиша `binding`
//! при этом не сбрасывается.

use anyhow::{Context, Result};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;

use crate::config::HotkeysConfig;
use crate::shared::{Command, Shared};

/// Абсолютный канонический путь к текущему бинарнику MST.
///
/// `current_exe()` может вернуть путь через символическую ссылку или с
/// относительными компонентами. GNOME запускает команду из собственного
/// окружения, где относительный `./MST_0.86.1` не существует, поэтому в
/// `gsettings` обязан попадать именно канонический абсолютный путь
/// (`/home/mine/coding/MST/MST_0.86.1 --snip-translate`) — иначе системный
/// шорткат молча не срабатывает (версия 0.86).
pub fn current_exe_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// Строка команды для текущего бинарника (`"…/MST_0.86.1" --snip-translate`).
pub fn current_exe_command(flag: &str) -> String {
    let exe = current_exe_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "MST_0.86.1".to_string());
    format!("\"{exe}\" --{flag}")
}

/// Пять действий, для которых MST регистрирует системные сочетания.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShortcutAction {
    SnipTranslate,
    TranslateNow,
    ToggleWindow,
    Overlay,
    Pause,
}

impl ShortcutAction {
    /// Все действия в порядке приоритета (разовый перевод — первым).
    pub const ALL: [ShortcutAction; 5] = [
        ShortcutAction::SnipTranslate,
        ShortcutAction::TranslateNow,
        ShortcutAction::ToggleWindow,
        ShortcutAction::Overlay,
        ShortcutAction::Pause,
    ];

    /// Имя действия для пользователя.
    pub fn label(self) -> &'static str {
        match self {
            Self::SnipTranslate => "Перевод области по запросу (разовый)",
            Self::TranslateNow => "Перевести сейчас",
            Self::ToggleWindow => "Показать/скрыть окно",
            Self::Overlay => "Переключить оверлей",
            Self::Pause => "Пауза/Старт",
        }
    }

    /// Имя системного шортката GNOME (`MST: …`).
    pub fn gnome_name(self) -> &'static str {
        match self {
            Self::SnipTranslate => "MST: Перевести область по запросу",
            Self::TranslateNow => "MST: Перевести сейчас",
            Self::ToggleWindow => "MST: Показать/скрыть окно",
            Self::Overlay => "MST: Переключить оверлей",
            Self::Pause => "MST: Пауза/Старт",
        }
    }

    /// Уникальный суффикс пути `custom-keybindings` в gsettings.
    pub fn gnome_key(self) -> &'static str {
        match self {
            Self::SnipTranslate => "mst-snip",
            Self::TranslateNow => "mst-translate",
            Self::ToggleWindow => "mst-toggle",
            Self::Overlay => "mst-overlay",
            Self::Pause => "mst-pause",
        }
    }

    /// Полный путь gsettings-записи (со завершающим `/`).
    pub fn gnome_path(self) -> String {
        format!(
            "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/{}/",
            self.gnome_key()
        )
    }

    /// CLI-флаг команды.
    pub fn cli_flag(self) -> &'static str {
        match self {
            Self::SnipTranslate => "snip-translate",
            Self::TranslateNow => "translate-now",
            Self::ToggleWindow => "toggle",
            Self::Overlay => "overlay",
            Self::Pause => "pause",
        }
    }

    /// Назначенная пользователем комбинация из конфига.
    pub fn binding(self, cfg: &HotkeysConfig) -> &str {
        match self {
            Self::SnipTranslate => &cfg.snip_translate,
            Self::TranslateNow => &cfg.translate_now,
            Self::ToggleWindow => &cfg.show_hide,
            Self::Overlay => &cfg.overlay,
            Self::Pause => &cfg.pause,
        }
    }

    /// Команда запуска текущего бинарника с нужным флагом.
    pub fn command(self, exe: &str) -> String {
        format!("\"{exe}\" --{}", self.cli_flag())
    }

    /// Команда для текущего исполняемого файла (или `MST_0.86.1`, если путь
    /// недоступен — например, в очень ограниченной песочнице).
    pub fn current_command(self) -> String {
        current_exe_command(self.cli_flag())
    }

    /// Команда IPC/портала для этого действия.
    pub fn portal_command(self) -> Command {
        match self {
            Self::SnipTranslate => Command::SnipTranslate,
            Self::TranslateNow => Command::TranslateNow,
            Self::ToggleWindow => Command::ShowHide,
            Self::Overlay => Command::ToggleOverlay,
            Self::Pause => Command::PauseResume,
        }
    }
}

/// Конвертировать комбинацию MST (`Alt+Q`, `Ctrl+Shift+X`) в формат GNOME
/// (`<Alt>q`, `<Control><Shift>x`). Неизвестная/пустая комбинация — `None`.
pub fn to_gnome_accelerator(combo: &str) -> Option<String> {
    let binding = crate::config::parse_hotkey(combo)?;
    let mut out = String::new();
    if binding.ctrl {
        out.push_str("<Control>");
    }
    if binding.alt {
        out.push_str("<Alt>");
    }
    if binding.shift {
        out.push_str("<Shift>");
    }
    out.push_str(&gnome_key_name(&binding.key));
    Some(out)
}

/// Нормализованное имя клавиши для GNOME.
fn gnome_key_name(key: &str) -> String {
    let lower = key.trim().to_ascii_lowercase();
    match lower.as_str() {
        " " | "space" | "spacebar" => "space".to_string(),
        "esc" | "escape" => "Escape".to_string(),
        "enter" | "return" => "Return".to_string(),
        "tab" => "Tab".to_string(),
        "backspace" => "BackSpace".to_string(),
        "delete" => "Delete".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" | "pgup" => "Page_Up".to_string(),
        "pagedown" | "pgdown" => "Page_Down".to_string(),
        _ if key.chars().count() == 1 => lower,
        _ => key.trim().to_string(),
    }
}

/// Разобрать вывод `gsettings get` вида `['/a/', '/b/']` или `@as []`.
pub fn parse_gsettings_paths(output: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in output.chars() {
        match quote {
            Some(q) if ch == q => {
                if !current.is_empty() {
                    paths.push(std::mem::take(&mut current));
                }
                quote = None;
            }
            Some(_) => current.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None => {}
        }
    }
    paths
}

/// Объединить существующие пути с нашими `mst-*` без потери чужих записей.
pub fn merge_custom_keybindings(existing: &[String], mst_paths: &[String]) -> Vec<String> {
    let mut merged: Vec<String> = existing
        .iter()
        .filter(|path| !is_mst_path(path))
        .cloned()
        .collect();
    for path in mst_paths {
        if !merged.iter().any(|p| p == path) {
            merged.push(path.clone());
        }
    }
    merged
}

/// Путь принадлежит MST (`mst-snip/`, `mst-translate/`, …).
pub fn is_mst_path(path: &str) -> bool {
    let path = path.trim();
    path.contains("/mst-")
        && (path.ends_with("/mst-snip/")
            || path.ends_with("/mst-translate/")
            || path.ends_with("/mst-toggle/")
            || path.ends_with("/mst-overlay/")
            || path.ends_with("/mst-pause/"))
}

/// Сериализовать массив путей в формат `gsettings`.
fn format_gsettings_paths(paths: &[String]) -> String {
    let quoted: Vec<String> = paths.iter().map(|p| format!("'{p}'")).collect();
    format!("[{}]", quoted.join(", "))
}

/// Выполнить `gsettings` и вернуть stdout.
fn gsettings(args: &[&str]) -> Result<String> {
    let output = std::process::Command::new("gsettings")
        .args(args)
        .output()
        .context("gsettings не установлен")?;
    if !output.status.success() {
        return Err(anyhow::anyhow!(
            "gsettings {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

const GNOME_MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
const GNOME_CUSTOM_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";

/// Зарегистрировать все пять действий MST в GNOME `gsettings`.
pub fn install_gnome_shortcuts(cfg: &HotkeysConfig) -> Result<Vec<String>> {
    // Абсолютный канонический путь: GNOME запускает команду из своего
    // окружения, поэтому относительный `./MST_0.86.1` там не работает.
    let exe = current_exe_path()
        .map(|p| p.display().to_string())
        .context("не удалось определить путь к бинарнику MST")?;
    let mut paths = Vec::new();
    for action in ShortcutAction::ALL {
        let path = action.gnome_path();
        let schema = format!("{GNOME_CUSTOM_SCHEMA}:{path}");
        gsettings(&["set", &schema, "name", action.gnome_name()])?;
        gsettings(&[
            "set",
            &schema,
            "command",
            &action.command(&exe),
        ])?;
        if let Some(accelerator) = to_gnome_accelerator(action.binding(cfg)) {
            gsettings(&["set", &schema, "binding", &accelerator])?;
        }
        paths.push(path);
    }
    let existing = gsettings(&["get", GNOME_MEDIA_KEYS, "custom-keybindings"])
        .map(|out| parse_gsettings_paths(&out))
        .unwrap_or_default();
    let merged = merge_custom_keybindings(&existing, &paths);
    gsettings(&[
        "set",
        GNOME_MEDIA_KEYS,
        "custom-keybindings",
        &format_gsettings_paths(&merged),
    ])?;
    tracing::info!(count = paths.len(), "системные горячие клавиши MST установлены в GNOME");
    Ok(paths)
}

/// Удалить только записи MST из GNOME `gsettings`, сохранив чужие шорткаты.
pub fn remove_gnome_shortcuts() -> Result<()> {
    let existing = gsettings(&["get", GNOME_MEDIA_KEYS, "custom-keybindings"])
        .map(|out| parse_gsettings_paths(&out))
        .unwrap_or_default();
    let remaining: Vec<String> = existing
        .into_iter()
        .filter(|path| !is_mst_path(path))
        .collect();
    gsettings(&[
        "set",
        GNOME_MEDIA_KEYS,
        "custom-keybindings",
        &format_gsettings_paths(&remaining),
    ])?;
    for action in ShortcutAction::ALL {
        let schema = format!("{GNOME_CUSTOM_SCHEMA}:{}", action.gnome_path());
        let _ = gsettings(&["reset", &schema, "name"]);
        let _ = gsettings(&["reset", &schema, "command"]);
        let _ = gsettings(&["reset", &schema, "binding"]);
    }
    tracing::info!("системные горячие клавиши MST удалены из GNOME");
    Ok(())
}

/// Снять кавычки `gsettings get` со строкового значения (`'…'` → `…`).
///
/// `gsettings get` возвращает строку в одинарных кавычках, экранируя
/// внутренние кавычки обратным слэшем. Пустой/сброшенный ключ выглядит как
/// `''` или `@s ''`.
pub fn parse_gsettings_string(output: &str) -> String {
    let value = output.trim();
    let value = value.strip_prefix("@s ").unwrap_or(value).trim();
    let value = value
        .strip_prefix('\'')
        .and_then(|v| v.strip_suffix('\''))
        .unwrap_or(value);
    value.replace("\\'", "'")
}

/// Путь к бинарнику из строки команды (`"/opt/MST/MST_0.86.1" --snip-translate`
/// или `/opt/MST/MST_0.86.1 --snip-translate`). `None` — команда пуста.
pub fn command_executable(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest)
    } else {
        trimmed.split_whitespace().next().unwrap_or(trimmed)
    };
    let path = path.trim();
    if path.is_empty() {
        None
    } else {
        Some(path.to_string())
    }
}

/// Текущее значение `command` записи действия в GNOME `gsettings`.
///
/// Возвращает `Ok(None)`, если записи MST ещё нет в `custom-keybindings`;
/// `Err`, если `gsettings` недоступен (KDE / XFCE / нет GNOME). Используется
/// индикатором диагностики в «Настройки → Горячие клавиши» (версия 0.86).
pub fn installed_command(action: ShortcutAction) -> Result<Option<String>> {
    let existing = gsettings(&["get", GNOME_MEDIA_KEYS, "custom-keybindings"])
        .map(|out| parse_gsettings_paths(&out))
        .unwrap_or_default();
    if !existing.iter().any(|p| p == &action.gnome_path()) {
        return Ok(None);
    }
    let schema = format!("{GNOME_CUSTOM_SCHEMA}:{}", action.gnome_path());
    let raw = gsettings(&["get", &schema, "command"])?;
    Ok(Some(parse_gsettings_string(&raw)))
}

/// Обновить поле `command` уже установленных записей MST на текущий бинарник.
///
/// Если пользователь раньше нажимал «Установить в систему», в `gsettings`
/// остаются записи `mst-snip` / `mst-*` с путём к `MST_0.85`. После установки
/// новой версии такой шорткат запускал бы старый (или уже удалённый) файл,
/// поэтому при старте программы путь обновляется сам. Назначенная
/// пользователем клавиша (`binding`), название записи (`name`) и состав
/// `custom-keybindings` **не меняются** — чужие сочетания тоже не трогаются
/// (версия 0.86).
pub fn refresh_gnome_commands() -> Result<Vec<ShortcutAction>> {
    let exe = current_exe_path()
        .map(|p| p.display().to_string())
        .context("не удалось определить путь к бинарнику MST")?;
    let existing = match gsettings(&["get", GNOME_MEDIA_KEYS, "custom-keybindings"]) {
        Ok(out) => parse_gsettings_paths(&out),
        // Не GNOME-сессия (`gsettings` есть, схема нет) — обновлять нечего.
        Err(_) => return Ok(Vec::new()),
    };
    let mut updated = Vec::new();
    for action in ShortcutAction::ALL {
        let path = action.gnome_path();
        if !existing.iter().any(|p| p == &path) {
            continue;
        }
        let schema = format!("{GNOME_CUSTOM_SCHEMA}:{path}");
        let current = gsettings(&["get", &schema, "command"])
            .map(|raw| parse_gsettings_string(&raw))
            .unwrap_or_default();
        let wanted = action.command(&exe);
        if current == wanted {
            continue;
        }
        match gsettings(&["set", &schema, "command", &wanted]) {
            Ok(_) => {
                tracing::info!(
                    action = action.gnome_key(),
                    old = %current,
                    new = %wanted,
                    "путь системного шортката обновлён на текущий бинарник"
                );
                updated.push(action);
            }
            Err(e) => tracing::warn!(
                action = action.gnome_key(),
                "не удалось обновить путь системного шортката: {e:#}"
            ),
        }
    }
    Ok(updated)
}

/// Скомпилировать портальные шорткаты (ID совпадают с `Activated`).
fn portal_shortcuts() -> [NewShortcut; 5] {
    [
        NewShortcut::new("snip_translate", ShortcutAction::SnipTranslate.gnome_name()),
        NewShortcut::new("translate_now", ShortcutAction::TranslateNow.gnome_name()),
        NewShortcut::new("show_hide", ShortcutAction::ToggleWindow.gnome_name()),
        NewShortcut::new("overlay", ShortcutAction::Overlay.gnome_name()),
        NewShortcut::new("pause", ShortcutAction::Pause.gnome_name()),
    ]
}

/// Обновить пути уже установленных системных шорткатов в фоновом потоке.
///
/// Вызывается при старте программы: `gsettings` может отвечать не мгновенно,
/// поэтому запуск окна не задерживается. Назначенные клавиши не сбрасываются
/// (версия 0.86).
pub fn spawn_refresh_installed() {
    std::thread::Builder::new()
        .name("hotkeys-refresh".to_owned())
        .spawn(|| match refresh_gnome_commands() {
            Ok(updated) if updated.is_empty() => {
                tracing::debug!("системные шорткаты: пути уже указывают на текущий бинарник");
            }
            Ok(updated) => tracing::info!(
                count = updated.len(),
                "пути системных шорткатов обновлены на текущий бинарник"
            ),
            Err(e) => tracing::debug!("обновление путей системных шорткатов пропущено: {e:#}"),
        })
        .ok();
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
                    "translate_now" => ShortcutAction::TranslateNow,
                    "show_hide" => ShortcutAction::ToggleWindow,
                    "overlay" => ShortcutAction::Overlay,
                    "pause" => ShortcutAction::Pause,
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

    #[test]
    fn gnome_accelerators_are_converted() {
        assert_eq!(to_gnome_accelerator("Alt+Q").as_deref(), Some("<Alt>q"));
        assert_eq!(
            to_gnome_accelerator("Ctrl+Shift+X").as_deref(),
            Some("<Control><Shift>x")
        );
        assert_eq!(
            to_gnome_accelerator("Control+Alt+F1").as_deref(),
            Some("<Control><Alt>F1")
        );
        assert_eq!(to_gnome_accelerator(""), None);
        assert_eq!(to_gnome_accelerator("Ctrl+"), None);
    }

    #[test]
    fn custom_keybindings_merge_keeps_foreign_entries() {
        let existing = vec![
            "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/".to_string(),
            "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/mst-snip/".to_string(),
            "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom1/".to_string(),
        ];
        let ours = vec![
            ShortcutAction::SnipTranslate.gnome_path(),
            ShortcutAction::Pause.gnome_path(),
        ];
        let merged = merge_custom_keybindings(&existing, &ours);
        assert!(merged.iter().any(|p| p.ends_with("/custom0/")));
        assert!(merged.iter().any(|p| p.ends_with("/custom1/")));
        assert!(merged.iter().any(|p| p.ends_with("/mst-snip/")));
        assert!(merged.iter().any(|p| p.ends_with("/mst-pause/")));
        // Запись MST не задваивается.
        assert_eq!(
            merged.iter().filter(|p| p.ends_with("/mst-snip/")).count(),
            1
        );
    }

    #[test]
    fn gsettings_array_is_parsed_safely() {
        let parsed = parse_gsettings_paths(
            "['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/', '/x/mst-snip/']",
        );
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].ends_with("/custom0/"));
        assert_eq!(parse_gsettings_paths("@as []"), Vec::<String>::new());
    }

    #[test]
    fn actions_have_unique_paths_and_commands() {
        let cmds: Vec<String> = ShortcutAction::ALL
            .iter()
            .map(|a| a.command("/opt/MST/MST_0.86.1"))
            .collect();
        assert!(cmds.iter().all(|c| c.contains("--")));
        assert!(cmds.iter().any(|c| c.ends_with("--snip-translate")));
        let mut paths: Vec<String> = ShortcutAction::ALL.iter().map(|a| a.gnome_path()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), ShortcutAction::ALL.len());
    }

    /// Команда системного шортката содержит **абсолютный канонический** путь
    /// к бинарнику (версия 0.86): GNOME запускает её из своего окружения, где
    /// относительный `./MST_0.86.1` не существует.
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
        assert_eq!(
            command_executable(&command).as_deref(),
            Some(exe.to_string_lossy().as_ref())
        );
    }

    /// Строка команды разбирается в путь к бинарнику в обоих форматах
    /// (в кавычках и без) — по ней индикатор диагностики проверяет, что файл
    /// существует на диске.
    #[test]
    fn command_executable_is_extracted() {
        assert_eq!(
            command_executable("\"/home/mine/coding/MST/MST_0.86.1\" --snip-translate").as_deref(),
            Some("/home/mine/coding/MST/MST_0.86.1")
        );
        assert_eq!(
            command_executable("/opt/MST/MST_0.86.1 --translate-now").as_deref(),
            Some("/opt/MST/MST_0.86.1")
        );
        assert_eq!(command_executable("   "), None);
        assert_eq!(command_executable(""), None);
    }

    /// `gsettings get` возвращает строку в кавычках — она снимается перед
    /// сравнением с актуальной командой.
    #[test]
    fn gsettings_string_values_are_unquoted() {
        assert_eq!(
            parse_gsettings_string("'/opt/MST/MST_0.86.1 --snip-translate'"),
            "/opt/MST/MST_0.86.1 --snip-translate"
        );
        assert_eq!(parse_gsettings_string("@s ''"), "");
        assert_eq!(parse_gsettings_string("''"), "");
        assert_eq!(
            parse_gsettings_string("\"/opt/MST\" --toggle"),
            "\"/opt/MST\" --toggle",
            "строка без gsettings-кавычек остаётся как есть"
        );
    }
}
