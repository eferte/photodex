mod covers;
mod keepsakes;
mod portraits;

use crate::domain::faces::{BLURRY, Candidate, FaceState, KnownFace, Placed, overlap, same_spot};
use crate::domain::review::Review;
use crate::domain::portraits::{Expression, Portrait};
use crate::domain::ports::Catalog;
use crate::domain::{
    FaceId, FaceTag, FileStamp, Finding, FoundFile, Media, MediaId, MediaKind, Person, PersonId,
    RootId, format_timestamp,
};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const SCHEMA: &str = "
    PRAGMA journal_mode = WAL;
    PRAGMA synchronous = NORMAL;
    CREATE TABLE IF NOT EXISTS roots(
        id   INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE
    );
    CREATE TABLE IF NOT EXISTS media(
        id       INTEGER PRIMARY KEY,
        root_id  INTEGER NOT NULL REFERENCES roots(id),
        rel_path TEXT NOT NULL,
        kind     INTEGER NOT NULL,           -- 0 = image, 1 = vidéo
        size     INTEGER NOT NULL,
        mtime    INTEGER NOT NULL,           -- secondes Unix
        taken_at TEXT NOT NULL,              -- 'YYYY-MM-DD HH:MM:SS' (EXIF, sinon mtime)
        width    INTEGER,
        height   INTEGER,
        missing  INTEGER NOT NULL DEFAULT 0, -- fichier absent au dernier scan
        UNIQUE(root_id, rel_path)
    );
    CREATE INDEX IF NOT EXISTS media_taken ON media(taken_at);
    -- Vignettes à part pour que les requêtes sur `media` restent compactes.
    CREATE TABLE IF NOT EXISTS thumbs(
        media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
        jpeg     BLOB NOT NULL
    );
    -- Quel analyseur (et quelle version) a déjà traité quel média.
    CREATE TABLE IF NOT EXISTS analysis(
        media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
        analyzer TEXT NOT NULL,
        version  INTEGER NOT NULL,
        PRIMARY KEY(media_id, analyzer)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS persons(
        id   INTEGER PRIMARY KEY,
        name TEXT UNIQUE                     -- NULL tant que la personne n'est pas nommée
    );
    CREATE TABLE IF NOT EXISTS faces(
        id        INTEGER PRIMARY KEY,
        media_id  INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
        x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL,
        embedding BLOB NOT NULL,             -- f32 little-endian
        crop      BLOB NOT NULL,             -- portrait JPEG
        person_id INTEGER REFERENCES persons(id)
    );
    -- Empreinte sémantique (CLIP) de chaque image, f32 little-endian.
    CREATE TABLE IF NOT EXISTS embeddings(
        media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
        vector   BLOB NOT NULL
    );
    -- Fusions de personnes décidées par l'utilisateur, pour pouvoir les annuler.
    CREATE TABLE IF NOT EXISTS merge_log(
        id      INTEGER PRIMARY KEY,
        name    TEXT,                        -- nom de la personne absorbée
        trashed INTEGER NOT NULL,
        faces   TEXT NOT NULL                -- ses visages, identifiants séparés par des virgules
    );
    -- Texte lu dans chaque photo (panneaux, étiquettes, documents).
    CREATE TABLE IF NOT EXISTS texts(
        media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
        text     TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS albums(
        id   INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE
    );
    CREATE TABLE IF NOT EXISTS album_media(
        album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
        media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
        PRIMARY KEY(album_id, media_id)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS settings(
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
    -- « Ce visage n'est pas cette personne », dit par l'utilisateur.
    CREATE TABLE IF NOT EXISTS face_rejections(
        face_id   INTEGER NOT NULL,
        person_id INTEGER NOT NULL,
        PRIMARY KEY(face_id, person_id)
    ) WITHOUT ROWID;
    -- Personnes à réexaminer après des corrections : une ligne par personne,
    -- dont `stamp` avance à chaque nouvelle correction.
    CREATE TABLE IF NOT EXISTS face_reviews(
        person_id INTEGER PRIMARY KEY,
        stamp     INTEGER NOT NULL
    );
    -- Expression lue sur un portrait : avance d'une phrase sur son contraire.
    CREATE TABLE IF NOT EXISTS face_expressions(
        face_id INTEGER PRIMARY KEY,
        smile   REAL NOT NULL,
        grimace REAL NOT NULL,
        blink   REAL NOT NULL,
        gaze    REAL NOT NULL
    );
    -- Photos déjà envoyées de la part d'une personne : un envoi ne les reprend pas.
    CREATE TABLE IF NOT EXISTS sent_media(
        person_id INTEGER NOT NULL,
        media_id  INTEGER NOT NULL,
        PRIMARY KEY(person_id, media_id)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS faces_media ON faces(media_id);
    CREATE INDEX IF NOT EXISTS faces_person ON faces(person_id);
";

pub struct SqliteCatalog {
    conn: Connection,
}

impl SqliteCatalog {
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)?;
        // Une transaction qui lit puis écrit attend son tour au lieu d'échouer sur « database is locked ».
        conn.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        // Une fois par base et par lancement : la migration prend le verrou
        // d'écriture, qu'une indexation en cours ferait attendre.
        static READY: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());
        let mut ready = READY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute_batch("PRAGMA synchronous = NORMAL")?;
        let created = conn.prepare("SELECT 1 FROM sqlite_master WHERE name = 'media'")?.exists([])?;
        if !created || !ready.iter().any(|known| known == path) {
            conn.execute_batch(SCHEMA)?;
            migrate(&conn)?;
            ready.push(path.to_path_buf());
        }
        Ok(Self { conn })
    }
}

/// Colonnes ajoutées après la première version. Tout se fait dans une seule
/// transaction exclusive : deux connexions ouvertes en même temps ne migrent
/// pas deux fois, et une interruption ne laisse pas la base à moitié migrée.
fn migrate(conn: &Connection) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let has = |table: &str, column: &str| -> rusqlite::Result<bool> {
        tx.prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))?
            .exists([column])
    };
    // Visage entouré à la main.
    if !has("faces", "manual")? {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN manual INTEGER NOT NULL DEFAULT 0")?;
    }
    if !has("faces", "sharpness")? {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN sharpness REAL NOT NULL DEFAULT 0")?;
        measure_sharpness(&tx)?;
    }
    // Personne mise à la corbeille.
    if !has("persons", "trashed")? {
        tx.execute_batch("ALTER TABLE persons ADD COLUMN trashed INTEGER NOT NULL DEFAULT 0")?;
    }
    // Visage écarté d'une personne par l'utilisateur : jamais refondu d'office.
    if !has("persons", "apart")? {
        tx.execute_batch("ALTER TABLE persons ADD COLUMN apart INTEGER NOT NULL DEFAULT 0")?;
    }
    if !has("media", "latitude")? {
        tx.execute_batch("ALTER TABLE media ADD COLUMN latitude REAL; ALTER TABLE media ADD COLUMN longitude REAL")?;
    }
    if !has("media", "turns")? {
        tx.execute_batch("ALTER TABLE media ADD COLUMN turns INTEGER NOT NULL DEFAULT 0")?;
    }
    if !has("media", "favourite")? {
        tx.execute_batch("ALTER TABLE media ADD COLUMN favourite INTEGER NOT NULL DEFAULT 0")?;
    }
    // Netteté et luminosité de la photo, mesurées par l'analyseur de qualité.
    if !has("media", "sharpness")? {
        tx.execute_batch("ALTER TABLE media ADD COLUMN sharpness REAL; ALTER TABLE media ADD COLUMN brightness REAL")?;
    }
    // Visage rangé chez sa personne par l'utilisateur lui-même.
    if !has("faces", "confirmed")? {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN confirmed INTEGER NOT NULL DEFAULT 0")?;
    }
    // Cadre supprimé par l'utilisateur. Il était d'abord noté par une personne écartée, faite de ce seul visage.
    if !has("faces", "discarded")? {
        tx.execute_batch(
            "ALTER TABLE faces ADD COLUMN discarded INTEGER NOT NULL DEFAULT 0;
             UPDATE faces SET discarded = 1, person_id = NULL, confirmed = 0 WHERE person_id IN (
                 SELECT p.id FROM persons p JOIN faces f ON f.person_id = p.id
                 WHERE p.trashed AND p.apart AND p.name IS NULL GROUP BY p.id HAVING count(*) = 1);
             DELETE FROM face_rejections WHERE face_id IN (SELECT id FROM faces WHERE discarded = 1);
             DELETE FROM persons WHERE trashed AND apart AND name IS NULL AND id NOT IN (SELECT person_id FROM faces WHERE person_id IS NOT NULL);",
        )?;
    }
    // Personne chez qui l'utilisateur n'a su ni confirmer ni refuser ce visage : la mention tombe s'il en change.
    if !has("faces", "unsure_of")? {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN unsure_of INTEGER")?;
    }
    // Personne où un réexamen l'a rangé, et personne chez qui l'utilisateur a refusé qu'un réexamen le prenne.
    if !has("faces", "followed_to")? {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN followed_to INTEGER; ALTER TABLE faces ADD COLUMN kept_by INTEGER")?;
    }
    // Refus d'un groupe entier, et non d'un visage. Seul un visage retiré à part est confirmé.
    if !has("face_rejections", "grouped")? {
        tx.execute_batch(
            "ALTER TABLE face_rejections ADD COLUMN grouped INTEGER NOT NULL DEFAULT 0;
             UPDATE face_rejections SET grouped = 1 WHERE face_id IN (SELECT id FROM faces WHERE confirmed = 0);",
        )?;
    }
    // Date de naissance, 'YYYY-MM-DD'.
    if !has("persons", "birth")? {
        tx.execute_batch("ALTER TABLE persons ADD COLUMN birth TEXT")?;
    }
    // Vignette choisie pour la personne, et son nombre de visages ce jour-là.
    if !has("persons", "cover")? {
        tx.execute_batch("ALTER TABLE persons ADD COLUMN cover INTEGER; ALTER TABLE persons ADD COLUMN covered INTEGER NOT NULL DEFAULT 0")?;
    }
    // Album vivant : la recherche dont il montre les résultats.
    if !has("albums", "query")? {
        tx.execute_batch("ALTER TABLE albums ADD COLUMN query TEXT")?;
    }
    // Fusion : la personne qui a absorbé, la naissance de l'absorbée, et si elle l'a donnée à l'autre.
    if !has("merge_log", "kept")? {
        tx.execute_batch(
            "ALTER TABLE merge_log ADD COLUMN kept INTEGER; ALTER TABLE merge_log ADD COLUMN birth TEXT;
             ALTER TABLE merge_log ADD COLUMN lent INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    // La liste des personnes se lit dans cet index, sans ouvrir chaque visage.
    tx.execute_batch("CREATE INDEX IF NOT EXISTS faces_listing ON faces(person_id, media_id, sharpness, manual)")?;
    Ok(tx.commit()?)
}

const REQUEST_REVIEW: &str = "INSERT INTO face_reviews(person_id, stamp) VALUES (?1, 1)
     ON CONFLICT(person_id) DO UPDATE SET stamp = stamp + 1";

/// Retient que `face` n'est pas `person` : c'est un exemple pour la personne
/// où il ira, et `person` sera réexaminée.
fn reject(conn: &Connection, face: FaceId, person: PersonId) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO face_rejections(face_id, person_id) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET grouped = 0",
        [face, person],
    )?;
    conn.execute("UPDATE faces SET confirmed = 1 WHERE id = ?1", [face])?;
    conn.execute(REQUEST_REVIEW, [person])?;
    Ok(())
}

/// Oublie les refus et les réexamens des visages et des personnes supprimés,
/// avant que SQLite ne redonne leurs identifiants à d'autres.
fn forget_orphans(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM face_rejections
         WHERE face_id NOT IN (SELECT id FROM faces) OR person_id NOT IN (SELECT id FROM persons);
         DELETE FROM face_reviews WHERE person_id NOT IN (SELECT id FROM persons);
         UPDATE faces SET followed_to = NULL WHERE followed_to NOT IN (SELECT id FROM persons);
         UPDATE faces SET kept_by = NULL WHERE kept_by NOT IN (SELECT id FROM persons);
         DELETE FROM face_expressions WHERE face_id NOT IN (SELECT id FROM faces);
         DELETE FROM sent_media WHERE person_id NOT IN (SELECT id FROM persons) OR media_id NOT IN (SELECT id FROM media);",
    )?;
    let merged: Vec<String> = conn.prepare("SELECT faces FROM merge_log")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut gone = HashMap::new();
    for face in merged.iter().flat_map(|faces| faces.split(',')).filter_map(|id| id.parse::<FaceId>().ok()) {
        if !conn.prepare_cached("SELECT 1 FROM faces WHERE id = ?1")?.exists([face])? {
            gone.insert(face, None);
        }
    }
    renew_merged_faces(conn, &gone)
}

