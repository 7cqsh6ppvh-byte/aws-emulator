// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the `grok` processor of a log transformer: which match patterns a put
//! ACCEPTS, and what one of them EXTRACTS from the events the log group then ingests.
//!
//! RULES:
//!
//! * A `matchPattern` is written in the grok pattern language against the published grok
//!   pattern library, so a put is accepted only when every `%{...}` it writes names a pattern
//!   that library defines, it writes no more than the maximum number of patterns one match
//!   pattern may hold, and no pattern of the high-cardinality set is written more often than
//!   that set's own, lower maximum. A put that breaks one of those is refused with a 400
//!   `InvalidParameterException` naming what it broke it with, and the transformer the group
//!   already carried stays exactly as it was.
//! * An accepted match pattern is matched against the WHOLE of the text its `source` names
//!   ("CloudWatch Logs performs the transformations at the time of log ingestion"), and each
//!   capture it names a field for becomes a field of the stored event — which is what a query
//!   of the log group then reads. Text the pattern describes only part of reads no field at
//!   all, and a field the pattern captures several times holds the list of its captures.
//! * `TestTransformer` runs the same pipeline over the events a caller hands it and answers the
//!   version it produced of each; a `grok` processor that reads no field off one of them is a
//!   parameter specified incorrectly, so the call is refused.
//!
//! The tables span what the rules generalise over: which pattern is over-used and which
//! maximum it carries, where in the match pattern the offending use sits, the form of the text
//! a pattern is matched against (a bare path, a path with a query, text with trailing content,
//! a field of a parsed document), the number of captures one pattern names, and both outcomes
//! of a test — the transformed event and the refusal.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! that is not computed from the shared store cannot pass.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Value};

use crate::harness::{batch, group_with_stream, now_ms, Logs};

/// The operations under test.
const PUT_TRANSFORMER: &str = "PutTransformer";
const GET_TRANSFORMER: &str = "GetTransformer";
const TEST_TRANSFORMER: &str = "TestTransformer";
const PUT_EVENTS: &str = "PutLogEvents";
const START: &str = "StartQuery";
const RESULTS: &str = "GetQueryResults";
const RECORD: &str = "GetLogRecord";

/// The code a parameter specified incorrectly is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The stream every case ingests into.
const STREAM: &str = "events";

/// How long a case waits for a started query to reach a finished status before giving up:
/// generous room for a loaded host, since what is waited for is the status the query reports
/// and never this bound.
const COMPLETION_DEADLINE: Duration = Duration::from_secs(60);

/// How often that status is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A `transformerConfig` of one `grok` processor matching `pattern`.
fn grok_config(pattern: &str) -> Value {
    json!([{"grok": {"match": pattern}}])
}

/// The `PutTransformer` body for one group and match pattern.
fn put_body(group: &str, pattern: &str) -> Value {
    json!({"logGroupIdentifier": group, "transformerConfig": grok_config(pattern)})
}

/// `uses` uses of the pattern `name`, each capturing a field of its own, separated by a space.
fn uses(name: &str, uses: usize) -> String {
    (0..uses)
        .map(|at| format!("%{{{name}:f{at}}}"))
        .collect::<Vec<String>>()
        .join(" ")
}

/// A put of `pattern` is accepted, and `GetTransformer` reports it back.
async fn accepted(logs: &Logs, case: &str, group: &str, pattern: &str) {
    logs.ok(PUT_TRANSFORMER, &put_body(group, pattern)).await;
    let read = logs
        .ok(GET_TRANSFORMER, &json!({"logGroupIdentifier": group}))
        .await;
    assert_eq!(
        read["transformerConfig"],
        grok_config(pattern),
        "case {case}: the accepted pipeline round-trips, got {read}"
    );
}

/// A put of `pattern` is refused, and the transformer stored before it is untouched.
async fn refused(logs: &Logs, case: &str, group: &str, pattern: &str, says: &str) {
    let (code, message) = logs.refusal(PUT_TRANSFORMER, &put_body(group, pattern)).await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case {case}: expected {INVALID_PARAMETER}, got {code} ({message})"
    );
    assert_eq!(
        message, says,
        "case {case}: expected {says:?}, got {message:?}"
    );
}

