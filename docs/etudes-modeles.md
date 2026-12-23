# Études pour la suite de Photodex

Études menées le 13 décembre 2026 sur les pages sources (Hugging Face, GitHub). Les tailles et licences ont été lues sur les dépôts. **Aucun modèle n'a été téléchargé ni essayé** : les temps de calcul sur processeur sont presque tous inconnus et devront être mesurés dans l'appli.

## Règles communes à toutes les fonctions

- **Liste fermée de modèles.** L'appli ne télécharge que les modèles inscrits dans `src/adapters/models.rs`, chacun à une version précise et avec son empreinte SHA-256, vérifiée après téléchargement. Les serveurs configurables ne sont que des miroirs.
- **Pourquoi pas seulement `onnxmodelzoo`.** Ce dépôt est de confiance, mais il ne contient aucun des modèles utiles ici (vérifié : rien pour la profondeur, la sélection, les visages, SigLIP ; un seul ancien modèle d'agrandissement). Les modèles viennent donc d'autres dépôts de Hugging Face, modèle par modèle.
- **Fenêtre de choix.** Quand une fonction a besoin d'un modèle absent, l'appli proposera ses variantes avec description, taille et durée estimée sur le poste (mesuré au lancement). Le choix restera modifiable dans les réglages. À faire avec la première fonction optionnelle.
- **Licences.** Plusieurs modèles connus sont interdits d'usage commercial. Ils sont écartés ci-dessous pour ne pas bloquer une diffusion future de l'appli.

## 1. Sélectionner une personne ou un objet (détourage)

**Peut-on avoir un détourage parfait, cheveux devant des feuillages ?** Pas avec un seul modèle. Les modèles « à clic » sortent un masque grossier (256 × 256 agrandi) : le contour est juste, mais les cheveux sont coupés net. Il faut un second modèle d'affinage des bords. Avec les deux, le résultat est très bon ; « parfait » sur des mèches fines devant un feuillage reste à juger sur tes photos.

| Rôle | Modèle | Taille | Licence | Dépôt |
|---|---|---|---|---|
| Sélection au clic ou au cadre (défaut) | EdgeTAM | 40 Mo | Apache-2.0 | https://huggingface.co/onnx-community/EdgeTAM-ONNX |
| Sélection, bonne qualité | SAM 2.1 small | 92 à 184 Mo | Apache-2.0 | https://huggingface.co/onnx-community/sam2.1-hiera-small-ONNX |
| Affinage des bords (cheveux) | ViTMatte small | 28 à 104 Mo | MIT / Apache-2.0 | https://huggingface.co/Xenova/vitmatte-small-composition-1k |
| Détourage fin en un clic, sert aussi à « supprimer le fond » | BiRefNet lite | 115 Mo | MIT | https://huggingface.co/onnx-community/BiRefNet_lite-ONNX |
| Repli léger, portraits seulement | MODNet | 7 à 26 Mo | Apache-2.0 | https://huggingface.co/Xenova/modnet |

- Écartés pour leur licence : EdgeSAM, RMBG-1.4 et RMBG-2.0 (non commerciaux).
- EdgeTAM est moins bon au premier clic que SAM 2.1 : prévoir le cadre et des clics correctifs (ajouter / retirer).
- **Fait le 13 décembre 2026** : bouton « Détourer » de la visionneuse, export en PNG transparent à côté de la photo. Mesures sur ce Mac, photo ramenée à 2 560 points :
  - « Sujet principal » (BiRefNet lite fp16, 115 Mo) : 4 à 7 s. Sur six photos de famille, les personnes du premier plan sont isolées proprement, mèches comprises.
  - Clic (EdgeTAM 41 Mo + ViTMatte quantifié 27 Mo) : environ 4 s au premier clic sur une photo, puis 0,7 s par clic. Un clic isole une personne entière parmi plusieurs. ViTMatte complet (104 Mo) : 1,1 s par clic, non retenu.
  - Non essayé : cheveux devant un feuillage, objets autres que des personnes, sélection par cadre.
- À savoir : ONNX Runtime active de lui-même l'accélérateur CoreML sur Mac. Il refuse les entrées vides (le décodeur d'EdgeTAM tourne donc sur le processeur) et peut être plus lent que le processeur : à mesurer pour SigLIP et BiRefNet.

