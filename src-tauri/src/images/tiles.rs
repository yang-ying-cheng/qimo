//! A non-interlaced PNG can be read one row at a time. Keep one active
//! decoder, its sliding window and a small compressed input buffer. Completed
//! strips share the ordinary preview cache, including its eviction budget.
use super::{
    codec::Dimensions, original::BlobReader, Database, DbResult, Details, Image, Original, MIB,
};
use png::{Compression, Decoder, Encoder, Limits, Reader, Transformations};
use std::{
    io::{BufRead, BufReader, Cursor, Seek, Write},
    sync::Mutex,
};

pub(super) const HEIGHT: u32 = 2048;
pub(super) const MAX_TILES: u32 = 131_072 / HEIGHT;

fn decoder<R: BufRead + Seek>(input: R) -> DbResult<Reader<R>> {
    let mut decoder = Decoder::new(input);
    decoder.set_limits(Limits { bytes: 8 * MIB });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    let header = decoder.read_header_info()?;
    Dimensions::checked(header.width, header.height)?;
    Ok(decoder.read_info()?)
}

fn supported(header: &png::Info<'_>) -> bool {
    header.height > 8192
        && header.width <= 4096
        && !header.interlaced
        && header.animation_control.is_none()
        && header.exif_metadata.is_none()
}

pub(super) fn tile_height(image: &Image<impl AsRef<[u8]>>, size: Dimensions) -> Option<u32> {
    if image.mime != "image/png" || size.height <= 8192 || size.width > 4096 {
        return None;
    }
    let reader = decoder(Cursor::new(image.data.as_ref())).ok()?;
    supported(reader.info()).then_some(HEIGHT)
}

/// On a cold metadata-only request, stop at the first image-data chunk.
/// Leave orientation-sensitive PNGs to ImageIO.
pub(super) fn metadata(db: Database, source: Original) -> Option<Details> {
    if !source.png || source.length > super::MAX_SOURCE {
        return None;
    }
    let blob = BlobReader::new(db, source);
    let png = decoder(BufReader::with_capacity(64 * 1024, blob)).ok()?;
    let header = png.info();
    header.exif_metadata.is_none().then(|| Details {
        width: header.width,
        height: header.height,
        tile_height: supported(header).then_some(HEIGHT),
    })
}

pub(super) struct Progress {
    source: Original,
    png: Reader<BufReader<BlobReader>>,
    row: u32,
}

impl Progress {
    pub(super) fn open(db: Database, source: Original) -> DbResult<Self> {
        let blob = BlobReader::new(db, source);
        let png = decoder(BufReader::with_capacity(MIB, blob))?;
        if !supported(png.info()) {
            return Err("此图片不支持分块预览".into());
        }
        Ok(Self {
            source,
            png,
            row: 0,
        })
    }

    fn render(&mut self, index: u32) -> DbResult<(Image, Details)> {
        let start = index.checked_mul(HEIGHT).ok_or("分块序号无效")?;
        let header = self.png.info();
        if start >= header.height {
            return Err("分块超出图片范围".into());
        }
        let details = Details {
            width: header.width,
            height: header.height,
            tile_height: Some(HEIGHT),
        };
        let rows = HEIGHT.min(header.height - start);

        // Jumps must advance the DEFLATE stream, but skipped rows need no
        // output buffer, re-encoding, database writes or WebKit requests.
        while self.row < start {
            self.png.next_row()?.ok_or("图片数据不完整")?;
            self.row += 1;
        }
        Ok((
            Image {
                mime: "image/png".into(),
                data: self.read_rows(rows, 0, &mut Vec::new())?,
            },
            details,
        ))
    }

    /// OCR keeps a small overlap so it can recognize lines on strip boundaries
    /// without rewinding DEFLATE. Preview strips pass zero and store no rows.
    pub(super) fn read_rows(
        &mut self,
        rows: u32,
        overlap: u32,
        carry: &mut Vec<u8>,
    ) -> DbResult<Vec<u8>> {
        let mut data = Vec::new();
        let mut encoder = Encoder::new(&mut data, self.png.info().width, rows);
        let (color, depth) = self.png.output_color_type();
        encoder.set_color(color);
        encoder.set_depth(depth);
        encoder.set_compression(Compression::Fast);
        let mut writer = encoder.write_header()?;
        let mut stream = writer.stream_writer()?;
        let prefix = if carry.is_empty() { 0 } else { overlap };
        stream.write_all(carry)?;
        carry.clear();
        for index in prefix..rows {
            let row = self.png.next_row()?.ok_or("图片数据不完整")?;
            stream.write_all(row.data())?;
            if index >= rows - overlap {
                carry.extend_from_slice(row.data());
            }
            self.row += 1;
        }
        stream.finish()?;
        writer.finish()?;
        Ok(data)
    }
}

#[derive(Default)]
pub(super) struct Tiles(Mutex<Option<Progress>>);

impl Tiles {
    pub fn render(&self, db: Database, source: Original, index: u32) -> DbResult<(Image, Details)> {
        if !source.png || source.length > super::MAX_SOURCE || index >= MAX_TILES {
            return Err("图片分块无效".into());
        }
        let mut active = self.0.lock().map_err(|_| "无法读取图片分块")?;
        // An uncached backward jump requires another DEFLATE pass. Keep the
        // forward cursor intact if a late request arrives out of order.
        if active
            .as_ref()
            .is_some_and(|p| p.source == source && p.row > index * HEIGHT)
        {
            return Progress::open(db, source)?.render(index);
        }
        let mut progress = match active.take() {
            Some(existing) if existing.source == source => existing,
            _ => Progress::open(db, source)?,
        };
        let image = progress.render(index)?;
        if progress.row < progress.png.info().height {
            *active = Some(progress);
        }
        Ok(image)
    }
}
