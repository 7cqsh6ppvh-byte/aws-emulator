// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the domain data plane's MULTI-GET API (`_mget`), driven over the
//! real wire path: a signed request addressed to the endpoint host `DescribeDomain`
//! published, through the multi-service router, into the mounted service. What is asserted
//! is what a client sees.
//!
//! The harness, the domain create and the data-plane request builders come from
//! [`super::domain_rest_data_plane`] and [`super::data_source_registry`]; this suite adds no
//! second copy of any of them.
//!
//! The rule under test: a multi-get reads the documents its body addresses and answers HTTP
//! 200 with a `docs` array holding ONE entry per address IN REQUEST ORDER, each entry exactly
//! what a single-document read of that address answers — so a batch read cannot report a
//! document differently from a read of it on its own, and a condition that stops one address
//! being read is carried as that entry's own `error` rather than refusing the batch. A body
//! that addresses NO document (neither `docs` nor `ids`) is the one failure the whole request
//! earns, refused `400` with the engine's own validation envelope, and so is a source filter
//! past the bounds the service holds one to.
//!
//! So the assertions span a SET of inputs rather than one call, differing along what the rule
//! generalises over: the FORM the body names addresses in (`docs` with its own `_index`,
//! `docs` defaulted by the path, and `ids`), the SCOPE the request is sent at (the global
//! route and the index-scoped one), the METHOD (`GET` and `POST`, both of which the engine
//! registers), what each address resolves to (a document the index holds, an id it does not
//! hold, and an index the cluster does not hold), how many addresses one request carries
//! (one, and several in an order that is neither the stored nor the sorted one), what the
//! address asks of the source (nothing, none of it, and a field pattern), and every way a
//! body can address nothing or address it incompletely.

use serde_json::{json, Value};

use super::data_source_registry::created_domain;
use super::domain_lifecycle::{Answer, Emulator, DEFAULT_ACCESS_KEY_ID};
use super::domain_rest_data_plane::{endpoint_of, error_type, rest};

/// The domain whose data plane every case reads.
const DOMAIN: &str = "multi-get-target";

/// The index the documents are written into.
const INDEX: &str = "orders";

/// A second index, so an address naming its own `_index` is read from the index it names
/// rather than from the one the path or a sibling address named.
const OTHER_INDEX: &str = "invoices";

/// An index the cluster does not hold, so one address of a batch fails while the others are
/// answered.
const ABSENT_INDEX: &str = "ledgers";

/// The documents each index is seeded with, as `(id, source)`.
fn seeded() -> Vec<(&'static str, Value)> {
    vec![
        ("a-1", json!({ "customer": "acme", "total": 120, "note": "first" })),
        ("a-2", json!({ "customer": "globex", "total": 240, "note": "second" })),
        ("a-3", json!({ "customer": "initech", "total": 360, "note": "third" })),
    ]
}

/// Ids no index of this suite holds a document under.
const UNHELD_IDS: [&str; 2] = ["a-9", "never-written"];

/// A domain holding both indexes, each seeded with [`seeded`], and the endpoint host it
/// published.
async fn given_domain() -> (Emulator, String) {
    let emulator = Emulator::new();
    created_domain(&emulator, DOMAIN).await;
    let host = endpoint_of(&emulator, DOMAIN);
    for index in [INDEX, OTHER_INDEX] {
        let created = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            "PUT",
            &format!("/{index}"),
            None,
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case PUT /{index}: expected the index to be created, got {} with {:?}",
            created.status, created.body
        );
        for (id, source) in seeded() {
            let answer = rest(
                &emulator,
                DEFAULT_ACCESS_KEY_ID,
                &host,
                "PUT",
                &format!("/{index}/_doc/{id}"),
                Some(source),
            )
            .await;
            assert!(
                answer.status == 200 || answer.status == 201,
                "case PUT /{index}/_doc/{id}: expected the write to be accepted, got {} with \
                 {:?}",
                answer.status,
                answer.body
            );
        }
    }
    (emulator, host)
}

