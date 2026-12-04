// SPDX-License-Identifier: CC0-1.0

//! What a call authorized by an access token answers once the POOL, the APP CLIENT or
//! the USER behind that token no longer matches the state it was issued against, over
//! the wire (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! RULE: an operation that identifies its caller by an access token alone resolves what
//! the token NAMES in one order — the user pool, that pool's app client, the user, and
//! that user's own state — and refuses with the error for the first of them that no
//! longer answers: a pool this service no longer holds and an app client its pool no
//! longer holds are the resources that cannot be found, each named in the sentence,
//! because the caller named neither; a name no user of the pool holds is the user that
//! cannot be found; a name ANOTHER user holds now is reported by that user's state —
//! a registration waiting on its confirmation as such, and any other user holding the
//! name as a token that is not that user's; a deactivated user is reported as that
//! state, ahead of the revocation deactivating it caused; and the token's own
//! revocation is reported last, so it is what a caller sees once the user is activated
//! again. The same reading decides a REFRESH, which reports a profile that is gone as
//! deleted and a user owing a new password by the error the operation models for it.
//!
//! The rows span what changed behind the token (the pool, the app client, the user, the
//! state of the user that holds its name now, and the user's deactivation) and the
//! operation asked — readers, writers, the attribute verification flow and the
//! software-token registration — because the reading is the shared one and not any one
//! handler's. Every refusal is checked to leave the stored user exactly as it was, and
//! each assertion names its case and reports the value it got.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service,
//! reached through the test crate root rather than copied.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{call, error_code, error_message, ok, router};

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// Another one, for the row whose operation proposes a new password.
const OTHER_PASSWORD: &str = "Passw0rd!2025";

/// The sentence a token whose user is no longer the user holding its name is refused
/// with: the token resolves, and it is simply not that user's.
const NOT_THIS_USERS_TOKEN: &str = "Invalid access token.";

/// The sentence a name no user of the pool holds at all earns.
const USER_NOT_FOUND: &str = "User does not exist.";

/// The sentence a registration waiting on its confirmation earns.
const USER_NOT_CONFIRMED: &str = "User is not confirmed.";

/// The sentence a DEACTIVATED user earns, reported ahead of the revocation that
/// deactivating it caused.
const USER_DISABLED: &str = "User is disabled.";

/// The sentence a token this service has revoked earns.
const ACCESS_TOKEN_REVOKED: &str = "Access Token has been revoked";

/// The sentence a value this service resolves to no access token at all earns.
const INVALID_ACCESS_TOKEN: &str = "Invalid Access Token";

/// A created pool, one app client of it, and the user signed in through that client.
struct Fixture {
    user_pool_id: String,
    client_id: String,
    username: String,
    access_token: String,
    refresh_token: String,
}

/// Create a pool, an app client serving the password and refresh flows, a confirmed
/// user carrying a nickname and a verified email, and sign that user in.
async fn fixture(router: &MultiServiceRouter, pool_name: &str, username: &str) -> Fixture {
    let user_pool_id = pool(router, pool_name).await;
    let client_id = app_client(router, &user_pool_id).await;
    confirmed_user(router, &user_pool_id, username).await;
    let signed_in = sign_in(router, &client_id, username).await;
    Fixture {
        user_pool_id,
        client_id,
        username: username.to_string(),
        access_token: member(&signed_in, "AccessToken"),
        refresh_token: member(&signed_in, "RefreshToken"),
    }
}

/// Create a pool named `pool_name` and return its minted id.
async fn pool(router: &MultiServiceRouter, pool_name: &str) -> String {
    let created = ok(router, "CreateUserPool", &json!({ "PoolName": pool_name })).await;
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string()
}

/// Create an app client of `user_pool_id` that serves the password and refresh flows,
/// and return its minted id.
async fn app_client(router: &MultiServiceRouter, user_pool_id: &str) -> String {
    let created = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "token-state-client",
            "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    )
    .await;
    created["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {created}"))
        .to_string()
}

/// Create `username` in `user_pool_id` with a permanent password, a nickname and a
/// verified email, which leaves it `CONFIRMED`.
async fn confirmed_user(router: &MultiServiceRouter, user_pool_id: &str, username: &str) {
    ok(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "UserAttributes": [
                { "Name": "nickname", "Value": "Ada" },
                { "Name": "email", "Value": "ada@example.test" },
                { "Name": "email_verified", "Value": "true" },
            ],
        }),
    )
    .await;
    ok(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
}

