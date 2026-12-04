// SPDX-License-Identifier: CC0-1.0

//! The shared wire harness every suite in this crate drives requests through.
//!
//! Each request goes through the real restJson1 front door —
//! [`MultiServiceRouter::dispatch`] — so routing, URI/query binding, constraint
//! validation, the handler, and response serialization are all exercised. The
//! state lives in one shared engine for the whole router, so a value written by
//! one request is read back by the next.
//!
//! [`call`] and [`call_in`] stand in for a CLIENT, which means they complete a request the
//! way an SDK completes one: a schedule-group write that names no idempotency token is sent
//! with the one an SDK would have generated for it
//! ([`with_the_client_token_an_sdk_sends`]), since this service requires that member to be
//! carried. [`call_verbatim`] sends the request exactly as written, for a suite whose case is
//! what the request leaves out.

use std::collections::BTreeMap;
use std::sync::Arc;

use smithy_server_runtime::MultiServiceRouter;

/// The region the requests below are signed for, unless a case says otherwise.
/// It is deliberately NOT the emulator's fallback region, so an ARN that ignored
/// the request's credential scope would be visible.
pub const REGION: &str = "eu-west-2";

/// The account every emulated ARN carries.
pub fn account_id() -> &'static str {
    engine::emulator_account_id()
}

/// A router with just this service mounted on one shared engine.
pub fn scheduler_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These tests drive the wire, not SigV4: the Authorization header below is
    // only how a request names the service and its region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(engine),
    );
    router
}

/// A request addressed to `scheduler` in `region`, the way a signed SDK call is.
pub fn request(
    method: &str,
    uri: &str,
    region: &str,
    body: Option<serde_json::Value>,
) -> http::Request<bytes::Bytes> {
    let credential = format!("AKIDTESTTESTTEST/20260101/{region}/scheduler/aws4_request");
    let body = body.map_or_else(bytes::Bytes::new, |json| {
        bytes::Bytes::from(json.to_string())
    });
    http::Request::builder()
        .method(method)
        .uri(uri)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={credential}, SignedHeaders=host, Signature=abc123"
            ),
        )
        .header("content-type", "application/json")
        .body(body)
        .expect("a well-formed test request")
}

/// Dispatch and return `(status, parsed body)`. An empty body parses as `null`.
///
/// The request is completed the way a CLIENT completes it first
/// ([`with_the_client_token_an_sdk_sends`]), so a suite that is not about the idempotency
/// token writes a schedule group without naming one, exactly as it did before this service
/// started requiring it. A suite that IS about the token — one that has to send a request
/// carrying none — dispatches through [`call_verbatim`] instead.
pub async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    call_in(router, method, uri, REGION, body).await
}

/// Dispatch a request signed for `region`, and return `(status, parsed body)`.
pub async fn call_in(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    region: &str,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let (uri, body) = with_the_client_token_an_sdk_sends(method, uri, body);
    call_verbatim(router, method, &uri, region, body).await
}

/// Dispatch the request EXACTLY as given — nothing added to its body or its query — and
/// return `(status, parsed body)`.
///
/// For a suite whose case is what the request does NOT carry.
pub async fn call_verbatim(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    region: &str,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let response = router.dispatch(request(method, uri, region, body)).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    };
    (status, parsed)
}

