// SPDX-License-Identifier: CC0-1.0

//! An `AWS::ApiGatewayV2::Integration` whose `ResponseParameters` a template states in the
//! shape that resource type publishes, end to end: the CloudFormation calls over its awsQuery
//! wire, the integration read back over API Gateway v2's own `restJson1` wire.
//!
//! RULE: a property an API Gateway v2 resource type publishes in a shape of
//! CLOUDFORMATION's own is translated into the shape the called member takes before the
//! owning service is asked for the resource. An integration's `ResponseParameters` is such a
//! property: the type publishes it as a map from a selection key to a `ResponseParameterMap`
//! — an object whose `ResponseParameters` is a LIST of `ResponseParameter`, each a
//! `{Source, Destination}` pair — while
//! `CreateIntegration$ResponseParameters` / `UpdateIntegration$ResponseParameters` target
//! `ResponseParameters = map<__string, IntegrationParameters>`, whose values are a
//! `map<destination, source>` of strings
//! (`smithy_query(query="shape", shape="ResponseParameters,IntegrationParameters")`), so the
//! pairs are collapsed into that mapping and the stack deploys instead of being refused for a
//! value no member of that call can carry. A selection key already stating that mapping
//! travels as the mapping it is.
//!
//! The rows differ along what the rule generalises over: how many pairs one selection key
//! carries, how many selection keys the property holds, which mapping ACTION each pair's
//! destination names, the FORM the entry is stated in (the pair list, the mapping itself,
//! both in one property), and the empty pair list, which describes no mapping at all.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::apigateway;
use crate::stack_lifecycle::{call, create_stack, member, router, settled_stack, xml_text};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// One row of the declaration table.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The `ResponseParameters` the template states for the integration.
    declared: Value,
    /// The `responseParameters` API Gateway v2 must report for it.
    expected: Value,
}

/// The class the rule covers.
///
/// Every mapping key is one of the destinations that member's own documentation publishes —
/// "the key must match pattern `<action>:<header>.<location>` or `overwrite.statuscode`. The
/// action can be append, overwrite or remove"
/// (`smithy_query(query="doc", shape="CreateIntegrationRequest", member="ResponseParameters")`)
/// — and every selection key is "a valid HTTP status code within the range of 200-599" from
/// the same sentence.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one pair under one selection key",
            stack: "apigwv2-response-parameters-one",
            declared: json!({
                "200": {
                    "ResponseParameters": [
                        { "Source": "headerValue", "Destination": "append:header.header2" }
                    ]
                }
            }),
            expected: json!({ "200": { "append:header.header2": "headerValue" } }),
        },
        Row {
            case: "two pairs under one selection key",
            stack: "apigwv2-response-parameters-two",
            declared: json!({
                "200": {
                    "ResponseParameters": [
                        { "Source": "'one'", "Destination": "append:header.x-one" },
                        { "Source": "'two'", "Destination": "overwrite:header.x-two" }
                    ]
                }
            }),
            expected: json!({
                "200": {
                    "append:header.x-one": "'one'",
                    "overwrite:header.x-two": "'two'"
                }
            }),
        },
        Row {
            case: "pairs under several selection keys, one of them mapping the status itself",
            stack: "apigwv2-response-parameters-many",
            declared: json!({
                "200": {
                    "ResponseParameters": [
                        { "Source": "'ok'", "Destination": "append:header.x-outcome" }
                    ]
                },
                "404": {
                    "ResponseParameters": [
                        { "Source": "''", "Destination": "remove:header.x-outcome" }
                    ]
                },
                "500": {
                    "ResponseParameters": [
                        { "Source": "502", "Destination": "overwrite:statuscode" }
                    ]
                }
            }),
            expected: json!({
                "200": { "append:header.x-outcome": "'ok'" },
                "404": { "remove:header.x-outcome": "''" },
                "500": { "overwrite:statuscode": "502" }
            }),
        },
        Row {
            case: "the mapping itself, which is already the shape the member takes",
            stack: "apigwv2-response-parameters-map",
            declared: json!({ "200": { "append:header.header3": "'kept'" } }),
            expected: json!({ "200": { "append:header.header3": "'kept'" } }),
        },
        Row {
            case: "one selection key in each form, in one property",
            stack: "apigwv2-response-parameters-mixed",
            declared: json!({
                "200": {
                    "ResponseParameters": [
                        { "Source": "'listed'", "Destination": "append:header.x-listed" }
                    ]
                },
                "404": { "overwrite:header.x-mapped": "'mapped'" }
            }),
            expected: json!({
                "200": { "append:header.x-listed": "'listed'" },
                "404": { "overwrite:header.x-mapped": "'mapped'" }
            }),
        },
        Row {
            case: "an empty pair list, which describes no mapping for its selection key",
            stack: "apigwv2-response-parameters-empty",
            declared: json!({ "200": { "ResponseParameters": [] } }),
            expected: json!({ "200": {} }),
        },
    ]
}

