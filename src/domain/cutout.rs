//! Détourage : un masque dit, pour chaque point d'une image, s'il appartient
//! au sujet. Calcul pur.

use super::Picture;
use super::edit::{self, Stroke};
use super::parallax::sweep;
use rayon::prelude::*;

/// Clic de l'utilisateur pour désigner un objet, en fractions de l'image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Click {
    pub x: f32,
    pub y: f32,
    /// `true` : ce point fait partie de l'objet ; `false` : il n'en fait pas partie.
    pub keep: bool,
}

/// Ce qu'on sait d'un point avant l'affinage des bords.
pub const BACKGROUND: u8 = 0;
pub const UNSURE: u8 = 128;
pub const SUBJECT: u8 = 255;

/// Appartenance de chaque point au sujet : 255 = sujet, 0 = fond, entre les
/// deux sur les bords fins (cheveux, flou).
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>,
}

impl Mask {
    /// Valeur de 0 à 1 au point `(u, v)`, en fractions de l'image, interpolée.
    pub fn at(&self, u: f32, v: f32) -> f32 {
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

    /// Masque où rien n'est sélectionné.
    pub fn blank(width: u32, height: u32) -> Mask {
        Mask { width, height, values: vec![0; (width * height) as usize] }
    }

    /// Ce masque auquel on ajoute (`add`) ou dont on retire ce que `other` sélectionne.
    pub fn merged(&self, other: &Mask, add: bool) -> Mask {
        let other = other.resized(self.width, self.height);
        let values = self
            .values
            .iter()
            .zip(&other.values)
            .map(|(mine, theirs)| match add {
                true => *mine.max(theirs),
                false => (*mine as u32 * (255 - *theirs as u32) / 255) as u8,
            })
            .collect();
        Mask { width: self.width, height: self.height, values }
    }

    /// Ce masque après un trait de pinceau, qui ajoute (`keep`) ou efface.
    pub fn painted(&self, stroke: &Stroke, keep: bool) -> Mask {
        let touched = edit::hole(self.width, self.height, std::slice::from_ref(stroke));
        let values = self
            .values
            .iter()
            .zip(touched)
            .map(|(value, touched)| match (touched, keep) {
                (false, _) => *value,
                (true, true) => 255,
                (true, false) => 0,
            })
            .collect();
        Mask { width: self.width, height: self.height, values }
    }

    /// Le masque à une autre taille, interpolé.
    pub fn resized(&self, width: u32, height: u32) -> Mask {
        let values = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| {
                let at = self.at((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32);
                (at * 255.0).round() as u8
            })
            .collect();
        Mask { width, height, values }
    }

    /// Carte en trois zones pour l'affinage : sujet sûr au cœur du masque,
    /// fond sûr loin de lui, et entre les deux une bande incertaine, large
    /// de `inside` points vers l'intérieur et `outside` vers l'extérieur,
    /// où se trouvent les cheveux et les bords flous.
    pub fn trimap(&self, inside: usize, outside: usize) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        let hard: Vec<u8> = self.values.iter().map(|v| if *v >= 128 { 255 } else { 0 }).collect();
        let least = |window: &[u8]| window.iter().copied().min().unwrap_or(0);
        let most = |window: &[u8]| window.iter().copied().max().unwrap_or(0);
        let core = sweep(&sweep(&hard, w, h, inside, &least), h, w, inside, &least);
        let reach = sweep(&sweep(&hard, w, h, outside, &most), h, w, outside, &most);
        core.iter()
            .zip(&reach)
            .map(|(core, reach)| match (core, reach) {
                (255, _) => SUBJECT,
                (_, 0) => BACKGROUND,
                _ => UNSURE,
            })
            .collect()
    }

    /// Part de l'image que couvre le sujet, de 0 à 1.
    pub fn coverage(&self) -> f32 {
        let total: u64 = self.values.iter().map(|v| *v as u64).sum();
        total as f32 / (self.values.len().max(1) as f32 * 255.0)
    }
}

