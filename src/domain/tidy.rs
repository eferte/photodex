//! Ménage : rafales de photos presque identiques, copies d'un même fichier,
//! et photos ratées.

use super::MediaId;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Ce qu'on sait d'une photo pour juger de sa qualité.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub id: MediaId,
    /// Date de prise de vue, 'YYYY-MM-DD HH:MM:SS'.
    pub taken_at: String,
    /// Netteté et luminosité moyenne (de 0 à 1) ; `None` tant que la photo n'est pas mesurée.
    pub sharpness: Option<f32>,
    pub brightness: Option<f32>,
}

/// Deux photos d'une même rafale sont prises à moins de ce nombre de secondes d'écart.
const BURST_GAP: i64 = 20;
/// En dessous de cette netteté (celle de la zone la plus nette), la photo est
/// floue. Réglé sur 5 000 photos : sous 40 presque tout est raté, au-dessus de
/// 100 presque rien ; la moyenne est vers 1 600.
const BLURRY: f32 = 60.0;
/// Luminosité moyenne en dessous de laquelle la photo est presque noire, et
/// au-dessus de laquelle elle est brûlée.
const DARK: f32 = 0.06;
const BURNT: f32 = 0.94;

/// Secondes depuis 1970 d'une date 'YYYY-MM-DD HH:MM:SS'.
pub fn seconds(taken_at: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| taken_at.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    // Algorithme « days_from_civil » de Howard Hinnant.
    let year = year - i64::from(month <= 2);
    let (era, yoe) = (year.div_euclid(400), year.rem_euclid(400));
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Rafales parmi `shots`, classées par date : suites de photos prises coup
/// sur coup et que `alike` juge presque identiques. Dans chaque rafale, la
/// plus nette vient en tête : c'est celle qu'on propose de garder.
pub fn bursts(shots: &[Shot], alike: impl Fn(MediaId, MediaId) -> bool) -> Vec<Vec<MediaId>> {
    let mut groups: Vec<Vec<&Shot>> = Vec::new();
    let mut previous: Option<&Shot> = None;
    for shot in shots {
        let follows = previous.is_some_and(|previous| {
            let gap = seconds(&shot.taken_at).zip(seconds(&previous.taken_at)).map(|(a, b)| (a - b).abs());
            gap.is_some_and(|gap| gap <= BURST_GAP) && alike(previous.id, shot.id)
        });
        match groups.last_mut() {
            Some(group) if follows => group.push(shot),
            _ => groups.push(vec![shot]),
        }
        previous = Some(shot);
    }
    groups.retain(|group| group.len() > 1);
    let sharpness = |shot: &Shot| shot.sharpness.unwrap_or(0.0);
    groups
        .into_iter()
        .map(|mut group| {
            group.sort_by(|a, b| sharpness(b).total_cmp(&sharpness(a)));
            group.into_iter().map(|shot| shot.id).collect()
        })
        .collect()
}

/// Copies d'un même fichier parmi `files` (identifiant, chemin, taille) :
/// même taille, puis même `fingerprint`. Dans chaque groupe, le chemin le plus
/// court vient en tête : c'est la copie qu'on propose de garder.
pub fn copies(
    files: &[(MediaId, PathBuf, u64)],
    fingerprint: impl Fn(&Path) -> Option<[u8; 32]> + Sync,
) -> Vec<Vec<(MediaId, PathBuf)>> {
    let mut by_size: HashMap<u64, Vec<&(MediaId, PathBuf, u64)>> = HashMap::new();
    for file in files {
        by_size.entry(file.2).or_default().push(file);
    }
    let candidates: Vec<&(MediaId, PathBuf, u64)> = by_size.into_values().filter(|same| same.len() > 1).flatten().collect();
    let printed: Vec<((u64, [u8; 32]), &(MediaId, PathBuf, u64))> =
        candidates.par_iter().filter_map(|file| Some(((file.2, fingerprint(&file.1)?), *file))).collect();
    let mut groups: HashMap<(u64, [u8; 32]), Vec<(MediaId, PathBuf)>> = HashMap::new();
    for (key, (id, path, _)) in printed {
        groups.entry(key).or_default().push((*id, path.clone()));
    }
    let mut groups: Vec<Vec<(MediaId, PathBuf)>> = groups.into_values().collect();
    for group in &mut groups {
        group.sort_by_key(|(_, path)| (path.components().count(), path.as_os_str().len(), path.clone()));
        // Un même fichier listé deux fois (dossiers imbriqués) est un seul exemplaire.
        group.dedup_by(|a, b| a.1 == b.1);
    }
    groups.retain(|group| group.len() > 1);
    groups.sort_by(|a, b| a[0].1.cmp(&b[0].1));
    groups
}

/// Photos ratées : floues, presque noires ou brûlées, les pires d'abord.
pub fn failed(shots: &[Shot]) -> Vec<MediaId> {
    let mut failed: Vec<(f32, MediaId)> = shots
        .iter()
        .filter_map(|shot| {
            let (sharpness, brightness) = (shot.sharpness?, shot.brightness?);
            let off = !(DARK..=BURNT).contains(&brightness);
            (sharpness < BLURRY || off).then_some((if off { 0.0 } else { sharpness }, shot.id))
        })
        .collect();
    failed.sort_by(|a, b| a.0.total_cmp(&b.0));
    failed.into_iter().map(|(_, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(id: MediaId, taken_at: &str, sharpness: f32, brightness: f32) -> Shot {
        Shot { id, taken_at: taken_at.into(), sharpness: Some(sharpness), brightness: Some(brightness) }
    }

    #[test]
    fn dates_become_seconds() {
        assert_eq!(seconds("1970-01-01 00:00:00"), Some(0));
        assert_eq!(seconds("2024-02-29 12:34:56"), Some(1_709_210_096));
        assert_eq!(seconds("n'importe quoi"), None);
    }

    #[test]
    fn a_burst_is_a_run_of_alike_shots_and_its_sharpest_comes_first() {
        let shots = [
            shot(1, "2024-05-01 10:00:00", 200.0, 0.5),
            shot(2, "2024-05-01 10:00:03", 900.0, 0.5),
            shot(3, "2024-05-01 10:00:05", 400.0, 0.5),
            // Même instant, mais une autre scène.
            shot(4, "2024-05-01 10:00:06", 400.0, 0.5),
            // Même scène, mais bien plus tard.
            shot(5, "2024-05-01 11:00:00", 400.0, 0.5),
        ];
        let alike = |a: MediaId, b: MediaId| a != 4 && b != 4;
        assert_eq!(bursts(&shots, alike), [vec![2, 3, 1]]);
    }

    #[test]
    fn copies_share_size_and_fingerprint_and_the_shortest_path_comes_first() {
        let file = |id: MediaId, path: &str, size: u64| (id, PathBuf::from(path), size);
        let files = [
            file(1, "/photos/2024/vacances/a.jpg", 10),
            file(2, "/photos/a.jpg", 10),
            file(3, "/photos/tri/a.jpg", 10),
            // Même taille, autre contenu.
            file(4, "/photos/b.jpg", 10),
            file(5, "/photos/c.jpg", 20),
            file(6, "/photos/d.jpg", 30),
            file(7, "/photos/copie/d.jpg", 30),
            // Le même fichier, listé par deux dossiers imbriqués.
            file(8, "/photos/e.jpg", 40),
            file(9, "/photos/e.jpg", 40),
        ];
        let fingerprint = |path: &Path| {
            let name = path.file_name()?.to_str()?.as_bytes()[0];
            Some([name; 32])
        };
        let ids = |group: &Vec<(MediaId, PathBuf)>| group.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        let found: Vec<Vec<MediaId>> = copies(&files, fingerprint).iter().map(ids).collect();
        assert_eq!(found, [vec![2, 3, 1], vec![6, 7]]);
    }

    #[test]
    fn blurry_dark_and_burnt_shots_are_failed_worst_first() {
        let shots = [
            shot(1, "", 500.0, 0.5),
            shot(2, "", 42.0, 0.5),
            shot(3, "", 500.0, 0.01),
            shot(4, "", 3.0, 0.5),
            Shot { id: 5, taken_at: String::new(), sharpness: None, brightness: None },
        ];
        assert_eq!(failed(&shots), [3, 4, 2]);
    }
}
