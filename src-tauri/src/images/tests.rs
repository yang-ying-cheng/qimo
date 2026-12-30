use super::*;
use crate::test_support::Scratch;
use rusqlite::{params, Connection};

fn screenshot(width: u32, height: u32) -> DbResult<Vec<u8>> {
    let mut buffer = Vec::new();
    let mut encoder = png::Encoder::new(&mut buffer, width, height);
    encoder.set_compression(png::Compression::Fastest);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&vec![0x7a; (width * height) as usize])?;
    writer.finish()?;
    Ok(buffer)
}

#[cfg(target_os = "macos")]
#[test]
fn ocr_handles_missing_images_and_narrow_pngs() -> DbResult<()> {
    let directory = Scratch::new("ocr")?;
    let db = Database::open(&directory.0.join("test.db"))?;
    let cache = ImageCache::open(&directory.0.join("preview.db"));
    tauri::async_runtime::block_on(async {
        assert!(ocr::recognize(&db, &cache, 1).await.is_err());
        // Exercise both read paths without requiring the Vision service in CI.
        for data in [screenshot(4, 256)?, screenshot(4, 8193)?] {
            let digest = Sha256::digest(&data).into();
            let image = Image::from_bytes(data)?;
            let id = db
                .run(move |conn| original::store(conn, &image, digest))
                .await?;
            assert_eq!(ocr::recognize(&db, &cache, id).await?, "");
        }
        Ok(())
    })
}

#[test]
fn originals_are_sanitized_and_deduplicated() -> DbResult<()> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(include_str!("../schema.sql"))?;
    assert!(Image::from_bytes(b"<svg onload='alert()'/>").is_err());
    assert!(Image::from_bytes(b"not an image").is_err());
    let bytes = include_bytes!("../../icons/icon.png");
    let image = Image::from_bytes(bytes.as_slice())?;
    assert!(std::ptr::eq(image.data, bytes.as_slice()));
    let digest = Sha256::digest(bytes).into();
    let id = original::store(&conn, &image, digest)?;
    assert_eq!(original::store(&conn, &image, digest)?, id);
    let source = Original::lookup(&conn, id)?.unwrap();
    assert_eq!((source.digest, source.length), (digest, bytes.len()));
    assert_eq!(Original::lookup(&conn, id + 1)?, None);
    assert_eq!(source.read(&conn)?, bytes);
    assert!(Original {
        digest: [0; 32],
        ..source
    }
    .read(&conn)
    .is_err());
    Ok(())
}

#[test]
fn routes_require_local_positive_ids_and_limit_widths() {
    let request = |url: &str| Request::builder().uri(url).body(vec![]).unwrap();
    for uri in [
        "qimo://other/images/42",
        "https://localhost/images/42",
        "qimo://localhost:80/images/42",
        "qimo://localhost/images/../42",
        "qimo://localhost/images/0",
        "qimo://localhost/tiles/42/-1",
        "qimo://localhost/tiles/42/64",
        "qimo://localhost/tiles/42",
        "qimo://localhost/tiles/42/0/0",
        "qimo://localhost/images/+3",
        "qimo://localhost/images/%33",
        "qimo://localhost/images/9223372036854775808",
    ] {
        assert_eq!(route(&request(uri)), None);
    }
    assert_eq!(
        route(&request(
            "qimo://localhost/images/42?crossOrigin=true&w=640"
        )),
        Some((42, Rendition::Inline(640)))
    );
    assert_eq!(
        route(&request("qimo://localhost/images/42?w=65536")),
        Some((42, Rendition::Inline(2048)))
    );
    assert_eq!(
        route(&request("qimo://localhost/preview/42")),
        Some((42, Rendition::Preview))
    );
    assert_eq!(
        route(&request("qimo://localhost/originals/42")),
        Some((42, Rendition::Original))
    );
    assert_eq!(
        route(&request("qimo://localhost/tiles/42/0")),
        Some((42, Rendition::Tile(0)))
    );
    let post = Request::post("qimo://localhost/images/42")
        .body(vec![])
        .unwrap();
    assert_eq!(route(&post), None);
}

