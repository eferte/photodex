//! Mosaïque : une image recomposée avec des photos pour tuiles.

use super::Picture;
use super::avatar::portrait;
use super::effects::{Rgb, shrunk};

/// Part de l'écart de couleur entre la tuile et sa case qu'on rattrape en
/// teintant la tuile : assez pour lire l'image de loin, assez peu pour
/// reconnaître chaque photo de près.
const TINT: f32 = 0.6;

/// Photo carrée prête à poser.
pub struct Tile {
    colours: Vec<Rgb>,
    mean: [f32; 3],
}

impl Tile {
    /// Le plus grand carré au centre de `photo`, ramené à `side` points.
    pub fn of(photo: &Picture, side: u32) -> Self {
        let colours = shrunk(&portrait(photo, None), side);
        let count = colours.len().max(1) as f32;
        let mean = [0, 1, 2].map(|c| colours.iter().map(|colour| colour[c] as f32).sum::<f32>() / count);
        Self { colours, mean }
    }
}

/// Pour chaque case, la tuile de couleur la plus proche, autre que celles des
/// cases voisines déjà posées : deux cases qui se touchent montrent deux photos.
fn lay(cells: &[Rgb], cols: usize, tiles: &[Tile]) -> Vec<usize> {
    let mut laid: Vec<usize> = Vec::with_capacity(cells.len());
    for (at, cell) in cells.iter().enumerate() {
        let far = |tile: &usize| (0..3).map(|c| (tiles[*tile].mean[c] - cell[c] as f32).powi(2)).sum::<f32>();
        let column = at % cols;
        let near = [
            (column > 0).then(|| at - 1),
            (column > 0 && at >= cols).then(|| at - cols - 1),
            at.checked_sub(cols),
            (column + 1 < cols && at >= cols).then(|| at - cols + 1),
        ];
        let taken: Vec<usize> = near.into_iter().flatten().map(|neighbour| laid[neighbour]).collect();
        let closest = |tiles: &mut dyn Iterator<Item = usize>| tiles.min_by(|a, b| far(a).total_cmp(&far(b)));
        let free = closest(&mut (0..tiles.len()).filter(|tile| !taken.contains(tile)));
        laid.push(free.or_else(|| closest(&mut (0..tiles.len()))).unwrap_or(0));
    }
    laid
}

/// Cases d'une mosaïque, comptées en colonnes et en lignes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub left: usize,
    pub top: usize,
    pub cols: usize,
    pub rows: usize,
}

/// La photo de chaque case d'une mosaïque de `cols` × `cols` cases. Dessiné
/// à plusieurs tailles, il montre toujours les mêmes photos.
pub struct Plan {
    cols: usize,
    cells: Vec<Rgb>,
    laid: Vec<usize>,
}

