// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH TEXT a `StartQuery` compile refusal states a place in.
//!
//! RULE: CloudWatch Logs Insights names the log groups to read and the range to read them over
//! INSIDE a query, so a request that names them as parameters states the query those parameters
//! stand for — the `SOURCE` command they stand for, then the submitted text — and that whole
//! query is what the service COMPILES. Every place a compile refusal points at is therefore a
//! place in THAT query: the `position` of the symbol the compiler stopped on, the
//! `([first,last])` span of a clause a rule is stated about, and the modelled
//! `queryCompileError.location` offsets beside them. The query the parameters stand for is
//! observable — it is the text `DescribeQueries` reports for an accepted query — so every row
//! below reads the clause's length off the SERVICE's own report of it rather than restating the
//! clause, and a refusal measured against the submitted string alone cannot pass.
//!
//! The rows span what the rule generalises over: how long the log group's name is and how many
//! groups the query reads (so the clause's length varies and the reported place moves with it),
//! which member names them (one name, a list of names, an ARN), how wide the range's values are,
//! where in the submitted text the fault sits and which line it is on — the clause is all on the
//! first line, so a fault on a later line keeps its own place — which fault class the refusal
//! states (a stage that is no command, an operand that is no count, a call to an unknown
//! function, a field the pipeline already carries), and whether the submitted query SELECTS ITS
//! OWN log groups, which leaves the parameters nothing to stand in for.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it.

use serde_json::{json, Value};

use crate::harness::{now_ms, Logs};

/// The operations under test.
const START: &str = "StartQuery";
const DESCRIBE: &str = "DescribeQueries";

/// The status, and the modelled code, a query that does not compile is refused under
/// (`smithy_query(query="operation",operation="StartQuery")` -> `MalformedQueryException`,
/// errorKind client, httpError 400).
const REFUSAL_STATUS: u16 = 400;
/// See [`REFUSAL_STATUS`].
const MALFORMED: &str = "MalformedQueryException";

/// A query string that COMPILES, started only so the service reports the query a request's
/// parameters state: what stands in front of this text is the clause they stand for.
const COMPILING_QUERY: &str = "fields @message";

/// How a row names the log groups to query: the member, and what it carries.
#[derive(Clone, Debug)]
enum Selector {
    /// `logGroupName` — "The log group on which to perform the query."
    Name(&'static str),
    /// `logGroupNames` — "The list of log groups to be queried."
    Names(Vec<&'static str>),
    /// `logGroupIdentifiers` — "The list of log groups to query … can include either the name
    /// or the ARN."
    Identifiers(Vec<String>),
    /// No member at all: the submitted query selects its own log groups, so there is no
    /// parameter for a clause to stand for.
    OwnSources,
}

impl Selector {
    /// The member this selector writes into a request.
    fn written(&self, request: &mut serde_json::Map<String, Value>) {
        match self {
            Selector::Name(name) => {
                request.insert("logGroupName".to_string(), json!(name));
            }
            Selector::Names(names) => {
                request.insert("logGroupNames".to_string(), json!(names));
            }
            Selector::Identifiers(identifiers) => {
                request.insert("logGroupIdentifiers".to_string(), json!(identifiers));
            }
            Selector::OwnSources => {}
        }
    }

    /// A query string of this row's own that COMPILES: one selecting its own log groups where
    /// no member names them, so every row can be measured the same way.
    fn compiling_query(&self) -> String {
        match self {
            Selector::OwnSources => format!("{OWN_SOURCE_COMMAND} | {COMPILING_QUERY}"),
            _ => COMPILING_QUERY.to_string(),
        }
    }
}

/// The `SOURCE` command the rows that select their own log groups open with ("the queryString
/// must include a SOURCE command to select log groups for the query", `StartQuery`).
const OWN_SOURCE_COMMAND: &str = "SOURCE logGroups(namePrefix: [\"/compiled-\"])";

/// One `StartQuery` call, answering its status and body.
async fn start(
    logs: &Logs,
    selector: &Selector,
    window: (i64, i64),
    query_string: &str,
) -> (u16, Value) {
    let mut request = serde_json::Map::new();
    selector.written(&mut request);
    request.insert("startTime".to_string(), json!(window.0));
    request.insert("endTime".to_string(), json!(window.1));
    request.insert("queryString".to_string(), json!(query_string));
    logs.call(START, &Value::Object(request)).await
}

/// How many characters the service puts IN FRONT of a submitted query string for a request with
/// these parameters, read out of the service's OWN report of the query they state: a query that
/// compiles is started with the same parameters, and `DescribeQueries` reports the query it
/// stands for — that clause and then the submitted text.
async fn clause_characters(
    logs: &Logs,
    case: &str,
    selector: &Selector,
    window: (i64, i64),
) -> usize {
    let compiling = selector.compiling_query();
    let (status, body) = start(logs, selector, window, &compiling).await;
    assert_eq!(
        status, 200,
        "case {case}: expected {compiling:?} to be accepted, got {status} with {body}"
    );
    let query_id = body["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: an accepted query is minted an id, got {body}"))
        .to_string();
    let page = logs.ok(DESCRIBE, &json!({})).await;
    let reported = page["queries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: DescribeQueries reports a list, got {page}"))
        .iter()
        .find(|query| query["queryId"].as_str() == Some(query_id.as_str()))
        .and_then(|query| query["queryString"].as_str())
        .unwrap_or_else(|| panic!("case {case}: the started query is reported, got {page}"))
        .to_string();
    let clause = reported.strip_suffix(compiling.as_str()).unwrap_or_else(|| {
        panic!("case {case}: the reported query ends with the submitted text, got {reported:?}")
    });
    clause.chars().count()
}

