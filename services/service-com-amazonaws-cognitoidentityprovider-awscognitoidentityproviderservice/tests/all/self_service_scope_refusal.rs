// SPDX-License-Identifier: CC0-1.0

//! What a user self-service operation answers an access token this service ISSUED whose
//! scopes do not authorize it.
//!
//! The rule under test: each of these operations is authorized "with a signed-in user's
//! access token. It must include the scope aws.cognito.signin.user.admin" (`GetUser` in
//! this service's model), and a live access token that does not carry that scope is
//! refused as a token that does not authorize the call — 400 `NotAuthorizedException`
//! with the sentence every refusal of the presented token carries, `Invalid Access
//! Token`, which names neither the scope the token lacks nor the scopes it holds. The
//! refusal is the token's, so the operation writes nothing: the user it was issued to is
//! still there, with the attributes it had, after a refused write.
//!
//! The rows span what the rule generalises over — HOW a live access token came to lack
//! the scope, and WHICH self-service operation is presented with it:
//!
//! * the machine-to-machine token of an app client, whose scopes authorize resource
//!   servers (`GetClientToken`), carrying a non-empty scope claim that is not this one;
//! * a user's sign-in token a `V2_0` pre-token-generation reply suppressed the scope out
//!   of, leaving the claim with nothing in it;
//! * the same reply suppressing the scope while adding another, leaving a claim that
//!   states a scope and not this one;
//! * and, as the control, the same reply read under the `V1_0` contract, which overrides
//!   no scopes at all: that token keeps the scope and is SERVED.
//!
//! Every token here is real: it comes back from `GetClientToken` or from a sign-in whose
//! pre-token-generation trigger ran a real `python3.12` deployment package, over the
//! fixture `crate::pre_token_generation_overrides` owns, so the suppression each row
//! asserts travelled out to that function and came back as its own return value. Each row
//! reads the minted token's own `scope` claim first, so no row asserts a refusal without
//! first showing the token it presents is the token the rule is about.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::pre_token_generation_overrides::{
    asking_through_the_user, claims, cognito, grouped_user, ok, pool_with_client, router,
    trigger_function, GOOD_PASSWORD, GRANTED_SCOPE,
};

/// The error class every rejection of the presented token carries: `NotAuthorizedException`
/// "is thrown when a user isn't authorized" (`GetUser` in this service's model).
const NOT_AUTHORIZED: &str = "NotAuthorizedException";

/// The status this service answers that class with.
const REFUSAL_STATUS: u16 = 400;

/// The one sentence a refusal of the presented token is worded with, which says nothing
/// about the scopes the token carries or lacks.
const INVALID_ACCESS_TOKEN: &str = "Invalid Access Token";

/// The claim an access token states its granted scopes in, space-delimited ("a list of
/// space-delimited, case-sensitive strings", RFC 6749 §3.3).
const SCOPE_CLAIM: &str = "scope";

/// A `ClientSecretType`-shaped secret (pattern `^[\w+]+$`, length 24..64) the
/// machine-to-machine app client of this suite holds.
const CLIENT_SECRET: &str = "m2msecret00000000000000001";

/// The resource server the machine-to-machine app client is authorized for, and the one
/// scope it defines — the scopes such a token carries instead of the self-service one.
const RESOURCE_SERVER: &str = "https://api.example.test";
const RESOURCE_SCOPE_NAME: &str = "read";

/// A scope of `ScopeType`'s own form a reply adds beside the one it suppresses, so a row
/// can present a token whose scope claim is non-empty and still not the required one.
const ADDED_SCOPE: &str = "inventory.read";

/// The attribute value and the password a REFUSED self-service write asks for, neither of
/// which may reach the stored user.
const REFUSED_EMAIL: &str = "refused-write@example.test";
const REFUSED_PASSWORD: &str = "Ref0sed!Passw0rd";

/// The self-service operations each row presents its token to: the reads and the writes
/// alike, since a write refused at the token leaves the user exactly as it was.
fn self_service_calls(token: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("GetUser", json!({ "AccessToken": token })),
        ("GetUserAuthFactors", json!({ "AccessToken": token })),
        ("ListDevices", json!({ "AccessToken": token })),
        ("GlobalSignOut", json!({ "AccessToken": token })),
        ("DeleteUser", json!({ "AccessToken": token })),
        (
            "UpdateUserAttributes",
            json!({
                "AccessToken": token,
                "UserAttributes": [{ "Name": "email", "Value": REFUSED_EMAIL }],
            }),
        ),
        (
            "ChangePassword",
            json!({
                "AccessToken": token,
                "PreviousPassword": GOOD_PASSWORD,
                "ProposedPassword": REFUSED_PASSWORD,
            }),
        ),
    ]
}

