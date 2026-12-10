//! Общее состояние между фоновыми потоками и GUI.
//!
//! В версии 0.91 у MST больше нет постоянного захвата экрана: состояние хранит
//! только текст (OCR снимка области), перевод, историю и ручной переводчик.
//! Фоновые потоки — OCR, перевода, слушатель IPC-сокета `mst.sock`, трей и
//! XDG GlobalShortcuts Portal — пишут сюда, а GUI читает данные каждый кадр.
//!
//! Горячие пути (поколения задач перевода, `egui::Context`) вынесены в
//! отдельные атомики/слоты, поэтому проверки «задача ещё актуальна» и
//! «разбудить окно» не берут мьютекс состояния.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

/// Cloneable handle to the shared state (a reference-counted mutex).
#[derive(Clone)]
pub struct Shared {
    state: Arc<Mutex<State>>,
    /// Будит поток глобальных шорткатов для открытия системного диалога
    /// настройки сочетаний (`ConfigureShortcuts`).
    configure_shortcuts: Arc<tokio::sync::Notify>,
    /// Монотонное поколение последней задачи перевода (снимок области, ручной
    /// ввод, проверка подключения/прокси): устаревшая задача не перезаписывает
    /// результат.
    manual_task: Arc<AtomicU64>,
    /// Ссылка на `egui::Context` главного окна (появляется после первого кадра).
    ///
    /// Через неё любой фоновый поток — слушатель IPC-сокета `mst.sock`, портал
    /// глобальных сочетаний, трей, поток снимка области — немедленно будит UI
    /// методом [`Shared::wake_ui`], поэтому команда выполняется сразу, даже
    /// если окно скрыто в трее и само не перерисовывается.
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
}

/// Команды трея, глобальных сочетаний и IPC-сокета.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Command {
    /// Показать или скрыть главное окно (в архитектуре 0.95 демон трактует
    /// команду как «открыть/показать главное окно»).
    ShowHide,
    /// Открыть (или вывести на передний план) главное окно MST — `show-main`.
    ShowMain,
    /// Снять область экрана (Spectacle / портал) и перевести её.
    SnipTranslate,
    /// Готовый файл снимка области от другого экземпляра MST
    /// (`--snip-translate` в отдельном процессе): запущенный экземпляр сам
    /// читает PNG, удаляет файл и переводит его.
    SnipImage(PathBuf),
    /// Перевести текст из ручного переводчика (`translate-text "<json>"`).
    TranslateText(String),
    /// Проверить подключение выбранного движка перевода.
    Check,
    /// Проверить прокси.
    CheckProxy,
    /// Повторить инициализацию OCR (кнопка «Повторить»).
    OcrRetry,
    /// Открыть системный диалог настройки глобальных сочетаний XDG-портала.
    ConfigureShortcuts,
    /// Готовый перевод скопирован в буфер обмена GUI-процессом.
    CopyDone,
    /// Показать / скрыть окно результата перевода без передачи текста
    /// (`--toggle-result-window`, версия 0.95.3).
    ToggleResultWindow,
    /// Переключить режим «Двигать HUD» (сквозной клик) окна перевода
    /// (`--hud-move`, версия 0.95.3).
    HudMove,
    /// Выход.
    Quit,
}

