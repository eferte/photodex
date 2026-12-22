//! Décodage des fichiers image, pour les analyseurs et pour l'affichage.

use crate::domain::{Media, Picture};
use crate::domain::ports::ImageFiles;
use anyhow::{Context, Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Grand côté minimal de l'image de travail des analyseurs. Assez pour des
/// visages nets, bien moins coûteux à décoder que la pleine définition.
const WORK_SIDE: u16 = 2000;

/// Image réduite sur laquelle travaillent les analyseurs.
pub struct Working {
    pub image: RgbImage,
    /// Dimensions du fichier d'origine, une fois redressé.
    pub original: (u32, u32),
}

thread_local! {
    /// Dernière image de travail décodée par ce fil. Les analyseurs d'un même
    /// média s'enchaînent sur le même fil : le fichier n'est lu qu'une fois.
    static LAST: RefCell<Option<(Key, Rc<Working>)>> = const { RefCell::new(None) };
}

/// Image de travail de `path`, redressée. `None` si le fichier est illisible.
#[cfg(test)]
pub fn working(path: &Path) -> Option<Rc<Working>> {
    working_turned(path, 0)
}

/// Image de travail de `media`, redressée puis pivotée comme l'utilisateur l'a demandé.
pub fn working_of(media: &Media) -> Option<Rc<Working>> {
    working_turned(&media.path, media.turns)
}

/// Rotations écrites dans des fichiers depuis le lancement : une image gardée
/// en mémoire avant l'une d'elles est relue.
static TURNS_WRITTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

type Key = (PathBuf, u64, u8);

fn working_turned(path: &Path, turns: u8) -> Option<Rc<Working>> {
    let key: Key = (path.to_path_buf(), TURNS_WRITTEN.load(std::sync::atomic::Ordering::Relaxed), turns);
    let cached = LAST.with_borrow(|last| match last {
        Some((cached, working)) if *cached == key => Some(working.clone()),
        _ => None,
    });
    if cached.is_some() {
        return cached;
    }
    // Le cache n'est pas emprunté pendant le décodage : celui-ci peut céder la
    // main à une autre tâche du même fil, qui viendrait le consulter.
    let upright = decode_reduced(path).or_else(|| {
        let image = decode(path)?;
        Some(Working { original: (image.width(), image.height()), image: image.into_rgb8() })
    })?;
    let working = Rc::new(turn(upright, turns));
    LAST.set(Some((key, working.clone())));
    Some(working)
}

fn turn(working: Working, turns: u8) -> Working {
    let Working { image, original: (width, height) } = working;
    match turns % 4 {
        1 => Working { image: image::imageops::rotate90(&image), original: (height, width) },
        2 => Working { image: image::imageops::rotate180(&image), original: (width, height) },
        3 => Working { image: image::imageops::rotate270(&image), original: (height, width) },
        _ => Working { image, original: (width, height) },
    }
}

/// Comme [`decode`], puis pivotée de `turns` quarts de tour horaires.
pub fn decode_turned(path: &Path, turns: u8) -> Option<DynamicImage> {
    let image = decode(path)?;
    Some(match turns % 4 {
        1 => image.rotate90(),
        2 => image.rotate180(),
        3 => image.rotate270(),
        _ => image,
    })
}

/// Nombre de points au-delà duquel une image n'est pas décodée : le double
/// des plus gros capteurs courants (100 millions de points).
const MAX_POINTS: u64 = 200_000_000;

/// Décodage JPEG directement en réduit (1/2, 1/4 ou 1/8), sans passer par la
/// pleine définition. Un RAW passe par son aperçu JPEG. `None` pour les autres formats.
fn decode_reduced(path: &Path) -> Option<Working> {
    if super::raw::is_raw(path) {
        let preview = super::raw::preview(path)?;
        return reduce_jpeg(preview.jpeg.as_slice(), raw_orientation(&preview));
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext != "jpg" && ext != "jpeg" {
        return None;
    }
    reduce_jpeg(std::io::BufReader::new(std::fs::File::open(path).ok()?), None)
}

fn raw_orientation(preview: &super::raw::Preview) -> Option<image::metadata::Orientation> {
    image::metadata::Orientation::from_exif(u8::try_from(preview.orientation?).ok()?)
}

/// `orientation` prime sur celle de l'EXIF du JPEG.
fn reduce_jpeg(jpeg: impl std::io::Read, orientation: Option<image::metadata::Orientation>) -> Option<Working> {
    let mut decoder = jpeg_decoder::Decoder::new(jpeg);
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    if info.width as u64 * info.height as u64 > MAX_POINTS {
        return None;
    }
    let (width, height) = decoder.scale(WORK_SIDE, WORK_SIDE).ok()?;
    let pixels = decoder.decode().ok()?;
    let (width, height) = (width as u32, height as u32);
    let image = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => RgbImage::from_raw(width, height, pixels)?,
        jpeg_decoder::PixelFormat::L8 => {
            DynamicImage::ImageLuma8(image::GrayImage::from_raw(width, height, pixels)?).into_rgb8()
        }
        _ => return None,
    };
    let mut image = DynamicImage::ImageRgb8(image);
    if let Some(orientation) = orientation.or_else(|| decoder.exif_data().and_then(exif_orientation)) {
        image.apply_orientation(orientation);
    }
    // Une rotation d'un quart de tour échange largeur et hauteur.
    let turned = (image.width() > image.height()) != (width > height);
    let (w, h) = (info.width as u32, info.height as u32);
    Some(Working { original: if turned { (h, w) } else { (w, h) }, image: image.into_rgb8() })
}

fn exif_orientation(exif_data: &[u8]) -> Option<image::metadata::Orientation> {
    let exif = exif::Reader::new().read_raw(exif_data.to_vec()).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    image::metadata::Orientation::from_exif(field.value.get_uint(0)? as u8)
}

/// Dimensions de `(width, height)` réduites pour tenir dans un carré de `max`.
pub fn fit_within(width: u32, height: u32, max: u32) -> (u32, u32) {
    let scale = (max as f32 / width.max(height) as f32).min(1.0);
    (((width as f32 * scale).round() as u32).max(1), ((height as f32 * scale).round() as u32).max(1))
}

/// Décode l'image en pleine définition, en appliquant l'orientation EXIF. `None` si le format n'est
/// pas pris en charge (HEIC par exemple) ou si le fichier est corrompu.
pub fn decode(path: &Path) -> Option<DynamicImage> {
    if super::raw::is_raw(path) {
        let preview = super::raw::preview(path)?;
        let orientation = raw_orientation(&preview);
        let decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(preview.jpeg)).ok()?;
        return full(decoder, orientation);
    }
    let decoder = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    full(decoder, None)
}

