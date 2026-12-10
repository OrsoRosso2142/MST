//! Image preprocessing shared by detection and recognition.
//!
//! Normalisation follows the PP-OCR scale=1/255, mean=0.5, std=0.5 convention
//! used by the RapidOCR ONNX models we download.

use image::imageops::FilterType;
use image::{imageops, DynamicImage, GrayImage, RgbImage, RgbaImage};

/// Detection input size: both dimensions multiples of 32, longest side capped
/// at `limit` (PP-OCR "limit_type=max", multiple-of-32 rounding).
pub fn det_input_size(width: u32, height: u32, limit: u32) -> (u32, u32) {
    let longest = width.max(height).max(1);
    let ratio = if longest > limit {
        limit as f32 / longest as f32
    } else {
        1.0
    };
    let round32 = |v: u32| ((v.max(32) + 16) / 32) * 32;
    let nw = round32((width as f32 * ratio).round() as u32);
    let nh = round32((height as f32 * ratio).round() as u32);
    (nw.max(32), nh.max(32))
}

/// Нормализация детектора: ImageNet mean/std, как в PaddleOCR/RapidOCR.
///
/// Порядок каналов — BGR (кадр читается как в OpenCV), поэтому средние и
/// разбросы применяются к плоскостям B, G, R именно в этом порядке.
pub const DET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
pub const DET_STD: [f32; 3] = [0.229, 0.224, 0.225];

/// Normalised NCHW `f32` detection tensor plus the scale factors that map a
/// detected box back to the original image coordinates.
///
/// Returns `(data, net_w, net_h, scale_x, scale_y)`.
pub fn to_det_tensor(img: &RgbaImage, limit: u32) -> (Vec<f32>, u32, u32, f32, f32) {
    let (w, h) = img.dimensions();
    let (nw, nh) = det_input_size(w, h, limit);
    let resized = imageops::resize(img, nw, nh, FilterType::Triangle);
    let (fw, fh) = (nw as usize, nh as usize);

    let mut data = vec![0f32; 3 * fw * fh];
    for y in 0..fh {
        for x in 0..fw {
            let px = resized.get_pixel(x as u32, y as u32);
            // PP-OCR (PaddleOCR) читает кадры через OpenCV, то есть BGR: наши
            // кадры RGBA, поэтому плоскости пишутся в порядке BGR (R↔B).
            for c in 0..3 {
                let v = px[2 - c] as f32 / 255.0;
                // ImageNet-нормализация детектора: (v - mean) / std.
                data[c * fw * fh + y * fw + x] = (v - DET_MEAN[c]) / DET_STD[c];
            }
        }
    }

    let scale_x = w as f32 / nw as f32;
    let scale_y = h as f32 / nh as f32;
    (data, nw, nh, scale_x, scale_y)
}

/// Width a cropped line gets after resizing to height `img_h` (capped at
/// `max_w`), i.e. the width of its recognition tensor column range.
pub fn rec_width(w: u32, h: u32, img_h: u32, max_w: u32) -> u32 {
    let ratio = img_h as f32 / h.max(1) as f32;
    ((w as f32 * ratio).round() as u32).clamp(8, max_w.max(8))
}

/// Build a batched NCHW recognition tensor `[N, 3, img_h, net_w]`.
///
/// Each image is resized to height `img_h` (width proportional, capped at
/// `net_w`) and padded on the right with zeros, which is exactly the
/// normalised mid-grey value, so one ONNX run recognises a whole group of
/// similar-width lines.
pub fn to_rec_batch(images: &[&RgbaImage], img_h: u32, net_w: u32) -> Vec<f32> {
    let (fw, fh) = (net_w as usize, img_h as usize);
    let per_image = 3 * fw * fh;
    let mut data = vec![0f32; images.len() * per_image];
    for (n, img) in images.iter().enumerate() {
        let img = *img;
        let (w, h) = img.dimensions();
        let nw = rec_width(w, h, img_h, net_w);
        let width = nw as usize;
        let resized = imageops::resize(img, nw, img_h, FilterType::Triangle);
        let base = n * per_image;
        for y in 0..fh {
            for x in 0..width {
                let px = resized.get_pixel(x as u32, y as u32);
                // BGR-порядок каналов, как в PaddleOCR PP-OCRv3/v4 (вход был
                // снят как RGBA); правая часть строки остаётся нулевой, т.е.
                // нормализованным средне-серым padding-ом.
                for c in 0..3 {
                    let v = px[2 - c] as f32 / 255.0;
                    data[base + c * fw * fh + y * fw + x] = (v - 0.5) / 0.5;
                }
            }
        }
    }
    data
}

