//! Stage 0 risk prototype:
//!
//! 1. Ask the XDG desktop portal (`ashpd`) for a screen-cast session and get a
//!    PipeWire remote file descriptor + node id.
//! 2. Feed that fd/node into a GStreamer `pipewiresrc -> appsink` pipeline and
//!    pull frames into memory, measuring FPS.
//!
//! Everything here runs off the GUI thread: a dedicated OS thread hosts a
//! multi-threaded tokio runtime for the async portal calls, and a second OS
//! thread pulls frames from the `appsink`.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSink;
use gstreamer_video::VideoInfo;

use crate::config::{Region, Store};
use crate::ocr::FrameSender;
use crate::shared::Shared;

use image::RgbaImage;

/// Target capture frame rate. Frames beyond this are dropped *before* the
/// colour conversion, which keeps idle CPU low (spec: ~200 ms baseline).
const CAPTURE_FPS: i32 = 10;

/// How long a single frame pull may wait before we treat it as "no frame yet".
/// A plain timeout is *not* a reason to stop the capture (the screen may be
/// static), so the loop simply continues.
const PULL_TIMEOUT_MS: u64 = 250;

/// Активная частота обработки кадров: 10 FPS (8–10 FPS по ТЗ).
const ACTIVE_INTERVAL: Duration = Duration::from_millis(100);
/// Idle-частота: 2.5 FPS, пока экран статичен или перевод на паузе.
const IDLE_INTERVAL: Duration = Duration::from_millis(400);

/// Интервал обработки очередного кадра: быстрый при изменениях/ручном
/// действии, экономный в покое.
fn capture_interval(fast: bool) -> Duration {
    if fast { ACTIVE_INTERVAL } else { IDLE_INTERVAL }
}

/// How many times the whole capture stack (portal + pipeline) is restarted
/// after a GStreamer error or EOS before the failure becomes fatal.
const MAX_CAPTURE_RESTARTS: u32 = 3;

/// Why the frame loop stopped.
enum PullOutcome {
    /// `MessageView::Error` on the GStreamer bus.
    Error(String),
    /// `MessageView::Eos` (bus) or `appsink.is_eos()`.
    Eos(String),
    /// The user asked for another monitor / window: stop the loop and re-run
    /// the portal handshake with a fresh picker dialog.
    Reselect,
}

