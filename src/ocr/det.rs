//! DBNet detection postprocessing: binarise the probability map, find
//! connected components, filter them, "unclip" the boxes and map them back to
//! original-image pixels.

use std::collections::VecDeque;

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

    let mut visited = vec![false; w * h];
    let mut boxes = Vec::new();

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

        let bw = max_x - min_x + 1;
        let bh = max_y - min_y + 1;
        if bw < min_size || bh < min_size {
            continue;
        }
        let score = sum / count as f32;
        if score < box_thresh {
            continue;
        }

        // "Unclip": dilate the box proportional to area / perimeter.
        let area = (bw * bh) as f32;
        let perimeter = (2 * (bw + bh)).max(1) as f32;
        let delta = area * unclip / perimeter;

        let x0 = ((min_x as f32 - delta).max(0.0) * scale_x).round();
        let y0 = ((min_y as f32 - delta).max(0.0) * scale_y).round();
        let x1 = (((max_x + 1) as f32 + delta) * scale_x).round();
        let y1 = (((max_y + 1) as f32 + delta) * scale_y).round();

        let bx = x0 as i32;
        let by = y0 as i32;
        let bwd = (x1 - x0).max(1.0) as i32;
        let bht = (y1 - y0).max(1.0) as i32;
        boxes.push([bx, by, bwd, bht]);
    }

    boxes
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
}
