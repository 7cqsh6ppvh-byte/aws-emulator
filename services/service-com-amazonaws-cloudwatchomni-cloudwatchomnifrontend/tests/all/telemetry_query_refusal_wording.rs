// SPDX-License-Identifier: CC0-1.0

//! How CloudWatchOmni WORDS the telemetry-query refusals a client branches on: a pagination
//! token this service did not mint, a scan that bounds no window, and a `sessionId` the
//! caller holds no session under. The status and the error code of each are pinned by the
//! suites that exercise the operations; what this one pins is the message, which is part of
//! the contract too.
//!
//! The rules asserted, over tables spanning each class rather than one request:
//!
//! * a paged read handed a `nextToken` this service did not mint for THAT read is a
//!   `ValidationException` (400) whose whole message is the one fixed sentence
//!   [`INVALID_NEXT_TOKEN`] — it names neither the read that was asked nor the token that was
//!   sent, so every paged read of this service words the refusal identically, and a token of
//!   another collection or of another query is refused like text that is no token at all;
//! * a start whose reading bounds no window is a `ValidationException` (400) naming the
//!   TABLE that scan would have read — the datastore the reading reached, whether the query
//!   named it itself or reached it through a view — and then what to add to bound one;
//! * a start naming a `sessionId` within the member's modelled form that the caller holds no
//!   session under is a `ValidationException` (400) that NAMES the id: the fixed text
//!   `session ` and ` not found` around the `sessionId` the request carried. A session the
//!   caller STOPPED is the other answer — it was held, so the refusal says the session is
//!   over — which is why the rows below cross both.
//!
//! Every assertion reads the whole message out of the rpcv2Cbor error envelope, so what is
//! checked is what a client reads rather than how a handler happens to render its error, and
//! names its case and the actual value.

use aws_smithy_schema::serde::SerializableStruct;
use aws_smithy_schema::Schema;

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::{
    GetTelemetryQueryResultsInput, ListAccessGrantsInput, ListAccessProfilesInput, ListDomainsInput,
    ListOmniDashboardsInput, ListOmniSlosInput, ListSpacesInput, ListTelemetryQuerySessionsInput,
    ListViewsInput, SearchPrincipalsInput, StartTelemetryQueryInput,
    GET_TELEMETRY_QUERY_RESULTS_INPUT_SCHEMA, LIST_ACCESS_GRANTS_INPUT_SCHEMA,
    LIST_ACCESS_PROFILES_INPUT_SCHEMA, LIST_DOMAINS_INPUT_SCHEMA,
    LIST_OMNI_DASHBOARDS_INPUT_SCHEMA, LIST_OMNI_SLOS_INPUT_SCHEMA, LIST_SPACES_INPUT_SCHEMA,
    LIST_TELEMETRY_QUERY_SESSIONS_INPUT_SCHEMA, LIST_VIEWS_INPUT_SCHEMA,
    SEARCH_PRINCIPALS_INPUT_SCHEMA, START_TELEMETRY_QUERY_INPUT_SCHEMA,
};
use omni::state::{DEFAULT_DATASTORE, SESSION_TERMINATED_MESSAGE};

use super::telemetry_query_execution::Omni;
use super::validation_message_wording::error_envelope;

/// The error code every refusal below carries, as the model declares it with `@httpError
/// 400`.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The status that error carries.
const VALIDATION_STATUS: u16 = 400;

/// The WHOLE message a refusal of a pagination token this service did not mint carries.
///
/// Written here rather than read off the service, so a wording that drifted fails: it is
/// entirely fixed text, naming the member that was wrong and nothing of the request.
const INVALID_NEXT_TOKEN: &str = "Invalid nextToken";

/// A well-formed `SpaceId` (its modelled UUID pattern): the refusals below are decided
/// before anything is looked up, so nothing has to name an existing resource.
const SPACE_ID: &str = "00000000-0000-4000-8000-000000000000";

