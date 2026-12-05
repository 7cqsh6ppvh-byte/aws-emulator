// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a request earns when more than one thing about it could be refused, over
//! the wire (`POST /` with `X-Amz-Target: AWSCognitoIdentityProviderService.<Operation>`).
//!
//! The rule under test: a refusal reports the FIRST thing the request fails on in the
//! order Amazon Cognito resolves a request in — the resource it names before the
//! credential it presents, and the app client's configuration before the values checked
//! against it — and it names that resource:
//!
//! * a self-service call whose `AccessToken` names a user pool this service no longer
//!   holds is refused `ResourceNotFoundException` with `User pool <UserPoolId> does not
//!   exist.`, the pool id taken from the token's issuer — not as a credential that was not
//!   accepted, which would send the caller back to authenticate against a pool it would
//!   have to recreate first;
//! * an administrative device call resolves the `DeviceKey` against the pool before the
//!   `Username`, so a key the pool holds no device under is `ResourceNotFoundException`
//!   with `Device does not exist.` whoever the request names as its user, and a username
//!   the pool does not hold is `UserNotFoundException` with `User does not exist.`;
//! * a `SecretHash` presented to an app client configured with NO client secret is
//!   `InvalidParameterException` with `App client <ClientId> is not configured for secret
//!   but secret hash was received`, decided before the user and before any code;
//! * a delete of a user pool domain RESOLVES the name it was given rather than judging its
//!   grammar, so every name that resolves to no domain of the pool earns the one not-found
//!   sentence;
//! * a software-token verification takes an `AccessToken` and a `Session` TOGETHER — the
//!   model requires neither and states no exclusion between them — and the session is what
//!   names the caller, so the code is what such a request is judged on.
//!
//! Every pool, app client, user, device, token and session is real: they come from
//! `CreateUserPool`, `CreateUserPoolClient`, `CreateUserPoolDomain`, `AdminCreateUser`,
//! `AdminSetUserPassword`, `SetUserPoolMfaConfig`, `InitiateAuth`, `ConfirmDevice`,
//! `AssociateSoftwareToken` and `DeleteUserPool`, and every write is read back through an
//! implemented reader. The request plumbing, the TOTP reading and the `SecretHash` a
//! confidential app client accepts are this crate's shared test helpers
//! ([`super::software_token_setup`] and [`super::confidential_client_sign_in`]), so this
//! suite states no second definition of any of them. Each table row names the case it
//! asserts and every assertion reports the value it saw.

use std::time::SystemTime;

use serde_json::{json, Map, Value};

use super::confidential_client_sign_in::secret_hash;
use super::software_token_setup::{
    app_client, current_step, dispatch, emulator, error_code, error_message, ok, ok_self_service,
    one_time_password, pool, Emulator, GOOD_PASSWORD,
};

/// The status this endpoint answers every refusal of the caller with, whatever
/// `@httpError` the model annotates the error shape with.
const REFUSED: u16 = 400;

/// A device key no sign-in minted, in the form `DeviceKeyType`'s pattern demands
/// (`^[\w-]+_[0-9a-f-]+$`, from
/// `smithy_query(query="operation",operation="AdminForgetDevice")`).
const UNMINTED_DEVICE_KEY: &str = "us-east-1_00000000-0000-4000-8000-000000000000";

/// A `UserPoolId` this emulator holds no pool under, in the form the modelled pattern
/// admits (`^[\w-]+_[0-9a-zA-Z]+$`).
const UNMINTED_USER_POOL_ID: &str = "us-east-1_nosuchpool";

/// A username no pool below holds, in the form `UsernameType`'s pattern allows
/// (`^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$`).
const UNHELD_USERNAME: &str = "nobody";

/// The device credentials a confirm REGISTERS: "a Secure Remote Password (SRP) value that
/// your application generates when you register a user's device"
/// (`smithy_query(query="shape",shape="DeviceSecretVerifierConfigType")`).
fn device_credentials() -> Value {
    json!({
        "PasswordVerifier": "ZGV2aWNlLXBhc3N3b3JkLXZlcmlmaWVy",
        "Salt": "ZGV2aWNlLXNhbHQ",
    })
}

