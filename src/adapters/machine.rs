//! Mesure rapide de la puissance de calcul du poste, pour estimer la durée
//! des traitements d'IA avant de les lancer.

use crate::domain::ports::Machine;
use std::time::{Duration, Instant};

/// Durée de la mesure : assez pour être stable, trop peu pour se remarquer.
const BUDGET: Duration = Duration::from_millis(120);
const LENGTH: usize = 4096;

/// Fait tourner tous les cœurs sur des produits scalaires, le calcul de base
/// des réseaux de neurones, et compte les opérations par seconde.
pub fn measure() -> Machine {
    let started = Instant::now();
    let operations: Vec<u64> = rayon::broadcast(|_| {
        let a: Vec<f32> = (0..LENGTH).map(|i| i as f32 * 1e-3).collect();
        let b: Vec<f32> = (0..LENGTH).map(|i| 1.0 - i as f32 * 1e-4).collect();
        let (mut done, mut sink) = (0u64, 0.0f32);
        while started.elapsed() < BUDGET {
            sink += a.iter().zip(&b).map(|(x, y)| x * y).sum::<f32>();
            done += 2 * LENGTH as u64;
        }
        std::hint::black_box(sink);
        done
    });
    let seconds = started.elapsed().as_secs_f32();
    Machine {
        cores: operations.len(),
        speed: operations.iter().sum::<u64>() as f32 / seconds / 1e9,
    }
}

#[cfg(test)]
mod smoke {
    /// Affiche la mesure de ce poste : `cargo test --release measures_this_machine -- --ignored --nocapture`
    #[test]
    #[ignore = "mesure dépendante du poste"]
    fn measures_this_machine() {
        for _ in 0..3 {
            println!("{:?}", super::measure());
        }
    }
}
