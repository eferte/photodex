//! Regroupement des visages par personne.

use super::{FaceId, MediaId, PersonId};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

/// Ressemblance minimale entre un visage et les visages qui lui ressemblent
/// le plus chez une personne, pour l'y rattacher.
pub const SAME_PERSON: f32 = 0.6;
/// Nombre de visages d'une personne qui doivent appuyer le rattachement.
const SUPPORT: usize = 3;
/// Exigence supplémentaire par appui manquant, quand la personne a moins de
/// [`SUPPORT`] visages : un seul visage ressemblant ne prouve pas grand-chose.
const LONE_PENALTY: f32 = 0.05;
/// Ce que doit valoir un visage face aux exemples d'une personne pour que son
/// prénom soit proposé, sans y rattacher le visage.
pub(super) const OFFERED: f32 = 0.55;
/// Similarité entre deux visages moyens au-delà de laquelle deux groupes sont
/// fusionnés d'office.
pub const SAME_GROUP: f32 = 0.8;
/// Similarité à partir de laquelle un groupe est proposé comme « peut-être la
/// même personne », à confirmer par l'utilisateur.
const MAYBE_SAME: f32 = 0.4;
/// Ressemblance retirée à tout rapprochement avec un visage que
/// l'utilisateur a retiré d'une personne : rattacher ce visage, le proposer,
/// ou dire qu'un autre lui ressemble demande plus de certitude. Ces visages,
/// souvent flous, ressemblent un peu à tout le monde.
const REFUSED_DOUBT: f32 = 0.1;
/// Part d'un cadre de visage tombée dans un autre à partir de laquelle les
/// deux désignent le même visage, si leurs tailles sont proches ([`ALIKE`]).
const NESTED: f32 = 0.8;
/// Part que la surface du petit cadre fait au moins de celle du grand : en
/// dessous, c'est un autre visage, plus loin ou plus petit.
const ALIKE: f32 = 0.2;

pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Visage d'une personne, candidat à la représenter.
pub struct Candidate {
    pub face: FaceId,
    pub embedding: Vec<f32>,
    pub sharpness: f32,
}

/// Visage qui représente le mieux une personne : parmi ses visages nets, le
/// plus proche de son visage moyen. Un profil, un visage masqué ou des
/// lunettes de soleil s'en écartent ; mesuré sur de vraies photos, les plus
/// proches sont de face ou de trois quarts. Sans visage net, les lisibles
/// sont pris, puis tous.
pub fn cover(candidates: &[Candidate]) -> Option<FaceId> {
    let mut mean = vec![0.0; candidates.first()?.embedding.len()];
    for candidate in candidates {
        mean.iter_mut().zip(&candidate.embedding).for_each(|(sum, value)| *sum += value);
    }
    [super::portraits::SHARP, BLURRY, f32::MIN].into_iter().find_map(|floor| {
        let clear = candidates.iter().filter(|candidate| candidate.sharpness >= floor);
        clear.max_by(|a, b| similarity(&a.embedding, &mean).total_cmp(&similarity(&b.embedding, &mean))).map(|best| best.face)
    })
}

/// Surface commune à deux cadres `[x, y, largeur, hauteur]`.
fn shared(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    if w <= 0.0 || h <= 0.0 { 0.0 } else { w * h }
}

/// Intersection sur union de deux cadres `[x, y, largeur, hauteur]`.
pub fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let inter = shared(a, b);
    if inter == 0.0 {
        return 0.0;
    }
    inter / (a[2] * a[3] + b[2] * b[3] - inter)
}

/// Part du plus petit des deux cadres qui tombe dans l'autre.
pub fn covered(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let smallest = (a[2] * a[3]).min(b[2] * b[3]);
    if smallest <= 0.0 { 0.0 } else { shared(a, b) / smallest }
}

/// Vrai si les deux cadres désignent le même visage : ils se recouvrent
/// au-delà de `most`, ou l'un, de taille proche, est dans l'autre.
pub fn same_spot(a: &[f32; 4], b: &[f32; 4], most: f32) -> bool {
    let (one, other) = (a[2] * a[3], b[2] * b[3]);
    overlap(a, b) > most || covered(a, b) >= NESTED && one.min(other) >= ALIKE * one.max(other)
}

