//! Souvenirs d'une personne : ce qu'on tire de ses photos une fois qu'elle
//! est reconnue. Le bandeau apparaît quand une personne est choisie.

use super::Gallery;
use super::editor::chip;
use super::scope::{Scope, tag};
use super::text_input::{KeyOutcome, TextInput, typing};
use crate::app::Library;
use crate::domain::portraits::Mood;
use crate::domain::{MediaId, PersonId, age, format_timestamp};
use gpui::{Context, KeyDownEvent, PathPromptOptions, Window, div, prelude::*, rgb};
use std::path::{Path, PathBuf};

pub(super) struct Keepsakes {
    /// Ce qui se fabrique en ce moment, tel qu'on le dit à l'écran.
    making: Option<&'static str>,
    /// Date de naissance de la personne choisie, 'YYYY-MM-DD'.
    pub(super) born: Option<String>,
    birth: TextInput,
    /// Vrai pendant la saisie de la date de naissance.
    dating: bool,
}

impl Keepsakes {
    pub(super) fn new(cx: &mut Context<Gallery>) -> Self {
        Self { making: None, born: None, birth: TextInput::new(cx), dating: false }
    }
}

/// Souvenir à enregistrer dans un dossier.
#[derive(Clone, Copy)]
enum Keepsake {
    Years,
    Calendar(u16),
    Mosaic,
    Send,
}

impl Keepsake {
    fn making(self) -> &'static str {
        match self {
            Keepsake::Years => "Au fil des ans : un portrait par mois, redressé sur les yeux…",
            Keepsake::Calendar(_) => "Calendrier : choix de la photo de chaque mois…",
            Keepsake::Mosaic => "Mosaïque : préparation des tuiles…",
            Keepsake::Send => "Copie des photos, réduites et nommées par leur date…",
        }
    }

    /// Fabrique le souvenir dans `folder` ; rend ce qu'il faut en dire, et le fichier à montrer.
    fn make(self, library: &Library, person: PersonId, ids: &[MediaId], folder: &Path) -> anyhow::Result<(String, PathBuf)> {
        let named = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(match self {
            Keepsake::Years => {
                let page = library.export_years(person, folder)?;
                (format!("Page enregistrée : {}. Elle s'ouvre dans un navigateur.", named(&page)), page)
            }
            Keepsake::Calendar(year) => {
                let pdf = library.export_calendar(person, year, folder)?;
                (format!("Calendrier enregistré : {}, une page A4 par mois.", named(&pdf)), pdf)
            }
            Keepsake::Mosaic => {
                let mosaic = library.export_mosaic(person, folder)?;
                (format!("Mosaïque enregistrée : {}.", named(&mosaic)), mosaic)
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
                self.notice = Some(format!("{} dans l'album « {title} ».", super::words::count(ids.len(), "photo rangée")));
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
        let keep = chip(("best-of-keep", 0), "En faire un album", false)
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
        let folders = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(folders))) = folders.await else { return };
            let Some(folder) = folders.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.keepsakes.making = Some(keepsake.making());
                cx.notify();
                let library = this.library.clone();
                Self::background(cx, move || keepsake.make(&library, person, &ids, &folder), |this, made, cx| {
                    this.keepsakes.making = None;
                    match made {
                        Ok((said, path)) => {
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
                    self.notice = Some("Date illisible : écrivez-la comme 12/03/2019.".to_string());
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
            chip((id, 0), label, self.scope == scope).on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope, cx)))
        };
        let make = |id, label: String, keepsake: Keepsake| {
            tag((id, 0), label, false).on_click(cx.listener(move |this, _, _, cx| this.make_keepsake(keepsake, cx)))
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
                tag(("keepsake-birth", 0), label, false).on_click(cx.listener(|this, _, window, cx| {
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
                .child(div().pr_1().text_color(rgb(0x909090)).child("Souvenirs :"))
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
