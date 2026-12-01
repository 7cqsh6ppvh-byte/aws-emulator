// SPDX-License-Identifier: CC0-1.0

//! WHICH verdict each handler PATH reports a call the request's role may not make under.
//!
//! The rule every case here holds the service to: **a resource operation's handler makes the
//! owning service's calls with the credentials of the role the request named, and the handler
//! PATH that made a call the policies in force on that role withhold is what classifies the
//! refusal. The path that PROVISIONS a resource classifies it as the authorization failure it
//! is — the request fails with `ErrorCode` `AccessDenied`, the member the model's own
//! `HandlerErrorCode` enum declares for that class
//! (`smithy_query(query="shape",shape="HandlerErrorCode")`) — and propagates the owning
//! service's own account of the refused call: for a type whose handler carries its CLIENT's
//! rendering of an exception that account is that service's refusal sentence followed by the
//! rendering of the call (the service, the `403` it answered, the call's own id, the attempts),
//! and for a type whose handler states a sentence of its own it is that sentence, naming the
//! call. Every OTHER path maps the refusal to no verdict of its own: it fails with the
//! catch-all `GeneralServiceException` and states only the handler's sentence about the CALL it
//! was making, relaying nothing the downstream service said. Either way nothing is written: the
//! question is asked before the provider acts, so the owning service holds exactly what it
//! held.**
//!
//! So one role's denial reads one way out of a create and another out of an update or a
//! delete, and that is a property of the path rather than of the type: the rows differ along
//! which owning service the call would have been made on (`AWS::SQS::Queue`,
//! `AWS::SSM::Parameter`, `AWS::Logs::LogGroup`), whether that type's handler relays its
//! client's rendering or states a sentence of its own, which resource operation the request is
//! (create, update, delete), and which of IAM's rules withheld the grant (a role carrying no
//! policy at all, an explicit `Deny`, a grant scoped to another resource). The control every
//! denial is read against is the identical request once the role IS granted the call.
//!
//! `denied_call_classification` holds the permission table through the same expectations and
//! `denied_delete_under_own_session` the sequence a client drives; this suite holds the
//! per-path SPLIT and the wording each side of it states.

use serde_json::{json, Value};

use service_common::iam_authorization as authz;
use service_common::iam_role::assumed_role_session_arn;

use super::denied_call_classification::{
    assert_names_call, downstream_sentence, CREATE_OPERATION, DENIED_CALL_CODE, DENIED_CREATE_CODE,
};
use super::denied_call_downstream_code::assert_modelled;
use super::emulator::{code, message, text, Emulator, STATUS_FAILED, STATUS_SUCCESS};
use super::refusal_wording::relayed_call;
use super::role_arn_permissions::{
    allow_but_deny, bare_role, create_request, iam_ok, one_statement, role_with, terminal_event,
};
use super::sqs_queue_read_through::{queue_arn, queue_url, QUEUE};
use super::ssm_parameter_read_through::parameter_arn;

/// The type whose resources live in the AWS Systems Manager service's own store, whose handler
/// states a sentence of its OWN about the call it was making.
const PARAMETER: &str = "AWS::SSM::Parameter";

/// A second such type, in the Amazon CloudWatch Logs service's own store.
const LOG_GROUP: &str = "AWS::Logs::LogGroup";

/// The name of the SESSION this service's handler calls are made under, which an
/// authorization refusal of such a call is about: the recorded refusal of a Cloud Control
/// request's downstream call names `assumed-role/<role name>/AWSCloudControlAPI`.
const SESSION_NAME: &str = "AWSCloudControlAPI";

/// The name the Amazon SQS client the `AWS::SQS::Queue` handler reaches that service through
/// carries, which its rendering of an exception names the service by.
const SQS_CLIENT: &str = "Sqs";

/// The status a service answers a call its caller is not allowed to make with.
const DENIED_STATUS: u16 = 403;

/// The language version every policy document below declares.
const POLICY_VERSION: &str = "2012-10-17";

/// The sentence the owning service refuses `action` on `resource` with, for a call made as a
/// session of `role_arn` that NO document of the role allows — IAM's default deny, worded by
/// the tree's one wording of such a refusal.
fn unallowed_sentence(role_arn: &str, action: &str, resource: &str) -> String {
    let reported = authz::reported_action(action);
    authz::not_authorized_by_identity_policy(
        &assumed_role_session_arn(role_arn, SESSION_NAME),
        &reported,
        resource,
        &authz::no_identity_policy_allows(&reported),
    )
}

