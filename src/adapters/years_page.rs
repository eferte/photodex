//! Page HTML autonome « au fil des ans » : les portraits redressés d'une
//! personne se fondent l'un dans l'autre, du plus ancien au plus récent.

use super::imaging::{jpeg, write_new};
use crate::domain::Picture;
use anyhow::Result;
use base64::Engine as _;
use std::path::Path;

const PAGE: &str = r#"<!doctype html>
<html lang="fr">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{{title}}</title>
<style>
  html, body { margin: 0; height: 100%; background: #111; color: #eee; font-family: system-ui, sans-serif; }
  body { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 12px; }
  #cadre { position: relative; width: min(90vw, 70vh); aspect-ratio: 1; border-radius: 12px; overflow: hidden; }
  #cadre img { position: absolute; inset: 0; width: 100%; height: 100%; transition: opacity 0.7s linear; }
  #legende { font-size: 1.4rem; min-height: 1.6em; }
  #barre { display: flex; align-items: center; gap: 10px; width: min(90vw, 70vh); }
  #rang { flex: 1; }
  button { background: #2a2a2a; color: #eee; border: 1px solid #4a4a4a; border-radius: 6px; padding: 6px 14px; font-size: 1rem; cursor: pointer; }
</style>
</head>
<body>
<div id="cadre"><img id="dessous" alt=""><img id="dessus" alt=""></div>
<div id="legende" aria-live="polite"></div>
<div id="barre">
  <button id="lecture" type="button">Pause</button>
  <input id="rang" type="range" min="0" value="0" aria-label="Portrait affiché">
</div>
<script>
const PORTRAITS = [{{portraits}}];
const [dessous, dessus, legende, rang, lecture] = ["dessous", "dessus", "legende", "rang", "lecture"].map(id => document.getElementById(id));
let courant = 0, minuterie = null;

// Le portrait du dessus apparaît par-dessus l'ancien, qui passe dessous une fois le fondu fini.
function montrer(n, fondu) {
  courant = (n + PORTRAITS.length) % PORTRAITS.length;
  dessous.src = dessus.src || PORTRAITS[courant][0];
  dessus.style.transition = "none";
  dessus.style.opacity = fondu ? 0 : 1;
  dessus.src = PORTRAITS[courant][0];
  dessus.alt = legende.textContent = PORTRAITS[courant][1];
  rang.value = courant;
  if (fondu) {
    // Lire une mesure fait prendre en compte l'opacité nulle avant de lancer le fondu.
    void dessus.offsetWidth;
    dessus.style.transition = "";
    dessus.style.opacity = 1;
  }
}

function jouer(oui) {
  clearInterval(minuterie);
  minuterie = oui ? setInterval(() => montrer(courant + 1, true), 1100) : null;
  lecture.textContent = oui ? "Pause" : "Lecture";
}

rang.max = PORTRAITS.length - 1;
rang.addEventListener("input", () => { jouer(false); montrer(Number(rang.value), false); });
lecture.addEventListener("click", () => jouer(minuterie === null));
addEventListener("keydown", event => {
  if (event.key === " ") { event.preventDefault(); jouer(minuterie === null); }
  if (event.key === "ArrowRight") { jouer(false); montrer(courant + 1, false); }
  if (event.key === "ArrowLeft") { jouer(false); montrer(courant - 1, false); }
});
montrer(0, false);
jouer(!matchMedia("(prefers-reduced-motion: reduce)").matches);
</script>
</body>
</html>
"#;

/// Écrit la page dans un nouveau fichier ; échoue si `path` existe.
pub fn save(title: &str, portraits: &[(Picture, String)], path: &Path) -> Result<()> {
    let escaped = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;");
    let mut list = String::new();
    for (picture, caption) in portraits {
        let photo = base64::engine::general_purpose::STANDARD.encode(jpeg(picture, 85)?);
        // `{:?}` : la légende devient une chaîne JavaScript, guillemets échappés.
        list.push_str(&format!("[\"data:image/jpeg;base64,{photo}\", {:?}],\n", caption.replace('<', "‹")));
    }
    let page = PAGE.replace("{{title}}", &escaped(title)).replace("{{portraits}}", &list);
    write_new(path, page.as_bytes())
}