/// The `DeviceConfiguration` that activates device remembering for a pool, so its device
/// operations have a surface to serve: "when you provide a value for any property of
/// `DeviceConfiguration`, you activate the device remembering for the user pool" (this
/// service's model).
fn device_configuration() -> Value {
    json!({ "ChallengeRequiredOnNewDevice": true, "DeviceOnlyRememberedOnUserPrompt": false })
}

/// Create `username` in `user_pool_id` with a permanent password, so it is confirmed and
/// can sign in.
async fn confirmed_user(emulator: &Emulator, user_pool_id: &str, username: &str) {
    ok(
        emulator,
        "AdminCreateUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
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

/// Sign `username` in through `client_id` and return the whole sign-in response.
async fn sign_in(emulator: &Emulator, client_id: &str, username: &str) -> Value {
    ok_self_service(
        emulator,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await
}

/// The not-found sentence for the user pool `user_pool_id`, as Amazon Cognito words it:
/// the fixed text `User pool ` and ` does not exist.` around the pool's own id.
fn user_pool_not_found(user_pool_id: &str) -> String {
    format!("User pool {user_pool_id} does not exist.")
}

/// A self-service call of the table below: the operation, and the request it makes with
/// `access_token` and `device_key`.
struct SelfServiceCall {
    case: &'static str,
    operation: &'static str,
    body: fn(&str, &str) -> Value,
}

/// The self-service operations the rule is asserted over: a read, a sign-out, two writes
/// of the signed-in user and the two device calls. Each one identifies its user by the
/// `AccessToken` alone and each declares `ResourceNotFoundException`
/// (`smithy_query(query="operation",operation="GetUser,GlobalSignOut,SetUserSettings,UpdateUserAttributes,ListDevices,ConfirmDevice")`).
const SELF_SERVICE_CALLS: &[SelfServiceCall] = &[
    SelfServiceCall {
        case: "a read of the signed-in user",
        operation: "GetUser",
        body: |token, _| json!({ "AccessToken": token }),
    },
    SelfServiceCall {
        case: "a sign-out of every session of the user",
        operation: "GlobalSignOut",
        body: |token, _| json!({ "AccessToken": token }),
    },
    SelfServiceCall {
        case: "a write of the user's MFA settings",
        operation: "SetUserSettings",
        body: |token, _| json!({ "AccessToken": token, "MFAOptions": [] }),
    },
    SelfServiceCall {
        case: "a write of the user's attributes",
        operation: "UpdateUserAttributes",
        body: |token, _| json!({
            "AccessToken": token,
            "UserAttributes": [{ "Name": "nickname", "Value": "ada" }],
        }),
    },
    SelfServiceCall {
        case: "a listing of the user's devices",
        operation: "ListDevices",
        body: |token, _| json!({ "AccessToken": token }),
    },
    SelfServiceCall {
        case: "a confirmation of the device the sign-in minted",
        operation: "ConfirmDevice",
        body: |token, device_key| json!({
            "AccessToken": token,
            "DeviceKey": device_key,
            "DeviceName": "a-laptop",
            "DeviceSecretVerifierConfig": device_credentials(),
        }),
    },
];

/// RULE: a self-service call whose `AccessToken` names a user pool this service no longer
/// holds reports THAT POOL as the resource that does not exist, naming its id, rather than
/// refusing the credential.
///
/// The rows differ along the operation — a read, a sign-out, two writes and the two device
/// calls — and the whole table runs against TWO pools, so the id each refusal names is the
/// one its own token's issuer names rather than one value this test could have been written
/// around.
#[tokio::test]
async fn a_self_service_call_whose_token_names_a_deleted_pool_reports_that_pool() {
    for (index, pool_name) in ["deleted-pool-one", "deleted-pool-two"].iter().enumerate() {
        let emulator = emulator();
        let user_pool_id = pool(
            &emulator,
            pool_name,
            json!({ "DeviceConfiguration": device_configuration() }),
        )
        .await;
        let client_id = app_client(&emulator, &user_pool_id, "deleted-pool-client", json!({})).await;
        let username = format!("ada{index}");
        confirmed_user(&emulator, &user_pool_id, &username).await;

        // One token per row, so no row's own effect (a sign-out, say) can explain the
        // next row's refusal, and each one carries the device key its own sign-in minted.
        let mut fixtures: Vec<(String, String)> = Vec::new();
        for _ in SELF_SERVICE_CALLS {
            let authenticated = sign_in(&emulator, &client_id, &username).await;
            let result = &authenticated["AuthenticationResult"];
            fixtures.push((
                result["AccessToken"]
                    .as_str()
                    .unwrap_or_else(|| panic!("a sign-in issues an access token: {authenticated}"))
                    .to_string(),
                result["NewDeviceMetadata"]["DeviceKey"]
                    .as_str()
                    .unwrap_or_else(|| panic!("a sign-in mints a device key: {authenticated}"))
                    .to_string(),
            ));
        }

        // The tokens WORK while the pool stands: what the table pins is the answer the
        // pool's deletion changes, so the state before it is asserted too.
        let (status, payload) = dispatch(
            &emulator,
            "GetUser",
            &json!({ "AccessToken": fixtures[0].0 }),
            false,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {pool_name:?}: a live token must be served before the pool is deleted, got \
             {status} with {payload}"
        );

        ok(
            &emulator,
            "DeleteUserPool",
            &json!({ "UserPoolId": &user_pool_id }),
        )
        .await;

        let expected = user_pool_not_found(&user_pool_id);
        for (row, (access_token, device_key)) in SELF_SERVICE_CALLS.iter().zip(&fixtures) {
            let case = format!("{pool_name}: {}", row.case);
            let (status, payload) = dispatch(
                &emulator,
                row.operation,
                &(row.body)(access_token, device_key),
                false,
            )
            .await;
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (REFUSED, "ResourceNotFoundException", expected.as_str()),
                "case {case:?}: expected a {REFUSED} ResourceNotFoundException saying \
                 {expected:?}, got {status} with {payload}"
            );
        }
    }
}

/// One row of the administrative device table: which username and device key the request
/// carries, and the refusal it owes.
struct DeviceRow {
    case: &'static str,
    /// Whether the `Username` is one the pool holds.
    held_user: bool,
    /// Which device key the request names.
    device: Device,
    /// The error code and sentence the refusal carries, or `None` where the call is served.
    refusal: Option<(&'static str, &'static str)>,
}

/// Which device key one row presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    /// The key of the device the named user confirmed.
    OfTheNamedUser,
    /// The key of a device ANOTHER user of the same pool confirmed.
    OfAnotherUser,
    /// A key no sign-in of this pool minted.
    Unminted,
}

/// The rows differ along the two facts the refusal depends on — whether the `Username`
/// resolves and whether the `DeviceKey` resolves a device of the pool — so every
/// combination of the two is covered. The row that IS served comes last, because it
/// forgets the device the rows before it name.
const DEVICE_ROWS: &[DeviceRow] = &[
    DeviceRow {
        case: "a device key the pool holds, for a user the pool does not hold",
        held_user: false,
        device: Device::OfTheNamedUser,
        refusal: Some(("UserNotFoundException", "User does not exist.")),
    },
    DeviceRow {
        case: "a device key nothing minted, for a user the pool does not hold",
        held_user: false,
        device: Device::Unminted,
        refusal: Some(("ResourceNotFoundException", "Device does not exist.")),
    },
    DeviceRow {
        case: "a device key nothing minted, for a user the pool holds",
        held_user: true,
        device: Device::Unminted,
        refusal: Some(("ResourceNotFoundException", "Device does not exist.")),
    },
    DeviceRow {
        case: "another user's device key, for a user the pool holds",
        held_user: true,
        device: Device::OfAnotherUser,
        refusal: Some(("ResourceNotFoundException", "Device does not exist.")),
    },
    DeviceRow {
        case: "the user's own device",
        held_user: true,
        device: Device::OfTheNamedUser,
        refusal: None,
    },
];

/// RULE: `AdminForgetDevice` resolves the `DeviceKey` against the pool BEFORE the
/// `Username`, so a key the pool holds no device under reports the device that does not
/// exist whoever the request names as its user, and a username the pool does not hold is
/// reported as the user that does not exist.
#[tokio::test]
async fn an_administrative_forget_resolves_the_device_before_the_user() {
    let emulator = emulator();
    let user_pool_id = pool(
        &emulator,
        "device-order-pool",
        json!({ "DeviceConfiguration": device_configuration() }),
    )
    .await;
    let client_id = app_client(&emulator, &user_pool_id, "device-order-client", json!({})).await;

    // Two users of the pool, each with a CONFIRMED device of its own: the row that names
    // another user's key needs a key the pool holds that the named user does not.
    let mut devices: Vec<String> = Vec::new();
    for username in ["ada", "grace"] {
        confirmed_user(&emulator, &user_pool_id, username).await;
        let authenticated = sign_in(&emulator, &client_id, username).await;
        let result = &authenticated["AuthenticationResult"];
        let access_token = result["AccessToken"]
            .as_str()
            .unwrap_or_else(|| panic!("a sign-in issues an access token: {authenticated}"))
            .to_string();
        let device_key = result["NewDeviceMetadata"]["DeviceKey"]
            .as_str()
            .unwrap_or_else(|| panic!("a sign-in mints a device key: {authenticated}"))
            .to_string();
        ok_self_service(
            &emulator,
            "ConfirmDevice",
            &json!({
                "AccessToken": access_token,
                "DeviceKey": &device_key,
                "DeviceName": format!("{username}-laptop"),
                "DeviceSecretVerifierConfig": device_credentials(),
            }),
        )
        .await;
        devices.push(device_key);
    }
    let (ada_device, grace_device) = (devices[0].clone(), devices[1].clone());

    for row in DEVICE_ROWS {
        let case = row.case;
        // The served row forgets the device, so it runs against a user of its own: every
        // other row writes nothing, which the read-back below checks.
        let username = if row.held_user { "ada" } else { UNHELD_USERNAME };
        let device_key = match row.device {
            Device::OfTheNamedUser => ada_device.as_str(),
            Device::OfAnotherUser => grace_device.as_str(),
            Device::Unminted => UNMINTED_DEVICE_KEY,
        };
        let (status, payload) = dispatch(
            &emulator,
            "AdminForgetDevice",
            &json!({
                "UserPoolId": &user_pool_id,
                "Username": username,
                "DeviceKey": device_key,
            }),
            true,
        )
        .await;
        match row.refusal {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the forget must be served, got {status} with {payload}"
                );
                // Read back through the administrative reader: the device is gone.
                let (read_status, read_payload) = dispatch(
                    &emulator,
                    "AdminGetDevice",
                    &json!({
                        "UserPoolId": &user_pool_id,
                        "Username": username,
                        "DeviceKey": device_key,
                    }),
                    true,
                )
                .await;
                assert_eq!(
                    (read_status, error_message(&read_payload)),
                    (REFUSED, "Device does not exist."),
                    "case {case:?}: the forgotten device must not read back, got {read_status} \
                     with {read_payload}"
                );
            }
            Some((code, message)) => {
                assert_eq!(
                    (status, error_code(&payload), error_message(&payload)),
                    (REFUSED, code, message),
                    "case {case:?}: expected a {REFUSED} {code} saying {message:?}, got {status} \
                     with {payload}"
                );
                // A refused forget writes nothing: the OTHER user's device is still held.
                let read_back = ok(
                    &emulator,
                    "AdminGetDevice",
                    &json!({
                        "UserPoolId": &user_pool_id,
                        "Username": "grace",
                        "DeviceKey": &grace_device,
                    }),
                )
                .await;
                assert_eq!(
                    read_back["Device"]["DeviceKey"].as_str(),
                    Some(grace_device.as_str()),
                    "case {case:?}: a refused forget leaves every device as it was, got \
                     {read_back}"
                );
            }
        }
    }
}

