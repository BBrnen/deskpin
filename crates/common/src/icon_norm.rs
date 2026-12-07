//! Uniform 96x96 RGBA PNG icon normalization so 16x16 legacy icons and 256x256 HD icons
//! render at the exact same perceived size and alignment inside every Deskpin Bento tile
//! (1:1 sharp up to max 96px icon size while using 44% less RAM than 128x128).

use std::io::Cursor;

use anyhow::{Context, Result, bail};
use image::imageops::{self, FilterType};
use image::{ImageFormat, Rgba, RgbaImage};

/// Every normalized icon saved to `data/icons/<id>.png` is an identical 96x96 RGBA PNG.
pub const NORM_SIZE: u32 = 96;
/// Inner content bounding box (~85% of 96px = 82px) leaving 7px clean padding on all 4 sides.
pub const TARGET_BOX: u32 = 82;
const ALPHA_THRESHOLD: u8 = 8;
const MAX_SOURCE_DIM: u32 = 4096;

/// Converts a Win32 BGRA DIB pixel buffer (top-down) into straight RGBA, fixing legacy icons
/// whose color bitmap has an all-zero alpha channel by using the monochrome AND mask (when
/// provided) or opaque alpha on non-black pixels.
pub fn bgra_to_rgba_with_mask(bgra: &[u8], mask_bgra: Option<&[u8]>) -> Result<Vec<u8>> {
    if !bgra.len().is_multiple_of(4) {
        bail!("BGRA buffer length must be a multiple of 4");
    }
    let (pixels, _) = bgra.as_chunks::<4>();
    let has_alpha = pixels.iter().any(|px| px[3] != 0);
    let mut rgba = Vec::with_capacity(bgra.len());
    for (idx, px) in pixels.iter().enumerate() {
        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
        let alpha = if has_alpha {
            a
        } else if let Some(mask) = mask_bgra
            && let Some(m) = mask.get(idx * 4..idx * 4 + 4)
        {
            // In a Win32 monochrome AND mask, white (255) is transparent and black (0) is opaque.
            if m[0] > 127 && m[1] > 127 && m[2] > 127 {
                0
            } else {
                255
            }
        } else if r != 0 || g != 0 || b != 0 {
            255
        } else {
            0
        };
        rgba.extend_from_slice(&[r, g, b, alpha]);
    }
    Ok(rgba)
}

/// Trims empty transparent borders, scales (up or down, preserving aspect ratio) to fit inside
/// `TARGET_BOX x TARGET_BOX`, centers onto a `128x128` RGBA canvas, and encodes as PNG.
pub fn normalize_rgba_to_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let canvas = normalize_rgba(width, height, rgba)?;
    let mut out = Vec::new();
    canvas
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .context("encoding normalized icon PNG")?;
    Ok(out)
}

