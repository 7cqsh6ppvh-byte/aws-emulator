// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the interactive-session flow driven ON THE SERVICE'S OWN CLOCK: a
//! session created, polled to `READY`, a cell run on it, polled to its terminal state, and
//! then every statement ADDRESS that session answers.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour over state the service really holds.
//!
//! What separates this suite from the statement suites beside it ([`crate::statements`],
//! [`crate::statement_execution`]) is that NOTHING here is made due through the store: the
//! sibling suites move the due instants a session and its statements owe so a case does not
//! wait for them, which cannot show that a client polling the live service ever leaves the
//! initial states. So this suite polls for the CONDITION — the session reporting `READY`, the
//! statement reporting a state it never leaves — against a deadline far longer than the spans
//! involved, and asserts nothing about how long anything took.
//!
//! The rule under test: a session leaves `PROVISIONING` for `READY` on the clock alone, a
//! statement run on it leaves `WAITING` for its terminal state on the clock and its own
//! execution, and `GetStatement` then answers each address by the session's own id space —
//! an id it minted reads back, an id inside the space it does not hold is the session-state
//! refusal, and an id outside the space is the statement miss.
//!
//! The rows differ along where the id asked for sits relative to the space the session has
//! minted.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::messages;
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator_on, error_code, error_message, ok};

/// The `SessionStatus` values this suite observes, of the modelled enum (`PROVISIONING`,
/// `READY`, `FAILED`, `TIMEOUT`, `STOPPING`, `STOPPED`, from
/// `smithy_query(query="shape",shape="SessionStatus")`).
const STATUS_PROVISIONING: &str = "PROVISIONING";
const STATUS_READY: &str = "READY";

/// The `StatementState` values a statement never leaves again, of the modelled enum
/// (`WAITING`, `RUNNING`, `AVAILABLE`, `CANCELLING`, `CANCELLED`, `ERROR`, from
/// `smithy_query(query="shape",shape="StatementState")`).
const TERMINAL_STATES: [&str; 3] = ["AVAILABLE", "CANCELLED", "ERROR"];

/// The state a cell that ran to its end comes to rest in.
const STATE_AVAILABLE: &str = "AVAILABLE";

/// An IAM role ARN of the form the modelled `OrchestrationRoleArn` pattern requires
/// (`^arn:aws[^:]*:iam::[0-9]*:role/.+$`).
const ROLE: &str = "arn:aws:iam::000000000000:role/GlueSessionRole";

/// How long a poll here waits for the condition it waits on.
///
/// DELIBERATELY generous, and nothing is asserted about elapsed time: what the poll waits for
/// is the service's own owed spans plus one real run of a cell's code, so a window far longer
/// than both is what separates "not yet" from "never", on a host of any speed.
const CONDITION_DEADLINE: Duration = Duration::from_secs(180);

