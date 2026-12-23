//! Visages et personnes : nommer, corriger, regrouper, réexaminer.

use super::{FaceReport, Library, Reviewed};
use crate::domain::faces::{self, FaceState, Groups};
use crate::domain::ports::Catalog;
use crate::domain::{FaceId, MediaId, PersonId, Picture, check};
use anyhow::{Context as _, Result};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering::Relaxed;

/// Côté auquel la photo est lue pour la vue élargie autour d'un visage.
const SURROUNDINGS_SIDE: u32 = 2560;

/// Visage que personne n'a nommé.
#[derive(Clone)]
pub struct UnnamedFace {
    pub id: FaceId,
    pub media: MediaId,
    /// Prénom de la personne qui lui ressemble le plus, si elle est assez proche.
    pub likely: Option<String>,
}

/// Corrections qu'on peut annuler, l'une après l'autre.
const UNDOABLE: usize = 50;

impl Library {
    /// Fait `work`, qui corrige `faces`, et retient de quoi l'annuler.
    fn correct<T>(&self, faces: &[FaceId], group: bool, work: impl FnOnce(&mut dyn Catalog) -> Result<T>) -> Result<T> {
        let mut catalog = self.catalog()?;
        let before = catalog.face_states(faces, group)?;
        let done = work(&mut *catalog)?;
        self.remember(before);
        Ok(done)
    }

    fn remember(&self, before: Vec<FaceState>) {
        let mut corrections = self.corrections.lock().unwrap();
        corrections.push(before);
        if corrections.len() > UNDOABLE {
            corrections.remove(0);
        }
    }

    /// Annule la dernière correction de visages et rend les visages remis en
    /// place ; `None` s'il n'y en a plus à annuler.
    pub fn undo_correction(&self) -> Result<Option<Vec<FaceId>>> {
        let mut catalog = self.catalog()?;
        let Some(before) = self.corrections.lock().unwrap().pop() else { return Ok(None) };
        let restored = catalog.restore_faces(&before);
        if restored.is_err() {
            self.corrections.lock().unwrap().push(before);
        }
        restored.map(Some)
    }

    /// Enregistre et nomme un visage que l'utilisateur a entouré à la main
    /// (`bounds` en fractions de l'image).
    pub fn tag_face(&self, media: MediaId, bounds: [f32; 4], name: &str) -> Result<()> {
        let reader = self.readers.face_reader.as_ref().context("les modèles de visages sont absents")?;
        let mut catalog = self.catalog()?;
        // Un visage déjà connu à cet endroit (par exemple d'une personne mise à
        // la corbeille, donc sans cadre) est nommé tel quel, avec tout son groupe.
        let known = catalog.face_at(media, bounds, name)?;
        let id = match known {
            Some(known) => known,
            None => {
                let face = reader.face_in(&catalog.media_path(media)?, catalog.media_turns(media)?, bounds)?;
                catalog.add_face(media, &face)?
            }
        };
        let mut before = catalog.face_states(&[id], true)?;
        if known.is_none() {
            before.iter_mut().for_each(|state| state.discarded = true);
        }
        catalog.name_face(id, name)?;
        self.remember(before);
        self.merge_due.store(true, Relaxed);
        Ok(())
    }

    /// Donne un nom au visage `face`. Les groupes d'inconnus qui lui
    /// ressemblent nettement le rejoindront au prochain [`Self::review`].
    pub fn name_face(&self, face: FaceId, name: &str) -> Result<()> {
        self.correct(&[face], true, |catalog| catalog.name_face(face, name))?;
        self.merge_due.store(true, Relaxed);
        Ok(())
    }

    /// Dit que, sur ces médias, `person` est en fait `name` : ses visages y
    /// changent de personne. Rend leur nombre.
    pub fn rename_faces(&self, person: PersonId, media: &[MediaId], name: &str) -> Result<usize> {
        let faces = self.catalog()?.person_faces_on(person, media)?;
        self.correct(&faces, true, |catalog| faces.iter().try_for_each(|face| catalog.name_face(*face, name)))?;
        self.merge_due.store(true, Relaxed);
        Ok(faces.len())
    }

    pub fn detach_face(&self, face: FaceId) -> Result<()> {
        self.correct(&[face], false, |catalog| catalog.detach_face(face))
    }

    /// Dit que `person` ne figure pas sur la photo `media`.
    pub fn detach_person(&self, media: MediaId, person: PersonId) -> Result<()> {
        let faces = self.catalog()?.person_faces_on(person, &[media])?;
        self.correct(&faces, false, |catalog| catalog.detach_person(media, person))
    }

