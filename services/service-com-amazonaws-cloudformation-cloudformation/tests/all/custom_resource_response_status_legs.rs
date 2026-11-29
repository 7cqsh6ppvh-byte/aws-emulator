// SPDX-License-Identifier: CC0-1.0

//! The two LEGS of a Lambda-backed `AWS::CloudFormation::CustomResource`, end to end: one
//! estate, one template, and the only difference between the rows is the `Status` the
//! provider's own code answers the `Create` with.
//!
//! RULE under test: **a stack whose custom resource is backed by a Lambda provider settles on
//! the answer that provider PUTs to the request's pre-signed `ResponseURL`, never on a record
//! CloudFormation made for it — so neither leg stays `*_IN_PROGRESS`. A `SUCCESS` answer takes
//! the stack to `CREATE_COMPLETE` with the `PhysicalResourceId` the answer named adopted as
//! what `Ref` resolves to and the answer's `Data` as what `Fn::GetAtt` resolves against; a
//! later `DeleteStack` re-invokes the SAME provider with `RequestType` `Delete` carrying that
//! same id, reaches `DELETE_COMPLETE`, and the stack NAME then resolves nothing
//! (`ValidationError`, HTTP 400, `Stack with id <name> does not exist`). A `FAILED` answer to
//! the `Create` instead fails that resource with the response status and the message the
//! answer carried and rolls the stack back to `ROLLBACK_COMPLETE`, deleting what the create
//! had already made.**
//!
//! Every observation is one a client makes, over each service's own wire: the stack operations
//! through CloudFormation's awsQuery endpoint, the provider created in AWS Lambda by the stack
//! itself, the in-stack queue read back in Amazon SQS, and — crucially — the record the
//! provider's OWN CODE writes for each request it was invoked with, onto a recorder queue
//! created OUTSIDE the stack so it outlives that stack's deletion. Nothing in this suite writes
//! to a `ResponseURL`: a row whose stack settled without its provider having been invoked and
//! having answered therefore fails here. That record also carries whether the `ResponseURL` the
//! request published was PRE-SIGNED, as the provider itself sees it — the signing query a
//! pre-signed URL carries (`custom_resource::SIGNATURE_PARAMETER` for the SigV4 form) — so the
//! callback a provider is handed is the one address this emulator holds a write to rather than
//! a bare path.
//!
//! The rows differ along what the rule generalises over: the `Status` the provider answers the
//! create with (which is the leg), the text the resource echoes back through its `Data` and the
//! text a `FAILED` answer states as its `Reason` (plain, and with punctuation and a multi-byte
//! character), and the shape of the id the provider mints for itself.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::provisioning::custom_resource;
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::harness::{
    call, create_stack, failed_resource_reason, member, refusal, settled_stack_status, xml_text,
    xml_texts, REGION,
};
use crate::raised_custom_resource_create_rollback::fixed_text_of_the_answered_failure;
use crate::stack_lifecycle::acknowledging_iam;

/// The logical ids every template below declares its four resources under: the queue the
/// create makes BEFORE the custom resource (so a rollback has something to remove), the
/// provider's execution role, the provider itself, and the custom resource it backs.
const PARTIAL_QUEUE: &str = "PartialQueue";
const RESPONDER_ROLE: &str = "ResponderRole";
const RESPONDER: &str = "Responder";
const RECORDED: &str = "Recorded";

/// The `Handler` the provider is declared with, naming the one module of its inline package.
const HANDLER: &str = "index.handler";

/// The environment variable the provider reads the recorder queue's NAME out of, so its
/// deployed source carries no url this suite had to compute.
const RECORDER_QUEUE_VARIABLE: &str = "RECORDER_QUEUE";

