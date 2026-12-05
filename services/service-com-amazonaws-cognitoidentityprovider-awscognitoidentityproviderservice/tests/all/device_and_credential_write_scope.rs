// SPDX-License-Identifier: CC0-1.0

//! WHAT a device-keyed administrative write addresses, and WHICH Region of a
//! multi-Region user pool serves a write to a user's password or devices.
//!
//! Two rules are under test.
//!
//! * DEVICE-SCOPED RESOLUTION. `AdminUpdateDeviceStatus` takes a `UserPoolId`, a
//!   `Username` and a `DeviceKey`, all required
//!   (`smithy_query(query="operation",operation="AdminUpdateDeviceStatus")`), and
//!   what it addresses is the device that key names AMONG the named user's
//!   devices. So a (`Username`, `DeviceKey`) pair the pool holds no such device
//!   for is refused as an absent device — `ResourceNotFoundException` with the
//!   fixed sentence of that class — whether the name is one the pool never held
//!   or one of its other users, and the write never reports whether a username
//!   exists. The user-scoped read `AdminListDevices` is unaffected: a name the
//!   pool does not hold is still refused `UserNotFoundException`, which is how a
//!   caller learns the name is unknown.
//! * WHERE A CREDENTIAL OR DEVICE WRITE IS SERVED. A user pool reaches another
//!   Region only as a replica of itself, and "the primary replica supports all
//!   end user and administrator operations", while "the secondary replica
//!   supports a limited set of end user and administrator operations. Generally,
//!   only administrator operations that set configurations specific to the
//!   replica, and only end-user operations that do not create or change
//!   attributes of a user are supported"
//!   (`smithy_query(query="doc",shape="UserPoolReplicaType",member="Role")`). A
//!   user's password and devices are the pool's own data rather than one
//!   replica's configuration, so every operation that writes one of them is
//!   served in the pool's own Region alone; in a Region holding a secondary
//!   replica it is refused `OperationNotEnabledException`, which "is thrown when
//!   an operation is not available in the current region ... when attempting to
//!   perform operations that are not supported in secondary replica regions"
//!   (`smithy_query(query="doc",shape="OperationNotEnabledException")`), HTTP
//!   400, with the fixed sentence of that class — while READS of the same pool
//!   are still served there, and the refusal changes nothing. WHICH Region a
//!   request reached is what it names: its SigV4 credential scope, or — for the
//!   self-service operations, which carry no scope at all — the endpoint host it
//!   was addressed to. A request that names no Region anywhere is served, since
//!   nothing about it says it reached a replica.
//!
//! The rows of each table differ along what its rule generalises over: the
//! existence class of the username and whose device the key names, and for the
//! Region rule the operation asked for (administrative and self-service, on a
//! password and on a device), the status the replica is in and the Region it
//! lives in. Every wait looks again for the CONDITION a listing reports rather
//! than for a duration.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use cognito_idp::state::{ESSENTIALS_USER_POOL_TIER, REPLICA_STATUS_ACTIVE, REPLICA_STATUS_INACTIVE};
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::saml_signing_certificate::{call, error_code, error_message, ok, router};

