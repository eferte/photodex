//! Cas d'usage de la bibliothèque. Ne dépend que du domaine et de ses ports.

use crate::domain::cutout::{self, Click, Mask};
use crate::domain::faces::Groups;
use crate::domain::parallax::DepthMap;
use crate::domain::edit::{self, Adjustments, Stroke};
use crate::domain::ports::feature;
use crate::domain::ports::{
    Analyzer, AvatarPainter, ImageEncoder, Catalog, DepthEstimator, Stylizer, FaceReader, Inpainter, ObjectPicker, SubjectCutter, Upscaler, ImageFiles, Location, Locations, Machine, MediaSource, ModelPack,
    ModelState, ModelStore, Preferences, TextEncoder,
};
use crate::domain::search::{SearchIndex, split_people, written};
use crate::domain::avatar::{self, Kind, Looks};
use crate::domain::tidy;
use crate::domain::{Finding, FoundFile, Media, MediaId, MediaKind, PersonId, Picture};
use anyhow::{Context as _, Result, ensure};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

const BATCH: usize = 64;
/// Nombre de lots entre deux regroupements de visages.
const GROUP_EVERY: usize = 5;
/// Nombre de résultats renvoyés par une recherche.
const SEARCH_LIMIT: usize = 300;
/// Dossier des modèles d'avatar qui peignent d'après une consigne.
const PAINTED: &str = "avatar/";
/// Proximité minimale et nombre de photos montrées comme ressemblantes.
const RESEMBLING: f32 = 0.6;
const SIMILAR_COUNT: usize = 120;
/// Proximité des empreintes au-delà de laquelle deux photos prises coup sur
/// coup montrent la même scène.
const ALIKE: f32 = 0.9;
/// Taille maximale d'une photo agrandie, en points : au-delà, mémoire et durée explosent.
const MAX_UPSCALED: u64 = 120_000_000;

/// Ouvre une connexion au catalogue ; chaque thread utilise la sienne.
pub type CatalogFactory = Box<dyn Fn() -> Result<Box<dyn Catalog>> + Send + Sync>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub todo: usize,
    pub done: usize,
    /// Nombre d'indexations en cours.
    pub active: usize,
}

/// Ce qu'un réexamen a changé chez une personne.
pub struct Reviewed {
    pub name: Option<String>,
    /// Nombre de visages partis, par personne d'arrivée.
    pub moved: Vec<(Option<String>, usize)>,
}

/// De quoi juger les seuils du regroupement des visages.
pub struct FaceReport {
    /// Paires de personnes nommées aux visages moyens les plus proches.
    pub nearest: Vec<(String, String, f32)>,
    /// Nombre de visages retirés d'une personne par l'utilisateur.
    pub refusals: usize,
    /// Score de ceux qu'on peut comparer aux visages confirmés de la personne.
    pub refused: Vec<f32>,
    /// Score de chaque visage confirmé face aux autres de sa personne.
    pub confirmed: Vec<f32>,
}

/// Ce qui lit les photos pour les rendre retrouvables.
pub struct Readers {
    pub analyzers: Vec<Box<dyn Analyzer>>,
    pub text_encoder: Option<Box<dyn TextEncoder>>,
    pub image_encoder: Option<Box<dyn ImageEncoder>>,
    pub face_reader: Option<Box<dyn FaceReader>>,
}

/// Les outils à la demande de la visionneuse, un par fonction.
pub struct Studio {
    pub depth: Box<dyn DepthEstimator>,
    pub cutter: Box<dyn SubjectCutter>,
    pub picker: Box<dyn ObjectPicker>,
    pub upscaler: Box<dyn Upscaler>,
    pub inpainter: Box<dyn Inpainter>,
    pub stylizer: Box<dyn Stylizer>,
    pub painter: Box<dyn AvatarPainter>,
}

/// Avancement de l'analyse des photos.
#[derive(Default)]
struct Counts {
    todo: AtomicUsize,
    done: AtomicUsize,
    /// Nombre d'analyses en cours.
    active: AtomicUsize,
}

pub struct Library {
    open_catalog: CatalogFactory,
    source: Box<dyn MediaSource>,
    images: Box<dyn ImageFiles>,
    readers: Readers,
    studio: Studio,
    models: Box<dyn ModelStore>,
    preferences: Box<dyn Preferences>,
    /// Avancement, de 0 à 1, du long calcul en cours (agrandissement).
    task: Mutex<Option<f32>>,
    /// Numéro du dernier avatar demandé : un dessin plus ancien s'interrompt.
    avatar_run: std::sync::atomic::AtomicU64,
    /// Puissance du poste, une fois mesurée.
    machine: std::sync::OnceLock<Machine>,
    /// Index de recherche et valeur de `done` au moment où il a été chargé.
    search_index: Mutex<Option<(usize, Arc<SearchIndex>)>>,
    indexing: Mutex<()>,
    counts: Counts,
    /// Réexamen demandé pendant une indexation : elle s'en charge au lot suivant.
    review_due: AtomicBool,
    /// Réexamens terminés, pas encore annoncés.
    reviewed: Mutex<Vec<Reviewed>>,
}

impl Library {
    pub fn new(
        open_catalog: CatalogFactory,
        source: Box<dyn MediaSource>,
        images: Box<dyn ImageFiles>,
        readers: Readers,
        studio: Studio,
        models: Box<dyn ModelStore>,
        preferences: Box<dyn Preferences>,
    ) -> Arc<Self> {
        Arc::new(Self {
            open_catalog,
            source,
            images,
            readers,
            studio,
            models,
            preferences,
            task: Mutex::new(None),
            avatar_run: std::sync::atomic::AtomicU64::new(0),
            machine: std::sync::OnceLock::new(),
            search_index: Mutex::new(None),
            indexing: Mutex::new(()),
            counts: Counts::default(),
            review_due: AtomicBool::new(false),
            reviewed: Mutex::new(Vec::new()),
        })
    }

    pub fn catalog(&self) -> Result<Box<dyn Catalog>> {
        (self.open_catalog)()
    }

    pub fn progress(&self) -> Progress {
        Progress {
            todo: self.counts.todo.load(Relaxed),
            done: self.counts.done.load(Relaxed),
            active: self.counts.active.load(Relaxed),
        }
    }

    pub fn model_packs(&self) -> Vec<ModelPack> {
        self.models.packs()
    }

    /// Télécharge un lot de modèles en arrière-plan, puis relance l'indexation
    /// pour que les analyses qui l'attendaient démarrent.
    pub fn download_model(self: &Arc<Self>, id: &'static str) {
        let this = self.clone();
        std::thread::spawn(move || match this.models.download(id) {
            Ok(()) => this.refresh(),
            Err(err) => eprintln!("téléchargement de {id} : {err:#}"),
        });
    }

    /// Télécharge en arrière-plan les modèles de base absents.
    pub fn fetch_base_models(self: &Arc<Self>) {
        for pack in self.models.packs() {
            if pack.base && pack.state == ModelState::Missing {
                self.download_model(pack.id);
            }
        }
    }

    /// Variante sans fenêtre : télécharge et attend.
    pub fn fetch_base_models_blocking(&self) -> Result<()> {
        for pack in self.models.packs() {
            if pack.base && pack.state != ModelState::Installed {
                eprintln!(
                    "Téléchargement du modèle « {} » ({} Mo), une seule fois…",
                    pack.title,
                    pack.size / 1_000_000
                );
                self.models.download(pack.id)?;
            }
        }
        Ok(())
    }

