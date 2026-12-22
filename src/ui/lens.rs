//! Zoom et déplacement d'une image dans sa zone d'affichage.

use gpui::ScrollDelta;

/// Zoom par cran de molette (20 %) et par point de défilement au trackpad.
const WHEEL_STEP: f32 = 0.18;
const TRACKPAD_STEP: f32 = 0.006;

#[derive(Clone, Copy)]
pub struct Lens {
    /// 1 = image entière dans la zone.
    pub zoom: f32,
    /// Décalage de l'image par rapport au centre, en pixels d'écran.
    pub pan: (f32, f32),
}

impl Default for Lens {
    fn default() -> Self {
        Self { zoom: 1.0, pan: (0.0, 0.0) }
    }
}

impl Lens {
    /// Position et taille à l'écran de l'image, dans une zone `stage`.
    pub fn frame(&self, image: (f32, f32), stage: (f32, f32)) -> (f32, f32, f32, f32) {
        let fit = (stage.0 / image.0).min(stage.1 / image.1);
        let (w, h) = (image.0 * fit * self.zoom, image.1 * fit * self.zoom);
        ((stage.0 - w) / 2.0 + self.pan.0, (stage.1 - h) / 2.0 + self.pan.1, w, h)
    }

    /// Change le zoom, de 1 à `most`, en gardant fixe le point `anchor` (relatif au centre).
    pub fn zoom_by(&mut self, factor: f32, anchor: (f32, f32), most: f32) {
        let zoom = (self.zoom * factor).clamp(1.0, most);
        let ratio = zoom / self.zoom;
        self.pan = (anchor.0 - (anchor.0 - self.pan.0) * ratio, anchor.1 - (anchor.1 - self.pan.1) * ratio);
        self.zoom = zoom;
    }

    pub fn move_by(&mut self, by: (f32, f32)) {
        self.pan = (self.pan.0 + by.0, self.pan.1 + by.1);
    }

    /// Garde l'image dans la zone d'affichage.
    pub fn clamp(&mut self, image: (f32, f32), stage: (f32, f32)) {
        let (_, _, w, h) = self.frame(image, stage);
        let (max_x, max_y) = (((w - stage.0) / 2.0).max(0.0), ((h - stage.1) / 2.0).max(0.0));
        self.pan = (self.pan.0.clamp(-max_x, max_x), self.pan.1.clamp(-max_y, max_y));
    }
}

/// Facteur de zoom d'un défilement. Molette : un cran vaut un pas franc.
/// Trackpad (deux doigts) : le zoom suit le geste, point par point.
pub fn scroll_factor(delta: ScrollDelta) -> f32 {
    match delta {
        ScrollDelta::Lines(lines) => (lines.y * WHEEL_STEP).exp(),
        ScrollDelta::Pixels(pixels) => (f32::from(pixels.y) * TRACKPAD_STEP).exp(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_the_anchor_still_and_the_image_in_its_stage() {
        let (image, stage) = ((400.0, 400.0), (200.0, 200.0));
        let mut lens = Lens::default();
        assert_eq!(lens.frame(image, stage), (0.0, 0.0, 200.0, 200.0));
        lens.zoom_by(2.0, (50.0, 0.0), 12.0);
        let (left, top, width, _) = lens.frame(image, stage);
        assert_eq!((left, top, width), (-150.0, -100.0, 400.0));
        lens.move_by((1000.0, 0.0));
        lens.clamp(image, stage);
        assert_eq!(lens.frame(image, stage).0, 0.0);
        lens.zoom_by(0.001, (0.0, 0.0), 12.0);
        lens.clamp(image, stage);
        assert_eq!(lens.frame(image, stage), (0.0, 0.0, 200.0, 200.0));
    }
}
