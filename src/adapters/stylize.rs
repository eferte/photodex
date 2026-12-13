//! Avatars par stylisation : de petits modèles redessinent un portrait en
//! dessin animé, en peinture ou au trait (ONNX, local).

use super::onnx::{Threads, open_session};
use crate::domain::Picture;
use crate::domain::ports::Stylizer;
use anyhow::{Result, anyhow, bail, ensure};
use ort::session::Session;
use ort::value::Tensor;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Famille de modèle, reconnue au nom du fichier : chacune a ses conventions.
#[derive(Clone, Copy)]
enum Family {
    /// DCT-Net : image en lignes, bleu-vert-rouge, de 0 à 255.
    DctNet,
    /// AnimeGAN « face paint » : carré de 512, de -1 à 1.
    FacePaint,
    /// Informative Drawings : sort un dessin au trait, en gris.
    Drawing,
}

/// Côté du carré donné aux modèles : multiple de 16, comme ils l'exigent.
const SIDE: u32 = 512;

fn family(model: &Path) -> Result<Family> {
    let name = model.file_name().unwrap_or_default().to_string_lossy();
    Ok(match () {
        _ if name.starts_with("dctnet") => Family::DctNet,
        _ if name.starts_with("face_paint") => Family::FacePaint,
        _ if name.starts_with("drawing") => Family::Drawing,
        _ => bail!("modèle de stylisation inconnu : {name}"),
    })
}

pub struct Stylizers {
    models_dir: PathBuf,
    sessions: Mutex<HashMap<PathBuf, Session>>,
}

impl Stylizers {
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf(), sessions: Mutex::new(HashMap::new()) }
    }
}

/// Valeurs d'une image carrée, rangées par plan (`planar`) ou par point, dans
/// l'ordre de couleurs `order`, chacune passée par `scale`.
fn values(picture: &Picture, planar: bool, order: [usize; 3], scale: impl Fn(u8) -> f32) -> Vec<f32> {
    let plane = (picture.width * picture.height) as usize;
    let mut out = vec![0.0; 3 * plane];
    for (i, pixel) in picture.rgba.chunks_exact(4).enumerate() {
        for (c, &source) in order.iter().enumerate() {
            out[if planar { c * plane + i } else { i * 3 + c }] = scale(pixel[source]);
        }
    }
    out
}

fn run<'s>(session: &'s mut Session, name: &str, shape: Vec<usize>, input: Vec<f32>) -> Result<ort::session::SessionOutputs<'s>> {
    let tensor = Tensor::from_array((shape, input)).map_err(|e| anyhow!("{e}"))?;
    session.run(ort::inputs![name => tensor]).map_err(|e| anyhow!("{e}"))
}

impl Stylizer for Stylizers {
    fn stylize(&self, model: &Path, picture: &Picture) -> Result<Picture> {
        ensure!(picture.width == picture.height, "le portrait à styliser doit être carré");
        let family = family(model)?;
        let pixels = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
            .ok_or_else(|| anyhow!("image incohérente"))?;
        let pixels = image::imageops::resize(&pixels, SIDE, SIDE, image::imageops::FilterType::CatmullRom);
        let picture = Picture { width: SIDE, height: SIDE, rgba: pixels.into_raw() };
        let side = SIDE as usize;
        let plane = side * side;
        let mut sessions = self.sessions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.models_dir.join(model);
        if !sessions.contains_key(&path) {
            // Petits modèles à dimensions libres : le processeur seul suffit.
            sessions.insert(path.clone(), open_session(&path, Threads::Plain)?);
        }
        let session = sessions.get_mut(&path).expect("chargé ci-dessus");
        let mut rgba = vec![255u8; plane * 4];
        match family {
            Family::DctNet => {
                let input = values(&picture, false, [2, 1, 0], |v| v as f32);
                let outputs = run(session, "input_image:0", vec![side, side, 3], input)?;
                let (_, out) = outputs["output_image:0"].try_extract_tensor::<u8>().map_err(|e| anyhow!("{e}"))?;
                ensure!(out.len() == plane * 3, "sortie inattendue du modèle");
                for (pixel, bgr) in rgba.chunks_exact_mut(4).zip(out.chunks_exact(3)) {
                    pixel[..3].copy_from_slice(&[bgr[2], bgr[1], bgr[0]]);
                }
            }
            Family::FacePaint => {
                let input = values(&picture, true, [0, 1, 2], |v| v as f32 / 127.5 - 1.0);
                let outputs = run(session, "input_image", vec![1, 3, side, side], input)?;
                let (_, out) = outputs["output_image"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
                ensure!(out.len() == plane * 3, "sortie inattendue du modèle");
                for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
                    for c in 0..3 {
                        pixel[c] = ((out[c * plane + i] * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            Family::Drawing => {
                let input = values(&picture, true, [0, 1, 2], |v| v as f32 / 255.0);
                let outputs = run(session, "image", vec![1, 3, side, side], input)?;
                let (_, out) = outputs["lines"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
                ensure!(out.len() == plane, "sortie inattendue du modèle");
                for (pixel, line) in rgba.chunks_exact_mut(4).zip(out) {
                    pixel[..3].fill((line * 255.0).round().clamp(0.0, 255.0) as u8);
                }
            }
        }
        Ok(Picture { width: SIDE, height: SIDE, rgba })
    }
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::adapters::imaging::LocalImages;
    use crate::domain::avatar;
    use crate::domain::ports::ImageFiles;

    /// Essai manuel : stylise le portrait de chaque photo avec chaque modèle.
    /// `PHOTODEX_SAMPLES` : `photo.jpg@x,y,l,h` (cadre du visage en fractions).
    /// `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES="a.jpg@0.4,0.2,0.2,0.3" PHOTODEX_OUT=dossier cargo test --release stylizes_portraits -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et des images"]
    fn stylizes_portraits() {
        let var = |name: &str| std::env::var(name).unwrap();
        let stylizers = Stylizers::new(Path::new(&var("PHOTODEX_MODELS")));
        for (n, sample) in var("PHOTODEX_SAMPLES").split_whitespace().enumerate() {
            let (path, face) = sample.split_once('@').unwrap();
            let f: Vec<f32> = face.split(',').map(|v| v.parse().unwrap()).collect();
            let picture = LocalImages.load(Path::new(path), 2560).unwrap();
            let portrait = avatar::portrait(&picture, Some([f[0], f[1], f[2], f[3]]));
            let save = |name: &str, picture: &Picture| {
                let out = Path::new(&var("PHOTODEX_OUT")).join(format!("avatar{n}_{name}.jpg"));
                let _ = std::fs::remove_file(&out);
                LocalImages.save_jpeg(picture, &out).unwrap();
            };
            save("0photo", &portrait);
            for model in std::fs::read_dir(Path::new(&var("PHOTODEX_MODELS")).join("stylize")).unwrap() {
                let model = model.unwrap().path();
                let name = model.file_stem().unwrap().to_string_lossy().to_string();
                let started = std::time::Instant::now();
                match stylizers.stylize(&Path::new("stylize").join(model.file_name().unwrap()), &portrait) {
                    Ok(styled) => {
                        println!("{name} : {:?}", started.elapsed());
                        save(&name, &styled);
                    }
                    Err(err) => println!("{name} : échec {err:#}"),
                }
            }
        }
    }
}
