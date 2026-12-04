// SPDX-License-Identifier: CC0-1.0

//! How DEEP an `{"exists": …}` clause of a Kinesis-sourced event source mapping's
//! `FilterCriteria` reaches, and what such a mapping does with a backlog whose records would
//! fit in one invocation's payload as the bytes a producer wrote but not as the text they
//! travel as — both end to end over the wire, with Kinesis and IAM mounted beside Lambda on
//! one engine, and with no client action after the records are written.
//!
//! Two rules are asserted, each over a table of its own.
//!
//! 1. A PRESENCE CLAUSE IS ABOUT THE LEAF AT ITS PATH, NOT ABOUT THE PATH. "exists matching
//!    only works on leaf nodes. It does not work on intermediate nodes": `{"exists": true}`
//!    admits a record that carries a VALUE at the whole path the clause names — any scalar,
//!    falsy ones included, and a list carrying one — and no other, so a record whose document
//!    stops short of that path, or holds an intermediate object where the clause names its
//!    leaf, is one the function is never invoked with. `{"exists": false}` is that same
//!    question answered the other way round, over the records whose enclosing path the clause
//!    can descend.
//! 2. THE BYTES ONE INVOCATION IS MEASURED BY ARE THE ONES IT TRAVELS AS. "Lambda reads items
//!    from the event source and invokes the function": a batch goes over as the payload of one
//!    synchronous invocation, whose quota is 6 MB, and a Kinesis record's data travels in that
//!    payload as the BASE64 text the event carries it in — about four bytes for every three a
//!    producer wrote. So a backlog whose raw bytes are inside that quota is still split across
//!    several invocations when the text they travel as is not, and every record of it reaches
//!    the function.
//!
//! The handler reports what each invocation was HANDED onto a second Kinesis stream, one
//! record per invocation, and this suite reads those reports off that stream's shard: so the
//! count of invocations and the records of each of them are the emulator's own answer, and a
//! mapping that reports healthy and delivers nothing leaves the sink empty and the row fails.
//!
//! The whole harness is the one the suites over this surface share:
//! `kinesis_event_source_delivery.rs` for the Lambda and Kinesis wire and the stream fixture,
//! `kinesis_event_source_handler_writes_kinesis.rs` for the emulator and the sink reader,
//! `event_source_mapping_role_access.rs` for the execution role, and
//! `kinesis_event_source_invoke_payload_and_leaf_filter.rs` for the reporting function, the
//! record writes, the mapping and the report wait.

use serde_json::{json, Value};

use crate::event_source_mapping_role_access::{allow, given_role, logs_only, KINESIS_READS};
use crate::kinesis_event_source_delivery::given_stream;
use crate::kinesis_event_source_handler_writes_kinesis::{emulator, SinkReader};
use crate::kinesis_event_source_invoke_payload_and_leaf_filter::{
    given_enabled_mapping, given_reporting_function, labels_of, put_record, wait_for_labels,
    MAX_INVOKE_PAYLOAD_BYTES,
};

/// The path the presence tables' clause names, two members below the record's own payload:
/// `data` is the member a Kinesis record carries its payload in, read as the document that
/// payload spells, and `a` > `b` is a path a record may carry whole, stop short of, or hold an
/// intermediate object at.
const PRESENCE_PATTERN_TRUE: &str = r#"{"data": {"a": {"b": [{"exists": true}]}}}"#;
/// The same clause asking the other way round ([`PRESENCE_PATTERN_TRUE`]).
const PRESENCE_PATTERN_FALSE: &str = r#"{"data": {"a": {"b": [{"exists": false}]}}}"#;

/// The `BatchSize` the presence mappings read with: above the table, so every record of it is
/// decided in the passes the mapping needs and the count is never what withholds one.
const PRESENCE_BATCH_SIZE: i64 = 10;

/// The `BatchSize` the payload mappings read with: far above the backlog, so the count can
/// never be what splits it and the only bound left is the invocation's own payload.
const PAYLOAD_BATCH_SIZE: i64 = 100;

/// One row of a presence table: the payload put, and whether the record carries a LEAF at the
/// path the clause names.
struct Judged {
    /// The label the record is put under, which is what a report names it by.
    label: &'static str,
    /// The record's payload, which the mapping's clause is matched against.
    data: &'static str,
    /// Whether the record carries a leaf at `a` > `b` — the question `{"exists": …}` asks, and
    /// so the answer that decides every row: a clause asking for presence admits exactly the
    /// rows where this holds, and one asking for absence exactly the rows where it does not.
    carries_leaf: bool,
}

