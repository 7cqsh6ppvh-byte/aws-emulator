// SPDX-License-Identifier: CC0-1.0

//! What a deployed `AWS_IAM` method answers a request A RUNNING FUNCTION made with its own
//! HTTP client, and what the same function is served by an open one.
//!
//! The rule under test, one level above any one caller:
//!
//! > An api's invoke endpoint is a RESOURCE's own endpoint, so what authenticates a caller
//! > there is what that caller PRESENTS: `Method$authorizationType` is "`NONE` for open
//! > access, `AWS_IAM` for using AWS IAM permissions", and a request carrying no SigV4
//! > credential at all is refused `403` `{"message":"Missing Authentication Token"}` with the
//! > integration never performed — whoever sent it. A handler's own HTTP client is one such
//! > caller: the request it makes carries the credential IT presented and nothing else, on
//! > every addressing the stage is published at, so an unsigned one reaches the method
//! > unsigned and reads the refusal a stock client reads.
//!
//! Why it matters: a runtime that signed a handler's unsigned request on its behalf would make
//! every IAM-protected method of every api open to any code running in a function — the
//! integration would RUN and its answer be served — which is an authorization bypass no
//! `AWS_IAM` method could then be relied on. The rows therefore assert both halves: the status
//! the stage answered, and whether the backend ran at all, read out of the body it would have
//! produced.
//!
//! The rows differ along what the rule generalises over: the ADDRESSING the handler dialled
//! (the `{api-id}.execute-api.{region}.amazonaws.com` host AWS documents, and the reserved
//! path prefix a client that resolves that host nowhere is handed), the path and query within
//! the stage, the method's own `authorizationType` (the one that authenticates its caller and
//! the one that admits every request), and whether the handler PRESENTED a credential of its
//! own.
//!
//! Two services have to agree for the rule to hold — API Gateway holds the api, the method and
//! the stage; Lambda runs both the function behind the method and the one that calls it — so
//! both are mounted on this suite's own engine, over [`crate::proxy_event_call_facts`]'s
//! harness.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::proxy_event_call_facts::{
    apigw, created_function, grant, invocation_uri, lambda, member, method_with_integration,
    resource, root_resource, ECHO_HANDLER, REGION, STAGE,
};

/// The function the methods of this suite proxy to, and the function that CALLS them.
const BACKEND: &str = "in-function-caller-backend";
const CALLER: &str = "in-function-caller";

/// The reply the backend answers, which is what says the integration RAN.
const REPLY: &str = "pong";

/// The handler behind every method: the reply a served request carries.
const BACKEND_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps({"reply": "pong"}),
    }
"#;

/// The handler that CALLS the stage: it sends the request the event describes with the
/// runtime's own HTTP client and reports the status and the body it read back, whatever the
/// endpoint answered — the shape a caller of a published invoke URL reads.
const CALLER_SOURCE: &str = r#"
import urllib.error
import urllib.request


def lambda_handler(event, context):
    sent = urllib.request.Request(
        event["url"],
        method=event.get("method", "GET"),
        data=None,
        headers=event.get("headers") or {},
    )
    try:
        with urllib.request.urlopen(sent) as answer:
            return {"status": answer.status, "body": answer.read().decode("utf-8")}
    except urllib.error.HTTPError as refused:
        return {"status": refused.code, "body": refused.read().decode("utf-8")}
    except Exception as failure:
        return {"status": 0, "body": "%s: %s" % (type(failure).__name__, failure)}
"#;

/// The body API Gateway refuses a request that presented no credential with.
const MISSING_TOKEN: &str = "Missing Authentication Token";

/// The `authorizationType` spellings the two methods of this suite are put under: "NONE for
/// open access, AWS_IAM for using AWS IAM permissions"
/// (`smithy_query(query="doc", shape="Method", member="authorizationType")`).
const AWS_IAM: &str = "AWS_IAM";
const OPEN: &str = "NONE";

/// The resource path parts the two methods sit on.
const IAM_PART: &str = "iam";
const OPEN_PART: &str = "open";

/// The emulator's own endpoint a client on this machine really dials, which is why such a
/// client carries the api's endpoint in the path.
const LOCAL_ENDPOINT: &str = "127.0.0.1:9297";

/// How a row ADDRESSES the stage.
#[derive(Debug, Clone, Copy)]
enum Addressing {
    /// The api's own `{api-id}.execute-api.{region}.amazonaws.com` host, which
    /// `RestApi$disableExecuteApiEndpoint` documents as the default endpoint.
    DocumentedHost,
    /// This emulator's own endpoint with the api's endpoint carried in the reserved path
    /// prefix, which is the address it announces to a client that resolves that host nowhere.
    ReservedPrefix,
}

impl Addressing {
    /// The URL a handler dials for `path` within the stage of `api`.
    fn url(self, api: &str, path: &str) -> String {
        match self {
            Self::DocumentedHost => {
                format!("https://{api}.execute-api.{REGION}.amazonaws.com/{STAGE}{path}")
            }
            Self::ReservedPrefix => {
                format!("https://{LOCAL_ENDPOINT}/_aws/execute-api/{api}/{STAGE}{path}")
            }
        }
    }
}

