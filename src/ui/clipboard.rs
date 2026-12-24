//! Fichiers dans le presse-papiers, que GPUI sait lire mais pas écrire sous Windows.

use gpui::{App, ClipboardEntry, ClipboardItem, ImageFormat};
use std::path::PathBuf;

/// Ce qu'on peut coller dans un dossier de photos.
pub enum Pasteable {
    Files(Vec<PathBuf>),
    Image { bytes: Vec<u8>, extension: &'static str },
}

pub fn pasteable(cx: &App) -> Option<Pasteable> {
    let item = cx.read_from_clipboard()?;
    let mut image = None;
    for entry in item.into_entries() {
        match entry {
            ClipboardEntry::ExternalPaths(paths) => return Some(Pasteable::Files(paths.paths().to_vec())),
            ClipboardEntry::Image(found) => {
                let extension = match found.format() {
                    ImageFormat::Png => "png",
                    ImageFormat::Jpeg => "jpg",
                    ImageFormat::Webp => "webp",
                    ImageFormat::Gif => "gif",
                    ImageFormat::Bmp => "bmp",
                    ImageFormat::Tiff => "tif",
                    _ => continue,
                };
                image = Some(Pasteable::Image { bytes: found.bytes().to_vec(), extension });
            }
            ClipboardEntry::String(_) => {}
        }
    }
    image
}

/// Vrai si [`put_files`] copie les fichiers eux-mêmes ; sinon, leurs chemins en texte.
pub const FILES: bool = cfg!(windows);

/// Met les fichiers `paths` dans le presse-papiers, prêts à coller dans
/// l'Explorateur ; leurs chemins y sont aussi, en texte.
pub fn put_files(paths: &[PathBuf], cx: &mut App) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let _ = cx;
        windows_files::put(paths)
    }
    #[cfg(not(windows))]
    {
        cx.write_to_clipboard(ClipboardItem::new_string(paths_text(paths)));
        Ok(())
    }
}

pub fn put_paths(paths: &[PathBuf], cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(paths_text(paths)));
}

fn paths_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("\n")
}

#[cfg(windows)]
mod windows_files {
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows::Win32::Foundation::{HANDLE, HGLOBAL, POINT};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
    use windows::Win32::UI::Shell::DROPFILES;
    use windows::core::Owned;

    pub fn put(paths: &[PathBuf]) -> anyhow::Result<()> {
        let header = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, pt: POINT::default(), fNC: false.into(), fWide: true.into() };
        // SAFETY: DROPFILES est une structure C sans pointeur ni remplissage indéfini à lire.
        let mut drop = unsafe { std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<DROPFILES>()) }.to_vec();
        let names: Vec<u16> =
            paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0])).chain([0]).collect();
        drop.extend(names.iter().flat_map(|unit| unit.to_ne_bytes()));
        let text: Vec<u8> = super::paths_text(paths)
            .replace('\n', "\r\n")
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_ne_bytes)
            .collect();
        unsafe { OpenClipboard(None)? };
        let written = (|| -> anyhow::Result<()> {
            unsafe { EmptyClipboard()? };
            set(CF_HDROP.0 as u32, &drop)?;
            set(CF_UNICODETEXT.0 as u32, &text)
        })();
        unsafe { CloseClipboard().ok() };
        written
    }

    fn set(format: u32, bytes: &[u8]) -> anyhow::Result<()> {
        unsafe {
            let global: Owned<HGLOBAL> = Owned::new(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
            let target = GlobalLock(*global);
            anyhow::ensure!(!target.is_null(), "mémoire du presse-papiers indisponible");
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
            GlobalUnlock(*global).ok();
            SetClipboardData(format, Some(HANDLE(global.0)))?;
            // Le système possède désormais cette mémoire.
            std::mem::forget(global);
        }
        Ok(())
    }
}
