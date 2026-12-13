//! Effet de parallaxe dans la visionneuse, et fenêtre de choix du modèle
//! d'une fonction à la demande.

use super::Gallery;
use super::icons::icon_button;
use super::settings::{action, megabytes, progress_bar, seconds};
use super::viewer::to_render_image;
use crate::domain::Picture;
use crate::domain::edit;
use crate::domain::parallax::{DepthMap, shift};
use crate::domain::ports::{ModelPack, ModelState};
use gpui::{Context, div, prelude::*, px, rgb, rgba};
use std::sync::Arc;

/// Fonction « relief d'une photo », telle que les lots de modèles la nomment.
const DEPTH: &str = "depth";
pub(super) const ERASE: &str = "erase";
pub(super) const UPSCALE: &str = "upscale";

/// Effet de parallaxe en cours sur la photo affichée.
pub struct Parallax {
    /// La photo, retouches comprises, et son relief ; `None` pendant le calcul.
    scene: Option<(Arc<Picture>, Arc<DepthMap>)>,
    /// Point de vue demandé par la souris, de -1 à 1 dans chaque direction.
    wanted: (f32, f32),
    /// Vrai tant qu'une vue est en cours de calcul.
    rendering: bool,
    note: Option<String>,
}

/// Fenêtre qui propose les modèles possibles pour une fonction.
pub struct Chooser {
    feature: &'static str,
    /// Modèle choisi, en cours de téléchargement : la fonction démarre dès qu'il est là.
    awaited: Option<&'static str>,
    note: Option<String>,
}

impl Parallax {
    /// Message en cours, pour l'indicateur d'activité.
    pub(super) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}

impl Gallery {
    pub(super) fn toggle_parallax(&mut self, cx: &mut Context<Self>) {
        if self.viewer.parallax.is_some() {
            return self.leave_parallax(cx);
        }
        self.leave_cutout(cx);
        self.leave_avatar(cx);
        let installed = |pack: ModelPack| pack.state == ModelState::Installed;
        if self.library.chosen_pack(DEPTH).is_some_and(installed) {
            self.start_parallax(cx);
        } else {
            self.open_chooser(DEPTH, cx);
        }
    }

    /// Revient à la photo fixe.
    pub(super) fn leave_parallax(&mut self, cx: &mut Context<Self>) {
        if self.viewer.parallax.take().is_some() {
            self.rerender(cx);
            cx.notify();
        }
    }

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

