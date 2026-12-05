// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the `moveKeys` processor of a log transformer.
//!
//! RULE: `moveKeys` "moves a key from one field to another. The original key is deleted" — the
//! key keeps its own NAME and is moved UNDER the field the entry names as its target, so moving
//! `level` to `meta` writes `meta.level`. Whether the move happens when the destination is
//! already occupied is the entry's `overwriteIfExists`: "specifies whether to overwrite the
//! value if the destination key already exists. If you omit this, the default is `false`" — and
//! a move that does not happen leaves the key exactly where it was, under its own name.
//!
//! The table spans what the rule generalises over: the flag's three states (true, false,
//! omitted), a destination that is occupied and one that is not, a target field that does not
//! exist yet, a source reached by a nested key path, and a destination holding a structure
//! rather than a scalar.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! that is not computed from the shared store cannot pass.

use serde_json::{json, Value};

use crate::harness::Logs;

/// The operation the pipeline is run through: it answers the version the pipeline produced of
/// every event handed to it, which is the transformation an ingest of the same event stores.
const TEST_TRANSFORMER: &str = "TestTransformer";

/// The document every row moves keys of: two parent fields that already hold a key of the name
/// being moved, the two keys to move, and a marker no processor touches.
const DOCUMENT: &str = r#"{"marker":"kept","site":{"region":"old"},"meta":{"level":"stale"},"region":"incoming","level":"fresh","inner":{"code":7}}"#;

/// One row of the table.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The `moveKeys` entries the pipeline carries.
    entries: Value,
    /// The document the pipeline must produce from [`DOCUMENT`].
    produced: Value,
}

/// The table: one row per form of the rule.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an occupied destination the entry overwrites",
            entries: json!([{"source": "level", "target": "meta", "overwriteIfExists": true}]),
            produced: json!({
                "marker": "kept",
                "site": {"region": "old"},
                "meta": {"level": "fresh"},
                "region": "incoming",
                "inner": {"code": 7},
            }),
        },
        Row {
            case: "an occupied destination the entry does not overwrite",
            entries: json!([{"source": "level", "target": "meta", "overwriteIfExists": false}]),
            produced: json!({
                "marker": "kept",
                "site": {"region": "old"},
                "meta": {"level": "stale"},
                "region": "incoming",
                "level": "fresh",
                "inner": {"code": 7},
            }),
        },
        Row {
            case: "an occupied destination and no flag, which defaults to keeping it",
            entries: json!([{"source": "region", "target": "site"}]),
            produced: json!({
                "marker": "kept",
                "site": {"region": "old"},
                "meta": {"level": "stale"},
                "region": "incoming",
                "level": "fresh",
                "inner": {"code": 7},
            }),
        },
        Row {
            case: "a destination that is not occupied, whatever the flag says",
            entries: json!([{"source": "marker", "target": "meta"}]),
            produced: json!({
                "site": {"region": "old"},
                "meta": {"level": "stale", "marker": "kept"},
                "region": "incoming",
                "level": "fresh",
                "inner": {"code": 7},
            }),
        },
        Row {
            case: "a target field that does not exist yet",
            entries: json!([{"source": "level", "target": "fresh_parent"}]),
            produced: json!({
                "marker": "kept",
                "site": {"region": "old"},
                "meta": {"level": "stale"},
                "region": "incoming",
                "fresh_parent": {"level": "fresh"},
                "inner": {"code": 7},
            }),
        },
        Row {
            case: "a source reached by a nested key path keeps its own name",
            entries: json!([{"source": "inner.code", "target": "meta"}]),
            produced: json!({
                "marker": "kept",
                "site": {"region": "old"},
                "meta": {"level": "stale", "code": 7},
                "region": "incoming",
                "level": "fresh",
                "inner": {},
            }),
        },
        Row {
            case: "a moved value that is itself a structure, under a target that has no such key",
            entries: json!([{"source": "inner", "target": "site", "overwriteIfExists": true}]),
            produced: json!({
                "marker": "kept",
                "site": {"region": "old", "inner": {"code": 7}},
                "meta": {"level": "stale"},
                "region": "incoming",
                "level": "fresh",
            }),
        },
        Row {
            case: "two entries, each judged by its own flag",
            entries: json!([
                {"source": "region", "target": "site", "overwriteIfExists": false},
                {"source": "level", "target": "meta", "overwriteIfExists": true},
            ]),
            produced: json!({
                "marker": "kept",
                "site": {"region": "old"},
                "meta": {"level": "fresh"},
                "region": "incoming",
                "inner": {"code": 7},
            }),
        },
    ]
}

/// The document the pipeline `entries` configures produces from [`DOCUMENT`].
async fn produced(logs: &Logs, case: &str, entries: &Value) -> Value {
    let answered = logs
        .ok(
            TEST_TRANSFORMER,
            &json!({
                "transformerConfig": [
                    {"parseJSON": {}},
                    {"moveKeys": {"entries": entries}},
                ],
                "logEventMessages": [DOCUMENT],
            }),
        )
        .await;
    let member = answered["transformedLogs"][0].clone();
    let text = member["transformedEventMessage"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a transformed message is text, got {answered}"));
    serde_json::from_str(text)
        .unwrap_or_else(|_| panic!("case {case}: the transformed event is a document, got {text}"))
}

/// A moved key lands under the target field keeping its own name, and the entry's
/// `overwriteIfExists` decides a destination that is already occupied.
#[tokio::test]
async fn a_moved_key_lands_under_its_target_and_its_flag_decides_an_occupied_destination() {
    let logs = Logs::new();
    for row in rows() {
        let case = row.case;
        let produced = produced(&logs, case, &row.entries).await;
        assert_eq!(
            produced, row.produced,
            "case {case}: expected {}, got {produced}",
            row.produced
        );
    }
}