/// Calcule chaque point de `picture` par `paint(couleur, appartenance)`.
fn compose(picture: &Picture, mask: &Mask, paint: impl Fn([u8; 4], f32, usize, usize) -> [u8; 4] + Sync) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let mut rgba = picture.rgba.clone();
    if w > 0 && h > 0 && !mask.values.is_empty() {
        rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
            let v = (y as f32 + 0.5) / h as f32;
            for (x, pixel) in line.chunks_exact_mut(4).enumerate() {
                let alpha = mask.at((x as f32 + 0.5) / w as f32, v);
                let colour = [pixel[0], pixel[1], pixel[2], pixel[3]];
                pixel.copy_from_slice(&paint(colour, alpha, x, y));
            }
        });
    }
    Picture { width: picture.width, height: picture.height, rgba }
}

/// Appartenance à partir de laquelle un point est pris pour du sujet pur.
const SOLID: f32 = 0.95;
/// Distance, en fraction du grand côté, jusqu'où la couleur du sujet est
/// prolongée vers l'extérieur.
const BLEED: f32 = 1.0 / 40.0;

/// Couleurs du sujet prolongées dans sa bordure semi-transparente : chaque
/// point de la bordure reçoit la couleur moyenne du sujet franc le plus
/// proche. `alpha` : appartenance de chaque point.
fn bled(picture: &Picture, alpha: &[f32]) -> Vec<[f32; 3]> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let colour = |i: usize| [0, 1, 2].map(|c| picture.rgba[i * 4 + c] as f32);
    let mut colours: Vec<[f32; 3]> = (0..w * h).map(colour).collect();
    let mut known: Vec<bool> = alpha.iter().map(|a| *a >= SOLID).collect();
    let neighbours = |i: usize| {
        let (x, y) = ((i % w) as isize, (i / w) as isize);
        (-1..=1).flat_map(move |dy| (-1..=1).map(move |dx| (x + dx, y + dy))).filter_map(move |(x, y)| {
            (x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h).then(|| y as usize * w + x as usize)
        })
    };
    // Bordure à traiter, couronne après couronne en partant du sujet franc.
    let mut waiting: Vec<usize> = (0..w * h).filter(|&i| !known[i] && alpha[i] > 0.0).collect();
    for _ in 0..((w.max(h) as f32 * BLEED) as usize).max(1) {
        let ring: Vec<(usize, [f32; 3])> = waiting
            .iter()
            .filter_map(|&i| {
                let (mut sum, mut count) = ([0f32; 3], 0f32);
                for n in neighbours(i).filter(|&n| known[n]) {
                    (0..3).for_each(|c| sum[c] += colours[n][c]);
                    count += 1.0;
                }
                (count > 0.0).then(|| (i, sum.map(|v| v / count)))
            })
            .collect();
        if ring.is_empty() {
            break;
        }
        for (i, colour) in ring {
            colours[i] = colour;
            known[i] = true;
        }
        waiting.retain(|&i| !known[i]);
    }
    colours
}

/// Le sujet seul, sur fond transparent. Dans la bordure semi-transparente
/// (cheveux, contours flous), la couleur du fond d'origine est remplacée par
/// celle du sujet : pas de liseré quand on pose l'image sur un autre fond.
pub fn cut(picture: &Picture, mask: &Mask) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    if w == 0 || h == 0 || mask.values.is_empty() {
        return Picture { width: picture.width, height: picture.height, rgba: picture.rgba.clone() };
    }
    let alpha: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| mask.at(((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32))
        .collect();
    let subject = bled(picture, &alpha);
    let mut rgba = picture.rgba.clone();
    rgba.par_chunks_exact_mut(4).enumerate().for_each(|(i, pixel)| {
        let a = alpha[i];
        if a < SOLID {
            // Moins le point appartient au sujet, plus sa couleur vue est celle du fond.
            for c in 0..3 {
                pixel[c] = (pixel[c] as f32 * a + subject[i][c] * (1.0 - a)).round() as u8;
            }
        }
        pixel[3] = (pixel[3] as f32 * a).round() as u8;
    });
    Picture { width: picture.width, height: picture.height, rgba }
}