    /// Variantes de modèle proposées pour une fonction à la demande.
    pub fn feature_packs(&self, feature: &str) -> Vec<ModelPack> {
        self.models.packs().into_iter().filter(|pack| pack.feature == Some(feature)).collect()
    }

    /// Modèle retenu pour `feature` : celui que l'utilisateur a choisi, sinon
    /// le premier déjà installé.
    pub fn chosen_pack(&self, feature: &str) -> Option<ModelPack> {
        let packs = self.feature_packs(feature);
        let choice = self.preferences.model_choice(feature);
        packs
            .iter()
            .find(|pack| Some(pack.id) == choice.as_deref())
            .or_else(|| packs.iter().find(|pack| pack.state == ModelState::Installed))
            .cloned()
    }

    /// Retient `id` pour sa fonction et le télécharge s'il manque.
    pub fn choose_model(self: &Arc<Self>, id: &'static str) -> Result<()> {
        let pack = self.models.packs().into_iter().find(|pack| pack.id == id).context("modèle inconnu")?;
        let feature = pack.feature.context("ce modèle ne se choisit pas")?;
        self.preferences.set_model_choice(feature, id)?;
        if pack.state != ModelState::Installed {
            self.download_model(id);
        }
        Ok(())
    }

    /// Fichiers du modèle installé retenu pour `feature`, le principal d'abord.
    fn model_files(&self, feature: &str) -> Result<Vec<&'static str>> {
        self.chosen_pack(feature)
            .filter(|pack| pack.state == ModelState::Installed && !pack.local.is_empty())
            .map(|pack| pack.local)
            .context("le modèle de cette fonction n'est pas installé")
    }

    /// Relief de `picture`, par le modèle de profondeur retenu.
    pub fn depth(&self, picture: &Picture) -> Result<DepthMap> {
        self.studio.depth.depth(Path::new(self.model_files(feature::DEPTH)?[0]), picture)
    }

    /// Sujet principal de `picture`.
    pub fn cut_subject(&self, picture: &Picture) -> Result<Mask> {
        let subject = self.studio.cutter.subject(Path::new(self.model_files(feature::CUTOUT)?[0]), picture)?;
        // Le modèle d'affinage vient avec la sélection au clic : sans lui, le
        // contour reste tel quel.
        match self.model_files(feature::SELECT) {
            Ok(files) => self.studio.picker.refine(&files, picture, &subject),
            Err(_) => Ok(subject),
        }
    }

    /// `mask` aux bords affinés d'après la photo : cheveux, contours flous.
    pub fn refine_mask(&self, picture: &Picture, mask: &Mask) -> Result<Mask> {
        self.studio.picker.refine(&self.model_files(feature::SELECT)?, picture, mask)
    }

    /// Objet de `picture` que désignent les clics, bords affinés.
    pub fn pick_object(&self, picture: &Picture, clicks: &[Click]) -> Result<Mask> {
        self.studio.picker.pick(&self.model_files(feature::SELECT)?, picture, clicks)
    }

    /// `picture` après passage de la gomme. `smart` : par le modèle, qui
    /// réinvente le fond ; sinon par simple étalement des alentours.
    pub fn erase(&self, picture: &Picture, strokes: &[Stroke], smart: bool) -> Result<Picture> {
        if !smart || strokes.is_empty() {
            return Ok(edit::erase(picture, strokes));
        }
        let files = self.model_files(feature::ERASE)?;
        // Un trait à la fois : le modèle travaille sur la zone qui entoure le
        // trou, et deux trous éloignés lui feraient voir toute la photo de loin.
        let mut erased = self.studio.inpainter.fill(
            Path::new(files[0]),
            picture,
            &edit::hole(picture.width, picture.height, &strokes[..1]),
        )?;
        for stroke in &strokes[1..] {
            let hole = edit::hole(erased.width, erased.height, std::slice::from_ref(stroke));
            erased = self.studio.inpainter.fill(Path::new(files[0]), &erased, &hole)?;
        }
        Ok(erased)
    }

    /// La photo d'origine en pleine résolution, gomme et retouches appliquées.
    fn edited(&self, id: MediaId, strokes: &[Stroke], smart: bool, adjustments: &Adjustments) -> Result<Picture> {
        let original = self.picture(id, u32::MAX)?;
        Ok(edit::apply(&self.erase(&original, strokes, smart)?, adjustments))
    }

    /// Avancement, de 0 à 1, de l'agrandissement en cours.
    pub fn task_progress(&self) -> Option<f32> {
        *self.task.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Enregistre, à côté de l'original, la photo retouchée puis agrandie par
    /// le modèle retenu.
    pub fn export_upscaled(
        self: &Arc<Self>,
        id: MediaId,
        strokes: &[Stroke],
        smart: bool,
        adjustments: &Adjustments,
    ) -> Result<PathBuf> {
        let files = self.model_files(feature::UPSCALE)?;
        let model = Path::new(files[0]);
        let factor = self.studio.upscaler.factor(model)?;
        let picture = self.edited(id, strokes, smart, adjustments)?;
        let points = picture.width as u64 * picture.height as u64 * (factor * factor) as u64;
        ensure!(
            points <= MAX_UPSCALED,
            "agrandie ×{factor}, cette photo ferait {} millions de points : c'est trop. \
             Choisissez un agrandissement plus faible.",
            points / 1_000_000
        );
        let set = |progress| *self.task.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = progress;
        set(Some(0.0));
        let upscaled = self.studio.upscaler.upscale(model, &picture, &|progress| set(Some(progress)));
        set(None);
        let (_, path) = self.beside(id, &format!("x{factor}"), "jpg")?;
        self.images.save_jpeg(&upscaled?, &path)?;
        self.refresh();
        Ok(path)
    }

    /// Premier nom libre de la forme `photo_suffixe.ext` à côté de l'original.
    fn beside(&self, id: MediaId, suffix: &str, extension: &str) -> Result<(String, PathBuf)> {
        let original = self.catalog()?.media_path(id)?;
        let stem = original.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let path = (1..10_000)
            .map(|n| match n {
                1 => original.with_file_name(format!("{stem}_{suffix}.{extension}")),
                n => original.with_file_name(format!("{stem}_{suffix}{n}.{extension}")),
            })
            .find(|path| !self.source.is_available(path))
            .context("aucun nom libre à côté de l'original")?;
        Ok((stem, path))
    }

    /// Vrai si le style d'avatar retenu donne une autre proposition à chaque essai.
    pub fn avatar_varies(&self) -> bool {
        self.model_files(feature::AVATAR).is_ok_and(|files| files[0].starts_with(PAINTED))
    }

    /// Ce que le lecteur d'images voit de la personne du portrait : âge et
    /// sexe apparents, cheveux, peau, lunettes, barbe.
    fn looks(&self, portrait: &Picture) -> Result<Looks> {
        let (images, texts) = (self.readers.image_encoder.as_ref(), self.readers.text_encoder.as_ref());
        let (images, texts) = images.zip(texts).context("lecture du portrait indisponible")?;
        let seen = images.encode_image(portrait)?;
        let score = |phrase: &str| match texts.encode(phrase) {
            Ok(text) => seen.iter().zip(&text).map(|(a, b)| a * b).sum(),
            Err(_) => f32::MIN,
        };
        Ok(avatar::looks(score))
    }

    /// Avatar tiré de `picture` : le portrait autour du visage `face` (cadre en
    /// fractions ; sans visage, le centre de la photo), redessiné dans le
    /// style retenu. Pour les styles qui peignent : `template` est la
    /// consigne, `tied` signale des cheveux attachés, `kind` corrige la personne que l'application croit voir, et
    /// `attempt` numérote les essais. Rend aussi qui a été dessiné.
    pub fn avatar(
        &self,
        picture: &Picture,
        face: Option<[f32; 4]>,
        template: &str,
        kind: Option<Kind>,
        tied: bool,
        attempt: u64,
        effect: Option<crate::domain::effects::Effect>,
    ) -> Result<(Picture, Option<Kind>)> {
        use std::sync::atomic::Ordering::SeqCst;
        let run = self.avatar_run.fetch_add(1, SeqCst) + 1;
        let portrait = avatar::portrait(picture, face);
        // Un effet sans modèle se calcule sur le portrait, quel que soit le style retenu.
        if let Some(effect) = effect {
            // Un dessin long interrompu par cette demande n'avance plus.
            *self.task.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            return Ok((effect.apply(&portrait), None));
        }
        let files = self.model_files(feature::AVATAR)?;
        if !files[0].starts_with(PAINTED) {
            return Ok((self.studio.stylizer.stylize(Path::new(files[0]), &portrait)?, None));
        }
        let set = |progress| *self.task.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = progress;
        set(Some(0.0));
        // Le modèle copie mal ce qu'on ne lui nomme pas : on lui décrit la personne.
        let looks = self.looks(&portrait);
        let kind = kind.or(looks.as_ref().ok().map(|looks| looks.kind));
        let who = match (&looks, kind) {
            (Ok(looks), Some(kind)) => looks.described(kind, tied),
            (_, kind) => kind.map_or("person", Kind::word).to_string(),
        };
        let instruction = avatar::instruction(template, &who);
        // Une autre demande d'avatar est arrivée : ce dessin ne sert plus.
        let wanted = || self.avatar_run.load(SeqCst) == run;
        let painted = self.studio.painter.paint(&files, &portrait, &instruction, attempt, &|progress| {
            if wanted() {
                set(Some(progress));
            }
            wanted()
        });
        if wanted() {
            set(None);
        }
        Ok((painted?, kind))
    }

    /// Enregistre l'avatar en PNG, à côté de l'original.
    pub fn export_avatar(&self, id: MediaId, avatar: &Picture) -> Result<PathBuf> {
        let (_, path) = self.beside(id, "avatar", "png")?;
        self.images.save_png(avatar, &path)?;
        Ok(path)
    }

    pub fn media_paths(&self, ids: &[MediaId]) -> Result<Vec<PathBuf>> {
        let catalog = self.catalog()?;
        ids.iter().map(|&id| catalog.media_path(id)).collect()
    }

    /// Copie les photos et vidéos de `sources` dans le dossier du média
    /// `beside`, sans rien écraser ; les autres fichiers sont ignorés. Rend
    /// les copies faites et la première erreur.
    pub fn paste_files(&self, sources: &[PathBuf], beside: MediaId) -> (Vec<PathBuf>, Option<anyhow::Error>) {
        let folder = match self.folder_of(beside) {
            Ok(folder) => folder,
            Err(err) => return (Vec::new(), Some(err)),
        };
        let (mut pasted, mut failure) = (Vec::new(), None);
        let media = sources.iter().filter(|source| {
            source.extension().and_then(|ext| ext.to_str()).and_then(MediaKind::from_extension).is_some()
        });
        for source in media {
            let copied = source
                .file_name()
                .context("fichier sans nom")
                .and_then(|name| self.free_path(&folder.join(name)))
                .and_then(|to| self.source.copy(source, &to).map(|()| to));
            match copied {
                Ok(to) => pasted.push(to),
                Err(err) => failure = failure.or(Some(err)),
            }
        }
        (pasted, failure)
    }

    /// Enregistre une image du presse-papiers dans le dossier du média `beside`.
    pub fn paste_image(&self, bytes: &[u8], extension: &str, beside: MediaId) -> Result<PathBuf> {
        let path = self.free_path(&self.folder_of(beside)?.join(format!("Image collée.{extension}")))?;
        self.source.create(&path, bytes)?;
        Ok(path)
    }

    fn folder_of(&self, id: MediaId) -> Result<PathBuf> {
        Ok(self.catalog()?.media_path(id)?.parent().context("photo sans dossier")?.to_path_buf())
    }

    /// `wanted` s'il est libre, sinon le premier `nom (2).ext`, `nom (3).ext`… libre.
    fn free_path(&self, wanted: &Path) -> Result<PathBuf> {
        let stem = wanted.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let extension = wanted.extension().map(|ext| format!(".{}", ext.to_string_lossy())).unwrap_or_default();
        std::iter::once(wanted.to_path_buf())
            .chain((2..10_000).map(|n| wanted.with_file_name(format!("{stem} ({n}){extension}"))))
            .find(|path| !self.source.is_available(path))
            .context("aucun nom libre dans ce dossier")
    }

    /// Met les fichiers de ces médias à la corbeille du système et les retire
    /// de l'application. Rend ceux qui sont partis, et la première erreur.
    pub fn trash_media(&self, ids: &[MediaId]) -> (Vec<MediaId>, Option<anyhow::Error>) {
        let mut catalog = match self.catalog() {
            Ok(catalog) => catalog,
            Err(err) => return (Vec::new(), Some(err)),
        };
        let (mut gone, mut failure) = (Vec::new(), None);
        for &id in ids {
            match catalog.media_path(id).and_then(|path| self.source.trash(&path)) {
                Ok(()) => gone.push(id),
                Err(err) => failure = failure.or(Some(err)),
            }
        }
        if let Err(err) = catalog.hide_media(&gone) {
            failure = failure.or(Some(err));
        }
        (gone, failure)
    }

    /// Enregistre, à côté de l'original, le sujet détouré en PNG à fond transparent.
    pub fn export_cutout(&self, id: MediaId, picture: &Picture, mask: &Mask) -> Result<PathBuf> {
        let (_, path) = self.beside(id, "detoure", "png")?;
        self.images.save_png(&cutout::cut(picture, mask), &path)?;
        Ok(path)
    }

    /// Enregistre, à côté de l'original, l'effet de parallaxe en page HTML autonome.
    pub fn export_parallax(&self, id: MediaId, picture: &Picture, depth: &DepthMap) -> Result<PathBuf> {
        let (stem, page) = self.beside(id, "parallaxe", "html")?;
        self.images.save_parallax(picture, depth, &stem, &page)?;
        Ok(page)
    }

    /// Enregistre la puissance du poste, mesurée à part pour ne pas retarder le lancement.
    pub fn set_machine(&self, machine: Machine) {
        let _ = self.machine.set(machine);
    }

    pub fn machine(&self) -> Option<Machine> {
        self.machine.get().copied()
    }

    pub fn model_sources(&self) -> Vec<String> {
        self.preferences.model_sources()
    }

    /// Change les serveurs de modèles (adresses séparées par des espaces),
    /// tout de suite et pour les prochains lancements.
    pub fn set_model_sources(&self, text: &str) -> Result<()> {
        let sources: Vec<String> =
            text.split([' ', ',', ';']).filter(|s| !s.is_empty()).map(str::to_string).collect();
        anyhow::ensure!(!sources.is_empty(), "indiquez au moins une adresse");
        for source in &sources {
            anyhow::ensure!(source.starts_with("https://"), "{source} : l'adresse doit commencer par https://");
        }
        self.preferences.set_model_sources(&sources)?;
        self.models.set_sources(sources);
        Ok(())
    }

    pub fn delete_model(&self, id: &str) -> Result<()> {
        self.models.delete(id)
    }

    pub fn locations(&self) -> Locations {
        self.preferences.locations()
    }

    pub fn set_location(&self, which: Location, dir: &Path) -> Result<()> {
        self.preferences.set_location(which, dir)
    }

    /// Retire un dossier de l'index. Ses fichiers ne sont pas touchés.
    pub fn remove_root(&self, path: &Path) -> Result<()> {
        // Attend la fin d'une indexation en cours, qui écrirait dans ce dossier.
        let _turn = self.indexing.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.catalog()?.remove_root(path)
    }

    /// Efface visages, personnes, noms et corrections, puis relance la
    /// détection des visages sur toutes les photos.
    pub fn reset_faces(self: &Arc<Self>) -> Result<()> {
        self.catalog()?.reset_faces()?;
        self.reviewed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        self.refresh();
        Ok(())
    }

    /// Fait recalculer les résultats d'un analyseur pour toute la bibliothèque.
    pub fn recompute(self: &Arc<Self>, analyzer: &str) -> Result<()> {
        self.catalog()?.forget_analysis(analyzer)?;
        self.refresh();
        Ok(())
    }

    /// Image d'un média pour la visionneuse, réduite à `max_side` pixels de côté.
    pub fn picture(&self, id: MediaId, max_side: u32) -> Result<Picture> {
        let catalog = self.catalog()?;
        let upright = self.images.load(&catalog.media_path(id)?, max_side)?;
        Ok(edit::turned(upright, catalog.media_turns(id)?))
    }

    /// Enregistre et nomme un visage que l'utilisateur a entouré à la main
    /// (`bounds` en fractions de l'image).
    pub fn tag_face(&self, media: MediaId, bounds: [f32; 4], name: &str) -> Result<()> {
        let reader = self.readers.face_reader.as_ref().context("les modèles de visages sont absents")?;
        let mut catalog = self.catalog()?;
        // Un visage déjà connu à cet endroit (par exemple d'une personne mise à
        // la corbeille, donc sans cadre) est nommé tel quel, avec tout son groupe.
        let id = match catalog.face_at(media, bounds)? {
            Some(known) => known,
            None => {
                let face = reader.face_in(&catalog.media_path(media)?, catalog.media_turns(media)?, bounds)?;
                catalog.add_face(media, &face)?
            }
        };
        catalog.name_face(id, name)?;
        // Les groupes d'inconnus qui lui ressemblent nettement le rejoignent.
        merge_lookalikes(catalog.as_mut())
    }

    /// Donne un nom au visage `face` ; comme pour un visage entouré à la
    /// main, les groupes d'inconnus qui lui ressemblent nettement le rejoignent.
    pub fn name_face(&self, face: crate::domain::FaceId, name: &str) -> Result<()> {
        let mut catalog = self.catalog()?;
        catalog.name_face(face, name)?;
        merge_lookalikes(catalog.as_mut())
    }

    /// Réexamine les personnes que l'utilisateur a corrigées. Une indexation
    /// en cours s'en charge elle-même, à la fin du lot qu'elle traite.
    pub fn review(&self) -> Result<()> {
        let _turn = match self.indexing.try_lock() {
            Ok(turn) => turn,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                self.review_due.store(true, Relaxed);
                return Ok(());
            }
        };
        self.review_waiting(self.catalog()?.as_mut())
    }

    /// Prénoms à proposer pour un visage : toutes les personnes nommées, de
    /// la plus à la moins ressemblante à `face` avec leur ressemblance, puis
    /// les autres, les plus photographiées d'abord. Sans `face` (cadre tracé
    /// à la main, pas encore lu), seulement ce dernier ordre.
    pub fn likely_names(&self, face: Option<crate::domain::FaceId>) -> Result<Vec<(String, Option<f32>)>> {
        let catalog = self.catalog()?;
        let mut named: Vec<(PersonId, String)> =
            catalog.people(false)?.into_iter().filter_map(|person| Some((person.id, person.name?))).collect();
        let print = match face {
            Some(face) => catalog.face_print(face)?,
            None => None,
        };
        let Some(print) = print else {
            return Ok(named.into_iter().map(|(_, name)| (name, None)).collect());
        };
        let mut names = Vec::with_capacity(named.len());
        for (person, score) in Groups::new(catalog.assigned_faces(false)?).ranked(&print) {
            if let Some(at) = named.iter().position(|(id, _)| *id == person) {
                names.push((named.remove(at).1, Some(score)));
            }
        }
        names.extend(named.into_iter().map(|(_, name)| (name, None)));
        Ok(names)
    }

    /// Mesure le regroupement des visages sur ce que l'utilisateur a nommé et corrigé.
    pub fn face_report(&self) -> Result<FaceReport> {
        let catalog = self.catalog()?;
        let names: std::collections::HashMap<PersonId, String> =
            catalog.people(false)?.into_iter().filter_map(|person| Some((person.id, person.name?))).collect();
        let named: HashSet<PersonId> = names.keys().copied().collect();
        let nearest = Groups::new(catalog.assigned_faces(false)?)
            .nearest(&named, 10)
            .into_iter()
            .map(|(a, b, score)| (names[&a].clone(), names[&b].clone(), score))
            .collect();
        let refusals = catalog.refused_faces()?;
        let (refused, confirmed) = crate::domain::faces::calibrate(&catalog.confirmed_faces()?, &refusals);
        Ok(FaceReport { nearest, refusals: refusals.len(), refused, confirmed })
    }

    /// Les réexamens terminés depuis le dernier appel.
    pub fn take_reviewed(&self) -> Vec<Reviewed> {
        std::mem::take(&mut *self.reviewed.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn review_waiting(&self, catalog: &mut dyn Catalog) -> Result<()> {
        self.review_due.store(false, Relaxed);
        for person in catalog.reviews_waiting()? {
            let review = catalog.review_of(person)?;
            let moves = review.moves();
            catalog.assign_faces(&moves)?;
            catalog.finish_review(person, review.stamp)?;
            let moved: Vec<(Option<String>, usize)> = review
                .rivals
                .iter()
                .map(|rival| (rival.name.clone(), moves.iter().filter(|(_, to)| *to == rival.person).count()))
                .filter(|(_, count)| *count > 0)
                .collect();
            if !moved.is_empty() {
                let mut reviewed = self.reviewed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                reviewed.push(Reviewed { name: review.name, moved });
            }
        }
        Ok(())
    }

    /// Enregistre, à côté de l'original, une copie JPEG en pleine définition
    /// avec la gomme et les retouches appliquées. L'original n'est jamais modifié.
    pub fn export_edited(
        self: &Arc<Self>,
        id: MediaId,
        strokes: &[Stroke],
        smart: bool,
        adjustments: &Adjustments,
    ) -> Result<PathBuf> {
        let edited = self.edited(id, strokes, smart, adjustments)?;
        let (_, copy) = self.beside(id, "retouche", "jpg")?;
        self.images.save_jpeg(&edited, &copy)?;
        self.refresh();
        Ok(copy)
    }

    /// Autres groupes de visages qui ressemblent à `person`, du plus au moins
    /// ressemblant : des candidats à fusionner avec elle.
    pub fn similar_people(&self, person: PersonId) -> Result<Vec<crate::domain::Person>> {
        let catalog = self.catalog()?;
        let named = protected_people(catalog.as_ref())?;
        // Visages isolés compris, pour pouvoir les rattacher d'un clic ; les
        // groupes trop flous restent cachés.
        let mut offered: std::collections::HashMap<PersonId, crate::domain::Person> =
            catalog.mergeable_people()?.into_iter().map(|person| (person.id, person)).collect();
        let similar = Groups::new(catalog.assigned_faces(false)?).similar_to(person, &named);
        Ok(similar.into_iter().filter_map(|id| offered.remove(&id)).collect())
    }

    /// Médias qui correspondent à `query`, les meilleurs d'abord.
    ///
    /// Les prénoms des personnes nommées restreignent aux photos où elles
    /// figurent toutes ; le reste de la requête est une description comparée
    /// aux empreintes des images (calculées à l'indexation, seule la requête
    /// passe dans le modèle).
    pub fn search(&self, query: &str) -> Result<Vec<MediaId>> {
        let catalog = self.catalog()?;
        let named: Vec<_> = catalog
            .people(false)?
            .into_iter()
            .filter_map(|person| Some((person.id, person.name?)))
            .collect();
        let (people, description) = split_people(query, &named);

        // Photos où figurent toutes les personnes citées, les plus récentes d'abord.
        let mut featuring: Option<Vec<MediaId>> = None;
        for person in people {
            let ids = catalog.media_ids(Some(person))?;
            featuring = Some(match featuring {
                None => ids,
                Some(previous) => {
                    let ids: HashSet<MediaId> = ids.into_iter().collect();
                    previous.into_iter().filter(|id| ids.contains(id)).collect()
                }
            });
        }
        // Les photos où la description est écrite en toutes lettres (panneau,
        // étiquette, document) passent devant celles qui lui ressemblent.
        let featured: Option<HashSet<MediaId>> = featuring.as_ref().map(|ids| ids.iter().copied().collect());
        let allowed = |id: MediaId| featured.as_ref().is_none_or(|featured| featured.contains(&id));
        let mut found: Vec<MediaId> =
            written(&catalog.texts()?, &description).into_iter().filter(|id| allowed(*id)).collect();
        let encoder = match &self.readers.text_encoder {
            Some(encoder) if !description.is_empty() => encoder,
            _ if found.is_empty() => return Ok(featuring.unwrap_or_default()),
            _ => return Ok(found),
        };
        let description = encoder.encode(&description)?;
        let alike = self.search_index()?.relevant(&description, SEARCH_LIMIT, allowed);
        let already: HashSet<MediaId> = found.iter().copied().collect();
        found.extend(alike.into_iter().filter(|id| !already.contains(id)));
        Ok(found)
    }

    /// Proximités d'une description avec toute la bibliothèque, pour régler la recherche.
    pub fn search_scores(&self, description: &str) -> Result<Vec<(f32, MediaId)>> {
        let encoder = self.readers.text_encoder.as_ref().context("recherche indisponible")?;
        Ok(self.search_index()?.scored(&encoder.encode(description)?))
    }

    /// Rafales de photos presque identiques, la meilleure de chacune en tête.
    pub fn bursts(&self) -> Result<Vec<Vec<MediaId>>> {
        let (shots, index) = (self.catalog()?.shots()?, self.search_index()?);
        let vectors = index.vectors();
        let alike = |a: MediaId, b: MediaId| {
            let dot = vectors.get(&a).zip(vectors.get(&b)).map(|(a, b)| a.iter().zip(*b).map(|(a, b)| a * b).sum::<f32>());
            dot.is_some_and(|dot| dot >= ALIKE)
        };
        Ok(tidy::bursts(&shots, alike))
    }

    /// Réanalyse ces médias, vignette comprise, sans parcourir les dossiers ; attend la fin.
    /// Pivote ces photos de `quarter_turns` quarts de tour horaires de plus,
    /// puis refait leurs vignettes et analyses. La rotation est écrite dans
    /// le fichier quand son format le permet ; sinon l'index la garde. Rend le
    /// nombre de fichiers écrits.
    pub fn turn(&self, ids: &[MediaId], quarter_turns: u8) -> Result<usize> {
        let mut written = 0;
        {
            // Une indexation en cours écrirait des vignettes à l'ancienne orientation.
            let _turn = self.indexing.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut catalog = self.catalog()?;
            for id in ids {
                // Fichier protégé ou illisible : il reste intact et l'index garde la rotation.
                let in_file = self.images.turn(&catalog.media_path(*id)?, quarter_turns).unwrap_or(false);
                catalog.turn_media(&[*id], quarter_turns, in_file)?;
                written += in_file as usize;
            }
        }
        self.index(Some(Vec::new()))?;
        Ok(written)
    }

    pub fn reindex(&self, ids: &[MediaId]) -> Result<()> {
        self.catalog()?.forget_media(ids)?;
        self.index(Some(Vec::new()))
    }

    /// Copies d'un même fichier, la copie proposée à garder en tête de chaque groupe.
    pub fn copies(&self) -> Result<Vec<Vec<(MediaId, PathBuf)>>> {
        let files = self.catalog()?.files()?;
        Ok(tidy::copies(&files, |path| self.source.fingerprint(path)))
    }

    /// Tout ce qu'on sait de la photo `id` : son fichier, ce que l'appareil
    /// y a inscrit, et ce que l'application y a lu.
    pub fn details(&self, id: MediaId) -> Result<Vec<(String, String)>> {
        let catalog = self.catalog()?;
        let path = catalog.media_path(id)?;
        let name = |path: Option<&std::ffi::OsStr>| path.map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let mut details = vec![
            ("Fichier".to_string(), name(path.file_name())),
            ("Dossier".to_string(), path.parent().map(|dir| dir.display().to_string()).unwrap_or_default()),
        ];
        if let Ok(file) = std::fs::metadata(&path) {
            details.push(("Taille".to_string(), format!("{:.1} Mo", file.len() as f64 / 1e6)));
        }
        details.extend(self.images.details(&path));
        if let Some(shot) = catalog.shot(id)? {
            details.extend(shot.sharpness.map(|sharpness| ("Netteté mesurée".to_string(), format!("{sharpness:.0}"))));
        }
        if let Some(text) = catalog.text(id)? {
            details.push(("Texte lu dans la photo".to_string(), text.replace('\n', " · ")));
        }
        Ok(details)
    }

    /// Photos qui ressemblent le plus à `id`, les plus proches d'abord.
    pub fn similar(&self, id: MediaId) -> Result<Vec<MediaId>> {
        let index = self.search_index()?;
        let vectors = index.vectors();
        let query = vectors.get(&id).context("cette photo n'est pas encore indexée")?;
        let scored = index.scored(query).into_iter().filter(|(score, other)| *other != id && *score >= RESEMBLING);
        Ok(std::iter::once(id).chain(scored.take(SIMILAR_COUNT).map(|(_, other)| other)).collect())
    }

    /// Photos ratées (floues, noires, brûlées), les pires d'abord.
    pub fn failed_shots(&self) -> Result<Vec<MediaId>> {
        Ok(tidy::failed(&self.catalog()?.shots()?))
    }

    /// Index en mémoire, rechargé quand l'indexation a avancé depuis.
    fn search_index(&self) -> Result<Arc<SearchIndex>> {
        let done = self.counts.done.load(Relaxed);
        let mut cached = self.search_index.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((stamp, index)) = cached.as_ref()
            && *stamp == done
        {
            return Ok(index.clone());
        }
        let index = Arc::new(SearchIndex::new(self.catalog()?.embeddings()?));
        *cached = Some((done, index.clone()));
        Ok(index)
    }

    /// Ajoute des dossiers et les indexe en arrière-plan.
    pub fn add_roots(self: &Arc<Self>, roots: Vec<PathBuf>) {
        self.spawn_index(Some(roots));
    }

    /// Ré-indexe en arrière-plan tous les dossiers connus. Rapide quand rien n'a
    /// changé : seuls les fichiers nouveaux ou modifiés sont analysés.
    pub fn refresh(self: &Arc<Self>) {
        self.spawn_index(None);
    }

    /// Indexe `roots` (ou tous les dossiers connus s'il est vide) et attend la
    /// fin : mode sans fenêtre.
    pub fn index_blocking(&self, roots: Vec<PathBuf>) -> Result<()> {
        self.index((!roots.is_empty()).then_some(roots))
    }

    fn spawn_index(self: &Arc<Self>, roots: Option<Vec<PathBuf>>) {
        /// Décompte l'indexation en cours même si elle se termine par une panique.
        struct Active(Arc<Library>);
        impl Drop for Active {
            fn drop(&mut self) {
                self.0.counts.active.fetch_sub(1, Relaxed);
            }
        }
        self.counts.active.fetch_add(1, Relaxed);
        let active = Active(self.clone());
        std::thread::spawn(move || {
            if let Err(err) = active.0.index(roots) {
                eprintln!("indexation : {err:#}");
            }
        });
    }

    fn index(&self, roots: Option<Vec<PathBuf>>) -> Result<()> {
        // Une seule indexation à la fois : les demandes suivantes attendent leur tour.
        let _turn = self.indexing.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut catalog = self.catalog()?;
        let roots = match roots {
            Some(roots) => crate::domain::roots_to_scan(roots, &catalog.roots()?),
            None => catalog.roots()?,
        };
        for root in &roots {
            self.sync_root(catalog.as_mut(), root)?;
        }
        // Les analyseurs qui lisent le fichier passent ensemble, pour ne lire
        // chaque photo qu'une fois par passe : les rapides d'abord, qui font les
        // vignettes, puis les lourds. Ceux qui lisent la vignette viennent après.
        let (on_thumbnails, on_files): (Vec<&dyn Analyzer>, Vec<&dyn Analyzer>) =
            self.readers.analyzers.iter().map(Box::as_ref).filter(|a| a.ready()).partition(|a| a.uses_thumbnail());
        let (heavy, quick): (Vec<&dyn Analyzer>, Vec<&dyn Analyzer>) = on_files.into_iter().partition(|a| a.heavy());
        self.run_on_files(catalog.as_mut(), &quick)?;
        self.run_on_files(catalog.as_mut(), &heavy)?;
        for analyzer in on_thumbnails {
            self.run_on_thumbnails(catalog.as_mut(), analyzer)?;
        }
        group_faces(catalog.as_mut())?;
        merge_lookalikes(catalog.as_mut())?;
        // Les nouveaux visages des personnes déjà corrigées suivent la même règle.
        catalog.review_corrected()?;
        self.review_waiting(catalog.as_mut())?;
        let in_service: Vec<&str> = self.readers.analyzers.iter().map(|analyzer| analyzer.name()).collect();
        catalog.prune(&in_service)
    }

    /// Met le catalogue en accord avec le contenu du dossier, sans ouvrir de fichier.
    fn sync_root(&self, catalog: &mut dyn Catalog, root: &Path) -> Result<()> {
        // Dossier inaccessible : on ne touche à rien, surtout pas au marquage « absent ».
        let Some(found) = self.source.list(root) else { return Ok(()) };
        let root_id = catalog.root_id(root)?;
        let mut known = catalog.stamps(root_id)?;
        let changed: Vec<FoundFile> = found
            .into_iter()
            .filter(|file| known.remove(&file.rel_path) != Some(file.stamp))
            .collect();
        // Ce qui reste dans `known` n'a pas été revu sur le disque.
        let missing: Vec<String> = known.into_keys().collect();
        catalog.apply_scan(root_id, &changed, &missing)
    }

    /// Fait passer sur chaque média tous les analyseurs de fichier qui ne
    /// l'ont pas encore traité.
    fn run_on_files(&self, catalog: &mut dyn Catalog, analyzers: &[&dyn Analyzer]) -> Result<()> {
        // Média -> analyseurs en attente pour lui.
        let mut work: BTreeMap<MediaId, (Media, Vec<usize>)> = BTreeMap::new();
        for (i, analyzer) in analyzers.iter().enumerate() {
            for media in catalog.pending(analyzer.name(), analyzer.version())? {
                work.entry(media.id).or_insert_with(|| (media, Vec::new())).1.push(i);
            }
        }
        let work: Vec<(Media, Vec<usize>)> = work.into_values().collect();
        self.counts.todo.fetch_add(work.len(), Relaxed);
        for (n, batch) in work.chunks(BATCH).enumerate() {
            // Calcul en parallèle, écriture d'un lot à la fois. Un fichier
            // inaccessible (disque débranché) reste en attente.
            let results: Vec<(usize, MediaId, Vec<Finding>)> = batch
                .par_iter()
                .filter(|(media, _)| self.source.is_available(&media.path))
                .flat_map_iter(|(media, pending)| {
                    pending.iter().map(move |&i| {
                        // Un fichier qui fait planter un décodeur ne doit pas
                        // arrêter l'indexation ni être réessayé sans fin : il
                        // est tenu pour analysé, sans résultat.
                        let analysed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analyzers[i].analyze(media)));
                        let findings = analysed.unwrap_or_else(|_| {
                            eprintln!("analyse « {} » de {} abandonnée", analyzers[i].name(), media.path.display());
                            Vec::new()
                        });
                        (i, media.id, findings)
                    })
                })
                .collect();
            let mut by_analyzer: Vec<Vec<(MediaId, Vec<Finding>)>> =
                analyzers.iter().map(|_| Vec::new()).collect();
            // Un échec technique n'est pas enregistré : le média reste en attente.
            for (i, id, findings) in results {
                if !failed(&findings) {
                    by_analyzer[i].push((id, findings));
                }
            }
            for (analyzer, results) in analyzers.iter().zip(by_analyzer) {
                if !results.is_empty() {
                    catalog.record(analyzer.name(), analyzer.version(), results)?;
                }
            }
            self.counts.done.fetch_add(batch.len(), Relaxed);
            // Les personnes apparaissent au fil de l'indexation, pas seulement à la fin.
            if n % GROUP_EVERY == GROUP_EVERY - 1 {
                group_faces(catalog)?;
            }
            if self.review_due.load(Relaxed) {
                self.review_waiting(catalog)?;
            }
        }
        Ok(())
    }

    /// Fait passer un analyseur sur les vignettes des médias qu'il n'a pas
    /// encore traités. Un média sans vignette reste en attente.
    fn run_on_thumbnails(&self, catalog: &mut dyn Catalog, analyzer: &dyn Analyzer) -> Result<()> {
        let (name, version) = (analyzer.name(), analyzer.version());
        let pending = catalog.pending(name, version)?;
        self.counts.todo.fetch_add(pending.len(), Relaxed);
        let mut pending = pending.into_iter();
        loop {
            let mut batch: Vec<Media> = pending.by_ref().take(BATCH).collect();
            if batch.is_empty() {
                return Ok(());
            }
            let size = batch.len();
            for media in &mut batch {
                media.thumbnail = catalog.thumbnail(media.id)?;
            }
            batch.retain(|media| media.thumbnail.is_some());
            let findings = analyzer.analyze_batch(&batch);
            let results: Vec<_> = batch
                .iter()
                .map(|media| media.id)
                .zip(findings)
                .filter(|(_, findings)| !failed(findings))
                .collect();
            catalog.record(name, version, results)?;
            self.counts.done.fetch_add(size, Relaxed);
            if self.review_due.load(Relaxed) {
                self.review_waiting(catalog)?;
            }
        }
    }
}

