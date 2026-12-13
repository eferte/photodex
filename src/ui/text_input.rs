//! Champ de saisie sur une ligne (GPUI n'en fournit pas) : curseur déplaçable
//! aux flèches et à la souris, sélection, mot par mot, copier-coller.

use gpui::{
    App, Bounds, ClipboardItem, FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, ShapedLine, Stateful, TextRun, Window, canvas, div, prelude::*, px, rgb, rgba,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub enum KeyOutcome {
    Edited,
    Submitted,
    Cancelled,
    Ignored,
}

/// Marge entre le bord du champ et le texte.
const PADDING: f32 = 8.0;
/// Taille du texte, en fraction de la taille de base de la fenêtre.
const TEXT_SIZE: f32 = 0.875;
const LINE_HEIGHT: f32 = 20.0;

/// Déplacement du curseur.
#[derive(Clone, Copy)]
enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

/// Sélection : l'ancre, d'où elle part, et le curseur, où l'on écrit. Ce sont
/// des positions en octets, toujours entre deux caractères.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Caret {
    anchor: usize,
    cursor: usize,
}

impl Caret {
    fn at(position: usize) -> Self {
        Self { anchor: position, cursor: position }
    }

    fn range(self) -> std::ops::Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    /// Ramène la sélection dans `text`, entre deux caractères.
    fn within(self, text: &str) -> Self {
        let snap = |mut position: usize| {
            position = position.min(text.len());
            while !text.is_char_boundary(position) {
                position -= 1;
            }
            position
        };
        Self { anchor: snap(self.anchor), cursor: snap(self.cursor) }
    }
}

/// Position atteinte depuis `from` par le déplacement `motion`.
fn moved(text: &str, from: usize, motion: Motion) -> usize {
    let (before, after) = text.split_at(from);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    match motion {
        Motion::Left => before.char_indices().next_back().map_or(0, |(i, _)| i),
        Motion::Right => after.chars().next().map_or(text.len(), |c| from + c.len_utf8()),
        Motion::Start => 0,
        Motion::End => text.len(),
        // Début du mot précédent : on passe les séparateurs, puis le mot.
        Motion::WordLeft => {
            let trimmed = before.trim_end_matches(|c| !word(c));
            trimmed.char_indices().rev().take_while(|(_, c)| word(*c)).last().map_or(trimmed.len(), |(i, _)| i)
        }
        // Fin du mot suivant : on passe les séparateurs, puis le mot.
        Motion::WordRight => {
            let skipped = after.len() - after.trim_start_matches(|c| !word(c)).len();
            let rest = &after[skipped..];
            from + skipped + rest.find(|c| !word(c)).unwrap_or(rest.len())
        }
    }
}

/// Mot qui entoure la position `at`, pour le double-clic.
fn word_around(text: &str, at: usize) -> Caret {
    let end = moved(text, at, Motion::WordRight);
    Caret { anchor: moved(text, end, Motion::WordLeft), cursor: end }
}

/// Remplace la sélection par `inserted` ; le curseur se place après.
fn replace(text: &mut String, caret: &mut Caret, inserted: &str) {
    let range = caret.range();
    let start = range.start;
    text.replace_range(range, inserted);
    *caret = Caret::at(start + inserted.len());
}

/// Efface la sélection ou, s'il n'y en a pas, jusqu'où mène `motion`.
fn erase(text: &mut String, caret: &mut Caret, motion: Motion) {
    if caret.range().is_empty() {
        caret.anchor = moved(text, caret.cursor, motion);
    }
    replace(text, caret, "");
}

pub struct TextInput {
    pub text: String,
    focus: FocusHandle,
    /// Partagés avec les gestes de souris, qui n'ont pas accès au champ.
    caret: Rc<Cell<Caret>>,
    /// Texte tel que le champ l'a laissé : s'il a changé depuis, c'est
    /// l'application qui l'a remplacé, et le curseur va à la fin.
    known: RefCell<String>,
    /// Place du champ à l'écran, relevée à chaque affichage.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Défilement horizontal, quand le texte dépasse du champ.
    scroll: Rc<Cell<f32>>,
    dragging: Rc<Cell<bool>>,
    /// États précédents, pour annuler, et états annulés, pour rétablir.
    earlier: History,
    later: History,
}

type History = Vec<(String, Caret)>;
/// Nombre d'états gardés pour l'annulation.
const HISTORY: usize = 200;