/// One row of the payload table: a backlog, as the bytes each of its records carries.
struct Backlog {
    /// What the row is reported as.
    case: &'static str,
    /// The resources of this row, which are its own.
    prefix: &'static str,
    /// The bytes each record of the backlog carries, in the order they are written.
    sizes: &'static [usize],
}

/// Run one presence table: a mapping carrying `pattern` over a stream the table's records are
/// written to, answering the labels its function was handed — the ones the wait found, and
/// anything that arrived after them.
///
/// Every resource is named from `prefix`, so a row's emulator holds nothing another row wrote.
async fn admitted_labels(case: &str, prefix: &str, pattern: &str, rows: &[Judged]) -> Vec<String> {
    let router = emulator();
    let source = format!("{prefix}-source");
    let sink = format!("{prefix}-sink");
    let function = format!("{prefix}-reporter");
    let source_arn = given_stream(&router, case, &source, 1).await;
    let sink_arn = given_stream(&router, case, &sink, 1).await;
    let role = given_role(
        &router,
        case,
        &format!("{prefix}-role"),
        Some(json!([
            logs_only(),
            allow("kinesis", &KINESIS_READS, &source_arn),
            allow("kinesis", &["PutRecord"], &sink_arn),
        ])),
    )
    .await;
    given_reporting_function(&router, case, &function, &role, &sink).await;
    let mut reader = SinkReader::of(&router, case, &sink).await;
    given_enabled_mapping(
        &router,
        case,
        &function,
        &source_arn,
        PRESENCE_BATCH_SIZE,
        &[pattern],
    )
    .await;

    // One shard, written in row order, so the shard holds the rows in the order the table
    // states them — and the LAST row is one the clause admits, so its arrival proves every row
    // before it was read and decided.
    for row in rows {
        put_record(&router, row.label, &source, row.data.as_bytes(), row.label).await;
    }
    let admitted = rows.iter().filter(|row| row.admitted(pattern)).count();
    let reports = wait_for_labels(&router, case, &mut reader, admitted).await;
    let mut handed: Vec<String> = reports
        .iter()
        .flat_map(|report| labels_of(case, report))
        .collect();
    // A record the clause rejected must not be delivered late either, so a further look is
    // answered with the rest.
    let later = reader.drain(&router, case).await;
    handed.extend(later.iter().flat_map(|report| labels_of(case, report)));
    handed
}

impl Judged {
    /// Whether the clause `pattern` writes admits this row: a clause asking for presence
    /// admits the rows carrying a leaf at its path, and one asking for absence the rest.
    fn admitted(&self, pattern: &str) -> bool {
        self.carries_leaf == (pattern == PRESENCE_PATTERN_TRUE)
    }
}

/// Assert that exactly the rows `pattern` admits were handed to the function, once each.
fn assert_handed(case: &str, pattern: &str, rows: &[Judged], handed: &[String]) {
    for row in rows {
        let held = handed.iter().filter(|label| *label == row.label).count();
        let expected = usize::from(row.admitted(pattern));
        assert_eq!(
            held, expected,
            "case {case:?}: expected the clause {pattern} to hand the function {expected} \
             record(s) carrying {} ({}), got {held} of {handed:?}",
            row.data, row.label
        );
    }
    let unnamed: Vec<&String> = handed
        .iter()
        .filter(|label| !rows.iter().any(|row| row.label == label.as_str()))
        .collect();
    assert!(
        unnamed.is_empty(),
        "case {case:?}: expected the function to be handed only the table's records, got \
         {unnamed:?}"
    );
}