    /// Calcule le relief de la photo affichée, puis montre l'effet.
    fn start_parallax(&mut self, cx: &mut Context<Self>) {
        let viewer = &mut self.viewer;
        let (Some(id), Some(source)) = (viewer.current(), viewer.erased.clone().or_else(|| viewer.source.clone()))
        else {
            return;
        };
        let adjustments = viewer.adjustments;
        viewer.editing = false;
        viewer.reset_view();
        // Annule un rendu de retouche encore en route : il écraserait l'effet.
        viewer.render_id += 1;
        let render_id = viewer.render_id;
        viewer.parallax = Some(Parallax {
            scene: None,
            wanted: (0.0, 0.0),
            rendering: false,
            note: Some("Calcul du relief de la photo…".into()),
        });
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let computed = cx
                .background_spawn(async move {
                    let picture = edit::apply(&source, &adjustments);
                    library.depth(&picture).map(|depth| (Arc::new(picture), Arc::new(depth)))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.viewer.current() != Some(id) || this.viewer.render_id != render_id {
                    return;
                }
                let Some(parallax) = &mut this.viewer.parallax else { return };
                match computed {
                    Ok(scene) => {
                        parallax.scene = Some(scene);
                        parallax.note = None;
                        this.render_parallax(cx);
                    }
                    Err(err) => parallax.note = Some(super::words::said(&err)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// La souris est au point `(x, y)` de la photo (en fractions) : le point de vue suit.
    pub(super) fn aim_parallax(&mut self, point: (f32, f32), cx: &mut Context<Self>) {
        let Some(parallax) = &mut self.viewer.parallax else { return };
        parallax.wanted = ((point.0 - 0.5) * 2.0, (point.1 - 0.5) * 2.0);
        self.render_parallax(cx);
    }

    /// Calcule en arrière-plan la vue demandée ; une seule à la fois, la
    /// dernière demande l'emporte.
    fn render_parallax(&mut self, cx: &mut Context<Self>) {
        let render_id = self.viewer.render_id;
        let Some(parallax) = &mut self.viewer.parallax else { return };
        let Some((picture, depth)) = parallax.scene.clone() else { return };
        if parallax.rendering {
            return;
        }
        parallax.rendering = true;
        let aimed = parallax.wanted;
        cx.spawn(async move |this, cx| {
            let view = cx
                .background_spawn(async move {
                    to_render_image(shift(&picture, &depth, aimed.0, aimed.1))
                })
                .await;
            this.update(cx, |this, cx| {
                let current = this.viewer.render_id == render_id;
                let Some(parallax) = this.viewer.parallax.as_mut().filter(|_| current) else {
                    // L'effet a été quitté entre-temps : cette vue ne sert plus.
                    return cx.drop_image(view, None);
                };
                parallax.rendering = false;
                let moved = parallax.wanted != aimed;
                if let Some(previous) = this.viewer.picture.replace(view) {
                    cx.drop_image(previous, None);
                }
                if moved {
                    this.render_parallax(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Enregistre l'effet en page HTML autonome, à côté de la photo.
    fn export_parallax(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.viewer.current() else { return };
        let Some(parallax) = &mut self.viewer.parallax else { return };
        let Some((picture, depth)) = parallax.scene.clone() else { return };
        parallax.note = Some("Enregistrement…".into());
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move { library.export_parallax(id, &picture, &depth) })
                .await;
            this.update(cx, |this, cx| {
                let note = match &saved {
                    Ok(path) => {
                        cx.reveal_path(path);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        format!("Page enregistrée à côté de la photo : {name}")
                    }
                    Err(err) => super::words::said(&err),
                };
                if let Some(parallax) = &mut this.viewer.parallax {
                    parallax.note = Some(note);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Bandeau en bas de la photo pendant l'effet : consigne et actions.
    pub(super) fn render_parallax_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let parallax = self.viewer.parallax.as_ref()?;
        let hint = "Bougez la souris sur la photo pour changer de point de vue.".to_string();
        let model = self.library.chosen_pack(DEPTH).map(|pack| pack.title).unwrap_or_default();
        Some(
            div()
                .id("parallax-bar")
                .occlude()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .bg(rgba(0x000000c0))
                .child(div().flex_1().min_w_0().child(parallax.note.clone().unwrap_or(hint)))
                .child(div().text_xs().text_color(rgb(0xc0c0c0)).child(model))
                .child(icon_button("parallax-model", "settings", "Changer de modèle de relief").on_click(
                    cx.listener(|this, _, _, cx| this.open_chooser(DEPTH, cx)),
                ))
                .when(parallax.scene.is_some(), |bar| {
                    bar.child(
                        icon_button("parallax-save", "file-code", "Enregistrer en page HTML autonome")
                            .bg(rgb(0x2f4f7f))
                            .on_click(cx.listener(|this, _, _, cx| this.export_parallax(cx))),
                    )
                }),
        )
    }

    fn render_choice(&self, pack: &ModelPack, awaited: bool, cx: &mut Context<Self>) -> gpui::Div {
        let id = pack.id;
        let pick = |label: &'static str, cx: &mut Context<Self>| {
            action(("pick", pack.size as usize), label)
                .bg(rgb(0x2f4f7f))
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
                .child(div().text_xs().text_color(rgb(0xe07a7a)).child(reason.clone())),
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
            .border_color(if awaited { rgb(0x4a8fe0) } else { rgb(0x3a3a3a) })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(pack.title)
                    .child(div().text_color(rgb(0xc0c0c0)).child(format!(
                        "{} · {duration}{installed}",
                        megabytes(pack.size)
                    )))
                    .child(div().text_xs().text_color(rgb(0x909090)).child(pack.purpose))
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
                .bg(rgba(0x000000b0))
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
                        .bg(rgb(0x202020))
                        .border_1()
                        .border_color(rgb(0x4a4a4a))
                        .child(div().text_base().child(match chooser.feature {
                            UPSCALE => "Quel agrandissement ?",
                            _ => "Cette fonction a besoin d'un modèle d'IA",
                        }))
                        .child(div().text_color(rgb(0x909090)).child(
                            "Il est téléchargé une fois, vérifié, puis tout se calcule sur ce poste. \
                             Vous pourrez en changer ou le supprimer plus tard.",
                        ))
                        .children(choices)
                        .children(chooser.note.clone().map(|note| div().text_color(rgb(0xe07a7a)).child(note)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().text_color(rgb(0x909090)).children(waiting))
                                .child(action("chooser-close", "Fermer").on_click(cx.listener(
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
