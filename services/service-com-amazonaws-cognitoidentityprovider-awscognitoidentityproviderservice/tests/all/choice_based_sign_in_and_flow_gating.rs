// SPDX-License-Identifier: CC0-1.0

//! Which `AuthFlow` an app client may use, and what the choice-based sign-in
//! serves, over the wire through the router exactly as an SDK drives it (`POST /`
//! with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rules under test:
//!
//! * a flow the app client's stored `ExplicitAuthFlows` do not enable is refused
//!   with the sentence the ASKING API words that refusal with, and Amazon Cognito
//!   does not word it identically for every flow: the two flows that present no
//!   credential in the sign-in request are refused "<flow> is not enabled for the
//!   client." and every other flow "<flow> flow not enabled for this client";
//! * the two administrative flows are not flows `InitiateAuth` performs at all,
//!   so that operation refuses either of them with one fixed sentence whatever
//!   credentials accompany it;
//! * an app client a write left with NO `ExplicitAuthFlows` supports the
//!   documented default set — "if you don't specify a value for
//!   `ExplicitAuthFlows`, your app client supports `ALLOW_REFRESH_TOKEN_AUTH`,
//!   `ALLOW_USER_SRP_AUTH`, and `ALLOW_CUSTOM_AUTH`"
//!   (`smithy_query(query="doc",shape="UpdateUserPoolClientRequest",member="ExplicitAuthFlows")`)
//!   — while the refresh-token flow is served whatever flows a client lists;
//! * `AuthFlow=USER_AUTH` is the entry point of choice-based authentication: with
//!   no `PREFERRED_CHALLENGE` it answers `SELECT_CHALLENGE` and lists the
//!   challenges the user may choose between in `AvailableChallenges`, and the
//!   response that chooses one carries that challenge's own entries — "available
//!   challenges are `PASSWORD`, `PASSWORD_SRP`, `EMAIL_OTP`, `SMS_OTP`, and
//!   `WEB_AUTHN`"
//!   (`smithy_query(query="doc",shape="RespondToAuthChallengeRequest",member="ChallengeResponses")`).
//!   `ALLOW_USER_AUTH` alone enables it: that setting "can do username-password
//!   and SRP authentication without other `ExplicitAuthFlows` permitting them";
//! * a credential presented to one of its challenges that is not the stored one
//!   earns the sentence a wrong password earns anywhere in this API.
//!
//! Each table row names the case it asserts and every assertion reports the value
//! the call actually answered. The rows differ along what the rule generalises
//! over: the flow asked for, the operation that asked, the stored flow list, the
//! challenge chosen and the credential presented.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// A request's SigV4 credential scope is what routes it to this service and what
/// names the Region it was addressed to; the signature itself is never checked
/// here.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/cognito-idp/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The user every row signs in as.
const USERNAME: &str = "ada";

/// The Region every fixture creates its pool in.
const PRIMARY_REGION: &str = "us-east-1";

/// One emulator with just this service mounted.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(engine));
    router.set_request_authentication(false);
    router
}

/// Call `operation` in `region` with `body`, and return its status and JSON body.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cognito-idp.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header("authorization", authorization(region))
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

/// [`call_in`] in the Region every fixture's pool lives in.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call_in(router, PRIMARY_REGION, operation, body).await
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

/// A pool holding one confirmed user with a permanent password, and the pool's
/// id. `members` are merged into the `CreateUserPool` request.
async fn pool_with_user(
    router: &MultiServiceRouter,
    pool_name: &str,
    members: Value,
) -> String {
    let mut body: Map<String, Value> = members
        .as_object()
        .cloned()
        .unwrap_or_else(|| panic!("the pool members are a JSON object: {members}"));
    body.insert("PoolName".to_string(), json!(pool_name));
    let created = ok(router, "CreateUserPool", &Value::Object(body)).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    ok(
        router,
        "AdminCreateUser",
        &json!({ "UserPoolId": user_pool_id, "Username": USERNAME }),
    )
    .await;
    ok(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    user_pool_id
}

/// An app client of `user_pool_id` holding `flows` — or, for an EMPTY slice, one
/// that names no `ExplicitAuthFlows` at all.
async fn client_with_flows(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_name: &str,
    flows: &[&str],
) -> String {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    body.insert("ClientName".to_string(), json!(client_name));
    if !flows.is_empty() {
        body.insert("ExplicitAuthFlows".to_string(), json!(flows));
    }
    let created = ok(router, "CreateUserPoolClient", &Value::Object(body)).await;
    created["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {created}"))
        .to_string()
}

