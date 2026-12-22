//! Sélections de portraits d'une personne : les plus beaux, les grimaces.

use super::Library;
use crate::domain::portraits::{self, Expression, Mood, Portrait};
use crate::domain::{MediaId, PersonId};
use anyhow::{Context as _, Result};
use std::cell::RefCell;
use std::collections::HashMap;

/// Nombre de photos d'un best-of.
const BEST_OF: usize = 60;
/// Nombre de portraits lus entre deux écritures dans l'index : une lecture
/// interrompue reprend là où elle s'est arrêtée.
const READ_BATCH: usize = 32;

impl Library {
    /// Les plus belles photos de `person` pour `mood`, la meilleure d'abord.
    pub fn best_of(&self, person: PersonId, mood: Mood) -> Result<Vec<MediaId>> {
        let portraits = self.read_portraits(person)?;
        Ok(portraits::best(&portraits, mood, BEST_OF).into_iter().map(|portrait| portrait.media).collect())
    }

    /// Portraits de `person`. L'expression de ceux qui sont assez nets est
    /// lue ici si elle ne l'a jamais été, puis gardée dans l'index.
    pub(super) fn read_portraits(&self, person: PersonId) -> Result<Vec<Portrait>> {
        let mut catalog = self.catalog()?;
        let mut portraits = catalog.portraits(person)?;
        let unread: Vec<usize> = (0..portraits.len())
            .filter(|&at| portraits[at].is_sharp() && portraits[at].expression.is_none())
            .collect();
        if unread.is_empty() {
            return Ok(portraits);
        }
        let (images, texts) = (self.readers.image_encoder.as_ref(), self.readers.text_encoder.as_ref());
        let (images, texts) = images.zip(texts).context("lecture des portraits indisponible")?;
        // Chaque phrase n'est encodée qu'une fois pour tous les portraits.
        let phrases: RefCell<HashMap<String, Option<Vec<f32>>>> = RefCell::default();
        let mut read = || -> Result<()> {
            for (done, batch) in unread.chunks(READ_BATCH).enumerate() {
                self.set_task(Some((done * READ_BATCH) as f32 / unread.len() as f32));
                let mut seen: Vec<(crate::domain::FaceId, Expression)> = Vec::with_capacity(batch.len());
                for &at in batch {
                    let Some(crop) = catalog.face_crop(portraits[at].face)? else { continue };
                    let face = images.encode_image(&self.images.decode(&crop)?)?;
                    let expression = portraits::expression(|phrase| {
                        let mut phrases = phrases.borrow_mut();
                        let text = phrases.entry(phrase.to_string()).or_insert_with(|| texts.encode(phrase).ok());
                        text.as_ref().map_or(f32::MIN, |text| face.iter().zip(text).map(|(a, b)| a * b).sum())
                    });
                    portraits[at].expression = Some(expression);
                    seen.push((portraits[at].face, expression));
                }
                catalog.record_expressions(&seen)?;
            }
            Ok(())
        };
        let outcome = read();
        self.set_task(None);
        outcome.map(|()| portraits)
    }
}
