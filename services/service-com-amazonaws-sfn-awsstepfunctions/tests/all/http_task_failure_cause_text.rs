// SPDX-License-Identifier: CC0-1.0

//! The CAUSE an HTTP Task (`arn:aws:states:::http:invoke`) carries for a failure Step
//! Functions raises ITSELF, before the request goes anywhere.
//!
//! The rule under test: a cause the service words for one of its own failure classes is
//! FIXED text — the same sentence for every role, session, account, connection, body and
//! set of connection parameters — so nothing of the refused request is interpolated into
//! it and a consumer keyed on the sentence (a `Catch` branch, a log reader, a runbook)
//! matches every occurrence of the class. The two classes reached here, each named beside
//! the `error` it travels with:
//!
//! 1. `Events.ConnectionResource.AccessDenied` — the execution role may not retrieve the
//!    credentials of the connection the task authenticates through
//!    (`events:RetrieveConnectionCredentials` on it), so no request is made at all;
//! 2. `States.Runtime` — the connection sends BODY PARAMETERS with every invocation
//!    through it and the task's `RequestBody` is not an object, so the request cannot be
//!    assembled and none is made.
//!
//! Each is driven through `TestState`, which runs the state as the role the request names,
//! over rows differing along what the rule generalises over: WHICH document withholds the
//! retrieval and how (nothing stated, another service's actions, an explicit deny, a grant
//! narrowed to another connection), which member names the connection, which connection it
//! is, and what the non-object body is (a string, a number, a list, a boolean, and one
//! resolved from the state's own input). Each row of the first class is run as a role of
//! its own, so the per-run values an interpolated sentence would carry — the role name, the
//! session, the connection's ARN — differ from row to row while the cause does not.
//!
//! The controls are the same classes NOT reached: a role allowed the retrieval, an object
//! body, and a string body through a connection carrying no body parameters at all each
//! make the request, which a deployed API Gateway stage answers over the in-process
//! transport. So neither sentence is something this service says about every HTTP Task.
//!
//! The harness — Step Functions, EventBridge, IAM and API Gateway over ONE engine, the
//! roles, the connections and the endpoint — is the sibling suite's own
//! (`crate::http_task_connection_reference`), which holds the rest of the connection
//! rules; `tests/all/main.rs` picks this file up.

use serde_json::{json, Value};

use crate::http_task_connection_reference::{
    Chain, BODY_MERGE_REFUSED_CAUSE, CONNECTION_ACCESS_DENIED_CAUSE, HTTP_INVOKE,
};

/// The error name a failure of the connection RESOURCE travels under, and the one the
/// interpreter raises its own failures under: the two `error` values the classes under
/// test carry.
const ACCESS_DENIED_ERROR: &str = "Events.ConnectionResource.AccessDenied";
/// See [`ACCESS_DENIED_ERROR`].
const RUNTIME_ERROR: &str = "States.Runtime";

/// The IAM action the retrieval of a connection's credentials is taken under.
const RETRIEVAL_ACTION: &str = "events:RetrieveConnectionCredentials";

/// The `TestExecutionStatus` a tested state that failed reports, and the one a state whose
/// request was made and answered reports.
const FAILED: &str = "FAILED";
/// See [`FAILED`].
const SUCCEEDED: &str = "SUCCEEDED";

/// An identity-based document allowing `action` on `resource`.
fn allowing(action: &str, resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": action, "Resource": resource }],
    })
}

/// The one state under test: an HTTP Task carrying `parameters`.
fn one_http_task(parameters: Value) -> String {
    json!({
        "Type": "Task",
        "Resource": HTTP_INVOKE,
        "Parameters": parameters,
        "End": true,
    })
    .to_string()
}

/// `TestState` over the state `definition`, run as `role_arn` on `input`; the answer.
async fn tested(
    chain: &Chain,
    case: &str,
    definition: &str,
    role_arn: &str,
    input: &str,
) -> Value {
    chain
        .sfn(
            case,
            "TestState",
            &json!({ "definition": definition, "roleArn": role_arn, "input": input }),
        )
        .await
}

