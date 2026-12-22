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

/// `target`, carrée, recomposée en `cols` × `cols` tuiles de `side` points.
/// `None` sans tuile.
pub fn mosaic(target: &Picture, cols: u32, tiles: &[Tile], side: u32) -> Option<Picture> {
    if tiles.is_empty() || cols == 0 || side == 0 {
        return None;
    }
    let cells = shrunk(target, cols);
    let laid = lay(&cells, cols as usize, tiles);
    let (cols, side) = (cols as usize, side as usize);
    let width = cols * side;
    let mut rgba = vec![255u8; width * width * 4];
    for (at, (cell, tile)) in cells.iter().zip(laid).enumerate() {
        let tile = &tiles[tile];
        let shift = [0, 1, 2].map(|c| (cell[c] as f32 - tile.mean[c]) * TINT);
        let (left, top) = (at % cols * side, at / cols * side);
        for (point, colour) in tile.colours.iter().enumerate() {
            let start = ((top + point / side) * width + left + point % side) * 4;
            for c in 0..3 {
                rgba[start + c] = (colour[c] as f32 + shift[c]).clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(Picture { width: width as u32, height: width as u32, rgba })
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
    fn a_single_photo_still_makes_a_mosaic() {
        let tiles = [Tile::of(&plain([100, 100, 100], 4), 2)];
        assert!(mosaic(&plain([50, 50, 50], 4), 2, &tiles, 2).is_some());
    }
}