/// One `GET /{index}/_doc/{id}` — the single-document read every entry of a multi-get answer
/// is asserted against.
async fn read_one(emulator: &Emulator, host: &str, index: &str, id: &str) -> Answer {
    rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        "GET",
        &format!("/{index}/_doc/{id}"),
        None,
    )
    .await
}

/// One multi-get request at `path` carrying `body`, under `method`.
async fn mget(
    emulator: &Emulator,
    host: &str,
    method: &str,
    path: &str,
    body: Value,
) -> Answer {
    rest(emulator, DEFAULT_ACCESS_KEY_ID, host, method, path, Some(body)).await
}

/// The `docs` array an answer carries, asserted to be the 200 the rule states.
fn answered_docs(answer: &Answer, case: &str) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["docs"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected a docs array, got {:?}", answer.body))
        .clone()
}

#[tokio::test]
async fn every_entry_of_a_multi_get_is_what_a_single_read_of_that_address_answers() {
    let (emulator, host) = given_domain().await;

    // The addresses one batch reads, in an order that is neither the order they were written
    // in nor the sorted one, mixing both indexes with ids the index holds and ids it does
    // not — so the answer's ORDER is the request's and not the store's.
    let addresses: Vec<(&str, &str)> = vec![
        (INDEX, "a-2"),
        (OTHER_INDEX, "a-3"),
        (INDEX, UNHELD_IDS[0]),
        (INDEX, "a-1"),
        (OTHER_INDEX, UNHELD_IDS[1]),
    ];
    let docs: Vec<Value> = addresses
        .iter()
        .map(|(index, id)| json!({ "_index": index, "_id": id }))
        .collect();

    // Both methods the engine registers the route under, and both the global route and the
    // index-scoped one: an address naming its own `_index` is read from that index whichever
    // path carried it, so the index-scoped route answers the same batch.
    for method in ["GET", "POST"] {
        for path in [
            "/_mget".to_string(),
            format!("/{INDEX}/_mget"),
            format!("/{OTHER_INDEX}/_mget"),
        ] {
            let case = format!("{method} {path} (docs naming their own index)");
            let answer = mget(
                &emulator,
                &host,
                method,
                &path,
                json!({ "docs": docs.clone() }),
            )
            .await;
            let entries = answered_docs(&answer, &case);
            assert_eq!(
                entries.len(),
                addresses.len(),
                "case {case}: expected one entry per address, got {:?}",
                answer.body
            );
            for (at, (index, id)) in addresses.iter().enumerate() {
                let single = read_one(&emulator, &host, index, id).await;
                assert_eq!(
                    entries.get(at),
                    Some(&single.body),
                    "case {case}: entry {at} must be what GET /{index}/_doc/{id} answers \
                     ({:?}), got {:?}",
                    single.body,
                    entries.get(at)
                );
            }
        }
    }
}

#[tokio::test]
async fn the_index_the_path_names_defaults_the_addresses_that_name_none() {
    let (emulator, host) = given_domain().await;

    // `docs` whose entries name no `_index`, and the `ids` form, are both read from the
    // index the PATH named — so the two forms address the same documents and answer alike,
    // and each entry is still what the single read of it answers.
    let ids = ["a-3", "a-1", UNHELD_IDS[0]];
    for index in [INDEX, OTHER_INDEX] {
        let defaulted: Vec<Value> = ids.iter().map(|id| json!({ "_id": id })).collect();
        for (form, body) in [
            ("docs defaulted by the path", json!({ "docs": defaulted })),
            ("ids", json!({ "ids": ids })),
        ] {
            let case = format!("POST /{index}/_mget ({form})");
            let answer = mget(
                &emulator,
                &host,
                "POST",
                &format!("/{index}/_mget"),
                body,
            )
            .await;
            let entries = answered_docs(&answer, &case);
            assert_eq!(
                entries.len(),
                ids.len(),
                "case {case}: expected one entry per id, got {:?}",
                answer.body
            );
            for (at, id) in ids.iter().enumerate() {
                let single = read_one(&emulator, &host, index, id).await;
                assert_eq!(
                    entries.get(at),
                    Some(&single.body),
                    "case {case}: entry {at} must be what GET /{index}/_doc/{id} answers \
                     ({:?}), got {:?}",
                    single.body,
                    entries.get(at)
                );
            }
        }
    }
}

