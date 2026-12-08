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

/// Белая рамка вокруг подготовленного игрового снимка (px с каждой стороны).
///
/// Детектор `det` не находит буквы, прижатые к самой границе выделенной
/// области, поэтому вокруг подготовленного кадра добавляется белое поле
/// `16 px`: крайние символы строки получают «воздух» и не обрезаются.
pub const GAME_PADDING: u32 = 16;

/// Доля пикселей, отсекаемая при мягком контрастном растяжении с каждой
/// стороны гистограммы (2 % тёмных и 2 % светлых).
pub const CONTRAST_CLIP: f64 = 0.02;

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

/// Процентиль яркости (`fraction` в `0.0..=1.0`) по 256-корзинной гистограмме.
///
/// Используется для мягкого контрастного растяжения: 2 % самых тёмных и 2 %
/// самых светлых пикселей отсекаются как выбросы. Пустая гистограмма даёт `0`.
pub fn luma_percentile(hist: &[u64; 256], fraction: f64) -> u8 {
    let total: u64 = hist.iter().sum();
    if total == 0 {
        return 0;
    }
    let target = (total as f64 * fraction.clamp(0.0, 1.0)).ceil() as u64;
    let mut acc = 0u64;
    for (level, &count) in hist.iter().enumerate() {
        acc += count;
        if acc >= target.max(1) {
            return level as u8;
        }
    }
    255
}

/// Мягкое контрастное растяжение гистограммы (contrast stretch).
///
/// Значения ниже `low` становятся `0`, выше `high` — `255`, между ними
/// яркость растягивается линейно. В отличие от жёсткой бинаризации Оцу
/// антиалиасинг букв сохраняется: пиксельные шрифты не утолщаются, а пробелы
/// между словами не «зарастают». При `high <= low` изображение не меняется.
pub fn contrast_stretch_in_place(gray: &mut GrayImage, low: u8, high: u8) {
    if high <= low {
        return;
    }
    let scale = 255.0 / (high as f32 - low as f32);
    for pixel in gray.pixels_mut() {
        let v = (pixel[0] as f32 - low as f32) * scale;
        pixel[0] = v.clamp(0.0, 255.0) as u8;
    }
}

