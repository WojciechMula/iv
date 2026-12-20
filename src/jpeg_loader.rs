//! Decodes JPEG images straight into egui's pixels.
//!
//! The loader of `egui_extras` decodes into RGB, converts that to RGBA and then
//! once more to egui's pixels: two more passes over the whole image, each
//! with a buffer of its own. Here the decoder writes the pixels directly, which
//! takes half the time with images of 20 megapixels.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::task::Poll;

use egui::load::{BytesPoll, ImageLoadResult, ImageLoader, ImagePoll, LoadError, SizeHint};
use egui::{Color32, ColorImage};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::cr3;

type Entry = Poll<Result<Arc<ColorImage>, String>>;

/// Gives egui JPEG images, decoded in the background. Other formats, also
/// JPEG ones which this decoder can't handle, are left to the other loaders.
#[derive(Default)]
pub struct JpegLoader {
    cache: Arc<Mutex<HashMap<String, Entry>>>,
}

/// Can the URI point to a JPEG image?
fn is_jpeg_uri(uri: &str) -> bool {
    match uri.strip_prefix("file://") {
        Some(path) => {
            let lowercase = path.to_lowercase();
            lowercase.ends_with(".jpg") || lowercase.ends_with(".jpeg")
        }
        None => uri.starts_with(cr3::SCHEME) || uri.starts_with(cr3::PREVIEW_SCHEME),
    }
}

impl ImageLoader for JpegLoader {
    fn id(&self) -> &str {
        egui::generate_loader_id!(JpegLoader)
    }

    fn load(&self, ctx: &egui::Context, uri: &str, _: SizeHint) -> ImageLoadResult {
        if !is_jpeg_uri(uri) {
            return Err(LoadError::NotSupported);
        }

        let mut cache = self.cache.lock().unwrap();
        match cache.get(uri) {
            Some(Poll::Ready(Ok(image))) => {
                return Ok(ImagePoll::Ready {
                    image: image.clone(),
                });
            }
            Some(Poll::Ready(Err(_))) => return Err(LoadError::NotSupported),
            Some(Poll::Pending) => return Ok(ImagePoll::Pending { size: None }),
            None => (),
        }

        let bytes = match ctx.try_load_bytes(uri)? {
            BytesPoll::Ready { bytes, .. } => bytes,
            BytesPoll::Pending { size } => return Ok(ImagePoll::Pending { size }),
        };

        cache.insert(uri.to_owned(), Poll::Pending);
        drop(cache);

        let cache = Arc::clone(&self.cache);
        let uri = uri.to_owned();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = decode(&bytes).map(Arc::new);
            // Unless forgotten in the meantime.
            if let Some(entry) = cache.lock().unwrap().get_mut(&uri) {
                *entry = Poll::Ready(result);
            }
            ctx.request_repaint();
        });

        Ok(ImagePoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        self.cache.lock().unwrap().remove(uri);
    }

    fn forget_all(&self) {
        self.cache.lock().unwrap().clear();
    }

    fn byte_size(&self) -> usize {
        self.cache
            .lock()
            .unwrap()
            .values()
            .map(|entry| match entry {
                Poll::Ready(Ok(image)) => image.pixels.len() * size_of::<Color32>(),
                _ => 0,
            })
            .sum()
    }
}

/// Decodes the image and turns it as the EXIF data says.
fn decode(jpeg: &[u8]) -> Result<ColorImage, String> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    decoder.decode_headers().map_err(|err| err.to_string())?;
    let info = decoder.info().ok_or("no image information")?;
    let size = [usize::from(info.width), usize::from(info.height)];

    // The decoder fills all the pixels, which are opaque.
    let mut pixels = vec![Color32::TRANSPARENT; size[0] * size[1]];
    decoder
        .decode_into(bytemuck::cast_slice_mut(&mut pixels))
        .map_err(|err| err.to_string())?;

    Ok(oriented(ColorImage::new(size, pixels), orientation(jpeg)))
}

/// EXIF orientation of the image, 1 (as it is) if there's none.
fn orientation(jpeg: &[u8]) -> u16 {
    let mut at = 2;
    while let Some(&[0xff, marker, high, low]) = jpeg.get(at..at + 4) {
        // The data of the image follows.
        if marker == 0xda {
            break;
        }
        let end = at + 2 + usize::from(u16::from_be_bytes([high, low]));
        let Some(segment) = jpeg.get(at + 4..end) else {
            break;
        };
        if marker == 0xe1
            && let Some(tiff) = segment.strip_prefix(b"Exif\0\0")
        {
            return tiff_orientation(tiff).unwrap_or(1);
        }
        at = end;
    }

    1
}

