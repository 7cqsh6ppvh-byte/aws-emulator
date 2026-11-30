// SPDX-License-Identifier: CC0-1.0

//! What an `AWS::ApiGateway::GatewayResponse` the owning service REFUSED reports on its
//! `CREATE_FAILED` event, end to end: the CloudFormation calls over its awsQuery wire, the
//! customization over Amazon API Gateway's own `restJson1` wire.
//!
//! RULE under test: **the diagnostic CloudFormation quotes in a failed resource's
//! `ResourceStatusReason` is the whole of the exception that resource's OWN provider's SDK
//! raised — the owning service's sentence, then that SDK's account of the call (the service as
//! its SDK names it, the HTTP status that service answered and the id of the call) and then how
//! many attempts that SDK made at it, because this provider's SDK words a count.** A gateway
//! response's provider is one of those: the attempt-count clause follows the
//! Service/Status Code/Request ID clause inside the quotes, with the resource request's
//! `RequestToken` and the `HandlerErrorCode` class outside them.
//!
//! Why it matters: tooling and operators scrape that suffix to recover how many SDK attempts
//! the failed resource call took — which is how a first-attempt 4xx is told apart from a
//! retried call when a rolled-back deployment is triaged. A reason whose quoted message stops
//! at the request id carries none of it, so that classification cannot be made at all.
//!
//! The rows differ along what the rule generalises over: WHICH value outside the pattern
//! `PutGatewayResponse$statusCode` admits the template declared (above the range, below it,
//! too short, not a number at all) and WHICH response type the customization is for — the
//! refusal names the value and the member, and the SDK's two clauses follow it whatever the
//! value was. The pattern itself is the member's own
//! (`smithy_query(query="operation",operation="PutGatewayResponse")`: `statusCode` targets
//! `StatusCode` with `@pattern ^[1-5]\d\d$`), and 400 is `BadRequestException`'s `httpError`
//! in that same model.
//!
//! The POSITIVE CONTROL deploys a status code INSIDE that pattern and reads the customization
//! back through `GetGatewayResponse`: the put the provider makes really puts the declared
//! status code, parameters and templates on the api.

use serde_json::{json, Value};

use crate::apigateway_vpc_link_resources::apigateway;
use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, quoted_and_class, settled_stack,
    settled_stack_status, REGION,
};
use crate::stack_lifecycle::{create_stack, output_value, router};
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

/// The SDK's own name for Amazon API Gateway, as the exception its SDK raises states it: that
/// model's `awsService.cloudFormationName`.
const API_GATEWAY_SERVICE: &str = "ApiGateway";

/// The status `BadRequestException` carries in API Gateway's model, which is what its
/// constraint layer refuses a value outside a member's pattern with.
const REFUSED_STATUS: u16 = 400;

/// The `HandlerErrorCode` class a refusal API Gateway's CONSTRAINT layer answered falls in:
/// that layer's own exception is none this service's model declares, so the resource-provider
/// plugin has no mapping for it and reports it under its class for a service that failed.
const GENERAL_SERVICE_EXCEPTION: &str = "GeneralServiceException";

/// The pattern `PutGatewayResponse$statusCode` admits, as the refusal states it: the member's
/// own `@pattern` without the anchors, which is how AWS words a broken pattern constraint.
const STATUS_CODE_PATTERN: &str = r"[1-5]\d\d";

/// One row: the status code the template declares for a response type, outside the pattern
/// that member admits.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The response type the customization is declared for, a value of
    /// `GatewayResponse$responseType`.
    response_type: &'static str,
    /// The `StatusCode` the template declares, which the refusal quotes back.
    status_code: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a status code above the range the pattern admits",
        stack: "apigw-gateway-response-999",
        response_type: "DEFAULT_4XX",
        status_code: "999",
    },
    Row {
        case: "a status code below it",
        stack: "apigw-gateway-response-099",
        response_type: "DEFAULT_5XX",
        status_code: "099",
    },
    Row {
        case: "a status code of fewer digits than the pattern admits",
        stack: "apigw-gateway-response-20",
        response_type: "MISSING_AUTHENTICATION_TOKEN",
        status_code: "20",
    },
    Row {
        case: "a status code that is no number at all",
        stack: "apigw-gateway-response-text",
        response_type: "ACCESS_DENIED",
        status_code: "4xx",
    },
];

/// The api every template here declares, named after the stack that deploys it.
fn api(stack: &str) -> Value {
    json!({
        "Type": "AWS::ApiGateway::RestApi",
        "Properties": {
            "Name": format!("{stack}-api"),
            "EndpointConfiguration": { "Types": ["REGIONAL"] }
        }
    })
}

/// The template one row deploys: the api, and the gateway response whose declared status code
/// API Gateway refuses. Nothing else can fail the stack.
fn template(row: &Row) -> String {
    json!({
        "Resources": {
            "Api": api(row.stack),
            "Response": {
                "Type": "AWS::ApiGateway::GatewayResponse",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "ResponseType": row.response_type,
                    "StatusCode": row.status_code
                }
            }
        }
    })
    .to_string()
}

