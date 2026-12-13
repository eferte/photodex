//! Détourage dans la visionneuse : on compose une sélection avec une palette
//! d'outils — ajouter ou retirer un objet d'un clic, peindre, gommer — puis
//! on l'enregistre sur fond transparent.

use super::Gallery;
use super::icons::{ACTIVE, icon_button};
use super::viewer::to_render_image;
use crate::domain::Picture;
use crate::domain::cutout::{Click, Mask, preview};
use crate::domain::edit::{self, Stroke};
use crate::domain::ports::{ModelPack, ModelState};
use anyhow::{Context as _, Result};
use gpui::{Context, div, prelude::*, px, rgb, rgba};
use std::sync::Arc;

/// Fonctions à la demande, telles que les lots de modèles les nomment.
pub(super) const SUBJECT: &str = crate::domain::ports::feature::CUTOUT;
pub(super) const PICK: &str = crate::domain::ports::feature::SELECT;

/// Largeur des masques peints à la main quand aucun modèle n'en a fourni.
const PAINTED_WIDTH: u32 = 1024;
/// Taille du pinceau, en millièmes de la largeur : bornes et pas des boutons.
const BRUSH: (i32, i32, i32) = (4, 120, 6);

/// Outil de la palette en cours d'usage.
#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    /// Un clic ajoute l'objet qui s'y trouve.
    Add,
    /// Un clic retire l'objet qui s'y trouve.
    Remove,
    /// Peindre ce qu'il faut garder.
    Brush,
    /// Gommer ce qu'il faut enlever.
    Eraser,
}

impl Tool {
    fn hint(self) -> &'static str {
        match self {
            Tool::Add => "Cliquez sur une personne ou un objet pour l'ajouter à la sélection.",
            Tool::Remove => "Cliquez sur ce qu'il faut retirer de la sélection.",
            Tool::Brush => "Peignez ce qu'il faut garder.",
            Tool::Eraser => "Gommez ce qu'il faut enlever.",
        }
    }
}

/// Détourage en cours sur la photo affichée.
pub struct Cutout {
    /// La photo, retouches comprises ; `None` tant qu'elle se prépare.
    base: Option<Arc<Picture>>,
    /// Ce qui est sélectionné pour l'instant.
    mask: Option<Arc<Mask>>,
    /// Sélections précédentes, pour annuler.
    history: Vec<Option<Arc<Mask>>>,
    tool: Tool,
    /// Vrai tant qu'un calcul est en cours.
    busy: bool,
    note: Option<String>,
}

impl Cutout {
    /// Message en cours, pour l'indicateur d'activité.
    pub(super) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Vrai si glisser sur la photo peint (pinceau ou gomme).
    pub(super) fn paints(&self) -> bool {
        matches!(self.tool, Tool::Brush | Tool::Eraser)
    }

    pub(super) fn keeps(&self) -> bool {
        self.tool == Tool::Brush
    }
}

