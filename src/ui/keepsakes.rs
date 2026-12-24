//! Souvenirs d'une personne : ce qu'on tire de ses photos une fois qu'elle
//! est reconnue. Le bandeau apparaît quand une personne est choisie.

use super::palette::{BACKGROUND, CONTROL, MUTED, TEXT};
use super::button::{button, Look, toggle};
use super::Gallery;
use super::scope::Scope;
use super::text_input::{KeyOutcome, TextInput, typing};
use super::thumbs::Source;
use crate::app::{Library, MosaicDraft, MosaicShape, PortraitChoice};
use crate::domain::portraits::Mood;
use crate::domain::calendar::{MONTHS, PHOTO_RATIO};
use crate::domain::{FaceId, MediaId, PersonId, age, format_timestamp};
use gpui::{Context, KeyDownEvent, ObjectFit, PathPromptOptions, Window, div, img, prelude::*, px, rgb};
use std::sync::Arc;

mod mosaic;
use std::path::{Path, PathBuf};

pub(super) struct Keepsakes {
    /// Ce qui se fabrique en ce moment, tel qu'on le dit à l'écran.
    making: Option<&'static str>,
    /// Date de naissance de la personne choisie, 'YYYY-MM-DD'.
    pub(super) born: Option<String>,
    pub(super) birth: TextInput,
    /// Vrai pendant la saisie de la date de naissance.
    dating: bool,
    /// Aperçu d'un souvenir, à vérifier avant de le créer.
    preview: Option<Preview>,
    /// Forme de la mosaïque, gardée d'un aperçu à l'autre.
    shape: MosaicShape,
}

struct Preview {
    person: PersonId,
    keepsake: Keepsake,
    /// Portraits possibles de chaque période ; le premier est celui qu'on
    /// montre. Un mois du calendrier peut rester sans portrait.
    periods: Vec<Vec<PortraitChoice>>,
    /// La mosaïque du portrait et du nombre de vignettes choisis, une fois prête.
    mosaic: Option<mosaic::MosaicView>,
}

impl Keepsakes {
    pub(super) fn new(cx: &mut Context<Gallery>) -> Self {
        Self { making: None, born: None, birth: TextInput::new(cx), dating: false, preview: None, shape: MosaicShape::default() }
    }

    /// L'aperçu ouvert, tant que sa personne reste choisie.
    fn preview_of(&self, selected: Option<PersonId>) -> Option<&Preview> {
        self.preview.as_ref().filter(|preview| Some(preview.person) == selected)
    }
}

/// Hauteur d'une image de l'aperçu d'un souvenir.
const PREVIEW_SIDE: f32 = 150.0;

/// Souvenir à enregistrer dans un dossier.
#[derive(Clone, Copy, PartialEq)]
enum Keepsake {
    Years,
    Calendar(u16),
    Mosaic,
    Send,
}

