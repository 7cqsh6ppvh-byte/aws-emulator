// SPDX-License-Identifier: CC0-1.0

//! Whose WORKLOAD IDENTITY a token mint of the AgentCore identity plane is made for.
//!
//! THE RULE under test: every mint of this plane resolves the workload identity its
//! `workloadName` names against the plane that OWNS workload identities — this plane creates
//! none — and a name the caller's account does not hold is refused `AccessDeniedException`
//! (HTTP 403) with the one fixed sentence AWS words that condition with, decided BEFORE
//! anything the request presents is read and before anything is minted. An identity that is
//! not the caller's is a permanent authorization failure: a client told to refresh its token
//! instead would retry forever.
//!
//! The rows span what the rule generalises over: WHICH mint is called (the workload's own,
//! the one acting for a user id, the one acting for a presented JWT), WHY no identity
//! resolves (a name nothing created, one differing only in case, one deleted since), and —
//! for the JWT mint — what the request PRESENTS beside it (a token inside its window, one
//! whose window has closed, one that is no token at all), because the identity is decided
//! before any of them.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so the routes, the status codes and the `restJson1` error bodies are exercised and
//! not just the handler functions.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;
use std::time::SystemTime;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control;

/// The region every case signs for.
const REGION: &str = "us-east-1";

/// The sentence AWS refuses a call made for an identity the caller account does not hold
/// with: fixed text carrying no part of the request. Spelled out here rather than read off
/// the emulator, so the assertion states the expectation instead of restating the code.
const NOT_THE_CALLERS: &str = "Workload Identity does not belong to caller account";

/// The identity the account HOLDS in every case below.
const HELD: &str = "demo.agent";

/// The three mint routes of this plane (source: smithy_query query="operation"
/// operation="GetWorkloadAccessToken,GetWorkloadAccessTokenForUserId,\
/// GetWorkloadAccessTokenForJWT": `http`).
const WORKLOAD_ROUTE: &str = "/identities/GetWorkloadAccessToken";
const USER_ID_ROUTE: &str = "/identities/GetWorkloadAccessTokenForUserId";
const JWT_ROUTE: &str = "/identities/GetWorkloadAccessTokenForJWT";

/// The emulator: the identity plane under test plus the CONTROL plane that owns workload
/// identities, over one shared engine, exactly as the router mounts them.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(control::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Send one request and return its status and parsed JSON body.
async fn post(router: &MultiServiceRouter, route: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://bedrock-agentcore.{REGION}.amazonaws.com{route}"
        ))
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
                 aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `CreateWorkloadIdentity` on the CONTROL plane, which is how an account comes to hold one.
async fn create_identity(router: &MultiServiceRouter, name: &str) {
    let (status, created) = post(
        router,
        "/identities/CreateWorkloadIdentity",
        json!({"name": name}),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: CreateWorkloadIdentity({name:?}) must answer 201, got {status} with {created:?}"
    );
}

/// `DeleteWorkloadIdentity` on the CONTROL plane, so the account stops holding one.
async fn delete_identity(router: &MultiServiceRouter, name: &str) {
    let (status, deleted) = post(
        router,
        "/identities/DeleteWorkloadIdentity",
        json!({"name": name}),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "setup: DeleteWorkloadIdentity({name:?}) must succeed, got {status} with {deleted:?}"
    );
}

