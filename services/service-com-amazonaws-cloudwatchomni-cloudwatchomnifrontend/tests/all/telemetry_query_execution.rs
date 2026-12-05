// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for CloudWatchOmni's telemetry QUERIES: what a query may read, what a
//! run answers, and what a stop leaves behind.
//!
//! Every call goes through a real operation handler holding the SAME shared engine the
//! router hands every service, so a submission is observable by the reader that runs next,
//! and one row of each table is driven over the rpcv2Cbor wire so what a real client reads
//! is what is asserted.
//!
//! The rules each test pins, rather than one recorded exchange:
//!
//! * a query is submitted in a session the caller holds OPEN: an id the caller holds no
//!   session under is a `ValidationException` (400) naming the id nothing is held under, a
//!   session the caller stopped is the same status saying the session is over, and neither
//!   records anything;
//! * a query reads the account's telemetry, so it names where to read it from, every name it
//!   names resolves — against the account's datastore or against a view the store holds,
//!   each view read through its definition AS IT NOW STANDS — and the reading bounds the
//!   window it scans; every query that breaks one of those is a `ValidationException` (400)
//!   carrying the clause it broke, and records nothing;
//! * an admitted query is RECORDED and its run is over when the submission answers, so
//!   `GetTelemetryQueryResults` reports `Complete`, the rows the scan matched and the
//!   statistics of that scan — and reports the same thing however often it is asked;
//! * the rows are what the statement answers over the telemetry the account holds, which is
//!   none: a statement that reports records answers no rows, and one that aggregates them
//!   answers the one row SQL folds an empty input into;
//! * a view is a queryable table only while the account defines it as one: redefining it
//!   changes what a query over it reads, and deleting it leaves its name resolving to
//!   nothing;
//! * `StopTelemetryQuery` ends a run that is still going and leaves a finished one exactly as
//!   it was, so a completed query's results stay readable, and a repeated stop answers the
//!   same success; a `queryId` the caller submitted nothing under is a
//!   `ResourceNotFoundException` (404);
//! * a result read is paged at the `maxResults` the request asks for, and a `nextToken` this
//!   service did not mint is refused.
//!
//! Each assertion names its case and the actual value, so a failure identifies the row of
//! the table that broke.

use std::collections::HashMap;
use std::sync::Arc;

use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::CborCodec;
use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext, OperationError, Service,
};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::create_view::{CreateView, CreateViewError};
use omni::ops::delete_view::{DeleteView, DeleteViewError};
use omni::ops::get_telemetry_query_results::{
    GetTelemetryQueryResults, GetTelemetryQueryResultsError,
};
use omni::ops::get_view::{GetView, GetViewError};
use omni::ops::list_telemetry_query_sessions::{
    ListTelemetryQuerySessions, ListTelemetryQuerySessionsError,
};
use omni::ops::start_telemetry_query::{StartTelemetryQuery, StartTelemetryQueryError};
use omni::ops::start_telemetry_query_session::{
    StartTelemetryQuerySession, StartTelemetryQuerySessionError,
};
use omni::ops::stop_telemetry_query::{StopTelemetryQuery, StopTelemetryQueryError};
use omni::ops::stop_telemetry_query_session::{
    StopTelemetryQuerySession, StopTelemetryQuerySessionError,
};
use omni::ops::types::{
    CreateViewInput, CreateViewOutput, DeleteViewInput, GetTelemetryQueryResultsInput,
    GetTelemetryQueryResultsOutput, GetViewInput, GetViewOutput, ListTelemetryQuerySessionsInput,
    ListTelemetryQuerySessionsOutput, StartTelemetryQueryInput, StartTelemetryQueryOutput,
    StartTelemetryQuerySessionInput, StopTelemetryQueryInput, StopTelemetryQuerySessionInput,
    UpdateViewInput, START_TELEMETRY_QUERY_INPUT_SCHEMA,
};
use omni::ops::update_view::{UpdateView, UpdateViewError};
use omni::state::{
    session_not_found_message, table_not_found_message, time_range_not_bounded_message,
    DEFAULT_DATASTORE, INVALID_SQL, QUERY_MUST_BE_A_SELECT_QUERY, QUERY_MUST_BE_ONE_STATEMENT,
    QUERY_MUST_NAME_A_DATASTORE, QUERY_STATUS_COMPLETE, SESSION_TERMINATED_MESSAGE,
    TELEMETRY_QUERY_NOT_FOUND_MESSAGE,
};

