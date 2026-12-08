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

/// `app_id` всех окон MST и `StartupWMClass` в `.desktop`-файле (Wayland/X11).
///
/// По этому идентификатору панель задач KDE (Plasma) сопоставляет окно с
/// ярлыком `mst.desktop` и показывает значок MST (версия 0.63.1).
pub const APP_ID: &str = "mst";

/// Сырые PNG-байты значка: внешний `assets/icon.png`, иначе встроенная копия.
pub fn png_bytes() -> Vec<u8> {
    if let Some(path) = find_icon_path()
        && let Ok(bytes) = std::fs::read(&path)
    {
        return bytes;
    }
    EMBEDDED_PNG.to_vec()
}

/// Преобразовать RGBA в ARGB32 (network byte order) — формат `ksni::Icon`.
pub fn rgba_to_argb32(rgba: &[u8]) -> Vec<u8> {
    let mut data = rgba.to_vec();
    for pixel in data.chunks_exact_mut(4) {
        // RGBA -> ARGB (alpha встаёт первым байтом).
        pixel.rotate_right(1);
    }
    data
}

/// Значок для системного трея (`StatusNotifierItem` / `ksni`).
///
/// В трее показывается настоящий значок `assets/icon.png`, а не стандартная
/// «белая W на жёлтом фоне» (версия 0.63.1). Данные кэшируются.
pub fn tray_icon() -> ksni::Icon {
    static ICON: std::sync::OnceLock<ksni::Icon> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let rgba = decode_png(&png_bytes()).unwrap_or(egui::IconData {
            rgba: vec![0, 0, 0, 0],
            width: 1,
            height: 1,
        });
        ksni::Icon {
            width: rgba.width as i32,
            height: rgba.height as i32,
            data: rgba_to_argb32(&rgba.rgba),
        }
    })
    .clone()
}

/// Путь значка заданного размера:
/// `<data_dir>/icons/hicolor/{size}x{size}/apps/mst.png` (версия 0.7.1).
pub fn hicolor_icon_path_for(data_dir: &Path, size: u32) -> PathBuf {
    data_dir
        .join("icons")
        .join("hicolor")
        .join(format!("{size}x{size}"))
        .join("apps")
        .join("mst.png")
}

/// Стандартные размеры значка в пользовательской теме `hicolor`.
///
/// 48×48 — исходный `assets/icon.png`; 64×64 и 128×128 масштабируются методом
/// Nearest Neighbor, чтобы пиксель-арт не размывался (версия 0.7.1).
pub const HICOLOR_SIZES: [u32; 3] = [48, 64, 128];

/// Имя файла темы, который раньше создавался в `~/.local/share/icons/hicolor`.
const LEGACY_INDEX_THEME: &str = "index.theme";

/// Удалить устаревший пользовательский `hicolor/index.theme`.
///
/// В версиях до 0.86.1 MST создавал здесь минимальный `index.theme`
/// (`Hidden=true` и только каталоги 48/64/128). Такой файл перекрывает
/// **системную** тему `hicolor`, из-за чего у остальных программ пропадают
/// значки в панели задач, доке и меню приложений. Теперь файл не создаётся, а
/// оставшийся от прежних версий удаляется при запуске.
///
/// Возвращает `true`, если файл был удалён (версия 0.86.1).
pub fn remove_legacy_hicolor_index(data_dir: &Path) -> bool {
    let index = data_dir
        .join("icons")
        .join("hicolor")
        .join(LEGACY_INDEX_THEME);
    if !index.is_file() {
        return false;
    }
    match std::fs::remove_file(&index) {
        Ok(()) => {
            tracing::info!(
                path = %index.display(),
                "удалён пользовательский hicolor/index.theme — он перекрывал системные значки"
            );
            true
        }
        Err(e) => {
            tracing::warn!("не удалось удалить {}: {e}", index.display());
            false
        }
    }
}

