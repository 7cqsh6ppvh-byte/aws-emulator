// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::ApiGatewayV2::PortalProduct` provisions that
//! product in API Gateway v2 — and publishes the identity that service minted for it.
//!
//! The rule under test:
//!
//! > **A stack that reaches a completed status has created every declared resource of a type
//! > this emulator serves in the service that OWNS it, and the identity CloudFormation
//! > publishes for one — what `Ref` resolves to and what `Fn::GetAtt` reads — is the identity
//! > that service assigned, so every read of that service resolves it; removing the resource
//! > removes it there too.**
//!
//! For this type the identity is the `PortalProductId` `CreatePortalProduct` answers together
//! with the ARN API Gateway v2 built around it, and the reads are `GetPortalProduct` and
//! `ListPortalProducts`. Two crates have to agree for the rule to hold (CloudFormation makes
//! the calls and API Gateway v2 serves them), so the suite lives here rather than in either of
//! them.
//!
//! The rows differ along what the rule generalises over: which of the type's properties the
//! declaration states (a description, tags), and the form the template publishes the identity
//! in (`Ref`, `Fn::GetAtt PortalProductId`, `Fn::GetAtt PortalProductArn`). Every expected
//! value is computed from what the row declares or read from the owning service, never from
//! the answer being checked.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::{
    apigatewayv2, cloudformation, create_stack, describe_stack, member,
};
use crate::cloudformation_provisions_stack_resources::{outputs_of, xml_text, xml_texts};
use crate::query_wire::{blocks_of, elements, opt_element};

/// The emulator as it is ASSEMBLED, on one engine: CloudFormation makes the creates and API
/// Gateway v2 holds what it created, beside every other service the binary serves — which is
/// the emulator a client that deploys such a stack really dials.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: a call carries a credential scope so the
    // router can name the target service, and the signature itself is never checked.
    router.set_request_authentication(false);
    router
}

/// The statuses a stack that created, updated and then deleted everything it declared
/// reports, and the one a stack whose own validation refused the deployment settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// How often the deploy asks the stack whether it has settled, and how long it goes on
/// asking. The wait is on the CONDITION — the stack reporting a settled status — and the
/// deadline is only there so the wait terminates; nothing here is timed.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// One row: the product a stack declares and the values it must then carry.
struct Row {
    /// What the row is called in every assertion of it.
    case: &'static str,
    /// The stack the row deploys, so two rows never share one.
    stack: &'static str,
    /// The `Properties` of the declared product.
    properties: Value,
}

/// The rows: a product stating the one property its type requires, one stating the
/// description beside it, and one carrying tags of its own.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a product stating only its display name",
            stack: "cfn-apigwv2-product-minimal",
            properties: json!({ "DisplayName": "Orders" }),
        },
        Row {
            case: "a product stating a description beside its display name",
            stack: "cfn-apigwv2-product-described",
            properties: json!({
                "DisplayName": "Payments",
                "Description": "the payments product of the portal"
            }),
        },
        Row {
            case: "a product carrying tags of its own",
            stack: "cfn-apigwv2-product-tagged",
            properties: json!({
                "DisplayName": "Shipping",
                "Description": "the shipping product",
                "Tags": { "Team": "logistics", "Tier": "gold" }
            }),
        },
    ]
}

/// The template a row deploys: the one product it declares, publishing its identity in all
/// three forms the type makes available.
fn template(row: &Row) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": { "Product": { "Type": "AWS::ApiGatewayV2::PortalProduct",
                                    "Properties": row.properties.clone() } },
        "Outputs": {
            "Ref": { "Value": { "Ref": "Product" } },
            "ProductId": { "Value": { "Fn::GetAtt": ["Product", "PortalProductId"] } },
            "ProductArn": { "Value": { "Fn::GetAtt": ["Product", "PortalProductArn"] } },
            "LastModified": { "Value": { "Fn::GetAtt": ["Product", "LastModified"] } }
        }
    })
    .to_string()
}

/// Poll `stack` until it reports a status that is not in progress, and answer that status
/// with the `DescribeStacks` body it was reported in.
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