/// `orientation` prime sur celle que porte le fichier.
fn full(mut decoder: impl ImageDecoder, orientation: Option<image::metadata::Orientation>) -> Option<DynamicImage> {
    // Un fichier qui annonce une image démesurée ferait réserver des
    // gigaoctets avant même d'être lu.
    let (width, height) = decoder.dimensions();
    if width as u64 * height as u64 > MAX_POINTS {
        return None;
    }
    let orientation = match orientation {
        Some(orientation) => orientation,
        None => decoder.orientation().ok()?,
    };
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    Some(img)
}

/// Fichiers image du disque local.
pub struct LocalImages;

impl ImageFiles for LocalImages {
    fn load(&self, path: &Path, max_side: u32) -> Result<Picture> {
        let image = decode(path)
            .with_context(|| format!("image illisible : {}", path.display()))?;
        let image = if image.width().max(image.height()) > max_side {
            image.thumbnail(max_side, max_side)
        } else {
            image
        };
        let rgba = image.into_rgba8();
        Ok(Picture { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
    }

    fn turn(&self, path: &Path, quarter_turns: u8) -> Result<bool> {
        let written = super::orientation::turn(path, quarter_turns);
        TURNS_WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        written
    }

    fn details(&self, path: &Path) -> Vec<(String, String)> {
        super::exif::read_details(path)
    }

    fn save_png(&self, picture: &Picture, path: &Path) -> Result<()> {
        let rgba = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
            .context("dimensions incohérentes")?;
        let mut png = std::io::Cursor::new(Vec::new());
        rgba.write_to(&mut png, image::ImageFormat::Png)?;
        write_new(path, png.get_ref())
    }

    fn save_years(&self, title: &str, portraits: &[(Picture, String)], path: &Path) -> Result<()> {
        super::years_page::save(title, portraits, path)
    }

    fn save_calendar(&self, year: u16, photos: &[Option<Picture>], path: &Path) -> Result<()> {
        super::calendar_pdf::save(year, photos, path)
    }

    fn save_parallax(
        &self,
        picture: &Picture,
        depth: &crate::domain::parallax::DepthMap,
        title: &str,
        path: &Path,
    ) -> Result<()> {
        super::parallax_page::save(picture, depth, title, path)
    }

    fn decode(&self, bytes: &[u8]) -> Result<Picture> {
        let rgba = image::load_from_memory(bytes).context("image illisible")?.into_rgba8();
        Ok(Picture { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
    }

    fn save_jpeg(&self, picture: &Picture, path: &Path) -> Result<()> {
        write_new(path, &jpeg(picture, 92)?)
    }
}

/// `picture` encodée en JPEG, à la qualité `quality` sur 100.
pub(super) fn jpeg(picture: &Picture, quality: u8) -> Result<Vec<u8>> {
    let rgba = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone());
    ensure!(rgba.is_some(), "dimensions incohérentes");
    let rgb = DynamicImage::ImageRgba8(rgba.unwrap()).into_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality).encode_image(&rgb)?;
    Ok(bytes)
}

/// Écrit `bytes` dans un nouveau fichier : un fichier existant reste intact,
/// et une écriture interrompue (disque plein) ne laisse aucun fichier tronqué.
pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = std::fs::File::create_new(path).with_context(|| format!("création de {}", path.display()))?;
    let written = std::io::Write::write_all(&mut file, bytes);
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    Ok(written?)
}

#[cfg(test)]
mod smoke {
    use super::*;
    use crate::domain::edit::{Stroke, erase};
    use crate::domain::ports::ImageFiles;

