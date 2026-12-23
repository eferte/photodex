//! Champ de saisie sur une ligne (GPUI n'en fournit pas) : curseur déplaçable
//! aux flèches et à la souris, sélection, mot par mot, copier-coller.
//!
//! Les touches de commande passent par `on_key`. Le texte tapé arrive du
//! système par `Typing`, déjà composé : « ¨ » puis « i » donnent « ï ».

use super::palette::{ACCENT, LINE, TEXT};
use gpui::{
    App, Bounds, ClipboardItem, Context, FocusHandle, Hsla, InputHandler, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ShapedLine, Stateful, TextRun, UTF16Selection, WeakEntity, Window, canvas, div,
    prelude::*, px, rgb, rgba,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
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

/// Position en octets de la position `utf16`, comptée en unités UTF-16 comme le fait le système.
fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut passed = 0;
    text.char_indices()
        .find(|(_, c)| {
            let at = passed;
            passed += c.len_utf16();
            at >= utf16
        })
        .map_or(text.len(), |(index, _)| index)
}

fn utf16_offset(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

fn utf16_range(text: &str, bytes: Range<usize>) -> Range<usize> {
    utf16_offset(text, bytes.start)..utf16_offset(text, bytes.end)
}

/// Écrit `typed` à la place de `range` (en UTF-16), sinon de la composition
/// `pending`, sinon de la sélection. Si `composing`, ce texte attend sa suite :
/// la fonction rend sa place, que la frappe suivante remplacera.
fn type_over(
    text: &mut String,
    caret: &mut Caret,
    pending: Option<Range<usize>>,
    range: Option<Range<usize>>,
    typed: &str,
    composing: bool,
) -> Option<Range<usize>> {
    let range = range
        .map(|range| byte_offset(text, range.start)..byte_offset(text, range.end))
        .or(pending)
        .unwrap_or_else(|| caret.range());
    // Le champ tient sur une ligne.
    let typed = typed.replace(['\n', '\r', '\t'], " ");
    *caret = Caret { anchor: range.start, cursor: range.end };
    replace(text, caret, &typed);
    (composing && !typed.is_empty()).then_some(range.start..caret.cursor)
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
    /// Texte en cours de composition (accent en attente de sa lettre, IME) :
    /// la frappe suivante le remplace.
    composing: Cell<Option<(usize, usize)>>,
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
            composing: Cell::default(),
            earlier: Vec::new(),
            later: Vec::new(),
        }
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// La sélection, remise d'aplomb si l'application a changé le texte.
    fn caret(&self) -> Caret {
        if *self.known.borrow() != self.text {
            self.known.replace(self.text.clone());
            self.caret.set(Caret::at(self.text.len()));
            self.composing.set(None);
        }
        self.caret.get().within(&self.text)
    }

    fn composing(&self) -> Option<Range<usize>> {
        self.caret();
        self.composing.get().map(|(start, end)| start..end)
    }

    fn remember(&mut self, before: String, caret: Caret) {
        if self.text != before {
            self.earlier.push((before, caret));
            if self.earlier.len() > HISTORY {
                self.earlier.remove(0);
            }
            self.later.clear();
        }
    }

    fn write(&mut self, range: Option<Range<usize>>, typed: &str, composing: bool) {
        let was = self.caret();
        let pending = self.composing();
        // L'annulation revient au texte d'avant la composition.
        let mut before = self.text.clone();
        if let Some(pending) = pending.clone() {
            before.replace_range(pending, "");
        }
        let mut caret = was;
        let pending = type_over(&mut self.text, &mut caret, pending, range, typed, composing);
        self.settle(caret);
        self.composing.set(pending.map(|pending| (pending.start, pending.end)));
        if !composing {
            self.remember(before, was);
        }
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
            // Le texte tapé arrive par `Typing`, une fois composé par le système.
            _ => return KeyOutcome::Ignored,
        };
        self.composing.set(None);
        self.remember(before, self.caret.get());
        self.settle(caret);
        outcome
    }

    /// Le champ, à compléter par l'appelant avec `.on_key_down(...)`.
    pub fn render<V: 'static>(
        &self,
        id: &'static str,
        placeholder: &'static str,
        window: &Window,
        typing: Typing<V>,
    ) -> Stateful<gpui::Div> {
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
                div().absolute().top(px(4.0)).bottom(px(4.0)).left(px(x(caret.cursor))).w(px(1.5)).bg(rgb(TEXT))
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
            .border_color(if focused { rgb(ACCENT) } else { rgb(LINE) })
            .cursor_text()
            .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .child(typing.listen(&self.focus))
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

type Field<V> = fn(&mut V) -> Option<&mut TextInput>;
type Hook<V> = fn(&mut V, &mut Window, &mut Context<V>);

/// Branche un champ de la vue `V` sur la saisie du système : frappe, accents
/// composés de deux touches, IME, panneau d'émojis.
pub struct Typing<V> {
    view: WeakEntity<V>,
    field: Field<V>,
    before: Option<Hook<V>>,
}

/// Le texte tapé ira dans le champ que rend `field` ; `None` le refuse.
pub fn typing<V: 'static>(cx: &Context<V>, field: Field<V>) -> Typing<V> {
    Typing { view: cx.weak_entity(), field, before: None }
}

