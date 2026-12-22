//! Vignette de chaque personne : le visage choisi pour la représenter.

use super::embedding_from_sql;
use crate::domain::faces::Candidate;
use crate::domain::{FaceId, PersonId};
use rusqlite::{Connection, params};

/// Personnes dont la vignette est à choisir : jamais choisie, partie chez
/// quelqu'un d'autre, ou choisie quand la personne avait un quart de visages
/// en moins.
pub fn stale(conn: &Connection) -> rusqlite::Result<Vec<PersonId>> {
    conn.prepare(
        "SELECT p.id FROM persons p JOIN faces f ON f.person_id = p.id
         GROUP BY p.id
         HAVING p.cover IS NULL OR sum(f.id = p.cover) = 0 OR count(*) * 4 >= p.covered * 5",
    )?
    .query_map([], |r| r.get(0))?
    .collect()
}

pub fn candidates(conn: &Connection, person: PersonId) -> rusqlite::Result<Vec<Candidate>> {
    conn.prepare(
        "SELECT f.id, f.embedding, f.sharpness
         FROM faces f JOIN media m ON m.id = f.media_id AND m.missing = 0
         WHERE f.person_id = ?1",
    )?
    .query_map([person], |r| {
        Ok(Candidate { face: r.get(0)?, embedding: embedding_from_sql(&r.get::<_, Vec<u8>>(1)?), sharpness: r.get(2)? })
    })?
    .collect()
}

pub fn set(conn: &Connection, person: PersonId, face: FaceId) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE persons SET cover = ?2, covered = (SELECT count(*) FROM faces WHERE person_id = ?1) WHERE id = ?1",
        params![person, face],
    )
    .map(drop)
}
