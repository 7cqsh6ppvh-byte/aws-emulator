// SPDX-License-Identifier: CC0-1.0

//! What the ENVIRONMENT data endpoint answers for a `Name` URI label that is outside the
//! bounds `EnvironmentName` declares, end to end over HTTP through the router this service
//! mounts in production.
//!
//! The rule: the operations the model hosts on that endpoint (`@endpoint` host prefix
//! `env.`) are addressed to a per-environment front door that RESOLVES the request to one
//! environment before any of this service's own code runs, so the bounds on that URI label
//! are not a request-rejecting pre-check there: a name matching no stored environment is
//! answered by the lookup — HTTP 404 `ResourceNotFoundException` with that front door's own
//! fixed sentence — whatever the name's length or syntax, and never as a constraint
//! violation. The operation that mints a CLI token models no constraint refusal at all: its
//! one modelled error is that 404.
//!
//! Each row of the first table varies what the rule generalises over: the operation (every
//! one the census hosts on that endpoint, read from the crate rather than restated), and the
//! way the name leaves the modelled bounds (one character past the maximum, far past it,
//! past it while using every character the pattern admits, a first character the pattern
//! excludes, a character it excludes anywhere). The lookup is what decides, so the second
//! test stores an environment whose name sits exactly ON the published maximum and gets the
//! token minted for it.
//!
//! What the rule does NOT reach has its own rows in the third test: the control plane's own
//! `Name` label, which nothing resolves ahead of, and every OTHER member of a data-endpoint
//! operation, which keeps the boundary check the model asks for.
//!
//! Which SHAPE the 404 travels in on each side of the endpoint's split — the protocol's
//! error document for the token operations, the relayed sentence alone for the proxied one —
//! is the subject of `tests/all/env_endpoint_front_door.rs`; this suite asserts it again only
//! as far as a client reads the code and the sentence off it.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_mwaa_amazonmwaa::service::endpoints::{Endpoint, OPERATION_ENDPOINTS};
use service_com_amazonaws_mwaa_amazonmwaa::state;

/// A signed-looking request header so the router's `can_handle` resolves this service by its
/// SigV4 credential scope, the way an SDK request does. Signature verification is off in
/// this harness, so the signature value is never checked.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTEST/20260101/us-east-1/airflow/aws4_request, \
     SignedHeaders=host, Signature=0000";

/// The canonical emulator account id every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// The response header restJson1 resolves an error shape from.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The sentence the environment data endpoint's front door words a name it cannot resolve
/// with, spelled out here rather than read from the service so this suite pins the text the
/// endpoint really answers with.
const ENDPOINT_NOT_FOUND_SENTENCE: &str = "Environment not found";

/// The shape every operation hosted on that endpoint models at HTTP 404.
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// The upper bound of the modelled `Name` label — `EnvironmentName` is `@length(1, 80)` with
/// `@pattern ^[a-zA-Z][0-9a-zA-Z-_]*$`.
///
/// Source: this service's Smithy model —
/// `smithy_query(query="shape",shape="EnvironmentName",model_path="services/service-com-amazonaws-mwaa-amazonmwaa/smithy-model/com-amazonaws-mwaa-amazonmwaa.json")`.
const NAME_MAX_LENGTH: usize = 80;

