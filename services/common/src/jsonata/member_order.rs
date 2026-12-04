// SPDX-License-Identifier: CC0-1.0

//! The member ORDER the documents an expression reads write their objects in, which is
//! the order the JSON TEXT of such an object carries.
//!
//! A document arrives here as a [`Value`] whose object keeps the order it was written
//! in, and is handed to the engine as the text of that value. The engine's own object
//! ([`::jsonata_rs`]) is a hash map: it retains neither the order the text wrote its
//! members in nor the order they were inserted, and answers two different orders for two
//! reads of ONE document. So a function that writes the JSON text of a value — the
//! language's `$string` — cannot read the order off the value it is handed, and the only
//! place that order still exists is the document this seam was given.
//!
//! This module carries it across: before anything is evaluated, the documents the
//! expression will read are walked and the order each object's members are written in is
//! recorded under the SET of names that object carries ([`record`]); the serializer then
//! asks where the names it is holding are written ([`places`]). An object the engine built
//! itself — one an expression's own constructor made, with a set of names no document
//! carries — is answered with nothing, and is written in the one deterministic order left
//! (by name), so the text of a value never depends on a hash order.
//!
//! Two objects of one evaluation's documents carrying the SAME names in DIFFERENT orders
//! make that name set ambiguous, and a name set with no one order is answered with
//! nothing for the same reason. That is the limitation of keying the order by the names
//! an object carries, and it is deliberate: the engine hands a serializer a VALUE and no
//! path, and an object it rebuilt or an expression constructed is the same value whatever
//! document it came from, so a name set is the most of an identity a value has here. What
//! every case the table cannot decide falls back to is ONE order (by name) rather than
//! the engine's own, so the text of a value is always the same text twice.
//!
//! The table is a thread-local, which is how every per-evaluation reading in this seam is
//! held ([`super::clock`]): one expression is evaluated on one thread of its own, and the
//! guard [`record`] answers clears what it recorded when the evaluation is over. What it
//! costs is bounded like every other walk over a caller's document here: the walk is
//! iterative over an explicit stack, visits at most [`MAX_ORDERED_OBJECTS`] objects,
//! records no name longer than [`MAX_ORDERED_NAME_BYTES`], and answers where ONE object's
//! members are written with one lookup per member — never a scan per member, because the
//! member count is a caller's and no step of this seam may cost a square of one.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::Value;

/// How many objects of one evaluation's documents the table records.
///
/// An emulator bound: the documents are caller-sized ([`super::MAX_INPUT_BYTES`]), and
/// every object of them would be recorded under the names it carries, so the table holds
/// a bounded number of entries rather than one per object of whatever arrives.
const MAX_ORDERED_OBJECTS: usize = 4096;

/// The most bytes of ONE member name the table carries. A longer name is recorded as the
/// prefix this keeps, which can only make the name SET it belongs to ambiguous — never
/// answer a different order.
const MAX_ORDERED_NAME_BYTES: usize = 256;

thread_local! {
    /// Where the documents of the evaluation running on this thread write each object's
    /// members: one place per member name, by the set of names that object carries.
    /// `None` is a name set two objects write in two different orders, which has no one
    /// order.
    ///
    /// A name->place MAP rather than a list, so restoring one object's order costs one
    /// lookup per member it carries and not a scan of the order per member: the member
    /// count is a caller's, and no step of this seam may cost a square of one.
    static ORDERS: RefCell<HashMap<String, Option<HashMap<String, usize>>>> =
        RefCell::new(HashMap::new());
}

/// Record the member order of every object `documents` carry, and answer the guard that
/// forgets them again.
///
/// Called once per evaluation, on the thread that evaluation runs on, before anything is
/// evaluated: what the serializer asks for is the order the documents of THIS evaluation
/// carry and of no other.
pub(super) fn record<'a>(documents: impl IntoIterator<Item = &'a Value>) -> Recorded {
    let mut recorded = 0_usize;
    let mut pending: Vec<&Value> = documents.into_iter().collect();
    ORDERS.with_borrow_mut(|orders| {
        while let Some(value) = pending.pop() {
            // The walk stops where the table's room is spent: an object past it is
            // recorded nowhere, so following the document further records nothing.
            if recorded >= MAX_ORDERED_OBJECTS {
                break;
            }
            match value {
                Value::Array(items) => pending.extend(items.iter()),
                Value::Object(members) => {
                    pending.extend(members.values());
                    recorded += 1;
                    let written: HashMap<String, usize> = members
                        .keys()
                        .enumerate()
                        .map(|(place, name)| (clipped(name), place))
                        .collect();
                    let key = name_set(members.keys());
                    match orders.get(&key) {
                        // The same names in another order: the set says nothing about
                        // the order of the object the serializer is holding.
                        Some(Some(held)) if *held != written => {
                            orders.insert(key, None);
                        }
                        Some(_) => {}
                        None => {
                            orders.insert(key, Some(written));
                        }
                    }
                }
                _ => {}
            }
        }
    });
    Recorded
}

/// Where each of `names` is written in the document it was read from: one place per
/// name, in the order the names were given, or `None` when no document of this
/// evaluation carries exactly those names in one order.
///
/// One lookup per name, so restoring one object's order costs what that object's member
/// count is and no square of it. A name the recorded order does not hold — one longer
/// than the table records ([`clipped`]) — takes the last place of all, which leaves it
/// where the caller's own order put it.
pub(super) fn places(names: &[&str]) -> Option<Vec<usize>> {
    let written = of(names)?;
    Some(
        names
            .iter()
            .map(|name| {
                written
                    .get(&clipped(name))
                    .copied()
                    .unwrap_or(usize::MAX)
            })
            .collect(),
    )
}