/// Sign `username` in through `client_id` and return the `AuthenticationResult`.
async fn sign_in(router: &MultiServiceRouter, client_id: &str, username: &str) -> Value {
    let payload = ok(
        router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    payload["AuthenticationResult"].clone()
}

/// The named token of an `AuthenticationResult`, which a completed sign-in carries.
fn member(result: &Value, name: &str) -> String {
    result[name]
        .as_str()
        .filter(|token| !token.is_empty())
        .unwrap_or_else(|| panic!("a completed sign-in carries a {name}, got {result}"))
        .to_string()
}

/// The stored user `username` of `user_pool_id`, as the administrative reader renders
/// it: the state every refusal below has to leave untouched.
async fn stored_user(router: &MultiServiceRouter, user_pool_id: &str, username: &str) -> Value {
    ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await
}

/// The operations one row asks, each with the members it carries beside the
/// `AccessToken` that authorizes it. They span the self-service surface the shared
/// token reading answers for: three readers, three attribute and credential writers,
/// the verification flow and the software-token registration.
fn token_requests(access_token: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("GetUser", json!({ "AccessToken": access_token })),
        ("GetUserAuthFactors", json!({ "AccessToken": access_token })),
        ("ListDevices", json!({ "AccessToken": access_token })),
        (
            "UpdateUserAttributes",
            json!({
                "AccessToken": access_token,
                "UserAttributes": [{ "Name": "nickname", "Value": "Rewritten" }],
            }),
        ),
        (
            "DeleteUserAttributes",
            json!({
                "AccessToken": access_token,
                "UserAttributeNames": ["nickname"],
            }),
        ),
        (
            "ChangePassword",
            json!({
                "AccessToken": access_token,
                "PreviousPassword": GOOD_PASSWORD,
                "ProposedPassword": OTHER_PASSWORD,
            }),
        ),
        (
            "SetUserMFAPreference",
            json!({
                "AccessToken": access_token,
                "SoftwareTokenMfaSettings": { "Enabled": true, "PreferredMfa": true },
            }),
        ),
        (
            "SetUserSettings",
            json!({ "AccessToken": access_token, "MFAOptions": [] }),
        ),
        (
            "GetUserAttributeVerificationCode",
            json!({ "AccessToken": access_token, "AttributeName": "email" }),
        ),
        (
            "VerifyUserAttribute",
            json!({
                "AccessToken": access_token,
                "AttributeName": "email",
                "Code": "000000",
            }),
        ),
        (
            "VerifySoftwareToken",
            json!({ "AccessToken": access_token, "UserCode": "000000" }),
        ),
    ]
}

/// What one row changes behind the token it then presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Changed {
    /// The user pool is deleted.
    Pool,
    /// The app client the token was issued for is deleted, the pool staying.
    AppClient,
    /// The user is deleted and its name left free.
    User,
    /// The user is deleted and its name taken by a sign-up nobody confirmed.
    UsernameRetakenUnconfirmed,
    /// The user is deleted and its name taken by another CONFIRMED profile.
    UsernameRetakenConfirmed,
    /// The user is deactivated.
    UserDeactivated,
}

/// One row of the table: what changed behind the token, and the refusal every
/// operation then owes.
struct Row {
    case: &'static str,
    changed: Changed,
    code: &'static str,
}

/// The rows span every part of the state behind an access token that a later call can
/// find changed.
const ROWS: &[Row] = &[
    Row {
        case: "the user pool is deleted",
        changed: Changed::Pool,
        code: "ResourceNotFoundException",
    },
    Row {
        case: "the app client the token was issued for is deleted",
        changed: Changed::AppClient,
        code: "ResourceNotFoundException",
    },
    Row {
        case: "the user is deleted and its name left free",
        changed: Changed::User,
        code: "UserNotFoundException",
    },
    Row {
        case: "the user's name is taken again by an unconfirmed sign-up",
        changed: Changed::UsernameRetakenUnconfirmed,
        code: "UserNotConfirmedException",
    },
    Row {
        case: "the user's name is taken again by another confirmed profile",
        changed: Changed::UsernameRetakenConfirmed,
        code: "NotAuthorizedException",
    },
    Row {
        case: "the user is deactivated",
        changed: Changed::UserDeactivated,
        code: "NotAuthorizedException",
    },
];

