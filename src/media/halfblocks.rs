//! Half-block colour-depth quantization, transparent PNG background compositing,
//! and unified inline/fixed image protocol widgets.
//!
//! `ratatui-image`'s half-block renderer always emits 24-bit `Color::Rgb` cells, which
//! 256-colour and ANSI-16 terminals (such as macOS Terminal.app before macOS 26) misinterpret.
//! When the resolved protocol is [`ProtocolType::Halfblocks`] and the terminal is not truecolor,
//! this module pre-quantizes every rendered half-block cell at encode time using the shared
//! [`quantize_color_for_depth`] conversion so scrolling stays fast and zero RGB SGR escapes reach
//! the backend. Native graphics protocols (Kitty, iTerm2, Sixel) and truecolor half-blocks remain
//! untouched.

use image::{DynamicImage, Rgb, RgbImage, Rgba};
use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::Color;
use ratatui::widgets::Widget;
use ratatui_image::Image;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use ratatui_image::sliced::{SignedPosition, SlicedImage, SlicedProtocol};

use crate::ui::theme::{ColorDepth, Theme, quantize_color_for_depth};

/// Colour-depth and theme-background options passed to image protocol encoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageEncodeOptions {
    /// Detected terminal colour depth for half-block quantization.
    pub color_depth: ColorDepth,
    /// Opaque sRGB canvas background used to composite transparent images in half-block mode.
    pub background_rgb: (u8, u8, u8),
}

impl Default for ImageEncodeOptions {
    fn default() -> Self {
        Self::from_theme_and_depth(&Theme::dark(), ColorDepth::Rgb)
    }
}

impl ImageEncodeOptions {
    /// Builds [`ImageEncodeOptions`] from an active [`Theme`] and terminal [`ColorDepth`].
    #[must_use]
    pub const fn from_theme_and_depth(theme: &Theme, color_depth: ColorDepth) -> Self {
        Self {
            color_depth,
            background_rgb: theme.canvas_bg_rgb(),
        }
    }
}

/// Composites an image onto an opaque sRGB background so transparent pixels blend cleanly.
#[must_use]
pub fn composite_over_rgb(image: &DynamicImage, bg: (u8, u8, u8)) -> DynamicImage {
    if !image.color().has_alpha() {
        return image.clone();
    }
    let rgba = image.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    let (br, bg_g, bb) = (u16::from(bg.0), u16::from(bg.1), u16::from(bg.2));
    for (src, dst) in rgba.pixels().zip(out.pixels_mut()) {
        let [r, g, b, a] = src.0;
        let rgb = match a {
            0 => [bg.0, bg.1, bg.2],
            255 => [r, g, b],
            _ => {
                let alpha = u16::from(a);
                let inv = 255 - alpha;
                [
                    ((u16::from(r) * alpha + br * inv + 127) / 255) as u8,
                    ((u16::from(g) * alpha + bg_g * inv + 127) / 255) as u8,
                    ((u16::from(b) * alpha + bb * inv + 127) / 255) as u8,
                ]
            }
        };
        *dst = Rgb(rgb);
    }
    DynamicImage::ImageRgb8(out)
}

/// Returns a cloned [`Picker`] with its resize-padding background set to opaque `bg`.
#[must_use]
pub fn picker_with_background(picker: &Picker, bg: (u8, u8, u8)) -> Picker {
    let mut cloned = picker.clone();
    cloned.set_background_color(Some(Rgba([bg.0, bg.1, bg.2, 255])));
    cloned
}

/// Single pre-quantized half-block cell cached for fast rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HalfblockCell {
    /// Cell glyph (`'▀'`, `'▄'`, or `' '` when upper and lower colours quantize identically).
    pub ch: char,
    /// Quantized foreground colour.
    pub fg: Color,
    /// Quantized background colour.
    pub bg: Color,
}

/// Pre-encoded half-block grid with every cell already mapped to a non-RGB [`ColorDepth`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantizedHalfblocks {
    size: Size,
    cells: Vec<HalfblockCell>,
}

impl QuantizedHalfblocks {
    /// Rasterizes a half-block [`Protocol`] into a scratch buffer and quantizes every cell for `depth`.
    #[must_use]
    pub fn from_protocol(proto: &Protocol, depth: ColorDepth) -> Self {
        let size = proto.size();
        if size.width == 0 || size.height == 0 {
            return Self {
                size,
                cells: Vec::new(),
            };
        }
        let area = Rect::new(0, 0, size.width, size.height);
        let mut buf = Buffer::empty(area);
        Image::new(proto)
            .allow_clipping(true)
            .render(area, &mut buf);

        let cells = buf
            .content
            .into_iter()
            .map(|cell| {
                let fg = quantize_color_for_depth(cell.fg, depth);
                let bg = quantize_color_for_depth(cell.bg, depth);
                let mut ch = cell.symbol().chars().next().unwrap_or(' ');
                if fg == bg && matches!(ch, '▀' | '▄') {
                    ch = ' ';
                }
                HalfblockCell { ch, fg, bg }
            })
            .collect();

        Self { size, cells }
    }

