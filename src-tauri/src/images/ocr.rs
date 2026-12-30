//! On-device Vision OCR. Only the recognized lines cross the IPC boundary.
use super::{
    codec, metadata, read_image, spawn_blocking, tiles, Database, ImageCache, Original, BUSY,
};
use objc2::{
    available, class, msg_send,
    rc::{autoreleasepool, Allocated, Retained},
    runtime::AnyObject,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGImage;
use objc2_foundation::{ns_string, NSArray, NSDictionary, NSError, NSString};
use std::ops::Range;
use tokio::sync::Semaphore;

#[link(name = "Vision", kind = "framework")]
extern "C" {}

// Do not queue large images in memory while another recognition is running.
static RECOGNITION: Semaphore = Semaphore::const_new(1);

pub(crate) async fn recognize_file(
    cache: &ImageCache,
    path: std::path::PathBuf,
) -> Result<String, String> {
    use std::io::Read;
    let _recognition = RECOGNITION.acquire().await.map_err(|_| BUSY)?;
    let _decode = cache.decoders.acquire_many(2).await.map_err(|_| BUSY)?;
    let mut file = crate::folders::open_file(&path).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > super::MAX_SOURCE as u64 {
        return Err("图片超过 256 MiB".into());
    }
    let mut data = Vec::new();
    (&mut file)
        .take(super::MAX_SOURCE as u64)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    codec::with_preview_pixels(&data, read_lines)
}

pub(crate) async fn recognize(
    db: &Database,
    cache: &ImageCache,
    id: i64,
) -> Result<String, String> {
    let _recognition = RECOGNITION.acquire().await.map_err(|_| BUSY)?;
    let source = db
        .read(move |conn| Original::lookup(conn, id))
        .await?
        .ok_or("图片不存在")?;
    let details = metadata(db, cache, source).await?;
    if let Some(info) = details.filter(|info| info.tile_height.is_some()) {
        let _decode = cache.decoders.acquire().await.map_err(|_| BUSY)?;
        // A private cursor keeps OCR independent of the visible preview tiles.
        let reader = db.clone();
        return spawn_blocking(move || {
            let mut stream = tiles::Progress::open(reader, source).map_err(|e| e.to_string())?;
            let mut carry = Vec::new();
            let mut lines = Vec::new();
            for band in bands(info.height) {
                let bytes = stream
                    .read_rows(band.rows, OVERLAP, &mut carry)
                    .map_err(|e| e.to_string())?;
                codec::with_preview_pixels(&bytes, |image| {
                    recognize_pixels(image, band.visible, &mut lines)
                })?;
            }
            Ok(lines.join("\n"))
        })
        .await
        .map_err(|error| error.to_string())?;
    }

    // Match preview lock order (source budget, then decoder permits).
    let _space = cache.reserve(source).await?;
    let image = read_image(db, source).await?;
    let _decode = cache
        .decoders
        .acquire_many(if details.is_none_or(|info| info.large()) {
            2
        } else {
            1
        })
        .await
        .map_err(|_| BUSY)?;
    spawn_blocking(move || codec::with_preview_pixels(&image.data, read_lines))
        .await
        .map_err(|error| error.to_string())?
}

const OVERLAP: u32 = 128;

struct Band {
    start: u32,
    rows: u32,
    visible: Range<f64>,
}

// Equal spacing keeps the last band usable even for a 2048n + 1 pixel image.
fn bands(height: u32) -> impl Iterator<Item = Band> {
    let count = height.div_ceil(tiles::HEIGHT);
    (0..count).map(move |index| {
        let top = index * height / count;
        let bottom = (index + 1) * height / count;
        let start = top.saturating_sub(OVERLAP / 2);
        let rows = (bottom + OVERLAP / 2).min(height) - start;
        let fraction = |y: u32| f64::from(y - start) / f64::from(rows);
        Band {
            start,
            rows,
            visible: fraction(top)..fraction(bottom),
        }
    })
}

#[test]
fn overlapping_bands_assign_every_row_once() {
    for height in [1, 2048, 2049, 8193, 131_072] {
        let mut end = 0;
        let mut next = 0;
        for band in bands(height) {
            if end > 0 {
                assert_eq!(end - band.start, OVERLAP);
            }
            end = band.start + band.rows;
            for row in 0..band.rows {
                let midpoint = (f64::from(row) + 0.5) / f64::from(band.rows);
                if band.visible.contains(&midpoint) {
                    assert_eq!(next, band.start + row);
                    next += 1;
                }
            }
        }
        assert_eq!(next, height);
        assert_eq!(end, height);
    }
}

fn read_lines(image: &CGImage) -> Result<String, String> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image)) as u32;
    let mut lines = Vec::new();
    for band in bands(height) {
        if band.rows == height {
            recognize_pixels(image, band.visible, &mut lines)?;
        } else {
            let region = CGRect::new(
                CGPoint::new(0., f64::from(band.start)),
                CGSize::new(width as f64, f64::from(band.rows)),
            );
            let crop = CGImage::with_image_in_rect(Some(image), region).ok_or("图片分块失败")?;
            recognize_pixels(&crop, band.visible, &mut lines)?;
        }
    }
    Ok(lines.join("\n"))
}

fn recognize_pixels(
    image: &CGImage,
    visible: Range<f64>,
    lines: &mut Vec<String>,
) -> Result<(), String> {
    if CGImage::width(Some(image)).min(CGImage::height(Some(image))) < 8 {
        return Ok(());
    }
    if !available!(macos = 10.15) {
        return Err("提取文字需要 macOS 10.15 或更高版本".into());
    }
    // SAFETY: Vision is linked above. These selectors and argument types match
    // VNRecognizeTextRequest and VNImageRequestHandler. The synchronous request
    // and all of its observations are released before the image goes away.
    autoreleasepool(|_| unsafe {
        let request: Retained<AnyObject> = msg_send![class!(VNRecognizeTextRequest), new];
        if available!(macos = 11.0) {
            let languages = NSArray::from_slice(&[
                ns_string!("zh-Hans"),
                ns_string!("zh-Hant"),
                ns_string!("en-US"),
            ]);
            let _: () = msg_send![&request, setRecognitionLanguages: &*languages];
        }
        let options = NSDictionary::<AnyObject, AnyObject>::new();
        let handler: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
        let handler: Retained<AnyObject> =
            msg_send![handler, initWithCGImage: image, options: &*options];
        let requests = NSArray::from_slice(&[&*request]);
        let result: Result<(), Retained<NSError>> =
            msg_send![&handler, performRequests: &*requests, error: _];
        result.map_err(|_| "系统未能提取图片文字，请稍后重试")?;

        let observations: Option<Retained<NSArray<AnyObject>>> = msg_send![&request, results];
        if let Some(observations) = observations {
            for observation in &*observations {
                // Vision has a bottom-left origin. Accept a line only in the
                // band owning its midpoint so overlapping text appears once.
                let bounds: CGRect = msg_send![&observation, boundingBox];
                let center = 1.0 - bounds.origin.y - bounds.size.height / 2.0;
                if !visible.contains(&center) {
                    continue;
                }
                let candidates: Retained<NSArray<AnyObject>> =
                    msg_send![&observation, topCandidates: 1_usize];
                if let Some(best) = candidates.firstObject() {
                    let text: Retained<NSString> = msg_send![&best, string];
                    lines.push(text.to_string());
                }
            }
        }
        Ok(())
    })
}
