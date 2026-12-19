use crate::app::Library;
use gpui::RenderImage;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Nombre maximal de vignettes décodées gardées en mémoire.
const CAPACITY: usize = 1500;

pub type Thumb = Option<Arc<RenderImage>>;

/// Images décodées, chargées à la demande, par identifiant. `None` = pas
/// d'image (vidéo, format non décodé, pas encore analysé).
#[derive(Default)]
pub struct ThumbCache {
    thumbs: HashMap<i64, Thumb>,
    loading: HashSet<i64>,
}

impl ThumbCache {
    pub fn get(&self, id: i64) -> Option<&Arc<RenderImage>> {
        self.thumbs.get(&id)?.as_ref()
    }

    /// Parmi `ids`, ceux qu'il faut charger ; ils sont marqués « en cours ».
    pub fn claim_missing(&mut self, ids: &[i64]) -> Vec<i64> {
        ids.iter()
            .copied()
            .filter(|id| !self.thumbs.contains_key(id) && self.loading.insert(*id))
            .collect()
    }

    pub fn insert(&mut self, loaded: Vec<(i64, Thumb)>) {
        for (id, thumb) in loaded {
            self.loading.remove(&id);
            self.thumbs.insert(id, thumb);
        }
    }

    /// Oublie les médias sans vignette pour les redemander (l'indexation a avancé).
    pub fn retry_missing(&mut self) {
        self.thumbs.retain(|_, thumb| thumb.is_some());
    }

    pub fn forget(&mut self, ids: &[i64]) {
        for id in ids {
            self.thumbs.remove(id);
        }
    }

    /// Quand le cache déborde, retire tout sauf `keep` et renvoie les images à libérer.
    pub fn evict(&mut self, keep: &[i64]) -> Vec<Arc<RenderImage>> {
        if self.thumbs.len() <= CAPACITY {
            return Vec::new();
        }
        let keep: HashSet<i64> = keep.iter().copied().collect();
        let mut evicted = Vec::new();
        self.thumbs.retain(|id, thumb| {
            let kept = keep.contains(id);
            if !kept {
                evicted.extend(thumb.take());
            }
            kept
        });
        evicted
    }
}

/// D'où vient l'image d'un cache.
#[derive(Clone, Copy)]
pub enum Source {
    /// Vignette d'un média, par `i64`.
    Media,
    /// Portrait d'un visage, par `FaceId`.
    Face,
}

/// Lit et décode les vignettes ; à appeler hors du thread d'interface.
pub fn load(library: &Library, source: Source, ids: &[i64]) -> Vec<(i64, Thumb)> {
    let catalog = library.catalog().ok();
    ids.iter()
        .map(|&id| {
            let thumb = catalog.as_ref().and_then(|catalog| {
                let jpeg = match source {
                    Source::Media => catalog.thumbnail(id),
                    Source::Face => catalog.face_crop(id),
                }
                .ok()??;
                let mut rgba = image::load_from_memory(&jpeg).ok()?.into_rgba8();
                // GPUI attend du BGRA.
                rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.swap(0, 2));
                Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
            });
            (id, thumb)
        })
        .collect()
}