impl Plan {
    /// `target`, carrée, découpée en `cols` × `cols` cases, chacune avec la
    /// tuile de `tiles` la plus proche. `None` sans tuile.
    pub fn of(target: &Picture, cols: u32, tiles: &[Tile]) -> Option<Self> {
        if tiles.is_empty() || cols == 0 {
            return None;
        }
        let cells = shrunk(target, cols);
        let laid = lay(&cells, cols as usize, tiles);
        Some(Self { cols: cols as usize, cells, laid })
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn whole(&self) -> Zone {
        Zone { left: 0, top: 0, cols: self.cols, rows: self.cols }
    }

    fn within(&self, zone: Zone) -> Zone {
        let (left, top) = (zone.left.min(self.cols), zone.top.min(self.cols));
        Zone { left, top, cols: zone.cols.min(self.cols - left), rows: zone.rows.min(self.cols - top) }
    }

    fn cases(&self, zone: Zone) -> impl Iterator<Item = (usize, usize, usize)> {
        let (zone, cols) = (self.within(zone), self.cols);
        (0..zone.rows).flat_map(move |row| (0..zone.cols).map(move |col| (col, row, (zone.top + row) * cols + zone.left + col)))
    }

    /// Rangs des tuiles que `zone` montre, chacun une fois.
    pub fn shown(&self, zone: Zone) -> Vec<usize> {
        let mut shown: Vec<usize> = self.cases(zone).map(|(_, _, at)| self.laid[at]).collect();
        shown.sort_unstable();
        shown.dedup();
        shown
    }

    /// `zone` dessinée avec des tuiles de `side` points. `tile` rend la
    /// tuile d'un rang ; sans elle, la case garde la couleur de la cible.
    pub fn draw<'a>(&self, zone: Zone, side: u32, tile: impl Fn(usize) -> Option<&'a Tile>) -> Picture {
        let (zone, side) = (self.within(zone), side as usize);
        let (width, height) = (zone.cols * side, zone.rows * side);
        let mut rgba = vec![255u8; width * height * 4];
        for (col, row, at) in self.cases(zone) {
            let cell = self.cells[at];
            let tile = tile(self.laid[at]).filter(|tile| tile.colours.len() == side * side);
            let shift = tile.map(|tile| [0, 1, 2].map(|c| (cell[c] as f32 - tile.mean[c]) * TINT));
            for point in 0..side * side {
                let start = ((row * side + point / side) * width + col * side + point % side) * 4;
                for c in 0..3 {
                    rgba[start + c] = match (tile, shift) {
                        (Some(tile), Some(shift)) => (tile.colours[point][c] as f32 + shift[c]).clamp(0.0, 255.0) as u8,
                        _ => cell[c],
                    };
                }
            }
        }
        Picture { width: width as u32, height: height as u32, rgba }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(colour: Rgb, side: u32) -> Picture {
        let rgba = (0..side * side).flat_map(|_| [colour[0], colour[1], colour[2], 255]).collect();
        Picture { width: side, height: side, rgba }
    }

    #[test]
    fn each_cell_takes_the_closest_photo_and_neighbours_differ() {
        let reds = [200u8, 210, 220, 230].map(|red| [red, 20, 20]);
        let blues = [200u8, 210, 220, 230].map(|blue| [20, 20, blue]);
        let tiles: Vec<Tile> = reds.iter().chain(&blues).map(|colour| Tile::of(&plain(*colour, 8), 2)).collect();
        // Cible : rouge à gauche, bleue à droite.
        let cells: Vec<Rgb> = (0..16).map(|at| if at % 4 < 2 { [215, 20, 20] } else { [20, 20, 215] }).collect();
        let laid = lay(&cells, 4, &tiles);
        for (at, tile) in laid.iter().enumerate() {
            assert_eq!(*tile < 4, at % 4 < 2, "case {at} : tuile {tile}");
            if at % 4 > 0 {
                assert_ne!(laid[at - 1], *tile, "deux voisines identiques en {at}");
            }
            if at >= 4 {
                assert_ne!(laid[at - 4], *tile, "deux voisines identiques en {at}");
            }
        }
    }

    fn mosaic(target: &Picture, cols: u32, tiles: &[Tile], side: u32) -> Option<Picture> {
        let plan = Plan::of(target, cols, tiles)?;
        Some(plan.draw(plan.whole(), side, |at| tiles.get(at)))
    }

    #[test]
    fn the_mosaic_is_the_target_seen_from_afar() {
        let tiles = [Tile::of(&plain([100, 100, 100], 4), 4), Tile::of(&plain([120, 120, 120], 4), 4)];
        let made = mosaic(&plain([200, 40, 40], 6), 3, &tiles, 4).unwrap();
        assert_eq!((made.width, made.height), (12, 12));
        // Les tuiles grises sont teintées vers le rouge de la cible.
        assert!(made.rgba[0] > made.rgba[1] + 50);
        assert!(mosaic(&plain([0, 0, 0], 6), 3, &[], 4).is_none());
    }

    #[test]
    fn a_zone_drawn_larger_shows_the_same_photos() {
        let greys = [40u8, 90, 140, 190, 240].map(|grey| Tile::of(&plain([grey, grey, grey], 4), 2));
        let large = [40u8, 90, 140, 190, 240].map(|grey| Tile::of(&plain([grey, grey, grey], 8), 4));
        let plan = Plan::of(&plain([120, 120, 120], 8), 4, &greys).unwrap();
        let zone = Zone { left: 2, top: 1, cols: 5, rows: 2 };
        let shown = plan.shown(zone);
        assert!(!shown.is_empty() && shown.windows(2).all(|pair| pair[0] < pair[1]));
        let whole = plan.draw(plan.whole(), 2, |at| greys.get(at));
        let part = plan.draw(zone, 4, |at| large.get(at));
        assert_eq!((part.width, part.height), (8, 8), "la zone est ramenée au bord de la mosaïque");
        assert_eq!(part.rgba[..3], whole.rgba[(2 * 8 + 4) * 4..][..3]);
        // Sans sa tuile, une case garde la couleur de la cible.
        assert_eq!(plan.draw(zone, 4, |_| None).rgba[..3], [120, 120, 120]);
    }

    #[test]
    fn a_single_photo_still_makes_a_mosaic() {
        let tiles = [Tile::of(&plain([100, 100, 100], 4), 2)];
        assert!(mosaic(&plain([50, 50, 50], 4), 2, &tiles, 2).is_some());
    }
}
