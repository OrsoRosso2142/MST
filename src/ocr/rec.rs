//! CRNN text recognition: greedy CTC decoding and dictionary parsing.
//!
//! The PP-OCR recognition head emits `[T, C]` probabilities where class 0 is the
//! CTC blank and classes `1..=len(dict)` are the dictionary characters.

/// Разобрать словарь PaddleOCR/RapidOCR (`dict.txt`, `dict_cyrillic.txt`).
///
/// Формат словаря PP-OCR:
/// * файл в UTF-8, BOM в начале (если есть) отбрасывается — иначе первый
///   символ словаря стал бы `\u{feff}` и «съел» бы один класс;
/// * каждая строка файла — отдельный класс; строка из одного пробела — это
///   настоящий класс пробела, её нельзя выбрасывать (в `dict_cyrillic.txt`
///   пробел стоит первой строкой);
/// * пустые строки в конце файла — артефакт перевода строки, они отбрасываются;
/// * в конец добавляется класс пробела, как требует PP-OCR (`use_space_char`),
///   поэтому индекс `dict.len() + 1` нейросети соответствует пробелу;
/// * класс 0 — CTC blank, он в словарь не входит.
pub fn parse_dict(content: &str) -> Vec<String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut dict: Vec<String> = content.lines().map(str::to_string).collect();
    while dict.last().is_some_and(|line| line.is_empty()) {
        dict.pop();
    }
    dict.push(" ".to_string());
    dict
}

