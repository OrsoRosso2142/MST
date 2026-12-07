//! Отдельное окно ручного перевода текста в стиле Google Translate (Windows 2000).
//!
//! Окно создаётся как `deferred viewport` egui (`ctx.show_viewport_deferred`):
//! у него собственный цикл перерисовки, его можно открыть/закрыть в любой момент,
//! а закрытие крестиком `×` скрывает только это окно, не завершая программу.
//!
//! Перевод использует тот же пайплайн, что и автоперевод (`translate::worker`,
//! `Job::TranslateManual`): выбранный движок (Google, Yandex, OpenRouter), прокси,
//! API‑ключи, LRU‑кэш и глоссарий. Видимость, позиция и размер окна хранятся в
//! `~/.config/screen-translator/config.json` (`ui.manual_translate_window*`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2};

use crate::config::{self, Config, Store};
use crate::shared::Shared;
use crate::theme;
use crate::translate::worker::{Job, JobSender};

/// Стабильный идентификатор вьюпорта окна ручного перевода.
const VIEWPORT_SALT: &str = "mst-manual-translate-window";
/// Заголовок окна.
pub const TITLE: &str = "MST — ручной перевод";
/// Размер окна по умолчанию (точки).
pub const DEFAULT_SIZE: (f32, f32) = (520.0, 430.0);
/// Минимальный размер окна (точки).
///
/// Ширина 440 px гарантирует, что строка выбора языков и кнопка «Копировать»
/// помещаются целиком без обрезания справа.
pub const MIN_SIZE: (f32, f32) = (440.0, 300.0);
/// Задержка автоперевода после последнего нажатия клавиши (debounce), мс.
///
/// Увеличена с 300 до **800 мс** (версия 0.63.1): во время обычного набора
/// слова промежуточные запросы к бесплатному Google больше не уходят, а перевод
/// по клавише `Enter` по-прежнему запускается мгновенно.
pub const AUTOTRANSLATE_DEBOUNCE_MS: u64 = 800;
/// Минимальный интервал между автоматическими запросами ручного перевода, мс.
///
/// Даже если пользователь печатает непрерывно, автоперевод отправляет не
/// больше одного запроса за **1.3 с** — это заметно снижает риск `HTTP 429`
/// у бесплатного endpoint Google (версия 0.63.1).
pub const AUTO_REQUEST_MIN_INTERVAL_MS: u64 = 1_300;
/// Высота компактной верхней полоски с кнопками `_` и `×` (точки).
pub const TOP_STRIP_HEIGHT: f32 = 20.0;
/// Сторона кнопок «Свернуть» и «Закрыть» (точки).
pub const WINDOW_BUTTON_SIZE: f32 = 16.0;

/// id вьюпорта окна ручного перевода.
pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of(VIEWPORT_SALT)
}

/// Прямоугольники кнопок «Свернуть» (`_`) и «Закрыть» (`×`) в верхней полоске.
///
/// Обе кнопки квадратные (`16×16`) и прижаты к правому верхнему углу.
pub fn title_buttons(area: egui::Rect) -> (egui::Rect, egui::Rect) {
    let side = WINDOW_BUTTON_SIZE
        .min(area.height().max(0.0))
        .min((area.width() * 0.5).max(0.0));
    let top = area.center().y - side * 0.5;
    let close = egui::Rect::from_min_size(
        egui::pos2(area.right() - 2.0 - side, top),
        vec2(side, side),
    );
    let minimize = egui::Rect::from_min_size(
        egui::pos2(close.left() - 4.0 - side, top),
        vec2(side, side),
    );
    (minimize, close)
}

/// Сколько ещё ждать перед следующим автоматическим запросом.
///
/// Учитываются два ограничения (версия 0.63.1):
/// * минимальный интервал [`AUTO_REQUEST_MIN_INTERVAL_MS`] с прошлого
///   автоматического запроса;
/// * пауза (cooldown) после `HTTP 429` — `cooldown_until`.
///
/// Возвращает `Duration::ZERO`, если автозапрос можно отправлять прямо сейчас.
pub fn auto_request_wait(
    now: Instant,
    last_auto_request: Option<Instant>,
    cooldown_until: Option<Instant>,
) -> Duration {
    let mut wait = Duration::ZERO;
    if let Some(last) = last_auto_request {
        let interval = Duration::from_millis(AUTO_REQUEST_MIN_INTERVAL_MS);
        let elapsed = now.saturating_duration_since(last);
        if elapsed < interval {
            wait = interval - elapsed;
        }
    }
    if let Some(until) = cooldown_until
        && until > now
    {
        wait = wait.max(until.duration_since(now));
    }
    wait
}

