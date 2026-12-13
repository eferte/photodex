//! Sélection d'un objet au clic : EdgeTAM trouve l'objet désigné, ViTMatte
//! affine ensuite ses bords (cheveux, flou). Modèles ONNX, en local.

use super::cutout::planes;
use super::onnx::{Threads, open_session};
use crate::domain::Picture;
use crate::domain::cutout::{BACKGROUND, Click, Mask, SUBJECT, UNSURE};
use crate::domain::ports::ObjectPicker;
use anyhow::{Context as _, Result, anyhow, ensure};
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Côté de l'image carrée donnée à EdgeTAM.
const SIDE: u32 = 1024;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
/// Dimensions des trois niveaux de description d'image qu'EdgeTAM produit.
const LEVELS: [(&str, [usize; 4]); 3] = [
    ("image_embeddings.0", [1, 32, 256, 256]),
    ("image_embeddings.1", [1, 64, 128, 128]),
    ("image_embeddings.2", [1, 256, 64, 64]),
];
/// Grand côté de l'image donnée à ViTMatte : au-delà, mémoire et durée explosent.
const MATTE_SIDE: u32 = 1024;
/// ViTMatte veut des dimensions multiples de 32.
const MATTE_STEP: u32 = 32;
/// Largeur de la bande à affiner, en fractions du grand côté : peu vers
/// l'intérieur, davantage vers l'extérieur où partent les mèches.
const INSIDE: f32 = 1.0 / 130.0;
const OUTSIDE: f32 = 1.0 / 50.0;

/// Description d'une image par EdgeTAM, réutilisée d'un clic à l'autre.
struct Described {
    picture: (u32, u32, u64),
    levels: Vec<Vec<f32>>,
}

#[derive(Default)]
struct Loaded {
    encoder: Option<Session>,
    decoder: Option<Session>,
    matte: Option<Session>,
    described: Option<Described>,
}

pub struct ClickSelector {
    models_dir: PathBuf,
    loaded: Mutex<Loaded>,
}

impl ClickSelector {
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf(), loaded: Mutex::default() }
    }

    fn refine_with(&self, loaded: &mut Loaded, files: &[&str], picture: &Picture, rough: &Mask) -> Result<Mask> {
        let matte = files.iter().find(|file| file.starts_with("matte/")).context("modèle d'affinage absent du lot")?;
        refine(open(&mut loaded.matte, &self.models_dir.join(matte), Threads::All)?, picture, rough)
    }

    fn file(&self, files: &[&str], name: &str) -> Result<PathBuf> {
        let file = files.iter().find(|file| file.ends_with(name));
        Ok(self.models_dir.join(file.with_context(|| format!("fichier {name} absent du lot"))?))
    }
}

/// Empreinte rapide d'une image : dimensions et un point sur mille.
fn fingerprint(picture: &Picture) -> (u32, u32, u64) {
    let sum = picture.rgba.iter().step_by(1009).fold(0u64, |sum, v| sum.wrapping_mul(31) + *v as u64);
    (picture.width, picture.height, sum)
}

fn open<'a>(slot: &'a mut Option<Session>, path: &Path, threads: Threads) -> Result<&'a mut Session> {
    if slot.is_none() {
        *slot = Some(open_session(path, threads)?);
    }
    Ok(slot.as_mut().expect("chargé ci-dessus"))
}

fn describe(encoder: &mut Session, picture: &Picture) -> Result<Described> {
    let side = SIDE as usize;
    let input = planes(picture, SIDE, MEAN, STD)?;
    let tensor = Tensor::from_array(([1, 3, side, side], input)).map_err(|e| anyhow!("{e}"))?;
    let outputs = encoder.run(ort::inputs!["pixel_values" => tensor]).map_err(|e| anyhow!("{e}"))?;
    let levels = LEVELS
        .iter()
        .map(|(name, _)| {
            let (_, data) = outputs[*name].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
            Ok(data.to_vec())
        })
        .collect::<Result<_>>()?;
    Ok(Described { picture: fingerprint(picture), levels })
}

