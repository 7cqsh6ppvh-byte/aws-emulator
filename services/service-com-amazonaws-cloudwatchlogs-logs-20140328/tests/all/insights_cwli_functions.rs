// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CloudWatch Logs Insights QL FUNCTIONS a query computes with: the
//! string, arithmetic, datetime, IP-address and general functions, the non-aggregation `stats`
//! selections, and what a query does with a call the language defines but that is handed fewer
//! arguments than its signature requires.
//!
//! The rules under test, each judged through `StartQuery` and the rows `GetQueryResults`
//! reports:
//!
//! * every function the query syntax publishes is EVALUATED over the record in hand, so a
//!   query calling one completes and carries the value that function is defined to compute;
//! * a truth value a function answers is carried as the one or the zero it is;
//! * `earliest`/`latest` select the value of the group's earliest and latest log event by
//!   EVENT TIME, whatever order the events arrived in, and leave out the events that carry no
//!   value for the field;
//! * `sortsFirst`/`sortsLast` select the values standing at each end of the group's values in
//!   the NATURAL order — digit runs by the number they write, a value written as a number
//!   after every value that is not one — which is the same order a `sort` of those values
//!   places them in;
//! * a `stats` item may compute OVER its aggregates (`max(x) - min(x)`), which is computed
//!   once per group from the values the aggregates answered;
//! * a data protection policy's masking is what a query reads by default, and `unmask(<field>)`
//!   answers the original;
//! * a call short of an argument its signature requires compiles no query, so `StartQuery`
//!   refuses it with `MalformedQueryException` naming the rule and the clause at fault.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! a handler does not compute from the shared store cannot pass.
//!
//! The tables span what the rules generalise over rather than one query each: which GROUP of
//! functions the call belongs to (the groups the query-syntax function list gives), how many
//! arguments the call takes, whether the value is text, a number, a timestamp or an address,
//! whether an address is well formed and of which version, whether the events of a group
//! arrived in event-time order, whether a value is written as a number or as text, and which
//! function is the one short of an argument.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Value};

use crate::harness::{base_ms, batch, compiled_offset, now_ms, without_sdk_envelope, Logs};

/// The operations under test.
const START: &str = "StartQuery";
const RESULTS: &str = "GetQueryResults";

/// The status and the code a query that does not compile is refused under.
const REFUSAL_STATUS: u16 = 400;
const MALFORMED: &str = "MalformedQueryException";

/// How long a case waits, in all, for a started query to reach a terminal status: a deadline
/// generous enough for a loaded host, reached by POLLING the query rather than by sleeping for
/// a span the test guessed.
const COMPLETION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Stand up `group` with one stream holding `messages`, one event per message a second apart,
/// and answer the window a query of it is started with, in the epoch SECONDS `StartQuery`
/// documents for its range.
async fn seeded(logs: &Logs, group: &str, messages: &[String]) -> (i64, i64) {
    seeded_at(
        logs,
        group,
        "events",
        &messages
            .iter()
            .enumerate()
            .map(|(index, message)| (1_000 * (index as i64 + 1), message.clone()))
            .collect::<Vec<(i64, String)>>(),
    )
    .await
}

/// Stand up `group` with `stream` holding one event per entry of `stamped`, each at its own
/// offset in milliseconds from the suite's base instant — written one request at a time, in the
/// order the list gives, so a case can state event times that do not follow the order the
/// events ARRIVED in ("log events in a single PutLogEvents request must be in chronological
/// order", which one event per request leaves free). Answers the query window.
async fn seeded_at(
    logs: &Logs,
    group: &str,
    stream: &str,
    stamped: &[(i64, String)],
) -> (i64, i64) {
    logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    logs.ok(
        "CreateLogStream",
        &json!({"logGroupName": group, "logStreamName": stream}),
    )
    .await;
    // Aligned on a whole second, because a query's window is stated in whole SECONDS.
    let base = base_ms() / 1_000 * 1_000;
    for (offset, message) in stamped {
        logs.ok(
            "PutLogEvents",
            &json!({
                "logGroupName": group,
                "logStreamName": stream,
                "logEvents": batch(&[(base + offset, message.as_str())]),
            }),
        )
        .await;
    }
    (base / 1_000 - 60, now_ms() / 1_000 + 60)
}

