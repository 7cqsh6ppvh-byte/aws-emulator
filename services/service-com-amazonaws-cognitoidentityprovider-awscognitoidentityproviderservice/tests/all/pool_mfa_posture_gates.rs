// SPDX-License-Identifier: CC0-1.0

//! The POOL's multi-factor configuration as a gate: which per-user MFA state a
//! pool admits, and which sign-in it challenges.
//!
//! The rules under test:
//!
//! * A software-token ASSOCIATION enrols the user in a factor the POOL
//!   activates: `SoftwareTokenMfaConfigType.Enabled` is "the activation state of
//!   TOTP MFA", so `AssociateSoftwareToken` is served exactly while the pool
//!   activates it, and refused with the error the model declares for a pool that
//!   has not — `SoftwareTokenMFANotFoundException`, "thrown when the software
//!   token time-based one-time password (TOTP) multi-factor authentication (MFA)
//!   isn't activated for the user pool". The configuration is read LIVE, so
//!   turning the factor on makes the enrolment possible and turning it off takes
//!   it away again. The VERIFICATION registers the key the user DID associate,
//!   whatever the pool's mode has become since, and reports the user's own
//!   missing enrolment for a user that associated none.
//! * An `MFAOptionType` "applies only to SMS multi-factor authentication (MFA)
//!   configurations", so storing one changes the user's MFA setting:
//!   `SetUserSettings` and `AdminSetUserSettings` store an option only while the
//!   pool asks for a second factor at all. An empty list changes nothing, so it
//!   is served whatever mode the pool is in.
//! * An `MFAOptions.AttributeName` is judged against its declared FORM first
//!   (`AttributeNameType` is `@length(1..32)`) and against the one attribute an
//!   option may name second.
//! * `MfaConfiguration` "sets multi-factor authentication (MFA) to be on, off,
//!   or optional", so a pool with it off challenges NO sign-in for a second
//!   factor whatever factors its users hold — and turning it back on challenges
//!   over those same factors again.
//!
//! Every pool, app client, user, token and factor below is real: they come from
//! `CreateUserPool`, `SetUserPoolMfaConfig`, `CreateUserPoolClient`,
//! `AdminCreateUser`, `AdminSetUserPassword`, `InitiateAuth`,
//! `AssociateSoftwareToken` and `VerifySoftwareToken`, and every write is read
//! back through `GetUser` or `AdminGetUser`.

use std::time::SystemTime;

use serde_json::{json, Map, Value};

use super::software_token_setup::{
    app_client, current_step, dispatch, emulator, error_code, error_message, ok, ok_self_service,
    one_time_password, pool, Emulator, GOOD_PASSWORD,
};

/// The status every refusal below carries: each of these errors is annotated
/// `@httpError` 400 in this service's model.
const REFUSED: u16 = 400;

/// The user every pool below holds.
const USERNAME: &str = "ada";

/// The phone number that user holds, verified, so the SMS factor has a
/// destination.
const PHONE_NUMBER: &str = "+15550100001";

/// The Amazon SNS caller a pool sends its SMS messages through
/// (`SmsConfigurationType.SnsCallerArn`).
const SNS_CALLER_ARN: &str = "arn:aws:iam::000000000000:role/sms-caller";

/// The `UserMFASettingList` value for SMS message MFA.
const SMS_MFA: &str = "SMS_MFA";

/// The one attribute an MFA option may name
/// (`MFAOptionType.AttributeName`: "the only valid value is `phone_number`").
const MFA_OPTION_ATTRIBUTE: &str = "phone_number";

/// The sentence a software-token ASSOCIATION owes a pool that has not activated
/// TOTP MFA.
const TOTP_NOT_ENABLED: &str = "Software Token MFA has not been enabled by the userPool.";

/// The sentence a VERIFICATION owes a user that has associated no key, which is
/// the user's own half of the enrolment.
const NO_SOFTWARE_TOKEN: &str = "Software Token MFA does not exist for the user.";

/// The sentence a per-user MFA setting earns on a pool whose MFA is off.
const MFA_OFF: &str = "Cannot change the MFA setting when the user pool MFA is off.";

/// A pool, its app client, one user of it and that user's access token.
struct Fixture {
    user_pool_id: String,
    client_id: String,
    access_token: String,
}

