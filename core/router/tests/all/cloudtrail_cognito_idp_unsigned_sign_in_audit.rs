// SPDX-License-Identifier: CC0-1.0

//! An Amazon Cognito user-pool sign-in in CloudTrail event history: the Region a record of
//! an UNSIGNED call is filed in, and what its `requestParameters` carry.
//!
//! RULE: a service records every management call it serves in the Region of the resource the
//! call addressed — a user-pool call addresses one pool, whose own id names its Region — so
//! an operation the model serves without a signature (`@optionalAuth`, which is how a client
//! signs a user in) is reported by `cloudtrail:LookupEvents` in that same Region beside the
//! signed administrative calls on the same pool, and never in some other Region. In the
//! record of such a call, the members carrying CREDENTIAL material are present with
//! CloudTrail's fixed redaction literal in place of their value, while every member that only
//! IDENTIFIES what the call addressed — the app client's id, the auth flow, the pool id — is
//! recorded verbatim. That is what lets a SIEM poll find a sign-in at all, and then assert no
//! password or token ever reached the audit log.
//!
//! Only a cross-service suite can pin this: the records are written by the service that
//! SERVES the calls (Amazon Cognito user pools, awsJson1_1) and read back through
//! `cloudtrail:LookupEvents` (awsJson1_1) — two services over ONE engine, as
//! `core/router/src/lib.rs` mounts them. `cognito_idp_management_events.rs` covers the three
//! outcomes of a SIGNED administrative read; what this suite adds is the unsigned half of the
//! same API, the Region its records are filed in, and the member-by-member content of a
//! sign-in record.
//!
//! The rows span what the rule generalises over rather than the one call that motivated it:
//! the Region the pool lives in (one that is not this service's fallback Region, and the
//! fallback Region itself), whether the serving request carried a SigV4 credential scope at
//! all (an unsigned sign-in and sign-up beside signed administration), which unsigned
//! operation served the call (`InitiateAuth`, whose secret-bearing member is a map, and
//! `SignUp`, whose secret-bearing members are a scalar password and the user's own name),
//! and whether the pool the call names is one this service HOLDS (a record's Region comes
//! from the stored pool, never from the text of an identifier the request chose).

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A Region that is NOT the Region this service falls back to when a request names none, so
/// a record filed in the fallback Region cannot pass for a record filed in the pool's own.
const POOL_REGION: &str = "us-west-2";

/// The fallback Region itself (`crate::state::DEFAULT_REGION` of the serving crate), as a
/// second row: a pool really living there must be audited there too.
const FALLBACK_REGION: &str = "us-east-1";

/// The account every emulated resource belongs to (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The `eventSource` CloudTrail stamps on a management event of Amazon Cognito user pools.
const EVENT_SOURCE: &str = "cognito-idp.amazonaws.com";

/// The literal CloudTrail stores in place of a member whose value it withholds
/// (`service_common::management_events::HIDDEN_SENSITIVE_VALUE`).
const REDACTED: &str = "HIDDEN_DUE_TO_SECURITY_REASONS";

/// The auth flow the sign-in below runs, recorded verbatim.
const AUTH_FLOW: &str = "USER_PASSWORD_AUTH";

/// How wide a window the lookups ask for, in seconds either side of the call. Generous on
/// purpose: the window exercises `StartTime` / `EndTime` and times nothing, so nothing here
/// depends on how fast the host runs.
const LOOKUP_WINDOW_SECONDS: i64 = 3_600;

/// The two services this audit question runs through, over ONE shared engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signing is not the subject here, so signatures are not verified; what matters is
    // whether a request carries a credential SCOPE, because that is the only thing naming
    // the Region of a signed call.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` whose credential scope names `service` and `region` — what routes
/// a signed request and what names the Region it was served in. The signature is never
/// checked here.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDSIGNINAUDIT/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, \
         Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One `awsJson1_1` call to Amazon Cognito user pools, as the status and the parsed body.
///
/// `region` is `Some` for a request carrying a credential scope and `None` for one carrying
/// none: an unsigned call is sent to the endpoint the client was pointed at, which is this
/// emulator's own host and names no Region anywhere in the request.
async fn cognito(
    router: &MultiServiceRouter,
    region: Option<&str>,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        );
    builder = match region {
        Some(region) => builder
            .header("host", format!("cognito-idp.{region}.amazonaws.com"))
            .header("authorization", authorization("cognito-idp", region)),
        None => builder.header("host", "127.0.0.1:9297"),
    };
    let request = builder
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Amazon Cognito call that must be served, as the body it answered.
async fn cognito_ok(
    router: &MultiServiceRouter,
    case: &str,
    region: Option<&str>,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answered) = cognito(router, region, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status} with {answered}"
    );
    answered
}

