// SPDX-License-Identifier: CC0-1.0

//! The refusal a write of a gateway's rate limits earns when the gateway ALREADY holds a
//! limit scoped by the dimension keys the write submits — `CreateGatewayRateLimit` and
//! `BatchPutGatewayRateLimits`, end to end over HTTP.
//!
//! RULE under test: **a write that would leave one gateway holding two rate limits scoped by
//! the same dimension keys is refused with HTTP 400 `ValidationException` and the message "A
//! limit with dimensionKeys [<keys>] already exists for this gateway", naming the keys the
//! write submitted — and nothing is written.** The keys are compared as a SET, so the same
//! keys in another order are the same scope ("Must be unique per gateway—no two rate limits
//! can share the same dimension keys",
//! `smithy_query(query="doc", shape="CreateGatewayRateLimitRequest", member="dimensionKeys")`).
//!
//! Why it matters: a client branching on the status and the error code of a create takes the
//! "already there" branch on exactly this refusal — an idempotent create, or a deployment
//! that reports a limit that is already in force — and operators grep the message for the
//! keys that collided. A different code, or a sentence that names something else, sends both
//! the wrong way.
//!
//! The rows differ along what the rule generalises over: how many dimension keys the scope
//! has (one, two, three), which keys they are (four entries of `DimensionKey`'s published
//! catalogue), whether the second write submits them in the SAME order or a permuted one,
//! whether it names an id of its own or leaves one to be generated, and which operation makes
//! the write (the single create, and the batch write over a limit the gateway already held).

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the rows sign for.
const REGION: &str = "us-east-1";

/// A role ARN inside `RoleArn`'s pattern `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/GatewayRole";

/// The settle span `src/state.rs` gives the gateway family's clock-owed transitions, plus
/// slack, so a row starts from a gateway that has settled.
const PAST_SETTLE: Duration = Duration::from_millis(900);

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service, which is what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
         aws4_request, SignedHeaders=host, Signature=abc"
    )
}

/// One answer: the HTTP status and the parsed body.
struct Answer {
    status: u16,
    body: Value,
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> Answer {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.us-east-1.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        body: if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        },
    }
}

/// The error code `restJson1` puts in the body's `__type`.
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

/// A rate configuration: `RateConfig` needs a rate in 0..10000000 and a `Period` of
/// `second | minute` (`smithy_query(query="shape", shape="Period")`).
fn rate(value: f64) -> Value {
    json!([{"rate": value, "period": "second"}])
}

/// One rule entry naming every dimension `keys` declares, which is what a rule entry's
/// dimensions must be ("Keys must match the parent rate limit's dimension keys").
fn entry(keys: &[&str]) -> Value {
    let dimensions: serde_json::Map<String, Value> = keys
        .iter()
        .map(|key| ((*key).to_string(), json!("any")))
        .collect();
    json!({"dimensions": Value::Object(dimensions), "requests": rate(5.0)})
}

/// A `CreateGatewayRateLimit` body scoped by `keys`.
fn create_body(rate_limit_id: Option<&str>, keys: &[&str]) -> Value {
    let mut body = json!({"dimensionKeys": keys, "entries": [entry(keys)]});
    if let Some(rate_limit_id) = rate_limit_id {
        body["rateLimitId"] = json!(rate_limit_id);
    }
    body
}

/// A `BatchPutGatewayRateLimits` body submitting one entry per element of `scopes`.
fn batch_body(scopes: &[(Option<&str>, Vec<&str>)]) -> Value {
    let entries: Vec<Value> = scopes
        .iter()
        .map(|(rate_limit_id, keys)| create_body(*rate_limit_id, keys))
        .collect();
    json!({"rateLimits": entries})
}

/// The sentence a write that doubles a held scope is refused with: fixed text around the
/// dimension keys the write submitted, listed as the request carried them.
fn already_exists(keys: &[&str]) -> String {
    format!(
        "A limit with dimensionKeys [{}] already exists for this gateway",
        keys.join(", ")
    )
}

async fn create_rate_limit(router: &MultiServiceRouter, gateway: &str, body: &Value) -> Answer {
    send(
        router,
        "POST",
        &format!("/gateways/{gateway}/rate-limits"),
        Some(body),
    )
    .await
}

async fn batch_put(router: &MultiServiceRouter, gateway: &str, body: &Value) -> Answer {
    send(
        router,
        "PUT",
        &format!("/gateways/{gateway}/rate-limits/batch"),
        Some(body),
    )
    .await
}

