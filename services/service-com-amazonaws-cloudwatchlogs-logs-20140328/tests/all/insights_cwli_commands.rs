// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CloudWatch Logs Insights QL constructs a query is written with
//! beyond the pipeline's core commands: the `countDistinct` aggregate, the `jsonParse`
//! function, the `filterIndex`, `unnest` and `anomaly` commands and the `limit any <n>` form.
//!
//! The rules under test, each judged through `StartQuery` and the rows `GetQueryResults`
//! reports:
//!
//! * every documented spelling of an aggregate names the one computation it is the spelling
//!   of, matched however the query cased it — so `countDistinct`, `count_distinct`, `dc` and
//!   `distinct_count` all count the distinct values of their argument in each group;
//! * `jsonParse(<field>)` reads the JSON text of its ONE argument as a structure, whose
//!   members are reached by the path each one sits at: a key of an object, a list element by
//!   its index, and a key that is no bare name in backticks. A call given any other number of
//!   arguments compiles no query;
//! * `filterIndex <field> = <value>` / `filterIndex <field> in [<value>, …]` keeps the records
//!   whose field carries one of those values — an index is an access path to them, not a
//!   different answer — and its operand compares a field with a value, so a function call
//!   there compiles no query;
//! * `unnest <listField> into <target>` emits one record per element of the list, each
//!   carrying the element under the field the `into` clause names; a stage with no such clause
//!   compiles no query;
//! * `pattern … | anomaly` reports the anomalous ones among the patterns of the window — the
//!   patterns accounting for less than an even share of the events analysed — and reads the
//!   clusters a `pattern` command produced, so an `anomaly` standing before one compiles no
//!   query. Such a query judges the window against the log data the groups hold for it, so one
//!   whose window OPENS before a log group it reads was created is refused;
//! * `limit any <n>` answers that many of the matching records, each a record of its own.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! a handler does not compute from the shared store cannot pass.
//!
//! The tables span what the rules generalise over rather than one query string each: which
//! spelling an aggregate is written with and whether the aggregation groups at all; where in a
//! structure a member sits and how its key is written; how long an unnested list is, whether
//! it is empty or absent, and whether it came from a parsed structure or from the event's own
//! JSON; how many values an indexed selection lists; and how the bound a `limit any` states
//! compares with how many records match.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Value};

use crate::account_policies::field_index_document;
use crate::harness::{base_ms, batch, now_ms, without_sdk_envelope, Logs};

/// The operations under test.
const START: &str = "StartQuery";
const RESULTS: &str = "GetQueryResults";

/// The status and the code a query that does not compile — or that is asked over a window the
/// log groups it reads hold no data for — is refused under.
const REFUSAL_STATUS: u16 = 400;
const MALFORMED: &str = "MalformedQueryException";

/// The field every row of log records carries beside the pipeline's own columns.
const POINTER: &str = "@ptr";

/// How long a case waits, in all, for a started query to reach a terminal status: a deadline
/// generous enough for a loaded host, reached by POLLING the query rather than by sleeping for
/// a span the test guessed.
const COMPLETION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Stand up `group` with `stream` holding `messages`, one event per message a second apart,
/// and answer the window a query of it is started with, in the epoch SECONDS `StartQuery`
/// documents for its range.
async fn seeded(logs: &Logs, group: &str, stream: &str, messages: &[String]) -> (i64, i64) {
    logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    logs.ok(
        "CreateLogStream",
        &json!({"logGroupName": group, "logStreamName": stream}),
    )
    .await;
    // Aligned on a whole second, because a query's window is stated in whole SECONDS.
    let base = base_ms() / 1_000 * 1_000;
    let stamped: Vec<(i64, &str)> = messages
        .iter()
        .enumerate()
        .map(|(index, message)| (base + 1_000 * (index as i64 + 1), message.as_str()))
        .collect();
    logs.ok(
        "PutLogEvents",
        &json!({
            "logGroupName": group,
            "logStreamName": stream,
            "logEvents": batch(&stamped),
        }),
    )
    .await;
    (base / 1_000 - 60, now_ms() / 1_000 + 60)
}

