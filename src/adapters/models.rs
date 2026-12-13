//! Modèles d'IA sur le disque : inventaire, téléchargement à la demande depuis
//! Hugging Face, suppression. Une fois téléchargés, tout fonctionne hors ligne.

use crate::domain::ports::{ModelPack, ModelState, ModelStore, feature};
use anyhow::{Context as _, Result, bail};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

struct File {
    /// Chemin dans le dossier des modèles.
    path: &'static str,
    /// Chemin sur le serveur, version comprise : le fichier ne change jamais.
    remote: &'static str,
    size: u64,
    /// Empreinte SHA-256 attendue, vérifiée après téléchargement.
    sha256: &'static str,
}

struct Pack {
    id: &'static str,
    title: &'static str,
    purpose: &'static str,
    base: bool,
    /// Fonction à la demande dont ce lot est une variante.
    feature: Option<&'static str>,
    reference_seconds: f32,
    /// Le premier fichier est le principal.
    files: &'static [File],
}

const DEPTH: &str =
    "onnx-community/depth-anything-v2-small/resolve/4472b7362082ad9968fee890ca0f1e5aca36b93d/onnx";

const BIREFNET: &str =
    "onnx-community/BiRefNet_lite-ONNX/resolve/de15b22ba131738a16dff04aab8bdf8dc32e3ac1/onnx";
const EDGETAM: &str =
    "onnx-community/EdgeTAM-ONNX/resolve/9c77c7bff7fd0f3079585fa17af7f730ddc531ed/onnx";
const VITMATTE: &str =
    "Xenova/vitmatte-small-composition-1k/resolve/6bc1297f6140f055a227b6d2cfe8c093281f35d2/onnx";

const DCTNET_3D: &str = "alishba96/dctnet_3d/resolve/a087f57714df0c17814193dafcc8ecb70aeaed4a";
const DCTNET_ANIME: &str = "alishba96/dctnet_anime_h/resolve/35fc0ab4919a29248da21fd4b378ba67fc7d918d";
const DCTNET_HANDDRAWN: &str = "alishba96/dctnet_handdrawn_h/resolve/939c2435e0f398a0e3b2538dd6a4cb1a96fdf5ef";
const FACE_PAINT: &str = "alishba96/cartoon_face_paint_512_v2/resolve/a4baf40899b927a8f9fdee1ab28425cac2fe5958";
const DRAWINGS: &str = "ipsilondev/informative-drawings-onnx/resolve/8b82fc0163faed5e4e2c002c51cfa9cdaddee1cc";
const FLUX: &str = "leejet/FLUX.2-klein-4B-GGUF/resolve/3b1f5a9dc3abb32238b053aeb3d823c30afdacbd";
const QWEN: &str = "unsloth/Qwen3-4B-GGUF/resolve/22c9fc8a8c7700b76a1789366280a6a5a1ad1120";
const FLUX_VAE: &str = "black-forest-labs/FLUX.2-small-decoder/resolve/a3efc24f613ef42d9428af62fdbd6f5fd8856c4a";

const MIGAN: &str = "andraniksargsyan/migan/resolve/406830d0fa60666da0071c342ad2fbc8f30c5c64";
const REALESRGAN: &str =
    "CoderViking/realesr-general-x4v3-onnx/resolve/c6a971706797c7502945a2b4c4274fce4900d4ab";
const REALPLKSR: &str =
    "darktable-org/upscale-realplksr-onnx/resolve/0bb636eeeed5fffd256571c3cc440d9fdf62467e/onnx";

const SIGLIP: &str =
    "onnx-community/siglip2-base-patch32-256-ONNX/resolve/7efccb86b5b6601bfe9e14326e1c11b40b68d44c";