/// The wire error code of an error body: the `__type` without the shape namespace an AWS
/// JSON error carries it under.
fn error_code(payload: &Value) -> &str {
    let raw = payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.split('#').next_back().unwrap_or(raw)
}

/// The `message` of an error body.
fn error_message(payload: &Value) -> &str {
    payload
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// Present `body` to `operation` and require the refusal the rule owes a token that does
/// not authorize the call.
async fn refused_as_an_invalid_token(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) {
    let (status, payload) = cognito(router, operation, body).await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (REFUSAL_STATUS, NOT_AUTHORIZED, INVALID_ACCESS_TOKEN),
        "case {case:?}: {operation} must refuse a live access token without the \
         self-service scope with ({REFUSAL_STATUS}, {NOT_AUTHORIZED:?}, \
         {INVALID_ACCESS_TOKEN:?}), got ({status}, {:?}, {:?}) with {payload}",
        error_code(&payload),
        error_message(&payload)
    );
}

/// The `scope` claim of `token`, as every verifier of a Cognito access token reads it.
fn granted_scopes(case: &str, token: &str) -> String {
    let claims = claims(case, "access", token);
    claims
        .get(SCOPE_CLAIM)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Whether `scopes` — one access token's whole claim — authorizes the self-service surface.
fn carries_the_self_service_scope(scopes: &str) -> bool {
    scopes.split(' ').any(|scope| scope == GRANTED_SCOPE)
}

/// Sign `username` in through `client_id` and answer the access token the sign-in minted.
async fn signed_in_access_token(
    router: &MultiServiceRouter,
    case: &str,
    client_id: &str,
    username: &str,
) -> String {
    let answered = ok(
        router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    answered["AuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the sign-in must mint an access token, got {answered}"))
        .to_string()
}

/// The stored user `username`, read administratively — the reader a refused self-service
/// write is checked against, since it names no app client and no access token.
async fn stored_user(router: &MultiServiceRouter, user_pool_id: &str, username: &str) -> Value {
    ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await
}

/// The value the stored user holds for `name`, or `None` when it holds no such attribute.
fn attribute(user: &Value, name: &str) -> Option<String> {
    user["UserAttributes"]
        .as_array()?
        .iter()
        .find(|attribute| attribute["Name"].as_str() == Some(name))
        .and_then(|attribute| attribute["Value"].as_str())
        .map(str::to_string)
}

/// RULE: the machine-to-machine token of an app client carries the scopes of a resource
/// server and not the self-service one, so every self-service operation refuses it as a
/// token that does not authorize the call.
#[tokio::test]
async fn a_machine_to_machine_token_is_refused_as_an_invalid_access_token() {
    let router = router();
    let case = "the machine-to-machine token of an app client";

    let created = ok(
        &router,
        "CreateUserPool",
        &json!({ "PoolName": "self-service-scope-m2m" }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    ok(
        &router,
        "CreateResourceServer",
        &json!({
            "UserPoolId": &user_pool_id,
            "Identifier": RESOURCE_SERVER,
            "Name": "the suite resource server",
            "Scopes": [
                { "ScopeName": RESOURCE_SCOPE_NAME, "ScopeDescription": "the read scope" },
            ],
        }),
    )
    .await;
    let granted = format!("{RESOURCE_SERVER}/{RESOURCE_SCOPE_NAME}");
    let client = ok(
        &router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": &user_pool_id,
            "ClientName": "m2m-client",
            "ClientSecret": CLIENT_SECRET,
            "ExplicitAuthFlows": ["ALLOW_CLIENT_TOKEN_AUTH"],
            "AllowedOAuthFlows": ["client_credentials"],
            "AllowedOAuthFlowsUserPoolClient": true,
            "AllowedOAuthScopes": [&granted],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {client}"))
        .to_string();

    let answered = ok(
        &router,
        "GetClientToken",
        &json!({ "ClientId": client_id, "Secret": CLIENT_SECRET }),
    )
    .await;
    let token = answered["ClientAuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the grant must issue a token, got {answered}"))
        .to_string();

    // The token the rows present is a LIVE access token whose scopes are the resource
    // server's: the refusal below is about what it authorizes, not about what it is.
    let scopes = granted_scopes(case, &token);
    assert_eq!(
        scopes, granted,
        "case {case:?}: expected the granted scopes {granted:?}, got {scopes:?}"
    );
    assert!(
        !carries_the_self_service_scope(&scopes),
        "case {case:?}: the fixture must not carry {GRANTED_SCOPE:?}, got {scopes:?}"
    );

    for (operation, body) in self_service_calls(&token) {
        refused_as_an_invalid_token(&router, case, operation, &body).await;
    }
}

/// One pre-token-generation row: the contract the pool configures, what the reply asks of
/// the access token's scopes, and whether the minted token still authorizes the
/// self-service surface.
struct ScopeRow {
    case: &'static str,
    /// The pool's `PreTokenGenerationConfig.LambdaVersion`, which decides whether the
    /// reply's `claimsAndScopeOverrideDetails` is read at all.
    lambda_version: &'static str,
    /// The scopes the reply adds to the sign-in's own grant.
    add: Vec<&'static str>,
    /// The scopes it asks to be taken out of it.
    suppress: Vec<&'static str>,
    /// The whole `scope` claim the minted access token must then state.
    expected_scopes: &'static str,
}

/// RULE: a sign-in token whose `aws.cognito.signin.user.admin` scope a pre-token-generation
/// reply suppressed authorizes no self-service operation and is refused as a token that
/// does not authorize the call — while the same reply read under the first contract, which
/// overrides no scopes, leaves a token that is served.
#[tokio::test]
async fn a_token_whose_admin_scope_a_reply_suppressed_authorizes_no_self_service_operation() {
    let router = router();
    let function = trigger_function(&router, "self-service-scope-refusal").await;
    let username = "ada";

    let rows = [
        ScopeRow {
            case: "a V2_0 reply that suppresses the scope",
            lambda_version: "V2_0",
            add: vec![],
            suppress: vec![GRANTED_SCOPE],
            expected_scopes: "",
        },
        ScopeRow {
            case: "a V2_0 reply that suppresses the scope and adds another",
            lambda_version: "V2_0",
            add: vec![ADDED_SCOPE],
            suppress: vec![GRANTED_SCOPE],
            expected_scopes: ADDED_SCOPE,
        },
        ScopeRow {
            case: "the same reply read under the V1_0 contract, which overrides no scopes",
            lambda_version: "V1_0",
            add: vec![ADDED_SCOPE],
            suppress: vec![GRANTED_SCOPE],
            expected_scopes: GRANTED_SCOPE,
        },
    ];

    for (at, row) in rows.iter().enumerate() {
        let case = row.case;
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            // One pool per row, so no row's trigger configuration is another's.
            match at {
                0 => "scope-suppressed",
                1 => "scope-replaced",
                _ => "scope-retained",
            },
            json!({
                "PreTokenGenerationConfig": {
                    "LambdaVersion": row.lambda_version,
                    "LambdaArn": function,
                },
            }),
        )
        .await;
        grouped_user(&router, &user_pool_id, username).await;
        asking_through_the_user(
            &router,
            &user_pool_id,
            username,
            &json!({
                "claimsAndScopeOverrideDetails": {
                    "accessTokenGeneration": {
                        "scopesToAdd": row.add,
                        "scopesToSuppress": row.suppress,
                    },
                },
            }),
        )
        .await;

        let token = signed_in_access_token(&router, case, &client_id, username).await;
        let scopes = granted_scopes(case, &token);
        assert_eq!(
            scopes, row.expected_scopes,
            "case {case:?}: expected the access token's scope claim to be {:?}, got {scopes:?}",
            row.expected_scopes
        );

        if carries_the_self_service_scope(&scopes) {
            // The control: a token that kept the scope is SERVED, so the refusals above
            // are the scope check and not the suppression path.
            let answered = ok(&router, "GetUser", &json!({ "AccessToken": token })).await;
            assert_eq!(
                answered["Username"].as_str(),
                Some(username),
                "case {case:?}: a token carrying {GRANTED_SCOPE:?} must be served, got {answered}"
            );
            continue;
        }

        let before = stored_user(&router, &user_pool_id, username).await;
        for (operation, body) in self_service_calls(&token) {
            refused_as_an_invalid_token(&router, case, operation, &body).await;
        }
        // A refusal of the token writes nothing: the user the token was issued to is
        // still there, still holding the email the refused update asked to replace.
        let after = stored_user(&router, &user_pool_id, username).await;
        assert_eq!(
            attribute(&after, "email"),
            Some(format!("{username}@example.test")),
            "case {case:?}: a refused update must leave the stored email, got {after}"
        );
        assert_eq!(
            after, before,
            "case {case:?}: every refusal leaves the stored user as it was, got {after}"
        );
    }
}
