//! Фоновый демон MST — «демон по умолчанию» (версия 0.95).
//!
//! Демон поднимает `mst.sock`, иконку в трее `ksni`, воркеры RapidOCR и
//! перевода и держит их в памяти **без окна `eframe`**. Поэтому KWin (KDE
//! Plasma 6 Wayland) не «усыпляет» фоновую работу, когда главное окно закрыто:
//! снимок области по системному шорткату распознаётся и переводится сразу.
//!
//! Главное окно и окно результата — отдельные лёгкие GUI-процессы
//! (`--gui` / `--result-popup`), которые общаются с демоном по `mst.sock` и
//! читают его состояние из `$XDG_RUNTIME_DIR/mst-state.json`
//! (см. [`crate::daemon_state`]). Закрытие главного окна в трей завершает
//! только GUI-процесс — демон при этом не затрагивается.

use std::process::{Child, Command as ProcessCommand, Stdio};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::Store;
use crate::secrets::Secrets;
use crate::shared::{Command, Shared};
use crate::translate::worker::{Job, JobSender};

/// Как часто демон проверяет очередь команд и готовые переводы.
const TICK: Duration = Duration::from_millis(50);

/// Сколько ждём готовый перевод области, прежде чем считать `snip_active`
/// устаревшим (снимок отменён, OCR не нашёл текст, перевод упал с ошибкой).
const SNIP_TIMEOUT: Duration = Duration::from_secs(60);

/// Дочерние GUI-процессы демона.
#[derive(Default)]
struct Children {
    /// Главное окно (`--gui`).
    main: Option<Child>,
    /// Окно результата перевода (`--result-popup`).
    popup: Option<Child>,
}

