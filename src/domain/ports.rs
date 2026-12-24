//! Ports : ce dont le cœur a besoin, implémenté par les adaptateurs.

use super::cutout::{Click, Mask};
use super::faces::{Candidate, FaceState, KnownFace, Placed};
use super::parallax::DepthMap;
use super::portraits::{Expression, Portrait};
use super::review::Review;
use super::{
    Face, FaceId, FaceTag, FileStamp, Finding, FoundFile, Media, MediaId, Person, PersonId,
    Picture, RootId,
};
use anyhow::Result;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Stockage persistant de la bibliothèque.
pub trait Catalog {
    fn roots(&self) -> Result<Vec<PathBuf>>;
    /// Retire un dossier de l'index, avec tout ce qui a été calculé pour ses
    /// médias. Les fichiers eux-mêmes ne sont pas touchés.
    fn remove_root(&mut self, path: &Path) -> Result<()>;
    /// Range les médias du dossier `child` sous `parent`, qui le contient :
    /// `prefix` mène de l'un à l'autre. `child` quitte la liste des dossiers.
    fn adopt_root(&mut self, child: &Path, parent: &Path, prefix: &str) -> Result<()>;
    /// Oublie que l'analyseur est passé : ses résultats seront recalculés.
    fn forget_analysis(&mut self, analyzer: &str) -> Result<()>;
    /// Efface tous les visages, les personnes, leurs noms et les corrections ;
    /// l'analyseur de visages repassera sur chaque photo.
    fn reset_faces(&mut self) -> Result<()>;
    /// Oublie tous les analyseurs passés sur ces médias : ils seront réanalysés.
    fn forget_media(&mut self, ids: &[MediaId]) -> Result<()>;
    /// Enregistre le dossier s'il est nouveau et renvoie son identifiant.
    fn root_id(&mut self, path: &Path) -> Result<RootId>;
    /// Empreintes connues des fichiers d'un dossier, par chemin relatif.
    fn stamps(&self, root: RootId) -> Result<HashMap<String, FileStamp>>;
    /// Applique le résultat d'un scan : `changed` sont nouveaux ou modifiés (leurs
    /// analyses passées sont oubliées), `missing` ont disparu du disque.
    fn apply_scan(&mut self, root: RootId, changed: &[FoundFile], missing: &[String])
    -> Result<()>;

    /// Médias présents que l'analyseur n'a pas encore traités à cette version.
    fn pending(&self, analyzer: &str, version: u32) -> Result<Vec<Media>>;
    /// Enregistre les résultats d'un lot et marque ces médias comme traités.
    fn record(
        &mut self,
        analyzer: &str,
        version: u32,
        results: Vec<(MediaId, Vec<Finding>)>,
    ) -> Result<()>;

