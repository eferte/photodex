//! Cœur métier : aucune dépendance vers SQLite, le système de fichiers, GPUI ou
//! un moteur d'IA. Tout ce qui est technique passe par les ports ([`ports`]).

pub mod age;
pub mod avatar;
pub mod calendar;
pub mod check;
pub mod cutout;
pub mod edit;
pub mod faces;
pub mod mosaic;
pub mod parallax;
pub mod portraits;
pub mod ports;
pub mod review;
pub mod search;
pub mod effects;
pub mod tidy;
pub mod timeline;

use std::path::{Path, PathBuf};

pub type MediaId = i64;
pub type RootId = i64;
pub type FaceId = i64;
pub type PersonId = i64;
pub type AlbumId = i64;

/// Album : un choix de photos, sans rien déplacer sur le disque.
#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    pub id: AlbumId,
    pub name: String,
    pub count: usize,
    /// Album vivant : la recherche dont il montre les résultats du moment.
    pub query: Option<String>,
}

/// Fichiers RAW lus par leur aperçu JPEG intégré.
pub const RAW_EXTENSIONS: &[&str] = &["nef", "nrw", "cr2", "arw", "dng"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
}

impl MediaKind {
    pub fn from_extension(ext: &str) -> Option<Self> {
        let ext = ext.to_ascii_lowercase();
        if RAW_EXTENSIONS.contains(&ext.as_str()) {
            return Some(Self::Image);
        }
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "heif"
            | "avif" => Some(Self::Image),
            "mp4" | "mov" | "m4v" | "avi" | "mkv" | "mts" | "3gp" | "webm" => Some(Self::Video),
            _ => None,
        }
    }
}

/// Empreinte bon marché d'un fichier : si elle n'a pas changé, le fichier non plus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub size: u64,
    /// Secondes Unix.
    pub mtime: i64,
}

/// Fichier média vu sur le disque lors d'un scan.
pub struct FoundFile {
    /// Chemin relatif au dossier racine.
    pub rel_path: String,
    pub kind: MediaKind,
    pub stamp: FileStamp,
}

/// Média connu du catalogue.
pub struct Media {
    pub id: MediaId,
    pub path: PathBuf,
    pub kind: MediaKind,
    /// Quarts de tour horaires demandés par l'utilisateur, de 0 à 3 ; le
    /// fichier reste tel quel.
    pub turns: u8,
    /// Vignette JPEG déjà calculée ; fournie seulement aux analyseurs qui la
    /// demandent ([`ports::Analyzer::uses_thumbnail`]).
    pub thumbnail: Option<Vec<u8>>,
}

/// Ce qu'un analyseur apprend sur un média. Un nouveau type de connaissance
/// (embedding, visages, étiquettes...) = une nouvelle variante ici.
pub enum Finding {
    /// Vignette encodée en JPEG.
    Thumbnail(Vec<u8>),
    Dimensions { width: u32, height: u32 },
    /// Date de prise de vue, 'YYYY-MM-DD HH:MM:SS'.
    TakenAt(String),
    /// Empreinte sémantique normalisée de l'image, comparable à celle d'un texte.
    Embedding(Vec<f32>),
    /// Netteté et luminosité moyenne (de 0 à 1) de la photo.
    Quality { sharpness: f32, brightness: f32 },
    /// Texte lu dans la photo, une ligne par zone ; vide s'il n'y en a pas.
    Text(String),
    /// Position GPS de la prise de vue, en degrés.
    Place { latitude: f64, longitude: f64 },
    /// Tous les visages du média ; remplace ceux connus jusque-là.
    Faces(Vec<Face>),
    /// L'analyse n'a pas pu se faire (modèle illisible, calcul en échec) : le
    /// média n'est pas marqué comme traité, il sera retenté.
    Failed,
}

/// Visage détecté dans un média.
pub struct Face {
    /// Cadre `[x, y, largeur, hauteur]` en fraction de l'image.
    pub bounds: [f32; 4],
    /// Empreinte normalisée : deux visages proches ont un produit scalaire élevé.
    pub embedding: Vec<f32>,
    /// Portrait recadré, en JPEG.
    pub crop: Vec<u8>,
}

