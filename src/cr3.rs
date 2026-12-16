//! Shows the JPEG images stored in Canon CR3 raw files.
//!
//! A CR3 file is an ISO base media file: the `moov` box describes tracks, one
//! of which is a full size JPEG image, its data kept in the `mdat` box. A smaller
//! preview, much faster to decode, is kept in the `PRVW` box.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::task::Poll;

use egui::load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError};
use egui::mutex::Mutex;

/// Schemes of URIs handled by `Cr3Loader`, followed by a path.
pub const SCHEME: &str = "cr3://";
pub const PREVIEW_SCHEME: &str = "cr3-preview://";

/// Guard against damaged files which declare huge sizes.
const MAX_SIZE: u64 = 256 * 1024 * 1024;

/// Identifier of the `uuid` box with Canon metadata.
const CANON_UUID: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];

/// Identifier of the `uuid` box with the preview.
const PREVIEW_UUID: [u8; 16] = [
    0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16,
];

/// Size of a `CRAW` sample entry which precedes its child boxes.
const CRAW_HEADER: usize = 82;

const ORIENTATION_TAG: u16 = 0x0112;

/// Type and body size of the box starting in `header`, and the size of its header.
fn box_header(header: &[u8]) -> Option<([u8; 4], u64, usize)> {
    let size = u64::from(u32::from_be_bytes(header.get(..4)?.try_into().ok()?));
    let kind = header.get(4..8)?.try_into().ok()?;
    let (size, length) = if size == 1 {
        (u64::from_be_bytes(header.get(8..16)?.try_into().ok()?), 16)
    } else {
        (size, 8)
    };

    Some((kind, size.checked_sub(length as u64)?, length))
}

/// Child boxes stored in `data`, as pairs of type and body.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let (kind, size, length) = box_header(data)?;
        let end = length.checked_add(usize::try_from(size).ok()?)?;
        let body = data.get(length..end)?;
        data = &data[end..];

        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(other, _)| other == kind).map(|(_, b)| b)
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// Reads the body of the first top level box of the type, whose body starts
/// with `prefix`.
fn read_box(file: &mut (impl Read + Seek), wanted: &[u8; 4], prefix: &[u8]) -> io::Result<Vec<u8>> {
    let mut position = 0;
    loop {
        file.seek(SeekFrom::Start(position))?;
        let mut header = Vec::new();
        file.by_ref().take(16).read_to_end(&mut header)?;
        let (kind, size, length) = box_header(&header).ok_or_else(|| invalid("no such box"))?;

        if &kind == wanted {
            let body = position + length as u64;
            file.seek(SeekFrom::Start(body))?;
            let mut start = Vec::new();
            file.by_ref()
                .take(prefix.len() as u64)
                .read_to_end(&mut start)?;
            if start == prefix {
                return read_at(file, body, size);
            }
        }
        position = position
            .checked_add(length as u64)
            .and_then(|position| position.checked_add(size))
            .ok_or_else(|| invalid("wrong box size"))?;
    }
}

fn read_at(file: &mut (impl Read + Seek), offset: u64, size: u64) -> io::Result<Vec<u8>> {
    if size > MAX_SIZE {
        return Err(invalid("too large"));
    }

    file.seek(SeekFrom::Start(offset))?;
    let mut data = vec![0; size as usize];
    file.read_exact(&mut data)?;

    Ok(data)
}

/// Offset and size of the JPEG image, if the track holds one.
fn jpeg_track(track: &[u8]) -> Option<(u64, u64)> {
    let table = child(child(child(track, b"mdia")?, b"minf")?, b"stbl")?;

    // Version, flags and the number of entries precede the entries.
    let entry = child(child(table, b"stsd")?.get(8..)?, b"CRAW")?;
    child(entry.get(CRAW_HEADER..)?, b"JPEG")?;

    // A size common to all samples, or a list of sizes; there is one sample.
    let sizes = child(table, b"stsz")?;
    let size = match be32(sizes, 4)? {
        0 => be32(sizes, 12)?,
        size => size,
    };
    let offset = child(table, b"co64")?.get(8..16)?;

    Some((u64::from_be_bytes(offset.try_into().ok()?), size.into()))
}