impl Children {
    /// Жив ли процесс в слоте (завершившиеся процессы «убираются»).
    fn running(slot: &mut Option<Child>) -> bool {
        let Some(child) = slot.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) => {
                tracing::info!(%status, "GUI-процесс MST завершился");
                *slot = None;
                false
            }
            Err(e) => {
                tracing::warn!("не удалось проверить GUI-процесс: {e}");
                *slot = None;
                false
            }
        }
    }

    /// Завершить все дочерние окна («Закрыть полностью»).
    fn kill_all(&mut self) {
        for slot in [&mut self.main, &mut self.popup] {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}


/// Запустить фоновый демон. Возвращает `Ok(())`, если демон уже работал.
pub fn run() -> anyhow::Result<()> {
    // Один демон на сессию: `mst.sock` — единственный владелец фоновой работы.
    if crate::ipc::is_alive() {
        tracing::info!("демон MST уже запущен — второй экземпляр не нужен");
        return Ok(());
    }

    let shared = Shared::new();
    if !crate::ipc::try_serve(shared.clone()) {
        tracing::warn!("не удалось занять mst.sock — демон уже запущен?");
        return Ok(());
    }
    tracing::info!(
        version = crate::app::VERSION_LABEL,
        "фоновый демон MST запущен (без окна)"
    );

    // Значок MST для панели задач и файла бинарника (best-effort).
    crate::icon::install_desktop_icon();
    crate::icon::install_file_icon();
    // Установленный ранее системный шорткат KDE продолжает работать после
    // обновления: путь `Exec=` обновляется на текущий бинарник.
    if let Some(exe) = crate::hotkeys::current_exe_path() {
        crate::hotkeys::refresh_kde_shortcut_exe(&exe);
    }
    // Одноразовая миграция 0.81 → 0.82 каталога моделей OCR.
    crate::ocr::models::migrate_legacy_models();

    let store = Arc::new(Store::load());
    tracing::info!(config = %store.path().display(), "starting mst daemon");

    let secrets = Arc::new(Secrets::load());

    // Воркер перевода: LRU-кэш, отмена устаревших задач, прокси и ключи.
    let (job_tx, job_rx) = std::sync::mpsc::channel::<Job>();
    crate::translate::worker::spawn(shared.clone(), store.clone(), secrets.clone(), job_rx);

    // OCR-воркер: один прогон на снимок области.
    let (snip_tx, snip_rx) = std::sync::mpsc::sync_channel::<Arc<image::RgbaImage>>(2);
    crate::ocr::spawn(
        shared.clone(),
        store.clone(),
        secrets,
        snip_rx,
        job_tx.clone(),
    );

    // Модели RapidOCR прогреваются сразу: первое нажатие системного шортката
    // в игре не ждёт загрузки ONNX-сессий (версия 0.95).
    shared.request_ocr_warm();

    // Состояние для GUI-процессов, трей и глобальные сочетания.
    crate::daemon_state::spawn_writer(shared.clone());
    crate::tray::spawn(shared.clone(), store.clone());
    crate::hotkeys::spawn(shared.clone());

    Daemon {
        shared,
        store,
        job_tx,
        snip_tx,
        children: Mutex::new(Children::default()),
        snip_started: None,
    }
    .event_loop();
    Ok(())
}


/// Демон: очереди воркеров и дочерние GUI-процессы.
struct Daemon {
    shared: Shared,
    store: Arc<Store>,
    job_tx: JobSender,
    snip_tx: SyncSender<Arc<image::RgbaImage>>,
    children: Mutex<Children>,
    /// Когда начат снимок области (для тайм-аута `snip_active`).
    snip_started: Option<Instant>,
}

impl Daemon {
    /// Цикл демона: команды из `mst.sock` / трея / шорткатов и готовые переводы.
    fn event_loop(mut self) {
        loop {
            for command in self.shared.drain_commands() {
                self.handle(command);
            }
            self.watch_result();
            self.sync_result_window_visibility();
            std::thread::sleep(TICK);
        }
    }

    /// Выполнить команду (IPC-сокет, трей, глобальные сочетания).
    fn handle(&mut self, command: Command) {
        match command {
            // Левый клик по значку в трее, `--toggle` и `./MST_0.95`:
            // открыть/показать главное окно.
            Command::ShowHide | Command::ShowMain => self.show_main_window(),
            Command::SnipTranslate => self.start_snip(),
            Command::SnipImage(path) => {
                tracing::info!(path = %path.display(), "снимок области получен по IPC");
                self.shared.lock().snip_active = true;
                self.snip_started = Some(Instant::now());
                self.shared.set_status("Снимок области получен — распознавание…");
                crate::snip::spawn_load_image(self.shared.clone(), self.snip_tx.clone(), path);
            }
            Command::TranslateText(text) => {
                // Ручной перевод не связан со снимком области.
                self.shared.lock().snip_active = false;
                self.snip_started = None;
                if self.job_tx.send(Job::TranslateText(text)).is_err() {
                    self.shared.set_manual_error("канал перевода закрыт");
                }
            }
            Command::Check => {
                let _ = self.job_tx.send(Job::Check);
            }
            Command::CheckProxy => {
                let _ = self.job_tx.send(Job::CheckProxy);
            }
            Command::OcrRetry => {
                self.shared.request_ocr_retry();
                self.shared.request_ocr_warm();
            }
            Command::ConfigureShortcuts => self.shared.request_configure_shortcuts(),
            Command::CopyDone => self.shared.lock().copy_pending = false,
            // Окно результата и режим «Двигать HUD».
            Command::ToggleResultWindow => self.toggle_result_window(),
            Command::HudMove => self.toggle_hud_move(),
            Command::Quit => self.quit_all(),
        }
    }

    /// Снимок области экрана (Spectacle / XDG-портал) → OCR → перевод.
    fn start_snip(&mut self) {
        {
            let mut s = self.shared.lock();
            s.snip_active = true;
            s.status = "Снимок области экрана…".to_owned();
        }
        self.snip_started = Some(Instant::now());
        crate::snip::spawn_capture(self.shared.clone(), self.snip_tx.clone());
    }

    /// `--toggle-result-window`: показать или скрыть окно результата.
    ///
    /// Это команда «только видимость»: текст не передаётся, окно показывает
    /// последний перевод (или заглушку «Ожидание перевода…»). Настройку
    /// `ui.translation_window` меняет GUI (кнопка «Окно перевода»), чтобы она
    /// оставалась «открывать ли окно при новом переводе».
    fn toggle_result_window(&mut self) {
        let running = {
            let mut children = self
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Children::running(&mut children.popup)
        };
        if running {
            let mut children = self
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(mut child) = children.popup.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.shared.lock().result_window_visible = false;
            self.shared.set_status("Окно перевода скрыто");
            tracing::info!("окно результата закрыто по команде --toggle-result-window");
        } else {
            self.show_result_popup(false);
            self.shared.lock().result_window_visible = true;
            self.shared.set_status("Окно перевода показано");
            tracing::info!("окно результата открыто по команде --toggle-result-window");
        }
        self.shared.bump_hud_seq();
        self.shared.wake_ui();
    }

    /// `--hud-move`: переключить режим «Двигать HUD» (сквозной клик).
    ///
    /// Флаг `ui.result_window_passthrough` общий для трея, кнопки тулбара и
    /// кнопки «Закрепить» в окне перевода. Сквозной клик меняется только вручную
    /// (0.95.7): автоматического возврата по таймеру или после перетаскивания
    /// нет. В режиме перемещения (`false`) окно результата при необходимости
    /// открывается, чтобы его можно было перетащить за козырёк.
    fn toggle_hud_move(&mut self) {
        let mut next = false;
        let result = self.store.update(|c| {
            c.ui.result_window_passthrough = !c.ui.result_window_passthrough;
            next = c.ui.result_window_passthrough;
        });
        match result {
            Ok(()) => {
                tracing::info!(
                    passthrough = next,
                    reason = "ipc",
                    "режим «Двигать HUD» переключён командой"
                );
                self.shared.set_status(if next {
                    "Окно перевода закреплено (сквозной клик включён)"
                } else {
                    "Двигать HUD: перетащите окно за козырёк, затем нажмите «Закрепить»"
                });
                if !next {
                    // Входим в режим перемещения — окно должно быть на экране.
                    let running = {
                        let mut children = self
                            .children
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        Children::running(&mut children.popup)
                    };
                    if !running {
                        self.show_result_popup(false);
                    }
                }
            }
            Err(e) => tracing::warn!("режим «Двигать HUD» не сохранён: {e:#}"),
        }
        self.shared.bump_hud_seq();
        self.shared.wake_ui();
    }

    /// Синхронизировать «окно результата открыто» с реальным дочерним
    /// процессом (крестик `×`, падение процесса, `--toggle-result-window`).
    fn sync_result_window_visibility(&self) {
        let running = {
            let mut children = self
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Children::running(&mut children.popup)
        };
        let mut state = self.shared.lock();
        if state.result_window_visible != running {
            state.result_window_visible = running;
        }
    }

    /// Готовый перевод: окно результата «MST — перевод» поверх всех окон и
    /// копирование в буфер обмена (если включено).
    fn watch_result(&mut self) {
        if !self.shared.take_result_ready() {
            return;
        }
        let from_snip = {
            let mut s = self.shared.lock();
            let from_snip = s.snip_active
                && self
                    .snip_started
                    .is_some_and(|started| started.elapsed() < SNIP_TIMEOUT);
            s.snip_active = false;
            from_snip
        };
        self.snip_started = None;
        if !from_snip {
            return;
        }
        let cfg = self.store.snapshot();
        if cfg.ui.auto_copy_result {
            let has_text = {
                let s = self.shared.lock();
                s.translation
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty())
            };
            if has_text {
                // Копирует окно MST (у GUI-процесса есть соединение с Wayland,
                // чтобы владеть буфером обмена).
                self.shared.lock().copy_pending = true;
            }
        }
        // Настройка `ui.translation_window` = «открывать окно при новом
        // переводе». Если она выключена, окно само не появляется —
        // его можно показать кнопкой «Окно перевода» или `--result-popup`.
        if cfg.ui.translation_window {
            // Новый перевод области: окно пересоздаётся и гарантированно
            // выходит поверх игры на Wayland/KWin (0.97.3).
            self.show_result_popup(true);
            self.shared.lock().result_window_visible = true;
        }
        self.shared.bump_hud_seq();
    }

    /// Открыть (или вывести на передний план) главное окно MST.
    fn show_main_window(&self) {
        let mut children = self
            .children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if Children::running(&mut children.main) {
            drop(children);
            // Окно уже открыто — просим его выйти на передний план.
            self.shared.bump_main_focus();
            return;
        }
        match spawn_window(crate::gui::MAIN_WINDOW_FLAG) {
            Ok(child) => {
                tracing::info!(pid = child.id(), "главное окно MST запущено");
                children.main = Some(child);
            }
            Err(e) => tracing::error!("не удалось запустить главное окно: {e}"),
        }
    }

    /// Открыть (или обновить) самостоятельное окно результата перевода.
    ///
    /// `from_snip` — перевод пришёл из нового снимка области. В этом случае
    /// (0.97.3) уже открытое окно **пересоздаётся**: на Wayland (KWin, Plasma 6)
    /// у давно открытого фонового окна нет токена активации от композитора,
    /// поэтому `ViewportCommand::Focus` игнорируется и перевод остаётся скрытым
    /// под игрой. Свежесозданное окно KWin выводит поверх активного окна игры,
    /// поэтому новый перевод сразу появляется на переднем плане.
    ///
    /// Показ последнего перевода без нового снимка (`--toggle-result-window`,
    /// вход в режим перемещения HUD) окно не пересоздаёт: достаточно попросить
    /// его выйти вперёд.
    fn show_result_popup(&self, from_snip: bool) {
        let passthrough = self.store.snapshot().ui.result_window_passthrough;
        let mut children = self
            .children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let running = Children::running(&mut children.popup);
        if running {
            if should_recreate_result_popup(running, from_snip, passthrough) {
                // Свежий перевод должен попасть в `mst-state.json` до старта
                // нового процесса: иначе новое окно на первом кадре показало бы
                // прошлый перевод.
                crate::daemon_state::write_now(&self.shared);
                if let Some(mut child) = children.popup.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                tracing::info!(
                    from_snip,
                    "окно результата перезапущено: перевод выводится поверх игры"
                );
            } else {
                drop(children);
                // Окно уже открыто: оно само перечитает перевод и выйдет вперёд.
                self.shared.bump_result_focus();
                return;
            }
        } else {
            // Окно ещё не запущено — состояние публикуем сразу, чтобы первый
            // кадр нового процесса уже показывал свежий перевод.
            crate::daemon_state::write_now(&self.shared);
        }
        match spawn_window(crate::translation_window::POPUP_FLAG) {
            Ok(child) => {
                tracing::info!(pid = child.id(), "окно результата MST запущено");
                children.popup = Some(child);
            }
            Err(e) => tracing::error!("не удалось запустить окно результата: {e}"),
        }
    }

    /// «Закрыть полностью»: дочерние окна, сокет и полное завершение.
    fn quit_all(&mut self) -> ! {
        tracing::info!("MST: полный выход — дочерние окна завершаются");
        {
            let mut children = self
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            children.kill_all();
        }
        let _ = std::fs::remove_file(crate::ipc::socket_path());
        let _ = std::fs::remove_file(crate::daemon_state::state_path());
        std::process::exit(0);
    }
}