/// Côté des cases du damier d'aperçu, en fraction du grand côté de l'image.
const CHECKER: f32 = 1.0 / 60.0;

/// Aperçu du détourage : le sujet posé sur un damier gris, comme dans les
/// logiciels de retouche, pour voir ce qui sera transparent.
pub fn preview(picture: &Picture, mask: &Mask) -> Picture {
    let cell = ((picture.width.max(picture.height) as f32 * CHECKER) as usize).max(4);
    compose(picture, mask, |colour, alpha, x, y| {
        let board = if (x / cell + y / cell).is_multiple_of(2) { 200.0 } else { 150.0 };
        let mix = |c: u8| (c as f32 * alpha + board * (1.0 - alpha)).round() as u8;
        [mix(colour[0]), mix(colour[1]), mix(colour[2]), 255]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Image 4×1 rouge ; masque : sujet à gauche, fond à droite.
    fn sample() -> (Picture, Mask) {
        let picture = Picture { width: 4, height: 1, rgba: [200, 0, 0, 255].repeat(4) };
        (picture, Mask { width: 4, height: 1, values: vec![255, 255, 0, 0] })
    }

    #[test]
    fn cutting_makes_the_background_transparent_and_keeps_colours() {
        let (picture, mask) = sample();
        let cut = cut(&picture, &mask);
        assert_eq!(&cut.rgba[..4], [200, 0, 0, 255]);
        assert_eq!(&cut.rgba[12..], [200, 0, 0, 0]);
        assert_eq!(mask.coverage(), 0.5);
    }

    #[test]
    fn a_trimap_leaves_an_unsure_band_around_the_edge() {
        // 20×1 : sujet sur les dix premiers points.
        let values = (0..20).map(|x| if x < 10 { 255 } else { 0 }).collect();
        let trimap = Mask { width: 20, height: 1, values }.trimap(2, 3);
        assert_eq!(&trimap[..8], [SUBJECT; 8]);
        assert_eq!(&trimap[8..13], [UNSURE; 5]);
        assert_eq!(&trimap[13..], [BACKGROUND; 7]);
    }

    #[test]
    fn objects_are_added_to_and_removed_from_a_selection() {
        let mask = Mask { width: 4, height: 1, values: vec![255, 255, 0, 0] };
        let object = Mask { width: 4, height: 1, values: vec![0, 255, 255, 0] };
        assert_eq!(mask.merged(&object, true).values, [255, 255, 255, 0]);
        assert_eq!(mask.merged(&object, false).values, [255, 0, 0, 0]);
    }

    #[test]
    fn a_brush_stroke_keeps_or_erases_what_it_covers() {
        let mask = Mask::blank(100, 100);
        let stroke = Stroke { points: vec![(0.5, 0.5)], radius: 0.1 };
        let kept = mask.painted(&stroke, true);
        assert_eq!((kept.values[50 * 100 + 50], kept.values[0]), (255, 0));
        assert_eq!(kept.painted(&stroke, false), mask);
    }

    #[test]
    fn the_border_takes_the_colour_of_the_subject_not_of_the_background() {
        // Sujet rouge à gauche, fond bleu à droite, un point violet à cheval.
        let rgba = [[255, 0, 0, 255], [255, 0, 0, 255], [128, 0, 128, 255], [0, 0, 255, 255]].concat();
        let picture = Picture { width: 4, height: 1, rgba };
        let mask = Mask { width: 4, height: 1, values: vec![255, 255, 128, 0] };
        let cut = cut(&picture, &mask);
        // Le point à cheval a perdu l'essentiel de son bleu.
        assert!(cut.rgba[8] > 180 && cut.rgba[10] < 70, "{:?}", &cut.rgba[8..12]);
        assert_eq!((cut.rgba[3], cut.rgba[15]), (255, 0));
    }

    #[test]
    fn the_preview_is_opaque_and_shows_a_grey_board_behind() {
        let (picture, mask) = sample();
        let shown = preview(&picture, &mask);
        assert_eq!(&shown.rgba[..4], [200, 0, 0, 255]);
        assert_eq!(&shown.rgba[12..], [200, 200, 200, 255]);
    }
}
