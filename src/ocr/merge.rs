//! Post-recognition cleanup: garbage filtering, reading-order sorting and
//! merging lines into paragraphs.

use crate::shared::{Paragraph, TextLine};

/// Порог вставки пробела между соседними боксами одной строки.
///
/// Если зазор по `X` между правым краем предыдущего бокса и левым краем
/// следующего больше `0.25 * высоты_строки`, слова принадлежат разным словам и
/// между ними гарантированно ставится пробел `' '`. Иначе боксы — части одного
/// слова (детектор разрезал слово), и текст склеивается без пробела.
pub const WORD_GAP_RATIO: f32 = 0.25;

/// Sort lines top→bottom, then left→right by image rows.
///
/// Строка определяется как `(y / 20).round()` (учитывает 2× увеличение игрового
/// снимка), внутри строки порядок — по `x`. Дрожание координат `y` в пределах
/// половины полосы не переставляет слова.
pub fn reading_order(mut lines: Vec<TextLine>) -> Vec<TextLine> {
    lines.sort_by_key(|line| super::preprocess::row_key(line.rect));
    lines
}

/// Склеить боксы одной строки в единый текст, сохранив пробелы между словами.
///
/// Детектор часто отдаёт каждое слово отдельным боксом. Раньше такие боксы
/// попадали в разные абзацы и превращались в переводы строк, а жёсткая
/// предобработка — в слипшийся поток букв (`Ohedperwhtngit`). Здесь слова
/// одной строки собираются по порядку слева направо:
///
/// * зазор `> [`WORD_GAP_RATIO`] * высоты строки` → между словами ставится
///   пробел;
/// * меньший зазор (или перекрытие боксов после `unclip`) → части одного слова
///   склеиваются без пробела.
///
/// Возвращает по одной строке на ряд изображения; уверенность объединённой
/// строки — минимум по её словам, а прямоугольник охватывает все слова.
pub fn join_row_words(lines: Vec<TextLine>) -> Vec<TextLine> {
    let mut joined: Vec<TextLine> = Vec::new();
    let mut current_row: Option<i32> = None;

    for line in reading_order(lines) {
        let row = super::preprocess::row_key(line.rect).0;
        match joined.last_mut() {
            Some(prev) if current_row == Some(row) => {
                append_word(prev, &line);
            }
            _ => {
                joined.push(line);
                current_row = Some(row);
            }
        }
    }

    joined
}

/// Дописать слово `word` в строку `row`: пробел — только при заметном зазоре.
fn append_word(row: &mut TextLine, word: &TextLine) {
    let prev_right = row.rect[0] + row.rect[2];
    let gap = word.rect[0] - prev_right;
    let row_height = row.rect[3].max(word.rect[3]).max(1) as f32;
    let trimmed = word.text.trim();
    if trimmed.is_empty() {
        return;
    }
    if gap as f32 > WORD_GAP_RATIO * row_height && !row.text.ends_with(' ') {
        row.text.push(' ');
    }
    row.text.push_str(trimmed);
    row.conf = row.conf.min(word.conf);

    let x0 = row.rect[0].min(word.rect[0]);
    let y0 = row.rect[1].min(word.rect[1]);
    let x1 = prev_right.max(word.rect[0] + word.rect[2]);
    let y1 = (row.rect[1] + row.rect[3]).max(word.rect[1] + word.rect[3]);
    row.rect = [x0, y0, x1 - x0, y1 - y0];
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

    /// Слова одной строки с заметным зазором разделяются пробелом — они больше
    /// не превращаются в отдельные абзацы/переводы строк (`Ohedper...`).
    #[test]
    fn row_words_are_joined_with_spaces() {
        // Высота строки 20 px: порог пробела — 5 px зазора.
        let lines = vec![
            line("Oh.", 0.9, 0, 40, 24, 20),
            line("She's,", 0.9, 36, 41, 44, 20),
            line("well,", 0.9, 92, 39, 36, 20),
            line("she's", 0.9, 142, 40, 40, 20),
        ];
        let joined = join_row_words(lines);
        assert_eq!(joined.len(), 1, "слова одной строки должны склеиться");
        assert_eq!(joined[0].text, "Oh. She's, well, she's");
        // Прямоугольник охватывает все слова строки.
        assert_eq!(joined[0].rect[0], 0);
        assert_eq!(joined[0].rect[0] + joined[0].rect[2], 182);
        // Уверенность — минимум по словам строки.
        assert!((joined[0].conf - 0.9).abs() < 1e-6);
    }

    /// Маленький зазор (или перекрытие) — это части одного слова, пробела нет.
    #[test]
    fn small_gap_glues_word_parts_without_a_space() {
        // Высота строки 20 px, зазор 2 px (< 0.25 * 20 = 5 px).
        let lines = vec![
            line("per", 0.9, 0, 40, 30, 20),
            line("son", 0.9, 32, 41, 30, 20),
        ];
        let joined = join_row_words(lines);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].text, "person", "части слова склеены без пробела");

        // Перекрытие боксов после unclip — тоже без пробела.
        let overlapping = vec![
            line("snip", 0.9, 0, 0, 30, 20),
            line("translate", 0.9, 24, 0, 40, 20),
        ];
        assert_eq!(join_row_words(overlapping)[0].text, "sniptranslate");
    }

    /// Порог пробела привязан к высоте строки: `0.25 * h`.
    #[test]
    fn word_gap_threshold_matches_row_height() {
        assert!((WORD_GAP_RATIO - 0.25).abs() < 1e-6);
        // Высота 40 px → порог 10 px: зазор 9 px ещё клеит, 11 px — уже пробел.
        let glue = vec![
            line("a", 0.9, 0, 0, 20, 40),
            line("b", 0.9, 29, 0, 20, 40),
        ];
        assert_eq!(join_row_words(glue)[0].text, "ab");
        let space = vec![
            line("a", 0.9, 0, 0, 20, 40),
            line("b", 0.9, 31, 0, 20, 40),
        ];
        assert_eq!(join_row_words(space)[0].text, "a b");
    }

    /// Разные строки не склеиваются между собой, порядок — сверху вниз.
    #[test]
    fn different_rows_stay_separate() {
        let lines = vec![
            line("second", 0.9, 0, 60, 60, 20),
            line("first", 0.9, 0, 0, 50, 20),
        ];
        let joined = join_row_words(lines);
        assert_eq!(joined.len(), 2);
        assert_eq!(joined[0].text, "first");
        assert_eq!(joined[1].text, "second");
    }
}
