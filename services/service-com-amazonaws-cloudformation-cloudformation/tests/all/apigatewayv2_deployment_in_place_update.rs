// SPDX-License-Identifier: CC0-1.0

//! An `UpdateStack` that re-declares an `AWS::ApiGatewayV2::Deployment` the stack already
//! has, end to end: the CloudFormation calls over its awsQuery wire, the deployment and the
//! stage read back over API Gateway v2's own `restJson1` wire.
//!
//! RULE: a property a deployment states differently for a resource the stack already holds is
//! applied to that resource through the owning service's own update call when that call takes
//! a member for it — the resource keeps the identity its service minted, that service really
//! holds the new value, and the stack operation reaches `UPDATE_COMPLETE` — while a property
//! the update call takes no member for is create-only, so such a declaration asks for a
//! DIFFERENT resource and the stack replaces it. For a deployment, `UpdateDeployment`
//! (`PATCH /v2/apis/{ApiId}/deployments/{DeploymentId}`) takes the `Description` alone, and
//! the api and the stage the deployment was released to are members of `CreateDeployment`
//! alone.
//!
//! Because the deployment keeps its `DeploymentId`, a stage pinned to it through
//! `Fn::GetAtt [Deployment, DeploymentId]` stays pinned to the deployment it was created
//! against, and that id is valid only on the api that minted it.
//!
//! The rows differ along what the rule generalises over: whether the create described the
//! deployment at all, whether the revision describes it, and the FORM of the value — a
//! string, the empty string and a value a template parameter supplies.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::apigateway;
use crate::stack_lifecycle::{call, create_stack, member, router, settled_stack, xml_text};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The template parameter the deployment's `Description` is taken from, which is how a stack
/// annotates a redeploy without re-writing its template.
const DESCRIPTION_PARAMETER: &str = "DeploymentDescription";

/// One row of the in-place update table.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The `Description` the create declares.
    created: &'static str,
    /// The `Description` the revision declares.
    revised: &'static str,
    /// What `GetDeployment` must report for the deployment once the revision is deployed —
    /// `None` for a deployment that must report no description at all, which is what API
    /// Gateway v2 reads a member stated EMPTY as a request for.
    expected: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a description the create declared, re-valued",
            stack: "apigwv2-deployment-inplace-described",
            created: "before",
            revised: "after",
            expected: Some("after"),
        },
        Row {
            case: "a description the create left empty, then stated",
            stack: "apigwv2-deployment-inplace-added",
            created: "",
            revised: "added by the revision",
            expected: Some("added by the revision"),
        },
        Row {
            case: "a description emptied, which that service reads as a clear",
            stack: "apigwv2-deployment-inplace-emptied",
            created: "to be emptied",
            revised: "",
            expected: None,
        },
    ]
}

/// A WEBSOCKET api, a `MOCK` integration, a `$default` route wired to it, a deployment whose
/// `Description` is a template parameter, and a stage pinned to that deployment through
/// `Fn::GetAtt`.
///
/// A WebSocket api serves a frame only through the target of the route that matched it, so a
/// deployment of one is refused while any of its routes names no target: the route is wired to
/// the integration the same template declares.
fn template() -> String {
    json!({
        "Parameters": {
            DESCRIPTION_PARAMETER: { "Type": "String", "Default": "" },
        },
        "Resources": {
            "Api": {
                "Type": "AWS::ApiGatewayV2::Api",
                "Properties": {
                    "Name": "apigwv2-deployment-inplace-api",
                    "ProtocolType": "WEBSOCKET",
                    "RouteSelectionExpression": "$request.body.action",
                },
            },
            "Integ": {
                "Type": "AWS::ApiGatewayV2::Integration",
                "Properties": {
                    "ApiId": { "Ref": "Api" },
                    "IntegrationType": "MOCK",
                },
            },
            "Route": {
                "Type": "AWS::ApiGatewayV2::Route",
                "Properties": {
                    "ApiId": { "Ref": "Api" },
                    "RouteKey": "$default",
                    "Target": { "Fn::Join": ["/", ["integrations", { "Ref": "Integ" }]] },
                },
            },
            "Snapshot": {
                "Type": "AWS::ApiGatewayV2::Deployment",
                "DependsOn": "Route",
                "Properties": {
                    "ApiId": { "Ref": "Api" },
                    "Description": { "Ref": DESCRIPTION_PARAMETER },
                },
            },
            "Stage": {
                "Type": "AWS::ApiGatewayV2::Stage",
                "Properties": {
                    "ApiId": { "Ref": "Api" },
                    "StageName": "prod",
                    "DeploymentId": { "Fn::GetAtt": ["Snapshot", "DeploymentId"] },
                },
            },
        },
        "Outputs": {
            "Deployment": { "Value": { "Ref": "Snapshot" } },
        },
    })
    .to_string()
}