/// Masque grossier (256×256) de l'objet que désignent les clics.
fn locate(decoder: &mut Session, described: &Described, clicks: &[Click]) -> Result<Mask> {
    let points: Vec<f32> =
        clicks.iter().flat_map(|click| [click.x * SIDE as f32, click.y * SIDE as f32]).collect();
    let labels: Vec<i64> = clicks.iter().map(|click| click.keep as i64).collect();
    let tensor = |data: Vec<f32>, shape: Vec<usize>| {
        Tensor::from_array((shape, data)).map_err(|e| anyhow!("{e}"))
    };
    let mut inputs = ort::inputs![
        "input_points" => tensor(points, vec![1, 1, clicks.len(), 2])?,
        "input_labels" => Tensor::from_array(([1, 1, clicks.len()], labels)).map_err(|e| anyhow!("{e}"))?,
        "input_boxes" => tensor(Vec::new(), vec![1, 0, 4])?,
    ];
    for ((name, shape), level) in LEVELS.iter().zip(&described.levels) {
        inputs.push(((*name).into(), tensor(level.clone(), shape.to_vec())?.into()));
    }
    let outputs = decoder.run(inputs).map_err(|e| anyhow!("{e}"))?;
    let (_, scores) = outputs["iou_scores"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
    let (shape, masks) = outputs["pred_masks"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
    ensure!(shape.len() == 5 && !scores.is_empty(), "sortie inattendue du modèle de sélection");
    let (count, h, w) = (shape[2] as usize, shape[3] as usize, shape[4] as usize);
    ensure!(count == scores.len() && masks.len() == count * h * w, "sortie inattendue du modèle de sélection");
    // Le modèle propose plusieurs découpes (partie, objet, groupe) : avec un
    // seul clic on garde celle qu'il juge la meilleure ; avec plusieurs, la
    // première, qu'il réserve aux désignations précises.
    // Le modèle propose plusieurs découpes (détail, partie, objet entier).
    // Un seul clic ne dit pas laquelle on veut : on prend la plus étendue,
    // l'objet entier, quitte à en retirer ensuite. Avec plusieurs clics, la
    // désignation est précise et on suit le score du modèle.
    let area = |i: usize| masks[i * h * w..][..h * w].iter().filter(|v| **v > 0.0).count();
    let best = match clicks.len() {
        1 => (0..count).max_by_key(|i| area(*i)).unwrap_or(0),
        _ => (0..count).max_by(|a, b| scores[*a].total_cmp(&scores[*b])).unwrap_or(0),
    };
    let values = masks[best * h * w..][..h * w]
        .iter()
        .map(|v| (255.0 / (1.0 + (-v).exp())).round() as u8)
        .collect();
    Ok(Mask { width: w as u32, height: h as u32, values })
}

/// Origines des tuiles de côté `tile` qui couvrent une longueur `length` en
/// se chevauchant ; la dernière est calée sur le bord.
fn origins(length: usize, tile: usize) -> Vec<usize> {
    let stride = tile - tile / 4;
    let mut origins: Vec<usize> = (0..length.saturating_sub(tile)).step_by(stride).collect();
    origins.push(length.saturating_sub(tile));
    origins
}

/// Côté de tuile pour une longueur : au plus `MATTE_SIDE`, multiple de `MATTE_STEP`.
fn tile_side(length: u32) -> usize {
    (length.min(MATTE_SIDE) / MATTE_STEP * MATTE_STEP) as usize
}

/// Affine les bords de `rough` : ViTMatte décide, dans la bande incertaine,
/// de la part de chaque point qui appartient à l'objet. Le calcul se fait à
/// la définition de la photo, par tuiles, là où passe le contour : c'est ce
/// qui garde les mèches fines.
fn refine(matte: &mut Session, picture: &Picture, rough: &Mask) -> Result<Mask> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    ensure!(picture.rgba.len() == w * h * 4, "dimensions incohérentes");
    let (tw, th) = (tile_side(picture.width), tile_side(picture.height));
    if tw == 0 || th == 0 {
        // Image minuscule : rien à affiner.
        return Ok(rough.resized(picture.width, picture.height));
    }
    let longest = w.max(h) as f32;
    let trimap = rough
        .resized(picture.width, picture.height)
        .trimap((longest * INSIDE) as usize, (longest * OUTSIDE) as usize);
    // Là où deux tuiles se chevauchent, chacune pèse d'autant plus que le
    // point est loin de son bord : pas de couture visible.
    let (mut sum, mut weight) = (vec![0f32; w * h], vec![0f32; w * h]);
    let plane = tw * th;
    for y0 in origins(h, th) {
        for x0 in origins(w, tw) {
            let rows = || (y0..y0 + th).map(|y| y * w + x0);
            if !rows().any(|start| trimap[start..start + tw].contains(&UNSURE)) {
                continue;
            }
            let mut input = vec![0f32; 4 * plane];
            for (ty, start) in rows().enumerate() {
                for tx in 0..tw {
                    let (i, pixel) = (ty * tw + tx, &picture.rgba[(start + tx) * 4..]);
                    for c in 0..3 {
                        input[c * plane + i] = (pixel[c] as f32 / 255.0 - 0.5) / 0.5;
                    }
                    input[3 * plane + i] = trimap[start + tx] as f32 / 255.0;
                }
            }
            let tensor = Tensor::from_array(([1, 4, th, tw], input)).map_err(|e| anyhow!("{e}"))?;
            let outputs = matte.run(ort::inputs!["pixel_values" => tensor]).map_err(|e| anyhow!("{e}"))?;
            let (_, alphas) = outputs["alphas"].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
            ensure!(alphas.len() == plane, "sortie inattendue du modèle d'affinage");
            for (ty, start) in rows().enumerate() {
                for tx in 0..tw {
                    let edge = (tx.min(tw - 1 - tx).min(ty).min(th - 1 - ty) + 1) as f32;
                    sum[start + tx] += alphas[ty * tw + tx].clamp(0.0, 1.0) * edge;
                    weight[start + tx] += edge;
                }
            }
        }
    }
    let values = trimap
        .iter()
        .enumerate()
        .map(|(i, zone)| match *zone {
            SUBJECT => 255,
            BACKGROUND => 0,
            _ if weight[i] > 0.0 => (sum[i] / weight[i] * 255.0).round() as u8,
            _ => rough_value(rough, i, w, h),
        })
        .collect();
    Ok(Mask { width: picture.width, height: picture.height, values })
}

/// `picture` ramenée à `side` points au plus sur son grand côté (au plus proche voisin).
fn reduced(picture: &Picture, side: u32) -> Picture {
    let (w, h) = crate::adapters::imaging::fit_within(picture.width, picture.height, side);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = (y as u64 * picture.height as u64 / h as u64) as usize * picture.width as usize;
        for x in 0..w {
            let start = (row + (x as u64 * picture.width as u64 / w as u64) as usize) * 4;
            rgba.extend_from_slice(&picture.rgba[start..start + 4]);
        }
    }
    Picture { width: w, height: h, rgba }
}

