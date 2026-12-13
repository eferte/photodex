//! Empreintes sémantiques SigLIP 2 (multilingue), via ONNX Runtime, en local :
//! les images à l'indexation, les requêtes à la recherche. Les deux modèles
//! projettent dans le même espace, où image et texte se comparent directement.

use super::onnx::{Threads, open_session};
use crate::domain::ports::{Analyzer, ImageEncoder, TextEncoder};
use crate::domain::{Finding, Media, Picture};
use anyhow::{Result, anyhow, ensure};
use ort::session::Session;
use ort::value::Tensor;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Sous-dossier des modèles.
const DIR: &str = "siglip2";
const VISION_FILE: &str = "vision_model.onnx";
const TEXT_FILE: &str = "text_model.onnx";
const TOKENIZER_FILE: &str = "tokenizer.json";
/// Sortie des deux modèles qui porte l'empreinte.
const OUTPUT: &str = "pooler_output";

/// Côté de l'image carrée attendue par le modèle.
const SIZE: u32 = 256;
/// Longueur fixe des requêtes, en jetons : le modèle a été entraîné ainsi.
const TOKENS: usize = 64;
/// Nombre d'images par inférence.
const INFERENCE_BATCH: usize = 16;

fn normalize(vector: &[f32]) -> Vec<f32> {
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt().max(f32::EPSILON);
    vector.iter().map(|v| v / norm).collect()
}

/// Analyseur : empreinte de chaque image, calculée sur sa vignette.
pub struct SiglipImages {
    path: PathBuf,
    /// Chargé à la première image : le modèle peut arriver après le lancement.
    session: Mutex<Option<Session>>,
}

impl SiglipImages {
    pub fn new(models_dir: &Path) -> Self {
        Self { path: models_dir.join(DIR).join(VISION_FILE), session: Mutex::new(None) }
    }

    /// Pixels d'une image dans l'ordre attendu par le modèle : l'image entière
    /// ramenée à un carré (sans rognage), valeurs entre -1 et 1.
    fn preprocess(jpeg: &[u8]) -> Result<Vec<f32>> {
        Ok(Self::planes(image::load_from_memory(jpeg)?))
    }

    fn planes(image: image::DynamicImage) -> Vec<f32> {
        let image = image.resize_exact(SIZE, SIZE, image::imageops::FilterType::Triangle).to_rgb8();
        let plane = (SIZE * SIZE) as usize;
        let mut input = vec![0f32; 3 * plane];
        for (x, y, pixel) in image.enumerate_pixels() {
            let i = (y * SIZE + x) as usize;
            for c in 0..3 {
                input[c * plane + i] = pixel[c] as f32 / 127.5 - 1.0;
            }
        }
        input
    }

    /// Empreintes d'un lot d'images prétraitées, en une seule inférence.
    fn embed(&self, inputs: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
        let shape = [inputs.len(), 3, SIZE as usize, SIZE as usize];
        let tensor = Tensor::from_array((shape, inputs.concat())).map_err(|e| anyhow!("{e}"))?;
        let mut session = self.session.lock().unwrap();
        if session.is_none() {
            *session = Some(open_session(&self.path, Threads::All)?);
        }
        let session = session.as_mut().expect("chargé ci-dessus");
        let outputs =
            session.run(ort::inputs!["pixel_values" => tensor]).map_err(|e| anyhow!("{e}"))?;
        let (_, data) = outputs[OUTPUT].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        ensure!(data.len() % inputs.len() == 0, "sortie inattendue du modèle d'images");
        Ok(data.chunks_exact(data.len() / inputs.len()).map(normalize).collect())
    }
}

impl ImageEncoder for SiglipImages {
    fn encode_image(&self, picture: &Picture) -> Result<Vec<f32>> {
        let pixels = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
            .ok_or_else(|| anyhow!("image incohérente"))?;
        let mut embedded = self.embed(&[Self::planes(pixels.into())])?;
        embedded.pop().ok_or_else(|| anyhow!("empreinte absente"))
    }
}

impl Analyzer for SiglipImages {
    fn name(&self) -> &'static str {
        "siglip2"
    }

    fn version(&self) -> u32 {
        1
    }

    fn uses_thumbnail(&self) -> bool {
        true
    }

    fn ready(&self) -> bool {
        self.path.is_file()
    }

    fn analyze(&self, media: &Media) -> Vec<Finding> {
        self.analyze_batch(std::slice::from_ref(media)).pop().unwrap_or_default()
    }

    fn analyze_batch(&self, batch: &[Media]) -> Vec<Vec<Finding>> {
        // Prétraitement en parallèle, puis inférence par paquets : le modèle
        // exploite alors tous les cœurs sans concurrence.
        let inputs: Vec<Option<Vec<f32>>> = batch
            .par_iter()
            .map(|media| Self::preprocess(media.thumbnail.as_deref()?).ok())
            .collect();
        let mut findings: Vec<Vec<Finding>> = batch.iter().map(|_| Vec::new()).collect();
        let usable: Vec<usize> = (0..batch.len()).filter(|&i| inputs[i].is_some()).collect();
        for chunk in usable.chunks(INFERENCE_BATCH) {
            let pixels: Vec<Vec<f32>> = chunk.iter().filter_map(|&i| inputs[i].clone()).collect();
            match self.embed(&pixels) {
                Ok(embeddings) => {
                    for (&i, embedding) in chunk.iter().zip(embeddings) {
                        findings[i] = vec![Finding::Embedding(embedding)];
                    }
                }
                Err(err) => {
                    eprintln!("siglip : {err:#}");
                    chunk.iter().for_each(|&i| findings[i] = vec![Finding::Failed]);
                }
            }
        }
        findings
    }
}

