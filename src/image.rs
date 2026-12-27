//! Canonical BGRA8 premultiplied sRGB bitmap representation.

use crate::error::{AppError, Result};

/// Bytes per pixel for canonical 32-bit BGRA8 images.
pub const BYTES_PER_PIXEL: usize = 4;

/// Canonical pixel format used across capture, rendering, and editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Top-down 32-bit BGRA (`[B, G, R, A]`), premultiplied alpha, sRGB color space.
    Bgra8PremultipliedSrgb,
}

/// Physical-pixel point supporting negative multi-monitor virtual-desktop origins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointPx {
    pub x: i32,
    pub y: i32,
}

impl PointPx {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// Physical-pixel rectangle supporting negative multi-monitor virtual-desktop origins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl RectPx {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    pub const fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// Owned, top-down 32-bit BGRA8 premultiplied sRGB image buffer.
#[derive(Debug)]
pub struct Bitmap {
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
    pixels: Vec<u8>,
}

impl Bitmap {
    pub(crate) fn validate_dimensions(width: u32, height: u32) -> Result<()> {
        checked_layout(width, height).map(|_| ())
    }

    /// Safely allocates a zero-initialized top-down BGRA8 bitmap.
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let (stride, total_bytes) = checked_layout(width, height)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(total_bytes)
            .map_err(|e| AppError::message("Bitmap::new", format!("allocation failed: {e}")))?;
        pixels.resize(total_bytes, 0);

        Ok(Self {
            width,
            height,
            stride,
            format: PixelFormat::Bgra8PremultipliedSrgb,
            pixels,
        })
    }

