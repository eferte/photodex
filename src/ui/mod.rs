//! Interface GPUI : adaptateur « pilotant » qui ne parle qu'à [`Library`].

mod avatar;
mod button;
mod chooser;
mod clipboard;
mod cutout;
mod editor;
mod icons;
mod keepsakes;
mod keyboard;
mod lens;
mod menu;
mod palette;
mod parallax;
mod question;
mod people;
mod scope;
mod scroll;
mod selection;
mod settings;
mod text_input;
mod thumbs;
mod timeline;
mod viewer;
mod words;

use palette::{BACKGROUND, CARD, FOCUS, MUTED, SOFT, TEXT};
use button::{button, Look};
use crate::app::{Library, Progress};
use crate::domain::ports::{Catalog, ModelPack};
use crate::domain::{MediaId, Person, PersonId};
use gpui::{
    Context, FocusHandle, KeyDownEvent, ObjectFit, PathPromptOptions, Pixels, ScrollHandle,
    UniformListScrollHandle,
    Window, div, img, prelude::*, px, rgb, uniform_list,
};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};
use icons::icon_button;
use text_input::{KeyOutcome, TextInput, typing};
use thumbs::{Source, ThumbCache};

/// Largeur visée d'une vignette quand le nombre de colonnes est automatique.
/// Écart minimal entre deux relectures du catalogue pendant une indexation.
const RELOAD_EVERY: Duration = Duration::from_secs(3);
const AUTO_CELL: f32 = 180.0;
const MAX_COLUMNS: usize = 24;
/// Réglage où est gardé le nombre de colonnes choisi.
const COLUMNS_SETTING: &str = "grid.columns";

pub use icons::Assets;

pub struct Gallery {
    library: Arc<Library>,
    catalog: Box<dyn Catalog>,
    /// Médias affichés, dans l'ordre de la grille.
    ids: Vec<MediaId>,
    thumbs: ThumbCache,
    progress: Progress,
    /// L'indexation a avancé depuis la dernière relecture du catalogue.
    stale: bool,
    reloaded: Instant,
    grid: Grid,
    people: People,
    search: Search,
    picks: Picks,
    albums: Albums,
    keepsakes: keepsakes::Keepsakes,
    timeline: Timeline,
    viewer: viewer::Viewer,
    /// Panneau de réglages, quand il est ouvert.
    settings: Option<settings::Settings>,
    /// État des modèles d'IA, pour le bandeau de téléchargement et les réglages.
    packs: Vec<ModelPack>,
    /// Fenêtre de choix d'un modèle, quand une fonction en demande un.
    chooser: Option<chooser::Chooser>,
    /// Question posée avant un geste qui ferait perdre quelque chose.
    question: Option<question::Question>,
    menu: Option<menu::PhotoMenu>,
    /// Dernier message à lire en haut de la fenêtre.
    notice: Option<String>,
    /// Vrai si ce message annonce une correction de visages, qu'on peut annuler.
    undo_offered: bool,
    /// Tri en cours de la grille, et place de chaque photo dans les rafales.
    scope: scope::Scope,
    marks: std::collections::HashMap<MediaId, scope::Mark>,
    /// Rafales ou copies affichées, d'où viennent `marks`.
    groups: Vec<Vec<MediaId>>,
    /// Chemin complet de chaque fichier, dans le tri des copies.
    paths: std::collections::HashMap<MediaId, gpui::SharedString>,
    favourites: HashSet<MediaId>,
    /// Défilement des fenêtres par-dessus (réglages, choix d'un modèle), du
    /// panneau d'informations et du panneau de retouche.
    dialog_scroll: gpui::ScrollHandle,
    info_scroll: gpui::ScrollHandle,
    editor_scroll: gpui::ScrollHandle,
}

/// Zone des vignettes : une seule étape de tabulation, les flèches y
/// déplacent le curseur.
struct Grid {
    focus: FocusHandle,
    /// Rang, dans `ids`, de la vignette sous le curseur du clavier.
    cursor: usize,
    scroll: UniformListScrollHandle,
    /// Colonnes choisies par l'utilisateur ; `None` = selon la largeur de la fenêtre.
    columns: Option<usize>,
    /// Colonnes et côté des vignettes au dernier rendu.
    layout: (usize, Pixels),
    cursor_bounds: menu::CursorBounds,
}