fn tiff_orientation(tiff: &[u8]) -> Option<u16> {
    let little = tiff.get(..2)? == b"II";
    let short = |at: usize| -> Option<u16> {
        let bytes = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let long = |at: usize| -> Option<usize> {
        let bytes = tiff.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
        .ok()
    };

    let directory = long(4)?;
    (0..usize::from(short(directory)?)).find_map(|index| {
        let entry = directory + 2 + index * 12;
        if short(entry)? == 0x0112 {
            short(entry + 8)
        } else {
            None
        }
    })
}

/// Turns and flips the image so it's shown upright; `orientation` is the EXIF value.
fn oriented(image: ColorImage, orientation: u16) -> ColorImage {
    if !(2..=8).contains(&orientation) {
        return image;
    }

    let [width, height] = image.size;
    // Whether the sides are swapped.
    let transposed = orientation >= 5;
    let size = if transposed {
        [height, width]
    } else {
        [width, height]
    };

    // The position in the source of the pixel at (x, y) of the result.
    let source = |x: usize, y: usize| -> usize {
        let (sx, sy) = match orientation {
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (y, height - 1 - x),
            7 => (width - 1 - y, height - 1 - x),
            _ => (width - 1 - y, x),
        };
        sy * width + sx
    };

    let mut pixels = vec![Color32::TRANSPARENT; size[0] * size[1]];
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let rows = size[1].div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (index, part) in pixels.chunks_mut(rows * size[0]).enumerate() {
            let (source, image) = (&source, &image);
            scope.spawn(move || {
                for (n, pixel) in part.iter_mut().enumerate() {
                    let (x, y) = (n % size[0], index * rows + n / size[0]);
                    *pixel = image.pixels[source(x, y)];
                }
            });
        }
    });

    ColorImage::new(size, pixels)
}

#[cfg(test)]
mod test {
    use super::*;
    use image::ExtendedColorType;
    use image::codecs::jpeg::JpegEncoder;

    /// A JPEG image of a gradient with an uneven size, with the orientation if given.
    fn jpeg(orientation: Option<u16>) -> Vec<u8> {
        let (width, height) = (37u32, 21u32);
        let rgb: Vec<u8> = (0..width * height)
            .flat_map(|n| {
                [
                    (n % width * 6) as u8,
                    (n / width * 11) as u8,
                    (n % 251) as u8,
                ]
            })
            .collect();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode(&rgb, width, height, ExtendedColorType::Rgb8)
            .unwrap();

        if let Some(orientation) = orientation {
            let [low, high] = orientation.to_le_bytes();
            #[rustfmt::skip]
            let segment = [
                0xff, 0xe1, 0, 34,
                b'E', b'x', b'i', b'f', 0, 0,
                b'I', b'I', 42, 0, 8, 0, 0, 0,
                1, 0,
                0x12, 0x01, 3, 0, 1, 0, 0, 0, low, high, 0, 0,
                0, 0, 0, 0,
            ];
            jpeg.splice(2..2, segment);
        }
        jpeg
    }

    #[test]
    fn pixels_are_the_same_as_in_the_stock_loader() {
        for orientation in [
            None,
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            Some(5),
            Some(6),
            Some(7),
            Some(8),
        ] {
            let jpeg = jpeg(orientation);
            let ours = decode(&jpeg).unwrap();
            let stock = egui_extras::image::load_image_bytes(&jpeg).unwrap();

            assert_eq!(ours.size, stock.size, "orientation {orientation:?}");
            assert!(ours.pixels == stock.pixels, "orientation {orientation:?}");
        }
    }

    #[test]
    fn sides_are_swapped_for_a_quarter_turn() {
        assert_eq!(decode(&jpeg(Some(1))).unwrap().size, [37, 21]);
        assert_eq!(decode(&jpeg(Some(6))).unwrap().size, [21, 37]);
    }

    #[test]
    fn orientation_is_read_in_both_byte_orders() {
        assert_eq!(orientation(&jpeg(None)), 1);
        assert_eq!(orientation(&jpeg(Some(8))), 8);

        let mut big_endian = jpeg(Some(6));
        // Byte order mark, magic number, offset of the directory, entry count,
        // then tag, type, count and value of the entry.
        let tiff = 2 + 4 + 6;
        big_endian[tiff..tiff + 8].copy_from_slice(&[b'M', b'M', 0, 42, 0, 0, 0, 8]);
        big_endian[tiff + 8..tiff + 10].copy_from_slice(&[0, 1]);
        big_endian[tiff + 10..tiff + 22]
            .copy_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]);
        assert_eq!(orientation(&big_endian), 6);
    }

    #[test]
    fn broken_data_is_an_error() {
        assert!(decode(b"\xff\xd8\xff\xe1\x00").is_err());
        assert!(decode(&jpeg(None)[..100]).is_err());
    }

    #[test]
    fn only_jpeg_uris_are_taken() {
        assert!(is_jpeg_uri("file:///a/b.JPG"));
        assert!(is_jpeg_uri("file:///a/b.jpeg"));
        assert!(is_jpeg_uri("cr3:///a/b.CR3"));
        assert!(is_jpeg_uri("cr3-preview:///a/b.CR3"));
        assert!(!is_jpeg_uri("file:///a/b.png"));
        assert!(!is_jpeg_uri("https://a/b.jpg"));
    }
}
