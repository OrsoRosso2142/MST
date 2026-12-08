//! Shared state between the capture worker thread(s) and the egui GUI thread.
//!
//! Stage 0 only needs a tiny piece of state: FPS, frame counter, last captured
//! frame and a couple of flags driving the eframe viewport commands.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::config::Region;

/// Cloneable handle to the shared state (a reference-counted mutex).
///
/// Большие данные (кадры, OCR-текст, история) по-прежнему живут под одним
/// `Mutex<State>`: разбивать его на несколько мьютексов нельзя — это открыло бы
/// путь к deadlock при согласованном чтении нескольких полей. Для горячих
/// путей, которые читаются каждый кадр (пауза, поколение задач перевода, окно
/// быстрого захвата), добавлены отдельные lock-free атомики. Они являются
/// **зеркалами** соответствующих полей `State` и обновляются только через
/// методы [`Shared`], поэтому рассинхронизации нет.
#[derive(Clone)]
pub struct Shared {
    state: Arc<Mutex<State>>,
    /// Будит capture-поток, который ждёт запрос смены источника после отмены
    /// диалога портала (без опроса и без цикла перезапусков).
    reselect: Arc<tokio::sync::Notify>,
    /// Будит поток глобальных шорткатов для открытия системного диалога
    /// настройки сочетаний (`ConfigureShortcuts`).
    configure_shortcuts: Arc<tokio::sync::Notify>,
    /// Lock-free зеркало [`State::paused`] (обновляется в [`Shared::set_paused`]).
    paused: Arc<AtomicBool>,
    /// Монотонное поколение последней задачи основного перевода. Новая задача
    /// увеличивает число; результат считается актуальным только пока его
    /// `task` совпадает с этим значением. Атомик читается без мьютекса.
    translation_task: Arc<AtomicU64>,
    /// То же для задач окна ручного перевода.
    manual_task: Arc<AtomicU64>,
    /// Deadline (мс от [`Shared::started`]), до которого захват работает на
    /// 8–10 FPS. `0` — окно не активно, действует idle-частота 2–3 FPS.
    fast_capture_until_ms: Arc<AtomicU64>,
    /// Ссылка на `egui::Context` главного окна (появляется после первого кадра).
    ///
    /// Через неё любой фоновый поток — слушатель IPC-сокета `mst.sock`, XDG
    /// GlobalShortcuts Portal, трей — немедленно будит UI методом
    /// [`Shared::wake_ui`]. Без этого команда `snip-translate` обрабатывалась
    /// бы только после следующего кадра, а скрытое в трее окно могло не
    /// перерисовываться вообще (версия 0.86).
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    /// Опорная точка для [`Shared::fast_capture_until_ms`].
    started: Instant,
}

/// What the UI is currently doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Full-screen overlay is up so the user can drag a capture region.
    Selecting,
    /// Normal window showing capture stats and the cropped preview.
    Running,
}

/// Commands issued by the tray, global shortcuts or the CLI socket.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    ShowHide,
    SelectArea,
    TranslateNow,
    /// Одноразовый перевод произвольной области экрана (версия 0.83).
    SnipTranslate,
    ToggleOverlay,
    PauseResume,
    Quit,
}

impl Command {
    /// Parse the wire/CLI name of a command.
    pub fn parse(s: &str) -> Option<Command> {
        match s.trim() {
            "toggle" | "show-hide" => Some(Command::ShowHide),
            "select-area" => Some(Command::SelectArea),
            "translate-now" => Some(Command::TranslateNow),
            "snip-translate" => Some(Command::SnipTranslate),
            "overlay" => Some(Command::ToggleOverlay),
            "pause" => Some(Command::PauseResume),
            "quit" => Some(Command::Quit),
            _ => None,
        }
    }

    /// The wire/CLI name of this command.
    pub fn as_str(self) -> &'static str {
        match self {
            Command::ShowHide => "toggle",
            Command::SelectArea => "select-area",
            Command::TranslateNow => "translate-now",
            Command::SnipTranslate => "snip-translate",
            Command::ToggleOverlay => "overlay",
            Command::PauseResume => "pause",
            Command::Quit => "quit",
        }
    }
}

/// Преобразовать экранный прямоугольник egui (в точках) в физические пиксели
/// рабочего стола `[x, y, w, h]` с учётом масштаба `pixels_per_point`.
///
/// Используется, чтобы окна MST можно было вырезать из кадра OCR: координаты
/// кадра и сохранённого `region` заданы в физических пикселях, а egui сообщает
/// геометрию окна в точках.
pub fn physical_rect(outer: egui::Rect, pixels_per_point: f32) -> [i32; 4] {
    let ppp = if pixels_per_point > 0.0 {
        pixels_per_point
    } else {
        1.0
    };
    let x = (outer.min.x * ppp).round() as i32;
    let y = (outer.min.y * ppp).round() as i32;
    let w = (outer.width() * ppp).round() as i32;
    let h = (outer.height() * ppp).round() as i32;
    [x, y, w, h]
}

