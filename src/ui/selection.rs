//! Sélection de photos dans la grille, et mise à la corbeille du système.

use super::palette::{ACTIVE, BAR, CARD, FOCUS, HOVER};
use super::button::{button, Look};
use super::Gallery;
use super::icons::{icon, icon_button};
use super::question::Confirm;
use super::words;
use crate::domain::MediaId;
use gpui::{Context, Modifiers, Window, div, prelude::*, px, rgb, rgba};

impl Gallery {
    /// Clic sur une vignette : Cmd coche ou décoche, Maj coche une plage. Le
    /// clic simple ouvre la photo ; dès qu'une photo est cochée, il coche ou
    /// décoche, pour en choisir plusieurs sans rien ouvrir.
    pub(super) fn click_cell(
        &mut self,
        index: usize,
        id: MediaId,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.picks.anchor.unwrap_or(self.grid.cursor);
        self.grid.cursor = index;
        if modifiers.shift {
            self.pick_range(anchor, index);
        } else if modifiers.platform || modifiers.control || !self.picks.picked.is_empty() {
            self.toggle_pick(index);
        } else {
            return self.open_viewer(id, window, cx);
        }
        self.grid.focus.focus(window, cx);
        cx.notify();
    }

    /// Bandeau qui apparaît au survol d'une vignette : cocher, voir en
    /// grand, favori, corbeille. Le clavier a ses propres touches (Espace,
    /// Entrée, F, Suppr) : ces boutons ne sont pas des arrêts de tabulation.
    pub(super) fn cell_band(&self, index: usize, id: MediaId, group: gpui::SharedString, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |name: &'static str, icon_name: &'static str, active: bool| {
            let label = match name {
                "cell-pick" => "Cocher ou décocher (Espace)",
                "cell-open" => "Voir en grand (Entrée)",
                "cell-favourite" => "Favori (F)",
                _ => "Mettre à la corbeille (Suppr)",
            };
            div()
                .id((name, id as usize))
                .role(gpui::Role::Button)
                .aria_label(label)
                .tooltip(move |_, cx| -> gpui::AnyView { cx.new(|_| super::icons::Tip(label.into())).into() })
                .size(px(28.0))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(active, |button| button.bg(rgb(ACTIVE)))
                .hover(|style| style.bg(rgb(HOVER)))
                .child(icon(icon_name))
        };
        div()
            .absolute()
            .bottom(px(8.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .opacity(0.0)
            .group_hover(group, |style| style.opacity(1.0))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .p_1()
                    .rounded_md()
                    .bg(gpui::rgba(BAR))
                    .child(button("cell-pick", "check", self.picks.picked.contains(&id)).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.grid.cursor = index;
                            this.toggle_pick(index);
                            this.grid.focus.focus(window, cx);
                            cx.notify();
                        },
                    )))
                    .child(button("cell-open", "maximize", false).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.grid.cursor = index;
                        this.open_viewer(id, window, cx);
                    })))
                    .child(button("cell-favourite", "star", self.favourites.contains(&id)).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_favourite(vec![id], cx);
                        },
                    )))
                    .child(div().w(px(10.0)))
                    .child(button("cell-trash", "trash-2", false).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ask_trash_of(vec![id], window, cx);
                    }))),
            )
    }

    /// Coche ou décoche la vignette `index`.
    pub(super) fn toggle_pick(&mut self, index: usize) {
        let Some(&id) = self.ids.get(index) else { return };
        if !self.picks.picked.remove(&id) {
            self.picks.picked.insert(id);
        }
        self.picks.anchor = Some(index);
    }

    /// Coche toutes les vignettes de `from` à `to`, bornes comprises.
    pub(super) fn pick_range(&mut self, from: usize, to: usize) {
        let (first, last) = (from.min(to), from.max(to).min(self.ids.len().saturating_sub(1)));
        self.picks.picked.extend(self.ids.iter().skip(first).take(last + 1 - first));
        self.picks.anchor = Some(from);
    }

    pub(super) fn clear_picks(&mut self, cx: &mut Context<Self>) {
        self.picks.picked.clear();
        self.picks.anchor = None;
        cx.notify();
    }

    /// Demande confirmation avant de mettre à la corbeille les photos cochées
    /// ou, s'il n'y en a pas, celle sous le curseur.
    pub(super) fn ask_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<MediaId> = match self.picks.picked.is_empty() {
            true => self.ids.get(self.grid.cursor).copied().into_iter().collect(),
            false => self.ids.iter().copied().filter(|id| self.picks.picked.contains(id)).collect(),
        };
        self.ask_trash_of(ids, window, cx);
    }

    pub(super) fn ask_trash_of(&mut self, ids: Vec<MediaId>, window: &mut Window, cx: &mut Context<Self>) {
        if !ids.is_empty() {
            self.ask(Confirm::Trash(ids), window, cx);
            self.notice = None;
            cx.notify();
        }
    }

    /// Met à la corbeille du système les photos `ids`.
    pub(super) fn trash(&mut self, ids: Vec<MediaId>, cx: &mut Context<Self>) {
        self.tell(format!("Mise à la corbeille de {}…", words::count(ids.len(), "photo")));
        cx.notify();
        let library = self.library.clone();
        Self::background(cx, move || library.trash_media(&ids), move |this, (gone, failure), cx| {
            // La visionneuse passe à la photo suivante si la sienne est partie.
            if let Some(current) = this.viewer.current().filter(|current| gone.contains(current)) {
                let position = this.ids.iter().position(|&id| id == current).unwrap_or(0);
                let next = this.ids.iter().skip(position).chain(this.ids[..position].iter().rev());
                let next = next.copied().find(|id| !gone.contains(id));
                this.show(next, cx);
            }
            this.picks.picked.retain(|id| !gone.contains(id));
            this.picks.anchor = None;
            this.leave_groups(&gone);
            let gone = words::count(gone.len(), "photo");
            this.tell(match failure {
                Some(err) => format!("{gone} à la corbeille. Échec pour le reste : {}", words::said(&err)),
                None => format!("{gone} à la corbeille, d'où vous pouvez encore les récupérer."),
            });
            this.reload(cx);
            cx.notify();
        });
    }

    /// Pastille « cochée » posée sur une vignette.
    pub(super) fn pick_badge() -> impl IntoElement {
        div()
            .absolute()
            .top(px(8.0))
            .left(px(8.0))
            .size(px(24.0))
            .rounded_full()
            .bg(rgb(FOCUS))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("check").text_color(rgb(0x101010)))
    }

    /// Dans la barre du haut : nombre de photos cochées, corbeille, tout décocher.
    pub(super) fn render_picks(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.picks.picked.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_md()
                .bg(rgb(CARD))
                .child(format!("{} · un clic coche les autres", words::count(self.picks.picked.len(), "cochée")))
                .child(
                    icon_button("trash-picked", "trash-2", "Mettre les photos cochées à la corbeille (Suppr)")
                        .on_click(cx.listener(|this, _, window, cx| this.ask_trash(window, cx))),
                )
                .child(
                    icon_button("clear-picked", "x", "Tout décocher (Échap)")
                        .on_click(cx.listener(|this, _, _, cx| this.clear_picks(cx))),
                ),
        )
    }

    /// Dernier message de la corbeille, sous la barre du haut.
    pub(super) fn render_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let notice = self.notice.clone()?;
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .mx_2()
                .mb_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(CARD))
                .child(div().flex_1().min_w_0().child(notice))
                .children(self.undo_offered.then(|| Self::undo_button("notice-undo", cx)))
                .child(icon_button("notice-close", "x", "Fermer ce message").on_click(cx.listener(|this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                }))),
        )
    }

    /// Signale à l'écran qu'une action a échoué ; le détail va aussi au journal.
    pub(super) fn report(&mut self, what: &str, err: &anyhow::Error) {
        self.tell(format!("{what} a échoué. {}", words::said(err)));
    }

    /// Message à lire, dans la visionneuse aussi quand elle est ouverte.
    pub(super) fn tell(&mut self, text: String) {
        if self.viewer.current().is_some() {
            self.viewer.message = Some(text.clone());
        }
        self.notice = Some(text);
        self.undo_offered = false;
    }

    /// Annonce une correction de visages, avec de quoi l'annuler.
    pub(super) fn tell_corrected(&mut self, text: String) {
        self.tell(text);
        self.undo_offered = true;
    }

    fn undo_button(id: &'static str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = format!("Annuler ({}+Z)", words::COMMAND_KEY);
        button(id, label, Look::Plain).flex_none().on_click(cx.listener(|this, _, _, cx| this.undo_correction(cx)))
    }

    /// Dans la visionneuse : dernier message (échec, copie enregistrée…),
    /// en haut de la photo. Le panneau de retouche l'affiche déjà lui-même.
    pub(super) fn render_viewer_message(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let message = self.viewer.message.clone().filter(|message| !self.viewer.editing() && !message.ends_with('…'))?;
        Some(
            div().id("viewer-message").occlude().absolute().top(px(56.0)).left_0().right_0().flex().justify_center().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .max_w(px(720.0))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(rgba(BAR))
                    .child(div().min_w_0().child(message))
                    .children(self.undo_offered.then(|| Self::undo_button("message-undo", cx)))
                    .child(icon_button("message-close", "x", "Fermer ce message").on_click(cx.listener(|this, _, _, cx| {
                        this.viewer.message = None;
                        cx.notify();
                    }))),
            ),
        )
    }
}
