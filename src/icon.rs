//! Значок программы: внешний `assets/icon.png` рядом с бинарником или в
//! текущем каталоге, а при его отсутствии — встроенная в бинарник копия того
//! же PNG. Благодаря fallback окно всегда получает иконку и запуск не падает,
//! даже если каталог `assets` не скопирован вместе с программой.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

/// Имя файла значка внутри каталога `assets`.
pub const ICON_FILE: &str = "icon.png";

/// Встроенный значок (та же картинка, что и `assets/icon.png`).
pub const EMBEDDED_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// Каталоги (в порядке приоритета), в которых ищется `assets/icon.png`:
/// рядом с исполняемым файлом, затем в текущем рабочем каталоге.
pub fn candidate_paths() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        paths.push(dir.join("assets").join(ICON_FILE));
        paths.push(dir.join(ICON_FILE));
    }
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join("assets").join(ICON_FILE));
        paths.push(cwd.join(ICON_FILE));
    }
    paths
}

/// Первый существующий файл значка из [`candidate_paths`].
pub fn find_icon_path() -> Option<PathBuf> {
    candidate_paths().into_iter().find(|path| path.is_file())
}

/// `assets/icon.png` рядом с указанным бинарником (для поля `Icon=` в
/// `.desktop`-файле автозапуска). `None`, если файла нет.
pub fn path_beside(exe: &Path) -> Option<PathBuf> {
    let path = exe.parent()?.join("assets").join(ICON_FILE);
    path.is_file().then_some(path)
}

/// Декодировать PNG в данные иконки egui (RGBA, без premultiply).
pub fn decode_png(bytes: &[u8]) -> Option<egui::IconData> {
    let image = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

/// Загрузить значок окна: внешний `assets/icon.png`, иначе встроенный PNG.
pub fn load() -> egui::IconData {
    if let Some(path) = find_icon_path() {
        match std::fs::read(&path).ok().and_then(|bytes| decode_png(&bytes)) {
            Some(icon) => {
                tracing::info!(path = %path.display(), "значок окна загружен");
                return icon;
            }
            None => tracing::warn!(
                path = %path.display(),
                "не удалось декодировать значок — используется встроенный"
            ),
        }
    }
    decode_png(EMBEDDED_PNG).unwrap_or(egui::IconData {
        rgba: vec![0, 0, 0, 0],
        width: 1,
        height: 1,
    })
}

/// Кэшированный значок в виде `Arc` — для нескольких окон (главное, перевод).
pub fn shared() -> Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<Arc<egui::IconData>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| Arc::new(load())).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_decodes_to_32x32_rgba() {
        let icon = decode_png(EMBEDDED_PNG).expect("встроенный значок декодируется");
        assert_eq!((icon.width, icon.height), (32, 32));
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
    }

    #[test]
    fn path_beside_finds_assets_icon_next_to_binary() {
        let base = std::env::temp_dir().join(format!("mst-icon-test-{}", std::process::id()));
        let assets = base.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        let exe = base.join("MST");
        std::fs::write(&exe, b"binary").unwrap();
        assert_eq!(path_beside(&exe), None);
        let icon = assets.join(ICON_FILE);
        std::fs::write(&icon, EMBEDDED_PNG).unwrap();
        assert_eq!(path_beside(&exe), Some(icon));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn load_always_returns_a_valid_icon() {
        let icon = load();
        assert!(icon.width > 0 && icon.height > 0);
        assert_eq!(
            icon.rgba.len() as u32,
            icon.width * icon.height * 4,
            "RGBA buffer matches the icon size"
        );
    }
}