/// The sentence that service refuses it with when an explicit `Deny` of the role's own
/// document withheld the grant.
fn denied_sentence(role_arn: &str, action: &str, resource: &str) -> String {
    let reported = authz::reported_action(action);
    authz::not_authorized_by_identity_policy(
        &assumed_role_session_arn(role_arn, SESSION_NAME),
        &reported,
        resource,
        authz::IDENTITY_POLICY_EXPLICIT_DENY,
    )
}

/// Hold one terminal event to `FAILED` under `expected_code`, and answer the `StatusMessage`
/// it stated.
fn assert_failed_under(case: &str, event: &Value, expected_code: &str) -> String {
    assert_eq!(
        text(event, "OperationStatus"),
        STATUS_FAILED,
        "case {case:?}: a call the role may not make must fail the request, got {event:?}"
    );
    let reported_code = text(event, "ErrorCode");
    assert_modelled(case, &reported_code);
    assert_eq!(
        reported_code, expected_code,
        "case {case:?}: expected the {expected_code} handler error code, got {reported_code:?} \
         with {event:?}"
    );
    text(event, "StatusMessage")
}

/// The CREATE path classifies the refusal: on a type whose handler relays its client's
/// rendering, the request fails `AccessDenied` carrying the owning service's own refusal of
/// the call and that client's rendering of the call — and the queue is nowhere, in either
/// service's own terms.
#[tokio::test]
async fn a_denied_create_propagates_the_owning_services_refusal_under_access_denied() {
    let emulator = Emulator::with_sqs_and_iam();
    let role_name = "denied-create-relaying-role";
    let role = bare_role(&emulator, role_name).await;
    let name = "denied-create-relayed";

    let case = "a queue create by a role carrying no policy at all";
    let event = terminal_event(
        &emulator,
        case,
        CREATE_OPERATION,
        create_request(QUEUE, &json!({ "QueueName": name }), Some(&role)),
    )
    .await;
    let reported = assert_failed_under(case, &event, DENIED_CREATE_CODE);

    // The owning service's own refusal of the call, then the client's rendering of the call it
    // was made on.
    let call = relayed_call(&reported, case);
    let expected = unallowed_sentence(&role, "sqs:CreateQueue", &queue_arn(name));
    assert_eq!(
        call.sentence, expected,
        "case {case:?}: expected the owning service's own refusal {expected:?}, got {:?}",
        call.sentence
    );
    assert_eq!(
        call.service, SQS_CLIENT,
        "case {case:?}: expected the rendering to name {SQS_CLIENT:?}, got {:?}",
        call.service
    );
    assert_eq!(
        call.status, DENIED_STATUS,
        "case {case:?}: expected the status a service answers a call its caller may not make \
         ({DENIED_STATUS}), got {}",
        call.status
    );
    assert!(
        call.attempts > 0,
        "case {case:?}: expected the attempts the client made at the call, got {}",
        call.attempts
    );

    // Nothing was created, and no fallback to the caller's own credentials: the owning
    // service resolves no such queue, in its own words.
    let listed = emulator
        .sqs_ok("ListQueues", json!({ "QueueNamePrefix": name }))
        .await;
    let urls = listed["QueueUrls"].as_array().cloned().unwrap_or_default();
    assert!(
        urls.is_empty(),
        "case {case:?}: the refused create must write no queue, got {listed:?}"
    );
    let (status, absent) = emulator
        .sqs("GetQueueUrl", json!({ "QueueName": name }))
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: the owning service must resolve no such queue, got {status} with \
         {absent:?}"
    );
    assert!(
        code(&absent).contains("QueueDoesNotExist"),
        "case {case:?}: expected the queue-does-not-exist refusal, got {:?}",
        code(&absent)
    );
    assert_eq!(
        message(&absent),
        "The specified queue does not exist.",
        "case {case:?}: unexpected wording from the owning service, got {absent:?}"
    );

    // The control: the identical create, once the role is granted the call, is carried out and
    // the owning service resolves the queue.
    iam_ok(
        &emulator,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", "queue-operations"),
            (
                "PolicyDocument",
                &json!({
                    "Version": POLICY_VERSION,
                    "Statement": [{ "Effect": "Allow", "Action": "sqs:*", "Resource": "*" }],
                })
                .to_string(),
            ),
        ],
    )
    .await;
    let case = "the identical create after the grant";
    let granted = terminal_event(
        &emulator,
        case,
        CREATE_OPERATION,
        create_request(QUEUE, &json!({ "QueueName": name }), Some(&role)),
    )
    .await;
    assert_eq!(
        text(&granted, "OperationStatus"),
        STATUS_SUCCESS,
        "case {case:?}: a role granted the call must carry it out, got {granted:?}"
    );
    let resolved = emulator
        .sqs_ok("GetQueueUrl", json!({ "QueueName": name }))
        .await;
    assert_eq!(
        text(&resolved, "QueueUrl"),
        queue_url(name),
        "case {case:?}: the owning service must resolve the queue the create made, got \
         {resolved:?}"
    );
}

