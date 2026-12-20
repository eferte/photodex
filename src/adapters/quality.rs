//! Analyseur de qualité : netteté et luminosité de chaque photo.

use super::imaging::{fit_within, working_of};
use crate::domain::faces::sharpness;
use crate::domain::ports::Analyzer;
use crate::domain::{Finding, Media, MediaKind};

/// Grand côté de l'image mesurée : assez pour voir un flou de bougé, et la
/// même échelle pour toutes les photos, donc des nettetés comparables.
const SIDE: u32 = 1024;

/// La photo est découpée en `TILES` × `TILES` zones.
const TILES: u32 = 4;

pub struct Quality;

impl Analyzer for Quality {
    fn name(&self) -> &'static str {
        "quality"
    }

    fn version(&self) -> u32 {
        2
    }

    fn analyze(&self, media: &Media) -> Vec<Finding> {
        if media.kind != MediaKind::Image {
            return Vec::new();
        }
        let Some(working) = working_of(media) else { return Vec::new() };
        let (w, h) = fit_within(working.image.width(), working.image.height(), SIDE);
        let small = image::imageops::resize(&working.image, w, h, image::imageops::FilterType::Triangle);
        let gray = image::DynamicImage::ImageRgb8(small).into_luma8();
        let brightness = gray.as_raw().iter().map(|v| *v as f32).sum::<f32>() / (255.0 * gray.len().max(1) as f32);
        // La netteté est celle de la zone la plus nette : un portrait au fond
        // flou reste une photo nette.
        let (tw, th) = ((w / TILES).max(1), (h / TILES).max(1));
        let mut sharpest = 0f32;
        for ty in 0..TILES.min(h) {
            for tx in 0..TILES.min(w) {
                let tile = image::imageops::crop_imm(&gray, tx * tw, ty * th, tw, th).to_image();
                sharpest = sharpest.max(sharpness(tile.as_raw(), tw as usize));
            }
        }
        vec![Finding::Quality { sharpness: sharpest, brightness }]
    }
}