impl TextInput {
    pub fn new(cx: &mut App) -> Self {
        Self {
            text: String::new(),
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            caret: Rc::default(),
            known: RefCell::default(),
            bounds: Rc::default(),
            scroll: Rc::default(),
            dragging: Rc::default(),
            earlier: Vec::new(),
            later: Vec::new(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// La sélection, remise d'aplomb si l'application a changé le texte.
    fn caret(&self) -> Caret {
        if *self.known.borrow() != self.text {
            self.known.replace(self.text.clone());
            self.caret.set(Caret::at(self.text.len()));
        }
        self.caret.get().within(&self.text)
    }

    fn settle(&self, caret: Caret) {
        self.known.replace(self.text.clone());
        self.caret.set(caret);
    }

    pub fn on_key(&mut self, event: &KeyDownEvent, cx: &mut App) -> KeyOutcome {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let mac = cfg!(target_os = "macos");
        // Sur Mac, Option va de mot en mot et Cmd en bout de ligne ; ailleurs, Ctrl va de mot en mot.
        let by_word = if mac { modifiers.alt } else { modifiers.control };
        let to_edge = mac && modifiers.platform;
        let shortcut = if mac { modifiers.platform } else { modifiers.control };
        let mut caret = self.caret();
        // Annuler (Cmd+Z), rétablir (Cmd+Maj+Z, ou Ctrl+Y hors Mac).
        let redo = shortcut && (keystroke.key == "z" && modifiers.shift || keystroke.key == "y" && !mac);
        if redo || shortcut && keystroke.key == "z" {
            let (from, to) = if redo { (&mut self.later, &mut self.earlier) } else { (&mut self.earlier, &mut self.later) };
            if let Some((text, restored)) = from.pop() {
                to.push((std::mem::replace(&mut self.text, text), caret));
                self.settle(restored);
            }
            return KeyOutcome::Edited;
        }
        let before = self.text.clone();
        let motion = |back: bool| match (to_edge, by_word, back) {
            (true, _, true) => Motion::Start,
            (true, _, false) => Motion::End,
            (_, true, true) => Motion::WordLeft,
            (_, true, false) => Motion::WordRight,
            (_, _, true) => Motion::Left,
            (_, _, false) => Motion::Right,
        };
        let travel = |caret: &mut Caret, motion: Motion| {
            // Sans Maj, une flèche replie d'abord la sélection sur son bord.
            let selection = caret.range();
            caret.cursor = match (modifiers.shift || selection.is_empty(), motion) {
                (false, Motion::Left) => selection.start,
                (false, Motion::Right) => selection.end,
                _ => moved(&self.text, caret.cursor, motion),
            };
            if !modifiers.shift {
                caret.anchor = caret.cursor;
            }
        };
        let outcome = match keystroke.key.as_str() {
            "enter" => return KeyOutcome::Submitted,
            "escape" => return KeyOutcome::Cancelled,
            "tab" => return KeyOutcome::Ignored,
            "left" => {
                travel(&mut caret, motion(true));
                KeyOutcome::Edited
            }
            "right" => {
                travel(&mut caret, motion(false));
                KeyOutcome::Edited
            }
            "home" | "up" => {
                travel(&mut caret, Motion::Start);
                KeyOutcome::Edited
            }
            "end" | "down" => {
                travel(&mut caret, Motion::End);
                KeyOutcome::Edited
            }
            "backspace" => {
                erase(&mut self.text, &mut caret, motion(true));
                KeyOutcome::Edited
            }
            "delete" => {
                erase(&mut self.text, &mut caret, motion(false));
                KeyOutcome::Edited
            }
            "a" if shortcut => {
                caret = Caret { anchor: 0, cursor: self.text.len() };
                KeyOutcome::Edited
            }
            "c" | "x" if shortcut => {
                if !caret.range().is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text[caret.range()].to_string()));
                    if keystroke.key == "x" {
                        replace(&mut self.text, &mut caret, "");
                    }
                }
                KeyOutcome::Edited
            }
            "v" if shortcut => {
                if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    // Le champ tient sur une ligne.
                    let pasted = pasted.replace(['\n', '\r', '\t'], " ");
                    replace(&mut self.text, &mut caret, &pasted);
                }
                KeyOutcome::Edited
            }
            _ => match &keystroke.key_char {
                Some(typed) if !modifiers.platform && !modifiers.control => {
                    replace(&mut self.text, &mut caret, typed);
                    KeyOutcome::Edited
                }
                _ => return KeyOutcome::Ignored,
            },
        };
        if self.text != before {
            self.earlier.push((before, self.caret.get()));
            if self.earlier.len() > HISTORY {
                self.earlier.remove(0);
            }
            self.later.clear();
        }
        self.settle(caret);
        outcome
    }

    /// Le champ, à compléter par l'appelant avec `.on_key_down(...)`.
    pub fn render(&self, id: &'static str, placeholder: &'static str, window: &Window) -> Stateful<gpui::Div> {
        let focused = self.focus.is_focused(window);
        let caret = self.caret();
        self.settle(caret);
        let size = window.rem_size() * TEXT_SIZE;
        let font = window.text_style().font();
        let shape = move |text: &str, window: &Window| -> ShapedLine {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window.text_system().shape_line(text.to_string().into(), size, &[run], None)
        };
        let line = shape(&self.text, window);
        let x = |index: usize| f32::from(line.x_for_index(index));

        // Le texte défile pour que le curseur reste visible.
        let visible = f32::from(self.bounds.get().size.width) - 2.0 * PADDING - 2.0;
        let mut scroll = self.scroll.get();
        if visible > 0.0 {
            scroll = scroll.min(x(caret.cursor)).max(x(caret.cursor) - visible);
            scroll = scroll.min((x(self.text.len()) - visible).max(0.0)).max(0.0);
            self.scroll.set(scroll);
        }

        let selection = caret.range();
        let content = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(PADDING - scroll))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .children((focused && !selection.is_empty()).then(|| {
                div()
                    .absolute()
                    .top(px(3.0))
                    .bottom(px(3.0))
                    .left(px(x(selection.start)))
                    .w(px(x(selection.end) - x(selection.start)))
                    .bg(rgba(0x4a8fe080))
            }))
            .child(if self.text.is_empty() {
                div().text_color(rgb(0x707070)).child(placeholder)
            } else {
                div().child(self.text.clone())
            })
            .children(focused.then(|| {
                div().absolute().top(px(4.0)).bottom(px(4.0)).left(px(x(caret.cursor))).w(px(1.5)).bg(rgb(0xe0e0e0))
            }));

        // Position dans le texte du point d'abscisse `at` de la fenêtre.
        let (bounds, scrolled, text) = (self.bounds.clone(), self.scroll.clone(), self.text.clone());
        let index_at = Rc::new(move |at: Pixels, window: &Window| {
            let inside = f32::from(at - bounds.get().origin.x) - PADDING + scrolled.get();
            shape(&text, window).closest_index_for_x(px(inside))
        });
        let (press, drag) = (index_at.clone(), index_at);
        let (pressed, dragged, released) = (self.caret.clone(), self.caret.clone(), self.dragging.clone());
        let (start_drag, in_drag, text) = (self.dragging.clone(), self.dragging.clone(), self.text.clone());
        let measured = self.bounds.clone();
        div()
            .id(id)
            .track_focus(&self.focus)
            .role(gpui::Role::TextInput)
            .aria_label(placeholder)
            .aria_value(self.text.clone())
            .relative()
            .overflow_hidden()
            .min_w(px(260.0))
            .h(px(LINE_HEIGHT + 10.0))
            .text_size(size)
            .line_height(px(LINE_HEIGHT))
            .rounded_md()
            .bg(rgb(0x101010))
            .border_1()
            .border_color(if focused { rgb(0x4a8fe0) } else { rgb(0x3a3a3a) })
            .cursor_text()
            .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .child(content)
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, _| {
                let index = press(event.position.x, window);
                let caret = match (event.click_count, event.modifiers.shift) {
                    (2, _) => word_around(&text, index),
                    (count, _) if count > 2 => Caret { anchor: 0, cursor: text.len() },
                    (_, true) => Caret { anchor: pressed.get().anchor, cursor: index },
                    _ => Caret::at(index),
                };
                pressed.set(caret);
                start_drag.set(event.click_count == 1);
                window.refresh();
            })
            .on_mouse_move(move |event: &MouseMoveEvent, window, _| {
                if in_drag.get() && event.pressed_button == Some(MouseButton::Left) {
                    let anchor = dragged.get().anchor;
                    dragged.set(Caret { anchor, cursor: drag(event.position.x, window) });
                    window.refresh();
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| released.set(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_moves_by_character_and_by_word() {
        let text = "portrait d'Paulette à la mer";
        assert_eq!(moved(text, 0, Motion::Right), 1);
        assert_eq!(moved(text, 0, Motion::Left), 0);
        assert_eq!(moved(text, text.len(), Motion::WordLeft), text.len() - 3);
        assert_eq!(moved(text, 0, Motion::WordRight), 8);
        assert_eq!(moved(text, 8, Motion::WordRight), 10);
        // « à » tient sur deux octets : on ne s'arrête jamais au milieu.
        let accent = text.find('à').unwrap();
        assert_eq!(moved(text, accent, Motion::Right), accent + 2);
        assert_eq!(moved(text, accent + 2, Motion::Left), accent);
    }

    #[test]
    fn text_is_typed_and_erased_at_the_cursor() {
        let mut text = "portrait d'Paulette".to_string();
        // Sélectionner « portrait d' » et l'effacer ne garde qu'Paulette.
        let mut caret = Caret { anchor: 0, cursor: 11 };
        erase(&mut text, &mut caret, Motion::Left);
        assert_eq!((text.as_str(), caret), ("Paulette", Caret::at(0)));
        replace(&mut text, &mut caret, "chez ");
        assert_eq!((text.as_str(), caret), ("chez Paulette", Caret::at(5)));
        erase(&mut text, &mut caret, Motion::WordLeft);
        assert_eq!(text, "Paulette");
        erase(&mut text, &mut caret, Motion::Right);
        assert_eq!(text, "aulette");
    }

    #[test]
    fn a_double_click_selects_the_word_and_a_stale_cursor_is_brought_back() {
        assert_eq!(word_around("portrait d'Paulette", 13), Caret { anchor: 11, cursor: 19 });
        assert_eq!(Caret { anchor: 40, cursor: 4 }.within("été"), Caret { anchor: 5, cursor: 3 });
    }
}
