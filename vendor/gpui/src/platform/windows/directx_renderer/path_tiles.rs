// Modified by the FilesMate contributors.

use std::collections::BTreeMap;

use crate::{Bounds, Path, Point, ScaledPixels, point, size};

pub(super) const PATH_TILE_EDGE: u32 = 512;

pub(super) struct TilePath<'a> {
    pub(super) path: &'a Path<ScaledPixels>,
    pub(super) bounds: Bounds<ScaledPixels>,
}

pub(super) struct PathTile<'a> {
    pub(super) origin: Point<ScaledPixels>,
    pub(super) visible: Bounds<ScaledPixels>,
    pub(super) paths: Vec<TilePath<'a>>,
    area: Bounds<ScaledPixels>,
}

impl PathTile<'_> {
    pub(super) fn extent(&self) -> (u32, u32) {
        let end = self.visible.bottom_right();
        let round = |value: ScaledPixels, limit: ScaledPixels| {
            (value.0.ceil() as u32).next_multiple_of(64).min(limit.0 as u32)
        };
        (round(end.x - self.origin.x, self.area.size.width),
         round(end.y - self.origin.y, self.area.size.height))
    }
}

fn rect(x: u32, y: u32, width: u32, height: u32) -> Bounds<ScaledPixels> {
    Bounds::new(
        point(ScaledPixels(x as f32), ScaledPixels(y as f32)),
        size(ScaledPixels(width as f32), ScaledPixels(height as f32)),
    )
}

/// Bin each path into its intersecting tiles in paint order. Tiles share the
/// same pair of intermediate textures and write disjoint output rectangles.
pub(super) fn path_tiles(
    paths: &[Path<ScaledPixels>],
    width: u32,
    height: u32,
    edge: u32,
) -> BTreeMap<(u32, u32), PathTile<'_>> {
    let display = rect(0, 0, width, height);
    let mut tiles = BTreeMap::<_, PathTile>::new();
    for path in paths {
        let visible = path.clipped_bounds().intersect(&display);
        if visible.size.width.0 <= 0. || visible.size.height.0 <= 0. {
            continue;
        }
        let end = visible.bottom_right();
        let left = visible.origin.x.0 as u32 / edge;
        let top = visible.origin.y.0 as u32 / edge;
        let right = (end.x.0.ceil() as u32).saturating_sub(1) / edge;
        let bottom = (end.y.0.ceil() as u32).saturating_sub(1) / edge;
        for row in top..=bottom {
            for column in left..=right {
                let x = column * edge;
                let y = row * edge;
                let area = rect(x, y, (width - x).min(edge), (height - y).min(edge));
                let bounds = visible.intersect(&area);
                let tile = tiles.entry((row, column)).or_insert_with(|| PathTile {
                    origin: area.origin,
                    visible: bounds,
                    paths: Vec::new(),
                    area,
                });
                tile.visible = tile.visible.union(&bounds);
                tile.paths.push(TilePath { path, bounds });
            }
        }
    }
    tiles
}
