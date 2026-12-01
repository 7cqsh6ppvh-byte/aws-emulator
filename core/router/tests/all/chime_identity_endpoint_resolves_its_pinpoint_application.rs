// SPDX-License-Identifier: CC0-1.0

//! Chime SDK Identity resolves the Amazon PINPOINT APPLICATION an endpoint's `ResourceArn`
//! addresses against the service that owns applications.
//!
//! RULE: a Pinpoint application is Pinpoint's resource and not Chime's, so a register whose
//! `ResourceArn` addresses an application id is resolved against Pinpoint BEFORE anything is
//! minted — a register Pinpoint answers it holds no such application for is refused the
//! modelled `ForbiddenException` (HTTP 403, `Code` `Forbidden`) carrying the fixed sentence
//! "You are not authorized to perform this action.", and nothing is registered for it;
//! a register addressing an application Pinpoint DOES hold is served, and the endpoint it
//! mints reports `EndpointState.Status` `ACTIVE`. Whether the id LOOKS like one Pinpoint
//! mints decides nothing here: which ids exist is Pinpoint's state and not a grammar. A
//! `ResourceArn` that addresses no application at all is a different input, which this rule
//! does not reach: it is registered with the `INACTIVE` state and the `INVALID_PINPOINT_ARN`
//! reason the model declares for exactly that value, because there is no application for
//! Pinpoint to be asked about.
//!
//! This suite lives beside the router because the applications are Pinpoint's: every
//! application id in a served register below is one Pinpoint's own `CreateApp` minted on the
//! SAME engine that serves Chime SDK Identity, rather than one this suite made up, and every
//! refusal is grounded in what Pinpoint actually answered.
//!
//! RULE: that resolution is not the FIRST thing a register decides. The `AppInstanceUser` the
//! register's URI path names is this service's own resource, and it is resolved before any
//! other member of the request, so an ARN this service holds no live user for earns the one
//! unknown-ARN refusal every user-keyed operation of the service gives for that ARN
//! (400 `BadRequestException`, `Code` `NotFound`) whatever the `ResourceArn` carries.
//!
//! The rows differ along what the rule generalises over: whether the application the ARN
//! addresses was never created, was created, or was created and then DELETED through
//! Pinpoint's own `DeleteApp`; the endpoint `Type` the register carries (every value of
//! `AppInstanceUserEndpointType`); the form of the application id — the 32-hexadecimal
//! character form Pinpoint mints and two forms it never would — and, for the input this rule
//! does not reach, the ARN around the id: the application space with no id, another Pinpoint
//! resource type, and another vendor altogether.
//!
//! Error source: `smithy_query(query="operation",operation="RegisterAppInstanceUserEndpoint")`
//! — `ForbiddenException`, `errorKind` client, `httpError` 403; success `code: 201`. The
//! application reader is `smithy_query(query="operation",operation="GetApp")` on the Pinpoint
//! model, `GET /v1/apps/{ApplicationId}` with `NotFoundException` at 404.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_chimesdkidentity_chimeidentityservice::state::{
    FORBIDDEN_REQUEST_MESSAGE, UNAUTHORIZED_ACTION_MESSAGE,
};

type Identity = service_com_amazonaws_chimesdkidentity_chimeidentityservice::EmulatedService<
    engine::InMemoryEngine,
>;
type Pinpoint =
    service_com_amazonaws_pinpoint_pinpoint::EmulatedService<engine::InMemoryEngine>;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// Every value of `AppInstanceUserEndpointType`
/// (`smithy_query(query="shape",shape="AppInstanceUserEndpointType")`).
pub(crate) const ENDPOINT_TYPES: [&str; 3] = ["APNS", "APNS_SANDBOX", "GCM"];

/// The SigV4 signing name every Chime SDK service shares (`chime`).
const CHIME: &str = "chime";

/// Pinpoint's own signing name (`sigv4Name` `mobiletargeting`).
pub(crate) const MOBILETARGETING: &str = "mobiletargeting";

