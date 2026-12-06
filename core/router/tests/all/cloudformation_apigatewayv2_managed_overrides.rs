// SPDX-License-Identifier: CC0-1.0

//! What an `AWS::ApiGatewayV2::ApiGatewayManagedOverrides` a CloudFormation stack declares
//! does to the resources API Gateway v2 MANAGES for an api — and what removing it leaves
//! behind.
//!
//! The rule under test:
//!
//! > **The overrides a template declares for an api's API Gateway-managed resources are
//! > written onto those resources through each one's own patch, so the api really serves what
//! > the template configured: the stage, route and integration quick create made — the ones
//! > that service reports `apiGatewayManaged` for — carry the declared members, and the
//! > resource publishes the api it configures as its identity. The resource owns nothing of
//! > its own, so REMOVING it from the template reverts nothing: the api goes on serving what
//! > the override put there.**
//!
//! Two crates have to agree for that to hold (CloudFormation makes the patches, API Gateway v2
//! owns the managed resources and reports them), so the suite lives here rather than in either
//! of them.
//!
//! The rows differ along what the rule generalises over: WHICH kind of managed resource the
//! declaration overrides (the stage, the route, the integration), which members it states for
//! each (a scalar, a boolean, a map of the caller's own keys), and whether the api HAS a
//! managed resource of that kind at all — an api quick create never ran for has none, and an
//! override declared for it is refused rather than reported applied. Every expected value is
//! computed from what the template declares or read from the owning service, never from the
//! answer being checked.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::{
    apigatewayv2, cloudformation, create_stack, describe_stack, member,
};
use crate::cloudformation_provisions_stack_resources::{outputs_of, xml_text, xml_texts};

/// The statuses a stack that created, then updated, everything it declared reports, and the
/// one a stack whose resource was refused settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The backend quick create points the api it makes at: an HTTP upstream, which is one of the
/// two forms `CreateApi$Target` takes.
const QUICK_CREATE_TARGET: &str = "https://items.example.com/items";

/// The members the declaration overrides each managed resource with, stated once so every
/// assertion reads the same values the template declared.
const STAGE_DESCRIPTION: &str = "the managed stage, configured by the template";
const STAGE_VARIABLE: (&str, &str) = ("Backend", "primary");
const THROTTLED_ROUTE_KEY: &str = "$default";
const ROUTE_OPERATION_NAME: &str = "catchAll";
const INTEGRATION_DESCRIPTION: &str = "the managed integration, configured by the template";
const INTEGRATION_TIMEOUT: u64 = 20_000;

/// How often the deploy asks the stack whether it has settled, and how long it goes on
/// asking. The wait is on the CONDITION — the stack reporting a settled status — and the
/// deadline is only there so the wait terminates; nothing here is timed.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// The emulator as it is ASSEMBLED, on one engine: CloudFormation makes the patches and API
/// Gateway v2 owns the managed resources they are written onto.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: a call carries a credential scope so the
    // router can name the target service, and the signature itself is never checked.
    router.set_request_authentication(false);
    router
}

/// The overrides the template declares, as its `Properties` state them.
fn declared_overrides() -> Value {
    json!({
        "ApiId": { "Ref": "Api" },
        "Stage": {
            "Description": STAGE_DESCRIPTION,
            "AutoDeploy": true,
            "StageVariables": { STAGE_VARIABLE.0: STAGE_VARIABLE.1 },
            "RouteSettings": { THROTTLED_ROUTE_KEY: { "ThrottlingRateLimit": 5 } }
        },
        "Route": { "OperationName": ROUTE_OPERATION_NAME },
        "Integration": {
            "Description": INTEGRATION_DESCRIPTION,
            "TimeoutInMillis": INTEGRATION_TIMEOUT
        }
    })
}

