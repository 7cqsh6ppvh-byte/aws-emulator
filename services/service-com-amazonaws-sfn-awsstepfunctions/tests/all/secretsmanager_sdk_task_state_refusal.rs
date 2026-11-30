// SPDX-License-Identifier: CC0-1.0

//! What a `Task` state's AWS SDK integration call that AWS Secrets Manager REFUSED FOR THE
//! STATE OF THE SECRET reaches the workflow as — driven over both services' own wire
//! protocols through the production `MultiServiceRouter` with Step Functions, IAM and
//! Secrets Manager mounted on ONE engine, the shape `core/router/src/lib.rs` mounts them
//! in, so the refusal is the owning service's own and the documents the call is judged
//! against are the ones IAM's handlers wrote.
//!
//! RULE: a service-integration `Task` whose call the invoked service answered with an error
//! its OWN model declares fails under the name that family's client gives the pair — the
//! SDK's name for the service, a dot, and the error shape's class name — and the Cause
//! LEADS with that service's own message for the error, followed only by the metadata the
//! client renders; `ErrorEquals` matches a name exactly, so a `Catch` naming that name (or
//! `States.ALL`) takes the state's failure over and the run settles on its branch carrying
//! the `{Error, Cause}` document, while a `Catch` naming another error of the same service
//! does not and the run settles as a failure under the same name. Nothing is left
//! unreported either way.
//!
//! Where each half comes from:
//!
//! * A `Task` state "represents a single unit of work", and for the AWS SDK integration
//!   family (`arn:aws:states:::aws-sdk:<sdk name>:<action>`) that unit is one API call of
//!   the service whose SDK id is that token, so what the state reports is that service's
//!   own answer — the output document for a call it served, the refusal for one it did not.
//! * `InvalidRequestException` is "A parameter value is not valid for the current state of
//!   the resource. Possible causes: The secret is scheduled for deletion."
//!   (`smithy_query(query="shape",shape="InvalidRequestException",model_path="services/
//!   service-com-amazonaws-secretsmanager-secretsmanager/smithy-model/
//!   com-amazonaws-secretsmanager-secretsmanager.json")`), and
//!   `ResourceNotFoundException` is the class for an identifier the service holds nothing
//!   under: two DIFFERENT shapes of one model, which is why the name a `Catch` has to carry
//!   is derived from the shape the answer named rather than fixed per service. Both are
//!   client errors under status 400 on every operation that lists them
//!   (`smithy_query(query="operation",operation="GetSecretValue,PutSecretValue,TagResource")`
//!   on that model).
//! * The two sentences themselves are that service's own constants, imported from its crate
//!   rather than spelled again here, so a suite cannot drift from the service it asserts.
//!   What the sentences must SAY is pinned where it belongs, by that service's own suite
//!   (`services/service-com-amazonaws-secretsmanager-secretsmanager/tests/all/
//!   secret_error_responses.rs`, which holds each one to its literal text); what is asserted
//!   here is that the sentence the owning service words is the text the Cause LEADS with.
//! * `Catcher$ErrorEquals` is "a non-empty array of strings that match error names", and the
//!   state's output when a catcher matches "is the error output" — the `{Error, Cause}`
//!   document the `ResultPath` of that catcher places.
//!
//! Three crates have to agree for the rule to hold — Secrets Manager decides the refusal
//! and words it, IAM holds the documents the call is judged against, Step Functions makes
//! the call and names what came back — so the suite drives all three. The wiring (the three
//! services on one engine, the callers each is addressed over, the role and the secret), the
//! metadata a refusal closes with and the request-id masking are
//! `crate::secretsmanager_sdk_task_integration`'s and `crate::task_execution_role`'s, taken
//! from there rather than copied: `tests/all/main.rs` is one crate root.
//!
//! The rows differ along what the rule generalises over: the operation refused (a read, a
//! value write, a tagging write), the state that refuses it (a secret inside its recovery
//! window, an identifier the service holds nothing under), the error SHAPE the answer named,
//! and what the state's one catcher names (that very error, another error of the same
//! service, every error at all).

use serde_json::{json, Value};

use service_com_amazonaws_secretsmanager_secretsmanager::state::{
    MARKED_FOR_DELETION_MESSAGE, SECRET_NOT_FOUND_MESSAGE,
};

