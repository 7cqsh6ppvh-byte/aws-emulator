// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the RESOURCES a `PutResourcePolicy` document may name.
//!
//! RULE under test: **a resource-based policy is the document ON the resource its
//! `resourceArn` addresses, so its statement block names exactly that one resource ARN: a
//! document whose statements name any other resource, more than one resource, a wildcard, or
//! no resource at all is refused with HTTP 400 `ValidationException` and the sentence "Policy
//! statement block must contain exactly one resource ARN that matches the provided resource
//! ARN", and nothing is stored.**
//!
//! Why it matters: a client that mis-scopes a resource policy — pointing it at a whole
//! resource type, or at the wrong resource — otherwise gets silent success, and the account
//! is left carrying an authorization document broader than the one the caller asked for while
//! every read reports a healthy resource.
//!
//! The rows differ along what the rule generalises over: WHICH way the statement's resources
//! miss the addressed resource (a type-wide wildcard, the bare `*` the policy language
//! admits, another resource of the same type, a resource of another type, a resource of
//! another account, the resource ARN with its own suffix extended, two resources one of which
//! is the right one, the same ARN twice in two statements, and no resource element at all),
//! which TYPE of resource the document is being attached to (both families this suite
//! creates), and — for the accepted control rows — whether the one ARN is named in one
//! statement or in each of two.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the tests sign for.
const REGION: &str = "us-east-1";

/// The account id every emulated ARN carries (`engine::mock_account_id`).
const ACCOUNT: &str = "000000000000";

/// How a document that does not name exactly the resource it is attached to is refused.
const MISMATCHED_RESOURCE: &str =
    "Policy statement block must contain exactly one resource ARN that matches the provided \
     resource ARN";

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service, which is what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/bedrock-agentcore/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The ARN form, percent-encoded as a client encodes a non-greedy `@httpLabel`.
fn resource_policy_uri(arn: &str) -> String {
    format!(
        "/resourcepolicy/{}",
        arn.replace(':', "%3A").replace('/', "%2F")
    )
}

async fn put_policy(router: &MultiServiceRouter, arn: &str, policy: &str) -> (u16, Value) {
    send(
        router,
        "PUT",
        &resource_policy_uri(arn),
        Some(&json!({"policy": policy})),
    )
    .await
}

async fn get_policy(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    send(router, "GET", &resource_policy_uri(arn), None).await
}

/// The error code `restJson1` puts in `__type` / `x-amzn-errortype`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create an agent runtime and answer its ARN.
async fn create_runtime(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = send(
        router,
        "PUT",
        "/runtimes/",
        Some(&json!({
            "agentRuntimeName": name,
            "agentRuntimeArtifact": {"containerConfiguration": {
                "containerUri": "public.ecr.aws/agentcore/demo:v1"
            }},
            "roleArn": "arn:aws:iam::000000000000:role/AgentRole",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the agent runtime a policy case attaches to is created, got {status} ({created})"
    );
    text(&created, "agentRuntimeArn")
}

/// Create a gateway and answer its ARN.
async fn create_gateway(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = send(
        router,
        "POST",
        "/gateways/",
        Some(&json!({
            "name": name,
            "roleArn": "arn:aws:iam::000000000000:role/GatewayRole",
            "authorizerType": "AWS_IAM",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: the gateway a policy case attaches to is created, got {status} ({created})"
    );
    text(&created, "gatewayArn")
}

/// A one-statement document whose `Resource` element is `resource`, which may be a string or
/// a list of them — both forms the policy language admits for that element.
fn document(sid: &str, resource: Value) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": sid,
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
            "Action": "bedrock-agentcore:InvokeGateway",
            "Resource": resource,
        }],
    })
    .to_string()
}

/// A document carrying no `Resource` element at all, which the policy language itself admits
/// in a resource-based document.
fn document_without_a_resource(sid: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": sid,
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
            "Action": "bedrock-agentcore:InvokeGateway",
        }],
    })
    .to_string()
}

/// A two-statement document, each statement naming `resource`.
fn two_statements(first: Value, second: Value) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "First",
                "Effect": "Allow",
                "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
                "Action": "bedrock-agentcore:InvokeGateway",
                "Resource": first,
            },
            {
                "Sid": "Second",
                "Effect": "Deny",
                "Principal": "*",
                "Action": "bedrock-agentcore:DeleteGateway",
                "Resource": second,
            },
        ],
    })
    .to_string()
}

/// Which family the document under test is attached to.
#[derive(Debug, Clone, Copy)]
enum Attached {
    AgentRuntime,
    Gateway,
}