/// A match pattern may use each pattern of the library up to the maximum that pattern carries —
/// the lower one for a high-cardinality pattern, the number of patterns one match pattern may
/// hold for every other — and one use past it is refused while the stored transformer stays.
#[tokio::test]
async fn a_match_pattern_is_held_to_the_uses_each_pattern_allows() {
    let logs = Logs::new();
    const GROUP: &str = "/grok/pattern-uses";
    group_with_stream(&logs, GROUP, STREAM, None).await;

    // (the pattern, the uses one match pattern may make of it, the sentence the use past it is
    // refused with). Three patterns of the high-cardinality set, which carries its own lower
    // maximum and is refused by name — none of them one the issue cited — and three outside it,
    // which one match pattern may name as many of as it may name patterns at all. Both maxima
    // and both sentences are written out here rather than read from the crate, so a change of
    // either fails this suite.
    let rows: [(&str, usize, &str); 6] = [
        (
            "GREEDYDATA",
            5,
            "Pattern 'GREEDYDATA' is used more than the allowed limit of 5 times",
        ),
        (
            "SPACE",
            5,
            "Pattern 'SPACE' is used more than the allowed limit of 5 times",
        ),
        (
            "IPORHOST",
            5,
            "Pattern 'IPORHOST' is used more than the allowed limit of 5 times",
        ),
        ("UUID", 20, "Grok parser supports a maximum of 20 patterns"),
        ("POSINT", 20, "Grok parser supports a maximum of 20 patterns"),
        (
            "LOGLEVEL",
            20,
            "Grok parser supports a maximum of 20 patterns",
        ),
    ];
    for (name, allowed, says) in rows {
        let stored = format!("%{{{name}:kept}}");
        accepted(&logs, name, GROUP, &stored).await;

        // Exactly the maximum is accepted, and the use after it refused.
        accepted(&logs, name, GROUP, &uses(name, allowed)).await;
        refused(&logs, name, GROUP, &uses(name, allowed + 1), says).await;
        // The refused put changed nothing: the pipeline the group carries is the accepted one.
        let read = logs
            .ok(GET_TRANSFORMER, &json!({"logGroupIdentifier": GROUP}))
            .await;
        assert_eq!(
            read["transformerConfig"],
            grok_config(&uses(name, allowed)),
            "case {name}: a refused put leaves the stored transformer, got {read}"
        );
        // Back to a single use, so the next row starts from a pipeline it did not write.
        accepted(&logs, name, GROUP, &stored).await;
    }
}

/// A match pattern naming a pattern the library does not define is refused, wherever the name
/// sits, while the patterns it names beside it are defined and would apply.
#[tokio::test]
async fn a_match_pattern_naming_an_undefined_pattern_is_refused() {
    let logs = Logs::new();
    const GROUP: &str = "/grok/undefined-pattern";
    group_with_stream(&logs, GROUP, STREAM, None).await;

    // (case, the match pattern, the name the refusal has to state)
    let rows = [
        ("the only pattern", "%{NOT_A_PATTERN:field}", "NOT_A_PATTERN"),
        (
            "behind a defined one",
            "%{NOTSPACE:token} %{NOT_SPACE:oops}",
            "NOT_SPACE",
        ),
        (
            "ahead of a defined one",
            "%{WORD_WORD:oops} %{WORD:word}",
            "WORD_WORD",
        ),
        // A pattern name is case-sensitive: the library spells every one of them in capitals.
        ("a defined name in lower case", "%{word:field}", "word"),
    ];
    for (case, pattern, named) in rows {
        refused(
            &logs,
            case,
            GROUP,
            pattern,
            &format!("No definition for key '{named}' found"),
        )
        .await;
    }

    // The defined pattern of the same chain applies on its own.
    accepted(&logs, "NOTSPACE alone", GROUP, "%{NOTSPACE:token}").await;
    let fields = ingested_fields(&logs, "NOTSPACE alone", GROUP, "a-b.c/d:e").await;
    assert_eq!(
        fields.get("token").map(String::as_str),
        Some("a-b.c/d:e"),
        "case NOTSPACE alone: the defined pattern captures its field, got {fields:?}"
    );
}

