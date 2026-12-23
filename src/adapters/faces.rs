//! Détection (YuNet) et empreinte (SFace) des visages, via ONNX Runtime, en local.

use super::imaging::{decode_turned, fit_within, working_of};
use super::onnx::{Threads, open_session};
use crate::domain::faces::{overlap, same_spot};
use crate::domain::ports::{Analyzer, FaceReader};
use crate::domain::{Face, Finding, Media, MediaKind, Picture};
use anyhow::{Context as _, Result, anyhow};
use image::RgbImage;
use std::cell::RefCell;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};

const DETECTOR_FILE: &str = "face_detection_yunet_2023mar.onnx";
const RECOGNIZER_FILE: &str = "face_recognition_sface_2021dec.onnx";

/// Côté de l'entrée carrée de YuNet.
const DETECT_SIZE: u32 = 640;
const STRIDES: [u32; 3] = [8, 16, 32];
const MIN_SCORE: f32 = 0.8;
const MAX_OVERLAP: f32 = 0.3;
/// En dessous, le visage est trop petit pour une empreinte fiable (en pixels
/// de l'image de travail).
const MIN_FACE_WIDTH: f32 = 32.0;

/// Côté du portrait aligné attendu par SFace.
const CROP_SIZE: u32 = 112;
/// Part du cadre que le visage occupe dans un portrait à montrer : la tête
/// entière y tient, avec un peu d'épaules.
const SHOWN_FILL: f32 = 0.5;
/// Position des yeux, du nez et des coins de la bouche dans le portrait aligné.
const REFERENCE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

#[derive(Clone)]
pub struct FaceAnalyzer {
    models_dir: PathBuf,
}

struct Sessions {
    detector: Session,
    recognizer: Session,
}

thread_local! {
    /// Chaque fil de travail a sa copie des deux modèles (40 Mo) : aucune
    /// attente entre fils pendant l'indexation.
    static SESSIONS: RefCell<Option<Sessions>> = const { RefCell::new(None) };
}

struct Detection {
    /// `[x, y, largeur, hauteur]` en pixels de l'image d'origine.
    rect: [f32; 4],
    landmarks: [[f32; 2]; 5],
    score: f32,
}