/// Valeur du masque d'origine au point `i` d'une image `w` × `h`.
fn rough_value(rough: &Mask, i: usize, w: usize, h: usize) -> u8 {
    let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
    (rough.at(x / w as f32, y / h as f32) * 255.0).round() as u8
}

impl ObjectPicker for ClickSelector {
    fn pick(&self, files: &[&str], picture: &Picture, clicks: &[Click]) -> Result<Mask> {
        ensure!(!clicks.is_empty(), "cliquez d'abord sur l'objet à sélectionner");
        let mut loaded = self.loaded.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let loaded = &mut *loaded;
        if loaded.described.as_ref().is_none_or(|known| known.picture != fingerprint(picture)) {
            let encoder = open(&mut loaded.encoder, &self.file(files, "vision_encoder.onnx")?, Threads::All)?;
            loaded.described = Some(describe(encoder, picture)?);
        }
        let described = loaded.described.as_ref().expect("décrite ci-dessus");
        let decoder_file = self.file(files, "prompt_encoder_mask_decoder.onnx")?;
        let decoder = open(&mut loaded.decoder, &decoder_file, Threads::Plain)?;
        let rough = locate(decoder, described, clicks)?;
        // Un clic doit répondre vite : les bords sont affinés sur une réduction
        // de la photo, en une seule tuile. L'affinage à pleine définition, bien
        // plus long, reste à la demande (`refine`).
        self.refine_with(loaded, files, &reduced(picture, MATTE_SIDE), &rough)
    }