/// The base instant the suite stamps its events from, aligned on a whole second.
fn base_second_ms() -> i64 {
    base_ms() / 1_000 * 1_000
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

/// RULE: every function the query syntax publishes is evaluated over the record in hand, so a
/// `fields` command calling one carries the value that function is defined to compute.
///
/// The table spans the function GROUPS the query-syntax list gives — strings, arithmetic,
/// datetime, IP addresses and the general functions — and inside each the forms that differ:
/// one argument, several, an optional one left out and written, a value that is text and one
/// that is a number.
#[tokio::test]
async fn every_published_function_computes_its_documented_value() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-functions/scalars";

    // One event, carrying a value of each kind a function reads: text, a number, an epoch
    // instant and an address.
    let epoch_ms = 1_700_000_123_456i64;
    let messages: Vec<String> = vec![json!({
        "host": "api",
        "verb": "GET",
        "port": "8080",
        "pad": "  padded  ",
        "blank": "   ",
        "empty": "",
        "lvl": "warn",
        "ms": "9",
        "neg": "-4.5",
        "ip": "198.51.100.7",
        "epoch": epoch_ms.to_string(),
    })
    .to_string()];
    let window = seeded(&logs, GROUP, &messages).await;

    // (case, the item a `fields` command computes, the value it must carry)
    //
    // Source for each signature: the operations-and-functions list of the CloudWatch Logs
    // Insights query syntax `StartQuery` refers to.
    let cases: Vec<(&str, String, String)> = vec![
        // Strings.
        (
            "concat over fields and literals",
            "concat(host, '/', verb, ':', port) as v".to_string(),
            "api/GET:8080".to_string(),
        ),
        (
            "concat over two operands",
            "concat(lvl, ip) as v".to_string(),
            "warn198.51.100.7".to_string(),
        ),
        (
            "replace substitutes every occurrence",
            "replace(ip, '.', '-') as v".to_string(),
            "198-51-100-7".to_string(),
        ),
        (
            "replace of text that occurs nowhere",
            "replace(host, 'zz', 'x') as v".to_string(),
            "api".to_string(),
        ),
        (
            "substr to the end of the string",
            "substr(verb, 1) as v".to_string(),
            "ET".to_string(),
        ),
        (
            "substr of a given length",
            "substr(ip, 0, 3) as v".to_string(),
            "198".to_string(),
        ),
        (
            "trim takes white space off both ends",
            "trim(pad) as v".to_string(),
            "padded".to_string(),
        ),
        (
            "ltrim takes it off the front",
            "ltrim(pad) as v".to_string(),
            "padded  ".to_string(),
        ),
        (
            "rtrim takes it off the back",
            "rtrim(pad) as v".to_string(),
            "  padded".to_string(),
        ),
        (
            "trim of the characters its second argument names",
            "trim(host, 'ai') as v".to_string(),
            "p".to_string(),
        ),
        (
            "toupper and tolower",
            "concat(toupper(lvl), tolower(verb)) as v".to_string(),
            "WARNget".to_string(),
        ),
        (
            "strlen counts the characters",
            "strlen(ip) as v".to_string(),
            "12".to_string(),
        ),
        (
            "strcontains answers a truth value",
            "strcontains(ip, '51.100') as v".to_string(),
            "1".to_string(),
        ),
        (
            "isempty of a field the event carries",
            "isempty(host) as v".to_string(),
            "0".to_string(),
        ),
        (
            "isempty of a field holding only white space",
            "isempty(blank) as v".to_string(),
            "0".to_string(),
        ),
        (
            "isempty of a field holding empty text",
            "isempty(empty) as v".to_string(),
            "1".to_string(),
        ),
        (
            "isempty of a field the event does not carry",
            "isempty(absent) as v".to_string(),
            "1".to_string(),
        ),
        (
            "isblank of a field holding only white space",
            "isblank(blank) as v".to_string(),
            "1".to_string(),
        ),
        (
            "isblank of a field that carries text",
            "isblank(pad) as v".to_string(),
            "0".to_string(),
        ),
        // Arithmetic.
        (
            "ceil rounds up",
            "ceil(ms / 4) as v".to_string(),
            "3".to_string(),
        ),
        (
            "floor rounds down",
            "floor(ms / 4) as v".to_string(),
            "2".to_string(),
        ),
        (
            "abs of a negative number",
            "abs(neg) as v".to_string(),
            "4.5".to_string(),
        ),
        (
            "sqrt of a square",
            "sqrt(ms) as v".to_string(),
            "3".to_string(),
        ),
        (
            "log of one is zero",
            "log(ms / 9) as v".to_string(),
            "0".to_string(),
        ),
        (
            "greatest over the row's numeric operands",
            "greatest(ms, neg, 4) as v".to_string(),
            "9".to_string(),
        ),
        (
            "least over the same operands",
            "least(ms, neg, 4) as v".to_string(),
            "-4.5".to_string(),
        ),
        // Datetime.
        (
            "fromMillis renders an epoch field as a timestamp",
            "fromMillis(epoch) as v".to_string(),
            "2023-11-14 22:15:23.456".to_string(),
        ),
        (
            "datefloor truncates to the period",
            "datefloor(fromMillis(epoch), 1h) as v".to_string(),
            "2023-11-14 22:00:00.000".to_string(),
        ),
        (
            "dateceil rounds up to the period",
            "dateceil(fromMillis(epoch), 1h) as v".to_string(),
            "2023-11-14 23:00:00.000".to_string(),
        ),
        (
            "toMillis undoes fromMillis",
            "toMillis(fromMillis(epoch)) as v".to_string(),
            epoch_ms.to_string(),
        ),
        // IP addresses.
        (
            "isValidIp of a v4 address",
            "isValidIp(ip) as v".to_string(),
            "1".to_string(),
        ),
        (
            "isValidIpV6 of a v4 address",
            "isValidIpV6(ip) as v".to_string(),
            "0".to_string(),
        ),
        (
            "isIpInSubnet inside the block",
            "isIpInSubnet(ip, '198.51.100.0/24') as v".to_string(),
            "1".to_string(),
        ),
        (
            "isIpInSubnet outside the block",
            "isIpInSubnet(ip, '10.0.0.0/8') as v".to_string(),
            "0".to_string(),
        ),
        (
            "isIpv6InSubnet of a v4 address",
            "isIpv6InSubnet(ip, '::/0') as v".to_string(),
            "0".to_string(),
        ),
        // General.
        (
            "coalesce takes the first value there is",
            "coalesce(absent, lvl) as v".to_string(),
            "warn".to_string(),
        ),
        (
            "ispresent of a field the event carries",
            "ispresent(lvl) as v".to_string(),
            "1".to_string(),
        ),
        (
            "unmask of a field nothing masked",
            "unmask(lvl) as v".to_string(),
            "warn".to_string(),
        ),
    ];

    for (case, item, expected) in cases {
        let reported = queried(&logs, case, GROUP, window, &format!("fields {item}")).await;
        assert_eq!(
            column(&reported, "v"),
            vec![Some(expected.clone())],
            "case {case:?}: expected {expected:?} from {item:?}, got {reported:?}"
        );
    }
}

