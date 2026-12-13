//! Avatar : le portrait carré qu'on tire d'une photo avant de le styliser.

use super::Picture;

/// Largeur du portrait, en multiple du grand côté du visage : assez pour
/// garder les cheveux et les épaules.
const MARGIN: f32 = 2.4;
/// Le visage est placé un peu au-dessus du centre, pour laisser voir les épaules.
const RAISE: f32 = 0.08;

/// Qui est sur la photo : sans cette précision, le modèle génératif se
/// trompe souvent de sexe ou d'âge.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Woman,
    Man,
    Girl,
    Boy,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Woman, Kind::Man, Kind::Girl, Kind::Boy];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Woman => "Femme",
            Kind::Man => "Homme",
            Kind::Girl => "Fille",
            Kind::Boy => "Garçon",
        }
    }

    /// Le mot donné au modèle, et sous lequel le choix est mémorisé.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Woman => "woman",
            Kind::Man => "man",
            Kind::Girl => "young girl",
            Kind::Boy => "young boy",
        }
    }

    pub fn from_word(word: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.word() == word)
    }
}

/// Emplacement, dans la consigne, de la description de la personne.
pub const WHO: &str = "{qui}";

/// Consigne d'origine du modèle génératif. En anglais : c'est la langue qu'il
/// comprend le mieux.
pub const FIGURINE: &str = "Turn the person in this photo, a {qui}, into a full-body custom bobblehead figurine of \
    that same person: oversized head on a small slim body, standing, hands relaxed, realistic sculpted face, smooth \
    hand-painted resin, studio product photo on a pure white background. Copy exactly from the photo: the face, \
    the hairstyle, the hair colour, the skin tone, the expression and the clothes. Add nothing that is not in the photo.";

/// Ce que le modèle génératif fait de la personne.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scene {
    Figurine,
    Clay,
    Bricks,
    Plush,
    Comic,
    Caricature,
    Oil,
    Cartoon,
}

/// Fin commune des consignes : ce que le modèle doit reprendre de la photo.
const KEEP: &str = "Copy exactly from the photo: the hairstyle, the hair colour, the skin tone, the glasses if \
    there are any, the expression and the clothes. Add nothing that is not in the photo.";

impl Scene {
    pub const ALL: [Scene; 8] = [
        Scene::Figurine,
        Scene::Clay,
        Scene::Bricks,
        Scene::Plush,
        Scene::Comic,
        Scene::Caricature,
        Scene::Oil,
        Scene::Cartoon,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Scene::Figurine => "Figurine",
            Scene::Clay => "Pâte à modeler",
            Scene::Bricks => "Jouet en briques",
            Scene::Plush => "Peluche",
            Scene::Comic => "Super-héros",
            Scene::Caricature => "Caricature",
            Scene::Oil => "Portrait ancien",
            Scene::Cartoon => "Film d'animation",
        }
    }

    /// Nom sous lequel le choix est mémorisé.
    pub fn word(self) -> &'static str {
        match self {
            Scene::Figurine => "figurine",
            Scene::Clay => "pate",
            Scene::Bricks => "briques",
            Scene::Plush => "peluche",
            Scene::Comic => "heros",
            Scene::Caricature => "caricature",
            Scene::Oil => "ancien",
            Scene::Cartoon => "animation",
        }
    }

    pub fn from_word(word: &str) -> Option<Scene> {
        Scene::ALL.into_iter().find(|scene| scene.word() == word)
    }

    /// La consigne donnée au modèle, où `{qui}` attend la description de la personne.
    pub fn template(self) -> String {
        let scene = match self {
            Scene::Figurine => return FIGURINE.to_string(),
            Scene::Clay => {
                "a stop-motion clay animation puppet of that same person: head and shoulders, hand-modelled \
                 plasticine with visible fingerprints, simple rounded shapes, small bead eyes, soft studio light, \
                 plain pastel background"
            }
            Scene::Bricks => {
                "a blocky plastic toy minifigure of that same person, the kind sold with interlocking brick sets: \
                 full body, standing, cylindrical head with a simple printed face, moulded plastic hair piece, \
                 printed torso, glossy plastic, studio product photo on a pure white background"
            }
            Scene::Plush => {
                "a handmade plush doll of that same person: full body, sitting, soft felt and fabric, visible \
                 stitched seams, embroidered face, yarn hair, product photo on a pure white background"
            }
            Scene::Comic => {
                "a comic book superhero version of that same person: bust, heroic pose, cape and costume, bold ink \
                 outlines, flat colours with halftone dots, city skyline behind"
            }
            Scene::Caricature => {
                "a street artist caricature of that same person: huge head on a tiny body, exaggerated facial \
                 features, big smile, drawn with marker and watercolour on white paper"
            }
            Scene::Oil => {
                "an 18th-century oil portrait painting of that same person: bust, period aristocratic costume, \
                 dark background, warm golden light, visible brush strokes and fine cracks in the paint"
            }
            Scene::Cartoon => {
                "a character from a modern 3D animated family film who is that same person: head and shoulders, \
                 big expressive eyes, smooth stylised skin, soft cinematic light, colourful blurred background"
            }
        };
        let keep = if self == Scene::Oil || self == Scene::Comic { KEEP.replace(" and the clothes", "") } else { KEEP.to_string() };
        format!("Turn the person in this photo, a {WHO}, into {scene}. {keep}")
    }
}