/// One row: the document built around the ARN it is attached to, and whether that document
/// names exactly that resource.
struct Row {
    case: &'static str,
    attached: Attached,
    /// Built from the ARN of the resource the document is attached to, and from the ARN of
    /// ANOTHER resource of the same family the setup also created.
    build: fn(&str, &str) -> String,
    accepted: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the resource's own ARN, in one statement",
            attached: Attached::Gateway,
            build: |own, _| document("Own", json!(own)),
            accepted: true,
        },
        Row {
            case: "the resource's own ARN in each of two statements",
            attached: Attached::Gateway,
            build: |own, _| two_statements(json!(own), json!(own)),
            accepted: true,
        },
        Row {
            case: "the resource's own ARN as a one-element list",
            attached: Attached::AgentRuntime,
            build: |own, _| document("OwnAsList", json!([own])),
            accepted: true,
        },
        Row {
            case: "the account and region wildcard of the resource's own type",
            attached: Attached::Gateway,
            build: |_, _| {
                document(
                    "TypeWildcard",
                    json!(format!(
                        "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:gateway/*"
                    )),
                )
            },
            accepted: false,
        },
        Row {
            case: "the bare wildcard the policy language admits",
            attached: Attached::Gateway,
            build: |_, _| document("AnyResource", json!("*")),
            accepted: false,
        },
        Row {
            case: "another resource of the same family",
            attached: Attached::Gateway,
            build: |_, other| document("Sibling", json!(other)),
            accepted: false,
        },
        Row {
            case: "another resource of the same family, attached to a runtime",
            attached: Attached::AgentRuntime,
            build: |_, other| document("Sibling", json!(other)),
            accepted: false,
        },
        Row {
            case: "a resource of another type of this service",
            attached: Attached::Gateway,
            build: |_, _| {
                document(
                    "OtherType",
                    json!(format!(
                        "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:memory/probe-0123456789"
                    )),
                )
            },
            accepted: false,
        },
        Row {
            case: "the same resource id under another account",
            attached: Attached::Gateway,
            build: |own, _| {
                document(
                    "OtherAccount",
                    json!(own.replace(ACCOUNT, "123456789012")),
                )
            },
            accepted: false,
        },
        Row {
            case: "the resource's own ARN with its resource part extended",
            attached: Attached::Gateway,
            build: |own, _| document("Extended", json!(format!("{own}-extended"))),
            accepted: false,
        },
        Row {
            case: "two resources, one of them the right one",
            attached: Attached::Gateway,
            build: |own, other| document("TwoResources", json!([own, other])),
            accepted: false,
        },
        Row {
            case: "two statements naming two different resources",
            attached: Attached::Gateway,
            build: |own, other| two_statements(json!(own), json!(other)),
            accepted: false,
        },
        Row {
            case: "no resource element at all",
            attached: Attached::Gateway,
            build: |_, _| document_without_a_resource("NoResource"),
            accepted: false,
        },
        Row {
            case: "a body that is no policy document at all",
            attached: Attached::Gateway,
            build: |_, _| "not a policy".to_string(),
            accepted: false,
        },
    ]
}

/// RULE: a document is stored only when its statement block names exactly the resource it is
/// attached to; every other document is refused in the one sentence, and the resource keeps
/// whatever it carried.
#[tokio::test]
async fn a_resource_policy_names_exactly_the_resource_it_is_attached_to() {
    for (index, row) in rows().into_iter().enumerate() {
        let router = router();
        let case = row.case;
        let (own, other) = match row.attached {
            Attached::AgentRuntime => (
                create_runtime(&router, &format!("scoped_runtime{index}")).await,
                create_runtime(&router, &format!("other_runtime{index}")).await,
            ),
            Attached::Gateway => (
                create_gateway(&router, &format!("scopedgateway{index}")).await,
                create_gateway(&router, &format!("othergateway{index}")).await,
            ),
        };
        let policy = (row.build)(&own, &other);

        let (status, answer) = put_policy(&router, &own, &policy).await;
        if row.accepted {
            assert_eq!(
                (status, text(&answer, "policy")),
                (201, policy.clone()),
                "case {case:?}: expected HTTP 201 reporting the stored document, got {status} \
                 ({answer})"
            );
            let (status, read) = get_policy(&router, &own).await;
            assert_eq!(
                (status, text(&read, "policy")),
                (200, policy.clone()),
                "case {case:?}: expected the read to report the stored document, got {status} \
                 ({read})"
            );
            continue;
        }

        assert_eq!(
            (
                status,
                error_code(&answer).as_str(),
                text(&answer, "message")
            ),
            (400, "ValidationException", MISMATCHED_RESOURCE.to_string()),
            "case {case:?}: expected HTTP 400 ValidationException {MISMATCHED_RESOURCE:?}, got \
             {status} {} ({answer})",
            error_code(&answer)
        );

        // Nothing was stored: the resource still carries no document, so the read answers
        // for it with its optional member absent.
        let (status, read) = get_policy(&router, &own).await;
        assert_eq!(
            (status, read.get("policy").cloned()),
            (200, None),
            "case {case:?}: a refused document is not stored, got {status} ({read})"
        );
    }
}

/// RULE (the same rule on a REPLACEMENT): a resource already carrying a well-scoped document
/// keeps it when a mis-scoped replacement is refused — the refusal is judged before anything
/// is written.
#[tokio::test]
async fn a_refused_replacement_leaves_the_stored_document_in_place() {
    let router = router();
    let gateway = create_gateway(&router, "replacedgateway").await;
    let other = create_gateway(&router, "otherreplacedgw").await;

    let stored = document("Stored", json!(gateway.clone()));
    let (status, written) = put_policy(&router, &gateway, &stored).await;
    assert_eq!(
        status, 201,
        "setup: the well-scoped document is stored, got {status} ({written})"
    );

    for (case, replacement) in [
        (
            "a replacement naming another resource",
            document("Replacement", json!(other.clone())),
        ),
        (
            "a replacement naming the type-wide wildcard",
            document(
                "Replacement",
                json!(format!(
                    "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:gateway/*"
                )),
            ),
        ),
    ] {
        let (status, refused) = put_policy(&router, &gateway, &replacement).await;
        assert_eq!(
            (
                status,
                error_code(&refused).as_str(),
                text(&refused, "message")
            ),
            (400, "ValidationException", MISMATCHED_RESOURCE.to_string()),
            "case {case:?}: expected HTTP 400 ValidationException {MISMATCHED_RESOURCE:?}, got \
             {status} ({refused})"
        );
        let (status, read) = get_policy(&router, &gateway).await;
        assert_eq!(
            (status, text(&read, "policy")),
            (200, stored.clone()),
            "case {case:?}: the stored document is untouched, got {status} ({read})"
        );
    }
}
