// SPDX-License-Identifier: MIT OR Apache-2.0

//! Users, passwords and sessions.
//!
//! Everything here goes through the pool of `no50kyear_auth`, the only role that
//! can read or write users and sessions (ADR 2 §1). A session is a random
//! token; the database keeps its SHA-256 only, and policies recognise the
//! request by hashing the token the request transaction sets.

pub mod account;
pub mod links;
pub mod mail;
pub mod members;
pub mod oidc;
pub mod password;
pub mod second_factor;
pub mod session;
pub mod token;
pub mod user;

pub use account::ProfileChange;
pub use mail::{Attachment, Mailer, Outgoing};
pub use members::{Accept, ApiKey, Invitation, Invited, Mailed, Member, Role};
pub use oidc::{Provider, SsoGroup};
pub use second_factor::{Device, Enrolment, SecondFactor, SessionInfo, SignIn};
pub use session::{Auth, Login, Principal, Settings};
pub use user::{NewUser, create_user, set_password};

use no50kyear_core::error::Error;

pub(crate) fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}
