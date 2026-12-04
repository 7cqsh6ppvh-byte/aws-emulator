// SPDX-License-Identifier: CC0-1.0

//! WHICH MFA activation a user that holds nothing for any factor is refused, over the wire,
//! driven exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.AdminSetUserMFAPreference`).
//!
//! The rule under test: **the one factor whose activation needs something the user holds is
//! the software token — "users must register a TOTP authenticator before they set this as
//! their preferred MFA method"
//! (`smithy_query(query="doc",shape="SetUserMFAPreferenceRequest",member="SoftwareTokenMfaSettings")`)
//! — so activating THAT factor with no registered authenticator is refused
//! `InvalidParameterException` (400) with "User does not have delivery config set to turn on
//! <the MFA type the request named>", while activating a MESSAGE-delivered factor is served
//! and recorded whatever address the user holds for it.** The message settings "activate or
//! deactivate" their factor and set it as preferred and state no prerequisite
//! (`SMSMfaSettings`, `EmailMfaSettings`); the address a code is sent to is read where the
//! factor is PRESENTED, at the sign-in challenge that delivers it. Turning a factor OFF
//! needs nothing either way, so it is served.
//!
//! Each row's pool stores no `SoftwareTokenMfaConfiguration`, which is what makes the
//! refusal above the delivery-configuration sentence: a pool that DOES turn TOTP MFA on has
//! that configuration in place and reports the user's own missing verification instead, which
//! `mfa_preference_software_token_precondition.rs` is the table for.
//!
//! The rows span what the rule generalises over: every `UserMFASettingList` value — "the
//! possible values in this list are `SMS_MFA`, `EMAIL_OTP`, and `SOFTWARE_TOKEN_MFA`"
//! (`smithy_query(query="shape",shape="UserMFASettingListType")`) — the software token, whose
//! configuration is a registered authenticator rather than a message medium, and the two
//! message factors, and whether the request also marks the factor as the preferred one. The
//! self-service twin of this write is held to the same rule, over the same three settings, in
//! `set_user_mfa_preference.rs`.
//!
//! The pools and users are real: they come from `CreateUserPool` and `AdminCreateUser`, and
//! what a refused request left behind is read back through `AdminGetUser`.
//!
//! Each table row names the case it asserts and every assertion reports the actual value.

use serde_json::{json, Map, Value};

use super::log_delivery_configuration::{call, error_code, error_message, ok, pool, router};

/// The error code a request asking for an activation the user cannot receive carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The user every row sets a preference for: created with no contact attribute at all and
/// no registered authenticator, so no factor has a delivery configuration.
const USERNAME: &str = "mfa-preference-user";

/// The sentence an activation the user has no delivery configuration for is refused with.
fn no_delivery_config(setting: &str) -> String {
    format!("User does not have delivery config set to turn on {setting}")
}

/// The request this write takes: the settings structure `member`, asking for `enabled` and
/// for the factor to be `preferred`, submitted for the one fixture user.
fn preference(user_pool_id: &str, member: &str, enabled: bool, preferred: bool) -> Value {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    body.insert("Username".to_string(), json!(USERNAME));
    body.insert(
        member.to_string(),
        json!({ "Enabled": enabled, "PreferredMfa": preferred }),
    );
    Value::Object(body)
}

/// One row: the settings structure the request submits, the `UserMFASettingList` value it
/// names, whether it also asks for that factor to be preferred, and what the activation
/// earns.
struct Row {
    case: &'static str,
    /// The input member the factor is submitted on.
    member: &'static str,
    /// The `UserMFASettingList` value the factor is reported under, which the refusal names
    /// and which a served activation activates.
    setting: &'static str,
    preferred: bool,
    /// Whether the activation is REFUSED for the authenticator the model requires, or served
    /// and recorded.
    refused: bool,
}