use crate::secretsmanager_sdk_task_integration::{
    result, version_token, Chain, FAILED, GET_SECRET_VALUE, GET_SECRET_VALUE_ACTION,
    PUT_SECRET_VALUE, PUT_SECRET_VALUE_ACTION, REFUSAL_SERVICE, REFUSAL_STATUS, SUCCEEDED,
};
use crate::state_machine_lifecycle::{string, ACCOUNT, REGION};

/// The tagging write this suite also drives through the family, and the action it publishes:
/// a third operation of the same service, so the rule is asserted over more than the one
/// call the symptom was reported on.
const TAG_RESOURCE: &str = "arn:aws:states:::aws-sdk:secretsmanager:tagResource";
/// See [`TAG_RESOURCE`].
const TAG_RESOURCE_ACTION: &str = "secretsmanager:TagResource";

/// The error names a `Catch` carries here: the service as the AWS SDK names it, a dot, and
/// the class of the error shape the answer named — which already ends in `Exception` for
/// both of this model's shapes, so neither gains a second suffix.
const INVALID_REQUEST_ERROR: &str = "SecretsManager.InvalidRequestException";
/// See [`INVALID_REQUEST_ERROR`].
const NOT_FOUND_ERROR: &str = "SecretsManager.ResourceNotFoundException";

/// The name ASL gives the catcher that answers for every error
/// (`smithy_query(query="doc",shape="Catcher")`: "States.ALL ... matches any error name").
const EVERY_ERROR: &str = "States.ALL";

/// The published bounds of a deletion window, and the absence that leaves the service's own
/// default: "The number of days from 7 to 30 that Secrets Manager waits before permanently
/// deleting the secret ... If you don't specify a value, then by default Secrets Manager
/// uses a 30 day recovery window" (`DeleteSecretRequest$RecoveryWindowInDays`, that
/// service's Smithy model).
const MINIMUM_WINDOW: i64 = 7;
/// See [`MINIMUM_WINDOW`].
const MAXIMUM_WINDOW: i64 = 30;

/// A policy allowing `actions` over every ARN in `resources`.
fn grant_over(actions: &[&str], resources: &[&str]) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resources }],
    })
}

/// An ARN of this service's own form that no secret is held under: a secret's ARN carries
/// six characters the owning service minted into it, so one written here resolves to
/// nothing.
fn absent_secret_arn(name: &str) -> String {
    format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:{name}-AbCdEf")
}

/// A definition whose one `Task` state calls `resource` with `parameters`, reading the
/// secret it acts on out of the execution's own input, and whose one catcher names
/// `catches`: the caught branch places the error output at `$.caught`, the served one places
/// the call's own result at `$.called`, so which branch ran is read off the output document.
fn definition(resource: &str, parameters: &Value, catches: &[&str]) -> String {
    json!({
        "StartAt": "Call",
        "States": {
            "Call": {
                "Type": "Task",
                "Resource": resource,
                "Parameters": parameters,
                "ResultPath": "$.called",
                "Catch": [{
                    "ErrorEquals": catches,
                    "ResultPath": "$.caught",
                    "Next": "Unavailable",
                }],
                "Next": "Done",
            },
            "Done": { "Type": "Succeed" },
            "Unavailable": { "Type": "Succeed" },
        }
    })
    .to_string()
}

/// An EXPRESS state machine carrying `definition` under `role_arn`, whose runs are answered
/// by the call that starts them ("StartSyncExecution is not available for STANDARD
/// workflows").
async fn express(chain: &Chain, name: &str, definition: &str, role_arn: &str) -> String {
    let created = chain
        .sfn(
            "CreateStateMachine",
            &json!({
                "name": name,
                "definition": definition,
                "roleArn": role_arn,
                "type": "EXPRESS",
            }),
        )
        .await;
    string(&created, "stateMachineArn")
}

/// One synchronous run of `machine_arn` over the input document `input`, and what it ended
/// as.
async fn ran(chain: &Chain, machine_arn: &str, name: &str, input: &Value) -> Value {
    chain
        .sfn(
            "StartSyncExecution",
            &json!({
                "stateMachineArn": machine_arn,
                "name": name,
                "input": input.to_string(),
            }),
        )
        .await
}

