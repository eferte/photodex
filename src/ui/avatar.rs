//! Avatar dans la visionneuse : le portrait de la photo, redessiné dans le
//! style choisi, à enregistrer à côté de l'original.

use super::Gallery;
use super::editor::chip;
use super::icons::icon_button;
use super::viewer::to_render_image;
use crate::domain::{FaceTag, Picture};
use crate::domain::ports::{ModelPack, ModelState};
use crate::domain::avatar::{Kind, Scene};
use crate::domain::effects::Effect;
use crate::domain::edit;
use gpui::{Context, div, prelude::*, rgb, rgba};
use std::sync::Arc;

/// Fonction « avatar », telle que les lots de modèles la nomment.
pub(super) const AVATAR: &str = crate::domain::ports::feature::AVATAR;

/// Avatar en cours sur la photo affichée.
pub struct Avatar {
    /// Le dessin obtenu ; `None` pendant le calcul.
    picture: Option<Arc<Picture>>,
    /// Numéro de l'essai : en changer donne une autre proposition, avec les
    /// styles qui tirent au sort.
    attempt: u64,
    /// Visages de la photo, du plus grand au plus petit, et rang de celui
    /// dont on tire l'avatar.
    faces: Vec<FaceTag>,
    who: usize,
    /// Qui est sur la photo, pour les styles qui peignent d'après une consigne.
    kind: Option<Kind>,
    /// Cheveux attachés : le modèle les dessine lâchés si on ne le lui dit pas.
    tied: bool,
    /// Ce que le modèle génératif fait de la personne, et l'effet sans
    /// modèle qui le remplace s'il y en a un.
    scene: Scene,
    effect: Option<Effect>,
    note: Option<String>,
}

/// Réglage où est gardée la consigne des avatars peints, si elle a été modifiée.
pub(super) const INSTRUCTION_SETTING: &str = "avatar.consigne";
/// Réglages qui retiennent la mise en scène et l'effet sans modèle choisis.
const SCENE_SETTING: &str = "avatar.scene";
const EFFECT_SETTING: &str = "avatar.effet";
/// Réglage qui retient, pour une personne nommée, qui elle est.
fn kind_setting(name: &str) -> String {
    format!("avatar.qui.{name}")
}

impl Avatar {
    /// Message en cours, pour l'indicateur d'activité.
    pub(super) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}

impl Gallery {
    pub(super) fn toggle_avatar(&mut self, cx: &mut Context<Self>) {
        if self.viewer.avatar.is_some() {
            return self.leave_avatar(cx);
        }
        self.leave_parallax(cx);
        self.leave_cutout(cx);
        if !self.model_ready(AVATAR, cx) {
            return;
        }
        let setting = |key: &str| self.catalog.setting(key).ok().flatten();
        let effect = setting(EFFECT_SETTING).as_deref().and_then(Effect::from_word);
        // Un style peint par l'IA prend plus d'une minute : on attend que
        // l'utilisateur ait choisi avant de lancer quoi que ce soit.
        if let (true, None, Some(id)) = (self.library.avatar_varies(), effect, self.viewer.current()) {
            let scene = setting(SCENE_SETTING).as_deref().and_then(Scene::from_word).unwrap_or(Scene::Figurine);
            let (faces, who) = self.avatar_faces(id);
            // Qui est-ce ? Ce qui a déjà été dit pour cette personne est repris.
            let name = faces.get(who).and_then(|face| face.name.as_deref());
            let kind = name.and_then(|name| setting(&kind_setting(name))).as_deref().and_then(Kind::from_word);
            self.viewer.editing = false;
            self.viewer.avatar =
                Some(Avatar { picture: None, attempt: 0, faces, who, kind, tied: false, scene, effect, note: None });
            return cx.notify();
        }
        self.start_avatar(None, 0, None, false, cx);
    }

    /// Le style vient de changer : redessine la même personne.
    pub(super) fn restyle_avatar(&mut self, cx: &mut Context<Self>) {
        let avatar = self.viewer.avatar.as_ref();
        let (who, kind, tied) = avatar.map_or((None, None, false), |avatar| (Some(avatar.who), avatar.kind, avatar.tied));
        self.leave_parallax(cx);
        self.leave_cutout(cx);
        self.start_avatar(who, 0, kind, tied, cx);
    }

