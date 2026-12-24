//! Navigation au clavier : Tab passe d'un bouton ou d'une zone à l'autre ;
//! dans la zone des vignettes et le bandeau des personnes, les flèches
//! déplacent un curseur et Entrée active l'élément.

use super::Gallery;
use gpui::{Context, KeyDownEvent, ScrollStrategy, Window};

/// Rangées franchies par Page précédente / Page suivante.
const PAGE_ROWS: usize = 4;

impl Gallery {
    /// Garde toujours un élément sous le focus, sans quoi aucune touche
    /// n'arrive à l'application.
    pub(super) fn keep_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewer_open = self.viewer.current().is_some();
        let lost = window.focused(cx).is_none();
        // La visionneuse vient de se fermer : retour à la vignette qu'elle montrait.
        let closed = !viewer_open && self.viewer.has_focus(window, cx);
        if (lost && !viewer_open) || closed {
            match &self.settings {
                Some(settings) => settings.focus.focus(window, cx),
                None => self.grid.focus.focus(window, cx),
            }
        } else if lost {
            // Le bouton qui avait le focus a disparu (diaporama lancé, fenêtre
            // refermée) : sans cela, plus aucune touche ne répondrait.
            self.viewer.focus_root(window, cx);
        }
        self.grid.cursor = self.grid.cursor.min(self.ids.len().saturating_sub(1));
        self.people.cursor = self.people.cursor.min(self.people.list.len().saturating_sub(1));
    }

    /// Tab et Maj+Tab : élément suivant ou précédent, partout dans la fenêtre.
    pub(super) fn on_root_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.close_chooser(cx) {
            return cx.stop_propagation();
        }
        // Échap referme les réglages, où que soit le focus.
        if event.keystroke.key == "escape" && self.settings.is_some() {
            self.toggle_settings(window, cx);
            self.grid.focus.focus(window, cx);
            return cx.stop_propagation();
        }
        if event.keystroke.key == "escape" && self.grid_covered() {
            self.uncover_grid(cx);
            self.grid.focus.focus(window, cx);
            return cx.stop_propagation();
        }
        let modifiers = event.keystroke.modifiers;
        let undo = event.keystroke.key == "z" && modifiers.secondary(cx) && !modifiers.shift;
        if undo && self.settings.is_none() && self.question.is_none() && self.viewer.current().is_none() && !self.in_text_field(window) {
            self.undo_correction(cx);
            return cx.stop_propagation();
        }
        if event.keystroke.key != "tab" {
            return;
        }
        // Une question est posée : Entrée ou Échap y répondent, Tab ne
        // promène pas le focus derrière elle.
        if self.question.is_some() {
            return cx.stop_propagation();
        }
        if event.keystroke.modifiers.shift {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Vrai si les touches vont à un champ de texte de la fenêtre principale.
    fn in_text_field(&self, window: &Window) -> bool {
        [&self.search.input, &self.people.name, &self.albums.name, &self.timeline.name, &self.keepsakes.birth]
            .iter()
            .any(|input| input.is_focused(window))
    }

    /// Amène la vignette `index` sous le curseur et à l'écran.
    pub(super) fn point_at_cell(&mut self, index: usize) {
        self.grid.cursor = index.min(self.ids.len().saturating_sub(1));
        let columns = self.grid.layout.0.max(1);
        self.grid.scroll.scroll_to_item(self.grid.cursor / columns, ScrollStrategy::Nearest);
    }

    pub(super) fn on_grid_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid_covered() || self.chooser.is_some() {
            return;
        }
        let (columns, last) = (self.grid.layout.0.max(1), self.ids.len().saturating_sub(1));
        let cursor = self.grid.cursor;
        let modifiers = event.keystroke.modifiers;
        let target = match event.keystroke.key.as_str() {
            // R : la personne dont on regarde les photos n'est pas sur celle-ci.
            "r" if self.filtered_person().is_some() => {
                if let Some(&id) = self.ids.get(cursor) {
                    self.not_on_photo(id, cx);
                }
                return cx.stop_propagation();
            }
            // Espace coche la photo ; Entrée l'ouvre.
            "space" => {
                self.toggle_pick(cursor);
                cx.notify();
                return cx.stop_propagation();
            }
            "delete" | "backspace" => {
                self.ask_trash(window, cx);
                return cx.stop_propagation();
            }
            "escape" if !self.picks.picked.is_empty() => {
                self.clear_picks(cx);
                return cx.stop_propagation();
            }
            "escape" if self.scope != super::scope::Scope::All => {
                self.set_scope(super::scope::Scope::All, cx);
                return cx.stop_propagation();
            }
            "menu" => {
                self.open_menu_at_cursor(window, cx);
                return cx.stop_propagation();
            }
            "f10" if modifiers.shift => {
                self.open_menu_at_cursor(window, cx);
                return cx.stop_propagation();
            }
            "c" if modifiers.platform || modifiers.control => {
                self.copy_photos(&self.aimed(), cx);
                return cx.stop_propagation();
            }
            "v" if modifiers.platform || modifiers.control => {
                if let Some(&id) = self.ids.get(cursor) {
                    self.paste_beside(id, cx);
                }
                return cx.stop_propagation();
            }
            "a" if modifiers.platform || modifiers.control => {
                self.pick_range(0, last);
                cx.notify();
                return cx.stop_propagation();
            }
            "f" if !modifiers.platform && !modifiers.control => {
                self.toggle_favourite_aimed(cx);
                return cx.stop_propagation();
            }
            "left" => cursor.saturating_sub(1),
            "right" => cursor + 1,
            "up" => cursor.checked_sub(columns).unwrap_or(cursor),
            "down" if cursor + columns <= last => cursor + columns,
            "down" => cursor,
            "pageup" => cursor.saturating_sub(columns * PAGE_ROWS),
            "pagedown" => cursor + columns * PAGE_ROWS,
            "home" => 0,
            "end" => last,
            "enter" => {
                if let Some(&id) = self.ids.get(cursor) {
                    self.open_viewer(id, window, cx);
                }
                return cx.stop_propagation();
            }
            _ => return,
        };
        // Maj + flèche : la plage cochée s'étend jusqu'à la nouvelle position.
        let anchor = self.picks.anchor.unwrap_or(cursor);
        self.point_at_cell(target);
        if modifiers.shift {
            self.pick_range(anchor, self.grid.cursor);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn on_people_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.chooser.is_some() {
            return;
        }
        let last = self.people.list.len().saturating_sub(1);
        let cursor = self.people.cursor;
        let target = match event.keystroke.key.as_str() {
            "left" => cursor.saturating_sub(1),
            "right" => cursor + 1,
            "home" => 0,
            "end" => last,
            "enter" | "space" => {
                if let Some(person) = self.people.list.get(cursor) {
                    self.toggle_person(person.id, window, cx);
                }
                return cx.stop_propagation();
            }
            // Seule la personne choisie peut être écartée. Retour arrière ne
            // le fait pas : on le tape par habitude en corrigeant un nom.
            "delete" => {
                if let Some(person) = self.people.list.get(cursor).filter(|person| self.people.selected == Some(person.id) || self.people.trash_view) {
                    self.trash_person(person.id, cx);
                }
                return cx.stop_propagation();
            }
            "menu" => {
                self.open_person_menu_at_cursor(window, cx);
                return cx.stop_propagation();
            }
            "f10" if event.keystroke.modifiers.shift => {
                self.open_person_menu_at_cursor(window, cx);
                return cx.stop_propagation();
            }
            // Une lettre : elle arrive au champ du nom par la saisie du système.
            _ => return,
        };
        self.people.cursor = target.min(last);
        self.people.scroll.scroll_to_item(self.people.cursor);
        // Une personne est choisie : le choix suit le curseur.
        if self.people.selected.is_some()
            && let Some(person) = self.people.list.get(self.people.cursor)
            && self.people.selected != Some(person.id)
        {
            self.show_person(Some(person.id), cx);
        }
        cx.stop_propagation();
        cx.notify();
    }
}
