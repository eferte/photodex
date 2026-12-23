//! Visages de la photo affichée : les encadrer, les nommer, en entourer un à la main.

use super::{MAX_NAME_CHOICES, Naming};
use crate::ui::Gallery;
use crate::ui::text_input::KeyOutcome;
use crate::domain::FaceId;
use gpui::{Context, KeyDownEvent, Stateful, Window, div, prelude::*, px, rgb};

impl Gallery {
    fn start_naming(&mut self, face: FaceId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.viewer.faces.iter().find(|tag| tag.id == face).and_then(|tag| tag.name.clone());
        self.viewer.face_name.text = name.unwrap_or_default();
        self.viewer.naming = Some(Naming::Known(face));
        self.viewer.face_name.focus(window, cx);
        self.load_name_choices(Some(face), cx);
        cx.notify();
    }

    /// Cherche en arrière-plan les prénoms à proposer pour le visage à nommer.
    pub(super) fn load_name_choices(&mut self, face: Option<FaceId>, cx: &mut Context<Self>) {
        self.viewer.name_choices.clear();
        self.viewer.name_choice = None;
        self.viewer.name_typed = false;
        let (naming, library) = (self.viewer.naming, self.library.clone());
        Self::background(cx, move || library.likely_names(face), move |this, names, cx| {
            if this.viewer.naming == naming {
                this.viewer.name_choices = names.unwrap_or_default();
                cx.notify();
            }
        });
    }

    /// Prénoms montrés sous le champ : les plus probables, puis, dès qu'on
    /// tape, ceux qui contiennent ce qui est tapé.
    pub(super) fn offered_names(&self) -> Vec<(String, Option<f32>)> {
        let typed = self.viewer.face_name.text.trim().to_lowercase();
        let fits = |name: &str| !self.viewer.name_typed || name.to_lowercase().contains(&typed);
        self.viewer.name_choices.iter().filter(|(name, _)| fits(name)).take(MAX_NAME_CHOICES).cloned().collect()
    }

    pub(super) fn choose_name(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((name, _)) = self.offered_names().into_iter().nth(index) {
            self.viewer.face_name.text = name;
            self.submit_face_name(window, cx);
        }
    }

    fn submit_face_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.viewer.naming.take() {
            Some(Naming::Known(face)) => {
                let name = self.viewer.face_name.text.trim().to_string();
                if !name.is_empty() {
                    // Le nom s'affiche tout de suite ; son écriture attend son tour derrière l'indexation.
                    self.show_face_name(face, Some(name.clone()));
                    let library = self.library.clone();
                    Self::background(cx, move || library.name_face(face, &name), |this, named, cx| {
                        match named {
                            Ok(()) => this.face_corrected(),
                            Err(err) => this.report("L'enregistrement du nom", &err),
                        }
                        this.faces_changed(cx);
                    });
                }
            }
            Some(Naming::Drawn(bounds)) => self.tag_drawn_face(bounds, cx),
            None => {}
        }
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn on_face_name_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.naming.is_none() {
            return;
        }
        let key = event.keystroke.key.as_str();
        // Haut et bas parcourent la liste des prénoms proposés.
        if matches!(key, "down" | "up") {
            let count = self.offered_names().len();
            if count > 0 {
                self.viewer.name_choice = Some(match (self.viewer.name_choice, key) {
                    (None, "down") => 0,
                    (None, _) => count - 1,
                    (Some(at), "down") => (at + 1) % count,
                    (Some(at), _) => (at + count - 1) % count,
                });
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if key == "enter"
            && let Some((name, _)) = self.viewer.name_choice.and_then(|at| self.offered_names().into_iter().nth(at))
        {
            self.viewer.face_name.text = name;
        }
        match self.viewer.face_name.on_key(event, cx) {
            KeyOutcome::Submitted => self.submit_face_name(window, cx),
            KeyOutcome::Cancelled => {
                self.viewer.naming = None;
                self.viewer.focus.focus(window, cx);
                cx.notify();
            }
            KeyOutcome::Edited => self.face_name_typed(window, cx),
            KeyOutcome::Ignored => {}
        }
    }

    /// Le prénom change sous les doigts : la liste proposée repart du texte tapé.
    pub(super) fn face_name_typed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.viewer.name_typed = true;
        self.viewer.name_choice = None;
        cx.notify();
    }

    /// « Ce n'est pas cette personne » : le visage en cours de nommage redevient
    /// celui d'un inconnu.
    pub(super) fn detach_named_face(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Naming::Known(face)) = self.viewer.naming.take() {
            self.show_face_name(face, None);
            let library = self.library.clone();
            Self::background(cx, move || library.detach_face(face), |this, detached, cx| {
                match detached {
                    Ok(()) => this.face_corrected(),
                    Err(err) => this.report("Le retrait", &err),
                }
                this.faces_changed(cx);
            });
        }
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    /// « Supprimer ce cadre » : le visage en cours de nommage perd son cadre.
    pub(super) fn discard_named_face(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Naming::Known(face)) = self.viewer.naming.take() {
            self.viewer.faces.retain(|tag| tag.id != face);
            let library = self.library.clone();
            Self::background(cx, move || library.discard_face(face), |this, discarded, cx| {
                match discarded {
                    Ok(()) => this.face_corrected(),
                    Err(err) => this.report("La suppression du cadre", &err),
                }
                this.faces_changed(cx);
            });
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
    fn tag_drawn_face(&mut self, bounds: [f32; 4], cx: &mut Context<Self>) {
        let Some(id) = self.viewer.current else { return };
        let name = self.viewer.face_name.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        let library = self.library.clone();
        Self::background(cx, move || library.tag_face(id, bounds, &name), move |this, tagged, cx| {
            match tagged {
                Ok(()) => this.face_corrected(),
                Err(err) => this.report("L'enregistrement du visage", &err),
            }
            this.faces_changed(cx);
            cx.notify();
        });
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
                    .border_color(if named { rgb(0x4ade80) } else { rgb(0xfacc15) })
                    // Atteignable au clavier : Tab mène au cadre, Entrée ouvre le nom.
                    .tab_index(0)
                    .focus_visible(|style| style.border_color(rgb(crate::ui::icons::FOCUS)).border_4())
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
