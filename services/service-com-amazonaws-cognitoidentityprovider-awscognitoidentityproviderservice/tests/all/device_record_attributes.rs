// SPDX-License-Identifier: CC0-1.0

//! The record every device read of this service answers with, over the wire.
//!
//! The rule under test: `DeviceType.DeviceAttributes` is "Metadata about a user's
//! device, like name and last-access source IP"
//! (`smithy_query(query="shape",shape="DeviceType")`), so a device record carries
//! the device's own registered attributes AND the device-tracking metadata the
//! service maintains for it: the status of a device the pool holds and the
//! address it was last accessed from, and — for the DEVELOPER-facing read, the
//! administrative one — the `dev:`-namespaced set behind them: the owner the
//! device belongs to, that owner's device ARN, whether the device is remembered,
//! and the SDK it was registered with. Every operation of one surface reports the
//! same record: the admin read and the admin listing one, the self-service read
//! and the self-service listing the other.
//!
//! The rows differ along what the registering request states (a device name or
//! none, the address it was forwarded for or none, an agent naming an SDK or
//! none) and along what the pool does with the device (remember it at once, or
//! ask the user first), and the remembered status is then flipped through
//! `AdminUpdateDeviceStatus`, which the record is the only way to observe.
//!
//! Each table row names the case it asserts.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// A request's SigV4 credential scope is what routes an administrative call to
/// this service; the signature itself is never checked here.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// This service's regional endpoint host, which a signed call is addressed to.
const ENDPOINT_HOST: &str = "cognito-idp.us-east-1.amazonaws.com";

/// The emulator's own address, which a signed-in user's client calls the
/// self-service operations at.
const EMULATOR_HOST: &str = "127.0.0.1:9297";

/// The region this suite's calls are signed for: the region its pools live in,
/// and the one a device ARN names.
const REGION: &str = "us-east-1";

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The `DeviceAttributes` entry a device's registered `DeviceName` is reported
/// under.
const DEVICE_NAME_ATTRIBUTE: &str = "device_name";

/// The device credentials `ConfirmDevice` registers: "a Secure Remote Password
/// (SRP) value that your application generates when you register a user's
/// device" (`smithy_query(query="shape",shape="DeviceSecretVerifierConfigType")`).
fn device_credentials() -> Value {
    json!({
        "PasswordVerifier": "ZGV2aWNlLXBhc3N3b3JkLXZlcmlmaWVy",
        "Salt": "ZGV2aWNlLXNhbHQ",
    })
}

/// One emulator with just this service mounted over a fresh engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.set_request_authentication(false);
    router
}

