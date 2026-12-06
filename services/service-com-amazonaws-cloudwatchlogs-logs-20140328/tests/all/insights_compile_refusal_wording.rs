// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHAT a `StartQuery` compile refusal SAYS, for the four classes whose
//! wording is fixed by the service rather than built out of the query's own text.
//!
//! The rules under test, each stated one level above the request that shows it:
//!
//! * a command the CloudWatch Logs Insights query syntax writes with NO operand (`anomaly`,
//!   which reports the anomalous ones among the clusters the stage before it produced, and
//!   `diff`, which compares the stage's records with the previous period's) acts on the records
//!   it is handed, so the grammar admits nothing after the command word: a stage that writes
//!   something there is refused with the symbol the compiler stopped on and that symbol's place
//!   in the COMPILED query;
//! * a query of the ANOMALOUS patterns of its window is judged against the baseline that
//!   comparison stands on, which ends where the window opens, so a window opening before a log
//!   group it reads was created is refused with the COMPILE failure of that command — fixed text
//!   with no span of anything in it, since the fault is in the range and the groups' own log
//!   data rather than in the submitted text — and leaves no query behind;
//! * a compile fault CloudWatch Logs states no diagnosis of its own for — a `filterIndex`
//!   operand that CALLS a function, which no index can answer — is refused with the fixed text
//!   `Query cannot be compiled` and nothing else;
//! * a call handed a number of arguments its function does not take is refused with WHICH WAY it
//!   is wrong (too few of them, or too many) and the span of the offending command in the
//!   compiled query.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so an answer a
//! handler does not compute from the shared store cannot pass.
//!
//! The rows span what each rule generalises over rather than the one request an issue cites:
//! which command is written, what KIND of symbol follows it (a sigil, a bare name, a number, a
//! bracket), which line of the submitted text the fault sits on, how long the log group's name
//! is (so the clause the request's parameters stand for — and every place measured against it —
//! moves), which direction a call's argument count is wrong in, and where in the pipeline the
//! offending stage stands.

use serde_json::{json, Value};

use crate::harness::{compiled_offset, compiled_place, compiled_query, now_ms, Logs};

/// The operations under test, and the read a refused start is proved to have created nothing
/// through.
const START: &str = "StartQuery";
const DESCRIBE: &str = "DescribeQueries";

/// The status, and the modelled code, a query that does not compile is refused under
/// (`smithy_query(query="operation",operation="StartQuery")` -> `MalformedQueryException`,
/// errorKind client, httpError 400).
const REFUSAL_STATUS: u16 = 400;
/// See [`REFUSAL_STATUS`].
const MALFORMED: &str = "MalformedQueryException";

/// The two log groups the rows read, whose names differ in length: every place a refusal states
/// is a place in the query the request's parameters state, which opens with a clause naming the
/// group, so the same fault over these two groups is reported at two different offsets.
const GROUP: &str = "/compile-wording/g";
const LONGER_GROUP: &str = "/compile-wording/a-considerably-longer-log-group-name";

/// The message a query whose baseline reaches back past a read group's log data is refused with,
/// as the recorded refusal words it: the prefix every compile failure of this service opens with,
/// then what failed to compile and the rule it broke. Spelled out here rather than read from the
/// crate, so the wording itself is what the rows pin.
const RECORDED_BASELINE_MESSAGE: &str = "Compile Error - Anomaly compilation Failed : Query's \
                                         baseline end time is either before the log groups \
                                         creation time or exceeds the log groups log retention \
                                         settings";

/// The whole message a compile fault the service states no diagnosis for is refused with.
/// Spelled out here for the same reason.
const RECORDED_UNDIAGNOSED_MESSAGE: &str = "Query cannot be compiled";

/// The two labels a call handed the wrong number of arguments is refused with.
const TOO_FEW: &str = "Too Few Arguments";
const TOO_MANY: &str = "Too Many Arguments";

/// One `StartQuery` call over `group`, answering its status and body.
async fn start(logs: &Logs, group: &str, window: (i64, i64), query_string: &str) -> (u16, Value) {
    logs.call(
        START,
        &json!({
            "logGroupName": group,
            "startTime": window.0,
            "endTime": window.1,
            "queryString": query_string,
        }),
    )
    .await
}