/// Spawn the whole capture stack on a dedicated thread and return immediately.
///
/// `one_shot_tx` receives frames cropped to a one-shot region requested through
/// [`Shared::request_one_shot_region`] (snip-and-translate, version 0.83). Such
/// frames are recognised even while capture → OCR is paused.
pub fn start(
    shared: Shared,
    store: Arc<Store>,
    frame_tx: FrameSender,
    one_shot_tx: crate::ocr::OneShotFrameSender,
) {
    let capture_shared = shared.clone();
    let builder = std::thread::Builder::new()
        .name("capture-runner".to_owned())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    shared.set_error(format!("не удалось создать tokio runtime: {e}"));
                    return;
                }
            };

            rt.block_on(async move {
                let mut restarts = 0u32;
                loop {
                    // One-shot flag: the user asked for a different monitor or
                    // window, so the portal picker must be shown again.
                    let force_reselect = shared.take_reselect_source();
                    match setup(shared.clone(), store.clone(), force_reselect).await {
                        Ok((pipeline, appsink, fds, region_reset)) => {
                            // The previous attempt's error is stale now.
                            shared.lock().error = None;
                            if region_reset {
                                shared.set_status(
                                    "Источник изменён: сохранённая область сброшена — \
                                     выберите область экрана заново",
                                );
                            } else if force_reselect {
                                shared.set_status("Источник изменён (захват активен)");
                            } else {
                                shared.set_status("Захват активен (capturing)");
                            }
                            let bus = pipeline.bus();
                            let outcome = pull_loop(
                                &appsink,
                                bus.as_ref(),
                                &shared,
                                &store,
                                &frame_tx,
                                &one_shot_tx,
                            );
                            // Tear the pipeline and the PipeWire fd(s) down before
                            // re-running the portal handshake. Dropping the fd
                            // also closes the current portal session.
                            let _ = pipeline.set_state(gst::State::Null);
                            drop(bus);
                            drop(appsink);
                            drop(fds);

                            let message = match outcome {
                                // Switching the source is not a failure: the
                                // restart budget is left untouched and the next
                                // pass opens the portal picker again.
                                PullOutcome::Reselect => {
                                    restarts = 0;
                                    shared.set_status(
                                        "Смена монитора / окна: выберите источник в диалоге системы…",
                                    );
                                    tracing::info!("запрошена смена монитора / окна");
                                    continue;
                                }
                                PullOutcome::Error(msg) | PullOutcome::Eos(msg) => msg,
                            };
                            shared.set_error(message);
                            restarts += 1;
                            if restarts > MAX_CAPTURE_RESTARTS {
                                tracing::error!(
                                    restarts,
                                    "захват остановлен: исчерпаны попытки перезапуска"
                                );
                                shared.set_status(
                                    "Захват остановлен: нажмите «Сменить монитор / окно…», \
                                     чтобы выбрать источник заново",
                                );
                                // Автоматических перезапусков больше нет, но
                                // явный запрос смены источника должен работать
                                // и после исчерпания лимита.
                                shared.wait_reselect_source().await;
                                restarts = 0;
                                continue;
                            }
                            tracing::warn!(
                                restarts,
                                max = MAX_CAPTURE_RESTARTS,
                                "перезапуск захвата экрана"
                            );
                            shared.set_status(format!(
                                "перезапуск захвата ({restarts}/{MAX_CAPTURE_RESTARTS})…"
                            ));
                        }
                        Err(e) => {
                            if portal_cancelled(&e) {
                                // The user closed the portal dialog: show a
                                // clear status and wait for a new reselect
                                // request instead of looping on restarts.
                                shared.lock().error = None;
                                shared.set_status(
                                    "Выбор источника отменён — нажмите «Сменить монитор / окно…», \
                                     чтобы выбрать заново",
                                );
                                tracing::info!("выбор источника отменён пользователем");
                                restarts = 0;
                                shared.wait_reselect_source().await;
                                continue;
                            }
                            let msg = format!("{e:#}");
                            shared.set_error(msg);
                            restarts += 1;
                            if restarts > MAX_CAPTURE_RESTARTS {
                                tracing::error!("захват не запущен: {e:#}");
                                shared.set_status(
                                    "Захват остановлен: нажмите «Сменить монитор / окно…», \
                                     чтобы выбрать источник заново",
                                );
                                shared.wait_reselect_source().await;
                                restarts = 0;
                                continue;
                            }
                            tracing::warn!("повторная попытка запуска захвата: {e:#}");
                            shared.set_status(format!(
                                "повторная попытка захвата ({restarts}/{MAX_CAPTURE_RESTARTS})…"
                            ));
                        }
                    }
                }
            });
        });
    if let Err(e) = builder {
        tracing::error!("не удалось запустить поток захвата: {e}");
        capture_shared.set_error(format!("поток захвата: {e}"));
    }
}