#[tokio::test]
async fn an_address_the_cluster_cannot_read_carries_its_own_error_and_the_batch_is_served() {
    let (emulator, host) = given_domain().await;

    // An index the cluster does not hold stops THAT address and nothing else: the answer is
    // 200, the entry carries the engine's own index-not-found error, and the entries beside
    // it are the documents they address.
    let case = "POST /_mget (one address naming an absent index)";
    let answer = mget(
        &emulator,
        &host,
        "POST",
        "/_mget",
        json!({
            "docs": [
                { "_index": ABSENT_INDEX, "_id": "a-1" },
                { "_index": INDEX, "_id": "a-1" },
            ]
        }),
    )
    .await;
    let entries = answered_docs(&answer, case);
    let failed = entries
        .first()
        .unwrap_or_else(|| panic!("case {case}: expected a first entry, got {:?}", answer.body));
    assert_eq!(
        (
            failed["_index"].as_str(),
            failed["_id"].as_str(),
            failed["error"]["type"].as_str(),
        ),
        (
            Some(ABSENT_INDEX),
            Some("a-1"),
            Some("index_not_found_exception"),
        ),
        "case {case}: expected the address to carry its own error, got {failed:?}"
    );
    assert!(
        failed["found"].is_null(),
        "case {case}: an entry that failed reports no document, got {failed:?}"
    );
    let served = read_one(&emulator, &host, INDEX, "a-1").await;
    assert_eq!(
        entries.get(1),
        Some(&served.body),
        "case {case}: the entry beside it must be the document it addresses ({:?}), got {:?}",
        served.body,
        entries.get(1)
    );
}

#[tokio::test]
async fn an_address_narrows_the_source_it_asks_for() {
    let (emulator, host) = given_domain().await;

    // `_source` on one address narrows that address's entry and nothing else: the rows are
    // the forms the member travels in — the whole source (absent and `true`), none of it,
    // one field, a list of fields, and the object naming what to include and exclude.
    let whole = read_one(&emulator, &host, INDEX, "a-1").await;
    let held = whole.body["_source"].clone();
    let rows: Vec<(&str, Value, Value)> = vec![
        ("absent", json!({}), held.clone()),
        ("true", json!({ "_source": true }), held.clone()),
        (
            "one field",
            json!({ "_source": "customer" }),
            json!({ "customer": "acme" }),
        ),
        (
            "a list of fields",
            json!({ "_source": ["customer", "total"] }),
            json!({ "customer": "acme", "total": 120 }),
        ),
        (
            "includes and excludes",
            json!({ "_source": { "includes": ["customer", "total"], "excludes": ["total"] } }),
            json!({ "customer": "acme" }),
        ),
        (
            "excludes alone",
            json!({ "_source": { "excludes": ["note", "total"] } }),
            json!({ "customer": "acme" }),
        ),
        (
            "the singular spellings",
            json!({ "_source": { "include": "customer,total", "exclude": "total" } }),
            json!({ "customer": "acme" }),
        ),
    ];
    for (form, asked, expected) in rows {
        let case = format!("POST /{INDEX}/_mget (_source {form})");
        let mut address = json!({ "_id": "a-1" });
        if let (Some(address), Some(asked)) = (address.as_object_mut(), asked.as_object()) {
            for (member, value) in asked {
                address.insert(member.clone(), value.clone());
            }
        }
        let answer = mget(
            &emulator,
            &host,
            "POST",
            &format!("/{INDEX}/_mget"),
            json!({ "docs": [address] }),
        )
        .await;
        let entries = answered_docs(&answer, &case);
        let entry = entries
            .first()
            .unwrap_or_else(|| panic!("case {case}: expected one entry, got {:?}", answer.body));
        assert_eq!(
            entry["_source"], expected,
            "case {case}: expected the source the address asked for, got {entry:?}"
        );
        assert_eq!(
            entry["found"].as_bool(),
            Some(true),
            "case {case}: the document is still reported as found, got {entry:?}"
        );
    }

    // And none of it at all: the member is left off the entry rather than carried empty.
    let case = format!("POST /{INDEX}/_mget (_source false)");
    let answer = mget(
        &emulator,
        &host,
        "POST",
        &format!("/{INDEX}/_mget"),
        json!({ "docs": [{ "_id": "a-1", "_source": false }] }),
    )
    .await;
    let entries = answered_docs(&answer, &case);
    let entry = entries
        .first()
        .unwrap_or_else(|| panic!("case {case}: expected one entry, got {:?}", answer.body));
    assert!(
        entry["_source"].is_null() && entry["found"].as_bool() == Some(true),
        "case {case}: expected the document found and no source, got {entry:?}"
    );
}

