//! Gomme par modèle : MI-GAN réinvente ce qui se trouve derrière la zone
//! effacée, textures comprises (ONNX, local).

use super::onnx::{Threads, open_session};
use crate::domain::Picture;
use crate::domain::ports::Inpainter;
use anyhow::{Result, anyhow, ensure};
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Valeurs du masque attendu par le modèle.
const KEEP: u8 = 255;
const FILL: u8 = 0;

pub struct MiGan {
    models_dir: PathBuf,
    session: Mutex<Option<Session>>,
}

impl MiGan {
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf(), session: Mutex::new(None) }
    }
}

impl Inpainter for MiGan {
    fn fill(&self, model: &Path, picture: &Picture, hole: &[bool]) -> Result<Picture> {
        let (w, h) = (picture.width as usize, picture.height as usize);
        let plane = w * h;
        ensure!(hole.len() == plane && picture.rgba.len() == plane * 4, "dimensions incohérentes");
        let mut image = vec![0u8; 3 * plane];
        for (i, pixel) in picture.rgba.chunks_exact(4).enumerate() {
            for c in 0..3 {
                image[c * plane + i] = pixel[c];
            }
        }
        let mask: Vec<u8> = hole.iter().map(|hole| if *hole { FILL } else { KEEP }).collect();
        let image = Tensor::from_array(([1, 3, h, w], image)).map_err(|e| anyhow!("{e}"))?;
        let mask = Tensor::from_array(([1, 1, h, w], mask)).map_err(|e| anyhow!("{e}"))?;
        let mut session = self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if session.is_none() {
            // Dimensions libres et opérations de recadrage : sur le processeur seul.
            *session = Some(open_session(&self.models_dir.join(model), Threads::Plain)?);
        }
        let session = session.as_mut().expect("chargé ci-dessus");
        let outputs = session
            .run(ort::inputs!["image" => image, "mask" => mask])
            .map_err(|e| anyhow!("{e}"))?;
        let (_, filled) = outputs["result"].try_extract_tensor::<u8>().map_err(|e| anyhow!("{e}"))?;
        ensure!(filled.len() == 3 * plane, "sortie inattendue du modèle de gomme");
        // On ne reprend du modèle que la zone effacée : le reste de la photo
        // n'est pas touché.
        let mut rgba = picture.rgba.clone();
        for (i, pixel) in rgba.chunks_exact_mut(4).enumerate().filter(|(i, _)| hole[*i]) {
            for c in 0..3 {
                pixel[c] = filled[c * plane + i];
            }
        }
        Ok(Picture { width: picture.width, height: picture.height, rgba })
    }
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::adapters::imaging::LocalImages;
    use crate::domain::edit::{self, Stroke};
    use crate::domain::ports::ImageFiles;

    /// Essai manuel : efface un trait horizontal et compare avec la gomme simple.
    /// `PHOTODEX_SAMPLES` : `photo.jpg@x0,y0,x1,y1,rayon` en fractions.
    /// `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES="a.jpg@0.4,0.5,0.6,0.5,0.03" PHOTODEX_OUT=dossier cargo test --release erases_with_the_model -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et une image"]
    fn erases_with_the_model() {
        let var = |name: &str| std::env::var(name).unwrap();
        let sample = var("PHOTODEX_SAMPLES");
        let (path, stroke) = sample.split_once('@').unwrap();
        let n: Vec<f32> = stroke.split(',').map(|v| v.parse().unwrap()).collect();
        let stroke = Stroke { points: vec![(n[0], n[1]), (n[2], n[3])], radius: n[4] };
        let picture = LocalImages.load(Path::new(path), 2560).unwrap();
        let hole = edit::hole(picture.width, picture.height, std::slice::from_ref(&stroke));
        let eraser = MiGan::new(Path::new(&var("PHOTODEX_MODELS")));
        let started = std::time::Instant::now();
        let filled = eraser.fill(Path::new("erase/migan_pipeline_v2.onnx"), &picture, &hole).unwrap();
        println!("modèle : {:?}", started.elapsed());
        let started = std::time::Instant::now();
        eraser.fill(Path::new("erase/migan_pipeline_v2.onnx"), &picture, &hole).unwrap();
        println!("modèle, appel suivant : {:?}", started.elapsed());
        let simple = edit::erase(&picture, std::slice::from_ref(&stroke));
        for (name, result) in [("modele", &filled), ("simple", &simple), ("avant", &picture)] {
            let out = Path::new(&var("PHOTODEX_OUT")).join(format!("gomme_{name}.jpg"));
            let _ = std::fs::remove_file(&out);
            LocalImages.save_jpeg(result, &out).unwrap();
        }
    }
}