/// The `(status, error, cause)` an answer reports, which is what every row below asserts
/// over; a member the answer does not carry reads as the empty string.
fn reported(answered: &Value) -> (String, String, String) {
    let text = |member: &str| {
        answered
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    (text("status"), text("error"), text("cause"))
}

/// A role the account's documents do not allow the retrieval on fails the task with the
/// service's own FIXED cause, whatever withheld it and whatever the task named.
///
/// The rows differ along the document that withholds it, the member naming the connection
/// and which connection that is; each row is run as a role of its own, so the identity an
/// interpolated sentence would blame differs from row to row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_withheld_credential_retrieval_carries_the_services_own_fixed_cause() {
    let chain = Chain::new();
    let endpoint = chain.given_api_stage("cause-target").await;
    // Two connections, so no row's cause can be the one connection's ARN read back: one
    // sending body parameters with every invocation through it, and one sending none.
    let carrying = chain.given_connection("carrying").await;
    let plain = chain.given_connection_with("plain", None).await;

    let rows: Vec<(&str, Value, &str, &str)> = vec![
        (
            "documents that say nothing about the retrieval",
            allowing("events:PutEvents", "*"),
            "Authentication",
            carrying.as_str(),
        ),
        (
            "a role allowed every action of another service",
            allowing("sqs:*", "*"),
            "InvocationConfig",
            carrying.as_str(),
        ),
        (
            "the retrieval allowed and explicitly denied",
            json!({
                "Version": "2012-10-17",
                "Statement": [
                    { "Effect": "Allow", "Action": RETRIEVAL_ACTION, "Resource": "*" },
                    { "Effect": "Deny", "Action": RETRIEVAL_ACTION, "Resource": &carrying },
                ],
            }),
            "Authentication",
            carrying.as_str(),
        ),
        (
            "the retrieval allowed on another connection only",
            allowing(RETRIEVAL_ACTION, &carrying),
            "InvocationConfig",
            plain.as_str(),
        ),
    ];

    for (at, (case, policy, member, connection)) in rows.iter().enumerate() {
        let role = chain
            .given_role(&format!("WithheldRetrieval{at}"), policy)
            .await;
        let mut parameters = json!({ "ApiEndpoint": &endpoint, "Method": "GET" });
        parameters[*member] = json!({ "ConnectionArn": connection });
        let answered = tested(
            &chain,
            case,
            &one_http_task(parameters),
            &role,
            r#"{"ref":"a"}"#,
        )
        .await;
        let (status, error, cause) = reported(&answered);
        assert_eq!(
            (status.as_str(), error.as_str(), cause.as_str()),
            (FAILED, ACCESS_DENIED_ERROR, CONNECTION_ACCESS_DENIED_CAUSE),
            "case {case:?}: expected the connection-resource access denial under the \
             service's own fixed cause, got {answered}"
        );
        // Nothing of the refused request is in that sentence: not the role it would have
        // been made as, not the connection it was about, and not the IAM action the
        // retrieval is taken under.
        for leaked in [role.as_str(), *connection, RETRIEVAL_ACTION] {
            assert!(
                !cause.contains(leaked),
                "case {case:?}: the cause interpolates nothing of the request, but \
                 {cause:?} carries {leaked:?}"
            );
        }
    }
}

/// The control for the class above: the SAME task under a role the documents DO allow the
/// retrieval on reaches the endpoint, so that sentence is the refusal's own rather than
/// something every HTTP Task reports.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_allowed_retrieval_makes_the_request_instead() {
    let chain = Chain::new();
    let endpoint = chain.given_api_stage("allowed-target").await;
    let connection = chain.given_connection("carrying").await;
    let rows: Vec<(&str, Value)> = vec![
        (
            "the retrieval allowed on every resource",
            allowing(RETRIEVAL_ACTION, "*"),
        ),
        (
            "the retrieval allowed on that very connection",
            allowing(RETRIEVAL_ACTION, &connection),
        ),
    ];
    for (at, (case, policy)) in rows.iter().enumerate() {
        let role = chain
            .given_role(&format!("AllowedRetrieval{at}"), policy)
            .await;
        let answered = tested(
            &chain,
            case,
            &one_http_task(json!({
                "ApiEndpoint": &endpoint,
                "Method": "GET",
                "Authentication": { "ConnectionArn": &connection },
            })),
            &role,
            r#"{"ref":"b"}"#,
        )
        .await;
        let (status, error, cause) = reported(&answered);
        assert_eq!(
            status, SUCCEEDED,
            "case {case:?}: an allowed retrieval must have its request made, got {answered}"
        );
        assert!(
            error.is_empty() && cause.is_empty(),
            "case {case:?}: a request that was made carries no failure, got {answered}"
        );
    }
}