/// The Cause a refused call carries, held to what the rule requires of it: the invoked
/// service's own sentence for the error class LEADS it, and what follows is the metadata the
/// AWS SDK's own client closes an exception with — one parenthesised group opening with the
/// service as that SDK names it and the status the answer carried, then the group naming how
/// many attempts the call took.
///
/// The fields in between are the refused request's own id, which is a correlation value the
/// answering service mints per call: no particular id is part of the text, so the fixed
/// fields around it are what is held.
fn assert_cause(case: &str, message: &str, cause: &str) {
    assert!(
        cause.starts_with(message),
        "case {case:?}: expected the Cause to lead with {message:?}, got {cause:?}"
    );
    let metadata = &cause[message.len()..];
    let opens = format!(" (Service: {REFUSAL_SERVICE}, Status Code: {REFUSAL_STATUS}");
    assert!(
        metadata.starts_with(opens.as_str()),
        "case {case:?}: expected the metadata to open {opens:?}, got {metadata:?}"
    );
    let closes = ") (SDK Attempt Count: 1)";
    assert!(
        metadata.ends_with(closes),
        "case {case:?}: expected the metadata to close {closes:?}, got {metadata:?}"
    );
}

/// Which state of the secret the row's call is refused for.
#[derive(Debug, Clone, Copy)]
enum Refusing {
    /// A secret inside its recovery window: it still exists, so the call is refused for its
    /// state.
    MarkedForDeletion,
    /// An identifier the service holds nothing under.
    Absent,
}

/// One row: the operation, the request the state builds for it, the state that refuses it,
/// what the state's one catcher names, and what the run must then report.
struct Row {
    case: &'static str,
    machine: &'static str,
    resource: &'static str,
    parameters: Value,
    refusing: Refusing,
    catches: &'static [&'static str],
    /// Whether that catcher names the failure, so the run takes its branch instead of
    /// failing.
    caught: bool,
    /// The name the task's failure is reported under, caught or not.
    error: &'static str,
    /// The invoked service's own sentence, which leads the Cause.
    message: &'static str,
}