    /// Empreintes des visages pas encore rattachés à une personne.
    fn unassigned_faces(&self) -> Result<Vec<(FaceId, KnownFace)>>;
    /// Empreintes des visages déjà rattachés, avec ou sans ceux des personnes
    /// mises à la corbeille ; les visages mis de côté n'y sont pas.
    fn assigned_faces(&self, with_trashed: bool) -> Result<Vec<(PersonId, KnownFace)>>;
    /// Ménage après indexation : retire les personnes qui n'ont plus aucun
    /// visage et les traces des analyseurs qui n'existent plus (`analyzers`
    /// liste ceux en service).
    fn prune(&mut self, analyzers: &[&str]) -> Result<()>;
    /// Personnes que le regroupement automatique ne doit jamais fondre dans
    /// une autre : celles qui ont un nom, et les visages que l'utilisateur a
    /// écartés d'une personne (« ce n'est pas elle »).
    fn protected_people(&self) -> Result<Vec<PersonId>>;
    fn create_person(&mut self) -> Result<PersonId>;
    fn assign_faces(&mut self, assignments: &[(FaceId, PersonId)]) -> Result<()>;
    /// Personnes à montrer, les nommées d'abord puis les plus fréquentes :
    /// celles de la corbeille si `trashed`, les autres sinon.
    fn people(&self, trashed: bool) -> Result<Vec<Person>>;
    /// Personnes hors corbeille qu'on peut proposer à la fusion : celles du
    /// bandeau, plus les inconnus d'un seul visage net.
    fn mergeable_people(&self) -> Result<Vec<Person>>;
    /// Met une personne à la corbeille (elle n'est plus proposée, ses visages
    /// ne sont plus encadrés) ou l'en ressort.
    fn trash_person(&mut self, id: PersonId, trashed: bool) -> Result<()>;
    /// Nomme une personne. Si le nom est déjà porté par une autre, les deux
    /// sont fusionnées ; renvoie l'identifiant qui subsiste.
    fn name_person(&mut self, id: PersonId, name: &str) -> Result<PersonId>;
    /// Rattache tous les visages de `absorbed` à `kept`. Une fusion `undoable`
    /// (décidée par l'utilisateur) est notée pour pouvoir être annulée.
    fn merge_persons(&mut self, absorbed: PersonId, kept: PersonId, undoable: bool) -> Result<()>;
    /// Nombre de fusions annulables.
    fn undoable_merges(&self) -> Result<usize>;
    /// Annule la dernière fusion : la personne absorbée réapparaît avec ses
    /// visages. Renvoie son identifiant, ou `None` s'il n'y a rien à annuler.
    fn undo_merge(&mut self) -> Result<Option<PersonId>>;
    /// Visages présents sur un média.
    fn faces_in(&self, media: MediaId) -> Result<Vec<FaceTag>>;
    /// Dit qui est ce visage. S'il appartient à un groupe encore anonyme, tout
    /// le groupe prend ce nom ; sinon seul ce visage change de personne, et
    /// celle qu'il quitte sera réexaminée.
    fn name_face(&mut self, face: FaceId, name: &str) -> Result<()>;
    fn face_crop(&self, face: FaceId) -> Result<Option<Vec<u8>>>;
    /// Empreinte du visage `face` et média où il figure.
    fn face_print(&self, face: FaceId) -> Result<Option<KnownFace>>;
    /// Visage déjà connu sur ce média à l'endroit de `bounds`, même si sa
    /// personne est écartée. Un cadre pris dans celui de quelqu'un qui porte
    /// un autre prénom que `name` est un autre visage.
    fn face_at(&self, media: MediaId, bounds: [f32; 4], name: &str) -> Result<Option<FaceId>>;
    /// Dit que ce visage n'est pas la personne à laquelle il est rattaché : il
    /// redevient celui d'un inconnu, et cette personne sera réexaminée.
    fn detach_face(&mut self, face: FaceId) -> Result<()>;
    /// Retire le cadre de `face` : il n'est plus à personne, et le reste après
    /// une nouvelle analyse de la photo.
    fn discard_face(&mut self, face: FaceId) -> Result<()>;
    /// Visages de `person` sur ces médias.
    fn person_faces_on(&self, person: PersonId, media: &[MediaId]) -> Result<Vec<FaceId>>;
    /// Dit que `person` ne figure pas sur ce média : ses visages qui s'y
    /// trouvent redeviennent ceux d'inconnus.
    fn detach_person(&mut self, media: MediaId, person: PersonId) -> Result<()>;
    /// Enregistre un visage entouré à la main. Il survit aux ré-analyses.
    fn add_face(&mut self, media: MediaId, face: &Face) -> Result<FaceId>;
    /// Personnes à réexaminer : l'utilisateur en a retiré des visages depuis
    /// leur dernier réexamen.
    fn reviews_waiting(&self) -> Result<Vec<PersonId>>;
    /// De quoi réexaminer `person` : ses visages, et ceux que l'utilisateur
    /// lui a retirés.
    fn review_of(&self, person: PersonId) -> Result<Review>;
    /// Prénoms des personnes hors corbeille.
    fn names(&self) -> Result<HashMap<PersonId, String>>;
    /// Déplace des visages de `from` à la suite d'un réexamen : ils ne servent
    /// pas d'exemple avant d'être confirmés. Ceux qui ont quitté `from`
    /// entre-temps restent où ils sont. Rend les visages déplacés.
    fn follow_faces(&mut self, from: PersonId, moves: &[(FaceId, PersonId)]) -> Result<Vec<(FaceId, PersonId)>>;
    /// Retient que l'utilisateur a voulu garder ces visages chez `person` :
    /// les réexamens suivants les y laissent.
    fn keep_faces(&mut self, person: PersonId, faces: &[FaceId]) -> Result<()>;
    /// Visages que l'utilisateur a rangés lui-même, avec leur personne.
    fn confirmed_faces(&self) -> Result<Vec<(PersonId, KnownFace)>>;
    /// Visages assez nets que personne n'a nommés, hors corbeille.
    fn unnamed_faces(&self) -> Result<Vec<(FaceId, KnownFace)>>;
    /// Donne ce visage, et lui seul, à la personne `name`.
    fn give_face(&mut self, face: FaceId, name: &str) -> Result<()>;
    /// Visages que l'utilisateur a retirés, chacun avec la personne d'où il l'a retiré.
    fn refusals(&self) -> Result<HashSet<(FaceId, PersonId)>>;
    /// Où en sont ces visages, avant un geste qu'on pourra annuler ; avec
    /// `group`, un visage d'une personne sans prénom amène toute sa personne.
    fn face_states(&self, faces: &[FaceId], group: bool) -> Result<Vec<FaceState>>;
    /// Remet ces visages où ils en étaient ; rend ceux qui existent encore.
    fn restore_faces(&mut self, states: &[FaceState]) -> Result<Vec<FaceId>>;
    /// Visages de `person` sur les photos présentes, confirmés ou non par l'utilisateur.
    fn person_faces(&self, person: PersonId) -> Result<Vec<Placed>>;
    /// Dit que ces visages sont bien ceux de `person` : des exemples sûrs.
    /// Ceux qui l'ont quittée entre-temps restent tels quels.
    fn confirm_faces(&mut self, person: PersonId, faces: &[FaceId]) -> Result<()>;
    /// Met de côté ces visages de `person` : l'utilisateur ne sait pas les
    /// reconnaître. Ils restent à elle, sans servir d'exemple.
    fn set_faces_aside(&mut self, person: PersonId, faces: &[FaceId]) -> Result<()>;
    /// Visages que l'utilisateur a retirés d'une personne, avec celle-ci.
    fn refused_faces(&self) -> Result<Vec<(PersonId, KnownFace)>>;
    /// Dit que `other` n'est pas `person` : chacun de ses visages devient un
    /// exemple de ce que `person` n'est pas, et `person` sera réexaminée.
    fn refuse_lookalike(&mut self, person: PersonId, other: PersonId) -> Result<()>;
    /// Couples `(personne, autre)` où `autre` porte un visage refusé à
    /// `personne` : ces deux-là ne sont pas la même personne.
    fn refused_pairs(&self) -> Result<Vec<(PersonId, PersonId)>>;
    /// Portraits de `person` sur les photos présentes, du plus ancien au plus récent.
    fn portraits(&self, person: PersonId) -> Result<Vec<Portrait>>;
    /// Retient l'expression lue sur ces visages.
    fn record_expressions(&mut self, read: &[(FaceId, Expression)]) -> Result<()>;
    /// Personnes dont la vignette est à choisir ou à revoir.
    fn stale_covers(&self) -> Result<Vec<PersonId>>;
    fn cover_candidates(&self, person: PersonId) -> Result<Vec<Candidate>>;
    /// Retient `face` comme vignette de `person`.
    fn set_cover(&mut self, person: PersonId, face: FaceId) -> Result<()>;
    /// Date de naissance de `person` ('YYYY-MM-DD'), si l'utilisateur l'a donnée.
    fn birth(&self, person: PersonId) -> Result<Option<String>>;
    fn set_birth(&mut self, person: PersonId, birth: Option<&str>) -> Result<()>;
    /// Photos déjà envoyées de la part de `person`.
    fn sent_media(&self, person: PersonId) -> Result<Vec<MediaId>>;
    fn record_sent(&mut self, person: PersonId, ids: &[MediaId]) -> Result<()>;
    /// Clôt le réexamen de `person`, sauf si une correction est arrivée depuis
    /// (`stamp` a changé) : elle sera alors réexaminée une fois de plus.
    fn finish_review(&mut self, person: PersonId, stamp: i64) -> Result<()>;
    /// Demande le réexamen de toutes les personnes déjà corrigées : elles ont
    /// pu recevoir de nouveaux visages.
    fn review_corrected(&mut self) -> Result<()>;

