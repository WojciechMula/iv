//! Decodes JPEG XL images with `jxl-oxide`, in the background.
//!
//! The image is converted to sRGB and turned as its header says. Images are
//! decoded whole, so a huge one hits the texture size limit, see `issues.md`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::task::Poll;

use egui::load::{BytesPoll, ImageLoadResult, ImageLoader, ImagePoll, LoadError, SizeHint};
use egui::{Color32, ColorImage};
use jxl_oxide::{EnumColourEncoding, JxlImage, RenderingIntent};

type Entry = Poll<Result<Arc<ColorImage>, String>>;

/// Gives egui JPEG XL images, for URIs of files with the `jxl` extension.
#[derive(Default)]
pub struct JxlLoader {
    cache: Arc<Mutex<HashMap<String, Entry>>>,
}

fn is_jxl_uri(uri: &str) -> bool {
    uri.starts_with("file://") && uri.to_lowercase().ends_with(".jxl")
}

impl ImageLoader for JxlLoader {
    fn id(&self) -> &str {
        egui::generate_loader_id!(JxlLoader)
    }

    fn load(&self, ctx: &egui::Context, uri: &str, _: SizeHint) -> ImageLoadResult {
        if !is_jxl_uri(uri) {
            return Err(LoadError::NotSupported);
        }

        let mut cache = self.cache.lock().unwrap();
        match cache.get(uri) {
            Some(Poll::Ready(Ok(image))) => {
                return Ok(ImagePoll::Ready {
                    image: image.clone(),
                });
            }
            Some(Poll::Ready(Err(err))) => return Err(LoadError::Loading(err.clone())),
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

/// Decodes the first frame of the image, in sRGB, turned as its header says.
fn decode(bytes: &[u8]) -> Result<ColorImage, String> {
    let mut image = JxlImage::builder()
        .read(bytes)
        .map_err(|err| err.to_string())?;

    // Wide gamut, HDR and CMYK images would look wrong otherwise.
    let intent = RenderingIntent::Relative;
    image.request_color_encoding(if image.pixel_format().is_grayscale() {
        EnumColourEncoding::gray_srgb(intent)
    } else {
        EnumColourEncoding::srgb(intent)
    });

    let render = image.render_frame(0).map_err(|err| err.to_string())?;
    let mut stream = render.stream();
    let (width, height) = (stream.width() as usize, stream.height() as usize);
    let channels = stream.channels() as usize;
    let mut samples = vec![0u8; width * height * channels];
    stream.write_to_buffer(&mut samples);

    // Gray, gray with alpha, RGB or RGBA; CMYK comes out as RGB(A) after the conversion.
    let pixels = match channels {
        1 => samples.iter().map(|&v| Color32::from_gray(v)).collect(),
        2 => samples
            .chunks_exact(2)
            .map(|p| Color32::from_rgba_unmultiplied(p[0], p[0], p[0], p[1]))
            .collect(),
        3 => samples
            .chunks_exact(3)
            .map(|p| Color32::from_rgb(p[0], p[1], p[2]))
            .collect(),
        4 => samples
            .chunks_exact(4)
            .map(|p| Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]))
            .collect(),
        n => return Err(format!("unexpected number of channels: {n}")),
    };

    Ok(ColorImage::new([width, height], pixels))
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn recognizes_uris() {
        assert!(is_jxl_uri("file:///a/b.jxl"));
        assert!(is_jxl_uri("file:///a/B.JXL"));
        assert!(!is_jxl_uri("file:///a/b.jpg"));
        assert!(!is_jxl_uri("jpeg-fit:///a/b.jxl"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"not an image").is_err());
    }
}
