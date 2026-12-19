//! Bandeau des personnes : filtrer la grille sur quelqu'un et lui donner un nom.

use super::Gallery;
use super::icons::{FOCUS, reachable};
use super::text_input::KeyOutcome;
use super::thumbs::Source;
use crate::domain::PersonId;
use gpui::{
    Context, KeyDownEvent, MouseButton, ObjectFit, Window, div, img, prelude::*, px, rgb, rgba,
};

const PORTRAIT: f32 = 56.0;
const MAX_LOOKALIKES: usize = 12;
/// Côté du portrait agrandi au survol.
const ENLARGED: f32 = 224.0;

impl Gallery {
    /// Sélectionne la personne, ou la désélectionne si elle l'était déjà.
    pub(super) fn toggle_person(&mut self, id: PersonId, window: &mut Window, cx: &mut Context<Self>) {
        self.people.selected = (self.people.selected != Some(id)).then_some(id);
        self.people.name.text = self
            .people
            .list
            .iter()
            .find(|person| Some(person.id) == self.people.selected)
            .and_then(|person| person.name.clone())
            .unwrap_or_default();
        if self.people.selected.is_some() && !self.people.trash_view {
            self.people.name.focus(window, cx);
        }
        self.find_lookalikes();
        self.reload(cx);
    }

    /// Cherche les groupes qui ressemblent à la personne sélectionnée.
    fn find_lookalikes(&mut self) {
        self.people.lookalikes = self
            .people
            .selected
            .and_then(|person| self.library.similar_people(person).ok())
            .unwrap_or_default();
    }

    /// Confirme que `other` est la personne sélectionnée : les deux groupes fusionnent.
    fn merge_into_selected(&mut self, other: PersonId, cx: &mut Context<Self>) {
        let Some(selected) = self.people.selected else { return };
        if let Err(err) = self.catalog.merge_persons(other, selected, true) {
            self.report("La fusion", &err);
        }
        self.find_lookalikes();
        self.reload(cx);
    }

    /// Met la personne à la corbeille, ou l'en ressort si on regarde la corbeille.
    pub(super) fn trash_person(&mut self, id: PersonId, cx: &mut Context<Self>) {
        if let Err(err) = self.catalog.trash_person(id, !self.people.trash_view) {
            self.report("La mise à l'écart de la personne", &err);
        } else if !self.people.trash_view {
            self.notice = Some(
                "Cette personne n'est plus proposée ; ses photos ne sont pas touchées. Pour la retrouver : « Corbeille » à droite des personnes, puis ↩ sur son portrait.".into(),
            );
        }
        if self.people.selected == Some(id) {
            self.people.selected = None;
        }
        self.find_lookalikes();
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

    /// « Cette personne n'est pas sur cette photo » : la photo quitte ses résultats.
    pub(super) fn not_on_photo(&mut self, media: crate::domain::MediaId, cx: &mut Context<Self>) {
        let Some((person, name)) = self.filtered_person().map(|person| (person.id, person.name.clone())) else { return };
        match self.catalog.detach_person(media, person) {
            Err(err) => self.report("Le retrait", &err),
            Ok(()) => {
                let name = name.unwrap_or_else(|| "cette personne".to_string());
                self.notice = Some(format!(
                    "Photo retirée de {name} ; le fichier n'est pas touché. Pour revenir en arrière : ouvrez la photo, cliquez sur le visage et redonnez-lui son nom."
                ));
            }
        }
        if let Some(results) = &mut self.search.results {
            results.retain(|id| *id != media);
        }
        self.reload(cx);
    }

    /// Rappel du geste, quand la grille est filtrée sur une personne.
    pub(super) fn render_filter_hint(&self) -> Option<impl IntoElement + use<>> {
        let name = self.filtered_person()?.name.clone().unwrap_or_else(|| "cette personne".into());
        Some(div().px_2().pb_2().text_xs().text_color(rgb(0x909090)).child(format!(
            "Une photo où {name} ne figure pas ? Touche R, ou clic droit puis « {name} n'est pas sur cette photo »."
        )))
    }

    /// Annule la dernière fusion et sélectionne la personne qui réapparaît.
    fn undo_merge(&mut self, cx: &mut Context<Self>) {
        match self.catalog.undo_merge() {
            Ok(restored) => self.people.selected = restored.filter(|_| !self.people.trash_view),
            Err(err) => self.report("L'annulation", &err),
        }
        self.people.name.text.clear();
        self.find_lookalikes();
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
                .border_color(rgb(0xe0e0e0))
                .child(img(image).size_full().object_fit(ObjectFit::Cover)),
        )
    }

    fn toggle_trash_view(&mut self, cx: &mut Context<Self>) {
        self.people.trash_view = !self.people.trash_view;
        self.people.selected = None;
        self.people.lookalikes.clear();
        self.reload(cx);
    }