/// Запустить дочерний GUI-процесс этого же бинарника с флагом `flag`.
fn spawn_window(flag: &str) -> std::io::Result<Child> {
    let exe = std::env::current_exe()?;
    ProcessCommand::new(exe)
        .arg(flag)
        .stdin(Stdio::null())
        .spawn()
}

/// Пересоздавать ли уже открытое окно результата (версия 0.97.3).
///
/// На Wayland (KWin, KDE Plasma 6) клиент не может сам вывести своё окно на
/// передний план: активацию выдаёт композитор по свежему окну, поэтому у давно
/// открытого фонового окна `ViewportCommand::Focus` игнорируется и перевод
/// остаётся под игрой. Новый процесс `--result-popup` создаёт новое окно, и
/// KWin показывает его поверх активного окна игры.
///
/// * окно ещё не запущено — пересоздавать нечего, процесс просто запускается;
/// * новый перевод области (`from_snip`) — пересоздаём **всегда**: именно этот
///   случай раньше оставлял перевод скрытым под игрой;
/// * закреплённый игровой HUD (`ui.result_window_passthrough`) пользователь не
///   тащит и не настраивает — его тоже можно безопасно пересоздать;
/// * показ последнего перевода без нового снимка (`--toggle-result-window`,
///   вход в режим перемещения HUD) — только фокус, иначе перетаскивание окна
///   обрывалось бы на ровном месте.
pub fn should_recreate_result_popup(popup_running: bool, from_snip: bool, passthrough: bool) -> bool {
    if !popup_running {
        return false;
    }
    from_snip || passthrough
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Новый перевод области пересоздаёт окно результата (0.97.3): только так
    /// на Wayland/KWin окно гарантированно оказывается поверх игры, потому что
    /// `Focus` у уже открытого фонового окна композитор игнорирует.
    #[test]
    fn new_snip_translation_recreates_the_result_window() {
        // Окна ещё нет — пересоздавать нечего, процесс просто запускается.
        assert!(!should_recreate_result_popup(false, true, false));
        assert!(!should_recreate_result_popup(false, false, false));
        assert!(!should_recreate_result_popup(false, false, true));
        // Окно открыто и пришёл новый перевод области — пересоздаём.
        assert!(should_recreate_result_popup(true, true, false));
        assert!(should_recreate_result_popup(true, true, true));
        // Закреплённый HUD (сквозной клик) тоже пересоздаётся: пользователь его
        // не тащит, окно не должно оставаться под игрой.
        assert!(should_recreate_result_popup(true, false, true));
        // Показ последнего перевода без нового снимка — только фокус.
        assert!(!should_recreate_result_popup(true, false, false));
    }

    /// Уже открытое окно без нового перевода остаётся жить: демон просит его
    /// выйти вперёд, а не перезапускает процесс (0.97.3).
    #[test]
    fn focus_keeps_the_existing_result_window() {
        let shared = Shared::new();
        assert_eq!(shared.lock().result_focus_seq, 0);
        // Ветка «только фокус» — это счётчик запросов, окно не пересоздаётся.
        shared.bump_result_focus();
        assert_eq!(shared.lock().result_focus_seq, 1);
        assert!(!should_recreate_result_popup(true, false, false));
    }

    /// Флаг окна результата — `--result-popup`: новый процесс после
    /// пересоздания запускается именно с ним.
    #[test]
    fn recreated_popup_uses_the_result_popup_flag() {
        assert_eq!(crate::translation_window::POPUP_FLAG, "--result-popup");
        assert_eq!(crate::cli::RESULT_POPUP_FLAG, "--result-popup");
    }
}