/// Показать окно ручного перевода, если оно включено в настройках.
///
/// Вызывается каждый кадр; пока флаг `ui.manual_translate_window` включён,
/// вьюпорт существует. После выключения egui закрывает его сам.
pub fn show(ctx: &egui::Context, shared: Shared, store: Arc<Store>, job_tx: JobSender) {
    let cfg = store.snapshot();
    if !cfg.ui.manual_translate_window {
        // Окно скрыто — его область не должна маскироваться в OCR.
        shared.set_manual_window_rect(None);
        return;
    }
    let (width, height) = cfg.ui.manual_translate_window_size.unwrap_or(DEFAULT_SIZE);
    let mut builder = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_app_id(crate::icon::APP_ID)
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size([width.max(MIN_SIZE.0), height.max(MIN_SIZE.1)])
        .with_min_inner_size([MIN_SIZE.0, MIN_SIZE.1])
        .with_icon(crate::icon::shared());
    if let Some((x, y)) = cfg.ui.manual_translate_window_pos {
        builder = builder.with_position(egui::pos2(x, y));
    }
    ctx.show_viewport_deferred(viewport_id(), builder, move |ui, _class| {
        draw(ui, &shared, &store, &job_tx);
    });
}

/// Белое «вдавленное» поле с классическим скроллбаром Win2000 фиксированной
/// высоты; содержимое задаёт `add`.
fn field(ui: &mut egui::Ui, id: &str, height: f32, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height.max(24.0)), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, theme::FIELD_BG);
    theme::bevel(ui.painter(), rect, false);
    let inner = rect.shrink(3.0);
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
        |ui| {
            theme::scroll_area(ui, id, Some(inner.height()), true, add);
        },
    );
}

/// Сохранить настройки перевода.
fn save_translate(store: &Arc<Store>, f: impl FnOnce(&mut config::TranslateConfig)) {
    if let Err(e) = store.update(|c| f(&mut c.translate)) {
        tracing::warn!("не удалось сохранить настройки перевода: {e:#}");
    }
}


