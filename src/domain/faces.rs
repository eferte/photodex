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
    /// Nombre de ses visages que l'utilisateur a retirés d'une personne.
    refused: usize,
}

impl Group {
    /// Visage moyen, normalisé.
    fn centroid(&self) -> Vec<f32> {
        let norm = similarity(&self.sum, &self.sum).sqrt().max(f32::EPSILON);
        self.sum.iter().map(|v| v / norm).collect()
    }

    /// Ressemblance exigée en plus de ce groupe pour le proposer ou le
    /// fondre ailleurs : il est fait pour moitié au moins de visages refusés.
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
            .map(|(_, known)| likeness(known, face))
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
                self.groups[i].refused += usize::from(face.refused);
                i
            }
            None => {
                self.index.insert(person, self.groups.len());
                self.groups.push(Group { person, sum: face.embedding.clone(), count: 1, refused: usize::from(face.refused) });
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

    /// Pour chaque visage de `faces`, la personne dont le visage moyen lui
    /// ressemble le plus, avec cette ressemblance, si elle suffit pour poser la
    /// question. Sont écartées celles qui figurent déjà sur la même photo et
    /// celles d'où l'utilisateur a retiré ce visage (`refused`).
    pub fn likely(&self, faces: &[(FaceId, KnownFace)], refused: &HashSet<(FaceId, PersonId)>) -> Vec<Option<(PersonId, f32)>> {
        let centroids: Vec<Vec<f32>> = self.groups.iter().map(Group::centroid).collect();
        let mut photos: Vec<HashSet<MediaId>> = vec![HashSet::new(); self.groups.len()];
        for (group, face) in &self.faces {
            photos[*group].insert(face.media);
        }
        faces
            .par_iter()
            .map(|(id, face)| {
                let doubt = if face.refused { REFUSED_DOUBT } else { 0.0 };
                self.groups
                    .iter()
                    .zip(&centroids)
                    .zip(&photos)
                    .filter(|((group, _), photos)| !photos.contains(&face.media) && !refused.contains(&(*id, group.person)))
                    .map(|((group, centroid), _)| (group.person, similarity(centroid, &face.embedding) - doubt))
                    .filter(|(_, score)| *score >= MAYBE_SAME)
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

/// Avance minimale d'une autre personne sur celle où le visage est rangé pour
/// qu'il change de personne lors d'un réexamen.
const CLEARLY_OTHER: f32 = 0.1;
/// Ressemblance retirée, au réexamen, à l'appui de visages que l'utilisateur
/// n'a pas confirmés : il faut 0,65 pour les rejoindre, contre 0,6.
const UNSEEN_DOUBT: f32 = 0.05;

/// Visage rangé chez une personne.
pub struct Placed {
    pub id: FaceId,
    pub face: KnownFace,
    /// Vrai si c'est l'utilisateur qui l'a rangé là : un exemple sûr.
    pub confirmed: bool,
    /// Vrai si l'utilisateur ne sait pas dire qui c'est : ni exemple, ni erreur.
    pub unsure: bool,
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

/// Personne où sont partis des visages que l'utilisateur a retirés d'une autre.
pub struct Rival {
    pub person: PersonId,
    pub name: Option<String>,
    pub faces: Vec<Placed>,
}

/// Personne à réexaminer après des corrections de l'utilisateur.
pub struct Review {
    pub name: Option<String>,
    /// Change à chaque nouvelle correction.
    pub stamp: i64,
    pub faces: Vec<Placed>,
    pub rivals: Vec<Rival>,
}

impl Review {
    /// Visages à déplacer, avec leur nouvelle personne : ceux qui ressemblent
    /// nettement plus aux visages d'une rivale qu'aux visages confirmés de la
    /// personne. Chez la rivale, les visages confirmés comptent pleinement ;
    /// les autres comptent avec [`UNSEEN_DOUBT`] de ressemblance en moins, et
    /// [`REFUSED_DOUBT`] de plus si la rivale n'est connue que par des visages
    /// refusés ailleurs : ceux qui les ont suivis en attireraient d'autres. Les
    /// visages confirmés restent où l'utilisateur les a mis, et un visage
    /// déplacé ici reste non confirmé.
    pub fn moves(&self) -> Vec<(FaceId, PersonId)> {
        let own: Vec<&KnownFace> = examples(&self.faces);
        let rivals: Vec<(&Rival, Vec<&KnownFace>, Vec<&KnownFace>)> = self
            .rivals
            .iter()
            .map(|rival| (rival, examples(&rival.faces), rival.faces.iter().map(|placed| &placed.face).collect()))
            .collect();
        let mut on_photo: HashSet<(PersonId, MediaId)> = self
            .rivals
            .iter()
            .flat_map(|rival| rival.faces.iter().map(|placed| (rival.person, placed.face.media)))
            .collect();
        let unsure: Vec<&Placed> = self.faces.iter().filter(|placed| !placed.confirmed).collect();
        // Pour chaque visage, les rivales qu'il pourrait rejoindre ; le calcul est réparti sur les cœurs.
        let likely: Vec<Vec<(PersonId, f32)>> = unsure
            .par_iter()
            .map(|placed| {
                let stay = support(&placed.face, &own).map_or(0.0, |(mean, _)| mean);
                rivals
                    .iter()
                    .filter_map(|(rival, sure, all)| {
                        let seen = score(&placed.face, sure);
                        let doubt = if sure.iter().all(|known| known.refused) { UNSEEN_DOUBT + REFUSED_DOUBT } else { UNSEEN_DOUBT };
                        let unseen = score(&placed.face, all).map(|score| score - doubt);
                        Some((rival.person, seen.into_iter().chain(unseen).max_by(f32::total_cmp)?))
                    })
                    .filter(|(_, score)| *score >= SAME_PERSON && *score - stay >= CLEARLY_OTHER)
                    .collect()
            })
            .collect();
        let mut moves = Vec::new();
        for (placed, likely) in unsure.into_iter().zip(likely) {
            let best = likely
                .into_iter()
                .filter(|(person, _)| !on_photo.contains(&(*person, placed.face.media)))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((person, _)) = best {
                on_photo.insert((person, placed.face.media));
                moves.push((placed.id, person));
            }
        }
        moves
    }
}

fn examples(faces: &[Placed]) -> Vec<&KnownFace> {
    faces.iter().filter(|placed| placed.confirmed).map(|placed| &placed.face).collect()
}

/// Moyenne des [`SUPPORT`] meilleures ressemblances de `face` avec `known`, et
/// nombre de visages qui l'appuient ; `None` sans aucun visage.
fn support(face: &KnownFace, known: &[&KnownFace]) -> Option<(f32, usize)> {
    let mut scores: Vec<f32> = known.iter().map(|other| likeness(other, face)).collect();
    scores.sort_by(|a, b| b.total_cmp(a));
    scores.truncate(SUPPORT);
    (!scores.is_empty()).then(|| (scores.iter().sum::<f32>() / scores.len() as f32, scores.len()))
}

/// Ce que vaut `face` face aux visages `known` d'une personne, comme au
/// rattachement : moins il y a d'appuis, plus il faut de ressemblance.
fn score(face: &KnownFace, known: &[&KnownFace]) -> Option<f32> {
    let (mean, count) = support(face, known)?;
    Some(mean - LONE_PENALTY * (SUPPORT - count) as f32)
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
        KnownFace { media, embedding: embedding.to_vec(), refused: false }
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
        let twin = KnownFace { media: 9_000, embedding: vec![1.0, 0.0], refused: false };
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
            .map(|(person, embedding)| (person, KnownFace { media: 7_000, embedding: embedding.to_vec(), refused: false }));
        assert_eq!(Groups::new(together).merges(&HashSet::new(), &[]), vec![]);
        // 3 et 4 tous deux nommés : pas de fusion entre eux.
        assert_eq!(groups.merges(&HashSet::from([1, 2, 3, 4]), &[]), vec![]);
    }

    /// Visages non confirmés d'empreintes `unsure`, numérotés à partir de 1,
    /// puis visages confirmés d'empreintes `sure`.
    fn placed(unsure: &[[f32; 2]], sure: &[[f32; 2]]) -> Vec<Placed> {
        let all = unsure.iter().map(|e| (e, false)).chain(sure.iter().map(|e| (e, true)));
        all.enumerate().map(|(i, (embedding, confirmed))| Placed { id: i as FaceId + 1, face: face(*embedding), confirmed, unsure: false }).collect()
    }

    fn review(faces: Vec<Placed>, rival: Vec<Placed>) -> Review {
        let rivals = vec![Rival { person: 2, name: None, faces: rival }];
        Review { name: None, stamp: 0, faces, rivals }
    }

    const ZOE: [f32; 2] = [0.0, 1.0];

    #[test]
    fn lookalikes_of_a_corrected_face_follow_it() {
        // Le premier ressemble à Zoé, le second non.
        let paulette = placed(&[[0.6, 0.8], [1.0, 0.0]], &[]);
        assert_eq!(review(paulette, placed(&[], &[ZOE])).moves(), vec![(1, 2)]);
    }

    #[test]
    fn a_single_example_asks_for_more_resemblance() {
        let close = [0.76, 0.65];
        assert_eq!(review(placed(&[close], &[]), placed(&[], &[ZOE])).moves(), vec![]);
        assert_eq!(review(placed(&[close], &[]), placed(&[], &[ZOE, ZOE, ZOE])).moves(), vec![(1, 2)]);
    }

    #[test]
    fn the_faces_already_with_a_rival_count_with_more_doubt() {
        // Zoé n'a qu'un visage confirmé, loin du visage examiné, mais trois
        // autres visages rangés chez elle.
        let far = [1.0, 0.0];
        let with_zoe = |unsure: [f32; 2]| placed(&[unsure, unsure, unsure], &[far]);
        let at = |cos: f32| [(1.0 - cos * cos).sqrt(), cos];
        assert_eq!(review(placed(&[ZOE], &[]), with_zoe(at(0.7))).moves(), vec![(1, 2)]);
        assert_eq!(review(placed(&[ZOE], &[]), with_zoe(at(0.62))).moves(), vec![]);
    }

    #[test]
    fn confirmed_faces_stay_and_hold_back_those_like_them() {
        // Le visage confirmé reste ; l'autre ressemble autant à Paulette qu'à Zoé.
        let paulette = placed(&[[0.6, 0.8]], &[[0.6, 0.8], ZOE]);
        assert_eq!(review(paulette, placed(&[], &[ZOE, ZOE, ZOE])).moves(), vec![]);
    }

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
        groups.add(1, KnownFace { media: asked.media, embedding: vec![0.0, 1.0], refused: false });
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
    fn a_review_puts_nobody_twice_on_a_photo() {
        let mut paulette = placed(&[ZOE, ZOE, ZOE], &[]);
        let zoe = placed(&[], &[ZOE]);
        // Le premier est sur une photo où Zoé figure déjà ; les deux autres partagent une photo.
        paulette[0].face.media = zoe[0].face.media;
        paulette[2].face.media = paulette[1].face.media;
        assert_eq!(review(paulette, zoe).moves(), vec![(2, 2)]);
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
        // Retiré de 1, il n'y est plus proposé ; 2 lui ressemble à 0,436 : trop peu pour un visage refusé.
        assert_eq!(likely(face([0.9, 0.436]), &HashSet::from([(7, 1)])), Some(2));
        assert_eq!(likely(refused([0.9, 0.436]), &HashSet::from([(7, 1)])), None);
        // Déjà sur la même photo que 1.
        let beside = KnownFace { media: named.faces[0].1.media, ..face([0.95, 0.312]) };
        assert_eq!(likely(beside, &none), None);
    }

    #[test]
    fn fewer_faces_follow_a_refused_one() {
        // Zoé n'a qu'un visage sûr : à 0,75 de ressemblance, l'autre visage le suit.
        let close = [0.661, 0.75];
        assert_eq!(review(placed(&[close], &[]), placed(&[], &[ZOE])).moves(), vec![(1, 2)]);
        // Ce visage sûr a été retiré de Paulette : il en faut davantage.
        let mut zoe = placed(&[], &[ZOE]);
        zoe[0].face.refused = true;
        assert_eq!(review(placed(&[close], &[]), zoe).moves(), vec![]);
        // Ceux qui ont suivi un visage refusé n'en attirent pas d'autres à la légère.
        let followed = |refused: bool| {
            let mut zoe = placed(&[ZOE, ZOE, ZOE], &[[-1.0, 0.0]]);
            zoe[3].face.refused = refused;
            zoe
        };
        let alike = [0.714, 0.7];
        assert_eq!(review(placed(&[alike], &[]), followed(false)).moves(), vec![(1, 2)]);
        assert_eq!(review(placed(&[alike], &[]), followed(true)).moves(), vec![]);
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
