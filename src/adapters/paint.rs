//! Avatar peint par FLUX.2 klein, que fait tourner le moteur
//! stable-diffusion.cpp. Le moteur est un programme à part : sa mémoire
//! (plusieurs Go) est rendue dès l'image finie, et il est lancé sans aucun
//! accès au réseau.

use crate::domain::Picture;
use crate::domain::ports::AvatarPainter;
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Nom du moteur, dans le dossier des moteurs.
const ENGINE: &str = if cfg!(windows) { "sd-cli.exe" } else { "sd-cli" };
/// Taille de l'avatar : un format en hauteur, pour une figurine en pied.
const SIZE: (u32, u32) = (768, 1024);
/// Le modèle est distillé : quatre passes suffisent, sans guidage.
const STEPS: usize = 4;
/// Règle du bac à sable de macOS : tout est permis, sauf le réseau.
/// Ni réseau, ni écriture ailleurs que dans les dossiers temporaires : le
/// moteur ne peut donc toucher à aucune photo.
const NO_NETWORK: &str = "(version 1)(allow default)(deny network*)(deny file-write*)\
    (allow file-write* (subpath \"/private/var/folders\") (subpath \"/private/tmp\") (regex #\"^/dev/\"))";
/// Part de l'avancement attribuée au chargement des modèles, avant les passes.
const LOADING: f32 = 0.15;

static RUNS: AtomicUsize = AtomicUsize::new(0);

pub struct SdCli {
    models_dir: PathBuf,
    engine: PathBuf,
}

impl SdCli {
    /// `engines_dirs` : dossiers où chercher le moteur, par ordre de préférence.
    pub fn new(models_dir: &Path, engines_dirs: &[PathBuf]) -> Self {
        let mut candidates = engines_dirs.iter().map(|dir| dir.join(ENGINE));
        let engine = candidates.clone().find(|path| path.is_file()).or_else(|| candidates.next_back()).unwrap_or_default();
        Self { models_dir: models_dir.to_path_buf(), engine }
    }

    /// La commande du moteur, privée de réseau là où le système sait l'imposer.
    fn command(&self) -> Command {
        if cfg!(target_os = "macos") {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            command.args(["-p", NO_NETWORK]).arg(&self.engine);
            command
        } else {
            Command::new(&self.engine)
        }
    }
}

/// Passe en cours lue dans une ligne d'avancement du moteur (`| 2/4 - 15s/it`).
fn step(line: &str) -> Option<usize> {
    let (before, _) = line.split_once(&format!("/{STEPS} - "))?;
    before.rsplit(' ').next()?.parse().ok()
}

