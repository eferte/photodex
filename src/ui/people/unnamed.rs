//! Visages sans nom, tous groupes confondus : sous chacun, on accepte d'un
//! clic le prénom proposé, ou on en choisit ou crée un autre dans une liste.

use super::closer::{TILE, name_option};
use crate::app::UnnamedFace;
use crate::domain::FaceId;
use crate::ui::Gallery;
use crate::ui::scope::tag;
use crate::ui::text_input::{KeyOutcome, TextInput, typing};
use crate::ui::thumbs::Source;
use crate::ui::words;
use gpui::{Context, KeyDownEvent, Window, anchored, deferred, div, prelude::*, px, rgb};
use std::collections::HashMap;

/// Visages montrés à la fois.
const PAGE: usize = 300;
/// Largeur de la liste des prénoms, et hauteur avant qu'elle défile.
const LIST: f32 = 280.0;

pub(in crate::ui) struct Unnamed {
    /// Les plus ressemblants à une personne nommée d'abord.
    faces: Vec<UnnamedFace>,
    /// Rang du premier visage montré.
    from: usize,
    list: Option<NameList>,
}

/// Liste déroulante des prénoms, ouverte sous un visage.
struct NameList {
    face: FaceId,
    typed: TextInput,
    /// Prénoms connus et leur ressemblance, les plus ressemblants d'abord.
    names: Vec<(String, Option<f32>)>,
    /// Ligne choisie avec les flèches.
    at: Option<usize>,
}

impl NameList {
    /// Ligne que prend Entrée : celle des flèches, sinon le prénom tapé.
    fn active(&self) -> Option<usize> {
        self.at.or((!self.typed.text.trim().is_empty()).then_some(0))
    }
}

/// Lignes de la liste quand `typed` est tapé : ce prénom lui-même d'abord,
/// connu ou à créer, puis ceux qui le contiennent.
fn offered(names: &[(String, Option<f32>)], typed: &str) -> Vec<(String, Option<f32>)> {
    let (typed, lower) = (typed.trim(), typed.trim().to_lowercase());
    let mut offered: Vec<_> = names.iter().filter(|(name, _)| name.to_lowercase().contains(&lower)).cloned().collect();
    offered.sort_by_key(|(name, _)| lower.is_empty() || name.to_lowercase() != lower);
    if !typed.is_empty() && !names.iter().any(|(name, _)| name.to_lowercase() == lower) {
        offered.insert(0, (typed.to_string(), None));
    }
    offered
}

impl Unnamed {
    fn page(&self) -> &[UnnamedFace] {
        let from = self.from.min(self.faces.len());
        &self.faces[from..self.faces.len().min(from + PAGE)]
    }

    /// Retire les visages dont `keep` dit non ; si la page se vide, on recule.
    fn retain(&mut self, keep: impl Fn(FaceId) -> bool) {
        self.faces.retain(|face| keep(face.id));
        self.list = self.list.take().filter(|list| keep(list.face));
        self.from = self.from.min(self.faces.len().saturating_sub(1) / PAGE * PAGE);
    }
}

