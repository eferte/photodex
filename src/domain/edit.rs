//! Retouches d'une image : géométrie, tons, filtres. Calcul pur, sans dépendance.

use super::Picture;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Filter {
    #[default]
    None,
    BlackAndWhite,
    Sepia,
}

/// Réglages de retouche. La valeur par défaut ne change rien à l'image.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Adjustments {
    /// Quarts de tour dans le sens horaire, de 0 à 3.
    pub quarter_turns: u8,
    pub mirrored: bool,
    /// Luminosité, contraste et saturation, de -100 à 100.
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    /// Température (froid à chaud), ombres et hautes lumières, de -100 à 100.
    pub warmth: i32,
    pub shadows: i32,
    pub highlights: i32,
    /// Vignettage : assombrit les coins (positif) ou les éclaircit (négatif).
    pub vignette: i32,
    pub filter: Filter,
    /// Étire les tons pour occuper toute la plage, du noir au blanc.
    pub auto_tones: bool,
    /// Efface les petits points parasites (poussières, pixels morts).
    pub despeckle: bool,
    /// Atténue le grain sans toucher aux contours.
    pub denoise: bool,
    pub sharpen: bool,
}

/// Trait de gomme : la zone qu'il couvre est effacée et rebouchée d'après ce
/// qui l'entoure. Points en fractions de l'image, rayon en fraction de sa largeur.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub points: Vec<(f32, f32)>,
    pub radius: f32,
}

impl Adjustments {
    /// `true` si l'image garde son cadrage d'origine (ni rotation ni miroir).
    pub fn keeps_geometry(&self) -> bool {
        self.quarter_turns.is_multiple_of(4) && !self.mirrored
    }
}

pub fn apply(picture: &Picture, adjustments: &Adjustments) -> Picture {
    let mut out =
        Picture { width: picture.width, height: picture.height, rgba: picture.rgba.clone() };
    if adjustments.mirrored {
        out = mirror(&out);
    }
    for _ in 0..adjustments.quarter_turns % 4 {
        out = rotate_clockwise(&out);
    }
    // Nettoyage avant les tons, qui amplifieraient les défauts.
    if adjustments.despeckle {
        out = despeckle(&out);
    }
    if adjustments.denoise {
        out = denoise(&out);
    }
    if adjustments.auto_tones {
        stretch_tones(&mut out.rgba);
    }
    adjust_tones(&mut out.rgba, adjustments);
    if adjustments.vignette != 0 {
        vignette(&mut out, adjustments.vignette);
    }
    if adjustments.sharpen {
        out = sharpen(&out);
    }
    out
}

/// Efface les zones couvertes par `strokes` en les rebouchant de proche en
/// proche à partir de leur pourtour, puis en lissant. Convient à un fond uni
/// ou flou ; sur un fond détaillé, la zone rebouchée reste visible.
pub fn erase(picture: &Picture, strokes: &[Stroke]) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let mut rgba = picture.rgba.clone();
    let mut hole = vec![false; w * h];
    for stroke in strokes {
        stamp(&mut hole, w, h, stroke);
    }
    let erased: Vec<usize> = (0..w * h).filter(|&i| hole[i]).collect();
    if erased.is_empty() || erased.len() == w * h {
        return Picture { width: picture.width, height: picture.height, rgba };
    }
    let neighbours = |i: usize| {
        let (x, y) = (i % w, i / w);
        [
            (x > 0).then(|| i - 1),
            (x + 1 < w).then(|| i + 1),
            (y > 0).then(|| i - w),
            (y + 1 < h).then(|| i + w),
        ]
        .into_iter()
        .flatten()
    };
    let mean = |rgba: &[u8], around: &[usize]| -> [u8; 3] {
        std::array::from_fn(|c| {
            (around.iter().map(|&n| rgba[n * 4 + c] as u32).sum::<u32>() / around.len() as u32) as u8
        })
    };

    // Rebouchage couche par couche, du bord vers le centre.
    let mut remaining = erased.clone();
    while !remaining.is_empty() {
        let (layer, rest): (Vec<_>, Vec<_>) =
            remaining.into_iter().partition(|&i| neighbours(i).any(|n| !hole[n]));
        let colours: Vec<[u8; 3]> = layer
            .par_iter()
            .map(|&i| mean(&rgba, &neighbours(i).filter(|&n| !hole[n]).collect::<Vec<_>>()))
            .collect();
        for (&i, colour) in layer.iter().zip(colours) {
            rgba[i * 4..i * 4 + 3].copy_from_slice(&colour);
        }
        layer.iter().for_each(|&i| hole[i] = false);
        remaining = rest;
    }
    // Lissage : chaque pixel rebouché tend vers la moyenne de ses voisins.
    for _ in 0..SMOOTHING_PASSES {
        let colours: Vec<[u8; 3]> = erased
            .par_iter()
            .map(|&i| mean(&rgba, &neighbours(i).collect::<Vec<_>>()))
            .collect();
        for (&i, colour) in erased.iter().zip(colours) {
            rgba[i * 4..i * 4 + 3].copy_from_slice(&colour);
        }
    }
    Picture { width: picture.width, height: picture.height, rgba }
}

