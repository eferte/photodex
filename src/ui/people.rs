//! Bandeau des personnes : filtrer la grille sur quelqu'un et lui donner un nom.

use super::palette::{ACTIVE, CARD, CONTROL, DANGER, FOCUS, HOVER, MUTED, SOFT, TEXT};
use super::button::{button, Look, toggle};
use super::Gallery;
use super::icons::reachable;
use super::scope::Scope;
use super::text_input::{KeyOutcome, Typing, typing};
use super::thumbs::Source;
use crate::app::{Departure, Library, Reviewed};
use crate::domain::PersonId;
use gpui::{
    Context, KeyDownEvent, MouseButton, ObjectFit, Window, div, img, prelude::*, px, rgb, rgba,
};
use std::time::{Duration, Instant};

pub(super) mod check;
pub(super) mod closer;
pub(super) mod names;
pub(super) mod unnamed;

const PORTRAIT: f32 = 56.0;
const MAX_LOOKALIKES: usize = 12;
/// Côté du portrait agrandi au survol.
const ENLARGED: f32 = 224.0;
/// Calme attendu après la dernière correction d'un visage avant le réexamen,
/// et attente maximale quand les corrections s'enchaînent.
const QUIET: Duration = Duration::from_secs(8);
const PATIENCE: Duration = Duration::from_secs(60);
const FOLLOWING: &str = "Les visages semblables suivent dans quelques secondes.";

/// « 38 visages semblables ont quitté Paulette : 30 vers Zoé, 8 vers un inconnu. »
fn review_said(reviewed: &Reviewed) -> String {
    let name = reviewed.name.as_deref().unwrap_or("une personne sans nom");
    let mut said: Vec<String> = reviewed
        .recognised
        .iter()
        .map(|(to, count)| {
            let joined = if *count > 1 { "ont rejoint" } else { "a rejoint" };
            format!("{} de {name} {joined} {to}.", super::words::count(*count, "visage retiré"))
        })
        .collect();
    let total: usize = reviewed.moved.iter().map(|(_, count)| count).sum();
    if total > 0 {
        let left = if total > 1 { "ont quitté" } else { "a quitté" };
        said.push(format!("{} {left} {name} : {}.", super::words::count(total, "visage semblable"), arrivals_said(&reviewed.moved)));
    }
    said.join(" ")
}

/// « 38 visages de Paulette ressemblent à vos corrections. Les déplacer ? 30 vers Zoé, 8 vers un inconnu. »
fn departure_said(departure: &Departure) -> String {
    let name = departure.name.as_deref().unwrap_or("cette personne sans nom");
    format!(
        "{} de {name} ressemblent à vos corrections. Les déplacer ? {}.",
        super::words::count(departure.moves.len(), "visage"),
        arrivals_said(&departure.to)
    )
}

/// « 30 vers Zoé, 8 vers des inconnus »
fn arrivals_said(arrivals: &[(Option<String>, usize)]) -> String {
    let mut parts: Vec<String> = arrivals.iter().filter_map(|(name, count)| Some(format!("{count} vers {}", name.as_ref()?))).collect();
    let strangers: Vec<usize> = arrivals.iter().filter(|(name, _)| name.is_none()).map(|(_, count)| *count).collect();
    match strangers[..] {
        [] => {}
        [count] => parts.push(format!("{count} vers un inconnu")),
        _ => parts.push(format!("{} vers des inconnus", strangers.iter().sum::<usize>())),
    }
    parts.join(", ")
}

impl Gallery {
    /// Après un geste sur un visage : si une personne attend son réexamen, il
    /// est repoussé à quelques secondes de calme. Vrai si un réexamen attend.
    fn reviews_awaited(&mut self) -> bool {
        let waiting = self.catalog.reviews_waiting().is_ok_and(|waiting| !waiting.is_empty());
        if waiting {
            let now = Instant::now();
            self.people.corrected = Some((self.people.corrected.map_or(now, |(first, _)| first), now));
        }
        waiting
    }

    /// La suite d'un geste, à dire à la fin de son message ; vide si aucun réexamen n'attend.
    fn following_said(&mut self) -> String {
        if self.reviews_awaited() { format!(" {FOLLOWING}") } else { String::new() }
    }