/// How long an observation of work the CLOCK owes — a stack coming up, down or back, a
/// provider invocation, a record landing on the recorder queue — goes on looking before this
/// suite calls it a hang, and how long it hands the runtime back between two looks.
///
/// A wall-clock DEADLINE over a loop that waits for the CONDITION, with generous slack over
/// the spans these services choose: a row fails only when the work did not happen at all,
/// never because the host was busy. Nothing here asserts how long anything took.
const BUDGET: Duration = Duration::from_secs(60);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The provider every row deploys, written for a managed Python runtime.
///
/// It records the request it was invoked with on the recorder queue — addressed by NAME
/// through Amazon SQS's own `GetQueueUrl` — and then PUTs its response document to the
/// request's own `ResponseURL` with the standard library's HTTP client. What it answers is
/// driven by the custom resource's OWN properties: the id it mints for itself, the `Data` it
/// publishes, and whether the `Create` is answered `FAILED` with a reason of its own.
///
/// The parameter names it reads the callback's signing query by are the pre-signing scheme's,
/// which a provider spells itself exactly as any client following a pre-signed URL does: the
/// SigV4 pair this emulator publishes (`custom_resource::SIGNATURE_PARAMETER` and its
/// credential) and the SigV2 pair the older form carries.
const RESPONDER_SOURCE: &str = r#"
import json
import os
import urllib.request

import boto3


def signing_parameters(response_url):
    if "?" not in response_url:
        return []
    query = response_url.split("?", 1)[1]
    return [pair.split("=", 1)[0] for pair in query.split("&") if pair]


def is_signed(response_url):
    presented = signing_parameters(response_url)
    sigv4 = "X-Amz-Signature" in presented and "X-Amz-Credential" in presented
    sigv2 = "Signature" in presented and "AWSAccessKeyId" in presented
    return sigv4 or sigv2


def record(event, answered_id, signed):
    client = boto3.client("sqs")
    url = client.get_queue_url(QueueName=os.environ["RECORDER_QUEUE"])["QueueUrl"]
    client.send_message(
        QueueUrl=url,
        MessageBody=json.dumps(
            {
                "RequestType": event["RequestType"],
                "LogicalResourceId": event["LogicalResourceId"],
                "CarriedPhysicalResourceId": event.get("PhysicalResourceId", ""),
                "AnsweredPhysicalResourceId": answered_id,
                "ResponseUrlSigned": signed,
            }
        ),
    )


def answer(event, status, physical_resource_id, reason, data):
    document = {
        "Status": status,
        "PhysicalResourceId": physical_resource_id,
        "StackId": event["StackId"],
        "RequestId": event["RequestId"],
        "LogicalResourceId": event["LogicalResourceId"],
        "Data": data,
    }
    if reason:
        document["Reason"] = reason
    request = urllib.request.Request(
        event["ResponseURL"],
        data=json.dumps(document).encode("utf-8"),
        headers={"content-type": ""},
        method="PUT",
    )
    with urllib.request.urlopen(request) as answered:
        answered.read()


def handler(event, context):
    properties = event["ResourceProperties"]
    minted = properties["IdPrefix"] + event["RequestId"].split("-")[-1]
    physical = event.get("PhysicalResourceId") or minted
    record(event, physical, is_signed(event["ResponseURL"]))
    if event["RequestType"] == "Create" and properties["ResponseStatus"] == "FAILED":
        answer(event, "FAILED", physical, properties["FailureReason"], {})
        return {}
    answer(event, "SUCCESS", physical, None, {"Echo": properties["Echo"]})
    return {}
"#;

/// One row: the names its estate is built under, the runtime its provider is declared for, the
/// text the resource carries, and the prefix the provider mints its own id under.
struct Row {
    case: &'static str,
    slug: &'static str,
    runtime: &'static str,
    /// The text the resource publishes through its answer's `Data`, read back through
    /// `Fn::GetAtt`.
    echo: &'static str,
    /// The `Reason` a `FAILED` answer states — read back off the resource's own event on the
    /// leg that fails, and carried but unused on the leg that succeeds.
    failure_reason: &'static str,
    /// The prefix the provider mints its `PhysicalResourceId` under, which is what `Ref` has to
    /// resolve to once the answer is adopted.
    id_prefix: &'static str,
}

