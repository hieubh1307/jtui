//! Clipboard image extraction, temporary PNG encoding, and cleanup helpers for composer paste (`Ctrl+V`).
//!
//! When the OS clipboard holds raster image data (`arboard::Clipboard::get_image`), it is encoded
//! as a PNG inside a private per-paste temporary directory so `JiraBackend::upload` sends a clean
//! `pasted-YYYYMMDD-HHMMSS.png` filename. Temporary files are removed once upload finishes.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use image::{DynamicImage, ImageFormat, RgbaImage};

use crate::media::MediaError;

/// Clipboard contents extracted when the user presses `Ctrl+V` inside the composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPayload {
    /// Clipboard held an image that has been encoded to a temporary PNG file ready for upload.
    Image {
        /// Path to the temporary PNG file on disk (deleted after upload finishes).
        temp_path: PathBuf,
        /// Clean filename sent to Jira (e.g. `pasted-20261217-120758.png`).
        filename: String,
        /// Image width in pixels.
        width: u32,
        /// Image height in pixels.
        height: u32,
        /// Size of the encoded PNG file in bytes.
        byte_len: u64,
    },
    /// Clipboard held plain text (fallback when no image is present).
    Text(String),
}

/// Reads the OS clipboard via `arboard`, preferring an image (saved as a temp PNG) and falling
/// back to plain text.
pub fn read_clipboard_for_composer(seq: u64) -> Result<ClipboardPayload, String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|err| format!("clipboard unavailable: {err}"))?;

    if let Ok(img) = clipboard.get_image() {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let filename = format_pasted_image_filename(now_unix, (seq > 1).then_some(seq));
        let (temp_path, byte_len) =
            save_rgba_as_temp_png(img.width, img.height, &img.bytes, &filename, None)
                .map_err(|err| format!("failed to encode clipboard image as PNG: {err}"))?;
        return Ok(ClipboardPayload::Image {
            temp_path,
            filename,
            width: img.width as u32,
            height: img.height as u32,
            byte_len,
        });
    }

    if let Ok(text) = clipboard.get_text()
        && !text.is_empty()
    {
        return Ok(ClipboardPayload::Text(text.replace("\r\n", "\n")));
    }

    Err("Clipboard has no image or text to paste.".to_string())
}

/// Encodes raw RGBA8 pixel bytes into a temporary PNG file named `filename` under a unique
/// per-paste directory, returning `(path, byte_len)`.
pub fn save_rgba_as_temp_png(
    width: usize,
    height: usize,
    rgba_bytes: &[u8],
    filename: &str,
    temp_root: Option<&Path>,
) -> Result<(PathBuf, u64), MediaError> {
    let w = u32::try_from(width)
        .map_err(|_| MediaError::InvalidAttachment("clipboard image width overflow".to_string()))?;
    let h = u32::try_from(height).map_err(|_| {
        MediaError::InvalidAttachment("clipboard image height overflow".to_string())
    })?;
    if w == 0 || h == 0 {
        return Err(MediaError::InvalidAttachment(
            "clipboard image has zero dimensions".to_string(),
        ));
    }

    let expected_len = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            MediaError::InvalidAttachment("clipboard image byte size overflow".to_string())
        })?;
    if rgba_bytes.len() != expected_len {
        return Err(MediaError::InvalidAttachment(format!(
            "clipboard RGBA buffer length {} does not match {}x{}x4 ({expected_len})",
            rgba_bytes.len(),
            width,
            height
        )));
    }

    let rgba = RgbaImage::from_raw(w, h, rgba_bytes.to_vec()).ok_or_else(|| {
        MediaError::InvalidAttachment("failed to construct RGBA image from clipboard".to_string())
    })?;

    let root = temp_root
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let paste_dir = root.join(format!("jtui-paste-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&paste_dir)?;

    let safe_name = sanitize_paste_filename(filename);
    let dest = paste_dir.join(safe_name);
    let file = File::create(&dest)?;
    let mut writer = BufWriter::new(file);
    DynamicImage::ImageRgba8(rgba).write_to(&mut writer, ImageFormat::Png)?;
    drop(writer);

    let byte_len = fs::metadata(&dest)?.len();
    Ok((dest, byte_len))
}

/// Removes a temporary pasted PNG file and its enclosing `jtui-paste-*` directory if empty.
pub fn cleanup_temp_paste_file(path: &Path) {
    let _ = fs::remove_file(path);
    if let Some(parent) = path.parent()
        && parent
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.starts_with("jtui-paste-"))
    {
        let _ = fs::remove_dir(parent);
    }
}

/// Formats a deterministic UTC filename for a pasted clipboard PNG (e.g. `pasted-20261217-120758.png`).
#[must_use]
pub fn format_pasted_image_filename(unix_secs: i64, suffix: Option<u64>) -> String {
    let clamped = unix_secs.max(0);
    let days = clamped / 86_400;
    let secs_of_day = clamped % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    match suffix {
        Some(n) => {
            format!("pasted-{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}-{n}.png")
        }
        None => format!("pasted-{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}.png"),
    }
}

/// Formats the Markdown image reference inserted into the composer for an uploaded image attachment.
#[must_use]
pub fn format_pasted_image_markdown(filename: &str) -> String {
    format!("![{filename}]({filename})")
}

/// Howard Hinnant's civil-from-days algorithm converting days since 1970-01-01 to `(year, month, day)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

fn sanitize_paste_filename(raw: &str) -> String {
    let base = raw
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("pasted.png");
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
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "pasted.png".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_pasted_image_filename_deterministically() {
        // 2026-12-17T05:07:58Z == 1797484078
        let name = format_pasted_image_filename(1_797_484_078, None);
        assert_eq!(name, "pasted-20261217-050758.png");

        let suffixed = format_pasted_image_filename(1_797_484_078, Some(3));
        assert_eq!(suffixed, "pasted-20261217-050758-3.png");
    }

    #[test]
    fn encodes_rgba_bytes_to_valid_png_and_cleans_up() {
        let root = std::env::temp_dir().join(format!(
            "jtui-clip-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let rgba = vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 255, 255, // white
        ];

        let (path, byte_len) =
            save_rgba_as_temp_png(2, 2, &rgba, "pasted-20261217-050758.png", Some(&root))
                .expect("PNG encode should succeed");
        assert!(path.exists());
        assert_eq!(
            path.file_name().and_then(|s| s.to_str()),
            Some("pasted-20261217-050758.png")
        );
        assert!(byte_len > 0);

        let bytes = fs::read(&path).expect("read png");
        let decoded = image::load_from_memory(&bytes).expect("valid PNG");
        assert_eq!(decoded.width(), 2);
        assert_eq!(decoded.height(), 2);

        let parent = path.parent().expect("paste dir").to_path_buf();
        cleanup_temp_paste_file(&path);
        assert!(!path.exists());
        assert!(!parent.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_mismatched_rgba_buffer_size() {
        let err = save_rgba_as_temp_png(4, 4, &[0_u8; 10], "bad.png", None).unwrap_err();
        assert!(matches!(err, MediaError::InvalidAttachment(_)));
    }
}
