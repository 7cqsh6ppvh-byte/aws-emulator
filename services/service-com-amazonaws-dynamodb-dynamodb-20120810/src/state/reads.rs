// SPDX-License-Identifier: CC0-1.0

//! What a SINGLE-ITEM read reports: `GetItem`, and the per-element reads of
//! `BatchGetItem` and `TransactGetItems`.
//!
//! Those three differ from `Query` and `Scan` in having no page, no index and no filter:
//! one key addresses one item, so all that is left of what the read REPORTS is the
//! projection the request carried. The projection itself is read by the one reader every
//! read of this service reads it with ([`super::requested_projection`]) and applied by
//! the one that applies it ([`super::project_paths`]); this file is only where the two
//! meet for a single item, so the three handlers state that once rather than three times.
//!
//! What such a read reports of the item and whether the key held one at all are two
//! different facts: whether there is an item at the key decides whether anything is
//! reported, and the projection decides only the CONTENTS of what is reported — the map
//! with nothing in it, when it names no location of the item it was applied to.
//!
//! The `ItemResponse` a TRANSACTIONAL read hands each read back through states those two facts in
//! ONE place instead of two: the envelope itself is the empty object for a read that came to no
//! pair, whether its key held no item or its projection named no location of the item it found
//! ([`item_response_item`]), and carries its optional `Item` member only where the read came to a
//! pair.
//!
//! A file of its own beside the item store rather than inside it, for the reason the
//! other read modules are: this is about what one REQUEST reports, not about what the
//! store holds. It is re-exported up to `crate::state`, so every caller names it
//! `crate::state::…`.

use super::{project_paths, DocumentPath, Item};

/// The `Item` a single-item read reports: what `projection` names of the item the key
/// addressed, or the whole item when the request named no projection — "If no attribute
/// names are specified, then all attributes are returned"
/// (`Get$ProjectionExpression`).
///
/// Whether there is an item at the key is the ONLY thing that decides whether there is
/// anything to report: "If there is no matching item, GetItem does not return any data and
/// there will be no Item element in the response" (`GetItem`). What the projection names
/// decides only the CONTENTS of what is reported, so an item that was found but whose
/// projection names no location of it is reported as the map with nothing in it that it
/// projected to.
///
/// The same holds for a read that reports its items as a LIST — `Query`, `Scan` and the
/// per-table list of a batched read: an element that projected nothing is still an element.
///
/// What the `ItemResponse` of a TRANSACTIONAL read reports is decided one step further on, by the
/// ENVELOPE rather than by the member: "If a requested item could not be retrieved, the
/// corresponding ItemResponse object is Null, or if the requested item has no projected
/// attributes, the corresponding ItemResponse object is an empty Map"
/// (`TransactGetItems$Responses`) — so there a read that came to no pair reports the empty object
/// and the member is absent, whether the key held no item or the projection named no location of
/// the item it found ([`item_response_item`]).
pub fn reported_item(item: Option<Item>, projection: Option<&[DocumentPath]>) -> Option<Item> {
    match (item, projection) {
        (Some(item), Some(paths)) => Some(project_paths(&item, paths)),
        (item, _) => item,
    }
}

/// The `Item` member of the `ItemResponse` a TRANSACTIONAL read reports for one slot, over the
/// pairs `projected` holds — what that slot's read came to, or `None` for a read that came to no
/// pair at all.
///
/// The ENVELOPE states this where the member does not: "If a requested item could not be
/// retrieved, the corresponding ItemResponse object is Null, or if the requested item has no
/// projected attributes, the corresponding ItemResponse object is an empty Map"
/// (`TransactGetItems$Responses`) — it is the `ItemResponse` OBJECT that is the empty map for a
/// read that projected nothing, and `ItemResponse` carries one optional `Item` and nothing else
/// (`smithy_query(query="shape", shape="ItemResponse")`), so the object with nothing in it is the
/// object whose member is ABSENT. A slot therefore carries the member exactly where its read came
/// to at least one name-value pair: a key that held no item and an item the projection named no
/// location of both report the empty object, which is what a transactional read's recorded answers
/// carry for either.
///
/// This is the one rule BOTH readers that answer in that envelope keep — `TransactGetItems` and
/// `ExecuteTransaction` — so neither can disagree with the other about what an empty slot looks
/// like. It is a rule of the envelope alone: a read that reports an `Item` member of its own
/// (`GetItem`) or its items as a LIST (`Query`, `Scan`, a batched read's per-table list) reports
/// what it projected as it stands ([`reported_item`]), because there the presence of the item is
/// what the member states.
pub fn item_response_item(projected: Option<Item>) -> Option<Item> {
    projected.filter(|pairs| !pairs.is_empty())
}
