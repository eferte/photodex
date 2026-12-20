//! Zone qui défile avec une barre de défilement visible, pour les fenêtres
//! et panneaux plus hauts que la place disponible.

use gpui::{
    Along, App, Axis, Bounds, DispatchPhase, Div, HitboxBehavior, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, Size, Stateful, Window, canvas, div, fill, point,
    prelude::*, px, rgba,
};
use std::cell::Cell;

/// Épaisseur de la barre, qui prend le clic, et de son curseur.
const GRIP: f32 = 10.0;
const KNOB: f32 = 6.0;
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
        .child(content.min_h_0().overflow_y_scroll().track_scroll(handle).tab_index(0).on_key_down(keys(handle)))
        .child(bar(handle, Axis::Vertical))
}

/// Panneau latéral de toute la hauteur, qui défile déjà et suit `handle` :
/// lui ajoute la barre.
pub(super) fn barred(panel: impl IntoElement, handle: &ScrollHandle) -> Div {
    div().relative().flex_none().h_full().child(panel).child(bar(handle, Axis::Vertical))
}

/// Défilement au clavier d'une zone qui suit `handle` : Page précédente,
/// Page suivante, Début et Fin, quand le focus est dans la zone.
pub(super) fn keys(handle: &ScrollHandle) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    let handle = handle.clone();
    move |event, window, cx| {
        let (seen, hidden) = (f32::from(handle.bounds().size.height), f32::from(handle.max_offset().y));
        let at = -f32::from(handle.offset().y);
        let target = match event.keystroke.key.as_str() {
            "pagedown" => at + seen * 0.9,
            "pageup" => at - seen * 0.9,
            "home" => 0.0,
            "end" => hidden,
            _ => return,
        };
        handle.set_offset(point(handle.offset().x, px(-target.clamp(0.0, hidden.max(0.0)))));
        window.refresh();
        cx.stop_propagation();
    }
}

/// Mesures d'une barre le long de son axe : longueur et position du curseur,
/// course du curseur, longueur cachée de la zone.
struct Bar {
    thumb: f32,
    at: f32,
    room: f32,
    hidden: f32,
}

impl Bar {
    /// Pour une barre longue de `length`. `None` quand tout tient dans la place visible.
    fn of(handle: &ScrollHandle, axis: Axis, length: f32) -> Option<Self> {
        let seen = f32::from(handle.bounds().size.along(axis));
        let hidden = f32::from(handle.max_offset().along(axis));
        (hidden > 0.5 && seen > 0.0 && length > 0.0).then(|| {
            let thumb = (length * seen / (seen + hidden)).max(SHORTEST).min(length);
            let done = (-f32::from(handle.offset().along(axis)) / hidden).clamp(0.0, 1.0);
            Self { thumb, at: done * (length - thumb), room: (length - thumb).max(1.0), hidden }
        })
    }

    /// Place le curseur à `at` pixels du début de la barre.
    fn slide(&self, handle: &ScrollHandle, axis: Axis, at: f32) {
        let target = px(-(at / self.room).clamp(0.0, 1.0) * self.hidden);
        handle.set_offset(handle.offset().apply_along(axis, |_| target));
    }
}

thread_local! {
    /// Barre tenue à la souris : sa place à l'écran, et la distance entre la
    /// souris et le début de son curseur.
    static HELD: Cell<Option<(Bounds<Pixels>, f32)>> = const { Cell::new(None) };
}

/// Barre de défilement de la zone qui suit `handle`, à tirer à la souris ; un
/// clic hors du curseur l'y amène. Horizontale : une bande à placer sous la
/// zone. Verticale : le long du bord droit du parent, par-dessus son contenu.
pub(super) fn bar(handle: &ScrollHandle, axis: Axis) -> impl IntoElement + use<> {
    let handle = handle.clone();
    // Dessinée au dernier moment : la position du défilement n'est à jour
    // qu'une fois la zone qui défile mise en place.
    let track = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let length = f32::from(bounds.size.along(axis));
            let Some(bar) = Bar::of(&handle, axis, length) else { return };
            let across = match axis {
                Axis::Horizontal => Axis::Vertical,
                Axis::Vertical => Axis::Horizontal,
            };
            let knob = Bounds::new(
                bounds.origin
                    + Point::default().apply_along(axis, |_| px(bar.at)).apply_along(across, |_| px((GRIP - KNOB) / 2.0)),
                Size::default().apply_along(axis, |_| px(bar.thumb)).apply_along(across, |_| px(KNOB)),
            );
            let held = HELD.get().is_some_and(|(track, _)| track == bounds);
            window.paint_quad(fill(bounds, rgba(0x00000040)).corner_radii(px(GRIP / 2.0)));
            window.paint_quad(fill(knob, rgba(if held { 0xffffffd0 } else { 0xffffff70 })).corner_radii(px(KNOB / 2.0)));

            let pointer = move |position: Point<Pixels>| f32::from((position - bounds.origin).along(axis));
            window.on_mouse_event({
                let handle = handle.clone();
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
                        return;
                    }
                    let Some(bar) = Bar::of(&handle, axis, length) else { return };
                    let at = pointer(event.position);
                    // Hors du curseur : il vient se centrer sous la souris.
                    let grab = if (bar.at..=bar.at + bar.thumb).contains(&at) { at - bar.at } else { bar.thumb / 2.0 };
                    HELD.set(Some((bounds, grab)));
                    bar.slide(&handle, axis, at - grab);
                    window.refresh();
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event({
                let handle = handle.clone();
                move |event: &MouseMoveEvent, phase, window, _| {
                    let Some((_, grab)) = HELD.get().filter(|(track, _)| phase == DispatchPhase::Bubble && *track == bounds)
                    else {
                        return;
                    };
                    if event.pressed_button != Some(MouseButton::Left) {
                        HELD.set(None);
                    } else if let Some(bar) = Bar::of(&handle, axis, length) {
                        bar.slide(&handle, axis, pointer(event.position) - grab);
                    }
                    window.refresh();
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, _, window, _| {
                if HELD.get().is_some_and(|(track, _)| track == bounds) {
                    HELD.set(None);
                    window.refresh();
                }
            });
        },
    );
    match axis {
        Axis::Horizontal => track.w_full().h(px(GRIP)),
        Axis::Vertical => track.absolute().top_0().bottom_0().right_0().w(px(GRIP)),
    }
}