## 2. Parallaxe à partir d'une photo, exportable en HTML

Principe : un modèle estime la profondeur de la photo ; un petit programme d'affichage déplace chaque point selon sa profondeur quand la souris bouge.

| Rôle | Modèle | Taille | Licence | Dépôt |
|---|---|---|---|---|
| Profondeur (défaut) | Depth Anything V2 Small | 50 à 99 Mo | Apache-2.0 | https://huggingface.co/onnx-community/depth-anything-v2-small |
| Alternative à comparer à l'œil | Distill-Any-Depth Small | 29 à 101 Mo | MIT | https://huggingface.co/open-noodle/distill-any-depth-small |
| Bonne qualité | Depth Anything V3 Mono Large | 353 Mo | Apache-2.0 | https://huggingface.co/Jens-Duttke/Depth-Anything-3-MONO-ONNX |
| Comblement des zones révélées (plus tard) | MI-GAN | 28 Mo | MIT | https://huggingface.co/andraniksargsyan/migan |

- **Export recommandé** : un seul fichier HTML autonome contenant la photo, la carte de profondeur (image en gris) et une vingtaine de lignes de WebGL. Poids : la photo plus 30 à 150 Ko. Fonctionne dans tous les navigateurs.
- **Repli** : un WebP animé en boucle, pour les contextes sans JavaScript (messagerie, e-mail).
- **Limite** : au-delà d'un déplacement de 2 à 3 % de la largeur, les bords s'étirent. Le comblement par MI-GAN corrige cela dans une seconde version.
- Écartés pour leur licence : Depth Anything V2 Base et Large, Depth Pro, MoGe, SHARP.
- **Fait le 13 décembre 2026** avec Depth Anything V2 Small : bouton « Parallaxe » de la visionneuse, export en page HTML à côté de la photo. Durées mesurées sur ce Mac pour une photo : variante fp16 (50 Mo) 0,7 s, complète (99 Mo) 1,3 s, quantifiée (27 Mo) 1,4 s ; les trois cartes de profondeur sont visuellement identiques. Page exportée : environ 1,1 Mo. Le WebP animé et le comblement par MI-GAN ne sont pas faits.

## 3. Augmenter la résolution

