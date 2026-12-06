// SPDX-License-Identifier: CC0-1.0

//! Taking an `AWS::ApiGateway::UsagePlan` down, end to end over the awsQuery wire with Amazon
//! API Gateway mounted beside CloudFormation.
//!
//! RULE under test: **a resource whose owning service refuses to delete it while another record
//! is still associated with it is taken down with that association cleared first, so the stack's
//! teardown goes through.** A usage plan is such a resource: API Gateway refuses
//! `DeleteUsagePlan` while the plan still meters an api stage ("Cannot delete Usage Plan `<id>`
//! because there are API Stages associated with it"), so the plan's own delete takes the
//! `apiStages` off the plan it reads back from that service and then deletes it — which is what
//! lets a `DeleteStack` reach `DELETE_COMPLETE` and the rollback of a deployment a later
//! resource failed reach `ROLLBACK_COMPLETE`, with the plan gone from API Gateway either way.
//!
//! The rows differ along what the rule generalises over: HOW the teardown is reached (a
//! `DeleteStack` of a stack that deployed, and the rollback of a create a later resource failed)
//! and HOW MANY api stages the plan meters when it is taken down (one, two).
//!
//! Why it matters: a plan nothing can delete leaves the stack in a failed teardown
//! (`ROLLBACK_FAILED`, `DELETE_FAILED`) that blocks every later operation on it and needs manual
//! intervention, with the api, the stages and the plan left behind in API Gateway.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::{apigateway, member_text};
use crate::stack_lifecycle::{
    call, create_stack, member, output_value, resource_event_reason, router, settled_stack,
    xml_text,
};

/// The logical id the plan is declared under, and the one the resource whose create FAILS is.
const PLAN: &str = "Plan";
const FAILING: &str = "Bad";

/// A client certificate id no account holds, which `CreateStage` refuses: the resource whose
/// failed create is what makes the rollback row roll back.
const UNKNOWN_CLIENT_CERTIFICATE: &str = "zzzzzzzzzz";

/// How a row's stack is torn down.
#[derive(Debug, PartialEq, Eq)]
enum Teardown {
    /// The stack deploys, and a `DeleteStack` takes it down.
    Deleted,
    /// A later resource fails to create, so the create's own rollback takes down what it had
    /// already made.
    RolledBack,
}

/// One row: the stages the plan meters and how the stack is torn down.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The stages the template deploys, each metered by the plan.
    stages: &'static [&'static str],
    teardown: Teardown,
}

const ROWS: &[Row] = &[
    Row {
        case: "a deleted stack whose plan meters one stage",
        stack: "usage-plan-teardown-one",
        stages: &["prod"],
        teardown: Teardown::Deleted,
    },
    Row {
        case: "a deleted stack whose plan meters two stages",
        stack: "usage-plan-teardown-two",
        stages: &["prod", "beta"],
        teardown: Teardown::Deleted,
    },
    Row {
        case: "a rolled-back create whose plan meters one stage",
        stack: "usage-plan-rollback-one",
        stages: &["prod"],
        teardown: Teardown::RolledBack,
    },
    Row {
        case: "a rolled-back create whose plan meters two stages",
        stack: "usage-plan-rollback-two",
        stages: &["prod", "beta"],
        teardown: Teardown::RolledBack,
    },
];

/// The logical id of the stage serving `stage`.
fn stage_id(stage: &str) -> String {
    format!("Stage{}", stage.to_uppercase())
}

/// The template one row deploys: an api with a key-required method, a deployment of it, one
/// stage per metered stage, the usage plan over all of them and — for the rollback rows — a
/// stage API Gateway refuses to create.
fn template(row: &Row) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        "Api".to_string(),
        json!({
            "Type": "AWS::ApiGateway::RestApi",
            "Properties": { "Name": format!("{}-api", row.stack) }
        }),
    );
    resources.insert(
        "Items".to_string(),
        json!({
            "Type": "AWS::ApiGateway::Resource",
            "Properties": {
                "RestApiId": { "Ref": "Api" },
                "ParentId": { "Fn::GetAtt": ["Api", "RootResourceId"] },
                "PathPart": "ping"
            }
        }),
    );
    resources.insert(
        "Method".to_string(),
        json!({
            "Type": "AWS::ApiGateway::Method",
            "Properties": {
                "RestApiId": { "Ref": "Api" },
                "ResourceId": { "Ref": "Items" },
                "HttpMethod": "GET",
                "AuthorizationType": "NONE",
                "ApiKeyRequired": true,
                "Integration": {
                    "Type": "MOCK",
                    "RequestTemplates": { "application/json": "{\"statusCode\": 200}" }
                }
            }
        }),
    );
    resources.insert(
        "Deployment".to_string(),
        json!({
            "Type": "AWS::ApiGateway::Deployment",
            "DependsOn": ["Method"],
            "Properties": { "RestApiId": { "Ref": "Api" } }
        }),
    );
    let mut api_stages = Vec::new();
    for stage in row.stages {
        resources.insert(
            stage_id(stage),
            json!({
                "Type": "AWS::ApiGateway::Stage",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "DeploymentId": { "Ref": "Deployment" },
                    "StageName": stage
                }
            }),
        );
        api_stages.push(json!({
            "ApiId": { "Ref": "Api" },
            "Stage": { "Ref": stage_id(stage) }
        }));
    }
    resources.insert(
        PLAN.to_string(),
        json!({
            "Type": "AWS::ApiGateway::UsagePlan",
            "Properties": {
                "UsagePlanName": format!("{}-plan", row.stack),
                "ApiStages": Value::Array(api_stages)
            }
        }),
    );
    if row.teardown == Teardown::RolledBack {
        // One more stage of the same api, whose client certificate API Gateway holds no record
        // of: that create is refused, which fails the resource and rolls the create back —
        // taking down the plan the deployment had already made. It is declared AFTER the plan
        // so the plan is created first.
        resources.insert(
            FAILING.to_string(),
            json!({
                "Type": "AWS::ApiGateway::Stage",
                "DependsOn": [PLAN],
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "DeploymentId": { "Ref": "Deployment" },
                    "StageName": "doomed",
                    "ClientCertificateId": UNKNOWN_CLIENT_CERTIFICATE
                }
            }),
        );
    }
    json!({
        "Resources": Value::Object(resources),
        "Outputs": {
            "RestApiId": { "Value": { "Ref": "Api" } },
            "UsagePlanId": { "Value": { "Ref": PLAN } }
        }
    })
    .to_string()
}

