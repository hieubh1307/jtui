//! Attachment download caching, `AttachmentIndex`, protocol detection, off-thread decode/resize,
//! and OS file open/save helpers.

pub mod cache;
pub mod clipboard;
pub mod halfblocks;
pub mod index;
pub mod protocol;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use directories::UserDirs;
use image::DynamicImage;
use ratatui::layout::Size;
use ratatui_image::Resize;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::sliced::SlicedProtocol;
use thiserror::Error;

pub use crate::media::cache::{
    DEFAULT_MAX_CACHE_BYTES, DiskCache, default_attachment_cache_dir, sanitize_attachment_id,
    site_hash,
};
pub use crate::media::clipboard::{
    ClipboardPayload, cleanup_temp_paste_file, format_pasted_image_filename,
    format_pasted_image_markdown, read_clipboard_for_composer, save_rgba_as_temp_png,
};
pub use crate::media::halfblocks::{
    FixedImageProtocol, FixedImageWidget, HalfblockCell, ImageEncodeOptions, InlineImageProtocol,
    InlineImageWidget, QuantizedHalfblocks, composite_over_rgb, picker_with_background,
};
pub use crate::media::index::AttachmentIndex;
pub use crate::media::protocol::{
    DEFAULT_FALLBACK_FONT_SIZE, ImageProtocolConfig, PICKER_QUERY_TIMEOUT_MS, PickerInit,
    detect_picker, detect_picker_with, detect_picker_with_result, fallback_halfblocks_picker,
    picker_query_options, protocol_display_label, tmux_fallback_toast,
};
use crate::ui::theme::ColorDepth;

/// Errors produced by media caching, decoding, encoding, or OS file helpers.
#[derive(Debug, Error)]
pub enum MediaError {
    /// Filesystem I/O failure.
    #[error("media I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Image decoding failure (`image` crate).
    #[error("failed to decode image: {0}")]
    Decode(#[from] image::ImageError),

    /// Terminal graphics protocol encoding failure (`ratatui-image`).
    #[error("failed to encode terminal image protocol: {0}")]
    Protocol(String),

    /// Invalid or unsupported attachment input.
    #[error("invalid attachment: {0}")]
    InvalidAttachment(String),
}

/// A decoded raster image cached in memory alongside its pixel dimensions and disk cache path.
#[derive(Clone)]
pub struct DecodedImage {
    /// Decoded RGBA/RGB image buffer shared across inline/thumbnail/viewer encoders.
    pub image: Arc<DynamicImage>,
    /// Intrinsic pixel width.
    pub width: u32,
    /// Intrinsic pixel height.
    pub height: u32,
    /// Local path inside the disk cache where raw attachment bytes are stored.
    pub cache_path: PathBuf,
}

impl fmt::Debug for DecodedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("cache_path", &self.cache_path)
            .finish()
    }
}

/// Decodes raw image bytes into a shared [`DynamicImage`] and returns `(image, width, height)`.
pub fn decode_image_bytes(bytes: &[u8]) -> Result<(Arc<DynamicImage>, u32, u32), MediaError> {
    let img = image::load_from_memory(bytes)?;
    let width = img.width();
    let height = img.height();
    Ok((Arc::new(img), width, height))
}

/// Encodes a [`DynamicImage`] into an [`InlineImageProtocol`] suitable for vertically scrollable views.
///
/// For half-blocks on non-truecolor terminals (`Indexed256` or `Ansi16`), cells are pre-quantized at
/// encode time using the shared colour-depth mapper so no 24-bit RGB escapes reach the backend.
/// Transparent PNGs are composited onto `options.background_rgb` in half-block mode.
pub fn encode_inline_sliced(
    picker: &Picker,
    image: &DynamicImage,
    width: u16,
    height: u16,
    options: ImageEncodeOptions,
) -> Result<Arc<InlineImageProtocol>, MediaError> {
    let size = Size::new(width.max(1), height.max(1));
    if picker.protocol_type() != ProtocolType::Halfblocks {
        let sliced =
            SlicedProtocol::new_with_resize(picker, image.clone(), size, Resize::Fit(None))
                .map_err(|err| MediaError::Protocol(err.to_string()))?;
        return Ok(Arc::new(InlineImageProtocol::Native(sliced)));
    }

    let prepared = composite_over_rgb(image, options.background_rgb);
    let picker_bg = picker_with_background(picker, options.background_rgb);
    if options.color_depth == ColorDepth::Rgb {
        let sliced = SlicedProtocol::new_with_resize(&picker_bg, prepared, size, Resize::Fit(None))
            .map_err(|err| MediaError::Protocol(err.to_string()))?;
        Ok(Arc::new(InlineImageProtocol::Native(sliced)))
    } else {
        let proto = picker_bg
            .new_protocol(prepared, size, Resize::Fit(None))
            .map_err(|err| MediaError::Protocol(err.to_string()))?;
        Ok(Arc::new(InlineImageProtocol::Quantized(
            QuantizedHalfblocks::from_protocol(&proto, options.color_depth),
        )))
    }
}