use super::validation_message_wording::error_envelope;

/// The region the suite signs for.
const REGION: &str = "us-west-2";

/// The access key id the suite signs with; a second one stands for another principal,
/// because a session and a query belong to the caller that created them.
const ACCESS_KEY_ID: &str = "AKIDTELEMETRY";

/// The window a query bounds its scan with, over a field name a caller is free to pick: the
/// rule is about bounding a range, not about which field carries the instants.
const WINDOW: &str = "WHERE timestamp BETWEEN '2026-01-01T00:00:00Z' AND '2026-01-02T00:00:00Z'";

/// The request metadata a caller signing with `access_key_id` arrives with: a caller's
/// identity is read off the SigV4 credential scope.
fn signed_request_parts_for(access_key_id: &str) -> http::request::Parts {
    let (parts, ()) = http::Request::builder()
        .method("POST")
        .uri("/service/CloudWatchOmniFrontend/operation/Unused")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/cloudwatch/aws4_request, \
                 SignedHeaders=host, Signature=emulator"
            ),
        )
        .body(())
        .expect("a well-formed request")
        .into_parts();
    parts
}

/// One emulator: one shared engine, the service mounted on a router, and the request
/// metadata a handler reads.
pub(crate) struct Omni {
    engine: Arc<engine::InMemoryEngine>,
    service: omni::EmulatedService<engine::InMemoryEngine>,
    router: MultiServiceRouter,
    parts: http::request::Parts,
}

impl Omni {
    pub(crate) fn new() -> Self {
        Self::for_caller(ACCESS_KEY_ID)
    }

