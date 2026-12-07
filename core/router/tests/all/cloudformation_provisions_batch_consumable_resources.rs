// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::Batch::ConsumableResource` really creates
//! that resource in AWS Batch, and the handle the stack hands back is the one that service
//! answers to.
//!
//! The rule under test: **a resource of a type this emulator provisions is created in the
//! service that OWNS it, through that service's own public API, and the identifier the stack
//! publishes for it is the one that type's published return values document — so `Ref` and
//! `Fn::GetAtt` resolve to a value the owning service's own readers resolve back to the
//! resource the template declared.** For `AWS::Batch::ConsumableResource` that documented
//! return value is the resource's ARN, which `Ref` and the `ConsumableResourceArn` attribute
//! both publish, and which is what `DescribeConsumableResource`,
//! `UpdateConsumableResource` and `DeleteConsumableResource` address a resource by. Two
//! crates have to agree for that to hold (CloudFormation makes the calls, AWS Batch serves
//! them), so the suite lives here rather than in either crate.
//!
//! The rows differ along what the rule generalises over: whether the template NAMES the
//! resource or leaves CloudFormation to generate its name, which `ResourceType` it declares
//! (both documented values, and none at all so the service's default applies), the quantity
//! it declares (zero and a positive total), whether it declares `Tags`, the Region the stack
//! deploys in, whether the template is written in JSON or YAML, and which intrinsic each
//! output reads the resource with (`Ref`, `Fn::GetAtt Arn`,
//! `Fn::GetAtt ConsumableResourceArn`, `Fn::Sub`).
//!
//! Every expected value is computed here from what the row declares, never read back out of
//! the answer being checked — except the GENERATED name of the row that declares none, which
//! is CloudFormation's to compute: what is checked about that one is that the ARN the stack
//! publishes is that name's Batch ARN and that AWS Batch resolves it.
//!
//! Sibling suites: `cloudformation_provisions_batch_resources.rs` and
//! `cloudformation_provisions_batch_quota_shares.rs` pin the same rule for the compute
//! environment, the job queue and the sharing plane.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`, `tests/all/cloudformation_provisions_stack_resources.rs`).
use super::cloudformation_provisions_stack_resources::{outputs_of, xml_text};
use super::query_wire::form_encode;

/// How long a settled stack, and a Batch read that has to agree with it, is waited for: a
/// generous deadline the polls below give up at, not a sleep. What a case waits for is the
/// CONDITION — a stack status that is no longer in progress, a resource that is no longer
/// held — so a loaded host only makes the wait longer and never changes the answer.
const SETTLED_DEADLINE: Duration = Duration::from_secs(120);

/// How often those polls look again.
const SETTLED_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The stack statuses this suite expects: a deployment that created everything it declared,
/// one whose resource its owning service refused, and an update that was applied.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The two `resourceType` values `CreateConsumableResource$resourceType` documents ("Can be
/// one of: REPLENISHABLE (default) NON_REPLENISHABLE"), the first of which is also what a
/// request naming none gets.
const REPLENISHABLE: &str = "REPLENISHABLE";
const NON_REPLENISHABLE: &str = "NON_REPLENISHABLE";

/// The AWS Batch routes this suite reads over (`smithy_query(query="operation",
/// operation="DescribeConsumableResource,ListConsumableResources,ListTagsForResource")`).
const DESCRIBE_CONSUMABLE_RESOURCE: &str = "/v1/describeconsumableresource";
const LIST_CONSUMABLE_RESOURCES: &str = "/v1/listconsumableresources";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its own request either way
/// (the credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_batch_awsbatchv20160810::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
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
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one AWS Batch operation over its restJson1 wire, signed for `region`.
async fn batch(router: &MultiServiceRouter, region: &str, uri: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", format!("batch.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("batch", region))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// `ListTagsForResource` for `arn`, which AWS Batch binds to `GET /v1/tags/{resourceArn}` —
/// the ARN travels in the URI rather than in a body.
async fn batch_tags(router: &MultiServiceRouter, region: &str, arn: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/v1/tags/{}", form_encode(arn)))
        .header("host", format!("batch.{region}.amazonaws.com"))
        .header("authorization", authorization("batch", region))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The stack's `DescribeStacks` body, once its status no longer ends `_IN_PROGRESS`.
async fn settled(router: &MultiServiceRouter, region: &str, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with("_IN_PROGRESS") {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never settled, last status {reported:?}"
        );
        tokio::time::sleep(SETTLED_POLL_INTERVAL).await;
    }
}