/// One row: how the handler addressed the stage, the resource path it asked for, whether it
/// presented a credential of its own, and what the stage then answered.
struct Row {
    case: &'static str,
    addressing: Addressing,
    /// The resource path within the stage, with any query it carries.
    path: &'static str,
    /// Whether the handler SIGNS the request itself, the way code reaching a data plane
    /// without an SDK client does.
    presents_a_credential: bool,
    status: u16,
    /// Whether the integration behind the method was performed, read off the reply.
    served: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "an unsigned call on the documented host, to the AWS_IAM method",
        addressing: Addressing::DocumentedHost,
        path: "/iam",
        presents_a_credential: false,
        status: 403,
        served: false,
    },
    Row {
        case: "the same call on the reserved path prefix",
        addressing: Addressing::ReservedPrefix,
        path: "/iam",
        presents_a_credential: false,
        status: 403,
        served: false,
    },
    Row {
        case: "an unsigned call to the AWS_IAM method carrying a query",
        addressing: Addressing::DocumentedHost,
        path: "/iam?page=2",
        presents_a_credential: false,
        status: 403,
        served: false,
    },
    Row {
        case: "an unsigned call on the documented host, to the open method",
        addressing: Addressing::DocumentedHost,
        path: "/open",
        presents_a_credential: false,
        status: 200,
        served: true,
    },
    Row {
        case: "an unsigned call on the reserved path prefix, to the open method",
        addressing: Addressing::ReservedPrefix,
        path: "/open",
        presents_a_credential: false,
        status: 200,
        served: true,
    },
    Row {
        case: "a call to the AWS_IAM method presenting the handler's own credential",
        addressing: Addressing::DocumentedHost,
        path: "/iam",
        presents_a_credential: true,
        status: 200,
        served: true,
    },
    Row {
        case: "the same credential presented on the reserved path prefix",
        addressing: Addressing::ReservedPrefix,
        path: "/iam",
        presents_a_credential: true,
        status: 200,
        served: true,
    },
];

/// The SigV4 presentation a handler that signs its OWN request writes: a credential scoped to
/// the signing name the invoke endpoint verifies under. The signature itself is the emulator's
/// business — this router verifies none, exactly as it verifies none for the identical request
/// made from outside the process.
fn handler_credential() -> Value {
    json!({
        "authorization": format!(
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/execute-api/\
             aws4_request, SignedHeaders=host, Signature=0000"
        ),
    })
}

/// The whole wiring: the backend, the caller, one `AWS_IAM` and one open `GET` method proxying
/// to the backend, and the deployment. Answers the api id.
async fn wired(router: &MultiServiceRouter) -> String {
    let backend = created_function(router, BACKEND, ECHO_HANDLER, BACKEND_SOURCE).await;
    created_function(router, CALLER, ECHO_HANDLER, CALLER_SOURCE).await;
    // The grant names no `SourceArn`, so every method of the api may invoke the backend: a
    // request the gate admits is SERVED, which is what makes a bypass visible here.
    grant(router, "every method", BACKEND, "apigateway-invoke", &[]).await;
    let api = member(
        "CreateRestApi",
        &apigw(
            router,
            "CreateRestApi",
            "POST",
            "/restapis",
            Some(json!({ "name": "in-function-caller-of-an-iam-method" })),
            201,
        )
        .await,
        "id",
    );
    let root = root_resource(router, &api).await;
    let integration = json!({
        "type": "AWS_PROXY",
        // `integrationHttpMethod` travels under its `jsonName`, which is what
        // `smithy_query(query="operation", operation="PutIntegration")` reports.
        "httpMethod": "POST",
        "uri": invocation_uri(&backend),
    });
    for (part, authorization) in [(IAM_PART, AWS_IAM), (OPEN_PART, OPEN)] {
        let resource_id = resource(router, &api, &root, part).await;
        method_with_integration(
            router,
            &api,
            &resource_id,
            "GET",
            json!({ "authorizationType": authorization }),
            integration.clone(),
        )
        .await;
    }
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

/// What the calling handler reported for `event`: its own `{status, body}` answer.
async fn reported(router: &MultiServiceRouter, case: &str, event: Value) -> Value {
    let answered = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{CALLER}/invocations"),
        Some(event),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: the calling invocation must be served, got {} with {:?}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        answered.header("x-amz-function-error"),
        None,
        "case {case:?}: the calling handler must return rather than raise, got {:?}",
        answered.text()
    );
    answered.json()
}

#[tokio::test]
async fn a_functions_own_request_reaches_a_method_with_the_credential_it_presented() {
    let router = crate::proxy_event_call_facts::emulator();
    let api = wired(&router).await;

    for row in ROWS {
        let case = row.case;
        let url = row.addressing.url(&api, row.path);
        let mut event = json!({ "url": url, "method": "GET" });
        if row.presents_a_credential {
            event["headers"] = handler_credential();
        }
        let answered = reported(&router, case, event).await;
        let status = answered.get("status").and_then(Value::as_u64);
        let body = answered
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            status,
            Some(u64::from(row.status)),
            "case {case:?} ({url}): expected HTTP {}, got {answered}",
            row.status
        );
        let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        if row.served {
            assert_eq!(
                parsed,
                json!({ "reply": REPLY }),
                "case {case:?}: expected the function's own reply, got {answered}"
            );
        } else {
            assert_eq!(
                parsed,
                json!({ "message": MISSING_TOKEN }),
                "case {case:?}: expected the fixed refusal body, got {answered}"
            );
            // The integration was never performed, which is what makes the refusal a gate
            // rather than a wrong status over a backend that ran.
            assert!(
                !body.contains(REPLY),
                "case {case:?}: expected the backend never to have answered, got {answered}"
            );
        }
    }
}
