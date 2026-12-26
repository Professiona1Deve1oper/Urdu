//! Looks back: what an account had after any of its events.
//!
//! Balances of the past are saved nowhere. They come from replaying the events up to that moment,
//! in a second engine that nothing else uses.

use std::sync::Arc;

use thiserror::Error;
use tokio::sync::Semaphore;

use crate::{
    desk::{Desk, Stopped},
    domain::{AccountId, Engine, Error as DomainError, Money, Recorded},
};

/// How many events to read at once. The engine stands still while they are read, so it is not many.
const PIECE: usize = 5_000;

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Stopped(#[from] Stopped),
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error("could not read the saved events: {0}")]
    Unreadable(String),
}

/// Replaying takes work and memory, so only one goes on at a time.
#[derive(Clone)]
pub struct Replays(Arc<Semaphore>);

impl Default for Replays {
    fn default() -> Self {
        Replays(Arc::new(Semaphore::new(1)))
    }
}

/// An account right after one of its events.
pub struct Moment {
    /// Which of the account's events it is, starting with 1.
    pub step: usize,
    pub steps: usize,
    pub last: Recorded,
    /// The cash just before that event.
    pub cash_before: Money,
    /// Everything as it was then, except for prices, which are not saved.
    pub engine: Engine,
}

impl Replays {
    /// Without a step, it is the latest one.
    pub async fn moment(
        &self,
        desk: &Desk,
        account: AccountId,
        step: Option<usize>,
    ) -> Result<Moment, Error> {
        let (step, steps, target) = desk
            .call(move |engine| {
                engine.account(account)?;
                let events = engine.events_of(account);
                let step = step.unwrap_or(events.len());
                let target = step.checked_sub(1).and_then(|index| events.get(index));
                let target = target.ok_or(DomainError::NotFound("step"))?;
                Ok::<_, DomainError>((step, events.len(), *target))
            })
            .await??;

        let _turn = self.0.acquire().await.expect("it is never closed");
        let mut engine = Engine::default();
        loop {
            let after = engine.last_event();
            let left = usize::try_from(target - after).unwrap_or(usize::MAX);
            let piece = desk
                .saved_events(after, left.min(PIECE))
                .await?
                .map_err(|error| Error::Unreadable(error.to_string()))?;
            let work = move || -> Result<(Engine, Option<(Recorded, Money)>), String> {
                let mut last = None;
                for body in piece {
                    let event: Recorded =
                        serde_json::from_str(&body).map_err(|error| error.to_string())?;
                    if event.seq == target {
                        let cash = engine.account(account).map_or(Money::ZERO, |held| held.cash);
                        last = Some((event.clone(), cash));
                    }
                    engine.replay_next(&event);
                }
                if engine.last_event() == after {
                    return Err(format!("event {} is missing", after + 1));
                }
                Ok((engine, last))
            };
            let done = tokio::task::spawn_blocking(work).await;
            let (so_far, last) = done
                .map_err(|error| Error::Unreadable(error.to_string()))?
                .map_err(Error::Unreadable)?;
            engine = so_far;
            if let Some((last, cash_before)) = last {
                return Ok(Moment { step, steps, last, cash_before, engine });
            }
        }
    }
}
