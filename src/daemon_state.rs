//! Состояние фонового демона для GUI-процессов (версия 0.95).
//!
//! В архитектуре 0.95 демон (`--daemon`) владеет моделями RapidOCR, воркерами
//! перевода, треем и сокетом `mst.sock`, а главное окно и окно результата —
//! отдельные лёгкие `eframe`-процессы. Чтобы GUI не зависел от внутренних
//! структур демона, демон публикует снимок своего состояния в
//! `$XDG_RUNTIME_DIR/mst-state.json` (атомарная запись `tmp` + `rename`), а
//! GUI-процессы читают его и переносят «серверные» поля в свой [`Shared`].
//!
//! Так окно результата показывает готовый перевод сразу после появления, а
//! главное окно получает распознанный текст, статусы, историю и фокус — без
//! дублирования моделей OCR и воркеров перевода в каждом процессе.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::shared::{HistoryEntry, Paragraph, Shared};

/// Имя файла состояния в `$XDG_RUNTIME_DIR`.
pub const STATE_FILE_NAME: &str = "mst-state.json";

/// Как часто демон проверяет изменения и публикует снимок состояния.
pub const WRITE_INTERVAL: Duration = Duration::from_millis(150);

/// Как часто GUI-процесс перечитывает снимок состояния демона.
pub const CLIENT_POLL_INTERVAL: Duration = Duration::from_millis(120);

/// `$XDG_RUNTIME_DIR/mst-state.json` (fallback `/tmp`).
pub fn state_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(STATE_FILE_NAME)
}

/// Снимок состояния демона, который видят GUI-процессы.
///
/// Поля, которые GUI держит локально (редактируемый текст, таймеры
/// автоперевода, очередь команд), сюда не входят: их нельзя перезаписывать из
/// другого процесса.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Строка состояния (что делает демон).
    pub status: String,
    /// Ошибка последней операции.
    pub error: Option<String>,
    /// Распознанный текст снимка области (абзацы через `\n`).
    pub ocr_text: String,
    /// Состояние OCR.
    pub ocr_status: String,
    /// Последний перевод (снимок области или ручной ввод).
    pub translation: Option<String>,
    /// Движок последнего перевода.
    pub translation_engine: String,
    pub translation_status: String,
    pub translation_error: Option<String>,
    pub translating: bool,
    /// Идёт снимок области / распознавание / перевод.
    pub snip_active: bool,
    /// Готовый перевод ручного переводчика.
    pub manual_result: Option<String>,
    pub manual_status: String,
    pub manual_error: Option<String>,
    pub manual_translating: bool,
    /// История переводов (новые сверху).
    pub history: Vec<HistoryEntry>,
    /// Готовый перевод области нужно скопировать в буфер обмена.
    pub copy_pending: bool,
    /// Счётчики «показать окно результата» / «показать главное окно».
    pub result_focus_seq: u64,
    pub main_focus_seq: u64,
    /// Окно результата перевода сейчас открыто.
    pub result_window_visible: bool,
    /// Счётчик запросов немедленной перерисовки окна результата.
    pub hud_seq: u64,
}

impl Snapshot {
    /// Снять текущее состояние демона.
    pub fn capture(shared: &Shared) -> Self {
        let s = shared.lock();
        Self {
            status: s.status.clone(),
            error: s.error.clone(),
            ocr_text: s
                .ocr_paragraphs
                .iter()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            ocr_status: s.ocr_status.clone(),
            translation: s.translation.clone(),
            translation_engine: s.translation_engine.clone(),
            translation_status: s.translation_status.clone(),
            translation_error: s.translation_error.clone(),
            translating: s.translating,
            snip_active: s.snip_active,
            manual_result: s.manual_result.clone(),
            manual_status: s.manual_status.clone(),
            manual_error: s.manual_error.clone(),
            manual_translating: s.manual_translating,
            history: s.history.clone(),
            copy_pending: s.copy_pending,
            result_focus_seq: s.result_focus_seq,
            main_focus_seq: s.main_focus_seq,
            result_window_visible: s.result_window_visible,
            hud_seq: s.hud_seq,
        }
    }

