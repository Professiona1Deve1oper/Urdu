//! Remembers, for each account, where the message numbers are and what was sent.
//!
//! It is a file of its own next to the journal. Losing it costs no orders, only the numbering.

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use rusqlite::{Connection, OptionalExtension, Result, params};

use crate::domain::AccountId;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Numbers {
    /// The number that the next message from the client should have.
    pub next_in: u64,
    pub next_out: u64,
    /// The client was told about everything up to this event in the journal.
    pub reported: u64,
}

/// A message that has to be sent again if the client missed it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    pub number: u64,
    pub kind: String,
    pub sent_at: String,
    pub body: String,
}

#[derive(Clone)]
pub struct Store {
    db: Arc<Mutex<Connection>>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // A number must never be used twice, not even after a power cut.
        db.pragma_update(None, "synchronous", "FULL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS numbers (
                 account INTEGER PRIMARY KEY, next_in INTEGER NOT NULL,
                 next_out INTEGER NOT NULL, reported INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS sent (
                 account INTEGER, number INTEGER, kind TEXT NOT NULL, sent_at TEXT NOT NULL,
                 body TEXT NOT NULL, PRIMARY KEY (account, number)
             ) STRICT, WITHOUT ROWID;",
        )?;
        Ok(Store { db: Arc::new(Mutex::new(db)) })
    }

    /// Runs on a thread where waiting for the disk holds nobody up.
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.db.clone();
        let done = tokio::task::spawn_blocking(move || {
            work(&mut db.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
        });
        done.await.expect("saving does not panic")
    }

    pub async fn numbers(&self, account: AccountId) -> Result<Option<Numbers>> {
        self.run(move |db| {
            db.query_row(
                "SELECT next_in, next_out, reported FROM numbers WHERE account = ?1",
                [account as i64],
                |row| {
                    let number = |column| row.get(column).map(|number: i64| number as u64);
                    Ok(Numbers { next_in: number(0)?, next_out: number(1)?, reported: number(2)? })
                },
            )
            .optional()
        })
        .await
    }

    /// Saves the numbers together with the messages that go with them. `forget` starts over.
    pub async fn save(
        &self,
        account: AccountId,
        numbers: Numbers,
        messages: Vec<Sent>,
        forget: bool,
    ) -> Result<()> {
        self.run(move |db| {
            let transaction = db.transaction()?;
            if forget {
                transaction.execute("DELETE FROM sent WHERE account = ?1", [account as i64])?;
            }
            for Sent { number, kind, sent_at, body } in messages {
                transaction
                    .prepare_cached("INSERT OR REPLACE INTO sent VALUES (?1, ?2, ?3, ?4, ?5)")?
                    .execute(params![account as i64, number as i64, kind, sent_at, body])?;
            }
            let Numbers { next_in, next_out, reported } = numbers;
            transaction.execute(
                "INSERT OR REPLACE INTO numbers VALUES (?1, ?2, ?3, ?4)",
                [account as i64, next_in as i64, next_out as i64, reported as i64],
            )?;
            transaction.commit()
        })
        .await
    }

    pub async fn sent(&self, account: AccountId, from: u64, to: u64) -> Result<Vec<Sent>> {
        self.run(move |db| {
            db.prepare_cached(
                "SELECT number, kind, sent_at, body FROM sent
                 WHERE account = ?1 AND number BETWEEN ?2 AND ?3 ORDER BY number",
            )?
            .query_map([account as i64, from as i64, to as i64], |row| {
                Ok(Sent {
                    number: row.get::<_, i64>(0)? as u64,
                    kind: row.get(1)?,
                    sent_at: row.get(2)?,
                    body: row.get(3)?,
                })
            })?
            .collect()
        })
        .await
    }
}
