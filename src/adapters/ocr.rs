//! Lecture du texte visible dans une photo (panneaux, étiquettes, documents)
//! par PP-OCRv5 (ONNX, local) : un modèle repère les lignes de texte, un
//! second les lit.

use super::imaging::working_of;
use super::onnx::{Threads, open_session};
use crate::domain::ports::Analyzer;
use crate::domain::{Finding, Media, MediaKind};
use anyhow::{Context as _, Result, anyhow, ensure};
use image::RgbImage;
use image::imageops::FilterType;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Grand côté de l'image où l'on cherche les lignes de texte, et pas du modèle.
const DETECT_SIDE: u32 = 960;
const DETECT_STEP: u32 = 32;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
/// Un point appartient à du texte au-delà de ce score ; une zone est gardée
/// si son score moyen dépasse `ZONE`.
const INK: f32 = 0.3;
const ZONE: f32 = 0.6;
/// Le modèle rend des zones rétrécies : on les regonfle de cette part de leur hauteur.
const GROW: f32 = 0.75;
/// Hauteur des lignes données au lecteur, fixée par son export, et largeur maximale.
const LINE_HEIGHT: u32 = 48;
const LINE_WIDTH: u32 = 1600;
/// Lignes lues par photo, au plus, et assurance minimale d'une lecture.
const LINES: usize = 40;
const SURE: f32 = 0.75;

pub struct TextReader {
    dir: PathBuf,
    loaded: Mutex<Option<Loaded>>,
}

struct Loaded {
    detector: Session,
    reader: Session,
    /// Caractères que le lecteur connaît, dans l'ordre de ses sorties.
    characters: Vec<String>,
}

/// Zone de texte `(gauche, haut, largeur, hauteur)`, en points de l'image.
type Zone = (u32, u32, u32, u32);

impl TextReader {
    pub fn new(models_dir: &Path) -> Self {
        Self { dir: models_dir.join("ocr"), loaded: Mutex::new(None) }
    }

    fn files(&self) -> [PathBuf; 3] {
        ["det.onnx", "rec_latin.onnx", "rec_latin.yml"].map(|file| self.dir.join(file))
    }

    /// Le texte de l'image, une ligne par zone, de haut en bas.
    pub fn read(&self, image: &RgbImage) -> Result<String> {
        let mut loaded = self.loaded.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if loaded.is_none() {
            let [detector, reader, dictionary] = self.files();
            let dictionary = std::fs::read_to_string(&dictionary).context("dictionnaire du lecteur de texte")?;
            *loaded = Some(Loaded {
                detector: open_session(&detector, Threads::All)?,
                reader: open_session(&reader, Threads::All)?,
                characters: characters(&dictionary),
            });
        }
        let loaded = loaded.as_mut().expect("chargé ci-dessus");
        let mut lines = Vec::new();
        for zone in zones(&mut loaded.detector, image)?.into_iter().take(LINES) {
            if let Some(line) = line(&mut loaded.reader, &loaded.characters, image, zone)? {
                lines.push(line);
            }
        }
        Ok(lines.join("\n"))
    }
}