/// `GetUsagePlan`: the HTTP status and the plan API Gateway holds under `id`.
async fn usage_plan(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    apigateway(router, "GET", &format!("/usageplans/{id}")).await
}

/// The `{apiId}:{stage}` associations a reported plan meters, as its `apiStages` carries them.
fn metered(plan: &Value) -> Vec<String> {
    plan.get("apiStages")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    Some(format!(
                        "{}:{}",
                        member_text(entry, "apiId")?,
                        member_text(entry, "stage")?
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Poll until API Gateway no longer holds the plan `id`, which is what the teardown takes away.
async fn gone(router: &MultiServiceRouter, case: &str, id: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let (code, body) = usage_plan(router, id).await;
        if code == 404 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the usage plan {id} to be taken away, got {code} {body}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_usage_plan_bound_to_a_stage_is_taken_down_with_the_stack() {
    let router = router();
    for row in ROWS {
        let case = row.case;
        let (code, body) = create_stack(&router, row.stack, &template(row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {code} {body}"
        );
        let described = settled_stack(&router, case, row.stack).await;
        let reported = xml_text(&described, "StackStatus").unwrap_or_default();

        match row.teardown {
            Teardown::RolledBack => {
                // The create rolled back — and it rolled back COMPLETELY: the plan the
                // deployment had already made was taken down with everything else, which is
                // what the failed delete of a plan that still meters a stage would have stopped.
                assert_eq!(
                    reported,
                    status::ROLLBACK_COMPLETE,
                    "case {case:?}: expected the failed create to roll back completely, got \
                     {described}; the plan reported {:?}",
                    resource_event_reason(&router, row.stack, PLAN, "DELETE_FAILED").await
                );
                assert_eq!(
                    resource_event_reason(&router, row.stack, PLAN, "DELETE_FAILED").await,
                    String::new(),
                    "case {case:?}: expected no failed delete of the plan, got the reason above"
                );
                // The resource whose create failed is the one the rollback was about.
                let failed =
                    resource_event_reason(&router, row.stack, FAILING, "CREATE_FAILED").await;
                assert!(
                    !failed.is_empty(),
                    "case {case:?}: expected the declared stage API Gateway refuses to report a \
                     failed create, got {failed:?}"
                );
            }
            Teardown::Deleted => {
                assert_eq!(
                    reported,
                    status::CREATE_COMPLETE,
                    "case {case:?}: expected the create to complete, got {described}"
                );
                // The plan really meters every stage the template bound it to: the state the
                // delete below has to clear.
                let api_id = output_value(&described, "RestApiId").unwrap_or_default();
                let plan_id = output_value(&described, "UsagePlanId").unwrap_or_default();
                let (code, plan) = usage_plan(&router, &plan_id).await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: expected GetUsagePlan({plan_id}) to answer 200, got {code} \
                     {plan}"
                );
                let mut held = metered(&plan);
                held.sort();
                let mut expected: Vec<String> = row
                    .stages
                    .iter()
                    .map(|stage| format!("{api_id}:{stage}"))
                    .collect();
                expected.sort();
                assert_eq!(
                    held, expected,
                    "case {case:?}: expected the plan to meter the deployed stages, got {plan}"
                );

                let (code, body) =
                    call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: expected DeleteStack to be accepted, got {code} {body}"
                );
                let settled = settled_stack(&router, case, row.stack).await;
                assert!(
                    settled.is_empty()
                        || xml_text(&settled, "StackStatus").as_deref()
                            == Some(status::DELETE_COMPLETE),
                    "case {case:?}: expected the delete to complete, got {settled}; the plan \
                     reported {:?}",
                    resource_event_reason(&router, row.stack, PLAN, "DELETE_FAILED").await
                );
                gone(&router, case, &plan_id).await;
                continue;
            }
        }

        // Whichever teardown ran, API Gateway holds the plan no longer.
        let plan_id = output_value(&described, "UsagePlanId").unwrap_or_default();
        if !plan_id.is_empty() {
            gone(&router, case, &plan_id).await;
        }
        // ...and no plan of this stack is left in that service's own collection read.
        let (code, listed) = apigateway(&router, "GET", "/usageplans").await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected GetUsagePlans to answer 200, got {code} {listed}"
        );
        let names: Vec<String> = listed
            .get("item")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| member_text(entry, "name"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            !names.contains(&format!("{}-plan", row.stack)),
            "case {case:?}: expected the stack's plan to be gone from GetUsagePlans, got \
             {names:?}"
        );
    }
}
