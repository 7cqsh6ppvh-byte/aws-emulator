// SPDX-License-Identifier: CC0-1.0

//! How the COMMANDS plane's paginated readers refuse a continuation token they never
//! issued, end to end over HTTP through the router this service mounts in production.
//!
//! The rule under test: `ListCommands` and `ListCommandExecutions` are the paginated
//! readers of that plane — each `@paginated` with `nextToken` as both input and output
//! token — and each models `ValidationException` (HTTP 400,
//! `smithy_query(query="operation",operation="ListCommands,ListCommandExecutions")`). A
//! `nextToken` the reader did not issue — a value a caller fabricated, a value that is not
//! a token at all, or a token issued for a listing with other filters, another order or by
//! the other operation — is refused `ValidationException` (400) with this plane's one fixed
//! sentence for it, `Next token is invalid.`, which carries nothing of the request: a token
//! is opaque to the caller, so it is not echoed back. A token the ISSUING listing replays
//! is accepted, which is what makes the refusal about the token rather than about
//! pagination.
//!
//! The table spans what the rule generalises over: which reader is asked, and which kind of
//! value the token is — not hexadecimal at all, hexadecimal but carrying no position, a
//! position with no scope, a token of another selection of the same reader, and a token the
//! OTHER reader issued.
//!
//! Every case drives the real wire path: a restJson1 request signed for the `iot` signing
//! name, dispatched through `MultiServiceRouter`, so what is asserted is what an AWS SDK
//! client sees.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The modelled error shape both readers refuse an unusable request with.
const VALIDATION: &str = "ValidationException";

/// The sentence this plane states for a continuation token it did not issue, written out
/// here rather than taken from the crate so the wording is pinned independently of the
/// handler under test.
const INVALID_NEXT_TOKEN: &str = "Next token is invalid.";

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name: the
/// scope is how the router picks the claiming service. The signature itself is never
/// checked — the harness turns request authentication off, exactly as an unauthenticated
/// emulator runs.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    /// The modelled error shape the refusal names, taken from `x-amzn-errortype` (which
    /// this protocol renders as `<Shape>:<documentation uri>`).
    fn code(&self) -> &str {
        self.error_code
            .as_deref()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
    }

    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn next_token(&self) -> Option<String> {
        self.body
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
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
            error_code,
            body,
        }
    }

    /// `CreateCommand`, so the plane has commands to page over. Every member of the
    /// create is optional, so the id alone records one.
    async fn create_command(&self, command_id: &str) -> Reply {
        self.call("PUT", &format!("/commands/{command_id}"), Some(&json!({})))
            .await
    }

    /// `ListCommands`, every input member of which is bound to the query string.
    async fn list_commands(&self, query: &str) -> Reply {
        let path = if query.is_empty() {
            "/commands".to_string()
        } else {
            format!("/commands?{query}")
        };
        self.call("GET", &path, None).await
    }

    /// `ListCommandExecutions`, whose filters are the body and whose page members are the
    /// query string. One time window is required, so every call here carries one.
    async fn list_command_executions(&self, query: &str) -> Reply {
        self.call(
            "POST",
            &format!("/command-executions{query}"),
            Some(&json!({ "startedTimeFilter": {} })),
        )
        .await
    }
}

/// The tokens neither reader issued: values that are not tokens at all, and tokens of
/// another listing. `hex` is how a token is rendered, so a hexadecimal value that decodes
/// to something else is the case that cannot be told apart by shape alone.
fn fabricated_tokens() -> Vec<(&'static str, String)> {
    vec![
        ("a value that is not hexadecimal at all", "not-a-token".to_string()),
        (
            "hexadecimal carrying no position",
            hex::encode("nonsense"),
        ),
        (
            "hexadecimal carrying a position with no scope",
            hex::encode("1700000000\u{1e}3"),
        ),
        (
            "a token whose scope names another selection",
            hex::encode("s\u{1e}0\u{1e}0\u{1e}\u{1e}\u{1e}\u{1e}\u{1e}a\u{1f}1\u{1e}2"),
        ),
    ]
}

