// SPDX-License-Identifier: CC0-1.0

//! WHEN a write into an index becomes visible to a SEARCH of it, driven over the real wire
//! path: a signed request through the multi-service router into the mounted service, so what
//! is asserted is what a client sees.
//!
//! ONE rule:
//!
//! > a document a write leaves in an index enters the view a `_search` reads only when a
//! > REFRESH publishes it — one the write itself asked for (`?refresh=true` or `wait_for`),
//! > one a `POST /{index}/_refresh` performed, or the one the clock owes the index at the
//! > pace its own `index.refresh_interval` asks for, which `-1` disables altogether — while a
//! > read of that document BY ID is realtime and answers it the moment the write is taken.
//!
//! The rows span what the rule generalises over: the pace the index asks for (refreshing
//! disabled, an interval of its own, and no interval at all), what the write asks for
//! (nothing, `false`, `true`, `wait_for`, the bare parameter), whether the document is the
//! first revision or one replacing a published revision, and which route took the write (the
//! document route and the bulk stream). The reader is asserted on both the search and the
//! count, since both read the same view, and the realtime read of the same document is
//! asserted in every row.
//!
//! Nothing here sleeps for a span or asserts how long one took: a row whose index asks for an
//! interval polls the CONDITION until it holds ([`super::domain_lifecycle::poll_until`]), so
//! no case depends on how fast the host runs.
//!
//! The harness is this crate's own ([`super::domain_lifecycle`],
//! [`super::domain_rest_data_plane`]); this suite adds no second copy of it.

use serde_json::{json, Value};

use super::domain_lifecycle::{poll_until, Emulator};
use super::domain_rest_data_plane::{error_type, rest_payload, rest_prefixed};

/// The document every case writes, and the id it is written under.
const DOCUMENT_ID: &str = "withheld";

/// The domain every case of this suite is served by.
const DOMAIN: &str = "refresh-visibility";

/// `CreateDomain`, asserting it was accepted.
async fn given_domain(emulator: &Emulator) {
    let answer = emulator.create(json!({ "DomainName": DOMAIN })).await;
    assert_eq!(
        answer.status, 200,
        "case CreateDomain({DOMAIN:?}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
}

/// Create `index` with the refresh pacing `interval` asks for, or with none where it names
/// none.
async fn given_index(emulator: &Emulator, index: &str, interval: Option<&str>) {
    let mut settings = json!({ "number_of_shards": 1, "number_of_replicas": 0 });
    if let Some(interval) = interval {
        settings["refresh_interval"] = json!(interval);
    }
    let created = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}"),
        Some(json!({ "settings": { "index": settings } })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case the index {index:?} ({interval:?}): expected 200 from the create, got {} with \
         {:?}",
        created.status, created.body
    );
}

