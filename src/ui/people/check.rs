//! Vérification des visages d'une personne : une page de visages, les plus
//! douteux d'abord ; on coche ceux qui montrent quelqu'un d'autre, on valide,
//! les autres sont confirmés.

use crate::ui::button::{button, Look};
use crate::domain::{FaceId, MediaId, PersonId};
use crate::ui::Gallery;
use crate::ui::icons::busy_overlay;
use crate::ui::thumbs::Source;
use crate::ui::words;
use gpui::{Context, Window, prelude::*, rgb};
use std::collections::HashSet;

/// Visages montrés à la fois.
const PAGE: usize = 60;

pub(in crate::ui) struct FaceCheck {
    person: PersonId,
    name: String,
    /// Visages à vérifier, les plus douteux d'abord ; la page montrée est en tête.
    waiting: Vec<(FaceId, MediaId)>,
    confirmed: usize,
    /// Visages cochés : ils montrent quelqu'un d'autre.
    wrong: HashSet<FaceId>,
    saving: bool,
}

impl FaceCheck {
    fn page(&self) -> &[(FaceId, MediaId)] {
        &self.waiting[..self.waiting.len().min(PAGE)]
    }
}

impl Gallery {
    /// Ouvre la vérification des visages de `person`.
    pub(super) fn check_faces(&mut self, person: PersonId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.people.list.iter().find(|known| known.id == person).and_then(|known| known.name.clone());
        let name = name.unwrap_or_else(|| "cette personne".to_string());
        // Échap, lu par la grille, referme l'écran.
        self.grid.focus.focus(window, cx);
        let library = self.library.clone();
        Self::background(cx, move || library.faces_to_check(person), move |this, found, cx| {
            match found {
                Ok((waiting, _)) if waiting.is_empty() => this.tell(format!("Tous les visages de {name} sont déjà confirmés.")),
                Ok((waiting, confirmed)) if this.people.selected == Some(person) => {
                    this.uncover_grid(cx);
                    this.people.check = Some(FaceCheck { person, name, waiting, confirmed, wrong: HashSet::new(), saving: false });
                }
                Ok(_) => {}
                Err(err) => this.tell(words::said(&err)),
            }
            cx.notify();
        });
    }

    fn toggle_wrong_face(&mut self, face: FaceId, cx: &mut Context<Self>) {
        let Some(check) = self.people.check.as_mut().filter(|check| !check.saving) else { return };
        if !check.wrong.remove(&face) {
            check.wrong.insert(face);
        }
        cx.notify();
    }

    /// Valide la page : les visages cochés quittent la personne, les autres
    /// sont confirmés, puis la page suivante vient.
    fn validate_checked_faces(&mut self, cx: &mut Context<Self>) {
        let Some(check) = self.people.check.as_mut().filter(|check| !check.saving) else { return };
        let (wrong, right): (Vec<FaceId>, Vec<FaceId>) =
            check.page().iter().map(|(face, _)| *face).partition(|face| check.wrong.contains(face));
        check.saving = true;
        let (person, library, removed) = (check.person, self.library.clone(), wrong.len());
        let work = move || {
            library.check_faces(&right, &wrong)?;
            library.faces_to_check(person)
        };
        Self::background(cx, work, move |this, left, cx| {
            let checked = left.is_ok();
            if let Some(check) = this.people.check.as_mut().filter(|check| check.person == person) {
                check.saving = false;
                if let Ok((waiting, confirmed)) = &left {
                    (check.waiting, check.confirmed) = (waiting.clone(), *confirmed);
                    check.wrong.clear();
                    if waiting.is_empty() {
                        let name = check.name.clone();
                        this.uncover_grid(cx);
                        this.tell(format!("Tous les visages de {name} sont vérifiés."));
                    }
                }
            }
            if let Err(err) = left {
                this.tell(words::said(&err));
            }
            if checked && removed > 0 {
                this.face_corrected();
            }
            this.reload(cx);
        });
        cx.notify();
    }

    /// La vérification des visages, par-dessus la grille.
    pub(in crate::ui) fn render_face_check(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let check = self.people.check.as_ref()?;
        let page = check.page().to_vec();
        let faces: Vec<FaceId> = page.iter().map(|(face, _)| *face).collect();
        self.request_images(Source::Face, &faces, cx);

        let check = self.people.check.as_ref()?;
        let (name, marked) = (&check.name, check.wrong.len());
        let said = format!(
            "{} à vérifier pour {name}, {}. Cliquez ceux qui montrent quelqu'un d'autre, puis validez : les autres sont confirmés.",
            words::count(check.waiting.len(), "visage"),
            words::count(check.confirmed, "confirmé")
        );
        let tiles: Vec<_> = page
            .iter()
            .map(|&shown| {
                let refused = check.wrong.contains(&shown.0);
                let label = if refused { format!("Visage coché : ce n'est pas {name}") } else { format!("Visage de {name} ?") };
                self.face_tile(shown, refused.then(|| ("✕", rgb(0xe05050))), label, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_wrong_face(shown.0, cx)))
            })
            .collect();
        let validate = match marked {
            0 => format!("Ce sont tous des visages de {name}"),
            marked => format!("Retirer {} et confirmer les autres", words::count(marked, "visage coché")),
        };
        let validate =
            button("check-validate", validate, Look::Main).on_click(cx.listener(|this, _, _, cx| this.validate_checked_faces(cx)));
        Some(
            self.face_screen("face-check", said, vec![validate], tiles, self.render_closer(), cx)
                .children(check.saving.then(|| busy_overlay("Enregistrement…", None))),
        )
    }
}
