//! Vérification des visages d'une personne : une page de visages, les plus
//! douteux d'abord. Un clic marque un visage qui montre quelqu'un d'autre, un
//! second dit qu'on ne sait pas ; à la validation, les autres sont confirmés.

use crate::ui::button::{button, Look};
use crate::domain::check::ToCheck;
use crate::domain::{FaceId, MediaId, PersonId};
use crate::ui::Gallery;
use crate::ui::icons::busy_overlay;
use crate::ui::thumbs::Source;
use crate::ui::words;
use gpui::{Context, Window, prelude::*, rgb};
use std::collections::HashMap;

/// Visages montrés à la fois.
const PAGE: usize = 60;

#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Hers,
    Other,
    Unsure,
}

impl Verdict {
    fn next(self) -> Self {
        match self {
            Self::Hers => Self::Other,
            Self::Other => Self::Unsure,
            Self::Unsure => Self::Hers,
        }
    }
}

pub(in crate::ui) struct FaceCheck {
    person: PersonId,
    name: String,
    left: ToCheck,
    /// Vrai quand l'écran montre les visages mis de côté.
    on_aside: bool,
    /// Verdicts donnés sur la page ; les autres visages gardent celui de [`Self::verdict`].
    verdicts: HashMap<FaceId, Verdict>,
    saving: bool,
}

impl FaceCheck {
    fn new(person: PersonId, name: String, left: ToCheck) -> Self {
        let on_aside = left.waiting.is_empty();
        Self { person, name, left, on_aside, verdicts: HashMap::new(), saving: false }
    }

    /// Les visages mis de côté tiennent sur une seule page : ceux qu'on ne
    /// reconnaît toujours pas cacheraient sinon les suivants.
    fn page(&self) -> &[(FaceId, MediaId)] {
        match self.on_aside {
            true => &self.left.aside,
            false => &self.left.waiting[..self.left.waiting.len().min(PAGE)],
        }
    }

    fn verdict(&self, face: FaceId) -> Verdict {
        let unmarked = if self.on_aside { Verdict::Unsure } else { Verdict::Hers };
        self.verdicts.get(&face).copied().unwrap_or(unmarked)
    }

    fn judged(&self, verdict: Verdict) -> Vec<FaceId> {
        self.page().iter().map(|(face, _)| *face).filter(|face| self.verdict(*face) == verdict).collect()
    }
}

/// « Retirer 2, laisser 1 de côté, confirmer 57 »
fn validation(name: &str, hers: usize, other: usize, unsure: usize) -> String {
    if other + unsure == 0 {
        return format!("Ce sont tous des visages de {name}");
    }
    let parts = [(other, format!("retirer {other}")), (unsure, format!("laisser {unsure} de côté")), (hers, format!("confirmer {hers}"))];
    let said = parts.into_iter().filter(|(count, _)| *count > 0).map(|(_, part)| part).collect::<Vec<_>>().join(", ");
    said[..1].to_uppercase() + &said[1..]
}

impl Gallery {
    /// Ouvre la vérification des visages de `person`.
    pub(super) fn check_faces(&mut self, person: PersonId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.people.list.iter().find(|known| known.id == person).and_then(|known| known.name.clone());
        let name = name.unwrap_or_else(|| "cette personne".to_string());
        self.grid.focus.focus(window, cx);
        let asked = self.await_face_screen();
        let library = self.library.clone();
        Self::background(cx, move || library.faces_to_check(person), move |this, found, cx| {
            if this.people.screen != asked {
                return;
            }
            match found {
                Ok(left) if left.waiting.is_empty() && left.aside.is_empty() => {
                    this.tell(format!("Tous les visages de {name} sont déjà confirmés."));
                }
                Ok(left) => {
                    this.uncover_grid(cx);
                    this.people.check = Some(FaceCheck::new(person, name, left));
                }
                Err(err) => this.tell(words::said(&err)),
            }
            cx.notify();
        });
    }

    /// Après un réexamen : les visages qui sont partis ailleurs quittent l'écran.
    pub(super) fn refresh_checked_faces(&mut self, cx: &mut Context<Self>) {
        let Some(person) = self.people.check.as_ref().map(|check| check.person) else { return };
        let library = self.library.clone();
        Self::background(cx, move || library.faces_to_check(person), move |this, found, cx| {
            let Some(check) = this.people.check.as_mut().filter(|check| check.person == person && !check.saving) else { return };
            let Ok(found) = found else { return };
            let still: std::collections::HashSet<FaceId> = found.waiting.iter().chain(&found.aside).map(|(face, _)| *face).collect();
            check.left.waiting.retain(|(face, _)| still.contains(face));
            check.left.aside.retain(|(face, _)| still.contains(face));
            this.close_if_all_checked(cx);
            cx.notify();
        });
    }

    /// Après une annulation : les visages remis en place sont de nouveau à vérifier.
    pub(super) fn reload_face_screen(&mut self, restored: Vec<FaceId>, cx: &mut Context<Self>) {
        self.bring_back_unnamed_faces(restored, cx);
        let Some(person) = self.people.check.as_ref().map(|check| check.person) else { return };
        let library = self.library.clone();
        Self::background(cx, move || library.faces_to_check(person), move |this, found, cx| {
            let Some(check) = this.people.check.as_mut().filter(|check| check.person == person && !check.saving) else { return };
            let Ok(left) = found else { return };
            check.left = left;
            this.close_if_all_checked(cx);
            cx.notify();
        });
    }