/// The sentence a refused start states — with the SDK envelope this service closes every
/// refusal with stripped off — and the modelled compile-error location beside it.
async fn refused(
    logs: &Logs,
    case: &str,
    group: &str,
    window: (i64, i64),
    query_string: &str,
) -> (String, (Option<i64>, Option<i64>)) {
    let (status, body) = start(logs, group, window, query_string).await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with {body}"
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
    let location = &body["queryCompileError"]["location"];
    (
        crate::harness::without_sdk_envelope(case, &said, REFUSAL_STATUS, MALFORMED),
        (
            location["startCharOffset"].as_i64(),
            location["endCharOffset"].as_i64(),
        ),
    )
}

/// An hour-wide window ending now, in the epoch SECONDS `StartQuery`'s range is specified in.
fn window() -> (i64, i64) {
    let now_secs = now_ms() / 1_000 + 1;
    (now_secs - 60 * 60, now_secs)
}

/// Create the log groups the rows read.
async fn groups(logs: &Logs, names: &[&str]) {
    for name in names {
        logs.ok("CreateLogGroup", &json!({"logGroupName": name}))
            .await;
    }
}

/// The epoch second the log group `group` was created in, read off the service's own report of
/// its `creationTime` (epoch milliseconds).
async fn creation_second(logs: &Logs, group: &str) -> i64 {
    let reported = logs
        .describe_group(group)
        .await
        .unwrap_or_else(|| panic!("the log group {group} is reported once created"));
    reported
        .get("creationTime")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("a log group carries creationTime, got {reported}"))
        / 1_000
}

/// The character offset, in the query the request's parameters state, of the character at byte
/// `byte` of the submitted string — and the place the compiler states for it.
fn placed(
    group: &str,
    window: (i64, i64),
    query_string: &str,
    byte: usize,
) -> (usize, usize, usize) {
    let compiled = compiled_query(&[group], window.0, window.1, query_string);
    let offset = compiled_offset(&[group], window.0, window.1, query_string)
        + query_string[..byte].chars().count();
    let (line, position) = compiled_place(&compiled, offset);
    (offset, line, position)
}

/// One row of the no-operand table: the case, the log group it reads, the submitted query, the
/// text whose first character the compiler stops at, and the symbol the refusal names.
type NoOperandRow = (&'static str, &'static str, &'static str, &'static str);

