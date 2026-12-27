//! PNG encoding using the Windows Imaging Component.
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};

use crate::error::{AppError, Result};
use crate::image::Bitmap;

pub fn encode_png(bitmap: &Bitmap) -> Result<Vec<u8>> {
    // SAFETY: The calling thread has a COM apartment. All interfaces own their resources
    // and the stream owns its HGLOBAL until its last reference is released.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| AppError::win32("WIC factory", e))?;
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)
            .map_err(|e| AppError::win32("PNG stream", e))?;
        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .map_err(|e| AppError::win32("PNG encoder", e))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| AppError::win32("PNG initialize", e))?;
        let (mut frame, mut options) = (None, None);
        encoder
            .CreateNewFrame(&mut frame, &mut options)
            .map_err(|e| AppError::win32("PNG frame", e))?;
        let frame = frame.ok_or_else(|| AppError::message("PNG frame", "missing frame"))?;
        frame
            .Initialize(options.as_ref())
            .map_err(|e| AppError::win32("PNG frame initialize", e))?;
        frame
            .SetSize(bitmap.width(), bitmap.height())
            .map_err(|e| AppError::win32("PNG size", e))?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame
            .SetPixelFormat(&mut format)
            .map_err(|e| AppError::win32("PNG pixel format", e))?;
        if format != GUID_WICPixelFormat32bppBGRA {
            return Err(AppError::message(
                "PNG pixel format",
                "encoder rejected BGRA",
            ));
        }
        bitmap.validate()?;
        let stride = u32::try_from(bitmap.stride())
            .map_err(|_| AppError::message("PNG", "stride too large"))?;
        // WIC accepts successive scanline batches. Opaque screenshots can be
        // written directly, and transparent images need only a small scratch buffer.
        let rows_per_batch = ((1024 * 1024) / bitmap.stride())
            .max(1)
            .min(bitmap.height() as usize);
        let opaque = bitmap.is_fully_opaque();
        let mut scratch = Vec::new();
        if !opaque {
            scratch
                .try_reserve_exact(rows_per_batch * bitmap.stride())
                .map_err(|e| AppError::message("PNG scratch", e.to_string()))?;
        }
        for y in (0..bitmap.height() as usize).step_by(rows_per_batch) {
            let rows = rows_per_batch.min(bitmap.height() as usize - y);
            let start = y * bitmap.stride();
            let bytes = &bitmap.pixels()[start..start + rows * bitmap.stride()];
            let pixels = if opaque {
                bytes
            } else {
                scratch.clear();
                scratch.extend_from_slice(bytes);
                for pixel in scratch.chunks_exact_mut(4) {
                    let alpha = u32::from(pixel[3]);
                    for channel in &mut pixel[..3] {
                        *channel = (u32::from(*channel) * 255 + alpha / 2)
                            .checked_div(alpha)
                            .unwrap_or(0)
                            .min(255) as u8;
                    }
                }
                &scratch
            };
            frame
                .WritePixels(rows as u32, stride, pixels)
                .map_err(|e| AppError::win32("PNG pixels", e))?;
        }
        frame
            .Commit()
            .map_err(|e| AppError::win32("PNG frame commit", e))?;
        encoder
            .Commit()
            .map_err(|e| AppError::win32("PNG commit", e))?;
        let mut stat = STATSTG::default();
        stream
            .Stat(&mut stat, STATFLAG_NONAME)
            .map_err(|e| AppError::win32("PNG stream size", e))?;
        let size =
            u32::try_from(stat.cbSize).map_err(|_| AppError::message("PNG", "stream too large"))?;
        stream
            .Seek(0, STREAM_SEEK_SET, None)
            .map_err(|e| AppError::win32("PNG seek", e))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size as usize)
            .map_err(|e| AppError::message("PNG", e.to_string()))?;
        bytes.resize(size as usize, 0);
        let mut read = 0;
        stream
            .Read(bytes.as_mut_ptr().cast(), size, Some(&mut read))
            .ok()
            .map_err(|e| AppError::win32("PNG read", e))?;
        if read != size {
            return Err(AppError::message("PNG read", "short stream"));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::com::ComGuard;
    use windows::Win32::UI::Shell::SHCreateMemStream;

    #[test]
    fn png_round_trip_preserves_pixels_and_transparency() {
        let _com = ComGuard::new_sta().unwrap();
        let mut bitmap = Bitmap::new(2, 1).unwrap();
        bitmap
            .row_mut(0)
            .copy_from_slice(&[10, 20, 30, 255, 0, 0, 128, 128]);
        let png = encode_png(&bitmap).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        // SAFETY: The stream and decoder own their COM resources on this test thread.
        unsafe {
            let stream = SHCreateMemStream(Some(&png)).unwrap();
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let decoder = factory
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
                .unwrap();
            let frame = decoder.GetFrame(0).unwrap();
            let mut pixels = [0u8; 8];
            frame.CopyPixels(std::ptr::null(), 8, &mut pixels).unwrap();
            assert_eq!(pixels, [10, 20, 30, 255, 0, 0, 255, 128]);
        }
    }

    #[test]
    fn encodes_transparency_across_scanline_batches() {
        let _com = ComGuard::new_sta().unwrap();
        let mut bitmap = Bitmap::new(1024, 300).unwrap();
        bitmap.row_mut(299)[..4].copy_from_slice(&[0, 0, 128, 128]);
        let png = encode_png(&bitmap).unwrap();
        // SAFETY: The stream remains alive through decoding and CopyPixels.
        unsafe {
            let stream = SHCreateMemStream(Some(&png)).unwrap();
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let decoder = factory
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
                .unwrap();
            let frame = decoder.GetFrame(0).unwrap();
            let rect = WICRect {
                X: 0,
                Y: 299,
                Width: 1,
                Height: 1,
            };
            let mut pixel = [0u8; 4];
            frame.CopyPixels(&rect, 4, &mut pixel).unwrap();
            assert_eq!(pixel, [0, 0, 255, 128]);
        }
    }
}