/// Perform the async portal handshake and build the GStreamer pipeline.
///
/// `force_reselect` is `true` when the user asked for another monitor / window
/// at runtime: the saved `restore_token` is dropped (both from the config and
/// from `SelectSourcesOptions`) so the portal always shows its picker again.
///
/// The returned flag is `true` when the previously saved region no longer fits
/// the new stream (e.g. the monitor changed) and was reset.
async fn setup(
    shared: Shared,
    store: Arc<Store>,
    force_reselect: bool,
) -> Result<(gst::Pipeline, AppSink, Vec<OwnedFd>, bool)> {
    gst::init().map_err(|e| anyhow!("gst::init failed: {e}"))?;
    shared.set_status(if force_reselect {
        "Смена монитора / окна: ожидание выбора источника в диалоге системы…"
    } else {
        "Запрос доступа к экрану через портал…"
    });

    // A previously issued restore token lets the portal re-use the previous
    // selection without showing its picker dialog again. When the source is
    // being switched the token is forgotten first — otherwise the portal would
    // silently restore the old monitor / window instead of asking again.
    let saved_token = if force_reselect {
        if let Err(e) = store.update(|c| c.restore_token = None) {
            tracing::warn!("не удалось очистить restore_token: {e:#}");
        }
        None
    } else {
        store.snapshot().restore_token
    };

    let proxy = Screencast::new().await.context("Screencast::new")?;
    let session = proxy
        .create_session(Default::default())
        .await
        .context("create_session")?;

    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_sources(SourceType::MONITOR | SourceType::WINDOW)
                .set_cursor_mode(CursorMode::EMBEDDED)
                .set_multiple(true)
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(saved_token.as_deref()),
        )
        .await
        .context("select_sources")?;

    shared.set_status("Ожидание выбора источника в диалоге системы…");
    let response = proxy
        .start(&session, None, Default::default())
        .await
        .context("start")?
        .response()
        .context("start response")?;

    let streams = response.streams();
    let raw_streams: Vec<StreamGeometry> = streams
        .iter()
        .map(|stream| (stream.position(), stream.size()))
        .collect();
    let rects_layout = stream_desktop_rects(&raw_streams);
    let nodes: Vec<u32> = streams
        .iter()
        .filter(|stream| stream.size().is_some_and(|(w, h)| w > 0 && h > 0))
        .map(|stream| stream.pipe_wire_node_id())
        .collect();
    let mut desktop_streams: Vec<(u32, [i32; 4])> =
        nodes.into_iter().zip(rects_layout).collect();
    if desktop_streams.is_empty() {
        return Err(anyhow!("портал не вернул ни одного потока"));
    }
    // Несколько мониторов объединяются в один композитный кадр через
    // GStreamer compositor. Если элемент недоступен, работаем с первым
    // потоком (прежнее поведение), но не падаем.
    let composite = desktop_streams.len() > 1
        && gst::ElementFactory::make("compositor").build().is_ok();
    if desktop_streams.len() > 1 && !composite {
        tracing::warn!("GStreamer compositor недоступен — используется первый монитор");
        desktop_streams.truncate(1);
    }
    let mut rects: Vec<[i32; 4]> = desktop_streams.iter().map(|(_, r)| *r).collect();
    let Some(mut bounds) = desktop_bounds(&rects) else {
        return Err(anyhow!("не удалось вычислить общий прямоугольник мониторов"));
    };
    if bounds[2] <= 0 || bounds[3] <= 0 {
        return Err(anyhow!("портал вернул пустой рабочий стол"));
    }
    if !composite {
        // Один поток: его собственные координаты и размер.
        rects = vec![desktop_streams[0].1];
        bounds = rects[0];
    }
    let size = (bounds[2], bounds[3]);
    let position = (bounds[0], bounds[1]);
    if desktop_streams.len() < 2 {
        // Версия 0.86: сохранённый restore_token мог закрепить один экран,
        // тогда второй монитор физически отсутствует в кадре. Подсказка
        // показывается в настройках и в слое выделения.
        tracing::info!(
            "портал вернул один поток: второй монитор в кадр не попадает — выберите оба \
             экрана через «Сменить монитор / окно…»"
        );
    }
    let token = response.restore_token().map(ToOwned::to_owned);
    let has_token = token.is_some();

    shared.set_monitors(rects.clone());
    shared.set_stream_size(size);
    // A monitor / window switch can change the stream resolution: a region
    // saved for the old source may then fall outside the new frame. Rather than
    // cropping an unrelated part of the screen, the region is reset so the user
    // is asked to pick the area again.
    let region_reset = match (store.snapshot().region, Some(size)) {
        (Some(region), Some(sz)) => !region_fits(region, sz),
        _ => false,
    };
    if let Err(e) = store.update(|c| {
        if let Some(t) = token {
            c.restore_token = Some(t);
        }
        c.stream_size = Some(size);
        c.stream_position = Some(position);
        if region_reset {
            c.region = None;
            c.scale = None;
        }
    }) {
        tracing::warn!("не удалось сохранить конфиг: {e:#}");
    }
    if region_reset {
        tracing::info!("сохранённая область не помещается в новый видеопоток — сброшена");
    }
    tracing::info!(
        streams = desktop_streams.len(),
        composite,
        ?size,
        ?position,
        has_token,
        region_reset,
        force_reselect,
        "portal screen-cast stream acquired"
    );

    let fd = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .context("open_pipe_wire_remote")?;
    let mut fds = Vec::with_capacity(desktop_streams.len());
    fds.push(fd);
    for _ in 1..desktop_streams.len() {
        let clone = fds[0].try_clone().context("clone pipewire fd")?;
        fds.push(clone);
    }

    // Drop frames early (before the expensive colour conversion) so idle CPU
    // stays low (the spec suggests a ~200 ms baseline).
    let rate = gst::ElementFactory::make("videorate")
        .build()
        .context("make videorate")?;
    let convert = gst::ElementFactory::make("videoconvert")
        .build()
        .context("make videoconvert")?;
    let sink = gst::ElementFactory::make("appsink")
        .name("appsink")
        .property("emit-signals", false)
        .property("max-buffers", 2u32)
        .property("drop", true)
        .build()
        .context("make appsink")?;

    let pipeline = gst::Pipeline::new();
    pipeline.add(&rate).context("add videorate")?;
    pipeline.add(&convert).context("add videoconvert")?;
    pipeline.add(&sink).context("add appsink")?;

    if composite {
        let compositor = gst::ElementFactory::make("compositor")
            .build()
            .context("make compositor")?;
        pipeline.add(&compositor).context("add compositor")?;
        for (index, (node, rect)) in desktop_streams.iter().enumerate() {
            let raw_fd = fds[index].as_raw_fd();
            let src = gst::ElementFactory::make("pipewiresrc")
                .property("fd", raw_fd)
                .property("path", node.to_string())
                .property("client-name", "mst")
                .property("do-timestamp", true)
                .build()
                .with_context(|| format!("make pipewiresrc #{index}"))?;
            pipeline.add(&src).context("add pipewiresrc")?;
            let sink_pad = compositor
                .request_pad_simple(&format!("sink_{index}"))
                .ok_or_else(|| anyhow!("compositor: нет свободного sink-пада #{index}"))?;
            sink_pad.set_property("xpos", rect[0].saturating_sub(bounds[0]));
            sink_pad.set_property("ypos", rect[1].saturating_sub(bounds[1]));
            sink_pad.set_property("width", rect[2]);
            sink_pad.set_property("height", rect[3]);
            let src_pad = src
                .static_pad("src")
                .ok_or_else(|| anyhow!("pipewiresrc: нет src-пада"))?;
            src_pad
                .link(&sink_pad)
                .context("link pipewiresrc -> compositor")?;
        }
        compositor
            .link(&rate)
            .context("link compositor -> videorate")?;
    } else {
        let (node, _) = desktop_streams[0];
        let raw_fd = fds[0].as_raw_fd();
        let pipewire = gst::ElementFactory::make("pipewiresrc")
            .property("fd", raw_fd)
            .property("path", node.to_string())
            .property("client-name", "mst")
            .property("do-timestamp", true)
            .build()
            .context("make pipewiresrc")?;
        pipeline.add(&pipewire).context("add pipewiresrc")?;
        pipewire
            .link(&rate)
            .context("link pipewiresrc -> videorate")?;
    }
    let rate_caps = gst::Caps::builder("video/x-raw")
        .field("framerate", gst::Fraction::new(CAPTURE_FPS, 1))
        .build();
    rate.link_filtered(&convert, &rate_caps)
        .context("link videorate -> videoconvert")?;
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGBA")
        .build();
    convert
        .link_filtered(&sink, &caps)
        .context("link videoconvert -> appsink")?;

    let appsink = sink
        .downcast::<AppSink>()
        .map_err(|_| anyhow!("appsink downcast failed"))?;

    if let Err(e) = pipeline.set_state(gst::State::Playing) {
        // Surface a more specific reason from the pipeline's bus, if any.
        let detail = pipeline
            .bus()
            .and_then(|bus| {
                bus.timed_pop_filtered(
                    gst::ClockTime::from_mseconds(500),
                    &[gst::MessageType::Error],
                )
            })
            .and_then(|msg| match msg.view() {
                gst::MessageView::Error(err) => {
                    Some(format!("{} | debug: {:?}", err.error(), err.debug()))
                }
                _ => None,
            })
            .unwrap_or_else(|| "нет сообщения об ошибке на шине".to_owned());
        let _ = pipeline.set_state(gst::State::Null);
        return Err(anyhow!(
            "не удалось запустить GStreamer pipeline: {e} ({detail})"
        ));
    }

    Ok((pipeline, appsink, fds, region_reset))
}

