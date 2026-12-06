// SPDX-License-Identifier: CC0-1.0

//! What a Lambda-backed custom resource's `FAILED` answer to a `Create` makes a stack do, and
//! what an explicit `DeleteStack` leaves behind — read back through each service's own wire.
//!
//! RULE under test: **a custom resource whose provider answers `FAILED` is failed
//! `CREATE_FAILED` with CloudFormation's own sentence for an answered failure — fixed text
//! naming the response status it received, the message that answer returned and the id of the
//! request it answered — and the stack then ROLLS BACK to `ROLLBACK_COMPLETE` by sending the
//! SAME provider a `RequestType` `Delete` for the resource, so what the provider made before it
//! failed is cleaned up by the provider rather than merely dropped from CloudFormation's
//! record; an explicit `DeleteStack` drives that same `Delete` branch, and leaves none of the
//! resources the stack declared behind — neither the provider function nor the log group
//! declared at its own name.** `StackStatus` carries `ROLLBACK_IN_PROGRESS`/`ROLLBACK_COMPLETE`
//! and `ResourceStatus` carries `CREATE_FAILED`
//! (`smithy_query(query="shape",shape="StackStatus,ResourceStatus")`); the sentence a provider's
//! answered failure is reported in is the service's own, read here from
//! [`custom_resource::answered_failure_reason`] rather than spelled again.
//!
//! Why it matters: a client uses a deployment as a GATE and a custom resource is how it aborts
//! one. A create that hangs instead of rolling back never hands the client the failure reason
//! its automation parses, and a rollback that never asks the provider to `Delete` leaks every
//! external resource that provider had already made.
//!
//! Four services have to agree for that to hold, and this crate's harness mounts them all on
//! one engine: CloudFormation sends the provider request and rolls the stack back on the answer,
//! AWS Lambda runs the provider, IAM holds the execution role it runs as, Amazon CloudWatch
//! Logs holds what each run recorded — which is what says WHICH requests the provider was
//! really sent — and, for the deletion half, Amazon S3 holds the object the provider's own
//! `Create` made and its `Delete` has to remove.
//!
//! The rows of the first table differ along what the rule generalises over: whether the `FAILED`
//! answer states a `Reason` of its own or none, the TEXT that reason carries (plain words, and
//! words with punctuation and a multi-byte character), how the custom resource's type is spelled
//! (an author's own `Custom::<Name>` and the modelled `AWS::CloudFormation::CustomResource`),
//! and the `PhysicalResourceId` the answer names.
//!
//! Nothing here sleeps for a span the emulator owes: every wait is a poll for the CONDITION
//! under a generous deadline, and no case asserts how long anything took.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::provisioning::custom_resource;
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

use crate::harness::{
    call, create_stack, failed_resource_reason, is_a_request_id, member, router_with_engine,
    settled_stack_status, xml_text, REGION,
};
// ONE spelling of each borrowed read, owned by the suite that first needed it: every message a
// log group holds, whether CloudWatch Logs holds a group at all, how a provider is stood up
// outside the stack that names it, how AWS Lambda is asked for a function, and the trust policy
// a function's execution role carries.
use crate::custom_resource_provider_denied_rollback::logged_lines;
use crate::lambda_backed_custom_resources::{given_function, given_role};
use crate::logs_group_children_resources::group_exists;
use crate::stack_declared_function_identity::{get_function, trust_policy};
use crate::stack_lifecycle::{acknowledging_iam, iam};
use crate::stack_resource_provisioning::s3;

/// How long a condition the clock owes is waited for, and how often it is looked at. Generous
/// over every span these services choose, so a loaded host cannot fail a case.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const POLL: Duration = Duration::from_millis(100);

/// The logical id the table below declares its custom resource under, and the ids the deletion
/// half declares its four resources under.
const PROBE: &str = "Probe";
const ROLE: &str = "ProviderRole";
const GROUP: &str = "ProviderLogGroup";
const PROVIDER: &str = "Provider";
const KEEPER: &str = "EstateKeeper";

/// The runtime and handler every provider below is written for, which also names the one module
/// of the deployment package the deletion half declares inline.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";

/// The properties a provider reads what to answer out of, so one source serves every row.
const ANSWER_ID_PROPERTY: &str = "AnswerId";
const FAIL_REASON_PROPERTY: &str = "FailReason";
const STATES_THE_REASON_PROPERTY: &str = "StatesTheReason";