/// Масштабировать RGBA-значок методом Nearest Neighbor.
///
/// Возвращает сырые RGBA-байты размера `size × size`. Прозрачные пиксели
/// исходника остаются прозрачными (в частности, все четыре угла), а цвета не
/// смешиваются с соседними — пиксель-арт сохраняет чёткие края.
pub fn nearest_scaled_rgba(icon: &egui::IconData, size: u32) -> Vec<u8> {
    let (sw, sh) = (icon.width as usize, icon.height as usize);
    let size = size as usize;
    if sw == 0 || sh == 0 || size == 0 || icon.rgba.len() < sw * sh * 4 {
        return Vec::new();
    }
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        let sy = y * sh / size;
        for x in 0..size {
            let sx = x * sw / size;
            let src = (sy * sw + sx) * 4;
            let dst = (y * size + x) * 4;
            out[dst..dst + 4].copy_from_slice(&icon.rgba[src..src + 4]);
        }
    }
    out
}

/// Закодировать сырые RGBA-байты в PNG (для масштабированных размеров).
fn encode_rgba_png(rgba: &[u8], size: u32) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    if size == 0 || rgba.len() != (size as usize) * (size as usize) * 4 {
        return None;
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgba, size, size, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

/// Содержимое `mst.desktop` с `Icon=mst` и `StartupWMClass=mst`.
///
/// Чистая функция: используется при установке ярлыка и покрыта тестом.
pub fn desktop_entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=MST\n\
         Comment=MST — экранный переводчик\n\
         Exec={exec}\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=Utility;Translation;\n\
         StartupNotify=false\n\
         StartupWMClass={APP_ID}\n"
    )
}

/// Установить значок (48/64/128) и `.desktop`-файл в указанный каталог данных
/// (`~/.local/share` в обычной системе). Вынесено в отдельную функцию, чтобы
/// тестировать установку во временном каталоге.
///
/// 48×48 записывается байт-в-байт из `assets/icon.png`; 64×64 и 128×128
/// масштабируются Nearest Neighbor (пиксель-арт не размывается). Файл
/// `index.theme` в пользовательской теме `hicolor` **не создаётся**: он
/// перекрывал системную тему и ломал значки других программ. Оставшийся от
/// прежних версий файл удаляется (версия 0.86.1).
pub fn install_desktop_icon_in(data_dir: &Path) -> std::io::Result<()> {
    let bytes = png_bytes();
    let icon = decode_png(&bytes);
    for size in HICOLOR_SIZES {
        let path = hicolor_icon_path_for(data_dir, size);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let data = if size == 48 {
            // Исходный значок без перекодирования.
            bytes.clone()
        } else {
            let Some(icon) = &icon else {
                continue;
            };
            let rgba = nearest_scaled_rgba(icon, size);
            let Some(png) = encode_rgba_png(&rgba, size) else {
                continue;
            };
            png
        };
        // Перезаписываем всегда: устаревший значок не должен оставаться в теме.
        std::fs::write(&path, data)?;
    }

    // Пользовательский index.theme больше не создаётся, а оставшийся от
    // версий до 0.86.1 удаляется: он перекрывал системную тему hicolor.
    remove_legacy_hicolor_index(data_dir);

    let apps = data_dir.join("applications");
    std::fs::create_dir_all(&apps)?;
    let exec = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "MST".to_owned());
    let desktop_path = apps.join("mst.desktop");
    let entry = desktop_entry(&exec);
    // Не перезаписываем файл, если содержимое не изменилось.
    if std::fs::read_to_string(&desktop_path).ok().as_deref() != Some(entry.as_str()) {
        std::fs::write(&desktop_path, entry)?;
    }
    Ok(())
}