/// Множитель увеличения игрового снимка перед распознаванием (2×).
pub const GAME_SCALE: f32 = 2.0;

/// Средняя яркость, ниже которой кадр считается «тёмным» (светлый текст на
/// тёмной полупрозрачной плашке) и инвертируется.
pub const DARK_MEAN_THRESHOLD: f64 = 128.0;

/// Ширина полосы строки при сортировке боксов (`(y / 20).round()`).
///
/// Учитывает 2× увеличение игрового снимка: строки, отличающиеся по `y` меньше
/// чем на половину полосы, считаются одной строкой и сортируются по `x`.
pub const ROW_BAND: f32 = 20.0;

/// Средняя яркость кадра в оттенках серого (0..=255).
pub fn mean_luma(gray: &GrayImage) -> f64 {
    if gray.width() == 0 || gray.height() == 0 {
        return 0.0;
    }
    let sum: u64 = gray.pixels().map(|p| p[0] as u64).sum();
    sum as f64 / gray.pixels().len() as f64
}

/// Инвертировать изображение в оттенках серого (`v → 255 - v`).
pub fn invert_in_place(gray: &mut GrayImage) {
    for pixel in gray.pixels_mut() {
        pixel[0] = 255 - pixel[0];
    }
}

/// Гистограмма яркости (256 корзин) изображения в оттенках серого.
pub fn luma_histogram(gray: &GrayImage) -> [u64; 256] {
    let mut hist = [0u64; 256];
    for pixel in gray.pixels() {
        hist[pixel[0] as usize] += 1;
    }
    hist
}

/// Порог Оцу по 256-корзинной гистограмме яркости.
///
/// Метод максимизирует межклассовую дисперсию `ω₀ω₁(μ₀ − μ₁)²`. Возвращает
/// порог `t`: пиксели `> t` — фон (белый), `<= t` — текст (чёрный). Пустая
/// гистограмма даёт нейтральный порог 127.
pub fn otsu_threshold_from_histogram(hist: &[u64; 256]) -> u8 {
    let total: u64 = hist.iter().sum();
    if total == 0 {
        return 127;
    }
    let sum_all: f64 = hist
        .iter()
        .enumerate()
        .map(|(level, &count)| level as f64 * count as f64)
        .sum();
    let mut weight_bg = 0u64;
    let mut sum_bg = 0.0f64;
    let mut best_threshold = 0u8;
    let mut best_variance = f64::NEG_INFINITY;
    for level in 0..256usize {
        weight_bg += hist[level];
        if weight_bg == 0 {
            continue;
        }
        let weight_fg = total - weight_bg;
        if weight_fg == 0 {
            break;
        }
        sum_bg += level as f64 * hist[level] as f64;
        let mean_bg = sum_bg / weight_bg as f64;
        let mean_fg = (sum_all - sum_bg) / weight_fg as f64;
        let variance = weight_bg as f64 * weight_fg as f64 * (mean_bg - mean_fg).powi(2);
        if variance > best_variance {
            best_variance = variance;
            best_threshold = level as u8;
        }
    }
    best_threshold
}

/// Порог Оцу для изображения в оттенках серого.
pub fn otsu_threshold(gray: &GrayImage) -> u8 {
    otsu_threshold_from_histogram(&luma_histogram(gray))
}