impl FaceAnalyzer {
    /// Les modèles de `models_dir` sont chargés au premier visage : ils
    /// peuvent arriver après le lancement.
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf() }
    }

    fn open_sessions(&self) -> Result<Sessions> {
        let open = |file: &str| open_session(&self.models_dir.join(file), Threads::One);
        Ok(Sessions { detector: open(DETECTOR_FILE)?, recognizer: open(RECOGNIZER_FILE)? })
    }

    /// Exécute `run` avec les modèles du fil courant, chargés au premier appel.
    fn with_sessions<R>(&self, run: impl FnOnce(&mut Sessions) -> Result<R>) -> Result<R> {
        SESSIONS.with_borrow_mut(|sessions| {
            if sessions.is_none() {
                *sessions = Some(self.open_sessions()?);
            }
            run(sessions.as_mut().expect("initialisé ci-dessus"))
        })
    }

    fn detect(session: &mut Session, image: &RgbImage) -> Result<Vec<Detection>> {
        let found = Self::detect_in(session, image, [0, 0, image.width(), image.height()])?;
        Ok(suppress_overlaps(found))
    }

    /// Visages de la zone `[x, y, largeur, hauteur]`, en coordonnées de l'image.
    /// Un visage coupé par le bord de la zone est écarté.
    fn detect_in(session: &mut Session, image: &RgbImage, zone: [u32; 4]) -> Result<Vec<Detection>> {
        let [zx, zy, zw, zh] = zone;
        // La zone est réduite pour tenir dans le carré, calée en haut à gauche.
        let (w, h) = fit_within(zw, zh, DETECT_SIZE);
        let view = image::imageops::crop_imm(image, zx, zy, zw, zh);
        let small = image::imageops::thumbnail(&*view, w, h);
        let scale = small.width() as f32 / zw as f32;
        let plane = (DETECT_SIZE * DETECT_SIZE) as usize;
        let mut input = vec![0f32; 3 * plane];
        for (x, y, pixel) in small.enumerate_pixels() {
            let i = (y * DETECT_SIZE + x) as usize;
            // YuNet attend du BGR, valeurs 0-255.
            input[i] = pixel[2] as f32;
            input[plane + i] = pixel[1] as f32;
            input[2 * plane + i] = pixel[0] as f32;
        }

        let name = session.inputs()[0].name().to_string();
        let shape = [1usize, 3, DETECT_SIZE as usize, DETECT_SIZE as usize];
        let tensor = Tensor::from_array((shape, input)).map_err(|e| anyhow!("{e}"))?;
        let outputs = session.run(ort::inputs![name => tensor]).map_err(|e| anyhow!("{e}"))?;
        let read = |name: String| -> Result<&[f32]> {
            let (_, data) =
                outputs[name.as_str()].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
            Ok(data)
        };

        let (left, top) = (zx as f32, zy as f32);
        let (right, bottom) = ((zx + zw) as f32, (zy + zh) as f32);
        let (width, height) = (image.width() as f32, image.height() as f32);
        let mut found = Vec::new();
        for stride in STRIDES {
            let (cls, obj) = (read(format!("cls_{stride}"))?, read(format!("obj_{stride}"))?);
            let (bbox, kps) = (read(format!("bbox_{stride}"))?, read(format!("kps_{stride}"))?);
            let cols = (DETECT_SIZE / stride) as usize;
            let s = stride as f32;
            for i in 0..cols * cols {
                let score = (cls[i].clamp(0.0, 1.0) * obj[i].clamp(0.0, 1.0)).sqrt();
                if score < MIN_SCORE {
                    continue;
                }
                let (col, row) = ((i % cols) as f32, (i / cols) as f32);
                let w = bbox[i * 4 + 2].exp() * s / scale;
                let h = bbox[i * 4 + 3].exp() * s / scale;
                if w < MIN_FACE_WIDTH {
                    continue;
                }
                let x = left + (col + bbox[i * 4]) * s / scale - w / 2.0;
                let y = top + (row + bbox[i * 4 + 1]) * s / scale - h / 2.0;
                let cut = (x < left && left > 0.0)
                    || (y < top && top > 0.0)
                    || (x + w > right && right < width)
                    || (y + h > bottom && bottom < height);
                if cut {
                    continue;
                }
                let landmarks = std::array::from_fn(|n| {
                    [
                        left + (kps[i * 10 + 2 * n] + col) * s / scale,
                        top + (kps[i * 10 + 2 * n + 1] + row) * s / scale,
                    ]
                });
                found.push(Detection { rect: [x, y, w, h], landmarks, score });
            }
        }
        Ok(found)
    }

    fn embed(session: &mut Session, crop: &RgbImage) -> Result<Vec<f32>> {
        let plane = (CROP_SIZE * CROP_SIZE) as usize;
        let mut input = vec![0f32; 3 * plane];
        for (x, y, pixel) in crop.enumerate_pixels() {
            let i = (y * CROP_SIZE + x) as usize;
            // SFace attend du RGB, valeurs 0-255.
            for c in 0..3 {
                input[c * plane + i] = pixel[c] as f32;
            }
        }
        let name = session.inputs()[0].name().to_string();
        let shape = [1usize, 3, CROP_SIZE as usize, CROP_SIZE as usize];
        let tensor = Tensor::from_array((shape, input)).map_err(|e| anyhow!("{e}"))?;
        let outputs = session.run(ort::inputs![name => tensor]).map_err(|e| anyhow!("{e}"))?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        let norm = data.iter().map(|v| v * v).sum::<f32>().sqrt().max(f32::EPSILON);
        Ok(data.iter().map(|v| v / norm).collect())
    }

    fn faces(&self, image: &RgbImage) -> Result<Vec<Face>> {
        self.with_sessions(|sessions| {
            Self::detect(&mut sessions.detector, image)?
                .iter()
                .map(|detection| Self::describe(&mut sessions.recognizer, image, detection))
                .collect()
        })
    }

    /// Portrait redressé et empreinte d'un visage détecté.
    fn describe(recognizer: &mut Session, image: &RgbImage, detection: &Detection) -> Result<Face> {
        let (width, height) = (image.width() as f32, image.height() as f32);
        let crop = align(image, &detection.landmarks, CROP_SIZE, 1.0);
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&crop)?;
        let [x, y, w, h] = detection.rect;
        Ok(Face {
            bounds: [x / width, y / height, w / width, h / height],
            embedding: Self::embed(recognizer, &crop)?,
            crop: jpeg,
        })
    }

    /// Le visage du cadre `bounds` (en fractions de l'image), avec ses repères.
    fn locate(detector: &mut Session, image: &RgbImage, bounds: [f32; 4]) -> Result<Detection> {
        let (width, height) = (image.width() as f32, image.height() as f32);
        let drawn = [bounds[0] * width, bounds[1] * height, bounds[2] * width, bounds[3] * height];
        let [x, y, w, h] = drawn;
        // On cherche d'abord le visage autour du cadre tracé, pour le redresser
        // d'après ses yeux, son nez et sa bouche.
        let zone_w = ((w * 2.0) as u32).clamp(1, image.width());
        let zone_h = ((h * 2.0) as u32).clamp(1, image.height());
        let zone = [
            ((x - w / 2.0).max(0.0) as u32).min(image.width() - zone_w),
            ((y - h / 2.0).max(0.0) as u32).min(image.height() - zone_h),
            zone_w,
            zone_h,
        ];
        let detected = Self::detect_in(detector, image, zone)?
            .into_iter()
            .filter(|found| overlap(&found.rect, &drawn) > 0.2)
            .max_by(|a, b| overlap(&a.rect, &drawn).total_cmp(&overlap(&b.rect, &drawn)));
        // À défaut (profil, visage flou ou masqué), on se fie au cadre tracé.
        Ok(detected.unwrap_or_else(|| Detection {
            rect: drawn,
            landmarks: REFERENCE.map(|[rx, ry]| {
                [x + rx / CROP_SIZE as f32 * w, y + ry / CROP_SIZE as f32 * h]
            }),
            score: 0.0,
        }))
    }
}

