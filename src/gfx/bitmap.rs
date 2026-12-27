//! Device-dependent screenshot tiles. Pixel coordinates remain in source space.
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_INTERPOLATION_MODE, ID2D1Bitmap1, ID2D1DeviceContext,
};

use crate::error::{AppError, Result};
use crate::gfx::d2d::RenderContext;
use crate::image::{Bitmap, RectPx};
use crate::platform::dpi::SizePx;

const TILE_EDGE: u32 = 4096;

struct Tile {
    bounds: RectPx,
    upload_bounds: RectPx,
    bitmap: ID2D1Bitmap1,
}

pub struct GpuBitmap {
    tiles: Vec<Tile>,
    logical_size: SizePx,
    uploaded_size: SizePx,
}

impl GpuBitmap {
    pub(super) fn upload(ctx: &RenderContext, source: &Bitmap, limit: u32) -> Result<Self> {
        source.validate()?;
        let limit = limit.min(TILE_EDGE);
        if limit == 0 {
            return Err(AppError::message("GPU bitmap", "zero texture limit"));
        }
        // One overlapping pixel permits linear filtering across tile boundaries.
        let gutter = u32::from(limit >= 3);
        let edge = limit - 2 * gutter;
        let mut tiles = Vec::new();
        for y in (0..source.height()).step_by(edge as usize) {
            for x in (0..source.width()).step_by(edge as usize) {
                let bounds = RectPx::new(
                    x as i32,
                    y as i32,
                    edge.min(source.width() - x),
                    edge.min(source.height() - y),
                );
                let left = x.saturating_sub(gutter);
                let top = y.saturating_sub(gutter);
                let right = (x + bounds.width)
                    .saturating_add(gutter)
                    .min(source.width());
                let bottom = (y + bounds.height)
                    .saturating_add(gutter)
                    .min(source.height());
                let upload_bounds =
                    RectPx::new(left as i32, top as i32, right - left, bottom - top);
                let bitmap = ctx.create_bitmap_tile(source, upload_bounds)?;
                tiles
                    .try_reserve(1)
                    .map_err(|e| AppError::message("GPU tiles", e.to_string()))?;
                tiles.push(Tile {
                    bounds,
                    upload_bounds,
                    bitmap,
                });
            }
        }
        let size = SizePx::new(source.width(), source.height());
        Ok(Self {
            tiles,
            logical_size: size,
            uploaded_size: size,
        })
    }

    pub(super) fn set_logical_size(&mut self, size: SizePx) {
        self.logical_size = size;
    }

    /// Draw only the requested source region. Tile-local source rectangles map to
    /// original image coordinates, so the editor's transform applies unchanged.
    pub(super) fn draw(
        &self,
        context: &ID2D1DeviceContext,
        crop: Option<RectPx>,
        interpolation: D2D1_INTERPOLATION_MODE,
    ) {
        for tile in &self.tiles {
            let b = tile.bounds;
            let (left, top, right, bottom) = match crop {
                Some(c) => (
                    i64::from(b.x).max(i64::from(c.x)),
                    i64::from(b.y).max(i64::from(c.y)),
                    b.right().min(c.right()),
                    b.bottom().min(c.bottom()),
                ),
                None => (i64::from(b.x), i64::from(b.y), b.right(), b.bottom()),
            };
            if right <= left || bottom <= top {
                continue;
            }
            let sx = self.logical_size.width as f32 / self.uploaded_size.width as f32;
            let sy = self.logical_size.height as f32 / self.uploaded_size.height as f32;
            let dest = D2D_RECT_F {
                left: left as f32 * sx,
                top: top as f32 * sy,
                right: right as f32 * sx,
                bottom: bottom as f32 * sy,
            };
            let src = D2D_RECT_F {
                left: (left - i64::from(tile.upload_bounds.x)) as f32,
                top: (top - i64::from(tile.upload_bounds.y)) as f32,
                right: (right - i64::from(tile.upload_bounds.x)) as f32,
                bottom: (bottom - i64::from(tile.upload_bounds.y)) as f32,
            };
            // SAFETY: Tiles belong to this context and source rectangles are within each tile.
            unsafe {
                context.DrawBitmap(
                    &tile.bitmap,
                    Some(&dest),
                    1.0,
                    interpolation,
                    Some(&src),
                    None,
                )
            };
        }
    }
}
