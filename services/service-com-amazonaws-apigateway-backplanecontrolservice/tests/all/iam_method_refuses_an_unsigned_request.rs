// SPDX-License-Identifier: CC0-1.0

//! What a deployed `AWS_IAM` method answers a request that presents no credential, however
//! that method came to be `AWS_IAM` and however the stage came to serve it.
//!
//! The rule under test, one level above any one api:
//!
//! > `Method$authorizationType` `AWS_IAM` is "for using AWS IAM permissions", so the stage
//! > admits only a request that CARRIES a SigV4 credential: one that carries none is refused
//! > `403` with the fixed body `{"message":"Missing Authentication Token"}` and the method's
//! > integration is never performed. What the method is authorized by is the DEPLOYED
//! > method's `authorizationType`, so the refusal follows every way a deployment comes to
//! > carry it — a method put under it, a method patched into it and redeployed, a method put
//! > over an open one and redeployed, and a catch-all method of a greedy path.
//!
//! Why it matters: an IAM-protected REST API that serves an unsigned caller is an
//! authorization bypass, and the integration having RUN is what makes it one — the caller gets
//! the backend's own answer, not just a wrong status. Every row therefore asserts both halves:
//! the status the stage answered, and whether the function behind the method ran at all, read
//! out of the body it would have produced.
//!
//! Two services have to agree for the rule to hold — API Gateway holds the api, the method and
//! the stage; Lambda runs the function the method proxies to — so both are mounted on this
//! suite's own engine, over [`crate::proxy_event_call_facts`]'s harness.
//!
//! `execute_api_data_plane`'s own authorization table owns the row for a method PUT under
//! `AWS_IAM` behind a `MOCK` integration; this suite is about the ways a DEPLOYMENT comes to
//! carry that authorization, with a backend that would answer if the gate let the call through.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::proxy_event_call_facts::{
    apigw, created_function, grant, invocation_uri, invoke, member, method_with_integration,
    resource, root_resource, ECHO_HANDLER, REGION, STAGE,
};

/// The function every method of this suite proxies to.
const FUNCTION: &str = "iam-method-backend";

/// The handler behind it: the reply a served request carries, which is what says the function
/// RAN.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"reply": "pong"}),
    }
"#;

/// The reply that body carries, which no refused request may ever see.
const REPLY: &str = "pong";

/// The body API Gateway refuses a request that presented no credential with.
const MISSING_TOKEN: &str = "Missing Authentication Token";

/// How a row's method comes to be `AWS_IAM`.
#[derive(Debug, Clone, Copy)]
enum HowItCame {
    /// Put under `AWS_IAM` before the api was ever deployed.
    PutUnderIt,
    /// Put OPEN, deployed, then patched to `AWS_IAM` and redeployed.
    PatchedAndRedeployed,
    /// Put OPEN, deployed, then DELETED and put again under `AWS_IAM` — integration and all —
    /// and redeployed.
    PutAgainAndRedeployed,
}

/// One row: the resource path part the method is on, the verb it is put under, the path a
/// client then addresses, and how the method came to be `AWS_IAM`.
struct Row {
    case: &'static str,
    part: &'static str,
    verb: &'static str,
    path: &'static str,
    how: HowItCame,
}

const ROWS: &[Row] = &[
    Row {
        case: "a method put under AWS_IAM before the api was deployed",
        part: "ping",
        verb: "GET",
        path: "/ping",
        how: HowItCame::PutUnderIt,
    },
    Row {
        case: "an open method patched to AWS_IAM and redeployed",
        part: "patched",
        verb: "GET",
        path: "/patched",
        how: HowItCame::PatchedAndRedeployed,
    },
    Row {
        case: "an open method deleted and put again under AWS_IAM, then redeployed",
        part: "replaced",
        verb: "GET",
        path: "/replaced",
        how: HowItCame::PutAgainAndRedeployed,
    },
    Row {
        case: "the catch-all method of a greedy path, put under AWS_IAM",
        part: "{proxy+}",
        verb: "ANY",
        path: "/anything/at/all",
        how: HowItCame::PutUnderIt,
    },
];

/// The `AWS_IAM` and open spellings of what a method is authorized by.
const AWS_IAM: &str = "AWS_IAM";
const OPEN: &str = "NONE";