    /// Constructs a canonical bitmap by copying top-down rows, honoring `src_stride`.
    pub fn from_raw_rows(width: u32, height: u32, src_stride: usize, src: &[u8]) -> Result<Self> {
        let (dst_stride, _) = checked_layout(width, height)?;
        if src_stride < dst_stride {
            return Err(AppError::message(
                "Bitmap::from_raw_rows",
                format!("source stride {src_stride} is smaller than row width {dst_stride}"),
            ));
        }

        let last_row_offset = (height as usize - 1)
            .checked_mul(src_stride)
            .and_then(|o| o.checked_add(dst_stride))
            .ok_or_else(|| {
                AppError::message("Bitmap::from_raw_rows", "source buffer size overflow")
            })?;
        if src.len() < last_row_offset {
            return Err(AppError::message(
                "Bitmap::from_raw_rows",
                format!(
                    "source buffer too small: got {} bytes, need at least {last_row_offset}",
                    src.len()
                ),
            ));
        }

        let mut bitmap = Self::new(width, height)?;
        for y in 0..height as usize {
            let src_start = y * src_stride;
            let src_row = &src[src_start..src_start + dst_stride];
            let dst_row = bitmap.row_mut(y as u32);
            dst_row.copy_from_slice(src_row);
        }

        Ok(bitmap)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn stride(&self) -> usize {
        self.stride
    }

    pub fn format(&self) -> PixelFormat {
        self.format
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    /// Resample a display-only preview in premultiplied space. The source
    /// remains unchanged and is always used for selection and export.
    pub(crate) fn preview(&self, width: u32, height: u32) -> Result<Self> {
        let mut out = Self::new(width, height)?;
        for y in 0..height {
            let sy = ((y as f64 + 0.5) * self.height as f64 / height as f64 - 0.5)
                .clamp(0.0, (self.height - 1) as f64);
            let y0 = sy.floor() as u32;
            let y1 = (y0 + 1).min(self.height - 1);
            let fy = sy - y0 as f64;
            let a = self.row(y0);
            let b = self.row(y1);
            for (x, pixel) in out.row_mut(y).chunks_exact_mut(4).enumerate() {
                let sx = ((x as f64 + 0.5) * self.width as f64 / width as f64 - 0.5)
                    .clamp(0.0, (self.width - 1) as f64);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(self.width as usize - 1);
                let fx = sx - x0 as f64;
                for c in 0..4 {
                    let top = a[x0 * 4 + c] as f64 * (1.0 - fx) + a[x1 * 4 + c] as f64 * fx;
                    let bottom = b[x0 * 4 + c] as f64 * (1.0 - fx) + b[x1 * 4 + c] as f64 * fx;
                    pixel[c] = (top * (1.0 - fy) + bottom * fy).round() as u8;
                }
            }
        }
        Ok(out)
    }

    /// Validates internal dimension, stride, and buffer-length invariants.
    pub fn validate(&self) -> Result<()> {
        let (min_stride, _) = checked_layout(self.width, self.height)?;
        if self.stride < min_stride {
            return Err(AppError::message(
                "Bitmap::validate",
                format!(
                    "stride {} is smaller than required {}",
                    self.stride, min_stride
                ),
            ));
        }
        let required = self
            .stride
            .checked_mul(self.height as usize)
            .ok_or_else(|| AppError::message("Bitmap::validate", "stride * height overflow"))?;
        if self.pixels.len() < required {
            return Err(AppError::message(
                "Bitmap::validate",
                format!(
                    "pixel buffer too small: got {}, need {required}",
                    self.pixels.len()
                ),
            ));
        }
        Ok(())
    }

    /// Returns a slice of the visible pixels in row `y` (length `width * 4`).
    pub fn row(&self, y: u32) -> &[u8] {
        assert!(y < self.height, "row index {y} out of bounds");
        let start = y as usize * self.stride;
        let len = self.width as usize * BYTES_PER_PIXEL;
        &self.pixels[start..start + len]
    }

    /// Returns a mutable slice of the visible pixels in row `y` (length `width * 4`).
    pub fn row_mut(&mut self, y: u32) -> &mut [u8] {
        assert!(y < self.height, "row index {y} out of bounds");
        let start = y as usize * self.stride;
        let len = self.width as usize * BYTES_PER_PIXEL;
        &mut self.pixels[start..start + len]
    }

    /// Sets the alpha byte of every pixel to `0xFF`.
    ///
    /// GDI `BitBlt` into a 32bpp DIB does not preserve meaningful alpha values; forcing opaque
    /// alpha ensures downstream premultiplied BGRA8 consumers interpret pixels accurately.
    pub fn force_opaque_alpha(&mut self) {
        let row_bytes = self.width as usize * BYTES_PER_PIXEL;
        for y in 0..self.height as usize {
            let start = y * self.stride;
            let row = &mut self.pixels[start..start + row_bytes];
            for px in row.chunks_exact_mut(BYTES_PER_PIXEL) {
                px[3] = 0xFF;
            }
        }
    }

    /// Returns `true` if every visible pixel has alpha `0xFF`.
    pub fn is_fully_opaque(&self) -> bool {
        let row_bytes = self.width as usize * BYTES_PER_PIXEL;
        for y in 0..self.height as usize {
            let start = y * self.stride;
            let row = &self.pixels[start..start + row_bytes];
            if row.chunks_exact(BYTES_PER_PIXEL).any(|px| px[3] != 0xFF) {
                return false;
            }
        }
        true
    }

    /// Crops a sub-rectangle expressed in bitmap-local pixel coordinates.
    pub fn crop(&self, rect: RectPx) -> Result<Self> {
        if rect.is_empty() {
            return Err(AppError::message(
                "Bitmap::crop",
                "crop rectangle must be non-empty",
            ));
        }
        if rect.x < 0
            || rect.y < 0
            || rect.right() > self.width as i64
            || rect.bottom() > self.height as i64
        {
            return Err(AppError::message(
                "Bitmap::crop",
                format!(
                    "crop rectangle ({}, {}, {}x{}) exceeds bitmap bounds {}x{}",
                    rect.x, rect.y, rect.width, rect.height, self.width, self.height
                ),
            ));
        }

        let mut out = Self::new(rect.width, rect.height)?;
        let src_x_byte = rect.x as usize * BYTES_PER_PIXEL;
        let copy_bytes = rect.width as usize * BYTES_PER_PIXEL;

        for y in 0..rect.height {
            let src_row = self.row(rect.y as u32 + y);
            out.row_mut(y)
                .copy_from_slice(&src_row[src_x_byte..src_x_byte + copy_bytes]);
        }

        Ok(out)
    }

    /// Crops the tight bounding box of a freeform polygon (in bitmap-local coordinates) and masks
    /// outside pixels to transparent premultiplied BGRA8 (`[0, 0, 0, 0]`).
    pub fn crop_polygon_mask(&self, points: &[PointPx]) -> Result<(Self, RectPx)> {
        if points.len() < 3 {
            return Err(AppError::message(
                "Bitmap::crop_polygon_mask",
                "freeform polygon requires at least 3 vertices",
            ));
        }

        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        for pt in points {
            min_x = min_x.min(pt.x);
            min_y = min_y.min(pt.y);
            max_x = max_x.max(pt.x);
            max_y = max_y.max(pt.y);
        }

        let left = min_x.clamp(0, self.width as i32);
        let top = min_y.clamp(0, self.height as i32);
        let right = max_x.saturating_add(1).clamp(0, self.width as i32);
        let bottom = max_y.saturating_add(1).clamp(0, self.height as i32);
        if right <= left || bottom <= top {
            return Err(AppError::message(
                "Bitmap::crop_polygon_mask",
                "freeform polygon lies outside bitmap bounds",
            ));
        }

        let bounds = RectPx::new(left, top, (right - left) as u32, (bottom - top) as u32);
        let mut out = Self::new(bounds.width, bounds.height)?;
        let mut intersections: Vec<f64> = Vec::with_capacity(points.len());

        for local_y in 0..bounds.height {
            let py = bounds.y as f64 + local_y as f64 + 0.5;
            intersections.clear();

            let mut j = points.len() - 1;
            for i in 0..points.len() {
                let y0 = points[i].y as f64;
                let y1 = points[j].y as f64;
                if (y0 > py) != (y1 > py) {
                    let x0 = points[i].x as f64;
                    let x1 = points[j].x as f64;
                    let t = (py - y0) / (y1 - y0);
                    intersections.push(x0 + t * (x1 - x0));
                }
                j = i;
            }
            intersections.sort_unstable_by(f64::total_cmp);

            let src_row = self.row((bounds.y as u32) + local_y);
            let dst_row = out.row_mut(local_y);
            let mut k = 0;
            while k + 1 < intersections.len() {
                let span_start = (intersections[k] - bounds.x as f64 - 0.5).ceil() as isize;
                let span_end = (intersections[k + 1] - bounds.x as f64 - 0.5).floor() as isize;
                let start = span_start.max(0) as usize;
                let end = (span_end + 1).min(bounds.width as isize).max(0) as usize;
                if end > start {
                    let src_offset = (bounds.x as usize + start) * BYTES_PER_PIXEL;
                    let dst_offset = start * BYTES_PER_PIXEL;
                    let copy_bytes = (end - start) * BYTES_PER_PIXEL;
                    dst_row[dst_offset..dst_offset + copy_bytes]
                        .copy_from_slice(&src_row[src_offset..src_offset + copy_bytes]);
                }
                k += 2;
            }
        }

        Ok((out, bounds))
    }
}

fn checked_layout(width: u32, height: u32) -> Result<(usize, usize)> {
    if width == 0 || height == 0 {
        return Err(AppError::message(
            "Bitmap",
            format!("dimensions must be non-zero (got {width}x{height})"),
        ));
    }
    if width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err(AppError::message(
            "Bitmap",
            "dimensions exceed signed pixel coordinates",
        ));
    }
    let stride = (width as usize)
        .checked_mul(BYTES_PER_PIXEL)
        .ok_or_else(|| AppError::message("Bitmap", "row stride overflow"))?;
    let total = stride
        .checked_mul(height as usize)
        .ok_or_else(|| AppError::message("Bitmap", "pixel buffer size overflow"))?;
    // Bound individual allocations before touching memory. This also keeps
    // strides and row offsets representable by the Windows imaging APIs.
    if total > 2 * 1024 * 1024 * 1024 {
        return Err(AppError::message(
            "Bitmap",
            "image exceeds the 2 GiB allocation limit",
        ));
    }
    Ok((stride, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_keeps_source_and_interpolates_premultiplied_pixels() {
        let mut bitmap = Bitmap::new(2, 1).unwrap();
        bitmap
            .row_mut(0)
            .copy_from_slice(&[0, 0, 0, 0, 100, 50, 20, 200]);
        let preview = bitmap.preview(1, 1).unwrap();
        assert_eq!(preview.row(0), &[50, 25, 10, 100]);
        assert_eq!(bitmap.row(0), &[0, 0, 0, 0, 100, 50, 20, 200]);
        assert!(checked_layout(32_768, 32_768).is_err());
        assert!(checked_layout(u32::MAX, 1).is_err());
    }

    #[test]
    fn allocates_and_validates_canonical_bgra8() {
        let mut bmp = Bitmap::new(16, 8).expect("valid bitmap");
        assert_eq!(bmp.width(), 16);
        assert_eq!(bmp.height(), 8);
        assert_eq!(bmp.stride(), 64);
        assert_eq!(bmp.format(), PixelFormat::Bgra8PremultipliedSrgb);
        assert_eq!(bmp.pixels().len(), 512);
        assert!(!bmp.is_fully_opaque());

        bmp.force_opaque_alpha();
        assert!(bmp.is_fully_opaque());
        bmp.validate().expect("layout remains valid");
    }

    #[test]
    fn rejects_zero_and_overflowing_dimensions() {
        assert!(Bitmap::new(0, 10).is_err());
        assert!(Bitmap::new(10, 0).is_err());
        assert!(Bitmap::new(u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn copies_raw_rows_honoring_padded_stride() {
        // 2x2 image with source stride 12 (8 bytes pixels + 4 bytes padding per row).
        let src: Vec<u8> = vec![
            10, 20, 30, 255, 40, 50, 60, 255, 0xAA, 0xAA, 0xAA, 0xAA, // row 0
            70, 80, 90, 255, 100, 110, 120, 255, 0xBB, 0xBB, 0xBB, 0xBB, // row 1
        ];
        let bmp = Bitmap::from_raw_rows(2, 2, 12, &src).expect("valid copy");
        assert_eq!(bmp.stride(), 8);
        assert_eq!(bmp.row(0), &[10, 20, 30, 255, 40, 50, 60, 255]);
        assert_eq!(bmp.row(1), &[70, 80, 90, 255, 100, 110, 120, 255]);

        assert!(Bitmap::from_raw_rows(2, 2, 4, &src).is_err());
        assert!(Bitmap::from_raw_rows(2, 2, 12, &src[..10]).is_err());
    }

    #[test]
    fn crops_valid_subrect_and_rejects_out_of_bounds() {
        let mut bmp = Bitmap::new(4, 4).expect("bitmap");
        for y in 0..4u32 {
            let row = bmp.row_mut(y);
            for x in 0..4u32 {
                let idx = x as usize * 4;
                row[idx] = x as u8;
                row[idx + 1] = y as u8;
                row[idx + 2] = 99;
                row[idx + 3] = 255;
            }
        }

        let cropped = bmp.crop(RectPx::new(1, 2, 2, 2)).expect("crop");
        assert_eq!(cropped.width(), 2);
        assert_eq!(cropped.height(), 2);
        assert_eq!(cropped.row(0), &[1, 2, 99, 255, 2, 2, 99, 255]);
        assert_eq!(cropped.row(1), &[1, 3, 99, 255, 2, 3, 99, 255]);

        assert!(bmp.crop(RectPx::new(-1, 0, 2, 2)).is_err());
        assert!(bmp.crop(RectPx::new(3, 0, 2, 2)).is_err());
        assert!(bmp.crop(RectPx::new(0, 0, 0, 2)).is_err());
    }

    #[test]
    fn masks_freeform_polygon_with_transparent_background() {
        let mut bmp = Bitmap::new(10, 10).expect("bitmap");
        for y in 0..10u32 {
            for px in bmp.row_mut(y).chunks_exact_mut(4) {
                px.copy_from_slice(&[10, 20, 30, 255]);
            }
        }
        // Triangle covering lower-right half of [2..8, 2..8].
        let poly = [PointPx::new(2, 2), PointPx::new(8, 2), PointPx::new(8, 8)];
        let (masked, bounds) = bmp.crop_polygon_mask(&poly).expect("masked crop");
        assert_eq!(bounds, RectPx::new(2, 2, 7, 7));
        // Upper-right interior pixel must retain original color & alpha.
        let top_right = &masked.row(1)[(5 * 4)..(6 * 4)];
        assert_eq!(top_right, &[10, 20, 30, 255]);
        // Lower-left exterior pixel must be transparent zero.
        let bottom_left = &masked.row(5)[0..4];
        assert_eq!(bottom_left, &[0, 0, 0, 0]);
        assert!(bmp.crop_polygon_mask(&poly[..2]).is_err());
    }
}
