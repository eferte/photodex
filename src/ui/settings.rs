//! Panneau de réglages : dossiers indexés, emplacements, recalculs, modèles.
//! Et le bandeau qui explique un téléchargement de modèle en cours.

use super::Gallery;
use crate::domain::ports::{Location, Locations, ModelPack, ModelState};
use super::avatar::INSTRUCTION_SETTING;
use super::text_input::{KeyOutcome, TextInput, typing};
use crate::domain::avatar::{FIGURINE, WHO};
use gpui::{Context, KeyDownEvent, PathPromptOptions, Stateful, Window, div, prelude::*, px, rgb};
use std::path::PathBuf;

pub struct Settings {
    roots: Vec<PathBuf>,
    locations: Locations,
    /// Action destructrice cliquée une fois, en attente du second clic.
    confirm: Option<String>,
    note: Option<String>,
    /// Serveurs de modèles, séparés par des espaces.
    sources: TextInput,
    /// Consigne des avatars peints.
    instruction: TextInput,
}

/// Analyseurs que l'utilisateur peut faire repasser sur toute la bibliothèque.
const RECOMPUTABLE: [(&str, &str); 3] = [
    ("thumbnail", "Vignettes"),
    ("siglip2", "Recherche par description"),
    ("faces", "Visages"),
];

pub(super) fn megabytes(bytes: u64) -> String {
    match bytes {
        b if b >= 1_000_000_000 => format!("{:.1} Go", b as f64 / 1e9),
        b => format!("{} Mo", (b / 1_000_000).max(1)),
    }
}

pub(super) fn seconds(duration: f32) -> String {
    match duration {
        d if d < 1.0 => format!("{:.2} s", d).replace('.', ","),
        d if d < 90.0 => format!("{d:.0} s"),
        d => format!("{:.0} min", d / 60.0),
    }
}

pub(super) fn action(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> Stateful<gpui::Div> {
    let label = label.into();
    let action = div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(0x2a2a2a))
        .hover(|style| style.bg(rgb(0x4a4a4a)))
        .child(label.clone());
    super::icons::reachable(action, label)
}

/// Barre d'avancement, `progress` de 0 à 1.
pub(super) fn progress_bar(progress: f32) -> gpui::Stateful<gpui::Div> {
    let bar = div()
        .id("progress")
        .role(gpui::Role::ProgressIndicator)
        .aria_label("Avancement")
        .aria_numeric_value((progress.clamp(0.0, 1.0) * 100.0).round() as f64)
        .aria_min_numeric_value(0.0)
        .aria_max_numeric_value(100.0);
    bar.w(px(220.0)).h(px(6.0)).rounded_full().bg(rgb(0x3a3a3a)).child(
        div().h_full().w(px(220.0 * progress.clamp(0.0, 1.0))).rounded_full().bg(rgb(0x4a8fe0)),
    )
}

