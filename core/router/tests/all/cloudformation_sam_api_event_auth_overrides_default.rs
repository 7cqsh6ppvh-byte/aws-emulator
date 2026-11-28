// SPDX-License-Identifier: CC0-1.0

//! An AWS SAM `Api` event that states an `Auth` of its own, end to end: the stack deploys, and
//! Amazon API Gateway holds the method that event became under the authorization the EVENT
//! asked for rather than the api's default.
//!
//! The rule under test: **a method a SAM `AWS::Serverless::Function` `Api` event generates
//! states the authorizer that event's own `Auth.Authorizer` names, and an api's
//! `Auth.DefaultAuthorizer` covers only the methods that state none — so the event's value
//! wins, including the one that states NO authorization, and `GetMethod` reports the method
//! under exactly that.**
//!
//! Why it matters: one public route under an otherwise secured api is declared exactly this
//! way. A per-event opt-out that silently does not take effect deploys that route demanding a
//! signed caller, so every unauthenticated client of it is refused where AWS serves it — and
//! the inverse, an inherited authorization that never arrives, leaves a route the declaration
//! secured open.
//!
//! Two crates have to agree for that to hold (CloudFormation runs the transform and imports the
//! definition it generates; API Gateway reads it and holds the methods), so the suite lives
//! here rather than in either of them.
//!
//! The rows differ along what the rule generalises over: what the event states about its own
//! authorization (nothing at all, the value that opts out, and the caller's own credential
//! stated explicitly) and which authorization the api's default names — read back through API
//! Gateway's own `GetMethod` in every case.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{form_encode, outputs_of};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The macro the AWS Serverless Application Model is published as.
const TRANSFORM: &str = "AWS::Serverless-2016-10-31";

/// The `StackStatus` the rule is stated about.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `authorizationType` values the rows are stated in: the one whose caller signs the
/// request, and the open one — which is also the value an event opts out of the default with.
const AWS_IAM: &str = "AWS_IAM";
const NONE: &str = "NONE";

/// The emulator as it is ASSEMBLED, on one engine: the stack's resources are the ones this
/// suite then reads through.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One CloudFormation call over its awsQuery wire.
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
    let host = format!("cloudformation.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One API Gateway control-plane read over its `restJson1` wire.
async fn apigateway(router: &MultiServiceRouter, uri: &str) -> (u16, Value) {
    let host = format!("apigateway.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", authorization("apigateway"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// One `Api` event of the deployed function: the path it routes, the `Auth` the event states
/// (`None` for an event that states none at all) and the authorization API Gateway must hold
/// the method it became under.
struct Row {
    case: &'static str,
    event: &'static str,
    path: &'static str,
    auth: Option<fn() -> Value>,
    authorization_type: &'static str,
}

/// The `Auth` an event opts out of the api's default authorizer with, and the one that states
/// the caller's own credential explicitly.
fn opts_out() -> Value {
    json!({ "Authorizer": NONE })
}

fn states_the_caller_credential() -> Value {
    json!({ "Authorizer": AWS_IAM })
}

const ROWS: &[Row] = &[
    Row {
        case: "an event that states no Auth of its own",
        event: "Inherit",
        path: "/inherit",
        auth: None,
        authorization_type: AWS_IAM,
    },
    Row {
        case: "an event that opts out of the default",
        event: "Public",
        path: "/public",
        auth: Some(opts_out),
        authorization_type: NONE,
    },
    Row {
        case: "an event that states the caller's own credential itself",
        event: "Signed",
        path: "/signed",
        auth: Some(states_the_caller_credential),
        authorization_type: AWS_IAM,
    },
];

/// The template the suite deploys: a SAM api whose `Auth` states the caller's own credential as
/// the default authorizer, and one function carrying the rows' `Api` events on it.
fn template(stage: &str) -> String {
    let mut events = json!({});
    for row in ROWS {
        let mut properties = json!({
            "Path": row.path,
            "Method": "get",
            "RestApiId": { "Ref": "Web" },
        });
        if let (Some(auth), Some(members)) = (row.auth, properties.as_object_mut()) {
            members.insert("Auth".to_string(), auth());
        }
        events[row.event] = json!({ "Type": "Api", "Properties": properties });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Transform": TRANSFORM,
        "Resources": {
            "Web": {
                "Type": "AWS::Serverless::Api",
                "Properties": {
                    "StageName": stage,
                    "Auth": { "DefaultAuthorizer": AWS_IAM },
                },
            },
            "Place": {
                "Type": "AWS::Serverless::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "InlineCode": "def handler(event, context):\n    return {}\n",
                    "Events": events,
                },
            },
        },
        "Outputs": { "ApiId": { "Value": { "Ref": "Web" } } },
    })
    .to_string()
}

/// The id of the resource of `api` whose full path is `path`.
async fn resource_id(router: &MultiServiceRouter, api: &str, path: &str, case: &str) -> String {
    let (status, page) = apigateway(router, &format!("/restapis/{api}/resources")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetResources must answer 200, got {status} {page}"
    );
    page.get("item")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("path").and_then(Value::as_str) == Some(path))
        })
        .and_then(|item| item.get("id").and_then(Value::as_str))
        .map(ToString::to_string)
        .unwrap_or_else(|| panic!("case {case:?}: the api holds no resource at {path:?}: {page}"))
}

#[tokio::test]
async fn an_api_events_own_auth_reaches_the_method_api_gateway_holds() {
    let router = build_router();
    let stack = "sam-api-event-auth";
    let (status, created) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &template("test")),
            ("Capabilities.member.1", "CAPABILITY_AUTO_EXPAND"),
            ("Capabilities.member.2", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateStack must answer 200, got {status} with {created}"
    );
    let (settled, body) = wait_for_stack_status(&router, stack, CREATE_COMPLETE).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "expected the SAM stack to deploy, got {settled:?} with {body}"
    );
    let api_id = outputs_of(&body)
        .get("ApiId")
        .cloned()
        .unwrap_or_else(|| panic!("the stack published no ApiId output in {body}"));

    for row in ROWS {
        // What API Gateway HOLDS for the method the event became: its own read, which is what
        // a client and the stage's own data plane go on.
        let resource = resource_id(&router, &api_id, row.path, row.case).await;
        let (status, method) = apigateway(
            &router,
            &format!("/restapis/{api_id}/resources/{resource}/methods/GET"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: GetMethod must answer 200, got {status} {method}",
            row.case
        );
        assert_eq!(
            method.get("authorizationType").and_then(Value::as_str),
            Some(row.authorization_type),
            "case {:?}: expected the method to be held under {}, got {method}",
            row.case,
            row.authorization_type
        );
    }
}
