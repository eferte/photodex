use crate::domain::ports::Analyzer;
use crate::domain::{Finding, Media, MediaKind};
use std::path::Path;

/// Date de prise de vue EXIF ; remplace la date du fichier posée par le scan.
pub struct ExifDate;

impl Analyzer for ExifDate {
    fn name(&self) -> &'static str {
        "exif_date"
    }

    fn version(&self) -> u32 {
        1
    }

    fn analyze(&self, media: &Media) -> Vec<Finding> {
        if media.kind != MediaKind::Image {
            return Vec::new();
        }
        read_date(&media.path).map(Finding::TakenAt).into_iter().collect()
    }
}

fn read_date(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let exif = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)).ok()?;
    let field = exif.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)?;
    let date = field.display_value().to_string(); // 'YYYY-MM-DD HH:MM:SS'
    (date.len() == 19 && !date.starts_with("0000")).then_some(date)
}

/// Analyseur qui lit la position GPS enregistrée par l'appareil, s'il y en a une.
pub struct ExifPlace;

impl Analyzer for ExifPlace {
    fn name(&self) -> &'static str {
        "exif_place"
    }

    fn version(&self) -> u32 {
        1
    }

    fn analyze(&self, media: &Media) -> Vec<Finding> {
        if media.kind != MediaKind::Image {
            return Vec::new();
        }
        read_place(&media.path).map(|(latitude, longitude)| Finding::Place { latitude, longitude }).into_iter().collect()
    }
}

/// Latitude et longitude en degrés, positives au nord et à l'est.
fn read_place(path: &Path) -> Option<(f64, f64)> {
    let file = std::fs::File::open(path).ok()?;
    let exif = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)).ok()?;
    let degrees = |value: exif::Tag, side: exif::Tag, negative: &str| {
        let exif::Value::Rational(parts) = &exif.get_field(value, exif::In::PRIMARY)?.value else { return None };
        let [d, m, s] = [parts.first()?.to_f64(), parts.get(1)?.to_f64(), parts.get(2)?.to_f64()];
        let degrees = d + m / 60.0 + s / 3600.0;
        let side = exif.get_field(side, exif::In::PRIMARY)?.display_value().to_string();
        Some(if side.starts_with(negative) { -degrees } else { degrees })
    };
    let latitude = degrees(exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef, "S")?;
    let longitude = degrees(exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef, "W")?;
    // Certains appareils écrivent 0, 0 quand ils n'ont pas de position.
    (latitude.is_finite() && longitude.is_finite() && (latitude, longitude) != (0.0, 0.0)).then_some((latitude, longitude))
}

/// Noms français des informations les plus courantes ; les autres gardent
/// leur nom d'origine.
const LABELS: &[(&str, &str)] = &[
    ("DateTimeOriginal", "Prise de vue"),
    ("Make", "Marque de l'appareil"),
    ("Model", "Appareil"),
    ("LensModel", "Objectif"),
    ("FocalLength", "Focale"),
    ("FocalLengthIn35mmFilm", "Focale équivalente 35 mm"),
    ("FNumber", "Ouverture"),
    ("ExposureTime", "Temps de pose"),
    ("PhotographicSensitivity", "Sensibilité ISO"),
    ("ExposureBiasValue", "Correction d'exposition"),
    ("ExposureProgram", "Mode d'exposition"),
    ("MeteringMode", "Mesure de la lumière"),
    ("Flash", "Flash"),
    ("WhiteBalance", "Balance des blancs"),
    ("PixelXDimension", "Largeur"),
    ("PixelYDimension", "Hauteur"),
    ("Orientation", "Orientation"),
    ("Software", "Logiciel"),
    ("Artist", "Auteur"),
    ("Copyright", "Droits"),
    ("GPSLatitude", "Latitude"),
    ("GPSLongitude", "Longitude"),
    ("GPSAltitude", "Altitude"),
];
/// Au-delà, une valeur est un bloc de données sans intérêt à l'écran.
const LONGEST_VALUE: usize = 200;

/// Toutes les informations que le fichier porte sur la photo : celles aux
/// noms connus d'abord, dans l'ordre de `LABELS`, puis les autres.
pub fn read_details(path: &Path) -> Vec<(String, String)> {
    let Ok(file) = std::fs::File::open(path) else { return Vec::new() };
    let Ok(exif) = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)) else {
        return Vec::new();
    };
    let mut details: Vec<(usize, String, String)> = Vec::new();
    for field in exif.fields().filter(|field| field.ifd_num == exif::In::PRIMARY) {
        let (tag, value) = (field.tag.to_string(), field.display_value().with_unit(&exif).to_string());
        // Les textes arrivent entre guillemets, parfois suivis de champs vides.
        let value = match value.starts_with('"') {
            true => value.split('"').map(str::trim).filter(|part| !part.is_empty() && *part != ",").collect::<Vec<_>>().join(", "),
            false => value,
        };
        let raw = value.starts_with("0x");
        if value.is_empty() || raw || value.len() > LONGEST_VALUE || details.iter().any(|(_, known, _)| *known == tag) {
            continue;
        }
        let rank = LABELS.iter().position(|(known, _)| *known == tag).unwrap_or(LABELS.len());
        details.push((rank, tag, value));
    }
    details.sort_by_key(|(rank, ..)| *rank);
    let mut shown = Vec::new();
    for (rank, tag, value) in details {
        match LABELS.get(rank) {
            Some((_, label)) => shown.extend(french(&tag, &value).map(|value| (label.to_string(), value))),
            None => {
                // Les informations rares gardent leur nom technique, sous un titre à part.
                if !shown.iter().any(|(label, _): &(String, String)| label == OTHERS) {
                    shown.push((OTHERS.to_string(), String::new()));
                }
                shown.push((tag, value));
            }
        }
    }
    shown
}

/// Titre des informations sans nom français ; sa valeur est vide.
pub const OTHERS: &str = "Autres informations techniques";

/// La valeur d'une information courante, en français ; `None` si elle ne dit rien.
fn french(tag: &str, value: &str) -> Option<String> {
    let has = |word: &str| value.contains(word);
    let said = match tag {
        "Flash" if has("not fired") => "non déclenché",
        "Flash" => "déclenché",
        "WhiteBalance" if has("auto") => "automatique",
        "WhiteBalance" => "manuelle",
        "Orientation" if has("row 0 at top and column 0 at left") => "normale",
        "Orientation" => "pivotée par l'appareil",
        "ExposureProgram" if has("not defined") => return None,
        "ExposureProgram" if has("aperture") => "priorité à l'ouverture",
        "ExposureProgram" if has("shutter") => "priorité à la vitesse",
        "ExposureProgram" if has("manual") => "manuel",
        "ExposureProgram" if has("normal") => "programme automatique",
        "MeteringMode" if has("pattern") => "matricielle",
        "MeteringMode" if has("center") => "pondérée centrale",
        "MeteringMode" if has("spot") => "spot",
        "MeteringMode" if has("average") => "moyenne",
        "MeteringMode" if has("unknown") => return None,
        _ => return Some(value.replace(" pixels", " points")),
    };
    Some(said.to_string())
}