    /// Après le nommage ou le retrait d'un visage : annonce le réexamen s'il y en a un.
    pub(super) fn face_corrected(&mut self) {
        // Même sans réexamen, les inconnus qui ressemblent à la personne nommée restent à lui rattacher.
        let now = Instant::now();
        self.people.corrected = Some((self.people.corrected.map_or(now, |(first, _)| first), now));
        self.people.followed = false;
        let following = self.following_said();
        self.tell_corrected(format!("Correction notée.{following}"));
    }

    /// Annule la dernière correction de visages, d'où qu'elle vienne.
    pub(super) fn undo_correction(&mut self, cx: &mut Context<Self>) {
        let library = self.library.clone();
        Self::background(cx, move || library.undo_correction(), |this, undone, cx| {
            match undone {
                Err(err) => this.report("L'annulation", &err),
                Ok(None) => this.tell("Aucune correction de visage à annuler.".into()),
                Ok(Some(faces)) if faces.is_empty() => {
                    this.tell("Cette correction ne peut plus être annulée : les visages de ces photos ont été relus depuis.".into());
                }
                Ok(Some(faces)) => {
                    let moved = if this.people.followed { " Les visages semblables déjà déplacés restent où ils sont." } else { "" };
                    this.tell(format!("Correction annulée.{moved}"));
                    this.reload_face_screen(faces, cx);
                }
            }
            this.find_lookalikes(cx);
            this.faces_changed(cx);
        });
    }

    /// Fait `work` en arrière-plan, puis recharge les visages ; `what` nomme le geste s'il échoue.
    pub(super) fn correct_faces(
        &mut self,
        what: &'static str,
        work: impl FnOnce(&Library) -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let library = self.library.clone();
        Self::background(cx, move || work(&library), move |this, done, cx| this.faces_corrected(what, done, cx));
    }

    fn faces_corrected(&mut self, what: &'static str, done: anyhow::Result<()>, cx: &mut Context<Self>) {
        match done {
            Ok(()) => self.face_corrected(),
            Err(err) => self.report(what, &err),
        }
        self.faces_changed(cx);
    }

    /// Lance le réexamen une fois les corrections calmées, et annonce ceux qui sont finis.
    pub(super) fn follow_reviews(&mut self, cx: &mut Context<Self>) {
        if let Some((first, last)) = self.people.corrected
            && !self.people.reviewing
            && (last.elapsed() >= QUIET || first.elapsed() >= PATIENCE)
        {
            self.people.corrected = None;
            self.people.reviewing = true;
            let library = self.library.clone();
            Self::background(cx, move || library.review(), |this, reviewed, cx| {
                this.people.reviewing = false;
                cx.notify();
                this.refresh_unnamed_faces(cx);
                if let Err(err) = reviewed {
                    this.report("Le réexamen des visages", &err);
                }
            });
        }
        let reviewed = self.library.take_reviewed();
        if !reviewed.is_empty() {
            self.people.followed = true;
            self.tell(reviewed.iter().map(review_said).collect::<Vec<_>>().join(" "));
            self.find_lookalikes(cx);
            self.refresh_checked_faces(cx);
            self.faces_changed(cx);
        }
    }

