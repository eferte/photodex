//! Effets d'avatar calculés sans modèle, à partir du portrait lui-même :
//! instantanés, et la personne reste reconnaissable.

use super::Picture;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Effect {
    Pixel,
    Pop,
    Poster,
}

/// Côté de la grille du pixel art, et côté de l'image rendue.
const PIXELS: u32 = 64;
const PIXEL_SIDE: u32 = 768;
/// Couleurs du pixel art, choisies dans le portrait lui-même.
const COLOURS: usize = 16;
/// Côté d'une case du pop art (quatre cases) et de l'affiche.
const TILE: u32 = 384;
const POSTER_SIDE: u32 = 768;

pub type Rgb = [u8; 3];
/// Du plus sombre au plus clair, une palette par case du pop art.
const POP: [[Rgb; 4]; 4] = [
    [[0x1b, 0x1b, 0x5e], [0xe6, 0x1e, 0x6e], [0xff, 0xd2, 0x1f], [0xff, 0xf6, 0xd8]],
    [[0x0d, 0x3b, 0x2e], [0x1f, 0xa7, 0xb5], [0xff, 0x8a, 0x3c], [0xff, 0xe9, 0xf0]],
    [[0x4a, 0x0d, 0x4f], [0xf2, 0x4b, 0x2e], [0x6e, 0xdc, 0x6a], [0xfd, 0xf5, 0xa6]],
    [[0x10, 0x10, 0x10], [0x2c, 0x5f, 0xe0], [0xf7, 0x5b, 0xa8], [0xd9, 0xfb, 0xff]],
];
const POSTER: [Rgb; 5] =
    [[0x0b, 0x2a, 0x45], [0xc8, 0x20, 0x2c], [0x6f, 0x9f, 0xb8], [0xb9, 0xd3, 0xdc], [0xfb, 0xee, 0xcb]];

impl Effect {
    pub const ALL: [Effect; 3] = [Effect::Pixel, Effect::Pop, Effect::Poster];

    pub fn label(self) -> &'static str {
        match self {
            Effect::Pixel => "Pixel art",
            Effect::Pop => "Pop art",
            Effect::Poster => "Affiche",
        }
    }

    /// Nom sous lequel le choix est mémorisé.
    pub fn word(self) -> &'static str {
        match self {
            Effect::Pixel => "pixel",
            Effect::Pop => "pop",
            Effect::Poster => "affiche",
        }
    }

    pub fn from_word(word: &str) -> Option<Effect> {
        Effect::ALL.into_iter().find(|effect| effect.word() == word)
    }

    /// Le portrait carré `portrait`, redessiné.
    pub fn apply(self, portrait: &Picture) -> Picture {
        match self {
            Effect::Pixel => pixel_art(portrait),
            Effect::Pop => pop_art(portrait),
            Effect::Poster => poster(portrait),
        }
    }
}

/// `picture` ramenée à `side` × `side` : chaque point est la moyenne de la
/// zone qu'il couvre (au plus proche si l'image est plus petite).
pub fn shrunk(picture: &Picture, side: u32) -> Vec<Rgb> {
    let (w, h) = (picture.width.max(1) as usize, picture.height.max(1) as usize);
    let side = side as usize;
    let mut out = Vec::with_capacity(side * side);
    for y in 0..side {
        let (y0, y1) = (y * h / side, ((y + 1) * h / side).max(y * h / side + 1).min(h));
        for x in 0..side {
            let (x0, x1) = (x * w / side, ((x + 1) * w / side).max(x * w / side + 1).min(w));
            let mut sum = [0u32; 3];
            for row in y0..y1 {
                for point in picture.rgba[(row * w + x0) * 4..(row * w + x1) * 4].as_chunks::<4>().0 {
                    (0..3).for_each(|c| sum[c] += point[c] as u32);
                }
            }
            let count = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            out.push([0, 1, 2].map(|c| (sum[c] / count) as u8));
        }
    }
    out
}

fn light(colour: Rgb) -> f32 {
    (0.299 * colour[0] as f32 + 0.587 * colour[1] as f32 + 0.114 * colour[2] as f32) / 255.0
}

fn picture(side: u32, colours: impl Iterator<Item = Rgb>) -> Picture {
    let rgba = colours.flat_map(|[r, g, b]| [r, g, b, 255]).collect();
    Picture { width: side, height: side, rgba }
}

/// Lumières de `colours` étirées entre 0 et 1, pour que les tons sombres et
/// clairs soient tous servis quel que soit l'éclairage de la photo.
fn tones(colours: &[Rgb]) -> Vec<f32> {
    let lights: Vec<f32> = colours.iter().map(|colour| light(*colour)).collect();
    let mut sorted = lights.clone();
    sorted.sort_by(f32::total_cmp);
    let at = |part: f32| sorted[((sorted.len() - 1) as f32 * part) as usize];
    let (dark, bright) = (at(0.03), at(0.97));
    lights.into_iter().map(|light| ((light - dark) / (bright - dark).max(0.05)).clamp(0.0, 1.0)).collect()
}