/// The request with the `ClientToken` an AWS SDK supplies when the caller named none, for
/// the two schedule-GROUP writes that require one: `POST /schedule-groups/{Name}` carries it
/// in the body, `DELETE /schedule-groups/{Name}` in the `clientToken` query parameter
/// (`smithy_query(query="operation", operation="CreateScheduleGroup,DeleteScheduleGroup")`).
///
/// A request that already names the token — including one naming it EMPTY, which is a case
/// of its own — is handed back untouched: the SDK's own idempotency-token step fills in only
/// what the caller left out.
fn with_the_client_token_an_sdk_sends(
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (String, Option<serde_json::Value>) {
    let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
    if !path.starts_with("/schedule-groups/") {
        return (uri.to_string(), body);
    }
    match method {
        "POST" => {
            let mut named = body.unwrap_or_else(|| serde_json::json!({}));
            if let Some(members) = named.as_object_mut() {
                members
                    .entry("ClientToken".to_string())
                    .or_insert_with(|| serde_json::json!(generated_client_token()));
            }
            (uri.to_string(), Some(named))
        }
        "DELETE"
            if !query
                .split('&')
                .any(|parameter| parameter.split('=').next() == Some("clientToken")) =>
        {
            let separator = if query.is_empty() { '?' } else { '&' };
            (
                format!("{uri}{separator}clientToken={}", generated_client_token()),
                body,
            )
        }
        _ => (uri.to_string(), body),
    }
}

/// One client token, fresh per call, inside `ClientToken`'s `@length 1..64` and
/// `@pattern ^[a-zA-Z0-9-_]+$` — what an SDK generates for a caller that named none.
fn generated_client_token() -> String {
    static SENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "harness-token-{}",
        SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// The wire error code restJson1 puts in `__type`, without its namespace.
pub fn error_code(body: &serde_json::Value) -> String {
    body.get("__type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("")
        .to_string()
}

/// The `Message` a restJson1 error carries, or an empty string when it carries
/// none. The envelope spells the member `Message`; `message` is accepted too, so
/// a suite asserts the TEXT rather than the casing.
pub fn error_message(body: &serde_json::Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// The clause a broken constraint states: the value as submitted, the dotted member path and
/// the requirement that value failed.
///
/// The ONE place this sentence is written for this crate's refusal suites, so no two of them
/// can compare against different wording of the same clause.
pub fn clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement sentence a `@pattern` violation states, over the expression as this
/// service publishes it (the modelled expression without its whole-value anchors).
pub fn pattern_requirement(published: &str) -> String {
    format!("Member must satisfy regular expression pattern: {published}")
}

/// The envelope AWS states `clauses` in: the count, the noun it agrees with, then the clauses
/// joined with `; `.
pub fn envelope(clauses: &[String]) -> String {
    let count = clauses.len();
    let errors = if count == 1 { "error" } else { "errors" };
    format!(
        "{count} validation {errors} detected: {}",
        clauses.join("; ")
    )
}

/// Percent-encode one URI path segment or query value, the way an SDK does: an
/// ARN carries `:` and `/`, and `/tags/{ResourceArn}` is a single (non-greedy)
/// label, so everything but the unreserved characters has to be encoded for the
/// value to survive the server's percent-decode unchanged.
pub fn encode_label(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(char::from(*byte));
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// The text of the first `<tag>` element of an `awsQuery` answer, or `None` for an answer
/// carrying no such element.
///
/// The ONE reading of a tag's text this test crate keeps: an `awsQuery` answer is XML, and
/// three suites read a single element out of one (the role a pass was judged on, the action a
/// refusal named, the status a DB instance reports), so they share this rather than each
/// hand-rolling the same two `find`s.
pub fn xml_text(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// The test clock as seconds since the epoch — the unit restJson1 renders a
/// `timestamp` member in, so a suite can bracket a server-set date with its own
/// readings taken around the call that set it.
pub fn now_epoch_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the test clock is after the epoch")
        .as_secs_f64()
}

/// The ARN `CreateScheduleGroup` mints for `name` in `region`.
pub fn group_arn(region: &str, name: &str) -> String {
    format!(
        "arn:aws:scheduler:{region}:{}:schedule-group/{name}",
        account_id()
    )
}

/// `GET /tags/{ResourceArn}`: `ResourceArn` is a non-greedy `@httpLabel`, so it
/// travels as ONE percent-encoded path segment.
pub async fn list_tags(router: &MultiServiceRouter, arn: &str) -> (u16, serde_json::Value) {
    call(router, "GET", &format!("/tags/{}", encode_label(arn)), None).await
}

/// `ListTagsForResource`'s answer as the map it represents, so a comparison does
/// not depend on an order AWS never promises.
pub fn tags_of(body: &serde_json::Value) -> BTreeMap<String, String> {
    body.get("Tags")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("no Tags list in {body}"))
        .iter()
        .map(|tag| {
            (
                tag.get("Key")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                tag.get("Value")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}