/// Бинаризация: `> threshold` → белый (255), иначе чёрный (0).
pub fn binarize_in_place(gray: &mut GrayImage, threshold: u8) {
    for pixel in gray.pixels_mut() {
        pixel[0] = if pixel[0] > threshold { 255 } else { 0 };
    }
}

/// Расширить изображение в оттенках серого до трёх каналов (R = G = B).
pub fn gray_to_rgb(gray: &GrayImage) -> RgbImage {
    let (w, h) = gray.dimensions();
    let mut rgb = RgbImage::new(w, h);
    for (x, y, pixel) in gray.enumerate_pixels() {
        let v = pixel[0];
        rgb.put_pixel(x, y, image::Rgb([v, v, v]));
    }
    rgb
}

/// Игровая предобработка снимка области — ровно четыре шага, как в эталонном
/// Python-скрипте (версия 0.93).
///
/// 1. **2× увеличение** [`FilterType::CatmullRom`] — полный аналог
///    `cv2.resize(..., fx=2, fy=2, interpolation=cv2.INTER_CUBIC)`;
/// 2. **оттенки серого** — яркость Luma `0.299*R + 0.587*G + 0.114*B`;
/// 3. **автоинверсия тёмного фона**: если средняя яркость `mean < 128`,
///    каждый пиксель заменяется на `255 - v` (светлый текст на тёмной плашке
///    становится тёмным на светлом);
/// 4. **бинаризация Оцу**: порог по 256-корзинной гистограмме приводит каждый
///    пиксель строго к `0` (текст) или `255` (фон), после чего кадр
///    расширяется в три одинаковых канала RGB для `det` и `rec`.
///
/// Никаких контрастных растяжений по процентилям и белых рамок нет: они
/// искажали масштаб и координаты боксов детектора. Вся обработка — чистый Rust
/// поверх крейта `image` (без OpenCV и Python).
pub fn preprocess_game_image(img: &DynamicImage) -> DynamicImage {
    let width = ((img.width() as f32) * GAME_SCALE).round().max(1.0) as u32;
    let height = ((img.height() as f32) * GAME_SCALE).round().max(1.0) as u32;
    // Шаг 1: 2× (CatmullRom == cv2.INTER_CUBIC).
    let scaled = img.resize_exact(width, height, FilterType::CatmullRom);
    // Шаг 2: оттенки серого по формуле яркости Luma.
    let mut gray = scaled.to_luma8();
    // Шаг 3: автоинверсия тёмного фона (светлый текст на тёмной плашке).
    if mean_luma(&gray) < DARK_MEAN_THRESHOLD {
        invert_in_place(&mut gray);
    }
    // Шаг 4: бинаризация Оцу → строго 0/255, затем три канала RGB.
    let threshold = otsu_threshold(&gray);
    binarize_in_place(&mut gray, threshold);
    DynamicImage::ImageRgb8(gray_to_rgb(&gray))
}

/// Ключ сортировки бокса: номер строки `(y / 20).round()`, затем `x`.
pub fn row_key(rect: [i32; 4]) -> (i32, i32) {
    ((rect[1] as f32 / ROW_BAND).round() as i32, rect[0])
}