/// The endpoint Chime SDK Identity publishes, which is what makes it the claimant of a
/// request signed for the shared `chime` name.
fn identity_host() -> String {
    format!("identity-chime.{REGION}.amazonaws.com")
}

/// The endpoint Pinpoint publishes (`awsService.endpointPrefix` `pinpoint`).
fn pinpoint_host() -> String {
    format!("pinpoint.{REGION}.amazonaws.com")
}

/// Chime SDK Identity and Amazon Pinpoint, mounted on ONE engine exactly as `build_router`
/// mounts them, so the applications Pinpoint holds are the ones Chime's register resolves.
pub(crate) fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(Identity::new(Arc::clone(&engine)));
    router.register_service(Pinpoint::new(engine));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes a request to one of the two services; the signature itself is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One answer: its HTTP status and its body as JSON (`Value::Null` when it carries none).
pub(crate) struct Reply {
    pub(crate) status: u16,
    /// The `x-amzn-errortype` header, verbatim, when the answer carried one.
    pub(crate) error_type: Option<String>,
    pub(crate) body: Value,
}

impl Reply {
    /// The error code a restJson1 failure names, from the header a REST client resolves the
    /// shape from, else the body's own discriminator.
    pub(crate) fn error_code(&self) -> String {
        if let Some(named) = &self.error_type {
            return named.split(':').next().unwrap_or(named).to_string();
        }
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
            .unwrap_or_default()
    }

