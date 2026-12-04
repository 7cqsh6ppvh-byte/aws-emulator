// SPDX-License-Identifier: CC0-1.0

//! WHICH resource an administrative call reports absent when the `Username` it
//! carries names no user of the pool.
//!
//! The rule under test: an operation whose required input addresses a USER of
//! the pool — a `UserPoolId` and a `Username`, and nothing narrower — refuses a
//! `Username` the pool holds no user for as that absent USER,
//! `UserNotFoundException` with the fixed sentence of that class, whatever error
//! list the operation's own model carries (`UserNotFoundException` "is thrown
//! when a user isn't found", `smithy_query(query="shape",
//! shape="UserNotFoundException")`, and this service declares it `@httpError`
//! 404). An operation that addresses something NARROWER than the user — a
//! device of it, named by a `DeviceKey` — resolves that device within the named
//! user instead and reports the absent DEVICE, so the device APIs never tell a
//! caller whether a username exists.
//!
//! The rows of each table differ along what the rule generalises over: the
//! operation asked for (a listing, a read and the writes beside them, including
//! operations whose own `errors` list does not name `UserNotFoundException`),
//! the optional members the request carries, and the FORM of the unknown name —
//! Latin and another script, a `sub`-shaped identifier, an address-shaped name,
//! and each published bound of `UsernameType`'s length (1..128,
//! `smithy_query(query="operation",operation="AdminListDevices")`) plus one past
//! the upper bound, which is a constraint refusal rather than a lookup at all.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::saml_signing_certificate::{call, error_code, error_message, ok, router};

/// The Region the pool under test lives in.
const REGION: &str = "us-east-1";

/// A password satisfying a default pool's password policy.
const PASSWORD: &str = "Passw0rd!2024";

/// The whole message a user lookup that resolved nothing carries: fixed text for
/// this error class, carrying no value from the request.
const NO_USER_MESSAGE: &str = "User does not exist.";

/// The whole message a device lookup that resolved nothing carries.
const NO_DEVICE_MESSAGE: &str = "Device does not exist.";

/// The error class a call that named no user of the pool is refused with.
const USER_NOT_FOUND: &str = "UserNotFoundException";

/// The error class a call that addressed no device of the pool is refused with.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The error class a request breaking a modelled constraint is refused with,
/// which is a refusal of the REQUEST rather than a lookup of anything.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The status this endpoint answers every refusal of the caller with.
const REFUSED: u16 = 400;

/// The upper bound of `UsernameType`'s length, which a name may reach.
const USERNAME_MAX_LENGTH: usize = 128;

/// The two values of `DeviceRememberedStatusType`.
const REMEMBERED: &str = "remembered";

/// The device-tracking attribute an administrative device read reports a
/// device's remembered status under.
const REMEMBERED_STATUS_ATTRIBUTE: &str = "dev:device_remembered_status";

/// A created pool, one of its app clients, and the user that signed in to it.
struct Fixture {
    user_pool_id: String,
    client_id: String,
    username: String,
    device_key: String,
}

/// A pool that remembers devices, with one app client, one user signed in and
/// the device that sign-in minted confirmed and remembered.
async fn fixture(router: &MultiServiceRouter) -> Fixture {
    let created = ok(
        router,
        REGION,
        "CreateUserPool",
        &json!({
            "PoolName": "absent-user-refusal",
            "DeviceConfiguration": {
                "ChallengeRequiredOnNewDevice": false,
                "DeviceOnlyRememberedOnUserPrompt": true,
            },
        }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    let client = ok(
        router,
        REGION,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "absent-user-refusal",
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint an id, got {client}"))
        .to_string();

    let username = "alice".to_string();
    ok(
        router,
        REGION,
        "AdminCreateUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    ok(
        router,
        REGION,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "Password": PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    let signed_in = ok(
        router,
        REGION,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": PASSWORD },
        }),
    )
    .await;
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
        REGION,
        "ConfirmDevice",
        &json!({
            "AccessToken": access_token,
            "DeviceKey": device_key,
            "DeviceSecretVerifierConfig": {
                "PasswordVerifier": "ZGV2aWNlLXBhc3N3b3JkLXZlcmlmaWVy",
                "Salt": "ZGV2aWNlLXNhbHQ",
            },
            "DeviceName": "laptop",
        }),
    )
    .await;
    ok(
        router,
        REGION,
        "AdminUpdateDeviceStatus",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "DeviceKey": device_key,
            "DeviceRememberedStatus": REMEMBERED,
        }),
    )
    .await;

    Fixture {
        user_pool_id,
        client_id,
        username,
        device_key,
    }
}