#[tokio::test]
async fn which_activation_a_user_holding_nothing_for_any_factor_is_refused_for() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose user receives no factor", None).await;
    ok(
        &router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;

    let rows = [
        Row {
            case: "SMS message MFA for a user with no phone number",
            member: "SMSMfaSettings",
            setting: "SMS_MFA",
            preferred: false,
            refused: false,
        },
        Row {
            case: "email message MFA for a user with no email address",
            member: "EmailMfaSettings",
            setting: "EMAIL_OTP",
            preferred: false,
            refused: false,
        },
        Row {
            case: "software token MFA for a user with no registered authenticator",
            member: "SoftwareTokenMfaSettings",
            setting: "SOFTWARE_TOKEN_MFA",
            preferred: false,
            refused: true,
        },
        Row {
            case: "software token MFA asked for as the preferred factor as well",
            member: "SoftwareTokenMfaSettings",
            setting: "SOFTWARE_TOKEN_MFA",
            preferred: true,
            refused: true,
        },
        Row {
            case: "SMS message MFA asked for as the preferred factor as well",
            member: "SMSMfaSettings",
            setting: "SMS_MFA",
            preferred: true,
            refused: false,
        },
    ];

    for row in rows {
        let body = preference(&user_pool_id, row.member, true, row.preferred);
        let (status, payload) = call(&router, "AdminSetUserMFAPreference", &body).await;
        if row.refused {
            assert_eq!(
                (status, error_code(&payload)),
                (400, INVALID_PARAMETER),
                "case {:?}: expected a 400 {INVALID_PARAMETER}, got {status} with {payload}",
                row.case
            );
            let message = error_message(&payload);
            let expected = no_delivery_config(row.setting);
            assert_eq!(
                message, expected,
                "case {:?}: expected {expected:?}, got {message:?}",
                row.case
            );
        } else {
            assert_eq!(
                status, 200,
                "case {:?}: expected the activation to be served, got {status} with {payload}",
                row.case
            );
        }
        // What the write left behind, read back through the administrative read: a refused
        // request activates nothing, and a served one activates exactly the factor it named.
        let read = ok(
            &router,
            "AdminGetUser",
            &json!({ "UserPoolId": user_pool_id, "Username": USERNAME }),
        )
        .await;
        let activated: Vec<&str> = read["UserMFASettingList"]
            .as_array()
            .map(|settings| settings.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if row.refused {
            assert!(
                !activated.contains(&row.setting),
                "case {:?}: a refused request activates nothing, got {read}",
                row.case
            );
        } else {
            assert!(
                activated.contains(&row.setting),
                "case {:?}: expected {:?} activated, got {read}",
                row.case,
                row.setting
            );
        }
        // Whatever this row asked for, the next row starts from a user holding nothing for
        // the factor it is about: the served rows above are turned back off.
        if !row.refused {
            let (status, payload) = call(
                &router,
                "AdminSetUserMFAPreference",
                &preference(&user_pool_id, row.member, false, false),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: turning the factor back off is served, got {status} with {payload}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn turning_a_factor_off_needs_no_delivery_configuration() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose user turns a factor off", None).await;
    ok(
        &router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;

    // The refusal above answers an ACTIVATION of the one factor that needs a registration,
    // and not every write: the same user, asked to turn each factor off, is served, because a
    // factor that is off reaches nobody.
    for member in [
        "SMSMfaSettings",
        "EmailMfaSettings",
        "SoftwareTokenMfaSettings",
    ] {
        let body = preference(&user_pool_id, member, false, false);
        let (status, payload) = call(&router, "AdminSetUserMFAPreference", &body).await;
        assert_eq!(
            status, 200,
            "case {member:?}: turning a factor off is served, got {status} with {payload}"
        );
    }
    let read: Value = ok(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": USERNAME }),
    )
    .await;
    assert!(
        read["UserMFASettingList"]
            .as_array()
            .is_none_or(|activated| activated.is_empty()),
        "a user that turned every factor off has none activated, got {read}"
    );
}
