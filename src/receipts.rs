use rusqlite::{params, Connection};
use std::{io, path::PathBuf};

pub fn tracked(kind: &str) -> bool {
    matches!(
        kind,
        "tap"
            | "swipe"
            | "click"
            | "tap_node"
            | "tap_point"
            | "check_click"
            | "cover_choose"
            | "studio_content"
            | "studio_refresh"
            | "feed_swipe"
            | "feed_guarded"
            | "lock"
            | "close"
            | "share_to"
            | "fill_field"
            | "text_in"
            | "hide_keyboard"
            | "text"
            | "open"
            | "home"
            | "back"
            | "recent"
            | "share"
            | "end"
    )
}

#[derive(Clone)]
pub struct Store(PathBuf);

impl Store {
    pub fn profile() -> io::Result<Self> {
        Ok(Self(crate::prefs::data_path("jobs.sqlite")?))
    }

    #[cfg(test)]
    pub(crate) fn at(path: PathBuf) -> Self {
        Self(path)
    }

    fn database(&self) -> io::Result<Connection> {
        let db = Connection::open(&self.0).map_err(io::Error::other)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS command_receipts (
            id TEXT PRIMARY KEY NOT NULL,
            phone TEXT NOT NULL,
            kind TEXT NOT NULL,
            sent INTEGER NOT NULL,
            confirmed INTEGER
        );
        CREATE INDEX IF NOT EXISTS open_receipts
            ON command_receipts(phone, sent) WHERE confirmed IS NULL;",
        )
        .map_err(io::Error::other)?;
        Ok(db)
    }

    pub fn record(&self, phone: &str, kind: &str) -> io::Result<String> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let id = format!("{:032x}", u128::from_be_bytes(random));
        self.database()?
            .execute(
                "INSERT INTO command_receipts(id, phone, kind, sent) VALUES (?1, ?2, ?3, ?4)",
                params![id, phone, kind, crate::jobs::now()],
            )
            .map_err(io::Error::other)?;
        Ok(id)
    }

    pub fn unconfirmed(&self, phone: &str) -> io::Result<Vec<String>> {
        let db = self.database()?;
        let mut query = db
            .prepare(
                "SELECT id FROM command_receipts
         WHERE phone = ?1 AND confirmed IS NULL ORDER BY sent DESC, rowid DESC LIMIT 16",
            )
            .map_err(io::Error::other)?;
        let rows = query
            .query_map([phone], |row| row.get(0))
            .map_err(io::Error::other)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)
    }

    pub fn confirm(
        &self,
        phone: &str,
        requested: &[String],
        applied: &[String],
    ) -> io::Result<usize> {
        let mut db = self.database()?;
        let tx = db.transaction().map_err(io::Error::other)?;
        let mut confirmed = 0;
        for id in applied.iter().filter(|id| requested.contains(id)) {
            confirmed += tx.execute(
            "UPDATE command_receipts SET confirmed = ?1 WHERE id = ?2 AND phone = ?3 AND confirmed IS NULL",
            params![crate::jobs::now(), id, phone],
        ).map_err(io::Error::other)?;
        }
        tx.commit().map_err(io::Error::other)?;
        Ok(confirmed)
    }
}