/// RULE: a device LISTING reports the resource its lookup could not resolve — the user
/// when the pool resolved and the username did not, and the pool when the pool itself is
/// not held, naming that pool's id.
#[tokio::test]
async fn an_administrative_listing_reports_the_resource_it_could_not_resolve() {
    let emulator = emulator();
    let user_pool_id = pool(
        &emulator,
        "listing-order-pool",
        json!({ "DeviceConfiguration": device_configuration() }),
    )
    .await;
    confirmed_user(&emulator, &user_pool_id, "ada").await;

    // (case, the pool named, the username named, the error code, the sentence)
    let rows: &[(&str, &str, &str, &str, String)] = &[
        (
            "a user the pool does not hold",
            user_pool_id.as_str(),
            UNHELD_USERNAME,
            "UserNotFoundException",
            "User does not exist.".to_string(),
        ),
        (
            "a user of another name form the pool does not hold",
            user_pool_id.as_str(),
            "ada@example.test",
            "UserNotFoundException",
            "User does not exist.".to_string(),
        ),
        (
            "a pool this emulator does not hold",
            UNMINTED_USER_POOL_ID,
            "ada",
            "ResourceNotFoundException",
            user_pool_not_found(UNMINTED_USER_POOL_ID),
        ),
    ];

    for (case, pool_named, username, code, message) in rows {
        let (status, payload) = dispatch(
            &emulator,
            "AdminListDevices",
            &json!({ "UserPoolId": pool_named, "Username": username }),
            true,
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, *code, message.as_str()),
            "case {case:?}: expected a {REFUSED} {code} saying {message:?}, got {status} with \
             {payload}"
        );
    }

    // The user the pool DOES hold is listed, so the refusals above are about what the
    // lookup could not resolve and not about the listing itself.
    let listed = ok(
        &emulator,
        "AdminListDevices",
        &json!({ "UserPoolId": &user_pool_id, "Username": "ada" }),
    )
    .await;
    assert_eq!(
        listed["Devices"],
        json!([]),
        "a user of the pool is listed with the devices it holds, got {listed}"
    );
}

