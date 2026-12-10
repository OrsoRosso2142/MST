//! DBNet detection postprocessing: binarise the probability map, find
//! connected components, filter them, split boxes glued from several text
//! lines, "unclip" the boxes and map them back to original-image pixels.

use std::collections::VecDeque;

/// Минимальная высота компонента (px карты вероятностей), начиная с которой
/// он может считаться склеенным из нескольких строк (0.95.6).
///
/// Две строки игрового текста с зазором 3–5 px соединяются вертикальной
/// перемычкой в один бокс высотой `56+` px после 2× масштаба: распознаватель
/// сжимает такой бокс по вертикали до высоты 48 px и превращает строки в кашу.
const SPLIT_MIN_HEIGHT: usize = 48;
/// Во сколько раз склеенный бокс должен быть выше медианной высоты **остальных**
/// боксов снимка, чтобы его разрезали по строкам.
const SPLIT_HEIGHT_RATIO: f32 = 2.2;
/// Строка проекции считается провалом (зазором между строками), если её сумма
/// вероятностей меньше этой доли пика профиля.
const SPLIT_DIP_RATIO: f32 = 0.5;

/// Один компонент связности карты вероятностей (границы в px карты).
#[derive(Clone, Copy, Debug)]
struct Component {
    min_x: usize,
    min_y: usize,
    max_x: usize,
    max_y: usize,
}

impl Component {
    fn width(&self) -> usize {
        self.max_x - self.min_x + 1
    }

    fn height(&self) -> usize {
        self.max_y - self.min_y + 1
    }
}

/// Необработанный бокс: границы компонента (или одной строки разрезанного
/// высокого бокса) и потолок вертикального расширения `unclip`.
#[derive(Clone, Copy, Debug)]
struct RawBox {
    min_x: usize,
    min_y: usize,
    max_x: usize,
    max_y: usize,
    /// Потолок вертикального расширения в px карты (`None` — стандартный
    /// `bh * 0.45`). У строк разрезанного бокса он ограничен половиной зазора до
    /// соседней строки, иначе `unclip` снова склеил бы их в один кроп.
    vertical_cap: Option<f32>,
}

impl RawBox {
    fn from_component(c: &Component) -> Self {
        Self {
            min_x: c.min_x,
            min_y: c.min_y,
            max_x: c.max_x,
            max_y: c.max_y,
            vertical_cap: None,
        }
    }

    fn width(&self) -> usize {
        self.max_x - self.min_x + 1
    }

    fn height(&self) -> usize {
        self.max_y - self.min_y + 1
    }
}

/// Postprocess a probability map into text boxes `[x, y, w, h]` (original px).
#[allow(clippy::too_many_arguments)]
pub fn postprocess(
    prob: &[f32],
    w: usize,
    h: usize,
    scale_x: f32,
    scale_y: f32,
    thresh: f32,
    box_thresh: f32,
    unclip: f32,
    min_size: usize,
) -> Vec<[i32; 4]> {
    if w == 0 || h == 0 || prob.len() < w * h {
        return Vec::new();
    }

    let components = components(prob, w, h, thresh, box_thresh, min_size);
    let rows = split_glued_rows(&components, prob, w, thresh, min_size);

    let mut boxes = Vec::with_capacity(rows.len());
    for row in rows {
        let bw = row.width();
        let bh = row.height();

        // "Unclip": dilate the box proportional to area / perimeter.
        //
        // На очень широких боксах (`bw >> bh`, когда вся строка текста слилась
        // в один бокс) формула `area / perimeter` даёт delta порядка 10–15 px:
        // такая строка раздувалась по вертикали и захватывала соседние строки
        // и рамки игрового интерфейса. Поэтому расширение по вертикали
        // ограничено долей высоты бокса (`0.45`, 0.95.5) или половиной зазора до
        // соседней строки (для строк разрезанного бокса, 0.95.6). Горизонтальное
        // расширение остаётся полным — оно не склеивает строки.
        let area = (bw * bh) as f32;
        let perimeter = (2 * (bw + bh)).max(1) as f32;
        let delta_x = area * unclip / perimeter;
        let delta_y = delta_x.min(row.vertical_cap.unwrap_or(bh as f32 * 0.45));

        let x0 = ((row.min_x as f32 - delta_x).max(0.0) * scale_x).round();
        let y0 = ((row.min_y as f32 - delta_y).max(0.0) * scale_y).round();
        let x1 = (((row.max_x + 1) as f32 + delta_x) * scale_x).round();
        let y1 = (((row.max_y + 1) as f32 + delta_y) * scale_y).round();

        let bx = x0 as i32;
        let by = y0 as i32;
        let bwd = (x1 - x0).max(1.0) as i32;
        let bht = (y1 - y0).max(1.0) as i32;
        boxes.push([bx, by, bwd, bht]);
    }

    boxes
}

