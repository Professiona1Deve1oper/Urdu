//! Saves events, and the latest quotes and interest rates, in SQLite.

use std::{path::Path, time::Duration};

use rusqlite::{Connection, Result, params};

use crate::domain::{Quote, Rates, Recorded};

pub struct Journal {
    db: Connection,
}

impl Journal {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        // If another server has the file, say so soon instead of waiting the usual 5 seconds.
        db.busy_timeout(Duration::from_millis(500))?;
        // One process owns the file: a second engine writing to it would corrupt the sequence.
        db.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // Every commit reaches the disk before anyone is told that their order was accepted.
        db.pragma_update(None, "synchronous", "FULL")?;
        db.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS events (seq INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS quotes (symbol TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS rates (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
             COMMIT;",
        )?;
        Ok(Journal { db })
    }

    pub fn events(&self) -> Result<Vec<Recorded>> {
        self.read("SELECT body FROM events ORDER BY seq")
    }

    /// The next events after a number, as they were saved. Making sense of them takes longer than
    /// reading them, so that is left to the caller.
    pub fn events_after(&self, seq: u64, most: usize) -> Result<Vec<String>> {
        let mut statement = self
            .db
            .prepare_cached("SELECT body FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2")?;
        statement.query_map(params![seq as i64, most as i64], |row| row.get(0))?.collect()
    }

    pub fn quotes(&self) -> Result<Vec<Quote>> {
        self.read("SELECT body FROM quotes ORDER BY symbol")
    }

    pub fn rates(&self) -> Result<Option<Rates>> {
        Ok(self.read("SELECT body FROM rates")?.pop())
    }

    fn read<T: serde::de::DeserializeOwned>(&self, sql: &str) -> Result<Vec<T>> {
        let mut statement = self.db.prepare(sql)?;
        let rows = statement.query_map([], |row| {
            let body: String = row.get(0)?;
            serde_json::from_str(&body).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })?;
        rows.collect()
    }

    /// Saves everything in one transaction: all of it or none of it.
    pub fn save<'a>(
        &mut self,
        events: &[Recorded],
        quotes: impl Iterator<Item = &'a Quote>,
        rates: &Rates,
    ) -> Result<()> {
        let transaction = self.db.transaction()?;
        {
            let mut insert =
                transaction.prepare_cached("INSERT INTO events (seq, body) VALUES (?1, ?2)")?;
            for event in events {
                insert.execute(params![event.seq as i64, to_json(event)?])?;
            }
            let mut upsert = transaction.prepare_cached(
                "INSERT INTO quotes (symbol, body) VALUES (?1, ?2)
                 ON CONFLICT (symbol) DO UPDATE SET body = excluded.body",
            )?;
            for quote in quotes {
                upsert.execute(params![quote.symbol, to_json(quote)?])?;
            }
            transaction.execute(
                "INSERT INTO rates (id, body) VALUES (1, ?1)
                 ON CONFLICT (id) DO UPDATE SET body = excluded.body",
                params![to_json(rates)?],
            )?;
        }
        transaction.commit()
    }
}

fn to_json(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}
