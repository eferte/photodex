//! Visionneuse : une photo par-dessus la grille, entière par défaut, avec zoom,
//! déplacement, visages nommables et panneau de retouche ([`super::editor`]).

use super::Gallery;
use super::icons::{ACTIVE, busy_overlay, icon_button, separator};
use super::text_input::{KeyOutcome, TextInput};
use super::editor::Slider;
use crate::domain::edit::{self, Adjustments, Stroke};
use crate::domain::{FaceId, FaceTag, MediaId, Picture};
use gpui::{
    Animation, AnimationExt, App, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, RenderImage, ScrollEvent, Stateful, Window, div, img, prelude::*, px, rgb,
};
use std::sync::Arc;
use std::time::Duration;

/// Durée d'une photo du diaporama, et de son fondu d'apparition.
const SLIDE: Duration = Duration::from_secs(4);
const FADE: Duration = Duration::from_millis(700);

/// Côté maximal de l'image affichée ; au-delà, elle est réduite au chargement.
const MAX_SIDE: u32 = 2560;
/// Zoom par cran de molette (20 %) et par point de défilement au trackpad.
const WHEEL_STEP: f32 = 0.18;
const TRACKPAD_STEP: f32 = 0.006;
const HEADER: f32 = 44.0;
pub(super) const PANEL: f32 = 280.0;
/// Déplacement d'une photo zoomée par appui sur Maj et une flèche, en points.
const PAN_STEP: f32 = 80.0;
const MAX_ZOOM: f32 = 12.0;
/// Côté minimal, en pixels d'écran, d'un cadre de visage tracé à la main.
const MIN_DRAWN: f32 = 8.0;

/// Nombre de prénoms proposés sous le champ du nom.
const MAX_NAME_CHOICES: usize = 8;

/// Visage dont on saisit le nom.
#[derive(Clone, Copy, PartialEq)]
enum Naming {
    /// Visage déjà enregistré.
    Known(FaceId),
    /// Cadre que l'utilisateur vient de tracer, en fractions de l'image.
    Drawn([f32; 4]),
}

/// Ce que la visionneuse fait de la photo affichée. Les outils s'excluent :
/// en ouvrir un referme celui qui était ouvert.
pub(super) enum Mode {
    /// La photo, telle quelle.
    View,
    /// Panneau de retouche ouvert.
    Edit,
    Parallax(super::parallax::Parallax),
    Cutout(super::cutout::Cutout),
    Avatar(super::avatar::Avatar),
}

pub struct Viewer {
    /// Média affiché ; `None` quand la visionneuse est fermée.
    current: Option<MediaId>,
    /// Image chargée, avant retouches.
    pub(super) source: Option<Arc<Picture>>,
    /// La source après passage de la gomme ; `None` tant qu'on n'a rien effacé.
    pub(super) erased: Option<Arc<Picture>>,
    /// Traits de gomme déjà appliqués, dans l'ordre.
    pub(super) strokes: Vec<Stroke>,
    /// Retouches telles qu'à la dernière copie enregistrée (réglages et
    /// nombre de traits de gomme) : au-delà, il y a du travail à perdre.
    pub(super) kept: (Adjustments, usize),
    /// Trait de gomme en cours de tracé.
    pub(super) stroke: Option<Stroke>,
    /// États de retouche précédents (pour annuler) et annulés (pour rétablir).
    earlier: Vec<(Adjustments, Vec<Stroke>)>,
    later: Vec<(Adjustments, Vec<Stroke>)>,
    /// Vrai quand glisser sur la photo passe la gomme.
    pub(super) erasing: bool,
    /// Vrai quand la gomme réinvente le fond avec un modèle au lieu d'étaler les alentours.
    pub(super) smart_erase: bool,
    /// Taille de la gomme, en millièmes de la largeur de l'image.
    pub(super) brush: i32,
    /// Curseur du panneau de retouche en cours de déplacement.
    pub(super) slider: Option<Slider>,
    /// Image affichée : la source avec les retouches en cours.
    pub(super) picture: Option<Arc<RenderImage>>,
    /// Numéro du dernier rendu demandé, pour ignorer les rendus périmés.
    pub(super) render_id: u64,
    /// Ce que la visionneuse fait de la photo : un seul outil à la fois.
    pub(super) mode: Mode,
    /// Diaporama en cours : son numéro (pour arrêter le défilement précédent)
    /// et s'il défile ou s'il est en pause.
    slideshow: Option<(u64, bool)>,
    slideshows: u64,
    /// Panneau d'informations, quand il est ouvert : la photo décrite et ses informations.
    info: Option<(MediaId, Vec<(String, String)>)>,
    /// 1 = image entière dans la fenêtre.
    zoom: f32,
    /// Décalage de l'image par rapport au centre, en pixels d'écran.
    pan: (f32, f32),
    drag_from: Option<Point<Pixels>>,
    faces: Vec<FaceTag>,
    show_faces: bool,
    naming: Option<Naming>,
    /// Vrai quand glisser sur la photo trace un cadre de visage au lieu de la déplacer.
    drawing: bool,
    /// Coins du cadre en cours de tracé, en pixels de la zone d'affichage.
    draft: Option<((f32, f32), (f32, f32))>,
    face_name: TextInput,
    /// Prénoms proposés pour le visage à nommer, les plus probables d'abord,
    /// avec leur ressemblance quand elle est connue.
    name_choices: Vec<(String, Option<f32>)>,
    /// Prénom de la liste sous le curseur du clavier.
    name_choice: Option<usize>,
    /// Vrai dès que le champ a été modifié : la liste suit alors ce qui est tapé.
    name_typed: bool,
    pub(super) adjustments: Adjustments,
    /// Dernier message de l'éditeur (copie enregistrée, erreur).
    pub(super) message: Option<String>,
    focus: FocusHandle,
}

