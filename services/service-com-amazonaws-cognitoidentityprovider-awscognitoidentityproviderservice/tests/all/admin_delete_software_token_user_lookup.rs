// SPDX-License-Identifier: CC0-1.0

//! WHICH user an administrative delete of a software token acts on, and what it
//! owes a request that names no user or a user holding no authenticator, driven
//! exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.AdminDeleteSoftwareToken`).
//!
//! The rule under test: **`AdminDeleteSoftwareToken` resolves the `Username` the
//! request names against the pool's own user namespace first — "the value of this
//! parameter is typically your user's username, but it can be any of their alias
//! attributes" (`AdminDeleteSoftwareToken.Username` in this service's model) — and
//! a value no user of the pool answers to is refused with
//! `UserNotFoundException`; only then does it look at the RESOLVED user's
//! authenticator, refusing a user that holds none with
//! `ResourceNotFoundException`, so the factor is removed on exactly one path and
//! nothing of the user changes on the other two.** The two refusals are ordered:
//! an unresolvable name is answered for the user that is missing even while
//! another user of the same pool does hold a factor, and a resolvable name is
//! answered for the factor that is missing even though the user is right there.
//!
//! The rows span what the rule generalises over: the FORM of the name a resolving
//! request uses (the username as submitted, the username in another
//! capitalization, an `email` alias value, that value in another capitalization,
//! a `preferred_username` alias value), and WHY a refused request resolves to no
//! user (a username nothing created, an alias value no user holds, and an `email`
//! that is stored but not verified, so it is no active alias of its holder). Each
//! row asserts what a LATER caller sees — `AdminGetUserAuthFactors` and
//! `AdminGetUser` — rather than the answer of the call that wrote it, and the
//! refusal rows assert both users are byte-for-byte as they were.
//!
//! The pools, app clients, users, access tokens and keys are all real: they come
//! from `CreateUserPool`, `SetUserPoolMfaConfig`, `CreateUserPoolClient`,
//! `AdminCreateUser`, `AdminSetUserPassword`, `AdminInitiateAuth`,
//! `AssociateSoftwareToken` and `VerifySoftwareToken`. The one-time password each
//! enrolment presents is computed from RFC 6238's definition over the key the
//! association answered with (`crate::software_token_setup::one_time_password`).

use std::time::SystemTime;

use serde_json::{json, Value};

use crate::error_wire::REFUSED;
use crate::software_token_setup::{
    app_client, current_step, dispatch, emulator, error_code, error_message, ok, ok_self_service,
    one_time_password, pool, Emulator, GOOD_PASSWORD,
};

/// The `AuthFactorType` value a registered and activated software token offers
/// (`smithy_query(query="shape", shape="AuthFactorType")`).
const SOFTWARE_TOKEN: &str = "SOFTWARE_TOKEN";

/// The `UserMFASettingList` value TOTP MFA is reported under: "the possible values
/// in this list are `SMS_MFA`, `EMAIL_OTP`, and `SOFTWARE_TOKEN_MFA`" (this
/// service's model).
const SOFTWARE_TOKEN_MFA: &str = "SOFTWARE_TOKEN_MFA";

/// The wire error code of a request naming a user the pool holds none of.
const USER_NOT_FOUND: &str = "UserNotFoundException";

/// The sentence a request naming no user of the pool is refused with, which names
/// no value of the request.
const USER_NOT_FOUND_MESSAGE: &str = "User does not exist.";

/// The wire error code of a request naming a resource this emulator does not hold.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentence a delete of a software token the resolved user does not hold is
/// refused with, which states the factor that is not configured and names neither
/// the user nor its pool.
const NOT_CONFIGURED_MESSAGE: &str = "Software token MFA has not been configured for this user.";

/// The attributes the pools of this suite alias, so a value of either names its
/// holder beside the username itself (`CreateUserPool.AliasAttributes`: "attributes
/// supported as an alias for this user pool", whose values are `phone_number`,
/// `email` and `preferred_username`).
const ALIAS_ATTRIBUTES: [&str; 2] = ["email", "preferred_username"];

