//! Paints a large image as a grid of tiles, each of them a texture of its own,
//! created when the tile is about to be seen.
//!
//! Uploading a whole image of 20 megapixels takes much longer than showing it
//! needs: at one image pixel per screen pixel a window displays a tenth of it.
//! Tiles are small, so they also fit in textures of any GPU.

use std::collections::HashMap;
use std::ops::RangeInclusive;

use egui::emath::{GuiRounding, Rot2};
use egui::{Color32, ColorImage, Mesh, Rect, Shape, TextureHandle, TextureOptions, pos2, vec2};

/// Side of a tile in image pixels.
const TILE: usize = 512;

/// Tiles this close to the visible area are created before they are seen.
const AHEAD: f32 = TILE as f32;

/// Tiles further than this from the visible area are forgotten.
const KEPT: f32 = 2.0 * TILE as f32;

/// How many tiles beyond the visible ones to create in one frame, so that
/// a frame never takes long because of tiles nobody sees yet.
const AHEAD_PER_FRAME: usize = 4;

type Index = (usize, usize);

/// Textures of the tiles of one image.
#[derive(Default)]
pub struct Tiles {
    uri: String,
    textures: HashMap<Index, TextureHandle>,
}

impl Tiles {
    /// Paints `image` with the top left corner at `rect.min`, one image pixel
    /// per physical screen pixel, then turned by `angle` around the center of
    /// `rect`. Only the tiles in the clip rectangle of the `ui` are painted.
    pub fn paint(&mut self, ui: &egui::Ui, uri: &str, image: &ColorImage, rect: Rect, angle: f32) {
        if self.uri != uri {
            self.textures.clear();
            self.uri = uri.to_owned();
        }

        let ppp = ui.pixels_per_point();
        let origin = rect.min.round_to_pixels(ppp);
        let rect = Rect::from_min_size(origin, rect.size());
        let visible = visible_area(ui.clip_rect(), rect, angle, ppp);

        let ranges = |margin| tile_ranges(visible, image.size, margin);
        let mut postponed = false;

        // What's on the screen is needed now, what's near can wait.
        for (margin, limit) in [(0.0, usize::MAX), (AHEAD, AHEAD_PER_FRAME)] {
            let Some((columns, rows)) = ranges(margin) else {
                continue;
            };
            let mut made = 0;
            for index in tiles_in(&columns, &rows) {
                if self.textures.contains_key(&index) {
                    continue;
                }
                if made == limit {
                    postponed = true;
                    break;
                }
                let (tile, _) = tile_image(image, index);
                let name = format!("{uri} {index:?}");
                let texture = ui.ctx().load_texture(name, tile, TextureOptions::LINEAR);
                self.textures.insert(index, texture);
                made += 1;
            }
        }
        if postponed {
            ui.ctx().request_repaint();
        }

        if let Some((columns, rows)) = ranges(0.0) {
            let center = rect.center();
            let turn = Rot2::from_angle(angle);
            for index in tiles_in(&columns, &rows) {
                let Some(texture) = self.textures.get(&index) else {
                    continue;
                };
                let (_, uv) = tile_image_geometry(image.size, index);
                let (x0, y0) = (index.0 * TILE, index.1 * TILE);
                let (x1, y1) = (
                    (x0 + TILE).min(image.size[0]),
                    (y0 + TILE).min(image.size[1]),
                );
                let min = origin + vec2(x0 as f32, y0 as f32) / ppp;
                let size = vec2((x1 - x0) as f32, (y1 - y0) as f32) / ppp;

                let mut mesh = Mesh::with_texture(texture.id());
                mesh.add_rect_with_uv(Rect::from_min_size(min, size), uv, Color32::WHITE);
                mesh.rotate(turn, center);
                ui.painter().add(Shape::mesh(mesh));
            }
        }

        // Forget the tiles which are far away.
        let kept = tile_ranges(visible, image.size, KEPT);
        self.textures.retain(|&(column, row), _| {
            kept.as_ref()
                .is_some_and(|(columns, rows)| columns.contains(&column) && rows.contains(&row))
        });
    }

    /// How many tiles have textures.
    #[cfg(test)]
    fn count(&self) -> usize {
        self.textures.len()
    }
}