/// Call `operation` at `host` with NO credential scope at all, which is how
/// this API's self-service operations travel: the model marks them
/// `@optionalAuth` with no auth scheme
/// (`smithy_query(query="operation",operation="ChangePassword")`), so a client
/// signs none of them and the endpoint host is all that names a Region.
async fn call_unsigned(
    router: &MultiServiceRouter,
    host: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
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

/// This service's regional endpoint host in `region`, which is the address a
/// client dials and the only place an unsigned request names a Region.
fn regional_host(region: &str) -> String {
    format!("cognito-idp.{region}.amazonaws.com")
}

/// An address of this emulator that names NO Region: a loopback address and
/// port, which is what a client configured with an endpoint of its own dials.
const HOST_NAMING_NO_REGION: &str = "127.0.0.1:9297";

/// A password satisfying a default pool's password policy.
const PASSWORD: &str = "Passw0rd!2024";

/// The password a refused change proposes, which no refused call may make
/// signable.
const PROPOSED_PASSWORD: &str = "Passw0rd!2025";

/// The password the last served change sets, from a request that names no Region
/// at all.
const FINAL_PASSWORD: &str = "Passw0rd!2026";

/// The two values of `DeviceRememberedStatusType`
/// (`smithy_query(query="operation",operation="AdminUpdateDeviceStatus")`).
const REMEMBERED: &str = "remembered";
const NOT_REMEMBERED: &str = "not_remembered";

/// The device-tracking attribute an administrative device read reports a
/// device's remembered status under.
const REMEMBERED_STATUS_ATTRIBUTE: &str = "dev:device_remembered_status";

/// The whole message a device lookup that resolved nothing carries: fixed text
/// for this error class, carrying no value from the request.
const NO_DEVICE_MESSAGE: &str = "Device does not exist.";

/// The whole message a user lookup that resolved nothing carries.
const NO_USER_MESSAGE: &str = "User does not exist.";

/// The whole message an operation the Region a request reached does not serve is
/// refused with: fixed text for this error class, naming neither the Region, the
/// operation nor the pool.
const NOT_ENABLED_MESSAGE: &str = "This operation is not enabled in this region for this User Pool";

/// The whole message a sign-in presenting a credential the user does not hold is
/// refused with.
const INCORRECT_CREDENTIALS_MESSAGE: &str = "Incorrect username or password.";

/// A well-formed `DeviceKey` (`DeviceKeyType`, pattern `^[\w-]+_[0-9a-f-]+$`)
/// that no sign-in of these pools minted.
const UNMINTED_DEVICE_KEY: &str = "us-east-1_11111111-2222-3333-4444-555555555555";

/// A `KeyConfiguration.KmsKeyArn`-shaped ARN standing for the multi-Region
/// customer-managed key a replicated pool has to be encrypted under: "you must
/// use a multi-region key to enable multi-region replication for a user pool"
/// (`smithy_query(query="doc",shape="KeyConfigurationType",member="KeyType")`).
const MULTI_REGION_KEY_ARN: &str = "arn:aws:kms:us-east-1:123456789012:key/multi-region-example";

/// How long a leg of a replica's lifecycle may take before the suite calls it
/// stuck. Generous: the span the emulator owes the transition is far shorter,
/// and only the condition decides when a wait ends.
const BUDGET: Duration = Duration::from_secs(60);

/// How long a wait pauses before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The device credentials a confirm REGISTERS: "a Secure Remote Password (SRP)
/// value that your application generates when you register a user's device"
/// (`smithy_query(query="shape",shape="DeviceSecretVerifierConfigType")`).
fn device_credentials() -> Value {
    json!({
        "PasswordVerifier": "ZGV2aWNlLXBhc3N3b3JkLXZlcmlmaWVy",
        "Salt": "ZGV2aWNlLXNhbHQ",
    })
}

/// The `DeviceConfiguration` both pools here activate device remembering with.
fn device_configuration() -> Value {
    json!({
        "ChallengeRequiredOnNewDevice": false,
        "DeviceOnlyRememberedOnUserPrompt": true,
    })
}

/// A created pool and one of its app clients, in the Region it lives in.
struct Fixture {
    region: String,
    user_pool_id: String,
    client_id: String,
}

/// One signed-in user: the access token its sign-in issued and the device key
/// that sign-in minted and a confirm then registered.
struct SignedIn {
    username: String,
    access_token: String,
    device_key: String,
}

/// Create a pool in `region` that remembers devices, with `extra` merged into
/// the create, and one app client allowing the password flows these tests drive.
async fn pool_with_client(
    router: &MultiServiceRouter,
    region: &str,
    pool_name: &str,
    extra: Value,
) -> Fixture {
    let mut body = Map::new();
    body.insert("PoolName".to_string(), json!(pool_name));
    body.insert("DeviceConfiguration".to_string(), device_configuration());
    if let Value::Object(members) = extra {
        for (name, value) in members {
            body.insert(name, value);
        }
    }
    let created = ok(router, region, "CreateUserPool", &Value::Object(body)).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    let client = ok(
        router,
        region,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "device-write-scope",
            "ExplicitAuthFlows": [
                "ALLOW_USER_PASSWORD_AUTH",
                "ALLOW_ADMIN_USER_PASSWORD_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint an id, got {client}"))
        .to_string();
    Fixture {
        region: region.to_string(),
        user_pool_id,
        client_id,
    }
}

/// Create `username` with a permanent password, sign it in, and confirm the
/// device that sign-in minted.
async fn signed_in_user(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    username: &str,
) -> SignedIn {
    ok(
        router,
        &fixture.region,
        "AdminCreateUser",
        &json!({ "UserPoolId": fixture.user_pool_id, "Username": username }),
    )
    .await;
    ok(
        router,
        &fixture.region,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": username,
            "Password": PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    let signed_in = sign_in(router, fixture, username, PASSWORD).await;
    let result = &signed_in["AuthenticationResult"];
    let access_token = result["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a sign-in must issue an access token, got {signed_in}"))
        .to_string();
    let device_key = result["NewDeviceMetadata"]["DeviceKey"]
        .as_str()
        .unwrap_or_else(|| panic!("a sign-in must mint a device key, got {signed_in}"))
        .to_string();
    ok(
        router,
        &fixture.region,
        "ConfirmDevice",
        &json!({
            "AccessToken": access_token,
            "DeviceKey": device_key,
            "DeviceSecretVerifierConfig": device_credentials(),
            "DeviceName": "laptop",
        }),
    )
    .await;
    SignedIn {
        username: username.to_string(),
        access_token,
        device_key,
    }
}

/// Sign `username` in with `password` through `ADMIN_USER_PASSWORD_AUTH` in the
/// pool's own Region, requiring success.
async fn sign_in(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    username: &str,
    password: &str,
) -> Value {
    let (status, payload) = attempt_sign_in(router, fixture, username, password).await;
    assert_eq!(
        status, 200,
        "signing {username:?} in must succeed, got {status} with {payload}"
    );
    payload
}

/// Attempt a sign-in of `username` with `password`, reporting what it answered.
async fn attempt_sign_in(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    username: &str,
    password: &str,
) -> (u16, Value) {
    call(
        router,
        &fixture.region,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "ClientId": fixture.client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": password },
        }),
    )
    .await
}

