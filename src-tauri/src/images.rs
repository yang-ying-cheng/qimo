//! The library owns the original. A miss in either cache can be reconstructed
//! on demand without holding a database connection during image decoding.
mod cache;
mod codec;
#[cfg(target_os = "macos")]
pub(crate) mod ocr;
mod original;
mod tiles;

use crate::store::{Database, DbResult};
use cache::{Key, Variants};
use original::Original;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};
use tauri::{
    async_runtime::spawn_blocking,
    http::{Request, Response, StatusCode},
    ipc::{self, InvokeBody},
    State,
};
use tokio::sync::{Mutex, Semaphore};

const MIB: usize = 1024 * 1024;
pub(crate) const MAX_SOURCE: usize = 256 * MIB;
// A source above this threshold gets the entire budget. Up to four small
// reads can proceed together without tying up both readers on huge BLOBs.
const PARALLEL_MIB: usize = 32;
const BUSY: &str = "图片服务已关闭";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Rendition {
    Inline(u32),
    Preview,
    Tile(u32),
    Original,
}

impl Rendition {
    // Stable SQLite keys. Reserve widths for inline images and a separate
    // numeric range for consecutive PNG strips.
    fn variant(self) -> i64 {
        match self {
            Self::Inline(width) => i64::from(width),
            Self::Preview => -1,
            Self::Tile(index) => 10_000 + i64::from(index),
            Self::Original => -2,
        }
    }
}

#[derive(Clone)]
struct Image<T = Vec<u8>> {
    mime: String,
    data: T,
}

impl<T: AsRef<[u8]>> Image<T> {
    fn from_bytes(data: T) -> Result<Self, String> {
        let mime = infer::get(data.as_ref())
            .map(|kind| kind.mime_type())
            .filter(|mime| {
                matches!(
                    *mime,
                    "image/png"
                        | "image/jpeg"
                        | "image/gif"
                        | "image/webp"
                        | "image/bmp"
                        | "image/avif"
                        | "image/heif"
                        | "image/heic"
                        | "image/tiff"
                )
            })
            .ok_or("不支持的图片格式，请使用 PNG、JPEG、GIF 或 WebP 等图片")?;
        Ok(Self {
            mime: mime.into(),
            data,
        })
    }
}

// A folder upload uses the same approved formats and ImageIO limits as a
// library upload, without a database connection or a preview cache entry.
pub(crate) fn inspect_asset(bytes: &[u8]) -> Result<(String, u32, u32), String> {
    let image = Image::from_bytes(bytes)?;
    let size = codec::dimensions(bytes)?;
    Ok((image.mime, size.width, size.height))
}

#[derive(Serialize)]
pub struct ImageInfo {
    id: i64,
    #[serde(flatten)]
    details: Details,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    width: u32,
    height: u32,
    tile_height: Option<u32>,
}

impl Details {
    fn large(self) -> bool {
        u64::from(self.width) * u64::from(self.height) > 32_000_000
    }

    fn inspect(image: &Image<impl AsRef<[u8]>>) -> Result<Self, String> {
        let size = codec::dimensions(image.data.as_ref())?;
        Ok(Self {
            width: size.width,
            height: size.height,
            tile_height: tiles::tile_height(image, size),
        })
    }
}

pub struct ImageCache {
    variants: Arc<Variants>,
    tiles: Arc<tiles::Tiles>,
    // A fixed set of locks bounds bookkeeping even after browsing many images.
    // Identical requests wait for the first result, then hit the memory tier.
    pending: [Mutex<()>; 64],
    requests: Semaphore,
    source_mib: Semaphore,
    decoders: Semaphore,
    uploads: Semaphore,
}

impl ImageCache {
    fn pending(&self, digest: [u8; 32]) -> &Mutex<()> {
        &self.pending[usize::from(digest[0]) % self.pending.len()]
    }

    async fn reserve(&self, source: Original) -> Result<tokio::sync::SemaphorePermit<'_>, String> {
        if source.length == 0 || source.length > MAX_SOURCE {
            return Err("原图为空或超过 256 MiB".into());
        }
        self.source_mib
            .acquire_many(source.length.div_ceil(MIB).min(PARALLEL_MIB) as u32)
            .await
            .map_err(|_| BUSY.into())
    }

    pub fn open(path: &Path) -> Self {
        Self {
            variants: Arc::new(Variants::open(path)),
            tiles: Arc::default(),
            pending: std::array::from_fn(|_| Mutex::new(())),
            requests: Semaphore::new(4),
            source_mib: Semaphore::new(PARALLEL_MIB),
            decoders: Semaphore::new(2),
            uploads: Semaphore::new(1),
        }
    }
}

