//! Автозапуск фонового демона MST (версия 0.95).
//!
//! Основной путь — пользовательский юнит systemd
//! `~/.config/systemd/user/mst.service`:
//!
//! ```ini
//! [Unit]
//! Description=MST (Mishenkin Screen Translator) Background Daemon
//! After=graphical-session.target
//!
//! [Service]
//! ExecStart=/абсолютный/путь/к/MST_0.95 --daemon
//! Restart=on-failure
//! RestartSec=2
//!
//! [Install]
//! WantedBy=default.target
//! ```
//!
//! При включении автозапуска юнит записывается с актуальным каноническим путём
//! к бинарнику и включается командами
//! `systemctl --user daemon-reload` + `systemctl --user enable --now mst.service`.
//! Если `systemd` недоступен (нет `systemctl` или сессия не user-сессия), MST
//! откатывается на `~/.config/autostart/mst.desktop` с флагом `--daemon`.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

/// Имя пользовательского юнита systemd.
pub const SERVICE_NAME: &str = "mst.service";

/// `~/.config/systemd/user/mst.service`.
pub fn service_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("systemd")
        .join("user")
        .join(SERVICE_NAME)
}

/// `~/.config/autostart/mst.desktop` — резервный автозапуск без systemd.
pub fn desktop_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("autostart")
        .join("mst.desktop")
}

/// Значение поля `Icon=` для `.desktop`-файла: `assets/icon.png` рядом с
/// бинарником, если он есть, иначе стандартное системное имя значка.
pub fn icon_reference(exe: &Path) -> String {
    match crate::icon::path_beside(exe) {
        Some(path) => path.display().to_string(),
        None => "applications-utilities".to_owned(),
    }
}

/// Содержимое пользовательского юнита systemd (чистая функция — для тестов).
pub fn service_unit(exe: &Path) -> String {
    format!(
        "[Unit]\n\
         Description=MST (Mishenkin Screen Translator) Background Daemon\n\
         After=graphical-session.target\n\
         \n\
         [Service]\n\
         ExecStart={exe} --daemon\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        exe = exe.display()
    )
}

/// Содержимое резервного `.desktop`-файла автозапуска (демон без окна).
pub fn desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=MST\n\
         Comment=MST — экранный переводчик (фоновый демон OCR + перевод)\n\
         Exec={exe} --daemon\n\
         Icon={icon}\n\
         Terminal=false\n\
         X-KDE-autostart-after=panel\n",
        exe = exe.display(),
        icon = icon_reference(exe)
    )
}

/// Установлен ли автозапуск (юнит systemd или резервный `.desktop`).
pub fn is_installed() -> bool {
    service_path().is_file() || desktop_path().is_file()
}

/// Записать автозапуск (идемпотентно) и включить его.
///
/// Возвращает путь к юниту `systemd` либо к `.desktop`-файлу, если пришлось
/// откатиться.
pub fn install() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("current_exe")?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let unit = service_path();
    if let Some(dir) = unit.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {dir:?}"))?;
    }
    std::fs::write(&unit, service_unit(&exe)).with_context(|| format!("write {unit:?}"))?;

    let reloaded = run_systemctl(&["daemon-reload"]);
    let enabled = reloaded && run_systemctl(&["enable", "--now", SERVICE_NAME]);
    if enabled {
        // Чтобы демон не запускался дважды, убираем прежний .desktop-автозапуск.
        let _ = std::fs::remove_file(desktop_path());
        tracing::info!(unit = %unit.display(), "автозапуск systemd --user включён");
        return Ok(unit);
    }

    // Резерв: обычный XDG-автозапуск с флагом `--daemon`.
    let desktop = desktop_path();
    if let Some(dir) = desktop.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {dir:?}"))?;
    }
    std::fs::write(&desktop, desktop_entry(&exe)).with_context(|| format!("write {desktop:?}"))?;
    tracing::warn!(
        desktop = %desktop.display(),
        "systemd --user недоступен — используется ~/.config/autostart/mst.desktop"
    );
    Ok(desktop)
}

