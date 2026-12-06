// SPDX-License-Identifier: CC0-1.0

//! Superseded by `unbuilt_locale_session_read.rs`.
//!
//! This suite asserted that reading or removing a session needed no model behind
//! the locale it is addressed in, which is the rule in force: `GetSession` and
//! `DeleteSession` resolve the session the four `@httpLabel` values key and
//! report the lookup miss in Amazon Lex V2's own sentence for an absent session,
//! while needing a BUILT locale belongs to the three calls that interpret an
//! utterance or seed a dialog state. That rule, and the unbuilt-locale rows that
//! used to live here, are asserted over their own table in
//! `unbuilt_locale_session_read.rs`, beside the address rows of
//! `session_address_resolution.rs`; nothing is left to assert here.