/// The rows whose provider answers the create `SUCCESS`: the leg that completes, is read back
/// through `Ref` and `Fn::GetAtt`, and then comes down again.
const SUCCEEDING_ROWS: &[Row] = &[
    Row {
        case: "a provider answering SUCCESS with a minted id and an echoed value",
        slug: "response-status-success",
        runtime: "python3.12",
        echo: "v1",
        failure_reason: "unused on this leg",
        id_prefix: "sim2real-xsvc-cr-",
    },
    // The same leg with text a form body and an XML envelope both have to carry unharmed, under
    // an id prefix of another shape and on another release of the same runtime family: what the
    // stack publishes is the provider's answer, whatever that answer says.
    Row {
        case: "a provider answering SUCCESS with punctuation and a multi-byte character",
        slug: "response-status-success-text",
        runtime: "python3.11",
        echo: "an echoed value, with spaces & a ✓",
        failure_reason: "unused on this leg",
        id_prefix: "probe/cr-",
    },
];

/// The rows whose provider answers the create `FAILED`: the leg that rolls back.
const FAILING_ROWS: &[Row] = &[
    Row {
        case: "a provider answering FAILED with a reason of its own",
        slug: "response-status-failed",
        runtime: "python3.12",
        echo: "v1",
        failure_reason: "the responder refused this create",
        id_prefix: "sim2real-xsvc-cr-",
    },
    // The same leg with a reason carrying punctuation and a multi-byte character, on another
    // release of the same runtime family.
    Row {
        case: "a provider answering FAILED with a reason carrying punctuation",
        slug: "response-status-failed-text",
        runtime: "python3.11",
        echo: "v2",
        failure_reason: "the responder refused: no capacity, sorry ✗",
        id_prefix: "probe/cr-",
    },
];

/// The names one row's resources carry, computed from its slug so no two rows share one.
fn stack_name(row: &Row) -> String {
    format!("{}-stack", row.slug)
}
/// See [`stack_name`].
fn recorder_queue(row: &Row) -> String {
    format!("{}-recorder", row.slug)
}
/// See [`stack_name`].
fn partial_queue(row: &Row) -> String {
    format!("{}-partial", row.slug)
}
/// See [`stack_name`].
fn responder(row: &Row) -> String {
    format!("{}-responder", row.slug)
}

/// A router carrying CloudFormation and the three services this estate lives in, all on ONE
/// engine — the shape `core/router/src/lib.rs` mounts every service in.
///
/// Its own router rather than the shared harness's, for the reason
/// `declared_topic_policy_decides_the_alarm_action.rs` records: mounting Amazon SQS for every
/// suite of this target would change what the accounts those suites build hold.
fn estate_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// The recorder queue, created through Amazon SQS's own `CreateQueue` OUTSIDE any stack so the
/// records the provider writes for a stack's DELETION are still readable once that stack is
/// gone; answers the url SQS minted for it.
async fn given_recorder_queue(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (code, created) = sqs(router, "CreateQueue", &json!({"QueueName": name})).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateQueue({name:?}) to be accepted, got {code} with {created}"
    );
    created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected CreateQueue to report a QueueUrl, got {created}")
        })
        .to_string()
}

