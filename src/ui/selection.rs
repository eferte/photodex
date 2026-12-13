//! Sélection de photos dans la grille, et mise à la corbeille du système.

use super::Gallery;
use super::icons::{FOCUS, icon, icon_button};
use super::settings::action;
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
        let anchor = self.pick_anchor.unwrap_or(self.grid_cursor);
        self.grid_cursor = index;
        if modifiers.shift {
            self.pick_range(anchor, index);
        } else if modifiers.platform || modifiers.control || !self.picked.is_empty() {
            self.toggle_pick(index);
        } else {
            return self.open_viewer(id, window, cx);
        }
        self.grid_focus.focus(window, cx);
        cx.notify();
    }

    /// Bandeau qui apparaît au survol d'une vignette : cocher, voir en
    /// grand, favori, corbeille. Le clavier a ses propres touches (Espace,
    /// Entrée, F, Suppr) : ces boutons ne sont pas des arrêts de tabulation.
    pub(super) fn cell_band(&self, index: usize, id: MediaId, group: gpui::SharedString, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |name: &'static str, icon_name: &'static str, active: bool| {
            div()
                .id((name, id as usize))
                .size(px(28.0))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(active, |button| button.bg(rgb(super::icons::ACTIVE)))
                .hover(|style| style.bg(rgb(0x4a4a4a)))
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
                    .bg(gpui::rgba(0x000000d0))
                    .child(button("cell-pick", "check", self.picked.contains(&id)).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.grid_cursor = index;
                            this.toggle_pick(index);
                            this.grid_focus.focus(window, cx);
                            cx.notify();
                        },
                    )))
                    .child(button("cell-open", "maximize", false).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.grid_cursor = index;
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
        if !self.picked.remove(&id) {
            self.picked.insert(id);
        }
        self.pick_anchor = Some(index);
    }

    /// Coche toutes les vignettes de `from` à `to`, bornes comprises.
    pub(super) fn pick_range(&mut self, from: usize, to: usize) {
        let (first, last) = (from.min(to), from.max(to).min(self.ids.len().saturating_sub(1)));
        self.picked.extend(self.ids.iter().skip(first).take(last + 1 - first));
        self.pick_anchor = Some(from);
    }

    pub(super) fn clear_picks(&mut self, cx: &mut Context<Self>) {
        self.picked.clear();
        self.pick_anchor = None;
        cx.notify();
    }

    /// Demande confirmation avant de mettre à la corbeille les photos cochées
    /// ou, s'il n'y en a pas, celle sous le curseur.
    pub(super) fn ask_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<MediaId> = match self.picked.is_empty() {
            true => self.ids.get(self.grid_cursor).copied().into_iter().collect(),
            false => self.ids.iter().copied().filter(|id| self.picked.contains(id)).collect(),
        };
        self.ask_trash_of(ids, window, cx);
    }

    pub(super) fn ask_trash_of(&mut self, ids: Vec<MediaId>, window: &mut Window, cx: &mut Context<Self>) {
        if !ids.is_empty() {
            // Le focus quitte le bouton cliqué : Entrée doit confirmer, pas le rejouer.
            match self.viewer.current() {
                Some(_) => self.viewer.focus_root(window, cx),
                None => self.grid_focus.focus(window, cx),
            }
            self.confirm_trash = Some(ids);
            self.notice = None;
            cx.notify();
        }
    }

    /// Touche reçue pendant la demande de confirmation. Vrai si elle est traitée.
    pub(super) fn confirm_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.confirm_trash.is_none() {
            return false;
        }
        match key {
            "enter" => self.trash_confirmed(cx),
            "escape" => {
                self.confirm_trash = None;
                cx.notify();
            }
            _ => {}
        }
        cx.stop_propagation();
        true
    }

    /// Met à la corbeille du système les photos de la demande en cours.
    fn trash_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(ids) = self.confirm_trash.take() else { return };
        self.notice = Some(format!("Mise à la corbeille de {}…", photos(ids.len())));
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let (gone, failure) = cx.background_spawn(async move { library.trash_media(&ids) }).await;
            this.update(cx, |this, cx| {
                // La visionneuse passe à la photo suivante si la sienne est partie.
                if let Some(current) = this.viewer.current().filter(|current| gone.contains(current)) {
                    let position = this.ids.iter().position(|&id| id == current).unwrap_or(0);
                    let next = this.ids.iter().skip(position).chain(this.ids[..position].iter().rev());
                    let next = next.copied().find(|id| !gone.contains(id));
                    this.show(next, cx);
                }
                this.picked.retain(|id| !gone.contains(id));
                this.pick_anchor = None;
                this.notice = match failure {
                    Some(err) => Some(format!("{} à la corbeille. Échec pour le reste : {err:#}", photos(gone.len()))),
                    None => Some(format!("{} à la corbeille du Mac, d'où vous pouvez encore les récupérer.", photos(gone.len()))),
                };
                this.reload(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        if self.picked.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_md()
                .bg(rgb(0x262626))
                .child(format!("{} cochée{}", self.picked.len(), if self.picked.len() > 1 { "s" } else { "" }))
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
    pub(super) fn render_notice(&self) -> Option<impl IntoElement + use<>> {
        let notice = self.notice.clone()?;
        Some(div().px_2().pb_2().text_xs().text_color(rgb(0x909090)).child(notice))
    }

    /// Demande de confirmation, par-dessus tout le reste.
    pub(super) fn render_confirm(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let count = self.confirm_trash.as_ref()?.len();
        let card = div()
            .id("confirm-trash")
            .occlude()
            .w(px(420.0))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .bg(rgb(0x262626))
            .border_1()
            .border_color(rgb(0x4a4a4a))
            .child(div().text_base().child(format!("Mettre {} à la corbeille ?", photos(count))))
            .child(div().text_color(rgb(0x909090)).child(
                "Les fichiers quittent leur dossier pour la corbeille du Mac. Ils restent récupérables \
                 tant que la corbeille n'est pas vidée.",
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(action("trash-cancel", "Annuler (Échap)").on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_trash = None;
                        cx.notify();
                    })))
                    .child(
                        action("trash-confirm", "Mettre à la corbeille (Entrée)")
                            .bg(rgb(0x8f2f2f))
                            .on_click(cx.listener(|this, _, _, cx| this.trash_confirmed(cx))),
                    ),
            );
        Some(
            div()
                .id("confirm-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x000000a0))
                .child(card),
        )
    }
}

/// « 1 photo », « 3 photos ».
fn photos(count: usize) -> String {
    format!("{count} photo{}", if count > 1 { "s" } else { "" })
}