    /// La question posée quand beaucoup de visages suivraient une correction.
    pub(super) fn render_departure(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let departure = self.library.departure_waiting()?;
        let said = departure_said(&departure);
        let answer = |id: &'static str, label: &str, leave: bool| {
            let departure = departure.clone();
            button(id, label.to_string(), Look::Plain)
                .flex_none()
                .on_click(cx.listener(move |this, _, _, cx| this.answer_departure(departure.clone(), leave, cx)))
        };
        let (move_them, leave_them) = (answer("departure-move", "Les déplacer", true), answer("departure-leave", "Les laisser", false));
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .mx_2()
                .mb_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(CARD))
                .child(div().flex_1().min_w_0().child(said))
                .child(move_them)
                .child(leave_them),
        )
    }

    fn answer_departure(&mut self, departure: Departure, leave: bool, cx: &mut Context<Self>) {
        let library = self.library.clone();
        Self::background(cx, move || library.answer_departure(&departure, leave), move |this, moved, cx| {
            match moved {
                Err(err) => this.report("Le déplacement des visages", &err),
                Ok(_) if !leave => this.tell("Ces visages restent où ils sont.".into()),
                Ok(moved) => this.tell_corrected(format!("{}.", super::words::count(moved, "visage déplacé"))),
            }
            this.find_lookalikes(cx);
            this.refresh_checked_faces(cx);
            this.refresh_unnamed_faces(cx);
            this.faces_changed(cx);
        });
    }

    /// Sélectionne la personne, ou la désélectionne si elle l'était déjà.
    /// Le bandeau garde le focus, pour passer à la suivante avec les flèches.
    pub(super) fn toggle_person(&mut self, id: PersonId, window: &mut Window, cx: &mut Context<Self>) {
        self.show_person((self.people.selected != Some(id)).then_some(id), cx);
        self.people.focus.focus(window, cx);
    }

    /// Filtre la grille sur `selected`, ou sur personne.
    pub(super) fn show_person(&mut self, selected: Option<PersonId>, cx: &mut Context<Self>) {
        // Une sélection de portraits ne vaut que pour la personne qu'on quitte.
        if matches!(self.scope, Scope::BestOf(person, _) if Some(person) != selected) {
            self.scope = Scope::All;
            self.search.results = None;
        }
        self.uncover_grid(cx);
        if self.people.selected != selected {
            self.picks.picked.clear();
            self.picks.anchor = None;
        }
        self.people.selected = selected;
        self.people.name.text = self
            .people
            .list
            .iter()
            .find(|person| Some(person.id) == self.people.selected)
            .and_then(|person| person.name.clone())
            .unwrap_or_default();
        self.find_lookalikes(cx);
        self.reload(cx);
    }

    /// Une lettre tapée dans le bandeau nomme la personne choisie : elle part
    /// dans le champ du nom, qui prend le focus.
    fn typing_from_strip(&self, cx: &Context<Self>) -> Typing<Self> {
        typing(cx, |this| (this.people.selected.is_some() && !this.people.trash_view).then_some(&mut this.people.name))
            .before(|this, window, cx| {
                // Comme un renommage : ce qu'on tape remplace le nom affiché.
                this.people.name.text.clear();
                this.people.name.focus(window, cx);
            })
    }

    /// Cherche les groupes qui ressemblent à la personne sélectionnée.
    fn find_lookalikes(&mut self, cx: &mut Context<Self>) {
        self.people.lookalikes.clear();
        let Some(person) = self.people.selected else { return };
        let library = self.library.clone();
        Self::background(cx, move || library.similar_people(person), move |this, similar, cx| {
            if this.people.selected == Some(person) {
                this.people.lookalikes = similar.unwrap_or_default();
                cx.notify();
            }
        });
    }

    /// Confirme que `other` est la personne sélectionnée : les deux groupes fusionnent.
    fn merge_into_selected(&mut self, other: PersonId, cx: &mut Context<Self>) {
        let Some(selected) = self.people.selected else { return };
        if let Err(err) = self.catalog.merge_persons(other, selected, true) {
            self.report("La fusion", &err);
        }
        self.reviews_awaited();
        self.find_lookalikes(cx);
        self.reload(cx);
    }

    /// Dit que `other` n'est pas la personne sélectionnée : il n'est plus proposé pour elle.
    fn refuse_lookalike(&mut self, other: PersonId, cx: &mut Context<Self>) {
        let Some(selected) = self.filtered_person().filter(|person| Some(person.id) == self.people.selected) else { return };
        let (said, undo) = match &selected.name {
            Some(name) => (format!("ce n'est pas {name}"), format!("donnez-lui le nom « {name} »")),
            None => ("ce n'est pas la même personne".to_string(), "donnez le même nom aux deux personnes".to_string()),
        };
        match self.catalog.refuse_lookalike(selected.id, other) {
            Err(err) => self.report("Le refus", &err),
            Ok(()) => {
                let following = self.following_said();
                self.tell(format!("C'est noté : {said}.{following} Pour revenir en arrière : {undo}."));
            }
        }
        self.find_lookalikes(cx);
        cx.notify();
    }

    /// Écarte la personne, ou la propose de nouveau si on regarde les personnes écartées.
    pub(super) fn trash_person(&mut self, id: PersonId, cx: &mut Context<Self>) {
        if let Err(err) = self.catalog.trash_person(id, !self.people.trash_view) {
            self.report("La mise à l'écart de la personne", &err);
        } else if !self.people.trash_view {
            self.tell(
                "Cette personne n'est plus proposée ; ses photos ne sont pas touchées. Pour la retrouver : « Personnes écartées » à droite du bandeau, puis ↩ sur son portrait.".into(),
            );
        }
        if self.people.selected == Some(id) {
            self.uncover_grid(cx);
            self.people.selected = None;
        }
        self.find_lookalikes(cx);
        self.reload(cx);
    }

    /// Personne sur laquelle la grille est filtrée : celle du bandeau, sinon
    /// celle dont le prénom est seul dans la recherche.
    pub(super) fn filtered_person(&self) -> Option<&crate::domain::Person> {
        let query = self.search.input.text.trim().to_lowercase();
        self.people.list.iter().find(|person| {
            Some(person.id) == self.people.selected
                || (self.people.selected.is_none()
                    && self.search.results.is_some()
                    && person.name.as_ref().is_some_and(|name| name.to_lowercase() == query))
        })
    }

    /// « Ce n'est pas cette personne » : la photo quitte ses résultats.
    pub(super) fn not_on_photo(&mut self, media: crate::domain::MediaId, cx: &mut Context<Self>) {
        let Some((person, name)) = self.filtered_person().map(|person| (person.id, person.name.clone())) else { return };
        match self.library.detach_person(media, person) {
            Err(err) => self.report("Le retrait", &err),
            Ok(()) => {
                let name = name.unwrap_or_else(|| "cette personne".to_string());
                self.people.followed = false;
                let following = self.following_said();
                self.tell_corrected(format!("Photo retirée de {name} ; le fichier n'est pas touché.{following}"));
            }
        }
        if let Some(results) = &mut self.search.results {
            results.retain(|id| *id != media);
        }
        self.reload(cx);
    }

    /// Dit que, sur ces photos, la personne filtrée est en fait `name` : ses
    /// visages y changent de personne, un par un, comme dans la visionneuse.
    pub(super) fn is_rather(&mut self, media: &[crate::domain::MediaId], name: &str, cx: &mut Context<Self>) {
        let Some(person) = self.filtered_person().map(|person| person.id) else { return };
        // Ces photos quittent tout de suite la grille filtrée, leurs coches
        // avec elles ; l'écriture attend son tour derrière l'indexation.
        let gone: std::collections::HashSet<crate::domain::MediaId> = media.iter().copied().collect();
        self.picks.picked.retain(|id| !gone.contains(id));
        self.ids.retain(|id| !gone.contains(id));
        if let Some(results) = &mut self.search.results {
            results.retain(|id| !gone.contains(id));
        }
        let (library, media, name) = (self.library.clone(), media.to_vec(), name.to_string());
        let said = name.clone();
        Self::background(cx, move || library.rename_faces(person, &media, &name), move |this, moved, cx| {
            match moved {
                Err(err) => this.report("La correction", &err),
                Ok(count) => {
                    this.face_corrected();
                    let following = this.following_said();
                    let given = if count > 1 { "rendus" } else { "rendu" };
                    this.tell_corrected(format!("{} {given} à {said}.{following}", super::words::count(count, "visage")));
                }
            }
            this.reload(cx);
        });
        cx.notify();
    }

    /// Rappel du geste, quand la grille est filtrée sur une personne.
    pub(super) fn render_filter_hint(&self) -> Option<impl IntoElement + use<>> {
        let name = self.filtered_person()?.name.clone().unwrap_or_else(|| "cette personne".into());
        Some(div().px_2().pb_2().text_xs().text_color(rgb(MUTED)).child(format!(
            "Une photo où {name} ne figure pas ? Touche R, ou clic droit puis « Ce n'est pas {name} ». Si c'est quelqu'un d'autre : cochez les photos, clic droit, puis « Ce n'est pas {name}, c'est… »."
        )))
    }

    /// Annule la dernière fusion et sélectionne la personne qui réapparaît.
    fn undo_merge(&mut self, cx: &mut Context<Self>) {
        self.uncover_grid(cx);
        match self.catalog.undo_merge() {
            Ok(restored) => self.people.selected = restored.filter(|_| !self.people.trash_view),
            Err(err) => self.report("L'annulation", &err),
        }
        self.people.name.text.clear();
        self.find_lookalikes(cx);
        self.reload(cx);
    }

    /// Suit le portrait survolé, pour le montrer en grand.
    fn hover_portrait(&mut self, face: i64, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.people.hovered = Some(face);
        } else if self.people.hovered == Some(face) {
            self.people.hovered = None;
        }
        cx.notify();
    }

    /// Portrait survolé, agrandi à côté de la souris.
    pub(super) fn render_enlarged(&self, window: &Window) -> Option<impl IntoElement + use<>> {
        let image = self.people.portraits.get(self.people.hovered?)?.clone();
        let (mouse, viewport) = (window.mouse_position(), window.viewport_size());
        let left = (f32::from(mouse.x) + 16.0).min(f32::from(viewport.width) - ENLARGED - 8.0);
        let top = (f32::from(mouse.y) + 24.0).min(f32::from(viewport.height) - ENLARGED - 8.0);
        Some(
            div()
                .absolute()
                .left(px(left.max(0.0)))
                .top(px(top.max(0.0)))
                .size(px(ENLARGED))
                .rounded_md()
                .overflow_hidden()
                .border_2()
                .border_color(rgb(TEXT))
                .child(img(image).size_full().object_fit(ObjectFit::Cover)),
        )
    }

    fn toggle_trash_view(&mut self, cx: &mut Context<Self>) {
        self.uncover_grid(cx);
        self.people.trash_view = !self.people.trash_view;
        self.people.selected = None;
        self.people.lookalikes.clear();
        self.reload(cx);
    }

    fn on_name_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.people.name.on_key(event, cx) {
            KeyOutcome::Submitted => {
                self.commit_name(cx);
                // Retour au bandeau, sur la personne nommée : sa place a pu changer.
                let selected = self.people.selected;
                if let Some(index) = self.people.list.iter().position(|person| Some(person.id) == selected) {
                    self.people.cursor = index;
                    self.people.scroll.scroll_to_item(index);
                }
                self.people.focus.focus(window, cx);
            }
            KeyOutcome::Cancelled => {
                self.show_person(self.people.selected, cx);
                self.people.focus.focus(window, cx);
            }
            KeyOutcome::Edited => cx.notify(),
            KeyOutcome::Ignored => {}
        }
    }

    fn commit_name(&mut self, cx: &mut Context<Self>) {
        self.uncover_grid(cx);
        let Some(id) = self.people.selected else { return };
        match self.catalog.name_person(id, &self.people.name.text) {
            // Si le nom existait déjà, les deux personnes ont été fusionnées.
            Ok(kept) => self.people.selected = Some(kept),
            Err(err) => self.report("L'enregistrement du nom", &err),
        }
        self.reviews_awaited();
        self.find_lookalikes(cx);
        self.reload(cx);
    }

    pub(super) fn render_people(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.people.list.is_empty() && self.people.trashed == 0 && !self.people.trash_view {
            return None;
        }
        let covers: Vec<i64> = self.people.list.iter().map(|person| person.cover).collect();
        self.request_images(Source::Face, &covers, cx);

        // Le curseur du clavier n'est montré que si le bandeau a le focus.
        let cursor = self.people.focus.is_focused(window).then_some(self.people.cursor);
        let chips: Vec<_> = self
            .people
            .list
            .iter()
            .enumerate()
            .map(|(index, person)| {
                let (id, cover) = (person.id, person.cover);
                let portrait = div().size(px(PORTRAIT)).rounded_full().overflow_hidden();
                let portrait = match self.people.portraits.get(person.cover) {
                    Some(image) => {
                        portrait.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
                    }
                    None => portrait.bg(rgb(CONTROL)),
                };
                // Parmi les personnes écartées, au survol : une flèche dans le coin du
                // portrait, pour proposer de nouveau la personne.
                let corner = (self.people.trash_view && self.people.hovered == Some(cover)).then(|| {
                    div()
                        .id(("person-restore", id as usize))
                        .absolute()
                        .top(px(0.0))
                        .right(px(4.0))
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(SOFT))
                        .bg(rgb(0x2f8f4f))
                        .hover(|style| style.bg(rgb(0x3fae62)))
                        .text_color(rgb(0xffffff))
                        .child("↩")
                        // Au clic enfoncé, pour que la vignette ne soit pas sélectionnée.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.trash_person(id, cx);
                            }),
                        )
                });
                div()
                    .id(("person", id as usize))
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .items_center()
                    .w(px(PORTRAIT + 24.0))
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(self.people.selected == Some(id), |chip| chip.bg(rgb(ACTIVE)))
                    .border_2()
                    .border_color(if cursor == Some(index) { rgb(FOCUS) } else { rgba(0x00000000) })
                    .hover(|style| style.bg(rgb(HOVER)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.people.cursor = index;
                        this.toggle_person(id, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            this.open_person_menu(index, id, event.position, window, cx);
                        }),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.hover_portrait(cover, *hovered, cx);
                    }))
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(format!(
                        "{}, {}",
                        person.name.as_deref().unwrap_or("Personne sans nom"),
                        super::words::count(person.face_count, "photo")
                    ))
                    .aria_selected(self.people.selected == Some(id))
                    .child(portrait)
                    // Ailleurs, pas de bouton sur le portrait : on y écartait
                    // des personnes par erreur. Le geste est dans le menu du clic droit.
                    .children(corner)
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_center()
                            .child(person.name.clone().unwrap_or_else(|| "?".into())),
                    )
                    .child(
                        div()
                            .text_xs()
                            // Plus clair sur le fond bleu de la personne choisie, pour rester lisible.
                            .text_color(if self.people.selected == Some(id) { rgb(TEXT) } else { rgb(MUTED) })
                            .child(person.face_count.to_string()),
                    )
            })
            .collect();

        let hint = if self.people.trash_view {
            "Personnes écartées : elles ne sont plus proposées. Survolez un portrait et cliquez ↩ (ou clic droit, ou touche Suppr) pour proposer de nouveau la personne."
        } else {
            "Personnes : clic ou Entrée pour voir ses photos, flèches pour passer à la suivante, tapez son nom pour la nommer. Clic droit sur un portrait pour les autres actions."
        };
        let trash_label =
            if self.people.trash_view { "Retour aux personnes".to_string() } else { format!("Personnes écartées ({})", self.people.trashed) };
        let trash = toggle("trash-view", trash_label, self.people.trash_view)
            .flex_none()
            .text_xs()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_trash_view(cx)));
        Some(
            div()
                .flex()
                .flex_col()
                .px_2()
                .pb_2()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().min_w_0().truncate().text_xs().text_color(rgb(MUTED)).child(hint))
                        .children((!self.people.trash_view).then(|| {
                            button("unnamed-open", "Visages sans nom…", Look::Plain)
                                .flex_none()
                                .text_xs()
                                .on_click(cx.listener(|this, _, window, cx| this.show_unnamed_faces(window, cx)))
                        }))
                        .child(trash)
                        .children((self.people.undoable > 0).then(|| {
                            button("undo-merge", "Annuler la dernière fusion", Look::Plain)
                                .flex_none()
                                .text_xs()
                                .on_click(cx.listener(|this, _, _, cx| this.undo_merge(cx)))
                        })),
                )
                .child(
                    div()
                        .id("people")
                        .track_focus(&self.people.focus)
                        .on_key_down(cx.listener(Self::on_people_key))
                        .role(gpui::Role::ListBox)
                        .aria_label("Personnes")
                        .flex()
                        .gap_1()
                        .overflow_x_scroll()
                        .track_scroll(&self.people.scroll)
                        .children(chips),
                )
                .child(self.typing_from_strip(cx).listen(&self.people.focus))
                .child(super::scroll::bar(&self.people.scroll, gpui::Axis::Horizontal)),
        )
    }

    /// Champ de saisie du nom, visible quand une personne est sélectionnée.
    pub(super) fn render_name_bar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        self.people.selected?;
        let bar = div().flex().items_center().gap_2().px_2().pb_2();
        if self.people.trash_view {
            return None;
        }
        Some(
            bar.child("Nom :")
                .child(
                    self.people.name
                        .render("name", "Qui est-ce ?", window, typing(cx, |this| Some(&mut this.people.name)))
                        .on_key_down(cx.listener(Self::on_name_key)),
                )
                .child(
                    div()
                        .flex_1()
                        .text_color(rgb(MUTED))
                        .child("Entrée pour valider. Un nom déjà utilisé fusionne les deux personnes."),
                )
                .children(self.people.selected.map(|id| {
                    button("person-check", "Vérifier les visages…", Look::Plain)
                        .on_click(cx.listener(move |this, _, window, cx| this.check_faces(id, window, cx)))
                }))
                .children(self.people.selected.map(|id| {
                    button("person-drop", "Ne plus proposer cette personne", Look::Plain)
                        .on_click(cx.listener(move |this, _, _, cx| this.trash_person(id, cx)))
                })),
        )
    }

    /// Groupes ressemblants, visibles quand une personne est sélectionnée.
    pub(super) fn render_lookalikes(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.people.selected?;
        let covers: Vec<i64> = self.people.lookalikes.iter().take(MAX_LOOKALIKES).map(|person| person.cover).collect();
        self.request_images(Source::Face, &covers, cx);
        let chips: Vec<_> = self
            .people
            .lookalikes
            .iter()
            .take(MAX_LOOKALIKES)
            .map(|person| {
                let (id, cover) = (person.id, person.cover);
                let portrait = div().size(px(40.0)).rounded_full().overflow_hidden();
                let portrait = match self.people.portraits.get(person.cover) {
                    Some(image) => {
                        portrait.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
                    }
                    None => portrait.bg(rgb(CONTROL)),
                };
                let photos = super::words::count(person.face_count, "photo");
                let lookalike = div()
                    .id(("lookalike", id as usize))
                    .flex()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| this.merge_into_selected(id, cx)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.hover_portrait(cover, *hovered, cx);
                    }))
                    .child(portrait)
                    .child(div().text_xs().text_color(rgb(MUTED)).child(photos.clone()));
                let refuse = div()
                    .id(("lookalike-refuse", id as usize))
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(SOFT))
                    .hover(|style| style.bg(rgb(DANGER)).text_color(rgb(0xffffff)))
                    .on_click(cx.listener(move |this, _, _, cx| this.refuse_lookalike(id, cx)))
                    .child("✕");
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .child(reachable(lookalike, format!("Même personne : fusionner ({photos})")))
                    .child(reachable(refuse, format!("Ce n'est pas la même personne ({photos})")))
            })
            .collect();
        if chips.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .pb_2()
                .child("Même personne ? Cliquez le portrait pour fusionner, ✕ pour refuser :")
                .child(div().id("lookalikes").flex().gap_1().overflow_x_scroll().children(chips)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_is_said_with_where_the_faces_went() {
        let moved = vec![(Some("Zoé".to_string()), 30), (None, 5), (None, 3)];
        let reviewed = Reviewed { name: Some("Paulette".into()), moved, recognised: vec![] };
        assert_eq!(review_said(&reviewed), "38 visages semblables ont quitté Paulette : 30 vers Zoé, 8 vers des inconnus.");
        let reviewed = Reviewed { name: Some("Paulette".into()), moved: vec![(None, 1)], recognised: vec![("Zoé".into(), 1)] };
        assert_eq!(review_said(&reviewed), "1 visage retiré de Paulette a rejoint Zoé. 1 visage semblable a quitté Paulette : 1 vers un inconnu.");
    }

    #[test]
    fn a_large_departure_is_asked_with_where_the_faces_would_go() {
        let to = vec![(Some("Zoé".to_string()), 30), (None, 8)];
        let departure = Departure { from: 1, name: Some("Paulette".into()), moves: vec![(1, 2); 38], to };
        assert_eq!(departure_said(&departure), "38 visages de Paulette ressemblent à vos corrections. Les déplacer ? 30 vers Zoé, 8 vers un inconnu.");
    }
}