/// `time` as RFC 7519 §2's NumericDate — whole seconds since the epoch.
fn numeric_date(time: SystemTime) -> i64 {
    i64::try_from(
        time.duration_since(SystemTime::UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_secs(),
    )
    .expect("the instant fits an i64")
}

/// A compact JWS carrying `claims`, with a JOSE header naming a signing algorithm and a
/// non-empty signature segment: the form a caller presents as its identity provider's token.
fn presented(claims: &Value) -> String {
    format!(
        "{}.{}.{}",
        service_common::jwt::encode_base64url(br#"{"alg":"RS256","typ":"JWT","kid":"k1"}"#),
        service_common::jwt::encode_base64url(claims.to_string().as_bytes()),
        service_common::jwt::encode_base64url(b"presented-signature")
    )
}

/// How many issuances this service holds — the check that a refused call minted nothing.
fn issuance_count(engine: &engine::InMemoryEngine) -> usize {
    let state = agentcore::state::service_state(engine).expect("the service state");
    let store = state.lock();
    store.workload_access_tokens.len()
}

/// Every mint refuses an identity the account does not hold with the one fixed sentence, and
/// records nothing — whichever mint it is and whatever the request presents beside the name.
#[tokio::test]
async fn a_mint_for_an_identity_the_account_does_not_hold_is_refused_with_403() {
    let (router, engine) = emulator();
    create_identity(&router, HELD).await;
    create_identity(&router, "doomed.agent").await;
    delete_identity(&router, "doomed.agent").await;
    let seconds = numeric_date(SystemTime::now());
    let live = presented(&json!({ "sub": "user-1", "exp": seconds + 600 }));
    let expired = presented(&json!({ "sub": "user-1", "exp": seconds - 3_600 }));

    // (case, the route, the name the request carried, what it presented beside it)
    let rows: Vec<(&str, &str, String, Value)> = vec![
        (
            "the workload's own mint, a name nothing created",
            WORKLOAD_ROUTE,
            "ghost.agent".to_string(),
            Value::Null,
        ),
        (
            "the workload's own mint, a name differing only in case",
            WORKLOAD_ROUTE,
            HELD.to_ascii_uppercase(),
            Value::Null,
        ),
        (
            "the workload's own mint, an identity deleted since",
            WORKLOAD_ROUTE,
            "doomed.agent".to_string(),
            Value::Null,
        ),
        (
            "the mint acting for a user id",
            USER_ID_ROUTE,
            "ghost.agent".to_string(),
            json!({"userId": "user-1"}),
        ),
        (
            "the JWT mint, presenting a token inside its window",
            JWT_ROUTE,
            "ghost.agent".to_string(),
            json!({"userToken": live}),
        ),
        (
            // The identity is decided BEFORE the presented token is read, so a closed
            // window does not turn this into the retryable 401 of an expired token.
            "the JWT mint, presenting a token whose window has closed",
            JWT_ROUTE,
            "ghost.agent".to_string(),
            json!({"userToken": expired}),
        ),
        (
            "the JWT mint, presenting a token this plane cannot read at all",
            JWT_ROUTE,
            "ghost.agent".to_string(),
            json!({"userToken": "abc.def.ghi"}),
        ),
    ];

    for (case, route, workload, presented) in rows {
        let mut body = json!({"workloadName": workload});
        if let Some(members) = presented.as_object() {
            for (name, value) in members {
                body[name] = value.clone();
            }
        }
        let (status, refused) = post(&router, route, body).await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected HTTP 403, got {status} with {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "AccessDeniedException",
            "case {case:?}: expected AccessDeniedException, got {refused:?}"
        );
        assert_eq!(
            message(&refused),
            NOT_THE_CALLERS,
            "case {case:?}: expected {NOT_THE_CALLERS:?}, got {:?}",
            message(&refused)
        );
        assert!(
            !message(&refused).contains(&workload),
            "case {case:?}: the refusal must not echo the name the request carried, got {:?}",
            message(&refused)
        );
        assert!(
            refused.get("workloadAccessToken").is_none(),
            "case {case:?}: a refused mint must hand out no token, got {refused:?}"
        );
        assert_eq!(
            issuance_count(&engine),
            0,
            "case {case:?}: a refused mint must record no issuance"
        );
    }
}

/// The identity the account DOES hold is minted for by all three mints, which is what makes
/// the refusals above about the identity and not about the calls.
#[tokio::test]
async fn a_mint_for_an_identity_the_account_holds_is_served() {
    let (router, engine) = emulator();
    create_identity(&router, HELD).await;
    let seconds = numeric_date(SystemTime::now());

    // (case, the route, what the request carries beside the name)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("the workload's own mint", WORKLOAD_ROUTE, Value::Null),
        (
            "the mint acting for a user id",
            USER_ID_ROUTE,
            json!({"userId": "user-1"}),
        ),
        (
            "the JWT mint",
            JWT_ROUTE,
            json!({"userToken": presented(&json!({ "sub": "user-1", "exp": seconds + 600 }))}),
        ),
    ];

    let mut served = 0usize;
    for (case, route, carried) in rows {
        let mut body = json!({"workloadName": HELD});
        if let Some(members) = carried.as_object() {
            for (name, value) in members {
                body[name] = value.clone();
            }
        }
        let (status, answered) = post(&router, route, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {answered:?}"
        );
        assert!(
            !answered
                .get("workloadAccessToken")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .is_empty(),
            "case {case:?}: expected a minted token, got {answered:?}"
        );
        served += 1;
        assert_eq!(
            issuance_count(&engine),
            served,
            "case {case:?}: expected one recorded issuance per minted token"
        );
    }
}

/// For an identity the account HOLDS, the presented token is what decides the JWT mint: a
/// token whose window has closed is the modelled 401 of its own class, not the 403 above.
#[tokio::test]
async fn a_held_identity_is_refused_on_the_token_it_presents() {
    let (router, _engine) = emulator();
    create_identity(&router, HELD).await;
    let seconds = numeric_date(SystemTime::now());

    let (status, refused) = post(
        &router,
        JWT_ROUTE,
        json!({
            "workloadName": HELD,
            "userToken": presented(&json!({ "sub": "user-1", "exp": seconds - 3_600 })),
        }),
    )
    .await;
    assert_eq!(
        status, 401,
        "expected the token's own class for a held identity, got {status} with {refused:?}"
    );
    assert_eq!(
        error_code(&refused),
        "UnauthorizedException",
        "expected UnauthorizedException, got {refused:?}"
    );
    assert_ne!(
        message(&refused),
        NOT_THE_CALLERS,
        "expected the token's own sentence, got the identity's"
    );
}
