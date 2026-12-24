//! Effet de parallaxe : une photo et sa carte de profondeur donnent une image
//! qui semble bouger en relief quand le point de vue se déplace. Calcul pur.

use super::Picture;
use rayon::prelude::*;

/// Profondeur de chaque point d'une image : 255 = tout près, 0 = au loin.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthMap {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>,
}

/// Part des valeurs ignorée à chaque bout quand on étale la profondeur : un
/// reflet ou un point aberrant ne doit pas écraser tout le reste.
const OUTLIERS: f32 = 0.01;

impl DepthMap {
    /// Étale des profondeurs brutes (grand = proche) sur toute la plage 0–255.
    pub fn from_raw(width: u32, height: u32, raw: &[f32]) -> Self {
        let mut sorted: Vec<f32> = raw.iter().copied().filter(|v| v.is_finite()).collect();
        sorted.sort_unstable_by(f32::total_cmp);
        let at = |part: f32| sorted.get(((sorted.len() as f32 - 1.0) * part) as usize).copied();
        let (near, far) = (at(1.0 - OUTLIERS).unwrap_or(1.0), at(OUTLIERS).unwrap_or(0.0));
        let span = (near - far).max(f32::EPSILON);
        let values = raw.iter().map(|v| ((v - far) / span * 255.0).clamp(0.0, 255.0) as u8).collect();
        Self { width, height, values }
    }

    /// Adoucit les contours : les sujets proches sont d'abord un peu élargis,
    /// puis les sauts de profondeur estompés. Sans cela un contour se déchire
    /// dès que le point de vue bouge ; ainsi il s'étire, et dans le fond.
    pub fn softened(mut self) -> Self {
        let (w, h) = (self.width as usize, self.height as usize);
        let radius = (w.max(h) / 250).max(1);
        let widest = |window: &[u8]| window.iter().copied().max().unwrap_or(0);
        let mean = |window: &[u8]| {
            (window.iter().map(|v| *v as u32).sum::<u32>() / window.len().max(1) as u32) as u8
        };
        for pass in [&widest as &(dyn Fn(&[u8]) -> u8 + Sync), &mean, &mean] {
            self.values = sweep(&sweep(&self.values, w, h, radius, pass), h, w, radius, pass);
        }
        self
    }

    /// Profondeur de 0 (loin) à 1 (près) au point `(u, v)`, en fractions de
    /// l'image, interpolée entre les quatre valeurs voisines.
    fn at(&self, u: f32, v: f32) -> f32 {
        let (w, h) = (self.width as usize, self.height as usize);
        let x = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let y = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let value = |x: usize, y: usize| self.values[y * w + x] as f32;
        let top = value(x0, y0) + (value(x1, y0) - value(x0, y0)) * tx;
        let bottom = value(x0, y1) + (value(x1, y1) - value(x0, y1)) * tx;
        (top + (bottom - top) * ty) / 255.0
    }
}

/// Applique `reduce` à une fenêtre glissante le long de chaque ligne, et rend
/// le résultat transposé (lignes et colonnes échangées) : deux appels de suite
/// traitent donc les deux directions et rendent l'image à l'endroit.
pub(super) fn sweep(
    values: &[u8],
    width: usize,
    height: usize,
    radius: usize,
    reduce: &(dyn Fn(&[u8]) -> u8 + Sync),
) -> Vec<u8> {
    let mut out = vec![0u8; values.len()];
    for (y, line) in values.chunks_exact(width).enumerate().take(height) {
        for x in 0..width {
            let window = &line[x.saturating_sub(radius)..(x + radius + 1).min(width)];
            out[x * height + y] = reduce(window);
        }
    }
    out
}

/// Déplacement maximal d'un point, en fraction de la largeur. Au-delà, les
/// contours s'étirent visiblement.
pub const AMPLITUDE: f32 = 0.03;
/// Léger agrandissement qui cache les bords découverts par le déplacement.
pub const ZOOM: f32 = 0.94;
/// Profondeur qui ne bouge pas : ce qui est devant va dans un sens, ce qui est
/// derrière dans l'autre.
pub const FOCUS: f32 = 0.5;

