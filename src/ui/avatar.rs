//! Avatar dans la visionneuse : le portrait de la photo, redessiné dans le
//! style choisi, à enregistrer à côté de l'original.

use super::Gallery;
use super::editor::chip;
use super::icons::icon_button;
use super::viewer::to_render_image;
use crate::domain::{FaceTag, Picture};
use crate::domain::avatar::{self, Kind};
use crate::domain::edit;
use gpui::{Context, div, prelude::*, rgb, rgba};
use std::sync::Arc;

/// Fonction « avatar », telle que les lots de modèles la nomment.
pub(super) const AVATAR: &str = "avatar";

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
    note: Option<String>,
}

/// Réglage où est gardée la consigne des avatars peints, si elle a été modifiée.
pub(super) const INSTRUCTION_SETTING: &str = "avatar.consigne";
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
        if self.model_ready(AVATAR, cx) {
            self.start_avatar(None, 0, None, false, cx);
        }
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
            eprintln!("réglage de l'avatar : {err:#}");
        }
        let saved = self.catalog.setting(INSTRUCTION_SETTING).ok().flatten();
        let template = saved.unwrap_or_else(|| avatar::FIGURINE.to_string());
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
        viewer.avatar = Some(Avatar { picture: None, attempt, faces, who, kind, tied, note: Some(note) });
        cx.notify();
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_spawn(async move {
                    let picture = edit::apply(&source, &adjustments);
                    let (avatar, drawn) = library.avatar(&picture, face, &template, kind, tied, attempt)?;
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
                        avatar.kind = drawn;
                        avatar.note = None;
                        if let Some(previous) = this.viewer.picture.replace(shown) {
                            cx.drop_image(previous, None);
                        }
                    }
                    (Ok((_, shown, _)), None) => cx.drop_image(shown, None),
                    (Err(err), Some(avatar)) => avatar.note = Some(format!("{err:#}")),
                    (Err(_), None) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
                    Err(err) => format!("{err:#}"),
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
        let pack = self.library.chosen_pack(AVATAR);
        let style = pack.as_ref().map(|pack| pack.title).unwrap_or_default();
        let (ready, attempt, who, kind) = (avatar.picture.is_some(), avatar.attempt, avatar.who, avatar.kind);
        let tied = avatar.tied;
        let painted = self.library.avatar_varies();
        let busy = avatar.note.as_deref().is_some_and(|note| note.ends_with('…'));
        let hint = match avatar.faces.get(who) {
            Some(FaceTag { name: Some(name), .. }) => format!("Avatar de {name}."),
            Some(_) if avatar.faces.len() > 1 => format!("Avatar du visage {} sur {}.", who + 1, avatar.faces.len()),
            Some(_) => "Avatar tiré du visage de la photo.".to_string(),
            None => "Aucun visage reconnu : avatar tiré du centre de la photo.".to_string(),
        };
        // Qui l'application a cru voir : un autre choix relance le dessin.
        let kinds = (painted && !busy && ready).then(|| {
            div().flex().gap_1().children(Kind::ALL.into_iter().enumerate().map(|(i, choice)| {
                chip(("avatar-kind", i), choice.label(), kind == Some(choice))
                    .on_click(cx.listener(move |this, _, _, cx| this.start_avatar(Some(who), 0, Some(choice), tied, cx)))
            }))
            .child(
                chip(("avatar-tied", 0), "Cheveux attachés", tied)
                    .on_click(cx.listener(move |this, _, _, cx| this.start_avatar(Some(who), 0, kind, !tied, cx))),
            )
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
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .bg(rgba(0x000000c0))
                .child(div().flex_1().min_w_0().child(avatar.note.clone().unwrap_or(hint)))
                .children(kinds)
                .child(div().text_xs().text_color(rgb(0x909090)).child(style))
                .child(
                    icon_button("avatar-style", "palette", "Changer de style d'avatar")
                        .on_click(cx.listener(|this, _, _, cx| this.open_chooser(AVATAR, cx))),
                )
                .when(ready && avatar.faces.len() > 1, |bar| {
                    bar.child(
                        icon_button("avatar-who", "users", "Passer à une autre personne de la photo")
                            .on_click(cx.listener(move |this, _, _, cx| this.start_avatar(Some(who + 1), 0, None, false, cx))),
                    )
                })
                .when(ready && self.library.avatar_varies(), |bar| {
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
                }),
        )
    }
}