/// Сегментировать карту вероятностей на компоненты связности и отбросить
/// мелкие (`min_size`) и маловероятные (`box_thresh`) из них.
fn components(
    prob: &[f32],
    w: usize,
    h: usize,
    thresh: f32,
    box_thresh: f32,
    min_size: usize,
) -> Vec<Component> {
    let mut visited = vec![false; w * h];
    let mut found = Vec::new();

    for start in 0..w * h {
        if visited[start] || prob[start] <= thresh {
            continue;
        }

        // Breadth-first flood fill of one connected component.
        let mut queue = VecDeque::new();
        queue.push_back(start);
        visited[start] = true;

        let (mut min_x, mut min_y) = (w, h);
        let (mut max_x, mut max_y) = (0usize, 0usize);
        let (mut sum, mut count) = (0f32, 0usize);

        while let Some(idx) = queue.pop_front() {
            let x = idx % w;
            let y = idx / w;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            sum += prob[idx];
            count += 1;

            let neighbors = [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ];
            for (nx, ny) in neighbors {
                if nx < w && ny < h {
                    let nidx = ny * w + nx;
                    if !visited[nidx] && prob[nidx] > thresh {
                        visited[nidx] = true;
                        queue.push_back(nidx);
                    }
                }
            }
        }

        let component = Component {
            min_x,
            min_y,
            max_x,
            max_y,
        };
        if component.width() < min_size || component.height() < min_size {
            continue;
        }
        let score = sum / count as f32;
        if score < box_thresh {
            continue;
        }
        found.push(component);
    }

    found
}

/// Разрезать боксы, склеенные из нескольких строк вертикальной перемычкой
/// вероятности (0.95.6).
///
/// Когда зазор между строками игрового текста мал (3–5 px), карта
/// вероятностей `prob > thresh` соединяет 2–3 строки перемычкой в один высокий
/// бокс, и распознаватель сжимает его по вертикали до 48 px. Такой бокс (выше
/// `2.2 ×` медианной высоты остальных боксов снимка и не ниже
/// [`SPLIT_MIN_HEIGHT`]) режется по локальным минимумам проекции вероятностей
/// на строки `y`, чтобы каждая строка уходила в `rec` отдельно.
fn split_glued_rows(
    components: &[Component],
    prob: &[f32],
    w: usize,
    thresh: f32,
    min_size: usize,
) -> Vec<RawBox> {
    let mut rows = Vec::with_capacity(components.len());
    if components.is_empty() {
        return rows;
    }
    let heights: Vec<usize> = components.iter().map(Component::height).collect();

    for (idx, component) in components.iter().enumerate() {
        // Медиана высот **остальных** боксов снимка: единственный высокий бокс
        // на снимке разрезки не требует (сравнивать не с чем).
        let mut others = Vec::with_capacity(heights.len().saturating_sub(1));
        others.extend_from_slice(&heights[..idx]);
        others.extend_from_slice(&heights[idx + 1..]);
        let glued = median(&others).is_some_and(|median| {
            component.height() >= SPLIT_MIN_HEIGHT
                && component.height() as f32 > SPLIT_HEIGHT_RATIO * median
        });
        if !glued {
            rows.push(RawBox::from_component(component));
            continue;
        }

        let profile = row_profile(prob, w, component, thresh);
        // Четверть высоты бокса — минимальная высота строки: внутри одной
        // строки профиль не режется на куски в пару пикселей.
        let min_part = (component.height() / 4).max(min_size).max(1);
        let segments = split_profile(&profile, min_part);
        if segments.len() < 2 {
            rows.push(RawBox::from_component(component));
            continue;
        }

        for (i, &(start, end)) in segments.iter().enumerate() {
            // Зазор до соседней строки: вертикальное расширение `unclip` не
            // должно снова склеить разрезанные строки в один кроп.
            let gap_above = (i > 0).then(|| start - segments[i - 1].1);
            let gap_below = (i + 1 < segments.len()).then(|| segments[i + 1].0 - end);
            let cap = [gap_above, gap_below]
                .into_iter()
                .flatten()
                .map(|gap| (gap as f32 / 2.0).max(2.0))
                .fold(f32::INFINITY, f32::min)
                .min((end - start) as f32 * 0.45);
            rows.push(RawBox {
                min_x: component.min_x,
                min_y: component.min_y + start,
                max_x: component.max_x,
                max_y: component.min_y + end - 1,
                vertical_cap: cap.is_finite().then_some(cap),
            });
        }
    }

    rows
}