impl Viewer {
    pub(super) fn editing(&self) -> bool {
        matches!(self.mode, Mode::Edit)
    }

    /// Referme le panneau de retouche, s'il est ouvert.
    pub(super) fn stop_editing(&mut self) {
        if self.editing() {
            self.mode = Mode::View;
        }
    }

    pub(super) fn parallax(&self) -> Option<&super::parallax::Parallax> {
        if let Mode::Parallax(parallax) = &self.mode { Some(parallax) } else { None }
    }

    pub(super) fn parallax_mut(&mut self) -> Option<&mut super::parallax::Parallax> {
        if let Mode::Parallax(parallax) = &mut self.mode { Some(parallax) } else { None }
    }

    /// Quitte l'effet s'il est en cours, et le rend.
    pub(super) fn take_parallax(&mut self) -> Option<super::parallax::Parallax> {
        if !matches!(self.mode, Mode::Parallax(_)) {
            return None;
        }
        match std::mem::replace(&mut self.mode, Mode::View) {
            Mode::Parallax(parallax) => Some(parallax),
            _ => None,
        }
    }

    pub(super) fn cutout(&self) -> Option<&super::cutout::Cutout> {
        if let Mode::Cutout(cutout) = &self.mode { Some(cutout) } else { None }
    }

    pub(super) fn cutout_mut(&mut self) -> Option<&mut super::cutout::Cutout> {
        if let Mode::Cutout(cutout) = &mut self.mode { Some(cutout) } else { None }
    }

    /// Quitte l'effet s'il est en cours, et le rend.
    pub(super) fn take_cutout(&mut self) -> Option<super::cutout::Cutout> {
        if !matches!(self.mode, Mode::Cutout(_)) {
            return None;
        }
        match std::mem::replace(&mut self.mode, Mode::View) {
            Mode::Cutout(cutout) => Some(cutout),
            _ => None,
        }
    }

    pub(super) fn avatar(&self) -> Option<&super::avatar::Avatar> {
        if let Mode::Avatar(avatar) = &self.mode { Some(avatar) } else { None }
    }

    pub(super) fn avatar_mut(&mut self) -> Option<&mut super::avatar::Avatar> {
        if let Mode::Avatar(avatar) = &mut self.mode { Some(avatar) } else { None }
    }

    /// Quitte l'effet s'il est en cours, et le rend.
    pub(super) fn take_avatar(&mut self) -> Option<super::avatar::Avatar> {
        if !matches!(self.mode, Mode::Avatar(_)) {
            return None;
        }
        match std::mem::replace(&mut self.mode, Mode::View) {
            Mode::Avatar(avatar) => Some(avatar),
            _ => None,
        }
    }

    /// Vrai quand un effet (parallaxe, détourage, avatar) remplace la photo.
    pub(super) fn in_effect(&self) -> bool {
        matches!(self.mode, Mode::Parallax(_) | Mode::Cutout(_) | Mode::Avatar(_))
    }

    pub fn new(cx: &mut App) -> Self {
        Self {
            current: None,
            source: None,
            erased: None,
            strokes: Vec::new(),
            kept: (Adjustments::default(), 0),
            stroke: None,
            earlier: Vec::new(),
            later: Vec::new(),
            erasing: false,
            smart_erase: false,
            brush: 20,
            slider: None,
            picture: None,
            render_id: 0,
            mode: Mode::View,
            slideshow: None,
            slideshows: 0,
            info: None,
            zoom: 1.0,
            pan: (0.0, 0.0),
            drag_from: None,
            faces: Vec::new(),
            show_faces: true,
            naming: None,
            drawing: false,
            draft: None,
            face_name: TextInput::new(cx),
            name_choices: Vec::new(),
            name_choice: None,
            name_typed: false,
            adjustments: Adjustments::default(),
            message: None,
            focus: cx.focus_handle(),
        }
    }

    pub(super) fn current(&self) -> Option<MediaId> {
        self.current
    }

    pub(super) fn focus_root(&self, window: &mut Window, cx: &mut gpui::App) {
        self.focus.focus(window, cx);
    }

    /// Vrai si le focus est dans la visionneuse (elle-même ou l'un de ses champs).
    pub(super) fn has_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// Taille à l'écran de l'image entière, puis position et taille avec le zoom.
    fn frame(&self, image: (f32, f32), stage: (f32, f32)) -> (f32, f32, f32, f32) {
        let fit = (stage.0 / image.0).min(stage.1 / image.1);
        let (w, h) = (image.0 * fit * self.zoom, image.1 * fit * self.zoom);
        ((stage.0 - w) / 2.0 + self.pan.0, (stage.1 - h) / 2.0 + self.pan.1, w, h)
    }

    /// Change le zoom en gardant fixe le point `anchor` (relatif au centre).
    fn zoom_by(&mut self, factor: f32, anchor: (f32, f32)) {
        let zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        let ratio = zoom / self.zoom;
        self.pan = (
            anchor.0 - (anchor.0 - self.pan.0) * ratio,
            anchor.1 - (anchor.1 - self.pan.1) * ratio,
        );
        self.zoom = zoom;
    }

    /// Empêche de faire sortir l'image de la zone d'affichage.
    fn clamp_pan(&mut self, image: (f32, f32), stage: (f32, f32)) {
        let (_, _, w, h) = self.frame(image, stage);
        let (max_x, max_y) = (((w - stage.0) / 2.0).max(0.0), ((h - stage.1) / 2.0).max(0.0));
        self.pan = (self.pan.0.clamp(-max_x, max_x), self.pan.1.clamp(-max_y, max_y));
    }

    pub(super) fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = (0.0, 0.0);
    }
}

/// Position de la souris dans la zone d'affichage (sous l'en-tête).
fn stage_point(position: Point<Pixels>) -> (f32, f32) {
    (f32::from(position.x), f32::from(position.y) - HEADER)
}