    /// Visages sans nom et le prénom qui leur va le mieux, s'il y en a un :
    /// les plus ressemblants d'abord.
    pub fn unnamed_faces(&self) -> Result<Vec<UnnamedFace>> {
        let catalog = self.catalog()?;
        let names: HashMap<PersonId, String> =
            catalog.people(false)?.into_iter().filter_map(|person| Some((person.id, person.name?))).collect();
        let named = Groups::new(catalog.assigned_faces(false)?.into_iter().filter(|(person, _)| names.contains_key(person)));
        let faces = catalog.unnamed_faces()?;
        let mut likely: Vec<_> = named.likely(&faces, &catalog.refusals()?).into_iter().zip(&faces).collect();
        let score = |likely: &Option<(PersonId, f32)>| likely.map_or(f32::MIN, |(_, score)| score);
        likely.sort_by(|(a, _), (b, _)| score(b).total_cmp(&score(a)));
        Ok(likely
            .into_iter()
            .map(|(likely, (id, face))| UnnamedFace {
                id: *id,
                media: face.media,
                likely: likely.and_then(|(person, _)| names.get(&person).cloned()),
            })
            .collect())
    }

    /// Donne ce visage, et lui seul, à la personne `name`. Les
    /// groupes d'inconnus qui lui ressemblent nettement la rejoindront au
    /// prochain [`Self::review`].
    pub fn give_face(&self, face: FaceId, name: &str) -> Result<()> {
        self.correct(&[face], false, |catalog| catalog.give_face(face, name))?;
        self.merge_due.store(true, Relaxed);
        Ok(())
    }

    pub fn faces_to_check(&self, person: PersonId) -> Result<check::ToCheck> {
        Ok(check::to_check(&self.catalog()?.person_faces(person)?))
    }

    /// Ce que l'utilisateur a dit d'une page de visages : `right` sont bien
    /// ceux de `person`, `wrong` la quittent, `unsure` sont mis de côté. Un
    /// réexamen a pu en déplacer entre-temps : ceux-là restent où ils sont.
    pub fn check_faces(&self, person: PersonId, right: &[FaceId], wrong: &[FaceId], unsure: &[FaceId]) -> Result<()> {
        let hers: HashSet<FaceId> = self.catalog()?.person_faces(person)?.into_iter().map(|placed| placed.id).collect();
        let checked: Vec<FaceId> = right.iter().chain(wrong).chain(unsure).copied().filter(|face| hers.contains(face)).collect();
        self.correct(&checked, false, |catalog| {
            catalog.confirm_faces(person, right)?;
            catalog.set_faces_aside(person, unsure)?;
            wrong.iter().filter(|face| hers.contains(face)).try_for_each(|face| catalog.detach_face(*face))
        })
    }

    /// La photo `media` autour du visage `face`, et le cadre du visage dans cette vue.
    pub fn face_surroundings(&self, face: FaceId, media: MediaId) -> Result<(Picture, [f32; 4])> {
        let tags = self.catalog()?.faces_in(media)?;
        let tag = tags.iter().find(|tag| tag.id == face).context("ce visage n'a plus de cadre")?;
        Ok(check::surroundings(&self.picture(media, SURROUNDINGS_SIDE)?, tag.bounds))
    }

    /// Retire le cadre du visage `face` : erreur de détection, ou cadre en double.
    pub fn discard_face(&self, face: FaceId) -> Result<()> {
        self.correct(&[face], false, |catalog| catalog.discard_face(face))
    }

