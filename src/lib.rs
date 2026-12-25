//! Urdu: an order management system for paper trading.
//!
//! * [`domain`] holds the business rules. It does no I/O and never reads the clock.
//! * [`journal`] stores the domain's events, which are the system of record.
//! * [`desk`] runs the engine on one thread and commits events before answering.
//! * [`bot`] is an optional trading bot with an account of its own.
//! * [`market`] is the simulated market, and [`api`] is the HTTP interface.

pub mod api;
pub mod bot;
pub mod desk;
pub mod domain;
pub mod journal;
pub mod market;
