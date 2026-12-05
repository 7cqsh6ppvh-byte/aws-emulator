// SPDX-License-Identifier: CC0-1.0

//! The credential an administratively created account holds, read back through the
//! authentication factors it is configured for, over the wire, driven through the router
//! exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **`AdminCreateUser` gives the account it creates a password — the
//! one the request submitted, or one Amazon Cognito generates where it submitted none —
//! unless the account is the passwordless one the member documents: "to create a user with
//! no password, omit this parameter or submit a blank value. You can only create a
//! passwordless user when passwordless sign-in is available"
//! (`smithy_query(query="doc",shape="AdminCreateUserRequest",member="TemporaryPassword")`),
//! and what makes passwordless sign-in available is the pool admitting a first
//! authentication factor other than the password
//! (`SignInPolicyType.AllowedFirstAuthFactors`).** So whether anything DELIVERS the
//! invitation that would carry the password decides nothing about the account holding one,
//! which is what the password factor among `ConfiguredUserAuthFactors` reports.
//!
//! The rows span what the rule generalises over: a submitted password and none at all,
//! whether the invitation is suppressed or asked for over a medium, and a pool that admits a
//! passwordless first factor (a one-time password, a passkey) against one that admits the
//! password alone.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{ok, router};

/// A password inside the default pool policy (at least 8 characters, with an uppercase
/// letter, a lowercase letter, a number and a symbol).
const SUBMITTED_PASSWORD: &str = "Passw0rd!2024";

/// The user every row creates.
const USERNAME: &str = "ada.lovelace";

/// The email a row's account holds, which is what makes the email one-time-password factor
/// one the user is configured for.
const EMAIL: &str = "ada@example.com";

/// One row: the sign-in policy the pool is created with, the members the create carries, and
/// the factors the created account is configured for.
struct Row {
    case: &'static str,
    /// `Policies.SignInPolicy.AllowedFirstAuthFactors`, left unset when empty — which
    /// admits the password alone.
    first_auth_factors: &'static [&'static str],
    /// The members `AdminCreateUser` carries beside the pool and the username.
    create: Value,
    /// Whether the created account holds an email address, which is what makes the email
    /// one-time-password factor one it is configured for.
    holds_email: bool,
    /// The `ConfiguredUserAuthFactors` the account must report, in order.
    configured: &'static [&'static str],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a submitted temporary password",
            first_auth_factors: &[],
            create: json!({ "TemporaryPassword": SUBMITTED_PASSWORD }),
            holds_email: false,
            configured: &["PASSWORD"],
        },
        Row {
            case: "no temporary password, with the invitation suppressed",
            first_auth_factors: &[],
            create: json!({ "MessageAction": "SUPPRESS" }),
            holds_email: false,
            configured: &["PASSWORD"],
        },
        Row {
            case: "no temporary password, with the invitation asked for over email",
            first_auth_factors: &[],
            create: json!({ "DesiredDeliveryMediums": ["EMAIL"] }),
            holds_email: true,
            configured: &["PASSWORD", "EMAIL_OTP"],
        },
        Row {
            case: "no temporary password in a pool that admits a passkey first factor",
            first_auth_factors: &["PASSWORD", "WEB_AUTHN"],
            create: json!({ "MessageAction": "SUPPRESS" }),
            holds_email: true,
            configured: &["EMAIL_OTP"],
        },
        Row {
            case: "no temporary password in a pool where passwordless sign-in is available",
            first_auth_factors: &["PASSWORD", "EMAIL_OTP"],
            create: json!({ "MessageAction": "SUPPRESS" }),
            holds_email: true,
            configured: &["EMAIL_OTP"],
        },
        Row {
            case: "a submitted temporary password in that same pool",
            first_auth_factors: &["PASSWORD", "EMAIL_OTP"],
            create: json!({
                "TemporaryPassword": SUBMITTED_PASSWORD,
                "MessageAction": "SUPPRESS",
            }),
            holds_email: true,
            configured: &["PASSWORD", "EMAIL_OTP"],
        },
    ]
}

/// A pool for one row, and its minted id.
async fn pool_id(router: &MultiServiceRouter, case: &str, first_auth_factors: &[&str]) -> String {
    let mut request = json!({ "PoolName": "admin-created-credential-pool" });
    if let Some(target) = request.as_object_mut() {
        if !first_auth_factors.is_empty() {
            target.insert(
                "Policies".to_string(),
                json!({ "SignInPolicy": { "AllowedFirstAuthFactors": first_auth_factors } }),
            );
        }
    }
    let created = ok(router, "CreateUserPool", &request).await;
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted pool id: {created}"))
        .to_string()
}

/// The string members of `payload[member]`, empty where the member is absent.
fn string_list(payload: &Value, member: &str) -> Vec<String> {
    payload[member]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn an_administratively_created_account_holds_the_password_factor() {
    let router = router();
    for row in rows() {
        let case = row.case;
        let user_pool_id = pool_id(&router, case, row.first_auth_factors).await;

        let mut request = json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
        });
        if let Some(target) = request.as_object_mut() {
            if row.holds_email {
                target.insert(
                    "UserAttributes".to_string(),
                    json!([{ "Name": "email", "Value": EMAIL }]),
                );
            }
        }
        if let (Some(target), Some(members)) = (request.as_object_mut(), row.create.as_object()) {
            for (name, value) in members {
                target.insert(name.clone(), value.clone());
            }
        }
        let created = ok(&router, "AdminCreateUser", &request).await;

        // The created account is the one the administrator must give a new password to,
        // whichever way its first one was decided: "the user must change their password to
        // complete sign-in" (`UserStatusType`).
        assert_eq!(
            created["User"]["UserStatus"],
            json!("FORCE_CHANGE_PASSWORD"),
            "case {case:?}: the created account must owe a password change, got {created}"
        );

        let factors = ok(
            &router,
            "AdminGetUserAuthFactors",
            &json!({ "UserPoolId": user_pool_id, "Username": USERNAME }),
        )
        .await;
        let actual = string_list(&factors, "ConfiguredUserAuthFactors");
        let expected: Vec<String> = row
            .configured
            .iter()
            .map(|factor| (*factor).to_string())
            .collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?} in {factors}"
        );

        // The answer names the user it reports on, which is the stored username.
        assert_eq!(
            factors["Username"],
            json!(USERNAME),
            "case {case:?}: the answer names the user it reports on, got {factors}"
        );
    }
}

#[tokio::test]
async fn the_created_account_signs_in_with_the_password_it_was_given() {
    let router = router();
    // The password the request submitted is the account's credential, which the pool itself
    // accepts: a created account's first sign-in is the password change it owes.
    let case = "a submitted temporary password signs the account in";
    let user_pool_id = pool_id(&router, case, &[]).await;
    let client = ok(
        &router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "admin-created-credential-client",
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH"],
        }),
    )
    .await["UserPoolClient"]
        .clone();
    let client_id = client["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted client id: {client}"))
        .to_string();
    ok(
        &router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "TemporaryPassword": SUBMITTED_PASSWORD,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;

    let answered = ok(
        &router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": SUBMITTED_PASSWORD },
        }),
    )
    .await;
    assert_eq!(
        answered["ChallengeName"],
        json!("NEW_PASSWORD_REQUIRED"),
        "case {case:?}: the submitted password must sign the account in, got {answered}"
    );
}