/// A `RequestBody` the connection's body parameters cannot be merged into fails the task
/// with the service's own FIXED cause, whatever the body is.
///
/// The rows differ along the form the non-object body takes — a string, a number, a list,
/// a boolean, and one the state's own input resolves to — along the member that names the
/// connection, and along how many body parameters the connection sends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_body_the_connections_parameters_cannot_join_carries_the_fixed_cause() {
    let chain = Chain::new();
    let endpoint = chain.given_api_stage("merge-target").await;
    let carrying = chain.given_connection("carrying").await;
    // A connection sending exactly ONE body parameter, so the sentence cannot be about how
    // many of them there were.
    let single = chain
        .given_connection_with(
            "single",
            Some(json!([{
                "Key": "origin",
                "Value": "the-connection",
                "IsValueSecret": false,
            }])),
        )
        .await;
    let role = chain
        .given_role("MergeRole", &allowing(RETRIEVAL_ACTION, "*"))
        .await;

    // Each row: the members that write the task's body, the member naming the connection,
    // the connection, and the input the state is tested on.
    let rows: Vec<(&str, Value, &str, &str, &str)> = vec![
        (
            "a string body",
            json!({ "RequestBody": "ref=a" }),
            "Authentication",
            carrying.as_str(),
            "{}",
        ),
        (
            "a numeric body",
            json!({ "RequestBody": 7 }),
            "InvocationConfig",
            carrying.as_str(),
            "{}",
        ),
        (
            "a list body",
            json!({ "RequestBody": ["a", "b"] }),
            "Authentication",
            carrying.as_str(),
            "{}",
        ),
        (
            "a boolean body",
            json!({ "RequestBody": true }),
            "InvocationConfig",
            carrying.as_str(),
            "{}",
        ),
        (
            "a string body the state's own input resolves to",
            json!({ "RequestBody.$": "$.body" }),
            "Authentication",
            carrying.as_str(),
            r#"{"body":"ref=b"}"#,
        ),
        (
            "a string body beside a single body parameter",
            json!({ "RequestBody": "ref=c" }),
            "Authentication",
            single.as_str(),
            "{}",
        ),
    ];

    for (case, body, member, connection, input) in &rows {
        let mut parameters = json!({ "ApiEndpoint": &endpoint, "Method": "POST" });
        parameters[*member] = json!({ "ConnectionArn": connection });
        let written = body
            .as_object()
            .expect("every row writes its body as members of the parameters");
        for (name, value) in written {
            parameters[name.as_str()] = value.clone();
        }
        let answered = tested(&chain, case, &one_http_task(parameters), &role, input).await;
        let (status, error, cause) = reported(&answered);
        assert_eq!(
            (status.as_str(), error.as_str(), cause.as_str()),
            (FAILED, RUNTIME_ERROR, BODY_MERGE_REFUSED_CAUSE),
            "case {case:?}: expected the interpreter's error under the service's own fixed \
             cause for a body the connection's parameters cannot join, got {answered}"
        );
        // The sentence says nothing of the member that carried the body, nor of the
        // connection whose parameters could not join it.
        for leaked in [*connection, "RequestBody"] {
            assert!(
                !cause.contains(leaked),
                "case {case:?}: the cause interpolates nothing of the request, but \
                 {cause:?} carries {leaked:?}"
            );
        }
    }
}

/// The control for that class: a body the parameters CAN be members of, and a non-object
/// body through a connection that sends no body parameters at all, each make the request.
///
/// The last row is what bounds the rule: the merge is refused because the connection has
/// parameters to merge, not because the body is not an object.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_body_that_can_carry_them_and_a_connection_without_them_both_send() {
    let chain = Chain::new();
    let endpoint = chain.given_api_stage("merged-target").await;
    let carrying = chain.given_connection("carrying").await;
    let plain = chain.given_connection_with("plain", None).await;
    let role = chain
        .given_role("MergedRole", &allowing(RETRIEVAL_ACTION, "*"))
        .await;

    let rows: Vec<(&str, Value)> = vec![
        (
            "an object body the connection's parameters become members of",
            json!({ "order": { "qty": 2 } }),
        ),
        ("an object body carrying no member of its own", json!({})),
    ];
    for (case, body) in &rows {
        let answered = tested(
            &chain,
            case,
            &one_http_task(json!({
                "ApiEndpoint": &endpoint,
                "Method": "POST",
                "Authentication": { "ConnectionArn": &carrying },
                "RequestBody": body,
            })),
            &role,
            "{}",
        )
        .await;
        let (status, _, cause) = reported(&answered);
        assert_eq!(
            status, SUCCEEDED,
            "case {case:?}: a body the parameters can join must be sent, got {answered}"
        );
        assert!(
            cause.is_empty(),
            "case {case:?}: a request that was made carries no cause, got {answered}"
        );
    }

    // And a non-object body through a connection carrying NO body parameters: there is
    // nothing to merge into it, so the request is made.
    let case = "a string body through a connection sending no body parameters";
    let answered = tested(
        &chain,
        case,
        &one_http_task(json!({
            "ApiEndpoint": &endpoint,
            "Method": "POST",
            "InvocationConfig": { "ConnectionArn": &plain },
            "RequestBody": "ref=d",
        })),
        &role,
        "{}",
    )
    .await;
    let (status, _, cause) = reported(&answered);
    assert_eq!(
        status, SUCCEEDED,
        "case {case:?}: a connection sending no body parameters has nothing to merge, so \
         the request must be made, got {answered}"
    );
    assert_ne!(
        cause, BODY_MERGE_REFUSED_CAUSE,
        "case {case:?}: the merge is refused only where there are parameters to merge, got \
         {answered}"
    );
}
