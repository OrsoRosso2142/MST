//! MST 0.95 — Mishenkin Screen Translator.
//!
//! Архитектура 0.95 — «фоновый демон по умолчанию + независимые GUI-окна»:
//! * **фоновый демон** (`--daemon`) поднимает `mst.sock`, значок в трее `ksni`
//!   и держит в памяти модели RapidOCR, кэш и воркеры перевода — без окна
//!   `eframe`, поэтому KWin (KDE Plasma 6 Wayland) не усыпляет фоновую работу;
//! * **главное окно** (`--gui`) — отдельный лёгкий процесс: ручной переводчик,
//!   настройки, история, распознанный текст; «Свернуть в трей» выгружает его
//!   целиком, демон при этом продолжает работать;
//! * **окно результата** (`--result-popup`) — самостоятельное компактное окно
//!   «MST — перевод» поверх всех окон, открывается по системному шорткату;
//! * обычный запуск `./MST_0.95` поднимает демон (если он ещё не запущен) и
//!   открывает главное окно; при уже работающем демоне окно просто показывается
//!   командой `show-main`.
//!
//! Настройки и история живут в `~/.config/mst/config.json`, состояние демона
//! для GUI-процессов — в `$XDG_RUNTIME_DIR/mst-state.json`, IPC-сокет —
//! `mst.sock`. Модели RapidOCR скачиваются в `~/.local/share/mst/models/` с
//! проверкой SHA-256.

mod app;
mod autostart;
mod cli;
mod config;
mod daemon;
mod daemon_state;
mod gui;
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

use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

use shared::Command;

/// Сколько ждём, пока только что запущенный демон поднимет `mst.sock`.
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(8);

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,ort=warn,egui=error")),
        )
        .init();

    if cli::wants_autostart() {
        return match autostart::install() {
            Ok(path) => {
                println!("автозапуск установлен: {}", path.display());
                Ok(())
            }
            Err(e) => {
                eprintln!("не удалось установить автозапуск: {e:#}");
                std::process::exit(1);
            }
        };
    }
    if cli::wants_uninstall_autostart() {
        return match autostart::uninstall() {
            Ok(()) => {
                println!("автозапуск удалён (mst.service / mst.desktop)");
                Ok(())
            }
            Err(e) => {
                eprintln!("не удалось удалить автозапуск: {e:#}");
                std::process::exit(1);
            }
        };
    }

    // Сервисные режимы одного бинарника: демон и самостоятельные окна.
    if cli::wants_daemon() {
        return daemon::run();
    }
    if cli::wants_result_popup() {
        return translation_window::run_popup();
    }
    if cli::wants_main_window() {
        return gui::run();
    }

    // Обычный запуск и команды запущенному демону.
    match cli::parse_command() {
        Some(Command::SnipTranslate) => snip_translate(),
        // `--toggle-result-window` и `--hud-move` (0.95.3) — команды демону:
        // окна процесса не открывают, работают без фокуса на окне MST.
        Some(cmd @ (Command::ToggleResultWindow | Command::HudMove)) => {
            send_daemon_command(cmd);
            Ok(())
        }
        Some(Command::Quit) => {
            if ipc::is_alive() {
                ipc::send_command(&Command::Quit);
            }
            Ok(())
        }
        // `./MST_0.95.3`, `--toggle`, `--show-main` — открыть главное окно.
        _ => {
            open_main_window();
            Ok(())
        }
    }
}

/// Отправить команду демону, подняв его при необходимости.
///
/// Используется командами `--toggle-result-window` и `--hud-move`: они должны
/// работать из системного сочетания KDE без открытия окон и без фокуса.
fn send_daemon_command(cmd: Command) {
    ensure_daemon();
    if ipc::send_command(&cmd) {
        tracing::info!(command = cmd.as_str(), "команда передана демону");
    } else {
        tracing::warn!(
            command = cmd.as_str(),
            "демон MST не отвечает по mst.sock — команда не доставлена"
        );
    }
}

/// Снимок области по системному шорткату: демон распознаёт и переводит его,
/// а затем сам открывает окно результата «MST — перевод».
fn snip_translate() -> anyhow::Result<()> {
    // Демон поднимается заранее: пока пользователь выделяет область, модели
    // RapidOCR уже загружаются в память.
    ensure_daemon();
    match snip::capture_file() {
        Ok(path) => {
            if ipc::send_command(&Command::SnipImage(path.clone())) {
                tracing::info!(path = %path.display(), "снимок области передан демону");
            } else {
                tracing::warn!("демон MST не принял снимок области (mst.sock)");
                let _ = std::fs::remove_file(&path);
            }
        }
        // Выделение отменено (Esc) — тихо выходим без окна.
        Err(e) => tracing::info!("снимок области не сделан: {e:#}"),
    }
    Ok(())
}

/// Показать главное окно: демон запускает GUI-процесс либо просит уже
/// открытое окно выйти на передний план (`show-main`).
fn open_main_window() {
    ensure_daemon();
    if !ipc::send_command(&Command::ShowMain) {
        tracing::warn!("не удалось отправить show-main: mst.sock не отвечает");
    }
}

/// Поднять фоновый демон, если он ещё не запущен.
///
/// Демон стартует в собственной группе процессов (`process_group(0)`), поэтому
/// закрытие терминала, из которого запущен MST, его не завершает.
fn ensure_daemon() {
    if ipc::is_alive() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        tracing::warn!("не удалось определить путь к бинарнику MST");
        return;
    };
    let spawned = std::process::Command::new(exe)
        .arg(cli::DAEMON_FLAG)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
    match spawned {
        Ok(child) => tracing::info!(pid = child.id(), "фоновый демон MST запускается"),
        Err(e) => {
            tracing::error!("не удалось запустить фоновый демон: {e}");
            return;
        }
    }
    let started = Instant::now();
    while started.elapsed() < DAEMON_START_TIMEOUT {
        if ipc::is_alive() {
            tracing::info!(
                ms = started.elapsed().as_millis() as u64,
                "mst.sock готов — демон принимает команды"
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    tracing::warn!(
        "демон MST не поднял mst.sock за {DAEMON_START_TIMEOUT:?}"
    );
}