/// The `StackStatus` and `StackStatusReason` a stack settled on.
async fn settled(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let described = settled_stack(router, case, stack).await;
    (
        xml_text(&described, "StackStatus").unwrap_or_default(),
        xml_text(&described, "StackStatusReason").unwrap_or_default(),
    )
}

/// The `PhysicalResourceId` the stack publishes for one of its logical resources.
async fn published_id(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let (code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical_id),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStackResource({logical_id}) to answer 200, got {code} \
         {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// `GetDeployment` (`GET /v2/apis/{ApiId}/deployments/{DeploymentId}`): the deployment API
/// Gateway v2 really holds.
async fn held_deployment(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    deployment_id: &str,
) -> Value {
    let (code, document) = apigateway(
        router,
        "GET",
        &format!("/v2/apis/{api_id}/deployments/{deployment_id}"),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected GetDeployment to answer 200, got {code} with {document}"
    );
    document
}

/// The parameter member a stack operation states the description with.
fn description_parameter(value: &str) -> Vec<(String, String)> {
    vec![
        member("Parameters.member.1.ParameterKey", DESCRIPTION_PARAMETER),
        member("Parameters.member.1.ParameterValue", value),
    ]
}

#[tokio::test]
async fn a_revised_deployment_description_is_applied_to_the_deployment_the_stack_holds() {
    for row in rows() {
        let router = router();
        let (code, body) = create_stack(
            &router,
            row.stack,
            &template(),
            &description_parameter(row.created),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {:?}: expected CreateStack to succeed, got {code} {body}",
            row.case
        );
        let (reported, reason) = settled(&router, row.case, row.stack).await;
        assert_eq!(
            reported,
            status::CREATE_COMPLETE,
            "case {:?}: expected the create to complete, got {reported:?} ({reason:?})",
            row.case
        );
        let api_id = published_id(&router, row.case, row.stack, "Api").await;
        let deployment_before = published_id(&router, row.case, row.stack, "Snapshot").await;
        let stage_before = held_stage(&router, row.case, &api_id).await;

        // The revision changes NOTHING but the parameter the deployment's description is
        // taken from, with the template the stack already carries.
        let mut members = vec![
            member("StackName", row.stack),
            member("UsePreviousTemplate", "true"),
        ];
        members.extend(description_parameter(row.revised));
        let (code, body) = call(&router, "UpdateStack", &members).await;
        assert_eq!(
            code, 200,
            "case {:?}: expected UpdateStack to succeed, got {code} {body}",
            row.case
        );
        let (reported, reason) = settled(&router, row.case, row.stack).await;
        assert_eq!(
            reported,
            status::UPDATE_COMPLETE,
            "case {:?}: expected the update to complete, got {reported:?} ({reason:?})",
            row.case
        );

        // The deployment was updated IN PLACE: it keeps the id API Gateway v2 minted for it,
        // which is what `Ref` and the `DeploymentId` attribute both report.
        let deployment_after = published_id(&router, row.case, row.stack, "Snapshot").await;
        assert_eq!(
            deployment_after, deployment_before,
            "case {:?}: expected the deployment to keep the identity it was created with, got \
             {deployment_after:?}",
            row.case
        );

        // ...and that service really holds the revised description.
        let held = held_deployment(&router, row.case, &api_id, &deployment_after).await;
        assert_eq!(
            held.get("description").and_then(Value::as_str),
            row.expected,
            "case {:?}: expected API Gateway v2 to hold the revised description, got {held}",
            row.case
        );

        // ...and the stage pinned to it is still pinned to it, serving the same snapshot.
        let stage_after = held_stage(&router, row.case, &api_id).await;
        assert_eq!(
            stage_after.get("deploymentId").and_then(Value::as_str),
            Some(deployment_after.as_str()),
            "case {:?}: expected the stage to stay pinned to the deployment, got {stage_after}",
            row.case
        );
        assert_eq!(
            stage_before.get("deploymentId"),
            stage_after.get("deploymentId"),
            "case {:?}: expected the pinned deployment to be the one the create released, got \
             {stage_after}",
            row.case
        );

        // ...and the api holds exactly the ONE deployment the stack created: an in-place
        // update released no second snapshot.
        let (code, listed) =
            apigateway(&router, "GET", &format!("/v2/apis/{api_id}/deployments")).await;
        assert_eq!(
            code, 200,
            "case {:?}: expected GetDeployments to answer 200, got {code} with {listed}",
            row.case
        );
        let ids: Vec<&str> = listed
            .get("items")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("deploymentId").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            ids,
            vec![deployment_after.as_str()],
            "case {:?}: expected the api to hold exactly the deployment the stack created, got \
             {listed}",
            row.case
        );
    }
}

/// `GetStage` (`GET /v2/apis/{ApiId}/stages/prod`): the stage the template pins to the
/// deployment.
async fn held_stage(router: &MultiServiceRouter, case: &str, api_id: &str) -> Value {
    let (code, document) =
        apigateway(router, "GET", &format!("/v2/apis/{api_id}/stages/prod")).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected GetStage to answer 200, got {code} with {document}"
    );
    document
}

