//! Rotation écrite dans un JPEG : seule l'orientation EXIF change, les pixels
//! restent tels quels. Les autres formats, RAW compris, sont laissés intacts.

use anyhow::{Context, Result};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

const ORIENTATION: u16 = 0x0112;
const SHORT: u16 = 3;

/// Orientation EXIF après `quarter_turns` quarts de tour horaires de plus.
fn turned(orientation: u16, quarter_turns: u8) -> u16 {
    const UPRIGHT: [u16; 4] = [1, 6, 3, 8];
    const MIRRORED: [u16; 4] = [2, 7, 4, 5];
    let (cycle, at) = match MIRRORED.iter().position(|&known| known == orientation) {
        Some(at) => (MIRRORED, at),
        None => (UPRIGHT, UPRIGHT.iter().position(|&known| known == orientation).unwrap_or(0)),
    };
    cycle[(at + quarter_turns as usize) % 4]
}

/// Ce qui précède les pixels d'un JPEG : la place du bloc TIFF de son EXIF,
/// s'il en a un, et celle où en insérer un (après l'en-tête JFIF).
struct Header {
    exif: Option<usize>,
    insert_at: usize,
}

fn header(data: &[u8]) -> Option<Header> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let (mut at, mut insert_at) = (2, 2);
    loop {
        let marker = *data.get(at + 1)?;
        if data[at] != 0xFF || marker == 0xDA || marker == 0xD9 {
            return Some(Header { exif: None, insert_at });
        }
        let length = u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]) as usize;
        if marker == 0xE1 && data.get(at + 4..at + 10) == Some(b"Exif\0\0") {
            return Some(Header { exif: Some(at + 10), insert_at });
        }
        at += 2 + length;
        if marker == 0xE0 {
            insert_at = at;
        }
    }
}

/// Place de la valeur d'orientation dans le premier IFD du bloc TIFF `tiff`,
/// et son boutisme.
fn orientation_value(tiff: &[u8]) -> Option<(usize, bool)> {
    let big_endian = match tiff.get(..4)? {
        [b'I', b'I', 42, 0] => false,
        [b'M', b'M', 0, 42] => true,
        _ => return None,
    };
    let u16_at = |at: usize| {
        let bytes: [u8; 2] = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if big_endian { u16::from_be_bytes(bytes) } else { u16::from_le_bytes(bytes) })
    };
    let u32_at = |at: usize| {
        let bytes: [u8; 4] = tiff.get(at..at + 4)?.try_into().ok()?;
        Some(if big_endian { u32::from_be_bytes(bytes) } else { u32::from_le_bytes(bytes) })
    };
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    (0..count)
        .map(|i| ifd + 2 + 12 * i)
        .find(|&entry| u16_at(entry) == Some(ORIENTATION) && u16_at(entry + 2) == Some(SHORT) && u32_at(entry + 4) == Some(1))
        .map(|entry| (entry + 8, big_endian))
}

/// Segment EXIF qui ne porte que l'orientation.
fn exif_segment(orientation: u16) -> Vec<u8> {
    let mut tiff = b"II*\0".to_vec();
    tiff.extend(8u32.to_le_bytes());
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(ORIENTATION.to_le_bytes());
    tiff.extend(SHORT.to_le_bytes());
    tiff.extend(1u32.to_le_bytes());
    tiff.extend(orientation.to_le_bytes());
    tiff.extend([0; 2]);
    tiff.extend(0u32.to_le_bytes());
    let mut segment = vec![0xFF, 0xE1];
    segment.extend((2 + 6 + tiff.len() as u16).to_be_bytes());
    segment.extend(b"Exif\0\0");
    segment.extend(tiff);
    segment
}