#[tokio::test]
async fn a_token_is_refused_for_the_first_thing_behind_it_that_no_longer_answers() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let fixture = fixture(&router, "token-state-pool", "ada").await;

        // The token works while nothing behind it has changed, so every refusal below
        // is the row's own and not a token that never authorized anything.
        let read = ok(
            &router,
            "GetUser",
            &json!({ "AccessToken": &fixture.access_token }),
        )
        .await;
        assert_eq!(
            read["Username"],
            json!(fixture.username),
            "case {case:?}: the token must name its user first, got {read}"
        );

        let expected_message = apply(&router, case, row.changed, &fixture).await;
        // The stored user as the row's change left it, which no refused call may move.
        // Two rows leave nothing to read back: one deletes the pool the reader would
        // name, the other the user itself.
        let readable = !matches!(row.changed, Changed::Pool | Changed::User);
        let before = if readable {
            stored_user(&router, &fixture.user_pool_id, &fixture.username).await
        } else {
            Value::Null
        };

        for (operation, body) in token_requests(&fixture.access_token) {
            let (status, payload) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (400, row.code, expected_message.as_str()),
                "case {case:?}: {operation} must answer (400, {:?}, {expected_message:?}), \
                 got ({status}, {:?}, {:?})",
                row.code,
                error_code(&payload),
                error_message(&payload)
            );
        }

        // Nothing the refused calls asked for was written: the stored user reads back
        // exactly as the row's own change left it.
        if readable {
            let after = stored_user(&router, &fixture.user_pool_id, &fixture.username).await;
            assert_eq!(
                after, before,
                "case {case:?}: a refused call must leave the stored user as it was, got {after}"
            );
        }
    }
}

/// Make the row's change, and answer the sentence the refusals then carry — which for
/// a pool and an app client names the id the token carries, since the caller named
/// neither.
async fn apply(
    router: &MultiServiceRouter,
    case: &str,
    changed: Changed,
    fixture: &Fixture,
) -> String {
    match changed {
        Changed::Pool => {
            ok(
                router,
                "DeleteUserPool",
                &json!({ "UserPoolId": &fixture.user_pool_id }),
            )
            .await;
            format!("User pool {} does not exist.", fixture.user_pool_id)
        }
        Changed::AppClient => {
            ok(
                router,
                "DeleteUserPoolClient",
                &json!({
                    "UserPoolId": &fixture.user_pool_id,
                    "ClientId": &fixture.client_id,
                }),
            )
            .await;
            format!("User pool client {} does not exist.", fixture.client_id)
        }
        Changed::User => {
            delete_user(router, fixture).await;
            USER_NOT_FOUND.to_string()
        }
        Changed::UsernameRetakenUnconfirmed => {
            delete_user(router, fixture).await;
            // A sign-up leaves the new profile `UNCONFIRMED`, which is the state the
            // refusal then reports.
            ok(
                router,
                "SignUp",
                &json!({
                    "ClientId": &fixture.client_id,
                    "Username": &fixture.username,
                    "Password": GOOD_PASSWORD,
                }),
            )
            .await;
            let retaken = stored_user(router, &fixture.user_pool_id, &fixture.username).await;
            assert_eq!(
                retaken["UserStatus"],
                json!("UNCONFIRMED"),
                "case {case:?}: the name must be held by an unconfirmed profile, got {retaken}"
            );
            USER_NOT_CONFIRMED.to_string()
        }
        Changed::UsernameRetakenConfirmed => {
            delete_user(router, fixture).await;
            confirmed_user(router, &fixture.user_pool_id, &fixture.username).await;
            let retaken = stored_user(router, &fixture.user_pool_id, &fixture.username).await;
            assert_eq!(
                retaken["UserStatus"],
                json!("CONFIRMED"),
                "case {case:?}: the name must be held by a confirmed profile, got {retaken}"
            );
            NOT_THIS_USERS_TOKEN.to_string()
        }
        Changed::UserDeactivated => {
            ok(
                router,
                "AdminDisableUser",
                &json!({
                    "UserPoolId": &fixture.user_pool_id,
                    "Username": &fixture.username,
                }),
            )
            .await;
            USER_DISABLED.to_string()
        }
    }
}

/// Delete the fixture's user administratively, leaving its name free.
async fn delete_user(router: &MultiServiceRouter, fixture: &Fixture) {
    ok(
        router,
        "AdminDeleteUser",
        &json!({
            "UserPoolId": &fixture.user_pool_id,
            "Username": &fixture.username,
        }),
    )
    .await;
}

