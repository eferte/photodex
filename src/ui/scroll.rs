//! Zone qui défile avec une barre de défilement visible, pour les fenêtres
//! et panneaux plus hauts que la place disponible.

use gpui::{Div, ScrollHandle, Stateful, div, prelude::*, px, rgba};

const BAR: f32 = 6.0;
/// Hauteur minimale du curseur de la barre, pour qu'il reste visible.
const SHORTEST: f32 = 32.0;

/// `content` défile en hauteur dès qu'il dépasse la place donnée à
/// l'enveloppe rendue ; une barre à droite montre où l'on en est.
pub(super) fn scrolled(content: Stateful<Div>, handle: &ScrollHandle) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .max_h_full()
        .child(content.min_h_0().overflow_y_scroll().track_scroll(handle))
        .children(thumb(handle))
}

/// Panneau latéral de toute la hauteur, qui défile déjà et suit `handle` :
/// lui ajoute la barre.
pub(super) fn barred(panel: impl IntoElement, handle: &ScrollHandle) -> Div {
    div().relative().flex_none().h_full().child(panel).children(thumb(handle))
}

/// Le curseur de la barre, s'il y a de quoi défiler.
fn thumb(handle: &ScrollHandle) -> Option<Div> {
    let (seen, hidden) = (f32::from(handle.bounds().size.height), f32::from(handle.max_offset().y));
    (hidden > 0.5 && seen > 0.0).then(|| {
        let height = (seen * seen / (seen + hidden)).max(SHORTEST).min(seen);
        let done = (-f32::from(handle.offset().y) / hidden).clamp(0.0, 1.0);
        div()
            .absolute()
            .right(px(3.0))
            .top(px(done * (seen - height)))
            .w(px(BAR))
            .h(px(height))
            .rounded_full()
            .bg(rgba(0xffffff70))
    })
}