/// Whether a saved [`Region`] still fits a stream of `stream` size.
///
/// Used after the portal handshake: switching to a monitor with a smaller
/// resolution must not silently crop an unrelated part of the screen.
fn region_fits(region: Region, stream: (i32, i32)) -> bool {
    let (sw, sh) = (stream.0 as i64, stream.1 as i64);
    if sw <= 0 || sh <= 0 {
        return false;
    }
    let (x, y) = (region.x as i64, region.y as i64);
    let (w, h) = (region.w as i64, region.h as i64);
    w > 0 && h > 0 && x >= 0 && y >= 0 && x + w <= sw && y + h <= sh
}

/// Общий прямоугольник нескольких мониторов в глобальных физических пикселях.
///
/// Возвращает `[x, y, w, h]` — bounding box виртуального рабочего стола.
/// Например, монитор 1 `0,0 1920x1080` и монитор 2 `1920,0 1920x1080`
/// дают `[0, 0, 3840, 1080]`.
pub fn desktop_bounds(rects: &[[i32; 4]]) -> Option<[i32; 4]> {
    if !rects.iter().any(|r| r[2] > 0 && r[3] > 0) {
        return None;
    }
    let min_x = rects.iter().map(|r| r[0]).min()?;
    let min_y = rects.iter().map(|r| r[1]).min()?;
    let max_x = rects
        .iter()
        .filter(|r| r[2] > 0 && r[3] > 0)
        .map(|r| r[0].saturating_add(r[2]))
        .max()?;
    let max_y = rects
        .iter()
        .filter(|r| r[2] > 0 && r[3] > 0)
        .map(|r| r[1].saturating_add(r[3]))
        .max()?;
    Some([min_x, min_y, (max_x - min_x).max(0), (max_y - min_y).max(0)])
}