/// The fields the stored version of the one event `message` carries, read through a query of
/// the log group and the whole record its `@ptr` addresses — the transformation an ingest
/// applied, as a client sees it. The generated fields (`@message` and the rest) are left out.
///
/// The wait is on the CONDITION the query reaches, looked at again until it holds or
/// [`COMPLETION_DEADLINE`] passes, so nothing here depends on how fast the host runs.
async fn ingested_fields(
    logs: &Logs,
    case: &str,
    group: &str,
    message: &str,
) -> BTreeMap<String, String> {
    logs.ok(
        PUT_EVENTS,
        &json!({
            "logGroupName": group,
            "logStreamName": STREAM,
            "logEvents": batch(&[(now_ms() - 60 * 1_000, message)]),
        }),
    )
    .await;
    let now_secs = now_ms() / 1_000;
    let started = logs
        .ok(
            START,
            &json!({
                "logGroupName": group,
                "startTime": now_secs - 3_600,
                "endTime": now_secs + 60,
                "queryString": "fields @ptr, @message",
            }),
        )
        .await;
    let id = started["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a start answers a queryId, got {started}"))
        .to_string();
    let deadline = std::time::Instant::now() + COMPLETION_DEADLINE;
    let pointer = loop {
        let answer = logs.ok(RESULTS, &json!({"queryId": &id})).await;
        if answer["status"].as_str() == Some("Complete") {
            let rows = answer["results"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case}: results are a list, got {answer}"))
                .clone();
            let fields: Vec<&Value> = rows
                .iter()
                .filter_map(|row| row.as_array())
                .flatten()
                .collect();
            break fields
                .iter()
                .find(|field| field["field"] == json!("@ptr"))
                .and_then(|field| field["value"].as_str())
                .unwrap_or_else(|| panic!("case {case}: the event has a row, got {rows:?}"))
                .to_string();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case}: the query never completed, last answer {answer}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };

    // "All fields are retrieved, even if the original query that produced the logRecordPointer
    // retrieved only a subset of fields" (`GetLogRecord`), so this is the whole stored record.
    let record = logs
        .ok(RECORD, &json!({"logRecordPointer": pointer}))
        .await;
    let held = record["logRecord"]
        .as_object()
        .unwrap_or_else(|| panic!("case {case}: a record is a map, got {record}"))
        .clone();
    assert_eq!(
        held.get("@message").and_then(Value::as_str),
        Some(message),
        "case {case}: the record is the ingested event's, got {held:?}"
    );
    held.iter()
        .filter(|(field, _)| !field.starts_with('@'))
        .map(|(field, value)| {
            (
                field.clone(),
                value.as_str().map(str::to_string).unwrap_or(value.to_string()),
            )
        })
        .collect()
}

/// One row of the extraction table.
struct Extraction {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The match pattern the group's transformer is given.
    pattern: &'static str,
    /// The message ingested, as one log event.
    message: &'static str,
    /// The fields the stored event then carries, beside the generated ones.
    fields: &'static [(&'static str, &'static str)],
}

/// The extraction table: the forms the rule generalises over.
fn extractions() -> Vec<Extraction> {
    vec![
        Extraction {
            case: "a severity spelling and the rest of the line",
            pattern: "%{LOGLEVEL:severity} %{GREEDYDATA:detail}",
            message: "Warning disk 91% full",
            fields: &[("severity", "Warning"), ("detail", "disk 91% full")],
        },
        Extraction {
            case: "a whole request path",
            pattern: "%{URIPATH:path}",
            message: "/category/sub-category/product_name",
            fields: &[("path", "/category/sub-category/product_name")],
        },
        Extraction {
            case: "a path carrying a query, which the path pattern describes only part of",
            pattern: "%{URIPATH:path}",
            message: "/search?q=logs",
            fields: &[],
        },
        Extraction {
            case: "a path carrying a query, under the pattern that covers one",
            pattern: "%{UNIXPATH:path}",
            message: "/svc/item?id=2&v=x",
            fields: &[("path", "/svc/item?id=2&v=x")],
        },
        Extraction {
            case: "text the pattern describes only the beginning of",
            pattern: "%{MONTHDAY:monthDay}",
            message: "08 and more",
            fields: &[],
        },
        Extraction {
            case: "a leading zero is captured as written",
            pattern: "%{MONTHDAY:monthDay}",
            message: "08",
            fields: &[("monthDay", "08")],
        },
        Extraction {
            case: "a host and the port the host pattern captures itself",
            pattern: "%{URIHOST:endpoint}",
            message: "db.example.com:5432",
            fields: &[("endpoint", "db.example.com:5432"), ("port", "5432")],
        },
        Extraction {
            case: "an empty capture is the empty value it matched",
            pattern: "left%{SPACE:gap}right",
            message: "leftright",
            fields: &[("gap", "")],
        },
        Extraction {
            case: "a capture naming a conversion is written as that type",
            pattern: "%{WORD:verb} %{NUMBER:bytes:int}",
            message: "GET 2048",
            fields: &[("verb", "GET"), ("bytes", "2048")],
        },
    ]
}

