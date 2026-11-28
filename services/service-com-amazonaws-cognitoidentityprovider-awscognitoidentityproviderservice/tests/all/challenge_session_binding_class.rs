// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a challenge response earns for the `Session` it presents,
//! driven through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **a challenge response resolves its `Session` before
//! anything it carries: a session this service DID issue that this request may
//! not answer with — one issued for another app client, one presented with
//! `ChallengeResponses.USERNAME` naming another user than the session was
//! started for, or one whose user may no longer sign in at all — is refused as a
//! session that is not this request's: `NotAuthorizedException` with "Invalid
//! session for the user.", the class "thrown when a user isn't authorized"
//! (`smithy_query(query="shape",shape="NotAuthorizedException")`), and NOT the
//! code/session mismatch a value this service never issued earns. No such
//! refusal SPENDS the session it resolved, and none of them moves the user it
//! named.**
//!
//! What this suite adds to the classification table the sibling suite
//! `challenge_session_refusal_class.rs` drives (a session of another app client,
//! of another pool, of another user, and a value nothing issued at each modelled
//! `SessionType` bound): the refusals of the same response that must stay
//! separate from the session-binding one, the state of the user a refused
//! response named, the user DEACTIVATED while its challenge stood — refused
//! without anything about the user, with the session still answerable once it
//! may sign in again — and the outstanding challenge session a sign-out of its
//! user leaves standing, since a sign-out invalidates the TOKENS a user holds
//! and an outstanding challenge is none of them. Each is driven through both
//! operations that answer a challenge where both can carry it.
//!
//! Every pool, app client, user and session here is real: it comes from
//! `CreateUserPool`, `CreateUserPoolClient`, `AdminCreateUser` and
//! `AdminInitiateAuth` over the wire.
//!
//! Each row names the case it asserts and every assertion reports the value it
//! actually saw.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// A request's SigV4 credential scope is what routes it to this service. The
/// signature is never checked here: the suite turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The temporary password every fixture user is created with, which satisfies a
/// default pool's password policy and leaves the user owing the change.
const TEMPORARY_PASSWORD: &str = "Temp0rary!2024";

/// The password every response below chooses, which satisfies that policy too.
const CHOSEN_PASSWORD: &str = "Ch0senPassw0rd!";

/// The challenge an administrator-created user has to answer.
const NEW_PASSWORD_REQUIRED: &str = "NEW_PASSWORD_REQUIRED";

/// The status this endpoint answers every refusal of the caller with
/// (`src/service/error_wire.rs`).
const REFUSED: u16 = 400;

/// The class a `ChallengeName` that is not the challenge the session is waiting
/// on earns, which the session-binding refusal must stay separate from.
const CODE_MISMATCH: &str = "CodeMismatchException";

/// The refusal a session this service DID issue that this request may not answer
/// with earns.
const NOT_AUTHORIZED: &str = "NotAuthorizedException";
const SESSION_NOT_FOR_THIS_REQUEST: &str = "Invalid session for the user.";

/// The refusal a `ChallengeName` that is not the challenge the session is
/// waiting on earns, which the same check must keep separate.
const INVALID_CHALLENGE_STATE: &str = "Invalid code or auth state for the user.";

/// One emulator with just this service mounted.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(engine));
    router.set_request_authentication(false);
    router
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

/// The `__type` of an error body, which is the wire error code.
fn error_code(payload: &Value) -> &str {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
}

