//! Cas d'usage de la bibliothèque. Ne dépend que du domaine et de ses ports.

use crate::domain::cutout::{self, Click, Mask};
use crate::domain::faces::Groups;
use crate::domain::parallax::DepthMap;
use crate::domain::edit::{self, Adjustments, Stroke};
use crate::domain::ports::{
    Analyzer, AvatarPainter, ImageEncoder, Catalog, DepthEstimator, Stylizer, FaceReader, Inpainter, ObjectPicker, SubjectCutter, Upscaler, ImageFiles, Location, Locations, Machine, MediaSource, ModelPack,
    ModelState, ModelStore, Preferences, TextEncoder,
};
use crate::domain::search::{SearchIndex, split_people, written};
use crate::domain::avatar::{self, Kind, Looks};
use crate::domain::tidy;
use crate::domain::{Finding, FoundFile, Media, MediaId, PersonId, Picture};
use anyhow::{Context as _, Result, ensure};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const BATCH: usize = 64;
/// Nombre de lots entre deux regroupements de visages.
const GROUP_EVERY: usize = 5;
/// Nombre de résultats renvoyés par une recherche.
const SEARCH_LIMIT: usize = 300;
/// Taille maximale d'une photo agrandie, en points : au-delà, mémoire et durée explosent.
/// Dossier des modèles d'avatar qui peignent d'après une consigne.
const PAINTED: &str = "avatar/";
/// Proximité minimale et nombre de photos montrées comme ressemblantes.
const RESEMBLING: f32 = 0.6;
const SIMILAR_COUNT: usize = 120;
/// Proximité des empreintes au-delà de laquelle deux photos prises coup sur
/// coup montrent la même scène.
const ALIKE: f32 = 0.9;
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

pub struct Library {
    open_catalog: CatalogFactory,
    source: Box<dyn MediaSource>,
    analyzers: Vec<Box<dyn Analyzer>>,
    text_encoder: Option<Box<dyn TextEncoder>>,
    images: Box<dyn ImageFiles>,
    face_reader: Option<Box<dyn FaceReader>>,
    depth: Box<dyn DepthEstimator>,
    cutter: Box<dyn SubjectCutter>,
    picker: Box<dyn ObjectPicker>,
    upscaler: Box<dyn Upscaler>,
    inpainter: Box<dyn Inpainter>,
    stylizer: Box<dyn Stylizer>,
    image_encoder: Option<Box<dyn ImageEncoder>>,
    painter: Box<dyn AvatarPainter>,
    /// Avancement, de 0 à 1, du long calcul en cours (agrandissement).
    task: Mutex<Option<f32>>,
    /// Numéro du dernier avatar demandé : un dessin plus ancien s'interrompt.
    avatar_run: std::sync::atomic::AtomicU64,
    models: Box<dyn ModelStore>,
    preferences: Box<dyn Preferences>,
    /// Puissance du poste, une fois mesurée.
    machine: std::sync::OnceLock<Machine>,
    /// Index de recherche et valeur de `done` au moment où il a été chargé.
    search_index: Mutex<Option<(usize, Arc<SearchIndex>)>>,
    indexing: Mutex<()>,
    todo: AtomicUsize,
    done: AtomicUsize,
    active: AtomicUsize,
}

impl Library {
    #[expect(clippy::too_many_arguments, reason = "un paramètre par port : c'est la composition")]
    pub fn new(
        open_catalog: CatalogFactory,
        source: Box<dyn MediaSource>,
        analyzers: Vec<Box<dyn Analyzer>>,
        text_encoder: Option<Box<dyn TextEncoder>>,
        images: Box<dyn ImageFiles>,
        face_reader: Option<Box<dyn FaceReader>>,
        depth: Box<dyn DepthEstimator>,
        cutter: Box<dyn SubjectCutter>,
        picker: Box<dyn ObjectPicker>,
        upscaler: Box<dyn Upscaler>,
        inpainter: Box<dyn Inpainter>,
        stylizer: Box<dyn Stylizer>,
        image_encoder: Option<Box<dyn ImageEncoder>>,
        painter: Box<dyn AvatarPainter>,
        models: Box<dyn ModelStore>,
        preferences: Box<dyn Preferences>,
    ) -> Arc<Self> {
        Arc::new(Self {
            open_catalog,
            source,
            analyzers,
            text_encoder,
            images,
            face_reader,
            depth,
            cutter,
            picker,
            upscaler,
            inpainter,
            stylizer,
            image_encoder,
            painter,
            task: Mutex::new(None),
            avatar_run: std::sync::atomic::AtomicU64::new(0),
            models,
            preferences,
            machine: std::sync::OnceLock::new(),
            search_index: Mutex::new(None),
            indexing: Mutex::new(()),
            todo: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
        })
    }

