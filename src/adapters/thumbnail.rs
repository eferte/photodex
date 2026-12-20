use super::imaging::{fit_within, working_of};
use crate::domain::ports::Analyzer;
use crate::domain::{Finding, Media, MediaKind};

const THUMB_SIZE: u32 = 256;

/// Vignette JPEG et dimensions des images.
pub struct Thumbnailer;

impl Analyzer for Thumbnailer {
    fn name(&self) -> &'static str {
        "thumbnail"
    }

    fn version(&self) -> u32 {
        1
    }

    fn analyze(&self, media: &Media) -> Vec<Finding> {
        if media.kind != MediaKind::Image {
            return Vec::new();
        }
        let Some(working) = working_of(media) else { return Vec::new() };
        let (width, height) = working.original;
        let mut findings = vec![Finding::Dimensions { width, height }];
        let image = &working.image;
        let (w, h) = fit_within(image.width(), image.height(), THUMB_SIZE);
        let thumb = image::imageops::thumbnail(image, w, h);
        let mut jpeg = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80);
        if encoder.encode_image(&thumb).is_ok() {
            findings.push(Finding::Thumbnail(jpeg));
        }
        findings
    }
}