    /// The error envelope's `Message`, or `""` when there is none. This family states its
    /// refusal text under `Message`.
    pub(crate) fn message(&self) -> &str {
        self.body
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The string at `member`, or `""`.
    pub(crate) fn string(&self, member: &str) -> &str {
        self.body
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// Dispatch one request to the service `signing_name` names.
///
/// The endpoint HOST is the one that service publishes rather than its signing name: the six
/// Chime SDK services share the `chime` signing name, so Chime SDK Identity claims a request
/// by the endpoint it addresses ([`identity_host`]) and Pinpoint by the prefix it publishes
/// ([`pinpoint_host`]).
pub(crate) async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Reply {
    let host = if signing_name == CHIME {
        identity_host()
    } else {
        pinpoint_host()
    };
    let payload = body.map_or_else(Vec::new, |value| {
        serde_json::to_vec(value).expect("a request body serializes")
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("authorization", authorization(signing_name))
        .header("content-type", "application/json")
        .body(Bytes::from(payload))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Reply {
        status,
        error_type,
        body,
    }
}

/// Percent-encode a value for one path segment: an ARN carries `:` and `/`, and a non-greedy
/// `@httpLabel` is one segment, so every byte outside the unreserved set is escaped exactly
/// as an AWS SDK escapes it.
fn uri_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Create a Pinpoint application through Pinpoint's own `CreateApp` (`POST /v1/apps`) and
/// answer the id it minted.
pub(crate) async fn create_application(router: &MultiServiceRouter, name: &str) -> String {
    let created = call(
        router,
        MOBILETARGETING,
        "POST",
        "/v1/apps",
        Some(&json!({ "Name": name })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {name:?}: CreateApp must answer 201, got {} {:?}",
        created.status, created.body
    );
    let id = created.string("Id").to_string();
    assert!(
        !id.is_empty(),
        "case {name:?}: CreateApp answers with the minted Id, got {:?}",
        created.body
    );
    id
}

/// Delete a Pinpoint application through Pinpoint's own `DeleteApp`
/// (`DELETE /v1/apps/{ApplicationId}`), so its id is a real application's that no longer
/// resolves.
pub(crate) async fn delete_application(router: &MultiServiceRouter, application_id: &str) {
    let deleted = call(
        router,
        MOBILETARGETING,
        "DELETE",
        &format!("/v1/apps/{application_id}"),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "DeleteApp must answer 200, got {} {:?}",
        deleted.status, deleted.body
    );
}

/// The ARN of the Pinpoint application `application_id`, as Pinpoint writes one:
/// `mobiletargeting` is the vendor it publishes and an application is `apps/<id>`
/// (`smithy_query(query="service_info")` on the Pinpoint model).
pub(crate) fn pinpoint_arn(application_id: &str) -> String {
    format!("arn:aws:mobiletargeting:{REGION}:000000000000:apps/{application_id}")
}

/// An `AppInstance`, answered as its ARN.
async fn app_instance(router: &MultiServiceRouter, label: &str) -> String {
    let instance = call(
        router,
        CHIME,
        "POST",
        "/app-instances",
        Some(&json!({ "Name": label, "ClientRequestToken": format!("{label}-instance") })),
    )
    .await;
    assert_eq!(
        instance.status, 201,
        "CreateAppInstance must answer 201, got {} {:?}",
        instance.status, instance.body
    );
    instance.string("AppInstanceArn").to_string()
}

/// An `AppInstanceUser` under `instance`, answered as its ARN.
async fn user_under(router: &MultiServiceRouter, instance: &str, label: &str) -> String {
    let user = call(
        router,
        CHIME,
        "POST",
        "/app-instance-users",
        Some(&json!({
            "AppInstanceArn": instance,
            "AppInstanceUserId": label,
            "Name": label,
            "ClientRequestToken": format!("{label}-user"),
        })),
    )
    .await;
    assert_eq!(
        user.status, 201,
        "CreateAppInstanceUser must answer 201, got {} {:?}",
        user.status, user.body
    );
    user.string("AppInstanceUserArn").to_string()
}

/// An `AppInstanceUser` to register endpoints under, answered as its ARN.
pub(crate) async fn app_instance_user(router: &MultiServiceRouter, label: &str) -> String {
    let instance = app_instance(router, label).await;
    user_under(router, &instance, label).await
}

/// `POST /app-instance-users/{AppInstanceUserArn}/endpoints`.
pub(crate) async fn register(
    router: &MultiServiceRouter,
    user_arn: &str,
    token: &str,
    endpoint_type: &str,
    resource_arn: &str,
) -> Reply {
    call(
        router,
        CHIME,
        "POST",
        &format!("/app-instance-users/{}/endpoints", uri_encode(user_arn)),
        Some(&json!({
            "ClientRequestToken": token,
            "Type": endpoint_type,
            "ResourceArn": resource_arn,
            "EndpointAttributes": { "DeviceToken": "d" },
        })),
    )
    .await
}

/// The largest page `ListAppInstanceUserEndpoints` may be asked for (`MaxResults` carries
/// `@range` 1..50), which is smaller than the endpoints one user may hold — so the whole set is
/// read by following `NextToken`.
const MAX_PAGE: usize = 50;

/// How many pages are followed before the reader gives up, which only a listing that stops
/// advancing its `NextToken` reaches: enough for every endpoint a user may hold
/// (`MAX_APP_INSTANCE_USER_ENDPOINTS`), and bounded so such a listing fails the case instead of
/// looping.
const MAX_PAGES: usize = 8;

/// Every `EndpointId` `ListAppInstanceUserEndpoints` reports for one user, read across every
/// page it offers.
pub(crate) async fn registered_endpoint_ids(
    router: &MultiServiceRouter,
    user_arn: &str,
) -> Vec<String> {
    let mut ids = Vec::new();
    let mut next: Option<String> = None;
    for page_number in 0..MAX_PAGES {
        let query = match &next {
            None => format!("?max-results={MAX_PAGE}"),
            Some(token) => format!("?max-results={MAX_PAGE}&next-token={}", uri_encode(token)),
        };
        let listed = call(
            router,
            CHIME,
            "GET",
            &format!(
                "/app-instance-users/{}/endpoints{query}",
                uri_encode(user_arn)
            ),
            None,
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "ListAppInstanceUserEndpoints must answer 200, got {} {:?}",
            listed.status, listed.body
        );
        if let Some(summaries) = listed
            .body
            .get("AppInstanceUserEndpoints")
            .and_then(Value::as_array)
        {
            ids.extend(
                summaries
                    .iter()
                    .filter_map(|summary| summary.get("EndpointId").and_then(Value::as_str))
                    .map(str::to_string),
            );
        }
        next = listed
            .body
            .get("NextToken")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_string);
        if next.is_none() {
            return ids;
        }
        assert!(
            page_number + 1 < MAX_PAGES,
            "expected the listing of {user_arn} to end within {MAX_PAGES} pages, got another \
             NextToken after {} endpoint(s)",
            ids.len()
        );
    }
    ids
}

/// The `EndpointState` a registered endpoint reports, as `(Status, StatusReason)`.
pub(crate) async fn endpoint_state(
    router: &MultiServiceRouter,
    user_arn: &str,
    endpoint_id: &str,
) -> (String, Option<String>) {
    let described = call(
        router,
        CHIME,
        "GET",
        &format!(
            "/app-instance-users/{}/endpoints/{}",
            uri_encode(user_arn),
            uri_encode(endpoint_id)
        ),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "DescribeAppInstanceUserEndpoint must answer 200, got {} {:?}",
        described.status, described.body
    );
    let state = described
        .body
        .get("AppInstanceUserEndpoint")
        .and_then(|endpoint| endpoint.get("EndpointState"))
        .cloned()
        .unwrap_or(Value::Null);
    (
        state
            .get("Status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        state
            .get("StatusReason")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
}

/// RULE: a register whose `ResourceArn` names a Pinpoint application Pinpoint answers it does
/// not hold is refused 403 `ForbiddenException` with the fixed sentence and registers nothing,
/// while the same call shape against an application Pinpoint DOES hold registers an `ACTIVE`
/// endpoint — the only thing that differs between the two being whether the application
/// resolves.
#[tokio::test]
async fn a_register_resolves_its_pinpoint_application_before_it_mints_an_endpoint() {
    let router = router();
    let user = app_instance_user(&router, "endpoint-owner").await;

    // An application Pinpoint minted, and one it minted and has since deleted: the second is
    // the id of a real application that no longer resolves, so what decides the answer is the
    // application's existence rather than the id's form.
    let held = create_application(&router, "held").await;
    let withdrawn = create_application(&router, "withdrawn").await;
    delete_application(&router, &withdrawn).await;

    // Rows: the application the `ResourceArn` addresses, against the answer the register must
    // give — one Pinpoint holds, one of the form Pinpoint mints that it never created, one it
    // created and has deleted, and two ids outside the form it mints that it holds no
    // application under either. Each is driven under every endpoint type, so the answer is
    // about the application and not about the kind of device.
    let never_minted = format!("{:032x}", 0x5151u128);
    let rows: Vec<(&str, String, bool)> = vec![
        ("an application Pinpoint holds", held.clone(), true),
        (
            "an application of the minted form that was never created",
            never_minted.clone(),
            false,
        ),
        (
            "an application Pinpoint held and has deleted",
            withdrawn.clone(),
            false,
        ),
        (
            "an id shorter than the minted form that names no application",
            "abc123".to_string(),
            false,
        ),
        (
            "an id outside the minted alphabet that names no application",
            "not-an-app-id".to_string(),
            false,
        ),
    ];

    let mut served = Vec::new();
    for (case, application_id, resolves) in &rows {
        for endpoint_type in ENDPOINT_TYPES {
            let case = format!("{case} ({endpoint_type})");
            let resource_arn = pinpoint_arn(application_id);
            let token = format!("{application_id}-{endpoint_type}");
            let answer = register(&router, &user, &token, endpoint_type, &resource_arn).await;
            if *resolves {
                assert_eq!(
                    answer.status, 201,
                    "case {case:?}: expected the register to be served 201, got {} {:?}",
                    answer.status, answer.body
                );
                let endpoint_id = answer.string("EndpointId").to_string();
                assert!(
                    !endpoint_id.is_empty(),
                    "case {case:?}: a served register answers with an EndpointId, got {:?}",
                    answer.body
                );
                let state = endpoint_state(&router, &user, &endpoint_id).await;
                assert_eq!(
                    (state.0.as_str(), state.1.as_deref()),
                    ("ACTIVE", None),
                    "case {case:?}: an endpoint whose application resolves is ACTIVE with no \
                     reason, got {state:?}"
                );
                served.push(endpoint_id);
            } else {
                assert_eq!(
                    (answer.status, answer.error_code().as_str()),
                    (403, "ForbiddenException"),
                    "case {case:?}: expected the modelled 403 refusal, got {} {:?}",
                    answer.status,
                    answer.body
                );
                assert_eq!(
                    answer.message(),
                    UNAUTHORIZED_ACTION_MESSAGE,
                    "case {case:?}: expected the fixed refusal sentence, got {:?}",
                    answer.body
                );
                assert!(
                    !answer.message().contains(application_id.as_str()),
                    "case {case:?}: the refusal carries nothing from the request, got {:?}",
                    answer.message()
                );
            }
        }
    }

    // Every refused register materialized nothing: the user holds exactly the endpoints the
    // served registers minted.
    let listed = registered_endpoint_ids(&router, &user).await;
    assert_eq!(
        listed.len(),
        served.len(),
        "expected only the served registers to leave an endpoint, got {listed:?} against \
         {served:?}"
    );
    for endpoint_id in &served {
        assert!(
            listed.contains(endpoint_id),
            "expected the listing to report the served endpoint {endpoint_id}, got {listed:?}"
        );
    }
}

/// RULE: a `ResourceArn` that ADDRESSES no Pinpoint application at all is the OTHER input,
/// and the existence lookup does not reach it — there is no application for Pinpoint to be
/// asked about — so the register is served and the endpoint it mints reports `INACTIVE` with
/// the `INVALID_PINPOINT_ARN` reason the model declares for exactly that value, with Pinpoint
/// mounted beside this service and holding applications of its own.
#[tokio::test]
async fn a_resource_arn_that_addresses_no_application_keeps_its_declared_inactive_state() {
    let router = router();
    let user = app_instance_user(&router, "lexical-owner").await;
    // Pinpoint holds an application here, so no row below is INACTIVE merely because nothing
    // was ever created.
    let held = create_application(&router, "held").await;

    // Rows: every way a `ResourceArn` inside the modelled `ChimeArn` grammar can address no
    // application — the `apps` space with no id at all, another Pinpoint resource type under
    // an id that IS an application's, and another vendor's resource altogether.
    let rows: Vec<(&str, String)> = vec![
        ("the apps space with no id", pinpoint_arn("")),
        (
            "another Pinpoint resource type",
            format!("arn:aws:mobiletargeting:{REGION}:000000000000:campaigns/{held}"),
        ),
        (
            "another Pinpoint resource type under a held application's id",
            format!("arn:aws:mobiletargeting:{REGION}:000000000000:templates/{held}"),
        ),
        (
            "another vendor's resource",
            format!("arn:aws:sns:{REGION}:000000000000:topic/alerts"),
        ),
    ];

    for (row, (case, resource_arn)) in rows.into_iter().enumerate() {
        // `ClientRequestToken` is `^[-_a-zA-Z0-9]*$`, so the row's index names the token.
        let token = format!("lexical-{row}");
        let answer = register(&router, &user, &token, "GCM", &resource_arn).await;
        assert_eq!(
            answer.status, 201,
            "case {case:?}: expected the register to be served 201, got {} {:?}",
            answer.status, answer.body
        );
        let endpoint_id = answer.string("EndpointId").to_string();
        let state = endpoint_state(&router, &user, &endpoint_id).await;
        assert_eq!(
            (state.0.as_str(), state.1.as_deref()),
            ("INACTIVE", Some("INVALID_PINPOINT_ARN")),
            "case {case:?}: expected the declared state for a value addressing no \
             application, got {state:?}"
        );
    }
}

/// The sentence this service refuses a request with that names an `AppInstanceUser` ARN it
/// holds no live user for, as the modelled `BadRequestException` carrying the `NotFound`
/// code reports it — the same sentence every user-keyed operation of the service gives for
/// such an ARN.
fn absent_user_message(user_arn: &str) -> String {
    format!("AppInstanceUser {user_arn} does not exist")
}

/// RULE: a register resolves the `AppInstanceUser` its URI path names against this service's
/// own store BEFORE it resolves any other member of the request, so an ARN this service
/// holds no live user for earns the one unknown-ARN refusal every user-keyed operation gives
/// for that ARN — 400 `BadRequestException`, `Code` `NotFound`, "AppInstanceUser <arn> does
/// not exist" — whatever the `ResourceArn` carries, the ids Pinpoint answers it holds no
/// application under included, and nothing is registered for any of them.
///
/// The rows differ along both members the rule relates: the form of the absent user ARN (a
/// live ARN with a suffix, an unknown user under a live `AppInstance`, a user under an
/// `AppInstance` that never existed, a user deleted on its own, an ARN in another partition)
/// and what the `ResourceArn` addresses (an application Pinpoint holds, one of the minted
/// form it never created, one it created and deleted, an id outside that form, the `apps`
/// space with no id, another vendor's resource). The second half of the unknown-ARN rule is
/// driven over the same `ResourceArn` rows: a user ARN whose own `AppInstance` was DELETED is
/// refused the modelled 403 carrying the service's one forbidden sentence, whatever the
/// `ResourceArn` names. The controls keep the OTHER two answers pinned under a LIVE user: an
/// application Pinpoint does not hold is still the modelled 403 with the unauthorized-action
/// sentence, and one it holds is still served.
#[tokio::test]
async fn a_register_resolves_its_app_instance_user_before_its_pinpoint_application() {
    let router = router();
    let instance = app_instance(&router, "order-instance").await;
    let live = user_under(&router, &instance, "order-live").await;
    let doomed = user_under(&router, &instance, "order-doomed").await;

    // One application Pinpoint holds, and one it minted and has since deleted.
    let held = create_application(&router, "order-held").await;
    let withdrawn = create_application(&router, "order-withdrawn").await;
    delete_application(&router, &withdrawn).await;

    // A user deleted on its own, under an `AppInstance` that is still alive: an ARN this
    // service held once and holds no live user for now.
    let gone = call(
        &router,
        CHIME,
        "DELETE",
        &format!("/app-instance-users/{}", uri_encode(&doomed)),
        None,
    )
    .await;
    assert_eq!(
        gone.status, 204,
        "DeleteAppInstanceUser must answer 204, got {} {:?}",
        gone.status, gone.body
    );

    // The controls, under the LIVE user: the application the register cannot resolve is
    // still refused 403, and the one it can is still served and minted.
    let refused = register(
        &router,
        &live,
        "order-live-absent",
        "APNS",
        &pinpoint_arn("not-an-app-id"),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (403, "ForbiddenException"),
        "case \"a live user against an application Pinpoint does not hold\": expected the \
         modelled 403 refusal, got {} {:?}",
        refused.status,
        refused.body
    );
    assert_eq!(
        refused.message(),
        UNAUTHORIZED_ACTION_MESSAGE,
        "case \"a live user against an application Pinpoint does not hold\": expected the \
         fixed refusal sentence, got {:?}",
        refused.body
    );
    let served = register(&router, &live, "order-live-held", "APNS", &pinpoint_arn(&held)).await;
    assert_eq!(
        served.status, 201,
        "case \"a live user against an application Pinpoint holds\": expected the register to \
         be served 201, got {} {:?}",
        served.status,
        served.body
    );
    let served_id = served.string("EndpointId").to_string();

    // Rows: every form of `AppInstanceUserArn` this service holds no live user for.
    let absent_users: Vec<(&str, String)> = vec![
        ("a live user's ARN with a suffix", format!("{live}x")),
        (
            "an unknown user id under a live app instance",
            format!("{instance}/user/nobody"),
        ),
        (
            "a user under an app instance that never existed",
            format!("{instance}x/user/ghost"),
        ),
        ("a user deleted on its own", doomed.clone()),
        (
            "an ARN in another partition",
            "arn:aws-cn:chime:cn-north-1:123456789012:app-instance/00000000-0000-4000-8000-\
             000000000001/user/elsewhere"
                .to_string(),
        ),
    ];
    // Rows: what the `ResourceArn` addresses — each side of Pinpoint's answer, and the
    // values that address no application for Pinpoint to be asked about at all.
    let resource_arns: Vec<(&str, String)> = vec![
        ("an application Pinpoint holds", pinpoint_arn(&held)),
        (
            "an application of the minted form that was never created",
            pinpoint_arn(&format!("{:032x}", 0x5151u128)),
        ),
        (
            "an application Pinpoint held and has deleted",
            pinpoint_arn(&withdrawn),
        ),
        (
            "an id outside the minted alphabet that names no application",
            pinpoint_arn("not-an-app-id"),
        ),
        ("the apps space with no id", pinpoint_arn("")),
        (
            "another vendor's resource",
            format!("arn:aws:sns:{REGION}:000000000000:topic/alerts"),
        ),
    ];

    for (user_row, (user_label, user_arn)) in absent_users.iter().enumerate() {
        let expected = (400u16, "NotFound", absent_user_message(user_arn));
        for (arn_row, (arn_label, resource_arn)) in resource_arns.iter().enumerate() {
            let case = format!("{user_label} / {arn_label}");
            // `ClientRequestToken` is `^[-_a-zA-Z0-9]*$`, so the row indexes name the token.
            let token = format!("order-{user_row}-{arn_row}");
            let answer = register(&router, user_arn, &token, "GCM", resource_arn).await;
            assert_eq!(
                (
                    answer.status,
                    answer.string("Code"),
                    answer.message().to_string()
                ),
                (expected.0, expected.1, expected.2.clone()),
                "case {case:?}: expected the unknown-ARN refusal, got {} {:?}",
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.error_code(),
                "BadRequestException",
                "case {case:?}: expected the modelled 400 shape, got {} {:?}",
                answer.status,
                answer.body
            );
        }
    }

    // The OTHER half of the unknown-ARN rule: a user ARN whose own `AppInstance` was
    // DELETED is refused the modelled 403 carrying the service's one forbidden sentence —
    // not the absent-user sentence, and not the Pinpoint refusal's sentence — and that too
    // is decided by the user before the `ResourceArn` is resolved, so every `ResourceArn`
    // form answers alike.
    let cascaded_instance = app_instance(&router, "order-cascaded").await;
    let cascaded_user = user_under(&router, &cascaded_instance, "order-cascaded-user").await;
    let removed = call(
        &router,
        CHIME,
        "DELETE",
        &format!("/app-instances/{}", uri_encode(&cascaded_instance)),
        None,
    )
    .await;
    assert_eq!(
        removed.status, 204,
        "DeleteAppInstance must answer 204, got {} {:?}",
        removed.status, removed.body
    );
    for (arn_row, (arn_label, resource_arn)) in resource_arns.iter().enumerate() {
        let case = format!("a user under a deleted app instance / {arn_label}");
        let token = format!("order-cascaded-{arn_row}");
        let answer = register(&router, &cascaded_user, &token, "APNS", resource_arn).await;
        assert_eq!(
            (
                answer.status,
                answer.error_code(),
                answer.string("Code"),
                answer.message()
            ),
            (
                403,
                "ForbiddenException".to_string(),
                "Forbidden",
                FORBIDDEN_REQUEST_MESSAGE
            ),
            "case {case:?}: expected the forbidden half of the unknown-ARN rule, got {} {:?}",
            answer.status,
            answer.body
        );
    }

    // Nothing the table addressed was registered: the live user still holds exactly the one
    // endpoint the served control minted.
    let listed = registered_endpoint_ids(&router, &live).await;
    assert_eq!(
        listed,
        vec![served_id.clone()],
        "expected the refused registers to leave the live user holding only {served_id:?}, \
         got {listed:?}"
    );
}