const SMOOTHING_PASSES: usize = 24;

/// Marque dans `hole` les pixels couverts par le trait.
/// Points de l'image que couvrent les traits de gomme.
pub fn hole(width: u32, height: u32, strokes: &[Stroke]) -> Vec<bool> {
    let (w, h) = (width as usize, height as usize);
    let mut hole = vec![false; w * h];
    for stroke in strokes {
        stamp(&mut hole, w, h, stroke);
    }
    hole
}

fn stamp(hole: &mut [bool], w: usize, h: usize, stroke: &Stroke) {
    let radius = (stroke.radius * w as f32).max(1.0);
    let to_pixels = |&(x, y): &(f32, f32)| (x * w as f32, y * h as f32);
    let mut disc = |cx: f32, cy: f32| {
        let (x0, x1) = ((cx - radius).max(0.0) as usize, ((cx + radius) as usize).min(w - 1));
        let (y0, y1) = ((cy - radius).max(0.0) as usize, ((cy + radius) as usize).min(h - 1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                if dx * dx + dy * dy <= radius * radius {
                    hole[y * w + x] = true;
                }
            }
        }
    };
    let points: Vec<(f32, f32)> = stroke.points.iter().map(to_pixels).collect();
    if let [only] = points[..] {
        disc(only.0, only.1);
    }
    for pair in points.windows(2) {
        let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
        let steps = (((bx - ax).hypot(by - ay)) / (radius / 2.0)).ceil().max(1.0) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            disc(ax + (bx - ax) * t, ay + (by - ay) * t);
        }
    }
}

fn mirror(picture: &Picture) -> Picture {
    let row = picture.width as usize * 4;
    let mut rgba = picture.rgba.clone();
    rgba.par_chunks_exact_mut(row).for_each(|line| {
        let pixels: Vec<[u8; 4]> =
            line.as_chunks::<4>().0.iter().rev().map(|p| [p[0], p[1], p[2], p[3]]).collect();
        line.copy_from_slice(pixels.as_flattened());
    });
    Picture { width: picture.width, height: picture.height, rgba }
}

/// `picture` pivotée de `quarter_turns` quarts de tour horaires.
pub fn turned(mut picture: Picture, quarter_turns: u8) -> Picture {
    for _ in 0..quarter_turns % 4 {
        picture = rotate_clockwise(&picture);
    }
    picture
}

fn rotate_clockwise(picture: &Picture) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let mut rgba = vec![0u8; picture.rgba.len()];
    // Le pixel (x, y) du résultat vient de (y, h - 1 - x) dans la source.
    rgba.par_chunks_exact_mut(h * 4).enumerate().for_each(|(y, line)| {
        for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let source = ((h - 1 - x) * w + y) * 4;
            pixel.copy_from_slice(&picture.rgba[source..source + 4]);
        }
    });
    Picture { width: picture.height, height: picture.width, rgba }
}

