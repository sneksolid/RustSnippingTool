//! Immutable document snapshots and CPU rasterization for background export.
use std::sync::Arc;

use super::{COLORS, Document, DocumentState, Point, segment_distance};
use crate::error::{AppError, Result};
use crate::image::Bitmap;

#[derive(Clone)]
pub struct Snapshot {
    pub bitmap: Arc<Bitmap>,
    pub state: DocumentState,
}

impl From<&Document> for Snapshot {
    fn from(doc: &Document) -> Self {
        Self {
            bitmap: Arc::clone(&doc.bitmap),
            state: doc.state.clone(),
        }
    }
}

impl Snapshot {
    fn unchanged_source(&self) -> Option<&Arc<Bitmap>> {
        (self.state.turns % 4 == 0
            && self.state.strokes.is_empty()
            && self.state.crop
                == crate::image::RectPx::new(0, 0, self.bitmap.width(), self.bitmap.height()))
        .then_some(&self.bitmap)
    }

    /// Share the immutable source when no raster changes are needed.
    pub fn render_shared(&self) -> Result<Arc<Bitmap>> {
        match self.unchanged_source() {
            Some(source) => Ok(Arc::clone(source)),
            None => self.render().map(Arc::new),
        }
    }

    pub fn encode_png(&self) -> Result<Vec<u8>> {
        match self.unchanged_source() {
            Some(source) => crate::io::encode_png(source),
            None => crate::io::encode_png(&self.render()?),
        }
    }

