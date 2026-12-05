// SPDX-License-Identifier: CC0-1.0

//! Device tracking and the Region a user pool's writes are served in, over the
//! wire through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rules under test:
//!
//! * every device operation is served only by a pool that TRACKS devices — "when
//!   you provide a value for any property of `DeviceConfiguration`, you activate
//!   the device remembering for the user pool"
//!   (`smithy_query(query="doc",shape="UserPoolType",member="DeviceConfiguration")`)
//!   — so on a pool that activated none each is refused for the pool's
//!   configuration rather than answered an empty result;
//! * the credentials a device registers are values of the Secure Remote Password
//!   group the device exchange runs over, read from their big-endian spelling as
//!   SIGNED numbers, so a password verifier spelled as a negative number is
//!   refused where it is registered;
//! * a pool that tracks devices asks the device a sign-in presents to
//!   authenticate ITSELF — `DEVICE_SRP_AUTH`, then `DEVICE_PASSWORD_VERIFIER` —
//!   whether or not the pool asks for a second factor, and the claim answering
//!   that second leg is checked against the exchange whose `SECRET_BLOCK` it
//!   echoes, which belongs to the sign-in of ONE pool's app client;
//! * a Region holding only a SECONDARY replica of a pool serves none of that
//!   pool's own token grants: "the primary replica supports all end user and
//!   administrator operations", while a secondary one supports only a limited set
//!   (`smithy_query(query="doc",shape="UserPoolReplicaType",member="Role")`).
//!
//! Each table row names the case it asserts and every assertion reports the value
//! the call actually answered. The rows differ along what the rule generalises
//! over: the device operation asked for and the first byte of the registered
//! verifier. Which Region serves a write of a USER's own state is the rule
//! [`super::device_and_credential_write_scope`] measures.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// A request's SigV4 credential scope names the Region it was addressed to; the
/// signature itself is never checked here.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/cognito-idp/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The user every fixture signs in as.
const USERNAME: &str = "ada";

/// The Region every fixture creates its pool in.
const PRIMARY_REGION: &str = "us-east-1";

/// One emulator with just this service mounted.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(engine));
    router.set_request_authentication(false);
    router
}

/// Call `operation` in `region` with `body`, and return its status and JSON body.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cognito-idp.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header("authorization", authorization(region))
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

/// [`call_in`] in the Region every fixture's pool lives in.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call_in(router, PRIMARY_REGION, operation, body).await
}

/// Call `operation` in the pool's own Region, requiring success, and return its
/// body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The `__type` of an error body, which is the wire error code.
fn error_code(payload: &Value) -> &str {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
}