/// Les seuls modèles que l'application accepte de télécharger. Une nouvelle
/// fonction d'IA ajoute le sien ici, avec sa version et son empreinte.
const PACKS: &[Pack] = &[
    Pack {
        id: "faces",
        title: "Visages (YuNet + SFace)",
        purpose: "Repère les visages et reconnaît les personnes.",
        base: true,
        feature: None,
        reference_seconds: 0.04,
        files: &[
            File {
                path: "face_detection_yunet_2023mar.onnx",
                remote: "opencv/face_detection_yunet/resolve/3cc26e7f1014a5ee5d74a42acee58bafc9d0a310/face_detection_yunet_2023mar.onnx",
                size: 232_589,
                sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
            },
            File {
                path: "face_recognition_sface_2021dec.onnx",
                remote: "opencv/face_recognition_sface/resolve/3d7082438a6e4551e840c9b2bb60b71e8da4b524/face_recognition_sface_2021dec.onnx",
                size: 38_696_353,
                sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
            },
        ],
    },
    Pack {
        id: "text",
        title: "Texte dans les photos (PP-OCRv5)",
        purpose: "Lit les panneaux, étiquettes et documents pour les retrouver par la recherche.",
        base: true,
        feature: None,
        reference_seconds: 0.15,
        files: &[
            File {
                path: "ocr/det.onnx",
                remote: "PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/e6f4fa85f00e168c862bc462aebca69eef9b3d3d/inference.onnx",
                size: 4_826_518,
                sha256: "a431985659dc921974177a95adcfbb90fd9e51989a5e04d70d0b75f597b6e61d",
            },
            File {
                path: "ocr/rec_latin.onnx",
                remote: "PaddlePaddle/latin_PP-OCRv5_mobile_rec_onnx/resolve/89d3a50e2c27e2e7cceeab0e944c25c807d5db4f/inference.onnx",
                size: 8_042_023,
                sha256: "7888113072263cb471b93f66dd5e2ad70548dc526fa1ace760d0d973dd121498",
            },
            File {
                path: "ocr/rec_latin.yml",
                remote: "PaddlePaddle/latin_PP-OCRv5_mobile_rec_onnx/resolve/89d3a50e2c27e2e7cceeab0e944c25c807d5db4f/inference.yml",
                size: 6_817,
                sha256: "0bbe984570f597af3638e50bdf2e8276f3ab26a61966096538b3b0d1849f5c84",
            },
        ],
    },
    Pack {
        id: "search",
        title: "Recherche par description (SigLIP 2)",
        purpose: "Retrouve les photos à partir d'une description en français.",
        base: true,
        feature: None,
        reference_seconds: 0.05,
        files: &[
            File {
                path: "siglip2/vision_model.onnx",
                remote: const_format::concatcp!(SIGLIP, "/onnx/vision_model.onnx"),
                size: 378_478_689,
                sha256: "0ddb7507cfcb54c2cd503029949add9dc6586de67164bb69c2c09588cdcc9719",
            },
            File {
                path: "siglip2/text_model.onnx",
                remote: const_format::concatcp!(SIGLIP, "/onnx/text_model.onnx"),
                size: 1_129_469_657,
                sha256: "e8950ceb970ea302be3559055df99af8a1c5e1bf5a25e34d4ed0069340a3c8aa",
            },
            File {
                path: "siglip2/tokenizer.json",
                remote: const_format::concatcp!(SIGLIP, "/tokenizer.json"),
                size: 34_363_039,
                sha256: "cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322",
            },
        ],
    },
    // Profondeur (Depth Anything V2 Small) : trois variantes du même modèle,
    // aux résultats très proches. Durées mesurées sur le poste de référence.
    Pack {
        id: "depth-fp16",
        title: "Profondeur — équilibré (recommandé)",
        purpose: "Estime le relief d'une photo pour l'effet de parallaxe. Le plus rapide des trois.",
        base: false,
        feature: Some(feature::DEPTH),
        reference_seconds: 0.7,
        files: &[File {
            path: "depth/model_fp16.onnx",
            remote: const_format::concatcp!(DEPTH, "/model_fp16.onnx"),
            size: 49_642_442,
            sha256: "2df6223f206b5164e21f664ace61dabeb9bb6a49b8b5a3e00510b4807d0f5b04",
        }],
    },
    Pack {
        id: "depth-quantized",
        title: "Profondeur — léger",
        purpose: "Le même modèle compressé : le plus petit à télécharger, un peu plus lent.",
        base: false,
        feature: Some(feature::DEPTH),
        reference_seconds: 1.4,
        files: &[File {
            path: "depth/model_quantized.onnx",
            remote: const_format::concatcp!(DEPTH, "/model_quantized.onnx"),
            size: 27_258_801,
            sha256: "fcf51f1b230362b28690bb9d1809bf0431f29cad20534e3f589bd7285547f20d",
        }],
    },
    Pack {
        id: "depth-full",
        title: "Profondeur — complet",
        purpose: "Le modèle d'origine, sans compression. Résultat à peine différent des deux autres.",
        base: false,
        feature: Some(feature::DEPTH),
        reference_seconds: 1.3,
        files: &[File {
            path: "depth/model.onnx",
            remote: const_format::concatcp!(DEPTH, "/model.onnx"),
            size: 99_060_839,
            sha256: "afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c",
        }],
    },
    Pack {
        id: "cutout-birefnet",
        title: "Détourage du sujet principal (BiRefNet lite)",
        purpose: "Isole d'un bouton la ou les personnes au premier plan, cheveux compris.",
        base: false,
        feature: Some(feature::CUTOUT),
        reference_seconds: 4.5,
        files: &[File {
            path: "cutout/model_fp16.onnx",
            remote: const_format::concatcp!(BIREFNET, "/model_fp16.onnx"),
            size: 114_538_221,
            sha256: "d39b897ceb16ae654c1731f3dba0cf9b368d9cae74b5a57459b455cc8bfec402",
        }],
    },
    Pack {
        id: "select-edgetam",
        title: "Sélection au clic (EdgeTAM + ViTMatte)",
        purpose: "Isole la personne ou l'objet sur lequel on clique, puis affine ses bords. \
                  La durée vaut pour chaque clic ; le premier clic sur une photo prend quelques secondes.",
        base: false,
        feature: Some(feature::SELECT),
        reference_seconds: 0.8,
        files: &[
            File {
                path: "select/vision_encoder.onnx",
                remote: const_format::concatcp!(EDGETAM, "/vision_encoder.onnx"),
                size: 192_225,
                sha256: "ed068218eba96760fe02d04ce899c449660ac813a088d80ed7f42c8bb01e7cec",
            },
            File {
                path: "select/vision_encoder.onnx_data",
                remote: const_format::concatcp!(EDGETAM, "/vision_encoder.onnx_data"),
                size: 19_532_576,
                sha256: "21e75dba7077dfcb53e8c9a6e99977156f2240ff3f1f9cddc43d66aa1ecb528e",
            },
            File {
                path: "select/prompt_encoder_mask_decoder.onnx",
                remote: const_format::concatcp!(EDGETAM, "/prompt_encoder_mask_decoder.onnx"),
                size: 213_114,
                sha256: "d3668299ec3edf70fbb139ec642b54bf3d4be453fd1b688a6b5938e0856fe546",
            },
            File {
                path: "select/prompt_encoder_mask_decoder.onnx_data",
                remote: const_format::concatcp!(EDGETAM, "/prompt_encoder_mask_decoder.onnx_data"),
                size: 20_958_208,
                sha256: "dfa2125e30d08d388732f20c18fb63ab0f0f590cd270eb307f0c2b65919d1be8",
            },
            File {
                path: "matte/model_quantized.onnx",
                remote: const_format::concatcp!(VITMATTE, "/model_quantized.onnx"),
                size: 27_499_369,
                sha256: "8216103d998864e122333e17d7d346feb1d6558d96bf08695a9838dba4f114e0",
            },
        ],
    },
    Pack {
        id: "erase-migan",
        title: "Gomme intelligente (MI-GAN)",
        purpose: "Rebouche la zone effacée en réinventant ce qui se trouvait derrière : herbe, mur, ciel.",
        base: false,
        feature: Some(feature::ERASE),
        reference_seconds: 0.3,
        files: &[File {
            path: "erase/migan_pipeline_v2.onnx",
            remote: const_format::concatcp!(MIGAN, "/migan_pipeline_v2.onnx"),
            size: 28_079_181,
            sha256: "6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b",
        }],
    },
    // Avatars : un style par lot. Les premiers redessinent le portrait en une
    // seconde ; le dernier le repeint entièrement, bien plus lentement.
    Pack {
        id: "avatar-3d",
        title: "Avatar — dessin animé 3D (recommandé)",
        purpose: "Portrait façon film d'animation : grands yeux, peau lisse. Le plus ressemblant des styles rapides.",
        base: false,
        feature: Some(feature::AVATAR),
        reference_seconds: 0.5,
        files: &[File {
            path: "stylize/dctnet_3d.onnx",
            remote: const_format::concatcp!(DCTNET_3D, "/dctnet_3d.onnx"),
            size: 5_887_534,
            sha256: "21ed9f6a764812556932e6972cf7ee621dafd2970b3ad6cead9a8bae7a1a75b9",
        }],
    },
    Pack {
        id: "avatar-anime",
        title: "Avatar — manga",
        purpose: "Portrait façon dessin animé japonais, aux couleurs douces.",
        base: false,
        feature: Some(feature::AVATAR),
        reference_seconds: 0.5,
        files: &[File {
            path: "stylize/dctnet_anime_h.onnx",
            remote: const_format::concatcp!(DCTNET_ANIME, "/dctnet_anime_h.onnx"),
            size: 5_887_371,
            sha256: "1fc0cb45b268d689c214d52808c97761fa79086d4f6eb9c95d958d903ab389e3",
        }],
    },
    Pack {
        id: "avatar-handdrawn",
        title: "Avatar — illustration",
        purpose: "Portrait façon illustration dessinée à la main, aux contrastes marqués.",
        base: false,
        feature: Some(feature::AVATAR),
        reference_seconds: 0.5,
        files: &[File {
            path: "stylize/dctnet_handdrawn_h.onnx",
            remote: const_format::concatcp!(DCTNET_HANDDRAWN, "/dctnet_handdrawn_h.onnx"),
            size: 5_887_660,
            sha256: "8884b16278bfc9b69ca2cb14bfc0bf81e92e21b42ee09670d2fa63604c3dfe25",
        }],
    },
    Pack {
        id: "avatar-paint",
        title: "Avatar — peinture",
        purpose: "Portrait façon peinture numérique, aux traits adoucis.",
        base: false,
        feature: Some(feature::AVATAR),
        reference_seconds: 1.4,
        files: &[File {
            path: "stylize/face_paint_512_v2_0.onnx",
            remote: const_format::concatcp!(FACE_PAINT, "/face_paint_512_v2_0.onnx"),
            size: 8_594_990,
            sha256: "1381b17ed988e14a1f3cf8954d88073c0884ff4b70128ebe599f0d6021bca63e",
        }],
    },
    Pack {
        id: "avatar-sketch",
        title: "Avatar — croquis",
        purpose: "Portrait au crayon, en noir et blanc.",
        base: false,
        feature: Some(feature::AVATAR),
        reference_seconds: 1.0,
        files: &[File {
            path: "stylize/drawing_opensketch.onnx",
            remote: const_format::concatcp!(DRAWINGS, "/opensketch.onnx"),
            size: 8_602_686,
            sha256: "e4abb6849fc3f3e47ab07dcdc44ee93a7b2b60cb3a841b77c95483633d812cad",
        }],
    },
    Pack {
        id: "avatar-figurine",
        title: "Avatar — figurine (FLUX.2 klein)",
        purpose: "Repeint la personne en figurine de collection. De loin le plus beau rendu, mais lent, \
                  très gros à télécharger, et la ressemblance varie : chaque essai donne une autre proposition.",
        base: false,
        feature: Some(feature::AVATAR),
        reference_seconds: 60.0,
        files: &[
            File {
                path: "avatar/flux-2-klein-4b-Q4_0.gguf",
                remote: const_format::concatcp!(FLUX, "/flux-2-klein-4b-Q4_0.gguf"),
                size: 2_460_378_560,
                sha256: "d1023499ef3f2f82ff7c50e6778495195c1b6cc34835741778868428111f9ff4",
            },
            File {
                path: "avatar/Qwen3-4B-Q4_0.gguf",
                remote: const_format::concatcp!(QWEN, "/Qwen3-4B-Q4_0.gguf"),
                size: 2_375_773_472,
                sha256: "92f4a83cdfe691b216a949f915e47f35f0ed85b833aa03490c719160ac5cdf7a",
            },
            File {
                path: "avatar/full_encoder_small_decoder.safetensors",
                remote: const_format::concatcp!(FLUX_VAE, "/full_encoder_small_decoder.safetensors"),
                size: 249_519_092,
                sha256: "ea4273f02d1fafbf8e1d1c2cf6018ed8748652eb0bf34f2dd91171f16f15ab62",
            },
        ],
    },
    // Agrandissement. Les durées valent pour une photo d'un million de points
    // (1 200 × 800) ; elles sont proportionnelles à la taille de la photo.
    Pack {
        id: "upscale-x4",
        title: "Agrandir ×4 — fidèle (recommandé)",
        purpose: "Quatre fois plus de points de chaque côté, sans inventer de détails : les visages \
                  restent naturels. Durée pour une photo d'un million de points (1 200 × 800).",
        base: false,
        feature: Some(feature::UPSCALE),
        reference_seconds: 37.0,
        files: &[File {
            path: "upscale/model_x4.onnx",
            remote: const_format::concatcp!(REALPLKSR, "/model_x4.onnx"),
            size: 29_711_010,
            sha256: "8ce692652494e2e5c31e1f7c7ab61eb084e9a450cde727a374f5d6746cfe054b",
        }],
    },
    Pack {
        id: "upscale-x2",
        title: "Agrandir ×2 — fidèle",
        purpose: "Deux fois plus de points de chaque côté, pour une photo déjà grande. \
                  Durée pour une photo d'un million de points (1 200 × 800).",
        base: false,
        feature: Some(feature::UPSCALE),
        reference_seconds: 70.0,
        files: &[File {
            path: "upscale/model_x2.onnx",
            remote: const_format::concatcp!(REALPLKSR, "/model_x2.onnx"),
            size: 29_627_920,
            sha256: "d7abb65092f3808d3aa255ffdab42b1d672883915d90adbdd321204168b9f293",
        }],
    },
    Pack {
        id: "upscale-fast",
        title: "Agrandir ×4 — rapide",
        purpose: "Cinq fois plus rapide et très net, mais lisse la peau : les visages prennent un \
                  aspect cireux. Durée pour une photo d'un million de points (1 200 × 800).",
        base: false,
        feature: Some(feature::UPSCALE),
        reference_seconds: 7.0,
        files: &[File {
            path: "upscale/realesr-general-x4v3.onnx",
            remote: const_format::concatcp!(REALESRGAN, "/realesr-general-x4v3.onnx"),
            size: 4_866_417,
            sha256: "1940a93ee08283a0a7286183186357b1688fe9fa8ede74604b424586aaddf112",
        }],
    },
];