/// The refusal of `query_string`: the sentence of its message, with the SDK envelope this
/// service closes every refusal with stripped off, and the modelled compile-error location.
async fn refused(
    logs: &Logs,
    case: &str,
    selector: &Selector,
    window: (i64, i64),
    query_string: &str,
) -> (String, (Option<i64>, Option<i64>)) {
    let (status, body) = start(logs, selector, window, query_string).await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case}: expected the query to be refused, got {status} with {body}"
    );
    assert_eq!(
        crate::harness::error_code(&body),
        MALFORMED,
        "case {case}: expected {MALFORMED}, got {body}"
    );
    let said = body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a refusal carries a message, got {body}"))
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

/// Create the log groups the rows query.
async fn groups(logs: &Logs, names: &[&str]) {
    for name in names {
        logs.ok("CreateLogGroup", &json!({"logGroupName": name}))
            .await;
    }
}

/// Where `clause` characters of compiled clause put the text at `byte` of `query_string`: the
/// line it is on, counted from one, its position within that line, counted from zero, and its
/// character offset in the compiled query.
///
/// The clause is one line, so it moves a place on the FIRST line of the submitted text along by
/// its own length and leaves a place on any later line where it stands.
fn place(clause: usize, query_string: &str, byte: usize) -> (usize, usize, usize) {
    let before = &query_string[..byte];
    let line = before.matches('\n').count() + 1;
    let within = before
        .rsplit_once('\n')
        .map_or(before, |(_, last)| last)
        .chars()
        .count();
    let offset = clause + before.chars().count();
    let position = if line == 1 { clause + within } else { within };
    (line, position, offset)
}

/// One row of the position table: the case, how the log groups are named, the window, the
/// submitted query, the symbol the diagnostic names and the line of the submitted text it is
/// on.
type PositionRow = (
    &'static str,
    Selector,
    (i64, i64),
    &'static str,
    &'static str,
    usize,
);