    /// Referme l'écran quand la liste montrée est vide, sauf s'il reste des
    /// visages jamais tranchés.
    fn close_if_all_checked(&mut self, cx: &mut Context<Self>) {
        let Some(check) = self.people.check.as_mut().filter(|check| check.page().is_empty()) else { return };
        if !check.left.waiting.is_empty() {
            check.on_aside = false;
            return;
        }
        let said = match check.left.aside.len() {
            0 => format!("Tous les visages de {} sont vérifiés.", check.name),
            aside => format!(
                "Les visages de {} sont vérifiés, sauf {aside} de côté. « Vérifier les visages… » les remontre.",
                check.name
            ),
        };
        self.uncover_grid(cx);
        self.tell(said);
    }

    fn judge_face(&mut self, face: FaceId, cx: &mut Context<Self>) {
        let Some(check) = self.people.check.as_mut().filter(|check| !check.saving) else { return };
        check.verdicts.insert(face, check.verdict(face).next());
        cx.notify();
    }

    fn show_faces_aside(&mut self, on_aside: bool, cx: &mut Context<Self>) {
        let Some(check) = self.people.check.as_mut().filter(|check| !check.saving) else { return };
        check.on_aside = on_aside;
        check.verdicts.clear();
        cx.notify();
    }

    /// Valide la page : les visages d'un autre quittent la personne, ceux
    /// qu'on ne reconnaît pas sont mis de côté, les autres sont confirmés.
    fn validate_checked_faces(&mut self, cx: &mut Context<Self>) {
        let Some(check) = self.people.check.as_mut().filter(|check| !check.saving) else { return };
        let (right, wrong, unsure) = (check.judged(Verdict::Hers), check.judged(Verdict::Other), check.judged(Verdict::Unsure));
        check.saving = true;
        let (person, library, removed) = (check.person, self.library.clone(), wrong.len());
        let work = move || {
            library.check_faces(person, &right, &wrong, &unsure)?;
            library.faces_to_check(person)
        };
        Self::background(cx, work, move |this, left, cx| {
            let checked = left.is_ok();
            if let Some(check) = this.people.check.as_mut().filter(|check| check.person == person) {
                check.saving = false;
            }
            match left {
                Ok(left) => {
                    if let Some(check) = this.people.check.as_mut().filter(|check| check.person == person) {
                        // Les visages de côté viennent d'être revus : retour aux autres, ou à la grille.
                        check.on_aside = false;
                        check.left = left;
                        check.verdicts.clear();
                        this.close_if_all_checked(cx);
                    }
                }
                Err(err) => this.tell(words::said(&err)),
            }
            match checked {
                true if removed > 0 => this.face_corrected(),
                true if this.people.check.is_some() => this.tell_corrected("Page validée.".into()),
                done => this.undo_offered |= done,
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
        let (name, aside) = (&check.name, check.left.aside.len());
        let said = match check.on_aside {
            true => format!("{} de côté pour {name}. Cliquez pour trancher : sans marque, c'est {name} ; ✕, quelqu'un d'autre.", words::count(aside, "visage")),
            false => format!(
                "{} à vérifier pour {name}, {}. Un clic : ce n'est pas {name} (✕). Deux clics : je ne sais pas (?). Les autres sont confirmés.",
                words::count(check.left.waiting.len(), "visage"),
                words::count(check.left.confirmed, "confirmé")
            ),
        };
        let tiles: Vec<_> = page
            .iter()
            .map(|&shown| {
                let (mark, label) = match check.verdict(shown.0) {
                    Verdict::Hers => (None, format!("Visage de {name} ?")),
                    Verdict::Other => (Some(("✕", rgb(0xe05050))), format!("Marqué : ce n'est pas {name}")),
                    Verdict::Unsure => (Some(("?", rgb(0xe0a030))), "Marqué : je ne sais pas".to_string()),
                };
                self.face_tile(shown, mark, label, cx).on_click(cx.listener(move |this, _, _, cx| this.judge_face(shown.0, cx)))
            })
            .collect();
        let count = |verdict| check.judged(verdict).len();
        let validate = validation(name, count(Verdict::Hers), count(Verdict::Other), count(Verdict::Unsure));
        let validate =
            button("check-validate", validate, Look::Main).on_click(cx.listener(|this, _, _, cx| this.validate_checked_faces(cx)));
        let mut buttons = Vec::new();
        let on_aside = check.on_aside;
        let (label, others) = if on_aside { ("À vérifier", check.left.waiting.len()) } else { ("De côté", aside) };
        if others > 0 {
            let label = format!("{label} ({others})");
            buttons.push(button("check-aside", label, Look::Plain).on_click(cx.listener(move |this, _, _, cx| this.show_faces_aside(!on_aside, cx))));
        }
        buttons.push(validate);
        Some(
            self.face_screen("face-check", said, buttons, tiles, self.render_closer(), cx)
                .children(check.saving.then(|| busy_overlay("Enregistrement…", None))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_says_what_validating_will_do() {
        assert_eq!(validation("Paulette", 5, 0, 0), "Ce sont tous des visages de Paulette");
        assert_eq!(validation("Paulette", 57, 2, 1), "Retirer 2, laisser 1 de côté, confirmer 57");
        assert_eq!(validation("Paulette", 0, 0, 3), "Laisser 3 de côté");
    }

    #[test]
    fn faces_set_aside_stay_so_unless_clicked() {
        let left = ToCheck { waiting: vec![], aside: vec![(1, 10), (2, 20)], confirmed: 0 };
        let mut check = FaceCheck::new(7, "Paulette".into(), left);
        assert_eq!(check.judged(Verdict::Unsure), [1, 2]);
        check.verdicts.insert(1, check.verdict(1).next());
        assert_eq!((check.judged(Verdict::Hers), check.judged(Verdict::Unsure)), (vec![1], vec![2]));
    }
}