/// Dispatch `operation` with `body`, carrying `headers` beside the ones every
/// call sends, and return its status and JSON response body.
async fn dispatch_with(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
    signed: bool,
    headers: &[(&str, &str)],
) -> (u16, Value) {
    let host = if signed { ENDPOINT_HOST } else { EMULATOR_HOST };
    let mut request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        );
    if signed {
        request = request.header("authorization", AUTHORIZATION);
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router
        .dispatch(
            request
                .body(Bytes::from(body.to_string()))
                .expect("the request is well formed"),
        )
        .await;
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

/// Dispatch `operation` with `body` and return its status and JSON response body.
async fn dispatch(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
    signed: bool,
) -> (u16, Value) {
    dispatch_with(router, operation, body, signed, &[]).await
}

/// Call the signed `operation`, requiring success, and return its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = dispatch(router, operation, body, true).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// Call the unsigned self-service `operation`, requiring success, and return its
/// response body.
async fn ok_unsigned(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = dispatch(router, operation, body, false).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The pool, app client and user one row runs against.
struct Fixture {
    user_pool_id: String,
    client_id: String,
    username: String,
    /// The user's own id, which is half of the owner a device belongs to.
    sub: String,
}

/// Create a pool that remembers devices — `DeviceOnlyRememberedOnUserPrompt`
/// decides whether the user is asked first — an app client that allows the
/// password sign-in, and one confirmed user.
async fn fixture(router: &MultiServiceRouter, prompt_the_user: bool) -> Fixture {
    let pool = ok(
        router,
        "CreateUserPool",
        &json!({
            "PoolName": "device-record-pool",
            "DeviceConfiguration": { "DeviceOnlyRememberedOnUserPrompt": prompt_the_user },
        }),
    )
    .await;
    let user_pool_id = pool["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string();
    let created = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "device-record-client",
            "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    )
    .await;
    let client_id = created["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted client id")
        .to_string();
    let username = "alice".to_string();
    ok(
        router,
        "AdminCreateUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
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
    let read = ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    let sub = read["UserAttributes"]
        .as_array()
        .expect("the user's attributes")
        .iter()
        .find(|attribute| attribute["Name"] == "sub")
        .and_then(|attribute| attribute["Value"].as_str())
        .expect("the user's own id")
        .to_string();
    Fixture {
        user_pool_id,
        client_id,
        username,
        sub,
    }
}

/// Sign the fixture's user in and answer the minted `DeviceKey` and the access
/// token the self-service calls present.
async fn sign_in(router: &MultiServiceRouter, fixture: &Fixture) -> (String, String) {
    sign_in_from(router, fixture, None, "127.0.0.1").await
}

/// Sign the fixture's user in from `address`, presenting `device_key` when the
/// client already holds one, and answer the device key the sign-in reported —
/// the presented one, when it presented one — and the access token it issued.
async fn sign_in_from(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    device_key: Option<&str>,
    address: &str,
) -> (String, String) {
    let mut parameters = Map::new();
    parameters.insert("USERNAME".to_string(), json!(fixture.username));
    parameters.insert("PASSWORD".to_string(), json!(GOOD_PASSWORD));
    if let Some(device_key) = device_key {
        parameters.insert("DEVICE_KEY".to_string(), json!(device_key));
    }
    let (status, payload) = dispatch_with(
        router,
        "InitiateAuth",
        &json!({
            "ClientId": fixture.client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": Value::Object(parameters),
        }),
        false,
        &[("x-forwarded-for", address)],
    )
    .await;
    assert_eq!(
        status, 200,
        "InitiateAuth must succeed, got {status} with {payload}"
    );
    let result = &payload["AuthenticationResult"];
    let minted = match device_key {
        Some(device_key) => device_key.to_string(),
        None => result["NewDeviceMetadata"]["DeviceKey"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "a sign-in on a pool that remembers devices mints a device key, got {payload}"
                )
            })
            .to_string(),
    };
    let access_token = result["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a completed sign-in issues an access token, got {payload}"))
        .to_string();
    (minted, access_token)
}

/// The `DeviceAttributes` of one device record, as `[(name, value)]` in the order
/// the record served them.
fn attributes_of(device: &Value, case: &str) -> Vec<(String, String)> {
    device["DeviceAttributes"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: DeviceAttributes must be a list, got {device}"))
        .iter()
        .map(|attribute| {
            (
                attribute["Name"].as_str().unwrap_or_default().to_string(),
                attribute["Value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// The device-tracking metadata a record of `device_key` carries for the owner
/// built from `fixture`, with `remembered_status` and the registering request's
/// `address` and `sdk`.
///
/// `developer_view` decides whether the `dev:`-namespaced entries are part of
/// it: they are the pool developer's view of the device, which the administrative
/// reader answers and the self-service reader does not.
fn tracking_metadata(
    fixture: &Fixture,
    device_key: &str,
    address: &str,
    sdk: &str,
    remembered_status: &str,
    developer_view: bool,
) -> Vec<(String, String)> {
    let owner = format!("{}.{}", fixture.sub, fixture.user_pool_id);
    let arn = format!(
        "arn:aws:cognito-idp:{REGION}:{}:owner/{owner}/device/{device_key}",
        engine::emulator_account_id()
    );
    let mut metadata: Vec<(String, String)> = vec![
        ("device_status".to_string(), "valid".to_string()),
        ("last_ip_used".to_string(), address.to_string()),
    ];
    if developer_view {
        metadata.extend([
            ("dev:device_owner".to_string(), owner),
            ("dev:device_arn".to_string(), arn),
            (
                "dev:device_remembered_status".to_string(),
                remembered_status.to_string(),
            ),
            ("dev:device_sdk".to_string(), sdk.to_string()),
        ]);
    }
    metadata
}

/// One row: what the registering request states, what the pool does with the
/// device, and what the record must then report.
struct Row {
    case: &'static str,
    /// `DeviceOnlyRememberedOnUserPrompt`: whether the pool asks the user before
    /// remembering the device.
    prompt_the_user: bool,
    /// The `DeviceName` the confirming request registers, when it registers one.
    device_name: Option<&'static str>,
    /// The `X-Forwarded-For` the confirming request states, when it states one.
    forwarded_for: Option<&'static str>,
    /// The `User-Agent` the confirming request sends, when it sends one.
    user_agent: Option<&'static str>,
    /// The address the record must report as `last_ip_used`.
    address: &'static str,
    /// The SDK the record must report as `dev:device_sdk`.
    sdk: &'static str,
    /// The `dev:device_remembered_status` the record must report right after the
    /// device is confirmed.
    remembered_status: &'static str,
}

/// The rows differ along the device name (named, unnamed), the address the
/// request was made from (one address, a chain, an IPv6 address, none at all, a
/// value naming none), the agent (an AWS SDK product, an agent naming none,
/// none at all) and what the pool does with the device (remember it at once, ask
/// the user first).
const ROWS: &[Row] = &[
    Row {
        case: "a named device, one stated address, an SDK agent, remembered at once",
        prompt_the_user: false,
        device_name: Some("Alice's laptop"),
        forwarded_for: Some("203.0.113.7"),
        user_agent: Some("aws-sdk-android/2.73.0"),
        address: "203.0.113.7",
        sdk: "aws-sdk-android-2.73.0",
        remembered_status: "remembered",
    },
    Row {
        case: "an unnamed device, a forwarded chain, an agent naming no SDK, the user asked first",
        prompt_the_user: true,
        device_name: None,
        forwarded_for: Some("198.51.100.4, 203.0.113.9"),
        user_agent: Some("Boto3/1.34.0 md/Botocore#1.34.0 lang/python#3.11.4"),
        address: "198.51.100.4",
        sdk: "aws-sdk-unknown-unknown",
        remembered_status: "not_remembered",
    },
    Row {
        case: "an IPv6 address and an SDK agent behind other products",
        prompt_the_user: false,
        device_name: Some("Alice's phone"),
        forwarded_for: Some("2001:db8::1"),
        user_agent: Some("md/Botocore#1.34.0 aws-sdk-js/3.600.0"),
        address: "2001:db8::1",
        sdk: "aws-sdk-js-3.600.0",
        remembered_status: "remembered",
    },
    Row {
        case: "a request stating no hop and sending no agent",
        prompt_the_user: false,
        device_name: Some("Alice's watch"),
        forwarded_for: None,
        user_agent: None,
        address: "127.0.0.1",
        sdk: "aws-sdk-unknown-unknown",
        remembered_status: "remembered",
    },
    Row {
        case: "a stated value naming no address at all",
        prompt_the_user: true,
        device_name: None,
        forwarded_for: Some("not-an-address"),
        user_agent: Some("aws-sdk-java/2.25.0"),
        address: "127.0.0.1",
        sdk: "aws-sdk-java-2.25.0",
        remembered_status: "not_remembered",
    },
];

/// Every device read reports the device's own registered attributes beside the
/// device-tracking metadata the service maintains for it, and every one of them
/// reports the same record.
#[tokio::test]
async fn every_device_read_reports_the_devices_tracking_metadata() {
    for row in ROWS {
        let router = router();
        let fixture = fixture(&router, row.prompt_the_user).await;
        let (device_key, access_token) = sign_in(&router, &fixture).await;

        let mut confirm = Map::new();
        confirm.insert("AccessToken".to_string(), json!(access_token));
        confirm.insert("DeviceKey".to_string(), json!(device_key));
        confirm.insert(
            "DeviceSecretVerifierConfig".to_string(),
            device_credentials(),
        );
        if let Some(device_name) = row.device_name {
            confirm.insert("DeviceName".to_string(), json!(device_name));
        }
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if let Some(forwarded_for) = row.forwarded_for {
            headers.push(("x-forwarded-for", forwarded_for));
        }
        if let Some(user_agent) = row.user_agent {
            headers.push(("user-agent", user_agent));
        }
        let (status, payload) = dispatch_with(
            &router,
            "ConfirmDevice",
            &Value::Object(confirm),
            false,
            &headers,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: ConfirmDevice must succeed, got {status} with {payload}",
            row.case
        );

        // What every reader of this device must answer: the registered name
        // first, when one was registered, then the device's own tracking
        // metadata, and — for the administrative reader alone — the pool
        // developer's view of the device behind it.
        for (reader, developer_view, device) in read_back(
            &router,
            &fixture,
            &device_key,
            &access_token,
            row.remembered_status == "remembered",
        )
        .await
        {
            let mut expected: Vec<(String, String)> = row
                .device_name
                .map(|name| (DEVICE_NAME_ATTRIBUTE.to_string(), name.to_string()))
                .into_iter()
                .collect();
            expected.extend(tracking_metadata(
                &fixture,
                &device_key,
                row.address,
                row.sdk,
                row.remembered_status,
                developer_view,
            ));
            let actual = attributes_of(&device, row.case);
            assert_eq!(
                actual, expected,
                "case {:?}: {reader} must report the device record {expected:?}, got {actual:?}",
                row.case
            );
        }
    }
}

/// The record one device reads back as through every operation that reports it,
/// paired with the operation's name and whether it is the pool developer's own
/// reader — the administrative surface, whose record carries the
/// `dev:`-namespaced entries.
///
/// The admin surface reports a registered device whatever its remembered status;
/// the self-service surface answers for a REMEMBERED device alone, so a device
/// the user has not been asked about yet is reported by the admin readers only,
/// which is asserted here rather than assumed.
async fn read_back(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    device_key: &str,
    access_token: &str,
    remembered: bool,
) -> Vec<(&'static str, bool, Value)> {
    let admin_read = ok(
        router,
        "AdminGetDevice",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": fixture.username,
            "DeviceKey": device_key,
        }),
    )
    .await;
    let admin_listing = ok(
        router,
        "AdminListDevices",
        &json!({ "UserPoolId": fixture.user_pool_id, "Username": fixture.username }),
    )
    .await;
    let listing = ok_unsigned(router, "ListDevices", &json!({ "AccessToken": access_token })).await;
    let mut read: Vec<(&'static str, bool, Value)> = vec![
        ("AdminGetDevice", true, admin_read["Device"].clone()),
        ("AdminListDevices", true, entry(&admin_listing, device_key)),
    ];
    let (status, payload) = dispatch(
        router,
        "GetDevice",
        &json!({ "AccessToken": access_token, "DeviceKey": device_key }),
        false,
    )
    .await;
    if remembered {
        assert_eq!(
            status, 200,
            "GetDevice must report a remembered device, got {status} with {payload}"
        );
        read.push(("GetDevice", false, payload["Device"].clone()));
        read.push(("ListDevices", false, entry(&listing, device_key)));
    } else {
        assert_ne!(
            status, 200,
            "GetDevice answers for a remembered device alone, got {payload}"
        );
        assert!(
            found(&listing, device_key).is_none(),
            "ListDevices reports the remembered devices alone, got {listing}"
        );
    }
    read
}

/// The entry of a listing naming `device_key`, or `None` for a listing that does
/// not report it.
fn found(payload: &Value, device_key: &str) -> Option<Value> {
    payload["Devices"]
        .as_array()
        .unwrap_or_else(|| panic!("a listing must carry Devices, got {payload}"))
        .iter()
        .find(|entry| entry["DeviceKey"] == json!(device_key))
        .cloned()
}

/// The entry of a listing naming `device_key`.
fn entry(payload: &Value, device_key: &str) -> Value {
    found(payload, device_key)
        .unwrap_or_else(|| panic!("the listing must report {device_key}, got {payload}"))
}

/// The remembered status the record reports is the one the last update of the
/// device's status wrote, which is the only way a client can observe that
/// update's effect.
#[tokio::test]
async fn the_record_reports_the_status_the_last_update_wrote() {
    // The rows differ along the status asked for and the status the device
    // already carried, including an update that asks for the status it holds.
    // `DeviceRememberedStatusType`'s two values are the only ones there are
    // (`smithy_query(query="shape",shape="DeviceRememberedStatusType")`).
    let rows: [(&str, &str, &str); 4] = [
        ("forgetting a remembered device", "not_remembered", "not_remembered"),
        ("remembering it again", "remembered", "remembered"),
        ("asking for the status it already holds", "remembered", "remembered"),
        ("forgetting it once more", "not_remembered", "not_remembered"),
    ];

    let router = router();
    let fixture = fixture(&router, false).await;
    let (device_key, access_token) = sign_in(&router, &fixture).await;
    ok_unsigned(
        &router,
        "ConfirmDevice",
        &json!({
            "AccessToken": access_token,
            "DeviceKey": device_key,
            "DeviceSecretVerifierConfig": device_credentials(),
            "DeviceName": "Alice's laptop",
        }),
    )
    .await;

    // A device the pool remembered at once reports exactly that, before any
    // update asks for anything else.
    let read = ok(
        &router,
        "AdminGetDevice",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": fixture.username,
            "DeviceKey": device_key,
        }),
    )
    .await;
    let status_of = |device: &Value, case: &str| -> String {
        attributes_of(device, case)
            .into_iter()
            .find(|(name, _)| name == "dev:device_remembered_status")
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("case {case:?}: the record must report the remembered status, got {device}"))
    };
    let reported = status_of(&read["Device"], "a device the pool remembered at once");
    assert_eq!(
        reported, "remembered",
        "case \"a device the pool remembered at once\": expected \"remembered\", got \
         {reported:?}"
    );

    for (case, asked_for, expected) in rows {
        ok(
            &router,
            "AdminUpdateDeviceStatus",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": fixture.username,
                "DeviceKey": device_key,
                "DeviceRememberedStatus": asked_for,
            }),
        )
        .await;
        let read = ok(
            &router,
            "AdminGetDevice",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": fixture.username,
                "DeviceKey": device_key,
            }),
        )
        .await;
        let reported = status_of(&read["Device"], case);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the record to report {expected:?}, got {reported:?}"
        );
        // The rest of the record is untouched by the update: the entries the
        // device was registered with still read back as they were.
        let actual = attributes_of(&read["Device"], case);
        let mut expected_record = vec![(
            DEVICE_NAME_ATTRIBUTE.to_string(),
            "Alice's laptop".to_string(),
        )];
        expected_record.extend(tracking_metadata(
            &fixture,
            &device_key,
            "127.0.0.1",
            "aws-sdk-unknown-unknown",
            expected,
            true,
        ));
        assert_eq!(
            actual, expected_record,
            "case {case:?}: expected the record {expected_record:?}, got {actual:?}"
        );
    }
}

