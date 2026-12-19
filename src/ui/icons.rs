//! Icônes (jeu Lucide, licence ISC : voir `assets/icons/LICENSE`) et boutons
//! communs à toute l'interface : atteignables au clavier, avec anneau de
//! focus, info-bulle et libellé pour les lecteurs d'écran.

use gpui::{
    AnyView, AssetSource, Context, ElementId, Render, Role, SharedString, Stateful, Svg, Window,
    Animation, AnimationExt, div, prelude::*, px, rgb, rgba, svg,
};
use std::time::Duration;
use std::borrow::Cow;

/// Les icônes, incluses dans l'exécutable.
const ICONS: &[(&str, &[u8])] = &[
    ("award", include_bytes!("../../assets/icons/award.svg")),
    ("info", include_bytes!("../../assets/icons/info.svg")),
    ("pause", include_bytes!("../../assets/icons/pause.svg")),
    ("play", include_bytes!("../../assets/icons/play.svg")),
    ("type", include_bytes!("../../assets/icons/type.svg")),
    ("images", include_bytes!("../../assets/icons/images.svg")),
    ("map-pin", include_bytes!("../../assets/icons/map-pin.svg")),
    ("calendar", include_bytes!("../../assets/icons/calendar.svg")),
    ("folder", include_bytes!("../../assets/icons/folder.svg")),
    ("star", include_bytes!("../../assets/icons/star.svg")),
    ("circle-alert", include_bytes!("../../assets/icons/circle-alert.svg")),
    ("copy", include_bytes!("../../assets/icons/copy.svg")),
    ("files", include_bytes!("../../assets/icons/files.svg")),
    ("brush", include_bytes!("../../assets/icons/brush.svg")),
    ("dices", include_bytes!("../../assets/icons/dices.svg")),
    ("palette", include_bytes!("../../assets/icons/palette.svg")),
    ("smile", include_bytes!("../../assets/icons/smile.svg")),
    ("check", include_bytes!("../../assets/icons/check.svg")),
    ("chevron-left", include_bytes!("../../assets/icons/chevron-left.svg")),
    ("chevron-right", include_bytes!("../../assets/icons/chevron-right.svg")),
    ("circle-minus", include_bytes!("../../assets/icons/circle-minus.svg")),
    ("circle-plus", include_bytes!("../../assets/icons/circle-plus.svg")),
    ("download", include_bytes!("../../assets/icons/download.svg")),
    ("eraser", include_bytes!("../../assets/icons/eraser.svg")),
    ("file-code", include_bytes!("../../assets/icons/file-code.svg")),
    ("flip-horizontal-2", include_bytes!("../../assets/icons/flip-horizontal-2.svg")),
    ("folder-plus", include_bytes!("../../assets/icons/folder-plus.svg")),
    ("grid-3x3", include_bytes!("../../assets/icons/grid-3x3.svg")),
    ("image-upscale", include_bytes!("../../assets/icons/image-upscale.svg")),
    ("layers", include_bytes!("../../assets/icons/layers.svg")),
    ("maximize", include_bytes!("../../assets/icons/maximize.svg")),
    ("minus", include_bytes!("../../assets/icons/minus.svg")),
    ("person-standing", include_bytes!("../../assets/icons/person-standing.svg")),
    ("plus", include_bytes!("../../assets/icons/plus.svg")),
    ("redo-2", include_bytes!("../../assets/icons/redo-2.svg")),
    ("refresh-cw", include_bytes!("../../assets/icons/refresh-cw.svg")),
    ("rotate-ccw", include_bytes!("../../assets/icons/rotate-ccw.svg")),
    ("rotate-cw", include_bytes!("../../assets/icons/rotate-cw.svg")),
    ("save", include_bytes!("../../assets/icons/save.svg")),
    ("scan-face", include_bytes!("../../assets/icons/scan-face.svg")),
    ("scissors", include_bytes!("../../assets/icons/scissors.svg")),
    ("search", include_bytes!("../../assets/icons/search.svg")),
    ("settings", include_bytes!("../../assets/icons/settings.svg")),
    ("sliders-horizontal", include_bytes!("../../assets/icons/sliders-horizontal.svg")),
    ("trash-2", include_bytes!("../../assets/icons/trash-2.svg")),
    ("undo-2", include_bytes!("../../assets/icons/undo-2.svg")),
    ("user-round-plus", include_bytes!("../../assets/icons/user-round-plus.svg")),
    ("users", include_bytes!("../../assets/icons/users.svg")),
    ("wand-sparkles", include_bytes!("../../assets/icons/wand-sparkles.svg")),
    ("x", include_bytes!("../../assets/icons/x.svg")),
    ("zoom-in", include_bytes!("../../assets/icons/zoom-in.svg")),
    ("zoom-out", include_bytes!("../../assets/icons/zoom-out.svg")),
];