impl AvatarPainter for SdCli {
    fn paint(
        &self,
        files: &[&str],
        portrait: &Picture,
        instruction: &str,
        seed: u64,
        progress: &(dyn Fn(f32) -> bool + Sync),
    ) -> Result<Picture> {
        ensure!(self.engine.is_file(), "le moteur de dessin est absent : {}", self.engine.display());
        let file = |part: &str| {
            let found = files.iter().find(|file| file.contains(part));
            found.map(|file| self.models_dir.join(file)).with_context(|| format!("fichier {part} absent du lot"))
        };
        let (painter, reader, coder) = (file("flux")?, file("Qwen")?, file("decoder")?);

        // Nom imprévisible et dossier neuf : un dossier préparé par un autre
        // ne recevrait pas le portrait.
        let moment = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.subsec_nanos());
        let work = std::env::temp_dir().join(format!("photodex-avatar-{}-{}-{moment:09}", std::process::id(), RUNS.fetch_add(1, Relaxed)));
        std::fs::create_dir(&work).context("dossier de travail du moteur")?;
        let (reference, output) = (work.join("portrait.png"), work.join("avatar.png"));
        let result = (|| {
            image::RgbaImage::from_raw(portrait.width, portrait.height, portrait.rgba.clone())
                .context("portrait incohérent")?
                .save(&reference)?;
            let mut child = self
                .command()
                .arg("--diffusion-model").arg(&painter)
                .arg("--llm").arg(&reader)
                .arg("--vae").arg(&coder)
                .arg("-r").arg(&reference)
                .arg("-o").arg(&output)
                .args(["-p", instruction])
                .args(["--cfg-scale", "1.0", "--sampling-method", "euler"])
                .args(["--steps", &STEPS.to_string()])
                .args(["-W", &SIZE.0.to_string(), "-H", &SIZE.1.to_string()])
                .args(["-s", &seed.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .context("lancement du moteur de dessin")?;
            // Le moteur réécrit sa ligne d'avancement sur place : on lit au fil
            // de l'eau, sans attendre de fin de ligne.
            let mut stdout = child.stdout.take().context("sortie du moteur")?;
            let (mut log, mut chunk, mut reached) = (String::new(), [0u8; 512], 0f32);
            loop {
                let read = stdout.read(&mut chunk)?;
                if read == 0 {
                    break;
                }
                log.push_str(&String::from_utf8_lossy(&chunk[..read]));
                if let Some(done) = log.rsplit(['\r', '\n']).find_map(step) {
                    reached = LOADING + (1.0 - LOADING) * done as f32 / (STEPS + 1) as f32;
                }
                if !progress(reached) {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("dessin interrompu");
                }
                // Seule la fin du journal sert, pour l'avancement et les erreurs.
                if log.len() > 8192 {
                    let cut = (log.len() - 4096..log.len()).find(|&i| log.is_char_boundary(i)).unwrap_or(0);
                    log.drain(..cut);
                }
            }
            if !child.wait()?.success() || !output.is_file() {
                let last = log.lines().rev().find(|line| line.contains("[E]")).unwrap_or("échec sans message");
                bail!("le moteur de dessin a échoué : {}", last.trim());
            }
            let painted = image::open(&output).map_err(|e| anyhow!("{e}"))?.to_rgba8();
            Ok(Picture { width: painted.width(), height: painted.height(), rgba: painted.into_raw() })
        })();
        let _ = std::fs::remove_dir_all(&work);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_current_step_from_a_progress_line() {
        assert_eq!(step("  |============>      | 2/4 -  15.04s/it - ETA 00:30"), Some(2));
        assert_eq!(step("  |####| 108/108 - 640.61MB/s"), None);
    }

    /// Essai manuel : peint la figurine du visage d'une photo.
    /// Essai manuel des effets sans modèle : `PHOTODEX_SAMPLES="photo.jpg@x,y,l,h" PHOTODEX_OUT=dossier cargo test --release draws_the_effects -- --ignored`
    #[test]
    #[ignore = "nécessite une image"]
    fn draws_the_effects() {
        use crate::adapters::imaging::LocalImages;
        use crate::domain::ports::ImageFiles;
        use crate::domain::{avatar, effects::Effect};
        let var = |name: &str| std::env::var(name).unwrap();
        let sample = var("PHOTODEX_SAMPLES");
        let (path, face) = sample.split_once('@').unwrap();
        let f: Vec<f32> = face.split(',').map(|v| v.parse().unwrap()).collect();
        let portrait = avatar::portrait(&LocalImages.load(Path::new(path), 2560).unwrap(), Some([f[0], f[1], f[2], f[3]]));
        for effect in Effect::ALL {
            let out = Path::new(&var("PHOTODEX_OUT")).join(format!("{}.png", effect.word()));
            let _ = std::fs::remove_file(&out);
            LocalImages.save_png(&effect.apply(&portrait), &out).unwrap();
        }
    }

    /// `PHOTODEX_SAMPLES="photo.jpg@x,y,l,h" PHOTODEX_OUT=dossier cargo test --release paints_a_figurine -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite le moteur, les modèles et une image"]
    fn paints_a_figurine() {
        use crate::adapters::imaging::LocalImages;
        use crate::domain::avatar;
        use crate::domain::ports::ImageFiles;
        let var = |name: &str| std::env::var(name).unwrap();
        let home = PathBuf::from(var("HOME")).join(".photodex");
        let painter = SdCli::new(&home.join("models"), &[home.join("engines")]);
        let flux = std::env::var("PHOTODEX_FLUX").unwrap_or("avatar/flux-2-klein-4b-Q4_0.gguf".into());
        let files = [flux.as_str(), "avatar/Qwen3-4B-Q4_0.gguf", "avatar/full_encoder_small_decoder.safetensors"];
        let scene = std::env::var("PHOTODEX_SCENE").ok().and_then(|word| avatar::Scene::from_word(&word)).unwrap_or(avatar::Scene::Figurine);
        for (n, sample) in var("PHOTODEX_SAMPLES").split_whitespace().enumerate() {
            let (path, face) = sample.split_once('@').unwrap();
            let f: Vec<f32> = face.split(',').map(|v| v.parse().unwrap()).collect();
            let picture = LocalImages.load(Path::new(path), 2560).unwrap();
            let portrait = avatar::portrait(&picture, Some([f[0], f[1], f[2], f[3]]));
            let started = std::time::Instant::now();
            let painted = painter
                .paint(&files, &portrait, &avatar::instruction(&scene.template(), &var("PHOTODEX_WHO")), 1, &|done| { println!("avancement {done:.2}"); true })
                .unwrap();
            println!("figurine {}×{} : {:?}", painted.width, painted.height, started.elapsed());
            let out = Path::new(&var("PHOTODEX_OUT")).join(format!("{}{n}.png", scene.word()));
            let _ = std::fs::remove_file(&out);
            LocalImages.save_png(&painted, &out).unwrap();
        }
    }
}