/// Отключить автозапуск: `systemctl --user disable --now mst.service`,
/// удалить юнит и резервный `.desktop`. Отсутствие файлов не ошибка.
pub fn uninstall() -> Result<()> {
    if service_path().is_file() {
        run_systemctl(&["disable", "--now", SERVICE_NAME]);
        remove_file(&service_path())?;
        run_systemctl(&["daemon-reload"]);
    }
    remove_file(&desktop_path())
}

/// Удалить файл, если он есть.
fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::Error::new(e).context(format!("remove {path:?}"))),
    }
}

/// `systemctl --user <args…>`; `false`, если systemd недоступен.
fn run_systemctl(args: &[&str]) -> bool {
    match Command::new("systemctl").arg("--user").args(args).output() {
        Ok(output) if output.status.success() => {
            tracing::info!(?args, "systemctl --user выполнен");
            true
        }
        Ok(output) => {
            tracing::warn!(
                ?args,
                code = output.status.code(),
                stderr = %String::from_utf8_lossy(&output.stderr).trim(),
                "systemctl --user завершился с ошибкой"
            );
            false
        }
        Err(e) => {
            tracing::warn!("systemctl недоступен: {e}");
            false
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Юнит — `~/.config/systemd/user/mst.service`, резерв — `autostart/mst.desktop`.
    #[test]
    fn paths_are_the_user_service_and_desktop_entry() {
        assert!(service_path().ends_with("systemd/user/mst.service"));
        assert!(desktop_path().ends_with("autostart/mst.desktop"));
        assert_eq!(SERVICE_NAME, "mst.service");
    }

    /// Юнит systemd --user: демон стартует с `--daemon` после графической
    /// сессии и перезапускается при падении (версия 0.95).
    #[test]
    fn service_unit_matches_the_daemon_contract() {
        let unit = service_unit(Path::new("/home/mine/coding/MST/MST_0.95"));
        assert!(unit.contains("[Unit]"), "unit: {unit}");
        assert!(
            unit.contains("Description=MST (Mishenkin Screen Translator) Background Daemon")
        );
        assert!(unit.contains("After=graphical-session.target"));
        assert!(unit.contains("[Service]"));
        assert!(unit.contains("ExecStart=/home/mine/coding/MST/MST_0.95 --daemon"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("RestartSec=2"));
        assert!(unit.contains("[Install]"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    /// Резервный `.desktop`-автозапуск тоже поднимает демон (`--daemon`).
    #[test]
    fn desktop_entry_runs_the_daemon() {
        let entry = desktop_entry(Path::new("/opt/MST/MST_0.95"));
        assert!(entry.contains("Name=MST\n"), "entry: {entry}");
        assert!(entry.contains("Exec=/opt/MST/MST_0.95 --daemon"));
        assert!(entry.contains("Type=Application"));
        assert!(entry.contains("X-KDE-autostart-after=panel"));
        // Без файла рядом с бинарником остаётся системное имя значка.
        assert!(entry.contains("Icon=applications-utilities"), "entry: {entry}");
    }

    /// Значок из `assets/icon.png` рядом с бинарником попадает в `.desktop`.
    #[test]
    fn desktop_entry_uses_assets_icon_when_present() {
        let base = std::env::temp_dir().join(format!("mst-autostart-{}", std::process::id()));
        let assets = base.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        let exe = base.join("MST");
        std::fs::write(&exe, b"binary").unwrap();
        let icon = assets.join(crate::icon::ICON_FILE);
        std::fs::write(&icon, crate::icon::EMBEDDED_PNG).unwrap();
        let entry = desktop_entry(&exe);
        assert!(
            entry.contains(&format!("Icon={}", icon.display())),
            "entry: {entry}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