impl FaceReader for FaceAnalyzer {
    fn face_in(&self, path: &Path, turns: u8, bounds: [f32; 4]) -> Result<Face> {
        // Pleine définition : le visage désigné est souvent petit.
        let image = decode_turned(path, turns).context("image illisible")?.into_rgb8();
        self.with_sessions(|sessions| {
            let detection = Self::locate(&mut sessions.detector, &image, bounds)?;
            Self::describe(&mut sessions.recognizer, &image, &detection)
        })
    }

    fn portrait_in(&self, path: &Path, turns: u8, bounds: [f32; 4], side: u32) -> Result<Picture> {
        let image = decode_turned(path, turns).context("image illisible")?.into_rgb8();
        let detection = self.with_sessions(|sessions| Self::locate(&mut sessions.detector, &image, bounds))?;
        let portrait = align(&image, &detection.landmarks, side, SHOWN_FILL);
        let rgba = image::DynamicImage::ImageRgb8(portrait).into_rgba8();
        Ok(Picture { width: side, height: side, rgba: rgba.into_raw() })
    }
}

impl Analyzer for FaceAnalyzer {
    fn name(&self) -> &'static str {
        "faces"
    }

    fn version(&self) -> u32 {
        // 2 : détection sur l'image de travail réduite, visages minuscules écartés.
        // 3 : seconde passe par zones, pour les petits visages.
        // 4 : passe par zones retirée (trop de visages flous qui se mélangent) ;
        //     un visage manqué s'entoure à la main dans la visionneuse.
        4
    }

    fn heavy(&self) -> bool {
        true
    }

    fn ready(&self) -> bool {
        [DETECTOR_FILE, RECOGNIZER_FILE].iter().all(|file| self.models_dir.join(file).is_file())
    }

    fn analyze(&self, media: &Media) -> Vec<Finding> {
        if media.kind != MediaKind::Image {
            return Vec::new();
        }
        let Some(working) = working_of(media) else { return Vec::new() };
        match self.faces(&working.image) {
            Ok(faces) => vec![Finding::Faces(faces)],
            Err(err) => {
                eprintln!("visages, {} : {err:#}", media.path.display());
                vec![Finding::Failed]
            }
        }
    }
}

/// Ne garde, parmi les détections qui se recouvrent, que la plus sûre.
fn suppress_overlaps(mut found: Vec<Detection>) -> Vec<Detection> {
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for candidate in found {
        if kept.iter().all(|k| !same_spot(&k.rect, &candidate.rect, MAX_OVERLAP)) {
            kept.push(candidate);
        }
    }
    kept
}

/// Similitude (rotation, échelle, translation) `q = a·p + t` qui amène au mieux
/// les points `from` sur `to`, les points étant vus comme des nombres complexes.
fn fit_similarity(from: &[[f32; 2]; 5], to: &[[f32; 2]; 5]) -> ([f32; 2], [f32; 2]) {
    let mean = |pts: &[[f32; 2]; 5]| {
        let sum = pts.iter().fold([0.0, 0.0], |acc, p| [acc[0] + p[0], acc[1] + p[1]]);
        [sum[0] / 5.0, sum[1] / 5.0]
    };
    let (mf, mt) = (mean(from), mean(to));
    let (mut re, mut im, mut den) = (0.0, 0.0, 0.0);
    for (p, q) in from.iter().zip(to) {
        let (px, py) = (p[0] - mf[0], p[1] - mf[1]);
        let (qx, qy) = (q[0] - mt[0], q[1] - mt[1]);
        re += px * qx + py * qy;
        im += px * qy - py * qx;
        den += px * px + py * py;
    }
    let a = [re / den, im / den];
    let t = [mt[0] - (a[0] * mf[0] - a[1] * mf[1]), mt[1] - (a[0] * mf[1] + a[1] * mf[0])];
    (a, t)
}

