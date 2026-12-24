//! Recherche sémantique : classement des médias par proximité avec une requête.

use super::{MediaId, PersonId};
use rayon::prelude::*;

/// Part de la proximité du meilleur résultat en dessous de laquelle un média
/// n'est plus montré. Réglé sur une vraie bibliothèque : garde les sujets
/// présents en nombre, coupe la longue traîne sans rapport.
const RELEVANCE: f32 = 0.75;

/// Empreintes de toute la bibliothèque, en mémoire, prêtes à être comparées.
#[derive(Default)]
pub struct SearchIndex {
    ids: Vec<MediaId>,
    /// Empreintes mises bout à bout, `dim` valeurs par média.
    vectors: Vec<f32>,
    dim: usize,
}

impl SearchIndex {
    pub fn new(embeddings: Vec<(MediaId, Vec<f32>)>) -> Self {
        let dim = embeddings.first().map_or(0, |(_, vector)| vector.len());
        let mut index = Self { ids: Vec::new(), vectors: Vec::new(), dim };
        for (id, vector) in embeddings {
            if vector.len() == dim {
                index.ids.push(id);
                index.vectors.extend(vector);
            }
        }
        index
    }

    /// L'empreinte de chaque média.
    pub fn vectors(&self) -> std::collections::HashMap<MediaId, &[f32]> {
        self.ids.iter().copied().zip(self.vectors.chunks_exact(self.dim.max(1))).collect()
    }

    /// Les médias pertinents pour `query` parmi ceux que `keep` accepte, du
    /// plus proche au moins proche, `limit` au plus.
    ///
    /// Les proximités ne disent pas « oui » ou « non » dans l'absolu, mais elles
    /// chutent après les bons résultats : on s'arrête dès qu'un média est
    /// nettement moins proche que le meilleur ([`RELEVANCE`]).
    pub fn relevant(&self, query: &[f32], limit: usize, keep: impl Fn(MediaId) -> bool) -> Vec<MediaId> {
        let mut kept = self.scored(query).into_iter().filter(|(_, id)| keep(*id)).peekable();
        let floor = kept.peek().map_or(0.0, |(best, _)| best * RELEVANCE);
        kept.take_while(|(score, _)| *score >= floor).take(limit).map(|(_, id)| id).collect()
    }

    /// Tous les médias avec leur proximité à `query`, du plus proche au moins proche.
    pub fn scored(&self, query: &[f32]) -> Vec<(f32, MediaId)> {
        if self.dim == 0 || query.len() != self.dim {
            return Vec::new();
        }
        let mut scored: Vec<(f32, MediaId)> = self
            .vectors
            .par_chunks_exact(self.dim)
            .zip(&self.ids)
            .map(|(vector, &id)| (vector.iter().zip(query).map(|(a, b)| a * b).sum(), id))
            .collect();
        scored.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        scored
    }
}

/// Mots qui ne font que relier un prénom au reste de la requête.
const LINK_WORDS: &[&str] = &[
    "de", "d", "avec", "et", "les", "des", "photo", "photos", "image", "images", "tous", "toutes",
    "trouve", "donne", "moi", "montre",
];

/// Texte ramené à des minuscules sans accents, pour comparer sans tenir
/// compte de la casse ni des accents.
fn folded(text: &str) -> String {
    let plain = |c: char| match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        other => other,
    };
    text.to_lowercase().chars().map(plain).collect()
}

/// Photos dont le texte lu (`texts`) contient tous les mots de `query`,
/// dans l'ordre de `texts`. Les mots d'une seule lettre ne comptent pas.
pub fn written(texts: &[(MediaId, String)], query: &str) -> Vec<MediaId> {
    let query = folded(query);
    let words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric()).filter(|word| word.chars().count() >= 2).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let matching = texts.iter().filter(|(_, text)| {
        let text = folded(text);
        words.iter().all(|word| text.contains(word))
    });
    matching.map(|(id, _)| *id).collect()
}

/// Sépare une requête en personnes citées et description restante :
/// « portraits d'Paulette » donne Paulette et « portraits ». Sans personne reconnue, la
/// requête est rendue telle quelle.
pub fn split_people(query: &str, named: &[(PersonId, String)]) -> (Vec<PersonId>, String) {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect()
    };
    let plain = |words: &[String]| -> Vec<String> { words.iter().map(|word| folded(word)).collect() };
    let tokens = words(query);
    let heard = plain(&tokens);
    let mut used = vec![false; tokens.len()];
    let mut people = Vec::new();
    for (id, name) in named {
        let name = plain(&words(name));
        if name.is_empty() || name.len() > heard.len() {
            continue;
        }
        if let Some(start) = (0..=heard.len() - name.len()).find(|&start| heard[start..start + name.len()] == name[..]) {
            used[start..start + name.len()].fill(true);
            people.push(*id);
        }
    }
    if people.is_empty() {
        return (people, query.trim().to_string());
    }
    let rest: Vec<&str> = tokens
        .iter()
        .zip(&used)
        .filter(|(token, used)| !**used && !LINK_WORDS.contains(&token.as_str()))
        .map(|(token, _)| token.as_str())
        .collect();
    (people, rest.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_are_found_by_the_text_written_in_them() {
        let texts = [(1, "RUE\nDES LILAS".to_string()), (2, "Entrée du Château".to_string()), (3, "QUECHUA".to_string())];
        assert_eq!(written(&texts, "rue des lilas"), [1]);
        assert_eq!(written(&texts, "chateau"), [2]);
        assert_eq!(written(&texts, "a"), [] as [MediaId; 0]);
        assert_eq!(written(&texts, "plage"), [] as [MediaId; 0]);
    }

    #[test]
    fn ranks_by_similarity() {
        let index =
            SearchIndex::new(vec![(1, vec![1.0, 0.0]), (2, vec![0.0, 1.0]), (3, vec![0.7, 0.7])]);
        // Le média 2, sans rapport, est écarté ; puis la limite et le filtre.
        assert_eq!(index.relevant(&[1.0, 0.0], 10, |_| true), vec![1]);
        assert_eq!(index.relevant(&[0.8, 0.6], 10, |_| true), vec![3, 1]);
        assert_eq!(index.relevant(&[0.8, 0.6], 1, |_| true), vec![3]);
        assert_eq!(index.relevant(&[0.8, 0.6], 10, |id| id != 3), vec![1, 2]);
        assert_eq!(index.relevant(&[1.0], 2, |_| true), Vec::<MediaId>::new());
    }

    #[test]
    fn splits_people_from_description() {
        let named = [(1, "Paulette".to_string()), (2, "Paul".to_string())];
        assert_eq!(split_people("portraits d'Paulette", &named), (vec![1], "portraits".into()));
        assert_eq!(split_people("paulette à la mer", &named), (vec![1], "à la mer".into()));
        assert_eq!(split_people("photos de Paul et Paulette", &named), (vec![1, 2], String::new()));
        assert_eq!(split_people("la montagne", &named), (vec![], "la montagne".into()));
        let accented = [(3, "Zoé".to_string())];
        assert_eq!(split_people("zoe à la mer", &accented), (vec![3], "à la mer".into()));
        // « Paulettine » n'est pas « Paulette ».
        assert_eq!(split_people("Paulettine", &named), (vec![], "Paulettine".into()));
    }
}