#[tokio::test]
async fn a_deployed_iam_method_refuses_a_request_that_presents_no_credential() {
    let router = crate::proxy_event_call_facts::emulator();
    let function = created_function(&router, FUNCTION, ECHO_HANDLER, HANDLER_SOURCE).await;
    // The grant names no `SourceArn`, so every method of the api may invoke the function: a
    // request the gate admits is SERVED, which is what makes a bypass visible here.
    grant(&router, "every method", FUNCTION, "apigateway-invoke", &[]).await;
    let api = member(
        "CreateRestApi",
        &apigw(
            &router,
            "CreateRestApi",
            "POST",
            "/restapis",
            Some(json!({ "name": "iam-method-unsigned-request" })),
            201,
        )
        .await,
        "id",
    );
    let root = root_resource(&router, &api).await;
    let integration = json!({
        "type": "AWS_PROXY",
        // `integrationHttpMethod` travels under its `jsonName`, which is what
        // `smithy_query(query="operation", operation="PutIntegration")` reports.
        "httpMethod": "POST",
        "uri": invocation_uri(&function),
    });

    // Every row's method is put first, each under the authorization its own row starts from,
    // and the api is deployed once with all of them.
    let mut resources = Vec::new();
    for row in ROWS {
        let resource_id = resource(&router, &api, &root, row.part).await;
        let authorization = match row.how {
            HowItCame::PutUnderIt => AWS_IAM,
            HowItCame::PatchedAndRedeployed | HowItCame::PutAgainAndRedeployed => OPEN,
        };
        method_with_integration(
            &router,
            &api,
            &resource_id,
            row.verb,
            json!({ "authorizationType": authorization }),
            integration.clone(),
        )
        .await;
        resources.push(resource_id);
    }
    deploy(&router, &api).await;

    // The rows that start OPEN are served while they are open, which is what says the
    // redeployment below is what closed them rather than the api never having answered.
    for row in ROWS {
        if matches!(row.how, HowItCame::PutUnderIt) {
            continue;
        }
        let answered = invoke(&router, &api, row.verb, row.path, &[], Bytes::new()).await;
        assert_eq!(
            answered.status,
            200,
            "case {:?}: expected the open method to be served before it is closed, got {} \
             with {:?}",
            row.case,
            answered.status,
            answered.text()
        );
    }

    // Then each of those is closed the way its row names, and the api is redeployed.
    for (row, resource_id) in ROWS.iter().zip(&resources) {
        match row.how {
            HowItCame::PutUnderIt => {}
            HowItCame::PatchedAndRedeployed => {
                apigw(
                    &router,
                    &format!("UpdateMethod({})", row.part),
                    "PATCH",
                    &format!(
                        "/restapis/{api}/resources/{resource_id}/methods/{}",
                        row.verb
                    ),
                    Some(json!({
                        "patchOperations": [
                            { "op": "replace", "path": "/authorizationType", "value": AWS_IAM },
                        ],
                    })),
                    200,
                )
                .await;
            }
            HowItCame::PutAgainAndRedeployed => {
                apigw(
                    &router,
                    &format!("DeleteMethod({})", row.part),
                    "DELETE",
                    &format!(
                        "/restapis/{api}/resources/{resource_id}/methods/{}",
                        row.verb
                    ),
                    None,
                    204,
                )
                .await;
                method_with_integration(
                    &router,
                    &api,
                    resource_id,
                    row.verb,
                    json!({ "authorizationType": AWS_IAM }),
                    integration.clone(),
                )
                .await;
            }
        }
    }
    deploy(&router, &api).await;

    for (row, resource_id) in ROWS.iter().zip(&resources) {
        let case = row.case;
        // ROUND TRIP: the authorization the api now holds for the method, read back through
        // that service's own read — which is what the deployment above snapshotted.
        assert_eq!(
            reported_authorization(&router, &api, resource_id, row.verb).await,
            AWS_IAM,
            "case {case:?}: expected GetMethod to report the authorization the method now \
             carries"
        );
        let answered = invoke(&router, &api, row.verb, row.path, &[], Bytes::new()).await;
        assert_eq!(
            answered.status,
            403,
            "case {case:?} ({} {}): expected the unsigned request to be refused 403, got {} \
             with {:?}",
            row.verb,
            row.path,
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.json(),
            json!({ "message": MISSING_TOKEN }),
            "case {case:?}: expected the fixed refusal body, got {:?}",
            answered.text()
        );
        // The integration was never performed, which is what makes the refusal a gate rather
        // than a wrong status over a backend that ran.
        assert!(
            !answered.text().contains(REPLY),
            "case {case:?}: expected the function never to have answered, got {:?}",
            answered.text()
        );
    }
}

