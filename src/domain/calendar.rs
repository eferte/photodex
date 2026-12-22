//! Calendrier d'une année : la grille de chaque mois, semaines du lundi au dimanche.

use super::tidy::seconds;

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

#[cfg(test)]
mod tests {
    use super::*;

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