/// One row of the secret-hash table: an operation that carries a `SecretHash`, and the
/// request it makes to `client_id` for `username` with `hash`.
struct SecretHashCall {
    case: &'static str,
    operation: &'static str,
    body: fn(&str, &str, Option<&str>) -> Value,
}

/// A request body with `SecretHash` set only where the row presents one.
fn with_hash(mut body: Map<String, Value>, hash: Option<&str>) -> Value {
    if let Some(hash) = hash {
        body.insert("SecretHash".to_string(), json!(hash));
    }
    Value::Object(body)
}

/// The operations the rule is asserted over: every self-service operation of this service
/// that carries the hash in a `SecretHash` member, plus the sign-in that carries it as an
/// `AuthParameters` entry.
const SECRET_HASH_CALLS: &[SecretHashCall] = &[
    SecretHashCall {
        case: "a registration",
        operation: "SignUp",
        body: |client_id, username, hash| {
            let mut body = Map::new();
            body.insert("ClientId".to_string(), json!(client_id));
            body.insert("Username".to_string(), json!(username));
            body.insert("Password".to_string(), json!(GOOD_PASSWORD));
            with_hash(body, hash)
        },
    },
    SecretHashCall {
        case: "a password reset request",
        operation: "ForgotPassword",
        body: |client_id, username, hash| {
            let mut body = Map::new();
            body.insert("ClientId".to_string(), json!(client_id));
            body.insert("Username".to_string(), json!(username));
            with_hash(body, hash)
        },
    },
    SecretHashCall {
        case: "a reset confirmation",
        operation: "ConfirmForgotPassword",
        body: |client_id, username, hash| {
            let mut body = Map::new();
            body.insert("ClientId".to_string(), json!(client_id));
            body.insert("Username".to_string(), json!(username));
            body.insert("ConfirmationCode".to_string(), json!("000000"));
            body.insert("Password".to_string(), json!(GOOD_PASSWORD));
            with_hash(body, hash)
        },
    },
    SecretHashCall {
        case: "a code resend",
        operation: "ResendConfirmationCode",
        body: |client_id, username, hash| {
            let mut body = Map::new();
            body.insert("ClientId".to_string(), json!(client_id));
            body.insert("Username".to_string(), json!(username));
            with_hash(body, hash)
        },
    },
    SecretHashCall {
        case: "a sign-up confirmation",
        operation: "ConfirmSignUp",
        body: |client_id, username, hash| {
            let mut body = Map::new();
            body.insert("ClientId".to_string(), json!(client_id));
            body.insert("Username".to_string(), json!(username));
            body.insert("ConfirmationCode".to_string(), json!("000000"));
            with_hash(body, hash)
        },
    },
    SecretHashCall {
        case: "a sign-in",
        operation: "InitiateAuth",
        body: |client_id, username, hash| {
            let mut parameters = Map::new();
            parameters.insert("USERNAME".to_string(), json!(username));
            parameters.insert("PASSWORD".to_string(), json!(GOOD_PASSWORD));
            if let Some(hash) = hash {
                parameters.insert("SECRET_HASH".to_string(), json!(hash));
            }
            json!({
                "ClientId": client_id,
                "AuthFlow": "USER_PASSWORD_AUTH",
                "AuthParameters": Value::Object(parameters),
            })
        },
    },
];