/// `CreateDeployment` onto this suite's stage, which points that stage at the snapshot taken
/// now — the api's methods as they stand at this instant.
async fn deploy(router: &MultiServiceRouter, api: &str) {
    apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
}

/// The one way a method comes to be `AWS_IAM` that no control-plane call of the api wrote: a
/// DEFINITION put over the api, which replaces the method with the one the document states.
///
/// RULE (the suite's, over this path): a method the definition states `AWS_IAM` for is the
/// method the stage then serves, so the unsigned request it admitted while the method was open
/// is refused once the api is redeployed from that definition — and the function is not
/// invoked.
#[tokio::test]
async fn a_definition_put_over_an_open_method_closes_it_once_the_api_is_redeployed() {
    let router = crate::proxy_event_call_facts::emulator();
    let function = created_function(&router, FUNCTION, ECHO_HANDLER, HANDLER_SOURCE).await;
    grant(&router, "every method", FUNCTION, "apigateway-invoke", &[]).await;
    let api = member(
        "CreateRestApi",
        &apigw(
            &router,
            "CreateRestApi",
            "POST",
            "/restapis",
            Some(json!({ "name": "iam-definition-over-an-open-method" })),
            201,
        )
        .await,
        "id",
    );
    let root = root_resource(&router, &api).await;
    let ping = resource(&router, &api, &root, "ping").await;
    let integration = json!({
        "type": "AWS_PROXY",
        // `integrationHttpMethod` travels under its `jsonName`, which is what
        // `smithy_query(query="operation", operation="PutIntegration")` reports.
        "httpMethod": "POST",
        "uri": invocation_uri(&function),
    });
    method_with_integration(
        &router,
        &api,
        &ping,
        "GET",
        json!({ "authorizationType": OPEN }),
        integration,
    )
    .await;
    deploy(&router, &api).await;
    let served = invoke(&router, &api, "GET", "/ping", &[], Bytes::new()).await;
    assert_eq!(
        served.status,
        200,
        "case \"the open method before the definition is put\": expected HTTP 200, got {} \
         with {:?}",
        served.status,
        served.text()
    );

    // The definition states the SAME method under API Gateway's own authorization extension,
    // with the same integration — so what the put changes is the authorization alone.
    let definition = json!({
        "swagger": "2.0",
        "info": { "title": "iam-definition-over-an-open-method", "version": "2026-01-01" },
        "paths": {
            "/ping": {
                "get": {
                    "responses": { "200": { "description": "ok" } },
                    "x-amazon-apigateway-auth": { "type": "aws_iam" },
                    "x-amazon-apigateway-integration": {
                        "type": "aws_proxy",
                        "httpMethod": "POST",
                        "uri": invocation_uri(&function),
                    },
                },
            },
        },
    })
    .to_string();
    let answered = crate::proxy_event_call_facts::dispatch(
        &router,
        "PUT",
        &format!("apigateway.{}.amazonaws.com", REGION),
        &format!("/restapis/{api}?mode=overwrite"),
        &[
            ("content-type", "application/json"),
            (
                "authorization",
                &crate::proxy_event_call_facts::authorization("apigateway"),
            ),
        ],
        Bytes::from(definition),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "setup PutRestApi: expected HTTP 200, got {} with {:?}",
        answered.status,
        answered.text()
    );
    deploy(&router, &api).await;

    let refused = invoke(&router, &api, "GET", "/ping", &[], Bytes::new()).await;
    assert_eq!(
        refused.status,
        403,
        "case \"the method the definition closed\": expected the unsigned request to be \
         refused 403, got {} with {:?}",
        refused.status,
        refused.text()
    );
    assert_eq!(
        refused.json(),
        json!({ "message": MISSING_TOKEN }),
        "case \"the method the definition closed\": expected the fixed refusal body, got {:?}",
        refused.text()
    );
    assert!(
        !refused.text().contains(REPLY),
        "case \"the method the definition closed\": expected the function never to have \
         answered, got {:?}",
        refused.text()
    );
}

/// The `authorizationType` a method of `api` reports, read through `GetMethod`.
async fn reported_authorization(
    router: &MultiServiceRouter,
    api: &str,
    resource_id: &str,
    verb: &str,
) -> String {
    let read = apigw(
        router,
        "GetMethod",
        "GET",
        &format!("/restapis/{api}/resources/{resource_id}/methods/{verb}"),
        None,
        200,
    )
    .await;
    read.get("authorizationType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