/// Bandeau des personnes ; au clavier, même principe que la zone des vignettes.
struct People {
    list: Vec<Person>,
    /// Vrai quand le bandeau montre les personnes écartées.
    trash_view: bool,
    /// Nombre de personnes écartées.
    trashed: usize,
    /// Nombre de fusions de personnes qu'on peut encore annuler.
    undoable: usize,
    /// Portrait survolé par la souris, montré en grand.
    hovered: Option<i64>,
    portraits: ThumbCache,
    /// Personne dont on filtre les photos.
    selected: Option<PersonId>,
    name: TextInput,
    /// Groupes qui ressemblent à la personne sélectionnée, à fusionner d'un clic.
    lookalikes: Vec<Person>,
    focus: FocusHandle,
    cursor: usize,
    scroll: ScrollHandle,
    /// Première et dernière correction de visage qui attendent un réexamen.
    corrected: Option<(Instant, Instant)>,
    /// Vrai si des visages semblables ont suivi la dernière correction.
    followed: bool,
    /// Vrai pendant qu'un réexamen tourne.
    reviewing: bool,
    /// Vérification des visages d'une personne, quand elle est ouverte.
    check: Option<people::check::FaceCheck>,
    /// Écran des visages sans nom, quand il est ouvert.
    unnamed: Option<people::unnamed::Unnamed>,
    /// Numéro du dernier écran demandé ou refermé, pour ignorer celui qui arrive trop tard.
    screen: u64,
    closer: people::closer::Closer,
}

struct Search {
    input: TextInput,
    /// Résultats de la recherche en cours, les meilleurs d'abord.
    results: Option<Vec<MediaId>>,
    /// Numéro de la dernière recherche lancée, pour ignorer les réponses périmées.
    run: u64,
    /// Vrai tant que la dernière recherche n'a pas répondu.
    searching: bool,
}

/// Photos cochées dans la grille.
struct Picks {
    picked: HashSet<MediaId>,
    /// Point de départ d'une plage cochée avec Maj.
    anchor: Option<usize>,
}

struct Albums {
    list: Vec<crate::domain::Album>,
    /// Vrai quand le bandeau des albums est déplié.
    open: bool,
    /// Nom de l'album en cours de création.
    name: TextInput,
    naming: bool,
}

/// Frise des mois et liste des événements.
struct Timeline {
    /// Date de prise de vue de chaque photo.
    dates: std::collections::HashMap<MediaId, String>,
    months: Vec<crate::domain::timeline::Month>,
    /// Rang de la première photo de chaque mois, avec son étiquette.
    month_starts: std::collections::HashMap<usize, String>,
    events: Vec<crate::domain::timeline::Event>,
    event_names: std::collections::HashMap<i64, String>,
    /// Vrai quand la liste des événements est dépliée.
    open: bool,
    /// Nom de l'événement en cours de renommage.
    name: TextInput,
    scroll: gpui::ScrollHandle,
    months_scroll: gpui::ScrollHandle,
    /// Mois en cours la dernière fois que la frise s'est placée dessus.
    followed: std::cell::Cell<Option<usize>>,
}

