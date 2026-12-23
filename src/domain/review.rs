//! Réexamen d'une personne après des corrections : lesquels de ses visages
//! ressemblent aux erreurs signalées, et chez qui les ranger.

use super::faces::{Groups, KnownFace, OFFERED, Placed, SAME_PERSON, score, similarity};
use super::{FaceId, MediaId, PersonId};
use rayon::prelude::*;
use std::collections::HashSet;

/// Ressemblance à un visage retiré à partir de laquelle un visage est réexaminé.
const SUSPECT: f32 = 0.4;
/// Avance minimale pour quitter une personne, ou pour préférer un prénom à un autre.
const CLEARLY: f32 = 0.1;

/// Personne à réexaminer après des corrections de l'utilisateur.
pub struct Review {
    pub person: PersonId,
    pub name: Option<String>,
    /// Change à chaque nouvelle correction.
    pub stamp: i64,
    pub faces: Vec<Placed>,
    /// Visages que l'utilisateur lui a retirés, avec la personne où ils sont.
    pub refused: Vec<(PersonId, Placed)>,
}

/// Toutes les personnes, vues par un réexamen.
pub struct Everyone<'a> {
    pub groups: &'a Groups,
    pub named: &'a HashSet<PersonId>,
    /// Visages retirés, chacun avec la personne d'où il l'a été.
    pub refusals: &'a HashSet<(FaceId, PersonId)>,
}

impl Everyone<'_> {
    /// Personnes que ce visage peut rejoindre, la plus ressemblante d'abord.
    fn open_to(&self, placed: &Placed) -> Vec<(PersonId, f32)> {
        let mut open = self.groups.scores(&placed.face);
        open.retain(|(person, _)| !self.refusals.contains(&(placed.id, *person)));
        open.sort_by(|a, b| b.1.total_cmp(&a.1));
        open
    }

    /// La première de `open`, si elle est assez sûre. Un prénom demande une
    /// nette avance sur la suivante ; un inconnu, d'avoir assez de visages.
    fn sure(&self, open: &[(PersonId, f32)]) -> Option<(PersonId, f32)> {
        let (person, score) = *open.first()?;
        let second = open.get(1).map_or(0.0, |(_, score)| *score);
        let clear = if self.named.contains(&person) { score - second >= CLEARLY } else { self.groups.well_known(person) };
        (score >= SAME_PERSON && clear).then_some((person, score))
    }
}

impl Review {
    /// Visages à déplacer, avec leur nouvelle personne.
    ///
    /// Un visage est examiné s'il ressemble à un visage retiré et que
    /// l'utilisateur ne l'a ni confirmé, ni gardé. Il part s'il ressemble
    /// nettement moins à cette personne qu'à une autre, parmi toutes ; à
    /// défaut, s'il ressemble nettement plus au visage retiré, il le rejoint.
    pub fn moves(&self, everyone: &Everyone) -> Vec<(FaceId, PersonId)> {
        let Some(average) = everyone.groups.average(self.person) else { return Vec::new() };
        if self.refused.is_empty() {
            return Vec::new();
        }
        let nearest: Vec<(f32, PersonId)> = self.faces.par_iter().map(|placed| self.nearest_refused(&placed.face)).collect();
        // Une erreur non signalée ressemble plus au visage retiré qu'au visage moyen : elle ne sert pas d'exemple.
        let own: Vec<&KnownFace> = self
            .faces
            .iter()
            .zip(&nearest)
            .filter(|(placed, (near, _))| {
                placed.confirmed || !placed.unsure && !placed.face.followed && *near < similarity(&placed.face.embedding, &average)
            })
            .map(|(placed, _)| &placed.face)
            .collect();
        let found: Vec<(&Placed, PersonId)> = self
            .faces
            .par_iter()
            .zip(&nearest)
            .filter(|(placed, (near, _))| !placed.confirmed && !placed.kept && *near >= SUSPECT)
            .filter_map(|(placed, (near, beside))| {
                let others: Vec<&KnownFace> = own.iter().copied().filter(|known| known.media != placed.face.media).collect();
                let stay = score(&placed.face, &others).unwrap_or(0.0);
                let mut open = everyone.open_to(placed);
                open.retain(|(person, _)| *person != self.person);
                if let Some((person, _)) = everyone.sure(&open).filter(|(_, score)| score - stay >= CLEARLY) {
                    return Some((placed, person));
                }
                let best = open.first().map_or(0.0, |(_, score)| *score);
                let follows = *near >= OFFERED.max(best) && near - stay >= CLEARLY && open.iter().any(|(person, _)| person == beside);
                follows.then_some((placed, *beside))
            })
            .collect();
        let mut taken: HashSet<(PersonId, MediaId)> = HashSet::new();
        found
            .into_iter()
            .filter(|(placed, person)| taken.insert((*person, placed.face.media)))
            .map(|(placed, person)| (placed.id, person))
            .collect()
    }

