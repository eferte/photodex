//! Adaptateurs : implémentations techniques des ports du domaine.

pub mod select;
pub mod siglip;
pub mod erase;
pub mod exif;
pub mod faces;
pub mod fs;
pub mod cutout;
pub mod depth;
pub mod paint;
pub mod stylize;
pub mod imaging;
pub mod machine;
pub mod models;
mod onnx;
mod parallax_page;
pub mod ocr;
mod orientation;
pub mod prefs;
pub mod quality;
mod raw;
pub mod sqlite;
pub mod thumbnail;
pub mod upscale;
