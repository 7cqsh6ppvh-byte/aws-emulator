// SPDX-License-Identifier: CC0-1.0

//! The WINDOW rule a telemetry query is held to, and the refusal a reading that leaves it
//! unbounded earns, read off the wire as a client reads it.
//!
//! The rule, over a table of readings rather than one recorded exchange: a scan is held to
//! the window it reads — the statement's own predicates TOGETHER WITH the definitions of the
//! views it reads through have to bound some field from BELOW and from ABOVE, or the query is
//! refused with `ValidationException` (400) whose message states the longest range a scan may
//! read and the predicate that bounds one, naming the TABLE that scan would have read: the
//! datastore the reading reached, whether the statement named it itself or reached it through
//! a view, a join, a sub-query or a common table expression.
//!
//! Rows differ along what the rule generalises over — the FORM of the predicate, the FIELD it
//! is written on, and the DEPTH the reading reaches the datastore at — because none of those
//! is what the rule is about. The admitted rows are the other side of the same rule: a
//! reading that does bound its window is served, so the refusal answers an unbounded scan
//! rather than every scan.
//!
//! Every assertion names its case and the actual value, and every message is read out of the
//! rpcv2Cbor error envelope, so what is checked is the whole message a client reads.

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::{StartTelemetryQueryInput, START_TELEMETRY_QUERY_INPUT_SCHEMA};
use omni::state::{DEFAULT_DATASTORE, QUERY_STATUS_COMPLETE};

use super::telemetry_query_execution::Omni;
use super::validation_message_wording::error_envelope;

/// The error code the refusal carries, as the model declares it with `@httpError 400`.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The WHOLE message a reading that bounds no window earns, for the table the scan would
/// have read.
///
/// Written out here rather than read off the service, so a wording that drifts fails: the
/// fixed text names the longest range a scan may read and then the predicate to add, with
/// `<start_ns>` and `<end_ns>` part of that fixed text — they are what the CALLER is told to
/// fill in. The one variable part is the table.
fn window_refusal(table: &str) -> String {
    format!(
        "validation error: Time range for table '{table}' exceeds 365 days. Add WHERE \
         `@timestamp` BETWEEN <start_ns> AND <end_ns>."
    )
}

/// Submit `query_string` in `session` over the wire and answer the status and the whole
/// message of whatever came back (the message is empty on a served submission).
async fn submit(omni: &Omni, session: &str, query_string: &str, case: &str) -> (u16, String) {
    let (status, body) = omni
        .over_the_wire(
            "StartTelemetryQuery",
            START_TELEMETRY_QUERY_INPUT_SCHEMA,
            &StartTelemetryQueryInput {
                query_string: query_string.to_string(),
                session_id: session.to_string(),
            },
        )
        .await;
    if status == 200 {
        return (status, String::new());
    }
    let (code, message) = error_envelope(case, &body);
    assert_eq!(
        code, VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code:?}: {message:?}"
    );
    (status, message)
}

#[tokio::test]
async fn a_reading_that_bounds_no_window_is_refused_naming_the_datastore_it_would_have_scanned() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    // The views the rows below read through: one over the datastore with no window of its
    // own, one that reads THAT one, and one whose definition does bound a window.
    omni.create_view(
        "view.unbounded",
        &format!("SELECT * FROM {DEFAULT_DATASTORE}"),
    )
    .await
    .expect("a view over the account's datastore with no window of its own");
    omni.create_view("view.of_the_unbounded", "SELECT * FROM view.unbounded")
        .await
        .expect("a view over that view");

    // Rows differ along the FORM of the predicate and the DEPTH at which the reading reaches
    // the datastore; every one of them leaves the scanned range open on at least one side, so
    // every one of them earns the same refusal, naming the datastore the reading reached.
    for (case, query_string) in [
        (
            "no predicate at all",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE}"),
        ),
        (
            "a predicate that selects without bounding a range",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} WHERE level = 'ERROR'"),
        ),
        (
            "a lower bound only",
            format!("SELECT * FROM {DEFAULT_DATASTORE} WHERE ts >= '2026-01-01T00:00:00Z'"),
        ),
        (
            "an upper bound only",
            format!("SELECT * FROM {DEFAULT_DATASTORE} WHERE ts < '2026-01-02T00:00:00Z'"),
        ),
        (
            "a negated BETWEEN, which excludes a range rather than bounding one",
            format!(
                "SELECT * FROM {DEFAULT_DATASTORE} WHERE ts NOT BETWEEN \
                 '2026-01-01T00:00:00Z' AND '2026-01-02T00:00:00Z'"
            ),
        ),
        (
            "one bound on each of two different fields",
            format!("SELECT * FROM {DEFAULT_DATASTORE} WHERE opened >= 1 AND closed <= 2"),
        ),
        (
            "a view that reads the datastore unbounded",
            "SELECT * FROM view.unbounded".to_string(),
        ),
        (
            "a view two levels above the datastore, unbounded throughout",
            "SELECT count(*) AS n FROM view.of_the_unbounded".to_string(),
        ),
        (
            "a join of the datastore and a view, neither bounding a window",
            format!("SELECT * FROM {DEFAULT_DATASTORE} JOIN view.unbounded ON true"),
        ),
        (
            "a common table expression over the datastore, unbounded",
            format!(
                "WITH recent AS (SELECT * FROM {DEFAULT_DATASTORE}) SELECT count(*) AS n FROM \
                 recent"
            ),
        ),
        (
            "a sub-query reading the datastore, unbounded",
            format!(
                "SELECT * FROM {DEFAULT_DATASTORE} WHERE service IN (SELECT service FROM \
                 {DEFAULT_DATASTORE})"
            ),
        ),
    ] {
        let (status, message) = submit(&omni, &session, &query_string, case).await;
        let expected = window_refusal(DEFAULT_DATASTORE);
        assert_eq!(
            (status, message.as_str()),
            (400, expected.as_str()),
            "case {case:?}: expected 400 {expected:?}, got {status} {message:?}"
        );
    }
}

