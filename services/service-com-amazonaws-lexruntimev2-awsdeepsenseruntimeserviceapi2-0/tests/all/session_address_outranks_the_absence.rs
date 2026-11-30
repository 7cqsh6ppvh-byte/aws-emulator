// SPDX-License-Identifier: CC0-1.0

//! Superseded by `session_absence_outranks_the_address.rs`.
//!
//! This suite asserted that a call reporting or removing a session refused an address this
//! runtime cannot serve AS the address, which the recorded wire answers contradict: Amazon Lex
//! V2 keys a session by the four `@httpLabel` values and reports the lookup miss without first
//! proving the address exists, so `GetSession` and `DeleteSession` answer a `botId`/`botAliasId`
//! pair that names nothing — and a locale with no built model — with the absent-session
//! sentence. The address refusals belong to the three calls that need the bot's runtime model
//! (`PutSession`, `RecognizeText`, `RecognizeUtterance`), which the superseding suite asserts
//! over the SAME addresses; the rows that used to live here — several labels naming nothing at
//! once, the repeated call, the untouched stored session and the session the clock dropped —
//! are asserted under that rule there, so nothing is left to assert here.