/// RULE: a command the language writes with no operand admits nothing after the command word,
/// so a stage that writes something there is refused with that symbol and its place in the
/// compiled query.
#[tokio::test]
async fn a_command_written_with_no_operand_is_refused_where_a_stage_gives_it_one() {
    let logs = Logs::new();
    groups(&logs, &[GROUP, LONGER_GROUP]).await;
    let window = window();

    // (case, the log group, the submitted query, the text the symbol opens, the symbol)
    let cases: Vec<(NoOperandRow, &'static str)> = vec![
        (
            (
                "an anomaly given a system field",
                GROUP,
                "fields @message | pattern @message | anomaly @message",
                "@message",
            ),
            "@",
        ),
        (
            // The same fault over a log group whose name is longer: the reported place moves by
            // exactly the extra length of the clause the parameters stand for.
            (
                "the same fault over a much longer log group name",
                LONGER_GROUP,
                "fields @message | pattern @message | anomaly @message",
                "@message",
            ),
            "@",
        ),
        (
            (
                "an anomaly given a bare name",
                GROUP,
                "fields @message | pattern @message | anomaly items",
                "items",
            ),
            "items",
        ),
        (
            (
                "an anomaly given a number",
                GROUP,
                "fields @message | pattern @message | anomaly 7",
                "7",
            ),
            "7",
        ),
        (
            (
                "an anomaly given a bracketed expression",
                GROUP,
                "fields @message | pattern @message | anomaly (@message)",
                "(@message)",
            ),
            "(",
        ),
        (
            (
                "a diff given a system field",
                GROUP,
                "fields @message | diff @timestamp",
                "@timestamp",
            ),
            "@",
        ),
        (
            (
                "a diff given a bare name",
                LONGER_GROUP,
                "fields @message | diff previous",
                "previous",
            ),
            "previous",
        ),
        (
            // The clause the parameters stand for is all on the first line, so a fault on a
            // later line of the submitted text keeps its own line and its own position in it.
            (
                "an anomaly given an operand on the third line",
                LONGER_GROUP,
                "fields @message\n| pattern @message\n| anomaly @message",
                "@message",
            ),
            "@",
        ),
    ];

    for ((case, group, query_string, needle), symbol) in cases {
        let byte = query_string
            .rfind(needle)
            .unwrap_or_else(|| panic!("case {case:?}: the row's query carries {needle:?}"));
        let (offset, line, position) = placed(group, window, query_string, byte);
        let (said, location) = refused(&logs, case, group, window, query_string).await;
        assert_eq!(
            said,
            format!("unexpected symbol found {symbol} at line {line} and position {position}"),
            "case {case:?}: expected the symbol and its place in the compiled query, got {said:?}"
        );
        let first = i64::try_from(offset).expect("an offset fits in an i64");
        let last = i64::try_from(offset + symbol.chars().count()).expect("an offset fits in i64");
        assert_eq!(
            location,
            (Some(first), Some(last)),
            "case {case:?}: the modelled location states the same span, got {location:?}"
        );
    }

    // What the rule does NOT refuse: each of those commands written as the language writes it,
    // on its own.
    let accepted: [(&str, &str); 3] = [
        (
            "an anomaly after the clustering it reads, on its own",
            "fields @message | pattern @message | anomaly",
        ),
        ("a diff on its own", "fields @message | diff"),
        (
            "a diff on its own before another stage",
            "fields @message | diff | sort @timestamp desc",
        ),
    ];
    // A query of the anomalous patterns is judged against the baseline its window opens on, so
    // the accepted rows are asked over a window opening after the group was created.
    let created = creation_second(&logs, GROUP).await;
    let opens = (created + 1, created + 60 * 60);
    for (case, query_string) in accepted {
        let (status, body) = start(&logs, GROUP, opens, query_string).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to compile, got {status} with {body}"
        );
        assert!(
            body["queryId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: an accepted start answers a queryId, got {body}"
        );
    }
}