    /// Médias présents, du plus récent au plus ancien ; seulement ceux où
    /// apparaît `person` si elle est donnée.
    fn media_ids(&self, person: Option<PersonId>) -> Result<Vec<MediaId>>;
    fn media_path(&self, id: MediaId) -> Result<PathBuf>;
    /// Quarts de tour horaires demandés par l'utilisateur pour ce média.
    fn media_turns(&self, id: MediaId) -> Result<u8>;
    /// Pivote ces médias de `quarter_turns` quarts de tour horaires de plus,
    /// leurs cadres de visages avec eux ; ils seront réanalysés. `in_file` :
    /// le fichier porte déjà la rotation ; sinon l'index la garde.
    fn turn_media(&mut self, ids: &[MediaId], quarter_turns: u8, in_file: bool) -> Result<()>;
    /// Retire des médias de ce que l'application montre, leur fichier ayant disparu.
    fn hide_media(&mut self, ids: &[MediaId]) -> Result<()>;
    fn thumbnail(&self, id: MediaId) -> Result<Option<Vec<u8>>>;
    /// Empreintes sémantiques de tous les médias présents.
    fn embeddings(&self) -> Result<Vec<(MediaId, Vec<f32>)>>;
    /// Le texte lu dans chaque photo qui en contient, les plus récentes d'abord.
    fn texts(&self) -> Result<Vec<(MediaId, String)>>;
    /// Le texte lu dans la photo `id`, s'il y en a.
    fn text(&self, id: MediaId) -> Result<Option<String>>;
    /// Les mesures de la photo `id` (date, netteté, luminosité).
    fn shot(&self, id: MediaId) -> Result<Option<crate::domain::tidy::Shot>>;
    /// Les médias favoris.
    fn favourites(&self) -> Result<Vec<MediaId>>;
    fn set_favourite(&mut self, ids: &[MediaId], favourite: bool) -> Result<()>;
    fn albums(&self) -> Result<Vec<crate::domain::Album>>;
    /// Crée l'album `name`, ou rend celui qui porte déjà ce nom.
    fn create_album(&mut self, name: &str) -> Result<crate::domain::AlbumId>;
    /// Supprime l'album ; ses photos restent dans la bibliothèque.
    fn delete_album(&mut self, album: crate::domain::AlbumId) -> Result<()>;
    /// Les médias de l'album, les plus récents d'abord.
    fn album_media(&self, album: crate::domain::AlbumId) -> Result<Vec<MediaId>>;
    /// Ajoute (`inside`) des médias à l'album, ou les en retire.
    fn set_in_album(&mut self, album: crate::domain::AlbumId, ids: &[MediaId], inside: bool) -> Result<()>;
    /// Fait de l'album un album vivant, qui montre les résultats de la recherche `query`.
    fn set_album_query(&mut self, album: crate::domain::AlbumId, query: &str) -> Result<()>;
    /// Les photos présentes, de la plus ancienne à la plus récente, avec leur qualité.
    fn shots(&self) -> Result<Vec<crate::domain::tidy::Shot>>;
    /// Médias présents : identifiant, chemin complet, taille en octets.
    fn files(&self) -> Result<Vec<(MediaId, PathBuf, u64)>>;