/// The ARN a consumable resource of `name` carries in `region`: the same total function of
/// the Region, the account and the resource path both services compute it from.
fn consumable_resource_arn(region: &str, name: &str) -> String {
    format!(
        "arn:aws:batch:{region}:{}:consumable-resource/{name}",
        engine::EMULATOR_ACCOUNT_ID,
    )
}

/// The NAME an `arn:…:batch:…:consumable-resource/<name>` names, which is the name AWS Batch
/// keys the resource by whether the template declared it or CloudFormation generated it.
fn resource_name_in(arn: &str) -> String {
    arn.rsplit('/').next().unwrap_or(arn).to_string()
}

/// The summary `ListConsumableResources` carries for `arn`, or `None` where AWS Batch holds
/// no such resource — the reader a client uses to find the resources an account holds.
async fn listed(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    arn: &str,
) -> Option<Value> {
    let (status, answered) = batch(router, region, LIST_CONSUMABLE_RESOURCES, &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListConsumableResources, got {status} with body \
         {answered}"
    );
    answered["consumableResources"]
        .as_array()
        .and_then(|summaries| {
            summaries
                .iter()
                .find(|summary| summary["consumableResourceArn"] == json!(arn))
                .cloned()
        })
}

/// One row of the table: a template, and what the rule says the resource it declares must
/// then be.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region the resource is created in and the
    /// one its ARN carries.
    region: &'static str,
    /// The stack's own name, so the rows cannot collide.
    stack: &'static str,
    /// The template body, in the form the row writes it (JSON or YAML).
    template: fn() -> String,
    /// The declared name, or `None` for a template that names none — whose resource carries
    /// the name CloudFormation generated.
    declared_name: Option<&'static str>,
    /// The `resourceType` AWS Batch must report, which for a declaration naming none is the
    /// documented default.
    resource_type: &'static str,
    /// The `totalQuantity` the declaration asks for, which is what AWS Batch must report and
    /// — nothing holding any of it yet — what it must report as available.
    total_quantity: i64,
    /// The tags the declaration asks for, beside the three CloudFormation records on every
    /// resource it provisions.
    tags: &'static [(&'static str, &'static str)],
    /// The output keys whose value must be the resource's ARN.
    arn_outputs: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "a named replenishable resource in JSON, read with Ref and both ARN attributes",
        region: "us-east-1",
        stack: "batch-cr-named",
        template: || {
            json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Description": "an AWS Batch consumable resource",
                "Resources": {
                    "Resource": {
                        "Type": "AWS::Batch::ConsumableResource",
                        "Properties": {
                            "ConsumableResourceName": "licences",
                            "ResourceType": "REPLENISHABLE",
                            "TotalQuantity": 10,
                            "Tags": { "Plane": "consumable" },
                        },
                    },
                },
                "Outputs": {
                    "ResourceRef": { "Value": { "Ref": "Resource" } },
                    "ResourceArn": { "Value": { "Fn::GetAtt": ["Resource", "Arn"] } },
                    "ResourceOwnArn": {
                        "Value": { "Fn::GetAtt": ["Resource", "ConsumableResourceArn"] },
                    },
                },
            })
            .to_string()
        },
        declared_name: Some("licences"),
        resource_type: REPLENISHABLE,
        total_quantity: 10,
        tags: &[("Plane", "consumable")],
        arn_outputs: &["ResourceRef", "ResourceArn", "ResourceOwnArn"],
    },
    Row {
        case: "an unnamed NON_REPLENISHABLE resource with no quantity in YAML, read with \
               Fn::Sub",
        region: "eu-west-1",
        stack: "batch-cr-generated",
        template: || {
            [
                "Resources:",
                "  Resource:",
                "    Type: AWS::Batch::ConsumableResource",
                "    Properties:",
                "      ResourceType: NON_REPLENISHABLE",
                "      TotalQuantity: 0",
                "Outputs:",
                "  ResourceSub:",
                "    Value: !Sub '${Resource}'",
                "  ResourceOwnArn:",
                "    Value: !GetAtt Resource.ConsumableResourceArn",
                "",
            ]
            .join("\n")
        },
        declared_name: None,
        resource_type: NON_REPLENISHABLE,
        total_quantity: 0,
        tags: &[],
        arn_outputs: &["ResourceSub", "ResourceOwnArn"],
    },
    Row {
        case: "a named resource that declares no ResourceType, so the service's default \
               applies",
        region: "ap-southeast-2",
        stack: "batch-cr-defaulted",
        template: || {
            json!({
                "Resources": {
                    "Resource": {
                        "Type": "AWS::Batch::ConsumableResource",
                        "Properties": {
                            "ConsumableResourceName": "seats",
                            "TotalQuantity": 4096,
                        },
                    },
                },
                "Outputs": {
                    "ResourceRef": { "Value": { "Ref": "Resource" } },
                },
            })
            .to_string()
        },
        declared_name: Some("seats"),
        resource_type: REPLENISHABLE,
        total_quantity: 4096,
        tags: &[],
        arn_outputs: &["ResourceRef"],
    },
];