fn adjust_tones(rgba: &mut [u8], a: &Adjustments) {
    let untouched = [a.brightness, a.contrast, a.saturation, a.warmth, a.shadows, a.highlights];
    if untouched == [0; 6] && a.filter == Filter::None {
        return;
    }
    let warmth = a.warmth as f32 / 100.0 * 0.25;
    let (shadows, highlights) = (a.shadows as f32 * 0.7, a.highlights as f32 * 0.7);
    let brightness = a.brightness as f32 * 1.275;
    let contrast = (100 + a.contrast) as f32 / 100.0;
    let saturation = (100 + a.saturation) as f32 / 100.0;
    rgba.par_chunks_exact_mut(4).for_each(|pixel| {
        let mut rgb = [pixel[0] as f32, pixel[1] as f32, pixel[2] as f32];
        for v in &mut rgb {
            *v = (*v + brightness - 128.0) * contrast + 128.0;
        }
        rgb[0] *= 1.0 + warmth;
        rgb[2] *= 1.0 - warmth;
        // Ombres et hautes lumières : un décalage qui s'estompe vers l'autre bout.
        let light = (luma(rgb) / 255.0).clamp(0.0, 1.0);
        let lift = shadows * (1.0 - light).powi(2) + highlights * light.powi(2);
        let luma = luma(rgb) + lift;
        for v in &mut rgb {
            *v = luma + (*v + lift - luma) * saturation;
        }
        let [r, g, b] = rgb;
        let rgb = match a.filter {
            Filter::None => rgb,
            Filter::BlackAndWhite => [luma; 3],
            Filter::Sepia => [
                0.393 * r + 0.769 * g + 0.189 * b,
                0.349 * r + 0.686 * g + 0.168 * b,
                0.272 * r + 0.534 * g + 0.131 * b,
            ],
        };
        for (out, v) in pixel.iter_mut().zip(rgb) {
            *out = v.clamp(0.0, 255.0) as u8;
        }
    });
}

fn luma(rgb: [f32; 3]) -> f32 {
    0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]
}

fn pixel_luma(pixel: &[u8]) -> f32 {
    luma([pixel[0] as f32, pixel[1] as f32, pixel[2] as f32])
}

/// Part des pixels ignorée à chaque bout quand on étire les tons : quelques
/// reflets ou pixels noirs ne doivent pas empêcher la correction.
const CLIPPED: f32 = 0.005;

/// Étire les tons pour que l'image aille du noir au blanc, sans changer les teintes.
fn stretch_tones(rgba: &mut [u8]) {
    let mut histogram = [0usize; 256];
    for pixel in rgba.as_chunks::<4>().0 {
        histogram[pixel_luma(pixel) as usize] += 1;
    }
    let clipped = (rgba.len() / 4) as f32 * CLIPPED;
    // Premier niveau, en partant d'un bout, au-delà de la part ignorée.
    let level = |levels: &[usize]| {
        let mut seen = 0.0;
        levels.iter().copied().find(|&level| {
            seen += histogram[level] as f32;
            seen > clipped
        })
    };
    let ascending: Vec<usize> = (0..256).collect();
    let descending: Vec<usize> = (0..256).rev().collect();
    let (Some(low), Some(high)) = (level(&ascending), level(&descending)) else { return };
    if high <= low + 1 {
        return;
    }
    let scale = 255.0 / (high - low) as f32;
    rgba.par_chunks_exact_mut(4).for_each(|pixel| {
        for v in &mut pixel[..3] {
            *v = ((*v as f32 - low as f32) * scale).clamp(0.0, 255.0) as u8;
        }
    });
}

/// Assombrit (ou éclaircit) progressivement vers les coins.
fn vignette(picture: &mut Picture, amount: i32) {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let strength = amount as f32 / 100.0 * 0.7;
    picture.rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
        let dy = (y as f32 + 0.5) / h as f32 - 0.5;
        for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let dx = (x as f32 + 0.5) / w as f32 - 0.5;
            // 0 au centre, 1 dans les coins.
            let factor = 1.0 - strength * (dx * dx + dy * dy) * 2.0;
            for v in &mut pixel[..3] {
                *v = (*v as f32 * factor).clamp(0.0, 255.0) as u8;
            }
        }
    });
}

/// Écart de luminosité à partir duquel un pixel tranche sur son entourage.
const SPECK_CONTRAST: f32 = 28.0;
/// Écart toléré dans l'entourage pour le dire uni : on ne touche pas aux
/// textures ni aux contours, où un point isolé est sans doute un vrai détail.
const SPECK_BACKDROP: f32 = 22.0;

