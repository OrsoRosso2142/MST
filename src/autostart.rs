//! Generates a `~/.config/autostart/mst.desktop` entry.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// `~/.config/autostart/screen-translator.desktop`.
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

/// Содержимое `.desktop`-файла автозапуска (чистая функция — для тестов).
pub fn desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=MST\n\
         Comment=MST — экранный переводчик (OCR + перевод)\n\
         Exec={exe}\n\
         Icon={icon}\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n",
        exe = exe.display(),
        icon = icon_reference(exe)
    )
}

/// Установлен ли автозапуск (`~/.config/autostart/mst.desktop` существует).
pub fn is_installed() -> bool {
    desktop_path().is_file()
}

/// Write the autostart entry (idempotent). Returns its path.
pub fn install() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("current_exe")?;
    let path = desktop_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {dir:?}"))?;
    }
    std::fs::write(&path, desktop_entry(&exe))
        .with_context(|| format!("write {path:?}"))?;
    Ok(path)
}

/// Удалить автозапуск. Отсутствующий файл не считается ошибкой.
pub fn uninstall() -> Result<()> {
    let path = desktop_path();
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::Error::new(e).context(format!("remove {path:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_path_is_in_autostart_dir() {
        let path = desktop_path();
        assert!(path.ends_with("autostart/mst.desktop"));
    }

    #[test]
    fn desktop_entry_uses_mst_name_and_exec() {
        let entry = desktop_entry(std::path::Path::new("/opt/MST/MST-binary"));
        assert!(entry.contains("Name=MST\n"), "entry: {entry}");
        assert!(entry.contains("Exec=/opt/MST/MST-binary"));
        assert!(entry.contains("Type=Application"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
        // Без файла рядом с бинарником остаётся системное имя значка.
        assert!(entry.contains("Icon=applications-utilities"), "entry: {entry}");
    }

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