/// One row of the flow-refusal table: the flow a sign-in asks for, the
/// `AuthParameters` it carries, and the sentence the app client's stored flows
/// earn it.
struct FlowRow {
    case: &'static str,
    auth_flow: &'static str,
    parameters: fn() -> Value,
    message: &'static str,
}

/// The rows span the flows a client-side sign-in may ask for, including the two
/// Amazon Cognito words differently and the alias of the refresh flow. The app
/// client of every row enables ONE other flow, so each is refused for the flow it
/// asked for and not for a missing parameter.
const FLOW_ROWS: &[FlowRow] = &[
    FlowRow {
        case: "CUSTOM_AUTH, which is worded for the client",
        auth_flow: "CUSTOM_AUTH",
        parameters: || json!({ "USERNAME": USERNAME }),
        message: "CUSTOM_AUTH is not enabled for the client.",
    },
    FlowRow {
        case: "USER_SRP_AUTH, worded the same way",
        auth_flow: "USER_SRP_AUTH",
        parameters: || json!({ "USERNAME": USERNAME, "SRP_A": "a1b2c3" }),
        message: "USER_SRP_AUTH is not enabled for the client.",
    },
    FlowRow {
        case: "USER_PASSWORD_AUTH, worded for the flow",
        auth_flow: "USER_PASSWORD_AUTH",
        parameters: || json!({ "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD }),
        message: "USER_PASSWORD_AUTH flow not enabled for this client",
    },
    FlowRow {
        case: "USER_AUTH with no preferred challenge",
        auth_flow: "USER_AUTH",
        parameters: || json!({ "USERNAME": USERNAME }),
        message: "USER_AUTH flow not enabled for this client",
    },
    FlowRow {
        case: "USER_AUTH asking for the secure-remote-password challenge",
        auth_flow: "USER_AUTH",
        parameters: || {
            json!({ "USERNAME": USERNAME, "PREFERRED_CHALLENGE": "PASSWORD_SRP" })
        },
        message: "USER_AUTH flow not enabled for this client",
    },
];

#[tokio::test]
async fn a_flow_the_client_does_not_enable_is_refused_in_that_api_s_own_words() {
    let router = router();
    let user_pool_id = pool_with_user(&router, "flow-wording-pool", json!({})).await;
    // An app client that enables only the administrative password flow, so every
    // row's flow is one it does not enable.
    let client_id = client_with_flows(
        &router,
        &user_pool_id,
        "wording-client",
        &["ALLOW_ADMIN_USER_PASSWORD_AUTH"],
    )
    .await;

    for row in FLOW_ROWS {
        let case = row.case;
        let (status, payload) = call(
            &router,
            "InitiateAuth",
            &json!({
                "ClientId": client_id,
                "AuthFlow": row.auth_flow,
                "AuthParameters": (row.parameters)(),
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (400, "InvalidParameterException", row.message),
            "case {case:?}: expected a 400 InvalidParameterException carrying {:?}, got {status} \
             with {payload}",
            row.message
        );
        assert!(
            !error_message(&payload).contains(client_id.as_str())
                && !error_message(&payload).contains(user_pool_id.as_str()),
            "case {case:?}: the refusal names neither the app client nor the pool, got {payload}"
        );
    }
}

/// One row of the administrative-flow table: the case it stands for, the flow it
/// asks for, and the `AuthParameters` it carries.
struct AdminFlowRow {
    case: &'static str,
    auth_flow: &'static str,
    parameters: fn() -> Value,
}

/// The rows differ along the administrative flow asked for and along the
/// credentials that accompany it: the stored password, a wrong one, and none at
/// all. The answer is the same fixed sentence for every one of them.
const ADMIN_FLOW_ROWS: &[AdminFlowRow] = &[
    AdminFlowRow {
        case: "the current administrative flow with the stored password",
        auth_flow: "ADMIN_USER_PASSWORD_AUTH",
        parameters: || json!({ "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD }),
    },
    AdminFlowRow {
        case: "the same flow with a wrong password",
        auth_flow: "ADMIN_USER_PASSWORD_AUTH",
        parameters: || json!({ "USERNAME": USERNAME, "PASSWORD": "not-the-password" }),
    },
    AdminFlowRow {
        case: "the same flow with no password at all",
        auth_flow: "ADMIN_USER_PASSWORD_AUTH",
        parameters: || json!({ "USERNAME": USERNAME }),
    },
    AdminFlowRow {
        case: "the legacy administrative flow",
        auth_flow: "ADMIN_NO_SRP_AUTH",
        parameters: || json!({ "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD }),
    },
];

#[tokio::test]
async fn the_administrative_flows_are_not_initiate_auth_methods() {
    let router = router();
    let user_pool_id = pool_with_user(&router, "admin-flow-pool", json!({})).await;
    // The app client ENABLES the administrative flow, so what refuses the request
    // is the operation it was asked of rather than the client's configuration.
    let client_id = client_with_flows(
        &router,
        &user_pool_id,
        "admin-flow-client",
        &["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ADMIN_NO_SRP_AUTH"],
    )
    .await;

    for row in ADMIN_FLOW_ROWS {
        let case = row.case;
        let (status, payload) = call(
            &router,
            "InitiateAuth",
            &json!({
                "ClientId": client_id,
                "AuthFlow": row.auth_flow,
                "AuthParameters": (row.parameters)(),
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (
                400,
                "InvalidParameterException",
                "Initiate Auth method not supported."
            ),
            "case {case:?}: expected the fixed refusal, got {status} with {payload}"
        );
    }
}

/// Sign `USERNAME` in through `USER_PASSWORD_AUTH` and return the refresh token
/// the sign-in issued.
async fn refresh_token_of(router: &MultiServiceRouter, client_id: &str) -> String {
    let signed_in = ok(
        router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    signed_in["AuthenticationResult"]["RefreshToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a completed sign-in issues a refresh token, got {signed_in}"))
        .to_string()
}

#[tokio::test]
async fn a_refresh_is_served_whatever_flows_the_client_lists() {
    let router = router();
    let user_pool_id = pool_with_user(&router, "refresh-flow-pool", json!({})).await;

    // The rows differ along the stored flow list the refresh is asked of: one
    // naming the refresh flow, one naming only the password flow, and one an
    // UPDATE left with no `ExplicitAuthFlows` at all. Each also differs along the
    // `AuthFlowType` member the request spells it with.
    let rows: [(&str, &[&str], bool, &str); 4] = [
        (
            "a client that enables the refresh flow",
            &["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
            false,
            "REFRESH_TOKEN_AUTH",
        ),
        (
            "a client that enables only the password flow",
            &["ALLOW_USER_PASSWORD_AUTH"],
            false,
            "REFRESH_TOKEN_AUTH",
        ),
        (
            "the REFRESH_TOKEN alias on that same configuration",
            &["ALLOW_USER_PASSWORD_AUTH"],
            false,
            "REFRESH_TOKEN",
        ),
        (
            "a client an update left with no flows",
            &["ALLOW_USER_PASSWORD_AUTH"],
            true,
            "REFRESH_TOKEN_AUTH",
        ),
    ];

    for (index, (case, flows, updated, auth_flow)) in rows.iter().enumerate() {
        let client_id = client_with_flows(
            &router,
            &user_pool_id,
            &format!("refresh-client-{index}"),
            flows,
        )
        .await;
        let refresh_token = refresh_token_of(&router, &client_id).await;
        if *updated {
            // An update that omits `ExplicitAuthFlows` leaves the app client
            // holding none, which is what a later read of it reports.
            ok(
                &router,
                "UpdateUserPoolClient",
                &json!({ "UserPoolId": user_pool_id, "ClientId": client_id }),
            )
            .await;
            let described = ok(
                &router,
                "DescribeUserPoolClient",
                &json!({ "UserPoolId": user_pool_id, "ClientId": client_id }),
            )
            .await;
            assert!(
                described["UserPoolClient"]
                    .get("ExplicitAuthFlows")
                    .is_none(),
                "case {case:?}: an update that names no flows stores none, got {described}"
            );
        }
        let (status, payload) = call(
            &router,
            "InitiateAuth",
            &json!({
                "ClientId": client_id,
                "AuthFlow": auth_flow,
                "AuthParameters": { "REFRESH_TOKEN": refresh_token },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the refresh must be served, got {status} with {payload}"
        );
        assert!(
            payload["AuthenticationResult"]["AccessToken"]
                .as_str()
                .is_some_and(|token| !token.is_empty()),
            "case {case:?}: a served refresh issues an access token, got {payload}"
        );
    }
}

#[tokio::test]
async fn the_choice_based_sign_in_offers_the_factors_the_user_can_present() {
    let router = router();
    let user_pool_id = pool_with_user(&router, "choice-pool", json!({})).await;
    // `ALLOW_USER_AUTH` ALONE: neither the password flow nor the SRP flow is
    // enabled for this app client, and the choice-based sign-in still serves
    // both challenges that present the stored password.
    let client_id =
        client_with_flows(&router, &user_pool_id, "choice-client", &["ALLOW_USER_AUTH"]).await;

    let started = ok(
        &router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_AUTH",
            "AuthParameters": { "USERNAME": USERNAME },
        }),
    )
    .await;
    assert_eq!(
        started["ChallengeName"].as_str(),
        Some("SELECT_CHALLENGE"),
        "a sign-in that names no preferred challenge asks the caller to choose, got {started}"
    );
    // The pool admits the password factor alone, and the user holds a password:
    // the two challenges that present it are what the caller may choose between.
    assert_eq!(
        started["AvailableChallenges"],
        json!(["PASSWORD_SRP", "PASSWORD"]),
        "the offered challenges are the ones this user can present, got {started}"
    );
    let session = started["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("the choice carries a session, got {started}"))
        .to_string();

    // The rows differ along the credential a chosen PASSWORD challenge presents.
    let rows: [(&str, &str, bool); 3] = [
        ("the stored password", GOOD_PASSWORD, true),
        ("a wrong password", "not-the-password", false),
        ("a password of another case", "passw0rd!2024", false),
    ];
    for (case, password, completes) in rows {
        let started = ok(
            &router,
            "InitiateAuth",
            &json!({
                "ClientId": client_id,
                "AuthFlow": "USER_AUTH",
                "AuthParameters": { "USERNAME": USERNAME },
            }),
        )
        .await;
        let session = started["Session"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the choice carries a session, got {started}"))
            .to_string();
        let (status, payload) = call(
            &router,
            "RespondToAuthChallenge",
            &json!({
                "ClientId": client_id,
                "ChallengeName": "SELECT_CHALLENGE",
                "Session": session,
                "ChallengeResponses": {
                    "USERNAME": USERNAME,
                    "ANSWER": "PASSWORD",
                    "PASSWORD": password,
                },
            }),
        )
        .await;
        if completes {
            assert_eq!(
                status, 200,
                "case {case:?}: the chosen password completes the sign-in, got {status} with \
                 {payload}"
            );
            assert!(
                payload["AuthenticationResult"]["AccessToken"]
                    .as_str()
                    .is_some_and(|token| !token.is_empty()),
                "case {case:?}: a completed sign-in issues tokens, got {payload}"
            );
        } else {
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (
                    400,
                    "NotAuthorizedException",
                    "Incorrect username or password."
                ),
                "case {case:?}: a credential that is not the stored one is refused, got {status} \
                 with {payload}"
            );
            assert!(
                payload.get("AuthenticationResult").is_none(),
                "case {case:?}: a refused response issues no tokens, got {payload}"
            );
        }
    }

    // Choosing the secure-remote-password challenge starts that exchange: the
    // response is answered with `PASSWORD_VERIFIER` and the three values the
    // claim is computed over.
    let served = ok(
        &router,
        "RespondToAuthChallenge",
        &json!({
            "ClientId": client_id,
            "ChallengeName": "SELECT_CHALLENGE",
            "Session": session,
            "ChallengeResponses": {
                "USERNAME": USERNAME,
                "ANSWER": "PASSWORD_SRP",
                "SRP_A": "1f",
            },
        }),
    )
    .await;
    assert_eq!(
        served["ChallengeName"].as_str(),
        Some("PASSWORD_VERIFIER"),
        "choosing the SRP factor serves the challenge that asks for the claim, got {served}"
    );
    for parameter in ["SRP_B", "SALT", "SECRET_BLOCK"] {
        assert!(
            served["ChallengeParameters"][parameter]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "the served challenge carries {parameter}, got {served}"
        );
    }
}

#[tokio::test]
async fn the_preferred_challenge_is_the_one_the_sign_in_serves() {
    let router = router();
    let user_pool_id = pool_with_user(&router, "preferred-pool", json!({})).await;
    let client_id = client_with_flows(
        &router,
        &user_pool_id,
        "preferred-client",
        &["ALLOW_USER_AUTH"],
    )
    .await;

    // `PREFERRED_CHALLENGE=PASSWORD_SRP` presents the initial SRP secret, so the
    // exchange starts in the sign-in itself and the challenge it is answered with
    // is the one that asks for the claim.
    let served = ok(
        &router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_AUTH",
            "AuthParameters": {
                "USERNAME": USERNAME,
                "PREFERRED_CHALLENGE": "PASSWORD_SRP",
                "SRP_A": "2b",
            },
        }),
    )
    .await;
    assert_eq!(
        served["ChallengeName"].as_str(),
        Some("PASSWORD_VERIFIER"),
        "the SRP preference serves the claim challenge, got {served}"
    );
    assert!(
        served["Session"].as_str().is_some_and(|s| !s.is_empty()),
        "the served challenge carries a session, got {served}"
    );
    let session = served["Session"].as_str().unwrap_or_default().to_string();
    let secret_block = served["ChallengeParameters"]["SECRET_BLOCK"]
        .as_str()
        .unwrap_or_else(|| panic!("the challenge serves a secret block, got {served}"))
        .to_string();

    // A claim that proves no password is refused with the sentence a wrong
    // credential earns, and the challenge mints no tokens for it.
    let (status, payload) = call(
        &router,
        "RespondToAuthChallenge",
        &json!({
            "ClientId": client_id,
            "ChallengeName": "PASSWORD_VERIFIER",
            "Session": session,
            "ChallengeResponses": {
                "USERNAME": USERNAME,
                "PASSWORD_CLAIM_SECRET_BLOCK": secret_block,
                "PASSWORD_CLAIM_SIGNATURE": "bm90LWEtY2xhaW0=",
                "TIMESTAMP": "Mon Jan 1 00:00:00 UTC 2024",
            },
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (
            400,
            "NotAuthorizedException",
            "Incorrect username or password."
        ),
        "a claim that proves nothing is refused, got {status} with {payload}"
    );

    // `PREFERRED_CHALLENGE=PASSWORD` asks for the password itself, which the
    // response to that challenge carries.
    let started = ok(
        &router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PREFERRED_CHALLENGE": "PASSWORD" },
        }),
    )
    .await;
    assert_eq!(
        (
            started["ChallengeName"].as_str(),
            started["ChallengeParameters"]["USERNAME"].as_str()
        ),
        (Some("PASSWORD"), Some(USERNAME)),
        "the password preference serves the password challenge, got {started}"
    );
    let answered = ok(
        &router,
        "RespondToAuthChallenge",
        &json!({
            "ClientId": client_id,
            "ChallengeName": "PASSWORD",
            "Session": started["Session"].as_str().unwrap_or_default(),
            "ChallengeResponses": {
                "USERNAME": USERNAME,
                "PASSWORD": GOOD_PASSWORD,
            },
        }),
    )
    .await;
    assert!(
        answered["AuthenticationResult"]["IdToken"]
            .as_str()
            .is_some_and(|token| !token.is_empty()),
        "the stored password completes the sign-in, got {answered}"
    );

    // A factor this user and pool do not offer is no challenge of this sign-in.
    let (status, payload) = call(
        &router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PREFERRED_CHALLENGE": "WEB_AUTHN" },
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload)),
        (400, "InvalidParameterException"),
        "a factor the pool does not admit is refused, got {status} with {payload}"
    );
}

#[tokio::test]
async fn a_pool_takes_its_mfa_mode_without_an_sms_delivery_path() {
    let router = router();
    // Every `UserPoolMfaType` value against a pool that configures no SMS
    // delivery at all: the mode is the pool's own setting, and the factors a
    // sign-in may present are configured elsewhere.
    for (index, mode) in ["OFF", "ON", "OPTIONAL"].iter().enumerate() {
        let (status, payload) = call(
            &router,
            "CreateUserPool",
            &json!({ "PoolName": format!("mfa-mode-{index}"), "MfaConfiguration": mode }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {mode:?}: the pool must take the mode, got {status} with {payload}"
        );
        let user_pool_id = payload["UserPool"]["Id"].as_str().unwrap_or_default();
        let described = ok(
            &router,
            "DescribeUserPool",
            &json!({ "UserPoolId": user_pool_id }),
        )
        .await;
        assert_eq!(
            described["UserPool"]["MfaConfiguration"].as_str(),
            Some(*mode),
            "case {mode:?}: the stored pool holds the mode it was created with, got {described}"
        );
    }
}