async fn list_rate_limits(router: &MultiServiceRouter, gateway: &str) -> Answer {
    send(router, "GET", &format!("/gateways/{gateway}/rate-limits"), None).await
}

/// Create a gateway and hand back its `gatewayId`, waited out past the span its create owes.
async fn settled_gateway(router: &MultiServiceRouter, name: &str) -> String {
    let created = send(
        router,
        "POST",
        "/gateways/",
        Some(&json!({"name": name, "roleArn": ROLE_ARN, "authorizerType": "AWS_IAM"})),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "setup {name:?}: expected HTTP 202 from CreateGateway, got {} ({})",
        created.status, created.body
    );
    let gateway_id = text(&created.body, "gatewayId");
    tokio::time::sleep(PAST_SETTLE).await;
    gateway_id
}

/// One row: the scope a gateway already holds and the scope a second write submits.
struct Row {
    case: &'static str,
    gateway: &'static str,
    /// The dimension keys the held limit is scoped by.
    held: Vec<&'static str>,
    /// The dimension keys the second write submits — the same SET, possibly reordered.
    submitted: Vec<&'static str>,
    /// The id the second write names, or `None` to leave one to be generated.
    rate_limit_id: Option<&'static str>,
}

/// Every `dimensionKeys` value below is from `DimensionKey`'s own published catalogue —
/// `targetName | toolName | qualifiedModelId | $.context.iam.principal |
/// $.context.iam.sourceIdentity | $.context.jwt.<claim> | $.context.request.header.<header> |
/// $.context.request.body.<path>` (`smithy_query(query="shape", shape="DimensionKeys")`) —
/// including entries no recorded request used.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one key, submitted again under another id",
            gateway: "heldscopeonekey",
            held: vec!["targetName"],
            submitted: vec!["targetName"],
            rate_limit_id: Some("second-limit"),
        },
        Row {
            case: "one key, the second write leaving its id to be generated",
            gateway: "heldscopegeneratedid",
            held: vec!["toolName"],
            submitted: vec!["toolName"],
            rate_limit_id: None,
        },
        Row {
            case: "two keys, submitted in the same order",
            gateway: "heldscopetwokeys",
            held: vec!["targetName", "toolName"],
            submitted: vec!["targetName", "toolName"],
            rate_limit_id: Some("second-limit"),
        },
        Row {
            case: "two keys, submitted in the other order, which is the same scope",
            gateway: "heldscopepermuted",
            held: vec!["targetName", "toolName"],
            submitted: vec!["toolName", "targetName"],
            rate_limit_id: Some("second-limit"),
        },
        Row {
            case: "three keys, one of them a JWT claim",
            gateway: "heldscopethreekeys",
            held: vec!["qualifiedModelId", "$.context.jwt.sub", "targetName"],
            submitted: vec!["qualifiedModelId", "$.context.jwt.sub", "targetName"],
            rate_limit_id: Some("second-limit"),
        },
        Row {
            case: "one key naming an IAM principal",
            gateway: "heldscopeiamprincipal",
            held: vec!["$.context.iam.principal"],
            submitted: vec!["$.context.iam.principal"],
            rate_limit_id: Some("second-limit"),
        },
    ]
}

/// RULE: the single create is refused when the gateway already holds the scope, in the one
/// sentence naming the keys the create submitted — and the gateway keeps exactly the limit it
/// had.
#[tokio::test]
async fn a_create_over_a_held_scope_is_refused_and_writes_nothing() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let gateway_id = settled_gateway(&router, row.gateway).await;

        let held = create_rate_limit(
            &router,
            &gateway_id,
            &create_body(Some("holds-the-scope"), &row.held),
        )
        .await;
        assert_eq!(
            held.status, 201,
            "case {case:?}: setup expected HTTP 201 from CreateGatewayRateLimit, got {} ({})",
            held.status, held.body
        );

        let refused = create_rate_limit(
            &router,
            &gateway_id,
            &create_body(row.rate_limit_id, &row.submitted),
        )
        .await;
        assert_eq!(
            (
                refused.status,
                error_code(&refused.body).as_str(),
                text(&refused.body, "message")
            ),
            (
                400,
                "ValidationException",
                already_exists(&row.submitted)
            ),
            "case {case:?}: expected HTTP 400 ValidationException {:?}, got {} {} ({})",
            already_exists(&row.submitted),
            refused.status,
            error_code(&refused.body),
            refused.body
        );

        // Nothing was written: the gateway still holds exactly the one limit it had.
        let listed = list_rate_limits(&router, &gateway_id).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected HTTP 200 from ListGatewayRateLimits, got {} ({})",
            listed.status, listed.body
        );
        let ids: Vec<String> = listed.body["rateLimits"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| text(entry, "rateLimitId"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            ids,
            vec!["holds-the-scope".to_string()],
            "case {case:?}: the refused create wrote nothing, got {}",
            listed.body
        );
    }
}