/// Отсортировать распознанные строки по строкам изображения и слева направо.
///
/// Сортировка учитывает 2× масштаб игровой предобработки: слова одной строки
/// (`y` в пределах половины [`ROW_BAND`]) всегда идут строго слева направо, без
/// перескоков из-за дрожания координат.
pub fn sort_lines_by_rows(lines: &mut [crate::shared::TextLine]) {
    lines.sort_by_key(|line| row_key(line.rect));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn det_size_caps_and_aligns_to_32() {
        let (w, h) = det_input_size(1920, 1080, 960);
        assert_eq!(w % 32, 0);
        assert_eq!(h % 32, 0);
        assert!(w.max(h) <= 960 + 32, "w={w} h={h}");
    }

    #[test]
    fn det_size_small_image_stays_aligned() {
        let (w, h) = det_input_size(100, 40, 960);
        assert_eq!(w % 32, 0);
        assert_eq!(h % 32, 0);
        assert!(w >= 32 && h >= 32);
    }

    #[test]
    fn det_tensor_shape_matches() {
        let img = RgbaImage::new(200, 100);
        let (data, nw, nh, _sx, _sy) = to_det_tensor(&img, 960);
        assert_eq!(data.len(), (3 * nw * nh) as usize);
    }

    /// Детектор нормализуется по ImageNet (mean/std), как RapidOCR/PaddleOCR:
    /// для чистого красного пикселя каналы B и G дают (0 - mean)/std,
    /// а R — (1 - mean)/std.
    #[test]
    fn det_tensor_uses_imagenet_normalisation() {
        use image::Rgba;
        let img = RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255]));
        let (data, nw, nh, _sx, _sy) = to_det_tensor(&img, 64);
        let plane = (nw * nh) as usize;
        let b = data[0];
        let g = data[plane];
        let r = data[2 * plane];
        assert!((b - (0.0 - DET_MEAN[0]) / DET_STD[0]).abs() < 1e-5, "B = {b}");
        assert!((g - (0.0 - DET_MEAN[1]) / DET_STD[1]).abs() < 1e-5, "G = {g}");
        assert!((r - (1.0 - DET_MEAN[2]) / DET_STD[2]).abs() < 1e-5, "R = {r}");
        // Значения ImageNet, а не «(v - 0.5) / 0.5».
        assert!((b - (-2.117_904)).abs() < 1e-3, "B = {b}");
        assert!((r - 2.64).abs() < 0.01, "R = {r}");
    }

    /// Батч распознавателя: `N` плоскостей в одном тензоре (ТЗ, задача 18.1).
    #[test]
    fn rec_batch_holds_one_plane_per_image() {
        let a = RgbaImage::new(100, 25);
        let b = RgbaImage::new(60, 30);
        let data = to_rec_batch(&[&a, &b], 48, 128);
        assert_eq!(data.len(), 2 * 3 * 48 * 128);
    }

    /// Батч из одной картинки: ширина — по пропорции, высота — `img_h`.
    #[test]
    fn rec_batch_of_one_has_the_proportional_width() {
        let img = RgbaImage::new(90, 30);
        let net_w = rec_width(img.width(), img.height(), 48, 640);
        let data = to_rec_batch(&[&img], 48, net_w);
        assert_eq!(data.len(), (3 * 48 * net_w) as usize);
        assert_eq!(net_w, 144);
    }

    /// Ширина после ресайза пропорциональна высоте и ограничена `max_w`
    /// (`3200` px — лимит 0.95.6: длинные строки абзаца не сжимаются).
    #[test]
    fn rec_width_is_proportional_and_capped() {
        assert_eq!(rec_width(100, 25, 48, 3200), 192);
        // Строка абзаца после 2× и высоты 48 px: 1020 × (48 / 40) = 1224 px —
        // лимит 3200 не срабатывает, буквы сохраняют пропорции.
        assert_eq!(rec_width(1020, 40, 48, 3200), 1224);
        // Совсем длинная строка (4800 px) упирается в лимит 3200, а не в 640.
        assert_eq!(rec_width(4000, 40, 48, 3200), 3200);
        assert_eq!(rec_width(1, 40, 48, 3200), 8);
    }

    /// Тензор распознавателя: каналы идут в порядке BGR (как в PaddleOCR), а
    /// значения нормализованы по схеме `(v/255 - 0.5) / 0.5`.
    #[test]
    fn rec_batch_uses_paddleocr_bgr_channel_order_and_normalisation() {
        use image::Rgba;
        // Чистый красный пиксель: B = 0 → -1.0, G = 0 → -1.0, R = 255 → +1.0.
        let img = RgbaImage::from_pixel(8, 48, Rgba([255, 0, 0, 255]));
        let net_w = rec_width(img.width(), img.height(), 48, 64);
        let data = to_rec_batch(&[&img], 48, net_w);
        let fw = net_w as usize;
        let plane = fw * 48;
        assert!((data[0] + 1.0).abs() < 1e-6, "B-плоскость = {}", data[0]);
        assert!((data[plane] + 1.0).abs() < 1e-6, "G-плоскость = {}", data[plane]);
        assert!(
            (data[2 * plane] - 1.0).abs() < 1e-6,
            "R-плоскость = {}",
            data[2 * plane]
        );
    }

    /// Узкая строка не растягивается и не сжимается: справа остаётся padding
    /// (нормализованный 0 — средне-серый), пропорции сохраняются.
    #[test]
    fn rec_batch_pads_a_narrow_line_on_the_right() {
        use image::Rgba;
        let img = RgbaImage::from_pixel(4, 48, Rgba([0, 0, 0, 255]));
        let net_w = 16u32;
        let data = to_rec_batch(&[&img], 48, net_w);
        let fw = net_w as usize;
        // x = 10 попадает в padding (реальная ширина 4 px).
        let padded = data[5 * fw + 10];
        assert_eq!(padded, 0.0, "padding справа не нулевой: {padded}");
        // Реальная часть — чёрная (B = 0 → -1.0).
        assert!((data[5 * fw] + 1.0).abs() < 1e-6);
    }

    /// Порог Оцу на бимодальном изображении попадает между двумя пиками.
    #[test]
    fn otsu_threshold_splits_a_bimodal_histogram() {
        let mut hist = [0u64; 256];
        hist[20] = 900; // тёмный текст
        hist[230] = 100; // светлый фон
        let threshold = otsu_threshold_from_histogram(&hist);
        assert!(
            (20..230).contains(&threshold),
            "порог Оцу {threshold} вне диапазона 20..230"
        );

        // То же на реальном изображении: 4 светлых пикселя на тёмном фоне.
        let mut gray = GrayImage::from_pixel(8, 8, image::Luma([20u8]));
        for x in 0..2 {
            gray.put_pixel(x, 0, image::Luma([230u8]));
        }
        let threshold = otsu_threshold(&gray);
        assert!((20..230).contains(&threshold), "порог {threshold}");

        // Пустая гистограмма — нейтральный порог, без паники.
        assert_eq!(otsu_threshold_from_histogram(&[0u64; 256]), 127);
    }

    /// Тёмный кадр (mean < 128) инвертируется, затем бинаризуется Оцу: фон
    /// становится белым, текст — чёрным, других значений яркости нет.
    #[test]
    fn dark_frame_is_inverted_and_binarized_with_otsu() {
        // Тёмная плашка (30) со светлой надписью (200) в центре.
        let mut img = RgbaImage::from_pixel(16, 16, image::Rgba([30, 30, 30, 255]));
        for y in 6..10 {
            for x in 6..10 {
                img.put_pixel(x, y, image::Rgba([200, 200, 200, 255]));
            }
        }
        let dynamic = DynamicImage::ImageRgba8(img);
        let gray_before = dynamic.to_luma8();
        assert!(
            mean_luma(&gray_before) < DARK_MEAN_THRESHOLD,
            "кадр должен считаться тёмным: {}",
            mean_luma(&gray_before)
        );

        let prepared = preprocess_game_image(&dynamic);
        // Результат — 3-канальный RGB размером ровно 2× (без белой рамки).
        assert_eq!(prepared.color(), image::ColorType::Rgb8);
        let rgb = prepared.to_rgb8();
        let (w, h) = rgb.dimensions();
        assert_eq!((w, h), (32, 32), "2× увеличение без рамки");
        // Все пиксели — строго чёрные или белые (бинаризация Оцу).
        for pixel in rgb.pixels() {
            assert!(
                pixel[0] == 0 || pixel[0] == 255,
                "Оцу дал промежуточную яркость {}",
                pixel[0]
            );
            assert_eq!(pixel[0], pixel[1], "каналы RGB одинаковые");
            assert_eq!(pixel[0], pixel[2], "каналы RGB одинаковые");
        }
        // Фон содержимого — белый, текст — чёрный (автоинверсия + Оцу).
        assert_eq!(*rgb.get_pixel(2, 2), image::Rgb([255, 255, 255]), "фон белый");
        assert_eq!(
            *rgb.get_pixel(16, 16),
            image::Rgb([0, 0, 0]),
            "светлый текст стал чёрным"
        );
    }

    /// Светлый кадр не инвертируется: чёрный текст остаётся чёрным на белом.
    #[test]
    fn bright_frame_is_not_inverted() {
        let mut img = RgbaImage::from_pixel(16, 16, image::Rgba([220, 220, 220, 255]));
        for y in 6..10 {
            for x in 6..10 {
                img.put_pixel(x, y, image::Rgba([20, 20, 20, 255]));
            }
        }
        let dynamic = DynamicImage::ImageRgba8(img);
        assert!(mean_luma(&dynamic.to_luma8()) >= DARK_MEAN_THRESHOLD);

        let rgb = preprocess_game_image(&dynamic).to_rgb8();
        assert_eq!(*rgb.get_pixel(2, 2), image::Rgb([255, 255, 255]), "фон белый");
        assert_eq!(*rgb.get_pixel(16, 16), image::Rgb([0, 0, 0]), "текст чёрный");
    }

    /// Тёмно-бирюзовая игровая плашка (Caves of Qud) нормализуется теми же
    /// четырьмя шагами: инверсия делает фон светлым, Оцу — чисто белым.
    #[test]
    fn dark_teal_game_background_is_inverted_then_binarized() {
        let mut img = RgbaImage::from_pixel(24, 12, image::Rgba([12, 60, 70, 255]));
        for y in 4..8 {
            for x in 6..18 {
                img.put_pixel(x, y, image::Rgba([235, 240, 235, 255]));
            }
        }
        let dynamic = DynamicImage::ImageRgba8(img);
        assert!(
            mean_luma(&dynamic.to_luma8()) < DARK_MEAN_THRESHOLD,
            "тёмно-бирюзовый фон должен считаться тёмным"
        );

        let rgb = preprocess_game_image(&dynamic).to_rgb8();
        assert_eq!((rgb.width(), rgb.height()), (48, 24), "2× без рамки");
        assert_eq!(*rgb.get_pixel(1, 1), image::Rgb([255, 255, 255]), "фон белый");
        assert_eq!(*rgb.get_pixel(20, 10), image::Rgb([0, 0, 0]), "буквы чёрные");
    }

    /// Пайплайн линейный и без рамки: 40×20 → 80×40, только 0 и 255.
    #[test]
    fn game_image_is_scaled_twice_with_catmull_rom() {
        let img = RgbaImage::from_pixel(40, 20, image::Rgba([40, 40, 40, 255]));
        let prepared = preprocess_game_image(&DynamicImage::ImageRgba8(img));
        assert_eq!(prepared.width(), 80, "ширина ровно 2×");
        assert_eq!(prepared.height(), 40, "высота ровно 2×");
        // Равномерно тёмный кадр инвертируется в 215 и бинаризуется в белый.
        assert_eq!(
            prepared.to_rgb8().get_pixel(0, 0)[0],
            255,
            "равномерный тёмный кадр → белый фон"
        );

        // Слова одной строки идут строго слева направо, строки — сверху вниз.
        let line = |text: &str, x: i32, y: i32| crate::shared::TextLine {
            text: text.to_string(),
            conf: 0.9,
            rect: [x, y, 30, 16],
        };
        let mut lines = vec![
            line("world", 120, 41),
            line("second", 0, 60),
            line("hello", 10, 39),
            line("third", 200, 41),
        ];
        sort_lines_by_rows(&mut lines);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["hello", "world", "third", "second"]);
        // Ключ строки: (y / 20).round(), затем x.
        assert_eq!(row_key([10, 39, 30, 16]), (2, 10));
        assert_eq!(row_key([120, 41, 30, 16]), (2, 120));
    }
}