impl Command {
    /// Разобрать строку из IPC-сокета / командной строки.
    ///
    /// Формат: `snip-image /tmp/mst-snip.png` (путь через пробел),
    /// `translate-text "<json-строка>"` либо имя команды без аргументов —
    /// `toggle`, `show-main`, `snip-translate`, `check`, `check-proxy`,
    /// `ocr-retry`, `configure-shortcuts`, `copy-done`, `quit`.
    pub fn parse(s: &str) -> Option<Command> {
        let s = s.trim();
        if let Some(path) = s.strip_prefix("snip-image ") {
            let path = path.trim().trim_matches('"');
            if path.is_empty() {
                return None;
            }
            return Some(Command::SnipImage(PathBuf::from(path)));
        }
        if let Some(payload) = s.strip_prefix("translate-text ") {
            // Текст кодируется JSON-строкой: так по сокету безопасно
            // передаются переносы строк, кавычки и юникод.
            let text: String = serde_json::from_str(payload.trim()).ok()?;
            if text.is_empty() {
                return None;
            }
            return Some(Command::TranslateText(text));
        }
        match s {
            "toggle" | "show-hide" => Some(Command::ShowHide),
            "show-main" => Some(Command::ShowMain),
            "snip-translate" => Some(Command::SnipTranslate),
            "check" => Some(Command::Check),
            "check-proxy" => Some(Command::CheckProxy),
            "ocr-retry" => Some(Command::OcrRetry),
            "configure-shortcuts" => Some(Command::ConfigureShortcuts),
            "copy-done" => Some(Command::CopyDone),
            "toggle-result-window" => Some(Command::ToggleResultWindow),
            "hud-move" => Some(Command::HudMove),
            "quit" => Some(Command::Quit),
            _ => None,
        }
    }

    /// Имя команды для логов и подсказок.
    pub fn as_str(&self) -> &'static str {
        match self {
            Command::ShowHide => "toggle",
            Command::ShowMain => "show-main",
            Command::SnipTranslate => "snip-translate",
            Command::SnipImage(_) => "snip-image",
            Command::TranslateText(_) => "translate-text",
            Command::Check => "check",
            Command::CheckProxy => "check-proxy",
            Command::OcrRetry => "ocr-retry",
            Command::ConfigureShortcuts => "configure-shortcuts",
            Command::CopyDone => "copy-done",
            Command::ToggleResultWindow => "toggle-result-window",
            Command::HudMove => "hud-move",
            Command::Quit => "quit",
        }
    }

    /// Строка для отправки по IPC-сокету (с путём для `SnipImage` и
    /// JSON-строкой для `TranslateText`).
    pub fn to_wire(&self) -> String {
        match self {
            // Путь отделяется пробелом; кавычки вокруг пути не нужны, так как
            // он занимает всю остальную строку.
            Command::SnipImage(path) => format!("snip-image {}", path.display()),
            Command::TranslateText(text) => match serde_json::to_string(text) {
                Ok(json) => format!("translate-text {json}"),
                Err(_) => Command::ShowHide.to_wire(),
            },
            other => other.as_str().to_string(),
        }
    }
}

/// A recognised text line (image-local physical px).
#[derive(Clone, Debug)]
pub struct TextLine {
    pub text: String,
    pub conf: f32,
    pub rect: [i32; 4],
}

/// Several lines merged into a paragraph.
#[derive(Clone, Debug)]
pub struct Paragraph {
    pub text: String,
    pub rect: [i32; 4],
}

/// One completed translation (newest entries are at the front of the list).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryEntry {
    pub source: String,
    pub translation: String,
    pub engine: String,
    pub cached: bool,
}

