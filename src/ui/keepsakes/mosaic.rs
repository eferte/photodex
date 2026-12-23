//! Aperçu d'une mosaïque : sa forme, et l'image qu'on grossit pour juger
//! des vignettes à la taille choisie.

use crate::ui::palette::{CONTROL, MUTED};
use crate::ui::button::{button, Look, toggle};
use super::{Keepsake, Preview};
use crate::app::{MosaicDraft, MosaicShape};
use crate::domain::mosaic::Zone;
use crate::ui::Gallery;
use crate::ui::lens::{self, Lens};
use crate::ui::settings::megabytes;
use crate::ui::viewer::to_render_image;
use crate::ui::words;
use gpui::{
    Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, RenderImage, ScrollEvent, Window, canvas, div, img,
    prelude::*, px, rgb,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// Côté de la mosaïque à l'écran.
const SHOWN: f32 = 560.0;
const STAGE: (f32, f32) = (SHOWN, SHOWN);
/// Formes proposées : vignettes par côté, et points par vignette.
const COLS: [u32; 7] = [40, 60, 80, 100, 120, 140, 160];
const SIDES: [u32; 7] = [40, 60, 80, 100, 120, 160, 240];
/// Côté d'une mosaïque en points, au plus. Mesuré : 19 200 points demandent 4 Go de mémoire.
const WIDEST: u32 = 19_200;
/// Au plus fort grossissement, l'aperçu montre ce nombre de vignettes par côté.
const CLOSEST: f32 = 4.0;

pub(super) struct MosaicView {
    pub(super) draft: Arc<MosaicDraft>,
    whole: Arc<RenderImage>,
    detail: Option<Detail>,
    /// Vrai pendant le dessin d'un détail : un seul à la fois.
    refining: bool,
    lens: Lens,
    /// Place de la mosaïque dans la fenêtre, relevée à chaque dessin.
    stage: Rc<Cell<Bounds<Pixels>>>,
    drag_from: Option<Point<Pixels>>,
}

/// La zone qu'on regarde de près, dessinée avec des vignettes de `side` points.
struct Detail {
    zone: Zone,
    side: u32,
    image: Arc<RenderImage>,
}

impl MosaicView {
    pub(super) fn images(self) -> impl Iterator<Item = Arc<RenderImage>> {
        std::iter::once(self.whole).chain(self.detail.map(|detail| detail.image))
    }

    /// Côté d'une case à l'écran.
    fn cell(&self) -> f32 {
        self.lens.frame(STAGE, STAGE).2 / self.draft.cols() as f32
    }

    /// La zone visible, et le côté de vignette qui la montre comme le
    /// fichier la montrerait à ce grossissement. `None` tant que la mosaïque
    /// en petit y suffit. `scale` : points d'écran par point de l'interface.
    fn wanted(&self, side: u32, scale: f32) -> Option<(Zone, u32)> {
        let (cols, cell) = (self.draft.cols() as usize, self.cell());
        let on_screen = (cell * scale).ceil() as u32;
        if on_screen <= self.draft.small_side().min(side) {
            return None;
        }
        let (left, top, ..) = self.lens.frame(STAGE, STAGE);
        let first = |edge: f32| ((-edge / cell).floor().max(0.0) as usize).min(cols - 1);
        let (left, top, count) = (first(left), first(top), (SHOWN / cell).ceil() as usize + 1);
        Some((Zone { left, top, cols: count.min(cols - left), rows: count.min(cols - top) }, on_screen.min(side)))
    }
}

impl Gallery {
    fn mosaic_view(&mut self) -> Option<&mut MosaicView> {
        self.keepsakes.preview.as_mut()?.mosaic.as_mut()
    }

    /// Prépare la mosaïque du portrait et du nombre de vignettes choisis, et la montre en petit.
    pub(super) fn show_mosaic(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.keepsakes.preview.as_mut().filter(|preview| preview.keepsake == Keepsake::Mosaic) else { return };
        for image in preview.mosaic.take().into_iter().flat_map(MosaicView::images) {
            cx.drop_image(image, None);
        }
        let Some(face) = preview.periods.first().and_then(|period| Some(period.first()?.face)) else { return };
        let (person, cols) = (preview.person, self.keepsakes.shape.cols);
        self.keepsakes.making = Some("Mosaïque : aperçu…");
        let library = self.library.clone();
        Self::background(cx, move || library.mosaic_draft(person, face, cols), move |this, made, cx| {
            this.keepsakes.making = None;
            match (made, this.keepsakes.preview.as_mut()) {
                (Ok((draft, small)), Some(preview)) => {
                    preview.mosaic = Some(MosaicView {
                        draft: Arc::new(draft),
                        whole: to_render_image(small),
                        detail: None,
                        refining: false,
                        lens: Lens::default(),
                        stage: Rc::default(),
                        drag_from: None,
                    });
                }
                (Ok(_), None) => {}
                (Err(err), _) => this.tell(words::said(&err)),
            }
            cx.notify();
        });
    }

    /// Change le nombre de vignettes par côté ; leur taille suit si l'image deviendrait trop grande.
    fn set_mosaic_cols(&mut self, cols: u32, cx: &mut Context<Self>) {
        if self.keepsakes.making.is_some() {
            return;
        }
        let shape = &mut self.keepsakes.shape;
        shape.cols = cols;
        let widest = SIDES.into_iter().filter(|side| cols * side <= WIDEST).max().unwrap_or(SIDES[0]);
        shape.side = shape.side.min(widest);
        self.show_mosaic(cx);
        cx.notify();
    }

    fn set_mosaic_side(&mut self, side: u32, window: &Window, cx: &mut Context<Self>) {
        self.keepsakes.shape.side = side;
        self.refine_mosaic(window.scale_factor(), cx);
        cx.notify();
    }

    /// Redessine la zone regardée de près avec la taille de vignette choisie.
    fn refine_mosaic(&mut self, scale: f32, cx: &mut Context<Self>) {
        let (side, library) = (self.keepsakes.shape.side, self.library.clone());
        let Some(view) = self.mosaic_view() else { return };
        let wanted = view.wanted(side, scale);
        if view.refining || wanted == view.detail.as_ref().map(|detail| (detail.zone, detail.side)) {
            return;
        }
        let Some((zone, side)) = wanted else {
            if let Some(detail) = view.detail.take() {
                cx.drop_image(detail.image, None);
            }
            return;
        };
        view.refining = true;
        let (draft, asked) = (view.draft.clone(), view.draft.clone());
        Self::background(cx, move || library.mosaic_detail(&draft, zone, side), move |this, made, cx| {
            let Some(view) = this.mosaic_view().filter(|view| Arc::ptr_eq(&view.draft, &asked)) else { return };
            view.refining = false;
            match made {
                Ok(picture) => {
                    let detail = Detail { zone, side, image: to_render_image(picture) };
                    if let Some(previous) = view.detail.replace(detail) {
                        cx.drop_image(previous.image, None);
                    }
                    // La vue a pu bouger pendant le dessin.
                    this.refine_mosaic(scale, cx);
                }
                Err(err) => eprintln!("{err:#}"),
            }
            cx.notify();
        });
    }

    /// Grossit la mosaïque autour du point `position` de la fenêtre.
    fn zoom_mosaic(&mut self, factor: f32, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let most = self.keepsakes.shape.cols as f32 / CLOSEST;
        let Some(view) = self.mosaic_view() else { return };
        let centre = view.stage.get().center();
        view.lens.zoom_by(factor, (f32::from(position.x - centre.x), f32::from(position.y - centre.y)), most);
        view.lens.clamp(STAGE, STAGE);
        self.refine_mosaic(window.scale_factor(), cx);
        cx.notify();
    }

    /// Sur la mosaïque, la molette grossit : la liste de l'aperçu reste en place.
    fn on_mosaic_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.zoom_mosaic(lens::scroll_factor(event.delta), event.position, window, cx);
    }

    fn on_mosaic_pinch(&mut self, event: &gpui::PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_mosaic((1.0 + event.delta).max(0.1), event.position, window, cx);
    }

    fn on_mosaic_drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.mosaic_view() else { return };
        let Some(from) = view.drag_from else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            view.drag_from = None;
            return;
        }
        view.lens.move_by((f32::from(event.position.x - from.x), f32::from(event.position.y - from.y)));
        view.lens.clamp(STAGE, STAGE);
        view.drag_from = Some(event.position);
        self.refine_mosaic(window.scale_factor(), cx);
        cx.notify();
    }

    fn reset_mosaic_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(view) = self.mosaic_view() {
            view.lens = Lens::default();
        }
        self.refine_mosaic(window.scale_factor(), cx);
        cx.notify();
    }

    /// Réglages d'une mosaïque, et la mosaïque qu'on grossit.
    pub(super) fn render_mosaic(&self, preview: &Preview, cx: &mut Context<Self>) -> gpui::Div {
        let shape = self.keepsakes.shape;
        let label = |text: &'static str| div().w(px(170.0)).text_color(rgb(MUTED)).child(text);
        let cols = COLS.into_iter().map(|cols| {
            toggle(("mosaic-cols", cols as usize), cols.to_string(), shape.cols == cols)
                .on_click(cx.listener(move |this, _, _, cx| this.set_mosaic_cols(cols, cx)))
        });
        let sides = SIDES.into_iter().filter(|side| shape.cols * side <= WIDEST).map(|side| {
            toggle(("mosaic-side", side as usize), format!("{side} points"), shape.side == side)
                .on_click(cx.listener(move |this, _, window, cx| this.set_mosaic_side(side, window, cx)))
        });
        let said = format!(
            "{} : image de {width} × {width} points, fichier d'environ {}. Sa création demande environ {} de mémoire.",
            words::count((shape.cols * shape.cols) as usize, "vignette"),
            megabytes(shape.file_size()),
            megabytes(shape.memory()),
            width = shape.width()
        );
        let settings = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().flex_wrap().items_center().gap_1().child(label("Vignettes par côté :")).children(cols))
            .child(div().flex().flex_wrap().items_center().gap_1().child(label("Taille d'une vignette :")).children(sides))
            .child(div().text_sm().text_color(rgb(MUTED)).child(said));
        let stage = div().id("mosaic-stage").relative().size(px(SHOWN)).rounded_md().overflow_hidden().bg(rgb(CONTROL));
        let Some(view) = &preview.mosaic else { return settings.child(stage) };

        let whole = (view.lens.zoom > 1.0).then(|| {
            button("mosaic-whole", "Vue entière", Look::Plain).on_click(cx.listener(|this, _, window, cx| this.reset_mosaic_view(window, cx)))
        });
        let hint = div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(32.0))
            .text_sm()
            .text_color(rgb(MUTED))
            .child(format!("Molette ou pincement : grossir. Glisser : déplacer. {} %", (view.lens.zoom * 100.0).round()))
            .children(whole);
        let (left, top, wide, high) = view.lens.frame(STAGE, STAGE);
        let cell = view.cell();
        let detail = view.detail.as_ref().map(|detail| {
            let Zone { left: first, top: above, cols, rows } = detail.zone;
            img(detail.image.clone())
                .absolute()
                .left(px(left + first as f32 * cell))
                .top(px(top + above as f32 * cell))
                .w(px(cols as f32 * cell))
                .h(px(rows as f32 * cell))
        });
        let place = view.stage.clone();
        let stage = stage
            .on_scroll(cx.listener(Self::on_mosaic_scroll))
            .on_pinch(cx.listener(Self::on_mosaic_pinch))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    if let Some(view) = this.mosaic_view() {
                        view.drag_from = Some(event.position);
                    }
                }),
            )
            .on_mouse_move(cx.listener(Self::on_mosaic_drag))
            .child(canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .child(img(view.whole.clone()).absolute().left(px(left)).top(px(top)).w(px(wide)).h(px(high)))
            .children(detail);
        settings.child(hint).child(stage)
    }
}

/// La forme d'une mosaïque et son plan, pour la créer.
pub(super) fn chosen(preview: Option<&Preview>, shape: MosaicShape) -> Option<(Arc<MosaicDraft>, u32)> {
    Some((preview?.mosaic.as_ref()?.draft.clone(), shape.side))
}