/// API Gateway's own sentence for a declared status code outside that member's pattern: the
/// envelope its constraint layer words, naming the value and the input member it was stated
/// at.
fn refusal_sentence(status_code: &str) -> String {
    format!(
        "1 validation error detected: Value '{status_code}' at \
         'putGatewayResponseInput.statusCode' failed to satisfy constraint: Member must \
         satisfy regular expression pattern: {STATUS_CODE_PATTERN}"
    )
}

#[tokio::test]
async fn a_refused_gateway_response_reports_the_exception_its_provider_raised() {
    for row in ROWS {
        let router = router();
        let (code, created) = create_stack(&router, row.stack, &template(row), &[]).await;
        assert_eq!(
            code, 200,
            "case {:?}: CreateStack must answer 200, got {code} {created}",
            row.case
        );

        let reason = failed_resource_reason(
            row.case,
            &router,
            REGION,
            row.stack,
            "Response",
            resource_status::CREATE_FAILED,
        )
        .await;
        let (quoted, class) = quoted_and_class(row.case, &reason);
        let sentence = refusal_sentence(row.status_code);
        assert!(
            quoted.starts_with(&sentence),
            "case {:?}: expected the quoted message to open with {sentence:?}, got {quoted:?}",
            row.case
        );
        assert_eq!(
            class, GENERAL_SERVICE_EXCEPTION,
            "case {:?}: expected the {GENERAL_SERVICE_EXCEPTION} class, got {class:?} in \
             {reason:?}",
            row.case
        );
        // The whole of the SDK's account of the call: the envelope AND the attempt count this
        // provider's SDK words after it.
        assert_sdk_diagnostic_with_attempts(
            row.case,
            &quoted,
            API_GATEWAY_SERVICE,
            REFUSED_STATUS,
        );

        let settled = settled_stack_status(row.case, &router, REGION, row.stack).await;
        assert_eq!(
            settled,
            status::ROLLBACK_COMPLETE,
            "case {:?}: expected the failed create to roll back, got {settled:?}",
            row.case
        );
    }
}

/// The positive control: a status code INSIDE the pattern, with the parameters and templates a
/// customization carries. The put is accepted and the customization is read back through
/// `GetGatewayResponse`, so the refusals above are about the declared value rather than about
/// the call the provider makes.
#[tokio::test]
async fn a_gateway_response_inside_the_pattern_is_put_on_the_api() {
    let case = "a status code the pattern admits";
    let stack = "apigw-gateway-response-control";
    let router = router();

    let template = json!({
        "Resources": {
            "Api": api(stack),
            "Response": {
                "Type": "AWS::ApiGateway::GatewayResponse",
                "Properties": {
                    "RestApiId": { "Ref": "Api" },
                    "ResponseType": "DEFAULT_4XX",
                    "StatusCode": "404",
                    "ResponseParameters": {
                        "gatewayresponse.header.Access-Control-Allow-Origin": "'*'"
                    },
                    "ResponseTemplates": {
                        "application/json": "{\"message\":\"nothing here\"}"
                    }
                }
            }
        },
        "Outputs": {
            "ApiId": { "Value": { "Ref": "Api" } },
            "ResponseId": { "Value": { "Ref": "Response" } }
        }
    })
    .to_string();

    let (code, created) = create_stack(&router, stack, &template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let described = settled_stack(case, &router, REGION, stack).await;
    assert!(
        described.contains(status::CREATE_COMPLETE),
        "case {case:?}: expected the accepted declaration to deploy, got {described}"
    );
    let api_id = output_value(&described, "ApiId").unwrap_or_default();
    assert!(
        !api_id.is_empty(),
        "case {case:?}: expected the stack to publish the api, got {described}"
    );
    // The resource is addressed by the api and the response type it customizes, which is the
    // pair every call on one takes and what this type's `Ref` resolves to.
    assert_eq!(
        output_value(&described, "ResponseId").unwrap_or_default(),
        format!("{api_id}:DEFAULT_4XX"),
        "case {case:?}: expected the api and the response type as the published id, got \
         {described}"
    );

    let (code, held) = apigateway(
        &router,
        "GET",
        &format!("/restapis/{api_id}/gatewayresponses/DEFAULT_4XX"),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected API Gateway to hold the customization, got {code} {held}"
    );
    assert_eq!(
        held["statusCode"],
        json!("404"),
        "case {case:?}: expected the declared status code in force, got {held}"
    );
    assert_eq!(
        held["responseParameters"]["gatewayresponse.header.Access-Control-Allow-Origin"],
        json!("'*'"),
        "case {case:?}: expected the declared parameter in force, got {held}"
    );
    assert_eq!(
        held["responseTemplates"]["application/json"],
        json!("{\"message\":\"nothing here\"}"),
        "case {case:?}: expected the declared template in force, got {held}"
    );
    assert_eq!(
        held["defaultResponse"],
        json!(false),
        "case {case:?}: expected the api to report a customization rather than its own \
         generated response, got {held}"
    );
}
