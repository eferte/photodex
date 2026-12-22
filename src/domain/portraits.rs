//! Portraits d'une personne : lesquels méritent d'être montrés, et comment en
//! choisir quelques-uns bien répartis dans le temps.

use super::tidy::seconds;
use super::timeline::year_month;
use super::{FaceId, MediaId};
use std::collections::BTreeMap;

/// Netteté du portrait recadré en dessous de laquelle il est écarté de toute
/// sélection. Plus exigeant que [`super::faces::BLURRY`], qui ne retient que
/// les portraits illisibles : mesuré sur de vraies photos, des portraits
/// flous ou mous se rencontrent jusque vers 170.
pub const SHARP: f32 = 180.0;
/// Deux portraits pris à moins de ce nombre de secondes l'un de l'autre sont
/// du même moment : un seul est retenu.
const MOMENT_GAP: i64 = 10 * 60;
/// Avance minimale de la grimace sur le visage neutre pour figurer parmi les grimaces.
const GRIMACING: f32 = 0.015;
/// Avance des yeux fermés sur les yeux ouverts à partir de laquelle le portrait est écarté.
const BLINKING: f32 = 0.01;
/// Poids de l'expression, dont les écarts entre phrases sont de l'ordre de
/// 0,05. Une fois les portraits flous écartés, elle compte plus que le
/// surcroît de netteté : mesuré, un grand sourire doit passer devant un
/// visage neutre plus net.
const EXPRESSION_WEIGHT: f32 = 20.0;

const SMILING: &str = "a close-up photo of a happy smiling face";
const NEUTRAL: &str = "a close-up photo of a face with a neutral expression";
const GRIMACE: &str = "a close-up photo of a person making a silly funny face, grimacing, sticking out the tongue";
const EYES_CLOSED: &str = "a close-up photo of a face with closed eyes";
const EYES_OPEN: &str = "a close-up photo of a face with open eyes";
const FACING: &str = "a close-up photo of a face looking straight at the camera";
const TURNED: &str = "a close-up photo of a face seen in profile, looking away";

/// Ce que le lecteur d'images a vu sur un portrait. Chaque mesure est l'avance
/// d'une phrase sur son contraire : positive, le portrait lui ressemble plus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expression {
    pub smile: f32,
    pub grimace: f32,
    /// Yeux fermés.
    pub blink: f32,
    /// Regard vers l'appareil.
    pub gaze: f32,
}

/// Lit l'expression d'un portrait. `score(phrase)` : à quel point la phrase le décrit.
pub fn expression(score: impl Fn(&str) -> f32) -> Expression {
    let neutral = score(NEUTRAL);
    Expression {
        smile: score(SMILING) - neutral,
        grimace: score(GRIMACE) - neutral,
        blink: score(EYES_CLOSED) - score(EYES_OPEN),
        gaze: score(FACING) - score(TURNED),
    }
}

/// Visage d'une personne sur une photo.
#[derive(Clone, Debug, PartialEq)]
pub struct Portrait {
    pub face: FaceId,
    pub media: MediaId,
    /// Date de prise de vue, 'YYYY-MM-DD HH:MM:SS'.
    pub taken_at: String,
    /// Cadre `[x, y, largeur, hauteur]` en fractions de la photo.
    pub bounds: [f32; 4],
    /// Netteté du portrait recadré.
    pub sharpness: f32,
    /// `None` tant que le portrait n'est pas lu.
    pub expression: Option<Expression>,
}

/// Ce qu'on cherche dans une sélection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    /// Beaux portraits : nets, de face, souriants, yeux ouverts.
    Smiles,
    /// Grimaces, nettes elles aussi.
    Grimaces,
}

impl Portrait {
    /// Vrai si le portrait est assez net pour être montré : la condition de toute sélection.
    pub fn is_sharp(&self) -> bool {
        self.sharpness >= SHARP
    }

    /// Note du portrait pour `mood` ; `None` s'il est à écarter (flou, yeux
    /// fermés, ou sans grimace quand on en cherche).
    pub fn grade(&self, mood: Mood) -> Option<f32> {
        if !self.is_sharp() {
            return None;
        }
        // Netteté : de 0 au seuil à 1 pour un portrait quatre fois plus net.
        let sharp = ((self.sharpness / SHARP).ln() / 4f32.ln()).clamp(0.0, 1.0);
        // Taille : 1 dès que le visage occupe le tiers de la hauteur.
        let size = (self.bounds[3] * 3.0).clamp(0.0, 1.0);
        match (mood, self.expression) {
            (Mood::Smiles, None) => Some(0.4 * sharp + 0.3 * size),
            (Mood::Smiles, Some(seen)) if seen.blink < BLINKING => {
                Some(0.4 * sharp + 0.3 * size + EXPRESSION_WEIGHT * (seen.smile + 0.5 * seen.gaze - seen.grimace.max(0.0)))
            }
            (Mood::Grimaces, Some(seen)) if seen.grimace >= GRIMACING => {
                Some(0.2 * sharp + 0.15 * size + EXPRESSION_WEIGHT * (seen.grimace - seen.smile.max(0.0) * 0.5))
            }
            _ => None,
        }
    }

