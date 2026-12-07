//! Отдельное окно ручного перевода текста в стиле Google Translate (Windows 2000).
//!
//! Окно создаётся как `deferred viewport` egui (`ctx.show_viewport_deferred`):
//! у него собственный цикл перерисовки, его можно открыть/закрыть в любой момент,
//! а закрытие крестиком `×` скрывает только это окно, не завершая программу.
//!
//! Перевод использует тот же пайплайн, что и автоперевод (`translate::worker`,
//! `Job::TranslateManual`): выбранный движок (Google, Yandex, Lingva,
//! MyMemory, OpenRouter), прокси, API‑ключи, LRU‑кэш и глоссарий. Видимость,
//! позиция и размер окна хранятся в
//! `~/.config/mst/config.json` (`ui.manual_translate_window*`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2};

use crate::config::{self, Config, Store};
use crate::shared::Shared;
use crate::theme;
use crate::translate::EngineKind;
use crate::translate::worker::{Job, JobSender};

/// Стабильный идентификатор вьюпорта окна ручного перевода.
const VIEWPORT_SALT: &str = "mst-manual-translate-window";
/// Заголовок окна.
pub const TITLE: &str = "MST — ручной перевод";
/// Размер окна по умолчанию (точки). Увеличен в 0.65: строка выбора
/// движка/провайдера, подсказка `Enter — перевести, Shift+Enter — новая строка`
/// и кнопки помещаются целиком.
pub const DEFAULT_SIZE: (f32, f32) = (600.0, 460.0);
/// Минимальный размер окна (точки).
///
/// Ширина 480 px гарантирует, что строка «Движок / провайдер» (подпись +
/// выпадающий список), выбор языков, подсказка и кнопка «Копировать»
/// помещаются без обрезания справа; высота 360 px оставляет место под нижнюю
/// 3D-рамку поля перевода.
pub const MIN_SIZE: (f32, f32) = (480.0, 360.0);
/// Задержка автоперевода после последнего нажатия клавиши (debounce), мс.
///
/// Увеличена до **1500 мс** (версия 0.64): во время обычного набора слова
/// промежуточные запросы к бесплатному Google больше не уходят, а перевод по
/// клавише `Enter` или кнопке «Перевести» запускается мгновенно.
pub const AUTOTRANSLATE_DEBOUNCE_MS: u64 = 1_500;
/// Минимальный интервал между автоматическими запросами ручного перевода, мс.
///
/// Даже если пользователь печатает непрерывно, автоперевод отправляет не
/// больше одного запроса за **1.5 с** — в паре с rate-limit воркера это
/// исключает `HTTP 429` у бесплатного endpoint Google (версия 0.64).
pub const AUTO_REQUEST_MIN_INTERVAL_MS: u64 = 1_500;
/// Высота синей верхней полоски с кнопками `_`, `□` и `×` (точки).
pub const TOP_STRIP_HEIGHT: f32 = 22.0;
/// Сторона кнопок заголовка (`_`, `□`, `×`), точки.
pub const WINDOW_BUTTON_SIZE: f32 = theme::TITLE_BUTTON_SIZE;
/// Внутренний отступ содержимого окна от 3D-рамки (точки).
pub const WINDOW_MARGIN: f32 = 10.0;
/// Дополнительный правый отступ группы кнопок `_`, `□`, `×` от края синей
/// полоски (точки): кнопка `×` больше не упирается в правую 3D-рамку окна
/// (версия 0.65.1).
pub const TITLE_BUTTONS_RIGHT_GAP: f32 = 6.0;
/// Нижний отступ под полем перевода, чтобы вдавленная 3D-рамка не срезалась.
pub const BOTTOM_MARGIN: f32 = 12.0;

/// id вьюпорта окна ручного перевода.
pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of(VIEWPORT_SALT)
}