/// Create a pool named `name` with `extra` merged into the create, one app
/// client, and one user holding a verified phone number, signed in.
async fn fixture(emulator: &Emulator, name: &str, extra: Value) -> Fixture {
    let user_pool_id = pool(emulator, name, extra).await;
    let client_id = app_client(emulator, &user_pool_id, "posture-client", json!({})).await;
    ok(
        emulator,
        "AdminCreateUser",
        &json!({
            "UserPoolId": &user_pool_id,
            "Username": USERNAME,
            "MessageAction": "SUPPRESS",
            "UserAttributes": [
                { "Name": "phone_number", "Value": PHONE_NUMBER },
                { "Name": "phone_number_verified", "Value": "true" },
            ],
        }),
    )
    .await;
    ok(
        emulator,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": &user_pool_id,
            "Username": USERNAME,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    let signed_in = ok_self_service(
        emulator,
        "InitiateAuth",
        &json!({
            "ClientId": &client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    let access_token = signed_in["AuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("a sign-in with no factor outstanding issues a token: {signed_in}")
        })
        .to_string();
    Fixture {
        user_pool_id,
        client_id,
        access_token,
    }
}

/// Leave the pool `user_pool_id` with `members` as its whole MFA configuration.
async fn configure_mfa(emulator: &Emulator, user_pool_id: &str, members: Value) {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    if let Some(members) = members.as_object() {
        for (name, value) in members {
            body.insert(name.clone(), value.clone());
        }
    }
    ok(emulator, "SetUserPoolMfaConfig", &Value::Object(body)).await;
}

/// The MFA configuration that activates TOTP MFA on a pool.
fn totp_on() -> Value {
    json!({
        "MfaConfiguration": "OPTIONAL",
        "SoftwareTokenMfaConfiguration": { "Enabled": true },
    })
}

/// One row of the TOTP-gate table: the MFA configuration the pool is left with,
/// and whether a software-token setup is served on it.
#[derive(Clone, Debug)]
struct TotpPosture {
    /// What this row asserts.
    case: &'static str,
    /// The whole `SetUserPoolMfaConfig` request, beside the pool id. `None`
    /// leaves the pool as the create left it, which activates no factor.
    configured: Option<Value>,
    /// Whether the setup calls are served.
    served: bool,
}

/// The rows span the postures a pool can be in over this one factor: never
/// configured, configured off, configured on, and the mode turned off with the
/// factor's own block gone.
fn totp_postures() -> Vec<TotpPosture> {
    vec![
        TotpPosture {
            case: "a pool that was never given an MFA configuration",
            configured: None,
            served: false,
        },
        TotpPosture {
            case: "a pool whose TOTP MFA configuration is turned off",
            configured: Some(json!({
                "MfaConfiguration": "OPTIONAL",
                "SoftwareTokenMfaConfiguration": { "Enabled": false },
            })),
            served: false,
        },
        TotpPosture {
            case: "a pool whose MFA is off, so it holds no factor configuration at all",
            configured: Some(json!({ "MfaConfiguration": "OFF" })),
            served: false,
        },
        TotpPosture {
            case: "a pool that activates TOTP MFA",
            configured: Some(totp_on()),
            served: true,
        },
        TotpPosture {
            case: "a pool that requires MFA and activates TOTP",
            configured: Some(json!({
                "MfaConfiguration": "ON",
                "SoftwareTokenMfaConfiguration": { "Enabled": true },
            })),
            served: true,
        },
    ]
}

/// RULE: a software-token ASSOCIATION enrols the user in a factor the POOL
/// activates, so it is served exactly while the pool's
/// `SoftwareTokenMfaConfiguration` turns TOTP MFA on and refused with the error
/// the model declares for a pool that has not — and on such a pool the user has
/// associated nothing, so a verification reports the user's own missing
/// enrolment.
#[tokio::test]
async fn a_software_token_setup_needs_the_pool_to_activate_totp() {
    for (index, row) in totp_postures().into_iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let fixture = fixture(&emulator, &format!("totp-gate-pool-{index}"), json!({})).await;
        if let Some(configured) = row.configured {
            configure_mfa(&emulator, &fixture.user_pool_id, configured).await;
        }

        let (status, payload) = dispatch(
            &emulator,
            "AssociateSoftwareToken",
            &json!({ "AccessToken": &fixture.access_token }),
            false,
        )
        .await;
        if !row.served {
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (REFUSED, "SoftwareTokenMFANotFoundException", TOTP_NOT_ENABLED),
                "case {case:?}: the association must report the factor the pool has not \
                 enabled, got {status} with {payload}"
            );
            // Nothing was minted, so the user holds no key for a verification
            // to check a code against: what it reports is that user's own
            // missing enrolment.
            let (status, payload) = dispatch(
                &emulator,
                "VerifySoftwareToken",
                &json!({ "AccessToken": &fixture.access_token, "UserCode": "123456" }),
                false,
            )
            .await;
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (REFUSED, "SoftwareTokenMFANotFoundException", NO_SOFTWARE_TOKEN),
                "case {case:?}: the verification must report the user's own missing enrolment, \
                 got {status} with {payload}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: the association must be served, got {status} with {payload}"
        );
        let secret_code = payload["SecretCode"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the association reports a key: {payload}"))
            .to_string();
        let (status, payload) = dispatch(
            &emulator,
            "VerifySoftwareToken",
            &json!({
                "AccessToken": &fixture.access_token,
                "UserCode": one_time_password(&secret_code, current_step(SystemTime::now())),
            }),
            false,
        )
        .await;
        assert_eq!(
            (status, payload["Status"].as_str()),
            (200, Some("SUCCESS")),
            "case {case:?}: the verification must register the authenticator, got {status} with \
             {payload}"
        );
    }
}

/// RULE: the pool's configuration is read LIVE by the ASSOCIATION, so the factor
/// turned off takes the enrolment away again and turning it on admits one — while
/// a verification of a key the user already associated stands whatever the pool's
/// mode has become since, and the registration it writes takes effect the moment
/// the factor is enabled again.
#[tokio::test]
async fn turning_totp_off_takes_the_association_away_and_a_verification_stands() {
    let emulator = emulator();
    let fixture = fixture(&emulator, "totp-rewrite-pool", json!({})).await;

    // Off at first: the pool was never given an MFA configuration.
    let (status, payload) = dispatch(
        &emulator,
        "AssociateSoftwareToken",
        &json!({ "AccessToken": &fixture.access_token }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload)),
        (REFUSED, "SoftwareTokenMFANotFoundException"),
        "a pool that enables no TOTP MFA refuses the association, got {status} with {payload}"
    );

    // Turned on: the enrolment is possible from then on.
    configure_mfa(&emulator, &fixture.user_pool_id, totp_on()).await;
    let associated = ok_self_service(
        &emulator,
        "AssociateSoftwareToken",
        &json!({ "AccessToken": &fixture.access_token }),
    )
    .await;
    let secret_code = associated["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("the association reports a key: {associated}"))
        .to_string();

    // Turned off again: no FURTHER association is admitted...
    configure_mfa(
        &emulator,
        &fixture.user_pool_id,
        json!({ "MfaConfiguration": "OFF" }),
    )
    .await;
    let (status, payload) = dispatch(
        &emulator,
        "AssociateSoftwareToken",
        &json!({ "AccessToken": &fixture.access_token }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (REFUSED, "SoftwareTokenMFANotFoundException", TOTP_NOT_ENABLED),
        "a pool that no longer enables TOTP MFA refuses a further association, got {status} with \
         {payload}"
    );
    // ... and the key the user DID associate is still verifiable: the
    // verification registers the authenticator holding it.
    let verified = ok_self_service(
        &emulator,
        "VerifySoftwareToken",
        &json!({
            "AccessToken": &fixture.access_token,
            "UserCode": one_time_password(&secret_code, current_step(SystemTime::now())),
        }),
    )
    .await;
    assert_eq!(
        verified["Status"].as_str(),
        Some("SUCCESS"),
        "a verification of an associated key stands while the pool's MFA is off, got {verified}"
    );

    // Turned on once more: the registration that verification wrote takes
    // effect — the factor is one the user may now activate, and the sign-in is
    // challenged over it.
    configure_mfa(&emulator, &fixture.user_pool_id, totp_on()).await;
    ok_self_service(
        &emulator,
        "SetUserMFAPreference",
        &json!({
            "AccessToken": &fixture.access_token,
            "SoftwareTokenMfaSettings": { "Enabled": true, "PreferredMfa": true },
        }),
    )
    .await;
    let reported = reported_settings(&emulator, &fixture).await;
    assert_eq!(
        reported,
        vec!["SOFTWARE_TOKEN_MFA".to_string()],
        "the registration written while MFA was off takes effect on re-enable, got {reported:?}"
    );
}

/// One row of the MFA-option table: the pool's MFA configuration, and whether an
/// SMS MFA option can be stored for one of its users.
#[derive(Clone, Debug)]
struct OptionPosture {
    /// What this row asserts.
    case: &'static str,
    /// The whole `SetUserPoolMfaConfig` request, beside the pool id. `None`
    /// leaves the pool as the create left it.
    configured: Option<Value>,
    /// Whether an option naming the one attribute it may name is stored.
    served: bool,
}

/// The rows span the MODE a pool can be in, which is what decides whether it
/// has an MFA setting for a user of it to change: both modes that ask for a
/// second factor, and the mode that asks for none — with and without the SMS
/// settings a code would travel through, since the mode is what decides.
fn option_postures() -> Vec<OptionPosture> {
    vec![
        OptionPosture {
            case: "a pool that was never given an MFA configuration, so its MFA is off",
            configured: None,
            served: false,
        },
        OptionPosture {
            case: "a pool whose MFA is off, SMS settings and all",
            configured: Some(json!({
                "MfaConfiguration": "OFF",
                "SmsMfaConfiguration": { "SmsConfiguration": { "SnsCallerArn": SNS_CALLER_ARN } },
            })),
            served: false,
        },
        OptionPosture {
            case: "a pool that asks for a second factor, holding no SMS settings",
            configured: Some(json!({ "MfaConfiguration": "OPTIONAL" })),
            served: true,
        },
        OptionPosture {
            case: "a pool that asks for a second factor and holds the SMS settings",
            configured: Some(json!({
                "MfaConfiguration": "OPTIONAL",
                "SmsMfaConfiguration": { "SmsConfiguration": { "SnsCallerArn": SNS_CALLER_ARN } },
            })),
            served: true,
        },
        OptionPosture {
            case: "a pool that requires a second factor",
            configured: Some(json!({
                "MfaConfiguration": "ON",
                "SmsMfaConfiguration": { "SmsConfiguration": { "SnsCallerArn": SNS_CALLER_ARN } },
            })),
            served: true,
        },
    ]
}

/// `MFAOptions` as the modelled list an SDK sends for one SMS option naming
/// `attribute`.
fn option_list(attribute: &str) -> Value {
    json!([{ "DeliveryMedium": "SMS", "AttributeName": attribute }])
}

/// Submit `options` on both halves of the settings surface and return the status
/// and answer of each: the self-service writer named by the access token, and
/// the administrative one named by the pool and the user.
async fn set_settings(
    emulator: &Emulator,
    fixture: &Fixture,
    options: Value,
) -> [(u16, Value); 2] {
    let own = dispatch(
        emulator,
        "SetUserSettings",
        &json!({ "AccessToken": &fixture.access_token, "MFAOptions": options.clone() }),
        false,
    )
    .await;
    let administrative = dispatch(
        emulator,
        "AdminSetUserSettings",
        &json!({
            "UserPoolId": &fixture.user_pool_id,
            "Username": USERNAME,
            "MFAOptions": options,
        }),
        true,
    )
    .await;
    [own, administrative]
}

/// The `UserMFASettingList` an administrative read reports for the fixture's
/// user.
async fn reported_settings(emulator: &Emulator, fixture: &Fixture) -> Vec<String> {
    let user = ok(
        emulator,
        "AdminGetUser",
        &json!({ "UserPoolId": &fixture.user_pool_id, "Username": USERNAME }),
    )
    .await;
    user["UserMFASettingList"]
        .as_array()
        .map(|settings| {
            settings
                .iter()
                .map(|setting| setting.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: an MFA option is stored for a user only while the POOL asks for a
/// second factor at all — a pool with its MFA off has no MFA setting for a user
/// of it to change — and an empty list, which changes nothing, is served
/// whatever mode the pool is in.
#[tokio::test]
async fn an_mfa_option_needs_the_pool_to_ask_for_a_second_factor() {
    for (index, row) in option_postures().into_iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let fixture = fixture(&emulator, &format!("option-gate-pool-{index}"), json!({})).await;
        if let Some(configured) = row.configured {
            configure_mfa(&emulator, &fixture.user_pool_id, configured).await;
        }

        for (half, (status, payload)) in ["SetUserSettings", "AdminSetUserSettings"]
            .iter()
            .zip(set_settings(&emulator, &fixture, option_list(MFA_OPTION_ATTRIBUTE)).await)
        {
            if row.served {
                assert_eq!(
                    status, 200,
                    "case {case:?} on {half}: the option must be stored, got {status} with \
                     {payload}"
                );
            } else {
                assert_eq!(
                    (status, error_code(&payload), error_message(&payload)),
                    (REFUSED, "InvalidParameterException", MFA_OFF),
                    "case {case:?} on {half}: expected the refusal for a pool whose MFA is off, \
                     got {status} with {payload}"
                );
            }
        }
        let reported = reported_settings(&emulator, &fixture).await;
        let expected: Vec<String> = if row.served {
            vec![SMS_MFA.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the stored factors to be {expected:?}, got {reported:?}"
        );

        // An EMPTY list changes nothing, so it is served whatever mode the pool
        // is in — and leaves the user with no activated factor.
        for (half, (status, payload)) in ["SetUserSettings", "AdminSetUserSettings"]
            .iter()
            .zip(set_settings(&emulator, &fixture, json!([])).await)
        {
            assert_eq!(
                status, 200,
                "case {case:?} on {half}: an empty list must be served, got {status} with {payload}"
            );
        }
        let reported = reported_settings(&emulator, &fixture).await;
        assert!(
            reported.is_empty(),
            "case {case:?}: an empty list leaves no activated factor, got {reported:?}"
        );
    }
}

/// One row of the attribute-name table: the `AttributeName` one submitted option
/// carries, and what the refusal must report.
#[derive(Clone, Debug)]
struct AttributeNameCase {
    /// What this row asserts.
    case: &'static str,
    /// The submitted name.
    submitted: String,
    /// The clause the refusal must carry, or `None` where the option is stored.
    clause: Option<String>,
}

/// The rows span the declared FORM of `AttributeNameType`
/// (`@length(min: 1, max: 32)`, from
/// `smithy_query(query="shape",shape="MFAOptionType,AttributeNameType")`) — each
/// published bound and one past the maximum — and, inside that form, the one
/// attribute an MFA option may name against names it may not.
fn attribute_name_cases() -> Vec<AttributeNameCase> {
    let over_long = "a".repeat(33);
    vec![
        AttributeNameCase {
            case: "a name one character past the declared maximum",
            clause: Some(format!(
                "1 validation error detected: Value '{over_long}' at \
                 'mFAOptions.1.member.attributeName' failed to satisfy constraint: Member must \
                 have length less than or equal to 32"
            )),
            submitted: over_long,
        },
        AttributeNameCase {
            case: "a well-formed name at the declared maximum that is no attribute an option \
                   may name",
            submitted: "b".repeat(32),
            clause: Some(UNSUPPORTED_ATTRIBUTE.to_string()),
        },
        AttributeNameCase {
            case: "a name at the declared minimum that is no attribute an option may name",
            submitted: "c".to_string(),
            clause: Some(UNSUPPORTED_ATTRIBUTE.to_string()),
        },
        AttributeNameCase {
            case: "another standard attribute, which is still not the one an option may name",
            submitted: "email".to_string(),
            clause: Some(UNSUPPORTED_ATTRIBUTE.to_string()),
        },
        AttributeNameCase {
            case: "the one attribute an MFA option may name",
            submitted: MFA_OPTION_ATTRIBUTE.to_string(),
            clause: None,
        },
    ]
}

/// The sentence an MFA option naming any other attribute is refused with.
const UNSUPPORTED_ATTRIBUTE: &str =
    "Only phone_number attribute is currently supported as a MFA option.";

/// RULE: a submitted `AttributeName` is judged against the FORM its member
/// declares first — reported as the constraint it missed, naming the member's
/// position and the bound — and against the one attribute an MFA option may name
/// second.
#[tokio::test]
async fn an_mfa_option_attribute_name_is_judged_by_its_bound_then_by_its_value() {
    let emulator = emulator();
    // A pool that OFFERS the factor, so every refusal below is the submitted
    // name's own and not the pool's posture.
    let fixture = fixture(&emulator, "attribute-name-pool", json!({})).await;
    configure_mfa(
        &emulator,
        &fixture.user_pool_id,
        json!({
            "MfaConfiguration": "OPTIONAL",
            "SmsMfaConfiguration": { "SmsConfiguration": { "SnsCallerArn": SNS_CALLER_ARN } },
        }),
    )
    .await;

    for row in attribute_name_cases() {
        let case = row.case;
        for (half, (status, payload)) in ["SetUserSettings", "AdminSetUserSettings"]
            .iter()
            .zip(set_settings(&emulator, &fixture, option_list(&row.submitted)).await)
        {
            match &row.clause {
                Some(clause) => {
                    assert_eq!(
                        (status, error_code(&payload)),
                        (REFUSED, "InvalidParameterException"),
                        "case {case:?} on {half}: expected a {REFUSED} \
                         InvalidParameterException, got {status} with {payload}"
                    );
                    let message = error_message(&payload);
                    assert_eq!(
                        message, clause,
                        "case {case:?} on {half}: expected the refusal to report {clause:?}, got \
                         {message:?}"
                    );
                }
                None => assert_eq!(
                    status, 200,
                    "case {case:?} on {half}: the option must be stored, got {status} with \
                     {payload}"
                ),
            }
        }
    }
}

/// RULE: `MfaConfiguration` decides whether a pool challenges a sign-in for a
/// second factor at all, so a pool that turns MFA off completes the next
/// sign-in with tokens whatever factors its users hold — and turning it back on
/// challenges over those same factors again.
#[tokio::test]
async fn a_pool_that_turns_mfa_off_challenges_no_sign_in() {
    let emulator = emulator();
    let fixture = fixture(&emulator, "mfa-posture-pool", json!({})).await;
    configure_mfa(&emulator, &fixture.user_pool_id, totp_on()).await;

    // The user enrols a software token and activates it as its MFA factor,
    // through the operations that own each step.
    let associated = ok_self_service(
        &emulator,
        "AssociateSoftwareToken",
        &json!({ "AccessToken": &fixture.access_token }),
    )
    .await;
    let secret_code = associated["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("the association reports a key: {associated}"))
        .to_string();
    ok_self_service(
        &emulator,
        "VerifySoftwareToken",
        &json!({
            "AccessToken": &fixture.access_token,
            "UserCode": one_time_password(&secret_code, current_step(SystemTime::now())),
        }),
    )
    .await;
    ok_self_service(
        &emulator,
        "SetUserMFAPreference",
        &json!({
            "AccessToken": &fixture.access_token,
            "SoftwareTokenMfaSettings": { "Enabled": true, "PreferredMfa": true },
        }),
    )
    .await;

    // While the pool asks for a factor, the sign-in is challenged over it — and
    // that challenge is left outstanding.
    let challenged = ok_self_service(
        &emulator,
        "InitiateAuth",
        &json!({
            "ClientId": &fixture.client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    assert_eq!(
        challenged["ChallengeName"].as_str(),
        Some("SOFTWARE_TOKEN_MFA"),
        "a pool that asks for a factor challenges over the one the user activated, got {challenged}"
    );

    // MFA turned OFF: the next sign-in is not challenged and completes.
    configure_mfa(
        &emulator,
        &fixture.user_pool_id,
        json!({ "MfaConfiguration": "OFF" }),
    )
    .await;
    let completed = ok_self_service(
        &emulator,
        "InitiateAuth",
        &json!({
            "ClientId": &fixture.client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    assert!(
        completed.get("ChallengeName").is_none_or(Value::is_null),
        "a pool with MFA off challenges no sign-in, got {completed}"
    );
    assert!(
        completed["AuthenticationResult"]["AccessToken"].is_string(),
        "an unchallenged sign-in completes with tokens, got {completed}"
    );
    // The factor the user holds is untouched: the pool asked over it, not took
    // it away.
    let reported = reported_settings(&emulator, &fixture).await;
    assert_eq!(
        reported,
        vec!["SOFTWARE_TOKEN_MFA".to_string()],
        "turning the pool's MFA off leaves the user's own factors, got {reported:?}"
    );

    // Turned back ON: the same factor is challenged over again, and the
    // authenticator's own one-time password answers it.
    configure_mfa(&emulator, &fixture.user_pool_id, totp_on()).await;
    let challenged = ok_self_service(
        &emulator,
        "InitiateAuth",
        &json!({
            "ClientId": &fixture.client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    assert_eq!(
        challenged["ChallengeName"].as_str(),
        Some("SOFTWARE_TOKEN_MFA"),
        "the re-enabled pool challenges over the factor again, got {challenged}"
    );
    let session = challenged["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("a challenged sign-in carries a session: {challenged}"))
        .to_string();
    let answered = ok_self_service(
        &emulator,
        "RespondToAuthChallenge",
        &json!({
            "ClientId": &fixture.client_id,
            "ChallengeName": "SOFTWARE_TOKEN_MFA",
            "Session": session,
            "ChallengeResponses": {
                "USERNAME": USERNAME,
                "SOFTWARE_TOKEN_MFA_CODE":
                    one_time_password(&secret_code, current_step(SystemTime::now()) + 1),
            },
        }),
    )
    .await;
    assert!(
        answered["AuthenticationResult"]["AccessToken"].is_string(),
        "the presented one-time password completes the sign-in, got {answered}"
    );
}