/// Empreinte d'un visage et média où il figure.
#[derive(Clone)]
pub struct KnownFace {
    pub media: MediaId,
    pub embedding: Vec<f32>,
    /// Vrai si l'utilisateur a retiré ce visage d'une personne.
    pub refused: bool,
    /// Vrai si un réexamen l'a rangé là, à la suite d'un autre : il ne sert
    /// pas d'exemple tant que l'utilisateur ne l'a pas confirmé.
    pub followed: bool,
}

/// Ressemblance de `face` avec le visage connu `known`, comptée avec
/// [`REFUSED_DOUBT`] en moins si `known` a été retiré d'une personne.
fn likeness(known: &KnownFace, face: &KnownFace) -> f32 {
    similarity(&known.embedding, &face.embedding) - if known.refused { REFUSED_DOUBT } else { 0.0 }
}

struct Group {
    person: PersonId,
    /// Somme des empreintes du groupe ; sa direction est le « visage moyen ».
    sum: Vec<f32>,
    count: usize,
    /// Nombre de ses visages retirés d'une personne, ou qui les ont suivis.
    refused: usize,
}

impl Group {
    /// Visage moyen, normalisé.
    fn centroid(&self) -> Vec<f32> {
        let norm = similarity(&self.sum, &self.sum).sqrt().max(f32::EPSILON);
        self.sum.iter().map(|v| v / norm).collect()
    }

    /// Ressemblance exigée en plus de ce groupe pour le proposer ou le
    /// fondre ailleurs : il est fait pour moitié au
    /// moins de visages refusés ou de leurs suiveurs.
    fn doubt(&self) -> f32 {
        if 2 * self.refused >= self.count { REFUSED_DOUBT } else { 0.0 }
    }
}

/// Groupes existants, auxquels on rattache les nouveaux visages un par un.
#[derive(Default)]
pub struct Groups {
    groups: Vec<Group>,
    index: HashMap<PersonId, usize>,
    /// Tous les visages rattachés, avec l'indice de leur groupe.
    faces: Vec<(usize, KnownFace)>,
    /// Pour chaque personne, les visages que l'utilisateur en a retirés.
    mistakes: HashMap<PersonId, Vec<KnownFace>>,
}

impl Groups {
    pub fn new(assigned: impl IntoIterator<Item = (PersonId, KnownFace)>) -> Self {
        let mut this = Self::default();
        for (person, face) in assigned {
            this.add(person, face);
        }
        this
    }

    /// Tient compte des visages retirés de chaque personne : un visage qui
    /// leur ressemble plus qu'à la personne ne lui est ni rattaché, ni proposé.
    pub fn knowing_mistakes(mut self, refused: impl IntoIterator<Item = (PersonId, KnownFace)>) -> Self {
        for (person, face) in refused {
            self.mistakes.entry(person).or_default().push(face);
        }
        self
    }

    /// Personne à laquelle rattacher `face`, s'il y en a une d'assez sûre.
    pub fn closest(&self, face: &KnownFace) -> Option<PersonId> {
        let sure = self.scores(face).into_iter().filter(|(_, score)| *score >= SAME_PERSON);
        sure.max_by(|a, b| a.1.total_cmp(&b.1)).map(|(person, _)| person)
    }

    /// Personnes que `face` pourrait être, avec ce qu'il vaut face à chacune.
    ///
    /// On compare le visage à chaque exemple, pas à un « visage moyen » : une
    /// moyenne de visages flous finit par ressembler à tout le monde. Sont
    /// écartées les personnes déjà sur la même photo, car personne n'apparaît
    /// deux fois sur une image, et celles dont un visage retiré lui ressemble
    /// plus qu'elles.
    pub(super) fn scores(&self, face: &KnownFace) -> Vec<(PersonId, f32)> {
        let likenesses: Vec<f32> = self
            .faces
            .par_iter()
            .map(|(_, known)| if known.followed { f32::MIN } else { likeness(known, face) })
            .collect();
        // Par groupe : les meilleures ressemblances, en ordre décroissant.
        let mut best = vec![[f32::MIN; SUPPORT]; self.groups.len()];
        let mut on_same_photo = vec![false; self.groups.len()];
        for ((group, known), likeness) in self.faces.iter().zip(likenesses) {
            on_same_photo[*group] |= known.media == face.media;
            let top = &mut best[*group];
            if let Some(rank) = top.iter().position(|kept| likeness > *kept) {
                top[rank..].rotate_right(1);
                top[rank] = likeness;
            }
        }
        self.groups
            .iter()
            .zip(best)
            .zip(on_same_photo)
            .filter(|(_, on_same_photo)| !on_same_photo)
            .filter_map(|((group, top), _)| {
                let found = top.iter().take_while(|likeness| **likeness > f32::MIN).count();
                Some((group.person, worth(&top[..found])?))
            })
            .filter(|(person, score)| !self.mistaken(*person, face, *score))
            .collect()
    }