/// Every row: the stack creates the resource in AWS Batch, publishes its ARN as every
/// documented return value, and its deletion takes the resource back out of that service.
#[tokio::test]
async fn a_stack_creates_the_consumable_resource_it_declares() {
    for row in ROWS {
        let Row {
            case,
            region,
            stack,
            ..
        } = *row;
        let router = build_router();
        let template = (row.template)();
        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", stack), ("TemplateBody", &template)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let described = settled(&router, region, case, stack).await;
        let reported = xml_text(&described, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, CREATE_COMPLETE,
            "case {case:?}: expected the create to settle {CREATE_COMPLETE}, got {reported:?} \
             in {described}"
        );

        // The identity the stack published: the declared name's Batch ARN, or — for the row
        // that declares none — the ARN of the name CloudFormation generated, which is the one
        // value here read off the answer.
        let outputs = outputs_of(&described);
        let first = row.arn_outputs[0];
        let published = outputs
            .get(first)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no output {first:?} in {described}"));
        let name = match row.declared_name {
            Some(declared) => declared.to_string(),
            None => resource_name_in(&published),
        };
        let arn = consumable_resource_arn(region, &name);
        assert!(
            !name.is_empty() && name.len() <= 128,
            "case {case:?}: expected a consumable-resource name inside the documented 1..128, \
             got {name:?}"
        );
        for key in row.arn_outputs {
            assert_eq!(
                outputs.get(*key),
                Some(&arn),
                "case {case:?}: expected the output {key:?} to be {arn}, got {:?}",
                outputs.get(*key)
            );
        }

        // AWS Batch holds the resource the stack published, under that ARN and with the
        // configuration the declaration asked for.
        let summary = listed(&router, region, case, &arn)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: expected {arn} among the listed resources"));
        for (member, expected) in [
            ("consumableResourceArn", json!(arn)),
            ("consumableResourceName", json!(name)),
            ("resourceType", json!(row.resource_type)),
            ("totalQuantity", json!(row.total_quantity)),
            ("inUseQuantity", json!(0)),
        ] {
            assert_eq!(
                summary[member], expected,
                "case {case:?}: expected the summary's {member} to be {expected}, got {summary}"
            );
        }

        // And its own reader resolves the ARN the stack published, which is what a client
        // that reads the output and then operates on the resource depends on.
        let (status, answered) = batch(
            &router,
            region,
            DESCRIBE_CONSUMABLE_RESOURCE,
            &json!({ "consumableResource": &arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeConsumableResource, got {status} \
             with body {answered}"
        );
        for (member, expected) in [
            ("consumableResourceArn", json!(arn)),
            ("consumableResourceName", json!(name)),
            ("resourceType", json!(row.resource_type)),
            ("totalQuantity", json!(row.total_quantity)),
            ("availableQuantity", json!(row.total_quantity)),
        ] {
            assert_eq!(
                answered[member], expected,
                "case {case:?}: expected the resource's {member} to be {expected}, got \
                 {answered}"
            );
        }

        // The tags the declaration asked for, plus the three CloudFormation records on every
        // resource it provisions, read through Batch's own tagging call.
        let (status, tagged) = batch_tags(&router, region, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListTagsForResource, got {status} with body \
             {tagged}"
        );
        let stack_id = xml_text(&described, "StackId")
            .unwrap_or_else(|| panic!("case {case:?}: no <StackId> in {described}"));
        let expected_tags: Vec<(String, String)> = row
            .tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .chain([
                ("aws:cloudformation:stack-name".to_string(), stack.to_string()),
                ("aws:cloudformation:stack-id".to_string(), stack_id),
                ("aws:cloudformation:logical-id".to_string(), "Resource".to_string()),
            ])
            .collect();
        for (key, value) in &expected_tags {
            assert_eq!(
                tagged["tags"][key].as_str(),
                Some(value.as_str()),
                "case {case:?}: expected tag {key:?} to be {value:?}, got {tagged}"
            );
        }

        // Deleting the stack removes the resource in AWS Batch.
        let (status, body) =
            cloudformation(&router, region, "DeleteStack", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        let deadline = Instant::now() + SETTLED_DEADLINE;
        loop {
            let held = listed(&router, region, case, &arn).await;
            if held.is_none() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the stack's deletion to remove {arn}, still holding \
                 {held:?}"
            );
            tokio::time::sleep(SETTLED_POLL_INTERVAL).await;
        }
    }
}

/// A stack whose template declares a consumable resource AWS Batch REFUSES does not report a
/// resource nothing created: the stack fails with that service's own refusal, and the
/// resource it had already created is taken back down there.
///
/// The refusal here is Batch's own: `totalQuantity` "must be non-negative", so a negative one
/// describes no resource that service can hold.
#[tokio::test]
async fn a_consumable_resource_the_owning_service_refuses_fails_the_stack() {
    let router = build_router();
    let case = "a resource whose declared quantity is negative";
    let region = "us-west-2";
    let stack = "batch-cr-refused";
    let control = consumable_resource_arn(region, "control-cr");

    let template = json!({
        "Resources": {
            "Control": {
                "Type": "AWS::Batch::ConsumableResource",
                "Properties": {
                    "ConsumableResourceName": "control-cr",
                    "ResourceType": "REPLENISHABLE",
                    "TotalQuantity": 10,
                },
            },
            "Refused": {
                "Type": "AWS::Batch::ConsumableResource",
                "DependsOn": ["Control"],
                "Properties": {
                    "ConsumableResourceName": "refused-cr",
                    "TotalQuantity": -1,
                },
            },
        },
    })
    .to_string();
    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", &template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );

    let described = settled(&router, region, case, stack).await;
    let reported = xml_text(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported, ROLLBACK_COMPLETE,
        "case {case:?}: expected the failed create to be rolled back, got {reported:?} in \
         {described}"
    );
    let reason = xml_text(&described, "StackStatusReason").unwrap_or_default();
    assert!(
        reason.contains("Refused"),
        "case {case:?}: expected the failure to name the resource, got {reason:?}"
    );

    // And nothing the rollback took down is left behind in AWS Batch: the control resource
    // the stack had created is gone with it.
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let held = listed(&router, region, case, &control).await;
        if held.is_none() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the rollback to remove {control}, still holding {held:?}"
        );
        tokio::time::sleep(SETTLED_POLL_INTERVAL).await;
    }
}