/// The administrative record of `device_key` as a device of `username`, read in
/// the pool's own Region.
async fn admin_device_record(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    username: &str,
    device_key: &str,
) -> Value {
    let read = ok(
        router,
        &fixture.region,
        "AdminGetDevice",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": username,
            "DeviceKey": device_key,
        }),
    )
    .await;
    read["Device"].clone()
}

/// The value a device record reports for `attribute`, or `None` when it carries
/// no such attribute.
fn device_attribute(device: &Value, attribute: &str) -> Option<String> {
    device["DeviceAttributes"]
        .as_array()?
        .iter()
        .find(|entry| entry["Name"] == json!(attribute))
        .and_then(|entry| entry["Value"].as_str())
        .map(str::to_string)
}

/// Assert that `operation` in `region` is refused `status`, `code` and `message`.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    operation: &str,
    body: &Value,
    expected: (u16, &str, &str),
) {
    let (status, payload) = call(router, region, operation, body).await;
    let actual = (
        status,
        error_code(&payload).to_string(),
        error_message(&payload).to_string(),
    );
    assert_eq!(
        (actual.0, actual.1.as_str(), actual.2.as_str()),
        expected,
        "case {case:?}: expected {operation} to be refused {expected:?}, got {actual:?} \
         with {payload}"
    );
}