/// How many hits a `_search` over `index` reports.
async fn searched(emulator: &Emulator, index: &str) -> i64 {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "GET",
        &format!("/{index}/_search"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case GET /{index}/_search: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["hits"]["total"]["value"].as_i64().unwrap_or(-1)
}

/// How many documents a `_count` over `index` reports — the same view the search reads.
async fn counted(emulator: &Emulator, index: &str) -> i64 {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "GET",
        &format!("/{index}/_count"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case GET /{index}/_count: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["count"].as_i64().unwrap_or(-1)
}

/// The document `index` holds under `id`, as a realtime read by id answers it.
async fn read_by_id(emulator: &Emulator, index: &str, id: &str) -> Value {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "GET",
        &format!("/{index}/_doc/{id}"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case GET /{index}/_doc/{id}: expected the realtime read to answer it, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body
}

/// `POST /{index}/_refresh`, asserting the cluster performed it.
async fn refreshed(emulator: &Emulator, index: &str) {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "POST",
        &format!("/{index}/_refresh"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case POST /{index}/_refresh: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
}

/// When the document a row writes becomes visible to a search of its index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visible {
    /// On the next search: the write asked for the refresh, or the index asks for no
    /// interval of its own and so is owed one at once.
    AtOnce,
    /// Only once a client asks for a refresh: the index disables refreshing.
    OnlyWhenAsked,
    /// Once the interval the index asked for has passed — polled for, never waited out.
    OnceTheIntervalHasPassed,
}

/// One row: the pacing the index asks for, the `refresh` the write carries, and when the
/// document is visible to a search.
struct Row {
    case: &'static str,
    index: &'static str,
    interval: Option<&'static str>,
    refresh: Option<&'static str>,
    visible: Visible,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "refreshing disabled, the write asking for none",
            index: "withheld-false",
            interval: Some("-1"),
            refresh: Some("false"),
            visible: Visible::OnlyWhenAsked,
        },
        Row {
            case: "refreshing disabled, the write carrying no parameter at all",
            index: "withheld-absent",
            interval: Some("-1"),
            refresh: None,
            visible: Visible::OnlyWhenAsked,
        },
        Row {
            case: "refreshing disabled, the write asking for the refresh",
            index: "published-true",
            interval: Some("-1"),
            refresh: Some("true"),
            visible: Visible::AtOnce,
        },
        Row {
            case: "refreshing disabled, the write waiting for the refresh",
            index: "published-wait",
            interval: Some("-1"),
            refresh: Some("wait_for"),
            visible: Visible::AtOnce,
        },
        Row {
            case: "refreshing disabled, the parameter sent with no value",
            index: "published-bare",
            interval: Some("-1"),
            refresh: Some(""),
            visible: Visible::AtOnce,
        },
        Row {
            case: "an index asking for no interval of its own",
            index: "default-paced",
            interval: None,
            refresh: Some("false"),
            visible: Visible::AtOnce,
        },
        Row {
            case: "an index asking for an interval of its own",
            index: "paced-interval",
            interval: Some("1s"),
            refresh: Some("false"),
            visible: Visible::OnceTheIntervalHasPassed,
        },
        Row {
            case: "an index asking for its interval in milliseconds",
            index: "paced-millis",
            interval: Some("200ms"),
            refresh: Some("false"),
            visible: Visible::OnceTheIntervalHasPassed,
        },
    ]
}

#[tokio::test]
async fn a_search_reads_the_refreshed_view_while_a_read_by_id_is_realtime() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;

    for row in rows() {
        let case = row.case;
        let index = row.index;
        given_index(&emulator, index, row.interval).await;
        let path = match row.refresh {
            None => format!("/{index}/_doc/{DOCUMENT_ID}"),
            Some("") => format!("/{index}/_doc/{DOCUMENT_ID}?refresh"),
            Some(asked) => format!("/{index}/_doc/{DOCUMENT_ID}?refresh={asked}"),
        };
        let written = rest_prefixed(
            &emulator,
            DOMAIN,
            "PUT",
            &path,
            Some(json!({ "marker": DOCUMENT_ID })),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case {case:?}: expected the write to be taken, got {} with {:?}",
            written.status, written.body
        );

        // The realtime read answers the document in EVERY row: a read by id is not gated by
        // a refresh.
        let read = read_by_id(&emulator, index, DOCUMENT_ID).await;
        assert_eq!(
            read["_source"],
            json!({ "marker": DOCUMENT_ID }),
            "case {case:?}: expected the realtime read to answer the document as written, got \
             {read:?}"
        );

        match row.visible {
            Visible::AtOnce => {
                let hits = searched(&emulator, index).await;
                let count = counted(&emulator, index).await;
                assert_eq!(
                    (hits, count),
                    (1, 1),
                    "case {case:?}: expected the published write to be searchable and counted, \
                     got {hits} hits and {count} counted"
                );
            }
            Visible::OnlyWhenAsked => {
                let hits = searched(&emulator, index).await;
                let count = counted(&emulator, index).await;
                assert_eq!(
                    (hits, count),
                    (0, 0),
                    "case {case:?}: expected the unpublished write to be in no search and no \
                     count, got {hits} hits and {count} counted"
                );
                refreshed(&emulator, index).await;
                let published = searched(&emulator, index).await;
                assert_eq!(
                    published, 1,
                    "case {case:?}: expected the refresh to publish the write, got {published} \
                     hits"
                );
            }
            Visible::OnceTheIntervalHasPassed => {
                poll_until(case, || async {
                    searched(&emulator, index).await == 1
                })
                .await;
            }
        }
    }
}