/// RULE: `earliest`/`latest` select the value of the group's earliest and latest log event by
/// EVENT TIME, whatever order the events arrived in, and leave out the events carrying no value
/// for the field.
///
/// The rows span what the rule generalises over: a group whose events arrive in event-time
/// order and one whose latest event arrived first, a group one of whose events carries no value
/// for the selected field, and a group with a single event.
#[tokio::test]
async fn the_selection_aggregates_follow_event_time() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-functions/selections";

    // (offset from the base instant, the event) — the `alpha` group's events are written
    // NEWEST FIRST, so a selection that followed arrival order would answer the wrong one.
    let stamped: Vec<(i64, String)> = vec![
        (
            9_000,
            json!({"svc": "alpha", "release": "r3"}).to_string(),
        ),
        (
            3_000,
            json!({"svc": "alpha", "release": "r1"}).to_string(),
        ),
        (
            6_000,
            json!({"svc": "alpha", "release": "r2"}).to_string(),
        ),
        // The newest event of `beta` carries no value for the selected field, so the
        // selection answers the newest event that HAS one.
        (
            4_000,
            json!({"svc": "beta", "release": "b1"}).to_string(),
        ),
        (12_000, json!({"svc": "beta"}).to_string()),
        (
            2_000,
            json!({"svc": "gamma", "release": "g1"}).to_string(),
        ),
    ];
    let window = seeded_at(&logs, GROUP, "deploys", &stamped).await;

    let reported = queried(
        &logs,
        "earliest and latest per service",
        GROUP,
        window,
        "stats earliest(release) as first, latest(release) as last by svc | sort svc asc",
    )
    .await;
    assert_eq!(
        column(&reported, "svc"),
        vec![
            Some("alpha".to_string()),
            Some("beta".to_string()),
            Some("gamma".to_string())
        ],
        "one row per service, got {reported:?}"
    );
    assert_eq!(
        column(&reported, "first"),
        vec![
            Some("r1".to_string()),
            Some("b1".to_string()),
            Some("g1".to_string())
        ],
        "case \"earliest by event time\": got {reported:?}"
    );
    assert_eq!(
        column(&reported, "last"),
        vec![
            Some("r3".to_string()),
            Some("b1".to_string()),
            Some("g1".to_string())
        ],
        "case \"latest by event time, skipping the event with no value\": got {reported:?}"
    );
}