/// Source des images vectorielles de l'application.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let name = path.strip_prefix("icons/").and_then(|file| file.strip_suffix(".svg"));
        Ok(ICONS.iter().find(|(icon, _)| Some(*icon) == name).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, _path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(icon, _)| format!("icons/{icon}.svg").into()).collect())
    }
}

/// Couleur de l'anneau qui montre l'élément atteint au clavier.
pub const FOCUS: u32 = 0x6fb0ff;
/// Fond d'un bouton actif (outil choisi, mode en cours).
pub const ACTIVE: u32 = 0x2f4f7f;

pub fn icon(name: &'static str) -> Svg {
    svg().path(format!("icons/{name}.svg")).size(px(18.0)).flex_none().text_color(rgb(0xe0e0e0))
}

/// Info-bulle : le nom d'un bouton sans texte.
pub(super) struct Tip(pub(super) SharedString);

impl Render for Tip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(0x101010))
            .border_1()
            .border_color(rgb(0x4a4a4a))
            .text_xs()
            .text_color(rgb(0xe0e0e0))
            .child(self.0.clone())
    }
}

/// Rend un élément cliquable utilisable au clavier : arrêt de tabulation,
/// anneau de focus, rôle et nom de bouton. Entrée ou Espace l'activent.
pub fn reachable(element: Stateful<gpui::Div>, label: impl Into<SharedString>) -> Stateful<gpui::Div> {
    element
        .border_2()
        .border_color(rgba(0x00000000))
        .tab_index(0)
        .focus_visible(|style| style.border_color(rgb(FOCUS)))
        .role(Role::Button)
        .aria_label(label)
}

/// Bouton carré à icône ; `label` sert d'info-bulle et de nom accessible.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str, label: &'static str) -> Stateful<gpui::Div> {
    let button = div()
        .id(id)
        .size(px(32.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .hover(|style| style.bg(rgb(0x3a3a3a)))
        .tooltip(move |_, cx| -> AnyView { cx.new(|_| Tip(label.into())).into() })
        .child(icon(name));
    reachable(button, label)
}

/// Trait fin qui sépare deux groupes de boutons d'une barre horizontale.
pub fn separator() -> gpui::Div {
    div().w(px(1.0)).h(px(20.0)).mx_1().flex_none().bg(rgb(0x3a3a3a))
}

const LOADER_DOTS: usize = 3;

/// Carte « calcul en cours » : points animés, libellé, et barre d'avancement
/// quand `progress` (de 0 à 1) est connu.
pub fn busy_card(label: impl Into<SharedString>, progress: Option<f32>) -> gpui::Div {
    let dots = (0..LOADER_DOTS).map(|i| {
        div().size(px(10.0)).rounded_full().bg(rgb(0x4a8fe0)).with_animation(
            ("loader-dot", i),
            Animation::new(Duration::from_millis(1100)).repeat(),
            move |dot, progress| {
                // Chaque point s'allume un peu après le précédent.
                let phase = (progress - i as f32 / LOADER_DOTS as f32).rem_euclid(1.0);
                dot.opacity(0.2 + 0.8 * (phase * std::f32::consts::PI).sin().powi(2))
            },
        )
    });
    let bar = progress.map(|progress| {
        div().w(px(220.0)).h(px(6.0)).rounded_full().bg(rgb(0x3a3a3a)).child(
            div().h_full().w(px(220.0 * progress.clamp(0.0, 1.0))).rounded_full().bg(rgb(0x4a8fe0)),
        )
    });
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .px_6()
        .py_4()
        .rounded_lg()
        .bg(rgb(0x262626))
        .border_1()
        .border_color(rgb(0x3a3a3a))
        .child(div().flex().gap_2().children(dots))
        .child(label.into())
        .children(bar)
}

/// La carte « calcul en cours », centrée par-dessus son conteneur.
pub fn busy_overlay(label: impl Into<SharedString>, progress: Option<f32>) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000066))
        .child(busy_card(label, progress))
}