/// The forms an unknown `Username` is submitted in. They differ along the script
/// and shape of the value and along the length bounds of `UsernameType` (1..128):
/// a name is a user's own name, an alias attribute, a `sub`, or the username of a
/// third-party user (`smithy_query(query="operation",operation="AdminGetUser")`),
/// so a refusal may not depend on which of those a value looks like.
fn unknown_usernames() -> Vec<(&'static str, String)> {
    vec![
        ("a name the pool never held", "nobody".to_string()),
        ("a name written in another script", "ユーザー".to_string()),
        (
            "a sub-shaped identifier naming no user",
            "0b8f7e2c-1111-4a2b-9c3d-4e5f60718293".to_string(),
        ),
        (
            "an address-shaped name, as an alias attribute carries",
            "someone+alias@example.com".to_string(),
        ),
        ("the shortest name there is", "x".to_string()),
        (
            "a name at the published length bound",
            "n".repeat(USERNAME_MAX_LENGTH),
        ),
    ]
}

/// The operations addressed by a pool and a username and nothing narrower, with
/// the members each needs beside the two. The rows span a listing, the reads and
/// the writes of the same user, and operations whose own modelled `errors` list
/// does not name `UserNotFoundException` (`AdminListDevices`) beside ones that
/// do.
fn user_scoped_operations(user_pool_id: &str) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "the user's devices, listed",
            "AdminListDevices",
            json!({ "UserPoolId": user_pool_id }),
        ),
        (
            "the user's devices, listed one page at a time",
            "AdminListDevices",
            json!({ "UserPoolId": user_pool_id, "Limit": 5 }),
        ),
        (
            "the user, read",
            "AdminGetUser",
            json!({ "UserPoolId": user_pool_id }),
        ),
        (
            "the groups the user belongs to",
            "AdminListGroupsForUser",
            json!({ "UserPoolId": user_pool_id }),
        ),
        (
            "the user, enabled",
            "AdminEnableUser",
            json!({ "UserPoolId": user_pool_id }),
        ),
        (
            "the user, disabled",
            "AdminDisableUser",
            json!({ "UserPoolId": user_pool_id }),
        ),
        (
            "the user, deleted",
            "AdminDeleteUser",
            json!({ "UserPoolId": user_pool_id }),
        ),
        (
            "the user's password, set by an administrator",
            "AdminSetUserPassword",
            json!({
                "UserPoolId": user_pool_id,
                "Password": PASSWORD,
                "Permanent": true,
            }),
        ),
    ]
}

/// The operations addressed by a DEVICE of the named user, which resolve that
/// device rather than the user.
fn device_scoped_operations(user_pool_id: &str, device_key: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "AdminGetDevice",
            json!({ "UserPoolId": user_pool_id, "DeviceKey": device_key }),
        ),
        (
            "AdminUpdateDeviceStatus",
            json!({
                "UserPoolId": user_pool_id,
                "DeviceKey": device_key,
                "DeviceRememberedStatus": REMEMBERED,
            }),
        ),
    ]
}

/// `body` carrying `Username`, which every row adds to the members its operation
/// needs beside it.
fn naming(body: &Value, username: &str) -> Value {
    let mut body = body.clone();
    body["Username"] = json!(username);
    body
}

/// Call `operation` and report the (status, code, message) it was refused with.
async fn refusal(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, String, String) {
    let (status, payload) = call(router, REGION, operation, body).await;
    (
        status,
        error_code(&payload).to_string(),
        error_message(&payload).to_string(),
    )
}

// ---------------------------------------------------------------------------
// RULE: a user-scoped operation reports an absent USER for a username the pool
// holds no user for.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_user_scoped_call_reports_the_absent_user() {
    let router = router();
    let fixture = fixture(&router).await;

    for (operation_case, operation, members) in user_scoped_operations(&fixture.user_pool_id) {
        for (name_case, username) in unknown_usernames() {
            let case = format!("{operation_case}, for {name_case}");
            let actual = refusal(&router, operation, &naming(&members, &username)).await;
            assert_eq!(
                (actual.0, actual.1.as_str(), actual.2.as_str()),
                (REFUSED, USER_NOT_FOUND, NO_USER_MESSAGE),
                "case {case:?}: expected {operation} to report the absent user, got {actual:?}"
            );
        }
    }
}

