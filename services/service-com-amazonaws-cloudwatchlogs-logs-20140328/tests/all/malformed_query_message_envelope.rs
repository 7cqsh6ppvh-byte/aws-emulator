// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for ONE thing the SDK error envelope of a `StartQuery` compile refusal is
//! not: a function of the text the caller submitted.
//!
//! The envelope every refusal of this service closes its message with — ` (Service: AWSLogs;
//! Status Code: <the status answered>; Error Code: <the code answered>; Request ID: <the id this
//! response reports>; Proxy: null)` — is the SERVICE's own account of the call, and the sentence
//! in front of it quotes the submitted query string. So a query string that carries an
//! envelope of its own, complete with a request id the caller made up, must not move, duplicate
//! or displace it: the message states exactly ONE envelope, at the end, naming the request the
//! response reports in `x-amzn-RequestId` and no id the caller wrote.
//!
//! That the refusals themselves state the envelope — for every family of compile diagnostic,
//! every query language and every refusal class — is [`crate::relayed_refusal_envelope`]; this
//! suite is only about what the submitted text cannot do to it, which is what makes the id in
//! the message readable as this call's at all.
//!
//! The rows span where the forged envelope sits in the submitted string: the stage the compiler
//! stops on, how long the pipeline before it is, and which line it is written on — each row's
//! place is read off its own query string, so a diagnostic that did not read the query cannot
//! pass.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.StartQuery` through the router that mounts it.

use serde_json::{json, Value};

use crate::harness::{envelope_request_id, now_ms, reported_request_id, Logs};

/// The operation under test.
const START: &str = "StartQuery";

/// The status, and the error code, a query that does not compile is refused under
/// (`smithy_query(query="operation",operation="StartQuery")` -> `MalformedQueryException`,
/// errorKind client, httpError 400).
const REFUSAL_STATUS: u16 = 400;
/// See [`REFUSAL_STATUS`].
const MALFORMED_QUERY: &str = "MalformedQueryException";

/// The text the envelope opens with, counted in a message to show the message states ONE.
const ENVELOPE_OPENING: &str = " (Service: AWSLogs; Status Code: ";

/// A request id no response of this emulator reports, written into the query strings below so a
/// message that reported it could only have taken it from the submitted text. It has the form a
/// request id has, which is exactly what makes it worth refusing to echo.
const FORGED_REQUEST_ID: &str = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";

/// An envelope the CALLER wrote, as a client that scraped one out of an SDK's error message
/// would paste it.
fn forged_envelope() -> String {
    format!(
        "(Service: AWSLogs; Status Code: {REFUSAL_STATUS}; Error Code: {MALFORMED_QUERY}; \
         Request ID: {FORGED_REQUEST_ID}; Proxy: null)"
    )
}

/// A window in the unit `StartQuery` documents its range in ("epoch time, the number of seconds
/// since January 1, 1970"), an hour wide and ending now.
fn window() -> (i64, i64) {
    let now_secs = now_ms() / 1_000 + 1;
    (now_secs - 60 * 60, now_secs)
}

/// RULE: the submitted text cannot forge the envelope — one envelope, at the end, naming the
/// request this response reports and no id the caller wrote.
#[tokio::test]
async fn a_submitted_envelope_does_not_displace_the_one_the_response_states() {
    let logs = Logs::new();
    const GROUP: &str = "/forged/envelope";
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let (start, end) = window();
    let forged = forged_envelope();

    // (case, the query string, the line the forged envelope is written on)
    let cases: Vec<(&str, String, usize)> = vec![
        (
            "a forged envelope as the stage the compiler stops on",
            format!("fields @message | {forged}"),
            1,
        ),
        (
            "the same stage further along a longer pipeline",
            format!("fields @timestamp, @message | sort @timestamp | limit 10 | {forged}"),
            1,
        ),
        (
            "the same stage on the second line of the query string",
            format!("fields @message\n| {forged}"),
            2,
        ),
    ];

    for (case, query_string, line) in cases {
        let request = json!({
            "logGroupName": GROUP,
            "startTime": start,
            "endTime": end,
            "queryString": query_string,
        });
        let (status, headers, payload) = logs.call_raw(START, &request).await;
        let text = String::from_utf8(payload.to_vec())
            .unwrap_or_else(|_| panic!("case {case}: the error body is text, got {payload:?}"));
        let body: Value = serde_json::from_str(&text)
            .unwrap_or_else(|_| panic!("case {case}: the error body is JSON, got {text:?}"));
        let reported = reported_request_id(case, &headers);
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case}: expected HTTP {REFUSAL_STATUS}, got {status} with {text}"
        );
        assert_eq!(
            crate::harness::error_code(&body),
            MALFORMED_QUERY,
            "case {case}: expected {MALFORMED_QUERY}, got {text}"
        );
        let said = body["message"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: a refusal carries a message, got {text}"))
            .to_string();

        // ONE envelope, and it is the one the response states: it names the id reported for THIS
        // request, so the id the caller wrote reaches neither the clause nor anything else.
        assert_eq!(
            said.matches(ENVELOPE_OPENING).count(),
            1,
            "case {case}: expected one envelope in the message, got {said:?}"
        );
        assert_eq!(
            envelope_request_id(case, &said),
            reported,
            "case {case}: expected the envelope to name the reported request, got {said:?}"
        );
        assert!(
            !text.contains(FORGED_REQUEST_ID),
            "case {case}: expected the submitted request id nowhere in the response, got {text}"
        );

        // The sentence in front of it is the compiler's diagnostic, quoting the symbol the
        // compiler stopped on out of the SUBMITTED string, at the place that symbol occupies in
        // the query the service COMPILED — the clause this request's log-group and range
        // parameters stand for and then the submitted text: the line it is on, counted from
        // one, and its position within that line, counted from zero.
        let symbol = forged
            .split_whitespace()
            .next()
            .expect("the forged envelope opens with a symbol");
        let at = query_string
            .find(symbol)
            .unwrap_or_else(|| panic!("case {case}: the row's query carries {symbol:?}"));
        let before = &query_string[..at];
        assert_eq!(
            before.matches('\n').count() + 1,
            line,
            "case {case}: the row states the line its forged envelope is on"
        );
        let compiled = crate::harness::compiled_query(&[GROUP], start, end, &query_string);
        let compiled_at =
            crate::harness::compiled_offset(&[GROUP], start, end, &query_string)
                + before.chars().count();
        let (_, position) = crate::harness::compiled_place(&compiled, compiled_at);
        assert_eq!(
            crate::harness::without_sdk_envelope(case, &said, REFUSAL_STATUS, MALFORMED_QUERY),
            format!("unexpected symbol found {symbol} at line {line} and position {position}"),
            "case {case}: expected the diagnostic for {query_string:?} in front of the \
             envelope, got {said:?}"
        );
    }
}