impl Gallery {
    pub fn new(library: Arc<Library>, cx: &mut Context<Self>) -> anyhow::Result<Self> {
        let catalog = library.catalog()?;
        let columns = catalog.setting(COLUMNS_SETTING)?.and_then(|value| value.parse().ok());
        // Les modèles de base absents sont téléchargés d'office ; l'indexation
        // qui en dépend démarre à leur arrivée.
        library.fetch_base_models();
        library.refresh();

        // Suit l'avancement de l'indexation.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut this = Self {
            library,
            catalog,
            ids: Vec::new(),
            thumbs: ThumbCache::default(),
            progress: Progress::default(),
            stale: false,
            reloaded: Instant::now(),
            grid: Grid {
                focus: cx.focus_handle().tab_index(0).tab_stop(true),
                cursor: 0,
                scroll: UniformListScrollHandle::new(),
                columns,
                layout: (1, px(AUTO_CELL)),
                cursor_bounds: Default::default(),
            },
            people: People {
                list: Vec::new(),
                trash_view: false,
                trashed: 0,
                undoable: 0,
                hovered: None,
                portraits: ThumbCache::default(),
                selected: None,
                name: TextInput::new(cx),
                lookalikes: Vec::new(),
                focus: cx.focus_handle().tab_index(0).tab_stop(true),
                cursor: 0,
                scroll: ScrollHandle::new(),
                corrected: None,
                reviewing: false,
                check: None,
                unnamed: None,
                closer: people::closer::Closer::default(),
                screen: 0,
                followed: false,
            },
            search: Search { input: TextInput::new(cx), results: None, run: 0, searching: false },
            picks: Picks { picked: HashSet::new(), anchor: None },
            albums: Albums { list: Vec::new(), open: false, name: TextInput::new(cx), naming: false },
            keepsakes: keepsakes::Keepsakes::new(cx),
            timeline: Timeline {
                dates: Default::default(),
                months: Vec::new(),
                month_starts: Default::default(),
                events: Vec::new(),
                event_names: Default::default(),
                open: false,
                name: TextInput::new(cx),
                scroll: gpui::ScrollHandle::new(),
                months_scroll: gpui::ScrollHandle::new(),
                followed: Default::default(),
            },
            viewer: viewer::Viewer::new(cx),
            settings: None,
            packs: Vec::new(),
            chooser: None,
            question: None,
            menu: None,
            notice: None,
            undo_offered: false,
            scope: scope::Scope::All,
            marks: Default::default(),
            groups: Vec::new(),
            paths: Default::default(),
            favourites: HashSet::new(),
            dialog_scroll: gpui::ScrollHandle::new(),
            info_scroll: gpui::ScrollHandle::new(),
            editor_scroll: gpui::ScrollHandle::new(),
        };
        this.reload(cx);
        Ok(this)
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let packs = self.library.model_packs();
        if packs != self.packs {
            self.packs = packs;
            self.resume_chooser(cx);
            cx.notify();
        }
        // Fait avancer la barre de l'agrandissement en cours.
        if self.library.task_progress().is_some() {
            cx.notify();
        }
        let progress = self.library.progress();
        if progress != self.progress {
            self.progress = progress;
            self.thumbs.retry_missing();
            self.stale = true;
            cx.notify();
        }
        // Pendant une indexation, l'avancement bouge sans cesse : l'écran est relu de loin en loin.
        if self.stale && (self.progress.active == 0 || self.reloaded.elapsed() >= RELOAD_EVERY) {
            self.reload(cx);
        }
        self.follow_reviews(cx);
    }

    /// Relit dans le catalogue ce que l'écran affiche.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        self.reloaded = Instant::now();
        self.reload_events();
        let listed = self.catalog.media_ids(self.people.selected).unwrap_or_default();
        if let Some(scoped) = self.scoped() {
            self.search.results = Some(scoped);
        }
        self.favourites = self.catalog.favourites().unwrap_or_default().into_iter().collect();
        self.albums.list = self.catalog.albums().unwrap_or_default();
        self.keepsakes.born = self.people.selected.and_then(|person| self.catalog.birth(person).ok().flatten());
        self.ids = match &self.search.results {
            // Les résultats gardent leur ordre de pertinence.
            Some(results) => {
                let listed: HashSet<MediaId> = listed.into_iter().collect();
                results.iter().copied().filter(|id| listed.contains(id)).collect()
            }
            None => listed,
        };
        self.reload_months();
        let trash = self.catalog.people(true).unwrap_or_default();
        self.people.trashed = trash.len();
        self.people.undoable = self.catalog.undoable_merges().unwrap_or(0);
        self.people.list =
            if self.people.trash_view { trash } else { self.catalog.people(false).unwrap_or_default() };
        cx.notify();
    }

    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                this.update(cx, |this, _| this.library.add_roots(paths)).ok();
            }
        })
        .detach();
    }

    fn change_columns(&mut self, delta: isize, cx: &mut Context<Self>) {
        let columns = self.grid.layout.0.saturating_add_signed(delta).clamp(1, MAX_COLUMNS);
        self.grid.columns = Some(columns);
        if let Err(err) = self.catalog.set_setting(COLUMNS_SETTING, &columns.to_string()) {
            self.report("L'enregistrement du réglage", &err);
        }
        cx.notify();
    }

    fn on_search_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.search.input.on_key(event, cx) {
            KeyOutcome::Submitted => self.run_search(cx),
            KeyOutcome::Cancelled => {
                self.search.input.text.clear();
                self.run_search(cx);
            }
            KeyOutcome::Edited => cx.notify(),
            KeyOutcome::Ignored => {}
        }
    }

    /// Lance la recherche en arrière-plan ; une requête vide revient à tout afficher.
    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.input.text.trim().to_string();
        self.uncover_grid(cx);
        self.search.run += 1;
        self.search.searching = !query.is_empty();
        self.scope = scope::Scope::All;
        self.marks.clear();
        self.groups.clear();
        self.paths.clear();
        // Des coches sur des photos qu'on ne voit plus seraient un piège.
        self.picks.picked.clear();
        if query.is_empty() {
            self.search.results = None;
            self.reload(cx);
            return;
        }
        // Une recherche porte sur toute la bibliothèque : la personne choisie
        // dans le bandeau cesse de filtrer.
        self.people.selected = None;
        self.people.name.text.clear();
        self.people.lookalikes.clear();
        cx.notify();
        let (library, search_id) = (self.library.clone(), self.search.run);
        Self::background(cx, move || library.search(&query), move |this, found, cx| {
            // Une recherche plus récente a pu être lancée entre-temps.
            if this.search.run != search_id {
                return;
            }
            this.search.searching = false;
            match found {
                Ok(results) => this.search.results = Some(results),
                Err(err) => this.report("La recherche", &err),
            }
            this.reload(cx);
        });
    }

    /// Indicateur affiché par-dessus la grille pendant une recherche.
    fn render_searching(&self) -> Option<impl IntoElement + use<>> {
        let label = match self.scope {
            scope::Scope::All => format!("Recherche de « {} »…", self.search.input.text.trim()),
            scope::Scope::Bursts => "Recherche des rafales…".to_string(),
            scope::Scope::Copies => "Recherche des copies : lecture des fichiers de même taille…".to_string(),
            scope::Scope::Similar(_) => "Recherche des photos qui ressemblent…".to_string(),
            scope::Scope::Failed => "Recherche des photos ratées…".to_string(),
            scope::Scope::BestOf(..) => "Lecture des portraits : netteté, sourire, regard…".to_string(),
            _ => String::new(),
        };
        // Seule la lecture des portraits dit où elle en est.
        let progress = self.library.task_progress().filter(|_| matches!(self.scope, scope::Scope::BestOf(..)));
        self.search.searching.then(|| icons::busy_overlay(label, progress))
    }

    fn cache(&mut self, source: Source) -> &mut ThumbCache {
        match source {
            Source::Media => &mut self.thumbs,
            Source::Face => &mut self.people.portraits,
        }
    }

    /// Charge en arrière-plan les images de `ids` absentes du cache.
    fn request_images(&mut self, source: Source, ids: &[i64], cx: &mut Context<Self>) {
        let wanted = self.cache(source).claim_missing(ids);
        if wanted.is_empty() {
            return;
        }
        let library = self.library.clone();
        Self::background(cx, move || thumbs::load(&library, source, &wanted), move |this, loaded, cx| {
            this.cache(source).insert(loaded);
            cx.notify();
        });
    }

    fn render_rows(
        &mut self,
        rows: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Div> {
        let (cols, cell) = self.grid.layout;
        let visible: Vec<MediaId> =
            self.ids.iter().skip(rows.start * cols).take(rows.len() * cols).copied().collect();
        for image in self.thumbs.evict(&visible) {
            cx.drop_image(image, Some(window));
        }
        self.request_images(Source::Media, &visible, cx);

        // Le curseur du clavier n'est montré que si la zone a le focus.
        let cursor = self.grid.focus.is_focused(window).then_some(self.grid.cursor);
        let first = rows.start * cols;
        visible
            .chunks(cols)
            .enumerate()
            .map(|(line, row)| {
                div().flex().h(cell).children(row.iter().enumerate().map(|(column, &id)| {
                    let index = first + line * cols + column;
                    let mark = self.marks.get(&id).copied();
                    let frame = div()
                        .size_full()
                        .rounded_sm()
                        .overflow_hidden()
                        .bg(rgb(CARD))
                        .border_2()
                        .border_color(if cursor == Some(index) { rgb(FOCUS) } else { rgb(BACKGROUND) });
                    let group = gpui::SharedString::from(format!("cell-{id}"));
                    div()
                        .id(("cell", id as usize))
                        .group(group.clone())
                        .size(cell)
                        .p(px(if mark.is_some() { 6. } else { 2. }))
                        .when(mark.is_some_and(|mark| mark.odd), |cell| cell.bg(rgb(0x2c3440)))
                        .cursor_pointer()
                        .relative()
                        .role(gpui::Role::Cell)
                        .aria_label({
                            let mut said = format!("Photo {} sur {}", index + 1, self.ids.len());
                            if self.favourites.contains(&id) {
                                said.push_str(", favorite");
                            }
                            if mark.is_some_and(|mark| mark.best) {
                                said.push_str(match self.scope {
                                    scope::Scope::Copies => ", copie proposée à garder",
                                    _ => ", la plus nette de sa rafale",
                                });
                            }
                            if let Some(path) = self.paths.get(&id) {
                                said.push_str(", ");
                                said.push_str(path);
                            }
                            said
                        })
                        .aria_selected(self.picks.picked.contains(&id))
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            this.click_cell(index, id, event.modifiers(), window, cx);
                        }))
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.open_menu(index, id, event.position, window, cx);
                            }),
                        )
                        .when(index == self.grid.cursor, |cell| {
                            let bounds = self.grid.cursor_bounds.clone();
                            cell.child(
                                gpui::canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {})
                                    .absolute()
                                    .size_full(),
                            )
                        })
                        .child(match self.thumbs.get(id) {
                            Some(thumb) => frame.child(
                                img(thumb.clone()).size_full().object_fit(ObjectFit::Cover),
                            ),
                            None => frame,
                        })
                        .children(self.picks.picked.contains(&id).then(Self::pick_badge))
                        .children(self.paths.get(&id).cloned().map(|path| Self::path_badge(id, path)))
                        .children(mark.is_some_and(|mark| mark.best).then(Self::best_badge))
                        .children(self.favourites.contains(&id).then(Self::favourite_badge))
                        .children(self.timeline.month_starts.get(&index).cloned().map(Self::month_badge))
                        .child(self.cell_band(index, id, group, cx))
                }))
            })
            .collect()
    }

    /// Vrai quand un écran couvre la grille : ses touches agiraient sur des photos cachées.
    fn grid_covered(&self) -> bool {
        self.on_face_screen() || self.previewing()
    }

    /// Referme l'écran qui couvre la grille.
    fn uncover_grid(&mut self, cx: &mut Context<Self>) {
        self.close_face_screen(cx);
        self.close_preview(cx);
    }

    /// Ce qu'on lit à la place de la grille quand elle est vide : l'accueil
    /// au premier lancement, ou l'absence de résultat d'une recherche.
    fn render_empty(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.ids.is_empty() || self.search.searching {
            return None;
        }
        let centred = || div().absolute().inset_0().flex().flex_col().items_center().justify_center().gap_3().p_6();
        let query = self.search.input.text.trim();
        if self.search.results.is_some() && self.scope == scope::Scope::All && !query.is_empty() {
            return Some(
                centred()
                    .child(div().text_lg().child(format!("Aucune photo ne correspond à « {query} ».")))
                    .child(div().text_color(rgb(MUTED)).child("Essayez d'autres mots, ou Échap dans le champ pour revoir toutes les photos.")),
            );
        }
        if self.search.results.is_some() || self.scope != scope::Scope::All || self.people.selected.is_some() || self.progress.active > 0 {
            return None;
        }
        Some(
            centred()
                .child(div().text_xl().child("Bienvenue dans Photodex"))
                .child(div().max_w(px(520.0)).text_center().text_color(rgb(SOFT)).child(
                    "Indiquez le dossier où sont vos photos. Elles restent à leur place et rien n'est envoyé ailleurs : \
                     Photodex les lit, les classe et les rend faciles à retrouver.",
                ))
                .child(
                    button("welcome-add", "Ajouter un dossier de photos", Look::Main)
                        .on_click(cx.listener(|this, _, _, cx| this.add_folder(cx))),
                ),
        )
    }

    /// Fait `work` hors du fil de l'interface, puis `then` avec son résultat,
    /// si la fenêtre existe encore.
    pub(super) fn background<T: Send + 'static>(
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { work() }).await;
            this.update(cx, |this, cx| then(this, result, cx)).ok();
        })
        .detach();
    }

    fn status(&self) -> String {
        let Progress { todo, done, active } = self.progress;
        let count = match (&self.search.results, self.ids.len()) {
            (Some(_), n) if self.scope == scope::Scope::All => words::count(n, "résultat"),
            (_, n) => words::count(n, "photo"),
        };
        if active > 0 { format!("{count} — analyse {done}/{todo}") } else { count }
    }

    fn render_toolbar(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let columns = self.grid.layout.0;
        div()
            .flex()
            .items_center()
            .gap_1()
            .p_2()
            .child(
                icon_button("add", "folder-plus", "Ajouter un dossier de photos")
                    .on_click(cx.listener(|this, _, _, cx| this.add_folder(cx))),
            )
            .child(
                icon_button("refresh", "refresh-cw", "Actualiser : chercher les nouvelles photos")
                    .on_click(cx.listener(|this, _, _, _| this.library.refresh())),
            )
            .child(icons::separator())
            .child(icons::icon("search").text_color(rgb(MUTED)))
            .child(
                self.search.input
                    .render("search", "Rechercher : montagne, Paulette à la mer…", window, typing(cx, |this| Some(&mut this.search.input)))
                    .on_key_down(cx.listener(Self::on_search_key)),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().px_2().text_color(rgb(MUTED)).child(self.status()))
            .children(self.render_picks(cx))
            .child(self.render_scopes(cx))
            .child(icons::separator())
            .child(
                icon_button("fewer", "minus", "Vignettes plus grandes")
                    .on_click(cx.listener(|this, _, _, cx| this.change_columns(-1, cx))),
            )
            .child(icons::icon("grid-3x3").text_color(rgb(MUTED)))
            .child(div().w(px(20.0)).text_center().child(columns.to_string()))
            .child(
                icon_button("more", "plus", "Vignettes plus petites")
                    .on_click(cx.listener(|this, _, _, cx| this.change_columns(1, cx))),
            )
            .child(icons::separator())
            .child(
                icon_button("settings", "settings", "Réglages")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx))),
            )
    }
}


impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Les vignettes se partagent toute la largeur de la fenêtre.
        let width = window.viewport_size().width - px(self.side_width());
        let cols = self
            .grid
            .columns
            .unwrap_or(((width / px(AUTO_CELL)) as usize).max(1))
            .clamp(1, MAX_COLUMNS);
        self.grid.layout = (cols, width / cols as f32);
        let row_count = self.ids.len().div_ceil(cols);

        self.keep_focus(window, cx);
        let grid_scroll = self.grid.scroll.0.borrow().base_handle.clone();
        let root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_sm()
            .on_key_down(cx.listener(Self::on_root_key));
        // Visionneuse ouverte : elle couvre tout. Le reste n'est pas dessiné,
        // pour que la tabulation ne parte pas derrière elle.
        if self.viewer.current().is_some() {
            return root
                .children(self.render_viewer(window, cx))
                .children(self.render_chooser(cx))
                .children(self.render_question(cx))
                .into_any_element();
        }
        if self.settings.is_some() {
            return root
                .children(self.render_settings(window, cx))
                .children(self.render_chooser(cx))
                .children(self.render_question(cx))
                .into_any_element();
        }
        root
            .child(self.render_toolbar(window, cx))
            .children(self.render_downloads(cx))
            .children(self.render_departure(cx))
            .children(self.render_notice(cx))
            .children(self.render_people(window, cx))
            .children(self.render_name_bar(window, cx))
            .children(self.render_lookalikes(cx))
            .children(self.render_keepsakes(window, cx))
            .children(self.render_filter_hint())
            .children(self.render_albums(window, cx))
            .children(self.render_scope_hint(cx))
            .child(div().flex().flex_1().min_h_0().children(self.render_events(window, cx).map(|events| scroll::barred(events, &self.timeline.scroll))).child(
                div()
                    .id("grid-zone")
                    .track_focus(&self.grid.focus)
                    .on_key_down(cx.listener(Self::on_grid_key))
                    .role(gpui::Role::Grid)
                    .aria_label("Photos")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("grid", row_count, cx.processor(Self::render_rows))
                            .track_scroll(&self.grid.scroll)
                            .size_full(),
                    )
                    .child(scroll::bar(&grid_scroll, gpui::Axis::Vertical))
                    .children(self.render_empty(cx))
                    .children(self.render_searching())
                    .children(self.render_preview(cx))
                    .children(self.render_face_check(cx))
                    .children(self.render_unnamed(window, cx))
                    .children(self.render_making()),
            ).children(self.render_timeline(cx).map(|months| scroll::barred(months, &self.timeline.months_scroll))))
            .children(self.render_enlarged(window))
            .children(self.render_viewer(window, cx))
            .children(self.render_settings(window, cx))
            .children(self.render_chooser(cx))
            .children(self.render_menu(cx))
            .children(self.render_question(cx))
            .into_any_element()
    }
}