/// A well-formed `DomainId` (its modelled `^d-[0-9a-z]{1,25}$`).
const DOMAIN_ID: &str = "d-0000000000";

/// The window a query bounds its scan with, so the start used for setup is admitted.
const WINDOW: &str = "WHERE timestamp BETWEEN '2026-01-01T00:00:00Z' AND '2026-01-02T00:00:00Z'";

/// A bounded query over the account's own datastore.
fn bounded_query() -> String {
    format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}")
}

/// Drive `input` at `operation` over the wire, require the modelled refusal, and answer the
/// whole message it stated.
async fn refusal_message<I: SerializableStruct>(
    omni: &Omni,
    case: &str,
    operation: &str,
    input_schema: &Schema,
    input: &I,
) -> String {
    let (status, body) = omni.over_the_wire(operation, input_schema, input).await;
    let (code, message) = error_envelope(case, &body);
    assert_eq!(
        (status, code.as_str()),
        (VALIDATION_STATUS, VALIDATION_EXCEPTION),
        "case {case:?}: expected {VALIDATION_STATUS} {VALIDATION_EXCEPTION}, got {status} \
         {code:?}: {message:?}"
    );
    message
}

/// Require that the paged read `operation` refused `input` with the service's one sentence.
async fn expect_invalid_next_token<I: SerializableStruct>(
    omni: &Omni,
    case: &str,
    operation: &str,
    input_schema: &Schema,
    input: &I,
) {
    let message = refusal_message(omni, case, operation, input_schema, input).await;
    assert_eq!(
        message, INVALID_NEXT_TOKEN,
        "case {case:?}: expected the message {INVALID_NEXT_TOKEN:?}, got {message:?}"
    );
}

#[tokio::test]
async fn a_result_cursor_this_service_did_not_mint_is_refused_with_one_fixed_sentence() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let submitted = omni
        .start_query(&session, &bounded_query())
        .await
        .expect("a bounded query over the account's datastore");
    let another = omni
        .start_query(&session, &bounded_query())
        .await
        .expect("a second query of the caller's");

    // Rows span the FORM a token that names no resume point in this read can take: one this
    // service minted for another query's results, one it minted for another collection
    // entirely, text that is no token of this service at all, hex carrying a foreign scope,
    // hex carrying this read's own scope with a cursor that is not a count, and the empty
    // string (`GetTelemetryQueryResults$nextToken` is a plain String, so the boundary admits
    // it and the handler decides it).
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
            "a token minted for a session listing",
            omni::state::encode_query_session_page_token(1),
        ),
        ("text this service never minted", "not-a-token".to_string()),
        (
            "hex carrying another collection's scope",
            ::hex::encode("telemetry-query-sessions:1"),
        ),
        (
            "hex carrying this read's scope with a cursor that is no count",
            ::hex::encode(format!(
                "telemetry-query-rows:{}:beginning",
                submitted.query_id
            )),
        ),
        ("the empty token", String::new()),
    ] {
        expect_invalid_next_token(
            &omni,
            case,
            "GetTelemetryQueryResults",
            GET_TELEMETRY_QUERY_RESULTS_INPUT_SCHEMA,
            &GetTelemetryQueryResultsInput {
                query_id: submitted.query_id.clone(),
                next_token: Some(token),
                max_results: None,
            },
        )
        .await;
    }

    // And the cursor this service DID mint for this read still resumes it, so the refusal is
    // the answer to a foreign token rather than to every token.
    let (status, _) = omni
        .over_the_wire(
            "GetTelemetryQueryResults",
            GET_TELEMETRY_QUERY_RESULTS_INPUT_SCHEMA,
            &GetTelemetryQueryResultsInput {
                query_id: submitted.query_id.clone(),
                next_token: Some(omni::state::encode_telemetry_query_row_page_token(
                    &submitted.query_id,
                    1,
                )),
                max_results: None,
            },
        )
        .await;
    assert_eq!(
        status, 200,
        "a cursor this service minted for this read resumes it, got {status}"
    );
}

