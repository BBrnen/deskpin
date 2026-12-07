//! Ultra-low-RAM event-driven Windows desktop wallpaper reader, 1/4-resolution cache, and fast
//! 3-pass separable CPU box blur (~Gaussian) for Windows 10 frosted glass with ZERO GPU blur
//! pyramids and < 1 MB total wallpaper RAM (0.000 ms idle CPU — never polls).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use common::config::GlassFrost;
use image::imageops::{self, FilterType};
use image::{Rgba, RgbaImage};

/// Cache the full desktop wallpaper at 1/4 screen width (capped at 480 px wide, e.g. 480x270 = ~518 KB!).
const MAX_CACHE_W: u32 = 480;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperFit {
    Fill,
    Fit,
    Stretch,
    Tile,
    Center,
}

struct CachedWallpaper {
    screen_w: u32,
    screen_h: u32,
    /// Full-desktop pre-composited RGBA image at ~1/4 screen resolution (~518 KB on 1080p).
    buf: RgbaImage,
    /// Scale factor of `buf` relative to physical screen pixels (`buf.width / screen_w`).
    buf_scale: f32,
}

static CACHE: OnceLock<Mutex<Option<Arc<CachedWallpaper>>>> = OnceLock::new();
static LOADING: AtomicBool = AtomicBool::new(false);
static RELOAD_WANTED: AtomicBool = AtomicBool::new(false);
static TARGET_SCREEN: Mutex<(u32, u32)> = Mutex::new((1920, 1080));

fn cache() -> &'static Mutex<Option<Arc<CachedWallpaper>>> {
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Loads/reloads the 1/4-resolution desktop wallpaper cache on a single coalesced background thread
/// (NEVER touches disk or `image::open` on the Win32 UI thread!) and invokes `on_ready` when done.
pub fn request_async_load(
    screen_w: u32,
    screen_h: u32,
    force: bool,
    on_ready: Arc<dyn Fn() + Send + Sync>,
) {
    let sw = screen_w.max(320);
    let sh = screen_h.max(200);
    if !force
        && let Ok(guard) = cache().lock()
        && let Some(existing) = guard.as_ref()
        && existing.screen_w == sw
        && existing.screen_h == sh
    {
        return;
    }
    if let Ok(mut target) = TARGET_SCREEN.lock() {
        *target = (sw, sh);
    }
    RELOAD_WANTED.store(true, Ordering::SeqCst);
    if LOADING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("deskpin-wallpaper".into())
        .spawn(move || {
            loop {
                RELOAD_WANTED.store(false, Ordering::SeqCst);
                let (w, h) = TARGET_SCREEN.lock().map(|g| *g).unwrap_or((1920, 1080));
                let fresh = Arc::new(build_desktop_cache(w, h));
                if let Ok(mut guard) = cache().lock() {
                    *guard = Some(fresh);
                }
                on_ready();
                if !RELOAD_WANTED.load(Ordering::SeqCst) {
                    LOADING.store(false, Ordering::SeqCst);
                    if !RELOAD_WANTED.load(Ordering::SeqCst) || LOADING.swap(true, Ordering::SeqCst)
                    {
                        break;
                    }
                }
            }
        });
    if spawned.is_err() {
        LOADING.store(false, Ordering::SeqCst);
    }
}

/// Instant non-blocking solid-color fallback while the real wallpaper decodes off the UI thread.
pub fn solid_fallback_backdrop() -> (u32, u32, Vec<u8>) {
    let [r, g, b] = desktop_solid_color();
    (2, 2, [r, g, b, 255].repeat(4))
}

/// Pure in-memory crop + 3-pass separable box blur from the warm 1/4-res wallpaper cache (<0.5 ms,
/// zero disk I/O). Returns `None` if the cache has not been loaded yet for `(screen_w, screen_h)`.
pub fn try_crop_blurred_backdrop_cached(
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    screen_w: u32,
    screen_h: u32,
    frost: GlassFrost,
) -> Option<(u32, u32, Vec<u8>)> {
    let sw = screen_w.max(320);
    let sh = screen_h.max(200);
    let wp = cache()
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .filter(|c| c.screen_w == sw && c.screen_h == sh)?;
    Some(crop_from_cached(
        &wp,
        x,
        y,
        w.max(64),
        h.max(64),
        frost.cpu_blur_radius(),
    ))
}

/// Crops a blurred studio backdrop synchronously for headless `--snap` previews & unit tests.
pub fn crop_studio_backdrop(w: u32, h: u32, frost: GlassFrost, dark: bool) -> (u32, u32, Vec<u8>) {
    let bw = w.max(64);
    let bh = h.max(64);
    let radius = frost.cpu_blur_radius();
    let out_w = (bw / 4).clamp(64, 240);
    let out_h = ((bh as f32 * out_w as f32 / bw as f32).round() as u32).clamp(32, 180);
    let mut rgba = studio_backdrop(out_w, out_h, dark).into_raw();
    box_blur_3pass_rgba(&mut rgba, out_w as usize, out_h as usize, radius as usize);
    (out_w, out_h, rgba)
}

