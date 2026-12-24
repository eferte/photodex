//! Souvenirs d'une personne : ce qu'on tire de ses photos pour le garder ou l'offrir.

use super::Library;
use crate::domain::mosaic::{Plan, Tile, Zone};
use crate::domain::portraits::{self, Mood, Portrait};
use crate::domain::timeline::Month;
use crate::domain::{FaceId, MediaId, PersonId, Picture, age, calendar};
use anyhow::{Context as _, Result, ensure};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Nombre de portraits de la page « au fil des ans », au plus.
const YEARS_PORTRAITS: usize = 150;
/// Côté des portraits de cette page.
const YEARS_SIDE: u32 = 640;
/// Grand côté des photos du calendrier avant recadrage : une photo debout
/// reste nette à l'impression une fois ramenée au format large.
const CALENDAR_SIDE: u32 = 3000;
/// Portraits proposés pour une période de cette page ou un mois du calendrier, au plus.
const CHOICES: usize = 12;
/// Côté de l'aperçu d'une mosaïque, en points, à peu près : assez pour
/// reconnaître les photos en grossissant, et calculé en une seconde.
const MOSAIC_PREVIEW_WIDTH: u32 = 3840;
/// En dessous, les photos de la personne se répéteraient trop : celles du
/// reste de la bibliothèque complètent les tuiles.
const MOSAIC_ENOUGH: usize = 300;
const MOSAIC_MOST: usize = 3000;
/// Grand côté des photos envoyées : belles sur un écran, légères à transmettre.
const SENT_SIDE: u32 = 2048;

/// Portrait proposé pour un souvenir, à valider par l'utilisateur.
#[derive(Clone, Debug, PartialEq)]
pub struct PortraitChoice {
    pub face: FaceId,
    pub media: MediaId,
    /// « mars 2021 · 2 ans ».
    pub caption: String,
}

/// Forme d'une mosaïque : son nombre de tuiles par côté, et le côté de
/// chaque tuile en points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MosaicShape {
    pub cols: u32,
    pub side: u32,
}

impl Default for MosaicShape {
    fn default() -> Self {
        Self { cols: 120, side: 80 }
    }
}

/// Plan d'une mosaïque : la photo de chaque case. L'aperçu, ses détails et
/// le fichier en sortent, donc montrent les mêmes photos.
pub struct MosaicDraft {
    person: PersonId,
    plan: Plan,
    /// La photo de chaque tuile du plan.
    media: Vec<MediaId>,
    side: u32,
}

impl MosaicDraft {
    pub fn cols(&self) -> u32 {
        self.plan.cols() as u32
    }

    /// Côté des vignettes de la mosaïque en petit, en points.
    pub fn small_side(&self) -> u32 {
        self.side
    }
}

impl MosaicShape {
    /// Côté de l'image, en points.
    pub fn width(self) -> u32 {
        self.cols * self.side
    }

    fn points(self) -> u64 {
        u64::from(self.width()).pow(2)
    }

    /// Mémoire que demande la création, en octets. Mesuré de 1 600 à
    /// 19 200 points de côté : 130 Mo, plus 10,5 octets par point.
    pub fn memory(self) -> u64 {
        130_000_000 + self.points() * 21 / 2
    }

    /// Taille du fichier, en octets, à peu près : 0,55 octet par point, mesuré.
    pub fn file_size(self) -> u64 {
        self.points() * 11 / 20
    }
}

/// Ce qu'un envoi a fait des photos demandées.
#[derive(Debug, Default, PartialEq)]
pub struct Sent {
    pub copied: usize,
    /// Déjà envoyées de la part de cette personne : laissées de côté.
    pub already: usize,
    /// Illisibles, ou vidéos.
    pub skipped: usize,
    /// Photos restées à envoyer quand la copie s'est arrêtée, et pourquoi.
    pub stopped: Option<(usize, String)>,
}

/// `name` sans ce qu'un nom de fichier refuse sous Windows : `<>:"/\|?*`,
/// caractères de contrôle, point ou espace final.
fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|letter| if letter.is_control() || "<>:\"/\\|?*".contains(letter) { ' ' } else { letter }).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_end_matches(['.', ' ']);
    if clean.is_empty() { "Portraits".to_string() } else { clean.to_string() }
}