/// The username the enrolled user is submitted under, in mixed case so a row can
/// name it in another capitalization.
const ENROLLED_USERNAME: &str = "Ada-Lovelace";

/// The enrolled user's `email`, verified, so it is an ACTIVE alias value of the
/// pool and names its holder.
const ENROLLED_EMAIL: &str = "Ada.Lovelace@Example.com";

/// The enrolled user's `preferred_username`, an alias attribute that carries no
/// verified flag of its own.
const ENROLLED_PREFERRED_USERNAME: &str = "Countess-Of-Lovelace";

/// The username of the user that never sets an authenticator up.
const PLAIN_USERNAME: &str = "grace-hopper";

/// That user's `email`, left UNVERIFIED, so the value is stored and is no active
/// alias of anybody.
const PLAIN_EMAIL: &str = "grace.hopper@example.com";

/// That user's `preferred_username`, which IS an active alias value, so a request
/// naming it reaches a user that holds no software token.
const PLAIN_PREFERRED_USERNAME: &str = "amazing-grace";

/// A pool with one app client, aliasing [`ALIAS_ATTRIBUTES`] and offering TOTP MFA.
struct Pool {
    user_pool_id: String,
    client_id: String,
}

/// Create a pool whose MFA is optional with TOTP offered, that aliases
/// [`ALIAS_ATTRIBUTES`] and compares usernames without case, with one app client
/// that allows the administrative password flow.
async fn mfa_pool(emulator: &Emulator, name: &str) -> Pool {
    let user_pool_id = pool(
        emulator,
        name,
        json!({
            "AliasAttributes": ALIAS_ATTRIBUTES,
            // `UsernameConfiguration.CaseSensitive` false "also enables both
            // `preferred_username` and `email` alias to be case insensitive, in
            // addition to the `username` attribute" (this service's model).
            "UsernameConfiguration": { "CaseSensitive": false },
        }),
    )
    .await;
    ok(
        emulator,
        "SetUserPoolMfaConfig",
        &json!({
            "UserPoolId": user_pool_id,
            "MfaConfiguration": "OPTIONAL",
            "SoftwareTokenMfaConfiguration": { "Enabled": true },
        }),
    )
    .await;
    let client_id = app_client(emulator, &user_pool_id, "totp-client", json!({})).await;
    Pool {
        user_pool_id,
        client_id,
    }
}

