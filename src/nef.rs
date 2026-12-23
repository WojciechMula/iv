//! Reads the JPEG images stored in Nikon NEF raw files.
//!
//! A NEF file is a TIFF file. The first directory has the orientation and points
//! to subdirectories, some of which describe a JPEG image: the full size one and
//! smaller previews.

use std::io::{self, Read, Seek, SeekFrom};

use crate::raw::{invalid, read_at, rotated};

const ORIENTATION_TAG: u16 = 0x0112;
const SUB_DIRECTORIES_TAG: u16 = 0x014a;
const JPEG_OFFSET_TAG: u16 = 0x0201;
const JPEG_SIZE_TAG: u16 = 0x0202;

const SHORT: u16 = 3;

/// Guard against damaged files which declare a lot of subdirectories.
const MAX_SUB_DIRECTORIES: u32 = 16;

#[derive(Clone, Copy)]
struct Order {
    little: bool,
}

impl Order {
    fn u16(self, data: &[u8]) -> u16 {
        let bytes = [data[0], data[1]];
        if self.little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    }

    fn u32(self, data: &[u8]) -> u32 {
        let bytes = [data[0], data[1], data[2], data[3]];
        if self.little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    }
}

struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    value: [u8; 4],
}

impl Entry {
    /// The value of an entry holding a single number.
    fn number(&self, order: Order) -> u32 {
        match self.kind {
            SHORT => order.u16(&self.value).into(),
            _ => order.u32(&self.value),
        }
    }
}

fn directory(file: &mut (impl Read + Seek), order: Order, offset: u32) -> io::Result<Vec<Entry>> {
    let count = order.u16(&read_at(file, offset.into(), 2)?);
    let data = read_at(file, u64::from(offset) + 2, 12 * u64::from(count))?;

    Ok(data
        .as_chunks::<12>()
        .0
        .iter()
        .map(|entry| Entry {
            tag: order.u16(entry),
            kind: order.u16(&entry[2..]),
            count: order.u32(&entry[4..]),
            value: [entry[8], entry[9], entry[10], entry[11]],
        })
        .collect())
}

struct Contents {
    orientation: Option<u16>,
    /// Offsets and sizes of the JPEG images.
    images: Vec<(u32, u32)>,
}

fn contents(file: &mut (impl Read + Seek)) -> io::Result<Contents> {
    file.seek(SeekFrom::Start(0))?;
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    let order = match &header[..4] {
        b"II*\0" => Order { little: true },
        b"MM\0*" => Order { little: false },
        _ => return Err(invalid("not a TIFF file")),
    };

    let main = directory(file, order, order.u32(&header[4..]))?;
    let find = |entries: &[Entry], tag| {
        entries
            .iter()
            .find(|entry| entry.tag == tag)
            .map(|entry| entry.number(order))
    };
    let orientation = find(&main, ORIENTATION_TAG).and_then(|value| value.try_into().ok());

    let subdirectories = match main.iter().find(|entry| entry.tag == SUB_DIRECTORIES_TAG) {
        None => Vec::new(),
        Some(entry) if entry.count == 1 => vec![entry.number(order)],
        Some(entry) => {
            let size = 4 * u64::from(entry.count.min(MAX_SUB_DIRECTORIES));
            read_at(file, order.u32(&entry.value).into(), size)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|offset| order.u32(offset))
                .collect()
        }
    };

    let mut images = Vec::new();
    for offset in subdirectories {
        let entries = directory(file, order, offset)?;
        if let (Some(start), Some(size)) = (
            find(&entries, JPEG_OFFSET_TAG),
            find(&entries, JPEG_SIZE_TAG),
        ) {
            images.push((start, size));
        }
    }

    Ok(Contents {
        orientation,
        images,
    })
}

fn extract(file: &mut (impl Read + Seek), preview: bool) -> io::Result<Vec<u8>> {
    let contents = contents(file)?;
    let size = |&&(_, size): &&(u32, u32)| size;
    let images = contents.images.iter();
    // The smaller the image, the fewer bytes it takes.
    let image = if preview {
        images.min_by_key(size)
    } else {
        images.max_by_key(size)
    };
    let &(offset, size) = image.ok_or_else(|| invalid("no JPEG image"))?;

    rotated(
        read_at(file, offset.into(), size.into())?,
        contents.orientation,
    )
}

/// Returns the full size JPEG image, with the orientation of the raw file.
pub fn read_jpeg(file: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
    extract(file, false)
}

/// Returns the smallest JPEG image, with the orientation of the raw file.
pub fn read_preview(file: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
    extract(file, true)
}

#[cfg(test)]
mod test {
    use super::*;
    use std::io::Cursor;

    const FULL: [u8; 8] = [0xff, 0xd8, 1, 2, 3, 4, 0xff, 0xd9];
    const SMALL: [u8; 6] = [0xff, 0xd8, 5, 6, 0xff, 0xd9];

    /// A minimal file with two subdirectories, holding `SMALL` and `FULL`.
    fn nef(little: bool) -> Vec<u8> {
        let short = |value: u16| {
            if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let long = |value: u32| {
            if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let entry = |tag, kind, count, value: [u8; 4]| {
            [&short(tag)[..], &short(kind), &long(count), &value].concat()
        };
        let number = |tag, value| entry(tag, 4, 1, long(value));
        let [a, b] = short(6);

        // The header, the first directory at 8, offsets of the subdirectories
        // at 38, the subdirectories at 46 and 76, the images at 106.
        let mut file = if little { b"II*\0" } else { b"MM\0*" }.to_vec();
        file.extend(long(8));
        file.extend(short(2));
        file.extend(entry(ORIENTATION_TAG, SHORT, 1, [a, b, 0, 0]));
        file.extend(entry(SUB_DIRECTORIES_TAG, 4, 2, long(38)));
        file.extend(long(0));
        file.extend(long(46));
        file.extend(long(76));
        for (offset, size) in [(106, SMALL.len()), (106 + SMALL.len(), FULL.len())] {
            file.extend(short(2));
            file.extend(number(JPEG_OFFSET_TAG, offset as u32));
            file.extend(number(JPEG_SIZE_TAG, size as u32));
            file.extend(long(0));
        }
        file.extend(SMALL);
        file.extend(FULL);

        file
    }

    #[test]
    fn images_are_extracted_and_rotated() {
        for little in [true, false] {
            let file = nef(little);
            let full = read_jpeg(&mut Cursor::new(&file)).unwrap();
            let small = read_preview(&mut Cursor::new(&file)).unwrap();

            // With the orientation segment after the start marker.
            assert!(full.ends_with(&FULL[2..]) && full.len() > FULL.len());
            assert!(small.ends_with(&SMALL[2..]) && small.len() > SMALL.len());
            assert_eq!(
                contents(&mut Cursor::new(&file)).unwrap().orientation,
                Some(6)
            );
        }
    }

    #[test]
    fn damaged_files_are_rejected() {
        let file = nef(true);

        for length in 0..file.len() {
            assert!(read_jpeg(&mut Cursor::new(&file[..length])).is_err());
        }
    }
}
