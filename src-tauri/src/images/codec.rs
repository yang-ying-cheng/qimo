//! ImageIO reads metadata and downsamples while decoding.
use super::{Image, Rendition};
use objc2_core_foundation::{
    kCFAllocatorNull, CFBoolean, CFData, CFDictionary, CFMutableData, CFNumber, CFRetained,
    CFString, CFType, CFURLPathStyle, CFURL,
};
use objc2_core_graphics::CGImage;
use objc2_image_io::{
    kCGImageDestinationLossyCompressionQuality, kCGImagePropertyHasAlpha,
    kCGImagePropertyOrientation, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceShouldCache, kCGImageSourceThumbnailMaxPixelSize, CGImageDestination,
    CGImageSource, CGImageSourceStatus,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Dimensions {
    pub width: u32,
    pub height: u32,
}

impl Dimensions {
    pub(super) fn checked(width: u32, height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("无法获取图片尺寸".into());
        }
        if width.max(height) > 131_072 || u64::from(width) * u64::from(height) > 400_000_000 {
            return Err("图片尺寸过大，单边最多 131072 像素，总像素最多 4 亿".into());
        }
        Ok(Self { width, height })
    }

    // Limit width, total decoded pixels AND longest edge. Long screenshots can
    // retain much more vertical detail than with a fixed 2048px longest side.
    fn edge(self, rendition: Rendition) -> u32 {
        let (target_width, pixels, max_edge) = match rendition {
            Rendition::Inline(width) => (width, 4_194_304_f64, 8_192),
            Rendition::Preview => (4_096, 16_777_216_f64, 16_384),
            Rendition::Original | Rendition::Tile(_) => return self.width.max(self.height),
        };
        let longest = self.width.max(self.height);
        let width_scale = f64::from(target_width) / f64::from(self.width);
        let pixel_scale = (pixels / (f64::from(self.width) * f64::from(self.height))).sqrt();
        ((f64::from(longest) * width_scale.min(pixel_scale).min(1.0)) as u32).clamp(1, max_edge)
    }

    pub(super) fn fits(self, rendition: Rendition) -> bool {
        self.edge(rendition) == self.width.max(self.height)
    }
}

struct Source<'a> {
    source: CFRetained<CGImageSource>,
    dimensions: Dimensions,
    has_alpha: bool,
    _backing_bytes: &'a [u8],
}

impl<'a> Source<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Err("图片内容为空".into());
        }

        // SAFETY: no-copy CFData borrows this immutable slice, with no deallocator.
        // Source holds the slice for the full lifetime of ImageIO and its local
        // thumbnails. No CF objects referencing this data escape this module.
        let data = unsafe {
            CFData::with_bytes_no_copy(None, bytes.as_ptr(), bytes.len() as isize, kCFAllocatorNull)
        }
        .ok_or("无法读取图片")?;

        // SAFETY: ImageIO accepts this CFString -> CFBoolean options dictionary.
        let source = unsafe {
            let options =
                CFDictionary::from_slices(&[kCGImageSourceShouldCache], &[CFBoolean::new(false)]);
            CGImageSource::with_data(&data, Some(options.as_opaque()))
        }
        .ok_or("无法解析图片，请检查文件格式")?;
        Self::inspect(source, bytes)
    }

    fn inspect(source: CFRetained<CGImageSource>, bytes: &'a [u8]) -> Result<Self, String> {
        // SAFETY: the non-incremental source must contain at least one complete
        // frame. ImageIO property keys are CFStrings and values are CFTypes.
        let properties = unsafe {
            if source.count() == 0 || source.status() != CGImageSourceStatus::StatusComplete {
                return Err("图片不完整或格式不受支持".into());
            }
            source.properties_at_index(0, None)
        }
        .ok_or("无法读取图片信息")?;
        let properties = unsafe { properties.cast_unchecked::<CFString, CFType>() };
        let number = |key: &CFString| {
            properties
                .get(key)?
                .downcast_ref::<CFNumber>()?
                .as_i32()
                .and_then(|value| value.try_into().ok())
        };
        // SAFETY: these are system-provided immutable ImageIO property keys.
        let (mut width, mut height, orientation, has_alpha) = unsafe {
            (
                number(kCGImagePropertyPixelWidth).unwrap_or(0),
                number(kCGImagePropertyPixelHeight).unwrap_or(0),
                number(kCGImagePropertyOrientation).unwrap_or(1),
                properties
                    .get(kCGImagePropertyHasAlpha)
                    .and_then(|value| value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool))
                    .unwrap_or(false),
            )
        };
        if (5..=8).contains(&orientation) {
            std::mem::swap(&mut width, &mut height);
        }
        Ok(Self {
            source,
            dimensions: Dimensions::checked(width, height)?,
            has_alpha,
            _backing_bytes: bytes,
        })
    }

    fn decode(&self, edge: u32) -> Result<CFRetained<CGImage>, String> {
        let max_edge = CFNumber::new_i32(edge as i32);
        let yes = CFBoolean::new(true);
        // SAFETY: the ImageIO keys require (number, boolean, boolean). We have
        // already verified that frame zero exists when opening the source.
        unsafe {
            let options = CFDictionary::<CFString, CFType>::from_slices(
                &[
                    kCGImageSourceThumbnailMaxPixelSize,
                    kCGImageSourceCreateThumbnailWithTransform,
                    kCGImageSourceCreateThumbnailFromImageAlways,
                ],
                &[&max_edge, yes, yes],
            );
            self.source.thumbnail_at_index(0, Some(options.as_opaque()))
        }
        .ok_or_else(|| "图片解码失败".into())
    }

    fn thumbnail(&self, edge: u32, lossless: bool) -> Result<Image, String> {
        let thumb = self.decode(edge)?;
        let (format, mime) = if lossless || self.has_alpha {
            ("public.png", "image/png")
        } else {
            ("public.jpeg", "image/jpeg")
        };
        let output = CFMutableData::new(None, 0).ok_or("无法分配预览图内存")?;
        // SAFETY: one frame, valid output type, and a CFNumber quality in [0,1].
        // The mutable destination is read only after finalization.
        unsafe {
            let destination =
                CGImageDestination::with_data(&output, &CFString::from_str(format), 1, None)
                    .ok_or("无法创建预览图")?;
            let quality = CFNumber::new_f64(0.9);
            let options = CFDictionary::from_slices(
                &[kCGImageDestinationLossyCompressionQuality],
                &[&*quality],
            );
            destination.add_image(
                &thumb,
                (mime == "image/jpeg").then_some(options.as_opaque()),
            );
            if !destination.finalize() {
                return Err("无法保存预览图".into());
            }
        }
        // Release the decoded pixels before allocating the encoded response.
        drop(thumb);
        Ok(Image {
            mime: mime.into(),
            data: output.to_vec(),
        })
    }
}