fn crop_from_cached(
    wp: &CachedWallpaper,
    x: i32,
    y: i32,
    bw: u32,
    bh: u32,
    radius: u32,
) -> (u32, u32, Vec<u8>) {
    let sx =
        ((x as f32 * wp.buf_scale).round() as i32).clamp(0, (wp.buf.width() as i32 - 1).max(0));
    let sy =
        ((y as f32 * wp.buf_scale).round() as i32).clamp(0, (wp.buf.height() as i32 - 1).max(0));
    let cw = ((bw as f32 * wp.buf_scale).round() as u32)
        .max(1)
        .min(wp.buf.width().saturating_sub(sx as u32).max(1));
    let ch = ((bh as f32 * wp.buf_scale).round() as u32)
        .max(1)
        .min(wp.buf.height().saturating_sub(sy as u32).max(1));

    // Include a small margin around the crop before blurring so Bento edges never darken or halo.
    let pad = radius.min(12) as i32;
    let ex0 = (sx - pad).max(0) as u32;
    let ey0 = (sy - pad).max(0) as u32;
    let ex1 = (sx + cw as i32 + pad).min(wp.buf.width() as i32) as u32;
    let ey1 = (sy + ch as i32 + pad).min(wp.buf.height() as i32) as u32;
    let ew = ex1.saturating_sub(ex0).max(1);
    let eh = ey1.saturating_sub(ey0).max(1);

    let mut expanded = imageops::crop_imm(&wp.buf, ex0, ey0, ew, eh)
        .to_image()
        .into_raw();
    box_blur_3pass_rgba(&mut expanded, ew as usize, eh as usize, radius as usize);

    // Extract the exact unpadded Bento rect from the blurred expanded buffer.
    let dx = (sx as u32).saturating_sub(ex0);
    let dy = (sy as u32).saturating_sub(ey0);
    let out_w = cw.min(ew.saturating_sub(dx)).max(1);
    let out_h = ch.min(eh.saturating_sub(dy)).max(1);
    let mut out = vec![0u8; (out_w * out_h * 4) as usize];
    for row in 0..out_h {
        let src_off = (((dy + row) * ew + dx) * 4) as usize;
        let dst_off = (row * out_w * 4) as usize;
        let len = (out_w * 4) as usize;
        out[dst_off..dst_off + len].copy_from_slice(&expanded[src_off..src_off + len]);
    }
    (out_w, out_h, out)
}

/// Fast O(W*H) 3-pass separable box blur on RGBA pixels (approximates a true Gaussian blur with
/// clamped edges and opaque alpha). Operates on ~180x120 slices in <0.5 ms.
pub fn box_blur_3pass_rgba(rgba: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return;
    }
    let mut tmp = vec![0u8; rgba.len()];
    for _ in 0..3 {
        blur_horizontal(rgba, &mut tmp, w, h, radius);
        blur_vertical(&tmp, rgba, w, h, radius);
    }
}

fn blur_horizontal(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize) {
    let r = radius as isize;
    let win = (2 * radius + 1) as u32;
    let half = win / 2;
    let wm1 = (w - 1) as isize;

    for y in 0..h {
        let row = y * w * 4;
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        for k in -r..=r {
            let x = k.clamp(0, wm1) as usize;
            let o = row + x * 4;
            sr += u32::from(src[o]);
            sg += u32::from(src[o + 1]);
            sb += u32::from(src[o + 2]);
        }
        for x in 0..w {
            let o = row + x * 4;
            dst[o] = ((sr + half) / win) as u8;
            dst[o + 1] = ((sg + half) / win) as u8;
            dst[o + 2] = ((sb + half) / win) as u8;
            dst[o + 3] = 255;

            let add_x = (x as isize + r + 1).clamp(0, wm1) as usize;
            let sub_x = (x as isize - r).clamp(0, wm1) as usize;
            let ao = row + add_x * 4;
            let so = row + sub_x * 4;
            sr = sr + u32::from(src[ao]) - u32::from(src[so]);
            sg = sg + u32::from(src[ao + 1]) - u32::from(src[so + 1]);
            sb = sb + u32::from(src[ao + 2]) - u32::from(src[so + 2]);
        }
    }
}

