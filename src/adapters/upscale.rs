//! Agrandissement d'une photo par un modèle de super-résolution (ONNX,
//! local), tuile par tuile pour que la mémoire reste bornée.

use super::onnx::{Threads, open_session};
use crate::domain::Picture;
use crate::domain::ports::Upscaler;
use anyhow::{Result, anyhow, ensure};
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Bord de chaque tuile calculé mais jeté : le modèle y manque de voisinage,
/// et le garder ferait apparaître les jointures.
const MARGIN: usize = 16;

/// Côté des tuiles que le modèle `file` attend, et son facteur d'agrandissement.
fn geometry(file: &Path) -> Result<(usize, usize)> {
    match file.file_name().and_then(|name| name.to_str()) {
        Some("model_x2.onnx") => Ok((512, 2)),
        Some("model_x4.onnx" | "realesr-general-x4v3.onnx") => Ok((256, 4)),
        _ => Err(anyhow!("modèle d'agrandissement inconnu : {}", file.display())),
    }
}

/// Coins haut-gauche des zones utiles des tuiles qui couvrent `width × height`.
fn origins(width: usize, height: usize, step: usize) -> Vec<(usize, usize)> {
    (0..height)
        .step_by(step)
        .flat_map(|y| (0..width).step_by(step).map(move |x| (x, y)))
        .collect()
}

pub struct TiledUpscaler {
    models_dir: PathBuf,
    session: Mutex<Option<(PathBuf, Session)>>,
}

impl TiledUpscaler {
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf(), session: Mutex::new(None) }
    }
}

impl Upscaler for TiledUpscaler {
    fn factor(&self, model: &Path) -> Result<usize> {
        geometry(model).map(|(_, factor)| factor)
    }

    fn upscale(&self, model: &Path, picture: &Picture, progress: &(dyn Fn(f32) + Sync)) -> Result<Picture> {
        let (tile, factor) = geometry(model)?;
        let path = self.models_dir.join(model);
        let (w, h) = (picture.width as usize, picture.height as usize);
        ensure!(w > 0 && h > 0 && picture.rgba.len() == w * h * 4, "dimensions incohérentes");
        let mut session = self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if session.as_ref().is_none_or(|(loaded, _)| *loaded != path) {
            // Mesuré : l'accélérateur d'Apple double la vitesse sur les tuiles de
            // 256 points, mais la divise par trois sur celles de 512.
            let threads = if tile > 256 { Threads::Plain } else { Threads::All };
            *session = Some((path.clone(), open_session(&path, threads)?));
        }
        let (_, session) = session.as_mut().expect("chargé ci-dessus");

        let (out_w, out_h) = (w * factor, h * factor);
        let mut rgba = vec![255u8; out_w * out_h * 4];
        let step = tile - 2 * MARGIN;
        let origins = origins(w, h, step);
        let plane = tile * tile;
        let big = tile * factor;
        for (done, (left, top)) in origins.iter().copied().enumerate() {
            // La tuile déborde de MARGIN autour de sa zone utile ; hors de
            // l'image, on répète le bord.
            let mut input = vec![0f32; 3 * plane];
            for ty in 0..tile {
                let sy = (top + ty).saturating_sub(MARGIN).min(h - 1);
                for tx in 0..tile {
                    let sx = (left + tx).saturating_sub(MARGIN).min(w - 1);
                    let pixel = &picture.rgba[(sy * w + sx) * 4..][..3];
                    for c in 0..3 {
                        input[c * plane + ty * tile + tx] = pixel[c] as f32 / 255.0;
                    }
                }
            }
            let tensor = Tensor::from_array(([1, 3, tile, tile], input)).map_err(|e| anyhow!("{e}"))?;
            let outputs = session.run(ort::inputs!["input" => tensor]).map_err(|e| anyhow!("{e}"))?;
            let (_, output) = outputs["output"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
            ensure!(output.len() == 3 * big * big, "sortie inattendue du modèle d'agrandissement");
            let (useful_w, useful_h) = (step.min(w - left) * factor, step.min(h - top) * factor);
            for y in 0..useful_h {
                let from = (y + MARGIN * factor) * big + MARGIN * factor;
                let to = ((top * factor + y) * out_w + left * factor) * 4;
                for x in 0..useful_w {
                    for c in 0..3 {
                        let value = output[c * big * big + from + x];
                        rgba[to + x * 4 + c] = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
            }
            progress((done + 1) as f32 / origins.len() as f32);
        }
        Ok(Picture { width: out_w as u32, height: out_h as u32, rgba })
    }
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::adapters::imaging::LocalImages;
    use crate::domain::ports::ImageFiles;

    #[test]
    fn tiles_cover_the_image_without_overlap() {
        assert_eq!(origins(500, 230, 224), [(0, 0), (224, 0), (448, 0), (0, 224), (224, 224), (448, 224)]);
        assert_eq!(geometry(Path::new("upscale/model_x2.onnx")).unwrap(), (512, 2));
        assert!(geometry(Path::new("upscale/autre.onnx")).is_err());
    }

    /// Essai manuel : agrandit une image avec chaque modèle et chronomètre.
    /// `PHOTODEX_SIDE` : grand côté auquel l'image est d'abord ramenée.
    /// `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES=a.jpg PHOTODEX_SIDE=600 PHOTODEX_OUT=dossier cargo test --release upscales_a_photo -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et une image"]
    fn upscales_a_photo() {
        let var = |name: &str| std::env::var(name).unwrap();
        let side = var("PHOTODEX_SIDE").parse().unwrap();
        let picture = LocalImages.load(Path::new(&var("PHOTODEX_SAMPLES")), side).unwrap();
        let upscaler = TiledUpscaler::new(Path::new(&var("PHOTODEX_MODELS")));
        for file in ["realesr-general-x4v3.onnx", "model_x4.onnx", "model_x2.onnx"] {
            let started = std::time::Instant::now();
            let big = upscaler.upscale(&Path::new("upscale").join(file), &picture, &|_| ());
            let big = match big {
                Ok(big) => big,
                Err(err) => {
                    println!("{file} : échec, {err:#}");
                    continue;
                }
            };
            println!(
                "{file} : {}x{} -> {}x{} en {:?}",
                picture.width,
                picture.height,
                big.width,
                big.height,
                started.elapsed()
            );
            let out = Path::new(&var("PHOTODEX_OUT")).join(format!("{file}.jpg"));
            let _ = std::fs::remove_file(&out);
            LocalImages.save_jpeg(&big, &out).unwrap();
        }
    }
}