#[tokio::test]
async fn the_searchable_view_holds_the_revision_the_last_refresh_published() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;
    let index = "revisions";
    given_index(&emulator, index, Some("-1")).await;

    // The first revision, published by the write itself.
    let first = rest_prefixed(
        &emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}/_doc/{DOCUMENT_ID}?refresh=true"),
        Some(json!({ "marker": "first" })),
    )
    .await;
    assert_eq!(
        first.status, 201,
        "case \"the published first revision\": expected 201, got {} with {:?}",
        first.status, first.body
    );
    assert_eq!(
        searched(&emulator, index).await,
        1,
        "case \"the published first revision\": expected it to be searchable"
    );

    // The second revision, which the index holds for the refresh nobody has asked for: the
    // realtime read answers it while a search still reports the published revision.
    let second = rest_prefixed(
        &emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}/_doc/{DOCUMENT_ID}?refresh=false"),
        Some(json!({ "marker": "second" })),
    )
    .await;
    assert_eq!(
        second.status, 200,
        "case \"the unpublished second revision\": expected 200, got {} with {:?}",
        second.status, second.body
    );
    let read = read_by_id(&emulator, index, DOCUMENT_ID).await;
    assert_eq!(
        read["_source"]["marker"].as_str(),
        Some("second"),
        "case \"the unpublished second revision\": expected the realtime read to answer it, \
         got {read:?}"
    );
    let answer = rest_prefixed(
        &emulator,
        DOMAIN,
        "GET",
        &format!("/{index}/_search"),
        None,
    )
    .await;
    assert_eq!(
        answer.body["hits"]["hits"][0]["_source"]["marker"].as_str(),
        Some("first"),
        "case \"the unpublished second revision\": expected the search to still report the \
         published revision, got {:?}",
        answer.body["hits"]
    );

    // And the refresh publishes it.
    refreshed(&emulator, index).await;
    let after = rest_prefixed(
        &emulator,
        DOMAIN,
        "GET",
        &format!("/{index}/_search"),
        None,
    )
    .await;
    assert_eq!(
        after.body["hits"]["hits"][0]["_source"]["marker"].as_str(),
        Some("second"),
        "case \"the refreshed second revision\": expected the search to report it, got {:?}",
        after.body["hits"]
    );
}

#[tokio::test]
async fn a_bulk_load_into_an_index_that_disables_refreshing_is_published_when_it_asks() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;
    let index = "bulk-loaded";
    given_index(&emulator, index, Some("-1")).await;
    let host = super::domain_rest_data_plane::endpoint_of(&emulator, DOMAIN);
    let lines: String = (0..3)
        .map(|at| {
            format!(
                "{}\n{}\n",
                json!({ "index": { "_index": index, "_id": format!("d{at}") } }),
                json!({ "marker": format!("d{at}") })
            )
        })
        .collect();

    // The load itself asks for no refresh, so the documents are held for one.
    let loaded = rest_payload(
        &emulator,
        super::domain_lifecycle::DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_bulk",
        lines.clone(),
    )
    .await;
    assert_eq!(
        loaded.status, 200,
        "case \"the unpublished bulk load\": expected 200, got {} with {:?}",
        loaded.status, loaded.body
    );
    assert_eq!(
        searched(&emulator, index).await,
        0,
        "case \"the unpublished bulk load\": expected the documents to be in no search yet"
    );
    assert_eq!(
        read_by_id(&emulator, index, "d1").await["_source"]["marker"].as_str(),
        Some("d1"),
        "case \"the unpublished bulk load\": expected the realtime read to answer a document \
         of it"
    );

    // A load that asks for the refresh publishes what the index is holding, the load before
    // it included.
    let published = rest_payload(
        &emulator,
        super::domain_lifecycle::DEFAULT_ACCESS_KEY_ID,
        &host,
        "POST",
        "/_bulk?refresh=true",
        lines,
    )
    .await;
    assert_eq!(
        published.status, 200,
        "case \"the bulk load that asks for the refresh\": expected 200, got {} with {:?}",
        published.status, published.body
    );
    assert_eq!(
        searched(&emulator, index).await,
        3,
        "case \"the bulk load that asks for the refresh\": expected every document to be \
         searchable"
    );
}

#[tokio::test]
async fn a_refresh_parameter_the_engine_cannot_read_refuses_the_write() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;
    let index = "unreadable-refresh";
    given_index(&emulator, index, Some("-1")).await;

    for value in ["maybe", "yes", "2"] {
        let answer = rest_prefixed(
            &emulator,
            DOMAIN,
            "PUT",
            &format!("/{index}/_doc/{DOCUMENT_ID}?refresh={value}"),
            Some(json!({ "marker": DOCUMENT_ID })),
        )
        .await;
        assert_eq!(
            (answer.status, error_type(&answer).as_str()),
            (400, "illegal_argument_exception"),
            "case {value:?}: expected the engine's refusal of a value that is no value for \
             the parameter, got {} with {:?}",
            answer.status,
            answer.body
        );
        // The engine refuses such a value by NAME, so the reason names the value the request
        // carried.
        assert_eq!(
            answer.body["error"]["reason"].as_str(),
            Some(format!("Unknown value for refresh: [{value}].").as_str()),
            "case {value:?}: expected the refusal to name the value, got {:?}",
            answer.body["error"]
        );
        // And nothing was written: the parameter is read before the document is stored.
        let read = rest_prefixed(
            &emulator,
            DOMAIN,
            "GET",
            &format!("/{index}/_doc/{DOCUMENT_ID}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 404,
            "case {value:?}: expected the refused write to store nothing, got {} with {:?}",
            read.status, read.body
        );
    }
}