/// The address a device reports is the one it was LAST accessed from: a sign-in
/// that presents the device's own key is an access from the request that made it,
/// which the record reports from then on.
#[tokio::test]
async fn the_record_reports_the_address_the_device_was_last_accessed_from() {
    let router = router();
    // The user is asked before the device is remembered and never answers, so the
    // confirmed device is not one the pool asks to authenticate itself: each
    // access below completes its sign-in rather than owing the device's own
    // exchange.
    let fixture = fixture(&router, true).await;
    let (device_key, access_token) = sign_in_from(&router, &fixture, None, "198.51.100.4").await;
    let (status, payload) = dispatch_with(
        &router,
        "ConfirmDevice",
        &json!({
            "AccessToken": access_token,
            "DeviceKey": device_key,
            "DeviceSecretVerifierConfig": device_credentials(),
            "DeviceName": "Alice's laptop",
        }),
        false,
        &[("x-forwarded-for", "203.0.113.7")],
    )
    .await;
    assert_eq!(
        status, 200,
        "ConfirmDevice must succeed, got {status} with {payload}"
    );

    // The rows differ along the address the next access is made from, including
    // one made from the address the device already carried.
    for (case, address) in [
        ("the registering request's own address", "203.0.113.7"),
        ("an access from another address", "192.0.2.19"),
        ("an access from an IPv6 address", "2001:db8::1"),
    ] {
        sign_in_from(&router, &fixture, Some(&device_key), address).await;
        let read = ok(
            &router,
            "AdminGetDevice",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": fixture.username,
                "DeviceKey": device_key,
            }),
        )
        .await;
        let reported = attributes_of(&read["Device"], case)
            .into_iter()
            .find(|(name, _)| name == "last_ip_used")
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("case {case:?}: the record must report an address, got {read}"));
        assert_eq!(
            reported, address,
            "case {case:?}: expected the record to report {address:?}, got {reported:?}"
        );
    }
}