    /// Parmi les visages retirés restés sans prénom, ceux qu'une personne
    /// nommée réclame nettement : l'inconnu où ils sont, le visage, la personne.
    pub fn recognised(&self, everyone: &Everyone) -> Vec<(PersonId, FaceId, PersonId)> {
        let strangers = self.refused.iter().filter(|(person, placed)| placed.confirmed && !everyone.named.contains(person));
        strangers
            .filter_map(|(stranger, placed)| {
                let mut open = everyone.open_to(placed);
                open.retain(|(person, _)| everyone.named.contains(person) && *person != self.person);
                // Déjà pris une fois pour quelqu'un d'autre : il lui faut une avance de plus.
                let (person, _) = everyone.sure(&open).filter(|(_, score)| *score >= SAME_PERSON + CLEARLY)?;
                Some((*stranger, placed.id, person))
            })
            .collect()
    }

    /// Ressemblance au visage retiré le plus proche, et personne où il est.
    fn nearest_refused(&self, face: &KnownFace) -> (f32, PersonId) {
        let refused = self.refused.iter().map(|(person, gone)| (similarity(&gone.face.embedding, &face.embedding), *person));
        refused.max_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((f32::MIN, self.person))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAULETTE: PersonId = 1;
    const ZOE: PersonId = 2;
    const HELOISE: PersonId = 3;
    const STRANGER: PersonId = 9;

    /// Empreinte à `degrees` d'un axe : 0 pour Paulette, 90 pour Zoé.
    fn at(degrees: f32) -> Vec<f32> {
        vec![degrees.to_radians().cos(), degrees.to_radians().sin()]
    }

    #[derive(Default)]
    struct Album {
        placed: Vec<(PersonId, Placed)>,
        refusals: HashSet<(FaceId, PersonId)>,
    }

    impl Album {
        fn add(&mut self, person: PersonId, degrees: f32) -> &mut Placed {
            let id = self.placed.len() as FaceId + 1;
            let face = KnownFace { media: id, embedding: at(degrees), refused: false, followed: false };
            self.placed.push((person, Placed { id, face, confirmed: false, unsure: false, kept: false }));
            &mut self.placed.last_mut().unwrap().1
        }

        fn crowd(&mut self, person: PersonId, degrees: f32) {
            for _ in 0..4 {
                self.add(person, degrees);
            }
        }

        /// Visage que l'utilisateur a retiré de Paulette, rangé chez `person`.
        fn refuse(&mut self, person: PersonId, degrees: f32) {
            let gone = self.add(person, degrees);
            (gone.confirmed, gone.face.refused) = (true, true);
            let id = gone.id;
            self.refusals.insert((id, PAULETTE));
        }

        fn review<T>(self, of: impl FnOnce(&Review, &Everyone) -> T) -> T {
            let groups = Groups::new(self.placed.iter().map(|(person, placed)| (*person, placed.face.clone())));
            let (faces, others): (Vec<_>, Vec<_>) = self.placed.into_iter().partition(|(person, _)| *person == PAULETTE);
            let refused = others.into_iter().filter(|(_, placed)| self.refusals.contains(&(placed.id, PAULETTE))).collect();
            let faces = faces.into_iter().map(|(_, placed)| placed).collect();
            let named = HashSet::from([PAULETTE, ZOE, HELOISE]);
            let review = Review { person: PAULETTE, name: None, stamp: 0, faces, refused };
            of(&review, &Everyone { groups: &groups, named: &named, refusals: &self.refusals })
        }

        fn moves(self) -> Vec<(FaceId, PersonId)> {
            self.review(|review, everyone| review.moves(everyone))
        }
    }

    /// Paulette a quatre bons visages, puis un cinquième à `degrees`.
    fn paulette_and_one(degrees: f32) -> Album {
        let mut album = Album::default();
        album.crowd(PAULETTE, 0.0);
        album.add(PAULETTE, degrees);
        album
    }

    #[test]
    fn a_lookalike_goes_to_whoever_it_looks_like_among_everyone() {
        // Le visage retiré est resté sans nom, mais Zoé est connue.
        let mut album = paulette_and_one(88.0);
        album.crowd(ZOE, 90.0);
        album.refuse(STRANGER, 80.0);
        assert_eq!(album.moves(), [(5, ZOE)]);
    }

    #[test]
    fn a_lookalike_of_nobody_known_follows_the_refused_face() {
        let mut album = paulette_and_one(88.0);
        album.refuse(STRANGER, 80.0);
        assert_eq!(album.moves(), [(5, STRANGER)]);
    }

    #[test]
    fn a_lone_stranger_takes_nobody() {
        let mut album = paulette_and_one(50.0);
        album.add(8, 50.0);
        album.refuse(STRANGER, 110.0);
        assert_eq!(album.moves(), []);
    }

    #[test]
    fn a_face_between_two_names_takes_neither() {
        let mut album = paulette_and_one(80.0);
        album.crowd(ZOE, 90.0);
        album.crowd(HELOISE, 70.0);
        album.refuse(STRANGER, 110.0);
        assert_eq!(album.moves(), []);
    }

    #[test]
    fn a_typical_face_refused_by_mistake_empties_nobody() {
        let mut album = Album::default();
        for degrees in [-20.0, -10.0, 0.0, 10.0, 20.0] {
            album.add(PAULETTE, degrees);
        }
        album.refuse(STRANGER, 1.0);
        assert_eq!(album.moves(), []);
    }

    #[test]
    fn confirmed_and_kept_faces_stay() {
        for settle in [|placed: &mut Placed| placed.confirmed = true, |placed: &mut Placed| placed.kept = true] {
            let mut album = paulette_and_one(88.0);
            settle(&mut album.placed[4].1);
            album.refuse(ZOE, 90.0);
            assert_eq!(album.moves(), []);
        }
    }

    #[test]
    fn followers_attract_nobody() {
        // Zoé n'a pour elle que des visages venus à la suite d'un autre.
        let with_zoe = |followed: bool| {
            let mut album = paulette_and_one(50.0);
            (0..4).for_each(|_| album.add(ZOE, 50.0).face.followed = followed);
            album.refuse(STRANGER, 100.0);
            album.moves()
        };
        assert_eq!(with_zoe(false), [(5, ZOE)]);
        assert_eq!(with_zoe(true), []);
    }

    #[test]
    fn a_face_never_returns_where_it_was_refused() {
        let mut album = paulette_and_one(88.0);
        album.crowd(ZOE, 90.0);
        album.refuse(STRANGER, 80.0);
        album.refusals.insert((5, ZOE));
        assert_eq!(album.moves(), [(5, STRANGER)]);
    }

    #[test]
    fn nobody_is_put_twice_on_a_photo() {
        let mut album = paulette_and_one(88.0);
        album.add(PAULETTE, 89.0).face.media = 5;
        album.crowd(ZOE, 90.0);
        album.refuse(STRANGER, 80.0);
        assert_eq!(album.moves(), [(5, ZOE)]);

        let mut album = paulette_and_one(88.0);
        album.crowd(ZOE, 90.0);
        album.placed[5].1.face.media = 5;
        album.refuse(ZOE, 80.0);
        assert_eq!(album.moves(), []);
    }

    #[test]
    fn a_refused_face_finds_its_name_when_it_is_clear() {
        let recognised = |degrees: f32, beside: Option<f32>| {
            let mut album = paulette_and_one(0.0);
            album.crowd(ZOE, 90.0);
            beside.into_iter().for_each(|degrees| album.crowd(HELOISE, degrees));
            album.refuse(STRANGER, degrees);
            album.review(|review, everyone| review.recognised(everyone)).into_iter().map(|(_, _, person)| person).collect::<Vec<_>>()
        };
        assert_eq!(recognised(88.0, None), [ZOE]);
        assert_eq!(recognised(40.0, None), [0; 0]);
        assert_eq!(recognised(85.0, Some(80.0)), [0; 0]);
    }
}
