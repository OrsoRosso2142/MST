//! Разовый захват области экрана для перевода (версия 0.9).
//!
//! Постоянного видеопотока в MST 0.9 больше нет: кадр снимается **один раз**,
//! только когда пользователь нажал «Перевести область экрана…», системную
//! горячую клавишу или запустил `./MST_0.9 --snip-translate`.
//!
//! Основной путь — KDE **Spectacle** в фоновом режиме:
//!
//! ```text
//! spectacle --region --background --nonotify --output /tmp/mst-snip.png
//! ```
//!
//! Флаги сверены с `spectacle --help` (KDE Plasma 6):
//! `-r/--region` — выделение прямоугольной области, `-b/--background` — снять
//! и выйти без окна Spectacle, `-n/--nonotify` — без всплывающего уведомления,
//! `-o/--output <file>` — сохранить в указанный файл.
//!
//! Если `spectacle` не установлен (GNOME / XFCE / Sway), используется резервный
//! путь — XDG Desktop Portal `org.freedesktop.portal.Screenshot` в интерактивном
//! режиме (`interactive(true)`, `modal(false)`), который показывает системный
//! диалог выделения области.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use image::RgbaImage;

use crate::shared::Shared;

/// Имя бинарника Spectacle в `PATH`.
pub const SPECTACLE_BIN: &str = "spectacle";

/// Имя временного файла снимка области.
pub const TEMP_FILE_NAME: &str = "mst-snip.png";

/// Путь временного файла снимка (`/tmp/mst-snip.png`).
pub fn temp_path() -> PathBuf {
    std::env::temp_dir().join(TEMP_FILE_NAME)
}

/// Аргументы Spectacle для фонового снимка области в `path`.
///
/// Порядок и написание флагов соответствуют `spectacle --help`:
/// `--region`, `--background`, `--nonotify`, `--output <file>`.
pub fn spectacle_args(path: &Path) -> Vec<String> {
    [
        "--region",
        "--background",
        "--nonotify",
        "--output",
        &path.to_string_lossy(),
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect()
}

/// Есть ли `spectacle` в `PATH`.
pub fn spectacle_available() -> bool {
    which(SPECTACLE_BIN)
}

/// Найти исполняемый файл в `PATH` (без внешних крейтов).
pub fn which(bin: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(bin).is_file())
}

/// Снять область экрана через Spectacle и дождаться завершения процесса.
///
/// Возвращает путь к готовому PNG. Если Spectacle вернул ненулевой код или файл
/// не появился (пользователь нажал `Esc` / отменил выделение), возвращается
/// `Err`: вызывающий код в этом случае просто тихо завершает операцию.
pub fn capture_via_spectacle(path: &Path) -> Result<()> {
    // Старый файл удаляем заранее: иначе нельзя отличить «снимок сделан» от
    // «пользователь отменил выделение» (файл остался от прошлого раза).
    let _ = std::fs::remove_file(path);
    let status = std::process::Command::new(SPECTACLE_BIN)
        .args(spectacle_args(path))
        .status()
        .context("запуск spectacle")?;
    if !status.success() {
        return Err(anyhow!(
            "spectacle завершился с {status} (выделение отменено?)"
        ));
    }
    if !path.is_file() {
        return Err(anyhow!("spectacle не создал {}", path.display()));
    }
    Ok(())
}

/// Резервный путь: XDG Desktop Portal `Screenshot` в интерактивном режиме.
///
/// Портал возвращает URI снимка (`file://…`); он копируется в
/// [`temp_path`], чтобы дальше работал тот же код, что и после Spectacle.
pub fn capture_via_portal(path: &Path) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("tokio runtime для портала снимка")?;
    let uri = rt.block_on(async {
        use ashpd::desktop::screenshot::ScreenshotRequest;
        // `interactive(true)` — системный диалог выделения области,
        // `modal(false)` — диалог не блокирует окно MST.
        let request = ScreenshotRequest::default()
            .interactive(true)
            .modal(false)
            .send()
            .await
            .map_err(|e| anyhow!("портал снимка недоступен: {e}"))?;
        let response = request
            .response()
            .map_err(|e| anyhow!("портал снимка отказал: {e}"))?;
        Ok::<String, anyhow::Error>(response.uri().as_str().to_string())
    })?;
    let source = uri_to_path(&uri).ok_or_else(|| anyhow!("портал вернул не файл: {uri}"))?;
    let _ = std::fs::remove_file(path);
    std::fs::copy(&source, path).context("копирование снимка портала")?;
    Ok(())
}

/// `file:///tmp/a%20b.png` → `/tmp/a b.png` (percent-decoding вручную).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let text = String::from_utf8(out).ok()?;
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}

/// Снять область экрана: Spectacle, иначе XDG Screenshot Portal.
///
/// Возвращает путь к PNG; `Err` означает отмену выделения или недоступность
/// обоих способов (сообщение попадает в статус, приложение продолжает работу).
pub fn capture_file() -> Result<PathBuf> {
    let path = temp_path();
    if spectacle_available() {
        // Отмена выделения в Spectacle — не ошибка приложения.
        capture_via_spectacle(&path).map(|()| path)
    } else {
        capture_via_portal(&path).map(|()| path)
    }
}

/// Прочитать PNG в память (`image::open`) и сразу удалить временный файл.
pub fn take_image(path: &Path) -> Result<RgbaImage> {
    let image = image::open(path)
        .with_context(|| format!("чтение снимка {}", path.display()))?
        .into_rgba8();
    // Файл больше не нужен: он удаляется сразу после чтения в память.
    if let Err(e) = std::fs::remove_file(path) {
        tracing::debug!("не удалось удалить {}: {e}", path.display());
    }
    Ok(image)
}