/// Геометрия потока портала: позиция и размер в глобальных физических px.
type StreamGeometry = (Option<(i32, i32)>, Option<(i32, i32)>);

/// Разложить потоки портала в прямоугольники мониторов.
///
/// Если позиция потока неизвестна, мониторы выстраиваются слева направо.
fn stream_desktop_rects(streams: &[StreamGeometry]) -> Vec<[i32; 4]> {
    let mut rects = Vec::with_capacity(streams.len());
    let mut next_x = 0;
    for (position, size) in streams {
        let (w, h) = size.unwrap_or((0, 0));
        if w <= 0 || h <= 0 {
            continue;
        }
        let (x, y) = position.unwrap_or((next_x, 0));
        rects.push([x, y, w, h]);
        next_x = x.saturating_add(w);
    }
    rects
}

///
/// A cancelled picker is not a capture failure: it must not burn the restart
/// budget nor loop forever, it only shows a status and waits for a new request.
fn portal_cancelled(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        if let Some(ashpd::Error::Response(ResponseError::Cancelled)) =
            cause.downcast_ref::<ashpd::Error>()
        {
            return true;
        }
        let text = cause.to_string().to_lowercase();
        text.contains("cancel") || text.contains("отмен")
    })
}

/// Pull frames from the `appsink` until the bus reports an error/EOS. A plain
/// pull timeout never stops the capture: a static screen simply produces no new
/// samples for a while. Only the selected region is materialised, so idle CPU
/// stays low even for a full-HD monitor.
fn pull_loop(
    appsink: &AppSink,
    bus: Option<&gst::Bus>,
    shared: &Shared,
    store: &Store,
    frame_tx: &FrameSender,
    one_shot_tx: &crate::ocr::OneShotFrameSender,
) -> PullOutcome {
    let mut fps = crate::shared::FpsMeter::new();
    let mut last_log = Instant::now();
    // Следующий момент, когда обычный (фоновый) кадр пойдёт в OCR/превью.
    let mut next_regular = Instant::now();
    loop {
        // The user asked for another monitor / window: leave the loop so the
        // caller can drop the pipeline and re-open the portal picker.
        if shared.reselect_requested() {
            return PullOutcome::Reselect;
        }

        // Watch the GStreamer bus: an error or EOS is the only reason to stop.
        if let Some(outcome) = bus_failure(bus) {
            return outcome;
        }

        let Some(sample) =
            appsink.try_pull_sample(gst::ClockTime::from_mseconds(PULL_TIMEOUT_MS))
        else {
            // Plain timeout: keep the session alive and wait for the next frame.
            if appsink.is_eos() {
                return PullOutcome::Eos("поток захвата завершён (EOS appsink)".to_owned());
            }
            continue;
        };

        let region = store.snapshot().region;
        // Разовый перевод произвольной области (версия 0.83): вырезаем
        // запрошенный прямоугольник из того же кадра и отправляем его в
        // OCR-воркер отдельной очередью. Сохранённый `region` не меняется, а
        // пауза не снимается — постоянное считывание не включается.
        if let Some(requested) = shared.take_one_shot_region()
            && let Some((_, shot)) = sample_to_region(&sample, Some(requested))
            && one_shot_tx.try_send(Arc::new(shot)).is_err()
        {
            tracing::warn!("очередь разового перевода области переполнена — кадр пропущен");
        }
        // Адаптивный FPS (0.84): обычный кадр отбрасывается ДО кропа/конвертации,
        // пока не наступил следующий интервал. Пока активно окно быстрого
        // захвата (изменение экрана / ручное действие / разовый перевод),
        // кадры обрабатываются сразу — возврат к 8–10 FPS без задержки.
        // Одноразовый запрос выше уже обработан и никогда не дропается.
        let fast = shared.fast_capture_requested();
        let now = Instant::now();
        if !fast && now < next_regular {
            continue;
        }
        next_regular = now + capture_interval(fast);

        let Some((img, rgba)) = sample_to_region(&sample, region) else {
            continue;
        };
        fps.tick();
        if frame_tx.try_send(Arc::new(rgba)).is_err() {
            // Канал OCR занят (воркер ещё распознаёт кадр): фоновый кадр
            // отбрасывается, это нормальное back-pressure, не ошибка.
            tracing::debug!("OCR-канал занят — фоновый кадр пропущен");
        }

        let (w, h) = (img.size[0], img.size[1]);
        let rate = fps.rate();
        let total = {
            let mut s = shared.lock();
            s.fps = rate;
            s.frames_total += 1;
            s.width = w;
            s.height = h;
            s.last_frame = Some(img);
            s.frames_total
        };

        // Emit an FPS sample roughly once per second for verification.
        if last_log.elapsed() >= std::time::Duration::from_secs(1) {
            last_log = std::time::Instant::now();
            tracing::info!(fps = rate, frames = total, width = w, height = h, "capture stats");
        }
    }
}