/// Rattache chaque nouveau visage à la personne qui lui ressemble le plus, ou
/// crée une nouvelle personne.
fn group_faces(catalog: &mut dyn Catalog) -> Result<()> {
    let unassigned = catalog.unassigned_faces()?;
    if unassigned.is_empty() {
        return Ok(());
    }
    // Corbeille comprise : un nouveau visage d'une personne écartée la rejoint
    // au lieu d'être proposé à nouveau.
    let mut groups = Groups::new(catalog.assigned_faces(true)?);
    let mut assignments = Vec::with_capacity(unassigned.len());
    for (id, face) in unassigned {
        let person = match groups.closest(&face) {
            Some(person) => person,
            None => catalog.create_person()?,
        };
        groups.add(person, face);
        assignments.push((id, person));
    }
    catalog.assign_faces(&assignments)
}

fn failed(findings: &[Finding]) -> bool {
    findings.iter().any(|finding| matches!(finding, Finding::Failed))
}

/// Personnes à ne jamais fondre dans une autre, voir [`Catalog::protected_people`].
fn protected_people(catalog: &dyn Catalog) -> Result<HashSet<PersonId>> {
    Ok(catalog.protected_people()?.into_iter().collect())
}

/// Fusionne les groupes de visages quasi identiques.
fn merge_lookalikes(catalog: &mut dyn Catalog) -> Result<()> {
    let named = protected_people(catalog)?;
    for (absorbed, kept) in Groups::new(catalog.assigned_faces(false)?).merges(&named) {
        catalog.merge_persons(absorbed, kept, false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::sqlite::SqliteCatalog;
    use std::path::Path;

    /// Tous les ports à la fois : un disque imaginaire, et des outils qui ne
    /// servent pas dans ces essais.
    #[derive(Default)]
    struct Fake {
        /// Fichiers présents sur le disque imaginaire.
        present: Mutex<HashSet<PathBuf>>,
        /// Fichiers que la corbeille refuse.
        stuck: HashSet<PathBuf>,
    }

    impl MediaSource for Arc<Fake> {
        fn list(&self, _: &Path) -> Option<Vec<FoundFile>> {
            None
        }
        fn is_available(&self, path: &Path) -> bool {
            self.present.lock().unwrap().contains(path)
        }
        fn trash(&self, path: &Path) -> Result<()> {
            anyhow::ensure!(!self.stuck.contains(path), "fichier verrouillé");
            self.present.lock().unwrap().remove(path);
            Ok(())
        }
        fn copy(&self, _: &Path, to: &Path) -> Result<()> {
            self.create(to, &[])
        }
        fn create(&self, path: &Path, _: &[u8]) -> Result<()> {
            anyhow::ensure!(self.present.lock().unwrap().insert(path.to_path_buf()), "fichier écrasé : {}", path.display());
            Ok(())
        }
        fn fingerprint(&self, _: &Path) -> Option<[u8; 32]> {
            None
        }
    }

    impl ImageFiles for Arc<Fake> {
        fn load(&self, _: &Path, _: u32) -> Result<Picture> {
            unimplemented!()
        }
        fn details(&self, _: &Path) -> Vec<(String, String)> {
            Vec::new()
        }
        fn turn(&self, _: &Path, _: u8) -> Result<bool> {
            Ok(false)
        }
        fn save_jpeg(&self, _: &Picture, path: &Path) -> Result<()> {
            self.save_png(&Picture { width: 0, height: 0, rgba: Vec::new() }, path)
        }
        fn save_png(&self, _: &Picture, path: &Path) -> Result<()> {
            anyhow::ensure!(self.present.lock().unwrap().insert(path.to_path_buf()), "fichier écrasé : {}", path.display());
            Ok(())
        }
        fn save_parallax(&self, picture: &Picture, _: &DepthMap, _: &str, path: &Path) -> Result<()> {
            self.save_png(picture, path)
        }
    }

    impl DepthEstimator for Fake {
        fn depth(&self, _: &Path, _: &Picture) -> Result<DepthMap> {
            unimplemented!()
        }
    }
    impl SubjectCutter for Fake {
        fn subject(&self, _: &Path, _: &Picture) -> Result<Mask> {
            unimplemented!()
        }
    }
    impl ObjectPicker for Fake {
        fn pick(&self, _: &[&str], _: &Picture, _: &[Click]) -> Result<Mask> {
            unimplemented!()
        }
        fn refine(&self, _: &[&str], _: &Picture, _: &Mask) -> Result<Mask> {
            unimplemented!()
        }
    }
    impl Upscaler for Fake {
        fn factor(&self, _: &Path) -> Result<usize> {
            unimplemented!()
        }
        fn upscale(&self, _: &Path, _: &Picture, _: &(dyn Fn(f32) + Sync)) -> Result<Picture> {
            unimplemented!()
        }
    }
    impl Inpainter for Fake {
        fn fill(&self, _: &Path, _: &Picture, _: &[bool]) -> Result<Picture> {
            unimplemented!()
        }
    }
    impl Stylizer for Fake {
        fn stylize(&self, _: &Path, _: &Picture) -> Result<Picture> {
            unimplemented!()
        }
    }
    impl AvatarPainter for Fake {
        fn paint(&self, _: &[&str], _: &Picture, _: &str, _: u64, _: &(dyn Fn(f32) -> bool + Sync)) -> Result<Picture> {
            unimplemented!()
        }
    }
    impl ModelStore for Fake {
        fn packs(&self) -> Vec<ModelPack> {
            Vec::new()
        }
        fn set_sources(&self, _: Vec<String>) {}
        fn download(&self, _: &str) -> Result<()> {
            unimplemented!()
        }
        fn delete(&self, _: &str) -> Result<()> {
            unimplemented!()
        }
    }
    impl Preferences for Fake {
        fn locations(&self) -> Locations {
            unimplemented!()
        }
        fn model_choice(&self, _: &str) -> Option<String> {
            None
        }
        fn set_model_choice(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn model_sources(&self) -> Vec<String> {
            Vec::new()
        }
        fn set_model_sources(&self, _: &[String]) -> Result<()> {
            Ok(())
        }
        fn set_location(&self, _: Location, _: &Path) -> Result<()> {
            Ok(())
        }
    }

    /// Une bibliothèque de deux photos, `a.jpg` et `b.jpg`, sur le disque `disk`.
    /// Rend aussi le fichier de son index, à effacer en fin d'essai.
    fn library(name: &str, disk: Fake) -> (Arc<Library>, Arc<Fake>, PathBuf) {
        let index = std::env::temp_dir().join(format!("photodex-essai-{}-{name}.db", std::process::id()));
        std::fs::remove_file(&index).ok();
        drop(SqliteCatalog::open(&index).unwrap());
        rusqlite::Connection::open(&index)
            .unwrap()
            .execute_batch(
                "INSERT INTO roots(id, path) VALUES (1, '/photos');
                 INSERT INTO media(id, root_id, rel_path, kind, size, mtime, taken_at) VALUES
                 (1, 1, 'a.jpg', 0, 1, 1, '2024-01-01 00:00:00'), (2, 1, 'b.jpg', 0, 1, 1, '2024-01-02 00:00:00');",
            )
            .unwrap();
        let disk = Arc::new(disk);
        let kept = index.clone();
        disk.present.lock().unwrap().extend(["/photos/a.jpg".into(), "/photos/b.jpg".into()]);
        let library = Library::new(
            Box::new(move || Ok(Box::new(SqliteCatalog::open(&index)?) as Box<dyn Catalog>)),
            Box::new(disk.clone()),
            Box::new(disk.clone()),
            Readers { analyzers: Vec::new(), text_encoder: None, image_encoder: None, face_reader: None },
            Studio {
                depth: Box::new(Fake::default()),
                cutter: Box::new(Fake::default()),
                picker: Box::new(Fake::default()),
                upscaler: Box::new(Fake::default()),
                inpainter: Box::new(Fake::default()),
                stylizer: Box::new(Fake::default()),
                painter: Box::new(Fake::default()),
            },
            Box::new(Fake::default()),
            Box::new(Fake::default()),
        );
        (library, disk, kept)
    }

    fn picture() -> (Picture, Mask) {
        (Picture { width: 1, height: 1, rgba: vec![0; 4] }, Mask { width: 1, height: 1, values: vec![255] })
    }

    #[test]
    fn a_copy_never_takes_the_place_of_a_file_already_there() {
        let (library, disk, index) = library("copies", Fake::default());
        let (picture, mask) = picture();
        let first = library.export_cutout(1, &picture, &mask).unwrap();
        let second = library.export_cutout(1, &picture, &mask).unwrap();
        assert_eq!(first, Path::new("/photos/a_detoure.png"));
        assert_eq!(second, Path::new("/photos/a_detoure2.png"));
        // L'original est toujours là, et rien n'a été écrasé.
        assert!(disk.is_available(Path::new("/photos/a.jpg")));
        std::fs::remove_file(index).ok();
    }

    #[test]
    fn a_correction_takes_the_lookalikes_along() {
        let (library, _, index) = library("reexamen", Fake::default());
        let mut catalog = library.catalog().unwrap();
        let paulette = catalog.create_person().unwrap();
        let mut face = |media, x: f32, embedding: [f32; 2]| {
            let face = crate::domain::Face { bounds: [x, 0.0, 0.1, 0.1], embedding: embedding.to_vec(), crop: vec![] };
            let id = catalog.add_face(media, &face).unwrap();
            catalog.assign_faces(&[(id, paulette)]).unwrap();
            id
        };
        let (zoe, _) = (face(1, 0.0, [0.0, 1.0]), face(1, 0.5, [1.0, 0.0]));
        let (lookalike, _) = (face(2, 0.0, [0.1, 0.995]), face(2, 0.5, [1.0, 0.0]));
        catalog.name_person(paulette, "Paulette").unwrap();

        library.name_face(zoe, "Zoé").unwrap();
        library.review().unwrap();

        let reviewed = library.take_reviewed();
        assert_eq!(reviewed.len(), 1);
        assert_eq!(reviewed[0].name.as_deref(), Some("Paulette"));
        assert_eq!(reviewed[0].moved, [(Some("Zoé".to_string()), 1)]);
        let names = |media| -> Vec<(i64, Option<String>)> {
            catalog.faces_in(media).unwrap().into_iter().map(|tag| (tag.id, tag.name)).collect()
        };
        assert!(names(2).contains(&(lookalike, Some("Zoé".into()))));
        assert_eq!(names(1).iter().filter(|(_, name)| name.as_deref() == Some("Paulette")).count(), 1);
        assert!(catalog.reviews_waiting().unwrap().is_empty());
        // Un second passage ne trouve plus rien à déplacer.
        catalog.review_corrected().unwrap();
        library.review().unwrap();
        assert!(library.take_reviewed().is_empty());
        std::fs::remove_file(index).ok();
    }

    #[test]
    fn a_lone_face_is_offered_and_confirmed_when_merged() {
        let (library, _, index) = library("isoles", Fake::default());
        let mut catalog = library.catalog().unwrap();
        let mut person = |faces: &[(MediaId, [f32; 2])]| {
            let person = catalog.create_person().unwrap();
            for (media, embedding) in faces {
                let face = crate::domain::Face { bounds: [0.0, 0.0, 0.1, 0.1], embedding: embedding.to_vec(), crop: vec![] };
                let id = catalog.add_face(*media, &face).unwrap();
                catalog.assign_faces(&[(id, person)]).unwrap();
            }
            person
        };
        let group = person(&[(1, [1.0, 0.0]), (2, [1.0, 0.0])]);
        let lone = person(&[(1, [0.9, 0.436])]);
        let stranger = person(&[(2, [0.0, 1.0])]);

        let offered: Vec<PersonId> = library.similar_people(group).unwrap().into_iter().map(|person| person.id).collect();
        assert!(offered.contains(&lone) && !offered.contains(&stranger));
        assert!(catalog.confirmed_faces().unwrap().is_empty());
        catalog.merge_persons(lone, group, true).unwrap();
        let confirmed: Vec<PersonId> = catalog.confirmed_faces().unwrap().into_iter().map(|(person, _)| person).collect();
        assert_eq!(confirmed, [group]);
        std::fs::remove_file(index).ok();
    }

    #[test]
    fn pasting_beside_a_photo_never_overwrites_and_skips_other_files() {
        let (library, disk, index) = library("coller", Fake::default());
        let sources = ["/ailleurs/a.jpg", "/ailleurs/notes.txt", "/ailleurs/film.MP4"].map(PathBuf::from);
        let (pasted, failure) = library.paste_files(&sources, 2);
        assert!(failure.is_none());
        assert_eq!(pasted, [PathBuf::from("/photos/a (2).jpg"), PathBuf::from("/photos/film.MP4")]);
        let image = library.paste_image(&[], "png", 1).unwrap();
        assert_eq!(image, Path::new("/photos/Image collée.png"));
        assert_eq!(library.paste_image(&[], "png", 1).unwrap(), Path::new("/photos/Image collée (2).png"));
        assert!(disk.is_available(Path::new("/photos/a.jpg")));
        std::fs::remove_file(index).ok();
    }

    #[test]
    fn only_the_photos_really_trashed_leave_the_library() {
        let stuck = Fake { stuck: HashSet::from(["/photos/b.jpg".into()]), ..Fake::default() };
        let (library, disk, index) = library("corbeille", stuck);
        let (gone, failure) = library.trash_media(&[1, 2]);
        assert_eq!(gone, vec![1]);
        assert!(failure.is_some());
        assert_eq!(library.catalog().unwrap().media_ids(None).unwrap(), vec![2]);
        assert!(!disk.is_available(Path::new("/photos/a.jpg")) && disk.is_available(Path::new("/photos/b.jpg")));
        std::fs::remove_file(index).ok();
    }
}