/// RULE: a `SecretHash` presented to an app client configured with NO client secret is
/// refused as the invalid parameter it is — there is no secret key such a tag could have
/// been computed from — and the refusal names that app client; the same request carrying no
/// hash is not refused on the secret at all.
///
/// The rows differ along the operation the hash arrives on, which spans both the
/// `SecretHash` member and the `AuthParameters` entry, and along the tag presented: one
/// another app client's secret produces, and a well-formed value no secret produces.
#[tokio::test]
async fn a_secret_hash_is_refused_by_an_app_client_configured_with_no_secret() {
    let emulator = emulator();
    let user_pool_id = pool(
        &emulator,
        "secretless-client-pool",
        json!({ "AutoVerifiedAttributes": ["email"] }),
    )
    .await;
    let open_client = app_client(&emulator, &user_pool_id, "open", json!({})).await;
    let confidential = ok(
        &emulator,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": &user_pool_id,
            "ClientName": "confidential",
            "GenerateSecret": true,
            "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH"],
        }),
    )
    .await;
    let other_secret = confidential["UserPoolClient"]["ClientSecret"]
        .as_str()
        .unwrap_or_else(|| panic!("GenerateSecret=true mints a secret: {confidential}"))
        .to_string();
    confirmed_user(&emulator, &user_pool_id, "ada").await;

    let expected = format!(
        "App client {open_client} is not configured for secret but secret hash was received"
    );
    for row in SECRET_HASH_CALLS {
        for (hash_case, hash) in [
            (
                "the tag another app client's secret produces",
                secret_hash(&other_secret, "ada", &open_client),
            ),
            (
                "a well-formed tag no secret produces",
                aws_smithy_types::base64::encode([0_u8; 32]),
            ),
        ] {
            let case = format!("{}: {hash_case}", row.case);
            let (status, payload) = dispatch(
                &emulator,
                row.operation,
                &(row.body)(&open_client, "ada", Some(&hash)),
                false,
            )
            .await;
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (REFUSED, "InvalidParameterException", expected.as_str()),
                "case {case:?}: expected a {REFUSED} InvalidParameterException saying \
                 {expected:?}, got {status} with {payload}"
            );
        }

        // The same request WITHOUT the hash is not refused on the secret: whatever else
        // that request earns, it is not this sentence.
        let case = format!("{}: no SecretHash at all", row.case);
        let (status, payload) = dispatch(
            &emulator,
            row.operation,
            &(row.body)(&open_client, "ada", None),
            false,
        )
        .await;
        assert_ne!(
            error_message(&payload),
            expected.as_str(),
            "case {case:?}: a request carrying no hash must not be refused on the app client's \
             secret, got {status} with {payload}"
        );
    }
}

