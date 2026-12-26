//! Runs the engine on a thread of its own, handling one request at a time.
//!
//! Two orders can therefore never spend the same cash. Requests that arrive together share one
//! commit, and nobody gets an answer until the commit is on disk.

use std::{
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use thiserror::Error;
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    domain::{Engine, Quote},
    journal::Journal,
};

const QUEUE: usize = 1_024;
const MAX_BATCH: usize = 256;

type Reply = Box<dyn FnOnce() + Send>;
type Job = Box<dyn FnOnce(&mut Engine, &Journal) -> Reply + Send>;

#[derive(Clone)]
pub struct Desk {
    jobs: mpsc::Sender<Job>,
    changes: watch::Receiver<()>,
}

/// The engine stopped because it could not save. Restarting recovers from the journal.
#[derive(Debug, Error)]
#[error("the order engine is not running")]
pub struct Stopped;

impl Desk {
    /// Rebuilds the engine from the journal and starts it.
    pub fn start(journal: Journal) -> rusqlite::Result<Self> {
        let mut engine = Engine::replay(journal.events()?);
        engine.set_time(now());
        if let Some(rates) = journal.rates()? {
            engine.update_rates(rates);
        }
        // Quotes of contracts that have expired since are left behind.
        for quote in journal
            .quotes()?
            .into_iter()
            .filter(|quote| engine.is_listed(&quote.symbol))
            .collect::<Vec<_>>()
        {
            if let Err(error) = engine.update_quote(quote) {
                eprintln!("skipped a saved quote: {error}");
            }
        }
        let (jobs, inbox) = mpsc::channel(QUEUE);
        let (saved, changes) = watch::channel(());
        thread::spawn(move || run(engine, journal, inbox, saved));
        Ok(Desk { jobs, changes })
    }

    /// Tells when something was saved: an event or a new quote. It says no more than that, so
    /// whoever listens has to look what is new. It ends when the engine stops.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changes.clone()
    }

    pub async fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Engine) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        self.run(|engine, _| work(engine)).await
    }

    /// Reads events that were saved before this request, as they are in the journal.
    pub async fn saved_events(
        &self,
        after: u64,
        most: usize,
    ) -> Result<rusqlite::Result<Vec<String>>, Stopped> {
        self.run(move |_, journal| journal.events_after(after, most)).await
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Engine, &Journal) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        let (sender, receiver) = oneshot::channel();
        let job: Job = Box::new(move |engine, journal| {
            let answer = work(engine, journal);
            Box::new(move || {
                // The caller may have gone away, but the work is done and saved either way.
                let _ = sender.send(answer);
            })
        });
        self.jobs.send(job).await.map_err(|_| Stopped)?;
        receiver.await.map_err(|_| Stopped)
    }
}

fn run(
    mut engine: Engine,
    mut journal: Journal,
    mut inbox: mpsc::Receiver<Job>,
    saved: watch::Sender<()>,
) {
    let mut saved_quotes: Vec<Quote> = engine.quotes().cloned().collect();
    while let Some(first) = inbox.blocking_recv() {
        engine.set_time(now());
        let mut replies = vec![first(&mut engine, &journal)];
        while replies.len() < MAX_BATCH {
            let Ok(job) = inbox.try_recv() else { break };
            replies.push(job(&mut engine, &journal));
        }

        let events = engine.take_unsaved();
        let quotes: Vec<Quote> = engine.quotes().cloned().collect();
        let changed = quotes.iter().filter(|quote| !saved_quotes.contains(quote));
        if !events.is_empty() || quotes != saved_quotes {
            if let Err(error) = journal.save(&events, changed, engine.rates()) {
                // Memory is now ahead of the disk. Stop instead of confirming unsaved orders.
                eprintln!("could not save to the journal, stopping the engine: {error}");
                return;
            }
            saved_quotes = quotes;
            saved.send_replace(());
        }
        for reply in replies {
            reply();
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as u64)
}