/// What the type's handler states about the refused call, for the create path of a type whose
/// handler states a sentence of its OWN: the same code, and that sentence rather than any of
/// the owning service's wording.
#[tokio::test]
async fn a_denied_create_of_a_handler_that_relays_nothing_states_its_own_sentence() {
    // (case, the type, the desired state, the policy in force on the role, the call withheld)
    let rows: [(&str, &str, Value, Option<Value>, &str); 3] = [
        (
            "a parameter create no statement of the role allows",
            PARAMETER,
            json!({ "Name": "/withheld/none", "Type": "String", "Value": "v" }),
            Some(one_statement("Allow", json!("s3:*"), json!("*"))),
            "ssm:PutParameter",
        ),
        (
            "a parameter create the role is granted on another resource only",
            PARAMETER,
            json!({ "Name": "/withheld/elsewhere", "Type": "String", "Value": "v" }),
            Some(one_statement(
                "Allow",
                json!("ssm:PutParameter"),
                json!(parameter_arn("/withheld/another")),
            )),
            "ssm:PutParameter",
        ),
        (
            "a log group create the role is explicitly denied",
            LOG_GROUP,
            json!({ "LogGroupName": "withheld-group" }),
            Some(allow_but_deny(json!("logs:*"), json!("logs:CreateLogGroup"))),
            "logs:CreateLogGroup",
        ),
    ];

    for (index, (case, type_name, desired, policy, action)) in rows.into_iter().enumerate() {
        let emulator = if type_name == LOG_GROUP {
            Emulator::with_cloudwatch_logs_and_iam()
        } else {
            Emulator::with_ssm_and_iam()
        };
        let role_name = format!("withheld-create-role-{index}");
        let role = match &policy {
            Some(policy) => role_with(&emulator, &role_name, policy).await,
            None => bare_role(&emulator, &role_name).await,
        };
        let event = terminal_event(
            &emulator,
            case,
            CREATE_OPERATION,
            create_request(type_name, &desired, Some(&role)),
        )
        .await;
        let reported = assert_failed_under(case, &event, DENIED_CREATE_CODE);
        let expected = downstream_sentence(action);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the handler's own sentence {expected:?}, got {reported:?}"
        );
    }
}