/// RULE: a delete of a user pool domain RESOLVES the name it was given rather than judging
/// its grammar, so every name the pool holds no domain under — of either documented form,
/// and of neither — earns the one not-found sentence, while a name ANOTHER pool holds is
/// reported as the pairing it is.
#[tokio::test]
async fn a_delete_of_a_user_pool_domain_resolves_the_name_it_is_given() {
    let emulator = emulator();
    let user_pool_id = pool(&emulator, "domain-delete-pool", json!({})).await;
    let neighbour_pool_id = pool(&emulator, "domain-neighbour-pool", json!({})).await;
    ok(
        &emulator,
        "CreateUserPoolDomain",
        &json!({ "UserPoolId": &user_pool_id, "Domain": "held-prefix" }),
    )
    .await;
    ok(
        &emulator,
        "CreateUserPoolDomain",
        &json!({ "UserPoolId": &neighbour_pool_id, "Domain": "neighbour-prefix" }),
    )
    .await;

    // The rows differ along the FORM of the name and along what it resolves to: a name of
    // neither form, a well-formed prefix and a fully-qualified name the pool holds no
    // domain under, and a name another pool holds.
    let rows: &[(&str, &str, &str)] = &[
        ("an underscore, which no form admits", "auth_prefix", "No such domain or user pool exists."),
        ("upper-case letters", "AuthPrefix", "No such domain or user pool exists."),
        ("an empty label", "auth..example.com", "No such domain or user pool exists."),
        (
            "a well-formed prefix the pool holds no domain under",
            "unheld-prefix",
            "No such domain or user pool exists.",
        ),
        (
            "a well-formed fully-qualified name the pool holds no domain under",
            "unheld.example.com",
            "No such domain or user pool exists.",
        ),
        (
            "a prefix ANOTHER pool holds",
            "neighbour-prefix",
            "The domain is not configured for this user pool.",
        ),
    ];

    for (case, domain, message) in rows {
        let (status, payload) = dispatch(
            &emulator,
            "DeleteUserPoolDomain",
            &json!({ "UserPoolId": &user_pool_id, "Domain": domain }),
            true,
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, "InvalidParameterException", *message),
            "case {case:?}: expected a {REFUSED} InvalidParameterException saying {message:?}, \
             got {status} with {payload}"
        );
    }

    // The name the pool DOES hold is deleted, and the read of it answers an empty
    // description afterwards: the refusals above resolved a name and found nothing.
    ok(
        &emulator,
        "DeleteUserPoolDomain",
        &json!({ "UserPoolId": &user_pool_id, "Domain": "held-prefix" }),
    )
    .await;
    let described = ok(
        &emulator,
        "DescribeUserPoolDomain",
        &json!({ "Domain": "held-prefix" }),
    )
    .await;
    assert_eq!(
        described["DomainDescription"],
        json!({}),
        "the deleted domain must resolve to nothing, got {described}"
    );
    // The neighbour's domain is untouched by every refusal above.
    let neighbour = ok(
        &emulator,
        "DescribeUserPoolDomain",
        &json!({ "Domain": "neighbour-prefix" }),
    )
    .await;
    assert_eq!(
        neighbour["DomainDescription"]["UserPoolId"].as_str(),
        Some(neighbour_pool_id.as_str()),
        "the other pool's domain must still be configured, got {neighbour}"
    );
}