    pub(crate) fn for_caller(access_key_id: &str) -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(omni::EmulatedService::new(Arc::clone(&engine)));
        Self {
            service: omni::EmulatedService::new(Arc::clone(&engine)),
            engine,
            router,
            parts: signed_request_parts_for(access_key_id),
        }
    }

    /// The same emulator — the same store — reached by another principal.
    pub(crate) fn as_caller(&self, access_key_id: &str) -> Self {
        Self {
            service: omni::EmulatedService::new(Arc::clone(&self.engine)),
            engine: Arc::clone(&self.engine),
            router: self.router.clone(),
            parts: signed_request_parts_for(access_key_id),
        }
    }

    fn ctx(&self) -> OperationContext<'_> {
        OperationContext::new(
            &self.parts,
            self.service.definition().identity(),
            EmbeddedEmulator::from_router(self.router.clone()),
        )
    }

    pub(crate) async fn start_session(&self) -> Result<String, StartTelemetryQuerySessionError> {
        StartTelemetryQuerySession::new(Arc::clone(&self.engine))
            .handle(
                StartTelemetryQuerySessionInput { session_name: None },
                &self.ctx(),
            )
            .await
            .map(|output| output.session_id)
    }

    pub(crate) async fn stop_session(
        &self,
        session_id: &str,
    ) -> Result<(), StopTelemetryQuerySessionError> {
        StopTelemetryQuerySession::new(Arc::clone(&self.engine))
            .handle(
                StopTelemetryQuerySessionInput {
                    session_id: session_id.to_string(),
                },
                &self.ctx(),
            )
            .await
            .map(|_| ())
    }

    async fn list_sessions(
        &self,
    ) -> Result<ListTelemetryQuerySessionsOutput, ListTelemetryQuerySessionsError> {
        ListTelemetryQuerySessions::new(Arc::clone(&self.engine))
            .handle(ListTelemetryQuerySessionsInput::default(), &self.ctx())
            .await
    }

    pub(crate) async fn start_query(
        &self,
        session_id: &str,
        query_string: &str,
    ) -> Result<StartTelemetryQueryOutput, StartTelemetryQueryError> {
        StartTelemetryQuery::new(Arc::clone(&self.engine))
            .handle(
                StartTelemetryQueryInput {
                    query_string: query_string.to_string(),
                    session_id: session_id.to_string(),
                },
                &self.ctx(),
            )
            .await
    }

    pub(crate) async fn results(
        &self,
        input: GetTelemetryQueryResultsInput,
    ) -> Result<GetTelemetryQueryResultsOutput, GetTelemetryQueryResultsError> {
        GetTelemetryQueryResults::new(Arc::clone(&self.engine))
            .handle(input, &self.ctx())
            .await
    }

    pub(crate) async fn results_of(
        &self,
        query_id: &str,
    ) -> Result<GetTelemetryQueryResultsOutput, GetTelemetryQueryResultsError> {
        self.results(GetTelemetryQueryResultsInput {
            query_id: query_id.to_string(),
            next_token: None,
            max_results: None,
        })
        .await
    }

    async fn stop_query(&self, query_id: &str) -> Result<(), StopTelemetryQueryError> {
        StopTelemetryQuery::new(Arc::clone(&self.engine))
            .handle(
                StopTelemetryQueryInput {
                    query_id: query_id.to_string(),
                },
                &self.ctx(),
            )
            .await
            .map(|_| ())
    }

    pub(crate) async fn create_view(
        &self,
        name: &str,
        definition: &str,
    ) -> Result<CreateViewOutput, CreateViewError> {
        CreateView::new(Arc::clone(&self.engine))
            .handle(
                CreateViewInput {
                    name: name.to_string(),
                    definition: definition.to_string(),
                    description: None,
                    tags: None,
                    client_token: None,
                },
                &self.ctx(),
            )
            .await
    }

    async fn update_view_definition(
        &self,
        name: &str,
        definition: &str,
    ) -> Result<(), UpdateViewError> {
        UpdateView::new(Arc::clone(&self.engine))
            .handle(
                UpdateViewInput {
                    name: name.to_string(),
                    definition: Some(definition.to_string()),
                    description: None,
                },
                &self.ctx(),
            )
            .await
            .map(|_| ())
    }

    async fn get_view(&self, name: &str) -> Result<GetViewOutput, GetViewError> {
        GetView::new(Arc::clone(&self.engine))
            .handle(
                GetViewInput {
                    name: name.to_string(),
                },
                &self.ctx(),
            )
            .await
    }

    async fn delete_view(&self, name: &str) -> Result<(), DeleteViewError> {
        DeleteView::new(Arc::clone(&self.engine))
            .handle(
                DeleteViewInput {
                    name: name.to_string(),
                },
                &self.ctx(),
            )
            .await
            .map(|_| ())
    }

    /// Dispatch one rpcv2Cbor request over HTTP and return the status and body.
    pub(crate) async fn over_the_wire<I: SerializableStruct>(
        &self,
        operation: &str,
        input_schema: &Schema,
        input: &I,
    ) -> (u16, bytes::Bytes) {
        let codec = CborCodec::default();
        let mut serializer = codec.create_serializer();
        serializer
            .write_struct(input_schema, input)
            .expect("the input shape serializes");
        let mut builder = http::Request::builder()
            .method("POST")
            .uri(format!(
                "/service/CloudWatchOmniFrontend/operation/{operation}"
            ))
            .header("content-type", "application/cbor")
            .header("smithy-protocol", "rpc-v2-cbor");
        for (name, value) in &self.parts.headers {
            builder = builder.header(name, value);
        }
        let request = builder
            .body(bytes::Bytes::from(serializer.finish()))
            .expect("a well-formed rpcv2Cbor request");
        let response = self.router.dispatch(request).await;
        (response.status().as_u16(), response.body().clone())
    }
}

/// Require a modelled failure with the status, the error code and the message the service
/// words that refusal with.
pub(crate) fn expect_refusal<
    O: std::fmt::Debug,
    E: OperationError + std::fmt::Debug + std::fmt::Display,
>(
    case: &str,
    result: Result<O, E>,
    expected_status: u16,
    expected_code: &str,
    expected_message: &str,
) {
    match result {
        Ok(output) => panic!(
            "case {case:?}: expected {expected_code} ({expected_status}), got Ok({output:?})"
        ),
        Err(error) => {
            assert_eq!(
                (error.shape_name(), error.http_status()),
                (expected_code, expected_status),
                "case {case:?}: expected {expected_code} ({expected_status}), got {error:?}"
            );
            let rendered = error.to_string();
            assert!(
                rendered.ends_with(expected_message),
                "case {case:?}: expected the message {expected_message:?}, got {rendered:?}"
            );
        }
    }
}