/// The actual state guarded by [`Shared`].
pub struct State {
    /// Human-readable status line shown in the GUI.
    pub status: String,
    /// Error of the last operation (снимок, OCR, перевод), если была.
    pub error: Option<String>,
    /// Whether the window is currently pinned on top of other windows.
    pub always_on_top: bool,
    /// Latest OCR result of the last screenshot (garbage-filtered).
    pub ocr_lines: Vec<TextLine>,
    /// Merged paragraphs from the latest OCR run.
    pub ocr_paragraphs: Vec<Paragraph>,
    /// OCR subsystem status line.
    pub ocr_status: String,
    /// Запрос на повторную инициализацию OCR (кнопка «Повторить»).
    pub ocr_retry: bool,
    /// Latest translation (screen shot or manual input) — для окна результата.
    pub translation: Option<String>,
    /// Engine that produced the latest translation.
    pub translation_engine: String,
    /// Translation subsystem status line (включая проверку подключения/прокси).
    pub translation_status: String,
    /// Translation error, if any.
    pub translation_error: Option<String>,
    /// Whether a translation request is currently in flight.
    pub translating: bool,
    /// Token of the task that owns [`State::translating`].
    pub translating_task: Option<u64>,
    /// Поколение последней задачи перевода текста (снимок/ручной ввод).
    pub manual_generation: u64,
    /// Translation history, newest first.
    pub history: Vec<HistoryEntry>,
    /// Pending control commands (tray / global shortcuts / CLI socket).
    pub commands: Vec<Command>,
    /// Одноразовый запрос открыть системный диалог настройки глобальных
    /// сочетаний клавиш XDG-портала.
    pub configure_shortcuts: bool,
    /// Одноразовый запрос вывода окна результата на передний план.
    pub translation_focus: bool,
    /// Готовый перевод появился — если главное окно скрыто в трее, UI
    /// показывает компактное окно «MST — перевод».
    pub result_ready: bool,
    /// Одноразовый запрос вывести главное окно на передний план (демон →
    /// GUI-процесс главного окна, версия 0.95).
    pub main_focus: bool,
    /// Разовый прогрев OCR: демон просит воркер загрузить модели в память
    /// сразу при старте, не дожидаясь первого снимка области (0.95).
    pub ocr_warm: bool,
    /// Готовый перевод области нужно скопировать в буфер обмена (делает
    /// GUI-процесс окна результата, у которого есть соединение с Wayland).
    pub copy_pending: bool,
    /// Счётчик запросов фокуса окна результата (демон → GUI-процессы, 0.95).
    pub result_focus_seq: u64,
    /// Счётчик запросов фокуса главного окна (демон → GUI-процесс, 0.95).
    pub main_focus_seq: u64,
    /// Окно результата перевода реально открыто сейчас (демон → GUI, 0.95.3).
    ///
    /// Отдельно от настройки `cfg.ui.translation_window` («открывать ли окно
    /// автоматически при новом переводе»): кнопка «Окно перевода» в тулбаре
    /// показывает фактическое состояние окна.
    pub result_window_visible: bool,
    /// Счётчик запросов немедленной перерисовки окна результата
    /// (`--hud-move`, `--toggle-result-window`, версия 0.95.3).
    pub hud_seq: u64,
    /// Идёт снимок области / распознавание / перевод (кнопка и статус).
    pub snip_active: bool,
    /// Исходный текст для перевода (OCR снимка или ввод пользователя).
    pub manual_source: String,
    /// Готовый перевод (общее поле перевода главного окна).
    pub manual_result: Option<String>,
    /// Строка состояния перевода: ожидание / идёт перевод / готово / ошибка.
    pub manual_status: String,
    /// Ошибка перевода, если была.
    pub manual_error: Option<String>,
    /// Идёт ли сейчас перевод текста.
    pub manual_translating: bool,
    /// Владелец флага [`State::manual_translating`] (номер задачи воркера).
    pub manual_task: Option<u64>,
    /// Время последнего изменения текста (автоперевод через 1.5 с).
    pub manual_last_edit: Option<Instant>,
    /// Текст, который уже был отправлен на перевод.
    pub manual_last_request: Option<String>,
    /// Время последнего автоматического запроса (ограничение частоты).
    pub manual_last_auto_request: Option<Instant>,
    /// До какого момента автоперевод на паузе после `HTTP 429`.
    pub manual_cooldown_until: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            status: "готов".to_owned(),
            error: None,
            always_on_top: true,
            ocr_lines: Vec::new(),
            ocr_paragraphs: Vec::new(),
            ocr_status: "ожидание".to_owned(),
            ocr_retry: false,
            translation: None,
            translation_engine: String::new(),
            translation_status: "ожидание".to_owned(),
            translation_error: None,
            translating: false,
            translating_task: None,
            manual_generation: 0,
            history: Vec::new(),
            commands: Vec::new(),
            configure_shortcuts: false,
            translation_focus: false,
            result_ready: false,
            main_focus: false,
            ocr_warm: false,
            copy_pending: false,
            result_focus_seq: 0,
            main_focus_seq: 0,
            result_window_visible: false,
            hud_seq: 0,
            snip_active: false,
            manual_source: String::new(),
            manual_result: None,
            manual_status: "ожидание".to_owned(),
            manual_error: None,
            manual_translating: false,
            manual_task: None,
            manual_last_edit: None,
            manual_last_request: None,
            manual_last_auto_request: None,
            manual_cooldown_until: None,
        }
    }
}