impl Library {
    /// Nom de `person` pour un titre.
    fn person_name(&self, person: PersonId) -> Result<String> {
        let people = self.catalog()?.people(false)?;
        let name = people.into_iter().find(|known| known.id == person).and_then(|known| known.name);
        Ok(name.unwrap_or_else(|| "Portraits".to_string()))
    }

    /// Mois et année d'un portrait, suivis de l'âge si la naissance est connue : « mars 2021 · 2 ans ».
    fn caption(portrait: &Portrait, birth: Option<&str>) -> String {
        let month = crate::domain::timeline::year_month(&portrait.taken_at)
            .map(|(year, month)| Month { year, month, first: 0 }.label(true))
            .unwrap_or_default();
        match birth.and_then(|birth| age::months_old(birth, &portrait.taken_at)) {
            Some(months) => format!("{month} · {}", age::label(months)),
            None => month,
        }
    }

    /// Portrait redressé de `portrait`, de `side` points de côté, pris dans la photo d'origine.
    fn upright(&self, portrait: &Portrait, side: u32) -> Result<Picture> {
        let reader = self.readers.face_reader.as_ref().context("lecture des visages indisponible")?;
        let catalog = self.catalog()?;
        reader.portrait_in(&catalog.media_path(portrait.media)?, catalog.media_turns(portrait.media)?, portrait.bounds, side)
    }

    /// Portraits possibles de la page « au fil des ans » de `person`, mois
    /// par mois du plus ancien au plus récent ; dans chaque mois, le meilleur
    /// d'abord. L'utilisateur y fait son choix avant [`Self::export_years`].
    pub fn years_choices(&self, person: PersonId) -> Result<Vec<Vec<PortraitChoice>>> {
        let portraits = self.read_portraits(person)?;
        let periods = portraits::along_the_years(&portraits, YEARS_PORTRAITS);
        ensure!(periods.len() >= 2, "il faut des portraits nets pris au moins deux mois différents");
        let birth = self.catalog()?.birth(person)?;
        Ok(periods.iter().map(|period| period.iter().take(CHOICES).map(|portrait| Self::offered(portrait, birth.as_deref())).collect()).collect())
    }

    fn offered(portrait: &Portrait, birth: Option<&str>) -> PortraitChoice {
        PortraitChoice { face: portrait.face, media: portrait.media, caption: Self::caption(portrait, birth) }
    }

    /// Portraits de `person` parmi lesquels `faces` désigne ceux d'un souvenir.
    fn chosen(&self, person: PersonId) -> Result<(Vec<Portrait>, Option<String>)> {
        let catalog = self.catalog()?;
        Ok((catalog.portraits(person)?, catalog.birth(person)?))
    }

    /// Enregistre dans `folder` la page « au fil des ans » de `person`, faite
    /// des portraits `faces` dans cet ordre.
    pub fn export_years(&self, person: PersonId, faces: &[FaceId], folder: &Path) -> Result<PathBuf> {
        let (portraits, birth) = self.chosen(person)?;
        let chosen: Vec<&Portrait> = faces.iter().filter_map(|face| portraits.iter().find(|portrait| portrait.face == *face)).collect();
        ensure!(chosen.len() >= 2, "il faut au moins deux portraits");
        let mut frames = Vec::with_capacity(chosen.len());
        for (done, portrait) in chosen.iter().enumerate() {
            self.set_task(Some(done as f32 / chosen.len() as f32));
            // Une photo devenue illisible manque à la page, sans arrêter l'export.
            if let Ok(picture) = self.upright(portrait, YEARS_SIDE) {
                frames.push((picture, Self::caption(portrait, birth.as_deref())));
            }
        }
        self.set_task(None);
        let name = self.person_name(person)?;
        let path = self.free_path(&folder.join(format!("{} au fil des ans.html", file_name(&name))))?;
        self.images.save_years(&format!("{name} au fil des ans"), &frames, &path)?;
        Ok(path)
    }

