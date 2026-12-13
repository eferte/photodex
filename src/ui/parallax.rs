//! Effet de parallaxe dans la visionneuse.

use super::Gallery;
use super::icons::icon_button;
use super::viewer::to_render_image;
use crate::domain::Picture;
use crate::domain::edit;
use crate::domain::parallax::{DepthMap, shift};
use crate::domain::ports::{ModelPack, ModelState};
use gpui::{Context, div, prelude::*, rgb, rgba};
use std::sync::Arc;

use crate::domain::ports::feature;

pub(super) const DEPTH: &str = feature::DEPTH;
pub(super) const ERASE: &str = feature::ERASE;
pub(super) const UPSCALE: &str = feature::UPSCALE;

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

    /// Calcule le relief de la photo affichée, puis montre l'effet.
    pub(super) fn start_parallax(&mut self, cx: &mut Context<Self>) {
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
}