/// The members of the request each provider records for itself, which is what says WHICH
/// requests it was really sent.
///
/// A projection rather than the whole request document: the request carries the pre-signed
/// `ResponseURL` CloudFormation published for it, and a target a provider is authorised to write
/// once does not belong in a log anyone holding the group may read.
const REQUEST_TYPE: &str = "RequestType";
const REQUEST_ID: &str = "RequestId";
const LOGICAL_RESOURCE_ID: &str = "LogicalResourceId";
const PHYSICAL_RESOURCE_ID: &str = "PhysicalResourceId";

/// The two request types the rule is about.
const CREATE: &str = "Create";
const DELETE: &str = "Delete";

/// The provider of the table below: it records the request it was sent, answers a `Create`
/// `FAILED` — with the reason its properties name, or with no `Reason` at all where they name
/// none — and answers every other request `SUCCESS`, which is what lets the rollback's own
/// `Delete` be carried through.
const FAILS_ITS_CREATE: &str = r#"
import json
import urllib.request


def answer(event, document):
    request = urllib.request.Request(
        event["ResponseURL"],
        data=json.dumps(document).encode("utf-8"),
        headers={"content-type": ""},
        method="PUT",
    )
    with urllib.request.urlopen(request) as answered:
        answered.read()


def handler(event, context):
    print(
        json.dumps(
            {
                "RequestType": event["RequestType"],
                "RequestId": event["RequestId"],
                "LogicalResourceId": event["LogicalResourceId"],
                "PhysicalResourceId": event.get("PhysicalResourceId", ""),
            }
        )
    )
    properties = event.get("ResourceProperties") or {}
    document = {
        "Status": "SUCCESS",
        "PhysicalResourceId": properties["AnswerId"],
        "StackId": event["StackId"],
        "RequestId": event["RequestId"],
        "LogicalResourceId": event["LogicalResourceId"],
        "Data": {},
    }
    if event["RequestType"] == "Create":
        document["Status"] = "FAILED"
        if properties.get("StatesTheReason") == "true":
            document["Reason"] = properties["FailReason"]
    answer(event, document)
    return {}
"#;

/// The provider of the deletion half: its `Create` writes an Amazon S3 object of its OWN — the
/// external state a provider manages — and its `Delete` removes it, so what the `Delete` branch
/// did is still readable once the stack that drove it is gone.
const KEEPS_AN_OBJECT: &str = r#"
import json
import urllib.request

import boto3


def answer(event, document):
    request = urllib.request.Request(
        event["ResponseURL"],
        data=json.dumps(document).encode("utf-8"),
        headers={"content-type": ""},
        method="PUT",
    )
    with urllib.request.urlopen(request) as answered:
        answered.read()


def handler(event, context):
    print(
        json.dumps(
            {
                "RequestType": event["RequestType"],
                "RequestId": event["RequestId"],
                "LogicalResourceId": event["LogicalResourceId"],
                "PhysicalResourceId": event.get("PhysicalResourceId", ""),
            }
        )
    )
    properties = event.get("ResourceProperties") or {}
    client = boto3.client("s3")
    if event["RequestType"] == "Delete":
        client.delete_object(Bucket=properties["Bucket"], Key=properties["Key"])
    else:
        client.put_object(
            Bucket=properties["Bucket"],
            Key=properties["Key"],
            Body=properties["Body"].encode("utf-8"),
        )
    answer(
        event,
        {
            "Status": "SUCCESS",
            "PhysicalResourceId": properties["AnswerId"],
            "StackId": event["StackId"],
            "RequestId": event["RequestId"],
            "LogicalResourceId": event["LogicalResourceId"],
            "Data": {},
        },
    )
    return {}
"#;

/// One request a provider recorded for itself.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Recorded {
    request_type: String,
    request_id: String,
    logical_resource_id: String,
    physical_resource_id: String,
}