/// Содержимое окна ручного перевода.
fn draw(ui: &mut egui::Ui, shared: &Shared, store: &Arc<Store>, job_tx: &JobSender) {
    let ctx = ui.ctx().clone();
    let cfg = store.snapshot();
    let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    let released = ctx.input(|i| i.pointer.any_released());
    // Enter (без Shift) отправляет текст на перевод; Shift+Enter оставляет
    // перенос строки. Ctrl+Enter тоже работает.
    let submit_key =
        focused && ctx.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
    let debounce = Duration::from_millis(AUTOTRANSLATE_DEBOUNCE_MS);
    let (
        mut input,
        result,
        status,
        error,
        translating,
        mut last_edit,
        last_request,
        last_auto_request,
        cooldown_until,
    ) = {
        let s = shared.lock();
        (
            s.manual_source.clone(),
            s.manual_result.clone(),
            s.manual_status.clone(),
            s.manual_error.clone(),
            s.manual_translating,
            s.manual_last_edit,
            s.manual_last_request.clone(),
            s.manual_last_auto_request,
            s.manual_cooldown_until,
        )
    };
    let outer_rect = ui.max_rect();

    // Экранный прямоугольник окна — OCR-воркер закрашивает его, чтобы не
    // распознавать собственный перевод по кругу.
    let window_rect = ctx
        .input(|i| {
            let vp = i.viewport();
            if vp.minimized.unwrap_or(false) {
                None
            } else {
                vp.outer_rect
            }
        })
        .map(|r| crate::shared::physical_rect(r, ctx.pixels_per_point()));
    shared.set_manual_window_rect(window_rect);

    // Серый фон Win2000 на всю область окна.
    ui.painter()
        .rect_filled(outer_rect, egui::CornerRadius::ZERO, theme::FACE);

    // Компактная верхняя полоска: название и две маленькие кнопки `_` и `×`.
    let strip_rect = egui::Panel::top("mst-manual-top")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 3,
            right: 3,
            top: 6,
            bottom: 0,
        }))
        .show(ui, |ui| {
            let (strip_rect, strip) = ui.allocate_exact_size(
                vec2(ui.available_width(), TOP_STRIP_HEIGHT),
                egui::Sense::click_and_drag(),
            );
            let painter = ui.painter();
            // Контрастный тёмно-синий градиентный заголовок Win2000
            // (`#0A246A → #A6CAF0`) — такой же, как в главном окне, вместо
            // прежней серой шапки (версия 0.63.1).
            theme::title_bar_background(painter, strip_rect, focused, 1.0);
            theme::text_bold(
                painter,
                egui::pos2(strip_rect.left() + 6.0, strip_rect.center().y),
                egui::Align2::LEFT_CENTER,
                TITLE,
                egui::FontId::proportional(11.0),
                theme::TITLE_TEXT,
            );
            if strip.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if released {
                persist_geometry(&ctx, store, &cfg);
            }
            strip_rect
        })
        .inner;


    // Языки и поля — в центральной панели.
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 3,
            right: 3,
            top: 4,
            bottom: 3,
        }))
        .show(ui, |ui| {
            // Фон под перетаскивание окна за свободное место.
            let drag = ui.interact(
                ui.max_rect(),
                ui.id().with("mst-manual-drag"),
                egui::Sense::click_and_drag(),
            );

            // ---- Верхняя панель выбора языков ----
            let mut source_opts: Vec<(&str, &str)> =
                Vec::with_capacity(config::TRANSLATE_LANGS.len() + 1);
            source_opts.push(("auto", "Авто"));
            source_opts.extend(config::TRANSLATE_LANGS.iter().copied());
            ui.horizontal(|ui| {
                ui.label("Язык оригинала:");
                if let Some(code) = theme::combo(
                    ui,
                    "mst-manual-source",
                    112.0,
                    theme::label_for(&cfg.translate.source_lang, &source_opts),
                    &source_opts,
                ) {
                    let code = code.to_string();
                    save_translate(store, |c| c.source_lang = code);
                }
                // Обмен языков местами доступен только для конкретного языка
                // (для «Авто» менять нечего).
                let can_swap = cfg.translate.source_lang != "auto";
                if theme::button_enabled(ui, "⇄", can_swap).clicked() {
                    let source = cfg.translate.source_lang.clone();
                    let target = cfg.translate.target_lang.clone();
                    save_translate(store, |c| {
                        c.source_lang = target;
                        c.target_lang = source;
                    });
                }
                ui.label("Язык перевода:");
                if let Some(code) = theme::combo(
                    ui,
                    "mst-manual-target",
                    112.0,
                    theme::label_for(&cfg.translate.target_lang, &config::TRANSLATE_LANGS),
                    &config::TRANSLATE_LANGS,
                ) {
                    let code = code.to_string();
                    save_translate(store, |c| c.target_lang = code);
                }
            });
            ui.add_space(2.0);

            // ---- Поле ввода исходного текста ----
            let input_height = (ui.available_height() * 0.40).clamp(64.0, 200.0);
            let mut text_changed = false;
            field(ui, "mst-manual-input-scroll", input_height, |ui| {
                let edit = egui::TextEdit::multiline(&mut input)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY)
                    .desired_rows(3)
                    .hint_text("Введите или вставьте текст (Ctrl+V)…");
                if ui.add(edit).changed() {
                    text_changed = true;
                }
            });
            if text_changed {
                // Запоминаем время последнего редактирования для debounce (0.3 с).
                let edited_at = Instant::now();
                let mut s = shared.lock();
                s.manual_source = input.clone();
                s.manual_last_edit = Some(edited_at);
                drop(s);
                // Отсчёт debounce начинается заново от текущего нажатия.
                last_edit = Some(edited_at);
                ctx.request_repaint_after(debounce);
            }
            // Enter (без Shift) отправляет текст: убираем только что вставленный
            // TextEdit перенос строки, чтобы он не попал в перевод.
            if submit_key {
                if input.ends_with('\n') {
                    input.pop();
                }
                let mut s = shared.lock();
                s.manual_source = input.clone();
                s.manual_last_edit = None;
                last_edit = None;
            }
            ui.add_space(2.0);

            // ---- Кнопки под полем ввода ----
            let mut request = submit_key;
            ui.horizontal(|ui| {
                if theme::button_enabled(ui, "Перевести", !translating && !input.trim().is_empty())
                    .clicked()
                {
                    request = true;
                }
                if theme::button(ui, "Очистить").clicked() {
                    input.clear();
                    let mut s = shared.lock();
                    s.manual_source.clear();
                    s.manual_result = None;
                    s.manual_status = "ожидание".to_owned();
                    s.manual_error = None;
                    s.manual_last_edit = None;
                    s.manual_last_request = None;
                    last_edit = None;
                }
                ui.add_space(6.0);
                ui.label("Enter — перевести, Shift+Enter — новая строка");
            });

            // Debounce: автоперевод через 0.8 с после последнего нажатия клавиши,
            // если текст не пустой и ещё не переводился. Дополнительно
            // выдерживаются минимальный интервал между автозапросами и пауза
            // после HTTP 429 (версия 0.63.1).
            let now = Instant::now();
            let trimmed = input.trim().to_string();
            let auto_due = matches!(last_edit, Some(t) if now.duration_since(t) >= debounce);
            if let Some(t) = last_edit {
                let elapsed = now.duration_since(t);
                if elapsed < debounce {
                    ctx.request_repaint_after(debounce - elapsed);
                }
            }
            let wait = auto_request_wait(now, last_auto_request, cooldown_until);
            let auto_pending = auto_due
                && !trimmed.is_empty()
                && last_request.as_deref() != Some(trimmed.as_str())
                && !translating
                && !wait.is_zero();
            if auto_pending {
                // Перепроверить условие, когда истекут интервал/cooldown.
                ctx.request_repaint_after(wait);
            }
            let need_auto = auto_due
                && !trimmed.is_empty()
                && last_request.as_deref() != Some(trimmed.as_str())
                && !translating
                && wait.is_zero();
            if !translating && !trimmed.is_empty() && (request || need_auto) {
                {
                    let mut s = shared.lock();
                    s.manual_source = input.clone();
                    s.manual_last_request = Some(trimmed.clone());
                    s.manual_last_edit = None;
                    if need_auto {
                        // Запоминаем момент автозапроса для минимального
                        // интервала со следующим (0.63.1).
                        s.manual_last_auto_request = Some(now);
                    }
                }
                shared.set_manual_status("перевод…");
                let _ = job_tx.send(Job::TranslateManual(trimmed));
            }
            ui.add_space(2.0);

            // ---- Строка статуса и кнопка «Копировать» ----
            let out_height = (ui.available_height() - 26.0).max(40.0);
            ui.horizontal(|ui| {
                // Кнопка «Копировать» прижата к правому краю и всегда видна,
                // а статус обрезается троеточием и не выталкивает её.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let has_result = result
                        .as_deref()
                        .map(|t| !t.trim().is_empty())
                        .unwrap_or(false);
                    if theme::button_enabled(ui, "Копировать", has_result).clicked()
                        && let Some(text) = &result
                    {
                        ui.ctx().copy_text(text.clone());
                    }
                    if translating {
                        ui.spinner();
                    }
                    let (text, color) = if let Some(err) = &error {
                        (format!("ошибка: {err}"), theme::ERROR_TEXT)
                    } else {
                        (status.clone(), theme::TEXT)
                    };
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).color(color)).truncate(),
                    );
                });
            });
            ui.add_space(2.0);

            // ---- Поле готового перевода ----
            field(ui, "mst-manual-output-scroll", out_height, |ui| {
                match result.as_deref().map(str::trim) {
                    Some(text) if !text.is_empty() => {
                        ui.label(egui::RichText::new(text).size(cfg.ui.font_size));
                    }
                    _ if translating => {
                        ui.label("Перевод…");
                    }
                    _ => {
                        ui.label("Перевод появится здесь.");
                    }
                }
            });

            if drag.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        });


    // Растягивание за 4 края и 4 угла (окно без системных украшений).
    if let Some(direction) = theme::resize_handles(ui, outer_rect) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
    if let Some(direction) = theme::resize_grip(ui, outer_rect) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }

    // Тонкая 2 px рамка окна.
    theme::thin_window_border(ui.painter(), outer_rect);

    // Кнопки `_` и `×` создаются последними — они приоритетнее зон ресайза.
    let (minimize_rect, close_rect) = title_buttons(strip_rect);
    let minimize = ui.interact(
        minimize_rect,
        ui.id().with("mst-manual-minimize"),
        egui::Sense::click(),
    );
    let close = ui.interact(
        close_rect,
        ui.id().with("mst-manual-close"),
        egui::Sense::click(),
    );
    {
        let painter = ui.painter();
        theme::window_button(
            painter,
            minimize_rect,
            minimize.is_pointer_button_down_on(),
            theme::WindowGlyph::Minimize,
        );
        theme::window_button(
            painter,
            close_rect,
            close.is_pointer_button_down_on(),
            theme::WindowGlyph::Close,
        );
    }
    if minimize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    // Крестик скрывает только окно ручного перевода — программа продолжает работу.
    if close.clicked() || close_requested {
        if close_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        persist_geometry(&ctx, store, &cfg);
        hide(&ctx, store);
    }

    // Собственный цикл перерисовки: статус «идёт перевод» обновляется сразу.
    ctx.request_repaint_after(Duration::from_millis(200));
}