/// Caractères listés sous `character_dict:` dans le fichier du modèle. Le
/// lecteur ajoute un « vide » en tête et l'espace en queue.
fn characters(dictionary: &str) -> Vec<String> {
    let listed = dictionary.lines().skip_while(|line| !line.trim_end().ends_with("character_dict:")).skip(1);
    let unquoted = |entry: &str| match entry.as_bytes() {
        [b'\'', .., b'\''] => entry[1..entry.len() - 1].replace("''", "'"),
        [b'"', .., b'"'] => entry[1..entry.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\"),
        _ => entry.to_string(),
    };
    let entries = listed.map_while(|line| line.strip_prefix("  - ")).map(|entry| unquoted(entry.trim_end()));
    std::iter::once(String::new()).chain(entries).chain(std::iter::once(" ".to_string())).collect()
}

/// Les zones de texte de l'image, de haut en bas puis de gauche à droite.
fn zones(detector: &mut Session, image: &RgbImage) -> Result<Vec<Zone>> {
    let scale = (DETECT_SIDE as f32 / image.width().max(image.height()) as f32).min(1.0);
    let round = |length: u32| (((length as f32 * scale) as u32).max(DETECT_STEP) / DETECT_STEP * DETECT_STEP) as usize;
    let (w, h) = (round(image.width()), round(image.height()));
    let small = image::imageops::resize(image, w as u32, h as u32, FilterType::Triangle);
    let plane = w * h;
    let mut input = vec![0f32; 3 * plane];
    for (i, pixel) in small.pixels().enumerate() {
        // Le modèle attend les couleurs dans l'ordre bleu, vert, rouge.
        for c in 0..3 {
            input[c * plane + i] = (pixel[2 - c] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    let tensor = Tensor::from_array(([1, 3, h, w], input)).map_err(|e| anyhow!("{e}"))?;
    let outputs = detector.run(ort::inputs!["x" => tensor]).map_err(|e| anyhow!("{e}"))?;
    let (_, scores) = outputs[0].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
    ensure!(scores.len() == plane, "sortie inattendue du repérage de texte");

    // Chaque tache de points « encre » qui se touchent est une zone.
    let mut seen = vec![false; plane];
    let mut found = Vec::new();
    for start in 0..plane {
        if seen[start] || scores[start] < INK {
            continue;
        }
        let (mut left, mut right, mut top, mut bottom) = (w, 0, h, 0);
        let (mut sum, mut count, mut stack) = (0f32, 0usize, vec![start]);
        seen[start] = true;
        while let Some(at) = stack.pop() {
            let (x, y) = (at % w, at / w);
            (left, right, top, bottom) = (left.min(x), right.max(x), top.min(y), bottom.max(y));
            sum += scores[at];
            count += 1;
            let around = [(x > 0).then(|| at - 1), (x + 1 < w).then(|| at + 1), (y > 0).then(|| at - w), (y + 1 < h).then(|| at + w)];
            for next in around.into_iter().flatten() {
                if !seen[next] && scores[next] >= INK {
                    seen[next] = true;
                    stack.push(next);
                }
            }
        }
        let (width, height) = ((right - left + 1) as f32, (bottom - top + 1) as f32);
        // Trop petite, trop incertaine, ou debout (texte vertical, que le lecteur ne sait pas lire).
        if height < 4.0 || width < 8.0 || sum / (count as f32) < ZONE || height > width * 1.5 {
            continue;
        }
        let grow = height * GROW;
        let (sx, sy) = (image.width() as f32 / w as f32, image.height() as f32 / h as f32);
        let x0 = ((left as f32 - grow) * sx).max(0.0) as u32;
        let y0 = ((top as f32 - grow) * sy).max(0.0) as u32;
        let x1 = (((right as f32 + 1.0 + grow) * sx) as u32).min(image.width());
        let y1 = (((bottom as f32 + 1.0 + grow) * sy) as u32).min(image.height());
        found.push((x0, y0, x1 - x0, y1 - y0));
    }
    // Deux zones sont sur la même ligne si elles se chevauchent en hauteur.
    found.sort_by_key(|&(x, y, _, height): &Zone| ((y + height / 2) / height.max(1), x));
    found.sort_by_key(|&(_, y, _, height): &Zone| y + height / 2);
    Ok(found)
}

/// Le texte de la zone, ou `None` si le lecteur n'en est pas assez sûr.
fn line(reader: &mut Session, characters: &[String], image: &RgbImage, (x, y, width, height): Zone) -> Result<Option<String>> {
    if width == 0 || height == 0 {
        return Ok(None);
    }
    let crop = image::imageops::crop_imm(image, x, y, width, height).to_image();
    let w = ((LINE_HEIGHT * width) as f32 / height as f32).round().clamp(16.0, LINE_WIDTH as f32) as usize;
    let h = LINE_HEIGHT as usize;
    let small = image::imageops::resize(&crop, w as u32, LINE_HEIGHT, FilterType::Triangle);
    let plane = w * h;
    let mut input = vec![0f32; 3 * plane];
    for (i, pixel) in small.pixels().enumerate() {
        for c in 0..3 {
            input[c * plane + i] = (pixel[2 - c] as f32 / 255.0 - 0.5) / 0.5;
        }
    }
    let tensor = Tensor::from_array(([1, 3, h, w], input)).map_err(|e| anyhow!("{e}"))?;
    let outputs = reader.run(ort::inputs!["x" => tensor]).map_err(|e| anyhow!("{e}"))?;
    let (shape, scores) = outputs[0].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
    let classes = *shape.last().context("sortie du lecteur de texte")? as usize;
    ensure!(classes == characters.len(), "le dictionnaire ne correspond pas au lecteur de texte");

    // À chaque pas le lecteur vote pour un caractère ; les répétitions et les
    // « vides » entre deux caractères tombent.
    let (mut text, mut sure, mut kept, mut previous) = (String::new(), 0f32, 0usize, 0usize);
    for step in scores.chunks_exact(classes) {
        let (best, score) = step.iter().enumerate().fold((0, f32::MIN), |best, (i, v)| if *v > best.1 { (i, *v) } else { best });
        if best != 0 && best != previous {
            text.push_str(&characters[best]);
            sure += score;
            kept += 1;
        }
        previous = best;
    }
    let text = text.trim().to_string();
    let readable = text.chars().filter(|c| c.is_alphanumeric()).count() >= 2;
    Ok((readable && sure / kept.max(1) as f32 >= SURE).then_some(text))
}

impl Analyzer for TextReader {
    fn name(&self) -> &'static str {
        "text"
    }

    fn version(&self) -> u32 {
        1
    }

    fn heavy(&self) -> bool {
        true
    }

    fn ready(&self) -> bool {
        self.files().iter().all(|file| file.is_file())
    }

    fn analyze(&self, media: &Media) -> Vec<Finding> {
        if media.kind != MediaKind::Image {
            return Vec::new();
        }
        let Some(working) = working_of(media) else { return Vec::new() };
        match self.read(&working.image) {
            Ok(text) => vec![Finding::Text(text)],
            Err(err) => {
                eprintln!("lecture du texte de {} : {err:#}", media.path.display());
                vec![Finding::Failed]
            }
        }
    }
}

#[cfg(test)]
mod smoke {
    use super::*;

    #[test]
    fn the_dictionary_lists_the_characters_between_a_blank_and_a_space() {
        let listed = characters("PostProcess:\n  name: CTCLabelDecode\n  character_dict:\n  - '0'\n  - A\n  - ''''\n  - \"\\\"\"\n  - é\nAutre: 1\n");
        assert_eq!(listed, ["", "0", "A", "'", "\"", "é", " "]);
    }

    /// Essai manuel : `PHOTODEX_MODELS=dossier PHOTODEX_SAMPLES="a.jpg b.jpg" cargo test --release reads_text -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et des images"]
    fn reads_text() {
        let reader = TextReader::new(Path::new(&std::env::var("PHOTODEX_MODELS").unwrap()));
        for sample in std::env::var("PHOTODEX_SAMPLES").unwrap().split_whitespace() {
            let image = crate::adapters::imaging::working(Path::new(sample)).unwrap();
            let started = std::time::Instant::now();
            let text = reader.read(&image.image).unwrap();
            println!("== {sample} ({:?})\n{text}", started.elapsed());
        }
    }
}
