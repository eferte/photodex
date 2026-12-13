//! Regroupement des visages par personne.

use super::{MediaId, PersonId};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

/// Ressemblance minimale entre un visage et les visages qui lui ressemblent
/// le plus chez une personne, pour l'y rattacher.
const SAME_PERSON: f32 = 0.5;
/// Nombre de visages d'une personne qui doivent appuyer le rattachement.
const SUPPORT: usize = 3;
/// Exigence supplémentaire par appui manquant, quand la personne a moins de
/// [`SUPPORT`] visages : un seul visage ressemblant ne prouve pas grand-chose.
const LONE_PENALTY: f32 = 0.05;
/// Similarité entre deux visages moyens au-delà de laquelle deux groupes sont
/// fusionnés d'office.
const SAME_GROUP: f32 = 0.7;
/// Similarité à partir de laquelle un groupe est proposé comme « peut-être la
/// même personne », à confirmer par l'utilisateur.
const MAYBE_SAME: f32 = 0.4;

pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Intersection sur union de deux cadres `[x, y, largeur, hauteur]`.
pub fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let inter = w * h;
    inter / (a[2] * a[3] + b[2] * b[3] - inter)
}

/// Empreinte d'un visage et média où il figure.
#[derive(Clone)]
pub struct KnownFace {
    pub media: MediaId,
    pub embedding: Vec<f32>,
}

struct Group {
    person: PersonId,
    /// Somme des empreintes du groupe ; sa direction est le « visage moyen ».
    sum: Vec<f32>,
    count: usize,
}

impl Group {
    /// Visage moyen, normalisé.
    fn centroid(&self) -> Vec<f32> {
        let norm = similarity(&self.sum, &self.sum).sqrt().max(f32::EPSILON);
        self.sum.iter().map(|v| v / norm).collect()
    }
}

/// Groupes existants, auxquels on rattache les nouveaux visages un par un.
#[derive(Default)]
pub struct Groups {
    groups: Vec<Group>,
    index: HashMap<PersonId, usize>,
    /// Tous les visages rattachés, avec l'indice de leur groupe.
    faces: Vec<(usize, KnownFace)>,
}

impl Groups {
    pub fn new(assigned: impl IntoIterator<Item = (PersonId, KnownFace)>) -> Self {
        let mut this = Self::default();
        for (person, face) in assigned {
            this.add(person, face);
        }
        this
    }

    /// Personne à laquelle rattacher `face`, s'il y en a une d'assez sûre.
    ///
    /// On compare le visage à chaque visage connu, pas à un « visage moyen » :
    /// une moyenne de visages flous finit par ressembler à tout le monde. Une
    /// personne est retenue si ses [`SUPPORT`] visages les plus ressemblants
    /// le sont assez en moyenne. Elle est écartée si elle figure déjà sur la
    /// même photo : personne n'apparaît deux fois sur une image.
    pub fn closest(&self, face: &KnownFace) -> Option<PersonId> {
        let scores: Vec<f32> = self
            .faces
            .par_iter()
            .map(|(_, known)| similarity(&known.embedding, &face.embedding))
            .collect();
        // Par groupe : les meilleures ressemblances, en ordre décroissant.
        let mut best = vec![[f32::MIN; SUPPORT]; self.groups.len()];
        let mut on_same_photo = vec![false; self.groups.len()];
        for ((group, known), score) in self.faces.iter().zip(scores) {
            on_same_photo[*group] |= known.media == face.media;
            let top = &mut best[*group];
            if let Some(rank) = top.iter().position(|kept| score > *kept) {
                top[rank..].rotate_right(1);
                top[rank] = score;
            }
        }
        self.groups
            .iter()
            .zip(best)
            .zip(on_same_photo)
            .filter(|(_, on_same_photo)| !on_same_photo)
            .map(|((group, top), _)| {
                let support = group.count.min(SUPPORT);
                let mean = top[..support].iter().sum::<f32>() / support as f32;
                (group.person, mean - LONE_PENALTY * (SUPPORT - support) as f32)
            })
            .filter(|(_, score)| *score >= SAME_PERSON)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(person, _)| person)
    }

    pub fn add(&mut self, person: PersonId, face: KnownFace) {
        let group = match self.index.get(&person) {
            Some(&i) => {
                self.groups[i].sum.iter_mut().zip(&face.embedding).for_each(|(s, e)| *s += e);
                self.groups[i].count += 1;
                i
            }
            None => {
                self.index.insert(person, self.groups.len());
                self.groups.push(Group { person, sum: face.embedding.clone(), count: 1 });
                self.groups.len() - 1
            }
        };
        self.faces.push((group, face));
    }
}

