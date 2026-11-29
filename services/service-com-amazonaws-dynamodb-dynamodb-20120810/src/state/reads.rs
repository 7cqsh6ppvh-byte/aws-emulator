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
//! The one place that is not how the member is decided is the `ItemResponse` a
//! TRANSACTIONAL read hands each read back through, where the PAIRS the read came to decide
//! the member and a read that came to none reports the object with nothing in it
//! ([`item_response_item`]).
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
pub fn reported_item(item: Option<Item>, projection: Option<&[DocumentPath]>) -> Option<Item> {
    match (item, projection) {
        (Some(item), Some(paths)) => Some(project_paths(&item, paths)),
        (item, _) => item,
    }
}

/// The `Item` member of an `ItemResponse` — the shape a TRANSACTIONAL read hands each of
/// its reads back through, in `TransactGetItems$Responses` and in the `Responses` of a
/// PartiQL read transaction.
///
/// There the pairs the read came to are what decides the member, not whether a key held an
/// item: an `ItemResponse` carries "a Map of the name-value pairs that are the projected
/// attributes of the requested item" and is "an empty Map" — the structure with nothing in
/// it — where "the requested item has no projected attributes"
/// (`TransactGetItems$Responses`). So the OPTIONAL `Item` member is reported only where the
/// read came to at least one pair, and the entry for a read that came to none is the empty
/// object, whether the key held no item or the projection named no location of the one it
/// held. An `Item` that is there therefore always carries something, which is what a caller
/// testing the member for "was there anything to return" reads.
pub fn item_response_item(reported: Option<Item>) -> Option<Item> {
    reported.filter(|pairs| !pairs.is_empty())
}
