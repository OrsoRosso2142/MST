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

/// Встроенные классические значки Windows 2000 из `assets/icons/` (48×48 PNG).
pub const ICON_WARNING_PNG: &[u8] = include_bytes!("../assets/icons/warning.png");
pub const ICON_HELP_PNG: &[u8] = include_bytes!("../assets/icons/help.png");
pub const ICON_SHUTDOWN_PNG: &[u8] = include_bytes!("../assets/icons/shutdown.png");
pub const ICON_TRANSLATE_PNG: &[u8] = include_bytes!("../assets/icons/translate.png");
pub const ICON_CAPTURE_PNG: &[u8] = include_bytes!("../assets/icons/capture.png");
pub const ICON_SETTINGS_PNG: &[u8] = include_bytes!("../assets/icons/settings.png");
pub const ICON_BUSY_PNG: &[u8] = include_bytes!("../assets/icons/busy.png");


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

/// Классический значок интерфейса Windows 2000 (из `assets/icons/`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconKind {
    /// Жёлтый треугольник `!` — предупреждения и ошибки.
    Warning,
    /// Справка / «О программе».
    Help,
    /// Завершение работы / выход — диалог закрытия.
    Shutdown,
    /// Поиск/перевод — успешный перевод и уведомления о распознавании.
    Translate,
    /// Монитор — выбор области и смена источника захвата.
    Capture,
    /// Параметры — сохранение настроек и перезагрузка моделей.
    Settings,
    /// Песочные часы — загрузка моделей / идёт перевод.
    Busy,
}

impl IconKind {
    /// Встроенный PNG этого значка.
    pub fn png(self) -> &'static [u8] {
        match self {
            IconKind::Warning => ICON_WARNING_PNG,
            IconKind::Help => ICON_HELP_PNG,
            IconKind::Shutdown => ICON_SHUTDOWN_PNG,
            IconKind::Translate => ICON_TRANSLATE_PNG,
            IconKind::Capture => ICON_CAPTURE_PNG,
            IconKind::Settings => ICON_SETTINGS_PNG,
            IconKind::Busy => ICON_BUSY_PNG,
        }
    }

    /// Стабильное имя текстуры egui для этого значка.
    pub fn texture_name(self) -> &'static str {
        match self {
            IconKind::Warning => "mst-icon-warning",
            IconKind::Help => "mst-icon-help",
            IconKind::Shutdown => "mst-icon-shutdown",
            IconKind::Translate => "mst-icon-translate",
            IconKind::Capture => "mst-icon-capture",
            IconKind::Settings => "mst-icon-settings",
            IconKind::Busy => "mst-icon-busy",
        }
    }
}

/// Декодировать PNG в `ColorImage` egui (RGBA, без premultiply).
pub fn decode_color_image(bytes: &[u8]) -> Option<egui::ColorImage> {
    let image = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        image.as_raw(),
    ))
}

/// Загрузить текстуру значка с чёткой пиксельной фильтрацией (`NEAREST`).
fn load_texture(ctx: &egui::Context, kind: IconKind) -> egui::TextureHandle {
    let image = decode_color_image(kind.png()).unwrap_or_else(|| {
        egui::ColorImage::from_rgba_unmultiplied([1, 1], &[0, 0, 0, 0])
    });
    ctx.load_texture(kind.texture_name(), image, egui::TextureOptions::NEAREST)
}

/// Набор классических значков Windows 2000, загруженный один раз на контекст.
pub struct UiIcons {
    pub warning: egui::TextureHandle,
    pub help: egui::TextureHandle,
    pub shutdown: egui::TextureHandle,
    pub translate: egui::TextureHandle,
    pub capture: egui::TextureHandle,
    pub settings: egui::TextureHandle,
    pub busy: egui::TextureHandle,
}

impl UiIcons {
    /// Загрузить все 7 значков интерфейса (кэшируются как текстуры egui).
    pub fn load(ctx: &egui::Context) -> Self {
        Self {
            warning: load_texture(ctx, IconKind::Warning),
            help: load_texture(ctx, IconKind::Help),
            shutdown: load_texture(ctx, IconKind::Shutdown),
            translate: load_texture(ctx, IconKind::Translate),
            capture: load_texture(ctx, IconKind::Capture),
            settings: load_texture(ctx, IconKind::Settings),
            busy: load_texture(ctx, IconKind::Busy),
        }
    }

    /// Текстура значка по его виду.
    pub fn get(&self, kind: IconKind) -> &egui::TextureHandle {
        match kind {
            IconKind::Warning => &self.warning,
            IconKind::Help => &self.help,
            IconKind::Shutdown => &self.shutdown,
            IconKind::Translate => &self.translate,
            IconKind::Capture => &self.capture,
            IconKind::Settings => &self.settings,
            IconKind::Busy => &self.busy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_decodes_to_48x48_rgba() {
        // Основной значок приложения — оригинальный значок «Компьютер» Windows 2000.
        let icon = decode_png(EMBEDDED_PNG).expect("встроенный значок декодируется");
        assert_eq!((icon.width, icon.height), (48, 48));
        assert_eq!(icon.rgba.len(), 48 * 48 * 4);
    }

    /// Все 7 классических значков интерфейса декодируются в валидные RGBA-картинки
    /// ненулевого размера (текстуры создаются с `TextureOptions::NEAREST`).
    #[test]
    fn all_ui_icons_decode_to_valid_rgba() {
        for kind in [
            IconKind::Warning,
            IconKind::Help,
            IconKind::Shutdown,
            IconKind::Translate,
            IconKind::Capture,
            IconKind::Settings,
            IconKind::Busy,
        ] {
            let img = decode_color_image(kind.png())
                .unwrap_or_else(|| panic!("{:?} не декодируется", kind));
            assert_eq!(img.size, [48, 48], "{:?}: {}", kind, img.size[0]);
            assert_eq!(img.pixels.len(), 48 * 48, "{:?}", kind);
            // Имя текстуры уникально для каждого значка.
            assert!(kind.texture_name().starts_with("mst-icon-"));
        }
    }

    /// У значка предупреждения (жёлтый треугольник) фон прозрачный — все четыре
    /// угла полностью прозрачны, чтобы на сером фоне не было белого квадрата.
    #[test]
    fn warning_icon_has_transparent_corners() {
        let img = decode_color_image(ICON_WARNING_PNG).expect("warning.png декодируется");
        let (w, h) = (img.size[0], img.size[1]);
        for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
            let a = img.pixels[y * w + x].a();
            assert_eq!(a, 0, "угол ({x},{y}) не прозрачен: alpha={a}");
        }
    }

    /// Имена текстур значков не пересекаются между собой.
    #[test]
    fn icon_texture_names_are_unique() {
        let kinds = [
            IconKind::Warning,
            IconKind::Help,
            IconKind::Shutdown,
            IconKind::Translate,
            IconKind::Capture,
            IconKind::Settings,
            IconKind::Busy,
        ];
        let mut names: Vec<&str> = kinds.iter().map(|k| k.texture_name()).collect();
        names.sort_unstable();
        let len = names.len();
        names.dedup();
        assert_eq!(names.len(), len, "имена текстур повторяются");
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