/// Portrait redressé de `side` points de côté : yeux, nez et bouche tombent
/// sur [`REFERENCE`], resserrée autour du centre du cadre par `fill`.
fn align(image: &RgbImage, landmarks: &[[f32; 2]; 5], side: u32, fill: f32) -> RgbImage {
    let (centre, scale) = (CROP_SIZE as f32 / 2.0, side as f32 / CROP_SIZE as f32);
    let place = |at: f32| ((at - centre) * fill + centre) * scale;
    let (a, t) = fit_similarity(landmarks, &REFERENCE.map(|[x, y]| [place(x), place(y)]));
    let norm = a[0] * a[0] + a[1] * a[1];
    RgbImage::from_fn(side, side, |x, y| {
        // Transformation inverse : où ce pixel du portrait se trouve dans l'image.
        let (dx, dy) = (x as f32 - t[0], y as f32 - t[1]);
        let sx = (dx * a[0] + dy * a[1]) / norm;
        let sy = (dy * a[0] - dx * a[1]) / norm;
        sample(image, sx, sy)
    })
}

/// Interpolation bilinéaire ; noir hors de l'image.
fn sample(image: &RgbImage, x: f32, y: f32) -> image::Rgb<u8> {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let pixel = |dx: i64, dy: i64| -> [f32; 3] {
        let (px, py) = (x0 as i64 + dx, y0 as i64 + dy);
        if px < 0 || py < 0 || px >= image.width() as i64 || py >= image.height() as i64 {
            return [0.0; 3];
        }
        image.get_pixel(px as u32, py as u32).0.map(f32::from)
    };
    let (p00, p10, p01, p11) = (pixel(0, 0), pixel(1, 0), pixel(0, 1), pixel(1, 1));
    image::Rgb(std::array::from_fn(|c| {
        let top = p00[c] * (1.0 - fx) + p10[c] * fx;
        let bottom = p01[c] * (1.0 - fx) + p11[c] * fx;
        (top * (1.0 - fy) + bottom * fy).round() as u8
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_recovers_a_known_transform() {
        // Rotation de 90°, échelle 2, translation (10, 20).
        let from = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0], [2.0, 3.0]];
        let to = from.map(|[x, y]| [-2.0 * y + 10.0, 2.0 * x + 20.0]);
        let (a, t) = fit_similarity(&from, &to);
        for (got, want) in [a[0], a[1], t[0], t[1]].iter().zip([0.0, 2.0, 10.0, 20.0]) {
            assert!((got - want).abs() < 1e-4, "{got} != {want}");
        }
    }
}

#[cfg(test)]
mod smoke {
    use super::*;

    /// Essai manuel sur de vraies photos :
    /// `PHOTODEX_MODELS=… PHOTODEX_SAMPLES="a.jpg:b.jpg" PHOTODEX_OUT=… cargo test --release smoke -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et des photos"]
    fn detects_faces_in_sample_photos() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} manquant"));
        let analyzer = FaceAnalyzer::new(Path::new(&var("PHOTODEX_MODELS")));
        let out = std::path::PathBuf::from(var("PHOTODEX_OUT"));
        for (n, sample) in var("PHOTODEX_SAMPLES").split(':').enumerate() {
            let image = crate::adapters::imaging::working(Path::new(sample)).expect("image illisible");
            let started = std::time::Instant::now();
            let faces = analyzer.faces(&image.image).unwrap();
            println!("{sample} : {} visage(s) en {:?}", faces.len(), started.elapsed());
            for (i, face) in faces.iter().enumerate() {
                println!("  cadre {:?}", face.bounds);
                std::fs::write(out.join(format!("face_{n}_{i}.jpg")), &face.crop).unwrap();
            }
        }
    }

    /// Essai manuel du visage entouré à la main :
    /// `PHOTODEX_MODELS=… PHOTODEX_SAMPLES=a.jpg PHOTODEX_BOX="x,y,l,h" PHOTODEX_OUT=… cargo test --release reads_a_drawn_face -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite les modèles et une photo"]
    fn reads_a_drawn_face() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} manquant"));
        let analyzer = FaceAnalyzer::new(Path::new(&var("PHOTODEX_MODELS")));
        let bounds: Vec<f32> = var("PHOTODEX_BOX").split(',').map(|v| v.parse().unwrap()).collect();
        let face = analyzer
            .face_in(Path::new(&var("PHOTODEX_SAMPLES")), 0, bounds.clone().try_into().unwrap())
            .unwrap();
        println!("tracé {bounds:?} -> retenu {:?}", face.bounds);
        std::fs::write(Path::new(&var("PHOTODEX_OUT")).join("drawn.jpg"), &face.crop).unwrap();
    }
}