/// RULE: the `position` a compile refusal states is the symbol's place in the query the service
/// COMPILED, so it is its place in the submitted text moved along by the clause the request's
/// parameters stand for.
#[tokio::test]
async fn the_position_a_compile_refusal_states_is_a_place_in_the_compiled_query() {
    let logs = Logs::new();
    const SHORT: &str = "/compiled-s";
    const LONGER: &str = "/compiled-places/a-considerably-longer-log-group-name";
    const SECOND: &str = "/compiled-places/second";
    groups(&logs, &[SHORT, LONGER, SECOND]).await;
    let (_, group_arn) = logs.group_arns(LONGER).await;
    let now_secs = now_ms() / 1_000 + 1;

    // (case, how the log groups are named, the window, the submitted query, the symbol the
    // diagnostic names, the line of the submitted text it is on)
    let cases: Vec<PositionRow> = vec![
        (
            "a stage that is no command, over a short log group name",
            Selector::Name(SHORT),
            window(),
            "fields @message | abc",
            "abc",
            1,
        ),
        (
            // The same fault at the same place in the submitted text, over a log group whose
            // name is longer: the reported position moves by exactly the clause's extra length.
            "the same fault over a much longer log group name",
            Selector::Name(LONGER),
            window(),
            "fields @message | abc",
            "abc",
            1,
        ),
        (
            "the same fault with the log group named in the list member",
            Selector::Names(vec![LONGER]),
            window(),
            "fields @message | abc",
            "abc",
            1,
        ),
        (
            "two log groups, so the clause names both of them",
            Selector::Names(vec![SHORT, SECOND]),
            window(),
            "fields @message | abc",
            "abc",
            1,
        ),
        (
            "the log group named by its ARN",
            Selector::Identifiers(vec![group_arn.clone()]),
            window(),
            "fields @message | abc",
            "abc",
            1,
        ),
        (
            // A range that opens at the epoch states that end with a single digit, which makes
            // the clause shorter — and the position moves with it.
            "a range opening at the epoch, whose first value is one digit",
            Selector::Name(SHORT),
            (0, now_secs),
            "fields @message | abc",
            "abc",
            1,
        ),
        (
            "a longer pipeline, so the fault sits further along the submitted text",
            Selector::Name(SHORT),
            window(),
            "fields @timestamp, @message | sort @timestamp | abc",
            "abc",
            1,
        ),
        (
            // The clause is all on the first line, so a fault on a LATER line of the submitted
            // text keeps its own line and its own position within it.
            "a fault on the third line of the submitted text",
            Selector::Name(LONGER),
            window(),
            "fields @message\n| sort @timestamp\n| abc",
            "abc",
            3,
        ),
        (
            // The recorded refusal's own shape: a query no stage of which names a command of
            // the language, read through to the last fault it holds.
            "a query whose stages name no command at all",
            Selector::Name(LONGER),
            (now_secs - 600, now_secs),
            "this is not valid | insights syntax",
            "insights",
            1,
        ),
        (
            "an operand that is no count of log events",
            Selector::Name(SHORT),
            window(),
            "fields @message | limit abc",
            "abc",
            1,
        ),
        (
            // The submitted query selects its own log groups, so the parameters stand in for
            // nothing and the submitted text is the whole of the compiled query.
            "a query that selects its own log groups",
            Selector::OwnSources,
            window(),
            "SOURCE logGroups(namePrefix: [\"/compiled-\"]) | abc",
            "abc",
            1,
        ),
    ];

    for (case, selector, window, query_string, symbol, line) in cases {
        let clause = clause_characters(&logs, case, &selector, window).await;
        let byte = query_string
            .rfind(symbol)
            .unwrap_or_else(|| panic!("case {case}: the row's query carries {symbol:?}"));
        let (said_line, position, offset) = place(clause, query_string, byte);
        assert_eq!(
            said_line, line,
            "case {case}: the row states the line its symbol is on"
        );
        let (said, location) = refused(&logs, case, &selector, window, query_string).await;
        assert_eq!(
            said,
            format!("unexpected symbol found {symbol} at line {line} and position {position}"),
            "case {case}: expected the place in the compiled query, whose clause is {clause} \
             characters long, got {said:?}"
        );
        assert_eq!(
            location,
            (
                Some(i64::try_from(offset).expect("an offset fits in an i64")),
                Some(
                    i64::try_from(offset + symbol.chars().count())
                        .expect("an offset fits in an i64")
                ),
            ),
            "case {case}: the modelled location states the same place, got {location:?}"
        );
    }
}