    pub fn render(&self) -> Result<Bitmap> {
        let crop = self.state.crop;
        // Validate the crop before accessing source rows.
        if crop.is_empty()
            || crop.x < 0
            || crop.y < 0
            || crop.right() > i64::from(self.bitmap.width())
            || crop.bottom() > i64::from(self.bitmap.height())
        {
            return Err(AppError::message("export", "crop outside source image"));
        }
        let turns = self.state.turns % 4;
        let (w, h) = (crop.width, crop.height);
        let (out_w, out_h) = if turns % 2 == 0 { (w, h) } else { (h, w) };
        let mut image = Bitmap::new(out_w, out_h)?;
        let destination = |x, y| match turns {
            1 => (h - 1 - y, x),
            2 => (w - 1 - x, h - 1 - y),
            3 => (y, w - 1 - x),
            _ => (x, y),
        };
        for y in 0..h {
            let row = self.bitmap.row(crop.y as u32 + y);
            let start = crop.x as usize * 4;
            let row = &row[start..start + w as usize * 4];
            if turns == 0 {
                image.row_mut(y).copy_from_slice(row);
            } else {
                for (x, pixel) in row.chunks_exact(4).enumerate() {
                    let (dx, dy) = destination(x as u32, y);
                    image.row_mut(dy)[dx as usize * 4..dx as usize * 4 + 4].copy_from_slice(pixel);
                }
            }
        }
        // A bounded strip avoids a second full-image coverage buffer.
        const STRIP_ROWS: usize = 64;
        let mut coverage = Vec::new();
        let count = (crop.width as usize)
            .checked_mul(STRIP_ROWS.min(crop.height as usize))
            .ok_or_else(|| AppError::message("export", "coverage size overflow"))?;
        if !self.state.strokes.is_empty() {
            coverage
                .try_reserve_exact(count)
                .map_err(|e| AppError::message("export", format!("allocation failed: {e}")))?;
            coverage.resize(count, 0u8);
        }
        for band in (0..crop.height as usize).step_by(STRIP_ROWS) {
            let band_end = (band + STRIP_ROWS).min(crop.height as usize);
            for stroke in &self.state.strokes {
                let Some(&first) = stroke.points.first() else {
                    continue;
                };
                let radius = stroke.width / 2.0;
                let (mut min_x, mut min_y) = (crop.width as usize, band_end);
                let (mut max_x, mut max_y) = (0, band);
                for (a, b) in std::iter::once((first, first))
                    .chain(stroke.points.windows(2).map(|p| (p[0], p[1])))
                {
                    let left = ((a.x.min(b.x) - radius - 1.0).floor() as i64 - i64::from(crop.x))
                        .clamp(0, i64::from(crop.width)) as usize;
                    let right = ((a.x.max(b.x) + radius + 1.0).ceil() as i64 - i64::from(crop.x))
                        .clamp(0, i64::from(crop.width)) as usize;
                    let top = (((a.y.min(b.y) - radius - 1.0).floor() as i64 - i64::from(crop.y))
                        .clamp(0, i64::from(crop.height)) as usize)
                        .max(band);
                    let bottom = ((a.y.max(b.y) + radius + 1.0).ceil() as i64 - i64::from(crop.y))
                        .clamp(0, i64::from(crop.height)) as usize;
                    let bottom = bottom.min(band_end);
                    if bottom <= top || right <= left {
                        continue;
                    }
                    min_x = min_x.min(left);
                    min_y = min_y.min(top);
                    max_x = max_x.max(right);
                    max_y = max_y.max(bottom);
                    for y in top..bottom {
                        for x in left..right {
                            let p = Point::new(
                                crop.x as f32 + x as f32 + 0.5,
                                crop.y as f32 + y as f32 + 0.5,
                            );
                            let c = ((radius + 0.5 - segment_distance(p, a, b)).clamp(0.0, 1.0)
                                * 255.0)
                                .round() as u8;
                            let i = (y - band) * crop.width as usize + x;
                            coverage[i] = coverage[i].max(c);
                        }
                    }
                }
                let (r, g, b) = COLORS[stroke.color];
                for y in min_y..max_y {
                    for x in min_x..max_x {
                        let i = (y - band) * crop.width as usize + x;
                        let alpha = u32::from(std::mem::take(&mut coverage[i]))
                            * if stroke.highlighter { 97 } else { 255 }
                            / 255;
                        if alpha == 0 {
                            continue;
                        }
                        let (dx, dy) = destination(x as u32, y as u32);
                        let pixel = &mut image.row_mut(dy)[dx as usize * 4..dx as usize * 4 + 4];
                        for (dst, src) in pixel.iter_mut().zip([b, g, r, 255]) {
                            *dst =
                                ((u32::from(src) * alpha + u32::from(*dst) * (255 - alpha) + 127)
                                    / 255) as u8;
                        }
                    }
                }
            }
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Stroke;
    use crate::image::RectPx;

    #[test]
    fn unchanged_export_shares_source() {
        let doc = Document::new(Bitmap::new(16, 16).unwrap());
        let shared = Snapshot::from(&doc).render_shared().unwrap();
        assert!(Arc::ptr_eq(&doc.bitmap, &shared));
    }

    #[test]
    fn rotated_exports_match_across_strip_boundaries() {
        let mut doc = Document::new(Bitmap::new(73, 139).unwrap());
        doc.state.crop = RectPx::new(3, 2, 67, 134);
        doc.state.strokes.push(Arc::new(Stroke {
            points: vec![Point::new(5.0, 3.0), Point::new(65.0, 135.0)],
            color: 1,
            width: 5.0,
            highlighter: true,
        }));
        let original = Snapshot::from(&doc).render().unwrap();
        for turns in 1..4 {
            doc.state.turns = turns;
            let rotated = Snapshot::from(&doc).render().unwrap();
            for y in 0..original.height() {
                for x in 0..original.width() {
                    let (dx, dy) = match turns {
                        1 => (original.height() - 1 - y, x),
                        2 => (original.width() - 1 - x, original.height() - 1 - y),
                        _ => (y, original.width() - 1 - x),
                    };
                    assert_eq!(
                        &original.row(y)[x as usize * 4..x as usize * 4 + 4],
                        &rotated.row(dy)[dx as usize * 4..dx as usize * 4 + 4]
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "allocates and encodes an 8K image"]
    fn high_resolution_memory_probe() {
        let _com = crate::platform::com::ComGuard::new_sta().unwrap();
        let mut bitmap = Bitmap::new(7680, 4320).unwrap();
        bitmap.force_opaque_alpha();
        let mut doc = Document::new(bitmap);
        doc.state.turns = 1;
        doc.state.strokes.push(Arc::new(Stroke {
            points: vec![Point::new(20.0, 20.0), Point::new(1000.0, 100.0)],
            color: 0,
            width: 8.0,
            highlighter: true,
        }));
        let image = Snapshot::from(&doc).render().unwrap();
        assert_eq!((image.width(), image.height()), (4320, 7680));
        let png = crate::io::encode_png(&image).unwrap();
        eprintln!("8K rotated export: {} PNG bytes", png.len());
    }

    #[test]
    #[ignore]
    fn export_profile_probe() {
        let _com = crate::platform::com::ComGuard::new_sta().unwrap();
        let mut bitmap = Bitmap::new(2560, 1440).unwrap();
        for (i, p) in bitmap.pixels_mut().chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[(i % 251) as u8, (i % 127) as u8, (i % 63) as u8, 255]);
        }
        let mut doc = Document::new(bitmap);
        for n in 0..20 {
            doc.state.strokes.push(Arc::new(Stroke {
                points: vec![
                    Point::new(50.0, n as f32 * 60.0),
                    Point::new(2200.0, n as f32 * 60.0 + 30.0),
                ],
                color: n % COLORS.len(),
                width: 8.0,
                highlighter: n % 2 == 0,
            }));
        }
        let snapshot = Snapshot::from(&doc);
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let image = snapshot.render().unwrap();
            let rendered = start.elapsed();
            let png = crate::io::encode_png(&image).unwrap();
            eprintln!(
                "render {rendered:?}, encode {:?}, {} bytes",
                start.elapsed() - rendered,
                png.len()
            );
        }
    }

    #[test]
    fn export_preserves_source_and_applies_crop_rotation_and_strokes() {
        let mut doc = Document::new(Bitmap::new(4, 3).unwrap());
        doc.state.crop = RectPx::new(1, 0, 2, 3);
        doc.state.turns = 1;
        doc.state.strokes.push(Arc::new(Stroke {
            points: vec![Point::new(1.5, 0.5)],
            color: 0,
            width: 2.0,
            highlighter: false,
        }));
        let result = Snapshot::from(&doc).render().unwrap();
        assert_eq!((result.width(), result.height()), (3, 2));
        assert_eq!(&result.row(0)[8..12], &[68, 68, 239, 255]);
        assert!(doc.bitmap.pixels().iter().all(|&b| b == 0));
    }
}