    /// Returns the grid dimensions in terminal cells.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// Returns the row-major slice of pre-quantized half-block cells.
    #[must_use]
    pub fn cells(&self) -> &[HalfblockCell] {
        &self.cells
    }

    /// Renders the quantized half-block grid into `area` of `buf`, clipping any overflow.
    pub fn render_fixed(&self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 || self.size.width == 0 || self.size.height == 0 {
            return;
        }
        let cols = self.size.width.min(area.width);
        let rows = self.size.height.min(area.height);
        let stride = usize::from(self.size.width);
        for y in 0..rows {
            let row_start = usize::from(y) * stride;
            for x in 0..cols {
                if let Some(hb) = self.cells.get(row_start + usize::from(x))
                    && let Some(cell) = buf.cell_mut((area.x + x, area.y + y))
                {
                    cell.set_char(hb.ch).set_fg(hb.fg).set_bg(hb.bg);
                }
            }
        }
    }

    /// Renders a vertically/horizontally clipped slice of the quantized grid at `position` inside `area`.
    pub fn render_sliced(&self, area: Rect, buf: &mut Buffer, position: SignedPosition) {
        if area.width == 0 || area.height == 0 || self.size.width == 0 || self.size.height == 0 {
            return;
        }
        let top = i32::from(position.y);
        let bottom = top + i32::from(self.size.height);
        let area_bottom = i32::from(area.height);
        if top >= area_bottom || bottom <= 0 {
            return;
        }

        let skip_rows = (-top).max(0) as u16;
        let drop_rows = (bottom - area_bottom).max(0) as u16;
        let visible_rows = self.size.height.saturating_sub(skip_rows + drop_rows);
        if visible_rows == 0 {
            return;
        }

        let left = i32::from(position.x);
        let right = left + i32::from(self.size.width);
        let area_right = i32::from(area.width);
        if left >= area_right || right <= 0 {
            return;
        }

        let skip_cols = (-left).max(0) as u16;
        let dst_x0 = area.x + left.max(0) as u16;
        let dst_y0 = area.y + top.max(0) as u16;
        let max_cols = self
            .size
            .width
            .saturating_sub(skip_cols)
            .min(area.width.saturating_sub(left.max(0) as u16));

        let stride = usize::from(self.size.width);
        for row_off in 0..visible_rows {
            let src_row = usize::from(skip_rows + row_off);
            let dst_y = dst_y0 + row_off;
            for col_off in 0..max_cols {
                let src_col = usize::from(skip_cols + col_off);
                if let Some(hb) = self.cells.get(src_row * stride + src_col)
                    && let Some(cell) = buf.cell_mut((dst_x0 + col_off, dst_y))
                {
                    cell.set_char(hb.ch).set_fg(hb.fg).set_bg(hb.bg);
                }
            }
        }
    }
}

/// Encoded scrollable inline image ready for pure rendering in Overview or Comments.
pub enum InlineImageProtocol {
    /// Native `ratatui-image` sliced protocol (Kitty, iTerm2, Sixel, or truecolor half-blocks).
    Native(SlicedProtocol),
    /// Pre-quantized half-block cell grid for 256-colour and ANSI-16 terminals.
    Quantized(QuantizedHalfblocks),
}

impl InlineImageProtocol {
    /// Returns the encoded image dimensions in terminal cells.
    #[must_use]
    pub fn size(&self) -> Size {
        match self {
            Self::Native(sliced) => sliced.size(),
            Self::Quantized(grid) => grid.size(),
        }
    }

    /// Returns `true` when this protocol uses pre-quantized non-RGB half-blocks.
    #[must_use]
    pub const fn is_quantized(&self) -> bool {
        matches!(self, Self::Quantized(_))
    }

    /// Builds a pure ratatui [`Widget`] rendering this inline image at `position`.
    #[must_use]
    pub fn widget(&self, position: SignedPosition) -> InlineImageWidget<'_> {
        InlineImageWidget {
            protocol: self,
            position,
        }
    }
}

/// Pure ratatui [`Widget`] for rendering an [`InlineImageProtocol`] with vertical scroll clipping.
pub struct InlineImageWidget<'a> {
    protocol: &'a InlineImageProtocol,
    position: SignedPosition,
}

impl Widget for InlineImageWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        match self.protocol {
            InlineImageProtocol::Native(sliced) => {
                SlicedImage::new(sliced, self.position).render(area, buf);
            }
            InlineImageProtocol::Quantized(grid) => {
                grid.render_sliced(area, buf, self.position);
            }
        }
    }
}