struct TextModel {
    tokenizer: tokenizers::Tokenizer,
    session: Mutex<Session>,
    /// Jeton de remplissage, pour compléter les requêtes à [`TOKENS`] jetons.
    padding: i64,
}

/// Encodeur des requêtes. Le modèle (plus d'un gigaoctet) n'est chargé qu'à la
/// première recherche, pour ne pas ralentir le démarrage.
pub struct SiglipText {
    dir: PathBuf,
    model: Mutex<Option<std::sync::Arc<TextModel>>>,
}

impl SiglipText {
    pub fn new(models_dir: &Path) -> Self {
        Self { dir: models_dir.join(DIR), model: Mutex::new(None) }
    }

    fn model(&self) -> Result<std::sync::Arc<TextModel>> {
        let mut model = self.model.lock().unwrap();
        if model.is_none() {
            ensure!(
                self.dir.join(TEXT_FILE).is_file() && self.dir.join(TOKENIZER_FILE).is_file(),
                "le modèle de recherche n'est pas encore téléchargé"
            );
            *model = Some(std::sync::Arc::new(self.load()?));
        }
        Ok(model.clone().expect("chargé ci-dessus"))
    }

    fn load(&self) -> Result<TextModel> {
        let tokenizer = tokenizers::Tokenizer::from_file(self.dir.join(TOKENIZER_FILE))
            .map_err(|e| anyhow!("tokenizer : {e}"))?;
        let padding = tokenizer.token_to_id("<pad>").map_or(0, i64::from);
        let session = Mutex::new(open_session(&self.dir.join(TEXT_FILE), Threads::All)?);
        Ok(TextModel { tokenizer, session, padding })
    }
}

impl TextEncoder for SiglipText {
    fn encode(&self, text: &str) -> Result<Vec<f32>> {
        let model = self.model()?;

        // Le modèle a été entraîné sur du texte en minuscules.
        let encoding = model
            .tokenizer
            .encode(text.to_lowercase(), true)
            .map_err(|e| anyhow!("tokenizer : {e}"))?;
        let mut ids: Vec<i64> = encoding.get_ids().iter().map(|&id| id as i64).collect();
        ids.resize(TOKENS, model.padding);
        let tensor = Tensor::from_array(([1usize, TOKENS], ids)).map_err(|e| anyhow!("{e}"))?;
        let mut session = model.session.lock().unwrap();
        let outputs =
            session.run(ort::inputs!["input_ids" => tensor]).map_err(|e| anyhow!("{e}"))?;
        let (_, data) = outputs[OUTPUT].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        Ok(normalize(data))
    }
}

#[cfg(test)]
mod smoke {
    use super::*;

    /// Essai manuel : entrées et sorties des modèles, puis jetons d'une requête.
    /// `PHOTODEX_MODELS=… PHOTODEX_QUERIES="mer:montagne" cargo test --release siglip::smoke -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles"]
    fn describes_models_and_tokens() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} manquant"));
        let dir = PathBuf::from(var("PHOTODEX_MODELS")).join(DIR);
        for file in [VISION_FILE, TEXT_FILE] {
            let session = open_session(&dir.join(file), Threads::All).unwrap();
            let inputs: Vec<_> = session.inputs().iter().map(|i| i.name().to_string()).collect();
            let outputs: Vec<_> = session.outputs().iter().map(|o| o.name().to_string()).collect();
            println!("{file} : entrées {inputs:?}, sorties {outputs:?}");
        }
        let tokenizer = tokenizers::Tokenizer::from_file(dir.join(TOKENIZER_FILE)).unwrap();
        for query in var("PHOTODEX_QUERIES").split(':') {
            let encoding = tokenizer.encode(query.to_lowercase(), true).unwrap();
            println!("{query} : {:?} {:?}", encoding.get_ids(), encoding.get_tokens());
        }
    }

    /// Essai manuel : ce que le lecteur d'images voit de chaque portrait.
    /// `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES="a.jpg@x,y,l,h" cargo test --release reads_portraits -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et des images"]
    fn reads_portraits() {
        use crate::adapters::imaging::LocalImages;
        use crate::domain::avatar;
        use crate::domain::ports::ImageFiles;
        let var = |name: &str| std::env::var(name).unwrap();
        let models = PathBuf::from(var("PHOTODEX_MODELS"));
        let (images, texts) = (SiglipImages::new(&models), SiglipText::new(&models));
        for sample in var("PHOTODEX_SAMPLES").split_whitespace() {
            let (path, face) = sample.split_once('@').unwrap();
            let f: Vec<f32> = face.split(',').map(|v| v.parse().unwrap()).collect();
            let picture = LocalImages.load(Path::new(path), 2560).unwrap();
            let portrait = avatar::portrait(&picture, Some([f[0], f[1], f[2], f[3]]));
            let started = std::time::Instant::now();
            let seen = images.encode_image(&portrait).unwrap();
            let looks = avatar::looks(|phrase| {
                seen.iter().zip(&texts.encode(phrase).unwrap()).map(|(a, b)| a * b).sum()
            });
            println!("{} : {} ({:?})", path.rsplit('/').next().unwrap(), looks.described(looks.kind, false), started.elapsed());
        }
    }
}
