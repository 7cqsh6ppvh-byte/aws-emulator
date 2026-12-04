// SPDX-License-Identifier: CC0-1.0

//! WHICH resource of an api a `lambda:InvokeFunction` grant has to name for a deployed stage's
//! proxy integration to be performed.
//!
//! The rule under test, one level above any one grant:
//!
//! > API Gateway invokes a backend as its own service principal and presents, as the
//! > `aws:SourceArn` the function's resource policy is judged against, the ARN of the DEPLOYED
//! > METHOD — `{api}/{stage}/{verb}/{resource-path}`, carrying the method's own RESOURCE PATH
//! > TEMPLATE. So a grant naming that template (or a pattern covering it) admits every request
//! > the method serves, and a grant naming one CONCRETE path a client asked for admits no
//! > invoke at all: a permission is written per METHOD, not per request. A request no grant
//! > admits is answered through the api's `API_CONFIGURATION_ERROR` gateway response (`500`
//! > with `{"message":"Internal server error"}`) with the function never invoked.
//!
//! Why it matters: the `AddPermission` an api's Lambda integration is set up with — the one the
//! console writes and every deployment tool copies — names the method's own path, placeholder
//! and all. An emulator that presented the concrete request path instead would refuse every
//! correctly granted parameterised method, and would admit a grant scoped to one request path
//! that AWS admits nothing for.
//!
//! Both halves are asserted on the wire: the admitted rows carry the function's own answer
//! (naming the resource template it was handed), and the refused ones carry the api's own
//! configuration-error body, which is what says the function was never reached.
//!
//! The rows differ along what the rule generalises over: no grant at all, a grant naming the
//! concrete request path, one naming the method's template, one naming the template's parent
//! with a wildcard, one naming another method of the same api, and one naming every method of
//! it.
//!
//! The harness is [`crate::proxy_event_call_facts`]'s: API Gateway and Lambda over one engine,
//! so the policy this suite writes is the policy that decides the invoke.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::proxy_event_call_facts::{
    apigw, created_function, grant, invocation_uri, invoke, member, method_with_integration,
    resource, revoke, root_resource, ECHO_HANDLER, REGION, STAGE,
};

/// The function the method is integrated with.
const FUNCTION: &str = "invoke-grant-resource";

/// The resource path the method is put on, the path a client then addresses, and the verb.
const RESOURCE_PATH: &str = "/orders/{id}";
const REQUEST_PATH: &str = "/orders/42";
const VERB: &str = "GET";

/// The handler behind the method: it answers the resource TEMPLATE it was handed, which is
/// what says the invocation that happened is the one this method made.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"served": event.get("resource")}),
    }
"#;

/// The body API Gateway answers a method whose integration it could not perform with.
const INTERNAL_SERVER_ERROR: &str = "Internal server error";

/// One row: the resource half of the grant's `aws:SourceArn` — `None` for no grant at all —
/// and whether the invoke is then performed.
struct Row {
    case: &'static str,
    /// The `{stage}/{verb}/{path}` half, under this api's own id, with `{stage}` standing for
    /// the stage the api is deployed to — `None` for no grant at all.
    narrowed_to: Option<&'static str>,
    served: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "no grant at all, so nothing admits the invocation",
        narrowed_to: None,
        served: false,
    },
    Row {
        case: "a grant naming the CONCRETE path the client asked for",
        narrowed_to: Some("{stage}/GET/orders/42"),
        served: false,
    },
    Row {
        case: "a grant naming the method's own resource path template",
        narrowed_to: Some("{stage}/GET/orders/{id}"),
        served: true,
    },
    Row {
        case: "a grant naming every method under the template's parent",
        narrowed_to: Some("{stage}/GET/orders/*"),
        served: true,
    },
    Row {
        case: "a grant naming another method of the same api",
        narrowed_to: Some("{stage}/GET/elsewhere"),
        served: false,
    },
    Row {
        case: "a grant naming every method of every stage of the api",
        narrowed_to: Some("*/*/*"),
        served: true,
    },
];

/// The whole wiring: the function, the api with one parameterised method proxying to it, and
/// the deployment. Answers the api id.
async fn wired(router: &MultiServiceRouter) -> String {
    let function = created_function(router, FUNCTION, ECHO_HANDLER, HANDLER_SOURCE).await;
    let api = member(
        "CreateRestApi",
        &apigw(
            router,
            "CreateRestApi",
            "POST",
            "/restapis",
            Some(json!({ "name": "invoke-grant-resource" })),
            201,
        )
        .await,
        "id",
    );
    let root = root_resource(router, &api).await;
    let orders = resource(router, &api, &root, "orders").await;
    let one_order = resource(router, &api, &orders, "{id}").await;
    method_with_integration(
        router,
        &api,
        &one_order,
        VERB,
        json!({ "authorizationType": "NONE" }),
        json!({
            "type": "AWS_PROXY",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation", operation="PutIntegration")` reports.
            "httpMethod": "POST",
            "uri": invocation_uri(&function),
        }),
    )
    .await;
    apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
    api
}

#[tokio::test]
async fn an_invoke_grant_names_the_deployed_method_rather_than_one_request_path() {
    let router = crate::proxy_event_call_facts::emulator();
    let api = wired(&router).await;
    let statement = "apigateway-invoke";

    for row in ROWS {
        let case = row.case;
        if let Some(narrowed_to) = row.narrowed_to {
            let source_arn = format!(
                "arn:aws:execute-api:{REGION}:{account}:{api}/{resource}",
                account = engine::emulator_account_id(),
                resource = narrowed_to.replace("{stage}", STAGE),
            );
            grant(
                &router,
                case,
                FUNCTION,
                statement,
                &[("SourceArn", source_arn.as_str())],
            )
            .await;
        }
        let answered = invoke(&router, &api, VERB, REQUEST_PATH, &[], Bytes::new()).await;
        if row.served {
            assert_eq!(
                answered.status,
                200,
                "case {case:?}: expected the invocation to be admitted with HTTP 200, got {} \
                 with {:?}",
                answered.status,
                answered.text()
            );
            assert_eq!(
                answered.json().get("served").and_then(Value::as_str),
                Some(RESOURCE_PATH),
                "case {case:?}: expected the function's own answer naming the method it \
                 served, got {:?}",
                answered.text()
            );
        } else {
            assert_eq!(
                answered.status,
                500,
                "case {case:?}: expected the invocation to be refused with HTTP 500, got {} \
                 with {:?}",
                answered.status,
                answered.text()
            );
            assert_eq!(
                answered.json(),
                json!({ "message": INTERNAL_SERVER_ERROR }),
                "case {case:?}: expected the configuration error's own body, which is what \
                 says the function was never reached, got {:?}",
                answered.text()
            );
        }
        if row.narrowed_to.is_some() {
            // The next row starts from the grants it names and no others.
            revoke(&router, case, FUNCTION, statement).await;
        }
    }
}