/// A name LONGER than the published bound is refused for breaking the
/// constraint, not for naming no user: the request never reaches a lookup, so the
/// refusal is of the parameter.
#[tokio::test]
async fn a_username_past_the_published_length_bound_is_a_constraint_refusal() {
    let router = router();
    let fixture = fixture(&router).await;

    let too_long = "n".repeat(USERNAME_MAX_LENGTH + 1);
    for (operation_case, operation, members) in user_scoped_operations(&fixture.user_pool_id) {
        let case = format!("{operation_case}, for a name one past the length bound");
        let actual = refusal(&router, operation, &naming(&members, &too_long)).await;
        assert_eq!(
            (actual.0, actual.1.as_str()),
            (REFUSED, INVALID_PARAMETER),
            "case {case:?}: expected {operation} to refuse the parameter, got {actual:?}"
        );
        assert_ne!(
            actual.2, NO_USER_MESSAGE,
            "case {case:?}: a constraint refusal must not report a lookup, got {actual:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE: a device-keyed operation resolves the device within the named user, so
// the same unknown name is reported as an absent DEVICE.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_device_keyed_call_reports_the_absent_device_for_the_same_name() {
    let router = router();
    let fixture = fixture(&router).await;

    for (operation, members) in device_scoped_operations(&fixture.user_pool_id, &fixture.device_key)
    {
        for (name_case, username) in unknown_usernames() {
            let case = format!("{operation} for {name_case}, on a stored device key");
            let actual = refusal(&router, operation, &naming(&members, &username)).await;
            assert_eq!(
                (actual.0, actual.1.as_str(), actual.2.as_str()),
                (REFUSED, RESOURCE_NOT_FOUND, NO_DEVICE_MESSAGE),
                "case {case:?}: expected {operation} to report the absent device, got {actual:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The refusals above are computed from what is stored: the user the pool DOES
// hold is still served by the same operations, and nothing the refusals touched
// moved.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_user_the_pool_holds_is_still_served_and_unmoved() {
    let router = router();
    let fixture = fixture(&router).await;

    // Every unknown-name refusal of both tables, against the pool the stored
    // user lives in.
    for (_, operation, members) in user_scoped_operations(&fixture.user_pool_id) {
        for (_, username) in unknown_usernames() {
            refusal(&router, operation, &naming(&members, &username)).await;
        }
    }
    for (operation, members) in device_scoped_operations(&fixture.user_pool_id, &fixture.device_key)
    {
        for (_, username) in unknown_usernames() {
            refusal(&router, operation, &naming(&members, &username)).await;
        }
    }

    // The stored user is still read, and still owns the device the refusals
    // named, with the remembered status it was given.
    let listed = ok(
        &router,
        REGION,
        "AdminListDevices",
        &json!({ "UserPoolId": fixture.user_pool_id, "Username": fixture.username }),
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
        vec![fixture.device_key.clone()],
        "case \"the stored user's devices after the refusals\": expected its own device alone, \
         got {keys:?}"
    );

    let read = ok(
        &router,
        REGION,
        "AdminGetDevice",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": fixture.username,
            "DeviceKey": fixture.device_key,
        }),
    )
    .await;
    let remembered = read["Device"]["DeviceAttributes"]
        .as_array()
        .unwrap_or_else(|| panic!("a device record carries its attributes, got {read}"))
        .iter()
        .find(|entry| entry["Name"] == json!(REMEMBERED_STATUS_ATTRIBUTE))
        .and_then(|entry| entry["Value"].as_str())
        .map(str::to_string);
    assert_eq!(
        remembered.as_deref(),
        Some(REMEMBERED),
        "case \"the stored device after the refusals\": expected {REMEMBERED:?}, got {read}"
    );

    // And the user still signs in, so none of the refused writes replaced its
    // password or disabled it.
    let (status, payload) = call(
        &router,
        REGION,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "ClientId": fixture.client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": fixture.username, "PASSWORD": PASSWORD },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the stored user after the refusals\": it must still sign in, got {status} with \
         {payload}"
    );
}