impl Keepsake {
    fn making(self) -> &'static str {
        match self {
            Keepsake::Years => "Au fil des ans : chaque portrait est redressé sur les yeux…",
            Keepsake::Calendar(_) => "Calendrier : mise en page des douze mois…",
            Keepsake::Mosaic => "Mosaïque : préparation des tuiles…",
            Keepsake::Send => "Copie des photos, réduites et nommées par leur date…",
        }
    }

    /// Portraits à faire valider avant de créer le souvenir, et ce qu'on dit
    /// pendant leur choix ; `None` pour un souvenir sans aperçu.
    fn choices(self) -> Option<(&'static str, fn(&Library, PersonId) -> anyhow::Result<Vec<Vec<PortraitChoice>>>)> {
        match self {
            Keepsake::Years => Some(("Au fil des ans : choix d'un portrait par mois…", Library::years_choices)),
            Keepsake::Calendar(_) => Some(("Calendrier : choix de la photo de chaque mois…", Library::calendar_choices)),
            Keepsake::Mosaic => Some(("Mosaïque : choix du portrait…", Library::mosaic_choices)),
            Keepsake::Send => None,
        }
    }

    /// Fabrique le souvenir dans `folder` ; rend ce qu'il faut en dire, et le fichier à montrer.
    /// `faces` : le portrait validé de chaque période de l'aperçu.
    fn make(
        self,
        library: &Library,
        person: PersonId,
        ids: &[MediaId],
        faces: &[Option<FaceId>],
        mosaic: Option<(Arc<MosaicDraft>, u32)>,
        folder: &Path,
    ) -> anyhow::Result<(String, PathBuf)> {
        let named = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(match self {
            Keepsake::Years => {
                let faces: Vec<FaceId> = faces.iter().flatten().copied().collect();
                let page = library.export_years(person, &faces, folder)?;
                (format!("Page enregistrée : {}. Elle s'ouvre dans un navigateur.", named(&page)), page)
            }
            Keepsake::Calendar(year) => {
                let pdf = library.export_calendar(person, year, faces, folder)?;
                (format!("Calendrier enregistré : {}, une page A4 par mois.", named(&pdf)), pdf)
            }
            Keepsake::Mosaic => {
                let (draft, side) = mosaic.ok_or_else(|| anyhow::anyhow!("la mosaïque se prépare encore"))?;
                let made = library.export_mosaic(&draft, side, folder)?;
                (format!("Mosaïque enregistrée : {}, {} points de côté.", named(&made), draft.cols() * side), made)
            }
            Keepsake::Send => {
                let sent = library.send_photos(person, ids, folder)?;
                let mut said = format!("{} dans {}.", super::words::count(sent.copied, "photo copiée"), folder.display());
                if sent.already > 0 {
                    said.push_str(&format!(" {} : laissées de côté.", super::words::count(sent.already, "photo déjà envoyée")));
                }
                if sent.skipped > 0 {
                    said.push_str(&format!(" {}.", super::words::count(sent.skipped, "fichier illisible")));
                }
                if let Some((left, why)) = &sent.stopped {
                    said.push_str(&format!(" Envoi interrompu, {} : {why}.", super::words::count(*left, "photo restante")));
                }
                (said, folder.to_path_buf())
            }
        })
    }
}

/// L'année qui vient : celle du calendrier à préparer.
fn next_year() -> u16 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
    format_timestamp(now).get(..4).and_then(|year| year.parse::<u16>().ok()).map_or(2027, |year| year + 1)
}

impl Gallery {
    /// Nom de la personne choisie dans le bandeau, si elle en a un.
    fn selected_name(&self) -> Option<String> {
        let selected = self.people.selected?;
        self.people.list.iter().find(|person| person.id == selected)?.name.clone()
    }

    /// Titre de la sélection affichée : « Best-of de Paulette », « Grimaces de Paulette ».
    fn best_of_title(&self, mood: Mood) -> String {
        let name = self.selected_name().unwrap_or_else(|| "cette personne".into());
        match mood {
            Mood::Smiles => format!("Best-of de {name}"),
            Mood::Grimaces => format!("Grimaces de {name}"),
        }
    }

    /// Range la sélection affichée dans un album à son nom, et le montre.
    fn keep_best_of(&mut self, mood: Mood, cx: &mut Context<Self>) {
        let (title, ids) = (self.best_of_title(mood), self.ids.clone());
        let kept = self.catalog.create_album(&title).and_then(|album| self.catalog.set_in_album(album, &ids, true).map(|()| album));
        match kept {
            Ok(album) => {
                self.tell(format!("{} dans l'album « {title} ».", super::words::count(ids.len(), "photo rangée")));
                self.albums.open = true;
                self.show_person(None, cx);
                self.set_scope(Scope::Album(album), cx);
            }
            Err(err) => self.report("La création de l'album", &err),
        }
    }

    /// Ce que montre une sélection de portraits, et de quoi la garder.
    pub(super) fn best_of_hint(&self, mood: Mood, cx: &mut Context<Self>) -> (String, Option<gpui::Stateful<gpui::Div>>) {
        if self.ids.is_empty() {
            let none = match mood {
                Mood::Smiles => "Aucun portrait assez net pour un best-of.",
                Mood::Grimaces => "Aucune grimace nette trouvée.",
            };
            return (none.to_string(), None);
        }
        let hint = format!(
            "{} : {}, la meilleure d'abord. Les portraits flous sont écartés ; une seule photo par moment, et des photos de chaque année.",
            self.best_of_title(mood),
            super::words::count(self.ids.len(), "photo")
        );
        let keep = button("best-of-keep", "En faire un album", Look::Plain)
            .on_click(cx.listener(move |this, _, _, cx| this.keep_best_of(mood, cx)));
        (hint, Some(keep))
    }

