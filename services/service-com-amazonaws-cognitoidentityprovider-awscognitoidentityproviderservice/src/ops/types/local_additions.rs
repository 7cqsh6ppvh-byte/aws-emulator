// SPDX-License-Identifier: CC0-1.0

//! One name for everything this crate declares from its OWN overlay model rather
//! than from the published model snapshot: the `CSSUrl` a rendered hosted UI
//! customization publishes its stored style sheet at
//! ([`super::ui_customization_wire`]), the machine-to-machine authentication
//! flow `GetClientToken` requires ([`super::client_auth_flow_wire`]) and the
//! account-level limit whose provisioned rate is reported only once the account
//! has set one ([`super::limit_wire`]).
//!
//! Each is declared in its own module beside the rendered types, because each
//! belongs with the shapes it is reached through; this module is where a reader
//! finds the whole set, and `smithy-model/LOCAL-ADDITIONS.md` says what AWS does
//! for each and when the local declaration should give way to a refreshed
//! snapshot.
#![allow(unused_imports)]

pub use super::client_auth_flow_wire::*;
pub use super::limit_wire::*;
pub use super::ui_customization_wire::*;
