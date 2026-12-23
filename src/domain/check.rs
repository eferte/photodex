//! Vérification des visages d'une personne par l'utilisateur : dans quel
//! ordre les lui montrer, et la vue élargie autour d'un visage.

use super::faces::{Placed, similarity};
use super::{FaceId, MediaId, Picture};
use std::collections::HashSet;

/// Côté de la vue élargie, en côtés de visage.
const WIDER: f32 = 4.0;

/// Ce qui reste à vérifier chez une personne.
pub struct ToCheck {
    /// Visages jamais tranchés, les plus douteux d'abord.
    pub waiting: Vec<(FaceId, MediaId)>,
    /// Visages dont l'utilisateur a dit qu'il ne savait pas, dans le même ordre.
    pub aside: Vec<(FaceId, MediaId)>,
    pub confirmed: usize,
}

pub fn to_check(faces: &[Placed]) -> ToCheck {
    let unsure: HashSet<FaceId> = faces.iter().filter(|placed| placed.unsure).map(|placed| placed.id).collect();
    let (aside, waiting) = doubtful_first(faces).into_iter().partition(|(face, _)| unsure.contains(face));
    ToCheck { waiting, aside, confirmed: faces.iter().filter(|placed| placed.confirmed).count() }
}

/// Visages non confirmés de `faces`, du moins au plus ressemblant au visage
/// moyen de la personne : les erreurs viennent d'abord. Le visage moyen est
/// celui des visages confirmés, s'il y en a.
fn doubtful_first(faces: &[Placed]) -> Vec<(FaceId, MediaId)> {
    let sure = faces.iter().any(|placed| placed.confirmed);
    let mut mean = vec![0.0; faces.first().map_or(0, |placed| placed.face.embedding.len())];
    for placed in faces.iter().filter(|placed| placed.confirmed || !sure) {
        mean.iter_mut().zip(&placed.face.embedding).for_each(|(sum, value)| *sum += value);
    }
    let mut unsure: Vec<(f32, &Placed)> =
        faces.iter().filter(|placed| !placed.confirmed).map(|placed| (similarity(&placed.face.embedding, &mean), placed)).collect();
    unsure.sort_by(|a, b| a.0.total_cmp(&b.0));
    unsure.into_iter().map(|(_, placed)| (placed.id, placed.face.media)).collect()
}

/// Carré de `picture` autour du visage `face` (`[x, y, largeur, hauteur]` en
/// fractions), large de [`WIDER`] visages, et le cadre du visage dans ce carré.
pub fn surroundings(picture: &Picture, face: [f32; 4]) -> (Picture, [f32; 4]) {
    let (width, height) = (picture.width as f32, picture.height as f32);
    let (face_width, face_height) = (face[2] * width, face[3] * height);
    let side = (face_width.max(face_height) * WIDER).min(width.min(height)).floor().max(1.0);
    let left = ((face[0] * width + face_width / 2.0) - side / 2.0).clamp(0.0, width - side).floor();
    let top = ((face[1] * height + face_height / 2.0) - side / 2.0).clamp(0.0, height - side).floor();
    let (from, rows, across) = (left as usize, top as usize, side as usize);
    let mut rgba = Vec::with_capacity(across * across * 4);
    for row in rows..rows + across {
        let start = (row * picture.width as usize + from) * 4;
        rgba.extend_from_slice(&picture.rgba[start..start + across * 4]);
    }
    let within = [(face[0] * width - left) / side, (face[1] * height - top) / side, face_width / side, face_height / side];
    (Picture { width: side as u32, height: side as u32, rgba }, within)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::faces::KnownFace;

    fn placed(id: FaceId, embedding: [f32; 2], confirmed: bool) -> Placed {
        Placed { id, face: KnownFace { media: 100 + id, embedding: embedding.to_vec(), refused: false, followed: false }, confirmed, unsure: false, kept: false }
    }

    #[test]
    fn the_least_likely_faces_come_first_and_confirmed_ones_are_left_out() {
        let faces = [placed(1, [1.0, 0.0], true), placed(2, [0.9, 0.436], false), placed(3, [0.0, 1.0], false), placed(4, [0.6, 0.8], false)];
        assert_eq!(doubtful_first(&faces), [(3, 103), (4, 104), (2, 102)]);
        // Sans visage confirmé, la moyenne de tous sert de repère.
        let unsure = [placed(1, [1.0, 0.0], false), placed(2, [1.0, 0.0], false), placed(3, [0.0, 1.0], false)];
        assert_eq!(doubtful_first(&unsure)[0], (3, 103));
        assert!(doubtful_first(&[]).is_empty());
    }

    #[test]
    fn the_wider_view_is_a_square_around_the_face_kept_inside_the_photo() {
        let picture = Picture {
            width: 200,
            height: 100,
            rgba: (0..100u32).flat_map(|y| (0..200u32).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect(),
        };
        let (wider, within) = surroundings(&picture, [0.45, 0.4, 0.1, 0.2]);
        assert_eq!((wider.width, wider.height), (80, 80));
        // Le visage, centré en (100, 50), reste au milieu : le carré part de (60, 10).
        assert_eq!(wider.rgba[..2], [60, 10]);
        assert_eq!(within, [0.375, 0.375, 0.25, 0.25]);
        // Près d'un bord, le carré reste dans la photo.
        let (edge, within) = surroundings(&picture, [0.0, 0.0, 0.1, 0.2]);
        assert_eq!((edge.rgba[..2].to_vec(), within[0]), (vec![0, 0], 0.0));
        // Un visage qui remplit la photo : le plus grand carré possible.
        assert_eq!(surroundings(&picture, [0.0, 0.0, 1.0, 1.0]).0.width, 100);
    }
}