/// Best-effort обновление кэша значков и базы `.desktop`-файлов.
///
/// `gtk-update-icon-cache` пересобирает кэш `hicolor`, а обновление mtime
/// каталога заставляет окружение перечитать тему, даже если утилита не
/// установлена. `update-desktop-database` обновляет индекс ярлыков. Ошибки
/// игнорируются — это не влияет на запуск программы.
pub fn refresh_icon_cache(data_dir: &Path) {
    let hicolor = data_dir.join("icons").join("hicolor");
    if hicolor.is_dir() {
        if let Ok(dir) = std::fs::File::open(&hicolor) {
            let _ = dir.set_modified(std::time::SystemTime::now());
        }
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .arg("-f")
            .arg("-t")
            .arg(&hicolor)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let apps = data_dir.join("applications");
    if apps.is_dir() {
        let _ = std::process::Command::new("update-desktop-database")
            .arg(&apps)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Best-effort установка значка и ярлыка при старте программы.
///
/// Создаёт `~/.local/share/icons/hicolor/{48x48,64x64,128x128}/apps/mst.png`
/// (64/128 — Nearest Neighbor) и `~/.local/share/applications/mst.desktop`
/// (`Icon=mst`, `StartupWMClass=mst`), удаляет устаревший пользовательский
/// `hicolor/index.theme` (он перекрывал системные значки), после чего
/// обновляет кэш значков (`gtk-update-icon-cache`) и базу ярлыков
/// (`update-desktop-database`), чтобы панель задач KDE Plasma (Wayland/X11)
/// сразу показала новый значок. Ошибки только логируются — запуск не падает.
pub fn install_desktop_icon() {
    let Some(data_dir) = dirs::data_dir() else {
        tracing::warn!("каталог данных пользователя не найден — значок панели не установлен");
        return;
    };
    match install_desktop_icon_in(&data_dir) {
        Ok(()) => tracing::info!(
            path = %data_dir.join("icons").join("hicolor").display(),
            sizes = ?HICOLOR_SIZES,
            "значок панели задач MST установлен (48/64/128)"
        ),
        Err(e) => tracing::warn!("не удалось установить значок панели задач: {e}"),
    }
    // Сброс кэша — best-effort и не зависит от результата записи файлов.
    refresh_icon_cache(&data_dir);
}

/// URI файла для `gio set metadata::custom-icon` (пробелы кодируются).
pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for ch in path.to_string_lossy().chars() {
        if ch == ' ' {
            uri.push_str("%20");
        } else {
            uri.push(ch);
        }
    }
    uri
}

/// Привязать значок `assets/icon.png` к самому файлу бинарника через `gio`
/// (`metadata::custom-icon`). Best-effort: если `gio` недоступен или файловая
/// система не поддерживает метаданные, запуск продолжается.
pub fn install_file_icon() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(icon) = find_icon_path() else {
        tracing::debug!("assets/icon.png не найден — иконка файла не обновлена");
        return;
    };
    match std::process::Command::new("gio")
        .arg("set")
        .arg(&exe)
        .arg("metadata::custom-icon")
        .arg(file_uri(&icon))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        Ok(status) if status.success() => tracing::info!(
            file = %exe.display(),
            icon = %icon.display(),
            "иконка файла бинарника MST обновлена"
        ),
        Ok(status) => tracing::debug!("gio set завершился с {status}"),
        Err(e) => tracing::debug!("gio недоступен: {e}"),
    }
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

/// Загрузить текстуру основного значка приложения (`assets/icon.png`, 48×48).
///
/// Используется в окне «О программе MST» рядом с описанием программы
/// (версия 0.66).
fn load_app_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let image = decode_color_image(EMBEDDED_PNG).unwrap_or_else(|| {
        egui::ColorImage::from_rgba_unmultiplied([1, 1], &[0, 0, 0, 0])
    });
    ctx.load_texture("mst-icon-app", image, egui::TextureOptions::NEAREST)
}

/// Набор классических значков Windows 2000, загруженный один раз на контекст.
pub struct UiIcons {
    /// Основной фирменный значок MST (`assets/icon.png`) для окна «О программе».
    pub app: egui::TextureHandle,
    pub warning: egui::TextureHandle,
    pub help: egui::TextureHandle,
    pub shutdown: egui::TextureHandle,
    pub translate: egui::TextureHandle,
    pub capture: egui::TextureHandle,
    pub settings: egui::TextureHandle,
    pub busy: egui::TextureHandle,
}