/// The EXIF orientation, from the TIFF structure in the `CMT1` box.
fn orientation(moov: &[u8]) -> Option<u16> {
    let canon = boxes(moov)
        .find(|(kind, body)| kind == b"uuid" && body.starts_with(&CANON_UUID))?
        .1;
    let tiff = child(&canon[CANON_UUID.len()..], b"CMT1")?;

    let little = tiff.starts_with(b"II");
    let u16_at = |at: usize| {
        let bytes = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let bytes = tiff.get(4..8)?.try_into().ok()?;
    let directory = if little {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    } as usize;

    (0..usize::from(u16_at(directory)?))
        .map(|index| directory + 2 + 12 * index)
        .find(|&entry| u16_at(entry) == Some(ORIENTATION_TAG))
        .and_then(|entry| u16_at(entry + 8))
}

/// Puts an EXIF segment with the orientation right after the JPEG start marker.
fn set_orientation(jpeg: &mut Vec<u8>, orientation: u16) {
    let [low, high] = orientation.to_le_bytes();
    #[rustfmt::skip]
    let segment = [
        0xff, 0xe1, 0, 34, // APP1 and its length
        b'E', b'x', b'i', b'f', 0, 0,
        b'I', b'I', 42, 0, 8, 0, 0, 0, // TIFF header
        1, 0, // one entry: tag, type (short), count, value
        0x12, 0x01, 3, 0, 1, 0, 0, 0, low, high, 0, 0,
        0, 0, 0, 0, // no next directory
    ];
    jpeg.splice(2..2, segment);
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Returns the full size JPEG image, with the orientation of the raw file.
fn read_jpeg(file: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
    let moov = read_box(file, b"moov", &[])?;
    let (offset, size) = boxes(&moov)
        .filter(|(kind, _)| kind == b"trak")
        .find_map(|(_, track)| jpeg_track(track))
        .ok_or_else(|| invalid("no JPEG image"))?;

    let jpeg = read_at(file, offset, size)?;
    rotated(jpeg, &moov)
}

/// Returns the preview, with the orientation of the raw file.
fn read_preview(file: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
    let moov = read_box(file, b"moov", &[])?;
    let data = read_box(file, b"uuid", &PREVIEW_UUID)?;
    let jpeg = preview_jpeg(&data).ok_or_else(|| invalid("no preview"))?;

    rotated(jpeg.to_vec(), &moov)
}

/// The JPEG image in the body of the `uuid` box with the preview.
fn preview_jpeg(data: &[u8]) -> Option<&[u8]> {
    // The identifier and eight more bytes precede the box.
    let preview = child(data.get(PREVIEW_UUID.len() + 8..)?, b"PRVW")?;
    let size = usize::try_from(be32(preview, 12)?).ok()?;

    preview.get(16..16usize.checked_add(size)?)
}

/// Checks that it's a JPEG image and adds the orientation of the raw file.
fn rotated(mut jpeg: Vec<u8>, moov: &[u8]) -> io::Result<Vec<u8>> {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Err(invalid("not a JPEG image"));
    }
    if let Some(orientation) = orientation(moov) {
        set_orientation(&mut jpeg, orientation);
    }

    Ok(jpeg)
}

type Entry = Poll<Result<Arc<[u8]>, String>>;

/// Provides egui with images extracted from CR3 files, read in the background.
#[derive(Default)]
pub struct Cr3Loader {
    cache: Arc<Mutex<HashMap<String, Entry>>>,
}

impl BytesLoader for Cr3Loader {
    fn id(&self) -> &str {
        egui::generate_loader_id!(Cr3Loader)
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        let (path, preview) = if let Some(path) = uri.strip_prefix(SCHEME) {
            (path, false)
        } else if let Some(path) = uri.strip_prefix(PREVIEW_SCHEME) {
            (path, true)
        } else {
            return Err(LoadError::NotSupported);
        };

        let mut cache = self.cache.lock();
        match cache.get(uri) {
            Some(Poll::Ready(Ok(bytes))) => Ok(BytesPoll::Ready {
                size: None,
                bytes: Bytes::Shared(bytes.clone()),
                mime: Some("image/jpeg".to_owned()),
            }),
            Some(Poll::Ready(Err(err))) => Err(LoadError::Loading(err.clone())),
            Some(Poll::Pending) => Ok(BytesPoll::Pending { size: None }),
            None => {
                cache.insert(uri.to_owned(), Poll::Pending);
                drop(cache);

                let path = Path::new(path).to_owned();
                let uri = uri.to_owned();
                let cache = Arc::clone(&self.cache);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = File::open(&path)
                        .and_then(|mut file| {
                            if preview {
                                // Not every file has to have one.
                                read_preview(&mut file).or_else(|_| read_jpeg(&mut file))
                            } else {
                                read_jpeg(&mut file)
                            }
                        })
                        .map(Arc::from)
                        .map_err(|err| format!("{}: {err}", path.display()));

                    // Unless forgotten in the meantime.
                    if let Some(entry) = cache.lock().get_mut(&uri) {
                        *entry = Poll::Ready(result);
                    }
                    ctx.request_repaint();
                });

                Ok(BytesPoll::Pending { size: None })
            }
        }
    }

    fn forget(&self, uri: &str) {
        self.cache.lock().remove(uri);
    }

    fn forget_all(&self) {
        self.cache.lock().clear();
    }

    fn byte_size(&self) -> usize {
        self.cache
            .lock()
            .values()
            .map(|entry| match entry {
                Poll::Ready(Ok(bytes)) => bytes.len(),
                Poll::Ready(Err(err)) => err.len(),
                Poll::Pending => 0,
            })
            .sum()
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::io::Cursor;

    fn boxed(kind: &str, parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        let size = (body.len() as u32 + 8).to_be_bytes();
        [&size[..], kind.as_bytes(), &body].concat()
    }

    /// A minimal file with one track holding `jpeg`.
    fn cr3(jpeg: &[u8], orientation: u8) -> Vec<u8> {
        #[rustfmt::skip]
        let tiff = [
            b'I', b'I', 42, 0, 8, 0, 0, 0,
            1, 0,
            0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0,
        ];
        let canon = boxed("uuid", &[&CANON_UUID, &boxed("CMT1", &[&tiff])]);
        let entry = boxed("CRAW", &[&[0; CRAW_HEADER], &boxed("JPEG", &[&[0; 4]])]);
        let movie = |offset: u64| {
            let size = (jpeg.len() as u32).to_be_bytes();
            let table = boxed(
                "stbl",
                &[
                    &boxed("stsd", &[&[0; 8], &entry]),
                    &boxed("stsz", &[&[0; 8], &1u32.to_be_bytes(), &size]),
                    &boxed("co64", &[&[0; 8], &offset.to_be_bytes()]),
                ],
            );
            let track = boxed("trak", &[&boxed("mdia", &[&boxed("minf", &[&table])])]);
            [boxed("ftyp", &[b"crx "]), boxed("moov", &[&canon, &track])].concat()
        };
        let offset = movie(0).len() as u64 + 8;

        [movie(offset), boxed("mdat", &[jpeg])].concat()
    }

    #[test]
    fn extracted_jpeg_is_rotated() {
        let mut jpeg = Vec::new();
        image::RgbImage::new(16, 8)
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();

        let extracted = read_jpeg(&mut Cursor::new(cr3(&jpeg, 6))).unwrap();

        let mut decoder =
            image::codecs::jpeg::JpegDecoder::new(Cursor::new(&extracted[..])).unwrap();
        let orientation = image::ImageDecoder::orientation(&mut decoder).unwrap();
        assert_eq!(orientation, image::metadata::Orientation::Rotate90);
    }

    #[test]
    fn preview_is_extracted() {
        let jpeg = [0xff, 0xd8, 1, 2, 0xff, 0xd9];
        let size = (jpeg.len() as u32).to_be_bytes();
        let preview = boxed("PRVW", &[&[0; 12], &size, &jpeg]);
        let uuid = boxed("uuid", &[&PREVIEW_UUID, &[0; 8], &preview]);
        let file = [cr3(&[0xff, 0xd8, 0xff, 0xd9], 6), uuid].concat();

        let extracted = read_preview(&mut Cursor::new(&file)).unwrap();
        // With the orientation segment after the start marker.
        assert!(extracted.ends_with(&jpeg[2..]));
        assert!(extracted.len() > jpeg.len());

        let without = cr3(&[0xff, 0xd8, 0xff, 0xd9], 1);
        assert!(read_preview(&mut Cursor::new(&without)).is_err());

        for length in 0..file.len() {
            assert!(read_preview(&mut Cursor::new(&file[..length])).is_err());
        }
    }

    #[test]
    fn damaged_files_are_rejected() {
        let file = cr3(&[0xff, 0xd8, 0xff, 0xd9], 1);
        assert!(read_jpeg(&mut Cursor::new(&file)).is_ok());

        for length in 0..file.len() {
            assert!(read_jpeg(&mut Cursor::new(&file[..length])).is_err());
        }
    }
}
