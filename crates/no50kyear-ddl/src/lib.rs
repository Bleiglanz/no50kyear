// SPDX-License-Identifier: MIT OR Apache-2.0

//! Everything that changes structure: organizations, workspaces and apps
//! ([`structure`]); tables and fields follow with the DDL engine (1.6).
//!
//! This crate works on the pool of `no50kyear_owner`, which bypasses row-level
//! security. Every function therefore asks the database who the caller is
//! (the session functions `meta.ctx_*`, ADR 2 §1) and checks the right
//! itself before it writes.

pub mod backup;
pub mod bi;
pub mod bundle;
pub mod diagram;
pub mod documents;
pub mod engine;
pub mod followup;
pub mod history;
pub mod proposal;
pub mod restore;
pub mod structure;
pub mod templates;