/// RULE: `sortsFirst`/`sortsLast` select the values standing at each end of the group's values
/// in the NATURAL order, which is the same order a `sort` of those values places them in.
///
/// The rows span what that order generalises over: values whose digits decide the order
/// (`item2` before `item10`, which a code-point order would reverse), values that are plain
/// text, and a group mixing text with a value written as a number.
#[tokio::test]
async fn the_sort_selections_follow_the_natural_order() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-functions/sorted";

    let messages: Vec<String> = vec![
        json!({"grp": "alpha", "v": "item10"}).to_string(),
        json!({"grp": "alpha", "v": "item2"}).to_string(),
        json!({"grp": "alpha", "v": "item9"}).to_string(),
        json!({"grp": "beta", "v": "melon"}).to_string(),
        json!({"grp": "beta", "v": "apple"}).to_string(),
        json!({"grp": "beta", "v": "7"}).to_string(),
        json!({"grp": "delta", "v": "0012"}).to_string(),
        json!({"grp": "delta", "v": "9"}).to_string(),
    ];
    let window = seeded(&logs, GROUP, &messages).await;

    let reported = queried(
        &logs,
        "the extremes of each group's values",
        GROUP,
        window,
        "stats sortsFirst(v) as first, sortsLast(v) as last by grp | sort grp asc",
    )
    .await;
    // (case, the group, the value that sorts first, the value that sorts last)
    let expected: Vec<(&str, &str, &str, &str)> = vec![
        ("digits decide the order", "alpha", "item2", "item10"),
        ("text before a value written as a number", "beta", "apple", "7"),
        ("two values written as numbers", "delta", "9", "0012"),
    ];
    let groups = column(&reported, "grp");
    for (case, group, first, last) in expected {
        let at = groups
            .iter()
            .position(|held| held.as_deref() == Some(group))
            .unwrap_or_else(|| panic!("case {case:?}: a row for {group}, got {reported:?}"));
        assert_eq!(
            reported[at].get("first").map(String::as_str),
            Some(first),
            "case {case:?}: sortsFirst of {group}, got {reported:?}"
        );
        assert_eq!(
            reported[at].get("last").map(String::as_str),
            Some(last),
            "case {case:?}: sortsLast of {group}, got {reported:?}"
        );
    }

    // The same order drives a `sort`, so the rows a sort of those values produces open with the
    // value `sortsFirst` answered and close with the one `sortsLast` answered.
    let ordered = queried(
        &logs,
        "a sort of the same values",
        GROUP,
        window,
        "fields v | filter grp = 'alpha' | sort v asc",
    )
    .await;
    assert_eq!(
        column(&ordered, "v"),
        vec![
            Some("item2".to_string()),
            Some("item9".to_string()),
            Some("item10".to_string())
        ],
        "case \"a sort follows the same natural order\": got {ordered:?}"
    );
}