/// The `message` member of an error body.
fn error_message(payload: &Value) -> &str {
    payload
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// One user pool and one of its app clients.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// Create a pool named for `name` and one app client in it.
async fn fixture(router: &MultiServiceRouter, name: &str) -> Fixture {
    let user_pool_id = pool(router, name).await;
    let client_id = app_client(router, &user_pool_id, &format!("{name}-client")).await;
    Fixture {
        user_pool_id,
        client_id,
    }
}

/// Create a pool named for `name` and answer its id.
async fn pool(router: &MultiServiceRouter, name: &str) -> String {
    ok(
        router,
        "CreateUserPool",
        &json!({ "PoolName": format!("{name}-pool") }),
    )
    .await["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string()
}

/// Create an app client of `user_pool_id` that admits both password flows.
async fn app_client(router: &MultiServiceRouter, user_pool_id: &str, name: &str) -> String {
    ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": name,
            "ExplicitAuthFlows": [
                "ALLOW_ADMIN_USER_PASSWORD_AUTH",
                "ALLOW_USER_PASSWORD_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        }),
    )
    .await["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted client id")
        .to_string()
}

/// Create `username` in `user_pool_id` owing a password change.
async fn user(router: &MultiServiceRouter, user_pool_id: &str, username: &str) {
    ok(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "TemporaryPassword": TEMPORARY_PASSWORD,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
}

/// Sign `username` in through the app client `client_id` of `user_pool_id` and
/// answer the `Session` of the `NEW_PASSWORD_REQUIRED` challenge it raises.
async fn challenge_session(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_id: &str,
    username: &str,
) -> String {
    let started = ok(
        router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": TEMPORARY_PASSWORD },
        }),
    )
    .await;
    assert_eq!(
        started["ChallengeName"].as_str(),
        Some(NEW_PASSWORD_REQUIRED),
        "the sign-in of a user owing a password change raises its challenge, got {started}"
    );
    started["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("a raised challenge hands out a session, got {started}"))
        .to_string()
}

/// A challenge response body for `operation`: the administrative operation names
/// the pool, the client-side one does not.
fn response_body(
    operation: &str,
    user_pool_id: &str,
    client_id: &str,
    challenge_name: &str,
    session: &str,
    username: &str,
) -> Value {
    let mut body = Map::new();
    if operation == "AdminRespondToAuthChallenge" {
        body.insert("UserPoolId".to_string(), json!(user_pool_id));
    }
    body.insert("ClientId".to_string(), json!(client_id));
    body.insert("ChallengeName".to_string(), json!(challenge_name));
    body.insert("Session".to_string(), json!(session));
    body.insert(
        "ChallengeResponses".to_string(),
        json!({ "USERNAME": username, "NEW_PASSWORD": CHOSEN_PASSWORD }),
    );
    Value::Object(body)
}

/// The two operations that answer a challenge.
const RESPONDERS: [&str; 2] = ["AdminRespondToAuthChallenge", "RespondToAuthChallenge"];

#[tokio::test]
async fn the_other_refusals_of_the_same_response_keep_their_own_classes() {
    let router = router();
    let here = fixture(&router, "binding-classes").await;

    // The controls for the rule above, each a refusal of the SAME response that
    // the session-binding class must not swallow: a `ChallengeName` that is not
    // the one the session is waiting on, a chosen password the pool's policy
    // refuses, and the two entries the challenge requires left out.
    for operation in RESPONDERS {
        let username = format!("binding-classes-{operation}");
        user(&router, &here.user_pool_id, &username).await;
        let session =
            challenge_session(&router, &here.user_pool_id, &here.client_id, &username).await;

        // A challenge the session is not waiting on.
        let (status, payload) = call(
            &router,
            operation,
            &response_body(
                operation,
                &here.user_pool_id,
                &here.client_id,
                "SMS_MFA",
                &session,
                &username,
            ),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, CODE_MISMATCH, INVALID_CHALLENGE_STATE),
            "case {operation:?} with a challenge the session is not waiting on: expected the \
             auth-state class, got {status} with {payload}"
        );

        // A password the pool's policy refuses, and the two required entries
        // left out: the rows differ along the entry the response is missing.
        let weak = json!({ "USERNAME": username, "NEW_PASSWORD": "short" });
        let no_password = json!({ "USERNAME": username });
        let no_username = json!({ "NEW_PASSWORD": CHOSEN_PASSWORD });
        for (case, responses, code) in [
            ("a chosen password the policy refuses", weak, "InvalidPasswordException"),
            ("no NEW_PASSWORD entry", no_password, "InvalidParameterException"),
            ("no USERNAME entry", no_username, "InvalidParameterException"),
        ] {
            let mut body = response_body(
                operation,
                &here.user_pool_id,
                &here.client_id,
                NEW_PASSWORD_REQUIRED,
                &session,
                &username,
            );
            body["ChallengeResponses"] = responses;
            let (status, payload) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&payload)),
                (REFUSED, code),
                "case {operation:?} with {case}: expected {code}, got {status} with {payload}"
            );
        }

        // None of those refusals spent the session either.
        let answered = ok(
            &router,
            operation,
            &response_body(
                operation,
                &here.user_pool_id,
                &here.client_id,
                NEW_PASSWORD_REQUIRED,
                &session,
                &username,
            ),
        )
        .await;
        assert!(
            answered["AuthenticationResult"]["AccessToken"].is_string(),
            "case {operation:?}: the refusals must leave the session answerable, got {answered}"
        );
    }
}

