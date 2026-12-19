use crate::domain::ports::MediaSource;
use crate::domain::{FileStamp, FoundFile, MediaKind};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Système de fichiers local (disques internes, externes, partages montés).
pub struct LocalFiles;

impl MediaSource for LocalFiles {
    fn list(&self, root: &Path) -> Option<Vec<FoundFile>> {
        if !root.is_dir() {
            return None;
        }
        let walker = walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
            // Ignore les fichiers et dossiers cachés (.Trashes, .DS_Store, ...).
            e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.')
        });
        let files = walker
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .filter_map(|entry| {
                let kind = MediaKind::from_extension(entry.path().extension()?.to_str()?)?;
                let meta = entry.metadata().ok()?;
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                Some(FoundFile {
                    rel_path: entry.path().strip_prefix(root).ok()?.to_string_lossy().into_owned(),
                    kind,
                    stamp: FileStamp { size: meta.len(), mtime },
                })
            })
            .collect();
        Some(files)
    }

    fn trash(&self, path: &Path) -> anyhow::Result<()> {
        trash::delete(path).map_err(|err| anyhow::anyhow!("mise à la corbeille de {} : {err}", path.display()))
    }

    fn is_available(&self, path: &Path) -> bool {
        path.exists()
    }

    fn copy(&self, from: &Path, to: &Path) -> anyhow::Result<()> {
        let mut source = std::fs::File::open(from)?;
        let mut target = new_file(to)?;
        if let Err(err) = std::io::copy(&mut source, &mut target) {
            drop(target);
            std::fs::remove_file(to).ok();
            return Err(anyhow::anyhow!("copie de {} : {err}", from.display()));
        }
        Ok(())
    }

    fn create(&self, path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        use std::io::Write;
        Ok(new_file(path)?.write_all(bytes)?)
    }

    fn fingerprint(&self, path: &Path) -> Option<[u8; 32]> {
        use sha2::Digest;
        use std::io::Read;
        let mut file = std::fs::File::open(path).ok()?;
        let mut hasher = sha2::Sha256::new();
        let mut buffer = vec![0; 1 << 20];
        loop {
            match file.read(&mut buffer).ok()? {
                0 => return Some(hasher.finalize().into()),
                read => hasher.update(&buffer[..read]),
            }
        }
    }
}

fn new_file(path: &Path) -> anyhow::Result<std::fs::File> {
    std::fs::File::create_new(path).map_err(|err| anyhow::anyhow!("création de {} : {err}", path.display()))
}