/// The `message` member of an error body.
fn error_message(payload: &Value) -> &str {
    payload
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// A pool with one app client and one confirmed user holding a permanent
/// password: its id, its client id and the access token of a completed sign-in.
struct Fixture {
    user_pool_id: String,
    client_id: String,
    access_token: String,
    /// The device the sign-in came from, for a pool that tracks devices.
    device_key: Option<String>,
}

/// The device configuration of a pool that tracks devices and leaves the
/// remembering to the user's own prompt.
fn tracks_devices() -> Value {
    json!({ "DeviceOnlyRememberedOnUserPrompt": true })
}

/// The device configuration of a pool that asks a remembered device to
/// AUTHENTICATE itself, and remembers a device as soon as it is confirmed:
/// `ChallengeRequiredOnNewDevice` is "when true, a remembered device can sign in
/// with device authentication instead of SMS and time-based one-time password
/// (TOTP) factors for multi-factor authentication (MFA)" (this service's model).
fn asks_for_device_authentication() -> Value {
    json!({
        "ChallengeRequiredOnNewDevice": true,
        "DeviceOnlyRememberedOnUserPrompt": false,
    })
}

/// Create the pool, its app client and its user, and sign that user in.
async fn fixture(
    router: &MultiServiceRouter,
    pool_name: &str,
    device_configuration: Option<Value>,
) -> Fixture {
    let mut body = Map::new();
    body.insert("PoolName".to_string(), json!(pool_name));
    if let Some(configuration) = device_configuration {
        body.insert("DeviceConfiguration".to_string(), configuration);
    }
    let created = ok(router, "CreateUserPool", &Value::Object(body)).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "device-client",
            "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {client}"))
        .to_string();
    ok(
        router,
        "AdminCreateUser",
        &json!({ "UserPoolId": user_pool_id, "Username": USERNAME }),
    )
    .await;
    ok(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    let signed_in = ok(
        router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    let result = &signed_in["AuthenticationResult"];
    Fixture {
        user_pool_id,
        client_id,
        access_token: result["AccessToken"]
            .as_str()
            .unwrap_or_else(|| panic!("a completed sign-in issues an access token, got {signed_in}"))
            .to_string(),
        device_key: result["NewDeviceMetadata"]["DeviceKey"]
            .as_str()
            .map(str::to_string),
    }
}

/// The refusal every device operation of this service owes on a pool that
/// activated no device remembering.
const DEVICE_TRACKING_OFF: (&str, &str) = (
    "InvalidUserPoolConfigurationException",
    "Device tracking not currently enabled for this pool.",
);

#[tokio::test]
async fn a_device_operation_is_served_only_where_the_pool_tracks_devices() {
    let router = router();
    let off = fixture(&router, "device-tracking-off", None).await;
    let on = fixture(&router, "device-tracking-on", Some(tracks_devices())).await;
    let device_key = on
        .device_key
        .clone()
        .unwrap_or_else(|| panic!("a pool that tracks devices mints one for a sign-in"));

    // The rows differ along the device operation asked for: the self-service
    // listing and read, and the administrative listing and read. Each is asked of
    // a pool that tracks no device and of one that does.
    let rows: [(&str, &str, Value, Value); 2] = [
        (
            "the self-service listing",
            "ListDevices",
            json!({ "AccessToken": off.access_token }),
            json!({ "AccessToken": on.access_token }),
        ),
        (
            "the administrative listing",
            "AdminListDevices",
            json!({ "UserPoolId": off.user_pool_id, "Username": USERNAME }),
            json!({ "UserPoolId": on.user_pool_id, "Username": USERNAME }),
        ),
    ];
    for (case, operation, untracked, tracked) in rows {
        let (status, payload) = call(&router, operation, &untracked).await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (400, DEVICE_TRACKING_OFF.0, DEVICE_TRACKING_OFF.1),
            "case {case:?}: a pool that tracks no device serves none of them, got {status} with \
             {payload}"
        );
        assert!(
            payload.get("Devices").is_none(),
            "case {case:?}: a refused listing answers no devices at all, got {payload}"
        );
        let served = ok(&router, operation, &tracked).await;
        assert!(
            served["Devices"].is_array(),
            "case {case:?}: a pool that tracks devices serves the listing, got {served}"
        );
    }

    // The same rule holds for the device-KEYED reads, which resolve their device
    // within the user.
    let (status, payload) = call(
        &router,
        "GetDevice",
        &json!({ "AccessToken": off.access_token, "DeviceKey": device_key }),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload)),
        (400, DEVICE_TRACKING_OFF.0),
        "a device read on an untracked pool is refused for its configuration, got {status} with \
         {payload}"
    );
}

/// One row of the verifier table: the first byte of the password verifier a
/// confirmation registers, and whether that value is one of the group.
struct VerifierRow {
    case: &'static str,
    /// The bytes the registered base64 decodes to.
    verifier: &'static [u8],
    registered: bool,
}

/// The rows differ along the FIRST byte of the registered verifier, which is what
/// decides the sign of the number it spells: the top bit clear in several
/// positions of the range, the top bit set at its lowest value, in the middle and
/// at its highest.
const VERIFIER_ROWS: &[VerifierRow] = &[
    VerifierRow {
        case: "a value whose first byte is zero, as a padded value of the group is",
        verifier: &[0x00, 0x9c, 0x01],
        registered: true,
    },
    VerifierRow {
        case: "a value whose first byte is the highest with the top bit clear",
        verifier: &[0x7f, 0xff, 0x02],
        registered: true,
    },
    VerifierRow {
        case: "a value whose first byte is the lowest with the top bit set",
        verifier: &[0x80, 0x00, 0x03],
        registered: false,
    },
    VerifierRow {
        case: "a value whose first byte has the top bit set in the middle of the range",
        verifier: &[0x9c, 0x5a, 0x04],
        registered: false,
    },
    VerifierRow {
        case: "a value whose first byte is the highest of all",
        verifier: &[0xff, 0xff, 0x05],
        registered: false,
    },
];