| Rôle | Modèle | Taille | Licence | Dépôt |
|---|---|---|---|---|
| Léger (défaut), ×4 | Real-ESRGAN general-x4v3 | 5 Mo | BSD-3 | https://huggingface.co/CoderViking/realesr-general-x4v3-onnx |
| Bonne qualité, ×2 et ×4 | RealPLKSR (version darktable) | 30 Mo chacun | MIT | https://huggingface.co/darktable-org/upscale-realplksr-onnx |
| Plus de piqué, ×4 | 4xNomosWebPhoto RealPLKSR | 28 Mo | CC-BY-4.0 (créditer l'auteur) | https://github.com/Phhofm/models/releases/tag/4xNomosWebPhoto_RealPLKSR |

- **Fait le 13 décembre 2026** : bouton « Agrandir… » du panneau de retouche, copie enregistrée à côté de la photo. Mesures sur ce Mac, pour une photo d'un million de points : Real-ESRGAN 7 s, RealPLKSR ×4 37 s, RealPLKSR ×2 70 s. À l'œil, RealPLKSR garde des visages naturels ; Real-ESRGAN est très net mais leur donne un aspect cireux. Limite fixée à 120 millions de points en sortie.
- **Gomme par MI-GAN faite** (option « Intelligente » de la gomme) : 0,3 s par trait, résultat crédible sur herbe et mur là où la gomme simple laisse une traînée.
- Traitement par tuiles avec barre de progression. RealPLKSR est fidèle et n'invente pas de détails, ce qui convient à des photos de famille.
- Ordre de grandeur non mesuré : de une à quinze minutes pour une photo de 12 Mpx en ×4 avec un gros modèle, environ dix fois moins avec le modèle léger.
- Écartés : UltraSharp (non commercial), les modèles à diffusion (plusieurs Go, inutilisables sans carte graphique, inventent des détails).

## 4. Autres retouches par modèle

| Fonction | Modèle | Taille | Licence | Dépôt |
|---|---|---|---|---|
| Gomme sur fond détaillé (remplace le rebouchage simple actuel) | MI-GAN | 28 Mo | MIT | https://huggingface.co/andraniksargsyan/migan |
| Gomme, bonne qualité | LaMa | 93 à 208 Mo | Apache-2.0 | https://huggingface.co/Carve/LaMa-ONNX |
| Débruitage | NAFNet SIDD | 103 à 124 Mo | MIT | https://github.com/darktable-org/darktable-ai/releases |
| Colorisation du noir et blanc | DDColor tiny | 121 Mo | Apache-2.0 | https://huggingface.co/ipsilondev/ddcolor-onnx |
| Artefacts des vieux JPEG | FBCNN | 144 Mo | Apache-2.0 | https://huggingface.co/julienkay/FBCNN-onnx |

- Restauration de visages : à éviter pour l'instant (CodeFormer non commercial, GFPGAN avec des composants non commerciaux).
- Les filtres sans modèle sont déjà dans l'appli : poussières, grain, tons automatiques, ombres, hautes lumières, température, vignettage, netteté.

## 5. Avatar à partir de photos

- **Voie simple** : un petit modèle de stylisation (AnimeGANv2 ou DCT-Net « 3d »), 6 à 9 Mo. Rendu dessin animé en 2D, pas « figurine ». Licences et provenance des fichiers ONNX floues : à clarifier avant usage.
- **Voie bonne qualité** : FLUX.2 klein 4B en édition d'image (Apache-2.0), 5 à 9 Go. Temps relevés : 5 à 40 s sur Mac récent, 48 s sur un bon PC sans carte graphique, plus de 3 minutes sur un portable modeste. Ressemblance non garantie, à tester avant d'investir.
- **Décision à prendre** : en ONNX pur, il faudrait réécrire toute la chaîne de génération. La voie réaliste passe par la bibliothèque `stable-diffusion.cpp` (via `diffusion-rs`), ce qui déroge à la règle « tout ONNX » et ajoute une compilation C++.
- La conservation d'identité classique (FaceID, InstantID) est exclue : pas d'export ONNX, et elle dépend de modèles InsightFace non commerciaux.
- Coût d'intégration : élevé. À faire après les autres.

## 6. Photo vers modèle 3D imprimable

- **Voie simple** : TripoSR (MIT), 0,5 à 1,7 Go, en ONNX (https://huggingface.co/fernandotonon/QtMeshEditor-triposr-onnx). Géométrie grossière, dos inventé. Il faut écrire l'extraction du maillage et l'export STL.
- **Bonne qualité** : TripoSG (MIT), mais 161 s sur une carte graphique de portable, donc très lent sans.
- **Écarté** : Hunyuan3D, dont la licence exclut l'Union européenne.
- Conseil : enchaîner avatar puis 3D (une figurine sur fond uni se convertit mieux qu'une photo brute).
- Coût d'intégration : moyen à élevé.

## Ordre proposé

1. Parallaxe avec export HTML (simple, un seul petit modèle, résultat visible tout de suite). La fenêtre de choix de modèle se construit avec elle.
2. Sélection et détourage, avec affinage des bords.
3. Gomme par MI-GAN, puis agrandissement.
4. Débruitage, colorisation.
5. Avatar et 3D, après décision sur `stable-diffusion.cpp`.

## Qualité du code : ce qui reste à traiter

Une relecture indépendante a été faite. Les défauts menaçant les données sont corrigés (voir l'historique). Restent, par ordre d'intérêt :

- **Annulation de fusion après un recalcul des visages** : le journal des fusions retient des identifiants de visages que le recalcul remplace ; l'annulation peut alors créer une personne vide.
- **Disque débranché pendant le parcours** : des photos peuvent être marquées absentes à tort. Les personnes nommées ne risquent plus d'être fondues, mais leurs photos disparaissent de la grille jusqu'au prochain parcours.
- **Fichier corrompu qui fait planter un décodeur** : l'indexation s'arrête sans bloquer l'appli, mais reprend sur le même fichier au lancement suivant.
- **Index inaccessible au lancement** (déplacé sur un disque externe absent) : l'appli s'arrête au lieu de proposer l'emplacement par défaut.
- **Passage à l'échelle (500 000 photos)** : regroupement des visages quadratique, rechargement complet de la grille pendant l'indexation, bandeau limité à 300 personnes.
- **Recherche** : la première recherche charge un modèle de 1,1 Go (5 s) ; une variante quantifiée du modèle de texte est à essayer. L'indexation SigLIP reste à 19 photos par seconde.
- **Interface** : elle écrit encore directement dans le catalogue pour nommer et fusionner, au lieu de passer par `Library` ; aucun test ne couvre `Library`.
- **Clés étrangères SQLite** non activées : les suppressions en cascade sont faites à la main.

## Avatars (13 décembre 2026)

Deux voies, toutes deux en place.

- **Stylisation rapide** (ONNX, 6 à 9 Mo par style, 0,4 à 1,4 s) : DCT-Net 3D, manga et illustration (Apache-2.0), face paint (MIT), croquis Informative Drawings (MIT). Le 3D est le seul vraiment convaincant. Écartés pour licence non commerciale : AnimeGAN v2 et v3, White-box Cartoonization, VToonify. Réserves de provenance : les ONNX de DCT-Net viennent d'un tiers non documenté ; les données d'entraînement de face paint ne sont pas publiées.
- **Figurine par FLUX.2 klein 4B** (Apache-2.0, 5,1 Go en Q4) : modification d'image à partir du portrait et d'une consigne, 4 passes. Mesuré sur M2 Pro 32 Go : 70 à 77 s par figurine en 768 × 1024, 4,3 Go de mémoire. Moteur stable-diffusion.cpp (étiquette master-1239-786ac39), compilé sans chiffrement réseau et lancé sans accès réseau. Le modèle 9B, meilleur pour la ressemblance, est non commercial.

## Souvenirs d'une personne (22 décembre 2026)

Best-of, grimaces, portrait au fil des ans, calendrier et mosaïque partent de la même note de portrait (`src/domain/portraits.rs`). Aucun modèle nouveau.

- **Netteté, filtre éliminatoire.** La netteté du portrait aligné (112 points) doit atteindre 350. Mesuré sur 2 343 visages, par tranches : de 180 à 260 les portraits sont mous, de 260 à 350 ils sont inégaux, au-dessus de 350 la plupart sont nets. Le seuil garde 35 % des visages ; il a d'abord été de 180, jugé trop bas à l'usage.
- **Expression par SigLIP 2**, lue sur le portrait aligné : l'avance d'une phrase sur son contraire (sourire contre neutre, grimace contre neutre, yeux fermés contre ouverts, face contre profil). Les écarts vont de −0,07 à +0,03. Vérifié à l'œil : les grands sourires sortent en tête, les yeux baissés dépassent +0,025 en « yeux fermés » (seuil 0,01), langue tirée et grimace franche vont de +0,017 à +0,034 en « grimace » (seuil 0,015) quand les visages ordinaires restent négatifs. Une grimace dents serrées (+0,009) passe sous le seuil.
- **Durée** : 137 portraits en 6 s en version livrée, chargement du modèle compris, une seule fois par portrait ; l'expression est gardée dans `face_expressions`. Une lecture interrompue reprend où elle s'était arrêtée. Un portrait resté sans lecture est écarté des sélections.
- **Réglage** : `photodex --portraits <prénom> [grimaces]` affiche la sélection et ce qui a fait chaque note ; `photodex --keepsake <years|calendar|mosaic|send> <prénom> <dossier>` fabrique un souvenir sans fenêtre.
- **Portrait au fil des ans** : page HTML autonome plutôt que vidéo, l'application n'embarquant aucun encodeur vidéo. Les portraits sont redressés sur les yeux à partir de la photo d'origine. L'application montre d'abord les portraits choisis : chacun peut être remplacé par un autre du même mois, ou retiré de la personne s'il montre quelqu'un d'autre. Le calendrier a le même aperçu, mois par mois ; un mois sans portrait reçoit l'un des plus beaux des autres mois.
- **Mosaïque** : 120 × 120 vignettes de 80 points par défaut, soit 9 600 points de côté. L'aperçu laisse changer de portrait, régler le nombre de vignettes par côté (40 à 160) et leur taille (40 à 240 points), dans la limite de 19 200 points de côté. Il annonce la taille du fichier et la mémoire demandée. Mesuré en version livrée, de 1 600 à 19 200 points de côté : 130 Mo plus 10,5 octets par point en mémoire, 0,55 octet par point sur le disque. Soit 3 s, 1,1 Go et 54 Mo à 9 600 points ; 10 s, 4 Go et 188 Mo à 19 200 points. L'aperçu se grossit à la molette ou au pincement : la zone regardée est redessinée avec la taille de vignette choisie, comme le fichier la montrerait. Aperçu, détails et fichier sortent du même plan, donc montrent les mêmes photos.

## Vignette d'une personne (22 décembre 2026)

La vignette est le visage net le plus proche du visage moyen de la personne (empreintes SFace déjà stockées, aucun modèle nouveau). Mesuré sur 14 personnes de 26 à 302 visages : les visages les plus proches de la moyenne (0,82 à 0,94) sont de face ou de trois quarts ; les plus éloignés (0,32 à 0,74) sont des profils, des visages flous ou masqués. Le visage le plus net, pris jusque-là, donnait un profil ou des lunettes de soleil pour 5 personnes sur 20. Le choix est gardé dans `persons.cover` et refait quand la personne gagne un quart de visages.

## Visages refusés, vérifiés, sans nom (23 décembre 2026)

- **Un visage retiré d'une personne compte avec 0,1 de ressemblance en moins** (`REFUSED_DOUBT`), pour le proposer, le rattacher, ou dire que d'autres lui ressemblent. Ces visages, souvent flous, ressemblent un peu à tout le monde. La valeur 0,1 est un choix, à revoir avec plus de corrections.
- **Ses suiveurs aussi.** Au réexamen, les visages partis avec un visage refusé servaient d'exemples au passage suivant. Mesuré sur une personne de 332 visages après deux refus, sur trois lancements : 326, 304, puis 99 visages avant ; 331 à chaque fois maintenant.
- **Cadres emboîtés** : un cadre pris à 80 % dans un autre désigne le même visage (`NESTED`). Le clic va au cadre de devant, le plus petit.
- **Écrans** : « Vérifier les visages… » montre 60 visages d'une personne, les plus éloignés de son visage moyen d'abord. « Visages sans nom… » en montre 300, les plus proches d'une personne nommée d'abord ; un prénom est proposé à partir de 0,55 (voir ci-dessous).

## Où vont les visages après une correction (23 décembre 2026)

Mesuré sur 2 501 visages, avec des erreurs glissées exprès chez deux personnes : 418 erreurs restantes après un ou deux refus. Référence : les groupes existants, sans vérification à l'œil.

- **Chercher parmi toutes les personnes.** Avant, un visage semblable ne pouvait rejoindre que la personne où était parti le visage retiré. Maintenant il va à la plus ressemblante, à 0,6 au moins, avec 0,1 d'avance sur la personne quittée, et sur la deuxième s'il s'agit d'un prénom. Résultat : 370 à 390 erreurs sur 418 vont à la bonne personne, 2 à une mauvaise, et 1 bon visage au plus part à tort.
- **Un groupe sans nom attire à partir de trois visages.** Sans cette règle : 7 mauvaises attributions et 13 bons visages perdus.
- **Seuil propre à chaque visage** : un visage doit ressembler davantage à la personne qu'aux erreurs déjà signalées chez elle, pour y être rattaché ou proposé. Avec 10 % des erreurs signalées, 93 fausses propositions tombent à 22 ; aucune bonne ou presque n'est perdue.
- **Proposer un prénom** : moyenne des trois visages les plus proches, à 0,55. Sur 1 058 visages d'autres personnes : 7 fausses propositions, contre 66 avec le visage moyen à 0,4.
- **Les suiveurs ne servent pas d'exemples** (`faces.followed_to`) tant qu'ils ne sont pas confirmés. Vingt-quatre refus injustes, trois passages chacun : 6 visages partis au plus, tous au premier passage.
- **Au-delà de 12 visages, l'application demande** (`MANY`). Un refus de les déplacer est retenu (`faces.kept_by`).
- **Durée** : réexamen de 46 900 visages en 2,2 s ; propositions pour 33 260 visages sans nom en 1 s.
