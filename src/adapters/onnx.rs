//! Accès partagé à ONNX Runtime : un seul environnement par processus.

use anyhow::{Context, Result, anyhow};
use ort::environment::Environment;
use ort::session::Session;
use std::path::Path;
use std::sync::OnceLock;

fn environment() -> Result<&'static Environment> {
    static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENVIRONMENT
        .get_or_init(|| ort::init().build().map_err(|err| err.to_string()))
        .as_ref()
        .map_err(|err| anyhow!("ONNX Runtime : {err}"))
}

/// Fils de calcul qu'un modèle peut utiliser pour une inférence.
#[derive(Clone, Copy)]
pub enum Threads {
    /// Tous les cœurs : pour un modèle appelé depuis un seul fil à la fois.
    All,
    /// Tous les cœurs, sans accélérateur matériel : pour un petit modèle dont
    /// une entrée peut être vide, ce que l'accélérateur d'Apple refuse.
    Plain,
    /// Un seul : pour un modèle dont chaque fil de travail a sa propre copie,
    /// afin que les copies ne se disputent pas les cœurs.
    One,
}

/// Charge un modèle ONNX depuis un fichier local.
pub fn open_session(path: &Path, threads: Threads) -> Result<Session> {
    let mut builder = Session::builder(environment()?).map_err(|err| anyhow!("{err}"))?;
    if let Threads::One = threads {
        builder = builder.with_intra_threads(1).map_err(|err| anyhow!("{err}"))?;
    }
    if let Threads::Plain = threads {
        let policy = ort::session::builder::AutoDevicePolicy::PreferCPU;
        builder = builder.with_auto_device(policy).map_err(|err| anyhow!("{err}"))?;
    }
    builder
        .commit_from_file(path)
        .map_err(|err| anyhow!("{err}"))
        .with_context(|| format!("chargement de {}", path.display()))
}

/// Points d'une image rangés en trois plans, comme les modèles les lisent : les
/// couleurs dans l'ordre `order`, chacune passée par `scale(valeur, plan)`.
pub fn planes<T: Copy + Default, const N: usize>(
    pixels: impl ExactSizeIterator<Item = [u8; N]>,
    order: [usize; 3],
    scale: impl Fn(u8, usize) -> T,
) -> Vec<T> {
    let plane = pixels.len();
    let mut out = vec![T::default(); 3 * plane];
    for (i, pixel) in pixels.enumerate() {
        for (c, &source) in order.iter().enumerate() {
            out[c * plane + i] = scale(pixel[source], c);
        }
    }
    out
}

pub const RGB: [usize; 3] = [0, 1, 2];
pub const BGR: [usize; 3] = [2, 1, 0];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_becomes_three_planes_in_the_order_asked() {
        let pixels = [[1, 2, 3, 255], [4, 5, 6, 0]];
        assert_eq!(planes(pixels.into_iter(), RGB, |v, _| v), [1, 4, 2, 5, 3, 6]);
        assert_eq!(planes(pixels.into_iter(), BGR, |v, plane| v as usize * 10 + plane), [30, 60, 21, 51, 12, 42]);
    }
}

#[cfg(test)]
mod smoke {
    use super::*;

    /// Essai manuel : affiche les entrées et sorties de modèles.
    /// `PHOTODEX_MODELS="a.onnx b.onnx" cargo test --release lists_model_ports -- --ignored --nocapture`
    #[test]
    #[ignore = "nécessite des modèles"]
    fn lists_model_ports() {
        for path in std::env::var("PHOTODEX_MODELS").unwrap().split_whitespace() {
            println!("== {path}");
            match open_session(Path::new(path), Threads::All) {
                Ok(session) => {
                    for input in session.inputs() {
                        println!("  entrée {input:?}");
                    }
                    for output in session.outputs() {
                        println!("  sortie {output:?}");
                    }
                }
                Err(err) => println!("  échec : {err:#}"),
            }
        }
    }
}