#[tokio::test]
async fn a_device_verifier_spelled_as_a_negative_number_is_not_registered() {
    use base64::Engine as _;
    let standard = base64::engine::general_purpose::STANDARD;

    for (index, row) in VERIFIER_ROWS.iter().enumerate() {
        let router = router();
        let fixture = fixture(
            &router,
            &format!("verifier-pool-{index}"),
            Some(tracks_devices()),
        )
        .await;
        let device_key = fixture
            .device_key
            .clone()
            .unwrap_or_else(|| panic!("case {:?}: a sign-in mints a device", row.case));
        let (status, payload) = call(
            &router,
            "ConfirmDevice",
            &json!({
                "AccessToken": fixture.access_token,
                "DeviceKey": device_key,
                "DeviceName": "ada's phone",
                "DeviceSecretVerifierConfig": {
                    "PasswordVerifier": standard.encode(row.verifier),
                    "Salt": standard.encode([0x00, 0x01, 0x02]),
                },
            }),
        )
        .await;
        let case = row.case;
        if row.registered {
            assert_eq!(
                status, 200,
                "case {case:?}: a value of the group is registered, got {status} with {payload}"
            );
            assert_eq!(
                payload["UserConfirmationNecessary"].as_bool(),
                Some(true),
                "case {case:?}: a pool that remembers on the user's prompt asks for it, got \
                 {payload}"
            );
        } else {
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (
                    400,
                    "InvalidParameterException",
                    "Invalid device credentials given, invalid password verifier"
                ),
                "case {case:?}: a negative verifier is refused, got {status} with {payload}"
            );
            // The refusal registered nothing: the device is still unconfirmed, so
            // the administrative read does not hold it.
            let (read_status, read) = call(
                &router,
                "AdminGetDevice",
                &json!({
                    "UserPoolId": fixture.user_pool_id,
                    "Username": USERNAME,
                    "DeviceKey": device_key,
                }),
            )
            .await;
            assert_eq!(
                (read_status, error_code(&read)),
                (400, "ResourceNotFoundException"),
                "case {case:?}: a refused confirmation registers no device, got {read_status} \
                 with {read}"
            );
        }
    }
}

#[tokio::test]
async fn a_registered_device_answers_its_claim_without_a_session() {
    use base64::Engine as _;
    let standard = base64::engine::general_purpose::STANDARD;
    let router = router();
    // A SECOND pool, created before the one under test so the helper is reachable
    // by name: its app client stands for an app client of another pool, which
    // answers no exchange of this one.
    let other_pool = fixture(
        &router,
        "device-proof-other-pool",
        Some(asks_for_device_authentication()),
    )
    .await;
    // The pool asks for NO second factor at all: what asks the device for its own
    // proof is the pool's device configuration, and a device this pool remembers
    // as soon as it is confirmed is one it can ask.
    let fixture = fixture(
        &router,
        "device-proof-pool",
        Some(asks_for_device_authentication()),
    )
    .await;
    let device_key = fixture
        .device_key
        .clone()
        .unwrap_or_else(|| panic!("a sign-in mints a device"));
    ok(
        &router,
        "ConfirmDevice",
        &json!({
            "AccessToken": fixture.access_token,
            "DeviceKey": device_key,
            "DeviceName": "ada's phone",
            "DeviceSecretVerifierConfig": {
                "PasswordVerifier": standard.encode([0x00, 0x7a, 0x3b, 0x11]),
                "Salt": standard.encode([0x00, 0x11, 0x22]),
            },
        }),
    )
    .await;

    // The sign-in does NOT complete on the key: the device owes its own exchange.
    let started = ok(
        &router,
        "InitiateAuth",
        &json!({
            "ClientId": fixture.client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": {
                "USERNAME": USERNAME,
                "PASSWORD": GOOD_PASSWORD,
                "DEVICE_KEY": device_key,
            },
        }),
    )
    .await;
    assert_eq!(
        (
            started["ChallengeName"].as_str(),
            started["ChallengeParameters"]["DEVICE_KEY"].as_str()
        ),
        (Some("DEVICE_SRP_AUTH"), Some(device_key.as_str())),
        "a sign-in from a registered device owes the device's own exchange, got {started}"
    );
    assert!(
        started.get("AuthenticationResult").is_none(),
        "the key alone signs nobody in, got {started}"
    );

    // The exchange's first leg is answered on the session the sign-in has been
    // on; the challenge it serves carries its continuation in the challenge
    // parameters instead, so the CLAIM is answered with no session at all.
    let served = ok(
        &router,
        "RespondToAuthChallenge",
        &json!({
            "ClientId": fixture.client_id,
            "ChallengeName": "DEVICE_SRP_AUTH",
            "Session": started["Session"].as_str().unwrap_or_default(),
            "ChallengeResponses": {
                "USERNAME": USERNAME,
                "DEVICE_KEY": device_key,
                "SRP_A": "3c",
            },
        }),
    )
    .await;
    assert_eq!(
        served["ChallengeName"].as_str(),
        Some("DEVICE_PASSWORD_VERIFIER"),
        "the device's public value is answered with the claim challenge, got {served}"
    );
    for parameter in ["SRP_B", "SALT", "SECRET_BLOCK"] {
        assert!(
            served["ChallengeParameters"][parameter]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "the served challenge carries {parameter}, got {served}"
        );
    }

    assert!(
        served.get("Session").is_none(),
        "the claim challenge hands out no session of its own, got {served}"
    );

    // A claim that proves no device password mints no tokens — answered with no
    // session, which the block it echoes stands in for.
    let (status, payload) = call(
        &router,
        "RespondToAuthChallenge",
        &json!({
            "ClientId": fixture.client_id,
            "ChallengeName": "DEVICE_PASSWORD_VERIFIER",
            "ChallengeResponses": {
                "USERNAME": USERNAME,
                "DEVICE_KEY": device_key,
                "PASSWORD_CLAIM_SECRET_BLOCK":
                    served["ChallengeParameters"]["SECRET_BLOCK"].as_str().unwrap_or_default(),
                "PASSWORD_CLAIM_SIGNATURE": "bm90LWEtY2xhaW0=",
                "TIMESTAMP": "Mon Jan 1 00:00:00 UTC 2024",
            },
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload)),
        (400, "NotAuthorizedException"),
        "a claim that proves nothing is refused, got {status} with {payload}"
    );

    // The exchange belongs to the sign-in of ITS OWN pool and app client: a
    // response that echoes the same served block through another pool's app
    // client answers it for nobody, so no sign-in is completed there.
    let (status, payload) = call(
        &router,
        "RespondToAuthChallenge",
        &json!({
            "ClientId": other_pool.client_id,
            "ChallengeName": "DEVICE_PASSWORD_VERIFIER",
            "ChallengeResponses": {
                "USERNAME": USERNAME,
                "DEVICE_KEY": device_key,
                "PASSWORD_CLAIM_SECRET_BLOCK":
                    served["ChallengeParameters"]["SECRET_BLOCK"].as_str().unwrap_or_default(),
                "PASSWORD_CLAIM_SIGNATURE": "bm90LWEtY2xhaW0=",
                "TIMESTAMP": "Mon Jan 1 00:00:00 UTC 2024",
            },
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload)),
        (400, "NotAuthorizedException"),
        "another pool's app client answers no exchange of this one, got {status} with {payload}"
    );
    assert!(
        payload.get("AuthenticationResult").is_none(),
        "a refused claim mints no token in another pool, got {payload}"
    );
}

