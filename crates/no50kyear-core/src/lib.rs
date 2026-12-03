// SPDX-License-Identifier: MIT OR Apache-2.0

//! Domain types shared by every crate. No I/O happens here.

pub mod automation;
pub mod catalog;
pub mod config;
pub mod connection;
pub mod decimal;
pub mod document;
pub mod error;
pub mod expr;
pub mod format;
pub mod i18n;
pub mod icon;
pub mod mail;
pub mod page;
pub mod print;
pub mod rich;
pub mod seal;
pub mod share;
pub mod sync;
pub mod value;

pub use error::{Error, ErrorKind, FieldError};