/// Les fusions annulables suivent les visages relus : `renewed` donne le nouvel
/// identifiant de chaque ancien visage, `None` s'il a disparu.
fn renew_merged_faces(conn: &Connection, renewed: &HashMap<FaceId, Option<FaceId>>) -> rusqlite::Result<()> {
    let entries: Vec<(i64, String)> =
        conn.prepare("SELECT id, faces FROM merge_log")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    for (entry, faces) in entries {
        let ids: Vec<FaceId> = faces.split(',').filter_map(|id| id.parse().ok()).collect();
        if !ids.iter().any(|id| renewed.contains_key(id)) {
            continue;
        }
        let now: Vec<String> = ids.iter().filter_map(|id| renewed.get(id).copied().unwrap_or(Some(*id))).map(|id| id.to_string()).collect();
        conn.execute("UPDATE merge_log SET faces = ?2 WHERE id = ?1", params![entry, now.join(",")])?;
    }
    Ok(())
}

/// Visages de `person`.
fn placed_faces(conn: &Connection, person: PersonId) -> rusqlite::Result<Vec<Placed>> {
    placed_faces_where(conn, person, "1")
}

fn placed_faces_where(conn: &Connection, person: PersonId, kept: &str) -> rusqlite::Result<Vec<Placed>> {
    conn.prepare(&format!("SELECT {PLACED}, {FACTS} FROM faces f WHERE person_id = ?1 AND {kept}"))?.query_map([person], placed_face)?.collect()
}

/// Colonnes que lit [`placed_face`], suivies de [`FACTS`].
const PLACED: &str = "f.id, f.media_id, f.embedding, f.confirmed, f.unsure_of IS f.person_id AND NOT f.confirmed, f.kept_by IS f.person_id";

fn placed_face(row: &rusqlite::Row) -> rusqlite::Result<Placed> {
    Ok(Placed { id: row.get(0)?, face: known_face(row)?, confirmed: row.get(3)?, unsure: row.get(4)?, kept: row.get(5)? })
}

fn embedding_to_sql(embedding: &[f32]) -> Vec<u8> {
    embedding.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn embedding_from_sql(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

/// Cadres et personnes des visages d'un média : ceux trouvés par l'analyse
/// Netteté d'un portrait JPEG, voir [`crate::domain::faces::sharpness`].
fn crop_sharpness(jpeg: &[u8]) -> f32 {
    image::load_from_memory(jpeg).map_or(0.0, |crop| {
        let gray = crop.into_luma8();
        crate::domain::faces::sharpness(gray.as_raw(), gray.width() as usize)
    })
}

/// Mesure la netteté des visages enregistrés avant que la colonne existe.
fn measure_sharpness(conn: &Connection) -> Result<()> {
    let crops: Vec<(FaceId, Vec<u8>)> = conn
        .prepare("SELECT id, crop FROM faces")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, crop) in crops {
        conn.execute("UPDATE faces SET sharpness = ?2 WHERE id = ?1", params![id, crop_sharpness(&crop)])?;
    }
    Ok(())
}

/// (`manual = false`) ou ceux entourés à la main.
fn known_faces(conn: &Connection, media: MediaId, manual: bool) -> rusqlite::Result<Vec<Known>> {
    let mut stmt = conn.prepare(
        "SELECT f.x, f.y, f.w, f.h, f.person_id, f.id, f.confirmed, f.discarded, p.name IS NOT NULL, f.unsure_of, f.followed_to, f.kept_by
         FROM faces f LEFT JOIN persons p ON p.id = f.person_id WHERE f.media_id = ?1 AND f.manual = ?2",
    )?;
    let rows = stmt.query_map(params![media, manual], |r| {
        Ok(Known {
            bounds: [r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?],
            person: r.get(4)?,
            id: r.get(5)?,
            confirmed: r.get(6)?,
            discarded: r.get(7)?,
            named: r.get(8)?,
            unsure_of: r.get(9)?,
            followed_to: r.get(10)?,
            kept_by: r.get(11)?,
        })
    })?;
    rows.collect()
}

/// Ce qu'un visage déjà enregistré transmet à celui qui le remplace.
struct Known {
    id: FaceId,
    bounds: [f32; 4],
    person: Option<PersonId>,
    confirmed: bool,
    discarded: bool,
    named: bool,
    unsure_of: Option<PersonId>,
    followed_to: Option<PersonId>,
    kept_by: Option<PersonId>,
}

/// Parmi les visages déjà `known`, celui que `bounds` retrouve : un visage
/// nommé d'abord, un cadre supprimé en dernier.
fn retrieved<'a>(known: &'a [Known], bounds: &[f32; 4]) -> Option<&'a Known> {
    let rank = |known: &Known| (!known.discarded, known.named, known.confirmed);
    known
        .iter()
        .filter(|known| same_spot(&known.bounds, bounds, 0.5))
        .max_by(|a, b| rank(a).cmp(&rank(b)).then(overlap(&a.bounds, bounds).total_cmp(&overlap(&b.bounds, bounds))))
}

/// Rattache les visages de `absorbed` à `kept` et supprime `absorbed`, en
/// notant de quoi annuler si `undoable`.
fn absorb(conn: &Connection, absorbed: PersonId, kept: PersonId, undoable: bool) -> rusqlite::Result<()> {
    if undoable {
        // Un visage seul que l'utilisateur rattache lui-même : il l'a vu, c'est un exemple sûr.
        conn.execute(
            "UPDATE faces SET confirmed = 1
             WHERE person_id = ?1 AND (SELECT count(*) FROM faces WHERE person_id = ?1) = 1",
            [absorbed],
        )?;
        conn.execute(
            "INSERT INTO merge_log(name, trashed, faces, kept, birth, lent)
             SELECT p.name, p.trashed, coalesce(group_concat(f.id), ''), ?2, p.birth,
                    p.birth IS NOT NULL AND (SELECT birth FROM persons WHERE id = ?2) IS NULL
             FROM persons p LEFT JOIN faces f ON f.person_id = p.id
             WHERE p.id = ?1 GROUP BY p.id",
            [absorbed, kept],
        )?;
    }
    conn.execute(
        "UPDATE faces SET person_id = ?2, unsure_of = CASE WHEN unsure_of = ?1 THEN ?2 END,
            followed_to = CASE WHEN followed_to = ?1 THEN ?2 END, kept_by = CASE WHEN kept_by = ?1 THEN ?2 END
         WHERE person_id = ?1",
        [absorbed, kept],
    )?;
    conn.execute(
        "UPDATE persons SET birth = coalesce(birth, (SELECT birth FROM persons WHERE id = ?1)) WHERE id = ?2",
        [absorbed, kept],
    )?;
    conn.execute("UPDATE OR IGNORE sent_media SET person_id = ?2 WHERE person_id = ?1", [absorbed, kept])?;
    conn.execute("DELETE FROM persons WHERE id = ?1", [absorbed])?;
    // Les refus suivent la personne ; ceux que la fusion contredit tombent.
    conn.execute("UPDATE OR IGNORE face_rejections SET person_id = ?2 WHERE person_id = ?1", [absorbed, kept])?;
    conn.execute("DELETE FROM face_rejections WHERE person_id = ?1", [absorbed])?;
    conn.execute(
        "DELETE FROM face_rejections
         WHERE person_id = ?1 AND face_id IN (SELECT id FROM faces WHERE person_id = ?1)",
        [kept],
    )?;
    conn.execute("UPDATE OR IGNORE face_reviews SET person_id = ?2 WHERE person_id = ?1", [absorbed, kept])?;
    conn.execute("DELETE FROM face_reviews WHERE person_id = ?1", [absorbed])?;
    if undoable {
        // `kept` a gagné des exemples : ceux qui lui ont cédé des visages sont réexaminés.
        conn.execute(
            "INSERT INTO face_reviews(person_id, stamp)
             SELECT DISTINCT r.person_id, 1 FROM face_rejections r JOIN faces f ON f.id = r.face_id
             WHERE f.person_id = ?1 AND r.person_id != ?1
             ON CONFLICT(person_id) DO UPDATE SET stamp = stamp + 1",
            [kept],
        )?;
    }
    Ok(())
}

/// Colonnes `refused` et `followed` d'une requête sur `faces f` : vrai si
/// l'utilisateur a retiré ce visage d'une personne, et si un réexamen l'a rangé
/// où il est. Le refus d'un groupe entier ne compte que tant que ce groupe n'a
/// pas de prénom.
const FACTS: &str = "EXISTS(SELECT 1 FROM face_rejections x WHERE x.face_id = f.id AND (x.grouped = 0
    OR NOT EXISTS(SELECT 1 FROM persons q WHERE q.id = f.person_id AND q.name IS NOT NULL))) AS refused,
    f.followed_to IS NOT NULL AND f.followed_to IS f.person_id AND NOT f.confirmed AS followed";

/// Lit média et empreinte aux colonnes 1 et 2, et les colonnes de [`FACTS`].
fn known_face(row: &rusqlite::Row) -> rusqlite::Result<KnownFace> {
    Ok(KnownFace {
        media: row.get(1)?,
        embedding: embedding_from_sql(&row.get::<_, Vec<u8>>(2)?),
        refused: row.get("refused")?,
        followed: row.get("followed")?,
    })
}

fn kind_to_sql(kind: MediaKind) -> i64 {
    match kind {
        MediaKind::Image => 0,
        MediaKind::Video => 1,
    }
}

fn kind_from_sql(kind: i64) -> MediaKind {
    if kind == 1 { MediaKind::Video } else { MediaKind::Image }
}