    /// Essai manuel de la gomme : `PHOTODEX_SAMPLES=a.png PHOTODEX_OUT=dossier cargo test --release erases_a_scribble -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite une image"]
    fn erases_a_scribble() {
        let var = |name: &str| std::env::var(name).unwrap();
        let picture = LocalImages.load(Path::new(&var("PHOTODEX_SAMPLES")), 1200).unwrap();
        let points = vec![(0.235, 0.25), (0.175, 0.41), (0.335, 0.35), (0.24, 0.52), (0.26, 0.56)];
        let started = std::time::Instant::now();
        let erased = erase(&picture, &[Stroke { points, radius: 0.02 }]);
        println!("{}x{} gommé en {:?}", picture.width, picture.height, started.elapsed());
        let out = Path::new(&var("PHOTODEX_OUT")).join("gomme.jpg");
        let _ = std::fs::remove_file(&out);
        LocalImages.save_jpeg(&erased, &out).unwrap();
    }

    /// Essai manuel des filtres en pleine définition : durée de chacun, et un
    /// recadrage avant/après du centre.
    /// `PHOTODEX_SAMPLES=a.jpg PHOTODEX_OUT=dossier cargo test --release times_filters -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite une image"]
    fn times_filters_on_a_real_photo() {
        use crate::domain::edit::{Adjustments, apply};
        let var = |name: &str| std::env::var(name).unwrap();
        let picture = LocalImages.load(Path::new(&var("PHOTODEX_SAMPLES")), u32::MAX).unwrap();
        let filters = [
            ("poussieres", Adjustments { despeckle: true, ..Default::default() }),
            ("grain", Adjustments { denoise: true, ..Default::default() }),
            ("tons", Adjustments { auto_tones: true, shadows: 40, vignette: 40, ..Default::default() }),
        ];
        for (name, adjustments) in filters {
            let started = std::time::Instant::now();
            let out = apply(&picture, &adjustments);
            let changed = out.rgba.chunks_exact(4).zip(picture.rgba.chunks_exact(4)).filter(|(a, b)| a != b).count();
            println!(
                "{name} : {}x{} en {:?}, {:.2} % des pixels modifiés",
                picture.width,
                picture.height,
                started.elapsed(),
                changed as f32 * 100.0 / (out.rgba.len() / 4) as f32
            );
            let path = Path::new(&var("PHOTODEX_OUT")).join(format!("{name}.jpg"));
            let _ = std::fs::remove_file(&path);
            LocalImages.save_jpeg(&out, &path).unwrap();
        }
    }
}
