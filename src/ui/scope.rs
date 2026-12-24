//! Ce que la grille montre : toutes les photos, ou un tri particulier
//! (rafales de photos presque identiques, copies d'un même fichier, photos ratées).

use super::palette::{ACTIVE, BAR, MUTED, TEXT};
use super::button::{button, Look, toggle};
use super::Gallery;
use super::icons::{icon, icon_button};
use super::text_input::{KeyOutcome, typing};
use crate::domain::portraits::Mood;
use crate::domain::{AlbumId, MediaId, PersonId};
use gpui::{Context, KeyDownEvent, Window, div, prelude::*, px, rgb};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Scope {
    #[default]
    All,
    /// Rafales : la meilleure photo de chacune en tête.
    Bursts,
    /// Copies d'un même fichier, celle au chemin le plus court en tête.
    Copies,
    /// Photos floues, noires ou brûlées, les pires d'abord.
    Failed,
    Favourites,
    Album(AlbumId),
    /// Événement, désigné par l'instant de sa première photo.
    Event(i64),
    /// Photos qui ressemblent à celle-ci.
    Similar(MediaId),
    /// Les plus belles photos d'une personne, ou ses grimaces.
    BestOf(PersonId, Mood),
}

/// Place d'une photo dans sa rafale.
#[derive(Clone, Copy)]
pub struct Mark {
    /// La plus nette de sa rafale : celle qu'on propose de garder.
    pub best: bool,
    /// Une rafale sur deux, pour les distinguer à l'œil.
    pub odd: bool,
}