/// Greedy CTC decode a `[t_steps, classes]` probability matrix.
///
/// Returns `(text, mean_confidence)`.
pub fn ctc_decode(
    probs: &[f32],
    t_steps: usize,
    classes: usize,
    dict: &[String],
) -> (String, f32) {
    if t_steps == 0 || classes == 0 || probs.len() < t_steps * classes {
        return (String::new(), 0.0);
    }

    let mut text = String::new();
    let mut conf_sum = 0f32;
    let mut conf_n = 0usize;
    let mut prev: usize = usize::MAX;

    for t in 0..t_steps {
        let base = t * classes;
        let mut best = 0usize;
        let mut best_v = f32::MIN;
        for c in 0..classes {
            let v = probs[base + c];
            if v > best_v {
                best_v = v;
                best = c;
            }
        }

        // blank == 0; collapse repeated indices (CTC).
        if best != 0 && best != prev && best - 1 < dict.len() {
            text.push_str(&dict[best - 1]);
            conf_sum += best_v;
            conf_n += 1;
        }
        prev = best;
    }

    let conf = if conf_n > 0 {
        conf_sum / conf_n as f32
    } else {
        0.0
    };
    (text, conf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict() -> Vec<String> {
        ["a", "b", "c"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn collapses_repeats_and_drops_blank() {
        // classes = 4 (blank + a b c), T = 5.
        let classes = 4;
        let mut probs = vec![0.0f32; 5 * classes];
        // t0: a, t1: a (repeat), t2: blank, t3: b, t4: b (repeat)
        probs[1] = 0.9;
        probs[classes + 1] = 0.9;
        probs[2 * classes] = 0.95;
        probs[3 * classes + 2] = 0.8;
        probs[4 * classes + 2] = 0.8;
        let (text, conf) = ctc_decode(&probs, 5, classes, &dict());
        assert_eq!(text, "ab");
        assert!((conf - 0.85).abs() < 1e-4, "conf={conf}");
    }

    /// Класс 0 — CTC blank и никогда не попадает в текст; индексы за пределами
    /// словаря игнорируются, а не паникуют (RapidOCR rec-выход).
    #[test]
    fn blank_class_zero_is_never_emitted() {
        let dict = dict(); // blank(0) + a(1), b(2), c(3)
        let classes = dict.len() + 1; // + CTC blank
        let t_steps = 4;
        let mut probs = vec![0.0f32; t_steps * classes];
        probs[1] = 0.9; // t0: a
        probs[classes] = 0.99; // t1: blank
        probs[2 * classes + 3] = 0.95; // t2: c
        probs[3 * classes] = 0.99; // t3: blank
        let (text, conf) = ctc_decode(&probs, t_steps, classes, &dict);
        assert_eq!(text, "ac");
        assert!((conf - 0.925).abs() < 1e-3, "conf={conf}");

        // Индекс, которого нет в словаре, безопасно пропускается.
        let short_dict = vec!["a".to_string()];
        let mut probs = vec![0.0f32; classes];
        probs[3] = 0.9; // класс 3 → dict[2], а словарь короче
        let (text, conf) = ctc_decode(&probs, 1, classes, &short_dict);
        assert!(text.is_empty());
        assert_eq!(conf, 0.0);
    }

    #[test]
    fn separates_equal_chars_around_blank() {
        // "aa" must survive when separated by a blank.
        let classes = 4;
        let mut probs = vec![0.0f32; 3 * classes];
        probs[1] = 0.9;
        probs[classes] = 0.9; // blank
        probs[2 * classes + 1] = 0.9;
        let (text, _) = ctc_decode(&probs, 3, classes, &dict());
        assert_eq!(text, "aa");
    }

    #[test]
    fn empty_on_all_blank() {
        let classes = 4;
        let probs = vec![0.0f32; 3 * classes];
        let (text, conf) = ctc_decode(&probs, 3, classes, &dict());
        assert_eq!(text, "");
        assert_eq!(conf, 0.0);
    }

    /// Словарь PP-OCR: BOM отбрасывается, пробельная строка сохраняется,
    /// класс пробела добавляется в конец, пустые строки в конце не мешают.
    #[test]
    fn parse_dict_keeps_the_space_class_and_drops_the_bom() {
        let raw = "\u{feff} \nА\nБ\n\n";
        let dict = parse_dict(raw);
        assert_eq!(dict, vec![" ", "А", "Б", " "]);

        // Без BOM и с обычным переводом строки результат тот же.
        assert_eq!(parse_dict(" \nА\nБ\n"), dict);
        // CRLF не оставляет «\r» в символах.
        assert_eq!(parse_dict(" \r\nА\r\nБ\r\n"), dict);
    }

    /// Кириллический словарь декодируется в кириллицу: индексы CTC-выхода
    /// строго соответствуют строкам `dict_cyrillic.txt` (blank = 0).
    #[test]
    fn cyrillic_dict_decodes_to_cyrillic_text() {
        // Фрагмент реального dict_cyrillic.txt: пробел, цифры, латиница,
        // затем кириллица (как в файле RapidOCR).
        let raw = " \n0\n1\nA\nB\nЁ\nА\nБ\nВ\nЯ\nа\nб\nв\nя\nё\n";
        let dict = parse_dict(raw);
        assert_eq!(dict[0], " ");
        assert_eq!(dict[5], "Ё");
        assert_eq!(dict[6], "А");

        // Классы: 0 = blank, 1 = ' ', 2 = '0', …; соберём «АБВ» и «яё».
        let classes = dict.len() + 1;
        let ids = [7usize, 8, 9, 0, 14, 15]; // А Б В blank я ё
        let t_steps = ids.len();
        let mut probs = vec![0.0f32; t_steps * classes];
        for (t, id) in ids.iter().enumerate() {
            probs[t * classes + id] = 0.99;
        }
        let (text, conf) = ctc_decode(&probs, t_steps, classes, &dict);
        assert_eq!(text, "АБВяё");
        assert!(
            text.chars().all(|c| !c.is_ascii_alphabetic()),
            "латиница в кириллическом тексте: {text}"
        );
        assert!((conf - 0.99).abs() < 1e-4, "conf={conf}");
    }

    /// Все русские буквы (А–Я, а–я, Ё, ё) присутствуют в словаре и
    /// декодируются, а не отбрасываются фильтром.
    #[test]
    fn every_russian_letter_survives_decoding() {
        let alphabet: Vec<char> = ('А'..='Я')
            .chain('а'..='я')
            .chain(['Ё', 'ё'])
            .collect();
        let mut raw = String::from(" \n");
        for ch in &alphabet {
            raw.push(*ch);
            raw.push('\n');
        }
        let dict = parse_dict(&raw);
        // dict[0] = ' ', dict[1..] = буквы, последний — класс пробела.
        assert_eq!(dict.len(), alphabet.len() + 2);

        let classes = dict.len() + 1;
        let mut probs = vec![0.0f32; alphabet.len() * classes];
        for (t, _) in alphabet.iter().enumerate() {
            // dict[0] = пробел, поэтому буква `t` — это класс `t + 2`.
            probs[t * classes + 2 + t] = 0.9;
        }
        let (text, _) = ctc_decode(&probs, alphabet.len(), classes, &dict);
        assert_eq!(text.chars().count(), alphabet.len());
        for ch in &alphabet {
            assert!(text.contains(*ch), "потеряна буква {ch}: {text}");
        }
    }
}