/// L'image vue depuis un point de vue décalé de `(dx, dy)`, chacun de -1 à 1.
///
/// Le même calcul est fait par la page exportée : chaque point va chercher sa
/// couleur un peu plus loin, d'autant plus qu'il est près ou loin du plan fixe.
pub fn shift(picture: &Picture, depth: &DepthMap, dx: f32, dy: f32) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (ox, oy) = (dx * AMPLITUDE, dy * AMPLITUDE);
    let mut rgba = vec![255u8; picture.rgba.len()];
    if w == 0 || h == 0 || depth.values.is_empty() {
        return Picture { width: picture.width, height: picture.height, rgba };
    }
    rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
        let v = ((y as f32 + 0.5) / h as f32 - 0.5) * ZOOM + 0.5;
        for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let u = ((x as f32 + 0.5) / w as f32 - 0.5) * ZOOM + 0.5;
            // Deux passes : la profondeur relue au point d'arrivée limite l'étirement.
            let first = depth.at(u, v) - FOCUS;
            let near = depth.at((u + ox * first).clamp(0.0, 1.0), (v + oy * first).clamp(0.0, 1.0)) - FOCUS;
            let sx = ((u + ox * near) * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let sy = ((v + oy * near) * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (tx, ty) = (sx - x0 as f32, sy - y0 as f32);
            // Couleur interpolée entre les quatre points voisins.
            for (c, out) in pixel.iter_mut().enumerate() {
                let value = |x: usize, y: usize| picture.rgba[(y * w + x) * 4 + c] as f32;
                let top = value(x0, y0) + (value(x1, y0) - value(x0, y0)) * tx;
                let bottom = value(x0, y1) + (value(x1, y1) - value(x0, y1)) * tx;
                *out = (top + (bottom - top) * ty).round() as u8;
            }
        }
    });
    Picture { width: picture.width, height: picture.height, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_depth_is_spread_over_the_full_range() {
        let raw: Vec<f32> = (0..200).map(|i| 2.0 + i as f32 * 0.01).collect();
        let depth = DepthMap::from_raw(20, 10, &raw);
        assert_eq!((depth.values[0], depth.values[199]), (0, 255));
        assert!(depth.values.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn softening_widens_what_is_near_and_smooths_the_jump() {
        // 500×2 : proche à gauche de la colonne 250, loin à droite.
        let values = (0..1000).map(|i| if i % 500 < 250 { 255 } else { 0 }).collect();
        let soft = DepthMap { width: 500, height: 2, values }.softened();
        assert_eq!((soft.values[0], soft.values[499]), (255, 0));
        assert!(soft.values[250] > 128, "le sujet proche déborde sur le fond");
        assert!(soft.values[..500].windows(2).all(|pair| pair[0].abs_diff(pair[1]) < 80));
    }

    /// Image 200×1 : colonnes numérotées dans le rouge ; moitié gauche proche.
    fn striped() -> (Picture, DepthMap) {
        let rgba = (0..200u8).flat_map(|x| [x, 0, 0, 255]).collect();
        let values = (0..200).map(|x| if x < 100 { 255 } else { 0 }).collect();
        (Picture { width: 200, height: 1, rgba }, DepthMap { width: 200, height: 1, values })
    }

    #[test]
    fn near_and_far_move_in_opposite_directions() {
        let (picture, depth) = striped();
        let still = shift(&picture, &depth, 0.0, 0.0);
        let moved = shift(&picture, &depth, 1.0, 0.0);
        let red = |picture: &Picture, x: usize| picture.rgba[x * 4] as i32;
        // Le plan proche va chercher plus à droite, le plan lointain plus à gauche.
        assert!(red(&moved, 30) > red(&still, 30));
        assert!(red(&moved, 170) < red(&still, 170));
        assert_eq!(moved.rgba.len(), picture.rgba.len());
    }
}