#[tokio::test]
async fn a_body_carrying_both_forms_reads_every_address_of_both() {
    let (emulator, host) = given_domain().await;

    // Both forms in ONE body: every address of both is read, and each entry is still what a
    // single read of it answers. The order the two forms are read in is the body's members'
    // own order, which is what the answer is asserted against.
    let case = format!("POST /{INDEX}/_mget (docs and ids together)");
    let answer = mget(
        &emulator,
        &host,
        "POST",
        &format!("/{INDEX}/_mget"),
        json!({
            "docs": [{ "_index": OTHER_INDEX, "_id": "a-2" }],
            "ids": ["a-1", UNHELD_IDS[0]],
        }),
    )
    .await;
    let entries = answered_docs(&answer, &case);
    let expected = [
        (OTHER_INDEX, "a-2"),
        (INDEX, "a-1"),
        (INDEX, UNHELD_IDS[0]),
    ];
    assert_eq!(
        entries.len(),
        expected.len(),
        "case {case}: expected one entry per address of both forms, got {:?}",
        answer.body
    );
    for (at, (index, id)) in expected.iter().enumerate() {
        let single = read_one(&emulator, &host, index, id).await;
        assert_eq!(
            entries.get(at),
            Some(&single.body),
            "case {case}: entry {at} must be what GET /{index}/_doc/{id} answers ({:?}), got \
             {:?}",
            single.body,
            entries.get(at)
        );
    }
}

/// One row of the refusal table: how the body fails to address a document, and the engine's
/// own answer to it.
struct Refused {
    case: &'static str,
    path: String,
    body: Value,
    /// The `error.type` the engine states it under.
    error_class: &'static str,
    /// The `error.reason` it states.
    reason: String,
}

#[tokio::test]
async fn a_source_filter_past_the_services_bounds_is_refused() {
    let (emulator, host) = given_domain().await;

    // The narrowing an address asks for is bounded on both its factors, and a request past
    // either is refused rather than served: the PATTERNS one address may name, and the
    // length of one pattern. The rows sit one past each bound, with the row AT the bound as
    // the control that the refusal is the bound's and not the filter's.
    let within: Vec<String> = (0..32).map(|at| format!("field{at}")).collect();
    let past: Vec<String> = (0..33).map(|at| format!("field{at}")).collect();
    let long_pattern = format!("{}*", "a".repeat(256));
    let longest_within = format!("{}*", "a".repeat(255));

    for (case, asked, refused) in [
        ("32 patterns", json!(within), false),
        ("33 patterns", json!(past), true),
        ("a 256-character pattern", json!([longest_within]), false),
        ("a 257-character pattern", json!([long_pattern]), true),
    ] {
        let case = format!("POST /{INDEX}/_mget (_source {case})");
        let answer = mget(
            &emulator,
            &host,
            "POST",
            &format!("/{INDEX}/_mget"),
            json!({ "docs": [{ "_id": "a-1", "_source": asked }] }),
        )
        .await;
        if refused {
            assert_eq!(
                (answer.status, error_type(&answer).as_str()),
                (400, "illegal_argument_exception"),
                "case {case}: expected the bound's own refusal, got {} with {:?}",
                answer.status,
                answer.body
            );
        } else {
            assert_eq!(
                answer.status, 200,
                "case {case}: expected the request at the bound to be served, got {} with {:?}",
                answer.status, answer.body
            );
        }
    }
}

