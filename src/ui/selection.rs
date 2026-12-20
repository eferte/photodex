//! Sélection de photos dans la grille, et mise à la corbeille du système.

use super::Gallery;
use super::icons::{FOCUS, icon, icon_button};
use super::settings::action;
use crate::domain::MediaId;
use gpui::{Context, Modifiers, Window, div, prelude::*, px, rgb, rgba};

/// Question posée avant un geste qui ferait perdre quelque chose.
#[derive(Clone, Copy)]
pub(super) enum Confirm {
    /// Quitter la photo retouchée pour une autre (`None` : fermer la visionneuse).
    LeaveEdits(Option<MediaId>),
    DeleteAlbum(crate::domain::AlbumId),
}

impl Gallery {
    /// Pose la question `confirm` ; Entrée l'accepte, Échap l'annule.
    pub(super) fn ask(&mut self, confirm: Confirm, window: &mut Window, cx: &mut Context<Self>) {
        // Le focus quitte le bouton cliqué : Entrée doit répondre, pas le rejouer.
        match self.viewer.current() {
            Some(_) => self.viewer.focus_root(window, cx),
            None => self.grid.focus.focus(window, cx),
        }
        self.confirm = Some(confirm);
        cx.notify();
    }

    fn answered(&mut self, cx: &mut Context<Self>) {
        match self.confirm.take() {
            Some(Confirm::LeaveEdits(next)) => self.show(next, cx),
            Some(Confirm::DeleteAlbum(album)) => self.delete_album(album, cx),
            None => {}
        }
        cx.notify();
    }

    /// La carte de la question en cours, autre que la corbeille.
    fn render_question(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let (title, detail, yes) = match self.confirm? {
            Confirm::LeaveEdits(_) => (
                "Abandonner les retouches de cette photo ?".to_string(),
                "Elles ne sont pas enregistrées. « Enregistrer une copie » les garde dans un nouveau fichier, à côté de l'original.",
                "Abandonner (Entrée)",
            ),
            Confirm::DeleteAlbum(album) => (
                match self.albums.list.iter().find(|other| other.id == album) {
                    Some(album) => format!("Supprimer l'album « {} » ?", album.name),
                    None => "Supprimer cet album ?".to_string(),
                },
                "Le classement de ses photos est perdu. Les photos, elles, restent dans la bibliothèque.",
                "Supprimer l'album (Entrée)",
            ),
        };
        let cancel = action("question-cancel", "Annuler (Échap)").on_click(cx.listener(|this, _, _, cx| {
            this.confirm = None;
            cx.notify();
        }));
        let keep = matches!(self.confirm, Some(Confirm::LeaveEdits(_))).then(|| {
            action("question-keep", "Enregistrer une copie (S)").on_click(cx.listener(|this, _, _, cx| {
                this.confirm = None;
                this.save_copy(cx);
            }))
        });
        let accept = action("question-yes", yes).bg(rgb(0x8f2f2f)).on_click(cx.listener(|this, _, _, cx| this.answered(cx)));
        Some(
            div()
                .id("question")
                .occlude()
                .w(px(460.0))
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded_lg()
                .bg(rgb(0x262626))
                .border_1()
                .border_color(rgb(0x4a4a4a))
                .child(div().text_base().child(title))
                .child(div().text_color(rgb(0x909090)).child(detail))
                .child(div().flex().flex_wrap().justify_end().gap_2().child(cancel).children(keep).child(accept)),
        )
    }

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
            // Le focus quitte le bouton cliqué : Entrée doit confirmer, pas le rejouer.
            match self.viewer.current() {
                Some(_) => self.viewer.focus_root(window, cx),
                None => self.grid.focus.focus(window, cx),
            }
            self.picks.confirm_trash = Some(ids);
            self.notice = None;
            cx.notify();
        }
    }

    /// Touche reçue pendant la demande de confirmation. Vrai si elle est traitée.
    pub(super) fn confirm_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.confirm.is_some() {
            match key {
                "enter" => self.answered(cx),
                "s" if matches!(self.confirm, Some(Confirm::LeaveEdits(_))) => {
                    self.confirm = None;
                    self.save_copy(cx);
                }
                "escape" => {
                    self.confirm = None;
                    cx.notify();
                }
                _ => {}
            }
            cx.stop_propagation();
            return true;
        }
        if self.picks.confirm_trash.is_none() {
            return false;
        }
        match key {
            "enter" => self.trash_confirmed(cx),
            "escape" => {
                self.picks.confirm_trash = None;
                cx.notify();
            }
            _ => {}
        }
        cx.stop_propagation();
        true
    }

    /// Met à la corbeille du système les photos de la demande en cours.
    fn trash_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(ids) = self.picks.confirm_trash.take() else { return };
        self.notice = Some(format!("Mise à la corbeille de {}…", photos(ids.len())));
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
            this.notice = match failure {
                Some(err) => Some(format!("{} à la corbeille. Échec pour le reste : {err:#}", photos(gone.len()))),
                None => Some(format!("{} à la corbeille, d'où vous pouvez encore les récupérer.", photos(gone.len()))),
            };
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
                .bg(rgb(0x262626))
                .child(format!("{} cochée{} · un clic coche les autres", self.picks.picked.len(), if self.picks.picked.len() > 1 { "s" } else { "" }))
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
                .bg(rgb(0x262626))
                .child(div().flex_1().min_w_0().child(notice))
                .child(icon_button("notice-close", "x", "Fermer ce message").on_click(cx.listener(|this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                }))),
        )
    }

    /// Signale à l'écran qu'une action a échoué ; le détail va aussi au journal.
    pub(super) fn report(&mut self, what: &str, err: &anyhow::Error) {
        self.tell(format!("{what} a échoué. {}", super::words::said(err)));
    }

    /// Message à lire, dans la visionneuse aussi quand elle est ouverte.
    pub(super) fn tell(&mut self, text: String) {
        if self.viewer.current().is_some() {
            self.viewer.message = Some(text.clone());
        }
        self.notice = Some(text);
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
                    .bg(rgba(0x000000d0))
                    .child(div().min_w_0().child(message))
                    .child(icon_button("message-close", "x", "Fermer ce message").on_click(cx.listener(|this, _, _, cx| {
                        this.viewer.message = None;
                        cx.notify();
                    }))),
            ),
        )
    }

    /// Demande de confirmation, par-dessus tout le reste.
    pub(super) fn render_confirm(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let backdrop = |card: gpui::Stateful<gpui::Div>| {
            div()
                .id("confirm-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x000000a0))
                .child(card)
        };
        if let Some(question) = self.render_question(cx) {
            return Some(backdrop(question));
        }
        let count = self.picks.confirm_trash.as_ref()?.len();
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
                "Les fichiers quittent leur dossier pour la corbeille de l'ordinateur. Ils restent récupérables \
                 tant que la corbeille n'est pas vidée.",
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(action("trash-cancel", "Annuler (Échap)").on_click(cx.listener(|this, _, _, cx| {
                        this.picks.confirm_trash = None;
                        cx.notify();
                    })))
                    .child(
                        action("trash-confirm", "Mettre à la corbeille (Entrée)")
                            .bg(rgb(0x8f2f2f))
                            .on_click(cx.listener(|this, _, _, cx| this.trash_confirmed(cx))),
                    ),
            );
        Some(backdrop(card))
    }
}

/// « 1 photo », « 3 photos ».
fn photos(count: usize) -> String {
    format!("{count} photo{}", if count > 1 { "s" } else { "" })
}