/// A call Secrets Manager refused for the STATE of the secret reaches the workflow under
/// that service's own error class, and a `Catch` keyed on that name fires.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_state_refusal_is_named_for_its_own_error_shape_and_is_catchable() {
    let chain = Chain::new();
    // A secret of its own that is then marked for deletion, and an identifier nothing is
    // held under: two states, neither of which any row below changes, because every row's
    // call is refused.
    let inside_window = chain
        .secret("workflow/state-refused", "the-withdrawn-credential")
        .await;
    chain
        .secrets(
            "DeleteSecret",
            &json!({ "SecretId": &inside_window, "RecoveryWindowInDays": MINIMUM_WINDOW }),
        )
        .await;
    let absent = absent_secret_arn("workflow/state-absent");
    // Every call below is one the role MAY make: the refusal under test is the invoked
    // service's own answer about the secret, so nothing may be stopped by authorization.
    let role_arn = chain
        .role(
            "SecretStateRefusalRole",
            &grant_over(
                &[
                    GET_SECRET_VALUE_ACTION,
                    PUT_SECRET_VALUE_ACTION,
                    TAG_RESOURCE_ACTION,
                ],
                &[inside_window.as_str(), absent.as_str()],
            ),
        )
        .await;

    let rows = vec![
        Row {
            case: "the value read of a secret inside its recovery window",
            machine: "state-refused-get",
            resource: GET_SECRET_VALUE,
            parameters: json!({ "SecretId.$": "$.secret" }),
            refusing: Refusing::MarkedForDeletion,
            catches: &[INVALID_REQUEST_ERROR],
            caught: true,
            error: INVALID_REQUEST_ERROR,
            message: MARKED_FOR_DELETION_MESSAGE,
        },
        Row {
            case: "a value WRITE on a secret inside its recovery window",
            machine: "state-refused-put",
            resource: PUT_SECRET_VALUE,
            parameters: json!({
                "SecretId.$": "$.secret",
                "SecretString": "never-written",
                "ClientRequestToken": version_token("state-refused-put"),
            }),
            refusing: Refusing::MarkedForDeletion,
            catches: &[INVALID_REQUEST_ERROR],
            caught: true,
            error: INVALID_REQUEST_ERROR,
            message: MARKED_FOR_DELETION_MESSAGE,
        },
        Row {
            case: "a TAGGING write on a secret inside its recovery window",
            machine: "state-refused-tag",
            resource: TAG_RESOURCE,
            parameters: json!({
                "SecretId.$": "$.secret",
                "Tags": [{ "Key": "owner", "Value": "workflow" }],
            }),
            refusing: Refusing::MarkedForDeletion,
            catches: &[INVALID_REQUEST_ERROR],
            caught: true,
            error: INVALID_REQUEST_ERROR,
            message: MARKED_FOR_DELETION_MESSAGE,
        },
        Row {
            case: "the value read of an identifier the service holds nothing under",
            machine: "state-absent-get",
            resource: GET_SECRET_VALUE,
            parameters: json!({ "SecretId.$": "$.secret" }),
            refusing: Refusing::Absent,
            catches: &[NOT_FOUND_ERROR],
            caught: true,
            error: NOT_FOUND_ERROR,
            message: SECRET_NOT_FOUND_MESSAGE,
        },
        Row {
            case: "the same miss under a catcher answering for every error",
            machine: "state-absent-every",
            resource: GET_SECRET_VALUE,
            parameters: json!({ "SecretId.$": "$.secret" }),
            refusing: Refusing::Absent,
            catches: &[EVERY_ERROR],
            caught: true,
            error: NOT_FOUND_ERROR,
            message: SECRET_NOT_FOUND_MESSAGE,
        },
        Row {
            // `ErrorEquals` matches a name exactly, so a catcher naming the OTHER error of
            // the same service does not take this failure over.
            case: "the same miss under a catcher naming another error of that service",
            machine: "state-absent-other",
            resource: GET_SECRET_VALUE,
            parameters: json!({ "SecretId.$": "$.secret" }),
            refusing: Refusing::Absent,
            catches: &[INVALID_REQUEST_ERROR],
            caught: false,
            error: NOT_FOUND_ERROR,
            message: SECRET_NOT_FOUND_MESSAGE,
        },
    ];

    for row in rows {
        let Row {
            case,
            machine,
            resource,
            parameters,
            refusing,
            catches,
            caught,
            error,
            message,
        } = row;
        let addressed = match refusing {
            Refusing::MarkedForDeletion => inside_window.clone(),
            Refusing::Absent => absent.clone(),
        };
        let machine_arn = express(
            &chain,
            machine,
            &definition(resource, &parameters, catches),
            &role_arn,
        )
        .await;
        let answer = ran(
            &chain,
            &machine_arn,
            "only",
            &json!({ "secret": &addressed }),
        )
        .await;
        // The error shape the answer named decides the name, and the sentence that shape
        // carries leads the Cause whichever branch the run then took.
        if !caught {
            // No catcher names this failure, so it is the run's: a `Task` that failed is
            // still a settled run, reported in the status, error and cause members.
            assert_eq!(
                (
                    answer.get("status").and_then(Value::as_str),
                    answer.get("error").and_then(Value::as_str),
                ),
                (Some(FAILED), Some(error)),
                "case {case:?}: expected {FAILED}/{error}, got {answer}"
            );
            assert_cause(
                case,
                message,
                answer.get("cause").and_then(Value::as_str).unwrap_or_default(),
            );
            continue;
        }
        let output = result(&answer, case);
        let document = output.get("caught").unwrap_or_else(|| {
            panic!("case {case:?}: expected the catcher's error output at $.caught, got {output}")
        });
        assert_eq!(
            document.get("Error").and_then(Value::as_str),
            Some(error),
            "case {case:?}: expected the catcher to be handed {error:?}, got {document}"
        );
        assert_cause(
            case,
            message,
            document.get("Cause").and_then(Value::as_str).unwrap_or_default(),
        );
        // The caught branch ran instead of the served one, so the call's own result is
        // nowhere in the output.
        assert!(
            output.get("called").is_none(),
            "case {case:?}: a refused call places no result, got {output}"
        );
        // The execution's own input is still what the catcher's branch carries forward.
        assert_eq!(
            output.get("secret").and_then(Value::as_str),
            Some(addressed.as_str()),
            "case {case:?}: expected the caught branch to carry the run's own input, got {output}"
        );
    }

    // Nothing any of those rows asked for happened: the secret is still inside its recovery
    // window, which is what the only read that may see one says.
    let described = chain
        .secrets("DescribeSecret", &json!({ "SecretId": &inside_window }))
        .await;
    assert!(
        described.get("DeletedDate").is_some(),
        "expected the secret to still be marked for deletion, got {described}"
    );
}