#[tokio::test]
async fn every_paged_read_words_an_unminted_cursor_the_same_way() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let submitted = omni
        .start_query(&session, &bounded_query())
        .await
        .expect("a bounded query over the account's datastore");

    // The refusal names no operation, so it cannot differ by operation: every paged read of
    // this service, each handed the same text that is no cursor it minted, with the members
    // the boundary requires filled in with well-formed values. One call per operation,
    // because each takes its own input shape.
    let foreign = Some("not-a-cursor-this-service-minted".to_string());

    expect_invalid_next_token(
        &omni,
        "GetTelemetryQueryResults",
        "GetTelemetryQueryResults",
        GET_TELEMETRY_QUERY_RESULTS_INPUT_SCHEMA,
        &GetTelemetryQueryResultsInput {
            query_id: submitted.query_id.clone(),
            next_token: foreign.clone(),
            max_results: None,
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListTelemetryQuerySessions",
        "ListTelemetryQuerySessions",
        LIST_TELEMETRY_QUERY_SESSIONS_INPUT_SCHEMA,
        &ListTelemetryQuerySessionsInput {
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListViews",
        "ListViews",
        LIST_VIEWS_INPUT_SCHEMA,
        &ListViewsInput {
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListSpaces",
        "ListSpaces",
        LIST_SPACES_INPUT_SCHEMA,
        &ListSpacesInput {
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListDomains",
        "ListDomains",
        LIST_DOMAINS_INPUT_SCHEMA,
        &ListDomainsInput {
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListOmniDashboards",
        "ListOmniDashboards",
        LIST_OMNI_DASHBOARDS_INPUT_SCHEMA,
        &ListOmniDashboardsInput {
            space_id: SPACE_ID.to_string(),
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListAccessProfiles",
        "ListAccessProfiles",
        LIST_ACCESS_PROFILES_INPUT_SCHEMA,
        &ListAccessProfilesInput {
            space_id: SPACE_ID.to_string(),
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListAccessGrants",
        "ListAccessGrants",
        LIST_ACCESS_GRANTS_INPUT_SCHEMA,
        &ListAccessGrantsInput {
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "ListOmniSlos",
        "ListOmniSlos",
        LIST_OMNI_SLOS_INPUT_SCHEMA,
        &ListOmniSlosInput {
            space_id: SPACE_ID.to_string(),
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
    expect_invalid_next_token(
        &omni,
        "SearchPrincipals",
        "SearchPrincipals",
        SEARCH_PRINCIPALS_INPUT_SCHEMA,
        &SearchPrincipalsInput {
            domain_id: DOMAIN_ID.to_string(),
            search_query: "a".to_string(),
            next_token: foreign.clone(),
            ..Default::default()
        },
    )
    .await;
}

#[tokio::test]
async fn a_scan_that_bounds_no_window_is_refused_naming_the_table_it_would_have_read() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    omni.create_view("view.unbounded", &format!("SELECT * FROM {DEFAULT_DATASTORE}"))
        .await
        .expect("a view over the account's datastore with no window of its own");

    // Rows span how the reading reaches the datastore whose scan is unbounded: the query's
    // own FROM clause, a predicate that selects without bounding a range, a bound on one side
    // only, and a view whose definition reads the datastore unbounded — the table named is
    // the datastore the reading reached, not the name the query wrote.
    for (case, query_string) in [
        (
            "no predicate at all",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE}"),
        ),
        (
            "a predicate that bounds no range",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} WHERE level = 'ERROR'"),
        ),
        (
            "a bound on one side only",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} WHERE ts > '2026-01-01'"),
        ),
        (
            "a view that reads the datastore unbounded",
            "SELECT * FROM view.unbounded".to_string(),
        ),
    ] {
        let message = refusal_message(
            &omni,
            case,
            "StartTelemetryQuery",
            START_TELEMETRY_QUERY_INPUT_SCHEMA,
            &StartTelemetryQueryInput {
                query_string: query_string.clone(),
                session_id: session.clone(),
            },
        )
        .await;
        let expected = format!(
            "validation error: Time range for table '{DEFAULT_DATASTORE}' exceeds 365 days. \
             Add WHERE `@timestamp` BETWEEN <start_ns> AND <end_ns>."
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
    }

    // A reading that DOES bound its window is admitted, so the refusal answers an unbounded
    // scan rather than every scan.
    let (status, _) = omni
        .over_the_wire(
            "StartTelemetryQuery",
            START_TELEMETRY_QUERY_INPUT_SCHEMA,
            &StartTelemetryQueryInput {
                query_string: bounded_query(),
                session_id: session.clone(),
            },
        )
        .await;
    assert_eq!(
        status, 200,
        "a scan that bounds the window it reads is admitted, got {status}"
    );
}

#[tokio::test]
async fn a_start_naming_a_session_the_caller_holds_nothing_under_names_that_id() {
    let omni = Omni::new();
    let open = omni.start_session().await.expect("an open session");
    let stopped = omni.start_session().await.expect("a second session");
    omni.stop_session(&stopped).await.expect("the caller's own");
    let theirs = omni.as_caller("AKIDANOTHER");
    let their_session = theirs.start_session().await.expect("their own session");

    // Rows span what a `sessionId` within the member's modelled form (`@length(1, 64)`,
    // `@pattern ^[a-z0-9-]+$`) can name that is not a session THIS caller holds open: the
    // shortest and the longest id the model admits, a digits-only id, an id in the form this
    // service mints, a hyphenated id, and a real session another caller started. Each is
    // told that no session is held under that id, with the id taken from the request.
    let longest = "q".repeat(64);
    for (case, session_id) in [
        ("the shortest id the model admits", "a".to_string()),
        ("the longest id the model admits", longest.clone()),
        ("a digits-only id", "7".to_string()),
        (
            "an id in the form this service mints",
            "9f3c1d2e-0000-4000-8000-00000000abcd".to_string(),
        ),
        ("a hyphenated id nobody holds", "no-such-session".to_string()),
        ("a session another caller started", their_session.clone()),
    ] {
        let message = refusal_message(
            &omni,
            case,
            "StartTelemetryQuery",
            START_TELEMETRY_QUERY_INPUT_SCHEMA,
            &StartTelemetryQueryInput {
                query_string: bounded_query(),
                session_id: session_id.clone(),
            },
        )
        .await;
        let expected = format!("session {session_id} not found");
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
    }

    // The other clause is unchanged: a session this caller held and STOPPED is told the
    // session is over rather than that nothing is held under its id.
    let message = refusal_message(
        &omni,
        "a session the caller stopped",
        "StartTelemetryQuery",
        START_TELEMETRY_QUERY_INPUT_SCHEMA,
        &StartTelemetryQueryInput {
            query_string: bounded_query(),
            session_id: stopped.clone(),
        },
    )
    .await;
    assert_eq!(
        message, SESSION_TERMINATED_MESSAGE,
        "case {:?}: expected the message {SESSION_TERMINATED_MESSAGE:?}, got {message:?}",
        "a session the caller stopped"
    );

    // And the session the caller holds open is served, so the refusal answers an id that
    // names nothing rather than every id.
    let (status, _) = omni
        .over_the_wire(
            "StartTelemetryQuery",
            START_TELEMETRY_QUERY_INPUT_SCHEMA,
            &StartTelemetryQueryInput {
                query_string: bounded_query(),
                session_id: open.clone(),
            },
        )
        .await;
    assert_eq!(
        status, 200,
        "a query in the session the caller holds open is admitted, got {status}"
    );
}