    fn year(&self) -> &str {
        self.taken_at.get(..4).unwrap_or(&self.taken_at)
    }

    /// Mois de la prise de vue, de 1 à 12.
    fn month(&self) -> Option<usize> {
        year_month(&self.taken_at).map(|(_, month)| month as usize)
    }

    /// Nombre de mois écoulés depuis l'an 0 : deux portraits du même mois ont le même.
    fn month_rank(&self) -> Option<usize> {
        year_month(&self.taken_at).map(|(year, month)| year as usize * 12 + month as usize - 1)
    }
}

/// Le mieux noté de chaque groupe de portraits, les groupes dans l'ordre de
/// leur clé. `key` reçoit le rang du portrait et le portrait.
fn best_by<'a, K: Ord>(
    portraits: &'a [Portrait],
    mood: Mood,
    key: impl Fn(usize, &'a Portrait) -> Option<K>,
) -> BTreeMap<K, (f32, &'a Portrait)> {
    let mut best: BTreeMap<K, (f32, &Portrait)> = BTreeMap::new();
    for (at, portrait) in portraits.iter().enumerate() {
        let (Some(key), Some(grade)) = (key(at, portrait), portrait.grade(mood)) else { continue };
        match best.get(&key) {
            Some((kept, _)) if *kept >= grade => {}
            _ => {
                best.insert(key, (grade, portrait));
            }
        }
    }
    best
}

/// Rang du moment de chaque portrait : une suite de portraits pris coup sur coup.
fn moments(portraits: &[Portrait]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..portraits.len()).collect();
    order.sort_by(|a, b| portraits[*a].taken_at.cmp(&portraits[*b].taken_at));
    let mut moments = vec![0; portraits.len()];
    let (mut moment, mut previous) = (0, None);
    for at in order {
        let taken = seconds(&portraits[at].taken_at);
        if previous.zip(taken).is_none_or(|(previous, taken): (i64, i64)| taken - previous > MOMENT_GAP) {
            moment += 1;
        }
        moments[at] = moment;
        previous = taken.or(previous);
    }
    moments
}