/// RULE: a `stats` item may compute OVER its aggregates, which is computed once per group from
/// the values those aggregates answered.
///
/// The rows span the forms such an item takes: arithmetic over two aggregates, arithmetic
/// between an aggregate and a literal, a scalar function OF an aggregate, and a bare aggregate
/// (the row that computes nothing further).
#[tokio::test]
async fn a_stats_item_computes_over_its_aggregates() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-functions/aggregate-expressions";

    let stamped: Vec<(i64, String)> = vec![
        (1_000, json!({"ms": "10"}).to_string()),
        (2_000, json!({"ms": "40"}).to_string()),
        (3_000, json!({"ms": "70"}).to_string()),
    ];
    let window = seeded_at(&logs, GROUP, "latencies", &stamped).await;
    let base = base_second_ms();

    // (case, the item, the value the one group reports for it)
    let cases: Vec<(&str, String, String)> = vec![
        (
            "arithmetic over two aggregates",
            "max(ms) - min(ms) as v".to_string(),
            "60".to_string(),
        ),
        (
            "an aggregate against a literal",
            "sum(ms) / 4 as v".to_string(),
            "30".to_string(),
        ),
        (
            "a scalar function of an aggregate",
            "ceil(avg(ms) / 7) as v".to_string(),
            "6".to_string(),
        ),
        (
            "an aggregate over a function of the record",
            format!("min(toMillis(@timestamp)) - {base} as v"),
            "1000".to_string(),
        ),
        (
            "a bare aggregate, which computes nothing further",
            "count(*) as v".to_string(),
            "3".to_string(),
        ),
    ];
    for (case, item, expected) in cases {
        let reported = queried(&logs, case, GROUP, window, &format!("stats {item}")).await;
        assert_eq!(
            column(&reported, "v"),
            vec![Some(expected.clone())],
            "case {case:?}: expected {expected:?} from {item:?}, got {reported:?}"
        );
    }
}

