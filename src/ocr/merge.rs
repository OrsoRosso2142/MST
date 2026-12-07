//! Post-recognition cleanup: garbage filtering, reading-order sorting and
//! merging lines into paragraphs.

use crate::shared::{Paragraph, TextLine};

/// Sort lines top→bottom, then left→right (tolerant of small y jitter).
pub fn reading_order(mut lines: Vec<TextLine>) -> Vec<TextLine> {
    lines.sort_by(|a, b| {
        let dy = (a.rect[1] - b.rect[1]).abs();
        let band = (a.rect[3].min(b.rect[3]) as f32 * 0.5) as i32;
        if dy <= band.max(1) {
            a.rect[0].cmp(&b.rect[0])
        } else {
            a.rect[1].cmp(&b.rect[1])
        }
    });
    lines
}

/// Drop junk lines: too short, too low confidence, or pure punctuation/noise.
pub fn filter(lines: Vec<TextLine>, min_conf: f32, min_len: usize) -> Vec<TextLine> {
    lines
        .into_iter()
        .filter(|l| {
            let t = l.text.trim();
            l.conf >= min_conf
                && t.chars().count() >= min_len
                && t.chars().any(|c| c.is_alphanumeric())
        })
        .collect()
}

/// Merge vertically adjacent, horizontally overlapping lines into paragraphs.
pub fn merge_paragraphs(lines: Vec<TextLine>) -> Vec<Paragraph> {
    let mut paragraphs: Vec<Paragraph> = Vec::new();

    for line in reading_order(lines) {
        let line_h = line.rect[3].max(1);
        let mut attached = false;

        if let Some(p) = paragraphs.last_mut() {
            let p_bottom = p.rect[1] + p.rect[3];
            let gap = line.rect[1] - p_bottom;
            let overlap = p.rect[0] < line.rect[0] + line.rect[2]
                && line.rect[0] < p.rect[0] + p.rect[2];
            if gap >= -(line_h / 2) && gap <= line_h && overlap {
                if !p.text.is_empty() {
                    p.text.push(' ');
                }
                p.text.push_str(line.text.trim());

                let x0 = p.rect[0].min(line.rect[0]);
                let y0 = p.rect[1].min(line.rect[1]);
                let x1 = (p.rect[0] + p.rect[2]).max(line.rect[0] + line.rect[2]);
                let y1 = (p.rect[1] + p.rect[3]).max(line.rect[1] + line.rect[3]);
                p.rect = [x0, y0, x1 - x0, y1 - y0];
                attached = true;
            }
        }

        if !attached {
            paragraphs.push(Paragraph {
                rect: line.rect,
                text: line.text.trim().to_string(),
            });
        }
    }

    paragraphs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, conf: f32, x: i32, y: i32, w: i32, h: i32) -> TextLine {
        TextLine {
            text: text.to_string(),
            conf,
            rect: [x, y, w, h],
        }
    }

    #[test]
    fn filter_drops_low_conf_and_short() {
        let lines = vec![
            line("hello", 0.9, 0, 0, 50, 20),
            line("x", 0.9, 0, 30, 10, 20),
            line("world", 0.2, 0, 60, 50, 20),
            line("...", 0.9, 0, 90, 20, 20),
        ];
        let kept = filter(lines, 0.5, 2);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].text, "hello");
    }

    #[test]
    fn merges_stacked_lines_into_paragraph() {
        let lines = vec![
            line("hello", 0.9, 0, 0, 80, 20),
            line("world", 0.9, 0, 24, 80, 20),
            line("far", 0.9, 0, 200, 40, 20),
        ];
        let paras = merge_paragraphs(lines);
        assert_eq!(paras.len(), 2);
        assert_eq!(paras[0].text, "hello world");
        assert_eq!(paras[1].text, "far");
    }

    #[test]
    fn reading_order_sorts_top_then_left() {
        let lines = vec![
            line("c", 0.9, 100, 0, 10, 20),
            line("a", 0.9, 0, 0, 10, 20),
            line("b", 0.9, 0, 40, 10, 20),
        ];
        let ordered = reading_order(lines);
        let texts: Vec<_> = ordered.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a", "c", "b"]);
    }
}