/// RULE, on the ORDER of the last two steps: while the user is deactivated the refusal
/// reports that state, and once it is activated again the token carries the revocation
/// deactivating it caused — so a caller is told what to change at each point, and a
/// fresh sign-in is what restores a working session.
#[tokio::test]
async fn a_deactivated_users_token_reports_the_user_then_its_revocation() {
    let router = router();
    let fixture = fixture(&router, "deactivation-pool", "ada").await;

    ok(
        &router,
        "AdminDisableUser",
        &json!({ "UserPoolId": &fixture.user_pool_id, "Username": &fixture.username }),
    )
    .await;
    refused(
        &router,
        "while the user is deactivated",
        "GetUser",
        &json!({ "AccessToken": &fixture.access_token }),
        "NotAuthorizedException",
        USER_DISABLED,
    )
    .await;

    ok(
        &router,
        "AdminEnableUser",
        &json!({ "UserPoolId": &fixture.user_pool_id, "Username": &fixture.username }),
    )
    .await;
    refused(
        &router,
        "after the user is activated again",
        "GetUser",
        &json!({ "AccessToken": &fixture.access_token }),
        "NotAuthorizedException",
        ACCESS_TOKEN_REVOKED,
    )
    .await;

    // The user itself may sign in again, and the token that sign-in issues is served:
    // what the deactivation ended is the session, not the profile.
    let again = sign_in(&router, &fixture.client_id, &fixture.username).await;
    let read = ok(
        &router,
        "GetUser",
        &json!({ "AccessToken": member(&again, "AccessToken") }),
    )
    .await;
    assert_eq!(
        read["Username"],
        json!(fixture.username),
        "a fresh sign-in must authorize the self-service surface again, got {read}"
    );
}

/// RULE, at the boundary: an operation that models FEWER of these errors raises the
/// one it does declare for the same state. `GlobalSignOut` models no
/// `UserNotFoundException` and `AssociateSoftwareToken` neither that nor
/// `UserNotConfirmedException`
/// (`smithy_query(query="operation",operation="GlobalSignOut,AssociateSoftwareToken")`),
/// so a token naming a user that is gone is refused by the one each declares — while
/// the pool and the app client the token names are the resources that cannot be found
/// on both, exactly as on the rest of the surface.
#[tokio::test]
async fn an_operation_that_models_fewer_errors_uses_the_one_it_declares() {
    // A token whose USER is gone, on both operations.
    let emulator = router();
    let user_gone = fixture(&emulator, "boundary-user-pool", "ada").await;
    delete_user(&emulator, &user_gone).await;
    refused(
        &emulator,
        "GlobalSignOut with a token whose user is gone",
        "GlobalSignOut",
        &json!({ "AccessToken": &user_gone.access_token }),
        "NotAuthorizedException",
        INVALID_ACCESS_TOKEN,
    )
    .await;
    refused(
        &emulator,
        "AssociateSoftwareToken with a token whose user is gone",
        "AssociateSoftwareToken",
        &json!({ "AccessToken": &user_gone.access_token }),
        "ResourceNotFoundException",
        USER_NOT_FOUND,
    )
    .await;

    // A token whose APP CLIENT is gone: the resource both report, by its id.
    let elsewhere = router();
    let client_deleted = fixture(&elsewhere, "boundary-client-pool", "ada").await;
    ok(
        &elsewhere,
        "DeleteUserPoolClient",
        &json!({
            "UserPoolId": &client_deleted.user_pool_id,
            "ClientId": &client_deleted.client_id,
        }),
    )
    .await;
    let client_gone = format!(
        "User pool client {} does not exist.",
        client_deleted.client_id
    );
    for operation in ["GlobalSignOut", "AssociateSoftwareToken"] {
        refused(
            &elsewhere,
            "a token whose app client is gone",
            operation,
            &json!({ "AccessToken": &client_deleted.access_token }),
            "ResourceNotFoundException",
            &client_gone,
        )
        .await;
    }
}