// Only used inside the book transaction. Stream bytes into a fixed-size BLOB
// rather than giving SQLite a full-sized temporary copy via parameter binding.
pub(crate) fn import_original(
    conn: &rusqlite::Connection,
    path: &Path,
    digest: [u8; 32],
    size: u64,
) -> DbResult<i64> {
    use std::io::{copy, BufRead, BufReader};
    if size == 0 || size > MAX_SOURCE as u64 {
        return Err("原图为空或超过 256 MiB".into());
    }
    let mut file = BufReader::with_capacity(128 * 1024, std::fs::File::open(path)?);
    let mime = Image::from_bytes(file.fill_buf()?)?.mime;
    codec::inspect_file(path)?;
    let added = conn
        .prepare_cached(
            "INSERT INTO image(sha256,mime_type,data) VALUES(?,?,zeroblob(?))
             ON CONFLICT(sha256) DO NOTHING",
        )?
        .execute(rusqlite::params![digest, mime, size])?;
    if added == 0 {
        return Ok(conn
            .prepare_cached("SELECT id FROM image WHERE sha256=?")?
            .query_row([digest], |r| r.get(0))?);
    }
    let id = conn.last_insert_rowid();
    let mut blob = conn.blob_open("main", "image", "data", id, false)?;
    if copy(&mut file, &mut blob)? != size {
        return Err("原图在导入时发生变化".into());
    }
    blob.close()?;
    Ok(id)
}

#[tauri::command]
pub async fn save_image_info(
    db: State<'_, Database>,
    cache: State<'_, ImageCache>,
    request: ipc::Request<'_>,
) -> Result<ImageInfo, String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("请传入图片二进制数据".into());
    };
    if bytes.len() > MAX_SOURCE {
        return Err("单张原图不能超过 256 MiB".into());
    }
    let _upload = cache.uploads.acquire().await.map_err(|_| BUSY)?;
    // Tauri runs async commands on its multithreaded Tokio runtime. Hand off
    // the worker's other tasks while borrowing the IPC buffer through SQLite.
    tokio::task::block_in_place(|| {
        let image = Image::from_bytes(bytes.as_slice())?;
        let details = Details::inspect(&image)?;
        let digest = Sha256::digest(image.data).into();
        let id = db
            .write_blocking(|conn| original::store(conn, &image, digest))
            .map_err(|error| error.to_string())?;
        cache.variants.note(digest, details);
        Ok(ImageInfo { id, details })
    })
}

#[tauri::command]
pub async fn get_image_info(
    db: State<'_, Database>,
    cache: State<'_, ImageCache>,
    id: i64,
) -> Result<ImageInfo, String> {
    let _request = cache.requests.acquire().await.map_err(|_| BUSY)?;
    let source = db
        .read(move |conn| Original::lookup(conn, id))
        .await?
        .ok_or("图片不存在")?;
    let _pending = cache.pending(source.digest).lock().await;
    let details = match metadata(&db, &cache, source).await? {
        Some(details) => details,
        None => {
            let _space = cache.reserve(source).await?;
            let image = read_image(&db, source).await?;
            spawn_blocking(move || Details::inspect(&image))
                .await
                .map_err(|error| error.to_string())??
        }
    };
    cache.variants.note(source.digest, details);
    Ok(ImageInfo { id, details })
}

async fn metadata(
    db: &Database,
    cache: &ImageCache,
    source: Original,
) -> Result<Option<Details>, String> {
    let variants = cache.variants.clone();
    let reader = db.clone();
    spawn_blocking(move || {
        variants
            .details(source.digest)
            .or_else(|| tiles::metadata(reader, source))
    })
    .await
    .map_err(|error| error.to_string())
}