/// Au-delà de cette taille, un lot n'est pas livré avec l'application : il
/// reste à télécharger à la demande.
const SHIPPED_LIMIT: u64 = 1_600_000_000;

/// Fichiers de modèles à livrer avec l'application, relatifs au dossier des modèles.
pub fn shipped_files() -> Vec<&'static str> {
    let light = |pack: &&Pack| pack.files.iter().map(|file| file.size).sum::<u64>() < SHIPPED_LIMIT;
    PACKS.iter().filter(light).flat_map(|pack| pack.files).map(|file| file.path).collect()
}

#[derive(Clone)]
enum Transfer {
    Running(u64),
    Failed(String),
}

pub struct LocalModels {
    dir: PathBuf,
    /// Téléchargements en cours ou échoués, par lot.
    transfers: Mutex<HashMap<&'static str, Transfer>>,
    /// Serveurs où chercher les fichiers, dans l'ordre d'essai.
    sources: Mutex<Vec<String>>,
}

impl LocalModels {
    pub fn new(dir: PathBuf, sources: Vec<String>) -> Self {
        Self { dir, transfers: Mutex::new(HashMap::new()), sources: Mutex::new(sources) }
    }

    fn pack(id: &str) -> Result<&'static Pack> {
        PACKS.iter().find(|pack| pack.id == id).with_context(|| format!("modèle inconnu : {id}"))
    }

    fn installed(&self, pack: &Pack) -> bool {
        pack.files.iter().all(|file| {
            std::fs::metadata(self.dir.join(file.path)).is_ok_and(|meta| meta.len() == file.size)
        })
    }

    /// Installe, sans téléchargement, les modèles livrés avec l'application
    /// dans `shipped`. Seuls les fichiers de la liste sont repris, et
    /// seulement si leur empreinte est la bonne.
    pub fn adopt(&self, shipped: &Path) {
        for file in PACKS.iter().flat_map(|pack| pack.files) {
            let (source, target) = (shipped.join(file.path), self.dir.join(file.path));
            let sized = |path: &Path| std::fs::metadata(path).is_ok_and(|meta| meta.len() == file.size);
            if sized(&target) || !sized(&source) {
                continue;
            }
            if let Err(err) = Self::adopt_file(&source, &target, file.sha256) {
                eprintln!("modèle livré {} : {err:#}", file.path);
            }
        }
    }

    /// Empreinte SHA-256 du fichier, en hexadécimal.
    fn digest(path: &Path) -> Result<String> {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        let (mut reader, mut buffer) = (std::fs::File::open(path)?, vec![0u8; 1 << 20]);
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
    }

    /// Écarte, avant tout usage, les fichiers de modèles présents dont
    /// l'empreinte n'est pas celle de la liste : copiés à la main, livrés à
    /// côté de l'exécutable ou altérés depuis. Un fichier écarté est renommé
    /// (`.refuse`) et sera téléchargé de nouveau.
    ///
    /// Calculer l'empreinte de plusieurs gigaoctets prend des secondes :
    /// `record` retient les fichiers déjà contrôlés, reconnus à leur taille
    /// et à leur date. Rend les fichiers écartés.
    pub fn verify(&self, record: &Path) -> Vec<&'static str> {
        let known = std::fs::read_to_string(record).unwrap_or_default();
        let (mut lines, mut refused) = (Vec::new(), Vec::new());
        for file in PACKS.iter().flat_map(|pack| pack.files) {
            let path = self.dir.join(file.path);
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if meta.len() != file.size {
                // Incomplet ou étranger : jamais chargé, le téléchargement le remplacera.
                continue;
            }
            let modified = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
            let line = format!("{}\t{}\t{}\t{}", file.path, file.size, modified.map_or(0, |time| time.as_nanos()), file.sha256);
            if known.lines().any(|seen| seen == line) {
                lines.push(line);
                continue;
            }
            match Self::digest(&path) {
                Ok(digest) if digest == file.sha256 => lines.push(line),
                checked => {
                    let reason = checked.map_or_else(|err| format!("{err:#}"), |_| "empreinte inattendue".to_string());
                    eprintln!("modèle {} écarté : {reason}", file.path);
                    let _ = std::fs::rename(&path, path.with_extension("refuse"));
                    refused.push(file.path);
                }
            }
        }
        if let Err(err) = std::fs::write(record, lines.join("\n") + "\n") {
            eprintln!("registre des modèles vérifiés : {err:#}");
        }
        refused
    }

    fn adopt_file(source: &Path, target: &Path, sha256: &str) -> Result<()> {
        if Self::digest(source)? != sha256 {
            bail!("empreinte inattendue, fichier refusé");
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Copier à côté puis renommer : jamais de modèle tronqué à la place du bon.
        let partial = target.with_extension("part");
        std::fs::copy(source, &partial)?;
        Ok(std::fs::rename(&partial, target)?)
    }

    /// Télécharge les fichiers manquants du lot, l'un après l'autre.
    fn fetch(&self, pack: &'static Pack) -> Result<()> {
        let mut done = 0u64;
        for file in pack.files {
            let target = self.dir.join(file.path);
            if std::fs::metadata(&target).is_ok_and(|meta| meta.len() == file.size) {
                done += file.size;
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // Chaque serveur est essayé à son tour ; le premier fichier conforme gagne.
            let sources = self.sources.lock().unwrap().clone();
            let mut last_error = anyhow::anyhow!("aucun serveur de modèles n'est configuré");
            let before = done;
            let partial = target.with_extension("part");
            let mut fetched = false;
            for source in &sources {
                done = before;
                let url = format!("{}/{}", source.trim_end_matches('/'), file.remote);
                match self.fetch_file(pack, file, &url, &partial, &mut done) {
                    Ok(()) => {
                        fetched = true;
                        break;
                    }
                    Err(err) => {
                        let _ = std::fs::remove_file(&partial);
                        last_error = err.context(format!("depuis {source}"));
                    }
                }
            }
            if !fetched {
                return Err(last_error);
            }
            std::fs::rename(&partial, &target)?;
        }
        Ok(())
    }
}

impl LocalModels {
    /// Télécharge un fichier dans `partial` et vérifie taille et empreinte.
    /// Écrire à côté puis renommer : un téléchargement interrompu ne laisse
    /// jamais un modèle tronqué à la place du bon.
    fn fetch_file(
        &self,
        pack: &'static Pack,
        file: &File,
        url: &str,
        partial: &std::path::Path,
        done: &mut u64,
    ) -> Result<()> {
        use sha2::Digest;
        // Sans délai, une connexion figée bloquerait le téléchargement à jamais.
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(20))
            .timeout_read(std::time::Duration::from_secs(60))
            .build();
        let mut reader = agent.get(url).call()?.into_reader();
        let mut writer = std::io::BufWriter::new(std::fs::File::create(partial)?);
        let mut hasher = sha2::Sha256::new();
        let mut buffer = vec![0u8; 1 << 16];
        let mut received = 0u64;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            received += read as u64;
            // Un serveur qui envoie plus que prévu n'est pas le bon fichier.
            if received > file.size {
                bail!("{} : fichier plus gros que prévu", file.path);
            }
            hasher.update(&buffer[..read]);
            writer.write_all(&buffer[..read])?;
            *done += read as u64;
            self.transfers.lock().unwrap().insert(pack.id, Transfer::Running(*done));
        }
        writer.flush()?;
        if received != file.size {
            bail!("{} : {received} octets reçus au lieu de {}", file.path, file.size);
        }
        let digest: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if digest != file.sha256 {
            bail!("{} : empreinte inattendue, fichier refusé", file.path);
        }
        Ok(())
    }
}