/// RULE (the same rule on the other write): the batch write is refused for the same reason
/// when an entry under an id of its own would double a scope the gateway already HOLDS, and
/// the batch writes nothing.
#[tokio::test]
async fn a_batch_that_doubles_a_scope_is_refused_and_writes_nothing() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let gateway_id = settled_gateway(&router, row.gateway).await;

        let held = create_rate_limit(
            &router,
            &gateway_id,
            &create_body(Some("holds-the-scope"), &row.held),
        )
        .await;
        assert_eq!(
            held.status, 201,
            "case {case:?}: setup expected HTTP 201 from CreateGatewayRateLimit, got {} ({})",
            held.status, held.body
        );

        let refused = batch_put(
            &router,
            &gateway_id,
            &batch_body(&[(Some("doubles-the-scope"), row.submitted.clone())]),
        )
        .await;
        assert_eq!(
            (refused.status, error_code(&refused.body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the batch refused 400 ValidationException, got {} {} ({})",
            refused.status,
            error_code(&refused.body),
            refused.body
        );
        assert!(
            text(&refused.body, "message").contains("already exists for this gateway"),
            "case {case:?}: expected the batch refusal to say the scope is already held, got {}",
            refused.body
        );

        let listed = list_rate_limits(&router, &gateway_id).await;
        let ids: Vec<String> = listed.body["rateLimits"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| text(entry, "rateLimitId"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            ids,
            vec!["holds-the-scope".to_string()],
            "case {case:?}: the refused batch wrote nothing, got {}",
            listed.body
        );
    }
}

/// RULE: a scope the gateway does NOT hold is written — the refusal is about the set the
/// gateway holds, not about writing a second limit at all.
#[tokio::test]
async fn a_second_limit_over_another_scope_is_written() {
    let router = router();
    let case = "a second limit scoped by other keys";
    let gateway_id = settled_gateway(&router, "heldscopecontrol").await;

    for (index, keys) in [
        vec!["targetName"],
        vec!["toolName"],
        vec!["targetName", "toolName"],
        vec!["qualifiedModelId"],
    ]
    .into_iter()
    .enumerate()
    {
        let written = create_rate_limit(
            &router,
            &gateway_id,
            &create_body(Some(&format!("limit-{index}")), &keys),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case {case:?} ({keys:?}): expected HTTP 201 from CreateGatewayRateLimit, got {} ({})",
            written.status, written.body
        );
    }

    let listed = list_rate_limits(&router, &gateway_id).await;
    assert_eq!(
        listed.body["rateLimits"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        4,
        "case {case:?}: expected the gateway to hold all four scopes, got {}",
        listed.body
    );
}

/// RULE: once the limit that held the scope is GONE, the scope is free — the refusal reports
/// the set the gateway holds at that instant and nothing more.
#[tokio::test]
async fn the_scope_is_free_once_the_limit_holding_it_is_removed() {
    let router = router();
    let case = "the held limit deleted, then the scope submitted again";
    let gateway_id = settled_gateway(&router, "heldscopereleased").await;
    let keys = vec!["targetName"];

    let held = create_rate_limit(
        &router,
        &gateway_id,
        &create_body(Some("holds-the-scope"), &keys),
    )
    .await;
    assert_eq!(
        held.status, 201,
        "case {case:?}: setup expected HTTP 201, got {} ({})",
        held.status, held.body
    );
    let refused = create_rate_limit(&router, &gateway_id, &create_body(Some("second"), &keys)).await;
    assert_eq!(
        refused.status, 400,
        "case {case:?}: the scope is held, so the second write is refused, got {} ({})",
        refused.status, refused.body
    );

    let accepted = send(
        &router,
        "DELETE",
        &format!("/gateways/{gateway_id}/rate-limits/holds-the-scope"),
        None,
    )
    .await;
    assert_eq!(
        accepted.status, 200,
        "case {case:?}: expected HTTP 200 from DeleteGatewayRateLimit, got {} ({})",
        accepted.status, accepted.body
    );

    // The removal is the clock's: look again until the limit is gone rather than waiting a
    // fixed time, then the scope it held is free.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let written =
            create_rate_limit(&router, &gateway_id, &create_body(Some("second"), &keys)).await;
        if written.status == 201 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the scope was never released; last saw {} ({})",
            written.status,
            written.body
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