/// RULE, at the edge of the submitted text: `QueryString` has `length min 0`, so an empty query
/// string states a query that is the CLAUSE alone — the compiler runs out of input at the end of
/// it, so the diagnostic names the end of the query inside that clause and moves with it, by
/// exactly as many characters as the clause grew.
#[tokio::test]
async fn an_empty_query_string_ends_where_the_clause_does() {
    let logs = Logs::new();
    const SHORT: &str = "/compiled-e";
    const LONGER: &str = "/compiled-empty/a-considerably-longer-log-group-name";
    groups(&logs, &[SHORT, LONGER]).await;

    let mut measured: Vec<(usize, usize)> = Vec::new();
    for (case, selector) in [
        ("a short log group name", Selector::Name(SHORT)),
        ("a much longer log group name", Selector::Name(LONGER)),
    ] {
        let window = window();
        let clause = clause_characters(&logs, case, &selector, window).await;
        let (said, location) = refused(&logs, case, &selector, window, "").await;
        let opening = "unexpected symbol found <EOF> at line 1 and position ";
        let position = said
            .strip_prefix(opening)
            .and_then(|tail| tail.parse::<usize>().ok())
            .unwrap_or_else(|| {
                panic!("case {case}: expected {opening:?} and a position, got {said:?}")
            });
        assert!(
            position <= clause,
            "case {case}: the place is inside the clause the parameters stand for, which is \
             {clause} characters long, got {said:?}"
        );
        let at = i64::try_from(position).expect("an offset fits in an i64");
        assert_eq!(
            location,
            (Some(at), Some(at)),
            "case {case}: the modelled location states the same place the sentence does, got \
             {location:?}"
        );
        measured.push((clause, position));
    }

    let [(short_clause, short_position), (longer_clause, longer_position)] =
        measured.as_slice().try_into().expect("two rows were measured");
    assert_eq!(
        longer_position - short_position,
        longer_clause - short_clause,
        "case \"the place moves with the clause\": expected the end of input to move by the \
         clause's extra length, got {measured:?}"
    );
}

/// RULE, for the faults a refusal states a SPAN for rather than a point: `([first,last])` is a
/// span of that same compiled query, and so are the modelled location's offsets.
#[tokio::test]
async fn the_span_a_compile_refusal_states_is_a_span_of_the_compiled_query() {
    let logs = Logs::new();
    const SHORT: &str = "/compiled-p";
    const LONGER: &str = "/compiled-spans/a-considerably-longer-log-group-name";
    groups(&logs, &[SHORT, LONGER]).await;

    // (case, how the log groups are named, the submitted query, the sentence in front of the
    // span, the clause the span covers)
    let cases: Vec<(&str, Selector, &str, &str, &str)> = vec![
        (
            "a call to a function the language does not define",
            Selector::Name(SHORT),
            "fields @message | stats bogusfn(ms) as z",
            "Unrecognized function name: bogusfn",
            "bogusfn(ms)",
        ),
        (
            "the same call over a much longer log group name",
            Selector::Name(LONGER),
            "fields @message | stats bogusfn(ms) as z",
            "Unrecognized function name: bogusfn",
            "bogusfn(ms)",
        ),
        (
            "a command defining a field the pipeline already carries",
            Selector::Name(LONGER),
            "parse @message \"lat=*\" as lat | parse @message \"lon=*\" as lat",
            "Ephemeral field is already defined: lat",
            "parse @message \"lon=*\" as lat",
        ),
    ];

    for (case, selector, query_string, sentence, clause) in cases {
        let window = window();
        let characters = clause_characters(&logs, case, &selector, window).await;
        let byte = query_string
            .rfind(clause)
            .unwrap_or_else(|| panic!("case {case}: the row's query carries {clause:?}"));
        let (_, _, first) = place(characters, query_string, byte);
        let last = first + clause.chars().count() - 1;
        let (said, location) = refused(&logs, case, &selector, window, query_string).await;
        assert_eq!(
            said,
            format!("{sentence} ([{first},{last}])"),
            "case {case}: expected the span of the clause in the compiled query, whose own \
             clause is {characters} characters long, got {said:?}"
        );
        assert_eq!(
            location,
            (
                Some(i64::try_from(first).expect("an offset fits in an i64")),
                Some(i64::try_from(last + 1).expect("an offset fits in an i64")),
            ),
            "case {case}: the modelled location states one past the last character, got \
             {location:?}"
        );
    }
}
