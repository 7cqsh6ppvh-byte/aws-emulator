// SPDX-License-Identifier: CC0-1.0

//! One request's body READ ONCE, for every layer ahead of the operation that asks about it.
//!
//! Several layers of this front door ask a question of the body a request carried before the
//! operation is served: whether the bytes are a document of this protocol at all
//! ([`super::request_layer`]), the datatype of an attribute value standing under one of the
//! members that word it themselves ([`super::attribute_value_members`]), the collections and
//! strings a constraint clause quotes ([`super::request_constraints`],
//! [`super::submitted_collections`]), and which tables the request addressed, for the series
//! it is counted into ([`super::request_latency_metrics`],
//! [`super::throttled_request_metrics`]). Each of them reads the SAME bytes into the SAME
//! document, so reading them once is what makes the cost of serving a request a function of
//! its size and not of how many layers ask about it: a request carrying twenty-five items was
//! parsed once per layer, which is most of what serving it cost.
//!
//! The document is held for the LAST body read, and a reader is handed it only when the bytes
//! it asks about are byte-for-byte the ones held — compared, not hashed, so no two different
//! bodies can be taken for one. It is per-thread, holds one body, and is dropped as soon as a
//! body of another request takes its place: nothing here outlives the requests being served,
//! and a reader whose body is not the one held simply reads it, exactly as every reader did
//! before.

use std::cell::RefCell;
use std::sync::Arc;

use serde_json::Value;

/// What reading one body answered: the document, or the reader's own complaint about bytes
/// that are no document — which is part of the answer, because one layer reads the complaint
/// to tell a document nesting too deep from bytes that are not a document at all.
type Reading = Result<Arc<Value>, Arc<::serde_json::Error>>;

thread_local! {
    /// The last body read on this thread, with what reading it answered.
    static HELD: RefCell<Option<(Vec<u8>, Reading)>> = const { RefCell::new(None) };
}

/// `body` as a document, read once: the held reading when `body` is the body it was taken
/// from, and otherwise a fresh read of it, which becomes the held one.
pub fn read(body: &[u8]) -> Reading {
    HELD.with(|held| {
        let mut held = held.borrow_mut();
        if let Some((bytes, reading)) = held.as_ref() {
            if bytes.as_slice() == body {
                return reading.clone();
            }
        }
        let reading = ::serde_json::from_slice::<Value>(body)
            .map(Arc::new)
            .map_err(Arc::new);
        *held = Some((body.to_vec(), reading.clone()));
        reading
    })
}

/// The same reading for a layer that has nothing to say about bytes it cannot read.
pub fn document(body: &[u8]) -> Option<Arc<Value>> {
    read(body).ok()
}