/// Every path but the create one maps the refusal to no verdict of its own: the catch-all code
/// and the handler's sentence about the call, carrying none of the owning service's words and
/// none of the per-run values its refusal names — on the SAME type whose create path relays
/// that refusal, so what differs is the path.
#[tokio::test]
async fn a_denied_change_or_removal_states_the_handlers_catch_all() {
    let emulator = Emulator::with_sqs_and_iam();
    let name = "withheld-change";
    // Written through the OWNING service's own API, so the resource the refused operations
    // address owes this service nothing.
    emulator
        .sqs_ok("CreateQueue", json!({ "QueueName": name }))
        .await;

    // (case, the operation, the request, the policy, the call withheld)
    let rows: [(&str, &str, Value, Value, &str); 2] = [
        (
            "a queue patch the role is explicitly denied",
            "UpdateResource",
            json!({
                "TypeName": QUEUE,
                "Identifier": queue_url(name),
                "PatchDocument": json!([
                    { "op": "replace", "path": "/VisibilityTimeout", "value": 45 }
                ])
                .to_string(),
            }),
            allow_but_deny(json!("sqs:*"), json!("sqs:SetQueueAttributes")),
            "sqs:SetQueueAttributes",
        ),
        (
            "a queue delete no statement of the role allows",
            "DeleteResource",
            json!({ "TypeName": QUEUE, "Identifier": queue_url(name) }),
            one_statement("Allow", json!("sqs:CreateQueue"), json!("*")),
            "sqs:DeleteQueue",
        ),
    ];

    for (index, (case, operation, request, policy, action)) in rows.into_iter().enumerate() {
        let role = role_with(&emulator, &format!("withheld-path-role-{index}"), &policy).await;
        let mut addressed = request;
        addressed["RoleArn"] = json!(&role);
        let event = terminal_event(&emulator, case, operation, addressed).await;
        let reported = assert_failed_under(case, &event, DENIED_CALL_CODE);
        let expected = downstream_sentence(action);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the handler's sentence about the call {expected:?}, got \
             {reported:?}"
        );
        // The owning service's own refusal of that very call is the text this path withholds:
        // none of it, and none of the identity it names, reaches the message.
        let withheld = denied_sentence(&role, action, &queue_arn(name));
        assert!(
            !reported.contains(&withheld) && !reported.contains(&role),
            "case {case:?}: this path relays nothing the downstream service said, yet the \
             message carries it: {reported:?}"
        );

        // And the resource is untouched: the queue is still there and still at the attribute
        // value the owning service's own default gave it.
        let attributes = emulator
            .sqs_ok(
                "GetQueueAttributes",
                json!({
                    "QueueUrl": queue_url(name),
                    "AttributeNames": ["VisibilityTimeout"],
                }),
            )
            .await;
        assert_eq!(
            attributes["Attributes"]["VisibilityTimeout"].as_str(),
            // "`VisibilityTimeout` … Default: 30" (`CreateQueue$Attributes`).
            Some("30"),
            "case {case:?}: the refused operation must change nothing, got {attributes:?}"
        );
    }
}

/// The split itself, on one role and one resource: the create it may not make is classified,
/// and the delete it may not make is not — so a client reading the two learns the path's
/// verdict rather than one answer for every denial.
#[tokio::test]
async fn one_roles_denial_reads_differently_out_of_each_path() {
    let emulator = Emulator::with_ssm_and_iam();
    let name = "/withheld/split";
    let role = role_with(
        &emulator,
        "withheld-split-role",
        &allow_but_deny(
            json!("ssm:GetParameter"),
            json!(["ssm:PutParameter", "ssm:DeleteParameter"]),
        ),
    )
    .await;

    let case = "the create the role may not make";
    let created = terminal_event(
        &emulator,
        case,
        CREATE_OPERATION,
        create_request(
            PARAMETER,
            &json!({ "Name": name, "Type": "String", "Value": "v" }),
            Some(&role),
        ),
    )
    .await;
    let create_message = assert_failed_under(case, &created, DENIED_CREATE_CODE);

    // The parameter the refused delete addresses, written through the owning service's own API.
    emulator
        .ssm_ok(
            "PutParameter",
            json!({ "Name": name, "Value": "before", "Type": "String" }),
        )
        .await;
    let case = "the delete the same role may not make";
    let deleted = terminal_event(
        &emulator,
        case,
        "DeleteResource",
        json!({ "TypeName": PARAMETER, "Identifier": name, "RoleArn": &role }),
    )
    .await;
    let delete_message = assert_failed_under(case, &deleted, DENIED_CALL_CODE);

    // Each path states the call it was making, and the two calls are different ones.
    for (case, reported, action) in [
        ("the create the role may not make", &create_message, "ssm:PutParameter"),
        ("the delete the same role may not make", &delete_message, "ssm:DeleteParameter"),
    ] {
        assert_names_call(case, reported, action);
    }

    // And the parameter the refused delete addressed is still there, untouched.
    let held = emulator
        .ssm_ok("GetParameter", json!({ "Name": name }))
        .await;
    assert_eq!(
        (
            held["Parameter"]["Value"].as_str(),
            held["Parameter"]["Version"].as_i64(),
        ),
        (Some("before"), Some(1)),
        "the refused delete must leave the parameter as it was, got {held:?}"
    );
}