/// RULE: `{"exists": true}` admits a record that carries a LEAF at the whole path the clause
/// names — any scalar, a falsy one and one inside a list included — and admits no record whose
/// document stops short of that path or holds an intermediate object where the clause names
/// its leaf.
///
/// The rows differ along what the rule generalises over: a leaf at the path, a path the record
/// stops one member short of, a path whose prefix is itself a leaf, an object where the leaf
/// belongs, a leaf deeper than the path, a record carrying nothing of the path, a falsy leaf,
/// a list of leaves, and a list of objects.
#[tokio::test]
async fn a_presence_clause_admits_only_the_records_carrying_a_leaf_at_the_whole_path() {
    let case = "a clause asking for a leaf two members down";
    let rows: &[Judged] = &[
        Judged {
            label: "hit-leaf-at-the-path",
            data: r#"{"a":{"b":"team-a"}}"#,
            carries_leaf: true,
        },
        Judged {
            label: "miss-stops-one-member-short",
            data: r#"{"a":{"c":"team-a"}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "miss-the-prefix-is-itself-a-leaf",
            data: r#"{"a":"team-a"}"#,
            carries_leaf: false,
        },
        Judged {
            label: "miss-an-object-where-the-leaf-belongs",
            data: r#"{"a":{"b":{"c":"team-a"}}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "miss-a-leaf-deeper-than-the-path",
            data: r#"{"a":{"b":{"c":{"d":1}}}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "miss-nothing-of-the-path",
            data: r#"{"team":"team-a"}"#,
            carries_leaf: false,
        },
        Judged {
            label: "hit-a-falsy-leaf",
            data: r#"{"a":{"b":0}}"#,
            carries_leaf: true,
        },
        Judged {
            label: "hit-a-list-of-leaves",
            data: r#"{"a":{"b":["team-a"]}}"#,
            carries_leaf: true,
        },
        Judged {
            label: "miss-a-list-of-objects",
            data: r#"{"a":{"b":[{"c":"team-a"}]}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "hit-last-leaf-at-the-path",
            data: r#"{"a":{"b":"team-b"}}"#,
            carries_leaf: true,
        },
    ];
    let handed = admitted_labels(case, "leaf-true", PRESENCE_PATTERN_TRUE, rows).await;
    assert_handed(case, PRESENCE_PATTERN_TRUE, rows, &handed);
}

/// RULE: `{"exists": false}` is the same question answered the other way round, over the
/// records whose enclosing path the clause can descend: it admits exactly the records carrying
/// NO leaf at the path it names, an intermediate object where the leaf belongs included, and
/// admits none of the records that carry one.
///
/// Every row carries the clause's enclosing path, so what differs between them is only what
/// stands at the leaf's own place: a leaf, no member at all, an intermediate object, a falsy
/// leaf, an empty list, a list of objects, a list of leaves, and an empty object.
#[tokio::test]
async fn a_negated_presence_clause_admits_only_the_records_carrying_no_leaf_there() {
    let case = "a clause asking for no leaf two members down";
    let rows: &[Judged] = &[
        Judged {
            label: "miss-leaf-at-the-path",
            data: r#"{"a":{"b":"team-a"}}"#,
            carries_leaf: true,
        },
        Judged {
            label: "hit-no-member-at-the-path",
            data: r#"{"a":{"c":"team-a"}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "hit-an-object-where-the-leaf-belongs",
            data: r#"{"a":{"b":{"c":"team-a"}}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "miss-a-falsy-leaf",
            data: r#"{"a":{"b":0}}"#,
            carries_leaf: true,
        },
        Judged {
            label: "hit-an-empty-list",
            data: r#"{"a":{"b":[]}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "hit-a-list-of-objects",
            data: r#"{"a":{"b":[{"c":"team-a"}]}}"#,
            carries_leaf: false,
        },
        Judged {
            label: "miss-a-list-of-leaves",
            data: r#"{"a":{"b":["team-a"]}}"#,
            carries_leaf: true,
        },
        Judged {
            label: "hit-last-an-empty-object",
            data: r#"{"a":{"b":{}}}"#,
            carries_leaf: false,
        },
    ];
    let handed = admitted_labels(case, "leaf-false", PRESENCE_PATTERN_FALSE, rows).await;
    assert_handed(case, PRESENCE_PATTERN_FALSE, rows, &handed);
}