/// RULE: a data protection policy's masking is what a query reads by DEFAULT, and
/// `unmask(<field>)` answers the original of the masked event.
#[tokio::test]
async fn unmask_answers_the_original_of_a_masked_event() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-functions/masked";

    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let identifier = "arn:aws:dataprotection::aws:data-identifier/EmailAddress";
    logs.ok(
        "PutDataProtectionPolicy",
        &json!({
            "logGroupIdentifier": GROUP,
            "policyDocument": json!({
                "Name": "cwli-functions-policy",
                "Version": "2021-06-01",
                "Statement": [
                    {
                        "Sid": "audit",
                        "DataIdentifier": [identifier],
                        "Operation": {"Audit": {"FindingsDestination": {}}},
                    },
                    {
                        "Sid": "mask",
                        "DataIdentifier": [identifier],
                        "Operation": {"Deidentify": {"MaskConfig": {}}},
                    },
                ],
            })
            .to_string(),
        }),
    )
    .await;
    logs.ok(
        "CreateLogStream",
        &json!({"logGroupName": GROUP, "logStreamName": "signins"}),
    )
    .await;
    let base = base_second_ms();
    let original = "signin ok for jdoe@example.com from console";
    logs.ok(
        "PutLogEvents",
        &json!({
            "logGroupName": GROUP,
            "logStreamName": "signins",
            "logEvents": batch(&[(base + 1_000, original)]),
        }),
    )
    .await;
    let window = (base / 1_000 - 60, now_ms() / 1_000 + 60);

    let reported = queried(
        &logs,
        "the masked message and its original",
        GROUP,
        window,
        "fields @message, unmask(@message) as raw | filter @message like /signin ok/",
    )
    .await;
    let masked = column(&reported, "@message");
    assert_eq!(
        masked.len(),
        1,
        "case \"a masked event is still matched\": got {reported:?}"
    );
    let masked = masked[0]
        .clone()
        .unwrap_or_else(|| panic!("the row carries @message, got {reported:?}"));
    assert!(
        !masked.contains("jdoe@example.com") && masked.contains('*'),
        "case \"the policy masks what a query reads\": got {masked:?}"
    );
    assert_eq!(
        column(&reported, "raw"),
        vec![Some(original.to_string())],
        "case \"unmask answers the original\": got {reported:?}"
    );

    // The same choice is what `GetLogRecord$unmask` makes of the record the row points at: the
    // de-identified message by default, and the message as it was ingested where the read asks
    // for it.
    let pointer = reported[0]
        .get("@ptr")
        .cloned()
        .unwrap_or_else(|| panic!("the row carries a pointer, got {reported:?}"));
    for (case, unmask, expected) in [
        ("a record read without unmask", false, masked.clone()),
        ("a record read with unmask", true, original.to_string()),
    ] {
        let record = logs
            .ok(
                "GetLogRecord",
                &json!({"logRecordPointer": pointer, "unmask": unmask}),
            )
            .await;
        assert_eq!(
            record["logRecord"]["@message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: got {record}"
        );
    }
}

/// RULE: a string function computes how long its result would be BEFORE building it, so a call
/// whose result could not be carried by a computed value computes nothing — the query still
/// completes, and the row simply carries no value for that column.
///
/// The rows span the two shapes a result grows by: a substitution, whose length is the
/// subject's plus one replacement per occurrence, and a concatenation, whose length is the sum
/// of its operands.
#[tokio::test]
async fn a_string_function_whose_result_would_be_too_long_computes_nothing() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-functions/ceiling";

    // A message of one repeated character, so a substitution of that character has as many
    // occurrences as the message has characters.
    const OCCURRENCES: usize = 200_000;
    let messages: Vec<String> = vec!["a".repeat(OCCURRENCES)];
    let window = seeded(&logs, GROUP, &messages).await;

    // (case, the item, the column it defines)
    let cases: [(&str, String, &str); 2] = [
        (
            "a substitution that would grow the message past what a value may hold",
            format!("replace(@message, 'a', '{}') as v", "x".repeat(64)),
            "v",
        ),
        (
            "a concatenation of more text than a value may hold",
            "concat(@message, @message, @message, @message, @message, @message) as w".to_string(),
            "w",
        ),
    ];
    for (case, item, name) in cases {
        let reported = queried(
            &logs,
            case,
            GROUP,
            window,
            &format!("fields strlen(@message) as n, {item}"),
        )
        .await;
        assert_eq!(
            column(&reported, name),
            vec![None],
            "case {case:?}: the call computes no value, got {reported:?}"
        );
        // The query itself still ran: the other column of the same projection is computed.
        assert_eq!(
            column(&reported, "n"),
            vec![Some(OCCURRENCES.to_string())],
            "case {case:?}: the rest of the projection is computed, got {reported:?}"
        );
    }
}