impl<V: 'static> Typing<V> {
    /// `hook` est appelé juste avant chaque écriture dans le champ.
    pub fn before(mut self, hook: Hook<V>) -> Self {
        self.before = Some(hook);
        self
    }

    /// Élément sans dimension : tant que `focus` a le focus, le texte tapé va au champ.
    pub fn listen(self, focus: &FocusHandle) -> impl IntoElement + use<V> {
        let focus = focus.clone();
        canvas(|_, _, _| {}, move |_, _, window, cx| window.handle_input(&focus, self, cx)).absolute().size_0()
    }

    fn read<R>(&self, cx: &mut App, read: impl FnOnce(&TextInput) -> R) -> Option<R> {
        let field = self.field;
        self.view.update(cx, |view, _| field(view).map(|input| read(input))).ok().flatten()
    }

    fn write(&self, range: Option<Range<usize>>, typed: &str, composing: bool, window: &mut Window, cx: &mut App) {
        let (field, before) = (self.field, self.before);
        self.view
            .update(cx, |view, cx| {
                if field(view).is_none() {
                    return;
                }
                if let Some(before) = before {
                    before(view, window, cx);
                }
                if let Some(input) = field(view) {
                    input.write(range, typed, composing);
                }
                cx.notify();
            })
            .ok();
    }
}

impl<V: 'static> InputHandler for Typing<V> {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, cx: &mut App) -> Option<UTF16Selection> {
        self.read(cx, |input| {
            let caret = input.caret();
            UTF16Selection { range: utf16_range(&input.text, caret.range()), reversed: caret.cursor < caret.anchor }
        })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.read(cx, |input| input.composing().map(|range| utf16_range(&input.text, range))).flatten()
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        let (text, bytes) = self.read(cx, |input| {
            let bytes = byte_offset(&input.text, range.start)..byte_offset(&input.text, range.end);
            (input.text[bytes.clone()].to_string(), utf16_range(&input.text, bytes))
        })?;
        *adjusted = Some(bytes);
        Some(text)
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut App) {
        self.write(range, text, false, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.write(range, text, true, window, cx);
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        self.read(cx, |input| input.composing.set(None));
    }

    /// Place du champ, où le système ouvre la fenêtre de l'IME.
    fn bounds_for_range(&mut self, _: Range<usize>, _: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.read(cx, |input| input.bounds.get())
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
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
    fn a_pending_accent_is_replaced_by_the_composed_letter() {
        let (mut text, mut caret) = ("Ma".to_string(), Caret::at(2));
        // Sur Mac, « ¨ » s'affiche en attendant sa lettre ; « ï » prend sa place.
        let pending = type_over(&mut text, &mut caret, None, None, "¨", true);
        assert_eq!((text.as_str(), pending.clone()), ("Ma¨", Some(2..4)));
        let pending = type_over(&mut text, &mut caret, pending, None, "ï", false);
        assert_eq!((text.as_str(), pending.clone(), caret), ("Maï", None, Caret::at(4)));
        // Sous Windows, « ï » arrive d'un coup, à la place de la sélection.
        caret = Caret { anchor: 0, cursor: 2 };
        type_over(&mut text, &mut caret, None, None, "Hélo", false);
        assert_eq!((text.as_str(), caret), ("Héloï", Caret::at(5)));
        // Le système désigne parfois lui-même, en UTF-16, ce qu'il remplace.
        type_over(&mut text, &mut caret, None, Some(4..5), "ïse\n", false);
        assert_eq!(text, "Héloïse ");
    }

    #[test]
    fn the_system_counts_in_utf16_and_the_field_in_bytes() {
        // « ï » : 2 octets, 1 unité UTF-16. « 😀 » : 4 octets, 2 unités.
        let text = "Maïa 😀!";
        assert_eq!(byte_offset(text, 3), 4);
        assert_eq!(byte_offset(text, 7), 10);
        assert_eq!(byte_offset(text, 99), text.len());
        assert_eq!(utf16_range(text, 2..4), 2..3);
        assert_eq!(utf16_range(text, 0..text.len()), 0..8);
    }

    #[test]
    fn a_double_click_selects_the_word_and_a_stale_cursor_is_brought_back() {
        assert_eq!(word_around("portrait d'Paulette", 13), Caret { anchor: 11, cursor: 19 });
        assert_eq!(Caret { anchor: 40, cursor: 4 }.within("été"), Caret { anchor: 5, cursor: 3 });
    }
}