#[test]
fn display_hd_and_original_use_separate_profiles_and_restore_is_safe() -> DbResult<()> {
    let directory = Scratch::new("images")?;
    let path = directory.0.join("preview.db");
    let db = Database::open(&directory.0.join("test.db"))?;
    let cache = ImageCache::open(&path);

    let data = screenshot(5120, 1280)?;
    let digest = Sha256::digest(&data).into();
    let image = Image::from_bytes(data.clone())?;
    tauri::async_runtime::block_on(async {
        let id = db
            .run(move |conn| original::store(conn, &image, digest))
            .await?;
        let inline = Rendition::Inline(1280);
        let shown = load(&db, &cache, id, inline).await?.unwrap();
        assert_eq!(
            codec::dimensions(&shown.data)?,
            codec::Dimensions {
                width: 1280,
                height: 320
            }
        );
        let preview = load(&db, &cache, id, Rendition::Preview).await?.unwrap();
        assert_eq!(
            codec::dimensions(&preview.data)?,
            codec::Dimensions {
                width: 4096,
                height: 1024
            }
        );
        let original = load(&db, &cache, id, Rendition::Original).await?.unwrap();
        assert_eq!(original.data, data);
        assert!(load(&db, &cache, id + 1, inline).await?.is_none());

        // An empty memory tier can still reuse persisted previews. Use an
        // unreadable BLOB in this scratch DB to make a second decode fail.
        if path.exists() {
            drop(cache);
            let reopened = ImageCache::open(&path);
            db.run(move |conn| {
                conn.execute("UPDATE image SET data=X'FF' WHERE id=?", [id])?;
                Ok(())
            })
            .await?;
            let hit = load(&db, &reopened, id, inline).await?.unwrap();
            assert_eq!(hit.data, shown.data);

            // Simulate restoring another library with a colliding numeric ID.
            let replacement = include_bytes!("../../icons/icon.png");
            let other: [u8; 32] = Sha256::digest(replacement).into();
            db.restore(move |conn| {
                conn.execute(
                    "UPDATE image SET sha256=?, data=? WHERE id=?",
                    params![&other, &replacement[..], id],
                )?;
                Ok(())
            })
            .await?;
            let refreshed = load(&db, &reopened, id, inline).await?.unwrap();
            assert_eq!(refreshed.data, replacement);
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

fn tall_screenshot(width: u32, height: u32, compression: png::Compression) -> DbResult<Image> {
    use std::io::Write;
    let mut buffer = Vec::new();
    let mut encoder = png::Encoder::new(&mut buffer, width, height);
    encoder.set_compression(compression);
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    let mut row = vec![0; width as usize];
    for y in 0..height {
        row.fill((y % 251) as u8);
        stream.write_all(&row)?;
    }
    stream.finish()?;
    writer.finish()?;
    Ok(Image::from_bytes(buffer)?)
}

#[test]
fn long_image_streams_range_reads_and_correct_partial_last_strip() -> DbResult<()> {
    let directory = Scratch::new("images")?;
    let db = Database::open(&directory.0.join("test.db"))?;
    let cache = ImageCache::open(&directory.0.join("preview.db"));
    // A non-compressed fixture forces the reader to refill across BLOB chunks.
    let height = 16573;
    let image = tall_screenshot(320, height, png::Compression::NoCompression)?;
    assert!(image.data.len() > 4 * MIB);
    let details = Details::inspect(&image)?;
    assert_eq!(details.tile_height, Some(2048));
    let digest = Sha256::digest(&image.data).into();

    tauri::async_runtime::block_on(async {
        let id = db
            .run(move |conn| original::store(conn, &image, digest))
            .await?;
        let source = db
            .read(move |conn| Original::lookup(conn, id))
            .await?
            .unwrap();
        assert_eq!(tiles::metadata(db.clone(), source), Some(details));

        for index in [0, 1, 3, 2, 4, 5, 8, 0] {
            let block = load(&db, &cache, id, Rendition::Tile(index))
                .await?
                .unwrap();
            let mut decoder = png::Decoder::new(std::io::Cursor::new(&block.data)).read_info()?;
            assert_eq!(decoder.info().width, 320);
            let first = index * tiles::HEIGHT;
            let rows = tiles::HEIGHT.min(height - first);
            assert_eq!(decoder.info().height, rows);
            for y in first..first + rows {
                let row = decoder.next_row()?.unwrap();
                assert!(row.data().iter().all(|value| *value == (y % 251) as u8));
            }
            assert!(decoder.next_row()?.is_none());
        }
        assert!(load(&db, &cache, id, Rendition::Tile(9)).await.is_err());
        assert!(load(&db, &cache, id, Rendition::Tile(u32::MAX))
            .await
            .is_err());
        assert_eq!(cache.variants.details(digest), Some(details));
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

#[test]
fn rejects_misleading_or_unsupported_tile_metadata() -> DbResult<()> {
    let short = tall_screenshot(64, 8192, png::Compression::Fast)?;
    assert_eq!(Details::inspect(&short)?.tile_height, None);
    let invalid = Image::from_bytes(&short.data[..14])?;
    assert!(Details::inspect(&invalid).is_err());
    let oversized = Original {
        id: 1,
        digest: [0; 32],
        length: MAX_SOURCE + 1,
        png: true,
    };
    let conn = Connection::open_in_memory()?;
    assert!(oversized.read(&conn).is_err());
    Ok(())
}

#[test]
fn concurrent_requests_produce_only_one_persistent_variant() -> DbResult<()> {
    let directory = Scratch::new("images")?;
    let disk = directory.0.join("preview.db");
    let db = Database::open(&directory.0.join("test.db"))?;
    let cache = Arc::new(ImageCache::open(&disk));
    let image = Image::from_bytes(screenshot(2048, 512)?)?;
    let digest = Sha256::digest(&image.data).into();
    tauri::async_runtime::block_on(async {
        let id = db
            .run(move |conn| original::store(conn, &image, digest))
            .await?;
        let mut requests = Vec::new();
        for _ in 0..8 {
            let db = db.clone();
            let cache = cache.clone();
            requests.push(tauri::async_runtime::spawn(async move {
                load(&db, &cache, id, Rendition::Inline(640)).await
            }));
        }
        for request in requests {
            let image = request.await??.unwrap();
            assert_eq!(codec::dimensions(&image.data)?.width, 640);
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    if disk.exists() {
        let conn = Connection::open_with_flags(disk, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let count: i64 = conn.query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='preview'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 1);
    }
    Ok(())
}

/// Run alone with --ignored --nocapture for per-process macOS peak RSS.
/// This measures SQLite and Rust; it does not include the webview's images.
#[test]
#[ignore = "manual 60,000-row image benchmark"]
fn profile_long_screenshot() -> DbResult<()> {
    use std::{io::Write, time::Instant};

    fn peak_mib() -> i64 {
        // SAFETY: getrusage initializes the complete rusage record on success.
        let mut stat = std::mem::MaybeUninit::<libc::rusage>::uninit();
        unsafe {
            assert_eq!(libc::getrusage(libc::RUSAGE_SELF, stat.as_mut_ptr()), 0);
            stat.assume_init().ru_maxrss / MIB as i64
        }
    }

    let directory = Scratch::new("images")?;
    let db = Database::open(&directory.0.join("profile.db"))?;
    let disk = directory.0.join("preview.db");
    let width = 1280;
    let height = 60_000;
    let mut buffer = Vec::new();
    let mut encoder = png::Encoder::new(&mut buffer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    let mut row = vec![0; width as usize * 4];
    for y in 0..height {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mark = (x / 7 + y as usize / 19) % 11;
            let value = if y % 19 < 6 || mark == 0 {
                250
            } else {
                mark as u8 * 24
            };
            pixel.copy_from_slice(&[value, value, value / 2, 255]);
        }
        stream.write_all(&row)?;
    }
    stream.finish()?;
    writer.finish()?;
    eprintln!(
        "Synthetic RGBA {width}x{height}: {} bytes, peak {} MiB",
        buffer.len(),
        peak_mib()
    );
    let image = Image::from_bytes(buffer)?;
    let digest = Sha256::digest(&image.data).into();
    tauri::async_runtime::block_on(async {
        let id = db
            .run(move |conn| original::store(conn, &image, digest))
            .await?;
        let mut cache = ImageCache::open(&disk);
        for profile in [Rendition::Inline(2048), Rendition::Preview] {
            let before = Instant::now();
            let image = load(&db, &cache, id, profile).await?.unwrap();
            eprintln!(
                "{profile:?}: {:?}, {} bytes, peak {} MiB",
                before.elapsed(),
                image.data.len(),
                peak_mib()
            );
        }
        for pass in ["stream", "disk", "memory"] {
            if pass == "disk" {
                assert!(disk.exists(), "not enough disk space for the cache");
                cache = ImageCache::open(&disk);
            }
            let mut times = Vec::new();
            let mut bytes = 0;
            for index in 0..height.div_ceil(tiles::HEIGHT) {
                let before = Instant::now();
                let image = load(&db, &cache, id, Rendition::Tile(index))
                    .await?
                    .unwrap();
                times.push(before.elapsed());
                bytes += image.data.len();
            }
            times.sort_unstable();
            eprintln!(
                "{pass} n={} p50={:?} p95={:?} bytes={} peak={} MiB",
                times.len(),
                times[14],
                times[28],
                bytes,
                peak_mib()
            );
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}