/// Сумма вероятностей по каждой строке `y` компонента (учитываются только
/// пиксели выше `thresh`): зазоры между склеенными строками дают провалы.
fn row_profile(prob: &[f32], w: usize, component: &Component, thresh: f32) -> Vec<f32> {
    let mut profile = vec![0.0f32; component.height()];
    for y in component.min_y..=component.max_y {
        let mut sum = 0.0;
        for x in component.min_x..=component.max_x {
            let p = prob[y * w + x];
            if p > thresh {
                sum += p;
            }
        }
        profile[y - component.min_y] = sum;
    }
    profile
}

/// Разбить профиль строк на интервалы `[start, end)` по локальным минимумам.
///
/// Каждый интервал не короче `min_part` строк, поэтому одна строка текста не
/// распадается на части. Минимум принимается за зазор, только если он ниже
/// [`SPLIT_DIP_RATIO`] пика профиля.
fn split_profile(profile: &[f32], min_part: usize) -> Vec<(usize, usize)> {
    let mut segments = Vec::new();
    split_profile_at(profile, 0, profile.len(), min_part.max(1), &mut segments);
    segments.sort_unstable();
    segments
}

/// Рекурсивный шаг [`split_profile`]: интервал `[start, end)` делится по
/// самому глубокому локальному минимуму (сама строка-минимум в интервалы не
/// входит).
fn split_profile_at(
    profile: &[f32],
    start: usize,
    end: usize,
    min_part: usize,
    out: &mut Vec<(usize, usize)>,
) {
    if end.saturating_sub(start) < 2 * min_part {
        out.push((start, end));
        return;
    }
    let mut deepest: Option<(usize, f32)> = None;
    for i in (start + min_part)..(end - min_part) {
        let v = profile[i];
        if v > profile[i - 1] || v > profile[i + 1] {
            continue;
        }
        deepest = Some(match deepest {
            Some((best_i, best_v)) if best_v <= v => (best_i, best_v),
            _ => (i, v),
        });
    }
    let peak = profile[start..end].iter().copied().fold(0.0f32, f32::max);
    match deepest {
        Some((i, v)) if peak > 0.0 && v < peak * SPLIT_DIP_RATIO => {
            split_profile_at(profile, start, i, min_part, out);
            split_profile_at(profile, i + 1, end, min_part, out);
        }
        _ => out.push((start, end)),
    }
}

