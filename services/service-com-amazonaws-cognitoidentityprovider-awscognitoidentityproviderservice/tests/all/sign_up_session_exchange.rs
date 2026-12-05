// SPDX-License-Identifier: CC0-1.0

//! The session a self-service registration hands out, over the wire, driven through the
//! router exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **a registration that leaves an account owing its confirmation
//! starts a session for that exchange and answers with it — "a session Id that you can pass
//! to `ConfirmSignUp` when you want to immediately sign in your user with the `USER_AUTH`
//! flow after they complete sign-up"
//! (`smithy_query(query="doc",shape="SignUpResponse",member="Session")`) — and the
//! confirmation that presents one of that registration's own sessions continues it and
//! answers with "a session identifier that you can use to immediately sign in the confirmed
//! user" (`ConfirmSignUpResponse.Session`).** A registration that confirmed the account
//! itself leaves no confirmation to answer and so starts no session, and a value no session
//! of that registration answers to offers no immediate sign-in.
//!
//! The session is a real stored one, bounded by the app client's own `AuthSessionValidity`
//! like every other session of this service, and `SessionType` is `@length` 20..4096
//! (`smithy_query(query="shape",shape="SessionType")`), which every answered value is
//! asserted against. The rows span what the rule generalises over: a pool that verifies an
//! attribute and one that verifies none, an app client configured for choice-based sign-in
//! and one that is not, two registrations of one app client, and a confirmation presenting
//! another registration's session, a value this service never issued, or none at all.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use cognito_idp::state;

/// A request's SigV4 credential scope is what routes it to this service. The signature is
/// never checked here: the suite turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// `SessionType`'s modelled length window.
const SESSION_MINIMUM: usize = 20;
const SESSION_MAXIMUM: usize = 4096;

/// The emulator under test and the engine its state is reached through.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

/// One emulator with just this service mounted.
fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.set_request_authentication(false);
    Emulator { engine, router }
}

/// Call `operation` with `body` and return its status and JSON response body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "cognito-idp.us-east-1.amazonaws.com")
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header("authorization", AUTHORIZATION)
        .body(Bytes::from(body.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, payload)
}

/// Call `operation`, requiring success, and return its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// A pool and an app client for a row: `auto_verified` is the pool's
/// `AutoVerifiedAttributes` (left unset when empty) and `flows` the client's
/// `ExplicitAuthFlows`.
async fn pool_and_client(
    router: &MultiServiceRouter,
    case: &str,
    auto_verified: &[&str],
    flows: &[&str],
) -> (String, String) {
    let mut pool_request = json!({
        "PoolName": "sign-up-session-pool",
        // `ALLOW_USER_AUTH` documents "the Essentials tier or higher"
        // (`UserPoolClientType.ExplicitAuthFlows`), so every row's pool is on that plan.
        "UserPoolTier": "ESSENTIALS",
    });
    if let Some(target) = pool_request.as_object_mut() {
        if !auto_verified.is_empty() {
            target.insert(
                "AutoVerifiedAttributes".to_string(),
                json!(auto_verified),
            );
        }
    }
    let created = ok(router, "CreateUserPool", &pool_request).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted pool id: {created}"))
        .to_string();
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "sign-up-session-client",
            "ExplicitAuthFlows": flows,
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted client id: {client}"))
        .to_string();
    (user_pool_id, client_id)
}

/// Register `username` through `client_id` and return the whole answer.
async fn sign_up(router: &MultiServiceRouter, client_id: &str, username: &str) -> Value {
    ok(
        router,
        "SignUp",
        &json!({
            "ClientId": client_id,
            "Username": username,
            "Password": GOOD_PASSWORD,
            "UserAttributes": [{ "Name": "email", "Value": format!("{username}@example.com") }],
        }),
    )
    .await
}

/// The confirmation code the registration of `username` issued, read off the stored user —
/// the code travels to the registrant, so this suite reads it from state rather than
/// computing one.
fn outstanding_code(
    engine: &Arc<engine::InMemoryEngine>,
    user_pool_id: &str,
    username: &str,
) -> String {
    let service_state = state::service_state(&**engine).expect("this service's state");
    let mut guard = service_state.lock();
    guard
        .pool_mut(user_pool_id)
        .and_then(|pool| pool.user_mut(username))
        .and_then(|user| {
            user.outstanding_codes
                .get(&state::CodePurpose::SignUpConfirmation)
        })
        .map(|code| code.code.clone())
        .expect("the registration issued a confirmation code")
}

/// Assert `session` is a value `SessionType` admits.
fn assert_session_shape(case: &str, session: &Value) {
    let token = session
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the answer must carry a session, got {session}"));
    let length = token.chars().count();
    assert!(
        (SESSION_MINIMUM..=SESSION_MAXIMUM).contains(&length),
        "case {case:?}: a session is {SESSION_MINIMUM}..{SESSION_MAXIMUM} characters, \
         got {length} in {token:?}"
    );
}