/// Stand up `group` with `stream` holding `messages` entirely WITHIN the group's own lifetime:
/// the window opens at the first whole second at or after the instant the group was created,
/// and the events are stamped inside it. Answers that window.
///
/// A query that compares its window with the window's own history is refused over a window
/// opening before the group existed, so a case about what such a query COMPUTES states a
/// window the group held log data for throughout.
async fn seeded_within_lifetime(
    logs: &Logs,
    group: &str,
    stream: &str,
    messages: &[String],
) -> (i64, i64) {
    logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    logs.ok(
        "CreateLogStream",
        &json!({"logGroupName": group, "logStreamName": stream}),
    )
    .await;
    let reported = logs
        .describe_group(group)
        .await
        .unwrap_or_else(|| panic!("the log group {group} is reported once created"));
    let creation_ms = reported["creationTime"]
        .as_i64()
        .unwrap_or_else(|| panic!("a reported log group carries its creationTime, got {reported}"));
    // The first whole second at or after the creation instant: a window is stated in whole
    // seconds, so this is the earliest one that opens no sooner than the group exists.
    let opens_secs = (creation_ms + 999) / 1_000;
    let stamped: Vec<(i64, &str)> = messages
        .iter()
        .enumerate()
        .map(|(index, message)| {
            (
                opens_secs * 1_000 + 1_000 * (index as i64 + 1),
                message.as_str(),
            )
        })
        .collect();
    logs.ok(
        "PutLogEvents",
        &json!({
            "logGroupName": group,
            "logStreamName": stream,
            "logEvents": batch(&stamped),
        }),
    )
    .await;
    (opens_secs, opens_secs + 3_600)
}

/// Start the query `request` names, poll it to `Complete` and answer the results it reports.
async fn completed(logs: &Logs, case: &str, request: &Value) -> Value {
    let answer = logs.ok(START, request).await;
    let id = answer["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a start answers a queryId, got {answer}"))
        .to_string();
    let deadline = std::time::Instant::now() + COMPLETION_DEADLINE;
    loop {
        let results = logs.ok(RESULTS, &json!({"queryId": id})).await;
        let status = results["status"].as_str().unwrap_or_default().to_string();
        if status == "Complete" {
            return results;
        }
        assert!(
            std::time::Instant::now() < deadline && status != "Failed" && status != "Cancelled",
            "case {case:?}: the query must complete, got status {status:?} with {results}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The rows of a `GetQueryResults` answer, each as the field/value pairs it carries.
fn rows(case: &str, answer: &Value) -> Vec<BTreeMap<String, String>> {
    answer["results"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: results is a list, got {answer}"))
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap_or_else(|| panic!("case {case:?}: a row is a list of fields, got {row}"))
                .iter()
                .map(|field| {
                    let read = |member: &str| {
                        field[member]
                            .as_str()
                            .unwrap_or_else(|| {
                                panic!(
                                    "case {case:?}: a result field's {member} is a string, got \
                                     {field}"
                                )
                            })
                            .to_string()
                    };
                    (read("field"), read("value"))
                })
                .collect()
        })
        .collect()
}

/// Run `query_string` over `group` in `window` and answer its rows.
async fn queried(
    logs: &Logs,
    case: &str,
    group: &str,
    window: (i64, i64),
    query_string: &str,
) -> Vec<BTreeMap<String, String>> {
    let request = json!({
        "logGroupName": group,
        "startTime": window.0,
        "endTime": window.1,
        "queryString": query_string,
    });
    let answer = completed(logs, case, &request).await;
    rows(case, &answer)
}

/// What each row carries under `column`, in row order — `None` for a row that carries no value
/// for it, which is how a row states a field its record does not have.
fn column(reported: &[BTreeMap<String, String>], name: &str) -> Vec<Option<String>> {
    reported
        .iter()
        .map(|row| row.get(name).cloned())
        .collect()
}

/// Start `query_string` and assert it is refused as a malformed query, answering the sentence
/// the refusal states (without the SDK envelope every refusal of this service closes with).
async fn refused(
    logs: &Logs,
    case: &str,
    group: &str,
    window: (i64, i64),
    query_string: &str,
) -> String {
    let (status, body) = logs
        .call(
            START,
            &json!({
                "logGroupName": group,
                "startTime": window.0,
                "endTime": window.1,
                "queryString": query_string,
            }),
        )
        .await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected the query to be refused, got {status} with {body}"
    );
    let code = crate::harness::error_code(&body);
    assert_eq!(
        code, MALFORMED,
        "case {case:?}: expected {MALFORMED}, got {code} with {body}"
    );
    let said = body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a refusal carries a message, got {body}"))
        .to_string();
    without_sdk_envelope(case, &said, REFUSAL_STATUS, MALFORMED)
}