/// Скрыть окно ручного перевода (не завершая программу).
fn hide(ctx: &egui::Context, store: &Arc<Store>) {
    if let Err(e) = store.update(|c| c.ui.manual_translate_window = false) {
        tracing::warn!("не удалось скрыть окно ручного перевода: {e:#}");
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
}

/// Сохранить позицию и размер окна ручного перевода (только если изменились).
fn persist_geometry(ctx: &egui::Context, store: &Arc<Store>, cfg: &Config) {
    let (outer, inner) = ctx.input(|i| {
        let viewport = i.viewport();
        (viewport.outer_rect, viewport.inner_rect)
    });
    let Some(outer) = outer else {
        // Wayland не сообщает координаты окна — сохранять нечего.
        return;
    };
    let pos = (outer.min.x, outer.min.y);
    let size = inner.map(|rect| (rect.width(), rect.height()));
    let pos_changed = cfg
        .ui
        .manual_translate_window_pos
        .is_none_or(|(x, y)| (x - pos.0).abs() > 0.5 || (y - pos.1).abs() > 0.5);
    let size_changed = match (size, cfg.ui.manual_translate_window_size) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() > 0.5 || (a.1 - b.1).abs() > 0.5,
        (Some(_), None) => true,
        (None, _) => false,
    };
    if !pos_changed && !size_changed {
        return;
    }
    if let Err(e) = store.update(|c| {
        c.ui.manual_translate_window_pos = Some(pos);
        if let Some(size) = size {
            c.ui.manual_translate_window_size = Some(size);
        }
    }) {
        tracing::warn!("не удалось сохранить геометрию окна ручного перевода: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_id_is_stable() {
        assert_eq!(viewport_id(), viewport_id());
    }

    /// Минимальный размер окна вмещает языки, поле ввода, кнопки и поле вывода;
    /// ширины достаточно, чтобы кнопка «Копировать» не обрезалась.
    #[test]
    fn minimum_size_fits_the_whole_layout() {
        assert!(MIN_SIZE.0 >= 440.0, "мин. ширина {}", MIN_SIZE.0);
        assert!(MIN_SIZE.1 >= 300.0, "мин. высота {}", MIN_SIZE.1);
        assert!(DEFAULT_SIZE.0 >= 480.0, "стартовая ширина {}", DEFAULT_SIZE.0);
        assert!(MIN_SIZE.0 < DEFAULT_SIZE.0);
        assert!(MIN_SIZE.1 < DEFAULT_SIZE.1);
        // Кнопка «Копировать» (~110 px) + отступы помещаются в минимальную ширину.
        assert!(MIN_SIZE.0 >= 110.0 + 40.0, "кнопке «Копировать» мало места");
    }

    /// Автоперевод запускается через 0.8 с после последнего нажатия клавиши
    /// (увеличено с 0.3 с в версии 0.63.1, чтобы не упираться в HTTP 429).
    #[test]
    fn autotranslate_debounce_is_800ms() {
        assert_eq!(AUTOTRANSLATE_DEBOUNCE_MS, 800);
        assert_eq!(
            Duration::from_millis(AUTOTRANSLATE_DEBOUNCE_MS),
            Duration::from_millis(800)
        );
    }

    /// Минимальный интервал между автозапросами — 1.2–1.5 с (здесь 1.3 с).
    #[test]
    fn auto_request_interval_is_between_1_2_and_1_5_seconds() {
        assert!(
            (1_200..=1_500).contains(&AUTO_REQUEST_MIN_INTERVAL_MS),
            "интервал {} мс вне диапазона 1.2–1.5 с",
            AUTO_REQUEST_MIN_INTERVAL_MS
        );
    }

    /// Автозапрос ждёт истечения минимального интервала.
    #[test]
    fn auto_request_waits_for_the_minimum_interval() {
        let now = Instant::now();
        let last = now - Duration::from_millis(200);
        let wait = auto_request_wait(now, Some(last), None);
        assert_eq!(
            wait,
            Duration::from_millis(AUTO_REQUEST_MIN_INTERVAL_MS - 200)
        );
        // Интервал выдержан — можно отправлять сразу.
        let last = now - Duration::from_millis(AUTO_REQUEST_MIN_INTERVAL_MS);
        assert!(auto_request_wait(now, Some(last), None).is_zero());
        assert!(auto_request_wait(now, None, None).is_zero());
    }

    /// Пауза после HTTP 429 блокирует автозапросы (cooldown 5–10 с).
    #[test]
    fn auto_request_respects_the_http_429_cooldown() {
        let now = Instant::now();
        let until = now + Duration::from_secs(8);
        let wait = auto_request_wait(now, None, Some(until));
        assert_eq!(wait, Duration::from_secs(8));
        // Истёкшая пауза больше не мешает.
        let past = now - Duration::from_secs(1);
        assert!(auto_request_wait(now, None, Some(past)).is_zero());
        // Cooldown и минимальный интервал берутся как максимум.
        let last = now - Duration::from_millis(100);
        let wait = auto_request_wait(now, Some(last), Some(now + Duration::from_secs(2)));
        assert_eq!(wait, Duration::from_secs(2));
    }

    /// Верхняя полоска содержит ровно две компактные кнопки `_` и `×` справа.
    #[test]
    fn title_buttons_are_compact_and_right_aligned() {
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(400.0, TOP_STRIP_HEIGHT));
        let (minimize, close) = title_buttons(area);
        assert_eq!(minimize.size(), vec2(WINDOW_BUTTON_SIZE, WINDOW_BUTTON_SIZE));
        assert_eq!(close.size(), vec2(WINDOW_BUTTON_SIZE, WINDOW_BUTTON_SIZE));
        assert!(area.contains_rect(minimize), "кнопка `_` вне полоски");
        assert!(area.contains_rect(close), "кнопка `×` вне полоски");
        assert!(close.right() <= area.right(), "кнопка `×` выходит за край");
        assert!(
            minimize.right() < close.left(),
            "кнопки `_` и `×` перекрываются"
        );
    }

    /// Окно рисуется без окна/GPU и не паникует (дефолтные виджеты Win2000).
    #[test]
    fn window_renders_headless() {
        egui::__run_test_ui(|ui| {
            theme::apply(ui.ctx(), 13.0);
            let shared = Shared::new();
            let store = Arc::new(Store::ephemeral(Config::default()));
            let (tx, _rx) = std::sync::mpsc::channel::<Job>();
            draw(ui, &shared, &store, &tx);
        });
    }
}

