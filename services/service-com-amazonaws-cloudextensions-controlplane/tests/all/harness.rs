// SPDX-License-Identifier: CC0-1.0

//! The wire harness every suite in this crate shares: one emulator over one shared
//! engine, and a signed restJson1 call into it.
//!
//! Extracted here so a new suite does not copy it: the suites differ in the rules they
//! assert, not in how they reach the service. Every call goes through the production
//! `MultiServiceRouter` — restJson1 serialization, the modelled-constraint walk, then the
//! handler — so what is asserted is what a signed AWS SDK request observes.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudextensions_controlplane::EmulatedService;

/// The region most cases sign for; every ARN they create carries it.
pub const REGION: &str = "us-west-2";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
pub const ACCOUNT: &str = "000000000000";

/// An extension the seeded catalog publishes, and the one most cases bind.
pub const SECRETS_EXTENSION: &str = "aws:secretsmanager";

/// A second extension the seeded catalog publishes, whose configuration declares a group
/// setting with a capability inside it.
pub const PARAMETERS_EXTENSION: &str = "aws:parameterstore";

/// A third extension the seeded catalog publishes, released in one version only.
pub const CACHE_EXTENSION: &str = "community:localcache";

/// One emulator with an empty profile store, mounted exactly as the router mounts it.
///
/// The extension catalog is NOT empty: it is seeded with the store, because a released
/// extension is service data rather than something a caller creates.
pub fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These tests exercise the modelled behaviour, not signature verification.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// Status and parsed body of one call, signed for `region`. An empty body reads as
/// `Value::Null`.
pub async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("cloudextensions.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{region}/cloudextensions/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            ::bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => ::bytes::Bytes::new(),
    };
    let request = builder
        .body(payload)
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    // restJson1 carries the error shape in `__type`, and the framework also sets the
    // `x-amzn-errortype` header; fold the header in so one accessor reads either.
    if let (Some(error_type), Value::Object(members)) = (error_type, &mut parsed) {
        members
            .entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// [`call_in`] in [`REGION`].
pub async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    call_in(router, REGION, method, uri, body).await
}

/// The modelled error shape a failed call reported, without its namespace.
pub fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` of an error body.
pub fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `(field, constraint)` of the first `fieldConstraint` a `ValidationException`
/// reports, or `None` when it reports none.
pub fn field_constraint(body: &Value) -> Option<(String, String)> {
    let constraint = body
        .get("errors")?
        .as_array()?
        .iter()
        .find_map(|error| error.get("fieldConstraint"))?;
    Some((
        constraint
            .get("field")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        constraint
            .get("constraint")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    ))
}

/// The `(problem, item)` of the first `semanticError` a `ValidationException` reports, or
/// `None` when it reports none.
pub fn semantic_error(body: &Value) -> Option<(String, String)> {
    let error = body
        .get("errors")?
        .as_array()?
        .iter()
        .find_map(|error| error.get("semanticError"))?;
    Some((
        error
            .get("problem")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        error
            .get("item")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    ))
}

/// The `duplicateValue` conflict a `ConflictException` reports as `(field, value,
/// conflictsWith)`, or `None` when it reports another kind of conflict.
pub fn duplicate_value(body: &Value) -> Option<(String, String, String)> {
    let conflict = body.get("conflict")?.get("duplicateValue")?;
    Some((
        conflict
            .get("field")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        conflict
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        conflict
            .get("conflictsWith")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    ))
}

/// Create the profile `name` in `region` and answer its body. Panics with the answer when
/// the create did not succeed, so a suite's own assertions are about what it is testing.
pub async fn create_profile_in(router: &MultiServiceRouter, region: &str, name: &str) -> Value {
    let (status, body) = call_in(
        router,
        region,
        "POST",
        "/profiles",
        Some(&json!({ "name": name })),
    )
    .await;
    assert_eq!(
        status, 201,
        "create profile {name} in {region}: unexpected answer {body}"
    );
    body
}

/// [`create_profile_in`] in [`REGION`].
pub async fn create_profile(router: &MultiServiceRouter, name: &str) -> Value {
    create_profile_in(router, REGION, name).await
}

/// The `id` member of a created resource's body.
pub fn id_of(body: &Value) -> String {
    body.get("id")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no id in {body}"))
        .to_string()
}

/// Create an entry for `extension` in the profile `profile` with the request members
/// `request` carries beside `extensionIdentifier`, and answer its status and body.
pub async fn create_entry(
    router: &MultiServiceRouter,
    profile: &str,
    extension: &str,
    request: Value,
) -> (u16, Value) {
    let mut body = request;
    body["extensionIdentifier"] = json!(extension);
    call(
        router,
        "POST",
        &format!("/profiles/{profile}/entries"),
        Some(&body),
    )
    .await
}
