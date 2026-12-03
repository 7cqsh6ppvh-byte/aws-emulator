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
//! ONE optional member, and it states them the same way the single-item reads do: "If a requested
//! item could not be retrieved, the corresponding ItemResponse object is Null, or if the requested
//! item has no projected attributes, the corresponding ItemResponse object is an empty Map"
//! (`TransactGetItems$Responses`). A key that held no item is the slot with no member at all, and
//! an item that WAS retrieved carries the member holding the map it projected to — the empty one
//! where the projection named no location of it ([`item_response_item`]). Both readers that answer
//! in that envelope report it alike, so the slot shape says the same thing whichever of them
//! answered.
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
/// What the `ItemResponse` of a TRANSACTIONAL read reports is the same map under the same rule,
/// stated by the envelope rather than by a member of its own ([`item_response_item`]).
pub fn reported_item(item: Option<Item>, projection: Option<&[DocumentPath]>) -> Option<Item> {
    match (item, projection) {
        (Some(item), Some(paths)) => Some(project_paths(&item, paths)),
        (item, _) => item,
    }
}

/// The `Item` member of the `ItemResponse` a TRANSACTIONAL read reports for one slot, over the
/// map `projected` holds: the map itself wherever the slot's key held an item — the one with
/// nothing in it included — and `None` for a key that held none.
///
/// `ItemResponse` carries one optional `Item` and nothing else
/// (`smithy_query(query="shape", shape="ItemResponse")`), so whether that member is THERE is all
/// the envelope has to say which of two conditions a slot is in, and its documentation names both:
/// "If a requested item could not be retrieved, the corresponding ItemResponse object is Null, or
/// if the requested item has no projected attributes, the corresponding ItemResponse object is an
/// empty Map" (`TransactGetItems$Responses`). The two are different answers: a slot whose key
/// could not be retrieved at all is the object with nothing in it — no member — while a slot whose
/// item WAS retrieved and projected to no attribute carries the member holding the empty map, so a
/// client reading the slots positionally can still tell the key that holds nothing from the item
/// its projection said nothing about.
///
/// `projected` already states which condition a slot is in, because a single-item read reports
/// nothing at all for a key that held no item and the map it projected to for one that did
/// ([`reported_item`]): the ABSENT map is the key that held nothing, the EMPTY map is the
/// projection that named nothing. So the member is that map as it stands — which is also what a
/// read that reports an `Item` member of its own (`GetItem`) or its items as a LIST (`Query`,
/// `Scan`, a batched read's per-table list) reports.
///
/// The one rule BOTH readers that answer in that envelope keep — `TransactGetItems` and the
/// PartiQL read transaction — so neither can disagree with the other about what a slot's shape
/// says about the key it read. It transforms nothing: the map a single-item read came to IS the
/// member, and this exists to state that in one place and to give both readers one site to go
/// through rather than two readings to drift apart.
pub fn item_response_item(projected: Option<Item>) -> Option<Item> {
    projected
}