impl Gallery {
    pub(super) fn show_unnamed_faces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_person(None, cx);
        // Échap, lu par la grille, referme l'écran.
        self.grid.focus.focus(window, cx);
        self.tell("Recherche des visages sans nom…".into());
        let library = self.library.clone();
        Self::background(cx, move || library.unnamed_faces(), |this, found, cx| {
            this.notice = None;
            match found {
                Ok(faces) if faces.is_empty() => this.tell("Tous les visages assez nets ont un nom.".into()),
                Ok(faces) => {
                    this.close_face_screen(cx);
                    this.people.unnamed = Some(Unnamed { faces, from: 0, list: None });
                }
                Err(err) => this.tell(words::said(&err)),
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Après un réexamen : les visages qui ont trouvé leur nom quittent
    /// l'écran, les propositions suivent, et l'ordre reste celui affiché.
    pub(super) fn refresh_unnamed_faces(&mut self, cx: &mut Context<Self>) {
        if self.people.unnamed.is_none() {
            return;
        }
        let library = self.library.clone();
        Self::background(cx, move || library.unnamed_faces(), |this, found, cx| {
            let (Some(unnamed), Ok(found)) = (this.people.unnamed.as_mut(), found) else { return };
            let mut likely: HashMap<FaceId, Option<String>> = found.into_iter().map(|face| (face.id, face.likely)).collect();
            unnamed.retain(|face| likely.contains_key(&face));
            for face in &mut unnamed.faces {
                face.likely = likely.remove(&face.id).flatten();
            }
            this.close_if_all_named(cx);
            cx.notify();
        });
    }

    fn close_if_all_named(&mut self, cx: &mut Context<Self>) {
        if self.people.unnamed.as_ref().is_some_and(|unnamed| unnamed.faces.is_empty()) {
            self.close_face_screen(cx);
            self.tell("Tous les visages assez nets ont un nom.".into());
        }
    }

    fn turn_unnamed_page(&mut self, from: usize, cx: &mut Context<Self>) {
        if let Some(unnamed) = &mut self.people.unnamed {
            unnamed.from = from;
            unnamed.list = None;
            cx.notify();
        }
    }

    /// Ouvre la liste des prénoms sous `face`, ou la referme.
    fn toggle_name_list(&mut self, face: FaceId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(unnamed) = &mut self.people.unnamed else { return };
        if unnamed.list.take().is_some_and(|list| list.face == face) {
            self.grid.focus.focus(window, cx);
            return cx.notify();
        }
        let list = NameList { face, typed: TextInput::new(cx), names: Vec::new(), at: None };
        list.typed.focus(window, cx);
        unnamed.list = Some(list);
        if let Some(media) = unnamed.faces.iter().find(|shown| shown.id == face).map(|shown| shown.media) {
            self.look_closer((face, media), cx);
        }
        let library = self.library.clone();
        Self::background(cx, move || library.likely_names(Some(face)), move |this, names, cx| {
            if let Some(list) = this.name_list().filter(|list| list.face == face) {
                list.names = names.unwrap_or_default();
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(super) fn choosing_name(&self) -> bool {
        self.people.unnamed.as_ref().is_some_and(|unnamed| unnamed.list.is_some())
    }

    fn name_list(&mut self) -> Option<&mut NameList> {
        self.people.unnamed.as_mut()?.list.as_mut()
    }

    /// Donne `name` à `face`, qui quitte l'écran aussitôt.
    fn name_unnamed_face(&mut self, face: FaceId, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(unnamed) = &mut self.people.unnamed else { return };
        unnamed.retain(|shown| shown != face);
        self.grid.focus.focus(window, cx);
        let library = self.library.clone();
        Self::background(cx, move || library.give_face(face, &name), |this, given, cx| {
            match given {
                Ok(()) => this.face_corrected(),
                Err(err) => this.report("L'enregistrement du nom", &err),
            }
            this.reload(cx);
        });
        self.close_if_all_named(cx);
        cx.notify();
    }

    fn on_name_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.name_list() else { return };
        let count = offered(&list.names, &list.typed.text).len();
        match event.keystroke.key.as_str() {
            "down" if count > 0 => list.at = Some(list.at.map_or(0, |at| (at + 1) % count)),
            "up" if count > 0 => list.at = Some(list.at.map_or(count - 1, |at| (at + count - 1) % count)),
            _ => {
                match list.typed.on_key(event, cx) {
                    KeyOutcome::Submitted => {
                        let chosen = list.active().and_then(|at| offered(&list.names, &list.typed.text).into_iter().nth(at));
                        let face = list.face;
                        if let Some((name, _)) = chosen {
                            self.name_unnamed_face(face, name, window, cx);
                        }
                    }
                    KeyOutcome::Cancelled => {
                        let face = list.face;
                        self.toggle_name_list(face, window, cx);
                    }
                    KeyOutcome::Edited => {
                        list.at = None;
                        cx.notify();
                    }
                    KeyOutcome::Ignored => {}
                }
                return;
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_name_list(&self, list: &NameList, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let face = list.face;
        let rows = offered(&list.names, &list.typed.text).into_iter().enumerate().map(|(index, (name, score))| {
            let known = list.names.iter().any(|(other, _)| *other == name);
            let label = if known { name.clone() } else { format!("Créer « {name} »") };
            name_option(index, label, score, list.active() == Some(index))
                .on_click(cx.listener(move |this, _, window, cx| this.name_unnamed_face(face, name.clone(), window, cx)))
        });
        let field = list
            .typed
            .render("unnamed-name", "Chercher ou créer un prénom", window, typing(cx, |this| this.name_list().map(|list| &mut list.typed)))
            .on_key_down(cx.listener(Self::on_name_list_key));
        let menu = div()
            .id("name-list")
            .occlude()
            .w(px(LIST))
            .p_1()
            .flex()
            .flex_col()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(0x5a5a5a))
            .bg(rgb(0x1e1e1e))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if let Some(unnamed) = &mut this.people.unnamed {
                    unnamed.list = None;
                    cx.notify();
                }
            }))
            .child(field)
            .child(
                div()
                    .id("name-list-rows")
                    .max_h(px(LIST))
                    .overflow_y_scroll()
                    .role(gpui::Role::ListBox)
                    .aria_label("Prénoms proposés")
                    .children(rows),
            );
        deferred(anchored().snap_to_window_with_margin(px(8.0)).child(menu))
    }

    /// Les visages sans nom, par-dessus la grille.
    pub(in crate::ui) fn render_unnamed(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let page = self.people.unnamed.as_ref()?.page().to_vec();
        let faces: Vec<FaceId> = page.iter().map(|face| face.id).collect();
        self.request_images(Source::Face, &faces, cx);

        let unnamed = self.people.unnamed.as_ref()?;
        let (from, total) = (unnamed.from, unnamed.faces.len());
        let said = format!(
            "Visages sans nom : {} à {} sur {total}. Cliquez le prénom proposé s'il est juste ; ▾ pour en choisir ou en créer un autre.",
            from + 1,
            from + page.len()
        );
        let tiles: Vec<_> = page
            .iter()
            .map(|face| {
                let id = face.id;
                let open = unnamed.list.as_ref().filter(|list| list.face == id);
                let tile = self
                    .face_tile((id, face.media), None, "Visage sans nom : choisir un prénom".to_string(), cx)
                    .on_click(cx.listener(move |this, _, window, cx| this.toggle_name_list(id, window, cx)));
                let more = |label: &str| {
                    tag(("face-names", id as usize), label.to_string(), open.is_some())
                        .text_xs()
                        .on_click(cx.listener(move |this, _, window, cx| this.toggle_name_list(id, window, cx)))
                };
                let choice = div().flex().gap_1();
                let choice = match face.likely.clone() {
                    Some(name) => choice
                        .child(
                            tag(("face-likely", id as usize), format!("{name} ?"), false)
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_center()
                                .truncate()
                                .on_click(cx.listener(move |this, _, window, cx| this.name_unnamed_face(id, name.clone(), window, cx))),
                        )
                        .child(more("▾").aria_label("Autres prénoms").flex_none()),
                    None => choice.child(more("Qui est-ce ? ▾").flex_1().text_center()),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w(px(TILE))
                    .child(tile)
                    .child(choice)
                    .children(open.map(|list| div().relative().h_0().child(self.render_name_list(list, window, cx))))
            })
            .collect();

        let mut buttons = Vec::new();
        if from > 0 {
            let back = from.saturating_sub(PAGE);
            buttons.push(tag(("unnamed-back", 0), format!("{PAGE} précédents"), false).on_click(cx.listener(move |this, _, _, cx| this.turn_unnamed_page(back, cx))));
        }
        let next = from + PAGE;
        if next < total {
            let label = words::count(PAGE.min(total - next), "suivant");
            buttons.push(tag(("unnamed-next", 0), label, false).on_click(cx.listener(move |this, _, _, cx| this.turn_unnamed_page(next, cx))));
        }

        Some(self.face_screen("unnamed-faces", said, buttons, tiles, self.render_closer(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_narrows_to_what_is_typed_and_can_create_a_name() {
        let names = [("Maïa".to_string(), Some(0.7)), ("Maï".to_string(), Some(0.5)), ("Paulette".to_string(), None)];
        let shown = |typed: &str| -> Vec<String> { offered(&names, typed).into_iter().map(|(name, _)| name).collect() };
        assert_eq!(shown(""), ["Maïa", "Maï", "Paulette"]);
        assert_eq!(shown(" maï "), ["Maï", "Maïa"]);
        assert_eq!(shown("Zoé"), ["Zoé"]);
        assert_eq!(shown("paul"), ["paul", "Paulette"]);
    }
}
