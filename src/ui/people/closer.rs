//! Ce que partagent les écrans de visages : la tuile à cocher, et la photo
//! autour du visage survolé.

use crate::ui::palette::{BACKGROUND, CONTROL, FACE, FOCUS, MUTED, VEIL};
use crate::ui::button::{button, Look};
use crate::domain::{FaceId, MediaId};
use crate::ui::Gallery;
use crate::ui::viewer::to_render_image;
use gpui::{Context, Div, ObjectFit, RenderImage, Rgba, Stateful, div, img, prelude::*, px, rgb, rgba};
use std::sync::Arc;

pub(super) const TILE: f32 = 112.0;
/// Côté de la vue élargie du visage survolé.
const WIDER: f32 = 380.0;

#[derive(Default)]
pub(in crate::ui) struct Closer {
    hovered: Option<(FaceId, MediaId)>,
    /// La photo autour d'un visage survolé, et le cadre du visage dans cette vue.
    wider: Option<(FaceId, Arc<RenderImage>, [f32; 4])>,
    /// Vrai pendant la lecture d'une vue élargie : une seule à la fois.
    reading: bool,
}

impl Gallery {
    /// Vrai quand un écran de visages couvre la grille.
    pub(in crate::ui) fn on_face_screen(&self) -> bool {
        self.people.check.is_some() || self.people.unnamed.is_some()
    }

    /// Annonce qu'un écran de visages se prépare : il ne s'ouvrira que si
    /// [`People::screen`](crate::ui::People) porte encore ce numéro.
    pub(super) fn await_face_screen(&mut self) -> u64 {
        self.people.screen += 1;
        self.people.screen
    }

    pub(in crate::ui) fn close_face_screen(&mut self, cx: &mut Context<Self>) {
        self.people.screen += 1;
        (self.people.check, self.people.unnamed) = (None, None);
        self.people.closer.hovered = None;
        if let Some((_, image, _)) = self.people.closer.wider.take() {
            cx.drop_image(image, None);
        }
        cx.notify();
    }

    fn hover_face(&mut self, shown: (FaceId, MediaId), hovered: bool, cx: &mut Context<Self>) {
        // Pendant qu'on choisit un prénom, la vue reste sur son visage.
        if self.choosing_name() {
            return;
        }
        if hovered {
            self.look_closer(shown, cx);
        } else if self.people.closer.hovered == Some(shown) {
            self.people.closer.hovered = None;
            cx.notify();
        }
    }

    pub(super) fn look_closer(&mut self, shown: (FaceId, MediaId), cx: &mut Context<Self>) {
        self.people.closer.hovered = Some(shown);
        self.read_surroundings(cx);
        cx.notify();
    }

    /// Lit la photo autour du visage survolé, s'il n'est pas déjà montré.
    fn read_surroundings(&mut self, cx: &mut Context<Self>) {
        let closer = &mut self.people.closer;
        let Some((face, media)) = closer.hovered.filter(|(face, _)| closer.wider.as_ref().is_none_or(|(shown, ..)| shown != face)) else {
            return;
        };
        if std::mem::replace(&mut closer.reading, true) {
            return;
        }
        let library = self.library.clone();
        Self::background(cx, move || library.face_surroundings(face, media), move |this, read, cx| {
            this.people.closer.reading = false;
            let still_hovered = this.people.closer.hovered == Some((face, media));
            match read {
                Ok((picture, within)) if still_hovered => {
                    if let Some((_, previous, _)) = this.people.closer.wider.replace((face, to_render_image(picture), within)) {
                        cx.drop_image(previous, None);
                    }
                }
                // La souris est passée à un autre visage pendant la lecture.
                Ok(_) => this.read_surroundings(cx),
                Err(err) => {
                    eprintln!("{err:#}");
                    if !still_hovered {
                        this.read_surroundings(cx);
                    }
                }
            }
            cx.notify();
        });
    }

    /// Un visage à cocher ; `mark` : le signe et la couleur du visage coché.
    pub(super) fn face_tile(&self, (face, media): (FaceId, MediaId), mark: Option<(&'static str, Rgba)>, label: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let tile = div()
            .id(("face-tile", face as usize))
            .relative()
            .size(px(TILE))
            .rounded_md()
            .overflow_hidden()
            .border_4()
            .border_color(mark.map_or(rgb(CONTROL), |(_, color)| color))
            .bg(rgb(CONTROL))
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(|style| style.border_color(rgb(FOCUS)))
            .role(gpui::Role::Button)
            .aria_label(label)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.hover_face((face, media), *hovered, cx)));
        let tile = match self.people.portraits.get(face) {
            Some(image) => tile.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover)),
            None => tile,
        };
        tile.children(mark.map(|(sign, _)| {
            div().absolute().inset_0().flex().items_center().justify_center().bg(rgba(VEIL)).text_xl().child(sign)
        }))
    }

    /// La photo autour du visage survolé, son cadre tracé.
    pub(super) fn render_closer(&self) -> Div {
        let closer = &self.people.closer;
        let view = div().relative().flex_none().size(px(WIDER)).rounded_md().overflow_hidden().bg(rgb(CONTROL));
        let Some((face, _)) = closer.hovered else {
            let hint = "Survolez un visage : la photo autour s'affiche ici.";
            return view.flex().items_center().justify_center().p_4().text_color(rgb(MUTED)).child(hint);
        };
        if let Some((_, image, [x, y, w, h])) = closer.wider.as_ref().filter(|(shown, ..)| *shown == face) {
            let frame = div().absolute().left(px(x * WIDER)).top(px(y * WIDER)).w(px(w * WIDER)).h(px(h * WIDER));
            return view
                .child(img(image.clone()).size_full())
                .child(frame.border_2().rounded_md().border_color(rgb(FACE)));
        }
        // Le portrait seul, le temps de lire la photo.
        view.children(self.people.portraits.get(face).map(|portrait| img(portrait.clone()).size_full().object_fit(ObjectFit::Cover)))
    }

    /// Un écran de visages, par-dessus la grille : ce qu'il dit, ses boutons,
    /// les tuiles, et le panneau de droite.
    pub(super) fn face_screen(&self, id: &'static str, said: String, buttons: Vec<Stateful<Div>>, tiles: Vec<impl IntoElement>, side: impl IntoElement, cx: &mut Context<Self>) -> Stateful<Div> {
        let close = button("faces-close", "Fermer", Look::Plain).on_click(cx.listener(|this, _, _, cx| this.uncover_grid(cx)));
        div()
            .id(id)
            .absolute()
            .inset_0()
            .occlude()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .child(div().flex_1().min_w_0().child(said))
                    .children(buttons.into_iter().chain([close]).map(|button| button.flex_none())),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .px_3()
                    .pb_3()
                    .child(
                        div()
                            .id("face-tiles")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(div().flex().flex_wrap().gap_2().children(tiles)),
                    )
                    .child(side),
            )
    }
}