    fn on_name_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.people.name.on_key(event, cx) {
            KeyOutcome::Submitted => self.commit_name(cx),
            KeyOutcome::Edited => cx.notify(),
            KeyOutcome::Cancelled | KeyOutcome::Ignored => {}
        }
    }

    fn commit_name(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.people.selected else { return };
        match self.catalog.name_person(id, &self.people.name.text) {
            // Si le nom existait déjà, les deux personnes ont été fusionnées.
            Ok(kept) => self.people.selected = Some(kept),
            Err(err) => self.report("L'enregistrement du nom", &err),
        }
        self.find_lookalikes();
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
                    None => portrait.bg(rgb(0x2a2a2a)),
                };
                // Au survol, une pastille dans le coin du portrait : poubelle pour ne
                // plus proposer la personne, flèche pour la ressortir de la corbeille.
                let corner = (self.people.hovered == Some(cover)).then(|| {
                    let white = rgb(0xffffff);
                    // Poubelle dessinée : poignée, couvercle, cuve.
                    let bin = div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(div().w(px(5.0)).h(px(2.0)).bg(white))
                        .child(div().w(px(13.0)).h(px(2.0)).bg(white))
                        .child(div().mt(px(1.0)).w(px(9.0)).h(px(9.0)).rounded_b_sm().bg(white));
                    let (resting, lit) = if self.people.trash_view {
                        (rgb(0x2f8f4f), rgb(0x3fae62))
                    } else {
                        (rgb(0xd03030), rgb(0xf04040))
                    };
                    div()
                        .id(("person-trash", id as usize))
                        .absolute()
                        .top(px(0.0))
                        .right(px(4.0))
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(0xb0b0b0))
                        .bg(resting)
                        .hover(move |style| style.bg(lit))
                        .text_color(white)
                        .map(|corner| if self.people.trash_view { corner.child("↩") } else { corner.child(bin) })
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
                    .when(self.people.selected == Some(id), |chip| chip.bg(rgb(0x2f4f7f)))
                    .border_2()
                    .border_color(if cursor == Some(index) { rgb(FOCUS) } else { rgba(0x00000000) })
                    .hover(|style| style.bg(rgb(0x3a3a3a)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.people.cursor = index;
                        this.toggle_person(id, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            if this.people.trash_view || this.people.selected == Some(id) {
                                this.trash_person(id, cx);
                            }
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
                    // Hors corbeille, pas de bouton sur le portrait : on y écartait
                    // des personnes par erreur. Le bouton est dans la barre du nom.
                    .children(corner.filter(|_| self.people.trash_view || self.people.selected == Some(id)))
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
                            .text_color(if self.people.selected == Some(id) { rgb(0xe0e0e0) } else { rgb(0x909090) })
                            .child(person.face_count.to_string()),
                    )
            })
            .collect();

        let hint = if self.people.trash_view {
            "Corbeille : ces personnes ne sont plus proposées. Survolez une vignette et cliquez ↩ (ou touche Suppr) pour la reproposer."
        } else {
            "Personnes : clic ou Entrée pour voir ses photos et la nommer. Une fois la personne choisie, la poubelle sur son portrait (ou la touche Suppr) cesse de la proposer, sans toucher aux photos."
        };
        let trash_label =
            if self.people.trash_view { "Retour aux personnes".to_string() } else { format!("Corbeille ({})", self.people.trashed) };
        let trash = div()
            .id("trash-view")
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_xs()
            .when(self.people.trash_view, |button| button.bg(rgb(0x2f4f7f)))
            .hover(|style| style.bg(rgb(0x3a3a3a)))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_trash_view(cx)))
            .child(trash_label.clone());
        let trash = reachable(trash, trash_label);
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
                        .child(div().text_xs().text_color(rgb(0x909090)).child(hint))
                        .child(trash)
                        .children((self.people.undoable > 0).then(|| {
                            let undo = div()
                                .id("undo-merge")
                                .px_2()
                                .rounded_md()
                                .cursor_pointer()
                                .text_xs()
                                .hover(|style| style.bg(rgb(0x3a3a3a)))
                                .on_click(cx.listener(|this, _, _, cx| this.undo_merge(cx)))
                                .child("Annuler la dernière fusion");
                            reachable(undo, "Annuler la dernière fusion")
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
                ),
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
                        .render("name", "Qui est-ce ?", window)
                        .on_key_down(cx.listener(Self::on_name_key)),
                )
                .child(
                    div()
                        .flex_1()
                        .text_color(rgb(0x909090))
                        .child("Entrée pour valider. Un nom déjà utilisé fusionne les deux personnes."),
                )
                .children(self.people.selected.map(|id| {
                    super::editor::chip(("person-drop", 0), "Ne plus proposer cette personne", false)
                        .on_click(cx.listener(move |this, _, _, cx| this.trash_person(id, cx)))
                })),
        )
    }

    /// Groupes ressemblants, visibles quand une personne est sélectionnée.
    pub(super) fn render_lookalikes(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.people.selected?;
        let chips: Vec<_> = self
            .people
            .lookalikes
            .iter()
            .filter_map(|id| self.people.list.iter().find(|person| person.id == *id))
            .take(MAX_LOOKALIKES)
            .map(|person| {
                let (id, cover) = (person.id, person.cover);
                let portrait = div().size(px(40.0)).rounded_full().overflow_hidden();
                let portrait = match self.people.portraits.get(person.cover) {
                    Some(image) => {
                        portrait.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
                    }
                    None => portrait.bg(rgb(0x2a2a2a)),
                };
                let label = match &person.name {
                    Some(name) => format!("Fusionner avec {name} ({})", super::words::count(person.face_count, "photo")),
                    None => format!("Fusionner avec cette personne ({})", super::words::count(person.face_count, "photo")),
                };
                let lookalike = div()
                    .id(("lookalike", id as usize))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x3a3a3a)))
                    .on_click(cx.listener(move |this, _, _, cx| this.merge_into_selected(id, cx)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.hover_portrait(cover, *hovered, cx);
                    }))
                    .child(portrait)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x909090))
                            .child(format!("{} photos", person.face_count)),
                    );
                super::icons::reachable(lookalike, label)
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
                .child("Même personne ? Cliquez pour fusionner :")
                .child(div().id("lookalikes").flex().gap_1().overflow_x_scroll().children(chips)),
        )
    }
}
