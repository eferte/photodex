//! Panneau de retouche de la visionneuse. Les retouches ne touchent jamais
//! l'original : elles s'appliquent à l'aperçu, puis à une copie enregistrée.

use super::Gallery;
use super::icons::icon_button;
use super::viewer::PANEL;
use crate::domain::edit::{Adjustments, Filter};
use gpui::{
    Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Stateful, Window, div,
    prelude::*, px, rgb,
};

/// Marge intérieure du panneau et longueur des curseurs qui en découle.
const PADDING: f32 = 12.0;
const TRACK: f32 = PANEL - 2.0 * PADDING;
const KNOB: f32 = 14.0;

/// Réglage piloté par un curseur.
#[derive(Clone, Copy, PartialEq)]
pub enum Slider {
    Brightness,
    Contrast,
    Saturation,
    Warmth,
    Shadows,
    Highlights,
    Vignette,
    /// Taille de la gomme.
    Brush,
}

impl Slider {
    fn range(self) -> (i32, i32) {
        match self {
            Self::Brush => (4, 100),
            _ => (-100, 100),
        }
    }
}

pub(super) fn chip(id: (&'static str, usize), label: &'static str, active: bool) -> Stateful<gpui::Div> {
    let chip = div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .bg(if active { rgb(0x2f4f7f) } else { rgb(0x2a2a2a) })
        .hover(|style| style.bg(rgb(0x4a4a4a)))
        .child(label);
    super::icons::reachable(chip, label)
        .aria_toggled(if active { gpui::Toggled::True } else { gpui::Toggled::False })
        // L'état actif se voit aussi au contour, pas seulement à la couleur du fond.
        .when(active, |element| element.border_color(rgb(0x8ab4f8)))
}

impl Gallery {
    /// Modifie les retouches en cours et rafraîchit l'aperçu.
    fn adjust(&mut self, change: impl FnOnce(&mut Adjustments), cx: &mut Context<Self>) {
        // Un glissement de curseur compte pour une seule retouche, mémorisée à son début.
        if self.viewer.slider.is_none() {
            self.remember();
        }
        change(&mut self.viewer.adjustments);
        self.viewer.message = None;
        self.rerender(cx);
        cx.notify();
    }

    pub(super) fn save_copy(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.viewer.current() else { return };
        let (library, adjustments) = (self.library.clone(), self.viewer.adjustments);
        let (strokes, smart) = (self.viewer.strokes.clone(), self.viewer.smart_erase);
        let strokes_kept = strokes.len();
        self.viewer.message = Some("Enregistrement…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move { library.export_edited(id, &strokes, smart, &adjustments) })
                .await;
            this.update(cx, |this, cx| {
                if saved.is_ok() && this.viewer.current() == Some(id) {
                    this.viewer.kept = (adjustments, strokes_kept);
                }
                this.viewer.message = Some(match saved {
                    Ok(path) => format!(
                        "Copie enregistrée à côté de l'original : {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    Err(err) => super::words::said(&err),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Enregistre une copie agrandie par le modèle que l'utilisateur vient de choisir.
    pub(super) fn save_upscaled(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.viewer.current() else { return };
        let (library, adjustments) = (self.library.clone(), self.viewer.adjustments);
        let (strokes, smart) = (self.viewer.strokes.clone(), self.viewer.smart_erase);
        self.viewer.message = Some("Agrandissement…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move { library.export_upscaled(id, &strokes, smart, &adjustments) })
                .await;
            this.update(cx, |this, cx| {
                this.viewer.message = Some(match &saved {
                    Ok(path) => {
                        cx.reveal_path(path);
                        format!(
                            "Photo agrandie enregistrée : {}",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        )
                    }
                    Err(err) => super::words::said(&err),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Active ou coupe la gomme par modèle ; propose le modèle s'il manque.
    fn toggle_smart_erase(&mut self, cx: &mut Context<Self>) {
        self.viewer.smart_erase = !self.viewer.smart_erase && self.model_ready(super::parallax::ERASE, cx);
        cx.notify();
    }

    fn slider_value(&self, slider: Slider) -> i32 {
        let a = &self.viewer.adjustments;
        match slider {
            Slider::Brightness => a.brightness,
            Slider::Contrast => a.contrast,
            Slider::Saturation => a.saturation,
            Slider::Warmth => a.warmth,
            Slider::Shadows => a.shadows,
            Slider::Highlights => a.highlights,
            Slider::Vignette => a.vignette,
            Slider::Brush => self.viewer.brush,
        }
    }

    /// Règle le curseur en cours de déplacement d'après la position de la souris.
    fn slide(&mut self, x: Pixels, window: &Window, cx: &mut Context<Self>) {
        let Some(slider) = self.viewer.slider else { return };
        let left = f32::from(window.viewport_size().width) - PANEL + PADDING + KNOB / 2.0;
        let position = ((f32::from(x) - left) / (TRACK - KNOB)).clamp(0.0, 1.0);
        let (min, max) = slider.range();
        self.set_slider(slider, min + (position * (max - min) as f32).round() as i32, cx);
    }

    /// Donne la valeur `value`, ramenée dans ses bornes, au curseur `slider`.
    fn set_slider(&mut self, slider: Slider, value: i32, cx: &mut Context<Self>) {
        let (min, max) = slider.range();
        let value = value.clamp(min, max);
        if value == self.slider_value(slider) {
            return;
        }
        match slider {
            Slider::Brightness => self.adjust(|a| a.brightness = value, cx),
            Slider::Contrast => self.adjust(|a| a.contrast = value, cx),
            Slider::Saturation => self.adjust(|a| a.saturation = value, cx),
            Slider::Warmth => self.adjust(|a| a.warmth = value, cx),
            Slider::Shadows => self.adjust(|a| a.shadows = value, cx),
            Slider::Highlights => self.adjust(|a| a.highlights = value, cx),
            Slider::Vignette => self.adjust(|a| a.vignette = value, cx),
            Slider::Brush => {
                self.viewer.brush = value;
                cx.notify();
            }
        }
    }

    /// Libellé et valeur, puis un curseur à glisser sur toute la largeur.
    fn slider(
        &self,
        id: &'static str,
        label: &'static str,
        slider: Slider,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let value = self.slider_value(slider);
        let (min, max) = slider.range();
        let position = (value - min) as f32 / (max - min) as f32;
        let shown = if min < 0 { format!("{value:+}") } else { value.to_string() };
        let track = div()
            .id(id)
            .relative()
            .w(px(TRACK))
            .h(px(KNOB + 4.0))
            .cursor_pointer()
            .rounded_md()
            .border_2()
            .border_color(gpui::rgba(0x00000000))
            .tab_index(0)
            .focus_visible(|style| style.border_color(rgb(super::icons::FOCUS)))
            .role(gpui::Role::Slider)
            .aria_label(label)
            .aria_numeric_value(self.slider_value(slider) as f64)
            .aria_min_numeric_value(slider.range().0 as f64)
            .aria_max_numeric_value(slider.range().1 as f64)
            // Au clavier : flèches d'un cran, de dix avec Maj ; Début remet au neutre.
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                let step = if event.keystroke.modifiers.shift { 10 } else { 1 };
                let value = this.slider_value(slider);
                let target = match event.keystroke.key.as_str() {
                    "left" | "down" => value - step,
                    "right" | "up" => value + step,
                    "home" => slider.range().0.max(0),
                    _ => return,
                };
                cx.stop_propagation();
                this.set_slider(slider, target, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if slider != Slider::Brush {
                        this.remember();
                    }
                    this.viewer.slider = Some(slider);
                    this.slide(event.position.x, window, cx);
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(px(KNOB / 2.0))
                    .left_0()
                    .w_full()
                    .h(px(4.0))
                    .rounded_full()
                    .bg(rgb(0x3a3a3a)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(KNOB / 2.0))
                    .left_0()
                    .w(px(position * (TRACK - KNOB) + KNOB / 2.0))
                    .h(px(4.0))
                    .rounded_full()
                    .bg(rgb(0x4a8fe0)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .left(px(position * (TRACK - KNOB)))
                    .size(px(KNOB))
                    .rounded_full()
                    .bg(rgb(0xe0e0e0)),
            );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .child(div().flex_1().child(label))
                    .child(div().text_color(rgb(0x909090)).child(shown)),
            )
            .child(track)
    }

    pub(super) fn render_editor(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let a = self.viewer.adjustments;
        let filter = |id: usize, label: &'static str, filter: Filter, cx: &mut Context<Self>| {
            chip(("filter", id), label, a.filter == filter)
                .on_click(cx.listener(move |this, _, _, cx| this.adjust(|a| a.filter = filter, cx)))
        };
        let section = |title: &'static str| div().pt_2().text_xs().text_color(rgb(0x909090)).child(title);

        div()
            .id("editor")
            .w(px(PANEL))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.editor_scroll)
            .on_key_down(super::scroll::keys(&self.editor_scroll))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(0x1a1a1a))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.slide(event.position.x, window, cx);
                } else {
                    this.viewer.slider = None;
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.viewer.slider = None))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        icon_button("edit-undo", "undo-2", "Annuler la dernière retouche (Cmd+Z ou Ctrl+Z)")
                            .on_click(cx.listener(|this, _, _, cx| this.undo(false, cx))),
                    )
                    .child(
                        icon_button("edit-redo", "redo-2", "Rétablir (Cmd+Maj+Z ou Ctrl+Y)")
                            .on_click(cx.listener(|this, _, _, cx| this.undo(true, cx))),
                    ),
            )
            .child(section("GÉOMÉTRIE"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(chip(("turn", 0), "⟲ Gauche", false).on_click(cx.listener(
                        |this, _, _, cx| this.adjust(|a| a.quarter_turns = (a.quarter_turns + 3) % 4, cx),
                    )))
                    .child(chip(("turn", 1), "⟳ Droite", false).on_click(cx.listener(
                        |this, _, _, cx| this.adjust(|a| a.quarter_turns = (a.quarter_turns + 1) % 4, cx),
                    )))
                    .child(chip(("turn", 2), "Miroir", a.mirrored).on_click(cx.listener(
                        |this, _, _, cx| this.adjust(|a| a.mirrored = !a.mirrored, cx),
                    ))),
            )
            .child(section("LUMIÈRE ET COULEUR"))
            .child(div().flex().child(chip(("auto", 0), "Tons automatiques", a.auto_tones).on_click(
                cx.listener(|this, _, _, cx| this.adjust(|a| a.auto_tones = !a.auto_tones, cx)),
            )))
            .child(self.slider("brightness", "Luminosité", Slider::Brightness, cx))
            .child(self.slider("contrast", "Contraste", Slider::Contrast, cx))
            .child(self.slider("shadows", "Ombres", Slider::Shadows, cx))
            .child(self.slider("highlights", "Hautes lumières", Slider::Highlights, cx))
            .child(self.slider("saturation", "Saturation", Slider::Saturation, cx))
            .child(self.slider("warmth", "Température", Slider::Warmth, cx))
            .child(self.slider("vignette", "Vignettage", Slider::Vignette, cx))
            .child(section("FILTRE"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(filter(0, "Aucun", Filter::None, cx))
                    .child(filter(1, "Noir et blanc", Filter::BlackAndWhite, cx))
                    .child(filter(2, "Sépia", Filter::Sepia, cx)),
            )
            .child(section("DÉTAIL"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(chip(("sharpen", 0), "Netteté", a.sharpen).on_click(cx.listener(
                        |this, _, _, cx| this.adjust(|a| a.sharpen = !a.sharpen, cx),
                    )))
                    .child(chip(("despeckle", 0), "Poussières", a.despeckle).on_click(cx.listener(
                        |this, _, _, cx| this.adjust(|a| a.despeckle = !a.despeckle, cx),
                    )))
                    .child(chip(("denoise", 0), "Réduire le grain", a.denoise).on_click(cx.listener(
                        |this, _, _, cx| this.adjust(|a| a.denoise = !a.denoise, cx),
                    ))),
            )
            .child(section("GOMME"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(chip(("erase", 0), "Gomme", self.viewer.erasing).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.viewer.erasing = !this.viewer.erasing;
                            cx.notify();
                        },
                    )))
                    // Réglage de la gomme : n'a de sens qu'une fois la gomme en main.
                    .children(self.viewer.erasing.then(|| {
                        chip(("erase", 2), "Intelligente", self.viewer.smart_erase)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_smart_erase(cx)))
                    }))
                    .children((!self.viewer.strokes.is_empty()).then(|| {
                        chip(("erase", 1), "Annuler le dernier trait", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.remember();
                                this.viewer.strokes.pop();
                                this.apply_strokes(None, cx);
                            },
                        ))
                    })),
            )
            .children(self.viewer.erasing.then(|| {
                div()
                    .text_xs()
                    .text_color(rgb(0x909090))
                    .child(if self.viewer.smart_erase {
                        "Passez sur ce qu'il faut effacer : un modèle réinvente ce qui se trouvait derrière."
                    } else {
                        "Passez sur ce qu'il faut effacer : la zone est rebouchée d'après ce qui l'entoure."
                    })
            }))
            .children(
                self.viewer.erasing.then(|| self.slider("brush", "Taille de la gomme", Slider::Brush, cx)),
            )
            .child(div().flex_1())
            .children(self.viewer.message.clone().map(|message| div().text_xs().child(message)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(chip(("reset", 0), "Réinitialiser", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.adjust(|a| *a = Adjustments::default(), cx);
                            this.viewer.strokes.clear();
                            this.apply_strokes(None, cx);
                        },
                    )))
                    .child(chip(("save", 0), "Enregistrer une copie", true).on_click(cx.listener(
                        |this, _, _, cx| this.save_copy(cx),
                    )))
                    .child(chip(("save", 1), "Agrandir…", false).on_click(cx.listener(
                        |this, _, _, cx| this.open_chooser(super::parallax::UPSCALE, cx),
                    ))),
            )
    }
}
