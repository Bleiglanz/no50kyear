// SPDX-License-Identifier: MIT OR Apache-2.0

//! The `meta` catalog in the database: connections, migrations, loading and
//! the per-workspace cache.

pub mod cache;
pub mod db;
pub mod load;
pub mod migrate;
#[cfg(feature = "testing")]
pub mod testing;

pub use cache::CatalogCache;
pub use db::Db;
