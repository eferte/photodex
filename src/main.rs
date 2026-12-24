//! Racine de composition : c'est ici, et seulement ici, que les adaptateurs
//! sont choisis et branchés sur le cœur.

// Sans cela, Windows ouvre un terminal à côté de la fenêtre.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod adapters;
mod app;
mod domain;
mod ui;

use adapters::{
    exif::ExifDate,
    faces::FaceAnalyzer,
    fs::LocalFiles,
    imaging::LocalImages,
    models::LocalModels,
    prefs::FilePreferences,
    siglip::{SiglipImages, SiglipText},
    sqlite::SqliteCatalog,
    thumbnail::Thumbnailer,
};
use domain::ports::{Analyzer, Catalog, Preferences};
use gpui::{
    App, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions, actions,
    prelude::*, px, size,
};
use std::path::PathBuf;

actions!(photodex, [Quit]);

/// Dossier de données : `$PHOTODEX_HOME`, sinon `~/.photodex` (`%USERPROFILE%`
/// sous Windows). Il contient `photodex.db` et `models/`.
fn data_dir() -> PathBuf {
    let dir = std::env::var_os("PHOTODEX_HOME").map_or_else(
        || {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
            home.map_or_else(|| PathBuf::from("."), PathBuf::from).join(".photodex")
        },
        PathBuf::from,
    );
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn report(result: anyhow::Result<()>) {
    if let Err(err) = result {
        eprintln!("erreur : {err:#}");
        std::process::exit(1);
    }
}

/// Outil de réglage : ce que les noms et les corrections de l'utilisateur
/// disent des seuils du regroupement des visages.
fn print_faces(library: &app::Library) -> anyhow::Result<()> {
    use domain::faces::{SAME_GROUP, SAME_PERSON};
    let faces = library.face_report()?;
    println!("Seuils en service : rattachement {SAME_PERSON:.2}, fusion automatique {SAME_GROUP:.2}.");
    println!();
    println!("Personnes nommées aux visages moyens les plus proches (fusion automatique à partir de {SAME_GROUP:.2}) :");
    for (first, second, score) in &faces.nearest {
        println!("  {score:.2}  {first} / {second}");
    }
    println!();
    println!(
        "Corrections : visages retirés d'une personne : {}, dont comparables : {} ; visages confirmés comparables : {}.",
        faces.refusals,
        faces.refused.len(),
        faces.confirmed.len()
    );
    if faces.refused.is_empty() || faces.confirmed.is_empty() {
        println!("Pas assez de corrections pour juger le seuil de rattachement. Dans la visionneuse, pour une");
        println!("même personne : retirez quelques faux visages, et confirmez au moins trois vrais (clic sur le");
        println!("visage, puis Entrée sur son nom).");
        return Ok(());
    }
    println!("  seuil   faux acceptés   vrais gardés");
    for step in 8..=16 {
        let threshold = step as f32 * 0.05;
        let above = |scores: &[f32]| scores.iter().filter(|score| **score >= threshold).count();
        println!(
            "  {threshold:.2}    {:>5} / {:<5}   {:>5} / {}",
            above(&faces.refused),
            faces.refused.len(),
            above(&faces.confirmed),
            faces.confirmed.len()
        );
    }
    Ok(())
}

/// Personne désignée par son prénom, ou par son numéro si elle n'en a pas.
fn person_called(library: &app::Library, name: &str) -> anyhow::Result<domain::Person> {
    let people = library.catalog()?.people(false)?;
    let found = people.into_iter().find(|person| person.name.as_deref() == Some(name) || person.id.to_string() == name);
    found.ok_or_else(|| anyhow::anyhow!("personne inconnue : {name}"))
}

fn make_keepsake(library: &app::Library, args: &[String]) -> anyhow::Result<()> {
    let [kind, name, folder, shape @ ..] = args else {
        anyhow::bail!("attendu : <years|calendar|mosaic|send> <prénom> <dossier> [vignettes par côté] [points par vignette]")
    };
    let (person, folder) = (person_called(library, name)?.id, std::path::Path::new(folder));
    let started = std::time::Instant::now();
    match kind.as_str() {
        "years" => {
            let faces: Vec<_> = library.years_choices(person)?.iter().filter_map(|period| Some(period.first()?.face)).collect();
            println!("{}", library.export_years(person, &faces, folder)?.display())
        }
        "calendar" => {
            let faces: Vec<_> = library.calendar_choices(person)?.iter().map(|month| Some(month.first()?.face)).collect();
            println!("{}", library.export_calendar(person, 2027, &faces, folder)?.display())
        }
        "mosaic" => {
            let face = library.mosaic_choices(person)?.concat().first().map(|choice| choice.face);
            let face = face.ok_or_else(|| anyhow::anyhow!("aucun portrait"))?;
            let mut made = app::MosaicShape::default();
            if let [cols, side] = shape {
                made = app::MosaicShape { cols: cols.parse()?, side: side.parse()? };
            }
            let (draft, _) = library.mosaic_draft(person, face, made.cols)?;
            println!("{}", library.export_mosaic(&draft, made.side, folder)?.display())
        }
        "send" => println!("{:?}", library.send_photos(person, &library.catalog()?.media_ids(Some(person))?, folder)?),
        other => anyhow::bail!("souvenir inconnu : {other}"),
    }
    eprintln!("en {:.1?}", started.elapsed());
    Ok(())
}

/// Outil de réglage : la sélection de portraits d'une personne, avec ce qui a fait chaque note.
fn print_portraits(library: &app::Library, name: &str, grimaces: bool) -> anyhow::Result<()> {
    use domain::portraits::Mood;
    let catalog = library.catalog()?;
    let person = person_called(library, name)?;
    let mood = if grimaces { Mood::Grimaces } else { Mood::Smiles };
    let started = std::time::Instant::now();
    let chosen = library.best_of(person.id, mood)?;
    let portraits = catalog.portraits(person.id)?;
    let sharp = portraits.iter().filter(|portrait| portrait.is_sharp()).count();
    eprintln!("{} portraits, {sharp} assez nets, {} retenus, en {:.1?}", portraits.len(), chosen.len(), started.elapsed());
    println!("  note  netteté sourire grimace  yeux  regard  date        fichier");
    for media in chosen {
        let Some(portrait) = portraits.iter().find(|portrait| portrait.media == media) else { continue };
        let seen = portrait.expression;
        let part = |read: fn(&domain::portraits::Expression) -> f32| seen.as_ref().map_or(0.0, read);
        println!(
            "{:6.2} {:8.0} {:+7.3} {:+7.3} {:+6.3} {:+7.3}  {}  {}",
            portrait.grade(mood).unwrap_or(0.0),
            portrait.sharpness,
            part(|seen| seen.smile),
            part(|seen| seen.grimace),
            part(|seen| seen.blink),
            part(|seen| seen.gaze),
            &portrait.taken_at[..10.min(portrait.taken_at.len())],
            catalog.media_path(media)?.display()
        );
    }
    Ok(())
}

fn print_search(library: &app::Library, query: &str) -> anyhow::Result<()> {
    let catalog = library.catalog()?;
    let found = library.search(query)?;
    eprintln!("{} résultats", found.len());
    for id in found.into_iter().take(20) {
        println!("{}", catalog.media_path(id)?.display());
    }
    Ok(())
}

/// Où chercher les moteurs externes : livrés à côté de l'exécutable, sinon
/// dans le dossier de données.
fn engines_dirs(data_dir: &std::path::Path) -> Vec<PathBuf> {
    beside_exe(&["engines"]).into_iter().chain([data_dir.join("engines")]).collect()
}

/// Dossiers `names` existants, cherchés à partir du dossier de l'exécutable.
fn beside_exe(names: &[&str]) -> Vec<PathBuf> {
    let Some(dir) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_path_buf())) else {
        return Vec::new();
    };
    names.iter().map(|name| dir.join(name)).filter(|path| path.is_dir()).collect()
}