/// `UpdateConsumableResource` is the one call AWS Batch publishes for changing a resource
/// that exists, so a changed `TotalQuantity` reaches the resource the stack already created
/// and the ARN the stack published goes on naming it.
#[tokio::test]
async fn an_updated_total_quantity_reaches_the_resource_in_place() {
    let router = build_router();
    let case = "a stack that raises the quantity its resource holds";
    let region = "eu-central-1";
    let stack = "batch-cr-updated";
    let arn = consumable_resource_arn(region, "updatable-cr");

    let template = |total: i64| {
        json!({
            "Resources": {
                "Resource": {
                    "Type": "AWS::Batch::ConsumableResource",
                    "Properties": {
                        "ConsumableResourceName": "updatable-cr",
                        "ResourceType": "REPLENISHABLE",
                        "TotalQuantity": total,
                    },
                },
            },
            "Outputs": { "ResourceRef": { "Value": { "Ref": "Resource" } } },
        })
        .to_string()
    };

    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", &template(2))],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let described = settled(&router, region, case, stack).await;
    let reported = xml_text(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported, CREATE_COMPLETE,
        "case {case:?}: expected the create to settle {CREATE_COMPLETE}, got {reported:?} in \
         {described}"
    );

    for (step, total) in [("raised", 9_i64), ("lowered", 1_i64)] {
        let (status, body) = cloudformation(
            &router,
            region,
            "UpdateStack",
            &[("StackName", stack), ("TemplateBody", &template(total))],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}/{step}: expected HTTP 200 from UpdateStack, got {status} with body \
             {body}"
        );
        let described = settled(&router, region, case, stack).await;
        let reported = xml_text(&described, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, UPDATE_COMPLETE,
            "case {case:?}/{step}: expected the update to settle {UPDATE_COMPLETE}, got \
             {reported:?} in {described}"
        );
        // The resource keeps the ARN the stack published, so every reference to it stays
        // valid across the change.
        let outputs = outputs_of(&described);
        assert_eq!(
            outputs.get("ResourceRef"),
            Some(&arn),
            "case {case:?}/{step}: expected the output to stay {arn}, got {:?}",
            outputs.get("ResourceRef")
        );
        let summary = listed(&router, region, case, &arn)
            .await
            .unwrap_or_else(|| panic!("case {case:?}/{step}: expected {arn} to still be held"));
        assert_eq!(
            summary["totalQuantity"],
            json!(total),
            "case {case:?}/{step}: expected the total quantity to be {total}, got {summary}"
        );
    }
}
