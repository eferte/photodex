//! Âge d'une personne à la date d'une photo, d'après sa date de naissance.

use std::ops::Range;

fn ymd(date: &str) -> Option<(u32, u32, u32)> {
    let number = |range: Range<usize>| date.get(range)?.parse::<u32>().ok();
    Some((number(0..4)?, number(5..7)?, number(8..10)?))
}

/// Date de naissance tapée par l'utilisateur, « 12/03/2019 » ou « 2019-03-12 »,
/// rendue sous la forme 'YYYY-MM-DD'. `None` si ce n'est pas une date.
pub fn parse_birth(text: &str) -> Option<String> {
    let parts: Vec<u32> = text.trim().split(['/', '-', '.', ' ']).map(|part| part.parse().ok()).collect::<Option<_>>()?;
    let (year, month, day) = match parts[..] {
        [year, month, day] if year > 31 => (year, month, day),
        [day, month, year] => (year, month, day),
        _ => return None,
    };
    let valid = (1800..=2200).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    valid.then(|| format!("{year:04}-{month:02}-{day:02}"))
}

/// La date 'YYYY-MM-DD' telle qu'on la lit en France : « 12/03/2019 ».
pub fn written(birth: &str) -> String {
    match ymd(birth) {
        Some((year, month, day)) => format!("{day:02}/{month:02}/{year}"),
        None => birth.to_string(),
    }
}

/// Âge en mois révolus à la date `at`, pour une naissance le `birth` ;
/// `None` avant la naissance.
pub fn months_old(birth: &str, at: &str) -> Option<u32> {
    let ((year, month, day), (at_year, at_month, at_day)) = (ymd(birth)?, ymd(at)?);
    let months = (at_year * 12 + at_month).checked_sub(year * 12 + month)?;
    months.checked_sub(u32::from(at_day < day))
}

/// L'âge comme on le dit : « 7 mois », « 1 an », « 18 mois », « 4 ans ».
pub fn label(months: u32) -> String {
    match months {
        0 => "naissance".to_string(),
        12 => "1 an".to_string(),
        1..24 => format!("{months} mois"),
        _ => format!("{} ans", months / 12),
    }
}

/// Retire d'une recherche l'âge demandé, « à 2 ans » ou « à 6 mois » : le
/// reste de la recherche, et les âges voulus en mois.
pub fn split_age(query: &str) -> (String, Option<Range<u32>>) {
    let words: Vec<&str> = query.split_whitespace().collect();
    for at in 0..words.len().saturating_sub(2) {
        let (Ok(count), true) = (words[at + 1].parse::<u32>(), matches!(words[at].to_lowercase().as_str(), "à" | "a")) else { continue };
        let months = match words[at + 2].to_lowercase().as_str() {
            "an" | "ans" => count * 12..(count + 1) * 12,
            "mois" => count..count + 1,
            _ => continue,
        };
        let rest = [&words[..at], &words[at + 3..]].concat().join(" ");
        return (rest, Some(months));
    }
    (query.trim().to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_birth_date_is_read_the_french_way_or_the_computer_way() {
        assert_eq!(parse_birth(" 12/03/2019 ").as_deref(), Some("2019-03-12"));
        assert_eq!(parse_birth("2019-03-12").as_deref(), Some("2019-03-12"));
        assert_eq!(parse_birth("1.2.2020").as_deref(), Some("2020-02-01"));
        assert_eq!(parse_birth("12/13/2019"), None);
        assert_eq!(parse_birth("mars 2019"), None);
        assert_eq!(written("2019-03-12"), "12/03/2019");
    }

    #[test]
    fn the_age_changes_on_the_birthday() {
        let birth = "2019-03-12";
        assert_eq!(months_old(birth, "2019-03-12 08:00:00"), Some(0));
        assert_eq!(months_old(birth, "2019-04-11 08:00:00"), Some(0));
        assert_eq!(months_old(birth, "2019-04-12 08:00:00"), Some(1));
        assert_eq!(months_old(birth, "2021-03-11 23:59:59"), Some(23));
        assert_eq!(months_old(birth, "2021-03-12 00:00:00"), Some(24));
        assert_eq!(months_old(birth, "2019-03-11 00:00:00"), None);
        assert_eq!(months_old(birth, "2018-12-25 00:00:00"), None);
        assert_eq!([0, 7, 12, 18, 24, 59].map(label), ["naissance", "7 mois", "1 an", "18 mois", "2 ans", "4 ans"]);
    }

    #[test]
    fn a_search_may_ask_for_an_age() {
        assert_eq!(split_age("Paulette à 2 ans à la plage"), ("Paulette à la plage".to_string(), Some(24..36)));
        assert_eq!(split_age("Zoé a 6 mois"), ("Zoé".to_string(), Some(6..7)));
        assert_eq!(split_age("à 1 an"), (String::new(), Some(12..24)));
        assert_eq!(split_age(" gâteau à 3 étages "), ("gâteau à 3 étages".to_string(), None));
    }
}