/// The part of the image in the clip rectangle, in image pixels. `rect` is the
/// image in points before turning it by `angle` around its center.
fn visible_area(clip: Rect, rect: Rect, angle: f32, ppp: f32) -> Rect {
    // Where the clip rectangle is on the image before it's turned.
    let back = Rot2::from_angle(-angle);
    let center = rect.center();
    let corners = [
        clip.left_top(),
        clip.right_top(),
        clip.right_bottom(),
        clip.left_bottom(),
    ]
    .map(|corner| center + back * (corner - center));

    let area = Rect::from_points(&corners);
    Rect::from_min_max(
        pos2(
            (area.min.x - rect.min.x) * ppp,
            (area.min.y - rect.min.y) * ppp,
        ),
        pos2(
            (area.max.x - rect.min.x) * ppp,
            (area.max.y - rect.min.y) * ppp,
        ),
    )
}

/// Columns and rows of tiles which intersect the area widened by `margin`,
/// if there are any.
fn tile_ranges(
    area: Rect,
    size: [usize; 2],
    margin: f32,
) -> Option<(RangeInclusive<usize>, RangeInclusive<usize>)> {
    let range = |from: f32, to: f32, length: usize| -> Option<RangeInclusive<usize>> {
        let (from, to) = (from - margin, to + margin);
        if to <= 0.0 || from >= length as f32 {
            return None;
        }
        let first = (from.max(0.0) / TILE as f32).floor() as usize;
        let last = ((to.min(length as f32) / TILE as f32).ceil() as usize).max(1) - 1;
        Some(first..=last)
    };

    Some((
        range(area.min.x, area.max.x, size[0])?,
        range(area.min.y, area.max.y, size[1])?,
    ))
}

fn tiles_in(
    columns: &RangeInclusive<usize>,
    rows: &RangeInclusive<usize>,
) -> impl Iterator<Item = Index> {
    let columns = columns.clone();
    rows.clone()
        .flat_map(move |row| columns.clone().map(move |column| (column, row)))
}

/// Pixels of the tile and the part of the texture it takes. The texture has
/// a pixel more on the sides which touch other tiles: the filtering mixes them
/// in at the edge, so the tiles meet without seams.
fn tile_image(image: &ColorImage, index: Index) -> (ColorImage, Rect) {
    let (area, uv) = tile_image_geometry(image.size, index);
    let [width, _] = image.size;
    let mut pixels = Vec::with_capacity(area.width() as usize * area.height() as usize);
    for y in area.min.y as usize..area.max.y as usize {
        pixels.extend_from_slice(
            &image.pixels[y * width + area.min.x as usize..y * width + area.max.x as usize],
        );
    }

    let size = [area.width() as usize, area.height() as usize];
    (ColorImage::new(size, pixels), uv)
}

/// The area of the image in the texture of the tile, and the part of the
/// texture which shows the tile.
fn tile_image_geometry(size: [usize; 2], (column, row): Index) -> (Rect, Rect) {
    let [width, height] = size;
    let (x0, y0) = (column * TILE, row * TILE);
    let (x1, y1) = ((x0 + TILE).min(width), (y0 + TILE).min(height));
    let (left, top) = (usize::from(x0 > 0), usize::from(y0 > 0));
    let (right, bottom) = (usize::from(x1 < width), usize::from(y1 < height));

    let area = Rect::from_min_max(
        pos2((x0 - left) as f32, (y0 - top) as f32),
        pos2((x1 + right) as f32, (y1 + bottom) as f32),
    );
    let uv = Rect::from_min_max(
        pos2(left as f32 / area.width(), top as f32 / area.height()),
        pos2(
            (left + x1 - x0) as f32 / area.width(),
            (top + y1 - y0) as f32 / area.height(),
        ),
    );

    (area, uv)
}

#[cfg(test)]
mod test {
    use super::*;

    /// An image where the color tells the position.
    fn gradient(width: usize, height: usize) -> ColorImage {
        let pixels = (0..width * height)
            .map(|n| Color32::from_rgb((n % width % 256) as u8, (n / width % 256) as u8, 7))
            .collect();
        ColorImage::new([width, height], pixels)
    }