    /// Photos possibles de chaque mois du calendrier de `person`, janvier en
    /// tête ; dans chaque mois, celle qu'on propose d'abord. L'utilisateur y
    /// fait son choix avant [`Self::export_calendar`].
    pub fn calendar_choices(&self, person: PersonId) -> Result<Vec<Vec<PortraitChoice>>> {
        let portraits = self.read_portraits(person)?;
        let months = portraits::month_by_month(&portraits, CHOICES);
        ensure!(months.iter().any(|month| !month.is_empty()), "aucun portrait assez net pour un calendrier");
        let birth = self.catalog()?.birth(person)?;
        Ok(months.iter().map(|month| month.iter().map(|portrait| Self::offered(portrait, birth.as_deref())).collect()).collect())
    }

    /// Enregistre dans `folder` le calendrier `year` de `person`. `faces` :
    /// le portrait de chaque mois, janvier en tête ; `None` laisse le mois sans photo.
    pub fn export_calendar(&self, person: PersonId, year: u16, faces: &[Option<FaceId>], folder: &Path) -> Result<PathBuf> {
        let (portraits, _) = self.chosen(person)?;
        let of = |face: &Option<FaceId>| portraits.iter().find(|portrait| Some(portrait.face) == *face);
        let months: Vec<Option<&Portrait>> = (0..12).map(|month| faces.get(month).and_then(of)).collect();
        ensure!(months.iter().any(Option::is_some), "aucune photo choisie pour le calendrier");
        let mut photos = Vec::with_capacity(12);
        for (done, month) in months.iter().enumerate() {
            self.set_task(Some(done as f32 / 12.0));
            let photo = month.and_then(|portrait| Some((self.picture(portrait.media, CALENDAR_SIDE).ok()?, portrait.bounds)));
            photos.push(photo.map(|(picture, face)| calendar::photo(&picture, face)));
        }
        self.set_task(None);
        let path = self.free_path(&folder.join(format!("Calendrier {year} {}.pdf", file_name(&self.person_name(person)?))))?;
        self.images.save_calendar(year, &photos, &path)?;
        Ok(path)
    }

    /// Portraits que la mosaïque de `person` peut recomposer, le plus beau
    /// d'abord. L'utilisateur y fait son choix avant [`Self::export_mosaic`].
    pub fn mosaic_choices(&self, person: PersonId) -> Result<Vec<Vec<PortraitChoice>>> {
        let portraits = self.read_portraits(person)?;
        let best = portraits::best(&portraits, Mood::Smiles, CHOICES);
        ensure!(!best.is_empty(), "aucun portrait assez net pour une mosaïque");
        let birth = self.catalog()?.birth(person)?;
        Ok(vec![best.into_iter().map(|portrait| Self::offered(portrait, birth.as_deref())).collect()])
    }

    /// Tuiles de `side` points des photos de rangs `wanted` dans `media`.
    /// `told` : l'avancement est montré à l'utilisateur.
    fn tiles(&self, media: &[MediaId], wanted: &[usize], side: u32, told: bool) -> Result<HashMap<usize, Tile>> {
        let catalog = self.catalog()?;
        let mut tiles = HashMap::with_capacity(wanted.len());
        for (done, &at) in wanted.iter().enumerate() {
            if told && done % 50 == 0 {
                self.set_task(Some(done as f32 / wanted.len() as f32));
            }
            let thumb = catalog.thumbnail(media[at]).ok().flatten().and_then(|jpeg| self.images.decode(&jpeg).ok());
            tiles.extend(thumb.map(|thumb| (at, Tile::of(&thumb, side))));
        }
        if told {
            self.set_task(None);
        }
        Ok(tiles)
    }

    /// Plan de la mosaïque du portrait `face` de `person` en `cols` vignettes
    /// par côté, et cette mosaïque en petit.
    pub fn mosaic_draft(&self, person: PersonId, face: FaceId, cols: u32) -> Result<(MosaicDraft, Picture)> {
        let (portraits, _) = self.chosen(person)?;
        let portrait = portraits.iter().find(|portrait| portrait.face == face).context("ce portrait n'est plus à cette personne")?;
        let target = self.upright(portrait, cols * 8)?;
        let catalog = self.catalog()?;
        let mut ids = catalog.media_ids(Some(person))?;
        if ids.len() < MOSAIC_ENOUGH {
            let own: HashSet<MediaId> = ids.iter().copied().collect();
            ids.extend(catalog.media_ids(None)?.into_iter().filter(|id| !own.contains(id)));
        }
        ids.truncate(MOSAIC_MOST);
        let side = (MOSAIC_PREVIEW_WIDTH / cols.max(1)).clamp(16, 48);
        let all: Vec<usize> = (0..ids.len()).collect();
        let mut read: Vec<(usize, Tile)> = self.tiles(&ids, &all, side, true)?.into_iter().collect();
        read.sort_unstable_by_key(|(at, _)| *at);
        let (media, tiles): (Vec<MediaId>, Vec<Tile>) = read.into_iter().map(|(at, tile)| (ids[at], tile)).unzip();
        let plan = Plan::of(&target, cols, &tiles).context("aucune photo pour les tuiles")?;
        let small = plan.draw(plan.whole(), side, |at| tiles.get(at));
        Ok((MosaicDraft { person, plan, media, side }, small))
    }