/// THE recorded lifecycle, over each deletion window a client may ask for: the identical
/// EXPRESS run READS the secret while it is live, takes its `Catch` branch under
/// `SecretsManager.InvalidRequestException` once the secret is marked for deletion, and
/// reads the value again once it is restored — the only thing that changed between the three
/// runs being the state of the secret.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deletion_window_read_is_caught_and_served_again_after_a_restore() {
    let chain = Chain::new();
    // (the case, the window the delete asks for — the published minimum, the published
    // maximum, and none at all, which leaves the service's own default)
    let windows: [(&str, Option<i64>); 3] = [
        ("the published minimum window", Some(MINIMUM_WINDOW)),
        ("the published maximum window", Some(MAXIMUM_WINDOW)),
        ("no window at all, so the service's default", None),
    ];

    for (index, (window_case, window)) in windows.into_iter().enumerate() {
        let value = format!("kept-value-{index}");
        let secret_arn = chain
            .secret(&format!("workflow/lifecycle-{index}"), &value)
            .await;
        let role_arn = chain
            .role(
                &format!("SecretLifecycleRole{index}"),
                &grant_over(&[GET_SECRET_VALUE_ACTION], &[secret_arn.as_str()]),
            )
            .await;
        // The recorded definition: the read's own output is narrowed by a `ResultSelector`
        // and placed at `$.read`, and the catcher keyed on the service-qualified name places
        // its error output at `$.caught`.
        let definition = json!({
            "StartAt": "Read",
            "States": {
                "Read": {
                    "Type": "Task",
                    "Resource": GET_SECRET_VALUE,
                    "Parameters": { "SecretId.$": "$.secret" },
                    "ResultSelector": { "value.$": "$.SecretString" },
                    "ResultPath": "$.read",
                    "Catch": [{
                        "ErrorEquals": [INVALID_REQUEST_ERROR],
                        "ResultPath": "$.caught",
                        "Next": "Unavailable",
                    }],
                    "Next": "Done",
                },
                "Done": { "Type": "Succeed" },
                "Unavailable": { "Type": "Succeed" },
            }
        })
        .to_string();
        let machine_arn = express(
            &chain,
            &format!("secret-lifecycle-{index}"),
            &definition,
            &role_arn,
        )
        .await;
        let input = json!({ "secret": &secret_arn });

        // Leg 1: the secret is live, so the task's call is SERVED and the run takes the
        // success branch.
        let case = format!("{window_case}: the live secret");
        let answer = ran(&chain, &machine_arn, "live", &input).await;
        let output = result(&answer, &case);
        assert_eq!(
            output.get("read").and_then(|read| read.get("value")),
            Some(&json!(value)),
            "case {case:?}: expected the stored value at $.read.value, got {output}"
        );
        assert!(
            output.get("caught").is_none(),
            "case {case:?}: a served read fires no catcher, got {output}"
        );

        // Leg 2: the secret is marked for deletion. It still EXISTS, so the read is refused
        // for its state rather than reported as missing.
        let mut delete = json!({ "SecretId": &secret_arn });
        if let Some(days) = window {
            delete["RecoveryWindowInDays"] = json!(days);
        }
        chain.secrets("DeleteSecret", &delete).await;
        let case = format!("{window_case}: the secret marked for deletion");
        let answer = ran(&chain, &machine_arn, "deleted", &input).await;
        // A failing Task is NOT an API error: the run still settles, and reports its own
        // branch's outcome.
        let output = result(&answer, &case);
        let document = output.get("caught").unwrap_or_else(|| {
            panic!("case {case:?}: expected the catcher's error output at $.caught, got {output}")
        });
        assert_eq!(
            document.get("Error").and_then(Value::as_str),
            Some(INVALID_REQUEST_ERROR),
            "case {case:?}: expected {INVALID_REQUEST_ERROR:?}, got {document}"
        );
        let cause = document.get("Cause").and_then(Value::as_str).unwrap_or_default();
        assert_cause(&case, MARKED_FOR_DELETION_MESSAGE, cause);
        assert!(
            output.get("read").is_none(),
            "case {case:?}: a refused read places no value, got {output}"
        );

        // Leg 3: the deletion is cancelled, and the identical run reads the value again.
        chain
            .secrets("RestoreSecret", &json!({ "SecretId": &secret_arn }))
            .await;
        let case = format!("{window_case}: the restored secret");
        let answer = ran(&chain, &machine_arn, "restored", &input).await;
        let output = result(&answer, &case);
        assert_eq!(
            output.get("read").and_then(|read| read.get("value")),
            Some(&json!(value)),
            "case {case:?}: expected the restored secret to be read again, got {output}"
        );
        assert!(
            output.get("caught").is_none(),
            "case {case:?}: a served read fires no catcher, got {output}"
        );
        assert_eq!(
            answer.get("status").and_then(Value::as_str),
            Some(SUCCEEDED),
            "case {case:?}: expected {SUCCEEDED}, got {answer}"
        );
    }
}