/// A row as the wire carries one: a map of column to value.
fn row(columns: &[(&str, &str)]) -> HashMap<String, String> {
    columns
        .iter()
        .map(|(column, value)| ((*column).to_string(), (*value).to_string()))
        .collect()
}

#[tokio::test]
async fn a_submitted_query_is_recorded_and_its_results_are_read_back() {
    let omni = Omni::new();
    let session = omni
        .start_session()
        .await
        .expect("a session is the caller's to start");
    let submitted = omni
        .start_query(
            &session,
            &format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
        )
        .await
        .expect("a bounded query over the account's datastore is admitted");

    assert_eq!(
        submitted.session_id, session,
        "the answer names the session the query was submitted in, got {submitted:?}"
    );
    // `queryId` is `@length(1..64)` and `^[a-z0-9-]+$`.
    assert!(
        (1..=64).contains(&submitted.query_id.len())
            && submitted
                .query_id
                .chars()
                .all(|character| character.is_ascii_lowercase()
                    || character.is_ascii_digit()
                    || character == '-'),
        "the minted queryId must be of the form the model fixes, got {:?}",
        submitted.query_id
    );

    let read = omni
        .results_of(&submitted.query_id)
        .await
        .expect("the query the caller submitted is the caller's to read");
    assert_eq!(
        read.status, QUERY_STATUS_COMPLETE,
        "the run is over when the submission answered, got {read:?}"
    );
    // The account's datastore holds no telemetry record, so the aggregation folds an empty
    // input into its one row, the scan reports the nothing it read, and what the run MATCHED
    // is the one result record it answered.
    assert_eq!(
        read.rows.as_deref(),
        Some([row(&[("n", "0")])].as_slice()),
        "expected the one row an aggregation of no records answers, got {:?}",
        read.rows
    );
    let statistics = read.statistics.clone().expect("a run reports its statistics");
    assert_eq!(
        (
            statistics.percent_complete,
            statistics.records_scanned,
            statistics.records_matched,
            statistics.bytes_scanned,
            statistics
                .partial_results
                .as_ref()
                .and_then(|partial| partial.partial_results_detected),
        ),
        (Some(100), Some(0), Some(1), Some(0.0), Some(false)),
        "expected the statistics of a finished run over no records, got {statistics:?}"
    );
    assert!(
        read.next_token.is_none(),
        "one page carries every row, so no token resumes it, got {:?}",
        read.next_token
    );

    // A read reports; it changes nothing another reader would see.
    let again = omni
        .results_of(&submitted.query_id)
        .await
        .expect("a second read answers the same record");
    assert_eq!(
        (again.status.as_str(), again.rows.as_deref()),
        (read.status.as_str(), read.rows.as_deref()),
        "two reads of one query must answer the same thing, got {again:?}"
    );

    // Submitting the query is the latest activity in its session.
    let listed = omni.list_sessions().await.expect("the caller's sessions");
    let reported = listed
        .sessions
        .iter()
        .find(|item| item.session_id == session)
        .expect("the session the caller holds");
    assert!(
        reported
            .last_activity_at
            .is_some_and(|activity| activity.secs()
                >= reported.created_at.map_or(0, |created| created.secs())),
        "the submission is activity in the session, got {reported:?}"
    );
}