/// Прямоугольники кнопок «Свернуть» (`_`), «На весь экран» (`□`) и «Закрыть»
/// (`×`) в синей верхней полоске. Геометрия общая с главным окном
/// ([`theme::window_title_buttons`]), но вся группа сдвинута влево на
/// [`TITLE_BUTTONS_RIGHT_GAP`] px: `×` не упирается в правую 3D-рамку окна
/// (версия 0.65.1).
pub fn title_buttons(area: egui::Rect) -> (egui::Rect, egui::Rect, egui::Rect) {
    let (minimize, maximize, close) = theme::window_title_buttons(area);
    let shift = egui::vec2(-TITLE_BUTTONS_RIGHT_GAP, 0.0);
    (
        minimize.translate(shift),
        maximize.translate(shift),
        close.translate(shift),
    )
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
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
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

    // Запрос перевода: Enter, кнопка «Перевести» или смена провайдера.
    let mut request = submit_key;
    let mut provider_changed = false;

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

    // Синяя полоска заголовка: название и три кнопки `_`, `□`, `×`.
    let strip_rect = egui::Panel::top("mst-manual-top")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: WINDOW_MARGIN as i8,
            right: WINDOW_MARGIN as i8,
            top: 8,
            bottom: 0,
        }))
        .show(ui, |ui| {
            let strip_height = TOP_STRIP_HEIGHT.max(WINDOW_BUTTON_SIZE + 6.0);
            let (strip_rect, strip) = ui.allocate_exact_size(
                vec2(ui.available_width(), strip_height),
                egui::Sense::click_and_drag(),
            );
            let painter = ui.painter();
            // Контрастный тёмно-синий градиентный заголовок Win2000
            // (`#0A246A → #A6CAF0`) — такой же, как в главном окне, вместо
            // прежней серой шапки (версия 0.64).
            // Всегда синий градиент (без серой неактивной шапки), версия 0.64.
            theme::title_bar_background(painter, strip_rect, true, 1.0);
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
            // Двойной клик по синему заголовку разворачивает/восстанавливает.
            if strip.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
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
            left: WINDOW_MARGIN as i8,
            right: WINDOW_MARGIN as i8,
            // Нижний отступ 12 px: вдавленная 3D-рамка поля перевода и
            // ресайз-грип не срезаются нижним краем окна (версия 0.64).
            top: 6,
            bottom: BOTTOM_MARGIN as i8,
        }))
        .show(ui, |ui| {
            // Фон под перетаскивание окна за свободное место.
            let drag = ui.interact(
                ui.max_rect(),
                ui.id().with("mst-manual-drag"),
                egui::Sense::click_and_drag(),
            );

            // ---- Движок / провайдер перевода (версия 0.65) ----
            // Отдельная строка над языками: подпись и `ComboBox` не сжимаются и
            // не обрезаются даже при минимальной ширине окна.
            ui.horizontal_wrapped(|ui| {
                ui.label("Движок / провайдер:");
                let engine_opts: Vec<(&str, &str)> = EngineKind::ALL
                    .iter()
                    .map(|kind| (kind.id(), kind.label()))
                    .collect();
                let current = EngineKind::parse(&cfg.translate.engine);
                if let Some(id) = theme::combo(
                    ui,
                    "mst-manual-engine",
                    190.0,
                    current.label(),
                    &engine_opts,
                ) {
                    // Выбор сохраняется в config.json и сразу применяется к
                    // следующему переводу: непустой текст переводится заново
                    // уже через выбранный провайдер.
                    let id = id.to_string();
                    save_translate(store, |c| c.engine = id);
                    provider_changed = true;
                }
            });
            ui.add_space(2.0);

            // ---- Верхняя панель выбора языков ----
            let mut source_opts: Vec<(&str, &str)> =
                Vec::with_capacity(config::TRANSLATE_LANGS.len() + 1);
            source_opts.push(("auto", "Авто"));
            source_opts.extend(config::TRANSLATE_LANGS.iter().copied());
            // При сужении окна языковая строка переносится, а не обрезается.
            ui.horizontal_wrapped(|ui| {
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
                let button = theme::square_button(ui, 22.0, can_swap);
                let pressed = can_swap && button.is_pointer_button_down_on();
                let arrow_rect = if pressed {
                    button.rect.shrink(4.0).translate(vec2(1.0, 1.0))
                } else {
                    button.rect.shrink(4.0)
                };
                theme::paint_swap_arrows(
                    ui.painter(),
                    arrow_rect,
                    if can_swap {
                        theme::TEXT
                    } else {
                        theme::BEVEL_SHADOW
                    },
                );
                if theme::tooltip(
                    button,
                    "Поменять языки оригинала и перевода местами",
                )
                .clicked()
                    && can_swap
                {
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
                // Запоминаем время последнего редактирования для debounce (1.5 с).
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
            // Увеличенные отступы между кнопками (10 px) и перенос подсказки
            // на новую строку, чтобы она не обрезалась справа (версия 0.64).
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if theme::tooltip(
                    theme::button_enabled(ui, "Перевести", !translating && !input.trim().is_empty()),
                    "Перевести введённый текст выбранным движком",
                )
                .clicked()
                {
                    request = true;
                }
                if theme::tooltip(
                    theme::button(ui, "Очистить"),
                    "Очистить поле ввода и результат перевода",
                )
                .clicked()
                {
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

            // Debounce: автоперевод через 1.5 с после последнего нажатия клавиши,
            // если текст не пустой и ещё не переводился. Дополнительно
            // выдерживаются минимальный интервал между автозапросами и пауза
            // после HTTP 429 (версия 0.64).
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
            if !trimmed.is_empty()
                && (request || need_auto)
                && (!translating || provider_changed)
            {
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
                if job_tx.send(Job::TranslateManual(trimmed)).is_err() {
                    shared.set_manual_error("канал перевода закрыт");
                }
            }
            ui.add_space(2.0);

            // ---- Строка статуса и кнопка «Копировать» ----
            // Поле занимает всё оставшееся место; 12 px нижнего отступа панели
            // отделяют его вдавленную рамку от края окна (версия 0.64).
            let out_height = ui.available_height().max(40.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                // Кнопка «Копировать» прижата к правому краю и всегда видна,
                // а статус обрезается троеточием и не выталкивает её.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let has_result = result
                        .as_deref()
                        .map(|t| !t.trim().is_empty())
                        .unwrap_or(false);
                    if theme::tooltip(
                        theme::button_enabled(ui, "Копировать", has_result),
                        "Скопировать перевод в буфер обмена",
                    )
                    .clicked()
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

    // Замкнутая объёмная 3D-рамка по всему периметру, включая нижнюю грань
    // (версия 0.64): поле перевода больше не срезается краем окна.
    theme::window_border(ui.painter(), outer_rect);

    // Кнопки `_`, `□`, `×` создаются последними — они приоритетнее зон ресайза.
    let (minimize_rect, maximize_rect, close_rect) = title_buttons(strip_rect);
    let minimize = ui.interact(
        minimize_rect,
        ui.id().with("mst-manual-minimize"),
        egui::Sense::click(),
    );
    let maximize = ui.interact(
        maximize_rect,
        ui.id().with("mst-manual-maximize"),
        egui::Sense::click(),
    );
    let close = ui.interact(
        close_rect,
        ui.id().with("mst-manual-close"),
        egui::Sense::click(),
    );
    let minimize = theme::tooltip(minimize, "Свернуть окно ручного перевода");
    let maximize = theme::tooltip(
        maximize,
        if maximized {
            "Восстановить размер окна ручного перевода"
        } else {
            "Развернуть окно ручного перевода на весь экран"
        },
    );
    let close = theme::tooltip(close, "Скрыть окно ручного перевода");
    {
        let painter = ui.painter();
        theme::window_button(
            painter,
            minimize_rect,
            minimize.is_pointer_button_down_on(),
            theme::WindowGlyph::Minimize,
        );
        let glyph = if maximized {
            theme::WindowGlyph::Restore
        } else {
            theme::WindowGlyph::Maximize
        };
        theme::window_button(
            painter,
            maximize_rect,
            maximize.is_pointer_button_down_on(),
            glyph,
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
    if maximize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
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
        assert!(MIN_SIZE.0 >= 460.0, "мин. ширина {}", MIN_SIZE.0);
        assert!(MIN_SIZE.1 >= 340.0, "мин. высота {}", MIN_SIZE.1);
        assert!(DEFAULT_SIZE.0 >= 560.0, "стартовая ширина {}", DEFAULT_SIZE.0);
        assert!(DEFAULT_SIZE.1 >= 440.0, "стартовая высота {}", DEFAULT_SIZE.1);
        assert!(MIN_SIZE.0 < DEFAULT_SIZE.0);
        assert!(MIN_SIZE.1 < DEFAULT_SIZE.1);
        // Кнопка «Копировать» (~110 px) + подсказка помещаются в мин. ширину.
        assert!(MIN_SIZE.0 >= 110.0 + 40.0, "кнопке «Копировать» мало места");
        // Нижний отступ 10–12 px, чтобы рамка поля перевода не срезалась.
        assert!(
            (10.0..=12.0).contains(&BOTTOM_MARGIN),
            "нижний отступ {BOTTOM_MARGIN} px"
        );
        assert!(
            (8.0..=12.0).contains(&WINDOW_MARGIN),
            "боковой отступ {WINDOW_MARGIN} px"
        );
    }

    /// В окне ручного перевода доступны все восемь провайдеров, включая новые
    /// бесплатные Lingva Translate, MyMemory и Bing / Edge; строка селектора
    /// помещается в минимальную ширину (версия 0.73).
    #[test]
    fn provider_selector_lists_all_eight_engines() {
        let labels: Vec<&str> = EngineKind::ALL.iter().map(|kind| kind.label()).collect();
        assert_eq!(
            labels,
            vec![
                "Google (бесплатный)",
                "Yandex (бесплатный)",
                "Lingva Translate (бесплатный)",
                "MyMemory (бесплатный)",
                "Bing / Edge (бесплатный)",
                "Google Cloud v2",
                "Yandex Cloud v2",
                "OpenRouter",
            ]
        );
        // Подпись «Движок / провайдер» (~120 px) + ComboBox 190 px + отступы.
        assert!(
            MIN_SIZE.0 >= 120.0 + 190.0 + 2.0 * WINDOW_MARGIN,
            "минимальная ширина {} px не вмещает селектор движка",
            MIN_SIZE.0
        );
        // Выбор провайдера сохраняется в конфиг как строка движка.
        for kind in EngineKind::ALL {
            assert_eq!(EngineKind::parse(kind.id()), kind);
            assert!(!kind.label().is_empty());
        }
        assert_eq!(EngineKind::parse("yandex_free"), EngineKind::YandexFree);
    }

    /// Автоперевод запускается через 1.5 с после последнего нажатия клавиши
    /// (версия 0.64: защита от HTTP 429).
    #[test]
    fn autotranslate_debounce_is_1500ms() {
        assert_eq!(AUTOTRANSLATE_DEBOUNCE_MS, 1_500);
        assert_eq!(
            Duration::from_millis(AUTOTRANSLATE_DEBOUNCE_MS),
            Duration::from_millis(1_500)
        );
    }

    /// Минимальный интервал между автозапросами — 1.5–2.0 с (здесь 1.5 с).
    #[test]
    fn auto_request_interval_is_between_1_5_and_2_seconds() {
        assert!(
            (1_500..=2_000).contains(&AUTO_REQUEST_MIN_INTERVAL_MS),
            "интервал {} мс вне диапазона 1.5–2.0 с",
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
        let until = now + Duration::from_secs(10);
        let wait = auto_request_wait(now, None, Some(until));
        assert_eq!(wait, Duration::from_secs(10));
        // Истёкшая пауза больше не мешает.
        let past = now - Duration::from_secs(1);
        assert!(auto_request_wait(now, None, Some(past)).is_zero());
        // Cooldown и минимальный интервал берутся как максимум.
        let last = now - Duration::from_millis(100);
        let wait = auto_request_wait(now, Some(last), Some(now + Duration::from_secs(2)));
        assert_eq!(wait, Duration::from_secs(2));
    }

    /// Верхняя полоска содержит полный набор из трёх кнопок `_`, `□`, `×`.
    #[test]
    fn title_buttons_are_compact_and_right_aligned() {
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(400.0, TOP_STRIP_HEIGHT));
        let (minimize, maximize, close) = title_buttons(area);
        for (rect, label) in [
            (minimize, "`_`"),
            (maximize, "`□`"),
            (close, "`×`"),
        ] {
            assert_eq!(rect.size(), vec2(WINDOW_BUTTON_SIZE, WINDOW_BUTTON_SIZE));
            assert!(area.contains_rect(rect), "кнопка {label} вне полоски");
        }
        assert!(close.right() <= area.right(), "кнопка `×` выходит за край");
        assert!(
            (4.0..=6.0).contains(&TITLE_BUTTONS_RIGHT_GAP),
            "правый отступ {} px вне диапазона 4–6",
            TITLE_BUTTONS_RIGHT_GAP
        );
        assert!(
            (close.right() - (area.right() - 3.0 - TITLE_BUTTONS_RIGHT_GAP)).abs() < 1e-3,
            "кнопка `×` не сдвинута от правого края полоски"
        );
        assert!(
            minimize.right() < maximize.left() && maximize.right() < close.left(),
            "кнопки заголовка перекрываются"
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