/// Poll a DELETED stack until its own description reports it gone, and answer the last
/// status it reported. A stack `DescribeStacks` no longer answers for at all counts as gone,
/// which is what a deleted stack addressed by NAME reports.
async fn deleted(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        if status != 200 {
            return DELETE_COMPLETE.to_string();
        }
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") || Instant::now() >= giving_up_at {
            return reported;
        }
        let _ = case;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every reason the stack's own events carry, which is what names a resource that was refused
/// and the refusal its owning service answered.
async fn failure_reasons(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, body) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    xml_texts(&body, "ResourceStatusReason")
}

/// The validation RESULTS `DescribeEvents` reports for the stack's operation: the resource
/// each ran on, the validation that failed, what it reported and the path it ran at — which is
/// where a client reads the DETAIL the stack's own summary points it at.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String, String, String)> {
    let (status, body) = cloudformation(router, "DescribeEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeEvents, got {status} with body {body}"
    );
    blocks_of(&body, "member")
        .iter()
        .filter(|event| opt_element(event, "ValidationName").is_some())
        .map(|event| {
            (
                opt_element(event, "LogicalResourceId").unwrap_or_default(),
                opt_element(event, "ValidationName").unwrap_or_default(),
                elements(event, "ValidationStatusReason")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
                opt_element(event, "ValidationPath").unwrap_or_default(),
            )
        })
        .collect()
}

