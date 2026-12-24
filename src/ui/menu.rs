//! Menu contextuel d'une vignette ou d'un portrait : clic droit, touche Menu ou Maj+F10.

use super::palette::{ACTIVE, CARD, EDGE, ERROR, HOVER, LINE, MUTED};
use super::Gallery;
use super::words::COMMAND_KEY;
use super::clipboard::{self, Pasteable};
use crate::domain::{MediaId, PersonId};
use gpui::{
    Bounds, Context, FocusHandle, KeyDownEvent, Pixels, Point, Window, anchored, deferred, div, point, prelude::*, px,
    rgb,
};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum Command {
    Open,
    OpenWith,
    Reveal,
    Copy,
    CopyPath,
    Paste,
    Favourite,
    Similar,
    NotOnPhoto,
    /// La personne filtrée est en fait celle de ce rang dans `PhotoMenu::others`.
    IsRather(usize),
    TurnLeft,
    TurnRight,
    Reindex,
    Trash,
    ShowPerson,
    RenamePerson,
    DropPerson,
    RestorePerson,
}

pub(super) struct PhotoMenu {
    /// Photos visées : la photo du clic, ou toutes les cochées si elle en fait partie.
    ids: Vec<MediaId>,
    /// Personne visée, quand le menu est celui d'un portrait du bandeau.
    person: Option<PersonId>,
    /// Prénoms proposés à la place de la personne filtrée, les plus ressemblants d'abord.
    others: Vec<String>,
    at: Point<Pixels>,
    commands: Vec<Command>,
    cursor: usize,
    focus: FocusHandle,
}

/// Place à l'écran de la vignette sous le curseur, pour y ouvrir le menu au clavier.
pub(super) type CursorBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

impl Gallery {
    pub(super) fn open_menu(&mut self, index: usize, id: MediaId, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<MediaId> = if self.picks.picked.contains(&id) {
            self.ids.iter().copied().filter(|id| self.picks.picked.contains(id)).collect()
        } else {
            vec![id]
        };
        self.grid.cursor = index;
        let single = ids.len() == 1;
        let mut commands = Vec::new();
        if single {
            commands.extend([Command::Open, Command::OpenWith, Command::Reveal]);
        }
        commands.extend([Command::Copy, Command::CopyPath]);
        if clipboard::pasteable(cx).is_some() {
            commands.push(Command::Paste);
        }
        commands.push(Command::Favourite);
        if single {
            commands.push(Command::Similar);
            if self.filtered_person().is_some() {
                commands.push(Command::NotOnPhoto);
            }
        }
        commands.extend([Command::TurnLeft, Command::TurnRight, Command::Reindex, Command::Trash]);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.menu = Some(PhotoMenu { ids: ids.clone(), person: None, others: Vec::new(), at, commands, cursor: 0, focus });
        self.offer_other_names(ids, cx);
        cx.notify();
    }

    pub(super) fn open_person_menu(&mut self, index: usize, id: PersonId, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.people.cursor = index;
        let commands = if self.people.trash_view {
            vec![Command::RestorePerson]
        } else {
            vec![Command::ShowPerson, Command::RenamePerson, Command::DropPerson]
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.menu = Some(PhotoMenu { ids: Vec::new(), person: Some(id), others: Vec::new(), at, commands, cursor: 0, focus });
        cx.notify();
    }

    /// Ouvre le menu du portrait sous le curseur du bandeau, au milieu de celui-ci.
    pub(super) fn open_person_menu_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.people.cursor;
        let Some(id) = self.people.list.get(index).map(|person| person.id) else { return };
        let at = match self.people.scroll.bounds_for_item(index) {
            Some(bounds) => bounds.center(),
            None => self.people.scroll.bounds().center(),
        };
        self.open_person_menu(index, id, at, window, cx);
    }