impl Shared {
    /// Create a fresh shared state handle.
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            configure_shortcuts: Arc::new(tokio::sync::Notify::new()),
            manual_task: Arc::new(AtomicU64::new(0)),
            egui_ctx: Arc::new(Mutex::new(None)),
        }
    }

    /// Lock and access the state.
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Сохранить `egui::Context` главного окна (вызывается после первого кадра).
    pub fn set_egui_ctx(&self, ctx: egui::Context) {
        let mut slot = self
            .egui_ctx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(ctx);
        }
    }

    /// Известен ли уже `egui::Context` (UI успел показать первый кадр).
    pub fn has_egui_ctx(&self) -> bool {
        self.egui_ctx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    /// Разбудить UI: попросить немедленную перерисовку главного окна.
    ///
    /// Возвращает `true`, если контекст уже известен (запрос отправлен).
    /// Используется фоновыми потоками (IPC, портал сочетаний, трей, снимок
    /// области), чтобы команда выполнялась сразу, без ожидания кадра.
    pub fn wake_ui(&self) -> bool {
        let ctx = self
            .egui_ctx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match ctx {
            Some(ctx) => {
                ctx.request_repaint();
                true
            }
            None => false,
        }
    }

    /// Update the status line.
    pub fn set_status(&self, msg: impl Into<String>) {
        self.lock().status = msg.into();
    }

    /// Publish a finished OCR result.
    pub fn set_ocr_result(&self, lines: Vec<TextLine>, paragraphs: Vec<Paragraph>) {
        let mut s = self.lock();
        s.ocr_lines = lines;
        s.ocr_paragraphs = paragraphs;
    }

    /// Update the OCR status line.
    pub fn set_ocr_status(&self, msg: impl Into<String>) {
        self.lock().ocr_status = msg.into();
    }

    /// Попросить OCR-воркер повторить инициализацию (кнопка «Повторить»).
    pub fn request_ocr_retry(&self) {
        self.lock().ocr_retry = true;
    }

    /// Забрать запрос повтора (одноразовый флаг).
    pub fn take_ocr_retry(&self) -> bool {
        std::mem::take(&mut self.lock().ocr_retry)
    }


    /// Update the translation status line (clears any previous error).
    pub fn set_translation_status(&self, msg: impl Into<String>) {
        let mut s = self.lock();
        s.translation_status = msg.into();
        s.translation_error = None;
    }

    /// Record a translation error.
    pub fn set_translation_error(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::warn!("translation error: {msg}");
        let mut s = self.lock();
        s.translation_error = Some(msg);
        s.translation_status = "ошибка".to_owned();
    }

    /// Строка состояния перевода текста (сбрасывает прошлую ошибку).
    pub fn set_manual_status(&self, msg: impl Into<String>) {
        let mut s = self.lock();
        s.manual_status = msg.into();
        s.manual_error = None;
    }

    /// Записать ошибку перевода текста.
    pub fn set_manual_error(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::warn!("translation error: {msg}");
        let mut s = self.lock();
        s.manual_error = Some(msg);
        s.manual_status = "ошибка".to_owned();
    }

    /// Пауза перед следующими автоматическими запросами (после `HTTP 429`).
    pub fn start_manual_cooldown(&self, pause: std::time::Duration) {
        let mut s = self.lock();
        s.manual_cooldown_until = Some(Instant::now() + pause);
    }

    /// Push an entry onto the translation history (bounded to 200).
    pub fn push_history(&self, source: String, translation: String, engine: String, cached: bool) {
        let mut s = self.lock();
        s.history.insert(
            0,
            HistoryEntry {
                source,
                translation,
                engine,
                cached,
            },
        );
        s.history.truncate(200);
    }

    /// Queue a control command and wake the UI immediately.
    pub fn push_command(&self, cmd: Command) {
        self.lock().commands.push(cmd);
        // Команда приходит из фонового потока: без пробуждения окно,
        // скрытое в трее, не перерисовалось бы само.
        self.wake_ui();
    }

    /// Take all queued control commands.
    pub fn drain_commands(&self) -> Vec<Command> {
        std::mem::take(&mut self.lock().commands)
    }

    /// Забрать одноразовый флаг «показать окно результата».
    pub fn take_result_ready(&self) -> bool {
        std::mem::take(&mut self.lock().result_ready)
    }

    /// Попросить главное окно выйти на передний план (демон → GUI, 0.95).
    pub fn request_main_focus(&self) {
        self.lock().main_focus = true;
        self.wake_ui();
    }

    /// Забрать запрос фокуса главного окна (одноразовый).
    pub fn take_main_focus(&self) -> bool {
        std::mem::take(&mut self.lock().main_focus)
    }

    /// Попросить OCR-воркер загрузить модели в память сразу (0.95).
    pub fn request_ocr_warm(&self) {
        self.lock().ocr_warm = true;
    }

    /// Забрать запрос прогрева OCR (одноразовый флаг).
    pub fn take_ocr_warm(&self) -> bool {
        std::mem::take(&mut self.lock().ocr_warm)
    }

    /// Отметить запрос фокуса окна результата для GUI-процессов (0.95).
    pub fn bump_result_focus(&self) {
        let mut s = self.lock();
        s.result_focus_seq = s.result_focus_seq.wrapping_add(1);
    }

    /// Отметить запрос фокуса главного окна для GUI-процесса (0.95).
    pub fn bump_main_focus(&self) {
        let mut s = self.lock();
        s.main_focus_seq = s.main_focus_seq.wrapping_add(1);
    }

    /// Попросить окно результата немедленно перерисоваться (0.95.3).
    ///
    /// Команды `--hud-move` и `--toggle-result-window` приходят в демон из
    /// другого процесса; окно узнаёт о них через снимок состояния
    /// (`mst-state.json`) и должно перерисоваться сразу, не дожидаясь
    /// следующего 200-мс кадра.
    pub fn bump_hud_seq(&self) {
        let mut s = self.lock();
        s.hud_seq = s.hud_seq.wrapping_add(1);
    }

    /// Попросить вывести окно результата на передний план.
    pub fn request_translation_focus(&self) {
        self.lock().translation_focus = true;
        self.wake_ui();
    }

    /// Забрать запрос фокуса окна результата (одноразовый).
    pub fn take_translation_focus(&self) -> bool {
        std::mem::take(&mut self.lock().translation_focus)
    }

    /// Попросить открыть системный диалог настройки глобальных шорткатов.
    pub fn request_configure_shortcuts(&self) {
        self.lock().configure_shortcuts = true;
        self.configure_shortcuts.notify_one();
    }

    /// Забрать запрос настройки шорткатов (одноразовый флаг).
    pub fn take_configure_shortcuts(&self) -> bool {
        std::mem::take(&mut self.lock().configure_shortcuts)
    }

    /// Дождаться запроса настройки шорткатов портала.
    pub async fn wait_configure_shortcuts(&self) {
        loop {
            if self.take_configure_shortcuts() {
                return;
            }
            self.configure_shortcuts.notified().await;
        }
    }

    /// Короткий хелпер: идёт ли сейчас перевод.
    pub fn translating(&self) -> bool {
        self.lock().translating
    }

    /// Поколение новой задачи перевода текста (снимок области / ручной ввод).
    pub fn next_manual_task(&self) -> u64 {
        let mut state = self.lock();
        state.manual_generation = state.manual_generation.saturating_add(1);
        let task = state.manual_generation;
        self.manual_task.store(task, Ordering::Release);
        task
    }

    /// Является ли `task` самой новой задачей перевода текста.
    pub fn is_current_manual_task(&self, task: u64) -> bool {
        self.manual_task.load(Ordering::Acquire) == task
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Команды трея/CLI/IPC: имена и путь снимка (версия 0.91).
    #[test]
    fn commands_roundtrip_over_the_wire() {
        for cmd in [
            Command::ShowHide,
            Command::ShowMain,
            Command::SnipTranslate,
            Command::Check,
            Command::CheckProxy,
            Command::OcrRetry,
            Command::ConfigureShortcuts,
            Command::CopyDone,
            Command::ToggleResultWindow,
            Command::HudMove,
            Command::Quit,
        ] {
            assert_eq!(Command::parse(&cmd.to_wire()), Some(cmd.clone()));
            assert_eq!(Command::parse(cmd.as_str()), Some(cmd.clone()));
        }
        let image = Command::SnipImage(PathBuf::from("/tmp/mst-snip.png"));
        assert_eq!(image.to_wire(), "snip-image /tmp/mst-snip.png");
        assert_eq!(Command::parse(&image.to_wire()), Some(image));
        // Пустой путь и мусор не разбираются.
        assert_eq!(Command::parse("snip-image   "), None);
        assert_eq!(Command::parse("nonsense"), None);
        assert_eq!(Command::parse(""), None);
    }

    /// Ручной перевод из GUI-процесса передаётся демону JSON-строкой:
    /// переносы строк и кавычки не ломают протокол (версия 0.95).
    #[test]
    fn translate_text_roundtrips_through_json() {
        let text = "Привет, \"мир\"!\nВторая строка".to_string();
        let cmd = Command::TranslateText(text.clone());
        assert_eq!(cmd.as_str(), "translate-text");
        let wire = cmd.to_wire();
        assert!(wire.starts_with("translate-text \""), "wire: {wire}");
        assert_eq!(Command::parse(&wire), Some(Command::TranslateText(text)));
        assert_eq!(Command::parse("translate-text \"\""), None);
        assert_eq!(Command::parse("translate-text not-json"), None);
    }

    /// Демон по умолчанию: `show-main` открывает главное окно (версия 0.95).
    #[test]
    fn show_main_command_is_recognised() {
        assert_eq!(Command::parse("show-main\n"), Some(Command::ShowMain));
        assert_eq!(Command::ShowMain.to_wire(), "show-main");
    }

    /// Команды 0.95.3: `--toggle-result-window` и `--hud-move` ходят по тому же
    /// сокету `mst.sock`, что и остальные команды.
    #[test]
    fn result_window_and_hud_move_commands_are_recognised() {
        assert_eq!(
            Command::parse("toggle-result-window\n"),
            Some(Command::ToggleResultWindow)
        );
        assert_eq!(Command::parse("hud-move\n"), Some(Command::HudMove));
        assert_eq!(Command::ToggleResultWindow.to_wire(), "toggle-result-window");
        assert_eq!(Command::HudMove.to_wire(), "hud-move");
        assert_eq!(Command::ToggleResultWindow.as_str(), "toggle-result-window");
        assert_eq!(Command::HudMove.as_str(), "hud-move");
    }

    /// Видимость окна результата (`shared`) отдельна от настройки
    /// `cfg.ui.translation_window`: окно может быть открыто, когда автопоказ
    /// выключен, и наоборот (версия 0.95.3).
    #[test]
    fn result_window_visibility_is_separate_from_the_auto_open_setting() {
        let shared = Shared::new();
        let cfg = crate::config::Config::default();
        // Настройка автопоказа по умолчанию выключена…
        assert!(!cfg.ui.translation_window);
        // …но окно может быть открыто прямо сейчас.
        shared.lock().result_window_visible = true;
        assert!(shared.lock().result_window_visible);
        assert_eq!(shared.lock().hud_seq, 0);
        // Счётчик перерисовки HUD монотонно растёт по командам 0.95.3.
        shared.bump_hud_seq();
        assert_eq!(shared.lock().hud_seq, 1);
        shared.bump_hud_seq();
        assert_eq!(shared.lock().hud_seq, 2);
    }

    /// Разовый перевод области: одиночная команда `snip-translate`.
    #[test]
    fn snip_translate_command_is_recognised() {
        assert_eq!(
            Command::parse("snip-translate\n"),
            Some(Command::SnipTranslate)
        );
    }

    /// Фоновые потоки будят UI: после первого кадра `Shared` хранит
    /// `egui::Context`, а `push_command` просит немедленную перерисовку.
    #[test]
    fn background_commands_wake_the_ui() {
        let shared = Shared::new();
        assert!(!shared.has_egui_ctx(), "до первого кадра контекста ещё нет");
        assert!(!shared.wake_ui(), "без контекста будить нечего");

        let ctx = egui::Context::default();
        let repaints = Arc::new(AtomicUsize::new(0));
        let counter = repaints.clone();
        ctx.set_request_repaint_callback(move |_info| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        shared.set_egui_ctx(ctx.clone());
        assert!(shared.has_egui_ctx());
        assert!(shared.wake_ui());
        assert_eq!(repaints.load(Ordering::SeqCst), 1);

        // Кадры сбрасывают запросы перерисовки — дальше проверяем команду.
        for _ in 0..4 {
            if !ctx.has_requested_repaint() {
                break;
            }
            let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        }
        assert!(!ctx.has_requested_repaint(), "запросы перерисовки сброшены");
        shared.push_command(Command::SnipTranslate);
        assert!(
            ctx.has_requested_repaint(),
            "команда из фонового потока должна будить UI"
        );
        assert_eq!(shared.drain_commands(), vec![Command::SnipTranslate]);
    }

    /// Одноразовый флаг «показать окно результата» и запрос фокуса.
    #[test]
    fn result_ready_and_focus_are_one_shot() {
        let shared = Shared::new();
        assert!(!shared.take_result_ready());
        shared.lock().result_ready = true;
        assert!(shared.take_result_ready());
        assert!(!shared.take_result_ready());

        assert!(!shared.take_translation_focus());
        shared.request_translation_focus();
        assert!(shared.take_translation_focus());
        assert!(!shared.take_translation_focus());
    }

    /// Кнопка «Повторить» ставит одноразовый флаг для OCR-воркера.
    #[test]
    fn ocr_retry_request_is_one_shot() {
        let shared = Shared::new();
        assert!(!shared.take_ocr_retry());
        shared.request_ocr_retry();
        assert!(shared.take_ocr_retry());
        assert!(!shared.take_ocr_retry());
    }

    /// История ограничена 200 записями, новые сверху.
    #[test]
    fn history_is_bounded_and_newest_first() {
        let shared = Shared::new();
        for i in 0..205 {
            shared.push_history(
                format!("src {i}"),
                format!("dst {i}"),
                "Google".to_string(),
                false,
            );
        }
        let state = shared.lock();
        assert_eq!(state.history.len(), 200);
        assert_eq!(state.history[0].source, "src 204");
    }

    /// Поколения задач монотонны, устаревшая задача не считается актуальной.
    #[test]
    fn task_generations_are_monotonic() {
        let shared = Shared::new();
        let first = shared.next_manual_task();
        let second = shared.next_manual_task();
        assert_eq!(first + 1, second);
        assert!(!shared.is_current_manual_task(first));
        assert!(shared.is_current_manual_task(second));
    }

    /// По умолчанию поле перевода пустое, окно поверх всех, статус — «готов».
    #[test]
    fn default_state_is_clean() {
        let shared = Shared::new();
        let s = shared.lock();
        assert!(s.manual_result.is_none());
        assert_eq!(s.manual_status, "ожидание");
        assert!(s.result_ready == false);
        assert!(s.error.is_none());
        assert!(s.always_on_top);
        assert_eq!(s.status, "готов");
    }
}