/// Les `count` meilleurs portraits pour `mood`, le meilleur d'abord : un seul
/// par moment, et des portraits de chaque année tant qu'il en reste.
pub fn best(portraits: &[Portrait], mood: Mood, count: usize) -> Vec<&Portrait> {
    let moments = moments(portraits);
    let mut by_year: BTreeMap<&str, Vec<(f32, &Portrait)>> = BTreeMap::new();
    for (grade, portrait) in best_by(portraits, mood, |at, _| Some(moments[at])).into_values() {
        by_year.entry(portrait.year()).or_default().push((grade, portrait));
    }
    // Dans chaque année, le meilleur en dernier : il sort le premier.
    for year in by_year.values_mut() {
        year.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let mut chosen: Vec<(f32, &Portrait)> = Vec::new();
    while chosen.len() < count {
        let mut round: Vec<_> = by_year.values_mut().filter_map(Vec::pop).collect();
        if round.is_empty() {
            break;
        }
        // Dernier tour incomplet : les mieux notés passent d'abord.
        round.sort_by(|a, b| b.0.total_cmp(&a.0));
        chosen.extend(round.into_iter().take(count - chosen.len()));
    }
    chosen.sort_by(|a, b| b.0.total_cmp(&a.0));
    chosen.into_iter().map(|(_, portrait)| portrait).collect()
}

/// Un beau portrait par mois, du plus ancien au plus récent, pour voir la
/// personne changer. Au-delà de `max` portraits, les mois sont regroupés.
pub fn along_the_years(portraits: &[Portrait], max: usize) -> Vec<&Portrait> {
    let monthly = best_by(portraits, Mood::Smiles, |_, portrait| portrait.month_rank());
    let (Some(first), Some(last)) = (monthly.keys().next(), monthly.keys().next_back()) else { return Vec::new() };
    let step = (last - first + 1).div_ceil(max.max(1)).max(1);
    let mut kept: BTreeMap<usize, (f32, &Portrait)> = BTreeMap::new();
    for (month, (grade, portrait)) in &monthly {
        let slot = (month - first) / step;
        if kept.get(&slot).is_none_or(|(best, _)| grade > best) {
            kept.insert(slot, (*grade, portrait));
        }
    }
    kept.into_values().map(|(_, portrait)| portrait).collect()
}

/// Le plus beau portrait de chaque mois de l'année, toutes années confondues :
/// janvier en tête, `None` pour un mois sans portrait.
pub fn month_by_month(portraits: &[Portrait]) -> [Option<&Portrait>; 12] {
    let best = best_by(portraits, Mood::Smiles, |_, portrait| portrait.month());
    std::array::from_fn(|index| best.get(&(index + 1)).map(|(_, portrait)| *portrait))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn portrait(face: FaceId, taken_at: &str, sharpness: f32, smile: f32) -> Portrait {
        Portrait {
            face,
            media: face,
            taken_at: taken_at.into(),
            bounds: [0.4, 0.3, 0.2, 0.3],
            sharpness,
            expression: Some(Expression { smile, grimace: -0.02, blink: -0.03, gaze: 0.02 }),
        }
    }

    fn faces(chosen: Vec<&Portrait>) -> Vec<FaceId> {
        chosen.into_iter().map(|portrait| portrait.face).collect()
    }

    #[test]
    fn a_blurry_portrait_is_never_chosen_however_it_smiles() {
        let blurry = portrait(1, "2024-05-01 10:00:00", SHARP - 1.0, 0.2);
        assert_eq!(blurry.grade(Mood::Smiles), None);
        let mut grimacing = blurry.clone();
        grimacing.expression = Some(Expression { smile: 0.0, grimace: 0.1, blink: -0.03, gaze: 0.0 });
        assert_eq!(grimacing.grade(Mood::Grimaces), None);
        assert!(best(&[blurry, grimacing], Mood::Smiles, 10).is_empty());
    }

    #[test]
    fn closed_eyes_are_set_aside_and_a_smile_beats_a_neutral_face() {
        let smiling = portrait(1, "2024-05-01 10:00:00", 200.0, 0.06);
        let neutral = portrait(2, "2024-05-02 10:00:00", 200.0, 0.0);
        let mut blinking = portrait(3, "2024-05-03 10:00:00", 200.0, 0.06);
        blinking.expression = Some(Expression { smile: 0.06, grimace: -0.02, blink: 0.03, gaze: 0.02 });
        assert_eq!(blinking.grade(Mood::Smiles), None);
        assert_eq!(faces(best(&[neutral, blinking, smiling], Mood::Smiles, 10)), [1, 2]);
    }

    #[test]
    fn grimaces_are_a_selection_of_their_own() {
        let smiling = portrait(1, "2024-05-01 10:00:00", 200.0, 0.06);
        let mut grimacing = portrait(2, "2024-05-02 10:00:00", 200.0, 0.0);
        grimacing.expression = Some(Expression { smile: 0.0, grimace: 0.05, blink: -0.03, gaze: 0.0 });
        let mut unread = portrait(3, "2024-05-03 10:00:00", 200.0, 0.0);
        unread.expression = None;
        let all = [smiling, grimacing, unread];
        assert_eq!(faces(best(&all, Mood::Grimaces, 10)), [2]);
        // Parmi les beaux portraits, celui qui n'est pas encore lu compte sur sa
        // seule netteté, et la grimace passe en dernier.
        assert_eq!(faces(best(&all, Mood::Smiles, 10)), [1, 3, 2]);
    }

    #[test]
    fn the_best_of_keeps_one_portrait_a_moment_and_some_of_every_year() {
        let all = [
            // Pris coup sur coup : seul le plus souriant reste. Celui du soir est un autre moment.
            portrait(1, "2022-07-14 10:00:00", 200.0, 0.02),
            portrait(2, "2022-07-14 10:00:05", 200.0, 0.08),
            portrait(7, "2022-07-14 18:00:00", 200.0, 0.03),
            portrait(3, "2023-01-01 10:00:00", 200.0, 0.01),
            portrait(4, "2024-03-01 10:00:00", 200.0, 0.07),
            portrait(5, "2024-03-02 10:00:00", 200.0, 0.06),
            portrait(6, "2024-03-03 10:00:00", 200.0, 0.05),
        ];
        // Trois places : une par année, même si 2024 a trois portraits mieux notés que 2023.
        assert_eq!(faces(best(&all, Mood::Smiles, 3)), [2, 4, 3]);
        assert_eq!(faces(best(&all, Mood::Smiles, 4)), [2, 4, 5, 3]);
        assert_eq!(faces(best(&all, Mood::Smiles, 99)), [2, 4, 5, 6, 7, 3]);
    }

    #[test]
    fn along_the_years_there_is_one_portrait_a_month_in_order() {
        let all = [
            portrait(1, "2024-03-10 10:00:00", 200.0, 0.01),
            portrait(2, "2024-03-20 10:00:00", 200.0, 0.05),
            portrait(3, "2023-12-25 10:00:00", 200.0, 0.02),
            portrait(4, "2024-06-01 10:00:00", 200.0, 0.02),
        ];
        assert_eq!(faces(along_the_years(&all, 100)), [3, 2, 4]);
        // De décembre à juin en deux portraits au plus : les mois vont par quatre.
        assert_eq!(faces(along_the_years(&all, 2)), [2, 4]);
        assert!(along_the_years(&[], 10).is_empty());
    }

    #[test]
    fn each_month_of_the_year_gets_its_best_portrait_whatever_the_year() {
        let all = [
            portrait(1, "2021-12-25 10:00:00", 200.0, 0.01),
            portrait(2, "2023-12-24 10:00:00", 200.0, 0.06),
            portrait(3, "2022-01-01 10:00:00", 200.0, 0.02),
        ];
        let months = month_by_month(&all);
        assert_eq!(months[0].map(|portrait| portrait.face), Some(3));
        assert_eq!(months[11].map(|portrait| portrait.face), Some(2));
        assert!(months[1..11].iter().all(Option::is_none));
    }
}
