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
//! The `ItemResponse` a TRANSACTIONAL read hands each read back through states those two facts
//! as well, and the two readers that answer in that envelope state them DIFFERENTLY, which is
//! why both rules live here. A PartiQL read transaction states them exactly as a single-item
//! read does: the optional `Item` member is there wherever the key held an item, holding the
//! map that read projected to ([`reported_item`]). `TransactGetItems` carries the member only
//! where the read came to a PAIR, so a slot that projected nothing is the structure with
//! nothing in it whichever way it came to nothing ([`item_response_item`]).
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
/// It holds for the `Item` member of the `ItemResponse` a PARTIQL read transaction reports as
/// well — the `Responses` of `ExecuteTransaction` — which states those same two facts in the
/// same two places: "If a requested item could not be retrieved, the corresponding
/// ItemResponse object is Null, or if the requested item has no projected attributes, the
/// corresponding ItemResponse object is an empty Map" (`TransactGetItems$Responses`). So a
/// slot whose key held no item carries no member at all, and a slot whose item the
/// projection named no location of carries the member holding the map with nothing in it; a
/// caller reading `Responses` tells the two apart by whether the member is there, exactly as
/// it does on a `GetItem`.
///
/// `TransactGetItems` is the ONE read that states it on another rule
/// ([`item_response_item`]), which is why that rule is worded once, beside this one.
pub fn reported_item(item: Option<Item>, projection: Option<&[DocumentPath]>) -> Option<Item> {
    match (item, projection) {
        (Some(item), Some(paths)) => Some(project_paths(&item, paths)),
        (item, _) => item,
    }
}

/// The `Item` member of the `ItemResponse` a `TransactGetItems` slot is reported through:
/// [`reported_item`]'s answer, kept only where that read came to at least one PAIR.
///
/// There the member is not the signal of whether a key held an item: a slot that came to no
/// pair is the structure with nothing in it, whether its key held no item or its projection
/// named no location of the one it held. Recorded behaviour, in the corpus this emulator is
/// replayed against: the body of a transaction whose get projected nothing of an item it FOUND
/// is `{"Responses": [{}]}`, and such a slot beside a get that did come to pairs carries no
/// member either.
///
/// So the two readers that answer in this envelope answer one slot differently, and this is the
/// only place that says so. The PartiQL read transaction states the single-item rule
/// ([`reported_item`]), where a found item whose projection named nothing of it still carries
/// the member, holding the map with nothing in it: its own recordings show that three-way shape
/// per statement. Neither rule may be given to the other reader.
pub fn item_response_item(reported: Option<Item>) -> Option<Item> {
    reported.filter(|item| !item.is_empty())
}