/// The template one row deploys: the queue the create makes first, the execution role the
/// provider assumes with the grant its own calls to the recorder queue need, the provider
/// itself carrying the row's inline source and the recorder queue's name in its environment,
/// and the custom resource that provider backs — declared after the queue, which is what gives
/// a rollback of this create something to remove. The outputs publish what `Ref` and
/// `Fn::GetAtt` resolve to for the custom resource.
///
/// ONE template for both legs: a row's `ResponseStatus` property is the only thing that
/// differs, exactly as it is the only thing that differs between the two legs of the rule.
fn template(row: &Row) -> String {
    let grant = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            // The provider addresses the recorder queue by name and writes one record per
            // request. That queue is NOT this stack's, so the grant names the actions rather
            // than a resource of a template that does not declare it.
            "Action": ["sqs:GetQueueUrl", "sqs:SendMessage"],
            "Resource": "*",
        }],
    });
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a Lambda-backed custom resource whose provider answers every request",
        "Resources": {
            PARTIAL_QUEUE: {
                "Type": "AWS::SQS::Queue",
                "Properties": {"QueueName": partial_queue(row)},
            },
            RESPONDER_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "record-every-request",
                        "PolicyDocument": grant,
                    }],
                },
            },
            RESPONDER: {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": responder(row),
                    "Runtime": row.runtime,
                    "Handler": HANDLER,
                    "Role": {"Fn::GetAtt": [RESPONDER_ROLE, "Arn"]},
                    "Code": {"ZipFile": RESPONDER_SOURCE},
                    "Environment": {
                        "Variables": {RECORDER_QUEUE_VARIABLE: recorder_queue(row)},
                    },
                },
            },
            RECORDED: {
                "Type": "AWS::CloudFormation::CustomResource",
                "DependsOn": [PARTIAL_QUEUE],
                "Properties": {
                    "ServiceToken": {"Fn::GetAtt": [RESPONDER, "Arn"]},
                    "Echo": row.echo,
                    "ResponseStatus": response_status(row),
                    "FailureReason": row.failure_reason,
                    "IdPrefix": row.id_prefix,
                },
            },
        },
        "Outputs": {
            "EchoedByCustomResource": {"Value": {"Fn::GetAtt": [RECORDED, "Echo"]}},
            "CustomResourcePhysicalId": {"Value": {"Ref": RECORDED}},
        },
    })
    .to_string()
}

/// Which leg a row is: the `Status` its provider answers the create with, read off the table
/// the row belongs to.
fn response_status(row: &Row) -> &'static str {
    match FAILING_ROWS.iter().any(|failing| failing.slug == row.slug) {
        true => custom_resource::FAILED,
        false => custom_resource::SUCCESS,
    }
}

/// One record the deployed provider wrote for a request it was invoked with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Invoked {
    request_type: String,
    logical_resource_id: String,
    /// The `PhysicalResourceId` the REQUEST carried, empty where it carried none — which is
    /// what a `Create` carries, the resource not existing yet.
    carried_physical_resource_id: String,
    /// The `PhysicalResourceId` the provider ANSWERED with.
    answered_physical_resource_id: String,
    /// Whether the `ResponseURL` the request published carried a pre-signing query, as the
    /// provider itself read it.
    response_url_signed: bool,
}

/// The provider's records waiting on the recorder queue at `url` right now, taken off it so no
/// later read counts one twice.
async fn drained(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Invoked> {
    let (code, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected ReceiveMessage to answer, got {code} with {received}"
    );
    let mut records = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        let body = message["Body"].as_str().unwrap_or_default();
        let document: Value = serde_json::from_str(body).unwrap_or_else(|error| {
            panic!("case {case:?}: the record is not the provider's document ({error}): {body}")
        });
        records.push(Invoked {
            request_type: text(&document, "RequestType"),
            logical_resource_id: text(&document, "LogicalResourceId"),
            carried_physical_resource_id: text(&document, "CarriedPhysicalResourceId"),
            answered_physical_resource_id: text(&document, "AnsweredPhysicalResourceId"),
            response_url_signed: document["ResponseUrlSigned"].as_bool().unwrap_or(false),
        });
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            let (code, deleted) = sqs(
                router,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": handle}),
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: expected DeleteMessage to answer, got {code} with {deleted}"
            );
        }
    }
    records
}

/// One text member of the provider's own record.
fn text(document: &Value, member: &str) -> String {
    document[member].as_str().unwrap_or_default().to_string()
}

