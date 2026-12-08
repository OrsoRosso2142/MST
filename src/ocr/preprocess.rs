//! Image preprocessing shared by detection and recognition.
//!
//! Normalisation follows the PP-OCR scale=1/255, mean=0.5, std=0.5 convention
//! used by the RapidOCR ONNX models we download.

use image::imageops::FilterType;
use image::{imageops, RgbaImage};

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
}