/// A recognised text line with its bounding box (region-local physical px).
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
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub source: String,
    pub translation: String,
    pub engine: String,
    pub cached: bool,
}

/// A translated block to paint in the overlay, positioned by its source box
/// (region-local physical pixels).
#[derive(Clone, Debug)]
pub struct OverlayItem {
    pub rect: [i32; 4],
    /// Translated text.
    pub text: String,
    /// Original OCR text (shown when «Показывать исходный текст» is on).
    pub source: String,
}

/// Состояние выделения на дополнительных мониторах (нативное Wayland, где
/// один fullscreen-вьюпорт не может покрыть все экраны).
#[derive(Clone, Copy, Debug, Default)]
pub struct MultiSelectState {
    /// Начало и текущая точка в глобальных физических пикселях.
    pub start: Option<(i32, i32)>,
    pub current: Option<(i32, i32)>,
    /// Пользователь отпустил кнопку мыши — прямоугольник готов.
    pub released: bool,
    /// Выделение отменено (Esc / правая кнопка).
    pub cancelled: bool,
}

/// The actual state guarded by [`Shared`].
pub struct State {
    /// Human-readable status line shown in the GUI.
    pub status: String,
    /// Fatal error, if the screencast/capture pipeline failed.
    pub error: Option<String>,
    /// Frames per second (rolling 1 second window).
    pub fps: f32,
    /// Total number of captured frames.
    pub frames_total: u64,
    /// Width of the last captured frame (physical pixels).
    pub width: usize,
    /// Height of the last captured frame (physical pixels).
    pub height: usize,
    /// Last captured frame as an RGBA image, ready for an egui texture.
    pub last_frame: Option<egui::ColorImage>,
    /// Whether mouse passthrough (click-through) is currently enabled.
    pub passthrough: bool,
    /// Whether the window is currently pinned on top of other windows.
    pub always_on_top: bool,
    /// What the UI is doing (selecting a region vs. running).
    pub mode: Mode,
    /// Physical size (px) of the captured PipeWire stream, once known.
    pub stream_size: Option<(i32, i32)>,
    /// Latest OCR result (garbage-filtered, reading order).
    pub ocr_lines: Vec<TextLine>,
    /// Merged paragraphs from the latest OCR run.
    pub ocr_paragraphs: Vec<Paragraph>,
    /// Number of completed OCR runs.
    pub ocr_runs: u64,
    /// OCR subsystem status line.
    pub ocr_status: String,
    /// Запрос на повторную инициализацию OCR (кнопка «Повторить»).
    pub ocr_retry: bool,
    /// Одноразовый запрос полного цикла «захват → OCR → перевод» (кнопка
    /// «Перевести сейчас»): OCR перечитывает даже неизменившийся кадр.
    pub force_ocr: bool,
    /// Latest translation text.
    pub translation: Option<String>,
    /// Engine that produced the latest translation.
    pub translation_engine: String,
    /// Translation subsystem status line.
    pub translation_status: String,
    /// Translation error, if any.
    pub translation_error: Option<String>,
    /// Whether a translation request is currently in flight.
    pub translating: bool,
    /// Token of the task that owns [`State::translating`].
    ///
    /// A cancelled/stale task must not clear the flag of a newer one, so the
    /// worker stores its task id here and only the owner may reset the flag.
    pub translating_task: Option<u64>,
    /// Поколение последней задачи основного перевода. Проверяется и
    /// записывается под тем же мьютексом, что и сам перевод: устаревшая задача
    /// не может перезаписать актуальный результат даже в гонке.
    pub translation_generation: u64,
    /// То же для задач окна ручного перевода.
    pub manual_generation: u64,
    /// Translation history, newest first.
    pub history: Vec<HistoryEntry>,
    /// Translated blocks to paint in the overlay.
    pub overlay_items: Vec<OverlayItem>,
    /// Whether the overlay window is shown.
    pub overlay_enabled: bool,
    /// When set, the overlay renders fully transparent until this instant
    /// (fallback anti-self-recognition: capture a clean frame).
    pub overlay_blank_until: Option<Instant>,
    /// Pending control commands (tray / global shortcuts / CLI socket).
    pub commands: Vec<Command>,
    /// Whether capture → OCR is paused.
    pub paused: bool,
    /// Одноразовый запрос на повторный выбор монитора / окна в портале.
    pub reselect_source: bool,
    /// Одноразовый запрос открыть системный диалог настройки глобальных
    /// сочетаний клавиш XDG-портала.
    pub configure_shortcuts: bool,
    /// Режим одноразового выделения области для перевода (лёгкое затемнение
    /// экрана, версия 0.83). В отличие от обычного выбора, область не
    /// сохраняется в [`Config::region`] и не включает постоянный мониторинг.
    pub one_shot_translate: bool,
    /// Одноразовый запрос OCR/перевода указанного прямоугольника (физические
    /// пиксели потока). Его забирает capture-поток и отправляет кадр в OCR.
    pub one_shot_region: Option<Region>,
    /// Одноразовый запрос вывода окна перевода на передний план.
    pub translation_focus: bool,
    /// Прямоугольники всех мониторов (физические пиксели общего рабочего
    /// стола). Селектор области рисует затемнение на каждом из них.
    pub monitors: Vec<[i32; 4]>,
    /// Выделение на дополнительных мониторах (Wayland, несколько экранов).
    pub multi_select: MultiSelectState,
    /// Актуальный экранный прямоугольник главного окна MST (физические
    /// пиксели рабочего стола, `[x, y, w, h]`), пока оно видимо. OCR-воркер
    /// закрашивает его в кадре, чтобы не распознавать собственный интерфейс.
    pub main_window_rect: Option<[i32; 4]>,
    /// То же для отдельного окна перевода (`MST — перевод`).
    pub translation_window_rect: Option<[i32; 4]>,
    /// Экранный прямоугольник окна ручного перевода (маскируется в OCR).
    pub manual_window_rect: Option<[i32; 4]>,
    /// Исходный текст в окне ручного перевода (ввод пользователя).
    pub manual_source: String,
    /// Готовый перевод в окне ручного перевода.
    pub manual_result: Option<String>,
    /// Строка состояния окна ручного перевода (ожидание / идёт перевод / готово / ошибка).
    pub manual_status: String,
    /// Ошибка ручного перевода, если была.
    pub manual_error: Option<String>,
    /// Идёт ли сейчас перевод в окне ручного перевода.
    pub manual_translating: bool,
    /// Владелец флага [`State::manual_translating`] (номер задачи воркера).
    pub manual_task: Option<u64>,
    /// Время последнего изменения текста в окне ручного перевода (для
    /// автоперевода через 300 мс после окончания ввода).
    pub manual_last_edit: Option<Instant>,
    /// Текст, который уже был отправлен на ручной перевод (чтобы не
    /// отправлять один и тот же текст повторно при автопереводе).
    pub manual_last_request: Option<String>,
    /// Время последнего автоматического запроса ручного перевода (версия
    /// 0.63.1): между автозапросами выдерживается минимальный интервал, чтобы
    /// не упираться в `HTTP 429` бесплатного Google.
    pub manual_last_auto_request: Option<Instant>,
    /// До какого момента автоперевод ручного окна на паузе после `HTTP 429`
    /// (cooldown, версия 0.63.1).
    pub manual_cooldown_until: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            status: "инициализация…".to_owned(),
            error: None,
            fps: 0.0,
            frames_total: 0,
            width: 0,
            height: 0,
            last_frame: None,
            passthrough: false,
            always_on_top: true,
            mode: Mode::Running,
            stream_size: None,
            ocr_lines: Vec::new(),
            ocr_paragraphs: Vec::new(),
            ocr_runs: 0,
            ocr_status: "ожидание".to_owned(),
            ocr_retry: false,
            force_ocr: false,
            translation: None,
            translation_engine: String::new(),
            translation_status: "ожидание".to_owned(),
            translation_error: None,
            translating: false,
            translating_task: None,
            translation_generation: 0,
            manual_generation: 0,
            history: Vec::new(),
            overlay_items: Vec::new(),
            overlay_enabled: false,
            overlay_blank_until: None,
            commands: Vec::new(),
            // Перевод по умолчанию неактивен: автозахват и автоперевод не
            // запускаются до явного нажатия «Старт». Ручной «Перевести сейчас»
            // и окно ручного перевода работают и в этом режиме.
            paused: true,
            reselect_source: false,
            configure_shortcuts: false,
            one_shot_translate: false,
            one_shot_region: None,
            translation_focus: false,
            monitors: Vec::new(),
            multi_select: MultiSelectState::default(),
            main_window_rect: None,
            translation_window_rect: None,
            manual_window_rect: None,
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
        let shared = Self {
            state: Arc::new(Mutex::new(State::default())),
            reselect: Arc::new(tokio::sync::Notify::new()),
            configure_shortcuts: Arc::new(tokio::sync::Notify::new()),
            // `State::default()` стартует на паузе.
            paused: Arc::new(AtomicBool::new(true)),
            translation_task: Arc::new(AtomicU64::new(0)),
            manual_task: Arc::new(AtomicU64::new(0)),
            fast_capture_until_ms: Arc::new(AtomicU64::new(0)),
            egui_ctx: Arc::new(Mutex::new(None)),
            started: Instant::now(),
        };
        // Первые секунды после запуска захват работает быстро: пользователю
        // нужен предпросмотр и первый стабильный кадр без задержки.
        shared.request_fast_capture(Duration::from_secs(3));
        shared
    }

    /// Lock and access the state.
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Сохранить `egui::Context` главного окна (вызывается после первого кадра).
    ///
    /// Контекст один на всё приложение, поэтому повторные вызовы (каждый кадр)
    /// ничего не меняют — слот заполняется ровно один раз.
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
    /// Возвращает `true`, если контекст уже известен (то есть запрос
    /// перерисовки действительно отправлен). Вызывается из фоновых потоков
    /// (IPC, портал шорткатов, трей, дополнительные вьюпорты селектора), чтобы
    /// команда выполнялась сразу — без ожидания следующего кадра (версия 0.86).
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

    /// Record a fatal error and log it.
    pub fn set_error(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::error!("{msg}");
        let mut s = self.lock();
        s.error = Some(msg);
        s.status = "остановлено (stopped)".to_owned();
    }

    /// Switch the UI mode.
    pub fn set_mode(&self, mode: Mode) {
        self.lock().mode = mode;
    }

    /// Record the physical size of the captured PipeWire stream.
    pub fn set_stream_size(&self, size: (i32, i32)) {
        self.lock().stream_size = Some(size);
    }

    /// Сообщить актуальные экранные координаты главного окна MST.
    ///
    /// `None` означает «окно не видимо» (свёрнуто в трей, на панели задач или
    /// идёт выбор области) — тогда фон под ним в кадре не закрашивается.
    pub fn set_main_window_rect(&self, rect: Option<[i32; 4]>) {
        self.lock().main_window_rect = rect;
    }

    /// Сообщить актуальные экранные координаты окна перевода.
    pub fn set_translation_window_rect(&self, rect: Option<[i32; 4]>) {
        self.lock().translation_window_rect = rect;
    }

    /// Сообщить актуальные экранные координаты окна ручного перевода.
    pub fn set_manual_window_rect(&self, rect: Option<[i32; 4]>) {
        self.lock().manual_window_rect = rect;
    }

    /// Экранные прямоугольники всех видимых окон MST (главного, перевода и
    /// ручного перевода).
    ///
    /// OCR-воркер закрашивает эти области в кадре, чтобы не распознавать и не
    /// переводить собственный интерфейс (и не зацикливаться на своём переводе).
    pub fn mst_windows(&self) -> Vec<[i32; 4]> {
        let s = self.lock();
        let mut rects = Vec::with_capacity(3);
        if let Some(rect) = s.main_window_rect {
            rects.push(rect);
        }
        if let Some(rect) = s.translation_window_rect {
            rects.push(rect);
        }
        if let Some(rect) = s.manual_window_rect {
            rects.push(rect);
        }
        rects
    }

    /// Попросить capture-поток заново открыть диалог выбора монитора / окна.
    ///
    /// Флаг одноразовый: его забирает [`Shared::take_reselect_source`], поэтому
    /// одно нажатие кнопки даёт ровно один повторный выбор источника.
    pub fn request_reselect_source(&self) {
        self.lock().reselect_source = true;
        // Будим capture-поток, если он ждёт запроса после отмены диалога.
        self.reselect.notify_one();
    }

    /// Забрать запрос смены источника (одноразовый флаг).
    pub fn take_reselect_source(&self) -> bool {
        std::mem::take(&mut self.lock().reselect_source)
    }

    /// Есть ли необработанный запрос смены источника (флаг не сбрасывается).
    pub fn reselect_requested(&self) -> bool {
        self.lock().reselect_source
    }

    /// Дождаться запроса смены источника.
    ///
    /// Используется capture-потоком после отмены диалога портала: вместо
    /// бесконечного цикла перезапусков поток спокойно ждёт, пока пользователь
    /// нажмёт «Сменить монитор / окно…» ещё раз.
    pub async fn wait_reselect_source(&self) {
        loop {
            if self.reselect_requested() {
                return;
            }
            self.reselect.notified().await;
        }
    }

    /// Включить режим одноразового выделения области для перевода.
    pub fn start_one_shot_select(&self) {
        self.lock().one_shot_translate = true;
    }

    /// Активен ли режим одноразового выделения области.
    pub fn is_one_shot_select(&self) -> bool {
        self.lock().one_shot_translate
    }

    /// Сбросить режим одноразового выделения (после выбора или отмены).
    pub fn clear_one_shot_select(&self) {
        self.lock().one_shot_translate = false;
    }

    /// Поставить одноразовый запрос OCR/перевода прямоугольника.
    ///
    /// Состояние `paused` намеренно не меняется: разовый перевод не включает
    /// постоянное фоновое считывание и не снимает приложение с паузы. Запрос
    /// кадра при этом никогда не дропается, а захват на 3 с ускоряется.
    pub fn request_one_shot_region(&self, region: Region) {
        self.lock().one_shot_region = Some(region);
        self.request_fast_capture(Duration::from_secs(3));
    }

    /// Забрать одноразовый запрос области (ровно один раз).
    pub fn take_one_shot_region(&self) -> Option<Region> {
        self.lock().one_shot_region.take()
    }

    /// Попросить вывести окно перевода на передний план.
    pub fn request_translation_focus(&self) {
        self.lock().translation_focus = true;
    }

    /// Забрать запрос фокуса окна перевода (одноразовый).
    pub fn take_translation_focus(&self) -> bool {
        std::mem::take(&mut self.lock().translation_focus)
    }

    /// Сообщить прямоугольники всех мониторов виртуального рабочего стола.
    pub fn set_monitors(&self, monitors: Vec<[i32; 4]>) {
        self.lock().monitors = monitors;
    }

    /// Прямоугольники мониторов (копия, без удержания мьютекса).
    pub fn monitors(&self) -> Vec<[i32; 4]> {
        self.lock().monitors.clone()
    }

    /// Publish a finished OCR result.
    pub fn set_ocr_result(&self, lines: Vec<TextLine>, paragraphs: Vec<Paragraph>) {
        let mut s = self.lock();
        s.ocr_lines = lines;
        s.ocr_paragraphs = paragraphs;
        s.ocr_runs += 1;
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

    /// Попросить OCR-воркер выполнить полный цикл распознавания → перевод даже
    /// без изменений на экране (кнопка «Перевести сейчас»).
    pub fn request_ocr_force(&self) {
        self.lock().force_ocr = true;
        // Ручной захват должен получить свежий кадр немедленно.
        self.request_fast_capture(Duration::from_secs(3));
    }

    /// Забрать запрос принудительного цикла (одноразовый флаг).
    pub fn take_ocr_force(&self) -> bool {
        std::mem::take(&mut self.lock().force_ocr)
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

    /// Строка состояния окна ручного перевода (сбрасывает прошлую ошибку).
    pub fn set_manual_status(&self, msg: impl Into<String>) {
        let mut s = self.lock();
        s.manual_status = msg.into();
        s.manual_error = None;
    }

    /// Записать ошибку окна ручного перевода.
    pub fn set_manual_error(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::warn!("manual translation error: {msg}");
        let mut s = self.lock();
        s.manual_error = Some(msg);
        s.manual_status = "ошибка".to_owned();
    }

    /// Начать паузу перед следующими автоматическими запросами ручного
    /// перевода (после `HTTP 429`). Пока пауза действует, окно ручного
    /// перевода не отправляет автозапросы — это снижает частоту обращений к
    /// бесплатному Google (версия 0.63.1).
    pub fn start_manual_cooldown(&self, pause: Duration) {
        let mut s = self.lock();
        s.manual_cooldown_until = Some(Instant::now() + pause);
    }

    /// Push an entry onto the translation history (bounded to 200).
    pub fn push_history(&self, source: String, translation: String, engine: String, cached: bool) {
        let mut s = self.lock();
        s.history.insert(0, HistoryEntry {
            source,
            translation,
            engine,
            cached,
        });
        s.history.truncate(200);
    }

    /// Enable/disable the overlay window.
    pub fn set_overlay_enabled(&self, value: bool) {
        self.lock().overlay_enabled = value;
    }

    /// Hide the overlay for `dur` (fallback anti-self-recognition).
    pub fn blank_overlay_for(&self, dur: std::time::Duration) {
        self.lock().overlay_blank_until = Some(Instant::now() + dur);
    }

    /// True while the overlay must render fully transparent.
    pub fn overlay_blanked(&self) -> bool {
        matches!(self.lock().overlay_blank_until, Some(until) if Instant::now() < until)
    }

    /// Queue a control command.
    ///
    /// Команда приходит из трея, IPC-сокета `mst.sock` или XDG-портала
    /// глобальных сочетаний — то есть из фонового потока. Сразу после записи
    /// UI будится ([`Shared::wake_ui`]), поэтому выделение области открывается
    /// немедленно, даже если главное окно скрыто в трее или свёрнуто и само
    /// не перерисовывается (версия 0.86).
    pub fn push_command(&self, cmd: Command) {
        self.lock().commands.push(cmd);
        self.wake_ui();
    }

    /// Take all queued control commands.
    pub fn drain_commands(&self) -> Vec<Command> {
        std::mem::take(&mut self.lock().commands)
    }

    /// Whether capture → OCR is paused.
    ///
    /// Reads the lock-free mirror: this is called from the GUI every frame and
    /// from the capture/OCR loops, so it must not contend on the state mutex.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Pause/resume capture → OCR.
    ///
    /// Обновляет и атомарное зеркало, и [`State::paused`] (для снимков UI).
    pub fn set_paused(&self, value: bool) {
        self.paused.store(value, Ordering::Release);
        self.lock().paused = value;
        if !value {
            // Возобновление мониторинга: сразу возвращаем 8–10 FPS.
            self.request_fast_capture(Duration::from_secs(3));
        }
    }

    /// Поколение новой задачи основного перевода (монотонно растёт).
    ///
    /// Число обновляется под мьютексом состояния вместе с полем
    /// [`State::translation_generation`]; атомарная копия нужна для быстрых
    /// проверок без блокировки.
    pub fn next_translation_task(&self) -> u64 {
        let mut state = self.lock();
        state.translation_generation = state.translation_generation.saturating_add(1);
        let task = state.translation_generation;
        self.translation_task.store(task, Ordering::Release);
        task
    }

    /// Является ли `task` самой новой задачей основного перевода.
    pub fn is_current_translation_task(&self, task: u64) -> bool {
        self.translation_task.load(Ordering::Acquire) == task
    }

    /// Поколение новой задачи ручного перевода.
    pub fn next_manual_task(&self) -> u64 {
        let mut state = self.lock();
        state.manual_generation = state.manual_generation.saturating_add(1);
        let task = state.manual_generation;
        self.manual_task.store(task, Ordering::Release);
        task
    }

    /// Является ли `task` самой новой задачей ручного перевода.
    pub fn is_current_manual_task(&self, task: u64) -> bool {
        self.manual_task.load(Ordering::Acquire) == task
    }

    /// Разрешить быстрый захват (8–10 FPS) на `dur`.
    ///
    /// Deadline хранится как число миллисекунд от [`Shared::started`], поэтому
    /// проверка [`Shared::fast_capture_requested`] не берёт мьютекс.
    pub fn request_fast_capture(&self, dur: Duration) {
        let now = self.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let deadline = now.saturating_add(dur.as_millis().min(u64::MAX as u128) as u64);
        self.fast_capture_until_ms.store(deadline, Ordering::Release);
    }

    /// Активно ли окно быстрого захвата (8–10 FPS вместо idle 2–3 FPS).
    pub fn fast_capture_requested(&self) -> bool {
        let now = self.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        self.fast_capture_until_ms.load(Ordering::Acquire) > now
    }

    /// Короткий хелпер: включён ли оверлей (один быстрый захват мьютекса).
    pub fn overlay_enabled(&self) -> bool {
        self.lock().overlay_enabled
    }

    /// Короткий хелпер: идёт ли основной перевод.
    pub fn translating(&self) -> bool {
        self.lock().translating
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

/// Simple rolling-window FPS meter.
///
/// `tick()` is called once per captured frame; `rate()` returns the average
/// frame rate over the last completed ~1 second window.
pub struct FpsMeter {
    window_start: Instant,
    count: u32,
    fps: f32,
    window: Duration,
}

impl FpsMeter {
    /// Create a meter starting now.
    pub fn new() -> Self {
        Self::start_at(Instant::now())
    }

    /// Create a meter with an explicit start instant (used by tests).
    pub fn start_at(window_start: Instant) -> Self {
        Self {
            window_start,
            count: 0,
            fps: 0.0,
            window: Duration::from_secs(1),
        }
    }

    /// Register one frame at the current instant.
    pub fn tick(&mut self) {
        self.tick_at(Instant::now());
    }

    /// Register one frame at a given instant (deterministic, used by tests).
    pub fn tick_at(&mut self, now: Instant) {
        self.count += 1;
        let elapsed = now.duration_since(self.window_start);
        if elapsed >= self.window {
            self.fps = self.count as f32 / elapsed.as_secs_f32();
            self.count = 0;
            self.window_start = now;
        }
    }

    /// The most recently computed frame rate.
    pub fn rate(&self) -> f32 {
        self.fps
    }
}

impl Default for FpsMeter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_meter_computes_expected_rate() {
        let t0 = Instant::now();
        let mut meter = FpsMeter::start_at(t0);
        let mut t = t0;
        // 10 frames, 100 ms apart => 10 frames in exactly 1.0 s => 10 FPS.
        for _ in 0..10 {
            t += Duration::from_millis(100);
            meter.tick_at(t);
        }
        assert!((meter.rate() - 10.0).abs() < 1e-3, "rate={}", meter.rate());
    }

    #[test]
    fn fps_meter_is_zero_before_window_elapses() {
        let t0 = Instant::now();
        let mut meter = FpsMeter::start_at(t0);
        // 5 frames within half a second must not produce a rate yet.
        for i in 0..5 {
            meter.tick_at(t0 + Duration::from_millis(50 * i));
        }
        assert_eq!(meter.rate(), 0.0);
    }

    #[test]
    fn command_roundtrips() {
        for cmd in [
            Command::ShowHide,
            Command::SelectArea,
            Command::TranslateNow,
            Command::SnipTranslate,
            Command::ToggleOverlay,
            Command::PauseResume,
            Command::Quit,
        ] {
            assert_eq!(Command::parse(cmd.as_str()), Some(cmd));
        }
        assert_eq!(Command::parse("nonsense"), None);
    }

    /// IPC/CLI-команда разового перевода области: `--snip-translate` →
    /// `snip-translate` и обратно (версия 0.83).
    #[test]
    fn snip_translate_command_roundtrips() {
        assert_eq!(
            Command::parse("snip-translate"),
            Some(Command::SnipTranslate)
        );
        assert_eq!(
            Command::parse("  snip-translate\n"),
            Some(Command::SnipTranslate)
        );
        assert_eq!(Command::SnipTranslate.as_str(), "snip-translate");
    }

    /// Одноразовый запрос области забирается ровно один раз и не снимает
    /// приложение с паузы (постоянное считывание не включается).
    #[test]
    fn one_shot_region_is_one_shot_and_keeps_paused() {
        let shared = Shared::new();
        assert!(shared.is_paused(), "перевод должен стартовать на паузе");
        assert_eq!(shared.take_one_shot_region(), None);

        let region = Region {
            x: 10,
            y: 20,
            w: 300,
            h: 120,
        };
        shared.request_one_shot_region(region);
        assert!(shared.is_paused(), "запрос области не должен снимать паузу");
        assert_eq!(shared.take_one_shot_region(), Some(region));
        assert_eq!(shared.take_one_shot_region(), None);
        assert!(shared.is_paused());
    }

    /// Режим выделения для разового перевода ставится и сбрасывается.
    #[test]
    fn one_shot_select_mode_toggles() {
        let shared = Shared::new();
        assert!(!shared.is_one_shot_select());
        shared.start_one_shot_select();
        assert!(shared.is_one_shot_select());
        shared.clear_one_shot_select();
        assert!(!shared.is_one_shot_select());
    }

    /// Запрос фокуса окна перевода одноразовый.
    #[test]
    fn translation_focus_request_is_one_shot() {
        let shared = Shared::new();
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

    /// «Перевести сейчас» ставит одноразовый флаг принудительного цикла OCR.
    #[test]
    fn force_ocr_request_is_one_shot() {
        let shared = Shared::new();
        assert!(!shared.take_ocr_force());
        shared.request_ocr_force();
        assert!(shared.take_ocr_force());
        assert!(!shared.take_ocr_force());
    }

    /// «Сменить монитор / окно…» ставит одноразовый флаг перевыбора источника.
    #[test]
    fn reselect_source_request_is_one_shot() {
        let shared = Shared::new();
        assert!(!shared.reselect_requested());
        assert!(!shared.take_reselect_source());

        shared.request_reselect_source();
        // Чтение флага не сбрасывает его (нужно циклу захвата).
        assert!(shared.reselect_requested());
        assert!(shared.reselect_requested());
        // Забор флага — ровно один раз.
        assert!(shared.take_reselect_source());
        assert!(!shared.reselect_requested());
        assert!(!shared.take_reselect_source());
    }

    /// После сброса флага перевыбор можно запросить снова (смена монитора
    /// несколько раз за сессию).
    #[test]
    fn reselect_source_can_be_requested_again() {
        let shared = Shared::new();
        shared.request_reselect_source();
        assert!(shared.take_reselect_source());
        shared.request_reselect_source();
        assert!(shared.take_reselect_source());
        assert!(!shared.take_reselect_source());
    }

    /// Экранные прямоугольники видимых окон собираются для маскирования OCR;
    /// скрытое окно (`None`) в список не попадает.
    #[test]
    fn mst_windows_collects_only_visible_rects() {
        let shared = Shared::new();
        assert!(shared.mst_windows().is_empty());
        shared.set_main_window_rect(Some([10, 20, 300, 200]));
        assert_eq!(shared.mst_windows(), vec![[10, 20, 300, 200]]);
        shared.set_translation_window_rect(Some([400, 50, 380, 240]));
        assert_eq!(
            shared.mst_windows(),
            vec![[10, 20, 300, 200], [400, 50, 380, 240]]
        );
        // Окно ручного перевода тоже маскируется, чтобы не распознавать его.
        shared.set_manual_window_rect(Some([700, 60, 520, 420]));
        assert_eq!(
            shared.mst_windows(),
            vec![
                [10, 20, 300, 200],
                [400, 50, 380, 240],
                [700, 60, 520, 420]
            ]
        );
        // Главное окно свернули — его прямоугольник перестаёт маскироваться.
        shared.set_main_window_rect(None);
        assert_eq!(
            shared.mst_windows(),
            vec![[400, 50, 380, 240], [700, 60, 520, 420]]
        );
        shared.set_translation_window_rect(None);
        assert_eq!(shared.mst_windows(), vec![[700, 60, 520, 420]]);
        shared.set_manual_window_rect(None);
        assert!(shared.mst_windows().is_empty());
    }

    /// По умолчанию приложение стартует в режиме паузы: автоперевод не
    /// запускается сам, пока пользователь не нажмёт «Старт».
    #[test]
    fn default_state_starts_paused() {
        let shared = Shared::new();
        assert!(shared.is_paused(), "перевод должен стартовать на паузе");
        assert!(!shared.lock().manual_translating);
        assert_eq!(shared.lock().manual_status, "ожидание");
        assert!(shared.lock().manual_result.is_none());
    }

    /// Атомарное зеркало паузы совпадает с полем `State` и читается без
    /// мьютекса (горячий путь GUI / capture / OCR).
    #[test]
    fn paused_atomic_mirror_tracks_the_state() {
        let shared = Shared::new();
        assert!(shared.is_paused());
        assert!(shared.lock().paused);

        shared.set_paused(false);
        assert!(!shared.is_paused());
        assert!(!shared.lock().paused);

        shared.set_paused(true);
        assert!(shared.is_paused());
        assert!(shared.lock().paused);
    }

    /// Поколения задач перевода монотонны, а устаревшая задача не считается
    /// актуальной (защита от перезаписи результата).
    #[test]
    fn translation_task_generations_are_monotonic() {
        let shared = Shared::new();
        let first = shared.next_translation_task();
        let second = shared.next_translation_task();
        assert_eq!(first + 1, second);
        assert!(!shared.is_current_translation_task(first));
        assert!(shared.is_current_translation_task(second));

        let manual = shared.next_manual_task();
        assert!(shared.is_current_manual_task(manual));
        assert!(!shared.is_current_manual_task(manual + 1));
    }

    /// Окно быстрого захвата включается на заданный срок и истекает без
    /// блокировок. Нулевой срок выключает его сразу.
    #[test]
    fn fast_capture_window_can_be_requested() {
        let shared = Shared::new();
        shared.request_fast_capture(Duration::from_secs(30));
        assert!(shared.fast_capture_requested());
        shared.request_fast_capture(Duration::ZERO);
        assert!(!shared.fast_capture_requested());
    }

    /// Экранный прямоугольник окна переводится в физические пиксели с учётом
    /// масштаба (HiDPI). Масштаб `<= 0` считается равным 1 (без деления на ноль).
    #[test]
    fn physical_rect_applies_the_scale_factor() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
        assert_eq!(physical_rect(rect, 1.0), [10, 20, 200, 100]);
        assert_eq!(physical_rect(rect, 2.0), [20, 40, 400, 200]);
        assert_eq!(physical_rect(rect, 0.0), [10, 20, 200, 100]);
        assert_eq!(physical_rect(rect, -1.0), [10, 20, 200, 100]);
    }

    /// Фоновый поток (IPC-сокет, портал шорткатов, трей) будит UI: после
    /// первого кадра `Shared` хранит `egui::Context`, а `push_command`
    /// запрашивает немедленную перерисовку — команда разового перевода
    /// выполняется сразу, даже если окно скрыто в трее (версия 0.86).
    #[test]
    fn background_commands_wake_the_ui() {
        use std::sync::atomic::AtomicUsize;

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
        assert_eq!(
            repaints.load(Ordering::SeqCst),
            1,
            "wake_ui просит немедленную перерисовку"
        );

        // Кадры сбрасывают запросы перерисовки — дальше проверяем саму команду.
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

        // Повторная установка контекста ничего не меняет (он один).
        shared.set_egui_ctx(egui::Context::default());
        assert!(shared.has_egui_ctx());
    }
}
