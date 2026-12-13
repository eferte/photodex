//! Détourage du sujet principal par le modèle BiRefNet (ONNX, local).

use super::onnx::{Threads, open_session};
use crate::domain::Picture;
use crate::domain::cutout::Mask;
use crate::domain::ports::SubjectCutter;
use anyhow::{Context as _, Result, anyhow, ensure};
use image::imageops::FilterType;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Côté de l'image carrée donnée au modèle, fixé par son export.
const SIDE: u32 = 1024;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

pub struct BiRefNet {
    models_dir: PathBuf,
    session: Mutex<Option<(PathBuf, Session)>>,
}

impl BiRefNet {
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf(), session: Mutex::new(None) }
    }
}

/// Image ramenée à un carré de `side`, en trois plans normalisés.
pub(super) fn planes(picture: &Picture, side: u32, mean: [f32; 3], std: [f32; 3]) -> Result<Vec<f32>> {
    let rgba = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
        .context("dimensions incohérentes")?;
    let resized = image::imageops::resize(&rgba, side, side, FilterType::Triangle);
    let plane = (side * side) as usize;
    let mut input = vec![0f32; 3 * plane];
    for (i, pixel) in resized.pixels().enumerate() {
        for c in 0..3 {
            input[c * plane + i] = (pixel[c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    Ok(input)
}

impl SubjectCutter for BiRefNet {
    fn subject(&self, model: &Path, picture: &Picture) -> Result<Mask> {
        let path = self.models_dir.join(model);
        let input = planes(picture, SIDE, MEAN, STD)?;
        let side = SIDE as usize;
        let tensor = Tensor::from_array(([1, 3, side, side], input)).map_err(|e| anyhow!("{e}"))?;
        let mut session = self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if session.as_ref().is_none_or(|(loaded, _)| *loaded != path) {
            *session = Some((path.clone(), open_session(&path, Threads::All)?));
        }
        let (_, session) = session.as_mut().expect("chargé ci-dessus");
        let outputs =
            session.run(ort::inputs!["input_image" => tensor]).map_err(|e| anyhow!("{e}"))?;
        let (_, raw) =
            outputs["output_image"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        ensure!(raw.len() == side * side, "sortie inattendue du modèle de détourage");
        // Le modèle rend un score ; la sigmoïde en fait une appartenance de 0 à 1.
        let values = raw.iter().map(|v| (255.0 / (1.0 + (-v).exp())).round() as u8).collect();
        Ok(Mask { width: SIDE, height: SIDE, values })
    }
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::adapters::imaging::LocalImages;
    use crate::domain::cutout::preview;
    use crate::domain::ports::ImageFiles;

    /// Essai manuel : détoure des photos et enregistre l'aperçu sur damier.
    /// `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES="a.jpg b.jpg" PHOTODEX_OUT=dossier cargo test --release cuts_out_subjects -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et des images"]
    fn cuts_out_subjects() {
        let var = |name: &str| std::env::var(name).unwrap();
        let cutter = BiRefNet::new(Path::new(&var("PHOTODEX_MODELS")));
        for (i, sample) in var("PHOTODEX_SAMPLES").split(';').enumerate() {
            let picture = LocalImages.load(Path::new(sample), 2560).unwrap();
            let started = std::time::Instant::now();
            let mask = cutter.subject(Path::new("cutout/model_fp16.onnx"), &picture).unwrap();
            let (lo, hi) = (mask.values.iter().min().unwrap(), mask.values.iter().max().unwrap());
            println!("{sample} : {:?}, sujet {:.0} %, valeurs {lo}–{hi}", started.elapsed(), mask.coverage() * 100.0);
            let path = Path::new(&var("PHOTODEX_OUT")).join(format!("detoure_{i}.jpg"));
            let _ = std::fs::remove_file(&path);
            LocalImages.save_jpeg(&preview(&picture, &mask), &path).unwrap();
            let png = path.with_extension("png");
            let _ = std::fs::remove_file(&png);
            LocalImages.save_png(&crate::domain::cutout::cut(&picture, &mask), &png).unwrap();
        }
    }
}