/// Where the documents of the evaluation running on this thread write the members
/// `names`, or `None` when no document of it carries exactly those names in one order.
fn of(names: &[&str]) -> Option<HashMap<String, usize>> {
    ORDERS.with_borrow(|orders| {
        orders
            .get(&name_set(names.iter().map(|name| clipped(name))))
            .cloned()
            .flatten()
    })
}

/// The key a set of member names is recorded under: the names SORTED, each written
/// after its own length, so no two different sets of names spell one key.
///
/// Every name is held to [`MAX_ORDERED_NAME_BYTES`] as it is written into the key, so the
/// key is bounded by the member count and not by the names a caller's document chose.
fn name_set<Name: AsRef<str>>(names: impl IntoIterator<Item = Name>) -> String {
    let mut sorted: Vec<String> = names
        .into_iter()
        .map(|name| clipped(name.as_ref()))
        .collect();
    sorted.sort();
    let mut key = String::new();
    for name in sorted {
        key.push_str(&name.len().to_string());
        key.push(':');
        key.push_str(&name);
    }
    key
}

/// `name` held to [`MAX_ORDERED_NAME_BYTES`], cut at a character boundary.
fn clipped(name: &str) -> String {
    if name.len() <= MAX_ORDERED_NAME_BYTES {
        return name.to_string();
    }
    let mut end = MAX_ORDERED_NAME_BYTES;
    while end > 0 && !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}

/// The orders one evaluation recorded, forgotten when it is over: nothing one
/// evaluation's documents wrote is a later evaluation's to read.
#[derive(Debug)]
pub(super) struct Recorded;

impl Drop for Recorded {
    fn drop(&mut self) {
        ORDERS.with_borrow_mut(HashMap::clear);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    /// One row: the case, the member names asked about, and where the documents write
    /// each of those names — in the order the names are asked about.
    type Row<'a> = (&'a str, &'a [&'a str], Option<Vec<usize>>);

    /// The places answered are the ones the document writes its members at, and a name set
    /// the documents write in two orders — or do not carry at all — is answered with
    /// nothing.
    ///
    /// The rows differ along what the name set is asked about: an object of the document's
    /// root, one nested inside an array, one two documents agree on, one two documents
    /// write differently, and one no document carries.
    ///
    /// Every place asked for is read off the PARSED document rather than written out,
    /// because a `serde_json::Map` keeps the order the text was written in only where the
    /// build enables that crate's `preserve_order` feature: this module carries whatever
    /// order the document it is handed holds, which is what the rows assert.
    #[test]
    fn the_places_answered_are_the_ones_the_documents_write() {
        let first = json!({
            "outer": { "z": 1, "a": 2 },
            "listed": [{ "q": 1, "b": 2 }],
            "agreed": { "n": 1, "m": 2 },
        });
        let second = json!({ "agreed": { "n": 3, "m": 4 }, "argued": { "s": 1, "t": 2 } });
        let third = json!({ "argued": { "t": 1, "s": 2 } });
        // How the two documents that carry the SAME names write them: one order where
        // this build keeps a document's order, and the name order where it does not.
        let one_order = written(&second, "/argued") == written(&third, "/argued");

        // (case, the names asked about, where each of them is written)
        let rows: [Row<'_>; 5] = [
            (
                "an object of the document's root",
                &["a", "z"],
                Some(places_in(&first, "/outer", &["a", "z"])),
            ),
            (
                "an object inside an array",
                &["b", "q"],
                Some(places_in(&first, "/listed/0", &["b", "q"])),
            ),
            (
                "names two documents write in one order",
                &["m", "n"],
                Some(places_in(&first, "/agreed", &["m", "n"])),
            ),
            (
                "names two documents write differently",
                &["s", "t"],
                one_order.then(|| places_in(&second, "/argued", &["s", "t"])),
            ),
            ("names no document carries", &["nowhere", "either"], None),
        ];
        let _recorded = record([&first, &second, &third]);
        for (case, names, expected) in rows {
            let answered = places(names);
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// The members of the object `document` holds at the RFC 6901 pointer `at`, in the
    /// order that document writes them.
    fn written(document: &Value, at: &str) -> Vec<String> {
        document
            .pointer(at)
            .and_then(Value::as_object)
            .expect("the document carries an object there")
            .keys()
            .cloned()
            .collect()
    }

    /// Where `document` writes each of `names` in the object it holds at `at`.
    fn places_in(document: &Value, at: &str, names: &[&str]) -> Vec<usize> {
        let written = written(document, at);
        names
            .iter()
            .map(|name| {
                written
                    .iter()
                    .position(|member| member == name)
                    .expect("the object carries the name")
            })
            .collect()
    }

    /// The guard forgets what one evaluation recorded, so a later evaluation on the same
    /// thread reads nothing of it.
    #[test]
    fn what_one_evaluation_recorded_is_forgotten_with_it() {
        {
            let _recorded = record([&json!({ "z": 1, "a": 2 })]);
            assert!(
                places(&["a", "z"]).is_some(),
                "expected the places while the evaluation is live, got nothing"
            );
        }
        let answered = places(&["a", "z"]);
        assert!(
            answered.is_none(),
            "expected nothing once the evaluation is over, got {answered:?}"
        );
    }
}