#[tokio::test]
async fn a_body_that_addresses_nothing_is_refused_with_the_engines_validation_envelope() {
    let (emulator, host) = given_domain().await;

    let rows: Vec<Refused> = vec![
        Refused {
            case: "a body naming neither docs nor ids",
            path: "/_mget".to_string(),
            body: json!({}),
            error_class: "action_request_validation_exception",
            reason: "Validation Failed: 1: no documents to get;".to_string(),
        },
        Refused {
            case: "an empty docs array",
            path: "/_mget".to_string(),
            body: json!({ "docs": [] }),
            error_class: "action_request_validation_exception",
            reason: "Validation Failed: 1: no documents to get;".to_string(),
        },
        Refused {
            case: "an empty ids array",
            path: format!("/{INDEX}/_mget"),
            body: json!({ "ids": [] }),
            error_class: "action_request_validation_exception",
            reason: "Validation Failed: 1: no documents to get;".to_string(),
        },
        Refused {
            case: "ids with no index to read them from",
            path: "/_mget".to_string(),
            body: json!({ "ids": ["a-1", "a-2"] }),
            error_class: "action_request_validation_exception",
            reason: "Validation Failed: 1: index is missing for doc 0;2: index is missing for \
                     doc 1;"
                .to_string(),
        },
        Refused {
            case: "an address naming no id",
            path: "/_mget".to_string(),
            body: json!({ "docs": [{ "_index": INDEX }] }),
            error_class: "action_request_validation_exception",
            reason: "Validation Failed: 1: id is missing for doc 0;".to_string(),
        },
        Refused {
            case: "an address naming neither half",
            path: "/_mget".to_string(),
            body: json!({ "docs": [{}] }),
            error_class: "action_request_validation_exception",
            reason: "Validation Failed: 1: index is missing for doc 0;2: id is missing for doc \
                     0;"
                .to_string(),
        },
        Refused {
            case: "an array member that is no form of this API",
            path: "/_mget".to_string(),
            body: json!({ "documents": [{ "_index": INDEX, "_id": "a-1" }] }),
            error_class: "parsing_exception",
            reason: "unknown key [documents] for a START_ARRAY, expected [docs] or [ids]"
                .to_string(),
        },
        Refused {
            case: "an address member the API has no key for",
            path: "/_mget".to_string(),
            body: json!({ "docs": [{ "_index": INDEX, "_id": "a-1", "fields": ["total"] }] }),
            error_class: "parse_exception",
            reason: "failed to parse multi get request. unknown field [fields]".to_string(),
        },
        Refused {
            case: "an address that is not an object",
            path: "/_mget".to_string(),
            body: json!({ "docs": ["a-1"] }),
            error_class: "illegal_argument_exception",
            reason: "Could not parse multi get request. expected a json array of objects."
                .to_string(),
        },
    ];

    for row in rows {
        let case = row.case;
        let answer = mget(&emulator, &host, "POST", &row.path, row.body).await;
        assert_eq!(
            answer.status, 400,
            "case {case}: expected 400, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            (
                error_type(&answer).as_str(),
                answer.body["error"]["reason"].as_str()
            ),
            (row.error_class, Some(row.reason.as_str())),
            "case {case}: expected the engine's own refusal, got {:?}",
            answer.body
        );
    }

    // A request carrying no body at all addresses nothing either, and the engine says so as
    // the parse failure it is.
    let empty = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_mget",
        None,
    )
    .await;
    assert_eq!(
        (
            empty.status,
            error_type(&empty).as_str(),
            empty.body["error"]["reason"].as_str(),
        ),
        (400, "parse_exception", Some("request body is required")),
        "case POST /_mget (no body): expected the engine's parse failure, got {:?}",
        empty.body
    );

    // And a method the route does not take is the engine's own wrong-method answer, not a
    // path it serves nothing for.
    let wrong = mget(&emulator, &host, "PUT", "/_mget", json!({ "ids": ["a-1"] })).await;
    assert_eq!(
        wrong.status, 405,
        "case PUT /_mget: expected 405, got {} with {:?}",
        wrong.status, wrong.body
    );
}
