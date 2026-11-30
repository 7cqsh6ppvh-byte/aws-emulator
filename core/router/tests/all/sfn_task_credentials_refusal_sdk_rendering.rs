// SPDX-License-Identifier: CC0-1.0

//! WHICH SDK rendering a denied Lambda `Task` reports, when the identity the refusal blames
//! is the role the state's own `Credentials` named rather than the execution role — driven
//! across Step Functions, IAM and Lambda, mounted on ONE engine exactly as
//! `core/router/src/lib.rs` mounts them.
//!
//! RULE: the parenthesised metadata a failed `Task` state's cause closes with is written by
//! the CLIENT the integration flavour the `Resource` named is served through, and by nothing
//! else — not by the invoked service, not by the operation, and not by WHICH identity the
//! refusal blames. An optimized `arn:aws:states:::<namespace>:<action>` is served by the
//! earlier generation of client, whose message closes with semicolon-separated fields — that
//! client's own name for the service, the status the answer carried, the code it named the
//! class by, the refused request and the proxy the call went through (there is none, so
//! `Proxy: null`) — and counts no attempts; the flavour whose `Resource` IS a Lambda
//! function's ARN is served by the current AWS SDK, whose message closes with ONE group of
//! comma-separated fields — the service as that SDK names it, the status and the refused
//! request, naming no error code and no proxy — followed by a second group naming how many
//! attempts the call took. Resolving the state's `Credentials` changes only WHO the call is
//! made as, so it moves the session the sentence blames and leaves the rendering alone.
//!
//! Three crates have to agree for that to hold — Step Functions resolves the `Credentials`,
//! assumes the role and decides the call, IAM holds the trust and identity documents both
//! roles are judged by, and Lambda is the service whose answer is stood in for — so the
//! suite lives here rather than in any of them, and borrows the wiring, the role creation,
//! the metadata rendering and the cause readings `all/sfn_task_target_authorization.rs`
//! already owns.
//!
//! The rows differ along what the rule generalises over: the integration FLAVOUR the same
//! invocation is named by (the optimized integration token, and the function's own ARN as
//! the `Resource`), crossed with the IDENTITY the call is made as (the execution role, and
//! the role a `Credentials.RoleArn` names) — four rows over two renderings, so no row's
//! rendering can be read off its identity.
//!
//! `all/sfn_lambda_refusal_sdk_rendering.rs` holds the same renderings over every FORM the
//! invocation's own target is named in, as the EXECUTION role; this suite is the
//! `Credentials` axis of the same rule, which that one does not drive.

use serde_json::{json, Value};

use crate::sfn_task_target_authorization::{
    allow, definition, emulator, iam, logs_only, masked, named_request, ran, refusal_metadata,
    session_principal, sfn, string, trust_document, ACCOUNT, FORBIDDEN, REFUSAL_CODE, REGION,
};

/// The IAM action an invocation is subject to: the one Lambda PUBLISHES for `Invoke`, which
/// is not the operation's own name.
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The action the assume Step Functions makes for a `Task` state's `Credentials` is subject
/// to, which both the execution role's grants and the target role's trust have to cover.
const ASSUME_ACTION: &str = "sts:AssumeRole";

/// The error a `Task` reports for a class no shape of `Invoke`'s model declares: Lambda's
/// base SDK exception, under the name the client that made the call writes for the service.
const LAMBDA_BASE_EXCEPTION: &str = "Lambda.AWSLambdaException";

/// The name the EARLIER generation of client — the one the optimized Lambda integration is
/// served through — gives the service, and the name the current AWS SDK's own client gives
/// it.
const LAMBDA_CLIENT: &str = "AWSLambda";
/// See [`LAMBDA_CLIENT`].
const LAMBDA_SDK_CLIENT: &str = "Lambda";

/// The clause the CURRENT SDK's rendering closes with and the earlier client's never
/// carries, which is what a row of each flavour is held apart by.
const ATTEMPT_CLAUSE: &str = "(SDK Attempt Count: ";

/// A role trusting `trust` and carrying `statements` as its one inline policy, by the ARN
/// IAM's own `CreateRole` reported for it.
///
/// The harness's own role creator trusts THIS SERVICE, which is what an execution role
/// carries; a role a `Task` state's `Credentials` names is assumed by the execution role
/// instead, so its trust names that role and this suite states it.
async fn role_trusting(
    router: &::smithy_server_runtime::MultiServiceRouter,
    name: &str,
    trust: &Value,
    statements: &[Value],
) -> String {
    let created = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust.to_string()),
        ],
    )
    .await;
    let arn = crate::query_wire::element(&created, "Arn");
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", "inline".to_string()),
            (
                "PolicyDocument",
                json!({ "Version": "2012-10-17", "Statement": statements }).to_string(),
            ),
        ],
    )
    .await;
    arn
}

/// The trust document that lets the role `principal` take a role on: the execution role is
/// the identity Step Functions makes the `Credentials` assume as, so it is the principal the
/// target role has to trust.
fn trusts_the_role(principal: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": principal },
            "Action": ASSUME_ACTION,
        }],
    })
}

/// The definition one row runs: the harness's own one-`Task` definition, with the state's
/// `Credentials` block added where the row carries one.
///
/// The base shape is the harness's, so this suite states no second spelling of a one-`Task`
/// state machine — only the member that is this suite's subject.
fn credentialed_definition(resource: &str, parameters: &Value, task_role: Option<&str>) -> String {
    let mut document: Value = ::serde_json::from_str(&definition(resource, parameters))
        .expect("the harness writes a definition document");
    if let Some(role_arn) = task_role {
        document["States"]["Call"]["Credentials"] = json!({ "RoleArn": role_arn });
    }
    document.to_string()
}