/// `cloudtrail:LookupEvents` in `region`, filtered on one attribute over a window holding
/// every call this suite makes, as each reported event's parsed `CloudTrailEvent` document.
async fn looked_up(
    router: &MultiServiceRouter,
    region: &str,
    attribute_key: &str,
    attribute_value: &str,
) -> Vec<Value> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock at or after the epoch")
        .as_secs() as i64;
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudtrail.{region}.amazonaws.com"))
        .header("authorization", authorization("cloudtrail", region))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", "CloudTrail_20131101.LookupEvents")
        .body(Bytes::from(
            json!({
                "LookupAttributes": [{
                    "AttributeKey": attribute_key,
                    "AttributeValue": attribute_value,
                }],
                "StartTime": now - LOOKUP_WINDOW_SECONDS,
                "EndTime": now + LOOKUP_WINDOW_SECONDS,
                "MaxResults": 50,
            })
            .to_string(),
        ))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "LookupEvents({attribute_key}={attribute_value}) in {region} must be served, got \
         {status} with {answered}"
    );
    answered["Events"]
        .as_array()
        .unwrap_or_else(|| panic!("LookupEvents reports an Events list, got {answered}"))
        .iter()
        .map(|event| {
            let document = event["CloudTrailEvent"]
                .as_str()
                .unwrap_or_else(|| panic!("an event carries its CloudTrailEvent: {event}"));
            serde_json::from_str(document)
                .unwrap_or_else(|error| panic!("CloudTrailEvent is JSON ({error}): {document}"))
        })
        .collect()
}

/// The one record of `event_name` a lookup in `region` reports.
async fn record_of(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    event_name: &str,
) -> Value {
    let found = looked_up(router, region, "EventName", event_name).await;
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one {event_name} record in {region}, got {found:?}"
    );
    found.into_iter().next().expect("the one record")
}

/// One pool, its app client and its signed-in user — everything a row needs to assert what
/// the account's event history holds for that pool's Region.
struct Fixture {
    region: &'static str,
    user_pool_id: String,
    client_id: String,
    username: String,
    password: String,
    signup_username: String,
    signup_password: String,
    /// The access token the unsigned sign-in minted: credential material, so no record may
    /// carry it.
    access_token: String,
}

/// Provision a pool in `region` with one confirmed user, sign that user in with an UNSIGNED
/// `InitiateAuth`, register a second user with an UNSIGNED `SignUp`, and read the pool back
/// with a SIGNED `DescribeUserPool`.
async fn provision(router: &MultiServiceRouter, region: &'static str) -> Fixture {
    let signed = Some(region);
    let created = cognito_ok(
        router,
        region,
        signed,
        "CreateUserPool",
        &json!({ "PoolName": format!("sign-in-audit-{region}") }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool answers the pool's Id: {created}"))
        .to_string();
    assert!(
        user_pool_id.starts_with(&format!("{region}_")),
        "case {region:?}: a pool created in {region} is named for it, got {user_pool_id:?}"
    );
    let client = cognito_ok(
        router,
        region,
        signed,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "sign-in-audit-client",
            "GenerateSecret": false,
            "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient answers a ClientId: {client}"))
        .to_string();

    // Values that appear nowhere else, so finding one inside a record is unambiguous.
    let username = format!("sign-in-audit-{region}-user");
    let password = format!("Pw1!signed-in-{region}");
    let signup_username = format!("sign-up-audit-{region}-user");
    let signup_password = format!("Pw2!signed-up-{region}");

    cognito_ok(
        router,
        region,
        signed,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
    cognito_ok(
        router,
        region,
        signed,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "Password": password,
            "Permanent": true,
        }),
    )
    .await;

    // The unsigned half of the API: the calls a client makes with no credential of its own.
    let signed_in = cognito_ok(
        router,
        region,
        None,
        "InitiateAuth",
        &json!({
            "AuthFlow": AUTH_FLOW,
            "ClientId": client_id,
            "AuthParameters": { "USERNAME": username, "PASSWORD": password },
        }),
    )
    .await;
    let access_token = signed_in["AuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {region:?}: the sign-in answers an AuthenticationResult: {signed_in}")
        })
        .to_string();
    cognito_ok(
        router,
        region,
        None,
        "SignUp",
        &json!({
            "ClientId": client_id,
            "Username": signup_username,
            "Password": signup_password,
        }),
    )
    .await;
    cognito_ok(
        router,
        region,
        signed,
        "DescribeUserPool",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await;

    Fixture {
        region,
        user_pool_id,
        client_id,
        username,
        password,
        signup_username,
        signup_password,
        access_token,
    }
}