/// A template declaring an HTTP api and one integration inside it whose
/// `ResponseParameters` is `declared`.
fn template(name: &str, declared: &Value) -> String {
    json!({
        "Resources": {
            "Api": {
                "Type": "AWS::ApiGatewayV2::Api",
                "Properties": { "Name": name, "ProtocolType": "HTTP" },
            },
            "Integ": {
                "Type": "AWS::ApiGatewayV2::Integration",
                "Properties": {
                    "ApiId": { "Ref": "Api" },
                    "IntegrationType": "HTTP_PROXY",
                    "IntegrationMethod": "GET",
                    "IntegrationUri": "https://backend.example.com/hello",
                    "PayloadFormatVersion": "1.0",
                    "ResponseParameters": declared,
                },
            },
        }
    })
    .to_string()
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

/// The `StackStatus` and `StackStatusReason` a stack settled on.
async fn settled(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let described = settled_stack(router, case, stack).await;
    (
        xml_text(&described, "StackStatus").unwrap_or_default(),
        xml_text(&described, "StackStatusReason").unwrap_or_default(),
    )
}

/// The integration API Gateway v2 really holds, as `GetIntegration`
/// (`GET /v2/apis/{ApiId}/integrations/{IntegrationId}`) reports it.
async fn held_integration(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    integration_id: &str,
) -> Value {
    let (code, document) = apigateway(
        router,
        "GET",
        &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected GetIntegration to answer 200, got {code} with {document}"
    );
    document
}

#[tokio::test]
async fn a_declared_response_parameter_list_reaches_the_integration_as_the_mapping_it_describes()
{
    for row in rows() {
        let router = router();
        let (code, body) = create_stack(
            &router,
            row.stack,
            &template(row.stack, &row.declared),
            &[],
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
        let integration_id = published_id(&router, row.case, row.stack, "Integ").await;
        let held = held_integration(&router, row.case, &api_id, &integration_id).await;
        assert_eq!(
            held.get("responseParameters"),
            Some(&row.expected),
            "case {:?}: expected API Gateway v2 to hold {}, got {held}",
            row.case,
            row.expected
        );
    }
}

#[tokio::test]
async fn a_revision_stating_the_list_form_is_applied_to_the_integration_the_stack_holds() {
    // The same translation on the PATCH leg: a revision that states the property in the
    // type's own shape reaches `UpdateIntegration` as the mapping it describes, so the
    // integration the stack already has carries the revised mapping and keeps the
    // `IntegrationId` API Gateway v2 minted for it.
    let case = "a response parameter list re-stated by a revision";
    let stack = "apigwv2-response-parameters-revised";
    let router = router();

    let created = json!({
        "200": {
            "ResponseParameters": [
                { "Source": "'before'", "Destination": "append:header.x-outcome" }
            ]
        }
    });
    let revised = json!({
        "200": {
            "ResponseParameters": [
                { "Source": "'after'", "Destination": "append:header.x-outcome" },
                { "Source": "'added'", "Destination": "overwrite:header.x-added" }
            ]
        },
        "404": {
            "ResponseParameters": [
                { "Source": "''", "Destination": "remove:header.x-outcome" }
            ]
        }
    });

    let (code, body) = create_stack(&router, stack, &template(stack, &created), &[]).await;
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
    let api_id = published_id(&router, case, stack, "Api").await;
    let integration_before = published_id(&router, case, stack, "Integ").await;

    let (code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &template(stack, &revised)),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected UpdateStack to succeed, got {code} {body}"
    );
    let (reported, reason) = settled(&router, case, stack).await;
    assert_eq!(
        reported,
        status::UPDATE_COMPLETE,
        "case {case:?}: expected the update to complete, got {reported:?} ({reason:?})"
    );

    let integration_after = published_id(&router, case, stack, "Integ").await;
    assert_eq!(
        integration_after, integration_before,
        "case {case:?}: expected the integration to keep the identity it was created with, got \
         {integration_after:?}"
    );
    let held = held_integration(&router, case, &api_id, &integration_after).await;
    assert_eq!(
        held.get("responseParameters"),
        Some(&json!({
            "200": {
                "append:header.x-outcome": "'after'",
                "overwrite:header.x-added": "'added'"
            },
            "404": { "remove:header.x-outcome": "''" }
        })),
        "case {case:?}: expected API Gateway v2 to hold the revised mapping, got {held}"
    );
}

#[tokio::test]
async fn a_pair_that_names_no_destination_fails_the_resource_rather_than_the_call() {
    // A `ResponseParameter` states a destination and a source, so a pair naming neither
    // describes no mapping at all: the resource fails with the stack's own diagnostic rather
    // than reaching that service with a value no member of the call can carry.
    let case = "a pair stating neither a destination nor a source";
    let stack = "apigwv2-response-parameters-unmapped";
    let router = router();

    let declared = json!({ "200": { "ResponseParameters": [{ "Source": "'orphan'" }] } });
    let (code, body) = create_stack(&router, stack, &template(stack, &declared), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateStack to be accepted, got {code} {body}"
    );
    let (reported, _) = settled(&router, case, stack).await;
    assert_eq!(
        reported,
        status::ROLLBACK_COMPLETE,
        "case {case:?}: expected the create to roll back, got {reported:?}"
    );
}