/// RULE: `ListCommands` refuses a `nextToken` it did not issue with the plane's fixed
/// sentence, and accepts the token it did issue.
#[tokio::test]
async fn list_commands_refuses_a_token_it_did_not_issue() {
    let emulator = Emulator::new();
    for command_id in ["reboot-1", "reboot-2", "reboot-3"] {
        let created = emulator.create_command(command_id).await;
        assert_eq!(
            created.status, 200,
            "case {command_id:?}: the command to page over must be created, got {created:?}"
        );
    }

    // The positive control: a truncated listing issues a token, and replaying it on the
    // listing that issued it is served.
    let first = emulator.list_commands("maxResults=1").await;
    let issued = first
        .next_token()
        .unwrap_or_else(|| panic!("a truncated listing must carry a token, got {first:?}"));
    let resumed = emulator
        .list_commands(&format!("maxResults=1&nextToken={issued}"))
        .await;
    assert_eq!(
        resumed.status, 200,
        "case \"the issuing listing replays its own token\": expected 200, got {resumed:?}"
    );

    // A token belongs to the SELECTION that issued it: one issued for the ascending order
    // is not a token of the descending listing the default order walks.
    let ascending = emulator
        .list_commands("sortOrder=ASCENDING&maxResults=1")
        .await;
    let other_order = ascending
        .next_token()
        .unwrap_or_else(|| panic!("a truncated ascending listing must carry a token: {ascending:?}"));
    let namespaced = emulator
        .list_commands("namespace=AWS-IoT&maxResults=1")
        .await;

    let mut cases = fabricated_tokens();
    cases.push((
        "a token the ascending listing issued, replayed on the descending one",
        other_order,
    ));
    if let Some(filtered) = namespaced.next_token() {
        cases.push((
            "a token a filtered listing issued, replayed on the unfiltered one",
            filtered,
        ));
    }

    for (case, token) in cases {
        let refused = emulator
            .list_commands(&format!("maxResults=1&nextToken={token}"))
            .await;
        assert_eq!(
            (refused.status, refused.code(), refused.message().as_str()),
            (400, VALIDATION, INVALID_NEXT_TOKEN),
            "case {case:?}: expected the unissued-token refusal, got {refused:?}"
        );
        assert!(
            refused.body.get("commands").is_none(),
            "case {case:?}: a refused listing lists nothing, got {:?}",
            refused.body
        );
    }
}

/// RULE: `ListCommandExecutions` refuses a `nextToken` it did not issue with the same
/// sentence — including one the sibling reader of the plane issued — while a listing that
/// names no token is served.
#[tokio::test]
async fn list_command_executions_refuses_a_token_it_did_not_issue() {
    let emulator = Emulator::new();
    let created = emulator.create_command("reboot-exec").await;
    assert_eq!(
        created.status, 200,
        "the command the listing is scoped to must be created, got {created:?}"
    );

    // The positive control: a listing with no token is served, with an empty page for a
    // plane holding no executions.
    let served = emulator.list_command_executions("").await;
    assert_eq!(
        (served.status, served.body.get("commandExecutions")),
        (200, Some(&json!([]))),
        "case \"a listing naming no token\": expected an empty page, got {served:?}"
    );

    // A token the SIBLING reader issued belongs to another listing, so it is refused here
    // exactly as a fabricated value is.
    for command_id in ["paged-1", "paged-2"] {
        emulator.create_command(command_id).await;
    }
    let commands = emulator.list_commands("maxResults=1").await;
    let sibling_token = commands
        .next_token()
        .unwrap_or_else(|| panic!("a truncated command listing must carry a token: {commands:?}"));

    let mut cases = fabricated_tokens();
    cases.push(("a token the sibling reader issued", sibling_token));

    for (case, token) in cases {
        let refused = emulator
            .list_command_executions(&format!("?nextToken={token}"))
            .await;
        assert_eq!(
            (refused.status, refused.code(), refused.message().as_str()),
            (400, VALIDATION, INVALID_NEXT_TOKEN),
            "case {case:?}: expected the unissued-token refusal, got {refused:?}"
        );
        assert!(
            refused.body.get("commandExecutions").is_none(),
            "case {case:?}: a refused listing lists nothing, got {:?}",
            refused.body
        );
    }
}