#[tokio::test]
async fn a_refused_response_leaves_the_user_it_named_where_it_stood() {
    let router = router();
    let here = fixture(&router, "binding-user-state").await;
    let other_client = app_client(&router, &here.user_pool_id, "binding-user-state-other").await;

    // The user the refused responses name, and the user whose session they
    // present: a refusal moves neither.
    let named = "binding-user-state-named";
    let issued_to = "binding-user-state-issued";
    user(&router, &here.user_pool_id, named).await;
    user(&router, &here.user_pool_id, issued_to).await;
    let session =
        challenge_session(&router, &here.user_pool_id, &here.client_id, issued_to).await;
    let elsewhere =
        challenge_session(&router, &here.user_pool_id, &other_client, named).await;

    // The rows differ along which binding fails: the app client the session was
    // issued for, or the user it was started for.
    for (case, presented, responded_for) in [
        (
            "a session issued for another app client",
            elsewhere.as_str(),
            named,
        ),
        (
            "a response naming another user",
            session.as_str(),
            named,
        ),
    ] {
        // Every row names THIS app client, so the first fails on the session's
        // own app client and the second on the user the response names.
        let body = response_body(
            "AdminRespondToAuthChallenge",
            &here.user_pool_id,
            &here.client_id,
            NEW_PASSWORD_REQUIRED,
            presented,
            responded_for,
        );
        let (status, payload) = call(&router, "AdminRespondToAuthChallenge", &body).await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, NOT_AUTHORIZED, SESSION_NOT_FOR_THIS_REQUEST),
            "case {case:?}: expected the session-binding class, got {status} with {payload}"
        );

        // The user the response named still stands where the challenge left it:
        // enabled, and still owing the password change.
        let read = ok(
            &router,
            "AdminGetUser",
            &json!({ "UserPoolId": here.user_pool_id, "Username": named }),
        )
        .await;
        assert_eq!(
            (read["Enabled"].as_bool(), read["UserStatus"].as_str()),
            (Some(true), Some("FORCE_CHANGE_PASSWORD")),
            "case {case:?}: the refusal must leave the user it named where it stood, got {read}"
        );
    }
}