    /// Préférence de l'utilisateur, par clé.
    fn setting(&self, key: &str) -> Result<Option<String>>;
    fn set_setting(&mut self, key: &str, value: &str) -> Result<()>;
}

/// Accès aux fichiers médias.
pub trait MediaSource: Send + Sync {
    /// Fichiers médias sous `root`, ou `None` si le dossier est inaccessible
    /// (disque débranché).
    fn list(&self, root: &Path) -> Option<Vec<FoundFile>>;
    fn is_available(&self, path: &Path) -> bool;
    /// Met le fichier à la corbeille du système, d'où il reste récupérable.
    fn trash(&self, path: &Path) -> Result<()>;
    /// Copie `from` en `to` ; échoue si `to` existe déjà.
    fn copy(&self, from: &Path, to: &Path) -> Result<()>;
    /// Écrit `bytes` dans un nouveau fichier ; échoue si `path` existe déjà.
    fn create(&self, path: &Path, bytes: &[u8]) -> Result<()>;
    /// Empreinte SHA-256 du contenu ; `None` si le fichier est illisible.
    fn fingerprint(&self, path: &Path) -> Option<[u8; 32]>;
}

/// Une passe d'analyse enfichable (vignette, EXIF, modèle ONNX...).
///
/// Le catalogue retient quelle version de quel analyseur a traité chaque média :
/// un nouvel analyseur ne traite que ce qu'il n'a pas vu, et incrémenter
/// `version` relance l'analyse sur toute la bibliothèque.
pub trait Analyzer: Send + Sync {
    fn name(&self) -> &'static str;
    fn version(&self) -> u32;
    /// `true` si l'analyseur travaille sur la vignette plutôt que sur le fichier :
    /// c'est bien plus rapide et cela fonctionne disque débranché.
    fn uses_thumbnail(&self) -> bool {
        false
    }
    /// `true` si l'analyse d'un fichier prend des secondes : elle passe après
    /// les analyses rapides, pour que les vignettes apparaissent sans l'attendre.
    fn heavy(&self) -> bool {
        false
    }
    /// `false` tant que ses modèles ne sont pas sur le disque : l'analyseur est
    /// alors sauté, et ses médias restent en attente.
    fn ready(&self) -> bool {
        true
    }
    fn analyze(&self, media: &Media) -> Vec<Finding>;
    /// Analyse un lot, résultats dans le même ordre. À redéfinir quand traiter
    /// plusieurs médias d'un coup est plus rapide (inférence par lots).
    fn analyze_batch(&self, batch: &[Media]) -> Vec<Vec<Finding>> {
        batch.par_iter().map(|media| self.analyze(media)).collect()
    }
}