impl Groups {
    /// Fusions à faire entre groupes quasi identiques, sous la forme
    /// `(groupe absorbé, groupe conservé)`. Deux personnes nommées (`named`)
    /// ne sont jamais fusionnées entre elles, ni deux groupes présents sur une
    /// même photo ; une personne nommée absorbe les anonymes, sinon le plus
    /// gros groupe l'emporte.
    pub fn merges(&self, named: &HashSet<PersonId>) -> Vec<(PersonId, PersonId)> {
        let centroids: Vec<Vec<f32>> = self.groups.iter().map(Group::centroid).collect();
        let mut pairs = Vec::new();
        for a in 0..centroids.len() {
            for b in a + 1..centroids.len() {
                let score = similarity(&centroids[a], &centroids[b]);
                if score >= SAME_GROUP {
                    pairs.push((score, a, b));
                }
            }
        }
        pairs.sort_by(|x, y| y.0.total_cmp(&x.0));

        // Chaque groupe pointe vers celui qui l'a absorbé (lui-même au départ).
        let mut kept_by: Vec<usize> = (0..self.groups.len()).collect();
        let is_named: Vec<bool> =
            self.groups.iter().map(|group| named.contains(&group.person)).collect();
        let mut sizes: Vec<usize> = self.groups.iter().map(|group| group.count).collect();
        let mut photos: Vec<HashSet<MediaId>> = vec![HashSet::new(); self.groups.len()];
        for (group, face) in &self.faces {
            photos[*group].insert(face.media);
        }
        let root = |kept_by: &[usize], mut i: usize| {
            while kept_by[i] != i {
                i = kept_by[i];
            }
            i
        };
        for (_, a, b) in pairs {
            let (a, b) = (root(&kept_by, a), root(&kept_by, b));
            if a == b || (is_named[a] && is_named[b]) || !photos[a].is_disjoint(&photos[b]) {
                continue;
            }
            let a_wins = if is_named[a] != is_named[b] { is_named[a] } else { sizes[a] >= sizes[b] };
            let (kept, absorbed) = if a_wins { (a, b) } else { (b, a) };
            kept_by[absorbed] = kept;
            sizes[kept] += sizes[absorbed];
            let absorbed_photos = std::mem::take(&mut photos[absorbed]);
            photos[kept].extend(absorbed_photos);
        }
        (0..self.groups.len())
            .filter_map(|i| {
                let kept = root(&kept_by, i);
                (kept != i).then(|| (self.groups[i].person, self.groups[kept].person))
            })
            .collect()
    }

    /// Groupes qui ressemblent à `person`, du plus au moins ressemblant, hors
    /// ceux de `excluded`.
    pub fn similar_to(&self, person: PersonId, excluded: &HashSet<PersonId>) -> Vec<PersonId> {
        let Some(&i) = self.index.get(&person) else { return Vec::new() };
        let reference = self.groups[i].centroid();
        let mut scored: Vec<(f32, PersonId)> = self
            .groups
            .iter()
            .filter(|group| group.person != person && !excluded.contains(&group.person))
            .map(|group| (similarity(&reference, &group.centroid()), group.person))
            .filter(|(score, _)| *score >= MAYBE_SAME)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.into_iter().map(|(_, person)| person).collect()
    }
}

/// Netteté en dessous de laquelle un visage est trop flou pour être proposé.
/// Réglé sur de vraies photos : les portraits très flous sont sous 20, les
/// portraits simplement doux au-dessus de 30.
pub const BLURRY: f32 = 25.0;

