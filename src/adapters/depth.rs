//! Profondeur d'une photo par le modèle Depth Anything V2 (ONNX, local).

use super::onnx::{Threads, open_session};
use crate::domain::Picture;
use crate::domain::parallax::DepthMap;
use crate::domain::ports::DepthEstimator;
use anyhow::{Context as _, Result, anyhow, ensure};
use image::imageops::FilterType;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Le modèle découpe l'image en carrés de 14 pixels.
const PATCH: u32 = 14;
/// Petit côté de l'image donnée au modèle, celui de son entraînement.
const SIDE: u32 = 518;
/// Grand côté maximal : au-delà (panoramas), le calcul devient très long.
const LONGEST: u32 = 1036;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

pub struct DepthAnything {
    models_dir: PathBuf,
    /// Dernier modèle chargé et son fichier : on en change rarement.
    session: Mutex<Option<(PathBuf, Session)>>,
}

impl DepthAnything {
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf(), session: Mutex::new(None) }
    }
}

/// Dimensions données au modèle : petit côté de [`SIDE`], proportions
/// gardées, multiples de [`PATCH`].
fn model_size(width: u32, height: u32) -> (u32, u32) {
    let scale = SIDE as f32 / width.min(height).max(1) as f32;
    let fit = |side: u32| {
        let scaled = (side as f32 * scale).min(LONGEST as f32);
        ((scaled / PATCH as f32).round() as u32).max(1) * PATCH
    };
    (fit(width), fit(height))
}

impl DepthEstimator for DepthAnything {
    fn depth(&self, model: &Path, picture: &Picture) -> Result<DepthMap> {
        let path = self.models_dir.join(model);
        let rgba = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
            .context("dimensions incohérentes")?;
        let (w, h) = model_size(picture.width, picture.height);
        let resized = image::imageops::resize(&rgba, w, h, FilterType::CatmullRom);
        let plane = (w * h) as usize;
        let mut input = vec![0f32; 3 * plane];
        for (i, pixel) in resized.pixels().enumerate() {
            for c in 0..3 {
                input[c * plane + i] = (pixel[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
        let tensor = Tensor::from_array(([1, 3, h as usize, w as usize], input))
            .map_err(|e| anyhow!("{e}"))?;
        let mut session = self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if session.as_ref().is_none_or(|(loaded, _)| *loaded != path) {
            *session = Some((path.clone(), open_session(&path, Threads::All)?));
        }
        let (_, session) = session.as_mut().expect("chargé ci-dessus");
        let outputs =
            session.run(ort::inputs!["pixel_values" => tensor]).map_err(|e| anyhow!("{e}"))?;
        let (_, raw) =
            outputs["predicted_depth"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        ensure!(raw.len() == plane, "sortie inattendue du modèle de profondeur");
        Ok(DepthMap::from_raw(w, h, raw).softened())
    }
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::adapters::imaging::LocalImages;
    use crate::domain::ports::ImageFiles;

    #[test]
    fn model_size_keeps_proportions_in_multiples_of_the_patch() {
        assert_eq!(model_size(6016, 4016), (770, 518));
        assert_eq!(model_size(4016, 6016), (518, 770));
        assert_eq!(model_size(1000, 1000), (518, 518));
        assert_eq!(model_size(8000, 1000), (1036, 518));
    }

    /// Essai manuel : durée de chaque variante et carte de profondeur en image.
    /// `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES=a.jpg PHOTODEX_OUT=dossier cargo test --release times_depth -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et une image"]
    fn times_depth_variants() {
        let var = |name: &str| std::env::var(name).unwrap();
        let picture = LocalImages.load(Path::new(&var("PHOTODEX_SAMPLES")), 1600).unwrap();
        let estimator = DepthAnything::new(Path::new(&var("PHOTODEX_MODELS")));
        for file in ["model.onnx", "model_fp16.onnx", "model_quantized.onnx"] {
            let model = Path::new("depth").join(file);
            let loading = std::time::Instant::now();
            let first = estimator.depth(&model, &picture);
            let loaded = loading.elapsed();
            let Ok(depth) = first else {
                println!("{file} : échec, {:#}", first.unwrap_err());
                continue;
            };
            let started = std::time::Instant::now();
            estimator.depth(&model, &picture).unwrap();
            println!(
                "{file} : {}x{}, premier appel {loaded:?}, suivant {:?}",
                depth.width,
                depth.height,
                started.elapsed()
            );
            let out = Path::new(&var("PHOTODEX_OUT")).join(format!("{file}.png"));
            image::GrayImage::from_raw(depth.width, depth.height, depth.values)
                .unwrap()
                .save(out)
                .unwrap();
        }
    }

    /// Essai manuel de bout en bout : page HTML exportée et deux vues décalées.
    /// `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES=a.jpg PHOTODEX_OUT=dossier cargo test --release exports_a_parallax -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et une image"]
    fn exports_a_parallax_page() {
        use crate::domain::parallax::shift;
        let var = |name: &str| std::env::var(name).unwrap();
        let out = PathBuf::from(var("PHOTODEX_OUT"));
        let picture = LocalImages.load(Path::new(&var("PHOTODEX_SAMPLES")), 2560).unwrap();
        let estimator = DepthAnything::new(Path::new(&var("PHOTODEX_MODELS")));
        let depth = estimator.depth(Path::new("depth/model_fp16.onnx"), &picture).unwrap();
        for (name, dx) in [("gauche", -1.0), ("droite", 1.0)] {
            let started = std::time::Instant::now();
            let shifted = shift(&picture, &depth, dx, 0.3);
            println!("vue {name} : {}x{} en {:?}", shifted.width, shifted.height, started.elapsed());
            let path = out.join(format!("vue_{name}.jpg"));
            let _ = std::fs::remove_file(&path);
            LocalImages.save_jpeg(&shifted, &path).unwrap();
        }
        let page = out.join("parallaxe.html");
        let _ = std::fs::remove_file(&page);
        LocalImages.save_parallax(&picture, &depth, "essai", &page).unwrap();
        println!("page : {} Ko", std::fs::metadata(&page).unwrap().len() / 1000);
    }
}