/// The text one member of a recorded request carries, and the empty string where it carries
/// none — the shape a `Create` records, which names no physical resource yet.
fn text(document: &Value, member: &str) -> String {
    document
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Every request a provider recorded, read out of the messages its log group holds: a message
/// that is not one of its own records is not a request, so it is skipped.
fn recorded_in(messages: &[String]) -> Vec<Recorded> {
    messages
        .iter()
        .filter_map(|message| ::serde_json::from_str::<Value>(message).ok())
        .filter_map(|document| {
            let request_type = document.get(REQUEST_TYPE)?.as_str()?.to_string();
            Some(Recorded {
                request_type,
                request_id: text(&document, REQUEST_ID),
                logical_resource_id: text(&document, LOGICAL_RESOURCE_ID),
                physical_resource_id: text(&document, PHYSICAL_RESOURCE_ID),
            })
        })
        .collect()
}

/// Look again until the provider's log group holds the request of type `request_type`, and
/// answer that record.
///
/// Reading the stack on each pass is what drives the work its clock owes, exactly as a client's
/// own waiter does — so the wait is for the CONDITION (the record appearing), never for a span.
async fn recorded_until(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    group: &str,
    request_type: &str,
) -> Recorded {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let _ = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
        let messages = logged_lines(router, group).await;
        let recorded = recorded_in(&messages);
        if let Some(found) = recorded
            .iter()
            .find(|record| record.request_type == request_type)
        {
            return found.clone();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected the provider's log {group:?} to record a {request_type} \
             request, got {messages:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The statements the execution role of a provider whose log group NOTHING else declares
/// carries: the whole of the logs namespace, so the run opens the default group
/// (`/aws/lambda/<function name>`) itself — which is what makes that group readable at all.
fn opens_its_own_group() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": "logs:*", "Resource": "*"}],
    })
    .to_string()
}

/// Attach one inline policy to a role created outside a stack.
async fn given_role_policy(router: &MultiServiceRouter, case: &str, role: &str, document: &str) {
    let (code, body) = iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", role),
            ("PolicyName", "what-the-provider-may-do"),
            ("PolicyDocument", document),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected PutRolePolicy({role:?}) to persist the policy, got {code} {body}"
    );
}

/// One row of the table: the stack a failing create leaves behind, the provider backing its
/// custom resource, and what that provider answers.
struct Failing {
    case: &'static str,
    stack: &'static str,
    role: &'static str,
    function: &'static str,
    /// How the custom resource's type is spelled.
    resource_type: &'static str,
    /// The `PhysicalResourceId` the `FAILED` answer names, which is what the rollback's own
    /// `Delete` then has to carry.
    answer_id: &'static str,
    /// The `Reason` the answer states, and `None` for an answer that states none at all.
    reason: Option<&'static str>,
}

/// The class the rule covers: any create a provider answered `FAILED`, however the resource is
/// declared, whatever the answer said and whether it said anything at all.
const FAILING: &[Failing] = &[
    Failing {
        case: "an author's own type whose provider states its own reason",
        stack: "answered-failure-authored",
        role: "answered-failure-authored-role",
        function: "answered-failure-authored-provider",
        resource_type: "Custom::Prober",
        answer_id: "prober-create-failed",
        reason: Some("the probe could not be created"),
    },
    // The MODELLED spelling of the type, an id shaped like a path, and a reason carrying
    // punctuation and a multi-byte character — which the answer's document, the stack's event
    // and the XML envelope that reports it all have to carry unharmed.
    Failing {
        case: "the modelled type whose provider states a reason with punctuation and a \
               multi-byte character",
        stack: "answered-failure-modelled",
        role: "answered-failure-modelled-role",
        function: "answered-failure-modelled-provider",
        resource_type: "AWS::CloudFormation::CustomResource",
        answer_id: "probers/modelled/create-failed",
        reason: Some("the vendor refused it: no capacity, & no ✓"),
    },
    // An answer that states NO reason: the failure is the provider's all the same, so the
    // message quoted is the service's own sentence for an unstated reason.
    Failing {
        case: "a provider whose FAILED answer states no reason at all",
        stack: "answered-failure-silent",
        role: "answered-failure-silent-role",
        function: "answered-failure-silent-provider",
        resource_type: "Custom::Prober",
        answer_id: "silent-create-failed",
        reason: None,
    },
];

/// The template one row deploys: the custom resource alone, backed by the
/// literal ARN of the provider created outside the stack — the form a provider shared between
/// stacks takes.
fn failing_template(row: &Failing, service_token: &str) -> String {
    let mut properties = json!({
        "ServiceToken": service_token,
        ANSWER_ID_PROPERTY: row.answer_id,
        STATES_THE_REASON_PROPERTY: row.reason.is_some().to_string(),
    });
    if let Some(reason) = row.reason {
        properties[FAIL_REASON_PROPERTY] = json!(reason);
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            PROBE: {"Type": row.resource_type, "Properties": properties},
        },
    })
    .to_string()
}