/// Lit un visage à un endroit désigné par l'utilisateur.
pub trait FaceReader: Send + Sync {
    /// Visage situé dans le cadre `bounds` (`[x, y, largeur, hauteur]`, en
    /// fractions de l'image) du fichier `path`, pivoté de `turns` quarts de tour.
    fn face_in(&self, path: &Path, turns: u8, bounds: [f32; 4]) -> Result<Face>;
    /// Portrait carré de `side` points du visage situé dans `bounds`, redressé :
    /// d'un portrait à l'autre, les yeux tombent au même endroit.
    fn portrait_in(&self, path: &Path, turns: u8, bounds: [f32; 4], side: u32) -> Result<Picture>;
}

/// Transforme un texte en empreinte comparable à celles des images.
pub trait TextEncoder: Send + Sync {
    fn encode(&self, text: &str) -> Result<Vec<f32>>;
}

/// Transforme une image en empreinte comparable à celles des textes.
pub trait ImageEncoder: Send + Sync {
    fn encode_image(&self, picture: &Picture) -> Result<Vec<f32>>;
}

/// Lecture et écriture des fichiers image.
pub trait ImageFiles: Send + Sync {
    /// Image redressée, réduite pour tenir dans un carré de `max_side` pixels.
    fn load(&self, path: &Path, max_side: u32) -> Result<Picture>;
    /// Pivote l'image de `quarter_turns` quarts de tour horaires en changeant
    /// l'orientation inscrite dans le fichier, sans toucher aux pixels.
    /// `false` si ce format n'est pas réécrit (RAW, PNG…) : le fichier reste tel quel.
    fn turn(&self, path: &Path, quarter_turns: u8) -> Result<bool>;
    /// Informations que le fichier porte sur la photo (appareil, réglages,
    /// date…), en paires nom et valeur.
    fn details(&self, path: &Path) -> Vec<(String, String)>;
    /// Image contenue dans `bytes` (vignette ou portrait gardés dans l'index).
    fn decode(&self, bytes: &[u8]) -> Result<Picture>;
    /// Écrit `picture` en JPEG dans un nouveau fichier ; échoue si `path` existe.
    fn save_jpeg(&self, picture: &Picture, path: &Path) -> Result<()>;
    /// Écrit `picture` en PNG, transparence comprise, dans un nouveau fichier.
    fn save_png(&self, picture: &Picture, path: &Path) -> Result<()>;
    /// Écrit l'effet de parallaxe en une page HTML autonome, dans un nouveau fichier.
    fn save_parallax(&self, picture: &Picture, depth: &DepthMap, title: &str, path: &Path) -> Result<()>;
    /// Écrit la page HTML autonome qui fond ces portraits l'un dans l'autre,
    /// chacun avec sa légende, dans un nouveau fichier.
    fn save_years(&self, title: &str, portraits: &[(Picture, String)], path: &Path) -> Result<()>;
    /// Écrit en PDF le calendrier de l'année `year`, une page par mois avec
    /// sa photo (`photos`, janvier en tête), dans un nouveau fichier.
    fn save_calendar(&self, year: u16, photos: &[Option<Picture>], path: &Path) -> Result<()>;
}