/// RULE: a query of the ANOMALOUS patterns of its window whose baseline reaches back past a read
/// group's log data is refused with the compile failure of that command — fixed text, with no
/// span of anything — and creates no query.
#[tokio::test]
async fn an_anomaly_baseline_reaching_past_a_groups_log_data_is_refused_as_a_compile_failure() {
    let logs = Logs::new();
    const BASELINE_GROUP: &str = "/compile-wording/baseline";
    groups(&logs, &[BASELINE_GROUP, LONGER_GROUP]).await;
    let created = creation_second(&logs, BASELINE_GROUP).await;
    let longer_created = creation_second(&logs, LONGER_GROUP).await;
    let day = 24 * 60 * 60;

    // (case, the log group, the window, the submitted query) — every window OPENS before the
    // group it reads was created, which is where the baseline of the comparison would have to
    // end.
    let cases: Vec<(&str, &str, (i64, i64), &str)> = vec![
        (
            "a window opening one second before the group existed",
            BASELINE_GROUP,
            (created - 1, created + 60 * 60),
            "pattern @message | anomaly",
        ),
        (
            "a window opening ten minutes before the group existed",
            BASELINE_GROUP,
            (created - 10 * 60, created + 60 * 60),
            "pattern @message | anomaly",
        ),
        (
            // 0 is the published minimum of both ends' `@range`, so this is the widest window
            // the model admits.
            "a window opening at the published minimum of the range",
            BASELINE_GROUP,
            (0, created + 60 * 60),
            "pattern @message | anomaly",
        ),
        (
            "a window opening a day before the group existed, over a longer group name",
            LONGER_GROUP,
            (longer_created - day, longer_created + 60 * 60),
            "pattern @message | anomaly",
        ),
        (
            // The command is named however the query cases it, and the fault is the same one
            // wherever in the pipeline the clustering and the comparison stand.
            "the same window under a longer pipeline, written in another case",
            BASELINE_GROUP,
            (created - 60, created + 60 * 60),
            "fields @timestamp, @message | PATTERN @message | ANOMALY",
        ),
    ];

    for (case, group, window, query_string) in cases {
        let (said, location) = refused(&logs, case, group, window, query_string).await;
        assert_eq!(
            said, RECORDED_BASELINE_MESSAGE,
            "case {case:?}: expected {RECORDED_BASELINE_MESSAGE:?}, got {said:?}"
        );
        // The fault is in the range and the groups' own log data, so there is no place in the
        // submitted text to point at — and nothing standing in for one.
        assert_eq!(
            location,
            (None, None),
            "case {case:?}: such a refusal states no span, got {location:?}"
        );
    }

    // A refused start creates nothing: no query is reported for either group, or at all.
    for filter in [
        json!({}),
        json!({"logGroupName": BASELINE_GROUP}),
        json!({"logGroupName": LONGER_GROUP}),
    ] {
        let page = logs.ok(DESCRIBE, &filter).await;
        let reported = page["queries"]
            .as_array()
            .unwrap_or_else(|| panic!("DescribeQueries reports a queries list, got {page}"))
            .clone();
        assert!(
            reported.is_empty(),
            "case the filter {filter}: a refused start creates no query, got {reported:?}"
        );
    }

    // What the rule SERVES: the same query over a window whose baseline ends after the group
    // came into existence, and the same window for a query that compares nothing.
    let served: [(&str, (i64, i64), &str); 3] = [
        (
            "an anomaly over a window opening after the group was created",
            (created + 1, created + 60 * 60),
            "pattern @message | anomaly",
        ),
        (
            "a clustering alone over a window opening before the group was created",
            (created - 10 * 60, created + 60 * 60),
            "pattern @message",
        ),
        (
            "a projection over a window opening before the group was created",
            (0, created + 60 * 60),
            "fields @timestamp, @message",
        ),
    ];
    for (case, window, query_string) in served {
        let (status, body) = start(&logs, BASELINE_GROUP, window, query_string).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        assert!(
            body["queryId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: a served start answers a queryId, got {body}"
        );
    }
}

/// RULE: a compile fault CloudWatch Logs states no diagnosis of its own for is refused with the
/// fixed text `Query cannot be compiled` and nothing else — while the modelled detail beside it
/// still carries the span of the offending text in the compiled query.
#[tokio::test]
async fn an_undiagnosed_compile_fault_is_refused_with_the_fixed_text_alone() {
    let logs = Logs::new();
    groups(&logs, &[GROUP, LONGER_GROUP]).await;
    let window = window();

    // (case, the log group, the submitted query, the call in the operand position)
    let cases: Vec<(&str, &str, &str, &str)> = vec![
        (
            "a filterIndex comparing a call with a value",
            GROUP,
            "filterIndex strlen(@logStream) = 8 | fields @message",
            "strlen(@logStream)",
        ),
        (
            "the same operand over a much longer log group name",
            LONGER_GROUP,
            "filterIndex strlen(@logStream) = 8 | fields @message",
            "strlen(@logStream)",
        ),
        (
            "a filterIndex whose listed values are computed",
            GROUP,
            "filterIndex lower(tenant) in [\"t-birch\"]",
            "lower(tenant)",
        ),
        (
            "a filterIndex over a call of two arguments, further along the pipeline",
            LONGER_GROUP,
            "fields @message | filterIndex concat(tenant, @logStream) = \"x\"",
            "concat(tenant, @logStream)",
        ),
        (
            "a filterIndex over a nested call",
            GROUP,
            "filterIndex lower(trim(tenant)) = \"t-birch\"",
            "lower(trim(tenant))",
        ),
    ];

    for (case, group, query_string, call) in cases {
        let byte = query_string
            .rfind(call)
            .unwrap_or_else(|| panic!("case {case:?}: the row's query carries {call:?}"));
        let (offset, _, _) = placed(group, window, query_string, byte);
        let (said, location) = refused(&logs, case, group, window, query_string).await;
        assert_eq!(
            said, RECORDED_UNDIAGNOSED_MESSAGE,
            "case {case:?}: expected {RECORDED_UNDIAGNOSED_MESSAGE:?}, got {said:?}"
        );
        let first = i64::try_from(offset).expect("an offset fits in an i64");
        let last = i64::try_from(offset + call.chars().count()).expect("an offset fits in an i64");
        assert_eq!(
            location,
            (Some(first), Some(last)),
            "case {case:?}: the modelled location spans the call in the compiled query, got \
             {location:?}"
        );
    }

    // What the rule does NOT refuse: the operand forms the command is written with.
    let accepted: [(&str, &str); 3] = [
        (
            "a filterIndex comparing a field with a value",
            "filterIndex tenant = \"t-birch\"",
        ),
        (
            "a filterIndex comparing a field with a list of values",
            "filterIndex tenant in [\"t-birch\", \"t-delta\"]",
        ),
        (
            "a filterIndex on a system field",
            "filterIndex @logStream = \"stream-one\" | fields @message",
        ),
    ];
    for (case, query_string) in accepted {
        let (status, body) = start(&logs, GROUP, window, query_string).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to compile, got {status} with {body}"
        );
        assert!(
            body["queryId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: an accepted start answers a queryId, got {body}"
        );
    }
}

/// RULE: a call handed a number of arguments its function does not take is refused with WHICH
/// WAY the count is wrong, and the span of the offending command in the compiled query.
#[tokio::test]
async fn a_call_given_the_wrong_number_of_arguments_is_refused_with_the_direction_and_the_span() {
    let logs = Logs::new();
    groups(&logs, &[GROUP, LONGER_GROUP]).await;
    let window = window();

    // (case, the log group, the submitted query, the label the refusal states, the command the
    // span covers). `jsonParse(logField)` takes ONE argument — the operations-and-functions list
    // of the query syntax `StartQuery` refers to — so a call of none is too few and a call of
    // two or more is too many.
    let cases: Vec<(&str, &str, &str, &str, &str)> = vec![
        (
            "a call given no argument at all",
            GROUP,
            "fields jsonParse() as m",
            TOO_FEW,
            "fields jsonParse() as m",
        ),
        (
            // The same fault over a log group whose name is longer: the span moves by exactly
            // the extra length of the clause the parameters stand for.
            "the same call over a much longer log group name",
            LONGER_GROUP,
            "fields jsonParse() as m",
            TOO_FEW,
            "fields jsonParse() as m",
        ),
        (
            "a call given no argument further along the pipeline",
            GROUP,
            "fields i | fields jsonParse() as m",
            TOO_FEW,
            "fields jsonParse() as m",
        ),
        (
            "a call given two arguments",
            GROUP,
            "fields jsonParse(raw, i) as m",
            TOO_MANY,
            "fields jsonParse(raw, i) as m",
        ),
        (
            "a call given three arguments",
            LONGER_GROUP,
            "fields jsonParse(raw, i, j) as m",
            TOO_MANY,
            "fields jsonParse(raw, i, j) as m",
        ),
        (
            "a call given two arguments inside an aggregation's grouping",
            GROUP,
            "fields @message | stats count(*) as n by jsonParse(@message, items)",
            TOO_MANY,
            "stats count(*) as n by jsonParse(@message, items)",
        ),
    ];

    for (case, group, query_string, label, clause) in cases {
        let byte = query_string
            .rfind(clause)
            .unwrap_or_else(|| panic!("case {case:?}: the row's query carries {clause:?}"));
        let (offset, _, _) = placed(group, window, query_string, byte);
        let last = offset + clause.chars().count() - 1;
        let (said, location) = refused(&logs, case, group, window, query_string).await;
        assert_eq!(
            said,
            format!("{label} ([{offset},{last}])"),
            "case {case:?}: expected the direction and the span of the command in the compiled \
             query, got {said:?}"
        );
        assert_eq!(
            location,
            (
                Some(i64::try_from(offset).expect("an offset fits in an i64")),
                Some(i64::try_from(last + 1).expect("an offset fits in an i64")),
            ),
            "case {case:?}: the modelled location states one past the last character, got \
             {location:?}"
        );
    }

    // What the rule does NOT refuse: the call written with the one argument its function takes.
    let accepted: [(&str, &str); 2] = [
        ("a call given its one argument", "fields jsonParse(@message) as m"),
        (
            "a call given its one argument, which is itself a call",
            "fields jsonParse(concat(a, b)) as m",
        ),
    ];
    for (case, query_string) in accepted {
        let (status, body) = start(&logs, GROUP, window, query_string).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to compile, got {status} with {body}"
        );
        assert!(
            body["queryId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: an accepted start answers a queryId, got {body}"
        );
    }
}
