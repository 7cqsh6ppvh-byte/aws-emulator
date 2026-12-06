// SPDX-License-Identifier: CC0-1.0

//! WHAT ONE multi-get request can make the domain data plane hold, driven over the real wire
//! path: a signed request addressed to the endpoint host the control plane published.
//!
//! RULE: a multi-get body names the ADDRESSES to read, not the bytes they come to — the same
//! document may be named by every address, and each address is answered with that document's
//! whole source — so the plane bounds what the ANSWER may come to over all of a request's
//! entries, refusing a request past that ceiling with the engine's `illegal_argument_exception`
//! envelope rather than answering it with the entries that fitted. A batch whose documents
//! stay inside the ceiling is answered in full, however many addresses it names and however
//! often it repeats one of them.
//!
//! So the cases are the two sides of the one ceiling, with the request body itself held tiny
//! throughout: a batch that repeats one large document few enough times to stay inside it (the
//! answer carries every entry), and the same batch repeated often enough to pass it (the
//! request is refused). The entry count is derived from the document's own size and the
//! ceiling the plane states, not written as a number, so the rows follow the bound rather than
//! one measurement of it.
//!
//! The harness, the domain create and the data-plane request builders are this crate's own
//! ([`crate::domain_lifecycle`], [`crate::data_source_registry`],
//! [`crate::domain_rest_data_plane`]); this suite adds no second copy of any of them.

use serde_json::{json, Value};

use crate::data_source_registry::created_domain;
use crate::domain_lifecycle::{Answer, Emulator, DEFAULT_ACCESS_KEY_ID};
use crate::domain_rest_data_plane::{endpoint_of, error_type, rest};

/// The index the one large document is written into.
const INDEX: &str = "amplify";

/// The id it is written under, which every address of both cases names.
const DOCUMENT_ID: &str = "large-1";

/// The most bytes the whole answer may carry, over every entry — the ceiling the plane holds
/// a request to (`service::domain_rest::multi_get::MAX_ANSWER_BYTES`), a multiple of what one
/// document may run to.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;

/// How large the stored document's one field is: within the bytes one document may run to
/// (`state::ingest::MAX_DOCUMENT_BYTES`, 1 MiB) and within the bytes one request body may
/// carry, so the write itself is served.
const FIELD_BYTES: usize = 768 * 1024;

/// The engine's error type for a request this cluster's own bounds refuse.
const ILLEGAL_ARGUMENT: &str = "illegal_argument_exception";

/// A domain holding one document of [`FIELD_BYTES`], and the endpoint host it published.
async fn given_large_document() -> (Emulator, String) {
    let emulator = Emulator::new();
    created_domain(&emulator, "mget-answer-bound").await;
    let host = endpoint_of(&emulator, "mget-answer-bound");
    let written = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "PUT",
        &format!("/{INDEX}/_doc/{DOCUMENT_ID}"),
        Some(json!({ "filler": "x".repeat(FIELD_BYTES) })),
    )
    .await;
    assert!(
        written.status == 200 || written.status == 201,
        "case the seeded large write: expected it taken, got {} with {:?}",
        written.status,
        written.body
    );
    (emulator, host)
}

/// One `POST /{index}/_mget` naming [`DOCUMENT_ID`] `addresses` times — a body of a few bytes
/// per address, whatever the document it names comes to.
async fn repeated(emulator: &Emulator, host: &str, addresses: usize) -> Answer {
    let ids: Vec<Value> = (0..addresses).map(|_| json!(DOCUMENT_ID)).collect();
    rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        "POST",
        &format!("/{INDEX}/_mget"),
        Some(json!({ "ids": ids })),
    )
    .await
}

/// RULE: a batch whose answer stays inside the ceiling is answered in full — one entry per
/// address, each the stored document — and a batch whose answer would pass it is refused with
/// the engine's own illegal-argument envelope instead of being answered in part.
#[tokio::test]
async fn a_multi_get_answers_at_most_the_bytes_the_plane_holds_one_request_to() {
    let (emulator, host) = given_large_document().await;

    // How many entries of this document fit inside the ceiling, derived from the ceiling and
    // the document rather than written as a number: one short of it is served, and enough to
    // pass it is refused.
    let fitting = MAX_ANSWER_BYTES / FIELD_BYTES;

    let served = repeated(&emulator, &host, fitting / 2).await;
    let entries = served.body["docs"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        (served.status, entries.len()),
        (200, fitting / 2),
        "case \"a batch inside the answer ceiling\": expected one entry per address, got {} \
         with {} entries",
        served.status,
        entries.len()
    );
    assert_eq!(
        entries
            .first()
            .map(|entry| entry["_source"]["filler"].as_str().unwrap_or_default().len()),
        Some(FIELD_BYTES),
        "case \"a batch inside the answer ceiling\": expected each entry to carry the stored \
         document, got {:?}",
        entries.first()
    );

    let refused = repeated(&emulator, &host, fitting + 4).await;
    assert_eq!(
        (refused.status, error_type(&refused)),
        (400, ILLEGAL_ARGUMENT.to_string()),
        "case \"a batch past the answer ceiling\": expected the request refused rather than \
         answered in part, got {} with {:?}",
        refused.status,
        refused.body["error"]
    );
    assert!(
        refused.body["docs"].is_null(),
        "case \"a batch past the answer ceiling\": a refused request answers no entry, got {:?}",
        refused.body
    );
}
