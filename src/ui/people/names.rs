//! Le choix d'un prénom : un champ et, dessous, les prénoms qui lui
//! correspondent. Partagé par la visionneuse et l'écran des visages sans nom.

use crate::ui::palette::{ACTIVE, HOVER, MUTED};
use crate::ui::Gallery;
use crate::ui::text_input::{KeyOutcome, TextInput, Typing};
use gpui::{ClickEvent, Context, Div, KeyDownEvent, ScrollHandle, Stateful, Window, div, prelude::*, px, rgb};

/// Hauteur de la liste avant qu'elle défile.
const ROWS: f32 = 280.0;

/// Prénoms connus et leur ressemblance, les plus ressemblants d'abord.
pub(in crate::ui) type Names = Vec<(String, Option<f32>)>;

pub(in crate::ui) struct NameField {
    pub(in crate::ui) input: TextInput,
    pub(in crate::ui) known: Names,
    /// Ligne choisie avec les flèches.
    at: Option<usize>,
    /// Vrai dès que le champ a été modifié : la liste suit alors ce qui est tapé.
    edited: bool,
    scroll: ScrollHandle,
}

pub(in crate::ui) enum NameKey {
    Chosen(String),
    Cancelled,
    /// La touche a changé la liste ou le texte.
    Changed,
    Ignored,
}

/// Lignes de la liste quand `typed` est tapé : ce prénom lui-même d'abord,
/// connu ou à créer, puis ceux qui le contiennent.
fn offered(known: &Names, typed: &str) -> Names {
    let (typed, lower) = (typed.trim(), typed.trim().to_lowercase());
    let mut offered: Names = known.iter().filter(|(name, _)| name.to_lowercase().contains(&lower)).cloned().collect();
    offered.sort_by_key(|(name, _)| lower.is_empty() || name.to_lowercase() != lower);
    if !typed.is_empty() && !known.iter().any(|(name, _)| name.to_lowercase() == lower) {
        offered.insert(0, (typed.to_string(), None));
    }
    offered
}

impl NameField {
    pub(in crate::ui) fn new(cx: &mut gpui::App) -> Self {
        Self { input: TextInput::new(cx), known: Vec::new(), at: None, edited: false, scroll: ScrollHandle::new() }
    }

    /// Repart d'un champ qui contient `name`, sans prénom proposé.
    pub(in crate::ui) fn reset(&mut self, name: String) {
        self.input.text = name;
        self.known.clear();
        self.at = None;
        self.edited = false;
        self.scroll.scroll_to_item(0);
    }

    /// Le prénom change sous les doigts : la liste repart du texte tapé.
    pub(in crate::ui) fn typed(&mut self) {
        self.at = None;
        self.edited = true;
        self.scroll.scroll_to_item(0);
    }

    fn rows(&self) -> Names {
        offered(&self.known, if self.edited { &self.input.text } else { "" })
    }

    /// Ligne que prend Entrée : celle des flèches, sinon le prénom tapé.
    fn active(&self) -> Option<usize> {
        self.at.or((self.edited && !self.input.text.trim().is_empty()).then_some(0))
    }

    /// Le prénom que prend Entrée ; vide quand le champ l'est aussi.
    fn chosen(&self) -> String {
        match self.active().and_then(|at| self.rows().into_iter().nth(at)) {
            Some((name, _)) => name,
            None => self.input.text.trim().to_string(),
        }
    }

    pub(in crate::ui) fn on_key(&mut self, event: &KeyDownEvent, cx: &mut gpui::App) -> NameKey {
        let count = self.rows().len();
        match event.keystroke.key.as_str() {
            "down" if count > 0 => self.at = Some(self.at.map_or(0, |at| (at + 1) % count)),
            "up" if count > 0 => self.at = Some(self.at.map_or(count - 1, |at| (at + count - 1) % count)),
            _ => match self.input.on_key(event, cx) {
                KeyOutcome::Submitted => {
                    let name = self.chosen();
                    return if name.is_empty() { NameKey::Cancelled } else { NameKey::Chosen(name) };
                }
                KeyOutcome::Cancelled => return NameKey::Cancelled,
                KeyOutcome::Edited => self.typed(),
                KeyOutcome::Ignored => return NameKey::Ignored,
            },
        }
        if let Some(at) = self.at {
            self.scroll.scroll_to_item(at);
        }
        NameKey::Changed
    }

    pub(in crate::ui) fn render_input(&self, id: &'static str, window: &Window, typing: Typing<Gallery>) -> Stateful<Div> {
        self.input.render(id, "Chercher ou créer un prénom", window, typing)
    }

    /// Les prénoms proposés ; `choose` reçoit celui qu'on clique.
    pub(in crate::ui) fn render_rows(
        &self,
        cx: &mut Context<Gallery>,
        choose: impl Fn(&mut Gallery, String, &mut Window, &mut Context<Gallery>) + Clone + 'static,
    ) -> Option<Stateful<Div>> {
        let (rows, active) = (self.rows(), self.active());
        if rows.is_empty() {
            return None;
        }
        let rows = rows.into_iter().enumerate().map(|(index, (name, score))| {
            let known = self.known.iter().any(|(other, _)| *other == name);
            let label = if known { name.clone() } else { format!("Créer « {name} »") };
            let choose = choose.clone();
            div()
                .id(("name-choice", index))
                .flex()
                .justify_between()
                .items_center()
                .gap_3()
                .px_2()
                .py_1()
                .cursor_pointer()
                .when(active == Some(index), |row| row.bg(rgb(ACTIVE)))
                .hover(|style| style.bg(rgb(HOVER)))
                .role(gpui::Role::ListBoxOption)
                .aria_label(label.clone())
                .child(label)
                .children(score.map(|score| div().text_xs().text_color(rgb(MUTED)).child(format!("{:.0} %", score.max(0.0) * 100.0))))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| choose(this, name.clone(), window, cx)))
        });
        Some(
            div()
                .id("name-rows")
                .max_h(px(ROWS))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .role(gpui::Role::ListBox)
                .aria_label("Prénoms proposés")
                .children(rows),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_narrows_to_what_is_typed_and_can_create_a_name() {
        let names = vec![("Maïa".to_string(), Some(0.7)), ("Maï".to_string(), Some(0.5)), ("Paulette".to_string(), None)];
        let shown = |typed: &str| -> Vec<String> { offered(&names, typed).into_iter().map(|(name, _)| name).collect() };
        assert_eq!(shown(""), ["Maïa", "Maï", "Paulette"]);
        assert_eq!(shown(" maï "), ["Maï", "Maïa"]);
        assert_eq!(shown("Zoé"), ["Zoé"]);
        assert_eq!(shown("paul"), ["paul", "Paulette"]);
    }
}
