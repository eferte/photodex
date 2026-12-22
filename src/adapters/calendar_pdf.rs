//! Calendrier mural en PDF : une page A4 par mois, la photo en haut, la
//! grille du mois dessous.

use super::imaging::{jpeg, write_new};
use crate::domain::Picture;
use crate::domain::calendar::{DAYS, MONTHS, PHOTO_RATIO, weeks};
use anyhow::Result;
use std::fmt::Write as _;
use std::path::Path;

/// Page A4 debout, en points (1/72 de pouce).
const PAGE: (f32, f32) = (595.0, 842.0);
const MARGIN: f32 = 40.0;
const WIDTH: f32 = PAGE.0 - 2.0 * MARGIN;
/// Une photo au format du calendrier emplit toute la largeur.
const PHOTO_HEIGHT: f32 = WIDTH / PHOTO_RATIO;
/// Haut de la grille des jours, sous le titre et les noms des jours.
const GRID_TOP: f32 = PAGE.1 - MARGIN - PHOTO_HEIGHT - 70.0;

/// Objets d'un fichier PDF, numérotés à partir de 1.
#[derive(Default)]
struct Pdf {
    objects: Vec<Vec<u8>>,
}

impl Pdf {
    /// Ajoute un objet et rend son numéro ; un corps vide réserve le numéro.
    fn add(&mut self, body: Vec<u8>) -> usize {
        self.objects.push(body);
        self.objects.len()
    }