// ---------------------------------------------------------------------------
// RULE: `AdminUpdateDeviceStatus` addresses a device of the named user, so a
// (Username, DeviceKey) pair naming no stored device is refused as an absent
// DEVICE — never as an absent user — while the user-scoped `AdminListDevices`
// still reports an unknown name as an absent user.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_device_status_write_resolves_the_device_within_the_named_user() {
    let router = router();
    let fixture = pool_with_client(&router, "us-east-1", "device-status-scope", json!({})).await;
    let owner = signed_in_user(&router, &fixture, "alice").await;
    let other = signed_in_user(&router, &fixture, "bob").await;

    // The owner's device is remembered, which is the state every refusal below
    // has to leave exactly as it is.
    ok(
        &router,
        &fixture.region,
        "AdminUpdateDeviceStatus",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": owner.username,
            "DeviceKey": owner.device_key,
            "DeviceRememberedStatus": REMEMBERED,
        }),
    )
    .await;
    let before = admin_device_record(&router, &fixture, &owner.username, &owner.device_key).await;
    assert_eq!(
        device_attribute(&before, REMEMBERED_STATUS_ATTRIBUTE).as_deref(),
        Some(REMEMBERED),
        "case \"the owner's device after a remembered write\": expected {REMEMBERED:?}, \
         got {before}"
    );

    // The rows span the existence class of the name — one the pool never held,
    // written in Latin and in another script, and one of the pool's other users,
    // with and without a device of its own — and whose device the key names: the
    // owner's, another user's and one no sign-in ever minted.
    let rows: Vec<(String, String, String, &str)> = vec![
        (
            "a username the pool never held, on the owner's device key".to_string(),
            "nobody".to_string(),
            owner.device_key.clone(),
            REMEMBERED,
        ),
        (
            "a username the pool never held, written in another script".to_string(),
            "ユーザー".to_string(),
            owner.device_key.clone(),
            NOT_REMEMBERED,
        ),
        (
            "a username the pool never held, on a device key nothing minted".to_string(),
            "nobody".to_string(),
            UNMINTED_DEVICE_KEY.to_string(),
            NOT_REMEMBERED,
        ),
        (
            "another user of the same pool, on the owner's device key".to_string(),
            other.username.clone(),
            owner.device_key.clone(),
            REMEMBERED,
        ),
        (
            "the owner, on the other user's device key".to_string(),
            owner.username.clone(),
            other.device_key.clone(),
            REMEMBERED,
        ),
        (
            "the owner, on a device key nothing minted".to_string(),
            owner.username.clone(),
            UNMINTED_DEVICE_KEY.to_string(),
            NOT_REMEMBERED,
        ),
    ];
    for (case, username, device_key, status) in &rows {
        assert_refused(
            &router,
            case,
            &fixture.region,
            "AdminUpdateDeviceStatus",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": username,
                "DeviceKey": device_key,
                "DeviceRememberedStatus": status,
            }),
            (400, "ResourceNotFoundException", NO_DEVICE_MESSAGE),
        )
        .await;
    }

    // The user-scoped read still reports an absent USER rather than an absent
    // device, which is how a caller learns the name is not one the pool holds.
    // What this operation addresses is the user, so the class is the one for an
    // absent user even though its own `errors` list does not name it
    // (`smithy_query(query="operation",operation="AdminListDevices")`); the
    // sibling suite `absent_user_refusal_class.rs` spans that rule.
    for case in ["nobody", "ユーザー"] {
        let (status, payload) = call(
            &router,
            &fixture.region,
            "AdminListDevices",
            &json!({ "UserPoolId": fixture.user_pool_id, "Username": case }),
        )
        .await;
        let refusal = (
            error_code(&payload).to_string(),
            error_message(&payload).to_string(),
        );
        assert_eq!(
            (status, refusal.0.as_str(), refusal.1.as_str()),
            (400, "UserNotFoundException", NO_USER_MESSAGE),
            "case \"AdminListDevices for {case:?}\": the user-scoped read must report the \
             absent user, got {status} with {payload}"
        );
    }

    // None of the refusals touched either device: the owner's record — its
    // remembered status and its last-modified instant — is the one read before
    // them, and the other user still lists its own device alone.
    let after = admin_device_record(&router, &fixture, &owner.username, &owner.device_key).await;
    assert_eq!(
        after, before,
        "case \"the owner's device after the refusals\": a refused write must change nothing, \
         got {after} where {before} was stored"
    );
    let listed = ok(
        &router,
        &fixture.region,
        "AdminListDevices",
        &json!({ "UserPoolId": fixture.user_pool_id, "Username": other.username }),
    )
    .await;
    let keys: Vec<String> = listed["Devices"]
        .as_array()
        .unwrap_or_else(|| panic!("AdminListDevices answers a list, got {listed}"))
        .iter()
        .filter_map(|device| device["DeviceKey"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        keys,
        vec![other.device_key.clone()],
        "case \"the other user's devices after the refusals\": expected its own device alone, \
         got {keys:?}"
    );

    // And the pair that DOES name a stored device is still served, for each
    // user: the refusals above are computed from the pair rather than answered
    // to every device write.
    for (username, device_key) in [
        (&owner.username, &owner.device_key),
        (&other.username, &other.device_key),
    ] {
        ok(
            &router,
            &fixture.region,
            "AdminUpdateDeviceStatus",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": username,
                "DeviceKey": device_key,
                "DeviceRememberedStatus": NOT_REMEMBERED,
            }),
        )
        .await;
        let record = admin_device_record(&router, &fixture, username, device_key).await;
        assert_eq!(
            device_attribute(&record, REMEMBERED_STATUS_ATTRIBUTE).as_deref(),
            Some(NOT_REMEMBERED),
            "case \"the device of {username:?} after a served write\": expected \
             {NOT_REMEMBERED:?}, got {record}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE: a Region holding a SECONDARY replica of a pool serves no write to a
// user's password or devices — it refuses each one as an operation it does not
// serve, changes nothing, and still serves reads — while the pool's own Region
// serves the identical calls.
// ---------------------------------------------------------------------------

/// The status `ListUserPoolReplicas` reports for `region`, or `None` when the
/// listing holds no entry for that Region at all.
async fn listed_status(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    region: &str,
) -> Option<String> {
    let listed = ok(
        router,
        &fixture.region,
        "ListUserPoolReplicas",
        &json!({ "UserPoolId": fixture.user_pool_id }),
    )
    .await;
    let entries = listed["UserPoolReplicas"]
        .as_array()
        .unwrap_or_else(|| panic!("ListUserPoolReplicas answers a list, got {listed}"))
        .clone();
    let found = entries
        .into_iter()
        .find(|entry| entry["RegionName"] == json!(region))?;
    Some(
        found["Status"]
            .as_str()
            .unwrap_or_else(|| panic!("a listed replica carries a status, got {found}"))
            .to_string(),
    )
}

/// Look again until `ListUserPoolReplicas` reports `want` for `region`. The wait
/// ends on the CONDITION; the budget is only there so a stuck lifecycle fails
/// instead of hanging.
async fn wait_for(
    router: &MultiServiceRouter,
    case: &str,
    fixture: &Fixture,
    region: &str,
    want: &str,
) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let status = listed_status(router, fixture, region).await;
        if status.as_deref() == Some(want) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the replica in {region} never reached {want:?}, last saw {status:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row of the Region table: a write, the request that drives it, and
/// whether a client signs it at all.
struct WriteRow {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// Whether this operation travels with NO credential scope — the
    /// self-service ones, which the model marks `@optionalAuth` with no auth
    /// scheme, so the Region comes from the endpoint host rather than a
    /// signature. Such a row is driven BOTH ways, since a Region that serves no
    /// write must serve none however the request names it.
    unsigned: bool,
}

/// Every operation that writes a user's own stored state — its password, its
/// devices, its attributes, its MFA preference — with a request that would
/// otherwise be served: the administrative ones addressed by pool id and
/// username, and the self-service ones by the user's own access token.
fn write_rows(fixture: &Fixture, user: &SignedIn) -> Vec<WriteRow> {
    vec![
        WriteRow {
            case: "the signed-in user's own password change",
            operation: "ChangePassword",
            body: json!({
                "AccessToken": user.access_token,
                "PreviousPassword": PASSWORD,
                "ProposedPassword": PROPOSED_PASSWORD,
            }),
            unsigned: true,
        },
        WriteRow {
            case: "an administrator setting the user's password",
            operation: "AdminSetUserPassword",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "Password": PROPOSED_PASSWORD,
                "Permanent": true,
            }),
            unsigned: false,
        },
        WriteRow {
            case: "a password reset confirmed by the app client",
            operation: "ConfirmForgotPassword",
            body: json!({
                "ClientId": fixture.client_id,
                "Username": user.username,
                "ConfirmationCode": "123456",
                "Password": PROPOSED_PASSWORD,
            }),
            unsigned: true,
        },
        WriteRow {
            case: "an administrator moving the device's remembered status",
            operation: "AdminUpdateDeviceStatus",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "DeviceKey": user.device_key,
                "DeviceRememberedStatus": NOT_REMEMBERED,
            }),
            unsigned: false,
        },
        WriteRow {
            case: "the signed-in user moving its own device's remembered status",
            operation: "UpdateDeviceStatus",
            body: json!({
                "AccessToken": user.access_token,
                "DeviceKey": user.device_key,
                "DeviceRememberedStatus": NOT_REMEMBERED,
            }),
            unsigned: true,
        },
        WriteRow {
            case: "the signed-in user registering a device",
            operation: "ConfirmDevice",
            body: json!({
                "AccessToken": user.access_token,
                "DeviceKey": user.device_key,
                "DeviceSecretVerifierConfig": device_credentials(),
            }),
            unsigned: true,
        },
        WriteRow {
            case: "the signed-in user forgetting its own device",
            operation: "ForgetDevice",
            body: json!({
                "AccessToken": user.access_token,
                "DeviceKey": user.device_key,
            }),
            unsigned: true,
        },
        WriteRow {
            case: "an administrator forgetting the user's device",
            operation: "AdminForgetDevice",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "DeviceKey": user.device_key,
            }),
            unsigned: false,
        },
        WriteRow {
            case: "an administrator writing the user's attributes",
            operation: "AdminUpdateUserAttributes",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "UserAttributes": [{ "Name": "nickname", "Value": "ada" }],
            }),
            unsigned: false,
        },
        WriteRow {
            case: "an administrator deleting one of the user's attributes",
            operation: "AdminDeleteUserAttributes",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "UserAttributeNames": ["nickname"],
            }),
            unsigned: false,
        },
        WriteRow {
            case: "the signed-in user writing its own attributes",
            operation: "UpdateUserAttributes",
            body: json!({
                "AccessToken": user.access_token,
                "UserAttributes": [{ "Name": "nickname", "Value": "ada" }],
            }),
            unsigned: true,
        },
        WriteRow {
            case: "the signed-in user deleting one of its own attributes",
            operation: "DeleteUserAttributes",
            body: json!({
                "AccessToken": user.access_token,
                "UserAttributeNames": ["nickname"],
            }),
            unsigned: true,
        },
        WriteRow {
            case: "an administrator writing the user's MFA preference",
            operation: "AdminSetUserMFAPreference",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "SMSMfaSettings": { "Enabled": false, "PreferredMfa": false },
            }),
            unsigned: false,
        },
        WriteRow {
            case: "the signed-in user writing its own MFA preference",
            operation: "SetUserMFAPreference",
            body: json!({
                "AccessToken": user.access_token,
                "SMSMfaSettings": { "Enabled": false, "PreferredMfa": false },
            }),
            unsigned: true,
        },
        WriteRow {
            case: "an administrator starting a password reset",
            operation: "AdminResetUserPassword",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
            }),
            unsigned: false,
        },
        WriteRow {
            case: "the signed-in user verifying one of its own attributes",
            operation: "VerifyUserAttribute",
            body: json!({
                "AccessToken": user.access_token,
                "AttributeName": "email",
                "Code": "123456",
            }),
            unsigned: true,
        },
        WriteRow {
            case: "the signed-in user deleting its own profile",
            operation: "DeleteUser",
            body: json!({ "AccessToken": user.access_token }),
            unsigned: true,
        },
        WriteRow {
            case: "an administrator deleting the user's profile",
            operation: "AdminDeleteUser",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
            }),
            unsigned: false,
        },
        WriteRow {
            // The Region is read before the session the response carries is
            // resolved, so a value naming no challenge still earns this
            // refusal rather than a refusal about the session.
            case: "an administrator completing a user's sign-in",
            operation: "AdminRespondToAuthChallenge",
            body: json!({
                "UserPoolId": fixture.user_pool_id,
                "ClientId": fixture.client_id,
                "ChallengeName": "NEW_PASSWORD_REQUIRED",
                "Session": "a-session-value-no-sign-in-of-this-pool-handed-out",
                "ChallengeResponses": {
                    "USERNAME": user.username,
                    "NEW_PASSWORD": PROPOSED_PASSWORD,
                },
            }),
            unsigned: false,
        },
    ]
}

