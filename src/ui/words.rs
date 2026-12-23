//! Petits textes communs à toute l'interface : pluriels, noms qui changent
//! d'un système à l'autre, erreurs dites simplement.

use std::fmt::Display;

/// « 1 photo », « 3 photos » ; `noun` au singulier.
pub(super) fn count(n: usize, noun: &str) -> String {
    let plural = if n > 1 { "s" } else { "" };
    let words: Vec<String> = noun.split(' ').map(|word| format!("{word}{plural}")).collect();
    format!("{n} {}", words.join(" "))
}

/// La touche des raccourcis ; avec un clic, elle coche une photo de plus.
pub(super) const COMMAND_KEY: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

pub(super) const REDO_KEYS: &str = if cfg!(target_os = "macos") { "Cmd+Maj+Z" } else { "Ctrl+Y" };

/// L'erreur telle qu'on la dit à l'utilisateur : ce qui n'a pas marché, sans
/// la chaîne des causes techniques, qui va au journal.
pub(super) fn said(err: impl Display) -> String {
    eprintln!("{err:#}");
    let text = err.to_string();
    let mut letters = text.chars();
    let text: String = letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default();
    if text.ends_with(['.', '!', '?']) { text } else { format!("{text}.") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_agree_in_number() {
        assert_eq!(count(1, "photo rangée"), "1 photo rangée");
        assert_eq!(count(3, "photo rangée"), "3 photos rangées");
        assert_eq!(count(0, "résultat"), "0 résultat");
    }

    #[test]
    fn an_error_is_said_without_its_technical_causes() {
        let err = anyhow::anyhow!("os error 17").context("création de la copie");
        assert_eq!(said(&err), "Création de la copie.");
    }
}