    fn stream(dictionary: &str, data: &[u8]) -> Vec<u8> {
        let mut body = format!("<< {dictionary} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        body
    }

    /// Le fichier complet, avec sa table des positions ; `root` est le catalogue.
    fn finish(self, root: usize) -> Vec<u8> {
        // Les quatre octets hauts annoncent un contenu binaire aux outils de transfert.
        let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::with_capacity(self.objects.len());
        for (index, body) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let table = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
        for offset in &offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        let trailer = format!("trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{table}\n%%EOF\n", offsets.len() + 1);
        out.extend_from_slice(trailer.as_bytes());
        out
    }
}

/// `text` entre parenthèses, dans le codage WinAnsi des polices de base :
/// les lettres accentuées du français y tiennent sur un octet.
fn string(text: &str) -> Vec<u8> {
    let mut out = vec![b'('];
    for letter in text.chars() {
        match letter {
            '(' | ')' | '\\' => out.extend([b'\\', letter as u8]),
            letter if (letter as u32) < 256 => out.push(letter as u32 as u8),
            _ => out.push(b'?'),
        }
    }
    out.push(b')');
    out
}

/// Ce qui se dessine sur la page du mois `month` (de 1 à 12). `photo` :
/// largeur et hauteur de l'image `/Im`, si la page en a une.
fn page(year: u16, month: u8, photo: Option<(u32, u32)>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut text = |font: &str, size: f32, grey: f32, x: f32, y: f32, words: &str| {
        out.extend_from_slice(format!("BT /{font} {size} Tf {grey} g {x:.1} {y:.1} Td ").as_bytes());
        out.extend_from_slice(&string(words));
        out.extend_from_slice(b" Tj ET\n");
    };
    let photo_bottom = PAGE.1 - MARGIN - PHOTO_HEIGHT;
    text("F2", 26.0, 0.1, MARGIN, photo_bottom - 34.0, &format!("{} {year}", MONTHS[month as usize - 1]));
    let column = WIDTH / 7.0;
    for (at, day) in DAYS.iter().enumerate() {
        text("F1", 9.0, 0.45, MARGIN + at as f32 * column + 4.0, GRID_TOP + 6.0, day);
    }
    let weeks = weeks(year, month);
    let row = (GRID_TOP - MARGIN) / weeks.len().max(1) as f32;
    for (line, week) in weeks.iter().enumerate() {
        for (at, day) in week.iter().enumerate() {
            let Some(day) = day else { continue };
            // Samedi et dimanche en gris.
            let grey = if at >= 5 { 0.55 } else { 0.1 };
            text("F1", 13.0, grey, MARGIN + at as f32 * column + 5.0, GRID_TOP - line as f32 * row - 17.0, &day.to_string());
        }
    }
    let mut lines = String::from("0.75 G 0.5 w\n");
    for line in 0..=weeks.len() {
        let y = GRID_TOP - line as f32 * row;
        let _ = writeln!(lines, "{MARGIN:.1} {y:.1} m {:.1} {y:.1} l S", MARGIN + WIDTH);
    }
    for at in 0..=7 {
        let x = MARGIN + at as f32 * column;
        let _ = writeln!(lines, "{x:.1} {GRID_TOP:.1} m {x:.1} {MARGIN:.1} l S");
    }
    if let Some((width, height)) = photo {
        // La photo entière, au plus grand dans son cadre, centrée.
        let scale = (WIDTH / width as f32).min(PHOTO_HEIGHT / height as f32);
        let (w, h) = (width as f32 * scale, height as f32 * scale);
        let (x, y) = (MARGIN + (WIDTH - w) / 2.0, photo_bottom + (PHOTO_HEIGHT - h) / 2.0);
        let _ = writeln!(lines, "q {w:.1} 0 0 {h:.1} {x:.1} {y:.1} cm /Im Do Q");
    }
    out.extend_from_slice(lines.as_bytes());
    out
}

/// Le calendrier de l'année `year` : `photos` donne la photo de chaque mois, janvier en tête.
fn document(year: u16, photos: &[Option<Picture>]) -> Result<Vec<u8>> {
    let mut pdf = Pdf::default();
    let (catalog, pages) = (pdf.add(Vec::new()), pdf.add(Vec::new()));
    let font = |name: &str| format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>").into_bytes();
    let (regular, bold) = (pdf.add(font("Helvetica")), pdf.add(font("Helvetica-Bold")));
    let mut kids = String::new();
    for month in 1..=12u8 {
        let photo = photos.get(month as usize - 1).and_then(Option::as_ref);
        let mut resources = format!("/Font << /F1 {regular} 0 R /F2 {bold} 0 R >>");
        if let Some(photo) = photo {
            let dictionary = format!(
                "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
                photo.width, photo.height
            );
            let image = pdf.add(Pdf::stream(&dictionary, &jpeg(photo, 88)?));
            let _ = write!(resources, " /XObject << /Im {image} 0 R >>");
        }
        let drawn = page(year, month, photo.map(|photo| (photo.width, photo.height)));
        let content = pdf.add(Pdf::stream("", &drawn));
        let page = pdf.add(
            format!(
                "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 {} {}] /Resources << {resources} >> /Contents {content} 0 R >>",
                PAGE.0, PAGE.1
            )
            .into_bytes(),
        );
        let _ = write!(kids, "{page} 0 R ");
    }
    pdf.objects[pages - 1] = format!("<< /Type /Pages /Kids [{kids}] /Count 12 >>").into_bytes();
    pdf.objects[catalog - 1] = format!("<< /Type /Catalog /Pages {pages} 0 R >>").into_bytes();
    Ok(pdf.finish(catalog))
}

/// Écrit le calendrier dans un nouveau fichier ; échoue si `path` existe.
pub fn save(year: u16, photos: &[Option<Picture>], path: &Path) -> Result<()> {
    write_new(path, &document(year, photos)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_is_a_twelve_page_pdf_whose_table_points_at_its_objects() {
        let photo = Picture { width: 4, height: 2, rgba: vec![200; 32] };
        let photos: Vec<Option<Picture>> = (0..12).map(|month| (month % 2 == 0).then(|| Picture { width: 4, height: 2, rgba: photo.rgba.clone() })).collect();
        let pdf = document(2027, &photos).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4\n"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        let find = |needle: &[u8]| pdf.windows(needle.len()).position(|window| window == needle);
        assert!(find(b"/Count 12").is_some());
        // « Février » et « Août » sont écrits en WinAnsi, un octet par lettre.
        assert!(find(b"(F\xE9vrier 2027)").is_some() && find(b"(Ao\xFBt 2027)").is_some());
        // 4 objets communs, 3 par mois avec photo, 2 par mois sans.
        let table = find(b"xref\n0 35\n").expect("table des positions");
        let text = String::from_utf8_lossy(&pdf[table..]).into_owned();
        for (number, line) in text.lines().skip(3).take(34).enumerate() {
            let offset: usize = line[..10].parse().unwrap();
            assert!(pdf[offset..].starts_with(format!("{} 0 obj\n", number + 1).as_bytes()), "objet {}", number + 1);
        }
        assert!(text.contains(&format!("startxref\n{table}\n")));
    }

    #[test]
    fn text_is_escaped_and_kept_to_one_byte_a_letter() {
        assert_eq!(string("D\u{e9}c. (a\\b) \u{20ac}"), b"(D\xE9c. \\(a\\\\b\\) ?)");
    }
}