// For staged imports let ImageIO read the file directly, without allocating
// a second copy of a potentially large compressed image in the Rust heap.
pub(super) fn inspect_file(path: &std::path::Path) -> Result<(), String> {
    let path = CFString::from_str(path.to_str().ok_or("图片路径无效")?);
    let url = CFURL::with_file_system_path(
        None,
        Some(&path),
        CFURLPathStyle::CFURLPOSIXPathStyle,
        false,
    )
    .ok_or("图片路径无效")?;
    // SAFETY: a private staging file URL and no options dictionary.
    let source = unsafe { CGImageSource::with_url(&url, None) }.ok_or("无法读取图片")?;
    Source::inspect(source, &[])?;
    Ok(())
}

pub(super) fn dimensions(bytes: &[u8]) -> Result<Dimensions, String> {
    Ok(Source::open(bytes)?.dimensions)
}

/// Pass oriented pixels directly to Vision without re-encoding a preview.
pub(super) fn with_preview_pixels<T>(
    bytes: &[u8],
    process: impl FnOnce(&CGImage) -> Result<T, String>,
) -> Result<T, String> {
    let source = Source::open(bytes)?;
    let pixels = source.decode(source.dimensions.edge(Rendition::Preview))?;
    process(&pixels)
}

/// None means the original is already small and natively displayable.
pub(super) fn derivative(original: &Image, rendition: Rendition) -> Result<Option<Image>, String> {
    let source = Source::open(&original.data)?;
    let size = source.dimensions;
    if size.fits(rendition)
        && matches!(
            original.mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    {
        return Ok(None);
    }
    source
        .thumbnail(size.edge(rendition), original.mime == "image/png")
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_scaler_validates_and_downsamples_without_distorting() {
        let bytes = include_bytes!("../../icons/icon.png");
        let size = dimensions(bytes).unwrap();
        assert!(size.width > 64);
        assert_eq!(size.width, size.height);
        assert!(dimensions(&bytes[..12]).is_err());
        let scaled = Source::open(bytes).unwrap().thumbnail(64, true).unwrap();
        assert_eq!(scaled.mime, "image/png");
        assert_eq!(
            dimensions(&scaled.data).unwrap(),
            Dimensions {
                width: 64,
                height: 64
            }
        );
    }

    #[test]
    fn jpeg_orientation_applies_to_layout_and_rendered_pixels() {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 128, 64).write_header().unwrap();
        encoder.write_image_data(&[128; 128 * 64]).unwrap();
        encoder.finish().unwrap();
        let mut jpeg = Source::open(&png).unwrap().thumbnail(128, false).unwrap();
        assert_eq!(jpeg.mime, "image/jpeg");

        // One APP1 record with TIFF orientation 6 (rotate 90° clockwise).
        let exif = b"\xff\xe1\x00\x22Exif\x00\x00MM\x00\x2a\x00\x00\x00\x08\x00\x01\x01\x12\x00\x03\x00\x00\x00\x01\x00\x06\x00\x00\x00\x00\x00\x00";
        jpeg.data.splice(2..2, exif.iter().copied());
        let source = Source::open(&jpeg.data).unwrap();
        assert_eq!(
            source.dimensions,
            Dimensions {
                width: 64,
                height: 128
            }
        );
        let scaled = source.thumbnail(64, false).unwrap();
        assert_eq!(
            dimensions(&scaled.data).unwrap(),
            Dimensions {
                width: 32,
                height: 64
            }
        );
    }

    #[test]
    fn pixel_limits_bound_photos_and_long_screenshots() {
        let photo = Dimensions::checked(12_000, 8_000).unwrap();
        assert_eq!(photo.edge(Rendition::Inline(2048)), 2048);
        assert_eq!(photo.edge(Rendition::Preview), 4096);
        let long = Dimensions::checked(1_280, 60_000).unwrap();
        assert_eq!(long.edge(Rendition::Inline(2048)), 8192);
        assert_eq!(long.edge(Rendition::Preview), 16384);
        assert!(Dimensions::checked(30_000, 30_000).is_err());
        assert!(Dimensions::checked(0, 300).is_err());
    }
}