    /// Vrai si un visage retiré de `person` ressemble à `face` au moins autant que `score`.
    fn mistaken(&self, person: PersonId, face: &KnownFace, score: f32) -> bool {
        let mistakes = self.mistakes.get(&person).into_iter().flatten();
        mistakes.into_iter().any(|gone| similarity(&gone.embedding, &face.embedding) >= score)
    }

    /// Vrai si `person` a de quoi appuyer pleinement un rattachement.
    pub(super) fn well_known(&self, person: PersonId) -> bool {
        self.index.get(&person).is_some_and(|i| self.groups[*i].count >= SUPPORT)
    }

    /// Visage moyen de `person`, normalisé.
    pub(super) fn average(&self, person: PersonId) -> Option<Vec<f32>> {
        Some(self.groups[*self.index.get(&person)?].centroid())
    }

    pub fn add(&mut self, person: PersonId, face: KnownFace) {
        let group = match self.index.get(&person) {
            Some(&i) => {
                self.groups[i].sum.iter_mut().zip(&face.embedding).for_each(|(s, e)| *s += e);
                self.groups[i].count += 1;
                self.groups[i].refused += usize::from(face.refused || face.followed);
                i
            }
            None => {
                self.index.insert(person, self.groups.len());
                self.groups.push(Group { person, sum: face.embedding.clone(), count: 1, refused: usize::from(face.refused || face.followed) });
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
    /// même photo, ni deux groupes que l'utilisateur a dits différents
    /// (`refused`) ; une personne nommée absorbe les anonymes, sinon le plus
    /// gros groupe l'emporte. Un groupe fait de visages refusés doit
    /// ressembler davantage, de [`REFUSED_DOUBT`].
    pub fn merges(&self, named: &HashSet<PersonId>, refused: &[(PersonId, PersonId)]) -> Vec<(PersonId, PersonId)> {
        let centroids: Vec<Vec<f32>> = self.groups.iter().map(Group::centroid).collect();
        let doubts: Vec<f32> = self.groups.iter().map(Group::doubt).collect();
        let mut pairs: Vec<(f32, usize, usize)> = (0..centroids.len())
            .into_par_iter()
            .flat_map_iter(|a| {
                let (centroids, doubts) = (&centroids, &doubts);
                (a + 1..centroids.len()).filter_map(move |b| {
                    let score = similarity(&centroids[a], &centroids[b]);
                    (score >= SAME_GROUP + doubts[a].max(doubts[b])).then_some((score, a, b))
                })
            })
            .collect();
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
        // Pour chaque groupe, ceux qu'il a absorbés (lui compris) et ceux qu'il ne peut pas rejoindre.
        let mut members: Vec<HashSet<usize>> = (0..self.groups.len()).map(|i| HashSet::from([i])).collect();
        let mut foes: Vec<HashSet<usize>> = vec![HashSet::new(); self.groups.len()];
        for (a, b) in refused {
            if let (Some(&a), Some(&b)) = (self.index.get(a), self.index.get(b)) {
                foes[a].insert(b);
                foes[b].insert(a);
            }
        }
        let root = |kept_by: &[usize], mut i: usize| {
            while kept_by[i] != i {
                i = kept_by[i];
            }
            i
        };
        for (_, a, b) in pairs {
            let (a, b) = (root(&kept_by, a), root(&kept_by, b));
            if a == b
                || (is_named[a] && is_named[b])
                || !photos[a].is_disjoint(&photos[b])
                || !foes[a].is_disjoint(&members[b])
            {
                continue;
            }
            let a_wins = if is_named[a] != is_named[b] { is_named[a] } else { sizes[a] >= sizes[b] };
            let (kept, absorbed) = if a_wins { (a, b) } else { (b, a) };
            kept_by[absorbed] = kept;
            sizes[kept] += sizes[absorbed];
            let absorbed_photos = std::mem::take(&mut photos[absorbed]);
            photos[kept].extend(absorbed_photos);
            let (absorbed_members, absorbed_foes) = (std::mem::take(&mut members[absorbed]), std::mem::take(&mut foes[absorbed]));
            members[kept].extend(absorbed_members);
            foes[kept].extend(absorbed_foes);
        }
        (0..self.groups.len())
            .filter_map(|i| {
                let kept = root(&kept_by, i);
                (kept != i).then(|| (self.groups[i].person, self.groups[kept].person))
            })
            .collect()
    }

    /// Personnes classées de la plus à la moins ressemblante à `face`, avec
    /// la moyenne de leurs [`SUPPORT`] meilleures ressemblances. Les visages
    /// de la même photo ne comptent pas : `face` lui-même en fait partie.
    pub fn ranked(&self, face: &KnownFace) -> Vec<(PersonId, f32)> {
        let mut scores: Vec<Vec<f32>> = vec![Vec::new(); self.groups.len()];
        for (group, known) in self.faces.iter().filter(|(_, known)| known.media != face.media) {
            scores[*group].push(likeness(known, face));
        }
        let mut ranked: Vec<(PersonId, f32)> = self
            .groups
            .iter()
            .zip(scores)
            .filter(|(_, scores)| !scores.is_empty())
            .map(|(group, mut scores)| {
                scores.sort_by(|a, b| b.total_cmp(a));
                scores.truncate(SUPPORT);
                (group.person, scores.iter().sum::<f32>() / scores.len() as f32)
            })
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked
    }

    /// Pour chaque visage de `faces`, la personne qui lui ressemble le plus,
    /// avec ce qu'il vaut face à elle, si cela suffit pour poser la question.
    /// Sont écartées celles d'où l'utilisateur a retiré ce visage (`refused`).
    pub fn likely(&self, faces: &[(FaceId, KnownFace)], refused: &HashSet<(FaceId, PersonId)>) -> Vec<Option<(PersonId, f32)>> {
        faces
            .par_iter()
            .map(|(id, face)| {
                let doubt = if face.refused { REFUSED_DOUBT } else { 0.0 };
                self.scores(face)
                    .into_iter()
                    .filter(|(person, score)| score - doubt >= OFFERED && !refused.contains(&(*id, *person)))
                    .max_by(|a, b| a.1.total_cmp(&b.1))
            })
            .collect()
    }

    /// Les `count` paires de personnes de `among` dont les visages moyens se
    /// ressemblent le plus.
    pub fn nearest(&self, among: &HashSet<PersonId>, count: usize) -> Vec<(PersonId, PersonId, f32)> {
        let chosen: Vec<(PersonId, Vec<f32>)> = self
            .groups
            .iter()
            .filter(|group| among.contains(&group.person))
            .map(|group| (group.person, group.centroid()))
            .collect();
        let mut pairs: Vec<(PersonId, PersonId, f32)> = chosen
            .iter()
            .enumerate()
            .flat_map(|(i, (a, first))| {
                chosen[i + 1..].iter().map(move |(b, second)| (*a, *b, similarity(first, second)))
            })
            .collect();
        pairs.sort_by(|x, y| y.2.total_cmp(&x.2));
        pairs.truncate(count);
        pairs
    }

    /// Groupes qui ressemblent à `person`, du plus au moins ressemblant, hors
    /// ceux de `excluded`. Un groupe fait de visages refusés doit ressembler
    /// davantage, de [`REFUSED_DOUBT`].
    pub fn similar_to(&self, person: PersonId, excluded: &HashSet<PersonId>) -> Vec<PersonId> {
        let Some(&i) = self.index.get(&person) else { return Vec::new() };
        let reference = self.groups[i].centroid();
        let mut scored: Vec<(f32, PersonId)> = self
            .groups
            .iter()
            .filter(|group| group.person != person && !excluded.contains(&group.person))
            .map(|group| (similarity(&reference, &group.centroid()) - group.doubt(), group.person))
            .filter(|(score, _)| *score >= MAYBE_SAME)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.into_iter().map(|(_, person)| person).collect()
    }
}

/// Visage rangé chez une personne.
pub struct Placed {
    pub id: FaceId,
    pub face: KnownFace,
    /// Vrai si c'est l'utilisateur qui l'a rangé là : un exemple sûr.
    pub confirmed: bool,
    /// Vrai si l'utilisateur ne sait pas dire qui c'est : ni exemple, ni erreur.
    pub unsure: bool,
    /// Vrai si l'utilisateur a refusé de le voir partir lors d'un réexamen.
    pub kept: bool,
}

/// Où en est un visage : sa personne, et ce que l'utilisateur en a dit.
pub struct FaceState {
    pub id: FaceId,
    pub media: MediaId,
    /// Avec `media`, reconnaît le visage : une nouvelle analyse redonne les identifiants.
    pub sharpness: f64,
    pub person: Option<PersonId>,
    /// Prénom de la personne ; sans prénom, `apart` et `trashed` la décrivent.
    pub name: Option<String>,
    pub apart: bool,
    pub trashed: bool,
    /// Autre visage de la même personne sans prénom, laissé en place par le geste.
    pub beside: Option<FaceId>,
    pub confirmed: bool,
    pub unsure: bool,
    pub discarded: bool,
    /// Personnes qu'il n'est pas, et si le refus visait tout son groupe.
    pub refusals: Vec<(PersonId, bool)>,
}

/// Ce que vaut `face` face aux visages `known` d'une personne ; `None` s'il n'y en a aucun.
pub(super) fn score(face: &KnownFace, known: &[&KnownFace]) -> Option<f32> {
    let mut likenesses: Vec<f32> = known.iter().map(|other| likeness(other, face)).collect();
    likenesses.sort_by(|a, b| b.total_cmp(a));
    likenesses.truncate(SUPPORT);
    worth(&likenesses)
}

/// Moyenne de `best`, les [`SUPPORT`] meilleures ressemblances au plus : moins
/// il y a d'appuis, plus il en faut.
fn worth(best: &[f32]) -> Option<f32> {
    let mean = || best.iter().sum::<f32>() / best.len() as f32;
    (!best.is_empty()).then(|| mean() - LONE_PENALTY * (SUPPORT - best.len()) as f32)
}

/// Mesure des seuils sur les corrections de l'utilisateur : le score de chaque
/// visage retiré d'une personne (`refused`) face aux visages confirmés de
/// celle-ci, puis celui de chaque visage confirmé face aux autres. Un visage
/// sans visage confirmé à lui comparer est laissé de côté.
pub fn calibrate(confirmed: &[(PersonId, KnownFace)], refused: &[(PersonId, KnownFace)]) -> (Vec<f32>, Vec<f32>) {
    let of = |person: PersonId, but: Option<usize>| -> Vec<&KnownFace> {
        let own = confirmed.iter().enumerate().filter(|(i, (owner, _))| *owner == person && Some(*i) != but);
        own.map(|(_, (_, face))| face).collect()
    };
    let wrong = refused.iter().filter_map(|(person, face)| score(face, &of(*person, None))).collect();
    let right =
        confirmed.iter().enumerate().filter_map(|(i, (person, face))| score(face, &of(*person, Some(i)))).collect();
    (wrong, right)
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
    fn the_cover_is_the_clear_face_closest_to_the_average_one() {
        let face = |face, embedding: [f32; 2], sharpness| Candidate { face, embedding: embedding.to_vec(), sharpness };
        // Deux visages de face, un profil très net, un visage de face flou.
        let (front, other, profile, soft) = (face(1, [1.0, 0.0], 400.0), face(2, [0.96, 0.28], 500.0), face(3, [0.0, 1.0], 900.0), face(4, [0.99, 0.1], 30.0));
        assert_eq!(cover(&[front, profile, other, soft]), Some(2));
        // Sans visage net, le plus proche du visage moyen parmi les lisibles.
        let dim = [face(1, [0.0, 1.0], 100.0), face(2, [1.0, 0.0], 40.0), face(3, [0.96, 0.28], 30.0), face(4, [0.98, 0.2], 3.0)];
        assert_eq!(cover(&dim), Some(3));
        assert_eq!(cover(&[]), None);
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
        KnownFace { media, embedding: embedding.to_vec(), refused: false, followed: false }
    }

    fn refused(embedding: [f32; 2]) -> KnownFace {
        KnownFace { refused: true, ..face(embedding) }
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
        let twin = KnownFace { media: 9_000, embedding: vec![1.0, 0.0], refused: false, followed: false };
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
        let mut merges = groups.merges(&HashSet::from([3]), &[]);
        merges.sort();
        assert_eq!(merges, vec![(2, 1), (4, 3)]);
        // L'utilisateur a dit que 2 n'est pas 1 : seul 4 est absorbé.
        assert_eq!(groups.merges(&HashSet::from([3]), &[(1, 2)]), vec![(4, 3)]);
        // Deux groupes vus sur la même photo sont deux personnes différentes.
        let together = [(1, [1.0, 0.0]), (2, [1.0, 0.0])]
            .map(|(person, embedding)| (person, KnownFace { media: 7_000, embedding: embedding.to_vec(), refused: false, followed: false }));
        assert_eq!(Groups::new(together).merges(&HashSet::new(), &[]), vec![]);
        // 3 et 4 tous deux nommés : pas de fusion entre eux.
        assert_eq!(groups.merges(&HashSet::from([1, 2, 3, 4]), &[]), vec![]);
    }

    const ZOE: [f32; 2] = [0.0, 1.0];

    #[test]
    fn corrections_measure_the_thresholds() {
        let paulette = [1.0, 0.0];
        let confirmed = [(1, face(paulette)), (1, face(paulette)), (1, face(paulette)), (1, face(paulette)), (2, face(ZOE))];
        let refused = [(1, face([0.6, 0.8])), (3, face(ZOE))];
        let (wrong, right) = calibrate(&confirmed, &refused);
        // Le refus chez la personne 3 n'a aucun visage confirmé à lui comparer,
        // le visage confirmé de la 2 non plus.
        assert_eq!(wrong.len(), 1);
        assert!((wrong[0] - 0.6).abs() < 1e-6);
        assert_eq!(right, [1.0; 4]);
    }

    #[test]
    fn people_are_ranked_by_resemblance() {
        let mut groups = groups([(1, [1.0, 0.0]), (2, [0.6, 0.8]), (3, [0.0, 1.0])]);
        let asked = face([0.0, 1.0]);
        // Un visage de la même photo ne compte pas, même identique.
        groups.add(1, KnownFace { media: asked.media, embedding: vec![0.0, 1.0], refused: false, followed: false });
        let ranked: Vec<PersonId> = groups.ranked(&asked).into_iter().map(|(person, _)| person).collect();
        assert_eq!(ranked, [3, 2, 1]);
    }

    #[test]
    fn the_nearest_people_come_first() {
        let groups = groups([(1, [1.0, 0.0]), (2, [0.8, 0.6]), (3, [0.0, 1.0]), (4, [1.0, 0.0])]);
        let nearest = groups.nearest(&HashSet::from([1, 2, 3]), 2);
        let pairs: Vec<(PersonId, PersonId)> = nearest.iter().map(|(a, b, _)| (*a, *b)).collect();
        assert_eq!(pairs, [(1, 2), (2, 3)]);
    }

    #[test]
    fn suggests_lookalikes_in_order() {
        let groups = groups([(1, [1.0, 0.0]), (2, [0.8, 0.6]), (3, [0.6, 0.8]), (4, [-1.0, 0.0])]);
        assert_eq!(groups.similar_to(1, &HashSet::new()), vec![2, 3]);
        assert_eq!(groups.similar_to(1, &HashSet::from([2])), vec![3]);
    }

    #[test]
    fn a_refused_face_needs_more_likeness_to_be_offered_or_merged() {
        let paulette = [(1, face([1.0, 0.0])), (1, face([1.0, 0.0]))];
        let with = |other: KnownFace| Groups::new(paulette.clone().into_iter().chain([(2, other)]));
        // À 0,45 de ressemblance, un groupe est proposé ; fait d'un visage refusé, il lui faut 0,5.
        assert_eq!(with(face([0.45, 0.893])).similar_to(1, &HashSet::new()), vec![2]);
        assert!(with(refused([0.45, 0.893])).similar_to(1, &HashSet::new()).is_empty());
        // À 0,85, un groupe est fondu d'office ; fait d'un visage refusé, il lui faut 0,9.
        assert_eq!(with(face([0.85, 0.527])).merges(&HashSet::new(), &[]), vec![(2, 1)]);
        assert!(with(refused([0.85, 0.527])).merges(&HashSet::new(), &[]).is_empty());
        // Un nouveau visage rejoint qui lui ressemble à 0,75 ; à un visage refusé, il lui faut 0,85.
        let lone = |known: KnownFace| Groups::new([(1, known)]);
        let (new, alike) = (face([1.0, 0.0]), [0.75, 0.661]);
        assert_eq!(lone(face(alike)).closest(&new), Some(1));
        assert_eq!(lone(refused(alike)).closest(&new), None);
    }

    #[test]
    fn an_unnamed_face_is_offered_the_name_it_looks_like() {
        let named = groups([(1, [1.0, 0.0]), (2, ZOE)]);
        let none = HashSet::new();
        let likely = |face: KnownFace, refused: &HashSet<(FaceId, PersonId)>| named.likely(&[(7, face)], refused)[0].map(|(person, _)| person);
        assert_eq!(likely(face([0.9, 0.436]), &none), Some(1));
        // Retiré de 1, il n'y est plus proposé ; 2 lui ressemble trop peu.
        assert_eq!(likely(face([0.9, 0.436]), &HashSet::from([(7, 1)])), None);
        // Avec un seul exemple, il faut 0,65 de ressemblance, et 0,75 pour un visage refusé.
        assert_eq!(likely(face([0.714, 0.7]), &HashSet::from([(7, 1)])), Some(2));
        assert_eq!(likely(refused([0.714, 0.7]), &HashSet::from([(7, 1)])), None);
        // Déjà sur la même photo que 1.
        let beside = KnownFace { media: named.faces[0].1.media, ..face([0.95, 0.312]) };
        assert_eq!(likely(beside, &none), None);
    }

    #[test]
    fn a_known_mistake_keeps_its_lookalikes_away() {
        let paulette = [1.0, 0.0];
        let known = || groups([(1, paulette), (1, paulette), (1, paulette)]);
        let (new, asked) = ([0.8, 0.6], |groups: &Groups, new| groups.likely(&[(7, face(new))], &HashSet::new())[0].is_some());
        assert_eq!(known().closest(&face(new)), Some(1));
        // Un visage retiré de Paulette lui ressemble davantage : ni rattaché, ni proposé.
        let warned = known().knowing_mistakes([(1, refused([0.6, 0.8]))]);
        assert_eq!(warned.closest(&face(new)), None);
        assert!(asked(&known(), new) && !asked(&warned, new));
        // Un visage bien plus proche d'elle que de l'erreur la rejoint toujours.
        assert_eq!(warned.closest(&face([0.99, 0.141])), Some(1));
    }

    #[test]
    fn a_follower_is_no_example() {
        let follower = KnownFace { followed: true, ..face(ZOE) };
        let groups = Groups::new([(2, face([1.0, 0.0])), (2, follower.clone()), (2, follower.clone()), (2, follower)]);
        assert_eq!(groups.closest(&face(ZOE)), None);
    }

    #[test]
    fn a_frame_inside_another_is_the_same_face() {
        let (large, inside, beside) = ([0.2, 0.2, 0.4, 0.4], [0.3, 0.3, 0.2, 0.2], [0.55, 0.2, 0.4, 0.4]);
        assert!(overlap(&large, &inside) < 0.3);
        assert!(covered(&large, &inside) > 0.99);
        assert!(same_spot(&large, &inside, 0.3));
        assert!(covered(&large, &beside) < 0.2);
        assert!(!same_spot(&large, &beside, 0.3));
        // Bien plus petit : le visage de quelqu'un d'autre.
        assert!(!same_spot(&large, &[0.3, 0.3, 0.1, 0.1], 0.3));
    }
}
