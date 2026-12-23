//! Visages de la photo affichée : les encadrer, les nommer, en entourer un à la main.

use crate::ui::palette::{FACE, FOCUS};
use super::Naming;
use crate::ui::Gallery;
use crate::ui::people::names::NameKey;
use crate::domain::FaceId;
use gpui::{Context, KeyDownEvent, Stateful, Window, div, prelude::*, px, rgb};

impl Gallery {
    fn start_naming(&mut self, face: FaceId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.named_face(face);
        self.name_face_as(Naming::Known(face), name.unwrap_or_default(), window, cx);
    }

    /// Ouvre le champ du prénom, rempli avec `name`, pour le visage `naming`.
    pub(super) fn name_face_as(&mut self, naming: Naming, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer.naming = Some(naming);
        self.viewer.face_name.reset(name);
        self.viewer.face_name.input.focus(window, cx);
        let library = self.library.clone();
        let face = if let Naming::Known(face) = naming { Some(face) } else { None };
        Self::background(cx, move || library.likely_names(face), move |this, names, cx| {
            if this.viewer.naming == Some(naming) {
                this.viewer.face_name.known = names.unwrap_or_default();
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(super) fn named_face(&self, face: FaceId) -> Option<String> {
        self.viewer.faces.iter().find(|tag| tag.id == face)?.name.clone()
    }

    pub(super) fn submit_face_name(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        match self.viewer.naming.take() {
            Some(Naming::Known(face)) => {
                // Le nom s'affiche tout de suite ; son écriture attend son tour derrière l'indexation.
                self.show_face_name(face, Some(name.clone()));
                self.correct_faces("L'enregistrement du nom", move |library| library.name_face(face, &name), cx);
            }
            Some(Naming::Drawn(bounds)) => self.tag_drawn_face(bounds, name, cx),
            None => {}
        }
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn on_face_name_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.naming.is_none() {
            return;
        }
        match self.viewer.face_name.on_key(event, cx) {
            NameKey::Chosen(name) => self.submit_face_name(name, window, cx),
            NameKey::Cancelled => {
                self.viewer.naming = None;
                self.viewer.focus.focus(window, cx);
            }
            NameKey::Changed => {}
            NameKey::Ignored => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// « Ce n'est pas cette personne » : le visage en cours de nommage redevient
    /// celui d'un inconnu.
    pub(super) fn detach_named_face(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Naming::Known(face)) = self.viewer.naming.take() {
            self.show_face_name(face, None);
            self.correct_faces("Le retrait", move |library| library.detach_face(face), cx);
        }
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    /// « Supprimer ce cadre » : le visage en cours de nommage perd son cadre.
    pub(super) fn discard_named_face(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Naming::Known(face)) = self.viewer.naming.take() {
            self.viewer.faces.retain(|tag| tag.id != face);
            self.correct_faces("La suppression du cadre", move |library| library.discard_face(face), cx);
        }
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    fn show_face_name(&mut self, face: FaceId, name: Option<String>) {
        if let Some(tag) = self.viewer.faces.iter_mut().find(|tag| tag.id == face) {
            tag.name = name;
        }
    }

    /// Recharge les visages de la photo affichée et le bandeau des personnes.
    pub(in crate::ui) fn faces_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.viewer.current {
            self.viewer.faces = self.catalog.faces_in(id).unwrap_or_default();
        }
        self.reload(cx);
    }

    /// Enregistre en arrière-plan le visage entouré à la main (l'image est
    /// relue en pleine définition pour en tirer le portrait).
    fn tag_drawn_face(&mut self, bounds: [f32; 4], name: String, cx: &mut Context<Self>) {
        let Some(id) = self.viewer.current else { return };
        self.correct_faces("L'enregistrement du visage", move |library| library.tag_face(id, bounds, &name), cx);
    }

    pub(super) fn render_faces(&self, frame: (f32, f32, f32, f32), cx: &mut Context<Self>) -> Vec<Stateful<gpui::Div>> {
        let viewer = &self.viewer;
        if !viewer.show_faces || viewer.editing() || !viewer.adjustments.keeps_geometry() {
            return Vec::new();
        }
        let (left, top, width, height) = frame;
        // Les grands cadres d'abord : un cadre pris dans un autre reste devant, donc cliquable.
        let mut tags: Vec<&crate::domain::FaceTag> = viewer.faces.iter().collect();
        tags.sort_by(|a, b| (b.bounds[2] * b.bounds[3]).total_cmp(&(a.bounds[2] * a.bounds[3])));
        tags.into_iter()
            .map(|tag| {
                let face = tag.id;
                let [x, y, w, h] = tag.bounds;
                let named = tag.name.is_some();
                div()
                    .id(("face", face as usize))
                    .absolute()
                    .left(px(left + x * width))
                    .top(px(top + y * height))
                    .w(px(w * width))
                    .h(px(h * height))
                    .border_2()
                    .rounded_md()
                    .border_color(if named { rgb(0x4ade80) } else { rgb(FACE) })
                    // Atteignable au clavier : Tab mène au cadre, Entrée ouvre le nom.
                    .tab_index(0)
                    .focus_visible(|style| style.border_color(rgb(FOCUS)).border_4())
                    .role(gpui::Role::Button)
                    .aria_label(match &tag.name {
                        Some(name) => format!("Visage de {name} : changer le nom"),
                        None => "Visage inconnu : lui donner un nom".to_string(),
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // Un clic atteint tous les cadres sous la souris, celui de devant le premier : lui seul répond.
                        if !window.default_prevented() {
                            window.prevent_default();
                            this.start_naming(face, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .absolute()
                            .top(px(h * height + 2.0))
                            .left_0()
                            .px_1()
                            .rounded_sm()
                            .bg(rgb(0x000000))
                            .text_xs()
                            .whitespace_nowrap()
                            .child(tag.name.clone().unwrap_or_else(|| "Qui est-ce ?".into())),
                    )
            })
            .collect()
    }
}