/// The tags a declaration states, as the map API Gateway v2 reports them in.
fn declared_tags(properties: &Value) -> BTreeMap<String, String> {
    properties
        .get("Tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_portal_product_round_trips_through_api_gateway_and_is_deleted_with_the_stack()
{
    let router = emulator();
    for row in rows() {
        let case = row.case;
        create_stack(&router, case, row.stack, &template(&row)).await;
        let (status, described) = settled(&router, case, row.stack).await;
        assert_eq!(
            status,
            CREATE_COMPLETE,
            "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {status:?} with \
             resource failures {:?}",
            failure_reasons(&router, row.stack).await
        );

        // The identity the stack publishes is the ARN API Gateway v2 built for the product —
        // the type's primary identifier — and the id it minted travels beside it: the
        // template states neither, so a value the template carries would address no product.
        let outputs = outputs_of(&described);
        let published = |name: &str| {
            outputs
                .get(name)
                .unwrap_or_else(|| panic!("case {case:?}: no {name} output in {outputs:?}"))
                .clone()
        };
        let product_arn = published("Ref");
        assert_eq!(
            published("ProductArn"),
            product_arn,
            "case {case:?}: expected Ref and PortalProductArn to publish one ARN, got \
             {outputs:?}"
        );
        let product_id = published("ProductId");
        assert!(
            product_arn.ends_with(&format!("/portalproducts/{product_id}")),
            "case {case:?}: expected the published ARN to name the product's own id \
             {product_id:?}, got {product_arn:?}"
        );

        // The product API Gateway v2 holds under that id, read the way a client that deployed
        // the stack reads it.
        let (status, read) = apigatewayv2(
            &router,
            "GET",
            &format!("/v2/portalproducts/{product_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetPortalProduct for {product_id:?}, got {status} \
             {read}"
        );
        assert_eq!(
            member(case, &read, "displayName"),
            row.properties["DisplayName"].as_str().unwrap_or_default(),
            "case {case:?}: expected the declared DisplayName, got {read}"
        );
        assert_eq!(
            member(case, &read, "portalProductArn"),
            product_arn,
            "case {case:?}: expected the product to carry the published ARN, got {read}"
        );
        // The instant the stack published is the one that service records for the product,
        // not a value computed here.
        assert_eq!(
            published("LastModified"),
            member(case, &read, "lastModified"),
            "case {case:?}: expected the published LastModified to be the instant API Gateway \
             v2 reports, got {read}"
        );
        let described_description = read
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            described_description,
            row.properties
                .get("Description")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            "case {case:?}: expected the declared Description, got {read}"
        );

        // The tags the declaration states are on the product, beside the three
        // CloudFormation records about every resource it creates.
        let held: BTreeMap<String, String> = read
            .get("tags")
            .and_then(Value::as_object)
            .map(|tags| {
                tags.iter()
                    .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        for (key, value) in declared_tags(&row.properties) {
            assert_eq!(
                held.get(&key),
                Some(&value),
                "case {case:?}: expected the declared tag {key:?}={value:?} on the product, got \
                 {held:?}"
            );
        }
        assert_eq!(
            held.get("aws:cloudformation:logical-id").map(String::as_str),
            Some("Product"),
            "case {case:?}: expected CloudFormation's own logical-id tag on the product, got \
             {held:?}"
        );

        // And the listing of the account's products reports it, so the stack's product is one
        // of the collection rather than only resolvable by id.
        let (status, listed) = apigatewayv2(&router, "GET", "/v2/portalproducts", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListPortalProducts, got {status} {listed}"
        );
        let listed_ids: Vec<String> = listed["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("portalProductId").and_then(Value::as_str))
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            listed_ids.contains(&product_id),
            "case {case:?}: expected ListPortalProducts to report {product_id:?}, got \
             {listed_ids:?}"
        );

        // Deleting the stack removes the product in the service that owns it: the handle the
        // stack published resolves to nothing afterwards.
        let (status, body) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} {body}"
        );
        let reported = deleted(&router, case, row.stack).await;
        assert_eq!(
            reported, DELETE_COMPLETE,
            "case {case:?}: expected the stack to reach {DELETE_COMPLETE}, got {reported:?}"
        );
        let (status, read) = apigatewayv2(
            &router,
            "GET",
            &format!("/v2/portalproducts/{product_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404 from GetPortalProduct for the removed {product_id:?}, \
             got {status} {read}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_display_name_outside_its_published_length_refuses_the_deployment() {
    // The bound is the one `CreatePortalProduct$DisplayName` publishes (`@length 1..255`),
    // which this type's schema states as that property's `maxLength`. The rows are each
    // PUBLISHED bound and one character past it, so the window itself is pinned rather than
    // one value inside it.
    let router = emulator();
    let rows: &[(&str, usize, bool)] = &[
        ("one character, the lower bound", 1, true),
        ("the maximum, exactly", 255, true),
        ("one character past the maximum", 256, false),
    ];
    for (case, length, deploys) in rows {
        let stack = format!("cfn-apigwv2-product-len-{length}");
        let display_name = "n".repeat(*length);
        let template = json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": { "Product": { "Type": "AWS::ApiGatewayV2::PortalProduct",
                                        "Properties": { "DisplayName": display_name.clone() } } }
        })
        .to_string();
        create_stack(&router, case, &stack, &template).await;
        let (status, _) = settled(&router, case, &stack).await;
        if *deploys {
            assert_eq!(
                status,
                CREATE_COMPLETE,
                "case {case:?}: expected a display name of {length} characters to deploy, got \
                 {status:?} with resource failures {:?}",
                failure_reasons(&router, &stack).await
            );
            continue;
        }
        assert_eq!(
            status, ROLLBACK_COMPLETE,
            "case {case:?}: expected a display name of {length} characters to refuse the \
             deployment, got {status:?}"
        );
        // The deployment was refused by CloudFormation's own pre-deployment validation, whose
        // result names the bound the value was held to, the length it had and the member it
        // judged — so nothing was asked of API Gateway v2 and no product of this stack exists.
        let results = validation_results(&router, case, &stack).await;
        assert_eq!(
            results,
            vec![(
                "Product".to_string(),
                "PROPERTY_VALIDATION".to_string(),
                format!("#/DisplayName: expected maxLength: 255, actual: {length}"),
                "/Resources/Product/Properties/DisplayName".to_string(),
            )],
            "case {case:?}: expected the validation's own result naming the bound, got \
             {results:?}"
        );
        // And nothing of the account's products was created for the refused stack.
        let (status, listed) = apigatewayv2(&router, "GET", "/v2/portalproducts", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListPortalProducts, got {status} {listed}"
        );
        let named: Vec<String> = listed["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("displayName").and_then(Value::as_str))
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            !named.contains(&display_name),
            "case {case:?}: expected no product for the refused stack, got {named:?}"
        );
    }
}