impl Gallery {
    pub(super) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.settings = match self.settings {
            Some(_) => None,
            None => Some(Settings {
                roots: self.catalog.roots().unwrap_or_default(),
                locations: self.library.locations(),
                confirm: None,
                note: None,
                sources: {
                    let mut field = TextInput::new(cx);
                    field.text = self.library.model_sources().join(" ");
                    field
                },
                instruction: {
                    let mut field = TextInput::new(cx);
                    let saved = self.catalog.setting(INSTRUCTION_SETTING).ok().flatten();
                    field.text = saved.unwrap_or_else(|| FIGURINE.to_string());
                    field
                },
            }),
        };
        cx.notify();
    }

    /// Relit ce que le panneau affiche et y laisse un message.
    fn settings_changed(&mut self, note: Result<String, anyhow::Error>, cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
            settings.roots = self.catalog.roots().unwrap_or_default();
            settings.locations = self.library.locations();
            settings.confirm = None;
            settings.note = Some(note.unwrap_or_else(|err| super::words::said(&err)));
        }
        self.reload(cx);
    }

    /// Premier clic : demande confirmation et renvoie `false`. Second : `true`.
    fn confirmed(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(settings) = &mut self.settings else { return false };
        if settings.confirm.as_deref() == Some(key) {
            settings.confirm = None;
            return true;
        }
        settings.confirm = Some(key.to_string());
        cx.notify();
        false
    }

    /// Bouton d'action destructrice, qui devient « Confirmer ? » au premier clic.
    fn guarded(&self, key: String, label: &'static str) -> Stateful<gpui::Div> {
        let waiting = self.settings.as_ref().is_some_and(|s| s.confirm.as_deref() == Some(&key));
        action(gpui::SharedString::from(key), if waiting { "Confirmer ?" } else { label })
            .when(waiting, |button| button.bg(rgb(0x8a2c2c)))
    }

    fn remove_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if !self.confirmed(&format!("root:{}", root.display()), cx) {
            return;
        }
        // Le retrait attend la fin d'une indexation en cours : jamais sur le fil d'interface.
        if let Some(settings) = &mut self.settings {
            settings.note = Some(format!("Retrait de {}…", root.display()));
        }
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let label = root.display().to_string();
            let removed = cx.background_spawn(async move { library.remove_root(&root) }).await;
            this.update(cx, |this, cx| {
                this.close_face_screen(cx);
                this.people.selected = None;
                this.search.results = None;
                let note = removed
                    .map(|()| format!("{label} retiré de l'index. Les fichiers ne sont pas touchés."));
                this.settings_changed(note, cx);
            })
            .ok();
        })
        .detach();
    }

    fn recompute(&mut self, analyzer: &'static str, label: &'static str, cx: &mut Context<Self>) {
        if !self.confirmed(&format!("recompute:{analyzer}"), cx) {
            return;
        }
        let started = self.library.recompute(analyzer).map(|()| format!("{label} : recalcul lancé."));
        self.settings_changed(started, cx);
    }

    fn reset_faces(&mut self, cx: &mut Context<Self>) {
        if !self.confirmed("reset-faces", cx) {
            return;
        }
        if let Some(settings) = &mut self.settings {
            settings.note = Some("Effacement des visages…".to_string());
        }
        cx.notify();
        let library = self.library.clone();
        Self::background(cx, move || library.reset_faces(), |this, reset, cx| {
            this.close_face_screen(cx);
            this.people.selected = None;
            this.people.name.text.clear();
            this.people.lookalikes.clear();
            this.people.corrected = None;
            this.people.cursor = 0;
            this.people.trash_view = false;
            // Les numéros des visages effacés resservent : leurs portraits aussi sont à oublier.
            this.people.portraits = Default::default();
            let note = reset
                .map(|()| "Visages effacés. Leur détection reprend sur toutes les photos, en arrière-plan.".to_string());
            this.settings_changed(note, cx);
        });
    }

    fn delete_model(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if !self.confirmed(&format!("model:{id}"), cx) {
            return;
        }
        let deleted = self.library.delete_model(id).map(|()| "Modèle supprimé.".to_string());
        self.packs = self.library.model_packs();
        self.settings_changed(deleted, cx);
    }

    fn on_sources_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        match settings.sources.on_key(event, cx) {
            KeyOutcome::Submitted => {
                let saved = self
                    .library
                    .set_model_sources(&settings.sources.text)
                    .map(|()| "Serveurs de modèles enregistrés.".to_string());
                self.settings_changed(saved, cx);
            }
            KeyOutcome::Edited => cx.notify(),
            KeyOutcome::Cancelled | KeyOutcome::Ignored => {}
        }
    }

    fn on_instruction_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        match settings.instruction.on_key(event, cx) {
            KeyOutcome::Submitted => {
                let text = settings.instruction.text.trim().to_string();
                self.save_instruction(text, cx);
            }
            KeyOutcome::Edited => cx.notify(),
            KeyOutcome::Cancelled | KeyOutcome::Ignored => {}
        }
    }

    /// Enregistre la consigne des avatars peints ; vide, elle revient à celle d'origine.
    fn save_instruction(&mut self, text: String, cx: &mut Context<Self>) {
        let text = if text.is_empty() { FIGURINE.to_string() } else { text };
        let saved = if text.contains(WHO) {
            self.catalog.set_setting(INSTRUCTION_SETTING, &text).map(|()| "Consigne des avatars enregistrée.".to_string())
        } else {
            Err(anyhow::anyhow!("la consigne doit contenir {WHO}, remplacé par la description de la personne"))
        };
        if let (Ok(_), Some(settings)) = (&saved, &mut self.settings) {
            settings.instruction.text = text;
        }
        self.settings_changed(saved, cx);
    }

    /// Fait choisir un dossier pour l'index ou les modèles.
    fn choose_location(&mut self, which: Location, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                let set = this.library.set_location(which, &dir).map(|()| {
                    "Pris en compte au prochain lancement. Les fichiers actuels ne sont pas \
                     déplacés : copiez-les dans le nouveau dossier pour les conserver."
                        .to_string()
                });
                this.settings_changed(set, cx);
            })
            .ok();
        })
        .detach();
    }

    fn render_pack(&self, pack: &ModelPack, cx: &mut Context<Self>) -> gpui::Div {
        let id = pack.id;
        let download = |label: &'static str, cx: &mut Context<Self>| {
            action(("download", pack.size as usize), label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.library.download_model(id);
                    cx.notify();
                },
            ))
        };
        let state = match &pack.state {
            ModelState::Installed if pack.base => div().child("Installé (modèle de base)"),
            ModelState::Installed => div().child(
                self.guarded(format!("model:{id}"), "Supprimer")
                    .on_click(cx.listener(move |this, _, _, cx| this.delete_model(id, cx))),
            ),
            ModelState::Missing => div().child(download("Télécharger", cx)),
            ModelState::Downloading(progress) => div()
                .flex()
                .items_center()
                .gap_2()
                .child(progress_bar(*progress))
                .child(format!("{:.0} %", progress * 100.0)),
            ModelState::Failed(reason) => div()
                .flex()
                .items_center()
                .gap_2()
                .child(download("Réessayer", cx))
                .child(div().text_xs().text_color(rgb(0xe07a7a)).child(reason.clone())),
        };
        let estimate = self.library.machine().map_or(String::new(), |machine| {
            format!(" Environ {} par photo sur ce poste.", seconds(machine.estimate(pack.reference_seconds)))
        });
        let source = self.library.model_sources().into_iter().next().unwrap_or_default();
        let addresses = pack.files.iter().map(|file| {
            div()
                .text_xs()
                .text_color(rgb(0x6f8fb0))
                .child(format!("{}/{file}", source.trim_end_matches('/')))
        });
        div()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(format!("{} — {}", pack.title, megabytes(pack.size)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x909090))
                            .child(format!("{}{estimate}", pack.purpose)),
                    )
                    .children(addresses),
            )
            .child(state)
    }

    pub(super) fn render_settings(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let settings = self.settings.as_ref()?;
        let sources = settings
            .sources
            .render("model-sources", "https://huggingface.co", window, typing(cx, |this| Some(&mut this.settings.as_mut()?.sources)))
            .flex_1()
            .on_key_down(cx.listener(Self::on_sources_key));
        let instruction = settings
            .instruction
            .render("avatar-instruction", "Consigne de l'avatar figurine", window, typing(cx, |this| Some(&mut this.settings.as_mut()?.instruction)))
            .flex_1()
            .min_w_0()
            .on_key_down(cx.listener(Self::on_instruction_key));
        let machine = self.library.machine().map_or("Mesure du poste en cours…".to_string(), |machine| {
            let ratio = machine.speed / crate::domain::ports::Machine::REFERENCE_SPEED;
            let ratio = format!("{ratio:.1}").replace('.', ",");
            format!(
                "Ce poste : {} cœurs, {ratio} fois la vitesse du poste de référence. Les durées sont des estimations.",
                machine.cores
            )
        });
        let section = |title: &'static str| div().pt_4().text_xs().text_color(rgb(0x909090)).child(title);
        let hint = |text: &'static str| div().text_xs().text_color(rgb(0x909090)).child(text);

        let roots: Vec<_> = settings
            .roots
            .iter()
            .map(|root| {
                let path = root.clone();
                div().flex().items_center().gap_3().child(div().flex_1().child(root.display().to_string())).child(
                    self.guarded(format!("root:{}", root.display()), "Oublier ce dossier (les fichiers restent)")
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_root(path.clone(), cx))),
                )
            })
            .collect();
        let location = |id: usize, label: &'static str, path: PathBuf, which: Location, cx: &mut Context<Self>| {
            let shown = path.clone();
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(70.0)).child(label))
                .child(div().flex_1().text_color(rgb(0xb0b0b0)).child(path.display().to_string()))
                .child(action(("reveal", id), "Afficher").on_click(cx.listener(
                    move |_, _, _, cx| cx.reveal_path(&shown),
                )))
                .child(action(("move", id), "Changer…").on_click(cx.listener(
                    move |this, _, _, cx| this.choose_location(which, cx),
                )))
        };
        let (index, models) = (settings.locations.index.clone(), settings.locations.models.clone());
        let recompute: Vec<_> = RECOMPUTABLE
            .iter()
            .map(|&(analyzer, label)| {
                self.guarded(format!("recompute:{analyzer}"), label)
                    .on_click(cx.listener(move |this, _, _, cx| this.recompute(analyzer, label, cx)))
            })
            .collect();
        let packs: Vec<_> = self.packs.clone().iter().map(|pack| self.render_pack(pack, cx)).collect();
        let note = self.settings.as_ref()?.note.clone();

        let panel = div()
            .id("settings-panel")
            .w(px(820.0))
            .max_w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_6()
            .rounded_lg()
            .bg(rgb(0x1f1f1f))
            .border_1()
            .border_color(rgb(0x3a3a3a))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_lg().child("Réglages"))
                    .child(action("settings-close", "Fermer").on_click(cx.listener(
                        |this, _, _, cx| this.toggle_settings(cx),
                    ))),
            )
            .children(note.map(|note| {
                // Sous le titre, là où l'on regarde : en bas du panneau, la réponse passait inaperçue.
                div().px_2().py_1().rounded_md().bg(rgb(0x2a2a2a)).child(note)
            }))
            .child(section("DOSSIERS DE PHOTOS"))
            .children(roots)
            .child(div().flex().child(action("settings-add", "Ajouter un dossier").on_click(
                cx.listener(|this, _, _, cx| this.add_folder(cx)),
            )))
            .child(section("EMPLACEMENTS"))
            .child(location(0, "Index", index, Location::Index, cx))
            .child(location(1, "Modèles", models, Location::Models, cx))
            .child(section("RECALCULER"))
            .child(hint(
                "Refait le calcul pour toute la bibliothèque, en arrière-plan. Les prénoms donnés aux visages sont conservés.",
            ))
            .child(div().flex().gap_2().children(recompute))
            .child(section("VISAGES : TOUT RECOMMENCER"))
            .child(hint(
                "Efface tous les visages détectés, les personnes, leurs prénoms et vos corrections, puis relance la détection sur toutes les photos. Les photos, les vignettes et le reste de l'index restent en place.",
            ))
            .child(div().flex().child(
                self.guarded("reset-faces".to_string(), "Recommencer les visages")
                    .on_click(cx.listener(|this, _, _, cx| this.reset_faces(cx))),
            ))
            .child(section("MODÈLES D'IA"))
            .child(hint(
                "Seuls les modèles de cette liste peuvent être téléchargés, à la version indiquée : un fichier qui n'est pas exactement celui attendu est refusé. Ils servent ensuite hors ligne.",
            ))
            .child(div().text_xs().text_color(rgb(0x909090)).child(machine))
            .children(packs)
            .child(section("SERVEURS DE MODÈLES"))
            .child(hint(
                "Adresses essayées dans l'ordre, séparées par un espace (miroirs). Entrée pour valider.",
            ))
            .child(div().flex().child(sources))
            .child(div().pt_3().text_color(rgb(0x909090)).child(
                "Consigne donnée à l'IA pour l'avatar figurine (en anglais, la langue qu'elle comprend le mieux). \
                 {qui} est remplacé par ce que l'application lit du portrait : sexe et âge apparents, cheveux, peau, lunettes, barbe. Entrée pour enregistrer.",
            ))
            .child(
                div().flex().items_start().gap_2().child(instruction).child(
                    action("instruction-reset", "Rétablir")
                        .on_click(cx.listener(|this, _, _, cx| this.save_instruction(String::new(), cx))),
                ),
            )