#[tokio::test]
async fn a_failed_create_is_reported_with_the_answered_failure_and_rolled_back_by_a_delete() {
    for row in FAILING {
        let case = row.case;
        let (router, _engine) = router_with_engine();
        let role_arn = given_role(&router, case, row.role).await;
        given_role_policy(&router, case, row.role, &opens_its_own_group()).await;
        let service_token =
            given_function(&router, case, row.function, &role_arn, FAILS_ITS_CREATE).await;
        let group = format!("/aws/lambda/{}", row.function);

        let (code, created) = create_stack(
            &router,
            row.stack,
            &failing_template(row, &service_token),
            &[],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {code} with {created}"
        );

        // 1. The provider was sent a `Create`, under an id of the form every request of this
        // emulator's is answered under — which is what the resource's failure then names.
        let create = recorded_until(&router, case, row.stack, &group, CREATE).await;
        assert_eq!(
            create.logical_resource_id, PROBE,
            "case {case:?}: expected the Create to be about {PROBE}, got {create:?}"
        );
        assert!(
            is_a_request_id(&create.request_id),
            "case {case:?}: expected the Create to carry the id of the request the provider \
             answers under, got {create:?}"
        );

        // 2. The resource FAILED with CloudFormation's own sentence for an answered failure,
        // whole: its fixed text, the message the answer returned — the provider's own, or the
        // service's sentence for an answer that stated none — and the id of the request that
        // answer answered.
        let reported = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            PROBE,
            resource_status::CREATE_FAILED,
        )
        .await;
        let message = row.reason.unwrap_or(custom_resource::UNSTATED_REASON);
        let expected = custom_resource::answered_failure_reason(message, &create.request_id);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the failed create to report {expected:?}, got {reported:?}"
        );

        // 3. ...and the create that failed is ROLLED BACK rather than left in flight: the stack
        // settles at the complete rollback status.
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled,
            status::ROLLBACK_COMPLETE,
            "case {case:?}: expected the failed create to be rolled back, got {settled:?}"
        );

        // 4. ...which the rollback carried out by asking the SAME provider to `Delete` the
        // resource: a second request, under its own id, addressed to the physical resource the
        // provider's own answer had named — never a resource merely dropped from the record.
        let deleted = recorded_until(&router, case, row.stack, &group, DELETE).await;
        assert_eq!(
            (
                deleted.logical_resource_id.as_str(),
                deleted.physical_resource_id.as_str()
            ),
            (PROBE, row.answer_id),
            "case {case:?}: expected the rollback's Delete to address {PROBE} by the id the \
             provider answered with, got {deleted:?}"
        );
        assert!(
            is_a_request_id(&deleted.request_id) && deleted.request_id != create.request_id,
            "case {case:?}: expected the Delete to be its own request rather than the one the \
             create was answered under, got {deleted:?} beside {create:?}"
        );
    }
}

/// What the deletion half's one stack declares, and the object its provider keeps.
const KEEPER_STACK: &str = "provider-managed-estate";
const KEEPER_FUNCTION: &str = "provider-managed-estate-provider";
const KEEPER_BUCKET: &str = "provider-managed-estate-bucket";
const KEEPER_KEY: &str = "kept/by-the-provider.txt";
const KEEPER_BODY: &str = "what the provider's Create made";
const KEEPER_ANSWER_ID: &str = "estate-keeper-instance";

/// The template of the deletion half: the execution role, the log group declared at the
/// provider's OWN log-group name, the provider the stack itself creates, and the custom resource
/// that provider backs.
fn keeper_template(group: &str) -> String {
    json!({
        "Resources": {
            ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust_policy(),
                    "Policies": [{
                        "PolicyName": "what-the-provider-may-do",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [
                                {
                                    // The WRITES on the group the stack declares, and no create
                                    // of its own: a least-privilege role that cannot re-open a
                                    // group once the deployment has taken it away, so what a
                                    // client reads afterwards is what the stack left.
                                    "Effect": "Allow",
                                    "Action": ["logs:CreateLogStream", "logs:PutLogEvents"],
                                    "Resource": {"Fn::GetAtt": [GROUP, "Arn"]},
                                },
                                {
                                    "Effect": "Allow",
                                    "Action": ["s3:PutObject", "s3:DeleteObject"],
                                    "Resource": format!("arn:aws:s3:::{KEEPER_BUCKET}/*"),
                                },
                            ],
                        },
                    }],
                },
            },
            GROUP: {
                "Type": "AWS::Logs::LogGroup",
                "Properties": {"LogGroupName": group},
            },
            PROVIDER: {
                "Type": "AWS::Lambda::Function",
                "DependsOn": [GROUP],
                "Properties": {
                    "FunctionName": KEEPER_FUNCTION,
                    "Runtime": RUNTIME,
                    "Handler": HANDLER,
                    "Role": {"Fn::GetAtt": [ROLE, "Arn"]},
                    "Code": {"ZipFile": KEEPS_AN_OBJECT},
                    "Timeout": 60,
                },
            },
            KEEPER: {
                "Type": "Custom::EstateKeeper",
                "DependsOn": [PROVIDER],
                "Properties": {
                    "ServiceToken": {"Fn::GetAtt": [PROVIDER, "Arn"]},
                    ANSWER_ID_PROPERTY: KEEPER_ANSWER_ID,
                    "Bucket": KEEPER_BUCKET,
                    "Key": KEEPER_KEY,
                    "Body": KEEPER_BODY,
                },
            },
        },
    })
    .to_string()
}