#[tokio::test]
async fn a_session_whose_user_was_deactivated_is_refused_and_survives_the_refusal() {
    let router = router();
    let here = fixture(&router, "binding-deactivated").await;

    // The rows differ along the operation that carries the response: the
    // deactivation is a fact about the stored user, so both read it the same.
    for operation in RESPONDERS {
        let username = format!("binding-deactivated-{operation}");
        user(&router, &here.user_pool_id, &username).await;
        let session =
            challenge_session(&router, &here.user_pool_id, &here.client_id, &username).await;

        // "Deactivates a user profile and revokes all access tokens for the
        // user" (`AdminDisableUser` in this service's model): the outstanding
        // challenge is then answerable by nobody, which the response is told
        // without anything about the user.
        ok(
            &router,
            "AdminDisableUser",
            &json!({ "UserPoolId": here.user_pool_id, "Username": username }),
        )
        .await;
        let body = response_body(
            operation,
            &here.user_pool_id,
            &here.client_id,
            NEW_PASSWORD_REQUIRED,
            &session,
            &username,
        );
        let (status, payload) = call(&router, operation, &body).await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, NOT_AUTHORIZED, SESSION_NOT_FOR_THIS_REQUEST),
            "case {operation:?} on a deactivated user: expected the session-binding class, got \
             {status} with {payload}"
        );
        assert!(
            payload.get("AuthenticationResult").is_none(),
            "case {operation:?}: a refused response mints no tokens, got {payload}"
        );

        // The refusal moved nothing: the user is still deactivated and still
        // owes the password change, and the session it refused is still the
        // stored session — once the user may sign in again, the SAME response
        // completes the sign-in.
        let read = ok(
            &router,
            "AdminGetUser",
            &json!({ "UserPoolId": here.user_pool_id, "Username": username }),
        )
        .await;
        assert_eq!(
            (read["Enabled"].as_bool(), read["UserStatus"].as_str()),
            (Some(false), Some("FORCE_CHANGE_PASSWORD")),
            "case {operation:?}: the refusal must leave the user where it stood, got {read}"
        );
        ok(
            &router,
            "AdminEnableUser",
            &json!({ "UserPoolId": here.user_pool_id, "Username": username }),
        )
        .await;
        let answered = ok(&router, operation, &body).await;
        assert!(
            answered["AuthenticationResult"]["AccessToken"].is_string(),
            "case {operation:?}: the refusal must leave the session answerable, got {answered}"
        );
    }
}

#[tokio::test]
async fn an_outstanding_challenge_session_survives_a_sign_out_of_its_user() {
    let router = router();
    let here = fixture(&router, "binding-sign-out").await;

    // A sign-out "invalidates the identity, access, and refresh tokens that
    // Amazon Cognito issued to a user" (`GlobalSignOut` in this service's
    // model): an OUTSTANDING challenge is none of those three, so the session
    // stays this request's and still answers its challenge — the user it was
    // started for may still sign in. The rows are the two operations that sign a
    // user out: the administrative one, which names the user, and the
    // self-service one, which presents an access token of a completed sign-in.
    for sign_out in ["AdminUserGlobalSignOut", "GlobalSignOut"] {
        let username = format!("binding-sign-out-{sign_out}");
        user(&router, &here.user_pool_id, &username).await;
        // The session the sign-out must leave answerable, raised before it.
        let outstanding =
            challenge_session(&router, &here.user_pool_id, &here.client_id, &username).await;

        let body = if sign_out == "AdminUserGlobalSignOut" {
            json!({ "UserPoolId": here.user_pool_id, "Username": username })
        } else {
            // The self-service sign-out needs a token, which only a COMPLETED
            // sign-in holds: a second challenge of the same user is answered
            // first, and the one above is still outstanding afterwards.
            let completed =
                challenge_session(&router, &here.user_pool_id, &here.client_id, &username).await;
            let signed_in = ok(
                &router,
                "AdminRespondToAuthChallenge",
                &response_body(
                    "AdminRespondToAuthChallenge",
                    &here.user_pool_id,
                    &here.client_id,
                    NEW_PASSWORD_REQUIRED,
                    &completed,
                    &username,
                ),
            )
            .await;
            json!({
                "AccessToken": signed_in["AuthenticationResult"]["AccessToken"]
                    .as_str()
                    .unwrap_or_else(|| panic!(
                        "case {sign_out:?}: the completed sign-in mints an access token, got \
                         {signed_in}"
                    )),
            })
        };
        ok(&router, sign_out, &body).await;

        let answered = ok(
            &router,
            "AdminRespondToAuthChallenge",
            &response_body(
                "AdminRespondToAuthChallenge",
                &here.user_pool_id,
                &here.client_id,
                NEW_PASSWORD_REQUIRED,
                &outstanding,
                &username,
            ),
        )
        .await;
        for token in ["AccessToken", "IdToken", "RefreshToken"] {
            assert!(
                answered["AuthenticationResult"][token].is_string(),
                "case {sign_out:?}: the outstanding session must still mint {token}, got \
                 {answered}"
            );
        }
    }
}
