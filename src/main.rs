//! MST 0.93.1 — Mishenkin Screen Translator.
//!
//! Архитектура 0.93.1 (без постоянного захвата экрана):
//! * **перевод области** — снимок выделения через KDE Spectacle
//!   (`--region --background --nonotify --output /tmp/mst-snip.png`) или
//!   резервный XDG Screenshot Portal, затем RapidOCR и перевод;
//! * **ручной переводчик** — встроен в главное окно;
//! * **RapidOCR** (PP-OCRv4 det + cyrillic/latin rec) скачивается в
//!   `~/.local/share/mst/models/` с проверкой SHA-256.
//!
//! Настройки и история живут в `~/.config/mst/config.json`; IPC-сокет между
//! экземплярами — `mst.sock` (команды `toggle`, `snip-translate`,
//! `snip-image <путь>`, `quit`).

mod app;
mod autostart;
mod cli;
mod config;
mod hotkeys;
mod icon;
mod ipc;
mod ocr;
mod secrets;
mod shared;
mod snip;
mod theme;
mod translate;
mod translation_window;
mod tray;

use std::sync::Arc;

use eframe::egui;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,ort=warn,egui=error")),
        )
        .init();

    if cli::wants_autostart() {
        match autostart::install() {
            Ok(path) => {
                println!("autostart установлен: {}", path.display());
                return Ok(());
            }
            Err(e) => {
                eprintln!("не удалось установить autostart: {e:#}");
                std::process::exit(1);
            }
        }
    }

    let requested = cli::parse_command();

    // `--snip-translate`: сначала снимок области через Spectacle/портал.
    // Если экземпляр уже запущен, готовый файл передаётся ему по IPC
    // (`snip-image <путь>`); иначе этот процесс становится главным окном и
    // переводит снимок сам (версия 0.93.1).
    let mut pending_snip: Option<image::RgbaImage> = None;
    if matches!(requested, Some(shared::Command::SnipTranslate)) {
        match snip::capture_file() {
            Ok(path) => {
                if ipc::is_alive() {
                    let command = shared::Command::SnipImage(path.clone());
                    if ipc::send_command(&command) {
                        tracing::info!(
                            path = %path.display(),
                            "снимок области передан запущенному экземпляру"
                        );
                        std::process::exit(0);
                    }
                    tracing::warn!("IPC-сокет ответил, но снимок передать не удалось");
                }
                match snip::take_image(&path) {
                    Ok(image) => pending_snip = Some(image),
                    Err(e) => {
                        tracing::warn!("снимок области не прочитан: {e:#}");
                        return Ok(());
                    }
                }
            }
            Err(e) => {
                // Выделение отменено (Esc) — тихо выходим без окна.
                tracing::info!("снимок области не сделан: {e:#}");
                return Ok(());
            }
        }
    } else if ipc::is_alive() {
        // Один экземпляр: остальные команды просто передаются запущенной копии.
        let cmd = requested.unwrap_or(shared::Command::ShowHide);
        if ipc::send_command(&cmd) {
            tracing::info!(
                command = cmd.as_str(),
                "команда передана запущенному экземпляру"
            );
        } else {
            tracing::warn!(
                command = cmd.as_str(),
                "IPC-сокет ответил, но команду передать не удалось"
            );
        }
        std::process::exit(0);
    }

    // Значок MST для панели задач / дока (Wayland и X11) и иконка самого файла
    // бинарника. Best-effort: при отсутствии `gio` запуск продолжается.
    icon::install_desktop_icon();
    icon::install_file_icon();

    // Установленный ранее системный шорткат KDE продолжает работать после
    // обновления: путь `Exec=` в mst-snip.desktop обновляется на текущий
    // бинарник (MST_0.91 → MST_0.93.1). Best-effort.
    if let Some(exe) = hotkeys::current_exe_path() {
        hotkeys::refresh_kde_shortcut_exe(&exe);
    }

    // Одноразовая миграция 0.81 → 0.82: уже скачанные модели OCR переносятся
    // из ~/.local/share/screen-translator/models в ~/.local/share/mst/models.
    ocr::models::migrate_legacy_models();

    let store = Arc::new(config::Store::load());
    let cfg = store.snapshot();
    tracing::info!(config = %store.path().display(), "starting mst 0.93.1");

    let shared = shared::Shared::new();
    shared.lock().always_on_top = cfg.ui.always_on_top;

    let secrets = Arc::new(secrets::Secrets::load());
    if std::env::var("MST_SELFTEST").ok().as_deref() == Some("1") {
        let _ = secrets.set("selftest", "value-42");
        let got = secrets.get("selftest");
        tracing::info!(got = ?got, "secret self-test");
        let _ = secrets.delete("selftest");
    }

    // Перевод текста (снимок области / ручной ввод): LRU-кэш и отмена
    // устаревших задач.
    let (job_tx, job_rx) = std::sync::mpsc::channel::<translate::worker::Job>();
    translate::worker::spawn(shared.clone(), store.clone(), secrets.clone(), job_rx);

    // OCR-воркер получает только снимки области (Spectacle/портал).
    let (snip_tx, snip_rx) = std::sync::mpsc::sync_channel::<std::sync::Arc<image::RgbaImage>>(2);
    ocr::spawn(
        shared.clone(),
        store.clone(),
        secrets.clone(),
        snip_rx,
        job_tx.clone(),
    );

    // Первый (или единственный) экземпляр: сразу отдаём снимок в OCR, чтобы
    // перевод появился без дополнительных действий пользователя.
    if let Some(image) = pending_snip {
        let _ = snip_tx.send(Arc::new(image));
    }

    // IPC-сокет, трей и глобальные сочетания (XDG GlobalShortcuts Portal,
    // нативно поддерживаемый KDE Plasma 6 Wayland).
    ipc::serve(shared.clone());
    tray::spawn(shared.clone());
    hotkeys::spawn(shared.clone());

    let window_level = if cfg.ui.always_on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    };

    let window_icon = icon::shared();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("MST")
        .with_app_id(icon::APP_ID)
        .with_inner_size([app::WINDOW_SIZE.0, app::WINDOW_SIZE.1])
        .with_min_inner_size([app::MIN_WINDOW_SIZE.0, app::MIN_WINDOW_SIZE.1])
        .with_resizable(true)
        .with_transparent(true)
        .with_decorations(false)
        .with_window_level(window_level)
        .with_icon(window_icon.clone());
    // Позиция окна сохраняется после перетаскивания (X11; на Wayland
    // композитор игнорирует клиентское позиционирование).
    if let Some((x, y)) = cfg.ui.window_pos {
        viewport = viewport.with_position(egui::pos2(x, y));
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "MST",
        options,
        Box::new({
            let shared = shared.clone();
            let store = store.clone();
            let job_tx = job_tx.clone();
            let secrets = secrets.clone();
            let snip_tx = snip_tx.clone();
            move |cc| {
                Ok(Box::new(app::TranslatorApp::new(
                    cc,
                    shared.clone(),
                    store.clone(),
                    job_tx.clone(),
                    secrets.clone(),
                    snip_tx.clone(),
                )))
            }
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))?;

    Ok(())
}