    fn refine(&self, files: &[&str], picture: &Picture, rough: &Mask) -> Result<Mask> {
        let mut loaded = self.loaded.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.refine_with(&mut loaded, files, picture, rough)
    }
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::adapters::imaging::LocalImages;
    use crate::domain::cutout::preview;
    use crate::domain::ports::ImageFiles;

    #[test]
    fn tiles_cover_the_whole_length_and_stay_inside() {
        assert_eq!(origins(1024, 1024), [0]);
        assert_eq!(origins(2560, 1024), [0, 768, 1536]);
        assert_eq!(origins(1100, 1024), [0, 76]);
        assert_eq!((tile_side(2560), tile_side(700), tile_side(20)), (1024, 672, 0));
    }

    #[test]
    #[ignore = "nécessite les modèles et des images"]
    fn picks_objects() {
        let var = |name: &str| std::env::var(name).unwrap();
        let matte = std::env::var("PHOTODEX_MATTE").unwrap_or("matte/model_quantized.onnx".into());
        let files = [
            "select/vision_encoder.onnx",
            "select/prompt_encoder_mask_decoder.onnx",
            matte.as_str(),
        ];
        let selector = ClickSelector::new(Path::new(&var("PHOTODEX_MODELS")));
        for (i, sample) in var("PHOTODEX_SAMPLES").split(';').enumerate() {
            let (path, at) = sample.split_once('@').unwrap();
            let (x, y) = at.split_once(',').unwrap();
            let click = Click { x: x.parse().unwrap(), y: y.parse().unwrap(), keep: true };
            let picture = LocalImages.load(Path::new(path), 2560).unwrap();
            let started = std::time::Instant::now();
            let first = selector.pick(&files, &picture, &[click]);
            let Ok(mask) = first else {
                println!("{sample} : échec, {:#}", first.unwrap_err());
                continue;
            };
            let first = started.elapsed();
            let started = std::time::Instant::now();
            selector.pick(&files, &picture, &[click]).unwrap();
            println!(
                "{sample} : premier clic {first:?}, suivant {:?}, objet {:.0} %",
                started.elapsed(),
                mask.coverage() * 100.0
            );
            let out = Path::new(&var("PHOTODEX_OUT")).join(format!("choisi_{i}.jpg"));
            let _ = std::fs::remove_file(&out);
            LocalImages.save_jpeg(&preview(&picture, &mask), &out).unwrap();
            // Le sujet posé sur du rouge vif : un liseré de l'ancien fond s'y voit tout de suite.
            let cut = crate::domain::cutout::cut(&picture, &mask);
            let mut on_red = cut.rgba.clone();
            for pixel in on_red.chunks_exact_mut(4) {
                let a = pixel[3] as f32 / 255.0;
                let over = |c: u8, back: f32| (c as f32 * a + back * (1.0 - a)).round() as u8;
                pixel.copy_from_slice(&[over(pixel[0], 230.0), over(pixel[1], 20.0), over(pixel[2], 20.0), 255]);
            }
            let out = Path::new(&var("PHOTODEX_OUT")).join(format!("choisi_{i}_rouge.jpg"));
            let _ = std::fs::remove_file(&out);
            LocalImages.save_jpeg(&Picture { width: cut.width, height: cut.height, rgba: on_red }, &out).unwrap();
        }
    }
}
