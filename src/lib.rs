//! Urdu: an order management system for paper trading.
//!
//! * [`domain`] holds the business rules. It does no I/O and never reads the clock.
//! * [`journal`] stores the domain's events, which are the system of record.
//! * [`desk`] runs the engine on one thread and commits events before answering.
//! * [`pricing`] holds the models for options, bonds and the yield curve.
//! * [`market`] is the simulated market, and [`scenario`] asks what would happen if it moved.
//! * [`performance`] looks back at how an account has done.
//! * [`past`] replays the events to show an account as it was at any moment.
//! * [`strategy`] shows what options and shares earn together.
//! * [`explain`] tells where a day's profit came from.
//! * [`report`] puts a month of an account on one page.
//! * [`export`] writes files for spreadsheets.
//! * [`hedge`] keeps accounts independent of a stock.
//! * [`bot`] is an optional trading bot with an account of its own.
//! * [`api`] is the HTTP interface, for the trading screen and simple programs.
//! * [`fix`] is the interface for trading programs, in the format that banks and brokers use.

pub mod api;
pub mod bot;
pub mod desk;
pub mod domain;
pub mod explain;
pub mod export;
pub mod fix;
pub mod hedge;
pub mod journal;
pub mod market;
pub mod past;
pub mod performance;
pub mod pricing;
pub mod report;
pub mod scenario;
pub mod strategy;
