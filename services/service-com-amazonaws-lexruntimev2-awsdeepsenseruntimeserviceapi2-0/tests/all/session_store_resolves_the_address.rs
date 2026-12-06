// SPDX-License-Identifier: CC0-1.0

//! Superseded by `session_report_resolves_the_session.rs`.
//!
//! This suite asserted that a session read or delete resolved the session
//! against this runtime's own store and nothing else, which is the rule in
//! force: Amazon Lex V2 keys a session by the four `@httpLabel` values and
//! reports the lookup miss without first proving the address exists, so whatever
//! the first three labels name — including a locale that exists and was never
//! built — a `sessionId` nothing stored there is the absent-session sentence.
//! That rule, the address rows that used to live here and the round trip through
//! a resolving address are asserted in `session_report_resolves_the_session.rs`
//! and `session_address_resolution.rs`; nothing is left to assert here.