/// Où en est un lot de modèles sur le disque.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelState {
    Missing,
    /// Téléchargement en cours, avancement de 0 à 1.
    Downloading(f32),
    Installed,
    Failed(String),
}

/// Fonctions à la demande que servent les lots de modèles : le nom par
/// lequel un lot, l'application et l'interface désignent la même fonction.
pub mod feature {
    pub const DEPTH: &str = "depth";
    pub const CUTOUT: &str = "cutout";
    pub const SELECT: &str = "select";
    pub const ERASE: &str = "erase";
    pub const UPSCALE: &str = "upscale";
    pub const AVATAR: &str = "avatar";
}

/// Lot de modèles nécessaire à une fonction.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPack {
    pub id: &'static str,
    pub title: &'static str,
    /// À quoi il sert, en une phrase pour l'utilisateur.
    pub purpose: &'static str,
    /// `true` s'il sert à l'indexation : téléchargé d'office, non supprimable.
    pub base: bool,
    /// Fonction à la demande qu'il sert ; plusieurs lots de la même fonction
    /// sont des variantes entre lesquelles l'utilisateur choisit.
    pub feature: Option<&'static str>,
    /// Ses fichiers, relatifs au dossier des modèles ; le premier est le principal.
    pub local: Vec<&'static str>,
    /// Taille totale en octets.
    pub size: u64,
    /// Durée d'un traitement (une photo) sur le poste de référence, en
    /// secondes : sert à estimer la durée sur ce poste-ci.
    pub reference_seconds: f32,
    /// Chemin de chaque fichier sur un serveur de modèles, version comprise.
    pub files: Vec<&'static str>,
    pub state: ModelState,
}

/// Puissance de calcul du poste, mesurée au lancement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Machine {
    pub cores: usize,
    /// Milliards d'opérations flottantes par seconde, tous cœurs réunis.
    pub speed: f32,
}

impl Machine {
    /// Vitesse du poste sur lequel les durées de référence ont été mesurées
    /// (Mac à puce Apple, 2024).
    pub const REFERENCE_SPEED: f32 = 18.0;

    /// Durée estimée ici d'un traitement qui prend `reference_seconds` sur le
    /// poste de référence.
    pub fn estimate(&self, reference_seconds: f32) -> f32 {
        reference_seconds * Self::REFERENCE_SPEED / self.speed.max(0.1)
    }
}