fn blur_vertical(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize) {
    let r = radius as isize;
    let win = (2 * radius + 1) as u32;
    let half = win / 2;
    let hm1 = (h - 1) as isize;
    let stride = w * 4;

    for x in 0..w {
        let col = x * 4;
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        for k in -r..=r {
            let y = k.clamp(0, hm1) as usize;
            let o = y * stride + col;
            sr += u32::from(src[o]);
            sg += u32::from(src[o + 1]);
            sb += u32::from(src[o + 2]);
        }
        for y in 0..h {
            let o = y * stride + col;
            dst[o] = ((sr + half) / win) as u8;
            dst[o + 1] = ((sg + half) / win) as u8;
            dst[o + 2] = ((sb + half) / win) as u8;
            dst[o + 3] = 255;

            let add_y = (y as isize + r + 1).clamp(0, hm1) as usize;
            let sub_y = (y as isize - r).clamp(0, hm1) as usize;
            let ao = add_y * stride + col;
            let so = sub_y * stride + col;
            sr = sr + u32::from(src[ao]) - u32::from(src[so]);
            sg = sg + u32::from(src[ao + 1]) - u32::from(src[so + 1]);
            sb = sb + u32::from(src[ao + 2]) - u32::from(src[so + 2]);
        }
    }
}

fn build_desktop_cache(screen_w: u32, screen_h: u32) -> CachedWallpaper {
    // Store at 1/4 screen width (capped at 480px wide -> ~518 KB on 1080p) and drop source immediately!
    let target_w = (screen_w / 4).clamp(160, MAX_CACHE_W) as f32;
    let buf_scale = (target_w / screen_w as f32).min(1.0);
    let bw = ((screen_w as f32 * buf_scale).round() as u32).max(64);
    let bh = ((screen_h as f32 * buf_scale).round() as u32).max(64);
    let bg_rgb = desktop_solid_color();

    let buf = if let Some((path, fit)) = read_system_wallpaper()
        && let Ok(img) = image::open(&path)
    {
        compose_wallpaper(img.into_rgba8(), bw, bh, buf_scale, fit, bg_rgb)
    } else {
        RgbaImage::from_pixel(bw, bh, Rgba([bg_rgb[0], bg_rgb[1], bg_rgb[2], 255]))
    };

    CachedWallpaper {
        screen_w,
        screen_h,
        buf,
        buf_scale,
    }
}

fn compose_wallpaper(
    src: RgbaImage,
    dst_w: u32,
    dst_h: u32,
    buf_scale: f32,
    fit: WallpaperFit,
    bg: [u8; 3],
) -> RgbaImage {
    let mut canvas = RgbaImage::from_pixel(dst_w, dst_h, Rgba([bg[0], bg[1], bg[2], 255]));
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return canvas;
    }
    match fit {
        WallpaperFit::Stretch => imageops::resize(&src, dst_w, dst_h, FilterType::Triangle),
        WallpaperFit::Fill => {
            let scale = (dst_w as f32 / sw as f32).max(dst_h as f32 / sh as f32);
            let rw = ((sw as f32 * scale).round() as u32).max(dst_w);
            let rh = ((sh as f32 * scale).round() as u32).max(dst_h);
            let resized = imageops::resize(&src, rw, rh, FilterType::Triangle);
            let ox = (rw - dst_w) / 2;
            let oy = (rh - dst_h) / 2;
            imageops::crop_imm(&resized, ox, oy, dst_w, dst_h).to_image()
        }
        WallpaperFit::Fit => {
            let scale = (dst_w as f32 / sw as f32).min(dst_h as f32 / sh as f32);
            let rw = ((sw as f32 * scale).round() as u32).clamp(1, dst_w);
            let rh = ((sh as f32 * scale).round() as u32).clamp(1, dst_h);
            let resized = imageops::resize(&src, rw, rh, FilterType::Triangle);
            let ox = ((dst_w - rw) / 2) as i64;
            let oy = ((dst_h - rh) / 2) as i64;
            imageops::overlay(&mut canvas, &resized, ox, oy);
            canvas
        }
        WallpaperFit::Center => {
            let rw = ((sw as f32 * buf_scale).round() as u32).max(1);
            let rh = ((sh as f32 * buf_scale).round() as u32).max(1);
            let scaled = imageops::resize(&src, rw, rh, FilterType::Triangle);
            let ox = (dst_w as i64 - rw as i64) / 2;
            let oy = (dst_h as i64 - rh as i64) / 2;
            imageops::overlay(&mut canvas, &scaled, ox, oy);
            canvas
        }
        WallpaperFit::Tile => {
            let rw = ((sw as f32 * buf_scale).round() as u32).max(1);
            let rh = ((sh as f32 * buf_scale).round() as u32).max(1);
            let scaled = imageops::resize(&src, rw, rh, FilterType::Triangle);
            let mut y = 0u32;
            while y < dst_h {
                let mut x = 0u32;
                while x < dst_w {
                    imageops::overlay(&mut canvas, &scaled, x as i64, y as i64);
                    x = x.saturating_add(rw);
                }
                y = y.saturating_add(rh);
            }
            canvas
        }
    }
}