impl Gallery {
    /// Passe la grille sur `scope` ; le redemander revient à toutes les photos.
    pub(super) fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let scope = if self.scope == scope { Scope::All } else { scope };
        self.scope = scope;
        self.uncover_grid(cx);
        self.marks.clear();
        self.groups.clear();
        self.paths.clear();
        self.search.input.text.clear();
        self.clear_picks(cx);
        self.search.run += 1;
        self.search.results = None;
        self.search.searching = scope != Scope::All;
        self.grid.cursor = 0;
        let live = self.live_query(scope);
        if live.is_some() {
            // Comme une recherche, un album vivant porte sur toute la bibliothèque.
            self.people.selected = None;
            self.people.name.text.clear();
            self.people.lookalikes.clear();
        }
        if live.is_none() && !matches!(scope, Scope::Bursts | Scope::Copies | Scope::Failed | Scope::Similar(_) | Scope::BestOf(..)) {
            // Favoris et albums se lisent d'un trait dans le catalogue.
            self.search.searching = false;
            return self.reload(cx);
        }
        cx.notify();
        let (library, search_id) = (self.library.clone(), self.search.run);
        Self::background(cx, move || {
                anyhow::Ok(match scope {
                    Scope::Bursts => (library.bursts()?, Vec::new()),
                    Scope::Copies => {
                        let copies = library.copies()?;
                        let groups = copies.iter().map(|group| group.iter().map(|(id, _)| *id).collect()).collect();
                        (groups, copies.into_iter().flatten().collect())
                    }
                    Scope::Similar(id) => (vec![library.similar(id)?], Vec::new()),
                    Scope::BestOf(person, mood) => (vec![library.best_of(person, mood)?], Vec::new()),
                    Scope::Album(_) => (vec![library.search(&live.unwrap_or_default())?], Vec::new()),
                    _ => (vec![library.failed_shots()?], Vec::new()),
                })
        }, move |this, found, cx| {
            if this.search.run != search_id {
                return;
            }
            this.search.searching = false;
            match found {
                Ok((groups, paths)) => {
                    if matches!(scope, Scope::Bursts | Scope::Copies) {
                        this.marks = marks(&groups);
                        this.groups = groups.clone();
                    }
                    this.paths = paths.iter().map(|(id, path)| (*id, path.display().to_string().into())).collect();
                    this.search.results = Some(groups.concat());
                }
                Err(err) => this.report("La recherche", &err),
            }
            this.reload(cx);
        });
    }

    /// La recherche que montre `scope`, s'il s'agit d'un album vivant.
    pub(super) fn live_query(&self, scope: Scope) -> Option<String> {
        let Scope::Album(album) = scope else { return None };
        self.albums.list.iter().find(|known| known.id == album)?.query.clone()
    }

    /// Fait de la recherche en cours un album vivant, à son nom.
    fn keep_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.input.text.trim().to_string();
        let kept = self.catalog.create_album(&query).and_then(|album| self.catalog.set_album_query(album, &query).map(|()| album));
        match kept {
            Ok(album) => {
                self.albums.list = self.catalog.albums().unwrap_or_default();
                self.tell(format!("Album vivant « {query} » créé : il montrera aussi les photos à venir."));
                self.set_scope(Scope::Album(album), cx);
            }
            Err(err) => self.report("La création de l'album", &err),
        }
    }

    /// Photos du tri en cours, quand il se lit directement dans le catalogue.
    pub(super) fn scoped(&self) -> Option<Vec<MediaId>> {
        match self.scope {
            Scope::Favourites => self.catalog.favourites().ok(),
            Scope::Album(_) if self.live_query(self.scope).is_some() => None,
            Scope::Album(album) => self.catalog.album_media(album).ok(),
            Scope::Event(key) => self.event(key).map(|event| event.ids.iter().rev().copied().collect()),
            _ => None,
        }
    }

    /// Photos visées par une commande : celles cochées, sinon celle sous le curseur.
    pub(super) fn aimed(&self) -> Vec<MediaId> {
        match self.picks.picked.is_empty() {
            true => self.ids.get(self.grid.cursor).copied().into_iter().collect(),
            false => self.picks.picked.iter().copied().collect(),
        }
    }

    /// Met en favori les photos `ids`, ou les en retire si elles le sont toutes.
    pub(super) fn toggle_favourite(&mut self, ids: Vec<MediaId>, cx: &mut Context<Self>) {
        let all = !ids.is_empty() && ids.iter().all(|id| self.favourites.contains(id));
        if let Err(err) = self.catalog.set_favourite(&ids, !all) {
            self.report("L'enregistrement du favori", &err);
        }
        self.reload(cx);
    }

    pub(super) fn toggle_favourite_aimed(&mut self, cx: &mut Context<Self>) {
        self.toggle_favourite(self.aimed(), cx);
    }

    /// Clic sur un album : y range les photos cochées, sinon le montre.
    fn click_album(&mut self, album: AlbumId, cx: &mut Context<Self>) {
        let live = self.live_query(Scope::Album(album)).is_some();
        if live || self.picks.picked.is_empty() || self.scope == Scope::Album(album) {
            return self.set_scope(Scope::Album(album), cx);
        }
        let ids: Vec<MediaId> = self.picks.picked.iter().copied().collect();
        let name = self.albums.list.iter().find(|known| known.id == album).map(|album| album.name.clone()).unwrap_or_default();
        match self.catalog.set_in_album(album, &ids, true) {
            Ok(()) => self.tell(format!("{} dans l'album « {name} ».", super::words::count(ids.len(), "photo rangée"))),
            Err(err) => self.report("Le rangement dans l'album", &err),
        }
        self.clear_picks(cx);
        self.reload(cx);
    }

    fn on_album_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.albums.name.on_key(event, cx) {
            KeyOutcome::Submitted => {
                let ids: Vec<MediaId> = self.picks.picked.iter().copied().collect();
                let created = self.catalog.create_album(&self.albums.name.text);
                match created.and_then(|album| self.catalog.set_in_album(album, &ids, true).map(|()| album)) {
                    Ok(album) => {
                        self.albums.naming = false;
                        self.albums.name.text.clear();
                        self.scope = Scope::All;
                        self.set_scope(Scope::Album(album), cx);
                        self.grid.focus.focus(window, cx);
                    }
                    Err(err) => self.report("La création de l'album", &err),
                }
            }
            KeyOutcome::Cancelled => {
                self.albums.naming = false;
                self.grid.focus.focus(window, cx);
            }
            KeyOutcome::Edited => {}
            KeyOutcome::Ignored => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Retire de l'album affiché les photos cochées.
    fn leave_album(&mut self, album: AlbumId, cx: &mut Context<Self>) {
        let ids: Vec<MediaId> = self.picks.picked.iter().copied().collect();
        if let Err(err) = self.catalog.set_in_album(album, &ids, false) {
            self.report("Le retrait de l'album", &err);
        }
        self.clear_picks(cx);
        self.reload(cx);
    }

    pub(super) fn delete_album(&mut self, album: AlbumId, cx: &mut Context<Self>) {
        match self.catalog.delete_album(album) {
            Ok(()) => self.tell("Album supprimé ; ses photos restent dans la bibliothèque.".to_string()),
            Err(err) => self.report("La suppression de l'album", &err),
        }
        self.set_scope(Scope::All, cx);
    }

    /// Bandeau des albums : un bouton par album, puis de quoi en créer un.
    pub(super) fn render_albums(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.albums.open {
            return None;
        }
        let picked = self.picks.picked.len();
        let albums = self.albums.list.clone().into_iter().enumerate().map(|(i, album)| {
            let id = album.id;
            let label = match album.query {
                Some(_) => format!("{} (vivant)", album.name),
                None => format!("{} ({})", album.name, album.count),
            };
            toggle(("album", i), label, self.scope == Scope::Album(id))
                .on_click(cx.listener(move |this, _, _, cx| this.click_album(id, cx)))
        });
        let shown = match self.scope {
            Scope::Album(album) => Some(album),
            _ => None,
        };
        let live = self.live_query(self.scope).is_some();
        // Une recherche affichée peut devenir un album qui se remplit tout seul.
        let searched = self.scope == Scope::All && self.search.results.is_some() && !self.search.input.text.trim().is_empty();
        let hint = match (self.albums.list.is_empty(), picked) {
            (true, 0) => "Aucun album : cochez des photos, puis créez-en un.",
            (_, 0) => "Cliquez sur un album pour le voir.",
            _ => "Cliquez sur un album pour y ranger les photos cochées.",
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .px_2()
                .pb_2()
                .child(icon("folder").text_color(rgb(MUTED)))
                .children(albums)
                .child(match self.albums.naming {
                    true => self
                        .albums
                        .name
                        .render("album-name", "Nom de l'album", window, typing(cx, |this| Some(&mut this.albums.name)))
                        .on_key_down(cx.listener(Self::on_album_key)),
                    false => button("album-new", "Nouvel album…", Look::Plain).on_click(cx.listener(|this, _, window, cx| {
                        this.albums.naming = true;
                        this.albums.name.focus(window, cx);
                        cx.notify();
                    })),
                })
                .children(searched.then(|| {
                    button("album-live", "Album vivant de cette recherche", Look::Plain)
                        .on_click(cx.listener(|this, _, _, cx| this.keep_search(cx)))
                }))
                .children(shown.filter(|_| picked > 0 && !live).map(|album| {
                    button("album-leave", "Retirer de l'album", Look::Plain)
                        .on_click(cx.listener(move |this, _, _, cx| this.leave_album(album, cx)))
                }))
                .children(shown.map(|album| {
                    button("album-delete", "Supprimer l'album", Look::Plain)
                        .on_click(cx.listener(move |this, _, window, cx| this.ask(super::question::Confirm::DeleteAlbum(album), window, cx)))
                }))
                .child(div().px_2().text_xs().text_color(rgb(MUTED)).child(hint)),
        )
    }

    /// Coche, dans chaque rafale, toutes les photos sauf la meilleure.
    fn pick_spares(&mut self, cx: &mut Context<Self>) {
        let spares = self.ids.iter().filter(|id| self.marks.get(id).is_some_and(|mark| !mark.best));
        self.picks.picked = spares.copied().collect();
        cx.notify();
    }

    /// Boutons de tri, dans la barre du haut.
    pub(super) fn render_scopes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id, name, label, scope: Scope, active: bool| {
            icon_button(id, name, label)
                .when(active, |button| button.bg(rgb(ACTIVE)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope, cx)))
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .children((self.scope != Scope::All).then(|| {
                icon_button("scope-all", "x", "Revenir à toutes les photos (Échap)")
                    .on_click(cx.listener(|this, _, _, cx| this.set_scope(Scope::All, cx)))
            }))
            .child(button("scope-favourites", "star", "Favoris (touche F pour en ajouter)", Scope::Favourites, self.scope == Scope::Favourites))
            .child(
                icon_button("albums", "folder", "Albums")
                    .when(self.albums.open, |button| button.bg(rgb(ACTIVE)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.albums.open = !this.albums.open;
                        cx.notify();
                    })),
            )
            .child(
                icon_button("events", "calendar", "Événements : photos prises dans la foulée")
                    .when(self.timeline.open, |button| button.bg(rgb(ACTIVE)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_events(cx))),
            )
            .child(super::icons::separator())
            .child(button("scope-bursts", "copy", "Rafales : photos presque identiques", Scope::Bursts, self.scope == Scope::Bursts))
            .child(button("scope-copies", "files", "Copies : le même fichier dans plusieurs dossiers", Scope::Copies, self.scope == Scope::Copies))
            .child(button("scope-failed", "circle-alert", "Photos ratées : floues, noires ou brûlées", Scope::Failed, self.scope == Scope::Failed))
    }

    /// Sous la barre du haut : ce que le tri en cours montre, et quoi en faire.
    pub(super) fn render_scope_hint(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.search.searching {
            return None;
        }
        let mut keep = None;
        let hint = match self.scope {
            Scope::Album(_) => format!(
                "Album vivant : les résultats de la recherche « {} », relancée à chaque ouverture.",
                self.live_query(self.scope)?
            ),
            Scope::All | Scope::Event(_) => return None,
            Scope::BestOf(_, mood) => {
                let (hint, chip) = self.best_of_hint(mood, cx);
                keep = chip;
                hint
            }
            Scope::Similar(_) => "Photos qui ressemblent à la première, les plus proches d'abord. Échap pour revenir à toutes les photos.".to_string(),
            Scope::Favourites if self.ids.is_empty() => "Aucun favori : la touche F ajoute la photo sous le curseur, ou les photos cochées.".to_string(),
            Scope::Favourites => return None,
            Scope::Bursts if self.ids.is_empty() => "Aucune rafale : pas de photos presque identiques prises coup sur coup.".to_string(),
            Scope::Bursts => {
                let groups = self.ids.iter().filter(|id| self.marks.get(id).is_some_and(|mark| mark.best)).count();
                format!(
                    "{}, {}. La médaille marque la plus nette de chaque rafale.",
                    super::words::count(groups, "rafale"),
                    format!("{} en trop", super::words::count(self.ids.len().saturating_sub(groups), "photo"))
                )
            }
            Scope::Copies if self.ids.is_empty() => "Aucune copie : chaque fichier n'existe qu'une fois.".to_string(),
            Scope::Copies => {
                let groups = self.ids.iter().filter(|id| self.marks.get(id).is_some_and(|mark| mark.best)).count();
                format!(
                    "{} en plusieurs exemplaires, {} en trop. La médaille marque la copie au chemin le plus court : celle qu'on propose de garder.",
                    super::words::count(groups, "fichier"),
                    super::words::count(self.ids.len().saturating_sub(groups), "copie")
                )
            }
            Scope::Failed if self.ids.is_empty() => "Aucune photo ratée.".to_string(),
            Scope::Failed => format!(
                "{} peut-être, les pires d'abord. Cochez celles à jeter (Espace, ou {}+clic), puis Suppr.",
                super::words::count(self.ids.len(), "photo ratée"),
                super::words::COMMAND_KEY
            ),
        };
        let spares = (matches!(self.scope, Scope::Bursts | Scope::Copies) && !self.ids.is_empty()).then(|| {
            let label = if self.scope == Scope::Copies { "Cocher les copies en trop" } else { "Cocher les photos en trop" };
            button("pick-spares", label, Look::Plain)
                .on_click(cx.listener(|this, _, _, cx| this.pick_spares(cx)))
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .pb_2()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(hint)
                .children(spares)
                .children(keep),
        )
    }

    /// Étoile d'un favori, en bas à gauche de sa vignette.
    pub(super) fn favourite_badge() -> impl IntoElement {
        div().absolute().bottom(px(8.0)).left(px(8.0)).child(icon("star").text_color(rgb(0xffd060)))
    }

    /// Dossier du fichier en haut de sa vignette, chemin complet au survol.
    /// Quand le dossier est trop long, c'est son début qui disparaît.
    pub(super) fn path_badge(id: MediaId, path: gpui::SharedString) -> impl IntoElement {
        let folder = tail(Path::new(path.as_ref()));
        div()
            .id(("cell-path", id as usize))
            .tooltip(move |_, cx| -> gpui::AnyView { cx.new(|_| super::icons::Tip(path.clone())).into() })
            .absolute()
            .top(px(8.0))
            .left(px(36.0))
            .right(px(36.0))
            .rounded_sm()
            .px_1()
            .flex()
            .justify_end()
            .overflow_hidden()
            .bg(gpui::rgba(BAR))
            .text_xs()
            .text_color(rgb(TEXT))
            .child(div().flex_none().whitespace_nowrap().child(folder))
    }

    /// Étoile de la meilleure photo d'une rafale, en haut à droite de sa vignette.
    pub(super) fn best_badge() -> impl IntoElement {
        div()
            .absolute()
            .top(px(8.0))
            .right(px(8.0))
            .size(px(24.0))
            .rounded_full()
            .bg(rgb(0xe0b040))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("award").text_color(rgb(0x101010)))
    }
}

