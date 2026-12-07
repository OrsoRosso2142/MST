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

/// Build a normalised NCHW `f32` detection tensor plus the scale factors that
/// map a detected box back to the original image coordinates.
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
            for c in 0..3 {
                let v = px[c] as f32 / 255.0;
                data[c * fw * fh + y * fw + x] = (v - 0.5) / 0.5;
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
                for c in 0..3 {
                    let v = px[c] as f32 / 255.0;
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
}
