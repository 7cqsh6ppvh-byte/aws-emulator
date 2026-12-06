// SPDX-License-Identifier: CC0-1.0

//! What `TestState` reports about the EXCEPTION HANDLER that answered for a failed state
//! invocation.
//!
//! The RULE under test: **`inspectionData.errorDetails` names the handlers of the tested
//! state that handled the exception — `retryIndex` is "the array index of the Retry which
//! handled the exception", which is the position of the `Retry` entry whose `ErrorEquals`
//! matched the error whether or not that entry still owes an attempt, `catchIndex` is the
//! position of the `Catch` entry that took the failure over, and
//! `retryBackoffIntervalSeconds` is reported only for the attempt a retriable failure still
//! owes.** How many attempts the matching retrier has left decides the STATUS the trial
//! reports, not whether that retrier answered for the error; a failure no handler of the
//! state matched was handled by nothing and carries no `errorDetails` at all.
//!
//! The rows differ along what the rule generalises over: the number of attempts the request
//! says have already been taken, on both sides of the retrier's own `MaxAttempts` and well
//! past it, which `Retry` entry matches the error, the default `MaxAttempts` a retrier that
//! declares none takes, and whether the state declares a `Catch` for the error as well.
//!
//! The harness (`Emulator`) is the one `state_machine_lifecycle` builds; `tests/all/main.rs`
//! is this binary's crate root, so it is reached through `crate::<suite>`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{Emulator, ROLE_ARN};

/// The error the mocked invocation of every row fails with, and its cause.
const MOCKED_FAILURE: &str = "Custom.Transient";
const MOCKED_CAUSE: &str = "mocked transient failure";

/// The `Retry` the error matches at the FIRST position, with two attempts of its own.
const RETRY_FIRST: &str =
    r#""Retry":[{"ErrorEquals":["Custom.Transient"],"IntervalSeconds":3,"MaxAttempts":2}]"#;

/// The same retrier at the SECOND position, behind one that matches another error.
const RETRY_SECOND: &str = r#""Retry":[{"ErrorEquals":["Other.Error"]},{"ErrorEquals":["Custom.Transient"],"IntervalSeconds":2,"MaxAttempts":2}]"#;

/// A retrier that declares no `MaxAttempts`, so the Amazon States Language's own default of
/// three attempts applies.
const RETRY_DEFAULT_ATTEMPTS: &str =
    r#""Retry":[{"ErrorEquals":["Custom.Transient"],"IntervalSeconds":1}]"#;

/// A `Catch` for the same error, declared beside [`RETRY_FIRST`].
const RETRY_AND_CATCH: &str = r#""Retry":[{"ErrorEquals":["Custom.Transient"],"IntervalSeconds":3,"MaxAttempts":2}],"Catch":[{"ErrorEquals":["Custom.Transient"],"Next":"Handle"}]"#;

/// A retrier that matches another error entirely, so nothing of the state answers for the
/// mocked one.
const RETRY_FOR_ANOTHER_ERROR: &str = r#""Retry":[{"ErrorEquals":["Other.Error"]}]"#;

/// One row of the handled-exception table.
struct Row {
    case: &'static str,
    /// The error handling the tested state declares, as the `Retry` and `Catch` members of
    /// one `Task`.
    handlers: &'static str,
    /// `stateConfiguration.retrierRetryCount`: "the number of retry attempts that have
    /// occurred for the state's Retry that applies to the mocked error".
    taken: i64,
    /// The `TestExecutionStatus` the trial reports.
    status: &'static str,
    /// `errorDetails.retryIndex`, `catchIndex` and `retryBackoffIntervalSeconds`, each
    /// `None` where the answer carries none.
    retry_index: Option<i64>,
    catch_index: Option<i64>,
    backoff: Option<i64>,
}

