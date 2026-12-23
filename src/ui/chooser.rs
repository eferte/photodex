//! Fenêtre de choix du modèle d'une fonction à la demande : elle retient le
//! choix, suit le téléchargement et lance la fonction dès que le modèle est là.

use super::palette::{ACCENT, CARD, EDGE, ERROR, LINE, MUTED, SOFT, VEIL};
use super::button::{button, Look};
use super::Gallery;
use super::parallax::{DEPTH, ERASE, UPSCALE};
use super::settings::{megabytes, progress_bar, seconds};
use crate::domain::ports::{ModelPack, ModelState};
use gpui::{Context, div, prelude::*, px, rgb, rgba};

/// Fenêtre qui propose les modèles possibles pour une fonction.
pub struct Chooser {
    feature: &'static str,
    /// Modèle choisi, en cours de téléchargement : la fonction démarre dès qu'il est là.
    awaited: Option<&'static str>,
    note: Option<String>,
}

impl Gallery {
    pub(super) fn open_chooser(&mut self, feature: &'static str, cx: &mut Context<Self>) {
        self.chooser = Some(Chooser { feature, awaited: None, note: None });
        cx.notify();
    }

    pub(super) fn close_chooser(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        self.chooser.take().is_some()
    }

    /// L'utilisateur a choisi un modèle : on le retient, et on le télécharge s'il manque.
    pub(super) fn pick_model(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let chosen = self.library.choose_model(id);
        if let Some(chooser) = &mut self.chooser {
            match chosen {
                Ok(()) => chooser.awaited = Some(id),
                Err(err) => chooser.note = Some(super::words::said(&err)),
            }
        }
        self.packs = self.library.model_packs();
        self.resume_chooser(cx);
        cx.notify();
    }

    /// Lance la fonction dès que le modèle choisi est installé.
    pub(super) fn resume_chooser(&mut self, cx: &mut Context<Self>) {
        let Some(Chooser { feature, awaited: Some(awaited), .. }) = self.chooser else { return };
        let installed = |pack: &ModelPack| pack.id == awaited && pack.state == ModelState::Installed;
        if !self.packs.iter().any(installed) {
            return;
        }
        self.chooser = None;
        if self.viewer.current().is_none() {
            return;
        }
        match feature {
            DEPTH => self.start_parallax(cx),
            super::cutout::SUBJECT => self.cut_subject(cx),
            ERASE => self.viewer.smart_erase = true,
            UPSCALE => self.save_upscaled(cx),
            super::avatar::AVATAR => self.restyle_avatar(cx),
            // Sélection au clic : le modèle est prêt, à l'utilisateur de cliquer.
            _ => cx.notify(),
        }
    }

    fn render_choice(&self, pack: &ModelPack, awaited: bool, cx: &mut Context<Self>) -> gpui::Div {
        let id = pack.id;
        let pick = |label: &'static str, cx: &mut Context<Self>| {
            button(("pick", pack.size as usize), label, Look::Main)
                .on_click(cx.listener(move |this, _, _, cx| this.pick_model(id, cx)))
        };
        let state = match &pack.state {
            ModelState::Installed => div().child(pick("Utiliser", cx)),
            ModelState::Missing => div().child(pick("Télécharger et utiliser", cx)),
            ModelState::Downloading(progress) => div()
                .flex()
                .items_center()
                .gap_2()
                .child(progress_bar(*progress))
                .child(format!("{:.0} %", progress * 100.0)),
            ModelState::Failed(reason) => div()
                .flex()
                .flex_col()
                .items_end()
                .gap_1()
                .child(pick("Réessayer", cx))
                .child(div().text_xs().text_color(rgb(ERROR)).child(reason.clone())),
        };
        let duration = match self.library.machine() {
            Some(machine) => {
                format!("environ {} par photo sur ce poste", seconds(machine.estimate(pack.reference_seconds)))
            }
            None => "durée en cours d'estimation".to_string(),
        };
        let installed = if pack.state == ModelState::Installed { " · déjà téléchargé" } else { "" };
        let source = self.library.model_sources().into_iter().next().unwrap_or_default();
        let addresses = pack.files.iter().map(|file| {
            div()
                .text_xs()
                .text_color(rgb(0x6f8fb0))
                .child(format!("{}/{file}", source.trim_end_matches('/')))
        });
        div()
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(if awaited { rgb(ACCENT) } else { rgb(LINE) })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(pack.title)
                    .child(div().text_color(rgb(SOFT)).child(format!(
                        "{} · {duration}{installed}",
                        megabytes(pack.size)
                    )))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(pack.purpose))
                    .children(addresses),
            )
            .child(state)
    }

    /// Fenêtre de choix du modèle, par-dessus tout le reste.
    pub(super) fn render_chooser(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let chooser = self.chooser.as_ref()?;
        let choices: Vec<_> = self
            .packs
            .iter()
            .filter(|pack| pack.feature == Some(chooser.feature))
            .map(|pack| self.render_choice(pack, chooser.awaited == Some(pack.id), cx))
            .collect();
        let waiting = chooser.awaited.map(|_| "La fonction démarrera dès la fin du téléchargement.");
        Some(
            div()
                .id("chooser")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .bg(rgba(VEIL))
                .child(super::scroll::scrolled(
                    div()
                        .id("chooser-card")
                        .w(px(680.0))
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_4()
                        .rounded_lg()
                        .bg(rgb(CARD))
                        .border_1()
                        .border_color(rgb(EDGE))
                        .child(div().text_base().child(match chooser.feature {
                            UPSCALE => "Quel agrandissement ?",
                            _ => "Cette fonction a besoin d'un modèle d'IA",
                        }))
                        .child(div().text_color(rgb(MUTED)).child(
                            "Il est téléchargé une fois, vérifié, puis tout se calcule sur ce poste. \
                             Vous pourrez en changer ou le supprimer plus tard.",
                        ))
                        .children(choices)
                        .children(chooser.note.clone().map(|note| div().text_color(rgb(ERROR)).child(note)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().text_color(rgb(MUTED)).children(waiting))
                                .child(button("chooser-close", "Fermer", Look::Plain).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.close_chooser(cx);
                                    },
                                ))),
                        ),
                    &self.dialog_scroll,
                )),
        )
    }
}