impl ModelStore for LocalModels {
    fn set_sources(&self, sources: Vec<String>) {
        *self.sources.lock().unwrap() = sources;
    }

    fn packs(&self) -> Vec<ModelPack> {
        let transfers = self.transfers.lock().unwrap();
        PACKS
            .iter()
            .map(|pack| {
                let size = pack.files.iter().map(|file| file.size).sum::<u64>();
                let state = match transfers.get(pack.id) {
                    Some(Transfer::Running(done)) => {
                        ModelState::Downloading(*done as f32 / size as f32)
                    }
                    Some(Transfer::Failed(reason)) => ModelState::Failed(reason.clone()),
                    None if self.installed(pack) => ModelState::Installed,
                    None => ModelState::Missing,
                };
                ModelPack {
                    id: pack.id,
                    title: pack.title,
                    purpose: pack.purpose,
                    base: pack.base,
                    feature: pack.feature,
                    local: pack.files.iter().map(|file| file.path).collect(),
                    size,
                    reference_seconds: pack.reference_seconds,
                    files: pack.files.iter().map(|file| file.remote).collect(),
                    state,
                }
            })
            .collect()
    }

    fn download(&self, id: &str) -> Result<()> {
        let pack = Self::pack(id)?;
        {
            let mut transfers = self.transfers.lock().unwrap();
            if matches!(transfers.get(pack.id), Some(Transfer::Running(_))) {
                return Ok(());
            }
            transfers.insert(pack.id, Transfer::Running(0));
        }
        let result = self.fetch(pack);
        let mut transfers = self.transfers.lock().unwrap();
        match &result {
            Ok(()) => transfers.remove(pack.id),
            Err(err) => transfers.insert(pack.id, Transfer::Failed(format!("{err:#}"))),
        };
        result
    }