/// RULE: every documented spelling of the distinct-count aggregate counts the DISTINCT values
/// of its argument in each group, however the query cased it.
#[tokio::test]
async fn count_distinct_counts_the_unique_values_of_each_group() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/count-distinct";
    const STREAM: &str = "requests";

    let messages: Vec<String> = vec![
        r#"{"svc":"alpha","user":"u1"}"#.to_string(),
        r#"{"svc":"alpha","user":"u1"}"#.to_string(),
        r#"{"svc":"alpha","user":"u2"}"#.to_string(),
        r#"{"svc":"beta","user":"u3"}"#.to_string(),
        // A record carrying no value for the counted field: counting a field counts the
        // records that HAVE it.
        r#"{"svc":"beta"}"#.to_string(),
    ];
    let window = seeded(&logs, GROUP, STREAM, &messages).await;

    // Every spelling the query syntax gives for this one aggregate, and two of them cased the
    // other way: a function names itself however it is written.
    let spellings = [
        "countDistinct",
        "countdistinct",
        "COUNTDISTINCT",
        "count_distinct",
        "distinct_count",
        "dc",
    ];
    for spelling in spellings {
        let case = format!("{spelling} grouped by a field");
        let grouped = queried(
            &logs,
            &case,
            GROUP,
            window,
            &format!("stats {spelling}(user) as users by svc | sort svc asc"),
        )
        .await;
        assert_eq!(
            column(&grouped, "svc"),
            vec![Some("alpha".to_string()), Some("beta".to_string())],
            "case {case:?}: one row per group, got {grouped:?}"
        );
        assert_eq!(
            column(&grouped, "users"),
            vec![Some("2".to_string()), Some("1".to_string())],
            "case {case:?}: each group's row counts its own distinct values, got {grouped:?}"
        );

        // The same aggregate with no grouping at all counts the distinct values of the whole
        // scan, which is the same rule over one group.
        let case = format!("{spelling} over every record");
        let whole = queried(
            &logs,
            &case,
            GROUP,
            window,
            &format!("stats {spelling}(user) as users"),
        )
        .await;
        assert_eq!(
            column(&whole, "users"),
            vec![Some("3".to_string())],
            "case {case:?}: the distinct values of the whole scan, got {whole:?}"
        );
    }
}

/// RULE: `jsonParse` reads its argument's JSON text as a structure, each member reached by the
/// path it sits at.
#[tokio::test]
async fn json_parse_reaches_every_member_of_the_structure_it_parsed() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/json-parse";
    const STREAM: &str = "documents";

    // One event whose message is a JSON document, and whose `payload` member carries another
    // document as TEXT — so a case can parse the message and a case can parse a field of it.
    let document = json!({
        "user": {"name": "ada", "id": 7},
        "items": ["x", "y", "z"],
        "odd key": "present",
        "odd-key": "dashed",
        "flag": true,
        "payload": r#"{"inner":{"deep":"value"},"ns":[10,20],"lines":[{"sku":"p1"},{"sku":"p2"}]}"#,
    });
    let messages: Vec<String> = vec![document.to_string()];
    let window = seeded(&logs, GROUP, STREAM, &messages).await;

    // (case, the expression a projection computes, the value the row must carry)
    let cases: Vec<(&str, &str, &str)> = vec![
        ("a member of the parsed object", "o.flag", "true"),
        ("a nested key", "o.user.name", "ada"),
        ("a nested number", "o.user.id", "7"),
        ("the first element of a list", "o.items.0", "x"),
        ("the last element of a list", "o.items.2", "z"),
        ("a list element written in brackets", "o.items[1]", "y"),
        ("a backticked key", "o.`odd key`", "present"),
        ("a backticked key carrying a dash", "o.`odd-key`", "dashed"),
        ("the whole list", "o.items", r#"["x","y","z"]"#),
    ];
    for (case, expression, expected) in cases {
        let reported = queried(
            &logs,
            case,
            GROUP,
            window,
            &format!("fields jsonParse(@message) as o | fields {expression} as picked"),
        )
        .await;
        assert_eq!(
            column(&reported, "picked"),
            vec![Some(expected.to_string())],
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }

    // The argument is any field, not only the message: a field holding JSON text parses the
    // same way, and the structure it parses is addressable to the same depth — including a
    // member of an object inside a list, which a path reaches through the element's index.
    let nested = queried(
        &logs,
        "a parsed field of the record",
        GROUP,
        window,
        "fields jsonParse(payload) as doc | fields doc.inner.deep as deep, doc.ns.1 as second, \
         doc.lines[1].sku as second_sku, doc.lines[0].sku as first_sku",
    )
    .await;
    assert_eq!(
        column(&nested, "deep"),
        vec![Some("value".to_string())],
        "case \"a parsed field of the record\": the nested key, got {nested:?}"
    );
    assert_eq!(
        column(&nested, "second"),
        vec![Some("20".to_string())],
        "case \"a parsed field of the record\": the list element, got {nested:?}"
    );
    assert_eq!(
        (column(&nested, "first_sku"), column(&nested, "second_sku")),
        (
            vec![Some("p1".to_string())],
            vec![Some("p2".to_string())]
        ),
        "case \"a parsed field of the record\": a key of an object inside a list, got {nested:?}"
    );

    // The call itself answers the whole structure, so the column it defines carries the
    // document that was parsed — whatever order the members are written back in.
    let whole = queried(
        &logs,
        "the structure itself",
        GROUP,
        window,
        "fields jsonParse(@message) as o",
    )
    .await;
    let carried = column(&whole, "o");
    let reported: Value = carried
        .first()
        .cloned()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| panic!("case \"the structure itself\": got {whole:?}"));
    assert_eq!(
        reported, document,
        "case \"the structure itself\": the column carries the parsed document, got {whole:?}"
    );
}