pub(super) fn to_render_image(picture: Picture) -> Arc<RenderImage> {
    let mut bgra = picture.rgba;
    bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.swap(0, 2));
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, bgra)
        .expect("dimensions cohérentes");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

impl Gallery {
    pub(super) fn open_viewer(&mut self, id: MediaId, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer.focus.focus(window, cx);
        self.show(Some(id), cx);
    }

    /// Affiche `id` (ou ferme avec `None`) et charge son image en arrière-plan.
    pub(super) fn show(&mut self, id: Option<MediaId>, cx: &mut Context<Self>) {
        // Le curseur de la grille suit la photo montrée, pour y revenir à la fermeture.
        if let Some(position) = id.and_then(|id| self.ids.iter().position(|&other| other == id)) {
            self.point_at_cell(position);
        }
        let viewer = &mut self.viewer;
        if id.is_none() {
            viewer.slideshow = None;
        }
        viewer.current = id;
        viewer.source = None;
        viewer.erased = None;
        viewer.strokes.clear();
        viewer.kept = (Adjustments::default(), 0);
        viewer.stroke = None;
        viewer.earlier.clear();
        viewer.later.clear();
        viewer.erasing = false;
        // Le panneau de retouche reste ouvert d'une photo à l'autre ; un effet, non.
        if !viewer.editing() {
            viewer.mode = Mode::View;
        }
                                viewer.render_id += 1;
        viewer.adjustments = Adjustments::default();
        viewer.message = None;
        viewer.naming = None;
        viewer.drawing = false;
        viewer.draft = None;
        viewer.reset_view();
        viewer.faces = id.and_then(|id| self.catalog.faces_in(id).ok()).unwrap_or_default();
        if let Some(previous) = viewer.picture.take() {
            cx.drop_image(previous, None);
        }
        cx.notify();
        let Some(id) = id else { return };
        let library = self.library.clone();
        Self::background(cx, move || library.picture(id, MAX_SIDE), move |this, loaded, cx| {
            // L'utilisateur est peut-être déjà passé à une autre photo.
            if this.viewer.current != Some(id) {
                return;
            }
            match loaded {
                Ok(picture) => {
                    this.viewer.source = Some(Arc::new(picture));
                    this.rerender(cx);
                }
                Err(err) => this.viewer.message = Some(super::words::said(&err)),
            }
            cx.notify();
        });
    }

    /// Recalcule en arrière-plan l'image affichée à partir de la source et des retouches.
    pub(super) fn rerender(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.viewer.erased.clone().or_else(|| self.viewer.source.clone()) else {
            return;
        };
        let adjustments = self.viewer.adjustments;
        self.viewer.render_id += 1;
        let render_id = self.viewer.render_id;
        Self::background(cx, move || to_render_image(edit::apply(&source, &adjustments)), move |this, rendered, cx| {
            if this.viewer.render_id != render_id {
                return;
            }
            if let Some(previous) = this.viewer.picture.replace(rendered) {
                cx.drop_image(previous, None);
            }
            cx.notify();
        });
    }

    /// Calcul en cours dans la visionneuse : son libellé et, s'il est connu,
    /// son avancement de 0 à 1. Par convention, un message qui finit par « … »
    /// annonce un calcul en cours.
    fn busy(&self) -> Option<(String, Option<f32>)> {
        let viewer = &self.viewer;
        let note = [
            viewer.cutout().and_then(|cutout| cutout.note()),
            viewer.avatar().and_then(|avatar| avatar.note()),
            viewer.parallax().and_then(|parallax| parallax.note()),
            viewer.message.as_deref(),
        ]
        .into_iter()
        .flatten()
        .find(|note| note.ends_with('…'));
        match (self.library.task_progress(), note) {
            (Some(progress), note) => Some((note.unwrap_or("Agrandissement…").to_string(), Some(progress))),
            (None, note) => note.map(|note| (note.to_string(), None)),
        }
    }

    /// Point de l'image (en fractions) sous la souris.
    fn image_point(&self, position: Point<Pixels>, window: &Window) -> Option<(f32, f32)> {
        let (_, image) = self.displayed()?;
        let (left, top, width, height) = self.viewer.frame(image, self.stage(window));
        let (x, y) = stage_point(position);
        Some((((x - left) / width).clamp(0.0, 1.0), ((y - top) / height).clamp(0.0, 1.0)))
    }

    /// Mémorise l'état des retouches avant un changement, pour pouvoir l'annuler.
    pub(super) fn remember(&mut self) {
        let viewer = &mut self.viewer;
        viewer.earlier.push((viewer.adjustments, viewer.strokes.clone()));
        viewer.later.clear();
    }