    fn delete(&self, id: &str) -> Result<()> {
        let pack = Self::pack(id)?;
        for file in pack.files {
            match std::fs::remove_file(self.dir.join(file.path)) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
                _ => {}
            }
        }
        self.transfers.lock().unwrap().remove(pack.id);
        Ok(())
    }
}

#[cfg(test)]
mod smoke {
    use super::*;

    #[test]
    fn a_model_with_the_right_name_and_size_but_other_content_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("photodex-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = PACKS.iter().flat_map(|pack| pack.files).min_by_key(|file| file.size).unwrap();
        let path = dir.join("models").join(file.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0u8; file.size as usize]).unwrap();
        let store = LocalModels::new(dir.join("models"), Vec::new());
        assert_eq!(store.verify(&dir.join("vus.txt")), [file.path]);
        assert!(!path.exists() && path.with_extension("refuse").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Essai manuel : télécharge le lot « visages » (39 Mo) puis le supprime.
    /// `PHOTODEX_OUT=dossier cargo test --release downloads_and_deletes -- --ignored --nocapture`
    #[test]
    #[ignore = "télécharge 39 Mo"]
    fn downloads_and_deletes_a_pack() {
        let out = PathBuf::from(std::env::var("PHOTODEX_OUT").unwrap());
        // Un serveur injoignable d'abord : le suivant doit prendre le relais.
        let sources = ["https://localhost:9", "https://huggingface.co"].map(str::to_string).to_vec();
        let store = LocalModels::new(out, sources);
        let state = |store: &LocalModels| store.packs().remove(0).state;
        assert_eq!(state(&store), ModelState::Missing);
        store.download("faces").unwrap();
        assert_eq!(state(&store), ModelState::Installed);
        store.delete("faces").unwrap();
        assert_eq!(state(&store), ModelState::Missing);
    }
}
