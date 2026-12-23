//! Shows the JPEG images stored in raw files.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::task::Poll;

use egui::load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError};
use egui::mutex::Mutex;

use crate::cr3;
use crate::nef;

/// Schemes of URIs handled by `RawLoader`, followed by a path.
pub const SCHEME: &str = "raw://";
pub const PREVIEW_SCHEME: &str = "raw-preview://";

/// Extensions of the supported raw files, in lowercase.
pub const EXTENSIONS: [&str; 2] = ["cr3", "nef"];

/// Guard against damaged files which declare huge sizes.
const MAX_SIZE: u64 = 256 * 1024 * 1024;

pub fn read_at(file: &mut (impl Read + Seek), offset: u64, size: u64) -> io::Result<Vec<u8>> {
    if size > MAX_SIZE {
        return Err(invalid("too large"));
    }

    file.seek(SeekFrom::Start(offset))?;
    let mut data = vec![0; size as usize];
    file.read_exact(&mut data)?;

    Ok(data)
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

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Checks that it's a JPEG image and adds the orientation of the raw file.
pub fn rotated(mut jpeg: Vec<u8>, orientation: Option<u16>) -> io::Result<Vec<u8>> {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Err(invalid("not a JPEG image"));
    }
    if let Some(orientation) = orientation {
        set_orientation(&mut jpeg, orientation);
    }

    Ok(jpeg)
}

/// Returns the full size JPEG image or the preview, depending on the extension.
fn extract(path: &Path, preview: bool) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let is_nef = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("nef"));

    match (is_nef, preview) {
        (true, true) => nef::read_preview(&mut file),
        (true, false) => nef::read_jpeg(&mut file),
        // Not every file has to have a preview.
        (false, true) => cr3::read_preview(&mut file).or_else(|_| cr3::read_jpeg(&mut file)),
        (false, false) => cr3::read_jpeg(&mut file),
    }
}

type Entry = Poll<Result<Arc<[u8]>, String>>;

/// Provides egui with images extracted from raw files, read in the background.
#[derive(Default)]
pub struct RawLoader {
    cache: Arc<Mutex<HashMap<String, Entry>>>,
}

impl BytesLoader for RawLoader {
    fn id(&self) -> &str {
        egui::generate_loader_id!(RawLoader)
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
                    let result = extract(&path, preview)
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