#[tokio::test]
async fn a_registration_that_owes_a_confirmation_hands_out_a_session() {
    let instance = emulator();
    // The rows differ along what the pool verifies — so along whether the registration
    // delivered a code at all — and along the flows the app client is configured for: the
    // session belongs to the registration, not to one app client's configuration.
    let rows: [(&str, &[&str], &[&str]); 3] = [
        (
            "a pool that verifies the email, through a choice-based sign-in client",
            &["email"],
            &["ALLOW_USER_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        ),
        (
            "a pool that verifies nothing, through the same client",
            &[],
            &["ALLOW_USER_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        ),
        (
            "a client configured for no choice-based sign-in",
            &["email"],
            &["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        ),
    ];
    for (case, auto_verified, flows) in rows {
        let (_, client_id) =
            pool_and_client(&instance.router, case, auto_verified, flows).await;
        let registered = sign_up(&instance.router, &client_id, "grace.hopper").await;
        assert_eq!(
            registered["UserConfirmed"],
            json!(false),
            "case {case:?}: the account must owe its confirmation, got {registered}"
        );
        assert_session_shape(case, &registered["Session"]);
    }
}

#[tokio::test]
async fn two_registrations_of_one_client_get_sessions_of_their_own() {
    let instance = emulator();
    let case = "two registrations of one app client";
    let (_, client_id) = pool_and_client(
        &instance.router,
        case,
        &["email"],
        &["ALLOW_USER_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
    )
    .await;
    let first = sign_up(&instance.router, &client_id, "ada.lovelace").await["Session"].clone();
    let second = sign_up(&instance.router, &client_id, "grace.hopper").await["Session"].clone();
    assert_session_shape(case, &first);
    assert_session_shape(case, &second);
    assert_ne!(
        first, second,
        "case {case:?}: each registration starts its own session, got {first} twice"
    );
}

#[tokio::test]
async fn a_confirmation_continues_the_session_its_own_registration_handed_out() {
    let instance = emulator();
    let case = "the registration's own session";
    let (user_pool_id, client_id) = pool_and_client(
        &instance.router,
        case,
        &["email"],
        &["ALLOW_USER_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
    )
    .await;
    let username = "ada.lovelace";
    let registered = sign_up(&instance.router, &client_id, username).await;
    let session = registered["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the registration carries a session"))
        .to_string();
    let code = outstanding_code(&instance.engine, &user_pool_id, username);

    let confirmed = ok(
        &instance.router,
        "ConfirmSignUp",
        &json!({
            "ClientId": client_id,
            "Username": username,
            "ConfirmationCode": code,
            "Session": session,
        }),
    )
    .await;
    assert_eq!(
        confirmed["Session"],
        json!(session),
        "case {case:?}: the confirmation continues the session it was handed, got {confirmed}"
    );
    // The account really is confirmed, so the session is the one an immediate sign-in of a
    // confirmed user would continue from.
    let read = ok(
        &instance.router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    assert_eq!(
        read["UserStatus"],
        json!("CONFIRMED"),
        "case {case:?}: the confirmation confirms the account, got {read}"
    );
}

#[tokio::test]
async fn a_confirmation_offers_no_sign_in_for_a_session_of_another_exchange() {
    let instance = emulator();
    // The rows differ along WHICH value the confirmation presents: another registration's
    // session, a value this service never issued, and no session at all. Each confirms the
    // account just the same, because the code is what decides a confirmation.
    let case = "a session of another exchange";
    let (user_pool_id, client_id) = pool_and_client(
        &instance.router,
        case,
        &["email"],
        &["ALLOW_USER_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
    )
    .await;
    let other = sign_up(&instance.router, &client_id, "grace.hopper").await["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the other registration carries a session"))
        .to_string();

    let rows: [(&str, &str, Option<String>); 3] = [
        (
            "another registration's session",
            "ada.lovelace",
            Some(other),
        ),
        (
            "a value this service never issued",
            "alan.turing",
            Some("session-this-service-never-issued".to_string()),
        ),
        ("no session at all", "katherine.johnson", None),
    ];
    for (label, username, presented) in rows {
        sign_up(&instance.router, &client_id, username).await;
        let code = outstanding_code(&instance.engine, &user_pool_id, username);
        let mut body = json!({
            "ClientId": client_id,
            "Username": username,
            "ConfirmationCode": code,
        });
        if let (Some(target), Some(session)) = (body.as_object_mut(), presented.as_ref()) {
            target.insert("Session".to_string(), json!(session));
        }
        let confirmed = ok(&instance.router, "ConfirmSignUp", &body).await;
        assert_eq!(
            confirmed["Session"],
            Value::Null,
            "case {label:?}: no immediate sign-in is offered, got {confirmed}"
        );
        let read = ok(
            &instance.router,
            "AdminGetUser",
            &json!({ "UserPoolId": user_pool_id, "Username": username }),
        )
        .await;
        assert_eq!(
            read["UserStatus"],
            json!("CONFIRMED"),
            "case {label:?}: the code is what confirms the account, got {read}"
        );
    }
}