fn encode_fixed_for_size(
    picker: &Picker,
    image: &DynamicImage,
    size: Size,
    options: ImageEncodeOptions,
) -> Result<Arc<FixedImageProtocol>, MediaError> {
    if picker.protocol_type() != ProtocolType::Halfblocks {
        let proto = picker
            .new_protocol(image.clone(), size, Resize::Fit(None))
            .map_err(|err| MediaError::Protocol(err.to_string()))?;
        return Ok(Arc::new(FixedImageProtocol::Native(proto)));
    }

    let prepared = composite_over_rgb(image, options.background_rgb);
    let picker_bg = picker_with_background(picker, options.background_rgb);
    let proto = picker_bg
        .new_protocol(prepared, size, Resize::Fit(None))
        .map_err(|err| MediaError::Protocol(err.to_string()))?;
    if options.color_depth == ColorDepth::Rgb {
        Ok(Arc::new(FixedImageProtocol::Native(proto)))
    } else {
        Ok(Arc::new(FixedImageProtocol::Quantized(
            QuantizedHalfblocks::from_protocol(&proto, options.color_depth),
        )))
    }
}

/// Encodes a [`DynamicImage`] into a fixed-size [`FixedImageProtocol`] for thumbnails.
pub fn encode_thumbnail(
    picker: &Picker,
    image: &DynamicImage,
    width: u16,
    height: u16,
    options: ImageEncodeOptions,
) -> Result<Arc<FixedImageProtocol>, MediaError> {
    let size = Size::new(width.max(1), height.max(1));
    encode_fixed_for_size(picker, image, size, options)
}

/// Encodes a [`DynamicImage`] for the full-screen Image Viewer at `zoom_pct` (`0` = Fit).
///
/// When `zoom_pct == 0`, the image fits proportionally within `(width, height)` cells.
/// When `zoom_pct > 0`, the image is scaled relative to its native pixel size and centered-cropped
/// if magnified beyond the viewport cell dimensions so `+`/`-` zoom visibly magnifies detail.
pub fn encode_viewer(
    picker: &Picker,
    image: &DynamicImage,
    width: u16,
    height: u16,
    zoom_pct: u16,
    options: ImageEncodeOptions,
) -> Result<Arc<FixedImageProtocol>, MediaError> {
    let cols = width.max(1);
    let rows = height.max(1);
    let max_size = Size::new(cols, rows);

    if zoom_pct == 0 {
        return encode_fixed_for_size(picker, image, max_size, options);
    }

    let font = picker.font_size();
    let font_w = u32::from(font.width.max(1));
    let font_h = u32::from(font.height.max(1));
    let vp_px_w = u32::from(cols).saturating_mul(font_w).max(1);
    let vp_px_h = u32::from(rows).saturating_mul(font_h).max(1);

    let img_w = image.width().max(1);
    let img_h = image.height().max(1);
    let zoom = u32::from(zoom_pct.clamp(25, 400));

    let scaled_w = (u64::from(img_w) * u64::from(zoom) / 100).max(1);
    let scaled_h = (u64::from(img_h) * u64::from(zoom) / 100).max(1);

    if scaled_w <= u64::from(vp_px_w) && scaled_h <= u64::from(vp_px_h) {
        let target_cols = (scaled_w as u32).div_ceil(font_w).clamp(1, u32::from(cols)) as u16;
        let target_rows = (scaled_h as u32).div_ceil(font_h).clamp(1, u32::from(rows)) as u16;
        return encode_fixed_for_size(picker, image, Size::new(target_cols, target_rows), options);
    }

    // Zoomed beyond viewport: center-crop the visible region of the source image and fit to viewport.
    let crop_w = ((u64::from(vp_px_w) * 100) / u64::from(zoom)).clamp(1, u64::from(img_w)) as u32;
    let crop_h = ((u64::from(vp_px_h) * 100) / u64::from(zoom)).clamp(1, u64::from(img_h)) as u32;
    let crop_x = img_w.saturating_sub(crop_w) / 2;
    let crop_y = img_h.saturating_sub(crop_h) / 2;
    let cropped = image.crop_imm(crop_x, crop_y, crop_w, crop_h);

    let target_cols = ((u64::from(crop_w) * u64::from(zoom) / 100) as u32)
        .div_ceil(font_w)
        .clamp(1, u32::from(cols)) as u16;
    let target_rows = ((u64::from(crop_h) * u64::from(zoom) / 100) as u32)
        .div_ceil(font_h)
        .clamp(1, u32::from(rows)) as u16;

    encode_fixed_for_size(
        picker,
        &cropped,
        Size::new(target_cols, target_rows),
        options,
    )
}

