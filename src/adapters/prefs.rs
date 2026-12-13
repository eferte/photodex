//! Emplacements de l'index et des modèles, choisis par l'utilisateur et gardés
//! dans un petit fichier texte du dossier de données.

use crate::domain::ports::{Location, Locations, Preferences};
use anyhow::Result;
use std::path::{Path, PathBuf};

const FILE: &str = "emplacements.txt";
const INDEX_FILE: &str = "photodex.db";
const SOURCES: &str = "sources";
const DEFAULT_SOURCE: &str = "https://huggingface.co";

pub struct FilePreferences {
    data_dir: PathBuf,
}

impl FilePreferences {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }

    /// Valeur enregistrée pour `key`, s'il y en a une.
    fn value(&self, key: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.data_dir.join(FILE)).ok()?;
        text.lines().find_map(|line| Some(line.strip_prefix(key)?.strip_prefix('=')?.to_string()))
    }

    /// Dossier choisi pour `key`, s'il y en a un.
    fn chosen(&self, key: &str) -> Option<PathBuf> {
        self.value(key).map(PathBuf::from)
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        // Une valeur sur plusieurs lignes écrirait d'autres réglages à son insu.
        anyhow::ensure!(!value.contains(['\n', '\r']), "valeur de réglage sur plusieurs lignes refusée");
        let path = self.data_dir.join(FILE);
        let mut lines: Vec<String> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.starts_with(&format!("{key}=")))
            .map(str::to_string)
            .collect();
        lines.push(format!("{key}={value}"));
        std::fs::write(path, lines.join("\n") + "\n")?;
        Ok(())
    }

    fn key(which: Location) -> &'static str {
        match which {
            Location::Index => "index",
            Location::Models => "modeles",
        }
    }
}

impl Preferences for FilePreferences {
    fn locations(&self) -> Locations {
        let index_dir = self.chosen(Self::key(Location::Index)).unwrap_or(self.data_dir.clone());
        let models = self.chosen(Self::key(Location::Models)).unwrap_or_else(|| {
            // Par défaut dans le dossier de données ; à défaut, les modèles
            // livrés à côté de l'exécutable.
            let own = self.data_dir.join("models");
            let shipped = std::env::current_exe()
                .ok()
                .and_then(|exe| Some(exe.parent()?.join("models")))
                .filter(|dir| dir.is_dir() && !own.is_dir());
            shipped.unwrap_or(own)
        });
        Locations { index: index_dir.join(INDEX_FILE), models }
    }

    fn set_location(&self, which: Location, dir: &Path) -> Result<()> {
        self.set(Self::key(which), &dir.display().to_string())
    }

    fn model_choice(&self, feature: &str) -> Option<String> {
        self.value(&format!("modele.{feature}"))
    }

    fn set_model_choice(&self, feature: &str, pack: &str) -> Result<()> {
        self.set(&format!("modele.{feature}"), pack)
    }

    fn model_sources(&self) -> Vec<String> {
        let chosen: Vec<String> = self
            .value(SOURCES)
            // Chiffré ou rien, même si le fichier a été modifié à la main.
            .map(|sources| sources.split_whitespace().filter(|source| source.starts_with("https://")).map(str::to_string).collect())
            .unwrap_or_default();
        if chosen.is_empty() { vec![DEFAULT_SOURCE.to_string()] } else { chosen }
    }

    fn set_model_sources(&self, sources: &[String]) -> Result<()> {
        self.set(SOURCES, &sources.join(" "))
    }
}