#[tokio::test]
async fn a_statement_answers_over_the_telemetry_the_account_holds() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    // Rows differ along WHAT the statement does with the records it reads, because that is
    // what decides the rows an empty input answers: reporting records answers none, folding
    // them answers the one row the fold has, and a column with no value over no records
    // carries no entry in that row.
    for (case, projection, expected) in [
        ("records reported", "service, message", vec![]),
        ("every field reported", "*", vec![]),
        ("a count", "count(*) AS n", vec![row(&[("n", "0")])]),
        (
            "a count of a field",
            "count(service) AS seen",
            vec![row(&[("seen", "0")])],
        ),
        (
            "a count beside an aggregate with no value over no records",
            "count(*) AS n, max(latency) AS worst",
            vec![row(&[("n", "0")])],
        ),
        ("a sum, which has no value over no records", "sum(latency) AS total", vec![row(&[])]),
    ] {
        let submitted = omni
            .start_query(
                &session,
                &format!("SELECT {projection} FROM {DEFAULT_DATASTORE} {WINDOW}"),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is admitted: {error:?}"));
        let read = omni
            .results_of(&submitted.query_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the results are readable: {error:?}"));
        assert_eq!(
            read.rows.as_deref(),
            Some(expected.as_slice()),
            "case {case:?}: expected {expected:?}, got {:?}",
            read.rows
        );
        assert_eq!(
            read.status, QUERY_STATUS_COMPLETE,
            "case {case:?}: the run is over, got {:?}",
            read.status
        );
    }
}

#[tokio::test]
async fn a_query_that_cannot_be_read_over_the_accounts_telemetry_is_refused_and_records_nothing() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    omni.create_view("view.errors", &format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}"))
        .await
        .expect("a view over the account's datastore");

    // Rows span the ways a query string can fail to be one this account can run: the text
    // itself, the kind and the number of statements, naming nowhere to read from, naming
    // somewhere that resolves to nothing — a datastore, a view, and a name inside a view —
    // and leaving the window it scans unbounded.
    for (case, query_string, expected) in [
        (
            "no FROM clause at all",
            "SELECT 1".to_string(),
            QUERY_MUST_NAME_A_DATASTORE.to_string(),
        ),
        (
            "only a name the statement defined for itself",
            format!("WITH recent AS (SELECT 1) SELECT * FROM recent {WINDOW}"),
            QUERY_MUST_NAME_A_DATASTORE.to_string(),
        ),
        (
            "a datastore the account does not hold",
            format!("SELECT * FROM traces {WINDOW}"),
            table_not_found_message("traces"),
        ),
        (
            "a view the store holds nothing under",
            format!("SELECT * FROM view.absent {WINDOW}"),
            table_not_found_message("view.absent"),
        ),
        (
            "an unbounded scan of the datastore",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE}"),
            time_range_not_bounded_message(DEFAULT_DATASTORE),
        ),
        (
            "a scan bounded on one side only",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} WHERE timestamp > '2026-01-01'"),
            time_range_not_bounded_message(DEFAULT_DATASTORE),
        ),
        (
            "a predicate that selects without bounding a range",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} WHERE level = 'ERROR'"),
            time_range_not_bounded_message(DEFAULT_DATASTORE),
        ),
        (
            "a statement that is not a query",
            format!("DELETE FROM {DEFAULT_DATASTORE}"),
            QUERY_MUST_BE_A_SELECT_QUERY.to_string(),
        ),
        (
            "two statements",
            format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}; SELECT 1"),
            QUERY_MUST_BE_ONE_STATEMENT.to_string(),
        ),
    ] {
        let refused = omni.start_query(&session, &query_string).await;
        expect_refusal(case, refused, 400, "ValidationException", &expected);
    }

    // Text no SQL parser can read is told the parser's own reading of it, under the fixed
    // opening every such refusal carries.
    for (case, query_string) in [
        ("a misspelled keyword", "SELEC * FROM default"),
        ("a truncated query", "SELECT * FROM"),
        ("an unclosed string", "SELECT * FROM default WHERE level = 'ER"),
    ] {
        match omni.start_query(&session, query_string).await {
            Ok(output) => panic!("case {case:?}: expected a refusal, got Ok({output:?})"),
            Err(error) => {
                let rendered = error.to_string();
                assert!(
                    rendered.contains(INVALID_SQL) && !rendered.contains("sql parser error:"),
                    "case {case:?}: expected the parser's own reading after {INVALID_SQL:?}, got \
                     {rendered:?}"
                );
            }
        }
    }

    // None of the refusals recorded a query: the session reports no later activity than the
    // start that minted it, and nothing in the store answers a read.
    let listed = omni.list_sessions().await.expect("the caller's sessions");
    let reported = listed
        .sessions
        .iter()
        .find(|item| item.session_id == session)
        .expect("the session the caller holds");
    assert_eq!(
        reported.last_activity_at, reported.created_at,
        "a refused query is no activity in the session, got {reported:?}"
    );
}