/// RULE, on the refresh surface: a refresh whose token names a profile the pool no
/// longer holds is refused as the deleted user it is, and one whose user owes a new
/// password by the error the operation models for that state — the token exchange
/// declares no `PasswordResetRequiredException`
/// (`smithy_query(query="operation",operation="GetTokensFromRefreshToken")`), so it
/// reports the invalid parameter instead, while the sign-in that does declare it raises
/// it.
#[tokio::test]
async fn a_refresh_reports_the_state_of_the_user_behind_the_token() {
    // A profile that is gone, on both operations a refresh token authorizes.
    let emulator = router();
    let user_gone = fixture(&emulator, "refresh-user-pool", "ada").await;
    delete_user(&emulator, &user_gone).await;
    let deleted = "The user has been deleted for the associated refresh token";
    refused(
        &emulator,
        "the exchange with a deleted user's refresh token",
        "GetTokensFromRefreshToken",
        &json!({
            "ClientId": &user_gone.client_id,
            "RefreshToken": &user_gone.refresh_token,
        }),
        "NotAuthorizedException",
        deleted,
    )
    .await;
    refused(
        &emulator,
        "the sign-in with a deleted user's refresh token",
        "InitiateAuth",
        &json!({
            "ClientId": &user_gone.client_id,
            "AuthFlow": "REFRESH_TOKEN_AUTH",
            "AuthParameters": { "REFRESH_TOKEN": &user_gone.refresh_token },
        }),
        "NotAuthorizedException",
        deleted,
    )
    .await;

    // A user Amazon Cognito is waiting on a new password from: the sentence is the
    // same on both, and the error class is the one each operation models for it.
    let elsewhere = router();
    let reset = fixture(&elsewhere, "refresh-reset-pool", "ada").await;
    // The live refresh token refreshes while the user may sign in, so each refusal
    // below comes from the user's state and nothing else.
    ok(
        &elsewhere,
        "GetTokensFromRefreshToken",
        &json!({
            "ClientId": &reset.client_id,
            "RefreshToken": &reset.refresh_token,
        }),
    )
    .await;
    ok(
        &elsewhere,
        "AdminResetUserPassword",
        &json!({ "UserPoolId": &reset.user_pool_id, "Username": &reset.username }),
    )
    .await;
    let reset_required = "Password reset required for the user";
    refused(
        &elsewhere,
        "the exchange for a user owing a new password",
        "GetTokensFromRefreshToken",
        &json!({
            "ClientId": &reset.client_id,
            "RefreshToken": &reset.refresh_token,
        }),
        "InvalidParameterException",
        reset_required,
    )
    .await;
    refused(
        &elsewhere,
        "the sign-in for a user owing a new password",
        "InitiateAuth",
        &json!({
            "ClientId": &reset.client_id,
            "AuthFlow": "REFRESH_TOKEN_AUTH",
            "AuthParameters": { "REFRESH_TOKEN": &reset.refresh_token },
        }),
        "PasswordResetRequiredException",
        reset_required,
    )
    .await;
}

/// RULE, for the session a challenge hands out: a response naming an app client the
/// pool no longer holds leaves the `USERNAME`/`ClientId` pair of the request
/// unresolved, so both response operations answer the one sentence this service gives
/// an unresolved pair — which discloses neither half.
#[tokio::test]
async fn a_challenge_response_naming_a_deleted_app_client_reports_the_pair() {
    let pair_not_found = "Username/client id combination not found.";
    for operation in ["RespondToAuthChallenge", "AdminRespondToAuthChallenge"] {
        let router = router();
        let user_pool_id = pool(&router, "challenge-pool").await;
        let client_id = app_client(&router, &user_pool_id).await;
        // A user an administrator created holds a temporary password, so its first
        // sign-in is served the new-password challenge.
        ok(
            &router,
            "AdminCreateUser",
            &json!({
                "UserPoolId": &user_pool_id,
                "Username": "ada",
                "TemporaryPassword": GOOD_PASSWORD,
            }),
        )
        .await;
        let challenged = ok(
            &router,
            "InitiateAuth",
            &json!({
                "ClientId": &client_id,
                "AuthFlow": "USER_PASSWORD_AUTH",
                "AuthParameters": { "USERNAME": "ada", "PASSWORD": GOOD_PASSWORD },
            }),
        )
        .await;
        assert_eq!(
            challenged["ChallengeName"],
            json!("NEW_PASSWORD_REQUIRED"),
            "case {operation:?}: the first sign-in must be challenged, got {challenged}"
        );
        let session = challenged["Session"]
            .as_str()
            .unwrap_or_else(|| panic!("case {operation:?}: the challenge carries a session"))
            .to_string();

        ok(
            &router,
            "DeleteUserPoolClient",
            &json!({ "UserPoolId": &user_pool_id, "ClientId": &client_id }),
        )
        .await;

        let mut body = json!({
            "ClientId": &client_id,
            "ChallengeName": "NEW_PASSWORD_REQUIRED",
            "Session": session,
            "ChallengeResponses": {
                "USERNAME": "ada",
                "NEW_PASSWORD": OTHER_PASSWORD,
            },
        });
        if operation == "AdminRespondToAuthChallenge" {
            body["UserPoolId"] = json!(&user_pool_id);
        }
        refused(
            &router,
            "a session whose app client is gone",
            operation,
            &body,
            "ResourceNotFoundException",
            pair_not_found,
        )
        .await;
    }
}

/// Assert that `operation` refuses `body` with the 400 `code` carrying `message`.
async fn refused(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
    code: &str,
    message: &str,
) {
    let (status, payload) = call(router, operation, body).await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (400, code, message),
        "case {case:?}: {operation} must answer (400, {code:?}, {message:?}), \
         got ({status}, {:?}, {:?})",
        error_code(&payload),
        error_message(&payload)
    );
}