/// Create `username` in `user_pool_id` carrying `attributes`, with a permanent
/// password so it can sign in.
async fn create_user(
    emulator: &Emulator,
    user_pool_id: &str,
    username: &str,
    attributes: &[(&str, &str)],
) {
    let user_attributes: Vec<Value> = attributes
        .iter()
        .map(|(name, value)| json!({ "Name": name, "Value": value }))
        .collect();
    ok(
        emulator,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "UserAttributes": user_attributes,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
    ok(
        emulator,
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

/// Sign `username` in administratively (`AdminInitiateAuth`,
/// `ADMIN_USER_PASSWORD_AUTH`) and return the access token the sign-in issued,
/// which is what authorizes the user's own software-token setup.
async fn admin_sign_in(emulator: &Emulator, pool: &Pool, username: &str) -> String {
    let payload = ok(
        emulator,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": pool.user_pool_id,
            "ClientId": pool.client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    payload["AuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a completed sign-in issues an access token: {payload}"))
        .to_string()
}

/// Set a whole TOTP factor up for the user `access_token` names: a key, the
/// registration a code that key emits completes, and the activation that makes it
/// the user's preferred MFA factor.
async fn enrol(emulator: &Emulator, case: &str, pool: &Pool, access_token: &str, username: &str) {
    let payload = ok_self_service(
        emulator,
        "AssociateSoftwareToken",
        &json!({ "AccessToken": access_token }),
    )
    .await;
    let secret_code = payload["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a SecretCode, got {payload}"));
    let code = one_time_password(secret_code, current_step(SystemTime::now()));
    let verified = ok_self_service(
        emulator,
        "VerifySoftwareToken",
        &json!({ "AccessToken": access_token, "UserCode": code }),
    )
    .await;
    assert_eq!(
        verified["Status"].as_str(),
        Some("SUCCESS"),
        "case {case:?}: a code the stored key emits must register the authenticator, got {verified}"
    );
    ok(
        emulator,
        "AdminSetUserMFAPreference",
        &json!({
            "UserPoolId": pool.user_pool_id,
            "Username": username,
            "SoftwareTokenMfaSettings": { "Enabled": true, "PreferredMfa": true },
        }),
    )
    .await;
}

/// The factors `AdminGetUserAuthFactors` reports the user `username` is configured
/// for.
async fn configured_factors(
    emulator: &Emulator,
    user_pool_id: &str,
    username: &str,
) -> Vec<String> {
    let payload = ok(
        emulator,
        "AdminGetUserAuthFactors",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    strings(&payload["ConfiguredUserAuthFactors"])
}

/// What `AdminGetUser` reports about `username`, which a refused call must leave
/// exactly as it was.
async fn read_user(emulator: &Emulator, user_pool_id: &str, username: &str) -> Value {
    ok(
        emulator,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await
}

/// The strings of a JSON list member, and none for a member the answer leaves out.
fn strings(member: &Value) -> Vec<String> {
    member
        .as_array()
        .map(|list| {
            list.iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Delete the software token of the user `named` names, and return the status and
/// body of the answer.
async fn delete_software_token(
    emulator: &Emulator,
    user_pool_id: &str,
    named: &str,
) -> (u16, Value) {
    dispatch(
        emulator,
        "AdminDeleteSoftwareToken",
        &json!({ "UserPoolId": user_pool_id, "Username": named }),
        true,
    )
    .await
}

/// The attributes the enrolled user is created with: a VERIFIED email, so the
/// value is an active alias of the pool, and a `preferred_username`.
const ENROLLED_ATTRIBUTES: &[(&str, &str)] = &[
    ("email", ENROLLED_EMAIL),
    ("email_verified", "true"),
    ("preferred_username", ENROLLED_PREFERRED_USERNAME),
];

/// The attributes of the user that never enrols: an UNVERIFIED email, which names
/// nobody, and a `preferred_username`, which names its holder.
const PLAIN_ATTRIBUTES: &[(&str, &str)] = &[
    ("email", PLAIN_EMAIL),
    ("email_verified", "false"),
    ("preferred_username", PLAIN_PREFERRED_USERNAME),
];

/// One row of the resolving table: the form of the name the delete uses.
struct NameRow {
    case: &'static str,
    named: &'static str,
}

/// The rows differ along the FORM of the name the request carries — every one of
/// which is a name this pool holds its one enrolled user under.
const NAME_ROWS: &[NameRow] = &[
    NameRow {
        case: "the username as it was submitted",
        named: ENROLLED_USERNAME,
    },
    NameRow {
        case: "the username in another capitalization",
        named: "ADA-LOVELACE",
    },
    NameRow {
        case: "the verified email alias value",
        named: ENROLLED_EMAIL,
    },
    NameRow {
        case: "the email alias value in another capitalization",
        named: "ada.lovelace@example.com",
    },
    NameRow {
        case: "the preferred_username alias value",
        named: ENROLLED_PREFERRED_USERNAME,
    },
    NameRow {
        case: "the preferred_username alias value in another capitalization",
        named: "countess-of-lovelace",
    },
];

/// RULE: whichever name of the pool's own namespace the request carries, the
/// delete acts on the user that name resolves to — the factor is gone for a later
/// reader, and a second delete under the SAME name is refused for the factor
/// rather than for the user, which is what shows the name still resolves.
#[tokio::test]
async fn the_delete_acts_on_the_user_the_name_it_carries_resolves_to() {
    for (index, row) in NAME_ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let pool = mfa_pool(&emulator, &format!("delete-token-by-name-pool-{index}")).await;
        create_user(
            &emulator,
            &pool.user_pool_id,
            ENROLLED_USERNAME,
            ENROLLED_ATTRIBUTES,
        )
        .await;
        let access_token = admin_sign_in(&emulator, &pool, ENROLLED_USERNAME).await;
        enrol(&emulator, case, &pool, &access_token, ENROLLED_USERNAME).await;

        let before = configured_factors(&emulator, &pool.user_pool_id, ENROLLED_USERNAME).await;
        assert!(
            before.iter().any(|factor| factor == SOFTWARE_TOKEN),
            "case {case:?}: expected the enrolled user to be configured for {SOFTWARE_TOKEN} \
             before the delete, got {before:?}"
        );

        let (status, payload) =
            delete_software_token(&emulator, &pool.user_pool_id, row.named).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a delete naming {:?} must be served, got {status} with {payload}",
            row.named
        );
        assert!(
            payload.as_object().is_none_or(|members| members.is_empty()),
            "case {case:?}: expected an answer carrying no member, got {payload}"
        );

        // What a LATER caller sees, asked under the username rather than the name
        // the delete used, so the row asserts the one user changed.
        let after = configured_factors(&emulator, &pool.user_pool_id, ENROLLED_USERNAME).await;
        assert!(
            !after.iter().any(|factor| factor == SOFTWARE_TOKEN),
            "case {case:?}: expected no {SOFTWARE_TOKEN} factor after the delete, got {after:?}"
        );
        let user = read_user(&emulator, &pool.user_pool_id, ENROLLED_USERNAME).await;
        let settings = strings(&user["UserMFASettingList"]);
        assert!(
            !settings.iter().any(|setting| setting == SOFTWARE_TOKEN_MFA),
            "case {case:?}: expected {SOFTWARE_TOKEN_MFA} to be deactivated by the delete, got \
             {settings:?}"
        );
        assert_eq!(
            user.get("PreferredMfaSetting").and_then(Value::as_str),
            None,
            "case {case:?}: expected no preferred MFA setting after the delete, got {user}"
        );

        // The SAME name, once more: it still resolves the user, so the second call
        // is refused for the factor that is gone rather than for a missing user.
        let (status, payload) =
            delete_software_token(&emulator, &pool.user_pool_id, row.named).await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, RESOURCE_NOT_FOUND, NOT_CONFIGURED_MESSAGE),
            "case {case:?}: expected a second delete under the same name to be refused with \
             {RESOURCE_NOT_FOUND} saying {NOT_CONFIGURED_MESSAGE:?}, got {status} with {payload}"
        );
    }
}

/// One row of the refusal table: the name the delete carries and the error it owes.
struct RefusalRow {
    case: &'static str,
    named: &'static str,
    code: &'static str,
    message: &'static str,
}

/// The rows differ along WHY the request is refused: a name no user of the pool
/// answers to (and along why it answers to none), and a name that resolves a user
/// holding no authenticator (and along the form of that name).
const REFUSAL_ROWS: &[RefusalRow] = &[
    RefusalRow {
        case: "a username no call created",
        named: "mary-jackson",
        code: USER_NOT_FOUND,
        message: USER_NOT_FOUND_MESSAGE,
    },
    RefusalRow {
        case: "an email no user of the pool holds",
        named: "katherine.johnson@example.com",
        code: USER_NOT_FOUND,
        message: USER_NOT_FOUND_MESSAGE,
    },
    RefusalRow {
        case: "a stored email that was never verified, so it is no active alias",
        named: PLAIN_EMAIL,
        code: USER_NOT_FOUND,
        message: USER_NOT_FOUND_MESSAGE,
    },
    RefusalRow {
        case: "the username of a user that never set an authenticator up",
        named: PLAIN_USERNAME,
        code: RESOURCE_NOT_FOUND,
        message: NOT_CONFIGURED_MESSAGE,
    },
    RefusalRow {
        case: "the preferred_username alias of a user that never set an authenticator up",
        named: PLAIN_PREFERRED_USERNAME,
        code: RESOURCE_NOT_FOUND,
        message: NOT_CONFIGURED_MESSAGE,
    },
];

/// RULE: the name is resolved BEFORE the factor is looked at, and neither refusal
/// touches anything — the pool here holds an enrolled user all along, so a refusal
/// can be neither the enrolled user's factor being taken nor a fallback onto it.
#[tokio::test]
async fn the_delete_refuses_an_unresolvable_name_for_the_user_and_a_resolved_user_for_the_factor() {
    let emulator = emulator();
    let pool = mfa_pool(&emulator, "refused-delete-token-lookup-pool").await;
    create_user(
        &emulator,
        &pool.user_pool_id,
        ENROLLED_USERNAME,
        ENROLLED_ATTRIBUTES,
    )
    .await;
    create_user(
        &emulator,
        &pool.user_pool_id,
        PLAIN_USERNAME,
        PLAIN_ATTRIBUTES,
    )
    .await;
    let access_token = admin_sign_in(&emulator, &pool, ENROLLED_USERNAME).await;
    enrol(
        &emulator,
        "the enrolled user of the pool",
        &pool,
        &access_token,
        ENROLLED_USERNAME,
    )
    .await;

    let enrolled_before = read_user(&emulator, &pool.user_pool_id, ENROLLED_USERNAME).await;
    let plain_before = read_user(&emulator, &pool.user_pool_id, PLAIN_USERNAME).await;

    for row in REFUSAL_ROWS {
        let case = row.case;
        let (status, payload) =
            delete_software_token(&emulator, &pool.user_pool_id, row.named).await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, row.code, row.message),
            "case {case:?}: expected {} saying {:?}, got {status} with {payload}",
            row.code,
            row.message
        );

        let factors = configured_factors(&emulator, &pool.user_pool_id, ENROLLED_USERNAME).await;
        assert!(
            factors.iter().any(|factor| factor == SOFTWARE_TOKEN),
            "case {case:?}: expected the enrolled user to keep its {SOFTWARE_TOKEN} factor \
             through the refusal, got {factors:?}"
        );
        let enrolled_after = read_user(&emulator, &pool.user_pool_id, ENROLLED_USERNAME).await;
        assert_eq!(
            enrolled_after, enrolled_before,
            "case {case:?}: expected the refused call to leave the enrolled user untouched, got \
             {enrolled_after} instead of {enrolled_before}"
        );
        let plain_after = read_user(&emulator, &pool.user_pool_id, PLAIN_USERNAME).await;
        assert_eq!(
            plain_after, plain_before,
            "case {case:?}: expected the refused call to leave the other user untouched, got \
             {plain_after} instead of {plain_before}"
        );
    }

    // The control: in the very pool every row above was refused in, the user that
    // DOES hold a factor is served, and loses exactly that factor.
    let (status, payload) =
        delete_software_token(&emulator, &pool.user_pool_id, ENROLLED_EMAIL).await;
    assert_eq!(
        status, 200,
        "the enrolled user's own delete must be served, got {status} with {payload}"
    );
    let factors = configured_factors(&emulator, &pool.user_pool_id, ENROLLED_USERNAME).await;
    assert!(
        !factors.iter().any(|factor| factor == SOFTWARE_TOKEN),
        "expected the served delete to take the {SOFTWARE_TOKEN} factor away, got {factors:?}"
    );
    let plain_after = read_user(&emulator, &pool.user_pool_id, PLAIN_USERNAME).await;
    assert_eq!(
        plain_after, plain_before,
        "expected the served delete to leave the other user untouched, got {plain_after} instead \
         of {plain_before}"
    );
}