/// Core pixel normalization returning the exact `128x128` RGBA image.
pub fn normalize_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<RgbaImage> {
    if width == 0 || height == 0 || width > MAX_SOURCE_DIM || height > MAX_SOURCE_DIM {
        bail!("invalid icon dimensions {width}x{height}");
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .context("icon dimensions overflow")?;
    if rgba.len() != expected {
        bail!(
            "icon buffer length {} does not match {}x{} RGBA ({expected})",
            rgba.len(),
            width,
            height
        );
    }

    let img = RgbaImage::from_raw(width, height, rgba.to_vec()).context("building RGBA image")?;

    // Find tight non-transparent bounding box.
    let (mut min_x, mut min_y) = (width, height);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    for (x, y, px) in img.enumerate_pixels() {
        if px[3] > ALPHA_THRESHOLD {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if min_x > max_x || min_y > max_y {
        bail!("extracted icon is completely transparent");
    }

    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let cropped = imageops::crop_imm(&img, min_x, min_y, crop_w, crop_h).to_image();

    let scale = (TARGET_BOX as f32 / crop_w as f32).min(TARGET_BOX as f32 / crop_h as f32);
    let dst_w = ((crop_w as f32 * scale).round() as u32).clamp(1, TARGET_BOX);
    let dst_h = ((crop_h as f32 * scale).round() as u32).clamp(1, TARGET_BOX);

    // Lanczos3 keeps downscaled HD icons razor-sharp; CatmullRom avoids ringing when upscaling tiny 16x16 icons.
    let filter = if scale < 1.0 {
        FilterType::Lanczos3
    } else {
        FilterType::CatmullRom
    };
    let resized = imageops::resize(&cropped, dst_w, dst_h, filter);

    let mut canvas = RgbaImage::from_pixel(NORM_SIZE, NORM_SIZE, Rgba([0, 0, 0, 0]));
    let ox = (NORM_SIZE - dst_w) / 2;
    let oy = (NORM_SIZE - dst_h) / 2;
    imageops::overlay(&mut canvas, &resized, i64::from(ox), i64::from(oy));
    Ok(canvas)
}

/// Decodes an image file's bytes (PNG/ICO/BMP/JPEG/WEBP) and normalizes it to a 128x128 PNG.
pub fn normalize_encoded_to_png(bytes: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes)
        .context("decoding icon image bytes")?
        .into_rgba8();
    normalize_rgba_to_png(img.width(), img.height(), img.as_raw())
}

/// Decodes PNG bytes into `(width, height, straight RGBA)`.
pub fn decode_png_rgba(png: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory_with_format(png, ImageFormat::Png)
        .context("decoding PNG bytes")?
        .into_rgba8();
    let (w, h) = img.dimensions();
    Ok((w, h, img.into_raw()))
}

pub fn has_png_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn non_empty_bounds(img: &RgbaImage) -> (u32, u32, u32, u32) {
        let (mut x0, mut y0) = (img.width(), img.height());
        let (mut x1, mut y1) = (0u32, 0u32);
        for (x, y, px) in img.enumerate_pixels() {
            if px[3] > ALPHA_THRESHOLD {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
        (x0, y0, x1 - x0 + 1, y1 - y0 + 1)
    }

    #[test]
    fn normalizes_tiny_16x16_and_hd_256x256_to_identical_96x96_visual_size() {
        // 16x16 with transparent margins around a 12x12 orange icon
        let mut tiny = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 0]));
        for y in 2..14 {
            for x in 2..14 {
                tiny.put_pixel(x, y, Rgba([245, 158, 11, 255]));
            }
        }
        let tiny_png = normalize_rgba_to_png(16, 16, tiny.as_raw()).unwrap();
        assert!(has_png_signature(&tiny_png));
        let (tw, th, t_raw) = decode_png_rgba(&tiny_png).unwrap();
        assert_eq!((tw, th), (NORM_SIZE, NORM_SIZE));
        let tiny_out = RgbaImage::from_raw(tw, th, t_raw).unwrap();
        let (_, _, tiny_vis_w, tiny_vis_h) = non_empty_bounds(&tiny_out);

        // 256x256 full-bleed blue icon
        let hd = RgbaImage::from_pixel(256, 256, Rgba([59, 130, 246, 255]));
        let hd_png = normalize_rgba_to_png(256, 256, hd.as_raw()).unwrap();
        let (hw, hh, h_raw) = decode_png_rgba(&hd_png).unwrap();
        assert_eq!((hw, hh), (NORM_SIZE, NORM_SIZE));
        let hd_out = RgbaImage::from_raw(hw, hh, h_raw).unwrap();
        let (_, _, hd_vis_w, hd_vis_h) = non_empty_bounds(&hd_out);

        assert_eq!((tiny_vis_w, tiny_vis_h), (TARGET_BOX, TARGET_BOX));
        assert_eq!((hd_vis_w, hd_vis_h), (TARGET_BOX, TARGET_BOX));
    }

    #[test]
    fn non_square_icon_preserves_aspect_ratio_and_centers() {
        // 200x100 wide banner icon
        let wide = RgbaImage::from_pixel(200, 100, Rgba([16, 185, 129, 255]));
        let out = normalize_rgba(200, 100, wide.as_raw()).unwrap();
        assert_eq!(out.dimensions(), (NORM_SIZE, NORM_SIZE));
        let (x, y, w, h) = non_empty_bounds(&out);
        assert_eq!(w, TARGET_BOX);
        assert_eq!(h, TARGET_BOX / 2);
        assert_eq!(x, (NORM_SIZE - w) / 2);
        assert_eq!(y, (NORM_SIZE - h) / 2);
    }

    #[test]
    fn bgra_alpha_fixup_uses_and_mask_when_alpha_is_all_zero() {
        // 2 pixels in BGRA with alpha = 0: pixel 0 opaque (mask=0), pixel 1 transparent (mask=255)
        let color = [10, 20, 30, 0, 40, 50, 60, 0];
        let mask = [0, 0, 0, 0, 255, 255, 255, 0];
        let rgba = bgra_to_rgba_with_mask(&color, Some(&mask)).unwrap();
        assert_eq!(rgba, vec![30, 20, 10, 255, 60, 50, 40, 0]);
    }
}
