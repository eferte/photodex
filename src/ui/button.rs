//! Les boutons à libellé, et les interrupteurs, de toute l'application.

use super::palette::{ACTIVE, ACTIVE_HOVER, CONTROL, DANGER, DANGER_HOVER, HOVER};
use super::icons::reachable;
use gpui::{Div, ElementId, SharedString, Stateful, Toggled, div, prelude::*, rgb};

#[derive(Clone, Copy)]
pub(super) enum Look {
    Plain,
    /// Le geste que l'écran attend.
    Main,
    /// Un geste qui retire ou qui efface.
    Danger,
}

pub(super) fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, look: Look) -> Stateful<Div> {
    let (fill, hover) = match look {
        Look::Plain => (CONTROL, HOVER),
        Look::Main => (ACTIVE, ACTIVE_HOVER),
        Look::Danger => (DANGER, DANGER_HOVER),
    };
    let label = label.into();
    let button = div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(fill))
        .hover(move |style| style.bg(rgb(hover)))
        .child(label.clone());
    reachable(button, label)
}

/// Bouton qui reste enfoncé tant que `on` : un réglage ou un choix en cours.
pub(super) fn toggle(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    button(id, label, if on { Look::Main } else { Look::Plain })
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        // L'état actif se voit aussi au contour, pas seulement à la couleur du fond.
        .when(on, |element| element.border_color(rgb(0x8ab4f8)))
}
