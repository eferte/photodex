//! Aperçu JPEG intégré aux fichiers RAW à structure TIFF (NEF, CR2, ARW, DNG).

use std::path::Path;

/// Aperçu JPEG le plus grand du fichier, et l'orientation EXIF du RAW.
pub struct Preview {
    pub jpeg: Vec<u8>,
    pub orientation: Option<u16>,
}

pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| crate::domain::RAW_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

pub fn preview(path: &Path) -> Option<Preview> {
    let data = std::fs::read(path).ok()?;
    let (start, len, orientation) = largest_jpeg(&data)?;
    Some(Preview { jpeg: data[start..start + len].to_vec(), orientation })
}

const SUB_IFDS: u16 = 0x014A;
const JPEG_OFFSET: u16 = 0x0201;
const JPEG_LENGTH: u16 = 0x0202;
const STRIP_OFFSETS: u16 = 0x0111;
const STRIP_COUNTS: u16 = 0x0117;
const ORIENTATION: u16 = 0x0112;
const MAX_IFDS: usize = 64;

struct Tiff<'a> {
    data: &'a [u8],
    big_endian: bool,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.data.get(at..at + 2)?.try_into().ok()?;
        Some(if self.big_endian { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.data.get(at..at + 4)?.try_into().ok()?;
        Some(if self.big_endian { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
    }

    /// Valeurs entières d'une entrée d'IFD (types SHORT, LONG ou IFD).
    fn values(&self, entry: usize) -> Vec<u32> {
        let (Some(kind), Some(count)) = (self.u16(entry + 2), self.u32(entry + 4)) else { return Vec::new() };
        let size = match kind {
            3 => 2,
            4 | 13 => 4,
            _ => return Vec::new(),
        };
        let count = count.min(1024) as usize;
        let base = match size * count <= 4 {
            true => entry + 8,
            false => match self.u32(entry + 8) {
                Some(offset) => offset as usize,
                None => return Vec::new(),
            },
        };
        (0..count)
            .map_while(|i| match size {
                2 => self.u16(base + 2 * i).map(u32::from),
                _ => self.u32(base + 4 * i),
            })
            .collect()
    }
}

/// Début, longueur et orientation de l'image JPEG la plus grande décodable
/// en DCT parmi tous les IFD du fichier, sous-IFD compris.
fn largest_jpeg(data: &[u8]) -> Option<(usize, usize, Option<u16>)> {
    let big_endian = match data.get(..4)? {
        [b'I', b'I', 42, 0] => false,
        [b'M', b'M', 0, 42] => true,
        _ => return None,
    };
    let tiff = Tiff { data, big_endian };
    let mut pending = vec![tiff.u32(4)? as usize];
    let mut seen = Vec::new();
    let mut orientation = None;
    let mut best: Option<(u64, usize, usize)> = None;
    while let Some(ifd) = pending.pop() {
        if ifd == 0 || seen.contains(&ifd) || seen.len() >= MAX_IFDS {
            continue;
        }
        let first = seen.is_empty();
        seen.push(ifd);
        let Some(count) = tiff.u16(ifd) else { continue };
        let mut found = Vec::new();
        let (mut jpeg, mut strips) = ((None, None), (Vec::new(), Vec::new()));
        for i in 0..count as usize {
            let entry = ifd + 2 + 12 * i;
            let Some(tag) = tiff.u16(entry) else { break };
            let first_value = || tiff.values(entry).first().copied();
            match tag {
                SUB_IFDS => pending.extend(tiff.values(entry).into_iter().map(|v| v as usize)),
                JPEG_OFFSET => jpeg.0 = first_value(),
                JPEG_LENGTH => jpeg.1 = first_value(),
                STRIP_OFFSETS => strips.0 = tiff.values(entry),
                STRIP_COUNTS => strips.1 = tiff.values(entry),
                ORIENTATION if first => orientation = first_value().map(|v| v as u16),
                _ => {}
            }
        }
        if let (Some(start), Some(len)) = jpeg {
            found.push((start as usize, len as usize));
        }
        if let ([start], [len]) = (strips.0.as_slice(), strips.1.as_slice()) {
            found.push((*start as usize, *len as usize));
        }
        for (start, len) in found {
            let Some(bytes) = start.checked_add(len).and_then(|end| data.get(start..end)) else { continue };
            if let Some(points) = dct_points(bytes)
                && best.is_none_or(|(most, ..)| points > most)
            {
                best = Some((points, start, len));
            }
        }
        if let Some(next) = tiff.u16(ifd).and_then(|n| tiff.u32(ifd + 2 + 12 * n as usize)) {
            pending.push(next as usize);
        }
    }
    best.map(|(_, start, len)| (start, len, orientation))
}

/// Nombre de points d'un JPEG classique (DCT) ; `None` pour le reste, dont
/// le JPEG sans perte qui stocke les données brutes du capteur.
fn dct_points(jpeg: &[u8]) -> Option<u64> {
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut decoder = jpeg_decoder::Decoder::new(jpeg);
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    match info.coding_process {
        jpeg_decoder::CodingProcess::Lossless => None,
        _ => Some(info.width as u64 * info.height as u64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::new(width, height);
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut out).encode_image(&image).unwrap();
        out
    }

    fn entry(out: &mut Vec<u8>, tag: u16, kind: u16, value: u32) {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(value.to_le_bytes());
    }

    /// IFD0 : orientation, vignette 16x8 et un sous-IFD ; sous-IFD : aperçu 64x32.
    fn nef_like() -> (Vec<u8>, Vec<u8>) {
        let (small, big) = (jpeg(16, 8), jpeg(64, 32));
        let ifd0 = 8;
        let sub = ifd0 + 2 + 4 * 12 + 4;
        let small_at = sub + 2 + 2 * 12 + 4;
        let big_at = small_at + small.len();
        let mut out = b"II*\0".to_vec();
        out.extend((ifd0 as u32).to_le_bytes());
        out.extend(4u16.to_le_bytes());
        entry(&mut out, ORIENTATION, 3, 6);
        entry(&mut out, SUB_IFDS, 13, sub as u32);
        entry(&mut out, JPEG_OFFSET, 4, small_at as u32);
        entry(&mut out, JPEG_LENGTH, 4, small.len() as u32);
        out.extend(0u32.to_le_bytes());
        out.extend(2u16.to_le_bytes());
        entry(&mut out, JPEG_OFFSET, 4, big_at as u32);
        entry(&mut out, JPEG_LENGTH, 4, big.len() as u32);
        out.extend(0u32.to_le_bytes());
        out.extend(&small);
        out.extend(&big);
        (out, big)
    }

    #[test]
    fn finds_the_largest_preview_in_sub_ifds() {
        let (file, big) = nef_like();
        let (start, len, orientation) = largest_jpeg(&file).unwrap();
        assert_eq!(&file[start..start + len], big.as_slice());
        assert_eq!(orientation, Some(6));
    }

    #[test]
    fn rejects_non_tiff_and_truncated_files() {
        assert!(largest_jpeg(&jpeg(8, 8)).is_none());
        let (file, _) = nef_like();
        assert!(largest_jpeg(&file[..60]).is_none());
    }
}