/// Медиана значений (`None` для пустого среза; для чётного числа — среднее
/// двух центральных).
fn median(values: &[usize]) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    Some(if n % 2 == 1 {
        sorted[n / 2] as f32
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) as f32 / 2.0
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    fn map_with_rect(w: usize, h: usize, rx: usize, ry: usize, rw: usize, rh: usize) -> Vec<f32> {
        let mut m = vec![0.0f32; w * h];
        for y in ry..(ry + rh).min(h) {
            for x in rx..(rx + rw).min(w) {
                m[y * w + x] = 0.9;
            }
        }
        m
    }

    #[test]
    fn finds_single_box() {
        let (w, h) = (40usize, 20usize);
        let m = map_with_rect(w, h, 5, 4, 10, 6);
        let boxes = postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3);
        assert_eq!(boxes.len(), 1);
        let [x, y, bw, bh] = boxes[0];
        // Unclip expands a little, but the box must contain the original rect.
        assert!(x <= 5 && y <= 4);
        assert!(x + bw >= 15 && y + bh >= 10);
    }

    #[test]
    fn ignores_tiny_speckles() {
        let (w, h) = (40usize, 20usize);
        let mut m = vec![0.0f32; w * h];
        m[3 * w + 3] = 0.9; // 1px blob
        let boxes = postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3);
        assert!(boxes.is_empty());
    }

    #[test]
    fn keeps_two_separate_boxes() {
        let (w, h) = (60usize, 20usize);
        let mut m = map_with_rect(w, h, 2, 2, 8, 8);
        for y in 2..10 {
            for x in 30..40 {
                m[y * w + x] = 0.9;
            }
        }
        let boxes = postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3);
        assert_eq!(boxes.len(), 2);
    }

    /// Стандартный `unclip_ratio = 1.6` (как в RapidOCR/Python-скрипте) даёт
    /// **более узкие** боксы, чем завышенный 1.8, поэтому соседние слова не
    /// раздуваются друг на друга: два компонента остаются двумя боксами.
    #[test]
    fn standard_unclip_ratio_keeps_neighbouring_words_separate() {
        let (w, h) = (60usize, 20usize);
        // Два слова с зазором 4 px.
        let mut m = map_with_rect(w, h, 2, 4, 8, 8);
        for y in 4..12 {
            for x in 14..22 {
                m[y * w + x] = 0.9;
            }
        }
        let standard = postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3);
        let wide = postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.8, 3);
        assert_eq!(standard.len(), 2, "unclip 1.6 не должен склеивать слова");
        assert_eq!(wide.len(), 2);
        // 1.6 раздувает бокс меньше, чем 1.8 (соседние слова не слипаются).
        assert!(
            standard[0][2] <= wide[0][2],
            "unclip 1.6 ({}) шире, чем 1.8 ({})",
            standard[0][2],
            wide[0][2]
        );
        assert!(
            standard[0][2] < wide[0][2],
            "unclip 1.6 должен быть строго компактнее 1.8"
        );
    }

    /// Пороги RapidOCR DBNet: карта вероятностей ниже `thresh = 0.3` — фон.
    #[test]
    fn probability_below_thresh_is_background() {
        let (w, h) = (40usize, 20usize);
        let mut m = vec![0.0f32; w * h];
        for y in 4..10 {
            for x in 5..15 {
                m[y * w + x] = 0.2; // ниже thresh = 0.3
            }
        }
        assert!(
            postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3).is_empty(),
            "слабые пиксели не должны становиться боксами"
        );
    }

    /// Широкая строка (`bw = 400`, `bh = 16`) не раздувается по вертикали:
    /// `unclip` ограничен `bh * 0.45`, поэтому бокс не захватывает соседнюю
    /// строку с зазором 10 px (0.95.5).
    #[test]
    fn wide_row_unclip_does_not_reach_the_neighbouring_line() {
        let (w, h) = (420usize, 64usize);
        // Строка текста, слившаяся в один широкий бокс: 400 × 16 px.
        let mut m = map_with_rect(w, h, 5, 4, 400, 16);
        // Соседняя строка ниже (y = 30..46) с зазором 10 px.
        for y in 30..46 {
            for x in 5..405 {
                m[y * w + x] = 0.9;
            }
        }
        let boxes = postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3);
        assert_eq!(boxes.len(), 2, "обе строки должны остаться отдельными боксами");
        // Широкая строка — верхняя: unclip расширяет обе строки по горизонтали
        // одинаково, поэтому ищем её по минимальному `y`, а не по ширине.
        let wide = boxes
            .iter()
            .min_by_key(|b| b[1])
            .copied()
            .expect("широкий бокс");
        assert!(wide[2] >= 400, "широкий бокс потерян: {wide:?}");
        // Бокс по-прежнему содержит исходную строку…
        assert!(wide[1] <= 4 && wide[1] + wide[3] >= 20, "{wide:?}");
        // …но не дотягивается до соседней строки (её верх — y = 30).
        assert!(
            wide[1] + wide[3] < 30,
            "unclip раздул широкую строку по вертикали: {wide:?}"
        );
        // Расширение сверху и снизу — не больше 0.45 высоты бокса (≈ 7 px).
        assert!(
            wide[3] <= 16 + 2 * 8,
            "высота широкого бокса {} слишком велика",
            wide[3]
        );
    }

    /// `min_size = 3` (значение RapidOCR по умолчанию, 0.95.5): компонент 3×3
    /// остаётся, 2×2 — шум и отбрасывается.
    #[test]
    fn min_size_three_keeps_the_smallest_letters() {
        let (w, h) = (40usize, 20usize);
        let m = map_with_rect(w, h, 4, 4, 3, 3);
        assert_eq!(
            postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3).len(),
            1,
            "компонент 3×3 должен остаться"
        );
        let tiny = map_with_rect(w, h, 4, 4, 2, 2);
        assert!(
            postprocess(&tiny, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3).is_empty(),
            "компонент 2×2 — шум"
        );
    }

    /// Две строки, склеенные узкой вертикальной перемычкой вероятности, дают
    /// один высокий бокс (`bh = 52 ≥ 48` px, больше `2.2 ×` медианы остальных
    /// боксов). `postprocess` разрезает его по провалам проекции вероятностей на
    /// две строки, чтобы каждая уходила в `rec` отдельно (0.95.6).
    #[test]
    fn tall_box_glued_from_two_lines_is_split_into_two_rows() {
        let (w, h) = (120usize, 120usize);
        let mut m = vec![0.0f32; w * h];
        // Верхняя строка: y = 10..34 (24 px).
        for y in 10..34 {
            for x in 5..115 {
                m[y * w + x] = 0.9;
            }
        }
        // Нижняя строка: y = 38..62 (24 px).
        for y in 38..62 {
            for x in 5..115 {
                m[y * w + x] = 0.9;
            }
        }
        // Узкая перемычка вероятности в зазоре y = 34..38 — ровно то, что
        // детектор даёт на строках игрового текста с зазором 3–5 px.
        for y in 34..38 {
            for x in 50..60 {
                m[y * w + x] = 0.9;
            }
        }
        // Два обычных бокса высотой 16 px — медиана «остальных боксов снимка».
        for y in 80..96 {
            for x in 10..60 {
                m[y * w + x] = 0.9;
            }
        }
        for y in 104..120 {
            for x in 10..60 {
                m[y * w + x] = 0.9;
            }
        }

        let boxes = postprocess(&m, w, h, 1.0, 1.0, 0.3, 0.5, 1.6, 3);
        assert_eq!(
            boxes.len(),
            4,
            "склеенная пара должна распасться на две строки: {boxes:?}"
        );

        // Самые широкие боксы — две строки склеенной пары.
        let mut rows: Vec<[i32; 4]> = boxes.iter().copied().filter(|b| b[2] > 100).collect();
        rows.sort_by_key(|b| b[1]);
        assert_eq!(rows.len(), 2, "широкие строки: {boxes:?}");
        // Высота склейки — 52 px; после разрезки каждая строка ниже 40 px,
        // то есть строки больше не сжимаются вдвое по вертикали (48 px).
        for row in &rows {
            assert!(
                row[3] < 40,
                "бокс {row:?} не разрезан по строкам (склейка 52 px)"
            );
        }
        // Верхний бокс накрывает первую строку (y = 10..34), нижний — вторую.
        assert!(
            rows[0][1] <= 10 && rows[0][1] + rows[0][3] >= 34,
            "верхняя строка потеряна: {:?}",
            rows[0]
        );
        assert!(
            rows[1][1] <= 38 && rows[1][1] + rows[1][3] >= 62,
            "нижняя строка потеряна: {:?}",
            rows[1]
        );
        // Строки идут сверху вниз и не слиплись обратно вертикальным `unclip`.
        assert!(
            rows[0][1] + rows[0][3] <= rows[1][1] + 4,
            "строки перекрываются: {:?}",
            rows
        );
    }

    /// Профиль строк делится по провалу, а одна строка (профиль без провалов)
    /// остаётся целой: локальный минимум внутри букв не принимается за зазор.
    #[test]
    fn split_profile_keeps_a_single_line_whole() {
        // Две строки высотой 10 со строкой-зазором между ними.
        let mut profile = vec![99.0f32; 21];
        profile[10] = 9.0;
        let segments = split_profile(&profile, 3);
        assert_eq!(segments, vec![(0, 10), (11, 21)]);

        // Ровный профиль — одна строка, разрезов нет.
        assert_eq!(split_profile(&vec![99.0f32; 24], 3), vec![(0, 24)]);
        // Провал мельче половины пика — не зазор.
        let mut shallow = vec![99.0f32; 21];
        shallow[10] = 60.0;
        assert_eq!(split_profile(&shallow, 3), vec![(0, 21)]);
        // Медиана высот: для чётного числа — среднее двух центральных.
        assert_eq!(median(&[16, 24]), Some(20.0));
        assert_eq!(median(&[16, 24, 8]), Some(16.0));
        assert_eq!(median(&[]), None);
    }

}