#[tokio::test]
async fn a_deployment_id_is_valid_only_on_the_api_that_minted_it() {
    // The other half of the pinning rule: the id the stack publishes for its deployment names
    // a deployment of ONE api, so a `CreateStage` on another api naming it is refused and no
    // stage is created there.
    let case = "a deployment id carried to another api";
    let stack = "apigwv2-deployment-elsewhere";
    let router = router();

    let (code, body) = create_stack(&router, stack, &template(), &description_parameter("the first cut"))
        .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateStack to succeed, got {code} {body}"
    );
    let (reported, reason) = settled(&router, case, stack).await;
    assert_eq!(
        reported,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the create to complete, got {reported:?} ({reason:?})"
    );
    let deployment_id = published_id(&router, case, stack, "Snapshot").await;

    // Another api, created through that service's own wire, which has never seen that id.
    let (code, created) = crate::apigateway_vpc_link_resources::apigateway_with_body(
        &router,
        "POST",
        "/v2/apis",
        Some(&json!({
            "name": "apigwv2-deployment-elsewhere-api",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        })),
    )
    .await;
    assert_eq!(
        code, 201,
        "case {case:?}: expected CreateApi to answer 201, got {code} with {created}"
    );
    let other_api = created
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let (code, refused) = crate::apigateway_vpc_link_resources::apigateway_with_body(
        &router,
        "POST",
        &format!("/v2/apis/{other_api}/stages"),
        Some(&json!({ "stageName": "prod", "deploymentId": deployment_id })),
    )
    .await;
    assert!(
        (400..500).contains(&code),
        "case {case:?}: expected CreateStage elsewhere to be refused, got {code} with {refused}"
    );

    // ...and nothing was created there: the api holds no stage at all.
    let (code, listed) = apigateway(&router, "GET", &format!("/v2/apis/{other_api}/stages")).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected GetStages to answer 200, got {code} with {listed}"
    );
    let stages = listed
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        stages, 0,
        "case {case:?}: expected the other api to hold no stage, got {listed}"
    );
}
