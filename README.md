# Photodex

Gestionnaire local de photos et de vidéos, pour Mac et PC. Tout se passe sur le
poste : l'indexation, la recherche, la reconnaissance des personnes et les
fonctions d'IA (détourage, parallaxe, gomme, agrandissement, avatars). Aucune
photo ne quitte la machine.

## Ce qu'il faut livrer

Un livrable, c'est un dossier (ou `Photodex.app` sur Mac) qui contient trois choses :

| Élément | Où | Taille | Rôle |
|---|---|---|---|
| L'application | `photodex` / `photodex.exe` | 56 Mo | Tout, sauf la figurine. ONNX Runtime est lié dedans. |
| Le moteur des avatars | `engines/sd-cli` (`.exe` sous Windows) | 62 Mo | Fait tourner FLUX pour l'avatar « figurine ». |
| Les modèles livrés | `models/` (Mac : `Contents/Resources/models/`) | 2,1 Go | Tous les modèles sauf FLUX. |

Au premier lancement, l'application installe les modèles livrés dans son
dossier de données, après avoir vérifié l'empreinte de chacun. Un livrable sans
dossier `models` fonctionne aussi : les modèles de base sont alors téléchargés
d'office, les autres à la demande.

### Ce qui n'est pas livré

Le modèle **FLUX.2 klein** de l'avatar « figurine » pèse 5,1 Go : il se
télécharge à la demande, la première fois qu'on choisit ce style. La règle est
dans `src/adapters/models.rs` : un lot de plus de 1,6 Go n'est pas livré. Pour
tout livrer, il suffit de relever `SHIPPED_LIMIT`.

### La liste des modèles

L'application ne peut télécharger que les fichiers de la liste écrite dans
`src/adapters/models.rs`, chacun à une révision figée et vérifié par son
empreinte SHA-256. `photodex --shipped-models` affiche ceux qui sont livrés.

| Fonction | Modèles | Livré |
|---|---|---|
| Recherche par texte | SigLIP 2 | oui |
| Personnes | YuNet, SFace | oui |
| Texte dans les photos | PP-OCRv5 (repérage, lecture de l'alphabet latin) | oui |
| Parallaxe | Depth Anything V2 (3 variantes) | oui |
| Détourage | BiRefNet, EdgeTAM, ViTMatte | oui |
| Gomme intelligente | MI-GAN | oui |
| Agrandissement | RealPLKSR ×2 et ×4, Real-ESRGAN | oui |
| Avatars rapides | DCT-Net (3D, manga, illustration), face paint, croquis | oui |
| Avatars peints (figurine, pâte à modeler, briques, peluche, BD, caricature, huile, film d'animation) | FLUX.2 klein 4B, Qwen3 4B, décodeur FLUX.2 | non, à la demande |
| Avatars instantanés (pixel art, pop art, affiche) | aucun modèle | — |

## Fabriquer le livrable Mac

Prérequis : Rust, les outils en ligne de commande Xcode, `cmake`.

```sh
scripts/build-engine.sh      # compile le moteur des avatars, une fois
scripts/package-mac.sh       # fabrique dist/Photodex.app
```

Les modèles sont pris dans `~/.photodex/models` : il faut donc avoir utilisé
l'application une fois sur ce poste. La signature est locale ; pour distribuer
à d'autres Mac, il faut signer avec un certificat Apple Developer et notariser.

## Fabriquer le livrable PC

À faire sur un PC Windows 10 ou 11 (64 bits). Prérequis, à installer une fois :

- Rust, par <https://rustup.rs>, avec la chaîne MSVC proposée par défaut ;
- Visual Studio Build Tools, charge « Développement Desktop en C++ » ;
- Git pour Windows.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
```

Le résultat est dans `dist\Photodex`. Pour y joindre les modèles, copier au
préalable le dossier `models` d'un poste équipé dans
`%USERPROFILE%\.photodex\models`.

**État du portage Windows.** Le code est écrit pour les deux systèmes, mais
n'a encore jamais été compilé ni lancé sous Windows : attendre des corrections
au premier essai. Deux points connus :

- Le moteur des avatars est privé de réseau par le bac à sable de macOS. Sous
  Windows, il n'y a pas encore d'équivalent : il est seulement compilé sans
  chiffrement réseau.
- Le moteur y est compilé pour le processeur seul ; la figurine sera lente
  (plusieurs minutes). Une carte graphique demande `-DSD_VULKAN=ON` ou
  `-DSD_CUDA=ON` dans le script.

## Sécurité

- Les modèles sont des fichiers de poids (ONNX, GGUF, safetensors), pas des
  programmes. Les formats capables d'embarquer du code sont exclus.
- Le seul trafic réseau de l'application est le téléchargement des modèles de
  la liste.
- Le moteur des avatars est le seul programme tiers lancé. Il est compilé
  depuis les sources à une version figée, sans chiffrement réseau, et lancé
  sur Mac dans un bac à sable qui lui interdit tout accès réseau et toute
  écriture hors des dossiers temporaires : il ne peut pas toucher aux photos.
- À chaque lancement, l'empreinte des modèles installés est revérifiée (une
  seule fois par fichier inchangé) ; un fichier qui ne correspond pas est mis
  de côté et n'est jamais chargé.
- Les photos originales ne sont jamais modifiées : retouches, détourages,
  agrandissements et avatars sont enregistrés en copie, à côté de l'original.
  La suppression envoie les fichiers à la corbeille du système.

## Fabrication automatique

À chaque envoi sur GitHub, `.github/workflows/build.yml` lance les tests puis
fabrique les deux livrables (Mac Apple Silicon et PC Windows), proposés en
téléchargement sur la page de l'exécution.

## Développer

```sh
cargo run --release          # lance l'application
cargo test                   # tests
```

Architecture hexagonale : `src/domain` (règles, sans dépendance), `src/app.rs`
et `src/app/` (cas d'usage), `src/adapters` (fichiers, base SQLite, modèles), `src/ui`
(interface GPUI). Les études de modèles et les mesures sont dans
`docs/etudes-modeles.md`.
