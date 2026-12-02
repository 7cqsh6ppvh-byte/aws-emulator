// SPDX-License-Identifier: CC0-1.0

//! The CONFUSED-DEPUTY clauses of a state machine's execution-role trust, over a `Task`
//! whose work is a LAMBDA FUNCTION and whose state declares a `Retry` that names the
//! failure such a refusal reports, driven over all three services' own wire protocols
//! through the production `MultiServiceRouter` with Step Functions, IAM and Lambda
//! mounted on ONE engine — the shape `core/router/src/lib.rs` mounts them in.
//!
//! RULE: a trust statement's `Condition` is part of its grant, so a role whose trust is
//! narrowed to another account's state machines grants this account's machines nothing:
//! the assume fails, every `Task` of the execution fails with `States.TaskFailed` and the
//! service's fixed sentence for a role it cannot act as, and the work the task named
//! never happens — identically for a STANDARD workflow's `DescribeExecution` and for the
//! answer an EXPRESS `StartSyncExecution` carries. That refusal is a condition of the RUN
//! — one decision, taken once for the whole walk — so a `Retry` naming the failure does
//! NOT re-attempt the state: no attempt of it could be judged differently, and the run
//! reports the refusal at the first state that needed the identity. The same clauses
//! pointed at THIS account are satisfied by the same assume, so the twin execution runs
//! and really invokes the function.
//!
//! The rows differ along what the rule generalises over: whether the account the clause
//! names is this one, and how the execution is run (asynchronously, read back through
//! `DescribeExecution`, and synchronously, read off the start's own answer).
//!
//! The harness (`Chain`) is `tests/all/lambda_task_control_flow.rs`'s;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::lambda_task_control_flow`. The same clauses over a `Task` that starts a CHILD
//! EXECUTION are `tests/all/execution_role_source_arn_trust.rs`'s rule.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::integration::TASK_FAILED_ERROR;
use service_com_amazonaws_sfn_awsstepfunctions::state::EVENT_LAMBDA_FUNCTION_FAILED;

use crate::execution_data_encryption::xml_element;
use crate::lambda_task_control_flow::Chain;
use crate::state_machine_lifecycle::{string, ACCOUNT, REGION};

/// This service's own global service principal, the identity a service role's trust
/// policy is written for and the one the refusal blames.
const SERVICE_PRINCIPAL: &str = "states.amazonaws.com";

/// An account that is not the one these resources belong to, for a clause the assume
/// cannot satisfy.
const ANOTHER_ACCOUNT: &str = "111122223333";

/// The handler the function carries: it answers the event, so a row that gets past the
/// assume reports what the run returned.
const HANDLER_SOURCE: &str = r#"
def handler(event, context):
    return {"ran": True}
"#;

/// What the function answers, which the positive control's execution must report.
fn ran() -> Value {
    json!({ "ran": true })
}

/// AWS's sentence for an execution role this service may not assume: every word of it
/// fixed, with only the `roleArn` the state machine was configured with substituted into
/// the parenthesised suffix.
fn unassumable_cause(role_arn: &str) -> String {
    format!(
        "The principal {SERVICE_PRINCIPAL} is not authorized to assume the provided role. \
         (role: {role_arn})"
    )
}

/// A trust policy granting this service's principal the assume, narrowed to the state
/// machines of `account`.
fn trust(account: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": SERVICE_PRINCIPAL },
            "Action": "sts:AssumeRole",
            "Condition": {
                "StringEquals": { "aws:SourceAccount": ACCOUNT },
                "ArnLike": {
                    "aws:SourceArn": format!("arn:aws:states:{REGION}:{account}:stateMachine:*"),
                },
            },
        }],
    })
}

/// The state machine every row runs: one `Task` invoking the function, with a `Retry`
/// that names the failure a refused assume reports.
fn definition(function_arn: &str) -> Value {
    json!({
        "StartAt": "Run",
        "States": {
            "Run": {
                "Type": "Task",
                "Resource": function_arn,
                "Retry": [{
                    "ErrorEquals": [TASK_FAILED_ERROR],
                    "IntervalSeconds": 2,
                    "MaxAttempts": 4,
                    "BackoffRate": 2.0,
                }],
                "End": true,
            },
        },
    })
}

/// A role of this account carrying `trust` as its trust policy and a grant of the
/// invocation as its inline policy, by the ARN IAM minted for it: a row that gets past
/// the assume must not then be refused on what the role may do.
async fn role_trusting(chain: &Chain, case: &str, name: &str, trust: &Value) -> String {
    let created = chain
        .iam(
            case,
            "CreateRole",
            &[
                ("RoleName", name.to_string()),
                ("AssumeRolePolicyDocument", trust.to_string()),
            ],
        )
        .await;
    chain
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", name.to_string()),
                ("PolicyName", "TaskWork".to_string()),
                (
                    "PolicyDocument",
                    json!({
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Action": "lambda:InvokeFunction",
                            "Resource": "*",
                        }],
                    })
                    .to_string(),
                ),
            ],
        )
        .await;
    // The ARN is IAM's, read out of the answer its own handler wrote rather than built
    // here: the role is that service's resource.
    xml_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole answers the role Arn, got {created}"))
}