/// The template a stack is created from: one QUICK-CREATE HTTP api — which is what makes API
/// Gateway manage a stage, a route and an integration for it — and, when `overrides` says so,
/// the override resource for them, publishing the api it configures as its own identity.
fn template(name: &str, protocol: &str, overrides: bool) -> String {
    let mut resources = json!({
        "Api": {
            "Type": "AWS::ApiGatewayV2::Api",
            "Properties": {
                "Name": name,
                "ProtocolType": protocol,
                "Target": QUICK_CREATE_TARGET
            }
        }
    });
    let mut outputs = json!({ "ApiId": { "Value": { "Ref": "Api" } } });
    if overrides {
        resources["Overrides"] = json!({
            "Type": "AWS::ApiGatewayV2::ApiGatewayManagedOverrides",
            "Properties": declared_overrides()
        });
        outputs["OverridesRef"] = json!({ "Value": { "Ref": "Overrides" } });
        outputs["OverridesId"] = json!({ "Value": { "Fn::GetAtt": ["Overrides", "Id"] } });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": outputs
    })
    .to_string()
}

/// A WEBSOCKET api's template, for which quick create never runs: the protocol has none, so
/// that api has no API Gateway-managed stage at all.
fn websocket_template(name: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Api": {
                "Type": "AWS::ApiGatewayV2::Api",
                "Properties": {
                    "Name": name,
                    "ProtocolType": "WEBSOCKET",
                    "RouteSelectionExpression": "$request.body.action"
                }
            },
            "Overrides": {
                "Type": "AWS::ApiGatewayV2::ApiGatewayManagedOverrides",
                "Properties": {
                    "ApiId": { "Ref": "Api" },
                    "Stage": { "Description": STAGE_DESCRIPTION }
                }
            }
        }
    })
    .to_string()
}

/// Poll `stack` until it reports a status that is not in progress, and answer that status with
/// the `DescribeStacks` body it was reported in.
async fn settled(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let body = describe_stack(router, case, stack).await;
        let status = xml_text(&body, "StackStatus").unwrap_or_default();
        if !status.ends_with("_IN_PROGRESS") || Instant::now() >= giving_up_at {
            return (status, body);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every reason the stack's own events carry, which is what names a resource that was refused
/// and the refusal it answered.
async fn failure_reasons(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, body) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    xml_texts(&body, "ResourceStatusReason")
}

/// The one record of `collection` API Gateway v2 reports as its own MANAGED resource of that
/// kind for `api_id` — the stage, route or integration quick create made.
async fn managed(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    collection: &str,
) -> Value {
    let (status, listed) = apigatewayv2(
        router,
        "GET",
        &format!("/v2/apis/{api_id}/{collection}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 listing the {collection} of {api_id:?}, got {status} \
         {listed}"
    );
    listed["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("apiGatewayManaged").and_then(Value::as_bool) == Some(true))
        })
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected an API Gateway-managed {collection} entry in {listed}")
        })
}

