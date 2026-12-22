# Known issues

## egui panics on images larger than the maximum texture size

An image wider or taller than the maximum texture side of the GPU (typically
8192 or 16384 pixels), such as a large panorama, can't be uploaded as a texture.

In a debug build `Context::load_texture` panics (egui 0.37.0):

    Texture "file:///.../0.jpg" has size 4000x3000, but the maximum texture side is 2048

The message comes from a headless test, where the limit is 2048.

The check is a `debug_assert!`, so release builds skip it. What the renderer
does then has not been tested.

Possible fix: scale such images down while decoding, to at most
`ctx.input(|i| i.max_texture_side)`, or split them into several textures to keep
the full size.

JPEG images are no longer affected: in original size they are painted in tiles
of 512 pixels, and fitted to the window they are scaled down to the size of
the monitor. Other formats (PNG, WebP, GIF and so on) still are.

JPEG XL images (`jxl_loader.rs`) are affected too: they are decoded whole into
one texture, with no tiling and no scaling down for images fitted to the window.

## The scroll offset of zoomed images is not restored after the view grows

Larger view: entering fullscreen or enlarging the window leaves less room to
scroll, so an offset near the edge gets trimmed, and going back doesn't restore
it.