/// RULE, the other way round: a call handed fewer arguments than its signature requires
/// compiles no query, so `StartQuery` refuses it with `MalformedQueryException` stating that
/// rule and the span of the clause at fault.
///
/// The rows span the functions the rule holds for — a datetime truncation, a string function,
/// an arithmetic one and an IP-address one — and the two ways a truncation can be short of its
/// period: leaving it out, and writing text that is no span of time. The selection aggregates
/// are judged by the second table: they are refused the same way, but which SENTENCE the
/// service states for a selection named with no field at all is not settled here, so the cases
/// assert the refusal and not a wording.
#[tokio::test]
async fn a_call_short_of_a_required_argument_compiles_no_query() {
    let logs = Logs::new();
    const GROUP: &str = "/cwli-functions/refusals";

    let messages: Vec<String> = vec![json!({"v": "one", "ms": "1"}).to_string()];
    let window = seeded(&logs, GROUP, &messages).await;

    // (case, the query string the language does not accept)
    let cases: Vec<(&str, &str)> = vec![
        (
            "a date truncation with no period",
            "fields datefloor(@timestamp) as floored",
        ),
        (
            "a date truncation whose period is no span of time",
            "fields datefloor(@timestamp, 1x) as floored",
        ),        (
            "a date truncation that rounds up, with no period",
            "fields dateceil(@timestamp) as ceiled",
        ),
        ("a replace with no replacement", "fields replace(v, 'o') as r"),
        ("a strcontains with nothing to look for", "fields strcontains(v) as c"),
        ("a strlen with no string", "fields strlen() as n"),
        ("a greatest with no operand", "fields greatest() as g"),
        ("a subnet test with no subnet", "fields isIpInSubnet(v) as i"),
        ("a toMillis with no timestamp", "fields toMillis() as t"),
    ];
    for (case, query_string) in cases {
        let said = refused(&logs, case, GROUP, window, query_string).await;
        // The clause at fault is the whole command that writes the call, stated as its FIRST
        // and LAST character in the text the service compiled — the submitted string after the
        // clause the request's parameters stand for.
        let offset = compiled_offset(&[GROUP], window.0, window.1, query_string);
        let expected = format!(
            "Too Few Arguments ([{offset},{}])",
            offset + query_string.chars().count() - 1
        );
        assert_eq!(
            said, expected,
            "case {case:?}: expected {expected:?}, got {said:?}"
        );
    }

    // The selection aggregates, each named with no field to select a value of: the refusal is
    // the rule under test here, and the sentence it states is deliberately not asserted.
    for (case, query_string) in [
        ("an earliest with no field", "stats earliest() as first by v"),
        ("a latest with no field", "stats latest() as last by v"),
        ("a sortsFirst with no field", "stats sortsFirst() as first"),
        ("a sortsLast with no field", "stats sortsLast() as last"),
    ] {
        refused(&logs, case, GROUP, window, query_string).await;
    }

    // A call whose own argument is a call of SEVERAL arguments is not short of anything: the
    // period is the truncation's second argument, not the comma inside the call it truncates.
    // Nor is a period written in any of the units a fixed span of time is written in.
    for (case, query_string) in [
        ("a date truncation with its period", "fields datefloor(@timestamp, 1m) as floored"),
        ("a period in seconds", "fields datefloor(@timestamp, 30s) as floored"),
        ("a period in hours", "fields datefloor(@timestamp, 6h) as floored"),
        ("a period in days", "fields dateceil(@timestamp, 1d) as ceiled"),
        ("a period in weeks", "fields datefloor(@timestamp, 1w) as floored"),
        (
            "a truncation of a value computed from two fields",
            "fields datefloor(coalesce(absent, @timestamp), 1h) as floored",
        ),
        (
            "a truncation that rounds up, of the same value",
            "fields dateceil(coalesce(absent, @timestamp), 30m) as ceiled",
        ),
        ("an earliest over a field", "stats earliest(v) as first"),
        ("a sortsLast over a field", "stats sortsLast(v) as last"),
        ("a replace with all three arguments", "fields replace(v, 'o', 'O') as r"),
        ("a subnet test with its subnet", "fields isIpInSubnet(v, '10.0.0.0/8') as i"),
    ] {
        let reported = queried(&logs, case, GROUP, window, query_string).await;
        assert!(
            !reported.is_empty(),
            "case {case:?}: the query must answer its rows, got {reported:?}"
        );
    }
}
