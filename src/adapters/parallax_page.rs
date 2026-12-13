//! Export de l'effet de parallaxe en une page HTML autonome : la photo, sa
//! carte de profondeur et quelques lignes de WebGL, sans aucun fichier annexe.

use crate::domain::Picture;
use crate::domain::parallax::{AMPLITUDE, DepthMap, FOCUS, ZOOM};
use anyhow::{Context as _, Result};
use base64::Engine as _;
use image::imageops::FilterType;
use std::io::Write as _;
use std::path::Path;

/// Grand côté de la photo dans la page : net sur un écran, léger à charger.
const PHOTO_SIDE: u32 = 1920;

/// Page dont `{{…}}` sont remplacés. Le déplacement suit exactement
/// [`crate::domain::parallax::shift`], pour que la page rende ce que l'aperçu montre.
const PAGE: &str = r#"<!doctype html>
<html lang="fr">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{{title}}</title>
<style>
  html, body { margin: 0; height: 100%; background: #111; }
  body { display: flex; align-items: center; justify-content: center; }
  canvas, img { max-width: 100vw; max-height: 100vh; display: block; }
</style>
</head>
<body>
<canvas id="vue" width="{{width}}" height="{{height}}"></canvas>
<script>
const PHOTO = "data:image/jpeg;base64,{{photo}}";
const PROFONDEUR = "data:image/png;base64,{{depth}}";
const AMPLITUDE = {{amplitude}}, ZOOM = {{zoom}}, FOCUS = {{focus}};

const vue = document.getElementById("vue");
const gl = vue.getContext("webgl");

// Sans WebGL : la photo fixe, plutôt qu'une page vide.
function fixe() {
  const image = new Image();
  image.src = PHOTO;
  vue.replaceWith(image);
}

function programme() {
  const sommets = `
    attribute vec2 coin;
    varying vec2 uv;
    void main() {
      uv = vec2(coin.x * 0.5 + 0.5, 0.5 - coin.y * 0.5);
      gl_Position = vec4(coin, 0.0, 1.0);
    }`;
  // Chaque point va chercher sa couleur un peu plus loin, selon sa profondeur.
  // La profondeur est relue au point d'arrivée, ce qui limite l'étirement.
  const pixels = `
    precision mediump float;
    varying vec2 uv;
    uniform sampler2D photo, profondeur;
    uniform vec2 decalage;
    void main() {
      vec2 u = (uv - 0.5) * ${ZOOM} + 0.5;
      float d = texture2D(profondeur, u).r - ${FOCUS};
      d = texture2D(profondeur, clamp(u + decalage * d, 0.0, 1.0)).r - ${FOCUS};
      gl_FragColor = texture2D(photo, clamp(u + decalage * d, 0.0, 1.0));
    }`;
  const p = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, sommets], [gl.FRAGMENT_SHADER, pixels]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(p, shader);
  }
  gl.bindAttribLocation(p, 0, "coin");
  gl.linkProgram(p);
  gl.useProgram(p);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  return p;
}

function texture(p, source, unite, nom) {
  return new Promise((pret, echec) => {
    const image = new Image();
    image.onerror = echec;
    image.onload = () => {
      gl.activeTexture(gl.TEXTURE0 + unite);
      gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
      // Réglages obligatoires pour des images de taille quelconque.
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.uniform1i(gl.getUniformLocation(p, nom), unite);
      pret();
    };
    image.src = source;
  });
}

if (!gl) {
  fixe();
} else {
  const p = programme();
  Promise.all([texture(p, PHOTO, 0, "photo"), texture(p, PROFONDEUR, 1, "profondeur")]).then(() => {
    const decalage = gl.getUniformLocation(p, "decalage");
    let cible = [0, 0], actuel = [0, 0], dernierGeste = -1e9;
    const viser = (x, y) => {
      const cadre = vue.getBoundingClientRect();
      cible = [
        Math.max(-1, Math.min(1, ((x - cadre.left) / cadre.width - 0.5) * 2)),
        Math.max(-1, Math.min(1, ((y - cadre.top) / cadre.height - 0.5) * 2)),
      ];
      dernierGeste = performance.now();
    };
    addEventListener("pointermove", (e) => viser(e.clientX, e.clientY));
    addEventListener("touchmove", (e) => viser(e.touches[0].clientX, e.touches[0].clientY), { passive: true });
    const dessiner = (maintenant) => {
      // Sans geste depuis deux secondes, le point de vue tourne doucement tout seul.
      if (maintenant - dernierGeste > 2000) {
        cible = [Math.cos(maintenant / 1600) * 0.7, Math.sin(maintenant / 1600) * 0.5];
      }
      actuel = [actuel[0] + (cible[0] - actuel[0]) * 0.08, actuel[1] + (cible[1] - actuel[1]) * 0.08];
      gl.uniform2f(decalage, actuel[0] * AMPLITUDE, actuel[1] * AMPLITUDE);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      requestAnimationFrame(dessiner);
    };
    requestAnimationFrame(dessiner);
  }).catch(fixe);
}
</script>
</body>
</html>
"#;

/// Nombre écrit comme un littéral flottant GLSL et JavaScript (`0.5`, jamais `1`).
fn literal(value: f32) -> String {
    format!("{value:?}")
}

/// Écrit la page dans un nouveau fichier ; échoue si `path` existe.
pub fn save(picture: &Picture, depth: &DepthMap, title: &str, path: &Path) -> Result<()> {
    let rgba = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
        .context("dimensions incohérentes")?;
    let photo = image::DynamicImage::ImageRgba8(rgba).into_rgb8();
    let photo = if photo.width().max(photo.height()) > PHOTO_SIDE {
        let scale = PHOTO_SIDE as f32 / photo.width().max(photo.height()) as f32;
        let (w, h) = ((photo.width() as f32 * scale) as u32, (photo.height() as f32 * scale) as u32);
        image::imageops::resize(&photo, w.max(1), h.max(1), FilterType::Lanczos3)
    } else {
        photo
    };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&photo)?;
    // PNG en gris : sans perte, sinon les blocs du JPEG feraient onduler les contours.
    let grey = image::GrayImage::from_raw(depth.width, depth.height, depth.values.clone())
        .context("carte de profondeur incohérente")?;
    let mut png = std::io::Cursor::new(Vec::new());
    grey.write_to(&mut png, image::ImageFormat::Png)?;

    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let escaped = title.replace('&', "&amp;").replace('<', "&lt;");
    let page = PAGE
        .replace("{{title}}", &escaped)
        .replace("{{width}}", &photo.width().to_string())
        .replace("{{height}}", &photo.height().to_string())
        .replace("{{amplitude}}", &literal(AMPLITUDE))
        .replace("{{zoom}}", &literal(ZOOM))
        .replace("{{focus}}", &literal(FOCUS))
        .replace("{{photo}}", &encode(&jpeg))
        .replace("{{depth}}", &encode(png.get_ref()));
    // `create_new` : on n'écrase jamais un fichier existant.
    let mut file = std::fs::File::create_new(path)
        .with_context(|| format!("création de {}", path.display()))?;
    let written = file.write_all(page.as_bytes());
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    Ok(written?)
}