/// RULE: what one invocation's payload is measured by is the bytes the event TRAVELS as, so a
/// backlog whose records are inside the quota as the bytes a producer wrote — but past it as
/// the base64 text a Kinesis record's data is carried in — reaches the function across several
/// invocations, each inside the quota, with every record of it delivered exactly once.
///
/// The rows differ along what the rule generalises over: whether the records of the backlog
/// are all of one size, and how many of them there are. Both backlogs are inside the quota in
/// raw bytes — asserted of each row, because that is the row's whole premise — and past it in
/// the text they travel as.
#[tokio::test]
async fn a_backlog_inside_the_quota_raw_but_not_encoded_is_split_across_invocations() {
    let rows: &[Backlog] = &[
        Backlog {
            case: "records of one size",
            prefix: "encoded-uniform",
            sizes: &[700_000, 700_000, 700_000, 700_000, 700_000, 700_000, 700_000],
        },
        Backlog {
            case: "records of differing sizes",
            prefix: "encoded-mixed",
            sizes: &[900_000, 20_000, 900_000, 500_000, 900_000, 900_000, 900_000],
        },
    ];
    for row in rows {
        let case = row.case;
        let raw: usize = row.sizes.iter().sum();
        assert!(
            raw < MAX_INVOKE_PAYLOAD_BYTES,
            "case {case:?}: the row's premise is a backlog inside the {MAX_INVOKE_PAYLOAD_BYTES}\
             -byte quota in raw bytes, got {raw}"
        );
        let router = emulator();
        let source = format!("{}-source", row.prefix);
        let sink = format!("{}-sink", row.prefix);
        let function = format!("{}-reporter", row.prefix);
        let source_arn = given_stream(&router, case, &source, 1).await;
        let sink_arn = given_stream(&router, case, &sink, 1).await;
        let role = given_role(
            &router,
            case,
            &format!("{}-role", row.prefix),
            Some(json!([
                logs_only(),
                allow("kinesis", &KINESIS_READS, &source_arn),
                allow("kinesis", &["PutRecord"], &sink_arn),
            ])),
        )
        .await;
        given_reporting_function(&router, case, &function, &role, &sink).await;
        let mut reader = SinkReader::of(&router, case, &sink).await;

        // The whole backlog is on the shard BEFORE the mapping reads it, so what one pass
        // holds is the backlog itself and what splits it can only be the payload.
        let labels: Vec<String> = (0..row.sizes.len())
            .map(|index| format!("{}-pk-{index}", row.prefix))
            .collect();
        for (index, (label, bytes)) in labels.iter().zip(row.sizes).enumerate() {
            let data: Vec<u8> = vec![b'a' + u8::try_from(index % 26).unwrap_or(0); *bytes];
            put_record(&router, case, &source, &data, label).await;
        }

        given_enabled_mapping(
            &router,
            case,
            &function,
            &source_arn,
            PAYLOAD_BATCH_SIZE,
            &[],
        )
        .await;

        let reports = wait_for_labels(&router, case, &mut reader, labels.len()).await;
        let handed: Vec<Vec<String>> = reports
            .iter()
            .map(|report| labels_of(case, report))
            .collect();
        assert!(
            handed.len() >= 2,
            "case {case:?}: a backlog of {raw} raw bytes travels as more than the \
             {MAX_INVOKE_PAYLOAD_BYTES}-byte quota once its records are base64-encoded, so it \
             must be handed over by at least 2 invocations, got {handed:?}"
        );
        let mut delivered: Vec<String> = handed.iter().flatten().cloned().collect();
        delivered.sort();
        let mut expected = labels.clone();
        expected.sort();
        assert_eq!(
            delivered, expected,
            "case {case:?}: every record of the backlog must reach the function exactly once, \
             got {handed:?}"
        );
        // Each invocation was inside the quota, and what the reports counted together is more
        // than the bytes written: the data of one record travels as the base64 text the event
        // carries it in, which is what the batches were measured by.
        let mut counted_in_all = 0usize;
        for report in &reports {
            let counted = counted_bytes(case, report);
            assert!(
                counted <= MAX_INVOKE_PAYLOAD_BYTES,
                "case {case:?}: an invocation's records must fit inside the \
                 {MAX_INVOKE_PAYLOAD_BYTES}-byte payload quota, got {counted}"
            );
            counted_in_all = counted_in_all.saturating_add(counted);
        }
        assert!(
            counted_in_all > raw,
            "case {case:?}: the records travel base64-encoded, so the invocations must count \
             more than the {raw} bytes written, got {counted_in_all}"
        );
    }
}

/// How many bytes of record data one report says that invocation was handed.
fn counted_bytes(case: &str, report: &Value) -> usize {
    let counted = report["data_bytes"]
        .as_u64()
        .unwrap_or_else(|| panic!("case {case:?}: a report counts no payload: {report}"));
    usize::try_from(counted).unwrap_or(usize::MAX)
}
