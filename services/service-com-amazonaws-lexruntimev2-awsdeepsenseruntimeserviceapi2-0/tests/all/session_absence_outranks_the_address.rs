// SPDX-License-Identifier: CC0-1.0

//! Superseded by `session_address_outranks_the_absence.rs`.
//!
//! This suite asserted that a call reporting or removing a session answered the
//! absent session whatever the address it carried named, which the model
//! contradicts: a bot or alias id that does not exist, and a locale that does not
//! exist in the bot or is not enabled for the alias, are documented failure
//! conditions of `GetSession` and `DeleteSession` themselves, so an address this
//! runtime cannot serve is refused AS the address and the absent session is only
//! what an address that resolves can answer. The rows that used to live here —
//! several labels naming nothing at once, the repeated call, and the session the
//! clock dropped — are asserted under that rule in
//! `session_address_outranks_the_absence.rs`; nothing is left to assert here.