/// Visage d'un média, tel que l'interface le montre sur la photo.
pub struct FaceTag {
    pub id: FaceId,
    /// Cadre `[x, y, largeur, hauteur]` en fraction de l'image.
    pub bounds: [f32; 4],
    /// Nom de la personne à qui le visage est rattaché, si elle est nommée.
    pub name: Option<String>,
}

/// Image décodée, prête à l'affichage.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Pixels RGBA, ligne par ligne.
    pub rgba: Vec<u8>,
}

/// Groupe de visages jugés appartenir à la même personne.
pub struct Person {
    pub id: PersonId,
    pub name: Option<String>,
    pub face_count: usize,
    /// Visage qui représente la personne dans l'interface.
    pub cover: FaceId,
}

/// Dossiers à parcourir pour `asked` : un dossier déjà dans un dossier connu
/// est remplacé par celui-ci, sinon ses photos seraient listées deux fois.
pub fn roots_to_scan(asked: Vec<PathBuf>, known: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for root in asked {
        let root = known.iter().find(|parent| is_within(&root, parent)).cloned().unwrap_or(root);
        if !roots.iter().any(|kept| same_path(kept, &root)) {
            roots.push(root);
        }
    }
    roots
}

/// Dossiers de `roots` contenus dans un autre : le dossier contenu, celui qui
/// le contient (le plus large) et le chemin qui mène de l'un à l'autre,
/// séparateur final compris.
pub fn nested(roots: &[PathBuf]) -> Vec<(PathBuf, PathBuf, String)> {
    let holder = |child: &PathBuf| {
        roots.iter().filter(|parent| is_within(child, parent) && !same_path(child, parent)).min_by_key(|parent| parent.components().count())
    };
    roots
        .iter()
        .filter_map(|child| {
            let parent = holder(child)?;
            let between: PathBuf = child.components().skip(parent.components().count()).collect();
            Some((child.clone(), parent.clone(), format!("{}{}", between.display(), std::path::MAIN_SEPARATOR)))
        })
        .collect()
}

/// Comparaison sans tenir compte de la casse, comme le système de fichiers de Windows.
fn is_within(path: &Path, root: &Path) -> bool {
    let lower = |path: &Path| path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    lower(path).starts_with(&lower(root))
}

fn same_path(a: &Path, b: &Path) -> bool {
    is_within(a, b) && is_within(b, a)
}

/// Secondes Unix -> 'YYYY-MM-DD HH:MM:SS' (UTC).
pub fn format_timestamp(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Algorithme « civil_from_days » de Howard Hinnant.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_timestamps() {
        assert_eq!(format_timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(format_timestamp(1_709_210_096), "2024-02-29 12:34:56");
    }

    #[test]
    fn a_folder_inside_a_known_one_is_not_listed_twice() {
        let path = |text: &str| text.split('/').collect::<PathBuf>();
        let known = [path("Users/a/Pictures")];
        let asked = ["Users/a/Pictures/NEF", "users/a/pictures", "Disque/Photos"].map(path).to_vec();
        assert_eq!(roots_to_scan(asked, &known), ["Users/a/Pictures", "Disque/Photos"].map(path));
    }

    #[test]
    fn a_folder_holding_known_ones_takes_them_in() {
        let path = |text: &str| text.split('/').collect::<PathBuf>();
        let roots = ["Photos/2024/Mer", "Photos", "photos/2024", "Disque"].map(path);
        let sep = std::path::MAIN_SEPARATOR;
        let expected = [
            (path("Photos/2024/Mer"), path("Photos"), format!("2024{sep}Mer{sep}")),
            (path("photos/2024"), path("Photos"), format!("2024{sep}")),
        ];
        assert_eq!(nested(&roots), expected);
    }

    #[test]
    fn recognises_media_extensions() {
        assert_eq!(MediaKind::from_extension("JPG"), Some(MediaKind::Image));
        assert_eq!(MediaKind::from_extension("mov"), Some(MediaKind::Video));
        assert_eq!(MediaKind::from_extension("txt"), None);
        assert_eq!(MediaKind::from_extension("NEF"), Some(MediaKind::Image));
    }
}