/// Modèles d'IA sur le disque : on peut les télécharger et les supprimer.
pub trait ModelStore: Send + Sync {
    fn packs(&self) -> Vec<ModelPack>;
    /// Serveurs où chercher les fichiers, essayés dans l'ordre. Ce ne sont que
    /// des miroirs : seuls les modèles connus de l'application, à l'empreinte
    /// attendue, sont acceptés.
    fn set_sources(&self, sources: Vec<String>);
    /// Télécharge le lot et attend la fin ; l'avancement se lit dans [`Self::packs`].
    fn download(&self, id: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
}

/// Emplacements des données de l'application.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Locations {
    /// Fichier de l'index.
    pub index: PathBuf,
    /// Dossier des modèles.
    pub models: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Location {
    Index,
    Models,
}

/// Emplacements choisis par l'utilisateur, relus au lancement.
pub trait Preferences: Send + Sync {
    fn locations(&self) -> Locations;
    /// Variante que l'utilisateur a choisie pour une fonction à la demande.
    fn model_choice(&self, feature: &str) -> Option<String>;
    fn set_model_choice(&self, feature: &str, pack: &str) -> Result<()>;
    /// Serveurs de modèles choisis, dans l'ordre d'essai.
    fn model_sources(&self) -> Vec<String>;
    fn set_model_sources(&self, sources: &[String]) -> Result<()>;
    /// Range l'index ou les modèles dans `dir` à partir du prochain lancement.
    fn set_location(&self, which: Location, dir: &Path) -> Result<()>;
}

/// Estime la profondeur d'une image avec un modèle d'IA local.
pub trait DepthEstimator: Send + Sync {
    /// `model` : fichier du modèle, relatif au dossier des modèles.
    fn depth(&self, model: &Path, picture: &Picture) -> Result<DepthMap>;
}

/// Sépare le sujet principal d'une image de son fond, avec un modèle d'IA local.
pub trait SubjectCutter: Send + Sync {
    /// `model` : fichier du modèle, relatif au dossier des modèles.
    fn subject(&self, model: &Path, picture: &Picture) -> Result<Mask>;
}

/// Isole l'objet que l'utilisateur désigne par des clics, bords affinés.
pub trait ObjectPicker: Send + Sync {
    /// `files` : fichiers du lot de modèles, relatifs au dossier des modèles.
    fn pick(&self, files: &[&str], picture: &Picture, clicks: &[Click]) -> Result<Mask>;
    /// Affine les bords de `rough` (cheveux, contours flous) d'après la photo.
    fn refine(&self, files: &[&str], picture: &Picture, rough: &Mask) -> Result<Mask>;
}

/// Agrandit une image en recréant du détail, avec un modèle d'IA local.
pub trait Upscaler: Send + Sync {
    /// Facteur d'agrandissement du modèle `model` (2 ou 4).
    fn factor(&self, model: &Path) -> Result<usize>;
    /// `progress` reçoit l'avancement, de 0 à 1.
    fn upscale(&self, model: &Path, picture: &Picture, progress: &(dyn Fn(f32) + Sync)) -> Result<Picture>;
}

/// Redessine un portrait dans un style (dessin animé, peinture, trait),
/// avec un petit modèle d'IA local.
pub trait Stylizer: Send + Sync {
    /// `picture` doit être carrée ; le résultat l'est aussi.
    fn stylize(&self, model: &Path, picture: &Picture) -> Result<Picture>;
}

/// Peint un avatar à partir d'un portrait et d'une consigne écrite, avec un
/// modèle génératif local.
pub trait AvatarPainter: Send + Sync {
    /// `files` : fichiers du modèle. `seed` : deux valeurs donnent deux
    /// propositions. `progress` reçoit l'avancement de 0 à 1 et rend faux
    /// pour interrompre le dessin, devenu inutile.
    fn paint(
        &self,
        files: &[&str],
        portrait: &Picture,
        instruction: &str,
        seed: u64,
        progress: &(dyn Fn(f32) -> bool + Sync),
    ) -> Result<Picture>;
}

/// Rebouche une zone effacée en réinventant ce qui s'y trouvait, avec un
/// modèle d'IA local.
pub trait Inpainter: Send + Sync {
    /// `hole` : pour chaque point de l'image, `true` s'il est à reboucher.
    fn fill(&self, model: &Path, picture: &Picture, hole: &[bool]) -> Result<Picture>;
}