    /// Revient à la photo.
    pub(super) fn leave_avatar(&mut self, cx: &mut Context<Self>) {
        if self.viewer.avatar.take().is_some() {
            self.rerender(cx);
            cx.notify();
        }
    }

    /// Visages de la photo `id`, du plus grand au plus petit, et rang de celui
    /// à dessiner d'office : la personne dont on regarde les photos si elle y
    /// figure, sinon le plus grand visage.
    fn avatar_faces(&self, id: crate::domain::MediaId) -> (Vec<FaceTag>, usize) {
        let mut faces = self.catalog.faces_in(id).unwrap_or_default();
        let area = |face: &FaceTag| face.bounds[2] * face.bounds[3];
        faces.sort_by(|a, b| area(b).total_cmp(&area(a)));
        let wanted = self.filtered_person().and_then(|person| person.name.clone());
        let who = faces.iter().position(|face| wanted.is_some() && face.name == wanted).unwrap_or(0);
        (faces, who)
    }

    /// Dessine l'avatar du visage de rang `who` (`None` : celui d'office) de
    /// la photo affichée, puis le montre.
    pub(super) fn start_avatar(
        &mut self,
        who: Option<usize>,
        attempt: u64,
        kind: Option<Kind>,
        tied: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.viewer.current() else { return };
        let (faces, default) = self.avatar_faces(id);
        let who = who.unwrap_or(default) % faces.len().max(1);
        let face = faces.get(who).map(|face| face.bounds);
        // Qui est-ce ? Le choix fait pour une personne nommée est retenu.
        let name = faces.get(who).and_then(|face| face.name.clone());
        let setting = name.as_deref().map(kind_setting);
        let known = setting.as_ref().and_then(|key| self.catalog.setting(key).ok().flatten());
        let kind = kind.or_else(|| known.as_deref().and_then(Kind::from_word));
        if let (Some(key), Some(kind)) = (&setting, kind)
            && let Err(err) = self.catalog.set_setting(key, kind.word())
        {
            self.report("L'enregistrement du réglage", &err);
        }
        let setting = |key: &str| self.catalog.setting(key).ok().flatten();
        let scene = setting(SCENE_SETTING).as_deref().and_then(Scene::from_word).unwrap_or(Scene::Figurine);
        let effect = setting(EFFECT_SETTING).as_deref().and_then(Effect::from_word);
        // La consigne modifiable dans les réglages est celle de la figurine.
        let saved = setting(INSTRUCTION_SETTING).filter(|_| scene == Scene::Figurine);
        let template = saved.unwrap_or_else(|| scene.template());
        let viewer = &mut self.viewer;
        let (Some(id), Some(source)) = (viewer.current(), viewer.erased.clone().or_else(|| viewer.source.clone()))
        else {
            return;
        };
        let adjustments = viewer.adjustments;
        viewer.editing = false;
        viewer.reset_view();
        // Annule un rendu de retouche encore en route : il écraserait l'avatar.
        viewer.render_id += 1;
        let render_id = viewer.render_id;
        let note = match faces.get(who).and_then(|face| face.name.as_deref()) {
            Some(name) => format!("Dessin de l'avatar de {name}…"),
            None => "Dessin de l'avatar…".to_string(),
        };
        viewer.avatar = Some(Avatar { picture: None, attempt, faces, who, kind, tied, scene, effect, note: Some(note) });
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_spawn(async move {
                    let picture = edit::apply(&source, &adjustments);
                    let (avatar, drawn) = library.avatar(&picture, face, &template, kind, tied, attempt, effect)?;
                    let shown = to_render_image(Picture {
                        width: avatar.width,
                        height: avatar.height,
                        rgba: avatar.rgba.clone(),
                    });
                    anyhow::Ok((Arc::new(avatar), shown, drawn))
                })
                .await;
            this.update(cx, |this, cx| {
                let current = this.viewer.current() == Some(id) && this.viewer.render_id == render_id;
                let avatar = this.viewer.avatar.as_mut().filter(|_| current);
                match (drawn, avatar) {
                    (Ok((picture, shown, drawn)), Some(avatar)) => {
                        avatar.picture = Some(picture);
                        // Les styles qui ne lisent pas la personne ne changent pas ce qu'on en a dit.
                        avatar.kind = drawn.or(avatar.kind);
                        avatar.note = None;
                        if let Some(previous) = this.viewer.picture.replace(shown) {
                            cx.drop_image(previous, None);
                        }
                    }
                    (Ok((_, shown, _)), None) => cx.drop_image(shown, None),
                    (Err(err), Some(avatar)) => avatar.note = Some(super::words::said(&err)),
                    (Err(_), None) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Retient la mise en scène (`scene`) ou l'effet sans modèle (`effect`,
    /// `None` pour revenir au style) puis redessine.
    /// `model` : le modèle que ce choix demande, s'il en faut un autre que
    /// celui en place. Il est retenu d'office ; s'il n'est pas encore sur le
    /// poste, la fenêtre de choix s'ouvre pour que le téléchargement soit voulu.
    fn pick_look(&mut self, scene: Option<Scene>, effect: Option<Effect>, model: Option<&'static str>, cx: &mut Context<Self>) {
        let saved = match scene {
            Some(scene) => self.catalog.set_setting(SCENE_SETTING, scene.word()),
            None => Ok(()),
        };
        let saved = saved.and(self.catalog.set_setting(EFFECT_SETTING, effect.map_or("", Effect::word)));
        if let Err(err) = saved {
            self.report("L'enregistrement du réglage", &err);
        }
        let Some(model) = model else { return self.restyle_avatar(cx) };
        self.open_chooser(AVATAR, cx);
        let installed = |pack: &ModelPack| pack.id == model && pack.state == ModelState::Installed;
        if self.packs.iter().any(installed) {
            // Déjà là : retenu, la fenêtre se referme et le dessin part.
            self.pick_model(model, cx);
        }
    }

    /// Précise qui est sur la photo et si ses cheveux sont attachés. Avant le
    /// premier dessin, le choix est seulement retenu ; après, il redessine.
    fn describe_avatar(&mut self, kind: Option<Kind>, tied: bool, cx: &mut Context<Self>) {
        let Some(avatar) = &mut self.viewer.avatar else { return };
        // Un dessin peint par l'IA est affiché ou en route : on le refait.
        // Sinon (rien de lancé, ou style qui ne tient pas compte de la
        // personne), le choix attend le prochain dessin peint.
        let painted = avatar.effect.is_none() && self.library.avatar_varies();
        if painted && (avatar.picture.is_some() || avatar.note.is_some()) {
            let who = avatar.who;
            return self.start_avatar(Some(who), 0, kind, tied, cx);
        }
        (avatar.kind, avatar.tied) = (kind, tied);
        cx.notify();
    }

    /// Les modèles d'avatar : `(identifiant, nom court, peint d'après une consigne)`.
    fn avatar_models(&self) -> Vec<(&'static str, &'static str, bool)> {
        let avatars = self.packs.iter().filter(|pack| pack.feature == Some(AVATAR));
        let short = |title: &'static str| title.trim_start_matches("Avatar — ").trim_end_matches(" (recommandé)");
        avatars.map(|pack| (pack.id, short(pack.title), pack.local.first().is_some_and(|file| file.starts_with("avatar/")))).collect()
    }

    /// Enregistre l'avatar en PNG, à côté de la photo.
    fn export_avatar(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.viewer.current() else { return };
        let Some(avatar) = &mut self.viewer.avatar else { return };
        let Some(picture) = avatar.picture.clone() else { return };
        avatar.note = Some("Enregistrement…".into());
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { library.export_avatar(id, &picture) }).await;
            this.update(cx, |this, cx| {
                let note = match &saved {
                    Ok(path) => {
                        cx.reveal_path(path);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        format!("Avatar enregistré à côté de la photo : {name}")
                    }
                    Err(err) => super::words::said(&err),
                };
                if let Some(avatar) = &mut this.viewer.avatar {
                    avatar.note = Some(note);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Bandeau en bas de l'avatar : style en cours, autre style, autre essai, enregistrer.
    pub(super) fn render_avatar_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let avatar = self.viewer.avatar.as_ref()?;
        let chosen = self.library.chosen_pack(AVATAR).map(|pack| pack.id);
        let models = self.avatar_models();
        let painter = models.iter().find(|(.., painted)| *painted).map(|(id, ..)| *id);
        let (ready, attempt, who, kind) = (avatar.picture.is_some(), avatar.attempt, avatar.who, avatar.kind);
        let tied = avatar.tied;
        let (scene, effect) = (avatar.scene, avatar.effect);
        let painted = self.library.avatar_varies() && effect.is_none();
        let waiting = !ready && avatar.note.is_none();
        let hint = match avatar.faces.get(who) {
            _ if waiting => "Dites qui c'est à droite si besoin, puis choisissez un style ci-dessus pour lancer le dessin (environ une minute et demie pour ceux peints par l'IA).".to_string(),
            Some(FaceTag { name: Some(name), .. }) => format!("Avatar de {name}."),
            Some(_) if avatar.faces.len() > 1 => format!("Avatar du visage {} sur {}.", who + 1, avatar.faces.len()),
            Some(_) => "Avatar tiré du visage de la photo.".to_string(),
            None => "Aucun visage reconnu : avatar tiré du centre de la photo.".to_string(),
        };
        // Qui l'application a cru voir : un autre choix relance le dessin.
        // Toujours là dès qu'un style peint existe, pour décrire la personne
        // avant de lancer un dessin long.
        let kinds = painter.is_some().then(|| {
            div().flex().gap_1().children(Kind::ALL.into_iter().enumerate().map(|(i, choice)| {
                chip(("avatar-kind", i), choice.label(), kind == Some(choice))
                    .on_click(cx.listener(move |this, _, _, cx| this.describe_avatar(Some(choice), tied, cx)))
            }))
            .child(
                chip(("avatar-tied", 0), "Cheveux attachés", tied)
                    .on_click(cx.listener(move |this, _, _, cx| this.describe_avatar(kind, !tied, cx))),
            )
        });
        // Rangée du haut : les effets sans modèle, puis les mises en scène du
        // modèle génératif quand c'est lui le style retenu.
        // Toujours visible : on change d'avis sans attendre la fin d'un dessin
        // long, qui est alors interrompu.
        let looks = Some({
            let effects = Effect::ALL.into_iter().enumerate().map(|(i, choice)| {
                let picked = effect == Some(choice);
                chip(("avatar-effect", i), choice.label(), picked).on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_look(None, (!picked).then_some(choice), None, cx)
                }))
            });
            // Un style par modèle rapide : le choisir retient son modèle.
            let quick = models.iter().filter(|(.., painted)| !painted).enumerate().map(|(i, &(id, name, _))| {
                chip(("avatar-model", i), name, effect.is_none() && chosen == Some(id))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_look(None, None, Some(id), cx)))
            });
            let scenes = Scene::ALL.into_iter().enumerate().filter(|_| painter.is_some()).map(|(i, choice)| {
                chip(("avatar-scene", i), choice.label(), effect.is_none() && chosen == painter && scene == choice && !waiting)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_look(Some(choice), None, painter, cx)))
            });
            let label = |text: &'static str| div().text_xs().text_color(rgb(0x909090)).child(text);
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(label("Instantané"))
                .children(effects)
                .child(label("Rapide"))
                .children(quick)
                .when(painter.is_some(), |row| row.child(label("Peint par l'IA (lent)")))
                .children(scenes)
        });
        Some(
            div()
                .id("avatar-bar")
                .occlude()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .flex_col()
                .gap_2()
                .px_3()
                .py_2()
                .bg(rgba(0x000000c0))
                .children(looks)
                .child(div().flex().flex_wrap().items_center().gap_2()
                .child(div().flex_1().min_w_0().child(avatar.note.clone().unwrap_or(hint)))
                .children(kinds)
                .when(ready && avatar.faces.len() > 1, |bar| {
                    bar.child(
                        icon_button("avatar-who", "users", "Passer à une autre personne de la photo")
                            .on_click(cx.listener(move |this, _, _, cx| this.start_avatar(Some(who + 1), 0, None, false, cx))),
                    )
                })
                .when(ready && painted, |bar| {
                    bar.child(
                        icon_button("avatar-again", "dices", "Autre proposition dans le même style")
                            .on_click(cx.listener(move |this, _, _, cx| this.start_avatar(Some(who), attempt + 1, kind, tied, cx))),
                    )
                })
                .when(ready, |bar| {
                    bar.child(
                        icon_button("avatar-save", "download", "Enregistrer l'avatar en PNG")
                            .bg(rgb(0x2f4f7f))
                            .on_click(cx.listener(|this, _, _, cx| this.export_avatar(cx))),
                    )
                })),
        )
    }
}
