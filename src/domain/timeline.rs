//! Frise chronologique : les mois que couvre une liste de photos, et les
//! événements (photos prises dans la foulée les unes des autres).

use super::MediaId;
use super::tidy::{Shot, seconds};

const MONTHS: [&str; 12] =
    ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
/// Au-delà de ce silence entre deux photos, un nouvel événement commence.
const EVENT_GAP: i64 = 6 * 3600;
/// Un événement compte au moins ce nombre de photos.
const EVENT_SIZE: usize = 5;

/// Année et mois d'une date 'YYYY-MM-DD HH:MM:SS'.
pub fn year_month(taken_at: &str) -> Option<(u16, u8)> {
    Some((taken_at.get(0..4)?.parse().ok()?, taken_at.get(5..7)?.parse().ok().filter(|m| (1..=12).contains(m))?))
}

/// Mois d'une frise : où il commence dans la liste de photos.
#[derive(Debug, PartialEq)]
pub struct Month {
    pub year: u16,
    pub month: u8,
    /// Rang de sa première photo.
    pub first: usize,
}

impl Month {
    /// « mai », ou « mai 2024 » avec l'année.
    pub fn label(&self, with_year: bool) -> String {
        let month = MONTHS[self.month as usize - 1];
        if with_year { format!("{month} {}", self.year) } else { month.to_string() }
    }
}

/// Les mois que traverse une liste de dates classées, dans l'ordre de la liste.
pub fn months<'a>(dates: impl Iterator<Item = Option<&'a str>>) -> Vec<Month> {
    let mut months: Vec<Month> = Vec::new();
    for (first, date) in dates.enumerate() {
        let Some((year, month)) = date.and_then(year_month) else { continue };
        if months.last().is_none_or(|last| (last.year, last.month) != (year, month)) {
            months.push(Month { year, month, first });
        }
    }
    months
}

/// Photos prises dans la foulée les unes des autres : une sortie, une fête.
#[derive(Debug, PartialEq)]
pub struct Event {
    /// Dates de la première et de la dernière photo.
    pub start: String,
    pub end: String,
    /// Les photos, de la plus ancienne à la plus récente.
    pub ids: Vec<MediaId>,
}

impl Event {
    /// Identifiant stable de l'événement : l'instant de sa première photo.
    pub fn key(&self) -> i64 {
        seconds(&self.start).unwrap_or(0)
    }

    /// « 12 mai 2024 », ou « 12 – 14 mai 2024 » s'il dure plusieurs jours.
    pub fn title(&self) -> String {
        let day = |date: &str| date.get(8..10).map(|day| day.trim_start_matches('0').to_string()).unwrap_or_default();
        let month = |date: &str| year_month(date).map(|(year, month)| Month { year, month, first: 0 }.label(true));
        let (first, last) = (month(&self.start).unwrap_or_default(), month(&self.end).unwrap_or_default());
        match (self.start.get(..10) == self.end.get(..10), first == last) {
            (true, _) => format!("{} {first}", day(&self.start)),
            (false, true) => format!("{} – {} {first}", day(&self.start), day(&self.end)),
            (false, false) => format!("{} {first} – {} {last}", day(&self.start), day(&self.end)),
        }
    }
}

/// Événements parmi `shots`, classées par date ; le plus récent d'abord.
pub fn events(shots: &[Shot]) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    let mut previous: Option<i64> = None;
    for shot in shots {
        let Some(at) = seconds(&shot.taken_at) else { continue };
        match events.last_mut() {
            Some(event) if previous.is_some_and(|previous| at - previous <= EVENT_GAP) => {
                event.end = shot.taken_at.clone();
                event.ids.push(shot.id);
            }
            _ => events.push(Event { start: shot.taken_at.clone(), end: shot.taken_at.clone(), ids: vec![shot.id] }),
        }
        previous = Some(at);
    }
    events.retain(|event| event.ids.len() >= EVENT_SIZE);
    events.reverse();
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_start_where_the_date_changes_month() {
        let dates = ["2024-05-12 10:00:00", "2024-05-01 09:00:00", "pas une date", "2024-04-30 23:00:00", "2023-04-01 00:00:00"];
        let found = months(dates.iter().map(|date| Some(*date)));
        assert_eq!(found.iter().map(|month| (month.year, month.month, month.first)).collect::<Vec<_>>(), [
            (2024, 5, 0),
            (2024, 4, 3),
            (2023, 4, 4)
        ]);
        assert_eq!((found[0].label(false), found[2].label(true)), ("mai".to_string(), "avr. 2023".to_string()));
    }

    #[test]
    fn an_event_is_a_run_of_shots_without_a_long_silence() {
        let shot = |id, taken_at: &str| Shot { id, taken_at: taken_at.into(), sharpness: None, brightness: None };
        let mut shots: Vec<Shot> = (0..6).map(|i| shot(i, &format!("2024-05-12 1{i}:00:00"))).collect();
        // Le lendemain matin : la même sortie continue (moins de six heures de silence la nuit ? non).
        shots.extend((6..12).map(|i| shot(i, &format!("2024-05-14 0{}:30:00", i - 5))));
        // Deux photos isolées ne font pas un événement.
        shots.push(shot(99, "2024-08-01 12:00:00"));
        let found = events(&shots);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].title(), found[0].ids.len()), ("14 mai 2024".to_string(), 6));
        assert_eq!((found[1].title(), found[1].key()), ("12 mai 2024".to_string(), seconds("2024-05-12 10:00:00").unwrap()));
        let long = Event { start: "2024-05-30 10:00:00".into(), end: "2024-06-02 10:00:00".into(), ids: vec![] };
        assert_eq!(long.title(), "30 mai 2024 – 2 juin 2024");
    }
}