/// Descriptifs entre lesquels le lecteur d'images tranche : la phrase qu'on
/// lui soumet, et les mots qui en découlent dans la consigne.
type Choices = &'static [(&'static str, &'static str)];

/// Âge et sexe apparents sont lus séparément : c'est plus sûr que de
/// trancher d'un coup entre femme, homme, fille et garçon.
const CHILD: &str = "a photo of a child";
const ADULT: &str = "a photo of an adult";
const FEMALE: &str = "a photo of a woman or a girl";
const MALE: &str = "a photo of a man or a boy";
const HAIR_COLOURS: Choices = &[
    ("a person with black hair", "black hair"),
    ("a person with dark brown hair", "dark brown hair"),
    ("a person with light brown hair", "light brown hair"),
    ("a person with blond hair", "blond hair"),
    ("a person with red hair", "red hair"),
    ("a person with grey hair", "grey hair"),
    ("a person with white hair", "white hair"),
    ("a bald person", BALD),
];
const BALD: &str = "a bald head";
const SKINS: Choices = &[
    ("a person with very fair, pale skin", "very fair skin"),
    ("a person with light skin", "light skin"),
    ("a person with light olive, east asian skin", "light olive skin"),
    ("a person with tanned skin", "tanned skin"),
    ("a person with brown skin", "brown skin"),
    ("a person with dark brown, black skin", "dark brown skin"),
];
const GLASSES: Choices = &[
    ("a person wearing eyeglasses", "wearing glasses"),
    ("a person wearing sunglasses", "wearing sunglasses"),
    ("a face without glasses", ""),
];
const BEARDS: Choices = &[
    ("a man with a full beard", "with a beard"),
    ("a man with a moustache", "with a moustache"),
    ("a man with a clean-shaven face", "clean-shaven"),
];

/// Ce que le lecteur d'images a vu de la personne.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Looks {
    pub kind: Kind,
    hair_colour: &'static str,
    skin: &'static str,
    glasses: &'static str,
    beard: &'static str,
}

/// Lit la personne d'un portrait. `score(phrase)` : à quel point la phrase
/// décrit le portrait ; pour chaque trait, la mieux notée l'emporte.
pub fn looks(score: impl Fn(&str) -> f32) -> Looks {
    let best = |choices: Choices| {
        let scored = choices.iter().map(|(phrase, words)| (score(phrase), *words));
        scored.max_by(|a, b| a.0.total_cmp(&b.0)).map_or("", |(_, words)| words)
    };
    let kind = match (score(CHILD) > score(ADULT), score(FEMALE) > score(MALE)) {
        (false, true) => Kind::Woman,
        (false, false) => Kind::Man,
        (true, true) => Kind::Girl,
        (true, false) => Kind::Boy,
    };
    Looks {
        kind,
        hair_colour: best(HAIR_COLOURS),
        skin: best(SKINS),
        glasses: best(GLASSES),
        beard: best(BEARDS),
    }
}

impl Looks {
    /// La personne en quelques mots, pour la consigne : « young girl with
    /// black hair, light skin, wearing glasses ». La coiffure n'y figure pas :
    /// le lecteur d'images la lit mal (essayé : longueur, attachés ou lâchés).
    /// `tied` : cheveux attachés, à dire au modèle, qui les dessine sinon lâchés.
    pub fn described(&self, kind: Kind, tied: bool) -> String {
        let hair = match (self.hair_colour, tied) {
            (BALD, _) | (_, false) => self.hair_colour.to_string(),
            (colour, true) => format!("long {colour} tied back in a ponytail"),
        };
        let mut text = format!("{} with {hair}", kind.word());
        let beard = if kind == Kind::Man { self.beard } else { "" };
        for extra in [self.skin, self.glasses, beard].into_iter().filter(|extra| !extra.is_empty()) {
            text = format!("{text}, {extra}");
        }
        text
    }
}