/// Добавить белую рамку `pad` px со всех четырёх сторон RGB-изображения.
///
/// Белое поле не даёт детектору обрезать крайние буквы строки, прижатые к
/// границе выделенной области.
pub fn with_white_padding(rgb: &RgbImage, pad: u32) -> RgbImage {
    if pad == 0 {
        return rgb.clone();
    }
    let (w, h) = rgb.dimensions();
    let mut padded = RgbImage::from_pixel(w + 2 * pad, h + 2 * pad, image::Rgb([255, 255, 255]));
    for (x, y, pixel) in rgb.enumerate_pixels() {
        padded.put_pixel(x + pad, y + pad, *pixel);
    }
    padded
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

/// Игровая предобработка снимка области (версия 0.92).
///
/// Порядок шагов:
/// 1. **2× увеличение** методом [`FilterType::Triangle`] (билинейный). Кубическая
///    интерполяция (`CatmullRom`) на пиксельном шрифте «раздувала» буквы и
///    съедала пробелы между словами — билинейная оставляет края чёткими;
/// 2. **оттенки серого** (`grayscale`);
/// 3. **автоинверсия тёмного фона**: если средняя яркость `mean < 128`
///    (светлые буквы на тёмной плашке), каждый пиксель заменяется на `255 - v`,
///    чтобы текст стал тёмным на светлом;
/// 4. **мягкое контрастное растяжение** гистограммы (2 %..98 % процентили):
///    жёсткая бинаризация Оцу утолщала сглаженные буквы и склеивала соседние
///    слова, поэтому по умолчанию она заменена на постепенное растяжение
///    контраста (см. [`preprocess_game_image_with`] для жёсткого режима);
/// 5. конвертация в **3-канальный RGB** и **белая рамка [`GAME_PADDING`] px**
///    со всех сторон, чтобы крайние буквы у границ выделения не обрезались.
///
/// Всё реализовано на чистом Rust поверх крейта `image` — без OpenCV и Python.
///
/// Вариант без аргументов (мягкое растяжение контраста) используется в тестах и
/// как документированная точка входа; рабочий OCR-воркер вызывает
/// [`preprocess_game_image_with`], потому что режим бинаризации настраивается.
#[cfg(test)]
pub fn preprocess_game_image(img: &DynamicImage) -> DynamicImage {
    preprocess_game_image_with(img, false)
}

/// Игровая предобработка с опциональной **жёсткой бинаризацией Оцу**.
///
/// `hard_binarize = true` включает прежний режим 0.91 (чисто чёрный текст на
/// чисто белом фоне) — отдельная галочка «Жёсткая бинаризация Оцу» в настройках
/// OCR, по умолчанию выключенная: на сглаженных игровых шрифтах она утолщает
/// буквы и склеивает слова.
pub fn preprocess_game_image_with(img: &DynamicImage, hard_binarize: bool) -> DynamicImage {
    let width = ((img.width() as f32) * GAME_SCALE).round().max(1.0) as u32;
    let height = ((img.height() as f32) * GAME_SCALE).round().max(1.0) as u32;
    let scaled = img.resize_exact(width, height, FilterType::Triangle);
    let mut gray = scaled.to_luma8();
    if mean_luma(&gray) < DARK_MEAN_THRESHOLD {
        invert_in_place(&mut gray);
    }
    if hard_binarize {
        let threshold = otsu_threshold(&gray);
        binarize_in_place(&mut gray, threshold);
    } else {
        let hist = luma_histogram(&gray);
        let low = luma_percentile(&hist, CONTRAST_CLIP);
        let high = luma_percentile(&hist, 1.0 - CONTRAST_CLIP);
        contrast_stretch_in_place(&mut gray, low, high);
    }
    DynamicImage::ImageRgb8(with_white_padding(&gray_to_rgb(&gray), GAME_PADDING))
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

    /// Ширина после ресайза пропорциональна высоте и ограничена `max_w`.
    #[test]
    fn rec_width_is_proportional_and_capped() {
        assert_eq!(rec_width(100, 25, 48, 640), 192);
        assert_eq!(rec_width(4000, 40, 48, 640), 640);
        assert_eq!(rec_width(1, 40, 48, 640), 8);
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

    /// Тёмный кадр (mean < 128) инвертируется: после мягкого контрастного
    /// растяжения фон становится светлым, текст — тёмным, а вокруг содержимого
    /// лежит белая рамка [`GAME_PADDING`] px.
    #[test]
    fn dark_frame_is_inverted_and_stretched() {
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
        // Результат — 3-канальный RGB и белая рамка вокруг содержимого.
        assert_eq!(prepared.color(), image::ColorType::Rgb8);
        let rgb = prepared.to_rgb8();
        let (w, h) = rgb.dimensions();
        assert_eq!(w, 32 + 2 * GAME_PADDING, "ширина: 2× + рамка");
        assert_eq!(h, 32 + 2 * GAME_PADDING, "высота: 2× + рамка");
        assert_eq!(*rgb.get_pixel(0, 0), image::Rgb([255, 255, 255]), "рамка белая");
        assert_eq!(
            *rgb.get_pixel(w - 1, h - 1),
            image::Rgb([255, 255, 255]),
            "рамка белая со всех сторон"
        );
        // Фон содержимого — светлый, текст — тёмный (автоинверсия + растяжение).
        assert!(
            rgb.get_pixel(GAME_PADDING + 2, GAME_PADDING + 2)[0] >= 250,
            "инверсия: тёмный фон → светлый"
        );
        assert!(
            rgb.get_pixel(GAME_PADDING + 16, GAME_PADDING + 16)[0] <= 5,
            "светлый текст → тёмный"
        );
        // Автоинверсия применяется только к тёмным кадрам.
        let bright = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([220, 220, 220, 255]),
        ));
        assert!(mean_luma(&bright.to_luma8()) >= DARK_MEAN_THRESHOLD);
        let bright_rgb = preprocess_game_image(&bright).to_rgb8();
        assert_eq!(
            bright_rgb.get_pixel(GAME_PADDING, GAME_PADDING)[0],
            220,
            "светлый кадр не инвертируется"
        );
    }

    /// Мягкая нормализация тёмно-бирюзового игрового фона: буквы становятся
    /// тёмными на светлом, но антиалиасинг (промежуточные яркости) сохраняется —
    /// жёсткая бинаризация Оцу утолщала буквы и склеивала слова.
    #[test]
    fn soft_stretch_normalises_a_dark_teal_game_background() {
        // Тёмно-бирюзовая плашка Caves of Qud со светлой строкой текста.
        let mut img = RgbaImage::from_pixel(24, 12, image::Rgba([12, 60, 70, 255]));
        for y in 4..8 {
            for x in 6..18 {
                img.put_pixel(x, y, image::Rgba([235, 240, 235, 255]));
            }
        }
        // Пиксель сглаженного края буквы — промежуточная яркость.
        img.put_pixel(18, 5, image::Rgba([120, 150, 150, 255]));
        let dynamic = DynamicImage::ImageRgba8(img);
        assert!(
            mean_luma(&dynamic.to_luma8()) < DARK_MEAN_THRESHOLD,
            "тёмно-бирюзовый фон должен считаться тёмным"
        );

        let prepared = preprocess_game_image(&dynamic);
        let rgb = prepared.to_rgb8();
        // Края рамки — чисто белые (padding 16 px со всех сторон).
        assert_eq!(*rgb.get_pixel(0, 0), image::Rgb([255, 255, 255]));
        assert_eq!(*rgb.get_pixel(rgb.width() - 1, 0), image::Rgb([255, 255, 255]));
        // Фон содержимого светлый, буквы тёмные.
        assert!(rgb.get_pixel(GAME_PADDING + 2, GAME_PADDING + 2)[0] >= 250);
        let darkest = rgb.pixels().map(|p| p[0]).min().expect("изображение не пустое");
        let brightest = rgb.pixels().map(|p| p[0]).max().expect("изображение не пустое");
        assert!(darkest <= 5, "буквы должны стать тёмными: {darkest}");
        assert!(brightest >= 250, "фон должен стать светлым: {brightest}");
        // Мягкость: промежуточные яркости не «схлопнулись» в 0/255.
        assert!(
            rgb.pixels().any(|p| (40..=215).contains(&p[0])),
            "антиалиасинг потерян — это уже жёсткая бинаризация"
        );
    }

    /// Жёсткая бинаризация Оцу — отдельная опция, даёт только 0 и 255.
    #[test]
    fn hard_binarize_option_makes_pure_black_and_white() {
        let mut img = RgbaImage::from_pixel(16, 16, image::Rgba([30, 30, 30, 255]));
        for y in 6..10 {
            for x in 6..10 {
                img.put_pixel(x, y, image::Rgba([200, 200, 200, 255]));
            }
        }
        let prepared = preprocess_game_image_with(&DynamicImage::ImageRgba8(img), true);
        let rgb = prepared.to_rgb8();
        for pixel in rgb.pixels() {
            assert!(
                pixel[0] == 0 || pixel[0] == 255,
                "жёсткая бинаризация дала {}",
                pixel[0]
            );
        }
    }

    /// Процентили гистограммы и мягкое контрастное растяжение.
    #[test]
    fn contrast_stretch_helpers() {
        let mut hist = [0u64; 256];
        hist[20] = 900; // тёмный текст
        hist[230] = 100; // светлый фон
        // 2 % от 1000 = 20 пикселей — это ещё уровень 20.
        assert_eq!(luma_percentile(&hist, 0.02), 20);
        assert_eq!(luma_percentile(&hist, 0.98), 230);
        assert_eq!(luma_percentile(&[0u64; 256], 0.02), 0);

        let mut gray = GrayImage::from_pixel(4, 1, image::Luma([120u8]));
        gray.put_pixel(0, 0, image::Luma([40]));
        gray.put_pixel(3, 0, image::Luma([220]));
        contrast_stretch_in_place(&mut gray, 40, 220);
        assert_eq!(gray.get_pixel(0, 0)[0], 0, "низ → 0");
        assert_eq!(gray.get_pixel(3, 0)[0], 255, "верх → 255");
        // (120 − 40) * 255 / (220 − 40) = 113 — середина остаётся средней.
        assert_eq!(gray.get_pixel(1, 0)[0], 113, "середина остаётся средней");

        // Пустой диапазон не портит изображение.
        let mut flat = GrayImage::from_pixel(2, 1, image::Luma([90u8]));
        contrast_stretch_in_place(&mut flat, 90, 90);
        assert_eq!(flat.get_pixel(0, 0)[0], 90);
    }

    /// 2× увеличение (Triangle) + белая рамка, сортировка боксов по строкам.
    #[test]
    fn game_image_is_scaled_twice_and_rows_are_sorted() {
        let img = RgbaImage::from_pixel(40, 20, image::Rgba([40, 40, 40, 255]));
        let prepared = preprocess_game_image(&DynamicImage::ImageRgba8(img));
        assert_eq!(
            prepared.width(),
            80 + 2 * GAME_PADDING,
            "ширина: 2× плюс белая рамка"
        );
        assert_eq!(
            prepared.height(),
            40 + 2 * GAME_PADDING,
            "высота: 2× плюс белая рамка"
        );
        // Содержимое начинается после рамки: равномерно тёмный кадр (40)
        // инвертируется в 215, растягивать в нём нечего (low == high).
        assert_eq!(
            prepared.to_rgb8().get_pixel(GAME_PADDING, GAME_PADDING)[0],
            215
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