/// RULE: `VerifySoftwareToken` models `AccessToken` and `Session` as optional members with
/// no exclusion between them, so a request carrying BOTH is served and the session — the
/// state of the exchange the verification belongs to — is what names the caller: such a
/// request is judged on its `UserCode`, and on a session value this service never handed
/// out it is judged as the code/session pair that resolves nothing.
#[tokio::test]
async fn a_software_token_verification_takes_an_access_token_and_a_session_together() {
    let emulator = emulator();
    let user_pool_id = pool(&emulator, "both-credentials-pool", json!({})).await;
    ok(
        &emulator,
        "SetUserPoolMfaConfig",
        &json!({
            "UserPoolId": &user_pool_id,
            "MfaConfiguration": "OPTIONAL",
            "SoftwareTokenMfaConfiguration": { "Enabled": true },
        }),
    )
    .await;
    let client_id = app_client(&emulator, &user_pool_id, "both-client", json!({})).await;
    confirmed_user(&emulator, &user_pool_id, "ada").await;
    let authenticated = sign_in(&emulator, &client_id, "ada").await;
    let access_token = authenticated["AuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a sign-in issues an access token: {authenticated}"))
        .to_string();

    // The POOL now requires a second factor, so a fresh sign-in of the same user is
    // challenged to set one up and carries the session that exchange is maintained by.
    ok(
        &emulator,
        "SetUserPoolMfaConfig",
        &json!({
            "UserPoolId": &user_pool_id,
            "MfaConfiguration": "ON",
            "SoftwareTokenMfaConfiguration": { "Enabled": true },
        }),
    )
    .await;
    let challenged = sign_in(&emulator, &client_id, "ada").await;
    assert_eq!(
        challenged["ChallengeName"].as_str(),
        Some("MFA_SETUP"),
        "a pool that requires a factor challenges the sign-in to set one up, got {challenged}"
    );
    let challenge_session = challenged["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("the challenge carries a session: {challenged}"))
        .to_string();
    let associated = ok_self_service(
        &emulator,
        "AssociateSoftwareToken",
        &json!({ "Session": challenge_session }),
    )
    .await;
    let secret_code = associated["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("an association reports the key it minted: {associated}"))
        .to_string();
    let association_session = associated["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("a session-authorized association answers a session: {associated}"))
        .to_string();

    // A request carrying BOTH credentials and a session this service never handed out is
    // judged on the pair that resolves nothing, not on the combination of members.
    let (status, payload) = dispatch(
        &emulator,
        "VerifySoftwareToken",
        &json!({
            "AccessToken": &access_token,
            "Session": "a-session-this-emulator-never-issued",
            "UserCode": "000000",
        }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (REFUSED, "CodeMismatchException", "Invalid code/session provided"),
        "case \"both credentials with a session this service never issued\": got {status} with \
         {payload}"
    );

    // A request carrying both credentials and a LIVE session of this exchange is judged on
    // its code: a code the key emits in no step of the window is the code mismatch.
    let (status, payload) = dispatch(
        &emulator,
        "VerifySoftwareToken",
        &json!({
            "AccessToken": &access_token,
            "Session": &association_session,
            "UserCode": "000000",
        }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (REFUSED, "EnableSoftwareTokenMFAException", "Code mismatch"),
        "case \"both credentials with a live session and a code of no step\": got {status} with \
         {payload}"
    );

    // And the SAME request with a code the associated key emits registers the
    // authenticator, which the activation of TOTP MFA then rests on.
    let code = one_time_password(&secret_code, current_step(SystemTime::now()));
    let verified = ok_self_service(
        &emulator,
        "VerifySoftwareToken",
        &json!({
            "AccessToken": &access_token,
            "Session": &association_session,
            "UserCode": code,
        }),
    )
    .await;
    assert_eq!(
        verified["Status"].as_str(),
        Some("SUCCESS"),
        "case \"both credentials with a code the key emits\": expected SUCCESS, got {verified}"
    );

    // Read the registration back: a factor the user has registered is one it can activate,
    // and the administrative read reports it among the user's MFA settings.
    ok_self_service(
        &emulator,
        "SetUserMFAPreference",
        &json!({
            "AccessToken": &access_token,
            "SoftwareTokenMfaSettings": { "Enabled": true, "PreferredMfa": true },
        }),
    )
    .await;
    let read_back = ok(
        &emulator,
        "AdminGetUser",
        &json!({ "UserPoolId": &user_pool_id, "Username": "ada" }),
    )
    .await;
    assert_eq!(
        read_back["UserMFASettingList"],
        json!(["SOFTWARE_TOKEN_MFA"]),
        "the registered authenticator must read back as an activated factor, got {read_back}"
    );
}