/// Every record of the pool's Region names the pool's own Region and account, and carries no
/// value the API withholds.
fn assert_envelope(fixture: &Fixture, event_name: &str, record: &Value) {
    let case = fixture.region;
    assert_eq!(
        (
            record.get("eventName"),
            record.get("eventSource"),
            record.get("awsRegion"),
            record.get("recipientAccountId"),
        ),
        (
            Some(&json!(event_name)),
            Some(&json!(EVENT_SOURCE)),
            Some(&json!(fixture.region)),
            Some(&json!(ACCOUNT)),
        ),
        "case {case:?}: expected the {event_name} call's own record, got {record}"
    );
    let text = record.to_string();
    for (what, secret) in [
        ("the signed-in password", fixture.password.as_str()),
        ("the registered password", fixture.signup_password.as_str()),
        ("the minted access token", fixture.access_token.as_str()),
        ("the signed-in user's name", fixture.username.as_str()),
        ("the registered user's name", fixture.signup_username.as_str()),
    ] {
        assert!(
            !text.contains(secret),
            "case {case:?}: the {event_name} record must carry none of {what} ({secret:?}), \
             got {text}"
        );
    }
}

#[tokio::test]
async fn an_unsigned_user_pool_call_is_audited_in_the_pools_own_region() {
    let router = router();
    // Both pools are provisioned before anything is looked up, so a lookup in one Region
    // reporting the other Region's call would be caught rather than hidden by ordering.
    let fixtures = [
        provision(&router, POOL_REGION).await,
        provision(&router, FALLBACK_REGION).await,
    ];

    for fixture in &fixtures {
        let case = fixture.region;

        // The unsigned sign-in: in event history of the POOL's Region, with the flow and the
        // app client verbatim and the map that carried the credentials redacted.
        let sign_in = record_of(&router, case, fixture.region, "InitiateAuth").await;
        assert_envelope(fixture, "InitiateAuth", &sign_in);
        assert_eq!(
            (
                sign_in.pointer("/requestParameters/authFlow"),
                sign_in.pointer("/requestParameters/clientId"),
                sign_in.pointer("/requestParameters/authParameters"),
                sign_in.get("errorCode"),
            ),
            (
                Some(&json!(AUTH_FLOW)),
                Some(&json!(fixture.client_id)),
                Some(&json!(REDACTED)),
                None,
            ),
            "case {case:?}: the sign-in's record must name the flow and the app client and \
             withhold the parameters that carried the credentials, got {sign_in}"
        );

        // The unsigned sign-up: the same rule on a different operation, whose secret-bearing
        // members are a scalar password and the user's own name.
        let sign_up = record_of(&router, case, fixture.region, "SignUp").await;
        assert_envelope(fixture, "SignUp", &sign_up);
        assert_eq!(
            (
                sign_up.pointer("/requestParameters/clientId"),
                sign_up.pointer("/requestParameters/password"),
                sign_up.pointer("/requestParameters/username"),
            ),
            (
                Some(&json!(fixture.client_id)),
                Some(&json!(REDACTED)),
                Some(&json!(REDACTED)),
            ),
            "case {case:?}: the sign-up's record must name the app client and withhold the \
             password and the user's name, got {sign_up}"
        );

        // The signed administrative read on the same pool, in the same Region: the two halves
        // of the API are auditable together, which is what an audit poll depends on.
        let described = record_of(&router, case, fixture.region, "DescribeUserPool").await;
        assert_envelope(fixture, "DescribeUserPool", &described);
        assert_eq!(
            (
                described.pointer("/requestParameters/userPoolId"),
                described.get("readOnly"),
            ),
            (Some(&json!(fixture.user_pool_id)), Some(&json!(true))),
            "case {case:?}: the read's record must name the pool it reported, got {described}"
        );
    }
}

/// A Region no pool of this suite lives in, named only by the TEXT of the identifier one
/// request carries.
const CHOSEN_LABEL: &str = "ap-south-1";

#[tokio::test]
async fn the_region_a_record_is_filed_in_is_never_read_out_of_the_request() {
    let router = router();
    // An unsigned call naming a pool-shaped identifier this service holds no pool for. The
    // identifier's own text names a Region, and the record may not be filed there: the
    // Region of a record is the Region of a pool this service HOLDS, so a caller cannot
    // choose which Region's event history its call lands in.
    let (status, answered) = cognito(
        &router,
        None,
        "AdminGetUser",
        &json!({
            "UserPoolId": format!("{CHOSEN_LABEL}_notapool"),
            "Username": "nobody-of-no-pool",
        }),
    )
    .await;
    assert!(
        status >= 400,
        "a call naming a pool nothing created must be refused, got {status} with {answered}"
    );
    let chosen = looked_up(&router, CHOSEN_LABEL, "EventName", "AdminGetUser").await;
    assert!(
        chosen.is_empty(),
        "no record may be filed in the Region the request's own text named, got {chosen:?}"
    );
    // The call IS recorded — a refused call is an event of this service too — in the Region
    // a request naming no stored pool falls back to, so the assertion above cannot pass
    // merely because nothing was written.
    let fallback = looked_up(&router, FALLBACK_REGION, "EventName", "AdminGetUser").await;
    assert_eq!(
        fallback.len(),
        1,
        "the refused call must be recorded in the fallback Region, got {fallback:?}"
    );
}