impl SqliteCatalog {
    /// Personnes à montrer. Parmi les inconnus, on cache le bruit : les groupes
    /// de moins de `min_faces` visages et ceux dont la plupart des visages
    /// sont très flous. Le portrait montré est la vignette choisie, tant
    /// qu'elle est à la personne ; à défaut le plus net (`f.id` vient de la
    /// ligne du `max`). `limit` négatif : sans limite.
    fn listed_people(&self, trashed: bool, min_faces: i64, limit: i64) -> Result<Vec<Person>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.name, count(*), coalesce(max(CASE WHEN f.id = p.cover THEN f.id END), f.id), max(f.sharpness)
             FROM persons p
             JOIN faces f ON f.person_id = p.id
             JOIN media m ON m.id = f.media_id AND m.missing = 0
             WHERE p.trashed = ?1
             GROUP BY p.id
             HAVING p.name IS NOT NULL OR p.trashed
                 OR (count(*) >= ?3 AND 2 * sum(f.sharpness < ?2 AND f.manual = 0) <= count(*))
             ORDER BY p.name IS NULL, count(*) DESC
             LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![trashed, BLURRY, min_faces, limit], |r| {
            Ok(Person {
                id: r.get(0)?,
                name: r.get(1)?,
                face_count: r.get::<_, i64>(2)? as usize,
                cover: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Personne qui porte `name`, aux majuscules près, autre que `except` ; celle
/// qui l'écrit exactement ainsi d'abord.
fn namesake(conn: &Connection, name: &str, except: Option<PersonId>) -> rusqlite::Result<Option<PersonId>> {
    let lower = name.to_lowercase();
    let mut stmt = conn.prepare("SELECT id, name FROM persons WHERE name IS NOT NULL AND id IS NOT ?1 ORDER BY name = ?2 DESC, id")?;
    let named = stmt.query_map(params![except, name], |r| Ok((r.get::<_, PersonId>(0)?, r.get::<_, String>(1)?)))?;
    for person in named {
        let (id, known) = person?;
        if known.to_lowercase() == lower {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// La personne qui porte `name`, créée si besoin.
fn person_called(conn: &Connection, name: &str) -> rusqlite::Result<PersonId> {
    if let Some(known) = namesake(conn, name, None)? {
        return Ok(known);
    }
    conn.execute("INSERT INTO persons(name) VALUES (?1)", [name])?;
    Ok(conn.last_insert_rowid())
}

impl Catalog for SqliteCatalog {
    fn roots(&self) -> Result<Vec<PathBuf>> {
        let mut stmt = self.conn.prepare("SELECT path FROM roots ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.map(|r| r.map(PathBuf::from)).collect::<rusqlite::Result<_>>()?)
    }

    fn remove_root(&mut self, path: &Path) -> Result<()> {
        let tx = self.conn.transaction()?;
        let path = path.to_string_lossy();
        let of_root = "(SELECT m.id FROM media m JOIN roots r ON r.id = m.root_id WHERE r.path = ?1)";
        for table in ["thumbs", "analysis", "faces", "embeddings"] {
            tx.execute(&format!("DELETE FROM {table} WHERE media_id IN {of_root}"), [&path])?;
        }
        tx.execute("DELETE FROM media WHERE root_id IN (SELECT id FROM roots WHERE path = ?1)", [&path])?;
        tx.execute("DELETE FROM roots WHERE path = ?1", [&path])?;
        // Les personnes qui n'ont plus aucun visage disparaissent avec le dossier.
        tx.execute("DELETE FROM persons WHERE id NOT IN (SELECT person_id FROM faces WHERE person_id IS NOT NULL)", [])?;
        forget_orphans(&tx)?;
        Ok(tx.commit()?)
    }

    fn adopt_root(&mut self, child: &Path, parent: &Path, prefix: &str) -> Result<()> {
        let parent = self.root_id(parent)?;
        // Un média déjà listé sous `parent` garde sa ligne : celle de `child` part avec lui.
        self.conn.execute(
            "UPDATE OR IGNORE media SET root_id = ?1, rel_path = ?2 || rel_path WHERE root_id = (SELECT id FROM roots WHERE path = ?3)",
            params![parent, prefix, child.to_string_lossy()],
        )?;
        self.remove_root(child)
    }

    fn forget_analysis(&mut self, analyzer: &str) -> Result<()> {
        self.conn.execute("DELETE FROM analysis WHERE analyzer = ?1", [analyzer])?;
        Ok(())
    }

    fn reset_faces(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute_batch(
            "DELETE FROM face_rejections;
             DELETE FROM face_expressions;
             DELETE FROM face_reviews;
             DELETE FROM merge_log;
             DELETE FROM faces;
             DELETE FROM persons;
             DELETE FROM analysis WHERE analyzer = 'faces';",
        )?;
        Ok(tx.commit()?)
    }

    fn forget_media(&mut self, ids: &[MediaId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM analysis WHERE media_id = ?1", [id])?;
        }
        Ok(tx.commit()?)
    }

    fn root_id(&mut self, path: &Path) -> Result<RootId> {
        let path = path.to_string_lossy();
        self.conn.execute("INSERT OR IGNORE INTO roots(path) VALUES (?1)", [&path])?;
        Ok(self.conn.query_row("SELECT id FROM roots WHERE path = ?1", [&path], |r| r.get(0))?)
    }

    fn stamps(&self, root: RootId) -> Result<HashMap<String, FileStamp>> {
        let mut stmt =
            self.conn.prepare("SELECT rel_path, size, mtime FROM media WHERE root_id = ?1")?;
        let rows = stmt.query_map([root], |r| {
            Ok((r.get(0)?, FileStamp { size: r.get::<_, i64>(1)? as u64, mtime: r.get(2)? }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn apply_scan(
        &mut self,
        root: RootId,
        changed: &[FoundFile],
        missing: &[String],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE media SET missing = 0 WHERE root_id = ?1 AND missing = 1", [root])?;
        for file in changed {
            let id: MediaId = tx.query_row(
                "INSERT INTO media(root_id, rel_path, kind, size, mtime, taken_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(root_id, rel_path) DO UPDATE SET
                     kind = excluded.kind, size = excluded.size, mtime = excluded.mtime,
                     taken_at = excluded.taken_at
                 RETURNING id",
                params![
                    root,
                    file.rel_path,
                    kind_to_sql(file.kind),
                    file.stamp.size as i64,
                    file.stamp.mtime,
                    format_timestamp(file.stamp.mtime)
                ],
                |r| r.get(0),
            )?;
            tx.execute("DELETE FROM analysis WHERE media_id = ?1", [id])?;
        }
        for rel_path in missing {
            tx.execute(
                "UPDATE media SET missing = 1 WHERE root_id = ?1 AND rel_path = ?2",
                params![root, rel_path],
            )?;
        }
        Ok(tx.commit()?)
    }

    fn pending(&self, analyzer: &str, version: u32) -> Result<Vec<Media>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, r.path, m.rel_path, m.kind, m.turns
             FROM media m JOIN roots r ON r.id = m.root_id
             WHERE m.missing = 0 AND NOT EXISTS (
                 SELECT 1 FROM analysis a
                 WHERE a.media_id = m.id AND a.analyzer = ?1 AND a.version = ?2)",
        )?;
        let rows = stmt.query_map(params![analyzer, version], |r| {
            Ok(Media {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?).join(r.get::<_, String>(2)?),
                kind: kind_from_sql(r.get(3)?),
                turns: r.get(4)?,
                thumbnail: None,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn record(
        &mut self,
        analyzer: &str,
        version: u32,
        results: Vec<(MediaId, Vec<Finding>)>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (id, findings) in results {
            for finding in findings {
                match finding {
                    Finding::Thumbnail(jpeg) => tx.execute(
                        "INSERT OR REPLACE INTO thumbs(media_id, jpeg) VALUES (?1, ?2)",
                        params![id, jpeg],
                    )?,
                    Finding::Dimensions { width, height } => tx.execute(
                        "UPDATE media SET width = ?2, height = ?3 WHERE id = ?1",
                        params![id, width, height],
                    )?,
                    Finding::TakenAt(date) => tx.execute(
                        "UPDATE media SET taken_at = ?2 WHERE id = ?1",
                        params![id, date],
                    )?,
                    Finding::Embedding(vector) => tx.execute(
                        "INSERT OR REPLACE INTO embeddings(media_id, vector) VALUES (?1, ?2)",
                        params![id, embedding_to_sql(&vector)],
                    )?,
                    Finding::Quality { sharpness, brightness } => tx.execute(
                        "UPDATE media SET sharpness = ?2, brightness = ?3 WHERE id = ?1",
                        params![id, sharpness, brightness],
                    )?,
                    Finding::Place { latitude, longitude } => tx.execute(
                        "UPDATE media SET latitude = ?2, longitude = ?3 WHERE id = ?1",
                        params![id, latitude, longitude],
                    )?,
                    Finding::Text(text) if text.is_empty() => tx.execute("DELETE FROM texts WHERE media_id = ?1", [id])?,
                    Finding::Text(text) => tx.execute(
                        "INSERT OR REPLACE INTO texts(media_id, text) VALUES (?1, ?2)",
                        params![id, text],
                    )?,
                    Finding::Failed => 0,
                    Finding::Faces(faces) => {
                        // Une ré-analyse ne doit pas faire perdre les noms : un
                        // visage retrouvé au même endroit garde sa personne et
                        // ce que l'utilisateur en a dit.
                        // Les visages entourés à la main restent tels quels.
                        let known = known_faces(&tx, id, false)?;
                        let manual = known_faces(&tx, id, true)?;
                        // Les refus sont relus avant d'effacer : SQLite redonne
                        // aux nouveaux visages les identifiants des anciens.
                        let replaced = "SELECT id FROM faces WHERE media_id = ?1 AND manual = 0";
                        let refused: Vec<(FaceId, PersonId, bool)> = tx
                            .prepare(&format!("SELECT face_id, person_id, grouped FROM face_rejections WHERE face_id IN ({replaced})"))?
                            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                            .collect::<rusqlite::Result<_>>()?;
                        tx.execute(&format!("DELETE FROM face_rejections WHERE face_id IN ({replaced})"), [id])?;
                        tx.execute(&format!("DELETE FROM face_expressions WHERE face_id IN ({replaced})"), [id])?;
                        let mut renewed: HashMap<FaceId, Option<FaceId>> =
                            known.iter().map(|known| (known.id, None)).collect();
                        tx.execute("DELETE FROM faces WHERE media_id = ?1 AND manual = 0", [id])?;
                        for face in &faces {
                            if manual.iter().any(|known| same_spot(&known.bounds, &face.bounds, 0.3)) {
                                continue;
                            }
                            let [x, y, w, h] = face.bounds;
                            let before = retrieved(&known, &face.bounds);
                            tx.execute(
                                "INSERT INTO faces(media_id, x, y, w, h, embedding, crop, person_id, sharpness, confirmed, discarded, unsure_of,
                                                   followed_to, kept_by)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                                params![
                                    id,
                                    x,
                                    y,
                                    w,
                                    h,
                                    embedding_to_sql(&face.embedding),
                                    face.crop,
                                    before.and_then(|known| known.person),
                                    crop_sharpness(&face.crop),
                                    before.is_some_and(|known| known.confirmed),
                                    before.is_some_and(|known| known.discarded),
                                    before.and_then(|known| known.unsure_of),
                                    before.and_then(|known| known.followed_to),
                                    before.and_then(|known| known.kept_by),
                                ],
                            )?;
                            let new = tx.last_insert_rowid();
                            if let Some(known) = before {
                                renewed.insert(known.id, Some(new));
                            }
                            for (_, person, grouped) in refused.iter().filter(|(face, ..)| before.is_some_and(|known| known.id == *face)) {
                                tx.execute(
                                    "INSERT OR IGNORE INTO face_rejections(face_id, person_id, grouped) VALUES (?1, ?2, ?3)",
                                    params![new, person, grouped],
                                )?;
                            }
                        }
                        renew_merged_faces(&tx, &renewed)?;
                        faces.len()
                    }
                };
            }
            tx.execute(
                "INSERT OR REPLACE INTO analysis(media_id, analyzer, version) VALUES (?1, ?2, ?3)",
                params![id, analyzer, version],
            )?;
        }
        Ok(tx.commit()?)
    }

    fn unassigned_faces(&self) -> Result<Vec<(FaceId, KnownFace)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, media_id, embedding, {FACTS} FROM faces f
             WHERE person_id IS NULL AND discarded = 0 AND (sharpness >= ?1 OR manual = 1) ORDER BY id"
        ))?;
        let rows = stmt.query_map([BLURRY], |r| Ok((r.get(0)?, known_face(r)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn assigned_faces(&self, with_trashed: bool) -> Result<Vec<(PersonId, KnownFace)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT f.person_id, f.media_id, f.embedding, {FACTS}
             FROM faces f JOIN persons p ON p.id = f.person_id
             WHERE (?1 OR p.trashed = 0) AND (f.confirmed OR f.unsure_of IS NOT f.person_id)"
        ))?;
        let rows = stmt.query_map([with_trashed], |r| Ok((r.get(0)?, known_face(r)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn prune(&mut self, analyzers: &[&str]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM persons
             WHERE id NOT IN (SELECT person_id FROM faces WHERE person_id IS NOT NULL)",
            [],
        )?;
        let known: Vec<String> = tx
            .prepare("SELECT DISTINCT analyzer FROM analysis")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for retired in known.iter().filter(|name| !analyzers.contains(&name.as_str())) {
            tx.execute("DELETE FROM analysis WHERE analyzer = ?1", [retired])?;
        }
        forget_orphans(&tx)?;
        Ok(tx.commit()?)
    }

    fn protected_people(&self) -> Result<Vec<PersonId>> {
        let mut stmt = self.conn.prepare("SELECT id FROM persons WHERE name IS NOT NULL OR apart")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn create_person(&mut self) -> Result<PersonId> {
        self.conn.execute("INSERT INTO persons(name) VALUES (NULL)", [])?;
        Ok(self.conn.last_insert_rowid())
    }

    fn assign_faces(&mut self, assignments: &[(FaceId, PersonId)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (face, person) in assignments {
            tx.execute("UPDATE faces SET person_id = ?2 WHERE id = ?1", params![face, person])?;
        }
        Ok(tx.commit()?)
    }

    fn trash_person(&mut self, id: PersonId, trashed: bool) -> Result<()> {
        self.conn.execute("UPDATE persons SET trashed = ?2 WHERE id = ?1", params![id, trashed])?;
        Ok(())
    }

    fn people(&self, trashed: bool) -> Result<Vec<Person>> {
        self.listed_people(trashed, 2, 300)
    }

    fn mergeable_people(&self) -> Result<Vec<Person>> {
        self.listed_people(false, 1, -1)
    }

    fn name_person(&mut self, id: PersonId, name: &str) -> Result<PersonId> {
        let name = name.trim();
        let tx = self.conn.transaction()?;
        let namesake = if name.is_empty() { None } else { namesake(&tx, name, Some(id))? };
        let kept = match namesake {
            Some(other) => {
                absorb(&tx, id, other, true)?;
                other
            }
            _ => {
                let name = (!name.is_empty()).then_some(name);
                tx.execute("UPDATE persons SET name = ?2 WHERE id = ?1", params![id, name])?;
                id
            }
        };
        // Nommer quelqu'un, c'est le vouloir : il sort de la corbeille.
        if !name.is_empty() {
            tx.execute("UPDATE persons SET trashed = 0 WHERE id = ?1", [kept])?;
        }
        tx.commit()?;
        Ok(kept)
    }

    fn merge_persons(&mut self, absorbed: PersonId, kept: PersonId, undoable: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        absorb(&tx, absorbed, kept, undoable)?;
        Ok(tx.commit()?)
    }

    fn undoable_merges(&self) -> Result<usize> {
        Ok(self.conn.query_row("SELECT count(*) FROM merge_log", [], |r| r.get::<_, i64>(0))? as usize)
    }

    fn undo_merge(&mut self) -> Result<Option<PersonId>> {
        use rusqlite::OptionalExtension;
        let tx = self.conn.transaction()?;
        type Entry = (i64, Option<String>, bool, String, Option<PersonId>, Option<String>, bool);
        let last: Option<Entry> = tx
            .query_row(
                "SELECT id, name, trashed, faces, kept, birth, lent FROM merge_log ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?;
        let Some((entry, name, trashed, faces, kept, birth, lent)) = last else { return Ok(None) };
        // Le nom a pu être repris depuis : la personne revient alors sans nom.
        let name = match name {
            Some(name) if !tx.prepare("SELECT 1 FROM persons WHERE name = ?1")?.exists([&name])? => {
                Some(name)
            }
            _ => None,
        };
        tx.execute("INSERT INTO persons(name, trashed, birth) VALUES (?1, ?2, ?3)", params![name, trashed, birth])?;
        let person = tx.last_insert_rowid();
        if lent {
            tx.execute("UPDATE persons SET birth = NULL WHERE id = ?1 AND birth IS ?2", params![kept, birth])?;
        }
        // Un visage parti ailleurs depuis la fusion reste où il est.
        for face in faces.split(',').filter_map(|id| id.parse::<FaceId>().ok()) {
            tx.execute(
                "UPDATE faces SET person_id = ?2 WHERE id = ?1 AND discarded = 0 AND (?3 IS NULL OR person_id = ?3)",
                params![face, person, kept],
            )?;
        }
        tx.execute("DELETE FROM merge_log WHERE id = ?1", [entry])?;
        tx.commit()?;
        Ok(Some(person))
    }

    fn faces_in(&self, media: MediaId) -> Result<Vec<FaceTag>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.x, f.y, f.w, f.h, p.name
             FROM faces f LEFT JOIN persons p ON p.id = f.person_id
             WHERE f.media_id = ?1 AND f.discarded = 0 AND coalesce(p.trashed, 0) = 0",
        )?;
        let rows = stmt.query_map([media], |r| {
            Ok(FaceTag {
                id: r.get(0)?,
                bounds: [r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?],
                name: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn face_at(&self, media: MediaId, bounds: [f32; 4], name: &str) -> Result<Option<FaceId>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.x, f.y, f.w, f.h, p.name FROM faces f LEFT JOIN persons p ON p.id = f.person_id
             WHERE f.media_id = ?1 AND f.discarded = 0",
        )?;
        let faces = stmt
            .query_map([media], |r| Ok((r.get(0)?, [r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?], r.get(5)?)))?
            .collect::<rusqlite::Result<Vec<(FaceId, [f32; 4], Option<String>)>>>()?;
        let lower = name.trim().to_lowercase();
        let another = |known: &Option<String>| known.as_ref().is_some_and(|known| known.to_lowercase() != lower);
        Ok(faces
            .into_iter()
            .map(|(id, known, name)| (id, overlap(&known, &bounds), same_spot(&known, &bounds, 0.3) && !another(&name)))
            .filter(|(_, shared, same)| *shared > 0.3 || *same)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, ..)| id))
    }

    fn name_face(&mut self, face: FaceId, name: &str) -> Result<()> {
        use rusqlite::OptionalExtension;
        let name = name.trim();
        if name.is_empty() {
            return Ok(());
        }
        let current: Option<(PersonId, Option<String>)> = self
            .conn
            .query_row(
                "SELECT p.id, p.name FROM faces f JOIN persons p ON p.id = f.person_id
                 WHERE f.id = ?1",
                [face],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match current {
            // Groupe anonyme : c'est tout le groupe qu'on vient de reconnaître.
            Some((person, None)) => {
                self.name_person(person, name)?;
            }
            // Visage mal rangé (ou sans groupe) : lui seul change de personne.
            other => {
                let tx = self.conn.transaction()?;
                let target = person_called(&tx, name)?;
                tx.execute("UPDATE faces SET person_id = ?2 WHERE id = ?1", [face, target])?;
                tx.execute("DELETE FROM face_rejections WHERE face_id = ?1 AND person_id = ?2", [face, target])?;
                if let Some((left, _)) = other.filter(|(left, _)| *left != target) {
                    reject(&tx, face, left)?;
                }
                tx.commit()?;
            }
        }
        self.conn.execute("UPDATE faces SET confirmed = 1 WHERE id = ?1", [face])?;
        // Nommer quelqu'un, c'est le vouloir : il n'est plus écarté.
        self.conn.execute("UPDATE persons SET trashed = 0 WHERE id = (SELECT person_id FROM faces WHERE id = ?1)", [face])?;
        Ok(())
    }

    fn add_face(&mut self, media: MediaId, face: &crate::domain::Face) -> Result<FaceId> {
        let [x, y, w, h] = face.bounds;
        self.conn.execute(
            "INSERT INTO faces(media_id, x, y, w, h, embedding, crop, manual, sharpness)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
            params![media, x, y, w, h, embedding_to_sql(&face.embedding), face.crop, crop_sharpness(&face.crop)],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn detach_face(&mut self, face: FaceId) -> Result<()> {
        // Un inconnu « à part » plutôt que « sans personne » : le regroupement
        // automatique ne le rattache à rien, et ne le refond dans personne.
        use rusqlite::OptionalExtension;
        let tx = self.conn.transaction()?;
        let left: Option<PersonId> = tx
            .query_row("SELECT person_id FROM faces WHERE id = ?1", [face], |r| r.get(0))
            .optional()?
            .flatten();
        tx.execute("INSERT INTO persons(name, apart) VALUES (NULL, 1)", [])?;
        let stranger = tx.last_insert_rowid();
        tx.execute("UPDATE faces SET person_id = ?2 WHERE id = ?1", [face, stranger])?;
        if let Some(left) = left {
            reject(&tx, face, left)?;
        }
        Ok(tx.commit()?)
    }

    fn discard_face(&mut self, face: FaceId) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE faces SET discarded = 1, person_id = NULL, confirmed = 0 WHERE id = ?1", [face])?;
        tx.execute("DELETE FROM face_rejections WHERE face_id = ?1", [face])?;
        Ok(tx.commit()?)
    }

    fn reviews_waiting(&self) -> Result<Vec<PersonId>> {
        let mut stmt = self.conn.prepare("SELECT person_id FROM face_reviews ORDER BY person_id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn review_of(&self, person: PersonId) -> Result<Review> {
        use rusqlite::OptionalExtension;
        let stamp = self
            .conn
            .query_row("SELECT stamp FROM face_reviews WHERE person_id = ?1", [person], |r| r.get(0))
            .optional()?
            .unwrap_or(0);
        let refused = self
            .conn
            .prepare(&format!(
                "SELECT {PLACED}, {FACTS}, f.person_id AS now_with FROM face_rejections r JOIN faces f ON f.id = r.face_id
                 WHERE r.person_id = ?1 AND f.person_id != ?1 ORDER BY f.id"
            ))?
            .query_map([person], |r| Ok((r.get("now_with")?, placed_face(r)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let name = self.conn.query_row("SELECT name FROM persons WHERE id = ?1", [person], |r| r.get(0)).optional()?.flatten();
        Ok(Review { person, name, stamp, faces: placed_faces(&self.conn, person)?, refused })
    }

    fn names(&self) -> Result<HashMap<PersonId, String>> {
        let mut stmt = self.conn.prepare("SELECT id, name FROM persons WHERE name IS NOT NULL AND trashed = 0")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn follow_faces(&mut self, from: PersonId, moves: &[(FaceId, PersonId)]) -> Result<Vec<(FaceId, PersonId)>> {
        let tx = self.conn.transaction()?;
        let mut moved = Vec::with_capacity(moves.len());
        for (face, to) in moves {
            let done = tx.execute(
                "UPDATE faces SET person_id = ?3, followed_to = ?3, confirmed = 0
                 WHERE id = ?1 AND person_id = ?2 AND EXISTS(SELECT 1 FROM persons WHERE id = ?3)",
                [face, &from, to],
            )?;
            if done > 0 {
                moved.push((*face, *to));
            }
        }
        tx.commit()?;
        Ok(moved)
    }

    fn keep_faces(&mut self, person: PersonId, faces: &[FaceId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for face in faces {
            tx.execute("UPDATE faces SET kept_by = ?2 WHERE id = ?1 AND person_id = ?2", [face, &person])?;
        }
        Ok(tx.commit()?)
    }

    fn confirmed_faces(&self) -> Result<Vec<(PersonId, KnownFace)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT person_id, media_id, embedding, {FACTS} FROM faces f WHERE confirmed = 1 AND person_id IS NOT NULL"
        ))?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, known_face(r)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn unnamed_faces(&self) -> Result<Vec<(FaceId, KnownFace)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT f.id, f.media_id, f.embedding, {FACTS}
             FROM faces f JOIN media m ON m.id = f.media_id AND m.missing = 0
             LEFT JOIN persons p ON p.id = f.person_id
             WHERE f.discarded = 0 AND (p.id IS NULL OR (p.name IS NULL AND p.trashed = 0)) AND (f.sharpness >= ?1 OR f.manual = 1)
             ORDER BY f.id"
        ))?;
        let rows = stmt.query_map([BLURRY], |r| Ok((r.get(0)?, known_face(r)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn give_face(&mut self, face: FaceId, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        let target = person_called(&tx, name)?;
        tx.execute("UPDATE persons SET trashed = 0 WHERE id = ?1", [target])?;
        tx.execute("UPDATE faces SET person_id = ?2, confirmed = 1 WHERE id = ?1", [face, target])?;
        tx.execute("DELETE FROM face_rejections WHERE face_id = ?1 AND person_id = ?2", [face, target])?;
        Ok(tx.commit()?)
    }

    fn refusals(&self) -> Result<HashSet<(FaceId, PersonId)>> {
        let mut stmt = self.conn.prepare("SELECT face_id, person_id FROM face_rejections")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn face_states(&self, faces: &[FaceId], group: bool) -> Result<Vec<FaceState>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.media_id, f.sharpness, f.person_id, p.name, coalesce(p.apart, 0), coalesce(p.trashed, 0), f.confirmed, f.discarded,
                    f.person_id IS NOT NULL AND f.unsure_of IS f.person_id
             FROM faces f LEFT JOIN persons p ON p.id = f.person_id
             WHERE f.id = ?1 OR (?2 AND f.person_id = (SELECT q.id FROM faces g JOIN persons q ON q.id = g.person_id WHERE g.id = ?1 AND q.name IS NULL))",
        )?;
        let mut states: Vec<FaceState> = Vec::new();
        let mut seen: HashSet<FaceId> = HashSet::new();
        for face in faces {
            if seen.contains(face) {
                continue;
            }
            let rows = stmt.query_map(params![face, group], |r| {
                Ok(FaceState {
                    id: r.get(0)?,
                    media: r.get(1)?,
                    sharpness: r.get(2)?,
                    person: r.get(3)?,
                    name: r.get(4)?,
                    apart: r.get(5)?,
                    trashed: r.get(6)?,
                    beside: None,
                    confirmed: r.get(7)?,
                    discarded: r.get(8)?,
                    unsure: r.get(9)?,
                    refusals: Vec::new(),
                })
            })?;
            for state in rows {
                let state = state?;
                if seen.insert(state.id) {
                    states.push(state);
                }
            }
        }
        let mut refusals = self.conn.prepare("SELECT person_id, grouped FROM face_rejections WHERE face_id = ?1")?;
        let mut others = self.conn.prepare("SELECT id FROM faces WHERE person_id = ?1")?;
        let mut besides: HashMap<PersonId, Option<FaceId>> = HashMap::new();
        for state in &mut states {
            state.refusals = refusals.query_map([state.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            let Some(person) = state.person.filter(|_| state.name.is_none()) else { continue };
            if let std::collections::hash_map::Entry::Vacant(e) = besides.entry(person) {
                let ids = others.query_map([person], |r| r.get(0))?.collect::<rusqlite::Result<Vec<FaceId>>>()?;
                e.insert(ids.into_iter().find(|id| !seen.contains(id)));
            }
            state.beside = besides[&person];
        }
        Ok(states)
    }

    fn restore_faces(&mut self, states: &[FaceState]) -> Result<Vec<FaceId>> {
        let tx = self.conn.transaction()?;
        let mut strangers: HashMap<PersonId, PersonId> = HashMap::new();
        let mut restored = Vec::new();
        for state in states {
            let same = "SELECT 1 FROM faces WHERE id = ?1 AND media_id = ?2 AND sharpness = ?3";
            if !tx.prepare_cached(same)?.exists(params![state.id, state.media, state.sharpness])? {
                continue;
            }
            let person = match (state.person, &state.name) {
                (None, _) => None,
                (Some(_), Some(name)) => Some(person_called(&tx, name)?),
                (Some(person), None) if strangers.contains_key(&person) => Some(strangers[&person]),
                (Some(person), None) => {
                    let still = "SELECT 1 FROM faces f JOIN persons p ON p.id = f.person_id WHERE f.id = ?1 AND p.id = ?2 AND p.name IS NULL";
                    let stranger = if tx.prepare_cached(still)?.exists(params![state.beside, person])? {
                        person
                    } else {
                        tx.execute("INSERT INTO persons(name, apart, trashed) VALUES (NULL, ?1, ?2)", params![state.apart, state.trashed])?;
                        tx.last_insert_rowid()
                    };
                    strangers.insert(person, stranger);
                    Some(stranger)
                }
            };
            tx.execute(
                "UPDATE faces SET person_id = ?2, confirmed = ?3, discarded = ?4, unsure_of = CASE WHEN ?5 THEN ?2 END WHERE id = ?1",
                params![state.id, person, state.confirmed, state.discarded, state.unsure],
            )?;
            tx.execute("DELETE FROM face_rejections WHERE face_id = ?1", [state.id])?;
            for (refused, grouped) in &state.refusals {
                tx.execute(
                    "INSERT INTO face_rejections(face_id, person_id, grouped) SELECT ?1, id, ?3 FROM persons WHERE id = ?2",
                    params![state.id, refused, grouped],
                )?;
            }
            restored.push(state.id);
        }
        tx.commit()?;
        Ok(restored)
    }

    fn person_faces(&self, person: PersonId) -> Result<Vec<Placed>> {
        Ok(placed_faces_where(&self.conn, person, "media_id IN (SELECT id FROM media WHERE missing = 0)")?)
    }

    fn confirm_faces(&mut self, person: PersonId, faces: &[FaceId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for face in faces {
            tx.execute("UPDATE faces SET confirmed = 1 WHERE id = ?1 AND person_id = ?2", [face, &person])?;
        }
        Ok(tx.commit()?)
    }

    fn set_faces_aside(&mut self, person: PersonId, faces: &[FaceId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for face in faces {
            tx.execute("UPDATE faces SET confirmed = 0, unsure_of = ?2 WHERE id = ?1 AND person_id = ?2", [face, &person])?;
        }
        Ok(tx.commit()?)
    }

    fn refused_faces(&self) -> Result<Vec<(PersonId, KnownFace)>> {
        let mut stmt = self.conn.prepare(
            "SELECT r.person_id, f.media_id, f.embedding, 1 AS refused, 0 AS followed
             FROM face_rejections r JOIN faces f ON f.id = r.face_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, known_face(r)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn refuse_lookalike(&mut self, person: PersonId, other: PersonId) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO face_rejections(face_id, person_id, grouped) SELECT id, ?1, 1 FROM faces WHERE person_id = ?2",
            [person, other],
        )?;
        tx.execute(REQUEST_REVIEW, [person])?;
        Ok(tx.commit()?)
    }

    fn refused_pairs(&self) -> Result<Vec<(PersonId, PersonId)>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT r.person_id, f.person_id FROM face_rejections r JOIN faces f ON f.id = r.face_id
             WHERE f.person_id IS NOT NULL AND f.person_id != r.person_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn portraits(&self, person: PersonId) -> Result<Vec<Portrait>> {
        Ok(portraits::of(&self.conn, person)?)
    }

    fn record_expressions(&mut self, read: &[(FaceId, Expression)]) -> Result<()> {
        Ok(portraits::record_expressions(&mut self.conn, read)?)
    }

    fn stale_covers(&self) -> Result<Vec<PersonId>> {
        Ok(covers::stale(&self.conn)?)
    }

    fn cover_candidates(&self, person: PersonId) -> Result<Vec<Candidate>> {
        Ok(covers::candidates(&self.conn, person)?)
    }

    fn set_cover(&mut self, person: PersonId, face: FaceId) -> Result<()> {
        Ok(covers::set(&self.conn, person, face)?)
    }

    fn birth(&self, person: PersonId) -> Result<Option<String>> {
        Ok(keepsakes::birth(&self.conn, person)?)
    }

    fn set_birth(&mut self, person: PersonId, birth: Option<&str>) -> Result<()> {
        Ok(keepsakes::set_birth(&self.conn, person, birth)?)
    }

    fn sent_media(&self, person: PersonId) -> Result<Vec<MediaId>> {
        Ok(keepsakes::sent(&self.conn, person)?)
    }

    fn record_sent(&mut self, person: PersonId, ids: &[MediaId]) -> Result<()> {
        Ok(keepsakes::record_sent(&mut self.conn, person, ids)?)
    }

    fn finish_review(&mut self, person: PersonId, stamp: i64) -> Result<()> {
        self.conn.execute("DELETE FROM face_reviews WHERE person_id = ?1 AND stamp = ?2", [person, stamp])?;
        Ok(())
    }

    fn review_corrected(&mut self) -> Result<()> {
        self.conn.execute(
            "INSERT INTO face_reviews(person_id, stamp)
             SELECT DISTINCT person_id, 1 FROM face_rejections
             WHERE person_id IN (SELECT id FROM persons)
             ON CONFLICT(person_id) DO UPDATE SET stamp = stamp + 1",
            [],
        )?;
        Ok(())
    }

    fn detach_person(&mut self, media: MediaId, person: PersonId) -> Result<()> {
        let faces: Vec<FaceId> = self
            .conn
            .prepare("SELECT id FROM faces WHERE media_id = ?1 AND person_id = ?2")?
            .query_map([media, person], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        faces.into_iter().try_for_each(|face| self.detach_face(face))
    }

    fn person_faces_on(&self, person: PersonId, media: &[MediaId]) -> Result<Vec<FaceId>> {
        let mut stmt = self.conn.prepare("SELECT id FROM faces WHERE person_id = ?1 AND media_id = ?2")?;
        let mut faces = Vec::new();
        for id in media {
            for face in stmt.query_map([person, *id], |r| r.get(0))? {
                faces.push(face?);
            }
        }
        Ok(faces)
    }

    fn face_print(&self, face: FaceId) -> Result<Option<KnownFace>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(&format!("SELECT id, media_id, embedding, {FACTS} FROM faces f WHERE id = ?1"), [face], known_face)
            .optional()?)
    }

    fn face_crop(&self, face: FaceId) -> Result<Option<Vec<u8>>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row("SELECT crop FROM faces WHERE id = ?1", [face], |r| r.get(0))
            .optional()?)
    }

    fn media_ids(&self, person: Option<PersonId>) -> Result<Vec<MediaId>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM media
             WHERE missing = 0 AND (?1 IS NULL OR id IN (
                 SELECT media_id FROM faces WHERE person_id = ?1))
             ORDER BY taken_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([person], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn media_turns(&self, id: MediaId) -> Result<u8> {
        Ok(self.conn.query_row("SELECT turns FROM media WHERE id = ?1", [id], |r| r.get(0))?)
    }

    fn turn_media(&mut self, ids: &[MediaId], quarter_turns: u8, in_file: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            if !in_file {
                tx.execute("UPDATE media SET turns = (turns + ?2) % 4 WHERE id = ?1", params![id, quarter_turns % 4])?;
            }
            for _ in 0..quarter_turns % 4 {
                // Un quart de tour horaire : le haut de l'image passe à droite.
                tx.execute("UPDATE faces SET x = 1 - (y + h), y = x, w = h, h = w WHERE media_id = ?1", [id])?;
            }
            tx.execute("DELETE FROM analysis WHERE media_id = ?1", [id])?;
        }
        Ok(tx.commit()?)
    }

    fn media_path(&self, id: MediaId) -> Result<PathBuf> {
        Ok(self.conn.query_row(
            "SELECT r.path, m.rel_path FROM media m JOIN roots r ON r.id = m.root_id
             WHERE m.id = ?1",
            [id],
            |r| Ok(PathBuf::from(r.get::<_, String>(0)?).join(r.get::<_, String>(1)?)),
        )?)
    }

    fn hide_media(&mut self, ids: &[MediaId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute("UPDATE media SET missing = 1 WHERE id = ?1", [id])?;
        }
        Ok(tx.commit()?)
    }

    fn thumbnail(&self, id: MediaId) -> Result<Option<Vec<u8>>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row("SELECT jpeg FROM thumbs WHERE media_id = ?1", [id], |r| r.get(0))
            .optional()?)
    }

    fn embeddings(&self) -> Result<Vec<(MediaId, Vec<f32>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.media_id, e.vector FROM embeddings e
             JOIN media m ON m.id = e.media_id AND m.missing = 0",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, embedding_from_sql(&r.get::<_, Vec<u8>>(1)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn favourites(&self) -> Result<Vec<MediaId>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM media WHERE favourite = 1 AND missing = 0 ORDER BY taken_at DESC, id DESC")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn set_favourite(&mut self, ids: &[MediaId], favourite: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute("UPDATE media SET favourite = ?2 WHERE id = ?1", params![id, favourite])?;
        }
        Ok(tx.commit()?)
    }

    fn albums(&self) -> Result<Vec<crate::domain::Album>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.name, (SELECT count(*) FROM album_media am JOIN media m ON m.id = am.media_id
                                   WHERE am.album_id = a.id AND m.missing = 0)
                    , a.query
             FROM albums a ORDER BY a.name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(crate::domain::Album { id: r.get(0)?, name: r.get(1)?, count: r.get::<_, i64>(2)? as usize, query: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn create_album(&mut self, name: &str) -> Result<crate::domain::AlbumId> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "l'album n'a pas de nom");
        self.conn.execute("INSERT OR IGNORE INTO albums(name) VALUES (?1)", [name])?;
        Ok(self.conn.query_row("SELECT id FROM albums WHERE name = ?1", [name], |r| r.get(0))?)
    }

    fn delete_album(&mut self, album: crate::domain::AlbumId) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM album_media WHERE album_id = ?1", [album])?;
        tx.execute("DELETE FROM albums WHERE id = ?1", [album])?;
        Ok(tx.commit()?)
    }

    fn album_media(&self, album: crate::domain::AlbumId) -> Result<Vec<MediaId>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id FROM album_media am JOIN media m ON m.id = am.media_id
             WHERE am.album_id = ?1 AND m.missing = 0 ORDER BY m.taken_at DESC, m.id DESC",
        )?;
        let rows = stmt.query_map([album], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn set_in_album(&mut self, album: crate::domain::AlbumId, ids: &[MediaId], inside: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            match inside {
                true => tx.execute("INSERT OR IGNORE INTO album_media(album_id, media_id) VALUES (?1, ?2)", params![album, id])?,
                false => tx.execute("DELETE FROM album_media WHERE album_id = ?1 AND media_id = ?2", params![album, id])?,
            };
        }
        Ok(tx.commit()?)
    }

    fn set_album_query(&mut self, album: crate::domain::AlbumId, query: &str) -> Result<()> {
        self.conn.execute("UPDATE albums SET query = ?2 WHERE id = ?1", params![album, query.trim()])?;
        Ok(())
    }

    fn texts(&self) -> Result<Vec<(MediaId, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.media_id, t.text FROM texts t JOIN media m ON m.id = t.media_id AND m.missing = 0
             ORDER BY m.taken_at DESC, m.id DESC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn text(&self, id: MediaId) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        let text = self.conn.query_row("SELECT text FROM texts WHERE media_id = ?1", [id], |r| r.get(0));
        Ok(text.optional()?)
    }

    fn shot(&self, id: MediaId) -> Result<Option<crate::domain::tidy::Shot>> {
        use rusqlite::OptionalExtension;
        let shot = self.conn.query_row(
            "SELECT id, taken_at, sharpness, brightness FROM media WHERE id = ?1",
            [id],
            |r| Ok(crate::domain::tidy::Shot { id: r.get(0)?, taken_at: r.get(1)?, sharpness: r.get(2)?, brightness: r.get(3)? }),
        );
        Ok(shot.optional()?)
    }

    fn shots(&self) -> Result<Vec<crate::domain::tidy::Shot>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, taken_at, sharpness, brightness FROM media
             WHERE missing = 0 AND kind = 0 ORDER BY taken_at, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(crate::domain::tidy::Shot {
                id: r.get(0)?,
                taken_at: r.get(1)?,
                sharpness: r.get(2)?,
                brightness: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn files(&self) -> Result<Vec<(MediaId, PathBuf, u64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, r.path, m.rel_path, m.size FROM media m JOIN roots r ON r.id = m.root_id
             WHERE m.missing = 0",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?).join(r.get::<_, String>(2)?), r.get::<_, i64>(3)? as u64))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn setting(&self, key: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    fn set_setting(&mut self, key: &str, value: &str) -> Result<()> {
        self.conn
            .execute("INSERT OR REPLACE INTO settings(key, value) VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Face;

    /// Catalogue en mémoire avec un média et deux personnes d'un visage chacune.
    fn catalog() -> (SqliteCatalog, PersonId, PersonId) {
        let mut catalog = SqliteCatalog::open(Path::new(":memory:")).unwrap();
        catalog
            .conn
            .execute_batch(
                "INSERT INTO roots(id, path) VALUES (1, '/photos');
                 INSERT INTO media(id, root_id, rel_path, kind, size, mtime, taken_at)
                 VALUES (1, 1, 'a.jpg', 0, 1, 1, '2024-01-01 00:00:00');",
            )
            .unwrap();
        let mut person = |x: f32| {
            let face = Face { bounds: [x, 0.0, 0.1, 0.1], embedding: vec![1.0], crop: vec![] };
            let (face, person) = (catalog.add_face(1, &face).unwrap(), catalog.create_person().unwrap());
            catalog.assign_faces(&[(face, person)]).unwrap();
            person
        };
        let (first, second) = (person(0.0), person(0.5));
        (catalog, first, second)
    }

    #[test]
    fn a_folder_taken_in_keeps_its_people_and_loses_its_doubles() {
        let (mut catalog, ..) = catalog();
        catalog
            .conn
            .execute_batch(
                "INSERT INTO roots(id, path) VALUES (2, '/');
                 INSERT INTO media(id, root_id, rel_path, kind, size, mtime, taken_at)
                 VALUES (2, 1, 'b.jpg', 0, 1, 1, '2024-01-01 00:00:00'), (3, 2, 'photos/b.jpg', 0, 1, 1, '2024-01-01 00:00:00');",
            )
            .unwrap();
        catalog.adopt_root(Path::new("/photos"), Path::new("/"), "photos/").unwrap();
        assert_eq!(catalog.roots().unwrap(), [PathBuf::from("/")]);
        let ids: Vec<MediaId> = catalog.conn.prepare("SELECT id FROM media ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(ids, [1, 3]);
        assert_eq!(catalog.media_path(1).unwrap(), Path::new("/").join("photos/a.jpg"));
        assert_eq!(catalog.mergeable_people().unwrap().len(), 2);
    }

    #[test]
    fn a_forgotten_media_is_analysed_again() {
        let (mut catalog, ..) = catalog();
        catalog.record("thumbnail", 1, vec![(1, Vec::new())]).unwrap();
        assert!(catalog.pending("thumbnail", 1).unwrap().is_empty());
        catalog.forget_media(&[1]).unwrap();
        assert_eq!(catalog.pending("thumbnail", 1).unwrap().len(), 1);
    }

    #[test]
    fn a_mostly_blurry_unknown_group_is_not_offered() {
        let (mut catalog, kept, absorbed) = catalog();
        catalog.merge_persons(absorbed, kept, false).unwrap();
        assert_eq!(catalog.people(false).unwrap().len(), 1);
        // Détectés automatiquement et sans netteté : le groupe disparaît du bandeau…
        catalog.conn.execute_batch("UPDATE faces SET manual = 0, sharpness = 3").unwrap();
        assert!(catalog.people(false).unwrap().is_empty());
        // …sauf si l'utilisateur lui a donné un nom.
        catalog.name_person(kept, "Paulette").unwrap();
        assert_eq!(catalog.people(false).unwrap().len(), 1);
    }

    #[test]
    fn naming_a_trashed_face_brings_its_person_back() {
        let (mut catalog, paulette, _) = catalog();
        catalog.trash_person(paulette, true).unwrap();
        let face = catalog.face_at(1, [0.01, 0.0, 0.1, 0.1], "Zoé").unwrap().expect("visage sous le cadre");
        catalog.name_face(face, "Paulette").unwrap();
        let people = catalog.people(false).unwrap();
        assert!(people.iter().any(|p| p.id == paulette && p.name.as_deref() == Some("Paulette")));
    }

    #[test]
    fn a_name_typed_without_its_capitals_reaches_the_same_person() {
        let (mut catalog, paulette, other) = catalog();
        let named = |catalog: &SqliteCatalog| -> Vec<String> {
            let mut names: Vec<String> = catalog.people(false).unwrap().into_iter().filter_map(|person| person.name).collect();
            names.sort();
            names
        };
        catalog.name_person(paulette, "Paulette").unwrap();
        let zoe = catalog.name_person(other, "Zoé").unwrap();
        let face = catalog.face_at(1, [0.01, 0.0, 0.1, 0.1], "Zoé").unwrap().expect("visage sous le cadre");
        catalog.give_face(face, " ZOÉ ").unwrap();
        assert_eq!(catalog.person_faces(zoe).unwrap().iter().filter(|placed| placed.id == face).count(), 1);
        catalog.name_face(face, "paulette").unwrap();
        assert_eq!(catalog.person_faces(paulette).unwrap().iter().filter(|placed| placed.id == face).count(), 1);
        assert_eq!(named(&catalog), ["Paulette", "Zoé"]);
        assert_eq!(catalog.name_person(paulette, "PAULETTE").unwrap(), paulette);
        assert_eq!(catalog.name_person(zoe, "paulette").unwrap(), paulette);
    }

    #[test]
    fn pruning_drops_empty_people_and_retired_analyzers() {
        let (mut catalog, paulette, _) = catalog();
        let empty = catalog.create_person().unwrap();
        catalog
            .conn
            .execute_batch("INSERT INTO analysis(media_id, analyzer, version) VALUES (1, 'clip', 1), (1, 'faces', 4)")
            .unwrap();
        catalog.prune(&["faces"]).unwrap();
        let count = |sql: &str| catalog.conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count(&format!("SELECT count(*) FROM persons WHERE id = {empty}")), 0);
        assert_eq!(count(&format!("SELECT count(*) FROM persons WHERE id = {paulette}")), 1);
        assert_eq!(count("SELECT count(*) FROM analysis WHERE analyzer = 'clip'"), 0);
        assert_eq!(count("SELECT count(*) FROM analysis WHERE analyzer = 'faces'"), 1);
    }

    #[test]
    fn a_detached_face_and_named_people_are_protected_from_merging() {
        let (mut catalog, paulette, other) = catalog();
        catalog.name_person(paulette, "Paulette").unwrap();
        let face = catalog.face_at(1, [0.5, 0.0, 0.1, 0.1], "Zoé").unwrap().unwrap();
        catalog.detach_face(face).unwrap();
        let protected = catalog.protected_people().unwrap();
        assert!(protected.contains(&paulette) && !protected.contains(&other));
        assert_eq!(protected.len(), 2, "Paulette et l'inconnu écarté");
    }

    #[test]
    fn a_discarded_frame_is_gone_and_leaves_room_for_another() {
        let (mut catalog, _, paulette) = catalog();
        catalog.name_person(paulette, "Paulette").unwrap();
        let face = catalog.face_at(1, [0.5, 0.0, 0.1, 0.1], "Zoé").unwrap().unwrap();
        // Un cadre tracé à l'intérieur le désigne, sauf s'il porte un autre prénom ou s'il est bien plus petit.
        assert_eq!(catalog.face_at(1, [0.52, 0.02, 0.05, 0.05], "paulette").unwrap(), Some(face));
        assert_eq!(catalog.face_at(1, [0.52, 0.02, 0.05, 0.05], "Zoé").unwrap(), None);
        assert_eq!(catalog.face_at(1, [0.52, 0.02, 0.03, 0.03], "Paulette").unwrap(), None);
        let shown = catalog.faces_in(1).unwrap().len();
        catalog.discard_face(face).unwrap();
        assert_eq!(catalog.faces_in(1).unwrap().len(), shown - 1);
        assert_eq!(catalog.face_at(1, [0.5, 0.0, 0.1, 0.1], "Zoé").unwrap(), None);
        assert!(catalog.people(true).unwrap().is_empty(), "un cadre supprimé n'est pas une personne écartée");
        assert!(catalog.unassigned_faces().unwrap().is_empty() && catalog.unnamed_faces().unwrap().iter().all(|(id, _)| *id != face));
    }

    #[test]
    fn a_new_analysis_keeps_the_name_of_a_frame_inside_another() {
        let (mut catalog, ..) = catalog();
        let face = |bounds| Face { bounds, embedding: vec![1.0], crop: vec![] };
        let (large, small) = ([0.2, 0.2, 0.4, 0.4], [0.3, 0.3, 0.2, 0.2]);
        let mut analysed = 0;
        let mut analyse = |catalog: &mut SqliteCatalog, faces: &[[f32; 4]]| {
            analysed += 1;
            catalog.record("faces", analysed, vec![(1, vec![Finding::Faces(faces.iter().copied().map(face).collect())])]).unwrap();
        };
        let shown = |catalog: &SqliteCatalog| -> Vec<(Option<String>, f32)> {
            catalog.faces_in(1).unwrap().into_iter().filter(|tag| tag.bounds[1] > 0.1).map(|tag| (tag.name, tag.bounds[2])).collect()
        };
        analyse(&mut catalog, &[large, small]);
        let tag = |catalog: &SqliteCatalog, width: f32| catalog.faces_in(1).unwrap().into_iter().find(|tag| tag.bounds[2] == width).unwrap().id;
        catalog.name_face(tag(&catalog, 0.2), "Zoé").unwrap();
        catalog.discard_face(tag(&catalog, 0.4)).unwrap();

        analyse(&mut catalog, &[large]);
        assert_eq!(shown(&catalog), [(Some("Zoé".to_string()), 0.4)]);
        catalog.discard_face(tag(&catalog, 0.4)).unwrap();
        analyse(&mut catalog, &[large]);
        assert!(shown(&catalog).is_empty(), "un cadre supprimé le reste");
    }

    #[test]
    fn a_face_set_aside_stays_so_until_the_user_decides_or_it_moves() {
        let (mut catalog, paulette, faces) = crowd(2);
        let aside = |catalog: &SqliteCatalog, person| -> Vec<FaceId> {
            catalog.person_faces(person).unwrap().into_iter().filter(|placed| placed.unsure).map(|placed| placed.id).collect()
        };
        catalog.set_faces_aside(paulette, &faces).unwrap();
        assert_eq!(aside(&catalog, paulette), faces);
        let examples = |catalog: &SqliteCatalog| catalog.assigned_faces(true).unwrap().into_iter().filter(|(person, _)| *person == paulette).count();
        let with_both_aside = examples(&catalog);
        catalog.confirm_faces(paulette, &faces[..1]).unwrap();
        assert_eq!(aside(&catalog, paulette), faces[1..]);
        assert_eq!(examples(&catalog), with_both_aside + 1, "un visage de côté ne sert pas à reconnaître");

        // Fondue dans une autre, la personne garde ses visages mis de côté.
        let zoe = catalog.create_person().unwrap();
        catalog.merge_persons(paulette, zoe, true).unwrap();
        assert_eq!(aside(&catalog, zoe), faces[1..]);
        let states = catalog.face_states(&faces[1..], false).unwrap();
        catalog.give_face(faces[1], "Maï").unwrap();
        assert!(!catalog.face_states(&faces[1..], false).unwrap()[0].unsure);
        catalog.restore_faces(&states).unwrap();
        assert!(catalog.face_states(&faces[1..], false).unwrap()[0].unsure);
    }

    #[test]
    fn a_refused_group_is_trusted_again_once_named() {
        let (mut catalog, paulette, other) = catalog();
        let refused = |catalog: &SqliteCatalog| catalog.person_faces(other).unwrap()[0].face.refused;
        catalog.refuse_lookalike(paulette, other).unwrap();
        assert!(refused(&catalog));
        catalog.name_person(other, "Zoé").unwrap();
        assert!(!refused(&catalog));
        // Retiré à part d'une personne, un visage reste douteux où qu'il aille.
        let face = catalog.person_faces(paulette).unwrap()[0].id;
        catalog.detach_face(face).unwrap();
        catalog.give_face(face, "Zoé").unwrap();
        assert!(catalog.person_faces(other).unwrap().iter().any(|placed| placed.id == face && placed.face.refused));
    }

    #[test]
    fn a_correction_can_be_undone() {
        let (mut catalog, paulette, faces) = crowd(3);
        let of = |catalog: &SqliteCatalog, name: &str| -> usize {
            catalog.people(false).unwrap().into_iter().find(|person| person.name.as_deref() == Some(name)).map_or(0, |person| person.face_count)
        };
        let before = of(&catalog, "Paulette");
        let states = catalog.face_states(&faces[..2], true).unwrap();
        catalog.name_face(faces[0], "Zoé").unwrap();
        catalog.discard_face(faces[1]).unwrap();
        assert_eq!((of(&catalog, "Paulette"), of(&catalog, "Zoé")), (before - 2, 1));

        assert_eq!(catalog.restore_faces(&states).unwrap(), faces[..2]);
        assert_eq!((of(&catalog, "Paulette"), of(&catalog, "Zoé")), (before, 0));
        assert!(catalog.refusals().unwrap().is_empty());
        assert!(catalog.person_faces(paulette).unwrap().iter().all(|placed| !placed.confirmed));
    }

    #[test]
    fn undoing_the_name_of_a_group_makes_it_a_stranger_again() {
        let (mut catalog, _, faces) = crowd(3);
        catalog.conn.execute("INSERT INTO persons(id, name) VALUES (70, NULL)", []).unwrap();
        catalog.conn.execute("UPDATE faces SET person_id = 70 WHERE id IN (?1, ?2)", [faces[0], faces[1]]).unwrap();
        let person = |catalog: &SqliteCatalog, face: FaceId| -> (Option<PersonId>, Option<String>) {
            let state = catalog.face_states(&[face], false).unwrap().remove(0);
            (state.person, state.name)
        };
        // Un groupe nommé, ici fondu dans quelqu'un de connu, revient entier et sans prénom.
        let states = catalog.face_states(&[faces[0]], true).unwrap();
        assert_eq!(states.len(), 2);
        catalog.name_face(faces[0], "Paulette").unwrap();
        catalog.restore_faces(&states).unwrap();
        let (group, name) = person(&catalog, faces[0]);
        assert_eq!((name, person(&catalog, faces[1]).0), (None, group));
        assert_eq!(person(&catalog, faces[2]).1.as_deref(), Some("Paulette"));

        // Un visage retiré du groupe y retourne, sans en former un second.
        let states = catalog.face_states(&[faces[0]], false).unwrap();
        catalog.give_face(faces[0], "Zoé").unwrap();
        catalog.restore_faces(&states).unwrap();
        assert_eq!(person(&catalog, faces[0]), (group, None));
    }

    #[test]
    fn an_undone_correction_leaves_the_faces_of_a_new_analysis_alone() {
        let (mut catalog, _, faces) = crowd(1);
        let states = catalog.face_states(&faces, false).unwrap();
        catalog.name_face(faces[0], "Zoé").unwrap();
        catalog.conn.execute("UPDATE faces SET sharpness = 0.123 WHERE id = ?1", [faces[0]]).unwrap();
        assert!(catalog.restore_faces(&states).unwrap().is_empty());
        assert_eq!(catalog.face_states(&faces, false).unwrap()[0].name.as_deref(), Some("Zoé"));
    }

    #[test]
    fn the_faces_of_trashed_photos_are_not_to_check() {
        let (mut catalog, paulette, faces) = crowd(2);
        let before = catalog.person_faces(paulette).unwrap().len();
        catalog.hide_media(&[10]).unwrap();
        let left = catalog.person_faces(paulette).unwrap();
        assert_eq!(left.len(), before - 1);
        assert!(left.iter().all(|placed| placed.id != faces[0]));
    }

    #[test]
    fn frames_discarded_as_trashed_people_are_converted() {
        let (mut catalog, paulette, other) = catalog();
        catalog.name_person(other, "Zoé").unwrap();
        catalog.trash_person(other, true).unwrap();
        catalog.conn.execute("UPDATE persons SET trashed = 1, apart = 1 WHERE id = ?1", [paulette]).unwrap();
        catalog.conn.execute_batch("ALTER TABLE faces DROP COLUMN discarded").unwrap();
        migrate(&catalog.conn).unwrap();
        let trashed: Vec<_> = catalog.people(true).unwrap().into_iter().map(|person| person.name).collect();
        assert_eq!(trashed, [Some("Zoé".to_string())]);
        assert_eq!(catalog.conn.query_row("SELECT count(*) FROM faces WHERE discarded", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn a_name_given_to_a_face_leaves_the_rest_of_its_group_unnamed() {
        let (mut catalog, _, faces) = crowd(3);
        catalog.conn.execute("UPDATE faces SET sharpness = 100", []).unwrap();
        let unnamed = |catalog: &SqliteCatalog| -> Vec<FaceId> { catalog.unnamed_faces().unwrap().into_iter().map(|(id, _)| id).collect() };
        let group = catalog.create_person().unwrap();
        let kept: Vec<FaceId> = unnamed(&catalog);
        catalog.assign_faces(&[(faces[0], group), (faces[1], group)]).unwrap();
        assert_eq!(unnamed(&catalog), [kept.clone(), vec![faces[0], faces[1]]].concat());

        catalog.give_face(faces[0], " Zoé ").unwrap();
        assert_eq!(unnamed(&catalog), [kept, vec![faces[1]]].concat());
        let zoe = catalog.people(false).unwrap().into_iter().find(|person| person.name.as_deref() == Some("Zoé")).unwrap();
        assert!(catalog.person_faces(zoe.id).unwrap().iter().all(|placed| placed.id == faces[0] && placed.confirmed));
        // Le groupe quitté peut encore rejoindre Zoé : rien ne dit que ses autres visages sont ceux d'un autre.
        assert!(catalog.refused_pairs().unwrap().is_empty());
    }

    #[test]
    fn confirmed_faces_leave_the_list_to_check() {
        let (mut catalog, paulette, _) = catalog();
        let faces = catalog.person_faces(paulette).unwrap();
        assert!(!faces.is_empty() && faces.iter().all(|placed| !placed.confirmed));
        catalog.confirm_faces(paulette + 1000, &[faces[0].id]).unwrap();
        assert!(catalog.person_faces(paulette).unwrap().iter().all(|placed| !placed.confirmed), "ce visage est celui d'une autre");
        catalog.confirm_faces(paulette, &[faces[0].id]).unwrap();
        let confirmed: Vec<FaceId> =
            catalog.person_faces(paulette).unwrap().into_iter().filter(|placed| placed.confirmed).map(|placed| placed.id).collect();
        assert_eq!(confirmed, [faces[0].id]);
    }

    #[test]
    fn naming_after_a_trashed_namesake_brings_the_person_back() {
        let (mut catalog, paulette, other) = catalog();
        catalog.name_person(paulette, "Paulette").unwrap();
        catalog.trash_person(paulette, true).unwrap();
        let kept = catalog.name_person(other, "Paulette").unwrap();
        assert!(catalog.people(false).unwrap().iter().any(|p| p.id == kept));
    }

    #[test]
    fn a_merge_can_be_undone() {
        let (mut catalog, paulette, other) = catalog();
        catalog.name_person(paulette, "Paulette").unwrap();
        catalog.name_person(other, "Zoé").unwrap();
        catalog.merge_persons(other, paulette, true).unwrap();
        assert_eq!(catalog.people(false).unwrap().len(), 1);
        assert_eq!(catalog.undoable_merges().unwrap(), 1);

        assert!(catalog.undo_merge().unwrap().is_some());
        let people = catalog.people(false).unwrap();
        let names: Vec<_> = people.iter().map(|p| (p.name.as_deref(), p.face_count)).collect();
        assert_eq!(names, vec![(Some("Paulette"), 1), (Some("Zoé"), 1)]);
        assert_eq!(catalog.undo_merge().unwrap(), None);
    }

    #[test]
    fn an_undone_merge_gives_back_the_birth_and_leaves_the_faces_gone_elsewhere() {
        let (mut catalog, paulette, zoe) = catalog();
        catalog.name_person(zoe, "Zoé").unwrap();
        catalog.set_birth(zoe, Some("2020-05-01")).unwrap();
        let face = catalog.person_faces(zoe).unwrap()[0].id;
        catalog.merge_persons(zoe, paulette, true).unwrap();
        assert_eq!(catalog.birth(paulette).unwrap().as_deref(), Some("2020-05-01"));
        let stranger = catalog.create_person().unwrap();
        catalog.assign_faces(&[(face, stranger)]).unwrap();

        let back = catalog.undo_merge().unwrap().unwrap();
        assert_eq!(catalog.birth(back).unwrap().as_deref(), Some("2020-05-01"));
        assert_eq!(catalog.birth(paulette).unwrap(), None);
        assert_eq!(catalog.person_faces(stranger).unwrap().len(), 1);
        assert!(catalog.person_faces(back).unwrap().is_empty());
    }

    #[test]
    fn a_person_can_be_removed_from_one_photo() {
        let (mut catalog, paulette, other) = catalog();
        catalog.detach_person(1, paulette).unwrap();
        assert!(catalog.media_ids(Some(paulette)).unwrap().is_empty());
        assert_eq!(catalog.media_ids(Some(other)).unwrap(), vec![1]);
        assert_eq!(catalog.faces_in(1).unwrap().len(), 2);
    }

    /// Catalogue où Paulette a `count` visages, chacun sur sa photo ; rend leurs identifiants.
    fn crowd(count: i64) -> (SqliteCatalog, PersonId, Vec<FaceId>) {
        let (mut catalog, paulette, _) = catalog();
        catalog.name_person(paulette, "Paulette").unwrap();
        let faces = (0..count)
            .map(|n| {
                catalog
                    .conn
                    .execute(
                        "INSERT INTO media(id, root_id, rel_path, kind, size, mtime, taken_at)
                         VALUES (?1, 1, ?1 || '.jpg', 0, 1, 1, '2024-01-01 00:00:00')",
                        [10 + n],
                    )
                    .unwrap();
                let face = Face { bounds: [0.0, 0.0, 0.1, 0.1], embedding: vec![1.0], crop: vec![] };
                let face = catalog.add_face(10 + n, &face).unwrap();
                catalog.assign_faces(&[(face, paulette)]).unwrap();
                face
            })
            .collect();
        (catalog, paulette, faces)
    }

    #[test]
    fn a_reset_forgets_every_face_and_asks_for_them_again() {
        let (mut catalog, _, faces) = crowd(2);
        catalog.record("faces", 1, vec![(10, vec![])]).unwrap();
        catalog.detach_face(faces[0]).unwrap();
        let waits = |catalog: &SqliteCatalog| catalog.pending("faces", 1).unwrap().iter().any(|media| media.id == 10);
        assert!(!waits(&catalog));

        catalog.reset_faces().unwrap();
        assert!(catalog.people(false).unwrap().is_empty() && catalog.people(true).unwrap().is_empty());
        assert!(catalog.assigned_faces(true).unwrap().is_empty());
        assert!(catalog.reviews_waiting().unwrap().is_empty());
        assert!(catalog.refused_faces().unwrap().is_empty());
        assert!(waits(&catalog));
    }

    #[test]
    fn a_turned_photo_keeps_its_faces_in_place_and_is_analysed_again() {
        let (mut catalog, ..) = catalog();
        catalog.record("faces", 1, vec![(1, vec![])]).unwrap();
        let top_left = catalog.face_at(1, [0.0, 0.0, 0.1, 0.1], "Zoé").unwrap().unwrap();

        catalog.turn_media(&[1], 1, false).unwrap();
        assert_eq!(catalog.media_turns(1).unwrap(), 1);
        // Le coin haut gauche est passé en haut à droite.
        assert_eq!(catalog.face_at(1, [0.9, 0.0, 0.1, 0.1], "Zoé").unwrap(), Some(top_left));
        assert_eq!(catalog.pending("faces", 1).unwrap().len(), 1);

        catalog.turn_media(&[1], 3, false).unwrap();
        assert_eq!(catalog.media_turns(1).unwrap(), 0);
        assert_eq!(catalog.face_at(1, [0.0, 0.0, 0.1, 0.1], "Zoé").unwrap(), Some(top_left));

        // Rotation écrite dans le fichier : l'index ne la compte pas une seconde fois.
        catalog.turn_media(&[1], 1, true).unwrap();
        assert_eq!(catalog.media_turns(1).unwrap(), 0);
        assert_eq!(catalog.face_at(1, [0.9, 0.0, 0.1, 0.1], "Zoé").unwrap(), Some(top_left));
    }

    #[test]
    fn the_faces_of_a_person_are_found_photo_by_photo() {
        let (catalog, paulette, faces) = crowd(3);
        assert_eq!(catalog.person_faces_on(paulette, &[11, 12]).unwrap(), faces[1..]);
        assert!(catalog.person_faces_on(paulette + 1, &[11]).unwrap().is_empty());
    }

    #[test]
    fn ten_corrections_ask_for_one_review() {
        let (mut catalog, paulette, faces) = crowd(10);
        for face in &faces[..9] {
            catalog.name_face(*face, "Zoé").unwrap();
        }
        catalog.detach_face(faces[9]).unwrap();
        assert_eq!(catalog.reviews_waiting().unwrap(), [paulette]);

        let review = catalog.review_of(paulette).unwrap();
        assert_eq!(review.name.as_deref(), Some("Paulette"));
        assert_eq!(review.faces.len(), 1);
        let names = catalog.names().unwrap();
        let with_zoe = review.refused.iter().filter(|(person, _)| names.get(person).is_some_and(|name| name == "Zoé")).count();
        assert_eq!((review.refused.len(), with_zoe), (10, 9));
        assert!(review.refused.iter().all(|(_, placed)| placed.confirmed && placed.face.refused));
    }

    #[test]
    fn a_follower_is_no_example_until_confirmed_and_a_kept_face_is_remembered() {
        let (mut catalog, paulette, faces) = crowd(3);
        let zoe = catalog.create_person().unwrap();
        let elsewhere = catalog.create_person().unwrap();
        // Le dernier n'est plus chez Paulette : le réexamen le laisse où il est.
        catalog.assign_faces(&[(faces[2], elsewhere)]).unwrap();
        let moved = catalog.follow_faces(paulette, &[(faces[0], zoe), (faces[2], zoe)]).unwrap();
        assert_eq!(moved, [(faces[0], zoe)]);
        let followed = |catalog: &SqliteCatalog, person| catalog.person_faces(person).unwrap().iter().map(|placed| placed.face.followed).collect::<Vec<_>>();
        assert_eq!(followed(&catalog, zoe), [true]);

        // Il suit Zoé dans une fusion, et devient un exemple une fois confirmé.
        catalog.name_person(zoe, "Zoé").unwrap();
        catalog.merge_persons(zoe, elsewhere, false).unwrap();
        assert_eq!(followed(&catalog, elsewhere), [true, false]);
        catalog.confirm_faces(elsewhere, &[faces[0]]).unwrap();
        assert_eq!(followed(&catalog, elsewhere), [false, false]);

        catalog.keep_faces(paulette, &[faces[1], faces[2]]).unwrap();
        let kept: Vec<FaceId> = catalog.person_faces(paulette).unwrap().into_iter().filter(|placed| placed.kept).map(|placed| placed.id).collect();
        assert_eq!(kept, [faces[1]]);
        assert!(catalog.person_faces(elsewhere).unwrap().iter().all(|placed| !placed.kept));
    }

    #[test]
    fn a_correction_during_a_review_keeps_it_waiting() {
        let (mut catalog, paulette, faces) = crowd(2);
        catalog.detach_face(faces[0]).unwrap();
        let stamp = catalog.review_of(paulette).unwrap().stamp;
        catalog.detach_face(faces[1]).unwrap();
        catalog.finish_review(paulette, stamp).unwrap();
        assert_eq!(catalog.reviews_waiting().unwrap(), [paulette]);

        let stamp = catalog.review_of(paulette).unwrap().stamp;
        catalog.finish_review(paulette, stamp).unwrap();
        assert!(catalog.reviews_waiting().unwrap().is_empty());
        // De nouvelles photos sont arrivées : les personnes corrigées repassent.
        catalog.review_corrected().unwrap();
        assert_eq!(catalog.reviews_waiting().unwrap(), [paulette]);
    }

    #[test]
    fn a_refused_lookalike_is_remembered_until_the_user_merges_it() {
        let (mut catalog, paulette, faces) = crowd(2);
        let other = catalog.create_person().unwrap();
        catalog.assign_faces(&[(faces[0], other)]).unwrap();
        assert!(catalog.refused_pairs().unwrap().is_empty());

        catalog.refuse_lookalike(paulette, other).unwrap();
        assert_eq!(catalog.refused_pairs().unwrap(), [(paulette, other)]);
        assert_eq!(catalog.reviews_waiting().unwrap(), [paulette]);
        // Refuser n'est pas ranger : le visage reste un exemple incertain.
        assert!(catalog.confirmed_faces().unwrap().is_empty());

        // L'utilisateur se ravise et fusionne quand même : le refus tombe.
        catalog.merge_persons(other, paulette, true).unwrap();
        assert!(catalog.refused_pairs().unwrap().is_empty());
        assert!(catalog.refused_faces().unwrap().is_empty());
    }

    #[test]
    fn a_face_given_back_is_no_longer_refused() {
        let (mut catalog, paulette, faces) = crowd(1);
        catalog.name_face(faces[0], "Zoé").unwrap();
        catalog.name_face(faces[0], "Paulette").unwrap();
        // Zoé, vidée, attend son réexamen ; rien ne reste retiré à Paulette.
        assert!(catalog.review_of(paulette).unwrap().refused.is_empty());
        let refused: i64 = catalog.conn.query_row("SELECT count(*) FROM face_rejections", [], |r| r.get(0)).unwrap();
        assert_eq!(refused, 1);
    }

    #[test]
    fn a_reanalysed_face_keeps_what_the_user_said() {
        let (mut catalog, paulette, _) = crowd(0);
        let face = |x: f32| Face { bounds: [x, 0.0, 0.1, 0.1], embedding: vec![1.0], crop: vec![] };
        catalog.record("faces", 1, vec![(1, vec![Finding::Faces(vec![face(0.2)])])]).unwrap();
        let found = catalog.face_at(1, [0.2, 0.0, 0.1, 0.1], "Zoé").unwrap().unwrap();
        catalog.assign_faces(&[(found, paulette)]).unwrap();
        catalog.name_face(found, "Zoé").unwrap();

        catalog.record("faces", 2, vec![(1, vec![Finding::Faces(vec![face(0.2)])])]).unwrap();
        let review = catalog.review_of(paulette).unwrap();
        assert_eq!(review.refused.len(), 1);
        assert!(review.refused[0].1.confirmed);
    }

    #[test]
    fn favourites_and_albums_keep_a_choice_of_photos() {
        let (mut catalog, ..) = catalog();
        catalog.set_favourite(&[1], true).unwrap();
        assert_eq!(catalog.favourites().unwrap(), [1]);
        catalog.set_favourite(&[1], false).unwrap();
        assert!(catalog.favourites().unwrap().is_empty());

        let album = catalog.create_album(" Été ").unwrap();
        // Le même nom rend le même album.
        assert_eq!(catalog.create_album("Été").unwrap(), album);
        catalog.set_in_album(album, &[1, 1], true).unwrap();
        assert_eq!(catalog.album_media(album).unwrap(), [1]);
        assert_eq!(catalog.albums().unwrap()[0].count, 1);
        catalog.set_in_album(album, &[1], false).unwrap();
        assert!(catalog.album_media(album).unwrap().is_empty());
        catalog.delete_album(album).unwrap();
        assert!(catalog.albums().unwrap().is_empty());
    }

    #[test]
    fn a_trashed_person_is_hidden_until_restored() {
        let (mut catalog, kept, stranger) = catalog();
        catalog.trash_person(stranger, true).unwrap();
        assert_eq!(catalog.faces_in(1).unwrap().len(), 1);
        assert_eq!(catalog.people(true).unwrap()[0].id, stranger);
        assert!(catalog.assigned_faces(false).unwrap().iter().all(|(person, _)| *person == kept));
        assert_eq!(catalog.assigned_faces(true).unwrap().len(), 2);

        catalog.trash_person(stranger, false).unwrap();
        assert_eq!(catalog.faces_in(1).unwrap().len(), 2);
        assert!(catalog.people(true).unwrap().is_empty());
    }

    #[test]
    fn what_is_said_of_a_person_follows_her_into_a_merge() {
        let (mut catalog, paulette, other) = catalog();
        assert_eq!(catalog.birth(other).unwrap(), None);
        catalog.set_birth(other, Some("2019-03-12")).unwrap();
        catalog.record_sent(other, &[1]).unwrap();
        catalog.record_sent(other, &[1]).unwrap();
        catalog.merge_persons(other, paulette, true).unwrap();
        assert_eq!(catalog.birth(paulette).unwrap().as_deref(), Some("2019-03-12"));
        assert_eq!(catalog.sent_media(paulette).unwrap(), [1]);
        catalog.set_birth(paulette, None).unwrap();
        assert_eq!(catalog.birth(paulette).unwrap(), None);
    }

    #[test]
    fn a_portrait_carries_its_expression_once_read() {
        let (mut catalog, paulette, _) = catalog();
        let portraits = catalog.portraits(paulette).unwrap();
        assert_eq!((portraits.len(), portraits[0].media, portraits[0].expression), (1, 1, None));
        assert_eq!(portraits[0].taken_at, "2024-01-01 00:00:00");
        let seen = Expression { smile: 0.05, grimace: -0.01, blink: -0.02, gaze: 0.03 };
        catalog.record_expressions(&[(portraits[0].face, seen)]).unwrap();
        assert_eq!(catalog.portraits(paulette).unwrap()[0].expression, Some(seen));
    }

    #[test]
    fn a_chosen_cover_shows_until_it_leaves_or_the_person_grows() {
        let (mut catalog, paulette, other) = catalog();
        catalog.merge_persons(other, paulette, false).unwrap();
        catalog.name_person(paulette, "Paulette").unwrap();
        let faces: Vec<FaceId> = catalog.cover_candidates(paulette).unwrap().iter().map(|candidate| candidate.face).collect();
        catalog.conn.execute("UPDATE faces SET sharpness = 500 WHERE id = ?1", [faces[0]]).unwrap();
        let cover = |catalog: &SqliteCatalog| catalog.people(false).unwrap()[0].cover;
        // Sans choix, le plus net ; puis la vignette choisie.
        assert_eq!((cover(&catalog), catalog.stale_covers().unwrap()), (faces[0], vec![paulette]));
        catalog.set_cover(paulette, faces[1]).unwrap();
        assert_eq!((cover(&catalog), catalog.stale_covers().unwrap()), (faces[1], vec![]));
        // La vignette part chez quelqu'un d'autre : retour au plus net, choix à refaire.
        let stranger = catalog.create_person().unwrap();
        catalog.assign_faces(&[(faces[1], stranger)]).unwrap();
        assert_eq!(cover(&catalog), faces[0]);
        assert!(catalog.stale_covers().unwrap().contains(&paulette));
    }

    #[test]
    fn a_live_album_keeps_its_search() {
        let (mut catalog, ..) = catalog();
        let album = catalog.create_album("plage").unwrap();
        assert_eq!(catalog.albums().unwrap()[0].query, None);
        catalog.set_album_query(album, " Paulette à la plage ").unwrap();
        assert_eq!(catalog.albums().unwrap()[0].query.as_deref(), Some("Paulette à la plage"));
    }
}