    pub fn catalog(&self) -> Result<Box<dyn Catalog>> {
        (self.open_catalog)()
    }

    pub fn progress(&self) -> Progress {
        Progress {
            todo: self.todo.load(Relaxed),
            done: self.done.load(Relaxed),
            active: self.active.load(Relaxed),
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
        self.depth.depth(Path::new(self.model_files("depth")?[0]), picture)
    }

    /// Sujet principal de `picture`.
    pub fn cut_subject(&self, picture: &Picture) -> Result<Mask> {
        let subject = self.cutter.subject(Path::new(self.model_files("cutout")?[0]), picture)?;
        // Le modèle d'affinage vient avec la sélection au clic : sans lui, le
        // contour reste tel quel.
        match self.model_files("select") {
            Ok(files) => self.picker.refine(&files, picture, &subject),
            Err(_) => Ok(subject),
        }
    }

    /// `mask` aux bords affinés d'après la photo : cheveux, contours flous.
    pub fn refine_mask(&self, picture: &Picture, mask: &Mask) -> Result<Mask> {
        self.picker.refine(&self.model_files("select")?, picture, mask)
    }

    /// Objet de `picture` que désignent les clics, bords affinés.
    pub fn pick_object(&self, picture: &Picture, clicks: &[Click]) -> Result<Mask> {
        self.picker.pick(&self.model_files("select")?, picture, clicks)
    }

    /// `picture` après passage de la gomme. `smart` : par le modèle, qui
    /// réinvente le fond ; sinon par simple étalement des alentours.
    pub fn erase(&self, picture: &Picture, strokes: &[Stroke], smart: bool) -> Result<Picture> {
        if !smart || strokes.is_empty() {
            return Ok(edit::erase(picture, strokes));
        }
        let files = self.model_files("erase")?;
        // Un trait à la fois : le modèle travaille sur la zone qui entoure le
        // trou, et deux trous éloignés lui feraient voir toute la photo de loin.
        let mut erased = self.inpainter.fill(
            Path::new(files[0]),
            picture,
            &edit::hole(picture.width, picture.height, &strokes[..1]),
        )?;
        for stroke in &strokes[1..] {
            let hole = edit::hole(erased.width, erased.height, std::slice::from_ref(stroke));
            erased = self.inpainter.fill(Path::new(files[0]), &erased, &hole)?;
        }
        Ok(erased)
    }

    /// La photo d'origine en pleine résolution, gomme et retouches appliquées.
    fn edited(&self, id: MediaId, strokes: &[Stroke], smart: bool, adjustments: &Adjustments) -> Result<Picture> {
        let original = self.images.load(&self.catalog()?.media_path(id)?, u32::MAX)?;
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
        let files = self.model_files("upscale")?;
        let model = Path::new(files[0]);
        let factor = self.upscaler.factor(model)?;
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
        let upscaled = self.upscaler.upscale(model, &picture, &|progress| set(Some(progress)));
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
        let path = (1..)
            .map(|n| match n {
                1 => original.with_file_name(format!("{stem}_{suffix}.{extension}")),
                n => original.with_file_name(format!("{stem}_{suffix}{n}.{extension}")),
            })
            .find(|path| !self.source.is_available(path))
            .expect("la suite des noms est infinie");
        Ok((stem, path))
    }

    /// Vrai si le style d'avatar retenu donne une autre proposition à chaque essai.
    pub fn avatar_varies(&self) -> bool {
        self.model_files("avatar").is_ok_and(|files| files[0].starts_with(PAINTED))
    }

    /// Ce que le lecteur d'images voit de la personne du portrait : âge et
    /// sexe apparents, cheveux, peau, lunettes, barbe.
    fn looks(&self, portrait: &Picture) -> Result<Looks> {
        let (images, texts) = (self.image_encoder.as_ref(), self.text_encoder.as_ref());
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
        let files = self.model_files("avatar")?;
        if !files[0].starts_with(PAINTED) {
            return Ok((self.stylizer.stylize(Path::new(files[0]), &portrait)?, None));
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
        let painted = self.painter.paint(&files, &portrait, &instruction, attempt, &|progress| {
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

    /// Fait recalculer les résultats d'un analyseur pour toute la bibliothèque.
    pub fn recompute(self: &Arc<Self>, analyzer: &str) -> Result<()> {
        self.catalog()?.forget_analysis(analyzer)?;
        self.refresh();
        Ok(())
    }

    /// Image d'un média pour la visionneuse, réduite à `max_side` pixels de côté.
    pub fn picture(&self, id: MediaId, max_side: u32) -> Result<Picture> {
        self.images.load(&self.catalog()?.media_path(id)?, max_side)
    }

    /// Enregistre et nomme un visage que l'utilisateur a entouré à la main
    /// (`bounds` en fractions de l'image).
    pub fn tag_face(&self, media: MediaId, bounds: [f32; 4], name: &str) -> Result<()> {
        let reader = self.face_reader.as_ref().context("les modèles de visages sont absents")?;
        let mut catalog = self.catalog()?;
        // Un visage déjà connu à cet endroit (par exemple d'une personne mise à
        // la corbeille, donc sans cadre) est nommé tel quel, avec tout son groupe.
        let id = match catalog.face_at(media, bounds)? {
            Some(known) => known,
            None => catalog.add_face(media, &reader.face_in(&catalog.media_path(media)?, bounds)?)?,
        };
        catalog.name_face(id, name)?;
        // Les groupes d'inconnus qui lui ressemblent nettement le rejoignent.
        merge_lookalikes(catalog.as_mut())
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
        let original = self.catalog()?.media_path(id)?;
        let edited = self.edited(id, strokes, smart, adjustments)?;
        let stem = original.file_stem().unwrap_or_default().to_string_lossy();
        let copy = (1..)
            .map(|n| match n {
                1 => original.with_file_name(format!("{stem}_retouche.jpg")),
                n => original.with_file_name(format!("{stem}_retouche{n}.jpg")),
            })
            .find(|path| !self.source.is_available(path))
            .expect("la suite des noms est infinie");
        self.images.save_jpeg(&edited, &copy)?;
        self.refresh();
        Ok(copy)
    }

    /// Autres groupes de visages qui ressemblent à `person`, du plus au moins
    /// ressemblant : des candidats à fusionner avec elle.
    pub fn similar_people(&self, person: PersonId) -> Result<Vec<PersonId>> {
        let catalog = self.catalog()?;
        let named = protected_people(catalog.as_ref())?;
        // Seulement des personnes proposées dans le bandeau : pas les groupes
        // cachés parce que trop flous.
        let shown: HashSet<PersonId> = catalog.people(false)?.into_iter().map(|p| p.id).collect();
        let mut similar = Groups::new(catalog.assigned_faces(false)?).similar_to(person, &named);
        similar.retain(|id| shown.contains(id));
        Ok(similar)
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
        let encoder = match &self.text_encoder {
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
        let encoder = self.text_encoder.as_ref().context("recherche indisponible")?;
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
        if let Some(shot) = catalog.shots()?.into_iter().find(|shot| shot.id == id) {
            details.extend(shot.sharpness.map(|sharpness| ("Netteté mesurée".to_string(), format!("{sharpness:.0}"))));
        }
        if let Some((_, text)) = catalog.texts()?.into_iter().find(|(other, _)| *other == id) {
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
        let done = self.done.load(Relaxed);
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
                self.0.active.fetch_sub(1, Relaxed);
            }
        }
        self.active.fetch_add(1, Relaxed);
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
            Some(roots) => roots,
            None => catalog.roots()?,
        };
        for root in &roots {
            self.sync_root(catalog.as_mut(), root)?;
        }
        // Les analyseurs qui lisent le fichier passent ensemble, pour ne lire
        // chaque photo qu'une fois ; ceux qui lisent la vignette viennent après.
        let (on_thumbnails, on_files): (Vec<&dyn Analyzer>, Vec<&dyn Analyzer>) =
            self.analyzers.iter().map(Box::as_ref).filter(|a| a.ready()).partition(|a| a.uses_thumbnail());
        self.run_on_files(catalog.as_mut(), &on_files)?;
        for analyzer in on_thumbnails {
            self.run_on_thumbnails(catalog.as_mut(), analyzer)?;
        }
        group_faces(catalog.as_mut())?;
        merge_lookalikes(catalog.as_mut())?;
        let in_service: Vec<&str> = self.analyzers.iter().map(|analyzer| analyzer.name()).collect();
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
        self.todo.fetch_add(work.len(), Relaxed);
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
            self.done.fetch_add(batch.len(), Relaxed);
            // Les personnes apparaissent au fil de l'indexation, pas seulement à la fin.
            if n % GROUP_EVERY == GROUP_EVERY - 1 {
                group_faces(catalog)?;
            }
        }
        Ok(())
    }

    /// Fait passer un analyseur sur les vignettes des médias qu'il n'a pas
    /// encore traités. Un média sans vignette reste en attente.
    fn run_on_thumbnails(&self, catalog: &mut dyn Catalog, analyzer: &dyn Analyzer) -> Result<()> {
        let (name, version) = (analyzer.name(), analyzer.version());
        let pending = catalog.pending(name, version)?;
        self.todo.fetch_add(pending.len(), Relaxed);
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
            self.done.fetch_add(size, Relaxed);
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
