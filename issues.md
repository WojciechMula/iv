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
