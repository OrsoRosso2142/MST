//! Stage 1 prototype for the Wayland screen translator.
//!
//! On top of the Stage 0 capture/overlay work it adds:
//!   * a full-screen region selector, and
//!   * a persisted `~/.config/mst/config.json` holding the portal
//!     `restore_token` plus the selected region in physical stream pixels.
//!
//! Run with `cargo run` (optionally `WINIT_UNIX_BACKEND=x11 cargo run` to test
//! the XWayland fallback mentioned in the spec).

mod app;
mod autostart;
mod capture;
mod cli;
mod config;
mod hotkeys;
mod icon;
mod ipc;
mod manual_translate_window;
mod ocr;
mod secrets;
mod shared;
mod theme;
mod translate;
mod translation_window;
mod tray;

use std::sync::Arc;

use eframe::egui;
use shared::Mode;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,ort=warn,egui=error")),
        )
        .init();

    if std::env::var("WINIT_UNIX_BACKEND").ok().as_deref() == Some("x11") {
        tracing::warn!(
            "WINIT_UNIX_BACKEND=x11: running through XWayland, so fractional-scaling \
             coordinate checks from the spec apply"
        );
    }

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
    // Один экземпляр: если IPC-сокет отвечает, передаём запущенной копии
    // команду (по умолчанию — показать/скрыть окно) и корректно завершаемся,
    // не поднимая второй экземпляр. Флаги `--select-area`, `--overlay`,
    // `--pause` работают и при холодном старте.
    let requested = cli::parse_command();
    if ipc::is_alive() {
        let cmd = requested.unwrap_or(shared::Command::ShowHide);
        if ipc::send_command(cmd) {
            tracing::info!(command = cmd.as_str(), "команда передана запущенному экземпляру");
        } else {
            tracing::warn!(
                command = cmd.as_str(),
                "IPC-сокет ответил, но команду передать не удалось"
            );
        }
        std::process::exit(0);
    }

    // Значок MST для панели задач / дока (Wayland и X11) и иконка самого файла
    // бинарника. Best-effort: при отсутствии `gio` или каталога данных запуск
    // продолжается (версия 0.63.1).
    icon::install_desktop_icon();
    icon::install_file_icon();

    // Одноразовая миграция 0.81 → 0.82: уже скачанные модели OCR переносятся
    // из ~/.local/share/screen-translator/models в ~/.local/share/mst/models.
    ocr::models::migrate_legacy_models();

    let store = Arc::new(config::Store::load());
    let cfg = store.snapshot();
    let force_selection = matches!(requested, Some(shared::Command::SelectArea));
    // `--snip-translate` — одноразовый перевод произвольной области (0.83):
    // при холодном старте сразу открываем режим выделения с затемнением.
    let snip_requested = matches!(requested, Some(shared::Command::SnipTranslate));
    let need_selection = cfg.region.is_none() || force_selection || snip_requested;
    tracing::info!(
        config = %store.path().display(),
        has_restore_token = cfg.restore_token.is_some(),
        need_selection,
        "starting mst"
    );

    let shared = shared::Shared::new();
    shared.set_mode(if need_selection {
        Mode::Selecting
    } else {
        Mode::Running
    });
    shared.lock().always_on_top = cfg.ui.always_on_top;
    if snip_requested {
        shared.start_one_shot_select();
    }
    let overlay_enabled = matches!(requested, Some(shared::Command::ToggleOverlay))
        || std::env::var("MST_OVERLAY").ok().as_deref() == Some("1");
    if overlay_enabled {
        shared.set_overlay_enabled(true);
    }
    if matches!(requested, Some(shared::Command::PauseResume)) {
        shared.set_paused(true);
    }

    let secrets = Arc::new(secrets::Secrets::load());
    if std::env::var("MST_SELFTEST").ok().as_deref() == Some("1") {
        let _ = secrets.set("selftest", "value-42");
        let got = secrets.get("selftest");
        tracing::info!(got = ?got, "secret self-test");
        let _ = secrets.delete("selftest");
    }

    // Translation worker (LRU cache + stale-request cancellation).
    let (job_tx, job_rx) = std::sync::mpsc::channel::<translate::worker::Job>();
    translate::worker::spawn(shared.clone(), store.clone(), secrets.clone(), job_rx);

    // OCR worker (downloads the PP-OCRv4 models on first run).
    let (ocr_tx, ocr_rx) =
        std::sync::mpsc::sync_channel::<std::sync::Arc<image::RgbaImage>>(2);
    // Отдельная очередь кадров разового перевода области (версия 0.83).
    let (snip_tx, snip_rx) =
        std::sync::mpsc::sync_channel::<std::sync::Arc<image::RgbaImage>>(2);
    ocr::spawn(
        shared.clone(),
        store.clone(),
        secrets.clone(),
        ocr_rx,
        snip_rx,
        job_tx.clone(),
    );

    // Kick off the portal + GStreamer capture stack on its own thread.
    capture::start(shared.clone(), store.clone(), ocr_tx, snip_tx);

    // Автозапуск настраивается только явно (`--install-autostart` или
    // переключатель в настройках) — сам при старте он больше не включается.
    // IPC socket, tray and global shortcuts.
    ipc::serve(shared.clone());
    tray::spawn(shared.clone());
    hotkeys::spawn(shared.clone());
    // Пути в уже установленных системных шорткатах обновляются на текущий
    // бинарник (`MST_0.85` → `MST_0.86.1`); назначенные пользователем клавиши
    // не сбрасываются (версия 0.86).
    hotkeys::spawn_refresh_installed();

    let window_level = if cfg.ui.always_on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    };

    // Значок окна: `assets/icon.png` рядом с бинарником или в текущем каталоге,
    // иначе встроенная в бинарник копия (программа не падает без файла).
    let window_icon = icon::shared();

    let viewport = if need_selection {
        let mut builder = egui::ViewportBuilder::default()
            .with_title("MST — выбор области")
            .with_app_id(icon::APP_ID)
            .with_transparent(true)
            .with_decorations(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_icon(window_icon.clone());
        let wayland = std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
            || std::env::var_os("WAYLAND_DISPLAY").is_some();
        if !wayland
            && let (Some((px, py)), Some((sw, sh)), Some(scale)) =
                (cfg.stream_position, cfg.stream_size, cfg.scale)
            && scale > 0.0
        {
            let ppp = scale as f32;
            builder = builder
                .with_fullscreen(false)
                .with_position(egui::pos2(px as f32 / ppp, py as f32 / ppp))
                .with_inner_size([sw as f32 / ppp, sh as f32 / ppp]);
        } else {
            builder = builder.with_fullscreen(true);
        }
        builder
    } else {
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
        // Restore the window position saved after the last drag (X11; on
        // Wayland the compositor ignores client-side positioning).
        if let Some((x, y)) = cfg.ui.window_pos {
            viewport = viewport.with_position(egui::pos2(x, y));
        }
        viewport
    };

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
            move |cc| {
                Ok(Box::new(app::TranslatorApp::new(
                    cc,
                    shared.clone(),
                    store.clone(),
                    job_tx.clone(),
                    secrets.clone(),
                )))
            }
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))?;

    Ok(())
}