/// Un dossier donné en relatif vaut pour le dossier courant de ce lancement seulement.
fn absolute(path: &String) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path))
}

/// Lancé depuis un terminal, l'exe sans console écrit dans celle du terminal :
/// les commandes comme `--index` y affichent leurs résultats.
#[cfg(windows)]
fn borrow_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: appel sans pointeur ; un échec (pas de terminal parent) est sans effet.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS).ok() };
}

/// Dit pourquoi l'application ne démarre pas : sans console, une erreur écrite resterait invisible.
fn alert(message: &str) {
    eprintln!("{message}");
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::HSTRING;
        // SAFETY: les deux chaînes vivent jusqu'au retour de l'appel.
        unsafe { MessageBoxW(None, &HSTRING::from(message), &HSTRING::from("Photodex"), MB_OK | MB_ICONERROR) };
    }
    #[cfg(target_os = "macos")]
    {
        let quoted = message.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display alert \"Photodex\" message \"{quoted}\" as critical");
        let _ = std::process::Command::new("osascript").args(["-e", &script]).status();
    }
}

fn main() {
    #[cfg(windows)]
    borrow_console();
    let data_dir = data_dir();
    // Les analyseurs tournent dans cet ordre ; en ajouter un = une ligne ici.
    let mut analyzers: Vec<Box<dyn Analyzer>> = vec![Box::new(Thumbnailer), Box::new(ExifDate), Box::new(adapters::quality::Quality), Box::new(adapters::exif::ExifPlace)];
    let preferences = FilePreferences::new(data_dir.clone());
    let locations = preferences.locations();
    // Les modèles absents sont téléchargés au lancement ; d'ici là, les
    // analyseurs qui en dépendent attendent.
    let models = locations.models.clone();
    // Les modèles livrés avec l'application s'installent sans téléchargement.
    let store = LocalModels::new(models.clone(), preferences.model_sources());
    for shipped in beside_exe(&["models", "../Resources/models"]) {
        store.adopt(&shipped);
    }
    // Aucun modèle n'est chargé sans que son empreinte ait été contrôlée.
    store.verify(&data_dir.join("modeles-verifies.txt"));
    let faces = FaceAnalyzer::new(&models);
    analyzers.push(Box::new(SiglipImages::new(&models)));
    analyzers.push(Box::new(faces.clone()));
    analyzers.push(Box::new(adapters::ocr::TextReader::new(&models)));
    let db_path = locations.index;
    let index = db_path.clone();
    let library = app::Library::new(
        Box::new(move || Ok(Box::new(SqliteCatalog::open(&db_path)?) as Box<dyn Catalog>)),
        Box::new(LocalFiles),
        Box::new(LocalImages),
        app::Readers {
            analyzers,
            text_encoder: Some(Box::new(SiglipText::new(&models))),
            image_encoder: Some(Box::new(SiglipImages::new(&models))),
            face_reader: Some(Box::new(faces)),
        },
        app::Studio {
            depth: Box::new(adapters::depth::DepthAnything::new(&models)),
            cutter: Box::new(adapters::cutout::BiRefNet::new(&models)),
            picker: Box::new(adapters::select::ClickSelector::new(&models)),
            upscaler: Box::new(adapters::upscale::TiledUpscaler::new(&models)),
            inpainter: Box::new(adapters::erase::MiGan::new(&models)),
            stylizer: Box::new(adapters::stylize::Stylizers::new(&models)),
            painter: Box::new(adapters::paint::SdCli::new(&models, &engines_dirs(&data_dir))),
        },
        Box::new(store),
        Box::new(preferences),
    );
    // Sans fenêtre : `photodex --index [dossier...]` indexe puis rend la main,
    // `photodex --search <texte>` affiche les meilleurs résultats.
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--shipped-models") => {
            // Pour les scripts de livraison : les modèles à joindre à l'application.
            for file in adapters::models::shipped_files() {
                println!("{file}");
            }
            return;
        }
        Some("--index") => {
            let roots = args[1..].iter().map(absolute).collect();
            return report(
                library.fetch_base_models_blocking().and_then(|()| library.index_blocking(roots)),
            );
        }
        Some("--scores") => {
            // Outil de réglage : proximités à quelques rangs, pour chaque description.
            for query in &args[1..] {
                match library.search_scores(query) {
                    Ok(scores) => {
                        let at = |rank: usize| scores.get(rank).map_or(0.0, |(score, _)| *score);
                        println!(
                            "{query:28} 1:{:.3} 5:{:.3} 20:{:.3} 50:{:.3} 100:{:.3} 300:{:.3} médiane:{:.3}",
                            at(0), at(4), at(19), at(49), at(99), at(299), at(scores.len() / 2)
                        );
                    }
                    Err(err) => eprintln!("{err:#}"),
                }
            }
            return;
        }
        Some("--portraits") => {
            // Outil de réglage : `--portraits <prénom> [grimaces]`, la sélection et ses notes.
            return report(print_portraits(&library, args.get(1).map_or("", String::as_str), args.get(2).is_some()));
        }
        Some("--keepsake") => {
            // `--keepsake <years|calendar|mosaic|send> <prénom> <dossier>` : le souvenir, sans fenêtre.
            // Mosaïque : ajouter les vignettes par côté et les points par vignette.
            return report(make_keepsake(&library, &args[1..]));
        }
        Some("--details") => {
            // Ce que le panneau d'informations montre pour ces photos (par identifiant).
            for id in args[1..].iter().filter_map(|id| id.parse().ok()) {
                match library.details(id) {
                    Ok(details) => details.iter().for_each(|(label, value)| println!("{label:28} {value}")),
                    Err(err) => eprintln!("{err:#}"),
                }
            }
            return;
        }
        Some("--tidy") => {
            // Outil de réglage : ce que le ménage trouverait.
            match (library.bursts(), library.failed_shots()) {
                (Ok(bursts), Ok(failed)) => {
                    let spare: usize = bursts.iter().map(|burst| burst.len() - 1).sum();
                    let largest = bursts.iter().map(Vec::len).max().unwrap_or(0);
                    println!("{} rafales, {spare} photos en trop, la plus longue : {largest} ; {} photos ratées", bursts.len(), failed.len());
                    for burst in bursts.iter().take(6) {
                        println!("  {burst:?}");
                    }
                }
                (bursts, failed) => eprintln!("{:#?} {:#?}", bursts.err(), failed.err()),
            }
            return;
        }
        Some("--faces") => return report(print_faces(&library)),
        Some("--search") => {
            return report(
                library
                    .fetch_base_models_blocking()
                    .and_then(|()| print_search(&library, &args[1..].join(" "))),
            );
        }
        _ => {}
    }
    // `photodex <dossier>...` ajoute des dossiers dès le lancement.
    if !args.is_empty() {
        library.add_roots(args.iter().map(absolute).collect());
    }

    if let Err(err) = library.catalog() {
        return alert(&format!(
            "Photodex ne peut pas ouvrir son index :\n{}\n\n{err:#}\n\nRebranchez le disque qui le porte, puis relancez Photodex. Pour revenir à l'emplacement d'origine, retirez la ligne « index= » du fichier {}.",
            index.display(),
            data_dir.join("emplacements.txt").display()
        ));
    }

    // Mesure du poste à part, pour ne pas retarder l'ouverture de la fenêtre.
    let measured = library.clone();
    std::thread::spawn(move || measured.set_machine(adapters::machine::measure()));
    gpui_platform::application().with_assets(ui::Assets).run(move |cx: &mut App| {
        cx.on_action(|_: &Quit, cx| {
            let asked = cx.windows().first().and_then(|window| window.downcast::<ui::Gallery>());
            let free = asked.is_none_or(|window| window.update(cx, |gallery, window, cx| gallery.may_close(window, cx)).unwrap_or(true));
            if free {
                cx.quit();
            }
        });
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.set_menus([Menu::new("Photodex").items([MenuItem::action("Quitter", Quit)])]);
        cx.on_window_closed(|cx, _| cx.quit()).detach();

        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // En dessous, les barres d'outils ne tiennent plus.
                window_min_size: Some(size(px(1000.), px(650.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Photodex".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let gallery = cx.new(|cx| ui::Gallery::new(library, cx).expect("ouverture du catalogue"));
                let asked = gallery.clone();
                window.on_window_should_close(cx, move |window, cx| asked.update(cx, |gallery, cx| gallery.may_close(window, cx)));
                gallery
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