/// Tasteful studio desktop backdrop for headless `--snap` previews so frosted-glass blur is clearly
/// visible and verifiable without depending on whatever wallpaper is on the build host.
pub fn studio_backdrop(w: u32, h: u32, dark: bool) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    let wf = (w.saturating_sub(1)).max(1) as f32;
    let hf = (h.saturating_sub(1)).max(1) as f32;
    for (x, y, px) in img.enumerate_pixels_mut() {
        let u = x as f32 / wf;
        let v = y as f32 / hf;
        let d1 = ((u - 0.18).powi(2) + (v - 0.22).powi(2)).sqrt();
        let d2 = ((u - 0.84).powi(2) + (v - 0.78).powi(2)).sqrt();
        let glow1 = (1.0 - (d1 * 1.45).min(1.0)).powi(2);
        let glow2 = (1.0 - (d2 * 1.35).min(1.0)).powi(2);
        let (r, g, b) = if dark {
            let base_r = 18.0 + u * 16.0 + glow1 * 96.0 + glow2 * 22.0;
            let base_g = 22.0 + v * 14.0 + glow1 * 56.0 + glow2 * 48.0;
            let base_b = 34.0 + (1.0 - u) * 20.0 + glow1 * 18.0 + glow2 * 86.0;
            (base_r, base_g, base_b)
        } else {
            let base_r = 186.0 + glow1 * 58.0 - glow2 * 24.0;
            let base_g = 196.0 + glow1 * 34.0 - glow2 * 8.0;
            let base_b = 222.0 - glow1 * 32.0 + glow2 * 26.0;
            (base_r, base_g, base_b)
        };
        *px = Rgba([
            r.clamp(0.0, 255.0) as u8,
            g.clamp(0.0, 255.0) as u8,
            b.clamp(0.0, 255.0) as u8,
            255,
        ]);
    }
    img
}

#[cfg(windows)]
fn read_system_wallpaper() -> Option<(PathBuf, WallpaperFit)> {
    use common::pipe::windows::wide;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETDESKWALLPAPER, SystemParametersInfoW,
    };

    let mut buf = [0u16; 512];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            buf.as_mut_ptr().cast(),
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if len == 0 {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&buf[..len]));
    if !path.is_file() {
        return None;
    }

    let read_sz = |name: &str| -> Option<String> {
        let key = wide(r"Control Panel\Desktop");
        let val = wide(name);
        let mut out = [0u16; 64];
        let mut bytes = (out.len() * 2) as u32;
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                val.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                out.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if code != ERROR_SUCCESS || bytes < 2 {
            return None;
        }
        let n = ((bytes as usize) / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&out[..n]))
    };

    let tiled = read_sz("TileWallpaper").as_deref() == Some("1");
    let fit = if tiled {
        WallpaperFit::Tile
    } else {
        match read_sz("WallpaperStyle").as_deref() {
            Some("10") | Some("22") => WallpaperFit::Fill,
            Some("6") => WallpaperFit::Fit,
            Some("2") => WallpaperFit::Stretch,
            Some("0") => WallpaperFit::Center,
            _ => WallpaperFit::Fill,
        }
    };
    Some((path, fit))
}

#[cfg(not(windows))]
fn read_system_wallpaper() -> Option<(PathBuf, WallpaperFit)> {
    None
}

#[cfg(windows)]
fn desktop_solid_color() -> [u8; 3] {
    use windows_sys::Win32::Graphics::Gdi::{COLOR_DESKTOP, GetSysColor};
    let c = unsafe { GetSysColor(COLOR_DESKTOP) };
    [
        (c & 0xff) as u8,
        ((c >> 8) & 0xff) as u8,
        ((c >> 16) & 0xff) as u8,
    ]
}

#[cfg(not(windows))]
fn desktop_solid_color() -> [u8; 3] {
    [22, 26, 36]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarter_res_crop_and_3pass_box_blur_produce_smooth_tiny_rgba() {
        let (w, h, rgba) = crop_studio_backdrop(720, 480, GlassFrost::Medium, true);
        assert!(w > 0 && w <= 240);
        assert!(h > 0 && h <= 180);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        // Verify box blur diffuses a sharp impulse smoothly and preserves opaque alpha.
        let mut sharp = vec![0u8; 32 * 32 * 4];
        for px in sharp.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let mid = (16 * 32 + 16) * 4;
        sharp[mid] = 255;
        box_blur_3pass_rgba(&mut sharp, 32, 32, 3);
        assert!(sharp[mid] < 200 && sharp[mid] > 0);
        assert!(sharp[mid + 4] > 0);
        assert_eq!(sharp[mid + 3], 255);
    }
}