/// Снять область и получить её пиксели (для запущенного экземпляра).
pub fn snip_image() -> Result<RgbaImage> {
    let path = capture_file()?;
    take_image(&path)
}

/// Снять область в фоновом потоке и отправить кадр OCR-воркеру.
///
/// Вызывается из UI (кнопка «Перевести область экрана…»), из трея, по
/// глобальному шорткату и из IPC-команды `snip-translate`.
pub fn spawn_capture(shared: Shared, tx: crate::ocr::SnipFrameSender) {
    let builder = std::thread::Builder::new()
        .name("snip-capture".to_owned())
        .spawn(move || {
            shared.set_status("Снимок области экрана (Spectacle)…");
            shared.wake_ui();
            match snip_image() {
                Ok(image) => {
                    tracing::info!(
                        width = image.width(),
                        height = image.height(),
                        "снимок области получен"
                    );
                    shared.set_status("Снимок области получен — распознавание…");
                    if tx.send(std::sync::Arc::new(image)).is_err() {
                        tracing::warn!("OCR-очередь закрыта — снимок не отправлен");
                    }
                }
                Err(e) => {
                    // Отмена выделения — тихий путь: ни ошибки, ни диалога.
                    let msg = format!("{e:#}");
                    tracing::info!("снимок области не сделан: {msg}");
                    shared.set_status("Снимок области отменён (выделение закрыто)");
                }
            }
            shared.wake_ui();
        });
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток снимка: {e}");
    }
}

/// Загрузить уже готовый файл снимка в фоне и отправить его OCR-воркеру.
///
/// Используется IPC-командой `snip-image <path>`: первый процесс снял область
/// через Spectacle и передал путь запущенному экземпляру (`mst.sock`), который
/// сам читает PNG и удаляет файл.
pub fn spawn_load_image(shared: Shared, tx: crate::ocr::SnipFrameSender, path: PathBuf) {
    let builder = std::thread::Builder::new()
        .name("snip-load".to_owned())
        .spawn(move || {
            match take_image(&path) {
                Ok(image) => {
                    shared.set_status("Снимок области получен — распознавание…");
                    if tx.send(std::sync::Arc::new(image)).is_err() {
                        tracing::warn!("OCR-очередь закрыта — снимок не отправлен");
                    }
                }
                Err(e) => {
                    tracing::warn!("не удалось прочитать снимок: {e:#}");
                    shared.set_status(format!("Снимок области не прочитан: {e}"));
                }
            }
            shared.wake_ui();
        });
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток чтения снимка: {e}");
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Временный файл снимка лежит в `/tmp` и называется `mst-snip.png`.
    #[test]
    fn temp_file_is_tmp_mst_snip_png() {
        let path = temp_path();
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("mst-snip.png")
        );
        assert_eq!(path.parent(), Some(std::path::Path::new("/tmp")));
    }

    /// Флаги Spectacle сверены с `spectacle --help`:
    /// `--region --background --nonotify --output <file>`.
    #[test]
    fn spectacle_flags_match_the_manual() {
        let args = spectacle_args(Path::new("/tmp/mst-snip.png"));
        assert_eq!(
            args,
            vec![
                "--region".to_string(),
                "--background".to_string(),
                "--nonotify".to_string(),
                "--output".to_string(),
                "/tmp/mst-snip.png".to_string(),
            ]
        );
        // Короткие формы этих же флагов из `--help` (-r, -b, -n, -o).
        assert!(args.contains(&"--region".to_string()));
        assert!(args.contains(&"--background".to_string()));
        assert!(args.contains(&"--nonotify".to_string()));
        assert!(args.iter().any(|a| a == "--output"));
    }

    /// URI портала превращается в путь, включая percent-encoding.
    #[test]
    fn portal_uri_is_converted_to_a_path() {
        assert_eq!(
            uri_to_path("file:///tmp/mst-snip.png"),
            Some(PathBuf::from("/tmp/mst-snip.png"))
        );
        assert_eq!(
            uri_to_path("file:///tmp/mst%20shot.png"),
            Some(PathBuf::from("/tmp/mst shot.png"))
        );
        assert_eq!(uri_to_path("https://example.com/a.png"), None);
        assert_eq!(uri_to_path("file://"), None);
    }

    /// `which` находит существующий файл и не находит выдуманный бинарник.
    #[test]
    fn which_finds_only_existing_binaries() {
        // `sh` есть в PATH на любой Linux-системе.
        assert!(which("sh"));
        assert!(!which("mst-definitely-not-a-binary-42"));
    }

    /// Временный файл читается в память и сразу удаляется.
    #[test]
    fn image_is_read_and_the_temp_file_removed() {
        let dir = std::env::temp_dir().join(format!("mst-snip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("каталог");
        let path = dir.join("mst-snip.png");
        image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .expect("PNG записан");
        let image = take_image(&path).expect("снимок читается");
        assert_eq!(image.dimensions(), (4, 3));
        assert!(!path.exists(), "временный файл должен быть удалён");
        // Повторное чтение уже удалённого файла — ошибка, но не паника.
        assert!(take_image(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Отсутствующий файл снимка — ошибка, а не паника.
    #[test]
    fn missing_capture_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("mst-snip-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("каталог");
        let path = dir.join("absent.png");
        assert!(!path.is_file());
        assert!(take_image(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

