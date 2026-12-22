//! Ce que l'utilisateur a dit d'une personne pour ses souvenirs : sa date de
//! naissance, et les photos déjà envoyées de sa part.

use crate::domain::{MediaId, PersonId};
use rusqlite::{Connection, OptionalExtension, params};

pub fn birth(conn: &Connection, person: PersonId) -> rusqlite::Result<Option<String>> {
    let birth = conn.query_row("SELECT birth FROM persons WHERE id = ?1", [person], |r| r.get(0)).optional()?;
    Ok(birth.flatten())
}

pub fn set_birth(conn: &Connection, person: PersonId, birth: Option<&str>) -> rusqlite::Result<()> {
    conn.execute("UPDATE persons SET birth = ?2 WHERE id = ?1", params![person, birth]).map(drop)
}

pub fn sent(conn: &Connection, person: PersonId) -> rusqlite::Result<Vec<MediaId>> {
    conn.prepare("SELECT media_id FROM sent_media WHERE person_id = ?1")?.query_map([person], |r| r.get(0))?.collect()
}

pub fn record_sent(conn: &mut Connection, person: PersonId, ids: &[MediaId]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    for id in ids {
        tx.execute("INSERT OR IGNORE INTO sent_media(person_id, media_id) VALUES (?1, ?2)", params![person, id])?;
    }
    tx.commit()
}