#[tokio::test]
async fn deleting_the_stack_drives_the_delete_branch_and_leaves_no_provider_behind() {
    let case = "a stack whose provider keeps an object of its own";
    let (router, _engine) = router_with_engine();
    let group = format!("/aws/lambda/{KEEPER_FUNCTION}");

    // The bucket is a client's own, created OUTSIDE the stack, so what the provider's `Delete`
    // did is still readable once the stack is gone.
    let created = s3(&router, "PUT", &format!("/{KEEPER_BUCKET}"), b"").await;
    assert!(
        (200..300).contains(&created.status),
        "case {case:?}: expected the bucket to be created first, got {} with {}",
        created.status,
        created.body
    );

    let (code, created) = create_stack(
        &router,
        KEEPER_STACK,
        &keeper_template(&group),
        &acknowledging_iam(&[]),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateStack to be accepted, got {code} with {created}"
    );
    let stack_id = xml_text(&created, "StackId").unwrap_or_else(|| {
        panic!("case {case:?}: expected CreateStack to report a StackId, got {created}")
    });

    // The create: the provider was sent its `Create`, carried its own work out, and the stack
    // completed on the answer.
    let settled = settled_stack_status(case, &router, REGION, KEEPER_STACK).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the stack to complete on its provider's answer, got {settled:?}"
    );
    let create = recorded_until(&router, case, KEEPER_STACK, &group, CREATE).await;
    assert_eq!(
        create.logical_resource_id, KEEPER,
        "case {case:?}: expected the Create to be about {KEEPER}, got {create:?}"
    );
    let read = s3(
        &router,
        "GET",
        &format!("/{KEEPER_BUCKET}/{KEEPER_KEY}"),
        b"",
    )
    .await;
    assert_eq!(
        (read.status, read.body.as_str()),
        (200, KEEPER_BODY),
        "case {case:?}: expected the object the provider's Create made to be readable, got {} \
         with {:?}",
        read.status,
        read.body
    );
    let (code, held) = get_function(&router, KEEPER_FUNCTION).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected AWS Lambda to hold the provider the stack created, got {code} \
         with {held}"
    );
    assert!(
        group_exists(&router, &group).await,
        "case {case:?}: expected CloudWatch Logs to hold the declared group {group:?}"
    );

    // ...and now the stack comes DOWN: the same provider is sent the `Delete`, which removes the
    // object its `Create` had made. What that branch did is read off Amazon S3 rather than off
    // the provider's log, because the group the stack declared goes down WITH the stack — and
    // this provider's least-privilege role cannot re-open it.
    let (code, answered) = call(&router, "DeleteStack", &[member("StackName", KEEPER_STACK)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DeleteStack to be accepted, got {code} with {answered}"
    );
    let settled = settled_stack_status(case, &router, REGION, &stack_id).await;
    assert_eq!(
        settled, "DELETE_COMPLETE",
        "case {case:?}: expected the deletion to complete on the provider's answer, got \
         {settled:?}"
    );

    // What the deletion left behind: nothing. The provider's own external state is gone because
    // its `Delete` branch really ran, and neither the function nor the log group the stack
    // declared is still held by the service that owned it.
    let read = s3(
        &router,
        "HEAD",
        &format!("/{KEEPER_BUCKET}/{KEEPER_KEY}"),
        b"",
    )
    .await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: expected the provider's Delete to have removed its object, got {} with \
         {}",
        read.status, read.body
    );
    let (code, body) = get_function(&router, KEEPER_FUNCTION).await;
    assert_eq!(
        code, 404,
        "case {case:?}: expected AWS Lambda to hold no function at {KEEPER_FUNCTION:?} once the \
         stack is gone, got {code} with {body}"
    );
    assert!(
        !group_exists(&router, &group).await,
        "case {case:?}: expected CloudWatch Logs to hold no group at {group:?} once the stack is \
         gone"
    );
}