/// Les `COLOURS` couleurs qui résument le mieux `points` : on part de
/// teintes réparties du sombre au clair, puis chacune glisse vers la moyenne
/// des points qui lui sont les plus proches.
fn palette(points: &[Rgb]) -> Vec<[f32; 3]> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| light(*a).total_cmp(&light(*b)));
    let start = |i: usize| sorted[(2 * i + 1) * sorted.len() / (2 * COLOURS)].map(f32::from);
    let mut palette: Vec<[f32; 3]> = (0..COLOURS).map(start).collect();
    for _ in 0..8 {
        let mut sums = vec![([0f32; 3], 0f32); COLOURS];
        for point in points {
            let (sum, count) = &mut sums[nearest(&palette, *point)];
            (0..3).for_each(|c| sum[c] += point[c] as f32);
            *count += 1.0;
        }
        for (colour, (sum, count)) in palette.iter_mut().zip(sums) {
            if count > 0.0 {
                *colour = sum.map(|total| total / count);
            }
        }
    }
    palette
}

fn nearest(palette: &[[f32; 3]], point: Rgb) -> usize {
    let far = |colour: &[f32; 3]| (0..3).map(|c| (colour[c] - point[c] as f32).powi(2)).sum::<f32>();
    (0..palette.len()).min_by(|a, b| far(&palette[*a]).total_cmp(&far(&palette[*b]))).unwrap_or(0)
}

/// Gros carrés et peu de couleurs, façon jeu vidéo ancien.
fn pixel_art(portrait: &Picture) -> Picture {
    let small = shrunk(portrait, PIXELS);
    let palette = palette(&small);
    let drawn: Vec<Rgb> = small.iter().map(|point| palette[nearest(&palette, *point)].map(|c| c.round() as u8)).collect();
    let block = PIXEL_SIDE / PIXELS;
    let at = move |i: u32| drawn[((i / PIXEL_SIDE / block) * PIXELS + (i % PIXEL_SIDE) / block) as usize];
    picture(PIXEL_SIDE, (0..PIXEL_SIDE * PIXEL_SIDE).map(at))
}

/// Quatre fois le portrait, chacun en quatre couleurs vives.
fn pop_art(portrait: &Picture) -> Picture {
    let tones = tones(&shrunk(portrait, TILE));
    let side = TILE * 2;
    picture(
        side,
        (0..side * side).map(|i| {
            let (x, y) = (i % side, i / side);
            let tone = tones[((y % TILE) * TILE + x % TILE) as usize];
            POP[((y / TILE) * 2 + x / TILE) as usize][((tone * 4.0) as usize).min(3)]
        }),
    )
}

/// Grands aplats de cinq couleurs, façon affiche.
fn poster(portrait: &Picture) -> Picture {
    let side = POSTER_SIDE as usize;
    let mut tones = tones(&shrunk(portrait, POSTER_SIDE));
    // Adoucie, pour des aplats aux bords nets plutôt qu'un semis de points.
    for _ in 0..3 {
        let before = tones.clone();
        for y in 0..side {
            for x in 0..side {
                let (x0, x1, y0, y1) = (x.saturating_sub(2), (x + 2).min(side - 1), y.saturating_sub(2), (y + 2).min(side - 1));
                let around = [(x0, y), (x1, y), (x, y0), (x, y1), (x, y)];
                tones[y * side + x] = around.iter().map(|(x, y)| before[y * side + x]).sum::<f32>() / 5.0;
            }
        }
    }
    picture(POSTER_SIDE, tones.into_iter().map(|tone| POSTER[((tone * 5.0) as usize).min(4)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Portrait d'essai : dégradé du noir (à gauche) au blanc (à droite).
    fn gradient(side: u32) -> Picture {
        picture(side, (0..side * side).map(|i| [((i % side) * 255 / (side - 1)) as u8; 3]))
    }

    #[test]
    fn pixel_art_keeps_few_colours_in_big_squares() {
        let drawn = Effect::Pixel.apply(&gradient(200));
        assert_eq!((drawn.width, drawn.height), (PIXEL_SIDE, PIXEL_SIDE));
        let block = (PIXEL_SIDE / PIXELS * 4) as usize;
        assert_eq!(drawn.rgba[..4], drawn.rgba[block - 4..block], "un carré est d'une seule couleur");
        let mut greys: Vec<u8> = drawn.rgba.chunks_exact(4).map(|point| point[0]).collect();
        greys.sort_unstable();
        greys.dedup();
        assert_eq!(greys.len(), COLOURS);
    }

    #[test]
    fn pop_art_and_poster_only_use_their_palettes() {
        let pop = Effect::Pop.apply(&gradient(100));
        assert_eq!(pop.width, TILE * 2);
        // Coin sombre en haut à gauche de la première case, clair au bord droit de la seconde.
        assert_eq!(pop.rgba[..3], POP[0][0]);
        let right = (TILE * 2 - 1) as usize * 4;
        assert_eq!(pop.rgba[right..right + 3], POP[1][3]);
        let poster = Effect::Poster.apply(&gradient(100));
        assert!(poster.rgba.chunks_exact(4).all(|point| POSTER.iter().any(|colour| point[..3] == *colour)));
        assert_eq!(Effect::from_word(Effect::Poster.word()), Some(Effect::Poster));
    }
}