/// Look at the recorder queue until the provider has recorded `wanted` requests or the deadline
/// passes, reading it at least once — so a row asserting about these records has really waited
/// for the CONDITION rather than for a span of the clock.
async fn invocations_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: usize,
) -> Vec<Invoked> {
    let deadline = Instant::now() + BUDGET;
    let mut held = drained(router, case, url).await;
    while held.len() < wanted && Instant::now() < deadline {
        tokio::time::sleep(LOOK_AGAIN).await;
        held.extend(drained(router, case, url).await);
    }
    held
}

/// A stack's reported outputs, as the key/value map a client reads.
fn outputs_of(xml: &str) -> std::collections::BTreeMap<String, String> {
    xml_texts(xml, "OutputKey")
        .into_iter()
        .zip(xml_texts(xml, "OutputValue"))
        .collect()
}

#[tokio::test]
async fn a_success_answer_completes_the_stack_and_the_same_provider_brings_it_down() {
    for row in SUCCEEDING_ROWS {
        let case = row.case;
        let router = estate_router();
        let stack = stack_name(row);
        let queue_url = given_recorder_queue(&router, case, &recorder_queue(row)).await;

        let (code, created) =
            create_stack(&router, &stack, &template(row), &acknowledging_iam(&[])).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {code} with {created}"
        );
        let stack_id = xml_text(&created, "StackId").unwrap_or_else(|| {
            panic!("case {case:?}: expected CreateStack to report a StackId, got {created}")
        });

        // The create SETTLES: the stack leaves `CREATE_IN_PROGRESS` once the provider has
        // answered, rather than waiting for an answer nobody was asked for.
        let settled = settled_stack_status(case, &router, REGION, &stack).await;
        assert_eq!(
            settled, status::CREATE_COMPLETE,
            "case {case:?}: expected the stack to complete on its provider's answer, got \
             {settled:?}"
        );

        // The provider's answer IS the resource: the id it minted is what `Ref` resolves to and
        // the `Data` it published is what `Fn::GetAtt` resolves against.
        let (code, described) =
            call(&router, "DescribeStacks", &[member("StackName", &stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected DescribeStacks to answer, got {code} with {described}"
        );
        let outputs = outputs_of(&described);
        let minted = outputs
            .get("CustomResourcePhysicalId")
            .cloned()
            .unwrap_or_default();
        assert!(
            minted.starts_with(row.id_prefix) && minted.len() > row.id_prefix.len(),
            "case {case:?}: expected Ref to resolve to the id the provider minted under \
             {:?}, got {minted:?}",
            row.id_prefix
        );
        assert_eq!(
            outputs.get("EchoedByCustomResource").map(String::as_str),
            Some(row.echo),
            "case {case:?}: expected Fn::GetAtt to resolve to the Data the provider answered, \
             got {outputs:?}"
        );

        // ...and the provider's own record says it was really invoked with the `Create`, at a
        // callback this emulator had PRE-SIGNED.
        let on_create = invocations_until(&router, case, &queue_url, 1).await;
        assert_eq!(
            on_create,
            vec![Invoked {
                request_type: custom_resource::request_type::CREATE.to_string(),
                logical_resource_id: RECORDED.to_string(),
                carried_physical_resource_id: String::new(),
                answered_physical_resource_id: minted.clone(),
                response_url_signed: true,
            }],
            "case {case:?}: expected the provider to have been invoked once, with the Create at \
             a pre-signed ResponseURL, got {on_create:?}"
        );

        // ...and now the stack comes DOWN, which asks the SAME provider to delete the id it
        // minted.
        let (code, deleted) = call(&router, "DeleteStack", &[member("StackName", &stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected DeleteStack to be accepted, got {code} with {deleted}"
        );
        let on_delete = invocations_until(&router, case, &queue_url, 1).await;
        assert_eq!(
            on_delete,
            vec![Invoked {
                request_type: custom_resource::request_type::DELETE.to_string(),
                logical_resource_id: RECORDED.to_string(),
                carried_physical_resource_id: minted.clone(),
                answered_physical_resource_id: minted.clone(),
                response_url_signed: true,
            }],
            "case {case:?}: expected the provider to have been sent the Delete carrying the id \
             it minted at the create, got {on_delete:?}"
        );
        let after = settled_stack_status(case, &router, REGION, &stack_id).await;
        assert_eq!(
            after, status::DELETE_COMPLETE,
            "case {case:?}: expected the deletion to complete on the provider's answer, got \
             {after:?}"
        );

        // ...and the NAME now resolves nothing: a deleted stack is addressable by its id alone.
        let (code, refused) = call(&router, "DescribeStacks", &[member("StackName", &stack)]).await;
        assert_eq!(
            code, 400,
            "case {case:?}: expected the deleted stack's name to be refused, got {code} with \
             {refused}"
        );
        assert_eq!(
            refusal(&refused),
            (
                "ValidationError".to_string(),
                format!("Stack with id {stack} does not exist")
            ),
            "case {case:?}: expected the service's wording for a name that resolves nothing, got \
             {refused}"
        );
    }
}

#[tokio::test]
async fn a_failed_answer_rolls_the_stack_back_and_removes_what_the_create_had_made() {
    for row in FAILING_ROWS {
        let case = row.case;
        let router = estate_router();
        let stack = stack_name(row);
        let queue_url = given_recorder_queue(&router, case, &recorder_queue(row)).await;

        let (code, created) =
            create_stack(&router, &stack, &template(row), &acknowledging_iam(&[])).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {code} with {created}"
        );

        // The provider's answer is what fails the resource, and the reason the stack reports for
        // it is the response status CloudFormation received with the message that answer carried.
        let reported = failed_resource_reason(
            case,
            &router,
            REGION,
            &stack,
            RECORDED,
            resource_status::CREATE_FAILED,
        )
        .await;
        let fixed = fixed_text_of_the_answered_failure(row.failure_reason);
        assert!(
            reported.starts_with(&fixed),
            "case {case:?}: expected the failed create to report {fixed:?}, got {reported:?}"
        );

        // ...and the rollback that failure owes SETTLES, rather than leaving the stack in
        // flight.
        let settled = settled_stack_status(case, &router, REGION, &stack).await;
        assert_eq!(
            settled, status::ROLLBACK_COMPLETE,
            "case {case:?}: expected the failed create to roll the stack back, got {settled:?}"
        );

        // ...and what the create had REALLY made before the custom resource is gone from the
        // service that owns it.
        let partial = partial_queue(row);
        let (code, located) = sqs(&router, "GetQueueUrl", &json!({"QueueName": partial})).await;
        assert_ne!(
            code, 200,
            "case {case:?}: expected the rollback to delete the queue {partial:?} the create had \
             made, got {code} with {located}"
        );

        // ...and the provider was really asked both times: the `Create` it answered `FAILED`,
        // and the rollback's own `Delete` of the id that answer NAMED.
        let invoked = invocations_until(&router, case, &queue_url, 2).await;
        let on_create = invoked
            .iter()
            .find(|record| record.request_type == custom_resource::request_type::CREATE)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the provider to have been sent the Create, got \
                     {invoked:?}"
                )
            })
            .clone();
        assert!(
            on_create.response_url_signed,
            "case {case:?}: expected the Create to carry a pre-signed ResponseURL, got \
             {on_create:?}"
        );
        assert!(
            on_create.answered_physical_resource_id.starts_with(row.id_prefix),
            "case {case:?}: expected the FAILED answer to name an id of its own, got \
             {on_create:?}"
        );
        assert!(
            invoked.iter().any(|record| {
                record.request_type == custom_resource::request_type::DELETE
                    && record.carried_physical_resource_id
                        == on_create.answered_physical_resource_id
            }),
            "case {case:?}: expected the rollback to ask the provider to delete the id its \
             FAILED answer named ({:?}), got {invoked:?}",
            on_create.answered_physical_resource_id
        );
    }
}
