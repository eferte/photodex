//! La question posée avant un geste qui ferait perdre quelque chose : une seule
//! carte pour toute l'application.

use super::palette::{CARD, EDGE, MUTED, VEIL};
use super::button::{button, Look};
use super::Gallery;
use super::words;
use crate::domain::{AlbumId, MediaId};
use gpui::{Context, FocusHandle, KeyDownEvent, Window, div, prelude::*, px, rgb, rgba};
use std::path::PathBuf;

/// Geste à confirmer.
#[derive(Clone)]
pub(super) enum Confirm {
    /// Quitter la photo retouchée.
    LeaveEdits(Leave),
    DeleteAlbum(AlbumId),
    Trash(Vec<MediaId>),
    ForgetFolder(PathBuf),
    /// Refaire une analyse sur toute la bibliothèque : son identifiant, son nom.
    Recompute(&'static str, &'static str),
    ResetFaces,
    DeleteModel(&'static str),
}

/// Ce qui fait quitter la photo affichée.
#[derive(Clone, Copy)]
pub(super) enum Leave {
    /// Montrer une autre photo (`None` : fermer la visionneuse).
    To(Option<MediaId>),
    Slideshow,
    /// Chercher les photos qui ressemblent à celle-ci.
    Similar(MediaId),
    Quit,
}

pub(super) struct Question {
    confirm: Confirm,
    /// Oublié avec la question : le focus revient alors à la vue qu'elle couvrait.
    focus: FocusHandle,
}

impl Gallery {
    /// Pose la question `confirm` ; Entrée l'accepte, Échap l'annule.
    pub(super) fn ask(&mut self, confirm: Confirm, window: &mut Window, cx: &mut Context<Self>) {
        // Le focus quitte le bouton cliqué : Entrée doit répondre, pas le rejouer.
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.question = Some(Question { confirm, focus });
        cx.notify();
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self.question.take() else { return };
        match question.confirm {
            Confirm::LeaveEdits(leave) => self.leave(leave, cx),
            Confirm::DeleteAlbum(album) => self.delete_album(album, cx),
            Confirm::Trash(ids) => self.trash(ids, cx),
            Confirm::ForgetFolder(root) => self.remove_root(root, cx),
            Confirm::Recompute(analyzer, label) => self.recompute(analyzer, label, cx),
            Confirm::ResetFaces => self.reset_faces(cx),
            Confirm::DeleteModel(id) => self.delete_model(id, cx),
        }
        cx.notify();
    }

    fn decline(&mut self, cx: &mut Context<Self>) {
        self.question = None;
        cx.notify();
    }

    /// Au lieu d'abandonner les retouches : les enregistrer dans une copie.
    fn keep_edits(&mut self, cx: &mut Context<Self>) {
        self.question = None;
        self.save_copy(cx);
        cx.notify();
    }

    fn leaving_edits(&self) -> bool {
        self.question.as_ref().is_some_and(|question| matches!(question.confirm, Confirm::LeaveEdits(_)))
    }

    fn on_question_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "enter" => self.accept(cx),
            "escape" => self.decline(cx),
            "s" if self.leaving_edits() => self.keep_edits(cx),
            _ => {}
        }
        cx.stop_propagation();
    }

    /// Ce que demande la question, ce qu'il faut savoir, et le bouton qui accepte.
    fn question_said(&self, confirm: &Confirm) -> (String, String, &'static str) {
        match confirm {
            Confirm::LeaveEdits(_) => (
                "Abandonner les retouches de cette photo ?".into(),
                "Elles ne sont pas enregistrées. « Enregistrer une copie » les garde dans un nouveau fichier, à côté de l'original.".into(),
                "Abandonner (Entrée)",
            ),
            Confirm::DeleteAlbum(album) => (
                match self.albums.list.iter().find(|other| other.id == *album) {
                    Some(album) => format!("Supprimer l'album « {} » ?", album.name),
                    None => "Supprimer cet album ?".into(),
                },
                "Le classement de ses photos est perdu. Les photos, elles, restent dans la bibliothèque.".into(),
                "Supprimer l'album (Entrée)",
            ),
            Confirm::Trash(ids) => (
                format!("Mettre {} à la corbeille ?", words::count(ids.len(), "photo")),
                "Les fichiers quittent leur dossier pour la corbeille de l'ordinateur. Ils restent récupérables tant que la corbeille n'est pas vidée.".into(),
                "Mettre à la corbeille (Entrée)",
            ),
            Confirm::ForgetFolder(root) => (
                "Oublier ce dossier ?".into(),
                format!(
                    "{} : ses photos quittent la bibliothèque, avec les prénoms donnés à leurs visages et leur place dans les albums. Les fichiers restent dans leur dossier.",
                    root.display()
                ),
                "Oublier ce dossier (Entrée)",
            ),
            Confirm::Recompute(_, label) => (
                format!("Tout recalculer : {} ?", label.to_lowercase()),
                "Le calcul repart de zéro pour toute la bibliothèque, en arrière-plan. Les prénoms donnés aux visages sont conservés.".into(),
                "Recalculer (Entrée)",
            ),
            Confirm::ResetFaces => (
                "Effacer tous les visages et tous les prénoms ?".into(),
                "Les personnes, leurs prénoms et toutes vos corrections sont perdus définitivement. La détection repart ensuite sur toutes les photos, qui restent en place.".into(),
                "Tout effacer (Entrée)",
            ),
            Confirm::DeleteModel(_) => (
                "Supprimer ce modèle ?".into(),
                "Il faudra le télécharger de nouveau pour s'en servir.".into(),
                "Supprimer le modèle (Entrée)",
            ),
        }
    }

    /// La question en cours, par-dessus tout le reste.
    pub(super) fn render_question(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let question = self.question.as_ref()?;
        let (title, detail, yes) = self.question_said(&question.confirm);
        let cancel = button("question-cancel", "Annuler (Échap)", Look::Plain).on_click(cx.listener(|this, _, _, cx| this.decline(cx)));
        let keep = self.leaving_edits().then(|| {
            button("question-keep", "Enregistrer une copie (S)", Look::Plain).on_click(cx.listener(|this, _, _, cx| this.keep_edits(cx)))
        });
        let accept = button("question-yes", yes, Look::Danger).on_click(cx.listener(|this, _, _, cx| this.accept(cx)));
        let card = div()
            .id("question")
            .track_focus(&question.focus)
            .on_key_down(cx.listener(Self::on_question_key))
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .occlude()
            .w(px(460.0))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .bg(rgb(CARD))
            .border_1()
            .border_color(rgb(EDGE))
            .child(div().text_base().child(title))
            .child(div().text_color(rgb(MUTED)).child(detail))
            .child(div().flex().flex_wrap().justify_end().gap_2().child(cancel).children(keep).child(accept));
        Some(
            div()
                .id("question-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(VEIL))
                .child(card),
        )
    }
}