/// Efface les petits points parasites : un pixel qui tranche sur un entourage
/// uni prend la couleur de cet entourage. La taille des points visés suit
/// celle de l'image (quelques millièmes de sa largeur).
fn despeckle(picture: &Picture) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let source = &picture.rgba;
    let mut rgba = source.clone();
    // Seize points sur un carré autour du pixel, assez loin pour entourer le point.
    let reach = (w.max(h) / 700).max(2);
    let (far, half) = (reach as isize, reach as isize / 2);
    let steps = [-far, -half, 0, half, far];
    let ring: Vec<(isize, isize)> = steps
        .into_iter()
        .flat_map(|dy| steps.into_iter().map(move |dx| (dx, dy)))
        .filter(|(dx, dy)| dx.abs() == far || dy.abs() == far)
        .collect();
    rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
        for x in 0..w {
            // Près des bords, l'entourage est incomplet : on n'y touche pas.
            if x < reach || y < reach || x + reach >= w || y + reach >= h {
                continue;
            }
            let mut around: [(f32, usize); 16] = std::array::from_fn(|n| {
                let (dx, dy) = ring[n];
                let i = ((y as isize + dy) as usize * w + (x as isize + dx) as usize) * 4;
                (pixel_luma(&source[i..]), i)
            });
            around.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            // Entourage uni, hormis quelques points qui peuvent être la tache elle-même.
            let (dark, median, bright) = (around[3], around[around.len() / 2], around[around.len() - 4]);
            let here = pixel_luma(&source[(y * w + x) * 4..]);
            if bright.0 - dark.0 < SPECK_BACKDROP && (here - median.0).abs() > SPECK_CONTRAST {
                line[x * 4..x * 4 + 3].copy_from_slice(&source[median.1..median.1 + 3]);
            }
        }
    });
    Picture { width: picture.width, height: picture.height, rgba }
}

/// Écart en dessous duquel deux pixels voisins sont jugés de la même matière.
const NOISE: i32 = 18;

/// Atténue le grain : chaque pixel devient la moyenne de ses voisins proches
/// en couleur. Les contours, où les voisins diffèrent, restent nets.
fn denoise(picture: &Picture) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let source = &picture.rgba;
    let mut rgba = source.clone();
    rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
        for x in 0..w {
            let here = &source[(y * w + x) * 4..][..3];
            let (mut sum, mut count) = ([0u32; 3], 0u32);
            for ny in y.saturating_sub(2)..(y + 3).min(h) {
                for nx in x.saturating_sub(2)..(x + 3).min(w) {
                    let near = &source[(ny * w + nx) * 4..][..3];
                    if near.iter().zip(here).all(|(a, b)| (*a as i32 - *b as i32).abs() <= NOISE) {
                        (0..3).for_each(|c| sum[c] += near[c] as u32);
                        count += 1;
                    }
                }
            }
            for c in 0..3 {
                line[x * 4 + c] = (sum[c] / count) as u8;
            }
        }
    });
    Picture { width: picture.width, height: picture.height, rgba }
}