/// Pivote le JPEG `path` de `quarter_turns` quarts de tour horaires. `false`
/// si le fichier n'est pas un JPEG, ou si son EXIF n'a pas de place pour
/// l'orientation : il reste alors tel quel.
pub fn turn(path: &Path, quarter_turns: u8) -> Result<bool> {
    if super::raw::is_raw(path) {
        return Ok(false);
    }
    let data = std::fs::read(path).with_context(|| format!("lecture de {}", path.display()))?;
    let Some(header) = header(&data) else { return Ok(false) };
    // La date du fichier sert de date de prise de vue aux photos sans EXIF : elle est gardée.
    let modified = std::fs::metadata(path).and_then(|file| file.modified()).ok();
    let dated = |path: &Path| -> Result<()> {
        if let Some(modified) = modified {
            std::fs::OpenOptions::new().write(true).open(path)?.set_modified(modified)?;
        }
        Ok(())
    };
    match header.exif {
        Some(tiff) => {
            let Some((value, big_endian)) = orientation_value(&data[tiff..]) else { return Ok(false) };
            let at = tiff + value;
            let old = [data[at], data[at + 1]];
            let old = if big_endian { u16::from_be_bytes(old) } else { u16::from_le_bytes(old) };
            let new = turned(old, quarter_turns);
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .with_context(|| format!("ouverture en écriture de {}", path.display()))?;
            file.seek(SeekFrom::Start(at as u64))?;
            file.write_all(&if big_endian { new.to_be_bytes() } else { new.to_le_bytes() })?;
            drop(file);
            dated(path)?;
        }
        None => {
            let mut turned_file = data[..header.insert_at].to_vec();
            turned_file.extend(exif_segment(turned(1, quarter_turns)));
            turned_file.extend(&data[header.insert_at..]);
            // Écrit à côté puis mis à la place : une panne en cours de route laisse l'original entier.
            let beside = path.with_extension("photodex-rotation");
            let written = std::fs::write(&beside, turned_file).map_err(anyhow::Error::from).and_then(|()| dated(&beside));
            if let Err(err) = written.and_then(|()| Ok(std::fs::rename(&beside, path)?)) {
                let _ = std::fs::remove_file(&beside);
                return Err(err).with_context(|| format!("remplacement de {}", path.display()));
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::imaging::decode;

    fn jpeg(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("photodex-essai-{}-{name}.jpg", std::process::id()));
        // Large de 4, haute de 2 ; la moitié gauche est blanche.
        let image = image::RgbImage::from_fn(4, 2, |x, _| image::Rgb(if x < 2 { [255; 3] } else { [0; 3] }));
        image.save(&path).unwrap();
        path
    }

    #[test]
    fn orientations_follow_quarter_turns() {
        assert_eq!([1, 2, 3].map(|turns| turned(1, turns)), [6, 3, 8]);
        assert_eq!(turned(8, 1), 1);
        assert_eq!(turned(2, 1), 7);
        assert_eq!(turned(5, 3), 4);
    }

    #[test]
    fn a_jpeg_is_turned_in_its_file_and_keeps_its_pixels() {
        let path = jpeg("rotation");
        let pixels = |data: &[u8]| data[data.windows(2).position(|pair| pair == [0xFF, 0xDB]).unwrap()..].to_vec();
        let before = std::fs::read(&path).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        let date = || std::fs::metadata(&path).unwrap().modified().unwrap();

        // Sans EXIF : un bloc est ajouté. Le blanc passe de gauche en haut.
        assert!(turn(&path, 1).unwrap());
        let image = decode(&path).unwrap().into_rgb8();
        assert_eq!(image.dimensions(), (2, 4));
        assert!(image.get_pixel(0, 0)[0] > 200 && image.get_pixel(0, 3)[0] < 50);
        let once = std::fs::read(&path).unwrap();
        assert_eq!(pixels(&once), pixels(&before));
        assert_eq!(date(), old);

        // Avec EXIF : seuls les deux octets de l'orientation changent.
        assert!(turn(&path, 2).unwrap());
        let twice = std::fs::read(&path).unwrap();
        assert_eq!(twice.len(), once.len());
        assert_eq!(date(), old);
        assert!(twice.iter().zip(&once).filter(|(a, b)| a != b).count() <= 2);
        let image = decode(&path).unwrap().into_rgb8();
        assert!(image.get_pixel(0, 3)[0] > 200 && image.get_pixel(0, 0)[0] < 50);

        assert!(turn(&path, 1).unwrap());
        assert_eq!(decode(&path).unwrap().into_rgb8().dimensions(), (4, 2));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn other_formats_are_left_alone() {
        let path = std::env::temp_dir().join(format!("photodex-essai-{}-rotation.png", std::process::id()));
        image::RgbImage::new(2, 2).save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(!turn(&path, 1).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let raw = path.with_extension("nef");
        std::fs::write(&raw, &before).unwrap();
        assert!(!turn(&raw, 1).unwrap());
        assert_eq!(std::fs::read(&raw).unwrap(), before);
        std::fs::remove_file(path).ok();
        std::fs::remove_file(raw).ok();
    }

    /// Vraies photos : `PHOTODEX_SAMPLES` liste des fichiers, pivotés sur des copies.
    #[test]
    #[ignore]
    fn real_photos_turn_and_come_back() {
        for sample in std::env::var("PHOTODEX_SAMPLES").unwrap().split(';') {
            let sample = Path::new(sample);
            let copy = std::env::temp_dir().join(format!("photodex-essai-rotation-{}", sample.file_name().unwrap().to_string_lossy()));
            std::fs::copy(sample, &copy).unwrap();
            let original = std::fs::read(&copy).unwrap();
            let upright = decode(&copy).unwrap();
            let written = turn(&copy, 1).unwrap();
            let turned = decode(&copy).unwrap();
            println!("{} : écrit={written}, {}x{} -> {}x{}", sample.display(), upright.width(), upright.height(), turned.width(), turned.height());
            if written {
                assert_eq!((turned.width(), turned.height()), (upright.height(), upright.width()));
                let changed = std::fs::read(&copy).unwrap();
                assert_eq!(changed.len(), original.len());
                println!("   octets changés : {}", changed.iter().zip(&original).filter(|(a, b)| a != b).count());
                assert!(turn(&copy, 3).unwrap());
            }
            assert!(std::fs::read(&copy).unwrap() == original, "le fichier ne revient pas à l'identique");
            std::fs::remove_file(copy).ok();
        }
    }
}
