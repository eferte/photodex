//! Portraits d'une personne et expression lue sur chacun.

use crate::domain::portraits::{Expression, Portrait};
use crate::domain::{FaceId, PersonId};
use rusqlite::{Connection, params};

pub fn of(conn: &Connection, person: PersonId) -> rusqlite::Result<Vec<Portrait>> {
    conn.prepare(
        "SELECT f.id, f.media_id, m.taken_at, f.x, f.y, f.w, f.h, f.sharpness, e.smile, e.grimace, e.blink, e.gaze
         FROM faces f
         JOIN media m ON m.id = f.media_id AND m.missing = 0 AND m.kind = 0
         LEFT JOIN face_expressions e ON e.face_id = f.id
         WHERE f.person_id = ?1
         ORDER BY m.taken_at, f.id",
    )?
    .query_map([person], |r| {
        let smile: Option<f32> = r.get(8)?;
        let expression = match smile {
            Some(smile) => Some(Expression { smile, grimace: r.get(9)?, blink: r.get(10)?, gaze: r.get(11)? }),
            None => None,
        };
        Ok(Portrait {
            face: r.get(0)?,
            media: r.get(1)?,
            taken_at: r.get(2)?,
            bounds: [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?],
            sharpness: r.get(7)?,
            expression,
        })
    })?
    .collect()
}

pub fn record_expressions(conn: &mut Connection, read: &[(FaceId, Expression)]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    for (face, seen) in read {
        tx.execute(
            "INSERT OR REPLACE INTO face_expressions(face_id, smile, grimace, blink, gaze) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![face, seen.smile, seen.grimace, seen.blink, seen.gaze],
        )?;
    }
    tx.commit()
}