    /// La zone `zone` de la mosaïque, avec des vignettes de `side` points.
    pub fn mosaic_detail(&self, draft: &MosaicDraft, zone: Zone, side: u32) -> Result<Picture> {
        let tiles = self.tiles(&draft.media, &draft.plan.shown(zone), side, false)?;
        Ok(draft.plan.draw(zone, side, |at| tiles.get(&at)))
    }

    /// Enregistre dans `folder` la mosaïque, avec des vignettes de `side` points.
    pub fn export_mosaic(&self, draft: &MosaicDraft, side: u32, folder: &Path) -> Result<PathBuf> {
        let whole = draft.plan.whole();
        let tiles = self.tiles(&draft.media, &draft.plan.shown(whole), side, true)?;
        let made = draft.plan.draw(whole, side, |at| tiles.get(&at));
        let path = self.free_path(&folder.join(format!("Mosaïque {}.jpg", file_name(&self.person_name(draft.person)?))))?;
        self.images.save_jpeg(&made, &path)?;
        Ok(path)
    }

    /// Copie dans `folder` les photos `ids`, réduites et nommées par leur
    /// date, sauf celles déjà envoyées de la part de `person`.
    pub fn send_photos(&self, person: PersonId, ids: &[MediaId], folder: &Path) -> Result<Sent> {
        let mut catalog = self.catalog()?;
        let already: HashSet<MediaId> = catalog.sent_media(person)?.into_iter().collect();
        let name = self.person_name(person)?;
        let new: Vec<MediaId> = ids.iter().copied().filter(|id| !already.contains(id)).collect();
        let mut sent = Sent { already: ids.len() - new.len(), ..Sent::default() };
        let mut copied = Vec::with_capacity(new.len());
        let mut failure = None;
        for (done, id) in new.iter().enumerate() {
            self.set_task(Some(done as f32 / new.len() as f32));
            let Ok(picture) = self.picture(*id, SENT_SIDE) else {
                sent.skipped += 1;
                continue;
            };
            // « 2024-05-12 10h30m07 Paulette.jpg » : classées par date dans n'importe quel dossier.
            let taken_at = catalog.shot(*id)?.map(|shot| shot.taken_at).unwrap_or_default();
            let stamp = match (taken_at.get(..10), taken_at.get(11..13), taken_at.get(14..16), taken_at.get(17..19)) {
                (Some(day), Some(hour), Some(minute), Some(second)) => format!("{day} {hour}h{minute}m{second} "),
                _ => String::new(),
            };
            let written = self.free_path(&folder.join(format!("{stamp}{}.jpg", file_name(&name)))).and_then(|path| self.images.save_jpeg(&picture, &path));
            match written {
                Ok(()) => copied.push(*id),
                // Dossier plein ou retiré : on s'arrête, ce qui est copié reste noté.
                Err(err) => {
                    failure = Some(err);
                    break;
                }
            }
        }
        self.set_task(None);
        catalog.record_sent(person, &copied)?;
        sent.copied = copied.len();
        match failure {
            Some(err) if copied.is_empty() => Err(err),
            Some(err) => {
                sent.stopped = Some((new.len() - copied.len() - sent.skipped, format!("{err:#}")));
                Ok(sent)
            }
            None => Ok(sent),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn a_name_becomes_a_file_name_windows_accepts() {
        assert_eq!(file_name("Zoé : bébé ?"), "Zoé bébé");
        assert_eq!(file_name("a/b\\c."), "a b c");
        assert_eq!(file_name(" ?. "), "Portraits");
        assert_eq!(file_name("Paulette"), "Paulette");
    }
}