/// Netteté d'un portrait en niveaux de gris (`width` pixels par ligne) :
/// variance des écarts entre chaque pixel et ses quatre voisins. Un visage net
/// a des contours francs, donc de grands écarts ; un visage flou, presque aucun.
pub fn sharpness(gray: &[u8], width: usize) -> f32 {
    let height = gray.len() / width.max(1);
    if width < 3 || height < 3 {
        return 0.0;
    }
    let at = |x: usize, y: usize| f32::from(gray[y * width + x]);
    let mut edges = Vec::with_capacity((width - 2) * (height - 2));
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            edges.push(4.0 * at(x, y) - at(x - 1, y) - at(x + 1, y) - at(x, y - 1) - at(x, y + 1));
        }
    }
    let mean = edges.iter().sum::<f32>() / edges.len() as f32;
    edges.iter().map(|edge| (edge - mean).powi(2)).sum::<f32>() / edges.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkerboard_is_sharper_than_a_gradient() {
        let board: Vec<u8> = (0..64).map(|i| if (i / 8 + i % 8) % 2 == 0 { 0 } else { 255 }).collect();
        let gradient: Vec<u8> = (0..64).map(|i| (i % 8 * 30) as u8).collect();
        assert!(sharpness(&board, 8) > 1000.0);
        assert!(sharpness(&gradient, 8) < 1.0);
    }

    #[test]
    fn overlap_of_rectangles() {
        assert_eq!(overlap(&[0.0, 0.0, 2.0, 2.0], &[0.0, 0.0, 2.0, 2.0]), 1.0);
        assert_eq!(overlap(&[0.0, 0.0, 1.0, 1.0], &[5.0, 5.0, 1.0, 1.0]), 0.0);
    }

    /// Visage d'empreinte `embedding`, chacun sur sa propre photo.
    fn face(embedding: [f32; 2]) -> KnownFace {
        static NEXT_MEDIA: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
        let media = NEXT_MEDIA.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        KnownFace { media, embedding: embedding.to_vec() }
    }

    fn groups<const N: usize>(faces: [(PersonId, [f32; 2]); N]) -> Groups {
        Groups::new(faces.map(|(person, embedding)| (person, face(embedding))))
    }

    #[test]
    fn attaches_similar_faces_and_rejects_others() {
        let mut groups = groups([(1, [1.0, 0.0]), (2, [0.0, 1.0])]);
        assert_eq!(groups.closest(&face([0.9, 0.436])), Some(1));
        assert_eq!(groups.closest(&face([-1.0, 0.0])), None);
        groups.add(3, face([-1.0, 0.0]));
        assert_eq!(groups.closest(&face([-1.0, 0.0])), Some(3));
    }

    #[test]
    fn one_lookalike_in_a_crowd_is_not_enough() {
        // Un seul visage du groupe ressemble : ses autres visages ne suivent pas.
        let groups = groups([(1, [1.0, 0.0]), (1, [0.0, 1.0]), (1, [0.0, 1.0])]);
        assert_eq!(groups.closest(&face([1.0, 0.0])), None);
    }

    #[test]
    fn nobody_appears_twice_on_a_photo() {
        let mut groups = groups([(1, [1.0, 0.0])]);
        let twin = KnownFace { media: 9_000, embedding: vec![1.0, 0.0] };
        groups.add(1, twin.clone());
        assert_eq!(groups.closest(&twin), None);
    }

    #[test]
    fn merges_near_identical_groups_but_never_two_named() {
        let groups = groups([
            (1, [1.0, 0.0]),
            (1, [1.0, 0.0]),
            (2, [0.99, 0.14]),
            (3, [0.0, 1.0]),
            (4, [0.14, 0.99]),
        ]);
        // 2 rejoint 1 (plus gros) ; 3 est nommé et absorbe 4.
        let mut merges = groups.merges(&HashSet::from([3]));
        merges.sort();
        assert_eq!(merges, vec![(2, 1), (4, 3)]);
        // Deux groupes vus sur la même photo sont deux personnes différentes.
        let together = [(1, [1.0, 0.0]), (2, [1.0, 0.0])]
            .map(|(person, embedding)| (person, KnownFace { media: 7_000, embedding: embedding.to_vec() }));
        assert_eq!(Groups::new(together).merges(&HashSet::new()), vec![]);
        // 3 et 4 tous deux nommés : pas de fusion entre eux.
        assert_eq!(groups.merges(&HashSet::from([1, 2, 3, 4])), vec![]);
    }

    #[test]
    fn suggests_lookalikes_in_order() {
        let groups = groups([(1, [1.0, 0.0]), (2, [0.8, 0.6]), (3, [0.6, 0.8]), (4, [-1.0, 0.0])]);
        assert_eq!(groups.similar_to(1, &HashSet::new()), vec![2, 3]);
        assert_eq!(groups.similar_to(1, &HashSet::from([2])), vec![3]);
    }
}