/// One row: whose state machines the trust clause names, and whether the assume it
/// governs covers an execution of a state machine of THIS account.
struct Row {
    case: &'static str,
    account: &'static str,
    assumable: bool,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_foreign_source_arn_trust_fails_every_retried_lambda_task_of_the_execution() {
    let chain = Chain::with_iam();
    let function = chain
        .given_function_of("source-arn-retried", HANDLER_SOURCE, None)
        .await;
    // The invocation builds an execution environment the first time, which the rows are
    // not measured by: it is paid here, before any of them runs.
    chain.invoked("warm", "source-arn-retried", &json!({})).await;
    let definition = definition(&function);

    let rows = [
        Row {
            case: "another account's state machines under ArnLike aws:SourceArn",
            account: ANOTHER_ACCOUNT,
            assumable: false,
        },
        Row {
            case: "this account's state machines under ArnLike aws:SourceArn",
            account: ACCOUNT,
            assumable: true,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let Row {
            case,
            account,
            assumable,
        } = row;
        let role_arn = role_trusting(
            &chain,
            case,
            &format!("source-arn-retried-role-{index}"),
            &trust(account),
        )
        .await;

        // The STANDARD workflow, read back through `DescribeExecution` once it has left
        // `RUNNING`...
        let standard = chain
            .sfn(
                case,
                "CreateStateMachine",
                &json!({
                    "name": format!("source-arn-retried-standard-{index}"),
                    "definition": definition.to_string(),
                    "roleArn": role_arn,
                }),
            )
            .await;
        let started = chain
            .sfn(
                case,
                "StartExecution",
                &json!({
                    "stateMachineArn": string(&standard, "stateMachineArn"),
                    "name": "only",
                    "input": "{}",
                }),
            )
            .await;
        let execution_arn = string(&started, "executionArn");
        let described = chain.settled(case, &execution_arn).await;
        // ...and the EXPRESS workflow, whose synchronous start answers the same outcome in
        // the call itself.
        let created = chain
            .sfn(
                case,
                "CreateStateMachine",
                &json!({
                    "name": format!("source-arn-retried-express-{index}"),
                    "definition": definition.to_string(),
                    "roleArn": role_arn,
                    "type": "EXPRESS",
                }),
            )
            .await;
        let answered = chain
            .sfn(
                case,
                "StartSyncExecution",
                &json!({
                    "stateMachineArn": string(&created, "stateMachineArn"),
                    "name": "only",
                    "input": "{}",
                }),
            )
            .await;

        for (surface, reported) in [
            ("DescribeExecution", &described),
            ("StartSyncExecution", &answered),
        ] {
            let outcome = (
                reported.get("status").and_then(Value::as_str),
                reported.get("error").and_then(Value::as_str),
                reported.get("cause").and_then(Value::as_str),
            );
            if assumable {
                assert_eq!(
                    (outcome.0, outcome.1),
                    (Some("SUCCEEDED"), None),
                    "case {case:?} on {surface}: expected the execution to run, got {reported}"
                );
                let output: Value = serde_json::from_str(&string(reported, "output"))
                    .expect("the output is a JSON document");
                assert_eq!(
                    output,
                    ran(),
                    "case {case:?} on {surface}: expected the function's own answer, got {output}"
                );
            } else {
                let expected = unassumable_cause(&role_arn);
                assert_eq!(
                    outcome,
                    (
                        Some("FAILED"),
                        Some(TASK_FAILED_ERROR),
                        Some(expected.as_str())
                    ),
                    "case {case:?} on {surface}: expected FAILED/{TASK_FAILED_ERROR} with \
                     {expected:?}, got {reported}"
                );
            }
        }

        // What the STANDARD run's own history says about the attempts: a refusal of the
        // RUN's identity is not re-attempted, so the state it stopped reports ONE failure
        // however many attempts its `Retry` declares, while a row that gets past the
        // assume reports none.
        let history = chain
            .sfn(
                case,
                "GetExecutionHistory",
                &json!({ "executionArn": execution_arn }),
            )
            .await;
        let failures = history
            .get("events")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected events in {history}"))
            .iter()
            .filter(|event| {
                event.get("type").and_then(Value::as_str) == Some(EVENT_LAMBDA_FUNCTION_FAILED)
            })
            .count();
        let expected = usize::from(!assumable);
        assert_eq!(
            failures, expected,
            "case {case:?}: expected {expected} {EVENT_LAMBDA_FUNCTION_FAILED} event(s), got \
             {history}"
        );
    }
}