/// The gap between two reads of a client that polls — not a span anything is expected to
/// finish inside.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Poll `GetSession` until it reports `READY`, and answer the `Session` it then reports.
async fn session_at_ready(router: &MultiServiceRouter, id: &str) -> Value {
    let deadline = SystemTime::now() + CONDITION_DEADLINE;
    loop {
        let read = ok(router, "GetSession", &json!({ "Id": id })).await;
        if read.pointer("/Session/Status").and_then(Value::as_str) == Some(STATUS_READY) {
            return read["Session"].clone();
        }
        assert!(
            SystemTime::now() < deadline,
            "the session must reach {STATUS_READY} on the service's own clock, and it reports \
             {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll `GetStatement` until the statement `statement` of `id` reports a state it never
/// leaves, and answer the `Statement` it then reports.
async fn statement_at_rest(router: &MultiServiceRouter, id: &str, statement: i64) -> Value {
    let deadline = SystemTime::now() + CONDITION_DEADLINE;
    loop {
        let read = ok(
            router,
            "GetStatement",
            &json!({ "SessionId": id, "Id": statement }),
        )
        .await;
        let state = read
            .pointer("/Statement/State")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if TERMINAL_STATES.contains(&state) {
            return read["Statement"].clone();
        }
        assert!(
            SystemTime::now() < deadline,
            "statement {statement} must come to rest on the service's own clock, and it reports \
             {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The whole flow a notebook client drives, with nothing made due through the store: the
/// session reaches `READY`, the cell reaches its terminal state carrying what its own code
/// computed, and each statement address is then answered by the session's id space.
#[tokio::test]
async fn a_polled_session_and_statement_reach_their_settled_states() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(engine);
    let session = "polled-to-ready";

    let created = ok(
        &router,
        "CreateSession",
        &json!({
            "Id": session,
            "Role": ROLE,
            "Command": { "Name": "glueetl", "PythonVersion": "3" },
            "GlueVersion": "5.0",
            "Timeout": 15,
            "IdleTimeout": 15,
        }),
    )
    .await;
    assert_eq!(
        created.pointer("/Session/Status").and_then(Value::as_str),
        Some(STATUS_PROVISIONING),
        "a session is still being provisioned when its create returns, got {created}"
    );

    let ready = session_at_ready(&router, session).await;
    assert_eq!(
        ready.get("Role").and_then(Value::as_str),
        Some(ROLE),
        "the ready session must report the role it runs as, got {ready}"
    );

    // A cell whose answer cannot be echoed from the request: what the statement reports is
    // what the code COMPUTED on the session's runtime.
    let submitted = ok(
        &router,
        "RunStatement",
        &json!({ "SessionId": session, "Code": "1 + 1" }),
    )
    .await;
    let minted = submitted["Id"]
        .as_i64()
        .unwrap_or_else(|| panic!("RunStatement must answer the Id it minted, got {submitted}"));

    let settled = statement_at_rest(&router, session, minted).await;
    assert_eq!(
        settled["State"].as_str(),
        Some(STATE_AVAILABLE),
        "a cell that ran to its end must come to rest in {STATE_AVAILABLE}, got {settled}"
    );
    assert_eq!(
        settled
            .pointer("/Output/Data/TextPlain")
            .and_then(Value::as_str)
            .map(str::trim),
        Some("2"),
        "the statement must report the value its own code computed, got {settled}"
    );

    // (case, the id asked for, the modelled error the read answers, the sentence it carries)
    let misses: Vec<(&str, i64, &str, String)> = vec![
        (
            "the id the session would mint next",
            minted + 1,
            "IllegalSessionStateException",
            messages::STATEMENT_ILLEGAL_SESSION_STATUS.to_string(),
        ),
        (
            "one past the id space",
            minted + 2,
            "EntityNotFoundException",
            messages::statement_not_found((minted + 2) as i32),
        ),
        (
            "far above the id space",
            minted + 987_654,
            "EntityNotFoundException",
            messages::statement_not_found((minted + 987_654) as i32),
        ),
    ];

    for (case, id, expected_code, expected_message) in &misses {
        let (status, body) = call(
            &router,
            "GetStatement",
            &json!({ "SessionId": session, "Id": id }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: a statement the session does not hold must be refused, got {status} \
             with {body}"
        );
        assert!(
            error_code(&body).ends_with(expected_code),
            "case {case}: expected {expected_code} for id {id}, got {} in {body}",
            error_code(&body)
        );
        assert_eq!(
            &error_message(&body),
            expected_message,
            "case {case}: unexpected wording for id {id}, got {body}"
        );
    }

    // The id the session DID mint still reads back after those refusals, so the misses were
    // about the ids asked for and not about the session.
    let again = ok(
        &router,
        "GetStatement",
        &json!({ "SessionId": session, "Id": minted }),
    )
    .await;
    assert_eq!(
        again.pointer("/Statement/Id").and_then(Value::as_i64),
        Some(minted),
        "the read must echo the id it was asked for, got {again}"
    );
}
