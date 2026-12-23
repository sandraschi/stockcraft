//! `stockcraft-core` (L1): SQLite WAL inventory store, immutable movement ledger,
//! moving-average valuation in integer cents, *Inventur* (stocktake), and `craft-biz` bus.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod calendar;
mod command;
mod forecast;
#[cfg(test)]
mod forecast_tests;
mod inbox;
mod model;
mod store;
#[cfg(test)]
mod tests;
mod tools;
mod warehouse;

pub use calendar::{calendar, easter_sunday, CalendarDay};
pub use command::{dispatch, Command, Ctx};
pub use forecast::{ForecastLine, Planning};
pub use inbox::inbox_drain;
pub use model::{
    InventurLine, Item, Lot, Movement, PickLine, PickLineInput, PickList, ReorderItem,
};
pub use store::Store;
pub use tools::tools;

use thiserror::Error;

pub const APP: &str = "stockcraft";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Error)]
pub enum StockError {
    #[error("sqlite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("invalid argument: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("insufficient stock for {sku}: have {have}, requested {need}")]
    InsufficientStock { sku: String, have: i64, need: i64 },
    #[error("bus error: {0}")]
    Bus(String),
}

pub type Result<T> = std::result::Result<T, StockError>;