    /// Перенести «серверные» поля снимка в состояние GUI-процесса.
    ///
    /// Локальные поля (редактируемый текст, таймеры автоперевода, очередь
    /// команд) не затрагиваются.
    pub fn apply(&self, shared: &Shared) {
        let mut s = shared.lock();
        s.status.clone_from(&self.status);
        s.error.clone_from(&self.error);
        s.ocr_paragraphs = paragraphs_from_text(&self.ocr_text);
        s.ocr_lines.clear();
        s.ocr_status.clone_from(&self.ocr_status);
        s.translation.clone_from(&self.translation);
        s.translation_engine.clone_from(&self.translation_engine);
        s.translation_status.clone_from(&self.translation_status);
        s.translation_error.clone_from(&self.translation_error);
        s.translating = self.translating;
        s.snip_active = self.snip_active;
        s.manual_result.clone_from(&self.manual_result);
        s.manual_status.clone_from(&self.manual_status);
        s.manual_error.clone_from(&self.manual_error);
        s.manual_translating = self.manual_translating;
        s.history.clone_from(&self.history);
        s.copy_pending = self.copy_pending;
        s.result_focus_seq = self.result_focus_seq;
        s.main_focus_seq = self.main_focus_seq;
        s.result_window_visible = self.result_window_visible;
        s.hud_seq = self.hud_seq;
    }

    /// Записать снимок в `path` (атомарно: `tmp` + `rename`).
    pub fn write_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        use std::io::Write;
        let data = serde_json::to_vec(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&data)?;
            file.sync_all().ok();
        }
        std::fs::rename(&tmp, path)
    }

    /// Прочитать снимок из `path` (`None`, если файла нет или он не разобран).
    pub fn read_from(path: &std::path::Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// Разбить распознанный текст на абзацы (для блока «Распознанный текст»).
fn paragraphs_from_text(text: &str) -> Vec<Paragraph> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    text.lines()
        .map(|line| Paragraph {
            text: line.to_string(),
            rect: [0; 4],
        })
        .collect()
}

/// Публиковать состояние демона в файл, пока процесс жив (поток демона).
///
/// Снимок прошлого запуска удаляется сразу: только что открытое окно не должно
/// показывать устаревший перевод.
pub fn spawn_writer(shared: Shared) {
    let path = state_path();
    let _ = std::fs::remove_file(&path);
    let builder = std::thread::Builder::new()
        .name("daemon-state".to_owned())
        .spawn(move || {
            let mut last: Option<Snapshot> = None;
            loop {
                let snapshot = Snapshot::capture(&shared);
                if last.as_ref() != Some(&snapshot) {
                    match snapshot.write_to(&path) {
                        Ok(()) => last = Some(snapshot),
                        Err(e) => tracing::warn!("состояние демона не записано: {e}"),
                    }
                }
                std::thread::sleep(WRITE_INTERVAL);
            }
        });
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток состояния демона: {e}");
    }
}

/// Немедленно опубликовать текущее состояние демона в `mst-state.json`
/// (версия 0.97.3).
///
/// Поток [`spawn_writer`] пишет снимок раз в [`WRITE_INTERVAL`], а окно
/// результата при каждом новом переводе области пересоздаётся сразу
/// (см. `crate::daemon`). Без синхронной записи только что запущенный процесс
/// `--result-popup` успел бы прочитать прошлый перевод и на мгновение показал
/// бы его вместо свежего.
pub fn write_now(shared: &Shared) {
    write_now_to(shared, &state_path());
}

/// Записать снимок состояния в произвольный путь (тестируемая часть
/// [`write_now`]).
pub fn write_now_to(shared: &Shared, path: &std::path::Path) {
    let snapshot = Snapshot::capture(shared);
    if let Err(e) = snapshot.write_to(path) {
        tracing::warn!("состояние демона не записано: {e}");
    }
}

/// Роль GUI-процесса: главное окно или окно результата перевода.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClientRole {
    MainWindow,
    ResultPopup,
}

