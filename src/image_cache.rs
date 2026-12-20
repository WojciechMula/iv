//! Keeps the memory taken by egui's image loaders within a limit.

use crate::jpeg_loader;

/// Images given to egui, in the order of their last use.
#[derive(Default)]
pub struct ImageCache {
    /// URIs, the most recently used last.
    used: Vec<String>,
}

impl ImageCache {
    /// Notes that the image is being displayed.
    pub fn used(&mut self, uri: String) {
        if self.used.last() != Some(&uri) {
            self.used.retain(|other| *other != uri);
            self.used.push(uri);
        }
    }

    pub fn contains(&self, uri: &str) -> bool {
        self.used.iter().any(|other| other == uri)
    }

    /// Forgets the least recently used images until the rest fits in `limit` bytes.
    /// The most recent one stays, however large it is.
    pub fn trim(&mut self, ctx: &egui::Context, limit: usize) {
        while self.used.len() > 1 && byte_size(ctx) > limit {
            let uri = self.used.remove(0);
            forget(ctx, &uri);
        }
    }
}

/// Loads the image ahead of its display. Loading is done in the background, so
/// call it again until it returns `true`: the image is ready, or can't be.
pub fn prefetch(ctx: &egui::Context, uri: &str) -> bool {
    // Animated images are displayed one frame at a time.
    let first_frame;
    let lowercase = uri.to_lowercase();
    let uri = if lowercase.ends_with(".gif") || lowercase.ends_with(".webp") {
        first_frame = format!("{uri}#0");
        &first_frame
    } else {
        uri
    };
    // Tiled images get textures when they are shown, only the pixels are needed.
    if jpeg_loader::is_tiled(uri) {
        let poll = ctx.try_load_image(uri, egui::SizeHint::default());
        return !matches!(poll, Ok(egui::load::ImagePoll::Pending { .. }));
    }

    let poll = ctx.try_load_texture(uri, Default::default(), egui::SizeHint::default());

    !matches!(poll, Ok(egui::load::TexturePoll::Pending { .. }))
}

/// Bytes held by all loaders: file contents, decoded pixels and textures.
pub fn byte_size(ctx: &egui::Context) -> usize {
    let loaders = ctx.loaders();
    let files: usize = loaders.bytes.lock().iter().map(|l| l.byte_size()).sum();
    let decoded: usize = loaders.image.lock().iter().map(|l| l.byte_size()).sum();
    let textures: usize = loaders.texture.lock().iter().map(|l| l.byte_size()).sum();

    files + decoded + textures
}

/// Releases everything kept for the image.
pub fn forget(ctx: &egui::Context, uri: &str) {
    // Animated images have a texture per frame, named "uri#frame", which
    // `forget_image` called with the plain URI leaves behind.
    let frames: Vec<String> = ctx
        .tex_manager()
        .read()
        .allocated()
        .filter(|(_, texture)| {
            texture
                .name
                .strip_prefix(uri)
                .and_then(|suffix| suffix.strip_prefix('#'))
                .is_some_and(|frame| frame.parse::<usize>().is_ok())
        })
        .map(|(_, texture)| texture.name.clone())
        .collect();

    for frame in frames {
        ctx.forget_image(&frame);
    }
    // Scaled images are made of the file loaded under its own URI.
    if let Some(source) = jpeg_loader::source_uri(uri) {
        ctx.forget_image(&source);
    }
    ctx.forget_image(uri);
}

#[cfg(test)]
mod test {
    use super::*;
    use std::path::Path;
    use std::time::Duration;

    /// Runs egui passes until the texture of the image is ready.
    fn load(ctx: &egui::Context, uri: &str) {
        for _ in 0..1000 {
            let mut ready = false;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                let poll =
                    ui.ctx()
                        .try_load_texture(uri, Default::default(), egui::SizeHint::default());
                ready = matches!(poll, Ok(egui::load::TexturePoll::Ready { .. }));
            });
            output.textures_delta.clear();

            if ready {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{uri} not loaded");
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        ctx
    }

    fn uri(dir: &Path, name: &str) -> String {
        format!("file://{}", dir.join(name).display())
    }

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("iv-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn oldest_images_are_forgotten() {
        let dir = test_dir("cache");
        let ctx = context();
        let mut cache = ImageCache::default();

        let uris: Vec<String> = ["a.png", "b.png", "c.png"]
            .iter()
            .map(|name| {
                image::RgbImage::new(100, 100).save(dir.join(name)).unwrap();
                uri(&dir, name)
            })
            .collect();

        load(&ctx, &uris[0]);
        let one = byte_size(&ctx);
        assert!(one > 2 * 100 * 100 * 4, "decoded and texture: {one}");

        for uri in &uris {
            load(&ctx, uri);
            cache.used(uri.clone());
        }
        // The first one is used again, so the second is now the oldest.
        cache.used(uris[0].clone());

        cache.trim(&ctx, 2 * one);
        assert_eq!(byte_size(&ctx), 2 * one);
        assert_eq!(cache.used, [uris[2].clone(), uris[0].clone()]);

        // The image on screen stays even above the limit.
        cache.trim(&ctx, 0);
        assert_eq!(byte_size(&ctx), one);
        assert_eq!(cache.used, [uris[0].clone()]);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn images_are_prefetched() {
        let dir = test_dir("prefetch");
        let ctx = context();
        image::RgbImage::new(100, 100)
            .save(dir.join("a.png"))
            .unwrap();
        let uri = uri(&dir, "a.png");

        let ready = (0..1000).any(|_| {
            let mut ready = false;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ready = prefetch(ui.ctx(), &uri);
            });
            output.textures_delta.clear();
            std::thread::sleep(Duration::from_millis(5));
            ready
        });
        assert!(ready);
        assert!(byte_size(&ctx) > 2 * 100 * 100 * 4);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn webp_is_prefetched_as_displayed() {
        let dir = test_dir("webp");
        let ctx = context();
        image::RgbImage::new(100, 100)
            .save(dir.join("a.WebP"))
            .unwrap();
        let uri = uri(&dir, "a.WebP");

        let ready = (0..1000).any(|_| {
            let mut ready = false;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ready = prefetch(ui.ctx(), &uri);
            });
            output.textures_delta.clear();
            std::thread::sleep(Duration::from_millis(5));
            ready
        });
        assert!(ready);
        let prefetched = byte_size(&ctx);

        // Displaying it takes no more memory: nothing is decoded again.
        load(&ctx, &format!("{uri}#0"));
        assert_eq!(byte_size(&ctx), prefetched);

        forget(&ctx, &uri);
        assert_eq!(byte_size(&ctx), 0);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn animation_frames_are_forgotten() {
        let dir = test_dir("gif");
        let ctx = context();

        let file = std::fs::File::create(dir.join("a.gif")).unwrap();
        let frame = image::Frame::new(image::RgbaImage::new(50, 50));
        image::codecs::gif::GifEncoder::new(file)
            .encode_frames([frame.clone(), frame])
            .unwrap();
        let uri = uri(&dir, "a.gif");

        load(&ctx, &format!("{uri}#0"));
        load(&ctx, &format!("{uri}#1"));
        assert!(byte_size(&ctx) > 0);

        forget(&ctx, &uri);
        assert_eq!(byte_size(&ctx), 0);

        std::fs::remove_dir_all(dir).unwrap();
    }
}