/// RULE: `unnest` emits one record per element of the list its field holds, under the name the
/// `into` clause gives it; a record carrying no list there travels on as the one record it is.
#[tokio::test]
async fn unnest_emits_one_record_per_list_element() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/unnest";
    const STREAM: &str = "orders";

    // Lists of three, of one, an empty list and no list at all — and the same lists carried as
    // JSON TEXT in another member, so the stage is driven over a list the event was ingested
    // with and over one a `jsonParse` produced.
    let messages: Vec<String> = vec![
        json!({"id": "e1", "items": ["a", "b", "c"], "payload": r#"{"items":["a","b","c"]}"#})
            .to_string(),
        json!({"id": "e2", "items": ["d"], "payload": r#"{"items":["d"]}"#}).to_string(),
        json!({"id": "e3", "items": [], "payload": r#"{"items":[]}"#}).to_string(),
        json!({"id": "e4", "payload": "{}"}).to_string(),
    ];
    let window = seeded(&logs, GROUP, STREAM, &messages).await;

    // (case, the pipeline, the elements each row must carry under the clause's name)
    let expected_elements: Vec<Option<String>> = ["a", "b", "c", "d"]
        .iter()
        .map(|element| Some((*element).to_string()))
        .chain([None, None])
        .collect();
    let cases: Vec<(&str, &str)> = vec![
        (
            "a list the event was ingested with",
            "unnest items into item | sort id asc, item asc",
        ),
        (
            "a list a parsed structure holds",
            "fields jsonParse(payload) as doc | unnest doc.items into item \
             | sort id asc, item asc",
        ),
    ];
    for (case, query_string) in cases {
        let reported = queried(&logs, case, GROUP, window, query_string).await;
        assert_eq!(
            column(&reported, "item"),
            expected_elements,
            "case {case:?}: one row per element and one for a record with no list, got \
             {reported:?}"
        );
        // Each emitted record still identifies the log record it came from.
        for (index, row) in reported.iter().enumerate() {
            assert!(
                row.get(POINTER).is_some_and(|pointer| !pointer.is_empty()),
                "case {case:?}: row {index} carries a {POINTER}, got {row:?}"
            );
        }
    }

    // An element that is a STRUCTURE is addressable inside, like the structure it came out of:
    // the clause's name carries the element and the paths below it carry its members.
    const STRUCTURED: &str = "/cwli-commands/unnest-structures";
    let structured_messages: Vec<String> = vec![
        json!({"oid": "order-a", "raw": r#"{"lines":[{"sku":"p1"},{"sku":"p2"}]}"#}).to_string(),
        json!({"oid": "order-b", "raw": r#"{"lines":[{"sku":"p3"}]}"#}).to_string(),
    ];
    let window = seeded(&logs, STRUCTURED, STREAM, &structured_messages).await;
    let case = "a list of objects";
    let reported = queried(
        &logs,
        case,
        STRUCTURED,
        window,
        "fields oid, jsonParse(raw) as doc | unnest doc.lines into line \
         | fields line.sku as sku | sort oid asc, sku asc",
    )
    .await;
    assert_eq!(
        column(&reported, "sku"),
        ["p1", "p2", "p3"]
            .iter()
            .map(|sku| Some((*sku).to_string()))
            .collect::<Vec<Option<String>>>(),
        "case {case:?}: one row per element, each addressable inside, got {reported:?}"
    );
    assert_eq!(
        column(&reported, "line"),
        [r#"{"sku":"p1"}"#, r#"{"sku":"p2"}"#, r#"{"sku":"p3"}"#]
            .iter()
            .map(|element| Some((*element).to_string()))
            .collect::<Vec<Option<String>>>(),
        "case {case:?}: the clause's name carries the whole element, got {reported:?}"
    );
    assert_eq!(
        column(&reported, "oid"),
        ["order-a", "order-a", "order-b"]
            .iter()
            .map(|oid| Some((*oid).to_string()))
            .collect::<Vec<Option<String>>>(),
        "case {case:?}: every row carries the fields the pipeline projected, got {reported:?}"
    );
}

/// RULE: `filterIndex` keeps the records whose field carries the value, or one of the values,
/// the command names.
#[tokio::test]
async fn filter_index_keeps_the_records_carrying_a_listed_value() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/filter-index";
    const STREAM: &str = "tenants";

    let messages: Vec<String> = vec![
        json!({"tenant": "t-birch", "seq": "1", "v": "one"}).to_string(),
        json!({"tenant": "t-cedar", "seq": "2", "v": "two"}).to_string(),
        json!({"tenant": "t-delta", "seq": "3", "v": "three"}).to_string(),
        json!({"tenant": "t-birch", "seq": "4", "v": "four"}).to_string(),
    ];
    let window = seeded(&logs, GROUP, STREAM, &messages).await;
    // The log group keeps an index over the field the cases select on, which is the access
    // path such a selection is answered through.
    logs.ok(
        "PutIndexPolicy",
        &json!({
            "logGroupIdentifier": GROUP,
            "policyDocument": field_index_document(&["tenant", "seq"]),
        }),
    )
    .await;

    // (case, the selection, the values of `v` the rows must carry, in order)
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        (
            "one value, double quoted",
            r#"filterIndex tenant = "t-birch""#,
            vec!["one", "four"],
        ),
        (
            "one value, single quoted",
            "filterIndex tenant = 't-delta'",
            vec!["three"],
        ),
        (
            "two listed values",
            r#"filterIndex tenant in ["t-birch", "t-delta"]"#,
            vec!["one", "three", "four"],
        ),
        (
            "three listed values, one of which nothing carries",
            r#"filterIndex tenant in ["t-cedar", "t-delta", "t-absent"]"#,
            vec!["two", "three"],
        ),
        (
            "a value no record carries",
            r#"filterIndex tenant = "t-absent""#,
            vec![],
        ),
        (
            "an indexed field other than the first",
            r#"filterIndex seq = "2""#,
            vec!["two"],
        ),
    ];
    for (case, selection, expected) in cases {
        let reported = queried(
            &logs,
            case,
            GROUP,
            window,
            &format!("{selection} | fields v | sort seq asc"),
        )
        .await;
        let carried: Vec<Option<String>> = column(&reported, "v");
        let wanted: Vec<Option<String>> = expected
            .iter()
            .map(|value| Some((*value).to_string()))
            .collect();
        assert_eq!(
            carried, wanted,
            "case {case:?}: expected {wanted:?}, got {reported:?}"
        );
    }
}

/// RULE: `limit any <n>` answers that many of the MATCHING records, each a record of its own —
/// so a bound above how many match answers all of them.
#[tokio::test]
async fn limit_any_answers_that_many_distinct_matching_records() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/limit-any";
    const STREAM: &str = "lines";
    /// The marker the selection keeps, carried by five of the six events.
    const MARKER: &str = "LIMITANY";

    let messages: Vec<String> = (1..=5)
        .map(|index| format!("{MARKER} line {index}"))
        .chain(["another line entirely".to_string()])
        .collect();
    let window = seeded(&logs, GROUP, STREAM, &messages).await;
    let matching = 5usize;

    // (case, the bound the query states, how many rows it answers)
    let cases: Vec<(&str, usize, usize)> = vec![
        ("one of them", 1, 1),
        ("two of them", 2, 2),
        ("three of them", 3, 3),
        ("exactly as many as match", matching, matching),
        ("more than match", matching + 4, matching),
    ];
    for (case, bound, expected) in cases {
        let reported = queried(
            &logs,
            case,
            GROUP,
            window,
            &format!("filter @message like /{MARKER}/ | limit any {bound}"),
        )
        .await;
        assert_eq!(
            reported.len(),
            expected,
            "case {case:?}: expected {expected} rows, got {reported:?}"
        );
        let pointers: std::collections::BTreeSet<Option<String>> =
            column(&reported, POINTER).into_iter().collect();
        assert_eq!(
            pointers.len(),
            expected,
            "case {case:?}: each row is a distinct log record, got {reported:?}"
        );
        for (index, row) in reported.iter().enumerate() {
            let message = row.get("@message").cloned().unwrap_or_default();
            assert!(
                message.contains(MARKER),
                "case {case:?}: row {index} is one of the matching records, got {row:?}"
            );
        }
    }
}

/// RULE: `anomaly` reports the anomalous ones among the patterns of the window — those
/// accounting for less than an even share of the events the clustering analysed.
#[tokio::test]
async fn anomaly_reports_the_patterns_that_stand_out_in_the_window() {
    let logs = Logs::new();
    const STREAM: &str = "clustered";

    // (case, the log group, the messages the group holds, the patterns the query reports)
    let cases: Vec<(&str, &str, Vec<String>, Vec<&str>)> = vec![
        (
            "one rare pattern among many ordinary events",
            "/cwli-commands/anomaly-rare",
            ["ok request served", "ok request served", "ok request served"]
                .iter()
                .map(ToString::to_string)
                .chain(["disk failure detected".to_string()])
                .collect(),
            vec!["disk failure detected"],
        ),
        (
            "two rare patterns beside one common one",
            "/cwli-commands/anomaly-two-rare",
            ["ok request served"; 6]
                .iter()
                .map(ToString::to_string)
                .chain([
                    "disk failure detected".to_string(),
                    "quota refused outright".to_string(),
                ])
                .collect(),
            vec!["disk failure detected", "quota refused outright"],
        ),
        (
            "events that cluster evenly, where no pattern stands out",
            "/cwli-commands/anomaly-even",
            ["ok request served", "disk failure detected"]
                .iter()
                .map(ToString::to_string)
                .cycle()
                .take(4)
                .collect(),
            vec![],
        ),
        (
            "one pattern, which is the whole window",
            "/cwli-commands/anomaly-single",
            ["ok request served"; 3]
                .iter()
                .map(ToString::to_string)
                .collect(),
            vec![],
        ),
    ];
    for (case, group, messages, expected) in cases {
        let window = seeded_within_lifetime(&logs, group, STREAM, &messages).await;
        let reported = queried(
            &logs,
            case,
            group,
            window,
            "pattern @message | anomaly | sort @pattern asc",
        )
        .await;
        let patterns: Vec<Option<String>> = column(&reported, "@pattern");
        let wanted: Vec<Option<String>> = expected
            .iter()
            .map(|pattern| Some((*pattern).to_string()))
            .collect();
        assert_eq!(
            patterns, wanted,
            "case {case:?}: expected the anomalous patterns {wanted:?}, got {reported:?}"
        );
    }
}

/// One row of the anomaly-window table: the case, the log groups the query reads, the window
/// it is asked over, and whether an anomaly query over that window is refused.
type WindowCase<'a> = (&'a str, Vec<&'a str>, (i64, i64), bool);

/// RULE: a query that reports the anomalous patterns of its window is judged against the log
/// data the groups it reads hold for that window — so one whose window OPENS before a log
/// group it reads was created is refused, where a window the group existed throughout is
/// served, and where the same window serves every query that compares nothing.
///
/// The table spans what the rule generalises over: how far before the group's creation second
/// the window opens (an hour, one second), a window opening IN that second and one opening
/// after it, how many groups the query reads and whether only one of them is younger than the
/// window, and — as the counter-case — the same windows asked of a pipeline carrying no
/// `anomaly`. What the refusal STATES is asserted as what is known of it: the status, the
/// modelled code, and that no query is created for it.
#[tokio::test]
async fn an_anomaly_window_opening_before_the_group_existed_is_refused() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/anomaly-window";
    const OTHER_GROUP: &str = "/cwli-commands/anomaly-window-other";
    const STREAM: &str = "clustered";

    let messages: Vec<String> = ["ok request served", "ok request served", "disk failure"]
        .iter()
        .map(ToString::to_string)
        .collect();
    // One group whose own lifetime the cases place their windows against, and a second created
    // after it, so a query over both is the case where only ONE group is younger than the
    // window.
    let inside = seeded_within_lifetime(&logs, GROUP, STREAM, &messages).await;
    let younger = seeded_within_lifetime(&logs, OTHER_GROUP, STREAM, &messages).await;
    // The second group was created after the first, so its own creation second is at or after
    // the first's: a window opening at the FIRST group's second predates the second group.
    assert!(
        younger.0 >= inside.0,
        "the second group is created no earlier than the first, got {younger:?} and {inside:?}"
    );

    // (case, the groups the query reads, the window, whether an anomaly query is refused)
    let cases: Vec<WindowCase<'_>> = vec![
        (
            "a window opening in the second the group was created in",
            vec![GROUP],
            inside,
            false,
        ),
        (
            "a window opening a minute into the group's lifetime",
            vec![GROUP],
            (inside.0 + 60, inside.1),
            false,
        ),
        (
            "a window opening one second before that second",
            vec![GROUP],
            (inside.0 - 1, inside.1),
            true,
        ),
        (
            "a window opening an hour before the group existed",
            vec![GROUP],
            (inside.0 - 3_600, inside.1),
            true,
        ),
        (
            "two groups, the window inside the lifetime of both",
            vec![GROUP, OTHER_GROUP],
            (younger.0, younger.1),
            false,
        ),
        (
            "two groups, where the window predates only the younger one",
            vec![GROUP, OTHER_GROUP],
            (inside.0 - 1, younger.1),
            true,
        ),
    ];
    for (case, groups, window, refused_case) in cases {
        for (pipeline, compares) in [
            ("pattern @message | anomaly", true),
            // The counter-case: the same window asked of a pipeline that compares nothing,
            // which is served however far back the window opens.
            ("pattern @message | sort @pattern asc", false),
        ] {
            let request = json!({
                "logGroupNames": groups,
                "startTime": window.0,
                "endTime": window.1,
                "queryString": pipeline,
            });
            let (status, body) = logs.call(START, &request).await;
            if refused_case && compares {
                assert_eq!(
                    status, REFUSAL_STATUS,
                    "case {case:?}: an anomaly query over this window is refused, got {status} \
                     with {body}"
                );
                let code = crate::harness::error_code(&body);
                assert_eq!(
                    code, MALFORMED,
                    "case {case:?}: expected {MALFORMED}, got {code} with {body}"
                );
                assert!(
                    body.get("queryId").is_none(),
                    "case {case:?}: a refused query mints no queryId, got {body}"
                );
                continue;
            }
            assert_eq!(
                status, 200,
                "case {case:?} ({pipeline:?}): the query is served, got {status} with {body}"
            );
            assert!(
                body["queryId"].as_str().is_some_and(|id| !id.is_empty()),
                "case {case:?} ({pipeline:?}): the served query answers an id, got {body}"
            );
        }
    }

    // The rows a served anomaly query answers are the window's own clusters, so the served
    // case above is a run and not only an accepted request.
    let reported = queried(
        &logs,
        "the clusters a served anomaly query reports",
        GROUP,
        inside,
        "pattern @message | anomaly | sort @pattern asc",
    )
    .await;
    assert_eq!(
        column(&reported, "@pattern"),
        vec![Some("disk failure".to_string())],
        "case \"the clusters a served anomaly query reports\": the rare pattern, got {reported:?}"
    );
}

/// The message an `anomaly` command standing anywhere but after a `pattern` command is refused
/// with: the prefix a compile failure of this service opens with, what failed to compile and
/// the rule it broke. Spelled out here rather than taken from the service, so the wording
/// itself is what the cases pin.
const RECORDED_ANOMALY_AFTER_PATTERN_MESSAGE: &str =
    "Compile Error - Anomaly compilation Failed : Anomaly operation has to be used after Pattern";

/// RULE: a `fields` command ADDS the fields it names to the ones the result carries, so a
/// pipeline that projects twice over reports what both projections named — while a `display`
/// states the whole display list, "if you use more than one display command, only the last one
/// is used".
#[tokio::test]
async fn a_second_projection_adds_its_fields_and_a_display_states_them_all() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/projections";
    const STREAM: &str = "events";

    let messages: Vec<String> =
        vec![json!({"svc": "alpha", "lat": "100", "user": "u1"}).to_string()];
    let window = seeded(&logs, GROUP, STREAM, &messages).await;

    // (case, the pipeline, the columns each row carries beside its pointer)
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        ("one projection", "fields svc", vec!["svc"]),
        (
            "a projection after a projection",
            "fields svc | fields lat",
            vec!["svc", "lat"],
        ),
        (
            "three projections, one of them computing a field",
            "fields svc | fields lat | fields upper(user) as who",
            vec!["svc", "lat", "who"],
        ),
        (
            "a display after a projection, which states the whole list",
            "fields svc | fields lat | display user",
            vec!["user"],
        ),
    ];
    for (case, query_string, expected) in cases {
        let reported = queried(&logs, case, GROUP, window, query_string).await;
        let carried: Vec<Vec<String>> = reported
            .iter()
            .map(|row| {
                row.keys()
                    .filter(|field| *field != POINTER)
                    .cloned()
                    .collect()
            })
            .collect();
        let mut wanted: Vec<String> = expected.iter().map(|name| (*name).to_string()).collect();
        wanted.sort();
        assert_eq!(
            carried,
            vec![wanted.clone()],
            "case {case:?}: expected the columns {wanted:?}, got {reported:?}"
        );
    }
}

/// RULE, the other way round: each of these constructs written in a form the language does not
/// define compiles no query, so `StartQuery` refuses it instead of answering a `queryId`.
#[tokio::test]
async fn a_construct_written_wrong_compiles_no_query() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-commands/refusals";
    const STREAM: &str = "lines";

    let messages: Vec<String> = vec![json!({"items": ["a"], "tenant": "t-birch"}).to_string()];
    let window = seeded(&logs, GROUP, STREAM, &messages).await;

    // (case, the query string the language does not define, the text the refusal names)
    let cases: Vec<(&str, &str, &str)> = vec![
        (
            "a jsonParse call with no argument",
            "fields jsonParse() as o",
            "jsonParse",
        ),
        (
            "a jsonParse call with two arguments",
            "fields jsonParse(@message, 2) as o",
            "jsonParse",
        ),
        (
            "a jsonParse call with three arguments",
            "fields jsonParse(@message, 2, 3) as o",
            "jsonParse",
        ),
        (
            "a jsonParse call with two arguments further along the pipeline",
            "fields @message | stats count(*) as n by jsonParse(@message, items)",
            "jsonParse",
        ),
        ("an unnest with no into clause", "unnest items", "unnest"),
        (
            "an unnest whose into clause names no field",
            "unnest items into",
            "unnest",
        ),
        (
            "an unnest with no into clause before another stage",
            "fields @message | unnest items | sort @timestamp asc",
            "unnest",
        ),
        (
            "an anomaly standing on its own",
            "anomaly",
            "anomaly",
        ),
        (
            "an anomaly with no pattern command before it",
            "fields @message | anomaly",
            "anomaly",
        ),
        (
            "an anomaly before the pattern command it would read",
            "anomaly | pattern @message",
            "anomaly",
        ),
        (
            "an anomaly with a stage between it and the pattern command",
            "pattern @message | sort @sampleCount desc | anomaly",
            "anomaly",
        ),
        (
            "an anomaly after an aggregation rather than a clustering",
            "stats count(*) as n | anomaly",
            "anomaly",
        ),
        (
            "a filterIndex whose operand calls a function",
            "filterIndex strlen(tenant) = 7",
            "strlen",
        ),
        (
            "a filterIndex whose listed values are computed",
            r#"filterIndex lower(tenant) in ["t-birch"]"#,
            "lower",
        ),
        (
            "a limit any with no count",
            "fields @message | limit any",
            "limit",
        ),
        (
            "a limit any of none",
            "fields @message | limit any 0",
            "limit",
        ),
        (
            "a limit any of something that is no number",
            "fields @message | limit any many",
            "limit",
        ),
    ];
    for (case, query_string, named) in cases {
        let sentence = refused(&logs, case, GROUP, window, query_string).await;
        assert!(
            !sentence.is_empty(),
            "case {case:?}: the refusal states a sentence, got {sentence:?}"
        );
        // The query string carries the text the refusal is about, so a case cannot pass on a
        // refusal of something else entirely.
        assert!(
            query_string.contains(named),
            "case {case:?}: the query carries {named:?}"
        );
        // An `anomaly` standing anywhere but after a clustering is refused with the compile
        // failure of that command, in the words this class of refusal is worded with.
        if named == "anomaly" {
            assert_eq!(
                sentence, RECORDED_ANOMALY_AFTER_PATTERN_MESSAGE,
                "case {case:?}: expected the anomaly compile failure, got {sentence:?}"
            );
        }
    }

    // The same constructs written as the language defines them are ACCEPTED, which is what
    // makes each refusal above a refusal of the FORM rather than of the construct.
    let accepted: Vec<(&str, &str)> = vec![
        ("a jsonParse call with one argument", "fields jsonParse(@message) as o"),
        ("an unnest with its into clause", "unnest items into item"),
        ("an anomaly after a pattern", "pattern @message | anomaly"),
        ("a filterIndex comparing a field with a value", r#"filterIndex tenant = "t-birch""#),
        ("a limit any of three", "fields @message | limit any 3"),
        ("a countDistinct aggregate", "stats countDistinct(tenant) as tenants"),
    ];
    for (case, query_string) in accepted {
        // The window opens before this group was created, which only a query that compares the
        // window with its history is refused for — so the accepted anomaly query is asked over
        // a window that opens with the events it reads.
        let opens = if query_string.contains("anomaly") {
            (window.1 - 1, window.1)
        } else {
            window
        };
        let answer = logs
            .ok(
                START,
                &json!({
                    "logGroupName": GROUP,
                    "startTime": opens.0,
                    "endTime": opens.1,
                    "queryString": query_string,
                }),
            )
            .await;
        assert!(
            answer["queryId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: the query compiles and is given an id, got {answer}"
        );
    }
}