/// Accentuation : chaque pixel est renforcé par rapport à ses quatre voisins.
fn sharpen(picture: &Picture) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let source = &picture.rgba;
    let mut rgba = source.clone();
    if w < 3 || h < 3 {
        return Picture { width: picture.width, height: picture.height, rgba };
    }
    rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
        if y == 0 || y == h - 1 {
            return;
        }
        for x in 1..w - 1 {
            let i = (y * w + x) * 4;
            for c in 0..3 {
                let around = source[i + c - 4] as i32
                    + source[i + c + 4] as i32
                    + source[i + c - w * 4] as i32
                    + source[i + c + w * 4] as i32;
                line[x * 4 + c] = (5 * source[i + c] as i32 - around).clamp(0, 255) as u8;
            }
        }
    });
    Picture { width: picture.width, height: picture.height, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Image 2×1 : un pixel rouge puis un pixel bleu.
    fn red_blue() -> Picture {
        Picture { width: 2, height: 1, rgba: vec![255, 0, 0, 255, 0, 0, 255, 255] }
    }

    #[test]
    fn erasing_fills_the_hole_from_its_surroundings() {
        // Fond gris uni, un point noir au centre.
        let mut rgba = [128u8, 128, 128, 255].repeat(9 * 9);
        rgba[(4 * 9 + 4) * 4..][..3].copy_from_slice(&[0, 0, 0]);
        let picture = Picture { width: 9, height: 9, rgba };
        let stroke = Stroke { points: vec![(0.5, 0.5)], radius: 0.2 };
        let out = erase(&picture, std::slice::from_ref(&stroke));
        assert!(out.rgba.chunks_exact(4).all(|p| p == [128, 128, 128, 255]));
        assert_eq!(erase(&picture, &[]).rgba, picture.rgba);
    }

    /// Fond gris uni de 21×21, avec un point de couleur `speck` au centre.
    fn grey_with_speck(speck: [u8; 3]) -> Picture {
        let mut rgba = [120u8, 120, 120, 255].repeat(21 * 21);
        rgba[(10 * 21 + 10) * 4..][..3].copy_from_slice(&speck);
        Picture { width: 21, height: 21, rgba }
    }

    #[test]
    fn despeckle_removes_a_dot_but_keeps_an_edge() {
        let despeckle = Adjustments { despeckle: true, ..Default::default() };
        let cleaned = apply(&grey_with_speck([0, 0, 0]), &despeckle);
        assert!(cleaned.rgba.chunks_exact(4).all(|p| p == [120, 120, 120, 255]));
        // Moitié noire, moitié blanche : la frontière n'est pas une poussière.
        let rgba: Vec<u8> =
            (0..21 * 21).flat_map(|i| if i % 21 < 10 { [0, 0, 0, 255] } else { [255; 4] }).collect();
        let edge = Picture { width: 21, height: 21, rgba };
        assert_eq!(apply(&edge, &despeckle).rgba, edge.rgba);
    }

    #[test]
    fn denoise_smooths_grain_but_not_a_strong_dot() {
        let denoise = Adjustments { denoise: true, ..Default::default() };
        let centre = |picture: &Picture| picture.rgba[(10 * 21 + 10) * 4];
        assert!(centre(&apply(&grey_with_speck([130, 130, 130]), &denoise)) < 125);
        assert_eq!(centre(&apply(&grey_with_speck([255, 255, 255]), &denoise)), 255);
    }

    #[test]
    fn auto_tones_stretch_a_flat_image_to_the_full_range() {
        let rgba: Vec<u8> = (0..100).flat_map(|i| [100 + i as u8 / 2; 3].into_iter().chain([255])).collect();
        let flat = Picture { width: 10, height: 10, rgba };
        let out = apply(&flat, &Adjustments { auto_tones: true, ..Default::default() });
        let lumas: Vec<u8> = out.rgba.chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!((lumas[0], lumas[99]), (0, 255));
    }

    #[test]
    fn warmth_and_vignette_act_where_expected() {
        let grey = grey_with_speck([120, 120, 120]);
        let warm = apply(&grey, &Adjustments { warmth: 100, ..Default::default() });
        assert!(warm.rgba[0] > 120 && warm.rgba[2] < 120);
        let dark = apply(&grey, &Adjustments { vignette: 100, ..Default::default() });
        let centre = (10 * 21 + 10) * 4;
        assert!(dark.rgba[0] < dark.rgba[centre] && dark.rgba[centre] >= 118);
        let lifted = apply(&grey, &Adjustments { shadows: 100, ..Default::default() });
        assert!(lifted.rgba[0] > 120);
    }

    #[test]
    fn default_adjustments_change_nothing() {
        assert_eq!(apply(&red_blue(), &Adjustments::default()).rgba, red_blue().rgba);
    }

    #[test]
    fn mirror_swaps_columns() {
        let out = apply(&red_blue(), &Adjustments { mirrored: true, ..Default::default() });
        assert_eq!(out.rgba, vec![0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn quarter_turn_puts_left_on_top() {
        let out = apply(&red_blue(), &Adjustments { quarter_turns: 1, ..Default::default() });
        assert_eq!((out.width, out.height), (1, 2));
        assert_eq!(out.rgba, vec![255, 0, 0, 255, 0, 0, 255, 255]);
        let back = apply(&red_blue(), &Adjustments { quarter_turns: 4, ..Default::default() });
        assert_eq!(back.rgba, red_blue().rgba);
    }

    #[test]
    fn black_and_white_equalises_channels() {
        let filter = Filter::BlackAndWhite;
        let out = apply(&red_blue(), &Adjustments { filter, ..Default::default() });
        assert!(out.rgba.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
    }
}