/// Assert that each managed resource of `api_id` carries what the declaration overrode it
/// with — the whole contract, so the same reading serves the deploy and the re-read after the
/// override resource is gone.
async fn assert_overrides_in_force(router: &MultiServiceRouter, case: &str, api_id: &str) {
    let stage = managed(router, case, api_id, "stages").await;
    assert_eq!(
        member(case, &stage, "description"),
        STAGE_DESCRIPTION,
        "case {case:?}: expected the managed stage to carry the declared Description, got \
         {stage}"
    );
    assert_eq!(
        stage.get("autoDeploy").and_then(Value::as_bool),
        Some(true),
        "case {case:?}: expected the managed stage to carry the declared AutoDeploy, got \
         {stage}"
    );
    assert_eq!(
        stage
            .get("stageVariables")
            .and_then(|variables| variables.get(STAGE_VARIABLE.0))
            .and_then(Value::as_str),
        Some(STAGE_VARIABLE.1),
        "case {case:?}: expected the managed stage to carry the declared stage variable under \
         the key the template spelled, got {stage}"
    );
    assert_eq!(
        stage
            .get("routeSettings")
            .and_then(|settings| settings.get(THROTTLED_ROUTE_KEY))
            .and_then(|settings| settings.get("throttlingRateLimit"))
            .and_then(Value::as_f64),
        Some(5.0),
        "case {case:?}: expected the managed stage to carry the declared route settings under \
         the route key the template spelled, got {stage}"
    );

    let route = managed(router, case, api_id, "routes").await;
    assert_eq!(
        member(case, &route, "operationName"),
        ROUTE_OPERATION_NAME,
        "case {case:?}: expected the managed route to carry the declared OperationName, got \
         {route}"
    );

    let integration = managed(router, case, api_id, "integrations").await;
    assert_eq!(
        member(case, &integration, "description"),
        INTEGRATION_DESCRIPTION,
        "case {case:?}: expected the managed integration to carry the declared Description, \
         got {integration}"
    );
    assert_eq!(
        integration.get("timeoutInMillis").and_then(Value::as_u64),
        Some(INTEGRATION_TIMEOUT),
        "case {case:?}: expected the managed integration to carry the declared TimeoutInMillis, \
         got {integration}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn declared_overrides_reach_the_managed_resources_and_outlive_the_resource() {
    let case = "an override of every managed resource of a quick-create api";
    let router = emulator();
    let stack = "cfn-apigwv2-managed-overrides";
    create_stack(&router, case, stack, &template(stack, "HTTP", true)).await;
    let (status, described) = settled(&router, case, stack).await;
    assert_eq!(
        status,
        CREATE_COMPLETE,
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {status:?} with \
         resource failures {:?}",
        failure_reasons(&router, stack).await
    );
    let outputs = outputs_of(&described);
    let published = |name: &str| {
        outputs
            .get(name)
            .unwrap_or_else(|| panic!("case {case:?}: no {name} output in {outputs:?}"))
            .clone()
    };
    let api_id = published("ApiId");

    // The resource owns no resource of its own, so what it publishes as its identity is the
    // api it configures — which is what `Ref` resolves to and what its `Id` reads.
    assert_eq!(
        published("OverridesRef"),
        api_id,
        "case {case:?}: expected Ref to resolve to the api the overrides configure, got \
         {outputs:?}"
    );
    assert_eq!(
        published("OverridesId"),
        api_id,
        "case {case:?}: expected the published Id to be the api the overrides configure, got \
         {outputs:?}"
    );

    // Every managed resource carries what the declaration overrode it with.
    assert_overrides_in_force(&router, case, &api_id).await;

    // The revision declares the api ALONE: the override resource is removed, which asks
    // nothing of API Gateway v2 — so the api goes on serving exactly what the override put
    // there.
    let (status, body) = cloudformation(
        &router,
        "UpdateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &template(stack, "HTTP", false)),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
    );
    let (status, _) = settled(&router, case, stack).await;
    assert_eq!(
        status,
        UPDATE_COMPLETE,
        "case {case:?}: expected the update to reach {UPDATE_COMPLETE}, got {status:?} with \
         resource failures {:?}",
        failure_reasons(&router, stack).await
    );
    assert_overrides_in_force(&router, "the same overrides after the resource is removed", &api_id)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_override_for_an_api_with_no_managed_resource_of_that_kind_is_refused() {
    // Quick create is the only thing that makes API Gateway manage a stage, and it runs for
    // one protocol alone — so a WEBSOCKET api has no managed stage for an override to be
    // written onto, and the resource fails rather than being reported applied.
    let case = "a stage override for an api with no managed stage";
    let router = emulator();
    let stack = "cfn-apigwv2-managed-overrides-unmanaged";
    create_stack(&router, case, stack, &websocket_template(stack)).await;
    let (status, _) = settled(&router, case, stack).await;
    assert_eq!(
        status, ROLLBACK_COMPLETE,
        "case {case:?}: expected the stack to roll back to {ROLLBACK_COMPLETE}, got {status:?}"
    );
    let reasons = failure_reasons(&router, stack).await;
    assert!(
        reasons
            .iter()
            .any(|reason| reason.contains("no API Gateway-managed stage")),
        "case {case:?}: expected a resource failure naming the managed resource the override \
         had nothing to be written onto, got {reasons:?}"
    );
}