    /// Ouvre le menu de la vignette sous le curseur, au milieu de celle-ci.
    pub(super) fn open_menu_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.grid.cursor;
        let Some(&id) = self.ids.get(index) else { return };
        let at = match self.grid.cursor_bounds.get() {
            Some(bounds) => bounds.center(),
            None => point(px(200.0), px(200.0)),
        };
        self.open_menu(index, id, at, window, cx);
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            let back = if menu.person.is_some() { &self.people.focus } else { &self.grid.focus };
            back.focus(window, cx);
            cx.notify();
        }
    }

    fn label(&self, command: Command, menu: &PhotoMenu) -> String {
        let ids = &menu.ids;
        let many = ids.len() > 1;
        let named = || self.people.list.iter().any(|person| Some(person.id) == menu.person && person.name.is_some());
        match command {
            Command::ShowPerson if self.people.selected == menu.person => "Revenir à toutes les photos".into(),
            Command::ShowPerson => "Voir ses photos".into(),
            Command::RenamePerson if named() => "Renommer…".into(),
            Command::RenamePerson => "Donner un prénom…".into(),
            Command::DropPerson => "Ne plus proposer cette personne".into(),
            Command::RestorePerson => "Proposer de nouveau cette personne".into(),
            Command::Open => "Ouvrir".into(),
            Command::OpenWith => "Ouvrir avec l'application par défaut".into(),
            Command::Reveal => "Afficher dans le dossier".into(),
            Command::Copy if many => format!("Copier les {} photos", ids.len()),
            Command::Copy => "Copier".into(),
            Command::CopyPath if many => "Copier les chemins".into(),
            Command::CopyPath => "Copier le chemin".into(),
            Command::Paste => "Coller dans ce dossier".into(),
            Command::Favourite if ids.iter().all(|id| self.favourites.contains(id)) => "Retirer des favoris".into(),
            Command::Favourite => "Ajouter aux favoris".into(),
            Command::Similar => "Photos qui ressemblent".into(),
            Command::NotOnPhoto => {
                let name = self.filtered_person().and_then(|person| person.name.clone());
                format!("Ce n'est pas {}", name.unwrap_or_else(|| "cette personne".into()))
            }
            Command::IsRather(rank) => {
                let other = menu.others.get(rank).map(String::as_str).unwrap_or_default();
                let photos = if many { format!(" ({} photos)", ids.len()) } else { String::new() };
                match self.filtered_person().and_then(|person| person.name.as_deref()) {
                    Some(name) => format!("Ce n'est pas {name}, c'est {other}{photos}"),
                    None => format!("C'est {other}{photos}"),
                }
            }
            Command::TurnLeft if many => format!("Pivoter les {} photos à gauche", ids.len()),
            Command::TurnLeft => "Pivoter à gauche".into(),
            Command::TurnRight if many => format!("Pivoter les {} photos à droite", ids.len()),
            Command::TurnRight => "Pivoter à droite".into(),
            Command::Reindex if many => format!("Réindexer les {} photos", ids.len()),
            Command::Reindex => "Réindexer".into(),
            Command::Trash if many => format!("Mettre les {} photos à la corbeille…", ids.len()),
            Command::Trash => "Mettre à la corbeille…".into(),
        }
    }

    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else { return };
        if let Some(person) = menu.person {
            self.people.focus.focus(window, cx);
            match command {
                Command::ShowPerson => self.toggle_person(person, window, cx),
                Command::RenamePerson => {
                    self.show_person(Some(person), cx);
                    self.people.name.focus(window, cx);
                }
                Command::DropPerson | Command::RestorePerson => self.trash_person(person, cx),
                _ => {}
            }
            return cx.notify();
        }
        self.grid.focus.focus(window, cx);
        let ids = menu.ids;
        let first = ids[0];
        match command {
            Command::Open => self.open_viewer(first, window, cx),
            Command::OpenWith => self.with_paths(&ids, |paths, cx| cx.open_with_system(&paths[0]), cx),
            Command::Reveal => self.with_paths(&ids, |paths, cx| cx.reveal_path(&paths[0]), cx),
            Command::Copy => self.copy_photos(&ids, cx),
            Command::CopyPath => self.with_paths(&ids, |paths, cx| clipboard::put_paths(paths, cx), cx),
            Command::Paste => self.paste_beside(first, cx),
            Command::Favourite => self.toggle_favourite(ids, cx),
            Command::Similar => self.set_scope(super::scope::Scope::Similar(first), cx),
            Command::NotOnPhoto => self.not_on_photo(first, cx),
            Command::IsRather(rank) => {
                if let Some(other) = menu.others.get(rank) {
                    self.is_rather(&ids, other, cx);
                }
            }
            Command::TurnLeft => self.turn(ids, 3, cx),
            Command::TurnRight => self.turn(ids, 1, cx),
            Command::Reindex => self.reindex(ids, cx),
            Command::Trash => self.ask_trash_of(ids, window, cx),
            Command::ShowPerson | Command::RenamePerson | Command::DropPerson | Command::RestorePerson => {}
        }
        cx.notify();
    }

    /// Cherche en arrière-plan les prénoms à proposer à la place de la
    /// personne filtrée, les plus ressemblants d'abord. Ils s'ajoutent au bas
    /// du menu resté ouvert : les autres lignes gardent leur place.
    fn offer_other_names(&mut self, ids: Vec<MediaId>, cx: &mut Context<Self>) {
        const OFFERED: usize = 5;
        let Some(person) = self.filtered_person() else { return };
        let (person, own) = (person.id, person.name.clone());
        let Ok(faces) = self.catalog.person_faces_on(person, &ids[..1]) else { return };
        let Some(&face) = faces.first() else { return };
        let library = self.library.clone();
        Self::background(cx, move || library.likely_names(Some(face)), move |this, names, cx| {
            let Some(menu) = this.menu.as_mut().filter(|menu| menu.person.is_none() && menu.ids == ids) else { return };
            let names = names.unwrap_or_default().into_iter().map(|(name, _)| name);
            menu.others = names.filter(|name| Some(name) != own.as_ref()).take(OFFERED).collect();
            menu.commands.extend((0..menu.others.len()).map(Command::IsRather));
            cx.notify();
        });
    }

    fn turn(&mut self, ids: Vec<MediaId>, quarter_turns: u8, cx: &mut Context<Self>) {
        self.tell(format!("Rotation : {} en cours…", super::words::count(ids.len(), "photo")));
        let library = self.library.clone();
        let done = ids.clone();
        Self::background(cx, move || library.turn(&ids, quarter_turns), move |this, result, cx| {
            match result {
                Ok(written) => {
                    this.thumbs.forget(&done);
                    let turned = super::words::count(done.len(), "photo pivotée");
                    let kept = done.len() - written;
                    this.tell(match (written, kept) {
                        (_, 0) => format!("{turned}. La rotation est écrite dans le fichier, sans toucher aux pixels."),
                        (0, _) => format!("{turned}. Le fichier n'est pas modifié (RAW, format sans orientation ou fichier protégé) : Photodex garde la rotation."),
                        _ => format!("{turned} : {written} dans leur fichier, {kept} gardées par Photodex sans modifier le fichier (RAW, format sans orientation ou fichier protégé)."),
                    });
                }
                Err(err) => this.report("La rotation", &err),
            }
            this.reload(cx);
        });
    }

    /// Refait vignette et analyses, utile quand une vignette reste grise.
    fn reindex(&mut self, ids: Vec<MediaId>, cx: &mut Context<Self>) {
        self.tell(format!("Réindexation : {} en cours…", super::words::count(ids.len(), "photo")));
        let library = self.library.clone();
        let done = ids.clone();
        Self::background(cx, move || library.reindex(&ids), move |this, result, cx| {
            match result {
                Ok(()) => {
                    this.thumbs.forget(&done);
                    this.tell(format!("{}.", super::words::count(done.len(), "photo réindexée")));
                }
                Err(err) => this.report("La réindexation", &err),
            }
            this.reload(cx);
        });
    }

    fn with_paths(&mut self, ids: &[MediaId], act: impl FnOnce(&[std::path::PathBuf], &mut Context<Self>), cx: &mut Context<Self>) {
        match self.library.media_paths(ids) {
            Ok(paths) => act(&paths, cx),
            Err(err) => self.report("La lecture du chemin", &err),
        }
    }

    pub(super) fn copy_photos(&mut self, ids: &[MediaId], cx: &mut Context<Self>) {
        let copied = self.library.media_paths(ids).and_then(|paths| clipboard::put_files(&paths, cx));
        match copied {
            Ok(()) => {
                self.tell(match clipboard::FILES {
                    true => format!(
                        "{} dans le presse-papiers : collez dans l'Explorateur, un message ou une autre application.",
                        super::words::count(ids.len(), "photo copiée")
                    ),
                    false => format!("{} dans le presse-papiers, en texte.", super::words::count(ids.len(), "chemin copié")),
                });
            }
            Err(err) => self.report("La copie", &err),
        }
        cx.notify();
    }

    /// Colle les fichiers ou l'image du presse-papiers dans le dossier de la photo `beside`.
    pub(super) fn paste_beside(&mut self, beside: MediaId, cx: &mut Context<Self>) {
        let Some(pasteable) = clipboard::pasteable(cx) else {
            self.tell("Rien à coller : copiez d'abord des photos ou une image.".into());
            return cx.notify();
        };
        self.tell("Copie en cours…".into());
        cx.notify();
        let library = self.library.clone();
        Self::background(
            cx,
            move || match pasteable {
                Pasteable::Files(sources) => library.paste_files(&sources, beside),
                Pasteable::Image { bytes, extension } => match library.paste_image(&bytes, extension, beside) {
                    Ok(path) => (vec![path], None),
                    Err(err) => (Vec::new(), Some(err)),
                },
            },
            |this, (pasted, failure), cx| {
                this.tell(match (pasted.len(), failure) {
                    (0, None) => "Rien n'a été collé : le presse-papiers ne contient ni photo ni vidéo.".to_string(),
                    (n, None) => format!("{} dans le dossier ; elles apparaissent après l'indexation.", super::words::count(n, "copie faite")),
                    (n, Some(err)) => format!("{}. Échec pour le reste : {}", super::words::count(n, "copie faite"), super::words::said(&err)),
                });
                if !pasted.is_empty() {
                    this.library.refresh();
                }
                cx.notify();
            },
        );
    }

    fn on_menu_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        let last = menu.commands.len() - 1;
        match event.keystroke.key.as_str() {
            "down" => menu.cursor = if menu.cursor == last { 0 } else { menu.cursor + 1 },
            "up" => menu.cursor = menu.cursor.checked_sub(1).unwrap_or(last),
            "home" => menu.cursor = 0,
            "end" => menu.cursor = last,
            "enter" | "space" => {
                let command = menu.commands[menu.cursor];
                self.run(command, window, cx);
            }
            "escape" | "tab" | "menu" => self.close_menu(window, cx),
            "f10" if event.keystroke.modifiers.shift => self.close_menu(window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.as_ref()?;
        let items = menu.commands.iter().enumerate().map(|(position, &command)| {
            let label = self.label(command, menu);
            let key = match command {
                Command::Open | Command::ShowPerson => "Entrée",
                Command::Copy => const_format::concatcp!(COMMAND_KEY, "+C"),
                Command::Paste => const_format::concatcp!(COMMAND_KEY, "+V"),
                Command::Favourite => "F",
                Command::NotOnPhoto => "R",
                Command::Trash => "Suppr",
                _ => "",
            };
            let gap = matches!(
                command,
                Command::Copy | Command::Favourite | Command::TurnLeft | Command::Trash | Command::DropPerson
            )
                && position > 0;
            div()
                .id(("menu-item", position))
                .role(gpui::Role::MenuItem)
                .aria_label(label.clone())
                .aria_selected(position == menu.cursor)
                .when(gap, |item| item.mt_1().border_t_1().border_color(rgb(LINE)).pt_1())
                .child(
                    div()
                        .id(("menu-row", position))
                        .flex()
                        .items_center()
                        .gap_6()
                        .px_3()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(position == menu.cursor, |row| row.bg(rgb(ACTIVE)))
                        .hover(|row| row.bg(rgb(HOVER)))
                        .when(command == Command::Trash, |row| row.text_color(rgb(ERROR)))
                        .child(div().flex_1().child(label))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(key))
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            if let Some(menu) = this.menu.as_mut().filter(|menu| menu.cursor != position) {
                                menu.cursor = position;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.run(command, window, cx);
                        })),
                )
        });
        let card = div()
            .id("photo-menu")
            .track_focus(&menu.focus)
            .on_key_down(cx.listener(Self::on_menu_key))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_menu(window, cx)))
            .role(gpui::Role::Menu)
            .aria_label(if menu.person.is_some() { "Actions sur la personne" } else { "Actions sur la photo" })
            .occlude()
            .min_w(px(260.0))
            .flex()
            .flex_col()
            .p_1()
            .rounded_md()
            .bg(rgb(CARD))
            .border_1()
            .border_color(rgb(EDGE))
            .shadow_lg()
            .children(items);
        Some(deferred(anchored().position(menu.at).snap_to_window_with_margin(px(8.0)).child(card)).priority(1))
    }
}