    /// Réexamine les personnes que l'utilisateur a corrigées et fond dans
    /// celles qu'il vient de nommer les inconnus qui leur ressemblent. Une
    /// indexation en cours s'en charge elle-même, à la fin du lot qu'elle traite.
    pub fn review(&self) -> Result<()> {
        let _turn = match self.indexing.try_lock() {
            Ok(turn) => turn,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                self.review_due.store(true, Relaxed);
                return Ok(());
            }
        };
        self.follow_corrections(self.catalog()?.as_mut())
    }

    pub(super) fn follow_corrections(&self, catalog: &mut dyn Catalog) -> Result<()> {
        self.review_waiting(catalog)?;
        if self.merge_due.swap(false, Relaxed) {
            merge_lookalikes(catalog)?;
        }
        choose_covers(catalog)
    }

    /// Prénoms à proposer pour un visage : toutes les personnes nommées, de
    /// la plus à la moins ressemblante à `face` avec leur ressemblance, puis
    /// les autres, les plus photographiées d'abord. Sans `face` (cadre tracé
    /// à la main, pas encore lu), seulement ce dernier ordre.
    pub fn likely_names(&self, face: Option<FaceId>) -> Result<Vec<(String, Option<f32>)>> {
        let catalog = self.catalog()?;
        let mut named: Vec<(PersonId, String)> =
            catalog.people(false)?.into_iter().filter_map(|person| Some((person.id, person.name?))).collect();
        let print = match face {
            Some(face) => catalog.face_print(face)?,
            None => None,
        };
        let Some(print) = print else {
            return Ok(named.into_iter().map(|(_, name)| (name, None)).collect());
        };
        let mut names = Vec::with_capacity(named.len());
        for (person, score) in Groups::new(catalog.assigned_faces(false)?).ranked(&print) {
            if let Some(at) = named.iter().position(|(id, _)| *id == person) {
                names.push((named.remove(at).1, Some(score)));
            }
        }
        names.extend(named.into_iter().map(|(_, name)| (name, None)));
        Ok(names)
    }

    /// Mesure le regroupement des visages sur ce que l'utilisateur a nommé et corrigé.
    pub fn face_report(&self) -> Result<FaceReport> {
        let catalog = self.catalog()?;
        let names: std::collections::HashMap<PersonId, String> =
            catalog.people(false)?.into_iter().filter_map(|person| Some((person.id, person.name?))).collect();
        let named: HashSet<PersonId> = names.keys().copied().collect();
        let nearest = Groups::new(catalog.assigned_faces(false)?)
            .nearest(&named, 10)
            .into_iter()
            .map(|(a, b, score)| (names[&a].clone(), names[&b].clone(), score))
            .collect();
        let refusals = catalog.refused_faces()?;
        let (refused, confirmed) = crate::domain::faces::calibrate(&catalog.confirmed_faces()?, &refusals);
        Ok(FaceReport { nearest, refusals: refusals.len(), refused, confirmed })
    }

    /// Les réexamens terminés depuis le dernier appel.
    pub fn take_reviewed(&self) -> Vec<Reviewed> {
        std::mem::take(&mut *self.reviewed.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    pub(super) fn review_waiting(&self, catalog: &mut dyn Catalog) -> Result<()> {
        self.review_due.store(false, Relaxed);
        for person in catalog.reviews_waiting()? {
            let review = catalog.review_of(person)?;
            let moves = review.moves();
            catalog.assign_faces(&moves)?;
            catalog.finish_review(person, review.stamp)?;
            let moved: Vec<(Option<String>, usize)> = review
                .rivals
                .iter()
                .map(|rival| (rival.name.clone(), moves.iter().filter(|(_, to)| *to == rival.person).count()))
                .filter(|(_, count)| *count > 0)
                .collect();
            if !moved.is_empty() {
                let mut reviewed = self.reviewed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                reviewed.push(Reviewed { name: review.name, moved });
            }
        }
        Ok(())
    }

    /// Autres groupes de visages qui ressemblent à `person`, du plus au moins
    /// ressemblant : des candidats à fusionner avec elle.
    pub fn similar_people(&self, person: PersonId) -> Result<Vec<crate::domain::Person>> {
        let catalog = self.catalog()?;
        let named = protected_people(catalog.as_ref())?;
        // Visages isolés compris, pour pouvoir les rattacher d'un clic ; les
        // groupes trop flous restent cachés.
        let mut offered: std::collections::HashMap<PersonId, crate::domain::Person> =
            catalog.mergeable_people()?.into_iter().map(|person| (person.id, person)).collect();
        // Ni ceux que l'utilisateur a déjà dits différents d'elle.
        let mut excluded = named;
        for (a, b) in catalog.refused_pairs()? {
            if a == person || b == person {
                excluded.extend([a, b]);
            }
        }
        let similar = Groups::new(catalog.assigned_faces(false)?).similar_to(person, &excluded);
        Ok(similar.into_iter().filter_map(|id| offered.remove(&id)).collect())
    }
}

/// Rattache chaque nouveau visage à la personne qui lui ressemble le plus, ou
/// crée une nouvelle personne.
pub(super) fn group_faces(catalog: &mut dyn Catalog) -> Result<()> {
    let unassigned = catalog.unassigned_faces()?;
    if unassigned.is_empty() {
        return Ok(());
    }
    // Corbeille comprise : un nouveau visage d'une personne écartée la rejoint
    // au lieu d'être proposé à nouveau.
    let mut groups = Groups::new(catalog.assigned_faces(true)?);
    let mut assignments = Vec::with_capacity(unassigned.len());
    for (id, face) in unassigned {
        let person = match groups.closest(&face) {
            Some(person) => person,
            None => catalog.create_person()?,
        };
        groups.add(person, face);
        assignments.push((id, person));
    }
    catalog.assign_faces(&assignments)
}

/// Choisit la vignette des personnes qui en attendent une.
pub(super) fn choose_covers(catalog: &mut dyn Catalog) -> Result<()> {
    for person in catalog.stale_covers()? {
        if let Some(face) = faces::cover(&catalog.cover_candidates(person)?) {
            catalog.set_cover(person, face)?;
        }
    }
    Ok(())
}

/// Personnes à ne jamais fondre dans une autre, voir [`Catalog::protected_people`].
fn protected_people(catalog: &dyn Catalog) -> Result<HashSet<PersonId>> {
    Ok(catalog.protected_people()?.into_iter().collect())
}

/// Fusionne les groupes de visages quasi identiques.
pub(super) fn merge_lookalikes(catalog: &mut dyn Catalog) -> Result<()> {
    let named = protected_people(catalog)?;
    let refused = catalog.refused_pairs()?;
    for (absorbed, kept) in Groups::new(catalog.assigned_faces(false)?).merges(&named, &refused) {
        catalog.merge_persons(absorbed, kept, false)?;
    }
    Ok(())
}