/// Encoded fixed-size image ready for pure rendering in thumbnails or the full-screen viewer.
pub enum FixedImageProtocol {
    /// Native `ratatui-image` fixed protocol (Kitty, iTerm2, Sixel, or truecolor half-blocks).
    Native(Protocol),
    /// Pre-quantized half-block cell grid for 256-colour and ANSI-16 terminals.
    Quantized(QuantizedHalfblocks),
}

impl FixedImageProtocol {
    /// Returns the encoded image dimensions in terminal cells.
    #[must_use]
    pub fn size(&self) -> Size {
        match self {
            Self::Native(proto) => proto.size(),
            Self::Quantized(grid) => grid.size(),
        }
    }

    /// Returns `true` when this protocol uses pre-quantized non-RGB half-blocks.
    #[must_use]
    pub const fn is_quantized(&self) -> bool {
        matches!(self, Self::Quantized(_))
    }

    /// Builds a pure ratatui [`Widget`] rendering this fixed image with clipping enabled.
    #[must_use]
    pub fn widget(&self) -> FixedImageWidget<'_> {
        FixedImageWidget { protocol: self }
    }
}

/// Pure ratatui [`Widget`] for rendering a [`FixedImageProtocol`] into a target rect.
pub struct FixedImageWidget<'a> {
    protocol: &'a FixedImageProtocol,
}

impl Widget for FixedImageWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        match self.protocol {
            FixedImageProtocol::Native(proto) => {
                Image::new(proto).allow_clipping(true).render(area, buf);
            }
            FixedImageProtocol::Quantized(grid) => {
                grid.render_fixed(area, buf);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, RgbaImage};
    use ratatui_image::Resize;

    use super::*;

    #[test]
    fn composite_over_rgb_blends_transparent_semi_transparent_and_opaque_pixels() {
        let mut rgba = RgbaImage::new(3, 1);
        rgba.put_pixel(0, 0, Rgba([255, 0, 255, 0])); // fully transparent -> bg
        rgba.put_pixel(1, 0, Rgba([255, 0, 0, 128])); // ~50% red over bg
        rgba.put_pixel(2, 0, Rgba([10, 200, 30, 255])); // opaque -> unchanged

        let dark_bg = (0x1a, 0x1b, 0x26);
        let dark_comp = composite_over_rgb(&DynamicImage::ImageRgba8(rgba.clone()), dark_bg);
        let dark_rgb = dark_comp.to_rgb8();
        assert_eq!(dark_rgb.get_pixel(0, 0).0, [0x1a, 0x1b, 0x26]);
        assert_eq!(dark_rgb.get_pixel(2, 0).0, [10, 200, 30]);
        // Semi-transparent red over dark bg -> mid-red with low green/blue.
        let semi_dark = dark_rgb.get_pixel(1, 0).0;
        assert!((138..=144).contains(&semi_dark[0]), "got {semi_dark:?}");
        assert!(semi_dark[1] < 20 && semi_dark[2] < 25, "got {semi_dark:?}");

        let light_bg = (255, 255, 255);
        let light_comp = composite_over_rgb(&DynamicImage::ImageRgba8(rgba), light_bg);
        let light_rgb = light_comp.to_rgb8();
        assert_eq!(light_rgb.get_pixel(0, 0).0, [255, 255, 255]);
        let semi_light = light_rgb.get_pixel(1, 0).0;
        assert_eq!(semi_light[0], 255);
        assert!((125..=129).contains(&semi_light[1]), "got {semi_light:?}");
        assert!((125..=129).contains(&semi_light[2]), "got {semi_light:?}");
    }

    #[test]
    fn quantized_halfblocks_sliced_render_clips_top_and_bottom_cleanly() {
        // Vertical 2-band image: top red, bottom blue.
        let mut img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::new(32, 64);
        for y in 0..64 {
            let px = if y < 32 {
                Rgb([255, 0, 0])
            } else {
                Rgb([0, 0, 255])
            };
            for x in 0..32 {
                img.put_pixel(x, y, px);
            }
        }
        let picker = Picker::halfblocks();
        let proto = picker
            .new_protocol(
                DynamicImage::ImageRgb8(img),
                Size::new(8, 4),
                Resize::Fit(None),
            )
            .expect("halfblocks protocol");
        let grid = QuantizedHalfblocks::from_protocol(&proto, ColorDepth::Indexed256);
        assert_eq!(grid.size().height, 4);

        // Render shifted up by 2 rows into a 2-row viewport -> only bottom (blue) rows appear.
        let area = Rect::new(0, 0, grid.size().width, 2);
        let mut buf = Buffer::empty(area);
        grid.render_sliced(area, &mut buf, SignedPosition::from((0, -2)));
        for cell in &buf.content {
            assert_eq!(cell.bg, Color::Indexed(21));
            assert!(!matches!(cell.fg, Color::Rgb(_, _, _)));
            assert!(!matches!(cell.bg, Color::Rgb(_, _, _)));
        }
    }
}