#[tokio::test]
async fn a_view_is_a_queryable_table_only_while_the_account_defines_it_as_one() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let name = "view.service_errors";
    omni.create_view(
        name,
        &format!("SELECT service FROM {DEFAULT_DATASTORE} {WINDOW}"),
    )
    .await
    .expect("a view over the account's datastore");

    // A view carries the window of its own scan, so a query over it needs none of its own.
    let over_the_view = format!("SELECT * FROM {name}");
    let submitted = omni
        .start_query(&session, &over_the_view)
        .await
        .expect("a query over a view that reads the datastore is admitted");
    assert_eq!(
        omni.results_of(&submitted.query_id)
            .await
            .expect("the results")
            .status,
        QUERY_STATUS_COMPLETE,
        "the run over the view is over when the submission answered"
    );

    // Rows differ along what the account redefines the view as, because a query over a view
    // reads whatever that definition now reads.
    for (case, definition, expected) in [
        (
            "redefined over a datastore the account does not hold",
            format!("SELECT * FROM traces {WINDOW}"),
            Some(table_not_found_message("traces")),
        ),
        (
            "redefined over a view the store holds nothing under",
            format!("SELECT * FROM view.absent {WINDOW}"),
            Some(table_not_found_message("view.absent")),
        ),
        (
            "redefined over the datastore with no window",
            format!("SELECT service FROM {DEFAULT_DATASTORE}"),
            Some(time_range_not_bounded_message(DEFAULT_DATASTORE)),
        ),
        (
            "redefined to read no datastore at all",
            "SELECT 1 AS one".to_string(),
            Some(QUERY_MUST_NAME_A_DATASTORE.to_string()),
        ),
        (
            "redefined over the datastore again",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
            None,
        ),
    ] {
        omni.update_view_definition(name, &definition)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the view is the account's: {error:?}"));
        // The redefinition is what the reader answers, so it is what a query binds to.
        assert_eq!(
            omni.get_view(name)
                .await
                .unwrap_or_else(|error| panic!("case {case:?}: the view is readable: {error:?}"))
                .definition,
            definition,
            "case {case:?}: the patch must be what the view now holds"
        );

        let submitted = omni.start_query(&session, &over_the_view).await;
        match expected {
            None => {
                let admitted = submitted.unwrap_or_else(|error| {
                    panic!("case {case:?}: the query is admitted: {error:?}")
                });
                assert_eq!(
                    omni.results_of(&admitted.query_id)
                        .await
                        .unwrap_or_else(|error| panic!("case {case:?}: readable: {error:?}"))
                        .status,
                    QUERY_STATUS_COMPLETE,
                    "case {case:?}: the run is over when the submission answered"
                );
            }
            Some(message) => {
                expect_refusal(case, submitted, 400, "ValidationException", &message);
            }
        }
    }

    // A view the account released is no longer a table a query can read.
    omni.delete_view(name).await.expect("the view is released");
    expect_refusal(
        "a deleted view",
        omni.start_query(&session, &over_the_view).await,
        400,
        "ValidationException",
        &table_not_found_message(name),
    );
}