    /// Annule la dernière retouche, ou la rétablit si `redo`.
    pub(super) fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        let viewer = &mut self.viewer;
        let (from, to) =
            if redo { (&mut viewer.later, &mut viewer.earlier) } else { (&mut viewer.earlier, &mut viewer.later) };
        let Some((adjustments, strokes)) = from.pop() else { return };
        to.push((viewer.adjustments, std::mem::replace(&mut viewer.strokes, strokes)));
        viewer.adjustments = adjustments;
        viewer.message = None;
        // L'image gommée est refaite depuis la source, puis les réglages réappliqués.
        self.apply_strokes(None, cx);
        cx.notify();
    }

    /// Recalcule en arrière-plan l'image gommée : `fresh` traits de plus sur
    /// l'image déjà gommée, ou tous les traits depuis la source après une annulation.
    pub(super) fn apply_strokes(&mut self, fresh: Option<Stroke>, cx: &mut Context<Self>) {
        let viewer = &mut self.viewer;
        let Some(source) = viewer.source.clone() else { return };
        let (base, strokes) = match fresh {
            Some(stroke) => {
                viewer.earlier.push((viewer.adjustments, viewer.strokes.clone()));
                viewer.later.clear();
                viewer.strokes.push(stroke.clone());
                (viewer.erased.clone().unwrap_or(source), vec![stroke])
            }
            None => (source, viewer.strokes.clone()),
        };
        let (id, count) = (viewer.current, viewer.strokes.len());
        let smart = viewer.smart_erase;
        // La gomme intelligente fait travailler un modèle : on le dit.
        if smart && !strokes.is_empty() {
            viewer.message = Some("Effacement…".into());
        }
        let library = self.library.clone();
        Self::background(cx, move || library.erase(&base, &strokes, smart), move |this, erased, cx| {
            // Photo changée ou autre trait passé entre-temps : résultat périmé.
            if this.viewer.current != id || this.viewer.strokes.len() != count {
                return;
            }
            if this.viewer.message.as_deref() == Some("Effacement…") {
                this.viewer.message = None;
            }
            match erased {
                Ok(erased) => this.viewer.erased = (count > 0).then(|| Arc::new(erased)),
                Err(err) => this.viewer.message = Some(super::words::said(&err)),
            }
            this.rerender(cx);
        });
    }

    /// Ouvre ou ferme le panneau d'informations de la photo.
    fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.viewer.info = match (self.viewer.info.take(), self.viewer.current) {
            (None, Some(id)) => {
                self.viewer.stop_editing();
                Some((id, Vec::new()))
            }
            _ => None,
        };
        self.refresh_info();
        self.viewer.reset_view();
        cx.notify();
    }

    /// Relit les informations si le panneau montre une autre photo que celle affichée.
    fn refresh_info(&mut self) {
        let Some(id) = self.viewer.current else { return };
        if let Some((shown, details)) = &mut self.viewer.info
            && (*shown != id || details.is_empty())
        {
            *shown = id;
            *details = self.library.details(id).unwrap_or_else(|err| vec![("Erreur".to_string(), super::words::said(&err))]);
        }
    }

    /// Panneau d'informations : tout ce que le fichier et l'application savent de la photo.
    fn render_info(&self) -> Option<gpui::Div> {
        let (_, details) = self.viewer.info.as_ref()?;
        let rows = details.iter().map(|(label, value)| {
            if value.is_empty() {
                return div().pt_3().text_xs().text_color(rgb(0x909090)).child(label.to_uppercase());
            }
            div()
                .flex()
                .flex_col()
                .child(div().text_xs().text_color(rgb(0x909090)).child(label.clone()))
                .child(div().child(value.clone()))
        });
        let panel = div().id("info").w(px(PANEL)).h_full().p_3().flex().flex_col().gap_2().bg(rgb(0x1a1a1a)).children(rows);
        Some(super::scroll::scrolled(panel, &self.info_scroll).flex_shrink_0().h_full())
    }

    /// Lance le diaporama à partir de la photo affichée : les photos de la
    /// grille défilent seules. Le relancer le met en pause ou le reprend.
    pub(super) fn toggle_slideshow(&mut self, cx: &mut Context<Self>) {
        if let Some((_, playing)) = &mut self.viewer.slideshow {
            *playing = !*playing;
            return cx.notify();
        }
        self.leave_parallax(cx);
        self.leave_cutout(cx);
        self.leave_avatar(cx);
        self.viewer.stop_editing();
        self.viewer.info = None;
        self.viewer.slideshows += 1;
        let run = self.viewer.slideshows;
        self.viewer.slideshow = Some((run, true));
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SLIDE).await;
                let going = this.update(cx, |this, cx| match this.viewer.slideshow {
                    Some((current, playing)) if current == run => {
                        let last = this.viewer.current.is_none_or(|id| this.ids.last() == Some(&id));
                        match (playing, last) {
                            // Dernière photo : le diaporama s'arrête dessus.
                            (true, true) => this.stop_slideshow(cx),
                            (true, false) => this.step_slide(cx),
                            (false, _) => {}
                        }
                        this.viewer.slideshow.is_some()
                    }
                    _ => false,
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_slideshow(&mut self, cx: &mut Context<Self>) {
        self.viewer.slideshow = None;
        cx.notify();
    }

    /// Passe à la photo précédente (`-1`) ou suivante (`1`) de la grille.
    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.viewer.current else { return };
        let Some(position) = self.ids.iter().position(|&id| id == current) else { return };
        if let Some(&next) = self.ids.get(position.wrapping_add_signed(delta)) {
            self.leave_to(Some(next), window, cx);
        }
    }

    /// Photo suivante du diaporama, où rien n'est retouché.
    fn step_slide(&mut self, cx: &mut Context<Self>) {
        let position = self.viewer.current.and_then(|current| self.ids.iter().position(|&id| id == current));
        if let Some(&next) = position.and_then(|position| self.ids.get(position + 1)) {
            self.show(Some(next), cx);
        }
    }

    /// Passe à la photo `next` (`None` : ferme la visionneuse), après accord
    /// si des retouches non enregistrées seraient perdues.
    pub(super) fn leave_to(&mut self, next: Option<MediaId>, window: &mut Window, cx: &mut Context<Self>) {
        let viewer = &self.viewer;
        match (viewer.adjustments, viewer.strokes.len()) != viewer.kept {
            true => self.ask(super::selection::Confirm::LeaveEdits(next), window, cx),
            false => self.show(next, cx),
        }
    }

    /// Image à afficher et ses dimensions : la pleine définition, sinon la vignette.
    fn displayed(&self) -> Option<(Arc<RenderImage>, (f32, f32))> {
        let id = self.viewer.current?;
        let picture = self.viewer.picture.clone().or_else(|| self.thumbs.get(id).cloned())?;
        let size = picture.size(0);
        Some((picture, (size.width.0 as f32, size.height.0 as f32)))
    }

    /// Dimensions de la zone d'affichage de l'image.
    fn stage(&self, window: &Window) -> (f32, f32) {
        let viewport = window.viewport_size();
        let panel = if self.viewer.editing() || self.viewer.info.is_some() { PANEL } else { 0.0 };
        ((f32::from(viewport.width) - panel).max(1.0), (f32::from(viewport.height) - HEADER).max(1.0))
    }

    fn zoom(&mut self, factor: f32, anchor: (f32, f32), window: &Window, cx: &mut Context<Self>) {
        let Some((_, image)) = self.displayed() else { return };
        let stage = self.stage(window);
        self.viewer.zoom_by(factor, anchor);
        self.viewer.clamp_pan(image, stage);
        cx.notify();
    }

    fn on_viewer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Pendant la saisie d'un nom, les touches vont au champ de texte.
        if self.viewer.naming.is_some() {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if self.confirm_key(&event.keystroke.key, cx) {
            return;
        }
        if event.keystroke.key == "escape" && self.close_chooser(cx) {
            return;
        }
        if (modifiers.platform || modifiers.control) && event.keystroke.key == "z" {
            // Pendant l'effet de parallaxe, il n'y a pas de retouche à annuler.
            let effect = self.viewer.in_effect();
            return if !effect { self.undo(modifiers.shift, cx) };
        }
        match event.keystroke.key.as_str() {
            "escape" if self.viewer.parallax().is_some() => self.leave_parallax(cx),
            "escape" if self.viewer.cutout().is_some() => self.leave_cutout(cx),
            "escape" if self.viewer.avatar().is_some() => self.leave_avatar(cx),
            "escape" if self.viewer.slideshow.is_some() => self.stop_slideshow(cx),
            // Sur un bouton, Espace l'active déjà : ne pas basculer deux fois.
            "space" if self.viewer.slideshow.is_some() && self.viewer.focus.is_focused(window) => self.toggle_slideshow(cx),
            "space" if self.viewer.slideshow.is_some() => {}
            "escape" => self.leave_to(None, window, cx),
            "delete" | "backspace" => self.ask_trash_of(self.viewer.current().into_iter().collect(), window, cx),
            "i" => self.toggle_info(cx),
            "f" => self.toggle_favourite(self.viewer.current().into_iter().collect(), cx),
            // Photo zoomée : Maj et les flèches la déplacent.
            key @ ("left" | "right" | "up" | "down") if modifiers.shift => {
                let Some((_, image)) = self.displayed() else { return };
                let stage = self.stage(window);
                let (dx, dy) = match key {
                    "left" => (PAN_STEP, 0.0),
                    "right" => (-PAN_STEP, 0.0),
                    "up" => (0.0, PAN_STEP),
                    _ => (0.0, -PAN_STEP),
                };
                self.viewer.pan = (self.viewer.pan.0 + dx, self.viewer.pan.1 + dy);
                self.viewer.clamp_pan(image, stage);
                cx.notify();
            }
            "left" => self.step(-1, window, cx),
            "right" => self.step(1, window, cx),
            // Espace active le bouton atteint au clavier ; sinon, photo suivante.
            "space" if self.viewer.focus.is_focused(window) => self.step(1, window, cx),
            "+" | "=" => self.zoom(1.25, (0.0, 0.0), window, cx),
            "-" => self.zoom(0.8, (0.0, 0.0), window, cx),
            "0" => {
                self.viewer.reset_view();
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_viewer_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Molette : un cran vaut un pas de zoom franc. Trackpad (deux doigts) :
        // le zoom suit le geste, point par point.
        let factor = match event.delta {
            gpui::ScrollDelta::Lines(lines) => (lines.y * WHEEL_STEP).exp(),
            gpui::ScrollDelta::Pixels(pixels) => (f32::from(pixels.y) * TRACKPAD_STEP).exp(),
        };
        let anchor = self.anchor(event.position, window);
        self.zoom(factor, anchor, window, cx);
    }

    /// Pincement sur le trackpad : zoom autour des doigts.
    fn on_viewer_pinch(&mut self, event: &gpui::PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.anchor(event.position, window);
        self.zoom((1.0 + event.delta).max(0.1), anchor, window, cx);
    }

    /// Position de la souris par rapport au centre de la zone d'affichage.
    fn anchor(&self, position: Point<Pixels>, window: &Window) -> (f32, f32) {
        let stage = self.stage(window);
        (f32::from(position.x) - stage.0 / 2.0, f32::from(position.y) - HEADER - stage.1 / 2.0)
    }

    fn on_viewer_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.cutout().is_some() {
            if let Some(point) = self.image_point(event.position, window) {
                self.press_cutout(point, event.modifiers.alt, cx);
            }
            return;
        }
        if self.viewer.editing() && self.viewer.erasing {
            if !self.viewer.adjustments.keeps_geometry() {
                self.viewer.message = Some("Passez la gomme avant de tourner l'image.".into());
            } else if let Some(point) = self.image_point(event.position, window) {
                let radius = self.viewer.brush as f32 / 1000.0;
                self.viewer.stroke = Some(Stroke { points: vec![point], radius });
            }
            cx.notify();
        } else if self.viewer.drawing {
            let corner = stage_point(event.position);
            self.viewer.draft = Some((corner, corner));
            cx.notify();
        } else {
            self.viewer.drag_from = Some(event.position);
        }
    }

    /// Fin du glisser : un cadre tracé devient un visage à nommer.
    fn on_viewer_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer.drag_from = None;
        if let Some(stroke) = self.viewer.stroke.take() {
            if self.viewer.cutout().is_some() {
                return self.paint_cutout(stroke, cx);
            }
            return self.apply_strokes(Some(stroke), cx);
        }
        let Some((from, to)) = self.viewer.draft.take() else { return };
        self.viewer.drawing = false;
        cx.notify();
        let Some((_, image)) = self.displayed() else { return };
        let (left, top, width, height) = self.viewer.frame(image, self.stage(window));
        let (x0, x1) = (from.0.min(to.0).max(left), from.0.max(to.0).min(left + width));
        let (y0, y1) = (from.1.min(to.1).max(top), from.1.max(to.1).min(top + height));
        if x1 - x0 < MIN_DRAWN || y1 - y0 < MIN_DRAWN {
            return;
        }
        let bounds = [(x0 - left) / width, (y0 - top) / height, (x1 - x0) / width, (y1 - y0) / height];
        self.viewer.face_name.text.clear();
        self.viewer.naming = Some(Naming::Drawn(bounds));
        self.viewer.face_name.focus(window, cx);
        self.load_name_choices(None, cx);
    }

    fn on_viewer_drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.parallax().is_some() {
            if let Some(point) = self.image_point(event.position, window) {
                self.aim_parallax(point, cx);
            }
            return;
        }
        if self.viewer.stroke.is_some() {
            if let Some(point) = self.image_point(event.position, window)
                && let Some(stroke) = &mut self.viewer.stroke
            {
                stroke.points.push(point);
                cx.notify();
            }
            return;
        }
        if self.viewer.cutout().is_some() {
            return;
        }
        if let Some((_, to)) = &mut self.viewer.draft {
            *to = stage_point(event.position);
            return cx.notify();
        }
        let Some(from) = self.viewer.drag_from else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.viewer.drag_from = None;
            return;
        }
        let Some((_, image)) = self.displayed() else { return };
        self.viewer.pan.0 += f32::from(event.position.x - from.x);
        self.viewer.pan.1 += f32::from(event.position.y - from.y);
        self.viewer.drag_from = Some(event.position);
        let stage = self.stage(window);
        self.viewer.clamp_pan(image, stage);
        cx.notify();
    }

    fn start_naming(&mut self, face: FaceId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.viewer.faces.iter().find(|tag| tag.id == face).and_then(|tag| tag.name.clone());
        self.viewer.face_name.text = name.unwrap_or_default();
        self.viewer.naming = Some(Naming::Known(face));
        self.viewer.face_name.focus(window, cx);
        self.load_name_choices(Some(face), cx);
        cx.notify();
    }

    /// Cherche en arrière-plan les prénoms à proposer pour le visage à nommer.
    fn load_name_choices(&mut self, face: Option<FaceId>, cx: &mut Context<Self>) {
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
    fn offered_names(&self) -> Vec<(String, Option<f32>)> {
        let typed = self.viewer.face_name.text.trim().to_lowercase();
        let fits = |name: &str| !self.viewer.name_typed || name.to_lowercase().contains(&typed);
        self.viewer.name_choices.iter().filter(|(name, _)| fits(name)).take(MAX_NAME_CHOICES).cloned().collect()
    }

    fn choose_name(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((name, _)) = self.offered_names().into_iter().nth(index) {
            self.viewer.face_name.text = name;
            self.submit_face_name(window, cx);
        }
    }

    fn submit_face_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.viewer.naming.take() {
            Some(Naming::Known(face)) => {
                match self.library.name_face(face, &self.viewer.face_name.text) {
                    Ok(()) => self.face_corrected(),
                    Err(err) => self.report("L'enregistrement du nom", &err),
                }
                self.faces_changed(cx);
            }
            Some(Naming::Drawn(bounds)) => self.tag_drawn_face(bounds, cx),
            None => {}
        }
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    fn on_face_name_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
            KeyOutcome::Edited => {
                self.viewer.name_typed = true;
                self.viewer.name_choice = None;
                cx.notify();
            }
            KeyOutcome::Ignored => {}
        }
    }

    /// « Ce n'est pas cette personne » : le visage en cours de nommage redevient
    /// celui d'un inconnu.
    fn detach_named_face(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Naming::Known(face)) = self.viewer.naming.take() {
            match self.catalog.detach_face(face) {
                Ok(()) => self.face_corrected(),
                Err(err) => self.report("Le retrait", &err),
            }
            self.faces_changed(cx);
        }
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    /// Recharge les visages de la photo affichée et le bandeau des personnes.
    pub(super) fn faces_changed(&mut self, cx: &mut Context<Self>) {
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

    /// Trait de gomme en cours, montré en surimpression.
    fn render_stroke(&self, frame: (f32, f32, f32, f32)) -> Vec<gpui::Div> {
        let Some(stroke) = &self.viewer.stroke else { return Vec::new() };
        let (left, top, width, height) = frame;
        let radius = stroke.radius * width;
        // Vert quand le trait garde (pinceau du détourage), rouge quand il efface.
        let keeps = self.viewer.cutout().is_some_and(|cutout| cutout.keeps());
        let colour = if keeps { 0x4dff7a66 } else { 0xff4d4d66 };
        stroke
            .points
            .iter()
            .map(|(x, y)| {
                div()
                    .absolute()
                    .left(px(left + x * width - radius))
                    .top(px(top + y * height - radius))
                    .size(px(radius * 2.0))
                    .rounded_full()
                    .bg(gpui::rgba(colour))
            })
            .collect()
    }

    /// Cadre en cours de tracé, ou tracé et en attente d'un nom.
    fn render_draft(&self, frame: (f32, f32, f32, f32)) -> Option<gpui::Div> {
        let (x, y, w, h) = match (self.viewer.draft, self.viewer.naming) {
            (Some((from, to)), _) => {
                (from.0.min(to.0), from.1.min(to.1), (from.0 - to.0).abs(), (from.1 - to.1).abs())
            }
            (None, Some(Naming::Drawn([x, y, w, h]))) => {
                (frame.0 + x * frame.2, frame.1 + y * frame.3, w * frame.2, h * frame.3)
            }
            _ => return None,
        };
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .border_2()
                .rounded_md()
                .border_color(rgb(0xffffff)),
        )
    }

    fn render_faces(&self, frame: (f32, f32, f32, f32), cx: &mut Context<Self>) -> Vec<Stateful<gpui::Div>> {
        let viewer = &self.viewer;
        if !viewer.show_faces || viewer.editing() || !viewer.adjustments.keeps_geometry() {
            return Vec::new();
        }
        let (left, top, width, height) = frame;
        viewer
            .faces
            .iter()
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
                    .focus_visible(|style| style.border_color(rgb(super::icons::FOCUS)).border_4())
                    .role(gpui::Role::Button)
                    .aria_label(match &tag.name {
                        Some(name) => format!("Visage de {name} : changer le nom"),
                        None => "Visage inconnu : lui donner un nom".to_string(),
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_naming(face, window, cx);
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

    pub(super) fn render_viewer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let id = self.viewer.current?;
        self.refresh_info();
        let position = self.ids.iter().position(|&other| other == id);
        let title = self
            .catalog
            .media_path(id)
            .ok()
            .and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let counter = position.map(|p| format!("{} / {}", p + 1, self.ids.len())).unwrap_or_default();

        let stage = self.stage(window);
        let displayed = self.displayed();
        let frame = displayed.as_ref().map(|(_, image)| self.viewer.frame(*image, stage));
        // Pendant l'effet de parallaxe l'image bouge : les cadres ne tomberaient plus juste.
        let faces = frame
            .filter(|_| !self.viewer.in_effect())
            .map(|frame| self.render_faces(frame, cx))
            .unwrap_or_default();
        let draft = frame.and_then(|frame| self.render_draft(frame));
        let stroke = frame.map(|frame| self.render_stroke(frame)).unwrap_or_default();

        let active = |button: gpui::Stateful<gpui::Div>| button.bg(rgb(ACTIVE));

        // Nom actuel du visage en cours de nommage, s'il en a un.
        let named = match self.viewer.naming {
            Some(Naming::Known(face)) => {
                self.viewer.faces.iter().find(|tag| tag.id == face).and_then(|tag| tag.name.clone())
            }
            _ => None,
        };
        // Sous la barre d'outils plutôt que dedans : elle n'a pas la place
        // d'accueillir un champ sans pousser ses boutons hors de la fenêtre.
        let choices: Vec<_> = self
            .offered_names()
            .into_iter()
            .enumerate()
            .map(|(index, (name, score))| {
                div()
                    .id(("name-choice", index))
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .when(self.viewer.name_choice == Some(index), |row| row.bg(rgb(0x2f4f7f)))
                    .hover(|style| style.bg(rgb(0x3a3a3a)))
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(name.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.choose_name(index, window, cx)))
                    .child(name)
                    .children(score.map(|score| {
                        div().text_xs().text_color(rgb(0x909090)).child(format!("{:.0} %", score.max(0.0) * 100.0))
                    }))
            })
            .collect();
        // Dessinée en dernier, pour passer devant la photo ; elle arrête les
        // clics, qui sinon déplaceraient la photo dessous.
        let choices = (!choices.is_empty()).then(|| {
            gpui::deferred(
                div()
                    .id("name-choices")
                    .occlude()
                    .absolute()
                    .top_full()
                    .left_0()
                    .right_0()
                    .mt_1()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(0x3a3a3a))
                    .bg(rgb(0x1e1e1e))
                    .role(gpui::Role::ListBox)
                    .aria_label("Prénoms proposés")
                    .children(choices),
            )
        });
        let naming = self.viewer.naming.is_some().then(|| {
            div()
                .id("naming-bar")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .items_center()
                .gap_2()
                .py_2()
                .bg(gpui::rgba(0x000000c0))
                .child("Qui est-ce ?")
                .child(
                    div()
                        .relative()
                        .child(
                            self.viewer
                                .face_name
                                .render("face-name", "Prénom", window)
                                .on_key_down(cx.listener(Self::on_face_name_key)),
                        )
                        .children(choices),
                )
            .children(named.map(|name| {
                // Un vrai bouton : une ligne, à sa taille, avec bord et survol.
                div()
                    .id("not-them")
                    .flex_none()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_2()
                    .border_color(rgb(0xc05050))
                    .tab_index(0)
                    .focus_visible(|style| style.border_color(rgb(super::icons::FOCUS)))
                    .role(gpui::Role::Button)
                    .aria_label(format!("Ce n'est pas {name}"))
                    .bg(rgb(0x7a2626))
                    .hover(|style| style.bg(rgb(0xa03434)))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .child(format!("✕ Ce n'est pas {name}"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.detach_named_face(window, cx);
                    }))
            }))
        });
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .h(px(HEADER))
            .px_2()
            .child(icon_button("previous", "chevron-left", "Photo précédente (flèche gauche)").on_click(cx.listener(|this, _, window, cx| this.step(-1, window, cx))))
            .child(icon_button("next", "chevron-right", "Photo suivante (flèche droite)").on_click(cx.listener(|this, _, window, cx| this.step(1, window, cx))))
            .child(div().px_2().min_w_0().overflow_hidden().whitespace_nowrap().child(title))
            .child(div().text_color(rgb(0x909090)).child(counter))
            .child(div().flex_1())
            .child(icon_button("zoom-out", "zoom-out", "Dézoomer (touche -)").on_click(cx.listener(|this, _, window, cx| {
                this.zoom(0.8, (0.0, 0.0), window, cx);
            })))
            .child(format!("{} %", (self.viewer.zoom * 100.0).round()))
            .child(icon_button("zoom-in", "zoom-in", "Zoomer (touche +) ; Maj et les flèches déplacent la photo zoomée").on_click(cx.listener(|this, _, window, cx| {
                this.zoom(1.25, (0.0, 0.0), window, cx);
            })))
            .child(icon_button("fit", "maximize", "Ajuster à la fenêtre (touche 0)").on_click(cx.listener(|this, _, _, cx| {
                this.viewer.reset_view();
                cx.notify();
            })))
            .child(separator())
            .child(icon_button("faces", "scan-face", "Montrer les visages reconnus").when(self.viewer.show_faces, active).on_click(
                cx.listener(|this, _, _, cx| {
                    this.viewer.show_faces = !this.viewer.show_faces;
                    cx.notify();
                }),
            ))
            .child(icon_button("draw-face", "user-round-plus", "Entourer un visage pour le nommer").when(self.viewer.drawing, active).on_click(
                cx.listener(|this, _, _, cx| {
                    this.leave_parallax(cx);
                    this.leave_cutout(cx);
                    this.leave_avatar(cx);
                    this.viewer.drawing = !this.viewer.drawing;
                    this.viewer.show_faces = true;
                    this.viewer.stop_editing();
                    cx.notify();
                }),
            ))
            .child(separator())
            .child(
                icon_button("parallax", "layers", "Parallaxe : effet de relief")
                    .when(self.viewer.parallax().is_some(), active)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_parallax(cx))),
            )
            .child(
                icon_button("cutout", "scissors", "Détourer une personne ou un objet")
                    .when(self.viewer.cutout().is_some(), active)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_cutout(cx))),
            )
            .child(
                icon_button("avatar", "smile", "Avatar : portrait redessiné")
                    .when(self.viewer.avatar().is_some(), active)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_avatar(cx))),
            )
            .child(icon_button("edit", "sliders-horizontal", "Retoucher").when(self.viewer.editing(), active).on_click(
                cx.listener(|this, _, _, cx| {
                    this.leave_parallax(cx);
                    this.leave_cutout(cx);
                    this.leave_avatar(cx);
                    this.viewer.mode = if this.viewer.editing() { Mode::View } else { Mode::Edit };
                    this.viewer.info = None;
                    this.viewer.drawing = false;
                    this.viewer.reset_view();
                    cx.notify();
                }),
            ))
            .child(
                icon_button("upscale", "image-upscale", "Agrandir la photo (augmenter sa définition)")
                    .on_click(cx.listener(|this, _, _, cx| this.open_chooser(super::parallax::UPSCALE, cx))),
            )
            .child(
                icon_button("info", "info", "Informations de la photo (I)")
                    .when(self.viewer.info.is_some(), active)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_info(cx))),
            )
            .child(
                icon_button("slideshow", "play", "Diaporama à partir de cette photo")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_slideshow(cx))),
            )
            .child(icon_button("similar", "images", "Photos qui ressemblent à celle-ci").on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(id) = this.viewer.current() {
                        this.show(None, cx);
                        this.scope = super::scope::Scope::All;
                        this.set_scope(super::scope::Scope::Similar(id), cx);
                    }
                },
            )))
            .child(
                icon_button("favourite", "star", "Favori (F)")
                    .when(self.viewer.current().is_some_and(|id| self.favourites.contains(&id)), |button| {
                        button.bg(rgb(super::icons::ACTIVE))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_favourite(this.viewer.current().into_iter().collect(), cx)
                    })),
            )
            .child(
                icon_button("trash-photo", "trash-2", "Mettre cette photo à la corbeille").on_click(cx.listener(
                    |this, _, window, cx| this.ask_trash_of(this.viewer.current().into_iter().collect(), window, cx),
                )),
            )
            .child(separator())
            .child(icon_button("close", "x", "Fermer (Échap)").on_click(cx.listener(|this, _, window, cx| this.leave_to(None, window, cx))));

        let sliding = self.viewer.slideshow.is_some();
        let picture = displayed.zip(frame).map(|((picture, _), (left, top, width, height))| {
            let picture = img(picture).absolute().left(px(left)).top(px(top)).w(px(width)).h(px(height));
            match sliding {
                // Chaque photo du diaporama apparaît en fondu.
                true => picture
                    .with_animation(("slide", id as usize), Animation::new(FADE), |picture, shown| picture.opacity(shown))
                    .into_any_element(),
                false => picture.into_any_element(),
            }
        });
        let faces = if sliding { Vec::new() } else { faces };
        let header = match self.viewer.slideshow {
            Some((_, playing)) => div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .h(px(HEADER))
                .px_2()
                .child(
                    icon_button("slide-pause", if playing { "pause" } else { "play" }, "Pause ou reprise (Espace)")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_slideshow(cx))),
                )
                .child(div().px_2().text_color(rgb(0x909090)).child(match position {
                    Some(position) => format!("{} / {}", position + 1, self.ids.len()),
                    None => String::new(),
                }))
                .child(div().flex_1())
                .child(
                    icon_button("slide-stop", "x", "Quitter le diaporama (Échap)")
                        .on_click(cx.listener(|this, _, _, cx| this.stop_slideshow(cx))),
                ),
            None => header,
        };
        let stage = div()
            .id("stage")
            .relative()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .on_scroll(cx.listener(Self::on_viewer_scroll))
            .on_pinch(cx.listener(Self::on_viewer_pinch))
            .when(self.viewer.drawing || self.viewer.cutout().is_some() || (self.viewer.editing() && self.viewer.erasing), |stage| {
                stage.cursor_crosshair()
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_viewer_press))
            .on_mouse_move(cx.listener(Self::on_viewer_drag))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.on_viewer_release(window, cx)),
            )
            .children(picture)
            .children(faces)
            .children(draft)
            .children(stroke)
            .children(naming)
            .children(self.render_viewer_message(cx))
            .children(self.render_parallax_bar(cx))
            .children(self.render_cutout_bar())
            .children(self.render_avatar_bar(cx))
            .children(self.render_cutout_palette(cx))
            .children(self.busy().map(|(label, progress)| busy_overlay(label, progress)));

        Some(
            div()
                .id("viewer")
                .track_focus(&self.viewer.focus)
                .on_key_down(cx.listener(Self::on_viewer_key))
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .bg(rgb(0x000000))
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(stage)
                        .children(self.viewer.editing().then(|| self.render_editor(cx)).map(|editor| super::scroll::barred(editor, &self.editor_scroll)))
                        .children(self.render_info()),
                ),
        )
    }
}