/// Drain the pipeline bus and translate `Error` / `Eos` into a [`PullOutcome`].
///
/// Only messages that are already queued are inspected (`have_pending`), so
/// this never blocks the frame loop.
fn bus_failure(bus: Option<&gst::Bus>) -> Option<PullOutcome> {
    let bus = bus?;
    while bus.have_pending() {
        let Some(msg) = bus.pop() else { break };
        match msg.view() {
            gst::MessageView::Error(err) => {
                return Some(PullOutcome::Error(format!(
                    "GStreamer: {} · debug: {:?}",
                    err.error(),
                    err.debug()
                )));
            }
            gst::MessageView::Eos(..) => {
                return Some(PullOutcome::Eos(
                    "поток GStreamer завершён (EOS шины)".to_owned(),
                ));
            }
            _ => {}
        }
    }
    None
}

/// Return an egui preview image and a packed `RgbaImage` for exactly the
/// selected region (or the whole frame when none is set), honouring the buffer
/// row stride.
fn sample_to_region(
    sample: &gst::Sample,
    region: Option<Region>,
) -> Option<(egui::ColorImage, RgbaImage)> {
    let caps = sample.caps()?;
    let info = VideoInfo::from_caps(caps).ok()?;
    let fw = info.width() as usize;
    let fh = info.height() as usize;
    if fw == 0 || fh == 0 {
        return None;
    }
    let stride = {
        let s = info.stride()[0];
        if s <= 0 {
            fw * 4
        } else {
            s as usize
        }
    };

    let (x0, y0, x1, y1) = region_bounds(region, fw, fh)?;
    let (w, h) = (x1 - x0, y1 - y0);
    let row_bytes = w * 4;

    let buffer = sample.buffer()?;
    let map = buffer.map_readable().ok()?;
    let data = map.as_slice();

    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in y0..y1 {
        let start = y * stride + x0 * 4;
        let end = start + row_bytes;
        if end > data.len() {
            return None;
        }
        rgba.extend_from_slice(&data[start..end]);
    }

    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
    let raw = RgbaImage::from_raw(w as u32, h as u32, rgba)?;
    Some((img, raw))
}

