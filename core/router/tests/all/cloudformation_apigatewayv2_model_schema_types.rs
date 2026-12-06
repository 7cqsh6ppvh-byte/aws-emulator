// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack declaring an `AWS::ApiGatewayV2::Model` whose SCHEMA names a
//! data type JSON Schema does not define ends up as.
//!
//! The rule under test:
//!
//! > **A model typed as JSON carries a JSON Schema draft-04 document ("For application/json
//! > models, this should be JSON schema draft 4 model", `CreateModel$Schema`), so a declared
//! > schema whose `type` keyword names a type outside the ones that language defines is
//! > refused by API Gateway v2 — and a resource its owning service refuses FAILS, so the
//! > stack rolls back and the api is left holding no model at all.**
//!
//! Two crates have to agree for that to hold — CloudFormation makes the create and API
//! Gateway v2 is the authority on what a model's schema may declare — so the suite lives
//! here rather than in either of them. What the owning service accepts and refuses, over the
//! whole catalogue of data types and every place in a document the keyword stands, is pinned
//! in that service's own
//! `services/service-com-amazonaws-apigatewayv2-apigatewayv2/tests/all/model_schema_types.rs`;
//! what this suite adds is the DEPLOYMENT: which status the stack settles in, and what the
//! api holds afterwards.
//!
//! The rows differ along what the rule generalises over: whether the declared type is one the
//! language defines, WHERE in the document the keyword carrying it stands (the root, a
//! property, an array's items), and the form the schema is declared in (an inline document
//! against pre-serialized text).

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::{
    apigatewayv2, build_router, cloudformation, create_stack, describe_stack,
};
use crate::cloudformation_provisions_stack_resources::{outputs_of, xml_text, xml_texts};

/// The status a stack that created everything it declared reports, and the one a stack whose
/// resource was refused settles in once what it had made is removed again.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The content type whose schema language is JSON Schema.
const CONTENT_TYPE: &str = "application/json";

/// How often the deploy asks the stack whether it has settled, and how long it goes on
/// asking. The wait is on the CONDITION — the stack reporting a settled status — and the
/// deadline is only there so the wait terminates; nothing here is timed.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// One row: the schema a stack's model declares, and whether the deployment goes through.
struct Row {
    /// What the row is called in every assertion of it.
    case: &'static str,
    /// The stack the row deploys, so two rows never share one.
    stack: &'static str,
    /// The `Schema` property exactly as the template declares it.
    declared: Value,
    /// Whether API Gateway v2 stores the document, and so whether the stack completes.
    deploys: bool,
}

/// The rows: a document the language defines every type of, and three that name one it does
/// not at three different places in the document.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a document whose every declared type the language defines",
            stack: "cfn-apigwv2-model-types-ok",
            declared: json!({
                "$schema": "http://json-schema.org/draft-04/schema#",
                "type": "object",
                "properties": {
                    "action": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } }
                }
            }),
            deploys: true,
        },
        Row {
            case: "a type the language does not define, at the document root",
            stack: "cfn-apigwv2-model-types-root",
            declared: json!({ "type": "objekt" }),
            deploys: false,
        },
        Row {
            case: "a type the language does not define, on a property",
            stack: "cfn-apigwv2-model-types-property",
            declared: json!({
                "type": "object",
                "properties": { "when": { "type": "timestamp" } }
            }),
            deploys: false,
        },
        Row {
            case: "a type the language does not define, in pre-serialized text",
            stack: "cfn-apigwv2-model-types-text",
            declared: Value::String(
                r#"{"type":"array","items":{"type":"decimal"}}"#.to_string(),
            ),
            deploys: false,
        },
    ]
}

/// The template a row deploys: one WEBSOCKET api — the protocol a model belongs to — and the
/// one model whose schema the row declares, publishing the api's id so the models it holds can
/// be read back.
fn template(row: &Row) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "WsApi": {
                "Type": "AWS::ApiGatewayV2::Api",
                "Properties": {
                    "Name": row.stack,
                    "ProtocolType": "WEBSOCKET",
                    "RouteSelectionExpression": "$request.body.action"
                }
            },
            "Payload": {
                "Type": "AWS::ApiGatewayV2::Model",
                "Properties": {
                    "ApiId": { "Ref": "WsApi" },
                    "Name": "Payload",
                    "ContentType": CONTENT_TYPE,
                    "Schema": row.declared.clone()
                }
            }
        },
        "Outputs": { "ApiId": { "Value": { "Ref": "WsApi" } } }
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

/// Every reason the stack's own events carry, which is what names the resource that was
/// refused and the refusal its owning service answered.
async fn failure_reasons(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, body) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    xml_texts(&body, "ResourceStatusReason")
}

/// The names of the models API Gateway v2 holds for `api_id`.
async fn model_names(router: &MultiServiceRouter, case: &str, api_id: &str) -> Vec<String> {
    let (status, listed) =
        apigatewayv2(router, "GET", &format!("/v2/apis/{api_id}/models"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetModels for {api_id:?}, got {status} {listed}"
    );
    listed["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_schema_naming_an_undefined_data_type_rolls_the_stack_back() {
    let router = build_router();
    for row in rows() {
        let case = row.case;
        create_stack(&router, case, row.stack, &template(&row)).await;
        let (status, described) = settled(&router, case, row.stack).await;
        if row.deploys {
            assert_eq!(
                status,
                CREATE_COMPLETE,
                "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {status:?} \
                 with resource failures {:?}",
                failure_reasons(&router, row.stack).await
            );
            // The model the template declared is on the api, which is what makes the row the
            // control for the refused ones below.
            let outputs = outputs_of(&described);
            let api_id = outputs
                .get("ApiId")
                .unwrap_or_else(|| panic!("case {case:?}: no ApiId output in {outputs:?}"))
                .clone();
            let held = model_names(&router, case, &api_id).await;
            assert_eq!(
                held,
                vec!["Payload".to_string()],
                "case {case:?}: expected the api to hold the declared model, got {held:?}"
            );
            continue;
        }
        assert_eq!(
            status, ROLLBACK_COMPLETE,
            "case {case:?}: expected the refused model to roll the stack back to \
             {ROLLBACK_COMPLETE}, got {status:?}"
        );
        // The refusal reported is the owning service's own: it names the model's schema as the
        // document that is not one, rather than the stack reporting a resource it created.
        let reasons = failure_reasons(&router, row.stack).await;
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("Invalid model schema specified")),
            "case {case:?}: expected a resource failure carrying API Gateway's own refusal of \
             the schema, got {reasons:?}"
        );
    }
}