/// An event ingested into a log group a grok transformer is in force for is stored with the
/// fields that match pattern captured, and a query of the group reads them.
#[tokio::test]
async fn an_ingested_event_carries_the_fields_its_match_pattern_captured() {
    for (index, row) in extractions().iter().enumerate() {
        // One account per row, so what the query reads is this row's event.
        let logs = Logs::new();
        let case = row.case;
        let group = format!("/grok/extract-{index}");
        group_with_stream(&logs, &group, STREAM, None).await;
        accepted(&logs, case, &group, row.pattern).await;

        let fields = ingested_fields(&logs, case, &group, row.message).await;
        for (field, expected) in row.fields {
            let found = fields.get(*field).cloned().unwrap_or_default();
            assert_eq!(
                found, *expected,
                "case {case}: {field} must read {expected:?}, got {found:?} of {fields:?}"
            );
        }
        if row.fields.is_empty() {
            assert!(
                fields.is_empty(),
                "case {case}: a pattern that does not match the whole text captures no field, \
                 got {fields:?}"
            );
        }
    }
}

/// A field one match pattern captures several times holds the LIST of what its captures
/// matched, in the order the pattern captures them.
#[tokio::test]
async fn a_field_captured_several_times_holds_every_capture() {
    let logs = Logs::new();
    let case = "three ports under one field";
    const GROUP: &str = "/grok/repeated-capture";
    group_with_stream(&logs, GROUP, STREAM, None).await;
    accepted(
        &logs,
        case,
        GROUP,
        "%{HOSTPORT:hop0} -> %{HOSTPORT:hop1} -> %{HOSTPORT:hop2}",
    )
    .await;

    let message = "a.example.com:443 -> b.example.com:5432 -> c.example.com:6379";
    let fields = ingested_fields(&logs, case, GROUP, message).await;
    // `HOSTPORT` captures the port of each hop under its own name, so the field holds all three
    // — read back element by element, which is how a reader reports a field holding a list.
    for (field, expected) in [
        ("PORT.0", "443"),
        ("PORT.1", "5432"),
        ("PORT.2", "6379"),
        ("hop0", "a.example.com:443"),
        ("hop1", "b.example.com:5432"),
        ("hop2", "c.example.com:6379"),
    ] {
        let found = fields.get(field).cloned().unwrap_or_default();
        assert_eq!(
            found, expected,
            "case {case}: {field} must read {expected:?}, got {found:?} of {fields:?}"
        );
    }
}

/// `TestTransformer` answers the version the pipeline produced of every event it was handed,
/// numbered in the order they arrived, and refuses a call whose `grok` processor reads no field
/// off one of them.
#[tokio::test]
async fn a_tested_transformer_answers_the_version_it_produced_of_each_event() {
    let logs = Logs::new();
    let case = "two events a pattern captures, and one it does not";
    let pattern = "%{LOGLEVEL:severity} %{GREEDYDATA:detail}";

    let answered = logs
        .ok(
            TEST_TRANSFORMER,
            &json!({
                "transformerConfig": grok_config(pattern),
                "logEventMessages": ["Warning disk full", "ERROR broker unreachable"],
            }),
        )
        .await;
    let transformed = answered["transformedLogs"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: an answer lists transformedLogs, got {answered}"))
        .clone();
    assert_eq!(
        transformed.len(),
        2,
        "case {case}: one member per event handed in, got {transformed:?}"
    );
    for (at, (message, severity)) in [
        ("Warning disk full", "Warning"),
        ("ERROR broker unreachable", "ERROR"),
    ]
    .iter()
    .enumerate()
    {
        let member = &transformed[at];
        assert_eq!(
            member["eventNumber"],
            json!(at + 1),
            "case {case}: the events are numbered in order, got {member}"
        );
        assert_eq!(
            member["eventMessage"],
            json!(message),
            "case {case}: the original message is reported beside it, got {member}"
        );
        let produced: Value = serde_json::from_str(
            member["transformedEventMessage"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a transformed message is text, got {member}")),
        )
        .unwrap_or_else(|_| panic!("case {case}: the transformed event is a document, got {member}"));
        assert_eq!(
            produced["severity"],
            json!(severity),
            "case {case}: the capture is in the transformed event, got {produced}"
        );
    }

    // An event the match pattern reads no field off is the configuration not applying to it.
    // The sentence is written out here, not read from the crate, so a change of it fails this.
    const NO_CAPTURE: &str = "Grok pattern was unable to capture any fields";
    for message in ["no severity here", "12345"] {
        let (code, said) = logs
            .refusal(
                TEST_TRANSFORMER,
                &json!({
                    "transformerConfig": grok_config(pattern),
                    "logEventMessages": [message],
                }),
            )
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {message:?}: expected {INVALID_PARAMETER}, got {code} ({said})"
        );
        assert_eq!(
            said, NO_CAPTURE,
            "case {message:?}: expected {NO_CAPTURE:?}, got {said:?}"
        );
    }
}