/// Assert that every write of [`write_rows`] addressed to `region` is refused as
/// an operation that Region does not serve — signed, and, for the rows a client
/// signs not at all, addressed by the Region's endpoint host alone.
async fn assert_no_write_is_served(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    fixture: &Fixture,
    user: &SignedIn,
) {
    let expected = (400, "OperationNotEnabledException", NOT_ENABLED_MESSAGE);
    for row in write_rows(fixture, user) {
        assert_refused(
            router,
            &format!("{case}: {} (signed for the Region)", row.case),
            region,
            row.operation,
            &row.body,
            expected,
        )
        .await;
        if !row.unsigned {
            continue;
        }
        let case = format!("{case}: {} (unsigned, at the Region's host)", row.case);
        let (status, payload) =
            call_unsigned(router, &regional_host(region), row.operation, &row.body).await;
        let actual = (
            status,
            error_code(&payload).to_string(),
            error_message(&payload).to_string(),
        );
        assert_eq!(
            (actual.0, actual.1.as_str(), actual.2.as_str()),
            expected,
            "case {case:?}: expected {} to be refused {expected:?}, got {actual:?} with \
             {payload}",
            row.operation
        );
    }
}

#[tokio::test]
async fn a_secondary_replica_region_serves_no_password_or_device_write() {
    // The rows differ along the Region the pool lives in and the Region it is
    // replicated to, so the answer follows the stored replicas rather than any
    // fixed pair of Regions.
    for (case, primary_region, replica_region) in [
        ("a pool replicated west to east", "us-west-2", "us-east-1"),
        (
            "a pool replicated across the Atlantic",
            "eu-west-1",
            "ap-southeast-1",
        ),
    ] {
        let router = router();
        let fixture = pool_with_client(
            &router,
            primary_region,
            "device-write-region-scope",
            json!({
                "UserPoolTier": ESSENTIALS_USER_POOL_TIER,
                "KeyConfiguration": {
                    "KeyType": "CUSTOMER_MANAGED_KEY",
                    "KmsKeyArn": MULTI_REGION_KEY_ARN,
                },
            }),
        )
        .await;
        let user = signed_in_user(&router, &fixture, "alice").await;
        ok(
            &router,
            primary_region,
            "AdminUpdateDeviceStatus",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "DeviceKey": user.device_key,
                "DeviceRememberedStatus": REMEMBERED,
            }),
        )
        .await;
        let before = admin_device_record(&router, &fixture, &user.username, &user.device_key).await;

        ok(
            &router,
            primary_region,
            "CreateUserPoolReplica",
            &json!({ "UserPoolId": fixture.user_pool_id, "RegionName": replica_region }),
        )
        .await;

        // The replica Region refuses the writes from the moment it holds a
        // replica — while that replica is still coming up, once the clock has
        // settled it, and once it has been activated — so the refusal follows
        // the replica rather than one of its statuses.
        for stage in ["while the replica is coming up", "once it is settled"] {
            let case = format!("{case}, {stage}");
            assert_no_write_is_served(&router, &case, replica_region, &fixture, &user).await;
            wait_for(&router, &case, &fixture, replica_region, REPLICA_STATUS_INACTIVE).await;
        }
        ok(
            &router,
            primary_region,
            "UpdateUserPoolReplica",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "RegionName": replica_region,
                "Status": REPLICA_STATUS_ACTIVE,
            }),
        )
        .await;
        wait_for(
            &router,
            &format!("{case}, activated"),
            &fixture,
            replica_region,
            REPLICA_STATUS_ACTIVE,
        )
        .await;
        assert_no_write_is_served(
            &router,
            &format!("{case}, activated"),
            replica_region,
            &fixture,
            &user,
        )
        .await;

        // An ACTIVE replica still serves READS with the primary-issued token,
        // signed for that Region or addressed to its endpoint host alone: the
        // refusals above are the write path alone.
        for (how, read) in [
            (
                "signed for the Region",
                ok(
                    &router,
                    replica_region,
                    "GetUser",
                    &json!({ "AccessToken": user.access_token }),
                )
                .await,
            ),
            ("unsigned, at the Region's host", {
                let (status, payload) = call_unsigned(
                    &router,
                    &regional_host(replica_region),
                    "GetUser",
                    &json!({ "AccessToken": user.access_token }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the replica Region must serve an unsigned GetUser, got \
                     {status} with {payload}"
                );
                payload
            }),
        ] {
            assert_eq!(
                read["Username"],
                json!(user.username),
                "case {case:?} ({how}): the replica Region must still serve GetUser, got {read}"
            );
            assert!(
                read["UserAttributes"]
                    .as_array()
                    .is_some_and(|attributes| attributes
                        .iter()
                        .any(|attribute| attribute["Name"] == json!("sub"))),
                "case {case:?} ({how}): the replica Region's GetUser must answer the user's \
                 sub, got {read}"
            );
        }

        // The refusals changed nothing: the device is the record read before
        // them, the old password still signs in and the proposed one does not.
        let after = admin_device_record(&router, &fixture, &user.username, &user.device_key).await;
        assert_eq!(
            after, before,
            "case {case:?}: the refused writes must leave the device as it was, got {after} \
             where {before} was stored"
        );
        sign_in(&router, &fixture, &user.username, PASSWORD).await;
        let (status, payload) =
            attempt_sign_in(&router, &fixture, &user.username, PROPOSED_PASSWORD).await;
        let refusal = (
            status,
            error_code(&payload).to_string(),
            error_message(&payload).to_string(),
        );
        assert_eq!(
            (status, refusal.1.as_str(), refusal.2.as_str()),
            (400, "NotAuthorizedException", INCORRECT_CREDENTIALS_MESSAGE),
            "case {case:?}: the password a refused change proposed must not sign in, got \
             {refusal:?} with {payload}"
        );

        // And the identical calls against the pool's own Region take effect —
        // the self-service password change unsigned, at the primary Region's
        // endpoint host, which is how a client makes it.
        let (status, payload) = call_unsigned(
            &router,
            &regional_host(primary_region),
            "ChangePassword",
            &json!({
                "AccessToken": user.access_token,
                "PreviousPassword": PASSWORD,
                "ProposedPassword": PROPOSED_PASSWORD,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the pool's own Region must serve the password change, got {status} \
             with {payload}"
        );
        ok(
            &router,
            primary_region,
            "AdminUpdateDeviceStatus",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": user.username,
                "DeviceKey": user.device_key,
                "DeviceRememberedStatus": NOT_REMEMBERED,
            }),
        )
        .await;
        sign_in(&router, &fixture, &user.username, PROPOSED_PASSWORD).await;
        let served = admin_device_record(&router, &fixture, &user.username, &user.device_key).await;
        assert_eq!(
            device_attribute(&served, REMEMBERED_STATUS_ATTRIBUTE).as_deref(),
            Some(NOT_REMEMBERED),
            "case {case:?}: the pool's own Region must serve the device write, got {served}"
        );

        // A request that names NO Region at all — unsigned, addressed to an
        // emulator endpoint whose host carries none — is served too: nothing
        // about it says it reached a replica, so the Region that owns the pool
        // is the one that answers it.
        let (status, payload) = call_unsigned(
            &router,
            HOST_NAMING_NO_REGION,
            "ChangePassword",
            &json!({
                "AccessToken": user.access_token,
                "PreviousPassword": PROPOSED_PASSWORD,
                "ProposedPassword": FINAL_PASSWORD,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a request naming no Region must be served, got {status} with \
             {payload}"
        );
        sign_in(&router, &fixture, &user.username, FINAL_PASSWORD).await;
    }
}