#[tokio::test]
async fn a_stop_leaves_a_finished_run_and_its_results_exactly_as_they_were() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let submitted = omni
        .start_query(
            &session,
            &format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
        )
        .await
        .expect("a bounded query over the account's datastore");
    let before = omni
        .results_of(&submitted.query_id)
        .await
        .expect("the results of the finished run");

    // Stopping a query whose run is over changes nothing about what it produced, and a
    // repeat answers the same success: the operation is `@idempotent`.
    for case in ["the first stop", "a repeated stop"] {
        omni.stop_query(&submitted.query_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is the caller's: {error:?}"));
        let after = omni
            .results_of(&submitted.query_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: still readable: {error:?}"));
        assert_eq!(
            (after.status.as_str(), after.rows.as_deref()),
            (before.status.as_str(), before.rows.as_deref()),
            "case {case:?}: a completed query's results stay readable, got {after:?}"
        );
    }

    // A query id the caller submitted nothing under resolves to nothing, whether nothing was
    // ever minted under it or another caller submitted it.
    let theirs = omni.as_caller("AKIDANOTHER");
    let their_session = theirs.start_session().await.expect("their own session");
    let their_query = theirs
        .start_query(
            &their_session,
            &format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
        )
        .await
        .expect("their own query");
    for (case, query_id) in [
        ("an id nobody holds", "00000000-0000-4000-8000-000000000000"),
        ("a query another caller submitted", their_query.query_id.as_str()),
    ] {
        expect_refusal(
            case,
            omni.results(GetTelemetryQueryResultsInput {
                query_id: query_id.to_string(),
                next_token: None,
                max_results: None,
            })
            .await,
            404,
            "ResourceNotFoundException",
            TELEMETRY_QUERY_NOT_FOUND_MESSAGE,
        );
        expect_refusal(
            case,
            omni.stop_query(query_id).await,
            404,
            "ResourceNotFoundException",
            TELEMETRY_QUERY_NOT_FOUND_MESSAGE,
        );
    }
}

#[tokio::test]
async fn a_query_runs_only_in_a_session_the_caller_holds_open() {
    let omni = Omni::new();
    let open = omni.start_session().await.expect("an open session");
    let stopped = omni.start_session().await.expect("a second session");
    omni.stop_session(&stopped).await.expect("the caller's own");
    let theirs = omni.as_caller("AKIDANOTHER");
    let their_session = theirs.start_session().await.expect("their own session");

    let query = format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}");
    // Rows span what a `sessionId` can name: the caller's open session, an id nobody holds,
    // a session another caller started, and a session this caller has stopped — the last of
    // which is told that the session is over rather than that the id is not valid.
    let unheld = "00000000-0000-4000-8000-000000000000".to_string();
    for (case, session_id, expected) in [
        ("the caller's open session", open.clone(), None),
        (
            "an id nobody holds",
            unheld.clone(),
            Some(session_not_found_message(&unheld)),
        ),
        (
            "a session another caller started",
            their_session.clone(),
            Some(session_not_found_message(&their_session)),
        ),
        (
            "a session the caller stopped",
            stopped.clone(),
            Some(SESSION_TERMINATED_MESSAGE.to_string()),
        ),
    ] {
        let submitted = omni.start_query(&session_id, &query).await;
        match expected {
            None => {
                submitted.unwrap_or_else(|error| {
                    panic!("case {case:?}: the query is admitted: {error:?}")
                });
            }
            Some(message) => {
                expect_refusal(case, submitted, 400, "ValidationException", &message);
            }
        }
    }

    // A stopped session stays in the caller's list and the other caller keeps its own.
    let listed = omni.list_sessions().await.expect("the caller's sessions");
    assert!(
        listed.sessions.iter().all(|item| item.session_id != stopped),
        "a terminated session is not one the caller holds, got {listed:?}"
    );
    assert!(
        listed.sessions.iter().any(|item| item.session_id == open),
        "the open session is still the caller's, got {listed:?}"
    );
}

#[tokio::test]
async fn a_result_read_is_paged_and_refuses_a_token_it_did_not_mint() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let submitted = omni
        .start_query(
            &session,
            &format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
        )
        .await
        .expect("a bounded query over the account's datastore");

    // Rows differ along the page size asked for, at each published bound of `maxResults`
    // (`@range(min: 1, max: 1000)`) and with none named at all: the one row the run answers
    // fits in every one of them, so no page carries a token.
    for (case, max_results) in [
        ("no page size named", None),
        ("the smallest page the model admits", Some(1)),
        ("the largest page the model admits", Some(1_000)),
    ] {
        let read = omni
            .results(GetTelemetryQueryResultsInput {
                query_id: submitted.query_id.clone(),
                next_token: None,
                max_results,
            })
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the results are readable: {error:?}"));
        assert_eq!(
            read.rows.as_deref(),
            Some([row(&[("n", "0")])].as_slice()),
            "case {case:?}: expected the one row the run answers, got {:?}",
            read.rows
        );
        assert!(
            read.next_token.is_none(),
            "case {case:?}: nothing remains beyond the page, got {:?}",
            read.next_token
        );
    }

    // A cursor past the rows the run answers is an empty page rather than a failure.
    let resumed = omni
        .results(GetTelemetryQueryResultsInput {
            query_id: submitted.query_id.clone(),
            next_token: Some(omni::state::encode_telemetry_query_row_page_token(
                &submitted.query_id,
                1,
            )),
            max_results: None,
        })
        .await
        .expect("a cursor this service minted resumes the read");
    assert_eq!(
        resumed.rows.as_deref(),
        Some([].as_slice()),
        "expected no rows beyond the one the run answers, got {:?}",
        resumed.rows
    );

    // A token minted for another query's results, one minted for another collection, and
    // text that is no token of this service at all, name no resume point.
    let another = omni
        .start_query(
            &session,
            &format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
        )
        .await
        .expect("a second query of the caller's");
    for (case, token) in [
        (
            "a token minted for another query's results",
            omni::state::encode_telemetry_query_row_page_token(&another.query_id, 1),
        ),
        (
            "a token minted for a view listing",
            omni::state::encode_view_page_token(1),
        ),
        (
            "text this service never minted",
            "not-a-token".to_string(),
        ),
    ] {
        match omni
            .results(GetTelemetryQueryResultsInput {
                query_id: submitted.query_id.clone(),
                next_token: Some(token),
                max_results: None,
            })
            .await
        {
            Ok(output) => panic!("case {case:?}: expected a refusal, got Ok({output:?})"),
            Err(error) => assert_eq!(
                (error.shape_name(), error.http_status()),
                ("ValidationException", 400),
                "case {case:?}: expected ValidationException (400), got {error:?}"
            ),
        }
    }
}