#[tokio::test]
async fn a_reading_that_bounds_its_window_is_served_however_the_bound_is_written() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    omni.create_view(
        "view.bounded",
        &format!(
            "SELECT service FROM {DEFAULT_DATASTORE} WHERE ts BETWEEN '2026-01-01T00:00:00Z' \
             AND '2026-01-02T00:00:00Z'"
        ),
    )
    .await
    .expect("a view that bounds the window of its own scan");
    omni.create_view("view.of_the_bounded", "SELECT * FROM view.bounded")
        .await
        .expect("a view over that view");

    // Rows differ along HOW the window is bounded — the operator, the side the field stands
    // on, the field's own name, and whether the statement or a definition it reads through
    // carries it — because the rule is about bounding a range from both sides, not about how
    // a caller writes it.
    for (case, query_string) in [
        (
            "a BETWEEN over the datastore's instant field",
            format!(
                "SELECT count(*) AS n FROM {DEFAULT_DATASTORE} WHERE `@timestamp` BETWEEN \
                 to_timestamp('2026-01-01T00:00:00Z') AND to_timestamp('2026-01-02T00:00:00Z')"
            ),
        ),
        (
            "a BETWEEN over another field the dataset carries",
            format!(
                "SELECT * FROM {DEFAULT_DATASTORE} WHERE ts BETWEEN '2026-01-01T00:00:00Z' AND \
                 '2026-01-02T00:00:00Z'"
            ),
        ),
        (
            "a pair of comparisons",
            format!(
                "SELECT * FROM {DEFAULT_DATASTORE} WHERE ts >= '2026-01-01T00:00:00Z' AND ts <= \
                 '2026-01-02T00:00:00Z'"
            ),
        ),
        (
            "a pair written with the field on the right",
            format!(
                "SELECT * FROM {DEFAULT_DATASTORE} WHERE '2026-01-01T00:00:00Z' <= ts AND \
                 '2026-01-02T00:00:00Z' > ts"
            ),
        ),
        (
            "a bounded window beside a predicate that selects",
            format!(
                "SELECT * FROM {DEFAULT_DATASTORE} WHERE level = 'ERROR' AND ts > \
                 '2026-01-01T00:00:00Z' AND ts < '2026-01-02T00:00:00Z'"
            ),
        ),
        (
            "a view that carries the window of its own scan, the query carrying none",
            "SELECT * FROM view.bounded".to_string(),
        ),
        (
            "a view two levels above the bounded one",
            "SELECT count(*) AS n FROM view.of_the_bounded".to_string(),
        ),
    ] {
        let (status, message) = submit(&omni, &session, &query_string, case).await;
        assert_eq!(
            (status, message.as_str()),
            (200, ""),
            "case {case:?}: a reading that bounds its window is served, got {status} {message:?}"
        );
    }

    // And the run of one of them is a real run the reader reports, so what the rule admits is
    // a query this account can answer rather than a submission that goes nowhere.
    let submitted = omni
        .start_query(
            &session,
            &format!(
                "SELECT count(*) AS n FROM {DEFAULT_DATASTORE} WHERE ts BETWEEN \
                 '2026-01-01T00:00:00Z' AND '2026-01-02T00:00:00Z'"
            ),
        )
        .await
        .expect("a bounded query over the account's datastore");
    let read = omni
        .results_of(&submitted.query_id)
        .await
        .expect("the results of the admitted query");
    assert_eq!(
        read.status, QUERY_STATUS_COMPLETE,
        "the admitted query's run is over when the submission answered, got {:?}",
        read.status
    );
}