async fn read_image(db: &Database, source: Original) -> Result<Image, String> {
    let bytes = db.read(move |conn| source.read(conn)).await?;
    Image::from_bytes(bytes)
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn recognize_image_text(
    db: State<'_, Database>,
    cache: State<'_, ImageCache>,
    id: i64,
) -> Result<String, String> {
    ocr::recognize(&db, &cache, id).await
}

async fn load(
    db: &Database,
    cache: &ImageCache,
    id: i64,
    rendition: Rendition,
) -> Result<Option<Image>, String> {
    let _request = cache.requests.acquire().await.map_err(|_| BUSY)?;
    let Some(source) = db.read(move |conn| Original::lookup(conn, id)).await? else {
        return Ok(None);
    };
    let digest = source.digest;
    let key = Key { digest, rendition };
    let _pending = cache.pending(digest).lock().await;

    if rendition != Rendition::Original {
        let variants = cache.variants.clone();
        if let Some(hit) = spawn_blocking(move || variants.get(key).map(Arc::unwrap_or_clone))
            .await
            .map_err(|error| error.to_string())?
        {
            return Ok(Some(hit));
        }
    }
    if let Rendition::Tile(index) = rendition {
        let _decode = cache.decoders.acquire().await.map_err(|_| BUSY)?;
        let tiles = cache.tiles.clone();
        let variants = cache.variants.clone();
        let db = db.clone();
        return spawn_blocking(move || {
            let (image, details) = tiles
                .render(db, source, index)
                .map_err(|error| error.to_string())?;
            Ok(Some(variants.store(key, image, details, true)))
        })
        .await
        .map_err(|error| error.to_string())?;
    }

    let _space = cache.reserve(source).await?;
    let original = read_image(db, source).await?;
    if rendition == Rendition::Original {
        return Ok(Some(original));
    }

    let variants = cache.variants.clone();
    let (original, details) = spawn_blocking(move || {
        let details = match variants.details(digest) {
            Some(details) => details,
            None => Details::inspect(&original)?,
        };
        Ok::<_, String>((original, details))
    })
    .await
    .map_err(|error| error.to_string())??;
    let _decode = cache
        .decoders
        .acquire_many(if details.large() { 2 } else { 1 })
        .await
        .map_err(|_| BUSY)?;
    let variants = cache.variants.clone();
    spawn_blocking(move || {
        let scaled = codec::derivative(&original, rendition)?;
        let persist = scaled.is_some();
        let image = scaled.unwrap_or(original);
        Ok(Some(variants.store(key, image, details, persist)))
    })
    .await
    .map_err(|error| error.to_string())?
}

fn route(request: &Request<Vec<u8>>) -> Option<(i64, Rendition)> {
    let uri = request.uri();
    if request.method() != "GET"
        || uri.scheme_str() != Some("qimo")
        || uri.authority()?.as_str() != "localhost"
    {
        return None;
    }
    let mut path = uri.path().strip_prefix('/')?.split('/');
    let kind = path.next()?;
    let id = path.next()?;
    if !id.bytes().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let id = id.parse::<i64>().ok().filter(|id| *id > 0)?;
    let rendition = match kind {
        "images" => {
            let width = uri
                .query()
                .unwrap_or_default()
                .split('&')
                .find_map(|part| part.strip_prefix("w="))
                .and_then(|width| width.parse::<u32>().ok())
                .filter(|width| matches!(width, 640 | 1280 | 2048))
                .unwrap_or(2048);
            Rendition::Inline(width)
        }
        "preview" => Rendition::Preview,
        "originals" => Rendition::Original,
        "tiles" => {
            let index = path.next()?;
            if !index.bytes().all(|ch| ch.is_ascii_digit()) {
                return None;
            }
            Rendition::Tile(
                index
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n < tiles::MAX_TILES)?,
            )
        }
        _ => return None,
    };
    path.next().is_none().then_some((id, rendition))
}

pub async fn serve(
    db: State<'_, Database>,
    cache: State<'_, ImageCache>,
    request: Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let mut response = Response::builder()
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff");

    if let Some(origin) = request.headers().get("Origin") {
        if origin == "tauri://localhost"
            || (cfg!(debug_assertions) && origin == "http://127.0.0.1:1420")
        {
            response = response.header("Access-Control-Allow-Origin", origin);
        }
    }
    if let Some((id, rendition)) = route(&request) {
        match load(&db, &cache, id, rendition).await {
            Ok(Some(image)) => {
                return response
                    .header("Content-Type", image.mime)
                    .body(image.data)
                    .unwrap_or_default()
            }
            Err(_) => {
                return response
                    .status(StatusCode::UNPROCESSABLE_ENTITY)
                    .body(Vec::new())
                    .unwrap_or_default()
            }
            Ok(None) => {}
        }
    }
    response
        .status(StatusCode::NOT_FOUND)
        .body(Vec::new())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