#[tokio::test]
async fn a_query_reads_the_accounts_resources_and_only_the_callers_own_records() {
    // What the resources a query READS are scoped to, and what the records it LEAVES are:
    // a view's name is its identity "within the account and region" (`CreateView`), so one
    // caller of this account queries what another defined — while the session a query runs
    // in and the record it leaves belong to the principal that made them, so no caller
    // reads another's query or the rows it produced.
    let mine = Omni::new();
    let theirs = mine.as_caller("AKIDANOTHER");

    let name = "view.account_wide";
    mine.create_view(
        name,
        &format!("SELECT service FROM {DEFAULT_DATASTORE} {WINDOW}"),
    )
    .await
    .expect("the account's view");

    // The other caller reads the account's view through its own session, and the view it
    // reads is the one this account holds — the same record `GetView` answers with.
    let their_session = theirs.start_session().await.expect("their own session");
    let their_query = theirs
        .start_query(&their_session, &format!("SELECT * FROM {name}"))
        .await
        .expect("a view of the account is any caller of the account's to read");
    assert_eq!(
        theirs
            .get_view(name)
            .await
            .expect("the account's view is readable")
            .definition,
        mine.get_view(name)
            .await
            .expect("the account's view is readable")
            .definition,
        "a view belongs to the account, so both callers read one record"
    );

    // The record that run left is the other caller's own: this caller cannot read it, and
    // cannot stop it either.
    expect_refusal(
        "the other caller's query, read by this one",
        mine.results_of(&their_query.query_id).await,
        404,
        "ResourceNotFoundException",
        TELEMETRY_QUERY_NOT_FOUND_MESSAGE,
    );
    expect_refusal(
        "the other caller's query, stopped by this one",
        mine.stop_query(&their_query.query_id).await,
        404,
        "ResourceNotFoundException",
        TELEMETRY_QUERY_NOT_FOUND_MESSAGE,
    );
    // While its own caller reads it.
    assert_eq!(
        theirs
            .results_of(&their_query.query_id)
            .await
            .expect("their own query's results")
            .status,
        QUERY_STATUS_COMPLETE,
        "the caller that submitted the query reads the run it left"
    );
}

#[tokio::test]
async fn the_wire_serves_what_the_handlers_decide() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");

    // An admitted query over the wire: HTTP 200 and a body that carries the two ids.
    let (status, body) = omni
        .over_the_wire(
            "StartTelemetryQuery",
            START_TELEMETRY_QUERY_INPUT_SCHEMA,
            &StartTelemetryQueryInput {
                query_string: format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
                session_id: session.clone(),
            },
        )
        .await;
    assert_eq!(
        status, 200,
        "a bounded query over the account's datastore is served, got {status} {body:?}"
    );

    // A refusal over the wire: the modelled status, the error code a client matches on, and
    // the whole message the service words it with.
    let (status, body) = omni
        .over_the_wire(
            "StartTelemetryQuery",
            START_TELEMETRY_QUERY_INPUT_SCHEMA,
            &StartTelemetryQueryInput {
                query_string: "SELECT 1".to_string(),
                session_id: session,
            },
        )
        .await;
    assert_eq!(status, 400, "a query that names nowhere to read from is refused");
    assert_eq!(
        error_envelope("no FROM clause over the wire", &body),
        (
            "ValidationException".to_string(),
            QUERY_MUST_NAME_A_DATASTORE.to_string()
        ),
        "the wire carries the code and the whole message the handler decided"
    );
}