impl Gallery {
    pub(super) fn toggle_cutout(&mut self, cx: &mut Context<Self>) {
        if self.viewer.cutout.is_some() {
            return self.leave_cutout(cx);
        }
        let viewer = &mut self.viewer;
        let (Some(id), Some(source)) = (viewer.current(), viewer.erased.clone().or_else(|| viewer.source.clone()))
        else {
            return;
        };
        self.leave_parallax(cx);
        self.leave_avatar(cx);
        let viewer = &mut self.viewer;
        let adjustments = viewer.adjustments;
        viewer.editing = false;
        viewer.reset_view();
        viewer.render_id += 1;
        let render_id = viewer.render_id;
        viewer.cutout = Some(Cutout {
            base: None,
            mask: None,
            history: Vec::new(),
            tool: Tool::Add,
            busy: false,
            note: None,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let base = cx.background_spawn(async move { Arc::new(edit::apply(&source, &adjustments)) }).await;
            this.update(cx, |this, cx| {
                if this.viewer.current() == Some(id)
                    && this.viewer.render_id == render_id
                    && let Some(cutout) = &mut this.viewer.cutout
                {
                    cutout.base = Some(base);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Revient à la photo entière.
    pub(super) fn leave_cutout(&mut self, cx: &mut Context<Self>) {
        if self.viewer.cutout.take().is_some() {
            self.viewer.stroke = None;
            self.rerender(cx);
            cx.notify();
        }
    }

    /// Vrai si le modèle de `feature` est prêt ; sinon propose de le choisir.
    pub(super) fn model_ready(&mut self, feature: &'static str, cx: &mut Context<Self>) -> bool {
        let installed = |pack: ModelPack| pack.state == ModelState::Installed;
        let ready = self.library.chosen_pack(feature).is_some_and(installed);
        if !ready {
            self.open_chooser(feature, cx);
        }
        ready
    }

    /// Remplace la sélection par le sujet principal de la photo.
    pub(super) fn cut_subject(&mut self, cx: &mut Context<Self>) {
        if !self.model_ready(SUBJECT, cx) {
            return;
        }
        let library = self.library.clone();
        self.compute_cutout("Recherche du sujet principal…", cx, move |picture, _| library.cut_subject(picture));
    }

    /// Affine les bords de la sélection : cheveux, contours flous.
    fn refine_cutout(&mut self, cx: &mut Context<Self>) {
        if self.viewer.cutout.as_ref().is_none_or(|cutout| cutout.mask.is_none()) || !self.model_ready(PICK, cx) {
            return;
        }
        let library = self.library.clone();
        self.compute_cutout("Affinage des bords…", cx, move |picture, current| {
            library.refine_mask(picture, current.context("rien n'est sélectionné")?)
        });
    }

    /// Bouton de la souris enfoncé au point `(x, y)` de la photo.
    pub(super) fn press_cutout(&mut self, point: (f32, f32), alt: bool, cx: &mut Context<Self>) {
        let Some(cutout) = self.viewer.cutout.as_ref().filter(|cutout| !cutout.busy) else { return };
        match cutout.tool {
            // Option enfoncée : le clic fait l'inverse de l'outil.
            Tool::Add => self.click_cutout(point, !alt, cx),
            Tool::Remove => self.click_cutout(point, alt, cx),
            Tool::Brush | Tool::Eraser => {
                let radius = self.viewer.brush as f32 / 1000.0;
                self.viewer.stroke = Some(Stroke { points: vec![point], radius });
                cx.notify();
            }
        }
    }

    /// Ajoute à la sélection (`keep`) ou en retire l'objet situé sous le clic.
    fn click_cutout(&mut self, point: (f32, f32), keep: bool, cx: &mut Context<Self>) {
        if !self.model_ready(PICK, cx) {
            return;
        }
        let Some(cutout) = &mut self.viewer.cutout else { return };
        if !keep && cutout.mask.is_none() {
            cutout.note = Some("Il n'y a encore rien à retirer : ajoutez d'abord un objet.".into());
            return cx.notify();
        }
        let library = self.library.clone();
        let click = Click { x: point.0, y: point.1, keep: true };
        let note = if keep { "Sélection de l'objet…" } else { "Retrait de l'objet…" };
        self.compute_cutout(note, cx, move |picture, current| {
            let object = library.pick_object(picture, &[click])?;
            Ok(match current {
                Some(current) => current.merged(&object, keep),
                None => object,
            })
        });
    }

    /// Fin d'un trait de pinceau ou de gomme : il s'ajoute à la sélection ou s'en retire.
    pub(super) fn paint_cutout(&mut self, stroke: Stroke, cx: &mut Context<Self>) {
        let Some(cutout) = &mut self.viewer.cutout else { return };
        let Some(base) = &cutout.base else { return };
        let keep = cutout.keeps();
        let blank = || Mask::blank(PAINTED_WIDTH, PAINTED_WIDTH * base.height / base.width.max(1));
        let current = cutout.mask.as_deref().cloned().unwrap_or_else(blank);
        self.set_mask(Some(Arc::new(current.painted(&stroke, keep))), cx);
    }

    /// Change de sélection en mémorisant la précédente, et la montre.
    fn set_mask(&mut self, mask: Option<Arc<Mask>>, cx: &mut Context<Self>) {
        let Some(cutout) = &mut self.viewer.cutout else { return };
        cutout.history.push(cutout.mask.take());
        cutout.mask = mask;
        cutout.note = None;
        self.show_mask(cx);
    }

    /// Revient à la sélection précédente.
    fn undo_cutout(&mut self, cx: &mut Context<Self>) {
        let Some(cutout) = self.viewer.cutout.as_mut().filter(|cutout| !cutout.busy) else { return };
        let Some(previous) = cutout.history.pop() else { return };
        cutout.mask = previous;
        cutout.note = None;
        self.show_mask(cx);
    }

    /// Affiche la sélection courante sur damier, ou la photo entière s'il n'y en a pas.
    fn show_mask(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(cutout) = &self.viewer.cutout else { return };
        let (Some(base), Some(mask)) = (cutout.base.clone(), cutout.mask.clone()) else {
            // Le rendu de la photo entière ne doit pas être pris pour un rendu
            // de retouche ordinaire : on garde le détourage ouvert.
            let kept = self.viewer.cutout.take();
            self.rerender(cx);
            self.viewer.cutout = kept;
            return;
        };
        self.viewer.render_id += 1;
        let render_id = self.viewer.render_id;
        cx.spawn(async move |this, cx| {
            let shown = cx.background_spawn(async move { to_render_image(preview(&base, &mask)) }).await;
            this.update(cx, |this, cx| {
                if this.viewer.render_id != render_id || this.viewer.cutout.is_none() {
                    return cx.drop_image(shown, None);
                }
                if let Some(previous) = this.viewer.picture.replace(shown) {
                    cx.drop_image(previous, None);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Lance `select` en arrière-plan ; il reçoit la photo et la sélection
    /// courante, et rend la nouvelle sélection.
    fn compute_cutout(
        &mut self,
        note: &str,
        cx: &mut Context<Self>,
        select: impl FnOnce(&Picture, Option<&Mask>) -> Result<Mask> + Send + 'static,
    ) {
        let Some(id) = self.viewer.current() else { return };
        let Some(cutout) = self.viewer.cutout.as_mut().filter(|cutout| !cutout.busy) else { return };
        let Some(base) = cutout.base.clone() else { return };
        let current = cutout.mask.clone();
        cutout.busy = true;
        cutout.note = Some(note.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let computed =
                cx.background_spawn(async move { select(&base, current.as_deref()) }).await;
            this.update(cx, |this, cx| {
                if this.viewer.current() != Some(id) {
                    return;
                }
                let Some(cutout) = &mut this.viewer.cutout else { return };
                cutout.busy = false;
                match computed {
                    Ok(mask) if mask.coverage() < 0.0005 => {
                        cutout.note = Some("Rien n'a été trouvé à cet endroit.".into());
                        cx.notify();
                    }
                    Ok(mask) => this.set_mask(Some(Arc::new(mask)), cx),
                    Err(err) => {
                        cutout.note = Some(super::words::said(&err));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Enregistre la sélection en PNG à fond transparent, à côté de la photo.
    fn export_cutout(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.viewer.current() else { return };
        let Some(cutout) = self.viewer.cutout.as_mut().filter(|cutout| !cutout.busy) else { return };
        let (Some(base), Some(mask)) = (cutout.base.clone(), cutout.mask.clone()) else { return };
        cutout.busy = true;
        cutout.note = Some("Enregistrement…".into());
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { library.export_cutout(id, &base, &mask) }).await;
            this.update(cx, |this, cx| {
                let note = match &saved {
                    Ok(path) => {
                        cx.reveal_path(path);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        format!("Image détourée enregistrée à côté de la photo : {name}")
                    }
                    Err(err) => super::words::said(&err),
                };
                if let Some(cutout) = &mut this.viewer.cutout {
                    cutout.busy = false;
                    cutout.note = Some(note);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn pick_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if let Some(cutout) = &mut self.viewer.cutout {
            cutout.tool = tool;
            cutout.note = None;
            cx.notify();
        }
    }

    fn resize_brush(&mut self, steps: i32, cx: &mut Context<Self>) {
        let (smallest, largest, step) = BRUSH;
        self.viewer.brush = (self.viewer.brush + steps * step).clamp(smallest, largest);
        cx.notify();
    }

    /// Palette d'outils, à gauche de la photo.
    pub(super) fn render_cutout_palette(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let cutout = self.viewer.cutout.as_ref()?;
        let tool = |id: &'static str, icon: &'static str, label: &'static str, tool: Tool, cx: &mut Context<Self>| {
            icon_button(id, icon, label)
                .when(cutout.tool == tool, |button| button.bg(rgb(ACTIVE)))
                .aria_selected(cutout.tool == tool)
                .on_click(cx.listener(move |this, _, _, cx| this.pick_tool(tool, cx)))
        };
        let line = || div().h(px(1.0)).my_1().bg(rgb(0x4a4a4a));
        let selected = cutout.mask.is_some();
        Some(
            div()
                .id("cutout-palette")
                .occlude()
                .absolute()
                .top(px(12.0))
                .left(px(12.0))
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .p_1()
                .rounded_lg()
                .bg(rgba(0x202020f0))
                .border_1()
                .border_color(rgb(0x4a4a4a))
                .child(tool("tool-add", "circle-plus", "Ajouter un objet d'un clic", Tool::Add, cx))
                .child(tool("tool-remove", "circle-minus", "Retirer un objet d'un clic", Tool::Remove, cx))
                .child(tool("tool-brush", "brush", "Pinceau : peindre ce qu'il faut garder", Tool::Brush, cx))
                .child(tool("tool-eraser", "eraser", "Gomme : effacer ce qu'il faut enlever", Tool::Eraser, cx))
                .when(cutout.paints(), |palette| {
                    palette
                        .child(line())
                        .child(
                            icon_button("brush-larger", "plus", "Pinceau plus large")
                                .on_click(cx.listener(|this, _, _, cx| this.resize_brush(1, cx))),
                        )
                        .child(div().text_xs().text_color(rgb(0x909090)).child(self.viewer.brush.to_string()))
                        .child(
                            icon_button("brush-smaller", "minus", "Pinceau plus fin")
                                .on_click(cx.listener(|this, _, _, cx| this.resize_brush(-1, cx))),
                        )
                })
                .child(line())
                .child(
                    icon_button("cutout-subject", "person-standing", "Sélectionner le sujet principal")
                        .on_click(cx.listener(|this, _, _, cx| this.cut_subject(cx))),
                )
                .child(
                    icon_button("cutout-refine", "wand-sparkles", "Affiner les bords : cheveux, contours flous")
                        .when(!selected, |button| button.opacity(0.35))
                        .on_click(cx.listener(|this, _, _, cx| this.refine_cutout(cx))),
                )
                .child(
                    icon_button("cutout-undo", "undo-2", "Annuler la dernière correction")
                        .when(cutout.history.is_empty(), |button| button.opacity(0.35))
                        .on_click(cx.listener(|this, _, _, cx| this.undo_cutout(cx))),
                )
                .child(
                    icon_button("cutout-reset", "rotate-ccw", "Tout désélectionner")
                        .when(!selected, |button| button.opacity(0.35))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.viewer.cutout.as_ref().is_some_and(|cutout| cutout.mask.is_some()) {
                                this.set_mask(None, cx);
                            }
                        })),
                )
                .child(line())
                .child(
                    icon_button("cutout-save", "download", "Enregistrer en PNG à fond transparent")
                        .when(selected, |button| button.bg(rgb(ACTIVE)))
                        .when(!selected, |button| button.opacity(0.35))
                        .on_click(cx.listener(|this, _, _, cx| this.export_cutout(cx))),
                ),
        )
    }

    /// Bandeau en bas de la photo : la consigne de l'outil, ou le dernier message.
    pub(super) fn render_cutout_bar(&self) -> Option<impl IntoElement + use<>> {
        let cutout = self.viewer.cutout.as_ref()?;
        let text = cutout.note.clone().unwrap_or_else(|| cutout.tool.hint().to_string());
        Some(div().absolute().bottom_0().left_0().right_0().px_3().py_2().bg(rgba(0x000000c0)).child(text))
    }
}