/// Clamp a configured [`Region`] to the frame bounds, returning the half-open
/// pixel edges `(x0, y0, x1, y1)`. `None` when nothing would be left.
fn region_bounds(
    region: Option<Region>,
    fw: usize,
    fh: usize,
) -> Option<(usize, usize, usize, usize)> {
    let (x0, y0, x1, y1) = match region {
        Some(r) => (
            r.x.max(0) as usize,
            r.y.max(0) as usize,
            ((r.x + r.w).max(0) as usize).min(fw),
            ((r.y + r.h).max(0) as usize).min(fh),
        ),
        None => (0, 0, fw, fh),
    };
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0, y0, x1, y1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Два монитора слева направо образуют общий холст 3840×1080; выделение
    /// на втором мониторе смещается ровно на ширину первого.
    #[test]
    fn multiple_monitors_form_one_desktop_canvas() {
        let rects = [[0, 0, 1920, 1080], [1920, 0, 1920, 1080]];
        assert_eq!(desktop_bounds(&rects), Some([0, 0, 3840, 1080]));
        // Выделение (2000,100,400,300) на втором мониторе в глобальных px
        // относительно общего холста остаётся x=2000, y=100.
        let origin = desktop_bounds(&rects).map(|b| (b[0], b[1])).unwrap();
        assert_eq!((2000 - origin.0, 100 - origin.1), (2000, 100));

        // Позиции потоков без координат выстраиваются слева направо.
        let streams = vec![
            (None, Some((1920, 1080))),
            (None, Some((2560, 1440))),
        ];
        assert_eq!(
            stream_desktop_rects(&streams),
            vec![[0, 0, 1920, 1080], [1920, 0, 2560, 1440]]
        );
        let bounds = desktop_bounds(&stream_desktop_rects(&streams)).unwrap();
        assert_eq!(bounds, [0, 0, 4480, 1440]);
        // Пустой/невалидный список не паникует.
        assert_eq!(desktop_bounds(&[]), None);
        assert_eq!(desktop_bounds(&[[0, 0, 0, 0]]), None);
    }

    #[test]
    fn no_region_means_the_whole_frame() {
        assert_eq!(region_bounds(None, 1920, 1080), Some((0, 0, 1920, 1080)));
    }

    /// Активный режим — 8–10 FPS, idle (статичный экран/пауза) — 2–3 FPS.
    #[test]
    fn capture_interval_is_adaptive() {
        let active = capture_interval(true).as_millis() as u64;
        let idle = capture_interval(false).as_millis() as u64;
        assert!((8..=10).contains(&(1000 / active)), "active = {active} мс");
        assert!((2..=3).contains(&(1000 / idle)), "idle = {idle} мс");
        assert!(idle > active, "idle-интервал должен быть больше");
    }

    #[test]
    fn region_is_used_verbatim_inside_the_frame() {
        let region = Some(Region {
            x: 100,
            y: 50,
            w: 200,
            h: 100,
        });
        assert_eq!(
            region_bounds(region, 1920, 1080),
            Some((100, 50, 300, 150))
        );
    }

    #[test]
    fn region_is_clipped_to_the_frame() {
        let region = Some(Region {
            x: 1900,
            y: 1000,
            w: 500,
            h: 500,
        });
        assert_eq!(
            region_bounds(region, 1920, 1080),
            Some((1900, 1000, 1920, 1080))
        );
    }

    #[test]
    fn negative_origin_is_clamped_to_zero() {
        let region = Some(Region {
            x: -10,
            y: -20,
            w: 30,
            h: 40,
        });
        assert_eq!(region_bounds(region, 100, 100), Some((0, 0, 20, 20)));
    }

    #[test]
    fn empty_or_off_screen_regions_are_rejected() {
        let empty = Some(Region {
            x: 10,
            y: 10,
            w: 0,
            h: 20,
        });
        assert_eq!(region_bounds(empty, 100, 100), None);
        let off_screen = Some(Region {
            x: 200,
            y: 200,
            w: 50,
            h: 50,
        });
        assert_eq!(region_bounds(off_screen, 100, 100), None);
        let negative_size = Some(Region {
            x: 10,
            y: 10,
            w: -5,
            h: 10,
        });
        assert_eq!(region_bounds(negative_size, 100, 100), None);
    }

    /// Регион, выбранный на том же мониторе, остаётся валидным.
    #[test]
    fn region_fits_the_same_stream() {
        let region = Region {
            x: 100,
            y: 50,
            w: 800,
            h: 600,
        };
        assert!(region_fits(region, (1920, 1080)));
        // Область, прижатая к правому нижнему краю, тоже помещается.
        let edge = Region {
            x: 1120,
            y: 480,
            w: 800,
            h: 600,
        };
        assert!(region_fits(edge, (1920, 1080)));
    }

    /// После смены монитора на меньшее разрешение старый регион не помещается
    /// и должен быть сброшен (а не обрезан в случайном месте экрана).
    #[test]
    fn region_is_rejected_after_the_stream_shrinks() {
        let region = Region {
            x: 1000,
            y: 500,
            w: 800,
            h: 500,
        };
        assert!(region_fits(region, (1920, 1080)));
        assert!(!region_fits(region, (1280, 720)));
        // Тот же регион на большем мониторе снова корректен.
        assert!(region_fits(region, (2560, 1440)));
    }

    /// Невалидные регионы и неизвестное разрешение потока считаются
    /// несовместимыми.
    #[test]
    fn invalid_region_or_stream_does_not_fit() {
        let zero = Region {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        assert!(!region_fits(zero, (1920, 1080)));
        let negative = Region {
            x: -5,
            y: 0,
            w: 100,
            h: 100,
        };
        assert!(!region_fits(negative, (1920, 1080)));
        let ok = Region {
            x: 10,
            y: 10,
            w: 100,
            h: 100,
        };
        assert!(!region_fits(ok, (0, 0)));
    }

    /// Отмена диалога портала распознаётся как отмена, а не как сбой захвата.
    #[test]
    fn portal_cancel_is_recognised() {
        let cancelled = anyhow::Error::new(ashpd::Error::Response(ResponseError::Cancelled))
            .context("start response");
        assert!(portal_cancelled(&cancelled));

        let failed = anyhow!("портал не вернул ни одного потока").context("start response");
        assert!(!portal_cancelled(&failed));
    }
}
