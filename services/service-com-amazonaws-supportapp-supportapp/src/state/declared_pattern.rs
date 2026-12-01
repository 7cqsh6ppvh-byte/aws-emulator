// SPDX-License-Identifier: CC0-1.0

//! Whether a value is one a member's declared `@pattern` ADMITS, decided by evaluating the
//! expression the model declares.
//!
//! A Smithy `@pattern` is an ECMA-262 regular expression, and the framework's centralized
//! constraint walk compiles one with an engine that reads several of its classes WIDER than
//! ECMA-262 does — `.` as every character except a line feed, `\s` as the Unicode
//! `White_Space` property, `\w` as the Unicode word class. The members of this service whose
//! expression that walk therefore cannot apply are taken off the request boundary
//! (`skip_validation` on the inputs that carry them, in `src/ops/types/`) and every
//! constraint they declare is applied by the handlers, through the rules in [`super`].
//!
//! This module is the ONE thing those rules need from an expression: whether it admits a
//! value. It is answered by evaluating the expression the model declares — the same text a
//! refusal clause is rendered from — with an ECMAScript-syntax engine, so the reading of
//! every class an expression names is that engine's and this crate holds no reading of its
//! own for any one of them: a member is decided by its whole declared expression instead of
//! by a per-class account of how the two engines differ, and a further class a member comes
//! to declare needs nothing added here.
//!
//! WHAT BOUNDS ONE MATCH: every expression evaluated here is a MODULE CONSTANT of [`super`],
//! never text a caller supplied, and each is ONE quantification of one character class (or of
//! the tail of one literal ARN form) anchored at both ends — no nested, alternating or
//! overlapping quantifier for a match to explore — so a match walks the value once and its
//! cost is that value's length, which the request the boundary read already bounded. The
//! compiled forms are held under those same constants as keys, so the map holds one entry per
//! expression this service declares and nothing a request chooses, and a request buys one
//! match and no compile at all.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

/// Whether `value` is a value the modelled expression `declared` admits.
///
/// `declared` is the expression as the MODEL spells it, anchors and all, and the match is a
/// FIND over the value, which is what a Smithy `@pattern` states
/// (`vendor/smithy-schema-server/src/constraints.rs`) — every expression this service applies
/// by hand brackets itself with `^` and `$`, so a find of one is the whole-value match those
/// anchors ask for.
///
/// An expression the engine cannot compile admits every value, which is the framework's own
/// treatment of an expression its walk could not apply: a caller is refused for a requirement
/// this service could evaluate, never for one it could not.
pub fn satisfies_declared_pattern(declared: &'static str, value: &str) -> bool {
    match compiled(declared) {
        Some(expression) => expression.find(value).is_some(),
        None => true,
    }
}

/// The flag every declared expression is compiled under: ECMAScript's Unicode mode, so the
/// expression and the value are read as sequences of CODE POINTS — which is how a value this
/// service stores and reports back is read everywhere else, and how the character counts a
/// declared `@length` bound is applied in are taken.
const UNICODE_MODE: &str = "u";

/// One expression as this module holds it: the compiled form, or `None` for a text the engine
/// does not compile at all — which is held too, so a text is read once either way.
type Compiled = Option<Arc<::regress::Regex>>;

/// `declared` as the ECMAScript-syntax engine compiled it, or `None` when that engine does
/// not compile the text at all.
///
/// Compiled once per expression and held, keyed by the expression's own text, so the compiled
/// form cannot drift from the text a clause quotes. Nothing expensive happens under the lock:
/// it is taken for a lookup and for an insert and never held across a compile or a match, so
/// concurrent requests do not serialise behind one.
fn compiled(declared: &'static str) -> Compiled {
    static COMPILED: LazyLock<Mutex<HashMap<&'static str, Compiled>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    if let Some(held) = locked(&COMPILED).get(declared).cloned() {
        return held;
    }
    let read = ::regress::Regex::with_flags(declared, UNICODE_MODE)
        .ok()
        .map(Arc::new);
    locked(&COMPILED)
        .entry(declared)
        .or_insert_with(|| read.clone())
        .clone()
}

/// The compiled expressions, with a poisoned lock read THROUGH: what the map holds is
/// compiled expressions of module constants, which no panic can leave half-written, so a
/// request that finds the lock poisoned is still answered by the engine rather than by a
/// panic of its own.
fn locked<T>(held: &LazyLock<Mutex<T>>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}
