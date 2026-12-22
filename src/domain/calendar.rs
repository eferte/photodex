//! Calendrier d'une année : la grille de chaque mois, semaines du lundi au dimanche.

use super::Picture;
use super::tidy::seconds;

/// Largeur sur hauteur des photos du calendrier : toutes au même format.
pub const PHOTO_RATIO: f32 = 4.0 / 3.0;
/// Hauteur du cadre où tombe le centre du visage, depuis le haut : un peu
/// au-dessus du milieu, pour garder le buste.
const FACE_HEIGHT: f32 = 0.4;

pub const MONTHS: [&str; 12] = [
    "Janvier", "Février", "Mars", "Avril", "Mai", "Juin", "Juillet", "Août", "Septembre", "Octobre", "Novembre",
    "Décembre",
];
pub const DAYS: [&str; 7] = ["Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi", "Dimanche"];

/// Nombre de jours écoulés entre le 1er janvier 1970 et le 1er du mois.
fn first_day(year: u16, month: u8) -> Option<i64> {
    if !(1..=12).contains(&month) {
        return None;
    }
    Some(seconds(&format!("{year:04}-{month:02}-01 00:00:00"))? / 86_400)
}

/// Semaines du mois `month` (de 1 à 12) : chaque case porte le numéro du
/// jour, ou `None` hors du mois.
pub fn weeks(year: u16, month: u8) -> Vec<[Option<u8>; 7]> {
    let next = if month == 12 { first_day(year + 1, 1) } else { first_day(year, month + 1) };
    let (Some(first), Some(next)) = (first_day(year, month), next) else { return Vec::new() };
    // Le 1er janvier 1970 était un jeudi : rang 3 d'une semaine qui commence le lundi.
    let offset = (first + 3).rem_euclid(7) as usize;
    let days = (next - first) as usize;
    (0..(offset + days).div_ceil(7))
        .map(|week| std::array::from_fn(|column| (week * 7 + column + 1).checked_sub(offset).filter(|day| (1..=days).contains(day)).map(|day| day as u8)))
        .collect()
}

/// `picture` recadrée au format du calendrier : le plus grand cadre qui tient
/// dans la photo, placé pour garder le visage `face` (`[x, y, largeur,
/// hauteur]` en fractions de la photo).
pub fn photo(picture: &Picture, face: [f32; 4]) -> Picture {
    let (full_width, full_height) = (picture.width as f32, picture.height as f32);
    let width = full_width.min(full_height * PHOTO_RATIO).floor().max(1.0);
    let height = (width / PHOTO_RATIO).floor().clamp(1.0, full_height);
    let centre = ((face[0] + face[2] / 2.0) * full_width, (face[1] + face[3] / 2.0) * full_height);
    let left = (centre.0 - width / 2.0).clamp(0.0, full_width - width) as usize;
    let top = (centre.1 - height * FACE_HEIGHT).clamp(0.0, full_height - height) as usize;
    let (width, height) = (width as usize, height as usize);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in top..top + height {
        let start = (row * picture.width as usize + left) * 4;
        rgba.extend_from_slice(&picture.rgba[start..start + width * 4]);
    }
    Picture { width: width as u32, height: height as u32, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_photo_takes_the_same_shape_and_keeps_the_face() {
        // Chaque point porte sa colonne et sa ligne, pour savoir d'où vient le cadre.
        let picture = |width: u32, height: u32| Picture {
            width,
            height,
            rgba: (0..height).flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect(),
        };
        // Photo debout, visage en haut : toute la largeur, le visage à 40 % du cadre.
        let upright = photo(&picture(60, 90), [0.4, 0.3, 0.2, 0.1]);
        assert_eq!((upright.width, upright.height), (60, 45));
        assert_eq!((upright.rgba[0], upright.rgba[1]), (0, 13));
        // Photo large, visage au bord droit : le cadre reste dans la photo.
        let wide = photo(&picture(200, 90), [0.9, 0.4, 0.1, 0.2]);
        assert_eq!((wide.width, wide.height), (120, 90));
        assert_eq!((wide.rgba[0], wide.rgba[1]), (80, 0));
        // Déjà au format : rien ne change.
        let same = photo(&picture(40, 30), [0.0, 0.0, 0.1, 0.1]);
        assert_eq!((same.width, same.height, same.rgba.len()), (40, 30, 40 * 30 * 4));
    }

    #[test]
    fn a_month_is_laid_out_in_weeks_from_monday() {
        // Janvier 2027 commence un vendredi et compte 31 jours.
        let january = weeks(2027, 1);
        assert_eq!(january[0], [None, None, None, None, Some(1), Some(2), Some(3)]);
        assert_eq!(january.last().unwrap(), &[Some(25), Some(26), Some(27), Some(28), Some(29), Some(30), Some(31)]);
        assert_eq!(january.len(), 5);
        // Février 2027 commence un lundi : quatre semaines pleines.
        assert_eq!(weeks(2027, 2).len(), 4);
        assert_eq!(weeks(2027, 2)[3][6], Some(28));
        // Année bissextile, et passage de décembre à l'année suivante.
        assert_eq!(weeks(2028, 2).iter().flatten().flatten().count(), 29);
        assert_eq!(weeks(2027, 12).iter().flatten().flatten().count(), 31);
        assert!(weeks(2027, 13).is_empty());
    }
}