/// `errorDetails` names the handler that answered for the failure, over every number of
/// attempts already taken and every position the matching handler can sit at.
#[tokio::test]
async fn the_retrier_that_handled_the_exception_is_reported_however_many_attempts_remain() {
    let rows = [
        Row {
            case: "the first retrier with every attempt left",
            handlers: RETRY_FIRST,
            taken: 0,
            status: "RETRIABLE",
            retry_index: Some(0),
            catch_index: None,
            backoff: Some(3),
        },
        Row {
            case: "the first retrier one attempt in",
            handlers: RETRY_FIRST,
            taken: 1,
            status: "RETRIABLE",
            retry_index: Some(0),
            catch_index: None,
            // The language's own backoff: the interval doubles with each attempt taken.
            backoff: Some(6),
        },
        Row {
            // The boundary: the attempts the retrier allows are spent, so the state fails —
            // and the retrier that answered for the error is still the one reported.
            case: "the first retrier with its attempts exactly spent",
            handlers: RETRY_FIRST,
            taken: 2,
            status: "FAILED",
            retry_index: Some(0),
            catch_index: None,
            backoff: None,
        },
        Row {
            case: "the first retrier well past its attempts",
            handlers: RETRY_FIRST,
            taken: 7,
            status: "FAILED",
            retry_index: Some(0),
            catch_index: None,
            backoff: None,
        },
        Row {
            case: "the second retrier is the one that matches, with attempts left",
            handlers: RETRY_SECOND,
            taken: 1,
            status: "RETRIABLE",
            retry_index: Some(1),
            catch_index: None,
            backoff: Some(4),
        },
        Row {
            case: "the second retrier is the one that matches, out of attempts",
            handlers: RETRY_SECOND,
            taken: 2,
            status: "FAILED",
            retry_index: Some(1),
            catch_index: None,
            backoff: None,
        },
        Row {
            // "MaxAttempts: the default value is 3": a retrier that declares none still
            // owes an attempt at two taken, and is out of them at three.
            case: "a retrier on the default attempt count, still owing one",
            handlers: RETRY_DEFAULT_ATTEMPTS,
            taken: 2,
            status: "RETRIABLE",
            retry_index: Some(0),
            catch_index: None,
            backoff: Some(4),
        },
        Row {
            case: "a retrier on the default attempt count, out of attempts",
            handlers: RETRY_DEFAULT_ATTEMPTS,
            taken: 3,
            status: "FAILED",
            retry_index: Some(0),
            catch_index: None,
            backoff: None,
        },
        Row {
            case: "a catcher takes the failure over once the retrier is spent",
            handlers: RETRY_AND_CATCH,
            taken: 2,
            status: "CAUGHT_ERROR",
            retry_index: Some(0),
            catch_index: Some(0),
            backoff: None,
        },
        Row {
            case: "no handler of the state matches the error",
            handlers: RETRY_FOR_ANOTHER_ERROR,
            taken: 0,
            status: "FAILED",
            retry_index: None,
            catch_index: None,
            backoff: None,
        },
    ];

    let emulator = Emulator::new();
    for row in rows {
        let definition = format!(
            r#"{{"Type":"Task","Resource":"arn:aws:states:::lambda:invoke",{},"End":true}}"#,
            row.handlers
        );
        let answered = emulator
            .ok(
                "TestState",
                &json!({
                    "definition": definition,
                    "input": "{}",
                    "roleArn": ROLE_ARN,
                    "inspectionLevel": "DEBUG",
                    "mock": {
                        "errorOutput": { "error": MOCKED_FAILURE, "cause": MOCKED_CAUSE },
                    },
                    "stateConfiguration": { "retrierRetryCount": row.taken },
                }),
            )
            .await;
        let case = row.case;

        assert_eq!(
            answered.get("status").and_then(Value::as_str),
            Some(row.status),
            "case {case:?}: expected status {:?}, got {answered:?}",
            row.status
        );
        assert_eq!(
            answered.get("error").and_then(Value::as_str),
            Some(MOCKED_FAILURE),
            "case {case:?}: expected the mocked error, got {answered:?}"
        );
        let details = answered
            .get("inspectionData")
            .and_then(|data| data.get("errorDetails"))
            .filter(|details| !details.is_null())
            .cloned();
        assert_eq!(
            details.is_some(),
            row.retry_index.is_some() || row.catch_index.is_some(),
            "case {case:?}: expected errorDetails only where a handler answered, got \
             {answered:?}"
        );
        let reported = |member: &str| -> Option<i64> {
            details
                .as_ref()
                .and_then(|details| details.get(member))
                .and_then(Value::as_i64)
        };
        assert_eq!(
            reported("retryIndex"),
            row.retry_index,
            "case {case:?}: expected errorDetails.retryIndex {:?}, got {answered:?}",
            row.retry_index
        );
        assert_eq!(
            reported("catchIndex"),
            row.catch_index,
            "case {case:?}: expected errorDetails.catchIndex {:?}, got {answered:?}",
            row.catch_index
        );
        assert_eq!(
            reported("retryBackoffIntervalSeconds"),
            row.backoff,
            "case {case:?}: expected errorDetails.retryBackoffIntervalSeconds {:?}, got \
             {answered:?}",
            row.backoff
        );
    }
}