/// One row: the flavour the invocation is named by, whether the state names a
/// `Credentials.RoleArn`, and the name the client THAT flavour is served through gives
/// Lambda.
struct Row {
    case: &'static str,
    /// The `Resource` the `Task` names, and the parameters it carries beside it.
    resource: String,
    parameters: Value,
    /// Whether the state's `Credentials` names the task role.
    credentialed: bool,
    /// The name the serving client gives the invoked service.
    client: &'static str,
}

/// A denied Lambda invocation closes its cause with the rendering of the client its own
/// integration flavour is served through, and resolving the state's `Credentials` moves only
/// the session the sentence blames.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_credentialed_task_refusal_carries_its_own_clients_rendering() {
    let router = emulator();
    // The function is never held: authorization is settled before any call is made, so no
    // row's answer comes from Lambda's own store.
    let function_arn = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:credentialed-denied");
    // The execution role may assume the task role and write its logs. It carries NO
    // invocation grant, so a call made as it is refused.
    let execution_role = role_trusting(
        &router,
        "CredentialedExecRole",
        &trust_document(),
        &[logs_only(), allow(ASSUME_ACTION, "*")],
    )
    .await;
    // And the role the `Credentials` names carries no invocation grant either, so the same
    // call made as IT is refused too — which is what lets one rendering be compared across
    // the two identities.
    let task_role = role_trusting(
        &router,
        "CredentialedTaskRole",
        &trusts_the_role(&execution_role),
        &[logs_only()],
    )
    .await;

    let rows = [
        Row {
            case: "the optimized integration, made as the execution role",
            resource: "arn:aws:states:::lambda:invoke".to_string(),
            parameters: json!({ "FunctionName": function_arn.clone(), "Payload": {} }),
            credentialed: false,
            client: LAMBDA_CLIENT,
        },
        Row {
            // The same flavour, made as the role the state's `Credentials` named: the
            // sentence blames that role's session and the rendering is unchanged.
            case: "the optimized integration, made as the role its Credentials names",
            resource: "arn:aws:states:::lambda:invoke".to_string(),
            parameters: json!({ "FunctionName": function_arn.clone(), "Payload": {} }),
            credentialed: true,
            client: LAMBDA_CLIENT,
        },
        Row {
            // The other flavour of the SAME invocation, made as the execution role: one
            // call, rendered by whichever client asked for it.
            case: "the function's own ARN as the Resource, made as the execution role",
            resource: function_arn.clone(),
            parameters: json!({}),
            credentialed: false,
            client: LAMBDA_SDK_CLIENT,
        },
        Row {
            // And that flavour under the `Credentials` role, which is the crossing that
            // shows the rendering follows the flavour rather than the identity.
            case: "the function's own ARN as the Resource, made as its Credentials role",
            resource: function_arn.clone(),
            parameters: json!({}),
            credentialed: true,
            client: LAMBDA_SDK_CLIENT,
        },
    ];

    // Every answer names the call it was given for, so no two rows may report one id.
    let mut named_requests: Vec<String> = Vec::new();

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let acting = match row.credentialed {
            true => task_role.as_str(),
            false => execution_role.as_str(),
        };
        let created = sfn(
            &router,
            "CreateStateMachine",
            &json!({
                "name": format!("credentialed-refusal-{index}"),
                "definition": credentialed_definition(
                    &row.resource,
                    &row.parameters,
                    row.credentialed.then_some(acting),
                ),
                "roleArn": execution_role,
            }),
        )
        .await;
        let machine_arn = string(&created, "stateMachineArn");
        let (_execution_arn, described) = ran(&router, &machine_arn, case).await;
        assert_eq!(
            (
                described.get("status").and_then(Value::as_str),
                described.get("error").and_then(Value::as_str),
            ),
            (Some("FAILED"), Some(LAMBDA_BASE_EXCEPTION)),
            "case {case:?}: expected FAILED with {LAMBDA_BASE_EXCEPTION:?}, got {described:?}"
        );
        let cause = string(&described, "cause");
        let reported = masked(&cause);
        // The whole cause: the invoked service's own not-authorized sentence about the
        // session the call was made as, then the metadata the SERVING client closes with —
        // which pins the separator, the service name, the error code, the proxy field and
        // the absence or presence of the attempt clause all at once.
        let principal = session_principal(acting, &cause);
        let expected = format!(
            "User: {principal} is not authorized to perform: {INVOKE_ACTION} on resource: \
             {function_arn} because no identity-based policy allows the {INVOKE_ACTION} action{}",
            refusal_metadata(&row.resource, row.client, REFUSAL_CODE, FORBIDDEN)
        );
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
        // Only the current SDK's rendering counts attempts, so the clause is present for
        // exactly the flavour that client serves.
        let counts_attempts = row.client == LAMBDA_SDK_CLIENT;
        assert_eq!(
            reported.contains(ATTEMPT_CLAUSE),
            counts_attempts,
            "case {case:?}: expected the attempt clause present={counts_attempts}, got \
             {reported:?}"
        );
        // That id is the answer's own, so each row reports one of its own.
        let request_id = named_request(&cause)
            .unwrap_or_else(|| panic!("case {case:?}: expected a named request in {cause:?}"));
        assert!(
            !named_requests.contains(&request_id),
            "case {case:?}: expected this call's own request id, got {request_id:?} again after \
             {named_requests:?}"
        );
        named_requests.push(request_id);
    }
}