/// The Region a replica is added to, and the configuration a pool needs to be
/// replicated at all: "a user pool with multi-Region replication requires a
/// customer-managed key", which this suite names without creating one, exactly as
/// [`super::device_and_credential_write_scope`] does.
const REPLICA_REGION: &str = "eu-west-1";
const MULTI_REGION_KEY_ARN: &str = "arn:aws:kms:us-east-1:123456789012:key/multi-region-example";

/// The sentence an operation the Region a request reached does not serve is
/// refused with: entirely fixed text for this error class.
const NOT_ENABLED_IN_REGION: (&str, &str) = (
    "OperationNotEnabledException",
    "This operation is not enabled in this region for this User Pool",
);

#[tokio::test]
async fn a_replica_region_serves_no_machine_to_machine_grant_of_the_pool() {
    let router = router();
    let created = ok(
        &router,
        "CreateUserPool",
        &json!({
            "PoolName": "client-grant-pool",
            "UserPoolTier": "ESSENTIALS",
            "KeyConfiguration": {
                "KeyType": "CUSTOMER_MANAGED_KEY",
                "KmsKeyArn": MULTI_REGION_KEY_ARN,
            },
        }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    // "To use this operation, you must configure the app client with a client
    // secret and enable the `ALLOW_CLIENT_TOKEN_AUTH` authentication flow", which
    // is the only flow such a client carries.
    let client = ok(
        &router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "machine-client",
            "GenerateSecret": true,
            "ExplicitAuthFlows": ["ALLOW_CLIENT_TOKEN_AUTH"],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {client}"))
        .to_string();
    let secret = client["UserPoolClient"]["ClientSecret"]
        .as_str()
        .unwrap_or_else(|| panic!("the app client holds a secret, got {client}"))
        .to_string();
    ok(
        &router,
        "CreateUserPoolReplica",
        &json!({ "UserPoolId": user_pool_id, "RegionName": REPLICA_REGION }),
    )
    .await;

    let grant = json!({ "ClientId": client_id, "Secret": secret });
    let (status, payload) = call_in(&router, REPLICA_REGION, "GetClientToken", &grant).await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (400, NOT_ENABLED_IN_REGION.0, NOT_ENABLED_IN_REGION.1),
        "the replica Region mints no token of the pool's app client, got {status} with {payload}"
    );
    assert!(
        payload.get("ClientAuthenticationResult").is_none(),
        "a refused grant answers no token at all, got {payload}"
    );
    // The pool's OWN Region serves the same grant.
    let served = ok(&router, "GetClientToken", &grant).await;
    assert!(
        served["ClientAuthenticationResult"]["AccessToken"]
            .as_str()
            .is_some_and(|token| !token.is_empty()),
        "the pool's own Region mints the token, got {served}"
    );
}