/// Читать состояние демона в GUI-процессе и будить окно при изменениях.
///
/// Одноразовые события (фокус окна результата, фокус главного окна)
/// определяются по изменению счётчиков, поэтому не теряются, даже если
/// несколько обновлений состояния пришли между кадрами.
pub fn spawn_client(shared: Shared, role: ClientRole) {
    let path = state_path();
    let builder = std::thread::Builder::new()
        .name("daemon-state-client".to_owned())
        .spawn(move || {
            let mut last: Option<Snapshot> = None;
            loop {
                if let Some(snapshot) = Snapshot::read_from(&path) {
                    if last.as_ref() != Some(&snapshot) {
                        let previous = last.replace(snapshot.clone());
                        snapshot.apply(&shared);
                        // Одноразовые события — только для «своего» окна.
                        match role {
                            ClientRole::ResultPopup => {
                                let first = previous.is_none();
                                let changed = previous
                                    .as_ref()
                                    .is_some_and(|p| p.result_focus_seq != snapshot.result_focus_seq);
                                if first || changed {
                                    shared.request_translation_focus();
                                }
                            }
                            ClientRole::MainWindow => {
                                let changed = previous
                                    .as_ref()
                                    .is_some_and(|p| p.main_focus_seq != snapshot.main_focus_seq);
                                if changed {
                                    shared.request_main_focus();
                                }
                            }
                        }
                        shared.wake_ui();
                    }
                }
                std::thread::sleep(CLIENT_POLL_INTERVAL);
            }
        });
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток чтения состояния демона: {e}");
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::{TextLine, Shared};

    fn temp_state(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mst-state-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join(STATE_FILE_NAME)
    }

    /// Имя файла состояния — `mst-state.json` в каталоге XDG runtime.
    #[test]
    fn state_file_name_is_mst_state_json() {
        assert_eq!(
            state_path().file_name().and_then(|n| n.to_str()),
            Some(STATE_FILE_NAME)
        );
    }

    /// Снимок переносит текст, перевод, историю и флаги демона в GUI-процесс,
    /// не затирая локальный ввод пользователя (версия 0.95).
    #[test]
    fn snapshot_roundtrips_through_the_state_file() {
        let path = temp_state("roundtrip");
        let shared = Shared::new();
        {
            let mut s = shared.lock();
            s.status = "перевод области…".to_owned();
            s.ocr_status = "распознано за 120 мс".to_owned();
            s.ocr_paragraphs = vec![Paragraph {
                text: "первый".to_owned(),
                rect: [0; 4],
            }];
            s.ocr_lines = vec![TextLine {
                text: "первый".to_owned(),
                conf: 0.9,
                rect: [0; 4],
            }];
            s.translation = Some("готовый перевод".to_owned());
            s.manual_result = Some("готовый перевод".to_owned());
            s.manual_status = "готово · Google".to_owned();
            s.copy_pending = true;
            s.snip_active = true;
        }
        shared.push_history(
            "исходный".to_owned(),
            "перевод".to_owned(),
            "Google".to_owned(),
            false,
        );
        let snapshot = Snapshot::capture(&shared);
        snapshot.write_to(&path).expect("запись состояния");

        let back = Snapshot::read_from(&path).expect("чтение состояния");
        assert_eq!(back, snapshot);
        assert_eq!(back.ocr_text, "первый");
        assert_eq!(back.translation.as_deref(), Some("готовый перевод"));
        assert!(back.copy_pending);
        assert!(back.snip_active);
        assert_eq!(back.history.len(), 1);

        // Перенос в «другой процесс»: локальный ввод остаётся нетронутым.
        let client = Shared::new();
        client.lock().manual_source = "мой текст".to_owned();
        back.apply(&client);
        let s = client.lock();
        assert_eq!(s.manual_source, "мой текст");
        assert_eq!(s.status, "перевод области…");
        assert_eq!(s.manual_status, "готово · Google");
        assert_eq!(s.ocr_paragraphs.len(), 1);
        assert_eq!(s.ocr_paragraphs[0].text, "первый");
        assert!(s.ocr_lines.is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    /// Отсутствующий файл состояния — не ошибка: GUI просто ждёт демон.
    #[test]
    fn missing_state_file_reads_as_none() {
        let path = temp_state("missing");
        let _ = std::fs::remove_file(&path);
        assert!(Snapshot::read_from(&path).is_none());
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    /// Пустой распознанный текст не создаёт пустых абзацев.
    #[test]
    fn empty_ocr_text_yields_no_paragraphs() {
        assert!(paragraphs_from_text("").is_empty());
        assert!(paragraphs_from_text("   ").is_empty());
        assert_eq!(paragraphs_from_text("a\nb").len(), 2);
    }

    /// Свежий перевод публикуется в файл состояния немедленно (0.97.3): окно
    /// результата пересоздаётся сразу после перевода области и должно с первого
    /// кадра прочитать новый текст, а не прошлый.
    #[test]
    fn write_now_publishes_the_fresh_translation() {
        let path = temp_state("write-now");
        let shared = Shared::new();
        shared.lock().translation = Some("прошлый перевод".to_owned());
        write_now_to(&shared, &path);
        assert_eq!(
            Snapshot::read_from(&path).and_then(|s| s.translation),
            Some("прошлый перевод".to_owned())
        );

        shared.lock().translation = Some("свежий перевод области".to_owned());
        shared.lock().copy_pending = true;
        write_now_to(&shared, &path);
        let snapshot = Snapshot::read_from(&path).expect("снимок прочитан");
        assert_eq!(snapshot.translation.as_deref(), Some("свежий перевод области"));
        assert!(snapshot.copy_pending, "просьба о копировании тоже публикуется");
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}