impl UiIcons {
    /// Загрузить все 7 значков интерфейса + фирменный значок MST (0.66).
    pub fn load(ctx: &egui::Context) -> Self {
        Self {
            app: load_app_texture(ctx),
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
        // Основной значок приложения — новый фирменный значок MST (версия 0.66).
        let icon = decode_png(EMBEDDED_PNG).expect("встроенный значок декодируется");
        assert_eq!((icon.width, icon.height), (48, 48));
        assert_eq!(icon.rgba.len(), 48 * 48 * 4);

        // Все четыре угла полностью прозрачны: в трее, доке и на серой панели
        // Windows 2000 нет белого квадрата вокруг значка.
        let w = icon.width as usize;
        let h = icon.height as usize;
        for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
            let alpha = icon.rgba[(y * w + x) * 4 + 3];
            assert_eq!(alpha, 0, "угол ({x},{y}) не прозрачен: alpha={alpha}");
        }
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

    /// RGBA -> ARGB32 (network byte order): первый байт пикселя — альфа.
    #[test]
    fn rgba_converts_to_argb32_network_byte_order() {
        let rgba = [10, 20, 30, 40, 50, 60, 70, 80];
        assert_eq!(
            rgba_to_argb32(&rgba),
            vec![40, 10, 20, 30, 80, 50, 60, 70]
        );
    }

    /// Значок трея — настоящий `assets/icon.png` 48×48 в формате ARGB32,
    /// а не стандартная «белая W на жёлтом фоне» (версия 0.63.1).
    #[test]
    fn tray_icon_is_the_real_mst_icon_in_argb32() {
        let icon = tray_icon();
        assert_eq!((icon.width, icon.height), (48, 48));
        assert_eq!(icon.data.len(), 48 * 48 * 4);
        let rgba = decode_png(EMBEDDED_PNG).expect("значок декодируется");
        let expected = rgba_to_argb32(&rgba.rgba);
        assert_eq!(icon.data, expected);
    }

    /// `app_id`/`WM_CLASS` всех окон и `StartupWMClass` ярлыка — `mst`.
    #[test]
    fn app_id_matches_the_desktop_startup_wm_class() {
        assert_eq!(APP_ID, "mst");
        let entry = desktop_entry("/opt/MST/MST");
        assert!(entry.contains("StartupWMClass=mst"));
        assert!(entry.contains("Icon=mst"));
    }

    /// `.desktop`-файл содержит `Icon=mst` и `StartupWMClass=mst`.
    #[test]
    fn desktop_entry_uses_mst_icon_and_wm_class() {
        let entry = desktop_entry("/home/mine/MST_0.66");
        assert!(entry.starts_with("[Desktop Entry]"));
        assert!(entry.contains("Name=MST"));
        assert!(entry.contains("Exec=/home/mine/MST_0.66"));
        assert!(entry.contains(&format!("Icon={APP_ID}")));
        assert!(entry.contains(&format!("StartupWMClass={APP_ID}")));
        assert!(entry.contains("Icon=mst"));
        assert!(entry.contains("StartupWMClass=mst"));
    }

    /// Установка во временный каталог создаёт `mst.png` размерами 48/64/128 и
    /// `mst.desktop`, но **не** создаёт пользовательский `hicolor/index.theme`:
    /// он перекрывал системную тему и ломал значки других программ. Файл,
    /// оставшийся от версий до 0.86.1, удаляется (версия 0.86.1).
    #[test]
    fn desktop_icon_installs_into_a_data_dir() {
        let base = std::env::temp_dir().join(format!("mst-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        // Имитируем установку прежней версии: «минимальный» index.theme уже есть.
        let legacy_dir = base.join("icons/hicolor");
        std::fs::create_dir_all(&legacy_dir).expect("каталог темы");
        let legacy = legacy_dir.join("index.theme");
        std::fs::write(&legacy, "[Icon Theme]\nHidden=true\n").expect("legacy index.theme");

        install_desktop_icon_in(&base).expect("установка значка");
        let icon_path = hicolor_icon_path_for(&base, 48);
        assert!(icon_path.is_file(), "нет {}", icon_path.display());
        assert!(icon_path.ends_with("icons/hicolor/48x48/apps/mst.png"));
        let img = std::fs::read(&icon_path).expect("чтение значка");
        let decoded = decode_png(&img).expect("значок декодируется");
        assert_eq!((decoded.width, decoded.height), (48, 48));

        // Масштабированные размеры 64 и 128 тоже установлены.
        for size in [64u32, 128u32] {
            let path = hicolor_icon_path_for(&base, size);
            assert!(path.is_file(), "нет {}", path.display());
            assert!(
                path.ends_with(format!("icons/hicolor/{size}x{size}/apps/mst.png"))
            );
            let bytes = std::fs::read(&path).expect("чтение масштабированного значка");
            let decoded = decode_png(&bytes).expect("масштабированный значок декодируется");
            assert_eq!((decoded.width, decoded.height), (size, size));
        }

        // Устаревший индекс темы удалён, новый не создан.
        assert!(!legacy.exists(), "index.theme должен быть удалён");
        // Повторный запуск ничего не воссоздаёт.
        install_desktop_icon_in(&base).expect("повторная установка значка");
        assert!(
            !legacy.exists(),
            "index.theme не должен создаваться заново"
        );
        assert!(!remove_legacy_hicolor_index(&base), "удалять больше нечего");

        let desktop = std::fs::read_to_string(base.join("applications/mst.desktop"))
            .expect("mst.desktop создан");
        assert!(desktop.contains("Icon=mst"));
        assert!(desktop.contains("StartupWMClass=mst"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Nearest Neighbor сохраняет прозрачные углы и валидный RGBA-формат при
    /// масштабировании 48×48 → 64×64 и 128×128 (версия 0.7.1).
    #[test]
    fn nearest_neighbor_scaling_keeps_transparent_corners_and_rgba() {
        let icon = decode_png(EMBEDDED_PNG).expect("встроенный значок декодируется");
        assert_eq!((icon.width, icon.height), (48, 48));
        for size in [64u32, 128u32] {
            let rgba = nearest_scaled_rgba(&icon, size);
            let s = size as usize;
            assert_eq!(rgba.len(), s * s * 4, "RGBA {size}×{size}");
            for (x, y) in [(0, 0), (s - 1, 0), (0, s - 1), (s - 1, s - 1)] {
                let alpha = rgba[(y * s + x) * 4 + 3];
                assert_eq!(alpha, 0, "{size}×{size}: угол ({x},{y}) alpha={alpha}");
            }
            // PNG-кодирование и повторное декодирование не меняют размер.
            let png = encode_rgba_png(&rgba, size).expect("PNG кодируется");
            let decoded = decode_png(&png).expect("PNG декодируется");
            assert_eq!((decoded.width, decoded.height), (size, size));
            assert_eq!(decoded.rgba.len(), s * s * 4);
        }
        // Нулевой/невалидный размер не паникует.
        assert!(nearest_scaled_rgba(&icon, 0).is_empty());
    }

    /// При каждом запуске `mst.png` в теме hicolor перезаписывается актуальным
    /// значком из `assets/icon.png` (версия 0.66): устаревшая картинка не
    /// остаётся на панели задач и в меню приложений.
    #[test]
    fn hicolor_icon_is_always_rewritten_with_the_current_icon() {
        let base = std::env::temp_dir().join(format!(
            "mst-data-rewrite-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let icon_path = hicolor_icon_path_for(&base, 48);
        std::fs::create_dir_all(icon_path.parent().unwrap()).unwrap();
        std::fs::write(&icon_path, b"stale-old-icon").unwrap();

        install_desktop_icon_in(&base).expect("установка значка");

        let bytes = std::fs::read(&icon_path).expect("чтение значка");
        assert_ne!(bytes, b"stale-old-icon", "устаревший значок не перезаписан");
        let decoded = decode_png(&bytes).expect("актуальный значок декодируется");
        assert_eq!((decoded.width, decoded.height), (48, 48));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// URI файла для `gio` кодирует пробелы.
    #[test]
    fn file_uri_encodes_spaces() {
        let uri = file_uri(Path::new("/home/mine/my assets/icon.png"));
        assert_eq!(uri, "file:///home/mine/my%20assets/icon.png");
        assert!(!uri.contains(' '));
    }
}