/// La consigne `template` où `{qui}` est remplacé par la description de la personne.
///
/// Les chevrons sont retirés : le moteur y lit des ordres (`<lora:…>`) qui
/// lui feraient charger d'autres fichiers que ceux du lot.
pub fn instruction(template: &str, who: &str) -> String {
    template.replace(WHO, who).replace(['<', '>'], "")
}

/// Carré `(x, y, côté)` en points, centré sur le visage `face` (cadre
/// `[x, y, largeur, hauteur]` en fractions) ; sans visage, le plus grand carré
/// au centre de l'image.
pub fn frame(width: u32, height: u32, face: Option<[f32; 4]>) -> (u32, u32, u32) {
    let (w, h) = (width as f32, height as f32);
    let largest = w.min(h);
    let Some([x, y, fw, fh]) = face else {
        return (((w - largest) / 2.0) as u32, ((h - largest) / 2.0) as u32, largest as u32);
    };
    let side = ((fw * w).max(fh * h) * MARGIN).min(largest).max(1.0);
    let centre = ((x + fw / 2.0) * w, (y + fh / 2.0) * h + side * RAISE);
    // Le carré reste dans l'image, quitte à décentrer le visage.
    let left = (centre.0 - side / 2.0).clamp(0.0, w - side);
    let top = (centre.1 - side / 2.0).clamp(0.0, h - side);
    (left as u32, top as u32, side as u32)
}

/// Le portrait carré de `picture` autour du visage `face`.
pub fn portrait(picture: &Picture, face: Option<[f32; 4]>) -> Picture {
    let (left, top, side) = frame(picture.width, picture.height, face);
    let side = side.min(picture.width - left).min(picture.height - top);
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for row in top..top + side {
        let start = ((row * picture.width + left) * 4) as usize;
        rgba.extend_from_slice(&picture.rgba[start..start + (side * 4) as usize]);
    }
    Picture { width: side, height: side, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portrait_is_read_trait_by_trait_and_put_into_words() {
        let seen = ["a child", "a woman or a girl", "black hair", "very fair", "wearing eyeglasses", "full beard"];
        let looks = looks(|phrase| if seen.iter().any(|word| phrase.contains(word)) { 1.0 } else { 0.0 });
        assert_eq!(looks.kind, Kind::Girl);
        // Pas de barbe à une fille, quoi qu'en dise le lecteur.
        assert_eq!(looks.described(looks.kind, false), "young girl with black hair, very fair skin, wearing glasses");
        assert!(looks.described(looks.kind, true).starts_with("young girl with long black hair tied back in a ponytail,"));
        assert!(looks.described(Kind::Man, false).ends_with("wearing glasses, with a beard"));
        assert_eq!(instruction("a {qui}.", "woman"), "a woman.");
        assert_eq!(Kind::from_word(Kind::Man.word()), Some(Kind::Man));
        for scene in Scene::ALL {
            assert!(scene.template().contains(WHO), "{scene:?} décrit la personne");
            assert_eq!(Scene::from_word(scene.word()), Some(scene));
        }
    }

    #[test]
    fn without_a_face_the_portrait_is_the_central_square() {
        assert_eq!(frame(300, 200, None), (50, 0, 200));
    }

    #[test]
    fn the_portrait_surrounds_the_face_and_stays_inside_the_picture() {
        // Visage de 100 points au milieu d'une image de 1000 × 1000.
        let (left, top, side) = frame(1000, 1000, Some([0.45, 0.45, 0.1, 0.1]));
        assert_eq!(side, 240);
        assert!(left < 450 && left + side > 550 && top < 450 && top + side > 550);
        // Visage dans un coin : le carré ne déborde pas.
        let (left, top, side) = frame(1000, 600, Some([0.0, 0.0, 0.2, 0.3]));
        assert_eq!((left, top), (0, 0));
        assert!(side <= 600);
    }

    #[test]
    fn the_portrait_is_cut_out_of_the_picture() {
        let picture = Picture { width: 4, height: 2, rgba: (0..32).collect() };
        let cut = portrait(&picture, None);
        assert_eq!((cut.width, cut.height), (2, 2));
        assert_eq!(cut.rgba[..4], [4, 5, 6, 7]);
    }

    #[test]
    fn an_instruction_cannot_carry_orders_to_the_engine() {
        let said = instruction("portrait of {qui}", "a girl <lora:other:1>");
        assert!(!said.contains('<') && !said.contains('>'));
    }
}