/// Fin du dossier du fichier, assez pour distinguer les copies sans déborder.
fn tail(path: &Path) -> String {
    const SHOWN: usize = 80;
    let full = path.parent().unwrap_or(path).display().to_string();
    match full.chars().count() > SHOWN {
        true => format!("…{}", full.chars().skip(full.chars().count() - SHOWN).collect::<String>()),
        false => full,
    }
}

impl Gallery {
    /// Retire `gone` des rafales affichées : la première photo restante de chacune devient la meilleure.
    pub(super) fn leave_groups(&mut self, gone: &[MediaId]) {
        if self.groups.is_empty() {
            return;
        }
        self.groups = remaining(std::mem::take(&mut self.groups), gone);
        self.marks = marks(&self.groups);
        self.search.results = Some(self.groups.concat());
    }
}

/// `groups` sans les photos `gone` ; une photo restée seule n'est plus un groupe.
fn remaining(groups: Vec<Vec<MediaId>>, gone: &[MediaId]) -> Vec<Vec<MediaId>> {
    let kept = groups.into_iter().map(|group| group.into_iter().filter(|id| !gone.contains(id)).collect::<Vec<_>>());
    kept.filter(|group| group.len() > 1).collect()
}

/// Place de chaque photo dans les rafales `groups`, dont la première est la meilleure.
fn marks(groups: &[Vec<MediaId>]) -> HashMap<MediaId, Mark> {
    let marked = groups.iter().enumerate().flat_map(|(group, ids)| {
        ids.iter().enumerate().map(move |(rank, id)| (*id, Mark { best: rank == 0, odd: group % 2 == 1 }))
    });
    marked.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_of_each_burst_is_the_best_and_bursts_alternate() {
        let marks = marks(&[vec![1, 2], vec![3], vec![4, 5]]);
        assert!(marks[&1].best && !marks[&2].best && marks[&3].best && marks[&4].best);
        assert!(!marks[&1].odd && marks[&3].odd && !marks[&5].odd);
    }

    #[test]
    fn a_trashed_best_hands_its_medal_to_the_next_and_a_lone_photo_leaves() {
        let left = remaining(vec![vec![1, 2, 3], vec![4, 5]], &[1, 4]);
        assert_eq!(left, [vec![2, 3]]);
        assert!(marks(&left)[&2].best);
    }
}