;

        Some(
            div()
                .id("settings")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .bg(gpui::rgba(0x000000cc))
                .child(super::scroll::scrolled(panel, &self.dialog_scroll)),
        )
    }

    /// Bandeau qui explique les téléchargements de modèles en cours ou échoués.
    pub(super) fn render_downloads(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let rows: Vec<_> = self
            .packs
            .iter()
            .filter_map(|pack| {
                let row = div().flex().items_center().gap_3();
                match &pack.state {
                    ModelState::Downloading(progress) => Some(
                        row.child(format!(
                            "Téléchargement du modèle « {} » ({}), une seule fois. {}",
                            pack.title,
                            megabytes(pack.size),
                            pack.purpose
                        ))
                        .child(progress_bar(*progress))
                        .child(format!("{:.0} %", progress * 100.0)),
                    ),
                    ModelState::Failed(reason) => {
                        let id = pack.id;
                        Some(
                            row.child(format!("Le modèle « {} » n'a pas pu être téléchargé : {reason}", pack.title))
                                .child(action(("retry", pack.size as usize), "Réessayer").on_click(
                                    cx.listener(move |this, _, _, _| this.library.download_model(id)),
                                )),
                        )
                    }
                    _ => None,
                }
            })
            .collect();
        (!rows.is_empty())
            .then(|| div().flex().flex_col().gap_1().px_3().py_2().bg(rgb(0x23324a)).children(rows))
    }
}