    /// Fait choisir un dossier, puis y fabrique `keepsake` pour la personne choisie.
    fn make_keepsake(&mut self, keepsake: Keepsake, cx: &mut Context<Self>) {
        let Some(person) = self.people.selected else { return };
        if self.keepsakes.making.is_some() {
            return;
        }
        // Un envoi porte sur les photos cochées, sinon sur celles qu'on voit.
        let ids = match self.picks.picked.is_empty() {
            true => self.ids.clone(),
            false => self.ids.iter().copied().filter(|id| self.picks.picked.contains(id)).collect(),
        };
        let faces: Vec<Option<FaceId>> =
            self.keepsakes.preview.iter().flat_map(|preview| &preview.periods).map(|period| Some(period.first()?.face)).collect();
        let mosaic = mosaic::chosen(self.keepsakes.preview.as_ref(), self.keepsakes.shape);
        let folders = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(folders))) = folders.await else { return };
            let Some(folder) = folders.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.keepsakes.making = Some(keepsake.making());
                cx.notify();
                let library = this.library.clone();
                Self::background(cx, move || keepsake.make(&library, person, &ids, &faces, mosaic, &folder), move |this, made, cx| {
                    this.keepsakes.making = None;
                    match made {
                        Ok((said, path)) => {
                            if keepsake.choices().is_some() {
                                this.close_preview(cx);
                            }
                            cx.reveal_path(&path);
                            this.tell(said);
                        }
                        Err(err) => this.tell(super::words::said(&err)),
                    }
                    cx.notify();
                });
            })
            .ok();
        })
        .detach();
    }

    /// Choisit les portraits de `keepsake` et les montre, à vérifier avant de le créer.
    fn preview_keepsake(&mut self, keepsake: Keepsake, cx: &mut Context<Self>) {
        let (Some(person), Some((choosing, choices))) = (self.people.selected, keepsake.choices()) else { return };
        if self.keepsakes.making.is_some() {
            return;
        }
        self.keepsakes.making = Some(choosing);
        let library = self.library.clone();
        Self::background(cx, move || choices(&library, person), move |this, periods, cx| {
            this.keepsakes.making = None;
            match periods {
                Ok(_) if this.people.selected != Some(person) => {}
                Ok(_) if this.on_face_screen() => {
                    this.tell("Les portraits du souvenir sont choisis. Fermez les visages, puis redemandez-le pour voir son aperçu.".into());
                }
                Ok(periods) => {
                    this.uncover_grid(cx);
                    this.keepsakes.preview = Some(Preview { person, keepsake, periods, mosaic: None });
                    this.show_mosaic(cx);
                }
                Err(err) => this.tell(super::words::said(&err)),
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn previewing(&self) -> bool {
        self.keepsakes.preview_of(self.people.selected).is_some()
    }

    pub(super) fn close_preview(&mut self, cx: &mut Context<Self>) {
        let mosaic = self.keepsakes.preview.take().and_then(|preview| preview.mosaic);
        for image in mosaic.into_iter().flat_map(mosaic::MosaicView::images) {
            cx.drop_image(image, None);
        }
        cx.notify();
    }

    /// « Changer de photo » : le portrait suivant de la période passe devant,
    /// de préférence un portrait qu'aucune autre période ne montre.
    fn change_preview_photo(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.keepsakes.making.is_some() {
            return;
        }
        let Some(preview) = self.keepsakes.preview.as_mut() else { return };
        let elsewhere: Vec<FaceId> =
            preview.periods.iter().enumerate().filter(|(other, _)| *other != at).filter_map(|(_, period)| Some(period.first()?.face)).collect();
        if let Some(period) = preview.periods.get_mut(at).filter(|period| !period.is_empty()) {
            for _ in 0..period.len() {
                period.rotate_left(1);
                if !elsewhere.contains(&period[0].face) {
                    break;
                }
            }
        }
        self.show_mosaic(cx);
        cx.notify();
    }

    /// « Ce n'est pas cette personne » : le visage quitte la personne, et
    /// le portrait suivant de la période prend sa place.
    fn wrong_person_in_preview(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.keepsakes.making.is_some() {
            return;
        }
        let Some(preview) = self.keepsakes.preview.as_mut() else { return };
        let Some(face) = preview.periods.get(at).and_then(|period| Some(period.first()?.face)) else { return };
        for period in &mut preview.periods {
            period.retain(|choice| choice.face != face);
        }
        // Une page se passe d'une période vide ; un calendrier garde ses douze mois.
        if preview.keepsake == Keepsake::Years {
            preview.periods.retain(|period| !period.is_empty());
        }
        self.correct_faces("Le retrait", move |library| library.detach_face(face), cx);
        self.show_mosaic(cx);
        cx.notify();
    }

    /// Aperçu d'un souvenir, par-dessus la grille.
    pub(super) fn render_preview(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let preview = self.keepsakes.preview_of(self.people.selected)?;
        let keepsake = preview.keepsake;
        let calendar = matches!(keepsake, Keepsake::Calendar(_));
        let shown: Vec<(Option<PortraitChoice>, usize)> = preview.periods.iter().map(|period| (period.first().cloned(), period.len())).collect();
        let count = shown.iter().filter(|(choice, _)| choice.is_some()).count();
        // Le calendrier montre la photo entière, la page le visage seul.
        let (source, width) = if calendar { (Source::Media, PREVIEW_SIDE * PHOTO_RATIO) } else { (Source::Face, PREVIEW_SIDE) };
        let image = |choice: &PortraitChoice| if calendar { choice.media } else { choice.face };
        let wanted: Vec<i64> = shown.iter().filter_map(|(choice, _)| choice.as_ref().map(image)).collect();
        self.request_images(source, &wanted, cx);
        let wrong_label = format!("Ce n'est pas {}", self.selected_name().unwrap_or_else(|| "cette personne".into()));
        let cache = if calendar { &self.thumbs } else { &self.people.portraits };
        let cards: Vec<_> = shown
            .into_iter()
            .enumerate()
            .map(|(at, (choice, choices))| {
                let picture = div().id(("preview-picture", at)).w(px(width)).h(px(PREVIEW_SIDE)).rounded_md().overflow_hidden();
                let picture = match choice.as_ref().and_then(|choice| cache.get(image(choice))) {
                    Some(loaded) => picture.child(img(loaded.clone()).size_full().object_fit(ObjectFit::Cover)),
                    None => picture.bg(rgb(CONTROL)),
                };
                let caption = choice.as_ref().map_or_else(|| "Aucune photo".to_string(), |choice| choice.caption.clone());
                let wrong = choice.is_some().then(|| {
                    button(("preview-wrong", at), wrong_label.clone(), Look::Plain)
                        .on_click(cx.listener(move |this, _, _, cx| this.wrong_person_in_preview(at, cx)))
                });
                let change = (choices > 1).then(|| {
                    button(("preview-change", at), "Changer de photo".to_string(), Look::Plain)
                        .on_click(cx.listener(move |this, _, _, cx| this.change_preview_photo(at, cx)))
                });
                div()
                    .w(px(width.max(PREVIEW_SIDE + 70.0)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .children(calendar.then(|| div().text_base().child(MONTHS[at % 12])))
                    .child(picture)
                    .child(div().text_sm().text_color(rgb(if calendar { MUTED } else { TEXT })).child(caption))
                    .children(wrong)
                    .children(change)
            })
            .collect();
        let (said, create) = match keepsake {
            Keepsake::Mosaic => ("Mosaïque : le portrait à recomposer avec les photos, et sa forme. Vérifiez, puis créez la mosaïque.".to_string(), "Créer la mosaïque…"),
            Keepsake::Calendar(year) => (format!("Calendrier {year} : la photo de chaque mois. Vérifiez-les, puis créez le calendrier."), "Créer le calendrier…"),
            _ => (
                format!("Au fil des ans : {}, du plus ancien au plus récent. Vérifiez-les, puis créez la page.", super::words::count(count, "portrait")),
                "Créer la page…",
            ),
        };
        let create = button("preview-create", create, Look::Main).on_click(cx.listener(move |this, _, _, cx| this.make_keepsake(keepsake, cx)));
        let cancel = button("preview-cancel", "Annuler", Look::Plain).on_click(cx.listener(|this, _, _, cx| this.close_preview(cx)));
        let shape = self.keepsakes.preview.as_ref().filter(|preview| preview.keepsake == Keepsake::Mosaic).map(|preview| self.render_mosaic(preview, cx));
        Some(
            div()
                .id("keepsake-preview")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgb(BACKGROUND))
                .flex()
                .flex_col()
                .child(div().flex().flex_wrap().items_center().gap_2().p_2().child(div().flex_1().child(said)).child(create).child(cancel))
                .child(
                    div().id("preview-pictures").flex_1().min_h_0().overflow_y_scroll().child(div().flex().flex_wrap().gap_3().p_3().children(cards).children(shape)),
                ),
        )
    }

    /// Par-dessus la grille pendant qu'un souvenir se fabrique.
    pub(super) fn render_making(&self) -> Option<gpui::Div> {
        Some(super::icons::busy_overlay(self.keepsakes.making?, self.library.task_progress()))
    }

    fn on_birth_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.keepsakes.birth.on_key(event, cx) {
            KeyOutcome::Submitted => {
                let Some(person) = self.people.selected else { return };
                let typed = self.keepsakes.birth.text.trim().to_string();
                let birth = age::parse_birth(&typed);
                if birth.is_none() && !typed.is_empty() {
                    self.tell("Date illisible : écrivez-la comme 12/03/2019.".to_string());
                } else {
                    if let Err(err) = self.catalog.set_birth(person, birth.as_deref()) {
                        self.report("L'enregistrement de la date", &err);
                    }
                    self.keepsakes.dating = false;
                    self.grid.focus.focus(window, cx);
                    self.reload(cx);
                }
            }
            KeyOutcome::Cancelled => {
                self.keepsakes.dating = false;
                self.grid.focus.focus(window, cx);
            }
            KeyOutcome::Edited => {}
            KeyOutcome::Ignored => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Bandeau des souvenirs de la personne choisie.
    pub(super) fn render_keepsakes(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let person = self.people.selected.filter(|_| !self.people.trash_view)?;
        let best_of = |id, label, mood: Mood| {
            let scope = Scope::BestOf(person, mood);
            toggle(id, label, self.scope == scope).on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope, cx)))
        };
        let previewed = self.keepsakes.preview.as_ref().map(|preview| preview.keepsake);
        // Un souvenir à aperçu montre d'abord ses portraits ; les autres demandent tout de suite le dossier.
        let make = |id, label: String, keepsake: Keepsake| {
            toggle(id, label, previewed == Some(keepsake)).on_click(cx.listener(move |this, _, _, cx| match keepsake.choices() {
                Some(_) => this.preview_keepsake(keepsake, cx),
                None => this.make_keepsake(keepsake, cx),
            }))
        };
        let year = next_year();
        let send = match self.picks.picked.len() {
            0 => "Envoyer ces photos…".to_string(),
            picked => format!("Envoyer {}…", super::words::count(picked, "photo cochée")),
        };
        let birth = match (self.keepsakes.dating, &self.keepsakes.born) {
            (true, _) => self
                .keepsakes
                .birth
                .render("birth", "Né(e) le 12/03/2019", window, typing(cx, |this| Some(&mut this.keepsakes.birth)))
                .on_key_down(cx.listener(Self::on_birth_key)),
            (false, born) => {
                let label = match born {
                    Some(born) => format!("Né(e) le {}", age::written(born)),
                    None => "Date de naissance…".to_string(),
                };
                button("keepsake-birth", label, Look::Plain).on_click(cx.listener(|this, _, window, cx| {
                    this.keepsakes.dating = true;
                    this.keepsakes.birth.text = this.keepsakes.born.as_deref().map(age::written).unwrap_or_default();
                    this.keepsakes.birth.focus(window, cx);
                    cx.notify();
                }))
            }
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .px_2()
                .pb_2()
                .child(div().pr_1().text_color(rgb(MUTED)).child("Souvenirs :"))
                .child(best_of("keepsake-best", "Best-of", Mood::Smiles))
                .child(best_of("keepsake-grimaces", "Grimaces", Mood::Grimaces))
                .child(make("keepsake-years", "Au fil des ans…".to_string(), Keepsake::Years))
                .child(make("keepsake-calendar", format!("Calendrier {year}…"), Keepsake::Calendar(year)))
                .child(make("keepsake-mosaic", "Mosaïque…".to_string(), Keepsake::Mosaic))
                .child(make("keepsake-send", send, Keepsake::Send))
                .child(birth),
        )
    }
}