    #[test]
    fn tiles_cover_the_image_once() {
        let (columns, rows) = tile_ranges(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1300.0, 600.0)),
            [1300, 600],
            0.0,
        )
        .unwrap();
        // The last tile is cut by the edge of the image.
        assert_eq!((columns, rows), (0..=2, 0..=1));

        let (columns, rows) = tile_ranges(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1024.0, 512.0)),
            [1024, 512],
            0.0,
        )
        .unwrap();
        assert_eq!((columns, rows), (0..=1, 0..=0), "exactly full tiles");
    }

    #[test]
    fn only_tiles_near_the_area_are_taken() {
        let area = Rect::from_min_max(pos2(600.0, 100.0), pos2(900.0, 300.0));
        let size = [5000, 4000];

        assert_eq!(tile_ranges(area, size, 0.0), Some((1..=1, 0..=0)));
        // A margin reaches the neighbors.
        assert_eq!(tile_ranges(area, size, 512.0), Some((0..=2, 0..=1)));
        // An area outside of the image has no tiles.
        let outside = Rect::from_min_max(pos2(-300.0, 100.0), pos2(-10.0, 300.0));
        assert_eq!(tile_ranges(outside, size, 0.0), None);
        let beyond = Rect::from_min_max(pos2(5000.0, 0.0), pos2(5100.0, 10.0));
        assert_eq!(tile_ranges(beyond, size, 0.0), None);
    }

    #[test]
    fn tile_pixels_come_from_the_image() {
        let image = gradient(1300, 600);

        // Inner tile: a pixel more on each side.
        let (tile, uv) = tile_image(&image, (1, 0));
        assert_eq!(tile.size, [512 + 2, 512 + 1]);
        assert_eq!(tile[(0, 0)], image[(511, 0)]);
        assert_eq!(tile[(1, 0)], image[(512, 0)]);
        assert_eq!(tile[(513, 511)], image[(1024, 511)]);
        assert_eq!(tile[(1, 511)], image[(512, 511)]);
        // The texture shows the tile without the extra pixels.
        assert_eq!(uv.min, pos2(1.0 / 514.0, 0.0));
        assert_eq!(uv.max, pos2(513.0 / 514.0, 512.0 / 513.0));

        // The corner tile has nothing beyond the edges of the image.
        let (tile, uv) = tile_image(&image, (2, 1));
        assert_eq!(tile.size, [276 + 1, 88 + 1]);
        assert_eq!(tile[(0, 0)], image[(1023, 511)]);
        assert_eq!(tile[(1, 1)], image[(1024, 512)]);
        assert_eq!(uv.max, pos2(1.0, 1.0));
    }

    #[test]
    fn turning_maps_the_clip_back_to_the_image() {
        // An image of 400x200 points at 1.5 pixels per point, in a view of 100x50.
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 200.0));
        let clip = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 50.0));

        let area = visible_area(clip, rect, 0.0, 1.5);
        assert_eq!((area.min, area.max), (pos2(0.0, 0.0), pos2(150.0, 75.0)));

        // A half turn: the corner of the view is the opposite corner of the image.
        let area = visible_area(clip, rect, std::f32::consts::PI, 1.5);
        assert!((area.min - pos2(450.0, 225.0)).length() < 0.01, "{area:?}");
        assert!((area.max - pos2(600.0, 300.0)).length() < 0.01, "{area:?}");

        // A quarter turn clockwise: the top left of the view shows the image
        // at its bottom left; sides are swapped around the center.
        let clip = Rect::from_min_size(pos2(110.0, -30.0), vec2(100.0, 50.0));
        let area = visible_area(clip, rect, std::f32::consts::FRAC_PI_2, 1.0);
        assert!(
            (area.size() - vec2(50.0, 100.0)).length() < 0.01,
            "{area:?}"
        );
    }

    #[test]
    fn textures_are_made_for_the_visible_tiles_and_a_few_around() {
        let image = gradient(2000, 1500);
        let ctx = egui::Context::default();
        let mut tiles = Tiles::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 300.0))),
            ..Default::default()
        };

        let paint = |tiles: &mut Tiles, rect: Rect| {
            let mut output = ctx.run_ui(input.clone(), |ui| {
                tiles.paint(ui, "a", &image, rect, 0.0);
            });
            output.textures_delta.clear();
        };

        // The view shows the first tile; the next ones are created too.
        paint(
            &mut tiles,
            Rect::from_min_size(pos2(0.0, 0.0), vec2(2000.0, 1500.0)),
        );
        assert_eq!(tiles.count(), 4);

        // Scrolled far away: the old ones are forgotten.
        paint(
            &mut tiles,
            Rect::from_min_size(pos2(-1600.0, -1200.0), vec2(2000.0, 1500.0)),
        );
        assert!(tiles.count() <= 9, "{}", tiles.count());
        assert!(tiles.textures.contains_key(&(3, 2)));
        assert!(!tiles.textures.contains_key(&(0, 0)));

        // Another image starts again.
        let mut output = ctx.run_ui(input.clone(), |ui| {
            tiles.paint(
                ui,
                "b",
                &image,
                Rect::from_min_size(pos2(0.0, 0.0), vec2(2000.0, 1500.0)),
                0.0,
            );
        });
        output.textures_delta.clear();
        assert_eq!(tiles.count(), 4);
    }
}
