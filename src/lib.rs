//! Urdu: an order management system for paper trading.
//!
//! * [`domain`] holds the business rules. It does no I/O and never reads the clock.
//! * [`journal`] stores the domain's events, which are the system of record.
//! * [`desk`] runs the engine on one thread and commits events before answering.
//! * [`market`] is the simulated market, and [`api`] is the HTTP interface.

pub mod api;
pub mod desk;
pub mod domain;
pub mod journal;
pub mod market;