/// Resolves the user's Downloads directory (falling back to home directory or current directory).
#[must_use]
pub fn default_downloads_dir() -> PathBuf {
    if let Some(dirs) = UserDirs::new() {
        if let Some(dl) = dirs.download_dir() {
            return dl.to_path_buf();
        }
        return dirs.home_dir().to_path_buf();
    }
    std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir())
}

/// Saves attachment `bytes` into `downloads_dir` (or [`default_downloads_dir`]), deduplicating collisions.
pub fn save_bytes_to_downloads(
    filename: &str,
    bytes: &[u8],
    downloads_dir: Option<&Path>,
) -> Result<PathBuf, MediaError> {
    let dir = downloads_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(default_downloads_dir);
    fs::create_dir_all(&dir)?;

    let safe_name = sanitize_download_filename(filename);
    let dest = deduplicate_path(&dir, &safe_name);
    fs::write(&dest, bytes)?;
    Ok(dest)
}

/// Opens a local cached file path with the platform's default OS application.
pub fn open_path_with_os(path: &Path) -> Result<(), MediaError> {
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(path).spawn();

    #[cfg(target_os = "linux")]
    let status = Command::new("xdg-open").arg(path).spawn();

    #[cfg(target_os = "windows")]
    let status = Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(path)
        .spawn();

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let status: std::io::Result<std::process::Child> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "unsupported platform for OS file launch",
    ));

    status.map(|_| ()).map_err(MediaError::Io)
}

fn sanitize_download_filename(filename: &str) -> String {
    let base = filename
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | '\0') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "attachment".to_string()
    } else {
        trimmed.to_string()
    }
}

fn deduplicate_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }

    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(filename);
    let ext = path.extension().and_then(|e| e.to_str());

    for n in 1..10_000_u32 {
        let next_name = match ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let next = dir.join(next_name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{stem}_saved"))
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn decodes_and_encodes_probe_png_for_inline_thumb_and_viewer_zooms() {
        let probe_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe.png");
        let bytes = fs::read(&probe_path).expect("probe.png should exist");
        let (img, w, h) = decode_image_bytes(&bytes).expect("probe.png should decode");
        assert!(w > 0 && h > 0);

        let picker = Picker::halfblocks();
        let opts = ImageEncodeOptions::default();
        let inline = encode_inline_sliced(&picker, &img, 40, 8, opts).expect("inline encode");
        assert!(inline.size().width >= 1 && inline.size().height >= 1);

        let thumb = encode_thumbnail(&picker, &img, 24, 10, opts).expect("thumb encode");
        assert!(thumb.size().width <= 24 && thumb.size().height <= 10);

        let fit = encode_viewer(&picker, &img, 60, 20, 0, opts).expect("viewer fit encode");
        assert!(fit.size().width <= 60 && fit.size().height <= 20);

        let zoomed =
            encode_viewer(&picker, &img, 60, 20, 200, opts).expect("viewer zoom 200% encode");
        assert!(zoomed.size().width <= 60 && zoomed.size().height <= 20);
    }

    #[test]
    fn saves_to_downloads_and_deduplicates_existing_filenames() {
        let dir = std::env::temp_dir().join(format!(
            "jtui-dl-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let p1 = save_bytes_to_downloads("../nested/screenshot.png", b"img1", Some(&dir))
            .expect("first save");
        assert_eq!(
            p1.file_name().and_then(|s| s.to_str()),
            Some("screenshot.png")
        );

        let p2 =
            save_bytes_to_downloads("screenshot.png", b"img2", Some(&dir)).expect("second save");
        assert_eq!(
            p2.file_name().and_then(|s| s.to_str()),
            Some("screenshot (1).png")
        );
        assert_eq!(fs::read(&p1).expect("read p1"), b"img1");
        assert_eq!(fs::read(&p2).expect("read p2"), b"img2");

        let _ = fs::remove_dir_all(&dir);
    }
}
