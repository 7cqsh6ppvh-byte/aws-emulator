// SPDX-License-Identifier: CC0-1.0

//! The ASSEMBLED emulator serves a CloudFormation stack that declares an `AWS::Omics::RunGroup`:
//! the run group is created in AWS HealthOmics' own control plane, the stack publishes the
//! identity that service minted, and deleting the stack takes the group away.
//!
//! The rule under test: **a resource type AWS publishes is one a template may declare, and a
//! declaration of it is deployed by calling the service that OWNS the type — so what the stack
//! publishes is what that service answered, and never the `Template format error: Unrecognized
//! resource types` a type CloudFormation does not know is refused with.**
//!
//! This suite is the ROUTER's smoke test of that pairing: it stands the two crates up the way
//! `core/router/src/lib.rs` mounts them and drives one group through its whole life. The TABLES
//! that span the rule — which of the four caps a declaration states, each cap at both ends of
//! the range its member publishes, the published return values, both template spellings, the
//! declared and propagated tags, a changed declaration, and the refusal the owning service
//! answers for a cap outside that range — live in the CloudFormation crate's own suite
//! (`services/service-com-amazonaws-cloudformation-cloudformation/tests/all/\
//! omics_run_group_provisioning.rs`), whose harness mounts AWS HealthOmics beside CloudFormation
//! on one engine.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{form_encode, opt_element, outputs_of};

/// The region every request here is signed for, and so the region the stack's resources belong
/// to.
const REGION: &str = "us-east-1";

/// How long the suite is willing to wait for a stack operation to settle, and how often it looks
/// again. Generous: the stack's own clock-owed transition has to come due, and the suite waits
/// for the CONDITION (the stack's status, the group's existence) rather than for a fixed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with, which
/// is what the defect this suite pins answered for a type AWS publishes.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The resource type under test.
const RUN_GROUP: &str = "AWS::Omics::RunGroup";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_omics_omics::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// `GetRunGroup` over AWS HealthOmics' own restJson1 wire (`GET /runGroup/{id}`) — that service's
/// own read of one run group.
async fn get_run_group(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/runGroup/{id}"))
        .header("host", format!("omics.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("omics"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// The `DescribeStacks` body once the stack rests in a status that is not in progress, or the
/// last one read when the deadline passes. Waits for the CONDITION, looking again until the stack
/// has settled.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let settled = opt_element(&body, "StackStatus")
            .is_some_and(|stack_status| !stack_status.ends_with("_IN_PROGRESS"));
        if settled || std::time::Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

#[tokio::test]
async fn the_assembled_emulator_deploys_a_run_group_and_takes_it_away_with_the_stack() {
    let router = build_router();
    let case = "one capped run group through the assembled router";
    let stack_name = "omics-run-group-router";
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Group": {
                "Type": RUN_GROUP,
                "Properties": {
                    "Name": "router-group",
                    "MaxCpus": 5,
                    "MaxDuration": 60,
                    "MaxRuns": 2,
                }
            }
        },
        "Outputs": {
            "GroupRef": {"Value": {"Ref": "Group"}},
            "GroupId": {"Value": {"Fn::GetAtt": ["Group", "Id"]}},
            "GroupArn": {"Value": {"Fn::GetAtt": ["Group", "Arn"]}}
        }
    })
    .to_string();

    let (status, created) = cloudformation(
        &router,
        "CreateStack",
        &[("StackName", stack_name), ("TemplateBody", &template)],
    )
    .await;
    assert!(
        !created.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected the type to be recognised, got {created}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — an {RUN_GROUP} is a type a template \
         may declare — got {status} with body {created}"
    );

    let body = settled_stack(&router, case, stack_name).await;
    assert_eq!(
        opt_element(&body, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the create to complete, got {body}"
    );
    let outputs = outputs_of(&body);
    let published = outputs
        .get("GroupRef")
        .unwrap_or_else(|| panic!("case {case:?}: no GroupRef output in {body}"))
        .clone();
    assert_eq!(
        outputs.get("GroupId"),
        Some(&published),
        "case {case:?}: expected the published Id to be what Ref returned, got {outputs:?}"
    );

    // The group the stack claims to have created is a group AWS HealthOmics holds, under the
    // identity the stack published.
    let (status, group) = get_run_group(&router, &published).await;
    assert_eq!(
        (
            status,
            group.get("name").and_then(Value::as_str),
            group.get("maxCpus").and_then(Value::as_i64),
            group.get("maxDuration").and_then(Value::as_i64),
            group.get("maxRuns").and_then(Value::as_i64),
        ),
        (200, Some("router-group"), Some(5), Some(60), Some(2)),
        "case {case:?}: expected AWS HealthOmics to report the group the stack created, got \
         {status} with {group}"
    );
    assert_eq!(
        outputs.get("GroupArn").map(String::as_str),
        group.get("arn").and_then(Value::as_str),
        "case {case:?}: expected the published Arn to be the one that service reports, got \
         {outputs:?} and {group}"
    );

    let (status, deleted) =
        cloudformation(&router, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
    );

    // ...and it is gone with the stack, which is what makes a stack's resources the stack's own
    // rather than leftovers. Waits for the CONDITION, under the same generous deadline.
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, answered) = get_run_group(&router, &published).await;
        if status == 404 {
            assert_eq!(
                answered.get("__type").and_then(Value::as_str),
                Some("ResourceNotFoundException"),
                "case {case:?}: expected that service's own not-found refusal, got {answered}"
            );
            assert_eq!(
                answered.get("message").and_then(Value::as_str),
                Some(format!("Run group {published} not found").as_str()),
                "case {case:?}: expected that service's own wording, got {answered}"
            );
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the run group {published:?} to be released with the stack, \
             it is still held: {answered}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}