/// One HTTP answer, reduced to what these tests assert on.
struct Answer {
    status: u16,
    error_type_header: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    /// The body as a JSON document when it is one, and `Value::Null` when it is not.
    fn document(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The code and the sentence an SDK's restJson1 error parser reads out of this answer:
    /// the code from the header, the sentence from a document's `message` member, or from
    /// the body itself when the body is not a document.
    fn parsed_error(&self) -> (String, String) {
        let document = self.document();
        let object = document.as_object().cloned();
        let code = self
            .error_type_header
            .clone()
            .or_else(|| {
                object.as_ref().and_then(|object| {
                    ["__type", "code", "Code"]
                        .iter()
                        .find_map(|member| object.get(*member).and_then(Value::as_str))
                        .map(str::to_string)
                })
            })
            .unwrap_or_default();
        let message = match object {
            Some(object) => object
                .get("message")
                .or_else(|| object.get("Message"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            None => self.text(),
        };
        (shape_name(&code), message)
    }

    /// One member of a successful JSON body.
    fn member(&self, member: &str) -> String {
        self.document()
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// The bare shape name a code carries: it may arrive namespaced or with a trailing locator,
/// and neither is part of the code — the same normalisation an SDK applies.
fn shape_name(raw: &str) -> String {
    let after_namespace = raw.trim().rsplit(['#', '/']).next().unwrap_or(raw);
    after_namespace
        .split(':')
        .next()
        .unwrap_or(after_namespace)
        .to_string()
}

/// The emulator, assembled exactly as the router assembles it: one shared engine behind one
/// mounted service.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_mwaa_amazonmwaa::EmulatedService::new(Arc::clone(&engine)),
        );
        Self { router }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Answer {
        let payload = body
            .map(|value| serde_json::to_vec(&value).expect("a serialisable body"))
            .unwrap_or_default();
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "api.airflow.us-east-1.amazonaws.com")
            .header("authorization", AUTHORIZATION)
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let error_type_header = response
            .headers()
            .get(ERROR_TYPE_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        Answer {
            status: response.status().as_u16(),
            error_type_header,
            body: response.into_body().to_vec(),
        }
    }

    /// Create one environment with every optional member absent.
    async fn create(&self, name: &str) -> Answer {
        self.send(
            "PUT",
            &format!("/environments/{name}"),
            Some(json!({
                "ExecutionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/mwaa-execution"),
                "SourceBucketArn": "arn:aws:s3:::my-airflow-bucket",
                "DagS3Path": "dags",
                "NetworkConfiguration": {
                    "SubnetIds": ["subnet-00000000000000001", "subnet-00000000000000002"],
                    "SecurityGroupIds": ["sg-00000000000000001"],
                },
            })),
        )
        .await
    }
}

/// Names OUTSIDE what `EnvironmentName` declares, each leaving the bounds a different way:
/// one character past the published maximum, far past it, past it while using every
/// character the pattern admits, a first character the pattern excludes, and a character it
/// excludes anywhere. No create in this suite ever stores one of them — a name this long or
/// this spelled cannot be stored at all, which is exactly why the lookup is what refuses it.
fn names_outside_the_bounds() -> Vec<(&'static str, String)> {
    vec![
        (
            "one character past the maximum",
            format!("E{}", "x".repeat(NAME_MAX_LENGTH)),
        ),
        (
            "far past the maximum",
            format!("E{}", "x".repeat(NAME_MAX_LENGTH * 3)),
        ),
        (
            "past the maximum, using both separator characters",
            format!("Env{}", "-a_B9".repeat(NAME_MAX_LENGTH / 4)),
        ),
        ("a first character the pattern excludes", "0leadingDigit".to_string()),
        (
            "a separator as the first character",
            "-leadingSeparator".to_string(),
        ),
        (
            "a character the pattern excludes anywhere",
            "has.a.dot".to_string(),
        ),
    ]
}

/// One call of an operation the environment data endpoint hosts:
/// `(label, method, URI template whose `{}` takes the name, body, whether the operation
/// RELAYS another API's answer rather than serving the caller itself)`.
type Call = (
    &'static str,
    &'static str,
    &'static str,
    Option<Value>,
    bool,
);

/// Every operation the model hosts on the environment data endpoint, each called the way its
/// HTTP binding says. WHICH operations those are is not restated: the test below reads the
/// crate's endpoint census and fails if this table leaves one out.
fn environment_data_calls() -> Vec<Call> {
    vec![
        ("CreateCliToken", "POST", "/clitoken/{}", None, false),
        ("CreateWebLoginToken", "POST", "/webtoken/{}", None, false),
        (
            "InvokeRestApi",
            "POST",
            "/restapi/{}",
            Some(json!({"Path": "/dags", "Method": "GET"})),
            true,
        ),
    ]
}

#[tokio::test]
async fn a_name_outside_the_modelled_bounds_is_refused_by_the_lookup_not_by_a_pre_check() {
    let harness = Harness::new();
    // One environment exists, so a refusal below is the name lookup failing and not an empty
    // store answering.
    assert_eq!(
        harness.create("TheOnlyEnvironment").await.status,
        200,
        "the fixture create must succeed"
    );

    // The class this suite is about, read from the crate's census rather than restated.
    for (operation, _) in OPERATION_ENDPOINTS
        .iter()
        .filter(|(_, endpoint)| *endpoint == Endpoint::EnvironmentData)
    {
        assert!(
            environment_data_calls()
                .iter()
                .any(|(label, ..)| label.starts_with(operation)),
            "the suite must exercise every operation the census hosts on the data endpoint, \
             and {operation:?} has no row"
        );
    }

    for (how, name) in names_outside_the_bounds() {
        for (operation, method, uri, body, relays) in environment_data_calls() {
            let case = format!("{operation} / {how}");
            let answer = harness
                .send(method, &uri.replace("{}", &name), body.clone())
                .await;
            assert_eq!(
                answer.status, 404,
                "case {case:?}: the lookup must answer HTTP 404, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                answer.error_type_header.as_deref(),
                Some(RESOURCE_NOT_FOUND_EXCEPTION),
                "case {case:?}: the code travels in {ERROR_TYPE_HEADER}, got {:?}",
                answer.error_type_header
            );
            let (code, message) = answer.parsed_error();
            assert_eq!(
                code, RESOURCE_NOT_FOUND_EXCEPTION,
                "case {case:?}: expected the modelled lookup failure, got {code:?}"
            );
            assert_eq!(
                message, ENDPOINT_NOT_FOUND_SENTENCE,
                "case {case:?}: expected the front door's sentence, got {message:?}"
            );
            assert_eq!(
                message,
                state::ENVIRONMENT_ENDPOINT_NOT_FOUND_MESSAGE,
                "case {case:?}: the sentence is the one this service words the condition \
                 with, got {message:?}"
            );
            // The point of the rule, stated as its own assertion: nothing about the name's
            // length or syntax is reported, so no constraint clause and no echo of the
            // submitted value reaches the client.
            assert!(
                !message.contains("validation error")
                    && !message.contains("failed to satisfy constraint")
                    && !message.contains(name.as_str()),
                "case {case:?}: the lookup miss must not be worded as an input defect, got \
                 {message:?}"
            );
            if relays {
                // The proxied operation relays what the endpoint it called answered, so the
                // body is that front door's own: the sentence, byte for byte.
                assert_eq!(
                    answer.text(),
                    ENDPOINT_NOT_FOUND_SENTENCE,
                    "case {case:?}: expected the relayed sentence as the whole body, got {:?}",
                    answer.text()
                );
            } else {
                // The token operations answer through this service's modelled error channel,
                // so the sentence is a MEMBER of the protocol's error document.
                assert!(
                    answer.document().is_object(),
                    "case {case:?}: expected a JSON error document, got {:?}",
                    answer.text()
                );
            }
        }
    }
}

#[tokio::test]
async fn a_stored_environment_at_the_published_maximum_still_has_its_token_minted() {
    let harness = Harness::new();
    // The boundary itself: a name of exactly the published maximum length is one the store
    // can hold, so it proves the 404 above is the LOOKUP answering and not a blanket refusal
    // of every long name.
    let stored = format!("E{}", "x".repeat(NAME_MAX_LENGTH - 1));
    assert_eq!(stored.len(), NAME_MAX_LENGTH, "the fixture name is the bound");
    assert_eq!(
        harness.create(&stored).await.status,
        200,
        "a name of exactly {NAME_MAX_LENGTH} characters must be storable"
    );

    for (operation, uri, member) in [
        ("CreateCliToken", format!("/clitoken/{stored}"), "CliToken"),
        (
            "CreateWebLoginToken",
            format!("/webtoken/{stored}"),
            "WebToken",
        ),
    ] {
        let answer = harness.send("POST", &uri, None).await;
        assert_eq!(
            answer.status,
            200,
            "case {operation:?}: the stored environment must have a token minted, got {} {}",
            answer.status,
            answer.text()
        );
        assert!(
            !answer.member(member).is_empty(),
            "case {operation:?}: expected a {member}, got {:?}",
            answer.text()
        );
        assert!(
            !answer.member("WebServerHostname").is_empty(),
            "case {operation:?}: expected the stored environment's host, got {:?}",
            answer.text()
        );
    }
}

#[tokio::test]
async fn the_boundary_pre_check_stays_everywhere_nothing_resolves_the_value_first() {
    let harness = Harness::new();
    let stored = "PreCheckEnvironment";
    assert_eq!(
        harness.create(stored).await.status,
        200,
        "the fixture create must succeed"
    );
    let too_long = format!("E{}", "x".repeat(NAME_MAX_LENGTH));

    // `(label, method, URI, body, the clause the framework renders)`. The control-plane
    // operations' own `Name` label keeps its pre-check — nothing resolves a name ahead of
    // them — and so does every OTHER member of a data-endpoint operation: only that one URI
    // label is handed to the lookup.
    for (case, method, uri, body, clause) in [
        (
            "GetEnvironment past the name maximum",
            "GET",
            format!("/environments/{too_long}"),
            None,
            format!(
                "1 validation error detected: Value '{too_long}' at 'name' failed to satisfy \
                 constraint: Member must have length less than or equal to {NAME_MAX_LENGTH}"
            ),
        ),
        (
            "DeleteEnvironment past the name maximum",
            "DELETE",
            format!("/environments/{too_long}"),
            None,
            format!(
                "1 validation error detected: Value '{too_long}' at 'name' failed to satisfy \
                 constraint: Member must have length less than or equal to {NAME_MAX_LENGTH}"
            ),
        ),
        (
            "GetEnvironment outside the name pattern",
            "GET",
            "/environments/0leadingDigit".to_string(),
            None,
            "1 validation error detected: Value '0leadingDigit' at 'name' failed to satisfy \
             constraint: Member must satisfy regular expression pattern: [a-zA-Z][0-9a-zA-Z-_]*"
                .to_string(),
        ),
        (
            "InvokeRestApi with a Path past its own maximum, on a stored name",
            "POST",
            format!("/restapi/{stored}"),
            Some(json!({"Path": "/".repeat(65), "Method": "GET"})),
            format!(
                "1 validation error detected: Value '{}' at 'path' failed to satisfy \
                 constraint: Member must have length less than or equal to 64",
                "/".repeat(65)
            ),
        ),
        (
            "InvokeRestApi with a Path past its own maximum, on an over-long name",
            "POST",
            format!("/restapi/{too_long}"),
            Some(json!({"Path": "/".repeat(65), "Method": "GET"})),
            format!(
                "1 validation error detected: Value '{}' at 'path' failed to satisfy \
                 constraint: Member must have length less than or equal to 64",
                "/".repeat(65)
            ),
        ),
    ] {
        let answer = harness.send(method, &uri, body).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status,
            answer.text()
        );
        let (code, message) = answer.parsed_error();
        assert_eq!(
            code, "ValidationException",
            "case {case:?}: expected ValidationException, got {code:?}"
        );
        assert_eq!(
            message, clause,
            "case {case:?}: expected the framework's own clause, got {message:?}"
        );
    }
}
